//! Un datapack desactivado se ve y se reactiva igual desde Mundos
//! (`list_datapacks`/`set_datapack_enabled`) y desde Contenido (`Content`).
//!
//! En disco hay dos formas de «desactivado»: `datapacks/.disabled/<nombre>`
//! (la que escriben las dos vistas) y `datapacks/<nombre>.disabled` (la que
//! escribía Contenido antes; se sigue leyendo y reactivando).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lcore::content::{Content, ContentKind};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};

const MUNDO: &str = "m";

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

struct Env {
    core: Core,
    content: Content,
    id: String,
    _dir: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let id = core
            .create_instance(NewInstance {
                name: "Pruebas".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                },
            })
            .await
            .unwrap()
            .id;
        let content = core.content();
        Env {
            core,
            content,
            id,
            _dir: dir,
        }
    }

    /// `datapacks/` del mundo, vacía.
    fn packs_vacios(&self) -> PathBuf {
        let mundo = self
            .core
            .instance_game_dir(&self.id)
            .unwrap()
            .join("saves")
            .join(MUNDO);
        let _ = fs::remove_dir_all(&mundo);
        let packs = mundo.join("datapacks");
        fs::create_dir_all(&packs).unwrap();
        packs
    }

    /// Lo que enseña Mundos: (nombre, activo).
    async fn mundos(&self) -> Vec<(String, bool)> {
        let mut v: Vec<_> = self
            .core
            .list_datapacks(&self.id, MUNDO)
            .await
            .unwrap()
            .into_iter()
            .map(|p| (p.name, p.enabled))
            .collect();
        v.sort();
        v
    }

    /// Lo que enseña Contenido de los datapacks del mundo: (nombre, activo).
    async fn contenido(&self) -> Vec<(String, bool)> {
        let prefijo = format!("{MUNDO}/");
        let mut v: Vec<_> = self
            .content
            .list(&self.id)
            .await
            .unwrap()
            .into_iter()
            .filter(|c| c.kind == ContentKind::Datapack)
            .map(|c| (c.file.strip_prefix(&prefijo).unwrap().to_owned(), c.enabled))
            .collect();
        v.sort();
        v
    }

    async fn por_mundos(&self, nombre: &str, enabled: bool) -> lcore::Result<()> {
        self.core
            .set_datapack_enabled(&self.id, MUNDO, nombre, enabled)
            .await
    }

    async fn por_contenido(&self, nombre: &str, enabled: bool) -> lcore::Result<()> {
        self.content
            .set_enabled(&self.id, &format!("datapack/{MUNDO}/{nombre}"), enabled)
            .await
            .map(|_| ())
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn carpeta(p: &Path) {
    fs::create_dir_all(p.join("data")).unwrap();
    fs::write(p.join("pack.mcmeta"), r#"{"pack":{"pack_format":48}}"#).unwrap();
}

fn vista(v: &[(&str, bool)]) -> Vec<(String, bool)> {
    v.iter().map(|(n, e)| ((*n).to_owned(), *e)).collect()
}

/// Desactivar desde Contenido se ve en Mundos y al revés, y cada vista
/// reactiva lo que desactivó la otra.
#[tokio::test]
async fn desactivar_en_una_vista_se_ve_y_se_deshace_en_la_otra() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip"), b"zip").unwrap();
    carpeta(&packs.join("b"));

    env.por_contenido("a.zip", false).await.unwrap();
    assert_eq!(env.mundos().await, vista(&[("a.zip", false), ("b", true)]));
    env.por_mundos("b", false).await.unwrap();
    assert_eq!(
        env.contenido().await,
        vista(&[("a.zip", false), ("b", false)])
    );
    assert_eq!(env.mundos().await, env.contenido().await);

    env.por_mundos("a.zip", true).await.unwrap();
    env.por_contenido("b", true).await.unwrap();
    let activos = vista(&[("a.zip", true), ("b", true)]);
    assert_eq!(env.mundos().await, activos);
    assert_eq!(env.contenido().await, activos);
    assert!(packs.join("a.zip").is_file());
    assert!(packs.join("b/pack.mcmeta").is_file());
}

/// Minecraft carga una carpeta `b.disabled/` con `pack.mcmeta` (probado con
/// 1.20.1 y 1.21.1), así que Contenido desactiva en `.disabled/`, como Mundos.
#[tokio::test]
async fn contenido_desactiva_en_la_subcarpeta_que_el_juego_ignora() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip"), b"zip").unwrap();
    carpeta(&packs.join("b"));

    env.por_contenido("a.zip", false).await.unwrap();
    env.por_contenido("b", false).await.unwrap();

    let mut en_disco: Vec<_> = fs::read_dir(&packs)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    en_disco.sort();
    assert_eq!(en_disco, [".disabled"]);
    assert!(packs.join(".disabled/a.zip").is_file());
    assert!(packs.join(".disabled/b/pack.mcmeta").is_file());
}

/// Lo que dejó desactivado el Contenido de antes (`<nombre>.disabled`) se ve
/// desactivado en las dos vistas, y las dos lo reactivan.
#[tokio::test]
async fn la_forma_antigua_se_lee_y_se_reactiva_desde_las_dos_vistas() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip.disabled"), b"zip").unwrap();
    carpeta(&packs.join("b.disabled"));
    // Ni un `.disabled` suelto ni un archivo que no es pack cuentan.
    fs::write(packs.join("notas.txt.disabled"), b"txt").unwrap();

    let apagados = vista(&[("a.zip", false), ("b", false)]);
    assert_eq!(env.mundos().await, apagados);
    assert_eq!(env.contenido().await, apagados);
    // Desactivar lo ya desactivado no lo duplica en la otra forma.
    env.por_mundos("a.zip", false).await.unwrap();
    env.por_contenido("b", false).await.unwrap();
    assert!(!packs.join(".disabled").exists());

    env.por_mundos("b", true).await.unwrap();
    env.por_contenido("a.zip", true).await.unwrap();
    let activos = vista(&[("a.zip", true), ("b", true)]);
    assert_eq!(env.mundos().await, activos);
    assert_eq!(env.contenido().await, activos);
    assert!(packs.join("b/pack.mcmeta").is_file());
    assert!(packs.join("a.zip").is_file());
}

/// Choque de nombre: con `a.zip` y `.disabled/a.zip` a la vez gana el activo
/// (es el que carga el juego) y desactivar falla sin pisar la copia apagada.
#[tokio::test]
async fn con_activo_y_desactivado_a_la_vez_gana_el_activo() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::create_dir_all(packs.join(".disabled")).unwrap();
    fs::write(packs.join("a.zip"), b"nuevo").unwrap();
    fs::write(packs.join(".disabled/a.zip"), b"viejo").unwrap();
    fs::write(packs.join("a.zip.disabled"), b"antiguo").unwrap();

    let activo = vista(&[("a.zip", true)]);
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);

    // Activar es no hacer nada; desactivar no puede sin pisar ni duplicar.
    env.por_mundos("a.zip", true).await.unwrap();
    env.por_contenido("a.zip", true).await.unwrap();
    assert!(env.por_mundos("a.zip", false).await.is_err());
    assert!(env.por_contenido("a.zip", false).await.is_err());
    assert_eq!(fs::read(packs.join("a.zip")).unwrap(), b"nuevo");
    assert_eq!(fs::read(packs.join(".disabled/a.zip")).unwrap(), b"viejo");
    assert_eq!(fs::read(packs.join("a.zip.disabled")).unwrap(), b"antiguo");
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);

    // Borrar quita el activo y queda a la vista la copia desactivada.
    env.core
        .remove_datapack(&env.id, MUNDO, "a.zip")
        .await
        .unwrap();
    let apagado = vista(&[("a.zip", false)]);
    assert_eq!(env.mundos().await, apagado);
    assert_eq!(env.contenido().await, apagado);
}

#[derive(Debug, Clone, Copy)]
enum Forma {
    Activo,
    Subcarpeta,
    Sufijo,
}

#[derive(Debug, Clone, Copy)]
enum Api {
    Mundos,
    Contenido,
}

#[derive(Debug, Clone)]
enum Op {
    Poner {
        pack: usize,
        api: Api,
        enabled: bool,
    },
    /// Cambiar de estado y volver, cada paso con una API.
    IdaYVuelta { pack: usize, ida: Api, vuelta: Api },
}

fn api() -> impl Strategy<Value = Api> {
    prop_oneof![Just(Api::Mundos), Just(Api::Contenido)]
}

fn forma() -> impl Strategy<Value = Forma> {
    prop_oneof![
        Just(Forma::Activo),
        Just(Forma::Subcarpeta),
        Just(Forma::Sufijo)
    ]
}

fn op(n: usize) -> impl Strategy<Value = Op> {
    prop_oneof![
        (0..n, api(), any::<bool>()).prop_map(|(pack, api, enabled)| Op::Poner {
            pack,
            api,
            enabled
        }),
        (0..n, api(), api()).prop_map(|(pack, ida, vuelta)| Op::IdaYVuelta { pack, ida, vuelta }),
    ]
}

/// 1 a 3 packs (zip o carpeta, en cualquier forma) y 1 a 12 cambios.
fn caso() -> impl Strategy<Value = (Vec<(bool, Forma)>, Vec<Op>)> {
    prop::collection::vec((any::<bool>(), forma()), 1..=3).prop_flat_map(|packs| {
        let n = packs.len();
        (Just(packs), prop::collection::vec(op(n), 1..=12))
    })
}

fn nombre(i: usize, es_carpeta: bool) -> String {
    if es_carpeta {
        format!("p{i}")
    } else {
        format!("p{i}.zip")
    }
}

/// Con cualquier secuencia de cambios por cualquiera de las dos APIs, Mundos y
/// Contenido enseñan los mismos datapacks con el mismo estado, el que se pidió,
/// y un cambio seguido del contrario deja las dos vistas como estaban.
#[test]
fn mundos_y_contenido_ven_lo_mismo_tras_cualquier_cambio() {
    let rt = rt();
    let env = rt.block_on(Env::new());
    TestRunner::new(config(64))
        .run(&caso(), |(packs_ini, ops)| {
            let packs = env.packs_vacios();
            let mut modelo: Vec<(String, bool)> = Vec::new();
            for (i, (es_carpeta, f)) in packs_ini.iter().enumerate() {
                let n = nombre(i, *es_carpeta);
                let ruta = match f {
                    Forma::Activo => packs.join(&n),
                    Forma::Subcarpeta => packs.join(".disabled").join(&n),
                    Forma::Sufijo => packs.join(format!("{n}.disabled")),
                };
                fs::create_dir_all(ruta.parent().unwrap()).unwrap();
                if *es_carpeta {
                    carpeta(&ruta);
                } else {
                    fs::write(&ruta, b"zip").unwrap();
                }
                modelo.push((n, matches!(f, Forma::Activo)));
            }
            let poner = |api: Api, n: &str, enabled: bool| match api {
                Api::Mundos => rt.block_on(env.por_mundos(n, enabled)),
                Api::Contenido => rt.block_on(env.por_contenido(n, enabled)),
            };
            let vistas = || (rt.block_on(env.mundos()), rt.block_on(env.contenido()));
            let esperado = |m: &[(String, bool)]| {
                let mut v = m.to_vec();
                v.sort();
                v
            };
            let (mundos, contenido) = vistas();
            prop_assert_eq!(&mundos, &contenido, "estado inicial");
            prop_assert_eq!(&mundos, &esperado(&modelo));
            for o in ops {
                match o {
                    Op::Poner { pack, api, enabled } => {
                        let n = modelo[pack].0.clone();
                        poner(api, &n, enabled).map_err(|e| {
                            TestCaseError::fail(format!("{api:?} {n} {enabled}: {e}"))
                        })?;
                        modelo[pack].1 = enabled;
                    }
                    Op::IdaYVuelta { pack, ida, vuelta } => {
                        let (n, antes) = modelo[pack].clone();
                        let previas = vistas();
                        poner(ida, &n, !antes).map_err(|e| {
                            TestCaseError::fail(format!("{ida:?} {n} {}: {e}", !antes))
                        })?;
                        poner(vuelta, &n, antes).map_err(|e| {
                            TestCaseError::fail(format!("{vuelta:?} {n} {antes}: {e}"))
                        })?;
                        prop_assert_eq!(vistas(), previas, "ida y vuelta de {}", n);
                    }
                }
                let (mundos, contenido) = vistas();
                prop_assert_eq!(&mundos, &contenido, "tras {:?}", o);
                prop_assert_eq!(&mundos, &esperado(&modelo), "tras {:?}", o);
            }
            Ok(())
        })
        .unwrap();
}

/// Las dos formas desactivadas a la vez cuentan como un solo datapack, y
/// activarlo saca primero el de `.disabled/`.
#[tokio::test]
async fn dos_copias_desactivadas_son_un_solo_datapack() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    carpeta(&packs.join(".disabled/b"));
    carpeta(&packs.join("b.disabled"));
    let apagado = vista(&[("b", false)]);
    assert_eq!(env.mundos().await, apagado);
    assert_eq!(env.contenido().await, apagado);

    env.por_contenido("b", true).await.unwrap();
    assert!(packs.join("b/pack.mcmeta").is_file());
    assert!(!packs.join(".disabled/b").exists());
    let activo = vista(&[("b", true)]);
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);
}
