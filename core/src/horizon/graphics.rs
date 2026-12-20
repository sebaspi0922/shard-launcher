//! `horizon-graphics.txt` of the game: Horizon loads a single shader pack, the one in
//! `pickedShaderPack:<archivo>` (empty = none). The other lines are not touched.

use crate::instance::{Instance, LoaderKind};
use crate::launcher::Core;
use crate::{Error, Result};

pub const GRAPHICS_FILE: &str = "horizon-graphics.txt";
const KEY: &str = "pickedShaderPack";

/// Chosen shader (`None` if there is no line or it is empty).
pub fn picked_shader(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim() == KEY)
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// `text` with the shader changed; adds the line if it was not there.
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
    /// Active shader of a Horizon instance.
    pub async fn horizon_shader(&self, instance: &Instance) -> Result<Option<String>> {
        let path = self.instance_game_dir(&instance.id)?.join(GRAPHICS_FILE);
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => Ok(picked_shader(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::io(&path, e)),
        }
    }

    /// Chooses the shader (or none). The game reads it on startup.
    pub async fn set_horizon_shader(&self, instance: &Instance, file: Option<&str>) -> Result<()> {
        if instance.game.loader != LoaderKind::Horizon {
            return Err(Error::InvalidInput(format!(
                "{} is not a Horizon instance",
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
