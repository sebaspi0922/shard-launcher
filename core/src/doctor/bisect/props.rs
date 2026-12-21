//! Bisection property: whatever happens in the tests (reaching the menu, failing,
//! probe error), the instance is left as it was: active and disabled mods,
//! `options*.txt` and `config/` (also if they did not exist), without
//! `.doctor-bisect/` and with the instance ready to launch again.

use std::collections::BTreeMap;
use std::sync::Arc;

use proptest::prelude::*;

use super::*;
use crate::Options;
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::proptest_util::config;
use crate::secrets::MemoryStore;

const OPCIONES: [&str; 3] = ["options.txt", "optionsof.txt", "optionsshaders.txt"];
const RUTAS: [&str; 4] = ["a.json", "sub/b.toml", "sub/hondo/c.txt", "d.cfg"];

type Bytes = Vec<u8>;

/// What is seen from outside the instance (without `logs/`, `saves/`…).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Estado {
    mods: Vec<String>,
    opciones: Vec<Option<Bytes>>,
    /// `None` if `config/` does not exist; otherwise, each relative path (with `/`) and
    /// its content (`None` for folders).
    config: Option<BTreeMap<String, Option<Bytes>>>,
}

fn recorrer(raiz: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Bytes>>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let rel = p
            .strip_prefix(raiz)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if p.is_dir() {
            out.insert(rel, None);
            recorrer(raiz, &p, out);
        } else {
            out.insert(rel, Some(std::fs::read(&p).unwrap()));
        }
    }
}

fn capturar(game: &Path) -> Estado {
    let mut mods: Vec<String> = std::fs::read_dir(game.join("mods"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    mods.sort();
    let opciones = OPCIONES
        .iter()
        .map(|f| std::fs::read(game.join(f)).ok())
        .collect();
    let cfg = game.join("config");
    let config = cfg.is_dir().then(|| {
        let mut m = BTreeMap::new();
        recorrer(&cfg, &cfg, &mut m);
        m
    });
    Estado {
        mods,
        opciones,
        config,
    }
}

/// Estado inicial de la instancia.
#[derive(Debug, Clone)]
struct Inicio {
    /// Un mod por entrada: `true` = activo, `false` = `.jar.disabled`.
    mods: Vec<bool>,
    opciones: Vec<Option<Bytes>>,
    config: Option<Vec<(usize, Bytes)>>,
}

/// What the game does during a test.
#[derive(Debug, Clone)]
enum Accion {
    EscribeOpcion(usize, Bytes),
    BorraOpcion(usize),
    EscribeConfig(usize, Bytes),
    BorraConfig(usize),
    BorraTodoConfig,
}

#[derive(Debug, Clone, Copy)]
enum Resultado {
    Llega,
    Falla,
    Error,
}

fn bytes() -> impl Strategy<Value = Bytes> {
    prop::collection::vec(any::<u8>(), 0..12)
}

fn inicio() -> impl Strategy<Value = Inicio> {
    (
        prop::collection::vec(any::<bool>(), 1..6),
        prop::collection::vec(prop::option::of(bytes()), 3),
        prop::option::of(prop::collection::vec((0..RUTAS.len(), bytes()), 0..4)),
    )
        .prop_map(|(mut mods, opciones, config)| {
            // With no active mod the bisection does not even start.
            mods[0] = true;
            Inicio {
                mods,
                opciones,
                config,
            }
        })
}

fn accion() -> impl Strategy<Value = Accion> {
    prop_oneof![
        (0..3usize, bytes()).prop_map(|(i, b)| Accion::EscribeOpcion(i, b)),
        (0..3usize).prop_map(Accion::BorraOpcion),
        (0..RUTAS.len(), bytes()).prop_map(|(i, b)| Accion::EscribeConfig(i, b)),
        (0..RUTAS.len()).prop_map(Accion::BorraConfig),
        Just(Accion::BorraTodoConfig),
    ]
}

fn resultado() -> impl Strategy<Value = Resultado> {
    prop_oneof![
        Just(Resultado::Llega),
        Just(Resultado::Falla),
        Just(Resultado::Error),
    ]
}

/// What the probe does on each call (repeats in a cycle).
fn guion() -> impl Strategy<Value = Vec<(Vec<Accion>, Resultado)>> {
    prop::collection::vec((prop::collection::vec(accion(), 0..4), resultado()), 1..8)
}

fn nombre(i: usize) -> String {
    format!("m{i}.jar")
}

fn preparar(game: &Path, ini: &Inicio) {
    let _ = std::fs::remove_dir_all(game);
    std::fs::create_dir_all(game.join("mods")).unwrap();
    for (i, on) in ini.mods.iter().enumerate() {
        let f = if *on {
            nombre(i)
        } else {
            format!("{}.disabled", nombre(i))
        };
        std::fs::write(game.join("mods").join(f), b"jar").unwrap();
    }
    for (f, c) in OPCIONES.iter().zip(&ini.opciones) {
        if let Some(c) = c {
            std::fs::write(game.join(f), c).unwrap();
        }
    }
    if let Some(cfg) = &ini.config {
        std::fs::create_dir_all(game.join("config")).unwrap();
        for (i, c) in cfg {
            escribir(&game.join("config").join(RUTAS[*i]), c);
        }
    }
}

fn escribir(p: &Path, c: &[u8]) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, c).unwrap();
}

fn aplicar(game: &Path, a: &Accion) {
    match a {
        Accion::EscribeOpcion(i, c) => std::fs::write(game.join(OPCIONES[*i]), c).unwrap(),
        Accion::BorraOpcion(i) => {
            let _ = std::fs::remove_file(game.join(OPCIONES[*i]));
        }
        Accion::EscribeConfig(i, c) => escribir(&game.join("config").join(RUTAS[*i]), c),
        Accion::BorraConfig(i) => {
            let _ = std::fs::remove_file(game.join("config").join(RUTAS[*i]));
        }
        Accion::BorraTodoConfig => {
            let _ = std::fs::remove_dir_all(game.join("config"));
        }
    }
}

async fn instancia() -> (tempfile::TempDir, Core, String, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(Options {
        data_dir: Some(dir.path().to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let inst = core
        .create_instance(NewInstance {
            name: "Props".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    (dir, core, inst.id, game)
}

proptest! {
    #![proptest_config(config(40))]

    /// However it ends (menu, failure or probe error), the instance stays the same and
    /// with no pending bisection.
    #[test]
    fn la_biseccion_deja_la_instancia_como_estaba(ini in inicio(), guion in guion()) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (_tmp, core, id, game) = instancia().await;
            preparar(&game, &ini);
            let antes = capturar(&game);
            let mut n = 0usize;
            let r = core
                .bisect_with(&id, async |_: &BTreeSet<String>| {
                    let (acciones, res) = &guion[n % guion.len()];
                    n += 1;
                    for a in acciones {
                        aplicar(&game, a);
                    }
                    match res {
                        Resultado::Llega => Ok(true),
                        Resultado::Falla => Ok(false),
                        Resultado::Error => Err(Error::InvalidInput("la sonda falló".into())),
                    }
                })
                .await;
            prop_assert_eq!(capturar(&game), antes, "resultado de la bisección: {:?}", r.map(|r| r.outcome));
            prop_assert!(!core.bisect_dir(&id).unwrap().exists());
            prop_assert_eq!(core.restore_pending_bisect(&id).await.unwrap(), PendingBisect::None);
            Ok(())
        })?;
    }
}
