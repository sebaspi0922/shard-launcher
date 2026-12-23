//! Roxy importer against a fake tree that imitates `~/.local/share/.roxy`.
//! The real Roxy is never touched.
//!
//! Unix only: the fake tree uses symbolic links and the assertions
//! compare inodes to check that the content is linked and not copied.
#![cfg(unix)]

mod comun;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use comun::write;
use lcore::import::{ContentIndex, RoxyImportOptions};
use lcore::{Core, Options};
use serde_json::{Value, json};

const SENTINEL: &str = "SENTINEL_TOKEN_DO_NOT_COPY";

struct Env {
    _tmp: tempfile::TempDir,
    roxy: PathBuf,
    data: PathBuf,
    core: Core,
}

fn instance_json(id: &str, name: &str, extra: Value) -> Value {
    let mut base = json!({
        "id": id,
        "name": name,
        "mcVersion": "1.20.1",
        "loaderType": "fabric",
        "loaderVersion": "0.15.0",
        "createdAt": 1_700_000_000,
        "lastPlayed": 1_700_001_000,
        "playtimeSeconds": 3600,
        "iconPath": null,
        "memoryMb": null,
        "jvmArgs": null,
        "resolutionWidth": null,
        "resolutionHeight": null,
        "devMode": false,
        "backupAutoEnabled": false,
        "backupIntervalHours": null,
        "backupMaxCount": null,
        "deletedAt": null
    });
    base.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    base
}

/// Fake Roxy tree with sentinel secrets.
fn build_roxy(root: &Path) {
    write(
        root.join("session.json"),
        format!("{{\"mc_access_token\":\"{SENTINEL}\"}}"),
    );
    write(
        root.join("launcher_account.json"),
        format!("{{\"email\":\"{SENTINEL}\"}}"),
    );
    write(
        root.join("local_settings.json"),
        "{\"closeBehavior\":\"quit\"}",
    );

    let accounts = root.join("game/accounts");

    // Cuenta A: instancia normal.
    let main = accounts.join("acc-a/instances/principal-1700000000");
    let main_json = instance_json(
        "principal-1700000000",
        "Principal",
        json!({
            "memoryMb": 12288,
            "jvmArgs": "-Xmx12G -Xms2G -XX:+UseG1GC -XX:MaxGCPauseMillis=50",
            "resolutionWidth": 1280,
            "resolutionHeight": 720,
            "devMode": true,
            "backupAutoEnabled": true,
            "backupIntervalHours": 72,
            "backupMaxCount": 3,
            "iconPath": "icon.png"
        }),
    );
    write(main.join("instance.json"), main_json.to_string());
    write(main.join("icon.png"), "PNG-FAKE");
    write(main.join("mods/sodium.jar"), "sodium-bytes");
    write(main.join("mods/lithium.jar.disabled"), "lithium-bytes");
    write(main.join("mods/modpack-only.jar"), "mp-bytes");
    write(main.join("config/sodium.json"), "{}");
    write(main.join("saves/Mundo1/level.dat"), "level");
    write(main.join("saves/Mundo1/region/r.0.0.mca"), vec![7u8; 4096]);
    write(main.join("options.txt"), "fov:70");
    write(
        main.join("latest_launch.log"),
        format!("java --accessToken {SENTINEL}"),
    );
    write(main.join("logs/latest.log"), "log");
    write(main.join("crash-reports/crash-1.txt"), "crash");
    write(main.join("backups/backup-1700000100.zip"), "zip-bytes-1");
    write(main.join("backups/backup-1700000200.zip"), "zip-bytes-22");
    write(
        main.join("backups/.backups.json"),
        json!([
            {"id": "backup-1700000100", "createdAt": 1_700_000_150, "sizeBytes": 11,
             "pinned": true, "label": "antes de actualizar", "automatic": false},
            {"id": "backup-1700000200", "createdAt": 1_700_000_260, "sizeBytes": 12,
             "pinned": false, "label": null, "automatic": true},
            {"id": "backup-1700000999", "createdAt": 1, "sizeBytes": 1,
             "pinned": false, "label": null, "automatic": true}
        ])
        .to_string(),
    );
    write(
        main.join(".modrinth_sources.json"),
        json!({
            "mods/sodium.jar": {
                "download_url": "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar",
                "sha1": "aaaa", "project_id": "AANobbMI", "project_name": "Sodium",
                "version_number": "0.5.0", "mod_category": "optimization"
            },
            "mods/lithium.jar.disabled": {
                "download_url": "https://cdn.modrinth.com/data/gvQqBUqZ/versions/y/lithium.jar",
                "sha1": "bbbb", "project_id": "gvQqBUqZ", "project_name": "Lithium",
                "version_number": "0.11.0", "mod_category": null
            },
            "mods/modpack-only.jar": {
                "download_url": null, "sha1": "cccc", "project_id": null,
                "project_name": null, "version_number": null, "mod_category": null
            }
        })
        .to_string(),
    );
    // Links: one inside (kept) and one that escapes to the secret (omitted).
    std::os::unix::fs::symlink("sodium.json", main.join("config/enlace-interior.json")).unwrap();
    std::os::unix::fs::symlink(
        root.join("session.json"),
        main.join("config/enlace-fuga.json"),
    )
    .unwrap();

    // Account A: instance with null values and an icon that points outside.
    let vacia = accounts.join("acc-a/instances/vacia-1700000500");
    let vacia_json = instance_json(
        "vacia-1700000500",
        "Vacía",
        json!({"iconPath": root.join("launcher_account.json")}),
    );
    write(vacia.join("instance.json"), vacia_json.to_string());
    write(vacia.join("options.txt"), "x");

    // Account B: instance in the trash and another with an unknown loader.
    let vieja = accounts.join("acc-b/instances/vieja-1600000000");
    let vieja_json = instance_json(
        "vieja-1600000000",
        "Vieja",
        json!({"deletedAt": 1_650_000_000}),
    );
    write(vieja.join("instance.json"), vieja_json.to_string());
    write(vieja.join("mods/old.jar"), "old");
    let rara = accounts.join("acc-b/instances/rara-1700000900");
    write(
        rara.join("instance.json"),
        instance_json("rara-1700000900", "Rara", json!({"loaderType": "mystery"})).to_string(),
    );

    // Contenido compartido.
    let game = root.join("game");
    write(game.join("libraries/org/lib/1.0/lib-1.0.jar"), "lib-bytes");
    write(
        game.join("libraries/net/other/2.0/other-2.0.jar"),
        "other-bytes",
    );
    write(game.join("assets/indexes/32.json"), "{}");
    write(game.join("assets/objects/ab/abcdef0123"), "asset-object");
    write(game.join("assets/skins/skin.png"), "skin-cache");
    write(game.join("versions/1.20.1/1.20.1.jar"), "client-jar");
    write(game.join("versions/1.20.1/extra.txt"), "no se importa");
    write(game.join("java/25/bin/java"), "java-binary");
    write(game.join("java/25/release"), "JAVA_VERSION=25");
    write(game.join("natives/1.20.1/lwjgl.so"), "natives");
}

async fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let roxy = tmp.path().join(".roxy");
    build_roxy(&roxy);
    env_with(tmp, roxy).await
}

/// The data folder in `tmp`, for the tree already made in `roxy`.
async fn env_with(tmp: tempfile::TempDir, roxy: PathBuf) -> Env {
    let data = tmp.path().join("data");
    let core = Core::open(Options {
        data_dir: Some(data.clone()),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    Env {
        _tmp: tmp,
        roxy,
        data,
        core,
    }
}

fn opts(env: &Env) -> RoxyImportOptions {
    RoxyImportOptions {
        source_root: env.roxy.clone(),
        ..RoxyImportOptions::default()
    }
}

/// Relative paths of everything under `root` (files, folders and links).
fn tree(root: &Path) -> BTreeSet<String> {
    fn go(dir: &Path, root: &Path, out: &mut BTreeSet<String>) {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let path = e.path();
            out.insert(path.strip_prefix(root).unwrap().display().to_string());
            if e.file_type().unwrap().is_dir() {
                go(&path, root, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    go(root, root, &mut out);
    out
}

/// All regular files under `root` (without following links).
fn files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let e = e.unwrap();
            let ft = e.file_type().unwrap();
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                out.push(e.path());
            }
        }
    }
    out
}

fn ino(path: &Path) -> u64 {
    fs::metadata(path).unwrap().ino()
}

#[tokio::test]
async fn dry_run_no_escribe_nada() {
    let env = env().await;
    let before = tree(&env.data);
    let before_src = tree(&env.roxy);

    let mut o = opts(&env);
    o.dry_run = true;
    o.include_trash = true;
    let report = env.core.import_roxy(&o).await.unwrap();
    let plan = env.core.plan_roxy_import(&o).await.unwrap();

    assert_eq!(tree(&env.data), before, "el dry-run escribió en el destino");
    assert_eq!(tree(&env.roxy), before_src, "se modificó el origen");
    assert!(report.imported.is_empty());
    assert_eq!(report.linked_files + report.copied_files, 0);

    let ids: Vec<_> = plan
        .instances
        .iter()
        .map(|i| (i.original_id.as_str(), i.new_id.as_str()))
        .collect();
    assert_eq!(
        ids,
        [
            ("principal-1700000000", "principal"),
            ("vacia-1700000500", "vacia"),
            ("rara-1700000900", ""),
            ("vieja-1600000000", "vieja"),
        ]
    );
    let principal = &plan.instances[0];
    // 12 archivos: mods(3) config(1+1 enlace interior) saves(2) options icon.png logs crash.
    assert_eq!(principal.files, 3 + 2 + 2 + 1 + 1 + 1 + 1);
    assert_eq!(principal.backups, 2);
    assert!(principal.bytes > 4096);
    assert!(
        plan.instances[2]
            .skipped_reason
            .as_deref()
            .unwrap()
            .contains("mystery")
    );
    let motivo = plan.instances[2].skipped_notice.as_ref().unwrap();
    assert_eq!(motivo.kind, "unknown_loader");
    assert_eq!(
        Some(&motivo.message),
        plan.instances[2].skipped_reason.as_ref()
    );
    assert_eq!(plan.shared.libraries_files, 2);
    assert_eq!(plan.shared.assets_files, 2);
    assert_eq!(plan.shared.version_jars, 1);
    assert_eq!(plan.shared.java_majors, [25]);
    assert!(
        plan.warnings
            .messages()
            .any(|w| w.contains("enlace-fuga.json"))
    );
}

#[tokio::test]
async fn importa_instancias_y_contenido() {
    let env = env().await;
    let report = env.core.import_roxy(&opts(&env)).await.unwrap();
    assert_eq!(report.imported, ["principal", "vacia"]);

    // instance.json mapeado.
    let main = env.core.get_instance("principal").await.unwrap();
    assert_eq!(main.name, "Principal");
    assert_eq!(main.game.mc, "1.20.1");
    assert_eq!(main.game.loader.as_str(), "fabric");
    assert_eq!(main.game.loader_version.as_deref(), Some("0.15.0"));
    assert_eq!(main.created_at, 1_700_000_000);
    assert_eq!(main.last_played, Some(1_700_001_000));
    assert_eq!(main.playtime_seconds, 3600);
    assert_eq!(main.java.memory_mb, Some(12288));
    assert_eq!(
        main.java.jvm_args,
        Some(vec![
            "-XX:+UseG1GC".to_owned(),
            "-XX:MaxGCPauseMillis=50".to_owned()
        ])
    );
    assert_eq!(
        (main.window.width, main.window.height),
        (Some(1280), Some(720))
    );
    assert!(main.dev_console);
    assert!(main.backups.auto);
    assert_eq!(
        (main.backups.interval_hours, main.backups.max_count),
        (Some(72), Some(3))
    );
    let from = main.imported_from.unwrap();
    assert_eq!(
        (from.kind.as_str(), from.original_id.as_str()),
        ("roxy", "principal-1700000000")
    );

    let vacia = env.core.get_instance("vacia").await.unwrap();
    assert_eq!(vacia.java.memory_mb, None);
    assert_eq!(vacia.java.jvm_args, None);
    assert_eq!((vacia.window.width, vacia.window.height), (None, None));
    assert!(!vacia.dev_console && !vacia.backups.auto);

    // Game files: copied (different inodes), with exclusions.
    let game = env.core.instance_game_dir("principal").unwrap();
    let src = env
        .roxy
        .join("game/accounts/acc-a/instances/principal-1700000000");
    for rel in [
        "mods/sodium.jar",
        "mods/lithium.jar.disabled",
        "saves/Mundo1/region/r.0.0.mca",
        "options.txt",
        "logs/latest.log",
        "crash-reports/crash-1.txt",
        "icon.png",
    ] {
        assert_eq!(
            fs::read(game.join(rel)).unwrap(),
            fs::read(src.join(rel)).unwrap(),
            "{rel}"
        );
        assert_ne!(
            ino(&game.join(rel)),
            ino(&src.join(rel)),
            "{rel} debe ser copia"
        );
    }
    assert_eq!(
        fs::metadata(game.join("options.txt"))
            .unwrap()
            .modified()
            .unwrap(),
        fs::metadata(src.join("options.txt"))
            .unwrap()
            .modified()
            .unwrap()
    );
    for rel in [
        "instance.json",
        ".modrinth_sources.json",
        "backups",
        "latest_launch.log",
    ] {
        assert!(!game.join(rel).exists(), "{rel} no debe copiarse");
    }
    assert!(
        fs::symlink_metadata(game.join("config/enlace-interior.json"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(
        fs::read_link(game.join("config/enlace-interior.json")).unwrap(),
        Path::new("sodium.json")
    );
    assert!(fs::symlink_metadata(game.join("config/enlace-fuga.json")).is_err());

    // Icon (the null instance's one pointed outside: it is not copied).
    let inst_dir = env.core.instance_dir("principal").unwrap();
    assert_eq!(fs::read(inst_dir.join("icon.png")).unwrap(), b"PNG-FAKE");
    assert!(
        !env.core
            .instance_dir("vacia")
            .unwrap()
            .join("icon.png")
            .exists()
    );

    // content.json.
    let content: ContentIndex =
        serde_json::from_slice(&fs::read(inst_dir.join("content.json")).unwrap()).unwrap();
    assert_eq!(content.schema, 1);
    let raw: Value =
        serde_json::from_slice(&fs::read(inst_dir.join("content.json")).unwrap()).unwrap();
    assert_eq!(
        raw["files"],
        json!([
            {"type": "mod", "file": "lithium.jar", "enabled": false, "source": "modrinth",
             "project_id": "gvQqBUqZ", "project_name": "Lithium", "version_number": "0.11.0",
             "sha1": "bbbb", "url": "https://cdn.modrinth.com/data/gvQqBUqZ/versions/y/lithium.jar",
             "category": null},
            {"type": "mod", "file": "modpack-only.jar", "enabled": true, "source": "unknown",
             "project_id": null, "project_name": null, "version_number": null,
             "sha1": "cccc", "url": null, "category": null},
            {"type": "mod", "file": "sodium.jar", "enabled": true, "source": "modrinth",
             "project_id": "AANobbMI", "project_name": "Sodium", "version_number": "0.5.0",
             "sha1": "aaaa", "url": "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar",
             "category": "optimization"}
        ])
    );
    assert!(
        !env.core
            .instance_dir("vacia")
            .unwrap()
            .join("content.json")
            .exists()
    );

    // Backups: enlazados (mismo inodo) y convertidos.
    let bdir = env.data.join("backups/principal");
    for name in ["backup-1700000100.zip", "backup-1700000200.zip"] {
        assert_eq!(
            ino(&bdir.join(name)),
            ino(&src.join("backups").join(name)),
            "{name}"
        );
    }
    let idx: Value = serde_json::from_slice(&fs::read(bdir.join("backups.json")).unwrap()).unwrap();
    assert_eq!(
        idx,
        json!({"schema": 1, "entries": [
            {"id": "backup-1700000100", "created_at": 1_700_000_150, "size_bytes": 11,
             "pinned": true, "label": "antes de actualizar", "automatic": false},
            {"id": "backup-1700000200", "created_at": 1_700_000_260, "size_bytes": 12,
             "pinned": false, "label": null, "automatic": true}
        ]})
    );
    assert!(!env.data.join("backups/vacia").exists());

    // Contenido compartido: enlaces duros.
    let g = env.roxy.join("game");
    for (rel_src, rel_dst) in [
        (
            "libraries/org/lib/1.0/lib-1.0.jar",
            "libraries/org/lib/1.0/lib-1.0.jar",
        ),
        (
            "libraries/net/other/2.0/other-2.0.jar",
            "libraries/net/other/2.0/other-2.0.jar",
        ),
        ("assets/indexes/32.json", "assets/indexes/32.json"),
        (
            "assets/objects/ab/abcdef0123",
            "assets/objects/ab/abcdef0123",
        ),
        ("versions/1.20.1/1.20.1.jar", "versions/1.20.1/1.20.1.jar"),
    ] {
        assert_eq!(
            ino(&g.join(rel_src)),
            ino(&env.data.join(rel_dst)),
            "{rel_dst}"
        );
    }
    assert!(!env.data.join("assets/skins").exists());
    assert!(!env.data.join("versions/1.20.1/extra.txt").exists());
    assert!(!env.data.join("natives").exists());
    // Java: copia, no enlace.
    let java = env.data.join("java/25/bin/java");
    assert_eq!(fs::read(&java).unwrap(), b"java-binary");
    assert_ne!(ino(&java), ino(&g.join("java/25/bin/java")));
    assert!(
        !env.data.join("java").read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with('.'))
    );

    assert_eq!(report.linked_files, 2 + 2 + 2 + 1);
    assert!(report.copied_files > 0);

    // The sentinel secret does not appear in any file or name of the destination.
    for path in files(&env.data) {
        let bytes = fs::read(&path).unwrap();
        assert!(
            !bytes
                .windows(SENTINEL.len())
                .any(|w| w == SENTINEL.as_bytes()),
            "centinela en {}",
            path.display()
        );
    }
    assert!(!tree(&env.data).iter().any(|p| p.contains("session.json")
        || p.contains("launcher_account")
        || p.contains("latest_launch")));

    // The source stays intact.
    assert!(src.join("latest_launch.log").exists());
    assert!(src.join("instance.json").exists());
}

/// The most play time that fits comes in as it is, and playing more neither overflows nor starts
/// again from zero.
#[tokio::test]
async fn an_extreme_play_time_from_roxy_does_not_overflow() {
    let tmp = tempfile::tempdir().unwrap();
    let roxy = tmp.path().join(".roxy");
    write(
        roxy.join("game/accounts/acc/instances/max-1700000000/instance.json"),
        instance_json(
            "max-1700000000",
            "Max",
            json!({"playtimeSeconds": u64::MAX}),
        )
        .to_string(),
    );
    let env = env_with(tmp, roxy).await;
    let report = env.core.import_roxy(&opts(&env)).await.unwrap();
    assert_eq!(report.imported, ["max"]);
    let inst = env.core.get_instance("max").await.unwrap();
    assert_eq!(inst.playtime_seconds, u64::MAX);
    let inst = env.core.record_play_session("max", 60).await.unwrap();
    assert_eq!(inst.playtime_seconds, u64::MAX);
}

/// An absolute link that points inside the instance keeps working in the copy and does not
/// depend on the source: Roxy can be deleted after importing.
#[tokio::test]
async fn enlace_absoluto_interior_apunta_a_la_copia() {
    let env = env().await;
    let src = env
        .roxy
        .join("game/accounts/acc-a/instances/principal-1700000000");
    std::os::unix::fs::symlink(src.join("config/sodium.json"), src.join("config/abs.json"))
        .unwrap();
    std::os::unix::fs::symlink(src.join("options.txt"), src.join("saves/Mundo1/abs.txt")).unwrap();
    env.core.import_roxy(&opts(&env)).await.unwrap();
    fs::remove_dir_all(&env.roxy).unwrap();

    let game = env.core.instance_game_dir("principal").unwrap();
    assert!(
        fs::symlink_metadata(game.join("config/abs.json"))
            .unwrap()
            .is_symlink()
    );
    assert_eq!(fs::read(game.join("config/abs.json")).unwrap(), b"{}");
    assert_eq!(
        fs::read(game.join("saves/Mundo1/abs.txt")).unwrap(),
        b"fov:70"
    );
}

#[tokio::test]
async fn enlaces_relativos_quedan_dentro_tras_colocar_la_instancia() {
    use std::os::unix::fs::symlink;

    let env = env().await;
    let src = env
        .roxy
        .join("game/accounts/acc-a/instances/principal-1700000000");
    // Leaves the instance and comes back in.
    symlink("../principal-1700000000/options.txt", src.join("opciones")).unwrap();
    // Goes up after an internal link to the root.
    symlink(".", src.join("r")).unwrap();
    symlink("r/../principal-1700000000/config", src.join("cfg")).unwrap();
    // Goes up after a folder that is not copied.
    symlink("../../backups/../saves", src.join("saves/Mundo1/todas")).unwrap();
    // Points to something that is not copied: it is omitted.
    symlink("backups/backup-1700000100.zip", src.join("zip")).unwrap();
    let report = env.core.import_roxy(&opts(&env)).await.unwrap();
    fs::remove_dir_all(&env.roxy).unwrap();

    let game = env.core.instance_game_dir("principal").unwrap();
    let canon = fs::canonicalize(&game).unwrap();
    for (enlace, destino) in [
        ("opciones", "options.txt"),
        ("r", ""),
        ("cfg", "config"),
        ("saves/Mundo1/todas", "saves"),
    ] {
        assert!(
            fs::symlink_metadata(game.join(enlace))
                .unwrap()
                .is_symlink()
        );
        assert_eq!(
            fs::canonicalize(game.join(enlace)).unwrap(),
            canon.join(destino),
            "{enlace}"
        );
    }
    assert!(fs::symlink_metadata(game.join("zip")).is_err());
    assert!(
        report
            .plan
            .warnings
            .iter()
            .any(|w| w.kind == "broken_symlink_skipped" && w.params["path"] == "zip")
    );
    // The copy verification reports no differences.
    assert!(
        !report
            .plan
            .warnings
            .iter()
            .any(|w| w.kind == "copy_mismatch"),
        "{:?}",
        report.plan.warnings
    );
}

#[tokio::test]
async fn la_importacion_emite_progreso_y_termina_con_un_solo_id() {
    use lcore::events::Event;

    let env = env().await;
    let mut rx = env.core.subscribe();
    env.core.import_roxy(&opts(&env)).await.unwrap();
    let mut progreso = BTreeSet::new();
    let mut terminadas = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        match ev {
            Event::Progress { task_id, stage, .. } if stage == "import" => {
                progreso.insert(task_id);
            }
            Event::TaskFinished { task_id, ok, .. } => terminadas.push((task_id, ok)),
            _ => {}
        }
    }
    assert_eq!(terminadas.len(), 1, "{terminadas:?}");
    assert!(terminadas[0].1);
    assert_eq!(progreso, BTreeSet::from([terminadas[0].0]));
}

#[tokio::test]
async fn segunda_ejecucion_no_importa_nada_y_force_reimporta() {
    let env = env().await;
    let first = env.core.import_roxy(&opts(&env)).await.unwrap();
    assert_eq!(first.imported, ["principal", "vacia"]);
    let snapshot = tree(&env.data);

    let second = env.core.import_roxy(&opts(&env)).await.unwrap();
    assert!(second.imported.is_empty());
    assert_eq!(second.linked_files + second.copied_files, 0);
    assert_eq!(
        tree(&env.data),
        snapshot,
        "la segunda ejecución modificó el destino"
    );
    let reasons: Vec<_> = second
        .plan
        .instances
        .iter()
        .map(|i| (i.new_id.as_str(), i.skipped_reason.is_some()))
        .collect();
    assert_eq!(
        reasons,
        [("principal", true), ("vacia", true), ("", true), ("", true)]
    );
    // What is shared is already there: nothing to do.
    assert_eq!(second.plan.shared.libraries_files, 0);
    assert!(second.plan.shared.java_majors.is_empty());

    let mut forced = opts(&env);
    forced.force = true;
    let third = env.core.import_roxy(&forced).await.unwrap();
    assert_eq!(third.imported, ["principal-2", "vacia-2"]);
    let again = env.core.get_instance("principal-2").await.unwrap();
    assert_eq!(
        again.imported_from.unwrap().original_id,
        "principal-1700000000"
    );
    assert!(
        env.core
            .instance_game_dir("principal-2")
            .unwrap()
            .join("mods/sodium.jar")
            .exists()
    );
    assert!(env.data.join("backups/principal-2/backups.json").exists());
    assert_eq!(env.core.list_instances().await.unwrap().len(), 4);
}

#[tokio::test]
async fn papelera_solo_con_include_trash() {
    let env = env().await;
    let plan = env.core.plan_roxy_import(&opts(&env)).await.unwrap();
    let vieja = plan
        .instances
        .iter()
        .find(|i| i.original_id == "vieja-1600000000")
        .unwrap();
    assert!(vieja.skipped_reason.as_deref().unwrap().contains("trash"));
    assert_eq!(vieja.skipped_notice.as_ref().unwrap().kind, "in_roxy_trash");

    let mut o = opts(&env);
    o.include_trash = true;
    let report = env.core.import_roxy(&o).await.unwrap();
    assert_eq!(report.imported, ["principal", "vacia", "vieja"]);
    assert!(
        env.core
            .instance_game_dir("vieja")
            .unwrap()
            .join("mods/old.jar")
            .exists()
    );
}

#[tokio::test]
async fn opciones_skip_backups_logs_y_sin_compartido() {
    let env = env().await;
    let mut o = opts(&env);
    o.skip_backups = true;
    o.skip_logs = true;
    o.link_shared = false;
    let report = env.core.import_roxy(&o).await.unwrap();
    assert_eq!(report.imported, ["principal", "vacia"]);
    assert_eq!(report.plan.instances[0].backups, 0);

    let game = env.core.instance_game_dir("principal").unwrap();
    assert!(!game.join("logs").exists() && !game.join("crash-reports").exists());
    assert!(game.join("mods/sodium.jar").exists());
    assert!(!env.data.join("backups").exists());
    for dir in ["libraries", "assets", "versions", "java"] {
        assert!(!env.data.join(dir).exists(), "{dir}");
    }
}

#[tokio::test]
async fn origen_inexistente_o_solapado_falla() {
    let env = env().await;
    let mut o = opts(&env);
    o.source_root = env.roxy.join("no-existe");
    assert_eq!(
        env.core.import_roxy(&o).await.unwrap_err().kind(),
        "invalid_input"
    );

    // Source that contains the data directory.
    fs::create_dir_all(env.data.join("game")).unwrap();
    o.source_root = env.data.clone();
    assert_eq!(
        env.core.import_roxy(&o).await.unwrap_err().kind(),
        "invalid_input"
    );
}

/// Takes every permission from `path`; `false` if that does not stop this user (root).
fn shut(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
    fs::read_dir(path).is_err()
}

fn open(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

async fn ids(env: &Env) -> Vec<String> {
    let mut ids: Vec<_> = env.core.list_instances().await.unwrap();
    ids.sort_by(|a, b| a.id.cmp(&b.id));
    ids.into_iter().map(|i| i.id).collect()
}

/// A folder that cannot be read, of an instance or of the shared files, leaves out only what it
/// holds, and it is said. Once it can be read, trying again brings what was missing.
#[tokio::test]
async fn una_carpeta_que_no_se_puede_leer_no_deja_fuera_al_resto() {
    let env = env().await;
    let world = env
        .roxy
        .join("game/accounts/acc-a/instances/principal-1700000000/saves");
    let libraries = env.roxy.join("game/libraries/org");
    if !shut(&world) || !shut(&libraries) {
        return;
    }
    let r = env.core.import_roxy(&opts(&env)).await;
    assert_eq!(ids(&env).await, ["vacia"], "{r:?}");
    assert!(env.data.join("versions/1.20.1/1.20.1.jar").exists());
    let r = r.unwrap();
    assert_eq!(r.imported, ["vacia"]);
    let why = r.plan.instances[0].skipped_notice.as_ref().unwrap();
    assert_eq!(why.kind, "unreadable_skipped");
    assert!(why.message.contains(&world.display().to_string()), "{why}");
    assert!(
        r.plan
            .warnings
            .iter()
            .any(|w| w.kind == "unreadable_skipped" && w.message.contains("libraries")),
        "{:?}",
        r.plan.warnings
    );

    open(&world);
    open(&libraries);
    env.core.import_roxy(&opts(&env)).await.unwrap();
    assert_eq!(ids(&env).await, ["principal", "vacia"]);
}

/// What is left out of an instance that does come in is said: later tries skip it.
#[tokio::test]
async fn lo_que_se_queda_fuera_se_avisa() {
    let env = env().await;
    let instances = env.roxy.join("game/accounts/acc-a/instances");
    // Moved to another disk, with a link in its place.
    let moved = env.roxy.parent().unwrap().join("grande");
    write(moved.join("instance.json"), "{}");
    std::os::unix::fs::symlink(&moved, instances.join("grande")).unwrap();
    let plan = env.core.plan_roxy_import(&opts(&env)).await.unwrap();
    let path = instances.join("grande").display().to_string();
    assert!(
        plan.warnings
            .iter()
            .any(|w| w.kind == "symlink_skipped" && w.message.contains(&path)),
        "{:?}",
        plan.warnings
    );
}

/// An instance comes in with all its backups or it does not: later tries skip it, and a backup that
/// could not be read once would never come in. Roxy on another disk: on the same one the zips are
/// linked without being read.
#[tokio::test]
async fn sin_una_de_sus_copias_la_instancia_no_se_da_por_importada() {
    for shut_path in ["backups", "backups/backup-1700000100.zip"] {
        let tmp = tempfile::tempdir().unwrap();
        let other = other_disk(tmp.path());
        let roxy = match &other {
            Some(other) => other.path().join(".roxy"),
            None if shut_path == "backups" => tmp.path().join(".roxy"),
            None => return,
        };
        build_roxy(&roxy);
        let env = env_with(tmp, roxy).await;
        let path = env
            .roxy
            .join("game/accounts/acc-a/instances/principal-1700000000")
            .join(shut_path);
        shut(&path);
        if fs::File::open(&path).is_ok() {
            return;
        }
        let r = env.core.import_roxy(&opts(&env)).await.unwrap();
        assert_eq!(ids(&env).await, ["vacia"], "{shut_path}");
        assert_eq!(r.imported, ["vacia"]);
        assert!(r.failed.is_some(), "{shut_path}");
        let why = r.plan.instances[0].skipped_reason.as_ref().unwrap();
        assert!(why.contains(&path.display().to_string()), "{why}");

        open(&path);
        let r = env.core.import_roxy(&opts(&env)).await.unwrap();
        assert!(r.failed.is_none(), "{:?}", r.failed);
        assert_principal_is_in(&env).await;
    }
}

/// Two processes that import at once: each instance comes in once.
#[tokio::test(flavor = "multi_thread")]
async fn dos_importaciones_a_la_vez_no_traen_nada_dos_veces() {
    let env = env().await;
    let other = Core::open(Options {
        data_dir: Some(env.data.clone()),
        offline: true,
        ..Options::default()
    })
    .await
    .unwrap();
    let opts = opts(&env);
    let (a, b) = tokio::join!(env.core.import_roxy(&opts), other.import_roxy(&opts));
    assert_eq!(ids(&env).await, ["principal", "vacia"]);
    for r in [a, b] {
        assert!(r.is_ok() || r.is_err_and(|e| e.kind() == "import_running"));
    }
}

/// A folder on another disk than `tmp`, if there is one here.
fn other_disk(tmp: &Path) -> Option<tempfile::TempDir> {
    let other = tempfile::tempdir_in("/dev/shm").ok()?;
    let dev = |p: &Path| fs::metadata(p).unwrap().dev();
    (dev(tmp) != dev(other.path())).then_some(other)
}

/// Whether the instance `principal` is whole, with its two backups, and nothing is left halfway.
async fn assert_principal_is_in(env: &Env) {
    assert_eq!(ids(env).await, ["principal", "vacia"]);
    let backups = env.data.join("backups");
    for name in [
        "backup-1700000100.zip",
        "backup-1700000200.zip",
        "backups.json",
    ] {
        assert!(backups.join("principal").join(name).is_file(), "{name}");
    }
    for dir in [backups, env.data.join("instances")] {
        for e in fs::read_dir(dir).unwrap() {
            let name = e.unwrap().file_name().into_string().unwrap();
            assert!(!name.starts_with('.'), "{name} is left over");
        }
    }
}

/// `instances/` or `backups/` may be a link to another disk, where a folder of the data disk cannot
/// be moved to.
#[tokio::test]
async fn las_copias_llegan_con_una_carpeta_en_otro_disco() {
    for linked in ["instances", "backups"] {
        let env = env().await;
        let Some(other) = other_disk(&env.data) else {
            return;
        };
        let _ = fs::remove_dir(env.data.join(linked));
        std::os::unix::fs::symlink(other.path(), env.data.join(linked)).unwrap();
        let r = env.core.import_roxy(&opts(&env)).await.unwrap();
        assert!(r.failed.is_none(), "{linked}: {:?}", r.failed);
        assert_principal_is_in(&env).await;
    }
}

/// A shared file that cannot be read is left out with a warning, and all the rest comes in. Roxy on
/// another disk: on the same one they are linked without being read.
#[tokio::test]
async fn un_archivo_que_no_se_puede_leer_no_deja_fuera_al_resto() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let Some(other) = other_disk(tmp.path()) else {
        return;
    };
    let roxy = other.path().join(".roxy");
    build_roxy(&roxy);
    let env = env_with(tmp, roxy).await;
    let game = env.roxy.join("game");
    let shut = [
        game.join("libraries/net/other/2.0/other-2.0.jar"),
        game.join("java/25/release"),
    ];
    for path in &shut {
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(path).is_ok() {
            return;
        }
    }
    let r = env.core.import_roxy(&opts(&env)).await.unwrap();
    assert!(r.failed.is_none(), "{:?}", r.failed);
    assert_eq!(ids(&env).await, ["principal", "vacia"]);
    for path in &shut {
        assert!(
            r.plan
                .warnings
                .iter()
                .any(|w| w.kind == "unreadable_skipped"
                    && w.message.contains(&path.display().to_string())),
            "{}: {:?}",
            path.display(),
            r.plan.warnings
        );
    }
    // The ones that come after them.
    for path in [
        "libraries/org/lib/1.0/lib-1.0.jar",
        "assets/objects/ab/abcdef0123",
        "versions/1.20.1/1.20.1.jar",
    ] {
        assert!(env.data.join(path).is_file(), "{path}");
    }
    assert_eq!(fs::read_dir(env.data.join("java")).unwrap().count(), 0);
}
