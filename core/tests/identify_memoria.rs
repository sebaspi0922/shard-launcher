//! Identifying a large file does not load it entirely into memory: the peak of
//! reserved memory is measured with a counting allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};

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

const PACK: usize = 64 << 20;

#[tokio::test]
async fn identificar_un_pack_de_64_mib_no_lo_carga_entero() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        ..Options::default()
    })
    .await
    .unwrap();
    let inst = core
        .create_instance(NewInstance {
            name: "Prueba".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let packs = core
        .instance_game_dir(&inst.id)
        .unwrap()
        .join("resourcepacks");
    std::fs::create_dir_all(&packs).unwrap();
    {
        let mut f = std::fs::File::create(packs.join("grande.zip")).unwrap();
        let chunk = vec![7u8; 1 << 20];
        for _ in 0..PACK / chunk.len() {
            std::io::Write::write_all(&mut f, &chunk).unwrap();
        }
    }

    let before = NOW.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let out = core
        .content()
        .identify_files(&inst.id, false)
        .await
        .unwrap();
    let peak = PEAK.load(Ordering::Relaxed) - before;

    assert!(out.files.iter().any(|f| f.file == "grande.zip"));
    assert!(peak < 8 << 20, "pico de {} MiB al identificar", peak >> 20);
}
