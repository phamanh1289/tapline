//! Drives the real engine over real sockets: HTTPS interception, HTTP/2, WebSocket,
//! streaming, rules and the certificate-rejected path.

use bytes::Bytes;
use http_body_util::{BodyExt, Full, StreamBody, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper::{Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use parking_lot::Mutex;
use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;
use tapline::ca::CertAuthority;
use tapline::model::*;
use tapline::proxy::*;
use tapline::rules::{Action, Rule};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const LOCAL: std::net::IpAddr = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);

async fn app(req: Request<Incoming>) -> Result<Response<BoxBody<Bytes, Infallible>>, Infallible> {
    let version = format!("{:?}", req.version());
    let path = req.uri().path().to_owned();
    let host = req.headers().get("host").map(|h| h.to_str().unwrap().to_owned())
        .or(req.uri().authority().map(|a| a.to_string())).unwrap_or_default();
    let debug = req.headers().get("x-debug").map(|v| v.to_str().unwrap().to_owned());
    let hop = req.headers().contains_key("proxy-connection");
    let host_header = req.headers().contains_key("host");
    if path == "/prices" {
        // Never ends, like a price feed.
        let s = futures_util::stream::unfold(0, |i| async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let text = if i == 0 { ": hello\n\n".to_owned() } else { format!("event: price\nid: {i}\ndata: {{\"n\":{i}}}\n\n") };
            Some((Ok::<_, Infallible>(Frame::data(Bytes::from(text))), i + 1))
        });
        return Ok(Response::builder().header("content-type", "text/event-stream; charset=utf-8").body(BodyExt::boxed(StreamBody::new(s))).unwrap());
    }
    if path == "/sse" {
        let s = futures_util::stream::unfold(0, |i| async move {
            if i == 3 { return None; }
            tokio::time::sleep(Duration::from_millis(200)).await;
            Some((Ok::<_, Infallible>(Frame::data(Bytes::from(format!("data: {i}\n\n")))), i + 1))
        });
        return Ok(Response::builder().header("content-type", "text/event-stream").body(BodyExt::boxed(StreamBody::new(s))).unwrap());
    }
    let body = req.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::json!({
        "version": version, "path": path, "host": host, "echo": String::from_utf8_lossy(&body),
        "debug": debug, "hop": hop, "host_header": host_header,
    });
    let mut r = Response::builder().header("content-type", "application/json").header("alt-svc", "h3=\":443\"");
    if path == "/missing" { r = r.status(404); }
    Ok(r.body(Full::from(json.to_string()).boxed()).unwrap())
}

/// HTTPS origin with its own CA, offering h2 and http/1.1.
async fn https_origin(ca: &CertAuthority) -> u16 {
    let l = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let cfg = ca.server_config("localhost", true).unwrap();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = l.accept().await.unwrap();
            let acc = tokio_rustls::TlsAcceptor::from(cfg.clone());
            tokio::spawn(async move {
                let Ok(tls) = acc.accept(tcp).await else { return };
                let _ = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
                    .serve_connection(TokioIo::new(tls), hyper::service::service_fn(app)).await;
            });
        }
    });
    port
}

struct Rig {
    engine: Engine,
    listener: Listener,
    events: Arc<Mutex<Vec<Event>>>,
    ca_path: std::path::PathBuf,
    origin: u16,
    _dir: tempfile::TempDir,
}

async fn rig(options: Options, emulator: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let ca = Arc::new(CertAuthority::load_or_create(&dir.path().join("ca")).unwrap());
    let origin_ca = CertAuthority::load_or_create(&dir.path().join("origin")).unwrap();
    let origin = https_origin(&origin_ca).await;
    let events = Arc::new(Mutex::new(vec![]));
    let sink = events.clone();
    let ca_path = ca.pem_path().to_owned();
    let engine = Engine::new(ca, options, tokio::runtime::Handle::current(), Arc::new(move |e| sink.lock().push(e)));
    let source = Source::new("t", "Test", SourceKind::Android).emulator(emulator);
    let listener = engine.listen(source, LOCAL, 0).await.unwrap();
    Rig { engine, listener, events, ca_path, origin, _dir: dir }
}

fn trusting() -> Options {
    Options { accept_invalid_certs: true, ..Default::default() }
}

impl Rig {
    async fn curl(&self, args: &[&str]) -> (bool, String) {
        let out = tokio::process::Command::new("curl")
            .args(["-sS", "--max-time", "15", "--noproxy", "", "-x", &format!("http://127.0.0.1:{}", self.listener.port), "--cacert"])
            .arg(&self.ca_path).args(args)
            .env_remove("HTTPS_PROXY").env_remove("CURL_CA_BUNDLE").env_remove("SSL_CERT_FILE")
            .output().await.unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    }
    fn url(&self, path: &str) -> String {
        format!("https://localhost:{}{path}", self.origin)
    }
    /// Waits for an event, since the final one is sent when the body is dropped.
    async fn wait<T>(&self, f: impl Fn(&Event) -> Option<T>) -> T {
        for _ in 0..200 {
            if let Some(v) = self.events.lock().iter().find_map(&f) { return v; }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("event never came; got {:#?}", self.events.lock());
    }
    async fn done(&self) -> Body {
        self.wait(|e| if let Event::ResponseDone { body, .. } = e { Some(body.clone()) } else { None }).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn intercepts_https_over_h1_and_h2() {
    for (flag, expect) in [("--http1.1", "HTTP/1.1"), ("--http2", "HTTP/2")] {
        let r = rig(trusting(), false).await;
        let (ok, out) = r.curl(&[flag, "-d", "xin chào", "-H", "Proxy-Connection: x", &r.url("/v1/a?x=1")]).await;
        assert!(ok, "{out}");
        let json: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(json["echo"], "xin chào");
        assert_eq!(json["version"], "HTTP/2.0", "upstream negotiates h2 on its own");
        assert_eq!(json["host"], format!("localhost:{}", r.origin));
        assert_eq!(json["hop"], false);
        assert_eq!(json["host_header"], false, "Google resets HTTP/2 streams that carry Host next to :authority");
        let flow = r.wait(|e| if let Event::Started(f) = e { Some(f.clone()) } else { None }).await;
        assert_eq!((flow.method.as_str(), flow.path.as_str(), flow.query.as_deref()), ("POST", "/v1/a", Some("x=1")));
        assert_eq!(flow.conn.client_http, expect);
        let body = r.done().await;
        assert_eq!(body.raw, out.as_bytes());
        let req = r.wait(|e| if let Event::RequestBody { body, .. } = e { Some(body.clone()) } else { None }).await;
        assert_eq!(req.raw, "xin chào".as_bytes());
        let (t, c) = r.wait(|e| if let Event::Response { timing, conn, .. } = e { Some((*timing, conn.clone())) } else { None }).await;
        assert!(t.connect.is_some() && t.tls.is_some() && !t.reused);
        assert_eq!(c.tls_version.as_deref(), Some("TLS 1.3"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reports_untrusted_client_then_bypasses() {
    let r = rig(trusting(), false).await;
    let bad = r._dir.path().join("origin/tapline-ca.pem");
    let bad = bad.to_str().unwrap().to_owned();
    // This client trusts the origin but not Tapline, like a phone without the certificate.
    // It normally says why it hangs up. When the reason is lost on the way, a few tries tell the same.
    let rejected = || r.events.lock().iter().any(|e| matches!(e, Event::CertRejected { .. }));
    for _ in 0..4 {
        assert!(!r.curl(&["--cacert", &bad, &r.url("/")]).await.0);
        tokio::time::sleep(Duration::from_millis(100)).await;
        if rejected() {
            break;
        }
    }
    assert!(rejected(), "{:#?}", r.events.lock());
    let (ok, out) = r.curl(&["--cacert", &bad, &r.url("/again")]).await;
    assert!(ok, "the app keeps working through a plain tunnel: {out}");
    r.wait(|e| match e {
        Event::Started(f) if f.state == FlowState::Tunnel(TunnelReason::AutoBypass) => Some(()),
        _ => None,
    }).await;
    r.engine.reset_bypass();
    assert!(!r.curl(&["--cacert", &bad, &r.url("/")]).await.0, "decryption is attempted again");
}

#[tokio::test(flavor = "multi_thread")]
async fn untrusted_server_is_explained() {
    let r = rig(Options::default(), false).await;
    let (_, out) = r.curl(&[&r.url("/")]).await;
    assert!(out.contains("Accept untrusted server certificates"), "{out}");
    let (_, out) = r.curl(&["http://no-such-host.invalid/"]).await;
    assert!(out.contains("Could not find host no-such-host.invalid"), "{out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn emulator_reaches_the_host_machine() {
    let r = rig(trusting(), true).await;
    let (ok, out) = r.curl(&[&format!("https://10.0.2.2:{}/x", r.origin)]).await;
    assert!(ok, "{out}");
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(json["path"], "/x");
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_events_and_takes_leaving_for_normal() {
    // An Android emulator, as an app would use it.
    let r = rig(trusting(), true).await;
    let (_, heard) = r.curl(&["-N", "-m", "0.8", &r.url("/prices")]).await;
    assert!(heard.contains("id: 3"), "the app gets every event at once: {heard}");
    r.wait(|e| matches!(e, Event::StreamClosed { .. }).then_some(())).await;
    let mut store = tapline::store::Store::default();
    r.events.lock().drain(..).for_each(|e| store.apply(e));
    let f = store.flows().next().unwrap().clone();
    assert!(f.closed_by_app && f.state == FlowState::Done && !f.is_error() && f.is_sse(), "{:?}", f.state);
    let first = &f.ws[0];
    assert_eq!((first.seq, first.name.as_str(), first.event_id.as_str(), &first.data[..]), (0, "price", "1", &b"{\"n\":1}"[..]));
    assert!(f.ws.len() >= 3 && f.ws_seen == f.ws.len() as u64);
}

/// A folder run waits for each answer, and a price feed never finishes by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_run_stops_listening_to_a_stream() {
    let r = rig(trusting(), true).await;
    let spec = RequestSpec { method: "GET".into(), url: r.url("/prices"), ..Default::default() };
    let mut call = tapline::api::send::Call::start(&r.engine, spec).unwrap();
    call.listen = Some(Duration::from_millis(500));
    let store = Mutex::new(tapline::store::Store::default());
    for _ in 0..200 {
        r.events.lock().drain(..).for_each(|e| store.lock().apply(e));
        if let (Some(f), true) = call.poll(&r.engine, &store, true) {
            assert!(f.closed_by_app && !f.is_error() && f.ws.len() > 2);
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("still listening");
}

#[tokio::test(flavor = "multi_thread")]
async fn plays_back_without_the_server() {
    let r = rig(trusting(), true).await;
    let (code, first) = r.curl(&["-d", "hello", &r.url("/v1/echo?b=2&a=1")]).await;
    assert!(code);
    r.wait(|e| matches!(e, Event::ResponseDone { .. }).then_some(())).await;
    let mut store = tapline::store::Store::default();
    r.events.lock().drain(..).for_each(|e| store.apply(e));
    let playback = Arc::new(tapline::playback::Playback::new(store.flows(), true));
    assert_eq!(playback.count, 1);
    // The server is not trusted any more, so an answer can only come from the recording.
    r.engine.set_options(Options { playback: Some(playback.clone()), accept_invalid_certs: false, ..Options::default() });
    let (_, again) = r.curl(&["-d", "hello", &r.url("/v1/echo?a=1&b=2")]).await;
    assert_eq!(again, first);
    let rule = r.wait(|e| match e { Event::Started(f) => Some(f.rule.clone()), _ => None }).await;
    assert_eq!(rule.as_deref(), Some("Played back"));
    let (_, other) = r.curl(&[&r.url("/v1/unknown")]).await;
    assert!(other.contains("Not in the recording"), "{other}");
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_breaks_the_connection() {
    let r = rig(Options { throttle: tapline::proxy::Throttle::Offline, ..trusting() }, true).await;
    for http in ["--http1.1", "--http2"] {
        let (code, out) = r.curl(&[http, &r.url("/x")]).await;
        // An app must see a broken connection, not a status code of ours.
        assert!(!code && out.starts_with("curl: ("), "{http}: {out}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_without_buffering() {
    let r = rig(trusting(), false).await;
    let url = r.url("/sse");
    let args = ["-N", url.as_str()];
    let (res, _) = tokio::join!(r.curl(&args), async {
        r.wait(|e| matches!(e, Event::ResponseProgress { .. }).then_some(())).await;
        assert!(!r.events.lock().iter().any(|e| matches!(e, Event::ResponseDone { .. })));
    });
    assert_eq!(res.1, "data: 0\n\ndata: 1\n\ndata: 2\n\n");
    assert_eq!(r.done().await.wire_len, 27);
}

#[tokio::test(flavor = "multi_thread")]
async fn applies_rules_and_limits() {
    let rule = |pattern: &str, action| Rule { name: pattern.into(), pattern: pattern.into(), action, ..Default::default() };
    let origin2 = {
        let l = TcpListener::bind((LOCAL, 0)).await.unwrap();
        let p = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (tcp, _) = l.accept().await.unwrap();
                tokio::spawn(hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(tcp), hyper::service::service_fn(app)));
            }
        });
        p
    };
    let r = rig(Options {
        max_body: 10,
        rules: vec![
            rule("/mock", Action::Mock { status: 418, headers: "X-A: 1".into(), body: "tea".into() }),
            rule("/block", Action::Block),
            rule("/slow", Action::Delay { ms: 400 }),
            rule("/local", Action::Redirect { target: format!("http://localhost:{origin2}") }),
            rule("/", Action::SetHeader { name: "X-Debug".into(), value: "on".into() }),
        ],
        ..trusting()
    }, false).await;
    let (_, out) = r.curl(&["-i", "-d", "payload", &r.url("/mock")]).await;
    assert!(out.contains("418") && out.contains("x-a: 1") && out.ends_with("tea"), "{out}");
    assert!(r.curl(&["-i", &r.url("/block")]).await.1.contains("403"));
    let t = std::time::Instant::now();
    r.curl(&[&r.url("/slow")]).await;
    assert!(t.elapsed() >= Duration::from_millis(400));
    let (_, out) = r.curl(&[&r.url("/local/x")]).await;
    let json: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((json["host"].as_str().unwrap(), json["debug"].as_str()), (format!("localhost:{origin2}").as_str(), Some("on")));
    // The client gets everything; only the stored copy is cut.
    let cut = r.wait(|e| match e { Event::ResponseDone { body, .. } if body.truncated => Some(body.clone()), _ => None }).await;
    assert_eq!(cut.raw.len(), 10);
    assert!(cut.wire_len > 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn records_websocket_messages() {
    // Raw origin: accepts the upgrade, then echoes one unmasked text frame.
    let l = TcpListener::bind((LOCAL, 0)).await.unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let seen2 = seen.clone();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut buf = vec![0; 4096];
        let n = s.read(&mut buf).await.unwrap();
        *seen2.lock() = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n").await.unwrap();
        let _ = s.read(&mut buf).await.unwrap();
        s.write_all(b"\x81\x04pong").await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    });
    let r = rig(trusting(), false).await;
    let mut c = TcpStream::connect((LOCAL, r.listener.port)).await.unwrap();
    c.write_all(format!("CONNECT 127.0.0.1:{port} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").as_bytes()).await.unwrap();
    let mut buf = vec![0; 4096];
    let n = c.read(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"HTTP/1.1 200"));
    c.write_all(format!("GET /live HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: a\r\nSec-WebSocket-Extensions: permessage-deflate\r\n\r\n").as_bytes()).await.unwrap();
    let n = c.read(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&buf[..n]));
    c.write_all(b"\x81\x84\x00\x00\x00\x00ping").await.unwrap();
    let n = c.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..n], b"\x81\x04pong");
    r.done().await;
    let msgs: Vec<_> = r.events.lock().iter().filter_map(|e| match e {
        Event::Ws { message: m, .. } => Some((m.direction, String::from_utf8(m.data.to_vec()).unwrap())),
        _ => None,
    }).collect();
    assert_eq!(msgs, vec![(WsDirection::Sent, "ping".into()), (WsDirection::Received, "pong".into())]);
    assert!(seen.lock().contains("upgrade: websocket") && !seen.lock().contains("permessage-deflate"));
    let url = r.wait(|e| if let Event::Started(f) = e { Some(f.url.clone()) } else { None }).await;
    assert!(url.starts_with("ws://"));
}

#[tokio::test(flavor = "multi_thread")]
async fn composer_and_certificate_page() {
    let r = rig(trusting(), false).await;
    r.engine.send(RequestSpec {
        method: "PUT".into(), url: r.url("/compose"),
        headers: vec![("X-Debug".into(), "yes".into())], body: Bytes::from_static(b"hi"),
    }).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&r.done().await.raw).unwrap();
    assert_eq!((body["echo"].as_str(), body["debug"].as_str()), (Some("hi"), Some("yes")));
    assert!(r.engine.send(RequestSpec { method: "GET".into(), url: "ftp://x".into(), ..Default::default() }).is_err());
    let (_, page) = r.curl(&["http://tapline.cert/"]).await;
    assert!(page.contains("Download certificate"));
    let (_, pem) = r.curl(&["http://tapline.cert/ca.pem"]).await;
    assert_eq!(pem, r.engine.ca().pem());
}

#[tokio::test(flavor = "multi_thread")]
async fn phone_setup_reports_each_step() {
    let r = rig(trusting(), false).await;
    let setup = r.engine.listen_setup(0).await.unwrap();
    let base = format!("127.0.0.1:{}", setup.port);
    let get = async |extra: &[&str], url: String| {
        let out = tokio::process::Command::new("curl").args(["-sS", "-i", "--max-time", "5", "--noproxy", "*", "-A", "Mozilla/5.0 (Linux; Android 16; K)"])
            .args(extra).arg(url).output().await.unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let step = |s: PhoneStep| r.events.lock().iter().any(|e| matches!(e, Event::Phone(p) if p.step == s));

    r.engine.set_lan_proxy(Some(9090));
    let page = get(&[], format!("http://{base}/")).await;
    assert!(page.contains("Download certificate") && page.contains("<code>9090</code>"), "{page}");
    assert!(step(PhoneStep::Opened) && !step(PhoneStep::Downloaded));
    assert!(get(&["--output", "-"], format!("http://{base}/ca.crt")).await.contains("tapline-ca.crt"));
    assert!(step(PhoneStep::Downloaded));

    // Plain HTTP and a phone without the certificate must not count as trusted.
    assert!(get(&[], format!("http://{base}/check")).await.contains("404"));
    get(&[], format!("https://{base}/check")).await;
    assert!(!step(PhoneStep::Trusted));
    let ca = r.ca_path.to_str().unwrap();
    let ok = get(&["--cacert", ca], format!("https://{base}/check")).await;
    assert!(ok.contains("200 OK") && ok.contains("access-control-allow-origin: *"), "{ok}");
    assert!(step(PhoneStep::Trusted));

    // Same check through the proxy port itself, as a phone on USB does.
    let usb = format!("https://127.0.0.1:{}/check", r.listener.port);
    assert!(get(&["--cacert", ca], usb).await.contains("200 OK"));

    // The setup port is not an open proxy.
    let refused = get(&["--noproxy", "", "-x", &format!("http://{base}")], "http://example.com/".into()).await;
    assert!(refused.contains("403"), "{refused}");
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_json_and_pauses() {
    let rule = |pattern: &str, action| Rule { name: pattern.into(), pattern: pattern.into(), action, ..Default::default() };
    let edit = |path: &str, value: &str| Action::EditJson { path: path.into(), value: value.into() };
    let r = Arc::new(rig(Options {
        no_cache: true,
        rules: vec![
            rule("/", edit("host", "\"changed\"")),
            rule("/", edit("extra", "7")),
            rule("/hold", Action::Pause { request: true, response: true }),
        ],
        ..trusting()
    }, false).await);
    let (ok, out) = r.curl(&["-i", &r.url("/plain")]).await;
    assert!(ok && out.contains("\"host\":\"changed\"") && out.contains("\"extra\":7"), "{out}");

    let r2 = r.clone();
    let call = tokio::spawn(async move { r2.curl(&["-i", "-d", "original", &r2.url("/hold")]).await });
    let paused = |response: bool| {
        let r = r.clone();
        async move { r.wait(|e| match e { Event::Paused(p) if p.status.is_some() == response => Some((**p).clone()), _ => None }).await }
    };
    let mut p = paused(false).await;
    assert_eq!((&p.body[..], p.method.as_str()), (&b"original"[..], "POST"));
    p.body = "edited".into();
    p.url = r.url("/elsewhere");
    assert!(r.engine.resolve(p.id, Decision::Continue(p.clone())));
    let mut p = paused(true).await;
    let json: serde_json::Value = serde_json::from_slice(&p.body).unwrap();
    assert_eq!((json["echo"].as_str(), json["path"].as_str(), json["host"].as_str()), (Some("edited"), Some("/elsewhere"), Some("changed")));
    p.status = Some(503);
    p.body = "down".into();
    assert!(r.engine.resolve(p.id, Decision::Continue(p.clone())));
    let (_, out) = call.await.unwrap();
    assert!(out.contains("503") && out.ends_with("down"), "{out}");
    assert!(!r.engine.resolve(p.id, Decision::Abort), "nothing is waiting any more");

    // An app that times out must not leave a ghost behind.
    r.events.lock().clear();
    let url = r.url("/hold");
    let (ok, _) = r.curl(&["--max-time", "1", &url]).await;
    assert!(!ok);
    r.wait(|e| matches!(e, Event::Unpaused(_)).then_some(())).await;
}

/// A client like OkHttp with CertificatePinner: the handshake succeeds, then it hangs up.
async fn handshake_then_hang_up(r: &Rig) {
    use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(&r.ca_path).unwrap()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap()
        .with_root_certificates(roots).with_no_client_auth();
    let mut tcp = TcpStream::connect((LOCAL, r.listener.port)).await.unwrap();
    tcp.write_all(format!("CONNECT localhost:{} HTTP/1.1\r\nHost: localhost\r\n\r\n", r.origin).as_bytes()).await.unwrap();
    let mut buf = [0; 1024];
    let n = tcp.read(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"HTTP/1.1 200"));
    let tls = tokio_rustls::TlsConnector::from(Arc::new(cfg)).connect(ServerName::try_from("localhost").unwrap(), tcp).await.unwrap();
    drop(tls);
    tokio::time::sleep(Duration::from_millis(100)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pinned_apps_get_their_network_back() {
    let r = rig(trusting(), false).await;
    handshake_then_hang_up(&r).await;
    handshake_then_hang_up(&r).await;
    r.wait(|e| matches!(e, Event::CertRejected { .. }).then_some(())).await;
    let origin_ca = r._dir.path().join("origin/tapline-ca.pem");
    let (ok, out) = r.curl(&["--cacert", origin_ca.to_str().unwrap(), &r.url("/works")]).await;
    assert!(ok, "the real server certificate is seen again: {out}");
}

#[tokio::test(flavor = "multi_thread")]
async fn spare_connections_do_not_lock_a_working_host() {
    let r = rig(trusting(), false).await;
    assert!(r.curl(&[&r.url("/first")]).await.0);
    for _ in 0..4 {
        handshake_then_hang_up(&r).await;
    }
    assert!(r.curl(&[&r.url("/second")]).await.0, "still decrypted");
    assert!(!r.events.lock().iter().any(|e| matches!(e, Event::CertRejected { .. })));
}
