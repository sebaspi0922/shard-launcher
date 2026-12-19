//! Propiedades de teclado (proptest) sobre el arnés de `teclado.rs`. Cada una
//! genera escenas y secuencias de teclas y afirma lo que se ve desde fuera:
//! dónde queda el foco, qué se activa, qué capa se cierra.
//!
//! Corren dentro del único `#[test]` de `teclado.rs` (el backend de pruebas
//! de Slint es de un solo hilo). Pocos casos: cada uno crea ventanas. Las de
//! grupos y listas no enumeran controles a mano: de cada vista toman del árbol
//! vivo los `GroupItem` y `ListCell` que hay y prueban todos.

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
    BackupsState, FriendsState, InstContentState, ModpackPhase, Notices, ScreenshotsState,
    WorldsState,
};
use slint::platform::{Key, WindowEvent};

/// Semilla fija y sin persistencia, para que CI sea determinista.
fn config(casos: u32) -> Config {
    Config {
        cases: casos,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 200,
        ..Config::default()
    }
}

/// Corre la propiedad; `f` devuelve el fallo como texto.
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

/// Corre `f` y devuelve su pánico como texto.
fn atrapar(f: impl FnOnce()) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    })
}

pub fn todas() {
    // Con `--nocapture` se ve lo que tarda cada una. `PROP_SOLO=<texto>` corre
    // solo las que lo llevan en el nombre. Cada una corre aunque otra falle, y
    // al final se cuentan los fallos: así una revisión ve todos de una vez.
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
    // Mira lo que vieron las dos anteriores: sola no tiene qué mirar.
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

// ---- El foco real ----------------------------------------------------------

/// Lo que hace un fotograma: recorrer el árbol deja que Slint quite lo que
/// ya no se ve (los `if`), como al pintar. Sin esto, el foco apunta a una capa
/// ya cerrada hasta que alguien la pinte.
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

/// El elemento con el foco (un `TextInput` o `FocusScope` que de verdad lo tiene).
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

/// Opacidad con la que se pinta: el producto de la de sus antepasados.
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

/// El control que contiene al elemento (el botón, el interruptor, la casilla)
/// dice por accesibilidad que está deshabilitado: lo contrario de lo que
/// hace su anillo si está bien cableado a `enabled`. Las filas de una lista
/// (rol `ListItem`) quedan fuera: se enfocan aunque no se puedan activar.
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

/// Qué tipos de componente aparecieron deshabilitados en alguna escena
/// (`deshabilitados_cubiertos` pide que estén todos los que se pueden apagar).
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

/// El elemento cae dentro de la ventana (aunque ningún antepasado lo recorte).
/// Es la que salta con los avisos siempre `visible` (B116): su botón queda
/// fuera de la ventana. Un anillo suelto a `x: -2000px` en la página de
/// Contenido no recibió el foco y no se vio, así que solo se prueba con eso.
fn en_la_ventana(ui: &MainWindow, item: &ItemRc) -> bool {
    let p = i_slint_core::builtin_functions::item_absolute_position(item.clone());
    let g = item.geometry();
    let v = ui.window().size().to_logical(ui.window().scale_factor());
    p.x < v.width && p.y < v.height && p.x + g.size.width > 0.0 && p.y + g.size.height > 0.0
}

/// El foco, si lo hay, está en algo que se ve: dentro de la ventana y del área
/// que dejan los antepasados que recortan (un `Flickable`, un `clip`), con
/// opacidad, tamaño y nombre. Si `movido` (el foco llegó ahí con una tecla),
/// además está habilitado, por su `FocusScope` y por lo que dice su control: un
/// control que se apaga con el foco puesto lo conserva, pero Tab y las flechas
/// no deben llevar a uno apagado.
fn foco_ok(ui: &MainWindow, movido: bool) -> Result<(), String> {
    let Some(item) = item_con_foco(ui) else {
        return Ok(());
    };
    let f = teclado::focused(ui).expect("hay foco");
    // `is_visible` mira la geometría contra el recorte de los antepasados que
    // recortan, no solo la bandera `visible`.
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

/// El `ModalScope` (la capa) que contiene el foco ahora.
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

// ---- Vistas y recorrido del árbol vivo ---------------------------------------

/// Una pantalla o una pestaña del detalle, ya con sus datos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Vista {
    Inicio,
    Instancias,
    InstanciasFilas,
    Contenido,
    Servidores,
    Skins,
    /// Skins con una cuenta de Microsoft y el perfil leído: sale el selector
    /// Archivo | URL, «Elegir un PNG…» y la cuenta de la cabecera.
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

/// La ventana de una vista y los controladores que la alimentan (si se
/// sueltan, la pestaña deja de reaccionar).
struct Escena {
    a: App,
    _vivos: Vec<Rc<dyn std::any::Any>>,
}

/// Monta la vista. Con `datos`: 5 instancias (una en marcha), servidores,
/// ajustes cargados, y mundos, copias y contenido en las pestañas. Sin ellos,
/// la pantalla vacía (y «Importar» apagado, sin instancias que importar).
fn montar(vista: Vista, datos: bool) -> Escena {
    montar_con_alto(vista, datos, 800.0)
}

/// Lo mismo con una ventana más o menos alta: con la de siempre, un `Flickable`
/// recorta las filas que no caben (y `is_visible` no las cuenta como lista).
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
            // Con cuenta de Microsoft y el perfil ya leído, sale la tarjeta
            // «Cambiar skin» con su selector Archivo | URL. Sin el controlador
            // de Skins, el selector se cablea como lo hace él.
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

/// Los tipos del elemento, del suyo a los que hereda (`InstanceCard`,
/// `ListCell`, `Rectangle`).
fn tipos(item: &ItemRc) -> Vec<String> {
    item.element_type_names_and_ids(0)
        .map(|t| t.iter().map(|(t, _)| t.to_string()).collect())
        .unwrap_or_default()
}

fn raiz(ui: &MainWindow) -> ItemRc {
    ItemRc::new(WindowInner::from_pub(ui.window()).component(), 0)
}

/// Todos los elementos del árbol vivo (menos lo que cuelga de ventanas
/// emergentes) que cumplen `pred`, en orden de árbol.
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

/// El `FocusRing` propio de un `ListCell` o `GroupItem`: el que está menos
/// hondo dentro de la celda (el de un botón que lleve dentro está más abajo).
/// Se reconoce por su tipo, no por el nombre que le da el .slint.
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

/// Qué es lo que hay arriba de la capa: un diálogo o menú cualquiera, una
/// confirmación de borrar (Intro solo la acepta con un botón enfocado) o una
/// confirmación que no borra (Intro la acepta aunque el foco no esté en un botón).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tipo {
    Otra,
    Borrar,
    Acepta,
}

/// Una capa modal y, si la tiene, una confirmación de borrar que se abre
/// encima de ella. `tipo` es el de lo que queda arriba del todo.
struct Capa {
    nombre: &'static str,
    abrir: fn(&App),
    abierta: fn(&App) -> bool,
    encima: Option<Encima>,
    tipo: Tipo,
    /// `false`: Esc no la cierra (inicio de sesión de Microsoft, modpack).
    descartable: bool,
    /// Capas del .slint que esta entrada prueba por primera vez: 0 si solo
    /// repite otras de la tabla (el panel de cuentas y su confirmación ya
    /// están), 1 si no. `capas_cubren_el_slint` suma estas.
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
    // Las capas que usan los mismos componentes (`ModalScope`, `FormDialog` y
    // `ConfirmDialog`) en el resto de pantallas. Si se añade una al .slint,
    // `capas_cubren_el_slint` pide sumarla aquí.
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

/// Datos y avisos de una escena (la pantalla ya está puesta por `app`).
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

/// 0 = nunca se mostró; 1 = visible; 2 = se mostró y se cerró (queda con
/// opacidad 0).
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

// ---- B115 B116 (y B117, B128): el foco nunca cae en algo que no se ve ni se apaga

/// Las vistas donde se pide que todo lo accionable sea alcanzable con Tab,
/// con los avisos a la vista o sin ellos. Las demás pestañas del detalle
/// tienen su propia comprobación en `tarjetas_y_filas`.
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

/// Para toda pantalla y pestaña del detalle, con datos o sin ellos, avisos
/// mostrados, ocultos o cerrados y una capa abierta o no: Tab y Shift+Tab dan
/// la vuelta completa pasando solo por paradas válidas (dentro de la ventana y
/// del área que dejan los antepasados que recortan, con opacidad, tamaño,
/// nombre y habilitadas, también según el control que las contiene), y con una
/// capa abierta sin salir de ella. En las vistas de `PANTALLAS`, sin capa,
/// además, todo lo accionable es alcanzable con Tab, también con avisos.
///
/// El trabajo lo hacen las escenas fijas (cada vista, con datos y avisos
/// visibles aquí; las de `PANTALLAS`, además, vacías y con los avisos cerrados en
/// `foco_visible_vacio_y_con_avisos_cerrados`), que no dependen de que el azar
/// las elija. La parte aleatoria es secundaria: mezcla teclas sobre vistas y
/// capas (sus 4 casos son pocos a propósito: cada uno monta una ventana).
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

/// Las de `PANTALLAS`, vacías y con los avisos que se mostraron y se cerraron
/// (quedan con opacidad 0).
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

/// `update` y `crash`: 0 = el aviso nunca se mostró; 1 = visible; 2 = se
/// mostró y se cerró.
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
    // Con una capa abierta, Tab y Shift+Tab dan la vuelta sin salir de ella.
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

/// Los componentes con anillo propio que se pueden deshabilitar (tienen
/// `enabled` o equivalente) aparecen deshabilitados en alguna escena de las
/// anteriores, y ahí `foco_ok` comprueba que Tab no los alcanza. Sin esto, un
/// `enabled: true` fijo en el anillo de uno de ellos pasaría desapercibido
/// porque ninguna escena lo tiene apagado. `Checkbox`, `SegmentedIcons` y
/// `OutlinedIconButton` no tienen `enabled`: no hay forma de apagarlos.
fn deshabilitados_cubiertos() {
    let vistos = DESHABILITADOS.with(|d| d.borrow().clone());
    let faltan: Vec<&str> = ["FilledButton", "OutlinedButton", "TextButton", "PlayButton"]
        .into_iter()
        .filter(|t| !vistos.contains(*t))
        .collect();
    assert!(
        faltan.is_empty(),
        "ninguna escena tiene deshabilitado un {faltan:?} (vistos: {vistos:?}): su anillo no se prueba"
    );
}

// ---- B120 B121: capas modales ----------------------------------------------

/// Pasos como mucho para dar la vuelta a una capa con Tab: más es que no vuelve.
const VUELTA_MAX: usize = 60;

/// Abre la capa (y la confirmación encima, si la tiene). Devuelve el ámbito de
/// la capa y el de la de arriba (el mismo si no hay otra encima). Son
/// referencias débiles: una fuerte mantendría viva una capa ya cerrada.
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

/// La de arriba del todo está abierta (la confirmación, si la hay).
fn arriba_abierta(capa: &Capa, a: &App) -> bool {
    match &capa.encima {
        Some(e) => (e.abierta)(a),
        None => (capa.abierta)(a),
    }
}

/// Da la vuelta a la capa con `tecla` (Tab o Shift+Tab): primero hasta volver
/// a donde empezó (las paradas de la capa) y luego dos más de las que tiene,
/// por si se pasa del último control. El foco nunca sale de `cima`.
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
        // Una vez dada la vuelta, dos pasos más.
        if paradas.is_some_and(|n| paso >= n + 2) {
            return Ok(());
        }
    }
    Err(format!(
        "{nombre}: {tecla:?} no da la vuelta a la capa en {VUELTA_MAX} pasos"
    ))
}

/// La tecla que cierra lo de arriba del todo es una de las que deben: Esc
/// siempre (las confirmaciones se descartan); Intro y Espacio con un botón
/// enfocado, e Intro además en una confirmación que no es de borrar; el Intro
/// repetido nunca.
fn cierra_con(tipo: Tipo, t: Tecla, boton: bool) -> bool {
    tipo != Tipo::Otra
        && match t {
            Esc => true,
            Intro => boton || tipo == Tipo::Acepta,
            Espacio => boton,
            _ => false,
        }
}

/// Una tecla en la capa: no cierra la capa de abajo, no cierra la confirmación
/// salvo como debe, y el foco sigue dentro de la de arriba. `Ok(true)` si la
/// capa (sin nada debajo) se cerró bien y ahí acaba el caso.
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
        // Cerrarla vale con Esc o con Intro o Espacio sobre un botón; con el
        // foco en cualquier otro sitio, o con la tecla repetida, no.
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

/// Esc cierra la de arriba y nada más, y la capa se cierra con Esc (o no, si
/// no se descarta), dejando el foco en algo que se ve.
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

/// Un caso de una capa: con `fijo`, antes de las teclas, las comprobaciones de
/// siempre (Intro repetido, Espacio y la vuelta entera con Tab y Shift+Tab); y
/// al final, las teclas que se dan y Esc.
fn caso_capa(capa: &Capa, fijo: bool, secuencia: &[Tecla]) -> Result<(), String> {
    let a = app(Route::Instances);
    let (base, mut cima) = abrir_capa(capa, &a)?;
    let confirma = capa.tipo != Tipo::Otra;
    if fijo {
        // El foco está en la capa, no en un botón: ni Intro repetido ni
        // Espacio activan nada.
        if confirma {
            for t in [IntroRepetido, Espacio] {
                if tecla_en_capa(capa, &a, t, &base, &mut cima)? {
                    return Ok(());
                }
            }
        }
        vuelta(&a, capa.nombre, &cima, Tab)?;
        vuelta(&a, capa.nombre, &cima, MayusTab)?;
        // Tras dar las dos vueltas el foco queda donde empezó: en la capa.
        if confirma && tecla_en_capa(capa, &a, Intro, &base, &mut cima)? {
            return Ok(());
        }
    }
    // Las teclas que activan solo se prueban donde hay una confirmación: en
    // las demás capas cambiarían la capa a mitad de camino.
    for t in secuencia
        .iter()
        .copied()
        .filter(|t| confirma || !matches!(t, Intro | IntroRepetido | Espacio | Esc))
    {
        // Cerrada la confirmación de encima, lo de abajo (un panel con sus
        // cuentas, la Papelera) ya no es una confirmación: Intro y Espacio
        // harían lo suyo.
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

/// Para toda capa modal (las de siempre y las confirmaciones de borrar, solas o
/// encima de otra) y toda secuencia de teclas: el foco no sale de la capa de
/// arriba; Intro (con o sin repetición) y Espacio no aceptan una confirmación
/// de borrar salvo con un botón enfocado; al cerrarse la de arriba el foco
/// vuelve a la de abajo; y Esc cierra la capa de arriba y nada más, dejando el
/// foco en algo visible.
fn capas_modales() {
    let n_capas = capas().len();
    // Tab y Shift+Tab pesan más: es lo que saca el foco de la capa. Intro,
    // Espacio e Intro repetido, lo que se quiere probar en las confirmaciones.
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

/// Lo mismo, una por una y sin azar: cada capa de la tabla da la vuelta
/// entera con Tab y con Shift+Tab sin salir de ella, y toda confirmación se
/// niega a Intro repetido y a Espacio (e Intro, si es de borrar) sin un botón
/// enfocado. Así una capa que sale de la tabla no depende de que el azar la
/// elija.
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

/// Las capas de la tabla cubren las que hay en el .slint. Una capa es un
/// componente que hereda de `ModalScope`, `FormDialog` o `ConfirmDialog`, o
/// un uso directo de uno de ellos (menos dentro de la definición de estos
/// mismos, que se apoyan unos en otros). Se cuentan en
/// todos los .slint a la vez, no por archivo ni por nombre: mover una capa de
/// archivo o renombrarla no cambia nada, y una capa nueva hace fallar esto
/// hasta que se suma a `capas()`. Una capa que no pase por estas bases no se
/// detecta aquí, pero tampoco tendría la trampa de Tab ni el Esc que
/// `ModalScope` da a todas las demás.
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
        // El componente de primer nivel (empieza en la columna 0) donde estamos.
        let mut dentro_de_una_base = false;
        for (n, linea) in texto.lines().enumerate() {
            let l = linea.trim();
            if l.starts_with("//") {
                continue;
            }
            // Cualquier declaración de primer nivel cierra la anterior.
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

// ---- B117: activación con Intro y Espacio -----------------------------------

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
    // Las teclas que activan y sin modificadores son las que importan: pesan más.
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
    // Una tecla mantenida: la pulsación y luego sus repeticiones.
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

/// Un control habilitado con el foco se activa una vez por cada Intro o
/// Espacio nuevo (sin Ctrl, Alt ni Meta, y sin la repetición de la tecla
/// mantenida); uno deshabilitado que conserva el foco no se activa nunca.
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
                // Interruptor «Permitir varias partidas»: cada activación lo cambia y lo guarda.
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
                // «Importar» se apaga con el foco puesto: no abre su menú.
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

// ---- B118: el clic y el foco -------------------------------------------------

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

/// Para toda secuencia de clics, Tab, Espacio, Intro y texto en Ajustes: Intro
/// o Espacio activan solo el interruptor que tiene el foco (ninguno si lo tiene
/// un campo de texto u otro control); un clic en un interruptor se lleva el
/// foco de otro control, sin anillo, y a un campo de texto no se lo quita.
/// Si una tecla saca de Ajustes (Intro en el raíl), se vuelve a ella.
fn clic_y_foco() {
    probar("clic y foco", 10, vec(accion(), 1..=10), |acciones| {
        let a = app(Route::Settings);
        cargar_ajustes(&a);
        let ui = &a.ui;
        for x in acciones {
            // Intro o Espacio en la cuenta de la cabecera abren su panel: se
            // cierra, el modelo es el de la pantalla.
            if ambito(ui).is_some() {
                teclado::esc(ui);
            }
            // Intro en un elemento del raíl cambia de pantalla: se vuelve a
            // Ajustes, y el caso sigue sobre la pantalla que dice ser.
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
    /// `LabeledField` del diálogo «cuenta sin conexión», con el botón «Añadir».
    Cuenta,
    /// `TextField` del buscador de Instancias, con el botón «Lista».
    BuscadorInstancias,
    /// `TextField` del buscador de Contenido, con el botón «Modpacks».
    BuscadorContenido,
}

/// Si el control enfocado desaparece (Intro o Espacio en «Cancelar» cierra el
/// diálogo), un campo que toma el foco después lo conserva por muchos clics
/// que se hagan en un botón: lo que se escribe sigue llegando al campo. Vale
/// para el campo de un diálogo (`LabeledField`) y para el de un buscador
/// (`TextField`).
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
            // El campo toma el foco ahora que el botón enfocado ya no existe.
            match campo {
                Campo::Cuenta => {
                    a.ui.global::<AccountsState>().invoke_add_offline();
                    settle();
                }
                // Con un clic: Tab pasaría por otros controles, y al dejar cada
                // uno el anillo se apaga solo; un clic no.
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

// ---- Grupos y listas del árbol vivo ----------------------------------------------

const FLECHAS: [Tecla; 6] = [Arriba, Abajo, Izquierda, Derecha, Inicio, Fin];

/// Pone el foco en el anillo como lo haría Tab (con el anillo a la vista).
fn enfocar(ui: &MainWindow, anillo: &ItemRc) {
    WindowInner::from_pub(ui.window()).set_focus_item(anillo, true, FocusReason::TabNavigation);
    settle();
}

/// Los conjuntos de elementos visibles cuyo primer tipo es `tipo`
/// (`InstanceCard`, `RailItem`; varios, separados por `|`, si un grupo mezcla
/// tipos), en orden de árbol. Un componente con nombre es un solo conjunto,
/// esté donde esté: el raíl cuelga de dos contenedores y es un solo grupo.
/// `ListCell` y `GroupItem` a secas (los del `for` de una pantalla, sin
/// componente propio) se separan por quien los contiene.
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

/// Los anillos propios de cada elemento, o el fallo de no tenerlos.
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

/// Los grupos que se prueban: la vista que los muestra, el tipo de sus
/// elementos y cuántos grupos de ese tipo (de 2 o más elementos) se esperan.
/// Entre todas las vistas salen todos los `GroupItem` de la UI: el raíl, las
/// pestañas del detalle, los tipos de contenido, el filtro de contenido de
/// una instancia, las frecuencias de las copias, los selectores de «Contenido»
/// y de «Skins», y en Ajustes los estilos (`StyleOption`) y el acento
/// (`ModeChip` y `Swatch` son un solo grupo; el fondo, con su botón «Elegir
/// imagen…», se prueba en `aspecto_con_teclado`). Si no sale un grupo
/// esperado, la propiedad no prueba nada.
const GRUPOS: [(Vista, &str, usize); 11] = [
    (Vista::Inicio, "RailItem", 1),
    (Vista::Contenido, "Pill", 1),
    (Vista::Contenido, "GroupItem", 1),
    (Vista::SkinsConCuenta, "GroupItem", 1),
    (Vista::Ajustes, "StyleOption", 1),
    (Vista::Ajustes, "ModeChip|Swatch", 1),
    (Vista::PestanaContenido, "TabItem", 1),
    (Vista::PestanaContenido, "Pill", 1),
    (Vista::PestanaCopias, "Pill", 1),
    (Vista::PestanaMundos, "TabItem", 1),
    (Vista::PestanaRegistros, "TabItem", 1),
];

/// Para cada grupo, con toda secuencia de flechas, Inicio y Fin: una sola
/// opción es parada de Tab (la activa); las flechas del eje del grupo mueven
/// la selección con envoltura y el foco la acompaña (con anillo), siendo
/// siempre la única parada; Inicio y Fin van a los extremos; las del otro eje
/// no hacen nada; y tras salir con Tab, Shift+Tab vuelve a la activa.
fn grupos_de_opciones() {
    // Una secuencia fija que da la vuelta a todo y luego el azar.
    let fija = vec![
        Fin, Abajo, Derecha, Inicio, Izquierda, Arriba, Fin, Derecha, Abajo,
    ];
    let mut fallos: Vec<String> = Vec::new();
    for (vista, tipo, esperados) in GRUPOS {
        // Ajustes, más alto: con 800 el aspecto queda bajo el pliegue.
        let alto = if vista == Vista::Ajustes {
            1800.0
        } else {
            800.0
        };
        let e = montar_con_alto(vista, true, alto);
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
    // Vertical si están apiladas en una columna; si no, en fila (o en filas).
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
    // Una parada por grupo: Tab sale y Shift+Tab vuelve a la activa.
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

/// El anillo está habilitado (es parada de Tab).
fn habilitado_solo_el_anillo(anillo: &ItemRc) -> bool {
    anillo
        .downcast::<FocusScope>()
        .is_some_and(|f| f.as_pin_ref().enabled())
}

// ---- B128: tarjetas y filas ----------------------------------------------------

/// La instancia deja de estar en marcha: con la partida abierta, las copias
/// (y otras filas) quedan deshabilitadas y no toman el foco.
fn sin_partida(e: &Escena) {
    e.a.ctl
        .set_phase("survival-amigos", shard_ui::instances::Phase::Idle);
    settle();
}

/// Alto de la ventana de las listas: que quepan todas las filas.
const ALTO_DE_LISTAS: f32 = 1800.0;

/// Las listas que se prueban: la vista, el tipo de sus celdas (`ListCell` a
/// secas, las filas de servidores de Inicio), si Intro en una celda abre su
/// instancia (`abre`) y si la celda se pulsa con el ratón (`clic`: solo las que
/// tienen un `TouchArea` en la celda; las demás filas solo tienen sus botones).
/// Entre todas salen los `ListCell` de la UI con datos: Inicio (recientes y
/// servidores), Instancias (tarjetas y filas), Contenido, Servidores, la
/// Papelera y los mundos, copias y contenido de una instancia. Falta la lista
/// «en marcha» de Inicio (una sola celda con los datos de ejemplo). El selector
/// de instancia del héroe (una ventana emergente) tiene su propia propiedad,
/// `selector_del_heroe`.
const LISTAS: [(Vista, &str, bool, bool); 10] = [
    (Vista::Inicio, "RecentCard", true, true),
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

/// Para cada lista y toda secuencia de flechas, Inicio y Fin: el foco va a la
/// celda que dice un modelo de rejilla (con las columnas que de verdad se
/// pintan, y con el anillo); Intro abre la instancia en las que son
/// instancias; y un clic en una celda se lleva el foco del control que lo
/// tenía.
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

/// En cada lista, en una ventana nueva: Intro abre la instancia (las que son
/// instancias) y un clic en una celda se lleva el foco de otro control.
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
    // Las columnas que se pintan: las celdas de la primera fila.
    let (_, y0) = posicion(&celdas[0]);
    let columnas = celdas
        .iter()
        .filter(|c| (posicion(c).1 - y0).abs() < 1.0)
        .count()
        .max(1);
    let mut modelo = inicio % total;
    enfocar(ui, &rings[modelo]);
    // En una sola fila (las recientes de Inicio), Arriba y Abajo no tienen a
    // dónde ir: lo que hacen ahí no es parte de lo que se prueba.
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

/// Intro en una celda de instancia abre esa instancia.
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

/// Con el foco en otro control, un clic en la celda se lo lleva (sin anillo):
/// si no, Intro o Espacio activarían luego aquel sin que se vea.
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

// ---- B023: ningún botón muerto en Inicio ---------------------------------------

/// Una captura de lo que un botón de Inicio puede cambiar (lo que se ve).
fn efectos(a: &App) -> String {
    let acc = a.ui.global::<AccountsState>();
    format!(
        "{:?} panel={} offline={} login={} cierre={} detalle={:?} crear={} héroe={:?} foco={:?} menús={}",
        a.ui.get_route(),
        acc.get_panel_open(),
        acc.get_offline_open(),
        acc.get_login_open(),
        a.ui.get_close_dialog_open(),
        a.detail.id(),
        a.ui.global::<CreateInstanceState>().get_open(),
        a.ui.global::<shard_ui::HomeState>().get_hero().id,
        teclado::focused(&a.ui).map(|f| f.nombre()),
        WindowInner::from_pub(a.ui.window()).active_popups().len(),
    )
}

/// Los botones visibles y habilitados de Inicio, con su etiqueta y el centro
/// donde se hace clic. Salen los tres de la ventana y «Añadir servidor», cuyo efecto pone `main.rs`
/// (`ControllerActions::add_server`) y el `Recorder` no apunta.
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

/// Deja Inicio como recién abierto sin crear otra ventana: cierra menús, capas
/// y el detalle de instancia que haya dejado un clic, y vuelve a Inicio.
fn reponer(a: &App) {
    WindowInner::from_pub(a.ui.window()).close_all_popups();
    cerrar_todo(a);
    a.ui.global::<AccountsState>().set_login_open(false);
    a.detail.close();
    a.ui.set_route(Route::Home);
    a.ui.invoke_route_changed(Route::Home);
    settle();
}

/// Hace clic en el `k`-ésimo botón visible con esa etiqueta y dice si cambió
/// algo que se ve o pidió una acción; `None` si no hay tal botón.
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

/// Para Inicio con o sin cuenta, con 0 a 5 instancias y con o sin servidores:
/// un clic en cualquier botón visible hace algo que se ve (abre un panel o un
/// diálogo, cambia de pantalla, mueve el foco) o pide una acción.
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
            // Una sola ventana para todos los botones: tras cada clic se
            // repone Inicio. Los que parecen muertos se confirman en una
            // ventana nueva, para que lo que dejó otro clic no cuente.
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

/// El botón «Cambiar instancia» del héroe de Inicio: su centro, para el clic.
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

/// Para Inicio con 2 a 5 instancias, abierto el selector de instancia del
/// héroe con Intro o con un clic: se abre un solo menú y Esc lo cierra sin dejar
/// el foco en una fila que ya no está. Con Intro, además, el foco está en la
/// primera fila, las flechas se mueven por las filas sin salirse (Inicio y Fin
/// van a los extremos) y Intro elige la fila con el foco. Con el ratón el menú
/// no toma el foco (`FocusRing::clicked` no se lo lleva a nadie): ahí solo se
/// comprueba lo anterior, no las flechas.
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
            // Intro elige la fila con el foco.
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

/// Abre el selector del héroe, lo cierra con Esc y mira que no quede un menú
/// abierto ni el foco en una de sus filas.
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
