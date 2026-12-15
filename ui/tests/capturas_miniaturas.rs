//! Miniaturas de capturas con caché en disco: la imagen que se ve es la misma
//! con caché y sin ella, la guardada se reutiliza mientras la captura no
//! cambie (ruta, fecha y tamaño), se descarta cuando cambia o está danada, y
//! se borra con la captura y con la instancia. Se guarda comprimida.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use lcore::paths::Paths;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};
use shard_ui::screenshots::{THUMB_WIDTH, ThumbCache, decode, spawn_load, thumbnail};

/// Semilla fija y sin archivo de regresiones.
fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

/// PNG de `w`×`h` con un degradado que depende de `tono` (así dos capturas
/// distintas dan miniaturas distintas).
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

/// Archivos de la caché (sin escrituras a medias).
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
    assert!(peso < en_bruto / 2, "{peso} bytes guardados para {en_bruto} en bruto");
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

    // El original deja de poderse decodificar pero conserva fecha y tamaño:
    // la miniatura sale de la caché.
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

    // Misma medida, otra imagen, otra fecha.
    let t = fecha(&cap);
    png(&cap, 1000, 500, 200);
    poner_fecha(&cap, t + Duration::from_secs(30));
    let nueva = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_ne!(bytes(&nueva), bytes(&vieja));
    assert_eq!(bytes(&nueva), bytes(&decode(&cap, THUMB_WIDTH).unwrap()));

    // Otra medida y la misma fecha.
    let t = fecha(&cap);
    png(&cap, 1500, 500, 9);
    poner_fecha(&cap, t);
    let otra = thumbnail(Some(&cache), &cap, THUMB_WIDTH).unwrap();
    assert_eq!((otra.width(), otra.height()), (600, 200));
    assert_eq!(bytes(&otra), bytes(&decode(&cap, THUMB_WIDTH).unwrap()));

    // Sigue habiendo una sola miniatura de la captura.
    assert_eq!(entradas(&dir.path().join("cache")).len(), 1);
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
        // Misma longitud, un byte cambiado en medio de los datos.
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
        // Y queda arreglada para la próxima.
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
    // La «carpeta» de la caché es un archivo.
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

    // La que queda es la de `b.png`: sale de la caché aunque el original ya no se lea.
    let (t, len) = (fecha(&b), fs::metadata(&b).unwrap().len());
    fs::write(&b, vec![0u8; len as usize]).unwrap();
    poner_fecha(&b, t);
    assert!(thumbnail(Some(&cache), &b, THUMB_WIDTH).is_some());
    // Y la de `a.png` ya no existe: sin ella hay que decodificar, y no se puede.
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
    // Sin carpeta no hay nada que hacer ni falla.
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
        assert_eq!(entradas(&ThumbCache::instance_dir(&paths, id).unwrap()).len(), 1);
    }
    // Una captura de fuera de las instancias no usa caché.
    assert!(ThumbCache::for_screenshot(&paths, &dir.path().join("suelta").join("a.png")).is_none());

    ThumbCache::forget_instance(&paths, "uno");
    assert!(!ThumbCache::instance_dir(&paths, "uno").unwrap().exists());
    assert_eq!(entradas(&ThumbCache::instance_dir(&paths, "dos").unwrap()).len(), 1);
    // Borrarla otra vez, o con un id vacío, no toca nada más.
    ThumbCache::forget_instance(&paths, "uno");
    ThumbCache::forget_instance(&paths, "");
    assert_eq!(entradas(&ThumbCache::instance_dir(&paths, "dos").unwrap()).len(), 1);
}

#[test]
fn un_id_que_se_sale_de_su_carpeta_no_borra_nada() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::new(dir.path());
    // Otra caché de los datos (la de http, por ejemplo) y la de una instancia.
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

    // Dos veces: sin miniaturas guardadas y con ellas.
    for _ in 0..2 {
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
        // Con plazo: si alguna nunca llama a `done`, el test falla en vez de colgarse.
        let mut llegadas: Vec<_> = (0..archivos.len())
            .map(|_| rx.recv_timeout(Duration::from_secs(30)).expect("llega cada miniatura"))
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
    assert_eq!(entradas(&dir.path().join("cache")).len(), archivos.len());
    sin_restos(&dir.path().join("cache"));

    // La imagen completa del visor no pasa por la caché.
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

    // Un archivo ilegible responde `None` (la UI se queda con el paisaje).
    let rota = dir.path().join("rota.png");
    fs::write(&rota, b"nada").unwrap();
    let (tx, rx) = mpsc::channel();
    spawn_load(rt.handle(), None, rota, THUMB_WIDTH, move |px| {
        tx.send(px.is_none()).unwrap()
    });
    assert!(rx.recv_timeout(Duration::from_secs(30)).unwrap());
}

proptest! {
    #![proptest_config(config(24))]

    /// Sea cual sea la medida, la miniatura de la primera vez, la de la
    /// segunda (ya guardada) y la de sin caché son la misma imagen.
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
