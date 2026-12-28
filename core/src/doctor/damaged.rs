//! Configuration files and worlds that a power cut or a full disk left half written. The log
//! rarely names them: the mod fails inside its own code and looks guilty.

use std::path::Path;

/// Folders and files looked at, and the largest file read.
const MAX_FILES: usize = 4000;
const MAX_DEPTH: usize = 3;
const MAX_BYTES: u64 = 512 << 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamagedConfig {
    /// `config/<…>` or `saves/<world>/serverconfig/<…>`, with `/`.
    pub path: String,
    /// It is full of zeros: nobody writes that. An empty or a cut one can be on purpose.
    pub certain: bool,
}

/// What is wrong with the content of a file of that extension, if it cannot be right.
fn judge(extension: &str, bytes: &[u8]) -> Option<bool> {
    if !bytes.is_empty() && bytes.iter().all(|b| *b == 0) {
        return Some(true);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.trim_start_matches('\u{feff}').trim();
    match extension {
        "json" if text.is_empty() => Some(false),
        // Comments and trailing commas are tolerated by many mods: only what ends too early.
        "json" => serde_json::from_str::<serde::de::IgnoredAny>(text)
            .is_err_and(|e| e.is_eof())
            .then_some(false),
        "toml" => (toml::from_str::<toml::Table>(text).is_err()).then_some(false),
        _ => None,
    }
}

fn walk(dir: &Path, name: &str, depth: usize, left: &mut usize, out: &mut Vec<DamagedConfig>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if *left == 0 {
            return;
        }
        *left -= 1;
        // Links are not followed: `kind` is that of the entry itself.
        let (Ok(kind), Some(file)) = (e.file_type(), e.file_name().to_str().map(str::to_owned))
        else {
            continue;
        };
        let path = format!("{name}/{file}");
        if kind.is_dir() {
            if depth > 1 {
                walk(&e.path(), &path, depth - 1, left, out);
            }
            continue;
        }
        let extension = file.rsplit('.').next().unwrap_or("").to_lowercase();
        let known = [
            "json",
            "json5",
            "toml",
            "properties",
            "cfg",
            "txt",
            "yml",
            "yaml",
        ];
        let small = e.metadata().is_ok_and(|m| m.len() <= MAX_BYTES);
        if !kind.is_file() || !small || !known.contains(&extension.as_str()) {
            continue;
        }
        if let Ok(bytes) = std::fs::read(e.path())
            && let Some(certain) = judge(&extension, &bytes)
        {
            out.push(DamagedConfig { path, certain });
        }
    }
}

pub(crate) async fn configs(game_dir: &Path) -> Vec<DamagedConfig> {
    let dir = game_dir.join("config");
    let saves = game_dir.join("saves");
    tokio::task::spawn_blocking(move || {
        let mut out = Vec::new();
        let mut left = MAX_FILES;
        walk(&dir, "config", MAX_DEPTH, &mut left, &mut out);
        // Forge keeps some settings inside each world.
        for world in std::fs::read_dir(saves).into_iter().flatten().flatten() {
            let name = format!("saves/{}/serverconfig", world.file_name().to_string_lossy());
            let dir = world.path().join("serverconfig");
            walk(&dir, &name, 1, &mut left, &mut out);
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        out
    })
    .await
    .unwrap_or_default()
}

/// The game writes `level.dat` compressed with gzip and keeps the previous one: if only the first
/// is damaged, it offers to use the other.
pub(crate) async fn worlds(game_dir: &Path) -> Vec<String> {
    let saves = game_dir.join("saves");
    tokio::task::spawn_blocking(move || {
        let unreadable = |p: &Path| {
            use std::io::Read;
            let mut start = [0u8; 2];
            std::fs::File::open(p)
                .and_then(|mut f| f.read_exact(&mut start))
                .map_or_else(
                    |e| e.kind() == std::io::ErrorKind::UnexpectedEof,
                    |()| start != [0x1f, 0x8b],
                )
        };
        let mut out: Vec<String> = std::fs::read_dir(saves)
            .into_iter()
            .flatten()
            .flatten()
            .take(MAX_FILES)
            .filter(|e| {
                let copy = e.path().join("level.dat_old");
                unreadable(&e.path().join("level.dat")) && (!copy.exists() || unreadable(&copy))
            })
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        out.sort();
        out
    })
    .await
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_what_cannot_be_right_is_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(config.join("mod")).unwrap();
        for (name, content) in [
            ("zeros.json", &[0u8; 64][..]),
            ("mod/zeros.properties", &[0u8; 8]),
            ("cut.json", b"{\"a\": [1, 2"),
            ("cut.toml", b"[general]\nname = \"abc"),
            ("empty.json", b""),
            // Right, or at least not for sure wrong.
            ("comments.json", b"{ // note\n \"a\": 1, }"),
            ("good.json", b"{\"a\": 1}"),
            ("good.toml", b"a = 1\n"),
            ("empty.properties", b""),
            ("zeros.png", &[0u8; 64]),
        ] {
            std::fs::write(config.join(name), content).unwrap();
        }
        let found = configs(dir.path()).await;
        let list: Vec<_> = found.iter().map(|d| (d.path.as_str(), d.certain)).collect();
        assert_eq!(
            list,
            [
                ("config/cut.json", false),
                ("config/cut.toml", false),
                ("config/empty.json", false),
                ("config/mod/zeros.properties", true),
                ("config/zeros.json", true),
            ]
        );
        assert!(configs(&dir.path().join("none")).await.is_empty());
    }

    #[tokio::test]
    async fn a_world_with_a_good_copy_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let world = |name: &str, dat: &[u8], old: Option<&[u8]>| {
            let w = dir.path().join("saves").join(name);
            std::fs::create_dir_all(&w).unwrap();
            std::fs::write(w.join("level.dat"), dat).unwrap();
            if let Some(old) = old {
                std::fs::write(w.join("level.dat_old"), old).unwrap();
            }
        };
        let good = &[0x1f, 0x8b, 8, 0][..];
        world("good", good, None);
        world("with copy", &[0; 32], Some(good));
        world("lost", &[0; 32], Some(&[0; 32]));
        world("empty", b"", None);
        std::fs::create_dir_all(dir.path().join("saves/not a world")).unwrap();
        assert_eq!(worlds(dir.path()).await, ["empty", "lost"]);
    }
}
