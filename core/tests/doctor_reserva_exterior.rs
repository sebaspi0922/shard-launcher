//! Un jar exterior que declara en su fin de directorio zip64 más registros de
//! los que tiene no hace reservar al Doctor memoria en proporción a lo
//! declarado: el pico se mide con un asignador que cuenta. El crate zip ya
//! rechaza más de un registro por cada 46 bytes, así que lo que reserva va
//! con el tamaño del archivo (unos 128 bytes por registro, ~2,7 veces).

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

use lcore::doctor::metadata::{JarMeta, read_jar};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = NOW.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        NOW.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const JAR: u64 = 16 << 20;

/// Fin de directorio zip64 justo antes del localizador y del fin clásico.
fn fin_zip64(len: u64) -> u64 {
    len - 22 - 20 - 56
}

/// Escribe al final de un archivo de `len` bytes (ceros) un fin de directorio
/// zip64 que declara `n` registros con el directorio en el offset `n` (el
/// crate solo reserva si el offset no es menor que los registros).
fn jar_inflado(path: &std::path::Path, len: u64, n: u64) {
    let eocd64 = fin_zip64(len);
    let mut f = std::fs::File::create(path).unwrap();
    f.set_len(len).unwrap();
    f.seek(SeekFrom::Start(eocd64)).unwrap();
    let mut b = Vec::new();
    // Fin de directorio zip64 (56 bytes).
    b.extend(b"PK\x06\x06");
    b.extend(44u64.to_le_bytes());
    b.extend([45, 0, 45, 0]);
    b.extend([0; 8]);
    b.extend(n.to_le_bytes());
    b.extend(n.to_le_bytes());
    b.extend((46 * n).to_le_bytes());
    b.extend(n.to_le_bytes());
    // Localizador (20 bytes).
    b.extend(b"PK\x06\x07");
    b.extend([0; 4]);
    b.extend(eocd64.to_le_bytes());
    b.extend(1u32.to_le_bytes());
    // Fin de directorio clásico que remite al zip64 (22 bytes).
    b.extend(b"PK\x05\x06");
    b.extend([0; 4]);
    b.extend([0xff; 12]);
    b.extend([0; 2]);
    f.write_all(&b).unwrap();
    assert_eq!(f.stream_position().unwrap(), len);
}

/// Lee el jar y devuelve lo leído y el pico de memoria reservada.
fn leer(path: &std::path::Path) -> (JarMeta, usize) {
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let meta = read_jar(path, "inflado.jar", true);
    (meta, PEAK.load(Ordering::Relaxed) - before)
}

// Un solo test: el contador es global y otro hilo lo ensuciaría.
#[test]
fn un_jar_de_16_mib_que_declara_registros_de_mas_no_reserva_mas_de_64_mib() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inflado.jar");
    // Los que caben (46 bytes cada uno y el offset del directorio) y 16M.
    for n in [fin_zip64(JAR) / 47, 16 << 20] {
        jar_inflado(&path, JAR, n);
        let (meta, peak) = leer(&path);
        eprintln!(
            "{n} registros declarados en {} MiB: pico de {} KiB",
            JAR >> 20,
            peak >> 10
        );
        assert!(
            matches!(meta, JarMeta::Corrupt { .. }),
            "debía salir roto: {meta:?}"
        );
        assert!(peak <= 64 << 20, "pico de {} MiB con {n}", peak >> 20);
    }
}
