//! Signatures of known problems. Text comparisons are done in lowercase on the crash
//! report, the `hs_err` and the tail of the log.

use std::cell::Cell;
use std::sync::LazyLock;

use regex::Regex;

use super::version::Version;
use super::{Category, Diagnosis, DoctorInput, FixAction, JarMeta, ModFile, Severity, settled};
use super::{closing, fabric_messages, metadata, rules};
use crate::instance::LoaderKind;

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("valid regular expression"));
    };
}

/// Mod ids too generic to point at them as culprits.
const GENERIC_IDS: [&str; 8] = [
    "minecraft",
    "java",
    "mixin",
    "mixins",
    "mod",
    "default",
    "common",
    "json",
];

/// Lowercase text ready to search.
pub(crate) struct Ctx<'a> {
    pub input: &'a DoctorInput,
    /// Crash report + `hs_err`.
    primary: String,
    /// `primary` + the tail of the log.
    all: String,
    pub crashed: bool,
    /// Something the loader complained about is already solved (see [`settled`]).
    pub settled: Cell<bool>,
}

impl<'a> Ctx<'a> {
    pub fn new(input: &'a DoctorInput) -> Self {
        let lower = |t: &Option<String>| {
            let text = strip_colors(&t.as_deref().unwrap_or("").to_lowercase());
            fabric_messages::in_english(&text).into_owned()
        };
        let primary = format!(
            "{}\n{}",
            lower(&input.crash_text),
            lower(&input.hs_err_text)
        );
        let all = format!("{primary}\n{}", lower(&input.log_tail));
        let crashed = is_crash(input);
        Self {
            input,
            primary,
            all,
            crashed,
            settled: Cell::new(false),
        }
    }

    fn has(&self, needle: &str) -> bool {
        self.all.contains(needle)
    }

    fn has_any(&self, needles: &[&str]) -> bool {
        needles.iter().any(|n| self.all.contains(n))
    }

    /// Base confidence; lower if the evidence is only in the log and not in a crash report.
    fn conf(&self, base: u8, needles: &[&str]) -> u8 {
        if needles.iter().any(|n| self.primary.contains(n)) {
            base
        } else {
            base.saturating_sub(15)
        }
    }

    fn mods(&self) -> &[ModFile] {
        &self.input.mods
    }

    /// The jar of an active mod declares that exact id.
    fn has_mod_id(&self, id: &str) -> bool {
        let jars = self.input.jars.iter().flatten();
        jars.filter_map(|j| match j {
            JarMeta::Mods { mods, .. } => Some(mods),
            JarMeta::Corrupt { .. } => None,
        })
        .flatten()
        .any(|m| m.id.eq_ignore_ascii_case(id))
    }

    /// The id of an active mod that is the same as `id` with other signs or the loader at the end.
    fn renamed(&self, id: &str) -> Option<String> {
        let plain = |x: &str| {
            let x = x.to_lowercase().replace(['_', '-'], "");
            if x == "fabric" {
                return "fabricapi".to_owned();
            }
            x
        };
        let without_loader = |x: &str| {
            let short = x.strip_suffix("neoforge").or(x.strip_suffix("forge"));
            (short.or(x.strip_suffix("fabric")).unwrap_or(x)).to_owned()
        };
        let id = id.to_lowercase();
        if PLATFORM_IDS.contains(&id.as_str()) || id == "java" {
            return None;
        }
        // Names lost the loader at the end, not the other way round: what is there with it is old.
        let asked = [plain(&id), without_loader(&plain(&id))];
        let jars = self.input.jars.iter().flatten();
        let mut mods = jars
            .filter_map(|j| match j {
                JarMeta::Mods { mods, .. } => Some(mods),
                JarMeta::Corrupt { .. } => None,
            })
            .flatten()
            .filter(|m| m.enabled);
        if mods.clone().any(|m| m.id.eq_ignore_ascii_case(&id)) {
            return None;
        }
        // The build for another loader has the same name too, and it does not count here.
        let same = |m: &&metadata::ModMeta| {
            let there = m.id.to_lowercase();
            // The Fabric API was called `fabric` once.
            there != "fabric" && asked.contains(&plain(&there))
        };
        mods.find(|m| same(m) && metadata::loads_here(self.input, m))
            .map(|m| m.id.clone())
    }

    /// The active mods with that id: the one that the jars say, and only if none does, their names.
    fn files_of(&self, id: &str) -> Vec<&'a ModFile> {
        let input: &'a DoctorInput = self.input;
        let named: Vec<&str> = input
            .jars
            .iter()
            .flatten()
            .filter_map(|j| match j {
                JarMeta::Mods { mods, .. } => Some(mods),
                JarMeta::Corrupt { .. } => None,
            })
            .flatten()
            .filter(|m| m.id.eq_ignore_ascii_case(id))
            .map(|m| m.file.as_str())
            .collect();
        let own = |f: &&ModFile| f.enabled && named.contains(&f.file_name.as_str());
        let files: Vec<_> = input.mods.iter().filter(own).collect();
        if named.is_empty() {
            return mods_for_id(&input.mods, id);
        }
        files
    }
}

/// What the server (also the one of a single-player world) logs when it stops by an error.
pub(crate) const SERVER_EXCEPTION: &str = "Encountered an unexpected exception";

/// Did the game open a world and then close by itself, without an error? Then nothing stopped it
/// from starting, whatever the log complained about.
pub(crate) fn played(ctx: &Ctx) -> bool {
    !ctx.crashed
        && ctx.input.ending.is_some_and(|e| !e.is_failure())
        && ctx.has_any(&[
            "joined the game",
            "logged in with entity id",
            "starting integrated minecraft server",
            "]: done (",
        ])
}

/// Was there an abnormal exit? Crash report, `hs_err`, how the process ended or marks in the log.
pub(crate) fn is_crash(input: &DoctorInput) -> bool {
    if input.crash_text.is_some()
        || input.hs_err_text.is_some()
        || input.ending.is_some_and(super::ending::game_failed)
    {
        return true;
    }
    let log = input.log_tail.as_deref().unwrap_or("").to_lowercase();
    [
        "---- minecraft crash report ----",
        "game crashed",
        "a fatal error has been detected by the java runtime environment",
        "error occurred during initialization of vm",
        "could not create the java virtual machine",
        "exception in thread \"main\"",
        &SERVER_EXCEPTION.to_lowercase(),
    ]
    .iter()
    .any(|m| log.contains(m))
}

// --- utilidades ---------------------------------------------------------------

re!(COLOR_CODE, r"§[0-9a-fk-or]");

/// Forge writes its messages in the log with Minecraft colour codes («Mod §ejei§r
/// requires §6forge§r…»).
fn strip_colors(text: &str) -> String {
    COLOR_CODE.replace_all(text, "").into_owned()
}

fn window(text: &str, pos: usize, before: usize, after: usize) -> &str {
    let mut start = pos.saturating_sub(before);
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (pos + after).min(text.len());
    while !text.is_char_boundary(end) {
        end += 1;
    }
    &text[start..end]
}

/// Does any occurrence of `anchor` have any of the `markers` nearby?
fn near(text: &str, anchor: &str, markers: &[&str], radius: usize) -> bool {
    text.match_indices(anchor).any(|(pos, _)| {
        let w = window(text, pos, radius, radius + anchor.len());
        markers.iter().any(|m| w.contains(m))
    })
}

fn stem(file_name: &str) -> String {
    let lower = file_name.to_lowercase();
    lower
        .strip_suffix(".disabled")
        .unwrap_or(&lower)
        .strip_suffix(".jar")
        .unwrap_or(&lower)
        .to_owned()
}

fn tokens(stem: &str) -> Vec<&str> {
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect()
}

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Primer mod activo cuyo nombre de archivo aparece en `text`.
fn find_mod_in<'m>(mods: &'m [ModFile], text: &str) -> Option<&'m ModFile> {
    mods.iter().filter(|m| m.enabled).find(|m| {
        let n = m.file_name.to_lowercase();
        n.len() >= 5 && text.contains(&n)
    })
}

/// Active mods whose file corresponds to a mod id (`sodium`, `fabric-api`).
/// First those that start with the id; if there are none, those that contain it.
pub(crate) fn mods_for_id<'m>(mods: &'m [ModFile], id: &str) -> Vec<&'m ModFile> {
    let id = norm(id);
    if id.len() < 3 {
        return Vec::new();
    }
    let enabled = || mods.iter().filter(|m| m.enabled);
    let starts: Vec<_> = enabled()
        .filter(|m| norm(&stem(&m.file_name)).starts_with(&id))
        .collect();
    if !starts.is_empty() {
        return starts;
    }
    enabled()
        .filter(|m| norm(&stem(&m.file_name)).contains(&id))
        .collect()
}

/// The active file called like that id and then the version. Not `jeiintegration` for `jei`: the
/// jars of old Forge do not say their id.
fn file_named<'m>(mods: &'m [ModFile], id: &str) -> Option<&'m ModFile> {
    let id = norm(id);
    mods.iter().filter(|m| m.enabled).find(|m| {
        let name = norm(&stem(&m.file_name));
        let Some(mut rest) = name.strip_prefix(&id) else {
            return false;
        };
        for word in ["universal", "forge", "mc", "v"] {
            rest = rest.strip_prefix(word).unwrap_or(rest);
        }
        rest.is_empty() || rest.starts_with(|c: char| c.is_ascii_digit())
    })
}

fn round_down_512(mb: u64) -> u32 {
    (mb / 512 * 512).min(u32::MAX as u64) as u32
}

/// Reasonable memory for this machine: half the RAM, between 1 and 8 GB.
fn sane_memory_mb(total: Option<u64>) -> u32 {
    match total {
        Some(t) => round_down_512((t / 2).clamp(1024, 8192)),
        None => 4096,
    }
}

/// More memory than the current one without going over 70 % of the RAM.
fn more_memory_mb(current: u32, total: Option<u64>) -> Option<u32> {
    let current64 = u64::from(current);
    let target = (current64 + 1024).max(current64 * 3 / 2);
    let cap = total.map_or(16384, |t| t * 7 / 10);
    let suggested = round_down_512(target.min(cap));
    (suggested > current).then_some(suggested)
}

/// Less memory than the current one: three quarters, without going over 60 % of the RAM.
pub(crate) fn less_memory_mb(current: u32, total: Option<u64>) -> Option<u32> {
    let mut target = u64::from(current) * 3 / 4;
    if let Some(t) = total {
        target = target.min(t * 6 / 10);
    }
    let suggested = round_down_512(target).max(1024);
    (suggested < current).then_some(suggested)
}

fn has_kind(out: &[Diagnosis], kinds: &[&str]) -> bool {
    out.iter().any(|d| kinds.contains(&d.kind.as_str()))
}

// --- execution ----------------------------------------------------------------

/// Signatures that depend on the text of the logs.
pub(crate) fn run_text(ctx: &Ctx) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    java_version(ctx, &mut out);
    reserve_space(ctx, &mut out);
    out_of_memory(ctx, &mut out);
    bad_jvm_flag(ctx, &mut out);
    mixin_crash(ctx, &mut out);
    dependencies(ctx, &mut out);
    forge_incompatible_mods(ctx, &mut out);
    fabric_incompatible_mods(ctx, &mut out);
    duplicate_mods(ctx, &mut out);
    corrupted_archive(ctx, &mut out);
    corrupted_options(ctx, &mut out);
    corrupted_servers_dat(ctx, &mut out);
    session_lock(ctx, &mut out);
    world_tick_crash(ctx, &mut out);
    verify_error(ctx, &mut out);
    native_driver_crash(ctx, &mut out);
    mod_needs_newer_opengl(ctx, &mut out);
    optifine_incompatibility(ctx, &mut out);
    wrong_loader_mod(ctx, &mut out);
    loader_install_broken(ctx, &mut out);
    simple_signatures(ctx, &mut out);
    out
}

/// Checks that do not need a crash: mods incompatible with each other and memory.
pub(crate) fn run_static(input: &DoctorInput) -> Vec<Diagnosis> {
    let mut out = Vec::new();
    incompatible_pairs(input, &mut out);
    memory_checks(input, &mut out);
    out
}

pub(crate) fn unknown_crash(input: &DoctorInput) -> Diagnosis {
    let excerpt = super::crash_excerpt(input);
    let mut d = Diagnosis::new(
        "unknown_crash",
        Category::Unknown,
        Severity::Warning,
        30,
        "The game closed unexpectedly",
        "The doctor does not recognise the cause.",
    );
    if let Some(e) = excerpt {
        d = d.param("excerpt", e);
    }
    d
}

// --- Java y memoria -------------------------------------------------------------

re!(
    CLASS_VERSION,
    r"(?:class file version|unsupported major\.minor version) (\d+)\.\d+"
);
// Forge and NeoForge: `features.<mod>.javaVersion` of the metadata of a mod.
re!(
    JAVA_BOUND,
    r"featurename=javaversion, featurebound=[\[(](\d+)[^\])]*[\])], modinfo=([a-z0-9_]+)"
);
re!(RECOGNIZES_UP_TO, r"class file versions up to (\d+)\.\d+");
re!(ASM_MAJOR, r"unsupported class file major version (\d+)");

// LaunchWrapper (Forge up to 1.12.2) only starts with Java 8.
re!(
    LAUNCHWRAPPER_NEW_JAVA,
    r"appclassloader cannot be cast to [^\n]*java\.net\.urlclassloader[^\n]*\n\s*at net\.minecraft\.launchwrapper\.launch\.<init>"
);
re!(
    MIXIN_CANNOT_READ,
    r"error loading class: java/[^\n]* class file major version (\d+)"
);

// What the game itself asks for and the newest ones no longer bring.
re!(
    JAVA_PART_MISSING,
    r"findexception: module jdk\.crypto\.ec not found, required by"
);

/// The Java in use is newer than what this game can start with. Mixin also warns in games that
/// work, so it only counts if what it could not read is what closed the game.
fn java_too_new(ctx: &Ctx) -> bool {
    if LAUNCHWRAPPER_NEW_JAVA.is_match(&ctx.all)
        // Java 21 still brings it.
        || (JAVA_PART_MISSING.is_match(&ctx.all)
            && ctx.input.required_java.is_some_and(|r| r <= 21))
    {
        return true;
    }
    let in_use = MIXIN_CANNOT_READ
        .captures(&ctx.all)
        .and_then(|c| c[1].parse().ok())
        .and_then(java_of_class_version);
    // The last error of Mixin, with its causes.
    let last = ctx.all.rsplit_once("mixintransformererror: ");
    last.is_some_and(|(_, causes)| causes.contains("classmetadatanotfoundexception: java."))
        && in_use
            .zip(ctx.input.required_java)
            .is_some_and(|(in_use, required)| in_use > required)
}

fn java_of_class_version(v: u32) -> Option<u32> {
    (v >= 49).then(|| v - 44)
}

fn java_version(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    if let Some(c) = JAVA_BOUND.captures(&ctx.all)
        && let Ok(major) = c[1].parse::<u32>()
    {
        out.push(
            Diagnosis::new(
                "java_version_mismatch",
                Category::Java,
                Severity::Critical,
                ctx.conf(95, &["featurename=javaversion"]),
                "Incompatible Java version",
                format!("The mod {} only works with Java {major}.", &c[2]),
            )
            .param("required", major)
            .param("only_for", &c[2])
            .fix(FixAction::InstallJava { major }),
        );
        return;
    }
    if java_too_new(ctx) {
        // Without the version of the game it can only be the one of LaunchWrapper.
        let major = ctx.input.required_java.unwrap_or(8);
        let game = match &ctx.input.mc {
            Some(mc) => format!("Minecraft {mc}"),
            None => "Minecraft".to_owned(),
        };
        out.push(
            Diagnosis::new(
                "java_version_mismatch",
                Category::Java,
                Severity::Critical,
                90,
                "Incompatible Java version",
                format!("{game} only works with Java {major}."),
            )
            .param("required", major)
            .param("only_for", game)
            .fix(FixAction::InstallJava { major }),
        );
        return;
    }
    let err = [
        "unsupportedclassversionerror",
        "has been compiled by a more recent version of the java runtime",
        "unsupported major.minor version",
    ];
    if ctx.has_any(&err) {
        let cap = |re: &Regex| {
            re.captures(&ctx.all)
                .and_then(|c| c[1].parse::<u32>().ok())
                .and_then(java_of_class_version)
        };
        let required = cap(&CLASS_VERSION).or(ctx.input.required_java);
        let mut d = Diagnosis::new(
            "java_version_mismatch",
            Category::Java,
            Severity::Critical,
            ctx.conf(90, &err),
            "Incompatible Java version",
            match required {
                Some(r) => format!(
                    "The game or a mod needs Java {r} or newer, and an older one is in use."
                ),
                None => "The game or a mod needs a newer Java than the one in use.".to_owned(),
            },
        );
        if let Some(r) = required {
            d = d
                .param("required", r)
                .fix(FixAction::InstallJava { major: r });
        }
        if let Some(cur) = cap(&RECOGNIZES_UP_TO) {
            d = d.param("current", cur);
        }
        out.push(d);
    } else if let Some(v) = ASM_MAJOR
        .captures(&ctx.all)
        .and_then(|c| c[1].parse::<u32>().ok())
    {
        // It is thrown by ASM: the usual cause is that the Java is newer than what the loader
        // or a mod understands.
        let mut d = Diagnosis::new(
            "java_version_mismatch",
            Category::Java,
            Severity::Warning,
            ctx.conf(60, &["unsupported class file major version"]),
            "Incompatible Java version",
            "A game tool does not understand the classes of the Java in use. Try the Java recommended for this Minecraft version.",
        )
        .param("class_file_major", v);
        if let Some(r) = ctx.input.required_java {
            d = d
                .param("required", r)
                .fix(FixAction::InstallJava { major: r });
        }
        out.push(d);
    }
}

re!(RESERVE_KB, r"could not reserve enough space for (\d+)kb");

fn reserve_space(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = ["could not reserve enough space for"];
    if !ctx.has_any(&key) {
        return;
    }
    let current = ctx.input.memory_mb;
    let suggested = less_memory_mb(current, ctx.input.total_memory_mb);
    let mut d = Diagnosis::new(
        "reserve_space_failed",
        Category::Memory,
        Severity::Critical,
        ctx.conf(90, &key),
        "The requested memory could not be reserved",
        format!(
            "The JVM could not reserve {current} MB. Allocate less memory, close other applications or use a 64-bit Java."
        ),
    )
    .param("current", current);
    if let Some(kb) = RESERVE_KB.captures(&ctx.all) {
        d = d.param("requested_kb", &kb[1]);
    }
    if let Some(t) = ctx.input.total_memory_mb {
        d = d.param("total", t);
    }
    if let Some(s) = suggested {
        d = d.param("suggested", s).fix(FixAction::SetMemory { mb: s });
    }
    out.push(d);
}

// A list without end, the memory of the graphics card or the one that LWJGL keeps apart.
re!(
    NOT_THE_HEAP,
    r"outofmemoryerror: (?:requested array size exceeds|out of stack space|failed to (?:allocate|resize))"
);

/// The graphics card or the memory of LWJGL ran out: whoever asked for it last is not to blame.
pub(crate) fn no_graphics_memory(ctx: &Ctx) -> bool {
    ctx.has_any(&[
        "outofmemoryerror: failed to allocate",
        "outofmemoryerror: failed to resize",
    ])
}

fn out_of_memory(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let native = [
        "unable to create native thread",
        "insufficient memory for the java runtime environment",
        "native memory allocation (mmap) failed",
        "native memory allocation (malloc) failed",
    ];
    let generic = ["java.lang.outofmemoryerror", "out of memory"];
    let current = ctx.input.memory_mb;
    let total = ctx.input.total_memory_mb;
    if ctx.has_any(&native) {
        let suggested = less_memory_mb(current, total).filter(|_| {
            // It only makes sense to lower the memory if it is a large part of the RAM.
            total.is_none_or(|t| u64::from(current) * 10 > t * 5)
        });
        let mut d = Diagnosis::new(
            "out_of_memory",
            Category::Memory,
            Severity::Critical,
            ctx.conf(85, &native),
            "The system ran out of native memory",
            "The JVM could not get more memory from the system. Close other applications or reduce the memory allocated to the game.",
        )
        .param("current", current)
        .param("scope", "native");
        if let Some(t) = total {
            d = d.param("total", t);
        }
        if let Some(s) = suggested {
            d = d.param("suggested", s).fix(FixAction::SetMemory { mb: s });
        }
        out.push(d);
    } else if ctx.has_any(&generic)
        && !has_kind(out, &["reserve_space_failed"])
        // What ran out was not the memory of the game: more of it does not help.
        && (ctx.has_any(&["java heap space", "gc overhead limit"])
            || !NOT_THE_HEAP.is_match(&ctx.all))
    {
        let suggested = more_memory_mb(current, total);
        let mut d = Diagnosis::new(
            "out_of_memory",
            Category::Memory,
            Severity::Critical,
            ctx.conf(85, &generic),
            "The game ran out of memory",
            format!("The game used up the {current} MB allocated. Try more memory."),
        )
        .param("current", current)
        .param("scope", "heap");
        if let Some(t) = total {
            d = d.param("total", t);
        }
        if let Some(s) = suggested {
            d = d.param("suggested", s).fix(FixAction::SetMemory { mb: s });
        }
        out.push(d);
    }
}

re!(UNRECOGNIZED_VM, r"unrecognized vm option '([^'\n]+)'");
re!(UNRECOGNIZED_OPT, r"unrecognized option:?\s*([^\s]+)");
// A known option with a value that Java does not understand (`-Xmx4GB` instead of `-Xmx4G`).
re!(
    INVALID_VALUE,
    r"(?:invalid (?:maximum|initial) heap size: |improperly specified vm option ')([^\s']+)"
);

fn bad_jvm_flag(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let args = &ctx.input.jvm_args;
    // -Xmx in the arguments below the -Xms that the launcher sets.
    if ctx.has("initial heap size set to a larger value than the maximum heap size") {
        let xmx = args
            .iter()
            .rev()
            .find(|a| a.to_lowercase().starts_with("-xmx"));
        let mut d = Diagnosis::new(
            "bad_jvm_flag",
            Category::JvmArgs,
            Severity::Critical,
            ctx.conf(85, &["initial heap size"]),
            "Maximum memory lower than initial",
            "The -Xmx in the instance arguments is lower than the initial memory. Remove it and set the memory in the instance settings.",
        );
        if let Some(arg) = xmx {
            d = d
                .culprit(arg.clone())
                .fix(FixAction::RemoveJvmArg { arg: arg.clone() });
        }
        out.push(d);
        return;
    }
    let invalid_value = INVALID_VALUE.captures(&ctx.all);
    let bad_value = invalid_value.is_some();
    let token = invalid_value
        .or_else(|| UNRECOGNIZED_VM.captures(&ctx.all))
        .or_else(|| UNRECOGNIZED_OPT.captures(&ctx.all))
        .map(|c| c[1].trim().to_owned());
    let generic = [
        "could not create the java virtual machine",
        "error occurred during initialization of vm",
    ];
    let generic_hit = ctx.has_any(&generic)
        && !has_kind(
            out,
            &[
                "reserve_space_failed",
                "out_of_memory",
                "java_version_mismatch",
            ],
        );
    if token.is_none() && !generic_hit {
        return;
    }
    let base = if token.is_some() { 85 } else { 45 };
    let needles = [
        "unrecognized",
        "heap size:",
        "improperly specified vm option",
        "could not create the java virtual machine",
        "error occurred during initialization of vm",
    ];
    let culprit = token.as_deref().and_then(|t| {
        let t = t.trim_start_matches(['+', '-', ':']).to_lowercase();
        (t.len() >= 3)
            .then(|| args.iter().find(|a| a.to_lowercase().contains(&t)))
            .flatten()
    });
    // An option that the user did not set was added by the launcher or the loader: if the
    // JVM does not know it, the Java is older than what the game asks for.
    if let (Some(t), None, true, false) = (&token, culprit, args.is_empty(), bad_value) {
        let mut d = Diagnosis::new(
            "java_version_mismatch",
            Category::Java,
            Severity::Critical,
            ctx.conf(70, &needles),
            "Incompatible Java version",
            format!("The Java in use does not recognise the option {t}, which is not in the instance arguments: the launcher or the loader adds it, so the Java is older than the game requires (or it comes from JAVA_TOOL_OPTIONS)."),
        )
        .param("flag", t);
        if let Some(r) = ctx.input.required_java {
            d = d
                .param("required", r)
                .fix(FixAction::InstallJava { major: r });
        }
        out.push(d);
        return;
    }
    let d = match (culprit, args.is_empty()) {
        (Some(arg), _) => Diagnosis::new(
            "bad_jvm_flag",
            Category::JvmArgs,
            Severity::Critical,
            ctx.conf(base + 5, &needles),
            "Invalid JVM argument",
            format!("The JVM does not recognise the argument {arg}. Remove it from the instance arguments."),
        )
        .culprit(arg.clone())
        .fix(FixAction::RemoveJvmArg { arg: arg.clone() }),
        (None, false) => Diagnosis::new(
            "bad_jvm_flag_unknown",
            Category::JvmArgs,
            Severity::Critical,
            ctx.conf(base - 20, &needles),
            "The JVM arguments prevent startup",
            "The JVM could not start and the instance has custom arguments. Clearing them usually fixes it.",
        )
        .fix(FixAction::ClearJvmArgs),
        (None, true) => Diagnosis::new(
            "bad_jvm_flag_no_custom_args",
            Category::JvmArgs,
            Severity::Critical,
            ctx.conf(base - 25, &needles),
            "The JVM could not start",
            "The instance has no custom arguments; check the JAVA_TOOL_OPTIONS variable and the chosen Java.",
        ),
    };
    out.push(match token {
        Some(t) => d.param("flag", t),
        None => d,
    });
}

// --- mods -------------------------------------------------------------------------

re!(
    MIXIN_FROM_MOD,
    r"(?:from mod|mixin apply for mod)\s+'?([a-z0-9_\-]+)"
);
re!(MIXIN_JSON_PREFIX, r"([a-z0-9_\-]+)\.mixins?\.json");
re!(MIXIN_JSON_SUFFIX, r"mixins?\.([a-z0-9_\-]+)\.json");

/// How Mixin words the failure itself: these lines name the mixin that did not apply.
const MIXIN_FAILURE: [&str; 9] = [
    "failed during",
    "failed injection check",
    "critical injection failure",
    "attach error for",
    "mixin apply for mod",
    "mixinapplyerror",
    "invalidinjectionexception",
    "invalidmixinexception",
    "mixinpreprocessorexception",
];

/// Mod ids that Mixin names, from most to least reliable; each one also by its first
/// segment. Only the lines of the failure count, if there are any. A trace frame lists
/// every mixin of its class and a warning is about another mixin: neither is evidence.
fn mixin_candidates(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("at ") && !l.contains("/warn]"))
        .collect();
    let failure: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| MIXIN_FAILURE.iter().any(|f| l.contains(f)))
        .collect();
    let ids = |lines: &[&str]| {
        let mut ids: Vec<String> = Vec::new();
        for re in [&MIXIN_FROM_MOD, &MIXIN_JSON_PREFIX, &MIXIN_JSON_SUFFIX] {
            for c in lines.iter().flat_map(|l| re.captures_iter(l)) {
                let id = c[1].to_owned();
                let head = id.split(['-', '_', '.']).next().unwrap_or("").to_owned();
                for t in [id, head] {
                    if t.len() >= 3 && !GENERIC_IDS.contains(&t.as_str()) && !ids.contains(&t) {
                        ids.push(t);
                    }
                }
            }
        }
        ids
    };
    let from_failure = ids(&failure);
    if from_failure.is_empty() {
        ids(&lines)
    } else {
        from_failure
    }
}

/// The log without its warnings, which can have a trace. What the game prints when it dies, the
/// report or the error of a thread, comes without an entry of its own.
fn without_warnings(log: &str) -> String {
    let mut warning = false;
    let mut kept = String::with_capacity(log.len());
    for l in log.lines() {
        if closing::ENTRY.is_match(l) {
            warning = l.contains("/warn]");
        } else if l.starts_with("----") || l.starts_with("exception in thread ") {
            warning = false;
        }
        if !warning {
            kept.push_str(l);
            kept.push('\n');
        }
    }
    kept
}

fn mixin_crash(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = [
        "mixinapplyerror",
        "mixintransformererror",
        "invalidmixinexception",
        "mixin apply failed",
        "mixin transformation of",
    ];
    // Mixin warns of one that the game can do without.
    let (report, log) = ctx.all.split_at(ctx.primary.len());
    let text = format!("{report}{}", without_warnings(log));
    let has = |k: &str| text.contains(k);
    if !(key.iter().any(|k| has(k)) || (has("mixin") && has("failed to apply"))) {
        return;
    }
    // Any mod would fail with that Java.
    if java_too_new(ctx) {
        return;
    }
    let candidates = mixin_candidates(&text);
    let found = candidates.iter().find_map(|c| {
        let m = ctx.files_of(c);
        (!m.is_empty()).then_some((c, m))
    });
    let conf = ctx.conf(80, &key);
    let d = match found {
        Some((id, files)) => {
            let first = files[0];
            let mut d = Diagnosis::new(
                "mixin_crash_known",
                Category::ModConflict,
                Severity::Critical,
                if files.len() > 1 { conf.saturating_sub(10) } else { conf },
                "A mod failed to apply (Mixin)",
                format!("The mod '{id}' ({}) causes a Mixin error; it is usually an incompatibility with another mod or with the game version.", first.file_name),
            )
            .culprit(first.file_name.clone())
            .param("mod_id", id)
            .fix(FixAction::DisableMod { file_name: first.file_name.clone() });
            if files.len() > 1 {
                let alts: Vec<_> = files.iter().skip(1).map(|f| f.file_name.as_str()).collect();
                d = d.param("alternatives", alts.join(", "));
            }
            d
        }
        None => {
            let mut d = Diagnosis::new(
                "mixin_crash_unknown",
                Category::ModConflict,
                Severity::Critical,
                conf.saturating_sub(25),
                "A mod failed to apply (Mixin)",
                "A mod could not apply its changes to the game, and the log does not say which one.",
            );
            if let Some(c) = candidates.first() {
                d = d.culprit(c.clone());
            }
            d
        }
    };
    out.push(d);
}

re!(
    FORGE_DEP,
    r"mod id: '([^']+)', requested by: '([^']+)', expected range: '([^']+)', actual version: '([^']+)'"
);
re!(
    FORGE_FAILURE,
    r"\bmod ([a-z0-9_\-]+) (?:requires|only supports) ([a-z0-9_\-]+) ([^\n]+)\n\s*currently, [a-z0-9_\-]+ is ([^\n]+)"
);
re!(
    FORGE_INCOMPATIBLE,
    r"\bmod ([a-z0-9_\-]+) is incompatible with ([a-z0-9_\-]+) ([^\n]+)\n\s*currently, [a-z0-9_\-]+ is ([^\n]+)"
);
// Forge up to 1.8.9 says apart what is missing and what has another version.
re!(
    OLD_FORGE_DEP,
    r"the mod ([^\n]+?) \([^\n]*\) requires mod(s| versions) \[([^\n]+)\] to be available"
);
// The one of 1.12.2 says the same for both.
re!(
    OLD_FORGE_MISSING,
    r"missingmodsexception: mod ([^\n]+?) \([^\n]*\) requires ()\[([^\n]+)\]"
);
re!(REQUIRES_LINE, r"(?m)^.*\brequires\b.*$");
re!(
    BREAKS_LINE,
    r"(?m)^.*\bis incompatible with\b.*\byet a conflicting version is present\b.*$"
);
re!(
    FABRIC_SOLUTION,
    r"potential solution has been determined[^\n]*\n((?:[ \t]*- [^\n]*\n?)+)"
);
const ANY_VERSION: &str = "is incompatible with any version of";
re!(FIRST_NUMBER, r"(\d+)");
re!(FIRST_VERSION, r"\d+(?:\.\d+)+(?:-[a-z0-9.]+)?");
re!(PRESENT_VERSION, r"\bpresent: *v?(\d[^\s!,]*)");
// After the quote that closes the name: «'LambDynamicLights (Runtime)' (lambdynlights_runtime)».
re!(PAREN_ID, r"'\s*\(([a-z0-9_\-]+)\)");
re!(WORD_ID, r"^(?:mod\s+)?'?([a-z0-9_\-]+)");
// Fabric Loader before 0.12: «Could not find required mod: iris requires {minecraft @ [1.17]}»,
// «(at: litematica requires {malilib @ [>=0.10.0]})», «Mod a depends on mod {b @ [*]}».
re!(
    OLD_FABRIC_DEP,
    r"([a-z][a-z0-9_\-]*) (?:requires|depends on mod) \{([a-z][a-z0-9_\-]*) @ \[([^\n}]*)\]\}"
);

/// Dependency that is missing or does not meet the version, with whoever asks for it.
struct DepIssue {
    dependency: String,
    required_by: Option<String>,
    expected: Option<String>,
    actual: Option<String>,
}

impl DepIssue {
    /// See [`loader_is_old`]. `false` if it is not known for sure.
    fn loader_too_old(&self, input: &DoctorInput) -> bool {
        let own_loader = matches!(
            (self.dependency.as_str(), input.loader),
            ("fabricloader" | "fabric-loader", LoaderKind::Fabric)
                | ("quilt_loader", LoaderKind::Quilt)
                | ("forge", LoaderKind::Forge)
                | ("neoforge", LoaderKind::NeoForge)
        );
        let find = |t: &str| FIRST_VERSION.find(t).map(|m| m.as_str().to_owned());
        // Quilt brings its own Fabric Loader inside: if a mod asks for a newer one, Quilt is old.
        if input.loader == LoaderKind::Quilt
            && matches!(self.dependency.as_str(), "fabricloader" | "fabric-loader")
            && self.actual.is_none()
        {
            return input.loader_version.is_some();
        }
        let actual = self.actual.as_deref().and_then(find).or_else(|| {
            input
                .loader_version
                .as_deref()
                .filter(|_| own_loader)
                .and_then(find)
        });
        matches!(
            (&self.expected, actual),
            (Some(expected), Some(actual)) if loader_is_old(&self.dependency, expected, &actual)
        )
    }
}

/// `expected` asks for a newer build of the loader line that is already in use: the loader is what
/// is old and the mod is fine. `false` if it asks for another line of the loader (Forge 47 on a
/// 43), because each line is for one Minecraft version and then the mod is the wrong one.
pub(crate) fn loader_is_old(dependency: &str, expected: &str, actual: &str) -> bool {
    let line_len = match dependency {
        "fabricloader" | "fabric-loader" | "quilt_loader" | "forge" => 1,
        // NeoForge 21.1.x is for 1.21.1 and 21.4.x for 1.21.4.
        "neoforge" => 2,
        _ => return false,
    };
    let find = |t: &str| FIRST_VERSION.find(t).map(|m| m.as_str().to_owned());
    let (Some(needed), Some(actual)) = (find(expected), find(actual)) else {
        return false;
    };
    let line = |v: &str| {
        v.split('.')
            .take(line_len)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    line(&needed) == line(&actual)
        && matches!(
            (Version::parse(&needed), Version::parse(&actual)),
            (Some(n), Some(a)) if n > a
        )
}

/// A mod needs a newer build of the loader than the one of the instance.
pub(crate) fn old_loader(
    confidence: u8,
    loader: &str,
    required_by: &str,
    expected: &str,
    actual: &str,
) -> Diagnosis {
    Diagnosis::new(
        "loader_too_old",
        Category::Loader,
        Severity::Critical,
        confidence,
        "The loader is too old",
        format!(
            "{required_by} needs {loader} {expected} and this instance has {actual}. Update the loader; no mod has to be removed."
        ),
    )
    .param("loader", loader)
    .param("required_by", required_by)
    .param("expected", expected)
    .param("actual", actual)
    .fix(FixAction::UpdateLoader {
        at_least: FIRST_VERSION
            .find(expected)
            .map_or(expected, |m| m.as_str())
            .to_owned(),
    })
}

fn fabric_dep_issues(text: &str) -> (Vec<DepIssue>, Vec<DepIssue>) {
    let (mut missing, mut wrong) = (Vec::new(), Vec::new());
    for m in REQUIRES_LINE.find_iter(text) {
        let line = m.as_str();
        let is_missing = line.contains("which is missing") || line.contains("is not installed");
        let is_wrong = line.contains("wrong version")
            || line.contains("but only")
            || line.contains("but a non-matching version")
            || line.contains("which is present");
        if !(is_missing || is_wrong) {
            continue;
        }
        let Some(req_pos) = line.find("requires") else {
            continue;
        };
        let (before, after) = line.split_at(req_pos);
        let after = &after["requires".len()..];
        let Some(of_pos) = after.find(" of ") else {
            continue;
        };
        let dep_part = after[of_pos + 4..].split(", ").next().unwrap_or("");
        let dependency = PAREN_ID
            .captures_iter(dep_part)
            .last()
            .map(|c| c[1].to_owned())
            .or_else(|| WORD_ID.captures(dep_part.trim()).map(|c| c[1].to_owned()));
        let Some(dependency) = dependency else {
            continue;
        };
        // Fabric puts the id in parentheses; Quilt only the name ("Sodium requires…").
        let required_by = PAREN_ID
            .captures(before)
            .map(|c| c[1].to_owned())
            .or_else(|| {
                let name = before.rsplit([':', '-', ']']).next()?.trim();
                (!name.is_empty()).then(|| name.to_owned())
            });
        let issue = DepIssue {
            dependency,
            required_by,
            expected: Some(after[..of_pos].trim().to_owned()).filter(|s| !s.is_empty()),
            actual: PRESENT_VERSION.captures(after).map(|c| c[1].to_owned()),
        };
        if is_missing {
            missing.push(issue)
        } else {
            wrong.push(issue)
        }
    }
    // «Mod A is incompatible with version X of mod B, yet a conflicting version is
    // present»: A declara `breaks` contra B. Fabric propone cambiar A.
    // Against any version there is none to change to: see `fabric_incompatible_mods`.
    let some_version = |m: &regex::Match| !m.as_str().contains(ANY_VERSION);
    for m in BREAKS_LINE.find_iter(text).filter(some_version) {
        let ids: Vec<String> = PAREN_ID
            .captures_iter(m.as_str())
            .map(|c| c[1].to_owned())
            .collect();
        if let [declarer, .., target] = ids.as_slice() {
            wrong.push(DepIssue {
                dependency: declarer.clone(),
                required_by: Some(target.clone()),
                expected: None,
                actual: None,
            });
        }
    }
    (missing, wrong)
}

fn numbers(t: &Option<String>) -> Vec<u32> {
    FIRST_NUMBER
        .find_iter(t.as_deref().unwrap_or_default())
        .filter_map(|n| n.as_str().parse().ok())
        .collect()
}

// «before 16», «between 8 (inclusive) and 16 (exclusive)», «[8,16)».
re!(
    NOT_INCLUDED,
    r"(?:\bbefore \d+|\d \(exclusive\)|, *\d+\))\W*$"
);

/// The newest Java that a mod goes with, when the one in use is over it.
struct JavaLimit {
    from: Option<u32>,
    to: u32,
}

impl JavaLimit {
    /// The Java of the game, if the mod goes with it.
    fn fits(&self, of_game: Option<u32>) -> Option<u32> {
        match of_game {
            Some(r) => (r <= self.to && self.from.is_none_or(|from| from <= r)).then_some(r),
            None => Some(self.from.unwrap_or(self.to)),
        }
    }
}

fn java_limit(i: &DepIssue) -> Option<JavaLimit> {
    let (asked, in_use) = (numbers(&i.expected), *numbers(&i.actual).first()?);
    let last = *asked.last()?;
    let excluded = (i.expected.as_deref()).is_some_and(|e| NOT_INCLUDED.is_match(e));
    let to = if excluded {
        last.saturating_sub(1)
    } else {
        last
    };
    (in_use > to).then_some(JavaLimit {
        from: (asked.len() > 1).then_some(asked[0]),
        to,
    })
}

/// Dependencies that are not mods: if they fail, the mod that asks for them is for
/// another version of the game or the loader.
const PLATFORM_IDS: [&str; 8] = [
    "fml",
    "minecraft",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "javafml",
];

fn dependencies(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let forge_key = [
        "missing or unsupported mandatory dependencies",
        "unsupported installed mandatory dependencies",
        "unsupported installed optional dependencies",
    ];
    let (mut missing, mut wrong): (Vec<DepIssue>, Vec<DepIssue>) = (Vec::new(), Vec::new());
    let mut forge = false;
    for c in FORGE_DEP.captures_iter(&ctx.all) {
        forge = true;
        let issue = DepIssue {
            dependency: c[1].to_owned(),
            required_by: Some(c[2].to_owned()),
            expected: Some(c[3].to_owned()),
            actual: Some(c[4].to_owned()),
        };
        if c[4].contains("missing") {
            missing.push(issue)
        } else {
            wrong.push(issue)
        }
    }
    // Forge 1.20.x: «Failure message: Mod X requires Y 1.0 or above / Currently, Y is …».
    for c in FORGE_FAILURE.captures_iter(&ctx.all) {
        forge = true;
        let issue = DepIssue {
            dependency: c[2].to_owned(),
            required_by: Some(c[1].to_owned()),
            expected: Some(c[3].trim().to_owned()),
            actual: Some(c[4].trim().to_owned()),
        };
        if c[4].contains("not installed") {
            missing.push(issue)
        } else {
            wrong.push(issue)
        }
    }
    let old_forge = OLD_FORGE_DEP
        .captures_iter(&ctx.all)
        .chain(OLD_FORGE_MISSING.captures_iter(&ctx.all));
    for c in old_forge {
        forge = true;
        // «jei», «jei@4.15» or «jei@[4.15,4.16),[5,)».
        for d in c[3].split(", ") {
            let (id, expected) = d.split_once('@').map_or((d, None), |(i, v)| (i, Some(v)));
            let there = file_named(ctx.mods(), id);
            // The log is of the last game, and that file is the last one that came.
            let new = |m: &ModFile| ctx.input.last_added.contains(&m.file_name);
            if ctx.input.mods_changed && there.is_some_and(new) {
                ctx.settled.set(true);
                continue;
            }
            let issue = DepIssue {
                dependency: id.to_owned(),
                required_by: Some(c[1].to_owned()),
                expected: expected.map(str::to_owned),
                actual: None,
            };
            if &c[2] == " versions" || c[2].is_empty() && there.is_some() {
                wrong.push(issue)
            } else {
                missing.push(issue)
            }
        }
    }
    let (fm, fw) = fabric_dep_issues(&ctx.all);
    missing.extend(fm);
    wrong.extend(fw);
    for c in OLD_FABRIC_DEP.captures_iter(&ctx.all) {
        let issue = DepIssue {
            dependency: c[2].to_owned(),
            required_by: Some(c[1].to_owned()),
            expected: Some(c[3].to_owned()),
            actual: (ctx.input.loader_version.clone()).filter(|_| &c[2] == "fabricloader"),
        };
        // That Fabric says «could not find» for a mod that is there with another version too.
        if &c[3] != "*" && (issue.actual.is_some() || ctx.has_mod_id(&c[2])) {
            wrong.push(issue)
        } else {
            missing.push(issue)
        }
    }
    // Fabric also lists what an optional part of a mod asks for, and leaves that part out. If the
    // solution it proposes does not touch Java, what closed the game is the rest.
    let other = |i: &DepIssue| i.dependency != "java";
    if missing.iter().chain(&wrong).any(other)
        && FABRIC_SOLUTION
            .captures(&ctx.all)
            .is_some_and(|c| !c[1].contains("(java)") && !c[1].contains("- java "))
    {
        missing.retain(other);
        wrong.retain(other);
    }
    // What was put in or taken out after that game is no longer a problem.
    if !ctx.input.applied.is_empty() || ctx.input.mods_changed {
        let now = settled::now(ctx.input);
        let pending = |i: &DepIssue| {
            let by = i.required_by.as_deref();
            !settled::dependency(ctx.input, now.as_ref(), by, &i.dependency)
        };
        let before = missing.len() + wrong.len();
        missing.retain(pending);
        wrong.retain(pending);
        if missing.len() + wrong.len() < before {
            ctx.settled.set(true);
        }
    }

    // It is there with another name: the mod that asks for it is of another time.
    let renamed = missing.iter().find_map(|i| {
        let now = ctx.renamed(&i.dependency)?;
        Some((i.required_by.clone()?, i.dependency.clone(), now))
    });
    if let Some((by, asked, now)) = renamed {
        missing.retain(|i| i.dependency != asked);
        let file = ctx.files_of(&by).first().map(|m| m.file_name.clone());
        out.push(
            Diagnosis::new(
                "dependency_renamed",
                Category::MissingDependency,
                Severity::Critical,
                ctx.conf(90, &["requires", "dependencies"]),
                "A mod asks for another by an old name",
                format!("'{by}' asks for '{asked}', and here it is called '{now}'. Nothing is missing: update '{by}'."),
            )
            .culprit(&by)
            .param("required_by", &by)
            .param("dependency", asked)
            .param("installed", now)
            .fix(FixAction::UpdateMod { mod_id: by, file_name: file }),
        );
    }

    // Java pedida por un mod: es un problema de Java, no de mods.
    let is_java = |i: &DepIssue| i.dependency == "java";
    let java_found = missing.iter().chain(&wrong).any(is_java);
    // Unless it only goes with one older than the one of the game: then the mod is the wrong one.
    let of_old_java = |i: &DepIssue| {
        is_java(i)
            && ctx.input.required_java.is_some()
            && java_limit(i).is_some_and(|l| l.fits(ctx.input.required_java).is_none())
    };
    if let Some(j) = (missing.iter().chain(&wrong)).find(|i| is_java(i) && !of_old_java(i))
        && !has_kind(out, &["java_version_mismatch"])
    {
        let limit = java_limit(j);
        let too_new = limit.is_some();
        let required = match limit {
            Some(limit) => limit.fits(ctx.input.required_java),
            None => (numbers(&j.expected).first().copied()).or(ctx.input.required_java),
        };
        let by = j.required_by.as_deref();
        let mut d = Diagnosis::new(
            "java_version_mismatch",
            Category::Java,
            Severity::Critical,
            ctx.conf(90, &["(java)"]),
            "Incompatible Java version",
            match required {
                Some(r) if too_new => {
                    format!("{} only works with Java {r}.", by.unwrap_or("A mod"))
                }
                Some(r) => format!("A mod or the game needs Java {r} or newer."),
                None => "A mod or the game needs a different Java version.".to_owned(),
            },
        );
        if let Some(by) = by {
            d = d.param("required_by", by);
            if too_new && required.is_some() {
                d = d.param("only_for", by);
            }
        }
        if let Some(r) = required {
            d = d
                .param("required", r)
                .fix(FixAction::InstallJava { major: r });
        }
        out.push(d);
    }
    missing.retain(|i| !is_java(i));
    wrong.retain(|i| !is_java(i) || of_old_java(i));
    // Game or loader on another version: the culprit is the mod that asks for it.
    let (platform, rest): (Vec<DepIssue>, Vec<DepIssue>) = missing
        .into_iter()
        .partition(|i| PLATFORM_IDS.contains(&i.dependency.as_str()));
    missing = rest;
    wrong.extend(platform);
    let is_platform = |i: &DepIssue| is_java(i) || PLATFORM_IDS.contains(&i.dependency.as_str());
    let loader_too_old = |i: &DepIssue| i.loader_too_old(ctx.input);
    // If a mod is for another game version, whatever it is missing does not matter.
    let other_version: Vec<String> = wrong
        .iter()
        .filter(|i| is_platform(i) && !loader_too_old(i))
        .filter_map(|i| i.required_by.clone())
        .collect();
    wrong.retain(|i| {
        !loader_too_old(i)
            || i.required_by
                .as_ref()
                .is_none_or(|by| !other_version.contains(by))
    });
    missing.retain(|i| {
        i.required_by
            .as_ref()
            .is_none_or(|by| !other_version.contains(by))
    });
    // First the platform ones whose mod is found in the folder.
    let resolvable = |i: &DepIssue| {
        i.required_by
            .as_deref()
            .is_some_and(|by| !ctx.files_of(by).is_empty())
    };
    wrong.sort_by_key(|i| (!is_platform(i), loader_too_old(i), !resolvable(i)));
    let generic = ctx.has_any(&forge_key) || ctx.has("requires version ") || ctx.has("requires {");

    if !missing.is_empty() || (generic && wrong.is_empty() && !java_found && !ctx.settled.get()) {
        let ids = unique(missing.iter().map(|i| i.dependency.as_str()));
        let by = unique(missing.iter().filter_map(|i| i.required_by.as_deref()));
        let mut d = Diagnosis::new(
            "missing_dependency",
            Category::MissingDependency,
            Severity::Critical,
            ctx.conf(
                if ids.is_empty() { 60 } else { 90 },
                &["requires", "dependencies"],
            ),
            "A mod dependency is missing",
            if ids.is_empty() {
                "A mod needs another mod or a different version that is not installed. Check the loader message.".to_owned()
            } else {
                format!(
                    "Required mods are missing: {}. Install them from Modrinth or CurseForge.",
                    ids.join(", ")
                )
            },
        );
        if let Some(first) = ids.first() {
            d = d
                .culprit(first.clone())
                .param("dependency", first)
                .param("dependencies", ids.join(", "))
                .fix(FixAction::InstallDependency {
                    mod_id: first.clone(),
                });
        }
        if !by.is_empty() {
            d = d.param("required_by", by.join(", "));
        }
        if let Some(e) = missing.first().and_then(|i| i.expected.clone()) {
            d = d.param("expected", e);
        }
        out.push(d);
    }
    if let Some(first) = wrong.first() {
        let kind = if forge {
            "forge_dependency_version_mismatch"
        } else {
            "dependency_version_mismatch"
        };
        let platform = is_platform(first);
        let requester = first
            .required_by
            .as_deref()
            .and_then(|by| ctx.files_of(by).first().copied());
        if loader_too_old(first) {
            // The loader is not a mod: nobody to blame and nothing to disable.
            let mut d = old_loader(
                ctx.conf(90, &["requires", "dependencies"]),
                &first.dependency,
                first.required_by.as_deref().unwrap_or("A mod"),
                first.expected.as_deref().unwrap_or("*"),
                first
                    .actual
                    .as_deref()
                    .or(ctx.input.loader_version.as_deref())
                    .unwrap_or("?"),
            );
            // The version asked for is of Fabric Loader: any Quilt newer than this one.
            if ctx.input.loader == LoaderKind::Quilt
                && first.dependency != "quilt_loader"
                && first.actual.is_none()
                && let Some(now) = ctx.input.loader_version.as_deref()
                && let Some((line, last)) = now.rsplit_once('.')
            {
                d = d
                    .param("actual", format!("Quilt {now}"))
                    .fix(FixAction::UpdateLoader {
                        at_least: format!("{line}.{}", last.parse::<u64>().map_or(1, |n| n + 1)),
                    });
            }
            out.push(d);
            return;
        }
        let mut d = Diagnosis::new(
            kind,
            Category::MissingDependency,
            Severity::Critical,
            ctx.conf(85, &["requires", "dependencies"]),
            "Wrong dependency version",
            match (platform, &first.required_by) {
                (true, Some(by)) => format!(
                    "The mod '{by}' is for another version of '{}'. Install the mod version that matches this instance or disable it.",
                    first.dependency
                ),
                _ => format!(
                    "The mod '{}' is not at the version other mods need. Update it or install the right version.",
                    first.dependency
                ),
            },
        )
        .param("dependency", &first.dependency);
        d = match (platform, &first.required_by) {
            (true, Some(by)) => {
                let d = d.culprit(requester.map_or(by.clone(), |m| m.file_name.clone()));
                match requester {
                    Some(m) => d.fix(FixAction::DisableMod {
                        file_name: m.file_name.clone(),
                    }),
                    None => d,
                }
            }
            _ => d
                .culprit(first.dependency.clone())
                .fix(FixAction::UpdateMod {
                    mod_id: first.dependency.clone(),
                    file_name: ctx
                        .files_of(&first.dependency)
                        .first()
                        .map(|m| m.file_name.clone()),
                }),
        };
        if let Some(by) = &first.required_by {
            d = d.param("required_by", by);
        }
        if let Some(e) = &first.expected {
            d = d.param("expected", e);
        }
        if let Some(a) = &first.actual {
            d = d.param("actual", a);
        }
        out.push(d);
    }
}

/// Forge and NeoForge: «Mod A is incompatible with B below 1.3.3 / Currently, B is 1.3.2». A
/// declares it. If it rejects the old versions of B, B is the one to update; if not, A.
fn forge_incompatible_mods(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let Some(c) = FORGE_INCOMPATIBLE.captures(&ctx.all) else {
        return;
    };
    let (declarer, other, range, actual) = (&c[1], &c[2], c[3].trim(), c[4].trim());
    let to_change = if range.starts_with("below") || range.contains("or below") {
        other
    } else {
        declarer
    };
    let file = |id: &str| ctx.files_of(id).first().map(|m| m.file_name.clone());
    let mut d = Diagnosis::new(
        "incompatible_mods",
        Category::ModConflict,
        Severity::Critical,
        ctx.conf(90, &["is incompatible with"]),
        "Mods incompatible with each other",
        format!(
            "'{declarer}' declares that it does not work with '{other}' {range} and {actual} is installed. Change the version of '{to_change}'."
        ),
    )
    .culprit(to_change)
    .param("other", other)
    .param("expected", range)
    .param("actual", actual)
    .fix(FixAction::UpdateMod {
        mod_id: to_change.to_owned(),
        file_name: file(to_change),
    });
    if let Some(f) = file(declarer) {
        d = d.param("mod_file", f);
    }
    if let Some(f) = file(other) {
        d = d.param("other_file", f);
    }
    out.push(d);
}

/// Fabric: «Mod A is incompatible with any version of mod B». No version helps, they do the same job:
/// one of the two has to go, and it is B because A may be inside another mod.
fn fabric_incompatible_mods(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let file_with = |id: &str| {
        let jars = ctx.input.jars.iter().flatten();
        let inside = jars
            .filter_map(|j| match j {
                JarMeta::Mods { mods, .. } => Some(mods),
                JarMeta::Corrupt { .. } => None,
            })
            .flatten()
            .find(|m| {
                m.enabled
                    && (m.id.eq_ignore_ascii_case(id)
                        || m.provides.iter().any(|(p, _)| p.eq_ignore_ascii_case(id)))
            });
        inside.map(|m| m.file.clone()).or_else(|| {
            let files = mods_for_id(ctx.mods(), id);
            let file = files.iter().find(|m| m.enabled)?;
            Some(file.file_name.clone())
        })
    };
    for line in BREAKS_LINE.find_iter(&ctx.all) {
        let line = line.as_str();
        let ids: Vec<&str> = PAREN_ID
            .captures_iter(line)
            .filter_map(|c| c.get(1))
            .map(|m| m.as_str())
            .collect();
        let ([declarer, .., other], true) = (ids.as_slice(), line.contains(ANY_VERSION)) else {
            continue;
        };
        let (file, other_file) = (file_with(declarer), file_with(other));
        // The log is of the last game: without one of them there is no clash any more.
        if !ctx.mods().is_empty() && (file.is_none() || other_file.is_none()) {
            ctx.settled.set(true);
            continue;
        }
        let actual = line
            .rsplit_once("present: ")
            .map_or("", |(_, v)| v.trim_end_matches('!'));
        let mut d = Diagnosis::new(
            "incompatible_mods",
            Category::ModConflict,
            Severity::Critical,
            ctx.conf(95, &["is incompatible with"]),
            "Mods incompatible with each other",
            format!("'{declarer}' does not work with '{other}' in any version. Keep only one of the two."),
        )
        .culprit(*declarer)
        .param("mod_file", file.as_deref().unwrap_or(declarer))
        .param("other", other)
        .param("other_file", other_file.as_deref().unwrap_or(other))
        .param("expected", "*")
        .param("actual", actual);
        if let Some(file_name) = other_file {
            d = d.fix(FixAction::DisableMod { file_name });
        }
        out.push(d);
        return;
    }
}

fn unique<'a>(items: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for i in items {
        if !v.iter().any(|x| x == i) {
            v.push(i.to_owned());
        }
    }
    v
}

re!(JAR_NAME, r"[^\s,\[\]()/\\'\x22]+\.jar");
re!(DUP_ID, r"mod ids?:? (?:\[|')?([a-z0-9_\-]+)");
// Forge up to 1.12, with the whole path of each file.
re!(
    OLD_DUPLICATE,
    r"(?i)found a duplicate mod ([^\s\[\]]+) at \[([^\n]+)\]"
);
re!(
    IN_MODS,
    r"(?i)[/\\]mods[/\\]([^/\\:]+(?:[/\\][^/\\:]+)?\.jar)$"
);

/// The first mod that old Forge found twice, where, and its files as they are seen from `mods/`.
fn old_duplicate(input: &DoctorInput) -> Option<(String, String, Vec<String>)> {
    let texts = [&input.crash_text, &input.log_tail].into_iter().flatten();
    let found = texts.filter_map(|t| OLD_DUPLICATE.captures(t)).next()?;
    let files = found[2].split(", ").map(|path| {
        let file = IN_MODS.captures(path)?;
        Some(file[1].replace('\\', "/"))
    });
    let files = files.collect::<Option<_>>().unwrap_or_default();
    Some((found[1].to_lowercase(), found[2].to_lowercase(), files))
}

/// To sort names by the numbers in them, not by their digits.
fn natural_order(name: &str) -> Vec<(u64, String)> {
    let lower = name.to_lowercase();
    let mut out = Vec::new();
    let mut rest = lower.as_str();
    while !rest.is_empty() {
        let text = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let digits = rest[text..]
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len() - text);
        out.push((0, rest[..text].to_owned()));
        out.push((
            rest[text..text + digits].parse().unwrap_or(0),
            String::new(),
        ));
        rest = &rest[text + digits..];
    }
    out
}

fn duplicate_mods(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = [
        "found a duplicate mod",
        "duplicate mod id",
        "duplicate mandatory mod ids",
        "duplicate mod",
    ];
    let Some(pos) = key.iter().find_map(|k| ctx.all.find(k)) else {
        return;
    };
    let w = window(&ctx.all, pos, 100, 1500);
    // Quilt goes on with its next error, which is about other mods.
    let w = match w.find("duplicate mandatory mod ids") {
        Some(at) => &w[..w[at..].find("\n-- ").map_or(w.len(), |end| at + end)],
        None => w,
    };
    let old = old_duplicate(ctx.input);
    let id = (old.as_ref().map(|(id, ..)| id.clone()))
        .or_else(|| DUP_ID.captures(w).map(|c| c[1].to_owned()));
    // Old Forge has a line for each mod, and the next ones are about others.
    let names: Vec<String> = match &old {
        Some((.., named)) if !named.is_empty() => named.iter().map(|f| f.to_lowercase()).collect(),
        _ => (JAR_NAME.find_iter(old.as_ref().map_or(w, |(_, paths, _)| paths)))
            .map(|j| j.as_str().to_owned())
            .collect(),
    };
    let mut files: Vec<&ModFile> = Vec::new();
    for name in &names {
        if let Some(m) = ctx
            .mods()
            .iter()
            .find(|m| m.enabled && m.file_name.to_lowercase() == *name)
            && !files.contains(&m)
        {
            files.push(m);
        }
    }
    if files.len() < 2
        && old.is_none()
        && let Some(id) = &id
    {
        files = ctx.files_of(id);
    }
    // The oldest first, which is the one to take out: 0.5.8 goes before 0.5.13.
    files.sort_by_cached_key(|m| natural_order(&m.file_name));
    let mut d = Diagnosis::new(
        "duplicate_mods",
        Category::ModConflict,
        Severity::Critical,
        ctx.conf(90, &key),
        "Duplicate mods",
        "There are two copies of the same mod in the mods folder. Keep only one (normally the newest).",
    );
    if let Some(id) = &id {
        d = d.culprit(id.clone()).param("mod_id", id);
    }
    if files.len() >= 2 {
        d = d
            .param(
                "files",
                files
                    .iter()
                    .map(|f| f.file_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
            .fix(FixAction::DisableMod {
                file_name: files[0].file_name.clone(),
            });
        d.explanation
            .push_str(&format!(" Disabling {} is proposed.", files[0].file_name));
    } else if let Some((.., named)) = old.filter(|(.., n)| n.len() >= 2) {
        // One is not in `mods/` itself: Forge takes it out of another jar, and would do it again.
        let named = named.join(", ");
        d.explanation.push_str(&format!(" They are {named}."));
        d = d.param("files", named);
    }
    out.push(d);
}

/// Generic mod-loading messages; only if there is no more specific cause.
pub(crate) fn fallback_mod_loading(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    use Category::{CorruptedFile, Java, Loader, MissingDependency, ModConflict, System};
    let of_the_mods = [
        CorruptedFile,
        Java,
        Loader,
        MissingDependency,
        ModConflict,
        System,
    ];
    let explained =
        (out.iter()).any(|d| d.severity == Severity::Critical && of_the_mods.contains(&d.category));
    if explained || ctx.settled.get() {
        return;
    }
    if ctx.has_any(&["incompatible mod set", "incompatible mods found"]) {
        out.push(Diagnosis::new(
            "incompatible_mod_set_fabric",
            Category::ModConflict,
            Severity::Critical,
            ctx.conf(55, &["incompatible mod set", "incompatible mods found"]),
            "Incompatible set of mods",
            "Fabric did not accept these mods together. The log says which one is missing or in the way.",
        ));
    } else if ctx.has_any(&[
        "rejected by forge's mod resolution",
        "mod loading has failed",
        "modloadingexception",
    ]) {
        out.push(Diagnosis::new(
            "forge_mod_resolution_failed",
            Category::ModConflict,
            Severity::Critical,
            ctx.conf(55, &["mod loading", "modloadingexception"]),
            "Forge rejected some mods",
            "Forge did not accept these mods together. The log says which ones.",
        ));
    }
}

// --- archivos corruptos ---------------------------------------------------------------

re!(
    ZIP_PATH,
    r"error in opening zip file[ \t]+([^\n]+)|error analyzing \[(.+?)\]: "
);

re!(
    EMPTY_MOD,
    r"error analyzing \[[^\n]+\.jar\]: [^\n]*zip file is empty"
);

fn corrupted_archive(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = [
        "zip end header not found",
        "invalid cen header",
        "zip file is corrupt",
        "error in opening zip file",
        "not a valid zip file",
        "zip file closed",
    ];
    // The game goes on without an empty resource pack; not without an empty mod.
    let empty = || EMPTY_MOD.find(&ctx.all).map(|m| m.start());
    let Some(pos) = (key.iter().filter_map(|k| ctx.all.find(k)).min()).or_else(empty) else {
        return;
    };
    let w = window(&ctx.all, pos, 400, 400);
    let path = ZIP_PATH
        .captures(&ctx.all)
        .and_then(|c| c.get(1).or(c.get(2)))
        .map(|p| {
            p.as_str()
                .trim()
                .trim_matches(['"', '\''])
                .replace('\\', "/")
        });
    let (folder, named) = match path
        .as_deref()
        .map(|p| p.rsplit_once('/').unwrap_or(("", p)))
    {
        Some((folder, name)) => (folder, Some(name.to_owned())),
        None => ("", None),
    };
    let active = || ctx.mods().iter().filter(|m| m.enabled);
    let is_named = |m: &&ModFile| named.as_deref() == Some(m.file_name.to_lowercase().as_str());
    let damaged = |m: &&ModFile| {
        (ctx.input.jars.iter().flatten())
            .any(|j| matches!(j, JarMeta::Corrupt { file, .. } if *file == m.file_name))
    };
    // The one that cannot be opened now counts more than a name near the error.
    let in_list = active()
        .filter(damaged)
        .find(is_named)
        .or_else(|| active().find(damaged));
    // The log is of the last game. It was solved after it if that file is no longer there or the
    // doctor took it out or replaced it. That all of them open now is not enough: Java rejects
    // some that open here, and the damaged one can be out of mods/.
    let is = |file: &str| named.as_deref() == Some(file.to_lowercase().as_str());
    let jars = || ctx.input.jars.iter().flatten();
    let taken_out = |file: &str| {
        is(file)
            || jars().any(|j| {
                matches!(j, JarMeta::Corrupt { file: f, .. } if f.trim_end_matches(".disabled") == file)
            })
    };
    let replaced = |id: &str| {
        jars().any(|j| {
            matches!(j, JarMeta::Mods { mods, .. } if mods.iter().any(|m| is(&m.file))
                && mods.iter().any(|m| m.id == id || m.provides.iter().any(|(p, _)| p == id)))
        })
    };
    let gone =
        ctx.input.mods_changed && folder.ends_with("/mods") && !active().any(|m| is_named(&m));
    let fixed = |done: &FixAction| match done {
        FixAction::DisableMod { file_name } => taken_out(file_name),
        FixAction::InstallDependency { mod_id } | FixAction::UpdateMod { mod_id, .. } => {
            replaced(mod_id)
        }
        _ => false,
    };
    if in_list.is_none()
        && ctx.input.jars.is_some()
        && (gone || ctx.input.applied.iter().any(fixed))
    {
        ctx.settled.set(true);
        return;
    }
    // The game goes on without a file that it cannot open: if the report is about something else,
    // that is what closed it.
    let in_report = || {
        let mut words = key.iter().chain(&["zipexception", "zip file is empty"]);
        words.any(|k| ctx.primary.contains(k))
    };
    // Unless what the report misses is a class that nobody has: that file could be the one with it.
    if let Some(report) = &ctx.input.crash_text
        && in_list.is_none()
        && !in_report()
        && !rules::lacks_a_class_of_nobody(ctx.input, report)
    {
        return;
    }
    // A name near the error says nothing of a file that is known to open.
    let in_list = in_list.or_else(|| active().find(is_named)).or_else(|| {
        (ctx.input.jars.is_none())
            .then(|| find_mod_in(ctx.mods(), w))
            .flatten()
    });
    let mut d = Diagnosis::new(
        "corrupted_archive",
        Category::CorruptedFile,
        Severity::Critical,
        ctx.conf(85, &key),
        "Damaged archive",
        "A .jar or .zip file is corrupt (incomplete download). Download it again.",
    );
    if let Some(m) = in_list {
        d = d.culprit(m.file_name.clone()).fix(FixAction::DisableMod {
            file_name: m.file_name.clone(),
        });
        d.explanation = format!(
            "The file {} is corrupt (incomplete download). Disabling it is proposed; then download it again.",
            m.file_name
        );
    } else if let Some(n) = named {
        d = d.culprit(n);
    }
    out.push(d);
}

fn corrupted_options(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let markers = [
        "failed to load",
        "failed to parse",
        "could not parse",
        "couldn't parse",
        "unable to parse",
        "could not load",
        "couldn't load",
    ];
    if near(&ctx.all, "options.txt", &markers, 300) && !ctx.has("skipping bad option") {
        out.push(
            Diagnosis::new(
                "corrupted_options",
                Category::CorruptedFile,
                Severity::Warning,
                ctx.conf(75, &["options.txt"]),
                "Damaged options file",
                "options.txt cannot be read. It can be deleted: the game regenerates it with the defaults (you lose your controls and video settings).",
            )
            .culprit("options.txt")
            .fix(FixAction::DeleteInstanceFile { relative_path: "options.txt".into() }),
        );
    }
}

fn corrupted_servers_dat(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let markers = [
        "couldn't load",
        "could not load",
        "failed to load",
        "failed to read",
        "could not read",
        "eofexception",
        "not in gzip format",
    ];
    if near(&ctx.all, "servers.dat", &markers, 300) {
        out.push(
            Diagnosis::new(
                "corrupted_servers_dat",
                Category::CorruptedFile,
                Severity::Warning,
                ctx.conf(75, &["servers.dat"]),
                "Damaged server list",
                "servers.dat cannot be read. It can be deleted: the game creates an empty list (you lose the saved servers).",
            )
            .culprit("servers.dat")
            .fix(FixAction::DeleteInstanceFile { relative_path: "servers.dat".into() }),
        );
    }
}

fn session_lock(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = ["failed to check session lock"];
    if ctx.has_any(&key) {
        out.push(
            Diagnosis::new(
                "session_lock_corrupted",
                Category::WorldCorruption,
                Severity::Warning,
                ctx.conf(85, &key),
                "Stale world lock",
                "A world was left locked by a previous shutdown or by another copy of the game. With the game closed, the session.lock files can be deleted.",
            )
            .fix(FixAction::ClearWorldLocks),
        );
    }
}

re!(ENTITY_TYPE, r"(?m)^\s*(?:block )?entity type:\s*([^\n(]+)");

fn world_tick_crash(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = [
        "description: ticking entity",
        "description: ticking block entity",
        "description: exception ticking world",
        "description: exception ticking level",
        "description: exception generating new chunk",
    ];
    if !ctx.has_any(&key) {
        return;
    }
    let entity = ENTITY_TYPE
        .captures(&ctx.all)
        .map(|c| c[1].trim().to_owned());
    let d = match &entity {
        Some(e) => {
            let ns = e
                .split(':')
                .next()
                .filter(|_| e.contains(':'))
                .unwrap_or("minecraft");
            let mut d = Diagnosis::new(
                "world_tick_crash_known",
                Category::WorldCorruption,
                Severity::Critical,
                ctx.conf(80, &key),
                "An entity froze the game",
                format!("'{e}' caused the error while updating. It may be a bug in the mod that adds it or damaged world data; restore a backup if it persists."),
            )
            .culprit(e.clone())
            .param("namespace", ns);
            if ns != "minecraft"
                && let Some(m) = ctx.files_of(ns).first()
            {
                d = d.param("mod_file", m.file_name.clone());
            }
            d
        }
        None => Diagnosis::new(
            "world_tick_crash_unknown",
            Category::WorldCorruption,
            Severity::Critical,
            ctx.conf(60, &key),
            "Error while ticking the world",
            "The game failed while the world was running. It can be a mod or a damaged part of the world. Make a copy of the world before trying anything.",
        ),
    };
    out.push(d);
}

// `… in class a.b.C`, `class a.b.C overrides final method…`, `Location:\n    a/b/C.method()V`.
re!(
    REJECTED,
    r"(?:\bclass |location:\s+)([\w$]+(?:[./][\w$]+){2,})"
);

re!(INJECTED_THERE, r"\.\w+\$[a-z]{3}[0-9a-f]{3}\$([\w\-]+)\$");

fn verify_error(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = ["java.lang.verifyerror"];
    let Some(pos) = ctx.all.find(key[0]) else {
        return;
    };
    let mut d = Diagnosis::new(
        "verify_error",
        Category::ModConflict,
        Severity::Critical,
        ctx.conf(80, &key),
        "Invalid mod code",
        "Java rejected the code of a mod. It is usually a version that does not go with this game or with another mod.",
    );
    let rejected = REJECTED.captures(window(&ctx.all, pos, 0, 600));
    // A method that Mixin put there is of the mod that its name says.
    let owner = rejected.and_then(|c| match INJECTED_THERE.captures(&c[1]) {
        Some(by) => rules::suspected_file(ctx.input, &by[1]),
        None => rules::class_owner(ctx.input, &c[1]),
    });
    if let Some(m) = owner.or_else(|| find_mod_in(ctx.mods(), window(&ctx.all, pos, 600, 1200))) {
        d = d.culprit(m.file_name.clone());
    }
    out.push(d);
}

// --- system and graphics --------------------------------------------------------------------

re!(
    PROBLEMATIC_FRAME,
    r"problematic frame:\s*#\s*([a-z])\s+\[([^\]\n]*)\]"
);

fn gpu_vendor(lib: &str) -> Option<&'static str> {
    const NVIDIA: [&str; 5] = ["nvoglv", "nvidia", "nvwgf", "nvd3d", "nvcuda"];
    const AMD: [&str; 7] = ["amd", "radeon", "atio", "atig", "atifx", "vlk", "r600"];
    const INTEL: [&str; 6] = ["intel", "iris_dri", "i965", "igd", "igxel", "anv_"];
    let intel_ig = lib.starts_with("ig") && lib.chars().nth(2).is_some_and(|c| c.is_ascii_digit());
    if NVIDIA.iter().any(|n| lib.contains(n)) {
        Some("NVIDIA")
    } else if AMD.iter().any(|n| lib.contains(n)) {
        Some("AMD")
    } else if intel_ig || INTEL.iter().any(|n| lib.contains(n)) {
        Some("Intel")
    } else {
        None
    }
}

re!(
    SHADER_VERSION,
    r"shader compilation log for ([a-z0-9_\-]+):[^\n]*glsl ([\d.]+) is not supported"
);

/// The shaders of a mod ask for a newer OpenGL than the driver has: without that mod the game
/// still works.
fn mod_needs_newer_opengl(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let Some(c) = SHADER_VERSION.captures(&ctx.all).filter(|_| ctx.crashed) else {
        return;
    };
    let files = ctx.files_of(&c[1]);
    let Some(m) = files.first() else { return };
    out.push(
        Diagnosis::new(
            "mod_needs_newer_opengl",
            Category::GraphicsDriver,
            Severity::Critical,
            85,
            "The graphics card is too old for a mod",
            format!(
                "{} draws with GLSL {}, which this graphics card or its driver does not have. Update the driver. If the card is old, play without this mod.",
                m.file_name, &c[2]
            ),
        )
        .param("mod_file", &m.file_name)
        .param("needs", &c[2])
        .fix(FixAction::DisableMod { file_name: m.file_name.clone() }),
    );
}

fn native_driver_crash(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    if !ctx
        .primary
        .contains("a fatal error has been detected by the java runtime environment")
    {
        return;
    }
    let Some(c) = PROBLEMATIC_FRAME.captures(&ctx.primary) else {
        return;
    };
    if &c[1] != "c" && &c[1] != "v" {
        return;
    }
    let lib = c[2].split('+').next().unwrap_or("").trim().to_owned();
    let vendor = gpu_vendor(&lib);
    let graphics = [
        "lwjgl", "opengl", "glfw", "libgl", "mesa", "vulkan", "d3d", "dri",
    ]
    .iter()
    .any(|g| lib.contains(g));
    if vendor.is_none() && !graphics {
        return;
    }
    let mut d = Diagnosis::new(
        "native_driver_crash",
        Category::GraphicsDriver,
        Severity::Critical,
        if vendor.is_some() { 85 } else { 65 },
        "Graphics driver failure",
        format!(
            "The game closed because of an error in the native library {lib}. Update the graphics card driver{}.",
            if vendor.is_some() { "" } else { " or try without performance mods and shaders" }
        ),
    )
    .culprit(lib.clone())
    .param("library", lib);
    if let Some(v) = vendor {
        d = d.param("gpu", v);
    }
    out.push(d);
}

/// Single-string signatures with no automatic fix.
fn simple_signatures(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let mut add = |kind: &str, cat, sev, conf, title: &str, expl: &str, keys: &[&str]| {
        if ctx.has_any(keys) {
            out.push(Diagnosis::new(
                kind,
                cat,
                sev,
                ctx.conf(conf, keys),
                title,
                expl,
            ));
        }
    };
    add(
        "vanilla_opengl_not_supported",
        Category::GraphicsDriver,
        Severity::Critical,
        85,
        "Unsupported OpenGL",
        "The graphics card or its driver does not meet the minimum OpenGL version. Update the driver or use the dedicated GPU.",
        &[
            "not compatible with minimum opengl version",
            "the driver does not appear to support opengl",
            "glx: failed to find a suitable glxfbconfig",
            "glfw error 65543",
            "opengl is not supported",
        ],
    );
    add(
        "pixel_format_not_accelerated",
        Category::GraphicsDriver,
        Severity::Critical,
        85,
        "Unaccelerated pixel format",
        "The software renderer is in use. Install or update the graphics driver and pick the right GPU.",
        &["pixel format not accelerated"],
    );
    add(
        "address_already_in_use",
        Category::Network,
        Severity::Warning,
        80,
        "Port in use",
        "Another program (or another copy of the game) is using the port the game wants to open.",
        &["address already in use"],
    );
    add(
        "too_many_open_files",
        Category::System,
        Severity::Warning,
        85,
        "Too many open files",
        "The system reached the open files limit. Raise the limit (ulimit -n) or restart the session.",
        &["too many open files"],
    );
    add(
        "disk_full",
        Category::System,
        Severity::Critical,
        90,
        "Disk full",
        "No space left on the disk. Free some space and try again.",
        &["no space left on device", "not enough space on the disk"],
    );
    let denied = ctx.has("java.nio.file.accessdeniedexception")
        || (ctx.has("java.io.ioexception")
            && ctx.has_any(&["access is denied", "permission denied", "access denied"]));
    if denied {
        out.push(Diagnosis::new(
            "access_denied_writing",
            Category::System,
            Severity::Warning,
            ctx.conf(75, &["accessdeniedexception", "permission denied", "access is denied", "access denied"]),
            "Access denied when writing",
            "The game has no permission to write to a file or folder. Check the permissions of the instance folder.",
        ));
    }
}

// --- loader y optifine ----------------------------------------------------------------------

re!(
    GAME_CHANGED,
    r"nosuchmethoderror: '?(?:[\w$<>\[\].]+ )?(?:net[./]minecraft[./]|com[./]mojang[./]|net[./]optifine|optifine)|nosuch(?:method|field)error: [^\n]*net[./]minecraftforge[^\n]*\n\s*at (?:[^\s(]*/)?net\.(?:minecraft|optifine)\.|classcastexception: (?:class )?(?:net\.minecraft\.|com\.mojang\.|net\.optifine|optifine)"
);

fn optifine_incompatibility(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let key = ["nosuchmethoderror", "classcastexception"];
    // What is missing has to be of the game, or the game itself has to miss it: OptiFine changes
    // its classes, not those of the mods.
    let of_the_game = ctx.has("optifine") && GAME_CHANGED.is_match(&ctx.all);
    // An OptiFine frame in the error trace also points to it, except its `Reflector`: with
    // OptiFine the game calls Forge through it and it is in the trace of others' errors.
    let in_trace = ctx.crashed
        && ctx
            .all
            .match_indices("at net.optifine.")
            .any(|(i, m)| !ctx.all[i + m.len()..].starts_with("reflect."));
    if !(of_the_game || in_trace) {
        return;
    }
    let file = ctx.mods().iter().find(|m| {
        m.enabled
            && stem(&m.file_name).contains("optifine")
            && !stem(&m.file_name).contains("optifabric")
    });
    let mut d = Diagnosis::new(
        "optifine_incompatibility",
        Category::ModConflict,
        Severity::Critical,
        ctx.conf(if file.is_some() { 75 } else { 55 }, &key),
        "OptiFine is incompatible with something in the game",
        "OptiFine changes rendering and breaks other mods or versions. Disable it, or use Sodium and Iris as an alternative on Fabric.",
    );
    if let Some(f) = file {
        d = d.culprit(f.file_name.clone()).fix(FixAction::DisableMod {
            file_name: f.file_name.clone(),
        });
    }
    out.push(d);
}

const LOADER_EVIDENCE: [&str; 10] = [
    "net/minecraftforge",
    "net.minecraftforge",
    "net/neoforged",
    "net.neoforged",
    "net/fabricmc",
    "net.fabricmc",
    "fabric.mod.json",
    "mods.toml",
    "quilt.mod.json",
    "modloadingexception",
];

re!(
    SKIPPED_JAR,
    r"skipping jar\. file (?:mods/)?([^\s]+\.jar) is (?:(a fabric mod)|for minecraft forge or an older version of neoforge|not a valid mod file)"
);
re!(
    NON_FABRIC_LIST,
    r"found \d+ non-fabric mods?:\n((?:\s*- [^\n]+\.jar\n?)+)"
);

fn has_connector(ctx: &Ctx) -> bool {
    ctx.mods()
        .iter()
        .any(|m| m.enabled && tokens(&stem(&m.file_name)).contains(&"connector"))
}

/// The loader warns in the log that it is skipping a jar from another loader (the game
/// starts without that mod). Connector loads later the ones of Fabric.
fn skipped_jars<'a>(ctx: &Ctx<'a>) -> Vec<&'a ModFile> {
    let connector = has_connector(ctx);
    let mut names: Vec<String> = SKIPPED_JAR
        .captures_iter(&ctx.all)
        .filter(|c| !(connector && c.get(2).is_some()))
        .map(|c| c[1].to_owned())
        .collect();
    for c in NON_FABRIC_LIST.captures_iter(&ctx.all) {
        names.extend(
            c[1].lines()
                .filter_map(|l| l.trim().strip_prefix("- "))
                .map(str::to_owned),
        );
    }
    let mut files: Vec<&ModFile> = Vec::new();
    for n in names {
        if let Some(m) = ctx
            .input
            .mods
            .iter()
            .find(|m| m.enabled && m.file_name.to_lowercase() == n)
            && !files.contains(&m)
        {
            files.push(m);
        }
    }
    files
}

// The errors of a report and what it says that the game was doing.
re!(
    REPORTED_ERROR,
    r"(?m)^(?:description:|(?:caused by: )?[\w.$]+(?:exception|error)\b)[^\n]*"
);

/// Did the game fail at something else than loading its mods? Fabric, Quilt, NeoForge and Forge
/// from 1.16 on leave out the jars of other loaders and start.
fn failed_after_loading(ctx: &Ctx) -> bool {
    let of_the_loader = |error: &str| {
        error.contains("mod loading") || LOADER_EVIDENCE.iter().any(|k| error.contains(k))
    };
    ctx.has_any(&["joined the game", "logged in with entity id"])
        || ctx.input.crash_text.is_some()
            && !(REPORTED_ERROR.find_iter(&ctx.primary)).any(|m| of_the_loader(m.as_str()))
}

fn wrong_loader_mod(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let loader = ctx.input.loader;
    let skipped = skipped_jars(ctx);
    if !skipped.is_empty() {
        for m in skipped.into_iter().take(5) {
            out.push(
                Diagnosis::new(
                    "wrong_loader_mod",
                    Category::Loader,
                    Severity::Warning,
                    80,
                    "Mod for another loader",
                    format!(
                        "The loader did not load {}: it is for another loader or another version. Download the version for {} or disable it.",
                        m.file_name,
                        loader.as_str()
                    ),
                )
                .culprit(m.file_name.clone())
                .param("instance_loader", loader.as_str())
                .param("mod_file", &m.file_name)
                .fix(FixAction::DisableMod { file_name: m.file_name.clone() }),
            );
        }
        return;
    }
    // Conservative: only with an abnormal exit and traces of the loader in the text.
    if !ctx.crashed || !ctx.has_any(&LOADER_EVIDENCE) {
        return;
    }
    let severity = if failed_after_loading(ctx) {
        Severity::Warning
    } else {
        Severity::Critical
    };
    let has_connector = has_connector(ctx);
    // The table of loaded mods in Forge's crash report: the loader did accept these.
    let loaded: Vec<&str> = ctx
        .primary
        .lines()
        .filter(|l| l.contains('|'))
        .filter_map(|l| l.split('|').next())
        .map(str::trim)
        .filter(|l| l.len() >= 8)
        .collect();
    let mut count = 0;
    for m in ctx.mods().iter().filter(|m| m.enabled) {
        // Forge cuts long names in that table.
        let file = m.file_name.to_lowercase();
        if loaded.iter().any(|l| file.starts_with(l)) {
            continue;
        }
        let stem = stem(&m.file_name);
        let t = tokens(&stem);
        let forge = t.iter().any(|x| *x == "forge" || *x == "neoforge");
        let fabric = t.contains(&"fabric");
        let quilt = t.contains(&"quilt");
        let (wrong, expected) = match loader {
            LoaderKind::Fabric => ((forge || quilt) && !fabric, "Fabric"),
            LoaderKind::Quilt => (forge && !fabric && !quilt, "Quilt"),
            LoaderKind::Forge | LoaderKind::NeoForge => (
                (fabric || quilt) && !forge && !has_connector,
                loader.as_str(),
            ),
            _ => (false, ""),
        };
        if !wrong {
            continue;
        }
        count += 1;
        if count > 5 {
            break;
        }
        out.push(
            Diagnosis::new(
                "wrong_loader_mod",
                Category::Loader,
                severity,
                ctx.conf(70, &LOADER_EVIDENCE),
                "Mod for another loader",
                format!(
                    "The file {} looks made for another loader and this instance uses {expected}. Download the right version or disable it.",
                    m.file_name
                ),
            )
            .culprit(m.file_name.clone())
            .param("instance_loader", loader.as_str())
            .param("mod_file", &m.file_name)
            .fix(FixAction::DisableMod { file_name: m.file_name.clone() }),
        );
    }
}

re!(
    LOADER_CLASS_MISSING,
    r"(?i)noclassdeffounderror:?\s*net/(?:minecraftforge|neoforged|fabricmc/(?:loader|api))/\S*"
);
// The Forge of old versions brings Scala and its companion libraries.
re!(
    FORGE_LIBRARY_MISSING,
    r"(?i)noclassdeffounderror:?\s*(?:com/typesafe/config/|scala/(?:(?:collection|concurrent|math|reflect|runtime|sys|util)/|[\w$]+(?:[^\w$/]|$)))"
);
// Forge starts without the jar of the game that its installer prepared.
re!(
    GAME_CLASS_MISSING,
    r#"exception in thread "main"[^\n]*noclassdeffounderror: net/minecraft/client/"#
);

fn loader_install_broken(ctx: &Ctx, out: &mut Vec<Diagnosis>) {
    let game_missing = GAME_CLASS_MISSING.is_match(&ctx.all);
    let old_forge = ctx.input.loader == LoaderKind::Forge
        && (ctx.input.mc.as_deref().and_then(|v| v.split('.').nth(1)))
            .and_then(|minor| minor.parse::<u32>().ok())
            .is_some_and(|minor| minor < 13);
    let closing = closing::closing_error(ctx.input);
    let class_missing = game_missing
        || old_forge && closing.is_some_and(|t| FORGE_LIBRARY_MISSING.is_match(t))
        || !has_kind(out, &["wrong_loader_mod", "missing_dependency"])
            // If a mod asks for it, it is of another version of the loader and this one is whole.
            && closing.is_some_and(|t| {
                (LOADER_CLASS_MISSING.find(t))
                    .is_some_and(|m| !rules::asked_by_a_mod(ctx.input, t, m.end()))
            });
    let jni = ctx.has("a jni error has occurred") && !has_kind(out, &["java_version_mismatch"]);
    let other = ctx.has_any(&[
        "could not find or load main class",
        "missing or corrupt launcher profile",
    ]);
    if !(class_missing || jni || other) {
        return;
    }
    let loader = ctx.input.loader;
    let mut d = Diagnosis::new(
        "loader_install_broken",
        Category::Loader,
        Severity::Critical,
        ctx.conf(if class_missing { 75 } else { 65 }, &["noclassdeffounderror", "main class", "jni error", "launcher profile"]),
        "Damaged loader installation",
        "Files of the loader or of the game version are missing. Reinstalling the loader does not touch your mods, worlds or settings.",
    )
    .param("loader", loader.as_str());
    if loader != LoaderKind::Vanilla {
        d = d.fix(FixAction::ReinstallLoader);
    }
    out.push(d);
}

// --- pares incompatibles y memoria ------------------------------------------------------------

type Pred = fn(&str) -> bool;

fn first_token_is(stem: &str, name: &str) -> bool {
    tokens(stem).first() == Some(&name)
}

fn is_optifine(s: &str) -> bool {
    s.contains("optifine") && !s.contains("optifabric")
}
fn is_sodium(s: &str) -> bool {
    first_token_is(s, "sodium")
}
fn is_iris(s: &str) -> bool {
    first_token_is(s, "iris") && !s.contains("flywheel")
}
fn is_phosphor(s: &str) -> bool {
    first_token_is(s, "phosphor")
}
fn is_starlight(s: &str) -> bool {
    first_token_is(s, "starlight")
}
fn is_fabricproxy_lite(s: &str) -> bool {
    s.starts_with("fabricproxy-lite") || s.starts_with("fabricproxylite")
}
fn is_fabricproxy(s: &str) -> bool {
    s.starts_with("fabricproxy") && !is_fabricproxy_lite(s)
}

fn incompatible_pairs(input: &DoctorInput, out: &mut Vec<Diagnosis>) {
    // (kind, a, b, names, which one is proposed to disable: 0 = a, 1 = b)
    let pairs: [(&str, Pred, Pred, &str, &str, usize); 4] = [
        (
            "incompatible_pair_optifine_sodium",
            is_optifine,
            is_sodium,
            "OptiFine",
            "Sodium",
            0,
        ),
        (
            "incompatible_pair_optifine_iris",
            is_optifine,
            is_iris,
            "OptiFine",
            "Iris",
            0,
        ),
        (
            "incompatible_pair_phosphor_starlight",
            is_phosphor,
            is_starlight,
            "Phosphor",
            "Starlight",
            0,
        ),
        (
            "incompatible_pair_fabricproxy_fabricproxy-lite",
            is_fabricproxy,
            is_fabricproxy_lite,
            "FabricProxy",
            "FabricProxy-Lite",
            0,
        ),
    ];
    let enabled: Vec<(&ModFile, String)> = input
        .mods
        .iter()
        .filter(|m| m.enabled)
        .map(|m| (m, stem(&m.file_name)))
        .collect();
    for (kind, fa, fb, na, nb, disable) in pairs {
        let a = enabled.iter().find(|(_, s)| fa(s));
        let b = enabled.iter().find(|(_, s)| fb(s));
        let (Some((ma, _)), Some((mb, _))) = (a, b) else {
            continue;
        };
        let target = if disable == 0 { ma } else { mb };
        out.push(
            Diagnosis::new(
                kind,
                Category::ModConflict,
                Severity::Warning,
                85,
                format!("{na} and {nb} are not compatible"),
                format!(
                    "{} and {} cannot be used together. Disabling {} is proposed.",
                    ma.file_name, mb.file_name, target.file_name
                ),
            )
            .culprit(target.file_name.clone())
            .param("mods", format!("{}, {}", ma.file_name, mb.file_name))
            .fix(FixAction::DisableMod {
                file_name: target.file_name.clone(),
            }),
        );
    }
}

fn memory_checks(input: &DoctorInput, out: &mut Vec<Diagnosis>) {
    let current = input.memory_mb;
    if let Some(total) = input.total_memory_mb
        && u64::from(current) * 10 > total * 9
    {
        let sane = sane_memory_mb(Some(total));
        let mut d = Diagnosis::new(
            "memory_exceeds_ram",
            Category::Memory,
            Severity::Warning,
            85,
            "Allocated memory almost equal to RAM",
            format!("{current} MB are allocated out of {total} MB. The system runs out of memory and may close or slow down the game."),
        )
        .param("current", current)
        .param("total", total);
        if sane < current {
            d = d
                .param("suggested", sane)
                .fix(FixAction::SetMemory { mb: sane });
        }
        out.push(d);
    }
    let enabled_mods = input.mods.iter().filter(|m| m.enabled).count();
    if current < 2048 && enabled_mods > 40 {
        let suggested = 4096.min(sane_memory_mb(input.total_memory_mb)).max(2048);
        let mut d = Diagnosis::new(
            "low_memory_for_mods",
            Category::Memory,
            Severity::Info,
            70,
            "Little memory for so many mods",
            format!("With {enabled_mods} mods and {current} MB it is easy to run out of memory. At least 4096 MB is recommended."),
        )
        .param("current", current)
        .param("mods", enabled_mods);
        if suggested > current {
            d = d
                .param("suggested", suggested)
                .fix(FixAction::SetMemory { mb: suggested });
        }
        out.push(d);
    }
}

#[cfg(test)]
mod props;
