//! A disabled datapack is seen and re-enabled the same way from Worlds
//! (`list_datapacks`/`set_datapack_enabled`) and from Content (`Content`).
//!
//! On disk there are two forms of "disabled": `datapacks/.disabled/<nombre>`
//! (the one both views write) and the file `datapacks/<nombre>.disabled`
//! (the one Content used to write; it is still read and re-enabled). A
//! `<nombre>.disabled` folder is not that form: Minecraft loads it.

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
                    extra: Default::default(),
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

    /// The world's `datapacks/`, empty.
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

    /// What Worlds shows: (name, active).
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

    /// What Content shows of the world's datapacks: (name, active).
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

/// Disabling from Content is seen in Worlds and the other way around, and each view
/// re-enables what the other disabled.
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

/// Minecraft loads a `b.disabled/` folder with `pack.mcmeta` (tested with
/// 1.20.1 and 1.21.1), so Content disables into `.disabled/`, like Worlds.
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

/// What the old Content left disabled (`a.zip.disabled`) is seen as
/// disabled in both views, and both re-enable it.
#[tokio::test]
async fn la_forma_antigua_se_lee_y_se_reactiva_desde_las_dos_vistas() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip.disabled"), b"zip").unwrap();
    fs::write(packs.join("c.zip.disabled"), b"zip").unwrap();
    // Neither a stray `.disabled` nor a file that is not a pack counts.
    fs::write(packs.join("notas.txt.disabled"), b"txt").unwrap();

    let apagados = vista(&[("a.zip", false), ("c.zip", false)]);
    assert_eq!(env.mundos().await, apagados);
    assert_eq!(env.contenido().await, apagados);
    // Disabling what is already disabled does not duplicate it in the other form.
    env.por_mundos("a.zip", false).await.unwrap();
    env.por_contenido("c.zip", false).await.unwrap();
    assert!(!packs.join(".disabled").exists());

    env.por_mundos("c.zip", true).await.unwrap();
    env.por_contenido("a.zip", true).await.unwrap();
    let activos = vista(&[("a.zip", true), ("c.zip", true)]);
    assert_eq!(env.mundos().await, activos);
    assert_eq!(env.contenido().await, activos);
    assert!(packs.join("a.zip").is_file());
    assert!(packs.join("c.zip").is_file());
}

/// Minecraft loads a `b.disabled/` folder with `pack.mcmeta` (the old Content left it
/// like that), so both views show it as active and with its name, and disable and
/// re-enable it like any other.
#[tokio::test]
async fn una_carpeta_con_sufijo_es_un_datapack_activo() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    carpeta(&packs.join("b.disabled"));

    let activo = vista(&[("b.disabled", true)]);
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);

    env.por_contenido("b.disabled", false).await.unwrap();
    assert!(packs.join(".disabled/b.disabled/pack.mcmeta").is_file());
    let apagado = vista(&[("b.disabled", false)]);
    assert_eq!(env.mundos().await, apagado);
    assert_eq!(env.contenido().await, apagado);
    env.por_mundos("b.disabled", true).await.unwrap();
    assert_eq!(env.mundos().await, activo);
    env.por_mundos("b.disabled", false).await.unwrap();
    env.por_contenido("b.disabled", true).await.unwrap();
    assert_eq!(env.contenido().await, activo);
    assert!(packs.join("b.disabled/pack.mcmeta").is_file());
}

/// What earlier versions left when disabling a `b.disabled/` folder from Worlds:
/// `.disabled/b.disabled/`. It is seen with its name, and both views re-enable and
/// delete it without touching `.disabled/b`.
#[tokio::test]
async fn lo_de_dentro_de_disabled_va_con_su_nombre() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    carpeta(&packs.join(".disabled/b"));
    carpeta(&packs.join(".disabled/b.disabled"));
    fs::write(packs.join(".disabled/b.disabled/data/x"), b"12345").unwrap();
    // A file like that is not a `.zip` (the game would not load it): it does not show up.
    fs::write(packs.join(".disabled/c.zip.disabled"), b"zip").unwrap();

    let apagados = vista(&[("b", false), ("b.disabled", false)]);
    assert_eq!(env.mundos().await, apagados);
    assert_eq!(env.contenido().await, apagados);

    env.por_mundos("b.disabled", true).await.unwrap();
    assert_eq!(fs::read(packs.join("b.disabled/data/x")).unwrap(), b"12345");
    let uno_activo = vista(&[("b", false), ("b.disabled", true)]);
    assert_eq!(env.mundos().await, uno_activo);
    assert_eq!(env.contenido().await, uno_activo);
    env.por_mundos("b.disabled", false).await.unwrap();
    env.por_contenido("b.disabled", true).await.unwrap();
    assert_eq!(env.mundos().await, uno_activo);
    env.por_contenido("b.disabled", false).await.unwrap();
    assert_eq!(env.contenido().await, apagados);

    // Deleting from each view removes only its own.
    env.core
        .remove_datapack(&env.id, MUNDO, "b.disabled")
        .await
        .unwrap();
    let queda_b = vista(&[("b", false)]);
    assert_eq!(env.mundos().await, queda_b);
    assert_eq!(env.contenido().await, queda_b);
    carpeta(&packs.join(".disabled/b.disabled"));
    env.content
        .remove(&env.id, &format!("datapack/{MUNDO}/b.disabled"))
        .await
        .unwrap();
    assert_eq!(env.mundos().await, queda_b);
    assert_eq!(env.contenido().await, queda_b);
    assert!(packs.join(".disabled/b/pack.mcmeta").is_file());
    assert!(packs.join(".disabled/c.zip.disabled").is_file());
}

/// A folder `a.zip.disabled/` is another active datapack, not a disabled copy
/// of `a.zip`: disabling `a.zip` does not clash with it.
#[tokio::test]
async fn una_carpeta_con_sufijo_no_es_copia_de_otro() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip"), b"zip").unwrap();
    carpeta(&packs.join("a.zip.disabled"));

    env.por_mundos("a.zip", false).await.unwrap();
    env.por_mundos("a.zip", true).await.unwrap();
    env.por_contenido("a.zip", false).await.unwrap();
    let v = vista(&[("a.zip", false), ("a.zip.disabled", true)]);
    assert_eq!(env.mundos().await, v);
    assert_eq!(env.contenido().await, v);
    assert!(packs.join("a.zip.disabled/pack.mcmeta").is_file());
}

/// Name clash: with `a.zip` and `.disabled/a.zip` at the same time the active one wins
/// (it is the one the game loads) and disabling fails without overwriting the disabled
/// copy.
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

    // Enabling does nothing; disabling cannot, without overwriting or duplicating.
    env.por_mundos("a.zip", true).await.unwrap();
    env.por_contenido("a.zip", true).await.unwrap();
    assert!(env.por_mundos("a.zip", false).await.is_err());
    assert!(env.por_contenido("a.zip", false).await.is_err());
    assert_eq!(fs::read(packs.join("a.zip")).unwrap(), b"nuevo");
    assert_eq!(fs::read(packs.join(".disabled/a.zip")).unwrap(), b"viejo");
    assert_eq!(fs::read(packs.join("a.zip.disabled")).unwrap(), b"antiguo");
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);

    // Deleting removes the active one and the disabled copy stays visible.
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
    /// `.disabled/<n>`.
    Subcarpeta,
    /// `<n>.disabled`: disabled if it is a file; if it is a folder, the game loads it
    /// and it is the active datapack `<n>.disabled`.
    Sufijo,
    /// `.disabled/<n>.disabled` (folders only: that is how earlier versions left it when
    /// disabling a `<n>.disabled` folder from Worlds).
    SubcarpetaSufijo,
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
    /// Change state and back, each step with an API.
    IdaYVuelta { pack: usize, ida: Api, vuelta: Api },
}

fn api() -> impl Strategy<Value = Api> {
    prop_oneof![Just(Api::Mundos), Just(Api::Contenido)]
}

fn forma() -> impl Strategy<Value = Forma> {
    prop_oneof![
        Just(Forma::Activo),
        Just(Forma::Subcarpeta),
        Just(Forma::Sufijo),
        Just(Forma::SubcarpetaSufijo)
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
    let pack =
        (any::<bool>(), forma()).prop_map(|(c, f)| (c || matches!(f, Forma::SubcarpetaSufijo), f));
    prop::collection::vec(pack, 1..=3).prop_flat_map(|packs| {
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

/// With any sequence of changes through either of the two APIs, Worlds and
/// Content show the same datapacks with the same state, the one requested,
/// and a change followed by its opposite leaves both views as they were.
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
                let sufijo = format!("{n}.disabled");
                let ruta = match f {
                    Forma::Activo => packs.join(&n),
                    Forma::Subcarpeta => packs.join(".disabled").join(&n),
                    Forma::Sufijo => packs.join(&sufijo),
                    Forma::SubcarpetaSufijo => packs.join(".disabled").join(&sufijo),
                };
                fs::create_dir_all(ruta.parent().unwrap()).unwrap();
                if *es_carpeta {
                    carpeta(&ruta);
                } else {
                    fs::write(&ruta, b"zip").unwrap();
                }
                modelo.push(match (f, es_carpeta) {
                    (Forma::Activo, _) => (n, true),
                    (Forma::Subcarpeta, _) | (Forma::Sufijo, false) => (n, false),
                    (Forma::Sufijo, true) => (sufijo, true),
                    (Forma::SubcarpetaSufijo, _) => (sufijo, false),
                });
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

/// The two disabled forms at once count as a single datapack: both
/// views show the one in `.disabled/` and enabling it removes that one.
#[tokio::test]
async fn dos_copias_desactivadas_son_un_solo_datapack() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::create_dir_all(packs.join(".disabled")).unwrap();
    fs::write(packs.join(".disabled/a.zip"), b"sub").unwrap();
    fs::write(packs.join("a.zip.disabled"), b"sufijo").unwrap();
    let apagado = vista(&[("a.zip", false)]);
    assert_eq!(env.mundos().await, apagado);
    assert_eq!(env.contenido().await, apagado);
    let tam_mundos = env.core.list_datapacks(&env.id, MUNDO).await.unwrap()[0].size_bytes;
    let tam_contenido = env.content.list(&env.id).await.unwrap()[0].size;
    assert_eq!((tam_mundos, tam_contenido), (3, 3));

    env.por_contenido("a.zip", true).await.unwrap();
    assert_eq!(fs::read(packs.join("a.zip")).unwrap(), b"sub");
    assert!(!packs.join(".disabled/a.zip").exists());
    let activo = vista(&[("a.zip", true)]);
    assert_eq!(env.mundos().await, activo);
    assert_eq!(env.contenido().await, activo);

    // An active folder with a copy in `.disabled/`: size 0, like any
    // folder in Content (not the directory entry's size, which varies by system).
    carpeta(&packs.join("b"));
    carpeta(&packs.join(".disabled/b"));
    let b = env
        .content
        .list(&env.id)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.file == format!("{MUNDO}/b"))
        .unwrap();
    assert_eq!((b.enabled, b.is_dir, b.size), (true, true, 0));
}

/// Something named `datapacks/.disabled` that is not a folder does not bring down either
/// of the two lists: Content keeps showing the mods and the datapacks.
#[tokio::test]
async fn un_disabled_que_no_es_carpeta_no_tumba_las_listas() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join(".disabled"), b"no soy una carpeta").unwrap();
    fs::write(packs.join("a.zip"), b"zip").unwrap();
    let mods = env.core.instance_game_dir(&env.id).unwrap().join("mods");
    fs::create_dir_all(&mods).unwrap();
    fs::write(mods.join("m.jar"), b"jar").unwrap();

    let lista = env.content.list(&env.id).await.unwrap();
    assert!(
        lista
            .iter()
            .any(|c| c.kind == ContentKind::Mod && c.file == "m.jar")
    );
    let activo = vista(&[("a.zip", true)]);
    assert_eq!(env.contenido().await, activo);
    assert_eq!(env.mundos().await, activo);
}

/// The same with a `.disabled/` folder without read permission.
#[cfg(unix)]
#[tokio::test]
async fn un_disabled_sin_permiso_no_tumba_las_listas() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip"), b"zip").unwrap();
    let off = packs.join(".disabled");
    fs::create_dir_all(&off).unwrap();
    fs::write(off.join("b.zip"), b"zip").unwrap();
    fs::set_permissions(&off, fs::Permissions::from_mode(0o000)).unwrap();
    // As root it can be read anyway: nothing to test.
    let legible = fs::read_dir(&off).is_ok();
    let contenido = env.content.list(&env.id).await.map(|l| l.len());
    let mundos = env
        .core
        .list_datapacks(&env.id, MUNDO)
        .await
        .map(|l| l.len());
    fs::set_permissions(&off, fs::Permissions::from_mode(0o755)).unwrap();
    if !legible {
        assert_eq!(contenido.unwrap(), 1);
        assert_eq!(mundos.unwrap(), 1);
    }
}

/// On macOS and Windows `a.zip` and `.disabled/A.zip` are two datapacks in both
/// lists, but enabling `A.zip` would overwrite `a.zip`: both views fail
/// without touching anything. On Linux there is nothing to test.
#[tokio::test]
async fn activar_con_otras_mayusculas_falla_en_las_dos_vistas() {
    let env = Env::new().await;
    let packs = env.packs_vacios();
    fs::write(packs.join("a.zip"), b"activo").unwrap();
    if !packs.join("A.zip").exists() {
        return;
    }
    fs::create_dir_all(packs.join(".disabled")).unwrap();
    fs::write(packs.join(".disabled/A.zip"), b"apagado").unwrap();
    let v = vista(&[("A.zip", false), ("a.zip", true)]);
    assert_eq!(env.mundos().await, v);
    assert_eq!(env.contenido().await, v);

    assert!(env.por_mundos("A.zip", true).await.is_err());
    assert!(env.por_contenido("A.zip", true).await.is_err());
    assert_eq!(fs::read(packs.join("a.zip")).unwrap(), b"activo");
    assert_eq!(fs::read(packs.join(".disabled/A.zip")).unwrap(), b"apagado");
    assert_eq!(env.mundos().await, v);
    assert_eq!(env.contenido().await, v);
}
