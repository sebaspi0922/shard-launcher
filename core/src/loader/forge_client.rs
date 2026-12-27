//! Client install of a Forge or NeoForge installer that has no `--installClient` (D6): the
//! ones built from the end of 2018 to the start of 2024. It does what the "Install client"
//! button of its window does: the libraries, the processors of `install_profile.json` and, at
//! the end, the version JSON.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::download::{DownloadTask, Verify, download_all, sha1_file};
use crate::file_lock::stdin_with;
use crate::fsutil::blocking;
use crate::launch::hide_console;
use crate::launcher::Core;
use crate::meta::library::{Coordinate, Library};
use crate::meta::rules::{Features, Platform};
use crate::paths::safe_join;
use crate::{Error, Result};

/// The most that is read from a JSON of the installer.
const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
/// And from a file it carries inside (the patches and Forge itself take a few MiB).
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct Profile {
    minecraft: String,
    /// Entry of the version JSON (`/version.json`).
    json: String,
    #[serde(default)]
    data: BTreeMap<String, SidedValue>,
    #[serde(default)]
    processors: Vec<Processor>,
    #[serde(default)]
    libraries: Vec<Library>,
}

#[derive(Debug, Deserialize)]
struct SidedValue {
    client: String,
}

#[derive(Debug, Deserialize)]
struct Processor {
    /// Without it, both sides.
    sides: Option<Vec<String>>,
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    /// File → SHA-1, both with `{KEY}`.
    #[serde(default)]
    outputs: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct VersionLibraries {
    #[serde(default)]
    libraries: Vec<Library>,
}

/// What the install needs, with absolute paths.
pub(super) struct ClientInstall<'a> {
    pub core: &'a Core,
    pub root: &'a Path,
    pub installer: &'a Path,
    pub minecraft_jar: &'a Path,
    pub java: &'a Path,
    /// The output of the processors is added at the end.
    pub log: &'a Path,
    /// For each processor.
    pub timeout: Duration,
    /// The turn to install loaders, which each processor keeps too.
    pub turn: Option<&'a std::fs::File>,
}

impl ClientInstall<'_> {
    pub(super) async fn run(&self) -> Result<()> {
        let jar = self.installer.to_path_buf();
        let (profile, version, libraries) = blocking(move || read_profile(&jar)).await?;
        self.place_libraries(libraries).await?;

        // The files of `data` go to a folder that disappears at the end, also with an error.
        let work = self.core.paths().installers_dir().join(format!(
            "{}.work",
            self.installer
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
        ));
        remove_dir(&work).await?;
        let done = self.process(&profile, &work).await;
        let removed = remove_dir(&work).await;
        done?;
        removed?;

        // Last: the loader counts as installed when this file exists.
        self.core.save_version_json(&version).await?;
        Ok(())
    }

    /// The libraries of the version and of the processors: the ones the installer carries in
    /// `maven/` are extracted and the rest is downloaded. One that is in neither place is made
    /// by a processor.
    async fn place_libraries(&self, libraries: Vec<Library>) -> Result<()> {
        let libs_dir = self.core.paths().libraries_dir();
        let platform = Platform::current();
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for lib in libraries
            .iter()
            .flat_map(|l| l.resolve(&platform, &Features::new()))
        {
            if !seen.insert(lib.path.clone()) {
                continue;
            }
            files.push((
                format!("maven/{}", lib.path),
                DownloadTask {
                    url: lib.url.unwrap_or_default(),
                    dest: safe_join(&libs_dir, &lib.path)?,
                    sha1: lib.sha1.filter(|s| !s.is_empty()),
                    size: lib.size,
                },
            ));
        }
        let jar = self.installer.to_path_buf();
        let pending = blocking(move || extract_libraries(&jar, files)).await?;
        let concurrency = self.core.settings().await.max_concurrent_downloads;
        download_all(
            self.core.http(),
            pending,
            concurrency,
            Verify::Full,
            |_, _| {},
        )
        .await?;
        Ok(())
    }

    async fn process(&self, profile: &Profile, work: &Path) -> Result<()> {
        let mut data = self.extract_data(profile, work).await?;
        let text = |p: &Path| p.to_string_lossy().into_owned();
        data.extend([
            ("SIDE".into(), "client".into()),
            ("MINECRAFT_JAR".into(), text(self.minecraft_jar)),
            ("MINECRAFT_VERSION".into(), profile.minecraft.clone()),
            ("ROOT".into(), text(self.root)),
            ("INSTALLER".into(), text(self.installer)),
            ("LIBRARY_DIR".into(), text(&self.root.join("libraries"))),
        ]);
        for processor in &profile.processors {
            let client = processor
                .sides
                .as_ref()
                .is_none_or(|s| s.iter().any(|s| s == "client"));
            if client {
                self.run_processor(processor, &data).await?;
            }
        }
        Ok(())
    }

    /// Values of `data` for the client: `[coordinate]` is a path in `libraries/`, `'text'` is
    /// itself and anything else is a file of the installer, which is extracted.
    async fn extract_data(
        &self,
        profile: &Profile,
        work: &Path,
    ) -> Result<HashMap<String, String>> {
        let mut data = HashMap::new();
        let mut files = Vec::new();
        for (key, value) in &profile.data {
            let value = &value.client;
            let value = if let Some(coord) = between(value, '[', ']') {
                self.library(coord)?.to_string_lossy().into_owned()
            } else if let Some(text) = between(value, '\'', '\'') {
                text.to_owned()
            } else {
                let entry = value.trim_start_matches('/').to_owned();
                let dest = safe_join(work, &entry)?;
                let path = dest.to_string_lossy().into_owned();
                files.push((entry, dest));
                path
            };
            data.insert(key.clone(), value);
        }
        let jar = self.installer.to_path_buf();
        blocking(move || extract_files(&jar, files)).await?;
        Ok(data)
    }

    /// Path in `libraries/` of a Maven coordinate.
    fn library(&self, coord: &str) -> Result<PathBuf> {
        let parsed = Coordinate::parse(coord)
            .ok_or_else(|| self.bad(&format!("invalid library name '{coord}'")))?;
        safe_join(&self.root.join("libraries"), &parsed.path())
    }

    fn value(&self, data: &HashMap<String, String>, text: &str) -> Result<String> {
        match between(text, '[', ']') {
            Some(coord) => Ok(self.library(coord)?.to_string_lossy().into_owned()),
            None => replace_tokens(data, text)
                .ok_or_else(|| self.bad(&format!("processor argument '{text}' not understood"))),
        }
    }

    async fn run_processor(
        &self,
        processor: &Processor,
        data: &HashMap<String, String>,
    ) -> Result<()> {
        let mut outputs = Vec::new();
        for (file, sha1) in &processor.outputs {
            let file = PathBuf::from(self.value(data, file)?);
            outputs.push((file, self.value(data, sha1)?));
        }
        if !outputs.is_empty() && self.wrong_output(&outputs).await.is_none() {
            return Ok(());
        }

        let jar = self.library(&processor.jar)?;
        let mut classpath = vec![jar.clone()];
        for coord in &processor.classpath {
            classpath.push(self.library(coord)?);
        }
        if let Some(missing) = classpath.iter().find(|p| !p.is_file()) {
            return Err(self.bad(&format!("missing library {}", missing.display())));
        }
        let classpath = std::env::join_paths(&classpath)
            .map_err(|e| self.bad(&format!("invalid library path: {e}")))?;
        let main = {
            let jar = jar.clone();
            blocking(move || main_class(&jar)).await?
        }
        .ok_or_else(|| self.bad(&format!("{} has no main class", jar.display())))?;
        let args = processor
            .args
            .iter()
            .map(|a| self.value(data, a))
            .collect::<Result<Vec<_>>>()?;

        let mut out = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.log)
            .map_err(|e| Error::io(self.log, e))?;
        writeln!(out, "\n== {} {}", processor.jar, args.join(" "))
            .map_err(|e| Error::io(self.log, e))?;
        let err = out.try_clone().map_err(|e| Error::io(self.log, e))?;
        tracing::info!(processor = %processor.jar, "running an installer processor");
        let mut child = hide_console(&mut tokio::process::Command::new(self.java))
            .arg("-cp")
            .arg(&classpath)
            .arg(&main)
            .args(&args)
            .current_dir(self.core.paths().installers_dir())
            .stdin(stdin_with(self.turn))
            .stdout(out)
            .stderr(err)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| Error::io(self.java, e))?;
        let status = match tokio::time::timeout(self.timeout, child.wait()).await {
            Ok(status) => status.map_err(|e| Error::io(self.java, e))?,
            Err(_) => {
                let _ = child.kill().await;
                return Err(self.failed(processor, "did not finish in time"));
            }
        };
        if !status.success() {
            let error = self.failed(processor, &format!("failed ({status})"));
            let log = tokio::fs::read(self.log).await.unwrap_or_default();
            let log = String::from_utf8_lossy(&log);
            // Only what this step wrote.
            let output = log.rsplit("\n== ").next().unwrap_or_default();
            return Err(if output.lines().any(super::forge::connection_exception) {
                Error::ProgramNetwork(error.to_string())
            } else {
                error
            });
        }
        if let Some(wrong) = self.wrong_output(&outputs).await {
            // A bad file must not be taken as good the next time.
            let _ = tokio::fs::remove_file(wrong).await;
            let what = format!("did not create a valid {}", wrong.display());
            return Err(self.failed(processor, &what));
        }
        Ok(())
    }

    /// First output that is missing or does not have its SHA-1.
    async fn wrong_output<'o>(&self, outputs: &'o [(PathBuf, String)]) -> Option<&'o Path> {
        for (file, sha1) in outputs {
            let ok = sha1_file(file)
                .await
                .is_ok_and(|h| h.eq_ignore_ascii_case(sha1));
            if !ok {
                return Some(file);
            }
        }
        None
    }

    fn failed(&self, processor: &Processor, what: &str) -> Error {
        Error::InvalidInput(format!(
            "the installer step {} {what} (log at {})",
            processor.jar,
            self.log.display()
        ))
    }

    fn bad(&self, what: &str) -> Error {
        Error::InvalidInput(format!("installer {}: {what}", self.installer.display()))
    }
}

async fn remove_dir(dir: &Path) -> Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(dir, e)),
        _ => Ok(()),
    }
}

/// The text between `open` and `close` if they are its first and last characters.
fn between(text: &str, open: char, close: char) -> Option<&str> {
    text.strip_prefix(open)?.strip_suffix(close)
}

/// Same rules as the installer: `{KEY}` is a value of `data`, `'text'` is itself and `\`
/// escapes the next character. `None` if a key does not exist or something is not closed.
fn replace_tokens(data: &HashMap<String, String>, text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let close = match c {
            '\\' => {
                out.push(chars.next()?);
                continue;
            }
            '{' => '}',
            '\'' => '\'',
            _ => {
                out.push(c);
                continue;
            }
        };
        let mut inner = String::new();
        loop {
            match chars.next()? {
                '\\' => inner.push(chars.next()?),
                d if d == close => break,
                d => inner.push(d),
            }
        }
        match c {
            '{' => out.push_str(data.get(&inner)?),
            _ => out.push_str(&inner),
        }
    }
    Some(out)
}

fn open_zip(archive: &Path) -> Result<zip::ZipArchive<std::fs::File>> {
    let file = std::fs::File::open(archive).map_err(|e| Error::io(archive, e))?;
    zip::ZipArchive::new(file)
        .map_err(|e| Error::InvalidInput(format!("{}: {e}", archive.display())))
}

/// `install_profile.json`, the bytes of the version JSON and the libraries of both.
fn read_profile(installer: &Path) -> Result<(Profile, Vec<u8>, Vec<Library>)> {
    let mut zip = open_zip(installer)?;
    let mut entry = |name: &str| {
        super::forge::read_zip_entry(&mut zip, name, installer, MAX_JSON_BYTES)?.ok_or_else(|| {
            Error::InvalidInput(format!("{} does not contain {name}", installer.display()))
        })
    };
    let json = |name: &str| format!("{}!{name}", installer.display());
    let raw = entry("install_profile.json")?;
    let mut profile: Profile =
        serde_json::from_slice(&raw).map_err(|e| Error::json(json("install_profile.json"), e))?;
    let version = entry(profile.json.trim_start_matches('/'))?;
    let of_version: VersionLibraries =
        serde_json::from_slice(&version).map_err(|e| Error::json(json(&profile.json), e))?;
    let mut libraries = of_version.libraries;
    libraries.append(&mut profile.libraries);
    Ok((profile, version, libraries))
}

/// Extracts from `maven/` the libraries that are there and returns the ones to download.
fn extract_libraries(
    installer: &Path,
    files: Vec<(String, DownloadTask)>,
) -> Result<Vec<DownloadTask>> {
    let mut zip = open_zip(installer)?;
    let mut pending = Vec::new();
    for (entry, task) in files {
        match super::forge::read_zip_entry(&mut zip, &entry, installer, MAX_FILE_BYTES)? {
            Some(bytes) => {
                let actual = hex::encode(<sha1::Sha1 as sha1::Digest>::digest(&bytes));
                if let Some(expected) = &task.sha1
                    && !actual.eq_ignore_ascii_case(expected)
                {
                    return Err(Error::HashMismatch {
                        url: format!("{}!{entry}", installer.display()),
                        expected: expected.clone(),
                        actual,
                    });
                }
                write_file(&task.dest, &bytes)?;
            }
            None if !task.url.is_empty() => pending.push(task),
            None => {}
        }
    }
    Ok(pending)
}

fn extract_files(installer: &Path, files: Vec<(String, PathBuf)>) -> Result<()> {
    let mut zip = open_zip(installer)?;
    for (entry, dest) in files {
        let bytes = super::forge::read_zip_entry(&mut zip, &entry, installer, MAX_FILE_BYTES)?
            .ok_or_else(|| {
                Error::InvalidInput(format!("{} does not contain {entry}", installer.display()))
            })?;
        write_file(&dest, &bytes)?;
    }
    Ok(())
}

fn write_file(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    // With a temporary name: a half-written library must not be taken as good.
    let temp = dest.with_extension("part");
    std::fs::write(&temp, bytes).map_err(|e| Error::io(&temp, e))?;
    std::fs::rename(&temp, dest).map_err(|e| Error::io(dest, e))
}

/// `Main-Class` of the manifest of a jar. A long line goes on in the next one, which starts
/// with a space.
fn main_class(jar: &Path) -> Result<Option<String>> {
    let mut zip = open_zip(jar)?;
    let Ok(manifest) = zip.by_name("META-INF/MANIFEST.MF") else {
        return Ok(None);
    };
    let mut class: Option<String> = None;
    for line in BufReader::new(manifest.take(MAX_JSON_BYTES)).lines() {
        let line = line.map_err(|e| Error::io(jar, e))?;
        match (&mut class, line.strip_prefix(' ')) {
            (Some(class), Some(more)) => class.push_str(more),
            (Some(_), None) => break,
            (None, _) => class = line.strip_prefix("Main-Class:").map(|c| c.trim().into()),
        }
    }
    Ok(class.filter(|c| !c.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::zip_bytes;

    #[test]
    fn sustituye_como_el_instalador() {
        let data = HashMap::from([
            ("ROOT".to_owned(), r"C:\Juegos\{x}".to_owned()),
            ("VERSION".to_owned(), "1.17".to_owned()),
        ]);
        for (text, expected) in [
            ("--input", Some("--input")),
            // The value goes in as it is: its `\` and `{` are not read again.
            ("{ROOT}/libraries", Some(r"C:\Juegos\{x}/libraries")),
            ("a-{VERSION}-'{b}'", Some("a-1.17-{b}")),
            (r"\{VERSION\}", Some("{VERSION}")),
            ("{NADA}", None),
            ("{VERSION", None),
            ("\\", None),
        ] {
            assert_eq!(replace_tokens(&data, text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn clase_principal_del_manifiesto() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("p.jar");
        let class = |manifest: &str| {
            let zip = zip_bytes(&[("META-INF/MANIFEST.MF", manifest.as_bytes())]);
            std::fs::write(&jar, zip).unwrap();
            main_class(&jar).unwrap()
        };
        assert_eq!(
            class("Main-Class: net.minecraftforge.muy.lar\r\n go.Main\r\nB: 1\r\n").as_deref(),
            Some("net.minecraftforge.muy.largo.Main")
        );
        assert_eq!(class("Manifest-Version: 1.0\r\n"), None);
    }
}
