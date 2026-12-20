//! Properties of the Linux graphics library check (`libs_linux`): for any environment and
//! any set of present libraries, the diagnosis says exactly what is missing, and the message
//! names the package for each distro. All with the environment and the probe injected: no
//! display or dlopen.
//!
//! What is left out is what needs a machine without the real libraries: whether winit opens
//! those same sonames (here the list is the one the module says) and the zenity/kdialog
//! dialog.

#![cfg(target_os = "linux")]

use std::collections::{BTreeSet, HashMap};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::libs_linux::{
    Diagnostico, Distro, Sesion, diagnosticar, diagnosticar_error, distro, mensaje_faltan,
};

/// Fixed seed and no persistence: CI is deterministic.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// What winit 0.30 opens with dlopen on X11, in this order.
const X11: [&str; 6] = [
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXi.so.6",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
];
/// Y en Wayland.
const WAYLAND: [&str; 2] = ["libwayland-client.so.0", "libxkbcommon.so.0"];
/// All of them, without repeats.
const TODAS: [&str; 7] = [
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXi.so.6",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libwayland-client.so.0",
];

/// Package of each soname on Debian/Ubuntu, Fedora, Arch and openSUSE.
fn paquete(soname: &str, d: Distro) -> &'static str {
    let fila = match soname {
        "libX11.so.6" => ["libx11-6", "libX11", "libx11", "libX11-6"],
        "libX11-xcb.so.1" => ["libx11-xcb1", "libX11-xcb", "libx11", "libX11-xcb1"],
        "libXcursor.so.1" => ["libxcursor1", "libXcursor", "libxcursor", "libXcursor1"],
        "libXi.so.6" => ["libxi6", "libXi", "libxi", "libXi6"],
        "libxkbcommon.so.0" => [
            "libxkbcommon0",
            "libxkbcommon",
            "libxkbcommon",
            "libxkbcommon0",
        ],
        "libxkbcommon-x11.so.0" => [
            "libxkbcommon-x11-0",
            "libxkbcommon-x11",
            "libxkbcommon-x11",
            "libxkbcommon-x11-0",
        ],
        "libwayland-client.so.0" => [
            "libwayland-client0",
            "libwayland-client",
            "wayland",
            "libwayland-client0",
        ],
        o => panic!("soname desconocida {o}"),
    };
    match d {
        Distro::Debian | Distro::Desconocida => fila[0],
        Distro::Fedora => fila[1],
        Distro::Arch => fila[2],
        Distro::Suse => fila[3],
    }
}

fn comando(d: Distro) -> &'static str {
    match d {
        Distro::Debian | Distro::Desconocida => "sudo apt install",
        Distro::Fedora => "sudo dnf install",
        Distro::Arch => "sudo pacman -S",
        Distro::Suse => "sudo zypper install",
    }
}

/// Value of a session variable: unset, empty or with text.
fn variable(con_texto: &'static [&'static str]) -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some(String::new())),
        proptest::sample::select(con_texto).prop_map(|s| Some(s.to_owned()))
    ]
}

/// SLINT_BACKEND and whether winit is the one used (with aliases and uppercase).
fn backend() -> impl Strategy<Value = (Option<String>, bool)> {
    let usa_winit = vec![
        "",
        "winit",
        "winit-software",
        "Winit-Software",
        "WINIT",
        "gl",
        "femtovg",
        "skia",
        "sw",
        "software",
        "vello",
    ];
    let otros = vec![
        "testing",
        "qt",
        "qt-x",
        "linuxkms-software",
        "Testing",
        "linuxkms",
        "otro",
    ];
    prop_oneof![
        Just((None, true)),
        proptest::sample::select(usa_winit).prop_map(|b| (Some(b.to_owned()), true)),
        proptest::sample::select(otros).prop_map(|b| (Some(b.to_owned()), false)),
    ]
}

fn entorno(pares: Vec<(&'static str, Option<String>)>) -> impl Fn(&str) -> Option<String> {
    let m: HashMap<&str, String> = pares
        .into_iter()
        .filter_map(|(k, v)| Some((k, v?)))
        .collect();
    move |k| m.get(k).cloned()
}

/// Which libraries are present: one per soname of `TODAS`.
fn presentes() -> impl Strategy<Value = BTreeSet<&'static str>> {
    proptest::collection::vec(any::<bool>(), TODAS.len()).prop_map(|v| {
        TODAS
            .iter()
            .zip(v)
            .filter_map(|(s, hay)| hay.then_some(*s))
            .collect()
    })
}

fn faltan_de(lista: &[&'static str], hay: &BTreeSet<&str>) -> Vec<&'static str> {
    lista.iter().copied().filter(|s| !hay.contains(s)).collect()
}

fn no_vacia(v: &Option<String>) -> bool {
    v.as_ref().is_some_and(|s| !s.is_empty())
}

proptest! {
    #![proptest_config(config(512))]

    /// For any environment and any combination of libraries: the diagnosis is the one that
    /// corresponds to the session winit will choose, `faltan` is exactly what is not there (in
    /// order) and it only falls back to X11 when only libwayland-client is missing and X11 is
    /// complete.
    #[test]
    fn el_diagnostico_dice_justo_lo_que_falta(
        wl_display in variable(&["wayland-0"]),
        wl_socket in variable(&["3"]),
        display in variable(&[":0", ":1"]),
        (slint, winit) in backend(),
        hay in presentes(),
    ) {
        let (wl, x) = (no_vacia(&wl_display) || no_vacia(&wl_socket), no_vacia(&display));
        let var = entorno(vec![
            ("WAYLAND_DISPLAY", wl_display),
            ("WAYLAND_SOCKET", wl_socket),
            ("DISPLAY", display),
            ("SLINT_BACKEND", slint),
        ]);
        let d = diagnosticar(var, |s| hay.contains(s));
        let esperado = if !winit {
            Diagnostico::Ok
        } else if wl {
            let f = faltan_de(&WAYLAND, &hay);
            if f.is_empty() {
                Diagnostico::Ok
            } else if f == ["libwayland-client.so.0"] && x && faltan_de(&X11, &hay).is_empty() {
                Diagnostico::ForzarX11
            } else {
                Diagnostico::Faltan { sesion: Sesion::Wayland, faltan: f }
            }
        } else if x {
            let f = faltan_de(&X11, &hay);
            if f.is_empty() { Diagnostico::Ok } else { Diagnostico::Faltan { sesion: Sesion::X11, faltan: f } }
        } else {
            Diagnostico::SinSesion
        };
        prop_assert_eq!(d, esperado);
    }

    /// The central case of the bug: Wayland session without libwayland-client and with the X11
    /// ones complete (or with a few fewer): forcing X11 is requested only if there is a DISPLAY
    /// (whichever) and nothing from X11 is missing; otherwise, it says what is missing from
    /// Wayland. The general case almost never gets here (1 in 512), so it has its own strategy.
    #[test]
    fn solo_falta_libwayland_client(
        wl_display in variable(&["wayland-0"]),
        wl_socket in variable(&["3"]),
        display in variable(&[":0", ":1", "localhost:10.0"]),
        slint in prop_oneof![
            Just(None),
            proptest::sample::select(vec!["", "winit", "winit-software", "femtovg", "skia", "software"])
                .prop_map(|b| Some(b.to_owned())),
        ],
        quita in prop_oneof![
            3 => Just(vec![]),
            1 => proptest::sample::subsequence(&X11[..], 1..=3),
        ],
    ) {
        prop_assume!(no_vacia(&wl_display) || no_vacia(&wl_socket));
        let x = no_vacia(&display);
        let hay: BTreeSet<&str> = X11.iter().copied().filter(|s| !quita.contains(s)).collect();
        let var = entorno(vec![
            ("WAYLAND_DISPLAY", wl_display),
            ("WAYLAND_SOCKET", wl_socket),
            ("DISPLAY", display),
            ("SLINT_BACKEND", slint),
        ]);
        let f = faltan_de(&WAYLAND, &hay);
        let esperado = if f == ["libwayland-client.so.0"] && x && quita.is_empty() {
            Diagnostico::ForzarX11
        } else {
            Diagnostico::Faltan { sesion: Sesion::Wayland, faltan: f }
        };
        prop_assert_eq!(diagnosticar(var, |s| hay.contains(s)), esperado);
    }

    /// winit's xlib error does not say which one is missing: it probes again and names what is
    /// missing; if nothing is missing, nothing is invented.
    #[test]
    fn el_error_de_xlib_nombra_lo_que_falta(hay in presentes()) {
        let error = "Error initializing winit event loop: Failed to load one of xlib's shared libraries";
        let f = faltan_de(&X11, &hay);
        let esperado = (!f.is_empty()).then_some(Diagnostico::Faltan { sesion: Sesion::X11, faltan: f });
        prop_assert_eq!(diagnosticar_error(error, |s| hay.contains(s)), esperado);
    }

    /// For any non-empty list of libraries, in any distro and language, the message names each
    /// library and its package (once and in order) in that distro's install command (and in the
    /// other three if it is not known), in the requested language.
    #[test]
    fn el_mensaje_nombra_el_paquete_de_cada_distro(
        // Shuffled: the real Wayland order (libwayland-client before libxkbcommon) is not that of
        // `TODAS`, and the message must follow the order of the list it receives.
        faltan in proptest::sample::subsequence(&TODAS[..], 1..=TODAS.len()).prop_shuffle(),
        d in proptest::sample::select(vec![Distro::Debian, Distro::Fedora, Distro::Arch, Distro::Suse, Distro::Desconocida]),
        en in any::<bool>(),
        wayland in any::<bool>(),
    ) {
        let sesion = if wayland { Sesion::Wayland } else { Sesion::X11 };
        let m = mensaje_faltan(sesion, &faltan, d, en, "shard");
        prop_assert!(m.contains(&faltan.join(", ")), "{m}");
        // The language: English asks for «Install» and never «Instálalas», and the other way
        // around.
        let (propio, ajeno) = if en { ("Install", "Instálalas") } else { ("Instálalas", "Install") };
        prop_assert!(m.contains(propio), "sin «{propio}» (en = {en}) en:\n{m}");
        prop_assert!(!m.contains(ajeno), "«{ajeno}» en un mensaje con en = {en}:\n{m}");
        prop_assert!(m.contains(if wayland { "Wayland" } else { "X11" }), "{m}");
        let distros = if d == Distro::Desconocida { vec![Distro::Debian, Distro::Fedora, Distro::Arch] } else { vec![d] };
        for d in distros {
            let cmd = comando(d);
            let linea = m.lines().find(|l| l.trim_start().starts_with(cmd) || l.contains(&format!(": {cmd}")));
            let linea = linea.unwrap_or_else(|| panic!("sin orden «{cmd}» en:\n{m}"));
            let tras = &linea[linea.find(cmd).unwrap() + cmd.len()..];
            // Each package once and in the order they are missing (libx11 serves two libraries on
            // Arch: it is not repeated).
            let puestos: Vec<&str> = tras.split_whitespace().collect();
            let mut debidos: Vec<&str> = Vec::new();
            for p in faltan.iter().map(|s| paquete(s, d)) {
                if !debidos.contains(&p) {
                    debidos.push(p);
                }
            }
            prop_assert_eq!(puestos, debidos, "paquetes de {:?} en:\n{}", d, m);
        }
    }

    /// Any `/etc/os-release` never panics, and a known ID (with quotes or uppercase) always
    /// gives its distro.
    #[test]
    fn la_distro_no_entra_en_panico(texto in "\\PC{0,200}", ruido in "[A-Za-z_=\"' \\n-]{0,60}") {
        let _ = distro(&texto);
        let _ = distro(&ruido);
    }

    #[test]
    fn un_id_conocido_da_su_distro(
        (id, esperada) in proptest::sample::select(vec![
            ("debian", Distro::Debian), ("ubuntu", Distro::Debian), ("fedora", Distro::Fedora),
            ("rhel", Distro::Fedora), ("arch", Distro::Arch), ("opensuse-leap", Distro::Suse),
            ("sles", Distro::Suse), ("nixos", Distro::Desconocida),
        ]),
        comillas in proptest::sample::select(vec!["", "\"", "'"]),
        mayusculas in any::<bool>(),
        antes in "(NAME=\"[a-z ]{0,8}\"\\n)?",
    ) {
        let id = if mayusculas { id.to_ascii_uppercase() } else { id.to_owned() };
        prop_assert_eq!(distro(&format!("{antes}ID={comillas}{id}{comillas}\n")), esperada);
    }

    /// The other known winit errors are recognized with any text around them and with any
    /// probe: without a session and without libwayland.
    #[test]
    fn los_errores_de_sesion_y_de_wayland_se_reconocen(
        antes in "\\PC{0,40}",
        despues in "\\PC{0,40}",
        hay in presentes(),
        sin_sesion in any::<bool>(),
    ) {
        let (frase, esperado) = if sin_sesion {
            (
                "neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set",
                Diagnostico::SinSesion,
            )
        } else {
            (
                "wayland library could not be loaded",
                Diagnostico::Faltan { sesion: Sesion::Wayland, faltan: vec!["libwayland-client.so.0"] },
            )
        };
        let error = format!("{antes}{frase}{despues}");
        prop_assert_eq!(diagnosticar_error(&error, |s| hay.contains(s)), Some(esperado));
    }

    /// An unknown ID takes the distro of the first known term of `ID_LIKE` (with or without
    /// quotes); and a known ID wins over `ID_LIKE`.
    #[test]
    fn id_like_decide_cuando_el_id_no_se_conoce(
        id in proptest::sample::select(vec!["linuxmint", "rocky", "endeavouros", "nixos", ""]),
        like in proptest::collection::vec(
            proptest::sample::select(vec![
                ("debian", Some(Distro::Debian)), ("ubuntu", Some(Distro::Debian)),
                ("fedora", Some(Distro::Fedora)), ("rhel", Some(Distro::Fedora)),
                ("centos", Some(Distro::Fedora)), ("arch", Some(Distro::Arch)),
                ("suse", Some(Distro::Suse)), ("opensuse", Some(Distro::Suse)),
                ("otro", None), ("nixos", None),
            ]),
            0..4,
        ),
        comillas in proptest::sample::select(vec!["", "\"", "'"]),
        conocido in proptest::option::of(proptest::sample::select(vec![
            ("debian", Distro::Debian), ("fedora", Distro::Fedora),
            ("arch", Distro::Arch), ("sles", Distro::Suse),
        ])),
    ) {
        let terminos: Vec<&str> = like.iter().map(|(t, _)| *t).collect();
        let linea_like = format!("ID_LIKE={comillas}{}{comillas}\n", terminos.join(" "));
        let (linea_id, esperada) = match conocido {
            Some((c, d)) => (format!("ID={c}\n"), d),
            None => (
                format!("ID={id}\n"),
                like.iter().find_map(|(_, d)| *d).unwrap_or(Distro::Desconocida),
            ),
        };
        prop_assert_eq!(distro(&format!("{linea_id}{linea_like}")), esperada);
    }
}
