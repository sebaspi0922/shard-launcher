//! Properties of the bisection: the probe against a model, the lock, the old
//! snapshot, name clashes, playing with a half-done bisection and the links in
//! `config/`.

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::*;
use crate::proptest_util::config;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// --- sonda frente a un modelo (B061, B062) -------------------------------------------------

const JUEGO: u64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marca {
    Ninguna,
    Menu,
    Error,
    Ambas,
}

#[derive(Debug, Clone)]
enum Ev {
    Log {
        nuestro: bool,
        linea: String,
        marca: Marca,
    },
    Sale {
        nuestro: bool,
    },
    /// An event that the probe does not look at.
    Otro,
}

#[derive(Debug, PartialEq, Eq)]
enum Veredicto {
    Menu(bool),
    Tarda,
}

fn ruido() -> impl Strategy<Value = String> {
    "[A-Za-z0-9 \\[\\]/:._-]{0,20}"
}

/// What the game really writes (not the production constants, so that a typo or a
/// missing marker in them does not go unnoticed).
const LINEAS_MENU: [&str; 2] = ["Sound engine started", "OpenAL initialized"];
const LINEAS_ERROR: [&str; 2] = ["LoadingErrorScreen", "Failed to complete lifecycle event"];

/// A log line with the markers (if applicable) exactly as they appear in the log or
/// in mixed upper and lower case, and with text around them.
fn linea() -> impl Strategy<Value = (String, Marca)> {
    (
        ruido(),
        ruido(),
        prop_oneof![
            3 => Just(Marca::Ninguna),
            3 => Just(Marca::Menu),
            3 => Just(Marca::Error),
            1 => Just(Marca::Ambas),
        ],
        0..2usize,
        0..2usize,
        any::<bool>(),
        prop::bool::weighted(0.4),
        prop::collection::vec(any::<bool>(), 40),
    )
        .prop_map(
            |(pre, suf, marca, m, e, error_primero, tal_cual, mascara)| {
                let menu = LINEAS_MENU[m];
                let error = LINEAS_ERROR[e];
                let marcadores = match (marca, error_primero) {
                    (Marca::Ninguna, _) => String::new(),
                    (Marca::Menu, _) => menu.to_owned(),
                    (Marca::Error, _) => error.to_owned(),
                    (Marca::Ambas, false) => format!("{menu} {error}"),
                    (Marca::Ambas, true) => format!("{error} {menu}"),
                };
                let mezclado: String = if tal_cual {
                    marcadores
                } else {
                    marcadores
                        .chars()
                        .enumerate()
                        .map(|(i, c)| {
                            if mascara[i % mascara.len()] {
                                c.to_ascii_uppercase()
                            } else {
                                c.to_ascii_lowercase()
                            }
                        })
                        .collect()
                };
                (format!("{pre}{mezclado}{suf}"), marca)
            },
        )
}

fn evento() -> impl Strategy<Value = Ev> {
    prop_oneof![
        8 => (prop::bool::weighted(0.75), linea())
            .prop_map(|(nuestro, (linea, marca))| Ev::Log { nuestro, linea, marca }),
        1 => prop::bool::weighted(0.5).prop_map(|nuestro| Ev::Sale { nuestro }),
        1 => Just(Ev::Otro),
    ]
}

/// What the probe must return: the menu counts from the first marker of our game; a
/// loading error or the exit of our game give `false`; passing the limit (or GRACE
/// after the menu) with no events decides by the menu. The times (ms) never coincide
/// with a deadline, so there are no ties.
fn modelo(evs: &[(u64, Ev)], timeout_ms: u64, cierra: bool) -> Veredicto {
    let grace = GRACE.as_millis() as u64;
    let vence = |menu: Option<u64>| match menu {
        Some(_) => Veredicto::Menu(true),
        None => Veredicto::Tarda,
    };
    let (mut t, mut menu) = (0u64, None::<u64>);
    for (d, ev) in evs {
        t += d;
        let hasta = menu.map_or(timeout_ms, |m| (m + grace).min(timeout_ms));
        if t > hasta {
            return vence(menu);
        }
        match ev {
            Ev::Log {
                nuestro: true,
                marca,
                ..
            } => {
                if matches!(marca, Marca::Error | Marca::Ambas) {
                    return Veredicto::Menu(false);
                }
                if menu.is_none() && *marca == Marca::Menu {
                    menu = Some(t);
                }
            }
            Ev::Sale { nuestro: true } => return Veredicto::Menu(false),
            _ => {}
        }
    }
    if cierra {
        Veredicto::Menu(false)
    } else {
        vence(menu)
    }
}

/// Feeds the probe with the events (with a time pause, without really waiting).
fn sonda(evs: &[(u64, Ev)], timeout_ms: u64, cierra: bool) -> Result<Veredicto, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let r = rt.block_on(async {
        let (tx, mut rx) = tokio::sync::broadcast::channel(64);
        let alimenta = async move {
            for (d, ev) in evs {
                tokio::time::sleep(Duration::from_millis(*d)).await;
                let e = match ev {
                    Ev::Log { nuestro, linea, .. } => Event::GameLog {
                        game_id: if *nuestro { JUEGO } else { JUEGO + 1 },
                        stream: crate::events::LogStream::Stdout,
                        line: linea.clone(),
                    },
                    Ev::Sale { nuestro } => Event::GameExited {
                        game_id: if *nuestro { JUEGO } else { JUEGO + 1 },
                        instance_id: String::new(),
                        code: Some(1),
                        seconds_played: 0,
                    },
                    Ev::Otro => Event::GameCrashed {
                        game_id: JUEGO,
                        instance_id: String::new(),
                        crash_report: None,
                        signal: None,
                    },
                };
                let _ = tx.send(e);
            }
            // If it is not closed, the sender stays alive until the probe ends.
            (!cierra).then_some(tx)
        };
        let (r, _tx) = tokio::join!(
            watch_probe(&mut rx, JUEGO, Duration::from_millis(timeout_ms)),
            alimenta
        );
        r
    });
    match r {
        Ok(b) => Ok(Veredicto::Menu(b)),
        Err(Error::InvalidInput(_)) => Ok(Veredicto::Tarda),
        Err(e) => Err(format!("{e:?}")),
    }
}

proptest! {
    #![proptest_config(config(200))]

    /// B061 and B062: the probe follows the model for any order of lines (noise, menu and
    /// loading errors with varied capitalization, from our game and from others), exits,
    /// closed channel and time limit.
    #[test]
    fn la_sonda_sigue_al_modelo(
        evs in prop::collection::vec(((0..=12u64).prop_map(|a| a * 1000 + 7), evento()), 0..14),
        timeout_s in 1..20u64,
        cierra in any::<bool>(),
    ) {
        let timeout_ms = timeout_s * 1000 + 500;
        prop_assert_eq!(sonda(&evs, timeout_ms, cierra), Ok(modelo(&evs, timeout_ms, cierra)));
    }
}

/// A pid that does not exist on any system (on Windows they are multiples of 4 and on
/// Linux and macOS it exceeds `pid_max`), unlike that of a process that has just
/// ended, which the system may reuse right away.
const PID_MUERTO: u32 = u32::MAX - 1;

// --- instance with a half-done bisection (B039, B063, B064, B071) -------------------------

/// What is seen of the instance from outside: `mods/`, `config/` and `options*.txt`
/// (path relative to `game/` and content; folders end in `/`).
type Foto = BTreeMap<String, Vec<u8>>;

fn foto(game: &Path) -> Foto {
    fn rec(base: &Path, dir: &Path, out: &mut Foto) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let rel = p
                .strip_prefix(base)
                .unwrap()
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if p.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                rec(base, &p, out);
            } else {
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    let mut out = Foto::new();
    for d in ["mods", "config"] {
        if game.join(d).is_dir() {
            out.insert(format!("{d}/"), Vec::new());
            rec(game, &game.join(d), &mut out);
        }
    }
    for e in std::fs::read_dir(game).unwrap() {
        let p = e.unwrap().path();
        let n = p.file_name().unwrap().to_string_lossy().into_owned();
        if n.starts_with("options") && p.is_file() {
            out.insert(n, std::fs::read(&p).unwrap());
        }
    }
    out
}

/// `antes` with the mods and `despues` with `options*.txt` and `config/`: what is
/// left when re-enabling only the mods of an old snapshot.
fn solo_mods(antes: &Foto, despues: &Foto) -> Foto {
    let mut out: Foto = despues
        .iter()
        .filter(|(k, _)| !k.starts_with("mods/"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.extend(
        antes
            .iter()
            .filter(|(k, _)| k.starts_with("mods/"))
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    out
}

#[derive(Debug, Clone, Default)]
struct Ajustes {
    options: [Option<Vec<u8>>; 3],
    config: BTreeMap<String, Vec<u8>>,
}

static RUTAS_CONFIG: [&str; 6] = [
    "a.json",
    "b.toml",
    "sub/c.cfg",
    "sub/hondo/d.json",
    "otra/e.txt",
    "f con espacio.json",
];

fn bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(any::<u8>(), 0..12)
}

fn ajustes() -> impl Strategy<Value = Ajustes> {
    (
        prop::array::uniform3(prop::option::of(bytes())),
        prop::collection::btree_map(prop::sample::select(&RUTAS_CONFIG[..]), bytes(), 0..5),
    )
        .prop_map(|(options, config)| Ajustes {
            options,
            config: config.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        })
}

fn escribe_ajustes(game: &Path, a: &Ajustes) {
    let _ = std::fs::remove_dir_all(game.join("config"));
    std::fs::create_dir_all(game.join("config")).unwrap();
    for (f, c) in SNAPSHOT_FILES.iter().zip(&a.options) {
        let _ = std::fs::remove_file(game.join(f));
        if let Some(c) = c {
            std::fs::write(game.join(f), c).unwrap();
        }
    }
    for (r, c) in &a.config {
        let p = game.join("config").join(r);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, c).unwrap();
    }
}

/// An instance with mods (`activo`, and whether the bisection left them off) and
/// settings before and after the snapshot.
#[derive(Debug, Clone)]
struct Plantilla {
    mods: Vec<(bool, bool)>,
    antes: Ajustes,
    despues: Ajustes,
}

fn plantilla(max_mods: usize) -> impl Strategy<Value = Plantilla> {
    (
        prop::collection::vec((any::<bool>(), any::<bool>()), 0..max_mods),
        ajustes(),
        ajustes(),
    )
        .prop_map(|(mods, antes, mut despues)| {
            // What did not exist when saving and appears later is not deleted on restore (the
            // game would have created it anyway): it is not part of the property.
            for (a, d) in antes.options.iter().zip(despues.options.iter_mut()) {
                if a.is_none() {
                    *d = None;
                }
            }
            Plantilla {
                mods,
                antes,
                despues,
            }
        })
}

fn nombre(i: usize) -> String {
    format!("m{i:02}.jar")
}

/// Leaves the instance as it was before the bisection started.
fn prepara(game: &Path, p: &Plantilla) {
    let _ = std::fs::remove_dir_all(game.join("mods"));
    std::fs::create_dir_all(game.join("mods")).unwrap();
    for (i, (activo, _)) in p.mods.iter().enumerate() {
        let f = if *activo {
            nombre(i)
        } else {
            format!("{}.disabled", nombre(i))
        };
        std::fs::write(game.join("mods").join(f), format!("jar{i}")).unwrap();
    }
    escribe_ajustes(game, &p.antes);
}

/// Saves the snapshot and simulates what the bisection does afterwards: turns mods
/// off and the game rewrites settings and `config/`. Returns the picture from before
/// and the one from after.
async fn simula(core: &Core, id: &str, game: &Path, p: &Plantilla) -> (Foto, Foto) {
    let enabled: Vec<String> = (0..p.mods.len())
        .filter(|i| p.mods[*i].0)
        .map(nombre)
        .collect();
    core.take_bisect_snapshot(id, &enabled).await.unwrap();
    let antes = foto(game);
    for (i, (activo, apagado)) in p.mods.iter().enumerate() {
        if *activo && *apagado {
            let on = game.join("mods").join(nombre(i));
            std::fs::rename(&on, format!("{}.disabled", on.display())).unwrap();
        }
    }
    escribe_ajustes(game, &p.despues);
    (antes, foto(game))
}

/// Changes the snapshot's `state.json`.
fn edita_estado(core: &Core, id: &str, f: impl FnOnce(&mut serde_json::Value)) {
    let path = core.bisect_dir(id).unwrap().join("state.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    f(&mut v);
    std::fs::write(&path, v.to_string()).unwrap();
}

fn hay_instantanea(core: &Core, id: &str) -> bool {
    core.bisect_dir(id).unwrap().join("state.json").exists()
}

proptest! {
    #![proptest_config(config(24))]

    /// B039: playing with a half-done bisection (even if startup fails afterwards, here
    /// without Java or account) leaves mods, `options*.txt` and `config/` as they were
    /// when the snapshot was saved; without a snapshot it touches nothing.
    #[test]
    fn jugar_deshace_la_biseccion_a_medias(
        p in plantilla(30),
        muerto in any::<bool>(),
        edad in 0..3000i64,
    ) {
        rt().block_on(async {
            let (_tmp, core, id, game) = setup().await;
            prepara(&game, &p);
            let limpia = foto(&game);
            let _ = core.launch(&id, LaunchOptions::default()).await;
            prop_assert_eq!(foto(&game), limpia, "sin instantánea, jugar no toca nada");

            let (antes, _) = simula(&core, &id, &game, &p).await;
            let creada = crate::fsutil::now_secs() - edad;
            edita_estado(&core, &id, |v| {
                v["created_at"] = creada.into();
                v["pid"] = if muerto {
                    PID_MUERTO.into()
                } else {
                    serde_json::Value::Null
                };
            });
            let _ = core.launch(&id, LaunchOptions::default()).await;
            prop_assert_eq!(foto(&game), antes);
            prop_assert!(!hay_instantanea(&core, &id));
            Ok::<(), TestCaseError>(())
        })?;
    }
}

/// Leaves the instance ready to launch without network: an already installed Vanilla
/// version and a "java" (shell script) that records, before exiting, which files it
/// saw in `mods/`. Returns where it records them.
#[cfg(unix)]
async fn instancia_lanzable(core: &Core, id: &str, dir: &Path) -> PathBuf {
    use sha1::Digest;
    use std::os::unix::fs::PermissionsExt;
    fn sha1(data: &[u8]) -> String {
        hex::encode(sha1::Sha1::digest(data))
    }
    let paths = core.paths();
    let write = |path: PathBuf, data: &[u8]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    let cliente = b"cliente";
    write(paths.versions_dir().join("falsa/falsa.jar"), cliente);
    let indice = br#"{"objects":{}}"#;
    write(paths.assets_dir().join("indexes/falsa.json"), indice);
    let url = "https://example.invalid/x";
    let version = serde_json::json!({
        "id": "falsa",
        "mainClass": "Falsa",
        "downloads": { "client": { "url": url, "sha1": sha1(cliente), "size": cliente.len() } },
        "assetIndex": { "id": "falsa", "url": url, "sha1": sha1(indice), "size": indice.len() },
        "libraries": []
    });
    write(
        paths.versions_dir().join("falsa/falsa.json"),
        version.to_string().as_bytes(),
    );
    // It is written to a temporary file and renamed: whoever waits never sees it halfway.
    let visto = dir.join("visto.txt");
    let java = dir.join("java-falso.sh");
    let script = format!(
        "#!/bin/sh\nLC_ALL=C\nfor f in mods/*; do echo \"${{f#mods/}}\"; done > '{v}.tmp' && mv '{v}.tmp' '{v}'\n",
        v = visto.display()
    );
    write(java.clone(), script.as_bytes());
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut inst = core.get_instance(id).await.unwrap();
    inst.game.loader = LoaderKind::Vanilla;
    inst.game.loader_version = None;
    inst.game.mc = "falsa".into();
    inst.java.path = Some(java);
    core.save_instance(&inst).await.unwrap();
    core.add_offline_account("Alex").await.unwrap();
    visto
}

#[cfg(unix)]
const MUCHOS: usize = 1500;

#[cfg(unix)]
proptest! {
    #![proptest_config(config(3))]

    /// B039, seen from the game: the one that starts finds `mods/` as before the
    /// interrupted bisection, not with disabled mods; what matters is the moment of
    /// startup, not what remains on disk afterwards. Unix only (the "java" is a shell
    /// script). Since the game starts at the same time as the late restore would proceed,
    /// catching that order is a matter of timing, not a certainty: restoring before
    /// launching never fails.
    #[test]
    fn el_juego_arranca_con_los_mods_de_antes_de_la_biseccion(
        mut p in plantilla(10),
        muerto in any::<bool>(),
    ) {
        // Many mods turned off: restoring them takes longer than starting the "java", so
        // whoever restores after launching shows itself.
        p.mods.extend([(true, true); MUCHOS]);
        rt().block_on(async {
            let (tmp, core, id, game) = setup().await;
            let visto = instancia_lanzable(&core, &id, tmp.path()).await;
            prepara(&game, &p);
            let esperado = listing(&game.join("mods"));
            simula(&core, &id, &game, &p).await;
            prop_assert_ne!(listing(&game.join("mods")), esperado.clone());
            edita_estado(&core, &id, |v| {
                v["pid"] = if muerto {
                    PID_MUERTO.into()
                } else {
                    serde_json::Value::Null
                };
            });
            let _ = std::fs::remove_file(&visto);
            core.launch(&id, LaunchOptions::default()).await.unwrap();
            for _ in 0..200 {
                if visto.exists() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let visto = std::fs::read_to_string(&visto).expect("el juego falso no llegó a arrancar");
            let visto: Vec<&str> = visto.lines().collect();
            // Only the differences: with so many mods, dumping both lists is unreadable.
            let de_mas: Vec<_> = visto.iter().filter(|f| !esperado.iter().any(|e| e == *f)).take(3).collect();
            prop_assert!(
                de_mas.is_empty() && visto.len() == esperado.len(),
                "el juego vio {} archivos en mods/ y eran {}; por ejemplo {:?}",
                visto.len(),
                esperado.len(),
                de_mas
            );
            Ok::<(), TestCaseError>(())
        })?;
    }
}

/// Ages (s) of the snapshot: in the future, recent, around `STALE_AFTER` (with a
/// margin so that one extra second does not change the side) and months old. The
/// exact boundary (3598..3602) is deliberately not generated: the test and the code
/// read the clock at different moments and it would be flaky, so `>` versus `>=` is
/// not distinguished here.
fn edad() -> impl Strategy<Value = i64> {
    prop_oneof![
        -3600..=0i64,
        0..3590i64,
        3590..=3597i64,
        3603..=3610i64,
        3610..400 * 24 * 3600i64,
    ]
}

proptest! {
    #![proptest_config(config(24))]

    /// B071: without a snapshot nothing happens; with one, up to `STALE_AFTER` everything
    /// comes back (mods, settings and `config/`) and beyond that only the mods, with
    /// `options*.txt` and `config/` as the user left them. Afterwards the snapshot is gone
    /// and repeating changes nothing.
    #[test]
    fn la_instantanea_vieja_solo_reactiva_los_mods_siempre(
        p in plantilla(12),
        edad in edad(),
    ) {
        rt().block_on(async {
            let (_tmp, core, id, game) = setup().await;
            prepara(&game, &p);
            let limpia = foto(&game);
            prop_assert_eq!(core.restore_pending_bisect(&id).await.unwrap(), PendingBisect::None);
            prop_assert_eq!(foto(&game), limpia);

            let (antes, despues) = simula(&core, &id, &game, &p).await;
            let creada = crate::fsutil::now_secs() - edad;
            edita_estado(&core, &id, |v| {
                v["created_at"] = creada.into();
                v["pid"] = PID_MUERTO.into();
            });
            let (esperado, quedo) = if edad <= STALE_AFTER.as_secs() as i64 {
                (antes, PendingBisect::Restored)
            } else {
                (solo_mods(&antes, &despues), PendingBisect::ModsOnly)
            };
            prop_assert_eq!(core.restore_pending_bisect(&id).await.unwrap(), quedo, "edad {}", edad);
            prop_assert_eq!(foto(&game), esperado.clone());
            prop_assert!(!core.bisect_dir(&id).unwrap().exists());
            prop_assert_eq!(core.restore_pending_bisect(&id).await.unwrap(), PendingBisect::None);
            prop_assert_eq!(foto(&game), esperado);
            Ok::<(), TestCaseError>(())
        })?;
    }
}

// --- candado (B064) --------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dueno {
    /// Snapshot without a pid (from an earlier version).
    SinPid,
    /// Its process no longer exists.
    Muerto,
    /// Its process is alive and started before the snapshot (this process, with its
    /// bisection running; it has been alive only a short time: the snapshot is always
    /// recent).
    Vivo,
    /// Like `Vivo`, but with the age requested: the oldest process on the machine, if it
    /// started before the snapshot.
    Veterano,
    /// Its process is the parent of this one (alive, foreign and started earlier). It
    /// always runs, on any machine, whatever time it has been on: it is the foreign,
    /// living owner that does not depend on a veteran.
    Padre,
    /// The pid is that of this process's parent (alive and foreign), but the snapshot is
    /// from before it started: the pid was reused.
    PidReusado,
    /// This same process saved it, but its bisection no longer exists (it ended without
    /// being able to restore, for example with a locked jar): the app, which is still
    /// alive, cannot be left unable to launch, so there is no owner.
    PropioSinBiseccion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Llamada {
    Restaurar,
    Diagnosticar,
    Jugar,
    Biseccionar,
    /// What whoever saved the snapshot does (it does not look at the lock).
    Abortar,
}

/// When this process started (s since 1970), as `owner_alive` sees it. It is queried
/// once: on Windows and macOS asking `sysinfo` is slow.
fn inicio_propio() -> i64 {
    use std::sync::OnceLock;
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    static INICIO: OnceLock<i64> = OnceLock::new();
    *INICIO.get_or_init(|| {
        let pid = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.process(pid).unwrap().start_time() as i64
    })
}

/// The parent process of this one: its pid and when it started (s since 1970). It is
/// the foreign, living owner of `Padre` and `PidReusado`. `None` if it is not seen
/// (the parent already ended); then those owners are skipped with a warning. It is
/// queried once: on Windows and macOS asking `sysinfo` is slow.
fn padre() -> Option<(u32, i64)> {
    use std::sync::OnceLock;
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    static PADRE: OnceLock<Option<(u32, i64)>> = OnceLock::new();
    *PADRE.get_or_init(|| {
        let yo = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        let padre = sys.process(yo)?.parent()?;
        let inicio = sys.process(padre)?.start_time() as i64;
        Some((padre.as_u32(), inicio))
    })
}

/// The oldest process visible on this machine (`init` on Linux, `launchd` on macOS,
/// the system on Windows): its pid and when it started (s since 1970). It is the
/// `Veterano` owner. It is looked up once; `None` if none is seen (some containers).
fn veterano() -> Option<(u32, i64)> {
    use std::sync::OnceLock;
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    static VETERANO: OnceLock<Option<(u32, i64)>> = OnceLock::new();
    *VETERANO.get_or_init(|| {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.processes()
            .iter()
            .filter(|(pid, p)| pid.as_u32() != 0 && p.start_time() > 0)
            .map(|(pid, p)| (pid.as_u32(), p.start_time() as i64))
            .min_by_key(|(pid, t)| (*t, *pid))
    })
}

/// Whether there is a live process that was already alive `edad` s ago. If not (a
/// freshly started machine, like CI ones), a warning is shown once and that owner is
/// skipped.
fn hay_veterano(edad: i64) -> bool {
    use std::sync::Once;
    static AVISO: Once = Once::new();
    let hay = veterano().is_some_and(|(_, t)| t <= crate::fsutil::now_secs() - edad);
    if !hay {
        AVISO.call_once(|| {
            eprintln!("candado: sin dueño veterano (ningún proceso lleva vivo {edad} s); se salta")
        });
    }
    hay
}

const DUENOS: [Dueno; 7] = [
    Dueno::SinPid,
    Dueno::Muerto,
    Dueno::Vivo,
    Dueno::Padre,
    Dueno::Veterano,
    Dueno::PidReusado,
    Dueno::PropioSinBiseccion,
];
const LLAMADAS: [Llamada; 5] = [
    Llamada::Restaurar,
    Llamada::Diagnosticar,
    Llamada::Jugar,
    Llamada::Biseccionar,
    Llamada::Abortar,
];

/// A snapshot of that owner and that age (s), one call, and what remains on disk.
async fn prueba_candado(
    (core, id, game): &(Core, String, PathBuf),
    p: &Plantilla,
    dueno: Dueno,
    llamada: Llamada,
    edad: i64,
) -> Result<(), TestCaseError> {
    let mut p = p.clone();
    if llamada == Llamada::Biseccionar && !p.mods.iter().any(|m| m.0) {
        // With no active mods the bisection fails because of that and not because of the lock.
        p.mods.push((true, false));
    }
    let ctx = format!("{dueno:?} + {llamada:?}, edad {edad}");
    // The instance is reused: the snapshot from the previous case is removed.
    let _ = std::fs::remove_dir_all(core.bisect_dir(id).unwrap());
    prepara(game, &p);
    let (antes, despues) = simula(core, id, game, &p).await;
    let ahora = crate::fsutil::now_secs();
    let inicio = inicio_propio();
    let creada = match dueno {
        Dueno::Vivo | Dueno::PropioSinBiseccion => (ahora - edad).max(inicio),
        Dueno::Padre => (ahora - edad).max(padre().unwrap().1),
        Dueno::PidReusado => padre().unwrap().1 - 1,
        _ => ahora - edad,
    };
    edita_estado(core, id, |v| {
        v["created_at"] = creada.into();
        match dueno {
            Dueno::SinPid => v["pid"] = serde_json::Value::Null,
            Dueno::Muerto => v["pid"] = PID_MUERTO.into(),
            Dueno::Vivo | Dueno::PropioSinBiseccion => v["pid"] = std::process::id().into(),
            Dueno::Padre | Dueno::PidReusado => v["pid"] = padre().unwrap().0.into(),
            Dueno::Veterano => v["pid"] = veterano().unwrap().0.into(),
        }
    });
    let vivo = matches!(dueno, Dueno::Vivo | Dueno::Padre | Dueno::Veterano);
    // An owner that is this process is only alive for as long as its bisection lasts.
    let _activa = (dueno == Dueno::Vivo).then(|| Activa::marcar(core, id).unwrap());
    let reciente = ahora - creada <= STALE_AFTER.as_secs() as i64;
    let esperado = match llamada {
        Llamada::Abortar => antes.clone(),
        _ if vivo => despues.clone(),
        _ if reciente => antes.clone(),
        _ => solo_mods(&antes, &despues),
    };
    let tocable = llamada == Llamada::Abortar || !vivo;

    let mut sondeos = 0;
    let mut restaurado = None;
    let mut abortado = None;
    let r = match llamada {
        Llamada::Restaurar => core
            .restore_pending_bisect(id)
            .await
            .map(|r| restaurado = Some(r)),
        Llamada::Diagnosticar => core.diagnose(id).await.map(|_| ()),
        Llamada::Jugar => core.launch(id, LaunchOptions::default()).await.map(|_| ()),
        Llamada::Biseccionar => core
            .bisect_with(id, async |_: &BTreeSet<String>| {
                sondeos += 1;
                Ok(true)
            })
            .await
            .map(|_| ()),
        Llamada::Abortar => core.abort_bisect(id).await.map(|r| abortado = Some(r)),
    };
    if let Some(r) = restaurado {
        let esperado = if reciente {
            PendingBisect::Restored
        } else {
            PendingBisect::ModsOnly
        };
        prop_assert_eq!(r, esperado, "{}", ctx);
    }
    if let Some(r) = abortado {
        prop_assert!(r, "{ctx}: abort_bisect no encontró la instantánea");
    }
    if vivo && !matches!(llamada, Llamada::Diagnosticar | Llamada::Abortar) {
        prop_assert!(matches!(r, Err(Error::InvalidInput(_))), "{ctx}: {r:?}");
        prop_assert_eq!(sondeos, 0, "{}", ctx);
    }
    if matches!(llamada, Llamada::Restaurar | Llamada::Abortar) {
        prop_assert!(
            r.is_ok() != (vivo && llamada == Llamada::Restaurar),
            "{ctx}: {r:?}"
        );
    }
    prop_assert_eq!(foto(game), esperado.clone(), "{}", ctx);
    prop_assert_eq!(hay_instantanea(core, id), !tocable, "{}", ctx);
    if tocable {
        prop_assert_eq!(
            core.restore_pending_bisect(id).await.unwrap(),
            PendingBisect::None,
            "{}",
            ctx
        );
        prop_assert_eq!(foto(game), esperado, "{}", ctx);
    }
    Ok(())
}

proptest! {
    #![proptest_config(config(3))]

    /// B064: with the owner alive (and started earlier), neither restoring, nor
    /// `diagnose`, nor playing, nor another bisection touch `mods/`, `config/`,
    /// `options*.txt` or the snapshot, and those that can fail with `InvalidInput`; the
    /// owner does restore. Without a living owner everything is restored (only the mods if
    /// it is older than `STALE_AFTER`) and repeating changes nothing (also if the owner is
    /// this process but it is no longer bisecting). Each case goes through all the
    /// combinations of owner and call, with a recent snapshot and an old one. With the
    /// `Vivo` owner the old one is in fact recent (this process started a short while
    /// ago); the one older than `STALE_AFTER` with a living owner is covered by
    /// `Veterano`, which is skipped (with a warning) if no process has been alive that
    /// long. `Padre`, the parent process of this one, always runs: it is the foreign,
    /// living owner that does not depend on how long the machine has been on.
    #[test]
    fn el_candado_protege_la_biseccion_en_curso(
        p in plantilla(10),
        reciente in 0..3000i64,
        vieja in 4200..7200i64,
    ) {
        rt().block_on(async {
            let (_tmp, core, id, game) = setup().await;
            let inst = (core, id, game);
            for edad in [reciente, vieja] {
                for dueno in DUENOS {
                    if dueno == Dueno::Veterano && !hay_veterano(edad) {
                        continue;
                    }
                    // Without a visible parent (it already ended) there is no foreign living owner
                    // that is not the veteran.
                    if matches!(dueno, Dueno::Padre | Dueno::PidReusado) && padre().is_none() {
                        eprintln!("candado: no se ve el proceso padre; se salta {dueno:?}");
                        continue;
                    }
                    for llamada in LLAMADAS {
                        prueba_candado(&inst, &p, dueno, llamada, edad).await?;
                    }
                }
            }
            Ok::<(), TestCaseError>(())
        })?;
    }
}

// --- choques de nombres (B063) ---------------------------------------------------------

proptest! {
    #![proptest_config(config(24))]

    /// B063: if any active mod also has its `.disabled` copy, the bisection refuses with
    /// `InvalidInput` naming all those files, without calling the probe and without
    /// touching `mods/`; if there are no clashes it finishes and `mods/` stays the same
    /// as at the start, whichever mod fails.
    #[test]
    fn la_biseccion_se_niega_si_hay_copias_desactivadas(
        mods in prop::collection::vec(any::<bool>(), 1..8),
        inactivos in 0..4usize,
        malo in prop::option::of(0..8usize),
    ) {
        rt().block_on(async {
            let (_tmp, core, id, game) = setup().await;
            let mods_dir = game.join("mods");
            std::fs::remove_dir_all(&mods_dir).unwrap();
            std::fs::create_dir_all(&mods_dir).unwrap();
            for (i, choca) in mods.iter().enumerate() {
                std::fs::write(mods_dir.join(nombre(i)), format!("jar{i}")).unwrap();
                if *choca {
                    std::fs::write(mods_dir.join(format!("{}.disabled", nombre(i))), format!("viejo{i}")).unwrap();
                }
            }
            for i in 0..inactivos {
                std::fs::write(mods_dir.join(format!("z{i}.jar.disabled")), "off").unwrap();
            }
            let malo = malo.filter(|m| *m < mods.len()).map(nombre);
            let antes = foto(&game);
            let mut sondeos = 0;
            let r = core
                .bisect_with(&id, async |set: &BTreeSet<String>| {
                    sondeos += 1;
                    Ok(!malo.as_ref().is_some_and(|m| set.contains(m)))
                })
                .await;
            if mods.iter().any(|c| *c) {
                let Err(Error::InvalidInput(msg)) = r else {
                    return Err(TestCaseError::fail(format!("tenía que negarse: {r:?}")));
                };
                for (i, _) in mods.iter().enumerate().filter(|(_, c)| **c) {
                    prop_assert!(msg.contains(&nombre(i)), "falta {} en {msg}", nombre(i));
                }
                prop_assert_eq!(sondeos, 0);
            } else {
                let report = r.unwrap();
                prop_assert_eq!(
                    report.outcome,
                    match malo {
                        Some(m) => BisectOutcome::Culprits { files: vec![m] },
                        None => BisectOutcome::NotReproduced,
                    }
                );
            }
            prop_assert_eq!(foto(&game), antes);
            prop_assert!(!core.bisect_dir(&id).unwrap().exists());
            Ok::<(), TestCaseError>(())
        })?;
    }
}

// --- symbolic links in config/ (B065) ----------------------------------------------

#[cfg(unix)]
mod enlaces {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Nodo {
        Dir,
        Archivo(Vec<u8>),
        Enlace(PathBuf),
    }

    #[derive(Debug, Clone)]
    enum Destino {
        Roto,
        Relativo(&'static str),
        Fuera,
        FueraArchivo,
        Origen,
    }

    #[derive(Debug, Clone)]
    enum Entrada {
        Dir,
        Archivo(Vec<u8>),
        Enlace(Destino),
    }

    static RELATIVOS: [&str; 7] = ["e0", "..", ".", "../e1", "sub/../x", "nada", "../../fuera"];
    static PREFIJOS: [&str; 4] = ["e", "con espacio ", "ñu", ".oculto"];

    fn entrada() -> impl Strategy<Value = (usize, usize, Entrada)> {
        let destino = prop_oneof![
            2 => Just(Destino::Roto),
            3 => prop::sample::select(&RELATIVOS[..]).prop_map(Destino::Relativo),
            1 => Just(Destino::Fuera),
            1 => Just(Destino::FueraArchivo),
            1 => Just(Destino::Origen),
        ];
        (
            any::<usize>(),
            0..PREFIJOS.len(),
            prop_oneof![
                3 => Just(Entrada::Dir),
                4 => bytes().prop_map(Entrada::Archivo),
                4 => destino.prop_map(Entrada::Enlace),
            ],
        )
    }

    fn arbol(dir: &Path) -> BTreeMap<PathBuf, Nodo> {
        fn rec(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Nodo>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                let rel = p.strip_prefix(base).unwrap().to_path_buf();
                let t = std::fs::symlink_metadata(&p).unwrap().file_type();
                if t.is_symlink() {
                    out.insert(rel, Nodo::Enlace(std::fs::read_link(&p).unwrap()));
                } else if t.is_dir() {
                    out.insert(rel, Nodo::Dir);
                    rec(base, &p, out);
                } else {
                    out.insert(rel, Nodo::Archivo(std::fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = BTreeMap::new();
        rec(dir, dir, &mut out);
        out
    }

    proptest! {
        #![proptest_config(config(60))]

        /// B065: copying a tree and copying it again leaves it identical: same names,
        /// contents and link targets (without following them or copying what is outside, even
        /// if they are broken or point to the tree itself).
        #[test]
        fn copiar_el_arbol_conserva_los_enlaces(
            entradas in prop::collection::vec(entrada(), 0..30),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let (origen, fuera) = (tmp.path().join("origen"), tmp.path().join("fuera"));
            std::fs::create_dir_all(&origen).unwrap();
            std::fs::create_dir_all(&fuera).unwrap();
            std::fs::write(fuera.join("secreto.txt"), "no se copia").unwrap();
            let mut dirs = vec![origen.clone()];
            for (i, (padre, pre, e)) in entradas.into_iter().enumerate() {
                let ruta = dirs[padre % dirs.len()].join(format!("{}{i}", PREFIJOS[pre]));
                match e {
                    Entrada::Dir => {
                        std::fs::create_dir(&ruta).unwrap();
                        dirs.push(ruta);
                    }
                    Entrada::Archivo(b) => std::fs::write(&ruta, b).unwrap(),
                    Entrada::Enlace(d) => {
                        let destino = match d {
                            Destino::Roto => PathBuf::from("no-existe"),
                            Destino::Relativo(r) => PathBuf::from(r),
                            Destino::Fuera => fuera.clone(),
                            Destino::FueraArchivo => fuera.join("secreto.txt"),
                            Destino::Origen => origen.clone(),
                        };
                        std::os::unix::fs::symlink(destino, &ruta).unwrap();
                    }
                }
            }
            let (copia, vuelta) = (tmp.path().join("copia"), tmp.path().join("vuelta"));
            copy_dir_sync(&origen, &copia).unwrap();
            copy_dir_sync(&copia, &vuelta).unwrap();
            let esperado = arbol(&origen);
            prop_assert_eq!(arbol(&copia), esperado.clone());
            prop_assert_eq!(arbol(&vuelta), esperado);
            prop_assert_eq!(arbol(&fuera).len(), 1);
        }
    }
}
