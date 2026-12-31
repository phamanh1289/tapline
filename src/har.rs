//! HAR 1.2 import and export, readable by Chrome DevTools, Charles and Proxyman.

use crate::i18n::{tl, tr};
use crate::body::{decode, looks_like_text, parse_pairs};
use crate::model::*;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub fn export(flows: &[Arc<Flow>]) -> Value {
    let entries: Vec<Value> = flows
        .iter()
        .filter(|f| f.method != "CONNECT")
        .map(|f| entry(f))
        .collect();
    json!({"log": {
        "version": "1.2",
        "creator": {"name": "Tapline", "version": env!("CARGO_PKG_VERSION")},
        "entries": entries,
    }})
}

fn pairs(list: &[(String, String)]) -> Vec<Value> {
    list.iter().map(|(k, v)| json!({"name": k, "value": v})).collect()
}

fn ms(d: Option<Duration>) -> f64 {
    d.map_or(-1.0, |d| d.as_secs_f64() * 1e3)
}

fn entry(f: &Flow) -> Value {
    let req = decode(&f.req_body, &f.req_headers).data;
    let res = decode(&f.res_body, &f.res_headers).data;
    let mut content = json!({
        "size": res.len(),
        "mimeType": header(&f.res_headers, "content-type").unwrap_or(""),
    });
    if !res.is_empty() {
        match String::from_utf8(res) {
            Ok(text) if looks_like_text(text.as_bytes()) => content["text"] = text.into(),
            other => {
                let bytes = other.map(String::into_bytes).unwrap_or_else(|e| e.into_bytes());
                content["text"] = B64.encode(bytes).into();
                content["encoding"] = "base64".into();
            }
        }
    }
    let t = &f.timing;
    let setup = [t.dns, t.connect, t.tls].iter().flatten().sum::<Duration>();
    let ttfb = t.ttfb.unwrap_or_default();
    let mut request = json!({
        "method": f.method, "url": f.url, "httpVersion": f.conn.client_http,
        "headers": pairs(&f.req_headers), "cookies": [],
        "queryString": pairs(&f.query.as_deref().map(parse_pairs).unwrap_or_default()),
        "headersSize": -1, "bodySize": f.req_body.wire_len,
    });
    if !req.is_empty() {
        request["postData"] = json!({
            "mimeType": header(&f.req_headers, "content-type").unwrap_or(""),
            "text": String::from_utf8_lossy(&req),
        });
    }
    let mut e = json!({
        "startedDateTime": f.started.format(&Rfc3339).unwrap_or_default(),
        "time": t.total.unwrap_or_default().as_secs_f64() * 1e3,
        "request": request,
        "response": {
            "status": f.status.unwrap_or(0), "statusText": f.reason, "httpVersion": f.conn.server_http,
            "headers": pairs(&f.res_headers), "cookies": [], "content": content,
            "redirectURL": header(&f.res_headers, "location").unwrap_or(""),
            "headersSize": -1, "bodySize": f.res_body.wire_len,
        },
        "cache": {},
        "timings": {
            "blocked": -1, "dns": ms(t.dns),
            // HAR counts TLS inside connect.
            "connect": t.connect.map_or(-1.0, |c| ms(Some(c + t.tls.unwrap_or_default()))),
            "ssl": ms(t.tls), "send": 0,
            "wait": ms(Some(ttfb.saturating_sub(setup))),
            "receive": ms(Some(t.total.unwrap_or_default().saturating_sub(ttfb))),
        },
        "comment": f.source.name.as_ref(),
    });
    if let Some(addr) = f.conn.remote_addr.as_deref() {
        e["serverIPAddress"] = split_host_port(addr, 0).0.into();
    }
    if !f.ws.is_empty() {
        // Chrome's extension field for WebSocket frames.
        e["_webSocketMessages"] = f.ws.iter().map(|m| json!({
            "type": if m.direction == WsDirection::Sent { "send" } else { "receive" },
            "time": m.at.unix_timestamp_nanos() as f64 / 1e9,
            "opcode": m.opcode,
            "data": if m.is_text() { String::from_utf8_lossy(&m.data).into_owned() } else { B64.encode(&m.data) },
        })).collect();
    }
    e
}

pub fn import(text: &str, mut next_id: impl FnMut() -> FlowId) -> Result<Vec<Flow>, String> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| tr!("Not a HAR file: {}", e))?;
    let entries = v["log"]["entries"].as_array().ok_or(tl("Not a HAR file: no entries found"))?;
    let source = Source::new("har", tl("Imported"), SourceKind::Imported);
    Ok(entries
        .iter()
        .filter_map(|e| {
            let (req, res) = (&e["request"], &e["response"]);
            let mut f = Flow::new(next_id(), source.clone(), req["method"].as_str()?, req["url"].as_str()?);
            if let Some(t) = e["startedDateTime"].as_str().and_then(|t| OffsetDateTime::parse(t, &Rfc3339).ok()) {
                f.started = t.to_offset(time::UtcOffset::UTC);
            }
            f.req_headers = read_pairs(&req["headers"]);
            f.res_headers = read_pairs(&res["headers"]);
            f.conn.client_http = req["httpVersion"].as_str().unwrap_or("").into();
            f.conn.server_http = res["httpVersion"].as_str().unwrap_or("").into();
            if let Some(text) = req["postData"]["text"].as_str() {
                f.req_body = stored(text.as_bytes().to_vec(), &req["bodySize"]);
                f.operation = f.path.contains("graphql").then(|| crate::body::graphql_operation(text.as_bytes())).flatten();
            }
            let content = &res["content"];
            if let Some(text) = content["text"].as_str() {
                let raw = match content["encoding"].as_str() {
                    Some("base64") => B64.decode(text).unwrap_or_default(),
                    _ => text.as_bytes().to_vec(),
                };
                f.res_body = stored(raw, &res["bodySize"]);
            }
            // HAR bodies are already decoded.
            for h in [&mut f.req_headers, &mut f.res_headers] {
                h.retain(|(k, _)| !k.eq_ignore_ascii_case("content-encoding"));
            }
            f.status = res["status"].as_u64().map(|s| s as u16).filter(|s| *s > 0);
            f.reason = res["statusText"].as_str().unwrap_or("").into();
            let t = &e["timings"];
            let dur = |v: &Value| v.as_f64().filter(|v| *v >= 0.0).and_then(|v| Duration::try_from_secs_f64(v / 1e3).ok());
            f.timing.dns = dur(&t["dns"]);
            f.timing.tls = dur(&t["ssl"]);
            f.timing.connect = dur(&t["connect"]).map(|c| c.saturating_sub(f.timing.tls.unwrap_or_default()));
            f.timing.total = dur(&e["time"]);
            f.timing.ttfb = Some(f.timing.total.unwrap_or_default().saturating_sub(dur(&t["receive"]).unwrap_or_default()));
            f.state = match f.status {
                Some(_) => FlowState::Done,
                None => FlowState::Failed(tl("No response was recorded").into()),
            };
            Some(f)
        })
        .collect())
}

fn stored(raw: Vec<u8>, size: &Value) -> Body {
    let wire_len = size.as_u64().unwrap_or(raw.len() as u64);
    Body { raw: raw.into(), wire_len, ..Default::default() }
}

fn read_pairs(v: &Value) -> Headers {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| Some((h["name"].as_str()?.to_owned(), h["value"].as_str()?.to_owned())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut f = Flow::new(1, Source::new("a", "Pixel", SourceKind::Android), "POST", "https://a.dev/x?q=1");
        f.req_body = Body { raw: "a=1".into(), wire_len: 3, ..Default::default() };
        f.status = Some(200);
        f.res_headers = vec![("content-type".into(), "image/png".into())];
        f.res_body = Body { raw: vec![0x89, 0, 255].into(), wire_len: 3, ..Default::default() };
        f.timing = Timing {
            connect: Some(Duration::from_millis(5)),
            tls: Some(Duration::from_millis(7)),
            ttfb: Some(Duration::from_millis(40)),
            total: Some(Duration::from_millis(50)),
            ..Default::default()
        };
        let har = export(&[Arc::new(f.clone())]).to_string();
        let got = import(&har, || 9).unwrap().remove(0);
        assert_eq!((got.id, &got.method, &got.url, got.status), (9, &f.method, &f.url, f.status));
        assert_eq!((&got.res_body.raw, &got.req_body.raw), (&f.res_body.raw, &f.req_body.raw));
        assert_eq!(got.timing, f.timing);
        assert_eq!(got.started, f.started);
        assert!(import("{}", || 1).is_err());
    }
}
