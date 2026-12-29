//! The server of the worlds that are being looked at. There is none until the first one is opened,
//! one for all of them, and none again when nobody looks.

use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use ring::rand::{SecureRandom, SystemRandom};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout};

use super::http::{self, Body, Request, Response};
use super::save::Save;

/// The page says that it is still open every 45 seconds, or every minute if the browser holds it
/// back. A world without news for this long has no page.
const IDLE: Duration = Duration::from_secs(5 * 60);
/// Requests that are answered at once. A browser makes six.
const MAX_CONNECTIONS: usize = 32;
/// Bytes of the key, written in hexadecimal in the address.
const KEY_BYTES: usize = 32;

/// Files of the page: name in the address, type and content.
const PAGE: [(&str, &str, &[u8]); 19] = [
    ("", HTML, include_bytes!("page/index.html")),
    (
        "style.css",
        "text/css; charset=utf-8",
        include_bytes!("page/style.css"),
    ),
    ("blocks.mjs", SCRIPT, include_bytes!("page/blocks.mjs")),
    ("camera.mjs", SCRIPT, include_bytes!("page/camera.mjs")),
    ("chunks.mjs", SCRIPT, include_bytes!("page/chunks.mjs")),
    ("controls.mjs", SCRIPT, include_bytes!("page/controls.mjs")),
    ("main.mjs", SCRIPT, include_bytes!("page/main.mjs")),
    ("map.mjs", SCRIPT, include_bytes!("page/map.mjs")),
    ("matrices.mjs", SCRIPT, include_bytes!("page/matrices.mjs")),
    ("mesh.mjs", SCRIPT, include_bytes!("page/mesh.mjs")),
    ("nbt.mjs", SCRIPT, include_bytes!("page/nbt.mjs")),
    ("palette.mjs", SCRIPT, include_bytes!("page/palette.mjs")),
    ("renderer.mjs", SCRIPT, include_bytes!("page/renderer.mjs")),
    ("shaders.mjs", SCRIPT, include_bytes!("page/shaders.mjs")),
    ("textures.mjs", SCRIPT, include_bytes!("page/textures.mjs")),
    ("tiles.mjs", SCRIPT, include_bytes!("page/tiles.mjs")),
    ("viewer.mjs", SCRIPT, include_bytes!("page/viewer.mjs")),
    ("worker.mjs", SCRIPT, include_bytes!("page/worker.mjs")),
    ("workers.mjs", SCRIPT, include_bytes!("page/workers.mjs")),
];
const HTML: &str = "text/html; charset=utf-8";
const SCRIPT: &str = "text/javascript; charset=utf-8";
const JSON: &str = "application/json";

pub(crate) struct Server {
    /// Nothing until the first world is opened. It is held for an instant, never while waiting.
    running: Mutex<Option<Running>>,
    idle: Duration,
}

struct Running {
    port: u16,
    worlds: Vec<Served>,
    task: AbortHandle,
}

struct Served {
    key: String,
    save: Arc<Save>,
    seen: Instant,
}

impl Default for Server {
    fn default() -> Self {
        Self::with_idle(IDLE)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(running) = self.running().take() {
            running.task.abort();
        }
    }
}

impl Server {
    pub(super) fn with_idle(idle: Duration) -> Self {
        Self {
            running: Mutex::new(None),
            idle,
        }
    }

    fn running(&self) -> MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(super) fn port(&self) -> Option<u16> {
        self.running().as_ref().map(|running| running.port)
    }

    /// Adds a world and gives its address, that opens it to whoever has it.
    pub(super) fn serve(self: &Arc<Self>, save: Save) -> io::Result<String> {
        let mut key = [0; KEY_BYTES];
        SystemRandom::new()
            .fill(&mut key)
            .map_err(|_| io::Error::other("the system gave no random numbers"))?;
        let key = hex::encode(key);
        let mut slot = self.running();
        let running = match &mut *slot {
            Some(running) => running,
            none => none.insert(self.start()?),
        };
        let address = format!("http://127.0.0.1:{}/{key}/", running.port);
        running.worlds.push(Served {
            key,
            save: Arc::new(save),
            seen: Instant::now(),
        });
        Ok(address)
    }

    fn start(self: &Arc<Self>) -> io::Result<Running> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let listener = TcpListener::from_std(listener)?;
        let task = tokio::spawn(run(Arc::downgrade(self), listener, self.idle));
        Ok(Running {
            port,
            worlds: Vec::new(),
            task: task.abort_handle(),
        })
    }

    /// Forgets the worlds without a page. Says whether it was the last one: then the next world
    /// starts another server.
    fn is_over(&self) -> bool {
        let mut slot = self.running();
        let Some(running) = &mut *slot else {
            return true;
        };
        running
            .worlds
            .retain(|world| world.seen.elapsed() < self.idle);
        let over = running.worlds.is_empty();
        if over {
            *slot = None;
        }
        over
    }

    /// The world that a request asks for, and what of it. Nothing if the key or the host are not
    /// the ones that were given: another page could reach this port with a name of its own.
    fn find<'a>(&self, request: &'a Request) -> Option<(Arc<Save>, &'a str)> {
        let mut slot = self.running();
        let running = slot.as_mut()?;
        let (key, path) = request.target.strip_prefix('/')?.split_once('/')?;
        let mut found = None;
        for world in &mut running.worlds {
            if same_key(&world.key, key) {
                found = Some(world);
            }
        }
        let world = found?;
        if request.host != format!("127.0.0.1:{}", running.port) {
            return None;
        }
        world.seen = Instant::now();
        Some((world.save.clone(), path))
    }
}

/// Takes the same time wherever the first difference is.
fn same_key(right: &str, given: &str) -> bool {
    let differences = right
        .bytes()
        .zip(given.bytes())
        .fold(0, |sum, (a, b)| std::hint::black_box(sum | (a ^ b)));
    right.len() == given.len() && differences == 0
}

/// Answers until nobody looks at any world. Leaving closes the port and what was half done.
async fn run(server: Weak<Server>, listener: TcpListener, idle: Duration) {
    let mut connections = JoinSet::new();
    let mut check = tokio::time::interval(idle / 10);
    loop {
        tokio::select! {
            accepted = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                match accepted {
                    Ok((stream, _)) => {
                        connections.spawn(attend(server.clone(), stream));
                    }
                    // Too many files open, for example: it does not get better by insisting.
                    Err(_) => sleep(Duration::from_millis(100)).await,
                }
            }
            Some(_) = connections.join_next() => {}
            _ = check.tick() => {
                if server.upgrade().is_none_or(|server| server.is_over()) {
                    return;
                }
            }
        }
    }
}

async fn attend(server: Weak<Server>, mut stream: TcpStream) {
    let (response, with_body) = match http::read_request(&mut stream).await {
        Ok(request) => {
            let found = server.upgrade().and_then(|server| server.find(&request));
            let with_body = request.method != "HEAD";
            (answer(found, &request.method).await, with_body)
        }
        Err(response) => (response, true),
    };
    if http::write_response(&mut stream, response, with_body)
        .await
        .is_ok()
    {
        // What is left to read would make the system cut the connection before the answer arrives.
        let mut rest = tokio::io::sink();
        let mut stream = stream.take(1 << 20);
        let _ = timeout(
            Duration::from_secs(1),
            tokio::io::copy(&mut stream, &mut rest),
        )
        .await;
    }
}

async fn answer(found: Option<(Arc<Save>, &str)>, method: &str) -> Response {
    let Some((save, path)) = found else {
        return Response::not_found();
    };
    if !matches!(method, "GET" | "HEAD") {
        return Response::new("405 Method Not Allowed");
    }
    if let Some((_, kind, content)) = PAGE.iter().find(|(name, ..)| *name == path) {
        return Response::ok(kind, Body::Page(content));
    }
    match path {
        "world.json" => Response::ok(JSON, Body::Text(save.summary.clone())),
        "texts.json" => Response::ok(JSON, Body::Text(save.texts.clone())),
        _ => from_disk(save, path)
            .await
            .unwrap_or_else(Response::not_found),
    }
}

/// What needs the disk: whether the world is still there, and its regions. A path never comes from
/// the address, only two numbers do.
async fn from_disk(save: Arc<Save>, path: &str) -> Option<Response> {
    if path == "alive" {
        let exists = tokio::task::spawn_blocking(move || save.exists()).await;
        return exists.ok()?.then(|| Response::new("200 OK"));
    }
    let (x, z) = path.strip_prefix("region/")?.split_once('/')?;
    let (x, z) = (http::integer(x)?, http::integer(z)?);
    let region = tokio::task::spawn_blocking(move || save.region(x, z)).await;
    let (file, size) = region.ok()??;
    Some(Response::ok(
        "application/octet-stream",
        Body::File(file, size),
    ))
}
