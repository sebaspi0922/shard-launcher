//! Arreglos que Doctor puede proponer y aplicar sobre una instancia.

use std::path::Component;

use serde::{Deserialize, Serialize};

use crate::backup::BackupEntry;
use crate::content::{Content, disabled_path};
use crate::launcher::Core;
use crate::paths::{safe_join, single_segment};
use crate::{Error, Result};

/// Archivos de la raíz del juego que se pueden borrar para que se regeneren.
const REGENERABLE_FILES: [&str; 4] = [
    "options.txt",
    "servers.dat",
    "optionsof.txt",
    "optionsshaders.txt",
];

/// Mínimo de memoria que acepta `SetMemory`.
const MIN_MEMORY_MB: u32 = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FixAction {
    /// Renombra `mods/<file_name>` a `<file_name>.disabled`.
    DisableMod {
        file_name: String,
    },
    SetMemory {
        mb: u32,
    },
    InstallJava {
        major: u32,
    },
    RemoveJvmArg {
        arg: String,
    },
    ClearJvmArgs,
    /// Borra un archivo regenerable del directorio del juego.
    DeleteInstanceFile {
        relative_path: String,
    },
    ReinstallLoader,
    /// Borra `saves/*/session.lock`.
    ClearWorldLocks,
    /// Añade un resource pack de `resourcepacks/` a los activos de `options.txt`.
    SelectResourcePack {
        file: String,
    },
    /// Elige otro shader (Iris u OptiFine).
    SetShaderPack {
        file: String,
    },
    /// Instala de Modrinth el mod que falta (por su id de mod).
    InstallDependency {
        mod_id: String,
    },
    /// Cambia un mod por la versión de Modrinth más nueva que encaje con el
    /// resto de mods y con la instancia (puede ser más vieja que la actual).
    UpdateMod {
        mod_id: String,
        /// Archivo en `mods/`, si se sabe cuál es.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_name: Option<String>,
    },
}

impl FixAction {
    /// Descripción corta para mostrar al usuario antes de aplicar el arreglo.
    pub fn describe(&self) -> String {
        match self {
            FixAction::DisableMod { file_name } => format!("Disable the mod {file_name}"),
            FixAction::SetMemory { mb } => format!("Allocate {mb} MB of memory"),
            FixAction::InstallJava { major } => format!("Install Java {major}"),
            FixAction::RemoveJvmArg { arg } => format!("Remove the JVM argument {arg}"),
            FixAction::ClearJvmArgs => "Clear the custom JVM arguments".into(),
            FixAction::DeleteInstanceFile { relative_path } => {
                format!("Delete {relative_path} (regenerated on launch)")
            }
            FixAction::ReinstallLoader => "Reinstall the loader".into(),
            FixAction::ClearWorldLocks => "Delete the world locks (session.lock)".into(),
            FixAction::InstallDependency { mod_id } => {
                format!("Install {mod_id} from Modrinth")
            }
            FixAction::SelectResourcePack { file } => format!("Enable the resource pack {file}"),
            FixAction::SetShaderPack { file } => format!("Select the shader {file}"),
            FixAction::UpdateMod { mod_id, file_name } => format!(
                "Replace {} with a compatible Modrinth version",
                file_name.as_deref().unwrap_or(mod_id)
            ),
        }
    }
}

/// Comprueba que `relative_path` sea un archivo que Doctor puede borrar y
/// devuelve sus componentes normalizados. Rechaza `..`, rutas absolutas,
/// prefijos de Windows y `\\`: descartarlos haría que la ruta apuntara a
/// otro archivo distinto del que se pidió.
fn allowed_instance_file(relative_path: &str) -> Result<Vec<String>> {
    let mut comps = Vec::new();
    let mut valid = !relative_path.contains('\\');
    for c in std::path::Path::new(relative_path).components() {
        match c {
            Component::Normal(c) => comps.push(c.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => valid = false,
        }
    }
    let allowed = valid
        && match comps.as_slice() {
            [one] => REGENERABLE_FILES.contains(&one.as_str()),
            [first, _, ..] => first == "config",
            [] => false,
        };
    if allowed {
        Ok(comps)
    } else {
        Err(Error::InvalidPath(format!(
            "Doctor cannot delete {relative_path:?}: only {} or paths inside config/",
            REGENERABLE_FILES.join(", ")
        )))
    }
}

/// Resuelve los enlaces simbólicos de la carpeta que contiene `path` y
/// comprueba que siga dentro de `game_dir`: si `config/` fuera un enlace a otra
/// parte, se borraría fuera de la instancia. Devuelve la ruta con la carpeta ya
/// resuelta; el último componente no se resuelve (si es un enlace, se borra el
/// enlace, no a lo que apunta).
async fn inside_game_dir(
    game_dir: &std::path::Path,
    path: &std::path::Path,
    relative_path: &str,
) -> Result<std::path::PathBuf> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(Error::InvalidPath(format!(
            "unsafe path: {relative_path:?}"
        )));
    };
    let canon = |p: std::path::PathBuf| async move {
        match tokio::fs::canonicalize(&p).await {
            Ok(c) => Ok(c),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::InvalidInput(
                format!("{relative_path} does not exist"),
            )),
            Err(e) => Err(Error::io(&p, e)),
        }
    };
    let root = canon(game_dir.to_path_buf()).await?;
    let parent = canon(parent.to_path_buf()).await?;
    if !parent.starts_with(&root) {
        return Err(Error::InvalidPath(format!(
            "Doctor cannot delete {relative_path:?}: it is outside the instance"
        )));
    }
    Ok(parent.join(name))
}

/// El backup de un arreglo que toca archivos del juego. Se hace con
/// `before_touching`, justo antes de la primera modificación y con los datos
/// del arreglo ya validados: uno inválido o que no cambia nada no deja copias.
struct PreBackup<'a> {
    content: &'a Content,
    instance_id: &'a str,
    made: &'a mut Option<BackupEntry>,
    /// Este arreglo ha hecho el backup (no venía hecho).
    created: bool,
}

impl PreBackup<'_> {
    /// Hace el backup si aún no hay uno; falla (sin que se haya tocado nada)
    /// si no se puede, p. ej. con el juego abierto. Si ya venía hecho, solo
    /// comprueba que el juego siga cerrado.
    async fn before_touching(&mut self) -> Result<()> {
        let hecho = self.made.is_some();
        self.content
            .backup_once(self.instance_id, "antes del doctor", self.made)
            .await?;
        self.created |= !hecho;
        Ok(())
    }
}

impl Core {
    /// Aplica un arreglo y devuelve un mensaje para el usuario.
    pub async fn apply_fix(&self, instance_id: &str, fix: &FixAction) -> Result<String> {
        self.apply_fix_with_backup(instance_id, fix, &mut None)
            .await
    }

    /// Como [`Core::apply_fix`], pero el backup que hacen los arreglos que tocan
    /// archivos («antes del doctor», justo antes del primer cambio y ya
    /// validado el arreglo) queda en `backup` aunque el arreglo falle después,
    /// para poder decir cómo volver atrás. Si `backup` ya trae uno (el autofix
    /// hace uno para todos), se usa ese y no se hace otro. Falla sin tocar nada
    /// si no se puede respaldar, p. ej. con el juego abierto. Los arreglos de
    /// ajustes no hacen backup. Si lo hace este arreglo, el mensaje dice su id.
    pub async fn apply_fix_with_backup(
        &self,
        instance_id: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        self.apply_fix_with(&self.content(), instance_id, fix, backup)
            .await
    }

    /// `apply_fix_with_backup` con el `Content` que baja los archivos (los tests
    /// lo apuntan a un servidor simulado).
    pub(crate) async fn apply_fix_with(
        &self,
        content: &Content,
        instance_id: &str,
        fix: &FixAction,
        backup: &mut Option<BackupEntry>,
    ) -> Result<String> {
        let mut pre = PreBackup {
            content,
            instance_id,
            made: backup,
            created: false,
        };
        let msg = self.apply_fix_inner(&mut pre, instance_id, fix).await?;
        Ok(match (pre.created, pre.made.as_ref()) {
            (true, Some(b)) => format!("{msg} Previous backup: {} (shard backup restore).", b.id),
            _ => msg,
        })
    }

    async fn apply_fix_inner(
        &self,
        pre: &mut PreBackup<'_>,
        instance_id: &str,
        fix: &FixAction,
    ) -> Result<String> {
        let instance = self.get_instance(instance_id).await?;
        let game_dir = self.instance_game_dir(instance_id)?;
        match fix {
            FixAction::DisableMod { file_name } => {
                let name = single_segment(file_name)?;
                if name.to_ascii_lowercase().ends_with(".disabled") {
                    return Err(Error::InvalidInput(format!("{name} is already disabled")));
                }
                let from = game_dir.join("mods").join(name);
                if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
                    return Err(Error::InvalidInput(format!(
                        "mod {name} does not exist in this instance"
                    )));
                }
                let to = disabled_path(&from);
                if tokio::fs::try_exists(&to).await.unwrap_or(false) {
                    return Err(Error::InvalidInput(format!(
                        "{name}.disabled already exists"
                    )));
                }
                pre.before_touching().await?;
                tokio::fs::rename(&from, &to)
                    .await
                    .map_err(|e| Error::io(&from, e))?;
                Ok(format!(
                    "Mod {name} disabled; you can re-enable it by removing '.disabled'."
                ))
            }
            FixAction::SetMemory { mb } => {
                if *mb < MIN_MEMORY_MB {
                    return Err(Error::InvalidInput(format!(
                        "the minimum memory is {MIN_MEMORY_MB} MB"
                    )));
                }
                let mb = *mb;
                self.update_instance(instance_id, |i| i.java.memory_mb = Some(mb))
                    .await?;
                Ok(format!("Memory allocated to this instance: {mb} MB."))
            }
            FixAction::RemoveJvmArg { arg } => {
                let mut args = match &instance.java.jvm_args {
                    Some(a) => a.clone(),
                    None => self.settings().await.default_jvm_args,
                };
                let before = args.len();
                args.retain(|a| a != arg);
                if args.len() == before {
                    return Err(Error::InvalidInput(format!(
                        "the argument {arg:?} is not in the JVM arguments of this instance"
                    )));
                }
                // Si venían de los ajustes globales, la instancia pasa a tener su propia lista.
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(args))
                    .await?;
                Ok(format!(
                    "Removed {arg:?} from the JVM arguments of this instance."
                ))
            }
            FixAction::ClearJvmArgs => {
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(Vec::new()))
                    .await?;
                Ok("Cleared the custom JVM arguments of this instance.".into())
            }
            FixAction::DeleteInstanceFile { relative_path } => {
                let comps = allowed_instance_file(relative_path)?;
                let path = safe_join(&game_dir, &comps.join("/"))?;
                let path = inside_game_dir(&game_dir, &path, relative_path).await?;
                let meta = match tokio::fs::symlink_metadata(&path).await {
                    Ok(m) => m,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(Error::InvalidInput(format!(
                            "{relative_path} does not exist"
                        )));
                    }
                    Err(e) => return Err(Error::io(&path, e)),
                };
                pre.before_touching().await?;
                if meta.is_dir() {
                    tokio::fs::remove_dir_all(&path).await
                } else {
                    tokio::fs::remove_file(&path).await
                }
                .map_err(|e| Error::io(&path, e))?;
                Ok(format!(
                    "Deleted {relative_path}; the game will regenerate it on launch."
                ))
            }
            FixAction::ClearWorldLocks => {
                // Sin session.lock, Minecraft aborta el guardado del mundo abierto.
                self.ensure_instance_stopped(instance_id).await?;
                let saves = game_dir.join("saves");
                let mut entries = match tokio::fs::read_dir(&saves).await {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Ok("There are no worlds; no locks to delete.".into());
                    }
                    Err(e) => return Err(Error::io(&saves, e)),
                };
                let mut removed = 0usize;
                while let Some(entry) = entries
                    .next_entry()
                    .await
                    .map_err(|e| Error::io(&saves, e))?
                {
                    let Ok(kind) = entry.file_type().await else {
                        continue;
                    };
                    if !kind.is_dir() {
                        continue;
                    }
                    let lock = entry.path().join("session.lock");
                    match tokio::fs::remove_file(&lock).await {
                        Ok(()) => removed += 1,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(Error::io(&lock, e)),
                    }
                }
                Ok(format!("Deleted {removed} world lock file(s)."))
            }
            FixAction::InstallJava { major } => {
                let java = self.ensure_java(*major).await?;
                Ok(format!(
                    "Java {} ready at {}.",
                    java.major,
                    java.path.display()
                ))
            }
            FixAction::SelectResourcePack { file } => {
                let name = single_segment(file)?;
                if !tokio::fs::try_exists(game_dir.join("resourcepacks").join(name))
                    .await
                    .unwrap_or(false)
                {
                    return Err(Error::InvalidInput(format!(
                        "resourcepacks/{name} does not exist"
                    )));
                }
                let path = game_dir.join("options.txt");
                let text = tokio::fs::read_to_string(&path)
                    .await
                    .map_err(|e| Error::io(&path, e))?;
                let entry = format!("file/{name}");
                let mut found = false;
                let mut changes = false;
                let mut lines: Vec<String> = Vec::new();
                for line in text.lines() {
                    if let Some(list) = line.strip_prefix("resourcePacks:") {
                        found = true;
                        let mut packs: Vec<String> = serde_json::from_str(list).unwrap_or_default();
                        if !packs.contains(&entry) {
                            packs.push(entry.clone());
                            changes = true;
                        }
                        lines.push(format!(
                            "resourcePacks:{}",
                            serde_json::to_string(&packs).unwrap_or_default()
                        ));
                    } else {
                        lines.push(line.to_owned());
                    }
                }
                if !found {
                    lines.push(format!(
                        "resourcePacks:{}",
                        serde_json::to_string(&["vanilla", entry.as_str()]).unwrap_or_default()
                    ));
                }
                // Ya activado (un diagnóstico viejo): no hay nada que respaldar.
                if changes || !found {
                    pre.before_touching().await?;
                    crate::fsutil::write_atomic(&path, (lines.join("\n") + "\n").as_bytes())
                        .await?;
                }
                Ok(format!("Resource pack {name} enabled in options.txt."))
            }
            FixAction::SetShaderPack { file } => {
                let name = single_segment(file)?;
                if !tokio::fs::try_exists(game_dir.join("shaderpacks").join(name))
                    .await
                    .unwrap_or(false)
                {
                    return Err(Error::InvalidInput(format!(
                        "shaderpacks/{name} does not exist"
                    )));
                }
                let mut changed = Vec::new();
                for rel in ["config/iris.properties", "optionsshaders.txt"] {
                    let path = game_dir.join(rel);
                    let Ok(text) = tokio::fs::read_to_string(&path).await else {
                        continue;
                    };
                    if !text.lines().any(|l| l.trim().starts_with("shaderPack=")) {
                        continue;
                    }
                    let escaped = name
                        .replace('\\', "\\\\")
                        .replace(':', "\\:")
                        .replace('=', "\\=");
                    let wanted = format!("shaderPack={escaped}");
                    // Ya elegido (un diagnóstico viejo): no hay nada que respaldar.
                    if text
                        .lines()
                        .filter(|l| l.trim().starts_with("shaderPack="))
                        .any(|l| l.trim() != wanted)
                    {
                        let new: Vec<String> = text
                            .lines()
                            .map(|l| {
                                if l.trim().starts_with("shaderPack=") {
                                    wanted.clone()
                                } else {
                                    l.to_owned()
                                }
                            })
                            .collect();
                        pre.before_touching().await?;
                        crate::fsutil::write_atomic(&path, (new.join("\n") + "\n").as_bytes())
                            .await?;
                    }
                    changed.push(rel);
                }
                if changed.is_empty() {
                    return Err(Error::InvalidInput(
                        "there is no shader configuration (config/iris.properties or optionsshaders.txt)".into(),
                    ));
                }
                Ok(format!(
                    "Shader {name} selected in {}.",
                    changed.join(" and ")
                ))
            }
            FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. } => {
                // Con el juego abierto no vale la pena ni consultar la red.
                self.ensure_instance_stopped(instance_id).await?;
                let hecho = pre.made.is_some();
                let msg = pre
                    .content
                    .apply_content_fix_with_backup(instance_id, fix, &mut *pre.made)
                    .await;
                pre.created = !hecho && pre.made.is_some();
                msg
            }
            FixAction::ReinstallLoader => {
                // Borrar el loader que el juego tiene cargado lo rompe en marcha.
                self.ensure_instance_stopped(instance_id).await?;
                let removed = match self.installed_loader_id(&instance.game).await {
                    Some(id) => {
                        let dir = self
                            .paths()
                            .versions_dir()
                            .join(crate::paths::single_segment(&id)?);
                        match tokio::fs::remove_dir_all(&dir).await {
                            Ok(()) => true,
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                            Err(e) => return Err(Error::io(&dir, e)),
                        }
                    }
                    None => false,
                };
                Ok(if removed {
                    format!(
                        "Deleted the loader installation of '{}'; it will be reinstalled on launch. Mods, worlds and settings are untouched.",
                        instance.name
                    )
                } else {
                    format!(
                        "There was no loader installation to delete for '{}'; it will be checked on launch.",
                        instance.name
                    )
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowed_instance_file_rechaza_componentes_raros() {
        assert!(allowed_instance_file("options.txt").is_ok());
        assert!(allowed_instance_file("./config/foo/bar.toml").is_ok());
        for bad in [
            "../options.txt",
            "config/../options.txt",
            "config/../../options.txt",
            "/options.txt",
            "/config/x",
            "config/..",
            "C:\\options.txt",
            "C:options.txt",
            "\\\\servidor\\c\\config\\x",
            "config\\x",
        ] {
            assert!(allowed_instance_file(bad).is_err(), "{bad:?}");
        }
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use std::path::Path;

    use super::*;
    use crate::paths::is_plain_relative;
    use crate::proptest_util::{config, tricky_path};

    /// Rutas hechas de los trozos que Doctor sí acepta y de los que no.
    fn ruta_rara() -> impl Strategy<Value = String> {
        let trozo = prop_oneof![
            3 => Just("config".to_owned()),
            3 => prop::sample::select(&REGENERABLE_FILES[..]).prop_map(str::to_owned),
            3 => Just("..".to_owned()),
            1 => Just(".".to_owned()),
            1 => Just(String::new()),
            1 => Just("C:".to_owned()),
            1 => Just("\\".to_owned()),
            2 => "[a-z]{1,4}",
        ];
        (
            prop::sample::select(&["", "/", "./", "//", "C:/", "\\"][..]),
            prop::collection::vec(trozo, 0..5),
        )
            .prop_map(|(prefijo, trozos)| format!("{prefijo}{}", trozos.join("/")))
    }

    /// Rutas casi buenas: un archivo que Doctor sí puede borrar con un detalle
    /// que la deja igual de válida (`./`, `//`, un `.` suelto) o la invalida
    /// (`C:`, `..`, vacío, `\`). Así la rama «aceptada» se ejercita de verdad.
    fn ruta_casi_valida() -> impl Strategy<Value = String> {
        let detalle = prop_oneof![
            3 => Just(".".to_owned()),
            3 => Just("C:".to_owned()),
            1 => Just("c:..".to_owned()),
            1 => Just("..".to_owned()),
            1 => Just(String::new()),
            1 => Just("a\\b".to_owned()),
        ];
        (
            ruta_valida(),
            prop::option::of((0usize..5, detalle)),
            prop::sample::select(&["", "./", ".//"][..]),
            prop::sample::select(&["/", "//", "/./"][..]),
        )
            .prop_map(|(mut comps, extra, prefijo, sep)| {
                if let Some((donde, d)) = extra {
                    let donde = donde.min(comps.len());
                    comps.insert(donde, d);
                }
                format!("{prefijo}{}", comps.join(sep))
            })
    }

    /// Un archivo que Doctor sí puede borrar, como lista de componentes.
    fn ruta_valida() -> impl Strategy<Value = Vec<String>> {
        prop_oneof![
            prop::sample::select(&REGENERABLE_FILES[..]).prop_map(|f| vec![f.to_owned()]),
            prop::collection::vec("[a-z]{1,5}", 1..4).prop_map(|resto| {
                let mut v = vec!["config".to_owned()];
                v.extend(resto);
                v
            }),
        ]
    }

    proptest! {
        #![proptest_config(config(1024))]

        /// Lo que se acepta es exactamente lo que se pidió, sin descartar nada
        /// (`..`, la raíz, `\`): si se descartara, la ruta apuntaría a otro archivo.
        #[test]
        fn solo_acepta_la_ruta_pedida(
            s in prop_oneof![
                2 => ruta_rara(),
                1 => tricky_path(),
                1 => "\\PC{0,30}",
                4 => ruta_casi_valida(),
            ],
        ) {
            if let Ok(comps) = allowed_instance_file(&s) {
                prop_assert!(!s.contains('\\'), "{s:?}");
                prop_assert!(!s.starts_with('/'), "{s:?}");
                let pedido: Vec<&str> =
                    s.split('/').filter(|c| !c.is_empty() && *c != ".").collect();
                prop_assert_eq!(&comps, &pedido);
                // Lo que hace `apply_fix` después: `safe_join` con esos
                // componentes. Un `C:` en medio (nombre normal en Linux, unidad
                // en Windows) lo rechaza ahí; lo demás queda dentro de la base.
                let base = Path::new("base");
                let planos = comps.iter().all(|c| is_plain_relative(Path::new(c)));
                match safe_join(base, &comps.join("/")) {
                    Ok(out) => {
                        prop_assert!(planos, "{comps:?}");
                        let cola = out.strip_prefix(base).expect("dentro de la base");
                        let cola: Vec<_> = cola.components().collect();
                        prop_assert_eq!(cola.len(), comps.len());
                        prop_assert!(cola.iter().all(|c| matches!(c, Component::Normal(_))));
                    }
                    Err(_) => prop_assert!(!planos, "{comps:?}"),
                }
                match comps.as_slice() {
                    [uno] => prop_assert!(REGENERABLE_FILES.contains(&uno.as_str())),
                    [primero, ..] => prop_assert_eq!(primero, "config"),
                    [] => prop_assert!(false, "sin componentes"),
                }
            }
        }

        /// Una ruta válida se acepta tal cual; con un `..` en cualquier sitio o
        /// con una `/` delante, se rechaza.
        #[test]
        fn un_punto_punto_o_la_raiz_la_invalidan(
            comps in ruta_valida(),
            donde in 0usize..5,
            con_punto in any::<bool>(),
        ) {
            let ok = if con_punto { format!("./{}", comps.join("/")) } else { comps.join("/") };
            prop_assert_eq!(allowed_instance_file(&ok).unwrap(), comps.clone());

            let mut con_padre = comps.clone();
            con_padre.insert(donde.min(comps.len()), "..".to_owned());
            let mala = con_padre.join("/");
            prop_assert!(allowed_instance_file(&mala).is_err(), "{mala:?}");
            let absoluta = format!("/{}", comps.join("/"));
            prop_assert!(allowed_instance_file(&absoluta).is_err(), "{absoluta:?}");
        }
    }

    /// Un enlace simbólico en el camino (o como último componente) nunca hace
    /// que `apply_fix` toque nada fuera de la instancia.
    #[cfg(unix)]
    mod enlaces {
        use std::collections::BTreeMap;
        use std::path::{Path, PathBuf};
        use std::sync::Arc;

        use super::*;
        use crate::Options;
        use crate::instance::{GameVersion, LoaderKind, NewInstance};
        use crate::secrets::MemoryStore;

        /// Cómo es cada carpeta del camino antes del archivo.
        #[derive(Clone, Copy, Debug)]
        enum Carpeta {
            Real,
            /// Enlace a una carpeta fuera de la instancia.
            Fuera,
            /// Enlace a otra carpeta dentro de la instancia.
            Dentro,
        }

        #[derive(Clone, Copy, Debug)]
        enum Hoja {
            Archivo,
            /// Enlace a un archivo de fuera de la instancia.
            EnlaceFuera,
            Carpeta,
        }

        fn construir(
            base: &Path,
            comps: &[String],
            carpetas: &[Carpeta],
            hoja: Hoja,
            game: &Path,
            fuera: &Path,
            n: &mut usize,
        ) {
            std::fs::create_dir_all(base).unwrap();
            let (c, resto) = comps.split_first().unwrap();
            if resto.is_empty() {
                let p = base.join(c);
                match hoja {
                    Hoja::Archivo => std::fs::write(&p, "x").unwrap(),
                    Hoja::EnlaceFuera => {
                        let objetivo = fuera.join("objetivo.txt");
                        std::fs::write(&objetivo, "x").unwrap();
                        std::os::unix::fs::symlink(&objetivo, &p).unwrap();
                    }
                    Hoja::Carpeta => {
                        std::fs::create_dir_all(&p).unwrap();
                        std::fs::write(p.join("dentro.txt"), "x").unwrap();
                    }
                }
                return;
            }
            let (kind, kinds) = carpetas.split_first().unwrap();
            if let Carpeta::Real = kind {
                construir(&base.join(c), resto, kinds, hoja, game, fuera, n);
                return;
            }
            *n += 1;
            let real = match kind {
                Carpeta::Fuera => fuera.join(format!("o{n}")),
                _ => game.join(format!(".d{n}")),
            };
            construir(&real, resto, kinds, hoja, game, fuera, n);
            std::os::unix::fs::symlink(&real, base.join(c)).unwrap();
        }

        /// Archivos, enlaces (con su destino) y contenido de todo el árbol.
        fn foto(dir: &Path, out: &mut BTreeMap<PathBuf, String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let t = std::fs::symlink_metadata(&p).unwrap().file_type();
                if t.is_symlink() {
                    out.insert(
                        p.clone(),
                        format!("l:{:?}", std::fs::read_link(&p).unwrap()),
                    );
                } else if t.is_dir() {
                    out.insert(p.clone(), "d".into());
                    foto(&p, out);
                } else {
                    out.insert(p.clone(), format!("f:{:?}", std::fs::read(&p).unwrap()));
                }
            }
        }

        fn ruta_y_carpetas() -> impl Strategy<Value = (Vec<String>, Vec<Carpeta>, Hoja)> {
            let carpeta = prop_oneof![
                Just(Carpeta::Real),
                Just(Carpeta::Fuera),
                Just(Carpeta::Dentro)
            ];
            let hoja = prop_oneof![
                Just(Hoja::Archivo),
                Just(Hoja::EnlaceFuera),
                Just(Hoja::Carpeta)
            ];
            // Más peso a `config/…`: ahí las carpetas del camino sí cuentan.
            let comps = prop_oneof![
                1 => prop::sample::select(&REGENERABLE_FILES[..]).prop_map(|f| vec![f.to_owned()]),
                3 => (
                    prop::collection::vec("[a-z]{1,4}", 0..3),
                    "[a-z]{1,4}\\.toml"
                )
                    .prop_map(|(medio, hoja)| {
                        let mut v = vec!["config".to_owned()];
                        v.extend(medio);
                        v.push(hoja);
                        v
                    }),
            ];
            (comps, prop::collection::vec(carpeta, 3), hoja)
        }

        proptest! {
            #![proptest_config(config(80))]

            #[test]
            fn no_toca_nada_fuera_de_la_instancia(
                (comps, carpetas, hoja) in ruta_y_carpetas(),
            ) {
                let tmp = tempfile::tempdir().unwrap();
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let relativa = comps.join("/");
                // Decide el último enlace del camino: un `Fuera` seguido de un
                // `Dentro` vuelve a la instancia.
                let sale = comps.len() > 1
                    && matches!(
                        carpetas[..comps.len() - 1]
                            .iter()
                            .rev()
                            .find(|c| !matches!(c, Carpeta::Real)),
                        Some(Carpeta::Fuera)
                    );

                let (res, antes, despues, game) = rt.block_on(async {
                    let core = Core::open(Options {
                        data_dir: Some(tmp.path().join("datos")),
                        secrets: Some(Arc::new(MemoryStore::default())),
                        offline: true,
                        ..Options::default()
                    })
                    .await
                    .unwrap();
                    let inst = core
                        .create_instance(NewInstance {
                            name: "Enlaces".into(),
                            game: GameVersion {
                                mc: "1.20.4".into(),
                                loader: LoaderKind::Fabric,
                                loader_version: Some("0.15.7".into()),
                                extra: Default::default(),
                            },
                        })
                        .await
                        .unwrap();
                    let game = core.instance_game_dir(&inst.id).unwrap();
                    // Hermana de `game` con su nombre como prefijo de texto
                    // (`game-fuera`): un control por prefijo de texto la daría por dentro.
                    let fuera = PathBuf::from(format!("{}-fuera", game.display()));
                    std::fs::create_dir_all(&fuera).unwrap();
                    let mut n = 0;
                    construir(&game, &comps, &carpetas, hoja, &game, &fuera, &mut n);
                    let mut antes = BTreeMap::new();
                    foto(&fuera, &mut antes);
                    let res = core
                        .apply_fix(
                            &inst.id,
                            &FixAction::DeleteInstanceFile { relative_path: relativa.clone() },
                        )
                        .await;
                    let mut despues = BTreeMap::new();
                    foto(&fuera, &mut despues);
                    (res, antes, despues, game)
                });

                // Pase lo que pase, lo de fuera queda igual.
                prop_assert_eq!(&antes, &despues);
                match res {
                    Ok(_) => {
                        prop_assert!(!sale, "borró {relativa:?} con un enlace hacia fuera");
                        prop_assert!(
                            std::fs::symlink_metadata(game.join(&relativa)).is_err(),
                            "{relativa:?} sigue ahí"
                        );
                    }
                    Err(e) => {
                        prop_assert!(sale, "{relativa:?} debería poder borrarse: {e}");
                        prop_assert!(matches!(e, Error::InvalidPath(_)), "{e:?}");
                    }
                }
            }
        }
    }
}
