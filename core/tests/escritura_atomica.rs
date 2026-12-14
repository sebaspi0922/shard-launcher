//! Escrituras de estado atómicas: los arreglos del Doctor que reescriben
//! `options.txt` o la config de shaders nunca cortan el archivo viejo. Si el
//! proceso muere a mitad, queda el contenido anterior completo o el nuevo.
//!
//! Un corte real no se puede provocar desde un test; se comprueba lo que se
//! ve desde fuera: quien tenía abierto (o enlazado) el archivo viejo lo sigue
//! viendo entero, porque el nuevo entra por rename y no se escribe encima.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lcore::doctor::FixAction;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::secrets::MemoryStore;
use lcore::{Core, Options};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

fn config(cases: u32) -> Config {
    Config {
        cases,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    }
}

fn escribir(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Todo lo que cuelga de `dir` (rutas relativas, con `/`).
fn listar(dir: &Path) -> Vec<String> {
    fn rec(base: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let path = e.path();
            let rel = path.strip_prefix(base).unwrap();
            out.push(rel.to_string_lossy().replace('\\', "/"));
            if path.is_dir() {
                rec(base, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    rec(dir, dir, &mut out);
    out.sort();
    out
}

fn sin_temporales(dir: &Path) {
    for n in listar(dir) {
        assert!(
            !n.ends_with(".tmp") && !n.ends_with(".part") && !n.ends_with(".update"),
            "quedó un temporal: {n}"
        );
    }
}

/// Un enlace al archivo actual: si el archivo se escribe encima, el enlace
/// cambia con él; si se reemplaza por otro, conserva el contenido viejo.
fn enlazar(path: &Path) -> Option<PathBuf> {
    let link = path.with_extension("enlace");
    std::fs::hard_link(path, &link).ok().map(|()| link)
}

struct Entorno {
    rt: tokio::runtime::Runtime,
    _tmp: tempfile::TempDir,
    core: Core,
    id: String,
    game: PathBuf,
}

fn entorno() -> Entorno {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (core, id, game) = rt.block_on(async {
        let core = Core::open(Options {
            data_dir: Some(tmp.path().to_path_buf()),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let inst = core
            .create_instance(NewInstance {
                name: "Atomica".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Fabric,
                    loader_version: None,
                },
            })
            .await
            .unwrap();
        let game = core.instance_game_dir(&inst.id).unwrap();
        (core, inst.id, game)
    });
    Entorno {
        rt,
        _tmp: tmp,
        core,
        id,
        game,
    }
}

impl Entorno {
    /// Deja `game/` sin nada y aplica el arreglo.
    fn aplicar(&self, fix: &FixAction) -> lcore::Result<String> {
        self.rt.block_on(self.core.apply_fix(&self.id, fix))
    }

    fn vaciar(&self) {
        let _ = std::fs::remove_dir_all(&self.game);
        std::fs::create_dir_all(&self.game).unwrap();
    }
}

fn linea_de_ajuste() -> impl Strategy<Value = String> {
    "k_[a-z]{1,6}:[a-z0-9.]{0,8}"
}

fn nombre_de_pack() -> impl Strategy<Value = String> {
    "[a-z0-9]{1,8}\\.zip"
}

proptest! {
    #![proptest_config(config(24))]

    #[test]
    fn activar_resource_pack_reemplaza_options_sin_cortarlo(
        antes in prop::collection::vec(linea_de_ajuste(), 1..8),
        con_lista in any::<bool>(),
        pack in nombre_de_pack(),
    ) {
        let env = entorno();
        env.vaciar();
        let mut lineas = antes.clone();
        if con_lista {
            lineas.insert(lineas.len() / 2, r#"resourcePacks:["vanilla"]"#.into());
        }
        let viejo = lineas.join("\n") + "\n";
        let options = env.game.join("options.txt");
        escribir(&options, &viejo);
        escribir(&env.game.join("resourcepacks").join(&pack), "zip");
        let enlace = enlazar(&options);
        let antes_de = listar(&env.game);

        env.aplicar(&FixAction::SelectResourcePack { file: pack.clone() }).unwrap();

        // Contenido nuevo: el pack activo y el resto de líneas intactas.
        let nuevo = std::fs::read_to_string(&options).unwrap();
        prop_assert!(nuevo.ends_with('\n'));
        let entrada = format!("file/{pack}");
        let packs_line = nuevo
            .lines()
            .find(|l| l.starts_with("resourcePacks:"))
            .expect("hay línea resourcePacks");
        prop_assert!(packs_line.contains(&entrada), "{packs_line}");
        let resto_nuevo: Vec<_> = nuevo.lines().filter(|l| !l.starts_with("resourcePacks:")).collect();
        prop_assert_eq!(resto_nuevo, antes.iter().map(String::as_str).collect::<Vec<_>>());
        // El archivo viejo no se tocó: quien lo tenía enlazado lo ve entero.
        if let Some(enlace) = enlace {
            prop_assert_eq!(std::fs::read_to_string(&enlace).unwrap(), viejo);
        }
        // Sin restos: solo se añade lo que ya había (el enlace) y nada temporal.
        sin_temporales(&env.game);
        let despues = listar(&env.game);
        prop_assert_eq!(despues, antes_de);
    }

    #[test]
    fn elegir_shader_reemplaza_la_config_sin_cortarla(
        iris_antes in prop::collection::vec(linea_de_ajuste(), 0..6),
        shaders_antes in prop::collection::vec(linea_de_ajuste(), 0..6),
        shader in "[a-z0-9]{1,8}\\.zip",
    ) {
        let env = entorno();
        env.vaciar();
        let mut iris = iris_antes.clone();
        iris.push("shaderPack=viejo.zip".into());
        let mut optsh = shaders_antes.clone();
        optsh.push("shaderPack=otro.zip".into());
        let (iris_viejo, optsh_viejo) = (iris.join("\n") + "\n", optsh.join("\n") + "\n");
        let (p_iris, p_optsh) = (
            env.game.join("config/iris.properties"),
            env.game.join("optionsshaders.txt"),
        );
        escribir(&p_iris, &iris_viejo);
        escribir(&p_optsh, &optsh_viejo);
        escribir(&env.game.join("shaderpacks").join(&shader), "zip");
        let enlaces = (enlazar(&p_iris), enlazar(&p_optsh));
        let antes_de = listar(&env.game);

        env.aplicar(&FixAction::SetShaderPack { file: shader.clone() }).unwrap();

        let esperado = |viejo: &str| {
            viejo
                .lines()
                .map(|l| if l.starts_with("shaderPack=") { format!("shaderPack={shader}") } else { l.to_owned() })
                .collect::<Vec<_>>()
                .join("\n") + "\n"
        };
        prop_assert_eq!(std::fs::read_to_string(&p_iris).unwrap(), esperado(&iris_viejo));
        prop_assert_eq!(std::fs::read_to_string(&p_optsh).unwrap(), esperado(&optsh_viejo));
        if let Some(l) = enlaces.0 {
            prop_assert_eq!(std::fs::read_to_string(&l).unwrap(), iris_viejo);
        }
        if let Some(l) = enlaces.1 {
            prop_assert_eq!(std::fs::read_to_string(&l).unwrap(), optsh_viejo);
        }
        sin_temporales(&env.game);
        prop_assert_eq!(listar(&env.game), antes_de);
    }
}

// --- restos tras un cierre brusco ------------------------------------------------
//
// Hoy el núcleo no barre nada al abrir (ver «Restos de un cierre brusco» en
// el PR): estos dos tests describen lo que haría falta y esperan decisión.

fn antiguo(path: &Path) {
    let f = std::fs::File::options().write(true).open(path).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(48 * 3600))
        .unwrap();
}

async fn abrir(dir: &Path) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap()
}

fn nueva(core_dir: &Path, rel: &str) -> PathBuf {
    let p = core_dir.join(rel);
    escribir(&p, "resto");
    p
}

#[tokio::test]
#[ignore = "contraejemplo pendiente de decisión: abrir el Core no barre temporales viejos (backup-N.zip.part, *.part de descargas)"]
async fn al_abrir_se_barren_los_temporales_viejos_y_no_los_recientes() {
    let tmp = tempfile::tempdir().unwrap();
    drop(abrir(tmp.path()).await);
    let viejos = [
        "backups/a/backup-1.zip.part",
        "libraries/x/y.jar.deadbeef.part",
    ];
    for rel in viejos {
        antiguo(&nueva(tmp.path(), rel));
    }
    let reciente = nueva(tmp.path(), "backups/a/backup-2.zip.part");

    drop(abrir(tmp.path()).await);

    for rel in viejos {
        assert!(!tmp.path().join(rel).exists(), "sigue {rel}");
    }
    assert!(reciente.exists(), "podía ser de otro proceso en marcha");
}

#[tokio::test]
#[ignore = "contraejemplo pendiente de decisión: nada devuelve game.old-N a game/ tras un corte en la restauración"]
async fn al_abrir_se_recupera_el_game_apartado_por_una_restauracion_cortada() {
    let tmp = tempfile::tempdir().unwrap();
    let core = abrir(tmp.path()).await;
    let inst = core
        .create_instance(NewInstance {
            name: "Cortada".into(),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
            },
        })
        .await
        .unwrap();
    let dir = core.instance_dir(&inst.id).unwrap();
    escribir(&dir.join("game/saves/mundo/level.dat"), "mundo");
    // Corte entre los dos renames de la restauración: lo anterior ya está
    // apartado y lo restaurado todavía no ha entrado.
    std::fs::rename(dir.join("game"), dir.join("game.old-5")).unwrap();
    drop(core);

    drop(abrir(tmp.path()).await);

    assert_eq!(
        std::fs::read_to_string(dir.join("game/saves/mundo/level.dat")).unwrap(),
        "mundo"
    );
}
