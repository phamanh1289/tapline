//! Request list filtering.
//!
//! Plain words match method, URL, status and GraphQL operation. Prefixes narrow it down:
//! `method:post status:4xx host:api app:shop type:json body:token larger:10k slower:500ms -images`.

use crate::i18n::tl;
use crate::body::decode;
use crate::model::*;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KindTab {
    #[default]
    All,
    Api,
    Ws,
    Doc,
    Assets,
    Media,
    Errors,
}

impl KindTab {
    pub const ALL: [Self; 7] = [Self::All, Self::Api, Self::Ws, Self::Doc, Self::Assets, Self::Media, Self::Errors];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => tl("All"),
            Self::Api => "API",
            Self::Ws => tl("Streams"),
            Self::Doc => tl("Documents"),
            Self::Assets => tl("JS and CSS"),
            Self::Media => tl("Media"),
            Self::Errors => tl("Errors"),
        }
    }
    fn matches(self, f: &Flow) -> bool {
        use ContentKind as K;
        let kind = f.res_type();
        match self {
            Self::All => true,
            Self::Api => {
                matches!(kind, K::Json | K::Xml | K::Protobuf | K::EventStream | K::Form | K::Text)
                    || (kind == K::None && f.method != "CONNECT" && !f.is_ws)
            }
            Self::Ws => f.is_ws || matches!(kind, K::WebSocket | K::EventStream),
            Self::Doc => kind == K::Html,
            Self::Assets => matches!(kind, K::Script | K::Css),
            Self::Media => matches!(kind, K::Image | K::Font | K::Media),
            Self::Errors => f.is_error(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Term {
    Any(String),
    Method(String),
    Status(String),
    Host(String),
    App(String),
    Type(String),
    Body(String),
    Larger(u64),
    Slower(Duration),
    /// Did not pass a check.
    Broken,
}

#[derive(Default)]
pub struct Filter {
    pub text: String,
    pub tab: KindTab,
    pub source: Option<Arc<str>>,
    /// When not empty, only these hosts are shown.
    pub only_hosts: BTreeSet<String>,
    /// Turned off by the user. Like `source`, this stays when filters are cleared.
    pub hosts_off: BTreeSet<String>,
    /// Just turned off and still folding away.
    pub leaving: BTreeSet<String>,
    pub range: Option<(OffsetDateTime, OffsetDateTime)>,
    parsed_from: String,
    terms: Vec<(bool, Term)>,
    /// Body search results, so typing or new traffic does not re-scan old bodies.
    memo: HashMap<FlowId, (u32, bool)>,
}

impl Filter {
    pub fn is_active(&self) -> bool {
        !self.text.trim().is_empty()
            || self.tab != KindTab::All
            || !self.only_hosts.is_empty()
            || self.range.is_some()
    }

    pub fn reset(&mut self) {
        *self = Self { source: self.source.take(), hosts_off: std::mem::take(&mut self.hosts_off), ..Self::default() };
    }

    /// Everything but the host and time choices, used to fill the host list and timeline.
    pub fn matches_base(&mut self, f: &Flow) -> bool {
        self.parse();
        self.source.as_ref().is_none_or(|s| *s == f.source.key) && self.tab.matches(f) && self.matches_text(f)
    }

    pub fn matches_host(&self, f: &Flow) -> bool {
        (self.only_hosts.is_empty() || self.only_hosts.contains(&f.host)) && (!self.hosts_off.contains(&f.host) || self.leaving.contains(&f.host))
    }

    pub fn matches_range(&self, f: &Flow) -> bool {
        // Anything in progress during the period counts, matching the bars on the timeline.
        self.range.is_none_or(|(a, b)| f.started <= b && f.started + f.timing.total.unwrap_or_default() >= a)
    }

    fn parse(&mut self) {
        if self.parsed_from != self.text {
            self.parsed_from = self.text.clone();
            self.terms = parse_terms(&self.text);
            self.memo.clear();
        }
    }

    fn matches_text(&mut self, f: &Flow) -> bool {
        let memo = &mut self.memo;
        self.terms.iter().all(|(negate, term)| {
            *negate
                != match term {
                    Term::Any(t) => {
                        contains(&f.url, t)
                            || contains(&f.method, t)
                            || f.status.is_some_and(|s| s.to_string() == *t)
                            || f.operation.as_deref().is_some_and(|o| contains(o, t))
                    }
                    Term::Method(m) => contains(&f.method, m),
                    Term::Host(h) => contains(&f.host, h),
                    Term::App(a) => f.source.app.as_deref().is_some_and(|x| contains(x, a)),
                    Term::Type(t) => {
                        f.res_type().label().contains(t.as_str())
                            || header(&f.res_headers, "content-type").is_some_and(|c| contains(c, t))
                    }
                    Term::Status(p) => match f.status {
                        Some(s) => {
                            let s = s.to_string();
                            s.len() == p.len() && s.bytes().zip(p.bytes()).all(|(a, b)| b == b'x' || a == b)
                        }
                        None => p == "failed" && matches!(f.state, FlowState::Failed(_)),
                    },
                    Term::Broken => !f.broken.is_empty(),
                    Term::Larger(n) => f.res_body.wire_len >= *n,
                    Term::Slower(d) => f.timing.total.is_some_and(|t| t >= *d),
                    Term::Body(t) => match memo.get(&f.id) {
                        Some((rev, hit)) if *rev == f.rev => *hit,
                        _ => {
                            let hit = body_contains(f, t);
                            memo.insert(f.id, (f.rev, hit));
                            hit
                        }
                    },
                }
        })
    }
}

fn body_contains(f: &Flow, needle: &str) -> bool {
    let has = |b: &Body, h: &Headers| {
        !b.raw.is_empty() && contains(&String::from_utf8_lossy(&decode(b, h).data), needle)
    };
    has(&f.req_body, &f.req_headers)
        || has(&f.res_body, &f.res_headers)
        || f.ws.iter().any(|m| m.is_text() && contains(&String::from_utf8_lossy(&m.data), needle))
}

/// `needle` must already be lowercase.
pub fn contains(hay: &str, needle: &str) -> bool {
    if needle.is_ascii() {
        let n = needle.as_bytes();
        return n.is_empty() || hay.as_bytes().windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    hay.to_lowercase().contains(needle)
}

fn parse_terms(text: &str) -> Vec<(bool, Term)> {
    split_words(text)
        .into_iter()
        .filter_map(|word| {
            let (negate, word) = match word.strip_prefix('-') {
                Some(w) if !w.is_empty() => (true, w.to_owned()),
                _ => (false, word),
            };
            let w = word.to_lowercase();
            let term = match w.split_once(':') {
                // `status:` alone means the user is still typing.
                Some(("method" | "status" | "host" | "app" | "type" | "body" | "larger" | "slower", "")) => return None,
                Some(("method", v)) => Term::Method(v.into()),
                Some(("status", v)) => Term::Status(v.into()),
                Some(("host", v)) => Term::Host(v.into()),
                Some(("app", v)) => Term::App(v.into()),
                Some(("type", v)) => Term::Type(v.into()),
                Some(("body", v)) => Term::Body(v.into()),
                Some(("check", v)) => return "failed".starts_with(v).then_some((negate, Term::Broken)),
                Some(("larger", v)) => Term::Larger(parse_size(v)?),
                Some(("slower", v)) => Term::Slower(parse_duration(v)?),
                _ => Term::Any(w),
            };
            Some((negate, term))
        })
        .collect()
}

/// Splits on spaces, keeping `"quoted words"` together.
fn split_words(text: &str) -> Vec<String> {
    let (mut out, mut cur, mut quoted) = (vec![], String::new(), false);
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_size(v: &str) -> Option<u64> {
    let v = v.trim_end_matches('b');
    let (num, unit) = match v.strip_suffix('k') {
        Some(n) => (n, 1e3),
        None => v.strip_suffix('m').map_or((v, 1.0), |n| (n, 1e6)),
    };
    num.parse::<f64>().ok().filter(|n| *n >= 0.0).map(|n| (n * unit) as u64)
}

fn parse_duration(v: &str) -> Option<Duration> {
    let (num, unit) = match v.strip_suffix("ms") {
        Some(n) => (n, 1e-3),
        None => v.strip_suffix('s').map_or((v, 1e-3), |n| (n, 1.0)),
    };
    Duration::try_from_secs_f64(num.parse::<f64>().ok()? * unit).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow() -> Flow {
        let mut f = Flow::new(1, Source::new("a", "A", SourceKind::Android), "POST", "https://api.dev/v1/login?x=1");
        f.status = Some(404);
        f.res_headers = vec![("content-type".into(), "application/json".into())];
        f.res_body = Body { raw: "{\"msg\":\"Không tìm thấy\"}".into(), wire_len: 12_000, ..Default::default() };
        f.timing.total = Some(Duration::from_millis(700));
        f
    }

    #[test]
    fn query_language() {
        let f = flow();
        let mut filter = Filter::default();
        for (q, expect) in [
            ("", true),
            ("LOGIN post", true),
            ("404", true),
            ("status:4xx", true),
            ("status:5xx", false),
            ("status:", true),
            ("host:api -login", false),
            ("method:get", false),
            ("type:json larger:10k", true),
            ("larger:1m", false),
            ("slower:500ms", true),
            ("slower:1s", false),
            ("body:\"không tìm\"", true),
            ("body:token", false),
            ("-body:token", true),
        ] {
            filter.text = q.into();
            assert_eq!(filter.matches_base(&f), expect, "{q}");
        }
    }

    #[test]
    fn tabs_and_hosts() {
        let f = flow();
        let mut filter = Filter { tab: KindTab::Errors, ..Default::default() };
        assert!(filter.matches_base(&f));
        filter.tab = KindTab::Media;
        assert!(!filter.matches_base(&f));
        let ms = time::Duration::milliseconds;
        filter.range = Some((f.started + ms(300), f.started + ms(400)));
        assert!(filter.matches_range(&f), "overlaps");
        filter.range = Some((f.started + ms(800), f.started + ms(900)));
        assert!(!filter.matches_range(&f));
        filter.hosts_off.insert("api.dev".into());
        filter.source = Some("a".into());
        assert!(!filter.matches_host(&f));
        filter.reset();
        assert!(!filter.is_active() && !filter.matches_host(&f), "hosts stay off");
        assert_eq!(filter.source.as_deref(), Some("a"));
    }
}
