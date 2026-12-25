//! Properties of content and modpacks: repeated install, backup before updating and
//! the modpack cache by URL.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;
use wiremock::matchers::path_regex;

use super::*;
use crate::backup::BackupEntry;
use crate::launch::GameInfo;
use crate::proptest_util::config;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Everything under `dir` (relative path -> content; `None` = folder).
fn arbol(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn go(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if p.is_dir() {
                out.insert(rel, None);
                go(base, &p, out);
            } else {
                out.insert(rel, Some(std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    go(dir, dir, &mut out);
    out
}

fn fake_game(env: &Env, instance_id: &str) {
    abrir_juego(&env.core, instance_id);
}

/// Registers a running game; works from any thread (waits if the registry is busy
/// for an instant).
fn abrir_juego(core: &Core, instance_id: &str) {
    loop {
        if let Ok(mut games) = core.inner.games.try_lock() {
            games.insert(
                "7".parse().unwrap(),
                GameInfo {
                    game_id: "7".parse().unwrap(),
                    instance_id: instance_id.to_owned(),
                    pid: None,
                    started_at: 0,
                },
            );
            return;
        }
        std::thread::yield_now();
    }
}

// ---------------------------------------------------------------------------
// content install repetido y --dry-run
// ---------------------------------------------------------------------------

/// Four mods; 1 depends on 0 and 3 on 2.
async fn montar_proyectos(env: &Env) {
    for (i, dep) in [None, Some("P0"), None, Some("P2")].into_iter().enumerate() {
        let (id, file, data) = (format!("P{i}"), format!("p{i}.jar"), format!("datos-{i}"));
        mount_project(&env.server, &id, "mod").await;
        let version = format!("v-{id}");
        let mut v = Ver::new(&version, &id, &file, data.as_bytes());
        if let Some(d) = dep {
            v.deps.push((d, "required"));
        }
        mount_versions(&env.server, &id, vec![v.json(&env.server)]).await;
        mount_file(&env.server, &file, data.as_bytes()).await;
    }
}

fn ids(v: &[usize]) -> Vec<String> {
    v.iter().map(|i| format!("P{i}")).collect()
}

/// Whatever the requested list (with repeats, dependencies and already installed
/// projects): `--dry-run` touches nothing and announces the same as what is later
/// installed, repeating the command installs nothing and changes nothing (it skips
/// what is already there), and the order in which it is requested does not change
/// which files remain.
#[test]
fn instalar_es_idempotente_y_el_dry_run_no_toca_nada() {
    let rt = runtime();
    let env = rt.block_on(async {
        let env = env().await;
        montar_proyectos(&env).await;
        env
    });
    let estrategia = (
        prop::collection::vec(0usize..4, 1..6),
        prop::collection::vec(0usize..4, 0..3),
    );
    TestRunner::new(config(16))
        .run(&estrategia, |(pedido, previo)| {
            let inst = rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric));
            let dir = env.core.instance_dir(&inst.id).unwrap();
            let instalar = |inst: &Instance, p: &[String], dry_run: bool| {
                let p: Vec<&str> = p.iter().map(String::as_str).collect();
                rt.block_on(env.content.install_many(
                    &inst.id,
                    Source::Modrinth,
                    &p,
                    None,
                    None,
                    dry_run,
                ))
            };
            if !previo.is_empty() {
                instalar(&inst, &ids(&previo), false).unwrap();
            }
            let antes = arbol(&dir);

            let plan = instalar(&inst, &ids(&pedido), true).unwrap();
            prop_assert!(plan.dry_run);
            prop_assert_eq!(&arbol(&dir), &antes, "el dry-run cambió la instancia");

            let hecho = instalar(&inst, &ids(&pedido), false).unwrap();
            let mut planeado: Vec<_> = plan.installed.iter().map(|i| i.file.clone()).collect();
            let mut real: Vec<_> = hecho.installed.iter().map(|i| i.file.clone()).collect();
            planeado.sort();
            real.sort();
            prop_assert_eq!(planeado, real, "el dry-run no anunciaba lo que se instaló");
            let despues = arbol(&dir);

            for dry_run in [true, false] {
                let otra = instalar(&inst, &ids(&pedido), dry_run).unwrap();
                prop_assert!(
                    otra.installed.is_empty(),
                    "repetir instaló {:?}",
                    otra.installed
                );
                let omitidos: Vec<_> = otra.skipped.iter().map(|s| s.project_id.clone()).collect();
                for p in ids(&pedido) {
                    prop_assert!(
                        omitidos.contains(&p),
                        "{p} no figura como omitido: {omitidos:?}"
                    );
                }
                prop_assert_eq!(&arbol(&dir), &despues, "repetir cambió la instancia");
            }

            // Same set of mods requested in reverse, in another instance.
            let otra = rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric));
            let (mut p2, mut v2) = (ids(&pedido), ids(&previo));
            p2.reverse();
            v2.reverse();
            if !v2.is_empty() {
                instalar(&otra, &v2, false).unwrap();
            }
            instalar(&otra, &p2, false).unwrap();
            let mods =
                |i: &Instance| arbol(&env.core.instance_game_dir(&i.id).unwrap().join("mods"));
            prop_assert_eq!(mods(&otra), mods(&inst));
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------------------
// content updates --apply: backup before touching anything and backup returned on failure
// ---------------------------------------------------------------------------

struct Actualizacion {
    n: usize,
    resultado: Result<UpdatesReport>,
    backup: Option<BackupEntry>,
    mods_antes: BTreeMap<String, Option<Vec<u8>>>,
    mods_despues: BTreeMap<String, Option<Vec<u8>>>,
    /// Backups that the instance lists.
    listados: Vec<String>,
    /// Content of `game/mods/…` in the zip of the returned backup.
    en_el_zip: BTreeMap<String, Vec<u8>>,
}

fn viejo(i: usize) -> String {
    format!("m{i}-1.jar")
}
fn nuevo(i: usize) -> String {
    format!("m{i}-2.jar")
}
fn datos_viejos(i: usize) -> Vec<u8> {
    format!("viejo-{i}").into_bytes()
}

/// `n` installed mods with a new version each; the download of the new one for
/// `fallo` gives 404; with `abierto` there is a running game from the start, and
/// with `abre_en` it updates one at a time (`update_with_backup` with a single
/// backup, like the doctor fixes) and the game opens right when the new version of
/// that mod is downloaded.
fn actualizar(
    rt: &tokio::runtime::Runtime,
    n: usize,
    fallo: Option<usize>,
    abierto: bool,
    abre_en: Option<usize>,
) -> Actualizacion {
    let env = rt.block_on(env());
    let inst = rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric));
    let mods = env.core.instance_game_dir(&inst.id).unwrap().join("mods");
    let mut respuesta = serde_json::Map::new();
    rt.block_on(async {
        for i in 0..n {
            let id = format!("U{i}");
            mount_simple(&env.server, &id, "mod", &viejo(i), &datos_viejos(i)).await;
            env.content
                .install(&inst.id, Source::Modrinth, &id, None, None)
                .await
                .unwrap();
            let (vid, archivo) = (format!("w{i}"), nuevo(i));
            let datos = format!("nuevo-{i}");
            let mut v = Ver::new(&vid, &id, &archivo, datos.as_bytes());
            v.number = "2.0.0";
            respuesta.insert(sha1_hex(&datos_viejos(i)), v.json(&env.server));
            if abre_en == Some(i) {
                let (core, id, cuerpo) = (env.core.clone(), inst.id.clone(), datos.into_bytes());
                Mock::given(method("GET"))
                    .and(path(format!("/files/{}", nuevo(i))))
                    .respond_with(move |_: &wiremock::Request| {
                        abrir_juego(&core, &id);
                        ResponseTemplate::new(200).set_body_bytes(cuerpo.clone())
                    })
                    .mount(&env.server)
                    .await;
            } else if fallo != Some(i) {
                mount_file(&env.server, &nuevo(i), datos.as_bytes()).await;
            }
        }
        Mock::given(method("POST"))
            .and(path("/v2/version_files/update"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Object(respuesta)))
            .mount(&env.server)
            .await;
    });
    if abierto {
        fake_game(&env, &inst.id);
    }
    let mods_antes = arbol(&mods);
    let mut backup = None;
    let resultado = if abre_en.is_some() {
        rt.block_on(async {
            for i in 0..n {
                let hecho = env
                    .content
                    .update_with_backup(&inst.id, &viejo(i), &[], &mut backup)
                    .await?;
                assert!(hecho.is_some(), "la {i} tenía actualización");
            }
            Ok::<_, crate::Error>(UpdatesReport {
                instance_id: inst.id.clone(),
                dry_run: false,
                backup: backup.clone(),
                updates: Vec::new(),
                applied: Vec::new(),
                dependencies: Vec::new(),
                warnings: Vec::new(),
            })
        })
    } else {
        rt.block_on(env.content.apply_updates(&inst.id, false, &mut backup))
    };
    let listados = rt
        .block_on(env.core.list_backups(&inst.id))
        .unwrap()
        .into_iter()
        .map(|b| b.id)
        .collect();
    let mut en_el_zip = BTreeMap::new();
    if let Some(b) = &backup {
        let zip = env
            .dir
            .path()
            .join("backups")
            .join(&inst.id)
            .join(format!("{}.zip", b.id));
        let mut zip = zip::ZipArchive::new(std::fs::File::open(zip).unwrap()).unwrap();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).unwrap();
            let nombre = f.name().unwrap().into_owned();
            if nombre.starts_with("game/mods/") && f.is_file() {
                let mut buf = Vec::new();
                f.read_to_end(&mut buf).unwrap();
                en_el_zip.insert(nombre, buf);
            }
        }
    }
    Actualizacion {
        n,
        resultado,
        backup,
        mods_antes,
        mods_despues: arbol(&mods),
        listados,
        en_el_zip,
    }
}

/// With any number of updates, a download failure of any of them, and the game open
/// or not: if `mods/` ends up being touched, there is first a backup with all the
/// original files; if the backup cannot be made, `mods/` stays the same.
#[test]
fn actualizar_hace_backup_antes_de_tocar_los_mods() {
    let rt = runtime();
    let estrategia =
        (1usize..5).prop_flat_map(|n| (Just(n), prop::option::of(0..n), any::<bool>()));
    TestRunner::new(config(12))
        .run(&estrategia, |(n, fallo, abierto)| {
            let a = actualizar(&rt, n, fallo, abierto, None);
            if abierto {
                let e = a.resultado.as_ref().unwrap_err();
                prop_assert_eq!(e.kind(), "instance_running");
                prop_assert_eq!(&a.mods_despues, &a.mods_antes, "cambió mods/ sin backup");
                prop_assert!(a.listados.is_empty() && a.backup.is_none());
                return Ok(());
            }
            if a.mods_despues != a.mods_antes {
                let b = a.backup.as_ref();
                prop_assert!(b.is_some(), "se tocó mods/ sin backup previo");
                prop_assert!(a.listados.contains(&b.unwrap().id));
                for i in 0..a.n {
                    prop_assert_eq!(
                        a.en_el_zip.get(&format!("game/mods/{}", viejo(i))),
                        Some(&datos_viejos(i)),
                        "el backup no trae el original de {}",
                        viejo(i)
                    );
                }
            }
            prop_assert_eq!(a.resultado.is_ok(), fallo.is_none());
            if let Ok(informe) = &a.resultado {
                // The report (what the CLI shows) names the backup that was made.
                prop_assert_eq!(
                    informe.backup.as_ref().map(|b| &b.id),
                    a.backup.as_ref().map(|b| &b.id)
                );
            }
            Ok(())
        })
        .unwrap();
}

/// If update `j` fails, the error does not lose the backup (it stays in `backup` and
/// in the list): the earlier ones are applied and the rest are intact.
#[test]
fn si_una_actualizacion_falla_el_backup_previo_sigue_a_mano() {
    let rt = runtime();
    let estrategia = (1usize..5).prop_flat_map(|n| (Just(n), 0..n));
    TestRunner::new(config(12))
        .run(&estrategia, |(n, j)| {
            let a = actualizar(&rt, n, Some(j), false, None);
            prop_assert!(a.resultado.is_err());
            let b = a.backup.as_ref();
            prop_assert!(
                b.is_some(),
                "el fallo en la actualización {j} perdió el backup"
            );
            prop_assert!(a.listados.contains(&b.unwrap().id));
            for i in 0..n {
                let (v, nv) = (a.mods_despues.get(&viejo(i)), a.mods_despues.get(&nuevo(i)));
                if i < j {
                    prop_assert!(v.is_none() && nv.is_some(), "la {i} debía estar aplicada");
                } else {
                    prop_assert!(v.is_some() && nv.is_none(), "la {i} debía seguir intacta");
                }
            }
            Ok(())
        })
        .unwrap();
}

/// If the game opens halfway (between two one-at-a-time updates with the same
/// backup), the remaining ones are not applied: it fails with `instance_running`,
/// the earlier ones remain applied, the rest are intact and the backup from the
/// start is still at hand.
#[test]
fn si_se_abre_el_juego_a_medias_no_se_sigue_actualizando() {
    let rt = runtime();
    let estrategia = (2usize..5).prop_flat_map(|n| (Just(n), 0..n - 1));
    TestRunner::new(config(10))
        .run(&estrategia, |(n, k)| {
            let a = actualizar(&rt, n, None, false, Some(k));
            let e = a.resultado.as_ref().unwrap_err();
            prop_assert_eq!(e.kind(), "instance_running");
            prop_assert!(a.backup.is_some(), "se perdió el backup del principio");
            for i in 0..n {
                let (v, nv) = (a.mods_despues.get(&viejo(i)), a.mods_despues.get(&nuevo(i)));
                if i <= k {
                    prop_assert!(v.is_none() && nv.is_some(), "la {i} debía estar aplicada");
                } else {
                    prop_assert!(v.is_some() && nv.is_none(), "la {i} debía seguir intacta");
                }
            }
            Ok(())
        })
        .unwrap();
}

// ---------------------------------------------------------------------------
// Modpacks by URL: one download, nothing left over in the cache
// ---------------------------------------------------------------------------

/// Last piece of the URL: odd names, empty ones, `.`/`..` and escapes.
const ULTIMOS: [&str; 10] = [
    "pack.mrpack",
    "ñ ü.mrpack",
    "..",
    ".",
    "",
    ".oculto",
    "a%2Fb.mrpack",
    "a\\b.mrpack",
    "%2e%2e",
    "CON.mrpack",
];

/// Directories of the URL: with several, the same final name lands in different folders.
const DIRS: [&str; 4] = ["p", "a/b", "x%20y", "ñ"];

/// URL parameters: none, with another value, or with a signed token.
const QUERIES: [&str; 4] = ["", "?v=1", "?v=2", "?token=abc"];

fn query() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&QUERIES[..])
}

/// Any URL (directory, odd final name and query).
fn url() -> impl Strategy<Value = String> {
    (
        prop::sample::select(&DIRS[..]),
        prop::sample::select(&ULTIMOS[..]),
        query(),
    )
        .prop_map(|(d, u, q)| format!("/{d}/{u}{q}"))
}

/// The product of 1 to 3 directories, 1 or 2 final names and 1 to 3 queries: with 2
/// or more directories there are always URLs with the same final name in different
/// folders, and with 2 or more queries, URLs that differ only by the query. In half
/// of the cases the pair `pack.mrpack` / `Pack.mrpack` is added, which differ only
/// by case (another URL, although on macOS and Windows it would have the same name on
/// disk). Without two that end up being the same URL once normalized.
fn urls() -> impl Strategy<Value = Vec<String>> {
    (
        prop::collection::btree_set(prop::sample::select(&DIRS[..]), 1..4),
        prop::collection::btree_set(prop::sample::select(&ULTIMOS[..]), 1..3),
        prop::collection::btree_set(query(), 1..4),
        any::<bool>(),
    )
        .prop_map(|(dirs, mut ultimos, queries, mayusculas)| {
            if mayusculas {
                ultimos.extend(["pack.mrpack", "Pack.mrpack"]);
            }
            let mut v = Vec::new();
            // `Url::parse` merges `/p/.` and `/p/`, `..` and `%2e%2e`, `a\b` and `a/b`: one is
            // kept for each distinct URL after normalizing, so that the test does not depend on
            // whether the core normalizes before computing the cache key.
            let mut normalizadas = std::collections::HashSet::new();
            for d in &dirs {
                for u in &ultimos {
                    for q in &queries {
                        let ruta = format!("/{d}/{u}{q}");
                        let normal = url::Url::parse(&format!("http://h{ruta}")).unwrap();
                        if normalizadas.insert(normal.to_string()) {
                            v.push(ruta);
                        }
                    }
                }
            }
            v
        })
}

fn paquete_valido() -> Vec<u8> {
    build_zip(&[("modrinth.index.json", &mr_index(vec![]))])
}

async fn servir_cualquier_pack(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path_regex(".*"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(paquete_valido()))
        .mount(server)
        .await;
}

/// Origins of the same path, with the same pack: the first server via `127.0.0.1`,
/// that same server via `localhost` (same port, other host) and a second server via
/// `127.0.0.1` (other port, same host). Each path is in a non-empty subset, so there
/// are URLs with the same path and query that differ only by host, or only by port.
const ORIGENES: usize = 3;

fn origenes() -> impl Strategy<Value = u8> {
    1u8..(1 << ORIGENES)
}

#[derive(Debug, Clone, Copy)]
enum Paso {
    VistaPrevia(usize),
    /// `install_modpack` (what the CLI and MCP use).
    Instalar(usize),
}

/// With any sequence of previews and installs of several URLs (which may end in the
/// same file name in different folders, differ only by the query, like those signed
/// with `?token=`, or have the same path and query with another host or another
/// port): each whole URL is downloaded only once as long as it is not installed, and
/// what is installed leaves nothing in the cache. Before the sequence the preview of
/// all of them is viewed, so that URLs that share a final name always coexist in the
/// cache. Requests are summed across both servers.
#[test]
fn el_modpack_por_url_se_baja_una_vez_y_no_deja_rastro() {
    let rt = runtime();
    let estrategia = (
        urls(),
        prop::collection::vec(origenes(), 36),
        prop::collection::vec((0usize..108, any::<bool>()), 1..9),
    );
    TestRunner::new(config(16))
        .run(&estrategia, |(rutas, mascaras, pasos)| {
            let (env, otro) = rt.block_on(async {
                let env = env().await;
                let otro = MockServer::start().await;
                servir_cualquier_pack(&env.server).await;
                servir_cualquier_pack(&otro).await;
                (env, otro)
            });
            let uri1 = env.server.uri();
            let origenes = [
                uri1.clone(),
                uri1.replace("127.0.0.1", "localhost"),
                otro.uri(),
            ];
            let mut urls = Vec::new();
            for (ruta, mascara) in rutas.iter().zip(&mascaras) {
                for (i, origen) in origenes.iter().enumerate() {
                    if mascara & (1 << i) != 0 {
                        urls.push(format!("{origen}{ruta}"));
                    }
                }
            }
            let mut todos: Vec<Paso> = (0..urls.len()).map(Paso::VistaPrevia).collect();
            todos.extend(pasos.into_iter().map(|(i, instalar)| {
                if instalar {
                    Paso::Instalar(i % urls.len())
                } else {
                    Paso::VistaPrevia(i % urls.len())
                }
            }));
            let (mut en_cache, mut bajadas) = (vec![false; urls.len()], 0);
            for paso in &todos {
                let (Paso::VistaPrevia(i) | Paso::Instalar(i)) = *paso;
                if !en_cache[i] {
                    bajadas += 1;
                    en_cache[i] = true;
                }
                match paso {
                    Paso::VistaPrevia(_) => {
                        rt.block_on(env.content.preview_modpack(&urls[i], None))
                            .unwrap();
                    }
                    Paso::Instalar(_) => {
                        rt.block_on(env.content.install_modpack(&urls[i], None))
                            .unwrap();
                        en_cache[i] = false;
                    }
                }
            }
            let peticiones = rt.block_on(env.server.received_requests()).unwrap().len()
                + rt.block_on(otro.received_requests()).unwrap().len();
            prop_assert_eq!(peticiones, bajadas, "{:?} / {:?}", urls, todos);
            let dejados = en_cache.iter().filter(|c| **c).count();
            prop_assert_eq!(
                cached_packs(&env).len(),
                dejados,
                "{:?} / {:?}",
                cached_packs(&env),
                todos
            );
            Ok(())
        })
        .unwrap();
}

/// Hundreds of URLs with the same final name (and different folders) do not share a
/// file in the cache: the key cannot be short or come only from the name.
#[test]
fn muchas_urls_con_el_mismo_nombre_no_comparten_archivo() {
    const N: usize = 300;
    let rt = runtime();
    rt.block_on(async {
        let env = env().await;
        servir_cualquier_pack(&env.server).await;
        for i in 0..N {
            let url = format!("{}/d{i}/pack.mrpack", env.server.uri());
            env.content.preview_modpack(&url, None).await.unwrap();
        }
        let peticiones = env.server.received_requests().await.unwrap().len();
        assert_eq!(peticiones, N, "cada URL se baja una vez");
        assert_eq!(cached_packs(&env).len(), N, "cada URL tiene su archivo");
    });
}

/// How an installation can go wrong when its pack was already downloaded to the cache.
#[derive(Debug, Clone, Copy)]
enum Fallo {
    /// It is not a zip: it fails when detecting the format.
    NoEsZip,
    /// Modrinth pack whose mod gives 404: fails on install, with the instance already created.
    ModInexistente,
    /// Modrinth pack whose mod does not match its sha1.
    HashIncorrecto,
    /// Modrinth pack with a format version that is not supported.
    FormatoNoSoportado,
    /// CurseForge pack with files and no API key.
    CurseForgeSinClave,
}

/// Body of the pack by URL and what is served at `/files/mod.jar` (nothing = 404).
fn pack_que_falla(fallo: Fallo, base: &str) -> (Vec<u8>, Option<Vec<u8>>) {
    let mod_url = format!("{base}/files/mod.jar");
    let con_mod = |datos: &[u8]| {
        let f = mr_file("mods/mod.jar", &mod_url, datos, None);
        build_zip(&[("modrinth.index.json", &mr_index(vec![f]))])
    };
    match fallo {
        Fallo::NoEsZip => (b"no soy un zip".to_vec(), None),
        Fallo::ModInexistente => (con_mod(b"mod"), None),
        Fallo::HashIncorrecto => (con_mod(b"mod"), Some(b"otro contenido".to_vec())),
        Fallo::FormatoNoSoportado => {
            let mut index: Value = serde_json::from_slice(&mr_index(vec![])).unwrap();
            index["formatVersion"] = json!(2);
            let index = serde_json::to_vec(&index).unwrap();
            (build_zip(&[("modrinth.index.json", &index)]), None)
        }
        Fallo::CurseForgeSinClave => {
            let manifest = serde_json::to_vec(&json!({
                "minecraft": {"version": "1.21.1", "modLoaders": []},
                "manifestType": "minecraftModpack", "manifestVersion": 1,
                "name": "Pack CF", "overrides": "overrides",
                "files": [{"projectID": 10, "fileID": 100, "required": true}],
            }))
            .unwrap();
            (build_zip(&[("manifest.json", &manifest)]), None)
        }
    }
}

/// A pack by URL that cannot be installed does not stay in the cache either, wherever
/// it fails: when detecting the format, when reading the pack, when downloading a mod
/// or checking its hash, or for lack of the CurseForge key (with the pack already
/// detected). And it leaves no half-made instance.
#[test]
fn el_modpack_por_url_que_falla_al_instalar_no_deja_rastro() {
    let rt = runtime();
    let fallo = prop::sample::select(
        &[
            Fallo::NoEsZip,
            Fallo::ModInexistente,
            Fallo::HashIncorrecto,
            Fallo::FormatoNoSoportado,
            Fallo::CurseForgeSinClave,
        ][..],
    );
    TestRunner::new(config(10))
        .run(&(url(), fallo), |(u, fallo)| {
            let (env, pack) = rt.block_on(async {
                let env = env().await;
                let (pack, jar) = pack_que_falla(fallo, &env.server.uri());
                // The packs hang from paths that do not start with "f"; the mod, from `/files`.
                Mock::given(method("GET"))
                    .and(path_regex("^/([^f]|$)"))
                    .respond_with(ResponseTemplate::new(200).set_body_bytes(pack))
                    .mount(&env.server)
                    .await;
                if let Some(jar) = jar {
                    mount_file(&env.server, "mod.jar", &jar).await;
                }
                let url = format!("{}{u}", env.server.uri());
                (env, url)
            });
            let r = rt.block_on(env.content.install_modpack(&pack, None));
            prop_assert!(r.is_err(), "{:?}: {:?}", fallo, r.map(|i| i.instance.id));
            prop_assert_eq!(cached_packs(&env), Vec::<String>::new(), "{:?}", fallo);
            let instancias = rt.block_on(env.core.list_instances()).unwrap();
            prop_assert!(instancias.is_empty(), "{:?}: {:?}", fallo, instancias);
            Ok(())
        })
        .unwrap();
}

/// With files of any age (and any names) in the modpack cache, downloading a pack
/// deletes exactly those older than 24 h, leaves the rest and touches nothing
/// outside the folder; repeating it deletes no more.
#[test]
fn la_cache_de_modpacks_solo_borra_lo_que_pasa_de_24_horas() {
    let rt = runtime();
    // Minutes; without the ±10 min margin around 24 h, which the clock does not forgive.
    let edad = prop_oneof![0u64..1430, 1450u64..14_400];
    // Names valid on Windows: no trailing dot or space (Win32 trims them) and without
    // the reserved ones (con, nul, aux, prn, com1, lpt1…), which do not start with "m".
    let nombre = "m[a-z0-9_-]{0,5}[a-z0-9](\\.[a-z0-9]{1,3})?";
    let estrategia = (
        prop::collection::btree_map(nombre, edad, 0..8),
        prop::collection::btree_map(nombre, 0u64..14_400, 0..3),
    );
    TestRunner::new(config(16))
        .run(&estrategia, |(en_cache, fuera)| {
            let env = rt.block_on(async {
                let env = env().await;
                servir_cualquier_pack(&env.server).await;
                env
            });
            let hace = |min: u64| std::time::SystemTime::now() - Duration::from_secs(min * 60);
            let escribir = |dir: &Path, nombre: &str, min: u64| {
                std::fs::create_dir_all(dir).unwrap();
                let p = dir.join(nombre);
                std::fs::write(&p, nombre).unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(hace(min))
                    .unwrap();
            };
            let raiz = env.dir.path().join("cache");
            for (n, m) in &en_cache {
                escribir(&raiz.join("modpacks"), n, *m);
            }
            for (n, m) in &fuera {
                escribir(&raiz.join("otra"), n, *m);
            }
            let url = format!("{}/p/pack.mrpack", env.server.uri());
            for _ in 0..2 {
                rt.block_on(env.content.preview_modpack(&url, None))
                    .unwrap();
                let quedan = cached_packs(&env);
                for (n, m) in &en_cache {
                    prop_assert_eq!(
                        quedan.contains(n),
                        *m <= 24 * 60,
                        "{} con {} min: {:?}",
                        n,
                        m,
                        quedan
                    );
                }
                for n in fuera.keys() {
                    prop_assert!(
                        raiz.join("otra").join(n).exists(),
                        "se borró {n} de fuera de la caché"
                    );
                }
            }
            Ok(())
        })
        .unwrap();
}
