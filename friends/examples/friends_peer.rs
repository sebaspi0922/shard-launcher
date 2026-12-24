//! One side of the test between two real computers (`.github/workflows/lab-friends.yml`), with
//! the public relays:
//!
//!   friends_peer host CODE_FILE     writes its code there and waits for someone
//!   friends_peer guest CODE         adds that code and does the rest
//!
//! Everything is made up: the names, the world and its address, and no game opens. It prints how
//! long each step takes and never an IP address. `SHARD_FRIENDS_RELAY` uses a relay of a lab.

use std::path::Path;
use std::time::{Duration, Instant};

use shard_friends::*;
use tokio::time::{sleep, timeout};

const DOMAIN: &str = "brave-otter.cl.e4mc.link";
const STEP: Duration = Duration::from_secs(120);

fn world() -> World {
    World {
        mc: "26.3".into(),
        loader: "fabric".into(),
        loader_version: Some("0.19.3".into()),
        mods: 4,
    }
}

fn say(what: &str, since: Instant) {
    println!("| {what} | {:.2} s |", since.elapsed().as_secs_f64());
}

async fn until(node: &Node, what: &str, cond: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let mut s = node.snapshot();
    match timeout(STEP, s.wait_for(|s| cond(s))).await {
        Ok(Ok(s)) => s.clone(),
        _ => panic!("never happened: {what}: {:#?}", *node.snapshot().borrow()),
    }
}

fn online(s: &Snapshot) -> bool {
    s.friends
        .iter()
        .any(|f| matches!(f.presence, Presence::Online { .. }))
}

async fn open(dir: &Path, key: [u8; 32], direct: bool) -> Node {
    let start = Instant::now();
    let mut opts = Options::new(key, dir.join("friends.json"));
    opts.net.direct = direct;
    if let Ok(url) = std::env::var("SHARD_FRIENDS_RELAY") {
        opts.net.relays = Relays::Custom(vec![url]);
    }
    let (node, _events) = Node::start(opts).await.expect("the node");
    until(&node, "the relay", |s| s.service == Service::Ready).await;
    say("Connecting to the relay", start);
    node
}

/// How the messages travel, looking for a direct way during `wait`.
async fn route(node: &Node, wait: Duration) {
    let Some(id) = node.snapshot().borrow().friends.first().map(|f| f.id) else {
        return;
    };
    let start = Instant::now();
    let mut best = None;
    while start.elapsed() < wait {
        if let Some(r) = node.route(id).await {
            best = Some(r);
            if r.direct {
                break;
            }
        }
        sleep(Duration::from_millis(500)).await;
    }
    match best {
        Some(r) => println!(
            "| Route: {} | {} ms there and back |",
            if r.direct {
                "direct"
            } else {
                "through the relay"
            },
            r.rtt.as_millis()
        ),
        None => println!("| Route | unknown |"),
    }
}

fn memory() {
    if let Ok(s) = std::fs::read_to_string("/proc/self/status")
        && let Some(l) = s.lines().find(|l| l.starts_with("VmRSS"))
    {
        println!("| Memory of this program | {} |", l[6..].trim());
    }
}

async fn host(dir: &Path, key: [u8; 32], file: &str) {
    let node = open(dir, key, false).await;
    node.set_name("Ana").await.unwrap();
    node.share().await.unwrap();
    let code = until(&node, "the code", |s| s.share.is_some())
        .await
        .share
        .unwrap()
        .code;
    std::fs::write(file, code).unwrap();
    // The other computer still has to start.
    let mut s = node.snapshot();
    let asked = timeout(
        Duration::from_secs(540),
        s.wait_for(|s| !s.asking.is_empty()),
    );
    let who = asked.await.expect("someone asks").unwrap().asking[0].id;
    let start = Instant::now();
    node.answer(who, true).await.unwrap();
    until(&node, "the friend", online).await;
    say("From accepting to seeing them", start);
    node.host(Some(Hosting {
        world: world(),
        domain: DOMAIN.into(),
    }))
    .await;
    let start = Instant::now();
    node.invite(who).await.unwrap();
    until(&node, "they accept", |s| {
        s.friends
            .iter()
            .any(|f| f.invited == Some(InviteState::Coming))
    })
    .await;
    say("From inviting to knowing they accepted", start);
    route(&node, Duration::from_secs(3)).await;
    memory();
    until(&node, "they close", |s| !online(s)).await;
    let start = Instant::now();
    until(&node, "they open again", online).await;
    say("From closing Shard to being seen again", start);
    until(&node, "they close again", |s| !online(s)).await;
    node.close().await;

    println!("| *With direct connections* | |");
    let node = open(dir, key, true).await;
    until(&node, "the friend, direct", online).await;
    route(&node, Duration::from_secs(20)).await;
    let start = Instant::now();
    until(&node, "they vanish", |s| !online(s)).await;
    say("From the last look to noticing that they vanished", start);
    node.close().await;
}

async fn guest(dir: &Path, key: [u8; 32], code: &str) {
    let node = open(dir, key, false).await;
    node.set_name("Beto").await.unwrap();
    let start = Instant::now();
    node.add(code.trim().parse().expect("a code"))
        .await
        .expect("someone answers");
    say("Adding with the code", start);
    until(&node, "Ana", online).await;
    say("From typing the code to being friends", start);
    let s = until(&node, "the invitation", |s| !s.invites.is_empty()).await;
    assert_eq!(s.invites[0].world, world());
    let start = Instant::now();
    let got = node.join(s.invites[0].from).await.expect("the address");
    assert_eq!(got.domain, DOMAIN);
    say("From accepting to having the address", start);
    route(&node, Duration::from_secs(3)).await;
    memory();
    sleep(Duration::from_secs(5)).await;
    node.close().await;
    drop(node);

    let start = Instant::now();
    let node = open(dir, key, false).await;
    until(&node, "Ana again", online).await;
    say("From opening Shard to seeing a friend", start);
    sleep(Duration::from_secs(5)).await;
    node.close().await;
    drop(node);

    println!("| *With direct connections* | |");
    let node = open(dir, key, true).await;
    until(&node, "Ana, direct", online).await;
    route(&node, Duration::from_secs(20)).await;
    sleep(Duration::from_secs(5)).await;
    // Like a computer that loses its power: without a goodbye.
    println!("| Done | |");
    std::process::exit(0);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::env::temp_dir().join(format!("friends-peer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let key = new_key();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["host", file] => host(&dir, key, file).await,
        ["guest", code] => guest(&dir, key, code).await,
        _ => panic!("friends_peer host CODE_FILE | guest CODE"),
    }
    println!("| Done | |");
}
