//! Reading collections made with other tools, and writing one they can all read.

use crate::i18n::{tl, tr};
use super::*;
use serde_json::json;

#[derive(Debug, Default)]
pub struct Imported {
    pub collections: Vec<Folder>,
    pub environments: Vec<Environment>,
}

/// Recognizes Postman and Hoppscotch collections and environments, and OpenAPI or Swagger in JSON.
pub fn import(text: &str) -> Result<Imported, String> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
        let yaml = text.trim_start().starts_with("openapi:") || text.trim_start().starts_with("swagger:");
        if yaml { tl("This is an OpenAPI file in YAML. Export it as JSON and import that").to_owned() } else { tr!("This is not a JSON file: {}", e) }
    })?;
    let mut out = Imported::default();
    // Postman wraps files from its API in an extra object.
    let v = v.get("collection").filter(|c| c.get("item").is_some()).cloned().unwrap_or(v);
    if v.get("openapi").is_some() || v.get("swagger").is_some() {
        open_api(&v, &mut out);
    } else if v.get("item").is_some() {
        let mut f = postman_folder(&v);
        f.name = text_of(&v["info"]["name"]);
        let variables = pairs(&v["variable"], "disabled", true);
        if !variables.is_empty() {
            out.environments.push(Environment { name: f.name.clone(), variables, ..Default::default() });
        }
        out.collections.push(f);
    } else if v.get("values").is_some_and(Value::is_array) {
        let variables = pairs(&v["values"], "enabled", false);
        out.environments.push(Environment { name: text_of(&v["name"]), variables, ..Default::default() });
    } else {
        // Hoppscotch exports either one thing or a list of them.
        for one in v.as_array().map_or(std::slice::from_ref(&v), Vec::as_slice) {
            if one.get("requests").is_some() || one.get("folders").is_some() {
                out.collections.push(hoppscotch_folder(one));
            } else if one.get("variables").is_some_and(Value::is_array) {
                let variables = one["variables"].as_array().into_iter().flatten().map(|p| {
                    let value = ["currentValue", "value", "initialValue"].iter().map(|k| text_of(&p[*k])).find(|v| !v.is_empty());
                    Pair { secret: p["secret"] == true, ..Pair::new(text_of(&p["key"]), braces(&value.unwrap_or_default())) }
                });
                out.environments.push(Environment { name: text_of(&one["name"]), variables: variables.collect(), ..Default::default() });
            }
        }
    }
    if out.collections.is_empty() && out.environments.is_empty() {
        return Err(tl("Tapline reads Postman and Hoppscotch collections and environments, and OpenAPI in JSON. This file is something else").into());
    }
    for e in &mut out.environments {
        e.production = super::sounds_like_production(&e.name);
    }
    for f in &mut out.collections {
        if f.name.is_empty() {
            f.name = tl("Imported").into();
        }
    }
    Ok(out)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// Hoppscotch writes variables as `<<name>>`.
fn braces(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((before, after)) = rest.split_once("<<") {
        out.push_str(before);
        match after.split_once(">>") {
            Some((name, r)) if !name.is_empty() && !name.contains([' ', '<', '\n']) => {
                out += &format!("{{{{{name}}}}}");
                rest = r;
            }
            _ => {
                out.push_str("<<");
                rest = after;
            }
        }
    }
    out + rest
}

/// Rows of `{key, value}`. `flag` names the field that switches one off (or on, with `off` false).
fn pairs(v: &Value, flag: &str, off: bool) -> Vec<Pair> {
    list(v)
        .map(|p| Pair {
            on: if off { p[flag] != true } else { p[flag] != false },
            secret: p["type"] == "secret",
            file: p["type"] == "file",
            ..Pair::new(text_of(&p["key"]), if p["type"] == "file" { text_of(&p["src"]) } else { text_of(&p["value"]) })
        })
        .collect()
}

// -- Postman ------------------------------------------------------------------------------

fn postman_folder(v: &Value) -> Folder {
    let mut f = Folder { name: text_of(&v["name"]), auth: postman_auth(&v["auth"]), ..Default::default() };
    for item in list(&v["item"]) {
        if item.get("item").is_some() {
            f.folders.push(postman_folder(item));
        } else {
            f.requests.push(postman_request(item));
        }
    }
    f
}

fn postman_auth(v: &Value) -> Auth {
    let kind = v["type"].as_str().unwrap_or("");
    // Newer files hold a list of key and value, older ones an object.
    let field = |name: &str| match &v[kind] {
        Value::Array(a) => a.iter().find(|p| p["key"] == name).map(|p| text_of(&p["value"])).unwrap_or_default(),
        o => text_of(&o[name]),
    };
    let mut a = Auth::default();
    match kind {
        "bearer" => (a.kind, a.token) = (AuthKind::Bearer, field("token")),
        "basic" => (a.kind, a.user, a.password) = (AuthKind::Basic, field("username"), field("password")),
        "apikey" => (a.kind, a.key, a.value, a.in_query) = (AuthKind::ApiKey, field("key"), field("value"), field("in") == "query"),
        "noauth" => a.kind = AuthKind::None,
        _ => {}
    }
    a
}

fn postman_request(item: &Value) -> Request {
    let r = &item["request"];
    let mut out = Request { name: text_of(&item["name"]), auth: postman_auth(&r["auth"]), ..Default::default() };
    if let Value::String(url) = r {
        out.url = url.clone();
        out.split_query();
        return out;
    }
    out.method = r["method"].as_str().unwrap_or("GET").to_owned();
    let url = if r["url"].is_string() { &r["url"] } else { &r["url"]["raw"] };
    out.url = text_of(url);
    let query = pairs(&r["url"]["query"], "disabled", true);
    if query.is_empty() {
        out.split_query();
    } else {
        out.url = out.url.split('?').next().unwrap_or("").to_owned();
        out.params = query;
    }
    for v in list(&r["url"]["variable"]) {
        // Path variables are written `/:id`.
        let (name, value) = (text_of(&v["key"]), text_of(&v["value"]));
        let new = if value.is_empty() { format!("{{{{{name}}}}}") } else { value };
        out.url = out.url.split('/').map(|s| if s == format!(":{name}") { new.as_str() } else { s }).collect::<Vec<_>>().join("/");
    }
    out.headers = pairs(&r["header"], "disabled", true);
    let b = &r["body"];
    match b["mode"].as_str().unwrap_or("") {
        "raw" => {
            out.body.text = text_of(&b["raw"]);
            let language = b["options"]["raw"]["language"].as_str().unwrap_or("");
            let json = language == "json" || (language.is_empty() && out.body.text.trim_start().starts_with(['{', '[']));
            out.body.kind = if json { BodyKind::Json } else if language == "xml" { BodyKind::Xml } else { BodyKind::Text };
        }
        "urlencoded" => (out.body.kind, out.body.form) = (BodyKind::Form, pairs(&b["urlencoded"], "disabled", true)),
        "formdata" => (out.body.kind, out.body.form) = (BodyKind::Multipart, pairs(&b["formdata"], "disabled", true)),
        "file" => (out.body.kind, out.body.file) = (BodyKind::File, text_of(&b["file"]["src"])),
        "graphql" => (out.body.kind, out.body.text, out.body.variables) = (BodyKind::GraphQl, text_of(&b["graphql"]["query"]), text_of(&b["graphql"]["variables"])),
        _ => {}
    }
    out
}

/// A Postman v2.1 collection, which Postman, Hoppscotch, Insomnia and Bruno all read.
pub fn postman(f: &Folder) -> Value {
    let mut v = postman_item(f);
    v["info"] = json!({"name": f.name, "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"});
    v
}

fn postman_item(f: &Folder) -> Value {
    let items: Vec<Value> = f.folders.iter().map(postman_item).chain(f.requests.iter().map(|r| {
        let rows = |p: &[Pair]| p.iter().filter(|p| !p.is_blank()).map(|p| match p.file {
            true => json!({"key": p.key, "type": "file", "src": p.value, "disabled": !p.on}),
            false => json!({"key": p.key, "value": p.value, "disabled": !p.on}),
        }).collect::<Vec<_>>();
        let query = rows(&r.params);
        let shown: Vec<String> = r.params.iter().filter(|p| p.on && !p.key.is_empty()).map(|p| format!("{}={}", p.key, p.value)).collect();
        let raw = if shown.is_empty() { r.url.clone() } else { format!("{}?{}", r.url, shown.join("&")) };
        let b = &r.body;
        let body = match b.kind {
            BodyKind::None => Value::Null,
            BodyKind::Json | BodyKind::Text | BodyKind::Xml => {
                let language = match b.kind { BodyKind::Json => "json", BodyKind::Xml => "xml", _ => "text" };
                json!({"mode": "raw", "raw": b.text, "options": {"raw": {"language": language}}})
            }
            BodyKind::Form => json!({"mode": "urlencoded", "urlencoded": rows(&b.form)}),
            BodyKind::Multipart => json!({"mode": "formdata", "formdata": rows(&b.form)}),
            BodyKind::File => json!({"mode": "file", "file": {"src": b.file}}),
            BodyKind::GraphQl => json!({"mode": "graphql", "graphql": {"query": b.text, "variables": b.variables}}),
        };
        let mut request = json!({"method": r.method, "header": rows(&r.headers), "url": {"raw": raw, "query": query}});
        if !body.is_null() {
            request["body"] = body;
        }
        add_auth(&mut request, &r.auth);
        json!({"name": r.title(), "request": request})
    })).collect();
    let mut v = json!({"name": f.name, "item": items});
    add_auth(&mut v, &f.auth);
    v
}

fn add_auth(to: &mut Value, a: &Auth) {
    let row = |k: &str, v: &str| json!({"key": k, "value": v, "type": "string"});
    to["auth"] = match a.kind {
        // Only Tapline can take it from a device, so others get a variable to fill in.
        AuthKind::Live => json!({"type": "bearer", "bearer": [row("token", "{{token}}")]}),
        AuthKind::Inherit => return,
        AuthKind::None => json!({"type": "noauth"}),
        AuthKind::Bearer => json!({"type": "bearer", "bearer": [row("token", &a.token)]}),
        AuthKind::Basic => json!({"type": "basic", "basic": [row("username", &a.user), row("password", &a.password)]}),
        AuthKind::ApiKey => json!({"type": "apikey", "apikey": [row("key", &a.key), row("value", &a.value), row("in", if a.in_query { "query" } else { "header" })]}),
    };
}

// -- Hoppscotch ---------------------------------------------------------------------------

fn hoppscotch_folder(v: &Value) -> Folder {
    Folder {
        name: text_of(&v["name"]),
        auth: hoppscotch_auth(&v["auth"]),
        folders: list(&v["folders"]).map(hoppscotch_folder).collect(),
        requests: list(&v["requests"]).map(hoppscotch_request).collect(),
        ..Default::default()
    }
}

fn hoppscotch_auth(v: &Value) -> Auth {
    let field = |k: &str| braces(&text_of(&v[k]));
    let mut a = Auth::default();
    if v["authActive"] == false {
        a.kind = AuthKind::None;
        return a;
    }
    match v["authType"].as_str().unwrap_or("") {
        "bearer" => (a.kind, a.token) = (AuthKind::Bearer, field("token")),
        "basic" => (a.kind, a.user, a.password) = (AuthKind::Basic, field("username"), field("password")),
        "api-key" => (a.kind, a.key, a.value, a.in_query) = (AuthKind::ApiKey, field("key"), field("value"), field("addTo").to_lowercase().contains("query")),
        "none" => a.kind = AuthKind::None,
        _ => {}
    }
    a
}

fn hoppscotch_request(v: &Value) -> Request {
    let rows = |v: &Value| -> Vec<Pair> {
        list(v).map(|p| Pair { on: p["active"] != false, file: p["isFile"] == true, ..Pair::new(braces(&text_of(&p["key"])), braces(p["value"].as_str().unwrap_or(""))) })
            .filter(|p| !p.is_blank()).collect()
    };
    let mut r = Request {
        name: text_of(&v["name"]),
        method: v["method"].as_str().unwrap_or("GET").to_owned(),
        url: braces(&text_of(&v["endpoint"])),
        params: rows(&v["params"]),
        headers: rows(&v["headers"]),
        auth: hoppscotch_auth(&v["auth"]),
        ..Default::default()
    };
    let (kind, body) = (v["body"]["contentType"].as_str().unwrap_or(""), &v["body"]["body"]);
    match kind {
        "" => {}
        "multipart/form-data" => (r.body.kind, r.body.form) = (BodyKind::Multipart, rows(body)),
        "application/x-www-form-urlencoded" => {
            let line = |l: &str| {
                let (off, l) = l.strip_prefix('#').map_or((false, l), |l| (true, l));
                l.split_once(':').map(|(k, v)| Pair { on: !off, ..Pair::new(k.trim(), braces(v.trim())) })
            };
            (r.body.kind, r.body.form) = (BodyKind::Form, body.as_str().unwrap_or("").lines().filter_map(line).collect());
        }
        _ => {
            r.body.text = braces(&text_of(body));
            r.body.kind = if kind.contains("json") { BodyKind::Json } else if kind.contains("xml") { BodyKind::Xml } else { BodyKind::Text };
        }
    }
    r
}

// -- OpenAPI ------------------------------------------------------------------------------

fn open_api(v: &Value, out: &mut Imported) {
    let name = text_of(&v["info"]["title"]);
    let base = match v["servers"][0]["url"].as_str() {
        Some(u) => u.trim_end_matches('/').to_owned(),
        None => {
            let scheme = v["schemes"][0].as_str().unwrap_or("https");
            format!("{scheme}://{}{}", v["host"].as_str().unwrap_or("example.com"), v["basePath"].as_str().unwrap_or("").trim_end_matches('/'))
        }
    };
    let mut root = Folder { name: name.clone(), ..Default::default() };
    for (path, methods) in v["paths"].as_object().into_iter().flatten() {
        for (method, op) in methods.as_object().into_iter().flatten() {
            if !["get", "post", "put", "patch", "delete", "head", "options"].contains(&method.as_str()) {
                continue;
            }
            let title = [&op["summary"], &op["operationId"]].into_iter().map(text_of).find(|s| !s.is_empty());
            let mut r = Request {
                name: title.unwrap_or_else(|| path.clone()),
                method: method.to_uppercase(),
                url: format!("{{{{baseUrl}}}}{}", path.replace('{', "{{").replace('}', "}}")),
                ..Default::default()
            };
            for p in list(&methods["parameters"]).chain(list(&op["parameters"])).map(|p| follow(v, p)) {
                let schema = follow(v, if p["schema"].is_object() { &p["schema"] } else { p });
                let value = if p["example"].is_null() { sample(v, schema, 0) } else { p["example"].clone() };
                let row = Pair { on: p["required"] == true, ..Pair::new(text_of(&p["name"]), text_of(&value)) };
                match p["in"].as_str() {
                    Some("query") => r.params.push(row),
                    Some("header") => r.headers.push(row),
                    Some("body") => (r.body.kind, r.body.text) = (BodyKind::Json, pretty(&sample(v, schema, 0))),
                    Some("formData") => {
                        r.body.kind = BodyKind::Form;
                        r.body.form.push(row);
                    }
                    _ => {}
                }
            }
            let content = &follow(v, &op["requestBody"])["content"];
            let media = |kind: &str| content.as_object().and_then(|c| c.iter().find(|(k, _)| k.contains(kind))).map(|(_, m)| m);
            if let Some(m) = media("json") {
                let body = if m["example"].is_null() { sample(v, follow(v, &m["schema"]), 0) } else { m["example"].clone() };
                (r.body.kind, r.body.text) = (BodyKind::Json, pretty(&body));
            } else if let Some((m, kind)) = media("multipart").map(|m| (m, BodyKind::Multipart)).or(media("urlencoded").map(|m| (m, BodyKind::Form))) {
                r.body.kind = kind;
                for (k, s) in follow(v, &m["schema"])["properties"].as_object().into_iter().flatten() {
                    let file = s["format"] == "binary";
                    r.body.form.push(Pair { file, ..Pair::new(k, if file { String::new() } else { text_of(&sample(v, s, 0)) }) });
                }
            }
            let tag = text_of(&op["tags"][0]);
            if tag.is_empty() {
                root.requests.push(r);
            } else if let Some(f) = root.folders.iter_mut().find(|f| f.name == tag) {
                f.requests.push(r);
            } else {
                root.folders.push(Folder { name: tag, requests: vec![r], ..Default::default() });
            }
        }
    }
    let schemes = v["components"]["securitySchemes"].as_object().or(v["securityDefinitions"].as_object());
    if schemes.is_some_and(|s| s.values().any(|s| s["scheme"] == "bearer" || s["type"] == "oauth2")) {
        root.auth = Auth { kind: AuthKind::Bearer, token: "{{token}}".into(), ..Default::default() };
    }
    let mut variables = vec![Pair::new("baseUrl", base)];
    if root.auth.kind == AuthKind::Bearer {
        variables.push(Pair { secret: true, ..Pair::new("token", "") });
    }
    out.environments.push(Environment { name, variables, ..Default::default() });
    out.collections.push(root);
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

fn follow<'a>(root: &'a Value, v: &'a Value) -> &'a Value {
    v["$ref"].as_str().and_then(|r| root.pointer(r.strip_prefix('#')?)).unwrap_or(v)
}

/// A value of the right shape for a schema.
fn sample(root: &Value, schema: &Value, depth: u8) -> Value {
    let s = follow(root, schema);
    for given in ["example", "default"] {
        if !s[given].is_null() {
            return s[given].clone();
        }
    }
    if let Some(first) = s["enum"].get(0) {
        return first.clone();
    }
    // Types can contain themselves.
    if depth > 5 {
        return Value::Null;
    }
    if let Some(all) = s["allOf"].as_array() {
        let mut out = serde_json::Map::new();
        for part in all {
            if let Value::Object(o) = sample(root, part, depth + 1) {
                out.extend(o);
            }
        }
        return Value::Object(out);
    }
    if let Some(one) = s["oneOf"].get(0).or(s["anyOf"].get(0)) {
        return sample(root, one, depth + 1);
    }
    match s["type"].as_str().unwrap_or(if s["properties"].is_object() { "object" } else { "" }) {
        "object" => s["properties"].as_object().into_iter().flatten().map(|(k, p)| (k.clone(), sample(root, p, depth + 1))).collect(),
        "array" => json!([sample(root, &s["items"], depth + 1)]),
        "integer" | "number" => json!(0),
        "boolean" => json!(false),
        "string" => json!(""),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postman_there_and_back() {
        let text = r#"{"info":{"name":"Shop","schema":"x"},"auth":{"type":"bearer","bearer":[{"key":"token","value":"{{token}}"}]},
          "variable":[{"key":"host","value":"https://api.dev"}],
          "item":[{"name":"Orders","item":[{"name":"List","request":{"method":"GET","url":{"raw":"{{host}}/orders/:id?page=1&x=2","query":[{"key":"page","value":"1"},{"key":"x","value":"2","disabled":true}],"variable":[{"key":"id","value":"7"}]}}}]},
            {"name":"Login","request":{"method":"POST","auth":{"type":"noauth"},"header":[{"key":"A","value":"b"}],"url":"{{host}}/login","body":{"mode":"raw","raw":"{\"a\":1}"}}},
            {"name":"Up","request":{"method":"POST","url":"{{host}}/up","body":{"mode":"formdata","formdata":[{"key":"f","type":"file","src":"/a.png"},{"key":"n","value":"v"}]}}}]}"#;
        let i = import(text).unwrap();
        let f = &i.collections[0];
        assert_eq!((f.name.as_str(), f.count(), f.auth.token.as_str()), ("Shop", 3, "{{token}}"));
        assert_eq!(i.environments[0].variables[0].value, "https://api.dev");
        let list = &f.folders[0].requests[0];
        assert_eq!((list.url.as_str(), list.params.len(), list.params[1].on), ("{{host}}/orders/7", 2, false));
        assert_eq!((f.requests[0].body.kind, f.requests[0].auth.kind), (BodyKind::Json, AuthKind::None));
        assert!(f.requests[1].body.form[0].file);
        let again = import(&postman(f).to_string()).unwrap();
        assert_eq!(&again.collections[0], f);
    }

    #[test]
    fn hoppscotch_and_open_api() {
        let i = import(r#"[{"v":2,"name":"C","folders":[{"name":"F","folders":[],"requests":[]}],"requests":[{"name":"R","method":"POST","endpoint":"<<base>>/a","params":[{"key":"q","value":"<<v>>","active":true}],
          "headers":[],"auth":{"authType":"bearer","token":"<<t>>","authActive":true},"body":{"contentType":"application/json","body":"{\"a\": \"<<v>>\"}"}}]}]"#).unwrap();
        let r = &i.collections[0].requests[0];
        assert_eq!((r.url.as_str(), r.params[0].value.as_str(), r.auth.token.as_str()), ("{{base}}/a", "{{v}}", "{{t}}"));
        assert_eq!(r.body.text, r#"{"a": "{{v}}"}"#);

        let i = import(r##"{"openapi":"3.0.0","info":{"title":"Pets"},"servers":[{"url":"https://pets.dev/v1/"}],
          "components":{"securitySchemes":{"b":{"type":"http","scheme":"bearer"}},"schemas":{"Pet":{"type":"object","properties":{"id":{"type":"integer"},"name":{"type":"string","example":"Rex"},"friends":{"type":"array","items":{"$ref":"#/components/schemas/Pet"}}}}}},
          "paths":{"/pets/{id}":{"parameters":[{"name":"id","in":"path"}],"put":{"tags":["pets"],"summary":"Save","parameters":[{"name":"dry","in":"query","schema":{"type":"boolean"}}],
            "requestBody":{"content":{"application/json":{"schema":{"$ref":"#/components/schemas/Pet"}}}}}}}}"##).unwrap();
        let f = &i.collections[0].folders[0];
        assert_eq!((f.name.as_str(), f.requests[0].url.as_str()), ("pets", "{{baseUrl}}/pets/{{id}}"));
        assert!(f.requests[0].body.text.contains("\"Rex\"") && !f.requests[0].params[0].on);
        assert_eq!(i.environments[0].variables[0].value, "https://pets.dev/v1");
        assert!(import("[1]").is_err() && import("openapi: 3.0.0").unwrap_err().contains("YAML"));
    }
}
