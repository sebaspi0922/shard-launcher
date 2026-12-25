//! Updater properties: only `https://` links from the manifest are opened, each
//! package is recognized by where its executable is, each packaged package has its
//! file key in the manifest and versions are read and ordered as (major, minor, patch,
//! revision), with pre-releases right before their stable one.

use proptest::prelude::*;

use super::*;
use crate::proptest_util::config;

/// Link beginnings that smuggle in a dangerous scheme: other schemes, `https` in another
/// form, spaces and controls in front.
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
        Just(Package::Deb),
        Just(Package::Rpm),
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
        from_repository: false,
    }
}

proptest! {
    #![proptest_config(config(256))]

    /// Only an `https://` link comes out of the manifest: the download button cannot end
    /// in `ShellExecute` with another scheme.
    ///
    /// Note: the part about notes is almost tautological, because `info()` already passes
    /// `notes_url` through `https_only`; removing that filter from `check_update` is not
    /// caught by this test but by `tests/actualizador_enlaces.rs`.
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

/// An executable path and the package that must come out of it.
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

/// Installer folders: the packages hang from `prefijo/…`.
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
        prop::sample::select(&["app", "app", "apps", "pkg", ""][..]),
        prop::sample::select(&["MacOS", "MacOS", "Resources"][..]),
        any::<bool>(),
    )
        .prop_map(|(pre, stem, ext, dir, uninstaller)| {
            let carpeta = if ext.is_empty() {
                stem
            } else {
                format!("{stem}.{ext}")
            };
            let esperado = (ext == "app" && dir == "MacOS").then_some(Package::MacApp);
            // If it is not an app, it falls to the rest of the rules by the name of the
            // executable's directory (`MacOS`/`Resources`: none fits).
            let esperado = esperado.or(uninstaller.then_some(Package::WindowsInstaller));
            Instalacion {
                exe: format!("/{pre}/{carpeta}/Contents/{dir}/shard-ui"),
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

    /// The package comes from the executable path: `.app/Contents/MacOS` is the macOS app,
    /// an `Uninstall.exe` next to it is the Windows installer and a `Shard-…` folder is the
    /// unpacked archive; anything else, none.
    #[test]
    fn el_paquete_sale_de_la_ruta(i in instalacion()) {
        let obtenido = Package::from_exe(Path::new(&i.exe), i.uninstaller);
        prop_assert_eq!(obtenido, i.esperado.clone(), "{:?}", i);
    }
}

proptest! {
    #![proptest_config(config(128))]

    /// Every packaged package has a file key, of the form `{os}-{arch}-{type}` (the DMG's,
    /// universal); only the one that is not packaged has none.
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

/// Four version numbers: small (so they collide) and across the whole range.
fn numeros() -> impl Strategy<Value = [u64; 4]> {
    let n = prop_oneof![0u64..4, 0u64..1000, any::<u64>()];
    prop::array::uniform4(n)
}

/// The version as text: `a.b.c` or `a.b.c.rN`, with a leading `v`, spaces and a
/// trailing `+meta`, like those `Version::parse` accepts.
fn escrita(
    [a, b, c, r]: [u64; 4],
    con_revision: bool,
    uves: usize,
    espacios: &str,
    meta: Option<&str>,
) -> String {
    let mut s = format!("{}{a}.{b}.{c}", "v".repeat(uves));
    if con_revision || r != 0 {
        s.push_str(&format!(".r{r}"));
    }
    if let Some(m) = meta {
        s.push('+');
        s.push_str(m);
    }
    format!("{espacios}{s}{espacios}")
}

proptest! {
    #![proptest_config(config(512))]

    /// A version written in any of the valid forms is read with its four numbers, and two
    /// versions are ordered like their tuples (major, minor, patch, revision): it is what
    /// decides whether to update, so a skewed order would be a version downgrade.
    #[test]
    fn la_version_se_lee_y_se_ordena_como_su_tupla(
        a in numeros(),
        b in numeros(),
        rev_a in any::<bool>(),
        rev_b in any::<bool>(),
        uves in 0usize..3,
        espacios in prop::sample::select(&["", " ", "\t", "\n"][..]),
        meta in prop::option::of("[a-z0-9.]{0,6}"),
    ) {
        let sa = escrita(a, rev_a, uves, espacios, meta.as_deref());
        let sb = escrita(b, rev_b, 0, "", None);
        let (va, vb) = (Version::parse(&sa), Version::parse(&sb));
        prop_assert_eq!(&va, &Some(Version::estable(a)), "{:?}", sa);
        prop_assert_eq!(&vb, &Some(Version::estable(b)), "{:?}", sb);
        let (va, vb) = (va.unwrap(), vb.unwrap());
        prop_assert_eq!(va.cmp(&vb), a.cmp(&b), "{:?} contra {:?}", sa, sb);
        prop_assert_eq!(va > vb, a > b);
        prop_assert_eq!(va == vb, a == b);
    }

    /// A pre-release (`-beta.1`, `-rc.2`...) goes right before its stable one: below it and
    /// above any lower version. It is written the same way it is read.
    #[test]
    fn la_prerelease_va_antes_de_su_estable(
        n in numeros(),
        menor in numeros(),
        pre in "(alpha|beta|rc|[0-9A-Za-z-]{1,5})(\\.(0|[1-9][0-9]{0,3}|[A-Za-z-][0-9A-Za-z-]{0,4})){0,3}",
        meta in prop::option::of("[a-z0-9.]{0,6}"),
    ) {
        // `[0-9A-Za-z-]{1,5}` also gives numbers with leading zeros (`007`), which semver does
        // not allow.
        let primero = pre.split('.').next().unwrap_or_default();
        prop_assume!(
            primero.len() == 1
                || !primero.starts_with('0')
                || !primero.bytes().all(|b| b.is_ascii_digit())
        );
        let [a, b, c, _] = n;
        let mut s = format!("{a}.{b}.{c}-{pre}");
        if let Some(m) = &meta {
            s.push('+');
            s.push_str(m);
        }
        let v = Version::parse(&s);
        prop_assert!(v.is_some(), "{:?}", s);
        let v = v.unwrap();
        prop_assert_eq!(v.to_string(), format!("{a}.{b}.{c}-{pre}"));
        prop_assert_eq!(Version::parse(&v.to_string()), Some(v.clone()));
        prop_assert!(v < Version::estable([a, b, c, 0]), "{:?}", s);
        if menor[..3] < n[..3] {
            prop_assert!(v > Version::estable(menor), "{:?} contra {:?}", s, menor);
        }
    }

    /// A version of the kinds that do not exist (empty or malformed pre-release, extra or
    /// missing parts, revision without `r`, numbers that do not fit) is not read: it is
    /// never mistaken for another.
    #[test]
    fn las_formas_raras_no_se_leen(
        n in numeros(),
        mala in prop::sample::select(&[
            "{a}.{b}.{c}-",
            "{a}.{b}.{c}-beta..{r}",
            "{a}.{b}.{c}-beta.",
            "{a}.{b}.{c}-beta.0{r}",
            "{a}.{b}.{c}.r{r}-beta",
            "{a}.{b}.{c}-be ta",
            "{a}.{b}.{c}.{r}",
            "{a}.{b}.{c}.r",
            "{a}.{b}.{c}.rx",
            "{a}.{b}.{c}.r{r}.{r}",
            "{a}.{b}.{c}.r-{r}",
            "{a}.{b}",
            "{a}",
            "{a}.{b}.",
            "{a}..{c}",
            ".{b}.{c}",
            "-{a}.{b}.{c}",
            "{a}.{b}.{c}.r{r}\0",
            "{a}.{b} .{c}",
            "x{a}.{b}.{c}",
            "V{a}.{b}.{c}",
            "{a}.{b}.99999999999999999999",
            "",
            "v",
            "+",
        ][..]),
    ) {
        let s = mala
            .replace("{a}", &n[0].to_string())
            .replace("{b}", &n[1].to_string())
            .replace("{c}", &n[2].to_string())
            .replace("{r}", &n[3].to_string());
        prop_assert_eq!(Version::parse(&s), None, "{:?}", s);
    }

    /// With any text, `parse` does not panic and what it reads comes out equal when written
    /// in its canonical form and read again.
    #[test]
    fn cualquier_texto_no_rompe_la_lectura(
        s in prop_oneof![
            crate::proptest_util::weird_string(),
            "[0-9a-zv.+\\- \n]{0,14}",
        ],
    ) {
        if let Some(v) = Version::parse(&s) {
            prop_assert_eq!(Version::parse(&v.to_string()), Some(v), "{:?}", s);
        }
    }
}
