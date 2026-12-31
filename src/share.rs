//! Rules and checks in a file that can be given to someone else.

use crate::i18n::{tl, tr};
use crate::rules::Rule;
use crate::watch::Watch;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Shared {
    /// Marks the file as one of ours.
    tapline: u32,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    checks: Vec<Watch>,
}

pub fn export(rules: &[Rule], checks: &[Watch]) -> String {
    // What the app gets for a test is over in a moment and means nothing to others.
    let rules = rules.iter().filter(|r| !r.name.starts_with(crate::api::variants::PREFIX)).cloned().collect();
    serde_json::to_string_pretty(&Shared { tapline: 1, rules, checks: checks.to_vec() }).unwrap_or_default()
}

/// Adds what is not there yet and returns how much that was. New rules are off, because they
/// change what apps receive.
pub fn import(text: &str, rules: &mut Vec<Rule>, checks: &mut Vec<Watch>) -> Result<(usize, usize), String> {
    let new: Shared = serde_json::from_str(text).map_err(|e| tr!("This is not a file with rules and checks: {}", e))?;
    if new.tapline != 1 {
        return Err(tl("This file comes from a newer version of Tapline. Update first").into());
    }
    let before = (rules.len(), checks.len());
    for r in new.rules {
        let r = Rule { enabled: false, ..r };
        if !rules.iter().any(|x| Rule { enabled: false, ..x.clone() } == r) {
            rules.push(r);
        }
    }
    for c in new.checks {
        if !checks.iter().any(|x| Watch { enabled: c.enabled, ..x.clone() } == c) {
            checks.push(c);
        }
    }
    Ok((rules.len() - before.0, checks.len() - before.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Part, Rule as Is};

    #[test]
    fn gives_rules_and_checks_to_someone_else() {
        let rule = Rule { name: "No listings".into(), pattern: "/v1/items".into(), ..Default::default() };
        let test = Rule { name: format!("{}Empty", crate::api::variants::PREFIX), ..rule.clone() };
        let check = Watch::new("/v1/", Part::Json, "code", Is::Equals, "0");
        let file = export(&[rule.clone(), test], std::slice::from_ref(&check));
        let (mut rules, mut checks) = (vec![], vec![]);
        assert_eq!(import(&file, &mut rules, &mut checks), Ok((1, 1)));
        assert!(!rules[0].enabled && rules[0].name == "No listings" && checks == [check]);
        assert_eq!(import(&file, &mut rules, &mut checks), Ok((0, 0)), "nothing twice");
        assert!(import(r#"{"log":{}}"#, &mut rules, &mut checks).is_err());
        assert!(import(r#"{"tapline":2}"#, &mut rules, &mut checks).unwrap_err().contains("newer"));
    }
}
