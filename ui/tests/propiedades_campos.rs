//! Properties of screens and fields: «Jugar» in view at any window size, the text of the
//! fields following the cursor and the accessibility tree without icon glyphs or unnamed
//! fields.
//!
//! Only the position and size of the elements is looked at, with Slint's test backend (not
//! pixels), and its element tree, which is not the real AT-SPI: what Orca really reads is
//! not automated.
//!
//! What each one covers and what it does not:
//!
//! - «Jugar» in view: only the button's position inside the window. It is not measured
//!   whether Inicio can scroll (its `Flickable` is a safety net): the UI scales with the
//!   window and at the minimum size (960 × 600 logical) all of Inicio fits without scroll
//!   with the sample data, so leaving it without scroll changes nothing measurable here.
//! - The text follows the cursor: it measures where the field's text ends up (no gap on the
//!   right, in place with the cursor at the start, with its end at the edge with the cursor
//!   at the end) and where the cursor ends up: the test backend does not say, but it does
//!   give the text width up to it, which is measured beforehand in the same field by typing
//!   the text after a long filler (with the text wider than the field, the `TextInput` width
//!   is that of the text), and after each step the cursor has to stay inside the visible
//!   box. It is a measurement with a 2 px tolerance (the cursor is 1-2 px wide and the
//!   filler subtracts widths without taking kerning into account).
//! - The accessibility tree: "any route" means the 6 in the bar (Inicio, Instancias,
//!   Contenido, Servidores, Skins, Ajustes), steps 0 to 5 of the first-launch wizard and the
//!   4 dialogs with fields below (plus the search box with text). It is a small finite
//!   space: the 24 combinations of route × language × data are enumerated (with the window
//!   size rotating) and the 12 wizard steps × language, without sampling. The instance
//!   detail screens are not visited, nor other fields outside those routes: the loose
//!   `TextInput`s in instance/settings.slint, instance/logs.slint and accounts.slint today
//!   are `accessible-role: none` or carry a label, but a regression there would not be seen
//!   by this property.
//! - KNOWN: in wizard steps 1 to 5, the check of the already completed steps (`Text` with
//!   `Icons.check`, U+E668, in `StepItem` of ui/slint/screens/first_run.slint) does not have
//!   `accessible-role: none` and appears as an element named like the glyph (1, 2, 3, 4 and
//!   4 in steps 1 to 5, the same in es and en). Fixing it is a production change made in
//!   another PR; meanwhile, the wizard tolerates exactly that glyph (`CONOCIDO_EN_ASISTENTE`)
//!   and any other fails. When it is fixed, that constant has to be emptied.
//!
//! A single `#[test]` because Slint's test backend starts once per process (hence the whole
//! file takes about 25-35 s in debug and not the ~5 s of one property: there are four
//! properties and the full tree); each case uses a new window and the proptest ones run on
//! this same thread.

mod comun;
use comun::{by_id, click_y_settle as click, settle, type_text};

use std::rc::Rc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use i_slint_core::input::{InternalKeyEvent, KeyEventType};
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
use shard_ui::inst_settings::InstSettings;
use shard_ui::instance::InstanceDetail;
use shard_ui::servers::Servers;
use shard_ui::settings::Settings;
use shard_ui::skins::Skins;
use shard_ui::{AccountsState, CreateInstanceState, CurseforgeKey, InstanceTab, MainWindow, Route};
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};

/// Fixed seed and no persistence: CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        max_shrink_iters: 100,
        ..Config::default()
    }
}

/// Runs the property and, if it fails, panics with the minimal case.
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
    // The controllers live as long as the window lives.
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

/// The app with the controllers for Cuentas, Contenido, Servidores, Skins, Ajustes,
/// Diagnóstico and the wizard over sample data (or without data if `datos` is false).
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
    let first_run = FirstRun::new(
        &ui,
        ctl.clone(),
        Box::new(rec.clone()),
        Some(lang.to_owned()),
    );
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

fn click_label(ui: &MainWindow, label: &str) {
    let e = ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("no hay elemento «{label}»"));
    click(&e);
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

/// Resize as winit sends it: physical size converted with the window's current scale.
fn resize_physical(ui: &MainWindow, w: f32, h: f32) {
    let sf = ui.window().scale_factor();
    ui.window().dispatch_event(WindowEvent::Resized {
        size: slint::LogicalSize::new(w / sf, h / sf),
    });
    settle();
}

// ---- «Jugar» a la vista --------------------------------------------------

/// For any system scale and any sequence of window sizes, from the minimum (960 × 600
/// logical, 768 × 480 physical) to ultrawide, the «Jugar» button of Inicio stays inside the
/// window, also on low screens like 1366 × 768. And the new window starts with a size that
/// fits in the usable area of the lowest common screen (1280 × 720 minus a 40 bar).
///
/// The cap is 3440 × 1440 (ultrawide): with 4K each case takes several seconds to paint
/// Inicio's landscape on the CPU.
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
    // A single window for all the cases: each one starts where the previous one left off, like
    // a user who keeps resizing it.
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

// ---- The text follows the cursor ----------------------------------------

/// How the cursor moves.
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

/// Text of 0 to 120 characters of one code point each (each one is a key and a cursor step):
/// ASCII, accents, CJK, emoji and spaces.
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

/// The error allowed when measuring where the cursor ends up.
const TOLERANCIA: f32 = 2.0;

/// With `n` characters and the cursor at `cursor`, the TextInput ends up where it should
/// inside the visible box [`x0`, `right`]: if it fits, in place; if it is wider, never
/// further right than its origin, with no gap on the right, in place with the cursor at the
/// start and with its end flush against the right edge with the cursor at the end. And the
/// cursor, at `anchos[cursor]` from the text origin, stays inside the visible box.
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
    // If it shifted, it leaves no gap on the right: the end (with the cursor) is visible.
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
    // The cursor in view, in the middle of the text or wherever it is.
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

/// Types one letter per key without waiting.
fn teclear(ui: &MainWindow, texto: &str) {
    for ch in texto.chars() {
        let t: slint::SharedString = ch.to_string().into();
        ui.window()
            .dispatch_event(WindowEvent::KeyPressed { text: t.clone() });
        ui.window()
            .dispatch_event(WindowEvent::KeyReleased { text: t });
    }
}

/// The text width up to each cursor position (`anchos[k]` is that of the first `k`
/// characters), measured with the field empty and focused: the `TextInput` width is only
/// that of the text when it exceeds the field, so a long filler is typed first and its
/// width is subtracted. It leaves the field empty and focused.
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

/// Types `texto` and moves the cursor with the keys: after each step the text follows the
/// cursor. `margen_der(n)`: what a field with `n` characters takes up on the right.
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
                // What is deleted stops counting in what is left on the right.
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
    // And from end to end: at the start everything goes back to its place and at the end the
    // end is seen.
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

/// Instancias search box (TextField): its ✕ takes 48 px on the right when there is text,
/// and 14 of margin when there is not.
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
            // Each case starts from the empty field in its place (as after «Limpiar»).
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
            // «Limpiar» leaves the field empty and the text in its place.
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

/// Field with a label (offline account name): 12 px margin.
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
                |_| 12.0,
                &texto,
                &pasos,
                "campo con etiqueta",
            )?;
            Ok(())
        },
    );
}

// ---- Composing with an input method -------------------------------------

/// The field that has the focus receives this from the input method.
fn compose(ui: &MainWindow, event_type: KeyEventType, preedit: &str, text: &str) {
    let mut event = InternalKeyEvent {
        event_type,
        preedit_text: preedit.into(),
        ..Default::default()
    };
    event.key_event.text = text.into();
    ui.window().dispatch_event(WindowEvent::internal(event));
    settle();
}

/// With a dead key or an input method, what is being composed is not in the text yet: the hint of
/// an empty field goes away all the same, because both are painted in the same place.
fn the_hint_goes_away_while_composing() {
    let a = app("es", true);
    a.ui.set_route(Route::Instances);
    settle();
    let search = by_id(&a.ui, "search").remove(0);
    let mut stays = Vec::new();
    let mut look = |ui: &MainWindow, what: &str, field: ElementHandle, text_x: f32| {
        click(&field);
        // Inside the hint and to the right of the only character that is composed.
        let strip = || {
            let (p, s) = (field.absolute_position(), field.size());
            let shot = ui.window().take_snapshot().unwrap();
            let k = ui.window().scale_factor();
            let mut pixels = Vec::new();
            for y in ((p.y + 6.0) * k) as u32..((p.y + s.height - 6.0) * k) as u32 {
                for x in ((p.x + text_x + 24.0) * k) as u32..((p.x + text_x + 80.0) * k) as u32 {
                    let px = shot.as_slice()[(y * shot.width() + x) as usize];
                    pixels.push([px.r, px.g, px.b]);
                }
            }
            pixels
        };
        let empty = strip();
        compose(ui, KeyEventType::UpdateComposition, "´", "");
        assert_eq!(field.accessible_value().unwrap(), "", "{what}");
        let composing = strip();
        compose(ui, KeyEventType::CommitComposition, "", "á");
        assert_eq!(field.accessible_value().unwrap(), "á", "{what}");
        let written = strip();
        assert!(empty != written, "{what}: its hint is not seen");
        if composing != written {
            stays.push(what.to_owned());
        }
    };
    look(&a.ui, "TextField", search, 52.0);

    a.ui.set_route(Route::Servers);
    a.ui.invoke_route_changed(Route::Servers);
    settle();
    a.servers.open_dialog(None);
    settle();
    let name = by_id(&a.ui, "field-2").remove(0);
    look(&a.ui, "LabeledField", name, 12.0);
    a.ui.hide().unwrap();

    let ui = MainWindow::new().unwrap();
    ui.window()
        .set_size(slint::LogicalSize::new(1280.0, 1100.0));
    ui.set_animate_background(false);
    let rec = Recorder::default();
    let ctl = Controller::new(&ui, "es", Box::new(|| fixtures::NOW), Box::new(rec.clone()));
    ctl.set_instances(fixtures::sample_instances());
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(rec.clone()));
    let settings = InstSettings::new(&ui, &detail, Box::new(rec.clone()));
    ui.set_route(Route::Instances);
    ui.show().unwrap();
    let id = "survival-amigos";
    detail.open(id, Some(InstanceTab::Settings));
    let mut sample = fixtures::detail::sample_detail(id).unwrap();
    sample.instance.java.jvm_args = Some(vec!["x".into()]);
    detail.loaded(id, Ok(sample));
    settings.globals_loaded(fixtures::logs::sample_globals());
    settle();
    click(&by_id(&ui, "jvm-field")[0]);
    key_times(&ui, Key::RightArrow, 2);
    key_times(&ui, Key::Backspace, 2);
    look(&ui, "ArgsField", by_id(&ui, "jvm-field").remove(0), 14.0);
    ui.hide().unwrap();

    assert!(
        stays.is_empty(),
        "the hint stays under what is being composed: {stays:?}"
    );
}

// ---- Accesibilidad -------------------------------------------------------

fn es_glifo(l: &str) -> bool {
    !l.is_empty() && l.chars().all(|c| ('\u{e000}'..='\u{f8ff}').contains(&c))
}

/// The glyphs the wizard still leaves as a name (see «CONOCIDO» in the header): the check
/// of `Icons.check`. Empty it when `accessible-role: none` is set on `StepItem`.
const CONOCIDO_EN_ASISTENTE: [&str; 1] = ["\u{e668}"];

/// The accessibility tree visible now: no element is named like an icon glyph (private use
/// area) and every text field has a name.
fn revisar_arbol(ui: &MainWindow, donde: &str) -> Result<(), TestCaseError> {
    revisar_arbol_tolerando(ui, donde, &[])
}

/// Same, but without counting the glyphs of `tolerados` as a failure.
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

/// On any screen, language and with or without data: no element of the tree is named like
/// an icon glyph and every text field has a name. That is 6 routes × 2 languages × 2 (with
/// or without data) = 24 combinations: all are visited, and the window size rotates among
/// three (from minimum to Full HD).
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

/// Steps 0 to 5 of the first-launch wizard, in both languages (0 welcome, 1 import,
/// 2 account, 3 done; 4 and 5 have no content but the steps column is still painted). With
/// the known glyph tolerated (see the header).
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

/// The dialogs with fields (create instance, CurseForge key, offline account, add server)
/// and the search box with text (with its delete ✕, which only exists then) also meet the
/// same, in both languages. Exhaustive: there are few and the routes above do not open
/// them.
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
    the_hint_goes_away_while_composing();
    arbol_sin_glifos_y_campos_con_nombre();
    asistente_sin_glifos_y_campos_con_nombre();
    dialogos_con_campos_con_nombre();
}
