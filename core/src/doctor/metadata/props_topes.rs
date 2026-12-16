//! Propiedades de los topes al leer jars: los anidados repetidos se abren una
//! sola vez, se abren como mucho 256 por jar, el trabajo no
//! depende de cuántas veces se repita un nombre (#46), un archivo de
//! metadatos que pasa de 1 MiB descomprimido se ignora (#46), lo que se lee
//! de los anidados (bytes y texto) tiene tope aunque la lectura falle, los
//! registros del directorio central que declaran también, y lo que sale de un
//! jar tiene un tope aunque sus metadatos se copien en cada mod.

use std::io::{Cursor, Read, Write};

use proptest::prelude::*;
use serde_json::json;

use super::tests::jar;
use super::*;
use crate::proptest_util::config;

/// Un zip sin comprimir: los jars anidados no necesitan compresión y así
/// construir cientos de ellos por caso no domina el tiempo del test.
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

// Los topes por jar y por archivo se fijan aquí con su valor: si el producto
// los cambia, estos tests tienen que decirlo (es una decisión de producto, no
// un detalle). Los totales en bytes siguen al código.
/// Niveles de jars dentro de jars que se leen por debajo del principal.
const NIVELES: usize = 3;
/// Jars anidados que se abren como mucho por jar.
const ANIDADOS: usize = 256;
/// Bytes sin comprimir que se leen como mucho de un archivo de metadatos.
const ENTRADA: u64 = 1 << 20;
/// Bytes de metadatos que se leen como mucho en total de los jars anidados.
const TEXTO_ANIDADOS: usize = super::MAX_NESTED_TEXT as usize;
/// Bytes que ocupan como mucho los mods que salen de un jar.
const SALIDA: usize = super::MAX_OUTPUT_BYTES as usize;

fn leer(file: &str, bytes: Vec<u8>) -> JarMeta {
    read_archive(Cursor::new(bytes), file, true)
}

/// Los mods de un jar leído, o fallo si no era un zip.
fn mods_de(j: &JarMeta) -> &[ModMeta] {
    match j {
        JarMeta::Mods { mods, .. } => mods,
        JarMeta::Corrupt { error, .. } => panic!("jar roto: {error}"),
    }
}

/// Lo que el mod principal del jar dice que cubre, ordenado.
fn cubre(j: &JarMeta) -> Vec<(String, String)> {
    let mut v = mods_de(j)[0].provides.clone();
    v.sort();
    v
}

/// Un jar fabric con el mismo id y la lista de jars anidados dada.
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

/// Qué hay detrás de un nombre de jar anidado.
#[derive(Debug, Clone, Copy)]
enum Anidado {
    Valido,
    NoEsZip,
    NoExiste,
}

proptest! {
    #![proptest_config(config(48))]

    /// Un nombre repetido (y en cualquier orden) cuenta como uno: lo que cubre
    /// el jar no tiene duplicados y solo depende de qué nombres hay, no de
    /// cuántas veces ni en qué orden. Los anidados que no existen o no son
    /// zip se saltan sin más. Vale con la lista de Fabric y con la de JarJar.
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

    /// Un jar hostil que lista el mismo anidado cientos de veces en cada nivel
    /// se lee en poco tiempo y cubre cada nivel una sola vez, hasta
    /// 3 niveles.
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
        // `ids` va de abajo arriba: el último es el principal; le quedan
        // `NIVELES` niveles de anidados por debajo.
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

    /// Por jar se abren como mucho 256 anidados, cuenten como
    /// cuenten los niveles: `a` hojas distintas más un jar intermedio con `b`
    /// hojas propias.
    #[test]
    fn se_abren_como_mucho_max_nested_jars(a in 0usize..400, b in 0usize..400) {
        let hoja = |i: usize| (format!("META-INF/jars/h{i:04}.jar"), fabric_jar(json!({"id": format!("h{i}"), "version": "1"})));
        let hojas_b: Vec<(String, Vec<u8>)> = (0..b).map(hoja).collect();
        let rutas_b: Vec<String> = hojas_b.iter().map(|(n, _)| n.clone()).collect();
        let intermedio = con_anidados("medio", &rutas_b, &hojas_b);

        let mut extra: Vec<(String, Vec<u8>)> = (0..a).map(hoja).collect();
        // El intermedio se abre el último (los nombres se ordenan).
        extra.push(("META-INF/jars/zz.jar".to_owned(), intermedio));
        let rutas: Vec<String> = extra.iter().map(|(n, _)| n.clone()).collect();
        let j = leer("fuera.jar", con_anidados("fuera", &rutas, &extra));

        let provistos = mods_de(&j)[0].provides.len();
        prop_assert_eq!(provistos, (a + 1 + b).min(ANIDADOS));
    }
}

/// Cientos de anidados con metadatos casi de 1 MiB no se parsean enteros: el
/// texto que se lee de ellos tiene un tope total, y no 256 jars × 6 archivos ×
/// 1 MiB (un jar de 1 MB tardaba más de 40 s en leerse, hallado con cargo-fuzz).
/// El relleno va en una clave que no se usa, así que no gasta del tope de
/// salida: solo lo para el tope de texto.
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
    // El tope no deja sin leer lo razonable.
    assert!(
        leidos >= TEXTO_ANIDADOS / GRANDE / 2,
        "solo {leidos} anidados"
    );
}

/// Los metadatos de anidados que pasan de 1 MiB se rechazan, pero descomprimir
/// lo suficiente para saberlo también gasta del tope total: tras 16 rechazos
/// ya no se lee nada más de los anidados (sin esto, 256 anidados con
/// archivos de 1 MiB + 1 descomprimían más de 1 GiB aunque el tope sea
/// 16 MiB; hallado con cargo-fuzz).
#[test]
fn los_metadatos_rechazados_de_los_anidados_gastan_del_tope() {
    let enorme = json!({"id": "enorme", "version": "1", "name": "x".repeat(ENTRADA as usize)});
    let enorme = jar(&[("fabric.mod.json", enorme.to_string().as_bytes())]);
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));

    // Por orden de nombre: uno sano, 20 que se rechazan y otro sano.
    let mut hojas: Vec<(String, Vec<u8>)> = vec![("META-INF/jars/a.jar".into(), sano("primero"))];
    for i in 0..20 {
        hojas.push((format!("META-INF/jars/b{i:02}.jar"), enorme.clone()));
    }
    hojas.push(("META-INF/jars/z.jar".into(), sano("ultimo")));
    let rutas: Vec<String> = hojas.iter().map(|(n, _)| n.clone()).collect();
    let j = leer("fuera.jar", con_anidados("fuera", &rutas, &hojas));

    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Rompe el CRC de todas las entradas de un zip (en el encabezado local y en
/// el directorio central) sin tocar los datos.
fn con_crc_roto(mut zip: Vec<u8>, entradas: usize) -> Vec<u8> {
    let mut rotos = 0;
    for i in 0..zip.len().saturating_sub(20) {
        // El CRC está a 14 bytes del inicio del encabezado local y a 16 del
        // central.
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

/// Un metadato de justo 1 MiB con el CRC roto se descomprime entero y falla
/// al llegar al final: lo descomprimido gasta del tope igual que si se
/// rechazara (sin esto, 256 anidados con 6 archivos así descomprimían 1,5 GiB
/// sin gastar nada del tope; hallado en la revisión del fuzz).
#[test]
fn los_metadatos_con_crc_roto_de_los_anidados_gastan_del_tope() {
    let justo = vec![b' '; ENTRADA as usize];
    let roto = con_crc_roto(jar(&[("fabric.mod.json", &justo)]), 1);
    let sano = |id: &str| fabric_jar(json!({"id": id, "version": "1"}));

    // Por orden de nombre: uno sano, 20 con el CRC roto y otro sano.
    let mut hojas: Vec<(String, Vec<u8>)> = vec![("META-INF/jars/a.jar".into(), sano("primero"))];
    for i in 0..20 {
        hojas.push((format!("META-INF/jars/b{i:02}.jar"), roto.clone()));
    }
    hojas.push(("META-INF/jars/z.jar".into(), sano("ultimo")));
    let rutas: Vec<String> = hojas.iter().map(|(n, _)| n.clone()).collect();
    let j = leer("fuera.jar", con_anidados("fuera", &rutas, &hojas));

    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Un jar con un anidado sano (`a.jar`), `n` nombres (`b00.jar`…) que
/// apuntan a los mismos `tam` bytes de ceros, con el CRC roto si `roto`, y otro
/// sano al final (`z.jar`). Los ceros se guardan una vez: el crate zip no mira
/// que el nombre del encabezado local coincida con el del directorio central,
/// así que un jar de pocos KB comprimido puede repetir un anidado enorme.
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

/// Un anidado que no cabe en lo que queda del tope de bytes de los anidados
/// se rechaza, pero lo descomprimido para saberlo gasta del tope: tras él no
/// se abre nada más (sin esto, 256 nombres que apuntan a 200 MiB de ceros
/// descomprimían unos 14 GiB en un jar de 230 KB; hallado en la revisión del fuzz).
#[test]
fn los_anidados_rechazados_gastan_del_tope_de_bytes() {
    // El primero cabe y gasta la mitad; el segundo ya no cabe.
    let j = leer(
        "fuera.jar",
        con_anidados_compartidos(3, super::MAX_NESTED_BYTES / 2 + 1, false),
    );
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Un anidado con el CRC roto se descomprime entero y falla al final: gasta
/// del tope de bytes de los anidados igual que si se leyera bien (sin esto,
/// 256 nombres que apuntan a 128 MiB con el CRC roto descomprimían 32 GiB;
/// hallado en la revisión del fuzz).
#[test]
fn los_anidados_con_crc_roto_gastan_del_tope_de_bytes() {
    // Los cuatro primeros agotan el tope; el quinto ya no se lee.
    let j = leer(
        "fuera.jar",
        con_anidados_compartidos(5, super::MAX_NESTED_BYTES / 4, true),
    );
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Un zip con un solo archivo vacío (`a`) y `n` registros del directorio
/// central que apuntan a él, en zip64 si `zip64` (si no, `n` cabe en 16 bits).
/// El crate zip guarda cada registro antes de quitar los repetidos.
fn con_registros_repetidos(n: u64, zip64: bool) -> Vec<u8> {
    let mut z = Vec::new();
    // Encabezado local: firma, versión, flags, método, hora, fecha, CRC,
    // tamaños, largo del nombre y del extra.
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

/// Un jar con un anidado sano (`a.jar`), los `malos` y otro sano al final
/// (`z.jar`).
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

/// Un anidado de pocos KB comprimido puede declarar millones de registros
/// repetidos en zip64, y el crate zip los guarda todos antes de quitar los
/// repetidos (más de 1 GiB con un jar de 2,3 KB; hallado en la revisión del
/// fuzz). Si los registros no caben en el tope, el anidado no se abre y desde
/// ahí no se abre nada más.
#[test]
fn los_registros_de_un_anidado_tienen_tope() {
    let malo = con_registros_repetidos(super::MAX_NESTED_ENTRIES + 1, true);
    let j = leer("fuera.jar", con_anidados_malos(&[malo]));
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// El tope de registros es para todos los anidados del jar: cada uno cabe en
/// zip32, pero juntos lo agotan y el último sano ya no se lee.
#[test]
fn los_registros_de_los_anidados_tienen_tope_total() {
    let n = u64::from(u16::MAX);
    let malos =
        vec![con_registros_repetidos(n, false); (super::MAX_NESTED_ENTRIES / n + 1) as usize];
    let j = leer("fuera.jar", con_anidados_malos(&malos));
    assert_eq!(cubre(&j), vec![("primero".to_owned(), "1".to_owned())]);
}

/// Un zip de `registros` entradas vacías con el último registro del
/// directorio central roto y `fines` fines de directorio zip32 seguidos que
/// apuntan todos a él: ninguno sirve, así que el crate zip prueba uno tras
/// otro.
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

/// Lee `bytes` en otro hilo y falla si tarda más de `tope`.
fn leer_con_tope(bytes: Vec<u8>, tope: std::time::Duration) -> (JarMeta, std::time::Duration) {
    let (tx, rx) = std::sync::mpsc::channel();
    let inicio = std::time::Instant::now();
    std::thread::spawn(move || tx.send(leer("hostil.jar", bytes)).unwrap());
    let j = rx
        .recv_timeout(tope)
        .unwrap_or_else(|_| panic!("read_archive no terminó en {tope:?}"));
    (j, inicio.elapsed())
}

/// Con R registros y K fines de directorio que fallan, zip 9.0.1 volvía a
/// leer el directorio entero por cada fin: R×K registros (2000×2000 tardaba
/// segundos). Leer el jar no depende de K y da un jar roto.
#[test]
fn muchos_fines_de_directorio_no_releen_el_directorio() {
    let (j, t) = leer_con_tope(
        con_fines_repetidos(2000, 2000),
        std::time::Duration::from_secs(1),
    );
    eprintln!("exterior: {t:?}");
    assert!(matches!(j, JarMeta::Corrupt { .. }), "{j:?}");
}

/// Lo mismo con el jar hostil anidado en uno sano: se salta y los demás
/// anidados se leen.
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

/// Qué archivo de metadatos se llena hasta pasar el tope.
#[derive(Debug, Clone, Copy)]
enum Archivo {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    /// El manifiesto da la versión de un mod de Forge (`${file.jarVersion}`).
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

/// Tamaños sin descomprimir: los bordes del tope y cualquiera hasta 4 MiB.
fn tamano() -> impl Strategy<Value = u64> {
    let tope = ENTRADA;
    prop_oneof![Just(tope - 1), Just(tope), Just(tope + 1), 0..4 * tope,]
}

proptest! {
    #![proptest_config(config(24))]

    /// Los metadatos se leen si descomprimidos caben en 1 MiB y se
    /// ignoran si no, sea cual sea el archivo (incluido el manifiesto) y lo
    /// muy comprimida que esté la entrada (relleno de espacios: un zip bomb).
    #[test]
    fn un_metadato_solo_se_lee_si_cabe_en_el_tope(archivo in archivo(), tam in tamano()) {
        let (nombre, base) = match archivo {
            Archivo::Fabric => ("fabric.mod.json", json!({"id": "gordo", "version": "1.0"}).to_string()),
            Archivo::Quilt => ("quilt.mod.json", json!({"quilt_loader": {"id": "gordo", "version": "1.0"}}).to_string()),
            Archivo::Forge => ("META-INF/mods.toml", "[[mods]]\nmodId=\"gordo\"\nversion=\"1.0\"\n".to_owned()),
            Archivo::NeoForge => ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId=\"gordo\"\nversion=\"1.0\"\n".to_owned()),
            Archivo::Manifiesto => ("META-INF/MANIFEST.MF", "Implementation-Version: 3.4.5\n".to_owned()),
        };
        // Un tamaño menor que el contenido mínimo no se puede construir.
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
            // Sin manifiesto legible el mod sigue ahí, sin versión.
            Archivo::Manifiesto => {
                prop_assert_eq!(mods.len(), 1);
                prop_assert_eq!(mods[0].version.as_str(), if cabe { "3.4.5" } else { "" });
            }
            _ => prop_assert_eq!(mods.len(), usize::from(cabe)),
        }
    }
}

// --- lo que sale de un jar -----------------------------------------------------------

/// Bytes de texto y reglas de todos los mods de un jar: ids, versiones,
/// nombres, `provides` y reglas.
fn salida(j: &JarMeta) -> (usize, usize) {
    let mut texto = 0;
    let mut reglas = 0;
    for m in mods_de(j) {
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

/// La salida cabe en el tope: el texto, y las reglas aunque estén vacías
/// (cada una ocupa memoria igual).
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

/// Un `MANIFEST.MF` cuya `Implementation-Version` lo llena hasta 1 MiB.
fn manifiesto_de(version_len: usize) -> String {
    format!(
        "Manifest-Version: 1.0\nImplementation-Version: {}\n",
        "9".repeat(version_len)
    )
}

/// Un `mods.toml` con `n` mods de ids `ids(i)` y versión `version`, y `deps`
/// dependencias del id `a`.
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

/// 1500 `[[mods]]` con `${file.jarVersion}` y un manifiesto de 1 MiB: cada
/// mod copiaba la versión, 1,5 GiB de salida desde un jar de 5 KB (OOM en
/// fuzz_jar, hallado en la revisión del fuzz). La salida cabe en el tope y
/// los primeros mods conservan la versión entera.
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

/// 8000 `[[mods]]` con el mismo `modId` y 8000 `[[dependencies]]` de ese id:
/// cada mod copiaba todas, 64 millones de reglas desde un jar de 2 KB (OOM en
/// fuzz_jar, hallado en la revisión del fuzz). Las reglas caben en el tope y
/// el primer mod tiene las suyas.
#[test]
fn las_dependencias_de_un_id_repetido_tienen_tope() {
    let toml = mods_toml(8000, |_| "a".into(), "1", 8000);
    let j = leer("deps.jar", jar(&[("META-INF/mods.toml", toml.as_bytes())]));
    cabe_en_el_tope(&j).unwrap();
    let mods = mods_de(&j);
    assert_eq!(mods[0].id, "a");
    assert_eq!(mods[0].depends.len(), 8000);
}

/// Fabric y Quilt copian la versión del mod en cada `provides` sin versión
/// propia: una versión de 1 MiB con miles de `provides` también tiene tope.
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

proptest! {
    #![proptest_config(config(16))]

    /// Sea cual sea el número de `[[mods]]`, cuántos repiten id, cuántos toman
    /// la versión del manifiesto y cuántas dependencias hay, lo que sale del
    /// jar cabe en el tope y el primer mod sigue ahí.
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
