//! Reads a pasted cURL command, such as the one browsers and API docs offer.

use crate::proxy::RequestSpec;

pub fn parse(text: &str) -> Option<RequestSpec> {
    let words = split(text)?;
    let mut it = words.into_iter().peekable();
    if it.next()? != "curl" {
        return None;
    }
    let mut spec = RequestSpec::default();
    let (mut data, mut get, mut json) = (vec![], false, false);
    while let Some(w) = it.next() {
        // Split `--name=value` and `-XPOST` into flag and value.
        let (flag, attached) = match w.strip_prefix("--") {
            Some(long) => long.split_once('=').map_or((w.clone(), None), |(n, v)| (format!("--{n}"), Some(v.to_owned()))),
            None if w.starts_with('-') && w.len() > 2 && "XHdubeAFoxm".contains(w.as_bytes()[1] as char) => {
                (w[..2].to_owned(), Some(w[2..].to_owned()))
            }
            None => (w.clone(), None),
        };
        let mut value = || attached.clone().or_else(|| it.next()).unwrap_or_default();
        match flag.as_str() {
            "-X" | "--request" => spec.method = value(),
            "-H" | "--header" => {
                if let Some((k, v)) = value().split_once(':') {
                    spec.headers.push((k.trim().into(), v.trim().into()));
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" | "--data-urlencode" => data.push(value()),
            "--json" => {
                data.push(value());
                json = true;
            }
            "-u" | "--user" => {
                use base64::Engine;
                let encoded = base64::engine::general_purpose::STANDARD.encode(value());
                spec.headers.push(("Authorization".into(), format!("Basic {encoded}")));
            }
            "-b" | "--cookie" => spec.headers.push(("Cookie".into(), value())),
            "-A" | "--user-agent" => spec.headers.push(("User-Agent".into(), value())),
            "-e" | "--referer" => spec.headers.push(("Referer".into(), value())),
            "-G" | "--get" => get = true,
            "-I" | "--head" => spec.method = "HEAD".into(),
            "--url" => spec.url = value(),
            // Options with a value that does not change the request itself.
            "-o" | "--output" | "-x" | "--proxy" | "-m" | "--max-time" | "--connect-timeout" | "--cacert" | "-F" | "--form" | "-w" => {
                value();
            }
            f if f.starts_with('-') => {}
            url => spec.url = url.to_owned(),
        }
    }
    if spec.url.is_empty() {
        return None;
    }
    if !spec.url.contains("://") {
        spec.url = format!("http://{}", spec.url);
    }
    let body = data.join("&");
    if get && !body.is_empty() {
        spec.url.push(if spec.url.contains('?') { '&' } else { '?' });
        spec.url.push_str(&body);
    } else if !body.is_empty() {
        if crate::model::header(&spec.headers, "content-type").is_none() {
            let mime = if json { "application/json" } else { "application/x-www-form-urlencoded" };
            spec.headers.push(("Content-Type".into(), mime.into()));
        }
        spec.body = body.into();
    }
    if spec.method.is_empty() {
        spec.method = if spec.body.is_empty() { "GET" } else { "POST" }.into();
    }
    Some(spec)
}

/// Shell word splitting: quotes, `$'...'`, backslashes and line continuations.
fn split(text: &str) -> Option<Vec<String>> {
    let (mut out, mut cur, mut open) = (vec![], String::new(), false);
    let mut c = text.trim().chars().peekable();
    while let Some(ch) = c.next() {
        match ch {
            '\\' => match c.next() {
                Some('\n') => {}
                Some('\r') => drop(c.next_if_eq(&'\n')),
                Some(x) => {
                    cur.push(x);
                    open = true;
                }
                None => {}
            },
            '$' if c.peek() == Some(&'\'') => {
                c.next();
                open = true;
                loop {
                    match c.next()? {
                        '\'' => break,
                        '\\' => match c.next()? {
                            'n' => cur.push('\n'),
                            't' => cur.push('\t'),
                            'r' => cur.push('\r'),
                            'u' => {
                                let hex: String = c.by_ref().take(4).collect();
                                cur.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('\u{fffd}'));
                            }
                            x => cur.push(x),
                        },
                        x => cur.push(x),
                    }
                }
            }
            '\'' => {
                open = true;
                loop {
                    match c.next()? {
                        '\'' => break,
                        x => cur.push(x),
                    }
                }
            }
            '"' => {
                open = true;
                loop {
                    match c.next()? {
                        '"' => break,
                        '\\' => match c.next()? {
                            x @ ('"' | '\\' | '$' | '`') => cur.push(x),
                            '\n' => {}
                            x => cur.extend(['\\', x]),
                        },
                        x => cur.push(x),
                    }
                }
            }
            x if x.is_whitespace() => {
                if open {
                    out.push(std::mem::take(&mut cur));
                    open = false;
                }
            }
            x => {
                cur.push(x);
                open = true;
            }
        }
    }
    if open {
        out.push(cur);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn reads_common_forms() {
        let s = parse("curl -XPUT 'https://a.dev/x' \\\n  -H 'Accept: */*' --data-raw $'{\"n\":\"it\\'s\\u00e9\"}' --compressed").unwrap();
        assert_eq!((s.method.as_str(), s.url.as_str(), &s.body[..]), ("PUT", "https://a.dev/x", "{\"n\":\"it'sé\"}".as_bytes()));
        assert_eq!(header(&s.headers, "accept"), Some("*/*"));
        let s = parse("curl -G a.dev/s -d q=1 --data b=2").unwrap();
        assert_eq!((s.method.as_str(), s.url.as_str()), ("GET", "http://a.dev/s?q=1&b=2"));
        let s = parse("curl --json '{}' \"https://a.dev/$x\" -o out.txt -u me:pw").unwrap();
        assert_eq!((s.method.as_str(), header(&s.headers, "content-type")), ("POST", Some("application/json")));
        assert_eq!(header(&s.headers, "authorization"), Some("Basic bWU6cHc="));
        assert!(parse("wget x").is_none() && parse("curl 'open").is_none() && parse("curl -s").is_none());
    }

    #[test]
    fn round_trips_our_own_export() {
        let mut f = Flow::new(1, Source::new("a", "A", SourceKind::Android), "PATCH", "https://a.dev/x?a=1&b='2'");
        f.req_headers = vec![("x-a".into(), "it's".into()), ("content-type".into(), "text/plain".into())];
        f.req_body.raw = "line1\nline '2' $HOME".into();
        let s = parse(&crate::export::curl(&f)).unwrap();
        assert_eq!((s.method, s.url, s.headers, s.body), (f.method, f.url, f.req_headers, f.req_body.raw));
    }
}
