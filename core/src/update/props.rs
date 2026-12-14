//! Propiedades del actualizador: solo se abren enlaces `https://` del
//! manifiesto, cada paquete se reconoce por dónde está su ejecutable y cada
//! paquete tiene su clave en el `latest.json` que genera `tools/shard-release`.

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;

/// Comienzos de enlace con los que se cuela un esquema peligroso: otros
/// esquemas, `https` con otra forma, espacios y controles delante.
fn comienzo() -> impl Strategy<Value = &'static str> {
    prop::sample::select(
        &[
            "https://",
            "https://",
            "HTTPS://",
            "Https://",
            " https://",
            "\thttps://",
            "\r\nhttps://",
            "\0https://",
            "\u{feff}https://",
            "https:/",
            "https:",
            "https//",
            "http://",
            "ftp://",
            "file:///",
            "file://",
            "ms-msdt:",
            "javascript:",
            "data:text/html,",
            "//",
            "\\\\servidor\\",
            "",
        ][..],
    )
}

fn enlace() -> impl Strategy<Value = String> {
    prop_oneof![
        (comienzo(), "\\PC{0,24}").prop_map(|(a, b)| format!("{a}{b}")),
        (comienzo(), "[a-z0-9./:?=&%#@_-]{0,24}").prop_map(|(a, b)| format!("{a}{b}")),
        "\\PC{0,24}",
        ".{0,24}",
    ]
}

fn paquete() -> impl Strategy<Value = Package> {
    prop_oneof![
        "\\PC{0,12}".prop_map(|p| Package::AppImage {
            path: PathBuf::from(p)
        }),
        Just(Package::Flatpak),
        Just(Package::Arch),
        Just(Package::WindowsInstaller),
        Just(Package::Archive),
        Just(Package::MacApp),
        Just(Package::Unpackaged),
    ]
}

fn info(package: Package, url: &str, notes_url: Option<&str>) -> UpdateInfo {
    UpdateInfo {
        version: "0.2.0".into(),
        current: "0.1.0".into(),
        pub_date: None,
        notes: None,
        notes_url: https_only(notes_url.map(str::to_owned)),
        package,
        artifact: Some(Artifact {
            url: url.into(),
            size: 1,
            sha256: "00".into(),
            signature: "x".into(),
        }),
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Del manifiesto solo sale un enlace `https://`: el botón de descargar
    /// no puede acabar en `ShellExecute` con otro esquema.
    ///
    /// Ojo: lo de las notas es casi tautológico, porque `info()` ya pasa
    /// `notes_url` por `https_only`; quitar ese filtro de `check_update` no lo
    /// caza este test sino `tests/actualizador_enlaces.rs`.
    #[test]
    fn solo_se_abre_https(url in enlace(), package in paquete(), notes in prop::option::of(enlace())) {
        let info = info(package, &url, notes.as_deref());
        let abierto = info.download_url();
        prop_assert!(abierto.starts_with("https://"), "{abierto:?}");
        if url.starts_with("https://") {
            prop_assert_eq!(abierto, url.as_str());
        } else {
            prop_assert_eq!(abierto, DOWNLOAD_PAGE);
        }
        match (&info.notes_url, &notes) {
            (Some(n), Some(orig)) => {
                prop_assert!(orig.starts_with("https://"));
                prop_assert_eq!(n, orig);
            }
            (Some(n), None) => prop_assert!(false, "notas inventadas: {n:?}"),
            (None, Some(orig)) => prop_assert!(!orig.starts_with("https://"), "{orig:?}"),
            (None, None) => {}
        }
    }
}

/// Una ruta de ejecutable y el paquete que debe salir de ella.
#[derive(Debug, Clone)]
struct Instalacion {
    exe: String,
    uninstaller: bool,
    esperado: Option<Package>,
}

fn nombre() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-zA-Z0-9]{1,8}",
        "[a-zA-Z0-9]{1,6} [a-zA-Z0-9]{1,6}",
        "[ñéü😀a-z]{1,6}",
    ]
}

/// Carpetas del instalador: los paquetes cuelgan de `prefijo/…`.
fn prefijo() -> impl Strategy<Value = String> {
    prop::collection::vec(nombre(), 0..5).prop_map(|v| {
        let mut partes = vec!["r".to_owned()];
        partes.extend(v);
        partes.join("/")
    })
}

fn instalacion() -> impl Strategy<Value = Instalacion> {
    let app = (
        prefijo(),
        nombre(),
        prop::sample::select(&["app", "app", "App", "apps", "pkg", ""][..]),
        prop::sample::select(&["Contents", "Contents", "Otra"][..]),
        prop::sample::select(&["MacOS", "MacOS", "macos", "Resources"][..]),
        any::<bool>(),
    )
        .prop_map(|(pre, stem, ext, contents, dir, uninstaller)| {
            let carpeta = if ext.is_empty() {
                stem
            } else {
                format!("{stem}.{ext}")
            };
            let esperado = (ext == "app" && dir == "MacOS").then_some(Package::MacApp);
            // Si no es una app, cae al resto de reglas por el nombre del
            // directorio del ejecutable (`MacOS`/`Resources`: ninguna encaja).
            let esperado = esperado.or(uninstaller.then_some(Package::WindowsInstaller));
            Instalacion {
                exe: format!("/{pre}/{carpeta}/{contents}/{dir}/shard-ui"),
                uninstaller,
                esperado,
            }
        });
    let suelto = (
        prefijo(),
        prop_oneof![
            "Shard-[0-9]\\.[0-9]\\.[0-9]-(linux|windows|macos)-(x86_64|aarch64)",
            "Shard-[a-z0-9]{0,6}",
            "Shard-",
            "shard-[a-z0-9]{0,6}",
            "Shard[a-z0-9]{0,6}",
            "[ShAr]{0,5}-[a-z0-9]{0,4}",
            nombre(),
        ],
        any::<bool>(),
    )
        .prop_map(|(pre, dir, uninstaller)| {
            let esperado = if uninstaller {
                Some(Package::WindowsInstaller)
            } else {
                dir.starts_with("Shard-").then_some(Package::Archive)
            };
            Instalacion {
                exe: format!("/{pre}/{dir}/shard-ui"),
                uninstaller,
                esperado,
            }
        });
    prop_oneof![app, suelto]
}

proptest! {
    #![proptest_config(config(256))]

    /// El paquete sale de la ruta del ejecutable: `.app/Contents/MacOS` es la
    /// app de macOS, un `Uninstall.exe` al lado es el instalador de Windows y
    /// una carpeta `Shard-…` es el archivo descomprimido; el resto, ninguno.
    #[test]
    fn el_paquete_sale_de_la_ruta(i in instalacion()) {
        let obtenido = Package::from_exe(Path::new(&i.exe), i.uninstaller);
        prop_assert_eq!(obtenido, i.esperado.clone(), "{:?}", i);
    }
}

/// Lo que escribe `tools/shard-release` en `latest.json`: cada sufijo de
/// archivo de la release con su clave.
fn claves_de_la_release() -> Vec<(String, String)> {
    let src = std::fs::read_to_string(format!(
        "{}/../tools/shard-release/src/lib.rs",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let kinds = src.split("const KINDS").nth(1).unwrap();
    let kinds = kinds.split("];").next().unwrap();
    // Cada línea es `("-sufijo", "clave"),`.
    let claves: Vec<(String, String)> = kinds
        .lines()
        .filter_map(|l| l.trim().strip_prefix("(\""))
        .filter_map(|l| {
            let mut c = l.split('"');
            let sufijo = c.next()?;
            let clave = c.nth(1)?;
            Some((sufijo.to_owned(), clave.to_owned()))
        })
        .collect();
    assert!(claves.len() >= 5, "{claves:?}");
    claves
}

#[test]
fn la_release_trae_una_clave_por_paquete() {
    // Cada paquete empaquetado, en el sistema donde se publica, pide la clave
    // del archivo que le toca: el instalador con el instalador, el ZIP con el
    // ZIP. Si se cruzaran, el botón de actualizar bajaría el archivo de otro.
    let claves = claves_de_la_release();
    let casos = [
        (
            Package::AppImage { path: "/x".into() },
            "linux",
            "-linux-x86_64.AppImage",
        ),
        (Package::Archive, "linux", "-linux-x86_64.tar.gz"),
        (
            Package::WindowsInstaller,
            "windows",
            "-windows-x86_64-setup.exe",
        ),
        (Package::Archive, "windows", "-windows-x86_64.zip"),
        (Package::MacApp, "macos", "-macos-universal.dmg"),
    ];
    for (p, os, sufijo) in &casos {
        let pedida = p.artifact_key_for(os, "x86_64").unwrap();
        let escrita = claves
            .iter()
            .find(|(s, _)| s == sufijo)
            .unwrap_or_else(|| panic!("la release no escribe {sufijo}: {claves:?}"));
        assert_eq!(pedida, escrita.1, "{p:?} {os}: {sufijo}");
    }
    for (sufijo, k) in &claves {
        assert!(
            casos.iter().any(|(_, _, s)| s == sufijo),
            "la release escribe {sufijo} ({k}), que ningún paquete pide"
        );
    }
}

proptest! {
    #![proptest_config(config(128))]

    /// Todo paquete empaquetado tiene clave de archivo, de la forma
    /// `{os}-{arch}-{tipo}` (la del DMG, universal); solo el que no está
    /// empaquetado se queda sin ella.
    #[test]
    fn cada_paquete_tiene_su_clave(
        package in paquete(),
        os in prop::sample::select(&["linux", "windows", "macos"][..]),
        arch in prop::sample::select(&["x86_64", "aarch64"][..]),
    ) {
        let clave = package.artifact_key_for(os, arch);
        match &package {
            Package::Unpackaged => prop_assert_eq!(clave, None),
            Package::MacApp => prop_assert_eq!(clave.as_deref(), Some("macos-universal-dmg")),
            other => {
                let k = clave.expect("un paquete empaquetado tiene clave");
                prop_assert!(k.starts_with(&format!("{os}-{arch}-")), "{other:?}: {k}");
                prop_assert!(k.len() > os.len() + arch.len() + 2, "{k}");
            }
        }
    }
}
