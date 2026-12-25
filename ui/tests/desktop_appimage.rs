//! The `.desktop` of the Linux packages says which window it corresponds to: without
//! `StartupWMClass`, X11 environments that associate the launcher by the window class
//! (`WM_CLASS`, which Shard sets to `dev.shard.Shard`) do not group the window with it. The
//! text of the scripts in `tools/release` is read, not a built package.

fn script(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../tools/release/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap_or_else(|e| panic!("{name}: {e}"))
    .replace("\r\n", "\n")
}

#[test]
fn el_desktop_lleva_la_clase_de_la_ventana() {
    for name in ["linux.sh", "deb.sh"] {
        let sh = script(name);
        let desktop: Vec<&str> = sh
            .lines()
            .skip_while(|l| !l.contains("<<'DESKTOP'"))
            .skip(1)
            .take_while(|l| *l != "DESKTOP")
            .collect();
        assert!(!desktop.is_empty(), "no hay heredoc DESKTOP en {name}");
        assert!(
            desktop.contains(&"StartupWMClass=dev.shard.Shard"),
            "{name}: falta StartupWMClass=dev.shard.Shard: {desktop:?}"
        );
    }
}

/// The `.deb` asks for every library that Shard looks for before opening its window.
#[cfg(target_os = "linux")]
#[test]
fn the_deb_depends_on_the_libraries_of_the_window() {
    use shard_ui::libs_linux::{Distro, Sesion, WAYLAND, X11, mensaje_faltan};
    let sh = script("deb.sh");
    let opened = sh
        .lines()
        .find_map(|l| l.strip_prefix("opened=\"")?.strip_suffix('"'))
        .expect("opened= in deb.sh");
    let opened: Vec<&str> = opened.split(", ").collect();
    for (session, libraries) in [(Sesion::X11, &X11[..]), (Sesion::Wayland, &WAYLAND[..])] {
        let message = mensaje_faltan(session, libraries, Distro::Debian, true, "shard");
        let packages = message
            .lines()
            .find_map(|l| l.trim().strip_prefix("sudo apt install "))
            .expect("the apt command");
        for package in packages.split(' ') {
            assert!(opened.contains(&package), "{package} is not in {opened:?}");
        }
    }
}

/// The `.rpm` asks for the same libraries by their name in the binaries, as rpmbuild does.
#[cfg(target_os = "linux")]
#[test]
fn the_rpm_requires_the_libraries_of_the_window() {
    use shard_ui::libs_linux::{WAYLAND, X11};
    let sh = script("rpm.sh");
    for library in X11.iter().chain(&WAYLAND) {
        let requires = format!("Requires: {library}()(64bit)");
        assert!(sh.lines().any(|l| l == requires), "no \"{requires}\"");
    }
}
