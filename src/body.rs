//! Turning captured bytes into something readable.

use crate::i18n::tr;
use crate::model::{Body, ContentKind, Headers, header};
use serde_json::Value;
use std::io::Read;

/// Decompressed bodies are cut here so a compression bomb cannot exhaust memory.
pub const MAX_DECODED: usize = 64 * 1024 * 1024;

pub struct Decoded {
    pub data: Vec<u8>,
    pub note: Option<String>,
}

/// Undoes `Content-Encoding`. Falls back to raw bytes when decoding fails.
pub fn decode(body: &Body, headers: &Headers) -> Decoded {
    let encoding = header(headers, "content-encoding").unwrap_or("").to_ascii_lowercase();
    let mut data = body.raw.to_vec();
    let mut note = None;
    // Encodings are listed in the order they were applied, so undo them backwards.
    for enc in encoding.split(',').rev().map(str::trim).filter(|e| !e.is_empty() && *e != "identity") {
        let mut out = Vec::new();
        let result = match enc {
            "gzip" | "x-gzip" => read_capped(flate2::read::MultiGzDecoder::new(&data[..]), &mut out),
            "deflate" => {
                // Servers disagree on whether "deflate" has a zlib header.
                read_capped(flate2::read::ZlibDecoder::new(&data[..]), &mut out).or_else(|_| {
                    out.clear();
                    read_capped(flate2::read::DeflateDecoder::new(&data[..]), &mut out)
                })
            }
            "br" => read_capped(brotli::Decompressor::new(&data[..], 16 * 1024), &mut out),
            "zstd" => zstd::stream::read::Decoder::new(&data[..]).and_then(|d| read_capped(d, &mut out)),
            _ => {
                note = Some(tr!("Unknown encoding \"{}\", showing raw bytes", enc));
                break;
            }
        };
        match result {
            Ok(()) => data = out,
            // A truncated capture still decodes up to the cut.
            Err(_) if !out.is_empty() => {
                data = out;
                if !body.truncated {
                    note = Some(tr!("Incomplete {} data", enc));
                }
            }
            Err(e) if !data.is_empty() => {
                note = Some(tr!("Could not decode {}: {}", enc, e));
                break;
            }
            Err(_) => break,
        }
    }
    Decoded { data, note }
}

fn read_capped(r: impl Read, out: &mut Vec<u8>) -> std::io::Result<()> {
    r.take(MAX_DECODED as u64).read_to_end(out).map(|_| ())
}

/// Guesses the kind from the header first, then from the first bytes.
pub fn sniff(headers: &Headers, data: &[u8]) -> ContentKind {
    let declared = header(headers, "content-type").map_or(ContentKind::None, ContentKind::from_mime);
    if !matches!(declared, ContentKind::None | ContentKind::Other | ContentKind::Text) {
        return declared;
    }
    let first = data.iter().find(|b| !b.is_ascii_whitespace());
    match first {
        Some(b'{' | b'[') if serde_json::from_slice::<serde::de::IgnoredAny>(data).is_ok() => ContentKind::Json,
        _ if image::guess_format(data).is_ok() => ContentKind::Image,
        _ if declared == ContentKind::None && looks_like_text(data) => ContentKind::Text,
        _ => declared,
    }
}

pub fn looks_like_text(data: &[u8]) -> bool {
    let head = &data[..data.len().min(4096)];
    let valid = match std::str::from_utf8(head) {
        Ok(_) => true,
        // Allow a multi-byte character cut in half at the end of the sample.
        Err(e) => e.error_len().is_none(),
    };
    valid && !head.contains(&0)
}

/// Skips a byte order mark and the prefixes some servers put before JSON.
pub fn json_bytes(data: &[u8]) -> &[u8] {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    // Anti-hijacking prefix used by Google and Angular back ends.
    let data = data.strip_prefix(b")]}'").unwrap_or(data);
    data.strip_prefix(b",").unwrap_or(data)
}

pub fn parse_json(data: &[u8]) -> Option<Value> {
    serde_json::from_slice(json_bytes(data)).ok()
}

pub fn percent_decode(s: &str, plus_is_space: bool) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
                match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' if plus_is_space => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Decodes `a=1&b=2` from a query string or a form body.
pub fn parse_pairs(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k, true), percent_decode(v, true))
        })
        .collect()
}

#[derive(Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub data: Vec<u8>,
}

pub fn parse_multipart(content_type: &str, data: &[u8]) -> Option<Vec<Part>> {
    let boundary = content_type.split(';').find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.eq_ignore_ascii_case("boundary").then(|| v.trim_matches('"').to_owned())
    })?;
    let delim = format!("--{boundary}").into_bytes();
    let mut positions = vec![];
    let mut from = 0;
    while let Some(at) = find(&data[from..], &delim) {
        positions.push(from + at);
        from += at + delim.len();
    }
    let mut parts = vec![];
    for (i, &start) in positions.iter().enumerate() {
        let begin = start + delim.len();
        let end = positions.get(i + 1).copied().unwrap_or(data.len());
        let chunk = &data[begin..end];
        if chunk.starts_with(b"--") {
            break;
        }
        let chunk = chunk.strip_prefix(b"\r\n").unwrap_or(chunk);
        let Some(split) = find(chunk, b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&chunk[..split]).into_owned();
        let payload = &chunk[split + 4..];
        let payload = payload.strip_suffix(b"\r\n").unwrap_or(payload);
        let mut part = Part { name: String::new(), filename: None, content_type: None, data: payload.to_vec() };
        for line in head.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            if k.eq_ignore_ascii_case("content-type") {
                part.content_type = Some(v.trim().to_owned());
            } else if k.eq_ignore_ascii_case("content-disposition") {
                for attr in v.split(';').skip(1) {
                    let Some((k, v)) = attr.trim().split_once('=') else { continue };
                    let v = v.trim_matches('"').to_owned();
                    match k {
                        "name" => part.name = v,
                        "filename" => part.filename = Some(v),
                        _ => {}
                    }
                }
            }
        }
        parts.push(part);
    }
    Some(parts)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// GraphQL operation name, so `/graphql` rows can be told apart.
pub fn graphql_operation(data: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(data).ok()?;
    let first = v.as_array().and_then(|a| a.first()).unwrap_or(&v);
    let query = first.get("query")?.as_str()?;
    if let Some(name) = first.get("operationName").and_then(Value::as_str).filter(|n| !n.is_empty()) {
        return Some(name.to_owned());
    }
    let mut words = query.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty());
    match words.next()? {
        "query" | "mutation" | "subscription" => words.next().map(str::to_owned),
        _ => None,
    }
}

/// Header and claims of a JSON Web Token. The signature is not verified.
pub fn decode_jwt(token: &str) -> Option<(Value, Value)> {
    use base64::Engine;
    let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let mut it = token.trim().split('.');
    let (h, c) = (it.next()?, it.next()?);
    it.next()?;
    let part = |s: &str| serde_json::from_slice(&engine.decode(s.trim_end_matches('=')).ok()?).ok();
    Some((part(h)?, part(c)?))
}

pub fn human_size(n: u64) -> String {
    match n {
        0..1000 => format!("{n} B"),
        1000..1_000_000 => format!("{:.1} kB", n as f64 / 1e3),
        _ => format!("{:.1} MB", n as f64 / 1e6),
    }
}

pub fn human_duration(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1e3;
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else if ms < 60_000.0 {
        format!("{:.2} s", ms / 1e3)
    } else {
        format!("{:.0} min {:.0} s", (ms / 60e3).floor(), (ms % 60e3) / 1e3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn body(raw: Vec<u8>) -> Body {
        Body { wire_len: raw.len() as u64, raw: raw.into(), ..Default::default() }
    }
    fn enc(e: &str) -> Headers {
        vec![("Content-Encoding".into(), e.into())]
    }

    #[test]
    fn decodes_every_encoding() {
        let text = "Xin chào Việt Nam ".repeat(50).into_bytes();
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
        gz.write_all(&text).unwrap();
        assert_eq!(decode(&body(gz.finish().unwrap()), &enc("gzip")).data, text);
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
        z.write_all(&text).unwrap();
        assert_eq!(decode(&body(z.finish().unwrap()), &enc("deflate")).data, text);
        let mut d = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::default());
        d.write_all(&text).unwrap();
        assert_eq!(decode(&body(d.finish().unwrap()), &enc("deflate")).data, text);
        let mut br = vec![];
        brotli::CompressorWriter::new(&mut br, 4096, 5, 22).write_all(&text).unwrap();
        assert_eq!(decode(&body(br), &enc("br")).data, text);
        assert_eq!(decode(&body(zstd::encode_all(&text[..], 3).unwrap()), &enc("zstd")).data, text);
        let bad = decode(&body(b"plain".to_vec()), &enc("gzip"));
        assert_eq!(bad.data, b"plain");
        assert!(bad.note.is_some());
    }

    #[test]
    fn decodes_pairs() {
        assert_eq!(
            parse_pairs("q=H%C3%A0+N%E1%BB%99i&x=%zz&y&t=5%"),
            vec![
                ("q".into(), "Hà Nội".into()),
                ("x".into(), "%zz".into()),
                ("y".into(), "".into()),
                ("t".into(), "5%".into())
            ]
        );
    }

    #[test]
    fn reads_multipart() {
        let raw = b"--XX\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi\r\n--XX\r\nContent-Disposition: form-data; name=\"f\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n\x89PNG\r\n--XX--\r\n";
        let parts = parse_multipart("multipart/form-data; boundary=XX", raw).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].name.as_str(), &parts[0].data[..]), ("note", &b"hi"[..]));
        assert_eq!(parts[1].filename.as_deref(), Some("a.png"));
        assert_eq!(parts[1].data, b"\x89PNG");
    }

    #[test]
    fn names_graphql_operations() {
        assert_eq!(graphql_operation(br#"{"query":"mutation AddItem($a:Int){x}"}"#).as_deref(), Some("AddItem"));
        assert_eq!(graphql_operation(br#"{"operationName":"Feed","query":"{x}"}"#).as_deref(), Some("Feed"));
        assert_eq!(graphql_operation(br#"{"query":"search text"}"#), None);
    }

    #[test]
    fn reads_jwt() {
        let (h, c) = decode_jwt("eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiI0MiJ9.sig").unwrap();
        assert_eq!(h["alg"], "HS256");
        assert_eq!(c["sub"], "42");
        assert!(decode_jwt("not.a.jwt").is_none());
    }
}
