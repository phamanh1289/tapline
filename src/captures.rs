//! Two recordings of the same app side by side, to see what a new version changed.

use crate::i18n::{tl, tr};
use crate::api::shape::{self, Shape};
use crate::body::{decode, human_duration, parse_json};
use crate::insights::template;
use crate::model::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    /// Likely to break something.
    Serious,
    Notable,
    Info,
}

pub struct Difference {
    pub weight: Weight,
    pub endpoint: String,
    pub text: String,
    /// The latest call on each side.
    pub old: Option<Arc<Flow>>,
    pub new: Option<Arc<Flow>>,
}

type Calls<'a> = Vec<&'a Arc<Flow>>;

/// By method and path only: the two versions may talk to different servers.
fn group(flows: &[Arc<Flow>]) -> BTreeMap<(String, String), Calls<'_>> {
    let mut out: BTreeMap<_, Calls> = BTreeMap::new();
    for f in flows.iter().filter(|f| f.method != "CONNECT" && !f.is_stream() && f.source.key.as_ref() != crate::proxy::API_SOURCE) {
        out.entry((template(&f.path), f.method.clone())).or_default().push(f);
    }
    out
}

fn average(calls: &Calls) -> Option<Duration> {
    let times: Vec<Duration> = calls.iter().filter_map(|f| f.timing.total).collect();
    (!times.is_empty()).then(|| times.iter().sum::<Duration>() / times.len() as u32)
}

/// Everything successful calls returned or sent, taken together.
fn shape_of(calls: &Calls, request: bool) -> Option<Shape> {
    let bodies = calls.iter().rev().filter(|f| request || !f.is_error()).take(20).filter_map(|f| {
        let (b, h) = if request { (&f.req_body, &f.req_headers) } else { (&f.res_body, &f.res_headers) };
        if b.truncated || b.evicted { None } else { parse_json(&decode(b, h).data) }
    });
    let list: Vec<serde_json::Value> = bodies.collect();
    // A list of all bodies: fields missing in some calls count as optional.
    (!list.is_empty()).then(|| shape::of(&serde_json::Value::Array(list)))
}

pub fn compare(old: &[Arc<Flow>], new: &[Arc<Flow>]) -> Vec<Difference> {
    let (before, after) = (group(old), group(new));
    let mut out = vec![];
    for (key, now) in &after {
        let endpoint = format!("{} {}", key.1, key.0);
        let last = now.last().map(|f| (*f).clone());
        let mut add = |weight, text: String, was: Option<&Calls>| {
            out.push(Difference { weight, endpoint: endpoint.clone(), text, old: was.and_then(|w| w.last()).map(|f| (*f).clone()), new: last.clone() });
        };
        let Some(was) = before.get(key) else {
            let failed = now.iter().filter(|f| f.is_error()).count();
            add(if failed > 0 { Weight::Serious } else { Weight::Info }, if failed > 0 { tr!("New, and {} of {} failed", failed, now.len()) } else { tl("New").into() }, None);
            continue;
        };
        let failed = |c: &Calls| c.iter().filter(|f| f.is_error()).count();
        let (a, b) = (failed(was), failed(now));
        // Compared as shares: the two recordings are rarely equally long.
        if b * was.len() > a * now.len() {
            add(Weight::Serious, tr!("Fails more often: {} of {} before, {} of {} now", a, was.len(), b, now.len()), Some(was));
        }
        for (request, side) in [(false, tl("Response")), (true, tl("Request"))] {
            if let (Some(a), Some(b)) = (shape_of(was, request), shape_of(now, request)) {
                for d in shape::drift(&a, &b).into_iter().take(12) {
                    let path = d.path.trim_start_matches("[]").trim_start_matches('.');
                    add(if request { Weight::Notable } else { Weight::Serious }, format!("{side}: {} {}", if path.is_empty() { tl("body") } else { path }, d.text), Some(was));
                }
            }
        }
        if let (Some(a), Some(b)) = (average(was), average(now))
            && b > a.mul_f32(1.5)
            && b - a > Duration::from_millis(200)
        {
            add(Weight::Notable, tr!("Slower: {} before, {} now", human_duration(a), human_duration(b)), Some(was));
        }
        if now.len() >= was.len() * 2 && now.len() - was.len() >= 3 {
            add(Weight::Notable, tr!("Called more often: {} before, {} now", was.len(), now.len()), Some(was));
        }
    }
    for (key, was) in before.iter().filter(|(k, _)| !after.contains_key(*k)) {
        out.push(Difference { weight: Weight::Info, endpoint: format!("{} {}", key.1, key.0), text: tl("Not called any more").into(), old: was.last().map(|f| (*f).clone()), new: None });
    }
    // Endpoints with the worst change first, each in one place.
    let mut worst: BTreeMap<String, Weight> = BTreeMap::new();
    for d in &out {
        worst.entry(d.endpoint.clone()).and_modify(|w| *w = (*w).min(d.weight)).or_insert(d.weight);
    }
    out.sort_by(|a, b| (worst[&a.endpoint], &a.endpoint, a.weight).cmp(&(worst[&b.endpoint], &b.endpoint, b.weight)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(id: u64, url: &str, status: u16, ms: u64, body: &str) -> Arc<Flow> {
        let mut f = Flow::new(id, Source::new("a", "a", SourceKind::Android), "GET", url);
        (f.state, f.status) = (FlowState::Done, Some(status));
        f.res_headers = vec![("content-type".into(), "application/json".into())];
        f.res_body.raw = body.to_owned().into();
        f.timing.total = Some(Duration::from_millis(ms));
        Arc::new(f)
    }

    #[test]
    fn tells_what_a_new_version_changed() {
        let old = [
            flow(1, "https://stag.dev/items/1", 200, 100, r#"{"id":1,"price":5}"#),
            flow(2, "https://stag.dev/items/2", 200, 100, r#"{"id":2,"price":7}"#),
            flow(3, "https://stag.dev/old", 200, 90, "{}"),
            flow(4, "https://stag.dev/same", 200, 90, r#"{"a":1}"#),
        ];
        let new = [
            flow(5, "https://prod.dev/items/3", 200, 900, r#"{"id":"3"}"#),
            flow(6, "https://prod.dev/items/4", 500, 900, "{}"),
            flow(7, "https://prod.dev/new", 200, 90, "{}"),
            flow(8, "https://prod.dev/same", 200, 95, r#"{"a":2,"b":1}"#),
        ];
        let d = compare(&old, &new);
        let list: Vec<_> = d.iter().map(|d| format!("{}: {}", d.endpoint, d.text)).collect();
        assert_eq!(list, [
            "GET /items/{id}: Fails more often: 0 of 2 before, 1 of 2 now",
            "GET /items/{id}: Response: id was number, now text",
            "GET /items/{id}: Response: price is gone",
            "GET /items/{id}: Slower: 100 ms before, 900 ms now",
            "GET /new: New",
            "GET /old: Not called any more",
        ]);
        assert!(compare(&old, &old).is_empty());
    }
}
