//! Properties of the limits when reading jars: repeated nested ones are opened only
//! once, at most 256 per jar are opened, the work does not depend on how many times a
//! name is repeated (#46), a metadata file that exceeds 1 MiB uncompressed is ignored
//! (#46), what is read from nested ones (bytes and text) has a limit even if the read
//! fails, the central directory records that they declare do too, and what comes out
//! of a jar has a limit even if its metadata is copied into each mod.

use std::io::{Cursor, Read, Write};

use proptest::prelude::*;
use serde_json::json;

use super::tests::jar;
use super::*;
use crate::proptest_util::config;

/// An uncompressed zip: nested jars do not need compression and this way building
/// hundreds of them per case does not dominate the test time.
fn jar_sin_comprimir(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn fabric_jar(meta: serde_json::Value) -> Vec<u8> {
    jar_sin_comprimir(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

// The per-jar and per-file limits are fixed here with their value: if the product
// changes them, these tests have to say so (it is a product decision, not a detail).
// The totals in bytes follow the code.
/// Levels of jars inside jars that are read below the main one.
const NIVELES: usize = 3;
/// Nested jars that are opened at most per jar.
const ANIDADOS: usize = 256;
/// Uncompressed bytes that are read at most from a metadata file.
const ENTRADA: u64 = 1 << 20;
/// Metadata bytes that are read at most in total from the nested jars.
const TEXTO_ANIDADOS: usize = super::MAX_NESTED_TEXT as usize;
/// Bytes that the mods coming out of a jar occupy at most.
const SALIDA: usize = super::MAX_OUTPUT_BYTES as usize;

fn leer(file: &str, bytes: Vec<u8>) -> JarMeta {
    read_archive(Cursor::new(bytes), file, true)
}

/// The mods of a jar that was read, or a failure if it was not a zip.
fn mods_de(j: &JarMeta) -> &[ModMeta] {
    match j {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { error, .. } => panic!("jar roto: {error}"),
    }
}

/// What the jar's main mod says it covers, sorted.
fn cubre(j: &JarMeta) -> Vec<(String, String)> {
    let mut v = mods_de(j)[0].provides.clone();
    v.sort();
    v
}

/// A fabric jar with the same id and the given list of nested jars.
fn con_anidados(id: &str, rutas: &[String], extra: &[(String, Vec<u8>)]) -> Vec<u8> {
    let meta = json!({
        "id": id, "version": "1",
        "jars": rutas.iter().map(|r| json!({"file": r})).collect::<Vec<_>>(),
    })
    .to_string();
    let mut entries: Vec<(&str, &[u8])> = vec![("fabric.mod.json", meta.as_bytes())];
    entries.extend(extra.iter().map(|(n, b)| (n.as_str(), b.as_slice())));
    jar_sin_comprimir(&entries)
}

/// What is behind a nested jar name.
#[derive(Debug, Clone, Copy)]
enum Anidado {
    Valido,
    NoEsZip,
    NoExiste,
}

proptest! {
    #![proptest_config(config(48))]

    /// A repeated name (and in any order) counts as one: what the jar covers has no
    /// duplicates and depends only on which names there are, not on how many times or in
    /// what order. Nested ones that do not exist or are not zips are simply skipped. It
    /// holds for Fabric's list and for JarJar's.
    #[test]
    fn los_anidados_repetidos_se_abren_una_vez(
        pool in prop::collection::vec(
            prop_oneof![
                3 => Just(Anidado::Valido),
                1 => Just(Anidado::NoEsZip),
                1 => Just(Anidado::NoExiste),
            ],
            1..6,
        ),
        lista in prop::collection::vec(0usize..6, 1..400),
        jarjar in any::<bool>(),
    ) {
        let ruta = |i: usize| format!("META-INF/jars/p{i}.jar");
        let lista: Vec<usize> = lista.into_iter().map(|i| i % pool.len()).collect();
        let mut extra: Vec<(String, Vec<u8>)> = Vec::new();
        for (i, a) in pool.iter().enumerate() {
            match a {
                Anidado::Valido => extra.push((
                    ruta(i),
                    fabric_jar(json!({"id": format!("hoja{i}"), "version": "1.0"})),
                )),
                Anidado::NoEsZip => extra.push((ruta(i), b"no soy un zip".to_vec())),
                Anidado::NoExiste => {}
            }
        }
        let construir = |lista: &[usize]| {
            let rutas: Vec<String> = lista.iter().map(|&i| ruta(i)).collect();
            if jarjar {
                let toml = "[[mods]]\nmodId=\"fuera\"\nversion=\"1\"\n";
                let meta = json!({"jars": rutas.iter().map(|r| json!({"path": r})).collect::<Vec<_>>()})
                    .to_string();
                let mut entries: Vec<(&str, &[u8])> = vec![
                    ("META-INF/mods.toml", toml.as_bytes()),
                    ("META-INF/jarjar/metadata.json", meta.as_bytes()),
                ];
                entries.extend(extra.iter().map(|(n, b)| (n.as_str(), b.as_slice())));
                jar_sin_comprimir(&entries)
            } else {
                con_anidados("fuera", &rutas, &extra)
            }
        };
        let con_repetidos = cubre(&leer("fuera.jar", construir(&lista)));

        let mut distintos = lista.clone();
        distintos.sort();
        distintos.dedup();
        let una_vez = cubre(&leer("fuera.jar", construir(&distintos)));
        prop_assert_eq!(&con_repetidos, &una_vez);

        let esperado: Vec<(String, String)> = distintos
            .iter()
            .filter(|&&i| matches!(pool[i], Anidado::Valido))
            .map(|i| (format!("hoja{i}"), "1.0".to_owned()))
            .collect();
        prop_assert_eq!(con_repetidos, esperado);
    }

    /// A hostile jar that lists the same nested one hundreds of times at each level is
    /// read in a short time and covers each level only once, up to 3 levels.
    #[test]
    fn una_cadena_con_repeticiones_termina(
        repeticiones in prop::collection::vec(1usize..400, 1..6),
    ) {
        let mut nivel = fabric_jar(json!({"id": "hoja", "version": "1.0"}));
        let mut ids = vec!["hoja".to_owned()];
        for (i, &r) in repeticiones.iter().enumerate() {
            let id = format!("nivel{i}");
            nivel = con_anidados(
                &id,
                &vec!["META-INF/jars/x.jar".to_owned(); r],
                &[("META-INF/jars/x.jar".to_owned(), nivel)],
            );
            ids.push(id);
        }
        // `ids` goes from bottom to top: the last one is the main one; it has `NIVELES`
        // levels of nested ones below it.
        ids.pop();
        ids.reverse();
        ids.truncate(NIVELES);
        let mut esperado: Vec<(String, String)> = ids
            .into_iter()
            .map(|id| {
                let version = if id == "hoja" { "1.0" } else { "1" };
                (id, version.to_owned())
            })
            .collect();
        esperado.sort();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(leer("hostil.jar", nivel)).unwrap());
        let j = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("read_archive no terminó en 10 s");
        prop_assert_eq!(cubre(&j), esperado);
    }

    /// At most 256 nested ones are opened per jar, however the levels count: `a` distinct
    /// leaves plus an intermediate jar with `b` leaves of its own.
    #[test]
    fn se_abren_como_mucho_max_nested_jars(a in 0usize..400, b in 0usize..400) {
        let hoja = |i: usize| (format!("META-INF/jars/h{i:04}.jar"), fabric_jar(json!({"id": format!("h{i}"), "version": "1"})));
        let hojas_b: Vec<(String, Vec<u8>)> = (0..b).map(hoja).collect();
        let rutas_b: Vec<String> = hojas_b.iter().map(|(n, _)| n.clone()).collect();
        let intermedio = con_anidados("medio", &rutas_b, &hojas_b);

        let mut extra: Vec<(String, Vec<u8>)> = (0..a).map(hoja).collect();
        // The intermediate one is opened last (the names are sorted).
        extra.push(("META-INF/jars/zz.jar".to_owned(), intermedio));
        let rutas: Vec<String> = extra.iter().map(|(n, _)| n.clone()).collect();
        let j = leer("fuera.jar", con_anidados("fuera", &rutas, &extra));

        let provistos = mods_de(&j)[0].provides.len();
        prop_assert_eq!(provistos, (a + 1 + b).min(ANIDADOS));
    }
}

/// Hundreds of nested ones with metadata of almost 1 MiB are not parsed whole: the
/// text read from them has a total limit, and not 256 jars × 6 files × 1 MiB (a 1 MB
/// jar took more than 40 s to read, found with cargo-fuzz). The filler goes in a key
/// that is not used, so it does not spend any of the output limit: only the text limit
/// stops it.
#[test]
fn el_texto_de_los_anidados_tiene_tope_total() {
    const GRANDE: usize = 512 << 10;
    let hojas: Vec<(String, Vec<u8>)> = (0..64)
        .map(|i| {
            let meta =
                json!({"id": format!("h{i}"), "version": "1", "relleno": "x".repeat(GRANDE)});
            (format!("META-INF/jars/h{i:03}.jar"), fabric_jar(meta))
        })
        .collect();
    let rutas: Vec<String> = hojas.iter().map(|(n, _)| n.clone()).collect();
    let j = leer("fuera.jar", con_anidados("fuera", &rutas, &hojas));

    let leidos = cubre(&j).len();
    assert!(
        leidos <= TEXTO_ANIDADOS / GRANDE,
        "se leyeron {leidos} anidados de {GRANDE} bytes de metadatos"
    );
    // The limit does not leave reasonable content unread.
    assert!(
        leidos >= TEXTO_ANIDADOS / GRANDE / 2,
        "solo {leidos} anidados"
    );
}

/// Nested metadata over 1 MiB is rejected, but decompressing enough to find that out
/// also spends from the total limit: after 16 rejections nothing more is read from the
/// nested ones (without this, 256 nested ones with files of 1 MiB + 1 decompressed
/// more than 1 GiB even though the limit is 16 MiB; found with cargo-fuzz).
#[test]
fn los_metadatos_rechazados_de_los_anidados_gastan_del_tope() {
    let enorme = json!({"id": "enorme", "version": "1", "name": "x".repeat(ENTRADA as usize)});
    let enorme = jar(&[("fabric.mod.json", enorme.to_string().as_bytes())]);
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));

    // In name order: one healthy, 20 that are rejected and another healthy one.
    let mut hojas: Vec<(String, Vec<u8>)> = vec![("META-INF/jars/a.jar".into(), sano("primero"))];
    for i in 0..20 {
        hojas.push((format!("META-INF/jars/b{i:02}.jar"), enorme.clone()));
    }
    hojas.push(("META-INF/jars/z.jar".into(), sano("ultimo")));
    let rutas: Vec<String> = hojas.iter().map(|(n, _)| n.clone()).collect();
    let j = leer("fuera.jar", con_anidados("fuera", &rutas, &hojas));

    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Breaks the CRC of all the entries of a zip (in the local header and in the central
/// directory) without touching the data.
fn con_crc_roto(mut zip: Vec<u8>, entradas: usize) -> Vec<u8> {
    let mut rotos = 0;
    for i in 0..zip.len().saturating_sub(20) {
        // The CRC is 14 bytes from the start of the local header and 16 from the central one.
        let desplazamiento = match &zip[i..i + 4] {
            b"PK\x03\x04" => 14,
            b"PK\x01\x02" => 16,
            _ => continue,
        };
        for b in &mut zip[i + desplazamiento..i + desplazamiento + 4] {
            *b ^= 0xff;
        }
        rotos += 1;
    }
    assert_eq!(rotos, entradas * 2, "no se pudo romper el CRC");
    zip
}

/// A metadata file of exactly 1 MiB with a broken CRC is decompressed whole and fails
/// at the end: what was decompressed spends from the limit just as if it were rejected
/// (without this, 256 nested ones with 6 such files decompressed 1.5 GiB without
/// spending anything from the limit; found in the fuzz review).
#[test]
fn los_metadatos_con_crc_roto_de_los_anidados_gastan_del_tope() {
    let justo = vec![b' '; ENTRADA as usize];
    let roto = con_crc_roto(jar(&[("fabric.mod.json", &justo)]), 1);
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));

    // In name order: one healthy, 20 with a broken CRC and another healthy one.
    let mut hojas: Vec<(String, Vec<u8>)> = vec![("META-INF/jars/a.jar".into(), sano("primero"))];
    for i in 0..20 {
        hojas.push((format!("META-INF/jars/b{i:02}.jar"), roto.clone()));
    }
    hojas.push(("META-INF/jars/z.jar".into(), sano("ultimo")));
    let rutas: Vec<String> = hojas.iter().map(|(n, _)| n.clone()).collect();
    let j = leer("fuera.jar", con_anidados("fuera", &rutas, &hojas));

    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// A jar with a healthy nested one (`a.jar`), `n` names (`b00.jar`…) that point to the
/// same `tam` bytes of zeros, with a broken CRC if `roto`, and another healthy one at
/// the end (`z.jar`). The zeros are stored once: the zip crate does not check that the
/// local header name matches the central directory one, so a jar of a few compressed KB
/// can repeat a huge nested one.
fn con_anidados_compartidos(n: usize, tam: u64, roto: bool) -> Vec<u8> {
    let b = |i: usize| format!("META-INF/jars/b{i:02}.jar");
    let mut rutas = vec![
        "META-INF/jars/a.jar".to_owned(),
        "META-INF/jars/z.jar".to_owned(),
    ];
    rutas.extend((0..n).map(b));
    let meta = json!({
        "id": "fuera", "version": "1",
        "jars": rutas.iter().map(|r| json!({"file": r})).collect::<Vec<_>>(),
    });
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (nombre, datos) in [
        ("fabric.mod.json", meta.to_string().into_bytes()),
        (&rutas[0], sano("primero")),
        (&rutas[1], sano("ultimo")),
    ] {
        w.start_file(nombre, opts).unwrap();
        w.write_all(&datos).unwrap();
    }
    w.start_file(b(0), opts).unwrap();
    std::io::copy(&mut std::io::repeat(0).take(tam), &mut w).unwrap();
    for i in 1..n {
        w.shallow_copy_file(&b(0), &b(i)).unwrap();
    }
    let mut zip = w.finish().unwrap().into_inner();
    if roto {
        let inicio = {
            let mut a = zip::ZipArchive::new(Cursor::new(&zip)).unwrap();
            let i = a.index_for_name(&b(0)).unwrap();
            a.by_index_raw(i).unwrap().data_start().unwrap() as usize
        };
        zip[inicio] = 1;
    }
    zip
}

/// A nested one that does not fit in what remains of the nested bytes limit is
/// rejected, but what was decompressed to find out spends from the limit: after it
/// nothing more is opened (without this, 256 names pointing to 200 MiB of zeros
/// decompressed about 14 GiB in a 230 KB jar; found in the fuzz review).
#[test]
fn los_anidados_rechazados_gastan_del_tope_de_bytes() {
    // The first fits and spends half; the second no longer fits.
    let j = leer(
        "fuera.jar",
        con_anidados_compartidos(3, super::MAX_NESTED_BYTES / 2 + 1, false),
    );
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// A nested one with a broken CRC is decompressed whole and fails at the end: it
/// spends from the nested bytes limit just as if it were read correctly (without this,
/// 256 names pointing to 128 MiB with a broken CRC decompressed 32 GiB; found in the
/// fuzz review).
#[test]
fn los_anidados_con_crc_roto_gastan_del_tope_de_bytes() {
    // The first four exhaust the limit; the fifth is no longer read.
    let j = leer(
        "fuera.jar",
        con_anidados_compartidos(5, super::MAX_NESTED_BYTES / 4, true),
    );
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// A zip with a single empty file (`a`) and `n` central directory records that point to
/// it, in zip64 if `zip64` (otherwise, `n` fits in 16 bits). The zip crate stores each
/// record before removing the duplicates.
fn con_registros_repetidos(n: u64, zip64: bool) -> Vec<u8> {
    let mut z = Vec::new();
    // Local header: signature, version, flags, method, time, date, CRC, sizes, length of
    // the name and of the extra.
    z.extend(b"PK\x03\x04\x14\0\0\0\0\0\0\0\x21\0");
    z.extend([0; 12]);
    z.extend(b"\x01\0\0\0a");
    let inicio = z.len() as u64;
    for _ in 0..n {
        z.extend(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\x21\0");
        z.extend([0; 12]);
        z.extend(b"\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0a");
    }
    let tam = z.len() as u64 - inicio;
    let fin64 = z.len() as u64;
    let (n16, tam32, inicio32) = if zip64 {
        z.extend(b"PK\x06\x06");
        z.extend(44u64.to_le_bytes());
        z.extend(b"\x2d\0\x2d\0\0\0\0\0\0\0\0\0");
        for v in [n, n, tam, inicio] {
            z.extend(v.to_le_bytes());
        }
        z.extend(b"PK\x06\x07\0\0\0\0");
        z.extend(fin64.to_le_bytes());
        z.extend(1u32.to_le_bytes());
        (u16::MAX, u32::MAX, u32::MAX)
    } else {
        (n as u16, tam as u32, inicio as u32)
    };
    z.extend(b"PK\x05\x06\0\0\0\0");
    z.extend(n16.to_le_bytes());
    z.extend(n16.to_le_bytes());
    z.extend(tam32.to_le_bytes());
    z.extend(inicio32.to_le_bytes());
    z.extend([0, 0]);
    z
}

/// A jar with a healthy nested one (`a.jar`), the `malos` and another healthy one at
/// the end (`z.jar`).
fn con_anidados_malos(malos: &[Vec<u8>]) -> Vec<u8> {
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));
    let mut extra = vec![
        ("META-INF/jars/a.jar".to_owned(), sano("primero")),
        ("META-INF/jars/z.jar".to_owned(), sano("ultimo")),
    ];
    extra.extend(
        malos
            .iter()
            .enumerate()
            .map(|(i, b)| (format!("META-INF/jars/b{i:02}.jar"), b.clone())),
    );
    let rutas: Vec<String> = extra.iter().map(|(n, _)| n.clone()).collect();
    con_anidados("fuera", &rutas, &extra)
}

#[test]
fn el_zip_de_prueba_con_registros_repetidos_se_abre() {
    for zip64 in [false, true] {
        let a = zip::ZipArchive::new(Cursor::new(con_registros_repetidos(3, zip64))).unwrap();
        assert_eq!(a.len(), 1, "zip64: {zip64}");
    }
}

/// A nested one of a few compressed KB can declare millions of repeated records in
/// zip64, and the zip crate stores them all before removing the duplicates (more than
/// 1 GiB with a 2.3 KB jar; found in the fuzz review). If the records do not fit in
/// the limit, the nested one is not opened and from there nothing more is opened.
#[test]
fn los_registros_de_un_anidado_tienen_tope() {
    let malo = con_registros_repetidos(super::MAX_NESTED_ENTRIES + 1, true);
    let j = leer("fuera.jar", con_anidados_malos(&[malo]));
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// The record limit applies to all the jar's nested ones: each fits in zip32, but
/// together they exhaust it and the last healthy one is no longer read.
#[test]
fn los_registros_de_los_anidados_tienen_tope_total() {
    let n = u64::from(u16::MAX);
    let malos =
        vec![con_registros_repetidos(n, false); (super::MAX_NESTED_ENTRIES / n + 1) as usize];
    let j = leer("fuera.jar", con_anidados_malos(&malos));
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// A zip of `registros` empty entries with the last central directory record broken
/// and `fines` consecutive zip32 end-of-directory records that all point to it: none
/// works, so the zip crate tries one after another.
fn con_fines_repetidos(registros: usize, fines: usize) -> Vec<u8> {
    let nombres: Vec<String> = (0..registros).map(|i| format!("c/{i:04}")).collect();
    let entradas: Vec<(&str, &[u8])> = nombres.iter().map(|n| (n.as_str(), &b""[..])).collect();
    let mut z = jar_sin_comprimir(&entradas);
    let fin = z.split_off(z.len() - 22);
    assert_eq!(
        &fin[..4],
        b"PK\x05\x06",
        "el zip de prueba lleva comentario"
    );
    let ultimo = memchr::memmem::rfind(&z, b"PK\x01\x02").unwrap();
    z[ultimo] = b'X';
    for _ in 0..fines {
        z.extend(&fin);
    }
    z
}

/// Reads `bytes` on another thread and fails if it takes longer than `tope`.
fn leer_con_tope(bytes: Vec<u8>, tope: std::time::Duration) -> (JarMeta, std::time::Duration) {
    let (tx, rx) = std::sync::mpsc::channel();
    let inicio = std::time::Instant::now();
    std::thread::spawn(move || tx.send(leer("hostil.jar", bytes)).unwrap());
    let j = rx
        .recv_timeout(tope)
        .unwrap_or_else(|_| panic!("read_archive no terminó en {tope:?}"));
    (j, inicio.elapsed())
}

/// With R records and K end-of-directory records that fail, zip 9.0.1 read the whole
/// directory again for each end: R×K records (2000×2000 took seconds). Reading the jar
/// does not depend on K and gives a broken jar.
#[test]
fn muchos_fines_de_directorio_no_releen_el_directorio() {
    let (j, t) = leer_con_tope(
        con_fines_repetidos(2000, 2000),
        std::time::Duration::from_secs(1),
    );
    eprintln!("exterior: {t:?}");
    assert!(matches!(j, JarMeta::Corrupt { .. }), "{j:?}");
}

/// The same with the hostile jar nested in a healthy one: it is skipped and the other
/// nested ones are read.
#[test]
fn muchos_fines_de_directorio_en_un_anidado_no_releen_el_directorio() {
    let malo = con_fines_repetidos(2000, 2000);
    assert!(registros_declarados(&malo) <= super::MAX_NESTED_ENTRIES);
    let (j, t) = leer_con_tope(
        con_anidados_malos(&[malo]),
        std::time::Duration::from_secs(1),
    );
    eprintln!("anidado: {t:?}");
    assert_eq!(
        cubre(&j),
        vec![
            ("primero".to_owned(), "1".to_owned()),
            ("ultimo".to_owned(), "1".to_owned()),
        ]
    );
}

/// A comment full of false end marks, all of them an empty zip: they are gone through once, not
/// once for each one, and the mod is found.
#[test]
fn a_comment_full_of_false_end_marks_is_read_once() {
    let mut comment = b"PK\x05\x06".to_vec();
    comment.resize(22, 0);
    let mut comment = comment.repeat(usize::from(u16::MAX) / 22);
    // The last one does not close the file.
    comment.push(0);
    let meta = json!({"id": "real", "version": "1"}).to_string();
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("fabric.mod.json", opts).unwrap();
    w.write_all(meta.as_bytes()).unwrap();
    w.set_raw_comment(comment.into()).unwrap();
    let bytes = w.finish().unwrap().into_inner();
    let (j, t) = leer_con_tope(bytes, std::time::Duration::from_secs(1));
    eprintln!("false marks: {t:?}");
    assert_eq!(mods_de(&j)[0].id, "real");
}

/// Which metadata file is filled past the limit.
#[derive(Debug, Clone, Copy)]
enum Archivo {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    /// The manifest gives the version of a Forge mod (`${file.jarVersion}`).
    Manifiesto,
}

fn archivo() -> impl Strategy<Value = Archivo> {
    prop_oneof![
        Just(Archivo::Fabric),
        Just(Archivo::Quilt),
        Just(Archivo::Forge),
        Just(Archivo::NeoForge),
        Just(Archivo::Manifiesto),
    ]
}

/// Uncompressed sizes: the edges of the limit and any up to 4 MiB.
fn tamano() -> impl Strategy<Value = u64> {
    let tope = ENTRADA;
    prop_oneof![Just(tope - 1), Just(tope), Just(tope + 1), 0..4 * tope,]
}

proptest! {
    #![proptest_config(config(24))]

    /// The metadata is read if, uncompressed, it fits in 1 MiB and is ignored if not,
    /// whatever the file (including the manifest) and however compressed the entry is
    /// (filler of spaces: a zip bomb).
    #[test]
    fn un_metadato_solo_se_lee_si_cabe_en_el_tope(archivo in archivo(), tam in tamano()) {
        let (nombre, base) = match archivo {
            Archivo::Fabric => ("fabric.mod.json", json!({"id": "gordo", "version": "1.0"}).to_string()),
            Archivo::Quilt => ("quilt.mod.json", json!({"quilt_loader": {"id": "gordo", "version": "1.0"}}).to_string()),
            Archivo::Forge => ("META-INF/mods.toml", "[[mods]]\nmodId=\"gordo\"\nversion=\"1.0\"\n".to_owned()),
            Archivo::NeoForge => ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId=\"gordo\"\nversion=\"1.0\"\n".to_owned()),
            Archivo::Manifiesto => ("META-INF/MANIFEST.MF", "Implementation-Version: 3.4.5\n".to_owned()),
        };
        // A size smaller than the minimum content cannot be built.
        let tam = tam.max(base.len() as u64) as usize;
        let relleno = " ".repeat(tam - base.len());
        let grande = format!("{base}{relleno}");
        prop_assert_eq!(grande.len(), tam);
        let cabe = tam as u64 <= ENTRADA;

        let toml_manifiesto = "[[mods]]\nmodId=\"gordo\"\nversion=\"${file.jarVersion}\"\n";
        let j = if matches!(archivo, Archivo::Manifiesto) {
            leer("gordo.jar", jar(&[
                ("META-INF/mods.toml", toml_manifiesto.as_bytes()),
                (nombre, grande.as_bytes()),
            ]))
        } else {
            leer("gordo.jar", jar(&[(nombre, grande.as_bytes())]))
        };
        let mods = mods_de(&j);
        match archivo {
            // Without a readable manifest the mod is still there, with no version.
            Archivo::Manifiesto => {
                prop_assert_eq!(mods.len(), 1);
                prop_assert_eq!(mods[0].version.as_str(), if cabe { "3.4.5" } else { "" });
            }
            _ => prop_assert_eq!(mods.len(), usize::from(cabe)),
        }
    }
}

// --- what comes out of a jar -----------------------------------------------------------

/// Bytes of text and rules of all the mods in a jar: ids, versions, names, `provides`
/// and rules.
fn salida(j: &JarMeta) -> (usize, usize) {
    let mut texto = 0;
    let mut reglas = 0;
    for m in mods_de(j)
        .iter()
        .flat_map(|m| std::iter::once(m).chain(&m.nested))
    {
        texto += m.id.len() + m.version.len() + m.name.as_ref().map_or(0, String::len);
        texto += m
            .provides
            .iter()
            .map(|(a, b)| a.len() + b.len())
            .sum::<usize>();
        for r in m.depends.iter().chain(&m.breaks).chain(&m.conflicts) {
            reglas += 1;
            texto += r.id.len() + r.versions.iter().map(String::len).sum::<usize>();
        }
    }
    (texto, reglas)
}

/// The output fits in the limit: the text, and the rules even if empty (each takes up
/// memory all the same).
fn cabe_en_el_tope(j: &JarMeta) -> Result<(), TestCaseError> {
    let (texto, reglas) = salida(j);
    prop_assert!(texto <= SALIDA, "{texto} bytes de texto (tope {SALIDA})");
    let por_regla = std::mem::size_of::<Rule>();
    prop_assert!(
        reglas * por_regla <= SALIDA,
        "{reglas} reglas de {por_regla} bytes (tope {SALIDA})"
    );
    Ok(())
}

/// A `MANIFEST.MF` whose `Implementation-Version` fills it up to 1 MiB.
fn manifiesto_de(version_len: usize) -> String {
    format!(
        "Manifest-Version: 1.0\nImplementation-Version: {}\n",
        "9".repeat(version_len)
    )
}

/// A `mods.toml` with `n` mods of ids `ids(i)` and version `version`, and `deps`
/// dependencies of the id `a`.
fn mods_toml(n: usize, ids: impl Fn(usize) -> String, version: &str, deps: usize) -> String {
    let mut t = String::new();
    for i in 0..n {
        t += &format!("[[mods]]\nmodId=\"{}\"\nversion=\"{version}\"\n", ids(i));
    }
    for i in 0..deps {
        t +=
            &format!("[[dependencies.a]]\nmodId=\"d{i}\"\nmandatory=true\nversionRange=\"[1,)\"\n");
    }
    t
}

/// 1500 `[[mods]]` with `${file.jarVersion}` and a 1 MiB manifest: each mod copied the
/// version, 1.5 GiB of output from a 5 KB jar (OOM in fuzz_jar, found in the fuzz
/// review). The output fits in the limit and the first mods keep the whole version.
#[test]
fn la_version_del_jar_en_cada_mod_tiene_tope() {
    let largo = ENTRADA as usize - 64;
    let manifiesto = manifiesto_de(largo);
    assert!(manifiesto.len() as u64 <= ENTRADA);
    let toml = mods_toml(1500, |i| format!("m{i}"), "${file.jarVersion}", 0);
    let j = leer(
        "version.jar",
        jar(&[
            ("META-INF/MANIFEST.MF", manifiesto.as_bytes()),
            ("META-INF/mods.toml", toml.as_bytes()),
        ]),
    );
    cabe_en_el_tope(&j).unwrap();
    let mods = mods_de(&j);
    assert!(
        mods.len() >= SALIDA / ENTRADA as usize / 2,
        "solo {} mods",
        mods.len()
    );
    assert_eq!(mods[0].id, "m0");
    assert_eq!(mods[0].version.len(), largo);
}

/// 8000 `[[mods]]` with the same `modId` and 8000 `[[dependencies]]` of that id: each
/// mod copied all of them, 64 million rules from a 2 KB jar (OOM in fuzz_jar, found in
/// the fuzz review). The rules fit in the limit and the first mod has its own.
#[test]
fn las_dependencias_de_un_id_repetido_tienen_tope() {
    let toml = mods_toml(8000, |_| "a".into(), "1", 8000);
    let j = leer("deps.jar", jar(&[("META-INF/mods.toml", toml.as_bytes())]));
    cabe_en_el_tope(&j).unwrap();
    let mods = mods_de(&j);
    assert_eq!(mods[0].id, "a");
    assert_eq!(mods[0].depends.len(), 8000);
}

/// Fabric and Quilt copy the mod's version into each `provides` without its own
/// version: a 1 MiB version with thousands of `provides` also has a limit.
#[test]
fn la_version_en_cada_provides_tiene_tope() {
    let version = "9".repeat(ENTRADA as usize / 2);
    let provides: Vec<String> = (0..20_000).map(|i| format!("p{i}")).collect();
    let fabric = json!({"id": "f", "version": version, "provides": provides});
    let quilt = json!({"quilt_loader": {"id": "q", "version": version, "provides": provides}});
    for (nombre, meta) in [("fabric.mod.json", fabric), ("quilt.mod.json", quilt)] {
        let j = leer(
            "provides.jar",
            jar(&[(nombre, meta.to_string().as_bytes())]),
        );
        cabe_en_el_tope(&j).unwrap();
        assert_eq!(mods_de(&j)[0].version, version, "{nombre}");
    }
}

/// A jar for several loaders gives each format a copy of what it carries, also in each of the
/// levels: the copies fit in the limit too.
#[test]
fn what_each_format_carries_has_a_limit() {
    let version = "9".repeat(ENTRADA as usize / 2);
    let provides: Vec<String> = (0..20_000).map(|i| format!("p{i}")).collect();
    let leaf = json!({"id": "f", "version": version, "provides": provides});
    let mut inner = jar(&[("fabric.mod.json", leaf.to_string().as_bytes())]);
    for _ in 0..MAX_NESTING {
        let fabric = json!({"id": "c", "version": "1", "jars": [{"file": "n.jar"}]});
        let quilt = json!({"quilt_loader": {"id": "c", "version": "1", "jars": ["n.jar"]}});
        let toml = "[[mods]]\nmodId=\"c\"\nversion=\"1\"\n";
        inner = jar(&[
            ("fabric.mod.json", fabric.to_string().as_bytes()),
            ("quilt.mod.json", quilt.to_string().as_bytes()),
            ("META-INF/mods.toml", toml.as_bytes()),
            ("META-INF/neoforge.mods.toml", toml.as_bytes()),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars": [{"path": "n.jar"}]}"#,
            ),
            ("n.jar", &inner),
        ]);
    }
    cabe_en_el_tope(&leer("copies.jar", inner)).unwrap();
}

proptest! {
    #![proptest_config(config(16))]

    /// Whatever the number of `[[mods]]`, how many repeat the id, how many take the
    /// manifest's version and how many dependencies there are, what comes out of the jar
    /// fits in the limit and the first mod is still there.
    #[test]
    fn lo_que_sale_de_un_mods_toml_tiene_tope(
        n in 1usize..3000,
        ids_distintos in 1usize..50,
        del_jar in any::<bool>(),
        version_len in prop_oneof![Just(0usize), 1usize..64, Just(ENTRADA as usize - 64)],
        deps in 0usize..3000,
    ) {
        let manifiesto = manifiesto_de(version_len);
        let version = if del_jar { "${file.jarVersion}" } else { "1.0" };
        let toml = mods_toml(n, |i| if i % ids_distintos == 0 { "a".into() } else { format!("m{}", i % ids_distintos) }, version, deps);
        let j = leer(
            "prop.jar",
            jar(&[
                ("META-INF/MANIFEST.MF", manifiesto.as_bytes()),
                ("META-INF/mods.toml", toml.as_bytes()),
            ]),
        );
        cabe_en_el_tope(&j)?;
        let mods = mods_de(&j);
        prop_assert_eq!(mods[0].id.as_str(), "a");
        prop_assert_eq!(mods[0].depends.len(), deps);
    }
}
