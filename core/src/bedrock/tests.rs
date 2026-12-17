use super::*;
use crate::testutil::core;

fn game(engine: Option<&str>, mc: &str) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader: LoaderKind::Bedrock,
        loader_version: engine.map(str::to_owned),
    }
}

pub(super) fn host(os: Os, dir: &std::path::Path) -> Host {
    Host {
        os,
        path: Some(dir.join("bin").into_os_string()),
        home: Some(dir.join("home")),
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
fn reglas_de_la_instancia() {
    assert!(check_game(&game(Some("windows_store"), LATEST)).is_ok());
    assert!(check_game(&game(Some("windows_store"), PREVIEW)).is_ok());
    assert!(check_game(&game(Some("bedrock_on_linux"), "1.21.130.4")).is_ok());
    for bad in [
        game(None, LATEST),
        game(Some("flarial"), LATEST),
        game(Some("bedrock_on_linux"), " "),
        // La Store no deja elegir versión.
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
    assert!(version_warning(bol, Some("4.0.0")).is_some());
    // En 0.x cada menor es una serie.
    let bk = EngineId::Blockintosh;
    assert_eq!(version_warning(bk, Some("0.7.1-beta.85")), None);
    assert!(version_warning(bk, Some("0.8.0")).is_some());
    // Sin versión o sin versión probada, no hay aviso.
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
    // El JSON de `shard bedrock engines` (docs/cli-json.md).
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
        // Sin permiso de ejecución no cuenta.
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
    // Una build concreta solo con un motor que deja elegir.
    let err = core
        .create_bedrock_instance("Otra", EngineId::WindowsStore, Some("1.21.130.4"))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::InvalidInput(_)));
    // Y se lee igual de disco.
    let leida = core.get_instance(&i.id).await.unwrap();
    assert_eq!(leida.game, i.game);
}
