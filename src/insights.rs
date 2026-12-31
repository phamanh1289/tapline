//! Finds patterns worth fixing in captured traffic.

use crate::i18n::{tl, tr};
use crate::body::{human_duration, human_size};
use crate::model::*;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

pub struct Endpoint {
    pub name: String,
    pub host: String,
    pub count: usize,
    pub errors: usize,
    pub average: Duration,
    /// 95% of calls were at least this fast.
    pub p95: Duration,
    pub bytes: u64,
}

pub struct Finding {
    pub serious: bool,
    pub title: String,
    pub detail: String,
    /// Filter text that shows the requests involved.
    pub filter: String,
}

/// `/v1/users/42/orders` and `/v1/users/43/orders` are the same endpoint.
pub fn template(path: &str) -> String {
    path.split('/').map(|s| if is_id(s) { "{id}" } else { s }).collect::<Vec<_>>().join("/")
}

pub fn is_id(s: &str) -> bool {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    !s.is_empty()
        && (digits == s.len()
            || (s.len() >= 16 && digits >= 3 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')))
}

fn relevant(f: &&Arc<Flow>) -> bool {
    f.method != "CONNECT" && !f.is_stream() && f.source.kind != SourceKind::Composer
}

pub fn endpoints(flows: &[Arc<Flow>]) -> Vec<Endpoint> {
    let mut groups: BTreeMap<(String, String), Vec<&Arc<Flow>>> = BTreeMap::new();
    for f in flows.iter().filter(relevant) {
        groups.entry((f.host.clone(), format!("{} {}", f.method, template(&f.path)))).or_default().push(f);
    }
    let mut out: Vec<Endpoint> = groups
        .into_iter()
        .map(|((host, name), list)| {
            let mut times: Vec<Duration> = list.iter().filter_map(|f| f.timing.total).collect();
            times.sort();
            let at = (times.len() * 95).div_ceil(100).saturating_sub(1);
            Endpoint {
                name,
                host,
                count: list.len(),
                errors: list.iter().filter(|f| f.is_error()).count(),
                average: times.iter().sum::<Duration>() / times.len().max(1) as u32,
                p95: times.get(at).copied().unwrap_or_default(),
                bytes: list.iter().map(|f| f.res_body.wire_len).sum(),
            }
        })
        .collect();
    // Where the most waiting happened comes first.
    out.sort_by_key(|e| std::cmp::Reverse(e.average * e.count as u32));
    out
}

pub fn findings(flows: &[Arc<Flow>]) -> Vec<Finding> {
    let list: Vec<&Arc<Flow>> = flows.iter().filter(relevant).collect();
    let mut out = vec![];
    failing(&list, &mut out);
    repeated(&list, &mut out);
    fan_out(&list, &mut out);
    slow(&list, &mut out);
    uncompressed(&list, &mut out);
    out.sort_by_key(|f| !f.serious);
    out
}

fn by_endpoint<'a>(list: &[&'a Arc<Flow>]) -> BTreeMap<(String, String, String), Vec<&'a Arc<Flow>>> {
    let mut map: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for f in list {
        map.entry((f.host.clone(), f.method.clone(), template(&f.path))).or_default().push(*f);
    }
    map
}

fn filter_for(host: &str, method: &str, path: &str) -> String {
    // The part before the first id is the longest text all calls share.
    format!("host:{host} method:{method} {}", path.split("{id}").next().unwrap_or(path)).to_lowercase()
}

fn failing(list: &[&Arc<Flow>], out: &mut Vec<Finding>) {
    for ((host, method, path), calls) in by_endpoint(list) {
        let bad: Vec<_> = calls.iter().filter(|f| f.is_error()).collect();
        let Some(last) = bad.last() else { continue };
        let what = match (&last.state, last.status) {
            (_, Some(_)) if !last.broken.is_empty() => last.broken.join(", "),
            (_, Some(s)) => format!("HTTP {s}"),
            (FlowState::Failed(e), _) => e.clone(),
            _ => continue,
        };
        out.push(Finding {
            serious: last.status.is_none_or(|s| s >= 500) || bad.len() == calls.len(),
            title: tr!("{} {} fails", method, path),
            detail: tr!("{} of {} calls failed. Last: {}", bad.len(), calls.len(), what),
            filter: filter_for(&host, &method, &path),
        });
    }
}

/// The same GET sent again before anything could have changed.
fn repeated(list: &[&Arc<Flow>], out: &mut Vec<Finding>) {
    let mut last: HashMap<(&str, &str), &Arc<Flow>> = HashMap::new();
    let mut extra: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for f in list.iter().filter(|f| f.method == "GET") {
        let key = (f.source.key.as_ref(), f.url.as_str());
        if let Some(prev) = last.insert(key, f)
            && f.started - prev.started < time::Duration::seconds(1)
        {
            *extra.entry(key).or_default() += 1;
        }
    }
    for ((_, url), n) in extra {
        let parts = split_url(url);
        out.push(Finding {
            serious: n >= 3,
            title: tr!("GET {} is sent {} times in a row", parts.path, n + 1),
            detail: tl("Identical requests within one second. Often a screen that loads twice or a missing cache.").into(),
            filter: filter_for(&parts.host, "GET", &parts.path),
        });
    }
}

/// Many calls that differ only in an id: usually one per list item.
fn fan_out(list: &[&Arc<Flow>], out: &mut Vec<Finding>) {
    for ((host, method, path), calls) in by_endpoint(list) {
        if !path.contains("{id}") {
            continue;
        }
        let window = time::Duration::seconds(3);
        let (mut start, mut best) = (0, 0);
        for end in 0..calls.len() {
            while calls[end].started - calls[start].started > window {
                start += 1;
            }
            let mut paths: Vec<&str> = calls[start..=end].iter().map(|f| f.path.as_str()).collect();
            paths.sort_unstable();
            paths.dedup();
            best = best.max(paths.len());
        }
        if best >= 5 {
            out.push(Finding {
                serious: best >= 10,
                title: tr!("{} {} is called once per item", method, path),
                detail: tr!("{} different ids within 3 seconds. One request that returns the list would be faster.", best),
                filter: filter_for(&host, &method, &path),
            });
        }
    }
}

fn slow(list: &[&Arc<Flow>], out: &mut Vec<Finding>) {
    for ((host, method, path), calls) in by_endpoint(list) {
        let worst = calls.iter().filter(|f| f.res_type() != ContentKind::EventStream).filter_map(|f| f.timing.total).max().unwrap_or_default();
        let wait: Duration = calls.iter().filter_map(|f| f.timing.ttfb).max().unwrap_or_default();
        if worst >= Duration::from_secs(1) {
            let cause = if wait * 10 >= worst * 7 { tl("Most of it is the server thinking.") } else { tl("Most of it is downloading.") };
            out.push(Finding {
                serious: worst >= Duration::from_secs(3),
                title: tr!("{} {} is slow", method, path),
                detail: tr!("Took up to {}. {}", human_duration(worst), cause),
                filter: filter_for(&host, &method, &path),
            });
        }
    }
}

fn uncompressed(list: &[&Arc<Flow>], out: &mut Vec<Finding>) {
    for ((host, method, path), calls) in by_endpoint(list) {
        let biggest = calls
            .iter()
            .filter(|f| matches!(f.res_type(), ContentKind::Json | ContentKind::Html | ContentKind::Script | ContentKind::Css | ContentKind::Xml))
            .filter(|f| header(&f.res_headers, "content-encoding").is_none() && f.source.kind != SourceKind::Imported)
            .map(|f| f.res_body.wire_len)
            .max()
            .unwrap_or(0);
        if biggest >= 50_000 {
            out.push(Finding {
                serious: false,
                title: tr!("{} {} is not compressed", method, path),
                detail: tr!("Sends {} as plain text. Turning on gzip usually cuts this by more than half.", human_size(biggest)),
                filter: filter_for(&host, &method, &path),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(id: u64, url: &str, at_ms: i64, took: u64) -> Arc<Flow> {
        let mut f = Flow::new(id, Source::new("a", "A", SourceKind::Android), "GET", url);
        f.started = time::OffsetDateTime::UNIX_EPOCH + time::Duration::milliseconds(at_ms);
        f.status = Some(200);
        f.state = FlowState::Done;
        f.timing = Timing { ttfb: Some(Duration::from_millis(took)), total: Some(Duration::from_millis(took)), ..Default::default() };
        f.res_headers = vec![("content-type".into(), "application/json".into())];
        Arc::new(f)
    }

    #[test]
    fn templates_ids_only() {
        assert_eq!(template("/v1/users/42/orders"), "/v1/users/{id}/orders");
        assert_eq!(template("/x/3f2504e0-4f89-11d3-9a0c-0305e82c3301"), "/x/{id}");
        assert_eq!(template("/v1/feed/decade"), "/v1/feed/decade");
    }

    #[test]
    fn finds_common_problems() {
        let mut list: Vec<_> = (0..6).map(|i| flow(i, &format!("https://a.dev/items/{i}"), i as i64 * 100, 50)).collect();
        list.push(flow(10, "https://a.dev/me", 0, 50));
        list.push(flow(11, "https://a.dev/me", 200, 50));
        list.push(flow(12, "https://a.dev/me", 9000, 50));
        list.push(flow(13, "https://a.dev/slow", 0, 3500));
        let mut big = (*flow(14, "https://a.dev/big", 0, 50)).clone();
        big.res_body.wire_len = 90_000;
        list.push(Arc::new(big));
        let mut bad = (*flow(15, "https://a.dev/bad", 0, 50)).clone();
        bad.status = Some(503);
        list.push(Arc::new(bad));
        let titles: Vec<_> = findings(&list).into_iter().map(|f| f.title).collect();
        for t in [
            "GET /items/{id} is called once per item",
            "GET /me is sent 2 times in a row",
            "GET /slow is slow",
            "GET /big is not compressed",
            "GET /bad fails",
        ] {
            assert!(titles.iter().any(|x| x == t), "missing {t}: {titles:?}");
        }
        assert_eq!(titles.len(), 5);
        let e = endpoints(&list);
        assert_eq!((e[0].name.as_str(), e.iter().find(|e| e.name.contains("{id}")).unwrap().count), ("GET /slow", 6));
    }
}
