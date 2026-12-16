//! Propiedades de pantallas y campos: «Jugar» a la vista en cualquier
//! tamaño de ventana, el texto de los campos siguiendo al cursor y el árbol
//! de accesibilidad sin glifos de iconos ni campos sin nombre.
//!
//! Solo se mira posición y tamaño de los elementos con el backend de pruebas
//! de Slint (no píxeles) y su árbol de elementos, que no es el AT-SPI real:
//! lo que lee Orca de verdad no se automatiza.
//!
//! Qué cubre cada una y qué no:
//!
//! - «Jugar» a la vista: solo la posición del botón dentro de la ventana. No
//!   se mide que Inicio se pueda desplazar (su `Flickable` es una red de
//!   seguridad): la UI se escala con la ventana y en el tamaño mínimo
//!   (960 × 600 lógicos) todo Inicio cabe sin scroll con los datos de
//!   ejemplo, así que dejarlo sin scroll no cambia nada medible aquí.
//! - El texto sigue al cursor: se mide dónde queda el texto del campo (sin
//!   hueco a la derecha, en su sitio con el cursor al principio, con su final
//!   al borde con el cursor al final) y dónde queda el cursor: el backend de
//!   pruebas no lo dice, pero sí el ancho del texto hasta él, que se mide
//!   antes en el mismo campo tecleando el texto tras un relleno largo (con el
//!   texto más ancho que el campo, el ancho del `TextInput` es el del texto),
//!   y tras cada paso el cursor tiene que quedar dentro del recuadro visible.
//!   Es una medida con 2 px de tolerancia (el cursor mide 1-2 px y el relleno
//!   resta anchos sin tener en cuenta el kerning).
//! - El árbol de accesibilidad: «cualquier ruta» son las 6 de la barra
//!   (Inicio, Instancias, Contenido, Servidores, Skins, Ajustes), los pasos
//!   0 a 5 del asistente de primer arranque y los 4 diálogos con campos de
//!   abajo (más el buscador con texto). Es un espacio finito y pequeño: se
//!   enumeran las 24 combinaciones ruta × idioma × datos (con el tamaño de
//!   ventana rotando) y los 12 pasos del asistente × idioma, sin muestrear.
//!   No se visitan las pantallas de detalle de una instancia, ni otros
//!   campos fuera de esas rutas: los `TextInput` sueltos de
//!   instance/settings.slint, instance/logs.slint y accounts.slint hoy son
//!   `accessible-role: none` o llevan etiqueta, pero una regresión ahí no la
//!   vería esta propiedad.
//! - CONOCIDO: en los pasos 1 a 5 del asistente, el check de los pasos ya
//!   hechos (`Text` con `Icons.check`, U+E668, en `StepItem` de
//!   ui/slint/screens/first_run.slint) no lleva `accessible-role: none` y
//!   sale como un elemento llamado como el glifo (1, 2, 3, 4 y 4 en los
//!   pasos 1 a 5, igual en es y en en). Arreglarlo es un cambio de
//!   producción que se hace en otro PR; mientras, el asistente tolera
//!   exactamente ese glifo (`CONOCIDO_EN_ASISTENTE`) y cualquier otro falla.
//!   Al arreglarlo hay que vaciar esa constante.
//!
//! Un solo `#[test]` porque el backend de pruebas de Slint se inicia una vez
//! por proceso (de ahí que el archivo entero tarde unos 25-35 s en debug y no
//! los ~5 s de una propiedad: son cuatro propiedades y el árbol completo);
//! cada caso usa una ventana nueva y los de proptest corren en este mismo
//! hilo.

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestCaseError, TestRunner};
use shard_ui::accounts::Accounts;
use shard_ui::content::Content;
use shard_ui::controller::Controller;
use shard_ui::create_instance::CreateInstance;
use shard_ui::curseforge::Keys;
use shard_ui::doctor::Doctor;
use shard_ui::first_run::FirstRun;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::skins::Skins;
use shard_ui::{AccountsState, CreateInstanceState, CurseforgeKey, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::{Key, PointerEventButton, WindowEvent};

/// Semilla fija y sin persistencia: CI es determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 100,
        ..Config::default()
    }
}

/// Corre la propiedad y, si falla, entra en pánico con el caso mínimo.
fn comprobar<S: Strategy>(
    cases: u32,
    strategy: S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) where
    S::Value: std::fmt::Debug,
{
    if let Err(e) = TestRunner::new(config(cases)).run(&strategy, test) {
        panic!("{e}");
    }
}

struct App {
    ui: MainWindow,
    ctl: Rc<Controller>,
    // Los controladores viven mientras viva la ventana.
    _acc: Rc<Accounts>,
    _content: Rc<Content>,
    _settings: Rc<Settings>,
    _doctor: Rc<Doctor>,
    _skins: Rc<Skins>,
    first_run: Rc<FirstRun>,
    servers: Rc<Servers>,
    keys: Rc<Keys>,
    create: Rc<CreateInstance>,
}

/// La app con los controladores de Cuentas, Contenido, Servidores, Skins,
/// Ajustes, Diagnóstico y el asistente sobre datos de ejemplo (o sin datos si `datos` es falso).
fn app(lang: &str, datos: bool) -> App {
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1280.0, 800.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, lang, Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    if datos {
        ctl.set_instances(fixtures::sample_instances());
        ctl.set_account(Some(fixtures::ACTIVE_ACCOUNT));
        ctl.set_servers(fixtures::sample_servers());
        ctl.set_statuses(fixtures::sample_statuses());
    }
    ui.set_animate_background(false);
    let acc = Accounts::new(&ui, ctl.clone(), Box::new(rec.clone()), Box::new(|| 0));
    if datos {
        acc.set_accounts(Ok(fixtures::sample_accounts()));
    }
    let keys = Keys::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let content = Content::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let servers = Servers::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    {
        let (c, s) = (content.clone(), servers.clone());
        ctl.on_refresh(move |_| {
            c.refresh();
            s.refresh();
        });
        let c = content.clone();
        keys.on_change(move |has| c.key_state(has));
    }
    keys.state(true);
    let create = CreateInstance::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let skins = Skins::new(&ui, ctl.clone(), acc.clone(), Box::new(rec.clone()));
    let settings = Settings::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        fixtures::TOTAL_MB,
        fixtures::DATA_DIR,
        fixtures::CORE_VERSION,
    );
    let doctor = Doctor::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let first_run = FirstRun::new(&ui, ctl.clone(), Box::new(rec.clone()), Some(lang.to_owned()));
    ui.show().unwrap();
    settle();
    rec.take();
    App {
        ui,
        ctl,
        _acc: acc,
        _content: content,
        _settings: settings,
        _doctor: doctor,
        _skins: skins,
        first_run,
        servers,
        keys,
        create,
    }
}

fn settle() {
    i_slint_backend_testing::testing_backend::mock_elapsed_time(500);
}

fn by_id(ui: &MainWindow, id: &str) -> Vec<ElementHandle> {
    let id = id.to_owned();
    ui.root_element()
        .query_descendants()
        .match_predicate(move |e| e.accessible_id().as_deref() == Some(id.as_str()))
        .find_all()
}

fn click(e: &ElementHandle) {
    e.mock_single_click(PointerEventButton::Left);
    settle();
}

fn click_label(ui: &MainWindow, label: &str) {
    let e = ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay elemento «{label}»"));
    click(&e);
}

fn type_text(ui: &MainWindow, text: &str) {
    for ch in text.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
    settle();
}

fn key_times(ui: &MainWindow, k: Key, n: usize) {
    let t: slint::SharedString = k.into();
    for _ in 0..n {
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t.clone() });
    }
    settle();
}

/// Cambio de tamaño como lo manda winit: tamaño físico convertido con la
/// escala actual de la ventana.
fn resize_physical(ui: &MainWindow, w: f32, h: f32) {
    let sf = ui.window().scale_factor();
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(w / sf, h / sf),
    });
    settle();
}

// ---- «Jugar» a la vista --------------------------------------------------

/// Para cualquier escala del sistema y cualquier secuencia de tamaños de
/// ventana, del mínimo (960 × 600 lógicos, 768 × 480 físicos) a ultrawide, el
/// botón «Jugar» de Inicio queda dentro de la ventana, también en pantallas
/// bajas como 1366 × 768. Y la ventana nueva arranca con un tamaño que cabe
/// en el área útil de la pantalla más baja habitual (1280 × 720 menos una
/// barra de 40).
///
/// El tope es 3440 × 1440 (ultrawide): con 4K cada caso tarda varios segundos
/// en pintar el paisaje de Inicio en la CPU.
fn jugar_siempre_a_la_vista() {
    let nueva = MainWindow::new().unwrap();
    nueva.show().unwrap();
    settle();
    let inicial = nueva.window().size();
    assert!(
        inicial.width <= 1280 && inicial.height <= 680,
        "la ventana arranca de {} × {}",
        inicial.width,
        inicial.height
    );
    nueva.hide().unwrap();
    drop(nueva);

    let tamano = (768.0f32..=3440.0, 480.0f32..=1440.0);
    // Una sola ventana para todos los casos: cada uno parte de donde dejó
    // la anterior, como un usuario que la va redimensionando.
    let a = app("es", true);
    click_label(&a.ui, "Inicio");
    comprobar(
        12,
        (
            proptest::sample::select(vec![1.0f32, 1.25, 1.5, 2.0]),
            proptest::collection::vec(tamano, 1..3),
        ),
        |(sistema, tamanos)| {
            a.ui.window()
                .dispatch_event(WindowEvent::ScaleFactorChanged {
                    scale_factor: sistema,
                });
            for (w, h) in tamanos {
                let (w, h) = (w.round(), h.round());
                resize_physical(&a.ui, w, h);
                let sf = a.ui.window().scale_factor();
                let jugar = by_id(&a.ui, "hero-play-btn");
                prop_assert!(
                    !jugar.is_empty(),
                    "no hay botón Jugar a {w} × {h} (sistema {sistema})"
                );
                let jugar = &jugar[0];
                let (p, s) = (jugar.absolute_position(), jugar.size());
                let (izq, arriba, der, abajo) = (
                    p.x * sf,
                    p.y * sf,
                    (p.x + s.width) * sf,
                    (p.y + s.height) * sf,
                );
                prop_assert!(
                    izq >= 0.0 && arriba >= 0.0 && der <= w + 0.5 && abajo <= h + 0.5,
                    "Jugar queda fuera a {w} × {h} (sistema {sistema}): [{izq}, {arriba}] a [{der}, {abajo}]"
                );
            }
            Ok(())
        },
    );
}

// ---- El texto sigue al cursor --------------------------------------------

/// Cómo se mueve el cursor.
#[derive(Clone, Copy, Debug)]
enum Tecla {
    Izquierda(u8),
    Derecha(u8),
    Retroceso(u8),
}

fn teclas() -> impl Strategy<Value = Tecla> {
    prop_oneof![
        (1u8..40).prop_map(Tecla::Izquierda),
        (1u8..40).prop_map(Tecla::Derecha),
        (1u8..6).prop_map(Tecla::Retroceso),
    ]
}

/// Texto de 0 a 120 caracteres de un punto de código cada uno (cada uno es
/// una tecla y un paso del cursor): ASCII, acentos, CJK, emoji y espacios.
fn texto() -> impl Strategy<Value = String> {
    let car = prop_oneof![
        4 => proptest::char::range('a', 'z'),
        1 => proptest::char::range('A', 'Z'),
        1 => proptest::char::range('0', '9'),
        1 => Just(' '),
        1 => proptest::sample::select(vec!['ñ', 'á', 'é', 'í', 'ó', 'ú', 'ü', 'ç']),
        1 => proptest::char::range('\u{4e00}', '\u{4e60}'),
        1 => proptest::sample::select(vec!['😀', '🎮', '🚀', '🧱']),
    ];
    proptest::collection::vec(car, 0..120).prop_map(|v| v.into_iter().collect())
}

/// Lo que se admite de error al medir dónde queda el cursor.
const TOLERANCIA: f32 = 2.0;

/// Con `n` caracteres y el cursor en `cursor`, el TextInput queda donde debe
/// dentro del recuadro visible [`x0`, `right`]: si cabe, en su sitio; si es
/// más ancho, nunca más a la derecha de su origen, sin hueco a la derecha, en
/// su sitio con el cursor al principio y con su final pegado al borde derecho
/// con el cursor al final. Y el cursor, a `anchos[cursor]` del origen del
/// texto, queda dentro del recuadro visible.
fn texto_en_su_sitio(
    input: &ElementHandle,
    x0: f32,
    right: f32,
    n: usize,
    cursor: usize,
    anchos: &[f32],
    que: &str,
) -> Result<(), TestCaseError> {
    let x = input.absolute_position().x;
    let ancho = input.size().width;
    let end = x + ancho;
    let ancho_visible = right - x0;
    prop_assert!(
        x <= x0 + 0.01,
        "{que}: el texto pasó del origen ({x} > {x0})"
    );
    // Si se corrió, no deja hueco a la derecha: el final (con el cursor) se ve.
    prop_assert!(
        x >= x0 - 0.01 || end >= right - 4.0,
        "{que}: hueco a la derecha, final {end}, visible hasta {right}"
    );
    if ancho <= ancho_visible - 4.0 {
        prop_assert!(
            (x - x0).abs() < 0.01,
            "{que}: el texto cabe y está corrido ({x} vs {x0})"
        );
    }
    if cursor == 0 {
        prop_assert!(
            (x - x0).abs() < 0.01,
            "{que}: cursor al principio y el texto en {x} (origen {x0})"
        );
    }
    // El cursor a la vista, en mitad del texto o donde esté.
    let cx = x + anchos[cursor];
    prop_assert!(
        cx >= x0 - TOLERANCIA && cx <= right + TOLERANCIA,
        "{que}: el cursor ({cursor} de {n}) queda en {cx}, fuera de la vista [{x0}, {right}]"
    );
    if cursor == n && n > 0 && ancho > ancho_visible + 1.0 {
        prop_assert!(
            end <= right + 0.5 && end > right - 4.0,
            "{que}: cursor al final de un texto largo ({ancho} de {ancho_visible}): final {end}, visible hasta {right}"
        );
    }
    Ok(())
}

/// Teclea una letra por tecla sin esperar.
fn teclear(ui: &MainWindow, texto: &str) {
    for ch in texto.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// El ancho del texto hasta cada posición del cursor (`anchos[k]` es el de
/// los `k` primeros caracteres), medido con el campo vacío y con el foco:
/// el ancho del `TextInput` solo es el del texto cuando este pasa del campo,
/// así que se teclea antes un relleno largo y se resta su ancho. Deja el
/// campo vacío y con el foco.
fn medir_prefijos(
    ui: &MainWindow,
    campo: &ElementHandle,
    input: &ElementHandle,
    visible: f32,
    texto: &str,
) -> Vec<f32> {
    let relleno = "M".repeat(200);
    teclear(ui, &relleno);
    let base = input.size().width;
    assert!(
        base > visible + 100.0,
        "el relleno ({base}) no pasa del campo ({visible})"
    );
    let mut anchos = vec![0.0];
    for ch in texto.chars() {
        teclear(ui, &ch.to_string());
        anchos.push(input.size().width - base);
    }
    campo.set_accessible_value("");
    settle();
    click(campo);
    anchos
}

/// Escribe `texto` y mueve el cursor con las teclas: tras cada paso el texto
/// sigue al cursor. `margen_der(n)`: lo que ocupa a la derecha un campo con
/// `n` caracteres.
fn campo_sigue_al_cursor(
    ui: &MainWindow,
    campo: &ElementHandle,
    input: &ElementHandle,
    margen_der: impl Fn(usize) -> f32,
    texto: &str,
    pasos: &[Tecla],
    que: &str,
) -> Result<(), TestCaseError> {
    let x0 = input.absolute_position().x;
    let right = |n: usize| campo.absolute_position().x + campo.size().width - margen_der(n);
    let mut anchos = medir_prefijos(ui, campo, input, right(0) - x0, texto);
    type_text(ui, texto);
    let (mut n, mut cursor) = (texto.chars().count(), texto.chars().count());
    texto_en_su_sitio(input, x0, right(n), n, cursor, &anchos, que)?;
    for paso in pasos {
        match *paso {
            Tecla::Izquierda(k) => {
                key_times(ui, Key::LeftArrow, k as usize);
                cursor = cursor.saturating_sub(k as usize);
            }
            Tecla::Derecha(k) => {
                key_times(ui, Key::RightArrow, k as usize);
                cursor = (cursor + k as usize).min(n);
            }
            Tecla::Retroceso(k) => {
                key_times(ui, Key::Backspace, k as usize);
                let quita = (k as usize).min(cursor);
                // Lo que se borra deja de contar en lo que queda a la derecha.
                let quitado = anchos[cursor] - anchos[cursor - quita];
                let resto: Vec<f32> = anchos[cursor + 1..].iter().map(|w| w - quitado).collect();
                anchos.truncate(cursor - quita + 1);
                anchos.extend(resto);
                cursor -= quita;
                n -= quita;
            }
        }
        texto_en_su_sitio(
            input,
            x0,
            right(n),
            n,
            cursor,
            &anchos,
            &format!("{que} tras {paso:?}"),
        )?;
    }
    // Y de punta a punta: al principio todo vuelve a su sitio y al final se ve el final.
    key_times(ui, Key::LeftArrow, n);
    texto_en_su_sitio(
        input,
        x0,
        right(n),
        n,
        0,
        &anchos,
        &format!("{que} al principio"),
    )?;
    key_times(ui, Key::RightArrow, n);
    texto_en_su_sitio(
        input,
        x0,
        right(n),
        n,
        n,
        &anchos,
        &format!("{que} al final"),
    )?;
    Ok(())
}

/// Buscador de Instancias (TextField): su ✕ ocupa 48 px a la derecha cuando
/// hay texto, y 14 de margen cuando no.
fn buscador_sigue_al_cursor() {
    let a = app("es", true);
    a.ui.set_route(Route::Instances);
    settle();
    let campo = by_id(&a.ui, "search").into_iter().next().unwrap();
    let input = campo
        .query_descendants()
        .match_id("TextField::input")
        .find_first()
        .expect("TextInput del campo");
    let x0 = input.absolute_position().x;
    comprobar(
        12,
        (texto(), proptest::collection::vec(teclas(), 0..3)),
        |(texto, pasos)| {
            // Cada caso parte del campo vacío y en su sitio (como tras «Limpiar»).
            campo.set_accessible_value("");
            settle();
            click(&campo);
            prop_assert!(
                (input.absolute_position().x - x0).abs() < 0.01,
                "el campo vacío no está en su sitio"
            );
            campo_sigue_al_cursor(
                &a.ui,
                &campo,
                &input,
                |n| if n > 0 { 48.0 } else { 14.0 },
                &texto,
                &pasos,
                "buscador",
            )?;
            // «Limpiar» deja el campo vacío y el texto en su sitio.
            if let Some(limpiar) = ElementHandle::find_by_accessible_label(&a.ui, "Limpiar").next()
            {
                click(&limpiar);
                prop_assert_eq!(a.ctl.model.borrow().query.clone(), "");
                prop_assert!(
                    (input.absolute_position().x - x0).abs() < 0.01,
                    "Limpiar no devolvió el texto a su sitio"
                );
            }
            Ok(())
        },
    );
}

/// Campo con etiqueta (nombre de la cuenta sin conexión): margen de 14 px.
fn campo_con_etiqueta_sigue_al_cursor() {
    let a = app("en", true);
    click_label(&a.ui, "NadiaK");
    click_label(&a.ui, "Add offline account");
    let campo = by_id(&a.ui, "field").into_iter().next().unwrap();
    let input = campo
        .query_descendants()
        .match_id("LabeledField::input")
        .find_first()
        .expect("TextInput del campo");
    let x0 = input.absolute_position().x;
    comprobar(
        12,
        (texto(), proptest::collection::vec(teclas(), 0..3)),
        |(texto, pasos)| {
            campo.set_accessible_value("");
            settle();
            click(&campo);
            prop_assert!(
                (input.absolute_position().x - x0).abs() < 0.01,
                "el campo vacío no está en su sitio"
            );
            campo_sigue_al_cursor(
                &a.ui,
                &campo,
                &input,
                |_| 14.0,
                &texto,
                &pasos,
                "campo con etiqueta",
            )?;
            Ok(())
        },
    );
}

// ---- Accesibilidad -------------------------------------------------------

fn es_glifo(l: &str) -> bool {
    !l.is_empty() && l.chars().all(|c| ('\u{e000}'..='\u{f8ff}').contains(&c))
}

/// Los glifos que el asistente todavía deja como nombre (ver «CONOCIDO» en la
/// cabecera): el check de `Icons.check`. Vaciar al ponerle `accessible-role:
/// none` en `StepItem`.
const CONOCIDO_EN_ASISTENTE: [&str; 1] = ["\u{e668}"];

/// El árbol de accesibilidad visible ahora: ningún elemento se llama como el
/// glifo de un icono (zona de uso privado) y todo campo de texto tiene nombre.
fn revisar_arbol(ui: &MainWindow, donde: &str) -> Result<(), TestCaseError> {
    revisar_arbol_tolerando(ui, donde, &[])
}

/// Igual, pero sin contar como fallo los glifos de `tolerados`.
fn revisar_arbol_tolerando(
    ui: &MainWindow,
    donde: &str,
    tolerados: &[&str],
) -> Result<(), TestCaseError> {
    let todos = ui.root_element().query_descendants().find_all();
    prop_assert!(
        todos.len() > 20,
        "{donde}: el árbol está casi vacío ({})",
        todos.len()
    );
    for e in todos {
        let l = e.accessible_label();
        if let Some(l) = l
            .as_deref()
            .filter(|l| es_glifo(l) && !tolerados.contains(l))
        {
            prop_assert!(
                false,
                "{donde}: elemento {:?} ({:?}) con el glifo {:?} por nombre",
                e.id(),
                e.type_name(),
                l
            );
        }
        if e.accessible_role() == Some(AccessibleRole::TextInput) {
            prop_assert!(
                e.accessible_label().is_some_and(|l| !l.is_empty()),
                "{donde}: campo {:?} ({:?}) sin nombre accesible",
                e.id(),
                e.type_name()
            );
        }
    }
    Ok(())
}

/// En cualquier pantalla, idioma y con o sin datos: ningún elemento del árbol
/// se llama como el glifo de un icono y todo campo de texto tiene nombre. Son
/// 6 rutas × 2 idiomas × 2 (con o sin datos) = 24 combinaciones: se visitan
/// todas, y el tamaño de la ventana rota entre tres (de mínimo a Full HD).
fn arbol_sin_glifos_y_campos_con_nombre() {
    let rutas = [
        Route::Home,
        Route::Instances,
        Route::Content,
        Route::Servers,
        Route::Skins,
        Route::Settings,
    ];
    let tamanos = [(1280.0f32, 800.0f32), (768.0, 480.0), (1920.0, 1080.0)];
    let mut n = 0;
    for ruta in rutas {
        for idioma in ["es", "en"] {
            for datos in [true, false] {
                let (w, h) = tamanos[n % tamanos.len()];
                n += 1;
                let a = app(idioma, datos);
                a.ui.set_route(ruta);
                a.ui.invoke_route_changed(ruta);
                resize_physical(&a.ui, w, h);
                let donde = format!("{ruta:?}/{idioma}/datos={datos}/{w}x{h}");
                if let Err(e) = revisar_arbol(&a.ui, &donde) {
                    panic!("{e}");
                }
                a.ui.hide().unwrap();
            }
        }
    }
    assert_eq!(n, 24);
}

/// Los pasos 0 a 5 del asistente de primer arranque, en los dos idiomas (0
/// bienvenida, 1 importar, 2 cuenta, 3 listo; el 4 y el 5 no tienen
/// contenido pero la columna de pasos sigue pintándose). Con el glifo
/// conocido tolerado (ver la cabecera).
fn asistente_sin_glifos_y_campos_con_nombre() {
    for idioma in ["es", "en"] {
        for paso in 0..=5 {
            let a = app(idioma, true);
            a.first_run.show(paso);
            settle();
            assert!(a.ui.get_first_run(), "el asistente no se abrió");
            let donde = format!("asistente paso {paso}/{idioma}");
            if let Err(e) = revisar_arbol_tolerando(&a.ui, &donde, &CONOCIDO_EN_ASISTENTE) {
                panic!("{e}");
            }
            a.ui.hide().unwrap();
        }
    }
}

/// Los diálogos con campos (crear instancia, clave de CurseForge, cuenta sin
/// conexión, añadir servidor) y el buscador con texto (con su ✕ de borrar,
/// que solo existe entonces) también cumplen lo mismo, en los dos idiomas.
/// Exhaustivo: son pocos y las rutas de arriba no los abren.
fn dialogos_con_campos_con_nombre() {
    for idioma in ["es", "en"] {
        let a = app(idioma, true);
        let acc = a.ui.global::<AccountsState>();

        a.ui.set_route(Route::Instances);
        settle();
        click(&by_id(&a.ui, "search")[0]);
        type_text(&a.ui, "mundo");
        assert!(
            ElementHandle::find_by_accessible_label(
                &a.ui,
                if idioma == "es" { "Limpiar" } else { "Clear" }
            )
            .next()
            .is_some(),
            "{idioma}: con texto el buscador no tiene su botón de borrar"
        );
        if let Err(e) = revisar_arbol(&a.ui, &format!("{idioma}/buscador con texto")) {
            panic!("{e}");
        }
        a.ctl.model.borrow_mut().query.clear();
        a.ui.set_route(Route::Home);
        settle();

        a.create.open();
        settle();
        assert!(a.ui.global::<CreateInstanceState>().get_open());
        if let Err(e) = revisar_arbol(&a.ui, &format!("{idioma}/crear instancia")) {
            panic!("{e}");
        }
        a.create.close();

        a.keys.open_dialog();
        settle();
        assert!(a.ui.global::<CurseforgeKey>().get_dialog_open());
        if let Err(e) = revisar_arbol(&a.ui, &format!("{idioma}/clave de CurseForge")) {
            panic!("{e}");
        }
        a.ui.global::<CurseforgeKey>().set_dialog_open(false);

        acc.invoke_add_offline();
        settle();
        assert!(acc.get_offline_open());
        if let Err(e) = revisar_arbol(&a.ui, &format!("{idioma}/cuenta sin conexión")) {
            panic!("{e}");
        }
        acc.set_offline_open(false);

        a.ui.set_route(Route::Servers);
        a.ui.invoke_route_changed(Route::Servers);
        settle();
        a.servers.open_dialog(None);
        settle();
        assert!(a.servers.dialog_open());
        if let Err(e) = revisar_arbol(&a.ui, &format!("{idioma}/añadir servidor")) {
            panic!("{e}");
        }
        a.ui.hide().unwrap();
    }
}

#[test]
fn campos_y_pantallas() {
    slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
        i_slint_backend_testing::TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        },
    )))
    .unwrap();
    jugar_siempre_a_la_vista();
    buscador_sigue_al_cursor();
    campo_con_etiqueta_sigue_al_cursor();
    arbol_sin_glifos_y_campos_con_nombre();
    asistente_sin_glifos_y_campos_con_nombre();
    dialogos_con_campos_con_nombre();
}
