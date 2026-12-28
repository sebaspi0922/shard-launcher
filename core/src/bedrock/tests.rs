use super::*;
use crate::testutil::core;

fn game(engine: Option<&str>, mc: &str) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader: LoaderKind::Bedrock,
        loader_version: engine.map(str::to_owned),
        extra: Default::default(),
    }
}

pub(super) fn host(os: Os, dir: &std::path::Path) -> Host {
    Host {
        os,
        path: Some(dir.join("bin").into_os_string()),
        home: Some(dir.join("home")),
        xdg_data_home: None,
        xdg_config_home: None,
        appdata: Some(dir.join("appdata")),
        applications: vec![dir.join("Applications")],
        data: dir.join("bedrock"),
    }
}

#[test]
fn cada_motor_ida_y_vuelta() {
    for e in ENGINES {
        assert_eq!(EngineId::parse(e.as_str()), Some(e));
        assert_eq!(EngineId::parse(&e.as_str().to_uppercase()), Some(e));
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, format!("\"{}\"", e.as_str()));
    }
    assert!(matches!(
        EngineId::parse_or_err("flarial"),
        Err(Error::InvalidInput(_))
    ));
}

#[test]
fn cada_sistema_ofrece_sus_motores() {
    let en = |os| {
        ENGINES
            .into_iter()
            .filter(|e| e.available_on(os))
            .collect::<Vec<_>>()
    };
    assert_eq!(en(Os::Windows), [EngineId::WindowsStore]);
    assert_eq!(
        en(Os::Linux),
        [EngineId::BedrockOnLinux, EngineId::Mcpelauncher]
    );
    assert_eq!(en(Os::Mac), [EngineId::Blockintosh, EngineId::Mcpelauncher]);
    assert!(en(Os::Other).is_empty());
}

#[test]
fn donde_instala_contenido_shard() {
    let en = |os| {
        ENGINES
            .into_iter()
            .filter(|e| e.available_on(os) && e.installs_content(os))
            .collect::<Vec<_>>()
    };
    assert_eq!(en(Os::Windows), [EngineId::WindowsStore]);
    assert_eq!(
        en(Os::Linux),
        [EngineId::BedrockOnLinux, EngineId::Mcpelauncher]
    );
    // On macOS, Blockintosh and mcpelauncher import from their own app.
    assert!(en(Os::Mac).is_empty());
}

#[test]
fn reglas_de_la_instancia() {
    assert!(check_game(&game(Some("windows_store"), LATEST)).is_ok());
    assert!(check_game(&game(Some("windows_store"), PREVIEW)).is_ok());
    assert!(check_game(&game(Some("bedrock_on_linux"), "1.21.130.4")).is_ok());
    for bad in [
        game(None, LATEST),
        game(Some("flarial"), LATEST),
        game(Some("bedrock_on_linux"), " "),
        // The Store does not let you choose a version.
        game(Some("windows_store"), "1.21.130.4"),
        game(Some("blockintosh"), "1.21.130.4"),
    ] {
        assert!(
            matches!(check_game(&bad), Err(Error::InvalidInput(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn aviso_de_otra_serie_mayor() {
    let bol = EngineId::BedrockOnLinux;
    assert_eq!(version_warning(bol, Some("3.1.0")), None);
    assert_eq!(version_warning(bol, Some("v3.0.9")), None);
    let aviso = version_warning(bol, Some("4.0.0")).unwrap();
    assert_eq!(aviso.kind, "bedrock_version_untested");
    assert_eq!(aviso.params["found"], "4.0.0");
    assert!(
        aviso.message.starts_with("Shard was tested with"),
        "{aviso}"
    );
    // In 0.x each minor is a series.
    let bk = EngineId::Blockintosh;
    assert_eq!(version_warning(bk, Some("0.7.1-beta.85")), None);
    assert!(version_warning(bk, Some("0.8.0")).is_some());
    // Without a version or without a tested version, there is no warning.
    assert_eq!(version_warning(bol, None), None);
    assert_eq!(version_warning(bol, Some("raro")), None);
    assert_eq!(version_warning(EngineId::WindowsStore, Some("9.9")), None);
}

#[tokio::test]
async fn estado_de_los_motores_en_un_sistema_vacio() {
    let dir = tempfile::tempdir().unwrap();
    let list = engines_with(&host(Os::Linux, dir.path())).await;
    assert_eq!(list.len(), ENGINES.len());
    let mcpe = list
        .iter()
        .find(|s| s.id == EngineId::Mcpelauncher)
        .unwrap();
    assert!(mcpe.available && mcpe.detected.is_none());
    assert_eq!(mcpe.warning, Some(ANDROID_WARNING));
    let store = list
        .iter()
        .find(|s| s.id == EngineId::WindowsStore)
        .unwrap();
    assert!(!store.available && store.detected.is_none());
    // The JSON of `shard bedrock engines` (docs/cli-json.md).
    let v = serde_json::to_value(&list[0]).unwrap();
    for k in [
        "id",
        "name",
        "available",
        "detected",
        "install",
        "chooses_version",
        "launch",
        "warning",
        "version_warning",
    ] {
        assert!(v.get(k).is_some(), "falta {k}");
    }
    assert_eq!(v["install"]["kind"], "store");
}

#[test]
fn which_busca_en_el_path() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let h = host(Os::Linux, dir.path());
    assert_eq!(h.which("bedrock-on-linux"), None);
    let exe = bin.join("bedrock-on-linux");
    std::fs::write(&exe, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Without execute permission it does not count.
        assert_eq!(h.which("bedrock-on-linux"), None);
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(h.which("bedrock-on-linux"), Some(exe));
}

#[tokio::test]
async fn crear_una_instancia_bedrock() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let i = core
        .create_bedrock_instance("Bedrock", EngineId::WindowsStore, None)
        .await
        .unwrap();
    assert_eq!(i.game.loader, LoaderKind::Bedrock);
    assert_eq!(i.game.mc, LATEST);
    assert_eq!(engine_of(&i.game).unwrap(), EngineId::WindowsStore);
    // A specific build only with an engine that lets you choose.
    let err = core
        .create_bedrock_instance("Otra", EngineId::WindowsStore, Some("1.21.130.4"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)));
    // And it reads back the same from disk.
    let leida = core.get_instance(&i.id).await.unwrap();
    assert_eq!(leida.game, i.game);
}

/// A fake program in `bin/`: a shell script that does what `body` says.
#[cfg(unix)]
pub(super) fn fake(dir: &std::path::Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let p = bin.join(name);
    std::fs::write(
        &p,
        format!("#!/bin/sh\n[ -n \"$SHARD_FAKE_PROBE\" ] && exit 0\n{body}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    // If another test forks while the file is open for writing, the child inherits that
    // descriptor until its exec and running the script gives ETXTBSY. We wait until it can be
    // done.
    for _ in 0..100 {
        match std::process::Command::new(&p)
            .env("SHARD_FAKE_PROBE", "1")
            .status()
        {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            r => {
                r.unwrap();
                return;
            }
        }
    }
    panic!("{} sigue ocupado", p.display());
}

fn instancia(engine: EngineId, mc: &str) -> Instance {
    let json = serde_json::json!({
        "schema": 1, "id": "roca", "name": "Roca", "created_at": 0,
        "game": {"mc": mc, "loader": "bedrock", "loader_version": engine.as_str()},
    });
    serde_json::from_value(json).unwrap()
}

/// A line of simulated `Get-AppxPackage`: package, version and folder (empty = broken).
#[cfg(unix)]
type Paquete<'a> = (&'a str, &'a str, &'a str);

/// Simulated `Get-AppxPackage`: prints `nombre|versión|carpeta` for each package in
/// `instalados`.
#[cfg(unix)]
fn powershell(dir: &std::path::Path, instalados: &[Paquete]) {
    let lineas: String = instalados
        .iter()
        .map(|(p, v, l)| format!("echo '{p}|{v}|{l}'\n"))
        .collect();
    fake(dir, "powershell", &lineas);
}

/// An installation folder that exists.
#[cfg(unix)]
fn contenido(dir: &std::path::Path, nombre: &str) -> String {
    let c = dir.join("XboxGames").join(nombre).join("Content");
    std::fs::create_dir_all(&c).unwrap();
    c.to_string_lossy().into_owned()
}

#[cfg(unix)]
#[tokio::test]
async fn store_detecta_cada_canal_con_su_version() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, dir.path());
    let mc = contenido(dir.path(), "Minecraft for Windows");
    let preview = contenido(dir.path(), "Minecraft Preview for Windows");
    // Without PowerShell, or without packages, it is not there.
    assert_eq!(windows_store::detect(&h).await, None);
    powershell(dir.path(), &[]);
    assert_eq!(windows_store::detect(&h).await, None);

    // Preview only: the Minecraft version is empty and the Preview one is not.
    powershell(
        dir.path(),
        &[(windows_store::PREVIEW_PACKAGE, "1.27.2.0", &preview)],
    );
    let d = windows_store::detect(&h).await.unwrap();
    assert_eq!(
        d.path,
        std::path::PathBuf::from(windows_store::PREVIEW_FAMILY)
    );
    assert_eq!(
        (d.version.as_deref(), d.preview_version.as_deref()),
        (None, Some("1.27.2.0"))
    );

    // Both: each with its version, as the package gives it.
    powershell(
        dir.path(),
        &[
            (windows_store::PACKAGE, "1.21.13004.0", &mc),
            (windows_store::PREVIEW_PACKAGE, "1.27.2.0", &preview),
        ],
    );
    let d = windows_store::detect(&h).await.unwrap();
    assert_eq!(
        (d.version.as_deref(), d.preview_version.as_deref(), d.via),
        (Some("1.21.13004.0"), Some("1.27.2.0"), Via::Store)
    );
    let s = engines_with(&h).await;
    assert!(s[0].available && s[0].detected.is_some());
    assert_eq!(s[0].version_warning, None);
}

#[cfg(unix)]
#[tokio::test]
async fn store_una_instalacion_rota_cuenta_como_no_instalada() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, dir.path());
    let preview = contenido(dir.path(), "Minecraft Preview for Windows");
    let quitada = dir.path().join("unidad-quitada/Content");
    // Without a folder, or with one that does not exist, the package is not installed.
    powershell(dir.path(), &[(windows_store::PACKAGE, "1.21.13004.0", "")]);
    assert_eq!(windows_store::detect(&h).await, None);
    powershell(
        dir.path(),
        &[(
            windows_store::PACKAGE,
            "1.21.13004.0",
            &quitada.to_string_lossy(),
        )],
    );
    assert_eq!(windows_store::detect(&h).await, None);
    let s = engines_with(&h).await;
    assert!(s[0].detected.is_none());
    let aviso = s[0].version_warning.as_deref().unwrap();
    assert!(
        aviso.contains("Reinstall it from the Microsoft Store"),
        "{aviso}"
    );

    // A broken channel does not cover for the healthy one: Preview stays ready.
    powershell(
        dir.path(),
        &[
            (windows_store::PACKAGE, "1.21.13004.0", ""),
            (windows_store::PREVIEW_PACKAGE, "1.27.2.0", &preview),
        ],
    );
    let d = windows_store::detect(&h).await.unwrap();
    assert_eq!(
        (d.version, d.preview_version.as_deref()),
        (None, Some("1.27.2.0"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn store_cada_instancia_pide_su_canal() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, dir.path());
    let mc = contenido(dir.path(), "Minecraft for Windows");
    let preview = contenido(dir.path(), "Minecraft Preview for Windows");
    let normal = instancia(EngineId::WindowsStore, LATEST);
    let beta = instancia(EngineId::WindowsStore, PREVIEW);

    // Minecraft only: the normal one works and the preview one points to the Preview listing.
    powershell(dir.path(), &[(windows_store::PACKAGE, "1.21.13004.0", &mc)]);
    assert!(windows_store::detect_for(&h, &normal).await.is_ok());
    let Err(Error::InvalidInput(msg)) = windows_store::detect_for(&h, &beta).await else {
        panic!("Preview no está instalado");
    };
    assert!(msg.contains("productid=9P5X4QVLC2XR"), "{msg}");

    // Preview only: the other way round, with the Minecraft listing.
    powershell(
        dir.path(),
        &[(windows_store::PREVIEW_PACKAGE, "1.27.2.0", &preview)],
    );
    assert!(windows_store::detect_for(&h, &beta).await.is_ok());
    let Err(Error::InvalidInput(msg)) = windows_store::detect_for(&h, &normal).await else {
        panic!("Minecraft no está instalado");
    };
    assert!(msg.contains("productid=9NBLGGH2JHXJ"), "{msg}");
    // What the app looks for to say it on the card.
    assert!(msg.contains(NOT_INSTALLED), "{msg}");

    // Neither: each instance with its listing. A preview with a broken package, the same.
    powershell(
        dir.path(),
        &[(windows_store::PREVIEW_PACKAGE, "1.27.2.0", "")],
    );
    let Err(Error::InvalidInput(msg)) = windows_store::detect_for(&h, &beta).await else {
        panic!("Preview está roto");
    };
    assert!(msg.contains("productid=9P5X4QVLC2XR"), "{msg}");
}

#[test]
fn store_abre_minecraft_o_su_appid() {
    let Launch::Handoff(Handoff::Uri(list)) =
        windows_store::launch(&instancia(EngineId::WindowsStore, LATEST))
    else {
        panic!("la Store es una entrega");
    };
    assert_eq!(
        list,
        [
            "minecraft:",
            "shell:AppsFolder\\Microsoft.MinecraftUWP_8wekyb3d8bbwe!Game"
        ]
    );
    let Launch::Handoff(Handoff::Uri(list)) =
        windows_store::launch(&instancia(EngineId::WindowsStore, PREVIEW))
    else {
        panic!("la Store es una entrega");
    };
    assert_eq!(list[0], "minecraft-preview:");
}

#[test]
fn store_mundos_en_appdata() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Windows, dir.path());
    let i = instancia(EngineId::WindowsStore, LATEST);
    assert_eq!(windows_store::worlds_dir(&h, &i), None, "solo si existe");
    let w = dir.path().join("appdata/Minecraft Bedrock");
    std::fs::create_dir_all(&w).unwrap();
    assert_eq!(windows_store::worlds_dir(&h, &i), Some(w));
    let p = instancia(EngineId::WindowsStore, PREVIEW);
    assert_eq!(windows_store::worlds_dir(&h, &p), None);
}

// --- BedrockOnLinux -----------------------------------------------------------------------

const BOL_VERSIONS: &str = include_str!("fixtures/bol-3.0.2-versions.txt");

/// A fake `bedrock-on-linux` 3.0.2 whose `instances close default` ends with `code`. It
/// records its arguments in `args.log`.
#[cfg(unix)]
fn bol_que_cierra(dir: &std::path::Path, code: i32) {
    fake(
        dir,
        bol::EXE,
        &format!(
            "echo \"$*\" >> '{}'\ncase \"$*\" in\n  --version) echo 'BedrockOnLinux 3.0.2';;\n  'instances close default') exit {code};;\n  *) exit 9;;\nesac",
            dir.join("args.log").display()
        ),
    );
}

/// The calls in `args.log`, without those that only detect the engine.
#[cfg(unix)]
fn llamadas(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("args.log"))
        .unwrap()
        .lines()
        .filter(|l| *l != "--version")
        .map(str::to_owned)
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn bol_cierra_solo_el_juego_de_su_perfil() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    bol_que_cierra(dir.path(), 0);
    let d = bol::detect(&h).await.unwrap();
    assert!(bol::close(&d).await);
    assert_eq!(llamadas(dir.path()), ["instances close default"]);
    // Before 3.0.0 there is no `instances` (argparse ends with 2).
    bol_que_cierra(dir.path(), 2);
    assert!(!bol::close(&d).await);

    // Flatpak: another sandbox does not see the game and would delete its record.
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    let abierto = dir.path().join("run");
    fake(
        dir.path(),
        "flatpak",
        &format!(
            "case \"$*\" in\n  'info {id}') printf 'ID: x\\nVersion: 3.0.2\\n';;\n  *) : > '{}';;\nesac",
            abierto.display(),
            id = bol::FLATPAK_ID
        ),
    );
    let d = bol::detect(&h).await.unwrap();
    assert_eq!(d.via, Via::Flatpak);
    assert!(!bol::close(&d).await);
    assert!(!abierto.exists(), "no abre otro sandbox");
}

/// Stopping a BedrockOnLinux game asks BoL and never kills `play`: while it is there, it is
/// `instance_running`. Always with the fake `Host`: the real `PATH` could close the game of
/// whoever runs the tests.
#[cfg(unix)]
#[tokio::test]
async fn parar_bol_nunca_mata_su_proceso() {
    use crate::sessions::tests::{juego_con, murio_por};
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let h = host(Os::Linux, dir.path());
    let id = core
        .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
        .await
        .unwrap()
        .id;
    let game_dir = core.instance_game_dir(&id).unwrap();
    // A game watched by this process, with nobody to remove it when it ends.
    let abrir = async |script: &str| {
        let play = juego_con(&game_dir, script);
        core.inner.games.lock().await.insert(
            7,
            crate::launch::GameInfo {
                game_id: 7,
                instance_id: id.clone(),
                pid: Some(play.0.id()),
                started_at: 0,
            },
        );
        play
    };
    let parar = async || {
        let e = core.stop_instance_on(&h, &id).await.unwrap_err();
        assert_eq!(e.kind(), "instance_running", "{e}");
        assert_eq!(
            llamadas(dir.path()).last().unwrap(),
            "instances close default"
        );
    };

    // BoL is closing it: `play` gets no signal (this one would die from the first).
    let mut play = abrir("echo listo; read _").await;
    bol_que_cierra(dir.path(), 0);
    parar().await;
    assert!(play.0.try_wait().unwrap().is_none(), "sigue abierto");
    // Shard did ask: when it ends later, it is not a crash.
    assert!(core.inner.stopped.lock().unwrap().contains(&7));

    // BoL could not: SIGTERM, also on a second try.
    bol_que_cierra(dir.path(), 2);
    parar().await;
    assert_eq!(murio_por(&mut play), Some(libc::SIGTERM));

    // And if it ignores it, it stays alive: never SIGKILL.
    let mut play = abrir("trap '' TERM; echo listo; read _").await;
    parar().await;
    assert!(play.0.try_wait().unwrap().is_none(), "sigue abierto");
}

#[test]
fn bol_lee_su_salida() {
    assert_eq!(
        bol::parse_version("BedrockOnLinux 3.0.2\n").as_deref(),
        Some("3.0.2")
    );
    assert_eq!(bol::parse_version("algo raro"), None);
    assert_eq!(
        bol::parse_flatpak_version("Ref: app/io.github…\nVersion: 3.0.2\nBranch: stable\n")
            .as_deref(),
        Some("3.0.2")
    );
    let list = bol::parse_versions(BOL_VERSIONS);
    let ids: Vec<_> = list.iter().map(|b| (b.id.as_str(), b.channel)).collect();
    assert_eq!(ids.len(), 9, "solo release y preview: {ids:?}");
    assert_eq!(ids[0], ("1.26.71.1", Channel::Release));
    assert_eq!(ids[5], ("1.27.0.22", Channel::Preview));
    assert!(list.iter().all(|b| !b.installed));
    let marcada = bol::parse_versions(
        "Minecraft for Windows  (--mc release)\n    1.26.71.1     installed, from the Microsoft Store, not in the index yet\n",
    );
    assert!(marcada[0].installed);
}

#[test]
fn bol_sumas() {
    let sums = "807f5b2aba78915bd6a8fd17f6c91f7ed3ac63e8702403af6b4b4cd03e574d4b  BedrockOnLinux-3.0.2-x86_64.AppImage\n\
                58b403eeb84161a987acfd6026f9984859d90b45e5fa134f20f10bee3c91d96c  BedrockOnLinux-3.0.2-x86_64.AppImage.zsync\n";
    assert_eq!(
        bol::sum_of(sums, "BedrockOnLinux-3.0.2-x86_64.AppImage").as_deref(),
        Some("807f5b2aba78915bd6a8fd17f6c91f7ed3ac63e8702403af6b4b4cd03e574d4b")
    );
    assert_eq!(bol::sum_of(sums, "otro.AppImage"), None);
    assert_eq!(
        bol::sum_of(
            "xyz  BedrockOnLinux-3.0.2-x86_64.AppImage",
            "BedrockOnLinux-3.0.2-x86_64.AppImage"
        ),
        None
    );
}

/// A BoL line as `play` prints it on a pipe (`bol/log.py`): the label padded to 5, two spaces
/// and the message.
fn bol_linea(label: &str, msg: &str) -> String {
    format!("{label:<5}  {msg}")
}

/// The same line as BoL colours it on a terminal.
fn bol_linea_color(label: &str, msg: &str) -> String {
    format!("\x1b[38;5;179m{label:<5}\x1b[0m  \x1b[38;5;179m{msg}\x1b[0m")
}

/// The sign-in lines of BoL 3.0.2 and 3.0.3, copied from `bol/cli.py` and `bol/launch.py`.
#[test]
fn bol_lee_la_sesion_de_xbox() {
    use bol::AccountLine::{SignedOut, Started};
    let fuera = [
        (
            "warn",
            "Signed out by this update: Xbox Live now signs in another way, so the account an earlier version linked has to sign in once more. Until then: no Realms, no servers, no friends, no Marketplace and none of the skin packs the account owns.",
        ),
        (
            "warn",
            "Signed out by this update: Xbox Live now signs in another way, so the account an earlier version linked has to sign in once more.",
        ),
        (
            "warn",
            "Not signed in for online play: no Realms, no servers, no friends, no Marketplace and none of the skin packs the account owns.",
        ),
        ("warn", "Not signed in: the game cannot reach Xbox Live."),
        ("info", "Sign in with:  bedrock-on-linux login"),
        (
            "warn",
            "The Microsoft account an earlier version of the launcher linked has to sign in again, because Xbox Live now signs in another way, so Minecraft starts in offline mode \u{2014} single-player worlds and LAN play work, while Realms, servers, the Marketplace, the skin packs the account owns and Xbox friends stay unavailable until Xbox Live sign-in succeeds. Use 'Sign in' to link it again.",
        ),
        (
            "warn",
            "No Microsoft account is linked, so Minecraft starts in offline mode \u{2014} single-player worlds and LAN play work. Use 'Sign in' to add one.",
        ),
    ];
    let dentro = [
        ("info", "Starting Minecraft \u{2026}"),
        (
            "info",
            "Starting Minecraft \u{2026} your account is already linked; join your server from the Servers tab.",
        ),
    ];
    let nada = [
        // The download account, not Xbox Live.
        ("info", "Sign in with:  bedrock-on-linux store-login"),
        // 3.0.3: the person turned Xbox Live off.
        (
            "info",
            "Xbox Live sign-in is turned off in Settings \u{25b8} Accounts, so Minecraft starts signed out: single-player worlds and LAN play work.",
        ),
        (
            "info",
            "Minecraft Education signs in with your school or work account in a window of its own once it starts; the Xbox account linked here is not used for it.",
        ),
        // Linked, but the session failed: `login` does not fix it.
        (
            "warn",
            "Could not prepare a complete Xbox Live multiplayer session, so Minecraft starts in offline mode.",
        ),
        (
            "warn",
            "Microsoft refused the Xbox Live session saved on this computer: invalid_grant",
        ),
        ("ok", "A Microsoft account is already linked."),
        // The diagnosis after a failed session.
        (
            "warn",
            "  \u{2022} No Microsoft account linked \u{2014} the game runs, but in offline mode.",
        ),
        // Other games of the same launcher, and a UWP build: they say nothing about Bedrock's
        // account.
        ("info", "Starting Minecraft Education \u{2026}"),
        ("info", "Starting Minecraft Dungeons \u{2026}"),
        (
            "info",
            "Starting Minecraft for Windows 1.16.40 on wine-uwp \u{2026}",
        ),
        (
            "info",
            "Downloading the Minecraft downloader (one-time) \u{2026}",
        ),
    ];
    for (label, msg) in fuera {
        for l in [bol_linea(label, msg), bol_linea_color(label, msg)] {
            assert_eq!(bol::account_line(&l), Some(SignedOut), "{l}");
        }
    }
    for (label, msg) in dentro {
        for l in [bol_linea(label, msg), bol_linea_color(label, msg)] {
            assert_eq!(bol::account_line(&l), Some(Started), "{l}");
        }
    }
    for (label, msg) in nada {
        for l in [bol_linea(label, msg), bol_linea_color(label, msg)] {
            assert_eq!(bol::account_line(&l), None, "{l}");
        }
    }
    // A line that only mentions a phrase further in does not count, nor one of Java's.
    for l in [
        "info   Run: Sign in with:  bedrock-on-linux login",
        "[12:00:00] [Render thread/INFO]: Starting Minecraft \u{2026}",
        "",
    ] {
        assert_eq!(bol::account_line(l), None, "{l}");
    }
}

/// A fake `bedrock-on-linux` that answers like 3.0.2 and records its arguments.
#[cfg(unix)]
fn bol_falso(dir: &std::path::Path, name: &str) {
    let fixture = dir.join("versions.txt");
    std::fs::write(&fixture, BOL_VERSIONS).unwrap();
    let log = dir.join("args.log");
    fake(
        dir,
        name,
        &format!(
            "echo \"$*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'BedrockOnLinux 3.0.2';;\n  versions) cat '{}';;\nesac",
            log.display(),
            fixture.display()
        ),
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bol_en_el_path_con_versiones_y_lanzamiento() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    assert_eq!(bol::detect(&h).await, None);
    bol_falso(dir.path(), bol::EXE);
    let d = bol::detect(&h).await.unwrap();
    assert_eq!((d.via, d.version.as_deref()), (Via::Path, Some("3.0.2")));
    assert_eq!(bol::versions(&h, &d).await.unwrap().len(), 9);

    let args = |l: &Launch| match l {
        Launch::Process { args, setup, .. } => {
            (args.join(" "), setup.as_ref().map(|s| s.join(" ")))
        }
        Launch::Handoff(_) => panic!("BoL es un proceso propio"),
    };
    let i = |mc| instancia(EngineId::BedrockOnLinux, mc);
    let l = host::launch(EngineId::BedrockOnLinux, &h, &d, &i(LATEST))
        .await
        .unwrap();
    assert_eq!(args(&l), ("play".into(), None));
    let l = host::launch(EngineId::BedrockOnLinux, &h, &d, &i(PREVIEW))
        .await
        .unwrap();
    assert_eq!(args(&l).1.as_deref(), Some("setup --mc preview"));
    let l = host::launch(EngineId::BedrockOnLinux, &h, &d, &i("1.27.0.20"))
        .await
        .unwrap();
    assert_eq!(
        args(&l).1.as_deref(),
        Some("setup --mc preview --version 1.27.0.20"),
        "el canal sale de la lista"
    );
    let l = host::launch(EngineId::BedrockOnLinux, &h, &d, &i("1.26.70.3"))
        .await
        .unwrap();
    assert_eq!(
        args(&l).1.as_deref(),
        Some("setup --mc release --version 1.26.70.3")
    );
    // The worlds folder follows the same channel: Preview keeps its own.
    let roaming = dir.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming",
    );
    for (mc, folder) in [
        (LATEST, "Minecraft Bedrock"),
        ("1.26.70.3", "Minecraft Bedrock"),
        (PREVIEW, "Minecraft Bedrock Preview"),
        ("1.27.0.20", "Minecraft Bedrock Preview"),
    ] {
        let w = roaming.join(folder);
        std::fs::create_dir_all(&w).unwrap();
        assert_eq!(bol::worlds_dir(&h, Some(&d), &i(mc)).await, Some(w), "{mc}");
    }
    // Never anything about injection or mods.
    let log = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
    assert!(
        !log.contains("inject") && !log.contains("betterrtx"),
        "{log}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bol_como_flatpak() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    fake(
        dir.path(),
        "flatpak",
        &format!(
            "case \"$*\" in\n  'info {}') printf 'ID: x\\nVersion: 3.0.2\\n';;\n  *) exit 1;;\nesac",
            bol::FLATPAK_ID
        ),
    );
    let d = bol::detect(&h).await.unwrap();
    assert_eq!((d.via, d.version.as_deref()), (Via::Flatpak, Some("3.0.2")));
    let Launch::Process { program, args, .. } = host::launch(
        EngineId::BedrockOnLinux,
        &h,
        &d,
        &instancia(EngineId::BedrockOnLinux, LATEST),
    )
    .await
    .unwrap() else {
        panic!()
    };
    assert!(program.ends_with("flatpak"));
    assert_eq!(args, ["run", bol::FLATPAK_ID, "play"]);
    // Its worlds go in ~/.var/app.
    let w = dir.path().join(format!(
        "home/.var/app/{}/data/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock",
        bol::FLATPAK_ID
    ));
    let i = instancia(EngineId::BedrockOnLinux, LATEST);
    assert_eq!(
        bol::worlds_dir(&h, Some(&d), &i).await,
        None,
        "solo si existe"
    );
    std::fs::create_dir_all(&w).unwrap();
    assert_eq!(bol::worlds_dir(&h, Some(&d), &i).await, Some(w));
}

/// BoL moves its data (worlds too) in Settings > Advanced > Storage and writes where it went in
/// `install_location`, in its settings folder.
#[cfg(unix)]
#[tokio::test]
async fn bol_with_its_data_moved_to_another_disk() {
    let dir = tempfile::tempdir().unwrap();
    let default = host(Os::Linux, dir.path());
    let own_config = Host {
        xdg_config_home: Some(dir.path().join("config")),
        ..default.clone()
    };
    let flatpak = format!("home/.var/app/{}/config", bol::FLATPAK_ID);
    for (name, via, h, config) in [
        ("path", Via::Path, &default, "home/.config"),
        ("xdg", Via::Path, &own_config, "config"),
        ("flatpak", Via::Flatpak, &own_config, flatpak.as_str()),
    ] {
        let moved = dir.path().join("other-disk").join(name);
        let worlds =
            moved.join("compatdata/pfx/drive_c/users/steamuser/AppData/Roaming/Minecraft Bedrock");
        std::fs::create_dir_all(&worlds).unwrap();
        let config = dir.path().join(config).join("bedrock-on-linux");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(
            config.join("install_location"),
            format!("{}\n", moved.display()),
        )
        .unwrap();
        let d = Detected {
            path: bol::EXE.into(),
            version: Some("3.0.3".into()),
            via,
            preview_version: None,
        };
        let i = instancia(EngineId::BedrockOnLinux, LATEST);
        assert_eq!(
            bol::worlds_dir(h, Some(&d), &i).await,
            Some(worlds),
            "{name}"
        );
    }
}

/// A fake `bedrock-on-linux` of version `version` whose `login` does `login` (shell builtins
/// only). It records its arguments in `args.log`.
#[cfg(unix)]
fn bol_login_falso(dir: &std::path::Path, version: &str, login: &str) {
    let log = dir.join("args.log");
    fake(
        dir,
        bol::EXE,
        &format!(
            "echo \"$*\" >> '{}'\ncase \"$1\" in\n  --version) echo 'BedrockOnLinux {version}';;\n  login)\n{login}\n;;\nesac",
            log.display()
        ),
    );
}

/// BoL's message comes on stdout while something else prints on stderr: in whatever order the
/// lines arrive, the whole message is kept and nothing from the other pipe gets in.
#[test]
fn bol_login_no_mezcla_stdout_con_stderr() {
    let (causa, remedio) = (
        "error  Microsoft stopped this sign-in.",
        "Sign in once at the site.",
    );
    for ajena in ["warn   a line with its own label", "a line without a label"] {
        for donde in 0..3 {
            let mut lineas = vec![(causa, true), (remedio, true)];
            lineas.insert(donde, (ajena, false));
            let mut out = bol::LoginOutput::default();
            for (l, stdout) in &lineas {
                out.push(l, *stdout);
            }
            assert_eq!(
                out.last_error.as_deref(),
                Some("Microsoft stopped this sign-in. Sign in once at the site."),
                "{lineas:?}"
            );
        }
    }
}

/// `login` with the real 3.0.2 lines (`bol/cli.py`, `bol/auth.py`), through the `PATH` and
/// through Flatpak. Every program here is a fake script: nothing signs in.
#[cfg(unix)]
#[tokio::test]
async fn bol_login_por_path_y_flatpak() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    let login = async |h: &Host| {
        let d = bol::detect(h).await.unwrap();
        let mut lineas = Vec::new();
        let r = bol::login(h, &d, |l| lineas.push(l.to_owned())).await;
        (r, lineas)
    };

    // Already linked: no window, exit 0.
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "echo 'ok     A Microsoft account is already linked.'",
    );
    let (r, lineas) = login(&h).await;
    assert!(r.unwrap(), "ya estaba vinculada");
    assert_eq!(lineas, ["ok     A Microsoft account is already linked."]);
    let log = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
    assert_eq!(
        log.lines()
            .filter(|l| *l != "--version")
            .collect::<Vec<_>>(),
        ["login"]
    );

    // Linked now: the lines arrive as BoL prints them.
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "echo 'info   Sign in to your Microsoft account for Xbox Live \u{2026}'\necho 'ok     Microsoft account linked (Xbox Live)'",
    );
    let (r, lineas) = login(&h).await;
    assert!(!r.unwrap());
    assert_eq!(lineas.len(), 2, "{lineas:?}");

    // stderr too, while BoL is still running: this one only goes on once its stderr line
    // has reached `on_line` (or fails after ~10 s).
    let go = dir.path().join("go");
    bol_login_falso(
        dir.path(),
        "3.0.2",
        &format!(
            "echo 'warn   downloading the sign-in helper' >&2\ni=0\nwhile [ ! -e '{go}' ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done\n[ -e '{go}' ] || exit 4\necho 'ok     Microsoft account linked (Xbox Live)'",
            go = go.display()
        ),
    );
    let d = bol::detect(&h).await.unwrap();
    let mut lineas = Vec::new();
    let r = bol::login(&h, &d, |l| {
        if l.contains("helper") {
            std::fs::write(&go, b"").unwrap();
        }
        lineas.push(l.to_owned());
    })
    .await;
    assert!(!r.unwrap(), "{lineas:?}");
    assert_eq!(
        lineas,
        [
            "warn   downloading the sign-in helper",
            "ok     Microsoft account linked (Xbox Live)"
        ]
    );

    // The person closed the window: exit 1 with BoL's reason, without its "Click 'Sign in'".
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "echo 'info   Sign in to your Microsoft account for Xbox Live \u{2026}'\necho \"error  The Microsoft sign-in window was closed before sign-in finished. Click 'Sign in' to try again.\"\nexit 1",
    );
    let err = login(&h).await.0.unwrap_err();
    assert_eq!(err.kind(), "auth_unexpected", "{err}");
    let msg = err.to_string();
    assert!(msg.contains("window was closed"), "{msg}");
    assert!(!msg.contains("Click"), "{msg}");
    assert!(
        msg.contains(&format!(
            "{}{}",
            bol::LOGIN_FAILED,
            bol::LOGIN_WINDOW_CLOSED
        )),
        "the app recognises the cancel: {msg}"
    );

    // `die(…)` prints a message of several paragraphs at once and only its first line has
    // the label (auth.py: `_format_login_failure`, `ACCOUNT_SITE_MESSAGE`): the cause and
    // the remedy are in the next ones.
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "printf 'error  Microsoft sign-in did not complete\n\nwebview: EGL could not start\n\nLog file: /x/xbl-login.log\n'\nexit 1",
    );
    let msg = login(&h).await.0.unwrap_err().to_string();
    assert!(
        msg.contains("did not complete webview: EGL could not start Log file: /x/xbl-login.log"),
        "{msg}"
    );
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "printf 'error  Microsoft stopped this sign-in on a page of its account site.\n\nSign in once at https://account.microsoft.com in your web browser, then click Sign in here again.\n'\necho 'warn   a later line with its own label' >&2\nexit 1",
    );
    let msg = login(&h).await.0.unwrap_err().to_string();
    assert!(msg.contains("account.microsoft.com"), "{msg}");
    assert!(!msg.contains("later line"), "{msg}");

    // A Python traceback (stderr, no label) is the reason when there is no `error` line.
    bol_login_falso(
        dir.path(),
        "3.0.2",
        "echo 'Traceback (most recent call last):' >&2\necho 'OSError: [Errno 28] No space left on device' >&2\nexit 1",
    );
    let (r, lineas) = login(&h).await;
    assert!(
        r.unwrap_err().to_string().contains("No space left"),
        "{lineas:?}"
    );
    // Nothing printed: the exit code.
    bol_login_falso(dir.path(), "3.0.2", "exit 3");
    let err = login(&h).await.0.unwrap_err();
    assert!(err.to_string().contains("exit code 3"), "{err}");
    assert!(
        !err.to_string().contains(bol::LOGIN_FAILED),
        "Shard's words are not quoted as BoL's: {err}"
    );

    // Before 3.0.0 `login` showed a device code on the terminal: it is not run.
    std::fs::write(dir.path().join("args.log"), "").unwrap();
    bol_login_falso(dir.path(), "2.3.1", "exit 0");
    let err = login(&h).await.0.unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err}");
    assert!(err.to_string().contains(bol::LOGIN_TOO_OLD), "{err}");
    let log = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
    assert!(!log.contains("login"), "{log}");

    // Flatpak: `flatpak run <id> login`.
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    let log = dir.path().join("args.log");
    fake(
        dir.path(),
        "flatpak",
        &format!(
            "echo \"$*\" >> '{}'\ncase \"$*\" in\n  'info {id}') printf 'ID: x\\nVersion: 3.0.2\\n';;\n  'run {id} login') echo 'ok     A Microsoft account is already linked.';;\n  *) exit 1;;\nesac",
            log.display(),
            id = bol::FLATPAK_ID
        ),
    );
    assert!(login(&h).await.0.unwrap());
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(
        log.lines()
            .any(|l| l == format!("run {} login", bol::FLATPAK_ID)),
        "{log}"
    );
}

/// The marker of the last `play` and what `bedrock engines` says with it.
#[cfg(unix)]
#[tokio::test]
async fn bol_marca_y_estado_del_motor() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    assert!(!bol::sign_in_needed(&h.data));
    // Removing it when it is not there, before `bedrock/` exists, is fine.
    bol::set_sign_in_needed(&h.data, false).await.unwrap();
    bol::set_sign_in_needed(&h.data, true).await.unwrap();
    assert!(bol::sign_in_needed(&h.data));
    let de = |list: &[EngineStatus], e| list.iter().find(|s| s.id == e).unwrap().sign_in_needed;
    // Without the engine there is nothing to sign in: no field for anyone.
    let list = engines_with(&h).await;
    assert!(list.iter().all(|s| s.sign_in_needed.is_none()));
    bol_falso(dir.path(), bol::EXE);
    let list = engines_with(&h).await;
    assert_eq!(de(&list, EngineId::BedrockOnLinux), Some(true));
    for e in [
        EngineId::WindowsStore,
        EngineId::Blockintosh,
        EngineId::Mcpelauncher,
    ] {
        assert_eq!(de(&list, e), None, "{e}");
    }
    let json = serde_json::to_value(&list).unwrap();
    assert_eq!(json[1]["sign_in_needed"], true);
    assert!(json[0].get("sign_in_needed").is_none(), "{}", json[0]);
    bol::set_sign_in_needed(&h.data, false).await.unwrap();
    assert!(!bol::sign_in_needed(&h.data));
    let list = engines_with(&h).await;
    assert_eq!(de(&list, EngineId::BedrockOnLinux), Some(false));
}

/// GitHub release served by wiremock, with `appimage` as the AppImage.
#[cfg(target_os = "linux")]
async fn release_falsa(appimage: &[u8], sums_ok: bool) -> wiremock::MockServer {
    use sha2::Digest;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let base = server.uri();
    let name = "BedrockOnLinux-3.0.2-x86_64.AppImage";
    let sum = if sums_ok {
        hex::encode(sha2::Sha256::digest(appimage))
    } else {
        "0".repeat(64)
    };
    Mock::given(method("GET"))
        .and(path("/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tag_name": "v3.0.2",
            "assets": [
                {"name": name, "browser_download_url": format!("{base}/app"), "size": appimage.len()},
                {"name": "BedrockOnLinux-3.0.2-SHA256SUMS", "browser_download_url": format!("{base}/sums"), "size": 1},
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/sums"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!("{sum}  {name}\n")))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/app"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(appimage.to_vec()))
        .mount(&server)
        .await;
    server
}

/// Installs a fake AppImage with the good checksum, and launches it: `play` as its own
/// process.
/// Linux only: on macOS BedrockOnLinux is not installed (`invalid_input`).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn bol_se_instala_comprobado_y_se_lanza() {
    let dir = tempfile::tempdir().unwrap();
    // Without a real BedrockOnLinux on the test machine (it would find it first).
    if host::Host::current(dir.path().into())
        .which(bol::EXE)
        .is_some()
    {
        return;
    }
    let core = crate::testutil::core_un_intento(dir.path(), false).await;
    let log = dir.path().join("args.log");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$1\" in --version) echo 'BedrockOnLinux 3.0.2';; esac\n",
        log.display()
    );

    // Tampered checksum: nothing is installed.
    let mala = release_falsa(script.as_bytes(), false).await;
    let err = core
        .install_bedrock_engine_from(
            EngineId::BedrockOnLinux,
            Some(&format!("{}/latest", mala.uri())),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "hash_mismatch", "{err}");
    assert!(!core.bedrock_dir().join(bol::APPIMAGE).exists());

    let buena = release_falsa(script.as_bytes(), true).await;
    let d = core
        .install_bedrock_engine_from(
            EngineId::BedrockOnLinux,
            Some(&format!("{}/latest", buena.uri())),
        )
        .await
        .unwrap();
    assert_eq!(
        (d.via, d.version.as_deref()),
        (Via::AppImage, Some("3.0.2"))
    );

    let i = core
        .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
        .await
        .unwrap();
    let mut events = core.subscribe();
    let info = core.launch(&i.id, Default::default()).await.unwrap();
    assert!(info.pid.is_some(), "proceso propio");
    loop {
        if let crate::events::Event::GameExited { game_id, code, .. } = events.recv().await.unwrap()
            && game_id == info.game_id
        {
            assert_eq!(code, Some(0));
            break;
        }
    }
    let texto = std::fs::read_to_string(&log).unwrap();
    assert!(texto.lines().any(|l| l == "play"), "{texto}");

    // With a build: `--print` does not run `setup` (it may download the game); launching does,
    // before `play`.
    let b = core
        .create_bedrock_instance("Build", EngineId::BedrockOnLinux, Some("1.26.70.3"))
        .await
        .unwrap();
    std::fs::write(&log, "").unwrap();
    let (_, cmd) = core
        .prepare_launch(&b.id, &Default::default())
        .await
        .unwrap();
    assert_eq!(
        cmd.setup.as_ref().map(|s| s.join(" ")).as_deref(),
        Some("setup --mc release --version 1.26.70.3")
    );
    let texto = std::fs::read_to_string(&log).unwrap();
    assert!(!texto.contains("setup"), "{texto}");
    let info = core.launch(&b.id, Default::default()).await.unwrap();
    loop {
        if let crate::events::Event::GameExited { game_id, .. } = events.recv().await.unwrap()
            && game_id == info.game_id
        {
            break;
        }
    }
    let texto = std::fs::read_to_string(&log).unwrap();
    let orden: Vec<&str> = texto
        .lines()
        .filter(|l| l.starts_with("setup") || *l == "play")
        .collect();
    assert_eq!(orden, ["setup --mc release --version 1.26.70.3", "play"]);
}

/// An install that was cut could leave the AppImage empty, or without its permission to run. It
/// cannot be opened, so it is not installed: the dialog only offers «Instalar» for one that is not.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_appimage_left_by_a_cut_install_is_not_installed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    let appimage = h.data.join(bol::APPIMAGE);
    let set_mode =
        |mode| std::fs::set_permissions(&appimage, std::fs::Permissions::from_mode(mode)).unwrap();
    // One that runs but does not answer (no FUSE, a slow disk) is still there.
    appimage_falsa(&appimage, "#!/bin/sh\nexit 1\n");
    assert!(bol::detect(&h).await.is_some());

    set_mode(0o644);
    assert_eq!(bol::detect(&h).await, None);

    set_mode(0o755);
    std::fs::write(&appimage, b"").unwrap();
    assert_eq!(bol::detect(&h).await, None);
}

/// Writes Shard's AppImage as a fake script and waits until it can be run (see [`fake`]).
#[cfg(target_os = "linux")]
fn appimage_falsa(path: &std::path::Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, script).unwrap();
    bol::make_executable(path).unwrap();
    for _ in 0..100 {
        match std::process::Command::new(path)
            .env("SHARD_FAKE_PROBE", "1")
            .status()
        {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(10))
            }
            r => {
                r.unwrap();
                return;
            }
        }
    }
    panic!("{} sigue ocupado", path.display());
}

/// The `BedrockSignIn` events of a game, until it closes.
#[cfg(target_os = "linux")]
async fn avisos_de_xbox(
    events: &mut tokio::sync::broadcast::Receiver<crate::events::Event>,
    game: u64,
) -> Vec<bool> {
    use crate::events::Event;
    let mut vistos = Vec::new();
    loop {
        match events.recv().await.unwrap() {
            Event::BedrockSignIn {
                game_id, needed, ..
            } if game_id == game => vistos.push(needed),
            Event::GameExited { game_id, .. } if game_id == game => return vistos,
            _ => {}
        }
    }
}

/// BoL 3.0.2 signed the account out: the launch says so once, the engine status too, and
/// `login` clears it. A sign-in made in BoL's own window clears it at the next `play`.
/// Everything is a fake AppImage: no real BoL, no Microsoft window.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn bol_sin_sesion_de_xbox_avisa_y_login_lo_quita() {
    let dir = tempfile::tempdir().unwrap();
    // A real BedrockOnLinux (PATH or Flatpak) would be found before the fake one, and its
    // `login` opens the Microsoft window: then this test does not run.
    if bol::detect(&host::Host::current(dir.path().join("sin-datos")))
        .await
        .is_some()
    {
        return;
    }
    let core = crate::testutil::core_un_intento(dir.path(), false).await;
    let appimage = core.bedrock_dir().join(bol::APPIMAGE);
    let linked = dir.path().join("linked");
    let script = format!(
        r#"#!/bin/sh
[ -n "$SHARD_FAKE_PROBE" ] && exit 0
case "$1" in
  --version) echo 'BedrockOnLinux 3.0.2';;
  play)
    if [ -f '{linked}' ]; then
      echo 'info   Starting Minecraft … your account is already linked; join your server from the Servers tab.'
    else
      echo 'warn   Signed out by this update: Xbox Live now signs in another way, so the account an earlier version linked has to sign in once more.'
      echo 'info   Sign in with:  bedrock-on-linux login'
      echo "warn   The Microsoft account an earlier version of the launcher linked has to sign in again. Use 'Sign in' to link it again."
      echo 'info   Starting Minecraft …'
    fi;;
  login) : > '{linked}'; echo 'ok     Microsoft account linked (Xbox Live)';;
  *) exit 2;;
esac
"#,
        linked = linked.display()
    );
    appimage_falsa(&appimage, &script);
    let d = bol::detect(&core.bedrock_host()).await.unwrap();
    assert_eq!(
        (d.via, &d.path),
        (Via::AppImage, &appimage),
        "solo la falsa"
    );

    let i = core
        .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
        .await
        .unwrap();
    assert!(!core.bedrock_sign_in_needed(&i).await);
    let mut events = core.subscribe();
    let info = core.launch(&i.id, Default::default()).await.unwrap();
    assert_eq!(avisos_de_xbox(&mut events, info.game_id).await, [true]);
    assert!(core.bedrock_sign_in_needed(&i).await);
    assert_eq!(
        super::status(EngineId::BedrockOnLinux, &core.bedrock_host())
            .await
            .sign_in_needed,
        Some(true)
    );

    let mut lineas = Vec::new();
    let r = core
        .bedrock_login(|l| lineas.push(l.to_owned()))
        .await
        .unwrap();
    assert_eq!(
        (r.engine, r.already_linked),
        (EngineId::BedrockOnLinux, false)
    );
    assert_eq!(lineas, ["ok     Microsoft account linked (Xbox Live)"]);
    assert!(linked.exists());
    assert!(!core.bedrock_sign_in_needed(&i).await);

    // Signed in from BoL's own window: Shard's marker is stale until the next `play`.
    bol::set_sign_in_needed(&core.bedrock_dir(), true)
        .await
        .unwrap();
    let info = core.launch(&i.id, Default::default()).await.unwrap();
    assert_eq!(avisos_de_xbox(&mut events, info.game_id).await, [false]);
    assert!(!bol::sign_in_needed(&core.bedrock_dir()));

    // BoL went away with the marker still there: the button cannot work and nothing else
    // would clear it, so `login` removes it with its `invalid_input`.
    bol::set_sign_in_needed(&core.bedrock_dir(), true)
        .await
        .unwrap();
    std::fs::remove_file(&appimage).unwrap();
    let err = core.bedrock_login(|_| {}).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "{err}");
    assert!(err.to_string().contains("not installed"), "{err}");
    assert!(!err.to_string().contains(bol::LOGIN_TOO_OLD), "{err}");
    assert!(!core.bedrock_sign_in_needed(&i).await);
}

/// With `--offline` nothing runs, also without the engine.
#[tokio::test]
async fn bol_login_sin_red_no_corre() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let err = core.bedrock_login(|_| {}).await.unwrap_err();
    assert_eq!(err.kind(), "offline", "{err}");
}

// --- Blockintosh --------------------------------------------------------------------------

const APPCAST: &str = include_str!("fixtures/blockintosh-appcast.xml");

/// The feed says that Blockintosh needs macOS 15: on an older one it cannot open, so its zip
/// (186 to 900 MB) is not even asked for.
#[cfg(unix)]
#[tokio::test]
async fn blockintosh_is_not_downloaded_on_a_macos_that_cannot_open_it() {
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let server = MockServer::start().await;
    let feed = APPCAST.replace("https://github.com", &server.uri());
    Mock::given(method("GET"))
        .and(path("/appcast.xml"))
        .respond_with(ResponseTemplate::new(200).set_body_string(feed))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex(r"\.zip$"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"not the real zip".to_vec()))
        .mount(&server)
        .await;
    let url = format!("{}/appcast.xml", server.uri());
    // The last one: `sw_vers` does not answer, and Shard does not get in the way.
    for (sw_vers, zips) in [("echo 14.6", 0), ("echo 15.1", 1), ("exit 1", 1)] {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core_un_intento(dir.path(), false).await;
        let mac = host(Os::Mac, dir.path());
        fake(dir.path(), "sw_vers", sw_vers);
        let before = server.received_requests().await.unwrap().len();
        let err = core.install_blockintosh(&mac, &url).await.unwrap_err();
        let all = server.received_requests().await.unwrap();
        let asked = all[before..]
            .iter()
            .filter(|r| r.url.path().ends_with(".zip"))
            .count();
        assert_eq!(asked, zips, "{sw_vers}: {err}");
        let too_old = err.to_string().contains("needs macOS 15.0 or later");
        assert_eq!(too_old, zips == 0, "{sw_vers}: {err}");
    }
}

#[test]
fn blockintosh_lee_el_appcast() {
    let item = blockintosh::newest(APPCAST, None).unwrap();
    assert_eq!((item.version.as_str(), item.build), ("0.7.1", 85));
    assert_eq!(
        item.url,
        "https://github.com/multision/blockintosh-releases/releases/download/v0.7.1-beta.85/Blockintosh-0.7.1-build85.zip",
        "el zip entero, no un delta"
    );
    assert_eq!(item.length, 914_248_642);
    assert!(item.signature.starts_with("Fk5WvIjw"));
    assert_eq!(blockintosh::newest("<rss></rss>", None), None);

    // Build 84 for an older macOS: that one gets it, and the others the newest.
    let (new, old) = APPCAST.split_once("</item>").unwrap();
    let feed = format!("{new}</item>{}", old.replace(">15.0<", ">14.0<"));
    let build = |macos| {
        let macos = crate::doctor::version::Version::parse(macos);
        blockintosh::newest(&feed, macos.as_ref()).map(|i| i.build)
    };
    assert_eq!(build("13.7.8"), None);
    assert_eq!(build("14.6"), Some(84));
    assert_eq!(build("15"), Some(85));
    assert_eq!(build("26.1"), Some(85));
}

#[test]
fn blockintosh_firma_ed25519() {
    use base64::Engine as _;
    use ring::signature::KeyPair as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let rng = ring::rand::SystemRandom::new();
    let par = |_: ()| {
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap()
    };
    let (clave, otra) = (par(()), par(()));
    let zip = b"PK\x03\x04 un zip de mentira";
    let firma = b64.encode(clave.sign(zip));
    let publica = b64.encode(clave.public_key().as_ref());
    blockintosh::verify(zip, &firma, &publica).unwrap();
    // Tampered, with another key or with garbage: invalid signature.
    let mut alterado = zip.to_vec();
    alterado[5] ^= 1;
    let malas = [
        blockintosh::verify(&alterado, &firma, &publica),
        blockintosh::verify(zip, &firma, &b64.encode(otra.public_key().as_ref())),
        blockintosh::verify(zip, "no es base64", &publica),
    ];
    for r in malas {
        assert_eq!(r.unwrap_err().kind(), "signature_invalid");
    }
    // The published key reads fine.
    assert_eq!(b64.decode(blockintosh::PUBLIC_KEY).unwrap().len(), 32);
}

/// The real zip of a release with the signature from its appcast (whoever runs it downloads
/// it):
/// `BLOCKINTOSH_ZIP=… BLOCKINTOSH_SIG=… cargo test -p lcore blockintosh_firma_real -- --ignored`.
#[test]
#[ignore]
fn blockintosh_firma_real() {
    let zip = std::fs::read(std::env::var("BLOCKINTOSH_ZIP").unwrap()).unwrap();
    let sig = std::env::var("BLOCKINTOSH_SIG").unwrap();
    blockintosh::verify(&zip, &sig, blockintosh::PUBLIC_KEY).unwrap();
    let mut mal = zip;
    let n = mal.len() / 2;
    mal[n] ^= 1;
    assert!(blockintosh::verify(&mal, &sig, blockintosh::PUBLIC_KEY).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn blockintosh_detecta_la_app_y_su_version() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Mac, dir.path());
    assert_eq!(blockintosh::detect(&h).await, None);
    let app = dir.path().join("Applications").join(blockintosh::APP);
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
    // Without `plutil`, it shows up without a version.
    let d = blockintosh::detect(&h).await.unwrap();
    assert_eq!(
        (d.path.clone(), d.version.clone(), d.via),
        (app.clone(), None, Via::App)
    );
    fake(
        dir.path(),
        "plutil",
        "case \"$*\" in *CFBundleShortVersionString*) echo 0.7.1;; *) exit 1;; esac",
    );
    let d = blockintosh::detect(&h).await.unwrap();
    assert_eq!(d.version.as_deref(), Some("0.7.1"));
    // Also outside /Applications, through Spotlight.
    std::fs::remove_dir_all(&app).unwrap();
    let otra = dir.path().join("Descargas").join(blockintosh::APP);
    std::fs::create_dir_all(otra.join("Contents")).unwrap();
    std::fs::write(otra.join("Contents/Info.plist"), "<plist/>").unwrap();
    fake(dir.path(), "mdfind", &format!("echo '{}'", otra.display()));
    assert_eq!(blockintosh::detect(&h).await.unwrap().path, otra);

    let s = engines_with(&h).await;
    let bk = s.iter().find(|e| e.id == EngineId::Blockintosh).unwrap();
    assert!(bk.available && bk.detected.is_some() && bk.version_warning.is_none());
    let l = host::launch(
        EngineId::Blockintosh,
        &h,
        bk.detected.as_ref().unwrap(),
        &instancia(EngineId::Blockintosh, LATEST),
    )
    .await
    .unwrap();
    assert_eq!(
        l,
        Launch::Handoff(Handoff::Bundle("dev.bedrockonmacos.launcher".into()))
    );
}

// --- mcpelauncher ------------------------------------------------------------------------

/// The names of the official AppImages (the releases of minecraft-linux/appimage-builder).
#[cfg(unix)]
#[tokio::test]
async fn mcpelauncher_official_appimage_is_detected() {
    for name in [
        "Minecraft_Bedrock_Launcher-x86_64-v1.1.1.802.AppImage",
        "Minecraft_Bedrock_Launcher-bookworm-x86_64-v1.1.1.802.AppImage",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let h = host(Os::Linux, dir.path());
        let apps = dir.path().join("home/Applications");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join(name), "").unwrap();
        // As a browser leaves it, Play cannot open it.
        assert_eq!(mcpelauncher::detect(&h).await, None, "{name}");
        bol::make_executable(&apps.join(name)).unwrap();
        let d = mcpelauncher::detect(&h).await;
        assert_eq!(
            d.map(|d| (d.path, d.via)),
            Some((apps.join(name), Via::AppImage)),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn mcpelauncher_flatpak_path_o_appimage() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    assert_eq!(mcpelauncher::detect(&h).await, None);

    // Un AppImage suelto en ~/Applications.
    let apps = dir.path().join("home/Applications");
    std::fs::create_dir_all(&apps).unwrap();
    let appimage = apps.join("Mcpelauncher-v1.8.8-x86_64.AppImage");
    std::fs::write(&appimage, "").unwrap();
    std::fs::write(apps.join("otra-cosa.AppImage"), "").unwrap();
    bol::make_executable(&appimage).unwrap();
    let d = mcpelauncher::detect(&h).await.unwrap();
    assert_eq!(
        (d.path.clone(), d.via, d.version.clone()),
        (appimage.clone(), Via::AppImage, None)
    );
    assert_eq!(
        mcpelauncher::launch(&h, &d),
        Launch::Handoff(Handoff::Program(appimage, vec![]))
    );

    // The UI in the PATH wins over the AppImage.
    fake(dir.path(), mcpelauncher::EXE, "exit 0");
    let d = mcpelauncher::detect(&h).await.unwrap();
    assert_eq!(d.via, Via::Path);
    assert_eq!(
        mcpelauncher::worlds_dir(&h, Some(&d)).unwrap(),
        dir.path()
            .join("home/.local/share/mcpelauncher/games/com.mojang/minecraftWorlds")
    );

    // And the Flatpak, with a version, wins over everything.
    fake(
        dir.path(),
        "flatpak",
        "[ \"$1 $2\" = \"info io.mrarm.mcpelauncher\" ] && printf 'ID: io.mrarm.mcpelauncher\\nVersion: 1.8.8\\n'",
    );
    let s = engines_with(&h).await;
    let m = s.iter().find(|e| e.id == EngineId::Mcpelauncher).unwrap();
    let d = m.detected.clone().unwrap();
    assert_eq!((d.via, d.version.as_deref()), (Via::Flatpak, Some("1.8.8")));
    assert!(m.warning.is_some() && m.version_warning.is_none());
    let l = host::launch(
        EngineId::Mcpelauncher,
        &h,
        &d,
        &instancia(EngineId::Mcpelauncher, LATEST),
    )
    .await
    .unwrap();
    assert_eq!(
        l,
        Launch::Handoff(Handoff::Program(
            dir.path().join("bin/flatpak"),
            vec!["run".into(), "io.mrarm.mcpelauncher".into()]
        ))
    );
    assert!(mcpelauncher::worlds_dir(&h, Some(&d)).unwrap().ends_with(
        ".var/app/io.mrarm.mcpelauncher/data/mcpelauncher/games/com.mojang/minecraftWorlds"
    ));
}

/// Opening is launching the app and not waiting for it: the program receives its arguments.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn mcpelauncher_se_abre_sin_esperar() {
    let dir = tempfile::tempdir().unwrap();
    let marca = dir.path().join("abierto");
    fake(
        dir.path(),
        "ui",
        &format!("echo \"$@\" > '{}'", marca.display()),
    );
    let h = Handoff::Program(dir.path().join("bin/ui"), vec!["run".into(), "x".into()]);
    assert_eq!(
        h.to_string(),
        format!("{} run x", dir.path().join("bin/ui").display())
    );
    host::open(&h).await.unwrap();
    for _ in 0..50 {
        if marca.is_file() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(std::fs::read_to_string(&marca).unwrap().trim(), "run x");
}

/// Ctrl+C in the terminal where Shard was opened goes to Shard's whole process group: like any
/// other game (`launch::detach`), mcpelauncher must not be in it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn mcpelauncher_is_not_in_the_process_group_of_shard() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("group");
    // Field 5 of /proc/<pid>/stat: the process group.
    fake(
        dir.path(),
        mcpelauncher::EXE,
        &format!(
            "read -r _ _ _ _ g _ < /proc/$$/stat; echo \"$g\" > '{0}.tmp' && /bin/mv '{0}.tmp' '{0}'",
            file.display()
        ),
    );
    let h = host(Os::Linux, dir.path());
    let d = mcpelauncher::detect(&h).await.unwrap();
    let Launch::Handoff(handoff) = mcpelauncher::launch(&h, &d) else {
        panic!("mcpelauncher is a handoff");
    };
    host::open(&handoff).await.unwrap();
    for _ in 0..250 {
        if file.is_file() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let game: i32 = std::fs::read_to_string(&file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: getpgrp only reads and cannot fail.
    let shard = unsafe { libc::getpgrp() };
    assert_ne!(
        game, shard,
        "mcpelauncher is in Shard's process group: Ctrl+C would close the game"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn mcpelauncher_en_mac_es_la_app_swift() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Mac, dir.path());
    let app = dir.path().join("Applications").join(mcpelauncher::MAC_APP);
    std::fs::create_dir_all(app.join("Contents")).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
    fake(dir.path(), "plutil", "echo 0.2.0");
    let s = engines_with(&h).await;
    let m = s.iter().find(|e| e.id == EngineId::Mcpelauncher).unwrap();
    let d = m.detected.clone().unwrap();
    assert_eq!(
        (d.path.clone(), d.version.as_deref()),
        (app.clone(), Some("0.2.0"))
    );
    // It numbers separately from mcpelauncher 1.8.8: no version warning, but the Android one
    // yes.
    assert!(m.version_warning.is_none() && m.warning.is_some());
    assert!(matches!(&m.install, InstallHint::Page { url } if url.contains("mcpelauncher-swift")));
    assert_eq!(
        mcpelauncher::launch(&h, &d),
        Launch::Handoff(Handoff::App(app))
    );
    assert_eq!(mcpelauncher::worlds_dir(&h, Some(&d)), None);
}

#[test]
fn motor_por_defecto_de_cada_sistema() {
    assert_eq!(default_engine(Os::Windows), Some(EngineId::WindowsStore));
    assert_eq!(default_engine(Os::Linux), Some(EngineId::BedrockOnLinux));
    assert_eq!(default_engine(Os::Mac), Some(EngineId::Blockintosh));
    assert_eq!(default_engine(Os::Other), None);
}

/// PowerShell may start its output with a UTF-8 BOM: it must not cover up the first package.
#[test]
fn store_ignora_el_bom_de_powershell() {
    let dir = tempfile::tempdir().unwrap();
    let out = format!(
        "\u{feff}{}|1.21.13004.0|{}",
        windows_store::PACKAGE,
        dir.path().display()
    );
    assert!(windows_store::parse(&out).release.is_installed());
}

/// A Store package registered without its files gives a warning with a type (the UI
/// translates it); with both broken, a single one that names both.
#[test]
fn store_roto_avisa_con_tipo() {
    let dir = tempfile::tempdir().unwrap();
    let falta = dir.path().join("no-esta");
    let roto = |p: &str| format!("{p}|1.21.13004.0|{}", falta.display());
    let bien = |p: &str| format!("{p}|1.21.13004.0|{}", dir.path().display());

    let w = windows_store::parse(&roto(windows_store::PACKAGE))
        .warning()
        .unwrap();
    assert_eq!(w.kind, "store_package_broken");
    assert_eq!(w.params["name"], "Minecraft");

    let out = format!(
        "{}\n{}",
        bien(windows_store::PACKAGE),
        roto(windows_store::PREVIEW_PACKAGE)
    );
    let w = windows_store::parse(&out).warning().unwrap();
    assert_eq!(w.params["name"], "Minecraft Preview");

    let out = format!(
        "{}\n{}",
        roto(windows_store::PACKAGE),
        roto(windows_store::PREVIEW_PACKAGE)
    );
    assert_eq!(
        windows_store::parse(&out).warning().unwrap().kind,
        "store_packages_broken"
    );
    assert!(
        windows_store::parse(&bien(windows_store::PACKAGE))
            .warning()
            .is_none()
    );
}

/// An install that fails halfway (a full disk; here, a zip cut in its second file) leaves no
/// broken `Blockintosh.app`: it would count as installed and the next try would be refused.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_blockintosh_that_fails_halfway_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = host(Os::Mac, dir.path());
    h.path = std::env::var_os("PATH");
    // Two folders, like `/Applications` and `~/Applications`.
    let apps = [
        dir.path().join("Applications"),
        dir.path().join("home/Applications"),
    ];
    h.applications = apps.to_vec();
    // Data that does not compress, so that the cut falls inside it.
    let mut x: u32 = 1;
    let binary: Vec<u8> = (0..400_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect();
    let whole = crate::testutil::zip_bytes(&[
        ("Blockintosh.app/Contents/Info.plist", b"<plist/>"),
        ("Blockintosh.app/Contents/MacOS/Blockintosh", &binary),
    ]);
    let zip = dir.path().join("Blockintosh.zip");
    std::fs::write(&zip, &whole[..whole.len() / 2]).unwrap();
    let err = blockintosh::unpack(&h, &zip).await.unwrap_err();
    assert!(err.to_string().contains("could not open"), "{err}");
    for d in &apps {
        let left = std::fs::read_dir(d).unwrap().count();
        assert_eq!(left, 0, "something stays in {}", d.display());
    }

    std::fs::write(&zip, &whole).unwrap();
    blockintosh::unpack(&h, &zip).await.unwrap();
    let app = blockintosh::detect(&h).await.unwrap().path;
    assert_eq!(app, apps[0].join(blockintosh::APP));
    assert!(app.join("Contents/MacOS/Blockintosh").is_file());
    assert_eq!(std::fs::read_dir(&apps[0]).unwrap().count(), 1);
}

/// The first launch with a chosen build or Preview, before ever signing in: `setup` cannot
/// download the game (3.0.2 to 3.0.4) and `play` never runs. The instance offers the sign-in
/// all the same: the first `login` links the download account too. If BoL later loses only that one
/// (the second round), `login` has nothing to do and `store-login` links it. Any other failure of
/// `setup` offers nothing.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_bol_setup_without_an_account_offers_the_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    // A real BedrockOnLinux (PATH or Flatpak) would be found before the fake one.
    if bol::detect(&host::Host::current(dir.path().join("sin-datos")))
        .await
        .is_some()
    {
        return;
    }
    let core = crate::testutil::core_un_intento(dir.path(), false).await;
    let appimage = core.bedrock_dir().join(bol::APPIMAGE);
    let linked = dir.path().join("linked");
    let xbox = dir.path().join("xbox");
    let script = format!(
        r#"#!/bin/sh
[ -n "$SHARD_FAKE_PROBE" ] && exit 0
case "$1" in
  --version) echo 'BedrockOnLinux 3.0.3';;
  versions)
    echo 'Minecraft for Windows  (--mc release)'
    echo '    1.26.70.3     ';;
  setup)
    [ -f '{linked}' ] && echo 'error  Not enough free space.' && exit 1
    echo 'error  Minecraft is downloaded from Microsoft with your own account, so you have to sign in before it can be installed.'
    echo 'info   Sign in with:  bedrock-on-linux store-login'
    exit 1;;
  login)
    [ -f '{xbox}' ] && echo 'ok     A Microsoft account is already linked.' && exit 0
    : > '{xbox}'; : > '{linked}'; echo 'ok     Microsoft account linked (Xbox Live)';;
  store-login) : > '{linked}';;
  *) exit 2;;
esac
"#,
        linked = linked.display(),
        xbox = xbox.display()
    );
    appimage_falsa(&appimage, &script);
    for build in ["1.26.70.3", PREVIEW] {
        let _ = std::fs::remove_file(&linked);
        let i = core
            .create_bedrock_instance(build, EngineId::BedrockOnLinux, Some(build))
            .await
            .unwrap();
        let err = core.launch(&i.id, Default::default()).await.unwrap_err();
        assert!(
            core.bedrock_sign_in_needed(&i).await,
            "{build}: no sign-in offered, only {}: {err}",
            err.kind()
        );
        assert!(err.to_string().contains("shard bedrock login"), "{err}");

        core.bedrock_login(|_| {}).await.unwrap();
        let err = core.launch(&i.id, Default::default()).await.unwrap_err();
        assert!(!core.bedrock_sign_in_needed(&i).await, "{build}: {err}");
    }
}

/// The errors of a `setup` that fails (BedrockOnLinux 3.0.4). Only a lost connection is told as one.
#[test]
fn only_a_lost_connection_of_bol_is_taken_as_one() {
    for (out, expected) in [
        (
            "error  Could not read the list of Minecraft builds (<urlopen error [Errno -3] Temporary failure in name resolution>).",
            true,
        ),
        // The text of the system, in its language.
        (
            "error  Could not read the list of Minecraft builds (<urlopen error [Errno 104] Förbindelse borttagen av partnern>).",
            true,
        ),
        // It hangs or is cut before the answer, or halfway through it: Python gives no number.
        (
            "error  Could not read the list of Minecraft builds (<urlopen error _ssl.c:1018: The handshake operation timed out>).",
            true,
        ),
        (
            "error  Could not read the list of Minecraft builds (<urlopen error [SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of protocol (_ssl.c:1035)>).",
            true,
        ),
        (
            "error  Could not read the list of Minecraft builds (IncompleteRead(1 bytes read, 99 more expected)).",
            true,
        ),
        (
            "error  Could not read the list of Minecraft builds (Remote end closed connection without response).",
            true,
        ),
        (
            "error  Could not reach Microsoft's servers to verify the download session. Your saved sign-in is still intact — check your network or proxy settings and try again.",
            true,
        ),
        // In two lines.
        (
            "error  Download failed after 5 attempts: https://github.com/x/engine.tar.xz\n\
             <urlopen error timed out>",
            true,
        ),
        // The download of the game.
        (
            "warn   The Minecraft for Windows download failed: the connection to assets1.xboxlive.com was cut. Retrying from another Microsoft mirror …\n\
             error  The Minecraft for Windows download failed: the connection to assets1.xboxlive.com and assets2.xboxlive.com was cut. Each of Microsoft's download servers was tried again after a pause, and the connection failed every time: it was too unsteady at that moment, or a firewall, VPN or proxy on the way cuts it.",
            true,
        ),
        // It went on with another server, and the disk filled up later.
        (
            "warn   The Minecraft for Windows download failed: the connection to assets1.xboxlive.com was cut. Retrying from another Microsoft mirror …\n\
             error  Not enough free space.",
            false,
        ),
        (
            "error  Could not read the list of Minecraft builds (HTTP Error 404: Not Found).",
            false,
        ),
        (
            "error  The prefix could not be prepared: wineboot timed out after 300 seconds.",
            false,
        ),
        ("", false),
    ] {
        assert_eq!(bol::lost_connection(out), expected, "{out}");
    }
}

/// Without a connection, the list of builds fails because of it. Any other failure stays as it was.
#[cfg(unix)]
#[tokio::test]
async fn bol_versions_without_a_connection_say_so() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    for (why, kind) in [
        (
            "This computer has no network connection, so raw.githubusercontent.com could not be reached.",
            "network",
        ),
        (
            "The list of Minecraft builds has no 'release' section.",
            "invalid_input",
        ),
    ] {
        fake(
            dir.path(),
            bol::EXE,
            &format!(
                "[ \"$1\" = --version ] && echo 'BedrockOnLinux 3.0.4' && exit 0\n\
                 echo 'Minecraft for Windows  (--mc release)'\n\
                 echo \"warn   Minecraft for Windows: the builds could not be listed. {why}\"\n\
                 echo 'info   Builds are downloaded from Microsoft.'\nexit 1"
            ),
        );
        let d = bol::detect(&h).await.unwrap();
        let err = bol::versions(&h, &d).await.unwrap_err();
        assert_eq!(err.kind(), kind, "{err}");
    }
}

/// With a connection that hangs, BedrockOnLinux takes longer to give up than Shard waits.
#[cfg(unix)]
#[tokio::test]
async fn bol_versions_that_never_answer_are_a_lost_connection() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    fake(
        dir.path(),
        bol::EXE,
        "[ \"$1\" = --version ] && echo 'BedrockOnLinux 3.0.4' && exit 0\nexec sleep 60",
    );
    let d = bol::detect(&h).await.unwrap();
    // The time limit passes at once.
    tokio::time::pause();
    let err = bol::versions(&h, &d).await.unwrap_err();
    assert_eq!(err.kind(), "network", "{err}");
}

/// A BedrockOnLinux that Shard has just installed has no Minecraft: `play` never downloads the
/// first one (3.0.2 to 3.0.4 say `No game — choose a Minecraft version first.` and end with 1);
/// `setup` does. The dialog's default (`latest`) opens too, and downloads only once.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_bol_without_a_game_downloads_it_before_playing() {
    let dir = tempfile::tempdir().unwrap();
    // A real BedrockOnLinux (PATH or Flatpak) would be found before the fake one.
    if bol::detect(&host::Host::current(dir.path().join("sin-datos")))
        .await
        .is_some()
    {
        return;
    }
    let core = crate::testutil::core_un_intento(dir.path(), false).await;
    let appimage = core.bedrock_dir().join(bol::APPIMAGE);
    let script = format!(
        r#"#!/bin/sh
[ -n "$SHARD_FAKE_PROBE" ] && exit 0
echo "$*" >> '{log}'
case "$1" in
  --version) echo 'BedrockOnLinux 3.0.3';;
  versions)
    if [ -f '{game}' ]; then
      echo '  1.26.71.1        2.1 GiB  Minecraft for Windows  (in use)'
      echo '      /home/ana/.local/share/bedrock-on-linux/games/release/1.26.71.1'
    else
      echo 'info   No Minecraft build is installed.'
    fi;;
  setup) : > '{game}'; echo 'ok     Done. Run:  bedrock-on-linux play';;
  play)
    if [ -f '{game}' ]; then
      echo 'info   Starting Minecraft … your account is already linked; join your server from the Servers tab.'
    else
      echo 'error  No game — choose a Minecraft version first.'
      exit 1
    fi;;
  *) exit 2;;
esac
"#,
        log = dir.path().join("args.log").display(),
        game = dir.path().join("game").display()
    );
    appimage_falsa(&appimage, &script);
    let i = core
        .create_bedrock_instance("Roca", EngineId::BedrockOnLinux, None)
        .await
        .unwrap();
    let mut events = core.subscribe();
    for _ in 0..2 {
        let info = core.launch(&i.id, Default::default()).await.unwrap();
        let code = loop {
            if let crate::events::Event::GameExited { game_id, code, .. } =
                events.recv().await.unwrap()
                && game_id == info.game_id
            {
                break code;
            }
        };
        assert_eq!(code, Some(0), "Minecraft did not open");
    }
    let log = std::fs::read_to_string(dir.path().join("args.log")).unwrap();
    let ran: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("setup") || l.starts_with("play"))
        .collect();
    assert_eq!(ran, ["setup --mc release", "play", "play"], "{log}");
}

/// What `versions --installed` prints (3.0.2 to 3.0.4) when `play` would find no game, and when
/// it would.
#[test]
fn bol_without_a_game_in_use() {
    let path = "      /home/ana/.local/share/bedrock-on-linux/games/release/1.26.71.1";
    let total = "info   1 build(s), 2.1 GiB in total. Worlds, settings, screenshots and packs \
                 are kept with your profile, not in these folders, so removing a build removes \
                 only the download.";
    let build = |notes| {
        format!("  1.26.71.1        2.1 GiB  Minecraft for Windows{notes}\n{path}\n{total}\n")
    };
    assert!(bol::no_game("info   No Minecraft build is installed.\n"));
    // The first download was cut: BoL has not chosen it yet.
    assert!(bol::no_game(&build("  (incomplete)")));
    // `play` finishes this one by itself.
    assert!(!bol::no_game(&build("  (in use, incomplete)")));
    assert!(!bol::no_game(&build("  (in use)")));
    let own = build("  (in use, your own folder)");
    assert!(!bol::no_game(&format!("{}{own}", build(""))));
    // A folder of the person whose version BoL cannot read.
    let unknown = own.replacen("1.26.71.1", "unknown  ", 1);
    assert!(!bol::no_game(&format!("{}{unknown}", build(""))));
    // Something else: `play` decides.
    assert!(!bol::no_game(""));
    assert!(!bol::no_game(BOL_VERSIONS));
}

/// Every instance shares BedrockOnLinux's default profile, and the `setup` of one leaves its build
/// chosen for the `play` of the others: the worlds and packs of `latest` are those of that build.
#[cfg(unix)]
#[tokio::test]
async fn the_worlds_of_a_default_bol_instance_are_those_of_the_game_that_opens() {
    let dir = tempfile::tempdir().unwrap();
    let h = host(Os::Linux, dir.path());
    let installed = dir.path().join("installed.txt");
    fake(
        dir.path(),
        bol::EXE,
        &format!(
            "case \"$*\" in\n  --version) echo 'BedrockOnLinux 3.0.3';;\n  'versions --installed') cat '{}';;\n  *) exit 2;;\nesac",
            installed.display()
        ),
    );
    let roaming = dir.path().join(
        "home/.local/share/bedrock-on-linux/compatdata/pfx/drive_c/users/steamuser/AppData/Roaming",
    );
    for folder in ["Minecraft Bedrock", "Minecraft Bedrock Preview"] {
        std::fs::create_dir_all(roaming.join(folder)).unwrap();
    }
    let d = bol::detect(&h).await.unwrap();
    let i = instancia(EngineId::BedrockOnLinux, LATEST);
    let games = "/home/ana/.local/share/bedrock-on-linux/games";
    for (preview, release, own, folder) in [
        ("", "  (in use)", "", "Minecraft Bedrock"),
        ("  (in use)", "", "", "Minecraft Bedrock Preview"),
        ("", "", "  (in use, your own folder)", "Minecraft Bedrock"),
    ] {
        std::fs::write(
            &installed,
            format!(
                "  1.27.0.22        2.1 GiB  Minecraft Preview for Windows{preview}\n      {games}/preview/1.27.0.22\n\
                 \x20 1.26.71.1        2.1 GiB  Minecraft for Windows{release}\n      {games}/release/1.26.71.1\n\
                 \x20 1.26.60.1        2.1 GiB  Minecraft{own}\n      /home/ana/game\n"
            ),
        )
        .unwrap();
        // Play opens the build in use as it is.
        let launch = bol::launch(&h, &d, &i).await;
        assert!(matches!(launch, Launch::Process { setup: None, .. }));
        let worlds = bol::worlds_dir(&h, Some(&d), &i).await;
        assert_eq!(worlds, Some(roaming.join(folder)));
        // Those of a build of its own are known without a network (`versions --beta` fails here).
        for (build, folder) in [
            ("1.27.0.22", "Minecraft Bedrock Preview"),
            ("1.26.71.1", "Minecraft Bedrock"),
        ] {
            let i = instancia(EngineId::BedrockOnLinux, build);
            let worlds = bol::worlds_dir(&h, Some(&d), &i).await;
            assert_eq!(worlds, Some(roaming.join(folder)), "{build}");
        }
    }
}

/// The zip of Blockintosh is asked for again when the connection drops in the middle of it, like
/// any other file.
#[tokio::test]
async fn a_blockintosh_download_that_is_cut_is_tried_again() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const ZIP: usize = 256 * 1024;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let appcast = format!(
        "<rss><channel><item><sparkle:version>85</sparkle:version>\
         <sparkle:shortVersionString>0.7.1</sparkle:shortVersionString>\
         <enclosure url=\"{base}/zip\" length=\"{ZIP}\" sparkle:edSignature=\"AAAA\"/>\
         </item></channel></rss>"
    );
    let zips = Arc::new(AtomicUsize::new(0));
    let asked = zips.clone();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            let zip = vec![7u8; ZIP];
            let (length, body) = if !request.starts_with(b"GET /zip ") {
                (appcast.len(), appcast.as_bytes())
            } else if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                // The connection drops halfway.
                (ZIP, &zip[..ZIP / 2])
            } else {
                (ZIP, &zip[..])
            };
            let head =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body).await.unwrap();
            socket.shutdown().await.unwrap();
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let core = crate::testutil::core_un_intento(dir.path(), false).await;
    let err = core
        .install_blockintosh(&host(Os::Mac, dir.path()), &format!("{base}/appcast.xml"))
        .await
        .unwrap_err();
    // The whole zip arrived: what stops it is only that Blockintosh did not sign it.
    assert_eq!(
        (err.kind(), zips.load(Ordering::SeqCst)),
        ("signature_invalid", 2),
        "{err}"
    );
}
