//! Metadatos de los mods leídos del propio jar: `fabric.mod.json`,
//! `quilt.mod.json`, `META-INF/mods.toml` y `META-INF/neoforge.mods.toml`
//! (id, versión, depends, breaks, conflicts y los jars anidados). Con eso
//! [`check`] encuentra antes de lanzar lo que el loader rechazaría: faltantes,
//! duplicados, versiones incompatibles y mods de otro loader.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::version::{Version, fabric_matches_any, maven_matches};
use super::{Category, Diagnosis, FixAction, Severity};
use crate::instance::LoaderKind;

/// Profundidad máxima de jars dentro de jars.
pub(crate) const MAX_NESTING: u32 = 3;
/// Lo más que se lee de un archivo de metadatos.
pub(crate) const MAX_ENTRY_BYTES: u64 = 1 << 20;
/// Tope de jars anidados que se abren por jar y de bytes que se leen de ellos.
pub(crate) const MAX_NESTED_JARS: u32 = 256;
const MAX_NESTED_BYTES: u64 = 256 << 20;
/// Bytes de archivos de metadatos que se leen en total de los jars anidados
/// (256 jars con 6 archivos de 1 MiB cada uno se parsearían durante minutos).
const MAX_NESTED_TEXT: u64 = 16 << 20;
/// Registros del directorio central que el crate zip guarda a la vez, sumados
/// en todos los jars anidados (acota la memoria, no los registros que lee:
/// el crate vuelve a leerlos con cada fin de directorio que prueba). Guarda
/// cada registro (unos 200 bytes) antes de quitar los repetidos, y un
/// anidado comprimido de pocos KB puede declarar millones (zip64).
const MAX_NESTED_ENTRIES: u64 = 1 << 18;
/// Bytes que ocupan como mucho los mods que salen de un jar, anidados
/// incluidos (texto y estructuras, ver [`Budget::cobrar`]). Los metadatos se
/// copian: `${file.jarVersion}` pone la versión del manifiesto (hasta 1 MiB)
/// en cada `[[mods]]`, las dependencias de un `modId` van a cada `[[mods]]`
/// con ese id y Fabric y Quilt ponen la versión en cada `provides`. Sin tope,
/// un jar de pocos KB dejaba al Doctor sin memoria (hallado con cargo-fuzz).
pub(crate) const MAX_OUTPUT_BYTES: u64 = 16 << 20;

/// Lo que queda por leer de jars anidados y por producir en todo el jar.
struct Budget {
    jars: u32,
    bytes: u64,
    text: u64,
    entries: u64,
    output: u64,
    /// Si algo no cupo en `output` y se dejó fuera.
    recortado: bool,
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
        }
    }

    /// Cobra un trozo de salida: la estructura `T` más `texto` bytes. Si no
    /// cabe, no se cobra y desde ahí no cabe nada más: quien llama lo deja
    /// fuera y deja de recorrer.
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

    /// Cobra una regla con sus versiones.
    fn cobrar_regla(&mut self, r: &Rule) -> bool {
        let versiones: usize = r
            .versions
            .iter()
            .map(|v| std::mem::size_of::<String>() + v.len())
            .sum();
        self.cobrar::<Rule>(r.id.len() + versiones)
    }

    /// Cobra un mod sin sus listas.
    fn cobrar_mod(&mut self, id: &str, version: &str, name: Option<&str>) -> bool {
        self.cobrar::<ModMeta>(id.len() + version.len() + name.map_or(0, str::len))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetaFormat {
    Fabric,
    Quilt,
    /// `META-INF/mods.toml` (Forge, y NeoForge hasta 1.20.4).
    Forge,
    /// `META-INF/neoforge.mods.toml`.
    NeoForge,
}

/// Una regla de dependencia: id y versiones aceptadas.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    /// Predicados de Fabric/Quilt (basta con uno) o un rango Maven.
    pub versions: Vec<String>,
    pub maven: bool,
}

impl Rule {
    /// `None` si no se puede decidir.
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

    /// Predicado para el informe estructurado. El CLI conserva la descripción en español.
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
    /// Nombre del archivo en `mods/` (con `.disabled` si lo tiene).
    pub file: String,
    pub enabled: bool,
    pub format: MetaFormat,
    pub id: String,
    pub version: String,
    pub name: Option<String>,
    /// Otros ids que este mod cubre (`provides` y jars anidados), con versión.
    pub provides: Vec<(String, String)>,
    pub depends: Vec<Rule>,
    pub breaks: Vec<Rule>,
    /// `conflicts` de Fabric o `discouraged` de NeoForge: funciona, pero mal.
    pub conflicts: Vec<Rule>,
}

/// Lo que se sabe de un jar: sus mods o por qué no se pudo leer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum JarMeta {
    Mods {
        mods: Vec<ModMeta>,
        /// Paquetes de las clases del jar (hasta 3 niveles: `net.caffeinemc.mods`).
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

/// Lee un jar de disco.
pub fn read_jar(path: &Path, file: &str, enabled: bool) -> JarMeta {
    match std::fs::File::open(path) {
        Ok(f) => read_archive(f, file, enabled),
        Err(e) => JarMeta::Corrupt {
            file: file.into(),
            enabled,
            error: e.to_string(),
        },
    }
}

/// Lee los metadatos de un jar (para las pruebas, desde memoria).
pub fn read_archive<R: Read + Seek>(reader: R, file: &str, enabled: bool) -> JarMeta {
    match zip::ZipArchive::new(reader) {
        Ok(mut zip) => {
            let mut budget = Budget::new();
            let mut mods = mods_in(&mut zip, 0, &mut budget);
            if budget.recortado {
                tracing::warn!(
                    file,
                    "metadata truncated: the jar yields more than {} MiB of mods",
                    MAX_OUTPUT_BYTES >> 20
                );
            }
            for m in &mut mods {
                m.file = file.to_owned();
                m.enabled = enabled;
            }
            JarMeta::Mods {
                mods,
                packages: class_packages(&zip),
            }
        }
        Err(e) => JarMeta::Corrupt {
            file: file.into(),
            enabled,
            error: e.to_string(),
        },
    }
}

/// Paquetes (3 niveles) de las clases del jar, sin los de los jars anidados.
fn class_packages<R: Read + Seek>(zip: &zip::ZipArchive<R>) -> Vec<String> {
    let mut out: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| n.ends_with(".class") && !n.starts_with("META-INF/"))
        .filter_map(|n| {
            let parts: Vec<&str> = n.split('/').collect();
            (parts.len() > 3).then(|| parts[..3].join("."))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Lo que dio la lectura de una entrada.
struct Lectura {
    /// Lo descomprimido, también cuando la lectura falló a medias.
    bytes: Vec<u8>,
    /// Si lo leído cabe en el tope.
    cabe: bool,
    /// Si se leyó hasta el final sin error (un CRC roto falla en el último byte).
    completa: bool,
}

/// Lee una entrada descomprimiendo como mucho `limit + 1` bytes. `None` si la
/// entrada no existe o no se puede abrir. Si la lectura falla, devuelve igual
/// lo que descomprimió antes de fallar para que quien llama lo cobre.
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

/// Lee un archivo de metadatos; los de jars anidados (`depth > 0`) gastan del
/// presupuesto de texto y, si no cabe en lo que queda, se ignoran. Un archivo
/// rechazado, o que falla al leerlo (CRC roto), también gasta lo que se
/// descomprimió, o un jar con cientos de archivos enormes se descomprimiría
/// entero.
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

fn mods_in<R: Read + Seek>(
    zip: &mut zip::ZipArchive<R>,
    depth: u32,
    budget: &mut Budget,
) -> Vec<ModMeta> {
    let mut out = Vec::new();
    let mut nested_paths: Vec<String> = Vec::new();
    if let Some(text) = read_text(zip, "fabric.mod.json", depth, budget)
        && let Some((m, jars)) = parse_fabric(&text, budget)
    {
        out.push(m);
        nested_paths.extend(jars);
    }
    if let Some(text) = read_text(zip, "quilt.mod.json", depth, budget)
        && let Some((m, jars)) = parse_quilt(&text, budget)
    {
        out.push(m);
        nested_paths.extend(jars);
    }
    let manifest_version = read_text(zip, "META-INF/MANIFEST.MF", depth, budget).and_then(|m| {
        m.lines()
            .find_map(|l| l.strip_prefix("Implementation-Version:"))
            .map(|v| v.trim().to_owned())
    });
    for (name, format) in [
        ("META-INF/neoforge.mods.toml", MetaFormat::NeoForge),
        ("META-INF/mods.toml", MetaFormat::Forge),
    ] {
        if let Some(text) = read_text(zip, name, depth, budget) {
            out.extend(parse_mods_toml(
                &text,
                format,
                manifest_version.as_deref(),
                budget,
            ));
        }
    }
    if let Some(text) = read_text(zip, "META-INF/jarjar/metadata.json", depth, budget)
        && let Ok(v) = serde_json::from_str::<Value>(&text)
    {
        for j in v["jars"].as_array().into_iter().flatten() {
            if let Some(p) = j["path"].as_str() {
                nested_paths.push(p.to_owned());
            }
        }
    }
    if depth < MAX_NESTING && !out.is_empty() {
        let mut provided = Vec::new();
        nested_paths.sort();
        nested_paths.dedup();
        for p in nested_paths {
            if budget.jars == 0 {
                break;
            }
            budget.jars -= 1;
            let Some(lectura) = read_raw(zip, &p, budget.bytes) else {
                continue;
            };
            // Lo descomprimido gasta del tope aunque se rechace o falle (CRC
            // roto): si no, 256 nombres que apuntan a los mismos datos
            // enormes los descomprimían enteros 256 veces.
            budget.bytes = budget.bytes.saturating_sub(lectura.bytes.len() as u64);
            if !(lectura.cabe && lectura.completa) {
                continue;
            }
            // Los registros que declara gastan de su tope antes de abrirlo,
            // y también si no caben: desde ahí no se abre nada más.
            let registros = registros_declarados(&lectura.bytes);
            let caben = registros <= budget.entries;
            budget.entries = budget.entries.saturating_sub(registros);
            if !caben {
                continue;
            }
            let Ok(mut inner) = zip::ZipArchive::new(Cursor::new(lectura.bytes)) else {
                continue;
            };
            for m in mods_in(&mut inner, depth + 1, budget) {
                provided.push((m.id.clone(), m.version.clone()));
                provided.extend(m.provides);
            }
        }
        // Lo anidado lo cubre el mod principal del jar.
        out[0].provides.extend(provided);
    }
    out
}

/// Registros del directorio central que el crate zip puede guardar al abrir
/// `bytes`: el mayor número que declara cualquier fin de directorio, zip32 o
/// zip64 (el crate prueba todos los que encuentra si los primeros fallan),
/// sin pasar de los que caben en `bytes` (46 bytes cada uno, como mínimo).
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
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let text = read_text(&mut zip, "fabric.mod.json", 0, &mut Budget::new())?;
    let v = lenient_json(&text)?;
    Some(match v.get("environment").and_then(Value::as_str) {
        Some("client") => FabricSide::Client,
        Some("server") => FabricSide::Server,
        _ => FabricSide::Both,
    })
}

/// Fabric admite algunos caracteres de control sueltos en el JSON: se quitan.
fn lenient_json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok().or_else(|| {
        let clean: String = text
            .chars()
            .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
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

/// Lo que `provides` cubre, cobrado: la versión se copia en cada uno.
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

/// Una entrada de `depends`/`breaks` de Quilt: un id suelto o un objeto.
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
    // Un objeto puede traer su versión; si no, es la del mod (RFC 0002).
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

fn parse_mods_toml(
    text: &str,
    format: MetaFormat,
    manifest: Option<&str>,
    budget: &mut Budget,
) -> Vec<ModMeta> {
    let Ok(doc) = toml::from_str::<toml::Table>(text) else {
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
        for d in deps
            .and_then(|d| d.get(id))
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
        {
            let dep_id = d.get("modId").and_then(|v| v.as_str());
            let range = d.get("versionRange").and_then(|v| v.as_str()).unwrap_or("");
            // Se cobra también lo que se salta: con un `modId` repetido en
            // los `[[mods]]` estas entradas se recorren N × M veces.
            let texto = dep_id.map_or(0, str::len) + std::mem::size_of::<String>() + range.len();
            if !budget.cobrar::<Rule>(texto) {
                break;
            }
            let Some(dep_id) = dep_id else {
                continue;
            };
            // Solo lo que afecta al cliente.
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
                Some(_) => {}
                // En `neoforge.mods.toml` el valor por defecto es `required`.
                None if format == MetaFormat::NeoForge => meta.depends.push(rule),
                None => {
                    if d.get("mandatory").and_then(|v| v.as_bool()) == Some(true) {
                        meta.depends.push(rule);
                    }
                }
            }
        }
        out.push(meta);
    }
    out
}

// --- comprobación ---------------------------------------------------------------------

/// Datos de la instancia para comparar.
#[derive(Debug, Clone)]
pub struct Target<'a> {
    pub mc: &'a str,
    pub loader: LoaderKind,
    pub loader_version: Option<&'a str>,
}

fn is_before(mc: &str, limit: &str) -> bool {
    Version::parse(mc)
        .zip(Version::parse(limit))
        .is_some_and(|(a, b)| a < b)
}

/// Ids que pone la plataforma y no un mod.
fn platform_version<'a>(id: &str, t: &Target<'a>) -> Option<Option<&'a str>> {
    let loader_ids: &[&str] = match t.loader {
        LoaderKind::Fabric => &["fabricloader", "fabric-loader"],
        LoaderKind::Quilt => &["quilt_loader", "fabricloader", "fabric-loader"],
        LoaderKind::Forge => &["forge", "fml"],
        // NeoForge 47.x (1.20.1) todavía se presenta como `forge`.
        LoaderKind::NeoForge if is_before(t.mc, "1.20.2") => &["neoforge", "forge", "fml"],
        LoaderKind::NeoForge => &["neoforge", "fml"],
        _ => &[],
    };
    if id == "minecraft" {
        Some(Some(t.mc))
    } else if loader_ids.contains(&id) {
        Some(t.loader_version)
    } else if matches!(
        id,
        "java" | "javafml" | "lowcodefml" | "mixinextras" | "mixin"
    ) {
        // Se comprueban por otras vías (Java) o vienen con el loader.
        Some(None)
    } else {
        None
    }
}

/// ¿Acepta el loader la versión `have` de la plataforma para `dep`? Forge y
/// NeoForge tienen una tabla de compatibilidad (`VersionSupportMatrix` de FML):
/// si el rango no incluye la versión real, prueban también con estas.
fn platform_matches(dep: &Rule, have: &str, t: &Target) -> Option<bool> {
    let also: &[&str] = match (t.loader, t.mc, dep.id.as_str()) {
        // NeoForge 1.21.1 carga los mods de 1.21.
        (LoaderKind::NeoForge, "1.21.1", "minecraft") => &["1.21"],
        (LoaderKind::NeoForge, "1.21.1", "neoforge") => &["21.0.166"],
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

/// ¿El loader de la instancia carga este formato?
fn format_loads(format: MetaFormat, t: &Target, all: &[&ModMeta], meta: &ModMeta) -> bool {
    let connector = all.iter().any(|m| m.id == "connector");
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
        // NeoForge hasta 1.20.4 lee mods.toml; los de Forge solo en 1.20.1.
        (LoaderKind::NeoForge, MetaFormat::Forge) => {
            !at_least("1.20.5")
                && (!at_least("1.20.2")
                    || !meta.depends.iter().any(|d| d.id == "forge")
                    || meta.depends.iter().any(|d| d.id == "neoforge"))
        }
        (LoaderKind::Forge | LoaderKind::NeoForge, MetaFormat::Fabric | MetaFormat::Quilt) => {
            connector
        }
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

/// ¿Lo conocen Modrinth o CurseForge (`identified`)? Entonces se le puede buscar otra versión.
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

/// Los mods activos que de verdad cuentan para el diagnóstico.
struct Counted<'a> {
    /// Lo que carga el loader, sin las copias duplicadas que pierden.
    loaded: Vec<&'a ModMeta>,
    /// Archivos de `loaded` hechos para otra versión del juego o del loader.
    off_platform: Vec<&'a str>,
    /// Ids presentes (con los que se proveen) y quién los da: lo que satisface
    /// una dependencia. No incluye los `off_platform`.
    present: BTreeMap<&'a str, Vec<(&'a str, &'a ModMeta)>>,
}

/// Qué mods cuentan y qué ids hay presentes, con el criterio de [`check`]:
/// los de otro loader, las copias duplicadas que pierden y los hechos para otra
/// versión del juego no cuentan. Los avisos de eso se añaden a `out`.
fn count_mods<'a>(
    jars: &'a [JarMeta],
    t: &Target,
    identified: &[String],
    out: &mut Vec<Diagnosis>,
) -> Counted<'a> {
    let fix_for = |file: &str, id: &str| fix_for_file(identified, file, id);
    // 2. Qué mods carga de verdad el loader en cada jar.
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
    let mut loaded: Vec<&ModMeta> = Vec::new();
    for (file, metas) in &by_file {
        let ok: Vec<&ModMeta> = metas
            .iter()
            .copied()
            .filter(|m| format_loads(m.format, t, &all, m))
            .collect();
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
                .fix(fix_for(file, &m.id)),
            );
            continue;
        }
        // Un jar multiloader: el formato propio del loader manda.
        let preferred = ok
            .iter()
            .copied()
            .filter(|m| {
                matches!(
                    (t.loader, m.format),
                    (LoaderKind::Quilt, MetaFormat::Quilt)
                        | (LoaderKind::NeoForge, MetaFormat::NeoForge)
                )
            })
            .collect::<Vec<_>>();
        loaded.extend(if preferred.is_empty() { ok } else { preferred });
    }

    // 3. Ids presentes (con versión) y duplicados de primer nivel.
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
        // Se propone quitar la versión más vieja; la que no se entiende cuenta
        // como la más vieja (y, a igualdad, manda el nombre: orden total).
        files.sort_by_cached_key(|m| (Version::parse(&m.version), m.file.as_str()));
        let names: Vec<&str> = files.iter().map(|m| m.file.as_str()).collect();
        losers.extend(files[..files.len() - 1].iter().map(|m| m.file.clone()));
        let forge = matches!(t.loader, LoaderKind::Forge);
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

    // El loader se queda con una copia: las demás no cuentan para lo que sigue.
    loaded.retain(|m| !losers.contains(&m.file));
    // Un mod para otra versión del juego o del loader no carga: solo se avisa
    // de eso, sin sacar más conclusiones de sus depends o breaks.
    let off_platform: Vec<&str> = loaded
        .iter()
        .filter(|m| {
            m.depends.iter().any(|d| {
                matches!(platform_version(&d.id, t), Some(Some(have)) if platform_matches(d, have, t) == Some(false))
            })
        })
        .map(|m| m.file.as_str())
        .collect();
    let mut present: BTreeMap<&str, Vec<(&str, &ModMeta)>> = BTreeMap::new();
    for m in loaded
        .iter()
        .filter(|m| !off_platform.contains(&m.file.as_str()))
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

/// ¿`mod_id` está entre los mods que cuentan (activo, cargado por este loader,
/// no duplicado que pierde ni hecho para otra versión del juego), como id propio
/// o provisto? Es lo mismo que mira [`check`] para pedir una dependencia.
pub(crate) fn is_present(jars: &[JarMeta], t: &Target, mod_id: &str) -> bool {
    count_mods(jars, t, &[], &mut Vec::new())
        .present
        .contains_key(mod_id)
}

/// Busca problemas en los mods activos. `identified` son los archivos que
/// Modrinth o CurseForge conocen (se les puede buscar otra versión).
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

    // 4. depends: plataforma, faltantes y versiones.
    for m in &loaded {
        for dep in &m.depends {
            if let Some(platform) = platform_version(&dep.id, t) {
                let Some(have) = platform else { continue };
                if platform_matches(dep, have, t) == Some(false) {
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
            if off_platform.contains(&m.file.as_str()) {
                continue;
            }
            match present.get(dep.id.as_str()) {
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

    // 5. breaks y conflicts: quien los declara es quien hay que cambiar.
    for m in loaded
        .iter()
        .filter(|m| !off_platform.contains(&m.file.as_str()))
    {
        for (rules, severe) in [(&m.breaks, true), (&m.conflicts, false)] {
            for rule in rules.iter() {
                let Some(providers) = present.get(rule.id.as_str()) else {
                    continue;
                };
                let Some((have, other)) = providers
                    .iter()
                    .find(|(v, o)| o.file != m.file && rule.matches(v) == Some(true))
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
