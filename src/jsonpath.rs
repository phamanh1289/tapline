//! Paths such as `data.items[0].name`, `data.items[*].price` or `["odd key"]`.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Key(String),
    Index(usize),
    /// Every element of an array.
    All,
}

pub fn parse(path: &str) -> Option<Vec<Step>> {
    let mut steps = vec![];
    let mut rest = path.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('[') {
            if r.starts_with('"') {
                // Let serde find the end of the quoted key.
                let mut it = serde_json::Deserializer::from_str(r).into_iter::<String>();
                let key = it.next()?.ok()?;
                rest = r[it.byte_offset()..].strip_prefix(']')?;
                steps.push(Step::Key(key));
            } else {
                let (n, r) = r.split_once(']')?;
                steps.push(if n == "*" { Step::All } else { Step::Index(n.trim().parse().ok()?) });
                rest = r;
            }
            continue;
        }
        let r = if steps.is_empty() { rest } else { rest.strip_prefix('.')? };
        let end = r.find(['.', '[']).unwrap_or(r.len());
        if end == 0 {
            return None;
        }
        steps.push(Step::Key(r[..end].to_owned()));
        rest = &r[end..];
    }
    Some(steps)
}

/// Replaces every value the path points at and returns how many there were.
pub fn set(root: &mut Value, steps: &[Step], new: &Value) -> usize {
    let Some((step, rest)) = steps.split_first() else {
        *root = new.clone();
        return 1;
    };
    match step {
        Step::All => root.as_array_mut().map_or(0, |a| a.iter_mut().map(|v| set(v, rest, new)).sum()),
        Step::Index(i) => root.get_mut(i).map_or(0, |v| set(v, rest, new)),
        // The last key may be missing: adding a field is a useful test too.
        Step::Key(k) if rest.is_empty() => root.as_object_mut().map_or(0, |o| {
            o.insert(k.clone(), new.clone());
            1
        }),
        Step::Key(k) => root.get_mut(k).map_or(0, |v| set(v, rest, new)),
    }
}

pub fn get<'a>(root: &'a Value, steps: &[Step]) -> Vec<&'a Value> {
    let Some((step, rest)) = steps.split_first() else { return vec![root] };
    match step {
        Step::All => root.as_array().into_iter().flatten().flat_map(|v| get(v, rest)).collect(),
        Step::Index(i) => root.get(i).map(|v| get(v, rest)).unwrap_or_default(),
        Step::Key(k) => root.get(k).map(|v| get(v, rest)).unwrap_or_default(),
    }
}

/// What the user typed as a value: JSON if it parses, otherwise a plain string.
pub fn parse_value(text: &str) -> Value {
    serde_json::from_str(text.trim()).unwrap_or_else(|_| Value::from(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_sets() {
        assert_eq!(
            parse("a.b[2][*][\"x.y\"].c"),
            Some(vec![Step::Key("a".into()), Step::Key("b".into()), Step::Index(2), Step::All, Step::Key("x.y".into()), Step::Key("c".into())])
        );
        for bad in ["a..b", "a[", "a[x]", ".a", "a b[\"]"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
        let mut v = json!({"items": [{"p": 1}, {"p": 2}], "n": 1});
        assert_eq!(set(&mut v, &parse("items[*].p").unwrap(), &json!(9)), 2);
        assert_eq!(set(&mut v, &parse("items[5].p").unwrap(), &json!(9)), 0);
        assert_eq!(set(&mut v, &parse("extra").unwrap(), &parse_value("hi")), 1);
        assert_eq!(v, json!({"items": [{"p": 9}, {"p": 9}], "n": 1, "extra": "hi"}));
        assert_eq!(get(&v, &parse("items[*].p").unwrap()).len(), 2);
        assert_eq!((parse_value("true"), parse_value("12"), parse_value("a b")), (json!(true), json!(12), json!("a b")));
    }
}
