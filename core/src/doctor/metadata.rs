//! Mod metadata read from the jar itself: `fabric.mod.json`, `quilt.mod.json`,
//! `META-INF/mods.toml` and `META-INF/neoforge.mods.toml` (id, version, depends, breaks,
//! conflicts and nested jars). With that, [`check`] finds before launch what the loader would
//! reject: missing mods, duplicates, incompatible versions and mods of another loader.
//!
//! Forge before 1.13 reads none of those files: for it, see [`read_jar_for_old_forge`].

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use self::open::open_jar;
use super::version::{Version, fabric_matches_any, maven_cmp, maven_matches};
use super::{Category, Diagnosis, FixAction, Severity, signatures};
use crate::instance::LoaderKind;

mod open;

/// Maximum depth of jars inside jars.
pub(crate) const MAX_NESTING: u32 = 3;
/// The most that is read from one metadata file.
pub(crate) const MAX_ENTRY_BYTES: u64 = 1 << 20;
/// Cap on nested jars opened per jar and on bytes read from them.
pub(crate) const MAX_NESTED_JARS: u32 = 256;
const MAX_NESTED_BYTES: u64 = 256 << 20;
/// Total bytes of metadata files read from nested jars (256 jars with 6 files of 1 MiB each
/// would be parsed for minutes).
const MAX_NESTED_TEXT: u64 = 16 << 20;
/// Central directory records that the zip crate holds at once, summed over all nested jars (it
/// bounds memory, not the records it reads: the crate reads them again for each end of
/// directory it tries). It stores each record (about 200 bytes) before removing the repeated
/// ones, and a nested jar compressed to a few KB can declare millions (zip64).
const MAX_NESTED_ENTRIES: u64 = 1 << 18;
/// Most bytes taken up by the mods that come out of one jar, nested ones included (text and
/// structures, see [`Budget::cobrar`]). The metadata is copied: `${file.jarVersion}` puts the
/// manifest version (up to 1 MiB) in each `[[mods]]`, the dependencies of a `modId` go to each
/// `[[mods]]` with that id, and Fabric and Quilt put the version in each `provides`. Without a
/// cap, a jar of a few KB left the Doctor out of memory (found with cargo-fuzz).
pub(crate) const MAX_OUTPUT_BYTES: u64 = 16 << 20;

/// What is left to read from nested jars and to produce in the whole jar.
struct Budget {
    jars: u32,
    bytes: u64,
    text: u64,
    entries: u64,
    output: u64,
    /// Whether something did not fit in `output` and was left out.
    recortado: bool,
    /// Whether the jar has no mods of its own and only carries them (see [`library_mods`]).
    library: bool,
    /// See [`LoaderReading::line_breaks`].
    line_breaks: bool,
}

impl Budget {
    fn new() -> Self {
        Budget {
            jars: MAX_NESTED_JARS,
            bytes: MAX_NESTED_BYTES,
            text: MAX_NESTED_TEXT,
            entries: MAX_NESTED_ENTRIES,
            output: MAX_OUTPUT_BYTES,
            recortado: false,
            library: false,
            line_breaks: false,
        }
    }

    /// Charges a piece of output: the structure `T` plus `texto` bytes. If it does not fit, it is
    /// not charged and from then on nothing else fits: the caller leaves it out and stops walking.
    fn cobrar<T>(&mut self, texto: usize) -> bool {
        let n = (std::mem::size_of::<T>() + texto) as u64;
        if n <= self.output {
            self.output -= n;
            true
        } else {
            self.output = 0;
            self.recortado = true;
            false
        }
    }

    /// Charges a rule with its versions.
    fn cobrar_regla(&mut self, r: &Rule) -> bool {
        let versiones: usize = r
            .versions
            .iter()
            .map(|v| std::mem::size_of::<String>() + v.len())
            .sum();
        self.cobrar::<Rule>(r.id.len() + versiones)
    }

    /// Charges a whole copy of a mod.
    fn cobrar_copia(&mut self, m: &ModMeta) -> bool {
        self.cobrar_mod(&m.id, &m.version, m.name.as_deref())
            && (m.provides.iter())
                .all(|(id, v)| self.cobrar::<(String, String)>(id.len() + v.len()))
            && (m.depends.iter().chain(&m.breaks).chain(&m.conflicts)).all(|r| self.cobrar_regla(r))
            && m.nested.iter().all(|n| self.cobrar_copia(n))
    }

    /// Charges a mod without its lists.
    fn cobrar_mod(&mut self, id: &str, version: &str, name: Option<&str>) -> bool {
        self.cobrar::<ModMeta>(id.len() + version.len() + name.map_or(0, str::len))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaFormat {
    Fabric,
    Quilt,
    /// `META-INF/mods.toml` (Forge, and NeoForge up to 1.20.4).
    Forge,
    /// `META-INF/neoforge.mods.toml`.
    NeoForge,
}

/// A dependency rule: id and accepted versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    /// Fabric/Quilt predicates (one is enough) or a Maven range.
    pub versions: Vec<String>,
    pub maven: bool,
}

impl Rule {
    /// `None` if it cannot be decided.
    pub fn matches(&self, version: &str) -> Option<bool> {
        if self.maven {
            self.versions
                .first()
                .map_or(Some(true), |r| maven_matches(r, version))
        } else if self.versions.is_empty() {
            Some(true)
        } else {
            fabric_matches_any(&self.versions, version)
        }
    }

    /// Predicate for the structured report. The CLI keeps the description in Spanish.
    fn expected(&self) -> String {
        if self.versions.is_empty() {
            "*".into()
        } else {
            self.versions.join(" || ")
        }
    }

    pub fn describe(&self) -> String {
        if self.versions.is_empty() {
            "any version".into()
        } else {
            self.versions.join(" or ")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModMeta {
    /// Name of the file in `mods/` (with `.disabled` if it has it).
    pub file: String,
    pub enabled: bool,
    pub format: MetaFormat,
    pub id: String,
    pub version: String,
    pub name: Option<String>,
    /// Other ids that this mod covers (`provides` and nested jars), with version.
    pub provides: Vec<(String, String)>,
    pub depends: Vec<Rule>,
    pub breaks: Vec<Rule>,
    /// Fabric's `conflicts` or NeoForge's `discouraged`: it works, but badly.
    pub conflicts: Vec<Rule>,
    /// The mods in its nested jars, of any level, if it is of Fabric or Quilt: those loaders take
    /// or leave each one on its own. Their ids are in `provides` too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nested: Vec<ModMeta>,
}

impl ModMeta {
    /// Whether it stands for a library jar (see [`library_mods`]). Its id is the name of a module
    /// or of a file, with a dot, and the id of a mod cannot have one. A module without a dot is
    /// taken for an ordinary mod.
    pub(crate) fn is_library(&self) -> bool {
        matches!(self.format, MetaFormat::Forge | MetaFormat::NeoForge) && self.id.contains('.')
    }
}

/// What is known about a jar: its mods or why it could not be read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JarMeta {
    Mods {
        mods: Vec<ModMeta>,
        /// Packages of the jar's classes (up to 3 levels: `net.caffeinemc.mods`).
        #[serde(default)]
        packages: Vec<String>,
    },
    /// Un zip roto (descarga cortada).
    Corrupt {
        file: String,
        enabled: bool,
        error: String,
    },
}

/// What only some versions of a loader do when they read a jar. [`read_jar`] does none of it.
#[derive(Clone, Copy, Default)]
struct LoaderReading {
    /// Forge accepts raw line breaks inside the texts of `mods.toml` up to 1.17.1. Since 1.18, and
    /// in NeoForge, the game stops with one.
    line_breaks: bool,
    /// Forge since 1.15, and NeoForge up to 1.21.8, start a jar with [`TRANSFORMATION_SERVICE`]
    /// before they look for mods, and never read its `mods.toml`. The format is that of their mods.
    services: Option<MetaFormat>,
}

/// How to read a jar as the loader of `t` does.
pub(crate) fn reader_for(
    t: &Target,
) -> impl Fn(&Path, &str, bool) -> JarMeta + Copy + Send + Sync + use<> {
    let ignores_toml = forge_ignores_toml(t);
    let reading = LoaderReading {
        line_breaks: t.loader == LoaderKind::Forge
            && !is_before(t.mc, "1.13.2")
            && is_before(t.mc, "1.18"),
        services: match t.loader {
            LoaderKind::Forge => (!is_before(t.mc, "1.15")).then_some(MetaFormat::Forge),
            LoaderKind::NeoForge if is_before(t.mc, "1.20.5") => Some(MetaFormat::Forge),
            LoaderKind::NeoForge => is_before(t.mc, "1.21.9").then_some(MetaFormat::NeoForge),
            _ => None,
        },
    };
    move |path: &Path, file: &str, enabled: bool| {
        if ignores_toml {
            read_jar_for_old_forge(path, file, enabled)
        } else {
            read_jar_as(path, file, enabled, reading)
        }
    }
}

/// Lee un jar de disco.
pub fn read_jar(path: &Path, file: &str, enabled: bool) -> JarMeta {
    read_jar_as(path, file, enabled, LoaderReading::default())
}

fn read_jar_as(path: &Path, file: &str, enabled: bool, reading: LoaderReading) -> JarMeta {
    match std::fs::File::open(path) {
        Ok(f) => read_archive_as(f, file, enabled, reading),
        Err(e) => JarMeta::Corrupt {
            file: file.into(),
            enabled,
            error: e.to_string(),
        },
    }
}

/// Like [`read_jar`], for a Forge that ignores `mods.toml` (see [`forge_ignores_toml`]). If the
/// jar may be for it, its mods keep the id, but not what those files ask for: jars for several
/// versions bring both `mcmod.info` and `mods.toml`, some old ones a `mods.toml` left over, and
/// others only name their class for old Forge in the manifest.
/// If its classes say that it is only for a newer Forge, `mods.toml` is right and all stays.
pub fn read_jar_for_old_forge(path: &Path, file: &str, enabled: bool) -> JarMeta {
    let mut meta = read_jar(path, file, enabled);
    // A disabled one is not judged.
    if enabled
        && let JarMeta::Mods { mods, .. } = &mut meta
        && !mods.is_empty()
        && let Ok(f) = std::fs::File::open(path)
        && let Ok(mut zip) = open_jar(f)
    {
        // It does not know the services that find mods inside a jar either.
        if mods.iter().any(|m| m.format == MetaFormat::Fabric)
            && zip.index_for_name("META-INF/mods.toml").is_none()
        {
            mods.retain(|m| m.format != MetaFormat::Forge);
        }
        let toml = mods.iter().any(|m| m.format == MetaFormat::Forge);
        if (toml
            || zip.index_for_name("mcmod.info").is_some()
            || old_forge_attribute(&mut zip) == Some(true))
            && !only_modern_forge(&mut zip, MAX_NESTED_BYTES)
        {
            mods.retain(|m| !toml || m.format == MetaFormat::Forge);
            for m in mods {
                m.format = MetaFormat::Forge;
                m.depends.clear();
                m.breaks.clear();
                m.conflicts.clear();
            }
        }
    }
    meta
}

/// Reads the metadata of a jar (for tests, from memory).
pub fn read_archive<R: Read + Seek>(reader: R, file: &str, enabled: bool) -> JarMeta {
    read_archive_as(reader, file, enabled, LoaderReading::default())
}

fn read_archive_as<R: Read + Seek>(
    reader: R,
    file: &str,
    enabled: bool,
    reading: LoaderReading,
) -> JarMeta {
    match open_jar(reader) {
        Ok(mut zip) => {
            let mut budget = Budget::new();
            budget.line_breaks = reading.line_breaks;
            let mut mods = mods_in(&mut zip, file, 0, &mut budget);
            if budget.recortado {
                tracing::warn!(
                    file,
                    "metadata truncated: the jar yields more than {} MiB of mods",
                    MAX_OUTPUT_BYTES >> 20
                );
            }
            let service = reading
                .services
                .filter(|_| zip.index_for_name(TRANSFORMATION_SERVICE).is_some());
            // It starts even if the only mod that it declares is for Fabric.
            if let Some(format) = service
                && !mods.is_empty()
                && !mods
                    .iter()
                    .any(|m| matches!(m.format, MetaFormat::Forge | MetaFormat::NeoForge))
            {
                mods.truncate(1);
                mods[0].format = format;
            }
            // The mod that a service finds inside its own jar is checked like any other.
            let finds = LOCATOR_SERVICES
                .iter()
                .any(|s| zip.index_for_name(s).is_some());
            for m in &mut mods {
                m.file = file.to_owned();
                m.enabled = enabled;
                // Nobody checks what it asks for. It keeps its id: other mods can look for it.
                if service.is_some() && !(finds && (budget.library || m.is_library())) {
                    m.depends.clear();
                    m.breaks.clear();
                    m.conflicts.clear();
                }
            }
            JarMeta::Mods {
                mods,
                // Everybody uses the classes of a library: a crash in them is not its fault.
                packages: if budget.library {
                    Vec::new()
                } else {
                    class_packages(&zip)
                },
            }
        }
        Err(e) => JarMeta::Corrupt {
            file: file.into(),
            enabled,
            error: e.to_string(),
        },
    }
}

/// Packages (up to 3 levels) of the jar's classes, without those of nested jars.
fn class_packages<R: Read + Seek>(zip: &zip::ZipArchive<R>) -> Vec<String> {
    let mut out: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| n.ends_with(".class") && !n.starts_with("META-INF/"))
        .filter_map(|n| {
            let (dir, _) = n.rsplit_once('/')?;
            let parts: Vec<&str> = dir.split('/').take(3).collect();
            // Old mods use short ones (`am2.items`); one like `com` alone says nothing.
            (parts.len() > 1 || parts[0].len() > 3).then(|| parts.join("."))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Attributes of `MANIFEST.MF` that only Forge before 1.13 reads: a jar with one may have a part
/// for it without any `@Mod` class.
const OLD_FORGE_ATTRIBUTES: [&str; 3] = ["FMLCorePlugin", "TweakClass", "FMLAT"];

/// Does the manifest have one of [`OLD_FORGE_ATTRIBUTES`]? `None` if it cannot be read whole.
fn old_forge_attribute<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Option<bool> {
    let Some(l) = read_raw(zip, "META-INF/MANIFEST.MF", MAX_ENTRY_BYTES) else {
        return Some(false);
    };
    let text = String::from_utf8_lossy(&l.bytes);
    (l.cabe && l.completa).then(|| {
        text.lines()
            .any(|l| OLD_FORGE_ATTRIBUTES.iter().any(|a| l.starts_with(a)))
    })
}

/// Are all the `@Mod` classes of the jar (at least one) for Forge 1.13 or later? When in doubt
/// (something that cannot be read, clues of an old part), no. It reads classes up to `left` bytes,
/// adding what they take up compressed and decompressed: many entries can point to the same huge
/// data, or to data that decompresses to nothing.
fn only_modern_forge<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, mut left: u64) -> bool {
    if old_forge_attribute(zip) != Some(false) {
        return false;
    }
    let mut modern = false;
    for i in 0..zip.len() {
        let Ok(f) = zip.by_index(i) else {
            return false;
        };
        if !f.name().is_ok_and(|n| n.ends_with(".class")) {
            continue;
        }
        let Some(rest) = left.checked_sub(f.compressed_size()) else {
            return false;
        };
        let mut class = Vec::new();
        if f.take(rest + 1).read_to_end(&mut class).is_err() {
            return false;
        }
        let Some(rest) = rest.checked_sub(class.len() as u64) else {
            return false;
        };
        left = rest;
        match mod_class(&class) {
            None => {}
            Some(true) => modern = true,
            Some(false) => return false,
        }
    }
    modern
}

/// Is the class a mod for Forge 1.13 or later? `None` if it is not a mod; `false` if it is for an
/// older one or it cannot be told.
///
/// The annotation is the same in both, but up to 1.12 the id goes in `modid` (mandatory) and
/// since 1.13 it is the only value, `value`. Forge 1.12.2 tells them apart like this too
/// (`FMLModContainer.sanityCheckModId`).
fn mod_class(class: &[u8]) -> Option<bool> {
    let has = |text: &str| memchr::memmem::find(class, text.as_bytes()).is_some();
    if has("Lcpw/mods/fml/common/Mod;") {
        return Some(false);
    }
    if !has("Lnet/minecraftforge/fml/common/Mod;") {
        // NeoForge never existed for those versions.
        return has("Lnet/neoforged/fml/common/Mod;").then_some(true);
    }
    // An annotation is: type, number of values and, for each one, its name and a tag (`s`: text).
    let modern = || {
        let ty = utf8_index(class, "Lnet/minecraftforge/fml/common/Mod;")?;
        let value = utf8_index(class, "value")?;
        let mut bytes = [0, 0, 0, 1, 0, 0, b's'];
        bytes[..2].copy_from_slice(&ty.to_be_bytes());
        bytes[4..6].copy_from_slice(&value.to_be_bytes());
        memchr::memmem::find(class, &bytes)
    };
    if modern().is_some() {
        Some(true)
    } else {
        // Without the mandatory `modid` it only mentions the type.
        has("modid").then_some(false)
    }
}

/// Position of a text in the constant pool of a class. `None` if it is not there or the pool is
/// not understood.
fn utf8_index(class: &[u8], text: &str) -> Option<u16> {
    let u16_at = |i: usize| Some(u16::from_be_bytes(class.get(i..i + 2)?.try_into().ok()?));
    if !class.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]) {
        return None;
    }
    let count = u16_at(8)?;
    let (mut index, mut at) = (1u16, 10usize);
    while index < count {
        let (size, slots) = match class.get(at)? {
            1 => {
                let len = usize::from(u16_at(at + 1)?);
                if class.get(at + 3..at + 3 + len)? == text.as_bytes() {
                    return Some(index);
                }
                (3 + len, 1)
            }
            3 | 4 | 9..=12 | 17 | 18 => (5, 1),
            // `long` and `double` take two positions.
            5 | 6 => (9, 2),
            7 | 8 | 16 | 19 | 20 => (3, 1),
            15 => (4, 1),
            _ => return None,
        };
        at += size;
        index = index.checked_add(slots)?;
    }
    None
}

/// What reading an entry gave.
struct Lectura {
    /// What was decompressed, also when the read failed halfway.
    bytes: Vec<u8>,
    /// Whether what was read fits in the cap.
    cabe: bool,
    /// Whether it was read to the end without error (a broken CRC fails on the last byte).
    completa: bool,
}

/// Reads an entry decompressing at most `limit + 1` bytes. `None` if the entry does not exist
/// or cannot be opened. If the read fails, it still returns what it decompressed before failing
/// so that the caller can charge for it.
fn read_raw<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Option<Lectura> {
    let f = zip.by_name(name).ok()?;
    let mut bytes = Vec::new();
    let completa = f.take(limit + 1).read_to_end(&mut bytes).is_ok();
    let cabe = bytes.len() as u64 <= limit;
    Some(Lectura {
        bytes,
        cabe,
        completa,
    })
}

/// Reads a metadata file; those from nested jars (`depth > 0`) spend from the text budget and,
/// if it does not fit in what is left, they are ignored. A rejected file, or one that fails to
/// read (broken CRC), also spends what was decompressed, or a jar with hundreds of huge files
/// would be decompressed whole.
fn read_text<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    name: &str,
    depth: u32,
    budget: &mut Budget,
) -> Option<String> {
    let limit = if depth == 0 {
        MAX_ENTRY_BYTES
    } else {
        MAX_ENTRY_BYTES.min(budget.text)
    };
    if limit == 0 {
        return None;
    }
    let lectura = read_raw(zip, name, limit)?;
    if depth > 0 {
        budget.text = budget.text.saturating_sub(lectura.bytes.len() as u64);
    }
    (lectura.cabe && lectura.completa).then(|| String::from_utf8_lossy(&lectura.bytes).into_owned())
}

/// Services of Forge and NeoForge that find mods. Both start a jar of `mods/` with a service of
/// theirs before looking for mods, and do not look for them in it: what it carries is only loaded
/// if its own code hands it over, and that is what these are for.
const LOCATOR_SERVICES: [&str; 5] = [
    "META-INF/services/net.minecraftforge.forgespi.locating.IModLocator",
    "META-INF/services/net.minecraftforge.forgespi.locating.IDependencyLocator",
    "META-INF/services/net.neoforged.neoforgespi.locating.IModLocator",
    "META-INF/services/net.neoforged.neoforgespi.locating.IDependencyLocator",
    "META-INF/services/net.neoforged.neoforgespi.locating.IModFileCandidateLocator",
];

/// The service of ModLauncher that changes classes: see [`LoaderReading::services`].
const TRANSFORMATION_SERVICE: &str =
    "META-INF/services/cpw.mods.modlauncher.api.ITransformationService";

/// An attribute of a `MANIFEST.MF`, already without its line cuts.
fn attribute<'a>(manifest: &'a str, name: &str) -> Option<&'a str> {
    manifest
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim)
}

/// What a mod covers for others: its id and what it provides.
fn covered(m: ModMeta) -> impl Iterator<Item = (String, String)> {
    std::iter::once((m.id, m.version)).chain(m.provides)
}

/// Puts in `owner` the mods of one of its nested jars.
fn carry(owner: &mut ModMeta, mods: Vec<ModMeta>, budget: &mut Budget) {
    for mut m in mods {
        let chosen = match owner.format {
            MetaFormat::Fabric => m.format == MetaFormat::Fabric,
            MetaFormat::Quilt => matches!(m.format, MetaFormat::Fabric | MetaFormat::Quilt),
            MetaFormat::Forge | MetaFormat::NeoForge => false,
        };
        if !chosen {
            owner.provides.extend(covered(m));
            continue;
        }
        let ids =
            std::iter::once((&m.id, &m.version)).chain(m.provides.iter().map(|(i, v)| (i, v)));
        let ids = cobrar_provides(ids.map(|(i, v)| (i.clone(), v.clone())), budget);
        owner.provides.extend(ids);
        let inner = std::mem::take(&mut m.nested);
        owner.nested.push(m);
        owner.nested.extend(inner);
    }
}

/// The mods of a library jar: one without mods of its own that carries them nested (Kotlin for
/// Forge). It is known by its module name, as Forge does to group its copies, and the nested
/// mods are only provided, like those of any other jar. With the id of a nested one, a copy of
/// that mod in `mods/` would be a duplicate, and Forge takes one of the two and starts.
///
/// There is one for each format, so that only what the loader reads counts; Forge and NeoForge
/// do not read those of Fabric and Quilt. If it carries a single mod, that one's rules are the
/// jar's too: nobody else would look at them.
fn library_mods(
    file: &str,
    manifest: &str,
    nested: Vec<ModMeta>,
    budget: &mut Budget,
) -> Vec<ModMeta> {
    let id = attribute(manifest, "Automatic-Module-Name").unwrap_or(file);
    let version = attribute(manifest, "Implementation-Version");
    let mut out: Vec<ModMeta> = Vec::new();
    for m in nested {
        if !matches!(m.format, MetaFormat::Forge | MetaFormat::NeoForge) {
            continue;
        }
        if let Some(library) = out.iter_mut().find(|l| l.format == m.format) {
            library.name = None;
            library.depends.clear();
            library.breaks.clear();
            library.conflicts.clear();
            library.provides.extend(covered(m));
            continue;
        }
        let version = version.unwrap_or(&m.version).to_owned();
        if !budget.cobrar_mod(id, &version, None) {
            break;
        }
        let mut library = new_meta(m.format, id, &version);
        library.name = m.name.clone();
        library.depends = m.depends.clone();
        library.breaks = m.breaks.clone();
        library.conflicts = m.conflicts.clone();
        library.provides = covered(m).collect();
        out.push(library);
    }
    out
}

/// The mods of a jar called `file`, with what its nested jars provide.
fn mods_in<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    file: &str,
    depth: u32,
    budget: &mut Budget,
) -> Vec<ModMeta> {
    let mut out = Vec::new();
    // Each one with the formats that carry it: a jar can be for several loaders.
    let mut nested_paths: BTreeMap<String, Vec<MetaFormat>> = BTreeMap::new();
    let mut carries = |path: String, formats: &[MetaFormat]| {
        let known = nested_paths.entry(path).or_default();
        let new = formats.iter().filter(|f| !known.contains(f));
        known.extend(new.copied().collect::<Vec<_>>());
    };
    const JARJAR: [MetaFormat; 2] = [MetaFormat::Forge, MetaFormat::NeoForge];
    if let Some(text) = read_text(zip, "fabric.mod.json", depth, budget)
        && let Some((m, jars)) = parse_fabric(&text, budget)
    {
        out.push(m);
        jars.into_iter()
            .for_each(|p| carries(p, &[MetaFormat::Fabric]));
    }
    if let Some(text) = read_text(zip, "quilt.mod.json", depth, budget)
        && let Some((m, jars)) = parse_quilt(&text, budget)
    {
        out.push(m);
        jars.into_iter()
            .for_each(|p| carries(p, &[MetaFormat::Quilt]));
    }
    // A manifest cuts its lines at 72 bytes and goes on in the next one, after a space.
    let manifest = read_text(zip, "META-INF/MANIFEST.MF", depth, budget)
        .unwrap_or_default()
        .replace("\r\n ", "")
        .replace("\n ", "");
    for (name, format) in [
        ("META-INF/neoforge.mods.toml", MetaFormat::NeoForge),
        ("META-INF/mods.toml", MetaFormat::Forge),
    ] {
        if let Some(text) = read_text(zip, name, depth, budget) {
            out.extend(parse_mods_toml(
                &text,
                format,
                attribute(&manifest, "Implementation-Version"),
                budget,
            ));
        }
    }
    if let Some(text) = read_text(zip, "META-INF/jarjar/metadata.json", depth, budget)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
    {
        for j in v["jars"].as_array().into_iter().flatten() {
            if let Some(p) = j["path"].as_str() {
                carries(p.to_owned(), &JARJAR);
            }
        }
    }
    let locates = LOCATOR_SERVICES
        .iter()
        .any(|s| zip.index_for_name(s).is_some());
    // Where Connector 1.x and Koremods say that their mod is; Connector 2.0 uses the list of jarjar.
    for name in ["Embedded-Dependencies-Mod", "Additional-Dependencies-Mod"] {
        if locates && let Some(p) = attribute(&manifest, name) {
            carries(p.to_owned(), &JARJAR);
        }
    }
    // Forge ignores a jar without mods unless it says what it is or it is a service that finds
    // them; a nested one is a library.
    let loads =
        !out.is_empty() || depth > 0 || locates || attribute(&manifest, "FMLModType").is_some();
    if depth < MAX_NESTING && loads {
        let mut nested = Vec::new();
        for (p, formats) in nested_paths {
            if budget.jars == 0 {
                break;
            }
            budget.jars -= 1;
            let Some(lectura) = read_raw(zip, &p, budget.bytes) else {
                continue;
            };
            // What was decompressed spends from the cap even if it is rejected or fails (broken
            // CRC): otherwise, 256 names pointing to the same huge data decompressed it whole 256
            // times.
            budget.bytes = budget.bytes.saturating_sub(lectura.bytes.len() as u64);
            if !(lectura.cabe && lectura.completa) {
                continue;
            }
            // The records it declares spend from their cap before it is opened, also if they do not
            // fit: from then on nothing else is opened.
            let registros = registros_declarados(&lectura.bytes);
            let caben = registros <= budget.entries;
            budget.entries = budget.entries.saturating_sub(registros);
            if !caben {
                continue;
            }
            let Ok(mut inner) = open_jar(Cursor::new(lectura.bytes)) else {
                continue;
            };
            nested.push((formats, mods_in(&mut inner, &p, depth + 1, budget)));
        }
        if out.is_empty() {
            let nested = nested.into_iter().flat_map(|(_, mods)| mods).collect();
            out = library_mods(file, &manifest, nested, budget);
            budget.library |= depth == 0 && !out.is_empty();
            return out;
        }
        // One with the metadata of Fabric that in Forge is a service which finds its own mods.
        let forge = |m: &ModMeta| matches!(m.format, MetaFormat::Forge | MetaFormat::NeoForge);
        if locates && !out.iter().any(forge) {
            let mut found = Vec::new();
            for (_, mods) in &mut nested {
                let (own, rest) = std::mem::take(mods).into_iter().partition(forge);
                *mods = rest;
                found.extend::<Vec<_>>(own);
            }
            out.extend(library_mods(file, &manifest, found, budget));
        }
        // Nested content is covered by the main mod of the format that carries it.
        for (formats, mods) in nested {
            let mut owners: Vec<usize> = formats
                .iter()
                .filter_map(|f| out.iter().position(|m| m.format == *f))
                .collect();
            owners.sort_unstable();
            owners.dedup();
            if owners.is_empty() {
                owners.push(0);
            }
            // Each copy counts for what a jar can take up.
            let last = owners.pop();
            for i in owners {
                let copy = mods
                    .iter()
                    .map_while(|m| budget.cobrar_copia(m).then(|| m.clone()));
                let copy = copy.collect();
                carry(&mut out[i], copy, budget);
            }
            if let Some(i) = last {
                carry(&mut out[i], mods, budget);
            }
        }
    }
    out
}

/// Central directory records that the zip crate can hold when opening `bytes`: the largest
/// number declared by any end of directory, zip32 or zip64 (the crate tries all it finds if the
/// first ones fail), without exceeding what fits in `bytes` (46 bytes each, at minimum).
fn registros_declarados(bytes: &[u8]) -> u64 {
    let leer = |i: usize, n: usize| {
        bytes.get(i..i + n).map_or(0, |b| {
            b.iter().rev().fold(0u64, |v, &x| (v << 8) | u64::from(x))
        })
    };
    let zip32 = memchr::memmem::find_iter(bytes, b"PK\x05\x06")
        .map(|i| leer(i + 8, 2).max(leer(i + 10, 2)));
    let zip64 = memchr::memmem::find_iter(bytes, b"PK\x06\x06")
        .map(|i| leer(i + 24, 8).max(leer(i + 32, 8)));
    zip32
        .chain(zip64)
        .max()
        .unwrap_or(0)
        .min(bytes.len() as u64 / 46)
}

fn new_meta(format: MetaFormat, id: &str, version: &str) -> ModMeta {
    ModMeta {
        file: String::new(),
        enabled: true,
        format,
        id: id.to_owned(),
        version: version.to_owned(),
        name: None,
        provides: Vec::new(),
        depends: Vec::new(),
        breaks: Vec::new(),
        conflicts: Vec::new(),
        nested: Vec::new(),
    }
}

/// Where a Fabric mod runs: `environment` in its `fabric.mod.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FabricSide {
    Client,
    Server,
    /// `"*"`, or no `environment`.
    Both,
}

/// `environment` of the jar's own `fabric.mod.json` (nested jars are not looked at).
/// `None` when the jar has none or cannot be read: not a Fabric mod.
pub fn fabric_side(path: &Path) -> Option<FabricSide> {
    let file = std::fs::File::open(path).ok()?;
    let mut zip = open_jar(file).ok()?;
    let text = read_text(&mut zip, "fabric.mod.json", 0, &mut Budget::new())?;
    let v = lenient_json(&text)?;
    Some(match v.get("environment").and_then(Value::as_str) {
        Some("client") => FabricSide::Client,
        Some("server") => FabricSide::Server,
        _ => FabricSide::Both,
    })
}

/// Whether the jar brings blocks or items of its own: the game needs a model for each one, in
/// `assets/<mod>/`. The world registers them, so whoever joins needs the mod too; libraries and
/// mods that only change the interface or the performance have none. Models under `minecraft` are
/// textures for what the game already has. Nested jars are not looked at.
pub fn adds_blocks_or_items(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(zip) = open_jar(file) else {
        return false;
    };
    zip.file_names().flatten().any(|name| {
        let Some((space, rest)) = name.strip_prefix("assets/").and_then(|n| n.split_once('/'))
        else {
            return false;
        };
        space != "minecraft"
            && rest.ends_with(".json")
            && ["blockstates/", "models/item/", "items/"]
                .iter()
                .any(|dir| rest.starts_with(dir))
    })
}

/// Fabric accepts stray control characters in the JSON, also raw line breaks inside a text: they
/// become spaces, which between values are the same.
fn lenient_json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok().or_else(|| {
        let clean: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        serde_json::from_str(&clean).ok()
    })
}

fn fabric_rules(v: &Value, budget: &mut Budget) -> Vec<Rule> {
    let Some(obj) = v.as_object() else {
        return Vec::new();
    };
    obj.iter()
        .map(|(id, preds)| Rule {
            id: id.clone(),
            versions: match preds {
                Value::String(s) => vec![s.clone()],
                Value::Array(a) => a
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect(),
                _ => vec!["*".into()],
            },
            maven: false,
        })
        .take_while(|r| budget.cobrar_regla(r))
        .collect()
}

/// What `provides` covers, charged: the version is copied into each one.
fn cobrar_provides(
    provides: impl Iterator<Item = (String, String)>,
    budget: &mut Budget,
) -> Vec<(String, String)> {
    provides
        .take_while(|(id, v)| budget.cobrar::<(String, String)>(id.len() + v.len()))
        .collect()
}

fn parse_fabric(text: &str, budget: &mut Budget) -> Option<(ModMeta, Vec<String>)> {
    let v = lenient_json(text)?;
    let id = v["id"].as_str()?;
    let version = v["version"].as_str().unwrap_or("");
    let name = v["name"].as_str();
    if !budget.cobrar_mod(id, version, name) {
        return None;
    }
    let mut m = new_meta(MetaFormat::Fabric, id, version);
    m.name = name.map(str::to_owned);
    let provides = v["provides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str())
        .map(|p| (p.to_owned(), m.version.clone()));
    m.provides = cobrar_provides(provides, budget);
    m.depends = fabric_rules(&v["depends"], budget);
    m.breaks = fabric_rules(&v["breaks"], budget);
    m.conflicts = fabric_rules(&v["conflicts"], budget);
    let jars = v["jars"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|j| j["file"].as_str().map(str::to_owned))
        .collect();
    Some((m, jars))
}

/// The other ids that the Fabric or Quilt mod of a jar declares as its own (`provides`), without
/// those of the jars it carries: the loader does not start with another jar of one of them.
pub(crate) fn own_provides(path: &Path, format: MetaFormat) -> Vec<(String, String)> {
    let budget = &mut Budget::new();
    let mut read = || {
        let mut zip = open_jar(std::fs::File::open(path).ok()?).ok()?;
        let mut text = |name| read_text(&mut zip, name, 0, budget);
        match format {
            MetaFormat::Fabric => text("fabric.mod.json").and_then(|t| parse_fabric(&t, budget)),
            MetaFormat::Quilt => text("quilt.mod.json").and_then(|t| parse_quilt(&t, budget)),
            MetaFormat::Forge | MetaFormat::NeoForge => None,
        }
    };
    read().map_or_else(Vec::new, |(m, _)| m.provides)
}

/// The mods that the `mcmod.info` of a jar names, for a Forge that ignores `mods.toml`. It only
/// describes them: the id that counts is the one of their `@Mod` class. It is good to recognize two
/// copies of a mod, not to say what is wrong with one.
pub(crate) fn described_mods(path: &Path, file: &str) -> Vec<ModMeta> {
    let budget = &mut Budget::new();
    let text = std::fs::File::open(path)
        .ok()
        .and_then(|f| open_jar(f).ok())
        .and_then(|mut zip| read_text(&mut zip, "mcmod.info", 0, budget));
    let Some(info) = text.and_then(|t| lenient_json(&t)) else {
        return Vec::new();
    };
    // Its first form is only the list.
    let list = info.as_array().or_else(|| info["modList"].as_array());
    list.into_iter()
        .flatten()
        .filter_map(|m| Some((m["modid"].as_str()?, m["version"].as_str().unwrap_or(""))))
        // The one of the Forge template, which many authors left there.
        .filter(|(id, _)| !id.is_empty() && *id != "examplemod")
        .map_while(|(id, version)| {
            let fits = budget.cobrar_mod(id, version, None);
            fits.then(|| ModMeta {
                file: file.to_owned(),
                ..new_meta(MetaFormat::Forge, id, version)
            })
        })
        .collect()
}

/// Changes in `jars` what `config/fabric_loader_dependencies.json` changes in Fabric: a pack uses
/// it so that a mod does not ask for another one, or goes with one that it rejects.
pub(crate) fn override_dependencies(jars: &mut [JarMeta], game_dir: &Path) {
    override_dependencies_from(
        jars,
        &game_dir.join("config/fabric_loader_dependencies.json"),
    );
}

/// Like [`override_dependencies`], with that file in another place.
pub(crate) fn override_dependencies_from(jars: &mut [JarMeta], path: &Path) {
    let mut text = String::new();
    let read =
        std::fs::File::open(path).and_then(|f| f.take(MAX_ENTRY_BYTES).read_to_string(&mut text));
    let Some(v) = (read.ok()).and_then(|_| lenient_json(text.trim_start_matches('\u{feff}')))
    else {
        return;
    };
    let budget = &mut Budget::new();
    let mods = jars.iter_mut().flat_map(|j| match j {
        JarMeta::Mods { mods, .. } => mods.as_mut_slice(),
        JarMeta::Corrupt { .. } => &mut [],
    });
    for m in mods.filter(|m| m.format == MetaFormat::Fabric) {
        let changes = &v["overrides"][m.id.as_str()];
        for (kind, rules) in [
            ("depends", &mut m.depends),
            ("breaks", &mut m.breaks),
            ("conflicts", &mut m.conflicts),
        ] {
            // Without a sign it replaces them all and the other two do not count. What `+` adds
            // goes with what the mod already asks for.
            if changes[kind].is_object() {
                *rules = fabric_rules(&changes[kind], budget);
                continue;
            }
            rules.retain(|r| changes[format!("-{kind}")].get(&r.id).is_none());
            rules.extend(fabric_rules(&changes[format!("+{kind}")], budget));
        }
    }
}

/// An entry of Quilt's `depends`/`breaks`: a bare id or an object.
fn quilt_rule(v: &Value) -> Option<(Rule, bool)> {
    if let Some(s) = v.as_str() {
        let (id, _) = s.split_once('@').unwrap_or((s, ""));
        let id = id.split_once(':').map_or(id, |(_, i)| i);
        return Some((
            Rule {
                id: id.to_owned(),
                versions: Vec::new(),
                maven: false,
            },
            false,
        ));
    }
    let id = v["id"].as_str()?;
    let id = id.split_once(':').map_or(id, |(_, i)| i);
    let versions = match &v["versions"] {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect(),
        Value::Object(o) => o
            .get("any")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let optional = v["optional"].as_bool().unwrap_or(false) || !v["unless"].is_null();
    Some((
        Rule {
            id: id.to_owned(),
            versions,
            maven: false,
        },
        optional,
    ))
}

fn parse_quilt(text: &str, budget: &mut Budget) -> Option<(ModMeta, Vec<String>)> {
    let v = lenient_json(text)?;
    let q = &v["quilt_loader"];
    let id = q["id"].as_str()?;
    let version = q["version"].as_str().unwrap_or("");
    let name = q["metadata"]["name"].as_str();
    if !budget.cobrar_mod(id, version, name) {
        return None;
    }
    let mut m = new_meta(MetaFormat::Quilt, id, version);
    m.name = name.map(str::to_owned);
    // An object may carry its own version; if not, it is the mod's (RFC 0002).
    let provides = q["provides"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let id = p.as_str().or_else(|| p["id"].as_str())?;
            let id = id.split_once(':').map_or(id, |(_, i)| i);
            let version = p["version"].as_str().unwrap_or(&m.version);
            Some((id.to_owned(), version.to_owned()))
        });
    m.provides = cobrar_provides(provides, budget);
    for d in q["depends"].as_array().into_iter().flatten() {
        if let Some((r, optional)) = quilt_rule(d)
            && !optional
        {
            if !budget.cobrar_regla(&r) {
                break;
            }
            m.depends.push(r);
        }
    }
    for d in q["breaks"].as_array().into_iter().flatten() {
        if let Some((r, _)) = quilt_rule(d) {
            if !budget.cobrar_regla(&r) {
                break;
            }
            m.breaks.push(r);
        }
    }
    let jars = q["jars"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|j| j.as_str().map(str::to_owned))
        .collect();
    Some((m, jars))
}

/// The TOML with a space in place of each raw line break inside a `"…"` or `'…'`: what it says is
/// the same for the Doctor, and the rest is left as it was, so what else is wrong still is.
fn without_line_breaks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // What is open: a text, by its quotes, or a comment.
    let mut open: Option<&str> = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let mut len = c.len_utf8();
        match open {
            None => {
                open = ["\"\"\"", "'''", "\"", "'", "#"]
                    .into_iter()
                    .find(|s| rest.starts_with(s));
                len = open.map_or(len, str::len);
            }
            Some("#") => {
                if c == '\n' {
                    open = None;
                }
            }
            Some(quotes) if rest.starts_with(quotes) => {
                len = quotes.len();
                // A block can end in one or two quotes of its own, before those that close it.
                if len == 3 {
                    len += rest[3..].chars().take(2).take_while(|q| *q == c).count();
                }
                open = None;
            }
            // What is escaped does not close the text; a line break cannot be.
            Some("\"" | "\"\"\"") if c == '\\' => {
                len += rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            Some("\"" | "'") if matches!(c, '\r' | '\n') => {
                out.push(' ');
                rest = &rest[len..];
                continue;
            }
            Some(_) => {}
        }
        out.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    out
}

fn parse_mods_toml(
    text: &str,
    format: MetaFormat,
    manifest: Option<&str>,
    budget: &mut Budget,
) -> Vec<ModMeta> {
    let mut doc = toml::from_str::<toml::Table>(text);
    if doc.is_err() && budget.line_breaks {
        doc = toml::from_str(&without_line_breaks(text));
    }
    let Ok(doc) = doc else {
        return Vec::new();
    };
    let deps = doc.get("dependencies").and_then(|d| d.as_table());
    let mut out = Vec::new();
    for m in doc
        .get("mods")
        .and_then(|m| m.as_array())
        .into_iter()
        .flatten()
    {
        let Some(id) = m.get("modId").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut version = m.get("version").and_then(|v| v.as_str()).unwrap_or("");
        if version.contains("${file.jarVersion}") {
            version = manifest.unwrap_or("");
        }
        let name = m.get("displayName").and_then(|v| v.as_str());
        if !budget.cobrar_mod(id, version, name) {
            break;
        }
        let mut meta = new_meta(format, id, version);
        meta.name = name.map(str::to_owned);
        // The loader does not know this key: Connector reads it, for the Fabric mods.
        let provides = m
            .get("provides")
            .and_then(|p| p.as_array())
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str())
            .map(|p| (p.to_owned(), version.to_owned()));
        meta.provides = cobrar_provides(provides, budget);
        for d in deps
            .and_then(|d| d.get(id))
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
        {
            let dep_id = d.get("modId").and_then(|v| v.as_str());
            let range = d.get("versionRange").and_then(|v| v.as_str()).unwrap_or("");
            // What is skipped is charged too: with a repeated `modId` in the `[[mods]]` these
            // entries are walked N × M times.
            let texto = dep_id.map_or(0, str::len) + std::mem::size_of::<String>() + range.len();
            if !budget.cobrar::<Rule>(texto) {
                break;
            }
            let Some(dep_id) = dep_id else {
                continue;
            };
            // Only what affects the client.
            if d.get("side").and_then(|v| v.as_str()) == Some("SERVER") {
                continue;
            }
            let rule = Rule {
                id: dep_id.to_owned(),
                versions: vec![range.to_owned()],
                maven: true,
            };
            let kind = d
                .get("type")
                .and_then(|v| v.as_str())
                .map(str::to_ascii_lowercase);
            match kind.as_deref() {
                Some("required") => meta.depends.push(rule),
                Some("incompatible") => meta.breaks.push(rule),
                Some("discouraged") => meta.conflicts.push(rule),
                Some("optional") => meta.breaks.extend(outside(rule)),
                Some(_) => {}
                // In `neoforge.mods.toml` the default value is `required`.
                None if format == MetaFormat::NeoForge => meta.depends.push(rule),
                None => match d.get("mandatory").and_then(|v| v.as_bool()) {
                    Some(true) => meta.depends.push(rule),
                    Some(false) => meta.breaks.extend(outside(rule)),
                    None => {}
                },
            }
        }
        out.push(meta);
    }
    out
}

/// An optional dependency can be missing, but Forge does not start if it is there in another version:
/// the versions outside its range are the ones that `rule` breaks with. `None` if every version is
/// accepted or it is more than one range.
fn outside(rule: Rule) -> Option<Rule> {
    let range = rule.versions.first()?.trim();
    let body = range.strip_prefix(['[', '('])?.strip_suffix([']', ')'])?;
    if body.contains(['[', '(', ']', ')']) {
        return None;
    }
    let (lo, hi) = body.split_once(',').unwrap_or((body, body));
    let (lo, hi) = (lo.trim(), hi.trim());
    let mut out = Vec::new();
    if !lo.is_empty() {
        out.push(format!(
            "(,{lo}{}",
            if range.starts_with('[') { ')' } else { ']' }
        ));
    }
    if !hi.is_empty() {
        out.push(format!(
            "{}{hi},)",
            if range.ends_with(']') { '(' } else { '[' }
        ));
    }
    (!out.is_empty()).then(|| Rule {
        versions: vec![out.join(",")],
        ..rule
    })
}

// --- check ---------------------------------------------------------------------------

/// Instance data to compare.
#[derive(Debug, Clone)]
pub struct Target<'a> {
    pub mc: &'a str,
    pub loader: LoaderKind,
    pub loader_version: Option<&'a str>,
}

pub(crate) fn is_before(mc: &str, limit: &str) -> bool {
    Version::parse(mc)
        .zip(Version::parse(limit))
        .is_some_and(|(a, b)| a < b)
}

/// Does this instance's Forge ignore `META-INF/mods.toml`? It reads it since 1.13 (Forge 24.0;
/// 25.0 is already for 1.13.2). Before, a mod is a class with `@Mod`, and `mcmod.info` only
/// describes it.
pub(crate) fn forge_ignores_toml(t: &Target) -> bool {
    t.loader == LoaderKind::Forge && is_before(t.mc, "1.13")
}

/// Ids that the platform provides, not a mod.
fn platform_version<'a>(id: &str, t: &Target<'a>) -> Option<Option<&'a str>> {
    let loader_ids: &[&str] = match t.loader {
        LoaderKind::Fabric => &["fabricloader", "fabric-loader"],
        LoaderKind::Quilt => &["quilt_loader", "fabricloader", "fabric-loader"],
        LoaderKind::Forge => &["forge", "fml"],
        // NeoForge 47.x (1.20.1) still presents itself as `forge`.
        LoaderKind::NeoForge if is_before(t.mc, "1.20.2") => &["neoforge", "forge", "fml"],
        LoaderKind::NeoForge => &["neoforge", "fml"],
        _ => &[],
    };
    if id == "minecraft" {
        Some(Some(t.mc))
    } else if loader_ids.contains(&id) {
        Some(t.loader_version)
    } else if matches!(t.loader, LoaderKind::Forge | LoaderKind::NeoForge)
        && matches!(id, "fabricloader" | "fabric-loader")
    {
        // Connector brings it and does not look at the version that a mod asks for.
        Some(None)
    } else if matches!(
        id,
        "java" | "javafml" | "lowcodefml" | "mixinextras" | "mixin"
    ) {
        // They are checked another way (Java) or come with the loader.
        Some(None)
    } else {
        None
    }
}

/// Does the loader accept the platform version `have` for `dep`? Forge and NeoForge have a
/// compatibility table (FML's `VersionSupportMatrix`): if the range does not include the real
/// version, they also try these.
fn platform_matches(dep: &Rule, have: &str, t: &Target) -> Option<bool> {
    let also: &[&str] = match (t.loader, t.mc, dep.id.as_str()) {
        // NeoForge 1.21.1 loads 1.21 mods.
        (LoaderKind::NeoForge, "1.21.1", "minecraft") => &["1.21"],
        (LoaderKind::NeoForge, "1.21.1", "neoforge") => &["21.0.166"],
        (LoaderKind::NeoForge, "1.21.8", "minecraft") => &["1.21.7"],
        (LoaderKind::NeoForge, "1.21.8", "neoforge") => &["21.7.26-beta"],
        // The first versions for 1.16.4 only had the ones of 1.16.3.
        (LoaderKind::Forge, "1.16.4", "minecraft") => &["1.16.3"],
        (LoaderKind::Forge, "1.16.4", "forge") => &["34.1.42"],
        (LoaderKind::Forge, "1.16.5", "minecraft") => &["1.16.3", "1.16.4"],
        (LoaderKind::Forge, "1.16.5", "forge") => &["34.1.42", "35.1.37"],
        (LoaderKind::Forge, "1.19.2", "minecraft") => &["1.19.1"],
        (LoaderKind::Forge, "1.19.2", "forge") => &["42.0.9"],
        (LoaderKind::Forge, "1.20.1", "forge") => &["47.1.79"],
        _ => &[],
    };
    match dep.matches(have) {
        Some(false) if dep.maven && also.iter().any(|v| dep.matches(v) == Some(true)) => Some(true),
        r => r,
    }
}

/// Is Sinytra Connector, which makes Forge and NeoForge load Fabric mods, among these mods? Its
/// id is `connectormod` in 1.x and `connector` in 2.x.
fn has_connector(all: &[&ModMeta], t: &Target) -> bool {
    all.iter().any(|m| {
        matches!(m.format, MetaFormat::Forge | MetaFormat::NeoForge)
            && format_loads(m.format, t, false, m)
            && std::iter::once(&m.id)
                .chain(m.provides.iter().map(|(id, _)| id))
                .any(|id| id == "connector" || id == "connectormod")
    })
}

/// The id with which Connector sees a Fabric mod: Forge does not allow `-`.
fn connector_id(id: &str) -> String {
    id.replace('-', "_")
}

/// The Forge mod that Connector takes for a Fabric one with another name, whatever its version
/// (its default `globalModAliases`).
fn connector_alias(id: &str) -> Option<&'static str> {
    match id {
        "cloth-config2" => Some("cloth_config"),
        "player-animator" => Some("playeranimator"),
        _ => None,
    }
}

/// Can the loader of the instance read this mod?
pub(crate) fn loads_here(input: &super::DoctorInput, meta: &ModMeta) -> bool {
    let target = Target {
        mc: input.mc.as_deref().unwrap_or(""),
        loader: input.loader,
        loader_version: input.loader_version.as_deref(),
    };
    let jars = input.jars.iter().flatten();
    let all: Vec<&ModMeta> = jars
        .filter_map(|j| match j {
            JarMeta::Mods { mods, .. } => Some(mods),
            JarMeta::Corrupt { .. } => None,
        })
        .flatten()
        .filter(|m| m.enabled)
        .collect();
    format_loads(meta.format, &target, has_connector(&all, &target), meta)
}

/// Those of `mods` that the loader of the instance can read and are for its game version.
pub(crate) fn only_loaded(mut mods: Vec<ModMeta>, t: &Target) -> Vec<ModMeta> {
    let connector = has_connector(&mods.iter().collect::<Vec<_>>(), t);
    mods.retain(|m| format_loads(m.format, t, connector, m));
    let off: BTreeSet<String> = (mods.iter().filter(|m| is_off_platform(m, t)))
        .map(|m| m.file.clone())
        .collect();
    mods.retain(|m| !off.contains(&m.file));
    mods
}

/// Is it made for another game or loader version?
fn is_off_platform(m: &ModMeta, t: &Target) -> bool {
    m.depends.iter().any(|d| {
        matches!(platform_version(&d.id, t), Some(Some(have)) if platform_matches(d, have, t) == Some(false))
    })
}

/// Does the instance's loader load this format? `connector`: whether it has Connector.
fn format_loads(format: MetaFormat, t: &Target, connector: bool, meta: &ModMeta) -> bool {
    let mc = Version::parse(t.mc);
    let at_least = |v: &str| {
        mc.as_ref()
            .zip(Version::parse(v))
            .is_some_and(|(a, b)| *a >= b)
    };
    match (t.loader, format) {
        (LoaderKind::Fabric, MetaFormat::Fabric) => true,
        (LoaderKind::Quilt, MetaFormat::Fabric | MetaFormat::Quilt) => true,
        (LoaderKind::Forge, MetaFormat::Forge) => true,
        (LoaderKind::NeoForge, MetaFormat::NeoForge) => true,
        // NeoForge up to 1.20.4 reads mods.toml; those of Forge only on 1.20.1.
        (LoaderKind::NeoForge, MetaFormat::Forge) => {
            !at_least("1.20.5")
                && (!at_least("1.20.2")
                    || !meta.depends.iter().any(|d| d.id == "forge")
                    || meta.depends.iter().any(|d| d.id == "neoforge"))
        }
        // Connector does not read `quilt.mod.json`.
        (LoaderKind::Forge | LoaderKind::NeoForge, MetaFormat::Fabric) => connector,
        _ => false,
    }
}

fn loader_label(l: LoaderKind) -> &'static str {
    match l {
        LoaderKind::Fabric => "Fabric",
        LoaderKind::Quilt => "Quilt",
        LoaderKind::Forge => "Forge",
        LoaderKind::NeoForge => "NeoForge",
        _ => "this loader",
    }
}

fn mod_name(m: &ModMeta) -> String {
    m.name.clone().unwrap_or_else(|| m.id.clone())
}

/// Do Modrinth or CurseForge know it (`identified`)? Then another version can be looked up for
/// it.
fn is_known(identified: &[String], file: &str) -> bool {
    identified
        .iter()
        .any(|f| f == file.trim_end_matches(".disabled"))
}

fn fix_for_file(identified: &[String], file: &str, id: &str) -> FixAction {
    if is_known(identified, file) {
        FixAction::UpdateMod {
            mod_id: id.to_owned(),
            file_name: Some(file.to_owned()),
        }
    } else {
        FixAction::DisableMod {
            file_name: file.to_owned(),
        }
    }
}

/// Ids that Fabric and Quilt cannot leave out: what the mods in `mods/` ask for and, if it is nested,
/// what that one asks for in turn.
fn needed<'a>(loaded: &[&'a ModMeta]) -> BTreeSet<&'a str> {
    let mut nested: BTreeMap<&str, Vec<&ModMeta>> = BTreeMap::new();
    for n in loaded.iter().flat_map(|m| &m.nested) {
        nested.entry(&n.id).or_default().push(n);
    }
    let mut needed = BTreeSet::new();
    let mut asked: Vec<&Rule> = loaded.iter().flat_map(|m| &m.depends).collect();
    while let Some(rule) = asked.pop() {
        if needed.insert(rule.id.as_str()) {
            let carried = nested.remove(rule.id.as_str()).unwrap_or_default();
            asked.extend(carried.into_iter().flat_map(|n| &n.depends));
        }
    }
    needed
}

/// The active mods that really count for the diagnosis.
struct Counted<'a> {
    /// What the loader loads, without the duplicate copies that lose.
    loaded: Vec<&'a ModMeta>,
    /// Files in `loaded` made for another game or loader version.
    off_platform: BTreeSet<&'a str>,
    /// Ids present (with those they provide) and who provides them: what satisfies a dependency. It
    /// does not include the `off_platform` ones, unless all they need is a newer loader.
    present: BTreeMap<&'a str, Vec<(&'a str, &'a ModMeta)>>,
}

/// Which mods count and which ids are present, with the criteria of [`check`]: those of another
/// loader, the duplicate copies that lose and those made for another game version do not count.
/// The warnings about that are added to `out`.
fn count_mods<'a>(
    jars: &'a [JarMeta],
    t: &Target,
    identified: &[String],
    out: &mut Vec<Diagnosis>,
) -> Counted<'a> {
    let fix_for = |file: &str, id: &str| fix_for_file(identified, file, id);
    // 2. Which mods the loader really loads in each jar.
    let all: Vec<&ModMeta> = jars
        .iter()
        .filter_map(|j| match j {
            JarMeta::Mods { mods, .. } => Some(mods),
            JarMeta::Corrupt { .. } => None,
        })
        .flatten()
        .filter(|m| m.enabled)
        .collect();
    let mut by_file: BTreeMap<&str, Vec<&ModMeta>> = BTreeMap::new();
    for m in &all {
        by_file.entry(m.file.as_str()).or_default().push(m);
    }
    let connector = has_connector(&all, t);
    let native = |m: &ModMeta| m.format != MetaFormat::Fabric;
    let mut loaded: Vec<&ModMeta> = Vec::new();
    for (file, metas) in &by_file {
        let mut ok: Vec<&ModMeta> = metas
            .iter()
            .copied()
            .filter(|m| format_loads(m.format, t, connector, m))
            .collect();
        // Connector leaves alone a jar that the loader already reads.
        if connector && ok.iter().any(|m| native(m)) {
            ok.retain(|m| native(m));
        }
        if ok.is_empty() {
            let m = metas[0];
            out.push(
                Diagnosis::new(
                    "wrong_loader_mod",
                    Category::Loader,
                    Severity::Warning,
                    90,
                    "Mod for another loader",
                    format!(
                        "{file} is for another loader and this instance uses {}: the game starts without it. Download the version for {} or disable it.",
                        loader_label(t.loader),
                        loader_label(t.loader)
                    ),
                )
                .culprit((*file).to_owned())
                .param("mod_id", &m.id)
                .param("instance_loader", t.loader.as_str())
                .param("mod_file", file)
                .fix(fix_for(file, &m.id)),
            );
            continue;
        }
        // A multi-loader jar: the loader's own format wins. NeoForge has its own since 1.20.5.
        let own = match t.loader {
            LoaderKind::Quilt => Some(MetaFormat::Quilt),
            LoaderKind::NeoForge if is_before(t.mc, "1.20.5") => Some(MetaFormat::Forge),
            LoaderKind::NeoForge => Some(MetaFormat::NeoForge),
            _ => None,
        };
        let preferred = ok
            .iter()
            .copied()
            .filter(|m| Some(m.format) == own)
            .collect::<Vec<_>>();
        loaded.extend(if preferred.is_empty() { ok } else { preferred });
    }

    // Connector also leaves out a Fabric mod that the loader already has in another jar, and
    // always the original Fabric API: only the one made for Forge works.
    if connector {
        let mut ids: BTreeSet<String> = loaded
            .iter()
            .filter(|m| native(m))
            .flat_map(|m| std::iter::once(&m.id).chain(m.provides.iter().map(|(id, _)| id)))
            .map(|id| connector_id(id))
            .collect();
        ids.insert("fabric_api".to_owned());
        loaded.retain(|m| native(m) || !ids.contains(&connector_id(&m.id)));
    }

    // 3. Ids present (with version) and top-level duplicates.
    let mut losers: Vec<String> = Vec::new();
    let mut ids_seen: BTreeMap<&str, Vec<&ModMeta>> = BTreeMap::new();
    for m in &loaded {
        ids_seen.entry(m.id.as_str()).or_default().push(m);
    }
    for (id, ms) in ids_seen {
        let mut files: Vec<&ModMeta> = ms;
        files.dedup_by_key(|m| m.file.as_str());
        if files.len() < 2 {
            continue;
        }
        // Removing the oldest version is proposed; one that is not understood counts as the oldest
        // (and, on a tie, the name decides: total order).
        files.sort_by_cached_key(|m| (Version::parse(&m.version), m.file.as_str()));
        // Forge and NeoForge keep the newest for Maven, which is not always the last one here.
        if matches!(t.loader, LoaderKind::Forge | LoaderKind::NeoForge) {
            let kept = (1..files.len()).fold(0, |best, i| {
                if maven_cmp(&files[i].version, &files[best].version).is_ge() {
                    i
                } else {
                    best
                }
            });
            files[kept..].rotate_left(1);
        }
        let names: Vec<&str> = files.iter().map(|m| m.file.as_str()).collect();
        losers.extend(files[..files.len() - 1].iter().map(|m| m.file.clone()));
        // Connector keeps one of the copies of a Fabric mod, as Fabric does.
        let forge = matches!(t.loader, LoaderKind::Forge) && native(files[0]);
        out.push(
            Diagnosis::new(
                "duplicate_mods",
                Category::ModConflict,
                if forge { Severity::Critical } else { Severity::Warning },
                95,
                "Duplicate mods",
                format!(
                    "There are {} copies of '{}': {}. Keep only one; removing the oldest ({}) is proposed.",
                    files.len(),
                    mod_name(files[0]),
                    names.join(", "),
                    files[0].file
                ),
            )
            .culprit(id.to_owned())
            .param("mod_id", id)
            .param("files", names.join(", "))
            .fix(FixAction::DisableMod {
                file_name: files[0].file.clone(),
            }),
        );
    }

    // The loader keeps one copy: the others do not count for what follows.
    loaded.retain(|m| !losers.contains(&m.file));
    // A mod for another game or loader version does not load: only that is warned about, without
    // drawing more conclusions from its depends or breaks.
    let mut off_platform: BTreeSet<&str> = BTreeSet::new();
    // Those that a newer loader would not load either. The rest count for the mods that need them.
    let mut never_loads: BTreeSet<&str> = BTreeSet::new();
    for m in &loaded {
        for d in &m.depends {
            let Some(Some(have)) = platform_version(&d.id, t) else {
                continue;
            };
            if platform_matches(d, have, t) == Some(false) {
                off_platform.insert(&m.file);
                if !signatures::loader_is_old(&d.id, &d.expected(), have) {
                    never_loads.insert(&m.file);
                }
            }
        }
    }
    let mut present: BTreeMap<&str, Vec<(&str, &ModMeta)>> = BTreeMap::new();
    for m in loaded
        .iter()
        .filter(|m| !never_loads.contains(&m.file.as_str()))
    {
        present
            .entry(m.id.as_str())
            .or_default()
            .push((m.version.as_str(), m));
        for (pid, pv) in &m.provides {
            present
                .entry(pid.as_str())
                .or_default()
                .push((pv.as_str(), m));
        }
    }
    Counted {
        loaded,
        off_platform,
        present,
    }
}

/// Is `mod_id` among the mods that count (active, loaded by this loader, not a duplicate that
/// loses nor made for another game version), as its own id or a provided one? It is the same
/// thing [`check`] looks at to ask for a dependency.
pub(crate) fn is_present(jars: &[JarMeta], t: &Target, mod_id: &str) -> bool {
    count_mods(jars, t, &[], &mut Vec::new())
        .present
        .contains_key(mod_id)
}

/// Whether the mods that count (see [`is_present`]) bring all that the mod of `file` asks for,
/// itself active or not. `file` is its name without `.disabled`. `false` if its jar cannot be read.
pub(crate) fn has_dependencies(jars: &[JarMeta], t: &Target, file: &str) -> bool {
    let present = count_mods(jars, t, &[], &mut Vec::new()).present;
    let met = |dep: &Rule| {
        platform_version(&dep.id, t).is_some()
            || present
                .get(dep.id.as_str())
                .is_some_and(|p| p.iter().any(|(have, _)| dep.matches(have) != Some(false)))
    };
    jars.iter().any(|j| match j {
        JarMeta::Mods { mods, .. } => mods.iter().any(|m| {
            m.file.strip_suffix(".disabled").unwrap_or(&m.file) == file && m.depends.iter().all(met)
        }),
        JarMeta::Corrupt { .. } => false,
    })
}

/// Is the jar `file` no good for the mods that need it? With the criteria of [`check`], none of its
/// mods counts, or what the game loads of them is a version that one of `asking` does not accept. A
/// jar with no known mods is not judged.
pub(crate) fn does_not_serve(jars: &[JarMeta], t: &Target, file: &str, asking: &[ModMeta]) -> bool {
    let present = count_mods(jars, t, &[], &mut Vec::new()).present;
    let mods = jars.iter().find_map(|j| match j {
        JarMeta::Mods { mods, .. } if mods.iter().any(|m| m.file == file) => Some(mods),
        _ => None,
    });
    let Some(mods) = mods else {
        return false;
    };
    let gives = |id: &str| {
        mods.iter()
            .any(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id))
    };
    let refused = |d: &Rule| {
        let providers = present.get(d.id.as_str());
        providers.is_some_and(|p| p.iter().all(|(v, _)| d.matches(v) == Some(false)))
    };
    !mods.iter().any(|m| present.contains_key(m.id.as_str()))
        || asking
            .iter()
            .flat_map(|m| &m.depends)
            .any(|d| platform_version(&d.id, t).is_none() && gives(&d.id) && refused(d))
}

/// Looks for problems in the active mods. `identified` are the files that Modrinth or
/// CurseForge know (another version can be looked up for them).
pub fn check(jars: &[JarMeta], t: &Target, identified: &[String]) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    let known = |file: &str| is_known(identified, file);
    let fix_for = |file: &str, id: &str| fix_for_file(identified, file, id);

    // 1. Jars rotos.
    for j in jars {
        if let JarMeta::Corrupt {
            file,
            enabled: true,
            error,
        } = j
        {
            out.push(
                Diagnosis::new(
                    "corrupted_archive",
                    Category::CorruptedFile,
                    Severity::Critical,
                    95,
                    "Damaged mod file",
                    format!("{file} is not a valid jar (cut-off download or damaged file). Download it again or disable it."),
                )
                .culprit(file.clone())
                .param("mod_file", file)
                .param("error", error)
                .fix(FixAction::DisableMod { file_name: file.clone() }),
            );
        }
    }

    let Counted {
        loaded,
        off_platform,
        present,
    } = count_mods(jars, t, identified, &mut out);

    let mut asked: BTreeMap<&str, Vec<&Rule>> = BTreeMap::new();
    for rule in loaded.iter().flat_map(|m| &m.depends) {
        asked.entry(&rule.id).or_default().push(rule);
    }
    // Is it that mod itself that covers `id`, and not one nested in it? What is nested in one of Forge is
    // not known, so there only its own id counts.
    let nested: BTreeSet<(&str, &str, &str)> = (loaded.iter())
        .flat_map(|m| m.nested.iter().map(|n| (m.file.as_str(), n)))
        .flat_map(|(file, n)| {
            let provides = n.provides.iter().map(|(id, v)| (id.as_str(), v.as_str()));
            (std::iter::once((n.id.as_str(), n.version.as_str())).chain(provides))
                .map(move |(id, v)| (file, id, v))
        })
        .collect();
    let itself = |id: &str, version: &str, m: &ModMeta| {
        m.id == id && m.version == version
            || matches!(m.format, MetaFormat::Fabric | MetaFormat::Quilt)
                && !nested.contains(&(m.file.as_str(), id, version))
    };
    // Does that version go with all the mods in `mods/` that ask for `id`?
    let accepted = |id: &str, version: &str| {
        (asked.get(id).into_iter().flatten()).all(|r| r.matches(version) != Some(false))
    };
    let satisfied = |r: &Rule| match platform_version(&r.id, t) {
        Some(have) => have.is_none_or(|v| platform_matches(r, v, t) != Some(false)),
        None => (present.get(r.id.as_str()))
            .is_some_and(|c| c.iter().any(|(v, _)| r.matches(v) != Some(false))),
    };

    // 4. depends: plataforma, faltantes y versiones.
    for m in &loaded {
        // Fabric takes any copy of a mod whose dependencies are there, also one inside another jar.
        let takes = |(version, o): &(&str, &ModMeta)| {
            let loads = |n: &ModMeta| {
                n.id == m.id && n.version == *version && n.depends.iter().all(satisfied)
            };
            o.file != m.file
                && accepted(&m.id, version)
                && (itself(&m.id, version, o) || o.nested.iter().any(loads))
        };
        let another_copy = t.loader == LoaderKind::Fabric
            && (present.get(m.id.as_str())).is_some_and(|c| c.iter().any(takes));
        for dep in &m.depends {
            if let Some(platform) = platform_version(&dep.id, t) {
                let Some(have) = platform else { continue };
                let expected = dep.expected();
                if platform_matches(dep, have, t) == Some(false)
                    && signatures::loader_is_old(&dep.id, &expected, have)
                {
                    let d = signatures::old_loader(95, &dep.id, &mod_name(m), &expected, have);
                    out.push(d);
                } else if platform_matches(dep, have, t) == Some(false) {
                    let what = if dep.id == "minecraft" {
                        format!("Minecraft {}", dep.describe())
                    } else {
                        format!("{} {}", dep.id, dep.describe())
                    };
                    out.push(
                        Diagnosis::new(
                            "dependency_version_mismatch",
                            Category::MissingDependency,
                            Severity::Critical,
                            90,
                            "Mod for another version",
                            format!(
                                "'{}' ({}) asks for {what} and the instance has {have}.{}",
                                mod_name(m),
                                m.file,
                                if known(&m.file) {
                                    " Replacing it with the version for this instance is proposed."
                                } else {
                                    " Download the right version or disable it."
                                }
                            ),
                        )
                        .culprit(m.file.clone())
                        .param("mod_id", &m.id)
                        .param("dependency", &dep.id)
                        .param("expected", dep.expected())
                        .param("actual", have)
                        .fix(fix_for(&m.file, &m.id)),
                    );
                }
                continue;
            }
            if off_platform.contains(&m.file.as_str()) || another_copy {
                continue;
            }
            let mut providers = present.get(dep.id.as_str());
            // A Fabric mod on Forge: Connector is running it.
            if m.format == MetaFormat::Fabric
                && matches!(t.loader, LoaderKind::Forge | LoaderKind::NeoForge)
            {
                if connector_alias(&dep.id)
                    .is_some_and(|id| providers.is_some() || present.contains_key(id))
                {
                    continue;
                }
                providers = providers.or_else(|| present.get(connector_id(&dep.id).as_str()));
            }
            match providers {
                None => out.push(
                    Diagnosis::new(
                        "missing_dependency",
                        Category::MissingDependency,
                        Severity::Critical,
                        95,
                        "A mod dependency is missing",
                        format!(
                            "'{}' needs '{}' ({}) and it is not installed.",
                            mod_name(m),
                            dep.id,
                            dep.describe()
                        ),
                    )
                    .culprit(dep.id.clone())
                    .param("dependency", &dep.id)
                    .param("required_by", &m.id)
                    .param("expected", dep.expected())
                    .fix(FixAction::InstallDependency {
                        mod_id: dep.id.clone(),
                    }),
                ),
                Some(providers) => {
                    let results: Vec<Option<bool>> =
                        providers.iter().map(|(v, _)| dep.matches(v)).collect();
                    if results.iter().any(|r| *r != Some(false)) {
                        continue;
                    }
                    let (have, provider) = providers[0];
                    out.push(
                        Diagnosis::new(
                            "dependency_version_mismatch",
                            Category::MissingDependency,
                            Severity::Critical,
                            90,
                            "Wrong dependency version",
                            format!(
                                "'{}' needs '{}' {} and {have} is installed ({}).",
                                mod_name(m),
                                dep.id,
                                dep.describe(),
                                provider.file
                            ),
                        )
                        .culprit(dep.id.clone())
                        .param("mod_file", &provider.file)
                        .param("dependency", &dep.id)
                        .param("required_by", &m.id)
                        .param("expected", dep.expected())
                        .param("actual", have)
                        .fix(FixAction::UpdateMod {
                            mod_id: dep.id.clone(),
                            file_name: Some(provider.file.clone()),
                        }),
                    );
                }
            }
        }
    }

    // 5. breaks and conflicts: the one that declares them is the one to change.
    let needed = needed(&loaded);
    for m in loaded
        .iter()
        .filter(|m| !off_platform.contains(&m.file.as_str()))
    {
        for (rules, severe) in [(&m.breaks, true), (&m.conflicts, false)] {
            for rule in rules.iter() {
                let Some(providers) = present.get(rule.id.as_str()) else {
                    continue;
                };
                let clashes = |v: &str| rule.matches(v) == Some(true);
                let itself = |(v, o): &(&str, &ModMeta)| itself(&rule.id, v, o);
                let mut candidates: Vec<_> = providers.iter().collect();
                if severe && matches!(t.loader, LoaderKind::Fabric | LoaderKind::Quilt) {
                    // They leave out a nested mod that clashes, unless another one needs it.
                    if !providers.iter().any(itself) && !needed.contains(rule.id.as_str()) {
                        continue;
                    }
                    // And Fabric takes a copy that goes with this mod, if the others accept it. A mod
                    // in `mods/` that provides that id is always there.
                    let forced = |p: &(&str, &ModMeta)| {
                        p.1.id != rule.id && p.1.file != m.file && itself(p) && clashes(p.0)
                    };
                    if t.loader == LoaderKind::Fabric && !providers.iter().any(forced) {
                        if providers.iter().any(|(v, _)| accepted(&rule.id, v)) {
                            candidates.retain(|(v, _)| accepted(&rule.id, v));
                        }
                        if !candidates.iter().all(|(v, _)| clashes(v)) {
                            continue;
                        }
                    }
                } else if providers.iter().any(itself) {
                    // The one in `mods/` is taken, whatever is nested.
                    candidates.retain(|p| itself(p));
                } else if matches!(t.loader, LoaderKind::Forge | LoaderKind::NeoForge)
                    && let Some(newest) =
                        (candidates.iter().copied()).max_by(|a, b| maven_cmp(a.0, b.0))
                {
                    candidates = vec![newest];
                }
                let Some((have, other)) = candidates
                    .into_iter()
                    .find(|(v, o)| o.file != m.file && clashes(v))
                else {
                    continue;
                };
                out.push(
                    Diagnosis::new(
                        "incompatible_mods",
                        Category::ModConflict,
                        if severe {
                            Severity::Critical
                        } else {
                            Severity::Warning
                        },
                        if severe { 95 } else { 60 },
                        "Mods incompatible with each other",
                        format!(
                            "'{}' {} declares that it {} with '{}' {} and {have} is installed.{}",
                            mod_name(m),
                            m.version,
                            if severe {
                                "does not work"
                            } else {
                                "has problems"
                            },
                            rule.id,
                            rule.describe(),
                            if severe {
                                " One of the two must change version."
                            } else {
                                ""
                            }
                        ),
                    )
                    .culprit(m.id.clone())
                    .param("mod_file", &m.file)
                    .param("other", &rule.id)
                    .param("other_file", &other.file)
                    .param("expected", rule.expected())
                    .param("actual", *have)
                    .fix(fix_for(&m.file, &m.id)),
                );
            }
        }
    }
    out
}

/// What the instance has now, to compare it with what the loader said in the last game.
pub(crate) struct Now<'a> {
    counted: Counted<'a>,
    target: Target<'a>,
}

impl<'a> Now<'a> {
    pub(crate) fn new(jars: &'a [JarMeta], target: Target<'a>) -> Self {
        let counted = count_mods(jars, &target, &[], &mut Vec::new());
        Now { counted, target }
    }

    /// Is `dependency` there, in a version that the mod `by` accepts? If `by` is not known, it is
    /// enough that it is there.
    pub(crate) fn solves(&self, by: Option<&str>, dependency: &str) -> bool {
        // There can be two: what the pack adds goes with what the mod asks for.
        let asks: Vec<&Rule> = by
            .and_then(|by| self.counted.loaded.iter().find(|m| m.id == by))
            .map(|m| m.depends.iter().filter(|r| r.id == dependency).collect())
            .unwrap_or_default();
        if let Some(have) = platform_version(dependency, &self.target) {
            return !asks.is_empty()
                && have.is_some_and(|v| {
                    (asks.iter()).all(|r| platform_matches(r, v, &self.target) == Some(true))
                });
        }
        self.counted.present.get(dependency).is_some_and(|there| {
            (there.iter()).any(|(v, _)| asks.iter().all(|r| r.matches(v) != Some(false)))
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod props;

#[cfg(test)]
mod props_bugs;

#[cfg(test)]
mod props_duplicados;

#[cfg(test)]
mod props_topes;
