//! Propiedades de la comprobación de bibliotecas gráficas de Linux
//! (`libs_linux`): para cualquier entorno y cualquier conjunto de
//! bibliotecas presentes, el diagnóstico dice con exactitud qué falta, y el
//! mensaje nombra el paquete de cada distro. Todo con el entorno y la sonda
//! inyectados: sin pantalla ni dlopen.
//!
//! Queda fuera lo que exige una máquina sin bibliotecas de verdad: que winit
//! abra o no esas mismas sonames (aquí la lista es la que dice el módulo) y
//! el diálogo de zenity/kdialog.

#![cfg(target_os = "linux")]

use std::collections::{BTreeSet, HashMap};

use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::libs_linux::{
    Diagnostico, Distro, Sesion, diagnosticar, diagnosticar_error, distro, mensaje_faltan,
};

/// Semilla fija y sin persistencia: CI es determinista.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// Lo que winit 0.30 abre con dlopen en X11, en este orden.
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
/// Todas, sin repetir.
const TODAS: [&str; 7] = [
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXi.so.6",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
    "libwayland-client.so.0",
];

/// Paquete de cada soname en Debian/Ubuntu, Fedora, Arch y openSUSE.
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

/// Valor de una variable de sesión: sin poner, vacía o con texto.
fn variable(con_texto: &'static [&'static str]) -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        Just(None),
        Just(Some(String::new())),
        proptest::sample::select(con_texto).prop_map(|s| Some(s.to_owned()))
    ]
}

/// SLINT_BACKEND y si winit es el que se usa (con alias y mayúsculas).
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

/// Qué bibliotecas hay: una por cada soname de `TODAS`.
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

    /// Para todo entorno y toda combinación de bibliotecas: el diagnóstico
    /// es el que corresponde a la sesión que elegirá winit, `faltan` es
    /// justo lo que no hay (en orden) y solo se cae a X11 cuando solo falta
    /// libwayland-client y X11 está completo.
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

    /// El caso central del bug: sesión Wayland sin libwayland-client y con las
    /// de X11 completas (o con unas pocas menos): se pide forzar X11 solo si
    /// hay DISPLAY (el que sea) y no falta nada de X11; si no, se dice qué
    /// falta de Wayland. El caso general casi no llega aquí (1 de cada 512),
    /// por eso tiene su propia estrategia.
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

    /// El error de xlib de winit no dice cuál falta: se vuelve a sondear y
    /// se nombra lo que falta; si no falta nada, no se inventa nada.
    #[test]
    fn el_error_de_xlib_nombra_lo_que_falta(hay in presentes()) {
        let error = "Error initializing winit event loop: Failed to load one of xlib's shared libraries";
        let f = faltan_de(&X11, &hay);
        let esperado = (!f.is_empty()).then_some(Diagnostico::Faltan { sesion: Sesion::X11, faltan: f });
        prop_assert_eq!(diagnosticar_error(error, |s| hay.contains(s)), esperado);
    }

    /// Para cualquier lista no vacía de bibliotecas, en cualquier distro e
    /// idioma, el mensaje nombra cada biblioteca y su paquete (una vez y en
    /// orden) en la orden de instalación de esa distro (y de las otras tres
    /// si no se conoce), en el idioma pedido.
    #[test]
    fn el_mensaje_nombra_el_paquete_de_cada_distro(
        // Barajadas: el orden real de Wayland (libwayland-client antes que
        // libxkbcommon) no es el de `TODAS`, y el mensaje debe seguir el de
        // la lista que recibe.
        faltan in proptest::sample::subsequence(&TODAS[..], 1..=TODAS.len()).prop_shuffle(),
        d in proptest::sample::select(vec![Distro::Debian, Distro::Fedora, Distro::Arch, Distro::Suse, Distro::Desconocida]),
        en in any::<bool>(),
        wayland in any::<bool>(),
    ) {
        let sesion = if wayland { Sesion::Wayland } else { Sesion::X11 };
        let m = mensaje_faltan(sesion, &faltan, d, en, "shard");
        prop_assert!(m.contains(&faltan.join(", ")), "{m}");
        // El idioma: el inglés pide «Install» y nunca «Instálalas», y al revés.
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
            // Cada paquete una vez y en el orden en que faltan (libx11 sirve
            // a dos bibliotecas en Arch: no se repite).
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

    /// Un `/etc/os-release` cualquiera nunca da pánico, y un ID conocido
    /// (con comillas o mayúsculas) siempre da su distro.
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

    /// Los otros errores conocidos de winit se reconocen con cualquier texto
    /// alrededor y con cualquier sonda: sin sesión y sin libwayland.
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

    /// Un ID desconocido toma la distro del primer término conocido de
    /// `ID_LIKE` (con o sin comillas); y un ID conocido gana sobre `ID_LIKE`.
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
