//! Avisos del núcleo con un tipo estable.
//!
//! El texto de un aviso está en inglés (lo leen agentes y scripts por la CLI
//! y el MCP). La UI no lo muestra: busca el texto en su idioma por `kind` y
//! rellena los marcadores con `params`. Un `kind` es el nombre de su función
//! en `notices!`, que da a la vez el aviso y la entrada de [`KINDS`]; así la
//! lista que usa la prueba de la UI no se desincroniza.
//!
//! En el JSON, `warnings` sigue siendo una lista de textos y `warning_details`
//! (junto a ella) trae `{kind, params, message}` de cada uno; un motivo de
//! omisión o un error de lectura lleva su aviso aparte, en un campo `*_notice`.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

/// Un aviso: tipo estable, valores para el texto de la UI y texto en inglés.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    pub kind: &'static str,
    pub params: BTreeMap<&'static str, String>,
    pub message: String,
}

impl Notice {
    fn new(kind: &'static str, params: &[(&'static str, String)], message: String) -> Self {
        Self {
            kind,
            params: params.iter().cloned().collect(),
            message,
        }
    }
}

impl std::fmt::Display for Notice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Lista de avisos. Se serializa como los dos campos que lleva el JSON
/// (`warnings` y `warning_details`), así que va con `#[serde(flatten)]` en un
/// campo de la estructura que la contiene.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Warnings(Vec<Notice>);

impl Warnings {
    /// Los textos en inglés, en orden.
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

/// Una función por aviso: `nombre(parámetros) => "texto en inglés"`. El texto
/// puede usar los parámetros por su nombre (`{path}`). Genera también
/// [`KINDS`], con cada `kind` y los nombres de sus parámetros.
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

        /// Cada `kind` que el núcleo puede emitir y los nombres de sus
        /// parámetros (la UI tiene un texto por `kind`, con esos marcadores).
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

    // --- Importar desde .minecraft -------------------------------------------
    launcher_profiles_unreadable(error) => "unreadable launcher_profiles.json: {error}";
    launcher_profiles_invalid(error) => "invalid launcher_profiles.json: {error}";
    versions_dir_unreadable(error) => "could not read versions/: {error}";
    version_json_invalid(id, error) => "invalid versions/{id}/{id}.json: {error}";
    section_missing(section) => "{section} does not exist; skipped";

    // --- Importar desde Prism/MultiMC ----------------------------------------
    prism_no_instance_cfg(folder) => "{folder}: no instance.cfg; skipped";
    prism_no_game_dir(folder) => "{folder}: has no .minecraft folder; created empty";

    // --- Importar desde Roxy -------------------------------------------------
    roxy_no_instance_json(folder) => "{folder}: has no instance.json; skipped";
    modrinth_sources_invalid(id, error) =>
        "{id}: invalid .modrinth_sources.json ({error}); content.json is not generated";
    backups_index_invalid(path, error) =>
        "{path}: invalid .backups.json ({error}); rebuilding from the zips";
    backups_index_unreadable(path, error) => "{path}: unreadable .backups.json ({error})";
    copy_mismatch(id, copied_files, copied_bytes, planned_files, planned_bytes) =>
        "{id}: the copy does not match the source ({copied_files} files/{copied_bytes} bytes vs {planned_files}/{planned_bytes})";
    icon_copy_failed(id, error) => "{id}: could not copy the icon: {error}";

    // --- Motivos por los que no se importa una instancia ---------------------
    already_imported(id) => "already imported as {id} (use --force)";
    in_roxy_trash() => "in the Roxy trash (use --include-trash)";
    unknown_loader(loader) => "unknown loader: {loader:?}";
    instance_json_unreadable(error) => "unreadable instance.json: {error}";
    instance_json_invalid(error) => "invalid instance.json: {error}";

    // --- Instalar un modpack -------------------------------------------------
    pack_no_hash(name) => "{name}: the modpack has no hash; could not verify";
    pack_file_no_allowed_url(file) =>
        "{file}: skipped, no download URL is from an allowed server";
    pack_file_gone(file_id, project_id) =>
        "file {file_id} of project {project_id} no longer exists on CurseForge";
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

    /// El JSON conserva `warnings` como lista de textos y añade el detalle.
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
