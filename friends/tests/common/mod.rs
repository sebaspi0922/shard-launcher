//! Several Shards in one process, each with its key and its file.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use shard_friends::*;
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

pub const NOW: i64 = 1_800_000_000;
pub const DOMAIN: &str = "brave-otter.cl.e4mc.link";

/// A place where peers find each other.
pub struct Lab {
    pub dir: TempDir,
    pub net: Net,
    pub timing: Timing,
}

pub struct Peer {
    pub node: Node,
    pub events: UnboundedReceiver<Event>,
    pub clock: Arc<AtomicI64>,
}

pub fn world() -> World {
    World {
        mc: "26.3".into(),
        loader: "fabric".into(),
        loader_version: Some("0.19.3".into()),
        mods: 4,
    }
}

pub fn hosting() -> Hosting {
    Hosting {
        world: world(),
        domain: DOMAIN.into(),
    }
}

pub fn key(n: u8) -> SecretKey {
    SecretKey::from_bytes(&[n; 32])
}

impl Lab {
    /// Without relays: over 127.0.0.1.
    pub fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            net: Net {
                relays: Relays::None,
                direct: true,
                lookup: Some(MemoryLookup::new()),
            },
            timing: Timing {
                retry_min: Duration::from_millis(300),
                retry_max: Duration::from_secs(1),
                idle: Duration::from_secs(3),
                ..Timing::default()
            },
        }
    }

    pub fn book(&self, n: u8) -> PathBuf {
        self.dir.path().join(format!("friends-{n}.json"))
    }

    /// Opens Shard `n` with the friends it had.
    pub async fn open_at(&self, n: u8, clock: i64) -> Peer {
        let clock = Arc::new(AtomicI64::new(clock));
        let mut opts = Options::new(key(n).to_bytes(), self.book(n));
        opts.net = self.net.clone();
        opts.timing = self.timing;
        let c = clock.clone();
        opts.clock = Arc::new(move || c.load(Ordering::Relaxed));
        let (node, events) = Node::start(opts).await.unwrap();
        Peer {
            node,
            events,
            clock,
        }
    }

    /// The same, with a name.
    pub async fn open(&self, n: u8, name: &str) -> Peer {
        let p = self.open_at(n, NOW).await;
        p.node.set_name(name).await.unwrap();
        p
    }

    /// Writes that all of them are friends already.
    pub fn befriend(&self, people: &[(u8, &str)]) {
        for (n, name) in people {
            let mut book = Book::load(&self.book(*n)).unwrap();
            book.name = (*name).to_owned();
            for (o, other) in people.iter().filter(|(o, _)| o != n) {
                book.friends.push(Person {
                    id: key(*o).public(),
                    name: (*other).to_owned(),
                });
            }
            book.save(&self.book(*n)).unwrap();
        }
    }
}

impl Peer {
    /// Waits until what is shown holds `cond`.
    pub async fn until(&self, what: &str, cond: impl Fn(&Snapshot) -> bool) -> Snapshot {
        self.within(Duration::from_secs(20), what, cond).await
    }

    pub async fn within(
        &self,
        t: Duration,
        what: &str,
        cond: impl Fn(&Snapshot) -> bool,
    ) -> Snapshot {
        let mut s = self.node.snapshot();
        let last = s.borrow().clone();
        match tokio::time::timeout(t, s.wait_for(|s| cond(s))).await {
            Ok(Ok(now)) => now.clone(),
            _ => panic!(
                "never happened: {what}\nat first: {last:#?}\nat the end: {:#?}",
                *self.node.snapshot().borrow()
            ),
        }
    }

    pub async fn event(&mut self) -> Event {
        tokio::time::timeout(Duration::from_secs(20), self.events.recv())
            .await
            .expect("an event")
            .expect("the node is open")
    }

    pub fn now(&self) -> Snapshot {
        self.node.snapshot().borrow().clone()
    }

    pub async fn sees(&self, name: &str) -> Snapshot {
        self.until(&format!("{name} is online"), |s| online(s, name))
            .await
    }

    pub async fn link(&self) -> Address {
        self.node.share().await.unwrap();
        let s = self.until("the link", |s| s.share.is_some()).await;
        s.share.unwrap().link.parse().unwrap()
    }
}

pub fn friend<'a>(s: &'a Snapshot, name: &str) -> Option<&'a Friend> {
    s.friends.iter().find(|f| f.name == name)
}

pub fn online(s: &Snapshot, name: &str) -> bool {
    friend(s, name).is_some_and(|f| matches!(f.presence, Presence::Online { .. }))
}

pub fn world_of(s: &Snapshot, name: &str) -> Option<World> {
    match &friend(s, name)?.presence {
        Presence::Online { world } => world.clone(),
        _ => None,
    }
}
