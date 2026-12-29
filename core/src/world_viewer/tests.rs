use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fastnbt::{Value, nbt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;
use crate::Options;
use crate::instance::{GameVersion, LoaderKind, NewInstance};
use crate::secrets::MemoryStore;

const REGION_BYTES: usize = 300_000;

struct Env {
    core: Core,
    id: String,
    dir: tempfile::TempDir,
}

impl Env {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(Options {
            data_dir: Some(dir.path().join("data")),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: true,
            ..Options::default()
        })
        .await
        .unwrap();
        let instance = core
            .create_instance(NewInstance {
                name: "Test".into(),
                game: GameVersion {
                    mc: "1.21.4".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        Self {
            core,
            id: instance.id,
            dir,
        }
    }

    /// A world with one region, whose first chunk is there.
    fn world(&self, folder: &str) -> PathBuf {
        let saves = self.core.instance_game_dir(&self.id).unwrap().join("saves");
        let world = saves.join(folder);
        fs::create_dir_all(world.join("region")).unwrap();
        fs::write(world.join("region/r.-1.0.mca"), region()).unwrap();
        self.level(&world, nbt!({ "DataVersion": 4189, "LevelName": folder }));
        world
    }

    fn level(&self, world: &Path, data: Value) {
        crate::world::write_level(&world.join("level.dat"), &nbt!({ "Data": data })).unwrap();
        let _ = fs::remove_file(world.join("level.dat_old"));
    }

    async fn open(&self, folder: &str) -> Result<Page, WorldViewError> {
        let texts = ViewerTexts {
            language: "es".into(),
            texts: [("worldViewerMap".to_owned(), "Mapa".to_owned())].into(),
        };
        let opened = self.core.open_world_viewer(&self.id, folder, texts).await;
        opened.map(|address| Page::at(address.as_str()))
    }

    async fn summary(&self, folder: &str) -> serde_json::Value {
        let answer = self.open(folder).await.unwrap().get("world.json").await;
        serde_json::from_slice(&answer.body).unwrap()
    }

    fn port(&self) -> Option<u16> {
        self.core.inner.world_viewer.port()
    }
}

/// Bytes that are not all the same, with the first chunk and the last one.
fn region() -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..REGION_BYTES).map(|i| (i / 7) as u8).collect();
    bytes[..8192].fill(0);
    bytes[..4].copy_from_slice(&[0, 0, 2, 1]);
    bytes[4092..4096].copy_from_slice(&[0, 0, 3, 1]);
    bytes
}

struct Page {
    port: u16,
    key: String,
}

#[derive(Debug, PartialEq)]
struct Answer {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Page {
    fn at(address: &str) -> Self {
        let rest = address.strip_prefix("http://127.0.0.1:").unwrap();
        let (port, key) = rest.split_once('/').unwrap();
        Self {
            port: port.parse().unwrap(),
            key: key.strip_suffix('/').unwrap().to_owned(),
        }
    }

    async fn get(&self, path: &str) -> Answer {
        self.ask("GET", &format!("/{}/{path}", self.key)).await
    }

    async fn ask(&self, method: &str, target: &str) -> Answer {
        let host = format!("127.0.0.1:{}", self.port);
        self.ask_as(method, target, &host).await
    }

    async fn ask_as(&self, method: &str, target: &str, host: &str) -> Answer {
        let request = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        self.send(request.as_bytes()).await
    }

    async fn send(&self, request: &[u8]) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        stream.write_all(request).await.unwrap();
        answer(stream).await
    }
}

async fn answer(mut stream: TcpStream) -> Answer {
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    Answer {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        head,
        body: bytes[end + 4..].to_vec(),
    }
}

// ---------- What the page gets ----------

#[tokio::test]
async fn the_page_gets_its_files_the_summary_and_the_regions() {
    let env = Env::new().await;
    let world = env.world("My world");
    env.level(
        &world,
        nbt!({
            "DataVersion": 4189,
            "LevelName": "<b>Home</b>",
            "Version": { "Name": "1.21.4" },
            "SpawnX": 1, "SpawnY": 70, "SpawnZ": -3,
            "Player": { "Pos": [1.5, 64.0, -2.5], "Rotation": [90.0f32, 0.0f32] },
        }),
    );
    let page = env.open("My world").await.unwrap();

    let index = page.get("").await;
    assert_eq!(index.status, 200);
    assert!(index.head.contains("text/html"));
    for name in fs::read_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/world_viewer/page"
    ))
    .unwrap()
    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
    .filter(|name| name != "index.html")
    {
        assert_eq!(page.get(&name).await.status, 200, "{name}");
    }

    let summary: serde_json::Value =
        serde_json::from_slice(&page.get("world.json").await.body).unwrap();
    assert_eq!(
        summary,
        serde_json::json!({
            "name": "<b>Home</b>",
            "version": "1.21.4",
            "player": { "x": 1.5, "y": 64.0, "z": -2.5, "rotation": 90.0 },
            "elsewhere": null,
            "spawn": [1.0, 70.0, -3.0],
            "regions": [[-1, 0, "8000000000000001"]],
        })
    );
    let texts: serde_json::Value =
        serde_json::from_slice(&page.get("texts.json").await.body).unwrap();
    assert_eq!(
        texts,
        serde_json::json!({ "language": "es", "texts": { "worldViewerMap": "Mapa" } })
    );

    assert_eq!(page.get("region/-1/0").await.body, region());
    assert_eq!(page.get("region/0/0").await.status, 404);
    assert_eq!(page.get("alive").await.status, 200);
}

#[tokio::test]
async fn it_finds_who_played_last_and_where() {
    let env = Env::new().await;
    let world = env.world("w");
    let players = world.join("players/data");
    fs::create_dir_all(&players).unwrap();
    let save = |name: &str, x: f64, dimension: &str, age: u64| {
        let path = players.join(name);
        let player = nbt!({ "Pos": [x, 64.0, 0.0], "Dimension": dimension });
        crate::world::write_level(&path, &player).unwrap();
        let when = SystemTime::now() - Duration::from_secs(age);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    };
    save("a.dat", 1.0, "minecraft:overworld", 100);
    save("b.dat", 2.0, "minecraft:overworld", 50);
    save("c.dat_old", 3.0, "minecraft:overworld", 1);
    assert_eq!(env.summary("w").await["player"]["x"], 2.0);

    for (dimension, said) in [
        ("minecraft:the_nether", "nether"),
        ("minecraft:the_end", "end"),
        ("mod:moon", "other"),
    ] {
        save("d.dat", 4.0, dimension, 10);
        let summary = env.summary("w").await;
        assert_eq!(summary["player"], serde_json::Value::Null);
        assert_eq!(summary["elsewhere"], said);
    }
    // Until 1.15 the dimension was a number, and the player of a single player world is in
    // `level.dat`.
    let player = nbt!({ "Pos": [5.0, 64.0, 0.0], "Dimension": -1 });
    env.level(&world, nbt!({ "DataVersion": 1519, "Player": player }));
    assert_eq!(env.summary("w").await["elsewhere"], "nether");
}

#[tokio::test]
async fn the_folder_of_26_1_goes_first() {
    let env = Env::new().await;
    let world = env.world("w");
    let new = world.join("dimensions/minecraft/overworld/region");
    fs::create_dir_all(&new).unwrap();
    fs::write(new.join("r.2.3.mca"), region()).unwrap();
    assert_eq!(env.summary("w").await["regions"][0][0], 2);
}

#[tokio::test]
async fn a_world_with_nothing_to_see_is_not_opened() {
    let env = Env::new().await;
    let world = env.world("w");
    let region_file = world.join("region/r.-1.0.mca");
    for content in [&[0; 8192][..], b"cut"] {
        fs::write(&region_file, content).unwrap();
        let opened = env.open("w").await;
        assert!(matches!(opened, Err(WorldViewError::NoChunks)));
    }
    env.level(&world, nbt!({ "DataVersion": 1343, "LevelName": "1.12" }));
    let opened = env.open("w").await;
    assert!(matches!(opened, Err(WorldViewError::TooOld)));
    fs::write(world.join("level.dat"), "not a level").unwrap();
    let opened = env.open("w").await;
    assert!(matches!(opened, Err(WorldViewError::Other(_))));
    assert!(env.open("missing").await.is_err());
    assert!(env.open("../w").await.is_err());
    // And none of it opened a port.
    assert_eq!(env.port(), None);
}

/// A corrupt or strange file must not break the ones next to it.
#[tokio::test]
async fn only_what_the_game_names_is_a_region() {
    let env = Env::new().await;
    let world = env.world("w");
    for name in [
        "r.01.0.mca",
        "r.+1.0.mca",
        "r.99999999.0.mca",
        "r.1.0.mca.bak",
        "r.1.mca",
    ] {
        fs::write(world.join("region").join(name), region()).unwrap();
    }
    fs::create_dir(world.join("region/r.5.5.mca")).unwrap();
    let regions = &env.summary("w").await["regions"];
    assert_eq!(regions.as_array().unwrap().len(), 1);
    assert_eq!(regions[0][0], -1);
}

// ---------- Who can ask, and what ----------

#[tokio::test]
async fn without_the_key_everything_is_the_same_404() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let nothing = page.ask("GET", "/").await;
    assert_eq!(nothing.status, 404);
    assert!(nothing.body.is_empty());
    let mut almost = page.key.clone();
    let last = almost.pop().unwrap();
    let wrong = if last == '0' { '1' } else { '0' };
    for target in [
        format!("/{almost}{wrong}/"),
        format!("/{almost}{wrong}/world.json"),
        format!("/{almost}/"),
        format!("/{}0/", page.key),
        format!("/{}", page.key),
        format!("//{}/", page.key),
        "/world.json".into(),
        "/favicon.ico".into(),
        // With the key, but nothing that is served.
        format!("/{}/nothing", page.key),
    ] {
        assert_eq!(page.ask("GET", &target).await, nothing, "{target}");
        assert_eq!(page.ask("POST", "/x/").await, nothing);
    }
}

#[tokio::test]
async fn another_host_is_not_answered() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let target = format!("/{}/world.json", page.key);
    let nothing = page.ask("GET", "/").await;
    let port = page.port;
    for host in [
        "evil.example".into(),
        format!("evil.example:{port}"),
        format!("localhost:{port}"),
        "127.0.0.1".into(),
        format!("127.0.0.1:{port}0"),
        format!("127.0.0.1:{port}@evil.example"),
        String::new(),
    ] {
        let answer = page.ask_as("GET", &target, &host).await;
        assert_eq!(answer, nothing, "{host}");
    }
    let two = format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nHost: x\r\n\r\n");
    assert_eq!(page.send(two.as_bytes()).await.status, 400);
    let none = format!("GET {target} HTTP/1.1\r\n\r\n");
    assert_eq!(page.send(none.as_bytes()).await.status, 400);
}

#[tokio::test]
async fn it_only_reads() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let target = format!("/{}/region/-1/0", page.key);
    for method in ["POST", "PUT", "DELETE", "OPTIONS", "PATCH", "TRACE", "get"] {
        let answer = page.ask(method, &target).await;
        assert_eq!(answer.status, 405, "{method}");
        assert!(answer.body.is_empty());
    }
    let head = page.ask("HEAD", &target).await;
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert!(
        head.head
            .contains(&format!("Content-Length: {REGION_BYTES}"))
    );
}

#[tokio::test]
async fn every_answer_has_the_headers_that_close_the_page() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let answers = [
        page.get("").await,
        page.get("region/-1/0").await,
        page.ask("GET", "/").await,
        page.ask("POST", &format!("/{}/", page.key)).await,
        page.send(b"nonsense\r\n\r\n").await,
    ];
    for Answer { head, .. } in answers {
        for header in [
            "Content-Security-Policy: default-src 'none'; ",
            "frame-ancestors 'none'",
            "X-Content-Type-Options: nosniff",
            "Referrer-Policy: no-referrer",
            "Cache-Control: no-store",
            "Cross-Origin-Resource-Policy: same-origin",
        ] {
            assert!(head.contains(header), "{header} is missing in {head}");
        }
        assert!(!head.to_lowercase().contains("access-control"));
    }
}

#[tokio::test]
async fn no_address_leaves_the_world() {
    let env = Env::new().await;
    let world = env.world("w");
    fs::write(world.join("secret.txt"), "secret").unwrap();
    let page = env.open("w").await.unwrap();
    for path in [
        "../secret.txt",
        "region/../secret.txt",
        "region/../../secret.txt",
        "region/%2e%2e/secret.txt",
        "%2e%2e%2fsecret.txt",
        "region/-1/0/",
        "region/-1/0?x",
        "region/-1/0#x",
        "region/-1/00",
        "region/-1/-0",
        "region/+1/0",
        "region/-1/0.mca",
        "region/ /0",
        "region/-1%00/0",
        "region/99999999999999999999/0",
        "region//etc/passwd",
        "region/-1\\..\\secret/0",
        "level.dat",
        "secret.txt",
        "world.json/",
        "./world.json",
        "WORLD.JSON",
        "C:\\Windows\\win.ini",
    ] {
        let answer = page.get(path).await;
        assert!(matches!(answer.status, 404 | 400), "{path}: {answer:?}");
        assert!(answer.body.is_empty(), "{path}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn links_out_of_the_world_are_not_followed() {
    use std::os::unix::fs::symlink;
    let env = Env::new().await;
    let world = env.world("w");
    let outside = env.dir.path().join("outside.mca");
    fs::write(&outside, region()).unwrap();
    symlink(&outside, world.join("region/r.1.1.mca")).unwrap();
    // One that stays inside is part of the world.
    symlink("r.-1.0.mca", world.join("region/r.2.2.mca")).unwrap();
    // A pipe would leave the reader waiting forever.
    let pipe = std::ffi::CString::new(world.join("region/r.3.3.mca").to_str().unwrap()).unwrap();
    // SAFETY: `pipe` is a valid C string that lives through the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);

    let page = env.open("w").await.unwrap();
    assert_eq!(page.get("region/1/1").await.status, 404);
    assert_eq!(page.get("region/2/2").await.status, 200);
    assert_eq!(page.get("region/3/3").await.status, 404);
    let indexed = env.summary("w").await["regions"].as_array().unwrap().len();
    assert_eq!(indexed, 2);

    // Neither the whole folder, nor `level.dat`.
    fs::rename(world.join("region"), env.dir.path().join("moved")).unwrap();
    symlink(env.dir.path().join("moved"), world.join("region")).unwrap();
    assert_eq!(page.get("region/-1/0").await.status, 404);
    fs::rename(world.join("level.dat"), env.dir.path().join("level")).unwrap();
    symlink(env.dir.path().join("level"), world.join("level.dat")).unwrap();
    let opened = env.open("w").await;
    assert!(matches!(opened, Err(WorldViewError::Other(_))));

    // A world that is itself a link is where the person keeps it.
    let other = env.world("other");
    fs::rename(&other, env.dir.path().join("kept")).unwrap();
    symlink(env.dir.path().join("kept"), &other).unwrap();
    let page = env.open("other").await.unwrap();
    assert_eq!(page.get("region/-1/0").await.body, region());
}

#[tokio::test]
async fn a_request_that_is_too_long_or_makes_no_sense_is_refused() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let long = format!("GET /{} HTTP/1.1\r\n", "a".repeat(100_000));
    assert_eq!(page.send(long.as_bytes()).await.status, 431);
    for request in [
        &b"GET /\r\n\r\n"[..],
        b"GET / HTTP/1.1 more\r\nHost: x\r\n\r\n",
        b"GET / HTTP/2\r\nHost: x\r\n\r\n",
        b"GET / HTTP/1.1\r\nno colon\r\n\r\n",
        b"\xff\xfe / HTTP/1.1\r\nHost: x\r\n\r\n",
        b"\r\n\r\n",
    ] {
        assert_eq!(page.send(request).await.status, 400, "{request:?}");
    }
    // It still answers.
    assert_eq!(page.get("alive").await.status, 200);
}

#[tokio::test]
async fn who_never_finishes_asking_does_not_block_the_others() {
    let env = Env::new().await;
    env.world("w");
    let page = env.open("w").await.unwrap();
    let mut slow = Vec::new();
    for _ in 0..40 {
        let mut stream = TcpStream::connect(("127.0.0.1", page.port)).await.unwrap();
        stream.write_all(b"GET / HT").await.unwrap();
        slow.push(stream);
    }
    // There are more than fit: this one waits until their time is over, and not more.
    let answer = tokio::time::timeout(Duration::from_secs(25), page.get("alive")).await;
    assert_eq!(answer.expect("it was blocked").status, 200);
    assert_eq!(super::tests::answer(slow.remove(0)).await.status, 408);
}

// ---------- While somebody plays ----------

#[tokio::test]
async fn two_worlds_at_once_each_with_its_key() {
    let env = Env::new().await;
    env.world("one");
    env.world("two");
    let one = env.open("one").await.unwrap();
    let two = env.open("two").await.unwrap();
    let again = env.open("one").await.unwrap();
    assert_eq!(one.port, two.port);
    assert_eq!(one.port, again.port);
    assert_ne!(one.key, again.key);
    assert!(one.key.len() * 4 >= 128);
    for (page, name) in [(&one, "one"), (&two, "two"), (&again, "one")] {
        let summary = page.get("world.json").await;
        let summary: serde_json::Value = serde_json::from_slice(&summary.body).unwrap();
        assert_eq!(summary["name"], name);
    }
}

#[tokio::test]
async fn a_world_deleted_meanwhile_is_not_there() {
    let env = Env::new().await;
    let world = env.world("w");
    let page = env.open("w").await.unwrap();
    // On Windows this also needs that nothing of the world is still open.
    fs::remove_dir_all(world).unwrap();
    assert_eq!(page.get("region/-1/0").await.status, 404);
    assert_eq!(page.get("alive").await.status, 404);
}

#[tokio::test]
async fn a_region_cut_while_it_is_sent_ends_early() {
    let env = Env::new().await;
    let world = env.world("w");
    let path = world.join("region/r.-1.0.mca");
    // Bigger than what the system keeps for a connection that nobody reads.
    let size = 64 << 20;
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(size)
        .unwrap();
    let page = env.open("w").await.unwrap();
    let mut stream = TcpStream::connect(("127.0.0.1", page.port)).await.unwrap();
    let request = format!(
        "GET /{}/region/-1/0 HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        page.key, page.port
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.readable().await.unwrap();
    // The game can write in the file while it is being read.
    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(8192).unwrap();
    let answer = answer(stream).await;
    assert!(answer.head.contains(&format!("Content-Length: {size}")));
    assert!((answer.body.len() as u64) < size);
    assert_eq!(page.get("region/-1/0").await.body.len(), 8192);
}

#[tokio::test]
async fn looking_at_a_world_changes_nothing_in_it() {
    fn state(dir: &Path) -> Vec<(PathBuf, SystemTime, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::metadata(&path).unwrap();
            let content = meta.is_file().then(|| fs::read(&path).unwrap());
            out.push((path.clone(), meta.modified().unwrap(), content));
            if meta.is_dir() {
                out.extend(state(&path));
            }
        }
        out.sort();
        out
    }
    let env = Env::new().await;
    let world = env.world("w");
    let before = state(&world);
    let dir_before = fs::metadata(&world).unwrap().modified().unwrap();
    let page = env.open("w").await.unwrap();
    for path in ["", "world.json", "region/-1/0", "region/7/7", "alive"] {
        page.get(path).await;
    }
    assert_eq!(state(&world), before);
    let dir_after = fs::metadata(&world).unwrap().modified().unwrap();
    assert_eq!(dir_after, dir_before);
}

// ---------- When there is a server ----------

#[tokio::test]
async fn there_is_no_server_until_a_world_is_opened_nor_after_shard_closes() {
    let env = Env::new().await;
    env.world("w");
    env.core.list_worlds(&env.id).await.unwrap();
    assert_eq!(env.port(), None);
    let tasks = tokio::runtime::Handle::current().metrics();
    let before = tasks.num_alive_tasks();
    let page = env.open("w").await.unwrap();
    assert_eq!(env.port(), Some(page.port));
    assert!(tasks.num_alive_tasks() > before);
    drop(env.core);
    wait_until_closed(page.port).await;
    assert_eq!(tasks.num_alive_tasks(), before);
}

#[tokio::test]
async fn it_goes_away_when_nobody_looks_and_comes_back() {
    let env = Env::new().await;
    let world = env.world("w");
    let save = || {
        let texts = ViewerTexts::default();
        save::Save::open(&world, "w", &texts).unwrap()
    };
    let server = Arc::new(Server::with_idle(Duration::from_millis(600)));
    let page = Page::at(&server.serve(save()).unwrap());
    // The page says that it is there.
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(page.get("alive").await.status, 200);
    }
    // A second one keeps the server, but not the first world.
    let second = Page::at(&server.serve(save()).unwrap());
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(second.get("alive").await.status, 200);
    }
    assert_eq!(page.get("alive").await.status, 404);
    wait_until_closed(second.port).await;
    assert_eq!(server.port(), None);

    let again = Page::at(&server.serve(save()).unwrap());
    assert_eq!(again.get("alive").await.status, 200);
}

/// Asking without the key does not keep it open.
#[tokio::test]
async fn only_the_page_keeps_it_open() {
    let env = Env::new().await;
    let world = env.world("w");
    let save = save::Save::open(&world, "w", &ViewerTexts::default()).unwrap();
    let server = Arc::new(Server::with_idle(Duration::from_millis(600)));
    let page = Page::at(&server.serve(save).unwrap());
    let started = std::time::Instant::now();
    while let Ok(mut stream) = TcpStream::connect(("127.0.0.1", page.port)).await {
        assert!(started.elapsed() < Duration::from_secs(20), "still open");
        let _ = stream
            .write_all(b"GET /x/ HTTP/1.1\r\nHost: x\r\n\r\n")
            .await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(server.port(), None);
}

async fn wait_until_closed(port: u16) {
    for _ in 0..200 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the port is still open");
}

#[test]
fn the_address_is_not_shown_by_debug() {
    let address = ViewerAddress("http://127.0.0.1:1/key/".into());
    assert_eq!(format!("{address:?}"), "ViewerAddress(..)");
}

// ---------- The page ----------

/// Node comes with the machines of the CI. Whoever does not have it can still run the rest.
#[test]
fn the_page_reads_the_three_formats() {
    let test = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/world_viewer/tests/reader.mjs"
    );
    match std::process::Command::new("node").arg(test).output() {
        Ok(output) => assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
        Err(e) if std::env::var_os("CI").is_none() => {
            eprintln!("not tested, there is no Node: {e}")
        }
        Err(e) => panic!("the CI needs Node for this: {e}"),
    }
}
