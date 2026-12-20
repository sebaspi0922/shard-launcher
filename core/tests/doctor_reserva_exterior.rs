//! An external jar that declares in its zip64 end of directory more records than
//! it has does not make the Doctor reserve memory in proportion to what is
//! declared: the peak is measured with a counting allocator. The zip crate already
//! rejects more than one record per 46 bytes, so what it reserves
//! scales with the file size (about 128 bytes per record, ~2.7 times).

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

/// zip64 end of directory right before the locator and the classic end.
fn fin_zip64(len: u64) -> u64 {
    len - 22 - 20 - 56
}

/// Writes at the end of a file of `len` bytes (zeros) a zip64 end of directory
/// that declares `n` records with the directory at offset `n` (the
/// crate only reserves if the offset is not less than the records).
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
    // Classic end of directory that points to the zip64 one (22 bytes).
    b.extend(b"PK\x05\x06");
    b.extend([0; 4]);
    b.extend([0xff; 12]);
    b.extend([0; 2]);
    f.write_all(&b).unwrap();
    assert_eq!(f.stream_position().unwrap(), len);
}

/// Reads the jar and returns what was read and the peak of reserved memory.
fn leer(path: &std::path::Path) -> (JarMeta, usize) {
    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let meta = read_jar(path, "inflado.jar", true);
    (meta, PEAK.load(Ordering::Relaxed) - before)
}

// A single test: the counter is global and another thread would pollute it.
#[test]
fn un_jar_de_16_mib_que_declara_registros_de_mas_no_reserva_mas_de_64_mib() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inflado.jar");
    // Those that fit (46 bytes each and the directory offset) and 16M.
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
