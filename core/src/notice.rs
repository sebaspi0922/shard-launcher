//! Core notices with a stable type.
//!
//! The text of a notice is in English (agents and scripts read it through the CLI and
//! the MCP). The UI does not show it: it looks up the text in its language by `kind`
//! and fills in the placeholders with `params`. A `kind` is the name of its function
//! in `notices!`, which produces both the notice and the entry in [`KINDS`]; this way
//! the list that the UI test uses does not get out of sync.
//!
//! In the JSON, `warnings` is still a list of strings and `warning_details` (next to
//! it) carries `{kind, params, message}` for each one; a skip reason or a read error
//! carries its notice separately, in a `*_notice` field.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use crate::error::Error;

/// A notice: stable type, values for the UI text and English text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub kind: &'static str,
    pub params: BTreeMap<&'static str, String>,
    pub message: String,
    /// The error behind the notice, for the app to say it in its language. It is not in the JSON.
    #[serde(skip)]
    pub error: Option<Box<ErrorInfo>>,
}

/// What the app needs to say an [`Error`] in its language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorInfo {
    pub kind: &'static str,
    pub cause: Option<&'static str>,
    /// The path or the file it is about; empty if there is none.
    pub place: String,
    /// The text of the system or the library, or the whole error if it has no other; it may be
    /// empty.
    pub detail: String,
}

impl From<&Error> for ErrorInfo {
    fn from(e: &Error) -> Self {
        let (place, detail) = match e {
            Error::Io { path, source } => (path.display().to_string(), source.to_string()),
            Error::Json { context, source } => (context.clone(), source.to_string()),
            Error::InstanceIdCaseConflict { existing, .. } => (existing.clone(), String::new()),
            _ => (String::new(), e.to_string()),
        };
        Self {
            kind: e.kind(),
            cause: e.cause(),
            place,
            detail,
        }
    }
}

impl Notice {
    fn new(kind: &'static str, params: &[(&'static str, String)], message: String) -> Self {
        Self {
            kind,
            params: params.iter().cloned().collect(),
            message,
            error: None,
        }
    }
}

impl std::fmt::Display for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// List of notices. It is serialized as the two fields that the JSON carries
/// (`warnings` and `warning_details`), so it goes with `#[serde(flatten)]` in a field
/// of the struct that contains it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Warnings(Vec<Notice>);

impl Warnings {
    /// The English texts, in order.
    pub fn messages(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|n| n.message.as_str())
    }
}

impl Deref for Warnings {
    type Target = Vec<Notice>;
    fn deref(&self) -> &Vec<Notice> {
        &self.0
    }
}

impl DerefMut for Warnings {
    fn deref_mut(&mut self) -> &mut Vec<Notice> {
        &mut self.0
    }
}

impl IntoIterator for Warnings {
    type Item = Notice;
    type IntoIter = std::vec::IntoIter<Notice>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a Warnings {
    type Item = &'a Notice;
    type IntoIter = std::slice::Iter<'a, Notice>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl Serialize for Warnings {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("warnings", &self.messages().collect::<Vec<_>>())?;
        map.serialize_entry("warning_details", &self.0)?;
        map.end()
    }
}

/// Part of `pack_file_gone`, which is also the error of a pack that needs that file: the app tells it
/// apart from other `invalid_input`.
pub const GONE_FROM_CURSEFORGE: &str = "no longer exists on CurseForge";

/// [`import_failed`] with the error it comes from.
pub fn import_error(e: &Error) -> Notice {
    Notice {
        error: Some(Box::new(e.into())),
        ..import_failed(e)
    }
}

/// One function per notice: `nombre(parameters) => "English text"`. The text can use
/// the parameters by name (`{path}`). It also generates [`KINDS`], with each `kind`
/// and the names of its parameters.
macro_rules! notices {
    ($( $(#[$doc:meta])* $name:ident($($p:ident),*) => $msg:literal; )*) => {
        $(
            $(#[$doc])*
            pub fn $name($($p: impl std::fmt::Display),*) -> Notice {
                $(let $p = $p.to_string();)*
                Notice::new(
                    stringify!($name),
                    &[$((stringify!($p), $p.clone())),*],
                    format!($msg),
                )
            }
        )*

        /// Each `kind` that the core can emit and the names of its parameters (the UI has one
        /// text per `kind`, with those placeholders).
        pub const KINDS: &[(&str, &[&str])] = &[
            $((stringify!($name), &[$(stringify!($p)),*])),*
        ];
    };
}

notices! {
    // --- Importar: recorrido de carpetas -------------------------------------
    symlink_skipped(path) => "symbolic link, skipped: {path}";
    broken_symlink_skipped(path, target) => "broken symbolic link, skipped: {path} -> {target}";
    symlink_outside_skipped(path, target) =>
        "symbolic link outside the instance, skipped: {path} -> {target}";
    invalid_name_skipped(path) => "invalid name, skipped: {path}";
    unreadable_skipped(path) => "cannot read {path}: not imported";

    // --- Import from .minecraft -------------------------------------------
    launcher_profiles_unreadable(error) => "unreadable launcher_profiles.json: {error}";
    launcher_profiles_invalid(error) => "invalid launcher_profiles.json: {error}";
    versions_dir_unreadable(error) => "could not read versions/: {error}";
    version_json_invalid(id, error) => "invalid versions/{id}/{id}.json: {error}";
    section_missing(section) => "{section} does not exist; skipped";
    profile_game_dir_missing(profile, path) =>
        "{profile}: its game folder {path} does not exist; copying from .minecraft";

    // --- Import from Prism/MultiMC ----------------------------------------
    prism_no_instance_cfg(folder) => "{folder}: no instance.cfg; skipped";
    prism_no_game_dir(folder) => "{folder}: has no .minecraft folder; created empty";
    atlauncher_no_instance_json(folder) => "{folder}: no instance.json; skipped";

    // --- Import from CurseForge and Modrinth App --------------------------
    curseforge_no_instance_json(folder) => "{folder}: no minecraftinstance.json; skipped";
    modrinth_app_unlisted(folder) =>
        "{folder}: Modrinth App does not have it among its instances; skipped";
    launch_commands_left_out(name) =>
        "{name}: its environment variables and launch commands are not imported";

    // --- Import from Roxy -------------------------------------------------
    roxy_no_instance_json(folder) => "{folder}: has no instance.json; skipped";
    modrinth_sources_invalid(id, error) =>
        "{id}: invalid .modrinth_sources.json ({error}); content.json is not generated";
    backups_index_invalid(path, error) =>
        "{path}: invalid .backups.json ({error}); rebuilding from the zips";
    backups_index_unreadable(path, error) => "{path}: unreadable .backups.json ({error})";
    copy_mismatch(id, copied_files, copied_bytes, planned_files, planned_bytes) =>
        "{id}: the copy does not match the source ({copied_files} files/{copied_bytes} bytes vs {planned_files}/{planned_bytes})";
    icon_copy_failed(id, error) => "{id}: could not copy the icon: {error}";

    // --- Reasons why an instance is not imported ---------------------
    import_failed(error) => "could not be imported: {error}";
    already_imported(id) => "already imported as {id} (use --force)";
    in_roxy_trash() => "in the Roxy trash (use --include-trash)";
    unknown_loader(loader) => "unknown loader: {loader:?}";
    instance_json_unreadable(error) => "unreadable instance.json: {error}";
    instance_json_invalid(error) => "invalid instance.json: {error}";
    instance_file_unreadable(file, error) => "unreadable {file}: {error}";
    instance_file_invalid(file, error) => "invalid {file}: {error}";
    instance_file_missing(file) => "{file} is missing";
    instance_folder_missing(path) => "its folder {path} does not exist";
    instance_not_finished(launcher) =>
        "not fully installed: finish it in {launcher} and import it again";
    instance_quarantined(launcher) => "{launcher} blocked it for being unsafe";
    instance_no_minecraft(file) => "{file} has no Minecraft version";

    // --- Instalar un modpack -------------------------------------------------
    pack_no_hash(name) => "{name}: the modpack has no hash; could not verify";
    pack_file_no_allowed_url(file) =>
        "{file}: skipped, no download URL is from an allowed server";
    pack_file_gone(file_id, project_id) =>
        "file {file_id} of project {project_id} {GONE_FROM_CURSEFORGE}";
    pack_file_missing(title) => "{title}: no file";
    pack_kind_no_folder(title) => "{title}: content type without its own folder; skipped";
    pack_file_origin_rejected(file, source, host) =>
        "{file}: skipped, the download is not over https from a {source} server ({host})";
    pack_file_fallback_url(file) =>
        "{file}: no official URL; using the CDN one, which may fail";
    pack_file_no_hash(file) => "{file}: the API gives no hash; could not verify";

    // --- Motores de Bedrock --------------------------------------------------
    bedrock_version_untested(engine, tested, found) =>
        "Shard was tested with {engine} {tested} and you have {found}: if something does not open, report it.";
    store_package_broken(name) =>
        "{name} is registered in Windows but its files are missing. Reinstall it from the Microsoft Store.";
    store_packages_broken() =>
        "Minecraft and Minecraft Preview are registered in Windows but their files are missing. \
         Reinstall them from the Microsoft Store.";

    // --- Mundos --------------------------------------------------------------
    level_dat_unreadable(detail) => "{detail}";
    level_dat_invalid(detail) => "{detail}";
    level_dat_no_data() => "level.dat has no Data compound";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_aviso_lleva_kind_parametros_y_texto() {
        let n = broken_symlink_skipped("a/b", "../x");
        assert_eq!(n.kind, "broken_symlink_skipped");
        assert_eq!(n.params["path"], "a/b");
        assert_eq!(n.params["target"], "../x");
        assert_eq!(n.message, "broken symbolic link, skipped: a/b -> ../x");
        assert_eq!(n.to_string(), n.message);
    }

    #[test]
    fn un_aviso_sin_parametros() {
        let n = in_roxy_trash();
        assert!(n.params.is_empty());
        assert_eq!(n.kind, "in_roxy_trash");
    }

    #[test]
    fn kinds_lista_los_parametros_de_cada_aviso() {
        let (_, params) = KINDS
            .iter()
            .find(|(k, _)| *k == "version_json_invalid")
            .unwrap();
        assert_eq!(*params, ["id", "error"]);
        let mut kinds: Vec<_> = KINDS.iter().map(|(k, _)| *k).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(kinds.len(), KINDS.len(), "un kind repetido");
    }

    /// The error behind it is only for the app: the JSON stays the same.
    #[test]
    fn the_error_is_not_in_the_json() {
        let source = std::io::ErrorKind::PermissionDenied.into();
        let n = import_error(&Error::io("/r/a.jar", source));
        assert_eq!(n.error.as_ref().unwrap().place, "/r/a.jar");
        let why = "no permission to read or write /r/a.jar: check its permissions";
        assert_eq!(
            serde_json::to_value(&n).unwrap(),
            serde_json::json!({
                "kind": "import_failed",
                "params": { "error": why },
                "message": format!("could not be imported: {why}"),
            })
        );
    }

    /// The JSON keeps `warnings` as a list of strings and adds the detail.
    #[test]
    fn el_json_conserva_warnings_y_anade_el_detalle() {
        #[derive(Serialize)]
        struct Salida {
            x: u8,
            #[serde(flatten)]
            warnings: Warnings,
        }
        let mut w = Warnings::default();
        w.push(symlink_skipped("mods/a"));
        let v = serde_json::to_value(Salida { x: 1, warnings: w }).unwrap();
        assert_eq!(v["x"], 1);
        assert_eq!(
            v["warnings"],
            serde_json::json!(["symbolic link, skipped: mods/a"])
        );
        assert_eq!(v["warning_details"][0]["kind"], "symlink_skipped");
        assert_eq!(v["warning_details"][0]["params"]["path"], "mods/a");
    }
}
