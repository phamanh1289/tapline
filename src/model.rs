//! Plain data captured from the wire. Everything here is cheap to clone:
//! bodies are reference counted [`Bytes`].

use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

pub type FlowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum SourceKind {
    Android,
    IosSimulator,
    Browser,
    /// Anything that points at the shared proxy port: system proxy, LAN devices, terminals.
    Shared,
    /// Requests sent from Tapline itself.
    Composer,
    Imported,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Source {
    pub key: Arc<str>,
    pub name: Arc<str>,
    pub kind: SourceKind,
    /// Android emulators reach the host through 10.0.2.2, which must be mapped back.
    pub is_emulator: bool,
    /// Another app than the chosen ones: passed on untouched and never shown.
    pub hidden: bool,
    /// The app on the device, known while only chosen apps are inspected.
    pub app: Option<Arc<str>>,
}

impl Source {
    pub fn new(key: &str, name: &str, kind: SourceKind) -> Self {
        Self { key: key.into(), name: name.into(), kind, is_emulator: false, hidden: false, app: None }
    }
    /// The device, and the app when it is known.
    pub fn label(&self) -> Arc<str> {
        self.app.as_ref().map_or_else(|| self.name.clone(), |a| format!("{}, {a}", self.name).into())
    }
    pub fn emulator(mut self, yes: bool) -> Self {
        self.is_emulator = yes;
        self
    }
}

pub type Headers = Vec<(String, String)>;

/// Case-insensitive lookup of the first header with this name.
pub fn header<'a>(headers: &'a Headers, name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

#[derive(Clone, Debug, Default)]
pub struct Body {
    /// Bytes exactly as sent on the wire (possibly compressed), up to the capture limit.
    pub raw: Bytes,
    /// Size on the wire, even when the stored copy was cut or evicted.
    pub wire_len: u64,
    pub truncated: bool,
    pub evicted: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timing {
    pub dns: Option<Duration>,
    pub connect: Option<Duration>,
    pub tls: Option<Duration>,
    /// From request start until response headers.
    pub ttfb: Option<Duration>,
    pub total: Option<Duration>,
    pub reused: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ConnDetails {
    pub remote_addr: Option<String>,
    pub tls_version: Option<String>,
    pub cipher: Option<String>,
    pub client_http: String,
    pub server_http: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum FlowState {
    Pending,
    /// Response headers arrived, body still streaming.
    Streaming,
    Done,
    Failed(String),
    /// Encrypted tunnel relayed without decryption.
    Tunnel(TunnelReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelReason {
    /// Host is on the "do not decrypt" list.
    Excluded,
    /// The client refused our certificate a moment ago, so the host is passed through.
    AutoBypass,
    /// Traffic inside CONNECT was neither TLS nor HTTP.
    NotHttp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WsDirection {
    Sent,
    Received,
}

#[derive(Clone, Debug)]
/// A WebSocket message, or an event of a server-sent stream.
pub struct WsMessage {
    /// Counts from 0 within its flow, also when older ones are dropped.
    pub seq: u64,
    pub at: OffsetDateTime,
    pub direction: WsDirection,
    pub opcode: u8,
    pub data: Bytes,
    pub len: u64,
    /// Name and id of an event.
    pub name: String,
    pub event_id: String,
}

impl WsMessage {
    pub fn is_text(&self) -> bool {
        self.opcode == 1
    }
    pub fn kind(&self) -> &'static str {
        match self.opcode {
            1 => "Text",
            2 => "Binary",
            8 => "Close",
            9 => "Ping",
            10 => "Pong",
            _ => "Frame",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Flow {
    pub id: FlowId,
    pub started: OffsetDateTime,
    pub source: Source,
    pub method: String,
    pub url: String,
    pub scheme: String,
    pub host: String,
    pub port: u16,
    /// Path without the query string.
    pub path: String,
    pub query: Option<String>,
    pub req_headers: Headers,
    pub req_body: Body,
    pub status: Option<u16>,
    pub reason: String,
    pub res_headers: Headers,
    pub res_body: Body,
    pub res_trailers: Headers,
    pub timing: Timing,
    pub conn: ConnDetails,
    pub state: FlowState,
    pub ws: Vec<WsMessage>,
    /// How many messages there were, including those dropped since.
    pub ws_seen: u64,
    pub is_ws: bool,
    /// The app ended a stream, which is how streams usually end.
    pub closed_by_app: bool,
    /// Name of the rule that touched this flow, if any.
    pub rule: Option<String>,
    pub pinned: bool,
    /// Checks of the user that the response did not pass.
    pub broken: Vec<String>,
    /// GraphQL operation name, detected from the request body.
    pub operation: Option<String>,
    /// Bumped on every change so views can cache derived data.
    pub rev: u32,
}

impl Flow {
    pub fn new(id: FlowId, source: Source, method: &str, url: &str) -> Self {
        let parts = split_url(url);
        Self {
            id,
            started: OffsetDateTime::now_utc(),
            source,
            method: method.to_owned(),
            url: url.to_owned(),
            scheme: parts.scheme,
            host: parts.host,
            port: parts.port,
            path: parts.path,
            query: parts.query,
            req_headers: vec![],
            req_body: Body::default(),
            status: None,
            reason: String::new(),
            res_headers: vec![],
            res_body: Body::default(),
            res_trailers: vec![],
            timing: Timing::default(),
            conn: ConnDetails::default(),
            state: FlowState::Pending,
            ws: vec![],
            ws_seen: 0,
            is_ws: false,
            closed_by_app: false,
            rule: None,
            pinned: false,
            broken: vec![],
            operation: None,
            rev: 0,
        }
    }

    pub fn res_type(&self) -> ContentKind {
        if self.is_ws {
            return ContentKind::WebSocket;
        }
        match header(&self.res_headers, "content-type") {
            Some(ct) => ContentKind::from_mime(ct),
            None if self.res_body.wire_len > 0 => ContentKind::Other,
            None => ContentKind::None,
        }
    }

    pub fn is_sse(&self) -> bool {
        self.res_type() == ContentKind::EventStream
    }
    /// Stays open for as long as the app likes, so its duration says nothing.
    pub fn is_stream(&self) -> bool {
        self.is_ws || self.is_sse()
    }

    pub fn stored_bytes(&self) -> usize {
        self.req_body.raw.len()
            + self.res_body.raw.len()
            + self.ws.iter().map(|m| m.data.len()).sum::<usize>()
    }

    pub fn is_error(&self) -> bool {
        matches!(self.state, FlowState::Failed(_)) || self.status.is_some_and(|s| s >= 400) || !self.broken.is_empty()
    }
}

pub struct UrlParts {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub query: Option<String>,
}

pub fn split_url(url: &str) -> UrlParts {
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    let cut = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(cut);
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let default_port = if matches!(scheme, "https" | "wss") { 443 } else { 80 };
    let (host, port) = split_host_port(authority, default_port);
    let tail = tail.split('#').next().unwrap_or("");
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, Some(q.to_owned())),
        None => (tail, None),
    };
    UrlParts {
        scheme: scheme.to_owned(),
        host,
        port,
        path: if path.is_empty() { "/".into() } else { path.to_owned() },
        query,
    }
}

/// Splits `host:port`, understanding `[::1]:443`.
pub fn split_host_port(authority: &str, default_port: u16) -> (String, u16) {
    if let Some(v6) = authority.strip_prefix('[')
        && let Some((host, rest)) = v6.split_once(']')
    {
        let port = rest.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default_port);
        return (host.to_owned(), port);
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h.to_owned(), p.parse().unwrap_or(default_port)),
        _ => (authority.to_owned(), default_port),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentKind {
    Json,
    Html,
    Css,
    Script,
    Image,
    Font,
    Media,
    Xml,
    Text,
    Form,
    EventStream,
    Protobuf,
    WebSocket,
    Other,
    None,
}

impl ContentKind {
    pub fn from_mime(mime: &str) -> Self {
        let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        match m.as_str() {
            "" => Self::None,
            "text/html" | "application/xhtml+xml" => Self::Html,
            "text/css" => Self::Css,
            "text/event-stream" => Self::EventStream,
            "application/x-www-form-urlencoded" | "multipart/form-data" => Self::Form,
            "application/x-ndjson" => Self::Text,
            _ if m.contains("json") => Self::Json,
            _ if m.contains("javascript") || m.contains("ecmascript") || m == "application/wasm" => Self::Script,
            _ if m.starts_with("image/") => Self::Image,
            _ if m.starts_with("font/") || m.contains("font") => Self::Font,
            _ if m.starts_with("video/") || m.starts_with("audio/") || m.contains("mpegurl") => Self::Media,
            _ if m.contains("protobuf") || m.starts_with("application/grpc") => Self::Protobuf,
            _ if m.contains("xml") => Self::Xml,
            _ if m.starts_with("text/") => Self::Text,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Html => "html",
            Self::Css => "css",
            Self::Script => "script",
            Self::Image => "image",
            Self::Font => "font",
            Self::Media => "media",
            Self::Xml => "xml",
            Self::Text => "text",
            Self::Form => "form",
            Self::EventStream => "stream",
            Self::Protobuf => "protobuf",
            Self::WebSocket => "websocket",
            Self::Other => "binary",
            Self::None => "",
        }
    }
}

/// Everything the capture engine tells the UI.
#[derive(Debug)]
pub enum Event {
    Started(Box<Flow>),
    RequestBody { id: FlowId, body: Body },
    Response {
        id: FlowId,
        status: u16,
        reason: String,
        headers: Headers,
        timing: Timing,
        conn: ConnDetails,
    },
    /// Partial body of a long-lived stream (server-sent events).
    ResponseProgress { id: FlowId, body: Body },
    ResponseDone { id: FlowId, body: Body, trailers: Headers, total: Duration },
    Failed { id: FlowId, error: String, body: Option<Body>, total: Duration },
    Ws { id: FlowId, message: WsMessage },
    /// The app closed a stream of events.
    StreamClosed { id: FlowId, body: Body, total: Duration },
    /// A client refused the Tapline certificate for this host.
    CertRejected { source: Source, host: String },
    Notice(Notice),
    Phone(Phone),
    /// The request was changed on its way out.
    RequestEdited { id: FlowId, method: String, url: String, headers: Headers },
    Paused(Box<Paused>),
    /// The app gave up, or the user decided.
    Unpaused(FlowId),
    /// An AI assistant added or removed a rule.
    RuleChanged(crate::rules::RuleChange),
    /// PNG taken from a device.
    Screenshot(Bytes),
    /// Small JPEG for a step of the test session.
    StepPicture { step: u64, jpeg: Bytes },
    Crash(Box<crate::crash::Crash>),
    /// A screen recording, copied to this computer.
    Recording(std::path::PathBuf),
}

/// A request or response waiting for the user. Bodies are already decompressed.
#[derive(Clone, Debug, PartialEq)]
pub struct Paused {
    pub id: FlowId,
    /// `None` while the request has not been sent yet.
    pub status: Option<u16>,
    pub method: String,
    pub url: String,
    pub headers: Headers,
    pub body: Bytes,
}

/// How far a phone got with installing the certificate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PhoneStep {
    Opened,
    Downloaded,
    Trusted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phone {
    pub key: Arc<str>,
    pub name: Arc<str>,
    pub step: PhoneStep,
}

#[derive(Clone, Debug)]
pub struct Notice {
    pub error: bool,
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        let u = split_url("https://api.example.vn:8443/v1/items?a=1&b=2#x");
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("api.example.vn", 8443, "/v1/items"));
        assert_eq!(u.query.as_deref(), Some("a=1&b=2"));
        let u = split_url("http://[::1]:3000");
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("::1", 3000, "/"));
        let u = split_url("https://x.dev?q=1");
        assert_eq!((u.host.as_str(), u.port, u.path.as_str()), ("x.dev", 443, "/"));
    }

    #[test]
    fn classifies_mime() {
        assert_eq!(ContentKind::from_mime("application/problem+json; charset=utf-8"), ContentKind::Json);
        assert_eq!(ContentKind::from_mime("image/svg+xml"), ContentKind::Image);
        assert_eq!(ContentKind::from_mime("application/grpc+proto"), ContentKind::Protobuf);
    }
}
