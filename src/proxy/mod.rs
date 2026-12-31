//! Intercepting HTTP proxy.
//!
//! Each source (device, browser) gets its own local port, which is how a request is
//! attributed to where it came from even though everything arrives from 127.0.0.1.

mod tee;
pub(crate) mod upstream;
pub mod ws;

use crate::i18n::{tl, tr};
use crate::ca::CertAuthority;
use crate::model::*;
use crate::rules::{Action, Rule, RuleChange, host_matches, parse_header_lines};
use bytes::Bytes;
use http::header::{
    CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, HeaderMap, HeaderName, HeaderValue, UPGRADE, USER_AGENT,
};
use http::{Method, Request, Response, StatusCode, Uri, Version};
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::upgrade::OnUpgrade;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use parking_lot::{Mutex, RwLock};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tee::{End, Tee};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::LazyConfigAcceptor;
use upstream::{ConnInfo, Connector};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
type RespBody = UnsyncBoxBody<Bytes, BoxError>;
type HttpClient = Client<Connector, RespBody>;
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

/// How long a browser's or computer's host is passed through after refusing our certificate.
/// Devices keep it until the user tries again: an app that breaks every few minutes is worse
/// than one that is not decrypted.
const BYPASS_TTL: Duration = Duration::from_secs(120);
/// Connections dropped without a word before a host counts as refusing the certificate.
const SILENT_REFUSALS: u8 = 2;
const MAX_HEADER_LIST: u32 = 256 * 1024;
/// Largest body that is held in memory to be edited.
const MAX_HELD_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum Throttle {
    #[default]
    None,
    Fast4g,
    Slow3g,
    /// Long waits, and some requests never get through.
    Unstable,
    Offline,
}

impl Throttle {
    pub const ALL: [Self; 5] = [Self::None, Self::Fast4g, Self::Slow3g, Self::Unstable, Self::Offline];
    pub fn label(self) -> &'static str {
        match self {
            Self::None => tl("No throttling"),
            Self::Fast4g => tl("Fast 4G"),
            Self::Slow3g => tl("Slow 3G"),
            Self::Unstable => tl("Unstable"),
            Self::Offline => tl("Offline"),
        }
    }
    pub fn hint(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Fast4g | Self::Slow3g => tl("Every request waits longer and downloads slower"),
            Self::Unstable => tl("Waits up to 3 seconds, and one request in five loses its connection"),
            Self::Offline => tl("Every request loses its connection, as without a network"),
        }
    }
    /// Added latency and bytes per second, using Chrome DevTools' presets.
    fn profile(self) -> (Duration, Option<u64>) {
        match self {
            Self::None | Self::Offline => (Duration::ZERO, None),
            Self::Fast4g => (Duration::from_millis(165), Some(1_125_000)),
            Self::Slow3g => (Duration::from_millis(2000), Some(50_000)),
            Self::Unstable => (Duration::from_millis(random() % 3000), Some(200_000)),
        }
    }
}

/// Good enough to pick which request fails.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

#[derive(Clone, Debug)]
pub struct Options {
    /// Hosts relayed without decryption.
    pub excluded_hosts: Vec<String>,
    pub max_body: usize,
    pub accept_invalid_certs: bool,
    pub auto_bypass: bool,
    pub throttle: Throttle,
    pub rules: Vec<Rule>,
    /// Makes servers and caches send everything again instead of "304 Not Modified".
    pub no_cache: bool,
    /// Recorded responses that answer instead of the server.
    pub playback: Option<Arc<crate::playback::Playback>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            excluded_hosts: vec![],
            max_body: 8 * 1024 * 1024,
            accept_invalid_certs: false,
            auto_bypass: true,
            throttle: Throttle::None,
            rules: vec![],
            no_cache: false,
            playback: None,
        }
    }
}

/// Source of requests sent by the API client.
pub const API_SOURCE: &str = "api";

/// A request written by the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RequestSpec {
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: Bytes,
}

struct Clients {
    any: HttpClient,
    /// WebSocket upgrades only exist in HTTP/1.1.
    h1: HttpClient,
}

impl Clients {
    fn new(roots: rustls::RootCertStore, verify: bool) -> Self {
        let build = |alpn: &[&[u8]]| {
            Client::builder(TokioExecutor::new())
                .pool_timer(TokioTimer::new())
                .timer(TokioTimer::new())
                .pool_idle_timeout(Duration::from_secs(30))
                .http2_max_header_list_size(MAX_HEADER_LIST)
                .http2_adaptive_window(true)
                .build(Connector::new(upstream::client_config(roots.clone(), verify, alpn)))
        };
        Self { any: build(&[b"h2", b"http/1.1"]), h1: build(&[b"http/1.1"]) }
    }
}

struct Shared {
    ca: Arc<CertAuthority>,
    sink: EventSink,
    next_id: AtomicU64,
    capturing: AtomicBool,
    options: RwLock<Arc<Options>>,
    trust: Mutex<Trust>,
    verified: Clients,
    unverified: Clients,
    own_ports: Mutex<HashSet<u16>>,
    /// Port phones on the network can use as proxy, or 0. Shown on the setup page.
    lan_proxy: AtomicU16,
    paused: Mutex<HashMap<FlowId, tokio::sync::oneshot::Sender<Decision>>>,
    /// Devices where only chosen apps are inspected, by source.
    only_apps: Mutex<HashMap<String, OnlyApps>>,
    unknown_app: tokio::sync::Notify,
    own_browser: Mutex<Option<OwnBrowser>>,
    /// Requests of the API client that are on their way.
    sending: Mutex<HashMap<FlowId, tokio::task::AbortHandle>>,
    processes: crate::sources::cmd::Processes,
}

struct OnlyApps {
    /// Names by Android user id. An app that is not installed yet is missing here.
    chosen: HashMap<u32, Arc<str>>,
    others: HashSet<u32>,
    asked: Instant,
}

/// A browser window the user already had open, told apart from other programs on this
/// computer that use the same system proxy.
#[derive(Clone, Debug, PartialEq)]
pub struct OwnBrowser {
    /// Start of the process name, such as "Google Chrome".
    pub process: String,
    pub source: Source,
    /// Pass other programs on without showing them.
    pub only: bool,
}

/// Android gives each app a user id; the thousands above 100000 only tell the user profile.
pub fn app_id(uid: u32) -> u32 {
    uid % 100_000
}

type HostKey = (Arc<str>, String);

/// What is known about each app's opinion of our certificate, by source and host.
#[derive(Default)]
struct Trust {
    /// Passed through without decryption. `None` means until the user tries again.
    bypass: HashMap<HostKey, Option<Instant>>,
    /// Consecutive connections closed right after seeing the certificate.
    dropped: HashMap<HostKey, u8>,
    /// Hosts that were decrypted at least once; dropped spare connections mean nothing here.
    accepted: HashSet<HostKey>,
}

impl Trust {
    fn is_bypassed(&mut self, key: &HostKey) -> bool {
        self.bypass.retain(|_, until| until.is_none_or(|t| t > Instant::now()));
        self.bypass.contains_key(key)
    }
}

/// What the user did with a paused request or response.
pub enum Decision {
    Continue(Paused),
    Abort,
}

/// Clears the pause when it ends, including when the app hangs up while waiting.
struct PauseGuard<'a>(&'a Shared, FlowId);

impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        self.0.paused.lock().remove(&self.1);
        (self.0.sink)(Event::Unpaused(self.1));
    }
}

impl Shared {
    fn name_app(&self, mut source: Source, uid: Option<u32>) -> Source {
        let mut only = self.only_apps.lock();
        let Some(o) = only.get_mut(source.key.as_ref()) else { return source };
        source.app = uid.and_then(|id| o.chosen.get(&app_id(id)).cloned());
        source.hidden = source.app.is_none();
        let (true, Some(id)) = (source.hidden, uid.map(app_id)) else { return source };
        // Ids are reused after an app is removed, so known ones are doubted now and then too.
        if o.others.insert(id) || o.asked.elapsed() > Duration::from_secs(60) {
            o.asked = Instant::now();
            self.unknown_app.notify_one();
        }
        source
    }

    async fn name_program(&self, source: Source, tcp: &TcpStream) -> Source {
        let Some(own) = self.own_browser.lock().clone() else { return source };
        let (Ok(peer), Ok(here)) = (tcp.peer_addr(), tcp.local_addr()) else { return source };
        match self.processes.owner(peer.port(), here.port()).await {
            Some(p) if p.starts_with(&own.process) => own.source,
            Some(_) => Source { hidden: own.only, ..source },
            // Without an answer, showing too much is better than showing nothing.
            None => source,
        }
    }

    async fn pause(&self, item: Paused) -> Decision {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _guard = PauseGuard(self, item.id);
        self.paused.lock().insert(item.id, tx);
        (self.sink)(Event::Paused(Box::new(item)));
        rx.await.unwrap_or(Decision::Abort)
    }
}

#[derive(Clone)]
pub struct Engine {
    shared: Arc<Shared>,
    rt: tokio::runtime::Handle,
}

/// Stops listening when dropped.
pub struct Listener {
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
    shared: Arc<Shared>,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
        self.shared.own_ports.lock().remove(&self.port);
    }
}

impl Engine {
    pub fn new(ca: Arc<CertAuthority>, options: Options, rt: tokio::runtime::Handle, sink: EventSink) -> Self {
        let roots = upstream::root_store();
        let _guard = rt.enter();
        let shared = Shared {
            ca,
            sink,
            next_id: AtomicU64::new(1),
            capturing: AtomicBool::new(true),
            options: RwLock::new(Arc::new(options)),
            trust: Mutex::default(),
            verified: Clients::new(roots, true),
            unverified: Clients::new(rustls::RootCertStore::empty(), false),
            own_ports: Mutex::default(),
            lan_proxy: AtomicU16::new(0),
            paused: Mutex::default(),
            only_apps: Mutex::default(),
            unknown_app: tokio::sync::Notify::new(),
            own_browser: Mutex::default(),
            sending: Mutex::default(),
            processes: Default::default(),
        };
        drop(_guard);
        Self { shared: Arc::new(shared), rt }
    }

    pub fn ca(&self) -> &Arc<CertAuthority> {
        &self.shared.ca
    }
    pub fn runtime(&self) -> &tokio::runtime::Handle {
        &self.rt
    }
    pub fn emit(&self, event: Event) {
        (self.shared.sink)(event);
    }
    pub fn rules(&self) -> Vec<Rule> {
        self.shared.options.read().rules.clone()
    }
    /// Takes effect at once, even while the window is hidden; the window then saves it.
    pub fn change_rules(&self, change: RuleChange) {
        change.apply(&mut Arc::make_mut(&mut self.shared.options.write()).rules);
        self.emit(Event::RuleChanged(change));
    }
    pub fn set_options(&self, options: Options) {
        *self.shared.options.write() = Arc::new(options);
    }
    pub fn set_capturing(&self, on: bool) {
        self.shared.capturing.store(on, Ordering::Relaxed);
    }
    pub fn is_capturing(&self) -> bool {
        self.shared.capturing.load(Ordering::Relaxed)
    }
    /// Try decrypting every host again, e.g. after the certificate was installed.
    pub fn reset_bypass(&self) {
        *self.shared.trust.lock() = Trust::default();
    }
    /// The same for one device or browser.
    pub fn reset_bypass_for(&self, source: &str) {
        let mut t = self.shared.trust.lock();
        t.bypass.retain(|(s, _), _| s.as_ref() != source);
        t.dropped.retain(|(s, _), _| s.as_ref() != source);
        t.accepted.retain(|(s, _)| s.as_ref() != source);
    }
    /// Inspects some apps of a device and passes the others on. `None` inspects all of them.
    /// The connections must come through the relay, which names the app.
    pub fn set_only_apps(&self, source: &str, apps: Option<HashMap<u32, Arc<str>>>) {
        let mut only = self.shared.only_apps.lock();
        match apps {
            Some(chosen) => {
                let e = only.entry(source.to_owned()).or_insert_with(|| OnlyApps { chosen: HashMap::new(), others: HashSet::new(), asked: Instant::now() });
                if e.chosen != chosen {
                    (e.chosen, e.others) = (chosen, HashSet::new());
                }
            }
            None => drop(only.remove(source)),
        }
    }
    /// Follows a browser on the shared port. `None` treats every program the same again.
    pub fn set_own_browser(&self, browser: Option<OwnBrowser>) {
        *self.shared.own_browser.lock() = browser;
    }
    /// Resolves when an app is seen that was not there before. A reinstalled app gets a new id.
    pub async fn unknown_app(&self) {
        self.shared.unknown_app.notified().await;
    }
    /// Returns false when the app is no longer waiting.
    pub fn resolve(&self, id: FlowId, decision: Decision) -> bool {
        let waiting = self.shared.paused.lock().remove(&id);
        waiting.is_some_and(|tx| tx.send(decision).is_ok())
    }
    pub fn next_id(&self) -> FlowId {
        self.shared.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Tells the setup page which proxy port phones on the network can use, if any.
    pub fn set_lan_proxy(&self, port: Option<u16>) {
        self.shared.lan_proxy.store(port.unwrap_or(0), Ordering::Relaxed);
    }

    /// Opens a proxy port for `source`. Port 0 picks a free one.
    pub async fn listen(&self, source: Source, ip: IpAddr, port: u16) -> io::Result<Listener> {
        self.open(source, ip, port, Role::Proxy).await
    }

    /// Serves only the certificate and its instructions to the network, never the proxy.
    pub async fn listen_setup(&self, port: u16) -> io::Result<Listener> {
        let source = Source::new("setup", tl("This computer"), SourceKind::Shared);
        let ip = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
        match self.open(source.clone(), ip, port, Role::Setup).await {
            Err(_) if port != 0 => self.open(source, ip, 0, Role::Setup).await,
            r => r,
        }
    }

    async fn open(&self, source: Source, ip: IpAddr, port: u16, role: Role) -> io::Result<Listener> {
        let listener = TcpListener::bind((ip, port)).await?;
        let port = listener.local_addr()?.port();
        self.shared.own_ports.lock().insert(port);
        let shared = self.shared.clone();
        let task = self.rt.spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((tcp, peer)) => {
                        let _ = tcp.set_nodelay(true);
                        let source = name_peer(&source, peer);
                        tokio::spawn(greet(shared.clone(), source, role, tcp));
                    }
                    // Out of file descriptors: back off instead of spinning.
                    Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
        });
        Ok(Listener { port, task, shared: self.shared.clone() })
    }

    /// Gives up on a request that was sent with [`Self::send`].
    pub fn cancel(&self, id: FlowId) {
        if let Some(task) = self.shared.sending.lock().remove(&id) {
            task.abort();
            self.emit(Event::Failed { id, error: crate::i18n::tk("Cancelled").into(), body: None, total: Duration::ZERO });
        }
    }

    /// Sends a request of the API client. It is recorded like captured ones.
    pub fn send(&self, spec: RequestSpec) -> Result<FlowId, String> {
        self.send_from(Source::new("composer", tl("Sent again"), SourceKind::Composer), spec)
    }

    /// The same for the API client, whose requests are not part of the captured traffic.
    pub fn send_api(&self, spec: RequestSpec) -> Result<FlowId, String> {
        self.send_from(Source::new(API_SOURCE, "API client", SourceKind::Composer), spec)
    }

    fn send_from(&self, source: Source, spec: RequestSpec) -> Result<FlowId, String> {
        let uri: Uri = spec.url.trim().parse().map_err(|_| tl("Enter a valid URL").to_owned())?;
        if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.host().is_none() {
            return Err(tl("The URL must start with http:// or https://").into());
        }
        let method = Method::from_bytes(spec.method.as_bytes()).map_err(|_| tl("Invalid method").to_owned())?;
        let mut headers = HeaderMap::new();
        for (k, v) in &spec.headers {
            // Length and framing are derived from the body that is actually sent.
            if k.starts_with(':') || k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
                continue;
            }
            let name = HeaderName::try_from(k.as_str()).map_err(|_| tr!("Invalid header name: {}", k))?;
            let value = HeaderValue::from_bytes(v.as_bytes()).map_err(|_| tr!("Invalid value for {}", k))?;
            headers.append(name, value);
        }
        if !spec.body.is_empty() || matches!(method, Method::POST | Method::PUT | Method::PATCH) {
            headers.insert(CONTENT_LENGTH, spec.body.len().into());
        }
        let url = spec.url.trim().to_owned();
        let id = self.next_id();
        let shared = self.shared.clone();
        // Held until the task is registered, so that it cannot finish before.
        let mut sending = self.shared.sending.lock();
        let task = self.rt.spawn(async move {
            let incoming = Exchange {
                id,
                source,
                method,
                connect_to: None,
                url,
                headers,
                version: Version::HTTP_11,
                upgrade: None,
                record: true,
            };
            let res = exchange(&shared, incoming, full(spec.body)).await;
            let mut body = res.into_body();
            while let Some(Ok(_)) = body.frame().await {}
            shared.sending.lock().remove(&id);
        });
        sending.insert(id, task.abort_handle());
        Ok(id)
    }
}

/// Devices on the network share one port, so they are told apart by address.
fn name_peer(source: &Source, peer: SocketAddr) -> Source {
    let ip = peer.ip().to_canonical();
    if source.kind != SourceKind::Shared || ip.is_loopback() {
        return source.clone();
    }
    Source::new(&format!("lan:{ip}"), &ip.to_string(), SourceKind::Shared)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Proxy,
    Setup,
}

/// Starts a new connection. A client that opens with TLS is the setup page testing whether
/// the phone trusts our certificate; proxy clients always start in plain text.
async fn greet(shared: Arc<Shared>, mut source: Source, role: Role, mut tcp: TcpStream) {
    if source.kind == SourceKind::Android {
        let Ok(uid) = read_app(&mut tcp).await else { return };
        source = shared.name_app(source, uid);
    }
    if source.key.as_ref() == "shared" {
        source = shared.name_program(source, &tcp).await;
    }
    let mut first = [0u8; 1];
    if !matches!(tcp.peek(&mut first).await, Ok(1)) {
        return;
    }
    if first[0] != 0x16 {
        return match role {
            Role::Proxy => {
                serve(shared, source, None, tcp).await;
            }
            Role::Setup => serve_setup(shared, source, false, tcp).await,
        };
    }
    let Ok(addr) = tcp.local_addr() else { return };
    let Ok(config) = shared.ca.server_config(&addr.ip().to_canonical().to_string(), false) else { return };
    if let Ok(tls) = tokio_rustls::TlsAcceptor::from(config).accept(tcp).await {
        serve_setup(shared, source, true, tls).await;
    }
}

/// Reads the 16 bytes our relay on the phone puts in front: "TAPLINE:" and the app's uid in hex.
/// Without the relay a connection starts with the request, which is left untouched.
async fn read_app(tcp: &mut TcpStream) -> io::Result<Option<u32>> {
    const MARK: &[u8; 8] = b"TAPLINE:";
    let mut head = [0u8; 16];
    loop {
        let n = tcp.peek(&mut head).await?;
        if n == 0 || head[..n.min(8)] != MARK[..n.min(8)] {
            return Ok(None);
        }
        if n >= 8 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tcp.read_exact(&mut head).await?;
    Ok(std::str::from_utf8(&head[8..]).ok().and_then(|h| u32::from_str_radix(h, 16).ok()))
}

async fn serve_setup<S>(shared: Arc<Shared>, source: Source, secure: bool, io: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = service_fn(move |req: Request<Incoming>| {
        let own = req.uri().authority().is_none();
        let res = if own {
            builtin_page(&shared, &source, req.uri().path(), req.headers(), secure)
        } else {
            text(StatusCode::FORBIDDEN, "This port only serves the certificate")
        };
        async move { Ok::<_, Infallible>(res) }
    });
    let _ = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(io), service).await;
}

/// Marks a response that must not reach the app: its connection breaks instead.
#[derive(Clone)]
struct Lost;

/// Where requests inside a CONNECT tunnel are headed.
#[derive(Clone)]
struct Origin {
    scheme: &'static str,
    /// Name shown to the user (SNI when the client connected by address).
    host: String,
    connect_host: String,
    port: u16,
}

/// Returns how many requests arrived on the connection.
async fn serve<S>(shared: Arc<Shared>, source: Source, origin: Option<Origin>, io: S) -> usize
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let origin = origin.map(Arc::new);
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let service = service_fn(move |req| {
        // The first request proves that the app accepted the certificate.
        if seen.fetch_add(1, Ordering::Relaxed) == 0
            && let Some(o) = origin.as_ref().filter(|o| o.scheme == "https")
        {
            let key = (source.key.clone(), o.connect_host.to_ascii_lowercase());
            let mut trust = shared.trust.lock();
            trust.dropped.remove(&key);
            trust.accepted.insert(key);
        }
        let (shared, source, origin) = (shared.clone(), source.clone(), origin.clone());
        async move {
            let res = route(shared, source, origin, req).await;
            // An error here ends the connection, which is what an app sees without a network.
            if res.extensions().get::<Lost>().is_some() { Err(std::io::Error::other("connection lost")) } else { Ok(res) }
        }
    });
    let mut builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
    builder.http1().timer(TokioTimer::new()).header_read_timeout(None).half_close(true);
    builder.http2().timer(TokioTimer::new()).max_header_list_size(MAX_HEADER_LIST).adaptive_window(true);
    // Errors here only mean the client hung up; each request already reported its own result.
    let _ = builder.serve_connection_with_upgrades(TokioIo::new(io), service).await;
    count.load(Ordering::Relaxed)
}

async fn route(
    shared: Arc<Shared>,
    source: Source,
    origin: Option<Arc<Origin>>,
    mut req: Request<Incoming>,
) -> Response<RespBody> {
    if req.method() == Method::CONNECT && origin.is_none() {
        return connect(shared, source, req);
    }
    let path = req.uri().path_and_query().map_or("/", |p| p.as_str()).to_owned();
    let is_ws = req.headers().get(UPGRADE).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let (scheme, authority, connect_to) = match &origin {
        Some(o) => {
            let default = if o.scheme == "https" { 443 } else { 80 };
            let connect = (o.connect_host != o.host).then(|| (o.connect_host.clone(), o.port));
            (o.scheme, join_authority(&o.host, o.port, default), connect)
        }
        None => match req.uri().authority() {
            Some(a) => ("http", a.to_string(), None),
            None => return builtin_page(&shared, &source, &path, req.headers(), false),
        },
    };
    let (host, port) = split_host_port(&authority, if scheme == "https" { 443 } else { 80 });
    if is_own_address(&shared, &host, port) {
        return builtin_page(&shared, &source, &path, req.headers(), scheme == "https");
    }
    let scheme = match (scheme, is_ws) {
        ("https", true) => "wss",
        (_, true) => "ws",
        (s, false) => s,
    };
    let incoming = Exchange {
        id: shared.next_id.fetch_add(1, Ordering::Relaxed),
        record: !source.hidden && shared.capturing.load(Ordering::Relaxed),
        source,
        method: req.method().clone(),
        connect_to,
        url: format!("{scheme}://{authority}{path}"),
        headers: std::mem::take(req.headers_mut()),
        version: req.version(),
        upgrade: is_ws.then(|| hyper::upgrade::on(&mut req)),
    };
    exchange(&shared, incoming, req.into_body().map_err(Into::into).boxed_unsync()).await
}

fn join_authority(host: &str, port: u16, default: u16) -> String {
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
    if port == default { host } else { format!("{host}:{port}") }
}

fn is_own_address(shared: &Shared, host: &str, port: u16) -> bool {
    if host.eq_ignore_ascii_case("tapline.cert") {
        return true;
    }
    if !shared.own_ports.lock().contains(&port) {
        return false;
    }
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback() || lan_addresses().iter().any(|a| a.ip == ip))
}

// ---------------------------------------------------------------------------------------
// CONNECT tunnels

fn connect(shared: Arc<Shared>, source: Source, req: Request<Incoming>) -> Response<RespBody> {
    let Some(authority) = req.uri().authority().map(ToString::to_string) else {
        return text(StatusCode::BAD_REQUEST, "CONNECT needs host:port");
    };
    let (host, port) = split_host_port(&authority, 443);
    tokio::spawn(async move {
        if let Ok(upgraded) = hyper::upgrade::on(req).await {
            tunnel(shared, source, host, port, TokioIo::new(upgraded)).await;
        }
    });
    Response::new(empty())
}

/// What a browser does for itself: sign-in, updates, reports. No page depends on it being
/// read, and it is what fails first and loudest while a certificate is not trusted yet.
fn is_browser_service(host: &str) -> bool {
    const DOMAINS: [&str; 7] = ["*.gvt1.com", "*.gvt2.com", "*.gvt3.com", "*.brave.com", "*.smartscreen.microsoft.com", "*.config.edge.skype.com", "*.push.services.mozilla.com"];
    const NAMES: [&str; 14] = [
        "oauthaccountmanager", "clientservices", "update", "optimizationguide-pa", "safebrowsing", "safebrowsingohttpgateway", "content-autofill",
        "chromesyncpasswords-pa", "passwordsleakcheck-pa", "developers", "chromewebstore", "edgedl", "android", "people-pa",
    ];
    let host = host.to_ascii_lowercase();
    DOMAINS.iter().any(|d| host_matches(d, &host))
        || host.strip_suffix(".googleapis.com").is_some_and(|n| NAMES.contains(&n))
        || host.strip_suffix(".google.com").is_some_and(|n| matches!(n, "mtalk" | "clients1" | "clients2" | "clients3" | "clients4" | "clients5" | "clients6"))
        || host == "edge.microsoft.com"
}

async fn tunnel<S>(shared: Arc<Shared>, mut source: Source, host: String, port: u16, mut io: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    source.hidden |= source.kind == SourceKind::Browser && is_browser_service(&host);
    let options = shared.options.read().clone();
    let bypass_key = (source.key.clone(), host.to_ascii_lowercase());
    let reason = if source.hidden || options.excluded_hosts.iter().any(|p| host_matches(p, &host)) {
        Some(TunnelReason::Excluded)
    } else {
        (options.auto_bypass && shared.trust.lock().is_bypassed(&bypass_key)).then_some(TunnelReason::AutoBypass)
    };
    if let Some(reason) = reason {
        return relay(&shared, source, &host, port, reason, io).await;
    }

    let mut first = [0u8; 1];
    match tokio::time::timeout(Duration::from_secs(3), io.read(&mut first)).await {
        Ok(Ok(0) | Err(_)) => return,
        Ok(Ok(_)) => {}
        // The server speaks first (SMTP, SSH...), so this is not HTTP.
        Err(_) => return relay(&shared, source, &host, port, TunnelReason::NotHttp, io).await,
    }
    let io = Rewind { first: Some(first[0]), io };
    if first[0] != 0x16 {
        if !first[0].is_ascii_uppercase() {
            return relay(&shared, source, &host, port, TunnelReason::NotHttp, io).await;
        }
        let origin = Origin { scheme: "http", connect_host: host.clone(), host, port };
        serve(shared, source, Some(origin), io).await;
        return;
    }

    let Ok(start) = LazyConfigAcceptor::new(rustls::server::Acceptor::default(), io).await else { return };
    let hello = start.client_hello();
    let name = match (host.parse::<IpAddr>(), hello.server_name()) {
        (Ok(_), Some(sni)) => sni.to_owned(),
        _ => host.clone(),
    };
    let h2 = hello.alpn().is_some_and(|mut a| a.any(|p| p == b"h2"));
    let config = match shared.ca.server_config(&name, h2) {
        Ok(c) => c,
        Err(e) => return handshake_failed(&shared, source, &host, port, tr!("Could not create a certificate: {}", e)),
    };
    match start.into_stream(config).await {
        Ok(tls) => {
            let origin = Origin { scheme: "https", host: name, connect_host: host.clone(), port };
            let start = Instant::now();
            let requests = serve(shared.clone(), source.clone(), Some(origin.clone()), tls).await;
            // Pinning is checked after the handshake: the app then hangs up at once.
            if requests == 0 && start.elapsed() < Duration::from_secs(5) {
                silent_refusal(&shared, source, bypass_key, &origin.connect_host, port);
            }
        }
        Err(e) if is_cert_alert(&e) => {
            refused(&shared, source, bypass_key, &host, port, tl("The app does not trust the Tapline certificate, so this HTTPS connection cannot be read"));
        }
        // Either a spare connection that was not needed, or an app that hides its reason.
        Err(e) if matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe) => {
            silent_refusal(&shared, source, bypass_key, &host, port);
        }
        Err(e) => handshake_failed(&shared, source, &host, port, tr!("TLS handshake failed: {}", e)),
    }
}

/// Remembers that an app refuses the certificate, so its next connection goes straight through.
fn refused(shared: &Shared, source: Source, key: HostKey, host: &str, port: u16, why: &str) {
    let until = (source.kind != SourceKind::Android).then(|| Instant::now() + BYPASS_TTL);
    {
        let mut trust = shared.trust.lock();
        trust.dropped.remove(&key);
        trust.bypass.insert(key, until);
    }
    (shared.sink)(Event::CertRejected { source: source.clone(), host: host.to_owned() });
    handshake_failed(shared, source, host, port, why.to_owned());
}

/// Counts connections closed without an explanation. Browsers open spare ones all the time,
/// so this only applies to devices, and only to hosts that never worked.
fn silent_refusal(shared: &Shared, source: Source, key: HostKey, host: &str, port: u16) {
    if source.kind != SourceKind::Android {
        return;
    }
    {
        let mut trust = shared.trust.lock();
        if trust.accepted.contains(&key) || trust.is_bypassed(&key) {
            return;
        }
        let n = trust.dropped.entry(key.clone()).or_default();
        *n += 1;
        if *n < SILENT_REFUSALS {
            return;
        }
    }
    refused(shared, source, key, host, port, tl("The app hangs up as soon as it sees the Tapline certificate. It probably pins the certificate of its server"));
}

fn is_cert_alert(e: &io::Error) -> bool {
    use rustls::AlertDescription as A;
    matches!(
        e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()),
        Some(rustls::Error::AlertReceived(
            A::UnknownCA | A::BadCertificate | A::CertificateUnknown | A::AccessDenied | A::UnsupportedCertificate
        ))
    )
}

fn handshake_failed(shared: &Shared, source: Source, host: &str, port: u16, error: String) {
    if !shared.capturing.load(Ordering::Relaxed) {
        return;
    }
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    let url = format!("https://{}/", join_authority(host, port, 443));
    (shared.sink)(Event::Started(Box::new(Flow::new(id, source, "CONNECT", &url))));
    (shared.sink)(Event::Failed { id, error, body: None, total: Duration::ZERO });
}

/// Copies bytes both ways without looking inside.
async fn relay<S>(shared: &Shared, source: Source, host: &str, port: u16, reason: TunnelReason, mut io: S)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let record = !source.hidden && shared.capturing.load(Ordering::Relaxed);
    let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
    let start = Instant::now();
    if record {
        let url = format!("https://{}/", join_authority(host, port, 443));
        let mut flow = Flow::new(id, source.clone(), "CONNECT", &url);
        flow.state = FlowState::Tunnel(reason);
        (shared.sink)(Event::Started(Box::new(flow)));
    }
    let result = match upstream::dial(map_emulator_host(&source, host), port).await {
        Ok((mut up, ..)) => {
            // Half-open or reset connections are normal at the end of a tunnel.
            let _ = tokio::io::copy_bidirectional(&mut io, &mut up).await;
            Ok(())
        }
        Err(e) => Err(e.to_string()),
    };
    if record {
        let total = start.elapsed();
        (shared.sink)(match result {
            Ok(()) => Event::ResponseDone { id, body: Body::default(), trailers: vec![], total },
            Err(error) => Event::Failed { id, error, body: None, total },
        });
    }
}

/// Inside an Android emulator the host machine is 10.0.2.2 (10.0.3.2 on Genymotion).
fn map_emulator_host<'a>(source: &Source, host: &'a str) -> &'a str {
    if source.is_emulator && matches!(host, "10.0.2.2" | "10.0.3.2") { "127.0.0.1" } else { host }
}

/// Puts one already-read byte back in front of a stream.
struct Rewind<S> {
    first: Option<u8>,
    io: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Rewind<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if buf.remaining() > 0
            && let Some(b) = self.first.take()
        {
            buf.put_slice(&[b]);
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Rewind<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.io).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

// ---------------------------------------------------------------------------------------
// One request and its response

struct Exchange {
    id: FlowId,
    source: Source,
    method: Method,
    /// Address to dial when it differs from the host in `url`.
    connect_to: Option<(String, u16)>,
    url: String,
    headers: HeaderMap,
    version: Version,
    upgrade: Option<OnUpgrade>,
    record: bool,
}

/// What the matching rules add up to.
#[derive(Default)]
struct Plan {
    name: Option<String>,
    delay: Duration,
    redirect: Option<Uri>,
    set_headers: Vec<(HeaderName, HeaderValue)>,
    mock: Option<(StatusCode, HeaderMap, Bytes)>,
    block: bool,
    edits: Vec<(Vec<crate::jsonpath::Step>, serde_json::Value)>,
    pause_request: bool,
    pause_response: bool,
}

fn plan(rules: &[Rule], method: &str, url: &str) -> Plan {
    let mut plan = Plan::default();
    // A rule made for localhost also works for an emulator, which calls it differently.
    let here = crate::api::live::from_emulator(url);
    for rule in rules.iter().filter(|r| (r.matches(method, url) || (here != url && r.matches(method, &here))) && r.problem().is_none()) {
        plan.name = Some(match plan.name.take() {
            Some(n) => format!("{n}, {}", rule.name),
            None => rule.name.clone(),
        });
        match &rule.action {
            Action::Delay { ms } => plan.delay += Duration::from_millis(*ms),
            Action::Redirect { target } => plan.redirect = target.parse().ok(),
            Action::SetHeader { name, value } => {
                if let (Ok(n), Ok(v)) = (HeaderName::try_from(name.as_str()), HeaderValue::try_from(value.as_str())) {
                    plan.set_headers.push((n, v));
                }
            }
            Action::EditJson { path, value } => {
                if let Some(steps) = crate::jsonpath::parse(path) {
                    plan.edits.push((steps, crate::jsonpath::parse_value(value)));
                }
            }
            Action::Pause { request, response } => {
                plan.pause_request |= request;
                plan.pause_response |= response;
            }
            Action::Block => {
                plan.block = true;
                break;
            }
            Action::Mock { status, headers, body } => {
                let mut map = HeaderMap::new();
                for (k, v) in parse_header_lines(headers) {
                    if let (Ok(n), Ok(v)) = (HeaderName::try_from(k), HeaderValue::try_from(v)) {
                        map.append(n, v);
                    }
                }
                let status = StatusCode::from_u16(*status).unwrap_or(StatusCode::OK);
                plan.mock = Some((status, map, Bytes::from(body.clone())));
                break;
            }
        }
    }
    plan
}

async fn exchange(shared: &Arc<Shared>, mut ex: Exchange, req_body: RespBody) -> Response<RespBody> {
    let start = Instant::now();
    let mut options = shared.options.read().clone();
    if ex.source.hidden || ex.source.key.as_ref() == API_SOURCE {
        // Rules and throttling are meant for the app being inspected.
        let o = Arc::make_mut(&mut options);
        (o.rules, o.throttle, o.no_cache, o.playback) = (vec![], Throttle::None, false, None);
    }
    let mut plan = plan(&options.rules, ex.method.as_str(), &ex.url);
    // Rules that answer go first, so a recording can still be changed in places.
    let playback = options.playback.clone().filter(|_| plan.mock.is_none() && !plan.block && ex.upgrade.is_none());
    let recorded = playback.as_ref().is_some_and(|p| p.knows(ex.method.as_str(), &ex.url));
    if recorded {
        plan.name = Some(plan.name.map_or(crate::playback::NAME.to_owned(), |n| format!("{n}, {}", tl(crate::playback::NAME))));
    }
    let id = ex.id;
    let sink: EventSink = if ex.record { shared.sink.clone() } else { Arc::new(|_| {}) };

    let mut flow = Flow::new(id, ex.source.clone(), ex.method.as_str(), &ex.url);
    flow.req_headers = copy_headers(&ex.headers);
    flow.conn.client_http = version_label(ex.version).into();
    flow.is_ws = ex.upgrade.is_some();
    flow.rule = plan.name.clone();
    sink(Event::Started(Box::new(flow)));

    let on_body = sink.clone();
    let req_body = Tee::new(req_body, options.max_body, move |body, _| {
        if body.wire_len > 0 {
            on_body(Event::RequestBody { id, body });
        }
    });
    let fail = |error: String, status: StatusCode| {
        sink(Event::Failed { id, error: error.clone(), body: None, total: start.elapsed() });
        text(status, &format!("Tapline: {error}\n"))
    };

    let (latency, rate) = options.throttle.profile();
    let wait = plan.delay + latency;
    if !wait.is_zero() {
        tokio::time::sleep(wait).await;
    }
    let lost = match options.throttle {
        Throttle::Offline => Some(tl("Connection lost on purpose: the network is set to Offline")),
        Throttle::Unstable if random().is_multiple_of(5) => Some(tl("Connection lost on purpose: the network is set to Unstable")),
        _ => None,
    };
    if let Some(why) = lost {
        let mut res = fail(why.into(), StatusCode::BAD_GATEWAY);
        res.extensions_mut().insert(Lost);
        return res;
    }
    if plan.block {
        return fail(tr!("Blocked by rule \"{}\"", plan.name.unwrap_or_default()), StatusCode::FORBIDDEN);
    }
    if let Some((status, headers, body)) = plan.mock {
        // Read the request to the end so its payload is still captured.
        let mut req_body = req_body;
        while let Some(Ok(_)) = req_body.frame().await {}
        let mut res = Response::new(full(body));
        *res.status_mut() = status;
        *res.headers_mut() = headers;
        res.headers_mut().remove(CONTENT_LENGTH);
        return deliver(sink, id, start, res, None, &options, rate);
    }

    if let Some(playback) = playback {
        if recorded {
            let sent = match collect(req_body.boxed_unsync()).await {
                Ok(b) => decode_owned(&mut ex.headers, b),
                Err(e) => return fail(tr!("Request interrupted: {}", e), StatusCode::BAD_REQUEST),
            };
            let Some(found) = playback.answer(ex.method.as_str(), &ex.url, &sent) else {
                return fail(tl("Not in the recording").into(), StatusCode::BAD_GATEWAY);
            };
            let bodyless = ex.method == Method::HEAD || matches!(found.status, 204 | 205);
            let mut res = Response::new(if bodyless { empty() } else { full(found.body.clone()) });
            *res.status_mut() = StatusCode::from_u16(found.status).unwrap_or(StatusCode::OK);
            *res.headers_mut() = header_map(&found.headers);
            if !plan.edits.is_empty() || plan.pause_response {
                res = match change_response(shared, &ex, plan, res).await {
                    Ok(r) => r,
                    Err((e, status)) => return fail(e, status),
                };
            }
            return deliver(sink, id, start, res, None, &options, rate);
        }
        if playback.strict {
            return fail(tl("Not in the recording, and playback does not ask the server").into(), StatusCode::BAD_GATEWAY);
        }
    }

    let is_ws = ex.upgrade.is_some();
    if options.no_cache && !is_ws {
        for name in ["if-none-match", "if-modified-since", "if-range"] {
            ex.headers.remove(name);
        }
        ex.headers.insert("cache-control", HeaderValue::from_static("no-cache"));
        ex.headers.insert("pragma", HeaderValue::from_static("no-cache"));
    }
    let mut req_body = req_body.boxed_unsync();
    if plan.pause_request && !is_ws {
        let data = match collect(req_body).await {
            Ok(b) => b,
            Err(e) => return fail(tr!("Request interrupted: {}", e), StatusCode::BAD_REQUEST),
        };
        let item = Paused {
            id,
            status: None,
            method: ex.method.to_string(),
            url: ex.url.clone(),
            headers: copy_headers(&ex.headers),
            body: decode_owned(&mut ex.headers, data),
        };
        let item = Paused { headers: copy_headers(&ex.headers), ..item };
        match shared.pause(item).await {
            Decision::Abort => return fail(tl("Stopped while paused").into(), StatusCode::FORBIDDEN),
            Decision::Continue(p) => {
                ex.headers = header_map(&p.headers);
                ex.headers.remove(CONTENT_LENGTH);
                if !p.body.is_empty() {
                    ex.headers.insert(CONTENT_LENGTH, p.body.len().into());
                }
                ex.method = p.method.parse().unwrap_or(ex.method);
                if p.url != ex.url {
                    // The Host header must follow the new address.
                    ex.headers.remove(HOST);
                    ex.connect_to = None;
                    ex.url.clone_from(&p.url);
                }
                sink(Event::RequestEdited { id, method: p.method, url: p.url, headers: p.headers });
                let wire_len = p.body.len() as u64;
                sink(Event::RequestBody { id, body: Body { raw: p.body.clone(), wire_len, ..Default::default() } });
                req_body = full(p.body);
            }
        }
    }
    let req = match build_request(&mut ex, &plan, req_body) {
        Ok(r) => r,
        Err(e) => return fail(e, StatusCode::BAD_REQUEST),
    };
    let clients = if options.accept_invalid_certs { &shared.unverified } else { &shared.verified };
    let client = if is_ws { &clients.h1 } else { &clients.any };
    let mut res = match client.request(req).await {
        Ok(r) => r,
        Err(e) => return fail(explain(&e), StatusCode::BAD_GATEWAY),
    };
    let info = res.extensions().get::<ConnInfo>().cloned();

    if res.status() == StatusCode::SWITCHING_PROTOCOLS
        && let Some(client_side) = ex.upgrade.take()
    {
        let server_side = hyper::upgrade::on(&mut res);
        let (parts, _) = res.into_parts();
        report_head(&sink, id, start, &parts, info.as_ref());
        tokio::spawn(relay_ws(sink, id, start, client_side, server_side));
        let mut out = Response::new(empty());
        *out.status_mut() = parts.status;
        *out.headers_mut() = parts.headers;
        return out;
    }
    let mut res = res.map(|b| b.map_err(Into::into).boxed_unsync());
    if (!plan.edits.is_empty() || plan.pause_response) && !is_live(res.headers()) {
        res = match change_response(shared, &ex, plan, res).await {
            Ok(r) => r,
            Err((e, status)) => return fail(e, status),
        };
    }
    deliver(sink, id, start, res, info, &options, rate)
}

/// Applies JSON edits, then lets the user look at the response if a rule asks for it.
async fn change_response(
    shared: &Shared,
    ex: &Exchange,
    plan: Plan,
    res: Response<RespBody>,
) -> Result<Response<RespBody>, (String, StatusCode)> {
    let (mut parts, body) = res.into_parts();
    let raw = collect(body).await.map_err(|e| (tr!("Response interrupted: {}", e), StatusCode::BAD_GATEWAY))?;
    let mut data = decode_owned(&mut parts.headers, raw);
    if !plan.edits.is_empty()
        && let Some(mut json) = crate::body::parse_json(&data)
    {
        let changed: usize = plan.edits.iter().map(|(path, value)| crate::jsonpath::set(&mut json, path, value)).sum();
        if changed > 0 {
            data = serde_json::to_vec(&json).unwrap_or_default().into();
        }
    }
    if plan.pause_response {
        let item = Paused {
            id: ex.id,
            status: Some(parts.status.as_u16()),
            method: ex.method.to_string(),
            url: ex.url.clone(),
            headers: copy_headers(&parts.headers),
            body: data,
        };
        match shared.pause(item).await {
            Decision::Abort => return Err((tl("Stopped while paused").into(), StatusCode::FORBIDDEN)),
            Decision::Continue(p) => {
                parts.status = p.status.and_then(|s| StatusCode::from_u16(s).ok()).unwrap_or(parts.status);
                parts.extensions.remove::<hyper::ext::ReasonPhrase>();
                parts.headers = header_map(&p.headers);
                data = p.body;
            }
        }
    }
    // The old validator describes a body that no longer exists.
    parts.headers.remove("etag");
    parts.headers.remove(CONTENT_LENGTH);
    let bodyless = ex.method == Method::HEAD || matches!(parts.status.as_u16(), 204 | 304);
    Ok(Response::from_parts(parts, if bodyless { empty() } else { full(data) }))
}

async fn collect(mut body: RespBody) -> Result<Bytes, String> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame.map_err(|e| e.to_string())?.into_data() {
            if out.len() + data.len() > MAX_HELD_BODY {
                return Err(tl("the body is too large to be edited").into());
            }
            out.extend_from_slice(&data);
        }
    }
    Ok(out.into())
}

/// Decompresses a complete body and drops the header that described it.
fn decode_owned(headers: &mut HeaderMap, raw: Bytes) -> Bytes {
    if !headers.contains_key("content-encoding") {
        return raw;
    }
    let body = Body { wire_len: raw.len() as u64, raw, ..Default::default() };
    let decoded = crate::body::decode(&body, &copy_headers(headers));
    if decoded.note.is_some() {
        return body.raw;
    }
    headers.remove("content-encoding");
    decoded.data.into()
}

fn header_map(list: &Headers) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in list {
        if let (Ok(k), Ok(v)) = (HeaderName::try_from(k.as_str()), HeaderValue::from_bytes(v.as_bytes())) {
            map.append(k, v);
        }
    }
    map
}

/// Streams never end, so they cannot be held back to be edited.
fn is_live(headers: &HeaderMap) -> bool {
    headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| {
        v.starts_with("text/event-stream") || v.contains("ndjson") || v.starts_with("application/grpc")
    })
}

fn build_request(ex: &mut Exchange, plan: &Plan, body: RespBody) -> Result<Request<RespBody>, String> {
    let mut parts = ex.url.parse::<Uri>().map_err(|e| tr!("Invalid URL: {}", e))?.into_parts();
    let mut headers = std::mem::take(&mut ex.headers);
    let is_ws = ex.upgrade.is_some();
    strip_hop_headers(&mut headers, is_ws);

    let original = parts.authority.clone().ok_or(tl("The URL has no host"))?;
    if let Some(target) = &plan.redirect {
        let target = target.clone().into_parts();
        parts.scheme = target.scheme;
        parts.authority = target.authority;
        headers.remove(HOST);
    } else {
        // Dial another address while the server still sees the name the app asked for.
        let dial = match &ex.connect_to {
            Some((host, port)) => Some((map_emulator_host(&ex.source, host).to_owned(), *port)),
            None => {
                let default = if matches!(parts.scheme.as_ref().map(|s| s.as_str()), Some("https" | "wss")) { 443 } else { 80 };
                let (host, port) = split_host_port(original.as_str(), default);
                let mapped = map_emulator_host(&ex.source, &host);
                (mapped != host).then(|| (mapped.to_owned(), port))
            }
        };
        if let Some((host, port)) = dial {
            if !headers.contains_key(HOST) {
                headers.insert(HOST, HeaderValue::try_from(original.as_str()).map_err(|e| e.to_string())?);
            }
            parts.authority = Some(join_authority(&host, port, 0).parse().map_err(|_| tl("Invalid host").to_owned())?);
        }
    }
    parts.scheme = match parts.scheme.as_ref().map(|s| s.as_str()) {
        Some("wss" | "https") => Some(http::uri::Scheme::HTTPS),
        _ => Some(http::uri::Scheme::HTTP),
    };
    for (name, value) in &plan.set_headers {
        headers.insert(name.clone(), value.clone());
    }
    // HTTP/2 names the server in :authority, and Google resets streams that repeat it in Host.
    // The client adds Host again for HTTP/1.1.
    let same = |h: &HeaderValue| parts.authority.as_ref().is_some_and(|a| h.as_bytes().eq_ignore_ascii_case(a.as_str().as_bytes()));
    if headers.get(HOST).is_some_and(same) {
        headers.remove(HOST);
    }
    let mut req = Request::new(body);
    *req.method_mut() = ex.method.clone();
    *req.uri_mut() = Uri::from_parts(parts).map_err(|e| tr!("Invalid URL: {}", e))?;
    *req.headers_mut() = headers;
    Ok(req)
}

/// Removes headers that only apply to the connection between client and proxy.
fn strip_hop_headers(headers: &mut HeaderMap, is_ws: bool) {
    let listed: Vec<HeaderName> = headers
        .get_all(CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|n| HeaderName::try_from(n.trim()).ok())
        .collect();
    for name in listed.iter().filter(|n| !is_ws || *n != UPGRADE) {
        headers.remove(name);
    }
    for name in ["proxy-connection", "proxy-authorization", "keep-alive", "transfer-encoding", "expect"] {
        headers.remove(name);
    }
    if headers.get("te").is_some_and(|v| v != "trailers") {
        headers.remove("te");
    }
    if is_ws {
        headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        // Without compression every message can be shown as sent.
        headers.remove("sec-websocket-extensions");
    } else {
        headers.remove(CONNECTION);
        headers.remove(UPGRADE);
    }
}

fn report_head(sink: &EventSink, id: FlowId, start: Instant, parts: &http::response::Parts, info: Option<&ConnInfo>) {
    let mut timing = Timing { ttfb: Some(start.elapsed()), ..Default::default() };
    let mut conn = ConnDetails { server_http: version_label(parts.version).into(), ..Default::default() };
    if let Some(i) = info {
        timing.reused = i.used.swap(true, Ordering::Relaxed);
        if !timing.reused {
            (timing.dns, timing.connect, timing.tls) = (i.dns, Some(i.connect), i.tls);
        }
        conn.remote_addr = Some(i.addr.to_string());
        conn.tls_version = i.tls_version.clone();
        conn.cipher = i.cipher.clone();
    }
    let reason = parts
        .extensions
        .get::<hyper::ext::ReasonPhrase>()
        .map(|r| String::from_utf8_lossy(r.as_bytes()).into_owned())
        .or_else(|| parts.status.canonical_reason().map(str::to_owned))
        .unwrap_or_default();
    sink(Event::Response { id, status: parts.status.as_u16(), reason, headers: copy_headers(&parts.headers), timing, conn });
}

/// Reports a response and streams it on to the client.
fn deliver(
    sink: EventSink,
    id: FlowId,
    start: Instant,
    res: Response<RespBody>,
    info: Option<ConnInfo>,
    options: &Options,
    rate: Option<u64>,
) -> Response<RespBody> {
    let (mut parts, body) = res.into_parts();
    report_head(&sink, id, start, &parts, info.as_ref());
    let live = is_live(&parts.headers);
    let progress = sink.clone();
    let events = sink.clone();
    let sse = parts.headers.get(CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
    let encoding = parts.headers.get("content-encoding").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let mut tee = Tee::new(body, options.max_body, move |body, end| {
        let total = start.elapsed();
        sink(match end {
            End::Complete(trailers) => Event::ResponseDone { id, body, trailers, total },
            // Leaving the screen closes the stream; nothing went wrong.
            End::Cancelled if sse => Event::StreamClosed { id, body, total },
            End::Cancelled => {
                Event::Failed { id, error: tl("The client closed the connection early").into(), body: Some(body), total }
            }
            End::Error(e) => Event::Failed { id, error: tr!("Response interrupted: {}", e), body: Some(body), total },
        });
    })
    .rate(rate);
    if live {
        tee = tee.progress(move |body| progress(Event::ResponseProgress { id, body }));
    }
    if sse && let Some(mut reader) = crate::sse::Reader::new(&encoding) {
        tee = tee.watch(move |data| {
            for e in reader.push(data) {
                let message = WsMessage {
                    seq: 0,
                    at: time::OffsetDateTime::now_utc(),
                    direction: WsDirection::Received,
                    opcode: 1,
                    data: e.data,
                    len: e.len,
                    name: e.name,
                    event_id: e.id,
                };
                events(Event::Ws { id, message });
            }
        });
    }
    for name in ["connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade"] {
        parts.headers.remove(name);
    }
    // With Alt-Svc a client would move to HTTP/3, which bypasses the proxy.
    parts.headers.remove("alt-svc");
    parts.version = Version::HTTP_11;
    parts.extensions.clear();
    Response::from_parts(parts, tee.boxed_unsync())
}

async fn relay_ws(sink: EventSink, id: FlowId, start: Instant, client: OnUpgrade, server: OnUpgrade) {
    let result = async {
        let (c, s) = tokio::try_join!(client, server).map_err(|e| e.to_string())?;
        let (mut cr, mut cw) = tokio::io::split(TokioIo::new(c));
        let (mut sr, mut sw) = tokio::io::split(TokioIo::new(s));
        tokio::select! {
            r = pump_ws(&mut cr, &mut sw, WsDirection::Sent, &sink, id) => r,
            r = pump_ws(&mut sr, &mut cw, WsDirection::Received, &sink, id) => r,
        }
        .map_err(|e| e.to_string())
    }
    .await;
    let total = start.elapsed();
    sink(match result {
        Ok(()) => Event::ResponseDone { id, body: Body::default(), trailers: vec![], total },
        Err(error) => Event::Failed { id, error, body: None, total },
    });
}

async fn pump_ws(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    direction: WsDirection,
    sink: &EventSink,
    id: FlowId,
) -> io::Result<()> {
    let mut reader = ws::WsReader::default();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match from.read(&mut buf).await {
            Ok(0) => return to.shutdown().await.or(Ok(())),
            Ok(n) => n,
            // Phones drop sockets without saying goodbye.
            Err(e) if matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset) => return Ok(()),
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n]).await?;
        to.flush().await?;
        reader.feed(&buf[..n], |m| {
            let message = WsMessage {
                seq: 0,
                name: String::new(),
                event_id: String::new(),
                at: time::OffsetDateTime::now_utc(),
                direction,
                opcode: m.opcode,
                data: m.data,
                len: m.len,
            };
            sink(Event::Ws { id, message });
        });
    }
}

// ---------------------------------------------------------------------------------------
// Helpers

fn copy_headers(map: &HeaderMap) -> Headers {
    map.iter().map(|(k, v)| (k.as_str().to_owned(), String::from_utf8_lossy(v.as_bytes()).into_owned())).collect()
}

fn version_label(v: Version) -> &'static str {
    match v {
        Version::HTTP_10 => "HTTP/1.0",
        Version::HTTP_2 => "HTTP/2",
        Version::HTTP_3 => "HTTP/3",
        _ => "HTTP/1.1",
    }
}

pub(crate) fn error_chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out: Vec<String> = vec![];
    let mut cur = Some(e);
    while let Some(e) = cur {
        let s = e.to_string();
        // Wrappers often repeat the inner message.
        if !out.last().is_some_and(|l| l.contains(&s)) {
            out.push(s);
        }
        cur = e.source();
    }
    out.join(": ")
}

/// Turns a transport error into something a developer can act on.
fn explain(e: &hyper_util::client::legacy::Error) -> String {
    let chain = error_chain(e);
    if chain.contains("invalid peer certificate") {
        let why = chain.rsplit("invalid peer certificate: ").next().unwrap_or(&chain);
        return tr!("The server's certificate is not trusted ({}). For a development server, turn on \"Accept untrusted server certificates\" in Settings", why);
    }
    for text in ["Could not find host {}", "Could not connect to {} ({})", "TLS handshake timed out", "TLS handshake"] {
        let start = tl(text).split("{}").next().unwrap_or(text);
        if let Some(at) = chain.find(start) {
            return chain[at..].to_owned();
        }
    }
    if chain.contains(tr!("{} did not answer within 10 s", "").trim()) {
        return chain.rsplit(": ").next().unwrap_or(&chain).to_owned();
    }
    chain
}

fn full(b: impl Into<Bytes>) -> RespBody {
    Full::new(b.into()).map_err(|e: Infallible| match e {}).boxed_unsync()
}

fn empty() -> RespBody {
    full(Bytes::new())
}

fn text(status: StatusCode, msg: &str) -> Response<RespBody> {
    let mut r = Response::new(full(msg.to_owned()));
    *r.status_mut() = status;
    r.headers_mut().insert(CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
    r
}

/// Setup page for phones, on the setup port or when the proxy address is opened directly.
fn builtin_page(shared: &Shared, source: &Source, path: &str, headers: &HeaderMap, secure: bool) -> Response<RespBody> {
    let agent = headers.get(USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let is_apple = ["iPhone", "iPad", "iPod"].iter().any(|w| agent.contains(w));
    let report = |step| {
        // A phone on USB is known by name; one on Wi-Fi only by its address.
        let name = match source.kind {
            SourceKind::Shared if is_apple => format!("iPhone ({})", source.name),
            SourceKind::Shared if agent.contains("Android") => format!("Android ({})", source.name),
            _ => source.name.to_string(),
        };
        (shared.sink)(Event::Phone(Phone { key: source.key.clone(), name: name.into(), step }));
    };
    let (mime, body): (&'static str, Bytes) = match path.split('?').next().unwrap_or("/") {
        "/" => {
            report(PhoneStep::Opened);
            let port = shared.lan_proxy.load(Ordering::Relaxed).to_string();
            ("text/html; charset=utf-8", if crate::i18n::lang() == crate::i18n::Lang::Vi { include_str!("cert_page_vi.html") } else { include_str!("cert_page.html") }.replace("{{PROXY_PORT}}", &port).into())
        }
        "/check" if secure => {
            // Reached over TLS, so the phone accepted our certificate.
            report(PhoneStep::Trusted);
            *shared.trust.lock() = Trust::default();
            ("text/plain", "ok".into())
        }
        "/ca.pem" => ("application/x-pem-file", shared.ca.pem().to_owned().into()),
        "/ca.crt" | "/ca.cer" => {
            report(PhoneStep::Downloaded);
            ("application/x-x509-ca-cert", Bytes::copy_from_slice(shared.ca.der()))
        }
        _ => return text(StatusCode::NOT_FOUND, "Not found"),
    };
    let mut r = Response::new(full(body));
    let h = r.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    // The page is plain HTTP and /check is HTTPS, which browsers treat as another origin.
    h.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    // iOS only offers to install the profile when it is not marked as a download.
    if path.starts_with("/ca.") && !is_apple {
        h.insert("content-disposition", HeaderValue::from_static("attachment; filename=\"tapline-ca.crt\""));
    }
    r
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanAddress {
    pub interface: String,
    pub ip: IpAddr,
}

/// IPv4 addresses other devices may reach, most likely one first.
pub fn lan_addresses() -> Vec<LanAddress> {
    let mut list: Vec<LanAddress> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => Some(LanAddress { interface: i.name, ip: ip.into() }),
            _ => None,
        })
        .collect();
    list.sort_by_key(|a| rank(&a.interface));
    list
}

/// VPNs and virtual machines also have addresses, but phones on Wi-Fi cannot reach them.
fn rank(interface: &str) -> u8 {
    const VIRTUAL: [&str; 9] = ["utun", "tun", "tap", "ppp", "bridge", "docker", "br-", "veth", "vmnet"];
    match interface {
        "en0" => 0,
        i if VIRTUAL.iter().any(|v| i.starts_with(v)) => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_browsers_do_for_themselves() {
        for h in ["beacons2.gvt2.com", "beacons.gcp.gvt2.com", "oauthaccountmanager.googleapis.com", "clients2.google.com", "redirector.gvt1.com"] {
            assert!(is_browser_service(h), "{h}");
        }
        for h in ["www.google.com", "accounts.google.com", "maps.googleapis.com", "firestore.googleapis.com", "api.example.vn", "fonts.gstatic.com", "gvt2.com.vn"] {
            assert!(!is_browser_service(h), "{h}");
        }
    }
}
