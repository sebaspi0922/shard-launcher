//! UI preferences in `<datos>/ui.json` (the same ones Flutter reads and writes:
//! `app/lib/core/ui_prefs.dart`). They are read at startup.

use std::path::{Path, PathBuf};

use lcore::instance::Edition;

use crate::theme::Style;

/// Maximum size that is read (like the bridge).
const MAX_BYTES: u64 = 256 * 1024;

/// Folder of the data one with the copy of the background photo.
pub const BACKGROUNDS_DIR: &str = "backgrounds";

const FIRST_RUN_DONE: &str = "first_run_done";

/// Value of `library_edition` that does not filter.
pub const ALL_EDITIONS: &str = "all";

/// Where the accent color comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AccentMode {
    /// The style's own.
    #[default]
    Style,
    /// Extracted from the background image.
    Auto,
    /// One of the presets.
    Preset,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiPrefs {
    pub style: Style,
    pub accent: AccentMode,
    /// ARGB of the chosen preset.
    pub accent_preset: u32,
    /// Own image chosen as background (`background == "image"`).
    pub background_image: bool,
    /// Copia de la imagen de fondo dentro de la carpeta de datos.
    pub background_path: Option<PathBuf>,
    /// Background blur (0–40).
    pub blur: f64,
    /// Background dimming (0–0.85).
    pub dim: f64,
    /// Performance mode: no blur and no background animations.
    pub performance: bool,
    /// `None` = never set.
    pub first_run_done: Option<bool>,
    /// Library filter: `all` or an edition (`lcore::instance::Edition::as_str`).
    pub library_edition: String,
    /// Edition that Content explores without a destination (`lcore::instance::Edition::as_str`).
    pub content_edition: String,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            style: Style::Shard,
            accent: AccentMode::Style,
            accent_preset: 0xFF35D69B,
            background_image: false,
            background_path: None,
            blur: 12.0,
            dim: 0.45,
            performance: false,
            first_run_done: None,
            library_edition: ALL_EDITIONS.into(),
            content_edition: Edition::Java.as_str().into(),
        }
    }
}

impl UiPrefs {
    /// Imagen propia elegida (`usesImage`).
    pub fn uses_image(&self) -> Option<&Path> {
        if self.background_image {
            self.background_path.as_deref()
        } else {
            None
        }
    }
}

/// `UiPrefs.parse`: damaged file = default values.
pub fn parse(json: &str) -> UiPrefs {
    let d = UiPrefs::default();
    let Ok(serde_json::Value::Object(j)) = serde_json::from_str::<serde_json::Value>(json) else {
        return d;
    };
    let number = |k: &str, def: f64, min: f64, max: f64| {
        j.get(k)
            .and_then(|v| v.as_f64())
            .map(|v| v.clamp(min, max))
            .unwrap_or(def)
    };
    // Files from before the styles have no `style`: they stay on Grafito, the style they
    // had, start with the style's accent and keep their image. Only new installs (no file)
    // start on Shard.
    let legacy = !j.contains_key("style");
    UiPrefs {
        style: if legacy {
            Style::Graphite
        } else {
            Style::parse(j.get("style").and_then(|v| v.as_str()).unwrap_or(""))
        },
        accent: match j.get("accent").and_then(|v| v.as_str()) {
            _ if legacy => AccentMode::Style,
            Some("auto") => AccentMode::Auto,
            Some("preset") => AccentMode::Preset,
            _ => AccentMode::Style,
        },
        accent_preset: j
            .get("accent_preset")
            .and_then(|v| v.as_i64())
            .map(|v| v as u32)
            .unwrap_or(d.accent_preset),
        background_image: j.get("background").and_then(|v| v.as_str()) == Some("image"),
        background_path: j
            .get("background_path")
            .and_then(|v| v.as_str())
            .map(PathBuf::from),
        blur: number("blur", d.blur, 0.0, 40.0),
        dim: number("dim", d.dim, 0.0, 0.85),
        performance: j.get("performance").and_then(|b| b.as_bool()) == Some(true),
        first_run_done: j.get(FIRST_RUN_DONE).and_then(|b| b.as_bool()),
        // An edition in any case is read in lowercase, the way it is saved.
        library_edition: j
            .get("library_edition")
            .and_then(|v| v.as_str())
            .and_then(|e| {
                (e == ALL_EDITIONS)
                    .then_some(ALL_EDITIONS)
                    .or_else(|| Edition::parse(e).map(Edition::as_str))
            })
            .unwrap_or(&d.library_edition)
            .to_owned(),
        content_edition: j
            .get("content_edition")
            .and_then(|v| v.as_str())
            .and_then(Edition::parse)
            .map_or(d.content_edition.clone(), |e| e.as_str().to_owned()),
    }
}

impl UiPrefs {
    /// `UiPrefs.toJson` (same keys and values that Flutter writes).
    pub fn to_json(&self) -> serde_json::Value {
        let mut j = serde_json::Map::new();
        j.insert("style".into(), self.style.name().into());
        j.insert(
            "accent".into(),
            match self.accent {
                AccentMode::Style => "style",
                AccentMode::Auto => "auto",
                AccentMode::Preset => "preset",
            }
            .into(),
        );
        j.insert("accent_preset".into(), self.accent_preset.into());
        j.insert(
            "background".into(),
            if self.background_image {
                "image"
            } else {
                "style"
            }
            .into(),
        );
        if let Some(p) = &self.background_path {
            j.insert(
                "background_path".into(),
                p.to_string_lossy().into_owned().into(),
            );
        }
        j.insert("blur".into(), self.blur.into());
        j.insert("dim".into(), self.dim.into());
        j.insert("performance".into(), self.performance.into());
        if let Some(done) = self.first_run_done {
            j.insert(FIRST_RUN_DONE.into(), done.into());
        }
        j.insert(
            "library_edition".into(),
            self.library_edition.as_str().into(),
        );
        j.insert(
            "content_edition".into(),
            self.content_edition.as_str().into(),
        );
        serde_json::Value::Object(j)
    }
}

/// Saves `<datos>/ui.json`. Another window may have finished the first-run wizard after `p` was
/// read: done stays done.
pub fn save(root: &Path, p: &UiPrefs) -> std::io::Result<()> {
    let mut json = p.to_json();
    if on_disk(root).is_some_and(|j| j[FIRST_RUN_DONE] == true) {
        json[FIRST_RUN_DONE] = true.into();
    }
    write(root, &json)
}

/// Saves only what changed from `known`, what this window last read or wrote: another one may have
/// changed the rest. Without a file, or with one from before the styles (`parse` reads it with
/// other rules), all of `p`.
pub fn save_changes(root: &Path, known: &UiPrefs, p: &UiPrefs) -> std::io::Result<()> {
    let Some(mut json) = on_disk(root).filter(|j| j.get("style").is_some()) else {
        return save(root, p);
    };
    let (known, new) = (known.to_json(), p.to_json());
    for (k, v) in new.as_object().into_iter().flatten() {
        // Done stays done, as in `save`.
        let done = k == FIRST_RUN_DONE && json[FIRST_RUN_DONE] == true;
        if known.get(k) != Some(v) && !done {
            json[k] = v.clone();
        }
    }
    write(root, &json)
}

/// Saves only `first_run_done`: while this window imported, another one may have changed the rest.
/// Without a file, all of `p`.
pub fn save_first_run(root: &Path, p: &UiPrefs) -> std::io::Result<()> {
    let mut json = on_disk(root).unwrap_or_else(|| p.to_json());
    json[FIRST_RUN_DONE] = p.first_run_done.into();
    write(root, &json)
}

/// The object that is in `ui.json` now, if there is a valid one.
fn on_disk(root: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(root.join("ui.json")).ok()?;
    serde_json::from_str(&text)
        .ok()
        .filter(serde_json::Value::is_object)
}

/// Temporary file and rename, like the bridge.
fn write(root: &Path, json: &serde_json::Value) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(json).map_err(std::io::Error::other)?;
    let path = root.join("ui.json");
    let tmp = root.join(".ui.json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

/// Reads `ui.json`. Without it, `has_data` says whether the core already has instances or
/// accounts: an install that never wrote the file (it skipped the wizard and never changed
/// a setting) stays on Grafito, like a file without `style`. Only a new install starts on
/// Shard.
pub fn load(root: &Path, has_data: impl FnOnce() -> bool) -> UiPrefs {
    let path = root.join("ui.json");
    let meta = std::fs::metadata(&path);
    if meta
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return if has_data() {
            UiPrefs {
                style: Style::Graphite,
                ..UiPrefs::default()
            }
        } else {
            UiPrefs::default()
        };
    }
    if !meta.is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES) {
        return UiPrefs::default();
    }
    let mut p = std::fs::read_to_string(&path)
        .map(|s| parse(&s))
        .unwrap_or_default();
    // The path is absolute, and the data folder may have moved with its copy of the photo inside.
    if let Some(photo) = p.background_path.as_mut().filter(|p| !p.exists()) {
        let text = photo.to_string_lossy();
        // It may come from another system.
        let name = text.rsplit(['/', '\\']).next().unwrap_or_default();
        let moved = root.join(BACKGROUNDS_DIR).join(name);
        if moved.is_file() {
            *photo = moved;
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guardar_y_leer_da_lo_mismo() {
        let dir = std::env::temp_dir().join(format!("shard-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = UiPrefs {
            style: Style::Landscape,
            accent: AccentMode::Preset,
            accent_preset: 0xFF9B7BFF,
            background_image: true,
            background_path: Some("/d/fondo.png".into()),
            blur: 7.5,
            dim: 0.3,
            performance: true,
            first_run_done: Some(true),
            library_edition: "bedrock".into(),
            content_edition: "horizon".into(),
        };
        save(&dir, &p).unwrap();
        assert_eq!(load(&dir, || unreachable!("the file is there")), p);
        // Without an image or a first-start mark, those keys are not written.
        let j = UiPrefs::default().to_json();
        assert!(j.get("background_path").is_none() && j.get("first_run_done").is_none());
        assert_eq!(j["style"], "shard");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The data folder goes to another disk or computer: its copy of the photo goes with it.
    #[test]
    fn the_background_moves_with_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        std::fs::create_dir_all(old.join("backgrounds")).unwrap();
        let name = "backgrounds/fondo-1798182244898.jpg";
        std::fs::write(old.join(name), "a photo").unwrap();
        let mut p = UiPrefs {
            background_image: true,
            background_path: Some(old.join(name)),
            ..UiPrefs::default()
        };
        save(&old, &p).unwrap();
        std::fs::rename(&old, &new).unwrap();
        let read = |p: &UiPrefs| {
            save(&new, p).unwrap();
            load(&new, || unreachable!("the file is there")).background_path
        };
        assert_eq!(read(&p), Some(new.join(name)));
        // The one that Windows wrote, with its own separators.
        p.background_path = Some(r"C:\Shard\backgrounds\fondo-1798182244898.jpg".into());
        assert_eq!(read(&p), Some(new.join(name)));
        // One that is not in the folder stays as it was.
        let other = Some(dir.path().join("fondo-1.jpg"));
        p.background_path = other.clone();
        assert_eq!(read(&p), other);
    }

    /// Two windows share the file: each one keeps what the other saved of what is not its own.
    #[test]
    fn dos_ventanas_no_se_pisan_la_marca_ni_el_estilo() {
        let dir = tempfile::tempdir().unwrap();
        let on_disk = || load(dir.path(), || unreachable!("the file is there"));
        let mut importing = UiPrefs {
            first_run_done: Some(false),
            ..UiPrefs::default()
        };
        save_first_run(dir.path(), &importing).unwrap();
        assert_eq!(on_disk(), importing, "without a file, everything");
        let mut other = on_disk();
        other.style = Style::Aurora;
        save(dir.path(), &other).unwrap();

        importing.first_run_done = Some(true);
        save_first_run(dir.path(), &importing).unwrap();
        assert_eq!(on_disk().style, Style::Aurora);
        other.library_edition = "java".into();
        save(dir.path(), &other).unwrap();
        assert_eq!(on_disk().library_edition, "java");
        assert_eq!(on_disk().first_run_done, Some(true));

        // Only the wizard opens it again, when it imports something else.
        importing.first_run_done = Some(false);
        save_first_run(dir.path(), &importing).unwrap();
        assert_eq!(on_disk().first_run_done, Some(false));
    }

    /// Each window saves only what was changed in it since it read or wrote `ui.json`.
    #[test]
    fn a_window_does_not_undo_what_another_one_saved() {
        let dir = tempfile::tempdir().unwrap();
        let on_disk = || load(dir.path(), || unreachable!("the file is there"));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let window = || {
            let core = rt.block_on(lcore::Core::open(lcore::Options {
                data_dir: Some(dir.path().to_owned()),
                offline: true,
                secrets: Some(std::sync::Arc::new(lcore::secrets::MemoryStore::default())),
                ..Default::default()
            }));
            let b = crate::backend::Backend::new(core.unwrap(), rt.handle().clone());
            let p = b.load_ui_prefs(|| false);
            (b, p)
        };
        save(dir.path(), &UiPrefs::default()).unwrap();
        // A key of a newer version.
        let mut json: serde_json::Value = super::on_disk(dir.path()).unwrap();
        json["future"] = 1.into();
        write(dir.path(), &json).unwrap();
        let ((a, mut in_a), (b, mut in_b)) = (window(), window());

        in_a.style = Style::Aurora;
        in_a.background_image = true;
        in_a.background_path = Some("/d/new.png".into());
        a.save_ui_prefs(&in_a);
        in_b.library_edition = "java".into();
        b.save_ui_prefs(&in_b);
        in_a.library_edition = "java".into();
        assert_eq!(on_disk(), in_a, "the other window undid the appearance");
        // Changing it back is also a change.
        in_b.library_edition = ALL_EDITIONS.into();
        b.save_ui_prefs(&in_b);
        in_a.library_edition = ALL_EDITIONS.into();
        assert_eq!(on_disk(), in_a);
        assert_eq!(super::on_disk(dir.path()).unwrap()["future"], 1);
    }

    /// A file from before the styles is read with other rules: it is saved whole, or its old
    /// accent would come back to life next to the new `style`.
    #[test]
    fn a_change_in_a_file_from_before_the_styles_saves_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("ui.json"),
            r#"{"accent":"auto","first_run_done":true}"#,
        )
        .unwrap();
        let known = load(dir.path(), || unreachable!("the file is there"));
        let mut p = known.clone();
        p.style = Style::Aurora;
        save_changes(dir.path(), &known, &p).unwrap();
        assert_eq!(load(dir.path(), || unreachable!()), p);
    }

    #[test]
    fn filtro_de_la_biblioteca_sin_la_clave_o_con_basura_es_todas() {
        assert_eq!(parse(r#"{"style":"aurora"}"#).library_edition, "all");
        assert_eq!(parse("no es json").library_edition, "all");
        assert_eq!(
            parse(r#"{"library_edition":"horizon"}"#).library_edition,
            "horizon"
        );
        assert_eq!(
            parse(r#"{"library_edition":"java"}"#).library_edition,
            "java"
        );
        assert_eq!(
            parse(r#"{"library_edition":"Java"}"#).library_edition,
            "java"
        );
        assert_eq!(
            parse(r#"{"library_edition":"consola"}"#).library_edition,
            "all"
        );
        assert_eq!(parse(r#"{"library_edition":3}"#).library_edition, "all");
        assert_eq!(UiPrefs::default().to_json()["library_edition"], "all");
    }

    #[test]
    fn edicion_de_contenido_sin_la_clave_o_con_basura_es_java() {
        assert_eq!(parse("{}").content_edition, "java");
        assert_eq!(
            parse(r#"{"content_edition":"bedrock"}"#).content_edition,
            "bedrock"
        );
        assert_eq!(
            parse(r#"{"content_edition":"all"}"#).content_edition,
            "java"
        );
        assert_eq!(parse(r#"{"content_edition":2}"#).content_edition, "java");
        assert_eq!(
            parse(r#"{"content_edition":"Horizon"}"#).content_edition,
            "horizon"
        );
        assert_eq!(UiPrefs::default().to_json()["content_edition"], "java");
    }

    #[test]
    fn modo_rendimiento() {
        assert!(parse(r#"{"first_run_done":true,"performance": true}"#).performance);
        assert!(!parse(r#"{"performance":false}"#).performance);
        assert!(!parse(r#"{"first_run_done":true}"#).performance);
        assert!(!parse("no es json").performance);
    }

    #[test]
    fn apariencia_como_flutter() {
        let p = parse(
            r#"{"style":"aurora","accent":"preset","accent_preset":4283410687,"background":"image",
                "background_path":"/d/fondo.png","blur":99,"dim":-1,"first_run_done":true}"#,
        );
        assert_eq!(p.style, Style::Aurora);
        assert_eq!(p.accent, AccentMode::Preset);
        assert_eq!(p.accent_preset, 0xFF4FA8FF);
        assert_eq!(p.uses_image(), Some(Path::new("/d/fondo.png")));
        assert_eq!((p.blur, p.dim), (40.0, 0.0));
        assert_eq!(p.first_run_done, Some(true));
    }

    #[test]
    fn instalacion_nueva_empieza_en_shard() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path(), || false), UiPrefs::default(), "no ui.json");
        assert_eq!(UiPrefs::default().style, Style::Shard);
        assert_eq!(parse("no es json").style, Style::Shard, "damaged file");
        assert_eq!(parse(r#"{"style":"shard"}"#).style, Style::Shard);
        assert_eq!(parse(r#"{"style":"futuro"}"#).style, Style::Shard);
    }

    #[test]
    fn sin_ui_json_y_con_instancias_o_cuentas_sigue_en_grafito() {
        // An install that skipped the wizard (it already had instances or accounts) and
        // never changed a setting has no ui.json: it was on Grafito.
        let dir = tempfile::tempdir().unwrap();
        let p = load(dir.path(), || true);
        assert_eq!(p.style, Style::Graphite);
        assert_eq!(p.accent, AccentMode::Style);
        // With the file there, what it says wins and the core is not asked.
        save(dir.path(), &UiPrefs::default()).unwrap();
        assert_eq!(load(dir.path(), || unreachable!()).style, Style::Shard);
    }

    #[test]
    fn archivo_con_estilo_grafito_sigue_en_grafito() {
        assert_eq!(parse(r#"{"style":"graphite"}"#).style, Style::Graphite);
    }

    #[test]
    fn archivo_antiguo_sin_estilo_usa_el_acento_del_estilo() {
        let p = parse(r#"{"accent":"auto","background":"image","background_path":"/x.jpg"}"#);
        assert_eq!(p.accent, AccentMode::Style);
        assert!(p.uses_image().is_some());
        assert_eq!(p.style, Style::Graphite, "an old file keeps Grafito");
        assert_eq!(parse("{}").style, Style::Graphite);
        assert_eq!((p.blur, p.dim), (12.0, 0.45));
    }
}
