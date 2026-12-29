//! Closing Shard with a game open: dropping the runtime, which is how the app and the CLI end, does
//! not wait for a game that writes nothing, and the game goes on without anyone reading its output.
//!
//! `harness = false`: this same binary is the fake game (Java), so it also runs on Windows.

mod comun;

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use comun::{abrir_sin_red, sha1_hex, write};
use lcore::instance::{GameVersion, LoaderKind, NewInstance};
use lcore::launch::LaunchOptions;
use serde_json::json;

const TEST: &str = "quitting_does_not_wait_for_a_quiet_game";
const MAIN_CLASS: &str = "net.minecraft.client.main.Main";
/// In the game folder. The fake game writes the first one when it opens, waits for the second one
/// without a word, and writes the last one when it closes by itself.
const OPEN: &str = "open";
const TALK: &str = "talk";
const CLOSED: &str = "closed";
/// How long the fake game stays quiet if nobody asks it to talk.
const GAME_LASTS: Duration = Duration::from_secs(20);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == MAIN_CLASS) {
        fake_game();
        return;
    }
    if comun::pruebas_pedidas(&args[1..], &[TEST]).is_empty() {
        return;
    }
    quitting_does_not_wait_for_a_quiet_game();
    println!("test {TEST} ... ok");
}

fn fake_game() {
    write(OPEN, b"");
    wait_for(Path::new(TALK), GAME_LASTS);
    // Much more than what fits in a pipe. Like Java's `System.out`, it ignores the errors.
    let line = [b'x'; 1023];
    for _ in 0..1024 {
        let _ = writeln!(std::io::stdout(), "{}", String::from_utf8_lossy(&line));
        let _ = writeln!(std::io::stderr(), "{}", String::from_utf8_lossy(&line));
    }
    write(CLOSED, b"");
}

fn wait_for(file: &Path, limit: Duration) -> bool {
    let since = Instant::now();
    while !file.exists() && since.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(50));
    }
    file.exists()
}

fn quitting_does_not_wait_for_a_quiet_game() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    // Version already installed, with no libraries or assets to download.
    let client: &[u8] = b"client jar";
    let index = serde_json::to_vec(&json!({ "objects": {} })).unwrap();
    let url = "http://no-network.invalid/x";
    let version = json!({
        "id": "fake",
        "mainClass": MAIN_CLASS,
        "minecraftArguments": "--username ${auth_player_name}",
        "downloads": { "client": { "url": url, "sha1": sha1_hex(client), "size": client.len() } },
        "assetIndex": { "id": "fake", "url": url, "sha1": sha1_hex(&index), "size": index.len() },
        "libraries": []
    });
    write(data.join("assets/indexes/fake.json"), &index);
    write(data.join("versions/fake/fake.jar"), client);
    write(data.join("versions/fake/fake.json"), version.to_string());

    // Like the one of the app.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let core = abrir_sin_red(data).await;
        core.add_offline_account("Player").await.unwrap();
        let instance = core
            .create_instance(NewInstance {
                name: "Fake".into(),
                game: GameVersion {
                    mc: "fake".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        core.update_instance(&instance.id, |i| {
            i.java.path = Some(std::env::current_exe().unwrap());
        })
        .await
        .unwrap();
        core.launch(&instance.id, LaunchOptions::default())
            .await
            .unwrap();
    });
    let game = data.join("instances/fake/game");
    assert!(
        wait_for(&game.join(OPEN), Duration::from_secs(60)),
        "the game did not open"
    );
    // The app has been reading its output for a while when the person quits.
    std::thread::sleep(Duration::from_millis(500));

    let quit = Instant::now();
    drop(rt);
    let waited = quit.elapsed();
    let still_open = !game.join(CLOSED).exists();

    write(game.join(TALK), b"");
    let closed = wait_for(&game.join(CLOSED), Duration::from_secs(30));
    // The process ends before its folder is deleted.
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        waited < Duration::from_secs(5) && still_open,
        "quitting took {waited:?} with a game open (still open: {still_open})"
    );
    assert!(closed, "the game got stuck: nobody reads what it writes");
}
