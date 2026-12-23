//! Repair properties: the loader jar and the asset copies in `virtual/` and `resources/`
//! end up equal to their origin, whatever state a half-finished download or a corrupt
//! object left them in.

use std::path::Path;
use std::sync::Arc;

use proptest::prelude::*;
use serde_json::json;

use super::*;
use crate::Options;
use crate::download::Verify;
use crate::proptest_util::config;
use crate::secrets::MemoryStore;
use crate::testutil::sha1_hex;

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

/// Same content but with one byte different (at `i % len`): same length.
fn volteado(data: &[u8], i: usize) -> Vec<u8> {
    let mut v = data.to_vec();
    if !v.is_empty() {
        let n = v.len();
        v[i % n] ^= 0xff;
    }
    v
}

/// State `dst` (or an asset copy) is in before repairing.
#[derive(Debug, Clone)]
enum Estado {
    Ausente,
    Correcto,
    /// Same size, other content (one byte flipped at that position).
    MismoTamano(usize),
    /// Another size: truncated or with garbage at the end.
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

/// Leaves `dst` in the indicated state with respect to `origen`.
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

/// What happened to `dst` before `link_or_copy`.
#[derive(Debug, Clone)]
enum Previo {
    Ninguno,
    /// A loose file in that state.
    Suelto(Estado),
    /// Same content, but in another file (it is not a link).
    CopiaAparte,
    /// Enlace duro vigente a `src`.
    Enlace,
    /// Broken hard link: `src` was replaced by a rename with new content of the same size
    /// (as when downloading the base jar again while repairing).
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
    // More shrink steps than the default: vectors of up to 4 KiB take long to reach the
    // minimal case.
    #![proptest_config(ProptestConfig { max_shrink_iters: 8192, ..config(96) })]

    /// For any content of `src` and any previous state of `dst`, `link_or_copy` leaves `dst`
    /// with the bytes of `src` without touching `src`, and a second call changes nothing (neither
    /// the content nor, on Unix, the file: it does not link again). A link still in force is
    /// respected.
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
                // If the file system does not allow linking, `dst` is left absent.
                let _ = std::fs::hard_link(&src, &dst);
            }
            Previo::EnlaceRoto(i) => {
                std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
                let enlazado = std::fs::hard_link(&src, &dst).is_ok();
                if !enlazado {
                    write(&dst, &contenido);
                }
                // `src` is downloaded again: new file and rename on top.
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

/// An index object and the state of its two copies.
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

/// All the files in `dir` with their content and modification date.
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

    /// Old index (`virtual` and `map_to_resources`) with 1 to 5 objects and any state of their
    /// copies:
    ///
    /// - repairing (`Verify::Full`) leaves every copy, in `virtual/` and in `resources/`, equal
    ///   to its object in `assets/objects`;
    /// - a normal start (`Verify::Size`) redoes in `virtual/` what is missing or has another
    ///   size, and in `resources/` only creates what is missing: a copy that already exists,
    ///   even if it differs, is not touched;
    /// - repeating the operation changes neither bytes nor modification date.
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
            // The name carries the index: repeated contents share an object.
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
                    Verify::Hash => unreachable!("only for modpacks"),
                    Verify::Full => {
                        prop_assert_eq!(&en_virtual, &o.contenido, "virtual: {}", ctx);
                        prop_assert_eq!(&en_resources, &o.contenido, "resources: {}", ctx);
                    }
                    Verify::Size => {
                        // `virtual/` is redone if it is missing or the size changes.
                        if !matches!(o.en_virtual, Estado::MismoTamano(_)) {
                            prop_assert_eq!(&en_virtual, &o.contenido, "virtual: {}", ctx);
                        }
                        // `resources/`: what existed is not touched; what was missing is created.
                        prop_assert_eq!(
                            Some(en_resources),
                            previa(&o.en_resources).or_else(|| Some(o.contenido.clone())),
                            "resources: {}", ctx
                        );
                    }
                }
            }

            // Repeating changes nothing.
            let antes = (instantanea(&virtual_dir), instantanea(&game));
            let instalado = core.install_version("viejo", verify).await.unwrap();
            core.map_assets_to_resources_with(&instalado.assets, &game, verify).await.unwrap();
            prop_assert!(antes == (instantanea(&virtual_dir), instantanea(&game)), "{verify:?}: la segunda pasada cambió algo");
            Ok(())
        })?;
    }
}
