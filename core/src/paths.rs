//! Directorios de datos y layout en disco (docs/arquitectura.md §4).

use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

/// App identifier: data directory, keyring services.
/// App name: Shard (D2).
pub const APP_ID: &str = "shard";

/// Environment variable that sets the data directory.
pub const DATA_DIR_ENV: &str = "SHARD_DATA_DIR";

/// User data directory on the system (`~/.local/share` on Linux).
///
/// Inside Flatpak, `XDG_DATA_HOME` points to `~/.var/app/<id>/data`; the system one
/// is used to share the data with the native version (the manifest gives access to
/// those folders).
pub fn host_data_dir() -> Option<PathBuf> {
    host_data_dir_with(
        in_flatpak(),
        std::env::var_os("HOST_XDG_DATA_HOME"),
        directories::BaseDirs::new()
            .map(|d| (d.home_dir().to_path_buf(), d.data_dir().to_path_buf())),
    )
}

/// Does it run inside Flatpak?
pub fn in_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists()
}

fn host_data_dir_with(
    flatpak: bool,
    host_xdg: Option<std::ffi::OsString>,
    dirs: Option<(PathBuf, PathBuf)>,
) -> Option<PathBuf> {
    let (home, data) = dirs?;
    if !flatpak {
        return Some(data);
    }
    match host_xdg.filter(|v| !v.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(home.join(".local/share")),
    }
}

#[derive(Debug, Clone)]
pub struct Paths {
    root: PathBuf,
}

impl Paths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `SHARD_DATA_DIR` or the OS data directory.
    pub fn default_root() -> Result<PathBuf> {
        if let Some(dir) = std::env::var_os(DATA_DIR_ENV).filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(dir));
        }
        host_data_dir()
            .map(|d| d.join(APP_ID))
            .ok_or_else(|| Error::InvalidPath("user directory not found".into()))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    pub fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    /// Last version that the updater left in an AppImage (`update::Instalada`).
    pub fn update_installed_file(&self) -> PathBuf {
        self.root.join("update-installed.json")
    }

    pub fn http_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("http")
    }

    /// Result of probing each Java (version and vendor, by fingerprint).
    pub fn java_probe_cache_file(&self) -> PathBuf {
        self.root.join("cache").join("java-probe.json")
    }

    /// Remembered SHA-1 of the content files (stamp of each file and hash).
    pub fn content_hashes_file(&self) -> PathBuf {
        self.root.join("cache").join("content-hashes.json")
    }

    /// Copies of Log4j that write the messages as they are (`log4j.rs`).
    pub(crate) fn log4j_dir(&self) -> PathBuf {
        self.root.join("cache").join("log4j")
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub fn libraries_dir(&self) -> PathBuf {
        self.root.join("libraries")
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn natives_dir(&self) -> PathBuf {
        self.root.join("natives")
    }

    pub fn java_dir(&self) -> PathBuf {
        self.root.join("java")
    }

    pub fn installers_dir(&self) -> PathBuf {
        self.root.join("installers")
    }

    pub fn instances_dir(&self) -> PathBuf {
        self.root.join("instances")
    }

    pub fn instance_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.instances_dir().join(single_segment(id)?))
    }

    pub fn backups_dir(&self) -> PathBuf {
        self.root.join("backups")
    }

    /// Own servers (`hosting/<id>/`, docs/jugar-con-amigos.md).
    pub fn hosting_dir(&self) -> PathBuf {
        self.root.join("hosting")
    }

    pub fn trash_dir(&self) -> PathBuf {
        self.root.join("trash")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }
}

/// Accepts only a one-segment name (no separators, `.` or `..`).
pub fn single_segment(name: &str) -> Result<&str> {
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) if !name.contains(['/', '\\']) => Ok(name),
        _ => Err(Error::InvalidPath(format!("invalid name: {name:?}"))),
    }
}

/// Joins `rel` to `base`, rejecting absolute paths and `..` (zip-slip protection).
pub fn safe_join(base: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    let mut out = base.to_path_buf();
    let mut any = false;
    for comp in rel_path.components() {
        match comp {
            // On Windows, "C:" or "c:.." in the middle come out as Normal, but `push` of a path
            // with a drive replaces the whole `out`.
            Component::Normal(c) if is_plain_relative(Path::new(c)) => {
                out.push(c);
                any = true;
            }
            Component::CurDir => {}
            _ => return Err(Error::InvalidPath(format!("unsafe path: {rel:?}"))),
        }
    }
    if !any || rel.contains('\\') {
        return Err(Error::InvalidPath(format!("unsafe path: {rel:?}")));
    }
    Ok(out)
}

/// For what `enclosed_name` returns from a zip: only normal names. On Windows, zip
/// 9.0 turns `a/C:/x` into `C:x` (relative to drive C:), and `dest.join` of that ends
/// up outside `dest`.
pub fn is_plain_relative(rel: &Path) -> bool {
    rel.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datos_del_sistema_dentro_de_flatpak() {
        let dirs = Some((
            PathBuf::from("/home/u"),
            PathBuf::from("/home/u/.var/app/dev.shard.Shard/data"),
        ));
        assert_eq!(
            host_data_dir_with(true, None, dirs.clone()),
            Some(PathBuf::from("/home/u/.local/share"))
        );
        assert_eq!(
            host_data_dir_with(true, Some("/datos".into()), dirs.clone()),
            Some(PathBuf::from("/datos"))
        );
        assert_eq!(
            host_data_dir_with(false, None, dirs),
            Some(PathBuf::from("/home/u/.var/app/dev.shard.Shard/data"))
        );
    }

    #[test]
    fn single_segment_rechaza_rutas() {
        assert!(single_segment("mi-instancia").is_ok());
        for bad in ["", ".", "..", "a/b", "/abs", "a\\b"] {
            assert!(single_segment(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rutas_relativas_normales() {
        for ok in ["", "a", "a/b.jar", "a b/c"] {
            assert!(is_plain_relative(Path::new(ok)), "{ok:?}");
        }
        for bad in ["../x", "/x", "./x", "a/../b"] {
            assert!(!is_plain_relative(Path::new(bad)), "{bad:?}");
        }
        #[cfg(windows)]
        for bad in ["C:x", "C:\\x", "\\\\server\\share\\x"] {
            assert!(!is_plain_relative(Path::new(bad)), "{bad:?}");
        }
    }

    #[test]
    fn safe_join_rechaza_escapes() {
        let base = Path::new("/base");
        assert_eq!(
            safe_join(base, "mods/a.jar").unwrap(),
            PathBuf::from("/base/mods/a.jar")
        );
        assert_eq!(safe_join(base, "./x").unwrap(), PathBuf::from("/base/x"));
        for bad in ["../x", "a/../../x", "/etc/passwd", "", ".", "a\\..\\b"] {
            assert!(safe_join(base, bad).is_err(), "{bad:?}");
        }
        #[cfg(windows)]
        for bad in [
            "a/C:/x",
            "mods/C:/x.jar",
            "28y//c:..",
            ".//c:..",
            "a/C:",
            "C:x",
        ] {
            assert!(safe_join(base, bad).is_err(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, tricky_path};

    fn base() -> PathBuf {
        std::env::temp_dir().join("shard-base")
    }

    proptest! {
        #![proptest_config(config(512))]

        /// What `safe_join` accepts always stays inside `base`.
        #[test]
        fn safe_join_no_sale_de_la_base(rel in prop_oneof![tricky_path(), "\\PC{0,30}"]) {
            let base = base();
            if let Ok(out) = safe_join(&base, &rel) {
                let tail = out.strip_prefix(&base).expect("dentro de la base");
                prop_assert!(!tail.as_os_str().is_empty());
                prop_assert!(tail.components().all(|c| matches!(c, Component::Normal(_))));
                prop_assert!(!rel.contains('\\'));
            }
        }

        #[test]
        fn single_segment_es_un_solo_nombre(name in prop_oneof![tricky_path(), "\\PC{0,12}"]) {
            if let Ok(n) = single_segment(&name) {
                let base = base();
                let joined = base.join(n);
                prop_assert_eq!(joined.parent(), Some(base.as_path()));
            }
        }

        /// What `is_plain_relative` accepts, joined to a base, stays inside it and only adds
        /// normal names (on Windows, without changing drive).
        #[test]
        fn plana_implica_dentro_de_la_base(rel in prop_oneof![tricky_path(), "\\PC{0,30}"]) {
            let p = Path::new(&rel);
            if is_plain_relative(p) {
                let base = base();
                let joined = base.join(p);
                let tail = joined.strip_prefix(&base).expect("dentro de la base");
                prop_assert!(tail.components().all(|c| matches!(c, Component::Normal(_))));
                prop_assert_eq!(
                    joined.components().count(),
                    base.components().count() + p.components().count()
                );
            }
        }

        /// A Windows drive at any position in the path (`a/C:/x`, `C:x`, `a/c:..`) does not
        /// make `safe_join` leave the base.
        #[test]
        fn una_unidad_en_medio_no_sale_de_la_base(
            antes in prop::collection::vec("[a-z]{1,3}", 0..3),
            unidad in prop::sample::select(
                &["C:", "c:", "D:", "C:x", "c:..", "C:\\x", "\\\\?\\C:", "C:/"][..],
            ),
            despues in prop::collection::vec("[a-z]{1,3}", 0..3),
        ) {
            let rel: Vec<&str> = antes
                .iter()
                .map(String::as_str)
                .chain([unidad])
                .chain(despues.iter().map(String::as_str))
                .collect();
            let rel = rel.join("/");
            let base = base();
            if let Ok(out) = safe_join(&base, &rel) {
                let tail = out.strip_prefix(&base).expect("dentro de la base");
                prop_assert!(tail.components().all(|c| matches!(c, Component::Normal(_))));
            }
        }
    }
}
