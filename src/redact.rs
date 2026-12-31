//! Hides credentials before traffic leaves the app: bug reports and AI assistants.

use crate::body::{parse_json, parse_pairs};
use crate::model::Headers;
use serde_json::Value;

pub const HIDDEN: &str = "[hidden]";

/// Names that hold secrets, whether as a header, a JSON key or a form field.
pub fn is_secret(name: &str) -> bool {
    let n: String = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    const PARTS: [&str; 12] = [
        "password", "passwd", "token", "secret", "apikey", "authorization", "cookie", "privatekey", "credential", "session",
        "signature", "passcode",
    ];
    const WHOLE: [&str; 9] = ["pwd", "pin", "otp", "cvv", "cvc", "auth", "jwt", "sid", "cardnumber"];
    PARTS.iter().any(|p| n.contains(p)) || WHOLE.contains(&n.as_str())
}

fn is_jwt(s: &str) -> bool {
    s.starts_with("eyJ") && s.matches('.').count() == 2
}

pub fn headers(list: &Headers) -> Headers {
    list.iter().map(|(k, v)| (k.clone(), if is_secret(k) || is_jwt(v) { HIDDEN.into() } else { v.clone() })).collect()
}

pub fn json(v: &mut Value) {
    match v {
        Value::Object(m) => {
            for (k, v) in m.iter_mut() {
                // Keep null and containers so the shape stays readable.
                if is_secret(k) && (v.is_string() || v.is_number()) {
                    *v = HIDDEN.into();
                } else {
                    json(v);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(json),
        Value::String(s) if is_jwt(s) => *v = HIDDEN.into(),
        _ => {}
    }
}

/// Redacts JSON or form text. JSON comes back formatted.
pub fn body(text: &str, is_form: bool) -> String {
    if let Some(mut v) = parse_json(text.as_bytes()).filter(|v| v.is_object() || v.is_array()) {
        json(&mut v);
        return serde_json::to_string_pretty(&v).unwrap_or_default();
    }
    if is_form { query(text) } else { text.to_owned() }
}

fn query(q: &str) -> String {
    let secret = |p: &&str| parse_pairs(p).first().is_some_and(|(k, v)| is_secret(k) || is_jwt(v));
    q.split('&')
        .map(|p| if secret(&p) { format!("{}={HIDDEN}", p.split('=').next().unwrap_or(p)) } else { p.to_owned() })
        .collect::<Vec<_>>()
        .join("&")
}

pub fn url(u: &str) -> String {
    match u.split_once('?') {
        Some((base, q)) => format!("{base}?{}", query(q)),
        None => u.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_credentials_everywhere() {
        let h = headers(&vec![
            ("Authorization".into(), "Bearer x".into()),
            ("X-Api-Key".into(), "k".into()),
            ("accept".into(), "json".into()),
        ]);
        assert_eq!(h.iter().map(|h| h.1.as_str()).collect::<Vec<_>>(), [HIDDEN, HIDDEN, "json"]);
        let out = body(r#"{"user":"anh","data":[{"accessToken":"abc","refresh_token":null,"pin":1234,"spinner":"ok"}],"x":"eyJa.b.c"}"#, false);
        for gone in ["abc", "1234", "eyJa"] {
            assert!(!out.contains(gone), "{gone} in {out}");
        }
        assert!(out.contains("anh") && out.contains("\"ok\"") && out.contains("null"));
        assert_eq!(body("user=anh&otp=99", true), format!("user=anh&otp={HIDDEN}"));
        assert_eq!(url("https://a.dev/x?a=1&api_key=zz"), format!("https://a.dev/x?a=1&api_key={HIDDEN}"));
    }
}
