//! Driver of the UI measurement. `preparar.sh` copies it as
//! `ui/src/bench1b.rs` in the instrumented copy; it is not compiled in the
//! normal build. It repeats what xdotool did, but with Slint events,
//! because a headless compositor has no xdotool.
//!
//! `SHARD_BENCH` picks the script:
//!   1         renderers: scroll in Instancias and 12 switches Inicio<->Instancias.
//!             It is the only value that picks it: any other that is not one of
//!             those below (`true`, a typo...) exits with code 2.
//!   arranque  waits for `SHARD_READY` and lets it settle for 1.5 s.
//!   instancia opens the instance `SHARD_BENCH_INSTANCIA` (by default
//!             `pesada`, the one in `tools/medir/fixtures.py`), goes through its six
//!             tabs and closes it; twice (first open and reopen).
//!             With `SHARD_BENCH_ICONOS=N` it requires Contenido to receive N icons.
//!   contenido goes to Contenido and searches the 20 words of `CONSULTAS`
//!             typing in the field (Slint keys).
//!   skins     goes to Skins and drags the viewer 120 steps every 8 ms.
//!   memoria   fixed usage scenario with `SHARD_MEM` at each point. With
//!             `SHARD_BENCH_PAGINAS=N` (default 10, at most 200) it loads up to page N
//!             of Contenido (with 1 or less, only the first) and with
//!             `SHARD_BENCH_30S=0` it skips the 30 s of rest before `final`.
//! The new scripts wait for milestones with the stamps of `shard_ui::timing`, so
//! they require `SHARD_TIMING=1`. With `SHARD_BENCH_MAX=1` it maximizes the window.
//! Positions in the default 1120×640 window: rail at 76 px, items
//! of 60 px from y=80 (Inicio 110, Instancias 170, Contenido 230, Skins 350).
//! Output: `SHARD_PHASE <nombre> <unix_us>`, `SHARD_MEM ...` and `SHARD_BENCH_END ...`;
//! if a milestone does not arrive, `SHARD_BENCH_TIMEOUT <hito>`; if a search arrives with
//! an error (`search_page ok=0`: no network and no `precarga`, or expired cache), the
//! script is cut with `SHARD_BENCH_ABORT busqueda` (the numbers would not be valid).
//! A run with `TIMEOUT` or `ABORT` is not valid: `SHARD_BENCH_END` carries
//! `invalida=1` and the process exits with code 3 (the `skins` viewer is the
//! exception: without an account there is no viewer and the script notes it and finishes).
//! `SHARD_BENCH_END` also carries `red=0|1`: 1 if the process has a default route
//! through an interface that is not `lo`. The scripts that may touch
//! Modrinth (`instancia`, `contenido`, `memoria`) refuse to run with network
//! (code 2) unless `SHARD_BENCH_RED=1`: those numbers are another variant.
//! `instancia`, `contenido` and `memoria` touch Modrinth if something is missing from the
//! cache: they are run without network (`unshare -rn`, see `tools/medir/README.md`) and with
//! `precarga` done right before.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shard_ui::timing;
use shard_ui::{ContentState, InstanceState, InstanceTab, MainWindow, SkinsState};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, SharedString, Timer};

/// Words that the `contenido` script types. `tools/medir/fixtures.py
/// precarga` reads them from here to leave their response in the cache.
const CONSULTAS: [&str; 20] = [
    "sodium", "lithium", "iris", "create", "journeymap", "jei", "rei", "fabric", "xaero", "farmers", "waystones",
    "terralith", "biomes", "mekanism", "botania", "sophisticated", "ftb", "architectury", "cloth", "modmenu",
];

const RAIL_INICIO: (f32, f32) = (36.0, 110.0);
const RAIL_INSTANCIAS: (f32, f32) = (36.0, 170.0);
const RAIL_CONTENIDO: (f32, f32) = (36.0, 230.0);
const RAIL_SKINS: (f32, f32) = (36.0, 350.0);
/// Search field of Explorar (without a target instance), under the edition chips.
const BUSCADOR: (f32, f32) = (228.0, 174.0);

#[derive(Clone)]
enum Step {
    Wait(u64),
    Move(f32, f32),
    Click(f32, f32),
    Press(f32, f32),
    Release(f32, f32),
    Wheel(f32, f32, f32),
    Stamp(String),
    /// `SHARD_MEM nombre pss_kb rss_kb hwm_kb`.
    Mem(String),
    /// Remembers how many stamps there are: `Until` only looks at later ones.
    Mark,
    /// Waits for a stamp whose line contains the text (maximum, in ms).
    Until(&'static str, u64),
    /// Like `Until`, but if it does not arrive it skips what remains up to `Quit`.
    UntilViewer(u64),
    /// Waits until the last requested search (the one from the last key or click)
    /// has its current page and its icons (`timing::busqueda`). If its page
    /// arrives with an error, it aborts the script.
    UntilBusqueda(u64),
    Open(String),
    Close,
    Tab(InstanceTab),
    /// Simulates reaching the end of the Contenido list (`ContentState.scrolled`).
    LoadMore,
    /// Text with one keypress per character; `Key::Backspace` goes in through `Key`.
    Type(String),
    SelectAll,
    Quit,
}

/// Some milestone did not arrive or the search failed: the run's numbers are not valid.
static INVALIDA: AtomicBool = AtomicBool::new(false);

fn unix_us() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_micros()
}

fn click(p: (f32, f32)) -> Step {
    Step::Click(p.0, p.1)
}

fn script_legacy() -> Vec<Step> {
    use Step::*;
    let (sx, sy) = (710.0, 425.0);
    let mut s = vec![Wait(1000), click(RAIL_INSTANCIAS), Wait(600), Move(sx, sy)];
    let wheel = |s: &mut Vec<Step>, n: usize, dy: f32| {
        for _ in 0..n {
            s.push(Wheel(sx, sy, dy));
            s.push(Wait(50));
        }
    };
    wheel(&mut s, 6, -60.0);
    s.push(Wait(400));
    wheel(&mut s, 10, 60.0);
    s.push(Wait(400));
    s.push(Stamp("scroll_start".into()));
    for _ in 0..4 {
        wheel(&mut s, 12, -60.0);
        wheel(&mut s, 12, 60.0);
    }
    s.push(Stamp("scroll_end".into()));
    s.push(Wait(400));
    s.push(Stamp("pages_start".into()));
    for _ in 0..12 {
        s.extend([click(RAIL_INICIO), Wait(250), click(RAIL_INSTANCIAS), Wait(250)]);
    }
    s.push(Stamp("pages_end".into()));
    s.push(Quit);
    s
}

fn script_arranque() -> Vec<Step> {
    use Step::*;
    vec![Until("ready", 30_000), Stamp("listo".into()), Wait(1500), Quit]
}

/// What to wait for after opening each tab: stamps of `listed`/`loaded`.
fn esperas_de(tab: InstanceTab) -> Vec<Step> {
    use Step::*;
    match tab {
        // `loaded`: the icon list and all its images (`icons_list` is just the list).
        InstanceTab::Content => {
            let mut v = vec![Until("listed tab=contenido", 30_000)];
            // Without `precarga` and without network the icon list arrives empty and `loaded` comes
            // out anyway: with `SHARD_BENCH_ICONOS=N` the run requires N to arrive (otherwise,
            // `TIMEOUT`).
            if let Some(n) = std::env::var("SHARD_BENCH_ICONOS").ok().and_then(|n| n.parse::<usize>().ok()) {
                v.push(Until(Box::leak(format!("icons_list tab=contenido n={n}").into_boxed_str()), 20_000));
            }
            v.push(Until("loaded tab=contenido", 20_000));
            v
        }
        InstanceTab::Worlds => vec![Until("listed tab=mundos", 30_000)],
        InstanceTab::Screenshots => vec![Until("listed tab=capturas", 30_000), Until("loaded tab=capturas", 60_000)],
        InstanceTab::Backups => vec![Until("listed tab=copias", 30_000)],
        // Registros and Ajustes wait for no core: they are only painted.
        InstanceTab::Logs | InstanceTab::Settings => vec![],
    }
}

const PESTANAS: [(InstanceTab, &str); 6] = [
    (InstanceTab::Content, "contenido"),
    (InstanceTab::Worlds, "mundos"),
    (InstanceTab::Screenshots, "capturas"),
    (InstanceTab::Backups, "copias"),
    (InstanceTab::Logs, "registros"),
    (InstanceTab::Settings, "ajustes"),
];

fn recorrido_instancia(s: &mut Vec<Step>, id: &str, vuelta: &str) {
    use Step::*;
    s.extend([Mark, Stamp(format!("{vuelta}_abre")), Open(id.into()), Until("instancia_cargada", 30_000), Wait(300)]);
    for (tab, nombre) in PESTANAS {
        s.extend([Mark, Stamp(format!("{vuelta}_tab_{nombre}")), Tab(tab)]);
        s.extend(esperas_de(tab));
        s.push(Wait(300));
    }
    s.extend([Stamp(format!("{vuelta}_cierra")), Close, Wait(400)]);
}

fn script_instancia() -> Vec<Step> {
    use Step::*;
    let id = std::env::var("SHARD_BENCH_INSTANCIA").unwrap_or_else(|_| "pesada".into());
    let mut s = vec![Until("ready", 30_000), Wait(500)];
    recorrido_instancia(&mut s, &id, "primera");
    recorrido_instancia(&mut s, &id, "reapertura");
    s.push(Quit);
    s
}

fn script_contenido() -> Vec<Step> {
    use Step::*;
    let mut s = vec![Until("ready", 30_000), Wait(500), Mark, Stamp("contenido_clic".into()), click(RAIL_CONTENIDO)];
    s.extend([UntilBusqueda(30_000), Wait(500), click(BUSCADOR), Wait(200)]);
    for (i, q) in CONSULTAS.iter().enumerate() {
        s.extend([Mark, Stamp(format!("consulta_{i:02}_{q}")), SelectAll, Type((*q).into())]);
        s.extend([Stamp("last_key".into()), UntilBusqueda(30_000), Wait(300)]);
    }
    s.push(Quit);
    s
}

fn script_skins() -> Vec<Step> {
    use Step::*;
    let (x0, y) = (200.0, 380.0);
    let mut s = vec![Until("ready", 30_000), Wait(500), click(RAIL_SKINS), UntilViewer(10_000), Wait(500)];
    s.extend([Move(x0, y), Press(x0, y), Stamp("arrastre_inicio".into())]);
    for n in 1..=120 {
        s.extend([Move(x0 + 2.0 * n as f32, y + (n % 7) as f32), Wait(8)]);
    }
    s.extend([Release(x0 + 240.0, y), Stamp("arrastre_fin".into()), Wait(500), Quit]);
    s
}

fn script_memoria() -> Vec<Step> {
    use Step::*;
    let id = std::env::var("SHARD_BENCH_INSTANCIA").unwrap_or_else(|_| "pesada".into());
    let mem = |n: &str| Mem(n.into());
    let paginas = std::env::var("SHARD_BENCH_PAGINAS").ok().and_then(|n| n.parse::<u32>().ok()).unwrap_or(10).min(200);
    let reposo_final = std::env::var("SHARD_BENCH_30S").as_deref() != Ok("0");
    let mut s = vec![Until("ready", 30_000), Wait(10_000), mem("inicio_10s"), click(RAIL_INSTANCIAS), Wait(2000), mem("instancias")];
    s.extend([Mark, click(RAIL_CONTENIDO), UntilBusqueda(30_000), Wait(500), mem("contenido_p1")]);
    for p in 2..=paginas {
        s.extend([Mark, LoadMore, UntilBusqueda(30_000), Wait(300), mem(&format!("contenido_p{p}"))]);
    }
    s.extend([Mark, Open(id), Until("instancia_cargada", 30_000), Mark, Tab(InstanceTab::Screenshots)]);
    s.extend([Until("listed tab=capturas", 30_000), Until("loaded tab=capturas", 60_000), Wait(1000), mem("capturas")]);
    s.extend([Mark, Tab(InstanceTab::Worlds), Until("listed tab=mundos", 30_000), Wait(1000), mem("mundos")]);
    s.push(click(RAIL_INICIO));
    if reposo_final {
        s.push(Wait(30_000));
    }
    s.extend([mem("final"), Quit]);
    s
}

fn script_de(nombre: &str) -> Option<Vec<Step>> {
    Some(match nombre {
        "arranque" => script_arranque(),
        "instancia" => script_instancia(),
        "contenido" => script_contenido(),
        "skins" => script_skins(),
        "memoria" => script_memoria(),
        "1" => script_legacy(),
        _ => return None,
    })
}

/// Is there a default route through an interface that is not `lo`? It is read from
/// `/proc/net/route` (IPv4) and `/proc/net/ipv6_route`, which are those of the
/// process's network namespace: in `unshare -rn` there is none.
fn hay_red() -> bool {
    let leer = |ruta: &str| std::fs::read_to_string(ruta).unwrap_or_default();
    ruta_por_defecto(&leer("/proc/net/route"), &leer("/proc/net/ipv6_route"))
}

fn ruta_por_defecto(v4: &str, v6: &str) -> bool {
    // IPv4: `Iface Destination Gateway Flags … Mask …`; la de defecto es 00000000/00000000.
    let v4 = v4.lines().skip(1).any(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        c.len() >= 8 && c[0] != "lo" && c[1] == "00000000" && c[7] == "00000000"
    });
    // IPv6: `destino prefijo origen prefijo gateway métrica refs uso flags iface`.
    let v6 = v6.lines().any(|l| {
        let c: Vec<&str> = l.split_whitespace().collect();
        c.len() >= 10 && c[0] == "0".repeat(32) && c[1] == "00" && c[9] != "lo"
    });
    v4 || v6
}

/// Scripts that may go to Modrinth if something is missing from the cache.
fn usa_red(nombre: &str) -> bool {
    matches!(nombre, "instancia" | "contenido" | "memoria")
}

pub fn start(ui: &MainWindow) {
    let nombre = std::env::var("SHARD_BENCH").unwrap_or_default();
    let Some(steps) = script_de(&nombre) else {
        eprintln!("SHARD_BENCH={nombre:?} is not a script (1, arranque, instancia, contenido, skins, memoria)");
        // `quit_event_loop` before `run_event_loop_until_quit` does nothing: the window would
        // stay open.
        std::process::exit(2);
    };
    if nombre != "1" && !timing::enabled() {
        eprintln!("script {nombre} expects SHARD_TIMING milestones: SHARD_TIMING=1 is missing");
        std::process::exit(2);
    }
    if usa_red(&nombre) && hay_red() && std::env::var("SHARD_BENCH_RED").as_deref() != Ok("1") {
        eprintln!("script {nombre} measures with the cache, not the network, and this process has network access: run it with `unshare -rn` (see tools/medir/README.md) or with SHARD_BENCH_RED=1 if you want the network variant");
        std::process::exit(2);
    }
    if std::env::var_os("SHARD_BENCH_MAX").is_some() {
        ui.window().set_maximized(true);
    }
    run(ui.as_weak(), Rc::new(steps), 0, Rc::new(Cell::new(0)));
}

fn mem_line(name: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    let kb = |text: &str, key: &str| {
        text.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)).unwrap_or("0").to_owned()
    };
    eprintln!(
        "SHARD_MEM {name} unix_us={} pss_kb={} rss_kb={} hwm_kb={}",
        unix_us(),
        kb(&rollup, "Pss:"),
        kb(&rollup, "Rss:"),
        kb(&status, "VmHWM")
    );
}

fn key_event(win: &slint::Window, text: SharedString) {
    win.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    win.dispatch_event(WindowEvent::KeyReleased { text });
}

/// What a wait condition says.
enum Espera {
    Seguir,
    Listo,
    /// The script is cut (jumps to `Quit`).
    Abortar,
}

impl From<bool> for Espera {
    fn from(listo: bool) -> Self {
        if listo { Espera::Listo } else { Espera::Seguir }
    }
}

/// Polls every 10 ms until `hecho()` or the deadline expires.
fn esperar(
    w: slint::Weak<MainWindow>,
    steps: Rc<Vec<Step>>,
    i: usize,
    base: Rc<Cell<usize>>,
    hecho: Rc<dyn Fn(&MainWindow) -> Espera>,
    limite: Instant,
    nombre: &'static str,
) {
    let Some(ui) = w.upgrade() else { return };
    match hecho(&ui) {
        Espera::Seguir => {}
        Espera::Listo => return run(w, steps, i, base),
        Espera::Abortar => {
            eprintln!("SHARD_BENCH_ABORT {nombre}");
            INVALIDA.store(true, Ordering::Relaxed);
            let fin = steps.len() - 1;
            return run(w, steps, fin, base);
        }
    }
    if Instant::now() >= limite {
        eprintln!("SHARD_BENCH_TIMEOUT {nombre}");
        // Without the viewer there is nothing to drag: it skips to `Quit` (and invalidates
        // nothing).
        if nombre != "viewer" {
            INVALIDA.store(true, Ordering::Relaxed);
        }
        let i = if nombre == "viewer" { steps.len() - 1 } else { i };
        return run(w, steps, i, base);
    }
    Timer::single_shot(Duration::from_millis(10), move || esperar(w, steps, i, base, hecho, limite, nombre));
}

fn run(w: slint::Weak<MainWindow>, steps: Rc<Vec<Step>>, mut i: usize, base: Rc<Cell<usize>>) {
    let Some(ui) = w.upgrade() else { return };
    let win = ui.window();
    while let Some(step) = steps.get(i).cloned() {
        i += 1;
        match step {
            Step::Wait(ms) => {
                Timer::single_shot(Duration::from_millis(ms), move || run(w, steps, i, base));
                return;
            }
            Step::Move(x, y) => win.dispatch_event(WindowEvent::PointerMoved { position: LogicalPosition::new(x, y) }),
            Step::Click(x, y) => {
                let position = LogicalPosition::new(x, y);
                win.dispatch_event(WindowEvent::PointerMoved { position });
                win.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                win.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            }
            Step::Press(x, y) => {
                let position = LogicalPosition::new(x, y);
                win.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            }
            Step::Release(x, y) => {
                let position = LogicalPosition::new(x, y);
                win.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            }
            Step::Wheel(x, y, dy) => {
                win.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(x, y), delta_x: 0.0, delta_y: dy })
            }
            Step::Stamp(name) => eprintln!("SHARD_PHASE {name} {}", unix_us()),
            Step::Mem(name) => mem_line(&name),
            Step::Mark => base.set(timing::mark()),
            Step::Until(needle, max_ms) => {
                let (b, limite) = (base.get(), Instant::now() + Duration::from_millis(max_ms));
                let hecho: Rc<dyn Fn(&MainWindow) -> Espera> = Rc::new(move |_| timing::seen_since(b, needle).into());
                return esperar(w, steps, i, base, hecho, limite, needle);
            }
            Step::UntilViewer(max_ms) => {
                let limite = Instant::now() + Duration::from_millis(max_ms);
                let hecho: Rc<dyn Fn(&MainWindow) -> Espera> = Rc::new(|ui| ui.global::<SkinsState>().get_has_texture().into());
                return esperar(w, steps, i, base, hecho, limite, "viewer");
            }
            Step::UntilBusqueda(max_ms) => {
                let (b, limite) = (base.get(), Instant::now() + Duration::from_millis(max_ms));
                let hecho: Rc<dyn Fn(&MainWindow) -> Espera> = Rc::new(move |_| match timing::busqueda_desde(b) {
                    timing::Busqueda::Pendiente => Espera::Seguir,
                    timing::Busqueda::Lista => Espera::Listo,
                    timing::Busqueda::Fallida => Espera::Abortar,
                });
                return esperar(w, steps, i, base, hecho, limite, "busqueda");
            }
            // The same as the card does: `InstanceDetail::open` (without hunting
            // for the card in the grid by eye).
            Step::Open(id) => shard_ui::instance::with(|d| d.open(&id, None)),
            Step::Close => ui.global::<InstanceState>().invoke_close(),
            Step::Tab(tab) => ui.global::<InstanceState>().invoke_select_tab(tab),
            // 0 px below what is visible (< `LOAD_MORE_PX`): it requests the next page.
            Step::LoadMore => ui.global::<ContentState>().invoke_scrolled(0.0),
            Step::Type(text) => {
                for c in text.chars() {
                    key_event(win, c.to_string().into());
                }
            }
            Step::SelectAll => {
                win.dispatch_event(WindowEvent::KeyPressed { text: Key::Control.into() });
                key_event(win, "a".into());
                win.dispatch_event(WindowEvent::KeyReleased { text: Key::Control.into() });
            }
            Step::Quit => {
                let size = win.size();
                let hwm = std::fs::read_to_string("/proc/self/status")
                    .ok()
                    .and_then(|s| s.lines().find(|l| l.starts_with("VmHWM")).map(|l| l.split_whitespace().nth(1).unwrap_or("0").to_owned()))
                    .unwrap_or_default();
                let invalida = INVALIDA.load(Ordering::Relaxed);
                eprintln!(
                    "SHARD_BENCH_END size={}x{} scale={} vmhwm_kb={hwm} invalida={} red={}",
                    size.width,
                    size.height,
                    win.scale_factor(),
                    u8::from(invalida),
                    u8::from(hay_red())
                );
                if invalida {
                    std::process::exit(3);
                }
                let _ = slint::quit_event_loop();
                return;
            }
        }
    }
}
