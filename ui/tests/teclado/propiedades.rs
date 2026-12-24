//! Keyboard properties (proptest) on the `teclado.rs` harness. Each one generates scenes and
//! key sequences and asserts what is seen from outside: where the focus ends up, what is
//! activated, which layer closes.
//!
//! They run inside the single `#[test]` of `teclado.rs` (Slint's test backend is
//! single-threaded). Few cases: each one creates windows. The group and list ones do not
//! enumerate controls by hand: from each view they take the `GroupItem` and `ListCell`
//! that exist in the live tree and test all of them.

use std::fmt::Debug;

use super::*;
use i_slint_core::input::FocusReason;
use i_slint_core::item_tree::{ItemRc, ItemWeak, ParentItemTraversalMode};
use i_slint_core::items::{Opacity, TextInput};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::backups::Backups;
use shard_ui::friends::{Check, Friends};
use shard_ui::inst_content::InstContent;
use shard_ui::worlds::Worlds;
use shard_ui::{
    BackupsState, FriendsState, InstContentState, ModpackPhase, Notices, PeopleState,
    ScreenshotsState, WorldsState,
};
use slint::platform::{Key, WindowEvent};

/// Fixed seed and no persistence, so CI is deterministic.
fn config(casos: u32) -> Config {
    Config {
        cases: casos,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 200,
        ..Config::default()
    }
}

/// Runs the property; `f` returns the failure as text.
fn probar<S: Strategy>(
    nombre: &str,
    casos: u32,
    estrategia: S,
    f: impl Fn(S::Value) -> Result<(), String>,
) where
    S::Value: Debug,
{
    let mut runner = TestRunner::new(config(casos));
    if let Err(e) = runner.run(&estrategia, |v| f(v).map_err(TestCaseError::fail)) {
        panic!("{nombre}: {e}");
    }
}

/// Runs `f` and returns its panic as text.
fn atrapar(f: impl FnOnce()) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    })
}

pub fn todas() {
    // With `--nocapture` you see how long each one takes. `PROP_SOLO=<texto>` runs only those
    // with it in the name. Each one runs even if another fails, and at the end the failures are
    // counted: this way a review sees all of them at once.
    let solo = std::env::var("PROP_SOLO").ok();
    let mut fallos: Vec<String> = Vec::new();
    let mut medir = |nombre: &str, f: fn()| {
        if solo.as_deref().is_some_and(|s| !nombre.contains(s)) {
            return;
        }
        let inicio = std::time::Instant::now();
        let r = atrapar(f);
        eprintln!("propiedad «{nombre}»: {:.1?}", inicio.elapsed());
        if let Err(msg) = r {
            fallos.push(format!("{nombre}: {msg}"));
        }
    };
    medir("capas cubren el slint", capas_cubren_el_slint);
    medir("foco visible", foco_visible_en_cualquier_escena);
    medir(
        "foco visible, vacío y con avisos cerrados",
        foco_visible_vacio_y_con_avisos_cerrados,
    );
    medir("capas una por una", capas_una_por_una);
    // It looks at what the previous two saw: alone it has nothing to look at.
    if solo.is_none() {
        medir("control deshabilitado", deshabilitados_cubiertos);
    }
    medir("capas modales", capas_modales);
    medir("activación con teclas", activacion_con_teclas);
    medir("clic y foco", clic_y_foco);
    medir("campo conserva el foco", campo_conserva_el_foco);
    medir("grupos de opciones", grupos_de_opciones);
    medir("listas y tarjetas", listas_y_tarjetas);
    medir("listas: Intro y clic", listas_intro_y_clic);
    medir("botones de Inicio", botones_de_inicio);
    medir("selector del héroe", selector_del_heroe);
    assert!(
        fallos.is_empty(),
        "{} propiedades fallan:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

// ---- Teclas ----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tecla {
    Tab,
    MayusTab,
    Arriba,
    Abajo,
    Izquierda,
    Derecha,
    Inicio,
    Fin,
    Intro,
    IntroRepetido,
    Espacio,
    Esc,
}

use Tecla::*;

const TODAS: [Tecla; 12] = [
    Tab,
    MayusTab,
    Arriba,
    Abajo,
    Izquierda,
    Derecha,
    Inicio,
    Fin,
    Intro,
    IntroRepetido,
    Espacio,
    Esc,
];

fn pulsar(ui: &MainWindow, t: Tecla) {
    match t {
        Tab => teclado::tab(ui),
        MayusTab => teclado::shift_tab(ui),
        Arriba => teclado::arriba(ui, &[]),
        Abajo => teclado::abajo(ui, &[]),
        Izquierda => teclado::izquierda(ui, &[]),
        Derecha => teclado::derecha(ui, &[]),
        Inicio => teclado::pulsar(ui, &[], Key::Home),
        Fin => teclado::pulsar(ui, &[], Key::End),
        Intro => teclado::enter(ui),
        IntroRepetido => {
            ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
                text: Key::Return.into(),
            });
            settle();
        }
        Espacio => teclado::espacio(ui),
        Esc => teclado::esc(ui),
    }
}

fn teclas(permitidas: &[Tecla], max: usize) -> impl Strategy<Value = Vec<Tecla>> {
    vec(select(permitidas.to_vec()), 0..=max)
}

// ---- The real focus -------------------------------------------------------

/// What a frame does: walking the tree lets Slint remove what is no longer seen (the
/// `if`s), as when painting. Without this, the focus points to an already closed layer until
/// someone paints it.
fn fotograma(ui: &MainWindow) {
    fn recorrer(item: &ItemRc) {
        let mut hijo = item.first_child();
        while let Some(h) = hijo {
            recorrer(&h);
            hijo = h.next_sibling();
        }
    }
    recorrer(&ItemRc::new(
        WindowInner::from_pub(ui.window()).component(),
        0,
    ));
}

/// The element with the focus (a `TextInput` or `FocusScope` that really has it).
fn item_con_foco(ui: &MainWindow) -> Option<ItemRc> {
    fotograma(ui);
    let item = WindowInner::from_pub(ui.window())
        .focus_item
        .borrow()
        .upgrade()?;
    let tiene = item
        .downcast::<TextInput>()
        .is_some_and(|t| t.as_pin_ref().has_focus())
        || item
            .downcast::<FocusScope>()
            .is_some_and(|f| f.as_pin_ref().has_focus());
    tiene.then_some(item)
}

/// Opacity it is painted with: the product of its ancestors'.
fn opacidad(item: &ItemRc) -> f32 {
    let mut o = 1.0;
    let mut cur = Some(item.clone());
    while let Some(it) = cur {
        if let Some(op) = it.downcast::<Opacity>() {
            o *= op.as_pin_ref().opacity();
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    o
}

/// The control that contains the element (the button, switch, checkbox) says through
/// accessibility that it is disabled: the opposite of what its ring does if it is properly
/// wired to `enabled`. List rows (role `ListItem`) are left out: they take focus even if
/// they cannot be activated.
fn apagado_por_su_control(item: &ItemRc) -> bool {
    use i_slint_core::accessibility::AccessibleStringProperty as Prop;
    use i_slint_core::items::AccessibleRole;
    let mut cur = Some(item.clone());
    while let Some(it) = cur {
        if it.is_accessible() {
            return matches!(
                it.accessible_role(),
                AccessibleRole::Button
                    | AccessibleRole::Checkbox
                    | AccessibleRole::Switch
                    | AccessibleRole::Tab
            ) && it.accessible_string_property(Prop::Enabled).as_deref() == Some("false");
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    false
}

fn habilitado(item: &ItemRc) -> bool {
    let propio = item
        .downcast::<FocusScope>()
        .map(|f| f.as_pin_ref().enabled())
        .or_else(|| {
            item.downcast::<TextInput>()
                .map(|t| t.as_pin_ref().enabled())
        })
        .unwrap_or(true);
    propio && !apagado_por_su_control(item)
}

/// Which component types appeared disabled in some scene (`deshabilitados_cubiertos` asks
/// for all that can be turned off to be there).
fn anotar_deshabilitados(ui: &MainWindow) {
    use i_slint_core::accessibility::AccessibleStringProperty as Prop;
    for it in buscar(ui, &|i| {
        i.is_accessible()
            && i.is_visible()
            && i.accessible_string_property(Prop::Enabled).as_deref() == Some("false")
    }) {
        DESHABILITADOS.with(|d| d.borrow_mut().extend(tipos(&it).into_iter().take(1)));
    }
}

thread_local! {
    static DESHABILITADOS: std::cell::RefCell<std::collections::BTreeSet<String>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
}

/// The element falls inside the window (even if no ancestor clips it). It tripped with the
/// notices when a closed one stayed `visible` below the window (B116). A loose ring at
/// `x: -2000px` on the Contenido page did not receive focus and was not seen, so it is only
/// tested with that.
fn en_la_ventana(ui: &MainWindow, item: &ItemRc) -> bool {
    let p = i_slint_core::builtin_functions::item_absolute_position(item.clone());
    let g = item.geometry();
    let v = ui.window().size().to_logical(ui.window().scale_factor());
    p.x < v.width && p.y < v.height && p.x + g.size.width > 0.0 && p.y + g.size.height > 0.0
}

/// The focus, if there is one, is on something that is seen: inside the window and the area
/// left by the ancestors that clip (a `Flickable`, a `clip`), with opacity, size and name. If
/// `movido` (the focus got there with a key), it is also enabled, by its `FocusScope` and by
/// what its control says: a control that turns off while having focus keeps it, but Tab and
/// the arrows must not lead to a turned-off one.
fn foco_ok(ui: &MainWindow, movido: bool) -> Result<(), String> {
    let Some(item) = item_con_foco(ui) else {
        return Ok(());
    };
    let f = teclado::focused(ui).expect("hay foco");
    // `is_visible` looks at the geometry against the clip of the ancestors that clip, not only
    // the `visible` flag.
    if !item.is_visible() {
        return Err(format!("foco recortado por un antepasado: {f}"));
    }
    if !en_la_ventana(ui, &item) {
        return Err(format!("foco fuera de la ventana: {f}"));
    }
    if opacidad(&item) <= 0.0 {
        return Err(format!("foco en un elemento con opacidad 0: {f}"));
    }
    let es_capa = f.elemento.starts_with("ModalScope");
    if !(f.ancho > 0.0 && f.alto > 0.0 && (es_capa || f.nombre() != f.elemento)) {
        let mut cadena = Vec::new();
        let mut cur = Some(item.clone());
        while let Some(it) = cur {
            cadena.push(
                it.element_type_names_and_ids(0)
                    .map(|t| {
                        t.iter()
                            .map(|(t, i)| format!("{t}#{i}"))
                            .collect::<Vec<_>>()
                            .join("<")
                    })
                    .unwrap_or_default(),
            );
            cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
        }
        return Err(format!(
            "foco sin tamaño o sin nombre: {f} op={} cadena={cadena:?}",
            opacidad(&item)
        ));
    }
    if movido && !habilitado(&item) {
        return Err(format!("el foco llegó a un elemento deshabilitado: {f}"));
    }
    Ok(())
}

fn dentro(item: &ItemRc, ambito: &ItemWeak) -> bool {
    let Some(ambito) = ambito.upgrade() else {
        return false;
    };
    let mut cur = Some(item.clone());
    while let Some(it) = cur {
        if it == ambito {
            return true;
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    false
}

/// The `ModalScope` (the layer) that contains the focus now.
fn ambito(ui: &MainWindow) -> Option<ItemWeak> {
    let mut cur = item_con_foco(ui);
    while let Some(it) = cur {
        if it
            .element_type_names_and_ids(0)
            .is_some_and(|t| t.iter().any(|(t, _)| t == "ModalScope"))
        {
            return Some(it.downgrade());
        }
        cur = it.parent_item(ParentItemTraversalMode::StopAtPopups);
    }
    None
}

// ---- Escenas ---------------------------------------------------------------

fn detalle(a: &App) {
    let id = "survival-amigos";
    a.detail.open(id, Some(InstanceTab::Settings));
    a.detail
        .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
    settle();
}

fn a_servidores(a: &App) {
    a.ui.set_route(Route::Servers);
    a.ui.invoke_route_changed(Route::Servers);
    a.ctl.set_servers(fixtures::sample_servers());
    settle();
}

fn id_servidor() -> String {
    fixtures::sample_servers()[0].id.clone()
}

// ---- Views and walking the live tree -----------------------------------------

/// A screen or a detail tab, already with its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vista {
    Inicio,
    Instancias,
    InstanciasFilas,
    Contenido,
    Servidores,
    Skins,
    /// Skins with a Microsoft account and the profile read: the Archivo | URL selector appears,
    /// «Elegir un PNG…» and the header's account.
    SkinsConCuenta,
    Ajustes,
    Papelera,
    PestanaContenido,
    PestanaMundos,
    PestanaAmigos,
    PestanaCapturas,
    PestanaCopias,
    PestanaRegistros,
    PestanaAjustes,
}

const VISTAS: [Vista; 16] = [
    Vista::Inicio,
    Vista::Instancias,
    Vista::InstanciasFilas,
    Vista::Contenido,
    Vista::Servidores,
    Vista::Skins,
    Vista::SkinsConCuenta,
    Vista::Ajustes,
    Vista::Papelera,
    Vista::PestanaContenido,
    Vista::PestanaMundos,
    Vista::PestanaAmigos,
    Vista::PestanaCapturas,
    Vista::PestanaCopias,
    Vista::PestanaRegistros,
    Vista::PestanaAjustes,
];

/// The window of a view and the controllers that feed it (if they are dropped, the tab stops
/// reacting).
struct Escena {
    a: App,
    _vivos: Vec<Rc<dyn std::any::Any>>,
}

/// Builds the view. With `datos`: 5 instances (one running and one stopping), servers,
/// settings loaded, and worlds, backups and content in the tabs. Without them, the empty screen (and «Importar»
/// off, with no instances to import).
fn montar(vista: Vista, datos: bool) -> Escena {
    montar_con_alto(vista, datos, 800.0)
}

/// The same with a taller or shorter window: with the usual one, a `Flickable` clips the
/// rows that do not fit (and `is_visible` does not count them as list).
fn montar_con_alto(vista: Vista, datos: bool, alto: f32) -> Escena {
    let ruta = match vista {
        Vista::Inicio => Route::Home,
        Vista::Instancias | Vista::InstanciasFilas | Vista::Papelera => Route::Instances,
        Vista::Contenido => Route::Content,
        Vista::Servidores => Route::Servers,
        Vista::Skins | Vista::SkinsConCuenta => Route::Skins,
        Vista::Ajustes => Route::Settings,
        _ => Route::Instances,
    };
    let a = app(ruta);
    a.ui.window()
        .set_size(slint::LogicalSize::new(1280.0, alto));
    let mut vivos: Vec<Rc<dyn std::any::Any>> = Vec::new();
    poblar(&a, ruta, if datos { 5 } else { 0 }, datos, datos);
    let id = "survival-amigos";
    if datos {
        a.ctl.set_phase(id, shard_ui::instances::Phase::Running);
        // And another one being stopped: its button is off.
        let otra = "vanilla-puro";
        a.ctl.set_phase(otra, shard_ui::instances::Phase::Running);
        assert!(a.ctl.model.borrow_mut().launches.begin_stop(otra));
        a.ctl.refresh();
    }
    settle();
    let abrir = |tab| {
        a.detail.open(id, Some(tab));
        a.detail
            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
        settle();
    };
    match vista {
        Vista::InstanciasFilas => {
            tab_hasta(&a.ui, 80, |f| f.id == "view-toggle");
            teclado::derecha(&a.ui, &[]);
            settle();
            teclado::quitar_foco(&a.ui);
        }
        Vista::Servidores if !datos => a.ui.global::<ServersState>().set_has_instances(false),
        Vista::SkinsConCuenta => {
            // With a Microsoft account and the profile already read, «Cambiar skin» appears with
            // its Archivo | URL and Clásica | Delgada selectors. Without the Skins controller,
            // they are wired as it does.
            let st = a.ui.global::<SkinsState>();
            st.set_has_account(true);
            st.set_microsoft(true);
            st.set_state(shard_ui::LoadState::Ready);
            let ui = a.ui.as_weak();
            st.on_source_changed(move |url| {
                if let Some(ui) = ui.upgrade() {
                    ui.global::<SkinsState>().set_from_url(url);
                }
            });
            let ui = a.ui.as_weak();
            st.on_slim_changed(move |slim| {
                if let Some(ui) = ui.upgrade() {
                    ui.global::<SkinsState>().set_slim(slim);
                }
            });
        }
        Vista::Papelera if datos => {
            a.trash.open();
            a.trash.listed(Ok(fixtures::trash::sample_trash()));
        }
        Vista::PestanaContenido => {
            let c = InstContent::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
            abrir(InstanceTab::Content);
            if datos {
                fixtures::inst_content::deliver(&c, id);
            }
            vivos.push(c);
        }
        Vista::PestanaMundos => {
            let w = Worlds::new(
                &a.ui,
                &a.detail,
                Box::new(a.rec.clone()),
                Box::new(|| fixtures::NOW),
            );
            abrir(InstanceTab::Worlds);
            if datos {
                w.listed(id, Ok(fixtures::worlds::sample_worlds()));
            }
            vivos.push(w);
        }
        Vista::PestanaAmigos => {
            let f = Friends::new(&a.ui, &a.detail, Box::new(a.rec.clone()));
            abrir(InstanceTab::Friends);
            if datos {
                f.checked(id, Ok(Check::Missing));
            }
            vivos.push(f);
        }
        Vista::PestanaCapturas => abrir(InstanceTab::Screenshots),
        Vista::PestanaCopias => {
            let b = Backups::new(&a.ui, a.detail.clone(), Box::new(a.rec.clone()));
            b.set_utc_offset(|_| fixtures::backups::UTC_OFFSET);
            abrir(InstanceTab::Backups);
            if datos {
                b.listed(id, Ok(fixtures::backups::sample_backups()));
            }
            vivos.push(b);
        }
        Vista::PestanaRegistros => abrir(InstanceTab::Logs),
        Vista::PestanaAjustes => abrir(InstanceTab::Settings),
        _ => {}
    }
    settle();
    Escena { a, _vivos: vivos }
}

/// The element's types, from its own to those it inherits (`InstanceCard`, `ListCell`,
/// `Rectangle`).
fn tipos(item: &ItemRc) -> Vec<String> {
    item.element_type_names_and_ids(0)
        .map(|t| t.iter().map(|(t, _)| t.to_string()).collect())
        .unwrap_or_default()
}

fn raiz(ui: &MainWindow) -> ItemRc {
    ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0)
}

/// All the elements of the live tree (except what hangs from popup windows) that meet
/// `pred`, in tree order.
fn buscar(ui: &MainWindow, pred: &dyn Fn(&ItemRc) -> bool) -> Vec<ItemRc> {
    fn rec(item: &ItemRc, pred: &dyn Fn(&ItemRc) -> bool, out: &mut Vec<ItemRc>) {
        if pred(item) {
            out.push(item.clone());
        }
        let mut hijo = item.first_child();
        while let Some(h) = hijo {
            rec(&h, pred, out);
            hijo = h.next_sibling();
        }
    }
    let mut out = Vec::new();
    rec(&raiz(ui), pred, &mut out);
    out
}

/// The own `FocusRing` of a `ListCell` or `GroupItem`: the one least deep inside the cell
/// (the one of a button inside it is deeper). It is recognized by its type, not by the name
/// the .slint gives it.
fn anillo_de(celda: &ItemRc) -> Option<ItemRc> {
    fn rec(item: &ItemRc, hondo: usize, mejor: &mut Option<(usize, ItemRc)>) {
        let mut hijo = item.first_child();
        while let Some(h) = hijo {
            if tipos(&h).iter().any(|t| t == "FocusRing")
                && mejor.as_ref().is_none_or(|(d, _)| hondo < *d)
            {
                *mejor = Some((hondo, h.clone()));
            }
            rec(&h, hondo + 1, mejor);
            hijo = h.next_sibling();
        }
    }
    let mut mejor = None;
    rec(celda, 0, &mut mejor);
    mejor.map(|(_, r)| r)
}

fn etiqueta_de(item: &ItemRc) -> String {
    use i_slint_core::accessibility::AccessibleStringProperty as Prop;
    item.accessible_string_property(Prop::Label)
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// What is on top of the layer: any dialog or menu, a delete confirmation (Enter only
/// accepts it with a button focused) or a confirmation that does not delete (Enter accepts
/// it even if the focus is not on a button).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tipo {
    Otra,
    Borrar,
    Acepta,
}

/// A modal layer and, if it has one, a delete confirmation that opens on top of it. `tipo`
/// is that of what is left at the very top.
struct Capa {
    nombre: &'static str,
    abrir: fn(&App),
    abierta: fn(&App) -> bool,
    encima: Option<Encima>,
    tipo: Tipo,
    /// `false`: Esc does not close it (Microsoft login, modpack form).
    descartable: bool,
    /// Layers of the .slint that this entry tests for the first time: 0 if it only repeats
    /// others in the table (the accounts panel and its confirmation are already there), 1 if
    /// not. `capas_cubren_el_slint` adds these up.
    nuevas: usize,
}

struct Encima {
    abrir: fn(&App),
    abierta: fn(&App) -> bool,
}

fn capas() -> Vec<Capa> {
    fn c(nombre: &'static str, abrir: fn(&App), abierta: fn(&App) -> bool) -> Capa {
        Capa {
            nombre,
            abrir,
            abierta,
            encima: None,
            tipo: Tipo::Otra,
            descartable: true,
            nuevas: 1,
        }
    }
    fn borrar(nombre: &'static str, abrir: fn(&App), abierta: fn(&App) -> bool) -> Capa {
        Capa {
            tipo: Tipo::Borrar,
            ..c(nombre, abrir, abierta)
        }
    }
    fn fija(nombre: &'static str, abrir: fn(&App), abierta: fn(&App) -> bool) -> Capa {
        Capa {
            descartable: false,
            ..c(nombre, abrir, abierta)
        }
    }
    let mut v = vec![
        c(
            "cerrar Shard",
            |a| a.ui.set_close_dialog_open(true),
            |a| a.ui.get_close_dialog_open(),
        ),
        // It deletes nothing, but Enter does not accept it either.
        borrar(
            "parar la partida",
            |a| {
                a.ctl
                    .set_phase("survival-amigos", shard_ui::instances::Phase::Running);
                a.ctl.ask_stop("survival-amigos");
            },
            |a| a.ui.global::<StopState>().get_id() != "",
        ),
        c(
            "crear instancia",
            |a| a.create.open(),
            |a| a.ui.global::<CreateInstanceState>().get_open(),
        ),
        c(
            "papelera",
            |a| a.trash.open(),
            |a| a.ui.global::<TrashState>().get_open(),
        ),
        c(
            "CurseForge",
            |a| a.keys.open_dialog(),
            |a| a.ui.global::<CurseforgeKey>().get_dialog_open(),
        ),
        c(
            "panel de cuentas",
            |a| a.ui.global::<AccountsState>().set_panel_open(true),
            |a| a.ui.global::<AccountsState>().get_panel_open(),
        ),
        c(
            "cuenta sin conexión",
            |a| a.ui.global::<AccountsState>().invoke_add_offline(),
            |a| a.ui.global::<AccountsState>().get_offline_open(),
        ),
        borrar(
            "borrar cuenta",
            |a| a.ui.global::<AccountsState>().set_remove_id("nadia".into()),
            |a| a.ui.global::<AccountsState>().get_remove_id() != "",
        ),
        c(
            "Doctor",
            |a| a.doctor.open("survival-amigos"),
            |a| a.ui.global::<DoctorState>().get_open(),
        ),
        c(
            "menú ⋮ de instancia",
            |a| {
                detalle(a);
                a.ui.global::<InstanceState>().set_menu_open(true);
            },
            |a| a.ui.global::<InstanceState>().get_menu_open(),
        ),
        c(
            "cambiar versión",
            |a| {
                detalle(a);
                a.change
                    .open(Current::from_detail(&a.detail.detail().unwrap()));
            },
            |a| a.ui.global::<ChangeVersionState>().get_open(),
        ),
        borrar(
            "borrar instancia",
            |a| {
                detalle(a);
                a.ui.global::<InstanceState>().set_confirm_delete(true);
            },
            |a| a.ui.global::<InstanceState>().get_confirm_delete(),
        ),
        c(
            "añadir servidor",
            |a| {
                a_servidores(a);
                a.servers.open_dialog(None);
            },
            |a| a.servers.dialog_open(),
        ),
        c(
            "menú ⋮ de servidor",
            |a| {
                a_servidores(a);
                a.ui.global::<ServersState>()
                    .set_menu(id_servidor().as_str().into());
            },
            |a| a.ui.global::<ServersState>().get_menu() != "",
        ),
        borrar(
            "borrar servidor",
            |a| {
                a_servidores(a);
                a.ui.global::<ServersState>()
                    .set_confirm_id(id_servidor().as_str().into());
            },
            |a| a.ui.global::<ServersState>().get_confirm_id() != "",
        ),
        c(
            "ficha de proyecto",
            |a| {
                a.ui.set_route(Route::Content);
                a.ui.invoke_route_changed(Route::Content);
                settle();
                let s = a.content.search_state();
                a.content.page(
                    s.generation(),
                    Ok(fixtures::search_page(
                        &s.filters,
                        0,
                        shard_ui::content::PAGE,
                    )),
                );
                settle();
                click(&by_id(&a.ui, "card")[0]);
            },
            |a| a.content.sheet_open(),
        ),
    ];
    v.push(Capa {
        nombre: "quitar cuenta sobre el panel",
        abrir: |a| a.ui.global::<AccountsState>().set_panel_open(true),
        abierta: |a| a.ui.global::<AccountsState>().get_panel_open(),
        encima: Some(Encima {
            abrir: |a| a.ui.global::<AccountsState>().set_remove_id("nadia".into()),
            abierta: |a| a.ui.global::<AccountsState>().get_remove_id() != "",
        }),
        tipo: Tipo::Borrar,
        descartable: true,
        nuevas: 0,
    });
    v.push(Capa {
        nombre: "vaciar la papelera",
        abrir: |a| {
            a.trash.open();
            a.trash.listed(Ok(fixtures::trash::sample_trash()));
        },
        abierta: |a| a.ui.global::<TrashState>().get_open(),
        encima: Some(Encima {
            abrir: |a| a.ui.global::<TrashState>().invoke_ask_empty(),
            abierta: |a| a.ui.global::<TrashState>().get_confirm_open(),
        }),
        tipo: Tipo::Borrar,
        descartable: true,
        nuevas: 1,
    });
    // The layers that use the same components (`ModalScope`, `FormDialog` and `ConfirmDialog`)
    // on the rest of the screens. If one is added to the .slint, `capas_cubren_el_slint` asks
    // to add it here.
    v.extend([
        c(
            "menú ⋮ de copia",
            |a| a.ui.global::<BackupsState>().set_menu_open(true),
            |a| a.ui.global::<BackupsState>().get_menu_open(),
        ),
        fija(
            "crear copia",
            |a| a.ui.global::<BackupsState>().set_create_open(true),
            |a| a.ui.global::<BackupsState>().get_create_open(),
        ),
        fija(
            "restaurar copia",
            |a| a.ui.global::<BackupsState>().set_restore_open(true),
            |a| a.ui.global::<BackupsState>().get_restore_open(),
        ),
        c(
            "renombrar copia",
            |a| a.ui.global::<BackupsState>().set_rename_open(true),
            |a| a.ui.global::<BackupsState>().get_rename_open(),
        ),
        borrar(
            "borrar copia",
            |a| a.ui.global::<BackupsState>().set_delete_open(true),
            |a| a.ui.global::<BackupsState>().get_delete_open(),
        ),
        c(
            "renombrar mundo",
            |a| a.ui.global::<WorldsState>().set_rename_open(true),
            |a| a.ui.global::<WorldsState>().get_rename_open(),
        ),
        borrar(
            "borrar mundo",
            |a| a.ui.global::<WorldsState>().set_delete_open(true),
            |a| a.ui.global::<WorldsState>().get_delete_open(),
        ),
        borrar(
            "quitar paquete de datos",
            |a| {
                a.ui.global::<WorldsState>()
                    .set_remove_pack("paquete".into())
            },
            |a| a.ui.global::<WorldsState>().get_remove_pack() != "",
        ),
        c(
            "person menu",
            |a| a.ui.global::<PeopleState>().set_menu_open(true),
            |a| a.ui.global::<PeopleState>().get_menu_open(),
        ),
        c(
            "friends menu",
            |a| a.ui.global::<PeopleState>().set_own_menu_open(true),
            |a| a.ui.global::<PeopleState>().get_own_menu_open(),
        ),
        c(
            "add a friend",
            |a| a.ui.global::<PeopleState>().set_add_open(true),
            |a| a.ui.global::<PeopleState>().get_add_open(),
        ),
        c(
            "friends name",
            |a| a.ui.global::<PeopleState>().set_name_open(true),
            |a| a.ui.global::<PeopleState>().get_name_open(),
        ),
        c(
            "blocked people",
            |a| a.ui.global::<PeopleState>().set_blocked_open(true),
            |a| a.ui.global::<PeopleState>().get_blocked_open(),
        ),
        borrar(
            "remove a friend",
            |a| a.ui.global::<PeopleState>().set_remove_open(true),
            |a| a.ui.global::<PeopleState>().get_remove_open(),
        ),
        borrar(
            "block a friend",
            |a| a.ui.global::<PeopleState>().set_block_open(true),
            |a| a.ui.global::<PeopleState>().get_block_open(),
        ),
        c(
            "invitation",
            |a| {
                let st = a.ui.global::<PeopleState>();
                st.set_call_shown(true);
                st.set_call_ready(true);
                st.set_call_open(true);
            },
            |a| a.ui.global::<PeopleState>().get_call_open(),
        ),
        c(
            "menú «Más» de Amigos",
            |a| a.ui.global::<FriendsState>().set_menu_open(true),
            |a| a.ui.global::<FriendsState>().get_menu_open(),
        ),
        Capa {
            tipo: Tipo::Acepta,
            ..c(
                "aviso antes de instalar e4mc",
                |a| a.ui.global::<FriendsState>().set_confirm_open(true),
                |a| a.ui.global::<FriendsState>().get_confirm_open(),
            )
        },
        borrar(
            "borrar captura",
            |a| a.ui.global::<ScreenshotsState>().set_confirm_delete(true),
            |a| a.ui.global::<ScreenshotsState>().get_confirm_delete(),
        ),
        borrar(
            "quitar contenido de instancia",
            |a| {
                a.ui.global::<InstContentState>()
                    .set_remove_key("mod.jar".into())
            },
            |a| a.ui.global::<InstContentState>().get_remove_key() != "",
        ),
        borrar(
            "quitar clave de CurseForge",
            |a| {
                a.ui.set_route(Route::Settings);
                a.ui.invoke_route_changed(Route::Settings);
                cargar_ajustes(a);
                tab_hasta(&a.ui, 60, |f| f.etiqueta == "Quitar");
                teclado::enter(&a.ui);
            },
            |a| {
                fotograma(&a.ui);
                ElementHandle::find_by_accessible_label(&a.ui, "¿Quitar la clave de CurseForge?")
                    .next()
                    .is_some()
            },
        ),
        Capa {
            tipo: Tipo::Acepta,
            ..c(
                "restablecer skin",
                |a| a.ui.global::<SkinsState>().set_reset_confirm(true),
                |a| a.ui.global::<SkinsState>().get_reset_confirm(),
            )
        },
        fija(
            "inicio de sesión de Microsoft",
            |a| a.ui.global::<AccountsState>().set_login_open(true),
            |a| a.ui.global::<AccountsState>().get_login_open(),
        ),
        fija(
            "modpack: formulario",
            |a| a.ui.global::<ContentState>().set_modpack_open(true),
            |a| a.ui.global::<ContentState>().get_modpack_open(),
        ),
        c(
            "modpack: instalando",
            |a| {
                let st = a.ui.global::<ContentState>();
                st.set_modpack_phase(ModpackPhase::Installing);
                st.set_modpack_open(true);
            },
            |a| a.ui.global::<ContentState>().get_modpack_open(),
        ),
        c(
            "modpack: terminado",
            |a| {
                let st = a.ui.global::<ContentState>();
                st.set_modpack_phase(ModpackPhase::Done);
                st.set_modpack_open(true);
            },
            |a| a.ui.global::<ContentState>().get_modpack_open(),
        ),
        c(
            "menú de mundos de Bedrock",
            |a| {
                let st = a.ui.global::<shard_ui::BedrockContentState>();
                let mundo = |id: &str, name: &str, active| shard_ui::BedrockWorld {
                    id: id.into(),
                    name: name.into(),
                    active,
                };
                st.set_menu_worlds(slint::ModelRc::new(slint::VecModel::from(vec![
                    mundo("minecraftWorlds/a", "Isla", true),
                    mundo("minecraftWorlds/b", "Creativo", false),
                ])));
                st.set_menu_file("behavior_packs/x".into());
            },
            |a| {
                a.ui.global::<shard_ui::BedrockContentState>()
                    .get_menu_file()
                    != ""
            },
        ),
        borrar(
            "quitar contenido de Bedrock",
            |a| {
                let st = a.ui.global::<shard_ui::BedrockContentState>();
                st.set_remove_name("Better Furniture".into());
                st.set_remove_file("behavior_packs/x".into());
            },
            |a| {
                a.ui.global::<shard_ui::BedrockContentState>()
                    .get_remove_file()
                    != ""
            },
        ),
    ]);
    v
}

/// Data and notices of a scene (the screen is already set by `app`).
fn poblar(a: &App, ruta: Route, instancias: usize, servidores: bool, ajustes: bool) {
    a.ctl
        .set_instances(fixtures::sample_instances()[..instancias].to_vec());
    if servidores {
        a.ctl.set_servers(fixtures::sample_servers());
        a.ctl.set_statuses(fixtures::sample_statuses_all());
    }
    if ruta == Route::Settings && ajustes {
        cargar_ajustes(a);
    }
    if ruta == Route::Content {
        a.content.shown();
        let s = a.content.search_state();
        a.content.page(
            s.generation(),
            Ok(fixtures::search_page(
                &s.filters,
                0,
                shard_ui::content::PAGE,
            )),
        );
    }
    settle();
}

/// 0 = never shown; 1 = visible; 2 = shown and closed.
fn aviso(fase: u8, poner: impl Fn(bool)) {
    if fase > 0 {
        poner(true);
        settle();
    }
    if fase == 2 {
        poner(false);
        settle();
    }
}

// ---- B115 B116 (and B117, B128): the focus never lands on something unseen or turned off

/// The views where everything actionable is required to be reachable with Tab, with the
/// notices in view or without them. The other detail tabs have their own check in
/// `tarjetas_y_filas`.
const PANTALLAS: [Vista; 8] = [
    Vista::Inicio,
    Vista::Instancias,
    Vista::Contenido,
    Vista::Servidores,
    Vista::Skins,
    Vista::SkinsConCuenta,
    Vista::Ajustes,
    Vista::PestanaRegistros,
];

/// For every screen and detail tab, with or without data, notices shown, hidden or closed
/// and a layer open or not: Tab and Shift+Tab make the full round going only through valid
/// stops (inside the window and the area left by the ancestors that clip, with opacity,
/// size, name and enabled, also according to the control that contains them), and with a
/// layer open without leaving it. In the views of `PANTALLAS`, without a layer, moreover,
/// everything actionable is reachable with Tab, also with notices.
///
/// The work is done by the fixed scenes (each view, with data and notices visible here;
/// those of `PANTALLAS`, also empty and with the notices closed in
/// `foco_visible_vacio_y_con_avisos_cerrados`), which do not depend on randomness choosing
/// them. The random part is secondary: it mixes keys over views and layers (its 4 cases are
/// few on purpose: each one builds a window).
fn foco_visible_en_cualquier_escena() {
    let escenas: Vec<(Vista, bool, u8)> = VISTAS.iter().map(|v| (*v, true, 1)).collect();
    escenas_de_foco(&escenas);
    let n_capas = capas().len();
    probar(
        "foco visible",
        4,
        (
            0..VISTAS.len(),
            prop::option::of(0..n_capas),
            teclas(&TODAS, 16),
        ),
        |(v, capa, secuencia)| caso_foco(VISTAS[v], true, 1, 1, capa, &secuencia),
    );
}

/// Those of `PANTALLAS`, empty and with the notices that were shown and closed.
fn foco_visible_vacio_y_con_avisos_cerrados() {
    let mut escenas: Vec<(Vista, bool, u8)> = Vec::new();
    for v in PANTALLAS {
        escenas.push((v, false, 0));
        escenas.push((v, true, 2));
    }
    escenas_de_foco(&escenas);
}

fn escenas_de_foco(escenas: &[(Vista, bool, u8)]) {
    let fallos: Vec<String> = escenas
        .iter()
        .filter_map(|(v, datos, avisos)| {
            caso_foco(*v, *datos, *avisos, *avisos, None, &[])
                .err()
                .map(|e| format!("{v:?} (datos: {datos}, avisos: {avisos}): {e}"))
        })
        .collect();
    assert!(
        fallos.is_empty(),
        "foco visible, {} escenas fallan:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

/// `update` and `crash`: 0 = the notice was never shown; 1 = visible; 2 = shown and closed.
fn caso_foco(
    vista: Vista,
    datos: bool,
    update: u8,
    crash: u8,
    capa: Option<usize>,
    secuencia: &[Tecla],
) -> Result<(), String> {
    let e = montar(vista, datos);
    let a = &e.a;
    let avisos = a.ui.global::<Notices>();
    aviso(update, |v| avisos.set_update_shown(v));
    aviso(crash, |v| avisos.set_crash_shown(v));
    // With a layer open, Tab and Shift+Tab make the round without leaving it.
    let mut ambito_capa = None;
    if let Some(i) = capa {
        let capa = &capas()[i];
        (capa.abrir)(a);
        settle();
        ambito_capa = Some(ambito(&a.ui).ok_or(format!(
            "{}: al abrir, el foco no está en una capa",
            capa.nombre
        ))?);
    }
    anotar_deshabilitados(&a.ui);
    for dar_vuelta in [teclado::tab::<MainWindow>, teclado::shift_tab::<MainWindow>] {
        let mut vistos: Vec<ItemWeak> = Vec::new();
        for _ in 0..80 {
            dar_vuelta(&a.ui);
            foco_ok(&a.ui, true)?;
            let Some(item) = item_con_foco(&a.ui) else {
                break;
            };
            if let Some(capa) = &ambito_capa
                && !dentro(&item, capa)
            {
                return Err(format!(
                    "el foco salió de la capa: {:?}",
                    teclado::focused(&a.ui)
                ));
            }
            if vistos.iter().any(|v| v.upgrade().as_ref() == Some(&item)) {
                break;
            }
            vistos.push(item.downgrade());
        }
    }
    if capa.is_none() && PANTALLAS.contains(&vista) {
        teclado::quitar_foco(&a.ui);
        let faltan = teclado::faltan_acciones(&a.ui, false);
        if !faltan.is_empty() {
            return Err(format!("Tab no llegó a {faltan:?}"));
        }
    }
    for t in secuencia {
        let antes = item_con_foco(&a.ui).map(|i| i.downgrade());
        pulsar(&a.ui, *t);
        let ahora = item_con_foco(&a.ui);
        foco_ok(&a.ui, antes.and_then(|w| w.upgrade()) != ahora)
            .map_err(|e| format!("tras {t:?}: {e}"))?;
    }
    Ok(())
}

/// The components with their own ring that can be disabled (they have `enabled` or
/// equivalent) appear disabled in some of the previous scenes, and there `foco_ok` checks
/// that Tab does not reach them. Without this, a fixed `enabled: true` in the ring of one of
/// them would go unnoticed because no scene has it turned off. `Checkbox`, `SegmentedIcons`
/// and `OutlinedIconButton` have no `enabled`: there is no way to turn them off.
fn deshabilitados_cubiertos() {
    let vistos = DESHABILITADOS.with(|d| d.borrow().clone());
    let faltan: Vec<&str> = [
        "FilledButton",
        "OutlinedButton",
        "TextButton",
        "PlayButton",
        "JoinButton",
    ]
    .into_iter()
    .filter(|t| !vistos.contains(*t))
    .collect();
    assert!(
        faltan.is_empty(),
        "ninguna escena tiene deshabilitado un {faltan:?} (vistos: {vistos:?}): su anillo no se prueba"
    );
}

// ---- B120 B121: capas modales ----------------------------------------------

/// Steps at most to go around a layer with Tab: more means it does not come back.
const VUELTA_MAX: usize = 60;

/// Opens the layer (and the confirmation on top, if it has one). Returns the scope of the
/// layer and that of the top one (the same if there is no other on top). They are weak
/// references: a strong one would keep an already closed layer alive.
fn abrir_capa(capa: &Capa, a: &App) -> Result<(ItemWeak, ItemWeak), String> {
    let nombre = capa.nombre;
    (capa.abrir)(a);
    settle();
    if !(capa.abierta)(a) {
        return Err(format!("{nombre}: no se abrió"));
    }
    let base = ambito(&a.ui).ok_or(format!("{nombre}: al abrir, el foco no está en una capa"))?;
    anotar_deshabilitados(&a.ui);
    let mut cima = base.clone();
    if let Some(e) = &capa.encima {
        (e.abrir)(a);
        settle();
        if !(e.abierta)(a) {
            return Err(format!("{nombre}: no se abrió la confirmación"));
        }
        cima = ambito(&a.ui).ok_or(format!(
            "{nombre}: al abrir la confirmación, el foco no está en una capa"
        ))?;
        if cima.upgrade() == base.upgrade() {
            return Err(format!(
                "{nombre}: la confirmación no tiene su propio ámbito"
            ));
        }
    }
    Ok((base, cima))
}

/// The top one is open (the confirmation, if there is one).
fn arriba_abierta(capa: &Capa, a: &App) -> bool {
    match &capa.encima {
        Some(e) => (e.abierta)(a),
        None => (capa.abierta)(a),
    }
}

/// Goes around the layer with `tecla` (Tab or Shift+Tab): first until it comes back to where
/// it started (the layer's stops) and then two more than it has, in case it goes past the
/// last control. The focus never leaves `cima`.
fn vuelta(a: &App, nombre: &str, cima: &ItemWeak, tecla: Tecla) -> Result<(), String> {
    let inicio = item_con_foco(&a.ui).ok_or(format!("{nombre}: sin foco antes de {tecla:?}"))?;
    let mut paradas = None;
    for paso in 1..=VUELTA_MAX + 2 {
        pulsar(&a.ui, tecla);
        let item = item_con_foco(&a.ui).ok_or(format!(
            "{nombre}: tras {tecla:?} nº {paso} nadie tiene el foco"
        ))?;
        if !dentro(&item, cima) {
            return Err(format!(
                "{nombre}: {tecla:?} nº {paso} sacó el foco de la capa: {:?}",
                teclado::focused(&a.ui)
            ));
        }
        foco_ok(&a.ui, true).map_err(|e| format!("{nombre}: {tecla:?} nº {paso}: {e}"))?;
        if paradas.is_none() && item == inicio {
            paradas = Some(paso);
        }
        // Once the round is done, two more steps.
        if paradas.is_some_and(|n| paso >= n + 2) {
            return Ok(());
        }
    }
    Err(format!(
        "{nombre}: {tecla:?} no da la vuelta a la capa en {VUELTA_MAX} pasos"
    ))
}

/// The key that closes the very top is one of those that should: Esc always (confirmations
/// are dismissed); Enter and Space with a button focused, and Enter also in a confirmation
/// that is not a delete one; the repeated Enter never.
fn cierra_con(tipo: Tipo, t: Tecla, boton: bool) -> bool {
    tipo != Tipo::Otra
        && match t {
            Esc => true,
            Intro => boton || tipo == Tipo::Acepta,
            Espacio => boton,
            _ => false,
        }
}

/// A key on the layer: it does not close the layer below, it does not close the confirmation
/// except as it should, and the focus stays inside the top one. `Ok(true)` if the layer
/// (with nothing below) closed properly and the case ends there.
fn tecla_en_capa(
    capa: &Capa,
    a: &App,
    t: Tecla,
    base: &ItemWeak,
    cima: &mut ItemWeak,
) -> Result<bool, String> {
    let nombre = capa.nombre;
    let arriba_antes = arriba_abierta(capa, a);
    let boton = teclado::focused(&a.ui).is_some_and(|f| f.rol == "Button");
    pulsar(&a.ui, t);
    if !(capa.abierta)(a) {
        if capa.encima.is_none() && cierra_con(capa.tipo, t, boton) {
            return foco_ok(&a.ui, false)
                .map(|()| true)
                .map_err(|e| format!("{nombre}: tras cerrar: {e}"));
        }
        return Err(match capa.encima {
            None => format!(
                "{nombre}: {t:?} cerró la capa (botón enfocado: {boton}, confirmación: {:?})",
                capa.tipo
            ),
            Some(_) => format!("{nombre}: {t:?} cerró la capa de abajo"),
        });
    }
    if arriba_antes && !arriba_abierta(capa, a) {
        // Closing it is valid with Esc or with Enter or Space on a button; with the focus anywhere
        // else, or with the repeated key, it is not.
        if !cierra_con(capa.tipo, t, boton) {
            return Err(format!(
                "{nombre}: {t:?} cerró la confirmación de borrar sin un botón enfocado"
            ));
        }
        *cima = base.clone();
    }
    let item = item_con_foco(&a.ui).ok_or(format!("{nombre}: tras {t:?} nadie tiene el foco"))?;
    if !dentro(&item, cima) {
        return Err(format!(
            "{nombre}: tras {t:?} el foco salió de la capa: {:?}",
            teclado::focused(&a.ui)
        ));
    }
    foco_ok(&a.ui, false).map_err(|e| format!("{nombre}: tras {t:?}: {e}"))?;
    Ok(false)
}

/// Esc closes the top one and nothing else, and the layer closes with Esc (or not, if it is
/// not dismissible), leaving the focus on something that is seen.
fn cerrar_capa(capa: &Capa, a: &App, base: &ItemWeak) -> Result<(), String> {
    let nombre = capa.nombre;
    if capa.encima.is_some() && arriba_abierta(capa, a) {
        teclado::esc(&a.ui);
        if arriba_abierta(capa, a) {
            return Err(format!("{nombre}: Esc no cierra la confirmación"));
        }
        if !(capa.abierta)(a) {
            return Err(format!("{nombre}: Esc cerró también la capa de abajo"));
        }
        for t in [None, Some(Tab), Some(MayusTab)] {
            if let Some(t) = t {
                pulsar(&a.ui, t);
            }
            let item = item_con_foco(&a.ui).ok_or(format!(
                "{nombre}: al cerrar la confirmación ({t:?}) nadie tiene el foco"
            ))?;
            if !dentro(&item, base) {
                return Err(format!(
                    "{nombre}: al cerrar la confirmación ({t:?}) el foco no está en la capa de abajo: {:?}",
                    teclado::focused(&a.ui)
                ));
            }
        }
    }
    teclado::esc(&a.ui);
    if capa.descartable {
        if (capa.abierta)(a) {
            return Err(format!("{nombre}: Esc no cierra la capa"));
        }
    } else {
        if !(capa.abierta)(a) {
            return Err(format!("{nombre}: Esc cerró una capa que no se descarta"));
        }
        let item = item_con_foco(&a.ui).ok_or(format!("{nombre}: tras Esc nadie tiene el foco"))?;
        if !dentro(&item, base) {
            return Err(format!("{nombre}: tras Esc el foco salió de la capa"));
        }
    }
    foco_ok(&a.ui, false).map_err(|e| format!("{nombre}: tras cerrar: {e}"))
}

/// A case for one layer: with `fijo`, before the keys, the usual checks (repeated Enter,
/// Space and the whole round with Tab and Shift+Tab); and at the end, the keys given and
/// Esc.
fn caso_capa(capa: &Capa, fijo: bool, secuencia: &[Tecla]) -> Result<(), String> {
    let a = app(Route::Instances);
    let (base, mut cima) = abrir_capa(capa, &a)?;
    let confirma = capa.tipo != Tipo::Otra;
    if fijo {
        // The focus is on the layer, not on a button: neither repeated Enter nor Space activate
        // anything.
        if confirma {
            for t in [IntroRepetido, Espacio] {
                if tecla_en_capa(capa, &a, t, &base, &mut cima)? {
                    return Ok(());
                }
            }
        }
        vuelta(&a, capa.nombre, &cima, Tab)?;
        vuelta(&a, capa.nombre, &cima, MayusTab)?;
        // After the two rounds the focus is where it started: on the layer.
        if confirma && tecla_en_capa(capa, &a, Intro, &base, &mut cima)? {
            return Ok(());
        }
    }
    // The activating keys are only tested where there is a confirmation: on the other layers
    // they would change the layer midway.
    for t in secuencia
        .iter()
        .copied()
        .filter(|t| confirma || !matches!(t, Intro | IntroRepetido | Espacio | Esc))
    {
        // Once the confirmation on top is closed, what is below (a panel with its accounts, the
        // Papelera) is no longer a confirmation: Enter and Space would do their thing.
        if capa.encima.is_some()
            && !arriba_abierta(capa, &a)
            && matches!(t, Intro | IntroRepetido | Espacio | Esc)
        {
            continue;
        }
        if tecla_en_capa(capa, &a, t, &base, &mut cima)? {
            return Ok(());
        }
    }
    cerrar_capa(capa, &a, &base)
}

/// For every modal layer (the usual ones and the delete confirmations, alone or on top of
/// another) and every key sequence: the focus does not leave the top layer; Enter (with or
/// without repetition) and Space do not accept a delete confirmation except with a button
/// focused; when the top one closes, the focus goes back to the one below; and Esc closes
/// the top layer and nothing else, leaving the focus on something visible.
fn capas_modales() {
    let n_capas = capas().len();
    // Tab and Shift+Tab weigh more: it is what takes the focus out of the layer. Enter, Space
    // and repeated Enter, what is to be tested in the confirmations.
    let tecla = prop_oneof![
        8 => select(vec![Tab, MayusTab]),
        3 => select(vec![Arriba, Abajo, Izquierda, Derecha, Inicio, Fin]),
        5 => select(vec![Intro, IntroRepetido, Espacio]),
        1 => Just(Esc),
    ];
    probar(
        "capas modales",
        24,
        (0..n_capas, vec(tecla, 0..=10)),
        |(i, secuencia)| caso_capa(&capas()[i], false, &secuencia),
    );
}

/// The same, one by one and without randomness: each layer in the table makes the whole
/// round with Tab and Shift+Tab without leaving it, and every confirmation refuses repeated
/// Enter and Space (and Enter, if it is a delete one) without a button focused. This way a
/// layer that comes out of the table does not depend on randomness choosing it.
fn capas_una_por_una() {
    let fallos: Vec<String> = capas()
        .iter()
        .filter_map(|c| caso_capa(c, true, &[]).err())
        .collect();
    assert!(
        fallos.is_empty(),
        "capas una por una, {} fallos:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

/// The layers in the table cover those in the .slint. A layer is a component that inherits
/// from `ModalScope`, `FormDialog` or `ConfirmDialog`, or a direct use of one of them (except
/// inside the definition of these themselves, which build on one another). They are counted
/// across all the .slint files at once, not per file or by name: moving a layer to another
/// file or renaming it changes nothing, and a new layer makes this fail until it is added to
/// `capas()`. A layer that does not go through these bases is not detected here, but it
/// would not have the Tab trap or the Esc that `ModalScope` gives all the others either.
fn capas_cubren_el_slint() {
    use std::path::Path;
    const BASES: [&str; 3] = ["ModalScope", "FormDialog", "ConfirmDialog"];
    fn archivos(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                archivos(&p, out);
            } else if p.extension().is_some_and(|x| x == "slint") {
                out.push(p);
            }
        }
    }
    let raiz = Path::new(env!("CARGO_MANIFEST_DIR")).join("slint");
    let mut todos = Vec::new();
    archivos(&raiz, &mut todos);
    todos.sort();
    let mut hallados: Vec<String> = Vec::new();
    for p in todos {
        let rel = p
            .strip_prefix(&raiz)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let texto = std::fs::read_to_string(&p).unwrap();
        // The top-level component (it starts at column 0) we are in.
        let mut dentro_de_una_base = false;
        for (n, linea) in texto.lines().enumerate() {
            let l = linea.trim();
            if l.starts_with("//") {
                continue;
            }
            // Any top-level declaration closes the previous one.
            if !l.is_empty() && !l.starts_with('}') && !linea.starts_with(char::is_whitespace) {
                dentro_de_una_base = false;
            }
            let decl = l
                .strip_prefix("export ")
                .unwrap_or(l)
                .strip_prefix("component ")
                .filter(|_| !linea.starts_with(char::is_whitespace));
            if let Some(resto) = decl {
                let nombre = resto.split_whitespace().next().unwrap_or("");
                dentro_de_una_base = BASES.contains(&nombre) || nombre == "ModalScope";
                let padre = resto.split_once(" inherits ").map(|(_, p)| p.trim_start());
                if !dentro_de_una_base
                    && padre.is_some_and(|p| BASES.iter().any(|b| p.starts_with(b)))
                {
                    hallados.push(format!("{rel}:{}: {l}", n + 1));
                }
                continue;
            }
            if dentro_de_una_base {
                continue;
            }
            // `ModalScope {` o `[nombre :=] [if …:] [for …:] ModalScope {`.
            let uso = l.rsplit(": ").next().unwrap_or(l).trim();
            if BASES
                .iter()
                .any(|b| uso == format!("{b} {{") || uso.starts_with(&format!("{b} {{ ")))
            {
                hallados.push(format!("{rel}:{}: {l}", n + 1));
            }
        }
    }
    let esperadas: usize = capas().iter().map(|c| c.nuevas).sum();
    assert_eq!(
        hallados.len(),
        esperadas,
        "el .slint tiene {} capas y la tabla `capas()` prueba {esperadas}: ajusta `nuevas` en `capas()`: +1 en la entrada de la capa nueva, o -1 si una capa se quitó o se unió con otra en un componente envoltorio que se usa varias veces (en ese caso, la tabla sigue probando cada uso). En el .slint:\n{}",
        hallados.len(),
        hallados.join("\n")
    );
}

// ---- B117: activation with Enter and Space ----------------------------------

#[derive(Debug, Clone, Copy)]
struct Evento {
    texto: &'static str,
    repetido: bool,
    mayus: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
}

fn evento() -> impl Strategy<Value = Evento> {
    // The activating keys without modifiers are the ones that matter: they weigh more.
    let poco = || prop::bool::weighted(0.15);
    (
        select(vec!["\n", "\n", " ", " ", "a", "\u{f702}"]),
        prop::bool::weighted(0.3),
        poco(),
        poco(),
        poco(),
        poco(),
    )
        .prop_map(|(texto, repetido, mayus, ctrl, alt, meta)| Evento {
            texto,
            repetido,
            mayus,
            ctrl,
            alt,
            meta,
        })
}

fn enviar(ui: &MainWindow, e: Evento) {
    let mods: Vec<teclado::Mod> = [
        (e.mayus, teclado::Mod::Shift),
        (e.ctrl, teclado::Mod::Ctrl),
        (e.alt, teclado::Mod::Alt),
        (e.meta, teclado::Mod::Meta),
    ]
    .into_iter()
    .filter_map(|(on, m)| on.then_some(m))
    .collect();
    if !e.repetido {
        teclado::pulsar_texto(ui, &mods, e.texto);
        return;
    }
    // A held key: the press and then its repeats.
    for m in &mods {
        ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: mod_key(*m).into(),
        });
    }
    ui.window().dispatch_event(WindowEvent::KeyPressRepeated {
        text: e.texto.into(),
    });
    ui.window().dispatch_event(WindowEvent::KeyReleased {
        text: e.texto.into(),
    });
    for m in mods.iter().rev() {
        ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: mod_key(*m).into(),
        });
    }
    settle();
}

fn mod_key(m: teclado::Mod) -> Key {
    match m {
        teclado::Mod::Shift => Key::Shift,
        teclado::Mod::Ctrl => Key::Control,
        teclado::Mod::Alt => Key::Alt,
        teclado::Mod::Meta => Key::Meta,
    }
}

/// An enabled control with the focus is activated once for each new Enter or Space (without
/// Ctrl, Alt or Meta, and without the repeat of the held key); a disabled one that keeps the
/// focus is never activated.
fn activacion_con_teclas() {
    probar(
        "activación con teclas",
        16,
        (any::<bool>(), vec(evento(), 0..=6)),
        |(habilitado, eventos)| {
            let esperadas = eventos
                .iter()
                .filter(|e| {
                    !e.repetido && !e.ctrl && !e.alt && !e.meta && matches!(e.texto, "\n" | " ")
                })
                .count();
            if habilitado {
                // «Permitir varias partidas» switch: each activation changes it and saves it.
                let a = app(Route::Settings);
                cargar_ajustes(&a);
                tab_hasta(&a.ui, 60, |f| f.etiqueta == "Permitir varias partidas")
                    .ok_or("Tab no llega al interruptor")?;
                for e in &eventos {
                    enviar(&a.ui, *e);
                }
                let guardados = a
                    .rec
                    .take()
                    .iter()
                    .filter(|x| x.starts_with("save "))
                    .count();
                if guardados != esperadas {
                    return Err(format!(
                        "el interruptor se activó {guardados} veces, se esperaban {esperadas}"
                    ));
                }
            } else {
                // «Importar» turns off with the focus on it: it does not open its menu.
                let a = app(Route::Servers);
                tab_hasta(&a.ui, 20, |f| f.etiqueta == "Importar")
                    .ok_or("Tab no llega a «Importar»")?;
                a.ui.global::<ServersState>().set_has_instances(false);
                settle();
                for e in &eventos {
                    enviar(&a.ui, *e);
                    let menu = a.ui.global::<ServersState>().get_menu();
                    if !menu.is_empty() {
                        return Err(format!(
                            "el botón deshabilitado respondió a {e:?} y abrió el menú «{menu}»"
                        ));
                    }
                }
            }
            Ok(())
        },
    );
}

// ---- B118: the click and the focus ------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Accion {
    Clic(usize),
    Tab,
    MayusTab,
    Espacio,
    Intro,
    Escribe(char),
}

fn accion() -> impl Strategy<Value = Accion> {
    prop_oneof![
        3 => (0..5usize).prop_map(Accion::Clic),
        2 => Just(Accion::Tab),
        1 => Just(Accion::MayusTab),
        2 => Just(Accion::Espacio),
        1 => Just(Accion::Intro),
        1 => select(vec!['a', 'b', ' ', '1']).prop_map(Accion::Escribe),
    ]
}

fn marcas(ui: &MainWindow) -> Vec<(String, Option<bool>)> {
    by_id(ui, "switch")
        .iter()
        .map(|e| {
            (
                e.accessible_label().unwrap_or_default().to_string(),
                e.accessible_checked(),
            )
        })
        .collect()
}

/// For every sequence of clicks, Tab, Space, Enter and text in Ajustes: Enter or Space
/// activate only the switch that has the focus (none if a text field or another control has
/// it); a click on a switch takes the focus from another control, without a ring, and does
/// not take it from a text field. If a key leaves Ajustes (Enter on the rail), it goes back
/// to it.
fn clic_y_foco() {
    probar("clic y foco", 10, vec(accion(), 1..=10), |acciones| {
        let a = app(Route::Settings);
        cargar_ajustes(&a);
        let ui = &a.ui;
        for x in acciones {
            // Enter or Space on the header's account open its panel: it closes, the model is the
            // screen's.
            if ambito(ui).is_some() {
                teclado::esc(ui);
            }
            // Enter on a rail element changes screen: it goes back to Ajustes, and the case
            // continues on the screen it claims to be.
            if ui.get_route() != Route::Settings || by_id(ui, "switch").is_empty() {
                ui.set_route(Route::Settings);
                ui.invoke_route_changed(Route::Settings);
                cargar_ajustes(&a);
                if by_id(ui, "switch").is_empty() {
                    return Err("Ajustes no tiene interruptores".into());
                }
            }
            let antes = item_con_foco(ui);
            let foco = teclado::focused(ui);
            let marcas_antes = marcas(ui);
            match x {
                Accion::Clic(i) => {
                    let sw = &by_id(ui, "switch")[i % marcas_antes.len()];
                    if sw.accessible_enabled() == Some(false) {
                        continue;
                    }
                    let etiqueta = sw.accessible_label().unwrap_or_default().to_string();
                    click(sw);
                    let Some(antes) = antes else { continue };
                    let ahora = item_con_foco(ui);
                    if antes.downcast::<TextInput>().is_some() {
                        if ahora.as_ref() != Some(&antes) {
                            return Err(format!(
                                "el clic en «{etiqueta}» le quitó el foco al campo de texto: {:?}",
                                teclado::focused(ui)
                            ));
                        }
                    } else if nombre_foco(ui) != etiqueta || anillos(ui) != 0 {
                        return Err(format!(
                            "tras el clic en «{etiqueta}» el foco está en «{}» (anillos: {})",
                            nombre_foco(ui),
                            anillos(ui)
                        ));
                    }
                }
                Accion::Tab => teclado::tab(ui),
                Accion::MayusTab => teclado::shift_tab(ui),
                Accion::Espacio | Accion::Intro | Accion::Escribe(_) => {
                    match x {
                        Accion::Espacio => teclado::espacio(ui),
                        Accion::Intro => teclado::enter(ui),
                        Accion::Escribe(c) => teclado::pulsar_texto(ui, &[], &c.to_string()),
                        _ => unreachable!(),
                    }
                    let cambiados: Vec<&str> = marcas(ui)
                        .iter()
                        .zip(&marcas_antes)
                        .filter(|(d, a)| d.1 != a.1)
                        .map(|(d, _)| {
                            marcas_antes
                                .iter()
                                .find(|a| a.0 == d.0)
                                .map_or("?", |a| a.0.as_str())
                        })
                        .collect();
                    let esperado: Vec<&str> = match (&x, &foco) {
                        (Accion::Escribe(_), _) => vec![],
                        (_, Some(f)) if f.rol == "Switch" => vec![f.etiqueta.as_str()],
                        _ => vec![],
                    };
                    if cambiados != esperado {
                        return Err(format!(
                            "{x:?} con el foco en {:?} cambió {cambiados:?}, se esperaba {esperado:?}",
                            foco.as_ref().map(|f| f.nombre())
                        ));
                    }
                }
            }
        }
        Ok(())
    });
}

#[derive(Debug, Clone, Copy)]
enum Campo {
    /// `LabeledField` of the «cuenta sin conexión» dialog, with the «Añadir» button.
    Cuenta,
    /// `TextField` of the Instancias search box, with the «Lista» button.
    BuscadorInstancias,
    /// `TextField` of the Contenido search box, with the «Modpacks» button.
    BuscadorContenido,
}

/// If the focused control disappears (Enter or Space on «Cancelar» closes the dialog), a
/// field that takes focus afterwards keeps it however many clicks are made on a button: what
/// is typed still reaches the field. It holds for a dialog's field (`LabeledField`) and for a
/// search box's (`TextField`).
fn campo_conserva_el_foco() {
    let letras = || "[a-z]{1,2}";
    probar(
        "campo conserva el foco",
        6,
        (
            select(vec![
                Campo::Cuenta,
                Campo::BuscadorInstancias,
                Campo::BuscadorContenido,
            ]),
            any::<bool>(),
            letras(),
            "[a-z0-9_]{3,6}",
            1..=3usize,
        ),
        |(campo, espacio, s1, s2, clics)| {
            let (ruta, boton) = match campo {
                Campo::Cuenta => (Route::Home, "Añadir"),
                Campo::BuscadorInstancias => (Route::Instances, "Lista"),
                Campo::BuscadorContenido => (Route::Content, "Modpacks"),
            };
            let a = app(ruta);
            if matches!(campo, Campo::BuscadorContenido) {
                a.content.shown();
                settle();
            }
            a.ui.set_close_dialog_open(true);
            settle();
            tab_hasta(&a.ui, 120, |f| f.nombre() == "Cancelar")
                .ok_or("Tab no llega a «Cancelar»")?;
            if espacio {
                teclado::espacio(&a.ui);
            } else {
                teclado::enter(&a.ui);
            }
            if a.ui.get_close_dialog_open() {
                return Err("el diálogo no se cerró".into());
            }
            // The field takes the focus now that the focused button no longer exists.
            match campo {
                Campo::Cuenta => {
                    a.ui.global::<AccountsState>().invoke_add_offline();
                    settle();
                }
                // With a click: Tab would go through other controls, and when leaving each one the
                // ring turns off by itself; a click does not.
                Campo::BuscadorInstancias | Campo::BuscadorContenido => {
                    click(&by_id(&a.ui, "search")[0]);
                    if !teclado::focused(&a.ui).is_some_and(|f| f.elemento.starts_with("TextInput"))
                    {
                        return Err(format!(
                            "{campo:?}: el clic en el buscador no le dio el foco: {:?}",
                            teclado::focused(&a.ui)
                        ));
                    }
                }
            }
            let en_campo = |a: &App| {
                item_con_foco(&a.ui).and_then(|i| {
                    i.downcast::<TextInput>()
                        .map(|t| t.as_pin_ref().text().to_string())
                })
            };
            for c in s1.chars() {
                teclado::pulsar_texto(&a.ui, &[], &c.to_string());
            }
            for _ in 0..clics {
                ElementHandle::find_by_accessible_label(&a.ui, boton)
                    .next()
                    .ok_or(format!("no hay botón «{boton}»"))?
                    .mock_single_click(PointerEventButton::Left);
                settle();
                let f = teclado::focused(&a.ui);
                if !f
                    .as_ref()
                    .is_some_and(|f| f.elemento.starts_with("TextInput"))
                {
                    return Err(format!(
                        "{campo:?}: el clic en «{boton}» le quitó el foco al campo: {f:?}"
                    ));
                }
            }
            if let Campo::Cuenta = campo {
                let pedido = a.rec.take();
                if !pedido.is_empty() {
                    return Err(format!("con un nombre corto no se pide nada: {pedido:?}"));
                }
            }
            for c in s2.chars() {
                teclado::pulsar_texto(&a.ui, &[], &c.to_string());
            }
            if let Campo::Cuenta = campo {
                teclado::enter(&a.ui);
                let esperado = format!("offline {s1}{s2}");
                let hecho = a.rec.take();
                if hecho != [esperado.clone()] {
                    return Err(format!("se esperaba {esperado:?} y se pidió {hecho:?}"));
                }
            } else {
                let esperado = format!("{s1}{s2}");
                match en_campo(&a) {
                    Some(t) if t == esperado => {}
                    otro => {
                        return Err(format!(
                            "{campo:?}: el campo tiene {otro:?} y se escribió {esperado:?}"
                        ));
                    }
                }
            }
            Ok(())
        },
    );
}

// ---- Groups and lists of the live tree -------------------------------------------

const FLECHAS: [Tecla; 6] = [Arriba, Abajo, Izquierda, Derecha, Inicio, Fin];

/// Puts the focus on the ring as Tab would (with the ring in view).
fn enfocar(ui: &MainWindow, anillo: &ItemRc) {
    WindowInner::from_pub(ui.window()).set_focus_item(anillo, true, FocusReason::TabNavigation);
    settle();
}

/// The sets of visible elements whose first type is `tipo` (`InstanceCard`, `RailItem`;
/// several, separated by `|`, if a group mixes types), in tree order. A named component is
/// a single set, wherever it is: the rail hangs from two containers and is a single group.
/// Bare `ListCell` and `GroupItem` (those of a screen's `for`, without a component of their
/// own) are separated by what contains them.
fn conjuntos(ui: &MainWindow, tipo: &str) -> Vec<Vec<ItemRc>> {
    let todos = buscar(ui, &|i| {
        i.is_visible()
            && tipos(i)
                .first()
                .is_some_and(|t| tipo.split('|').any(|n| n == t))
    });
    if todos.is_empty() {
        return vec![];
    }
    if !matches!(tipo, "ListCell" | "GroupItem") {
        return vec![todos];
    }
    let mut por_padre: Vec<(Option<ItemRc>, Vec<ItemRc>)> = Vec::new();
    for it in todos {
        let padre = it.parent_item(ParentItemTraversalMode::StopAtPopups);
        match por_padre.iter_mut().find(|(p, _)| *p == padre) {
            Some((_, v)) => v.push(it),
            None => por_padre.push((padre, vec![it])),
        }
    }
    por_padre.into_iter().map(|(_, v)| v).collect()
}

fn posicion(item: &ItemRc) -> (f32, f32) {
    let p = i_slint_core::builtin_functions::item_absolute_position(item.clone());
    (p.x, p.y)
}

/// The own rings of each element, or the failure of not having them.
fn anillos_de(elementos: &[ItemRc]) -> Result<Vec<ItemRc>, String> {
    elementos
        .iter()
        .map(|c| {
            anillo_de(c).ok_or(format!(
                "«{}» ({}) no tiene anillo de foco propio",
                etiqueta_de(c),
                tipos(c).join(" < ")
            ))
        })
        .collect()
}

fn foco_en(ui: &MainWindow, esperado: &ItemRc) -> bool {
    item_con_foco(ui).as_ref() == Some(esperado) && anillos(ui) == 1
}

// ---- B127: grupos de opciones -------------------------------------------------

/// The groups that are tested: the view that shows them, the type of their elements and how
/// many groups of that type (of 2 or more elements) are expected. Across all the views come
/// out all the `GroupItem`s of the UI: the rail, the detail tabs, the content types, an
/// instance's content filter, the «Contenido» and «Skins» selectors,
/// and in Ajustes the styles (`StyleOption`) and the accent of Grafito (`ModeChip` and
/// `Swatch` are a single group; the background, with its «Elegir imagen…» button, is tested in
/// `aspecto_con_teclado`, and the loaders of «Nueva instancia» in
/// `crear_instancia_con_teclado`). The index of Ajustes (`SectionItem`) has its own test,
/// `indice_de_ajustes`: after choosing in it, Tab goes into the section and Shift+Tab does not
/// come back. If an expected group does not come out, the property tests nothing.
const GRUPOS: [(Vista, &str, usize); 10] = [
    (Vista::Inicio, "RailItem", 1),
    (Vista::Contenido, "Pill", 1),
    (Vista::Contenido, "GroupItem", 1),
    (Vista::SkinsConCuenta, "GroupItem", 2),
    (Vista::Ajustes, "StyleOption", 1),
    (Vista::Ajustes, "ModeChip|Swatch", 1),
    (Vista::PestanaContenido, "TabItem", 1),
    (Vista::PestanaContenido, "Pill", 1),
    (Vista::PestanaMundos, "TabItem", 1),
    (Vista::PestanaRegistros, "TabItem", 1),
];

/// For each group, with every sequence of arrows, Home and End: a single option is a Tab
/// stop (the active one); the arrows of the group's axis move the selection with wraparound
/// and the focus goes with it (with a ring), always being the only stop; Home and End go to
/// the extremes; those of the other axis do nothing; and after leaving with Tab, Shift+Tab
/// goes back to the active one.
fn grupos_de_opciones() {
    // A fixed sequence that goes all the way around and then randomness.
    let fija = vec![
        Fin, Abajo, Derecha, Inicio, Izquierda, Arriba, Fin, Derecha, Abajo,
    ];
    let mut fallos: Vec<String> = Vec::new();
    for (vista, tipo, esperados) in GRUPOS {
        // Ajustes, taller: at 800 the appearance is below the fold.
        let alto = if vista == Vista::Ajustes {
            1800.0
        } else {
            800.0
        };
        let e = montar_con_alto(vista, true, alto);
        if tipo == "ModeChip|Swatch" {
            // Shard, the default, keeps its amber and has no accent row: Grafito has one.
            let grafito = shard_ui::theme::Style::ALL
                .iter()
                .position(|s| *s == shard_ui::theme::Style::Graphite)
                .unwrap();
            e.a.ui
                .global::<shard_ui::SettingsState>()
                .invoke_style_changed(grafito as i32);
            settle();
        }
        let grupos: Vec<Vec<ItemRc>> = conjuntos(&e.a.ui, tipo)
            .into_iter()
            .filter(|g| g.len() >= 2)
            .collect();
        if grupos.len() < esperados {
            fallos.push(format!(
                "{vista:?}: se esperaban {esperados} grupos de {tipo} y hay {}",
                grupos.len()
            ));
            continue;
        }
        let correr = |secuencia: &[Tecla]| -> Result<(), String> {
            for g in &grupos {
                recorrer_grupo(&e.a.ui, g, secuencia)
                    .map_err(|m| format!("{vista:?} ({tipo} x{}): {m}", g.len()))?;
            }
            Ok(())
        };
        if let Err(m) = correr(&fija) {
            fallos.push(m);
            continue;
        }
        let r = atrapar(|| {
            probar(
                &format!("grupos de opciones, {vista:?} {tipo}"),
                3,
                teclas(&FLECHAS, 8),
                |secuencia| correr(&secuencia),
            )
        });
        if let Err(m) = r {
            fallos.push(m);
        }
    }
    assert!(
        fallos.is_empty(),
        "{} grupos fallan:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

fn recorrer_grupo(ui: &MainWindow, miembros: &[ItemRc], secuencia: &[Tecla]) -> Result<(), String> {
    let n = miembros.len();
    let rings = anillos_de(miembros)?;
    let activa = |rings: &[ItemRc]| -> Result<usize, String> {
        let on: Vec<usize> = (0..n)
            .filter(|i| habilitado_solo_el_anillo(&rings[*i]))
            .collect();
        match on[..] {
            [i] => Ok(i),
            _ => Err(format!(
                "hay {} opciones que son parada de Tab y debería haber una",
                on.len()
            )),
        }
    };
    let mut modelo = activa(&rings)?;
    // Vertical if they are stacked in a column; otherwise, in a row (or rows).
    let (x0, _) = posicion(&miembros[0]);
    let vertical = miembros.iter().all(|m| (posicion(m).0 - x0).abs() < 1.0);
    let (siguiente, anterior) = if vertical {
        (Abajo, Arriba)
    } else {
        (Derecha, Izquierda)
    };
    enfocar(ui, &rings[modelo]);
    for t in secuencia {
        modelo = match *t {
            Inicio => 0,
            Fin => n - 1,
            t if t == siguiente => (modelo + 1) % n,
            t if t == anterior => (modelo + n - 1) % n,
            _ => modelo,
        };
        pulsar(ui, *t);
        if !foco_en(ui, &rings[modelo]) {
            return Err(format!(
                "tras {t:?} el foco está en «{}» (anillos: {}) y se esperaba «{}»",
                nombre_foco(ui),
                anillos(ui),
                etiqueta_de(&miembros[modelo])
            ));
        }
        let ahora = activa(&rings).map_err(|m| format!("tras {t:?}: {m}"))?;
        if ahora != modelo {
            return Err(format!(
                "tras {t:?} la opción activa es «{}» y se esperaba «{}»",
                etiqueta_de(&miembros[ahora]),
                etiqueta_de(&miembros[modelo])
            ));
        }
    }
    // One stop per group: Tab leaves and Shift+Tab goes back to the active one.
    teclado::tab(ui);
    if item_con_foco(ui).is_some_and(|i| rings.contains(&i)) {
        return Err(format!(
            "Tab no sale del grupo, sigue en «{}»",
            nombre_foco(ui)
        ));
    }
    teclado::shift_tab(ui);
    if item_con_foco(ui).as_ref() != Some(&rings[modelo]) {
        return Err(format!(
            "Shift+Tab volvió a «{}», la activa es «{}»",
            nombre_foco(ui),
            etiqueta_de(&miembros[modelo])
        ));
    }
    Ok(())
}

/// The ring is enabled (it is a Tab stop).
fn habilitado_solo_el_anillo(anillo: &ItemRc) -> bool {
    anillo
        .downcast::<FocusScope>()
        .is_some_and(|f| f.as_pin_ref().enabled())
}

// ---- B128: tarjetas y filas ----------------------------------------------------

/// The instance stops running: with the game session open, the backups (and other rows) are
/// disabled and do not take focus.
fn sin_partida(e: &Escena) {
    e.a.ctl
        .set_phase("survival-amigos", shard_ui::instances::Phase::Idle);
    settle();
}

/// Window height for the lists: so that all the rows fit.
const ALTO_DE_LISTAS: f32 = 1800.0;

/// The lists that are tested: the view, the type of their cells (bare `ListCell`, the server
/// rows of Inicio), whether Enter on a cell opens its instance (`abre`) and whether the cell
/// is clicked with the mouse (`clic`: only those with a `TouchArea` on the cell; the other
/// rows only have their buttons). Across all of them come out the `ListCell`s of the UI with
/// data: Inicio (recent and servers), Instancias (cards and rows), Contenido, Servidores,
/// the Papelera and the worlds, backups and content of an instance. The hero's instance
/// selector (a popup window) has its own property, `selector_del_heroe`.
const LISTAS: [(Vista, &str, bool, bool); 10] = [
    (Vista::Inicio, "RecentRow", true, true),
    (Vista::Inicio, "ListCell", false, false),
    (Vista::Instancias, "InstanceCard", true, true),
    (Vista::InstanciasFilas, "InstanceRow", true, true),
    (Vista::Contenido, "ProjectCard", false, true),
    (Vista::Servidores, "ServerCardView", false, false),
    (Vista::Papelera, "TrashRow", false, false),
    (Vista::PestanaContenido, "RowView", false, false),
    (Vista::PestanaMundos, "WorldCard", false, true),
    (Vista::PestanaCopias, "BackupRow", false, false),
];

/// For each list and every sequence of arrows, Home and End: the focus goes to the cell a
/// grid model says (with the columns that are really painted, and with the ring); Enter
/// opens the instance in the ones that are instances; and a click on a cell takes the focus
/// from the control that had it.
fn listas_y_tarjetas() {
    let fija = vec![Fin, Arriba, Inicio, Abajo, Derecha, Izquierda, Abajo, Fin];
    let mut fallos: Vec<String> = Vec::new();
    for (vista, tipo, _, _) in LISTAS {
        let e = montar_con_alto(vista, true, ALTO_DE_LISTAS);
        sin_partida(&e);
        let listas: Vec<Vec<ItemRc>> = conjuntos(&e.a.ui, tipo)
            .into_iter()
            .filter(|l| l.len() >= 2)
            .collect();
        if listas.is_empty() {
            fallos.push(format!(
                "{vista:?}: no hay una lista de {tipo} con 2 o más celdas"
            ));
            continue;
        }
        let correr = |inicio: usize, secuencia: &[Tecla]| -> Result<(), String> {
            for l in &listas {
                recorrer_lista(&e.a.ui, l, inicio, secuencia)
                    .map_err(|m| format!("{vista:?} ({tipo} x{}): {m}", l.len()))?;
            }
            Ok(())
        };
        if let Err(m) = correr(0, &fija) {
            fallos.push(m);
            continue;
        }
        let r = atrapar(|| {
            probar(
                &format!("listas y tarjetas, {vista:?} {tipo}"),
                3,
                (0..8usize, teclas(&FLECHAS, 10)),
                |(inicio, secuencia)| correr(inicio, &secuencia),
            )
        });
        if let Err(m) = r {
            fallos.push(m);
        }
    }
    assert!(
        fallos.is_empty(),
        "{} listas fallan:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

/// In each list, in a new window: Enter opens the instance (those that are instances) and a
/// click on a cell takes the focus from another control.
fn listas_intro_y_clic() {
    let mut fallos: Vec<String> = Vec::new();
    for (vista, tipo, abre, clic) in LISTAS {
        if abre && let Err(m) = intro_abre_la_instancia(vista, tipo) {
            fallos.push(format!("{vista:?} ({tipo}): {m}"));
        }
        if clic && let Err(m) = clic_se_lleva_el_foco(vista, tipo) {
            fallos.push(format!("{vista:?} ({tipo}): {m}"));
        }
    }
    assert!(
        fallos.is_empty(),
        "{} listas fallan:\n{}",
        fallos.len(),
        fallos.join("\n")
    );
}

fn recorrer_lista(
    ui: &MainWindow,
    celdas: &[ItemRc],
    inicio: usize,
    secuencia: &[Tecla],
) -> Result<(), String> {
    let total = celdas.len();
    let rings = anillos_de(celdas)?;
    // The columns that are painted: the cells of the first row.
    let (_, y0) = posicion(&celdas[0]);
    let columnas = celdas
        .iter()
        .filter(|c| (posicion(c).1 - y0).abs() < 1.0)
        .count()
        .max(1);
    let mut modelo = inicio % total;
    enfocar(ui, &rings[modelo]);
    // In a single row, Up and Down have nowhere to go: what they do there is not part of what
    // is tested.
    let una_fila = columnas == total;
    for t in secuencia {
        if una_fila && matches!(t, Arriba | Abajo) {
            continue;
        }
        modelo = match *t {
            Inicio => 0,
            Fin => total - 1,
            Abajo => (modelo + columnas).min(total - 1),
            Arriba => modelo.saturating_sub(columnas),
            Izquierda => modelo.saturating_sub(1),
            Derecha => (modelo + 1).min(total - 1),
            _ => modelo,
        };
        pulsar(ui, *t);
        if !foco_en(ui, &rings[modelo]) {
            return Err(format!(
                "({columnas} columnas, {total} elementos): tras {t:?} el foco está en «{}» (anillos: {}) y se esperaba «{}»",
                nombre_foco(ui),
                anillos(ui),
                etiqueta_de(&celdas[modelo])
            ));
        }
    }
    Ok(())
}

/// Enter on an instance cell opens that instance.
fn intro_abre_la_instancia(vista: Vista, tipo: &str) -> Result<(), String> {
    let e = montar_con_alto(vista, true, ALTO_DE_LISTAS);
    sin_partida(&e);
    let lista = conjuntos(&e.a.ui, tipo)
        .into_iter()
        .find(|l| l.len() >= 2)
        .ok_or("no hay lista")?;
    let k = 1;
    enfocar(
        &e.a.ui,
        &anillo_de(&lista[k]).ok_or("la celda no tiene anillo")?,
    );
    teclado::enter(&e.a.ui);
    let nombre = etiqueta_de(&lista[k]);
    let esperado = fixtures::sample_instances()
        .into_iter()
        .find(|r| r.name == nombre)
        .map(|r| r.id);
    if esperado.is_none() || e.a.detail.id() != esperado {
        return Err(format!(
            "Intro en «{nombre}» abrió {:?}, se esperaba {esperado:?}",
            e.a.detail.id()
        ));
    }
    Ok(())
}

/// With the focus on another control, a click on the cell takes it (without a ring):
/// otherwise, Enter or Space would later activate that one without it being seen.
fn clic_se_lleva_el_foco(vista: Vista, tipo: &str) -> Result<(), String> {
    let e = montar_con_alto(vista, true, ALTO_DE_LISTAS);
    sin_partida(&e);
    let ui = &e.a.ui;
    let lista = conjuntos(ui, tipo)
        .into_iter()
        .find(|l| l.len() >= 2)
        .ok_or("no hay lista")?;
    teclado::quitar_foco(ui);
    teclado::tab(ui);
    let previo = item_con_foco(ui).ok_or("Tab no da el foco a nada")?;
    let celda = lista
        .iter()
        .find(|c| c.is_visible() && en_la_ventana(ui, c) && anillo_de(c).as_ref() != Some(&previo))
        .ok_or("ninguna celda a la vista")?;
    let (x, y) = posicion(celda);
    clic_en(ui, slint::LogicalPosition::new(x + 6.0, y + 6.0));
    if item_con_foco(ui).as_ref() == Some(&previo) {
        return Err(format!(
            "el clic en «{}» no le quitó el foco a «{}»",
            etiqueta_de(celda),
            nombre_foco(ui)
        ));
    }
    Ok(())
}

// ---- B023: no dead button in Inicio ---------------------------------------------

/// A capture of what a button of Inicio can change (what is seen).
fn efectos(a: &App) -> String {
    let acc = a.ui.global::<AccountsState>();
    format!(
        "{:?} panel={} offline={} login={} cierre={} parar={} detalle={:?} crear={} héroe={:?} foco={:?} menús={}",
        a.ui.get_route(),
        acc.get_panel_open(),
        acc.get_offline_open(),
        acc.get_login_open(),
        a.ui.get_close_dialog_open(),
        a.ui.global::<StopState>().get_id(),
        a.detail.id(),
        a.ui.global::<CreateInstanceState>().get_open(),
        a.ui.global::<shard_ui::HomeState>().get_hero().id,
        teclado::focused(&a.ui).map(|f| f.nombre()),
        WindowInner::from_pub(a.ui.window()).active_popups().len(),
    )
}

/// The visible and enabled buttons of Inicio, with their label and the center where it is
/// clicked. The three of the window come out and «Añadir servidor», whose effect is set by
/// `main.rs` (`ControllerActions::add_server`) and the `Recorder` does not record.
fn botones(ui: &MainWindow) -> Vec<(String, slint::LogicalPosition)> {
    use i_slint_core::accessibility::{
        AccessibleStringProperty as Prop, SupportedAccessibilityAction,
    };
    use i_slint_core::items::AccessibleRole;
    fn recorrer(item: &ItemRc, out: &mut Vec<(String, slint::LogicalPosition)>) {
        if item.is_accessible()
            && item.is_visible()
            && item.accessible_role() == AccessibleRole::Button
            && item
                .supported_accessibility_actions()
                .contains(SupportedAccessibilityAction::Default)
            && item.accessible_string_property(Prop::Enabled).as_deref() != Some("false")
        {
            let etiqueta = item
                .accessible_string_property(Prop::Label)
                .map(|s| s.to_string())
                .unwrap_or_default();
            if !["Minimizar", "Maximizar", "Cerrar", "Añadir servidor"].contains(&etiqueta.as_str())
            {
                let p = i_slint_core::builtin_functions::item_absolute_position(item.clone());
                let g = item.geometry();
                out.push((
                    etiqueta,
                    slint::LogicalPosition::new(
                        p.x + g.size.width / 2.0,
                        p.y + g.size.height / 2.0,
                    ),
                ));
            }
        }
        let mut hijo = item.first_child();
        while let Some(h) = hijo {
            recorrer(&h, out);
            hijo = h.next_sibling();
        }
    }
    let mut v = Vec::new();
    recorrer(
        &ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0),
        &mut v,
    );
    v
}

fn clic_en(ui: &MainWindow, position: slint::LogicalPosition) {
    let button = PointerEventButton::Left;
    ui.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    ui.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    ui.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    settle();
}

/// Leaves Inicio as freshly opened without creating another window: it closes menus,
/// layers and the instance detail a click may have left, and goes back to Inicio.
fn reponer(a: &App) {
    WindowInner::from_pub(a.ui.window()).close_all_popups();
    cerrar_todo(a);
    a.ui.global::<AccountsState>().set_login_open(false);
    a.detail.close();
    a.ui.set_route(Route::Home);
    a.ui.invoke_route_changed(Route::Home);
    settle();
}

/// Clicks the `k`-th visible button with that label and says whether something that is seen
/// changed or an action was requested; `None` if there is no such button.
fn clic_hace_algo(a: &App, etiqueta: &str, k: usize) -> Option<bool> {
    let (_, centro) = botones(&a.ui)
        .into_iter()
        .filter(|(e, _)| e == etiqueta)
        .nth(k)?;
    let antes = efectos(a);
    a.rec.take();
    clic_en(&a.ui, centro);
    Some(efectos(a) != antes || !a.rec.take().is_empty())
}

/// For Inicio with or without an account, with 0 to 5 instances and with or without
/// servers: a click on any visible button does something that is seen (opens a panel or a
/// dialog, changes screen, moves the focus) or requests an action.
fn botones_de_inicio() {
    probar(
        "botones de Inicio",
        4,
        (any::<bool>(), 0..=5usize, any::<bool>()),
        |(cuenta, n, servidores)| {
            let nuevo = || {
                let a = app(Route::Home);
                a.ctl
                    .set_instances(fixtures::sample_instances()[..n].to_vec());
                if !cuenta {
                    a.ctl.set_account(None);
                }
                if servidores {
                    a.ctl.set_servers(fixtures::sample_servers());
                    a.ctl.set_statuses(fixtures::sample_statuses_all());
                }
                settle();
                a
            };
            // A single window for all the buttons: after each click Inicio is restored. Those that
            // look dead are confirmed in a new window, so that what another click left does not
            // count.
            let a = nuevo();
            let mut etiquetas: Vec<(String, usize)> = Vec::new();
            for (e, _) in botones(&a.ui) {
                let k = etiquetas.iter().filter(|(x, _)| *x == e).count();
                etiquetas.push((e, k));
            }
            if etiquetas.is_empty() {
                return Err("Inicio no tiene botones".into());
            }
            let mut muertos: Vec<String> = Vec::new();
            for (etiqueta, k) in etiquetas {
                reponer(&a);
                if clic_hace_algo(&a, &etiqueta, k) == Some(true) {
                    continue;
                }
                if clic_hace_algo(&nuevo(), &etiqueta, k) == Some(false) {
                    muertos.push(format!("«{etiqueta}»"));
                }
            }
            if muertos.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "botones que no hacen nada (cuenta={cuenta}, {n} instancias): {}",
                    muertos.join(", ")
                ))
            }
        },
    );
}

/// The «Cambiar instancia» button of Inicio's hero: its center, for the click.
fn centro_del_selector(ui: &MainWindow) -> Option<slint::LogicalPosition> {
    use i_slint_core::accessibility::AccessibleStringProperty as Prop;
    let boton = buscar(ui, &|i| {
        i.is_accessible()
            && i.is_visible()
            && i.accessible_string_property(Prop::Id).as_deref() == Some("hero-picker-btn")
    })
    .into_iter()
    .next()?;
    let p = i_slint_core::builtin_functions::item_absolute_position(boton.clone());
    let g = boton.geometry();
    Some(slint::LogicalPosition::new(
        p.x + g.size.width / 2.0,
        p.y + g.size.height / 2.0,
    ))
}

/// For Inicio with 2 to 5 instances, with the hero's instance selector opened with Enter or
/// with a click: a single menu opens and Esc closes it without leaving the focus on a row
/// that is no longer there. With Enter, moreover, the focus is on the first row, the arrows
/// move through the rows without going out (Home and End go to the extremes) and Enter
/// chooses the row with the focus. With the mouse the menu does not take the focus
/// (`FocusRing::clicked` does not take it to anyone): there only the above is checked, not
/// the arrows.
fn selector_del_heroe() {
    probar(
        "selector del héroe",
        6,
        (
            2..=5usize,
            any::<bool>(),
            teclas(&[Arriba, Abajo, Inicio, Fin], 5),
        ),
        |(n, con_clic, secuencia)| {
            let abrir = |a: &App| -> Result<(), String> {
                if con_clic {
                    let centro =
                        centro_del_selector(&a.ui).ok_or("no hay botón «Cambiar instancia»")?;
                    clic_en(&a.ui, centro);
                } else {
                    tab_hasta(&a.ui, 80, |f| f.id == "hero-picker-btn")
                        .ok_or("Tab no llegó a «Cambiar instancia»")?;
                    teclado::enter(&a.ui);
                }
                Ok(())
            };
            let nuevo = || {
                let a = app(Route::Home);
                a.ctl
                    .set_instances(fixtures::sample_instances()[..n].to_vec());
                settle();
                a
            };
            let como = if con_clic { "clic" } else { "Intro" };
            let a = nuevo();
            abrir(&a)?;
            let abiertos = WindowInner::from_pub(a.ui.window()).active_popups().len();
            if abiertos != 1 {
                return Err(format!("con {como} hay {abiertos} menús abiertos, no 1"));
            }
            if con_clic {
                return cerrar_selector(&nuevo(), &abrir);
            }
            let filas = a.ui.global::<shard_ui::HomeState>().get_picker();
            let total = filas.row_count();
            let nombre = |k: usize| {
                filas
                    .row_data(k)
                    .map(|f| f.name.to_string())
                    .unwrap_or_default()
            };
            let foco = teclado::focused(&a.ui)
                .ok_or(format!("con {como} el selector se abre sin foco"))?;
            if foco.id != "picker-item" || foco.etiqueta != nombre(0) {
                return Err(format!(
                    "con {como} el foco no está en la primera fila «{}»: {foco}",
                    nombre(0)
                ));
            }
            let mut k = 0usize;
            for t in &secuencia {
                pulsar(&a.ui, *t);
                k = match t {
                    Arriba => k.saturating_sub(1),
                    Abajo => (k + 1).min(total - 1),
                    Inicio => 0,
                    _ => total - 1,
                };
                let f = teclado::focused(&a.ui)
                    .ok_or(format!("{t:?} dejó el selector sin foco (fila {k})"))?;
                if f.id != "picker-item" || f.etiqueta != nombre(k) {
                    return Err(format!(
                        "tras {secuencia:?} (abierto con {como}) el foco está en {f} y se esperaba «{}»",
                        nombre(k)
                    ));
                }
            }
            // Enter chooses the row with the focus.
            let esperado = filas
                .row_data(k)
                .map(|f| f.id.to_string())
                .unwrap_or_default();
            teclado::enter(&a.ui);
            settle();
            let heroe =
                a.ui.global::<shard_ui::HomeState>()
                    .get_hero()
                    .id
                    .to_string();
            if heroe != esperado {
                return Err(format!(
                    "Intro en la fila {k} dejó de héroe a «{heroe}» y se esperaba «{esperado}»"
                ));
            }
            cerrar_selector(&nuevo(), &abrir)
        },
    );
}

/// Opens the hero's selector, closes it with Esc and checks that no menu is left open and
/// the focus is not on one of its rows.
fn cerrar_selector(a: &App, abrir: &dyn Fn(&App) -> Result<(), String>) -> Result<(), String> {
    abrir(a)?;
    teclado::esc(&a.ui);
    settle();
    let abiertos = WindowInner::from_pub(a.ui.window()).active_popups().len();
    if abiertos != 0 {
        return Err(format!("Esc dejó {abiertos} menús abiertos"));
    }
    if teclado::focused(&a.ui).is_some_and(|f| f.id == "picker-item") {
        return Err("tras Esc el foco sigue en una fila del selector".into());
    }
    Ok(())
}
