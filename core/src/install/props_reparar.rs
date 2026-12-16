//! Propiedades de reparar: el jar del loader y las copias de assets en
//! `virtual/` y `resources/` acaban iguales a su origen, sea cual sea el
//! estado en que las dejó una descarga a medias o un objeto corrupto.

use std::path::Path;
use std::sync::Arc;

use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::Options;
use crate::download::Verify;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn sha1_hex(data: &[u8]) -> String {
    hex::encode(<sha1::Sha1 as sha1::Digest>::digest(data))
}

/// Mismo contenido pero con un byte distinto (en `i % len`): misma longitud.
fn volteado(data: &[u8], i: usize) -> Vec<u8> {
    let mut v = data.to_vec();
    if !v.is_empty() {
        let n = v.len();
        v[i % n] ^= 0xff;
    }
    v
}

/// Estado en el que `dst` (o una copia de assets) está antes de reparar.
#[derive(Debug, Clone)]
enum Estado {
    Ausente,
    Correcto,
    /// Mismo tamaño, otro contenido (un byte volteado en esa posición).
    MismoTamano(usize),
    /// Otro tamaño: cortado o con basura al final.
    OtroTamano(usize),
}

fn estado() -> impl Strategy<Value = Estado> {
    prop_oneof![
        Just(Estado::Ausente),
        Just(Estado::Correcto),
        any::<usize>().prop_map(Estado::MismoTamano),
        (1..40usize).prop_map(Estado::OtroTamano),
    ]
}

/// Deja `dst` en el estado indicado respecto de `origen`.
fn preparar(dst: &Path, origen: &[u8], e: &Estado) {
    match e {
        Estado::Ausente => {}
        Estado::Correcto => write(dst, origen),
        Estado::MismoTamano(i) => write(dst, &volteado(origen, *i)),
        Estado::OtroTamano(n) => {
            let mut v = origen.to_vec();
            v.extend(std::iter::repeat_n(b'x', *n));
            write(dst, &v);
        }
    }
}

/// Qué le pasó a `dst` antes de `link_or_copy`.
#[derive(Debug, Clone)]
enum Previo {
    Ninguno,
    /// Un archivo suelto con ese estado.
    Suelto(Estado),
    /// Mismo contenido, pero en otro archivo (no es un enlace).
    CopiaAparte,
    /// Enlace duro vigente a `src`.
    Enlace,
    /// Enlace duro roto: `src` se reemplazó por un rename con contenido nuevo
    /// del mismo tamaño (como al volver a bajar el jar base al reparar).
    EnlaceRoto(usize),
}

fn previo() -> impl Strategy<Value = Previo> {
    prop_oneof![
        Just(Previo::Ninguno),
        estado().prop_map(Previo::Suelto),
        Just(Previo::CopiaAparte),
        Just(Previo::Enlace),
        any::<usize>().prop_map(Previo::EnlaceRoto),
    ]
}

#[cfg(unix)]
fn inodo(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(p).unwrap().ino()
}

proptest! {
    // Más pasos de reducción que el valor por defecto: los vectores de hasta
    // 4 KiB tardan en llegar al caso mínimo.
    #![proptest_config(ProptestConfig { max_shrink_iters: 8192, ..config(96) })]

    /// Para cualquier contenido de `src` y cualquier estado previo de `dst`,
    /// `link_or_copy` deja `dst` con los bytes de `src` sin tocar `src`, y
    /// una segunda llamada no cambia nada (ni el contenido ni, en Unix, el
    /// archivo: no vuelve a enlazar). Un enlace vigente se respeta.
    #[test]
    fn link_or_copy_deja_dst_igual_a_src(
        contenido in prop::collection::vec(any::<u8>(), 0..4096),
        previo in previo(),
    ) {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("base/base.jar");
        let dst = dir.path().join("loader/loader.jar");
        write(&src, &contenido);
        let mut esperado = contenido.clone();
        match &previo {
            Previo::Ninguno => {}
            Previo::Suelto(e) => preparar(&dst, &contenido, e),
            Previo::CopiaAparte => write(&dst, &contenido),
            Previo::Enlace => {
                std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
                // Si el sistema de archivos no deja enlazar, `dst` queda ausente.
                let _ = std::fs::hard_link(&src, &dst);
            }
            Previo::EnlaceRoto(i) => {
                std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
                let enlazado = std::fs::hard_link(&src, &dst).is_ok();
                if !enlazado {
                    write(&dst, &contenido);
                }
                // `src` se vuelve a bajar: archivo nuevo y rename encima.
                esperado = volteado(&contenido, *i);
                let tmp = dir.path().join("base/base.jar.part");
                write(&tmp, &esperado);
                std::fs::rename(&tmp, &src).unwrap();
            }
        }

        let rt = rt();
        rt.block_on(link_or_copy(&src, &dst)).unwrap();
        prop_assert_eq!(std::fs::read(&dst).unwrap(), esperado.clone(), "{:?}", previo);
        prop_assert_eq!(std::fs::read(&src).unwrap(), esperado.clone());

        #[cfg(unix)]
        let antes = inodo(&dst);
        rt.block_on(link_or_copy(&src, &dst)).unwrap();
        prop_assert_eq!(std::fs::read(&dst).unwrap(), esperado.clone());
        prop_assert_eq!(std::fs::read(&src).unwrap(), esperado);
        #[cfg(unix)]
        prop_assert_eq!(inodo(&dst), antes, "la segunda llamada rehízo dst");
    }
}

/// Un objeto del índice y el estado de sus dos copias.
#[derive(Debug, Clone)]
struct Objeto {
    contenido: Vec<u8>,
    en_virtual: Estado,
    en_resources: Estado,
}

fn objeto() -> impl Strategy<Value = Objeto> {
    (
        prop::collection::vec(any::<u8>(), 1..64),
        estado(),
        estado(),
    )
        .prop_map(|(contenido, en_virtual, en_resources)| Objeto {
            contenido,
            en_virtual,
            en_resources,
        })
}

fn verify() -> impl Strategy<Value = Verify> {
    prop_oneof![Just(Verify::Size), Just(Verify::Full)]
}

/// Todos los archivos de `dir` con su contenido y fecha de modificación.
fn instantanea(dir: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut pend = vec![dir.to_path_buf()];
    while let Some(d) = pend.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                pend.push(p);
            } else {
                let m = std::fs::metadata(&p).unwrap().modified().unwrap();
                out.push((p.clone(), std::fs::read(&p).unwrap(), m));
            }
        }
    }
    out.sort();
    out
}

proptest! {
    #![proptest_config(config(48))]

    /// Índice antiguo (`virtual` y `map_to_resources`) con 1 a 5 objetos y
    /// cualquier estado de sus copias:
    ///
    /// - reparar (`Verify::Full`) deja toda copia, en `virtual/` y en
    ///   `resources/`, igual a su objeto de `assets/objects`;
    /// - un arranque normal (`Verify::Size`) rehace en `virtual/` lo que falta
    ///   o tiene otro tamaño, y en `resources/` solo crea lo que falta: una
    ///   copia que ya existe, aunque difiera, no se toca;
    /// - repetir la operación no cambia ni bytes ni fecha de modificación.
    #[test]
    fn reparar_deja_las_copias_iguales_a_los_objetos(
        objetos in prop::collection::vec(objeto(), 1..6),
        verify in verify(),
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("juego");
        let rt = rt();
        rt.block_on(async {
            let core = Core::open(Options {
                data_dir: Some(tmp.path().join("datos")),
                secrets: Some(Arc::new(MemoryStore::default())),
                offline: true,
                ..Options::default()
            })
            .await
            .unwrap();
            let paths = core.paths();
            let assets = paths.assets_dir();
            write(&paths.versions_dir().join("viejo/viejo.jar"), b"cliente");
            // El nombre lleva el índice: contenidos repetidos comparten objeto.
            let mut mapa = serde_json::Map::new();
            for (i, o) in objetos.iter().enumerate() {
                let hash = sha1_hex(&o.contenido);
                write(&assets.join("objects").join(&hash[..2]).join(&hash), &o.contenido);
                mapa.insert(format!("sound/{i}.ogg"), json!({ "hash": hash, "size": o.contenido.len() }));
            }
            let indice = serde_json::to_vec(&json!({
                "virtual": true, "map_to_resources": true, "objects": mapa
            }))
            .unwrap();
            write(&assets.join("indexes/legacy.json"), &indice);
            let version = json!({
                "id": "viejo",
                "downloads": { "client": { "url": "http://sin-red.invalid/x", "sha1": sha1_hex(b"cliente"), "size": 7 } },
                "assetIndex": { "id": "legacy", "url": "http://sin-red.invalid/x", "sha1": sha1_hex(&indice), "size": indice.len() },
                "libraries": []
            });
            write(
                &paths.versions_dir().join("viejo/viejo.json"),
                &serde_json::to_vec(&version).unwrap(),
            );
            let virtual_dir = assets.join("virtual/legacy");
            for (i, o) in objetos.iter().enumerate() {
                let nombre = format!("sound/{i}.ogg");
                preparar(&virtual_dir.join(&nombre), &o.contenido, &o.en_virtual);
                preparar(&game.join("resources").join(&nombre), &o.contenido, &o.en_resources);
            }

            let instalado = core.install_version("viejo", verify).await.unwrap();
            core.map_assets_to_resources_with(&instalado.assets, &game, verify).await.unwrap();

            for (i, o) in objetos.iter().enumerate() {
                let nombre = format!("sound/{i}.ogg");
                let en_virtual = std::fs::read(virtual_dir.join(&nombre)).unwrap();
                let en_resources = std::fs::read(game.join("resources").join(&nombre)).unwrap();
                let ctx = format!("{verify:?} {o:?}");
                let previa = |e: &Estado| match e {
                    Estado::Ausente => None,
                    Estado::Correcto => Some(o.contenido.clone()),
                    Estado::MismoTamano(k) => Some(volteado(&o.contenido, *k)),
                    Estado::OtroTamano(n) => {
                        let mut v = o.contenido.clone();
                        v.extend(std::iter::repeat_n(b'x', *n));
                        Some(v)
                    }
                };
                match verify {
                    Verify::Full => {
                        prop_assert_eq!(&en_virtual, &o.contenido, "virtual: {}", ctx);
                        prop_assert_eq!(&en_resources, &o.contenido, "resources: {}", ctx);
                    }
                    Verify::Size => {
                        // `virtual/` se rehace si falta o cambia el tamaño.
                        if !matches!(o.en_virtual, Estado::MismoTamano(_)) {
                            prop_assert_eq!(&en_virtual, &o.contenido, "virtual: {}", ctx);
                        }
                        // `resources/`: lo que existía no se toca; lo que faltaba se crea.
                        prop_assert_eq!(
                            Some(en_resources),
                            previa(&o.en_resources).or_else(|| Some(o.contenido.clone())),
                            "resources: {}", ctx
                        );
                    }
                }
            }

            // Repetir no cambia nada.
            let antes = (instantanea(&virtual_dir), instantanea(&game));
            let instalado = core.install_version("viejo", verify).await.unwrap();
            core.map_assets_to_resources_with(&instalado.assets, &game, verify).await.unwrap();
            prop_assert!(antes == (instantanea(&virtual_dir), instantanea(&game)), "{verify:?}: la segunda pasada cambió algo");
            Ok(())
        })?;
    }
}
