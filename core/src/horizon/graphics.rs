//! `horizon-graphics.txt` del juego: Horizon carga un solo shader pack, el de
//! `pickedShaderPack:<archivo>` (vacío = ninguno). Las demás líneas no se tocan.

use crate::instance::{Instance, LoaderKind};
use crate::launcher::Core;
use crate::{Error, Result};

pub const GRAPHICS_FILE: &str = "horizon-graphics.txt";
const KEY: &str = "pickedShaderPack";

/// Shader elegido (`None` si no hay línea o está vacía).
pub fn picked_shader(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim() == KEY)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// `text` con el shader cambiado; añade la línea si no estaba.
pub fn with_picked_shader(text: &str, file: Option<&str>) -> String {
    let line = format!("{KEY}:{}", file.unwrap_or(""));
    let mut found = false;
    let mut out: Vec<String> = text
        .lines()
        .map(|l| match l.split_once(':') {
            Some((k, _)) if k.trim() == KEY => {
                found = true;
                line.clone()
            }
            _ => l.to_owned(),
        })
        .collect();
    if !found {
        out.push(line);
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

impl Core {
    /// Shader activo de una instancia Horizon.
    pub async fn horizon_shader(&self, instance: &Instance) -> Result<Option<String>> {
        let path = self.instance_game_dir(&instance.id)?.join(GRAPHICS_FILE);
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => Ok(picked_shader(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::io(&path, e)),
        }
    }

    /// Elige el shader (o ninguno). Lo lee el juego al arrancar.
    pub async fn set_horizon_shader(&self, instance: &Instance, file: Option<&str>) -> Result<()> {
        if instance.game.loader != LoaderKind::Horizon {
            return Err(Error::InvalidInput(format!(
                "{} no es una instancia Horizon",
                instance.id
            )));
        }
        let path = self.instance_game_dir(&instance.id)?.join(GRAPHICS_FILE);
        let text = match tokio::fs::read_to_string(&path).await {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(Error::io(&path, e)),
        };
        crate::fsutil::write_atomic(&path, with_picked_shader(&text, file).as_bytes()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "preset:custom\ngraphicsApi:vulkan\ntargetFps:60\npickedShaderPack:lumina-1.1.0-h1113.hshader\nlodDistance:64\n";

    #[test]
    fn lee_y_cambia_solo_su_linea() {
        assert_eq!(
            picked_shader(REAL).as_deref(),
            Some("lumina-1.1.0-h1113.hshader")
        );
        let changed = with_picked_shader(REAL, Some("otro.hshader"));
        assert_eq!(picked_shader(&changed).as_deref(), Some("otro.hshader"));
        assert_eq!(
            changed.replace("otro.hshader", "lumina-1.1.0-h1113.hshader"),
            REAL
        );
        let none = with_picked_shader(REAL, None);
        assert_eq!(picked_shader(&none), None);
        assert!(none.contains("pickedShaderPack:\n"));
    }

    #[test]
    fn sin_archivo_o_sin_linea() {
        assert_eq!(picked_shader(""), None);
        assert_eq!(
            with_picked_shader("", Some("a.hshader")),
            "pickedShaderPack:a.hshader\n"
        );
        assert_eq!(
            with_picked_shader("fog:true", Some("a.hshader")),
            "fog:true\npickedShaderPack:a.hshader\n"
        );
    }
}
