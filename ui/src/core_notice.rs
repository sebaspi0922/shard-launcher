//! Core notices (`lcore::notice`) in the UI's language: each notice's `kind` decides the
//! ARB key and its `params` fill in the placeholders. A `kind` without a key (a new one
//! from the core that the UI does not know yet) shows the notice's own English text.

use lcore::notice::Notice;

use crate::{errors, i18n};

/// ARB key of a `kind`, if the UI knows it.
pub fn key(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "symlink_skipped" => "noticeSymlinkSkipped",
        "broken_symlink_skipped" => "noticeBrokenSymlinkSkipped",
        "symlink_outside_skipped" => "noticeSymlinkOutsideSkipped",
        "invalid_name_skipped" => "noticeInvalidNameSkipped",
        "unreadable_skipped" => "noticeUnreadableSkipped",
        "import_failed" => "noticeImportFailed",
        "launcher_profiles_unreadable" => "noticeLauncherProfilesUnreadable",
        "launcher_profiles_invalid" => "noticeLauncherProfilesInvalid",
        "versions_dir_unreadable" => "noticeVersionsDirUnreadable",
        "version_json_invalid" => "noticeVersionJsonInvalid",
        "section_missing" => "noticeSectionMissing",
        "profile_game_dir_missing" => "noticeProfileGameDirMissing",
        "prism_no_instance_cfg" => "noticePrismNoInstanceCfg",
        "prism_no_game_dir" => "noticePrismNoGameDir",
        "atlauncher_no_instance_json" => "noticeAtlauncherNoInstanceJson",
        "curseforge_no_instance_json" => "noticeCurseforgeNoInstanceJson",
        "modrinth_app_unlisted" => "noticeModrinthAppUnlisted",
        "launch_commands_left_out" => "noticeLaunchCommandsLeftOut",
        "roxy_no_instance_json" => "noticeRoxyNoInstanceJson",
        "modrinth_sources_invalid" => "noticeModrinthSourcesInvalid",
        "backups_index_invalid" => "noticeBackupsIndexInvalid",
        "backups_index_unreadable" => "noticeBackupsIndexUnreadable",
        "copy_mismatch" => "noticeCopyMismatch",
        "icon_copy_failed" => "noticeIconCopyFailed",
        "already_imported" => "noticeAlreadyImported",
        "in_roxy_trash" => "noticeInRoxyTrash",
        "unknown_loader" => "noticeUnknownLoader",
        "instance_json_unreadable" => "noticeInstanceJsonUnreadable",
        "instance_json_invalid" => "noticeInstanceJsonInvalid",
        "instance_file_unreadable" => "noticeInstanceFileUnreadable",
        "instance_file_invalid" => "noticeInstanceFileInvalid",
        "instance_file_missing" => "noticeInstanceFileMissing",
        "instance_folder_missing" => "noticeInstanceFolderMissing",
        "instance_not_finished" => "noticeInstanceNotFinished",
        "instance_quarantined" => "noticeInstanceQuarantined",
        "instance_no_minecraft" => "noticeInstanceNoMinecraft",
        "pack_no_hash" => "noticePackNoHash",
        "pack_file_no_allowed_url" => "noticePackFileNoAllowedUrl",
        "pack_file_gone" => "noticePackFileGone",
        "pack_file_missing" => "noticePackFileMissing",
        "pack_kind_no_folder" => "noticePackKindNoFolder",
        "pack_file_origin_rejected" => "noticePackFileOriginRejected",
        "pack_file_fallback_url" => "noticePackFileFallbackUrl",
        "pack_file_no_hash" => "noticePackFileNoHash",
        "bedrock_version_untested" => "noticeBedrockVersionUntested",
        "store_package_broken" => "noticeStorePackageBroken",
        "store_packages_broken" => "noticeStorePackagesBroken",
        "level_dat_unreadable" => "noticeLevelDatUnreadable",
        "level_dat_invalid" => "noticeLevelDatInvalid",
        "level_dat_no_data" => "noticeLevelDatNoData",
        _ => return None,
    })
}

/// Text of the notice in `lang`.
pub fn text(lang: &str, notice: &Notice) -> String {
    match (key(notice.kind), &notice.error) {
        (Some(key), Some(e)) => {
            let mut said = notice.clone();
            said.params.insert("error", errors::of_notice(lang, e));
            fill(i18n::text(lang, key), &said)
        }
        (Some(key), None) => fill(i18n::text(lang, key), notice),
        (None, _) => notice.message.clone(),
    }
}

/// Fills in the placeholders in a single pass over the template: a value that carries
/// `{otro}` (a path, a name) stays as it is.
fn fill(text: String, notice: &Notice) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let tail = &rest[open..];
        let value = tail
            .find('}')
            .and_then(|close| notice.params.get(&tail[1..close]).map(|v| (close, v)));
        match value {
            Some((close, v)) => {
                out.push_str(v);
                rest = &tail[close + 1..];
            }
            None => {
                out.push('{');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn aviso(kind: &'static str, params: &[(&'static str, &str)], message: &str) -> Notice {
        Notice {
            kind,
            params: params
                .iter()
                .map(|(k, v)| (*k, (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
            message: message.to_owned(),
            error: None,
        }
    }

    #[test]
    fn todo_kind_del_nucleo_tiene_texto_en_los_dos_arb() {
        assert!(
            lcore::notice::KINDS.len() > 20,
            "{}",
            lcore::notice::KINDS.len()
        );
        let mut errs = Vec::new();
        for (kind, params) in lcore::notice::KINDS {
            let Some(key) = key(kind) else {
                errs.push(format!("«{kind}» no tiene clave en core_notice::key"));
                continue;
            };
            let sample: Vec<(&'static str, String)> =
                params.iter().map(|p| (*p, format!("<{p}>"))).collect();
            for lang in i18n::LANGS {
                let msg = i18n::text(lang, key);
                if msg == key {
                    errs.push(format!("«{kind}»: falta «{key}» en app_{lang}.arb"));
                    continue;
                }
                // Every placeholder in the text is a parameter of the notice, and it is filled in.
                let marcadores = crate::arb::firma(&msg).unwrap().args;
                for m in marcadores.iter().filter(|m| !params.contains(&m.as_str())) {
                    errs.push(format!(
                        "«{key}» en app_{lang}.arb usa {{{m}}}, que «{kind}» no lleva"
                    ));
                }
                let n = Notice {
                    kind,
                    params: sample.iter().cloned().collect(),
                    message: String::new(),
                    error: None,
                };
                let shown = text(lang, &n);
                if shown.contains('{') {
                    errs.push(format!(
                        "«{kind}» en {lang} deja un marcador sin rellenar: {shown}"
                    ));
                }
            }
        }
        assert!(errs.is_empty(), "{}", errs.join("\n"));
    }

    #[test]
    fn un_aviso_sale_en_el_idioma_de_la_interfaz() {
        let n = aviso(
            "symlink_skipped",
            &[("path", "mods/a")],
            "symbolic link, skipped: mods/a",
        );
        assert_eq!(text("es", &n), "Enlace simbólico omitido: mods/a");
        assert_eq!(text("en", &n), "Symbolic link skipped: mods/a");
    }

    /// Why an instance did not come in is whole in the app's language, with the path; only what the
    /// system says may be in another one.
    #[test]
    fn a_failed_import_is_said_in_the_language_of_the_app() {
        use std::io::{Error as Io, ErrorKind as K};
        let said = |lang, source: Io| {
            let path = "/r/{error}/a.jar".into();
            let e = lcore::Error::Io { path, source };
            text(lang, &lcore::notice::import_error(&e))
        };
        assert_eq!(
            said("es", K::PermissionDenied.into()),
            "No se pudo importar: Shard no tiene permiso para leer o escribir un archivo o una carpeta. Revisa sus permisos. (/r/{error}/a.jar)"
        );
        assert_eq!(
            said("en", K::PermissionDenied.into()),
            "Could not be imported: Shard doesn’t have permission to read or write a file or folder. Check its permissions. (/r/{error}/a.jar)"
        );
        // What the app's text does not tell, the system does.
        assert_eq!(
            said("es", Io::other("device failure")),
            "No se pudo importar: No se pudo leer o escribir en el disco. (/r/{error}/a.jar: device failure)"
        );
        assert_eq!(
            said("es", Io::new(K::FileTooLarge, "File too large")),
            "No se pudo importar: No se pudo leer o escribir en el disco. (/r/{error}/a.jar: File too large)"
        );
        let e = lcore::Error::InvalidInput("no version".into());
        assert_eq!(
            text("es", &lcore::notice::import_error(&e)),
            "No se pudo importar: Hay un dato que no es válido. (no version)"
        );
    }

    /// A value that looks like a placeholder is not substituted again (before, `{target}`
    /// inside `path` was replaced with the value of `target`).
    #[test]
    fn un_valor_con_llaves_se_deja_tal_cual() {
        let n = aviso(
            "broken_symlink_skipped",
            &[("path", "mods/{target}"), ("target", "../x")],
            "",
        );
        assert_eq!(
            text("es", &n),
            "Enlace simbólico roto, omitido: mods/{target} → ../x"
        );
        let uno = aviso("k", &[("a", "1")], "");
        assert_eq!(fill("{a}{b} {c {a}".into(), &uno), "1{b} {c 1");
    }

    #[test]
    fn un_kind_desconocido_enseña_el_texto_en_ingles() {
        let n = aviso("inventado", &[], "something odd happened");
        assert_eq!(key("inventado"), None);
        assert_eq!(text("es", &n), "something odd happened");
        assert_eq!(text("en", &n), "something odd happened");
    }

    #[test]
    fn un_aviso_sin_parametros() {
        let n = aviso(
            "in_roxy_trash",
            &[],
            "in the Roxy trash (use --include-trash)",
        );
        assert_eq!(text("es", &n), "Está en la papelera de Roxy");
        assert_eq!(text("en", &n), "In the Roxy trash");
    }
}
