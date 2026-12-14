//! Propiedades de la identificación por hash: la huella de CurseForge leída por trozos da lo
//! mismo que leerla de una vez, sea cual sea el tamaño del archivo, sus espacios y cómo
//! entreguen los bytes; y `hash_file` da el SHA-1 y la huella del contenido.
//! También que `fingerprint_reader` lea siempre por trozos: un lector sonda anota lo mayor
//! que se le pide de una vez, y un archivo de ~300 KiB nunca se pide entero.
//!
//! Límite: que `hash_file` no cargue el archivo entero (el SHA-1 en trozos de 64 KiB) lo mide
//! solo `core/tests/identify_memoria.rs`, con un asignador que cuenta el pico real. Un archivo
//! no puede devolver `Interrupted`, así que el reintento del SHA-1 no se prueba aquí: solo el
//! de `fingerprint_reader`, con un lector que sí lo hace.

use std::io::{Cursor, Read, Seek, SeekFrom};

use proptest::prelude::*;

use super::*;
use crate::content::curseforge::{fingerprint, fingerprint_reader};
use crate::proptest_util::config;

/// MurmurHash2 (semilla 1) de los bytes sin espacios en blanco, de una vez y en memoria:
/// la referencia con la que se compara la versión por trozos.
fn referencia(data: &[u8]) -> u32 {
    const M: u32 = 0x5bd1_e995;
    let d: Vec<u8> = data
        .iter()
        .copied()
        .filter(|b| !matches!(b, 9 | 10 | 13 | 32))
        .collect();
    let mut h = 1u32 ^ d.len() as u32;
    let mut cola: &[u8] = &[];
    for b in d.chunks(4) {
        if b.len() < 4 {
            cola = b;
            break;
        }
        let mut k = u32::from_le_bytes(b.try_into().unwrap());
        k = k.wrapping_mul(M);
        k ^= k >> 24;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M) ^ k;
    }
    if !cola.is_empty() {
        for (i, b) in cola.iter().enumerate() {
            h ^= u32::from(*b) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

/// Contenido de hasta unos 300 KiB con de todo: bytes cualesquiera, rachas de espacios
/// (9, 10, 13, 32) y rellenos largos que cruzan los 64 KiB del trozo.
fn contenido() -> impl Strategy<Value = Vec<u8>> {
    let espacio = prop::sample::select(vec![9u8, 10, 13, 32]);
    let tramo = prop_oneof![
        3 => prop::collection::vec(any::<u8>(), 0..64),
        2 => (espacio.clone(), 0usize..40).prop_map(|(b, n)| vec![b; n]),
        2 => prop::collection::vec(espacio, 0..40),
        1 => (any::<u8>(), 0usize..110_000).prop_map(|(b, n)| vec![b; n]),
    ];
    prop::collection::vec(tramo, 0..8).prop_map(|t| t.concat())
}

/// Un lector que entrega los bytes a su manera: lecturas cortas del tamaño que diga el plan
/// y un `Interrupted` entre lectura y lectura.
struct Caprichoso {
    inner: Cursor<Vec<u8>>,
    plan: Vec<usize>,
    paso: usize,
    interrumpir: bool,
}

impl Read for Caprichoso {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.interrumpir && self.paso % 2 == 1 {
            self.paso += 1;
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let n = self.plan[(self.paso / 2) % self.plan.len()].min(buf.len());
        self.paso += 1;
        self.inner.read(&mut buf[..n])
    }
}

impl Seek for Caprichoso {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Un lector sonda: entrega lo que se le pida (como un archivo) y anota lo mayor que le
/// pidieron de una vez y el total entregado.
struct Sonda {
    inner: Cursor<Vec<u8>>,
    mayor_peticion: usize,
    entregado: usize,
}

impl Read for Sonda {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.mayor_peticion = self.mayor_peticion.max(buf.len());
        let n = self.inner.read(buf)?;
        self.entregado += n;
        Ok(n)
    }
}

impl Seek for Sonda {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Contenido de 150 a 300 KiB: mucho más grande que un trozo, con espacios mezclados.
fn contenido_grande() -> impl Strategy<Value = Vec<u8>> {
    (
        prop::collection::vec(any::<u8>(), 0..256),
        any::<u8>(),
        150_000usize..300_000,
    )
        .prop_map(|(cabeza, relleno, n)| {
            let mut v = cabeza;
            v.extend((0..n).map(|i| if i % 7 == 0 { b' ' } else { relleno }));
            v
        })
}

proptest! {
    #![proptest_config(config(48))]

    /// Con un archivo de cientos de KiB, la huella se pide en trozos de 64 KiB como mucho
    /// (nunca el contenido entero ni un buffer que crece), se lee todo, y el resultado es el
    /// de la referencia, también si el lector no empieza en el principio.
    #[test]
    fn la_huella_se_lee_por_trozos_de_64_kib(
        datos in contenido_grande(),
        saltar in 0usize..200,
    ) {
        let saltar = saltar.min(datos.len());
        let util = datos.len() - saltar;
        let mut r = Sonda { inner: Cursor::new(datos.clone()), mayor_peticion: 0, entregado: 0 };
        r.inner.set_position(saltar as u64);
        let fp = fingerprint_reader(&mut r).unwrap();
        prop_assert!(
            r.mayor_peticion <= 64 * 1024,
            "se pidió un buffer de {} bytes de una vez (archivo de {})", r.mayor_peticion, datos.len()
        );
        // Todo se leyó (cuántas pasadas haga, da igual: solo importa el tamaño de cada petición).
        prop_assert!(r.entregado >= util, "se entregaron {} de {util} bytes", r.entregado);
        prop_assert_eq!(fp, referencia(&datos[saltar..]));
    }

    /// La huella por trozos es la de la referencia en memoria, con lecturas cortas,
    /// interrupciones y un lector que no empieza en el principio.
    #[test]
    fn la_huella_por_trozos_es_la_de_la_referencia(
        datos in contenido(),
        plan in prop::collection::vec(prop_oneof![1usize..16, 1usize..70_000], 1..6),
        interrumpir in any::<bool>(),
        saltar in 0usize..200,
    ) {
        let saltar = saltar.min(datos.len());
        let esperado = referencia(&datos[saltar..]);
        prop_assert_eq!(fingerprint(&datos[saltar..]), esperado);
        let mut r = Caprichoso {
            inner: Cursor::new(datos),
            plan,
            paso: 0,
            interrumpir,
        };
        r.inner.set_position(saltar as u64);
        prop_assert_eq!(fingerprint_reader(&mut r).unwrap(), esperado);
    }

    /// `hash_file` da el SHA-1 de todo el archivo y la misma huella que la referencia.
    #[test]
    fn hash_file_da_el_sha1_y_la_huella_del_contenido(datos in contenido()) {
        let dir = tempfile::tempdir().unwrap();
        let ruta = dir.path().join("a.jar");
        std::fs::write(&ruta, &datos).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (sha1, fp) = rt.block_on(hash_file(&ruta, true)).unwrap();
        prop_assert_eq!(sha1, hex::encode(Sha1::digest(&datos)));
        prop_assert_eq!(fp, Some(referencia(&datos)));
        let (_, sin) = rt.block_on(hash_file(&ruta, false)).unwrap();
        prop_assert_eq!(sin, None);
    }
}
