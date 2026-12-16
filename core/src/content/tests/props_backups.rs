//! Propiedades de contenido y modpacks: instalar repetido, backup antes de
//! actualizar y la caché de modpacks por URL.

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

/// Todo lo que hay bajo `dir` (ruta relativa → contenido; `None` = carpeta).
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

/// Registra una partida en marcha; sirve desde cualquier hilo (espera si el
/// registro está ocupado un instante).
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

/// Cuatro mods; el 1 depende del 0 y el 3 del 2.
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

/// Sea cual sea la lista pedida (con repetidos, dependencias y proyectos ya
/// instalados): `--dry-run` no toca nada y anuncia lo mismo que luego se
/// instala, repetir la orden no instala ni cambia nada (omite lo que ya está),
/// y el orden en que se pide no cambia qué archivos quedan.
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

            // Mismo conjunto de mods pidiéndolo al revés, en otra instancia.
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
// content updates --apply: backup antes de tocar nada y backup devuelto si falla
// ---------------------------------------------------------------------------

struct Actualizacion {
    n: usize,
    resultado: Result<UpdatesReport>,
    backup: Option<BackupEntry>,
    mods_antes: BTreeMap<String, Option<Vec<u8>>>,
    mods_despues: BTreeMap<String, Option<Vec<u8>>>,
    /// Backups que lista la instancia.
    listados: Vec<String>,
    /// Contenido de `game/mods/…` en el zip del backup devuelto.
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

/// `n` mods instalados con una versión nueva cada uno; la descarga de la nueva
/// del `fallo` da 404; con `abierto` hay una partida en marcha desde el principio
/// y con `abre_en` se actualiza de uno en uno (`update_with_backup` con un solo
/// backup, como los arreglos del doctor) y la partida se abre justo al bajar la
/// nueva de ese mod.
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
                    .update_with_backup(&inst.id, &viejo(i), &mut backup)
                    .await?;
                assert!(hecho.is_some(), "la {i} tenía actualización");
            }
            Ok::<_, crate::Error>(UpdatesReport {
                instance_id: inst.id.clone(),
                dry_run: false,
                backup: backup.clone(),
                updates: Vec::new(),
                applied: Vec::new(),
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

/// Con cualquier número de actualizaciones, un fallo en la descarga de cualquiera
/// y el juego abierto o no: si se llega a tocar `mods/`, antes hay un backup con
/// todos los archivos originales; si el backup no se puede hacer, `mods/` queda igual.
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
                // El informe (lo que enseña la CLI) nombra el backup que se hizo.
                prop_assert_eq!(
                    informe.backup.as_ref().map(|b| &b.id),
                    a.backup.as_ref().map(|b| &b.id)
                );
            }
            Ok(())
        })
        .unwrap();
}

/// Si la actualización `j` falla, el error no pierde el backup (queda en `backup`
/// y en la lista): las anteriores están aplicadas y las demás intactas.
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

/// Si la partida se abre a medias (entre dos actualizaciones de uno en uno con el
/// mismo backup), las que quedan no se aplican: falla con `instance_running`, las anteriores siguen aplicadas, las demás
/// intactas y el backup del principio sigue a mano.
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
// Modpacks por URL: una descarga, nada que sobre en la caché
// ---------------------------------------------------------------------------

/// Ultimo trozo de la URL: nombres raros, vacíos, `.`/`..` y escapes.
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

/// Directorios de la URL: con varios, el mismo nombre final cae en carpetas distintas.
const DIRS: [&str; 4] = ["p", "a/b", "x%20y", "ñ"];

/// Parámetros de la URL: sin ellos, con otro valor o con un token firmado.
const QUERIES: [&str; 4] = ["", "?v=1", "?v=2", "?token=abc"];

fn query() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&QUERIES[..])
}

/// Una URL cualquiera (directorio, nombre final raro y query).
fn url() -> impl Strategy<Value = String> {
    (
        prop::sample::select(&DIRS[..]),
        prop::sample::select(&ULTIMOS[..]),
        query(),
    )
        .prop_map(|(d, u, q)| format!("/{d}/{u}{q}"))
}

/// El producto de 1 a 3 directorios, 1 o 2 nombres finales y 1 a 3 queries: con 2 o
/// más directorios siempre hay URL con el mismo nombre final en carpetas distintas,
/// y con 2 o más queries, URL que solo se distinguen por la query. En la mitad de los
/// casos se añade el par `pack.mrpack` / `Pack.mrpack`, que solo se distingue por las
/// mayúsculas (otra URL, aunque en macOS y Windows se llamaría igual en disco). Sin
/// dos que acaben siendo la misma URL al normalizarla.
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
            // `Url::parse` junta `/p/.` y `/p/`, `..` y `%2e%2e`, `a\b` y `a/b`: se queda
            // una por cada URL distinta ya normalizada, para que la prueba no dependa de
            // si el núcleo normaliza antes de calcular la clave de la caché.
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

/// Orígenes de una misma ruta, con el mismo pack: el primer servidor por `127.0.0.1`,
/// ese mismo servidor por `localhost` (mismo puerto, otro host) y un segundo servidor
/// por `127.0.0.1` (otro puerto, mismo host). Cada ruta está en un subconjunto no
/// vacío, de modo que hay URL con la misma ruta y query que solo se distinguen por el
/// host, o solo por el puerto.
const ORIGENES: usize = 3;

fn origenes() -> impl Strategy<Value = u8> {
    1u8..(1 << ORIGENES)
}

#[derive(Debug, Clone, Copy)]
enum Paso {
    VistaPrevia(usize),
    /// `install_modpack` (lo que usan la CLI y MCP).
    Instalar(usize),
}

/// Con cualquier secuencia de vistas previas e instalaciones de varias URL (que
/// pueden acabar en el mismo nombre de archivo en carpetas distintas, distinguirse
/// solo por la query, como las firmadas con `?token=`, o tener la misma ruta y query
/// con otro host o con otro puerto): cada URL entera se baja una sola vez mientras no
/// se instale, y lo instalado no deja nada en la caché. Antes de la secuencia se ve la
/// vista previa de todas, para que las URL que comparten nombre final convivan
/// siempre en la caché. Las peticiones se suman en los dos servidores.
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

/// Cientos de URL con el mismo nombre final (y carpetas distintas) no comparten
/// archivo en la caché: la clave no puede ser corta ni salir solo del nombre.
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

/// Cómo puede salir mal una instalación cuyo pack ya se bajó a la caché.
#[derive(Debug, Clone, Copy)]
enum Fallo {
    /// No es un zip: falla al detectar el formato.
    NoEsZip,
    /// Pack de Modrinth cuyo mod da 404: falla al instalar, con la instancia ya creada.
    ModInexistente,
    /// Pack de Modrinth cuyo mod no coincide con su sha1.
    HashIncorrecto,
    /// Pack de Modrinth con una versión de formato que no se soporta.
    FormatoNoSoportado,
    /// Pack de CurseForge con archivos y sin clave de API.
    CurseForgeSinClave,
}

/// Cuerpo del pack por URL y lo que se sirve en `/files/mod.jar` (nada = 404).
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

/// Un pack por URL que no se puede instalar tampoco se queda en la caché, falle donde
/// falle: al detectar el formato, al leer el pack, al bajar un mod o al comprobar su
/// hash, o por falta de la clave de CurseForge (con el pack ya detectado). Y no deja
/// instancia a medias.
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
                // Los packs cuelgan de rutas que no empiezan por «f»; el mod, de `/files`.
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

/// Con archivos de cualquier edad (y nombres cualquiera) en la caché de modpacks,
/// descargar un pack borra exactamente los de más de 24 h, deja los demás y no toca
/// nada fuera de la carpeta; repetirlo no borra más.
#[test]
fn la_cache_de_modpacks_solo_borra_lo_que_pasa_de_24_horas() {
    let rt = runtime();
    // Minutos; sin el margen de ±10 min alrededor de las 24 h, que el reloj no perdona.
    let edad = prop_oneof![0u64..1430, 1450u64..14_400];
    // Nombres válidos en Windows: sin punto ni espacio al final (Win32 los recorta) y
    // sin los reservados (con, nul, aux, prn, com1, lpt1…), que no empiezan por «m».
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
