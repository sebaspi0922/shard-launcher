//! Quick-access servers: own list (`servers.json`), ping with the Java Edition Server
//! List Ping protocol and import of `servers.dat`.
//!
//! The ping uses no authentication or accounts: it is the same exchange that the
//! multiplayer screen does (handshake, status request, ping/pong). If the address
//! carries no port, or 25565, the SRV `_minecraft._tcp.<host>` is queried and, if it does
//! not exist, port 25565 is used.
//!
//! The legacy 1.6 ping (`0xFE 0x01`) is not implemented: only servers older than 1.7
//! speak it.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex as StdMutex};
use std::time::{Duration, Instant};

use hickory_resolver::TokioResolver;
use hickory_resolver::proto::rr::RData;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::timeout_at;

use crate::fsutil::{read_json, write_json};
use crate::launcher::Core;
use crate::{Error, Result};

pub const SERVERS_SCHEMA: u32 = 1;
/// How long a status is valid in the ping cache.
pub const PING_CACHE_TTL: Duration = Duration::from_secs(30);
/// Maximum size of the status response.
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Players of the `sample` that are kept.
pub const MAX_SAMPLE: usize = 100;
/// Bytes of each name in the `sample`.
const MAX_SAMPLE_NAME_BYTES: usize = 256;
/// Bytes of the plain-text MOTD.
pub const MAX_MOTD_BYTES: usize = 4 * 1024;
/// Bytes of the version name.
pub const MAX_VERSION_BYTES: usize = 256;
/// Bytes of the base64 favicon (a 64×64 one is a few KiB).
pub const MAX_FAVICON_BASE64_BYTES: usize = 256 * 1024;
pub(crate) const DEFAULT_PORT: u16 = 25565;
const PING_CONCURRENCY: usize = 8;
const SRV_TIMEOUT: Duration = Duration::from_secs(4);
/// How long an address of a server has to connect before the next one is tried too.
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
/// Maximum wait for the pong once the status has been received.
const PONG_GRACE: Duration = Duration::from_secs(2);
/// Maximum size of `servers.dat` that is accepted.
const MAX_SERVERS_DAT: u64 = 8 * 1024 * 1024;
const FAVICON_PREFIX: &str = "data:image/png;base64,";

// ---------------------------------------------------------------------------
// Lista de servidores
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// `host` or `host:puerto` as the user wrote it.
    pub address: String,
    /// Instance used to join this server.
    #[serde(default)]
    pub instance_id: Option<String>,
    /// Account used to join; `None` = the active one.
    #[serde(default)]
    pub account_id: Option<String>,
    /// Fields that this version does not know (written by a newer Shard); they are kept as they
    /// are, like `Instance::extra`.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ServersFile {
    schema: u32,
    servers: Vec<Server>,
    /// Like `Server::extra`, at the top level.
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

impl Default for ServersFile {
    fn default() -> Self {
        Self {
            schema: SERVERS_SCHEMA,
            servers: Vec::new(),
            extra: Default::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct NewServer {
    /// Empty = the address.
    pub name: String,
    pub address: String,
    pub instance_id: Option<String>,
    pub account_id: Option<String>,
}

/// Changes to a server; `None` = do not touch. In the `Option<Option<_>>` fields,
/// `Some(None)` clears the value.
#[derive(Debug, Clone, Default)]
pub struct ServerPatch {
    pub name: Option<String>,
    pub address: Option<String>,
    pub instance_id: Option<Option<String>>,
    pub account_id: Option<Option<String>>,
}

/// Serializes the read-modify-write cycles of `servers.json`.
static SERVERS_LOCK: Mutex<()> = Mutex::const_new(());

fn not_found(id: &str) -> Error {
    Error::InvalidInput(format!("server {id} does not exist"))
}

impl Core {
    pub fn servers_file(&self) -> PathBuf {
        self.paths().root().join("servers.json")
    }

    async fn load_servers(&self) -> Result<ServersFile> {
        Ok(read_json(&self.servers_file()).await?.unwrap_or_default())
    }

    async fn save_servers(&self, file: &ServersFile) -> Result<()> {
        write_json(&self.servers_file(), file).await
    }

    pub async fn list_servers(&self) -> Result<Vec<Server>> {
        Ok(self.load_servers().await?.servers)
    }

    /// Like [`ping_servers`], but with the core in `--offline` it opens no socket: it
    /// returns `Error::Offline` with the first address. It is the way to query servers
    /// for whoever has a `Core` (CLI, UI, MCP).
    pub async fn ping_servers(&self, addresses: &[String]) -> Result<Vec<ServerStatus>> {
        if self.http().is_offline()
            && let Some(first) = addresses.first()
        {
            return Err(Error::Offline { url: first.clone() });
        }
        Ok(ping_servers(addresses).await)
    }

    pub async fn add_server(&self, new: NewServer) -> Result<Server> {
        let address = new.address.trim().to_owned();
        split_address(&address)?;
        let name = new.name.trim();
        let server = Server {
            id: uuid::Uuid::new_v4().to_string(),
            name: if name.is_empty() { &address } else { name }.to_owned(),
            address,
            instance_id: new.instance_id.filter(|s| !s.is_empty()),
            account_id: new.account_id.filter(|s| !s.is_empty()),
            extra: Default::default(),
        };
        let _guard = SERVERS_LOCK.lock().await;
        let _turn = self.save_turn("servers").await;
        let mut file = self.load_servers().await?;
        file.servers.push(server.clone());
        self.save_servers(&file).await?;
        Ok(server)
    }

    pub async fn update_server(&self, id: &str, patch: ServerPatch) -> Result<Server> {
        if let Some(address) = &patch.address {
            split_address(address.trim())?;
        }
        let _guard = SERVERS_LOCK.lock().await;
        let _turn = self.save_turn("servers").await;
        let mut file = self.load_servers().await?;
        let server = file
            .servers
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(|| not_found(id))?;
        if let Some(address) = patch.address {
            server.address = address.trim().to_owned();
        }
        if let Some(name) = patch.name {
            let name = name.trim();
            server.name = if name.is_empty() {
                server.address.clone()
            } else {
                name.to_owned()
            };
        }
        if let Some(instance) = patch.instance_id {
            server.instance_id = instance.filter(|s| !s.is_empty());
        }
        if let Some(account) = patch.account_id {
            server.account_id = account.filter(|s| !s.is_empty());
        }
        let updated = server.clone();
        self.save_servers(&file).await?;
        Ok(updated)
    }

    /// Removes a server from the list and returns it.
    pub async fn remove_server(&self, id: &str) -> Result<Server> {
        let _guard = SERVERS_LOCK.lock().await;
        let _turn = self.save_turn("servers").await;
        let mut file = self.load_servers().await?;
        let pos = file
            .servers
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| not_found(id))?;
        let removed = file.servers.remove(pos);
        self.save_servers(&file).await?;
        Ok(removed)
    }

    /// Moves a server to position `new_index` (clamped to the end of the list).
    pub async fn move_server(&self, id: &str, new_index: usize) -> Result<Vec<Server>> {
        let _guard = SERVERS_LOCK.lock().await;
        let _turn = self.save_turn("servers").await;
        let mut file = self.load_servers().await?;
        let pos = file
            .servers
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| not_found(id))?;
        let server = file.servers.remove(pos);
        let index = new_index.min(file.servers.len());
        file.servers.insert(index, server);
        self.save_servers(&file).await?;
        Ok(file.servers)
    }

    /// Adds to the list the servers of `<game>/servers.dat` of the instance that are not
    /// already there (by address). Hidden ones are ignored. Returns how many were added.
    pub async fn import_servers_dat(&self, instance_id: &str) -> Result<usize> {
        let instance = self.get_instance(instance_id).await?;
        let path = self.instance_game_dir(&instance.id)?.join("servers.dat");
        let found = read_servers_dat(&path).await?;
        if found.is_empty() {
            return Ok(0);
        }
        let _guard = SERVERS_LOCK.lock().await;
        let _turn = self.save_turn("servers").await;
        let mut file = self.load_servers().await?;
        let mut added = 0;
        for (name, address) in found {
            let key = address.to_lowercase();
            if file
                .servers
                .iter()
                .any(|s| s.address.trim().to_lowercase() == key)
            {
                continue;
            }
            file.servers.push(Server {
                id: uuid::Uuid::new_v4().to_string(),
                name,
                address,
                instance_id: Some(instance.id.clone()),
                account_id: None,
                extra: Default::default(),
            });
            added += 1;
        }
        if added > 0 {
            self.save_servers(&file).await?;
        }
        Ok(added)
    }
}

// ---------------------------------------------------------------------------
// servers.dat
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
struct DatFile {
    #[serde(default)]
    servers: Vec<DatServer>,
}

#[derive(Debug, Default, Deserialize)]
struct DatServer {
    #[serde(default)]
    name: String,
    #[serde(default)]
    ip: String,
    #[serde(default)]
    hidden: bool,
}

/// `(name, address)` of the visible servers of the file. A file that does not exist
/// gives an empty list.
async fn read_servers_dat(path: &std::path::Path) -> Result<Vec<(String, String)>> {
    let bytes = match tokio::fs::metadata(path).await {
        Ok(m) if m.len() > MAX_SERVERS_DAT => {
            return Err(Error::InvalidInput(format!(
                "{} is too large",
                path.display()
            )));
        }
        Ok(_) => tokio::fs::read(path)
            .await
            .map_err(|e| Error::io(path, e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(path, e)),
    };
    parse_servers_dat(&bytes).map_err(|e| {
        Error::InvalidInput(format!(
            "{} is not a valid servers.dat: {e}",
            path.display()
        ))
    })
}

pub(crate) fn parse_servers_dat(
    bytes: &[u8],
) -> std::result::Result<Vec<(String, String)>, String> {
    // The normal thing is uncompressed NBT; just in case, gzip is accepted.
    let unzipped;
    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .take(MAX_SERVERS_DAT)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        unzipped = out;
        &unzipped[..]
    } else {
        bytes
    };
    crate::nbt::check(bytes)?;
    let file: DatFile = fastnbt::from_bytes(bytes).map_err(|e| e.to_string())?;
    Ok(file
        .servers
        .into_iter()
        .filter(|s| !s.hidden)
        .filter_map(|s| {
            let ip = s.ip.trim().to_owned();
            split_address(&ip).ok()?;
            let name = match crate::instance::one_line_name(&s.name) {
                name if name.is_empty() => ip.clone(),
                name => name,
            };
            Some((name, ip))
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Direcciones
// ---------------------------------------------------------------------------

/// `host[:port]` -> `(host, port)`. The port is `None` if none was written.
/// IPv6 goes in brackets when it carries a port (`[::1]:25565`).
pub fn split_address(address: &str) -> Result<(String, Option<u16>)> {
    let s = address.trim();
    let bad = || Error::InvalidInput(format!("invalid server address: {s:?}"));
    if s.is_empty() || s.contains(char::is_whitespace) || s.contains('/') {
        return Err(bad());
    }
    let parse_port = |p: &str| p.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad);
    let (host, port) = if let Some(rest) = s.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(bad)?;
        match tail {
            "" => (host, None),
            t => (
                host,
                Some(parse_port(t.strip_prefix(':').ok_or_else(bad)?)?),
            ),
        }
    } else {
        match s.rsplit_once(':') {
            Some((host, port)) if !host.contains(':') => (host, Some(parse_port(port)?)),
            _ => (s, None),
        }
    };
    if host.is_empty() {
        return Err(bad());
    }
    Ok((host.to_owned(), port))
}

/// `host:port`, with the brackets that [`split_address`] asks of an IPv6 address.
pub(crate) fn display_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

// ---------------------------------------------------------------------------
// Protocolo: VarInt y paquetes
// ---------------------------------------------------------------------------

/// Encodes a VarInt (up to 5 bytes; negatives take 5).
pub fn encode_varint(value: i32) -> Vec<u8> {
    let mut v = value as u32;
    let mut out = Vec::with_capacity(5);
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return out;
        }
        out.push(byte | 0x80);
    }
}

/// Decodes a VarInt from the start of `buf`: `(value, bytes used)`.
/// `None` if it is incomplete or goes past 5 bytes.
pub fn decode_varint(buf: &[u8]) -> Option<(i32, usize)> {
    let mut value: u32 = 0;
    for (i, byte) in buf.iter().take(5).enumerate() {
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            // The fifth byte can only contribute 4 bits.
            if i == 4 && byte & 0xf0 != 0 {
                return None;
            }
            return Some((value as i32, i + 1));
        }
    }
    None
}

async fn read_varint<R: AsyncRead + Unpin>(r: &mut R) -> std::io::Result<i32> {
    let mut buf = [0u8; 5];
    for i in 0..5 {
        buf[i] = r.read_u8().await?;
        if buf[i] & 0x80 == 0 {
            return decode_varint(&buf[..=i])
                .map(|(v, _)| v)
                .ok_or_else(invalid_varint);
        }
    }
    Err(invalid_varint())
}

fn invalid_varint() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid VarInt")
}

/// Prepends the length to the content (id + data).
fn frame(body: &[u8]) -> Vec<u8> {
    let mut out = encode_varint(body.len() as i32);
    out.extend_from_slice(body);
    out
}

fn handshake_packet(protocol: i32, host: &str, port: u16) -> Vec<u8> {
    let mut body = vec![0x00];
    body.extend(encode_varint(protocol));
    body.extend(encode_varint(host.len() as i32));
    body.extend_from_slice(host.as_bytes());
    body.extend_from_slice(&port.to_be_bytes());
    body.extend(encode_varint(1)); // siguiente estado: status
    frame(&body)
}

/// Lee un paquete: `(id, datos)`. Rechaza longitudes fuera de `1..=max`.
async fn read_packet<R: AsyncRead + Unpin>(
    r: &mut R,
    max: usize,
) -> std::result::Result<(i32, Vec<u8>), String> {
    let len = read_varint(r).await.map_err(|e| format!("read: {e}"))?;
    if len <= 0 {
        return Err("invalid packet length".into());
    }
    if len as usize > max {
        return Err(format!("response too large ({len} bytes; max {max})"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)
        .await
        .map_err(|e| format!("read: {e}"))?;
    let (id, used) = decode_varint(&buf).ok_or("invalid packet id")?;
    buf.drain(..used);
    Ok((id, buf))
}

// ---------------------------------------------------------------------------
// Server status
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerStatus {
    /// Address as requested.
    pub address: String,
    pub online: bool,
    pub latency_ms: u64,
    pub version_name: String,
    pub protocol: i32,
    pub players_online: u32,
    pub players_max: u32,
    pub sample: Vec<String>,
    pub motd_plain: String,
    pub favicon_png_base64: Option<String>,
    /// `host:port` that was connected to (after resolving the SRV).
    pub resolved: String,
    /// Reason if it is not online.
    pub error: Option<String>,
}

impl ServerStatus {
    fn failed(address: &str, resolved: String, error: String) -> Self {
        Self {
            address: address.to_owned(),
            online: false,
            latency_ms: 0,
            version_name: String::new(),
            protocol: 0,
            players_online: 0,
            players_max: 0,
            sample: Vec::new(),
            motd_plain: String::new(),
            favicon_png_base64: None,
            resolved,
            error: Some(error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PingOptions {
    pub connect_timeout: Duration,
    /// Total time for the exchange once connected.
    pub io_timeout: Duration,
    pub max_response: usize,
    /// Protocol version of the handshake; -1 = "does not matter".
    pub protocol: i32,
}

impl Default for PingOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            io_timeout: Duration::from_secs(5),
            max_response: MAX_RESPONSE_BYTES,
            protocol: -1,
        }
    }
}

type CacheMap = HashMap<String, (Instant, ServerStatus)>;
static PING_CACHE: LazyLock<StdMutex<CacheMap>> = LazyLock::new(Default::default);

fn cache_key(address: &str) -> String {
    address.trim().to_lowercase()
}

fn cache_get(key: &str, ttl: Duration) -> Option<ServerStatus> {
    let cache = PING_CACHE.lock().ok()?;
    let (at, status) = cache.get(key)?;
    (at.elapsed() < ttl).then(|| status.clone())
}

fn cache_put(key: String, status: &ServerStatus) {
    if let Ok(mut cache) = PING_CACHE.lock() {
        cache.retain(|_, (at, _)| at.elapsed() < PING_CACHE_TTL);
        cache.insert(key, (Instant::now(), status.clone()));
    }
}

/// Queries the status of a server, with a 30 s cache. A server that is down gives
/// `online: false` with the reason in `error`, and is asked again the next time; only a
/// badly written address is an error.
pub async fn ping_server(address: &str) -> Result<ServerStatus> {
    split_address(address)?;
    let key = cache_key(address);
    if let Some(hit) = cache_get(&key, PING_CACHE_TTL) {
        return Ok(ServerStatus {
            address: address.to_owned(),
            ..hit
        });
    }
    let status = ping_server_with(address, &PingOptions::default()).await?;
    if status.online {
        cache_put(key, &status);
    }
    Ok(status)
}

/// Like [`ping_server`], without a cache and with options.
pub async fn ping_server_with(address: &str, opts: &PingOptions) -> Result<ServerStatus> {
    let (host, port) = split_address(address)?;
    let host = ascii_host(host);
    let (target_host, target_port) = resolve_endpoint(&host, port).await;
    let resolved = display_endpoint(&target_host, target_port);
    let started = Instant::now();
    let connect = tokio::time::timeout(opts.connect_timeout, async {
        let addresses = tokio::net::lookup_host((target_host.as_str(), target_port)).await?;
        connect_first(addresses).await
    })
    .await;
    let mut stream = match connect {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => {
            return Ok(ServerStatus::failed(
                address,
                resolved,
                format!("could not connect: {e}"),
            ));
        }
        Err(_) => {
            return Ok(ServerStatus::failed(
                address,
                resolved,
                format!(
                    "connection timed out ({} s)",
                    opts.connect_timeout.as_secs_f32()
                ),
            ));
        }
    };
    let _ = stream.set_nodelay(true);
    let connect_ms = started.elapsed().as_millis() as u64;

    // The handshake carries the host the user wrote (not the one of the SRV) and the real port.
    match exchange(&mut stream, &host, target_port, opts).await {
        Ok((json, latency)) => {
            let mut status = status_from_json(&json, address, resolved);
            status.latency_ms = latency.map_or(connect_ms, |d| d.as_millis() as u64);
            Ok(status)
        }
        Err(e) => Ok(ServerStatus::failed(address, resolved, e)),
    }
}

/// The first address that connects. Each one starts when the one before fails or has not answered
/// in [`NEXT_ADDRESS`]: one that stays silent does not use up the time of the others.
async fn connect_first(
    mut addresses: impl Iterator<Item = SocketAddr>,
) -> std::io::Result<TcpStream> {
    let mut tries = tokio::task::JoinSet::new();
    let mut failed = std::io::Error::other("the name has no addresses");
    loop {
        if let Some(address) = addresses.next() {
            tries.spawn(TcpStream::connect(address));
        } else if tries.is_empty() {
            return Err(failed);
        }
        match tokio::time::timeout(NEXT_ADDRESS, tries.join_next()).await {
            Ok(Some(Ok(Ok(stream)))) => return Ok(stream),
            Ok(Some(Ok(Err(e)))) => failed = e,
            Ok(Some(Err(e))) => failed = e.into(),
            Ok(None) | Err(_) => {}
        }
    }
}

/// Handshake, status request and ping. Returns the JSON and the ping latency (`None`
/// if the server did not answer the ping).
async fn exchange(
    stream: &mut TcpStream,
    host: &str,
    port: u16,
    opts: &PingOptions,
) -> std::result::Result<(Value, Option<Duration>), String> {
    let deadline = tokio::time::Instant::now() + opts.io_timeout;
    let timed_out = || format!("no response in {} s", opts.io_timeout.as_secs_f32());

    let mut request = handshake_packet(opts.protocol, host, port);
    request.extend(frame(&[0x00])); // status request
    stream
        .write_all(&request)
        .await
        .map_err(|e| format!("write: {e}"))?;

    let (id, data) = timeout_at(deadline, read_packet(stream, opts.max_response))
        .await
        .map_err(|_| timed_out())??;
    if id != 0x00 {
        return Err(format!("unexpected packet 0x{id:02x}"));
    }
    let json = parse_status_payload(&data)?;

    // Ping/pong: if it fails, the status is already in hand and it goes on without this latency.
    let token = fastrand::i64(..);
    let mut ping = vec![0x01];
    ping.extend_from_slice(&token.to_be_bytes());
    let pong_deadline = deadline.min(tokio::time::Instant::now() + PONG_GRACE);
    let sent = Instant::now();
    let pong = async {
        stream.write_all(&frame(&ping)).await.ok()?;
        let (id, data) = read_packet(stream, 64).await.ok()?;
        (id == 0x01 && data.len() == 8).then(|| sent.elapsed())
    };
    let latency = timeout_at(pong_deadline, pong).await.ok().flatten();
    Ok((json, latency))
}

/// Data of the status response: a string with a VarInt length.
fn parse_status_payload(data: &[u8]) -> std::result::Result<Value, String> {
    let (len, used) = decode_varint(data).ok_or("invalid status response")?;
    let body = data
        .get(used..)
        .filter(|b| len >= 0 && b.len() >= len as usize)
        .ok_or("truncated status response")?;
    let text = std::str::from_utf8(&body[..len as usize]).map_err(|_| "response is not UTF-8")?;
    let json: Value = serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    if !json.is_object() {
        return Err("the status response is not an object".into());
    }
    Ok(json)
}

fn status_from_json(json: &Value, address: &str, resolved: String) -> ServerStatus {
    let count = |v: Option<&Value>| {
        v.and_then(Value::as_u64)
            .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
    };
    let players = json.get("players");
    let sample = players
        .and_then(|p| p.get("sample"))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| p.get("name").and_then(Value::as_str))
                .take(MAX_SAMPLE)
                .map(|n| truncate_chars(strip_legacy_codes(n), MAX_SAMPLE_NAME_BYTES))
                .collect()
        })
        .unwrap_or_default();
    let version = json.get("version");
    ServerStatus {
        address: address.to_owned(),
        online: true,
        latency_ms: 0,
        version_name: version
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .map(|n| truncate_chars(strip_legacy_codes(n), MAX_VERSION_BYTES))
            .unwrap_or_default(),
        protocol: version
            .and_then(|v| v.get("protocol"))
            .and_then(Value::as_i64)
            .and_then(|p| i32::try_from(p).ok())
            .unwrap_or(0),
        players_online: count(players.and_then(|p| p.get("online"))),
        players_max: count(players.and_then(|p| p.get("max"))),
        sample,
        motd_plain: json
            .get("description")
            .map(|d| truncate_chars(chat_to_plain(d), MAX_MOTD_BYTES))
            .unwrap_or_default(),
        favicon_png_base64: json
            .get("favicon")
            .and_then(Value::as_str)
            .and_then(parse_favicon),
        resolved,
        error: None,
    }
}

/// Cuts `s` to at most `max` bytes, without splitting a UTF-8 character.
fn truncate_chars(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut end = max;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// `data:image/png;base64,XXXX` -> `XXXX` (without line breaks). A favicon that goes
/// past `MAX_FAVICON_BASE64_BYTES` is discarded (a cut one would not be an image).
fn parse_favicon(s: &str) -> Option<String> {
    let b64: String = s
        .strip_prefix(FAVICON_PREFIX)?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    (!b64.is_empty()
        && b64.len() <= MAX_FAVICON_BASE64_BYTES
        && b64
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')))
    .then_some(b64)
}

// ---------------------------------------------------------------------------
// Texto de chat
// ---------------------------------------------------------------------------

/// Strips the `§x` formatting codes (and `§x§r§r§g§g§b§b`).
pub fn strip_legacy_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '§' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Chat component (string, object with `text`/`extra`, list) -> plain text.
pub fn chat_to_plain(component: &Value) -> String {
    let mut raw = String::new();
    push_chat(component, &mut raw, 0);
    strip_legacy_codes(&raw)
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

fn push_chat(v: &Value, out: &mut String, depth: u32) {
    if depth > 32 {
        return;
    }
    match v {
        Value::String(s) => out.push_str(s),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::Bool(b) => out.push_str(&b.to_string()),
        Value::Array(list) => list.iter().for_each(|c| push_chat(c, out, depth + 1)),
        Value::Object(map) => {
            match (map.get("text"), map.get("translate")) {
                (Some(text), _) => push_chat(text, out, depth + 1),
                (None, Some(Value::String(key))) => out.push_str(key),
                _ => {}
            }
            if let Some(extra) = map.get("extra") {
                push_chat(extra, out, depth + 1);
            }
        }
        Value::Null => {}
    }
}

// ---------------------------------------------------------------------------
// Resolution (SRV)
// ---------------------------------------------------------------------------

/// Not every system resolves an international name (`müller.example`): its ASCII form (`xn--…`)
/// works in all of them.
pub(crate) fn ascii_host(host: String) -> String {
    if host.is_ascii() {
        return host;
    }
    url::Host::parse(&host).map_or(host, |ascii| ascii.to_string())
}

/// Without a port, or with 25565 written, as in the game: SRV `_minecraft._tcp.<host>`; if there is
/// none, `host:25565`.
pub(crate) async fn resolve_endpoint(host: &str, port: Option<u16>) -> (String, u16) {
    if let Some(port) = port.filter(|p| *p != DEFAULT_PORT) {
        return (host.to_owned(), port);
    }
    if host.parse::<IpAddr>().is_err()
        && let Ok(Some(found)) = tokio::time::timeout(SRV_TIMEOUT, lookup_srv(host)).await
    {
        return found;
    }
    (host.to_owned(), DEFAULT_PORT)
}

async fn lookup_srv(host: &str) -> Option<(String, u16)> {
    #[cfg(test)]
    if let Ok(resolver) = tests::RESOLVER.try_with(Clone::clone) {
        return srv_with(&resolver, host).await;
    }
    let resolver = TokioResolver::builder_tokio().ok()?.build().ok()?;
    srv_with(&resolver, host).await
}

async fn srv_with(resolver: &TokioResolver, host: &str) -> Option<(String, u16)> {
    // The trailing dot prevents the search domain list from being applied.
    let lookup = resolver
        .srv_lookup(format!("_minecraft._tcp.{}.", host.trim_end_matches('.')))
        .await
        .ok()?;
    let records = lookup.answers().iter().filter_map(|r| match &r.data {
        RData::SRV(srv) => Some(SrvRecord {
            priority: srv.priority,
            weight: srv.weight,
            port: srv.port,
            target: srv.target.to_ascii(),
        }),
        _ => None,
    });
    pick_srv(records.collect())
}

#[derive(Debug, Clone, PartialEq)]
struct SrvRecord {
    priority: u16,
    weight: u16,
    port: u16,
    target: String,
}

/// Lowest priority first and, on a tie, highest weight. Discards the `.` target
/// (service not available, RFC 2782) and port 0.
fn pick_srv(mut records: Vec<SrvRecord>) -> Option<(String, u16)> {
    records.retain(|r| r.port != 0 && !r.target.trim_end_matches('.').is_empty());
    records.sort_by(|a, b| a.priority.cmp(&b.priority).then(b.weight.cmp(&a.weight)));
    let best = records.into_iter().next()?;
    Some((best.target.trim_end_matches('.').to_owned(), best.port))
}

// ---------------------------------------------------------------------------
// Varios servidores
// ---------------------------------------------------------------------------

/// Queries several addresses at once (up to 8 in parallel). The result keeps the
/// input order; a badly written address gives `online: false`. It does not know about
/// `--offline`: whoever has a `Core` must use [`Core::ping_servers`].
pub async fn ping_servers(addresses: &[String]) -> Vec<ServerStatus> {
    let gate = Arc::new(Semaphore::new(PING_CONCURRENCY));
    let mut tasks = tokio::task::JoinSet::new();
    for (index, address) in addresses.iter().cloned().enumerate() {
        let gate = gate.clone();
        tasks.spawn(async move {
            let _permit = gate.acquire_owned().await;
            let status = ping_server(&address)
                .await
                .unwrap_or_else(|e| ServerStatus::failed(&address, String::new(), e.to_string()));
            (index, status)
        });
    }
    let mut out: Vec<Option<ServerStatus>> = vec![None; addresses.len()];
    while let Some(joined) = tasks.join_next().await {
        if let Ok((index, status)) = joined {
            out[index] = Some(status);
        }
    }
    out.into_iter()
        .zip(addresses)
        .map(|(status, address)| {
            status.unwrap_or_else(|| {
                ServerStatus::failed(address, String::new(), "task interrupted".into())
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;
    use crate::Options;
    use crate::instance::{GameVersion, LoaderKind, NewInstance};
    use crate::secrets::MemoryStore;
    use crate::testutil::core;

    tokio::task_local! {
        /// Asked instead of the system's one by what runs in its scope.
        pub(super) static RESOLVER: TokioResolver;
    }

    // -- VarInt -------------------------------------------------------------

    #[test]
    fn varint_vectores_conocidos() {
        let cases: &[(i32, &[u8])] = &[
            (0, &[0x00]),
            (1, &[0x01]),
            (127, &[0x7f]),
            (128, &[0x80, 0x01]),
            (255, &[0xff, 0x01]),
            (25565, &[0xdd, 0xc7, 0x01]),
            (2_097_151, &[0xff, 0xff, 0x7f]),
            (i32::MAX, &[0xff, 0xff, 0xff, 0xff, 0x07]),
            (-1, &[0xff, 0xff, 0xff, 0xff, 0x0f]),
            (i32::MIN, &[0x80, 0x80, 0x80, 0x80, 0x08]),
        ];
        for (value, bytes) in cases {
            assert_eq!(&encode_varint(*value), bytes, "codificar {value}");
            assert_eq!(decode_varint(bytes), Some((*value, bytes.len())), "{value}");
        }
    }

    #[test]
    fn varint_invalidos() {
        assert_eq!(decode_varint(&[]), None);
        assert_eq!(decode_varint(&[0x80]), None); // incompleto
        assert_eq!(decode_varint(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x01]), None); // 6 bytes
        assert_eq!(decode_varint(&[0xff, 0xff, 0xff, 0xff, 0x7f]), None); // desborda 32 bits
        // With data after it, it consumes only its own.
        assert_eq!(decode_varint(&[0x05, 0xaa, 0xbb]), Some((5, 1)));
    }

    #[tokio::test]
    async fn varint_asincrono() {
        for v in [0, 1, 300, -1, i32::MAX, i32::MIN] {
            let bytes = encode_varint(v);
            assert_eq!(read_varint(&mut &bytes[..]).await.unwrap(), v);
        }
        let too_long = [0x80u8; 6];
        assert!(read_varint(&mut &too_long[..]).await.is_err());
        assert!(read_varint(&mut &[0x80u8][..]).await.is_err()); // EOF
    }

    // -- Texto --------------------------------------------------------------

    #[test]
    fn chat_a_texto_plano() {
        assert_eq!(chat_to_plain(&json!("§aHola §lmundo§r")), "Hola mundo");
        assert_eq!(
            chat_to_plain(&json!({"text": "A", "color": "red", "extra": [
                {"text": "B", "bold": true},
                "C",
                {"text": "D", "extra": [{"text": "E"}]}
            ]})),
            "ABCDE"
        );
        assert_eq!(
            chat_to_plain(&json!([{"text": "uno "}, {"text": "dos"}])),
            "uno dos"
        );
        // Legacy hexadecimal colors and padded lines.
        assert_eq!(
            chat_to_plain(&json!({"text": "    §x§f§f§0§0§0§0Servidor\n   §7línea 2   "})),
            "Servidor\nlínea 2"
        );
        assert_eq!(
            chat_to_plain(&json!({"translate": "chat.hola"})),
            "chat.hola"
        );
        assert_eq!(chat_to_plain(&json!(null)), "");
        assert_eq!(chat_to_plain(&json!({"text": 7})), "7");
        // Anidamiento absurdo: no desborda la pila.
        let mut deep = json!({"text": "fin"});
        for _ in 0..500 {
            deep = json!({"text": "", "extra": [deep]});
        }
        assert_eq!(chat_to_plain(&deep), "");
        // Trailing § with no character after it.
        assert_eq!(strip_legacy_codes("ab§"), "ab");
    }

    #[test]
    fn direcciones() {
        let ok = |s: &str| split_address(s).unwrap();
        assert_eq!(ok("mc.hypixel.net"), ("mc.hypixel.net".into(), None));
        assert_eq!(ok(" mc.org:1234 "), ("mc.org".into(), Some(1234)));
        assert_eq!(ok("[::1]:25566"), ("::1".into(), Some(25566)));
        assert_eq!(ok("[::1]"), ("::1".into(), None));
        assert_eq!(ok("::1"), ("::1".into(), None));
        assert_eq!(ok("127.0.0.1:1"), ("127.0.0.1".into(), Some(1)));
        for bad in [
            "",
            "  ",
            "a b",
            ":25565",
            "host:",
            "host:0",
            "host:70000",
            "host:x",
            "a/b",
            "[::1",
        ] {
            assert!(split_address(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn srv_elige_prioridad_y_peso() {
        let rec = |priority, weight, port, target: &str| SrvRecord {
            priority,
            weight,
            port,
            target: target.into(),
        };
        let picked = pick_srv(vec![
            rec(10, 5, 1, "b.example.com."),
            rec(5, 1, 2, "c.example.com."),
            rec(5, 9, 3, "a.example.com."),
        ]);
        assert_eq!(picked, Some(("a.example.com".into(), 3)));
        assert_eq!(pick_srv(vec![rec(0, 0, 25565, ".")]), None);
        assert_eq!(pick_srv(vec![rec(0, 0, 0, "x.com.")]), None);
        assert_eq!(pick_srv(vec![]), None);
    }

    // -- SRV contra un DNS falso -----------------------------------------------

    fn dns_name(name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for label in name.trim_end_matches('.').split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out
    }

    fn dns_srv(priority: u16, weight: u16, port: u16, target: &str) -> Vec<u8> {
        let mut rdata = Vec::new();
        for n in [priority, weight, port] {
            rdata.extend_from_slice(&n.to_be_bytes());
        }
        rdata.extend(dns_name(target));
        // Name by pointer to the question's, type SRV, class IN, TTL 60.
        let mut rr = vec![0xc0, 0x0c, 0x00, 33, 0x00, 0x01, 0, 0, 0, 60];
        rr.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
        rr.extend(rdata);
        rr
    }

    /// UDP DNS that answers SRV (or NXDOMAIN for names with `missing`).
    async fn fake_dns() -> std::net::SocketAddr {
        let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok((n, peer)) = socket.recv_from(&mut buf).await {
                let query = &buf[..n];
                let end = query[12..].iter().position(|b| *b == 0).unwrap() + 12 + 1 + 4;
                let qname = String::from_utf8_lossy(&query[13..end - 5]).into_owned();
                let mut reply = query[..end].to_vec();
                reply[2..4].copy_from_slice(&[0x81, 0x80]);
                reply[6..12].copy_from_slice(&[0; 6]);
                if qname.contains("missing") {
                    reply[3] = 0x83; // NXDOMAIN
                } else {
                    reply[7] = 2; // two answers
                    reply.extend(dns_srv(20, 1, 1, "backup.example.com"));
                    let target = if qname.contains("xn--") {
                        "xn--mller-kva.example"
                    } else {
                        "mc-eu.example.com"
                    };
                    reply.extend(dns_srv(10, 5, 25570, target));
                }
                let _ = socket.send_to(&reply, peer).await;
            }
        });
        addr
    }

    /// A resolver that asks [`fake_dns`].
    async fn fake_resolver() -> TokioResolver {
        use hickory_resolver::config::{NameServerConfig, ResolverConfig};
        use hickory_resolver::net::runtime::TokioRuntimeProvider;

        let addr = fake_dns().await;
        let mut ns = NameServerConfig::udp(addr.ip());
        ns.connections[0].port = addr.port();
        TokioResolver::builder_with_config(
            ResolverConfig::from_name_servers(vec![ns]),
            TokioRuntimeProvider::default(),
        )
        .build()
        .unwrap()
    }

    #[tokio::test]
    async fn srv_con_dns_falso() {
        let resolver = fake_resolver().await;
        assert_eq!(
            srv_with(&resolver, "play.example.com").await,
            Some(("mc-eu.example.com".to_owned(), 25570))
        );
        assert_eq!(srv_with(&resolver, "missing.example.com").await, None);
        // An international name stays in the ASCII form that every system resolves.
        assert_eq!(
            srv_with(&resolver, "xn--mller-kva.example").await,
            Some(("xn--mller-kva.example".to_owned(), 25570))
        );
    }

    /// The game looks up the record when the port is 25565, written or not.
    #[tokio::test]
    async fn the_default_port_written_follows_the_srv_record() {
        let resolver = fake_resolver().await;
        for (port, expected) in [
            (None, ("mc-eu.example.com", 25570)),
            (Some(25565), ("mc-eu.example.com", 25570)),
            (Some(25566), ("play.example.com", 25566)),
        ] {
            let endpoint = resolve_endpoint("play.example.com", port);
            let (host, found) = RESOLVER.scope(resolver.clone(), endpoint).await;
            assert_eq!((host.as_str(), found), expected, "{port:?}");
        }
    }

    /// Up to 1.16.5 the game connects to `--server` and `--port` as they are: Join has to give it
    /// the place that the ping reached. With quick play the game looks up the record itself.
    #[tokio::test]
    async fn join_without_quick_play_goes_where_the_ping_goes() {
        let dir = tempfile::tempdir().unwrap();
        let online = crate::testutil::core_un_intento(dir.path(), false).await;
        let offline = crate::testutil::core_un_intento(dir.path(), true).await;
        online.add_offline_account("Alex").await.unwrap();
        // Two installed versions: nothing to download.
        let paths = online.paths();
        let write = |path: std::path::PathBuf, bytes: &[u8]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        let index = br#"{"objects": {}}"#;
        write(paths.assets_dir().join("indexes/i.json"), index);
        let file = |bytes: &[u8]| {
            json!({"id": "i", "url": "http://127.0.0.1:9/x", "size": bytes.len(),
                   "sha1": crate::testutil::sha1_hex(bytes)})
        };
        let quick_play = json!({"game": [{
            "rules": [{"action": "allow", "features": {"is_quick_play_multiplayer": true}}],
            "value": ["--quickPlayMultiplayer", "${quickPlayMultiplayer}"],
        }]});
        let mut ids = Vec::new();
        let mut manifest = json!({"latest": {"release": "new", "snapshot": "new"}, "versions": []});
        for (mc, key, args) in [
            ("old", "minecraftArguments", json!("--version old")),
            ("new", "arguments", quick_play),
        ] {
            let version = json!({"id": mc, "assetIndex": file(index), "libraries": [],
                                 "downloads": {"client": file(b"client")}, key: args})
            .to_string();
            let mut listed = file(version.as_bytes());
            listed["id"] = mc.into();
            manifest["versions"].as_array_mut().unwrap().push(listed);
            let version_dir = paths.versions_dir().join(mc);
            write(version_dir.join(format!("{mc}.json")), version.as_bytes());
            write(version_dir.join(format!("{mc}.jar")), b"client");
            let new = NewInstance {
                name: mc.into(),
                game: GameVersion {
                    mc: mc.into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            };
            let id = online.create_instance(new).await.unwrap().id;
            let java = std::env::current_exe().unwrap();
            online
                .update_instance(&id, |i| i.java.path = Some(java))
                .await
                .unwrap();
            ids.push(id);
        }
        online
            .http()
            .seed_cache(crate::meta::MANIFEST_URL, &manifest.to_string())
            .await;

        let resolver = fake_resolver().await;
        let (old, new) = (&ids[0], &ids[1]);
        let mapped = "--server mc-eu.example.com --port 25570";
        let named = "--server play.example.com --port 25565";
        let other_port = "--server play.example.com --port 25566";
        let missing = "--server missing.example.com --port 25565";
        let ascii = "--server xn--mller-kva.missing.example --port 25565";
        let quick = "--quickPlayMultiplayer play.example.com";
        let quick_port = "--quickPlayMultiplayer play.example.com:25565";
        for (core, id, address, expected) in [
            (&online, old, "play.example.com", mapped),
            (&online, old, "play.example.com:25565", mapped),
            // Without a record, or with another port written, the address stays.
            (&online, old, "missing.example.com", missing),
            (&online, old, "play.example.com:25566", other_port),
            // The game does not resolve an international name as it is written.
            (&online, old, "müller.missing.example", ascii),
            (&online, old, "müller.missing.example:25565", ascii),
            // `--offline` asks nobody.
            (&offline, old, "play.example.com", named),
            (&offline, old, "play.example.com:25565", named),
            (&offline, old, "müller.missing.example", ascii),
            // The game has the server in its list as the person wrote it.
            (&online, new, "play.example.com", quick),
            (&online, new, "play.example.com:25565", quick_port),
        ] {
            let opts = crate::launch::LaunchOptions {
                server: Some(address.into()),
                ..Default::default()
            };
            let launch = RESOLVER.scope(resolver.clone(), core.prepare_launch(id, &opts));
            let args = launch.await.unwrap().1.args.join(" ");
            assert!(args.ends_with(expected), "{address}: {args}");
        }
    }

    // -- Servidor SLP falso ---------------------------------------------------

    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Normal,
        /// Anuncia un paquete de 3 MB.
        Oversized,
        /// Accepts and says nothing.
        Silent,
        /// Answers the status and closes without a pong.
        NoPong,
    }

    type Handshake = (i32, String, u16, i32);

    struct Fake {
        address: String,
        connections: Arc<AtomicUsize>,
        handshake: Arc<StdMutex<Option<Handshake>>>,
    }

    fn status_json() -> Value {
        json!({
            "version": {"name": "Paper 1.21.1", "protocol": 767},
            "players": {
                "max": 100,
                "online": 3,
                "sample": [
                    {"name": "Alex", "id": "00000000-0000-0000-0000-000000000001"},
                    {"name": "§aSteve", "id": "00000000-0000-0000-0000-000000000002"}
                ]
            },
            "description": {"text": "", "extra": [
                {"text": "  Mi ", "color": "gold"},
                {"text": "servidor", "bold": true},
                {"text": "\n§7segunda línea"}
            ]},
            "favicon": "data:image/png;base64,iVBORw0KGgo=\nAAAA",
            "enforcesSecureChat": true
        })
    }

    async fn fake_server(mode: Mode, status: Value, pong_delay: Duration) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let connections = Arc::new(AtomicUsize::new(0));
        let handshake = Arc::new(StdMutex::new(None));
        let (conns, hs) = (connections.clone(), handshake.clone());
        let text = status.to_string();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                conns.fetch_add(1, Ordering::SeqCst);
                let (hs, text) = (hs.clone(), text.clone());
                tokio::spawn(async move {
                    let _ = serve(&mut stream, mode, &text, pong_delay, &hs).await;
                });
            }
        });
        Fake {
            address,
            connections,
            handshake,
        }
    }

    async fn serve(
        s: &mut TcpStream,
        mode: Mode,
        text: &str,
        pong_delay: Duration,
        handshake: &StdMutex<Option<Handshake>>,
    ) -> std::result::Result<(), String> {
        if mode == Mode::Silent {
            tokio::time::sleep(Duration::from_secs(30)).await;
            return Ok(());
        }
        let (id, data) = read_packet(s, 4096).await?;
        assert_eq!(id, 0x00);
        let (protocol, mut at) = decode_varint(&data).ok_or("protocolo")?;
        let (len, used) = decode_varint(&data[at..]).ok_or("longitud")?;
        at += used;
        let host = String::from_utf8(data[at..at + len as usize].to_vec()).unwrap();
        at += len as usize;
        let port = u16::from_be_bytes([data[at], data[at + 1]]);
        let (state, _) = decode_varint(&data[at + 2..]).ok_or("estado")?;
        *handshake.lock().unwrap() = Some((protocol, host, port, state));

        let (id, data) = read_packet(s, 16).await?;
        assert_eq!((id, data.len()), (0x00, 0)); // status request

        if mode == Mode::Oversized {
            s.write_all(&encode_varint(3_000_000)).await.ok();
            s.write_all(&[0u8; 1024]).await.ok();
            tokio::time::sleep(Duration::from_secs(30)).await;
            return Ok(());
        }
        let mut body = vec![0x00];
        body.extend(encode_varint(text.len() as i32));
        body.extend_from_slice(text.as_bytes());
        s.write_all(&frame(&body))
            .await
            .map_err(|e| e.to_string())?;
        if mode == Mode::NoPong {
            return Ok(());
        }
        let (id, ping) = read_packet(s, 16).await?;
        assert_eq!(id, 0x01);
        tokio::time::sleep(pong_delay).await;
        let mut pong = vec![0x01];
        pong.extend(ping);
        s.write_all(&frame(&pong))
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn fast() -> PingOptions {
        PingOptions {
            connect_timeout: Duration::from_secs(2),
            io_timeout: Duration::from_millis(400),
            ..PingOptions::default()
        }
    }

    #[tokio::test]
    async fn ping_completo() {
        let fake = fake_server(Mode::Normal, status_json(), Duration::from_millis(60)).await;
        let status = ping_server_with(&fake.address, &PingOptions::default())
            .await
            .unwrap();
        assert!(status.online, "{:?}", status.error);
        assert_eq!(status.error, None);
        assert_eq!(status.address, fake.address);
        assert_eq!(status.resolved, fake.address);
        assert_eq!(status.version_name, "Paper 1.21.1");
        assert_eq!(status.protocol, 767);
        assert_eq!((status.players_online, status.players_max), (3, 100));
        assert_eq!(status.sample, vec!["Alex", "Steve"]);
        assert_eq!(status.motd_plain, "Mi servidor\nsegunda línea");
        assert_eq!(
            status.favicon_png_base64.as_deref(),
            Some("iVBORw0KGgo=AAAA")
        );
        assert!(
            (60..2000).contains(&status.latency_ms),
            "latencia {}",
            status.latency_ms
        );
        let (protocol, host, port, state) = fake.handshake.lock().unwrap().clone().unwrap();
        assert_eq!((protocol, host.as_str(), state), (-1, "127.0.0.1", 1));
        assert_eq!(port.to_string(), fake.address.rsplit(':').next().unwrap());
    }

    #[tokio::test]
    async fn ping_con_descripcion_de_texto_y_sin_extras() {
        let json = json!({"version": {"name": "1.8.9", "protocol": 47}, "description": "§bHola"});
        let fake = fake_server(Mode::Normal, json, Duration::ZERO).await;
        let status = ping_server_with(&fake.address, &fast()).await.unwrap();
        assert!(status.online);
        assert_eq!(status.motd_plain, "Hola");
        assert_eq!((status.players_online, status.players_max), (0, 0));
        assert!(status.sample.is_empty());
        assert_eq!(status.favicon_png_base64, None);
    }

    #[tokio::test]
    async fn rechaza_respuesta_enorme() {
        let fake = fake_server(Mode::Oversized, status_json(), Duration::ZERO).await;
        let status = ping_server_with(&fake.address, &fast()).await.unwrap();
        assert!(!status.online);
        assert!(
            status.error.as_deref().unwrap().contains("too large"),
            "{:?}",
            status.error
        );
    }

    #[tokio::test]
    async fn servidor_mudo_agota_el_tiempo() {
        let fake = fake_server(Mode::Silent, status_json(), Duration::ZERO).await;
        let started = Instant::now();
        let status = ping_server_with(&fake.address, &fast()).await.unwrap();
        assert!(!status.online);
        assert!(status.error.as_deref().unwrap().contains("no response"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn sin_pong_usa_la_latencia_de_conexion() {
        let fake = fake_server(Mode::NoPong, status_json(), Duration::ZERO).await;
        let status = ping_server_with(&fake.address, &fast()).await.unwrap();
        assert!(status.online, "{:?}", status.error);
        assert!(status.latency_ms < 400);
    }

    #[tokio::test]
    async fn puerto_cerrado_y_json_roto() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        drop(listener);
        // Windows retries for about 2 s before considering the port closed.
        let patient = PingOptions {
            connect_timeout: Duration::from_secs(10),
            ..fast()
        };
        let status = ping_server_with(&address, &patient).await.unwrap();
        assert!(!status.online);
        assert!(status.error.unwrap().contains("could not connect"));

        // JSON that is not an object.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = read_packet(&mut s, 4096).await;
            let _ = read_packet(&mut s, 16).await;
            let text = "[1,2]";
            let mut body = vec![0x00];
            body.extend(encode_varint(text.len() as i32));
            body.extend_from_slice(text.as_bytes());
            s.write_all(&frame(&body)).await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let status = ping_server_with(&address, &fast()).await.unwrap();
        assert!(!status.online);
        assert!(status.error.unwrap().contains("is not an object"));

        assert!(
            ping_server_with("host con espacios", &fast())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn cache_de_30_segundos() {
        let fake = fake_server(Mode::Normal, status_json(), Duration::ZERO).await;
        let a = ping_server(&fake.address).await.unwrap();
        let b = ping_server(&fake.address.to_uppercase()).await.unwrap();
        assert!(a.online);
        assert_eq!(fake.connections.load(Ordering::SeqCst), 1);
        assert_eq!(a.version_name, b.version_name);
        // Expired: it is not used.
        assert!(cache_get(&cache_key(&fake.address), Duration::ZERO).is_none());
        assert!(cache_get(&cache_key(&fake.address), PING_CACHE_TTL).is_some());
    }

    /// The UI files each status under its `address`: an answer from the cache carries the one
    /// that was asked for, not the spelling of whoever asked first.
    #[tokio::test]
    async fn the_cache_answers_with_the_address_that_was_asked_for() {
        let fake = fake_server(Mode::Normal, status_json(), Duration::ZERO).await;
        let port = fake.address.rsplit(':').next().unwrap();
        for address in [format!("Localhost:{port}"), format!("localhost:{port}")] {
            let status = ping_server(&address).await.unwrap();
            assert!(status.online, "{:?}", status.error);
            assert_eq!(status.address, address);
        }
        assert_eq!(fake.connections.load(Ordering::SeqCst), 1);
    }

    /// "Refresh status" right after starting the server: the failure before it is not kept.
    #[tokio::test]
    async fn a_server_that_did_not_answer_is_asked_again() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            // The first query is hung up on; the second one gets its answer.
            drop(listener.accept().await.unwrap());
            let (mut s, _) = listener.accept().await.unwrap();
            let (text, seen) = (status_json().to_string(), StdMutex::new(None));
            let _ = serve(&mut s, Mode::Normal, &text, Duration::ZERO, &seen).await;
        });
        assert!(!ping_server(&address).await.unwrap().online);
        let status = ping_server(&address).await.unwrap();
        assert!(status.online, "{:?}", status.error);
    }

    /// Full-width letters are the only international name that leads to this machine without a
    /// DNS: their ASCII form is `localhost`.
    #[tokio::test]
    async fn an_international_name_is_resolved_in_its_ascii_form() {
        let fake = fake_server(Mode::Normal, status_json(), Duration::ZERO).await;
        let port = fake.address.rsplit(':').next().unwrap();
        let address = format!("ｌｏｃａｌｈｏｓｔ:{port}");
        let status = ping_server_with(&address, &PingOptions::default())
            .await
            .unwrap();
        assert!(status.online, "{:?}", status.error);
        assert_eq!(status.address, address);
        let (_, host, _, _) = fake.handshake.lock().unwrap().clone().unwrap();
        assert_eq!(host, "localhost");
    }

    /// A name often has an IPv6 address that the router drops without a word and an IPv4 one where
    /// the server is.
    #[tokio::test]
    async fn a_silent_first_address_does_not_hide_the_server() {
        // Nobody accepts here: once its queue is full, a new connection gets no answer.
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let silent = socket.local_addr().unwrap();
        let _listener = socket.listen(0).unwrap();
        let wait = Duration::from_millis(200);
        let mut queue = Vec::new();
        while let Ok(Ok(s)) = tokio::time::timeout(wait, TcpStream::connect(silent)).await {
            queue.push(s);
        }

        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = server.local_addr().unwrap();
        let connect = connect_first([silent, up].into_iter());
        let connected = tokio::time::timeout(Duration::from_secs(5), connect).await;
        let stream = connected
            .expect("only the first address was tried")
            .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), up);
    }

    #[tokio::test]
    async fn varios_a_la_vez_en_orden() {
        let mut fakes = Vec::new();
        for _ in 0..12 {
            fakes.push(fake_server(Mode::Normal, status_json(), Duration::from_millis(20)).await);
        }
        let mut addresses: Vec<String> = fakes.iter().map(|f| f.address.clone()).collect();
        addresses.insert(3, "dirección mala".into());
        let started = Instant::now();
        let list = ping_servers(&addresses).await;
        assert_eq!(list.len(), 13);
        for (address, status) in addresses.iter().zip(&list) {
            assert_eq!(&status.address, address);
        }
        assert!(!list[3].online);
        assert!(list.iter().enumerate().all(|(i, s)| i == 3 || s.online));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn core_con_offline_no_hace_ping() {
        let fake = fake_server(Mode::Normal, status_json(), Duration::ZERO).await;
        let dir = tempfile::tempdir().unwrap();
        let direcciones = vec![fake.address.clone()];

        // Control: without `offline` the ping reaches the server.
        let online = Core::open(Options {
            data_dir: Some(dir.path().join("online")),
            secrets: Some(Arc::new(MemoryStore::default())),
            offline: false,
            ..Options::default()
        })
        .await
        .unwrap();
        let lista = online.ping_servers(&direcciones).await.unwrap();
        assert!(lista[0].online);
        assert_eq!(fake.connections.load(Ordering::SeqCst), 1);

        let offline = core(&dir.path().join("offline")).await;
        // With `offline` it does not even try to resolve a name.
        let con_nombre = vec![fake.address.clone(), "no.existe:25565".into()];
        let err = offline.ping_servers(&con_nombre).await.unwrap_err();
        assert_eq!(err.kind(), "offline");
        assert_eq!(
            fake.connections.load(Ordering::SeqCst),
            1,
            "con offline se abrió una conexión"
        );
        // Without addresses there is nothing to query.
        assert!(offline.ping_servers(&[]).await.unwrap().is_empty());
    }

    // -- Lista ----------------------------------------------------------------

    fn new(name: &str, address: &str) -> NewServer {
        NewServer {
            name: name.into(),
            address: address.into(),
            ..NewServer::default()
        }
    }

    /// Like `accounts.json` and `settings.json`: what a newer Shard wrote in `servers.json` is
    /// still there after this one saves, and the `schema` is not lowered.
    #[tokio::test]
    async fn saving_keeps_what_a_newer_shard_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let newer = json!({
            "schema": 2,
            "groups": [{"id": "g1", "name": "Friends"}],
            "servers": [
                {"id": "a", "name": "A", "address": "a.example.com",
                 "instance_id": null, "account_id": null, "group": "g1"},
            ],
        });
        std::fs::write(core.servers_file(), newer.to_string()).unwrap();
        core.add_server(new("B", "b.example.com")).await.unwrap();
        core.move_server("a", 1).await.unwrap();
        let saved: Value =
            serde_json::from_slice(&std::fs::read(core.servers_file()).unwrap()).unwrap();
        assert_eq!(saved["schema"], 2);
        assert_eq!(saved["groups"], newer["groups"]);
        assert_eq!(saved["servers"][1], newer["servers"][0]);
    }

    #[tokio::test]
    async fn crud_de_servidores() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        assert!(core.list_servers().await.unwrap().is_empty());

        let a = core
            .add_server(new("Uno", "uno.example.com"))
            .await
            .unwrap();
        let b = core
            .add_server(new("", " dos.example.com:1234 "))
            .await
            .unwrap();
        let c = core
            .add_server(NewServer {
                instance_id: Some("mi-mundo".into()),
                account_id: Some(String::new()),
                ..new("Tres", "[::1]:25570")
            })
            .await
            .unwrap();
        assert_eq!(b.name, "dos.example.com:1234");
        assert_eq!(b.address, "dos.example.com:1234");
        assert_eq!(c.instance_id.as_deref(), Some("mi-mundo"));
        assert_eq!(c.account_id, None);
        assert!(uuid::Uuid::parse_str(&a.id).is_ok());
        assert!(core.add_server(new("x", "mala dirección")).await.is_err());

        let ids = |l: &[Server]| l.iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        let list = core.list_servers().await.unwrap();
        assert_eq!(ids(&list), vec![a.id.clone(), b.id.clone(), c.id.clone()]);

        // Persistence with the expected schema.
        let raw: Value =
            serde_json::from_slice(&std::fs::read(core.servers_file()).unwrap()).unwrap();
        assert_eq!(raw["schema"], 1);
        assert_eq!(raw["servers"][2]["instance_id"], "mi-mundo");

        let updated = core
            .update_server(
                &a.id,
                ServerPatch {
                    name: Some("Uno bis".into()),
                    address: Some("nuevo.example.com".into()),
                    instance_id: Some(Some("otra".into())),
                    account_id: Some(Some("cuenta".into())),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            (updated.name.as_str(), updated.address.as_str()),
            ("Uno bis", "nuevo.example.com")
        );
        let cleared = core
            .update_server(
                &a.id,
                ServerPatch {
                    instance_id: Some(None),
                    ..ServerPatch::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(cleared.instance_id, None);
        assert_eq!(cleared.account_id.as_deref(), Some("cuenta"));
        assert!(
            core.update_server(
                &a.id,
                ServerPatch {
                    address: Some("x y".into()),
                    ..ServerPatch::default()
                }
            )
            .await
            .is_err()
        );
        assert!(
            core.update_server("no-existe", ServerPatch::default())
                .await
                .is_err()
        );

        let moved = core.move_server(&c.id, 0).await.unwrap();
        assert_eq!(ids(&moved), vec![c.id.clone(), a.id.clone(), b.id.clone()]);
        let moved = core.move_server(&c.id, 99).await.unwrap();
        assert_eq!(ids(&moved), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
        assert!(core.move_server("no-existe", 0).await.is_err());

        let removed = core.remove_server(&b.id).await.unwrap();
        assert_eq!(removed.id, b.id);
        assert_eq!(core.list_servers().await.unwrap().len(), 2);
        assert!(core.remove_server(&b.id).await.is_err());
    }

    // -- servers.dat -------------------------------------------------------------

    #[derive(Serialize)]
    struct DatOut {
        servers: Vec<DatServerOut>,
    }

    #[derive(Serialize)]
    struct DatServerOut {
        name: String,
        ip: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
    }

    fn dat_server(name: &str, ip: &str, icon: bool, hidden: Option<bool>) -> DatServerOut {
        DatServerOut {
            name: name.into(),
            ip: ip.into(),
            icon: icon.then(|| "iVBORw0KGgo=".into()),
            hidden,
        }
    }

    /// While another process (the app and the CLI) adds a server, any change made here waits for
    /// it: both stay. `SERVERS_LOCK` is of the whole process, so the other one is its turn.
    #[tokio::test]
    async fn two_processes_changing_the_list_at_once_keep_both_changes() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let a = core.add_server(new("A", "a.example.com")).await.unwrap();
        for (change, expected) in [
            ("add", &["A", "B", "add"][..]),
            ("rename", &["rename", "B", "add", "B"]),
            ("move", &["B", "add", "B", "B", "rename"]),
            ("remove", &["B", "add", "B", "B", "B"]),
        ] {
            let turn = core.save_turn("servers").await;
            let mut other = core.load_servers().await.unwrap();
            let here = async {
                match change {
                    "add" => drop(core.add_server(new("add", "b.example.com")).await.unwrap()),
                    "rename" => {
                        let patch = ServerPatch {
                            name: Some("rename".into()),
                            ..ServerPatch::default()
                        };
                        core.update_server(&a.id, patch).await.unwrap();
                    }
                    "move" => drop(core.move_server(&a.id, 99).await.unwrap()),
                    _ => drop(core.remove_server(&a.id).await.unwrap()),
                }
            };
            let there = async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let id = uuid::Uuid::new_v4().to_string();
                other.servers.push(Server {
                    id,
                    name: "B".into(),
                    ..a.clone()
                });
                core.save_servers(&other).await.unwrap();
                drop(turn);
            };
            tokio::join!(here, there);
            let list = core.list_servers().await.unwrap();
            let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
            assert_eq!(names, expected, "{change}");
        }
    }

    #[test]
    fn a_name_from_servers_dat_is_one_short_line() {
        let long = format!("Uno\t{}", "\n".repeat(1000));
        let raw = fastnbt::to_bytes(&DatOut {
            servers: vec![
                dat_server(&long, "a.example.com", false, None),
                dat_server("\n\n\t", "b.example.com", false, None),
            ],
        })
        .unwrap();
        let found = parse_servers_dat(&raw).unwrap();
        assert!(found[0].0.starts_with("Uno"), "{:?}", found[0].0);
        assert!(found[0].0.chars().count() <= crate::instance::MAX_NAME);
        assert!(!found[0].0.contains(char::is_control), "{:?}", found[0].0);
        assert_eq!(found[1].0, "b.example.com");
    }

    #[tokio::test]
    async fn importa_servers_dat() {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let inst = core
            .create_instance(NewInstance {
                name: "Con servidores".into(),
                game: GameVersion {
                    mc: "1.21.1".into(),
                    loader: LoaderKind::Vanilla,
                    loader_version: None,
                    extra: Default::default(),
                },
            })
            .await
            .unwrap();
        // Without a file: nothing to import.
        assert_eq!(core.import_servers_dat(&inst.id).await.unwrap(), 0);

        let bytes = fastnbt::to_bytes(&DatOut {
            servers: vec![
                dat_server("Hypixel", "mc.hypixel.net", true, None),
                dat_server("Oculto", "oculto.example.com", false, Some(true)),
                dat_server("Visible", "visible.example.com:25570", false, Some(false)),
                dat_server("", "sin-nombre.example.com", false, None),
                dat_server("Mala", "dirección mala", false, None),
                dat_server("Duplicado", "MC.HYPIXEL.NET", false, None),
            ],
        })
        .unwrap();
        std::fs::write(
            core.instance_game_dir(&inst.id)
                .unwrap()
                .join("servers.dat"),
            &bytes,
        )
        .unwrap();
        core.add_server(new("Ya estaba", "visible.example.com:25570"))
            .await
            .unwrap();

        assert_eq!(core.import_servers_dat(&inst.id).await.unwrap(), 2);
        let list = core.list_servers().await.unwrap();
        let by_addr = |a: &str| list.iter().find(|s| s.address == a).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(by_addr("mc.hypixel.net").name, "Hypixel");
        assert_eq!(
            by_addr("mc.hypixel.net").instance_id.as_deref(),
            Some(inst.id.as_str())
        );
        assert_eq!(
            by_addr("sin-nombre.example.com").name,
            "sin-nombre.example.com"
        );
        assert_eq!(by_addr("visible.example.com:25570").name, "Ya estaba");
        assert_eq!(by_addr("visible.example.com:25570").instance_id, None);
        // Idempotente.
        assert_eq!(core.import_servers_dat(&inst.id).await.unwrap(), 0);
        assert!(core.import_servers_dat("no-existe").await.is_err());
    }

    #[test]
    fn servers_dat_comprimido_y_roto() {
        let plain = fastnbt::to_bytes(&DatOut {
            servers: vec![dat_server("A", "a.example.com", false, None)],
        })
        .unwrap();
        let mut gz = Vec::new();
        {
            use std::io::Write;
            let mut enc = flate2::write::GzEncoder::new(&mut gz, flate2::Compression::fast());
            enc.write_all(&plain).unwrap();
            enc.finish().unwrap();
        }
        let expected = vec![("A".to_owned(), "a.example.com".to_owned())];
        assert_eq!(parse_servers_dat(&plain).unwrap(), expected);
        assert_eq!(parse_servers_dat(&gz).unwrap(), expected);
        assert!(parse_servers_dat(b"no es nbt").is_err());
        assert!(parse_servers_dat(&[]).is_err());
        // Valid NBT without the list: empty.
        let empty = fastnbt::to_bytes(&json!({})).unwrap();
        assert!(parse_servers_dat(&empty).unwrap().is_empty());
    }

    /// A gzip of a few KB with millions of empty compounds used to give a `Vec<DatServer>`
    /// of hundreds of MB. Now it is an error, plain or compressed.
    #[test]
    fn servers_dat_con_millones_de_compuestos_vacios_en_pocos_bytes() {
        use crate::nbt::arbitrario::{gzip, servidores_vacios};
        let plano = servidores_vacios(4_000_000);
        let bomba = gzip(&plano);
        assert!(bomba.len() < 16 * 1024, "{} bytes", bomba.len());
        assert!(parse_servers_dat(&bomba).is_err());
        assert!(parse_servers_dat(&plano).is_err());
        // With few servers, the same file is read (without ip: none is valid).
        assert!(
            parse_servers_dat(&gzip(&servidores_vacios(1000)))
                .unwrap()
                .is_empty()
        );
    }

    /// What weighs is not only how many elements it carries: 2^19-1 one-field compounds
    /// (about 215 MB alive) or one-element lists fit in a few KB of gzip and passed the
    /// element cap. In an ignored field or as the `servers` list itself it is an error;
    /// with fewer, it is read.
    #[test]
    fn servers_dat_con_compuestos_o_listas_pequenos_en_pocos_bytes() {
        use crate::nbt::arbitrario::{compuestos_de_un_campo, gzip, listas_de_un_elemento};
        for forma in [compuestos_de_un_campo, listas_de_un_elemento] {
            let plano = forma((1 << 19) - 1);
            let bomba = gzip(&plano);
            assert!(bomba.len() < 16 * 1024, "{} bytes", bomba.len());
            assert!(parse_servers_dat(&bomba).is_err());
            assert!(parse_servers_dat(&plano).is_err());
            assert!(parse_servers_dat(&gzip(&forma(1000))).unwrap().is_empty());
        }
        // The compounds of a field like the `servers` list (of `DatServer`).
        let como_servers = |n: usize| {
            let mut b = compuestos_de_un_campo(n);
            b.splice(3..7, [0x09, 0, 7, b's', b'e', b'r', b'v', b'e', b'r', b's']);
            b
        };
        assert!(parse_servers_dat(&gzip(&como_servers((1 << 19) - 1))).is_err());
        assert!(
            parse_servers_dat(&gzip(&como_servers(1000)))
                .unwrap()
                .is_empty()
        );
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::{config, json_value, weird_string};

    /// NBT of a root compound with a list or array of declared length `len`.
    fn nbt_with_len(tag: u8, elem: Option<u8>, len: i32) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, tag, 0, 7];
        b.extend_from_slice(b"servers");
        if let Some(e) = elem {
            b.push(e);
        }
        b.extend_from_slice(&len.to_be_bytes());
        b.extend_from_slice(&[0; 16]);
        b
    }

    proptest! {
        #![proptest_config(config(256))]

        #[test]
        fn varint_de_ida_y_vuelta(v in any::<i32>()) {
            let enc = encode_varint(v);
            prop_assert!(enc.len() <= 5);
            prop_assert_eq!(decode_varint(&enc), Some((v, enc.len())));
        }

        #[test]
        fn varint_con_bytes_cualquiera(bytes in prop::collection::vec(any::<u8>(), 0..8)) {
            if let Some((v, used)) = decode_varint(&bytes) {
                prop_assert!((1..=5).contains(&used));
                // It may come unnormalized (`80 00` is 0): the value is compared.
                prop_assert_eq!(decode_varint(&encode_varint(v)).map(|(x, _)| x), Some(v));
            }
        }

        /// What is accepted as an address is written and read back the same.
        #[test]
        fn direcciones(s in prop_oneof![
            weird_string(),
            "\\[?[a-z0-9.:]{0,12}\\]?(:[0-9]{0,6})?",
        ]) {
            if let Ok((host, port)) = split_address(&s) {
                prop_assert!(!host.is_empty());
                if let Some(p) = port {
                    prop_assert_eq!(split_address(&display_endpoint(&host, p)).unwrap(), (host, Some(p)));
                }
            }
            let _ = crate::launch::parse_server(&s);
        }

        #[test]
        fn servers_dat_con_bytes_cualquiera(
            mut bytes in prop_oneof![
                prop::collection::vec(any::<u8>(), 0..256),
                // Almost NBT: small tags and lengths after a root compound.
                prop::collection::vec(prop::sample::select(&[0u8, 0, 0, 1, 1, 8, 9, 10, 11, b'x'][..]), 0..64)
                    .prop_map(|b| [&[0x0a, 0, 0][..], &b].concat()),
            ],
            gz in any::<bool>(),
        ) {
            if gz {
                use std::io::Write;
                let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                e.write_all(&bytes).unwrap();
                bytes = e.finish().unwrap();
            }
            let _ = parse_servers_dat(&bytes);
        }

        /// A `servers.dat` with nesting from 1 to about 3000 levels and `End` lists (also in
        /// gzip): it never panics or overflows the stack, and if it nests more than 128
        /// levels or carries an `End` list with elements it is an error.
        #[test]
        fn servers_dat_anidado_o_con_listas_de_end(n in crate::nbt::arbitrario::nbt(), gz in any::<bool>()) {
            let bytes = if gz {
                use std::io::Write;
                let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                e.write_all(&n.bytes).unwrap();
                e.finish().unwrap()
            } else {
                n.bytes.clone()
            };
            let result = parse_servers_dat(&bytes);
            if n.debe_rechazarse() {
                prop_assert!(result.is_err(), "profundidad {}", n.depth);
            }
        }

        #[test]
        fn respuesta_de_estado_cualquiera(
            data in prop::collection::vec(any::<u8>(), 0..64),
            json in json_value(),
            extra in -3i32..3,
        ) {
            let _ = parse_status_payload(&data);
            let text = json.to_string();
            let mut framed = encode_varint((text.len() as i32).saturating_add(extra));
            framed.extend_from_slice(text.as_bytes());
            if let Ok(v) = parse_status_payload(&framed) {
                let _ = status_from_json(&v, "x", String::new());
            }
            let _ = chat_to_plain(&json);
        }

        #[test]
        fn textos_con_codigos(s in "[§a-z0-9 \\n]{0,40}|\\PC{0,40}") {
            let plain = strip_legacy_codes(&s);
            prop_assert!(!plain.contains('§'));
            let _ = parse_favicon(&s);
            let _ = parse_favicon(&format!("{FAVICON_PREFIX}{s}"));
        }
    }

    // Few cases: each one builds a JSON of up to 200 000 players.
    proptest! {
        #![proptest_config(config(24))]

        /// A hostile server does not put huge lists or texts in the UI: the `sample`, the
        /// MOTD, the version and the favicon are bounded, and short texts pass intact.
        #[test]
        fn campos_del_ping_con_tope(
            n_sample in prop_oneof![0usize..300, 100_000usize..200_001],
            name_char in prop::sample::select(&['a', 'ñ', '€', '😀'][..]),
            name_len in 0usize..400,
            motd_len in prop_oneof![0usize..200, 4_090usize..4_100, 5_000usize..400_000],
            motd_char in prop::sample::select(&['a', 'ñ', '€', '😀'][..]),
            version_len in prop_oneof![0usize..40, 60usize..262, 300usize..50_000],
            version_char in prop::sample::select(&['v', 'ñ', '€', '😀'][..]),
            fav_len in prop_oneof![0usize..1000, 262_142usize..262_147, 300_000usize..400_000],
        ) {
            let motd: String = std::iter::repeat_n(motd_char, motd_len).collect();
            let version: String = std::iter::repeat_n(version_char, version_len).collect();
            let favicon = format!("{FAVICON_PREFIX}{}", "A".repeat(fav_len));
            // Names of up to 1 600 bytes. Only the first 100 entries count: the rest carry a
            // short name so the 200 000-entry JSON does not weigh hundreds of MB.
            let name: String = std::iter::repeat_n(name_char, name_len).collect();
            let sample: Vec<Value> = (0..n_sample)
                .map(|i| serde_json::json!({"name": if i < 100 { name.as_str() } else { "x" }}))
                .collect();
            let json = serde_json::json!({
                "version": {"name": version, "protocol": 1},
                "players": {"online": 1, "max": 2, "sample": sample},
                "description": motd,
                "favicon": favicon,
            });
            let st = status_from_json(&json, "x", String::new());
            prop_assert!(st.sample.len() <= 100);
            prop_assert_eq!(st.sample.len(), n_sample.min(100));
            // Each name ends up at 256 bytes at most, is a prefix of the original (without
            // splitting a character) and, if it already fit, comes out intact.
            for n in &st.sample {
                prop_assert!(n.len() <= 256);
                prop_assert!(name.starts_with(n.as_str()));
                if name.len() <= 256 {
                    prop_assert_eq!(n, &name);
                } else {
                    prop_assert!(n.len() > 256 - 4);
                }
            }
            prop_assert!(st.motd_plain.len() <= 4 * 1024);
            prop_assert!(st.version_name.len() <= 256);
            prop_assert!(st.favicon_png_base64.as_ref().is_none_or(|f| f.len() <= 256 * 1024));
            // The normal case looks the same as before.
            if motd.len() <= 4 * 1024 {
                prop_assert_eq!(&st.motd_plain, &motd);
            } else {
                prop_assert!(motd.starts_with(&st.motd_plain));
                prop_assert!(st.motd_plain.len() > 4 * 1024 - 4);
            }
            if version.len() <= 256 {
                prop_assert_eq!(&st.version_name, &version);
            } else {
                prop_assert!(version.starts_with(&st.version_name));
                prop_assert!(st.version_name.len() > 256 - 4);
            }
            prop_assert_eq!(st.favicon_png_base64.is_some(), fav_len > 0 && fav_len <= 256 * 1024);
        }
    }

    /// The exact edges of the caps (with fixed numbers, not the constants): what fits
    /// comes out intact; what goes over is cut (MOTD, version) or discarded (favicon).
    #[test]
    fn bordes_exactos_de_los_topes() {
        let estado = |motd: &str, version: &str, favicon: &str| {
            let json = serde_json::json!({
                "version": {"name": version, "protocol": 1},
                "players": {"online": 1, "max": 2},
                "description": motd,
                "favicon": favicon,
            });
            status_from_json(&json, "x", String::new())
        };
        // Version: 255 and 256 bytes fit; 257 is cut to 256.
        for (len, esperado) in [(255, 255), (256, 256), (257, 256)] {
            let v = "v".repeat(len);
            assert_eq!(
                estado("", &v, "").version_name,
                v[..esperado],
                "versión de {len}"
            );
        }
        // MOTD: 4095 and 4096 bytes fit; 4097 is cut to 4096.
        for (len, esperado) in [(4095, 4095), (4096, 4096), (4097, 4096)] {
            let m = "a".repeat(len);
            assert_eq!(
                estado(&m, "", "").motd_plain,
                m[..esperado],
                "MOTD de {len}"
            );
        }
        // MOTD with 3-byte characters: a character is never split. 1365 (4095 bytes) fits;
        // 1366 (4098) is cut to 1365.
        for (len, esperado) in [(1365, 1365), (1366, 1365)] {
            let m = "€".repeat(len);
            assert_eq!(
                estado(&m, "", "").motd_plain,
                "€".repeat(esperado),
                "MOTD € de {len}"
            );
        }
        // Favicon: 262143 and 262144 base64 characters fit; 262145 is discarded.
        for (len, cabe) in [(262_143, true), (262_144, true), (262_145, false)] {
            let f = format!("{FAVICON_PREFIX}{}", "A".repeat(len));
            let st = estado("", "", &f);
            if cabe {
                assert_eq!(
                    st.favicon_png_base64.as_deref(),
                    Some("A".repeat(len).as_str()),
                    "favicon de {len}"
                );
            } else {
                assert!(st.favicon_png_base64.is_none(), "favicon de {len}");
            }
        }
    }

    /// A list or array that declares 2^31-1 elements and does not carry them: an error,
    /// without reserving gigabytes.
    #[test]
    fn servers_dat_con_longitudes_enormes() {
        for (tag, elem) in [
            (9, Some(10)),
            (9, Some(1)),
            (7, None),
            (11, None),
            (12, None),
        ] {
            for len in [i32::MAX, -1, i32::MIN] {
                let _ = parse_servers_dat(&nbt_with_len(tag, elem, len));
            }
        }
    }

    /// A non-empty `End` list in a field that is not read: fastnbt used to reach an
    /// `unreachable!()`.
    #[test]
    fn servers_dat_con_lista_de_end_en_un_campo_ignorado() {
        let bytes = [0x0a, 0, 0, 0x09, 0, 1, b'x', 0x00, 0, 0, 0, 1, 0x00];
        assert!(parse_servers_dat(&bytes).is_err());
    }

    /// Compounds or lists nested without end: an error, without overflowing the stack.
    #[test]
    fn servers_dat_muy_anidado() {
        let depth = 100_000;
        let mut compounds = vec![0x0a, 0, 0];
        for _ in 0..depth {
            compounds.extend_from_slice(&[0x0a, 0, 1, b'x']);
        }
        let mut lists = vec![0x0a, 0, 0, 0x09, 0, 1, b'x'];
        for _ in 0..depth {
            lists.extend_from_slice(&[0x09, 0, 0, 0, 1]);
        }
        for bytes in [compounds, lists] {
            assert!(parse_servers_dat(&bytes).is_err());
        }
    }

    #[test]
    fn chat_muy_anidado() {
        // serde_json corta en 128 niveles; por debajo, `push_chat` corta en 32.
        let deep = |n: usize| {
            format!(
                "{}\"x\"{}",
                r#"{"text":"a","extra":["#.repeat(n),
                "]}".repeat(n)
            )
        };
        assert!(serde_json::from_str::<Value>(&deep(10_000)).is_err());
        let v: Value = serde_json::from_str(&deep(60)).unwrap();
        assert!(chat_to_plain(&v).starts_with("aaa"));
    }
}
