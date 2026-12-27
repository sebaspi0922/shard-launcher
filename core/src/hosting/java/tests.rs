//! Downloads against a local server, the launch command, `server.properties` and the
//! mods that go to the server. Starting a real process is in `tests/servidor_propio.rs`.

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::hosting::{ConsentVia, NewHostedServer};
use crate::testutil::{core_un_intento, sha1_hex, zip_bytes};

const MC: &str = "1.21.4";
const LOADER: &str = "0.16.10";

/// Mojang's manifest (in the cache) and version JSON, and the files they point to,
/// served by `server`. `server_sha1` is what the JSON says `server.jar` hashes to.
async fn mojang(core: &Core, server: &MockServer, server_sha1: &str) {
    let version = json!({
        "id": MC, "type": "release", "mainClass": "net.minecraft.client.main.Main",
        "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
        "downloads": {"server": {
            "url": format!("{}/server.jar", server.uri()),
            "sha1": server_sha1, "size": b"servidor".len(),
        }},
    })
    .to_string();
    Mock::given(method("GET"))
        .and(path(format!("/{MC}.json")))
        .respond_with(ResponseTemplate::new(200).set_body_string(version.clone()))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/server.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"servidor".to_vec()))
        .mount(server)
        .await;
    let manifest = json!({
        "latest": {"release": MC, "snapshot": MC},
        "versions": [{"id": MC, "type": "release",
                      "url": format!("{}/{MC}.json", server.uri()),
                      "sha1": sha1_hex(version.as_bytes())}],
    });
    core.http()
        .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
        .await;
}

/// Fabric's server profile with two libraries on the same local Maven; the loader's
/// sha1 is only in the Maven's `.sha1`, which is not there when `loader_sha1` is `None`.
async fn fabric(server: &MockServer, loader_sha1: Option<&str>) {
    let lib = |name: &str, sha1: &str, size: usize| json!({"name": name, "url": format!("{}/maven/", server.uri()), "sha1": sha1, "size": size});
    let profile = json!({
        "id": format!("fabric-loader-{LOADER}-{MC}"), "inheritsFrom": MC,
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotServer",
        "arguments": {"game": [], "jvm": ["-XX:+UnlockDiagnosticVMOptions"]},
        "libraries": [
            // Like the real profile: the loader's sha1 is only on the Maven.
            json!({"name": format!("net.fabricmc:fabric-loader:{LOADER}"),
                   "url": format!("{}/maven/", server.uri())}),
            lib(&format!("net.fabricmc:intermediary:{MC}"), &sha1_hex(b"intermedio"), b"intermedio".len()),
        ],
    });
    Mock::given(method("GET"))
        .and(path(format!(
            "/v2/versions/loader/{MC}/{LOADER}/server/json"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(profile))
        .mount(server)
        .await;
    let loader_jar = format!("net/fabricmc/fabric-loader/{LOADER}/fabric-loader-{LOADER}.jar");
    if let Some(sha1) = loader_sha1 {
        Mock::given(method("GET"))
            .and(path(format!("/maven/{loader_jar}.sha1")))
            .respond_with(ResponseTemplate::new(200).set_body_string(sha1.to_owned()))
            .mount(server)
            .await;
    }
    for (file, body) in [
        (loader_jar.clone(), &b"cargador"[..]),
        (
            format!("net/fabricmc/intermediary/{MC}/intermediary-{MC}.jar"),
            &b"intermedio"[..],
        ),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/maven/{file}")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
            .mount(server)
            .await;
    }
}

async fn hosted(core: &Core, kind: ServerKind, instance: Option<String>) -> HostedServer {
    core.create_hosted_server(NewHostedServer {
        name: "Con amigos".into(),
        instance_id: instance,
        kind,
        mc: MC.into(),
        loader_version: (kind == ServerKind::Fabric).then(|| LOADER.into()),
    })
    .await
    .unwrap()
}

fn work(core: &Core, server: &HostedServer) -> PathBuf {
    core.hosted_server_dir(&server.id).unwrap().join(WORK_DIR)
}

#[tokio::test]
async fn vanilla_downloads_the_checked_server_jar() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"servidor")).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    let files = core.java_server_files(&server, "unused").await.unwrap();
    let jar = work(&core, &server).join(SERVER_JAR);
    assert_eq!(
        files,
        JavaServerFiles {
            java_major: 21,
            jvm_args: Vec::new(),
            entry: Entry::Jar(jar.clone()),
        }
    );
    assert_eq!(std::fs::read(&jar).unwrap(), b"servidor");
}

#[tokio::test]
async fn a_server_jar_with_another_hash_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"otro")).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    let e = core.java_server_files(&server, "unused").await.unwrap_err();
    assert_eq!(e.kind(), "hash_mismatch", "{e}");
    assert!(!work(&core, &server).join(SERVER_JAR).exists());
}

#[tokio::test]
async fn fabric_downloads_its_libraries_and_starts_with_knot() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"servidor")).await;
    fabric(&mock, Some(&sha1_hex(b"cargador"))).await;
    let server = hosted(&core, ServerKind::Fabric, None).await;
    let meta = format!("{}/v2", mock.uri());
    let files = core.java_server_files(&server, &meta).await.unwrap();
    let libs = core.paths().libraries_dir();
    let classpath = vec![
        libs.join(format!(
            "net/fabricmc/fabric-loader/{LOADER}/fabric-loader-{LOADER}.jar"
        )),
        libs.join(format!(
            "net/fabricmc/intermediary/{MC}/intermediary-{MC}.jar"
        )),
    ];
    let game_jar = work(&core, &server).join(SERVER_JAR);
    assert_eq!(
        files,
        JavaServerFiles {
            java_major: 21,
            jvm_args: vec!["-XX:+UnlockDiagnosticVMOptions".into()],
            entry: Entry::Fabric {
                classpath: classpath.clone(),
                main_class: "net.fabricmc.loader.impl.launch.knot.KnotServer".into(),
                game_jar: game_jar.clone(),
            },
        }
    );
    assert_eq!(std::fs::read(&classpath[0]).unwrap(), b"cargador");
    assert_eq!(std::fs::read(&game_jar).unwrap(), b"servidor");

    let launch = java_launch(Path::new("/java/bin/java"), 3072, &files).unwrap();
    // Rebuilt from its components: on Windows the `/` of the joins above become `\`, as in
    // the paths the code builds.
    let cp = std::env::join_paths(
        classpath
            .iter()
            .map(|p| p.components().collect::<PathBuf>()),
    )
    .unwrap();
    assert_eq!(launch.program, PathBuf::from("/java/bin/java"));
    assert_eq!(
        launch.args,
        [
            "-Xmx3072M".to_owned(),
            "-XX:+UnlockDiagnosticVMOptions".into(),
            format!("-Dfabric.gameJarPath={}", game_jar.display()),
            "-cp".into(),
            cp.to_str().unwrap().into(),
            "net.fabricmc.loader.impl.launch.knot.KnotServer".into(),
            "nogui".into(),
        ]
    );
}

/// The old pre-releases have spaces in their id: in a path they are `%20`, not `+`.
#[tokio::test]
async fn a_version_with_spaces_is_asked_for_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    let mut server = hosted(&core, ServerKind::Fabric, None).await;
    server.mc = "1.14.2 Pre-Release 4".into();
    let _ = core.fabric_server_profile(&server, &mock.uri()).await;
    let asked = mock.received_requests().await.unwrap();
    assert_eq!(
        asked[0].url.path(),
        format!("/versions/loader/1.14.2%20Pre-Release%204/{LOADER}/server/json")
    );
}

#[tokio::test]
async fn a_fabric_library_with_another_hash_fails() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"servidor")).await;
    fabric(&mock, Some(&sha1_hex(b"otro"))).await;
    let server = hosted(&core, ServerKind::Fabric, None).await;
    let meta = format!("{}/v2", mock.uri());
    let e = core.java_server_files(&server, &meta).await.unwrap_err();
    assert_eq!(e.kind(), "hash_mismatch", "{e}");
}

#[tokio::test]
async fn a_fabric_library_with_no_sha1_anywhere_is_not_downloaded() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"servidor")).await;
    fabric(&mock, None).await;
    let server = hosted(&core, ServerKind::Fabric, None).await;
    let meta = format!("{}/v2", mock.uri());
    let e = core.java_server_files(&server, &meta).await.unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert!(e.to_string().contains("fabric-loader"), "{e}");
    let jar_requests = mock
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().ends_with(".jar"))
        .count();
    assert_eq!(jar_requests, 0);
}

#[tokio::test]
async fn start_without_the_eula_downloads_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), false).await;
    let mock = MockServer::start().await;
    mojang(&core, &mock, &sha1_hex(b"servidor")).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    let e = core.start_server(&server.id).await.unwrap_err();
    assert_eq!(e.kind(), "consent_required", "{e}");
    assert!(mock.received_requests().await.unwrap().is_empty());
    assert!(!work(&core, &server).join(SERVER_JAR).exists());
    assert!(!work(&core, &server).join(PROPERTIES).exists());
}

#[tokio::test]
async fn a_taken_port_moves_to_the_next_free_one() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), true).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let server = core
        .update_hosted_server(&server.id, |s| s.port = port)
        .await
        .unwrap();
    let moved = core.free_server_port(server.clone()).await.unwrap();
    assert!(moved.port > port, "{}", moved.port);
    assert_eq!(
        core.hosted_server(&server.id).await.unwrap().port,
        moved.port
    );
    drop(taken);
}

#[tokio::test]
async fn a_start_that_cannot_download_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), true).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    core.accept_server_eula(&server.id, ConsentVia::Ui)
        .await
        .unwrap();
    // Offline, with nothing downloaded: it fails before writing anything.
    let e = core.start_server(&server.id).await.unwrap_err();
    assert_eq!(e.kind(), "offline", "{e}");
    assert!(!work(&core, &server).join("eula.txt").exists());
    assert!(!work(&core, &server).join(PROPERTIES).exists());
}

#[test]
fn shard_sets_its_properties_and_keeps_the_rest() {
    let before = "#Minecraft server properties\n\
                  motd=Hola\n\
                  white-list=false\n\
                  server-port=25565\n\
                  online-mode=false\n\
                  online-mode=false\n";
    let server_like = [
        ("online-mode", "true".to_owned()),
        ("white-list", "true".into()),
        ("server-ip", "127.0.0.1".into()),
        ("server-port", "25566".into()),
    ];
    assert_eq!(
        merge_properties(before, &server_like),
        "#Minecraft server properties\n\
         motd=Hola\n\
         white-list=true\n\
         server-port=25566\n\
         online-mode=true\n\
         server-ip=127.0.0.1\n"
    );
    assert_eq!(
        merge_properties("", &server_like[..1]),
        "online-mode=true\n"
    );
}

fn fabric_mod(id: &str, environment: Option<&str>, depends: &[&str]) -> Vec<u8> {
    let mut meta = json!({"schemaVersion": 1, "id": id, "version": "1.0"});
    if let Some(env) = environment {
        meta["environment"] = Value::from(env);
    }
    let deps: serde_json::Map<String, Value> = depends
        .iter()
        .map(|d| ((*d).to_owned(), json!("*")))
        .collect();
    meta["depends"] = Value::Object(deps);
    zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

fn copy_mods(from: &Path, to: &Path, e4mc: &[String]) -> Result<(Vec<String>, Vec<LeftOutMod>)> {
    let staged = stage_mods(from, to, e4mc)?;
    place_mods(to, &staged.copied)?;
    Ok((staged.copied, staged.left_out))
}

/// The new mods are on the disk before the ones of the server are deleted: after a power cut there
/// would be neither.
#[test]
fn the_new_mods_are_on_the_disk_before_the_old_ones_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(from.join("mod-2.jar"), fabric_mod("m", Some("*"), &[])).unwrap();
    std::fs::write(to.join("mod-1.jar"), fabric_mod("m", Some("*"), &[])).unwrap();
    let staged = stage_mods(&from, &to, &[]).unwrap();
    let synced = crate::fsutil::SYNCED.lock().unwrap().clone();
    assert!(synced.contains(&to.join(NEW_MODS)));
    assert!(to.join("mod-1.jar").exists());
    place_mods(&to, &staged.copied).unwrap();
    assert!(to.join("mod-2.jar").exists() && !to.join("mod-1.jar").exists());
}

#[test]
fn only_mods_that_run_on_the_server_are_copied() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    for (file, bytes) in [
        ("sodium.jar", fabric_mod("sodium", Some("client"), &[])),
        ("lithium.jar", fabric_mod("lithium", Some("*"), &[])),
        ("ledger.jar", fabric_mod("ledger", Some("server"), &[])),
        ("old.jar", fabric_mod("old", None, &[])),
        (
            "e4mc-fabric-6.2.3.jar",
            fabric_mod("e4mc_minecraft", Some("*"), &[]),
        ),
        ("off.jar.disabled", fabric_mod("off", None, &[])),
    ] {
        std::fs::write(from.join(file), bytes).unwrap();
    }
    std::fs::write(to.join("left-from-before.jar"), b"x").unwrap();
    std::fs::write(to.join("notes.txt"), b"x").unwrap();

    let (copied, left_out) = copy_mods(&from, &to, &["e4mc-fabric-6.2.3.jar".into()]).unwrap();
    assert_eq!(copied, ["ledger.jar", "lithium.jar", "old.jar"]);
    assert_eq!(
        left_out,
        [
            LeftOutMod {
                file: "e4mc-fabric-6.2.3.jar".into(),
                reason: LeftOutReason::E4mc,
            },
            LeftOutMod {
                file: "sodium.jar".into(),
                reason: LeftOutReason::ClientOnly,
            },
        ]
    );
    let mut there: Vec<String> = std::fs::read_dir(&to)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    there.sort();
    assert_eq!(there, ["ledger.jar", "lithium.jar", "notes.txt", "old.jar"]);
}

/// The disk fills up while the mods are copied: the server keeps the ones it had, whole and
/// without the new versions next to them. The full disk is a file size limit, which is for the
/// whole process: it is set in a child one. Linux only: on macOS the copy is a clone of the file,
/// which writes no data and never reaches the limit.
#[cfg(target_os = "linux")]
#[test]
fn mods_that_do_not_fit_leave_the_server_as_it_was() {
    const FULL_DISK: &str = "SHARD_TEST_FULL_DISK_SERVER_MODS";
    if std::env::var_os(FULL_DISK).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hosting::java::tests::mods_that_do_not_fit_leave_the_server_as_it_was",
            ])
            .env(FULL_DISK, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        // "1 passed": with another name the child would run nothing and also succeed.
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("api-1.jar"), b"api 1").unwrap();
    std::fs::write(to.join("blocks.jar"), b"blocks 1").unwrap();
    std::fs::write(from.join("api-2.jar"), b"api 2").unwrap();
    std::fs::write(from.join("blocks.jar"), vec![b'x'; 256 * 1024]).unwrap();

    let limit = libc::rlimit {
        rlim_cur: 64 * 1024,
        rlim_max: 64 * 1024,
    };
    // SAFETY: this process only runs this test. Without the handler, the system kills whoever
    // goes over the limit instead of failing the write.
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
        assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
    }
    copy_mods(&from, &to, &[]).unwrap_err();
    let mut there: Vec<_> = std::fs::read_dir(&to)
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| (e.file_name(), e.metadata().unwrap().len()))
        .collect();
    there.sort();
    assert_eq!(there, [("api-1.jar".into(), 5), ("blocks.jar".into(), 8)]);
}

/// The game loads a jar that is a link and Content lists it: the server gets it too.
#[cfg(unix)]
#[test]
fn a_mod_that_is_a_symbolic_link_is_copied() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(from.join("folder.jar")).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    let shared = dir.path().join("shared.jar");
    let lib = fabric_mod("lib", None, &[]);
    std::fs::write(&shared, &lib).unwrap();
    std::os::unix::fs::symlink(&shared, from.join("lib.jar")).unwrap();
    std::os::unix::fs::symlink(dir.path().join("gone"), from.join("broken.jar")).unwrap();
    // The one that the server already had is not a leftover.
    std::fs::write(to.join("lib.jar"), b"x").unwrap();

    let (copied, left_out) = copy_mods(&from, &to, &[]).unwrap();
    assert_eq!((copied, left_out), (vec!["lib.jar".to_owned()], Vec::new()));
    let there = to.join("lib.jar");
    assert!(!there.is_symlink());
    assert_eq!(std::fs::read(&there).unwrap(), lib);

    // The disk of the link is not there: that is not a mod that the person removed.
    std::fs::remove_file(&shared).unwrap();
    let e = copy_mods(&from, &to, &[]).unwrap_err();
    assert!(e.to_string().contains("lib.jar"), "{e}");
    assert_eq!(std::fs::read(&there).unwrap(), lib);
}

/// An old jar that cannot be deleted (open in another program on Windows; here, a folder) is an
/// error, but the server already has the new mods.
#[test]
fn an_old_mod_that_cannot_be_deleted_does_not_hold_the_new_ones() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(to.join("stuck.jar")).unwrap();
    std::fs::write(to.join("blocks-1.jar"), b"old").unwrap();
    std::fs::write(from.join("blocks-2.jar"), b"new").unwrap();

    let e = copy_mods(&from, &to, &[]).unwrap_err();
    assert!(e.to_string().contains("stuck.jar"), "{e}");
    assert_eq!(std::fs::read(to.join("blocks-2.jar")).unwrap(), b"new");
}

/// Without capitals on the disk (macOS, Windows), the new jar has the name of the old one, which
/// is no leftover then.
#[test]
fn a_mod_that_only_changed_the_capitals_of_its_name_stays() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::create_dir_all(&to).unwrap();
    std::fs::write(to.join("Sodium-Extra.jar"), b"old").unwrap();
    std::fs::write(from.join("sodium-extra.jar"), b"new").unwrap();

    copy_mods(&from, &to, &[]).unwrap();
    let there: Vec<_> = std::fs::read_dir(&to)
        .unwrap()
        .map(|e| std::fs::read(e.unwrap().path()).unwrap())
        .collect();
    assert_eq!(there, [b"new"]);
}

#[test]
fn a_server_mod_that_needs_a_client_only_one_copies_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("mods"), dir.path().join("server/mods"));
    std::fs::create_dir_all(&from).unwrap();
    std::fs::write(
        from.join("menu.jar"),
        fabric_mod("modmenu", Some("client"), &[]),
    )
    .unwrap();
    std::fs::write(
        from.join("addon.jar"),
        fabric_mod("addon", None, &["modmenu"]),
    )
    .unwrap();
    let e = copy_mods(&from, &to, &[]).unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
    assert!(e.to_string().contains("addon.jar"), "{e}");
    assert!(!to.exists());
}

#[tokio::test]
async fn the_server_game_follows_the_instance_loader() {
    use crate::instance::{GameVersion, NewInstance};
    let dir = tempfile::tempdir().unwrap();
    let core = crate::testutil::core(dir.path()).await;
    let make = |name: &str, loader: LoaderKind| NewInstance {
        name: name.into(),
        game: GameVersion {
            mc: MC.into(),
            loader,
            loader_version: (loader == LoaderKind::Fabric).then(|| LOADER.into()),
            extra: Default::default(),
        },
    };
    let fabric = core
        .create_instance(make("Tela", LoaderKind::Fabric))
        .await
        .unwrap();
    let quilt = core
        .create_instance(make("Colcha", LoaderKind::Quilt))
        .await
        .unwrap();

    let plan = core
        .plan_server(&fabric.id, ServerGame::Same, None, Some("  "))
        .await
        .unwrap();
    assert_eq!(
        (
            plan.kind,
            plan.loader_version.as_deref(),
            plan.name.as_str()
        ),
        (ServerKind::Fabric, Some(LOADER), "Tela")
    );
    let plan = core
        .plan_server(&fabric.id, ServerGame::Vanilla, None, None)
        .await
        .unwrap();
    assert_eq!(
        (plan.kind, plan.loader_version),
        (ServerKind::Vanilla, None)
    );

    let e = core
        .plan_server(&quilt.id, ServerGame::Same, None, None)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
    let plan = core
        .plan_server(&quilt.id, ServerGame::Vanilla, None, None)
        .await
        .unwrap();
    assert_eq!(plan.kind, ServerKind::Vanilla);
    let e = core
        .plan_server(&fabric.id, ServerGame::Same, Some("No existe"), None)
        .await
        .unwrap_err();
    assert_eq!(e.kind(), "invalid_input", "{e}");
}

/// A creation that is cut (the terminal is closed, the app quits) while it is still making the
/// server leaves the whole server or none: one listed without the world that was asked for would
/// make an empty one on its first start.
#[test]
fn a_cut_creation_leaves_no_server_without_its_world() {
    use crate::testutil::{core, hasta_k_consultas, instance};
    let mut finished = false;
    for k in 1..60 {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let core = rt.block_on(core(dir.path()));
        finished = rt.block_on(async {
            let id = instance(&core, "Survival").await;
            let world = core.instance_game_dir(&id).unwrap().join("saves/Casa");
            std::fs::create_dir_all(&world).unwrap();
            std::fs::write(world.join("level.dat"), b"level").unwrap();
            let plan = core
                .plan_server(&id, ServerGame::Same, Some("Casa"), None)
                .await
                .unwrap();
            hasta_k_consultas(core.create_server(plan), k)
                .await
                .is_some()
        });
        // What was already on its way to the disk ends.
        rt.shutdown_timeout(std::time::Duration::from_secs(10));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let servers = rt.block_on(core.hosted_servers()).unwrap();
        for server in &servers {
            let world = work(&core, server).join("world/level.dat");
            assert!(
                world.is_file(),
                "cut at poll {k}: {} is listed without its world",
                server.id
            );
        }
        // Days later, a start deletes what was left half-made.
        let later = crate::fsutil::now_secs() + 3 * 24 * 3600;
        rt.block_on(core.purge_stale_imports(later));
        let left = std::fs::read_dir(core.paths().hosting_dir());
        assert_eq!(left.map_or(0, Iterator::count), servers.len(), "poll {k}");
        if finished {
            break;
        }
    }
    assert!(finished);
}

/// Made in a hidden folder, a server ends up with its own id everywhere and nothing of that
/// folder. One that fails leaves nothing.
#[tokio::test]
async fn a_server_made_from_an_instance_gets_its_own_id_and_a_failed_one_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let core = crate::testutil::core(dir.path()).await;
    let id = crate::testutil::instance(&core, "Survival").await;
    let world = core.instance_game_dir(&id).unwrap().join("saves/Casa");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), b"level").unwrap();
    let plan = core
        .plan_server(&id, ServerGame::Same, Some("Casa"), None)
        .await
        .unwrap();
    for expected in ["survival", "survival-2"] {
        let made = core.create_server(plan.clone()).await.unwrap();
        assert_eq!(made.server.id, expected);
        assert_eq!(made.mods.server_id, expected);
        let folder = core.hosted_server_dir(expected).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["server", "server.json"]);
        let json = std::fs::read(folder.join("server.json")).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(json["id"], expected);
    }

    std::fs::remove_dir_all(&world).unwrap();
    core.create_server(plan).await.unwrap_err();
    let left = std::fs::read_dir(core.paths().hosting_dir()).unwrap();
    assert_eq!(left.count(), 2);
}

/// A `server.properties` edited by hand in Latin-1 (the encoding that Java's `.properties` have
/// always had, and Notepad's): the server still starts and the text is not changed.
#[tokio::test]
async fn a_latin_1_server_properties_does_not_stop_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), true).await;
    let server = hosted(&core, ServerKind::Vanilla, None).await;
    let work = work(&core, &server);
    let motd = b"motd=Los ni\xf1os\n";
    std::fs::write(work.join(PROPERTIES), motd).unwrap();
    write_properties(&work, &server).await.unwrap();
    let saved = std::fs::read(work.join(PROPERTIES)).unwrap();
    assert!(saved.starts_with(motd), "{saved:?}");
}

/// The instance moved to another Minecraft version or loader: its mods do not run on the server,
/// which stays as it was made, so they do not replace the ones that do.
#[tokio::test]
async fn mods_for_another_version_or_loader_do_not_replace_the_ones_of_the_server() {
    use crate::instance::{GameVersion, NewInstance};
    for (mc, loader) in [("1.20.1", LoaderKind::Fabric), (MC, LoaderKind::NeoForge)] {
        let dir = tempfile::tempdir().unwrap();
        let core = crate::testutil::core(dir.path()).await;
        let made = core.create_instance(NewInstance {
            name: "Survival".into(),
            game: GameVersion {
                mc: MC.into(),
                loader: LoaderKind::Fabric,
                loader_version: Some(LOADER.into()),
                extra: Default::default(),
            },
        });
        let id = made.await.unwrap().id;
        let mods = core.instance_game_dir(&id).unwrap().join(MODS_DIR);
        std::fs::create_dir_all(&mods).unwrap();
        let bytes = fabric_mod("blocks", None, &[]);
        std::fs::write(mods.join("blocks-old.jar"), &bytes).unwrap();
        let plan = core
            .plan_server(&id, ServerGame::Same, None, None)
            .await
            .unwrap();
        let server = core.create_server(plan).await.unwrap().server;

        core.update_instance(&id, |i| {
            i.game.mc = mc.into();
            i.game.loader = loader;
            i.game.loader_version = None;
        })
        .await
        .unwrap();
        std::fs::remove_file(mods.join("blocks-old.jar")).unwrap();
        std::fs::write(mods.join("blocks-new.jar"), &bytes).unwrap();

        let updated = core.sync_server_mods(&server.id).await;
        let there = work(&core, &server).join(MODS_DIR);
        assert_eq!(core.hosted_server(&server.id).await.unwrap().mc, MC);
        assert!(
            there.join("blocks-old.jar").is_file() && !there.join("blocks-new.jar").exists(),
            "a Fabric {MC} server got the mods of {loader:?} {mc}: {updated:?}"
        );
        assert_eq!(updated.unwrap_err().kind(), "invalid_input");
    }
}

/// The instance updated its loader and its new mods ask for that one: the server gets the loader
/// with them. If they are not copied, it keeps the loader too.
#[tokio::test]
async fn the_loader_of_the_instance_goes_to_the_server_with_its_mods() {
    use crate::instance::{GameVersion, NewInstance};
    const NEWER: &str = "0.17.2";
    let dir = tempfile::tempdir().unwrap();
    let core = crate::testutil::core(dir.path()).await;
    let made = core.create_instance(NewInstance {
        name: "Survival".into(),
        game: GameVersion {
            mc: MC.into(),
            loader: LoaderKind::Fabric,
            loader_version: Some(LOADER.into()),
            extra: Default::default(),
        },
    });
    let id = made.await.unwrap().id;
    let mods = core.instance_game_dir(&id).unwrap().join(MODS_DIR);
    std::fs::create_dir_all(&mods).unwrap();
    let asks_for = |loader: &str| {
        let meta = json!({"schemaVersion": 1, "id": "blocks", "version": "1.0.0",
                          "depends": {"fabricloader": format!(">={loader}")}});
        zip_bytes(&[("fabric.mod.json", meta.to_string().as_bytes())])
    };
    std::fs::write(mods.join("blocks-1.jar"), asks_for(LOADER)).unwrap();
    let plan = core
        .plan_server(&id, ServerGame::Same, None, None)
        .await
        .unwrap();
    let server = core.create_server(plan).await.unwrap().server;
    let there = work(&core, &server).join(MODS_DIR);
    let state = async || {
        let files = std::fs::read_dir(&there).unwrap();
        let mut files: Vec<_> = files.map(|e| e.unwrap().file_name()).collect();
        files.sort();
        let server = core.hosted_server(&server.id).await.unwrap();
        (server.loader_version, files)
    };
    let old = (Some(LOADER.to_owned()), vec!["blocks-1.jar".into()]);
    let set_loader = async |version: Option<&str>| {
        core.update_instance(&id, |i| i.game.loader_version = version.map(Into::into))
            .await
            .unwrap();
    };

    // Not played yet with another version: these mods work with the one of the server.
    set_loader(None).await;
    core.sync_server_mods(&server.id).await.unwrap();
    assert_eq!(state().await, old);

    std::fs::remove_file(mods.join("blocks-1.jar")).unwrap();
    std::fs::write(mods.join("blocks-2.jar"), asks_for(NEWER)).unwrap();
    set_loader(Some(NEWER)).await;
    let menu = fabric_mod("menu", Some("client"), &[]);
    std::fs::write(mods.join("menu.jar"), menu).unwrap();
    let addon = mods.join("addon.jar");
    std::fs::write(&addon, fabric_mod("addon", None, &["menu"])).unwrap();
    core.sync_server_mods(&server.id).await.unwrap_err();
    assert_eq!(state().await, old);

    std::fs::remove_file(addon).unwrap();
    core.sync_server_mods(&server.id).await.unwrap();
    let new = vec!["blocks-2.jar".into()];
    assert_eq!(state().await, (Some(NEWER.to_owned()), new.clone()));

    // Not played yet, and the mods refuse the one of the server: the latest, as in the instance.
    core.update_hosted_server(&server.id, |s| s.loader_version = Some(LOADER.into()))
        .await
        .unwrap();
    set_loader(None).await;
    core.sync_server_mods(&server.id).await.unwrap();
    assert_eq!(state().await, (None, new));
}

/// No e4mc goes to a server, wherever it came from and however many there are: in a CurseForge
/// modpack or put in `mods/` by hand it is not recorded as Modrinth's.
#[tokio::test]
async fn every_e4mc_is_left_out() {
    use crate::instance::{GameVersion, NewInstance};
    let dir = tempfile::tempdir().unwrap();
    let core = crate::testutil::core(dir.path()).await;
    let made = core.create_instance(NewInstance {
        name: "Survival".into(),
        game: GameVersion {
            mc: MC.into(),
            loader: LoaderKind::Fabric,
            loader_version: Some(LOADER.into()),
            extra: Default::default(),
        },
    });
    let id = made.await.unwrap().id;
    let mods = core.instance_game_dir(&id).unwrap().join(MODS_DIR);
    std::fs::create_dir_all(&mods).unwrap();
    for (file, mod_id) in [
        ("e4mc-fabric-5.4.0.jar", "e4mc_minecraft"),
        ("e4mc-fabric-6.2.3.jar", "e4mc_minecraft"),
        ("lithium.jar", "lithium"),
    ] {
        std::fs::write(mods.join(file), fabric_mod(mod_id, Some("*"), &[])).unwrap();
    }
    let plan = core
        .plan_server(&id, ServerGame::Same, None, None)
        .await
        .unwrap();
    let made = core.create_server(plan).await.unwrap();
    assert_eq!(made.mods.copied, ["lithium.jar"]);
    assert_eq!(
        made.mods.left_out,
        ["e4mc-fabric-5.4.0.jar", "e4mc-fabric-6.2.3.jar"].map(|file| LeftOutMod {
            file: file.into(),
            reason: LeftOutReason::E4mc,
        })
    );
}

/// With everything already downloaded and checked, a server starts without its sites: Fabric's
/// like Vanilla's.
#[tokio::test]
async fn a_server_that_is_all_on_disk_does_not_need_the_network() {
    for kind in [ServerKind::Vanilla, ServerKind::Fabric] {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), false).await;
        let mock = MockServer::start().await;
        mojang(&core, &mock, &sha1_hex(b"servidor")).await;
        fabric(&mock, Some(&sha1_hex(b"cargador"))).await;
        let server = hosted(&core, kind, None).await;
        let meta = format!("{}/v2", mock.uri());
        let first = core.java_server_files(&server, &meta).await.unwrap();
        core.http().esperar_escrituras().await;

        // The sites are down.
        mock.reset().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&mock)
            .await;
        let down = core.java_server_files(&server, &meta).await;
        assert!(down.is_ok(), "{kind:?}, sites down: {down:?}");
        assert_eq!(down.unwrap(), first);

        let offline = core_un_intento(dir.path(), true).await;
        let files = offline.java_server_files(&server, &meta).await;
        assert!(files.is_ok(), "{kind:?}, --offline: {files:?}");
        assert_eq!(files.unwrap(), first);
    }
}

/// A server that is on but still loading has not opened its port yet: the next one that is
/// started does not get the same.
#[tokio::test]
async fn the_port_of_a_server_that_is_still_loading_is_taken() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), true).await;
    let a = hosted(&core, ServerKind::Vanilla, None).await;
    let b = hosted(&core, ServerKind::Vanilla, None).await;
    // Both have the same port, as every new server does; one that is free on this machine.
    let port = {
        let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        free.local_addr().unwrap().port()
    };
    for id in [&a.id, &b.id] {
        core.update_hosted_server(id, |s| s.port = port)
            .await
            .unwrap();
    }
    // What the supervisor of `a` leaves while its game loads: the lock and the record.
    let folder = core.hosted_server_dir(&a.id).unwrap();
    let lock = std::fs::File::create(folder.join(".run.lock")).unwrap();
    lock.lock().unwrap();
    let record = json!({
        "supervisor_pid": std::process::id(), "started_at": crate::fsutil::now_secs(),
        "server_pid": std::process::id(), "control": folder.join("control.sock"),
        "state": "running", "ready": false,
    });
    std::fs::write(folder.join(".run.json"), record.to_string()).unwrap();
    let on = core.hosted_server_status(&a.id).await.unwrap();
    assert_eq!((on.state, on.ready), (HostState::Running, false), "{on:?}");
    assert!(port_is_free(port), "nobody listens on it yet");

    let b = core.hosted_server(&b.id).await.unwrap();
    let b = core.free_server_port(b).await.unwrap();
    assert_ne!(b.port, port, "both servers would open the same port");
    // A second start of `a` itself does not move it to another port.
    let a = core.hosted_server(&a.id).await.unwrap();
    assert_eq!(core.free_server_port(a).await.unwrap().port, port);
}
