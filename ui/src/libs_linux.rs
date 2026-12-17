//! Antes de abrir la ventana en Linux: ¿hay sesión gráfica y están las
//! bibliotecas que winit abre con dlopen? Si no, un mensaje claro con el
//! paquete a instalar (stderr y, si se puede, un diálogo) y código 3, en vez
//! del error genérico de winit o su panic.
//!
//! Las funciones puras reciben el entorno y la sonda (`Fn(&str) -> bool`)
//! como parámetros para probarlas sin pantalla.

/// Código de salida cuando falta la sesión gráfica o una biblioteca.
pub const SALIDA: i32 = 3;

/// Sonames que abre winit 0.30 en X11 (x11-dl y xkbcommon-dl).
pub const X11: [&str; 6] = [
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXi.so.6",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
];
/// Sonames que abre winit 0.30 en Wayland (wayland-sys y xkbcommon-dl).
pub const WAYLAND: [&str; 2] = ["libwayland-client.so.0", "libxkbcommon.so.0"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sesion {
    Wayland,
    X11,
    Ninguna,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distro {
    Debian,
    Fedora,
    Arch,
    Suse,
    Desconocida,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Diagnostico {
    /// Todo listo (o SLINT_BACKEND pide un backend que no es winit).
    Ok,
    /// Wayland sin libwayland-client pero con X11 completo: abrir con X11.
    ForzarX11,
    SinSesion,
    Faltan {
        sesion: Sesion,
        faltan: Vec<&'static str>,
    },
}

/// Sesión con la regla de winit: WAYLAND_DISPLAY o WAYLAND_SOCKET no vacías
/// → Wayland; si no, DISPLAY no vacía → X11.
pub fn sesion(var: impl Fn(&str) -> Option<String>) -> Sesion {
    let puesta = |k: &str| var(k).is_some_and(|v| !v.is_empty());
    if puesta("WAYLAND_DISPLAY") || puesta("WAYLAND_SOCKET") {
        Sesion::Wayland
    } else if puesta("DISPLAY") {
        Sesion::X11
    } else {
        Sesion::Ninguna
    }
}

/// ¿Va a usar winit? SLINT_BACKEND puede pedir otro (testing, qt, linuxkms):
/// entonces no se comprueba nada. Alias como en `parse_backend_env_var` de Slint.
fn usa_winit(slint_backend: Option<String>) -> bool {
    let Some(b) = slint_backend else { return true };
    let b = b.to_ascii_lowercase();
    let backend = b.split_once('-').map_or(b.as_str(), |(b, _)| b);
    matches!(
        backend,
        "" | "winit" | "gl" | "femtovg" | "skia" | "sw" | "software" | "vello"
    )
}

fn faltan(sonames: &[&'static str], sonda: &impl Fn(&str) -> bool) -> Vec<&'static str> {
    sonames.iter().copied().filter(|s| !sonda(s)).collect()
}

/// Qué hacer antes de `select()`.
pub fn diagnosticar(
    var: impl Fn(&str) -> Option<String>,
    sonda: impl Fn(&str) -> bool,
) -> Diagnostico {
    if !usa_winit(var("SLINT_BACKEND")) {
        return Diagnostico::Ok;
    }
    let (s, f) = match sesion(&var) {
        Sesion::Ninguna => return Diagnostico::SinSesion,
        Sesion::X11 => (Sesion::X11, faltan(&X11, &sonda)),
        Sesion::Wayland => {
            let f = faltan(&WAYLAND, &sonda);
            // winit no cae a X11 por su cuenta aunque haya DISPLAY.
            let display = var("DISPLAY").is_some_and(|v| !v.is_empty());
            if f == ["libwayland-client.so.0"] && display && faltan(&X11, &sonda).is_empty() {
                return Diagnostico::ForzarX11;
            }
            (Sesion::Wayland, f)
        }
    };
    if f.is_empty() {
        Diagnostico::Ok
    } else {
        Diagnostico::Faltan {
            sesion: s,
            faltan: f,
        }
    }
}

/// Red de seguridad: errores conocidos de winit al crear el bucle o la ventana.
pub fn diagnosticar_error(error: &str, sonda: impl Fn(&str) -> bool) -> Option<Diagnostico> {
    if error.contains("neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set") {
        Some(Diagnostico::SinSesion)
    } else if error.contains("wayland library could not be loaded") {
        Some(Diagnostico::Faltan {
            sesion: Sesion::Wayland,
            faltan: vec!["libwayland-client.so.0"],
        })
    } else if error.contains("Failed to load one of xlib's shared libraries") {
        // winit no dice cuál: se vuelve a sondear.
        let f = faltan(&X11, &sonda);
        (!f.is_empty()).then_some(Diagnostico::Faltan {
            sesion: Sesion::X11,
            faltan: f,
        })
    } else {
        None
    }
}

/// Distribución según `/etc/os-release` (ID y luego ID_LIKE).
pub fn distro(os_release: &str) -> Distro {
    let campo = |k: &str| {
        os_release
            .lines()
            .find_map(|l| l.strip_prefix(k)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches(['"', '\'']).to_ascii_lowercase())
            .unwrap_or_default()
    };
    let (id, like) = (campo("ID"), campo("ID_LIKE"));
    std::iter::once(id.as_str())
        .chain(like.split_whitespace())
        .find_map(|t| match t {
            "debian" | "ubuntu" => Some(Distro::Debian),
            "fedora" | "rhel" | "centos" => Some(Distro::Fedora),
            "arch" => Some(Distro::Arch),
            "suse" | "sles" => Some(Distro::Suse),
            t if t.starts_with("opensuse") => Some(Distro::Suse),
            _ => None,
        })
        .unwrap_or(Distro::Desconocida)
}

/// soname → paquete en Debian/Ubuntu, Fedora, Arch y openSUSE.
const PAQUETES: [(&str, [&str; 4]); 7] = [
    ("libX11.so.6", ["libx11-6", "libX11", "libx11", "libX11-6"]),
    (
        "libX11-xcb.so.1",
        ["libx11-xcb1", "libX11-xcb", "libx11", "libX11-xcb1"],
    ),
    (
        "libXcursor.so.1",
        ["libxcursor1", "libXcursor", "libxcursor", "libXcursor1"],
    ),
    ("libXi.so.6", ["libxi6", "libXi", "libxi", "libXi6"]),
    (
        "libxkbcommon.so.0",
        [
            "libxkbcommon0",
            "libxkbcommon",
            "libxkbcommon",
            "libxkbcommon0",
        ],
    ),
    (
        "libxkbcommon-x11.so.0",
        [
            "libxkbcommon-x11-0",
            "libxkbcommon-x11",
            "libxkbcommon-x11",
            "libxkbcommon-x11-0",
        ],
    ),
    (
        "libwayland-client.so.0",
        [
            "libwayland-client0",
            "libwayland-client",
            "wayland",
            "libwayland-client0",
        ],
    ),
];

/// Orden de instalación (`sudo apt install a b`) en una distro conocida.
fn orden(faltan: &[&str], d: Distro) -> String {
    let (col, cmd) = match d {
        Distro::Fedora => (1, "sudo dnf install"),
        Distro::Arch => (2, "sudo pacman -S"),
        Distro::Suse => (3, "sudo zypper install"),
        Distro::Debian | Distro::Desconocida => (0, "sudo apt install"),
    };
    let mut paquetes: Vec<&str> = Vec::new();
    for s in faltan {
        if let Some((_, p)) = PAQUETES.iter().find(|(so, _)| so == s)
            && !paquetes.contains(&p[col])
        {
            paquetes.push(p[col]);
        }
    }
    format!("{cmd} {}", paquetes.join(" "))
}

/// Texto para cuando faltan bibliotecas. `en`: inglés; `cli`: cómo abrir el
/// modo consola (`Shard.AppImage --cli` o `shard`).
pub fn mensaje_faltan(
    sesion: Sesion,
    faltan: &[&str],
    distro: Distro,
    en: bool,
    cli: &str,
) -> String {
    let s = if sesion == Sesion::Wayland {
        "Wayland"
    } else {
        "X11"
    };
    let lista = faltan.join(", ");
    let como = match distro {
        Distro::Desconocida => {
            let todas = [
                ("Debian/Ubuntu", Distro::Debian),
                ("Fedora", Distro::Fedora),
                ("Arch", Distro::Arch),
            ]
            .map(|(n, d)| format!("  {n}: {}", orden(faltan, d)))
            .join("\n");
            let intro = if en {
                "Install them with your distribution's package manager:"
            } else {
                "Instálalas con el gestor de paquetes de tu distribución:"
            };
            format!("{intro}\n{todas}")
        }
        d => format!(
            "{}\n  {}",
            if en {
                "Install them with:"
            } else {
                "Instálalas con:"
            },
            orden(faltan, d)
        ),
    };
    if en {
        format!(
            "Shard can't open its window: missing system libraries for {s}: {lista}.\n\n{como}\n\nConsole mode works without them: {cli}"
        )
    } else {
        format!(
            "Shard no puede abrir la ventana: faltan bibliotecas del sistema para {s}: {lista}.\n\n{como}\n\nEl modo consola funciona sin ellas: {cli}"
        )
    }
}

/// Texto para cuando no hay sesión gráfica.
pub fn mensaje_sin_sesion(en: bool, cli: &str) -> String {
    if en {
        format!(
            "No graphical session (DISPLAY and WAYLAND_DISPLAY are empty): open Shard from your desktop or use console mode: {cli}"
        )
    } else {
        format!(
            "No hay sesión gráfica (DISPLAY y WAYLAND_DISPLAY vacías): abre Shard desde el escritorio o usa el modo consola: {cli}"
        )
    }
}

/// Cómo abrir el CLI, con ruta completa para que funcione desde cualquier
/// carpeta: `--cli` desde el AppImage (variable APPIMAGE del runtime, ya
/// absoluta) o el binario `shard` de al lado (tar.gz), si existe.
pub fn cli(appimage: Option<&str>, junto: Option<&std::path::Path>) -> String {
    let citar = |s: String| {
        if s.contains(' ') {
            format!("\"{s}\"")
        } else {
            s
        }
    };
    match appimage.filter(|a| !a.is_empty()) {
        Some(a) => format!("{} --cli", citar(a.to_owned())),
        None => match junto {
            Some(p) => citar(p.display().to_string()),
            None => "shard".into(),
        },
    }
}

/// `shard` junto al ejecutable actual, si está.
fn shard_junto() -> Option<std::path::PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name("shard");
    p.is_file().then_some(p)
}

/// ¿Se puede abrir `soname` con dlopen, como lo hará winit?
pub fn sonda(soname: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(soname) else {
        return false;
    };
    // SAFETY: `c` es una cadena C válida; el handle se cierra enseguida y no
    // se usa ningún símbolo.
    unsafe {
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if h.is_null() {
            return false;
        }
        libc::dlclose(h);
    }
    true
}

/// Comprueba el entorno real del proceso.
pub fn comprobar() -> Diagnostico {
    diagnosticar(|k| std::env::var(k).ok(), sonda)
}

/// Bucle de eventos de winit en X11 (para `ForzarX11`).
pub fn bucle_x11() -> slint::winit_030::EventLoopBuilder {
    use slint::winit_030::winit::platform::x11::EventLoopBuilderExtX11;
    let mut b = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
    b.with_x11();
    b
}

/// Explica `SinSesion` o `Faltan` por stderr (y con un diálogo si hay sesión)
/// y sale con [`SALIDA`].
pub fn avisar_y_salir(d: &Diagnostico) -> ! {
    let en = crate::i18n::resolve(None, crate::i18n::system_locale().as_deref()) == "en";
    let cli = cli(
        std::env::var("APPIMAGE").ok().as_deref(),
        shard_junto().as_deref(),
    );
    match d {
        Diagnostico::Faltan { sesion, faltan } => {
            let os = std::fs::read_to_string("/etc/os-release")
                .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
                .unwrap_or_default();
            let msg = mensaje_faltan(*sesion, faltan, distro(&os), en, &cli);
            eprintln!("{msg}");
            dialogo(&msg);
        }
        Diagnostico::SinSesion => eprintln!("{}", mensaje_sin_sesion(en, &cli)),
        Diagnostico::Ok | Diagnostico::ForzarX11 => unreachable!("avisar_y_salir sin problema"),
    }
    std::process::exit(SALIDA)
}

/// Diálogo con el primer programa que funcione. Si sale enseguida con error
/// (también le pueden faltar bibliotecas) se prueba el siguiente; si sigue
/// abierto a los 2 s, está en pantalla y se deja.
fn dialogo(msg: &str) {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let text = format!("--text={msg}");
    let programas: [(&str, Vec<&str>); 4] = [
        (
            "zenity",
            vec![
                "--error",
                "--no-wrap",
                "--no-markup",
                "--title=Shard",
                &text,
            ],
        ),
        ("kdialog", vec!["--title", "Shard", "--error", msg]),
        (
            "notify-send",
            vec!["-u", "critical", "-a", "Shard", "Shard", msg],
        ),
        ("xmessage", vec!["-center", msg]),
    ];
    for (programa, args) in programas {
        let hijo = Command::new(programa)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut hijo) = hijo else { continue };
        let tope = Instant::now() + Duration::from_secs(2);
        loop {
            match hijo.try_wait() {
                Ok(Some(st)) if st.success() => return,
                Ok(Some(_)) | Err(_) => break,
                Ok(None) if Instant::now() >= tope => return,
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pares: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pares
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn sin(faltan: &'static [&'static str]) -> impl Fn(&str) -> bool {
        move |s| !faltan.contains(&s)
    }

    #[test]
    fn sesion_como_winit() {
        assert_eq!(
            sesion(env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")])),
            Sesion::Wayland
        );
        assert_eq!(sesion(env(&[("WAYLAND_SOCKET", "5")])), Sesion::Wayland);
        // Vacías cuentan como no puestas.
        assert_eq!(
            sesion(env(&[("WAYLAND_DISPLAY", ""), ("DISPLAY", ":0")])),
            Sesion::X11
        );
        assert_eq!(
            sesion(env(&[("WAYLAND_DISPLAY", ""), ("WAYLAND_SOCKET", "3")])),
            Sesion::Wayland
        );
        assert_eq!(sesion(env(&[("DISPLAY", "")])), Sesion::Ninguna);
        assert_eq!(sesion(env(&[])), Sesion::Ninguna);
    }

    #[test]
    fn todo_presente() {
        assert_eq!(
            diagnosticar(env(&[("DISPLAY", ":0")]), |_| true),
            Diagnostico::Ok
        );
        assert_eq!(
            diagnosticar(env(&[("WAYLAND_DISPLAY", "w")]), |_| true),
            Diagnostico::Ok
        );
    }

    #[test]
    fn sin_sesion() {
        assert_eq!(diagnosticar(env(&[]), |_| true), Diagnostico::SinSesion);
    }

    #[test]
    fn faltan_en_x11_en_orden() {
        let d = diagnosticar(
            env(&[("DISPLAY", ":0")]),
            sin(&["libXi.so.6", "libXcursor.so.1"]),
        );
        assert_eq!(
            d,
            Diagnostico::Faltan {
                sesion: Sesion::X11,
                faltan: vec!["libXcursor.so.1", "libXi.so.6"]
            }
        );
        let d = diagnosticar(env(&[("DISPLAY", ":0")]), sin(&["libxkbcommon-x11.so.0"]));
        assert_eq!(
            d,
            Diagnostico::Faltan {
                sesion: Sesion::X11,
                faltan: vec!["libxkbcommon-x11.so.0"]
            }
        );
    }

    #[test]
    fn wayland_sin_libwayland_usa_x11_si_esta_completo() {
        let vars = env(&[("WAYLAND_DISPLAY", "w"), ("DISPLAY", ":0")]);
        assert_eq!(
            diagnosticar(&vars, sin(&["libwayland-client.so.0"])),
            Diagnostico::ForzarX11
        );
        // X11 incompleto: se nombra lo que falta para Wayland.
        assert_eq!(
            diagnosticar(&vars, sin(&["libwayland-client.so.0", "libXi.so.6"])),
            Diagnostico::Faltan {
                sesion: Sesion::Wayland,
                faltan: vec!["libwayland-client.so.0"]
            }
        );
        // Sin DISPLAY no hay a dónde ir.
        assert_eq!(
            diagnosticar(
                env(&[("WAYLAND_DISPLAY", "w")]),
                sin(&["libwayland-client.so.0"])
            ),
            Diagnostico::Faltan {
                sesion: Sesion::Wayland,
                faltan: vec!["libwayland-client.so.0"]
            }
        );
        // libxkbcommon la necesitan las dos: no se cambia de sesión.
        assert_eq!(
            diagnosticar(&vars, sin(&["libxkbcommon.so.0"])),
            Diagnostico::Faltan {
                sesion: Sesion::Wayland,
                faltan: vec!["libxkbcommon.so.0"]
            }
        );
    }

    #[test]
    fn slint_backend_ajeno_no_se_comprueba() {
        let nada = |_: &str| false;
        for b in ["testing", "qt", "linuxkms-software"] {
            assert_eq!(
                diagnosticar(env(&[("SLINT_BACKEND", b)]), nada),
                Diagnostico::Ok,
                "{b}"
            );
        }
        // winit (o sus alias) sí.
        for b in [
            "winit-software",
            "winit",
            "software",
            "femtovg",
            "",
            "Winit-Software",
        ] {
            assert_eq!(
                diagnosticar(env(&[("SLINT_BACKEND", b)]), nada),
                Diagnostico::SinSesion,
                "{b}"
            );
        }
    }

    #[test]
    fn errores_de_winit() {
        let xlib = "Error initializing winit event loop: os error at …/mod.rs:788: Failed to load one of xlib's shared libraries";
        assert_eq!(
            diagnosticar_error(xlib, sin(&["libX11-xcb.so.1"])),
            Some(Diagnostico::Faltan {
                sesion: Sesion::X11,
                faltan: vec!["libX11-xcb.so.1"]
            })
        );
        let nada = "Error initializing winit event loop: os error at …/mod.rs:765: neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set.";
        assert_eq!(
            diagnosticar_error(nada, |_| true),
            Some(Diagnostico::SinSesion)
        );
        let wl =
            "os error at …/wayland/event_loop/mod.rs:89: The wayland library could not be loaded";
        assert_eq!(
            diagnosticar_error(wl, |_| true),
            Some(Diagnostico::Faltan {
                sesion: Sesion::Wayland,
                faltan: vec!["libwayland-client.so.0"]
            })
        );
        assert_eq!(diagnosticar_error("otra cosa", |_| false), None);
        // xlib falla pero la sonda no encuentra qué: no se inventa una lista.
        assert_eq!(diagnosticar_error(xlib, |_| true), None);
    }

    #[test]
    fn distro_por_os_release() {
        assert_eq!(
            distro("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"),
            Distro::Debian
        );
        assert_eq!(distro("ID=debian\n"), Distro::Debian);
        assert_eq!(
            distro("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            Distro::Debian
        );
        assert_eq!(distro("ID=fedora\n"), Distro::Fedora);
        assert_eq!(
            distro("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"),
            Distro::Fedora
        );
        assert_eq!(distro("ID=arch\n"), Distro::Arch);
        assert_eq!(distro("ID=endeavouros\nID_LIKE=arch\n"), Distro::Arch);
        assert_eq!(
            distro("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"),
            Distro::Suse
        );
        assert_eq!(distro("ID=nixos\n"), Distro::Desconocida);
        assert_eq!(distro(""), Distro::Desconocida);
    }

    #[test]
    fn mensaje_con_el_paquete_de_cada_distro() {
        let faltan = ["libXcursor.so.1", "libXi.so.6"];
        let m = mensaje_faltan(
            Sesion::X11,
            &faltan,
            Distro::Debian,
            false,
            "Shard.AppImage --cli",
        );
        assert!(m.contains("libXcursor.so.1, libXi.so.6"), "{m}");
        assert!(m.contains("sudo apt install libxcursor1 libxi6"), "{m}");
        assert!(m.contains("X11"), "{m}");
        assert!(m.contains("Shard.AppImage --cli"), "{m}");
        assert!(!m.contains("dnf"), "{m}");
        let m = mensaje_faltan(Sesion::X11, &faltan, Distro::Fedora, false, "shard");
        assert!(m.contains("sudo dnf install libXcursor libXi"), "{m}");
        let m = mensaje_faltan(Sesion::X11, &faltan, Distro::Suse, false, "shard");
        assert!(m.contains("sudo zypper install libXcursor1 libXi6"), "{m}");
        // Arch: libX11 y libX11-xcb vienen en el mismo paquete (sin repetir).
        let m = mensaje_faltan(
            Sesion::X11,
            &["libX11.so.6", "libX11-xcb.so.1"],
            Distro::Arch,
            false,
            "shard",
        );
        assert!(
            m.contains("sudo pacman -S libx11\n") || m.ends_with("sudo pacman -S libx11"),
            "{m}"
        );
        let m = mensaje_faltan(
            Sesion::Wayland,
            &["libwayland-client.so.0"],
            Distro::Arch,
            false,
            "shard",
        );
        assert!(m.contains("sudo pacman -S wayland"), "{m}");
        assert!(m.contains("Wayland"), "{m}");
    }

    #[test]
    fn distro_desconocida_da_las_tres() {
        let m = mensaje_faltan(
            Sesion::X11,
            &["libxkbcommon-x11.so.0"],
            Distro::Desconocida,
            false,
            "shard",
        );
        assert!(m.contains("sudo apt install libxkbcommon-x11-0"), "{m}");
        assert!(m.contains("sudo dnf install libxkbcommon-x11"), "{m}");
        assert!(m.contains("sudo pacman -S libxkbcommon-x11"), "{m}");
    }

    #[test]
    fn mensaje_en_ingles() {
        let m = mensaje_faltan(Sesion::X11, &["libXi.so.6"], Distro::Debian, true, "shard");
        assert!(m.contains("missing"), "{m}");
        assert!(m.contains("sudo apt install libxi6"), "{m}");
        let m = mensaje_sin_sesion(true, "shard");
        assert!(m.contains("No graphical session"), "{m}");
    }

    #[test]
    fn mensaje_sin_sesion_con_el_cli() {
        let m = mensaje_sin_sesion(false, "Shard.AppImage --cli");
        assert!(m.starts_with("No hay sesión gráfica"), "{m}");
        assert!(m.contains("abre Shard desde el escritorio"), "{m}");
        assert!(m.contains("Shard.AppImage --cli"), "{m}");
    }

    #[test]
    fn cli_segun_appimage() {
        let ai = "/home/a/Descargas/Shard-0.1.2-linux-x86_64.AppImage";
        assert_eq!(cli(Some(ai), None), format!("{ai} --cli"));
        assert_eq!(
            cli(Some("/home/a/Mis cosas/Shard.AppImage"), None),
            "\"/home/a/Mis cosas/Shard.AppImage\" --cli"
        );
        let junto = std::path::Path::new("/opt/shard/shard");
        assert_eq!(cli(Some(""), Some(junto)), "/opt/shard/shard");
        assert_eq!(cli(None, None), "shard");
    }

    #[test]
    fn sonda_dlopen_real() {
        assert!(sonda("libc.so.6"));
        assert!(!sonda("libshard-no-existe.so.9"));
    }
}

/// Propiedades del diagnóstico: entorno y sonda arbitrarios (cualquier
/// subconjunto de `X11` ∪ `WAYLAND` presente), sin tocar el sistema.
#[cfg(test)]
mod propiedades {
    use super::*;
    use proptest::prelude::*;
    use proptest::sample::{select, subsequence};
    use proptest::test_runner::{Config, RngSeed};
    use std::collections::{HashMap, HashSet};

    const LIBWAYLAND: &str = "libwayland-client.so.0";

    fn config(cases: u32) -> Config {
        Config {
            cases,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    /// X11 ∪ WAYLAND sin repetir, en el orden de las constantes.
    fn todas() -> Vec<&'static str> {
        let mut v = X11.to_vec();
        for s in WAYLAND {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    /// Valor de WAYLAND_DISPLAY, WAYLAND_SOCKET o DISPLAY: ausente, vacío,
    /// típico o texto arbitrario.
    fn valor() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            2 => Just(None),
            2 => Just(Some(String::new())),
            3 => select(vec![":0", ":1", "wayland-0", "5"]).prop_map(|s| Some(s.to_owned())),
            1 => any::<String>().prop_map(Some),
        ]
    }

    /// SLINT_BACKEND y si winit lo atiende: ausente, winit y sus alias (con
    /// mayúsculas y sufijo), backends ajenos o texto que no puede ser winit.
    fn backend() -> impl Strategy<Value = (Option<String>, bool)> {
        let winit = (
            select(vec![
                "", "winit", "gl", "femtovg", "skia", "sw", "software", "vello",
            ]),
            any::<bool>(),
            prop::option::of(any::<String>()),
        )
            .prop_map(|(base, mayus, sufijo)| {
                let b = match sufijo {
                    Some(x) => format!("{base}-{x}"),
                    None => base.to_owned(),
                };
                (Some(if mayus { b.to_ascii_uppercase() } else { b }), true)
            });
        let ajeno = (
            select(vec!["testing", "qt", "linuxkms"]),
            any::<bool>(),
            prop::option::of("[a-z]{0,6}"),
        )
            .prop_map(|(base, mayus, sufijo)| {
                let b = match sufijo {
                    Some(x) => format!("{base}-{x}"),
                    None => base.to_owned(),
                };
                (Some(if mayus { b.to_ascii_uppercase() } else { b }), false)
            });
        // Empieza por «x»: ningún alias de winit lo hace.
        let texto = any::<String>().prop_map(|t| (Some(format!("x{t}")), false));
        prop_oneof![2 => Just((None, true)), 4 => winit, 2 => ajeno, 1 => texto]
    }

    #[derive(Clone, Debug)]
    struct Entorno {
        wayland_display: Option<String>,
        wayland_socket: Option<String>,
        display: Option<String>,
        backend: Option<String>,
        winit: bool,
    }

    impl Entorno {
        fn var(&self) -> impl Fn(&str) -> Option<String> + use<> {
            let mut m = HashMap::new();
            for (k, v) in [
                ("WAYLAND_DISPLAY", &self.wayland_display),
                ("WAYLAND_SOCKET", &self.wayland_socket),
                ("DISPLAY", &self.display),
                ("SLINT_BACKEND", &self.backend),
            ] {
                if let Some(v) = v {
                    m.insert(k.to_owned(), v.clone());
                }
            }
            move |k| m.get(k).cloned()
        }

        /// Regla de winit: Wayland si hay display o socket no vacíos; si no, X11
        /// si DISPLAY no está vacía.
        fn sesion(&self) -> Sesion {
            let puesta = |v: &Option<String>| v.as_deref().is_some_and(|v| !v.is_empty());
            if puesta(&self.wayland_display) || puesta(&self.wayland_socket) {
                Sesion::Wayland
            } else if puesta(&self.display) {
                Sesion::X11
            } else {
                Sesion::Ninguna
            }
        }

        fn display_puesta(&self) -> bool {
            self.display.as_deref().is_some_and(|v| !v.is_empty())
        }
    }

    fn entorno() -> impl Strategy<Value = Entorno> {
        (valor(), valor(), valor(), backend()).prop_map(
            |(wayland_display, wayland_socket, display, (backend, winit))| Entorno {
                wayland_display,
                wayland_socket,
                display,
                backend,
                winit,
            },
        )
    }

    /// Sonames que NO están en la sonda. Mezcla subconjuntos cualquiera con
    /// pocas ausencias y con solo libwayland-client ausente, para llegar a
    /// `ForzarX11`.
    fn ausentes() -> impl Strategy<Value = HashSet<&'static str>> {
        let t = todas();
        prop_oneof![
            3 => subsequence(t.clone(), 0..=t.len()),
            3 => subsequence(t, 0..=2),
            2 => Just(vec![LIBWAYLAND]),
        ]
        .prop_map(|v| v.into_iter().collect())
    }

    fn faltan_de(sonames: &[&'static str], ausentes: &HashSet<&'static str>) -> Vec<&'static str> {
        sonames
            .iter()
            .copied()
            .filter(|s| ausentes.contains(s))
            .collect()
    }

    fn constante(s: Sesion) -> &'static [&'static str] {
        match s {
            Sesion::X11 => &X11,
            Sesion::Wayland => &WAYLAND,
            Sesion::Ninguna => &[],
        }
    }

    proptest! {
        #![proptest_config(config(1024))]

        // (1) Ok si y solo si no es winit o la sesión elegida está completa.
        #[test]
        fn ok_si_y_solo_si_no_es_winit_o_sesion_completa(e in entorno(), aus in ausentes()) {
            let d = diagnosticar(e.var(), |s| !aus.contains(s));
            let completa = e.sesion() != Sesion::Ninguna && faltan_de(constante(e.sesion()), &aus).is_empty();
            prop_assert_eq!(d == Diagnostico::Ok, !e.winit || completa, "{:?}", d);
            if !e.winit {
                prop_assert_eq!(&d, &Diagnostico::Ok);
            } else if e.sesion() == Sesion::Ninguna {
                prop_assert_eq!(&d, &Diagnostico::SinSesion);
            }
        }

        // (2) Faltan: lista no vacía, de la sesión elegida y exactamente lo
        // que falta, en el orden de la constante.
        #[test]
        fn faltan_es_el_complemento_en_orden(e in entorno(), aus in ausentes()) {
            if let Diagnostico::Faltan { sesion, faltan } = diagnosticar(e.var(), |s| !aus.contains(s)) {
                prop_assert!(e.winit);
                prop_assert_eq!(sesion, e.sesion());
                prop_assert!(!faltan.is_empty());
                prop_assert!(faltan.iter().all(|f| constante(sesion).contains(f)), "{:?}", faltan);
                prop_assert_eq!(faltan, faltan_de(constante(sesion), &aus));
            }
        }

        // (3) ForzarX11 solo en Wayland con únicamente libwayland-client
        // ausente, DISPLAY puesta y X11 completo (y entonces siempre).
        #[test]
        fn forzar_x11_solo_si_hay_a_donde_ir(e in entorno(), aus in ausentes()) {
            let d = diagnosticar(e.var(), |s| !aus.contains(s));
            let cae_a_x11 = e.winit
                && e.sesion() == Sesion::Wayland
                && faltan_de(&WAYLAND, &aus) == [LIBWAYLAND]
                && e.display_puesta()
                && faltan_de(&X11, &aus).is_empty();
            prop_assert_eq!(d == Diagnostico::ForzarX11, cae_a_x11, "{:?}", d);
        }

        // (4) Los mensajes nombran las bibliotecas y el paquete de la distro,
        // en español y en inglés.
        #[test]
        fn mensaje_nombra_bibliotecas_y_paquetes(
            faltan in subsequence(todas(), 1..=todas().len()),
            sesion in select(vec![Sesion::X11, Sesion::Wayland]),
            distro in select(vec![Distro::Debian, Distro::Fedora, Distro::Arch, Distro::Suse, Distro::Desconocida]),
            en in any::<bool>(),
            cli in "[A-Za-z/.]{1,12}( --cli)?",
        ) {
            let m = mensaje_faltan(sesion, &faltan, distro, en, &cli);
            let s = if sesion == Sesion::Wayland { "Wayland" } else { "X11" };
            let lista = faltan.join(", ");
            let intro = if en { format!("missing system libraries for {s}: {lista}.") } else { format!("faltan bibliotecas del sistema para {s}: {lista}.") };
            prop_assert!(m.contains(&intro), "{m}");
            prop_assert!(m.ends_with(&cli), "{m}");
            // Un idioma no se cuela en el otro.
            prop_assert_eq!(m.contains("missing system libraries"), en, "{}", m);
            prop_assert_eq!(m.contains("faltan bibliotecas"), !en, "{}", m);
            // Una orden de instalación por distro, con los paquetes de la
            // columna que le toca, sin repetir y en el orden de `faltan`.
            let ordenes: Vec<(usize, &str)> = match distro {
                Distro::Debian => vec![(0, "sudo apt install")],
                Distro::Fedora => vec![(1, "sudo dnf install")],
                Distro::Arch => vec![(2, "sudo pacman -S")],
                Distro::Suse => vec![(3, "sudo zypper install")],
                Distro::Desconocida => vec![(0, "sudo apt install"), (1, "sudo dnf install"), (2, "sudo pacman -S")],
            };
            for (col, cmd) in ordenes {
                let mut paquetes: Vec<&str> = Vec::new();
                for f in &faltan {
                    let (_, p) = PAQUETES.iter().find(|(so, _)| so == f).expect("soname sin paquete");
                    if !paquetes.contains(&p[col]) {
                        paquetes.push(p[col]);
                    }
                }
                let linea = format!("{cmd} {}", paquetes.join(" "));
                // Con distro desconocida cada línea lleva el nombre de la distro delante.
                let con_nombre = format!(": {linea}");
                prop_assert!(m.lines().any(|l| l.trim() == linea || l.trim().ends_with(&con_nombre)), "falta «{linea}» en:\n{m}");
            }
            // Nunca una orden sin paquetes ni de otra distro.
            let otras: &[(&str, bool)] = &[
                ("sudo apt install", matches!(distro, Distro::Debian | Distro::Desconocida)),
                ("sudo dnf install", matches!(distro, Distro::Fedora | Distro::Desconocida)),
                ("sudo pacman -S", matches!(distro, Distro::Arch | Distro::Desconocida)),
                ("sudo zypper install", distro == Distro::Suse),
            ];
            for (cmd, debe) in otras {
                prop_assert_eq!(m.contains(cmd), *debe, "{} en:\n{}", cmd, m);
            }
            prop_assert!(m.lines().all(|l| !l.trim_end().ends_with(" install") && !l.trim_end().ends_with(" -S")), "{m}");
        }

        // (5) Texto arbitrario: ni pánico ni diagnósticos vacíos.
        #[test]
        fn distro_no_entra_en_panico(os_release in any::<String>()) {
            let _ = distro(&os_release);
        }

        #[test]
        fn distro_no_entra_en_panico_con_lineas(lineas in prop::collection::vec("[A-Za-z_]{0,8}=?[\"' A-Za-z0-9ñ-]{0,12}", 0..8)) {
            let _ = distro(&lineas.join("\n"));
        }

        #[test]
        fn error_arbitrario_nunca_da_faltan_vacio(error in any::<String>(), aus in ausentes()) {
            if let Some(Diagnostico::Faltan { sesion, faltan }) = diagnosticar_error(&error, |s| !aus.contains(s)) {
                prop_assert!(!faltan.is_empty());
                prop_assert!(faltan.iter().all(|f| constante(sesion).contains(f)), "{:?}", faltan);
            }
        }

        // Los errores conocidos de winit se reconocen con texto alrededor.
        #[test]
        fn errores_conocidos_con_ruido(antes in "[^n]{0,20}", despues in "[^n]{0,20}", aus in ausentes()) {
            let sonda = |s: &str| !aus.contains(s);
            let con = |frase: &str| format!("{antes}{frase}{despues}");
            prop_assert_eq!(
                diagnosticar_error(&con("neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set"), sonda),
                Some(Diagnostico::SinSesion)
            );
            prop_assert_eq!(
                diagnosticar_error(&con("wayland library could not be loaded"), sonda),
                Some(Diagnostico::Faltan { sesion: Sesion::Wayland, faltan: vec![LIBWAYLAND] })
            );
            let falta_x11 = faltan_de(&X11, &aus);
            prop_assert_eq!(
                diagnosticar_error(&con("Failed to load one of xlib's shared libraries"), sonda),
                (!falta_x11.is_empty()).then_some(Diagnostico::Faltan { sesion: Sesion::X11, faltan: falta_x11 })
            );
        }
    }

    // (4) Toda biblioteca tiene su paquete en las cuatro distros y no sobran.
    #[test]
    fn paquetes_cubren_exactamente_las_constantes() {
        for lista in [&X11[..], &WAYLAND[..]] {
            let unicas: HashSet<_> = lista.iter().collect();
            assert_eq!(unicas.len(), lista.len(), "sonames repetidos en {lista:?}");
        }
        let todas = todas();
        for s in &todas {
            let filas: Vec<_> = PAQUETES.iter().filter(|(so, _)| so == s).collect();
            assert_eq!(filas.len(), 1, "{s}: {} filas en PAQUETES", filas.len());
            assert!(
                filas[0].1.iter().all(|p| !p.is_empty()),
                "{s}: paquete vacío"
            );
        }
        // Una fila sin biblioteca delata que se quitó un soname de la constante.
        for (so, _) in PAQUETES {
            assert!(
                todas.contains(&so),
                "{so} está en PAQUETES pero no en X11 ni WAYLAND"
            );
        }
        assert_eq!(PAQUETES.len(), todas.len());
    }
}
