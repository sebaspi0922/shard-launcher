mod props;

use std::sync::Arc;

use super::*;
use crate::Options;
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::secrets::MemoryStore;

fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("mod{i:02}.jar")).collect()
}

/// Sonda falsa: falla si están activos todos los mods de alguno de `bad`.
fn fake(bad: Vec<Vec<&'static str>>) -> impl AsyncFnMut(&BTreeSet<String>) -> Result<bool> {
    async move |set: &BTreeSet<String>| {
        Ok(!bad
            .iter()
            .any(|group| group.iter().all(|m| set.contains(*m))))
    }
}

#[tokio::test]
async fn aisla_un_culpable_en_pocas_pruebas() {
    let mods = names(40);
    let (out, steps) = bisect(&mods, &BTreeMap::new(), fake(vec![vec!["mod27.jar"]]))
        .await
        .unwrap();
    assert_eq!(
        out,
        BisectOutcome::Culprits {
            files: vec!["mod27.jar".into()]
        }
    );
    // 2 de control + como mucho 2 por mitad (log2(40) ≈ 6).
    assert!(steps.len() <= 2 + 2 * 6, "{} pruebas", steps.len());
    assert!(!steps[0].started && steps[1].started);
}

#[tokio::test]
async fn encuentra_la_pareja_que_choca() {
    // Caso de 5b: cada uno arranca solo, juntos no (como Sodium e Iris viejos).
    let mods = names(16);
    let (out, _) = bisect(
        &mods,
        &BTreeMap::new(),
        fake(vec![vec!["mod03.jar", "mod12.jar"]]),
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        BisectOutcome::Culprits {
            files: vec!["mod03.jar".into(), "mod12.jar".into()]
        }
    );
}

#[tokio::test]
async fn respeta_las_dependencias() {
    // `addon` necesita `lib`: nunca se prueba `addon` sin `lib`, así que el
    // culpable es `addon` y no la librería.
    let mods: Vec<String> = ["addon.jar", "lib.jar", "otro.jar", "mas.jar"]
        .map(String::from)
        .to_vec();
    let deps = BTreeMap::from([("addon.jar".to_owned(), vec!["lib.jar".to_owned()])]);
    let mut seen_addon_without_lib = false;
    let (out, _) = bisect(&mods, &deps, async |set: &BTreeSet<String>| {
        if set.contains("addon.jar") && !set.contains("lib.jar") {
            seen_addon_without_lib = true;
        }
        Ok(!set.contains("addon.jar"))
    })
    .await
    .unwrap();
    assert!(!seen_addon_without_lib);
    assert_eq!(
        out,
        BisectOutcome::Culprits {
            files: vec!["addon.jar".into()]
        }
    );
}

#[tokio::test]
async fn no_es_cosa_de_mods_o_no_se_reproduce() {
    let mods = names(4);
    let (out, steps) = bisect(&mods, &BTreeMap::new(), async |_: &BTreeSet<String>| {
        Ok(false)
    })
    .await
    .unwrap();
    assert_eq!(out, BisectOutcome::FailsWithoutMods);
    assert_eq!(steps.len(), 2);
    let (out, _) = bisect(&mods, &BTreeMap::new(), async |_: &BTreeSet<String>| {
        Ok(true)
    })
    .await
    .unwrap();
    assert_eq!(out, BisectOutcome::NotReproduced);
}

// --- sobre disco ------------------------------------------------------------------------

async fn setup() -> (tempfile::TempDir, Core, String, PathBuf) {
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
            name: "Bisect".into(),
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
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::create_dir_all(game.join("config")).unwrap();
    for f in ["a.jar", "b.jar", "malo.jar", "apagado.jar.disabled"] {
        std::fs::write(game.join("mods").join(f), b"jar").unwrap();
    }
    std::fs::write(game.join("options.txt"), "keys:modded\n").unwrap();
    std::fs::write(game.join("config/a.json"), "{\"x\":1}").unwrap();
    (dir, core, inst.id, game)
}

fn listing(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn sobre_disco_aisla_y_deja_todo_como_estaba() {
    let (_tmp, core, id, game) = setup().await;
    let mods = game.join("mods");
    let report = core
        .bisect_with(&id, async |set: &BTreeSet<String>| {
            // Lo que ve el juego en disco coincide con lo pedido.
            assert_eq!(
                game.join("mods/malo.jar").exists(),
                set.contains("malo.jar")
            );
            assert!(!game.join("mods/apagado.jar").exists());
            // El juego reescribe ajustes al arrancar.
            std::fs::write(game.join("options.txt"), "keys:perdidas\n").unwrap();
            std::fs::write(game.join("config/a.json"), "{}").unwrap();
            std::fs::write(game.join("config/nuevo.json"), "{}").unwrap();
            Ok(!game.join("mods/malo.jar").exists())
        })
        .await
        .unwrap();
    assert_eq!(
        report.outcome,
        BisectOutcome::Culprits {
            files: vec!["malo.jar".into()]
        }
    );
    let d = report.diagnosis.unwrap();
    assert_eq!(d.kind, "bisect_culprit");
    assert_eq!(
        d.fix,
        Some(FixAction::DisableMod {
            file_name: "malo.jar".into()
        })
    );
    assert_eq!(
        listing(&mods),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "keys:modded\n"
    );
    assert_eq!(listing(&game.join("config")), ["a.json"]);
    assert_eq!(
        std::fs::read_to_string(game.join("config/a.json")).unwrap(),
        "{\"x\":1}"
    );
    assert!(!core.bisect_dir(&id).unwrap().exists());
}

#[tokio::test]
async fn si_la_prueba_falla_tambien_restaura() {
    let (_tmp, core, id, game) = setup().await;
    let mut calls = 0;
    let err = core
        .bisect_with(&id, async |_: &BTreeSet<String>| {
            calls += 1;
            if calls == 3 {
                return Err(Error::InvalidInput("java no arrancó".into()));
            }
            Ok(calls == 2)
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)));
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert!(!core.bisect_dir(&id).unwrap().exists());
}

#[tokio::test]
async fn restaura_una_biseccion_que_quedo_a_medias() {
    let (_tmp, core, id, game) = setup().await;
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    // Simula que el proceso murió con la mitad desactivada.
    as_if_owner_died(&core, &id);
    std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
    std::fs::write(game.join("options.txt"), "roto\n").unwrap();
    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::Restored
    );
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "keys:modded\n"
    );
    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::None
    );
}

#[tokio::test]
async fn jugar_no_arranca_con_la_biseccion_a_medias() {
    let (_tmp, core, id, game) = setup().await;
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    // La bisección murió (Ctrl+C) con la mitad de los mods desactivados.
    as_if_owner_died(&core, &id);
    std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
    // Aquí el arranque falla después (sin cuenta ni red); lo que importa es
    // que nunca se llega a jugar un mundo sin la mitad de sus mods.
    let _ = core.launch(&id, LaunchOptions::default()).await;
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
}

/// Si el dueño de la bisección murió pero el juego de prueba sigue vivo (la app
/// cayó y el juego quedó suelto), `launch` se niega sin tocar nada: restaurar
/// mods y `options.txt` bajo un juego vivo lo corrompería.
#[cfg(unix)]
#[tokio::test]
async fn jugar_no_restaura_bajo_el_juego_de_prueba_vivo() {
    let (_tmp, core, id, game) = setup().await;
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    as_if_owner_died(&core, &id);
    std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
    std::fs::write(game.join("options.txt"), "de la prueba\n").unwrap();
    // El juego de prueba, vivo y con su `game_dir` en la línea de comandos. Dice
    // «listo» y se queda leyendo su entrada, sin hijos ni exec pendientes: en
    // macOS, mientras un proceso arranca o hace fork, el kernel puede negar sus
    // argumentos (EIO) y se vería «muerto» justo antes de `launch`.
    struct Vivo(std::process::Child);
    impl Drop for Vivo {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut hijo = std::process::Command::new("sh")
        .args(["-c", "echo listo; read _"])
        .arg(&game)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let salida = hijo.stdout.take().unwrap();
    let juego = Vivo(hijo);
    let (avisa, listo) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut linea = String::new();
        let _ = std::io::BufRead::read_line(&mut std::io::BufReader::new(salida), &mut linea);
        let _ = avisa.send(linea);
    });
    let linea = listo
        .recv_timeout(Duration::from_secs(30))
        .expect("el juego de prueba no arrancó");
    assert_eq!(linea.trim(), "listo");
    let registro = crate::sessions::LaunchRecord {
        started_at: crate::fsutil::now_secs(),
        pid: Some(juego.0.id()),
        running: true,
        ended_at: None,
    };
    core.write_launch_record(&id, &registro).await.unwrap();
    assert!(
        core.is_instance_running(&id).await,
        "el juego de prueba está vivo y su registro lo dice"
    );

    let err = core
        .launch(&id, LaunchOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InstanceRunning(_)), "{err:?}");
    assert_eq!(
        listing(&game.join("mods")),
        [
            "a.jar.disabled",
            "apagado.jar.disabled",
            "b.jar",
            "malo.jar"
        ],
        "no se reactivó nada"
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "de la prueba\n"
    );
    assert!(
        core.bisect_dir(&id).unwrap().exists(),
        "la instantánea sigue ahí"
    );
}

/// Enlace duro al archivo actual: si luego se escribe encima, el enlace cambia
/// con él; si se reemplaza por otro, conserva el contenido de antes. `None` si
/// el sistema de archivos no admite enlaces duros.
fn enlazar(path: &Path) -> Option<PathBuf> {
    let link = path.with_extension("enlace");
    std::fs::hard_link(path, &link).ok().map(|()| link)
}

#[tokio::test]
async fn restaurar_los_ajustes_no_corta_el_archivo_que_habia() {
    let (_tmp, core, id, game) = setup().await;
    std::fs::write(game.join("optionsshaders.txt"), "shaderPack=a.zip\n").unwrap();
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    // El juego dejó ajustes rotos (como archivos nuevos) y el proceso murió.
    let mut enlaces = Vec::new();
    for f in ["options.txt", "optionsshaders.txt"] {
        std::fs::remove_file(game.join(f)).unwrap();
        std::fs::write(game.join(f), "roto\n").unwrap();
        enlaces.extend(enlazar(&game.join(f)));
    }
    as_if_owner_died(&core, &id);

    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::Restored
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "keys:modded\n"
    );
    assert_eq!(
        std::fs::read_to_string(game.join("optionsshaders.txt")).unwrap(),
        "shaderPack=a.zip\n"
    );
    // Lo de antes se reemplazó entero, no se pisó a medias.
    for l in enlaces {
        assert_eq!(std::fs::read_to_string(l).unwrap(), "roto\n");
    }
    assert!(!listing(&game).iter().any(|n| n.contains(".tmp")));
}

#[tokio::test]
async fn cada_prueba_reemplaza_los_ajustes_sin_pisar_el_archivo() {
    let (_tmp, core, id, game) = setup().await;
    let mut enlace = None;
    let mut pruebas = 0;
    core.bisect_with(&id, async |_: &BTreeSet<String>| {
        pruebas += 1;
        if pruebas == 1 {
            // El juego reescribe options.txt al arrancar.
            std::fs::write(game.join("options.txt"), "keys:perdidas\n").unwrap();
            enlace = enlazar(&game.join("options.txt"));
        } else {
            // La prueba siguiente parte de los ajustes de siempre...
            assert_eq!(
                std::fs::read_to_string(game.join("options.txt")).unwrap(),
                "keys:modded\n"
            );
            // ...y lo que dejó la anterior sigue entero donde estuviera.
            if let Some(l) = &enlace {
                assert_eq!(std::fs::read_to_string(l).unwrap(), "keys:perdidas\n");
            }
        }
        Ok(!game.join("mods/malo.jar").exists())
    })
    .await
    .unwrap();
    assert!(pruebas >= 2);
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "keys:modded\n"
    );
}

// --- sonda -----------------------------------------------------------------------------

fn log(tx: &tokio::sync::broadcast::Sender<Event>, game_id: u64, line: &str) {
    tx.send(Event::GameLog {
        game_id,
        stream: crate::events::LogStream::Stdout,
        line: line.into(),
    })
    .unwrap();
}

#[tokio::test(start_paused = true)]
async fn la_sonda_no_confunde_tardar_con_fallar() {
    // Un pack grande que no llega al menú antes del límite no «falla»: se
    // corta con un error y la bisección no culpa a ningún mod.
    let (tx, mut rx) = tokio::sync::broadcast::channel(16);
    log(&tx, 7, "[main/INFO]: Loading 412 mods");
    let r = watch_probe(&mut rx, 7, Duration::from_secs(240)).await;
    assert!(matches!(r, Err(Error::InvalidInput(_))), "{r:?}");
}

#[tokio::test(start_paused = true)]
async fn la_sonda_ve_la_pantalla_de_error_de_forge() {
    // Forge y NeoForge muestran su pantalla de error después del motor de sonido.
    let (tx, mut rx) = tokio::sync::broadcast::channel(16);
    log(&tx, 7, "[Render thread/INFO]: Sound engine started");
    log(
        &tx,
        7,
        "[Render thread/FATAL] [net.minecraftforge.fml.ModLoader/LOADING]: Failed to complete lifecycle event LOAD_REGISTRIES, 1 errors found",
    );
    assert!(
        !watch_probe(&mut rx, 7, Duration::from_secs(240))
            .await
            .unwrap()
    );
}

#[tokio::test(start_paused = true)]
async fn la_sonda_da_por_bueno_el_menu() {
    let (tx, mut rx) = tokio::sync::broadcast::channel(16);
    log(&tx, 8, "[main/INFO]: Sound engine started"); // otro juego
    log(&tx, 7, "[Render thread/INFO]: Sound engine started");
    assert!(
        watch_probe(&mut rx, 7, Duration::from_secs(240))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn no_empieza_si_un_mod_tiene_tambien_su_copia_desactivada() {
    // Con `a.jar` y un `a.jar.disabled` viejo, `a.jar` no se podría desactivar.
    let (_tmp, core, id, game) = setup().await;
    std::fs::write(game.join("mods/a.jar.disabled"), b"viejo").unwrap();
    let mut calls = 0;
    let err = core
        .bisect_with(&id, async |_: &BTreeSet<String>| {
            calls += 1;
            Ok(true)
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    assert_eq!(calls, 0);
    assert_eq!(
        listing(&game.join("mods")),
        [
            "a.jar",
            "a.jar.disabled",
            "apagado.jar.disabled",
            "b.jar",
            "malo.jar"
        ]
    );
    assert!(!core.bisect_dir(&id).unwrap().exists());
}

// --- candado ---------------------------------------------------------------------------

/// Reescribe el pid del dueño de la instantánea.
fn set_pid(core: &Core, id: &str, pid: u32) {
    let path = core.bisect_dir(id).unwrap().join("state.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v["pid"] = pid.into();
    std::fs::write(&path, v.to_string()).unwrap();
}

/// Un proceso que sigue vivo hasta que se mata.
fn proceso_vivo() -> std::process::Child {
    let (prog, args): (&str, &[&str]) = if cfg!(windows) {
        ("ping", &["-n", "60", "127.0.0.1"])
    } else {
        ("sleep", &["60"])
    };
    std::process::Command::new(prog)
        .args(args)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

/// Reescribe la instantánea como si la hubiera dejado un proceso ya muerto.
fn as_if_owner_died(core: &Core, id: &str) {
    let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "true" })
        .args(if cfg!(windows) {
            &["/C", "exit"][..]
        } else {
            &[][..]
        })
        .spawn()
        .unwrap();
    let pid = child.id();
    child.wait().unwrap();
    set_pid(core, id, pid);
}

#[tokio::test]
async fn no_restaura_la_biseccion_de_otro_proceso_vivo() {
    // La instantánea la guardó otro proceso que sigue vivo: la bisección está
    // en curso y nadie más puede deshacerla por debajo.
    let (_tmp, core, id, game) = setup().await;
    let mut dueno = proceso_vivo();
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    set_pid(&core, &id, dueno.id());
    std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
    std::fs::write(game.join("options.txt"), "de la prueba\n").unwrap();

    let err = core.restore_pending_bisect(&id).await.unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
    // Ni `diagnose`, ni jugar, ni otra bisección la tocan.
    core.diagnose(&id).await.unwrap();
    assert!(core.launch(&id, LaunchOptions::default()).await.is_err());
    assert!(
        core.bisect_with(&id, async |_: &BTreeSet<String>| Ok(true))
            .await
            .is_err()
    );
    assert!(core.bisect_dir(&id).unwrap().join("state.json").exists());
    assert_eq!(
        listing(&game.join("mods")),
        [
            "a.jar.disabled",
            "apagado.jar.disabled",
            "b.jar",
            "malo.jar"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "de la prueba\n"
    );

    // Cuando ese proceso ya no existe, sí se restaura.
    dueno.kill().unwrap();
    dueno.wait().unwrap();
    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::Restored
    );
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
}

#[tokio::test]
async fn mientras_biseca_este_proceso_nadie_la_toca() {
    // Con la bisección de este mismo proceso en marcha, ni jugar ni otra
    // bisección ni `diagnose` deshacen lo que hace la prueba.
    let (_tmp, core, id, game) = setup().await;
    core.bisect_with(&id, async |set: &BTreeSet<String>| {
        let antes = listing(&game.join("mods"));
        let err = core.restore_pending_bisect(&id).await.unwrap_err();
        assert!(matches!(err, Error::InvalidInput(_)), "{err:?}");
        core.diagnose(&id).await.unwrap();
        assert!(core.launch(&id, LaunchOptions::default()).await.is_err());
        assert!(
            core.bisect_with(&id, async |_: &BTreeSet<String>| Ok(true))
                .await
                .is_err()
        );
        assert_eq!(listing(&game.join("mods")), antes);
        assert_eq!(
            game.join("mods/malo.jar").exists(),
            set.contains("malo.jar")
        );
        Ok(true)
    })
    .await
    .unwrap();
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert!(!core.bisect_dir(&id).unwrap().exists());
}

#[tokio::test]
async fn una_instantanea_vieja_solo_reactiva_los_mods() {
    // La bisección murió hace días y desde entonces el usuario cambió sus
    // ajustes y config/: eso no se pisa, pero los mods vuelven a estar activos.
    let (_tmp, core, id, game) = setup().await;
    let enabled: Vec<String> = ["a.jar", "b.jar", "malo.jar"].map(String::from).to_vec();
    core.take_bisect_snapshot(&id, &enabled).await.unwrap();
    as_if_owner_died(&core, &id);
    let path = core.bisect_dir(&id).unwrap().join("state.json");
    let mut v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    v["created_at"] = (crate::fsutil::now_secs() - 3 * 24 * 3600).into();
    std::fs::write(&path, v.to_string()).unwrap();
    std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
    std::fs::write(game.join("options.txt"), "del usuario\n").unwrap();
    std::fs::write(game.join("config/a.json"), "{\"x\":2}").unwrap();

    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::ModsOnly
    );
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert_eq!(
        std::fs::read_to_string(game.join("options.txt")).unwrap(),
        "del usuario\n"
    );
    assert_eq!(
        std::fs::read_to_string(game.join("config/a.json")).unwrap(),
        "{\"x\":2}"
    );
    assert!(!core.bisect_dir(&id).unwrap().exists());
}

#[cfg(unix)]
#[tokio::test]
async fn la_instantanea_conserva_los_enlaces_de_config() {
    let (_tmp, core, id, game) = setup().await;
    std::os::unix::fs::symlink("a.json", game.join("config/enlace.json")).unwrap();
    core.bisect_with(&id, async |_: &BTreeSet<String>| {
        std::fs::remove_file(game.join("config/enlace.json")).unwrap();
        Ok(true)
    })
    .await
    .unwrap();
    assert_eq!(
        std::fs::read_link(game.join("config/enlace.json")).unwrap(),
        Path::new("a.json")
    );
}

#[tokio::test]
async fn si_no_se_pudo_restaurar_el_siguiente_intento_si_puede() {
    // La restauración falla (aquí `options.txt` es una carpeta; en Windows
    // puede ser un jar que el juego aún tiene abierto). La instantánea queda,
    // pero a este proceso no le debe bloquear el lanzamiento: en cuanto se
    // puede, jugar la restaura en vez de decir «hay una bisección en curso».
    let (_tmp, core, id, game) = setup().await;
    let opciones = game.join("options.txt");
    let err = core
        .bisect_with(&id, async |_: &BTreeSet<String>| {
            std::fs::remove_file(&opciones).unwrap();
            std::fs::create_dir(&opciones).unwrap();
            std::fs::rename(game.join("mods/a.jar"), game.join("mods/a.jar.disabled")).unwrap();
            Ok(true)
        })
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Io { .. }), "{err:?}");
    assert!(core.bisect_dir(&id).unwrap().join("state.json").exists());

    // Se libera lo que bloqueaba.
    std::fs::remove_dir(&opciones).unwrap();
    assert_eq!(
        core.restore_pending_bisect(&id).await.unwrap(),
        PendingBisect::Restored
    );
    assert_eq!(
        listing(&game.join("mods")),
        ["a.jar", "apagado.jar.disabled", "b.jar", "malo.jar"]
    );
    assert_eq!(std::fs::read_to_string(&opciones).unwrap(), "keys:modded\n");
    assert!(!core.bisect_dir(&id).unwrap().exists());
}
