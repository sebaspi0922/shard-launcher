//! Arreglos que Doctor puede proponer y aplicar sobre una instancia.

use std::path::Component;

use serde::{Deserialize, Serialize};

use crate::content::Content;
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
            FixAction::DisableMod { file_name } => format!("Desactivar el mod {file_name}"),
            FixAction::SetMemory { mb } => format!("Asignar {mb} MB de memoria"),
            FixAction::InstallJava { major } => format!("Instalar Java {major}"),
            FixAction::RemoveJvmArg { arg } => format!("Quitar el argumento JVM {arg}"),
            FixAction::ClearJvmArgs => "Vaciar los argumentos JVM personalizados".into(),
            FixAction::DeleteInstanceFile { relative_path } => {
                format!("Borrar {relative_path} (se regenera al iniciar)")
            }
            FixAction::ReinstallLoader => "Reinstalar el loader".into(),
            FixAction::ClearWorldLocks => "Borrar los bloqueos de mundo (session.lock)".into(),
            FixAction::InstallDependency { mod_id } => {
                format!("Instalar {mod_id} desde Modrinth")
            }
            FixAction::SelectResourcePack { file } => format!("Activar el resource pack {file}"),
            FixAction::SetShaderPack { file } => format!("Elegir el shader {file}"),
            FixAction::UpdateMod { mod_id, file_name } => format!(
                "Cambiar {} por una versión compatible de Modrinth",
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
            "Doctor no puede borrar {relative_path:?}: solo {} o rutas dentro de config/",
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
            "ruta insegura: {relative_path:?}"
        )));
    };
    let canon = |p: std::path::PathBuf| async move {
        match tokio::fs::canonicalize(&p).await {
            Ok(c) => Ok(c),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(Error::InvalidInput(format!("{relative_path} no existe")))
            }
            Err(e) => Err(Error::io(&p, e)),
        }
    };
    let root = canon(game_dir.to_path_buf()).await?;
    let parent = canon(parent.to_path_buf()).await?;
    if !parent.starts_with(&root) {
        return Err(Error::InvalidPath(format!(
            "Doctor no puede borrar {relative_path:?}: queda fuera de la instancia"
        )));
    }
    Ok(parent.join(name))
}

impl FixAction {
    /// `true` si el arreglo renombra, sustituye o borra archivos de `mods/`,
    /// `config/` u `options.txt` (o de otros del directorio del juego).
    fn touches_game_files(&self) -> bool {
        match self {
            FixAction::DisableMod { .. }
            | FixAction::DeleteInstanceFile { .. }
            | FixAction::SelectResourcePack { .. }
            | FixAction::SetShaderPack { .. }
            | FixAction::InstallDependency { .. }
            | FixAction::UpdateMod { .. } => true,
            FixAction::SetMemory { .. }
            | FixAction::InstallJava { .. }
            | FixAction::RemoveJvmArg { .. }
            | FixAction::ClearJvmArgs
            | FixAction::ReinstallLoader
            | FixAction::ClearWorldLocks => false,
        }
    }
}

impl Core {
    /// Aplica un arreglo y devuelve un mensaje para el usuario. Si toca archivos
    /// del juego, hace antes un backup («antes del doctor») y falla sin tocar
    /// nada si no se puede, p. ej. con el juego abierto; el mensaje dice su id.
    pub async fn apply_fix(&self, instance_id: &str, fix: &FixAction) -> Result<String> {
        self.apply_fix_with(&self.content(), instance_id, fix).await
    }

    /// `apply_fix` con el `Content` que baja los archivos (los tests lo apuntan
    /// a un servidor simulado).
    pub(crate) async fn apply_fix_with(
        &self,
        content: &Content,
        instance_id: &str,
        fix: &FixAction,
    ) -> Result<String> {
        if !fix.touches_game_files() {
            return self
                .apply_fix_after_backup_with(content, instance_id, fix)
                .await;
        }
        let backup = self
            .create_backup(
                instance_id,
                crate::backup::BackupRequest {
                    label: Some("antes del doctor".into()),
                    pinned: false,
                    automatic: false,
                },
            )
            .await?;
        let msg = self
            .apply_fix_after_backup_with(content, instance_id, fix)
            .await?;
        Ok(format!(
            "{msg} Copia previa: {} (shard backup restore).",
            backup.id
        ))
    }

    /// Aplica el arreglo sin hacer backup: para quien ya lo hizo (el autofix y
    /// el MCP, que lo devuelven al usuario). Los demás llaman a `apply_fix`.
    pub async fn apply_fix_after_backup(
        &self,
        instance_id: &str,
        fix: &FixAction,
    ) -> Result<String> {
        self.apply_fix_after_backup_with(&self.content(), instance_id, fix)
            .await
    }

    async fn apply_fix_after_backup_with(
        &self,
        content: &Content,
        instance_id: &str,
        fix: &FixAction,
    ) -> Result<String> {
        let instance = self.get_instance(instance_id).await?;
        let game_dir = self.instance_game_dir(instance_id)?;
        match fix {
            FixAction::DisableMod { file_name } => {
                let name = single_segment(file_name)?;
                if name.to_ascii_lowercase().ends_with(".disabled") {
                    return Err(Error::InvalidInput(format!("{name} ya está desactivado")));
                }
                let from = game_dir.join("mods").join(name);
                if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
                    return Err(Error::InvalidInput(format!(
                        "el mod {name} no existe en esta instancia"
                    )));
                }
                let to = game_dir.join("mods").join(format!("{name}.disabled"));
                if tokio::fs::try_exists(&to).await.unwrap_or(false) {
                    return Err(Error::InvalidInput(format!("ya existe {name}.disabled")));
                }
                tokio::fs::rename(&from, &to)
                    .await
                    .map_err(|e| Error::io(&from, e))?;
                Ok(format!(
                    "Mod {name} desactivado; puedes reactivarlo quitando «.disabled»."
                ))
            }
            FixAction::SetMemory { mb } => {
                if *mb < MIN_MEMORY_MB {
                    return Err(Error::InvalidInput(format!(
                        "la memoria mínima es {MIN_MEMORY_MB} MB"
                    )));
                }
                let mb = *mb;
                self.update_instance(instance_id, |i| i.java.memory_mb = Some(mb))
                    .await?;
                Ok(format!("Memoria asignada a esta instancia: {mb} MB."))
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
                        "el argumento {arg:?} no está en los argumentos JVM de esta instancia"
                    )));
                }
                // Si venían de los ajustes globales, la instancia pasa a tener su propia lista.
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(args))
                    .await?;
                Ok(format!(
                    "Se quitó {arg:?} de los argumentos JVM de esta instancia."
                ))
            }
            FixAction::ClearJvmArgs => {
                self.update_instance(instance_id, |i| i.java.jvm_args = Some(Vec::new()))
                    .await?;
                Ok("Se vaciaron los argumentos JVM personalizados de esta instancia.".into())
            }
            FixAction::DeleteInstanceFile { relative_path } => {
                let comps = allowed_instance_file(relative_path)?;
                let path = safe_join(&game_dir, &comps.join("/"))?;
                let path = inside_game_dir(&game_dir, &path, relative_path).await?;
                let meta = match tokio::fs::symlink_metadata(&path).await {
                    Ok(m) => m,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Err(Error::InvalidInput(format!("{relative_path} no existe")));
                    }
                    Err(e) => return Err(Error::io(&path, e)),
                };
                if meta.is_dir() {
                    tokio::fs::remove_dir_all(&path).await
                } else {
                    tokio::fs::remove_file(&path).await
                }
                .map_err(|e| Error::io(&path, e))?;
                Ok(format!(
                    "Se borró {relative_path}; el juego lo regenerará al iniciar."
                ))
            }
            FixAction::ClearWorldLocks => {
                let saves = game_dir.join("saves");
                let mut entries = match tokio::fs::read_dir(&saves).await {
                    Ok(e) => e,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        return Ok("No hay mundos; no había bloqueos que borrar.".into());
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
                Ok(format!(
                    "Se borraron {removed} archivo(s) de bloqueo de mundo."
                ))
            }
            FixAction::InstallJava { major } => {
                let java = self.ensure_java(*major).await?;
                Ok(format!(
                    "Java {} lista en {}.",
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
                        "no existe resourcepacks/{name}"
                    )));
                }
                let path = game_dir.join("options.txt");
                let text = tokio::fs::read_to_string(&path)
                    .await
                    .map_err(|e| Error::io(&path, e))?;
                let entry = format!("file/{name}");
                let mut found = false;
                let mut lines: Vec<String> = Vec::new();
                for line in text.lines() {
                    if let Some(list) = line.strip_prefix("resourcePacks:") {
                        found = true;
                        let mut packs: Vec<String> = serde_json::from_str(list).unwrap_or_default();
                        if !packs.contains(&entry) {
                            packs.push(entry.clone());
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
                tokio::fs::write(&path, lines.join("\n") + "\n")
                    .await
                    .map_err(|e| Error::io(&path, e))?;
                Ok(format!("Resource pack {name} activado en options.txt."))
            }
            FixAction::SetShaderPack { file } => {
                let name = single_segment(file)?;
                if !tokio::fs::try_exists(game_dir.join("shaderpacks").join(name))
                    .await
                    .unwrap_or(false)
                {
                    return Err(Error::InvalidInput(format!("no existe shaderpacks/{name}")));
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
                    let new: Vec<String> = text
                        .lines()
                        .map(|l| {
                            if l.trim().starts_with("shaderPack=") {
                                format!("shaderPack={escaped}")
                            } else {
                                l.to_owned()
                            }
                        })
                        .collect();
                    tokio::fs::write(&path, new.join("\n") + "\n")
                        .await
                        .map_err(|e| Error::io(&path, e))?;
                    changed.push(rel);
                }
                if changed.is_empty() {
                    return Err(Error::InvalidInput(
                        "no hay configuración de shaders (config/iris.properties ni optionsshaders.txt)".into(),
                    ));
                }
                Ok(format!("Shader {name} elegido en {}.", changed.join(" y ")))
            }
            FixAction::InstallDependency { .. } | FixAction::UpdateMod { .. } => {
                content.apply_content_fix(instance_id, fix).await
            }
            FixAction::ReinstallLoader => {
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
                        "Se borró la instalación del loader de «{}»; se reinstalará al lanzar. Mods, mundos y ajustes no se tocan.",
                        instance.name
                    )
                } else {
                    format!(
                        "No había instalación del loader que borrar para «{}»; se comprobará al lanzar.",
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
