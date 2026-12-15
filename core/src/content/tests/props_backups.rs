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
    env.core.inner.games.try_lock().unwrap().insert(
        "7".parse().unwrap(),
        GameInfo {
            game_id: "7".parse().unwrap(),
            instance_id: instance_id.to_owned(),
            pid: None,
            started_at: 0,
        },
    );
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
/// del `fallo` da 404; con `abierto` hay una partida en marcha.
fn actualizar(
    rt: &tokio::runtime::Runtime,
    n: usize,
    fallo: Option<usize>,
    abierto: bool,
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
            if fallo != Some(i) {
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
    let resultado = rt.block_on(env.content.apply_updates(&inst.id, false, &mut backup));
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
            let a = actualizar(&rt, n, fallo, abierto);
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
            let a = actualizar(&rt, n, Some(j), false);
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

/// Ruta de la URL (con `/` delante): el último trozo puede ser raro.
fn ruta() -> impl Strategy<Value = String> {
    (
        prop::sample::select(&["p", "a/b", "x%20y", "ñ"][..]),
        prop::sample::select(&ULTIMOS[..]),
    )
        .prop_map(|(a, b)| format!("/{a}/{b}"))
}

/// Parámetros de la URL: sin ellos, con otro valor o con un token firmado.
const QUERIES: [&str; 4] = ["", "?v=1", "?v=2", "?token=abc"];

fn query() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&QUERIES[..])
}

fn url() -> impl Strategy<Value = String> {
    (ruta(), query()).prop_map(|(r, q)| format!("{r}{q}"))
}

/// De una a tres rutas, cada una con de una a cuatro queries: casi siempre hay
/// URL que solo se distinguen por la query.
fn urls() -> impl Strategy<Value = Vec<String>> {
    (
        prop::collection::btree_set(ruta(), 1..3),
        prop::collection::btree_set(query(), 1..4),
    )
        .prop_map(|(rutas, queries)| {
            rutas
                .iter()
                .flat_map(|r| queries.iter().map(move |q| format!("{r}{q}")))
                .collect()
        })
}

fn paquete_valido() -> Vec<u8> {
    build_zip(&[("modrinth.index.json", &mr_index(vec![]))])
}

async fn servir_cualquier_pack(env: &Env) {
    Mock::given(method("GET"))
        .and(path_regex(".*"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(paquete_valido()))
        .mount(&env.server)
        .await;
}

#[derive(Debug, Clone, Copy)]
enum Paso {
    VistaPrevia(usize),
    /// `install_modpack` (lo que usan la CLI y MCP).
    Instalar(usize),
    /// `install_mrpack`, el otro punto de entrada que baja el pack.
    InstalarMrpack(usize),
}

/// Con cualquier secuencia de vistas previas e instalaciones de varias URL (que
/// pueden acabar en el mismo nombre de archivo o distinguirse solo por la query,
/// como las firmadas con `?token=`): cada URL se baja una sola vez
/// mientras no se instale (por cualquiera de las dos vías), y lo instalado no deja
/// nada en la caché.
#[test]
fn el_modpack_por_url_se_baja_una_vez_y_no_deja_rastro() {
    let rt = runtime();
    let estrategia = (urls(), prop::collection::vec((0usize..6, 0u8..3), 1..9));
    TestRunner::new(config(16))
        .run(&estrategia, |(urls, pasos)| {
            let env = rt.block_on(async {
                let env = env().await;
                servir_cualquier_pack(&env).await;
                env
            });
            let urls: Vec<String> = urls
                .into_iter()
                .map(|u| format!("{}{u}", env.server.uri()))
                .collect();
            let pasos: Vec<Paso> = pasos
                .into_iter()
                .map(|(i, que)| match que {
                    0 => Paso::VistaPrevia(i % urls.len()),
                    1 => Paso::Instalar(i % urls.len()),
                    _ => Paso::InstalarMrpack(i % urls.len()),
                })
                .collect();
            let (mut en_cache, mut bajadas) = (vec![false; urls.len()], 0);
            for paso in &pasos {
                let i = match *paso {
                    Paso::VistaPrevia(i) | Paso::Instalar(i) | Paso::InstalarMrpack(i) => i,
                };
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
                    Paso::InstalarMrpack(_) => {
                        rt.block_on(env.content.install_mrpack(&urls[i], None))
                            .unwrap();
                        en_cache[i] = false;
                    }
                }
            }
            let peticiones = rt.block_on(env.server.received_requests()).unwrap().len();
            prop_assert_eq!(peticiones, bajadas, "{:?}", pasos);
            let dejados = en_cache.iter().filter(|c| **c).count();
            prop_assert_eq!(
                cached_packs(&env).len(),
                dejados,
                "{:?} / {:?}",
                cached_packs(&env),
                pasos
            );
            Ok(())
        })
        .unwrap();
}

/// Un pack por URL que no se puede instalar (no es un pack) tampoco se queda en la
/// caché, se instale con `install_modpack` o con `install_mrpack`.
#[test]
fn el_modpack_por_url_que_falla_al_instalar_no_deja_rastro() {
    let rt = runtime();
    TestRunner::new(config(8))
        .run(&(url(), any::<bool>()), |(u, mrpack)| {
            let env = rt.block_on(async {
                let env = env().await;
                Mock::given(method("GET"))
                    .and(path_regex(".*"))
                    .respond_with(
                        ResponseTemplate::new(200).set_body_bytes(b"no soy un zip".to_vec()),
                    )
                    .mount(&env.server)
                    .await;
                env
            });
            let url = format!("{}{u}", env.server.uri());
            let r = if mrpack {
                rt.block_on(env.content.install_mrpack(&url, None))
            } else {
                rt.block_on(env.content.install_modpack(&url, None))
            };
            prop_assert!(r.is_err());
            prop_assert_eq!(cached_packs(&env), Vec::<String>::new());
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
                servir_cualquier_pack(&env).await;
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
