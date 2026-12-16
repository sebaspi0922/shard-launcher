//! Driver de la medición de la UI. `preparar.sh` lo copia como
//! `ui/src/bench1b.rs` en la copia instrumentada; no se compila en el
//! build normal. Repite lo que hacía xdotool, pero con eventos de Slint,
//! porque en un compositor headless no hay xdotool.
//!
//! `SHARD_BENCH` elige el guion:
//!   1         renderers: scroll en Instancias y 12 cambios Inicio↔Instancias.
//!             Es el único valor que lo elige: cualquier otro que no sea uno de
//!             los de abajo (`true`, un error de escritura…) sale con código 2.
//!   arranque  espera a `SHARD_READY` y deja asentar 1,5 s.
//!   instancia abre la instancia `SHARD_BENCH_INSTANCIA` (por defecto
//!             `pesada`, la de `tools/medir/fixtures.py`), recorre sus seis
//!             pestañas y la cierra; dos veces (primera apertura y reapertura).
//!             Con `SHARD_BENCH_ICONOS=N` exige que Contenido reciba N iconos.
//!   contenido va a Contenido y busca las 20 palabras de `CONSULTAS`
//!             escribiendo en el campo (teclas de Slint).
//!   skins     va a Skins y arrastra el visor 120 pasos cada 8 ms.
//!   memoria   escenario fijo de uso con `SHARD_MEM` en cada punto. Con
//!             `SHARD_BENCH_PAGINAS=N` (por defecto 10) carga hasta la página N
//!             de Contenido (con 1 o menos, solo la primera) y con
//!             `SHARD_BENCH_30S=0` se salta los 30 s de reposo antes de `final`.
//! Los guiones nuevos esperan hitos con los sellos de `shard_ui::timing`, así
//! que exigen `SHARD_TIMING=1`. Con `SHARD_BENCH_MAX=1` maximiza la ventana.
//! Posiciones en la ventana de 1120×640 por defecto: raíl a 76 px, elementos
//! de 54 px desde y=80 (Inicio 107, Instancias 161, Contenido 215, Skins 323).
//! Salida: `SHARD_PHASE <nombre> <unix_us>`, `SHARD_MEM …` y `SHARD_BENCH_END …`;
//! si un hito no llega, `SHARD_BENCH_TIMEOUT <hito>`; si una búsqueda llega con
//! error (`search_page ok=0`: sin red y sin `precarga`, o caché vencida), el
//! guion se corta con `SHARD_BENCH_ABORT busqueda` (los números no valdrían).
//! Una corrida con `TIMEOUT` o `ABORT` no vale: `SHARD_BENCH_END` lleva
//! `invalida=1` y el proceso sale con código 3 (el visor de `skins` es la
//! excepción: sin cuenta no hay visor y el guion lo anota y termina).
//! `SHARD_BENCH_END` lleva también `red=0|1`: 1 si el proceso tiene una ruta
//! por defecto por una interfaz que no es `lo`. Los guiones que pueden tocar
//! Modrinth (`instancia`, `contenido`, `memoria`) se niegan a correr con red
//! (código 2) salvo con `SHARD_BENCH_RED=1`: esos números son otra variante.
//! `instancia`, `contenido` y `memoria` tocan Modrinth si falta algo en caché:
//! se corren sin red (`unshare -rn`, ver `tools/medir/README.md`) y con
//! `precarga` hecha justo antes.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shard_ui::timing;
use shard_ui::{ContentState, InstanceState, InstanceTab, MainWindow, SkinsState};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, SharedString, Timer};

/// Palabras que escribe el guion `contenido`. `tools/medir/fixtures.py
/// precarga` las lee de aquí para dejar su respuesta en la caché.
const CONSULTAS: [&str; 20] = [
    "sodium", "lithium", "iris", "create", "journeymap", "jei", "rei", "fabric", "xaero", "farmers", "waystones",
    "terralith", "biomes", "mekanism", "botania", "sophisticated", "ftb", "architectury", "cloth", "modmenu",
];

const RAIL_INICIO: (f32, f32) = (36.0, 107.0);
const RAIL_INSTANCIAS: (f32, f32) = (36.0, 161.0);
const RAIL_CONTENIDO: (f32, f32) = (36.0, 215.0);
const RAIL_SKINS: (f32, f32) = (36.0, 323.0);
/// Campo de búsqueda de Contenido (sin instancia destino).
const BUSCADOR: (f32, f32) = (228.0, 143.0);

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
    /// Recuerda cuántos sellos hay: `Until` solo mira los posteriores.
    Mark,
    /// Espera a un sello cuya línea contenga el texto (máximo, en ms).
    Until(&'static str, u64),
    /// Como `Until`, pero si no llega se salta lo que queda hasta `Quit`.
    UntilViewer(u64),
    /// Espera a que la última búsqueda pedida (la de la última tecla o clic)
    /// tenga su página vigente y sus iconos (`timing::busqueda`). Si su página
    /// llega con error, aborta el guion.
    UntilBusqueda(u64),
    Open(String),
    Close,
    Tab(InstanceTab),
    /// Simula llegar al final de la lista de Contenido (`ContentState.scrolled`).
    LoadMore,
    /// Texto con una pulsación por carácter; `Key::Backspace` entra por `Key`.
    Type(String),
    SelectAll,
    Quit,
}

/// Algún hito no llegó o la búsqueda falló: los números de la corrida no valen.
static INVALIDA: AtomicBool = AtomicBool::new(false);

fn unix_us() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros()
}

fn click(p: (f32, f32)) -> Step {
    Step::Click(p.0, p.1)
}

fn script_legacy() -> Vec<Step> {
    use Step::*;
    let (sx, sy) = (710.0, 425.0);
    let mut s = vec![Wait(1000), Click(36.0, 135.0), Wait(600), Move(sx, sy)];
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
        s.extend([Click(36.0, 100.0), Wait(250), Click(36.0, 135.0), Wait(250)]);
    }
    s.push(Stamp("pages_end".into()));
    s.push(Quit);
    s
}

fn script_arranque() -> Vec<Step> {
    use Step::*;
    vec![Until("ready", 30_000), Stamp("listo".into()), Wait(1500), Quit]
}

/// Qué esperar tras abrir cada pestaña: sellos de `listed`/`loaded`.
fn esperas_de(tab: InstanceTab) -> Vec<Step> {
    use Step::*;
    match tab {
        // `loaded`: la lista de iconos y todas sus imágenes (`icons_list` es solo la lista).
        InstanceTab::Content => {
            let mut v = vec![Until("listed tab=contenido", 30_000)];
            // Sin `precarga` y sin red la lista de iconos llega vacía y `loaded` sale igual:
            // con `SHARD_BENCH_ICONOS=N` la corrida exige que lleguen N (si no, `TIMEOUT`).
            if let Some(n) = std::env::var("SHARD_BENCH_ICONOS").ok().and_then(|n| n.parse::<usize>().ok()) {
                v.push(Until(Box::leak(format!("icons_list tab=contenido n={n}").into_boxed_str()), 20_000));
            }
            v.push(Until("loaded tab=contenido", 20_000));
            v
        }
        InstanceTab::Worlds => vec![Until("listed tab=mundos", 30_000)],
        InstanceTab::Screenshots => vec![Until("listed tab=capturas", 30_000), Until("loaded tab=capturas", 60_000)],
        InstanceTab::Backups => vec![Until("listed tab=copias", 30_000)],
        // Registros y Ajustes no esperan a ningún núcleo: solo se pinta.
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
    let paginas = std::env::var("SHARD_BENCH_PAGINAS").ok().and_then(|n| n.parse::<u32>().ok()).unwrap_or(10);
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

/// ¿Hay una ruta por defecto por una interfaz que no sea `lo`? Se lee de
/// `/proc/net/route` (IPv4) y `/proc/net/ipv6_route`, que son los del espacio
/// de red del proceso: en `unshare -rn` no hay ninguna.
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

/// Guiones que pueden ir a Modrinth si falta algo en la caché.
fn usa_red(nombre: &str) -> bool {
    matches!(nombre, "instancia" | "contenido" | "memoria")
}

pub fn start(ui: &MainWindow) {
    let nombre = std::env::var("SHARD_BENCH").unwrap_or_default();
    let Some(steps) = script_de(&nombre) else {
        eprintln!("SHARD_BENCH={nombre:?} no es un guion (1, arranque, instancia, contenido, skins, memoria)");
        // `quit_event_loop` antes de `run_event_loop_until_quit` no hace nada: la ventana seguiría abierta.
        std::process::exit(2);
    };
    if nombre != "1" && !timing::enabled() {
        eprintln!("el guion {nombre} espera hitos de SHARD_TIMING: falta SHARD_TIMING=1");
        std::process::exit(2);
    }
    if usa_red(&nombre) && hay_red() && std::env::var("SHARD_BENCH_RED").as_deref() != Ok("1") {
        eprintln!("el guion {nombre} mide con la caché, no con la red, y este proceso tiene red: córrelo con `unshare -rn` (ver tools/medir/README.md) o con SHARD_BENCH_RED=1 si la variante con red es lo que quieres");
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

/// Qué dice una condición de espera.
enum Espera {
    Seguir,
    Listo,
    /// Se corta el guion (salta hasta `Quit`).
    Abortar,
}

impl From<bool> for Espera {
    fn from(listo: bool) -> Self {
        if listo { Espera::Listo } else { Espera::Seguir }
    }
}

/// Sondea cada 10 ms hasta que `hecho()` o vence el plazo.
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
        // Sin el visor no hay nada que arrastrar: se salta hasta `Quit` (y no invalida nada).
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
            // Lo mismo que hace la tarjeta: `InstanceDetail::open` (sin buscar
            // a ojo la tarjeta en la cuadrícula).
            Step::Open(id) => shard_ui::instance::with(|d| d.open(&id, None)),
            Step::Close => ui.global::<InstanceState>().invoke_close(),
            Step::Tab(tab) => ui.global::<InstanceState>().invoke_select_tab(tab),
            // 0 px por debajo de lo visible (< `LOAD_MORE_PX`): pide la página siguiente.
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
