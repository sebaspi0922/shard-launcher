//! Cortar una importación a medias (cerrar la app, cancelar desde la UI o el MCP) no deja en
//! `instances/` una carpeta sin `instance.json` que ocupe el id sin salir en la lista, ni un
//! `backups/<id>` sin instancia, y no toca el origen. Se corta tras 0, 1, 2… despertares.

use std::collections::BTreeMap;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};

use lcore::import::{DotMinecraftImport, PrismImport, RoxyImportOptions};
use lcore::instance::Instance;
use lcore::{Core, Options};
use serde_json::json;

fn write(path: impl AsRef<Path>, content: impl AsRef<[u8]>) {
    let path = path.as_ref();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Todos los archivos bajo `root` con su contenido (rutas con `/` en todos los SO).
fn contenido(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, root, out);
            } else {
                let rel: Vec<_> = p
                    .strip_prefix(root)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                out.insert(rel.join("/"), fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// Corre `f` en un runtime propio y lo suelta tras `cortes` despertares. `true` si terminó
/// antes. Abrir el Core no cuenta. Soltar el runtime espera a la E/S que quedó en marcha.
fn cortar_tras<F, Fut>(datos: &Path, cortes: usize, f: F) -> bool
where
    F: FnOnce(Core) -> Fut,
    Fut: Future<Output = ()>,
{
    use std::task::Poll;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let terminada = rt.block_on(async {
        let core = Core::open(Options {
            data_dir: Some(datos.to_path_buf()),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let mut tarea = std::pin::pin!(f(core));
        let mut despertares = 0;
        std::future::poll_fn(|cx| {
            if despertares == cortes {
                return Poll::Ready(false);
            }
            despertares += 1;
            tarea.as_mut().poll(cx).map(|()| true)
        })
        .await
    });
    drop(rt);
    terminada
}

/// Lo que queda tras cortar: cada carpeta visible de `instances/` es una instancia entera con su
/// id, y cada `backups/<id>` es de una de ellas. Las ocultas (`.algo`) no pueden llevar
/// `instance.json`: no salen en la lista ni ocupan un id. Devuelve los ids.
fn instancias_coherentes(datos: &Path, corte: usize) -> Vec<String> {
    let mut ids = Vec::new();
    if let Ok(entradas) = fs::read_dir(datos.join("instances")) {
        for e in entradas {
            let d = e.unwrap().path();
            let carpeta = d.file_name().unwrap().to_string_lossy().into_owned();
            if carpeta.starts_with('.') {
                assert!(
                    !d.join("instance.json").exists(),
                    "corte {corte}: la temporal {carpeta} tiene instance.json"
                );
                continue;
            }
            let json = fs::read(d.join("instance.json")).unwrap_or_else(|_| {
                panic!("corte {corte}: {carpeta} se quedó sin instance.json y ocupa el id")
            });
            let inst: Instance = serde_json::from_slice(&json).unwrap();
            assert_eq!(inst.id, carpeta, "corte {corte}: id cruzado en {carpeta}");
            assert!(
                d.join("game").is_dir(),
                "corte {corte}: {carpeta} sin game/"
            );
            ids.push(carpeta);
        }
    }
    if let Ok(entradas) = fs::read_dir(datos.join("backups")) {
        for e in entradas {
            let id = e.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                ids.contains(&id),
                "corte {corte}: backups/{id} sin instancia ocupa el id"
            );
        }
    }
    ids.sort();
    ids
}

/// Corta `importar` tras cada número de despertares hasta que termina. Comprueba tras cada
/// corte lo de `instancias_coherentes`, que el origen sigue igual y, al terminar, los ids.
fn cortar_cada_vez<F, Fut>(construir: fn(&Path), esperados: &[&str], importar: F)
where
    F: Fn(Core, PathBuf) -> Fut,
    Fut: Future<Output = ()>,
{
    for cortes in 0..400 {
        let tmp = tempfile::tempdir().unwrap();
        let (origen, datos) = (tmp.path().join("origen"), tmp.path().join("datos"));
        construir(&origen);
        let antes = contenido(&origen);
        let terminada = cortar_tras(&datos, cortes, |core| importar(core, origen.clone()));
        let ids = instancias_coherentes(&datos, cortes);
        assert_eq!(
            contenido(&origen),
            antes,
            "corte {cortes}: cambió el origen"
        );
        if terminada {
            assert_eq!(ids, esperados, "corte {cortes}");
            return;
        }
        assert!(
            ids.iter().all(|id| esperados.contains(&id.as_str())),
            "corte {cortes}: {ids:?}"
        );
    }
    panic!("la importación no terminó en 400 despertares");
}

fn pack(mc: &str) -> String {
    json!({"components": [{"uid": "net.minecraft", "version": mc}], "formatVersion": 1}).to_string()
}

/// Prism con dos instancias: el corte también cae entre una y otra.
fn construir_prism(root: &Path) {
    for (carpeta, nombre) in [("uno", "Mundo Uno"), ("dos", "Mundo Dos")] {
        let d = root.join("instances").join(carpeta);
        write(d.join("instance.cfg"), format!("name={nombre}\n"));
        write(d.join("mmc-pack.json"), pack("1.20.1"));
        write(d.join(".minecraft/saves/Mundo/level.dat"), nombre);
        write(d.join(".minecraft/mods/a.jar"), b"mod-a");
        write(d.join(".minecraft/options.txt"), b"fov:70");
    }
}

#[test]
fn prism_cortado_no_deja_carpetas_sin_instancia() {
    cortar_cada_vez(
        construir_prism,
        &["mundo-dos", "mundo-uno"],
        |core, origen| async move {
            core.import_prism(&PrismImport {
                source: origen,
                instances: Vec::new(),
                force: false,
                dry_run: false,
            })
            .await
            .unwrap();
        },
    );
}

/// Roxy con una instancia con backups (van a `backups/<id>`) y su `.modrinth_sources.json`.
fn construir_roxy(root: &Path) {
    let d = root.join("game/accounts/acc/instances/principal-1700000000");
    write(
        d.join("instance.json"),
        json!({"id": "principal-1700000000", "name": "Principal", "mcVersion": "1.20.1",
               "loaderType": "fabric", "loaderVersion": "0.15.0", "createdAt": 1_700_000_000})
        .to_string(),
    );
    write(d.join("mods/sodium.jar"), b"sodium");
    write(d.join("saves/Mundo/level.dat"), b"lvl");
    write(d.join("options.txt"), b"fov:70");
    write(
        d.join(".modrinth_sources.json"),
        json!({"mods/sodium.jar": {"download_url": null, "sha1": "aaaa"}}).to_string(),
    );
    write(d.join("backups/backup-1700000100.zip"), b"zip-1");
    write(
        d.join("backups/.backups.json"),
        json!([{"id": "backup-1700000100", "createdAt": 1_700_000_150, "sizeBytes": 5,
                "pinned": false, "label": null, "automatic": false}])
        .to_string(),
    );
}

#[test]
fn roxy_cortado_no_deja_carpetas_sin_instancia() {
    cortar_cada_vez(construir_roxy, &["principal"], |core, origen| async move {
        core.import_roxy(&RoxyImportOptions {
            source_root: origen,
            link_shared: false,
            ..RoxyImportOptions::default()
        })
        .await
        .unwrap();
    });
}

/// Crea una instancia ajena `principal` con su `backups/principal`, como las dejaría Shard, si
/// el id está libre (otro proceso no podría quitárselo a una instancia). `true` si la creó.
fn ocupar_principal(datos: &Path) -> bool {
    let d = datos.join("instances/principal");
    fs::create_dir_all(datos.join("instances")).unwrap();
    if fs::create_dir(&d).is_err() {
        return false;
    }
    write(d.join("game/saves/Ajeno/level.dat"), b"ajeno");
    write(datos.join("backups/principal/backup-1.zip"), b"zip-ajeno");
    write(
        d.join("instance.json"),
        json!({"schema": 1, "id": "principal", "name": "Ajena", "created_at": 1,
               "game": {"mc": "1.20.1", "loader": "vanilla"}})
        .to_string(),
    );
    true
}

/// Lo ajeno (`instances/principal` y `backups/principal`), byte a byte.
fn ajeno(datos: &Path) -> [BTreeMap<String, Vec<u8>>; 2] {
    [
        contenido(&datos.join("instances/principal")),
        contenido(&datos.join("backups/principal")),
    ]
}

/// Roxy con el id `principal` de otra instancia: ya ocupado al empezar (`antes`) o, si no,
/// ocupado a mitad, justo antes del despertar `cortes / 2` de la importación. Tras cada corte
/// lo ajeno sigue igual byte a byte y, al terminar, la importada está en `principal-2`.
fn roxy_con_el_id_ocupado(antes: bool) {
    let referencia = tempfile::tempdir().unwrap();
    assert!(ocupar_principal(referencia.path()));
    let esperado = ajeno(referencia.path());
    for cortes in 0..800 {
        let tmp = tempfile::tempdir().unwrap();
        let (origen, datos) = (tmp.path().join("origen"), tmp.path().join("datos"));
        construir_roxy(&origen);
        let ocupada = std::cell::Cell::new(antes && ocupar_principal(&datos));
        let ocupar_en = (!antes).then_some(cortes / 2);
        let (datos_ref, ocupada_ref) = (&datos, &ocupada);
        let terminada = cortar_tras(&datos, cortes, |core| async move {
            let opts = RoxyImportOptions {
                source_root: origen.clone(),
                link_shared: false,
                ..RoxyImportOptions::default()
            };
            let mut importar = std::pin::pin!(core.import_roxy(&opts));
            let mut despertares = 0;
            std::future::poll_fn(|cx| {
                if Some(despertares) == ocupar_en && ocupar_principal(datos_ref) {
                    ocupada_ref.set(true);
                }
                despertares += 1;
                importar.as_mut().poll(cx)
            })
            .await
            .unwrap();
        });
        let ids = instancias_coherentes(&datos, cortes);
        if ocupada.get() {
            assert_eq!(ajeno(&datos), esperado, "corte {cortes}: cambió lo ajeno");
        }
        match (terminada, ocupada.get()) {
            (true, true) => {
                assert_eq!(ids, ["principal", "principal-2"], "corte {cortes}");
                let nuestra = datos.join("backups/principal-2/backup-1700000100.zip");
                assert_eq!(fs::read(nuestra).unwrap(), b"zip-1", "corte {cortes}");
                if antes {
                    return;
                }
            }
            // Se ocupa después de terminar: ya se probaron todos los momentos.
            (true, false) => return,
            (false, _) => assert!(
                ids.iter()
                    .all(|id| ["principal", "principal-2"].contains(&id.as_str())),
                "corte {cortes}: {ids:?}"
            ),
        }
    }
    panic!("la importación no terminó en 800 despertares");
}

#[test]
fn roxy_cortado_con_el_id_ya_ocupado_no_toca_lo_ajeno() {
    roxy_con_el_id_ocupado(true);
}

#[test]
fn roxy_cortado_con_el_id_ocupado_a_mitad_no_toca_lo_ajeno() {
    roxy_con_el_id_ocupado(false);
}

fn construir_dot_minecraft(root: &Path) {
    write(
        root.join("versions/1.20.1/1.20.1.json"),
        json!({"id": "1.20.1", "type": "release", "mainClass": "x"}).to_string(),
    );
    write(root.join("saves/Mundo/level.dat"), b"lvl");
    write(root.join("mods/a.jar"), b"mod-a");
    write(root.join("options.txt"), b"fov:90");
}

#[test]
fn dot_minecraft_cortado_no_deja_carpetas_sin_instancia() {
    cortar_cada_vez(
        construir_dot_minecraft,
        &["oficial"],
        |core, origen| async move {
            let mut opts = DotMinecraftImport::new(origen);
            opts.name = Some("Oficial".into());
            core.import_dot_minecraft(&opts).await.unwrap();
        },
    );
}
