//! Descarga, importación y preparación con una build falsa: dos scripts que
//! contestan la Launch API con las respuestas reales guardadas en
//! `tests/fixtures/horizon/`. Sin red: las releases las sirve wiremock.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::path::Path;
use std::sync::Arc;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::release::tests::{sign, test_key};
use super::*;
use crate::Options;
use crate::secrets::MemoryStore;

const ARCHIVE: &str = "horizon-linux-x86_64.tar.gz";

/// `horizon-prepare` falso: `--check` pasa si existe `<output>/ok`; `--prepare`
/// escribe progreso JSON, guarda sus argumentos y crea `ok`.
fn prepare_script(fixture: &str) -> String {
    format!(
        r#"#!/bin/sh
out=""; prev=""
for a in "$@"; do [ "$prev" = "--output" ] && out="$a"; prev="$a"; done
case "$1" in
  --launch-api) cat <<'EOF'
{fixture}
EOF
  ;;
  --check) [ -f "$out/ok" ] ;;
  --prepare)
    if [ -n "$HZ_FAIL" ]; then echo '{{"error": "falta el jar"}}'; exit 1; fi
    mkdir -p "$out"; echo "$@" > "$out/args"
    echo '{{"message": "asset index desconocido: se usa igual"}}'
    echo '{{"fraction": 0.5}}'; echo '{{"fraction": 1}}'
    touch "$out/ok" ;;
  *) exit 2 ;;
esac
"#
    )
}

fn client_script(fixture: &str) -> String {
    format!("#!/bin/sh\n[ \"$1\" = --launch-api ] || exit 2\ncat <<'EOF'\n{fixture}\nEOF\n")
}

/// Script de shell ejecutable. Si otro test hace fork mientras el archivo está
/// abierto para escribir, el hijo hereda ese descriptor hasta su exec y
/// ejecutar el script da ETXTBSY: se espera a poder ejecutarlo, con una línea
/// que lo hace salir sin hacer nada en esa prueba (como `fake` en Bedrock).
fn write_exe(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    let (shebang, body) = text.split_once('\n').expect("un script con #!");
    let script = format!("{shebang}\n[ -n \"$SHARD_FAKE_PROBE\" ] && exit 0\n{body}");
    std::fs::write(path, script).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    for _ in 0..100 {
        match std::process::Command::new(path)
            .env("SHARD_FAKE_PROBE", "1")
            .status()
        {
            Err(e) if e.raw_os_error() == Some(26) => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            r => {
                r.unwrap();
                return;
            }
        }
    }
    panic!("{} sigue ocupado", path.display());
}

/// Carpeta de build falsa como la de `horizon-launcher/versions/<tag>`.
fn fake_build(dir: &Path) {
    std::fs::create_dir_all(dir.join(".local/horizon-client")).unwrap();
    std::fs::write(dir.join(".local/horizon-client/pesado"), "x").unwrap();
    write_exe(
        &dir.join("horizon-client"),
        &client_script(api::tests_fixtures::CLIENT),
    );
    write_exe(
        &dir.join("horizon-prepare"),
        &prepare_script(api::tests_fixtures::PREPARE),
    );
    std::fs::write(dir.join("research-lock.json"), "{}").unwrap();
}

/// `tar.gz` con la carpeta raíz `horizon-linux-x86_64/`, como los oficiales.
fn fake_archive() -> Vec<u8> {
    let src = tempfile::tempdir().unwrap();
    fake_build(src.path());
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    tar.append_dir_all("horizon-linux-x86_64", src.path())
        .unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

async fn core(dir: &Path, offline: bool) -> Core {
    Core::open(Options {
        data_dir: Some(dir.to_path_buf()),
        secrets: Some(Arc::new(MemoryStore::default())),
        offline,
        retry: Some(crate::net::RetryPolicy {
            max_attempts: 1,
            ..Default::default()
        }),
        ..Options::default()
    })
    .await
    .unwrap()
}

/// Servidor como el de Horizon: la nightly es el tag móvil `nightly`, su título
/// dice la versión `nightly-2026-12-04-abc1234` y `SHA256SUMS.v2.sig` la firma
/// (la `.sig` firma el canal) con la clave de prueba.
async fn release_server(archive: &[u8], signed_sums: Option<&str>) -> MockServer {
    use sha2::Digest;
    let server = MockServer::start().await;
    let version = "nightly-2026-12-04-abc1234";
    let hex = hex::encode(sha2::Sha256::digest(archive));
    let sums = signed_sums.map_or_else(|| format!("{hex}  {ARCHIVE}\n"), str::to_owned);
    let (pair, _) = test_key();
    let sig = sign(&pair, "nightly", sums.as_bytes());
    let sig_v2 = sign(&pair, version, sums.as_bytes());
    let base = server.uri();
    let asset = |name: &str| serde_json::json!({"name": name, "browser_download_url": format!("{base}/dl/{name}"), "size": 0});
    let releases = serde_json::json!([
        {"tag_name": "pr-evidence", "published_at": "2026-12-05T00:00:00Z", "assets": [asset("x.png")]},
        {"tag_name": "launcher@0.2.110", "name": "Horizon launcher 0.2.110", "published_at": "2026-12-06T00:00:00Z",
         "assets": [asset(release::SUMS), asset(release::SUMS_SIG)]},
        {"tag_name": "nightly", "name": "Nightly 2026-12-04 · abc1234", "published_at": "2026-12-04T00:00:00Z",
         "assets": [asset(ARCHIVE), asset(release::SUMS), asset(release::SUMS_SIG), asset(release::SUMS_SIG_V2)]},
    ]);
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(&server)
        .await;
    for (name, body) in [
        (ARCHIVE, archive.to_vec()),
        (release::SUMS, sums.into_bytes()),
        (release::SUMS_SIG, format!("{sig}\n").into_bytes()),
        (release::SUMS_SIG_V2, format!("{sig_v2}\n").into_bytes()),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/dl/{name}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
    }
    server
}

async fn point_to(core: &Core, server: &MockServer) {
    let url = format!("{}/releases", server.uri());
    core.update_settings(|s| s.horizon_releases_url = Some(url))
        .await
        .unwrap();
}

#[tokio::test]
async fn descarga_la_ultima_build_firmada_y_la_registra() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let server = release_server(&fake_archive(), None).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();

    let plan = core
        .install_horizon_build_with("latest", true, &[&public])
        .await
        .unwrap();
    assert_eq!(plan.tag, "nightly-2026-12-04-abc1234");
    assert!(plan.build.is_none());
    assert!(
        core.horizon_builds().await.unwrap().is_empty(),
        "dry-run no escribe"
    );

    let done = core
        .install_horizon_build_with("latest", false, &[&public])
        .await
        .unwrap();
    let build = done.build.unwrap();
    assert_eq!(build.source, BuildSource::Release);
    assert_eq!(build.info.minecraft, "26.3");
    assert!(build.dir.join("horizon-client").is_file());
    assert_eq!(core.horizon_builds().await.unwrap().len(), 1);
    // No quedan temporales ni el archivo descargado.
    assert!(
        std::fs::read_dir(dir.path().join("horizon/downloads"))
            .unwrap()
            .next()
            .is_none()
    );

    // La segunda vez no baja nada.
    let again = core
        .install_horizon_build_with("nightly-2026-12-04-abc1234", false, &[&public])
        .await
        .unwrap();
    assert!(again.already_installed);
}

#[tokio::test]
async fn sin_la_firma_de_horizon_no_se_instala() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let server = release_server(&fake_archive(), None).await;
    point_to(&core, &server).await;
    // Firmada con la clave de prueba, comprobada con la real de Horizon.
    let err = core
        .install_horizon_build("latest", false)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "signature_invalid");
    assert!(core.horizon_builds().await.unwrap().is_empty());
}

#[tokio::test]
async fn archivo_cambiado_tras_firmar_da_hash_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let good = fake_archive();
    let mut bad = good.clone();
    bad.extend_from_slice(b"basura");
    // La lista firmada es la del archivo bueno; el servidor da otro.
    use sha2::Digest;
    let sums = format!("{}  {ARCHIVE}\n", hex::encode(sha2::Sha256::digest(&good)));
    let server = release_server(&bad, Some(&sums)).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();
    let err = core
        .install_horizon_build_with("latest", false, &[&public])
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "hash_mismatch");
    assert!(core.horizon_builds().await.unwrap().is_empty());
}

#[tokio::test]
async fn importa_una_carpeta_crea_la_instancia_y_prepara_solo_con_microsoft() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let src = tempfile::tempdir().unwrap();
    let local = src.path().join("nightly-2026-11-13-9f42064");
    fake_build(&local);

    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    assert_eq!(build.tag, "nightly-2026-11-13-9f42064");
    assert_eq!(build.source, BuildSource::Import);
    assert!(
        !build.dir.join(".local").exists(),
        "no copia el borrador de prepare"
    );

    let (instance, _) = core
        .create_horizon_instance("Rust MS", &build.tag, false)
        .await
        .unwrap();
    let instance = instance.unwrap();
    assert_eq!(instance.game.loader, LoaderKind::Horizon);
    assert_eq!(instance.game.mc, "26.3");
    assert_eq!(
        instance.game.loader_version.as_deref(),
        Some(build.tag.as_str())
    );

    // Sin cuenta Microsoft no se prepara ni se lanza.
    core.add_offline_account("Alex").await.unwrap();
    let err = core
        .prepare_horizon(&build.tag, None, false)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "microsoft_required");
    // También con `--dry-run`: la cuenta se comprueba antes que nada.
    let err = core
        .prepare_horizon(&build.tag, None, true)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "microsoft_required");
    let err = core
        .prepare_launch(&instance.id, &crate::launch::LaunchOptions::default())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "microsoft_required");

    // Con los recursos al día (`--check` pasa) no hace falta cuenta.
    let out = core.horizon_prepared_dir(&build.tag).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("ok"), "").unwrap();
    let report = core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(report.up_to_date);
}

/// Deja en disco todo lo que `prepare_horizon` pide antes de lanzar
/// `horizon-prepare --prepare`: cuenta Microsoft, Minecraft 26.3, Java 25 y el
/// jar del servidor.
async fn dejar_todo_local_para_preparar(core: &Core, dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    // Cuenta Microsoft guardada.
    let account = crate::auth::Account {
        id: "11111111222233334444555555555555".into(),
        name: "Jugador".into(),
        kind: AccountKind::Msa,
        skin_url: None,
        added_at: 1,
        last_used: None,
    };
    let file = serde_json::json!({"schema": 1, "active": account.id, "accounts": [account]});
    std::fs::write(core.paths().accounts_file(), file.to_string()).unwrap();

    // Minecraft 26.3 (JSON y jar), Java 25 y el jar del servidor, ya en disco.
    let vanilla = core.paths().versions_dir().join("26.3");
    std::fs::create_dir_all(&vanilla).unwrap();
    std::fs::write(
        vanilla.join("26.3.json"),
        r#"{"id":"26.3","assetIndex":{"id":"x","url":"https://x/i.json"},"downloads":{
            "client":{"url":"https://x/client.jar","sha1":"","size":4},
            "server":{"url":"https://x/server.jar","size":4}}}"#,
    )
    .unwrap();
    std::fs::write(vanilla.join("26.3.jar"), b"jar!").unwrap();
    let indexes = core.paths().assets_dir().join("indexes");
    std::fs::create_dir_all(&indexes).unwrap();
    std::fs::write(indexes.join("x.json"), r#"{"objects":{}}"#).unwrap();
    let server = core.horizon_dir().join("server");
    std::fs::create_dir_all(&server).unwrap();
    std::fs::write(server.join("26.3.jar"), b"jar!").unwrap();
    let java = dir.join("java25/bin/java");
    std::fs::create_dir_all(java.parent().unwrap()).unwrap();
    std::fs::write(&java, "#!/bin/sh\necho '    java.version = 25.0.1' >&2\n").unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    core.update_settings(|s| {
        s.java_overrides.insert(25, java.clone());
    })
    .await
    .unwrap();
}

/// Con `offline`, aunque Minecraft, Java y el jar del servidor estén en disco,
/// `horizon-prepare --prepare` (un programa ajeno, que podría abrir conexiones)
/// no se ejecuta.
#[tokio::test]
async fn offline_no_ejecuta_horizon_prepare() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let src = tempfile::tempdir().unwrap();
    let local = src.path().join("nightly-2026-11-13-9f42064");
    fake_build(&local);
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();

    // `--check` no pasa y `--prepare`, si se ejecutara, deja un marcador.
    let marker = dir.path().join("prepare-lanzado");
    write_exe(
        &build.dir.join("horizon-prepare"),
        &format!(
            "#!/bin/sh\ncase \"$1\" in --prepare) touch '{}' ;; *) exit 1 ;; esac\n",
            marker.display()
        ),
    );

    dejar_todo_local_para_preparar(&core, dir.path()).await;

    let err = core
        .prepare_horizon(&build.tag, None, false)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "offline", "{err:?}");
    assert!(!marker.exists(), "se ejecutó horizon-prepare con offline");

    // Sin ejecutar nada: `--dry-run` sigue funcionando sin red.
    let report = core.prepare_horizon(&build.tag, None, true).await.unwrap();
    assert!(report.dry_run && !report.up_to_date);
    assert!(!marker.exists());
}

/// Con `offline`, `--launch-api` y `--check` sí se ejecutan (son los modos
/// locales de `horizon-prepare`, documentados en `docs/cli-json.md`) y
/// devuelven lo que dice el programa; `--prepare` sigue sin ejecutarse. Cada
/// modo deja su propio marcador.
#[tokio::test]
async fn offline_si_ejecuta_check_y_launch_api() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let launch = dir.path().join("launch-api-lanzado");
    let check = dir.path().join("check-lanzado");
    let prepare = dir.path().join("prepare-lanzado");

    // `--check` pasa si existe `<output>/ok`.
    let src = tempfile::tempdir().unwrap();
    let local = src.path().join("nightly-2026-11-13-9f42064");
    fake_build(&local);
    write_exe(
        &local.join("horizon-prepare"),
        &format!(
            r#"#!/bin/sh
out=""; prev=""
for a in "$@"; do [ "$prev" = "--output" ] && out="$a"; prev="$a"; done
case "$1" in
  --launch-api) touch '{launch}'
    cat <<'EOF'
{fixture}
EOF
  ;;
  --check) touch '{check}'; [ -f "$out/ok" ] ;;
  --prepare) touch '{prepare}' ;;
  *) exit 2 ;;
esac
"#,
            launch = launch.display(),
            check = check.display(),
            prepare = prepare.display(),
            fixture = api::tests_fixtures::PREPARE,
        ),
    );

    // Registrar la build pregunta `--launch-api` a los dos programas.
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    assert!(launch.exists(), "con offline no se ejecutó --launch-api");
    assert_eq!(build.info.minecraft, "26.3");
    assert_eq!(build.info.java_major, 25);

    // Lo mismo por el camino público de la sonda, y con la misma respuesta.
    std::fs::remove_file(&launch).unwrap();
    let info = core.probe_horizon(&build.dir).await.unwrap();
    assert!(launch.exists(), "con offline no se ejecutó --launch-api");
    assert_eq!(info, build.info);

    // `--check` se ejecuta y su resultado llega tal cual, en las dos direcciones.
    assert!(!core.horizon_prepared(&build).await.unwrap());
    assert!(check.exists(), "con offline no se ejecutó --check");
    let out = core.horizon_prepared_dir(&build.tag).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("ok"), "").unwrap();
    std::fs::remove_file(&check).unwrap();
    assert!(core.horizon_prepared(&build).await.unwrap());
    assert!(check.exists(), "con offline no se ejecutó --check");

    // Contraste: `--prepare` no se lanza (hace falta que `--check` diga que no).
    std::fs::remove_file(out.join("ok")).unwrap();
    dejar_todo_local_para_preparar(&core, dir.path()).await;
    let err = core
        .prepare_horizon(&build.tag, None, false)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "offline", "{err:?}");
    assert!(!prepare.exists(), "se ejecutó --prepare con offline");
}

#[tokio::test]
async fn instancia_horizon_sin_build_instalada_se_rechaza() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let err = core
        .create_instance(NewInstance {
            name: "x".into(),
            game: GameVersion {
                mc: "26.3".into(),
                loader: LoaderKind::Horizon,
                loader_version: Some("nightly-no-existe".into()),
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "version_not_found");
}

/// Importa la build falsa (Minecraft 26.3) y crea una instancia Horizon con ella.
async fn instancia_horizon(core: &Core, dir: &Path) -> (InstalledBuild, Instance) {
    let local = dir.join("nightly-x");
    fake_build(&local);
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    let (instance, _) = core
        .create_horizon_instance("H", &build.tag, false)
        .await
        .unwrap();
    (build, instance.unwrap())
}

#[tokio::test]
async fn instancia_horizon_siempre_con_la_mc_de_su_build() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let (build, instance) = instancia_horizon(&core, dir.path()).await;
    assert_eq!(build.info.minecraft, "26.3");

    // Crear con otra mc: se rechaza (la build manda).
    let nueva = |mc: &str| NewInstance {
        name: "otra".into(),
        game: GameVersion {
            mc: mc.into(),
            loader: LoaderKind::Horizon,
            loader_version: Some(build.tag.clone()),
        },
    };
    let err = core.create_instance(nueva("1.8.9")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    core.create_instance(nueva("26.3")).await.unwrap();

    // Cambiar mc a mano, apuntar a una build que no está o pasar a Horizon sin build.
    let err = core
        .update_instance(&instance.id, |i| i.game.mc = "1.8.9".into())
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let err = core
        .update_instance(&instance.id, |i| {
            i.game.loader_version = Some("nightly-no-existe".into());
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "version_not_found");
    let fabric = core
        .update_instance(&instance.id, |i| {
            i.game.loader = LoaderKind::Fabric;
            i.game.loader_version = None;
        })
        .await
        .unwrap();
    let err = core
        .update_instance(&fabric.id, |i| i.game.loader = LoaderKind::Horizon)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");

    // Nada de eso se guardó, y la actualización de build (que cambia las dos a la vez) sigue valiendo.
    let guardada = core.get_instance(&instance.id).await.unwrap();
    assert_eq!(guardada.game.loader, LoaderKind::Fabric);
    core.update_instance(&instance.id, |i| {
        i.game.loader = LoaderKind::Horizon;
        i.game.loader_version = Some(build.tag.clone());
        i.game.mc = build.info.minecraft.clone();
    })
    .await
    .unwrap();
}

/// Mojang republicó el JSON de 26.3 (17-dic-2026, `8a56e718…`) y la nightly del 13-dic
/// solo conoce los anteriores: `horizon-prepare` rechazaba el de Shard y la instancia no
/// arrancaba (`horizon_prepare_failed`). Ahora se le pasa con `--version-json` el JSON que
/// fija su `research-lock.json`, con las librerías que pida y falten; si el de Shard ya
/// es uno de los suyos, no se pasa nada.
#[tokio::test]
async fn el_json_republicado_por_mojang_se_cambia_por_el_que_fija_la_build() {
    use crate::testutil::sha1_hex;

    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let src = tempfile::tempdir().unwrap();
    let local = src.path().join("nightly-2026-12-13-7ec3f5b");
    fake_build(&local);
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    dejar_todo_local_para_preparar(&core, dir.path()).await;
    // Sin 26.3 en el manifiesto de la caché: vale el JSON local, sin red.
    core.http()
        .seed_cache(
            crate::meta::MANIFEST_URL,
            r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#,
        )
        .await;

    // Una librería que solo pide el JSON fijado (la de lwjgl-freetype cambió entre
    // republicaciones), servida con su SHA-1.
    let lib = b"freetype";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/freetype.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(lib.to_vec()))
        .expect(1)
        .mount(&server)
        .await;
    let lib_path = "org/lwjgl/lwjgl-freetype/3.4.3/lwjgl-freetype-3.4.3.jar";
    let fijado = serde_json::json!({
        "id": "26.3",
        "libraries": [{
            "name": "org.lwjgl:lwjgl-freetype:3.4.3",
            "downloads": {"artifact": {
                "path": lib_path, "url": format!("{}/freetype.jar", server.uri()),
                "sha1": sha1_hex(lib), "size": lib.len(),
            }},
        }],
    })
    .to_string();
    let fijado_sha1 = sha1_hex(fijado.as_bytes());
    let nuestro = core.paths().versions_dir().join("26.3/26.3.json");
    let nuestro_sha1 = sha1_hex(&std::fs::read(&nuestro).unwrap());
    let lock = |aceptados: &[&str]| {
        let lock = serde_json::json!({"minecraft": {
            "version": "26.3", "manifest_sha1": fijado_sha1, "accepted_manifest_sha1": aceptados,
        }});
        std::fs::write(build.dir.join("research-lock.json"), lock.to_string()).unwrap();
    };
    // El JSON fijado ya bajado de piston-meta (la URL es fija; su SHA-1 se comprueba).
    let destino = core
        .horizon_dir()
        .join("versions/26.3")
        .join(format!("{fijado_sha1}.json"));
    std::fs::create_dir_all(destino.parent().unwrap()).unwrap();
    std::fs::write(&destino, &fijado).unwrap();

    let args = |core: &Core| {
        let out = core.horizon_prepared_dir(&build.tag).unwrap();
        let args = std::fs::read_to_string(out.join("args")).unwrap();
        std::fs::remove_file(out.join("ok")).unwrap();
        args
    };

    // El lock no conoce el JSON de Shard: va el fijado, con su librería.
    lock(&["4fe1aa1ef8da1cb95c5bad1fb98890ca56dd8ca3"]);
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    let dado = args(&core);
    assert!(
        dado.contains(&format!("--version-json {}", destino.display())),
        "{dado}"
    );
    assert!(dado.contains(&format!("--minecraft-dir {}", dir.path().display())));
    assert_eq!(
        std::fs::read(core.paths().libraries_dir().join(lib_path)).unwrap(),
        lib
    );
    // El de Shard no se toca: lo usan las instancias Java de 26.3.
    assert_eq!(sha1_hex(&std::fs::read(&nuestro).unwrap()), nuestro_sha1);

    // Si el lock acepta el JSON de Shard (republicado o no), no se cambia nada.
    lock(&[&nuestro_sha1]);
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(!args(&core).contains("--version-json"));

    // Un lock de otra versión, o que no se entiende: decide `horizon-prepare`, como antes.
    std::fs::write(
        build.dir.join("research-lock.json"),
        r#"{"minecraft":{"version":"26.4.1","manifest_sha1":"2e78ccd27d8b41f8450ba452a9d47689ee544578"}}"#,
    )
    .unwrap();
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(!args(&core).contains("--version-json"));

    // Una build cuyo `--launch-api` no lista `--version-json` no la recibe nunca.
    lock(&["4fe1aa1ef8da1cb95c5bad1fb98890ca56dd8ca3"]);
    let meta = core.horizon_build_meta(&build.tag).unwrap();
    let mut registro: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
    registro["info"]["prepare_options"]
        .as_array_mut()
        .unwrap()
        .retain(|o| o != "--version-json");
    std::fs::write(&meta, registro.to_string()).unwrap();
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(!args(&core).contains("--version-json"));
}

#[tokio::test]
async fn progreso_y_error_de_horizon_prepare() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let build = dir.path().join("b");
    std::fs::create_dir_all(&build).unwrap();
    fake_build(&build);
    let out = dir.path().join("out");
    let mut events = core.subscribe();

    let mut cmd = Command::new(build.join("horizon-prepare"));
    cmd.arg("--prepare").arg("--output").arg(&out);
    let messages = core.run_prepare(cmd, &build, true).await.unwrap();
    assert_eq!(messages, vec!["asset index desconocido: se usa igual"]);
    let mut fractions = Vec::new();
    while let Ok(Event::Progress {
        done, total, unit, ..
    }) = events.try_recv()
    {
        assert_eq!((total, unit), (1000, ProgressUnit::Permille));
        fractions.push(done);
    }
    assert_eq!(fractions, vec![500, 1000]);

    let mut cmd = Command::new(build.join("horizon-prepare"));
    cmd.arg("--prepare")
        .arg("--output")
        .arg(&out)
        .env("HZ_FAIL", "1");
    let err = core.run_prepare(cmd, &build, true).await.unwrap_err();
    assert_eq!(err.kind(), "horizon_prepare_failed");
    assert!(err.to_string().contains("falta el jar"));
}

#[tokio::test]
async fn shaders_de_horizon_uno_activo_y_archivos_locales() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let src = tempfile::tempdir().unwrap();
    let local = src.path().join("nightly-x");
    fake_build(&local);
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    let (inst, _) = core
        .create_horizon_instance("H", &build.tag, false)
        .await
        .unwrap();
    let inst = inst.unwrap();

    // Añadir desde archivos: el tipo sale de la extensión.
    for name in ["lumina.hshader", "warm.hshader", "packs.zip"] {
        std::fs::write(src.path().join(name), name).unwrap();
        core.content()
            .add_file(&inst.id, &src.path().join(name), None)
            .await
            .unwrap();
    }
    std::fs::write(src.path().join("mod.jar"), "x").unwrap();
    let err = core
        .content()
        .add_file(&inst.id, &src.path().join("mod.jar"), None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    let err = core
        .content()
        .add_file(&inst.id, &src.path().join("packs.zip"), None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "invalid_input", "ya existe");

    let enabled = |list: &[crate::content::InstalledContent]| {
        list.iter()
            .filter(|c| c.enabled)
            .map(|c| format!("{}/{}", c.kind.as_str(), c.file))
            .collect::<Vec<_>>()
    };
    let list = core.content().list(&inst.id).await.unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(
        enabled(&list),
        ["resourcepack/packs.zip"],
        "sin shader elegido"
    );

    core.content()
        .set_enabled(&inst.id, "shader/warm.hshader", true)
        .await
        .unwrap();
    let game = core.instance_game_dir(&inst.id).unwrap();
    let text = std::fs::read_to_string(game.join("horizon-graphics.txt")).unwrap();
    assert_eq!(text, "pickedShaderPack:warm.hshader\n");
    core.content()
        .set_enabled(&inst.id, "shader/lumina.hshader", true)
        .await
        .unwrap();
    let list = core.content().list(&inst.id).await.unwrap();
    assert_eq!(
        enabled(&list),
        ["resourcepack/packs.zip", "shader/lumina.hshader"]
    );

    core.content()
        .set_enabled(&inst.id, "shader/lumina.hshader", false)
        .await
        .unwrap();
    assert_eq!(core.horizon_shader(&inst).await.unwrap(), None);
    // Los archivos siguen ahí: solo cambia cuál se carga.
    assert!(game.join("shaderpacks/lumina.hshader").is_file());
}
mod props_tareas;

/// The probe runs binaries this process has just unpacked. A thread that forked meanwhile keeps
/// them open for writing until its child execs, and the kernel answers ETXTBSY: the probe waits
/// that out instead of failing the install.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_probe_waits_out_a_binary_still_open_for_writing() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("horizon-client");
    let mut held = std::fs::File::create(&exe).unwrap();
    held.write_all(b"#!/bin/sh\necho launch-api\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        drop(held);
    });
    let out = run_launch_api(&exe).await;
    release.join().unwrap();
    assert_eq!(out.unwrap().trim(), "launch-api");
}
