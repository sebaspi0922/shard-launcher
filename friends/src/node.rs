//! The connection with the friends: who is there, the requests and the invitations.
//!
//! One task ([`Hub`]) owns everything and handles one thing at a time; the tasks of each
//! connection only move messages in and out. What the person does arrives through [`Node`] and
//! what there is to show leaves as a [`Snapshot`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use iroh::address_lookup::MemoryLookup;
use iroh::dns::DnsResolver;
use iroh::endpoint::{
    Connection, ConnectionError, QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr, Watcher,
};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::task::AbortHandle;
use tokio::time::{Instant, sleep_until, timeout};

use crate::book::{Asked, Book, MAX_ASKED, MAX_ASKING, Person, Standing};
use crate::code::{Address, Code, Link, Token, random};
use crate::limit::Bucket;
use crate::text;
use crate::wire::{self, ALPN, ALPN_CODE, Frame, PROTO, WireError, World};

/// Why a connection ends, as the other side sees it. Being blocked, removed or unknown look the
/// same from outside.
const BYE: u32 = 0;
const REFUSED: u32 = 1;
const OUTDATED: u32 = 2;
const MISBEHAVED: u32 = 3;
const REPLACED: u32 = 4;

/// Waiting for the other computer to answer.
const DIAL: Duration = Duration::from_secs(20);
const GREETING: Duration = Duration::from_secs(8);
const WRITE: Duration = Duration::from_secs(10);
/// Messages waiting to leave for one friend: with more, that connection is not moving.
const OUTBOX: usize = 32;
const DIALS_AT_ONCE: usize = 4;
const GREETINGS_AT_ONCE: usize = 16;
/// Invitations remembered per friend, so that none counts twice.
const SEEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Relays {
    /// The public ones of n0, the makers of iroh.
    Public,
    /// Those of the person or of a lab: both sides use the same.
    Custom(Vec<String>),
    /// None: only computers that can reach each other by themselves (tests).
    None,
}

#[derive(Debug, Clone)]
pub struct Net {
    pub relays: Relays,
    /// Lets two friends connect without the relay. It is faster, but each one sees the IP address
    /// of the other, and an invitation does not need the speed.
    pub direct: bool,
    /// Where the tests in one process find each other.
    pub lookup: Option<MemoryLookup>,
}

impl Default for Net {
    fn default() -> Self {
        Self {
            relays: Relays::Public,
            direct: false,
            lookup: None,
        }
    }
}

/// How long things last. The tests shorten it.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub code: Duration,
    pub invite: Duration,
    /// Waiting for the address after accepting.
    pub answer: Duration,
    pub retry_min: Duration,
    pub retry_max: Duration,
    /// Silence after which a friend is gone.
    pub idle: Duration,
    /// Not listening to someone who broke the protocol.
    pub penalty: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            code: Duration::from_secs(10 * 60),
            invite: Duration::from_secs(10 * 60),
            answer: Duration::from_secs(20),
            retry_min: Duration::from_secs(15),
            retry_max: Duration::from_secs(5 * 60),
            idle: Duration::from_secs(30),
            penalty: Duration::from_secs(10 * 60),
        }
    }
}

pub struct Options {
    /// This computer's key, from the keyring.
    pub key: [u8; 32],
    /// `friends.json`.
    pub book: PathBuf,
    pub net: Net,
    pub timing: Timing,
    /// Seconds since 1970. Only for what outlives the process: how long a link is good for.
    pub clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Options {
    pub fn new(key: [u8; 32], book: PathBuf) -> Self {
        Self {
            key,
            book,
            net: Net::default(),
            timing: Timing::default(),
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs() as i64)
            }),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not start the connection with friends: {0}")]
    Start(String),
    #[error("could not read or save the friends: {0}")]
    Book(#[from] std::io::Error),
    #[error("the connection with friends is closed")]
    Closed,
    #[error("that name cannot be used")]
    Name,
    #[error("nobody answers with that code")]
    NoAnswer,
    #[error("that code or link is yours")]
    Own,
    #[error("you are already friends")]
    Already,
    #[error("you blocked that person")]
    Blocked,
    #[error("there are too many")]
    TooMany,
    #[error("your friend is not connected")]
    Offline,
    #[error("there is no open world")]
    NoWorld,
    #[error("that invitation is no longer good")]
    Gone,
}

/// A world of this computer opened to friends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hosting {
    pub world: World,
    /// The address e4mc gave. It only leaves as an answer to someone who was invited.
    pub domain: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Service {
    /// Looking for the relay.
    #[default]
    Connecting,
    Ready,
    /// The relay does not answer: nobody can be seen.
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    Offline,
    /// They use a version of Shard that does not understand this one.
    Outdated,
    Online {
        world: Option<World>,
    },
}

/// The invitation sent to a friend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteState {
    Waiting,
    /// They accepted and have the address.
    Coming,
    Declined,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Friend {
    pub id: EndpointId,
    pub name: String,
    pub presence: Presence,
    pub invited: Option<InviteState>,
}

/// An invitation from a friend, waiting for an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Received {
    pub from: EndpointId,
    pub name: String,
    pub world: World,
    /// Accepted: waiting for the address.
    pub joining: bool,
    pub until: std::time::Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    pub code: String,
    pub link: String,
    /// When the code stops working. The link lasts [`crate::book::LINK_SECS`].
    pub until: std::time::Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    pub service: Service,
    pub name: String,
    pub friends: Vec<Friend>,
    /// They want to be friends.
    pub asking: Vec<Person>,
    /// Requests sent, without an answer. The name is empty until the other computer answers.
    pub asked: Vec<Person>,
    pub blocked: Vec<Person>,
    pub invites: Vec<Received>,
    pub share: Option<Share>,
}

/// Something that just happened and deserves a notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Someone used this person's code or link.
    Asked {
        name: String,
    },
    /// Both accepted.
    Added {
        name: String,
    },
    Invited {
        from: EndpointId,
        name: String,
    },
    Coming {
        name: String,
    },
    Declined {
        name: String,
    },
}

/// What became of [`Node::add`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// They have to accept.
    Sent,
    /// They had asked already.
    Friends,
}

type Reply<T = ()> = oneshot::Sender<Result<T, Error>>;

enum Command {
    Name(String, Reply),
    Share(Reply),
    KeepLink,
    StopSharing,
    Add(Address, Reply<Outcome>),
    Answer(EndpointId, bool, Reply),
    Remove(EndpointId, Reply),
    Block(EndpointId, Reply),
    Unblock(EndpointId, Reply),
    Host(Option<Hosting>),
    Invite(EndpointId, Reply),
    Join(EndpointId, Reply<Hosting>),
    Decline(EndpointId),
    Route(EndpointId, oneshot::Sender<Option<Route>>),
    Close(oneshot::Sender<()>),
}

/// How the messages of a friend travel (for the lab).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    pub direct: bool,
    pub rtt: Duration,
}

/// What the tasks tell the hub.
enum Input {
    Command(Command),
    /// Someone connected: may they speak?
    Knock(EndpointId, oneshot::Sender<bool>),
    Opened(Opened),
    DialFailed(EndpointId, DialError),
    /// The link that a code handed over, and who asked for it.
    CodeRead(Result<Link, Error>, Reply<Outcome>),
    Frame(EndpointId, u64, Frame),
    Ended(EndpointId, u64, u32),
    Service(Service),
}

struct Opened {
    peer: EndpointId,
    dialed: bool,
    conn: Connection,
    send: SendStream,
    recv: RecvStream,
    hello: Hello,
}

struct Hello {
    proto: u32,
    name: String,
    boot: u64,
    ask: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DialError {
    /// Not there, or no way to reach them.
    Silent,
    Refused,
    Outdated,
}

enum Out {
    Frame(Frame),
    End(u32),
}

struct Session {
    number: u64,
    /// This computer started it.
    dialed: bool,
    boot: u64,
    out: mpsc::Sender<Out>,
    conn: Connection,
    /// They said that this person is in their list.
    mutual: bool,
    world: Option<World>,
}

struct Retry {
    at: Instant,
    wait: Duration,
    dialing: bool,
}

struct Sent {
    id: String,
    until: Instant,
    state: InviteState,
}

struct Got {
    id: String,
    until: Instant,
    world: World,
    /// The person accepted: who waits for the address, and until when.
    joining: Option<(Reply<Hosting>, Instant)>,
}

struct Manners {
    knocks: Bucket,
    invites: Bucket,
    seen: VecDeque<String>,
}

impl Manners {
    fn new() -> Self {
        Self {
            knocks: Bucket::new(8, Duration::from_secs(10)),
            invites: Bucket::new(4, Duration::from_secs(60)),
            seen: VecDeque::new(),
        }
    }
}

struct Sharing {
    share: Share,
    token: String,
    /// The link was copied: it goes on being good when the code ends.
    keep: bool,
    until: Instant,
    task: AbortHandle,
}

impl Drop for Sharing {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Hub {
    book: Book,
    path: PathBuf,
    net: Net,
    timing: Timing,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    endpoint: Endpoint,
    boot: u64,
    inputs: mpsc::Sender<Input>,
    service: Service,
    sessions: HashMap<EndpointId, Session>,
    sessions_opened: u64,
    retries: HashMap<EndpointId, Retry>,
    outdated: HashSet<EndpointId>,
    punished: HashMap<EndpointId, Instant>,
    manners: HashMap<EndpointId, Manners>,
    strangers: Bucket,
    hosting: Option<Hosting>,
    sent: HashMap<EndpointId, Sent>,
    got: HashMap<EndpointId, Got>,
    sharing: Option<Sharing>,
    snapshot: watch::Sender<Snapshot>,
    events: mpsc::UnboundedSender<Event>,
}

/// The connection with the friends. It closes when it is dropped; [`Node::close`] also says
/// goodbye.
#[derive(Clone)]
pub struct Node {
    id: EndpointId,
    commands: mpsc::Sender<Input>,
    snapshot: watch::Receiver<Snapshot>,
    _alive: Arc<Alive>,
}

struct Alive(Vec<AbortHandle>);

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.iter().for_each(AbortHandle::abort);
    }
}

async fn bind(key: SecretKey, alpn: &[u8], net: &Net, idle: Duration) -> Result<Endpoint, Error> {
    let start = |e: &dyn std::fmt::Display| Error::Start(e.to_string());
    let quic = QuicTransportConfig::builder()
        // One stream is all there is; the windows are what a friend can make this computer keep.
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(16 * 1024))
        .receive_window(VarInt::from_u32(32 * 1024))
        .send_window(32 * 1024)
        .datagram_receive_buffer_size(None)
        .max_idle_timeout(Some(idle.try_into().map_err(|e| start(&e))?))
        .build();
    // Only the names of the relays, and without asking other companies when the system fails.
    let dns = DnsResolver::builder()
        .with_system_defaults()
        .disable_fallback()
        .build();
    let mut builder = Endpoint::builder(presets::Minimal)
        .dns_resolver(dns)
        .secret_key(key)
        .alpns(vec![alpn.to_vec()])
        .transport_config(quic);
    // No address book of iroh's: it says in public which computers are there, and answers with the
    // relay that the other one chose. Connecting to a relay of a friend's shows them this
    // computer's IP address.
    let relays = relays(net).map_err(|e| start(&e))?;
    builder = match &net.relays {
        // Not with a relay of a lab: iroh ignores `NO_PROXY`, even for this same computer.
        Relays::Public => builder.proxy_from_env().relay_mode(RelayMode::Default),
        Relays::Custom(_) => builder.relay_mode(RelayMode::custom(relays)),
        Relays::None => builder.relay_mode(RelayMode::Disabled),
    };
    if !net.direct {
        builder = builder.clear_ip_transports();
    } else if net.relays == Relays::None {
        builder = builder
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .map_err(|e| start(&e))?;
    }
    if let Some(lookup) = &net.lookup {
        builder = builder.address_lookup(lookup.clone());
    }
    let endpoint = builder.bind().await.map_err(|e| start(&e))?;
    if let Some(lookup) = &net.lookup {
        lookup.add_endpoint_info(endpoint.addr());
    }
    Ok(endpoint)
}

/// The relays that this computer uses, and the only ones where it looks for a friend.
fn relays(net: &Net) -> Result<Vec<RelayUrl>, iroh::RelayUrlParseError> {
    match &net.relays {
        Relays::Public => Ok(RelayMode::Default.relay_map().urls()),
        Relays::Custom(urls) => urls.iter().map(|u| u.parse()).collect(),
        Relays::None => Ok(Vec::new()),
    }
}

/// A friend is at one of the relays, and it is not known which: all of them are tried.
fn address(peer: EndpointId, net: &Net) -> EndpointAddr {
    let relays = relays(net).unwrap_or_default();
    let addrs = relays.into_iter().map(TransportAddr::Relay);
    EndpointAddr::from_parts(peer, addrs)
}

impl Node {
    /// Opens the connection with the friends in `opts.book`.
    pub async fn start(opts: Options) -> Result<(Self, mpsc::UnboundedReceiver<Event>), Error> {
        let mut book = Book::load(&opts.book)?;
        if book.expire((opts.clock)()) {
            book.save(&opts.book)?;
        }
        let key = SecretKey::from_bytes(&opts.key);
        let endpoint = bind(key, ALPN, &opts.net, opts.timing.idle).await?;
        let (inputs, inbox) = mpsc::channel(256);
        let (snapshot, shown) = watch::channel(Snapshot::default());
        let (events, happened) = mpsc::unbounded_channel();
        let mut hub = Hub {
            book,
            path: opts.book,
            timing: opts.timing,
            clock: opts.clock,
            boot: u64::from_be_bytes(random()),
            inputs: inputs.clone(),
            service: Service::Connecting,
            sessions: HashMap::new(),
            sessions_opened: 0,
            retries: HashMap::new(),
            outdated: HashSet::new(),
            punished: HashMap::new(),
            manners: HashMap::new(),
            strangers: Bucket::new(10, Duration::from_secs(3)),
            hosting: None,
            sent: HashMap::new(),
            got: HashMap::new(),
            sharing: None,
            snapshot,
            events,
            endpoint: endpoint.clone(),
            net: opts.net,
        };
        hub.show();
        let id = endpoint.id();
        let with_relay = hub.net.relays != Relays::None;
        let tasks = vec![
            tokio::spawn(accept(endpoint.clone(), inputs.clone())).abort_handle(),
            tokio::spawn(watch_relay(endpoint, with_relay, inputs.clone())).abort_handle(),
            tokio::spawn(hub.run(inbox)).abort_handle(),
        ];
        let node = Self {
            id,
            commands: inputs,
            snapshot: shown,
            _alive: Arc::new(Alive(tasks)),
        };
        Ok((node, happened))
    }

    /// The public half of this computer's key.
    pub fn id(&self) -> EndpointId {
        self.id
    }

    /// What there is to show, now and each time it changes.
    pub fn snapshot(&self) -> watch::Receiver<Snapshot> {
        self.snapshot.clone()
    }

    async fn ask<T>(&self, c: impl FnOnce(Reply<T>) -> Command) -> Result<T, Error> {
        let (tx, rx) = oneshot::channel();
        self.tell(c(tx)).await;
        rx.await.unwrap_or(Err(Error::Closed))
    }

    async fn tell(&self, c: Command) {
        let _ = self.commands.send(Input::Command(c)).await;
    }

    /// How friends see this person. Those who already are keep the name they saw.
    pub async fn set_name(&self, name: &str) -> Result<(), Error> {
        self.ask(|r| Command::Name(name.to_owned(), r)).await
    }

    /// Makes a code and a link to give to one person ([`Snapshot::share`]).
    pub async fn share(&self) -> Result<(), Error> {
        self.ask(Command::Share).await
    }

    /// The link was copied: it stays good after the code ends.
    pub async fn keep_link(&self) {
        self.tell(Command::KeepLink).await;
    }

    pub async fn stop_sharing(&self) {
        self.tell(Command::StopSharing).await;
    }

    /// Asks the person who gave this code or link to be friends. With a code it waits until the
    /// other computer answers; with a link, the request goes when both are connected.
    pub async fn add(&self, address: Address) -> Result<Outcome, Error> {
        self.ask(|r| Command::Add(address, r)).await
    }

    /// Answers someone who asked to be friends.
    pub async fn answer(&self, who: EndpointId, accept: bool) -> Result<(), Error> {
        self.ask(|r| Command::Answer(who, accept, r)).await
    }

    /// Takes away a friend or a request. They are not told: they stop seeing this person.
    pub async fn remove(&self, who: EndpointId) -> Result<(), Error> {
        self.ask(|r| Command::Remove(who, r)).await
    }

    /// Like [`Node::remove`], and a new code does not let that computer ask again.
    pub async fn block(&self, who: EndpointId) -> Result<(), Error> {
        self.ask(|r| Command::Block(who, r)).await
    }

    pub async fn unblock(&self, who: EndpointId) -> Result<(), Error> {
        self.ask(|r| Command::Unblock(who, r)).await
    }

    /// The world open now, or none. Friends see its version; the invitations end with it.
    pub async fn host(&self, hosting: Option<Hosting>) {
        self.tell(Command::Host(hosting)).await;
    }

    pub async fn invite(&self, who: EndpointId) -> Result<(), Error> {
        self.ask(|r| Command::Invite(who, r)).await
    }

    /// The person accepted the invitation of `from`: asks for the address and waits for it.
    pub async fn join(&self, from: EndpointId) -> Result<Hosting, Error> {
        self.ask(|r| Command::Join(from, r)).await
    }

    pub async fn decline(&self, from: EndpointId) {
        self.tell(Command::Decline(from)).await;
    }

    pub async fn route(&self, who: EndpointId) -> Option<Route> {
        let (tx, rx) = oneshot::channel();
        self.tell(Command::Route(who, tx)).await;
        rx.await.ok().flatten()
    }

    /// Says goodbye to the friends, so that they do not wait to notice.
    pub async fn close(&self) {
        let (tx, rx) = oneshot::channel();
        self.tell(Command::Close(tx)).await;
        let _ = timeout(Duration::from_secs(3), rx).await;
    }
}

async fn watch_relay(endpoint: Endpoint, with_relay: bool, inputs: mpsc::Sender<Input>) {
    if !with_relay {
        let _ = inputs.send(Input::Service(Service::Ready)).await;
        return;
    }
    let mut status = endpoint.home_relay_status();
    let mut now = Service::Connecting;
    let mut value = status.get();
    loop {
        let next = if value.iter().any(|s| s.is_connected()) {
            Service::Ready
        } else {
            Service::Connecting
        };
        if next != now && (next == Service::Ready || now == Service::Ready) {
            now = next;
            let _ = inputs.send(Input::Service(now)).await;
        }
        let changed = status.updated();
        // A relay that is only slow is not shown as down.
        let changed = if now == Service::Connecting {
            match timeout(Duration::from_secs(12), changed).await {
                Ok(v) => v,
                Err(_) => {
                    now = Service::Unreachable;
                    let _ = inputs.send(Input::Service(now)).await;
                    value = status.get();
                    continue;
                }
            }
        } else {
            changed.await
        };
        match changed {
            Ok(v) => value = v,
            Err(_) => return,
        }
    }
}

/// The code the other side closed the connection with, if it was a decision of theirs.
fn close_code(conn: &Connection) -> Option<u32> {
    match conn.close_reason()? {
        ConnectionError::ApplicationClosed(c) => u32::try_from(c.error_code.into_inner()).ok(),
        _ => None,
    }
}

async fn hello(recv: &mut RecvStream) -> Result<Hello, WireError> {
    match timeout(GREETING, wire::receive(recv)).await {
        Ok(Ok(Frame::Hello {
            proto,
            name,
            boot,
            ask,
        })) => Ok(Hello {
            proto,
            name,
            boot,
            ask,
        }),
        Ok(Ok(_)) => Err(WireError::Invalid),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(WireError::Closed),
    }
}

/// Lets in whoever may speak and reads their first message.
async fn accept(endpoint: Endpoint, inputs: mpsc::Sender<Input>) {
    let greetings = Arc::new(Semaphore::new(GREETINGS_AT_ONCE));
    while let Some(incoming) = endpoint.accept().await {
        let Ok(permit) = greetings.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let inputs = inputs.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(accepting) = incoming.accept() else {
                return;
            };
            let Ok(Ok(conn)) = timeout(GREETING, accepting).await else {
                return;
            };
            let peer = conn.remote_id();
            let (tx, rx) = oneshot::channel();
            let _ = inputs.send(Input::Knock(peer, tx)).await;
            if !rx.await.unwrap_or(false) {
                conn.close(REFUSED.into(), b"");
                // The handle has to live until the other side hears it.
                let _ = timeout(Duration::from_secs(1), conn.closed()).await;
                return;
            }
            let Ok(Ok((send, mut recv))) = timeout(GREETING, conn.accept_bi()).await else {
                conn.close(MISBEHAVED.into(), b"");
                return;
            };
            match hello(&mut recv).await {
                Ok(hello) => {
                    let o = Opened {
                        peer,
                        dialed: false,
                        conn,
                        send,
                        recv,
                        hello,
                    };
                    let _ = inputs.send(Input::Opened(o)).await;
                }
                Err(_) => conn.close(MISBEHAVED.into(), b""),
            }
        });
    }
}

async fn dial(
    endpoint: Endpoint,
    addr: EndpointAddr,
    greeting: Frame,
) -> Result<Opened, DialError> {
    let peer = addr.id;
    let conn = match timeout(DIAL, endpoint.connect(addr, ALPN)).await {
        Ok(Ok(c)) => c,
        _ => return Err(DialError::Silent),
    };
    let why = |conn: &Connection| match close_code(conn) {
        Some(REFUSED | MISBEHAVED) => DialError::Refused,
        Some(OUTDATED) => DialError::Outdated,
        _ => DialError::Silent,
    };
    let Ok((mut send, mut recv)) = conn.open_bi().await else {
        return Err(why(&conn));
    };
    if wire::send(&mut send, &greeting).await.is_err() {
        return Err(why(&conn));
    }
    match hello(&mut recv).await {
        Ok(h) if h.proto == PROTO => Ok(Opened {
            peer,
            dialed: true,
            conn,
            send,
            recv,
            hello: h,
        }),
        Ok(_) => {
            conn.close(OUTDATED.into(), b"");
            Err(DialError::Outdated)
        }
        Err(e) => {
            let why = why(&conn);
            if matches!(e, WireError::Invalid) {
                conn.close(MISBEHAVED.into(), b"");
            }
            Err(why)
        }
    }
}

/// Moves the messages of one connection until it ends.
async fn session(
    o: Opened,
    number: u64,
    mut out: mpsc::Receiver<Out>,
    inputs: mpsc::Sender<Input>,
) {
    let Opened {
        peer,
        conn,
        mut send,
        mut recv,
        ..
    } = o;
    let reader = {
        let (inputs, conn) = (inputs.clone(), conn.clone());
        async move {
            // Well above what a person does, well below what would bother.
            let mut pace = Bucket::new(20, Duration::from_millis(500));
            loop {
                let ok = match wire::receive(&mut recv).await {
                    // The first message was already read; a second one makes no sense.
                    Ok(Frame::Hello { .. }) => None,
                    Ok(f) if pace.take() => Some(f),
                    Ok(_) | Err(WireError::Invalid) => None,
                    Err(WireError::Closed) => return close_code(&conn).unwrap_or(BYE),
                };
                match ok {
                    Some(f) => {
                        if inputs.send(Input::Frame(peer, number, f)).await.is_err() {
                            return BYE;
                        }
                    }
                    None => {
                        conn.close(MISBEHAVED.into(), b"");
                        return MISBEHAVED;
                    }
                }
            }
        }
    };
    let writer = async {
        while let Some(o) = out.recv().await {
            match o {
                Out::Frame(f) => {
                    if !matches!(timeout(WRITE, wire::send(&mut send, &f)).await, Ok(Ok(()))) {
                        conn.close(BYE.into(), b"");
                        return;
                    }
                }
                Out::End(code) => {
                    // What was written before still arrives.
                    let _ = send.finish();
                    let _ = timeout(Duration::from_millis(500), send.stopped()).await;
                    conn.close(code.into(), b"");
                    return;
                }
            }
        }
        conn.close(BYE.into(), b"");
    };
    tokio::pin!(writer);
    let code = tokio::select! {
        code = reader => code,
        () = &mut writer => BYE,
    };
    let _ = inputs.send(Input::Ended(peer, number, code)).await;
}

/// Waits at the key of `code` and hands the link to whoever knows it.
async fn give_link(code: Code, link: String, net: Net, idle: Duration) {
    let Ok(key) = tokio::task::spawn_blocking(move || code.key()).await else {
        return;
    };
    let endpoint = match bind(key, ALPN_CODE, &net, idle).await {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "the friend code does not work");
            return;
        }
    };
    let few = Arc::new(Semaphore::new(2));
    while let Some(incoming) = endpoint.accept().await {
        let Ok(permit) = few.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let link = link.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(accepting) = incoming.accept() else {
                return;
            };
            let Ok(Ok(conn)) = timeout(GREETING, accepting).await else {
                return;
            };
            // The other side opens the stream with one byte: QUIC does not tell about it before.
            let Ok(Ok((mut send, mut recv))) = timeout(GREETING, conn.accept_bi()).await else {
                return;
            };
            let mut byte = [0; 1];
            let _ = timeout(GREETING, recv.read_exact(&mut byte)).await;
            let _ = send.write_all(link.as_bytes()).await;
            let _ = send.finish();
            let _ = timeout(GREETING, conn.closed()).await;
        });
    }
}

/// Dials the key of `code` and reads the link.
async fn read_code(code: Code, endpoint: Endpoint, net: Net) -> Result<Link, Error> {
    let key = tokio::task::spawn_blocking(move || code.key())
        .await
        .map_err(|_| Error::NoAnswer)?;
    let read = async {
        // The code may have been typed before the other computer was findable.
        let mut tries = 0;
        let conn = loop {
            match endpoint
                .connect(address(key.public(), &net), ALPN_CODE)
                .await
            {
                Ok(c) => break c,
                Err(e) if tries == 5 => {
                    tracing::debug!(error = %e, "nobody answers with that code");
                    return None;
                }
                Err(_) => tries += 1,
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        };
        let (mut send, mut recv) = conn.open_bi().await.ok()?;
        send.write_all(&[1]).await.ok()?;
        let text = recv.read_to_end(200).await.ok()?;
        conn.close(BYE.into(), b"");
        std::str::from_utf8(&text).ok()?.parse().ok()
    };
    timeout(Duration::from_secs(30), read)
        .await
        .ok()
        .flatten()
        .ok_or(Error::NoAnswer)
}

impl Hub {
    async fn run(mut self, mut inbox: mpsc::Receiver<Input>) {
        loop {
            self.dial_whoever_is_due();
            let next = self.next_deadline();
            let input = tokio::select! {
                i = inbox.recv() => i,
                () = async { match next { Some(t) => sleep_until(t).await, None => std::future::pending().await } } => {
                    self.expire();
                    self.show();
                    continue;
                }
            };
            match input {
                Some(Input::Command(Command::Close(done))) => {
                    self.say_goodbye().await;
                    let _ = done.send(());
                    return;
                }
                Some(i) => self.handle(i),
                None => return,
            }
            self.show();
        }
    }

    async fn say_goodbye(&mut self) {
        self.stop_sharing();
        for s in self.sessions.values() {
            let _ = s.out.try_send(Out::End(BYE));
        }
        let closed = self.sessions.values().map(|s| s.conn.closed());
        let all = async {
            for c in closed {
                c.await;
            }
        };
        let _ = timeout(Duration::from_secs(1), all).await;
        let _ = timeout(Duration::from_secs(1), self.endpoint.close()).await;
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    /// Saves the book. If it does not fit on the disk, the change stays in memory and is said.
    fn save(&self) -> Result<(), Error> {
        self.book.save(&self.path).map_err(|e| {
            tracing::warn!(error = %e, "could not save the friends");
            Error::Book(e)
        })
    }

    fn event(&self, e: Event) {
        let _ = self.events.send(e);
    }

    // --- Time -------------------------------------------------------------------------------

    fn next_deadline(&self) -> Option<Instant> {
        let waiting = |s: &&Sent| s.state == InviteState::Waiting;
        let retries = self.retries.values().filter(|r| !r.dialing).map(|r| r.at);
        // With all the dials taken, the next one goes when one of them ends.
        let retries = (self.dialing() < DIALS_AT_ONCE)
            .then_some(retries)
            .into_iter()
            .flatten();
        retries
            .chain(self.sent.values().filter(waiting).map(|s| s.until))
            .chain(
                self.got
                    .values()
                    .map(|g| g.joining.as_ref().map_or(g.until, |j| j.1)),
            )
            .chain(self.sharing.iter().map(|s| s.until))
            .chain(self.punished.values().copied())
            .min()
    }

    fn expire(&mut self) {
        let now = Instant::now();
        for s in self.sent.values_mut() {
            if s.state == InviteState::Waiting && s.until <= now {
                s.state = InviteState::Expired;
            }
        }
        let late = self
            .got
            .extract_if(|_, g| g.joining.as_ref().map_or(g.until, |j| j.1) <= now);
        for (_, g) in late {
            if let Some((reply, _)) = g.joining {
                let _ = reply.send(Err(Error::Gone));
            }
        }
        if self.sharing.as_ref().is_some_and(|s| s.until <= now) {
            self.stop_sharing();
        }
        self.punished.retain(|_, until| *until > now);
    }

    /// Who was asked and is not a friend: a link used again with a friend is not a request.
    fn asked(&self) -> impl Iterator<Item = &Asked> {
        let friend = |a: &&Asked| self.book.standing(&a.id) != Standing::Friend;
        self.book.asked.iter().filter(friend)
    }

    // --- Dialing ----------------------------------------------------------------------------

    fn dialing(&self) -> usize {
        self.retries.values().filter(|r| r.dialing).count()
    }

    /// Friends and people asked, without a connection. Whoever arrives dials everyone, so the
    /// retries are only for the connections that got lost.
    fn dial_whoever_is_due(&mut self) {
        let now = Instant::now();
        let wanted: Vec<(EndpointId, Option<String>)> = self
            .book
            .friends
            .iter()
            .map(|p| p.id)
            .chain(self.asked().map(|a| a.id))
            .map(|id| {
                let asked = self.book.asked.iter().find(|a| a.id == id);
                (id, asked.map(|a| a.token.clone()))
            })
            .filter(|(id, _)| !self.sessions.contains_key(id) && !self.punished.contains_key(id))
            .collect();
        self.retries
            .retain(|id, _| wanted.iter().any(|(w, _)| w == id));
        let mut free = DIALS_AT_ONCE.saturating_sub(self.dialing());
        for (peer, ask) in wanted {
            let r = self.retries.entry(peer).or_insert(Retry {
                at: now,
                wait: self.timing.retry_min,
                dialing: false,
            });
            if free == 0 || r.dialing || r.at > now {
                continue;
            }
            free -= 1;
            r.dialing = true;
            let greeting = self.greeting(ask);
            let (endpoint, addr) = (self.endpoint.clone(), address(peer, &self.net));
            let inputs = self.inputs.clone();
            tokio::spawn(async move {
                let input = match dial(endpoint, addr, greeting).await {
                    Ok(o) => Input::Opened(o),
                    Err(e) => Input::DialFailed(peer, e),
                };
                let _ = inputs.send(input).await;
            });
        }
    }

    fn dial_failed(&mut self, peer: EndpointId, why: DialError) {
        if why == DialError::Outdated {
            self.outdated.insert(peer);
        } else {
            self.outdated.remove(&peer);
        }
        let max = self.timing.retry_max;
        if let Some(r) = self.retries.get_mut(&peer) {
            r.dialing = false;
            // Not all at the same second: up to a quarter more.
            let extra = r.wait.mul_f64(f64::from(random::<1>()[0]) / 1024.0);
            r.at = Instant::now()
                + if why == DialError::Silent {
                    r.wait
                } else {
                    max
                }
                + extra;
            r.wait = (r.wait * 2).min(max);
        }
    }

    fn greeting(&self, ask: Option<String>) -> Frame {
        Frame::Hello {
            proto: PROTO,
            name: self.book.name.clone(),
            boot: self.boot,
            ask,
        }
    }

    // --- Connections ------------------------------------------------------------------------

    fn knock(&mut self, peer: EndpointId) -> bool {
        if self.punished.contains_key(&peer) {
            return false;
        }
        match self.book.standing(&peer) {
            Standing::Blocked => false,
            // Without a link given to someone, nobody unknown has a reason to call.
            Standing::Stranger => self.book.has_links() && self.strangers.take(),
            _ => self
                .manners
                .entry(peer)
                .or_insert_with(Manners::new)
                .knocks
                .take(),
        }
    }

    fn opened(&mut self, o: Opened) {
        let peer = o.peer;
        if o.dialed
            && let Some(r) = self.retries.get_mut(&peer)
        {
            r.dialing = false;
        }
        let refuse = |code: u32| o.conn.close(code.into(), b"");
        if o.hello.proto != PROTO {
            self.outdated.insert(peer);
            return refuse(OUTDATED);
        }
        self.outdated.remove(&peer);
        let now = self.now();
        let asks = o
            .hello
            .ask
            .as_deref()
            .is_some_and(|t| self.book.use_token(t, now));
        if asks {
            self.token_used(o.hello.ask.as_deref().unwrap_or_default());
        }
        let person = Person {
            id: peer,
            name: o.hello.name.clone(),
        };
        match self.book.standing(&peer) {
            Standing::Blocked => return refuse(REFUSED),
            Standing::Stranger if asks && self.book.asking.len() < MAX_ASKING => {
                self.event(Event::Asked {
                    name: person.name.clone(),
                });
                self.book.asking.push(person);
                let _ = self.save();
            }
            Standing::Stranger => return refuse(REFUSED),
            // Each one used the other's code: both already said yes.
            Standing::Asked if asks => self.become_friends(person),
            Standing::Asked => {
                if let Some(a) = self.book.asked.iter_mut().find(|a| a.id == peer) {
                    a.name = person.name;
                    let _ = self.save();
                }
            }
            Standing::Asking | Standing::Friend => {}
        }
        if let Some(old) = self.sessions.get(&peer) {
            // Both dialed at once: both keep the one of the smaller key. Unless the other side
            // opened Shard again, and then the one from before is dead.
            let same_run = old.boot == o.hello.boot;
            let mine_is_smaller = self.endpoint.id() < peer;
            if same_run && old.dialed != o.dialed && o.dialed != mine_is_smaller {
                return refuse(REPLACED);
            }
            let _ = old.out.try_send(Out::End(REPLACED));
        }
        self.sessions_opened += 1;
        let number = self.sessions_opened;
        let (out, outbox) = mpsc::channel(OUTBOX);
        let before = self.sessions.insert(
            peer,
            Session {
                number,
                dialed: o.dialed,
                boot: o.hello.boot,
                out,
                conn: o.conn.clone(),
                mutual: false,
                world: None,
            },
        );
        if let Some(b) = before {
            if b.boot != o.hello.boot {
                // They closed Shard without a goodbye, and with it went what was invited.
                self.forget_invites(peer);
            } else if let Some(s) = self.sessions.get_mut(&peer) {
                (s.mutual, s.world) = (b.mutual, b.world);
            }
        }
        let dialed = o.dialed;
        tokio::spawn(session(o, number, outbox, self.inputs.clone()));
        if !dialed {
            self.send(peer, self.greeting(None));
        }
        if self.book.standing(&peer) == Standing::Friend {
            self.send(peer, self.status());
        }
    }

    fn ended(&mut self, peer: EndpointId, number: u64, code: u32) {
        if code == MISBEHAVED && self.sessions.get(&peer).is_some_and(|s| s.number == number) {
            tracing::warn!(peer = %peer.fmt_short(), "a friend sent something invalid");
            self.punished
                .insert(peer, Instant::now() + self.timing.penalty);
        }
        if self.sessions.get(&peer).is_some_and(|s| s.number == number) {
            self.sessions.remove(&peer);
            self.forget_invites(peer);
            // Whoever left or was cut off is tried again soon, and then less and less often.
            // Whoever refused is not bothered.
            let wait = if code == BYE {
                self.timing.retry_min
            } else {
                self.timing.retry_max
            };
            self.retries.insert(
                peer,
                Retry {
                    at: Instant::now() + wait,
                    wait: self.timing.retry_min,
                    dialing: false,
                },
            );
        }
    }

    /// The invitations with `peer`, both ways, end with the connection or the friendship.
    fn forget_invites(&mut self, peer: EndpointId) {
        self.sent.remove(&peer);
        if let Some((reply, _)) = self.got.remove(&peer).and_then(|g| g.joining) {
            let _ = reply.send(Err(Error::Gone));
        }
    }

    fn send(&mut self, peer: EndpointId, frame: Frame) {
        if let Some(s) = self.sessions.get(&peer)
            && s.out.try_send(Out::Frame(frame)).is_err()
        {
            s.conn.close(BYE.into(), b"");
        }
    }

    fn hang_up(&mut self, peer: EndpointId) {
        self.forget_invites(peer);
        if let Some(s) = self.sessions.remove(&peer) {
            let _ = s.out.try_send(Out::End(REFUSED));
        }
    }

    fn status(&self) -> Frame {
        Frame::Friend {
            world: self.hosting.as_ref().map(|h| h.world.clone()),
        }
    }

    // --- Friends ----------------------------------------------------------------------------

    fn become_friends(&mut self, p: Person) {
        let name = p.name.clone();
        if self.book.befriend(p) {
            let _ = self.save();
            self.event(Event::Added { name });
        }
    }

    /// The code and its link are for one person.
    fn token_used(&mut self, token: &str) {
        if self.sharing.as_ref().is_some_and(|s| s.token == token) {
            self.sharing = None;
        }
    }

    fn share(&mut self) -> Result<(), Error> {
        if self.book.name.is_empty() {
            return Err(Error::Name);
        }
        self.stop_sharing();
        let token: Token = self.book.give_token(self.now());
        self.save()?;
        let code = Code::random();
        let link = Link {
            peer: self.endpoint.id(),
            token,
        }
        .to_string();
        let shown = code.to_string();
        let task = tokio::spawn(give_link(
            code,
            link.clone(),
            self.net.clone(),
            self.timing.idle,
        ));
        let until = Instant::now() + self.timing.code;
        self.sharing = Some(Sharing {
            share: Share {
                code: shown,
                link,
                until: until.into_std(),
            },
            token: data_encoding::HEXLOWER.encode(&token),
            keep: false,
            until,
            task: task.abort_handle(),
        });
        Ok(())
    }

    fn stop_sharing(&mut self) {
        if let Some(s) = self.sharing.take()
            && !s.keep
        {
            self.book.use_token(&s.token, self.now());
            let _ = self.save();
        }
    }

    fn ask_link(&mut self, link: Link) -> Result<Outcome, Error> {
        if link.peer == self.endpoint.id() {
            return Err(Error::Own);
        }
        match self.book.standing(&link.peer) {
            // Still in the list of this computer, but perhaps not in theirs: nobody is told that
            // they were removed. If they are friends for both, there is nothing to ask.
            Standing::Friend if self.sessions.get(&link.peer).is_some_and(|s| s.mutual) => {
                return Err(Error::Already);
            }
            Standing::Blocked => return Err(Error::Blocked),
            // They already asked: using their code is a yes.
            Standing::Asking => {
                self.answer(link.peer, true)?;
                return Ok(Outcome::Friends);
            }
            Standing::Asked => self.book.asked.retain(|a| a.id != link.peer),
            Standing::Friend | Standing::Stranger if self.book.asked.len() >= MAX_ASKED => {
                return Err(Error::TooMany);
            }
            // The friend stays in the list, and the next greeting carries the link.
            Standing::Friend => {
                self.hang_up(link.peer);
                self.book.asked.retain(|a| a.id != link.peer);
            }
            Standing::Stranger => {}
        }
        self.book.asked.push(Asked {
            id: link.peer,
            name: String::new(),
            token: data_encoding::HEXLOWER.encode(&link.token),
            at: self.now(),
        });
        self.retries.remove(&link.peer);
        self.save()?;
        Ok(Outcome::Sent)
    }

    fn answer(&mut self, peer: EndpointId, accept: bool) -> Result<(), Error> {
        let person = self.book.asking.iter().find(|p| p.id == peer).cloned();
        let person = person.ok_or(Error::Gone)?;
        if accept {
            if !self.book.befriend(person.clone()) {
                return Err(Error::TooMany);
            }
            self.save()?;
            self.event(Event::Added { name: person.name });
            self.send(peer, self.status());
        } else {
            self.book.forget(&peer);
            self.save()?;
            self.hang_up(peer);
        }
        Ok(())
    }

    fn remove(&mut self, peer: EndpointId, block: bool) -> Result<(), Error> {
        let person = self.book.forget(&peer);
        if block && self.book.standing(&peer) != Standing::Blocked {
            let name = peer.fmt_short().to_string();
            self.book
                .blocked
                .push(person.unwrap_or(Person { id: peer, name }));
        }
        self.hang_up(peer);
        self.manners.remove(&peer);
        self.save()
    }

    // --- Worlds and invitations -------------------------------------------------------------

    fn host(&mut self, hosting: Option<Hosting>) {
        let hosting = hosting.filter(|h| h.world.is_valid() && text::e4mc_domain(&h.domain));
        if hosting == self.hosting {
            return;
        }
        for (peer, s) in std::mem::take(&mut self.sent) {
            if s.state == InviteState::Waiting {
                self.send(peer, Frame::Gone { id: s.id });
            }
        }
        self.hosting = hosting;
        let friends: Vec<_> = self.book.friends.iter().map(|p| p.id).collect();
        for peer in friends {
            self.send(peer, self.status());
        }
    }

    fn invite(&mut self, peer: EndpointId) -> Result<(), Error> {
        let world = self.hosting.as_ref().ok_or(Error::NoWorld)?.world.clone();
        if self.book.standing(&peer) != Standing::Friend
            || !self.sessions.get(&peer).is_some_and(|s| s.mutual)
        {
            return Err(Error::Offline);
        }
        if self
            .sent
            .get(&peer)
            .is_some_and(|s| s.state == InviteState::Waiting)
        {
            return Ok(());
        }
        let id = data_encoding::HEXLOWER.encode(&random::<16>());
        let secs = self.timing.invite.as_secs().max(1) as u32;
        self.send(
            peer,
            Frame::Invite {
                id: id.clone(),
                secs,
                world,
            },
        );
        let until = Instant::now() + self.timing.invite;
        self.sent.insert(
            peer,
            Sent {
                id,
                until,
                state: InviteState::Waiting,
            },
        );
        Ok(())
    }

    fn join(&mut self, from: EndpointId, reply: Reply<Hosting>) {
        let limit = Instant::now() + self.timing.answer;
        let id = match self.got.get_mut(&from) {
            Some(g) if g.joining.is_none() && g.until > Instant::now() => {
                g.joining = Some((reply, limit));
                g.id.clone()
            }
            _ => {
                let _ = reply.send(Err(Error::Gone));
                return;
            }
        };
        self.send(from, Frame::Join { id });
    }

    fn frame(&mut self, peer: EndpointId, number: u64, frame: Frame) {
        let Some(s) = self.sessions.get_mut(&peer).filter(|s| s.number == number) else {
            return;
        };
        let standing = self.book.standing(&peer);
        if let Frame::Friend { world } = frame {
            s.mutual = true;
            s.world = world;
            // They accepted.
            if standing == Standing::Asked {
                let asked = self.book.asked.iter().find(|a| a.id == peer);
                let name = asked.map(|a| a.name.clone()).unwrap_or_default();
                self.become_friends(Person { id: peer, name });
                self.send(peer, self.status());
            } else if self.book.asked.iter().any(|a| a.id == peer) {
                // Friends for both: the link was not needed.
                self.book.asked.retain(|a| a.id != peer);
                let _ = self.save();
            }
            return;
        }
        // The rest is between friends.
        if standing != Standing::Friend || !s.mutual {
            return;
        }
        match frame {
            Frame::Invite { id, secs, world } => self.invited(peer, id, secs, world),
            Frame::Gone { id } => {
                if self.got.get(&peer).is_some_and(|g| g.id == id)
                    && let Some((reply, _)) = self.got.remove(&peer).and_then(|g| g.joining)
                {
                    let _ = reply.send(Err(Error::Gone));
                }
            }
            Frame::Join { id } => self.give_address(peer, id),
            Frame::Come { id, domain } => {
                // Only if this person accepted that invitation and still waits.
                let accepted = |g: &Got| g.id == id && g.joining.is_some();
                if self.got.get(&peer).is_some_and(accepted)
                    && let Some(g) = self.got.remove(&peer)
                    && let Some((reply, _)) = g.joining
                {
                    let _ = reply.send(Ok(Hosting {
                        world: g.world,
                        domain,
                    }));
                }
            }
            Frame::Decline { id } => {
                if let Some(s) = self.sent.get_mut(&peer)
                    && s.id == id
                    && s.state == InviteState::Waiting
                {
                    s.state = InviteState::Declined;
                    let name = self.book.name_of(&peer).unwrap_or_default().to_owned();
                    self.event(Event::Declined { name });
                }
            }
            Frame::Hello { .. } | Frame::Friend { .. } | Frame::Unknown => {}
        }
    }

    fn invited(&mut self, peer: EndpointId, id: String, secs: u32, world: World) {
        let m = self.manners.entry(peer).or_insert_with(Manners::new);
        if m.seen.contains(&id) || !m.invites.take() {
            return;
        }
        m.seen.push_back(id.clone());
        if m.seen.len() > SEEN {
            m.seen.pop_front();
        }
        // The one being accepted is not swapped for another under the person's feet.
        if self.got.get(&peer).is_some_and(|g| g.joining.is_some()) {
            return;
        }
        let life = Duration::from_secs(u64::from(secs.max(1))).min(self.timing.invite);
        self.got.insert(
            peer,
            Got {
                id,
                until: Instant::now() + life,
                world,
                joining: None,
            },
        );
        let name = self.book.name_of(&peer).unwrap_or_default().to_owned();
        self.event(Event::Invited { from: peer, name });
    }

    /// Someone accepted: the address, if it is an invitation of now and nobody used it.
    fn give_address(&mut self, peer: EndpointId, id: String) {
        let now = Instant::now();
        let good = |s: &&mut Sent| s.id == id && s.state == InviteState::Waiting && s.until > now;
        let answer = match (self.sent.get_mut(&peer).filter(good), &self.hosting) {
            (Some(s), Some(h)) => {
                s.state = InviteState::Coming;
                Frame::Come {
                    id,
                    domain: h.domain.clone(),
                }
            }
            _ => Frame::Gone { id },
        };
        if matches!(answer, Frame::Come { .. }) {
            let name = self.book.name_of(&peer).unwrap_or_default().to_owned();
            self.event(Event::Coming { name });
        }
        self.send(peer, answer);
    }

    // --- What arrives -----------------------------------------------------------------------

    fn handle(&mut self, input: Input) {
        match input {
            Input::Command(c) => self.command(c),
            Input::Knock(peer, reply) => {
                let _ = reply.send(self.knock(peer));
            }
            Input::Opened(o) => self.opened(o),
            Input::DialFailed(peer, why) => self.dial_failed(peer, why),
            Input::CodeRead(link, reply) => {
                let _ = reply.send(link.and_then(|l| self.ask_link(l)));
            }
            Input::Frame(peer, number, f) => self.frame(peer, number, f),
            Input::Ended(peer, number, code) => self.ended(peer, number, code),
            Input::Service(s) => {
                self.service = s;
                if s == Service::Ready {
                    // Back on the network: everyone is tried now.
                    let now = Instant::now();
                    self.retries.values_mut().for_each(|r| r.at = now);
                }
            }
        }
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::Name(name, reply) => {
                let _ = reply.send(match text::name(&name) {
                    Some(n) => {
                        self.book.name = n;
                        self.save()
                    }
                    None => Err(Error::Name),
                });
            }
            Command::Share(reply) => {
                let _ = reply.send(self.share());
            }
            Command::KeepLink => {
                if let Some(s) = &mut self.sharing {
                    s.keep = true;
                }
            }
            Command::StopSharing => self.stop_sharing(),
            Command::Add(_, reply) if self.book.name.is_empty() => {
                let _ = reply.send(Err(Error::Name));
            }
            Command::Add(Address::Link(l), reply) => {
                let _ = reply.send(self.ask_link(l));
            }
            Command::Add(Address::Code(c), reply) => {
                if self
                    .sharing
                    .as_ref()
                    .is_some_and(|s| s.share.code == c.to_string())
                {
                    let _ = reply.send(Err(Error::Own));
                    return;
                }
                let read = read_code(c, self.endpoint.clone(), self.net.clone());
                let inputs = self.inputs.clone();
                tokio::spawn(async move {
                    let link = read.await;
                    let _ = inputs.send(Input::CodeRead(link, reply)).await;
                });
            }
            Command::Answer(peer, accept, reply) => {
                let _ = reply.send(self.answer(peer, accept));
            }
            Command::Remove(peer, reply) => {
                let _ = reply.send(self.remove(peer, false));
            }
            Command::Block(peer, reply) => {
                let _ = reply.send(self.remove(peer, true));
            }
            Command::Unblock(peer, reply) => {
                self.book.blocked.retain(|p| p.id != peer);
                let _ = reply.send(self.save());
            }
            Command::Host(h) => self.host(h),
            Command::Invite(peer, reply) => {
                let _ = reply.send(self.invite(peer));
            }
            Command::Join(from, reply) => self.join(from, reply),
            Command::Decline(from) => {
                if let Some(g) = self.got.remove(&from) {
                    self.send(from, Frame::Decline { id: g.id });
                }
            }
            Command::Route(peer, reply) => {
                let route = self.sessions.get(&peer).and_then(|s| {
                    let paths = s.conn.paths();
                    let path = paths.iter().find(|p| p.is_selected())?;
                    Some(Route {
                        direct: path.is_ip(),
                        rtt: path.rtt(),
                    })
                });
                let _ = reply.send(route);
            }
            Command::Close(done) => {
                let _ = done.send(());
            }
        }
    }

    // --- What is shown ----------------------------------------------------------------------

    fn show(&mut self) {
        let friends = self.book.friends.iter().map(|p| Friend {
            id: p.id,
            name: p.name.clone(),
            presence: match self.sessions.get(&p.id) {
                Some(s) if s.mutual => Presence::Online {
                    world: s.world.clone(),
                },
                _ if self.outdated.contains(&p.id) => Presence::Outdated,
                _ => Presence::Offline,
            },
            invited: self.sent.get(&p.id).map(|s| s.state),
        });
        let mut invites: Vec<Received> = self
            .got
            .iter()
            .map(|(id, g)| Received {
                from: *id,
                name: self.book.name_of(id).unwrap_or_default().to_owned(),
                world: g.world.clone(),
                joining: g.joining.is_some(),
                until: g.until.into_std(),
            })
            .collect();
        invites.sort_by_key(|i| i.until);
        let next = Snapshot {
            service: self.service,
            name: self.book.name.clone(),
            friends: friends.collect(),
            asking: self.book.asking.clone(),
            asked: self
                .asked()
                .map(|a| Person {
                    id: a.id,
                    name: a.name.clone(),
                })
                .collect(),
            blocked: self.book.blocked.clone(),
            invites,
            share: self.sharing.as_ref().map(|s| s.share.clone()),
        };
        self.snapshot.send_if_modified(|now| {
            let changed = *now != next;
            *now = next;
            changed
        });
    }
}
