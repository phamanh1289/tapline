//! Answers an app with recorded responses, so it runs without its server.

use crate::body::decode;
use crate::model::*;
use bytes::Bytes;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;

/// Shown as the rule that touched a request.
pub const NAME: &str = crate::i18n::tk("Played back");

#[derive(Clone, Debug)]
pub struct Recorded {
    pub status: u16,
    pub headers: Headers,
    pub body: Bytes,
    query: String,
    sent: Vec<u8>,
}

/// Endpoint, parameters and body.
type Asked = (String, String, Vec<u8>);

#[derive(Debug)]
pub struct Playback {
    answers: HashMap<String, Vec<Arc<Recorded>>>,
    /// How often each request was answered, so a list that changed is played back in order.
    turns: Mutex<HashMap<Asked, usize>>,
    /// Requests that were not recorded fail instead of going to the server.
    pub strict: bool,
    pub count: usize,
}

impl PartialEq for Playback {
    fn eq(&self, o: &Self) -> bool {
        std::ptr::eq(self, o)
    }
}

fn key(method: &str, host: &str, path: &str) -> String {
    format!("{} {}{path}", method.to_ascii_uppercase(), host.to_ascii_lowercase())
}

/// The order of parameters means nothing.
fn sorted(query: Option<&str>) -> String {
    let mut parts: Vec<&str> = query.unwrap_or("").split('&').filter(|p| !p.is_empty()).collect();
    parts.sort_unstable();
    parts.join("&")
}

fn usable(f: &Flow) -> bool {
    let whole = |b: &Body| !b.truncated && !b.evicted;
    f.method != "CONNECT"
        && !f.is_stream()
        && f.state == FlowState::Done
        // "Not modified" only makes sense to a cache that may be empty now.
        && f.status.is_some_and(|s| s >= 200 && s != 304)
        && whole(&f.res_body)
}

impl Playback {
    pub fn new<'a>(flows: impl Iterator<Item = &'a Arc<Flow>>, strict: bool) -> Self {
        let mut answers: HashMap<String, Vec<Arc<Recorded>>> = HashMap::new();
        let mut count = 0;
        for f in flows.filter(|f| usable(f)) {
            let mut headers = f.res_headers.clone();
            headers.retain(|(k, _)| !["content-encoding", "content-length", "transfer-encoding"].iter().any(|h| k.eq_ignore_ascii_case(h)));
            answers.entry(key(&f.method, &f.host, &f.path)).or_default().push(Arc::new(Recorded {
                status: f.status.unwrap_or(200),
                headers,
                body: decode(&f.res_body, &f.res_headers).data.into(),
                query: sorted(f.query.as_deref()),
                sent: decode(&f.req_body, &f.req_headers).data,
            }));
            count += 1;
        }
        Self { answers, turns: Default::default(), strict, count }
    }

    pub fn endpoints(&self) -> usize {
        self.answers.len()
    }

    pub fn knows(&self, method: &str, url: &str) -> bool {
        let u = split_url(url);
        self.answers.contains_key(&key(method, &u.host, &u.path))
    }

    /// The recorded answer that fits best: same parameters and body, then same parameters, then any.
    pub fn answer(&self, method: &str, url: &str, sent: &[u8]) -> Option<Arc<Recorded>> {
        let u = split_url(url);
        let key = key(method, &u.host, &u.path);
        let all = self.answers.get(&key)?;
        let query = sorted(u.query.as_deref());
        let exact: Vec<_> = all.iter().filter(|a| a.query == query && a.sent == sent).collect();
        let near = || all.iter().filter(|a| a.query == query).collect::<Vec<_>>();
        let list = if !exact.is_empty() { exact } else { Some(near()).filter(|l| !l.is_empty()).unwrap_or_else(|| all.iter().collect()) };
        let mut turns = self.turns.lock();
        let turn = turns.entry((key, query, sent.to_vec())).or_default();
        let pick = list[(*turn).min(list.len() - 1)].clone();
        *turn += 1;
        Some(pick)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(id: u64, method: &str, url: &str, sent: &str, got: &str) -> Arc<Flow> {
        let mut f = Flow::new(id, Source::new("a", "a", SourceKind::Android), method, url);
        (f.state, f.status) = (FlowState::Done, Some(200));
        f.req_body.raw = sent.to_owned().into();
        f.res_body.raw = got.to_owned().into();
        Arc::new(f)
    }

    #[test]
    fn picks_the_closest_recording_in_order() {
        let list = [
            flow(1, "GET", "https://a.dev/items?page=1&size=2", "", "first"),
            flow(2, "GET", "https://a.dev/items?page=1&size=2", "", "second"),
            flow(3, "GET", "https://a.dev/items?page=2", "", "page two"),
            flow(4, "POST", "https://a.dev/login", "anh", "ok"),
            flow(5, "POST", "https://a.dev/login", "bob", "refused"),
        ];
        let p = Playback::new(list.iter(), true);
        assert_eq!((p.count, p.endpoints()), (5, 2));
        let get = |m: &str, u: &str, b: &str| p.answer(m, u, b.as_bytes()).map(|a| String::from_utf8_lossy(&a.body).into_owned());
        let page = "https://A.dev/items?size=2&page=1";
        // Then the last one stays.
        assert_eq!([get("GET", page, ""), get("GET", page, ""), get("GET", page, "")].map(Option::unwrap), ["first", "second", "second"]);
        assert_eq!(get("GET", "https://a.dev/items?page=2", "").unwrap(), "page two");
        assert_eq!(get("POST", "https://a.dev/login", "bob").unwrap(), "refused");
        assert_eq!(get("POST", "https://a.dev/login", "new").unwrap(), "ok");
        assert!(get("GET", "https://a.dev/other", "").is_none() && !p.knows("PUT", page));
    }
}
