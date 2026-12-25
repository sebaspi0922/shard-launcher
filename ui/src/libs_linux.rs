//! Before opening the window on Linux: is there a graphical session, and are the libraries
//! that winit opens with dlopen present? If not, a clear message with the package to
//! install (stderr and, if possible, a dialog) and exit code 3, instead of the generic
//! winit error or its panic.
//!
//! The pure functions take the environment and the probe (`Fn(&str) -> bool`) as
//! parameters so they can be tested without a display.

use lcore::update::Package;

/// Exit code when the graphical session or a library is missing.
pub const SALIDA: i32 = 3;

/// Sonames that winit 0.30 opens on X11 (x11-dl and xkbcommon-dl).
pub const X11: [&str; 6] = [
    "libX11.so.6",
    "libX11-xcb.so.1",
    "libXcursor.so.1",
    "libXi.so.6",
    "libxkbcommon.so.0",
    "libxkbcommon-x11.so.0",
];
/// Sonames that winit 0.30 opens on Wayland (wayland-sys and xkbcommon-dl).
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
    /// Everything is ready (or SLINT_BACKEND asks for a backend that is not winit).
    Ok,
    /// Wayland without libwayland-client but with full X11: open with X11.
    ForzarX11,
    SinSesion,
    Faltan {
        sesion: Sesion,
        faltan: Vec<&'static str>,
    },
}

/// Session according to the winit rule: WAYLAND_DISPLAY or WAYLAND_SOCKET non-empty
/// → Wayland; otherwise, DISPLAY non-empty → X11.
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

/// Will it use winit? SLINT_BACKEND can ask for another one (testing, qt, linuxkms):
/// then nothing is checked. Aliases as in Slint's `parse_backend_env_var`.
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

/// What to do before `select()`.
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

/// Safety net: known winit errors when creating the event loop or the window.
pub fn diagnosticar_error(error: &str, sonda: impl Fn(&str) -> bool) -> Option<Diagnostico> {
    if error.contains("neither WAYLAND_DISPLAY nor WAYLAND_SOCKET nor DISPLAY is set") {
        Some(Diagnostico::SinSesion)
    } else if error.contains("wayland library could not be loaded") {
        Some(Diagnostico::Faltan {
            sesion: Sesion::Wayland,
            faltan: vec!["libwayland-client.so.0"],
        })
    } else if error.contains("Failed to load one of xlib's shared libraries") {
        // winit does not say which one: probe again.
        let f = faltan(&X11, &sonda);
        (!f.is_empty()).then_some(Diagnostico::Faltan {
            sesion: Sesion::X11,
            faltan: f,
        })
    } else {
        None
    }
}

/// Distribution according to `/etc/os-release` (ID, then ID_LIKE).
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

/// Install command (`sudo apt install a b`) for a known distro.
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

/// Text for when libraries are missing. `en`: English; `cli`: how to open the
/// console mode (`Shard.AppImage --cli` or `shard`).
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

/// Text for when there is no graphical session.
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

/// How to open the CLI, with a full path so it works from any folder: `--cli` from the
/// AppImage (APPIMAGE variable of the runtime, already absolute) or the `shard` binary
/// next to it (tar.gz), if it exists.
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

/// The AppImage that is Shard. `$APPIMAGE` alone is not enough: the `.deb` opened from a
/// terminal that is another program's AppImage inherits it.
fn own_appimage(package: Package) -> Option<String> {
    match package {
        Package::AppImage { path } => path.into_os_string().into_string().ok(),
        _ => None,
    }
}

/// `shard` next to the current executable, if it is there.
fn shard_junto() -> Option<std::path::PathBuf> {
    let p = std::env::current_exe().ok()?.with_file_name("shard");
    p.is_file().then_some(p)
}

/// Can `soname` be opened with dlopen, as winit will do?
pub fn sonda(soname: &str) -> bool {
    let Ok(c) = std::ffi::CString::new(soname) else {
        return false;
    };
    // SAFETY: `c` is a valid C string; the handle is closed right away and no symbol is
    // used.
    unsafe {
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if h.is_null() {
            return false;
        }
        libc::dlclose(h);
    }
    true
}

/// Checks the real environment of the process.
pub fn comprobar() -> Diagnostico {
    diagnosticar(|k| std::env::var(k).ok(), sonda)
}

/// winit event loop on X11 (for `ForzarX11`).
pub fn bucle_x11() -> slint::winit_030::EventLoopBuilder {
    use slint::winit_030::winit::platform::x11::EventLoopBuilderExtX11;
    let mut b = slint::winit_030::winit::event_loop::EventLoop::with_user_event();
    b.with_x11();
    b
}

/// Explains `SinSesion` or `Faltan` on stderr (and with a dialog if there is a session)
/// and exits with [`SALIDA`].
pub fn avisar_y_salir(d: &Diagnostico) -> ! {
    let en = crate::i18n::resolve(None, crate::i18n::system_locale().as_deref()) == "en";
    let cli = cli(
        own_appimage(Package::detect()).as_deref(),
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

/// Dialog with the first program that works. If it exits right away with an error (it
/// may also be missing libraries), the next one is tried; if it is still open after 2 s,
/// it is on screen and is left alone.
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
    fn only_the_appimage_gives_its_cli() {
        let path = "/home/ana/Shard.AppImage";
        let appimage = Package::AppImage { path: path.into() };
        assert_eq!(own_appimage(appimage).as_deref(), Some(path));
        for package in [Package::Deb, Package::Rpm, Package::Arch, Package::Archive] {
            assert_eq!(own_appimage(package), None);
        }
    }

    #[test]
    fn sesion_como_winit() {
        assert_eq!(
            sesion(env(&[("WAYLAND_DISPLAY", "wayland-0"), ("DISPLAY", ":0")])),
            Sesion::Wayland
        );
        assert_eq!(sesion(env(&[("WAYLAND_SOCKET", "5")])), Sesion::Wayland);
        // Empty values count as unset.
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
        // Incomplete X11: name what is missing for Wayland.
        assert_eq!(
            diagnosticar(&vars, sin(&["libwayland-client.so.0", "libXi.so.6"])),
            Diagnostico::Faltan {
                sesion: Sesion::Wayland,
                faltan: vec!["libwayland-client.so.0"]
            }
        );
        // Without DISPLAY there is nowhere to go.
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
        // Both need libxkbcommon: the session is not switched.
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
        // winit (or its aliases) does.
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
        // xlib fails but the probe finds no cause: no list is made up.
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
        // Arch: libX11 and libX11-xcb come in the same package (no repeats).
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

/// Properties of the diagnosis: arbitrary environment and probe (any subset of `X11` ∪
/// `WAYLAND` present), without touching the system.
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

    /// X11 ∪ WAYLAND without repeats, in the order of the constants.
    fn todas() -> Vec<&'static str> {
        let mut v = X11.to_vec();
        for s in WAYLAND {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    /// Value of WAYLAND_DISPLAY, WAYLAND_SOCKET or DISPLAY: absent, empty, typical or
    /// arbitrary text.
    fn valor() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            2 => Just(None),
            2 => Just(Some(String::new())),
            3 => select(vec![":0", ":1", "wayland-0", "5"]).prop_map(|s| Some(s.to_owned())),
            1 => any::<String>().prop_map(Some),
        ]
    }

    /// SLINT_BACKEND and whether winit handles it: absent, winit and its aliases (with
    /// uppercase and suffix), other backends, or text that cannot be winit.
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
        // Starts with "x": no winit alias does.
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

        /// winit rule: Wayland if display or socket are non-empty; otherwise X11 if DISPLAY is
        /// non-empty.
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

    /// Sonames that are NOT in the probe. Mixes arbitrary subsets with few absences and with
    /// only libwayland-client absent, to reach `ForzarX11`.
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

        // (1) Ok if and only if it is not winit or the chosen session is complete.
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

        // (2) Faltan: non-empty list, from the chosen session and exactly what is missing, in
        // the order of the constant.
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

        // (3) ForzarX11 only on Wayland with only libwayland-client absent, DISPLAY set and
        // full X11 (and then always).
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

        // (4) The messages name the libraries and the distro package, in Spanish and in
        // English.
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
            // One language does not leak into the other.
            prop_assert_eq!(m.contains("missing system libraries"), en, "{}", m);
            prop_assert_eq!(m.contains("faltan bibliotecas"), !en, "{}", m);
            // One install command per distro, with the packages from the column that applies,
            // without repeats and in the order of `faltan`.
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
                // With an unknown distro each line starts with the name of the distro.
                let con_nombre = format!(": {linea}");
                prop_assert!(m.lines().any(|l| l.trim() == linea || l.trim().ends_with(&con_nombre)), "falta «{linea}» en:\n{m}");
            }
            // Never a command without packages or from another distro.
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

        // (5) Arbitrary text: no panic and no empty diagnoses.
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

        // The known winit errors are recognized with text around them.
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

    // (4) Every library has its package in the four distros and none is extra.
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
        // A row without a library shows that a soname was removed from the constant.
        for (so, _) in PAQUETES {
            assert!(
                todas.contains(&so),
                "{so} está en PAQUETES pero no en X11 ni WAYLAND"
            );
        }
        assert_eq!(PAQUETES.len(), todas.len());
    }
}
