//! Checks that every matching response of an app has to pass.

use crate::api::{Answer, Check, Part, Rule};
use crate::model::*;
use crate::rules::url_matches;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub enabled: bool,
    /// Empty means any method.
    #[serde(default)]
    pub method: String,
    /// Like the address of a rule.
    pub pattern: String,
    pub check: Check,
}

impl Watch {
    pub fn new(pattern: &str, part: Part, name: &str, rule: Rule, value: &str) -> Self {
        Self { enabled: true, method: String::new(), pattern: pattern.into(), check: Check { part, name: name.into(), rule, value: value.into() } }
    }

    pub fn applies(&self, f: &Flow) -> bool {
        self.enabled
            && !self.pattern.trim().is_empty()
            && (!self.check.name.trim().is_empty() || !self.check.part.needs_name())
            && (self.method.is_empty() || self.method.eq_ignore_ascii_case(&f.method))
            && url_matches(self.pattern.trim(), &f.url)
    }
}

/// What is wrong with a finished response. Requests without a response have failed already.
pub fn broken(list: &[Watch], f: &Flow) -> Vec<String> {
    if f.method == "CONNECT" || f.is_stream() || f.status.is_none() || f.state != FlowState::Done || f.source.key.as_ref() == crate::proxy::API_SOURCE {
        return vec![];
    }
    let mut due = list.iter().filter(|w| w.applies(f)).peekable();
    if due.peek().is_none() {
        return vec![];
    }
    let answer = Answer::new(f);
    // A preflight or an image has no "code" to look at.
    let json = f.res_type() == ContentKind::Json;
    due.filter(|w| w.check.part != Part::Json || json).map(|w| answer.check(&w.check, &w.check.value)).filter(|o| !o.ok).map(|o| o.text).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_responses_that_break_a_check() {
        let mut f = Flow::new(1, Source::new("a", "a", SourceKind::Android), "GET", "https://a.dev/v1/items");
        (f.state, f.status) = (FlowState::Done, Some(200));
        f.res_headers = vec![("content-type".into(), "application/json".into())];
        f.res_body.raw = r#"{"code":12,"message":"no"}"#.into();
        f.timing.total = Some(std::time::Duration::from_millis(1500));
        let list = [
            Watch::new("/v1/", Part::Json, "code", Rule::Equals, "0"),
            Watch::new("/v1/", Part::Time, "", Rule::Below, "1000"),
            Watch::new("/v1/", Part::Status, "", Rule::Below, "400"),
            Watch::new("/v2/", Part::Json, "code", Rule::Equals, "0"),
            Watch { enabled: false, ..Watch::new("/v1/", Part::Json, "x", Rule::Exists, "") },
        ];
        assert_eq!(broken(&list, &f), ["code is 0 (got 12)", "Time (ms) is below 1000 (got 1500)"]);
        f.res_headers[0].1 = "image/png".into();
        assert_eq!(broken(&list, &f).len(), 1);
    }
}
