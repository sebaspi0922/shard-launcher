//! Screenshot thumbnails with a disk cache: the image that is seen is the same with and
//! without the cache, the stored one is reused while the screenshot does not change (path,
//! date and size), it is discarded when it changes or is damaged, and it is deleted with the
//! screenshot and with the instance. It is stored compressed.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use lcore::paths::Paths;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::screenshots::{THUMB_WIDTH, ThumbCache, decode, spawn_load, thumbnail};

/// Fixed seed and no regressions file.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// PNG of `w`×`h` with a gradient that depends on `tono` (so two different screenshots give
/// different thumbnails).
fn png(path: &Path, w: u32, h: u32, tono: u8) {
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        image::Rgba([(x % 251) as u8 ^ tono, (y % 241) as u8, tono, 255])
    });
    img.save(path).unwrap();
}

fn poner_fecha(path: &Path, t: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn fecha(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

fn bytes(px: &shard_ui::screenshots::Pixels) -> (u32, u32, Vec<u8>) {
    (px.width(), px.height(), px.as_bytes().to_vec())
}

/// Cache files (without half-done writes).
fn entradas(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            !p.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".tmp-")
        })
        .collect();
    v.sort();
    v
}

/// Waits (with a deadline) until `n` thumbnails are stored: `spawn_load` notifies with the
/// thumbnail as soon as it is ready and stores them afterwards.
fn esperar_entradas(dir: &Path, n: usize) {
    let limite = Instant::now() + Duration::from_secs(30);
    while entradas(dir).len() != n {
        assert!(
            Instant::now() < limite,
            "hay {} miniaturas guardadas, no {n}",
            entradas(dir).len()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn sin_restos(dir: &Path) {
    let restos: Vec<_> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .starts_with(".tmp-")
                })
                .collect()
        })
        .unwrap_or_default();
    assert!(restos.is_empty(), "escrituras a medias: {restos:?}");
}

#[test]
fn la_miniatura_es_la_misma_con_cache_y_sin_ella() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 1200, 800, 7);
    let cache = ThumbCache::new(dir.path().join("cache"));

    let sin = decode(&cap, THUMB_WIDTH).unwrap();
    assert_eq!((sin.width(), sin.height()), (600, 400));
    let primera = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    let segunda = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_eq!(bytes(&primera), bytes(&sin));
    assert_eq!(bytes(&segunda), bytes(&sin));
    assert_eq!(
        bytes(&thumbnail(None, &cap, THUMB_WIDTH).unwrap()),
        bytes(&sin)
    );
    assert_eq!(entradas(&dir.path().join("cache")).len(), 1);
    sin_restos(&dir.path().join("cache"));
}

#[test]
fn la_miniatura_guardada_pesa_menos_que_los_pixeles_en_bruto() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 1200, 800, 7);
    let cache = ThumbCache::new(dir.path().join("cache"));
    let px = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    let en_bruto = u64::from(px.width()) * u64::from(px.height()) * 4;
    let guardada = entradas(&dir.path().join("cache")).remove(0);
    let peso = fs::metadata(&guardada).unwrap().len();
    assert!(
        peso < en_bruto / 2,
        "{peso} bytes guardados para {en_bruto} en bruto"
    );
}

#[test]
fn una_captura_pequena_no_se_agranda() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("p.png");
    png(&cap, 320, 200, 1);
    let cache = ThumbCache::new(dir.path().join("cache"));
    for _ in 0..2 {
        let px = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
        assert_eq!((px.width(), px.height()), (320, 200));
    }
}

#[test]
fn mientras_no_cambie_se_usa_la_guardada() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 1000, 500, 3);
    let cache = ThumbCache::new(dir.path().join("cache"));
    let buena = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();

    // The original can no longer be decoded but keeps its date and size: the thumbnail comes
    // from the cache.
    let (t, len) = (fecha(&cap), fs::metadata(&cap).unwrap().len());
    fs::write(&cap, vec![0u8; len as usize]).unwrap();
    poner_fecha(&cap, t);
    assert!(decode(&cap, THUMB_WIDTH).is_none());
    assert_eq!(
        bytes(&thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap()),
        bytes(&buena)
    );
}

#[test]
fn si_cambia_la_captura_cambia_la_miniatura() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    let cache = ThumbCache::new(dir.path().join("cache"));
    png(&cap, 1000, 500, 3);
    let vieja = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();

    // Same size, another image, another date.
    let t = fecha(&cap);
    png(&cap, 1000, 500, 200);
    poner_fecha(&cap, t + Duration::from_secs(30));
    let nueva = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_ne!(bytes(&nueva), bytes(&vieja));
    assert_eq!(bytes(&nueva), bytes(&decode(&cap, THUMB_WIDTH).unwrap()));

    // Another size and the same date.
    let t = fecha(&cap);
    png(&cap, 1500, 500, 9);
    poner_fecha(&cap, t);
    let otra = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_eq!((otra.width(), otra.height()), (600, 200));
    assert_eq!(bytes(&otra), bytes(&decode(&cap, THUMB_WIDTH).unwrap()));
}

#[test]
fn al_listar_queda_la_ultima_miniatura_de_cada_captura() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = ThumbCache::new(cache_dir.clone());
    let (a, b) = (dir.path().join("a.png"), dir.path().join("b.png"));
    png(&b, 700, 300, 9);
    thumbnail(Some(&cache), &b, THUMB_WIDTH).unwrap();
    // Another width of the same screenshot is another thumbnail, not an old version.
    thumbnail(Some(&cache), &b, 300).unwrap();

    // Screenshot `a.png` changes three times; each time a new thumbnail is stored (they are
    // given a different write date: it does not depend on the clock).
    let base = SystemTime::now() - Duration::from_secs(3600);
    let mut ultima = None;
    for k in 0..3u8 {
        png(&a, 800 + u32::from(k), 400, 20 * k);
        poner_fecha(&a, base + Duration::from_secs(u64::from(k) * 5));
        let antes = entradas(&cache_dir);
        thumbnail(Some(&cache), &a, THUMB_WIDTH).unwrap();
        let nueva: Vec<_> = entradas(&cache_dir)
            .into_iter()
            .filter(|p| !antes.contains(p))
            .collect();
        assert_eq!(nueva.len(), 1, "una miniatura nueva por estado");
        poner_fecha(&nueva[0], base + Duration::from_secs(u64::from(k) * 10));
        ultima = Some(nueva[0].clone());
    }
    // 3 of `a.png` + 2 of `b.png`: nothing is deleted when saving.
    assert_eq!(entradas(&cache_dir).len(), 5);

    cache.keep_only(&["a.png", "b.png"]);
    let quedan = entradas(&cache_dir);
    assert_eq!(quedan.len(), 3, "{quedan:?}");
    assert!(quedan.contains(&ultima.unwrap()));

    // The one that remains of `a.png` is that of the current state: it comes from the cache
    // even though the original can no longer be read.
    let (t, len) = (fecha(&a), fs::metadata(&a).unwrap().len());
    let esperada = bytes(&decode(&a, THUMB_WIDTH).unwrap());
    fs::write(&a, vec![0u8; len as usize]).unwrap();
    poner_fecha(&a, t);
    assert_eq!(
        bytes(&thumbnail(Some(&cache), &a, THUMB_WIDTH).unwrap()),
        esperada
    );
    // Repeating it changes nothing.
    cache.keep_only(&["a.png", "b.png"]);
    assert_eq!(entradas(&cache_dir), quedan);
}

#[test]
fn al_listar_se_borran_los_tmp_de_una_escritura_cortada_y_no_los_recientes() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let cache = ThumbCache::new(cache_dir.clone());
    // A cut-off write (the app closed while saving) from an hour ago and another one in
    // progress right now.
    let (vieja, reciente) = (
        cache_dir.join(".tmp-999999-0"),
        cache_dir.join(".tmp-999999-1"),
    );
    fs::write(&vieja, b"a medias").unwrap();
    fs::write(&reciente, b"a medias").unwrap();
    poner_fecha(&vieja, SystemTime::now() - Duration::from_secs(3600));

    cache.keep_only(&[]);

    assert!(!vieja.exists(), "el .tmp de una escritura cortada se queda");
    assert!(
        reciente.exists(),
        "se borró el .tmp de una escritura en curso"
    );
}

/// With the folder lacking write permission the thumbnail is returned anyway, nothing is
/// stored and no leftovers remain. (As administrator the folder can be written: then it is
/// stored and the test checks no more.)
#[cfg(unix)]
#[test]
fn con_la_carpeta_de_solo_lectura_la_miniatura_se_ve_y_no_quedan_restos() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    fs::create_dir_all(&cache_dir).unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 900, 600, 5);
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o555)).unwrap();
    let escribible = fs::write(cache_dir.join(".prueba"), b"").is_ok();

    let con = thumbnail(Some(&ThumbCache::new(cache_dir.clone())), &cap, THUMB_WIDTH);
    fs::set_permissions(&cache_dir, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        bytes(&con.unwrap()),
        bytes(&decode(&cap, THUMB_WIDTH).unwrap())
    );
    sin_restos(&cache_dir);
    if !escribible {
        assert!(entradas(&cache_dir).is_empty());
    }
}

#[test]
fn una_miniatura_danada_se_rehace() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 900, 600, 5);
    let cache = ThumbCache::new(dir.path().join("cache"));
    let buena = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    let guardada = entradas(&dir.path().join("cache")).remove(0);
    let completa = fs::read(&guardada).unwrap();

    for danada in [
        Vec::new(),
        completa[..completa.len() / 2].to_vec(),
        vec![0xFF; completa.len()],
        [&completa[..], &[1, 2, 3]].concat(),
        // Same length, one byte changed in the middle of the data.
        {
            let mut v = completa.clone();
            let m = v.len() / 2;
            v[m] ^= 0xFF;
            v
        },
    ] {
        fs::write(&guardada, danada).unwrap();
        assert_eq!(
            bytes(&thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap()),
            bytes(&buena)
        );
        // And it is fixed for next time.
        assert_eq!(fs::read(&guardada).unwrap(), completa);
    }
}

#[test]
fn una_captura_ilegible_no_deja_miniatura() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("rota.png");
    fs::write(&cap, b"no es un png").unwrap();
    let cache = ThumbCache::new(dir.path().join("cache"));
    assert!(thumbnail(Some(&cache), &cap, THUMB_WIDTH).is_none());
    assert!(thumbnail(Some(&cache), &dir.path().join("falta.png"), THUMB_WIDTH).is_none());
    assert!(entradas(&dir.path().join("cache")).is_empty());
}

#[test]
fn si_la_cache_no_se_puede_escribir_la_miniatura_sale_igual() {
    let dir = tempfile::tempdir().unwrap();
    let cap = dir.path().join("a.png");
    png(&cap, 800, 400, 2);
    // The cache "folder" is a file.
    let bloqueada = dir.path().join("cache");
    fs::write(&bloqueada, b"x").unwrap();
    let cache = ThumbCache::new(bloqueada);
    let px = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_eq!(bytes(&px), bytes(&decode(&cap, THUMB_WIDTH).unwrap()));
}

#[test]
fn borrar_la_captura_borra_su_miniatura() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(dir.path().join("cache"));
    let (a, b) = (dir.path().join("a.png"), dir.path().join("b.png"));
    png(&a, 700, 300, 1);
    png(&b, 700, 300, 2);
    thumbnail(Some(&cache), &a, THUMB_WIDTH).unwrap();
    thumbnail(Some(&cache), &b, THUMB_WIDTH).unwrap();
    assert_eq!(entradas(&dir.path().join("cache")).len(), 2);

    cache.forget("a.png");
    let quedan = entradas(&dir.path().join("cache"));
    assert_eq!(quedan.len(), 1);

    // The one that remains is that of `b.png`: it comes from the cache even though the original
    // can no longer be read.
    let (t, len) = (fecha(&b), fs::metadata(&b).unwrap().len());
    fs::write(&b, vec![0u8; len as usize]).unwrap();
    poner_fecha(&b, t);
    assert!(thumbnail(Some(&cache), &b, THUMB_WIDTH).is_some());
    // And that of `a.png` no longer exists: without it it must be decoded, and it cannot.
    fs::write(&a, vec![0u8; fs::metadata(&a).unwrap().len() as usize]).unwrap();
    assert!(thumbnail(Some(&cache), &a, THUMB_WIDTH).is_none());

    cache.forget("no-existe.png");
    assert_eq!(entradas(&dir.path().join("cache")), quedan);
}

#[test]
fn al_listar_se_van_las_de_capturas_que_ya_no_estan() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ThumbCache::new(dir.path().join("cache"));
    for (i, n) in ["a.png", "b.png", "c.png"].into_iter().enumerate() {
        let p = dir.path().join(n);
        png(&p, 700, 300, i as u8);
        thumbnail(Some(&cache), &p, THUMB_WIDTH).unwrap();
    }
    cache.keep_only(&["a.png", "c.png", "otra.png"]);
    assert_eq!(entradas(&dir.path().join("cache")).len(), 2);
    cache.keep_only(&[]);
    assert!(entradas(&dir.path().join("cache")).is_empty());
    // Without a folder there is nothing to do and it does not fail.
    ThumbCache::new(dir.path().join("no-hay")).keep_only(&["a.png"]);
    ThumbCache::new(dir.path().join("no-hay")).forget("a.png");
}

#[test]
fn cada_instancia_tiene_su_carpeta_y_se_borra_con_ella() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let juego = |id: &str| {
        paths
            .instance_dir(id)
            .unwrap()
            .join("game")
            .join("screenshots")
    };
    for id in ["uno", "dos"] {
        fs::create_dir_all(juego(id)).unwrap();
        let cap = juego(id).join("a.png");
        png(&cap, 800, 400, 4);
        let cache = ThumbCache::for_screenshot(&paths, &cap).expect("cuelga de instancias");
        thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
        assert_eq!(
            entradas(&ThumbCache::instance_dir(&paths, id).unwrap()).len(),
            1
        );
    }
    // A screenshot from outside the instances does not use the cache.
    assert!(ThumbCache::for_screenshot(&paths, &dir.path().join("suelta").join("a.png")).is_none());

    ThumbCache::forget_instance(&paths, "uno");
    assert!(!ThumbCache::instance_dir(&paths, "uno").unwrap().exists());
    assert_eq!(
        entradas(&ThumbCache::instance_dir(&paths, "dos").unwrap()).len(),
        1
    );
    // Deleting it again, or with an empty id, touches nothing else.
    ThumbCache::forget_instance(&paths, "uno");
    ThumbCache::forget_instance(&paths, "");
    assert_eq!(
        entradas(&ThumbCache::instance_dir(&paths, "dos").unwrap()).len(),
        1
    );
}

#[test]
fn un_id_que_se_sale_de_su_carpeta_no_borra_nada() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    // Another cache of the data (the http one, for example) and that of an instance.
    let otra = dir.path().join("cache").join("http");
    fs::create_dir_all(&otra).unwrap();
    fs::write(otra.join("x"), b"x").unwrap();
    let mia = ThumbCache::instance_dir(&paths, "uno").unwrap();
    fs::create_dir_all(&mia).unwrap();
    fs::write(mia.join("m"), b"m").unwrap();

    for id in ["..", ".", "../http", "a/b", "a\\b", "uno/..", ""] {
        assert!(ThumbCache::instance_dir(&paths, id).is_none(), "{id:?}");
        assert!(ThumbCache::for_instance(&paths, id).is_none(), "{id:?}");
        ThumbCache::forget_instance(&paths, id);
    }
    assert!(otra.join("x").exists());
    assert!(mia.join("m").exists());
}

#[test]
fn todas_las_miniaturas_llegan_y_el_visor_no_espera() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(ThumbCache::new(dir.path().join("cache")));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let archivos: Vec<_> = (0..16)
        .map(|i| {
            let p = dir.path().join(format!("{i:02}.png"));
            png(&p, 700 + i, 120, i as u8);
            p
        })
        .collect();

    // Twice: without stored thumbnails and with them.
    for ronda in 0..2 {
        if ronda == 1 {
            // They are stored after notifying: the second pass already finds them.
            esperar_entradas(&dir.path().join("cache"), archivos.len());
        }
        let (tx, rx) = mpsc::channel();
        for p in &archivos {
            let (p2, tx) = (p.clone(), tx.clone());
            spawn_load(
                rt.handle(),
                Some(cache.clone()),
                p.clone(),
                THUMB_WIDTH,
                move |px| tx.send((p2, px)).unwrap(),
            );
        }
        drop(tx);
        // With a deadline: if any never calls `done`, the test fails instead of hanging.
        let mut llegadas: Vec<_> = (0..archivos.len())
            .map(|_| {
                rx.recv_timeout(Duration::from_secs(30))
                    .expect("llega cada miniatura")
            })
            .collect();
        llegadas.sort_by(|a, b| a.0.cmp(&b.0));
        for (p, px) in llegadas {
            assert_eq!(
                bytes(&px.expect("miniatura")),
                bytes(&decode(&p, THUMB_WIDTH).unwrap()),
                "{}",
                p.display()
            );
        }
    }
    esperar_entradas(&dir.path().join("cache"), archivos.len());
    sin_restos(&dir.path().join("cache"));

    // The full viewer image does not go through the cache.
    let (tx, rx) = mpsc::channel();
    spawn_load(
        rt.handle(),
        Some(cache),
        archivos[0].clone(),
        0,
        move |px| tx.send(px).unwrap(),
    );
    let px = rx
        .recv_timeout(Duration::from_secs(30))
        .unwrap()
        .expect("imagen");
    assert_eq!((px.width(), px.height()), (700, 120));
    assert_eq!(entradas(&dir.path().join("cache")).len(), archivos.len());

    // An unreadable file answers `None` (the UI keeps the landscape placeholder).
    let rota = dir.path().join("rota.png");
    fs::write(&rota, b"nada").unwrap();
    let (tx, rx) = mpsc::channel();
    spawn_load(rt.handle(), None, rota, THUMB_WIDTH, move |px| {
        tx.send(px.is_none()).unwrap()
    });
    assert!(rx.recv_timeout(Duration::from_secs(30)).unwrap());
}

#[test]
fn con_la_cache_sin_escribir_las_miniaturas_llegan_igual() {
    let dir = tempfile::tempdir().unwrap();
    // The cache "folder" is a file: nothing can be stored.
    let bloqueada = dir.path().join("cache");
    fs::write(&bloqueada, b"x").unwrap();
    let cache = Arc::new(ThumbCache::new(bloqueada.clone()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let archivos: Vec<_> = (0..12)
        .map(|i| {
            let p = dir.path().join(format!("{i:02}.png"));
            png(&p, 650, 100, i as u8);
            p
        })
        .collect();
    let (tx, rx) = mpsc::channel();
    for p in &archivos {
        let (p2, tx) = (p.clone(), tx.clone());
        spawn_load(
            rt.handle(),
            Some(cache.clone()),
            p.clone(),
            THUMB_WIDTH,
            move |px| tx.send((p2, px)).unwrap(),
        );
    }
    for _ in &archivos {
        let (p, px) = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("llega cada miniatura");
        assert_eq!(
            bytes(&px.expect("miniatura")),
            bytes(&decode(&p, THUMB_WIDTH).unwrap())
        );
    }
    assert_eq!(fs::read(&bloqueada).unwrap(), b"x");
}

#[test]
fn una_tanda_larga_acaba_con_todas_guardadas() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = Arc::new(ThumbCache::new(cache_dir.clone()));
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    // More than those that are held waiting to be stored.
    let n = 150;
    let (tx, rx) = mpsc::channel();
    for i in 0..n {
        let p = dir.path().join(format!("{i:03}.png"));
        png(&p, 90, 30, i as u8);
        let tx = tx.clone();
        spawn_load(
            rt.handle(),
            Some(cache.clone()),
            p,
            THUMB_WIDTH,
            move |px| tx.send(px.is_some()).unwrap(),
        );
    }
    for _ in 0..n {
        assert!(
            rx.recv_timeout(Duration::from_secs(30))
                .expect("llega cada miniatura")
        );
    }
    esperar_entradas(&cache_dir, n);
    sin_restos(&cache_dir);
}

/// Gate that holds the `done` calls of `spawn_load` (they run before storing anything) until
/// the test opens it; it opens by itself when dropped, so a failing test does not leave
/// threads waiting.
#[derive(Clone, Default)]
struct Puerta(Arc<(Mutex<bool>, Condvar)>);

impl Puerta {
    fn esperar(&self) {
        let (abierta, aviso) = &*self.0;
        let _ = aviso.wait_timeout_while(
            abierta.lock().unwrap(),
            Duration::from_secs(30),
            |abierta| !*abierta,
        );
    }

    fn abrir(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
}

impl Drop for Puerta {
    fn drop(&mut self) {
        self.abrir();
    }
}

/// Requests the thumbnails of `capturas` with the cache `cache`. Their `done` calls notify
/// through the channel and wait on `puerta`, so the test can delete while the thumbnails are
/// decoded and not yet stored.
fn pedir_y_retener(
    rt: &tokio::runtime::Runtime,
    cache: &Arc<ThumbCache>,
    capturas: &[PathBuf],
    puerta: &Puerta,
) -> mpsc::Receiver<()> {
    let (tx, rx) = mpsc::channel();
    for p in capturas {
        let (tx, puerta) = (tx.clone(), puerta.clone());
        spawn_load(
            rt.handle(),
            Some(cache.clone()),
            p.clone(),
            THUMB_WIDTH,
            move |px| {
                assert!(px.is_some());
                tx.send(()).unwrap();
                puerta.esperar();
            },
        );
    }
    rx
}

/// Waits until the folder has something and has gone a while without changing.
fn esperar_quieta(dir: &Path) {
    let limite = Instant::now() + Duration::from_secs(30);
    while entradas(dir).is_empty() {
        assert!(Instant::now() < limite, "no se guarda nada");
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut vistas = entradas(dir);
    let mut desde = Instant::now();
    while desde.elapsed() < Duration::from_millis(400) {
        std::thread::sleep(Duration::from_millis(20));
        let ahora = entradas(dir);
        if ahora != vistas {
            (vistas, desde) = (ahora, Instant::now());
        }
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn una_captura_borrada_con_la_miniatura_en_cola_no_la_recupera() {
    let dir = tempfile::tempdir().unwrap();
    let cache_dir = dir.path().join("cache");
    let cache = Arc::new(ThumbCache::new(cache_dir.clone()));
    let rt = runtime();
    // Only one held: each one keeps a turn of the global semaphore until the gate is opened,
    // and with several, two tests at once on a machine with few cores could use up the turns
    // and hang.
    let borrada = dir.path().join("borrada.png");
    png(&borrada, 650, 100, 1);
    let borradas = [borrada];
    let queda = dir.path().join("queda.png");
    png(&queda, 650, 100, 9);

    let puerta = Puerta::default();
    let rx = pedir_y_retener(&rt, &cache, &borradas, &puerta);
    for _ in &borradas {
        rx.recv_timeout(Duration::from_secs(30)).expect("llega");
    }
    // Like the app: the screenshot is deleted and then its thumbnail, with the thumbnails
    // already decoded and not stored.
    for p in &borradas {
        fs::remove_file(p).unwrap();
        cache.forget(p.file_name().unwrap().to_str().unwrap());
    }
    // One that is still there signals when the queue has been stored.
    let (tx, rx2) = mpsc::channel();
    spawn_load(
        rt.handle(),
        Some(cache.clone()),
        queda.clone(),
        THUMB_WIDTH,
        move |_| tx.send(()).unwrap(),
    );
    puerta.abrir();
    rx2.recv_timeout(Duration::from_secs(30)).expect("llega");
    esperar_quieta(&cache_dir);

    assert_eq!(entradas(&cache_dir).len(), 1, "{:?}", entradas(&cache_dir));
}

#[test]
fn una_instancia_borrada_con_miniaturas_en_cola_no_recupera_su_carpeta() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    let juego = |id: &str| {
        paths
            .instance_dir(id)
            .unwrap()
            .join("game")
            .join("screenshots")
    };
    let rt = runtime();
    // Only one held (see the previous test).
    fs::create_dir_all(juego("uno")).unwrap();
    let uno = juego("uno").join("0.png");
    png(&uno, 650, 100, 1);
    let capturas = [uno];
    fs::create_dir_all(juego("dos")).unwrap();
    let otra = juego("dos").join("a.png");
    png(&otra, 650, 100, 9);

    let cache = Arc::new(ThumbCache::for_screenshot(&paths, &capturas[0]).unwrap());
    let puerta = Puerta::default();
    let rx = pedir_y_retener(&rt, &cache, &capturas, &puerta);
    for _ in &capturas {
        rx.recv_timeout(Duration::from_secs(30)).expect("llega");
    }
    // Like the app: the instance goes to the trash and its cache is deleted.
    let papelera = dir.path().join("papelera");
    fs::create_dir_all(&papelera).unwrap();
    fs::rename(paths.instance_dir("uno").unwrap(), papelera.join("uno")).unwrap();
    ThumbCache::forget_instance(&paths, "uno");

    // The one from another instance signals when the queue has been stored.
    let cache2 = Arc::new(ThumbCache::for_screenshot(&paths, &otra).unwrap());
    let (tx, rx2) = mpsc::channel();
    spawn_load(rt.handle(), Some(cache2), otra, THUMB_WIDTH, move |_| {
        tx.send(()).unwrap()
    });
    puerta.abrir();
    rx2.recv_timeout(Duration::from_secs(30)).expect("llega");
    esperar_quieta(&ThumbCache::instance_dir(&paths, "dos").unwrap());

    let uno = ThumbCache::instance_dir(&paths, "uno").unwrap();
    assert!(
        !uno.exists(),
        "la carpeta de la instancia borrada reapareció"
    );
}

proptest! {
    #![proptest_config(config(24))]

    /// Whatever the size, the thumbnail from the first time, from the second (already stored)
    /// and from no cache are the same image.
    #[test]
    fn la_guardada_es_la_que_se_veia(w in 1u32..1400, h in 1u32..40, tono in any::<u8>()) {
        let dir = tempfile::tempdir().unwrap();
        let cap = dir.path().join("x.png");
        png(&cap, w, h, tono);
        let cache = ThumbCache::new(dir.path().join("cache"));
        let esperada = bytes(&decode(&cap, THUMB_WIDTH).unwrap());
        prop_assert_eq!(bytes(&thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap()), esperada.clone());
        prop_assert_eq!(bytes(&thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap()), esperada);
        prop_assert_eq!(entradas(&dir.path().join("cache")).len(), 1);
    }
}

#[test]
fn las_miniaturas_de_instancias_que_ya_no_existen_se_borran_al_listar() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    for id in ["viva", "borrada"] {
        let carpeta = ThumbCache::instance_dir(&paths, id).unwrap();
        fs::create_dir_all(&carpeta).unwrap();
        fs::write(carpeta.join("x.thumb"), b"datos").unwrap();
    }
    ThumbCache::forget_orphans(&paths, &["viva".to_owned()]);
    assert!(ThumbCache::instance_dir(&paths, "viva").unwrap().join("x.thumb").exists());
    assert!(!ThumbCache::instance_dir(&paths, "borrada").unwrap().exists());
    // Without a thumbnails folder nothing happens.
    let otra = tempfile::tempdir().unwrap();
    ThumbCache::forget_orphans(&Paths::new(otra.path()), &[]);
}
