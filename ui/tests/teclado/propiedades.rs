//! Propiedades de teclado (proptest) sobre el arnés de `teclado.rs`. Cada una
//! genera escenas y secuencias de teclas y afirma lo que se ve desde fuera:
//! dónde queda el foco, qué se activa, qué capa se cierra.
//!
//! Corren dentro del único `#[test]` de `teclado.rs` (el backend de pruebas
//! de Slint es de un solo hilo). Pocos casos: cada uno crea ventanas.

use std::fmt::Debug;

use super::*;
use i_slint_core::item_tree::{ItemRc, ItemWeak, ParentItemTraversalMode};
use i_slint_core::items::{Opacity, TextInput};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, RngSeed, TestRunner};
use shard_ui::{
    BackupsState, InstContentState, ModpackPhase, Notices, ScreenshotsState, WorldsState,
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

pub fn todas() {
    // Con `--nocapture` se ve lo que tarda cada una (en debug, unos 5 s o menos).
    fn medir(nombre: &str, f: impl FnOnce()) {
        let inicio = std::time::Instant::now();
        f();
        eprintln!("propiedad «{nombre}»: {:.1?}", inicio.elapsed());
    }
    medir("capas cubren el slint", capas_cubren_el_slint);
    medir("foco visible", foco_visible_en_cualquier_escena);
    medir("capas una por una", capas_una_por_una);
    medir("capas modales", capas_modales);
    medir("activación con teclas", activacion_con_teclas);
    medir("clic y foco", clic_y_foco);
    medir("campo conserva el foco", campo_conserva_el_foco);
    medir("grupos de opciones", grupos_de_opciones);
    medir("listas y tarjetas", listas_y_tarjetas);
    medir("botones de Inicio", botones_de_inicio);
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

fn habilitado(item: &ItemRc) -> bool {
    item.downcast::<FocusScope>()
        .map(|f| f.as_pin_ref().enabled())
        .or_else(|| {
            item.downcast::<TextInput>()
                .map(|t| t.as_pin_ref().enabled())
        })
        .unwrap_or(true)
}

/// El foco, si lo hay, está en algo que se ve: dentro del área visible, con
/// opacidad, tamaño y nombre. Si `movido` (el foco llegó ahí con una tecla),
/// además está habilitado: un control que se apaga con el foco puesto lo
/// conserva, pero Tab y las flechas no deben llevar a uno apagado.
fn foco_ok(ui: &MainWindow, movido: bool) -> Result<(), String> {
    let Some(item) = item_con_foco(ui) else {
        return Ok(());
    };
    let f = teclado::focused(ui).expect("hay foco");
    if !item.is_visible() {
        return Err(format!("foco fuera del área visible: {f}"));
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

const RUTAS: [Route; 6] = [
    Route::Home,
    Route::Instances,
    Route::Content,
    Route::Servers,
    Route::Skins,
    Route::Settings,
];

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

// ---- B115 B116 (y B128): el foco nunca cae en algo que no se ve --------------

/// Para toda pantalla, con datos o sin ellos, avisos mostrados, ocultos o
/// cerrados y una capa abierta o no, y toda secuencia de teclas: el foco no
/// cae en un elemento invisible, con opacidad 0, sin tamaño ni nombre, y Tab
/// y Shift+Tab dan la vuelta completa pasando solo por paradas válidas, y con
/// una capa abierta sin salir de ella. Sin capa, además, todo lo accionable es
/// alcanzable con Tab. Las 6 pantallas se recorren siempre (con tres escenas
/// fijas cada una) y el azar mezcla el resto.
fn foco_visible_en_cualquier_escena() {
    // Las 6 pantallas, siempre: con datos y sin ellos, y con los avisos
    // mostrados o cerrados. Un elemento que no se ve solo en una pantalla no
    // depende de que el azar la elija.
    for ruta in RUTAS {
        for (n, servidores, ajustes, avisos) in
            [(0, false, false, 0), (5, true, true, 1), (3, true, true, 2)]
        {
            if let Err(e) = caso_foco(ruta, n, servidores, ajustes, avisos, avisos, None, vec![]) {
                panic!("foco visible, {ruta:?} ({n} instancias): {e}");
            }
        }
    }
    let n_capas = capas().len();
    let escena = (
        0..RUTAS.len(),
        0..=5usize,
        any::<bool>(),
        any::<bool>(),
        0..3u8,
        0..3u8,
        prop::option::of(0..n_capas),
        teclas(&TODAS, 12),
    );
    probar(
        "foco visible",
        4,
        escena,
        |(r, n, servidores, ajustes, update, crash, capa, secuencia)| {
            caso_foco(
                RUTAS[r], n, servidores, ajustes, update, crash, capa, secuencia,
            )
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn caso_foco(
    ruta: Route,
    n: usize,
    servidores: bool,
    ajustes: bool,
    update: u8,
    crash: u8,
    capa: Option<usize>,
    secuencia: Vec<Tecla>,
) -> Result<(), String> {
    let a = app(ruta);
    poblar(&a, ruta, n, servidores, ajustes);
    let avisos = a.ui.global::<Notices>();
    aviso(update, |v| avisos.set_update_shown(v));
    aviso(crash, |v| avisos.set_crash_shown(v));
    // Con una capa abierta, Tab y Shift+Tab dan la vuelta sin salir de ella.
    let mut ambito_capa = None;
    if let Some(i) = capa {
        let capa = &capas()[i];
        (capa.abrir)(&a);
        settle();
        ambito_capa = Some(ambito(&a.ui).ok_or(format!(
            "{}: al abrir, el foco no está en una capa",
            capa.nombre
        ))?);
    }
    for dar_vuelta in [teclado::tab::<MainWindow>, teclado::shift_tab::<MainWindow>] {
        let mut vistos: Vec<ItemWeak> = Vec::new();
        for _ in 0..80 {
            dar_vuelta(&a.ui);
            foco_ok(&a.ui, true)?;
            let Some(item) = item_con_foco(&a.ui) else {
                break;
            };
            if let Some(capa) = &ambito_capa {
                if !dentro(&item, capa) {
                    return Err(format!(
                        "el foco salió de la capa: {:?}",
                        teclado::focused(&a.ui)
                    ));
                }
            }
            if vistos.iter().any(|v| v.upgrade().as_ref() == Some(&item)) {
                break;
            }
            vistos.push(item.downgrade());
        }
    }
    // El botón de cerrar de los avisos no se alcanza con Tab (ver notas).
    if capa.is_none() && update != 1 && crash != 1 {
        teclado::quitar_foco(&a.ui);
        teclado::comprobar_acciones(&a.ui, "escena", false);
    }
    for t in secuencia {
        let antes = item_con_foco(&a.ui).map(|i| i.downgrade());
        pulsar(&a.ui, t);
        let ahora = item_con_foco(&a.ui);
        foco_ok(&a.ui, antes.and_then(|w| w.upgrade()) != ahora)
            .map_err(|e| format!("tras {t:?}: {e}"))?;
    }
    Ok(())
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
        32,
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

/// Cuántos `ModalScope`, `FormDialog`, `AppDialog` y `ConfirmDialog` (o
/// componentes que heredan de ellos) hay en cada .slint de pantalla: cada uno
/// es una capa que la tabla de `capas()` debe tener. Si sube el número de
/// alguno, sumar la capa nueva a la tabla (y aquí).
const CAPAS_EN_EL_SLINT: [(&str, usize); 16] = [
    ("app.slint", 1),
    ("components/curseforge_key.slint", 1),
    ("screens/accounts.slint", 4),
    ("screens/content.slint", 3),
    ("screens/doctor.slint", 1),
    ("screens/instance.slint", 2),
    ("screens/instance/backups.slint", 5),
    ("screens/instance/change_version.slint", 1),
    ("screens/instance/content.slint", 1),
    ("screens/instance/create_instance.slint", 1),
    ("screens/instance/screenshots.slint", 1),
    ("screens/instance/trash.slint", 2),
    ("screens/instance/worlds.slint", 3),
    ("screens/servers.slint", 3),
    ("screens/settings.slint", 1),
    ("screens/skins.slint", 1),
];

/// Las capas de la tabla cubren las que hay en el .slint: se cuentan las que
/// se declaran en cada archivo, y las que se añadan sin pasar por la tabla
/// hacen fallar esto.
fn capas_cubren_el_slint() {
    use std::path::Path;
    const BASE: [&str; 4] = ["ModalScope", "FormDialog", "AppDialog", "ConfirmDialog"];
    /// `component X inherits FormDialog {` o `[if …:] FormDialog {`.
    fn es_capa(linea: &str) -> bool {
        if linea.starts_with("//") {
            return false;
        }
        if let Some((_, padre)) = linea.split_once(" inherits ") {
            return BASE.iter().any(|b| padre.trim_start().starts_with(b));
        }
        let uso = linea.rsplit(": ").next().unwrap_or(linea).trim();
        BASE.iter().any(|b| uso == format!("{b} {{"))
    }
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
    let mut hallados: Vec<(String, usize)> = Vec::new();
    for p in todos {
        let rel = p
            .strip_prefix(&raiz)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // Los propios componentes base no cuentan.
        if rel == "components/modal.slint" || rel == "components/feedback.slint" {
            continue;
        }
        let n = std::fs::read_to_string(&p)
            .unwrap()
            .lines()
            .map(str::trim)
            .filter(|l| es_capa(l))
            .count();
        if n > 0 {
            hallados.push((rel, n));
        }
    }
    hallados.sort();
    let esperado: Vec<(String, usize)> = CAPAS_EN_EL_SLINT
        .iter()
        .map(|(f, n)| ((*f).to_owned(), *n))
        .collect();
    assert_eq!(
        hallados, esperado,
        "hay capas nuevas (o menos) en el .slint: súmalas a `capas()` y a CAPAS_EN_EL_SLINT"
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
                    if menu != "" {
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
    probar("clic y foco", 14, vec(accion(), 1..=10), |acciones| {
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
        9,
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

// ---- B127: grupos de opciones -------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Grupo {
    Raiel,
    PestanasDelDetalle,
    TipoDeContenido,
}

const RAIL: [&str; 6] = [
    "Inicio",
    "Instancias",
    "Contenido",
    "Servidores",
    "Skins",
    "Ajustes",
];
const TIPOS: [&str; 5] = ["mod", "resourcepack", "shader", "datapack", "modpack"];

/// Para cada grupo (raíl, pestañas del detalle, tipos de contenido), desde
/// cualquiera de sus 5 o 6 opciones como activa y con toda secuencia de flechas, Inicio y Fin: Tab
/// entra una sola vez, en la opción activa; las flechas del eje del grupo
/// mueven la selección con envoltura y el foco la acompaña; Inicio y Fin van a
/// los extremos; las del otro eje no hacen nada; y tras salir con Tab,
/// Shift+Tab vuelve a la opción activa.
fn grupos_de_opciones() {
    let flechas = [Arriba, Abajo, Izquierda, Derecha, Inicio, Fin];
    let grupo = select(vec![
        Grupo::Raiel,
        Grupo::PestanasDelDetalle,
        Grupo::TipoDeContenido,
    ]);
    probar(
        "grupos de opciones",
        12,
        (grupo, 0..6usize, teclas(&flechas, 8)),
        |(grupo, inicio, secuencia)| {
            let id = "survival-amigos";
            let (a, n, vertical, id_grupo, etiquetas): (App, usize, bool, &str, Vec<String>) =
                match grupo {
                    Grupo::Raiel => {
                        let a = app(RUTAS[inicio]);
                        (
                            a,
                            RAIL.len(),
                            true,
                            "",
                            RAIL.iter().map(|s| (*s).to_owned()).collect(),
                        )
                    }
                    Grupo::PestanasDelDetalle => {
                        let a = app(Route::Instances);
                        let tab = [
                            InstanceTab::Content,
                            InstanceTab::Worlds,
                            InstanceTab::Screenshots,
                            InstanceTab::Backups,
                            InstanceTab::Logs,
                            InstanceTab::Settings,
                        ][inicio];
                        a.detail.open(id, Some(tab));
                        a.detail
                            .loaded(id, Ok(fixtures::detail::sample_detail(id).unwrap()));
                        settle();
                        let etiquetas = by_id(&a.ui, "tab")
                            .iter()
                            .map(|e| e.accessible_label().unwrap_or_default().to_string())
                            .collect::<Vec<_>>();
                        (a, 6, false, "tab", etiquetas)
                    }
                    Grupo::TipoDeContenido => {
                        let a = app(Route::Content);
                        a.content.shown();
                        settle();
                        // Parte de cualquiera de los 5 tipos, no solo de «Mods».
                        a.ui.global::<ContentState>()
                            .invoke_kind_changed(TIPOS[inicio % TIPOS.len()].into());
                        settle();
                        let etiquetas = by_id(&a.ui, "kind-pill")
                            .iter()
                            .map(|e| e.accessible_label().unwrap_or_default().to_string())
                            .collect::<Vec<_>>();
                        (a, TIPOS.len(), false, "kind-pill", etiquetas)
                    }
                };
            let ui = &a.ui;
            if etiquetas.len() != n {
                return Err(format!(
                    "{grupo:?}: hay {} opciones, se esperaban {n}",
                    etiquetas.len()
                ));
            }
            let activa = |a: &App| -> usize {
                match grupo {
                    Grupo::Raiel => RUTAS.iter().position(|r| *r == a.ui.get_route()).unwrap(),
                    Grupo::PestanasDelDetalle => a.ui.global::<InstanceState>().get_tab() as usize,
                    Grupo::TipoDeContenido => {
                        let k = a.ui.global::<ContentState>().get_kind();
                        TIPOS.iter().position(|t| *t == k.as_str()).unwrap_or(0)
                    }
                }
            };
            let mut modelo = activa(&a);
            // Tab entra una sola vez, en la opción activa.
            let f = tab_hasta(ui, 60, |f| {
                etiquetas.contains(&f.etiqueta) && (id_grupo.is_empty() || f.id == id_grupo)
            })
            .ok_or(format!("{grupo:?}: Tab no llega al grupo"))?;
            if f.etiqueta != etiquetas[modelo] {
                return Err(format!(
                    "{grupo:?}: Tab entró en «{}», la activa es «{}»",
                    f.etiqueta, etiquetas[modelo]
                ));
            }
            for t in secuencia {
                let (eje_a, eje_b) = if vertical {
                    (Abajo, Arriba)
                } else {
                    (Derecha, Izquierda)
                };
                modelo = match t {
                    Inicio => 0,
                    Fin => n - 1,
                    t if t == eje_a => (modelo + 1) % n,
                    t if t == eje_b => (modelo + n - 1) % n,
                    _ => modelo,
                };
                pulsar(ui, t);
                if activa(&a) != modelo {
                    return Err(format!(
                        "{grupo:?}: tras {t:?} la selección es {} y se esperaba {modelo}",
                        activa(&a)
                    ));
                }
                if nombre_foco(ui) != etiquetas[modelo] || anillos(ui) != 1 {
                    return Err(format!(
                        "{grupo:?}: tras {t:?} el foco está en «{}» (anillos: {}), se esperaba «{}»",
                        nombre_foco(ui),
                        anillos(ui),
                        etiquetas[modelo]
                    ));
                }
            }
            // Una parada por grupo: Tab sale y Shift+Tab vuelve a la activa.
            teclado::tab(ui);
            if etiquetas.contains(&nombre_foco(ui)) {
                return Err(format!(
                    "{grupo:?}: Tab no sale del grupo, está en «{}»",
                    nombre_foco(ui)
                ));
            }
            teclado::shift_tab(ui);
            if nombre_foco(ui) != etiquetas[modelo] {
                return Err(format!(
                    "{grupo:?}: Shift+Tab volvió a «{}», la activa es «{}»",
                    nombre_foco(ui),
                    etiquetas[modelo]
                ));
            }
            Ok(())
        },
    );
}

// ---- B128: tarjetas y filas ----------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Lista {
    Tarjetas,
    Filas,
    Servidores,
    Contenido,
    Papelera,
}

/// Para cada lista (tarjetas y filas de Instancias con 1 a 5 elementos,
/// Servidores, Contenido, Papelera) y toda secuencia de flechas, Inicio y Fin:
/// el foco va a la tarjeta que dice el modelo de rejilla (con las columnas
/// que de verdad se pintan), con anillo; y Intro abre la de Instancias.
fn listas_y_tarjetas() {
    let flechas = [Arriba, Abajo, Izquierda, Derecha, Inicio, Fin];
    let lista = select(vec![
        Lista::Tarjetas,
        Lista::Filas,
        Lista::Servidores,
        Lista::Contenido,
        Lista::Papelera,
    ]);
    probar(
        "listas y tarjetas",
        16,
        (lista, 1..=5usize, teclas(&flechas, 10)),
        |(lista, n, secuencia)| {
            let (a, id) = match lista {
                Lista::Tarjetas | Lista::Filas => {
                    let a = app(Route::Instances);
                    a.ctl
                        .set_instances(fixtures::sample_instances()[..n].to_vec());
                    settle();
                    if matches!(lista, Lista::Filas) {
                        tab_hasta(&a.ui, 80, |f| f.id == "view-toggle")
                            .ok_or("Tab no llega al selector de vista")?;
                        teclado::derecha(&a.ui, &[]);
                        settle();
                        (a, "row")
                    } else {
                        (a, "card")
                    }
                }
                Lista::Servidores => {
                    let a = app(Route::Servers);
                    a.ctl.set_servers(fixtures::sample_servers());
                    a.ctl.set_statuses(fixtures::sample_statuses_all());
                    settle();
                    (a, "server")
                }
                Lista::Contenido => {
                    let a = app(Route::Content);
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
                    settle();
                    (a, "card")
                }
                Lista::Papelera => {
                    let a = app(Route::Instances);
                    a.trash.open();
                    a.trash.listed(Ok(fixtures::trash::sample_trash()));
                    settle();
                    (a, "trash-row")
                }
            };
            let ui = &a.ui;
            let elementos = by_id(ui, id);
            let etiquetas: Vec<String> = elementos
                .iter()
                .map(|e| e.accessible_label().unwrap_or_default().to_string())
                .collect();
            let total = etiquetas.len();
            if total == 0 {
                return Err(format!("{lista:?}: no hay elementos con id {id}"));
            }
            // Las columnas que se pintan: los elementos de la primera fila.
            let y0 = elementos[0].absolute_position().y;
            let columnas = elementos
                .iter()
                .filter(|e| (e.absolute_position().y - y0).abs() < 1.0)
                .count()
                .max(1);
            tab_hasta(ui, 160, |f| f.id == id).ok_or(format!("{lista:?}: Tab no llega a {id}"))?;
            let mut modelo =
                etiquetas
                    .iter()
                    .position(|e| *e == nombre_foco(ui))
                    .ok_or(format!(
                        "{lista:?}: el foco no está en un elemento de la lista: «{}»",
                        nombre_foco(ui)
                    ))?;
            for t in secuencia {
                modelo = match t {
                    Inicio => 0,
                    Fin => total - 1,
                    Abajo => (modelo + columnas).min(total - 1),
                    Arriba => modelo.saturating_sub(columnas),
                    Izquierda => modelo.saturating_sub(1),
                    Derecha => (modelo + 1).min(total - 1),
                    _ => modelo,
                };
                pulsar(ui, t);
                let f = teclado::focused(ui)
                    .ok_or(format!("{lista:?}: tras {t:?} nadie tiene el foco"))?;
                if f.id != id || f.etiqueta != etiquetas[modelo] || anillos(ui) != 1 {
                    return Err(format!(
                        "{lista:?} ({columnas} columnas, {total} elementos): tras {t:?} el foco está en {f} y se esperaba «{}»",
                        etiquetas[modelo]
                    ));
                }
            }
            if matches!(lista, Lista::Tarjetas | Lista::Filas) {
                teclado::enter(ui);
                let esperado = fixtures::sample_instances()
                    .into_iter()
                    .find(|r| r.name == etiquetas[modelo])
                    .map(|r| r.id);
                if a.detail.id() != esperado {
                    return Err(format!(
                        "{lista:?}: Intro en «{}» abrió {:?}, se esperaba {esperado:?}",
                        etiquetas[modelo],
                        a.detail.id()
                    ));
                }
            }
            Ok(())
        },
    );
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
        5,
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
