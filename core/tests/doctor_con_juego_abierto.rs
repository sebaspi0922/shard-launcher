//! Con la instancia en marcha, ningún arreglo del Doctor toca `game/` ni
//! `versions/`: quitar el `session.lock` de un mundo abierto o borrar el loader
//! que Minecraft tiene cargado haría que el juego aborte el guardado o falle.
//!
//! Solo en Unix: hace falta un proceso vivo con el `game_dir` en su línea de
//! comandos (así reconoce el núcleo una partida ajena), y con `sh` es trivial.
#![cfg(unix)]

mod comun;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use comun::{abrir_sin_red, write};
use lcore::doctor::FixAction;
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::{Core, Error};
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed, TestRunner};

/// Id de la versión que deja el instalador de Fabric para el loader de la instancia.
const LOADER: &str = "fabric-loader-0.16.0-1.21.1";

/// Proceso que hace de juego de la instancia; se mata al soltarlo.
struct Juego(std::process::Child);

impl Juego {
    /// Lanza `sh` con el `game_dir` en su línea de comandos y vuelve cuando ya
    /// está quieto (dice «listo» y se queda leyendo su entrada).
    fn abrir(game_dir: &Path) -> Self {
        let mut hijo = std::process::Command::new("sh")
            .args(["-c", "echo listo; read _"])
            .arg(game_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let salida = hijo.stdout.take().unwrap();
        let juego = Juego(hijo);
        let (avisa, listo) = mpsc::channel();
        std::thread::spawn(move || {
            let mut linea = String::new();
            let _ = BufReader::new(salida).read_line(&mut linea);
            let _ = avisa.send(linea);
        });
        let linea = listo
            .recv_timeout(Duration::from_secs(30))
            .expect("el juego no arrancó");
        assert_eq!(linea.trim(), "listo");
        juego
    }

    /// Cierra el juego (el registro sigue diciendo `running`, pero su proceso ya no existe).
    fn cerrar(mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Juego {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Escenario {
    core: Core,
    id: String,
    game: PathBuf,
    versiones: PathBuf,
    _dir: tempfile::TempDir,
}

impl Escenario {
    /// Instancia `m` con Fabric, el loader instalado, un mundo con su `session.lock`
    /// y archivos de los que tocan los demás arreglos.
    async fn nueva() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = abrir_sin_red(dir.path()).await;
        let id = core
            .create_instance(NewInstance {
                name: "M".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Fabric,
                    loader_version: Some("0.16.0".into()),
                    extra: Default::default(),
                },
            })
            .await
            .unwrap()
            .id;
        let game = core.instance_game_dir(&id).unwrap();
        let versiones = core.paths().versions_dir();
        write(game.join("saves/m/session.lock"), b"lock");
        write(game.join("saves/m/level.dat"), b"nivel");
        write(game.join("saves/otro/session.lock"), b"lock");
        write(game.join("mods/a.jar"), b"a");
        write(game.join("mods/b.jar"), b"b");
        write(game.join("config/foo.toml"), b"x=1");
        write(
            game.join("config/iris.properties"),
            b"shaderPack=viejo.zip\n",
        );
        write(game.join("optionsshaders.txt"), b"shaderPack=viejo.zip\n");
        write(game.join("options.txt"), b"resourcePacks:[\"vanilla\"]\n");
        write(game.join("resourcepacks/p.zip"), b"p");
        write(game.join("shaderpacks/s.zip"), b"s");
        write(versiones.join(LOADER).join(format!("{LOADER}.json")), b"{}");
        Escenario {
            core,
            id,
            game,
            versiones,
            _dir: dir,
        }
    }

    /// Marca la instancia como abierta por otro proceso (`--detach`, la app...).
    fn abrir_juego(&self) -> Juego {
        let juego = Juego::abrir(&self.game);
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let registro = format!(
            r#"{{"started_at":{started},"pid":{},"running":true}}"#,
            juego.0.id()
        );
        write(
            self.core
                .instance_dir(&self.id)
                .unwrap()
                .join(".last_launch.json"),
            registro,
        );
        juego
    }

    fn lock(&self) -> PathBuf {
        self.game.join("saves/m/session.lock")
    }

    fn loader(&self) -> PathBuf {
        self.versiones.join(LOADER)
    }
}

/// Rutas, tipo, tamaño y mtime de todo lo que cuelga de `raiz` (sin seguir enlaces).
fn instantanea(raiz: &Path) -> BTreeMap<PathBuf, (bool, u64, Option<std::time::SystemTime>)> {
    fn recorre(
        dir: &Path,
        raiz: &Path,
        out: &mut BTreeMap<PathBuf, (bool, u64, Option<std::time::SystemTime>)>,
    ) {
        let Ok(entradas) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entradas {
            let e = e.unwrap();
            let meta = std::fs::symlink_metadata(e.path()).unwrap();
            let rel = e.path().strip_prefix(raiz).unwrap().to_path_buf();
            out.insert(rel, (meta.is_dir(), meta.len(), meta.modified().ok()));
            if meta.is_dir() {
                recorre(&e.path(), raiz, out);
            }
        }
    }
    let mut out = BTreeMap::new();
    // La propia carpeta cuenta: su mtime cambia si entra o sale algo.
    let meta = std::fs::symlink_metadata(raiz).unwrap();
    out.insert(PathBuf::new(), (meta.is_dir(), 0, meta.modified().ok()));
    recorre(raiz, raiz, &mut out);
    out
}

#[tokio::test]
async fn borrar_bloqueos_con_el_juego_abierto_no_toca_nada() {
    let e = Escenario::nueva().await;
    let _juego = e.abrir_juego();
    assert!(e.core.is_instance_running(&e.id).await);

    let err = e
        .core
        .apply_fix(&e.id, &FixAction::ClearWorldLocks)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
    assert!(
        e.lock().exists(),
        "se borró el session.lock de un mundo abierto"
    );
    assert!(e.game.join("saves/otro/session.lock").exists());
}

#[tokio::test]
async fn reinstalar_el_loader_con_el_juego_abierto_no_toca_nada() {
    let e = Escenario::nueva().await;
    let _juego = e.abrir_juego();

    let err = e
        .core
        .apply_fix(&e.id, &FixAction::ReinstallLoader)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
    assert!(
        e.loader().join(format!("{LOADER}.json")).exists(),
        "se borró el loader en uso"
    );
}

/// Contraste: con el juego cerrado los dos arreglos siguen funcionando.
#[tokio::test]
async fn con_el_juego_cerrado_los_dos_arreglos_siguen_funcionando() {
    let e = Escenario::nueva().await;
    // Registro abierto, pero su proceso ya no existe: no hay partida.
    let juego = e.abrir_juego();
    juego.cerrar();
    assert!(!e.core.is_instance_running(&e.id).await);

    e.core
        .apply_fix(&e.id, &FixAction::ClearWorldLocks)
        .await
        .unwrap();
    assert!(!e.lock().exists());
    assert!(
        e.game.join("saves/m/level.dat").exists(),
        "solo van los bloqueos"
    );

    e.core
        .apply_fix(&e.id, &FixAction::ReinstallLoader)
        .await
        .unwrap();
    assert!(!e.loader().exists());
}

/// Todas las variantes de `FixAction`, con datos que sí existen en el escenario
/// (así llegan a tocar algo si nadie se lo impide).
fn arreglos() -> impl Strategy<Value = FixAction> {
    prop_oneof![
        prop_oneof![Just("a.jar"), Just("b.jar")].prop_map(|f| FixAction::DisableMod {
            file_name: f.into()
        }),
        (512u32..32_768).prop_map(|mb| FixAction::SetMemory { mb }),
        prop_oneof![Just(8u32), Just(17), Just(21)]
            .prop_map(|major| FixAction::InstallJava { major }),
        prop_oneof![Just("-Xss1M"), Just("-XX:+UseG1GC")]
            .prop_map(|a| FixAction::RemoveJvmArg { arg: a.into() }),
        Just(FixAction::ClearJvmArgs),
        prop_oneof![
            Just("options.txt"),
            Just("config/foo.toml"),
            Just("config/iris.properties"),
            Just("optionsshaders.txt"),
        ]
        .prop_map(|p| FixAction::DeleteInstanceFile {
            relative_path: p.into()
        }),
        Just(FixAction::ReinstallLoader),
        Just(FixAction::ClearWorldLocks),
        Just(FixAction::SelectResourcePack {
            file: "p.zip".into()
        }),
        Just(FixAction::SetShaderPack {
            file: "s.zip".into()
        }),
        Just(FixAction::InstallDependency {
            mod_id: "libx".into()
        }),
        (Just("libx"), prop::option::of(Just("a.jar"))).prop_map(|(m, f)| FixAction::UpdateMod {
            mod_id: m.into(),
            file_name: f.map(Into::into),
        }),
    ]
}

/// Con el juego abierto, `game/` y `versions/` quedan exactamente como estaban
/// (rutas, tamaños y mtime), aplique el arreglo que se aplique y acabe como acabe.
/// Cada caso parte de un escenario nuevo: así, si uno falla, el encogido no
/// arrastra lo que borraron los casos anteriores.
#[test]
fn con_el_juego_abierto_ningun_arreglo_cambia_game_ni_versions() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let mut runner = TestRunner::new(Config {
        cases: 48,
        rng_seed: RngSeed::Fixed(0x53_4841_5244),
        failure_persistence: None,
        ..Config::default()
    });
    runner
        .run(&arreglos(), |fix| {
            let e = rt.block_on(Escenario::nueva());
            let _juego = e.abrir_juego();
            let antes = (instantanea(&e.game), instantanea(&e.versiones));
            let resultado = rt.block_on(e.core.apply_fix(&e.id, &fix));
            let despues = (instantanea(&e.game), instantanea(&e.versiones));
            prop_assert_eq!(
                &despues.0,
                &antes.0,
                "cambió game/ con {:?}: {:?}",
                fix,
                resultado
            );
            prop_assert_eq!(
                &despues.1,
                &antes.1,
                "cambió versions/ con {:?}: {:?}",
                fix,
                resultado
            );
            Ok(())
        })
        .unwrap();
}
