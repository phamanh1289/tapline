//! The structure of a JSON response, to notice when the server changes it.

use crate::i18n::{tl, tr};
use serde_json::Value;
use std::collections::BTreeMap;

const NULL: u8 = 1;
const BOOL: u8 = 2;
const NUMBER: u8 = 4;
const TEXT: u8 = 8;
const OBJECT: u8 = 16;
const LIST: u8 = 32;
/// Not present in every object.
const SOMETIMES: u8 = 64;
const TYPES: u8 = BOOL | NUMBER | TEXT | OBJECT | LIST;
const LIMIT: usize = 3000;

/// Kinds of value by path, such as `data.items[].id`.
pub type Shape = BTreeMap<String, u8>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drift {
    pub path: String,
    pub text: String,
}

#[derive(Default)]
struct Walk {
    kinds: Shape,
    objects: BTreeMap<String, usize>,
    /// Child path to its parent and how often it was there.
    seen: BTreeMap<String, (String, usize)>,
}

impl Walk {
    fn add(&mut self, path: String, v: &Value) {
        if self.kinds.len() >= LIMIT {
            return;
        }
        let kind = match v {
            Value::Null => NULL,
            Value::Bool(_) => BOOL,
            Value::Number(_) => NUMBER,
            Value::String(_) => TEXT,
            Value::Object(_) => OBJECT,
            Value::Array(_) => LIST,
        };
        *self.kinds.entry(path.clone()).or_default() |= kind;
        match v {
            Value::Array(list) => list.iter().for_each(|v| self.add(format!("{path}[]"), v)),
            Value::Object(map) => {
                // Objects keyed by id are lists in disguise: their keys come and go.
                let ids = !map.is_empty() && map.keys().all(|k| crate::insights::is_id(k));
                *self.objects.entry(path.clone()).or_default() += 1;
                for (k, v) in map {
                    let key = if ids { "*" } else { k };
                    let child = if path.is_empty() { key.to_owned() } else { format!("{path}.{key}") };
                    if !ids {
                        self.seen.entry(child.clone()).or_insert_with(|| (path.clone(), 0)).1 += 1;
                    }
                    self.add(child, v);
                }
            }
            _ => {}
        }
    }
}

pub fn of(v: &Value) -> Shape {
    let mut w = Walk::default();
    w.add(String::new(), v);
    for (child, (parent, times)) in &w.seen {
        if *times < w.objects[parent]
            && let Some(k) = w.kinds.get_mut(child) {
            *k |= SOMETIMES;
        }
    }
    w.kinds
}

fn names(kinds: u8) -> String {
    let all = [(BOOL, "true/false"), (NUMBER, "number"), (TEXT, "text"), (OBJECT, "object"), (LIST, "list")];
    all.iter().filter(|(k, _)| kinds & k != 0).map(|(_, n)| *n).collect::<Vec<_>>().join(" or ")
}

/// Whether the object that holds `path` is in the shape, so its absence means something.
fn parent_seen(path: &str, s: &Shape) -> bool {
    if path.is_empty() || path.ends_with("[]") || path.ends_with('*') {
        return false;
    }
    s.get(path.rsplit_once('.').map_or("", |(p, _)| p)).is_some_and(|k| k & OBJECT != 0)
}

/// What could break an app that was written for `old`. New fields are fine.
pub fn drift(old: &Shape, new: &Shape) -> Vec<Drift> {
    let mut out = vec![];
    for (path, was) in old {
        let text = match new.get(path) {
            None if was & SOMETIMES == 0 && parent_seen(path, new) => tl("is gone").to_owned(),
            None => continue,
            Some(is) => {
                let (before, now) = (was & TYPES, is & TYPES);
                if before != 0 && now & !before != 0 {
                    tr!("was {}, now {}", names(before), names(now))
                } else if is & NULL != 0 && was & NULL == 0 {
                    if now == 0 { tl("is null now").to_owned() } else { tl("is null in some items").to_owned() }
                } else if is & SOMETIMES != 0 && was & SOMETIMES == 0 {
                    tl("is missing in some items").to_owned()
                } else {
                    continue;
                }
            }
        };
        out.push(Drift { path: if path.is_empty() { tl("The response").into() } else { path.clone() }, text });
    }
    out
}

/// The shape to expect from now on: what is new, and what this response could not show.
pub fn adopt(old: &Shape, new: &Shape) -> Shape {
    let mut out = new.clone();
    for (path, was) in old {
        match new.get(path) {
            Some(is) => {
                let (before, now) = (was & TYPES, is & TYPES);
                let keep = if now & !before == 0 { *was } else { was & (NULL | SOMETIMES) };
                out.insert(path.clone(), is | keep);
            }
            None if was & SOMETIMES != 0 || !parent_seen(path, new) => drop(out.insert(path.clone(), *was)),
            None => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn told(old: &Shape, new: Value) -> Vec<String> {
        drift(old, &of(&new)).into_iter().map(|d| format!("{} {}", d.path, d.text)).collect()
    }

    #[test]
    fn tells_what_breaks_an_app() {
        let old = of(&json!({"code": 0, "data": {"items": [{"id": 1, "price": 5, "note": "a"}, {"id": 2, "price": 6}], "agent": {"name": "A"}}}));
        assert!(told(&old, json!({"code": 0, "data": {"items": [], "agent": {"name": "B"}, "extra": 1}})).is_empty());
        assert!(told(&old, json!({"code": 1, "data": {"items": [{"id": 3, "price": 5}], "agent": {"name": "B"}}})).is_empty(), "note was optional");
        assert_eq!(
            told(&old, json!({"code": 0, "data": {"items": [{"id": "x", "price": null}, {"id": "y", "price": 1}, {"id": "z"}]}})),
            ["data.agent is gone", "data.items[].id was number, now text", "data.items[].price is null in some items"]
        );
        assert_eq!(told(&old, json!([])), ["The response was object, now list"]);
        assert_eq!(told(&old, json!({"code": 0, "data": null})), ["data is null now"]);
    }

    #[test]
    fn remembers_what_a_response_could_not_show() {
        let old = of(&json!({"items": [{"id": 1}], "a": 1, "gone": 1}));
        let next = adopt(&old, &of(&json!({"items": [], "a": null, "b": 2})));
        assert!(told(&next, json!({"items": [], "a": null, "b": 1})).is_empty(), "accepted");
        assert!(told(&next, json!({"items": [], "a": 3, "b": 1})).is_empty());
        assert_eq!(told(&next, json!({"items": [{"id": "x"}], "a": 1, "b": 1})), ["items[].id was number, now text"]);
        // Changing from number to text forgets the number.
        let next = adopt(&of(&json!({"p": 1})), &of(&json!({"p": "1"})));
        assert_eq!(told(&next, json!({"p": 1})), ["p was text, now number"]);
    }

    #[test]
    fn keys_that_are_ids_are_not_fields() {
        let old = of(&json!({"by_id": {"1201": {"n": 1}, "1202": {"n": 2}}}));
        assert!(told(&old, json!({"by_id": {"9": {"n": 1}}})).is_empty());
    }
}
