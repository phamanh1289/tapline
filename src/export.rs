//! Turning a captured request into code.

use crate::body::{decode, looks_like_text};
use crate::model::*;
use serde_json::{Map, Value};
use std::fmt::Write;

fn skip_header(name: &str) -> bool {
    // Recreated by whichever client replays the request.
    ["host", "content-length", "connection", "proxy-connection", "accept-encoding"]
        .iter()
        .any(|h| name.eq_ignore_ascii_case(h))
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn curl(f: &Flow) -> String {
    let mut out = format!("curl {}", sh_quote(&f.url));
    let has_body = !f.req_body.raw.is_empty();
    if !(f.method == "GET" && !has_body || f.method == "POST" && has_body) {
        let _ = write!(out, " \\\n  -X {}", f.method);
    }
    for (k, v) in f.req_headers.iter().filter(|(k, _)| !skip_header(k)) {
        let _ = write!(out, " \\\n  -H {}", sh_quote(&format!("{k}: {v}")));
    }
    if header(&f.req_headers, "accept-encoding").is_some() {
        out.push_str(" \\\n  --compressed");
    }
    if has_body {
        let raw = &f.req_body.raw;
        if looks_like_text(raw) && std::str::from_utf8(raw).is_ok() {
            let _ = write!(out, " \\\n  --data-raw {}", sh_quote(&String::from_utf8_lossy(raw)));
        } else {
            out.push_str(" \\\n  --data-binary @body.bin");
        }
    }
    out
}

fn kt_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn okhttp(f: &Flow) -> String {
    let mut out = String::new();
    let decoded = decode(&f.req_body, &f.req_headers).data;
    let mime = header(&f.req_headers, "content-type");
    let needs_body = matches!(f.method.as_str(), "POST" | "PUT" | "PATCH");
    let body = if !decoded.is_empty() || needs_body {
        let text = String::from_utf8_lossy(&decoded);
        let media = mime.map_or("null".into(), |m| format!("{}.toMediaType()", kt_string(m)));
        let _ = writeln!(out, "val body = {}\n    .toRequestBody({media})\n", kt_string(&text));
        "body"
    } else {
        "null"
    };
    let _ = writeln!(out, "val request = Request.Builder()\n    .url({})", kt_string(&f.url));
    for (k, v) in &f.req_headers {
        if !skip_header(k) && !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("content-encoding") {
            let _ = writeln!(out, "    .addHeader({}, {})", kt_string(k), kt_string(v));
        }
    }
    let _ = write!(out, "    .method({}, {body})\n    .build()\n\nclient.newCall(request).execute().use {{ response ->\n    println(response.body?.string())\n}}", kt_string(&f.method));
    out
}

/// Kotlin data classes (kotlinx.serialization) that fit a JSON document.
pub fn kotlin_classes(root_name: &str, v: &Value) -> String {
    let mut classes: Vec<(String, String)> = vec![];
    let ty = kotlin_type(root_name, v, &mut classes);
    let mut out = String::from("import kotlinx.serialization.SerialName\nimport kotlinx.serialization.Serializable\n");
    if v.is_array() {
        let _ = write!(out, "\n// Root type: {ty}\n");
    }
    for (_, code) in classes.iter().rev() {
        let _ = write!(out, "\n{code}");
    }
    out
}

fn kotlin_type(name: &str, v: &Value, classes: &mut Vec<(String, String)>) -> String {
    match v {
        Value::Null => "JsonElement?".into(),
        Value::Bool(_) => "Boolean".into(),
        Value::Number(n) if n.is_f64() => "Double".into(),
        Value::Number(n) => if n.as_i64().is_some_and(|n| i32::try_from(n).is_ok()) { "Int" } else { "Long" }.into(),
        Value::String(_) => "String".into(),
        Value::Array(items) => {
            format!("List<{}>", merged_type(&singular(name), items, classes))
        }
        Value::Object(o) => kotlin_class(name, &[o], classes),
    }
}

/// One type that covers every sample; differing scalars fall back to JsonElement.
fn merged_type(name: &str, samples: &[Value], classes: &mut Vec<(String, String)>) -> String {
    let nullable = samples.iter().any(Value::is_null);
    let present: Vec<&Value> = samples.iter().filter(|v| !v.is_null()).collect();
    let suffix = if nullable { "?" } else { "" };
    let Some(first) = present.first() else {
        return if nullable { "JsonElement?".into() } else { "JsonElement".into() };
    };
    let base = if present.iter().all(|v| v.is_object()) {
        let maps: Vec<&Map<String, Value>> = present.iter().filter_map(|v| v.as_object()).collect();
        kotlin_class(name, &maps, classes)
    } else if present.iter().all(|v| v.is_array()) {
        let all: Vec<Value> = present.iter().filter_map(|v| v.as_array()).flatten().cloned().collect();
        kotlin_type(name, &Value::Array(all), classes)
    } else {
        let mut types: Vec<String> = present.iter().map(|v| if v.is_object() || v.is_array() { "?".into() } else { kotlin_type(name, v, classes) }).collect();
        types.sort();
        types.dedup();
        match types.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            [one] if one != "?" => one.to_owned(),
            ["Int", "Long"] => "Long".into(),
            ["Double", "Int"] | ["Double", "Int", "Long"] | ["Double", "Long"] => "Double".into(),
            _ => "JsonElement".into(),
        }
    };
    let _ = first;
    format!("{base}{suffix}")
}

fn kotlin_class(name: &str, samples: &[&Map<String, Value>], classes: &mut Vec<(String, String)>) -> String {
    if samples.iter().all(|s| s.is_empty()) {
        return "JsonObject".into();
    }
    let mut keys: Vec<&String> = vec![];
    for s in samples {
        for k in s.keys() {
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    let mut unique = name.to_owned();
    let mut n = 2;
    while classes.iter().any(|(c, _)| *c == unique) {
        unique = format!("{name}{n}");
        n += 1;
    }
    let slot = classes.len();
    classes.push((unique.clone(), String::new()));
    // Nested classes are emitted after their parent: the caller prints in reverse.
    let mut nested = vec![];
    std::mem::swap(classes, &mut nested);
    let mut code = format!("@Serializable\ndata class {unique}(\n");
    for key in keys {
        let values: Vec<Value> = samples.iter().filter_map(|s| s.get(key)).cloned().collect();
        let optional = values.len() < samples.len();
        let mut ty = merged_type(&pascal(key), &values, &mut nested);
        if optional && !ty.ends_with('?') {
            ty.push('?');
        }
        let default = if ty.ends_with('?') { " = null" } else { "" };
        let prop = camel(key);
        if prop != *key {
            let _ = writeln!(code, "    @SerialName({})", kt_string(key));
        }
        let _ = writeln!(code, "    val {}: {ty}{default},", escape_keyword(&prop));
    }
    code.push_str(")\n");
    nested[slot].1 = code;
    std::mem::swap(classes, &mut nested);
    unique
}

fn words(s: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut prev_lower = false;
    for c in s.chars() {
        if !c.is_alphanumeric() {
            prev_lower = false;
            out.push(String::new());
            continue;
        }
        if out.is_empty() || (c.is_uppercase() && prev_lower) {
            out.push(String::new());
        }
        prev_lower = c.is_lowercase() || c.is_numeric();
        if let Some(w) = out.last_mut() {
            w.push(c);
        }
    }
    out.retain(|w| !w.is_empty());
    out
}

fn pascal(s: &str) -> String {
    let p: String = words(s)
        .iter()
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
        })
        .collect();
    if p.is_empty() || p.starts_with(|c: char| c.is_numeric()) { format!("Field{p}") } else { p }
}

fn camel(s: &str) -> String {
    let p = pascal(s);
    let mut c = p.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn escape_keyword(s: &str) -> String {
    const KEYWORDS: [&str; 28] = [
        "as", "break", "class", "continue", "do", "else", "false", "for", "fun", "if", "in", "interface", "is", "null",
        "object", "package", "return", "super", "this", "throw", "true", "try", "typealias", "typeof", "val", "var",
        "when", "while",
    ];
    if KEYWORDS.contains(&s) { format!("`{s}`") } else { s.to_owned() }
}

/// TypeScript interfaces that fit a JSON document.
pub fn typescript(root_name: &str, v: &Value) -> String {
    let mut out: Vec<(String, String)> = vec![];
    let ty = ts_type(root_name, &[v], &mut out);
    let mut text = if out.first().is_some_and(|(n, _)| *n == ty) { String::new() } else { format!("export type {root_name} = {ty};\n\n") };
    text.push_str(&out.into_iter().map(|(_, code)| code).collect::<Vec<_>>().join("\n"));
    text
}

fn ts_type(name: &str, samples: &[&Value], out: &mut Vec<(String, String)>) -> String {
    let mut types: Vec<String> = vec![];
    let objects: Vec<&Map<String, Value>> = samples.iter().filter_map(|v| v.as_object()).collect();
    let arrays: Vec<&Value> = samples.iter().filter_map(|v| v.as_array()).flatten().collect();
    if !objects.is_empty() {
        types.push(ts_interface(name, &objects, out));
    }
    if samples.iter().any(|v| v.is_array()) {
        let item = if arrays.is_empty() { "unknown".into() } else { ts_type(&singular(name), &arrays, out) };
        types.push(if item.contains(' ') { format!("({item})[]") } else { format!("{item}[]") });
    }
    for (is, ty) in [(Value::is_string as fn(&Value) -> bool, "string"), (Value::is_number, "number"), (Value::is_boolean, "boolean"), (Value::is_null, "null")] {
        if samples.iter().any(|v| is(v)) {
            types.push(ty.into());
        }
    }
    types.join(" | ")
}

fn ts_interface(name: &str, samples: &[&Map<String, Value>], out: &mut Vec<(String, String)>) -> String {
    let mut unique = name.to_owned();
    let mut n = 2;
    while out.iter().any(|(c, _)| *c == unique) {
        unique = format!("{name}{n}");
        n += 1;
    }
    let slot = out.len();
    out.push((unique.clone(), String::new()));
    let mut keys: Vec<&String> = vec![];
    for k in samples.iter().flat_map(|s| s.keys()) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    let mut code = format!("export interface {unique} {{\n");
    for k in keys {
        let values: Vec<&Value> = samples.iter().filter_map(|s| s.get(k)).collect();
        let optional = if values.len() < samples.len() { "?" } else { "" };
        let ty = ts_type(&pascal(k), &values, out);
        let plain = k.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$') && !k.starts_with(|c: char| c.is_numeric()) && !k.is_empty();
        let key = if plain { k.clone() } else { Value::from(k.as_str()).to_string() };
        let _ = writeln!(code, "  {key}{optional}: {ty};");
    }
    code.push_str("}\n");
    out[slot].1 = code;
    unique
}

fn singular(name: &str) -> String {
    name.strip_suffix("ies").map(|s| format!("{s}y"))
        .or_else(|| name.strip_suffix('s').filter(|s| s.len() > 2 && !s.ends_with('s')).map(str::to_owned))
        .unwrap_or_else(|| format!("{name}Item"))
}

/// Class name guessed from the last meaningful path segment.
pub fn class_name_for(f: &Flow) -> String {
    let seg = f.path.split('/').rev().find(|s| s.chars().any(char::is_alphabetic) && s.len() < 40).unwrap_or("");
    let base = pascal(f.operation.as_deref().unwrap_or(seg.split('.').next().unwrap_or("")));
    if base == "Field" { "ApiResponse".into() } else { format!("{base}Response") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flow(method: &str, body: &str) -> Flow {
        let mut f = Flow::new(1, Source::new("a", "A", SourceKind::Android), method, "https://api.dev/v1/user-orders?q='x'");
        f.req_headers = vec![("host".into(), "api.dev".into()), ("content-type".into(), "application/json".into())];
        f.req_body = Body { raw: body.to_owned().into(), ..Default::default() };
        f
    }

    #[test]
    fn curl_round_trips_through_a_shell() {
        let cmd = curl(&flow("PUT", "{\"name\":\"it's $HOME\"}")).replacen("curl", "printf '%s\\n'", 1);
        let out = std::process::Command::new("sh").args(["-c", &cmd]).output().unwrap();
        let lines = String::from_utf8(out.stdout).unwrap();
        assert_eq!(
            lines.lines().collect::<Vec<_>>(),
            ["https://api.dev/v1/user-orders?q='x'", "-X", "PUT", "-H", "content-type: application/json", "--data-raw", "{\"name\":\"it's $HOME\"}"]
        );
    }

    #[test]
    fn okhttp_escapes_templates() {
        let code = okhttp(&flow("POST", "{\"a\":\"$b\"}"));
        assert!(code.contains(r#"val body = "{\"a\":\"\$b\"}""#), "{code}");
        assert!(code.contains(".method(\"POST\", body)"));
        assert!(okhttp(&flow("GET", "")).contains(".method(\"GET\", null)"));
    }

    #[test]
    fn generates_typescript() {
        let v = json!({"user_id": 1, "x-y": null, "items": [{"id": 1, "tag": "a"}, {"id": null}], "none": [], "mix": [1, "a"]});
        assert_eq!(
            typescript("FeedResponse", &v),
            "export interface FeedResponse {\n  user_id: number;\n  \"x-y\": null;\n  items: Item[];\n  none: unknown[];\n  mix: (string | number)[];\n}\n\nexport interface Item {\n  id: number | null;\n  tag?: string;\n}\n"
        );
        assert!(typescript("Feed", &json!([{"a": true}])).starts_with("export type Feed = FeedItem[];"));
    }

    #[test]
    fn generates_kotlin() {
        let v = json!({"user_id": 1, "class": "a", "total": 99999999999i64, "categories": [
            {"id": 1, "price": 1}, {"id": 2, "price": 1.5, "note": "x"}], "meta": {}, "gone": null});
        let code = kotlin_classes("OrderResponse", &v);
        for part in [
            "@SerialName(\"user_id\")\n    val userId: Int,",
            "val `class`: String,",
            "val total: Long,",
            "val categories: List<Category>,",
            "val price: Double,",
            "val note: String? = null,",
            "val meta: JsonObject,",
            "val gone: JsonElement? = null,",
        ] {
            assert!(code.contains(part), "missing {part} in\n{code}");
        }
        assert_eq!(class_name_for(&flow("GET", "")), "UserOrdersResponse");
    }
}
