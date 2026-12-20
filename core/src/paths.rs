//! Directorios de datos y layout en disco (docs/arquitectura.md §4).

use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

/// Identificador de la app: directorio de datos, servicios del keyring.
/// Nombre de la app: Shard (D2).
pub const APP_ID: &str = "shard";

/// Variable de entorno que fija el directorio de datos.
pub const DATA_DIR_ENV: &str = "SHARD_DATA_DIR";

/// Directorio de datos del usuario en el sistema (`~/.local/share` en Linux).
///
/// Dentro de Flatpak, `XDG_DATA_HOME` apunta a `~/.var/app/<id>/data`; se usa el
/// del sistema para compartir los datos con la versión nativa (el manifiesto da
/// acceso a esas carpetas).
pub fn host_data_dir() -> Option<PathBuf> {
    host_data_dir_with(
        in_flatpak(),
        std::env::var_os("HOST_XDG_DATA_HOME"),
        directories::BaseDirs::new()
            .map(|d| (d.home_dir().to_path_buf(), d.data_dir().to_path_buf())),
    )
}

/// ¿Corre dentro de Flatpak?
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

    /// `SHARD_DATA_DIR` o el directorio de datos del SO.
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

    /// Última versión que el actualizador dejó en un AppImage (`update::Instalada`).
    pub fn update_installed_file(&self) -> PathBuf {
        self.root.join("update-installed.json")
    }

    pub fn http_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("http")
    }

    /// Resultado del sondeo de cada Java (versión y proveedor, por huella).
    pub fn java_probe_cache_file(&self) -> PathBuf {
        self.root.join("cache").join("java-probe.json")
    }

    /// SHA-1 recordados de los archivos de contenido (sello de cada archivo y hash).
    pub fn content_hashes_file(&self) -> PathBuf {
        self.root.join("cache").join("content-hashes.json")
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

    /// Servidores propios (`hosting/<id>/`, docs/jugar-con-amigos.md).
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

/// Acepta solo un nombre de un segmento (sin separadores, `.` ni `..`).
pub fn single_segment(name: &str) -> Result<&str> {
    let mut comps = Path::new(name).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) if !name.contains(['/', '\\']) => Ok(name),
        _ => Err(Error::InvalidPath(format!("invalid name: {name:?}"))),
    }
}

/// Une `rel` a `base` rechazando rutas absolutas y `..` (protección zip-slip).
pub fn safe_join(base: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    let mut out = base.to_path_buf();
    let mut any = false;
    for comp in rel_path.components() {
        match comp {
            // En Windows, «C:» o «c:..» en medio salen como Normal, pero
            // `push` de una ruta con unidad sustituye `out` entero.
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

/// Para lo que devuelve `enclosed_name` de un zip: solo nombres normales. En
/// Windows, zip 9.0 convierte `a/C:/x` en `C:x` (relativa a la unidad C:), y
/// `dest.join` de eso queda fuera de `dest`.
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

        /// Lo que `safe_join` acepta queda siempre dentro de `base`.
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

        /// Lo que `is_plain_relative` acepta, unido a una base, queda dentro de
        /// ella y solo añade nombres normales (en Windows, sin cambiar de unidad).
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

        /// Una unidad de Windows en cualquier posición de la ruta (`a/C:/x`,
        /// `C:x`, `a/c:..`) no hace que `safe_join` salga de la base.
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
