//! Invariantes de la lectura de metadatos de jars del Doctor
//! (`doctor::metadata::read_archive`), con entradas de hasta `-max_len`:
//!
//! - no hay pánico y cada entrada acaba en menos de 10 s con menos de 1 GB
//!   (lo vigilan `-timeout=10` y `-rss_limit_mb=1024`). Con entradas mucho
//!   mayores no está garantizado: un jar de 18 MB con un anidado de 257 MB
//!   (dentro de `MAX_NESTED_BYTES`) y millones de entradas vacías pasa de
//!   1 GB, porque no hay tope al número de entradas de un anidado;
//! - un id o una versión nunca pasa de 3 × `MAX_ENTRY_BYTES`: la entrada se
//!   lee hasta ese tope en bytes y `from_utf8_lossy` cambia cada byte inválido
//!   por 3 bytes (U+FFFD);
//! - de los jars anidados que arma el objetivo salen como mucho
//!   `MAX_NESTED_JARS` mods y nunca los de más de `MAX_NESTING` niveles (solo
//!   cuentan los ids que puso el propio objetivo: llevan una marca con un
//!   hash de la entrada, así que el texto del fuzzer no puede imitarlos).
//!
//! La entrada que empieza por `PK` se lee tal cual como zip (sirven de
//! semilla los jars de `core/tests/doctor_corpus`); el resto arma un jar con
//! `fabric.mod.json`, `quilt.mod.json`, `mods.toml`, `neoforge.mods.toml`,
//! `MANIFEST.MF` y `jarjar/metadata.json` válidos, mutados o en bruto, y jars
//! dentro de jars (hasta 4 niveles, con copias para pasar el tope de 256).
//!
//! Ejecución, desde `core/fuzz` (el corpus va en /home, no en /tmp):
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

use arbitrary::{Arbitrary, Unstructured};
use lcore::doctor::metadata::{JarMeta, read_archive};
use lcore::fuzz_hooks::{MAX_ENTRY_BYTES, MAX_NESTED_JARS, MAX_NESTING};
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};

/// Tope de jars que arma el objetivo por entrada y de bytes que ocupan sus
/// rellenos (para no gastar el RSS en armar la entrada).
const MAX_JARS_ARMADOS: u32 = 1200;
const MAX_BYTES_ARMADOS: usize = 48 << 20;
/// Bytes sin comprimir de los `Archivo::Grande` de toda la entrada (cada uno
/// se comprime; con cientos de jars tardarían segundos).
const MAX_BYTES_GRANDES: usize = 64 << 20;

// --- entrada estructurada -----------------------------------------------------------------

/// Campos de un archivo de metadatos; cada formato usa los que le tocan.
#[derive(Debug, Default, Clone, Arbitrary)]
struct Campos {
    id: String,
    version: String,
    /// `version = "${file.jarVersion}"` (lo cambia por el del `MANIFEST.MF`).
    version_del_jar: bool,
    nombre: Option<String>,
    provides: Vec<String>,
    depends: Vec<(String, String)>,
    breaks: Vec<(String, String)>,
    conflicts: Vec<(String, String)>,
    /// Tipo y lado de las dependencias de `mods.toml`.
    tipos: Vec<(u8, u8)>,
}

#[derive(Debug, Arbitrary)]
enum Archivo {
    /// Bien formado (el id lo cambia el objetivo en los jars anidados).
    Valido(Campos),
    /// Bien formado con bytes cambiados (posición, valor).
    Mutado(Campos, Vec<(u16, u8)>),
    Crudo(Vec<u8>),
    /// Un solo byte repetido `1 + n % 48` × 32 KiB (de 32 KiB a 1,5 MiB): a
    /// veces pasa del tope de lectura de 1 MiB y se rechaza.
    Grande(u8, u8),
}

#[derive(Debug, Arbitrary)]
struct Hijo {
    jar: Jar,
    /// 1 + `copias % 400` jars iguales en el padre (con otro id cada uno si
    /// no llevan relleno).
    copias: u16,
    /// Quién lo declara: fabric, quilt, jarjar. Con 0 no lo declara nadie.
    declarado_por: u8,
}

#[derive(Debug, Arbitrary)]
struct Jar {
    fabric: Option<Archivo>,
    quilt: Option<Archivo>,
    mods_toml: Option<Archivo>,
    neoforge_toml: Option<Archivo>,
    manifest: Option<Archivo>,
    jarjar: Option<Archivo>,
    hijos: Vec<Hijo>,
    /// Clases `a/b/c/D.class` (los paquetes que sale en `JarMeta`).
    clases: Vec<[u8; 4]>,
    otros: Vec<(String, Vec<u8>)>,
    /// `relleno × 64 KiB` de ceros sin comprimir dentro del jar (solo si es
    /// un jar anidado).
    relleno: u8,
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

fn reglas_fabric(v: &[(String, String)]) -> Value {
    Value::Object(v.iter().map(|(k, x)| (k.clone(), json!(x))).collect())
}

fn reglas_quilt(v: &[(String, String)]) -> Value {
    Value::Array(
        v.iter()
            .enumerate()
            .map(|(i, (k, x))| match i % 3 {
                0 => json!(format!("{k}@{x}")),
                1 => json!({"id": k, "versions": x}),
                _ => json!({"id": k, "versions": [x], "optional": i % 2 == 0}),
            })
            .collect(),
    )
}

impl Campos {
    fn version(&self) -> &str {
        if self.version_del_jar {
            "${file.jarVersion}"
        } else {
            &self.version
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
                    texto_json(self.version())
                );
                if let Some(n) = &self.nombre {
                    t += &format!("displayName = {}\n", texto_json(n));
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
                for (i, (dep, rango)) in todas.enumerate() {
                    let (tipo, lado) = self.tipos.get(i).copied().unwrap_or((i as u8, 0));
                    t += &format!(
                        "[[dependencies.{}]]\nmodId = {}\nversionRange = {}\n",
                        id,
                        texto_json(dep),
                        texto_json(rango)
                    );
                    if tipo % 6 != 5 {
                        t += &format!("type = \"{}\"\n", TIPOS[tipo as usize % 5]);
                    }
                    t += &format!(
                        "mandatory = {}\nside = \"{}\"\n",
                        tipo % 2 == 0,
                        LADOS[lado as usize % 3]
                    );
                }
                t
            }
            Formato::Manifest => format!(
                "Manifest-Version: 1.0\r\nImplementation-Version: {}\r\nName: {}\r\n",
                self.version, self.id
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
        let con_id = |c: &Campos| match id {
            Some(id) => Campos {
                id: id.to_owned(),
                ..c.clone()
            }
            .render(formato, jars),
            None => c.render(formato, jars),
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
                // El id que puso el objetivo no se toca: un byte cambiado ahí
                // lo haría pasar por el de otro jar (o de otro nivel).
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
    /// `anidado-<hash de la entrada>-`: lo que empieza todo id que arma el
    /// objetivo. No sale de la entrada de forma que el fuzzer lo escriba.
    marca: String,
    /// Lo que queda de `MAX_BYTES_GRANDES`.
    grandes: usize,
    /// Los ids de mods anidados que armó el objetivo, con su nivel.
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
    /// `nivel` 0 es el jar de la raíz; `anidado` es el id fijo de un jar
    /// anidado (`<marca><nivel>-<n>`).
    fn empaquetar(&self, nivel: u32, anidado: Option<&str>, ctx: &mut Ctx) -> Vec<u8> {
        // Hijos: (ruta, bytes) y quién los declara.
        let mut hijos: Vec<(String, Rc<Vec<u8>>, u8)> = Vec::new();
        if nivel < MAX_NESTING + 1 {
            for (i, h) in self.hijos.iter().take(6).enumerate() {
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
                            // Con relleno las copias son iguales (pesan mucho).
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
        // Un jar anidado siempre trae su `fabric.mod.json` con su id.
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
        for (ruta, bytes, _) in &hijos {
            escribir(&mut z, ruta, bytes, true);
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

/// `generados`: los ids de los jars anidados que armó el objetivo y su nivel
/// (vacío con la entrada que se lee tal cual como zip: ahí no se sabe cuáles
/// son anidados).
fn revisar(meta: &JarMeta, generados: &BTreeMap<String, u32>) {
    let JarMeta::Mods { mods, .. } = meta else {
        return;
    };
    let tope = 3 * MAX_ENTRY_BYTES as usize;
    let mut anidados = BTreeSet::new();
    for m in mods {
        let todos =
            std::iter::once((&m.id, &m.version)).chain(m.provides.iter().map(|(a, b)| (a, b)));
        for (id, version) in todos {
            assert!(
                id.len() <= tope && version.len() <= tope,
                "id o versión de {} bytes",
                id.len().max(version.len())
            );
            if let Some(&nivel) = generados.get(id) {
                assert!(nivel <= MAX_NESTING, "mod anidado del nivel {nivel}: {id}");
                anidados.insert(id.clone());
            }
        }
    }
    assert!(
        anidados.len() <= MAX_NESTED_JARS as usize,
        "{} mods anidados distintos (tope {MAX_NESTED_JARS})",
        anidados.len()
    );
}

fuzz_target!(|data: &[u8]| {
    if data.starts_with(b"PK") {
        revisar(
            &read_archive(Cursor::new(data), "crudo.jar", true),
            &BTreeMap::new(),
        );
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
    revisar(&meta, &ctx.generados);
});
