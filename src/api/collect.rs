//! Turns captured traffic into a collection.

use crate::i18n::tl;
use super::*;
use crate::insights::{is_id, template};
use crate::model::{ContentKind, FlowState, SourceKind};
use crate::redact::is_secret;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Calls of an app to its server, leaving out pages, pictures and the like.
fn is_api(f: &Flow) -> bool {
    use ContentKind::*;
    let kind = f.res_type();
    !matches!(f.method.as_str(), "CONNECT" | "OPTIONS" | "HEAD")
        && !f.is_ws
        && f.source.kind != SourceKind::Composer
        && f.state == FlowState::Done
        && f.status.is_some_and(|s| s != 404 && !(300..400).contains(&s))
        && !matches!(kind, Html | Css | Script | Image | Font | Media)
        && (matches!(kind, Json | Xml) || f.method != "GET")
}

/// Same endpoint, whatever the ids are.
fn key(f: &Flow) -> (String, String, String, String) {
    (live::origin(&f.url).unwrap_or_default(), f.method.clone(), template(&f.path), f.operation.clone().unwrap_or_default())
}

/// Servers with the number of endpoints seen, most first, and whether they look like the app's own.
pub fn servers(flows: &[Arc<Flow>]) -> Vec<(String, usize, bool)> {
    let mut map: BTreeMap<String, BTreeSet<_>> = BTreeMap::new();
    for f in flows.iter().filter(|f| is_api(f)) {
        let k = key(f);
        map.entry(k.0.clone()).or_default().insert(k);
    }
    let mut list: Vec<_> = map.into_iter().map(|(o, set)| (o, set.len(), false)).collect();
    list.sort_by_key(|(_, n, _)| std::cmp::Reverse(*n));
    let domain = |o: &str| {
        let host = o.split("://").nth(1).unwrap_or("").split(':').next().unwrap_or("").to_owned();
        let parts: Vec<&str> = host.split('.').collect();
        parts[parts.len().saturating_sub(2)..].join(".")
    };
    let main = list.first().map(|(o, ..)| domain(o)).unwrap_or_default();
    list.iter_mut().for_each(|(o, _, own)| *own = domain(o) == main);
    list
}

/// An origin as people write it, without the usual port.
pub fn short(origin: &str) -> &str {
    let usual = if origin.starts_with("https") { ":443" } else { ":80" };
    origin.strip_suffix(usual).unwrap_or(origin)
}

/// `listings` and `listing-items` become `listing_id` and `listing_item_id`.
fn id_name(before: &str) -> String {
    let s: String = before.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    let s = s.trim_matches('_');
    let one = match s.strip_suffix("ies") {
        Some(x) => format!("{x}y"),
        None => s.strip_suffix('s').filter(|x| x.len() > 2 && !x.ends_with('s')).unwrap_or(s).to_owned(),
    };
    if one.is_empty() { "id".into() } else { format!("{one}_id") }
}

/// Replaces passwords and tokens by variables of the same name.
fn hide(v: &mut Value, found: &mut BTreeSet<String>) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|v| hide(v, found)),
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                match v {
                    Value::String(s) if is_secret(k) && !s.is_empty() => {
                        found.insert(k.clone());
                        *s = format!("{{{{{k}}}}}");
                    }
                    v => hide(v, found),
                }
            }
        }
        _ => {}
    }
}

fn hide_pairs(list: &mut [Pair], found: &mut BTreeSet<String>) {
    for p in list.iter_mut().filter(|p| !p.file && !p.value.is_empty() && is_secret(&p.key)) {
        found.insert(p.key.clone());
        p.value = format!("{{{{{}}}}}", p.key);
    }
}

pub struct Collected {
    pub folder: Folder,
    pub variables: Vec<Pair>,
}

/// One request per endpoint, grouped by the first word of the path. No token or password
/// ends up in the result.
pub fn collect(flows: &[Arc<Flow>], origins: &[String]) -> Collected {
    let mut groups: BTreeMap<_, Vec<&Arc<Flow>>> = BTreeMap::new();
    for f in flows.iter().filter(|f| is_api(f)) {
        let k = key(f);
        if origins.contains(&k.0) {
            groups.entry(k).or_default().push(f);
        }
    }
    let mut variables: Vec<Pair> = vec![];
    let mut hosts: Vec<(&String, String)> = vec![];
    for o in origins {
        let label: String = o.split("://").nth(1).unwrap_or("").split(['.', ':']).next().unwrap_or("").replace('-', "_");
        let mut name = if hosts.is_empty() { "host".to_owned() } else { format!("host_{label}") };
        while hosts.iter().any(|(_, n)| *n == name) {
            name.push('2');
        }
        variables.push(Pair::new(&name, short(o)));
        hosts.push((o, name));
    }

    let mut secrets = BTreeSet::new();
    let mut ids: BTreeMap<String, String> = BTreeMap::new();
    let mut root = Folder::default();
    let mut signed_in = 0;
    let mut out: Vec<(String, Request)> = vec![];
    for ((origin, ..), list) in groups {
        let good = |f: &&&Arc<Flow>| (f.status.is_some_and(|s| s < 300), f.rule.is_none(), !f.req_body.truncated && !f.req_body.evicted, f.id);
        let Some(f) = list.iter().max_by_key(good) else { continue };
        let mut r = Request::from_flow(f);
        let auth = header(&f.req_headers, "authorization").is_some();
        signed_in += auth as usize;
        r.auth = Auth { kind: if auth { AuthKind::Inherit } else { AuthKind::None }, ..Default::default() };
        r.headers.retain(|h| {
            let k = h.key.to_ascii_lowercase();
            !["authorization", "user-agent", "cache-control", "pragma", "traceparent", "tracestate", "baggage", "origin", "referer"].contains(&k.as_str())
                && !["sec-", "if-", "x-b3-", "sentry-", "proxy-"].iter().any(|p| k.starts_with(p))
        });
        for h in r.headers.iter_mut().filter(|h| is_secret(&h.key)) {
            h.value = format!("{{{{$app.{}}}}}", h.key);
        }
        hide_pairs(&mut r.params, &mut secrets);
        hide_pairs(&mut r.body.form, &mut secrets);
        if r.body.kind == BodyKind::Json
            && let Some(mut v) = parse_json(r.body.text.as_bytes()) {
            hide(&mut v, &mut secrets);
            r.body.text = serde_json::to_string_pretty(&v).unwrap_or_default();
        }

        let mut before = "";
        let mut path = vec![];
        for s in f.path.split('/') {
            path.push(if is_id(s) {
                let name = id_name(before);
                ids.insert(name.clone(), s.to_owned());
                format!("{{{{{name}}}}}")
            } else {
                s.to_owned()
            });
            before = s;
        }
        let host = hosts.iter().find(|(o, _)| **o == origin).map_or("host", |(_, n)| n);
        r.url = format!("{{{{{host}}}}}{}", path.join("/"));

        let version = |s: &str| s.strip_prefix('v').is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.'));
        let words: Vec<&str> = f.path.split('/').filter(|s| !s.is_empty() && !version(s) && !["api", "rest"].contains(s)).collect();
        r.name = match &f.operation {
            Some(o) => o.clone(),
            None if words.is_empty() => f.path.clone(),
            None => words.iter().map(|s| if is_id(s) { ":id" } else { s }).collect::<Vec<_>>().join("/"),
        };
        for s in list.iter().filter(|f| f.rule.is_none() && f.status.is_some_and(|s| s < 300)) {
            if let Some(v) = parse_json(&decode(&s.res_body, &s.res_headers).data) {
                r.shape = shape::adopt(&r.shape, &shape::of(&v));
            }
        }
        let group = words.iter().find(|s| !is_id(s)).map_or(tl("Other").to_owned(), |s| {
            let s = s.replace(['-', '_'], " ");
            let mut c = s.chars();
            c.next().map(|a| a.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        });
        out.push((group, r));
    }
    if signed_in > 0 {
        root.auth = Auth { kind: AuthKind::Live, ..Default::default() };
    }
    out.sort_by(|a, b| (&a.0, &a.1.name).cmp(&(&b.0, &b.1.name)));
    for (group, r) in out {
        match root.folders.last_mut().filter(|f| f.name == group) {
            Some(f) => f.requests.push(r),
            None => root.folders.push(Folder { name: group, requests: vec![r], ..Default::default() }),
        }
    }
    variables.extend(ids.into_iter().map(|(k, v)| Pair::new(k, v)));
    variables.extend(secrets.into_iter().map(|k| Pair { secret: true, ..Pair::new(k, "") }));
    Collected { folder: root, variables }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn flow(id: u64, method: &str, url: &str, auth: bool, req: &str, res: &str) -> Arc<Flow> {
        let mut f = Flow::new(id, Source::new("p", "Pixel", SourceKind::Android), method, url);
        f.req_headers = vec![("X-Api-Key".into(), "KEY".into()), ("Accept-Encoding".into(), "gzip".into()), ("X-App".into(), "3.1".into())];
        if auth {
            f.req_headers.push(("Authorization".into(), "Bearer SECRET".into()));
        }
        f.req_body.raw = req.to_owned().into();
        f.res_headers = vec![("content-type".into(), "application/json".into())];
        f.res_body.raw = res.to_owned().into();
        (f.status, f.state) = (Some(200), FlowState::Done);
        Arc::new(f)
    }

    #[test]
    fn builds_a_collection_without_secrets() {
        let flows = [
            flow(1, "POST", "https://api.dev/v1/auth/login", false, r#"{"phone":"09","password":"SECRET"}"#, r#"{"token":"SECRET"}"#),
            flow(2, "GET", "https://api.dev/v1/listings?page=1", true, "", r#"{"items":[{"id":1}]}"#),
            flow(3, "GET", "https://api.dev/v1/listings?page=2", true, "", r#"{"items":[{"id":2,"n":1}]}"#),
            flow(4, "GET", "https://api.dev/v1/listings/12/photos/77", true, "", "[]"),
            flow(5, "GET", "https://api.dev/v1/listings/13/photos/78", true, "", "[]"),
            flow(6, "POST", "https://track.ads.com/e", false, "{}", "{}"),
        ];
        let list = servers(&flows);
        assert_eq!(list, [("https://api.dev:443".to_owned(), 3, true), ("https://track.ads.com:443".to_owned(), 1, false)]);
        let c = collect(&flows, &[list[0].0.clone()]);
        let names: Vec<_> = c.folder.folders.iter().map(|f| (f.name.as_str(), f.requests.iter().map(|r| r.url.as_str()).collect::<Vec<_>>())).collect();
        assert_eq!(names, [("Auth", vec!["{{host}}/v1/auth/login"]), ("Listings", vec!["{{host}}/v1/listings", "{{host}}/v1/listings/{{listing_id}}/photos/{{photo_id}}"])]);
        assert!(!serde_json::to_string(&c.folder).unwrap().contains("SECRET"));
        assert!(!format!("{:?}", c.variables).contains("SECRET"));
        let login = &c.folder.folders[0].requests[0];
        assert_eq!((login.auth.kind, c.folder.auth.kind), (AuthKind::None, AuthKind::Live));
        assert!(login.body.text.contains(r#""password": "{{password}}""#), "{}", login.body.text);
        assert_eq!(login.headers, [Pair::new("X-Api-Key", "{{$app.X-Api-Key}}"), Pair::new("X-App", "3.1")]);
        let vars: Vec<_> = c.variables.iter().map(|p| (p.key.as_str(), p.value.as_str(), p.secret)).collect();
        assert_eq!(vars, [("host", "https://api.dev", false), ("listing_id", "13", false), ("photo_id", "78", false), ("password", "", true)]);

        // Doing it again adds only what is new.
        let mut lib = Library::default();
        let id = lib.add_collection(Folder { name: "App".into(), ..c.folder });
        let more = [flow(7, "GET", "https://api.dev/v1/profile", true, "", "{}"), flows[1].clone()];
        assert_eq!(lib.merge(id, collect(&more, &[list[0].0.clone()]).folder), 1);
        assert_eq!(lib.folder(id).unwrap().count(), 4);
    }
}
