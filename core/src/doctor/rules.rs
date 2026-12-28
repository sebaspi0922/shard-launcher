//! 5b-3 rules: the log line that proves each diagnosis, the owner mod of a class that
//! appears in the error (mod compiled for another Java, missing class, a mod's code in
//! the trace) and the real cases of packs and shaders (resource packs that disappear,
//! shader newer than the game).

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::closing::{LOGGED_ERROR, closing_error};
use super::signatures::{loader_is_old, old_loader};
use super::{
    Category, DamagedConfig, Diagnosis, DoctorInput, FixAction, JarMeta, ModFile, Severity,
};
use super::{fabric_messages, loading};
use crate::instance::LoaderKind;

macro_rules! re {
    ($vis:vis $name:ident, $pat:expr) => {
        $vis static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

/// The line that backs a diagnosis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// `crash_report`, `hs_err` o `latest.log`.
    pub source: String,
    /// Line number (from 1) within what was read; in `latest.log` it is the tail.
    pub line: usize,
    pub text: String,
}

/// Words that give away each type of diagnosis in the text (in lowercase).
fn needles(kind: &str) -> &'static [&'static str] {
    match kind {
        "java_version_mismatch" => &[
            "unsupportedclassversionerror",
            "compiled by a more recent version",
            "class file major version",
            "appclassloader cannot be cast to",
            "(java)",
            "requires java",
        ],
        "out_of_memory" | "reserve_space_failed" => &[
            "outofmemoryerror",
            "could not reserve enough space",
            "out of memory",
        ],
        "bad_jvm_flag" | "bad_jvm_flag_unknown" | "bad_jvm_flag_no_custom_args" => &[
            "unrecognized vm option",
            "unrecognized option",
            "heap size:",
            "improperly specified vm option",
            "could not create the java virtual machine",
        ],
        "mixin_crash_known" | "mixin_crash_unknown" => &[
            "mixinapplyerror",
            "mixin apply",
            "invalidmixinexception",
            "mixintransformererror",
        ],
        "missing_dependency" => &[
            "which is missing",
            "is not installed",
            "missing or unsupported mandatory",
            "requires",
        ],
        "dependency_version_mismatch" | "forge_dependency_version_mismatch" => &[
            "is incompatible with",
            "wrong version",
            "but only",
            "currently,",
            "expected range",
            "nosuchmethoderror",
            "noclassdeffounderror",
            "classnotfoundexception",
            "requires",
        ],
        "incompatible_mod_set_fabric" => &["incompatible mods found", "incompatible mod set"],
        "duplicate_mods" => &["duplicate"],
        "corrupted_archive" => &[
            "zip end header",
            "zipexception",
            "zip file is empty",
            "invalid loc header",
        ],
        "vanilla_opengl_not_supported" | "pixel_format_not_accelerated" => {
            &["opengl", "pixel format", "glfw error"]
        }
        "native_driver_crash" => &["problematic frame", "# c  [", "# j  "],
        "verify_error" => &["verifyerror"],
        "mod_code_crash" => &["suspected mod", "exception", "error"],
        "resource_pack_missing" | "resource_pack_incompatible" => &["removed resource pack"],
        "shader_newer_than_game" => &["unknown variable: biome_"],
        "wrong_loader_mod" => &["skipping jar", "non-fabric mod"],
        "world_tick_crash_known" | "world_tick_crash_unknown" => &["ticking"],
        "block_id_conflict" => &["is already occupied by"],
        "session_lock_corrupted" => &["session.lock"],
        _ => &[],
    }
}

/// Looks in the crash report, the `hs_err` and the log for the first line with any of
/// the type's words (and, if possible, with the culprit).
pub(crate) fn attach_evidence(d: &mut Diagnosis, input: &DoctorInput) {
    if d.evidence.is_some() {
        return;
    }
    let keys = needles(&d.kind);
    if keys.is_empty() {
        return;
    }
    let culprit = d.culprit.as_deref().map(str::to_lowercase);
    let about_dependencies = matches!(
        d.kind.as_str(),
        "missing_dependency" | "dependency_version_mismatch"
    );
    let sources = [
        ("crash_report", input.crash_text.as_deref()),
        ("hs_err", input.hs_err_text.as_deref()),
        ("latest.log", input.log_tail.as_deref()),
    ];
    let find = |with_culprit: bool| {
        for (source, text) in sources {
            let Some(text) = text else { continue };
            for (i, line) in text.lines().enumerate() {
                let l = line.to_lowercase();
                let localized = about_dependencies && fabric_messages::is_dependency_line(&l);
                if !localized && !keys.iter().any(|k| l.contains(k)) {
                    continue;
                }
                if with_culprit && !culprit.as_deref().is_some_and(|c| l.contains(c)) {
                    continue;
                }
                return Some(Evidence {
                    source: source.to_owned(),
                    line: i + 1,
                    text: line.trim().chars().take(400).collect(),
                });
            }
        }
        None
    };
    d.evidence = find(true).or_else(|| find(false));
}

// --- the owner mod of a class ----------------------------------------------------------

/// Package segments that say nothing about the mod.
const GENERIC_SEGMENTS: [&str; 24] = [
    "com", "net", "org", "me", "io", "dev", "de", "fr", "uk", "mods", "mod", "client", "common",
    "api", "impl", "mixin", "mixins", "core", "main", "util", "utils", "github", "server", "lib",
];

/// Packages of the platform and of the libraries it ships (Kotlin, ASM, MixinExtras,
/// SLF4J, JOML): a frame from these does not belong to a mod.
const PLATFORM_PREFIXES: [&str; 27] = [
    "java.",
    "javax.",
    "jdk.",
    "sun.",
    "com.sun.",
    "net.minecraft.",
    "com.mojang.",
    "net.fabricmc.",
    "org.quiltmc.",
    "net.minecraftforge.",
    "net.neoforged.",
    "cpw.mods.",
    "org.spongepowered.",
    "com.google.",
    "org.lwjgl.",
    "it.unimi.",
    "io.netty.",
    "org.apache.",
    "kotlin.",
    "org.objectweb.",
    "com.llamalad7.",
    "org.slf4j.",
    "org.joml.",
    "scala.",
    "okhttp3.",
    "gnu.trove.",
    "com.electronwill.",
];

/// Mods that show the items and the blocks of the others, which give them a class for it: an error
/// in that class goes through the code of the viewer and is not of it.
const VIEWERS: [&str; 6] = [
    "codechicken.nei.",
    "mezz.jei.",
    "me.shedaniel.rei.",
    "dev.emi.emi.",
    "mcp.mobius.waila.",
    "snownee.jade.",
];

re!(
    FOR_A_VIEWER,
    r"NEI|JEI|REI|EMI|Waila|WAILA|Jade|(?i:compat|integration|plugin)|\.(?:nei|jei|rei|emi|waila|jade)\."
);

fn stem_tokens(file: &str) -> Vec<String> {
    let lower = file.to_lowercase();
    let stem = lower.trim_end_matches(".disabled").trim_end_matches(".jar");
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 4 && !t.chars().any(|c| c.is_ascii_digit()))
        .filter(|t| {
            !matches!(
                *t,
                "fabric" | "forge" | "neoforge" | "quilt" | "mc" | "universal"
            )
        })
        .map(str::to_owned)
        .collect()
}

/// The name of the file up to its version, in one word: `toil_and_trouble` -> `toilandtrouble`.
fn joined_name(m: &ModFile) -> String {
    (m.file_name.to_lowercase())
        .split(|c: char| !c.is_ascii_alphanumeric())
        .take_while(|t| !t.chars().any(|c| c.is_ascii_digit()))
        .collect()
}

/// Is the class from the platform or from a library it ships?
pub(crate) fn is_platform(class: &str) -> bool {
    let class = class.to_lowercase();
    PLATFORM_PREFIXES.iter().any(|p| class.starts_with(p))
}

/// The id that the jar of a mod declares or, without it, the one that its name suggests.
pub(crate) fn declared_id(input: &DoctorInput, m: &ModFile) -> String {
    let declared = input.jars.iter().flatten().find_map(|j| match j {
        JarMeta::Mods { mods, .. } => mods.first().filter(|x| x.file == m.file_name),
        JarMeta::Corrupt { .. } => None,
    });
    declared.map_or_else(|| mod_id_of(m), |x| x.id.clone())
}

/// The id with which a mod is named when only its file is known.
pub(crate) fn mod_id_of(m: &ModFile) -> String {
    stem_tokens(&m.file_name)
        .first()
        .cloned()
        .unwrap_or_else(|| m.file_name.clone())
}

/// `com.someone.minecraft.library.Class` only says who wrote it: several mods of the same author
/// start like that, and the one that lacks the class may not be this one.
fn names_the_mod(class: &str, m: &ModFile) -> bool {
    let parts: Vec<String> = class
        .to_lowercase()
        .split(['/', '.'])
        .map(str::to_owned)
        .collect();
    let (Some(third), Some(fourth)) = (parts.get(2), parts.get(3).filter(|_| parts.len() > 4))
    else {
        return true;
    };
    if third != "minecraft" && !GENERIC_SEGMENTS.contains(&third.as_str()) {
        return true;
    }
    let file: String = m
        .file_name
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    file.contains(&fourth.replace('_', ""))
}

/// Was a mod looking for what `text`, an error with its trace, does not find at `end`?
pub(crate) fn asked_by_a_mod(input: &DoctorInput, text: &str, end: usize) -> bool {
    let trace = text[end..].split("\n\n").next().unwrap_or_default();
    trace_owner(input, trace).is_some() || loading::failed_mod(text).is_some()
}

/// The active mod that owns the class (`a/b/C` or `a.b.C`), if there is only one.
pub(crate) fn class_owner<'m>(input: &'m DoctorInput, class: &str) -> Option<&'m ModFile> {
    let class = class.replace('/', ".").to_lowercase();
    if PLATFORM_PREFIXES.iter().any(|p| class.starts_with(p)) {
        return None;
    }
    let enabled = || input.mods.iter().filter(|m| m.enabled);
    // With the jars read: the jar that ships that package.
    if let Some(jars) = &input.jars {
        let owners: Vec<(usize, &str)> = jars
            .iter()
            .filter_map(|j| match j {
                JarMeta::Mods { mods, packages } => {
                    let file = mods.first().map(|m| m.file.as_str())?;
                    let ships = |p: &&String| class.starts_with(&format!("{}.", p.to_lowercase()));
                    let longest = packages.iter().filter(ships).map(String::len).max()?;
                    Some((longest, file))
                }
                JarMeta::Corrupt { .. } => None,
            })
            .collect();
        // `a.b.c` says more than `a.b`, which another mod of the same author can ship too.
        let longest = owners.iter().map(|(l, _)| *l).max();
        let mut closest = owners.iter().filter(|(l, _)| Some(*l) == longest);
        if let (Some((_, one)), None) = (closest.next(), closest.next()) {
            return enabled().find(|m| m.file_name == *one);
        }
    }
    // Without the last segment (the class).
    let parts: Vec<&str> = class.split('.').collect();
    let segments: Vec<&str> = parts[..parts.len().saturating_sub(1)]
        .iter()
        .copied()
        .filter(|s| s.len() >= 4 && !GENERIC_SEGMENTS.contains(s))
        .collect();
    // The whole name first (`sodium` before `sodium-extra`), then a word.
    let exact: Vec<&ModFile> = enabled()
        .filter(|m| {
            let j = joined_name(m);
            j.len() >= 4 && segments.contains(&j.as_str())
        })
        .collect();
    if let [one] = exact.as_slice() {
        return Some(one);
    }
    let owners: Vec<&ModFile> = enabled()
        .filter(|m| {
            let toks = stem_tokens(&m.file_name);
            segments.iter().any(|s| toks.iter().any(|t| t == s))
        })
        .collect();
    match owners.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

re!(
    COMPILED_NEWER,
    r"(?i)([\w/.$]+)(?: has been compiled by a more recent version of the java runtime \(class file version| ?: unsupported major\.minor version) (\d+)\.\d+"
);

/// A mod compiled for a newer Java than the one Minecraft asks for: the mod has to be
/// changed, not the Java.
pub(crate) fn mod_compiled_for_newer_java(input: &DoctorInput, found: &mut [Diagnosis]) {
    let Some(d) = found.iter_mut().find(|d| d.kind == "java_version_mismatch") else {
        return;
    };
    let text = format!(
        "{}\n{}",
        input.crash_text.as_deref().unwrap_or(""),
        input.log_tail.as_deref().unwrap_or("")
    );
    let Some((owner, needed)) = COMPILED_NEWER.captures_iter(&text).find_map(|c| {
        let needed = c[2].parse::<u32>().ok().filter(|v| *v >= 49)? - 44;
        Some((class_owner(input, &c[1])?, needed))
    }) else {
        return;
    };
    // If Minecraft already asks for that Java, what is missing is the Java.
    if input.required_java.is_some_and(|mc| mc >= needed) {
        d.params.insert("required_by".into(), mod_id_of(owner));
        return;
    }
    d.culprit = Some(owner.file_name.clone());
    d.explanation = format!(
        "The mod {} is compiled for Java {needed}, newer than the one this Minecraft version uses. Replace the mod with a compatible version.",
        owner.file_name
    );
    d.params.insert("mod_file".into(), owner.file_name.clone());
    d.fix = Some(FixAction::UpdateMod {
        mod_id: stem_tokens(&owner.file_name)
            .first()
            .cloned()
            .unwrap_or_else(|| owner.file_name.clone()),
        file_name: Some(owner.file_name.clone()),
    });
}

re!(
    pub(crate) MISSING_CLASS,
    r"(?i)(?:noclassdeffounderror|classnotfoundexception|classmetadatanotfoundexception|nosuchmethoderror|nosuchfielderror):\s*'?(?:[\w$.<>\[\]]+\s+)?([a-z][\w$]*(?:[./][\w$]+){2,})"
);

/// Libraries that many mods use, by the start of their classes: a mod that forgets to declare one
/// fails with the name of a class, and the loader cannot warn.
const LIBRARIES: [(&str, &str); 33] = [
    ("com.yungnickyoung.minecraft.yungsapi.", "yungsapi"),
    ("me.shedaniel.clothconfig2.", "cloth-config"),
    ("me.shedaniel.autoconfig.", "cloth-config"),
    ("dev.architectury.", "architectury"),
    ("me.shedaniel.architectury.", "architectury"),
    ("software.bernie.geckolib.", "geckolib"),
    ("software.bernie.geckolib3.", "geckolib3"),
    ("net.fabricmc.fabric.api.", "fabric-api"),
    ("dev.isxander.yacl3.", "yet_another_config_lib_v3"),
    ("com.teamresourceful.resourcefullib.", "resourcefullib"),
    ("io.wispforest.owo.", "owo"),
    ("net.blay09.mods.balm.", "balm"),
    ("fuzs.puzzleslib.", "puzzleslib"),
    ("net.mehvahdjukaar.moonlight.", "moonlight"),
    ("top.theillusivec4.curios.", "curios"),
    ("dev.emi.trinkets.", "trinkets"),
    ("vazkii.patchouli.", "patchouli"),
    ("terrablender.", "terrablender"),
    ("net.fabricmc.language.kotlin.", "kotlin"),
    ("kotlin.", "kotlin"),
    ("thedarkcolour.kotlinforforge.", "kotlin"),
    ("cofh.api.", "cofhlib"),
    ("cofh.lib.", "cofhlib"),
    ("cofh.redstoneflux.", "redstoneflux"),
    ("codechicken.lib.", "codechickenlib"),
    ("buildcraft.api.", "buildcraft"),
    ("ic2.api.", "ic2"),
    ("li.cil.oc.api.", "opencomputers"),
    ("mcp.mobius.waila.api.", "waila"),
    ("baubles.", "baubles"),
    ("com.creativemd.creativecore.", "creativecore"),
    ("vazkii.arl.", "autoreglib"),
    ("net.ilexiconn.llibrary.", "llibrary"),
];

// Distant Horizons does not declare it: it closes the game and says so.
re!(
    NEEDS_WITH,
    r"(?i)\b([a-z][a-z ]{2,40}) requires (indium) in order to run with\b"
);

fn has_mod(input: &DoctorInput, id: &str) -> bool {
    let same = |x: &str| {
        x.replace('_', "-")
            .eq_ignore_ascii_case(&id.replace('_', "-"))
    };
    input.jars.iter().flatten().any(|j| match j {
        JarMeta::Mods { mods, .. } => mods
            .iter()
            .filter(|m| m.enabled)
            .any(|m| same(&m.id) || m.provides.iter().any(|(p, _)| same(p))),
        JarMeta::Corrupt { .. } => false,
    }) || file_of_id(input, id).is_some()
}

/// A known library that no mod declared: its class is missing, or the mod asks for it by name.
pub(crate) fn missing_library(input: &DoctorInput) -> Option<Diagnosis> {
    let texts = || [&input.crash_text, &input.log_tail].into_iter().flatten();
    if let Some(c) = texts().find_map(|t| NEEDS_WITH.captures(t)) {
        let id = c[2].to_lowercase();
        if !has_mod(input, &id) {
            return Some(library(&id).param("required_by", c[1].trim()));
        }
    }
    let closing = closing_error(input)?;
    missing_library_in(input, closing).or_else(|| {
        // An old Forge says that a class of a mod did not load, and leaves in the log what that
        // class was looking for.
        let class = MISSING_CLASS.captures(closing)?;
        class_owner(input, &class[1]).filter(|m| names_the_mod(&class[1], m))?;
        // Only what the classes next to that one were looking for: a log has more errors.
        let class = class[1].replace('/', ".");
        let package = class
            .match_indices('.')
            .nth(2)
            .map_or("", |(i, _)| &class[..=i]);
        let log = input.log_tail.as_deref()?;
        LOGGED_ERROR.find_iter(log).find_map(|m| {
            let trace = trace_at(log, m.start());
            let head = log[..m.start()].rfind("\n[").map_or(0, |i| i + 1);
            (!package.is_empty() && log[head..m.start() + trace.len()].contains(package))
                .then(|| missing_library_in(input, trace))?
        })
    })
}

/// The error of the log that starts there, up to the next entry.
fn trace_at(log: &str, start: usize) -> &str {
    let trace = &log[start..];
    &trace[..trace.find("\n[").unwrap_or(trace.len())]
}

/// The number that tells old versions of the game apart: 12 in 1.12.2.
fn minor(input: &DoctorInput) -> Option<u32> {
    input.mc.as_deref()?.split('.').nth(1)?.parse().ok()
}

/// The library whose class `text` does not find.
pub(crate) fn missing_library_in(input: &DoctorInput, text: &str) -> Option<Diagnosis> {
    // The class is missing for everyone: a class of the game that is not there is another thing.
    // One that is there without the method that is asked for is in another version.
    let (id, end) = MISSING_CLASS.captures_iter(text).find_map(|c| {
        let class = c[1].replace('/', ".");
        let whole = !c[0].to_lowercase().starts_with("nosuch");
        let installed = class_owner(input, &class).is_some_and(|m| names_the_mod(&class, m));
        if !whole || installed {
            return None;
        }
        let (_, id) = LIBRARIES.iter().find(|(p, _)| class.starts_with(p))?;
        let id = match (*id, input.loader) {
            ("kotlin", LoaderKind::Fabric | LoaderKind::Quilt) => "fabric-language-kotlin",
            // Up to 1.12 each mod took it from another place.
            ("kotlin", LoaderKind::Forge) if minor(input) < Some(14) => return None,
            ("kotlin", _) => "kotlinforforge",
            // From there on, CoFH Core brings it.
            ("cofhlib", _) if minor(input) >= Some(12) => "cofhcore",
            (id, _) => id,
        };
        let end = c.get(1)?.end();
        (!has_mod(input, id) && !optional_part(&text[end..], id)).then_some((id, end))
    })?;
    let mut d = library(id);
    // With only the loader in the trace, it is the class of a mod that did not load for this.
    let above = || {
        let mods = MISSING_CLASS
            .captures_iter(&text[..end])
            .filter_map(|c| class_owner(input, &c[1]).filter(|m| names_the_mod(&c[1], m)));
        mods.last()
    };
    if let Some(by) = trace_owner(input, &text[end..]).unwrap_or_else(above)
        && let Some(id) = stem_tokens(&by.file_name).first()
    {
        d = d.param("required_by", id);
    }
    Some(d)
}

/// Does `text` miss a class that is not of an installed mod, nor of the platform or of a library that
/// is known to be missing?
pub(crate) fn lacks_a_class_of_nobody(input: &DoctorInput, text: &str) -> bool {
    missing_library_in(input, text).is_none()
        && MISSING_CLASS.captures_iter(text).any(|c| {
            let class = c[1].replace('/', ".");
            let whole = !c[0].to_lowercase().starts_with("nosuch");
            whole && !is_platform(&class) && class_owner(input, &class).is_none()
        })
}

/// Was the code that only runs with that library the one that asked for it, like
/// `initBuildCraft()`? Then the mod works without it, and should not have run it.
fn optional_part(trace: &str, id: &str) -> bool {
    let asking = (trace.lines().filter_map(|l| ASKING.captures(l))).find(|c| !is_platform(&c[1]));
    let word = id.replace(['_', '-'], "");
    asking.is_some_and(|c| {
        let name = format!("{} {}", c[1].rsplit('.').next().unwrap_or_default(), &c[2]);
        name.to_lowercase().contains(&word)
    })
}

re!(ASKING, r"^\s*at (?:[^\s(]*/)?([\w$.]+)\.([\w$<>\-]+)\(");

fn library(id: &str) -> Diagnosis {
    Diagnosis::new(
        "missing_dependency",
        Category::MissingDependency,
        Severity::Critical,
        80,
        "A mod dependency is missing",
        format!("Required mods are missing: {id}. Install them from Modrinth or CurseForge."),
    )
    .culprit(id)
    .param("dependency", id)
    .param("dependencies", id)
    .fix(FixAction::InstallDependency { mod_id: id.into() })
}

re!(
    CONFIG_PATH,
    r"(?i)config[/\\]((?:[\w .+\-]+[/\\])*[\w .+\-]+\.(?:json5?|toml|properties|cfg|ya?ml|txt))"
);

// Forge and NeoForge say which file it is and whose.
re!(
    FORGE_CONFIG,
    r"failed loading config file (\S+\.toml) of type \w+ for modid ([a-z0-9_]+)"
);

// Forge up to 1.12: «'Speed' has no scope in '/game/config/mod.cfg:36'».
re!(
    OLD_FORGE_CONFIG,
    r"(?i)(?:has no scope in|unknown character '[^\n]{1,4}' in|malformed list property|close to many categories) ['\x22]([^'\x22\n]+\.cfg):\d+"
);

/// The words with which the readers of JSON and TOML complain.
pub(crate) const UNREADABLE: [&str; 8] = [
    "parsingexception",
    "jsonsyntaxexception",
    "jsonparseexception",
    "malformedjsonexception",
    "not a json object",
    "configloadingexception",
    "malformedinputexception",
    "eofexception",
];

/// A file of `config/` that cannot be read closed the game: the mod that reads it is fine.
pub(crate) fn damaged_configs(input: &DoctorInput, crashed: bool, found: &mut Vec<Diagnosis>) {
    if !crashed {
        return;
    }
    let text = format!(
        "{}\n{}",
        input.crash_text.as_deref().unwrap_or(""),
        input.log_tail.as_deref().unwrap_or("")
    )
    .to_lowercase();
    if let Some(c) = FORGE_CONFIG.captures(&text) {
        let on_disk = input
            .damaged_configs
            .iter()
            .find(|d| d.path.to_lowercase().ends_with(&format!("/{}", &c[1])));
        let path = on_disk.map_or(&c[1], |d| d.path.as_str());
        let mut d = corrupted_config(95, path).param("mod_id", &c[2]);
        // The one of a world is not among what «Undo» gives back: it is deleted by hand.
        if !path.starts_with("config/") {
            d.fix = None;
        }
        found.push(d);
        return;
    }
    // Forge can set the file aside and write another one; then the game goes on.
    let recovered = text.contains("a new config file will be generated");
    // With the capitals that its name has.
    let named = [&input.crash_text, &input.log_tail]
        .into_iter()
        .flatten()
        .find_map(|t| OLD_FORGE_CONFIG.captures(t));
    if let Some(c) = named.filter(|_| !recovered) {
        let path = c[1].replace('\\', "/");
        let on_disk = |d: &&DamagedConfig| {
            (path.to_lowercase()).ends_with(&format!("/{}", d.path.to_lowercase()))
        };
        let shown = match input.damaged_configs.iter().find(on_disk) {
            Some(d) => d.path.clone(),
            None => (path.rfind("/config/")).map_or(path.clone(), |i| path[i + 1..].to_owned()),
        };
        let mut d = corrupted_config(95, &shown);
        if !shown.starts_with("config/") {
            d.fix = None;
        }
        found.push(d);
        return;
    }
    let complains = UNREADABLE.iter().any(|w| text.contains(w));
    let named: Vec<String> = CONFIG_PATH
        .captures_iter(&text)
        .map(|c| format!("config/{}", c[1].replace('\\', "/")))
        .collect();
    let squeeze = |s: &str| s.replace(['_', '-', ' ', '.'], "");
    let trace = squeeze(&text);
    let score = |c: &DamagedConfig| {
        let path = c.path.to_lowercase();
        if complains && named.contains(&path) {
            return 90;
        }
        // `config/modmenu.json` or `config/modmenu/client.json`: does the trace go through modmenu?
        let of_the_trace = path
            .trim_start_matches("config/")
            .split(['/', '.'])
            .take(1)
            .map(|s| s.trim_end_matches("-client").trim_end_matches("-common"))
            .any(|s| s.len() >= 4 && trace.contains(&squeeze(s)));
        match (c.certain, complains && of_the_trace) {
            (_, true) => 85,
            (true, false) => 60,
            (false, false) => 0,
        }
    };
    let Some((confidence, c)) = input
        .damaged_configs
        .iter()
        .filter(|c| c.path.starts_with("config/"))
        .map(|c| (score(c), c))
        .filter(|(n, _)| *n > 0)
        .max_by_key(|(n, _)| *n)
    else {
        return;
    };
    let known = found.iter().any(|d| d.severity == Severity::Critical);
    if confidence < 85 && known {
        return;
    }
    found.push(corrupted_config(confidence, &c.path));
}

fn corrupted_config(confidence: u8, path: &str) -> Diagnosis {
    Diagnosis::new(
        "corrupted_config",
        Category::CorruptedFile,
        Severity::Critical,
        confidence,
        "Damaged configuration file",
        format!(
            "{path} is damaged and the game cannot read it. Delete it: the mod writes it again with its default settings."
        ),
    )
    .culprit(path)
    .param("file", path)
    .fix(FixAction::DeleteInstanceFile {
        relative_path: path.to_owned(),
    })
}

/// Worlds that will not open. The game may not even write it in the log.
pub(crate) fn damaged_worlds(input: &DoctorInput) -> Vec<Diagnosis> {
    let of = |world: &String| {
        Diagnosis::new(
            "corrupted_world",
            Category::WorldCorruption,
            Severity::Critical,
            90,
            "Damaged world",
            format!(
                "The world {world} cannot be opened: its level.dat and the copy of it are damaged. Restore a backup of the world. The mods are not to blame."
            ),
        )
        .culprit(world.clone())
        .param("world", world)
    };
    input.damaged_worlds.iter().take(3).map(of).collect()
}

re!(
    FORGE_LACKS,
    r"(?:NoClassDefFoundError|ClassNotFoundException|NoSuchMethodError|NoSuchFieldError): '?(?:[\w$<>\[\].]+ )?((net[./]minecraftforge[./][\w./$]+)(?:\.<init>)?)"
);

/// The Forge that its official list recommends for each old version of Minecraft. Forge grew inside
/// each one, and a mod for a later build looks for what an early one lacks.
const COMPLETE_FORGE: [(&str, &str); 14] = [
    ("1.5.2", "7.8.1.738"),
    ("1.6.2", "9.10.1.871"),
    ("1.6.4", "9.11.1.1345"),
    ("1.7.2", "10.12.2.1161"),
    ("1.7.10", "10.13.4.1614"),
    ("1.8", "11.14.4.1563"),
    ("1.8.9", "11.15.1.2318"),
    ("1.9", "12.16.1.1887"),
    ("1.9.4", "12.17.0.2317"),
    ("1.10.2", "12.18.3.2511"),
    ("1.11.2", "13.20.1.2588"),
    ("1.12", "14.21.1.2387"),
    ("1.12.1", "14.22.1.2478"),
    // The later ones only bring fixes.
    ("1.12.2", "14.23.5.2847"),
];

/// Packages of Forge that came or went between versions of Minecraft, with the first and the last
/// one that have them. Out of them no build helps: the mod is for another game.
const MOVED: [(&str, u32, u32); 6] = [
    ("net.minecraftforge.common.ForgeDirection", 5, 6),
    ("net.minecraftforge.common.Configuration", 5, 6),
    ("net.minecraftforge.common.util.ForgeDirection", 7, 7),
    ("net.minecraftforge.fml.", 8, 99),
    ("net.minecraftforge.registries.", 12, 99),
    ("net.minecraftforge.eventbus.", 13, 99),
];

/// From 1.13 on, Forge rarely adds something within a version; what is missing there is usually
/// from another Minecraft. These are the exceptions, with the first build that has them.
const ADDED_LATER: [(&str, &str); 5] = [
    ("net.minecraftforge.common.ForgeSpawnEggItem", "36.2.17"),
    (
        "net.minecraftforge.event.world.BlockEvent$BlockToolModificationEvent",
        "40.0.46",
    ),
    (
        "net.minecraftforge.registries.RegistryBuilder.dataPackRegistry",
        "40.1.35",
    ),
    // Its other two classes are of 1.20.
    (
        "net.minecraftforge.event.entity.living.MobSpawnEvent$FinalizeSpawn",
        "45.0.23",
    ),
    (
        "net.minecraftforge.event.entity.living.MobSpawnEvent$AllowDespawn",
        "45.0.23",
    ),
];

/// Does the name of the file say an old version of the game, and not `mc`?
fn for_another_game(file: &str, mc: &str) -> bool {
    let of = |v: &str| v.split('.').nth(1).map(str::to_owned);
    let mut says = (GAME_IN_NAME.captures_iter(file))
        .map(|c| c[1].to_owned())
        .filter(|v| COMPLETE_FORGE.iter().any(|(k, _)| k == v))
        .peekable();
    says.peek().is_some() && says.all(|v| of(&v) != of(mc))
}

re!(
    GAME_IN_NAME,
    r"(?:^|[^\d.])(1\.\d+(?:\.\d+)?)(?:[^\d.]|\.[a-z]|$)"
);

/// A mod looks for something in Forge that this build does not have yet.
pub(crate) fn forge_lacks(input: &DoctorInput) -> Option<Diagnosis> {
    if input.loader != LoaderKind::Forge {
        return None;
    }
    let (mc, actual) = (input.mc.as_deref()?, input.loader_version.as_deref()?);
    let text = closing_error(input)?;
    let c = FORGE_LACKS.captures(text)?;
    let member = c[1].replace('/', ".");
    let moved = MOVED.iter().find(|(p, ..)| member.starts_with(p));
    if moved.is_some_and(|(_, first, last)| {
        minor(input).is_some_and(|m| !(*first..=*last).contains(&m))
    }) {
        return None;
    }
    // Without a mod that asks for it, it is Forge that does not start.
    let by = trace_owner(input, &text[c.get(0)?.end()..])
        .or_else(|| loading::failed_mod(text).map(|f| f.installed(input)))?;
    if by.is_some_and(|m| for_another_game(&m.file_name, mc)) {
        return None;
    }
    let needed = (COMPLETE_FORGE.iter().find(|(v, _)| *v == mc))
        .or_else(|| ADDED_LATER.iter().find(|(m, _)| member.starts_with(m)))
        .map(|(_, build)| *build)
        .filter(|b| loader_is_old("forge", b, actual))?;
    let by = by.map_or("A mod", |m| m.file_name.as_str());
    let mut d = old_loader(80, "forge", by, needed, actual).param("class", &member);
    d.explanation = format!(
        "{by} looks for {member}, which Forge {actual} does not have yet. Update Forge; no mod has to be removed."
    );
    Some(d)
}

re!(
    OF_THE_COMPUTER,
    r"(?i)java\.nio\.file\.(?:AccessDenied|FileSystem)Exception|being used by another process|not enough space on the disk|no space left on device"
);

/// Did the computer refuse a file? Any mod can be the one that was writing.
pub(crate) fn of_the_computer(input: &DoctorInput) -> bool {
    closing_error(input).is_some_and(|t| OF_THE_COMPUTER.is_match(t))
}

re!(
    NOT_INITIALIZED,
    r"NoClassDefFoundError: Could not initialize class ([\w$.]+)"
);

/// Up to Java 16, the reason why a class does not start is only in its first error, and the ones
/// that close the game later do not say it.
fn first_failure<'a>(input: &'a DoctorInput, closing: &str) -> Option<&'a str> {
    let start = format!("{}.<clinit>(", &NOT_INITIALIZED.captures(closing)?[1]);
    let log = input.log_tail.as_deref()?;
    (LOGGED_ERROR.find_iter(log))
        .map(|m| trace_at(log, m.start()))
        .find(|trace| trace.contains(&start))
}

/// A class (or a method) of an installed mod is missing: that mod is in a different
/// version than the one the others expect.
pub(crate) fn missing_class_of_installed_mod(input: &DoctorInput) -> Option<Diagnosis> {
    // Mixin also warns of the classes of the parts that are optional, and goes on.
    let text = closing_error(input)?;
    let text = first_failure(input, text).unwrap_or(text);
    for c in MISSING_CLASS.captures_iter(text) {
        let class = &c[1];
        let Some(owner) = class_owner(input, class).filter(|m| names_the_mod(class, m)) else {
            continue;
        };
        // If another mod injected the code that looks for it, that mod is the one built for
        // another version, not the one it reaches into (`mod_code_crash` names it).
        let end = c.get(0).map_or(0, |m| m.end());
        let injected_by_other = text[end..]
            .lines()
            .skip(1)
            .find(|l| l.trim_start().starts_with("at "))
            .and_then(|l| INJECTED.captures(l))
            .and_then(|c| file_of_id(input, &c[1]))
            .is_some_and(|m| m.file_name != owner.file_name);
        if injected_by_other {
            return None;
        }
        let id = stem_tokens(&owner.file_name)
            .first()
            .cloned()
            .unwrap_or_else(|| owner.file_name.clone());
        return Some(
            Diagnosis::new(
                "dependency_version_mismatch",
                Category::MissingDependency,
                Severity::Critical,
                65,
                "Wrong dependency version",
                format!(
                    "Another mod looks for {class} in {} and it is missing: that mod is at a different version than expected. Replace it with a compatible version.",
                    owner.file_name
                ),
            )
            .culprit(id.clone())
            .param("mod_file", &owner.file_name)
            .param("class", class)
            .fix(FixAction::UpdateMod {
                mod_id: id,
                file_name: Some(owner.file_name.clone()),
            }),
        );
    }
    None
}

re!(SUSPECTED, r"(?im)^\s*suspected mods?:\s*(.+)$");
re!(PAREN, r"\(([a-z0-9_\-]+)\)");
// With or without the class loader in front (`knot//`, `TRANSFORMER/mod@1.0/`).
re!(FRAME, r"^\s*at (?:[^\s(]*/)?([\w$.]+)\.[\w$<>\-]+\(");
// Mixin names the methods it adds to a class `handler$abc000$mod_id$name`.
re!(
    INJECTED,
    r"^\s*at [^\s(]*\.\w+\$[a-z]{3}[0-9a-f]{3}\$([\w\-]+)\$[^\s(]*\("
);

// …and mods write their id in front of the ones that they add with another name: `mod_id$name`.
re!(ADDED, r"^\s*at [^\s(]*\.([a-z][a-z0-9_\-]+)\$[A-Za-z]\w*\(");

/// Farther from the error than this, an injected method is usually just on the way (mods
/// that wrap the game loop are in every trace).
const INJECTED_MAX_DEPTH: usize = 5;

/// The file whose jar declares that id. `Some(None)` if it is there and it is not active.
fn file_with_id<'m>(input: &'m DoctorInput, id: &str) -> Option<Option<&'m ModFile>> {
    let file = input.jars.iter().flatten().find_map(|j| match j {
        JarMeta::Mods { mods, .. } => {
            let own = mods.first()?;
            (own.id.to_lowercase() == id).then_some(own.file.as_str())
        }
        JarMeta::Corrupt { .. } => None,
    })?;
    Some((input.mods.iter()).find(|m| m.enabled && m.file_name == file))
}

/// The mod that wrote its id in front of a method. Java writes other words there (`lambda$`), so
/// the names of the files only count if the jars could not be read. `Some(None)` if two fit.
fn added_by<'m>(input: &'m DoctorInput, id: &str) -> Option<Option<&'m ModFile>> {
    if input.jars.is_some() {
        return file_with_id(input, id);
    }
    let mut named = input.mods.iter().filter(|m| m.enabled);
    (named.any(|m| m.file_name.to_lowercase().starts_with(id))).then(|| suspected_file(input, id))
}

/// The active file of the mod with that id: by the jar's metadata or, without it, the
/// only one whose name starts with the id (with two it is not guessed: `sodium` is also
/// a prefix of `sodium-extra`).
pub(crate) fn suspected_file<'m>(input: &'m DoctorInput, id: &str) -> Option<&'m ModFile> {
    if let Some(m) = file_with_id(input, id) {
        return m;
    }
    let enabled = || input.mods.iter().filter(|m| m.enabled);
    let n = id.replace(['_', '-'], "");
    let mut matches = enabled().filter(|m| {
        let s: String = m
            .file_name
            .to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        s.starts_with(&n)
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// The active file of the mod with that id, by its name; `None` if it is not clear.
fn file_of_id<'m>(input: &'m DoctorInput, id: &str) -> Option<&'m ModFile> {
    let id = id.to_lowercase();
    suspected_file(input, &id)
        .or_else(|| class_owner(input, &format!("{}.Mixin", id.replace(['_', '-'], ""))))
}

/// The obfuscated classes of the game (`bsx`) and the ones that OptiFine puts next to them have no
/// package. Neither do the mods of ModLoader, which start with `mod_`.
fn no_package(class: &str) -> bool {
    !class.contains('.') && !class.starts_with("mod_")
}

/// The mod whose code is closest to the error in a trace: the owner of the first frame
/// that is not from the platform, or the mod that injected that frame into another class.
/// `None` if there is no such frame; `Some(None)` if there is but the mod is not known.
pub(crate) fn trace_owner<'m>(input: &'m DoctorInput, trace: &str) -> Option<Option<&'m ModFile>> {
    let frames = trace.lines().filter_map(|l| Some((l, FRAME.captures(l)?)));
    let mut viewer = None;
    for (depth, (line, frame)) in frames.enumerate() {
        if depth < INJECTED_MAX_DEPTH
            && let Some(c) = INJECTED.captures(line)
        {
            return Some(file_of_id(input, &c[1]));
        }
        if depth < INJECTED_MAX_DEPTH
            && let Some(c) = ADDED.captures(line)
            && let Some(m) = added_by(input, &c[1])
        {
            return Some(m);
        }
        let class = frame[1].to_lowercase();
        if VIEWERS.iter().any(|p| class.starts_with(p)) {
            viewer.get_or_insert_with(|| class_owner(input, &class));
        } else if !(PLATFORM_PREFIXES.iter().any(|p| class.starts_with(p)) || no_package(&class))
            && (viewer.is_none() || FOR_A_VIEWER.is_match(&frame[1]))
        {
            return Some(class_owner(input, &class));
        }
    }
    viewer
}

re!(
    OCCUPIED,
    r"(?i)Slot (\d+) is already occupied by ([\w.$]+)(?:@\w+)? when adding ([\w.$]+)"
);

/// Up to 1.6 every block has a number in the settings of its mod, and two have the same one.
pub(crate) fn block_id_conflict(input: &DoctorInput) -> Option<Diagnosis> {
    let text = closing_error(input)?;
    let c = OCCUPIED.captures(text)?;
    let name = |class: &str, owner: Option<&ModFile>| match owner {
        Some(m) => mod_id_of(m),
        None if is_platform(class) => "Minecraft".to_owned(),
        None => class.to_owned(),
    };
    let first = name(&c[2], class_owner(input, &c[2]));
    // A mod can add a block with a class of the game: it is the one that was adding it.
    let trace = &text[c.get(0)?.end()..];
    let adding = class_owner(input, &c[3]).or_else(|| trace_owner(input, trace).flatten());
    let second = name(&c[3], adding);
    let d =
        Diagnosis::new(
            "block_id_conflict",
            Category::ModConflict,
            Severity::Critical,
            90,
            "Two blocks with the same number",
            format!(
                "{second} wants the block number {}, and {first} already uses it. Change that number in the file of one of the two inside config/.",
                &c[1]
            ),
        )
        .param("number", &c[1])
        .param("mod", &second)
        .param("other", &first);
    Some(match adding {
        Some(_) => d.culprit(&second),
        None => d,
    })
}

// `AbstractMethodError: a.b.C.method()V`; since Java 15 `Receiver class a.b.C does not define…`.
re!(
    ABSTRACT,
    r"AbstractMethodError: (?:Receiver class )?([\w$]+(?:[./][\w$]+)+?)(?:\.[\w$]+\(| does not define)"
);

/// The crash happened in a mod's code: the one the crash report names
/// ("Suspected Mods") or the one closest to the error in the trace, starting with the
/// root cause (the last "Caused by").
pub(crate) fn mod_code_crash(input: &DoctorInput) -> Option<Diagnosis> {
    let Some(crash) = input.crash_text.as_deref() else {
        let m = match &input.hs_err_text {
            Some(hs_err) => native_owner(input, hs_err)?,
            // A class for the other side: the mod that is called is not the one that should not be.
            None if OTHER_SIDE.is_match(closing_error(input)?) => return None,
            // The root cause goes last.
            None => (closing_error(input)?
                .split("Caused by:")
                .collect::<Vec<_>>()
                .iter()
                .rev())
            .find_map(|t| trace_owner(input, t))
            .flatten()?,
        };
        return Some(crash_of(m, 50));
    };
    let mut culprit: Option<&ModFile> = None;
    let mut unknown = false;
    if let Some(c) = SUSPECTED.captures(crash) {
        let list = &c[1];
        let ids: Vec<String> = PAREN
            .captures_iter(&list.to_lowercase())
            .map(|c| c[1].to_owned())
            .filter(|id| {
                !matches!(
                    id.as_str(),
                    "minecraft" | "forge" | "neoforge" | "fabricloader" | "java"
                )
            })
            .collect();
        if let [id] = ids.as_slice() {
            culprit = suspected_file(input, id);
        }
    }
    // The class that lacks the method is the one that did not follow a change, not who calls it.
    if culprit.is_none()
        && let Some(c) = ABSTRACT.captures(crash)
    {
        culprit = class_owner(input, &c[1]);
    }
    if culprit.is_none() {
        // The sections after the trace («-- Head --») repeat its frames.
        let (trace, sections) = crash.split_once("\n-- ").unwrap_or((crash, ""));
        let closest = trace
            .split("\nCaused by:")
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .chain([sections])
            .find_map(|t| trace_owner(input, t));
        // The code of a mod that is not known failed: what the game had in its hands says nothing.
        unknown = matches!(closest, Some(None));
        culprit = closest.flatten();
    }
    // The game failed with something of a mod in its hands: a block, an entity. If what fails is
    // that code of the game is missing, someone else changed it.
    if culprit.is_none() && !unknown && !LINKAGE.is_match(crash) {
        let own = IN_HANDS.captures_iter(crash);
        return own
            .filter_map(|c| class_owner(input, &c[1]))
            .next()
            .map(|m| crash_of(m, 55));
    }
    Some(crash_of(culprit?, 60))
}

// `Name: BC:pump // buildcraft.factory.TilePump`, `Entity Type: Mod.Bee (forestry.EntityBee)`.
re!(
    IN_HANDS,
    r"(?m)^\s*(?:Name: [^\n/]*// |Entity Type: [^\n(]*\()([\w$]+(?:\.[\w$]+)+)"
);

re!(
    LINKAGE,
    r"\b(?:NoSuchMethodError|NoSuchFieldError|NoClassDefFoundError|IllegalAccessError|StackOverflowError|ConcurrentModificationException)\b"
);

re!(OTHER_SIDE, r"for invalid (?:side|dist)");

fn crash_of(m: &ModFile, confidence: u8) -> Diagnosis {
    let id = mod_id_of(m);
    Diagnosis::new(
        "mod_code_crash",
        Category::ModConflict,
        Severity::Critical,
        confidence,
        "Error inside a mod",
        format!(
            "The game closed inside the code of {}. A newer version of the mod usually fixes it; if not, disable it.",
            m.file_name
        ),
    )
    .culprit(id.clone())
    .param("mod_file", &m.file_name)
    .fix(FixAction::UpdateMod {
        mod_id: id,
        file_name: Some(m.file_name.clone()),
    })
}

re!(NATIVE_LIBRARY, r"(?m)^# C\s+\[([^\]]+?)\+0x");
re!(OUTSIDE_JAVA, r"(?m)^# Problematic frame:\s*\n# [CjJ]\s");
// `j  a.b.C.method(I)V+12`, `J 109635 c2 a.b.C.method(II)B mod@1.0 (141 bytes)`.
re!(
    JAVA_FRAME,
    r"(?m)^(?:# )?[jJ]\s+(?:\d+%?\s+(?:!?\s*)?(?:c1|c2|jvmci)\s+)?([\w$.]+)\.[\w$<>]+\("
);

/// The mod of an `hs_err`: the one that ships the library that failed or, without it, the one
/// whose code is closest to the failure.
fn native_owner<'m>(input: &'m DoctorInput, hs_err: &str) -> Option<&'m ModFile> {
    if let Some(c) = NATIVE_LIBRARY.captures(hs_err) {
        let library = c[1].to_lowercase();
        let library = library.strip_prefix("lib").unwrap_or(&library);
        let library = library.replace(['_', '-'], "");
        let mut named = input.mods.iter().filter(|m| {
            let name = joined_name(m);
            m.enabled && name.len() > 4 && library.starts_with(&name)
        });
        if let (Some(m), None) = (named.next(), named.next()) {
            return Some(m);
        }
    }
    // A failure inside Java itself (its memory, its compiler) is not of the code that was running.
    if !OUTSIDE_JAVA.is_match(hs_err) {
        return None;
    }
    (JAVA_FRAME.captures_iter(hs_err))
        // Who called the native code. If it was the game, the mods below it did nothing.
        .find(|c| {
            let class = c[1].to_lowercase();
            !CALLS_NATIVE_CODE.iter().any(|p| class.starts_with(p))
        })
        .and_then(|c| class_owner(input, &c[1]))
}

/// What is between native code and whoever uses it.
const CALLS_NATIVE_CODE: [&str; 6] = ["java.", "javax.", "jdk.", "sun.", "com.sun.", "org.lwjgl."];

// --- packs y shaders (casos reales) -----------------------------------------------------------

re!(
    PACK_REMOVED,
    r"(?im)removed resource pack (.+?) from options because (it doesn't seem to exist anymore|it is no longer compatible)"
);

/// The part of the name that does not change between versions
/// (`FreshAnimations_v1.10.5` -> `freshanimations`).
pub(crate) fn pack_key(name: &str) -> String {
    let lower = name.to_lowercase();
    let base = lower.strip_prefix("file/").unwrap_or(&lower);
    let base = base.strip_suffix(".zip").unwrap_or(base);
    let mut key = String::new();
    for tok in base.split(|c: char| !c.is_ascii_alphanumeric()) {
        if tok.is_empty() {
            continue;
        }
        if tok.chars().any(|c| c.is_ascii_digit()) {
            break;
        }
        key.push_str(tok);
    }
    key
}

/// Another file in the list with the same "key" as `old` (only if there is one).
pub(crate) fn renamed_to<'a>(old: &str, files: &'a [String]) -> Option<&'a String> {
    let key = pack_key(old);
    if key.len() < 4 {
        return None;
    }
    let old_base = old.strip_prefix("file/").unwrap_or(old);
    let hits: Vec<&String> = files
        .iter()
        .filter(|f| f.as_str() != old_base && pack_key(f) == key)
        .collect();
    match hits.as_slice() {
        [one] => Some(one),
        _ => None,
    }
}

/// Resource packs that the game removed from `options.txt`.
pub(crate) fn resource_packs(input: &DoctorInput, out: &mut Vec<Diagnosis>) {
    let Some(log) = input.log_tail.as_deref() else {
        return;
    };
    let mut seen = Vec::new();
    for c in PACK_REMOVED.captures_iter(log) {
        let name = c[1].trim().to_owned();
        if seen.contains(&name) {
            continue;
        }
        seen.push(name.clone());
        let packs = &input.resource_packs;
        let file = name.strip_prefix("file/").unwrap_or(&name).to_owned();
        // Up to 1.12 all go without `file/`. Later it is one that a mod brings, and not a file,
        // unless there is one with that name.
        if file == name
            && !name.ends_with(".zip")
            && !packs.contains(&name)
            && renamed_to(&name, packs).is_none()
        {
            continue;
        }
        if c[2].to_lowercase().contains("exist") {
            let mut d = Diagnosis::new(
                "resource_pack_missing",
                Category::CorruptedFile,
                Severity::Warning,
                90,
                "Resource pack removed from the selection",
                format!(
                    "The game removed {file} from the enabled packs because the file no longer exists."
                ),
            )
            .culprit(file.clone())
            .param("pack", &file);
            if let Some(new) = renamed_to(&file, &input.resource_packs) {
                d.explanation.push_str(&format!(
                    " It seems to have been renamed to {new}: enabling it is proposed."
                ));
                d = d
                    .param("renamed_to", new)
                    .fix(FixAction::SelectResourcePack { file: new.clone() });
            }
            out.push(d);
        } else {
            out.push(
                Diagnosis::new(
                    "resource_pack_incompatible",
                    Category::CorruptedFile,
                    Severity::Warning,
                    85,
                    "Resource pack for another version",
                    format!(
                        "The game disabled {file} because its format is for another Minecraft version. Look for a version of the pack for this game version."
                    ),
                )
                .culprit(file.clone())
                .param("pack", &file),
            );
        }
    }
}

/// Shaders: the chosen pack no longer exists, or it uses biomes from a newer version.
pub(crate) fn shaders(input: &DoctorInput, out: &mut Vec<Diagnosis>) {
    let Some(selected) = input.shader_pack.as_deref().filter(|s| !s.is_empty()) else {
        return;
    };
    let lower = selected.to_lowercase();
    if matches!(lower.as_str(), "(internal)" | "off" | "(off)") {
        return;
    }
    if !input.shader_packs.is_empty() && !input.shader_packs.iter().any(|f| f == selected) {
        let mut d = Diagnosis::new(
            "shader_pack_missing",
            Category::CorruptedFile,
            Severity::Warning,
            90,
            "The selected shader no longer exists",
            format!("The shader configuration points to {selected}, which is not in shaderpacks/."),
        )
        .culprit(selected.to_owned())
        .param("pack", selected);
        if let Some(new) = renamed_to(selected, &input.shader_packs) {
            d.explanation.push_str(&format!(
                " It seems to have been renamed to {new}: selecting it is proposed."
            ));
            d = d
                .param("renamed_to", new)
                .fix(FixAction::SetShaderPack { file: new.clone() });
        }
        out.push(d);
    }
    let log = input.log_tail.as_deref().unwrap_or("").to_lowercase();
    if let Some(pos) = log.find("unknown variable: biome_") {
        let var: String = log[pos + "unknown variable: ".len()..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        out.push(
            Diagnosis::new(
                "shader_newer_than_game",
                Category::ModConflict,
                Severity::Warning,
                85,
                "Shader for a newer game version",
                format!(
                    "The shader {selected} uses the biome {} which does not exist in this Minecraft version, so it does not load. Install an older version of the shader.",
                    var.to_uppercase()
                ),
            )
            .culprit(selected.to_owned())
            .param("pack", selected)
            .param("variable", var.to_uppercase()),
        );
    }
}

/// `OpenGL is not supported` with Iris: warns that Iris does not work with Vulkan and to
/// try without mods before blaming one (real case: it was the environment).
pub(crate) fn opengl_hint(input: &DoctorInput, found: &mut [Diagnosis]) {
    let Some(d) = found
        .iter_mut()
        .find(|d| d.kind == "vanilla_opengl_not_supported")
    else {
        return;
    };
    let iris = input
        .mods
        .iter()
        .any(|m| m.enabled && m.file_name.to_lowercase().starts_with("iris"));
    d.explanation.push_str(
        " Before blaming a mod, try the mod-free version on the same machine: if it also fails, it is the driver or the environment (for example, launching outside the Flatpak).",
    );
    if iris {
        d.explanation.push_str(
            " Iris does not work with the Vulkan renderer, so without OpenGL it will certainly close.",
        );
    }
}

#[cfg(test)]
mod props;

#[cfg(test)]
mod tests;
