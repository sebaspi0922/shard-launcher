//! Autostart on Linux: `Shard.desktop` in XDG's `autostart` directory (replaces the
//! `auto-launch` crate, which always wrote to `~/.config/autostart`, without `Icon=` and
//! without escaping the `Exec`).
//!
//! The pure functions take the environment as parameters so they can be tested without
//! touching the process variables.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use lcore::update::Package;

use crate::window::APP_ID;

/// File name (the same one `auto-launch` and Flutter used).
pub const FILE: &str = "Shard.desktop";

/// Argument the autostart launches with.
pub const BACKGROUND_ARG: &str = "--background";
const DATA_DIR_ARG: &str = "--data-dir";

/// `autostart` directory. Outside Flatpak, `$XDG_CONFIG_HOME/autostart`; inside,
/// `$HOST_XDG_CONFIG_HOME/autostart` (the sandbox's `XDG_CONFIG_HOME` points to
/// `~/.var/app/<id>/config` and the desktop does not read it). An empty or relative
/// value is not valid (XDG Base Directory spec): `~/.config` is used.
pub fn autostart_dir(
    flatpak: bool,
    xdg: Option<OsString>,
    host_xdg: Option<OsString>,
    home: &Path,
) -> PathBuf {
    let base = if flatpak { host_xdg } else { xdg };
    base.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
        .join("autostart")
}

/// File that earlier versions wrote (`~/.config/autostart`), if it differs from the
/// current one.
pub fn legacy_file(home: &Path, dir: &Path) -> Option<PathBuf> {
    let old = home.join(".config/autostart");
    (old != dir).then(|| old.join(FILE))
}

/// `Exec` line according to the Desktop Entry spec: arguments with reserved characters
/// go in double quotes (with `"`, `` ` ``, `$` and `\` escaped), `%` is written `%%` and
/// then the escaping of string-type values is applied (`\` becomes `\\`; tab and
/// newline become `\t` and `\n`).
pub fn exec_line(argv: &[&str]) -> String {
    const RESERVED: &str = " \t\n\r\"'\\><~|&;$*?#()`";
    let quoted: Vec<String> = argv
        .iter()
        .map(|arg| {
            let arg = if arg.is_empty() || arg.contains(|c| RESERVED.contains(c)) {
                let mut q = String::from('"');
                for c in arg.chars() {
                    if matches!(c, '"' | '`' | '$' | '\\') {
                        q.push('\\');
                    }
                    q.push(c);
                }
                q.push('"');
                q
            } else {
                arg.to_string()
            };
            arg.replace('%', "%%")
        })
        .collect();
    let mut out = String::new();
    for c in quoted.join(" ").chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

/// Contents of the `.desktop`, ending in a newline.
pub fn desktop_entry(exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Shard\n\
         Comment=Shard startup script\n\
         Exec={exec}\n\
         Icon={APP_ID}\n\
         StartupNotify=false\n\
         Terminal=false\n"
    )
}

/// Did Shard write it? `Name=Shard` and an `Exec` that ends in `--background`, like those
/// of `auto-launch`, Flutter (`launch_at_startup`) and this module.
pub fn is_ours(content: &str) -> bool {
    let (mut name, mut exec) = (false, false);
    for l in content.lines().map(str::trim_end) {
        name |= l == "Name=Shard";
        exec |= l
            .strip_prefix("Exec=")
            .is_some_and(|e| e.ends_with(&format!(" {BACKGROUND_ARG}")));
    }
    name && exec
}

fn file_is_ours(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|c| is_ours(&c))
}

/// Deletes `path` if it exists and is ours.
fn remove_if_ours(path: &Path) -> io::Result<()> {
    if !file_is_ours(path) {
        return Ok(());
    }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Writes `dir/Shard.desktop` atomically (temporary file and `rename`) and deletes the
/// old file if it is ours.
pub fn enable_in(dir: &Path, legacy: Option<&Path>, content: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    // Without `.desktop` at the end: the desktop does not read the temporary file.
    let tmp = dir.join(format!(".{FILE}.tmp"));
    std::fs::write(&tmp, content)?;
    if let Err(e) = std::fs::rename(&tmp, dir.join(FILE)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // With `XDG_CONFIG_HOME` linked to `~/.config`, the old one is the one just written.
    let new = std::fs::canonicalize(dir.join(FILE)).ok();
    match legacy {
        Some(old) if std::fs::canonicalize(old).ok() != new => remove_if_ours(old),
        _ => Ok(()),
    }
}

/// Deletes the current and the old file, if they are ours.
pub fn disable_in(dir: &Path, legacy: Option<&Path>) -> io::Result<()> {
    remove_if_ours(&dir.join(FILE))?;
    legacy.map_or(Ok(()), remove_if_ours)
}

/// Did the desktop turn it off? Its list of startup apps notes it in the file, without deleting it.
fn is_hidden(content: &str) -> bool {
    content
        .lines()
        .filter_map(|l| l.split_once('='))
        .any(|(k, v)| {
            matches!(
                (k.trim(), v.trim()),
                ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false")
            )
        })
}

/// The file that opens Shard at login: the current one or the old one, if it is ours and the
/// desktop has not turned it off.
fn enabled_entry(dir: &Path, legacy: Option<&Path>) -> Option<String> {
    [Some(dir.join(FILE).as_path()), legacy]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .find(|c| is_ours(c) && !is_hidden(c))
}

/// Enabled if the current or the old file exists, is ours and the desktop has not turned it off.
pub fn is_enabled_in(dir: &Path, legacy: Option<&Path>) -> bool {
    enabled_entry(dir, legacy).is_some()
}

/// The program of an `Exec` line, the opposite of [`exec_line`].
fn program(exec: &str) -> PathBuf {
    let mut line = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            line.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => line.push('\n'),
            Some('t') => line.push('\t'),
            Some('r') => line.push('\r'),
            Some('s') => line.push(' '),
            other => line.extend(other),
        }
    }
    let (quoted, line) = match line.strip_prefix('"') {
        Some(rest) => (true, rest),
        None => (false, line.as_str()),
    };
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted => break,
            ' ' if !quoted => break,
            '\\' if quoted => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out.replace("%%", "%").into()
}

/// Directory and old file according to the process environment.
fn system_paths() -> Result<(PathBuf, Option<PathBuf>), String> {
    let home = std::env::home_dir()
        .filter(|h| h.is_absolute())
        .ok_or("no se encuentra la carpeta personal")?;
    let dir = autostart_dir(
        lcore::paths::in_flatpak(),
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOST_XDG_CONFIG_HOME"),
        &home,
    );
    let legacy = legacy_file(&home, &dir);
    Ok((dir, legacy))
}

/// Command that launches Shard: `flatpak run <id>` in Flatpak, `$APPIMAGE` in an
/// AppImage (the real executable changes on each mount) or the current executable.
fn command() -> Result<Vec<String>, String> {
    if let Some(id) = std::env::var_os("FLATPAK_ID") {
        let id = id.into_string().map_err(|_| "FLATPAK_ID no es UTF-8")?;
        return Ok(vec![
            "flatpak".into(),
            "run".into(),
            id,
            BACKGROUND_ARG.into(),
        ]);
    }
    let program = own_program(Package::detect())
        .map_err(|e| e.to_string())?
        .into_os_string()
        .into_string()
        .map_err(|p| format!("ruta no UTF-8: {}", p.display()))?;
    Ok(vec![program, BACKGROUND_ARG.into()])
}

/// The file to open. `$APPIMAGE` only counts if Shard is that AppImage: the `.deb` opened from a
/// terminal that is one inherits it.
fn own_program(package: Package) -> io::Result<PathBuf> {
    match package {
        Package::AppImage { path } => Ok(path),
        _ => lcore::fsutil::own_exe(),
    }
}

/// Enables or disables autostart and returns the resulting state. `data_dir`: the data folder to
/// open, if it is not the usual one. Disk failures give `Error::Io` (the UI says whether it is
/// permissions, full disk...).
pub fn set(on: bool, data_dir: Option<&Path>) -> lcore::Result<bool> {
    let invalid = |e: String| lcore::Error::InvalidInput(format!("autoarranque: {e}"));
    let (dir, legacy) = system_paths().map_err(invalid)?;
    let r = if on {
        let mut argv = command().map_err(invalid)?;
        if let Some(dir) = data_dir {
            let dir = dir
                .to_str()
                .ok_or_else(|| invalid(format!("ruta no UTF-8: {}", dir.display())))?;
            // `is_ours` looks for `--background` at the end.
            let end = argv.len() - 1;
            argv.splice(end..end, [DATA_DIR_ARG.to_owned(), dir.to_owned()]);
        }
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        enable_in(&dir, legacy.as_deref(), &desktop_entry(&exec_line(&argv)))
    } else {
        disable_in(&dir, legacy.as_deref())
    };
    r.map_err(|source| lcore::Error::Io {
        path: dir.clone(),
        source,
    })?;
    Ok(is_enabled_in(&dir, legacy.as_deref()))
}

/// Is autostart enabled? Not if the Shard it would open is gone (one that was in another folder).
pub fn is_enabled() -> Result<bool, String> {
    let (dir, legacy) = system_paths()?;
    Ok(enabled_entry(&dir, legacy.as_deref()).is_some_and(|c| {
        let exec = c.lines().find_map(|l| l.strip_prefix("Exec="));
        let program = program(exec.unwrap_or_default());
        // `flatpak` is looked for in the PATH, and from inside its sandbox the rest is not seen.
        !program.is_absolute() || program.exists() || lcore::paths::in_flatpak()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn os(s: &str) -> Option<OsString> {
        Some(OsString::from(s))
    }

    #[test]
    fn directorio_segun_xdg_config_home() {
        let home = Path::new("/home/ana");
        let def = PathBuf::from("/home/ana/.config/autostart");
        assert_eq!(autostart_dir(false, None, None, home), def);
        assert_eq!(
            autostart_dir(false, os(""), None, home),
            def,
            "vacío no vale"
        );
        assert_eq!(
            autostart_dir(false, os("conf"), None, home),
            def,
            "relativo no vale"
        );
        assert_eq!(
            autostart_dir(false, os("/x/conf"), None, home),
            PathBuf::from("/x/conf/autostart")
        );
        // Fuera de Flatpak, HOST_XDG_CONFIG_HOME no cuenta.
        assert_eq!(autostart_dir(false, None, os("/h/conf"), home), def);
    }

    #[test]
    fn en_flatpak_nunca_el_xdg_del_sandbox() {
        let home = Path::new("/home/ana");
        let sandbox = os("/home/ana/.var/app/dev.shard.Shard/config");
        assert_eq!(
            autostart_dir(true, sandbox.clone(), None, home),
            PathBuf::from("/home/ana/.config/autostart")
        );
        assert_eq!(
            autostart_dir(true, sandbox.clone(), os("/h/conf"), home),
            PathBuf::from("/h/conf/autostart")
        );
        assert_eq!(
            autostart_dir(true, sandbox.clone(), os(""), home),
            PathBuf::from("/home/ana/.config/autostart")
        );
        assert_eq!(
            autostart_dir(true, sandbox, os("rel"), home),
            PathBuf::from("/home/ana/.config/autostart")
        );
    }

    #[test]
    fn only_the_appimage_opens_its_file() {
        let path = PathBuf::from("/home/ana/Shard.AppImage");
        let appimage = Package::AppImage { path: path.clone() };
        assert_eq!(own_program(appimage).unwrap(), path);
        let own = std::env::current_exe().unwrap();
        for package in [Package::Deb, Package::Arch, Package::Archive] {
            assert_eq!(own_program(package).unwrap(), own);
        }
    }

    #[test]
    fn archivo_viejo_solo_si_es_otro_directorio() {
        let home = Path::new("/home/ana");
        assert_eq!(
            legacy_file(home, Path::new("/home/ana/.config/autostart")),
            None
        );
        assert_eq!(
            legacy_file(home, Path::new("/x/conf/autostart")),
            Some(PathBuf::from("/home/ana/.config/autostart/Shard.desktop"))
        );
    }

    #[test]
    fn exec_simple_y_flatpak_sin_comillas() {
        assert_eq!(
            exec_line(&["/opt/shard/shard-ui", "--background"]),
            "/opt/shard/shard-ui --background"
        );
        assert_eq!(
            exec_line(&["flatpak", "run", "dev.shard.Shard", "--background"]),
            "flatpak run dev.shard.Shard --background"
        );
    }

    #[test]
    fn exec_escapa_segun_la_spec() {
        assert_eq!(
            exec_line(&["/mis apps/Shard.AppImage", "--background"]),
            r#""/mis apps/Shard.AppImage" --background"#
        );
        // `$` and `"` get `\` inside the quotes; then each `\` is doubled.
        assert_eq!(exec_line(&["/a$b/c\"d"]), r#""/a\\$b/c\\"d""#);
        assert_eq!(exec_line(&["/a\\b"]), r#""/a\\\\b""#);
        assert_eq!(exec_line(&["/100%/shard"]), "/100%%/shard");
        assert_eq!(exec_line(&["/a b/50%"]), r#""/a b/50%%""#);
    }

    /// What a reader of the spec (GLib) does: removes the string escaping, expands `%%` and
    /// splits the arguments respecting the quotes.
    fn parse_exec(value: &str) -> Vec<String> {
        let mut unescaped = String::new();
        let mut it = value.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                unescaped.push(c);
                continue;
            }
            match it.next() {
                Some('\\') => unescaped.push('\\'),
                Some('n') => unescaped.push('\n'),
                Some('t') => unescaped.push('\t'),
                Some('r') => unescaped.push('\r'),
                Some('s') => unescaped.push(' '),
                other => panic!("escape de string desconocido: \\{other:?}"),
            }
        }
        let mut expanded = String::new();
        let mut it = unescaped.chars();
        while let Some(c) = it.next() {
            if c == '%' {
                assert_eq!(
                    it.next(),
                    Some('%'),
                    "solo se admite %% (sin códigos de campo)"
                );
            }
            expanded.push(c);
        }
        let (mut args, mut cur, mut quoted, mut started) =
            (Vec::new(), String::new(), false, false);
        let mut it = expanded.chars();
        while let Some(c) = it.next() {
            match c {
                '"' if quoted => quoted = false,
                '"' => (quoted, started) = (true, true),
                '\\' if quoted => {
                    let n = it.next().unwrap();
                    assert!(
                        matches!(n, '"' | '`' | '$' | '\\'),
                        "escape no permitido entre comillas: {n}"
                    );
                    cur.push(n);
                }
                ' ' if !quoted => {
                    if started {
                        args.push(std::mem::take(&mut cur));
                        started = false;
                    }
                }
                c => {
                    assert!(
                        !(quoted && matches!(c, '$' | '`')),
                        "entre comillas, {c:?} va escapado (spec)"
                    );
                    assert!(
                        quoted || !"\t\n\"'\\><~|&;$*?#()`".contains(c),
                        "reservado sin comillas: {c:?}"
                    );
                    cur.push(c);
                    started = true;
                }
            }
        }
        assert!(!quoted, "comillas sin cerrar");
        if started {
            args.push(cur);
        }
        args
    }

    #[test]
    fn exec_ida_y_vuelta() {
        let casos: &[&[&str]] = &[
            &["/opt/shard/shard-ui", "--background"],
            &["/mis apps/Shard.AppImage", "--background"],
            &[
                "/raro/$HOME/`x`/\"y\"/'z'/a\\b/100%/(1)&;|<>~*?#",
                "--background",
            ],
            &["/con\ttab/y\nsalto", "--background"],
            &["flatpak", "run", "dev.shard.Shard", "--background"],
        ];
        for argv in casos {
            let line = exec_line(argv);
            assert_eq!(
                parse_exec(&line),
                argv.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "Exec={line}"
            );
            assert_eq!(program(&line), Path::new(argv[0]), "Exec={line}");
            assert!(!line.contains('\n'), "una sola línea: {line:?}");
        }
    }

    #[test]
    fn el_desktop_lleva_icono_y_salto_final() {
        let d = desktop_entry("/opt/shard/shard-ui --background");
        assert!(d.starts_with("[Desktop Entry]\n"));
        assert!(d.lines().any(|l| l == "Icon=dev.shard.Shard"), "{d}");
        assert!(
            d.lines()
                .any(|l| l == "Exec=/opt/shard/shard-ui --background"),
            "{d}"
        );
        assert!(d.lines().any(|l| l == "Type=Application"), "{d}");
        assert!(d.ends_with('\n') && !d.ends_with("\n\n"), "{d:?}");
        assert!(is_ours(&d), "reconoce el suyo");
    }

    const AUTO_LAUNCH: &str = "[Desktop Entry]\nType=Application\nVersion=1.0\nName=Shard\nComment=Shard startup script\nExec=/opt/shard/shard-ui --background\nStartupNotify=false\nTerminal=false";
    const AJENO: &str =
        "[Desktop Entry]\nType=Application\nName=Shard\nExec=/usr/bin/shard-sync --daemon\n";

    #[test]
    fn reconoce_los_archivos_de_shard() {
        assert!(is_ours(AUTO_LAUNCH), "el de auto-launch, sin salto final");
        assert!(is_ours(
            "[Desktop Entry]\nName=Shard\nExec=flatpak run dev.shard.Shard --background\n"
        ));
        assert!(!is_ours(AJENO));
        assert!(!is_ours(
            "[Desktop Entry]\nName=Otro\nExec=/x/shard-ui --background\n"
        ));
    }

    /// The desktop's own list of startup apps turns one off in its file, without deleting it.
    #[test]
    fn what_the_desktop_turned_off_is_off() {
        let t = tempfile::tempdir().unwrap();
        let entry = desktop_entry("/opt/shard/shard-ui --background");
        let seen = ["Hidden=true", "X-GNOME-Autostart-enabled = false"].map(|off| {
            fs::write(t.path().join(FILE), format!("{entry}{off}\n")).unwrap();
            (off, is_enabled_in(t.path(), None))
        });
        assert_eq!(
            seen,
            [
                ("Hidden=true", false),
                ("X-GNOME-Autostart-enabled = false", false)
            ]
        );
        // The file is still Shard's to delete.
        disable_in(t.path(), None).unwrap();
        assert!(!t.path().join(FILE).exists());
    }

    #[test]
    fn activar_escribe_en_el_directorio_nuevo_y_migra_el_viejo() {
        let t = tempfile::tempdir().unwrap();
        let (dir, old_dir) = (
            t.path().join("xdg/autostart"),
            t.path().join("home/.config/autostart"),
        );
        fs::create_dir_all(&old_dir).unwrap();
        let legacy = old_dir.join(FILE);
        fs::write(&legacy, AUTO_LAUNCH).unwrap();
        assert!(
            is_enabled_in(&dir, Some(&legacy)),
            "el viejo cuenta como activado"
        );

        let content = desktop_entry("/opt/shard/shard-ui --background");
        enable_in(&dir, Some(&legacy), &content).unwrap();
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), content);
        assert!(!legacy.exists(), "el viejo se borra al activar");
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            1,
            "no queda el temporal"
        );
        assert!(is_enabled_in(&dir, Some(&legacy)));

        // Writing over it also works.
        enable_in(&dir, Some(&legacy), &content).unwrap();
        disable_in(&dir, Some(&legacy)).unwrap();
        assert!(!dir.join(FILE).exists());
        assert!(!is_enabled_in(&dir, Some(&legacy)));
        // Disabling with nothing to delete does not fail.
        disable_in(&dir, Some(&legacy)).unwrap();
    }

    #[test]
    fn desactivar_borra_los_dos() {
        let t = tempfile::tempdir().unwrap();
        let (dir, old_dir) = (t.path().join("xdg/autostart"), t.path().join("old"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&old_dir).unwrap();
        let legacy = old_dir.join(FILE);
        fs::write(&legacy, AUTO_LAUNCH).unwrap();
        fs::write(dir.join(FILE), desktop_entry("/x/shard-ui --background")).unwrap();
        disable_in(&dir, Some(&legacy)).unwrap();
        assert!(!legacy.exists() && !dir.join(FILE).exists());
    }

    #[test]
    fn xdg_enlazado_a_config_no_borra_lo_recien_escrito() {
        // XDG_CONFIG_HOME=/x/conf with /x/conf -> ~/.config: the "old" one is the same file.
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("home/.config");
        fs::create_dir_all(real.join("autostart")).unwrap();
        std::os::unix::fs::symlink(&real, t.path().join("conf")).unwrap();
        let (dir, legacy) = (
            t.path().join("conf/autostart"),
            real.join("autostart").join(FILE),
        );
        enable_in(
            &dir,
            Some(&legacy),
            &desktop_entry("/x/shard-ui --background"),
        )
        .unwrap();
        assert!(dir.join(FILE).exists(), "sigue activado");
        assert!(is_enabled_in(&dir, Some(&legacy)));
        disable_in(&dir, Some(&legacy)).unwrap();
        assert!(!legacy.exists());
    }

    #[test]
    fn no_toca_un_shard_desktop_ajeno() {
        let t = tempfile::tempdir().unwrap();
        let (dir, old_dir) = (t.path().join("xdg/autostart"), t.path().join("old"));
        fs::create_dir_all(&old_dir).unwrap();
        let legacy = old_dir.join(FILE);
        fs::write(&legacy, AJENO).unwrap();
        assert!(!is_enabled_in(&dir, Some(&legacy)), "el ajeno no cuenta");

        enable_in(
            &dir,
            Some(&legacy),
            &desktop_entry("/x/shard-ui --background"),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(&legacy).unwrap(),
            AJENO,
            "activar no lo borra"
        );
        disable_in(&dir, Some(&legacy)).unwrap();
        assert_eq!(
            fs::read_to_string(&legacy).unwrap(),
            AJENO,
            "desactivar no lo borra"
        );

        // A foreign one in the new directory is not deleted or counted either.
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), AJENO).unwrap();
        assert!(!is_enabled_in(&dir, None));
        disable_in(&dir, None).unwrap();
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), AJENO);
    }

    /// Properties: any environment and any launch command give a valid `.desktop` in the
    /// place XDG says.
    mod propiedades {
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed};

        use super::*;

        fn config(cases: u32) -> Config {
            Config {
                cases,
                rng_seed: RngSeed::Fixed(0x53_4841_5244),
                failure_persistence: None,
                ..Config::default()
            }
        }

        /// A possible `XDG_CONFIG_HOME`: unset, empty, relative or absolute (with spaces,
        /// unicode and trailing slashes).
        fn xdg() -> impl Strategy<Value = Option<OsString>> {
            prop_oneof![
                1 => Just(None),
                1 => Just(Some(OsString::new())),
                2 => "[a-zñ .]{1,8}(/[a-z]{1,4}){0,2}".prop_map(|s| Some(OsString::from(s))),
                4 => "/[a-zñé 日本.]{1,8}(/[a-z ñ]{1,6}){0,2}/{0,2}".prop_map(|s| Some(OsString::from(s))),
            ]
        }

        fn home() -> impl Strategy<Value = PathBuf> {
            "/home/[a-zñ0-9 ]{1,8}".prop_map(PathBuf::from)
        }

        proptest! {
            #![proptest_config(config(1024))]

            /// The directory is absolute and ends in `autostart`; outside Flatpak it comes from
            /// `XDG_CONFIG_HOME` if it is absolute, in Flatpak only from `HOST_XDG_CONFIG_HOME`
            /// (never from the sandbox's), and otherwise from `~/.config`. The old file exists if
            /// and only if it is a different place.
            #[test]
            fn el_directorio_de_autoarranque_sigue_a_xdg(flatpak in any::<bool>(), x in xdg(), host in xdg(), home in home()) {
                let dir = autostart_dir(flatpak, x.clone(), host.clone(), &home);
                prop_assert!(dir.is_absolute(), "{dir:?}");
                prop_assert_eq!(dir.file_name(), Some(std::ffi::OsStr::new("autostart")));
                let elegido = if flatpak { host.clone() } else { x.clone() };
                let base = match elegido {
                    Some(b) if Path::new(&b).is_absolute() => PathBuf::from(b),
                    _ => home.join(".config"),
                };
                prop_assert_eq!(dir.parent().unwrap(), base.as_path());
                // The variable that does not apply changes nothing.
                let otra = autostart_dir(flatpak, if flatpak { Some("/otro/xdg".into()) } else { x }, if flatpak { host } else { Some("/otro/host".into()) }, &home);
                prop_assert_eq!(otra, dir.clone());
                let viejo = legacy_file(&home, &dir);
                prop_assert_eq!(viejo.is_none(), dir == home.join(".config/autostart"));
                if let Some(v) = viejo {
                    prop_assert_eq!(v, home.join(".config/autostart").join(FILE));
                }
            }
        }

        /// Any argument except NUL: with spaces, quotes, `$`, `%`, slashes, newlines, tabs and
        /// unicode.
        fn argumento() -> impl Strategy<Value = String> {
            prop_oneof![
                2 => "\\PC{0,12}",
                3 => "[ \t\n\r\"'\\\\$`%()<>~|&;*?#a-zñ/.-]{0,12}",
            ]
        }

        fn orden() -> impl Strategy<Value = Vec<String>> {
            (
                argumento().prop_filter("sin programa vacío", |s| !s.is_empty()),
                prop::collection::vec(argumento(), 0..4),
            )
                .prop_map(|(p, mut resto)| {
                    resto.insert(0, p);
                    resto.push(BACKGROUND_ARG.to_owned());
                    resto
                })
        }

        proptest! {
            #![proptest_config(config(1024))]

            /// What Shard writes the desktop reads the same way: the `Exec` line gives back the
            /// same arguments (paths with spaces, `$`, quotes, `%`...), fits on one line and the
            /// `.desktop` has an icon, ends in a newline and Shard recognizes it as its own.
            #[test]
            fn el_desktop_generado_es_valido_para_cualquier_orden(argv in orden()) {
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let linea = exec_line(&refs);
                prop_assert!(!linea.contains('\n') && !linea.contains('\r'), "{linea:?}");
                prop_assert_eq!(parse_exec(&linea), argv.clone(), "Exec={}", linea);
                let d = desktop_entry(&linea);
                prop_assert!(d.starts_with("[Desktop Entry]\n") && d.ends_with('\n') && !d.ends_with("\n\n"), "{d:?}");
                prop_assert_eq!(d.lines().filter(|l| l.starts_with("Exec=")).count(), 1);
                prop_assert_eq!(d.lines().filter(|l| *l == "Icon=dev.shard.Shard").count(), 1);
                prop_assert!(d.lines().all(|l| l == "[Desktop Entry]" || l.contains('=')), "{d:?}");
                let exec = d.lines().find_map(|l| l.strip_prefix("Exec=")).unwrap();
                prop_assert_eq!(parse_exec(exec), argv);
                prop_assert!(is_ours(&d), "{d:?}");
            }
        }

        proptest! {
            #![proptest_config(config(64))]

            /// With any `XDG_CONFIG_HOME`, enabling writes to its directory and disabling leaves it
            /// off, also without having enabled before (Shard's old `Shard.desktop` is deleted). A
            /// foreign `Shard.desktop` in the old directory is not touched (the one in the new
            /// directory is overwritten by `enable_in`, by design).
            #[test]
            fn activar_y_desactivar_ida_y_vuelta(
                carpeta in "[a-zñ0-9 ]{1,8}",
                ajeno in "\\PC{0,60}",
                ajeno_en_viejo in any::<bool>(),
                nuestro_en_viejo in any::<bool>(),
                argv in orden(),
            ) {
                prop_assume!(!is_ours(&ajeno));
                let t = tempfile::tempdir().unwrap();
                let home = t.path().join("home dir");
                let dir = autostart_dir(false, Some(t.path().join(&carpeta).into_os_string()), None, &home);
                let legacy = legacy_file(&home, &dir);
                let legacy = legacy.as_deref();
                let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
                let contenido = desktop_entry(&exec_line(&refs));
                let crea_viejo = || {
                    if let Some(old) = legacy {
                        fs::create_dir_all(old.parent().unwrap()).unwrap();
                        if ajeno_en_viejo {
                            fs::write(old, &ajeno).unwrap();
                        } else if nuestro_en_viejo {
                            fs::write(old, AUTO_LAUNCH).unwrap();
                        }
                    }
                };
                crea_viejo();
                let viejo_ajeno = ajeno_en_viejo && legacy.is_some();
                prop_assert_eq!(is_enabled_in(&dir, legacy), !viejo_ajeno && nuestro_en_viejo && legacy.is_some());

                // Turning off without having enabled before (the real case: the old file from an
                // earlier version remains): Shard's is deleted, the foreign one is not.
                disable_in(&dir, legacy).unwrap();
                prop_assert!(!is_enabled_in(&dir, legacy));
                if let Some(old) = legacy {
                    prop_assert_eq!(old.exists(), ajeno_en_viejo);
                    if viejo_ajeno {
                        prop_assert_eq!(fs::read_to_string(old).unwrap(), ajeno.clone());
                    }
                }
                crea_viejo();

                enable_in(&dir, legacy, &contenido).unwrap();
                prop_assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), contenido);
                prop_assert!(is_enabled_in(&dir, legacy));
                if let Some(old) = legacy {
                    // Shard's is migrated (deleted); the foreign one stays as it is.
                    prop_assert_eq!(old.exists(), viejo_ajeno);
                    if viejo_ajeno {
                        prop_assert_eq!(fs::read_to_string(old).unwrap(), ajeno.clone());
                    }
                }
                disable_in(&dir, legacy).unwrap();
                prop_assert!(!is_enabled_in(&dir, legacy));
                prop_assert!(!dir.join(FILE).exists());
                if viejo_ajeno {
                    prop_assert_eq!(fs::read_to_string(legacy.unwrap()).unwrap(), ajeno);
                }
            }
        }
    }
}
