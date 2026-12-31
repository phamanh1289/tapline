//! Traffic rules: mock, block, delay, redirect or change headers without touching app code.

use crate::i18n::tl;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub enabled: bool,
    pub name: String,
    /// Empty means any method.
    pub method: String,
    /// See [`url_matches`].
    pub pattern: String,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Mock { status: u16, headers: String, body: String },
    Block,
    Delay { ms: u64 },
    /// Sends the request to another origin, keeping path and query.
    Redirect { target: String },
    SetHeader { name: String, value: String },
    /// Replaces a value inside a JSON response.
    EditJson { path: String, value: String },
    /// Holds the request or response until the user lets it go.
    Pause { request: bool, response: bool },
}

impl Action {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Mock { .. } => tl("Mock response"),
            Self::Block => tl("Block"),
            Self::Delay { .. } => tl("Delay"),
            Self::Redirect { .. } => tl("Redirect to server"),
            Self::SetHeader { .. } => tl("Set request header"),
            Self::EditJson { .. } => tl("Change response value"),
            Self::Pause { .. } => tl("Pause and edit"),
        }
    }
    pub fn defaults() -> [Action; 7] {
        [
            Self::Mock {
                status: 200,
                headers: "Content-Type: application/json".into(),
                body: "{\n  \"ok\": true\n}".into(),
            },
            Self::Block,
            Self::Delay { ms: 2000 },
            Self::Redirect { target: "http://localhost:3000".into() },
            Self::SetHeader { name: "X-Debug".into(), value: "1".into() },
            Self::EditJson { path: "data.items[*].status".into(), value: "\"sold\"".into() },
            Self::Pause { request: false, response: true },
        ]
    }
}

impl Default for Rule {
    fn default() -> Self {
        let [mock, ..] = Action::defaults();
        Self { enabled: true, name: tl("New rule").into(), method: String::new(), pattern: String::new(), action: mock }
    }
}

/// What an assistant did to the rules.
#[derive(Clone, Debug)]
pub enum RuleChange {
    Add(Rule),
    /// Holds the [`Rule::id`].
    Remove(String),
}

impl RuleChange {
    pub fn apply(&self, rules: &mut Vec<Rule>) {
        match self {
            Self::Add(r) => rules.push(r.clone()),
            Self::Remove(id) => rules.retain(|r| r.id() != *id),
        }
    }
}

impl Rule {
    /// Made from the content, so a rule that was edited meanwhile is never mistaken for
    /// the one that was listed. Turning a rule on or off keeps it.
    pub fn id(&self) -> String {
        use sha2::Digest;
        let text = serde_json::to_vec(&(&self.name, &self.method, &self.pattern, &self.action)).unwrap_or_default();
        sha2::Sha256::digest(text).iter().take(5).map(|b| format!("{b:02x}")).collect()
    }

    pub fn matches(&self, method: &str, url: &str) -> bool {
        self.enabled
            && !self.pattern.trim().is_empty()
            && (self.method.is_empty() || self.method.eq_ignore_ascii_case(method))
            && url_matches(self.pattern.trim(), url)
    }

    /// Explains why a rule cannot work, or `None` when it is fine.
    pub fn problem(&self) -> Option<String> {
        if self.pattern.trim().is_empty() {
            return Some(tl("Enter part of a URL to match").into());
        }
        match &self.action {
            Action::Mock { status, .. } if !(200..=599).contains(status) => {
                Some(tl("Status must be between 200 and 599").into())
            }
            Action::Redirect { target } => match target.parse::<http::Uri>() {
                Ok(u) if matches!(u.scheme_str(), Some("http" | "https")) && u.host().is_some() => None,
                _ => Some(tl("Enter a server like http://localhost:3000").into()),
            },
            Action::SetHeader { name, value } => (http::HeaderName::try_from(name.as_str()).is_err()
                || http::HeaderValue::try_from(value.as_str()).is_err())
            .then(|| tl("Header name or value has invalid characters").into()),
            Action::EditJson { path, .. } => {
                crate::jsonpath::parse(path).is_none_or(|p| p.is_empty()).then(|| tl("Enter a path like data.items[0].name").into())
            }
            Action::Pause { request: false, response: false } => Some(tl("Choose when to pause").into()),
            _ => None,
        }
    }
}

/// Case-insensitive match of part of the URL. A pattern with `*` must cover the whole URL,
/// and a full address matches only itself, with any query.
pub fn url_matches(pattern: &str, url: &str) -> bool {
    let (p, u) = (pattern.to_ascii_lowercase(), url.to_ascii_lowercase());
    if !p.contains('*') {
        if p.contains("://") {
            return u == p || (!p.contains('?') && u.split('?').next() == Some(&p));
        }
        return u.contains(&p);
    }
    let pieces: Vec<&str> = p.split('*').collect();
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    if u.len() < first.len() + last.len() || !u.starts_with(first) || !u.ends_with(last) {
        return false;
    }
    let mut rest = &u[first.len()..u.len() - last.len()];
    for piece in &pieces[1..pieces.len() - 1] {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    true
}

/// Matches `example.com`, `*.example.com` (which also covers the bare domain).
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let (p, h) = (pattern.trim().to_ascii_lowercase(), host.to_ascii_lowercase());
    match p.strip_prefix("*.") {
        Some(base) => h == base || h.strip_suffix(base).is_some_and(|r| r.ends_with('.')),
        None => !p.is_empty() && p == h,
    }
}

pub fn parse_header_lines(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_patterns() {
        let u = "https://api.example.vn/v2/Listings?page=1";
        assert!(url_matches("/v2/listings", u));
        assert!(url_matches("https://*.example.vn/*/listings*", u));
        assert!(!url_matches("https://*.example.vn/listings", u));
        assert!(!url_matches("ab*ba", "aba"));
        assert!(url_matches("*", u));
        assert!(url_matches("https://api.example.vn/v2/listings", u));
        assert!(!url_matches("https://api.example.vn/v2", u), "a full address does not cover others below it");
        assert!(!url_matches("https://api.example.vn/v2/listings?page=2", u));
    }

    #[test]
    fn host_patterns() {
        assert!(host_matches("*.google.com", "play.google.com"));
        assert!(host_matches("*.google.com", "google.com"));
        assert!(!host_matches("*.google.com", "notgoogle.com"));
        assert!(!host_matches("", "x"));
    }

    #[test]
    fn validates() {
        let mut r = Rule { pattern: "x".into(), ..Default::default() };
        assert!(r.problem().is_none());
        r.action = Action::Redirect { target: "localhost:3000".into() };
        assert!(r.problem().is_some());
    }
}
