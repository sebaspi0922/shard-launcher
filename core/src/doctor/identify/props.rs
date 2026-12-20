//! Properties of identification by hash: the CurseForge fingerprint read in chunks
//! gives the same as reading it all at once, whatever the file size, its whitespace
//! and how the bytes are delivered; and `hash_file` gives the SHA-1 and the
//! fingerprint of the content. Also that `fingerprint_reader` always reads in chunks:
//! a probe reader records the largest amount requested at once, and a ~300 KiB file
//! is never requested whole.
//!
//! Limit: that `hash_file` does not load the whole file (the SHA-1 in 64 KiB chunks) is
//! measured only by `core/tests/identify_memoria.rs`, with an allocator that counts the
//! real peak. A file cannot return `Interrupted`, so the SHA-1 retry is not tested
//! here: only that of `fingerprint_reader`, with a reader that does.

use std::io::{Cursor, Read, Seek, SeekFrom};

use proptest::prelude::*;

use super::*;
use crate::content::curseforge::{fingerprint, fingerprint_reader};
use crate::proptest_util::config;

/// MurmurHash2 (seed 1) of the bytes without whitespace, all at once and in memory:
/// the reference that the chunked version is compared against.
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

/// Content of up to about 300 KiB with a bit of everything: arbitrary bytes, runs of
/// whitespace (9, 10, 13, 32) and long fillers that cross the 64 KiB chunk boundary.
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

/// A reader that delivers the bytes in its own way: short reads of the size the plan
/// says and an `Interrupted` between reads.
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

/// A probe reader: it delivers whatever is asked of it (like a file) and records the
/// largest amount requested at once and the total delivered.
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

/// Content of 150 to 300 KiB: much larger than a chunk, with mixed whitespace.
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

    /// With a file of hundreds of KiB, the fingerprint is requested in chunks of at most
    /// 64 KiB (never the whole content or a growing buffer), everything is read, and the
    /// result is that of the reference, also if the reader does not start at the
    /// beginning.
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
        // Everything was read (how many passes it makes does not matter: only the size of
        // each request does).
        prop_assert!(r.entregado >= util, "se entregaron {} de {util} bytes", r.entregado);
        prop_assert_eq!(fp, referencia(&datos[saltar..]));
    }

    /// The chunked fingerprint is that of the in-memory reference, with short reads,
    /// interruptions and a reader that does not start at the beginning.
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

    /// `hash_file` gives the SHA-1 of the whole file and the same fingerprint as the
    /// reference.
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
