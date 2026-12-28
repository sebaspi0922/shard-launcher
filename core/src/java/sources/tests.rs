//! The change of source with simulated servers and, marked `#[ignore]`, what Azul and
//! Corretto really have.

use std::sync::Arc;
#[cfg(unix)]
use std::time::Instant;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
#[cfg(unix)]
use crate::events::Event;
use crate::install::next_task_id;
use crate::java::tests::{asset_json, core};
use crate::java::{JavaInstall, single_top_dir};
use crate::launcher::Core;

const OFFLINE_PAGE: &str = "<!doctype html><title>Adoptium API temporarily offline</title>";

fn page(status: u16) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(OFFLINE_PAGE, "text/html")
}

/// One package of Azul's list, as it sends them, for `platform`.
fn azul_package(platform: &Platform, link: &str, name: &str, bytes: &[u8]) -> Value {
    let target = azul_target(platform);
    json!({
        "name": name,
        "download_url": link,
        "sha256_hash": hex::encode(Sha256::digest(bytes)),
        // Azul rounds it.
        "size": bytes.len() / 100 * 100,
        "java_version": [21, 0, 9],
        "distro_version": [21, 46, 19, 0],
        "os": target.os,
        "arch": target.arch,
        "hw_bitness": target.bits,
        "lib_c_type": (target.os == "linux").then_some("glibc"),
        "java_package_type": "jre",
        "javafx_bundled": false,
        "crac_supported": false,
        "latest": true,
    })
}

/// The sources of the app, in its order, on the servers `apis`.
fn app_sources(apis: [&str; 3]) -> [Source<'_>; 3] {
    std::array::from_fn(|i| Source {
        vendor: SOURCES[i].vendor,
        api: apis[i],
    })
}

async fn mount_adoptium(server: &MockServer, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/v3/assets/latest/21/hotspot"))
        .respond_with(answer)
        .mount(server)
        .await;
}

/// Adoptium has a Java 21, whose archive should be `bytes`; its download answers `file`.
async fn mount_adoptium_file(server: &MockServer, bytes: &[u8], file: ResponseTemplate) {
    let link = format!("{}/files/adoptium.tar.gz", server.uri());
    let list = asset_json(&link, "adoptium.tar.gz", bytes);
    mount_adoptium(server, ResponseTemplate::new(200).set_body_string(list)).await;
    mount_file(server, "/files/adoptium.tar.gz", file).await;
}

async fn mount_azul(server: &MockServer, answer: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path("/metadata/v1/zulu/packages/"))
        .and(query_param("java_version", "21"))
        .and(query_param("java_package_type", "jre"))
        .respond_with(answer)
        .mount(server)
        .await;
}

/// Azul has a Java 21, whose archive should be `bytes`, on the server `files`.
async fn mount_azul_list(server: &MockServer, files: &str, bytes: &[u8]) -> String {
    let platform = Platform::current();
    let at = format!("/files/zulu21-jre.{}", azul_target(&platform).archive);
    let name = at.trim_start_matches("/files/");
    let package = azul_package(&platform, &format!("{files}{at}"), name, bytes);
    let list = ResponseTemplate::new(200).set_body_json(json!([package]));
    mount_azul(server, list).await;
    at
}

/// Azul has a Java 21, whose archive should be `bytes`; its download answers `file`.
async fn mount_azul_file(server: &MockServer, bytes: &[u8], file: ResponseTemplate) {
    let at = mount_azul_list(server, &server.uri(), bytes).await;
    mount_file(server, &at, file).await;
}

async fn mount_file(server: &MockServer, at: &str, file: ResponseTemplate) {
    Mock::given(method("GET"))
        .and(path(at))
        .respond_with(file)
        .mount(server)
        .await;
}

/// Corretto has a Java 21 (only the JDK), whose archive should be `bytes`; its download answers
/// `file`.
async fn mount_corretto_file(server: &MockServer, bytes: &[u8], file: ResponseTemplate) {
    let (os, arch, archive) = corretto_target(&Platform::current());
    let name = format!("amazon-corretto-21-{arch}-{os}-jdk.{archive}");
    let sha256 = ResponseTemplate::new(200).set_body_string(hex::encode(Sha256::digest(bytes)));
    mount_file(server, &format!("{CORRETTO_SHA256}{name}"), sha256).await;
    mount_file(server, &format!("{CORRETTO_FILES}{name}"), file).await;
}

/// Installs Java 21 from `sources`, again if the fake `java` gives ETXTBSY.
async fn install(core: &Core, sources: &[Source<'_>], task: u64) -> Result<JavaInstall> {
    for _ in 0..20 {
        match core.install_java_de(None, sources, 21, task).await {
            Err(Error::Io { source, .. }) if source.raw_os_error() == Some(26) => {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            other => return other,
        }
    }
    panic!("always ETXTBSY");
}

/// A server whose answer promises `length` bytes and sends `pieces`, 500 ms apart.
#[cfg(unix)]
async fn slow_server(length: usize, pieces: Vec<Vec<u8>>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let uri = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let _ = sock.read(&mut [0u8; 4096]).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            let _ = sock.write_all(head.as_bytes()).await;
            for piece in &pieces {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let _ = sock.write_all(piece).await;
            }
            let _ = sock.shutdown().await;
        }
    });
    uri
}

#[test]
fn azul_is_the_first_then_corretto_and_adoptium_the_last() {
    let order: Vec<_> = SOURCES.iter().map(|s| (s.name(), s.api)).collect();
    assert_eq!(
        order,
        [
            ("Azul", "https://api.azul.com"),
            ("Amazon Corretto", "https://corretto.aws"),
            ("Adoptium", "https://api.adoptium.net"),
        ]
    );
}

/// Everything that can go wrong with Azul ends in Corretto's Java, soon and in the same task.
#[cfg(unix)]
#[tokio::test]
async fn whatever_fails_in_azul_the_java_comes_from_corretto() {
    use crate::java::tests::fake_jre_tar_gz;

    let never = Duration::from_secs(600);
    let good = fake_jre_tar_gz("21.0.5");
    let cut = slow_server(1000, vec![b"half".to_vec()]).await;
    let mut then_nothing = vec![Vec::new(); 120];
    then_nothing[0] = b"half".to_vec();
    let stuck = slow_server(1000, then_nothing).await;
    let cases = [
        "403",
        "503",
        "429 with a long wait",
        "no answer",
        "no connection",
        "not JSON",
        "404",
        "empty list",
        "download 403",
        "download cut",
        "download without data",
        "download stuck halfway",
        "another content",
        "not an archive",
        "a broken archive",
        "another version",
    ];
    // At once: each one has its own servers and folder.
    let mut runs = tokio::task::JoinSet::new();
    for case in cases {
        let (good, cut, stuck) = (good.clone(), cut.clone(), stuck.clone());
        runs.spawn(async move {
            let (azul, corretto) = (MockServer::start().await, MockServer::start().await);
            let adoptium = MockServer::start().await;
            let mut uri = azul.uri();
            let ok = || ResponseTemplate::new(200);
            match case {
                "403" => mount_azul(&azul, page(403)).await,
                "503" => mount_azul(&azul, page(503)).await,
                "429 with a long wait" => {
                    mount_azul(&azul, page(429).insert_header("retry-after", "600")).await
                }
                "no answer" => mount_azul(&azul, page(200).set_delay(never)).await,
                "no connection" => uri = "http://127.0.0.1:1".into(),
                "not JSON" => mount_azul(&azul, page(200)).await,
                "404" => mount_azul(&azul, page(404)).await,
                "empty list" => mount_azul(&azul, ok().set_body_string("[]")).await,
                "download 403" => mount_azul_file(&azul, &good, page(403)).await,
                "download cut" | "download stuck halfway" => {
                    let from = if case == "download cut" { cut } else { stuck };
                    mount_azul_list(&azul, &from, &[0; 1000]).await;
                }
                "download without data" => {
                    let file = ok().set_body_bytes(good.clone()).set_delay(never);
                    mount_azul_file(&azul, &good, file).await;
                }
                "another content" => {
                    let file = ok().set_body_bytes(fake_jre_tar_gz("21.6.6"));
                    mount_azul_file(&azul, &good, file).await;
                }
                "not an archive" => {
                    mount_azul_file(&azul, b"x", ok().set_body_bytes(*b"x")).await;
                }
                "a broken archive" => {
                    let broken = &good[..good.len() / 2];
                    let file = ok().set_body_bytes(broken);
                    mount_azul_file(&azul, broken, file).await;
                }
                "another version" => {
                    let old = fake_jre_tar_gz("17.0.2");
                    let file = ok().set_body_bytes(old.clone());
                    mount_azul_file(&azul, &old, file).await;
                }
                _ => unreachable!("{case}"),
            }
            let bytes = fake_jre_tar_gz("21.0.9");
            mount_corretto_file(&corretto, &bytes, ok().set_body_bytes(bytes.clone())).await;

            let dir = tempfile::tempdir().unwrap();
            let core = core(dir.path()).await;
            let mut events = core.subscribe();
            let task = next_task_id();
            let started = Instant::now();
            let (second, last) = (corretto.uri(), adoptium.uri());
            let sources = app_sources([&uri, &second, &last]);
            let java = install(&core, &sources, task)
                .await
                .unwrap_or_else(|e| panic!("{case}: {e:?}"));
            assert_eq!(java.version, "21.0.9", "{case}");
            assert_eq!(java.path, dir.path().join("java/21/bin/java"), "{case}");
            assert!(started.elapsed() < Duration::from_secs(20), "{case}");
            let asked = adoptium.received_requests().await.unwrap();
            assert!(asked.is_empty(), "{case}");

            let mut closes = 0;
            while let Ok(event) = events.try_recv() {
                let Event::TaskFinished {
                    task_id,
                    ok,
                    message,
                } = event
                else {
                    continue;
                };
                assert_eq!(task_id, task, "{case}");
                // The only failed close is that of a repeat of `install`.
                let busy = message.is_some_and(|m| m.contains("os error 26"));
                assert!(ok || busy, "{case}");
                closes += u32::from(ok);
            }
            assert_eq!(closes, 1, "{case}");
            let left = std::fs::read_dir(dir.path().join("java/.tmp")).unwrap();
            assert_eq!(left.count(), 0, "{case}");
        });
    }
    runs.join_all().await;
}

/// With two down in a row, or with files that are not the published ones, Adoptium gives it,
/// without a long wait.
#[cfg(unix)]
#[tokio::test]
async fn if_azul_and_corretto_fail_the_java_comes_from_adoptium() {
    let never = Duration::from_secs(600);
    let ok = || ResponseTemplate::new(200);
    let bytes = crate::java::tests::fake_jre_tar_gz("21.0.13");
    for case in ["down", "another content"] {
        let servers = [
            MockServer::start().await,
            MockServer::start().await,
            MockServer::start().await,
        ];
        let [azul, corretto, adoptium] = &servers;
        if case == "down" {
            mount_azul(azul, page(403).set_delay(never)).await;
            let stuck = ok().set_body_bytes(bytes.clone()).set_delay(never);
            mount_corretto_file(corretto, &bytes, stuck).await;
        } else {
            let tampered = || ok().set_body_bytes(crate::java::tests::fake_jre_tar_gz("21.6.6"));
            mount_azul_file(azul, &bytes, tampered()).await;
            mount_corretto_file(corretto, &bytes, tampered()).await;
        }
        mount_adoptium_file(adoptium, &bytes, ok().set_body_bytes(bytes.clone())).await;

        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let uris = servers.each_ref().map(|s| s.uri());
        let sources = app_sources(uris.each_ref().map(|s| s.as_str()));
        let started = Instant::now();
        let java = install(&core, &sources, next_task_id()).await.unwrap();
        assert_eq!(java.version, "21.0.13", "{case}");
        assert!(started.elapsed() < Duration::from_secs(20), "{case}");
    }
}

/// Trying a second source is still one task: cut while that one downloads, or failing in both, it
/// is closed once.
#[tokio::test]
async fn with_several_sources_the_task_closes_once() {
    use crate::testutil::{closes, drop_at_first_progress, vaciar};
    let (azul, corretto) = (MockServer::start().await, MockServer::start().await);
    mount_azul(&azul, page(403)).await;
    // Another content: it is asked again after a wait, and then the install fails.
    let served = ResponseTemplate::new(200).set_body_bytes(b"what is served!!!!");
    mount_corretto_file(&corretto, b"what was published", served).await;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (first, second) = (azul.uri(), corretto.uri());
    let sources = [Source::azul(&first), Source::corretto(&second)];
    let install = || core.install_java_de(None, &sources, 21, next_task_id());

    let events = drop_at_first_progress(&core, install()).await;
    assert_eq!(closes(&events), [(false, None)]);
    // The SHA-256 of the JRE, which it does not have, that of the JDK and the file.
    assert_eq!(corretto.received_requests().await.unwrap().len(), 3);

    let mut rx = core.subscribe();
    let error = install().await.unwrap_err();
    assert_eq!(error.kind(), "java_download_failed");
    assert_eq!(closes(&vaciar(&mut rx)), [(false, Some(error.to_string()))]);
}

/// A slow connection is not a stopped one: while something arrives, Azul is not left.
#[cfg(unix)]
#[tokio::test]
async fn a_slow_download_that_goes_on_is_not_cut() {
    let server = MockServer::start().await;
    let bytes = crate::java::tests::fake_jre_tar_gz("21.0.5");
    let pieces = bytes
        .chunks(bytes.len().div_ceil(6))
        .map(Vec::from)
        .collect();
    let slow = slow_server(bytes.len(), pieces).await;
    mount_azul_list(&server, &slow, &bytes).await;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let uri = server.uri();
    let sources = [Source::azul(&uri), Source::corretto(&uri)];
    let started = Instant::now();
    let java = install(&core, &sources, next_task_id()).await.unwrap();
    assert_eq!(java.version, "21.0.5");
    assert!(started.elapsed() > STALL_LIMIT);
}

/// A Java that arrives well and does not run here would not run from another source either: it is
/// not downloaded three times, nor said to be a download failure.
#[cfg(unix)]
#[tokio::test]
async fn a_java_that_does_not_run_here_is_not_asked_to_another() {
    let (azul, corretto) = (MockServer::start().await, MockServer::start().await);
    let bytes = crate::java::tests::fake_jre_tar_gz("not-a-version");
    let file = ResponseTemplate::new(200).set_body_bytes(bytes.clone());
    mount_azul_file(&azul, &bytes, file).await;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (first, other) = (azul.uri(), corretto.uri());
    let sources = [Source::azul(&first), Source::corretto(&other)];
    let e = install(&core, &sources, next_task_id()).await.unwrap_err();
    assert_eq!(e.kind(), "invalid_input");
    assert!(corretto.received_requests().await.unwrap().is_empty());
}

/// While Azul works, the others are not even asked.
#[cfg(unix)]
#[tokio::test]
async fn with_azul_working_no_other_is_asked() {
    let (azul, others) = (MockServer::start().await, MockServer::start().await);
    let bytes = crate::java::tests::fake_jre_tar_gz("21.0.5");
    let file = ResponseTemplate::new(200).set_body_bytes(bytes.clone());
    mount_azul_file(&azul, &bytes, file).await;
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let (first, other) = (azul.uri(), others.uri());
    let sources = app_sources([&first, &other, &other]);
    let java = install(&core, &sources, next_task_id()).await.unwrap();
    assert_eq!(java.version, "21.0.5");
    assert!(others.received_requests().await.unwrap().is_empty());
}

/// What an install says when the three sources of the app fail, each as its server is set up.
async fn all_three_fail(servers: [&str; 3]) -> Error {
    let dir = tempfile::tempdir().unwrap();
    let core = core(dir.path()).await;
    let sources = app_sources(servers);
    let e = install(&core, &sources, next_task_id()).await.unwrap_err();
    assert!(!dir.path().join("java/21").exists());
    if let Ok(left) = std::fs::read_dir(dir.path().join("java/.tmp")) {
        assert_eq!(left.count(), 0);
    }
    e
}

/// A file that is not the published one is not installed, whoever it comes from.
#[tokio::test]
async fn a_wrong_sha256_in_all_installs_nothing() {
    let server = MockServer::start().await;
    let tampered = || ResponseTemplate::new(200).set_body_bytes(*b"tampered!");
    mount_adoptium_file(&server, b"published", tampered()).await;
    mount_azul_file(&server, b"published", tampered()).await;
    mount_corretto_file(&server, b"published", tampered()).await;
    let e = all_three_fail([server.uri().as_str(); 3]).await;
    assert_eq!(e.kind(), "java_download_failed");
    assert_eq!(e.detail().matches("does not match").count(), 3, "{e:?}");
}

#[tokio::test]
async fn if_all_fail_the_error_says_what_happened_and_what_to_do() {
    let servers = [
        MockServer::start().await,
        MockServer::start().await,
        MockServer::start().await,
    ];
    let [azul, corretto, adoptium] = &servers;
    mount_adoptium(adoptium, page(403)).await;
    for (server, answer) in [(azul, page(500)), (corretto, page(200))] {
        Mock::given(method("GET"))
            .respond_with(answer)
            .mount(server)
            .await;
    }
    let uris = servers.each_ref().map(|s| s.uri());
    let e = all_three_fail(uris.each_ref().map(|s| s.as_str())).await;
    // A 500 would be repeated if there were no other source.
    assert_eq!(azul.received_requests().await.unwrap().len(), 1);
    assert_eq!(
        e.to_string(),
        "Java 21 could not be downloaded: none of its sources worked (Azul, Amazon Corretto, \
         Adoptium). Try again in a while, or install Java 21 yourself and Shard will use it"
    );
    let detail = e.detail();
    for why in [
        "Adoptium: HTTP 403",
        "Azul: HTTP 500",
        "Amazon Corretto: http",
        "is not a SHA-256",
    ] {
        assert!(detail.contains(why), "{detail}");
    }

    // None can be reached: it is the connection, and that error already says what to check.
    let e = all_three_fail(["http://127.0.0.1:1"; 3]).await;
    assert_eq!((e.kind(), e.cause()), ("network", Some("connect")));
}

#[tokio::test]
async fn a_version_that_nobody_has_is_said_as_such() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/metadata/v1/zulu/packages/"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[]"))
        .mount(&server)
        .await;
    // The rest, 404.
    let e = all_three_fail([server.uri().as_str(); 3]).await;
    assert_eq!(e.kind(), "invalid_input");
    assert!(e.to_string().contains("Java 21 is not available"), "{e}");
}

/// Azul ignores a filter that it does not know, so its list can bring anything.
#[test]
fn of_azul_only_the_package_asked_for() {
    let linux = Platform::new(Os::Linux, Arch::X86_64);
    let package = |name: &str, change: Value| {
        let mut p = azul_package(&linux, &format!("https://x/{name}"), name, name.as_bytes());
        for (key, value) in change.as_object().unwrap() {
            p[key] = value.clone();
        }
        p
    };
    let newer = json!([21, 9, 9]);
    let others = [
        package(
            "musl.tar.gz",
            json!({"java_version": newer, "lib_c_type": "musl"}),
        ),
        package(
            "crac.tar.gz",
            json!({"java_version": newer, "crac_supported": true}),
        ),
        package(
            "fx.tar.gz",
            json!({"java_version": newer, "javafx_bundled": true}),
        ),
        package(
            "jdk.tar.gz",
            json!({"java_version": newer, "java_package_type": "jdk"}),
        ),
        package(
            "windows.tar.gz",
            json!({"java_version": newer, "os": "windows"}),
        ),
        package("arm.tar.gz", json!({"java_version": newer, "arch": "arm"})),
        package(
            "i686.tar.gz",
            json!({"java_version": newer, "hw_bitness": 32}),
        ),
        package("installer.deb", json!({"java_version": newer})),
        package("java25.tar.gz", json!({"java_version": [25, 0, 1]})),
        package(
            "no-hash.tar.gz",
            json!({"java_version": newer, "sha256_hash": null}),
        ),
    ];
    let pick = |list: &[Value]| {
        newest_of_azul(&json!(list).to_string(), 21, &linux, "jre")
            .unwrap()
            .map(|p| p.name)
    };
    assert_eq!(pick(&others), None);

    let mut list = others.to_vec();
    list.push(package("old.tar.gz", json!({"java_version": [21, 0, 8]})));
    list.push(package(
        "good.tar.gz",
        json!({"java_version": [21, 0, 13, 1]}),
    ));
    list.push(package(
        "older.tar.gz",
        json!({"java_version": [21, 0, 13]}),
    ));
    assert_eq!(pick(&list).as_deref(), Some("good.tar.gz"));
}

#[test]
fn a_source_over_https_only_gives_https_links() {
    let package = |link: &str| Package {
        link: link.into(),
        name: "x.zip".into(),
        checksum: String::new(),
        size: None,
    };
    for source in SOURCES {
        assert!(source.api.starts_with("https://"));
        assert!(source.check_https(&package("https://a.example/x")).is_ok());
        assert!(source.check_https(&package("http://a.example/x")).is_err());
    }
}

#[test]
fn destino_de_adoptium() {
    assert_eq!(
        adoptium_target(&Platform::new(Os::Linux, Arch::X86_64)),
        ("linux", "x64")
    );
    assert_eq!(
        adoptium_target(&Platform::new(Os::Osx, Arch::Aarch64)),
        ("mac", "aarch64")
    );
    assert_eq!(
        adoptium_target(&Platform::new(Os::Windows, Arch::X86)),
        ("windows", "x32")
    );
}

/// On Apple Silicon, the old Minecraft versions need the Intel Java.
#[test]
fn apple_silicon_uses_the_intel_java_below_17() {
    let arch = |major, os, arch| platform_for(major, Platform::new(os, arch)).arch;
    assert_eq!(arch(8, Os::Osx, Arch::Aarch64), Arch::X86_64);
    assert_eq!(arch(16, Os::Osx, Arch::Aarch64), Arch::X86_64);
    assert_eq!(arch(17, Os::Osx, Arch::Aarch64), Arch::Aarch64);
    assert_eq!(arch(8, Os::Linux, Arch::Aarch64), Arch::Aarch64);
}

/// The processor that a Linux, macOS or Windows program is made for, from its header.
fn made_for(program: &Path) -> Option<(Os, Arch)> {
    let bytes = std::fs::read(program).ok()?;
    let u16_at = |i: usize| Some(u16::from_le_bytes(bytes.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    if bytes.starts_with(b"\x7fELF") {
        return match u16_at(18)? {
            62 => Some((Os::Linux, Arch::X86_64)),
            183 => Some((Os::Linux, Arch::Aarch64)),
            _ => None,
        };
    }
    if bytes.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) {
        return match u32_at(4)? {
            0x0100_0007 => Some((Os::Osx, Arch::X86_64)),
            0x0100_000c => Some((Os::Osx, Arch::Aarch64)),
            _ => None,
        };
    }
    if bytes.starts_with(b"MZ") {
        return match u16_at(u32_at(0x3c)? as usize + 4)? {
            0x8664 => Some((Os::Windows, Arch::X86_64)),
            0xaa64 => Some((Os::Windows, Arch::Aarch64)),
            _ => None,
        };
    }
    None
}

/// Really downloads from `source` each Java that Minecraft asks for, for each platform that Shard
/// is published for, checks it and unpacks it: `bin/java` is where Shard looks for it and is for
/// that processor. It runs none.
async fn has_every_java_of_minecraft(source: Source<'static>) {
    let dir = tempfile::tempdir().unwrap();
    let http = Http::new(dir.path().join("cache"), false);
    let turns = Arc::new(tokio::sync::Semaphore::new(4));
    let mut runs = tokio::task::JoinSet::new();
    let platforms = [
        (Os::Linux, Arch::X86_64),
        (Os::Windows, Arch::X86_64),
        (Os::Osx, Arch::X86_64),
        (Os::Osx, Arch::Aarch64),
    ];
    for major in [8, 16, 17, 21, 25] {
        for (os, arch) in platforms {
            let (http, turns, dir) = (http.clone(), Arc::clone(&turns), dir.path().to_owned());
            runs.spawn(async move {
                let _turn = turns.acquire().await.unwrap();
                let platform = platform_for(major, Platform::new(os, arch));
                let case = format!("{} Java {major} for {os:?} {arch:?}", source.name());
                let mut package = source
                    .find(&http, major, &platform, true)
                    .await
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                // Without a size, the tests stop at a few MB.
                let head = http.send(|c| c.head(&package.link)).await.unwrap();
                let length = head.headers()["content-length"].to_str().unwrap();
                package.size = Some(length.parse().unwrap());
                let here = dir.join(case.replace(' ', "-"));
                let out = here.join("out");
                std::fs::create_dir_all(&out).unwrap();
                let archive = here.join(&package.name);
                package
                    .download(&http, &archive, true, |_, _| {})
                    .await
                    .unwrap();
                let mb = std::fs::metadata(&archive).unwrap().len() / 1_000_000;
                let unpack = (archive.clone(), out.clone());
                crate::fsutil::blocking(move || crate::java::extract_archive(&unpack.0, &unpack.1))
                    .await
                    .unwrap();
                let root = single_top_dir(&out).await.unwrap();
                // `find_java_bin` looks for the name of this system, not for `java.exe`.
                let java = match os {
                    Os::Windows => root.join("bin/java.exe"),
                    _ => crate::java::find_java_bin(&root, crate::java::BIN_SEARCH_DEPTH)
                        .unwrap_or_else(|| panic!("{case}: no bin/java")),
                };
                assert_eq!(
                    made_for(&java),
                    Some((platform.os, platform.arch)),
                    "{case}: {}",
                    java.display()
                );
                println!("{case}: {} ({mb} MB) ok", package.name);
                std::fs::remove_dir_all(&here).unwrap();
            });
        }
    }
    runs.join_all().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads ~1 GB from Azul"]
async fn azul_has_every_java_of_minecraft() {
    has_every_java_of_minecraft(SOURCES[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads ~3.5 GB from Amazon"]
async fn corretto_has_every_java_of_minecraft() {
    has_every_java_of_minecraft(SOURCES[1]).await;
}
