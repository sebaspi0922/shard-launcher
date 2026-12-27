//! Download, import and preparation with a fake build: two scripts that answer the Launch
//! API with the real responses saved in `tests/fixtures/horizon/`. No network: wiremock
//! serves the releases.
#![cfg(any(all(target_os = "linux", target_arch = "x86_64"), target_os = "macos"))]

use std::path::Path;
use std::sync::Arc;

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::release::tests::{sign, test_key};
use super::*;
use crate::Options;
use crate::secrets::MemoryStore;

/// The two formats Horizon ships: `.tar.gz` for Linux and `.zip` for macOS (and Windows).
const ARCHIVE: &str = "horizon-linux-x86_64.tar.gz";
const ARCHIVE_ZIP: &str = "horizon-macos-arm64.zip";

/// Fake `horizon-prepare`: `--check` passes if `<output>/ok` exists; `--prepare` writes
/// JSON progress, saves its arguments and creates `ok`.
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

/// Executable shell script. If another test forks while the file is open for writing, the
/// child inherits that descriptor until its exec and running the script gives ETXTBSY:
/// it waits until it can be run, with a line that makes it exit doing nothing in that
/// test (like `fake` in Bedrock).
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

/// Fake build folder like `horizon-launcher/versions/<tag>`.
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

/// Package `name` with its root folder (`horizon-linux-x86_64/`) and the unix mode of each
/// file, like the official ones: `.zip` or `.tar.gz`, as the name says.
fn fake_archive(name: &str) -> Vec<u8> {
    let src = tempfile::tempdir().unwrap();
    fake_build(src.path());
    if let Some(root) = name.strip_suffix(".zip") {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip_dir(&mut zip, src.path(), root);
        return zip.finish().unwrap().into_inner();
    }
    let root = name.strip_suffix(".tar.gz").unwrap();
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    tar.append_dir_all(root, src.path()).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

/// Adds `dir` to the zip as `name/`, with the mode each file has on disk.
fn zip_dir(zip: &mut zip::ZipWriter<std::io::Cursor<Vec<u8>>>, dir: &Path, name: &str) {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let options = |path: &Path| {
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        zip::write::SimpleFileOptions::default().unix_permissions(mode & 0o777)
    };
    zip.add_directory(name, options(dir)).unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let child = format!("{name}/{}", path.file_name().unwrap().to_str().unwrap());
        if path.is_dir() {
            zip_dir(zip, &path, &child);
        } else {
            zip.start_file(child, options(&path)).unwrap();
            zip.write_all(&std::fs::read(&path).unwrap()).unwrap();
        }
    }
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

/// Server like Horizon's: the nightly is the moving tag `nightly`, its title states the
/// version `nightly-2026-12-04-abc1234` and `SHA256SUMS.v2.sig` signs it (the `.sig`
/// signs the channel) with the test key. `name` is its only package.
async fn release_server(name: &str, archive: &[u8], signed_sums: Option<&str>) -> MockServer {
    use sha2::Digest;
    let server = MockServer::start().await;
    let version = "nightly-2026-12-04-abc1234";
    let hex = hex::encode(sha2::Sha256::digest(archive));
    let sums = signed_sums.map_or_else(|| format!("{hex}  {name}\n"), str::to_owned);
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
         "assets": [asset(name), asset(release::SUMS), asset(release::SUMS_SIG), asset(release::SUMS_SIG_V2)]},
    ]);
    Mock::given(method("GET"))
        .and(path("/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(releases))
        .mount(&server)
        .await;
    for (name, body) in [
        (name, archive.to_vec()),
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
    descarga_y_registra(ARCHIVE).await;
}

/// What the window offers to update to: never an older build, although its list is not of now, and
/// nothing if which one is newer is not known. The list of a moment ago is used again.
#[tokio::test]
async fn only_a_newer_build_is_offered_and_the_list_is_asked_once() {
    let Some(archive) = release::platform_archive() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let server = release_server(archive, b"", None).await;
    point_to(&core, &server).await;
    let published = "nightly-2026-12-04-abc1234";
    for (tag, offered) in [
        ("nightly-2026-11-13-9f42064", Some(published)),
        (published, None),
        ("nightly-2026-12-13-7ec3f5b", None),
        ("launcher@0.2.110", None),
        ("my-build", None),
    ] {
        let newer = core.newer_horizon_build(tag).await.unwrap();
        assert_eq!(newer.as_deref(), offered, "{tag}");
        core.http().esperar_escrituras().await;
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// The package of macOS: `horizon-client --launch-api` only runs if the zip gives back the
/// executable bit (issue #544).
#[tokio::test]
async fn descarga_la_ultima_build_en_zip_y_la_registra() {
    descarga_y_registra(ARCHIVE_ZIP).await;
}

/// The whole installation of the package `archive`: release list, signature, hash,
/// extraction, `--launch-api` and registration.
async fn descarga_y_registra(archive: &str) {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let server = release_server(archive, &fake_archive(archive), None).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();

    let plan = core
        .install_horizon_build_with("latest", true, Some(archive), &[&public])
        .await
        .unwrap();
    assert_eq!(plan.tag, "nightly-2026-12-04-abc1234");
    assert!(plan.build.is_none());
    assert!(
        core.horizon_builds().await.unwrap().is_empty(),
        "dry-run no escribe"
    );

    let done = core
        .install_horizon_build_with("latest", false, Some(archive), &[&public])
        .await
        .unwrap();
    let build = done.build.unwrap();
    assert_eq!(build.source, BuildSource::Release);
    assert_eq!(build.info.minecraft, "26.3");
    assert!(build.dir.join("horizon-client").is_file());
    assert_eq!(core.horizon_builds().await.unwrap().len(), 1);
    // No temporary files or downloaded archive remain.
    assert!(
        std::fs::read_dir(dir.path().join("horizon/downloads"))
            .unwrap()
            .next()
            .is_none()
    );

    // The second time it downloads nothing.
    let again = core
        .install_horizon_build_with(
            "nightly-2026-12-04-abc1234",
            false,
            Some(archive),
            &[&public],
        )
        .await
        .unwrap();
    assert!(again.already_installed);
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Two Shard processes (the app and the CLI) install the same build at once: one downloads it
/// and the other finds it installed.
#[tokio::test]
async fn two_processes_installing_the_same_build_download_it_once() {
    let dir = tempfile::tempdir().unwrap();
    let (app, cli) = (core(dir.path(), false).await, core(dir.path(), false).await);
    let server = release_server(ARCHIVE, &fake_archive(ARCHIVE), None).await;
    point_to(&app, &server).await;
    let (_, public) = test_key();
    let keys = [public.as_str()];
    let (a, b) = tokio::join!(
        app.install_horizon_build_with("latest", false, Some(ARCHIVE), &keys),
        cli.install_horizon_build_with("latest", false, Some(ARCHIVE), &keys),
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(a.already_installed != b.already_installed, "{a:?}\n{b:?}");
    for install in [a, b] {
        assert!(install.build.unwrap().dir.join("horizon-client").is_file());
    }
    let archive = format!("/dl/{ARCHIVE}");
    let requests = server.received_requests().await.unwrap();
    let downloads = requests.iter().filter(|r| r.url.path() == archive).count();
    assert_eq!(downloads, 1);
}

/// An install dropped while it unpacks neither breaks the next one nor leaves anything behind.
#[tokio::test]
async fn an_install_dropped_while_unpacking_leaves_the_build_whole() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let server = release_server(ARCHIVE, &fake_archive(ARCHIVE), None).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();
    let keys = [public.as_str()];
    let builds = dir.path().join("horizon/builds");
    let unpacking = async {
        while !builds.exists() || names(&builds).is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        _ = core.install_horizon_build_with("latest", false, Some(ARCHIVE), &keys) => {}
        () = unpacking => {}
    }
    let next = core
        .install_horizon_build_with("latest", false, Some(ARCHIVE), &keys)
        .await
        .unwrap();
    assert!(next.already_installed);
    let json = format!("{}.json", next.tag);
    assert_eq!(names(&builds), [next.tag, json]);
    assert!(names(&dir.path().join("horizon/downloads")).is_empty());
}

/// Shard is killed while it unpacks a build: a later start deletes the archive and what was
/// unpacked, and leaves the installed builds alone.
#[tokio::test]
async fn an_install_killed_while_unpacking_is_swept_by_a_later_start() {
    let dir = tempfile::tempdir().unwrap();
    let live = core(&dir.path().join("live"), false).await;
    let server = release_server(ARCHIVE, &fake_archive(ARCHIVE), None).await;
    point_to(&live, &server).await;
    let (_, public) = test_key();
    let keys = [public.as_str()];
    let (horizon, killed) = (dir.path().join("live/horizon"), dir.path().join("killed"));
    let builds = horizon.join("builds");
    let unpacking = async {
        while !builds.exists() || names(&builds).is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        // What the disk has if Shard is killed now.
        let copied = std::process::Command::new("cp")
            .arg("-R")
            .arg(&horizon)
            .arg(dir.path().join("cut"))
            .status();
        assert!(copied.is_ok());
    };
    tokio::select! {
        _ = live.install_horizon_build_with("latest", false, Some(ARCHIVE), &keys) => {}
        () = unpacking => {}
    }
    let left = |sub: &str| names(&killed.join("horizon").join(sub));
    std::fs::create_dir_all(&killed).unwrap();
    std::fs::rename(dir.path().join("cut"), killed.join("horizon")).unwrap();
    assert!(left("builds")[0].ends_with(".tmp"), "{:?}", left("builds"));
    assert_eq!(left("downloads").len(), 1);
    std::fs::create_dir(killed.join("horizon/builds/installed")).unwrap();

    // Days later, another start.
    let old = std::process::Command::new("find")
        .arg(killed.join("horizon"))
        .args(["-exec", "touch", "-t", "202001010000", "{}", "+"])
        .status();
    assert!(old.unwrap().success());
    core(&killed, true).await;
    assert_eq!(
        (left("builds"), left("downloads")),
        (vec!["installed".to_owned()], vec![])
    );
}

/// Dates everything in `dir` years ago.
fn age(dir: &Path) {
    let old = std::process::Command::new("find")
        .arg(dir)
        .args(["-exec", "touch", "-t", "202001010000", "{}", "+"])
        .status();
    assert!(old.unwrap().success());
}

/// The computer slept for days halfway through an install, or the folder is a link to one of the
/// person: only what an install that was killed left is deleted.
#[tokio::test]
async fn the_sweep_leaves_what_is_in_use_and_what_is_not_of_shard() {
    let dir = tempfile::tempdir().unwrap();
    let first = core(dir.path(), true).await;
    let horizon = dir.path().join("horizon");
    let (downloads, builds) = (horizon.join("downloads"), horizon.join("builds"));
    let archive = format!("nightly-1-{ARCHIVE}");
    std::fs::create_dir_all(builds.join(".nightly-1.0badf00d.tmp")).unwrap();
    std::fs::create_dir_all(builds.join(".mine.tmp")).unwrap();
    std::fs::create_dir_all(downloads.join("photos")).unwrap();
    let mine = ["holidays.zip", ARCHIVE, "my-horizon-notes.zip"];
    for name in mine.iter().chain([&archive.as_str()]) {
        std::fs::write(downloads.join(name), "x").unwrap();
    }
    age(&horizon);
    let left = || {
        let mut all = [names(&downloads), names(&builds)].concat();
        all.sort();
        all
    };
    let all = left();

    let turn = first.horizon_build_turn("nightly-1").await;
    core(dir.path(), true).await;
    assert_eq!(left(), all, "an install is using it");

    drop(turn);
    core(dir.path(), true).await;
    let mut kept = vec![".mine.tmp", "photos"];
    kept.extend(mine);
    kept.sort();
    assert_eq!(left(), kept);
}

#[tokio::test]
async fn of_two_imports_with_the_same_tag_at_once_only_one_goes_in() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let src = tempfile::tempdir().unwrap();
    fake_build(src.path());
    let import = || core.import_horizon_build(src.path(), Some("mine".into()), false);
    let (a, b) = tokio::join!(import(), import());
    let (good, bad) = if a.is_ok() { (a, b) } else { (b, a) };
    assert!(good.unwrap().dir.join("horizon-client").is_file());
    assert_eq!(bad.unwrap_err().kind(), "invalid_input");
}

#[tokio::test]
async fn sin_la_firma_de_horizon_no_se_instala() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let archive = release::platform_archive().expect("Horizon ships for this platform");
    let server = release_server(archive, &fake_archive(archive), None).await;
    point_to(&core, &server).await;
    // Signed with the test key, verified with Horizon's real one.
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
    let good = fake_archive(ARCHIVE);
    let mut bad = good.clone();
    bad.extend_from_slice(b"basura");
    // The signed list is the one of the good archive; the server gives another.
    use sha2::Digest;
    let sums = format!("{}  {ARCHIVE}\n", hex::encode(sha2::Sha256::digest(&good)));
    let server = release_server(ARCHIVE, &bad, Some(&sums)).await;
    point_to(&core, &server).await;
    let (_, public) = test_key();
    let err = core
        .install_horizon_build_with("latest", false, Some(ARCHIVE), &[&public])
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

    // Without a Microsoft account it is neither prepared nor launched.
    core.add_offline_account("Alex").await.unwrap();
    let err = core
        .prepare_horizon(&build.tag, None, false)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "microsoft_required");
    // Also with `--dry-run`: the account is checked before anything else.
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

    // With the resources up to date (`--check` passes) no account is needed.
    let out = core.horizon_prepared_dir(&build.tag).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("ok"), "").unwrap();
    let report = core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(report.up_to_date);
}

/// Puts on disk everything that `prepare_horizon` asks for before launching
/// `horizon-prepare --prepare`: Microsoft account, Minecraft 26.3, Java 25 and the server
/// jar.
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
        extra: Default::default(),
    };
    let file = serde_json::json!({"schema": 1, "active": account.id, "accounts": [account]});
    std::fs::write(core.paths().accounts_file(), file.to_string()).unwrap();

    // Minecraft 26.3 (JSON and jar), Java 25 and the server jar, already on disk.
    let vanilla = core.paths().versions_dir().join("26.3");
    std::fs::create_dir_all(&vanilla).unwrap();
    std::fs::write(
        vanilla.join("26.3.json"),
        r#"{"id":"26.3","assetIndex":{"id":"x","url":"https://x/i.json"},"downloads":{
            "client":{"url":"https://x/client.jar","sha1":"74457fb7976d21da80da959849ab11ed34a28e52","size":4},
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

/// With `offline`, even if Minecraft, Java and the server jar are on disk,
/// `horizon-prepare --prepare` (a third-party program, which could open connections) is
/// not run.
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

    // `--check` does not pass and `--prepare`, if it were run, leaves a marker.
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

    // Without running anything: `--dry-run` keeps working without network.
    let report = core.prepare_horizon(&build.tag, None, true).await.unwrap();
    assert!(report.dry_run && !report.up_to_date);
    assert!(!marker.exists());
}

/// With `offline`, `--launch-api` and `--check` do run (they are the local modes of
/// `horizon-prepare`, documented in `docs/cli-json.md`) and return what the program says;
/// `--prepare` is still not run. Each mode leaves its own marker.
#[tokio::test]
async fn offline_si_ejecuta_check_y_launch_api() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), true).await;
    let launch = dir.path().join("launch-api-lanzado");
    let check = dir.path().join("check-lanzado");
    let prepare = dir.path().join("prepare-lanzado");

    // `--check` passes if `<output>/ok` exists.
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

    // Registering the build asks both programs for `--launch-api`.
    let build = core
        .import_horizon_build(&local, None, false)
        .await
        .unwrap();
    assert!(launch.exists(), "con offline no se ejecutó --launch-api");
    assert_eq!(build.info.minecraft, "26.3");
    assert_eq!(build.info.java_major, 25);

    // The same through the public path of the probe, and with the same response.
    std::fs::remove_file(&launch).unwrap();
    let info = core.probe_horizon(&build.dir).await.unwrap();
    assert!(launch.exists(), "con offline no se ejecutó --launch-api");
    assert_eq!(info, build.info);

    // `--check` runs and its result arrives as is, in both directions.
    assert!(!core.horizon_prepared(&build).await.unwrap());
    assert!(check.exists(), "con offline no se ejecutó --check");
    let out = core.horizon_prepared_dir(&build.tag).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("ok"), "").unwrap();
    std::fs::remove_file(&check).unwrap();
    assert!(core.horizon_prepared(&build).await.unwrap());
    assert!(check.exists(), "con offline no se ejecutó --check");

    // Contrast: `--prepare` is not launched (`--check` has to say no first).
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
                extra: Default::default(),
            },
        })
        .await
        .unwrap_err();
    assert_eq!(err.kind(), "version_not_found");
}

/// Imports the fake build (Minecraft 26.3) and creates a Horizon instance with it.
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

    // Creating with another mc: it is rejected (the build rules).
    let nueva = |mc: &str| NewInstance {
        name: "otra".into(),
        game: GameVersion {
            mc: mc.into(),
            loader: LoaderKind::Horizon,
            loader_version: Some(build.tag.clone()),
            extra: Default::default(),
        },
    };
    let err = core.create_instance(nueva("1.8.9")).await.unwrap_err();
    assert_eq!(err.kind(), "invalid_input");
    core.create_instance(nueva("26.3")).await.unwrap();

    // Changing mc by hand, pointing to a build that is not there, or switching to Horizon
    // without a build.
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

    // None of that was saved, and the build update (which changes both at once) is still
    // valid.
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

/// Mojang republished the 26.3 JSON (17-Dec-2026, `8a56e718…`) and the nightly of 13-Dec
/// only knows the earlier ones: `horizon-prepare` rejected Shard's and the instance did
/// not start (`horizon_prepare_failed`). Now the JSON pinned by its `research-lock.json`
/// is passed to it with `--version-json`, with the libraries it asks for and are missing;
/// if Shard's is already one of theirs, nothing is passed.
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
    // Without 26.3 in the cache manifest: the local JSON is valid, no network.
    core.http()
        .seed_cache(
            crate::meta::MANIFEST_URL,
            r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#,
        )
        .await;

    // A library that only the pinned JSON asks for (the lwjgl-freetype one changed between
    // republications), served with its SHA-1.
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
    // The pinned JSON already downloaded from piston-meta (the URL is fixed; its SHA-1 is
    // checked).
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

    // The lock does not know Shard's JSON: the pinned one goes, with its library.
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
    // Shard's is not touched: the 26.3 Java instances use it.
    assert_eq!(sha1_hex(&std::fs::read(&nuestro).unwrap()), nuestro_sha1);

    // If the lock accepts Shard's JSON (republished or not), nothing is changed.
    lock(&[&nuestro_sha1]);
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(!args(&core).contains("--version-json"));

    // A lock for another version, or one that is not understood: `horizon-prepare` decides,
    // as before.
    std::fs::write(
        build.dir.join("research-lock.json"),
        r#"{"minecraft":{"version":"26.4.1","manifest_sha1":"2e78ccd27d8b41f8450ba452a9d47689ee544578"}}"#,
    )
    .unwrap();
    core.prepare_horizon(&build.tag, None, false).await.unwrap();
    assert!(!args(&core).contains("--version-json"));

    // A build whose `--launch-api` does not list `--version-json` never receives it.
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

/// `horizon-prepare` checks the SHA-1 of each Minecraft file: one that is damaged but keeps its
/// size is downloaded again before running it, or it would refuse it every time.
#[tokio::test]
async fn preparing_replaces_a_damaged_minecraft_file_of_the_right_size() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let (build, _) = instancia_horizon(&core, dir.path()).await;
    dejar_todo_local_para_preparar(&core, dir.path()).await;
    core.http()
        .seed_cache(
            crate::meta::MANIFEST_URL,
            r#"{"latest":{"release":"x","snapshot":"x"},"versions":[]}"#,
        )
        .await;

    // Mojang serves the good jar; the one on disk has its size and other bytes.
    let (good, damaged) = (b"good jar", b"\0\0\0\0\0\0\0\0");
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/client.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(good.to_vec()))
        .mount(&server)
        .await;
    let json = core.paths().versions_dir().join("26.3/26.3.json");
    let mut version: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
    version["downloads"]["client"] = serde_json::json!({
        "url": format!("{}/client.jar", server.uri()),
        "sha1": crate::testutil::sha1_hex(good),
        "size": good.len(),
    });
    std::fs::write(&json, version.to_string()).unwrap();
    let jar = core.paths().versions_dir().join("26.3/26.3.jar");
    std::fs::write(&jar, damaged).unwrap();

    // Like the real one, `horizon-prepare` does not take a jar that is not the one it knows.
    write_exe(
        &build.dir.join("horizon-prepare"),
        r#"#!/bin/sh
out=""; mc=""; prev=""
for a in "$@"; do
  [ "$prev" = "--output" ] && out="$a"
  [ "$prev" = "--minecraft-dir" ] && mc="$a"
  prev="$a"
done
case "$1" in
  --check) [ -f "$out/ok" ] ;;
  --prepare)
    grep -q "good jar" "$mc/versions/26.3/26.3.jar" || {
      echo '{"error": "26.3.jar: checksum mismatch"}'; exit 1
    }
    mkdir -p "$out"; touch "$out/ok" ;;
esac
"#,
    );

    let report = core.prepare_horizon(&build.tag, None, false).await;
    assert!(report.is_ok(), "{:?}", report.err());
    assert_eq!(std::fs::read(&jar).unwrap(), good);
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

    // Adding from files: the type comes from the extension.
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
    // The files are still there: only which one is loaded changes.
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

/// The newest build can be of another Minecraft, and a world opened there does not go back: there
/// is a backup from before, as in every other version change.
#[tokio::test]
async fn updating_horizon_makes_a_backup_first() {
    let Some(archive) = release::platform_archive() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let (_, instance) = instancia_horizon(&core, dir.path()).await;
    let game = core.instance_game_dir(&instance.id).unwrap();
    std::fs::create_dir_all(game.join("saves/Aldea")).unwrap();
    std::fs::write(game.join("saves/Aldea/level.dat"), "x").unwrap();
    // The newest one is on disk, for another Minecraft: nothing to download.
    let server = release_server(archive, b"not downloaded", None).await;
    point_to(&core, &server).await;
    let newest = dir.path().join("nightly-2026-12-04-abc1234");
    fake_build(&newest);
    for exe in ["horizon-client", "horizon-prepare"] {
        let path = newest.join(exe);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        write_exe(&path, &text.replace("\"26.3\"", "\"26.4\""));
    }
    core.import_horizon_build(&newest, None, false)
        .await
        .unwrap();

    let plan = core
        .update_horizon_instance(&instance.id, true)
        .await
        .unwrap();
    assert!(plan.updated);
    assert_eq!(
        (plan.mc_from.as_str(), plan.mc_to.as_deref()),
        ("26.3", Some("26.4"))
    );
    assert!(core.list_backups(&instance.id).await.unwrap().is_empty());

    let done = core
        .update_horizon_instance(&instance.id, false)
        .await
        .unwrap();
    assert_eq!(
        core.get_instance(&instance.id).await.unwrap().game.mc,
        "26.4"
    );
    let backups = core.list_backups(&instance.id).await.unwrap();
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(done.backup.unwrap().id, backups[0].id);
    core.restore_backup(
        &instance.id,
        &backups[0].id,
        crate::backup::RestoreMode::Full,
    )
    .await
    .unwrap();
    assert_eq!(
        core.get_instance(&instance.id).await.unwrap().game.mc,
        "26.3"
    );

    // On the newest one already: nothing to do, no backup.
    core.update_horizon_instance(&instance.id, false)
        .await
        .unwrap();
    let before = core.list_backups(&instance.id).await.unwrap().len();
    let again = core
        .update_horizon_instance(&instance.id, false)
        .await
        .unwrap();
    assert!(!again.updated);
    assert_eq!(core.list_backups(&instance.id).await.unwrap().len(), before);
}

/// A power cut right after an install could leave a program of the build empty, with its JSON
/// whole. That build is not installed: installing it again downloads it.
#[tokio::test]
async fn a_build_left_empty_by_a_power_cut_is_installed_again() {
    let dir = tempfile::tempdir().unwrap();
    let server = release_server(ARCHIVE, &fake_archive(ARCHIVE), None).await;
    let (_, public) = test_key();
    let core = core(dir.path(), false).await;
    point_to(&core, &server).await;
    let install = async |wanted| {
        core.install_horizon_build_with(wanted, false, Some(ARCHIVE), &[&public])
            .await
            .unwrap()
    };
    let build = install("latest").await.build.unwrap();
    assert!(install("latest").await.already_installed);

    for (program, wanted) in [
        ("horizon-client", "latest"),
        ("horizon-prepare", build.tag.as_str()),
    ] {
        std::fs::write(build.dir.join(program), b"").unwrap();
        assert!(core.horizon_builds().await.unwrap().is_empty(), "{program}");
        assert!(!install(wanted).await.already_installed, "{program}");
        core.probe_horizon(&build.dir).await.unwrap();
    }
}

/// The data folder came from another computer: through a disk that keeps no execute permission, or
/// from another system. Its build does not run here: installing or importing it again replaces it.
#[tokio::test]
async fn a_build_that_does_not_run_on_this_computer_is_installed_again() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let server = release_server(ARCHIVE, &fake_archive(ARCHIVE), None).await;
    let (_, public) = test_key();
    let core = core(dir.path(), false).await;
    point_to(&core, &server).await;
    let install = async |wanted| {
        core.install_horizon_build_with(wanted, false, Some(ARCHIVE), &[&public])
            .await
            .unwrap()
    };
    let build = install("latest").await.build.unwrap();
    let tag = build.tag.as_str();
    let local = tempfile::tempdir().unwrap();
    fake_build(local.path());
    let import = || core.import_horizon_build(local.path(), Some(tag.into()), false);

    for case in ["no execute permission", "another system"] {
        let break_it = |program: &str| {
            let path = build.dir.join(program);
            if case == "another system" {
                // Neither Linux nor macOS runs a program that starts like this one.
                std::fs::write(path, [0x7f, 0, 0, 0].repeat(1024)).unwrap();
            } else {
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
        };
        for (program, wanted) in [("horizon-client", "latest"), ("horizon-prepare", tag)] {
            break_it(program);
            let again = install(wanted).await;
            assert!(!again.already_installed, "{case}, {program}");
            core.probe_horizon(&build.dir).await.unwrap();
            assert!(install(wanted).await.already_installed, "{case}, {program}");
        }
        break_it("horizon-client");
        import().await.unwrap();
        core.probe_horizon(&build.dir).await.unwrap();
        assert_eq!(import().await.unwrap_err().kind(), "invalid_input");
    }
}

/// An instance played on a build for Minecraft 26.3, with a world, when the latest nightly is
/// already for 26.4.1 (installed with `horizon install`, so `latest` only asks for the list).
async fn played_before_a_new_minecraft(core: &Core, dir: &Path) -> (Instance, MockServer) {
    let (_, instance) = instancia_horizon(core, dir).await;
    let world = core.instance_game_dir(&instance.id).unwrap();
    std::fs::create_dir_all(world.join("saves/World")).unwrap();
    std::fs::write(world.join("saves/World/level.dat"), "26.3").unwrap();

    let new = dir.join("nightly-2026-12-04-abc1234");
    fake_build(&new);
    let on = |text: &str| text.replace(r#""minecraft": "26.3""#, r#""minecraft": "26.4.1""#);
    let client = client_script(&on(api::tests_fixtures::CLIENT));
    let prepare = prepare_script(&on(api::tests_fixtures::PREPARE));
    write_exe(&new.join("horizon-client"), &client);
    write_exe(&new.join("horizon-prepare"), &prepare);
    let build = core.import_horizon_build(&new, None, false).await.unwrap();
    assert_eq!(build.info.minecraft, "26.4.1");
    let archive = release::platform_archive().unwrap();
    let server = release_server(archive, b"not downloaded", None).await;
    point_to(core, &server).await;
    (instance, server)
}

/// Another Minecraft converts the worlds for good: `horizon update` makes a backup first, like
/// `instance update-loader` and the version change.
#[tokio::test]
async fn an_update_to_another_minecraft_makes_a_backup_first() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let (instance, _server) = played_before_a_new_minecraft(&core, dir.path()).await;

    let r = core
        .update_horizon_instance(&instance.id, false)
        .await
        .unwrap();
    assert!(r.updated);
    let now = core.get_instance(&instance.id).await.unwrap();
    assert_eq!(now.game.mc, "26.4.1");
    let backups = core.list_backups(&instance.id).await.unwrap();
    assert_eq!(backups.len(), 1, "no backup from before the update");
    let backup = r.backup.unwrap();
    assert_eq!(backup.id, backups[0].id);

    // The backup gives back the world and the build it was played on.
    let level = core.instance_game_dir(&instance.id).unwrap();
    let level = level.join("saves/World/level.dat");
    std::fs::write(&level, "26.4.1").unwrap();
    core.restore_backup(&instance.id, &backup.id, crate::backup::RestoreMode::Full)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&level).unwrap(), "26.3");
    let back = core.get_instance(&instance.id).await.unwrap();
    assert_eq!(back.game, instance.game);
}

/// With the game open the update is refused and changes nothing, like the other version changes.
#[tokio::test]
async fn an_update_with_the_game_open_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path(), false).await;
    let (instance, _server) = played_before_a_new_minecraft(&core, dir.path()).await;
    let game_dir = core.instance_game_dir(&instance.id).unwrap();
    let game = crate::sessions::tests::juego_con(&game_dir, "echo listo; read _");
    let record = crate::sessions::LaunchRecord {
        started_at: now_secs(),
        pid: Some(game.0.id()),
        running: true,
        ended_at: None,
        stop_requested: false,
        game: None,
        ending: None,
    };
    core.write_launch_record(&instance.id, &record)
        .await
        .unwrap();
    assert!(core.is_instance_running(&instance.id).await);

    let r = core.update_horizon_instance(&instance.id, false).await;
    let now = core.get_instance(&instance.id).await.unwrap();
    assert_eq!(now.game, instance.game, "changed under the open game");
    assert_eq!(r.unwrap_err().kind(), "instance_running");
}
