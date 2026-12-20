//! Reading jar metadata in the Doctor (`doctor::metadata::read_archive`).
//! For each entry the target checks that:
//!
//! - there is no panic;
//! - an id or a version never exceeds 3 × `MAX_ENTRY_BYTES`: the entry is read up to that
//!   cap in bytes and `from_utf8_lossy` replaces each invalid byte with 3 bytes (U+FFFD);
//! - the text of the resulting mods (ids, versions, names, `provides` and rules) does not
//!   exceed `MAX_OUTPUT_BYTES` even if the metadata is copied into each mod
//!   (`${file.jarVersion}`, `[[mods]]` with the same id, the version in each `provides`);
//! - from the nested jars the target builds, at most `MAX_NESTED_JARS` mods come out and
//!   never those of more than `MAX_NESTING` levels (only the ids the target itself set
//!   count: they carry a mark with a hash of the entry, so the fuzzer's text cannot
//!   imitate them).
//!
//! The caps on what is read from the nested ones (`MAX_NESTED_BYTES`, `MAX_NESTED_TEXT` and
//! `MAX_NESTED_ENTRIES`) are not visible in the output: the tests of
//! `doctor::metadata::props_topes` check them. `-timeout=10` and `-rss_limit_mb=1024` stop
//! an input that is slow or uses a lot of memory, but a pass not triggering them does not
//! prove that no input exceeds them.
//! The caps do not bound the whole time: if reading the central directory fails, the zip
//! crate retries with each earlier end of directory, so R records and K ends of directory
//! cost K × R record reads, quadratic in the size, in the outer jar and in the nested ones
//! (`MAX_NESTED_ENTRIES` bounds the records kept at once, not the ones read). This already
//! happened on main and is still pending (PR #210). The case of repeated records in a
//! nested jar (2.3 KB with double deflate, more than 1 GiB when opened without
//! `MAX_NESTED_ENTRIES`) is built by `con_registros_repetidos` in `props_topes`; the
//! generator below does not build it.
//!
//! An input that starts with `PK` is read as is, as a zip (the jars in
//! `core/tests/doctor_corpus` serve as seed); the rest builds a jar with valid, mutated or
//! raw `fabric.mod.json`, `quilt.mod.json`, `mods.toml`, `neoforge.mods.toml`,
//! `MANIFEST.MF` and `jarjar/metadata.json`, and jars inside jars (up to 4 levels, with
//! copies to get past the cap of 256; `Jar::cadena` adds a chain of 1 to 4 jars to reach
//! level 3 and go past it). With `FUZZ_JAR_NIVELES=1` and `-runs=0` over the corpus you can
//! see up to which level nested mods come out and of which formats:
//!
//! ```text
//! FUZZ_JAR_NIVELES=1 cargo +nightly fuzz run fuzz_jar ~/fuzz-jar/corpus -- -runs=0 2>&1 \
//!     | grep -E '^(niveles|formatos):' | sort | uniq -c
//! ```
//!
//! Run it from `core/fuzz` (the corpus goes in /home, not in /tmp):
//!
//! ```text
//! mkdir -p ~/fuzz-jar/corpus && find ../tests/doctor_corpus -name '*.jar' \
//!     -exec cp -n {} ~/fuzz-jar/corpus/ \;
//! cargo +nightly fuzz run fuzz_jar ~/fuzz-jar/corpus -- \
//!     -max_total_time=600 -rss_limit_mb=1024 -timeout=10 -max_len=262144
//! ```

#![no_main]

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Cursor, Write};
use std::rc::Rc;
use std::sync::LazyLock;

use arbitrary::{Arbitrary, Unstructured};
use lcore::doctor::metadata::{JarMeta, read_archive};
use lcore::fuzz_hooks::{MAX_ENTRY_BYTES, MAX_NESTED_JARS, MAX_NESTING, MAX_OUTPUT_BYTES};
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};

/// Cap on the jars the target builds per entry and on the bytes their paddings take (so as
/// not to spend RSS building the entry).
const MAX_JARS_ARMADOS: u32 = 1200;
const MAX_BYTES_ARMADOS: usize = 48 << 20;
/// Uncompressed bytes of the `Archivo::Grande` files and of the metadata files of the whole
/// entry (each one is compressed: with 64 MiB, building the entry took 4 s). It exceeds
/// `MAX_NESTED_TEXT` (16 MiB) so that it can exhaust it.
const MAX_BYTES_GRANDES: usize = 24 << 20;

// --- entrada estructurada -----------------------------------------------------------------

/// Fields of a metadata file; each format uses the ones that apply to it.
#[derive(Debug, Default, Clone, Arbitrary)]
struct Campos {
    id: String,
    version: String,
    /// `version = "${file.jarVersion}"` (replaced by the one from `MANIFEST.MF`).
    version_del_jar: bool,
    nombre: Option<String>,
    provides: Vec<String>,
    depends: Vec<(String, String)>,
    breaks: Vec<(String, String)>,
    conflicts: Vec<(String, String)>,
    /// Type and side of the `mods.toml` dependencies.
    tipos: Vec<(u8, u8)>,
    /// `(n % 1024) << 10` nines after the version (up to 1 MiB).
    alargar_version: u16,
    /// More `[[mods]]` in `mods.toml` (see [`OtroMod`]).
    otros_mods: Vec<OtroMod>,
    /// The `mods.toml` dependencies are written `1 + n % 8192` times.
    repetir_deps: u16,
}

/// `1 + veces % 2048` identical `[[mods]]` blocks: with `id % 4 == 0` they repeat the id of
/// the first one (and take its dependencies), otherwise `<id>-<id % 4>`.
#[derive(Debug, Default, Clone, Arbitrary)]
struct OtroMod {
    id: u8,
    version_del_jar: bool,
    veces: u16,
}

/// Extra `[[mods]]` blocks that a `mods.toml` writes at most (and no more than 1 MiB).
const MAX_MODS_TOML: usize = 8192;
/// What the long version (1 MiB), the extra `[[mods]]` (1 MiB) and the repeated dependencies
/// (1 MiB plus one copy) add to a file at most: without room for that in
/// `MAX_BYTES_GRANDES`, the file is written without them.
const MAX_EXTRA: usize = 4 << 20;

#[derive(Debug, Arbitrary)]
enum Archivo {
    /// Well formed (the target changes the id in the nested jars).
    Valido(Campos),
    /// Well formed with changed bytes (position, value).
    Mutado(Campos, Vec<(u16, u8)>),
    Crudo(Vec<u8>),
    /// A single byte repeated `1 + n % 48` × 32 KiB (from 32 KiB to 1.5 MiB): sometimes it
    /// exceeds the read cap of 1 MiB and is rejected.
    Grande(u8, u8),
}

#[derive(Debug, Arbitrary)]
struct Hijo {
    jar: Jar,
    /// 1 + `copias % 400` identical jars in the parent (each with a different id if they carry no
    /// padding).
    copias: u16,
    /// Who declares it: fabric, quilt, jarjar. With 0 nobody declares it.
    declarado_por: u8,
}

#[derive(Debug, Default, Arbitrary)]
struct Jar {
    fabric: Option<Archivo>,
    quilt: Option<Archivo>,
    mods_toml: Option<Archivo>,
    neoforge_toml: Option<Archivo>,
    manifest: Option<Archivo>,
    jarjar: Option<Archivo>,
    hijos: Vec<Hijo>,
    /// Classes `a/b/c/D.class` (the packages that come out in `JarMeta`).
    clases: Vec<[u8; 4]>,
    otros: Vec<(String, Vec<u8>)>,
    /// `relleno × 64 KiB` of uncompressed zeros inside the jar (only if it is a nested jar).
    relleno: u8,
    /// One more child: `cadena % 5` jars one inside another, each declared by the
    /// `fabric.mod.json` of the previous one. Without this, in 600 s the fuzzer did not manage
    /// to produce mods of level 3 (the edge of `MAX_NESTING`).
    cadena: u8,
}

impl Jar {
    /// `n` jars one inside another with only their `fabric.mod.json`.
    fn cadena(n: u8) -> Jar {
        let hijo = (n > 1).then(|| Hijo {
            jar: Jar::cadena(n - 1),
            copias: 0,
            declarado_por: 1,
        });
        Jar {
            hijos: hijo.into_iter().collect(),
            ..Jar::default()
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Formato {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    Manifest,
    JarJar,
}

fn texto_json(s: &str) -> String {
    serde_json::to_string(s).unwrap()
}

/// The versions of a rule in list form: what is separated by `||`.
fn lista(x: &str) -> Value {
    Value::Array(x.split("||").map(|v| json!(v)).collect())
}

fn reglas_fabric(v: &[(String, String)]) -> Value {
    Value::Object(
        v.iter()
            .enumerate()
            .map(|(i, (k, x))| {
                let preds = if i % 2 == 0 { json!(x) } else { lista(x) };
                (k.clone(), preds)
            })
            .collect(),
    )
}

fn reglas_quilt(v: &[(String, String)]) -> Value {
    Value::Array(
        v.iter()
            .enumerate()
            .map(|(i, (k, x))| match i % 4 {
                0 => json!(format!("{k}@{x}")),
                1 => json!({"id": k, "versions": x}),
                2 => json!({"id": k, "versions": lista(x), "optional": i % 8 == 2}),
                _ => json!({"id": k, "versions": {"any": lista(x)}}),
            })
            .collect(),
    )
}

impl Campos {
    /// The version with its padding of nines.
    fn version_larga(&self) -> String {
        let n = (self.alargar_version as usize % 1024) << 10;
        format!("{}{}", self.version, "9".repeat(n))
    }

    fn version(&self) -> String {
        if self.version_del_jar {
            "${file.jarVersion}".into()
        } else {
            self.version_larga()
        }
    }

    fn render(&self, formato: Formato, jars: &[String]) -> String {
        match formato {
            Formato::Fabric => json!({
                "schemaVersion": 1,
                "id": self.id,
                "version": self.version(),
                "name": self.nombre,
                "provides": self.provides,
                "depends": reglas_fabric(&self.depends),
                "breaks": reglas_fabric(&self.breaks),
                "conflicts": reglas_fabric(&self.conflicts),
                "jars": jars.iter().map(|j| json!({"file": j})).collect::<Vec<_>>(),
            })
            .to_string(),
            Formato::Quilt => json!({"quilt_loader": {
                "id": self.id,
                "version": self.version(),
                "metadata": {"name": self.nombre},
                "provides": self.provides.iter().enumerate().map(|(i, p)| {
                    if i % 2 == 0 { json!(p) } else { json!({"id": p, "version": self.version}) }
                }).collect::<Vec<_>>(),
                "depends": reglas_quilt(&self.depends),
                "breaks": reglas_quilt(&self.breaks),
                "jars": jars,
            }})
            .to_string(),
            Formato::Forge | Formato::NeoForge => {
                let mut t = String::from("modLoader = \"javafml\"\nloaderVersion = \"[1,)\"\n");
                let id = texto_json(&self.id);
                t += &format!(
                    "[[mods]]\nmodId = {id}\nversion = {}\n",
                    texto_json(&self.version())
                );
                if let Some(n) = &self.nombre {
                    t += &format!("displayName = {}\n", texto_json(n));
                }
                let (mut escritos, mut bytes) = (1, 0);
                for o in &self.otros_mods {
                    let otro_id = match o.id % 4 {
                        0 => id.clone(),
                        k => texto_json(&format!("{}-{k}", self.id)),
                    };
                    let version = if o.version_del_jar {
                        "\"${file.jarVersion}\"".to_owned()
                    } else {
                        texto_json(&self.version)
                    };
                    let bloque = format!("[[mods]]\nmodId = {otro_id}\nversion = {version}\n");
                    let veces = (1 + o.veces as usize % 2048)
                        .min(MAX_MODS_TOML - escritos)
                        .min(((1 << 20) - bytes.min(1 << 20)) / bloque.len());
                    t += &bloque.repeat(veces);
                    escritos += veces;
                    bytes += veces * bloque.len();
                }
                const TIPOS: [&str; 5] = [
                    "required",
                    "incompatible",
                    "discouraged",
                    "optional",
                    "REQUIRED",
                ];
                const LADOS: [&str; 3] = ["BOTH", "CLIENT", "SERVER"];
                let todas = self
                    .depends
                    .iter()
                    .chain(&self.breaks)
                    .chain(&self.conflicts);
                let mut deps = String::new();
                for (i, (dep, rango)) in todas.enumerate() {
                    let (tipo, lado) = self.tipos.get(i).copied().unwrap_or((i as u8, 0));
                    deps += &format!(
                        "[[dependencies.{}]]\nmodId = {}\nversionRange = {}\n",
                        id,
                        texto_json(dep),
                        texto_json(rango)
                    );
                    if tipo % 6 != 5 {
                        deps += &format!("type = \"{}\"\n", TIPOS[tipo as usize % 5]);
                    }
                    deps += &format!(
                        "mandatory = {}\nside = \"{}\"\n",
                        tipo % 2 == 0,
                        LADOS[lado as usize % 3]
                    );
                }
                // Repeated until filling 1 MiB at most.
                let veces =
                    (1 + self.repetir_deps as usize % 8192).min((1 << 20) / deps.len().max(1) + 1);
                t += &deps.repeat(veces);
                t
            }
            Formato::Manifest => format!(
                "Manifest-Version: 1.0\r\nImplementation-Version: {}\r\nName: {}\r\n",
                self.version_larga(),
                self.id
            ),
            Formato::JarJar => {
                json!({"jars": jars.iter().map(|j| json!({"path": j})).collect::<Vec<_>>()})
                    .to_string()
            }
        }
    }
}

impl Archivo {
    fn bytes(
        &self,
        formato: Formato,
        jars: &[String],
        id: Option<&str>,
        grandes: &mut usize,
    ) -> Vec<u8> {
        // What is written is spent from `grandes` as `Grande` (building and compressing hundreds
        // of 1 MiB `mods.toml` takes a while); if `MAX_EXTRA` is not left, it goes without the long
        // version and without repetitions.
        let mut con_id = |c: &Campos| {
            let mut c = Campos {
                id: id.unwrap_or(&c.id).to_owned(),
                ..c.clone()
            };
            if *grandes >= MAX_EXTRA {
                let texto = c.render(formato, jars);
                *grandes = grandes.saturating_sub(texto.len());
                return texto;
            }
            c.alargar_version = 0;
            c.otros_mods.clear();
            c.repetir_deps = 0;
            c.render(formato, jars)
        };
        match self {
            Archivo::Valido(c) => con_id(c).into_bytes(),
            Archivo::Mutado(c, cambios) => {
                let original = con_id(c).into_bytes();
                let mut b = original.clone();
                for (pos, v) in cambios.iter().take(16) {
                    if !b.is_empty() {
                        let i = *pos as usize % b.len();
                        b[i] = *v;
                    }
                }
                // The id the target set is not touched: a changed byte there would make it pass for
                // that of another jar (or of another level).
                match id {
                    Some(id) if !contiene(&b, id.as_bytes()) => original,
                    _ => b,
                }
            }
            Archivo::Crudo(b) => b.clone(),
            Archivo::Grande(byte, n) => {
                let largo = ((*n as usize % 48 + 1) << 15).min(*grandes);
                *grandes -= largo;
                vec![*byte; largo]
            }
        }
    }
}

struct Ctx {
    jars: u32,
    bytes: usize,
    contador: u32,
    /// `anidado-<hash de la entrada>-`: what every id the target builds starts with. It does
    /// not come from the input in a way the fuzzer can write it.
    marca: String,
    /// What is left of `MAX_BYTES_GRANDES`.
    grandes: usize,
    /// The ids of nested mods the target built, with their level.
    generados: BTreeMap<String, u32>,
}

fn contiene(b: &[u8], aguja: &[u8]) -> bool {
    !aguja.is_empty() && b.windows(aguja.len()).any(|w| w == aguja)
}

fn escribir(z: &mut zip::ZipWriter<Cursor<Vec<u8>>>, nombre: &str, datos: &[u8], comprimir: bool) {
    let metodo = if comprimir {
        zip::CompressionMethod::Deflated
    } else {
        zip::CompressionMethod::Stored
    };
    let op = zip::write::SimpleFileOptions::default()
        .compression_method(metodo)
        .compression_level(Some(1))
        .large_file(datos.len() > (1 << 30));
    if z.start_file(nombre, op).is_ok() {
        let _ = z.write_all(datos);
    }
}

impl Jar {
    /// `nivel` 0 is the root jar; `anidado` is the fixed id of a nested jar
    /// (`<marca><nivel>-<n>`).
    fn empaquetar(&self, nivel: u32, anidado: Option<&str>, ctx: &mut Ctx) -> Vec<u8> {
        // Children: (path, bytes) and who declares them.
        let mut hijos: Vec<(String, Rc<Vec<u8>>, u8)> = Vec::new();
        let cadena = (self.cadena % 5 > 0).then(|| Hijo {
            jar: Jar::cadena(self.cadena % 5),
            copias: 0,
            declarado_por: 1,
        });
        if nivel < MAX_NESTING + 1 {
            for (i, h) in self.hijos.iter().take(6).chain(&cadena).enumerate() {
                let copias = 1 + h.copias as usize % 400;
                let mut compartido: Option<Rc<Vec<u8>>> = None;
                for c in 0..copias {
                    if ctx.jars >= MAX_JARS_ARMADOS
                        || ctx.bytes >= MAX_BYTES_ARMADOS
                        // Comprimir muchas copias de un jar grande tarda.
                        || (c >= 40 && compartido.is_some())
                    {
                        break;
                    }
                    ctx.jars += 1;
                    let bytes = match &compartido {
                        Some(b) => b.clone(),
                        None => {
                            ctx.contador += 1;
                            let id = format!("{}{}-{}", ctx.marca, nivel + 1, ctx.contador);
                            ctx.generados.insert(id.clone(), nivel + 1);
                            let b = Rc::new(h.jar.empaquetar(nivel + 1, Some(&id), ctx));
                            ctx.bytes += b.len();
                            // With padding the copies are identical (they weigh a lot).
                            if h.jar.relleno > 0 {
                                compartido = Some(b.clone());
                            }
                            b
                        }
                    };
                    hijos.push((
                        format!("META-INF/jars/h{nivel}-{i}-{c}.jar"),
                        bytes,
                        h.declarado_por,
                    ));
                }
            }
        }
        let rutas = |bit: u8| -> Vec<String> {
            hijos
                .iter()
                .filter(|(_, _, d)| d & bit != 0)
                .map(|(r, _, _)| r.clone())
                .collect()
        };

        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        // A nested jar always brings its `fabric.mod.json` with its id.
        let basico = Archivo::Valido(Campos::default());
        let fabric = match (&self.fabric, anidado) {
            (Some(f @ (Archivo::Valido(_) | Archivo::Mutado(..))), Some(_)) => Some(f),
            (_, Some(_)) => Some(&basico),
            (f, None) => f.as_ref(),
        };
        let poner = |z: &mut zip::ZipWriter<_>,
                     a: Option<&Archivo>,
                     f: Formato,
                     nombre: &str,
                     bit: u8,
                     id: Option<&str>,
                     grandes: &mut usize| {
            if let Some(a) = a {
                escribir(z, nombre, &a.bytes(f, &rutas(bit), id, grandes), true);
            }
        };
        poner(
            &mut z,
            fabric,
            Formato::Fabric,
            "fabric.mod.json",
            1,
            anidado,
            &mut ctx.grandes,
        );
        poner(
            &mut z,
            self.quilt.as_ref(),
            Formato::Quilt,
            "quilt.mod.json",
            2,
            None,
            &mut ctx.grandes,
        );
        poner(
            &mut z,
            self.mods_toml.as_ref(),
            Formato::Forge,
            "META-INF/mods.toml",
            0,
            None,
            &mut ctx.grandes,
        );
        poner(
            &mut z,
            self.neoforge_toml.as_ref(),
            Formato::NeoForge,
            "META-INF/neoforge.mods.toml",
            0,
            None,
            &mut ctx.grandes,
        );
        poner(
            &mut z,
            self.manifest.as_ref(),
            Formato::Manifest,
            "META-INF/MANIFEST.MF",
            0,
            None,
            &mut ctx.grandes,
        );
        poner(
            &mut z,
            self.jarjar.as_ref(),
            Formato::JarJar,
            "META-INF/jarjar/metadata.json",
            4,
            None,
            &mut ctx.grandes,
        );
        // A jar is already compressed: the big ones are stored as they are (recompressing those of
        // each level in the parent took seconds).
        for (ruta, bytes, _) in &hijos {
            escribir(&mut z, ruta, bytes, bytes.len() <= 64 << 10);
        }
        for c in self.clases.iter().take(64) {
            const S: [&str; 4] = ["net", "com", "x", "mod"];
            let n = format!(
                "{}/{}/{}/{}/C.class",
                S[c[0] as usize % 4],
                S[c[1] as usize % 4],
                S[c[2] as usize % 4],
                S[c[3] as usize % 4]
            );
            escribir(&mut z, &n, b"\xCA\xFE\xBA\xBE", false);
        }
        for (n, d) in self.otros.iter().take(32) {
            escribir(&mut z, n, &d[..d.len().min(4096)], true);
        }
        if anidado.is_some() && self.relleno > 0 {
            let n = (self.relleno as usize % 128 + 1) << 16;
            if ctx.bytes + n <= MAX_BYTES_ARMADOS {
                escribir(&mut z, "relleno.bin", &vec![0u8; n], false);
            }
        }
        z.finish().map(|c| c.into_inner()).unwrap_or_default()
    }
}

// --- invariantes --------------------------------------------------------------------------

/// `generados`: the ids of the nested jars the target built and their level (empty with the
/// input that is read as is as a zip: there it is not known which ones are nested). It
/// returns the deepest level of the nested mods that come out.
fn revisar(meta: &JarMeta, generados: &BTreeMap<String, u32>) -> u32 {
    let JarMeta::Mods { mods, .. } = meta else {
        return 0;
    };
    let mut hondo = 0;
    let tope = 3 * MAX_ENTRY_BYTES as usize;
    let mut anidados = BTreeSet::new();
    let mut salida = 0;
    for m in mods {
        salida += m.name.as_ref().map_or(0, String::len);
        for r in m.depends.iter().chain(&m.breaks).chain(&m.conflicts) {
            salida += r.id.len() + r.versions.iter().map(String::len).sum::<usize>();
        }
        let todos =
            std::iter::once((&m.id, &m.version)).chain(m.provides.iter().map(|(a, b)| (a, b)));
        for (id, version) in todos {
            salida += id.len() + version.len();
            assert!(
                id.len() <= tope && version.len() <= tope,
                "id o versión de {} bytes",
                id.len().max(version.len())
            );
            if let Some(&nivel) = generados.get(id) {
                assert!(nivel <= MAX_NESTING, "mod anidado del nivel {nivel}: {id}");
                anidados.insert(id.clone());
                hondo = hondo.max(nivel);
            }
        }
    }
    assert!(
        salida <= MAX_OUTPUT_BYTES as usize,
        "{salida} bytes de texto en los mods (tope {MAX_OUTPUT_BYTES})"
    );
    assert!(
        anidados.len() <= MAX_NESTED_JARS as usize,
        "{} mods anidados distintos (tope {MAX_NESTED_JARS})",
        anidados.len()
    );
    hondo
}

/// With `FUZZ_JAR_NIVELES` in the environment, each entry writes to stderr
/// `niveles: salen N de M` (only the built ones: the deepest level of the nested mods that
/// come out and that of the jars it built) and `formatos: …` (those of the mods that come
/// out): to see whether the corpus reaches the edge of `MAX_NESTING` and goes through the
/// four formats.
static NIVELES: LazyLock<bool> = LazyLock::new(|| std::env::var_os("FUZZ_JAR_NIVELES").is_some());

/// Writes to stderr the formats of the mods that come out (see [`NIVELES`]).
fn contar_formatos(meta: &JarMeta) {
    let JarMeta::Mods { mods, .. } = meta else {
        eprintln!("formatos:");
        return;
    };
    let formatos: BTreeSet<String> = mods.iter().map(|m| format!("{:?}", m.format)).collect();
    eprintln!(
        "formatos: {}",
        formatos.into_iter().collect::<Vec<_>>().join(" ")
    );
}

fuzz_target!(|data: &[u8]| {
    if data.starts_with(b"PK") {
        let meta = read_archive(Cursor::new(data), "crudo.jar", true);
        revisar(&meta, &BTreeMap::new());
        if *NIVELES {
            contar_formatos(&meta);
        }
        return;
    }
    let mut u = Unstructured::new(data);
    let Ok(jar) = Jar::arbitrary(&mut u) else {
        return;
    };
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    let mut ctx = Ctx {
        jars: 0,
        bytes: 0,
        contador: 0,
        marca: format!("anidado-{:016x}-", h.finish()),
        grandes: MAX_BYTES_GRANDES,
        generados: BTreeMap::new(),
    };
    let bytes = jar.empaquetar(0, None, &mut ctx);
    let meta = read_archive(Cursor::new(bytes), "armado.jar", true);
    let hondo = revisar(&meta, &ctx.generados);
    if *NIVELES {
        let armado = ctx.generados.values().max().copied().unwrap_or(0);
        eprintln!("niveles: salen {hondo} de {armado}");
        contar_formatos(&meta);
    }
});
