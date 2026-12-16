//! Lectura de metadatos de jars del Doctor (`doctor::metadata::read_archive`).
//! En cada entrada el objetivo comprueba que:
//!
//! - no hay pánico;
//! - un id o una versión nunca pasa de 3 × `MAX_ENTRY_BYTES`: la entrada se
//!   lee hasta ese tope en bytes y `from_utf8_lossy` cambia cada byte inválido
//!   por 3 bytes (U+FFFD);
//! - el texto de los mods que salen (ids, versiones, nombres, `provides` y
//!   reglas) no pasa de `MAX_OUTPUT_BYTES` aunque los metadatos se copien en
//!   cada mod (`${file.jarVersion}`, `[[mods]]` con el mismo id, la versión
//!   en cada `provides`);
//! - de los jars anidados que arma el objetivo salen como mucho
//!   `MAX_NESTED_JARS` mods y nunca los de más de `MAX_NESTING` niveles (solo
//!   cuentan los ids que puso el propio objetivo: llevan una marca con un
//!   hash de la entrada, así que el texto del fuzzer no puede imitarlos).
//!
//! Los topes de lo que se lee de los anidados (`MAX_NESTED_BYTES`,
//! `MAX_NESTED_TEXT` y `MAX_NESTED_ENTRIES`) no se ven en lo que sale: los
//! prueban los tests de `doctor::metadata::props_topes`. `-timeout=10` y
//! `-rss_limit_mb=1024` paran la entrada lenta o que gasta mucha memoria, pero
//! que una pasada no los dispare no demuestra que ninguna entrada los pase.
//! Los topes no acotan todo el tiempo: si falla la lectura del directorio
//! central, el crate zip vuelve a probar con cada fin de directorio
//! anterior, así que R registros y K fines de directorio cuestan K × R
//! lecturas de registro, cuadrático en el tamaño, en el jar exterior y en
//! los anidados (`MAX_NESTED_ENTRIES` acota los registros guardados a la
//! vez, no los leídos). Ya pasaba en main y queda pendiente (PR #210). El
//! caso de los registros repetidos en un anidado (2,3 KB con doble deflate,
//! más de 1 GiB al abrirlo sin `MAX_NESTED_ENTRIES`) lo arma
//! `con_registros_repetidos` en `props_topes`; el generador de abajo no lo
//! arma.
//!
//! La entrada que empieza por `PK` se lee tal cual como zip (sirven de
//! semilla los jars de `core/tests/doctor_corpus`); el resto arma un jar con
//! `fabric.mod.json`, `quilt.mod.json`, `mods.toml`, `neoforge.mods.toml`,
//! `MANIFEST.MF` y `jarjar/metadata.json` válidos, mutados o en bruto, y jars
//! dentro de jars (hasta 4 niveles, con copias para pasar el tope de 256;
//! `Jar::cadena` añade una cadena de 1 a 4 jars para llegar al nivel 3 y
//! pasarlo). Con `FUZZ_JAR_NIVELES=1` y `-runs=0` sobre el corpus se ve hasta
//! qué nivel salen mods anidados y de qué formatos:
//!
//! ```text
//! FUZZ_JAR_NIVELES=1 cargo +nightly fuzz run fuzz_jar ~/fuzz-jar/corpus -- -runs=0 2>&1 \
//!     | grep -E '^(niveles|formatos):' | sort | uniq -c
//! ```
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
use std::sync::LazyLock;

use arbitrary::{Arbitrary, Unstructured};
use lcore::doctor::metadata::{JarMeta, read_archive};
use lcore::fuzz_hooks::{MAX_ENTRY_BYTES, MAX_NESTED_JARS, MAX_NESTING, MAX_OUTPUT_BYTES};
use libfuzzer_sys::fuzz_target;
use serde_json::{Value, json};

/// Tope de jars que arma el objetivo por entrada y de bytes que ocupan sus
/// rellenos (para no gastar el RSS en armar la entrada).
const MAX_JARS_ARMADOS: u32 = 1200;
const MAX_BYTES_ARMADOS: usize = 48 << 20;
/// Bytes sin comprimir de los `Archivo::Grande` y de los archivos de
/// metadatos de toda la entrada (cada uno se comprime: con 64 MiB armar la
/// entrada tardaba 4 s). Pasa de `MAX_NESTED_TEXT` (16 MiB) para llegar a
/// agotarlo.
const MAX_BYTES_GRANDES: usize = 24 << 20;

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
    /// `(n % 1024) << 10` nueves detrás de la versión (hasta 1 MiB).
    alargar_version: u16,
    /// Más `[[mods]]` en `mods.toml` (ver [`OtroMod`]).
    otros_mods: Vec<OtroMod>,
    /// Las dependencias de `mods.toml` se escriben `1 + n % 8192` veces.
    repetir_deps: u16,
}

/// `1 + veces % 2048` bloques `[[mods]]` iguales: con `id % 4 == 0` repiten el
/// id del primero (y se llevan sus dependencias), si no `<id>-<id % 4>`.
#[derive(Debug, Default, Clone, Arbitrary)]
struct OtroMod {
    id: u8,
    version_del_jar: bool,
    veces: u16,
}

/// Bloques `[[mods]]` de más que escribe como mucho un `mods.toml` (y no más
/// de 1 MiB).
const MAX_MODS_TOML: usize = 8192;
/// Lo que añaden como mucho a un archivo la versión larga (1 MiB), los
/// `[[mods]]` de más (1 MiB) y las dependencias repetidas (1 MiB más una
/// copia): sin eso en `MAX_BYTES_GRANDES`, se escribe el archivo sin ellos.
const MAX_EXTRA: usize = 4 << 20;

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

#[derive(Debug, Default, Arbitrary)]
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
    /// Un hijo más: `cadena % 5` jars uno dentro de otro, cada uno declarado
    /// por el `fabric.mod.json` del anterior. Sin esto, en 600 s el fuzz no
    /// llegaba a sacar mods del nivel 3 (el borde de `MAX_NESTING`).
    cadena: u8,
}

impl Jar {
    /// `n` jars uno dentro de otro con solo su `fabric.mod.json`.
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

/// Las versiones de una regla en forma de lista: lo separado por `||`.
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
    /// La versión con su relleno de nueves.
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
                // Repetidas hasta llenar como mucho 1 MiB.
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
        // Lo escrito gasta de `grandes` como `Grande` (armar y comprimir
        // cientos de `mods.toml` de 1 MiB tarda); si no quedan `MAX_EXTRA`,
        // va sin versión larga ni repeticiones.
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
        // Un jar ya va comprimido: los grandes se guardan tal cual (volver a
        // comprimir los de cada nivel en el padre tardaba segundos).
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

/// `generados`: los ids de los jars anidados que armó el objetivo y su nivel
/// (vacío con la entrada que se lee tal cual como zip: ahí no se sabe cuáles
/// son anidados). Devuelve el nivel más hondo de los mods anidados que salen.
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

/// Con `FUZZ_JAR_NIVELES` en el entorno, cada entrada escribe en stderr
/// `niveles: salen N de M` (solo las armadas: el nivel más hondo de los mods
/// anidados que salen y el de los jars que armó) y `formatos: …` (los de los
/// mods que salen): para ver si el corpus llega al borde de `MAX_NESTING` y
/// pasa por los cuatro formatos.
static NIVELES: LazyLock<bool> = LazyLock::new(|| std::env::var_os("FUZZ_JAR_NIVELES").is_some());

/// Escribe en stderr los formatos de los mods que salen (ver [`NIVELES`]).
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
