//! Reglas de 5b-3: la línea del log que prueba cada diagnóstico, el mod dueño
//! de una clase que aparece en el error (mod compilado para otra Java, clase
//! que falta, código de un mod en la traza) y los casos reales de packs y
//! shaders (resource packs que desaparecen, shader más nuevo que el juego).

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{Category, Diagnosis, DoctorInput, FixAction, JarMeta, ModFile, Severity};

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pat).expect("expresión regular válida"));
    };
}

/// La línea que respalda un diagnóstico.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// `crash_report`, `hs_err` o `latest.log`.
    pub source: String,
    /// Número de línea (desde 1) dentro de lo leído; en `latest.log` es la cola.
    pub line: usize,
    pub text: String,
}

/// Palabras que delatan cada tipo de diagnóstico en el texto (en minúsculas).
fn needles(kind: &str) -> &'static [&'static str] {
    match kind {
        "java_version_mismatch" => &[
            "unsupportedclassversionerror",
            "compiled by a more recent version",
            "class file major version",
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
        "session_lock_corrupted" => &["session.lock"],
        _ => &[],
    }
}

/// Busca en el crash report, el `hs_err` y el log la primera línea con alguna
/// de las palabras del tipo (y, si se puede, con el culpable).
pub(crate) fn attach_evidence(d: &mut Diagnosis, input: &DoctorInput) {
    if d.evidence.is_some() {
        return;
    }
    let keys = needles(&d.kind);
    if keys.is_empty() {
        return;
    }
    let culprit = d.culprit.as_deref().map(str::to_lowercase);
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
                if !keys.iter().any(|k| l.contains(k)) {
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

// --- el mod dueño de una clase ----------------------------------------------------------

/// Segmentos de paquete que no dicen nada del mod.
const GENERIC_SEGMENTS: [&str; 24] = [
    "com", "net", "org", "me", "io", "dev", "de", "fr", "uk", "mods", "mod", "client", "common",
    "api", "impl", "mixin", "mixins", "core", "main", "util", "utils", "github", "server", "lib",
];

/// Paquetes de la plataforma y de las bibliotecas que trae (Kotlin, ASM,
/// MixinExtras, SLF4J, JOML): un marco de estos no es de un mod.
const PLATFORM_PREFIXES: [&str; 23] = [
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
];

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

/// El mod activo dueño de la clase (`a/b/C` o `a.b.C`), si solo hay uno.
pub(crate) fn class_owner<'m>(input: &'m DoctorInput, class: &str) -> Option<&'m ModFile> {
    let class = class.replace('/', ".").to_lowercase();
    if PLATFORM_PREFIXES.iter().any(|p| class.starts_with(p)) {
        return None;
    }
    let enabled = || input.mods.iter().filter(|m| m.enabled);
    // Con los jars leídos: el jar que trae ese paquete.
    if let Some(jars) = &input.jars {
        let owners: Vec<&str> = jars
            .iter()
            .filter_map(|j| match j {
                JarMeta::Mods { mods, packages } => {
                    let file = mods.first().map(|m| m.file.as_str())?;
                    packages
                        .iter()
                        .any(|p| class.starts_with(&format!("{}.", p.to_lowercase())))
                        .then_some(file)
                }
                JarMeta::Corrupt { .. } => None,
            })
            .collect();
        if let [one] = owners.as_slice() {
            return enabled().find(|m| m.file_name == *one);
        }
    }
    // Sin el último segmento (la clase).
    let parts: Vec<&str> = class.split('.').collect();
    let segments: Vec<&str> = parts[..parts.len().saturating_sub(1)]
        .iter()
        .copied()
        .filter(|s| s.len() >= 4 && !GENERIC_SEGMENTS.contains(s))
        .collect();
    // `toil_and_trouble` → `toilandtrouble` (con las palabras cortas).
    let joined = |m: &ModFile| -> String {
        m.file_name
            .to_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .take_while(|t| !t.chars().any(|c| c.is_ascii_digit()))
            .collect()
    };
    // Primero el nombre entero (`sodium` antes que `sodium-extra`), después una palabra.
    let exact: Vec<&ModFile> = enabled()
        .filter(|m| {
            let j = joined(m);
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
    r"(?i)([\w/.$]+) has been compiled by a more recent version of the java runtime \(class file version (\d+)\.\d+\)"
);

/// Un mod compilado para una Java más nueva que la que pide Minecraft: hay que
/// cambiar el mod, no la Java.
pub(crate) fn mod_compiled_for_newer_java(input: &DoctorInput, found: &mut [Diagnosis]) {
    let Some(d) = found.iter_mut().find(|d| d.kind == "java_version_mismatch") else {
        return;
    };
    let text = format!(
        "{}\n{}",
        input.crash_text.as_deref().unwrap_or(""),
        input.log_tail.as_deref().unwrap_or("")
    );
    let Some(c) = COMPILED_NEWER.captures(&text) else {
        return;
    };
    let Some(needed) = c[2]
        .parse::<u32>()
        .ok()
        .filter(|v| *v >= 49)
        .map(|v| v - 44)
    else {
        return;
    };
    let Some(owner) = class_owner(input, &c[1]) else {
        return;
    };
    // Si Minecraft ya pide esa Java, lo que falta es la Java.
    if input.required_java.is_some_and(|mc| mc >= needed) {
        return;
    }
    d.culprit = Some(owner.file_name.clone());
    d.explanation = format!(
        "El mod {} está compilado para Java {needed}, más nueva que la que usa esta versión de Minecraft. Cambia el mod por una versión compatible.",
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
    MISSING_CLASS,
    r"(?i)(?:noclassdeffounderror|classnotfoundexception|nosuchmethoderror|nosuchfielderror):\s*'?(?:[\w$<>\[\]]+\s+)?([a-z][\w$]*(?:[./][\w$]+){2,})"
);

/// Falta una clase (o un método) de un mod instalado: ese mod está en una
/// versión distinta de la que esperan los demás.
pub(crate) fn missing_class_of_installed_mod(input: &DoctorInput) -> Option<Diagnosis> {
    let text = format!(
        "{}\n{}",
        input.crash_text.as_deref().unwrap_or(""),
        input.log_tail.as_deref().unwrap_or("")
    );
    for c in MISSING_CLASS.captures_iter(&text) {
        let class = &c[1];
        let Some(owner) = class_owner(input, class) else {
            continue;
        };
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
                "Versión incorrecta de una dependencia",
                format!(
                    "Otro mod busca {class} en {} y no está: ese mod está en una versión distinta de la que esperan. Cámbialo por una versión compatible.",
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
re!(FRAME, r"(?m)^\s*at ([\w$.]+)\.[\w$<>]+\(");

/// El archivo activo del mod con ese id: por los metadatos del jar o, sin
/// ellos, el único cuyo nombre empieza por el id (con dos no se adivina:
/// `sodium` también es prefijo de `sodium-extra`).
fn suspected_file<'m>(input: &'m DoctorInput, id: &str) -> Option<&'m ModFile> {
    let enabled = || input.mods.iter().filter(|m| m.enabled);
    let by_meta = input.jars.iter().flatten().find_map(|j| match j {
        JarMeta::Mods { mods, .. } => {
            let own = mods.first()?;
            (own.id.to_lowercase() == id).then_some(own.file.as_str())
        }
        JarMeta::Corrupt { .. } => None,
    });
    if let Some(file) = by_meta {
        return enabled().find(|m| m.file_name == file);
    }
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

/// El crash ocurrió en el código de un mod: el que nombra el crash report
/// («Suspected Mods») o el dueño del primer marco que no es de la plataforma.
pub(crate) fn mod_code_crash(input: &DoctorInput) -> Option<Diagnosis> {
    let crash = input.crash_text.as_deref()?;
    let mut culprit: Option<&ModFile> = None;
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
    if culprit.is_none() {
        culprit = FRAME
            .captures_iter(crash)
            .map(|c| c[1].to_owned())
            .find(|f| {
                let f = f.to_lowercase();
                !PLATFORM_PREFIXES.iter().any(|p| f.starts_with(p))
            })
            .and_then(|f| class_owner(input, &f));
    }
    let m = culprit?;
    let id = stem_tokens(&m.file_name)
        .first()
        .cloned()
        .unwrap_or_else(|| m.file_name.clone());
    Some(
        Diagnosis::new(
            "mod_code_crash",
            Category::ModConflict,
            Severity::Critical,
            60,
            "Error dentro de un mod",
            format!(
                "El juego se cerró dentro del código de {}. Lo habitual es que una versión nueva del mod lo arregle; si no, desactívalo.",
                m.file_name
            ),
        )
        .culprit(id.clone())
        .param("mod_file", &m.file_name)
        .fix(FixAction::UpdateMod {
            mod_id: id,
            file_name: Some(m.file_name.clone()),
        }),
    )
}

// --- packs y shaders (casos reales) -----------------------------------------------------------

re!(
    PACK_REMOVED,
    r"(?im)removed resource pack (.+?) from options because (it doesn't seem to exist anymore|it is no longer compatible)"
);

/// La parte del nombre que no cambia entre versiones (`FreshAnimations_v1.10.5` → `freshanimations`).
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

/// Otro archivo de la lista con la misma «clave» que `old` (solo si hay uno).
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

/// Resource packs que el juego quitó de `options.txt`.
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
        let file = name.strip_prefix("file/").unwrap_or(&name).to_owned();
        if c[2].to_lowercase().contains("exist") {
            let mut d = Diagnosis::new(
                "resource_pack_missing",
                Category::CorruptedFile,
                Severity::Warning,
                90,
                "Resource pack quitado de la selección",
                format!(
                    "El juego quitó {file} de los packs activos porque el archivo ya no existe."
                ),
            )
            .culprit(file.clone())
            .param("pack", &file);
            if let Some(new) = renamed_to(&file, &input.resource_packs) {
                d.explanation.push_str(&format!(
                    " Parece que se renombró a {new}: se propone activarlo."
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
                    "Resource pack de otra versión",
                    format!(
                        "El juego desactivó {file} porque su formato es de otra versión de Minecraft. Busca una versión del pack para esta versión del juego."
                    ),
                )
                .culprit(file.clone())
                .param("pack", &file),
            );
        }
    }
}

/// Shaders: el pack elegido ya no existe, o usa biomas de una versión más nueva.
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
            "El shader elegido ya no existe",
            format!(
                "La configuración de shaders apunta a {selected}, que no está en shaderpacks/."
            ),
        )
        .culprit(selected.to_owned())
        .param("pack", selected);
        if let Some(new) = renamed_to(selected, &input.shader_packs) {
            d.explanation.push_str(&format!(
                " Parece que se renombró a {new}: se propone elegirlo."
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
                "Shader para una versión más nueva del juego",
                format!(
                    "El shader {selected} usa el bioma {} que no existe en esta versión de Minecraft, así que no carga. Instala una versión anterior del shader.",
                    var.to_uppercase()
                ),
            )
            .culprit(selected.to_owned())
            .param("pack", selected)
            .param("variable", var.to_uppercase()),
        );
    }
}

/// `OpenGL is not supported` con Iris: avisa de que Iris no sirve con Vulkan y
/// de probar sin mods antes de culpar a uno (caso real: era el entorno).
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
        " Antes de culpar a un mod, prueba la versión sin mods en el mismo equipo: si también falla, es el driver o el entorno (por ejemplo, lanzar fuera del Flatpak).",
    );
    if iris {
        d.explanation.push_str(
            " Iris no funciona con el renderizador Vulkan, así que sin OpenGL se cerrará seguro.",
        );
    }
}

#[cfg(test)]
mod props;

#[cfg(test)]
mod tests;
