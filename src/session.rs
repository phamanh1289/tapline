//! A test session: what the tester did, what the screen looked like and what the app
//! sent meanwhile, as one page that anybody can open.

use crate::i18n::{count, tl, tr};
use crate::body::{decode, human_duration, looks_like_text};
use crate::crash::Crash;
use crate::model::*;
use crate::{redact, report};
use base64::Engine;
use std::fmt::Write;
use std::sync::Arc;
use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Note,
    Passed,
    Failed,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub id: u64,
    pub at: OffsetDateTime,
    pub text: String,
    pub verdict: Verdict,
    /// JPEG.
    pub picture: Option<bytes::Bytes>,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub name: String,
    /// Requests of this device only, or of all.
    pub source: Option<Arc<str>>,
    pub started: OffsetDateTime,
    pub ended: Option<OffsetDateTime>,
    pub steps: Vec<Step>,
}

impl Session {
    pub fn new(name: String, source: Option<Arc<str>>) -> Self {
        Self { name, source, started: OffsetDateTime::now_utc(), ended: None, steps: vec![] }
    }

    fn within(&self, at: OffsetDateTime, source: &str) -> bool {
        at >= self.started && self.ended.is_none_or(|e| at <= e) && self.source.as_ref().is_none_or(|s| s.as_ref() == source)
    }
    pub fn covers(&self, f: &Flow) -> bool {
        self.within(f.started, &f.source.key) && f.method != "CONNECT"
    }
    pub fn covers_crash(&self, c: &Crash) -> bool {
        self.within(c.at, &c.source)
    }
    pub fn count(&self, v: Verdict) -> usize {
        self.steps.iter().filter(|s| s.verdict == v).count()
    }
    pub fn length(&self) -> std::time::Duration {
        (self.ended.unwrap_or_else(OffsetDateTime::now_utc) - self.started).try_into().unwrap_or_default()
    }
}

/// Everything a report shows besides the steps.
pub struct Evidence<'a> {
    pub facts: &'a [(String, String)],
    pub flows: &'a [Arc<Flow>],
    pub crashes: &'a [Arc<Crash>],
    /// Local time of day.
    pub clock: &'a dyn Fn(OffsetDateTime) -> String,
    pub date: String,
}

fn status(f: &Flow) -> String {
    match (&f.state, f.status) {
        (FlowState::Failed(_), None) => tl("Failed").into(),
        (_, Some(s)) => s.to_string(),
        _ => tl("No answer").into(),
    }
}

fn why(f: &Flow) -> String {
    match &f.state {
        FlowState::Failed(e) => crate::i18n::shown(e).to_owned(),
        _ => f.broken.join(", "),
    }
}

/// `None` is the time after the last step.
type Part<'a> = (Option<&'a Step>, Vec<&'a Arc<Flow>>, Vec<&'a Arc<Crash>>);

/// Steps with what happened since the step before, then what came after the last one.
fn parts<'a>(s: &'a Session, e: &Evidence<'a>) -> Vec<Part<'a>> {
    let mut from = s.started;
    let mut out = vec![];
    let end = s.ended.unwrap_or_else(OffsetDateTime::now_utc) + time::Duration::seconds(1);
    for (step, to) in s.steps.iter().map(|x| (Some(x), x.at)).chain([(None, end)]) {
        let flows: Vec<_> = e.flows.iter().filter(|f| f.started >= from && f.started < to).collect();
        let crashes: Vec<_> = e.crashes.iter().filter(|c| c.at >= from && c.at < to).collect();
        if step.is_some() || !flows.is_empty() || !crashes.is_empty() {
            out.push((step, flows, crashes));
        }
        from = to;
    }
    out
}

/// Short text for a ticket. Pictures stay in the HTML report.
pub fn markdown(s: &Session, e: &Evidence) -> String {
    let mut out = String::new();
    let failed = e.flows.iter().filter(|f| f.is_error()).count();
    let _ = writeln!(out, "### {}\n", one_line(&s.name));
    let _ = writeln!(out, "{}\n", tr!("{} passed, {} failed. {}, {} of them failed. {}.", s.count(Verdict::Passed), s.count(Verdict::Failed), count(e.flows.len(), "request"), failed, count(e.crashes.len(), "crash")));
    let _ = writeln!(out, "| | |\n|---|---|\n| {} | {} |\n| {} | {} |", tl("Date"), e.date, tl("Length"), human_duration(s.length()));
    for (k, v) in e.facts {
        let _ = writeln!(out, "| {k} | {} |", v.replace('|', "\\|"));
    }
    let _ = writeln!(out, "\n**{}**\n", tl("Steps"));
    for (i, (step, flows, crashes)) in parts(s, e).into_iter().enumerate() {
        match step {
            Some(x) => {
                let mark = match x.verdict {
                    Verdict::Note => String::new(),
                    Verdict::Passed => format!(" **{}**", tl("Passed")),
                    Verdict::Failed => format!(" **{}**", tl("FAILED")),
                };
                let _ = writeln!(out, "{}. {}{mark}", i + 1, one_line(&x.text));
            }
            None => {
                let _ = writeln!(out, "{}. {}", i + 1, tl("After the last step"));
            }
        }
        for f in flows.iter().filter(|f| f.is_error()) {
            let why = why(f);
            let _ = writeln!(out, "   - {}{}", tr!("`{} {}` returned {}", f.method, f.path, status(f)), if why.is_empty() { String::new() } else { format!(": {}", one_line(&why)) });
        }
        for c in crashes {
            let _ = writeln!(out, "   - {}: `{}`", tr!("{} of {}", c.kind.label(), c.app), one_line(&c.title));
        }
    }
    for c in e.crashes.iter().take(3) {
        let head: Vec<&str> = c.text.lines().take(25).collect();
        let _ = writeln!(out, "\n**{}**\n\n````\n{}\n````", tr!("{} at {}", c.kind.label(), (e.clock)(c.at)), head.join("\n"));
    }
    out
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = include_str!("session.css");

/// One file without scripts or links to other files. Credentials are taken out.
pub fn html(s: &Session, e: &Evidence) -> String {
    let mut out = String::new();
    let failed = e.flows.iter().filter(|f| f.is_error()).count();
    let _ = write!(out, "<!doctype html><html lang=\"{1}\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{0}</title><style>{STYLE}</style></head><body><main><h1>{0}</h1>", esc(&s.name), crate::i18n::code());
    let bad = |n: usize| if n > 0 { " class=\"bad\"" } else { "" };
    let mark = |n: usize| format!("<b{}>{n}</b>", bad(n));
    out.push_str("<p class=\"sum\">");
    out.push_str(&tr!(
        "Steps: {} passed, {} failed. Requests: {}, {} failed. Crashes: {}.",
        format!("<b>{}</b>", s.count(Verdict::Passed)), mark(s.count(Verdict::Failed)), format!("<b>{}</b>", e.flows.len()), mark(failed), mark(e.crashes.len())
    ));
    out.push_str("</p>");
    let _ = write!(out, "<dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd>", tl("Date"), esc(&e.date), tl("Length"), human_duration(s.length()));
    for (k, v) in e.facts {
        let _ = write!(out, "<dt>{}</dt><dd>{}</dd>", esc(k), esc(v));
    }
    out.push_str("</dl><ol>");
    for (step, flows, crashes) in parts(s, e) {
        let (class, title, time, picture) = match step {
            Some(x) => (
                match x.verdict { Verdict::Note => "note", Verdict::Passed => "pass", Verdict::Failed => "fail" },
                x.text.as_str(), (e.clock)(x.at), x.picture.as_ref(),
            ),
            None => ("note", tl("After the last step"), String::new(), None),
        };
        let word = match class { "pass" => format!("<em>{}</em>", tl("Passed")), "fail" => format!("<em>{}</em>", tl("Failed")), _ => String::new() };
        let _ = write!(out, "<li class=\"{class}\"><div class=\"what\"><h2>{} {word}</h2><time>{time}</time>", esc(title));
        for c in &crashes {
            let _ = write!(out, "<details class=\"crash\" open><summary>{}</summary><pre>{}</pre></details>", tr!("{} of {}: {}", c.kind.label(), esc(&c.app), esc(&c.title)), esc(&c.text));
        }
        flow_list(&mut out, &flows, e);
        out.push_str("</div>");
        if let Some(p) = picture {
            let data = base64::engine::general_purpose::STANDARD.encode(p);
            let _ = write!(out, "<a class=\"shot\" href=\"data:image/jpeg;base64,{data}\" download=\"step.jpg\"><img alt=\"{}\" src=\"data:image/jpeg;base64,{data}\"></a>", tl("Screen after this step"));
        }
        out.push_str("</li>");
    }
    let _ = write!(out, "</ol><footer>{}</footer></main></body></html>", tl("Made with Tapline. Tokens and passwords are hidden; other data in requests is not."));
    out
}

fn flow_list(out: &mut String, flows: &[&Arc<Flow>], e: &Evidence) {
    if flows.is_empty() {
        return;
    }
    let bad = flows.iter().filter(|f| f.is_error()).count();
    let _ = write!(out, "<details{}><summary>{}{}</summary>", if bad > 0 { " open" } else { "" }, count(flows.len(), "request"), if bad > 0 { format!(", {}", tr!("{} failed", bad)) } else { String::new() });
    for f in flows {
        let error = f.is_error();
        let f = report::redacted(f);
        let _ = write!(
            out,
            "<details class=\"req{}><summary><b>{}</b> <code>{} {}</code> <span>{} &nbsp; {}</span></summary>",
            if error { " bad\" open" } else { "\"" }, esc(&status(&f)), esc(&f.method), esc(&f.path), f.timing.total.map(human_duration).unwrap_or_default(), (e.clock)(f.started)
        );
        let why = why(&f);
        if !why.is_empty() {
            let _ = write!(out, "<p class=\"bad\">{}</p>", esc(&why));
        }
        let _ = write!(out, "<p><code>{}</code></p>", esc(&redact::url(&f.url)));
        // Failures are worth more room than what worked.
        let max = if error { 20_000 } else { 3_000 };
        body(out, tl("Sent"), &f.req_body, &f.req_headers, max);
        body(out, tl("Received"), &f.res_body, &f.res_headers, max);
        out.push_str("</details>");
    }
    out.push_str("</details>");
}

fn body(out: &mut String, title: &str, b: &Body, h: &Headers, max: usize) {
    let data = decode(b, h).data;
    if data.is_empty() {
        return;
    }
    if !looks_like_text(&data) {
        let _ = write!(out, "<h3>{title}</h3><p>{}</p>", tr!("{} bytes of binary data", data.len()));
        return;
    }
    let text = String::from_utf8_lossy(&data);
    let cut = &text[..text.floor_char_boundary(max)];
    let _ = write!(out, "<h3>{title}</h3><pre>{}{}</pre>", esc(cut), if cut.len() < text.len() { tl("\n… (cut)") } else { "" });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::CrashKind;
    use time::Duration as D;

    #[test]
    fn a_report_tells_what_happened_and_hides_secrets() {
        let start = OffsetDateTime::UNIX_EPOCH;
        let mut s = Session::new("Sign in <b>".into(), Some("a".into()));
        (s.started, s.ended) = (start, Some(start + D::seconds(60)));
        let step = |id, at, text: &str, verdict| Step { id, at: start + D::seconds(at), text: text.into(), verdict, picture: None };
        s.steps = vec![step(1, 10, "Open the app", Verdict::Passed), step(2, 20, "Sign in", Verdict::Failed)];
        let flow = |id, at, key: &str, path: &str, status| {
            let mut f = Flow::new(id, Source::new(key, key, SourceKind::Android), "POST", &format!("https://a.dev{path}?token=SECRET0"));
            (f.started, f.state, f.status) = (start + D::seconds(at), FlowState::Done, Some(status));
            f.req_headers = vec![("authorization".into(), "Bearer SECRET1".into())];
            f.req_body.raw = r#"{"password":"SECRET2","name":"<i>anh</i>"}"#.into();
            Arc::new(f)
        };
        let all = [flow(1, 5, "a", "/config", 200), flow(2, 15, "a", "/login", 500), flow(3, 15, "b", "/other", 500), flow(4, 90, "a", "/late", 200)];
        let flows: Vec<_> = all.into_iter().filter(|f| s.covers(f)).collect();
        assert_eq!(flows.len(), 2);
        let crash = Arc::new(Crash { at: start + D::seconds(30), source: "a".into(), device: "Pixel".into(), app: "vn.app".into(), kind: CrashKind::Crash, title: "Boom".into(), text: "Boom\n\tat x".into() });
        let e = Evidence { facts: &[("Device".into(), "Pixel 9".into())], flows: &flows, crashes: &[crash], clock: &|t| t.unix_timestamp().to_string(), date: "today".into() };
        let (md, page) = (markdown(&s, &e), html(&s, &e));
        for part in ["2. Sign in **FAILED**\n   - `POST /login` returned 500", "1. Open the app **Passed**\n2.", "3. After the last step\n   - Crash of vn.app: `Boom`", "| Device | Pixel 9 |"] {
            assert!(md.contains(part), "missing {part}\n{md}");
        }
        assert!(page.contains("Sign in &lt;b&gt;") && page.contains("&lt;i&gt;anh") && !page.contains("<i>"), "{page}");
        assert!(!page.contains("SECRET") && !md.contains("SECRET"), "{page}");
        assert!(page.find("/config") < page.find("Sign in <em>") && page.find("Sign in <em>") < page.find("/login"));
    }
}
