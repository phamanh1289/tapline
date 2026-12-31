//! Talks to the MCP server the way old and new clients do.

use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use tapline::api::send::Shared;
use tapline::api::{Environment, Pair};
use tapline::ca::CertAuthority;
use tapline::model::*;
use tapline::proxy::{Engine, Options};
use tapline::settings::McpSettings;
use tapline::store::Store;
use tapline::mcp;

struct Rig {
    port: u16,
    token: String,
    store: Arc<Mutex<Store>>,
    api: Shared,
    _server: mcp::Handle,
    _dir: tempfile::TempDir,
}

async fn rig(allow_changes: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let ca = Arc::new(CertAuthority::load_or_create(dir.path()).unwrap());
    let store = Arc::new(Mutex::new(Store::default()));
    let sink = store.clone();
    let engine = Engine::new(ca, Options::default(), tokio::runtime::Handle::current(), Arc::new(move |e| sink.lock().apply(e)));
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let token = mcp::token(dir.path()).unwrap();
    assert_eq!(token, mcp::token(dir.path()).unwrap());
    let api = Shared::default();
    let settings = McpSettings { on: true, port, allow_changes, ..Default::default() };
    let server = mcp::start(engine, store.clone(), api.clone(), settings, token.clone()).await.unwrap();
    let mut f = Flow::new(7, Source::new("a", "Pixel", SourceKind::Android), "POST", "https://a.dev/v1/login?token=SECRET0");
    f.req_headers = vec![("authorization".into(), "Bearer SECRET1".into())];
    f.res_headers = vec![("content-type".into(), "application/json".into())];
    f.res_body.raw = r#"{"access_token":"SECRET2","items":[{"id":1},{"id":2}]}"#.into();
    f.status = Some(401);
    f.state = FlowState::Done;
    store.lock().insert(f);
    Rig { port, token, store, api, _server: server, _dir: dir }
}

impl Rig {
    async fn post(&self, headers: &[&str], body: Value) -> (u16, Value) {
        let mut cmd = tokio::process::Command::new("curl");
        cmd.args(["-s", "--noproxy", "*", "-w", "\n%{http_code}", "-H", "Content-Type: application/json", "-d", &body.to_string()]);
        for h in headers {
            cmd.args(["-H", h]);
        }
        let out = cmd.arg(format!("http://127.0.0.1:{}/mcp", self.port)).output().await.unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let (body, code) = text.rsplit_once('\n').unwrap();
        (code.parse().unwrap(), serde_json::from_str(body).unwrap_or(Value::Null))
    }
    fn auth(&self) -> String {
        format!("Authorization: Bearer {}", self.token)
    }
    /// Calls a tool as a 2025 client would.
    async fn tool(&self, name: &str, args: Value) -> (bool, String) {
        let (_, r) = self.post(&[&self.auth(), "MCP-Protocol-Version: 2025-06-18"],
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})).await;
        let r = &r["result"];
        (r["isError"] == false, r["content"][0]["text"].as_str().unwrap_or("").to_owned())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn keeps_strangers_out() {
    let r = rig(false).await;
    let body = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    assert_eq!(r.post(&[], body.clone()).await.0, 401);
    assert_eq!(r.post(&["Authorization: Bearer nope"], body.clone()).await.0, 401);
    assert_eq!(r.post(&[&r.auth(), "Origin: http://evil.example"], body).await.0, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn older_clients() {
    let r = rig(false).await;
    let auth = r.auth();
    let (code, v) = r.post(&[&auth], json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})).await;
    assert_eq!((code, v["result"]["protocolVersion"].as_str()), (200, Some("2025-06-18")));
    assert!(v["result"].get("resultType").is_none());
    assert_eq!(r.post(&[&auth], json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await.0, 202);

    let (ok, list) = r.tool("list_requests", json!({"filter": "status:4xx"})).await;
    assert!(ok && list.contains("\"id\":7") && list.contains("\"matching\":1"), "{list}");
    let (_, detail) = r.tool("get_request", json!({"id": 7})).await;
    assert!(!format!("{list}{detail}").contains("SECRET"), "{detail}");
    let (_, part) = r.tool("get_request", json!({"id": 7, "json_path": "items[*].id"})).await;
    assert!(part.contains("[1,2]"), "{part}");
    assert!(!r.tool("get_request", json!({"id": 99})).await.0);
    let (_, p) = r.tool("find_problems", json!({})).await;
    assert!(p.contains("POST /v1/login fails"), "{p}");
    // Tools that change things stay unknown until allowed.
    assert_eq!(r.tool("add_rule", json!({"url": "x", "action": "block"})).await.1, "");
    assert_eq!(r.tool("remove_rule", json!({"id": "x"})).await.1, "");
}

#[tokio::test(flavor = "multi_thread")]
async fn adds_lists_and_removes_rules() {
    let r = rig(true).await;
    let rules = async || serde_json::from_str::<Value>(&r.tool("list_rules", json!({})).await.1).unwrap()["rules"].clone();
    assert_eq!(rules().await, json!([]));
    let add = async |url: &str| {
        let (ok, t) = r.tool("add_rule", json!({"url": url, "action": "mock", "value": {"access_token": "SECRET3"}})).await;
        assert!(ok, "{t}");
        serde_json::from_str::<Value>(&t).unwrap()["added"].as_str().unwrap().to_owned()
    };
    let (first, second) = (add("/v1/login").await, add("/v1/items").await);
    let list = rules().await;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["id"], &list[1]["url"]), (2, &json!(first), &json!("/v1/items")));
    assert!(!list.to_string().contains("SECRET"), "{list}");

    assert!(r.tool("remove_rule", json!({"id": first})).await.0);
    let list = rules().await;
    assert_eq!((list.as_array().unwrap().len(), &list[0]["id"]), (1, &json!(second)));
    // Removing it twice, or without an id, says so and touches nothing.
    assert!(!r.tool("remove_rule", json!({"id": first})).await.0);
    assert!(!r.tool("remove_rule", json!({})).await.0);
    assert_eq!(rules().await.as_array().unwrap().len(), 1);
    // The window gets the same changes, to save them.
    let mut saved = vec![];
    r.store.lock().rule_changes.iter().for_each(|c| c.apply(&mut saved));
    assert_eq!(saved.iter().map(|r| r.id()).collect::<Vec<_>>(), [second]);
}

/// Answers `{"n": 1, "token": "SECRET9"}` and counts what arrives.
async fn origin() -> (String, Arc<Mutex<Vec<String>>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}", listener.local_addr().unwrap());
    let heard = Arc::new(Mutex::new(vec![]));
    let log = heard.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            let mut buf = vec![0; 8192];
            let n = s.read(&mut buf).await.unwrap();
            log.lock().push(String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_owned());
            let body = r#"{"n": 1, "token": "SECRET9"}"#;
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        }
    });
    (host, heard)
}

#[tokio::test(flavor = "multi_thread")]
async fn works_with_the_api_client() {
    let r = rig(true).await;
    let (host, heard) = origin().await;
    let env = Environment { name: "Staging".into(), variables: vec![Pair::new("host", &host), Pair { secret: true, ..Pair::new("code", "SECRET8") }], ..Default::default() };
    r.api.lock().lib.add_environment(env);
    let save = async |args: Value| {
        let (ok, t) = r.tool("save_api_request", args).await;
        assert!(ok, "{t}");
        serde_json::from_str::<Value>(&t).unwrap()["saved"].as_u64().unwrap()
    };
    let get = save(json!({"collection": "App", "folder": "Items", "name": "Items", "url": "{{host}}/items?page=1", "auth": "none",
        "checks": [{"part": "status", "value": 200}, {"part": "json", "name": "n", "rule": "below", "value": 5}]})).await;
    let post = save(json!({"collection": "app", "folder": "Items", "method": "post", "url": "{{host}}/items", "body": {"a": 1}, "auth": "none"})).await;
    save(json!({"id": post, "name": "Create item"})).await;

    let (ok, t) = r.tool("run_api_requests", json!({"id": get})).await;
    let v: Value = serde_json::from_str(&t).unwrap();
    assert!(ok && v["failed"] == 0 && v["results"][0]["checks"][1]["ok"] == true, "{t}");
    let (_, t) = r.tool("run_api_requests", json!({"folder": "App / Items"})).await;
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!((v["failed"].as_u64(), v["results"].as_array().unwrap().len()), (Some(0), 2), "{t}");
    let (_, list) = r.tool("list_api_requests", json!({})).await;
    assert!(list.contains("Create item") && !format!("{t}{list}").contains("SECRET"), "{t}{list}");

    // Copying captured traffic leaves the token behind.
    let copy = save(json!({"from_request": 7})).await;
    let saved = serde_json::to_string(&r.api.lock().lib.request(copy)).unwrap();
    assert!(!saved.contains("SECRET") && saved.contains("https://a.dev/v1/login"), "{saved}");

    // On production only reading is allowed, and strange servers never.
    r.api.lock().lib.environments[0].production = true;
    heard.lock().clear();
    let (_, t) = r.tool("run_api_requests", json!({"folder": "App"})).await;
    assert!(t.contains("production"), "{t}");
    assert_eq!(*heard.lock(), ["GET /items?page=1 HTTP/1.1"]);
    r.api.lock().lib.environments[0].variables.push(Pair::new("other", "https://a.dev"));
    let (ok, t) = r.tool("send_again", json!({"id": 7})).await;
    assert!(!ok && t.contains("production"), "{t}");
    let elsewhere = save(json!({"url": "http://127.0.0.1:9/?c={{code}}"})).await;
    let (_, t) = r.tool("run_api_requests", json!({"id": elsewhere})).await;
    assert!(t.contains("not in an environment"), "{t}");

    assert!(r.tool("remove_api_request", json!({"id": post})).await.0);
    assert!(!r.tool("remove_api_request", json!({"id": post})).await.0);
    // The window replays the same changes on its own copy.
    let mut own = tapline::api::Library::default();
    let board = r.api.lock();
    board.pending.iter().for_each(|c| c.apply(&mut own));
    assert_eq!((own.collections.iter().map(|c| c.count()).sum::<usize>(), own.history.len()), (3, 4));
}

#[tokio::test(flavor = "multi_thread")]
async fn stateless_clients() {
    let r = rig(true).await;
    let auth = r.auth();
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}});
    let call = |method: &str, params: Value| {
        let mut p = params;
        p["_meta"] = meta.clone();
        json!({"jsonrpc": "2.0", "id": "x", "method": method, "params": p})
    };
    let v26 = "MCP-Protocol-Version: 2026-07-28";
    let (code, v) = r.post(&[&auth, v26, "Mcp-Method: server/discover"], call("server/discover", json!({}))).await;
    assert_eq!((code, v["result"]["resultType"].as_str(), v["result"]["supportedVersions"][0].as_str()), (200, Some("complete"), Some("2026-07-28")));
    let (_, v) = r.post(&[&auth, v26, "Mcp-Method: tools/list"], call("tools/list", json!({}))).await;
    assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 12);
    assert!(v["result"]["ttlMs"].is_number());

    let add = json!({"name": "add_rule", "arguments": {"url": "/v1/login", "action": "change_value", "json_path": "items[0].id", "value": 5}});
    let (_, v) = r.post(&[&auth, v26, "Mcp-Method: tools/call", "Mcp-Name: add_rule"], call("tools/call", add.clone())).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    assert_eq!(r.store.lock().rule_changes.len(), 1);

    let (code, v) = r.post(&[&auth, v26, "Mcp-Method: tools/call", "Mcp-Name: other"], call("tools/call", add)).await;
    assert_eq!((code, v["error"]["code"].as_i64()), (400, Some(-32020)));
    let (code, v) = r.post(&[&auth, "MCP-Protocol-Version: 2099-01-01"], json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    assert_eq!((code, v["error"]["code"].as_i64()), (400, Some(-32022)));
    let (code, _) = r.post(&[&auth, v26, "Mcp-Method: nope"], call("nope", json!({}))).await;
    assert_eq!(code, 404);
}
