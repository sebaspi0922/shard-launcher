//! With the instance running, no Doctor fix touches `game/` or `versions/`: removing the
//! `session.lock` of an open world or deleting the loader that Minecraft has loaded
//! would make the game abort saving or fail.
//!
//! Unix only: it needs a live process with the `game_dir` in its command line (that is
//! how the core recognizes a game started by someone else), and with `sh` it is trivial.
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

/// Id of the version that the Fabric installer leaves for the instance's loader.
const LOADER: &str = "fabric-loader-0.16.0-1.21.1";

/// Process that acts as the instance's game; it is killed when dropped.
struct Juego(std::process::Child);

impl Juego {
    /// Launches `sh` with the `game_dir` in its command line and returns once it is
    /// still (it says "listo" and stays reading its input).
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

    /// Closes the game (the registry still says `running`, but its process no longer exists).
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
    /// Instance `m` with Fabric, the loader installed, a world with its `session.lock`
    /// and files of the kind the other fixes touch.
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

    /// Marks the instance as opened by another process (`--detach`, the app...).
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

/// Paths, type, size and mtime of everything under `raiz` (without following links).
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
    // The folder itself counts: its mtime changes if something enters or leaves.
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

/// `versions/<loader>` is shared by every instance with the same loader: the game open in
/// another instance stops the reinstall too. One with another loader does not.
#[tokio::test]
async fn reinstalar_un_loader_que_usa_otra_instancia_abierta_no_lo_borra() {
    let e = Escenario::nueva().await;
    let _juego = e.abrir_juego();
    let crear = |loader_version: &str| {
        e.core.create_instance(NewInstance {
            name: format!("Fabric {loader_version}"),
            game: GameVersion {
                mc: "1.21.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: Some(loader_version.into()),
                extra: Default::default(),
            },
        })
    };
    let misma = crear("0.16.0").await.unwrap().id;
    let otra = crear("0.16.5").await.unwrap().id;
    let suyo = e.versiones.join("fabric-loader-0.16.5-1.21.1");
    write(suyo.join("fabric-loader-0.16.5-1.21.1.json"), b"{}");

    let err = e
        .core
        .apply_fix(&misma, &FixAction::ReinstallLoader)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, Error::InstanceRunning(id) if *id == e.id),
        "{err:?}"
    );
    assert!(
        e.loader().join(format!("{LOADER}.json")).exists(),
        "se borró el loader de la instancia abierta"
    );

    e.core
        .apply_fix(&otra, &FixAction::ReinstallLoader)
        .await
        .unwrap();
    assert!(!suyo.exists(), "un loader que nadie usa sí se reinstala");
}

/// Contrast: with the game closed both fixes still work.
#[tokio::test]
async fn con_el_juego_cerrado_los_dos_arreglos_siguen_funcionando() {
    let e = Escenario::nueva().await;
    // Registry open, but its process no longer exists: there is no session.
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

/// All variants of `FixAction`, with data that does exist in the scenario
/// (so they do touch something if nobody stops them).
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
        Just(FixAction::UpdateLoader {
            at_least: "0.1.0".into()
        }),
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

/// With the game open, `game/` and `versions/` stay exactly as they were
/// (paths, sizes and mtime), whichever fix is applied and however it ends.
/// Each case starts from a new scenario: that way, if one fails, the shrunk case does not
/// inherit what the previous cases deleted.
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
