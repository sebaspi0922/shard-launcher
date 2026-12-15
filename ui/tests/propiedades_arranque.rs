//! Decisiones de arranque que vivían en `main.rs` o detrás de un `cfg`, ahora
//! funciones puras que se prueban sin ventana:
//!
//! - `start_hidden` (B018): se arranca oculta solo con `--background`, sin
//!   asistente pendiente y con bandeja; una ventana oculta siempre tiene
//!   bandeja, y la bandeja solo se consulta cuando hace falta;
//! - `registry_exe` (B014): el valor del registro de Windows (`ruta args`) se
//!   parte, con las reglas de `CommandLineToArgvW`, en [ruta, `--background`],
//!   sea cual sea la ruta (unidad o UNC, espacios, paréntesis, `&`, unicode).
//!   En Windows se comprueba además con `autostart_for`, el que usa el
//!   autoarranque de verdad, y lo que guarda `auto-launch`;
//! - `APP_ID` (B078): es el nombre del `.desktop` del AppImage (con su
//!   `Icon=`), el `Icon=` del autoarranque de Linux y el
//!   `CFBundleIdentifier` de macOS;
//! - `Failure::without_core` (B106): sin núcleo se ve el error real de
//!   `Core::open`, no el genérico.
//!
//! Límites: del `.desktop` y del `Info.plist` se lee el texto de los scripts
//! de release (`tools/release`), no el paquete ya construido. De `main.rs`
//! solo se lee el texto (el cableado no se puede llamar desde un test):
//! que ocultar la ventana pase por `start_hidden`, que `app_id` se enganche a
//! la ventana y use `APP_ID`, y que las dos ramas sin núcleo pasen el error de
//! `Core::open`. Las pruebas de `start_hidden` y `without_core` prueban la
//! función, no su uso: ese uso es lo que mira el texto de `main.rs`. El valor
//! que `auto-launch` escribe en el registro de verdad no se comprueba.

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
        // Invariante: si arranca oculta, hay bandeja.
        assert!(
            !oculta || tray,
            "oculta sin bandeja (background={background} primer_arranque={first_run})"
        );
    }
}

/// La función se prueba arriba; aquí, que `main` oculta la ventana por ella
/// y no por su propia condición: la condición del `if` es exactamente la
/// llamada (sin `args.background ||`, sin `!`, sin otra cosa alrededor).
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
    // Sin espacios ni saltos y sin la coma final que pone rustfmt al partir
    // la llamada en líneas.
    let condicion: String = antes[si + 3..si + hasta]
        .split_whitespace()
        .collect::<String>()
        .replace(",)", ")");
    assert_eq!(
        condicion,
        "shard_ui::window::start_hidden(args.background,first_run,shard_ui::window::tray_host_available)",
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

/// El valor de `Run` que escribe `auto-launch`: `ruta args` unidos con un
/// espacio, con la ruta como la deja `registry_exe`.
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

    /// El valor del registro se parte en [ruta, `--background`], con o sin
    /// espacios en la ruta.
    #[test]
    fn el_valor_del_registro_parte_en_ruta_y_argumento(ruta in ruta_windows()) {
        let valor = valor_de_run(&ruta, &["--background"]);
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
    let valor = valor_de_run(r"C:\Program Files\Shard\shard-ui.exe", &["--background"]);
    assert_eq!(
        valor,
        r#""C:\Program Files\Shard\shard-ui.exe" --background"#
    );
    assert_eq!(partir(&valor).len(), 2);
}

/// El autoarranque que usa la aplicación en Windows (`autostart_for`, el de
/// `autostart()` salvo por la ruta del ejecutable), con lo que guarda
/// `auto-launch` para escribir en `Run`: `ruta args`. Construirlo no escribe
/// en el registro.
#[cfg(windows)]
#[test]
fn el_autoarranque_de_windows_parte_en_ruta_y_argumento() {
    use shard_ui::settings_backend::autostart_for;
    let valor = |exe: &str| {
        let a = autostart_for(exe).expect("build no escribe en el registro");
        format!("{} {}", a.get_app_path(), a.get_args().join(" "))
    };
    let exe = r"C:\Program Files\Shard\shard-ui.exe";
    assert_eq!(partir(&valor(exe)), [exe, "--background"]);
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
    // `Icon=`.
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

/// `main.rs`, con finales de línea normalizados.
fn main_rs() -> String {
    include_str!("../src/main.rs").replace("\r\n", "\n")
}

/// Texto sin saltos ni sangrías repetidas, para buscar una llamada aunque
/// rustfmt la parta en líneas.
fn compacto(texto: &str) -> String {
    texto.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn main_engancha_app_id_a_la_ventana_y_este_usa_la_constante() {
    let main = main_rs();
    // Sin el gancho winit no pone el nombre: la ventana no se une al .desktop.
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

/// Las dos ramas de `main` sin núcleo (la página de Ajustes y Inicio) pasan el
/// error que dejó `Core::open`; con `None` siempre saldría el genérico.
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
