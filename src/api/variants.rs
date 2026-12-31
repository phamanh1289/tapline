//! Responses an app should survive, made from a real one.

use crate::i18n::tl;
use crate::body::{decode, looks_like_text, parse_json};
use crate::model::{Flow, header};
use crate::rules::{Action, Rule};
use serde_json::Value;

/// Rules made here start like this, so the next one replaces the last.
pub const PREFIX: &str = "App test: ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Same,
    Empty,
    Null,
    Long,
    Error,
    SignedOut,
    Slow,
}

impl Variant {
    pub fn label(self) -> &'static str {
        match self {
            Self::Same => tl("This response"),
            Self::Empty => tl("Empty lists"),
            Self::Null => tl("Null values"),
            Self::Long => tl("Very long text"),
            Self::Error => tl("Server error (500)"),
            Self::SignedOut => tl("Signed out (401)"),
            Self::Slow => tl("Slow (5 seconds)"),
        }
    }
}

/// What makes sense for a response.
pub fn offered(f: &Flow) -> Vec<Variant> {
    use Variant::*;
    let json = parse_json(&decode(&f.res_body, &f.res_headers).data);
    let mut out = vec![];
    if f.status.is_some() && !f.res_body.truncated && !f.res_body.evicted {
        out.push(Same);
        if let Some(v) = &json {
            out.extend([Empty, Null, Long].into_iter().filter(|x| change(*x, v) != *v));
        }
    }
    out.extend([Error, SignedOut, Slow]);
    out
}

/// The address a rule for this request matches: this one, with any query.
fn pattern(f: &Flow) -> &str {
    f.url.split(['?', '#']).next().unwrap_or(&f.url)
}

pub fn rule(v: Variant, f: &Flow) -> Rule {
    let data = decode(&f.res_body, &f.res_headers).data;
    let mime = header(&f.res_headers, "content-type").unwrap_or("application/json");
    let mock = |status: u16, body: String| Action::Mock { status, headers: format!("Content-Type: {mime}"), body };
    let error = |status: u16, text: &str| Action::Mock {
        status,
        headers: "Content-Type: application/json".into(),
        body: format!("{{\n  \"code\": {status},\n  \"message\": \"{text}\"\n}}"),
    };
    let action = match v {
        Variant::Slow => Action::Delay { ms: 5000 },
        Variant::Error => error(500, "Internal server error"),
        Variant::SignedOut => error(401, "Unauthorized"),
        _ => {
            let body = match parse_json(&data) {
                Some(j) => serde_json::to_string_pretty(&change(v, &j)).unwrap_or_default(),
                None if looks_like_text(&data) => String::from_utf8_lossy(&data).into_owned(),
                None => String::new(),
            };
            mock(f.status.filter(|s| (200..=599).contains(s)).unwrap_or(200), body)
        }
    };
    Rule { enabled: true, name: format!("{PREFIX}{}", v.label()), method: f.method.clone(), pattern: pattern(f).to_owned(), action }
}

/// Puts the test first, so it wins over other rules, and drops the last one for this address.
pub fn start(rules: &mut Vec<Rule>, rule: Rule) {
    stop(rules, &rule.method.clone(), &rule.pattern.clone());
    rules.insert(0, rule);
}

pub fn stop(rules: &mut Vec<Rule>, method: &str, pattern: &str) {
    rules.retain(|r| !(r.name.starts_with(PREFIX) && r.method == method && r.pattern == pattern));
}

/// The test an app gets for this address now.
pub fn running<'a>(rules: &'a [Rule], f: &Flow) -> Option<&'a Rule> {
    rules.iter().find(|r| r.enabled && r.name.starts_with(PREFIX) && r.method == f.method && r.pattern == pattern(f))
}

fn change(v: Variant, json: &Value) -> Value {
    let mut out = json.clone();
    match v {
        Variant::Empty => empty(&mut out),
        Variant::Null => {
            // Fields around the data tell the app whether the call worked, so they stay.
            let nested = out.as_object().is_some_and(|m| m.values().any(|v| v.is_object() || v.is_array()));
            nulls(&mut out, if nested { 1 } else { 0 });
        }
        Variant::Long => longer(&mut out, ""),
        _ => {}
    }
    out
}

fn empty(v: &mut Value) {
    match v {
        Value::Array(a) => a.clear(),
        Value::Object(m) => m.values_mut().for_each(empty),
        _ => {}
    }
}

fn nulls(v: &mut Value, keep: usize) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|v| nulls(v, keep.saturating_sub(1))),
        Value::Object(m) => {
            for v in m.values_mut() {
                if v.is_object() || v.is_array() {
                    nulls(v, keep.saturating_sub(1));
                } else if keep == 0 {
                    *v = Value::Null;
                }
            }
        }
        _ => {}
    }
}

fn longer(v: &mut Value, key: &str) {
    const NAMES: [&str; 11] = ["name", "title", "description", "address", "message", "note", "content", "label", "text", "summary", "reason"];
    match v {
        Value::Array(a) => a.iter_mut().for_each(|v| longer(v, key)),
        Value::Object(m) => m.iter_mut().for_each(|(k, v)| longer(v, k)),
        Value::String(s) => {
            let key = key.to_lowercase();
            // Dates, links and codes must stay readable for the app.
            let shown = s.contains(' ') || NAMES.iter().any(|n| key.contains(n));
            if shown && !s.is_empty() && !s.contains("://") && !s.starts_with(|c: char| c.is_ascii_digit()) {
                let times = (240 / s.chars().count()).max(2);
                *s = vec![s.as_str(); times].join(" ");
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Source, SourceKind};
    use serde_json::json;

    fn flow(body: &Value) -> Flow {
        let mut f = Flow::new(1, Source::new("a", "A", SourceKind::Android), "GET", "https://a.dev/v1/items?page=2");
        (f.status, f.res_body.raw) = (Some(200), body.to_string().into());
        f
    }

    #[test]
    fn makes_variants() {
        let f = flow(&json!({"code": 0, "data": {"items": [{"id": 1, "title": "Căn hộ", "at": "2026-01-02 10:00"}], "total": 1}}));
        assert_eq!(offered(&f).len(), 7);
        let body = |v| match rule(v, &f).action {
            Action::Mock { body, .. } => parse_json(body.as_bytes()).unwrap(),
            _ => Value::Null,
        };
        assert_eq!(body(Variant::Empty), json!({"code": 0, "data": {"items": [], "total": 1}}));
        assert_eq!(body(Variant::Null), json!({"code": 0, "data": {"items": [{"id": null, "title": null, "at": null}], "total": null}}));
        let long = body(Variant::Long);
        assert!(long["data"]["items"][0]["title"].as_str().unwrap().chars().count() > 200);
        assert_eq!(long["data"]["items"][0]["at"], "2026-01-02 10:00");
        assert_eq!(offered(&flow(&json!({"id": 1}))), [Variant::Same, Variant::Null, Variant::Error, Variant::SignedOut, Variant::Slow]);
    }

    #[test]
    fn one_test_per_address() {
        let f = flow(&json!([1]));
        let mine = Rule { pattern: "https://a.dev/v1/items".into(), method: "GET".into(), ..Default::default() };
        let mut rules = vec![mine.clone()];
        start(&mut rules, rule(Variant::Empty, &f));
        start(&mut rules, rule(Variant::Error, &f));
        assert_eq!((rules.len(), running(&rules, &f).unwrap().name.as_str()), (2, "App test: Server error (500)"));
        assert!(rules.iter().all(|r| r.problem().is_none() || r.name == mine.name) && rules[0].matches("GET", &f.url));
        stop(&mut rules, "GET", "https://a.dev/v1/items");
        assert_eq!(rules, [mine]);
    }
}
