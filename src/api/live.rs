//! What apps send right now, so the API client can use the same sign-in.
//!
//! Kept in memory only. A value is given out for the exact server it was sent to, never
//! for another one.

use crate::model::{Flow, Headers, SourceKind};
use std::sync::Arc;
use time::OffsetDateTime;

const SERVERS: usize = 200;

/// An Android emulator reaches this computer as 10.0.2.2, which means nothing outside of it.
pub fn from_emulator(url: &str) -> String {
    // The second one is Genymotion.
    for host in ["://10.0.2.2", "://10.0.3.2"] {
        if let Some((scheme, rest)) = url.split_once(host)
            && (rest.is_empty() || rest.starts_with([':', '/', '?']))
        {
            return format!("{scheme}://localhost{rest}");
        }
    }
    url.to_owned()
}

/// Scheme, host and port of an address, in lower case.
pub fn origin(url: &str) -> Option<String> {
    let url = from_emulator(url);
    let p = url.parse::<http::Uri>().ok()?;
    let scheme = p.scheme_str()?.to_ascii_lowercase();
    let port = p.port_u16().unwrap_or(if scheme == "https" { 443 } else { 80 });
    Some(format!("{scheme}://{}:{port}", p.host()?.to_ascii_lowercase()))
}

struct Value {
    name: String,
    value: String,
    at: OffsetDateTime,
}

struct Entry {
    origin: String,
    device: Arc<str>,
    at: OffsetDateTime,
    values: Vec<Value>,
}

#[derive(Default)]
pub struct Live {
    entries: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub value: String,
    pub device: Arc<str>,
    pub at: OffsetDateTime,
}

impl Live {
    /// Takes note of a request an app is sending.
    pub fn see(&mut self, f: &Flow) {
        if f.source.kind == SourceKind::Composer || f.method == "CONNECT" {
            return;
        }
        let Some(origin) = origin(&f.url) else { return };
        // Two apps on one phone can be signed in as different people.
        let device = f.source.label();
        let i = match self.entries.iter().position(|e| e.origin == origin && e.device == device) {
            Some(i) => i,
            None => {
                if self.entries.len() >= SERVERS
                    && let Some(old) = (0..self.entries.len()).min_by_key(|i| self.entries[*i].at) {
                    self.entries.swap_remove(old);
                }
                self.entries.push(Entry { origin, device, at: f.started, values: vec![] });
                self.entries.len() - 1
            }
        };
        let e = &mut self.entries[i];
        e.at = f.started;
        for (k, v) in f.req_headers.iter().filter(|(k, _)| !k.starts_with(':')) {
            match e.values.iter_mut().find(|x| x.name.eq_ignore_ascii_case(k)) {
                Some(x) => (x.value, x.at) = (v.clone(), f.started),
                None => e.values.push(Value { name: k.clone(), value: v.clone(), at: f.started }),
            }
        }
    }

    /// The server refused these credentials, so they are not offered again.
    pub fn refused(&mut self, url: &str, headers: &Headers) {
        let Some(origin) = origin(url) else { return };
        for e in self.entries.iter_mut().filter(|e| e.origin == origin) {
            e.values.retain(|x| !(crate::redact::is_secret(&x.name) && headers.iter().any(|(k, v)| k.eq_ignore_ascii_case(&x.name) && *v == x.value)));
        }
    }

    /// The latest value of a header sent to the server of `url`. An empty `device` means any.
    pub fn find(&self, url: &str, header: &str, device: &str) -> Option<Found> {
        let origin = origin(url)?;
        self.entries
            .iter()
            .filter(|e| e.origin == origin && (device.is_empty() || e.device.as_ref() == device))
            .filter_map(|e| e.values.iter().find(|x| x.name.eq_ignore_ascii_case(header)).map(|x| (e, x)))
            .max_by_key(|(_, x)| x.at)
            .map(|(e, x)| Found { value: x.value.clone(), device: e.device.clone(), at: x.at })
    }

    /// Whether an app has talked to the server of this address.
    pub fn knows(&self, url: &str) -> bool {
        origin(url).is_some_and(|o| self.entries.iter().any(|e| e.origin == o))
    }

    pub fn devices(&self) -> Vec<Arc<str>> {
        let mut list: Vec<_> = self.entries.iter().map(|e| e.device.clone()).collect();
        list.sort();
        list.dedup();
        list
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    fn flow(device: &str, url: &str, token: &str, at: i64) -> Flow {
        let mut f = Flow::new(1, Source::new(device, device, SourceKind::Android), "GET", url);
        f.req_headers = vec![("Authorization".into(), format!("Bearer {token}"))];
        f.started = OffsetDateTime::from_unix_timestamp(at).unwrap();
        f
    }

    #[test]
    fn gives_the_latest_value_to_the_same_server_only() {
        let mut l = Live::default();
        l.see(&flow("Pixel", "https://api.dev/a", "old", 1));
        l.see(&flow("Pixel", "https://API.dev:443/b?x=1", "new", 2));
        l.see(&flow("Galaxy", "https://api.dev/b", "other", 3));
        let get = |l: &Live, url: &str, d: &str| l.find(url, "authorization", d).map(|f| f.value);
        assert_eq!(get(&l, "https://api.dev/c", "Pixel").as_deref(), Some("Bearer new"));
        assert_eq!(get(&l, "https://api.dev/c", "").as_deref(), Some("Bearer other"));
        for url in ["http://api.dev/c", "https://api.dev.evil.com/c", "https://api.dev:8443/c", "https://api.dev@evil.com/c", "nonsense"] {
            assert_eq!(get(&l, url, ""), None, "{url}");
        }
        l.see(&flow("Emulator", "http://10.0.2.2:3000/b", "local", 4));
        assert_eq!(get(&l, "http://localhost:3000/c", "").as_deref(), Some("Bearer local"));
        assert_eq!(from_emulator("http://10.0.2.20/x"), "http://10.0.2.20/x");
        let f = flow("Galaxy", "https://api.dev/b", "other", 3);
        l.refused(&f.url, &f.req_headers);
        assert_eq!(get(&l, "https://api.dev/c", "").as_deref(), Some("Bearer new"));
        assert_eq!(l.devices().len(), 3);
    }
}
