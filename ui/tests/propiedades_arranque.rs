//! Decisiones de arranque que vivían en `main.rs` o detrás de un `cfg`, ahora
//! funciones puras que se prueban sin ventana:
//!
//! - `start_hidden` (B018): se arranca oculta solo con `--background`, sin
//!   asistente pendiente y con bandeja; una ventana oculta siempre tiene
//!   bandeja, y la bandeja solo se consulta cuando hace falta;
//! - `registry_command` (B014): el valor del registro de Windows se parte, con
//!   las reglas de `CommandLineToArgvW`, en [ruta, `--background`], sea cual
//!   sea la ruta (unidad o UNC, espacios, paréntesis, `&`, unicode);
//! - `APP_ID` (B078): es el nombre del `.desktop` del AppImage (con su
//!   `Icon=` y `StartupWMClass=`), el `Icon=` del autoarranque de Linux y el
//!   `CFBundleIdentifier` de macOS;
//! - `Failure::without_core` (B106): sin núcleo se ve el error real de
//!   `Core::open`, no el genérico.
//!
//! Límites: del `.desktop` y del `Info.plist` se lee el texto de los scripts
//! de release (`tools/release`), no el paquete ya construido; que `main.rs` use
//! `APP_ID` se comprueba mirando su código.

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::errors::Failure;
use shard_ui::settings_backend::{registry_command, registry_exe};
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
        // Invariante: si arranca oculta, hay bandeja.
        assert!(
            !oculta || tray,
            "oculta sin bandeja (background={background} primer_arranque={first_run})"
        );
    }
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

/// `CommandLineToArgvW` (y `CreateProcess` para el valor de `Run`): el primer
/// argumento va entre comillas hasta la siguiente comilla, o hasta el primer
/// espacio o tabulador, sin escapes; el resto, con las reglas de las
/// barras invertidas ante comillas (2n barras + comilla = n barras y la
/// comilla abre o cierra; 2n+1 = n barras y una comilla literal).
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

/// Un carácter válido en un nombre de archivo de Windows: letras, cifras,
/// espacios y signos que el shell trata aparte (`&`, paréntesis…), más
/// cualquier carácter unicode que no sea de control ni uno de `<>:"/\|?*`.
fn caracter() -> impl Strategy<Value = char> {
    prop_oneof![
        4 => prop::sample::select(vec![' ', ' ', '(', ')', '&', '^', '%', '!', '\'', ',', ';', '=', '[', ']', '{', '}', '+', '~', '@', '$', '#', '.', '-', '_']),
        3 => prop::sample::select(vec!['a', 'Z', '7', 'ñ', 'é', 'ü', '日', '本', 'я', '😀']),
        1 => any::<char>().prop_filter("válido en un nombre", |c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)),
    ]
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

    /// El valor del registro se parte en [ruta, `--background`], con o sin
    /// espacios en la ruta.
    #[test]
    fn el_valor_del_registro_parte_en_ruta_y_argumento(ruta in ruta_windows()) {
        let valor = registry_command(&ruta, &["--background"]);
        prop_assert_eq!(partir(&valor), vec![ruta.clone(), "--background".to_owned()], "valor: {}", valor);
    }

    /// Solo se entrecomilla lo que lo necesita: sin espacios, la ruta va tal cual.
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

#[test]
fn la_ruta_de_program_files_no_parte_en_dos() {
    let valor = registry_command(r"C:\Program Files\Shard\shard-ui.exe", &["--background"]);
    assert_eq!(
        valor,
        r#""C:\Program Files\Shard\shard-ui.exe" --background"#
    );
    assert_eq!(partir(&valor).len(), 2);
}

// ---------------------------------------------------------------- B078

fn tools(archivo: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../tools/release/{archivo}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("{archivo}: {e}"))
}

/// Líneas del cuerpo del heredoc que empieza en la línea con `<<'{marca}'`.
fn heredoc<'a>(script: &'a str, marca: &str) -> Vec<&'a str> {
    let inicio = format!("<<'{marca}'");
    let mut lineas = script.lines();
    let cabecera = lineas
        .by_ref()
        .find(|l| l.contains(&inicio))
        .unwrap_or_else(|| panic!("no hay heredoc {marca}"));
    let cuerpo: Vec<&str> = lineas.take_while(|l| *l != marca).collect();
    assert!(!cuerpo.is_empty(), "heredoc vacío tras «{cabecera}»");
    cuerpo
}

#[test]
fn el_id_de_la_ventana_es_el_del_desktop_del_appimage() {
    let sh = tools("linux.sh");
    let desktop = heredoc(&sh, "DESKTOP");
    // El archivo se llama como el id y el menú lo asocia con la ventana por
    // `Icon=` y `StartupWMClass=`.
    assert!(
        sh.lines()
            .any(|l| l.contains(&format!("cat > \"$app/{APP_ID}.desktop\""))),
        "el .desktop del AppImage no se llama {APP_ID}.desktop"
    );
    assert!(
        desktop.contains(&format!("Icon={APP_ID}").as_str()),
        "Icon= distinto de {APP_ID}: {desktop:?}"
    );
    assert!(
        desktop.contains(&format!("StartupWMClass={APP_ID}").as_str()),
        "falta StartupWMClass={APP_ID}: {desktop:?}"
    );
    assert!(
        sh.contains(&format!("/apps/{APP_ID}.png")),
        "el icono no se instala como {APP_ID}.png"
    );
    assert!(
        sh.contains(&format!("/usr/share/applications/{APP_ID}.desktop")),
        "el .desktop no se instala como {APP_ID}.desktop"
    );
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

#[cfg(target_os = "linux")]
#[test]
fn el_id_de_la_ventana_es_el_icono_del_autoarranque() {
    let d = shard_ui::autostart_linux::desktop_entry("shard-ui --background");
    assert!(d.lines().any(|l| l == format!("Icon={APP_ID}")), "{d}");
}

#[test]
fn main_usa_la_constante_y_no_su_propia_copia_del_id() {
    let main = include_str!("../src/main.rs");
    assert!(main.contains("APP_ID"), "main.rs ya no usa APP_ID");
    assert!(
        !main.contains(&format!("\"{APP_ID}\"")),
        "main.rs tiene el id escrito a mano"
    );
}

// ---------------------------------------------------------------- B106

proptest! {
    #![proptest_config(config(256))]

    /// Con el error real de `Core::open` se ve ese, tal cual, en cualquier idioma.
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

/// Una carpeta de datos que es un archivo: `Core::open` falla de verdad y la
/// UI enseña ese motivo (con la ruta), no el aviso genérico.
#[test]
fn una_carpeta_de_datos_imposible_enseña_su_motivo() {
    let tmp = tempfile::tempdir().unwrap();
    let archivo = tmp.path().join("datos");
    std::fs::write(&archivo, b"no soy una carpeta").unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let Err(e) = rt.block_on(lcore::Core::open(lcore::Options {
        data_dir: Some(archivo.clone()),
        ..Default::default()
    })) else {
        panic!("Core::open abrió un archivo como carpeta de datos")
    };
    let real = Failure::new("es", &e);
    let visto = Failure::without_core(Some(&real), "es");
    assert_eq!(visto, real);
    assert_ne!(
        visto,
        Failure::without_core(None, "es"),
        "se ve el aviso genérico y no «{}»",
        real.detail
    );
}
