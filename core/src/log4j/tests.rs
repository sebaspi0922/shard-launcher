use serde_json::{Value, json};

use super::*;
use crate::hosting::{NewHostedServer, ServerKind};
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::launch::LaunchOptions;
use crate::meta::rules::{Features, Platform};
use crate::testutil::{core_un_intento, sha1_hex, zip_bytes};

/// `MessagePatternConverter.newInstance` as the compiler leaves it, among other bytes.
const CLASS: &[u8] = b"\xca\xfe\xba\xbe..\xbb\x00\x06\x59\x2a\x2b\xb7\x00\x07\xb0..";
const LITERAL: &[u8] = b"\xca\xfe\xba\xbe..\xbb\x00\x06\x59\x01\x2b\xb7\x00\x07\xb0..";
const URL: &str = "http://127.0.0.1:9/nothing";

fn log4j_jar(class: &[u8]) -> Vec<u8> {
    zip_bytes(&[
        ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\n"),
        (CONVERTER, class),
        ("log4j2.xml", b"<Configuration/>"),
    ])
}

fn entries(jar: &Path) -> Vec<(String, Vec<u8>)> {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(jar).unwrap()).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            (entry.name().unwrap().into_owned(), bytes)
        })
        .collect()
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn lib_path(version: &str) -> String {
    format!("org/apache/logging/log4j/log4j-core/{version}/log4j-core-{version}.jar")
}

/// Minecraft `mc` as it is on the disk of someone who already played it, with that `log4j-core`,
/// and Mojang's manifest in the cache. Nothing can be downloaded.
async fn installed(core: &Core, mc: &str, log4j: &str, jar: &[u8]) {
    let index = br#"{"objects": {}}"#;
    let file = |bytes: &[u8]| json!({"url": URL, "sha1": sha1_hex(bytes), "size": bytes.len()});
    let mut library = file(jar);
    library["path"] = lib_path(log4j).into();
    let mut assets = file(index);
    assets["id"] = "i".into();
    let version: Value = json!({
        "id": mc, "type": "release", "mainClass": "net.minecraft.client.main.Main",
        "minecraftArguments": "--username ${auth_player_name}",
        "assetIndex": assets,
        "downloads": {"client": file(b"client"), "server": file(jar)},
        "libraries": [{
            "name": format!("org.apache.logging.log4j:log4j-core:{log4j}"),
            "downloads": {"artifact": library},
        }],
    });
    let version = version.to_string();
    let paths = core.paths();
    let dir = paths.versions_dir().join(mc);
    write(&dir.join(format!("{mc}.json")), version.as_bytes());
    write(&dir.join(format!("{mc}.jar")), b"client");
    write(&paths.assets_dir().join("indexes/i.json"), index);
    write(&paths.libraries_dir().join(lib_path(log4j)), jar);
    let manifest = json!({
        "latest": {"release": mc, "snapshot": mc},
        "versions": [{"id": mc, "type": "release", "url": URL, "sha1": sha1_hex(version.as_bytes())}],
    });
    core.http()
        .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
        .await;
}

/// The jar with Log4j that the game starts with, and the rest of its arguments.
async fn game(core: &Core, mc: &str) -> (PathBuf, Vec<String>) {
    let instance = core
        .create_instance(NewInstance {
            name: "Old".into(),
            game: GameVersion {
                mc: mc.into(),
                loader: LoaderKind::Vanilla,
                loader_version: None,
                extra: Default::default(),
            },
        })
        .await
        .unwrap();
    let java = std::env::current_exe().unwrap();
    core.update_instance(&instance.id, |i| i.java.path = Some(java))
        .await
        .unwrap();
    if core.accounts().await.unwrap().accounts.is_empty() {
        core.add_offline_account("Steve").await.unwrap();
    }
    let (_, cmd) = core
        .prepare_launch(&instance.id, &LaunchOptions::default())
        .await
        .unwrap();
    let mut args = cmd.args.clone();
    let cp = args.iter().position(|a| a == "-cp").unwrap();
    let classpath = args.remove(cp + 1);
    let jar = std::env::split_paths(&classpath)
        .find(|p| core_jar_version(p).is_some())
        .unwrap();
    (jar, args)
}

/// A game installed before, without network: its Log4j is the corrected copy, with the same name
/// and everything else in it, and the original stays as Mojang publishes it.
#[tokio::test]
async fn an_affected_game_writes_messages_as_they_are() {
    for (mc, log4j) in [
        ("1.8.9", "2.0-beta9"),
        ("1.12.2", "2.8.1"),
        ("1.17.1", "2.14.1"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        let original = log4j_jar(CLASS);
        installed(&core, mc, log4j, &original).await;
        let (jar, args) = game(&core, mc).await;

        let library = core.paths().libraries_dir().join(lib_path(log4j));
        assert_eq!(jar.file_name(), library.file_name());
        assert_eq!(std::fs::read(&library).unwrap(), original, "{mc}");
        let mut expected = entries(&library);
        expected[1].1 = LITERAL.to_vec();
        assert_eq!(entries(&jar), expected, "{mc}");
        assert!(!args.iter().any(|a| a.contains("log4j")), "{args:?}");

        // The game that is open may have it in use.
        let before = std::fs::metadata(&jar).unwrap().modified().unwrap();
        assert_eq!(game(&core, mc).await.0, jar);
        let after = std::fs::metadata(&jar).unwrap().modified().unwrap();
        assert_eq!(after, before, "written again");
    }
}

#[tokio::test]
async fn a_game_that_is_not_affected_starts_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(dir.path(), true).await;
    installed(&core, "1.18.2", "2.17.0", &log4j_jar(CLASS)).await;
    let (jar, args) = game(&core, "1.18.2").await;
    assert_eq!(jar, core.paths().libraries_dir().join(lib_path("2.17.0")));
    assert!(!args.iter().any(|a| a.contains("log4j")), "{args:?}");
    assert!(!core.paths().log4j_dir().exists());
}

/// Up to 1.17.1 the server's jar carries the class; 1.18 and 1.18.1 carry the library in another
/// jar, and get the argument.
#[tokio::test]
async fn an_affected_server_writes_messages_as_they_are() {
    let nested = zip_bytes(&[(
        "META-INF/libraries/log4j-core-2.14.1.jar",
        &log4j_jar(CLASS),
    )]);
    for (mc, log4j, jar) in [
        ("1.8.9", "2.0-beta9", log4j_jar(CLASS)),
        ("1.18.1", "2.14.1", nested),
        ("1.18.2", "2.17.0", log4j_jar(CLASS)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = core_un_intento(dir.path(), true).await;
        installed(&core, mc, log4j, &jar).await;
        let server = core
            .create_hosted_server(NewHostedServer {
                name: "Friends".into(),
                instance_id: None,
                kind: ServerKind::Vanilla,
                mc: mc.into(),
                loader_version: None,
            })
            .await
            .unwrap();
        let official = core
            .hosted_server_dir(&server.id)
            .unwrap()
            .join("server/server.jar");
        write(&official, &jar);
        // Fabric's translation of the jar, from a start before this.
        let remapped = official.with_file_name(".fabric/remappedJars/minecraft/server.jar");
        write(&remapped, &jar);
        let files = core.java_server_files(&server, "unused").await.unwrap();
        let crate::hosting::java::Entry::Jar(started) = files.entry else {
            panic!("{:?}", files.entry);
        };
        assert_eq!(std::fs::read(&official).unwrap(), jar, "{mc}");
        if mc == "1.8.9" {
            assert_eq!(entries(&started)[1].1, LITERAL);
            assert_eq!(entries(&remapped)[1].1, LITERAL);
            assert!(files.jvm_args.is_empty());
        } else {
            assert_eq!(started, official, "{mc}");
            assert_eq!(std::fs::read(&remapped).unwrap(), jar, "{mc}");
            let flag: &[&str] = if mc == "1.18.1" { &[NO_LOOKUPS] } else { &[] };
            assert_eq!(files.jvm_args, flag, "{mc}");
        }
    }
}

#[test]
fn only_the_known_class_is_touched() {
    assert_eq!(literal_class(CLASS.to_vec()).as_deref(), Some(LITERAL));
    assert_eq!(literal_class(LITERAL.to_vec()), None);
    assert_eq!(literal_class([CLASS, CLASS].concat()), None);
    assert_eq!(literal_class(b"\xca\xfe\xba\xbe".to_vec()), None);
}

#[test]
fn versions_that_read_messages() {
    for v in ["2.0-beta9", "2.0", "2.8.1", "2.11.2", "2.14.1"] {
        assert!(reads_messages(v), "{v}");
    }
    for v in [
        "2.15.0", "2.17.1", "2.26.0", "3.0.0", "1.2.17", "", "2", "x",
    ] {
        assert!(!reads_messages(v), "{v}");
    }
}

/// What `java` prints when it logs a message with a property in it, with those jars.
fn logged(java: &Path, dir: &Path, jars: &[&Path]) -> String {
    // Java 8 brings Nashorn, which saves compiling a class for this.
    let script = dir.join("log.js");
    write(
        &script,
        br#"
            var log = Java.type("org.apache.logging.log4j.LogManager").getLogger("game");
            log.info("One: ${sys:shard.test}");
            log.info("{}", "${sys:shard.test}");
            log.printf(Java.type("org.apache.logging.log4j.Level").INFO, "%s", "${sys:shard.test}");
        "#,
    );
    let out = std::process::Command::new(java)
        .current_dir(dir)
        .arg("-Dshard.test=REPLACED")
        .arg("-cp")
        .arg(std::env::join_paths(jars).unwrap())
        .arg("jdk.nashorn.tools.Shell")
        .arg(&script)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Without the time.
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| format!("{}\n", l.split_once("] ").unwrap().1))
        .collect()
}

/// The jars that Mojang publishes, with the configuration that the game carries: the official ones
/// replace the property and the copies write its name, in the same format.
#[tokio::test]
#[ignore = "red: descarga servidores de Mojang (~120 MB) y, si no hay, Java 8"]
async fn the_real_log4j_writes_messages_as_they_are() {
    let line = |text: &str| {
        format!("[main/INFO]: One: {text}\n[main/INFO]: {text}\n[main/INFO]: {text}\n")
    };
    let dir = tempfile::tempdir().unwrap();
    let core = core_un_intento(&dir.path().join("data"), false).await;
    let java = core.ensure_java(8).await.unwrap().path;
    for mc in ["1.8.9", "1.12.2", "1.16.5", "1.17.1"] {
        let version = core.vanilla_version(mc).await.unwrap();
        let mut tasks: Vec<_> = version
            .libraries
            .iter()
            .filter(|l| l.name.starts_with("org.apache.logging.log4j:log4j-"))
            .map(|l| {
                let lib = l.resolve(&Platform::current(), &Features::new());
                core.library_downloads(&lib).unwrap().remove(0)
            })
            .collect();
        let download = version.downloads.clone().unwrap().server.unwrap();
        tasks.push(crate::download::DownloadTask {
            url: download.url,
            dest: dir.path().join(mc).join("server.jar"),
            sha1: download.sha1,
            size: download.size,
        });
        let mut jars: Vec<_> = tasks.iter().map(|t| t.dest.clone()).collect();
        let verify = crate::download::Verify::Full;
        crate::download::download_all(core.http(), tasks, 3, verify, |_, _| {})
            .await
            .unwrap();
        let mut server = jars.last().unwrap().clone();
        let run = |jars: &[PathBuf]| {
            let jars: Vec<_> = jars.iter().map(PathBuf::as_path).collect();
            logged(&java, &dir.path().join(mc), &jars)
        };
        // The game: its libraries go first. The server's jar adds the configuration.
        assert_eq!(run(&jars), line("REPLACED"), "{mc}");
        assert!(
            core.literal_log_classpath(&mut jars)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(run(&jars), line("${sys:shard.test}"), "{mc}");
        // The server.
        assert_eq!(run(&[server.clone()]), line("REPLACED"), "{mc}");
        assert!(
            core.literal_log_server(&mut server, &version, dir.path())
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(run(&[server]), line("${sys:shard.test}"), "{mc}");
    }
}
