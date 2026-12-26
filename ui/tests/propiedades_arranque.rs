//! Startup decisions that lived in `main.rs` or behind a `cfg`, now pure functions tested
//! without a window:
//!
//! - `start_hidden` (B018): it starts hidden only with `--background`, with no pending
//!   wizard and with a tray; a hidden window always has a tray, and the tray is only
//!   queried when needed;
//! - `registry_exe` (B014): the Windows registry value (`ruta args`) is split, with the
//!   rules of `CommandLineToArgvW`, into [ruta, `--background`], whatever the path (drive
//!   or UNC, spaces, parentheses, `&`, unicode). On Windows it is also checked with
//!   `autostart_for`, the one real autostart uses, and what `auto-launch` stores;
//! - `APP_ID` (B078): it is macOS's `CFBundleIdentifier` and `main.rs` uses it instead of
//!   its own copy. That it is also the name of the AppImage's `.desktop` and the `Icon=`
//!   of Linux's autostart is tested by `identidad_ventana.rs` (#199), not this file;
//! - `Failure::without_core` (B106): without a core, the real error from `Core::open` is
//!   seen, not the generic one.
//!
//! Limits: the text of `tools/release/macos.sh` is read from the `Info.plist`, not the
//! package already built. Only the text of `main.rs` is read (the wiring cannot be called
//! from a test): that hiding the window goes through `start_hidden`, that `app_id` is
//! hooked to the window and uses `APP_ID`, and that the two branches without a core pass
//! the error from `Core::open`. The tests of `start_hidden` and `without_core` test the
//! function, not its use: that use is what the text of `main.rs` checks. The value that
//! `auto-launch` really writes to the registry is not checked.

use proptest::prelude::*;
#[cfg(windows)]
use proptest::test_runner::TestRunner;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::errors::Failure;
use shard_ui::settings_backend::registry_exe;
use shard_ui::window::{APP_ID, start_hidden};
use std::cell::Cell;

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

// ---------------------------------------------------------------- B018

#[test]
fn arranque_oculto_es_la_conjuncion_en_las_8_combinaciones() {
    for bits in 0..8u8 {
        let (background, first_run, tray) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
        let oculta = start_hidden(background, first_run, || tray);
        assert_eq!(
            oculta,
            background && !first_run && tray,
            "background={background} primer_arranque={first_run} bandeja={tray}"
        );
        // Invariant: if it starts hidden, there is a tray.
        assert!(
            !oculta || tray,
            "oculta sin bandeja (background={background} primer_arranque={first_run})"
        );
    }
}

/// The function is tested above; here, that `main` hides the window through it and not
/// through its own condition: the `if` condition is exactly the call (without `args.background
/// ||`, without `!`, without anything else around it), however the path is written.
#[test]
fn main_oculta_la_ventana_con_start_hidden() {
    let main = main_rs();
    let llamada = main
        .find(".to_background()")
        .expect("main ya no oculta la ventana al arrancar");
    let antes = &main[..llamada];
    let si = antes
        .rfind("if ")
        .expect("`to_background` ya no está dentro de un `if`");
    let hasta = antes[si..]
        .find('{')
        .expect("el `if` de `to_background` no abre bloque");
    // Without spaces or line breaks and without the trailing comma rustfmt adds when splitting
    // the call into lines.
    // It does not matter how the path is written either (`shard_ui::window::start_hidden`,
    // `window::start_hidden` or a `use`): it is stripped before comparing.
    let condicion: String = antes[si + 3..si + hasta]
        .split_whitespace()
        .collect::<String>()
        .replace(",)", ")")
        .replace("shard_ui::", "")
        .replace("window::", "");
    assert_eq!(
        condicion, "start_hidden(args.background,first_run,tray_host_available)",
        "la condición de ocultar ya no es solo `start_hidden(args.background, first_run, tray_host_available)`"
    );
}

#[test]
fn la_bandeja_solo_se_consulta_si_hace_falta() {
    for bits in 0..4u8 {
        let (background, first_run) = (bits & 1 != 0, bits & 2 != 0);
        let consultas = Cell::new(0);
        start_hidden(background, first_run, || {
            consultas.set(consultas.get() + 1);
            true
        });
        let hace_falta = background && !first_run;
        assert_eq!(
            consultas.get(),
            u32::from(hace_falta),
            "background={background} primer_arranque={first_run}"
        );
    }
}

// ---------------------------------------------------------------- B014

/// `CommandLineToArgvW` (and `CreateProcess` for the `Run` value): the first argument is
/// quoted up to the next quote, or up to the first space or tab, with no escapes; the rest,
/// with the rules for backslashes before quotes (2n backslashes + quote = n backslashes and
/// the quote opens or closes; 2n+1 = n backslashes and a literal quote).
fn partir(linea: &str) -> Vec<String> {
    let c: Vec<char> = linea.chars().collect();
    let es_blanco = |ch: char| ch == ' ' || ch == '\t';
    let mut i = 0;
    let mut out = Vec::new();
    let mut programa = String::new();
    if c.first() == Some(&'"') {
        i = 1;
        while i < c.len() && c[i] != '"' {
            programa.push(c[i]);
            i += 1;
        }
        i += usize::from(i < c.len());
    } else {
        while i < c.len() && !es_blanco(c[i]) {
            programa.push(c[i]);
            i += 1;
        }
    }
    out.push(programa);
    loop {
        while i < c.len() && es_blanco(c[i]) {
            i += 1;
        }
        if i >= c.len() {
            return out;
        }
        let (mut arg, mut entre_comillas) = (String::new(), false);
        while i < c.len() {
            match c[i] {
                '\\' => {
                    let mut n = 0;
                    while i < c.len() && c[i] == '\\' {
                        n += 1;
                        i += 1;
                    }
                    if c.get(i) == Some(&'"') {
                        arg.extend(std::iter::repeat_n('\\', n / 2));
                        if n % 2 == 1 {
                            arg.push('"');
                            i += 1;
                        }
                    } else {
                        arg.extend(std::iter::repeat_n('\\', n));
                    }
                }
                '"' => {
                    entre_comillas = !entre_comillas;
                    i += 1;
                }
                ch if es_blanco(ch) && !entre_comillas => break,
                ch => {
                    arg.push(ch);
                    i += 1;
                }
            }
        }
        out.push(arg);
    }
}

#[test]
fn el_partidor_sigue_las_reglas_documentadas() {
    assert_eq!(
        partir(r#""C:\Program Files\Shard\shard-ui.exe" --background"#),
        [r"C:\Program Files\Shard\shard-ui.exe", "--background"]
    );
    assert_eq!(
        partir(r"C:\Program Files\Shard\shard-ui.exe --background"),
        [r"C:\Program", r"Files\Shard\shard-ui.exe", "--background"]
    );
    assert_eq!(partir(r#"p "a b c" d	e"#), ["p", "a b c", "d", "e"]);
    assert_eq!(partir(r#"p a\\\"b c d"#), ["p", r#"a\"b"#, "c", "d"]);
    assert_eq!(partir(r#"p "a\\b c" d"#), ["p", r"a\\b c", "d"]);
    assert_eq!(partir(r#"p "a b c\\" d"#), ["p", r"a b c\", "d"]);
}

/// A valid character in a Windows file name: letters, digits, spaces and signs the shell
/// treats specially (`&`, parentheses…), plus any unicode character that is neither a
/// control character nor one of `<>:"/\|?*`.
fn caracter() -> impl Strategy<Value = char> {
    prop_oneof![
        4 => prop::sample::select(vec![' ', ' ', '(', ')', '&', '^', '%', '!', '\'', ',', ';', '=', '[', ']', '{', '}', '+', '~', '@', '$', '#', '.', '-', '_']),
        3 => prop::sample::select(vec!['a', 'Z', '7', 'ñ', 'é', 'ü', '日', '本', 'я', '😀']),
        1 => any::<char>().prop_filter("válido en un nombre", |c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)),
    ]
}

/// The `Run` value that `auto-launch` writes: `ruta args` joined with a space, with the
/// path as `registry_exe` leaves it.
fn valor_de_run(exe: &str, args: &[&str]) -> String {
    format!("{} {}", registry_exe(exe), args.join(" "))
}

fn componente() -> impl Strategy<Value = String> {
    prop::collection::vec(caracter(), 1..12).prop_map(|v| v.into_iter().collect())
}

/// Ruta de un ejecutable: `X:\a\b\shard-ui.exe` o `\\servidor\recurso\a\shard-ui.exe`.
fn ruta_windows() -> impl Strategy<Value = String> {
    let inicio = prop_oneof![
        (prop::sample::select(vec!['C', 'D', 'z']), Just(())).prop_map(|(u, ())| format!("{u}:\\")),
        (componente(), componente()).prop_map(|(s, r)| format!("\\\\{s}\\{r}\\")),
    ];
    (
        inicio,
        prop::collection::vec(componente(), 0..5),
        componente(),
    )
        .prop_map(|(i, dirs, exe)| {
            let dirs: String = dirs.iter().map(|d| format!("{d}\\")).collect();
            format!("{i}{dirs}{exe}.exe")
        })
}

proptest! {
    #![proptest_config(config(2048))]

    /// The registry value is split into [ruta, `--background`], with or without spaces in the
    /// path.
    #[test]
    fn el_valor_del_registro_parte_en_ruta_y_argumento(ruta in ruta_windows()) {
        let valor = valor_de_run(&ruta, &["--background"]);
        prop_assert_eq!(partir(&valor), vec![ruta.clone(), "--background".to_owned()], "valor: {}", valor);
    }

    /// Only what needs it is quoted: without spaces, the path goes as is.
    #[test]
    fn solo_se_entrecomilla_con_espacios(ruta in ruta_windows()) {
        let q = registry_exe(&ruta);
        if ruta.contains(' ') {
            prop_assert_eq!(q, format!("\"{ruta}\""));
        } else {
            prop_assert_eq!(q, ruta);
        }
    }
}

/// The data folder can be the root of a shared one, which ends in `\`.
#[test]
fn a_folder_that_ends_in_a_backslash_is_one_argument() {
    for dir in [
        r"\\nas\my share\",
        r"D:\",
        r"D:\My library",
        r"\\nas\share\",
    ] {
        let folder = shard_ui::settings_backend::registry_arg(dir);
        let value = valor_de_run(r"C:\shard-ui.exe", &["--data-dir", &folder, "--background"]);
        assert_eq!(
            partir(&value),
            [r"C:\shard-ui.exe", "--data-dir", dir, "--background"],
            "{value}"
        );
    }
}

#[test]
fn la_ruta_de_program_files_no_parte_en_dos() {
    let valor = valor_de_run(r"C:\Program Files\Shard\shard-ui.exe", &["--background"]);
    assert_eq!(
        valor,
        r#""C:\Program Files\Shard\shard-ui.exe" --background"#
    );
    assert_eq!(partir(&valor).len(), 2);
}

/// The autostart the application uses on Windows (`autostart_for`, the one in
/// `autostart()` except for the executable path), with what `auto-launch` stores to write
/// to `Run`: `ruta args`. Building it does not write to the registry.
#[cfg(windows)]
#[test]
fn el_autoarranque_de_windows_parte_en_ruta_y_argumento() {
    use shard_ui::settings_backend::autostart_for;
    let valor = |exe: &str| {
        let a = autostart_for(exe, None).expect("build no escribe en el registro");
        format!("{} {}", a.get_app_path(), a.get_args().join(" "))
    };
    let exe = r"C:\Program Files\Shard\shard-ui.exe";
    assert_eq!(partir(&valor(exe)), [exe, "--background"]);
    // With a data folder of its own.
    let dir = r"D:\My library";
    let a = autostart_for(exe, Some(dir)).expect("build no escribe en el registro");
    let value = format!("{} {}", a.get_app_path(), a.get_args().join(" "));
    assert_eq!(partir(&value), [exe, "--data-dir", dir, "--background"]);
    let r = TestRunner::new(config(256)).run(&ruta_windows(), |ruta| {
        prop_assert_eq!(
            partir(&valor(&ruta)),
            vec![ruta.clone(), "--background".to_owned()]
        );
        Ok(())
    });
    if let Err(e) = r {
        panic!("{e}");
    }
}

// ---------------------------------------------------------------- B078

fn tools(archivo: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../tools/release/{archivo}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("{archivo}: {e}"))
}

#[test]
fn el_id_de_la_ventana_es_el_identificador_del_paquete_de_macos() {
    let sh = tools("macos.sh");
    assert!(
        sh.contains(&format!(
            "<key>CFBundleIdentifier</key><string>{APP_ID}</string>"
        )),
        "CFBundleIdentifier distinto de {APP_ID}"
    );
}

/// `main.rs`, with line endings normalized.
fn main_rs() -> String {
    include_str!("../src/main.rs").replace("\r\n", "\n")
}

/// Text without line breaks or repeated indentation, to find a call even if rustfmt splits
/// it into lines.
fn compacto(texto: &str) -> String {
    texto.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn main_engancha_app_id_a_la_ventana_y_este_usa_la_constante() {
    let main = main_rs();
    // Without the winit hook it does not set the name: the window does not join the .desktop.
    assert!(
        compacto(&main).contains(".with_winit_window_attributes_hook(app_id)"),
        "main.rs ya no engancha `app_id` como gancho de atributos de la ventana"
    );
    let inicio = main
        .find("\nfn app_id(")
        .expect("main.rs ya no tiene `fn app_id`");
    let cuerpo =
        compacto(&main[inicio..][..main[inicio..].find("\n}\n").unwrap_or(main.len() - inicio)]);
    // Wayland (app_id) y X11 (clase) reciben la constante, no su propia copia.
    assert!(
        cuerpo.contains("with_name(attrs, APP_ID, \"\")"),
        "Wayland sin APP_ID: {cuerpo}"
    );
    assert!(
        cuerpo.contains("with_name(attrs, APP_ID, APP_ID)"),
        "X11 sin APP_ID: {cuerpo}"
    );
    assert!(
        !main.contains(&format!("\"{APP_ID}\"")),
        "main.rs tiene el id escrito a mano"
    );
}

// ---------------------------------------------------------------- B106

proptest! {
    #![proptest_config(config(256))]

    /// With the real error from `Core::open`, that one is seen as is, in any language.
    #[test]
    fn sin_nucleo_se_ve_el_error_real(msg in "\\PC{0,40}", en in any::<bool>()) {
        let lang = if en { "en" } else { "es" };
        let real = Failure::new(lang, &lcore::Error::InvalidInput(msg));
        prop_assert_eq!(Failure::without_core(Some(&real), lang), real);
    }
}

#[test]
fn sin_error_real_sale_el_generico_de_entrada_y_salida() {
    for lang in ["es", "en"] {
        let f = Failure::without_core(None, lang);
        assert_eq!(f.kind, "io");
        assert_eq!(f.message, shard_ui::i18n::text(lang, "errGeneric"));
        assert!(!f.message.is_empty() && !f.detail.is_empty());
    }
}

/// (That a really failed `Core::open` gives an error with its reason is already tested by
/// `propiedades_textos.rs`; here only the wiring.)
/// The two branches of `main` without a core (the Ajustes page and Inicio) pass the error
/// that `Core::open` left; with `None` the generic one would always appear.
#[test]
fn main_pasa_el_error_de_core_open_en_las_dos_ramas_sin_nucleo() {
    let main = main_rs();
    let primeros: Vec<&str> = main
        .match_indices("Failure::without_core(")
        .map(|(i, p)| main[i + p.len()..].split(',').next().unwrap().trim())
        .collect();
    assert_eq!(
        primeros.len(),
        2,
        "se esperaban las dos ramas sin núcleo: {primeros:?}"
    );
    for a in primeros {
        assert!(
            a.ends_with(".as_ref()"),
            "una rama sin núcleo no pasa el error de `Core::open`: without_core({a}, ..)"
        );
    }
}
