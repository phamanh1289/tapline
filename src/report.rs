//! A request as Markdown, ready to paste into an issue tracker.

use crate::i18n::{tl, tr};
use crate::body::{decode, human_duration, looks_like_text};
use crate::model::*;
use crate::{export, redact};
use std::fmt::Write;

const MAX_BODY: usize = 6000;

pub fn markdown(f: &Flow, device: Option<&str>, when: &str) -> String {
    let mut out = String::new();
    let status = match (&f.state, f.status) {
        (FlowState::Failed(e), _) => tr!("failed: {}", crate::i18n::shown(e)),
        (_, Some(s)) => format!("{s} {}", f.reason).trim().to_owned(),
        _ => tl("no response").into(),
    };
    let _ = writeln!(out, "### {}\n", tr!("{} {} returned {}", f.method, f.path, status));
    let _ = writeln!(out, "**{}** \n\n**{}** \n", tl("Expected:"), tl("Actual:"));
    let _ = writeln!(out, "| | |\n|---|---|");
    let mut row = |k: &str, v: &str| {
        if !v.is_empty() {
            let _ = writeln!(out, "| {k} | {} |", v.replace('|', "\\|"));
        }
    };
    row("URL", &format!("`{}`", redact::url(&f.url)));
    row(tl("Time"), when);
    row(tl("Device"), device.unwrap_or(&f.source.name));
    row(tl("Duration"), &f.timing.total.map(human_duration).unwrap_or_default());
    row(tl("Changed by rule"), f.rule.as_deref().unwrap_or(""));
    // Request ids let the back end find the matching log line.
    for (k, v) in f.res_headers.iter().filter(|(k, _)| is_trace_header(k)) {
        row(k, &format!("`{v}`"));
    }
    section(&mut out, tl("Request body"), &f.req_body, &f.req_headers);
    section(&mut out, tl("Response body"), &f.res_body, &f.res_headers);
    let _ = writeln!(out, "\n**cURL**\n\n```sh\n{}\n```", export::curl(&redacted(f)));
    out
}

fn is_trace_header(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["request-id", "requestid", "trace-id", "traceid", "correlation-id", "cf-ray"].iter().any(|w| n.contains(w))
}

/// A copy with credentials removed from the URL, headers and bodies.
pub fn redacted(f: &Flow) -> Flow {
    let mut f = f.clone();
    f.url = redact::url(&f.url);
    f.query = f.url.split_once('?').map(|(_, q)| q.to_owned());
    for (body, headers) in [(&mut f.req_body, &mut f.req_headers), (&mut f.res_body, &mut f.res_headers)] {
        let data = decode(body, headers).data;
        if !data.is_empty() && looks_like_text(&data) {
            let form = header(headers, "content-type").is_some_and(|m| m.contains("urlencoded"));
            body.raw = redact::body(&String::from_utf8_lossy(&data), form).into();
            headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-encoding"));
        }
        *headers = redact::headers(headers);
    }
    f
}

fn section(out: &mut String, title: &str, body: &Body, headers: &Headers) {
    let data = decode(body, headers).data;
    if data.is_empty() {
        return;
    }
    if !looks_like_text(&data) {
        let _ = writeln!(out, "\n**{title}:** {}", tr!("{} bytes of binary data", data.len()));
        return;
    }
    let mime = header(headers, "content-type").unwrap_or("");
    let text = redact::body(&String::from_utf8_lossy(&data), mime.contains("urlencoded"));
    let cut = &text[..text.floor_char_boundary(MAX_BODY)];
    let lang = if ContentKind::from_mime(mime) == ContentKind::Json { "json" } else { "" };
    let more = if cut.len() < text.len() { tl("\n… (cut)") } else { "" };
    // A longer fence keeps bodies that contain ``` intact.
    let _ = writeln!(out, "\n**{title}**\n\n````{lang}\n{cut}{more}\n````");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_what_a_backend_developer_needs() {
        let mut f = Flow::new(1, Source::new("a", "Pixel 9", SourceKind::Android), "POST", "https://a.dev/v1/login?token=zz");
        f.req_headers = vec![("authorization".into(), "Bearer SECRET1".into()), ("content-type".into(), "application/json".into())];
        f.req_body.raw = r#"{"user":"anh","password":"SECRET2"}"#.into();
        f.status = Some(500);
        f.reason = "Internal Server Error".into();
        f.res_headers = vec![("x-request-id".into(), "req-77".into())];
        f.res_body.raw = r#"{"error":"boom"}"#.into();
        let md = markdown(&f, Some("Pixel 9, Android 16"), "10:00");
        for part in ["### POST /v1/login returned 500 Internal Server Error", "req-77", "\"error\": \"boom\"", "Android 16", "curl 'https://a.dev/v1/login?token=[hidden]'"] {
            assert!(md.contains(part), "missing {part}\n{md}");
        }
        assert!(!md.contains("SECRET") && !md.contains("zz"), "{md}");
    }
}
