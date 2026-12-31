//! The API client: saved requests, environments, and turning them into what is sent.

pub mod collect;
pub mod files;
pub mod live;
pub mod send;
pub mod shape;
pub mod variants;

use crate::i18n::{tk, tl, tr};
use crate::body::{decode, human_duration, parse_json};
use crate::model::{Flow, header};
use crate::proxy::RequestSpec;
use crate::{jsonpath, settings::write_atomic};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

pub type Id = u64;
const HISTORY: usize = 300;

fn yes() -> bool {
    true
}

/// A row of a table: parameter, header, form field or variable.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pair {
    pub on: bool,
    pub key: String,
    pub value: String,
    /// Shown as dots. For variables only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// The value is the path of a file to upload. For multipart forms only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
}

impl Default for Pair {
    fn default() -> Self {
        Self { on: true, key: String::new(), value: String::new(), secret: false, file: false }
    }
}

impl Pair {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self { key: key.into(), value: value.into(), ..Self::default() }
    }
    pub fn is_blank(&self) -> bool {
        self.key.is_empty() && self.value.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthKind {
    /// Whatever the folder says.
    #[default]
    Inherit,
    /// What the app on a device sends right now. `key` is the header, `value` the device.
    Live,
    None,
    Bearer,
    Basic,
    ApiKey,
}

impl AuthKind {
    pub const ALL: [(Self, &str); 6] = [
        (Self::Inherit, tk("From the folder")),
        (Self::Live, tk("From the app")),
        (Self::None, tk("None")),
        (Self::Bearer, tk("Bearer token")),
        (Self::Basic, tk("User and password")),
        (Self::ApiKey, tk("API key")),
    ];
}

/// Keeps the fields of every kind, so trying another one loses nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Auth {
    pub kind: AuthKind,
    pub token: String,
    pub user: String,
    pub password: String,
    pub key: String,
    pub value: String,
    pub in_query: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyKind {
    #[default]
    None,
    Json,
    Text,
    Xml,
    Form,
    Multipart,
    File,
    GraphQl,
}

impl BodyKind {
    pub const ALL: [(Self, &str); 8] = [
        (Self::None, tk("No body")),
        (Self::Json, "JSON"),
        (Self::Form, tk("Form")),
        (Self::Multipart, tk("Form with files")),
        (Self::GraphQl, "GraphQL"),
        (Self::Text, tk("Text")),
        (Self::Xml, "XML"),
        (Self::File, tk("File")),
    ];
    pub fn label(self) -> &'static str {
        Self::ALL.iter().find(|(k, _)| *k == self).map_or("", |(_, l)| tl(l))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Payload {
    pub kind: BodyKind,
    /// JSON, text, XML, or a GraphQL query.
    pub text: String,
    /// GraphQL variables.
    pub variables: String,
    pub form: Vec<Pair>,
    pub file: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Part {
    #[default]
    Json,
    Header,
    Status,
    Time,
    Text,
}

impl Part {
    pub const ALL: [(Self, &str); 5] =
        [(Self::Status, tk("Status")), (Self::Json, tk("JSON value")), (Self::Header, tk("Header")), (Self::Text, tk("Body text")), (Self::Time, tk("Time (ms)"))];
    /// What to look for inside it, if anything.
    pub fn needs_name(self) -> bool {
        matches!(self, Self::Json | Self::Header)
    }
}

/// Saves something from the response as a variable, such as a token after signing in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    pub part: Part,
    pub name: String,
    pub variable: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    #[default]
    Equals,
    Differs,
    Contains,
    Exists,
    Below,
    Above,
}

impl Rule {
    pub const ALL: [(Self, &str); 6] = [
        (Self::Equals, tk("is")),
        (Self::Differs, tk("is not")),
        (Self::Contains, tk("contains")),
        (Self::Exists, tk("exists")),
        (Self::Below, tk("is below")),
        (Self::Above, tk("is above")),
    ];
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Check {
    pub part: Part,
    pub name: String,
    pub rule: Rule,
    pub value: String,
}

impl Default for Check {
    fn default() -> Self {
        Self { part: Part::Status, name: String::new(), rule: Rule::Equals, value: "200".into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Request {
    pub id: Id,
    pub name: String,
    pub method: String,
    pub url: String,
    pub params: Vec<Pair>,
    pub headers: Vec<Pair>,
    pub auth: Auth,
    pub body: Payload,
    pub captures: Vec<Capture>,
    pub checks: Vec<Check>,
    #[serde(default = "yes")]
    pub follow: bool,
    /// What the response of a saved request looks like.
    #[serde(skip_serializing_if = "shape::Shape::is_empty")]
    pub shape: shape::Shape,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            method: "GET".into(),
            url: String::new(),
            params: vec![],
            headers: vec![],
            auth: Auth::default(),
            body: Payload::default(),
            captures: vec![],
            checks: vec![],
            follow: true,
            shape: Default::default(),
        }
    }
}

impl Request {
    /// The name, or the end of the address while there is none.
    pub fn title(&self) -> &str {
        if !self.name.trim().is_empty() {
            return self.name.trim();
        }
        let url = self.url.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
        let path = url.split_once("://").map_or(url, |(_, r)| r);
        match path.split_once('/') {
            Some((_, p)) if !p.is_empty() => p,
            _ if path.is_empty() => tl("New request"),
            _ => path,
        }
    }

    /// Whether two requests are the same apart from empty table rows and their ids.
    pub fn same(&self, o: &Self) -> bool {
        let rows = |a: &[Pair], b: &[Pair]| a.iter().filter(|p| !p.is_blank()).eq(b.iter().filter(|p| !p.is_blank()));
        (&self.name, &self.method, &self.url, &self.auth, self.follow) == (&o.name, &o.method, &o.url, &o.auth, o.follow)
            && (&self.captures, &self.checks) == (&o.captures, &o.checks)
            && (self.body.kind, &self.body.text, &self.body.variables, &self.body.file) == (o.body.kind, &o.body.text, &o.body.variables, &o.body.file)
            && rows(&self.params, &o.params)
            && rows(&self.headers, &o.headers)
            && rows(&self.body.form, &o.body.form)
    }

    /// Moves a query typed or pasted into the address to the parameter table.
    pub fn split_query(&mut self) {
        let Some((base, query)) = self.url.split_once('?') else { return };
        let pairs = crate::body::parse_pairs(query.split('#').next().unwrap_or(""));
        if pairs.is_empty() {
            return;
        }
        self.params.retain(|p| !p.is_blank());
        self.params.extend(pairs.into_iter().map(|(k, v)| Pair::new(k, v)));
        self.url = base.to_owned();
    }

    pub fn from_spec(spec: &RequestSpec) -> Self {
        let mut r = Self { method: spec.method.clone(), url: spec.url.clone(), ..Self::default() };
        let skip = ["host", "content-length", "content-encoding", "connection", "proxy-connection", "transfer-encoding", "accept-encoding"];
        for (k, v) in &spec.headers {
            let low = k.to_ascii_lowercase();
            if low == "authorization" && let Some(token) = v.strip_prefix("Bearer ") {
                (r.auth.kind, r.auth.token) = (AuthKind::Bearer, token.to_owned());
            } else if !k.starts_with(':') && !skip.contains(&low.as_str()) {
                r.headers.push(Pair::new(k, v));
            }
        }
        if !spec.body.is_empty() {
            r.set_body(&spec.body);
        }
        r.split_query();
        r
    }

    /// The body is taken decoded, since that is how it is shown and sent again.
    pub fn from_flow(f: &Flow) -> Self {
        let body = decode(&f.req_body, &f.req_headers).data;
        Self::from_spec(&RequestSpec { method: f.method.clone(), url: live::from_emulator(&f.url), headers: f.req_headers.clone(), body: body.into() })
    }

    fn set_body(&mut self, data: &[u8]) {
        let kind = self.headers.iter().find(|h| h.key.eq_ignore_ascii_case("content-type")).map(|h| h.value.to_ascii_lowercase()).unwrap_or_default();
        let text = String::from_utf8_lossy(data).into_owned();
        if kind.contains("x-www-form-urlencoded") && !text.trim_start().starts_with('{') {
            self.body.kind = BodyKind::Form;
            self.body.form = crate::body::parse_pairs(&text).into_iter().map(|(k, v)| Pair::new(k, v)).collect();
        } else if let Some(parts) = kind.starts_with("multipart/").then(|| {
            let full = self.headers.iter().find(|h| h.key.eq_ignore_ascii_case("content-type"));
            full.and_then(|h| crate::body::parse_multipart(&h.value, data))
        }).flatten() {
            self.body.kind = BodyKind::Multipart;
            self.body.form = parts
                .into_iter()
                .map(|p| {
                    let file = p.filename.is_some();
                    let value = if file { String::new() } else { String::from_utf8_lossy(&p.data).into_owned() };
                    Pair { file, ..Pair::new(p.name, value) }
                })
                .collect();
        } else if let Some(v) = parse_json(data) {
            self.body.kind = BodyKind::Json;
            self.body.text = serde_json::to_string_pretty(&v).unwrap_or(text);
        } else {
            self.body.kind = if kind.contains("xml") { BodyKind::Xml } else { BodyKind::Text };
            self.body.text = text;
            return;
        }
        // These kinds bring their own content type.
        self.headers.retain(|h| !h.key.eq_ignore_ascii_case("content-type"));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: Id,
    pub name: String,
    pub auth: Auth,
    pub folders: Vec<Folder>,
    pub requests: Vec<Request>,
}

impl Folder {
    pub fn count(&self) -> usize {
        self.requests.len() + self.folders.iter().map(Self::count).sum::<usize>()
    }
    /// Every request in the order shown.
    pub fn all(&self) -> Vec<&Request> {
        self.folders.iter().flat_map(Self::all).chain(&self.requests).collect()
    }
    fn find(&mut self, id: Id) -> Option<&mut Self> {
        if self.id == id { Some(self) } else { self.folders.iter_mut().find_map(|f| f.find(id)) }
    }
    fn request(&mut self, id: Id) -> Option<&mut Request> {
        // Checked first by position: returning the borrow directly upsets the borrow checker.
        match self.requests.iter().position(|r| r.id == id) {
            Some(i) => Some(&mut self.requests[i]),
            None => self.folders.iter_mut().find_map(|f| f.request(id)),
        }
    }
    fn remove(&mut self, id: Id) {
        self.requests.retain(|r| r.id != id);
        self.folders.retain(|f| f.id != id);
        self.folders.iter_mut().for_each(|f| f.remove(id));
    }
    /// The sign-in that applies to a request: the nearest folder that sets one.
    fn auth_for(&self, request: Id, above: &Auth) -> Option<Auth> {
        let mine = if self.auth.kind == AuthKind::Inherit { above } else { &self.auth };
        if self.requests.iter().any(|r| r.id == request) {
            return Some(mine.clone());
        }
        self.folders.iter().find_map(|f| f.auth_for(request, mine))
    }
    fn number(&mut self, next: &mut Id) {
        let mut take = || {
            *next += 1;
            *next
        };
        self.id = take();
        self.requests.iter_mut().for_each(|r| r.id = take());
        self.folders.iter_mut().for_each(|f| f.number(next));
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Environment {
    pub id: Id,
    pub name: String,
    pub variables: Vec<Pair>,
    /// Ask before changing data there.
    pub production: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sent {
    pub request: Request,
    /// Unix time.
    pub at: i64,
    pub status: Option<u16>,
    pub millis: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub request: Request,
    /// The saved request this one was opened from.
    pub saved: Option<Id>,
}

/// Everything that is kept in `api.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub collections: Vec<Folder>,
    pub environments: Vec<Environment>,
    pub active: Option<Id>,
    /// Available in every environment.
    pub globals: Vec<Pair>,
    pub history: Vec<Sent>,
    pub tabs: Vec<Draft>,
    pub open: usize,
    next: Id,
}

impl Library {
    pub fn load(dir: &Path) -> Result<Self, String> {
        match std::fs::read(dir.join("api.json")) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
            Err(_) => Ok(Self::default()),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let path = dir.join("api.json");
        write_atomic(&path, &serde_json::to_vec(self)?)?;
        // Environments hold tokens and passwords.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub fn new_id(&mut self) -> Id {
        self.next += 1;
        self.next
    }

    pub fn folder(&mut self, id: Id) -> Option<&mut Folder> {
        self.collections.iter_mut().find_map(|f| f.find(id))
    }
    pub fn request(&mut self, id: Id) -> Option<&mut Request> {
        self.collections.iter_mut().find_map(|f| f.request(id))
    }
    pub fn remove(&mut self, id: Id) {
        self.collections.retain(|f| f.id != id);
        self.collections.iter_mut().for_each(|f| f.remove(id));
    }
    pub fn add_collection(&mut self, mut f: Folder) -> Id {
        f.number(&mut self.next);
        let id = f.id;
        self.collections.push(f);
        id
    }
    pub fn add_environment(&mut self, mut e: Environment) -> Id {
        e.id = self.new_id();
        let id = e.id;
        self.environments.push(e);
        self.active.get_or_insert(id);
        id
    }

    pub fn environment(&self) -> Option<&Environment> {
        self.environments.iter().find(|e| Some(e.id) == self.active)
    }

    /// Variables by name; the active environment wins over the shared ones.
    pub fn variables(&self) -> HashMap<String, String> {
        let active = self.environment().map(|e| e.variables.as_slice()).unwrap_or_default();
        // A secret without a value still has to be entered.
        let used = |p: &&Pair| p.on && !p.key.is_empty() && !(p.secret && p.value.is_empty());
        self.globals.iter().chain(active).filter(used).map(|p| (p.key.clone(), p.value.clone())).collect()
    }

    /// Stores a value in the active environment, or in the shared variables without one.
    pub fn set_variable(&mut self, name: &str, value: &str) {
        let active = self.active;
        let list = match self.environments.iter_mut().find(|e| Some(e.id) == active) {
            Some(e) => &mut e.variables,
            None => &mut self.globals,
        };
        match list.iter_mut().find(|p| p.key == name) {
            Some(p) => (p.on, p.value) = (true, value.to_owned()),
            None => {
                list.retain(|p| !p.is_blank());
                list.push(Pair::new(name, value));
            }
        }
    }

    pub fn auth_for(&self, request: Option<Id>) -> Auth {
        let none = Auth { kind: AuthKind::None, ..Auth::default() };
        request.and_then(|id| self.collections.iter().find_map(|f| f.auth_for(id, &none))).unwrap_or(none)
    }

    /// Adds what is not there yet, by folder name, method and address. Returns how many.
    pub fn merge(&mut self, into: Id, new: Folder) -> usize {
        let mut next = self.next;
        let Some(to) = self.folder(into) else { return 0 };
        let known: BTreeSet<(String, String, String)> = to.all().iter().map(|r| same_call(r)).collect();
        let mut added = 0;
        for mut f in new.folders {
            f.requests.retain(|r| !known.contains(&same_call(r)));
            if f.requests.is_empty() {
                continue;
            }
            added += f.requests.len();
            f.number(&mut next);
            match to.folders.iter_mut().find(|x| x.name == f.name) {
                Some(x) => x.requests.extend(f.requests),
                None => to.folders.push(f),
            }
        }
        self.next = next;
        added
    }

    /// Whether the server of an address is in a variable the user has.
    pub fn knows(&self, url: &str) -> bool {
        let Some(origin) = live::origin(url) else { return false };
        let all = self.environments.iter().flat_map(|e| &e.variables).chain(&self.globals);
        all.into_iter().any(|p| p.value.contains("://") && live::origin(&p.value).as_ref() == Some(&origin))
    }

    /// Whether an address belongs to an environment marked as production, whichever is active.
    pub fn is_production(&self, url: &str) -> bool {
        self.environment().is_some_and(|e| e.production) || self.is_production_server(url)
    }

    /// Whether the server itself is one of a production environment.
    pub fn is_production_server(&self, url: &str) -> bool {
        let origin = live::origin(url);
        self.environments.iter().filter(|e| e.production).any(|e| {
                e.variables.iter().any(|p| p.value.contains("://") && live::origin(&p.value).is_some_and(|o| Some(o) == origin))
        })
    }

    pub fn remember(&mut self, mut sent: Sent) {
        sent.request.shape.clear();
        self.history.insert(0, sent);
        self.history.truncate(HISTORY);
    }
}

fn same_call(r: &Request) -> (String, String, String) {
    (r.method.clone(), r.url.clone(), if r.url.contains("graphql") { r.name.clone() } else { String::new() })
}

/// Whether an environment is probably the real thing, going by its name.
pub fn sounds_like_production(name: &str) -> bool {
    let name = name.to_lowercase();
    name.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "prod" | "prd" | "production" | "live"))
}

/// Whether sending this can change something on the server.
pub fn changes_data(r: &Request) -> bool {
    match r.method.trim().to_ascii_uppercase().as_str() {
        "GET" | "HEAD" | "OPTIONS" => false,
        _ => !(r.body.kind == BodyKind::GraphQl && !r.body.text.contains("mutation")),
    }
}

// ---------------------------------------------------------------------------------------
// Turning a request into what is sent

/// Finds `{{name}}` in a text: the range with braces, and the name.
pub fn placeholders(text: &str) -> Vec<(std::ops::Range<usize>, &str)> {
    let mut found = vec![];
    let mut at = 0;
    while let Some(start) = text[at..].find("{{").map(|i| i + at) {
        let Some(end) = text[start..].find("}}").map(|i| i + start) else { break };
        let name = text[start + 2..end].trim();
        if !name.is_empty() && !name.contains(['{', '\n', '"', ' ']) {
            found.push((start..end + 2, name));
            at = end + 2;
        } else {
            at = start + 2;
        }
    }
    found
}

/// Values that are made up anew each time.
pub fn generated(name: &str) -> Option<String> {
    let now = time::OffsetDateTime::now_utc();
    let random = || {
        use std::hash::{BuildHasher, Hasher};
        std::collections::hash_map::RandomState::new().build_hasher().finish()
    };
    Some(match name {
        "$timestamp" => now.unix_timestamp().to_string(),
        "$isoTimestamp" => now.format(&time::format_description::well_known::Rfc3339).ok()?,
        "$randomInt" => (random() % 1000).to_string(),
        "$uuid" | "$guid" => {
            let (a, b) = (random(), random());
            format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xfff, 0x8000 | (b >> 48) & 0x3fff, b & 0xffff_ffff_ffff)
        }
        _ => return None,
    })
}

pub struct Filler<'a> {
    pub variables: &'a HashMap<String, String>,
    pub missing: BTreeSet<String>,
    /// Headers the app sends, for `{{$app.Name}}`, with the address they are for.
    pub app: Option<(&'a live::Live, String)>,
}

impl Filler<'_> {
    pub fn fill(&mut self, text: &str) -> String {
        self.fill_to(text, 0)
    }
    fn fill_to(&mut self, text: &str, depth: u8) -> String {
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (range, name) in placeholders(text) {
            out.push_str(&text[at..range.start]);
            at = range.end;
            match self.variables.get(name) {
                // Variables may refer to others, but not forever.
                Some(v) if depth < 5 => out.push_str(&self.fill_to(v, depth + 1)),
                Some(v) => out.push_str(v),
                None => match self.app_header(name).or_else(|| generated(name)) {
                    Some(v) => out.push_str(&v),
                    None => {
                        self.missing.insert(name.to_owned());
                        out.push_str(&text[range]);
                    }
                },
            }
        }
        out.push_str(&text[at..]);
        out
    }
    fn app_header(&self, name: &str) -> Option<String> {
        let (live, url) = self.app.as_ref()?;
        live.find(url, name.strip_prefix("$app.")?, "").map(|f| f.value)
    }
    fn pairs(&mut self, pairs: &[Pair]) -> Vec<(String, String)> {
        pairs.iter().filter(|p| p.on && !p.key.trim().is_empty()).map(|p| (self.fill(p.key.trim()), self.fill(&p.value))).collect()
    }
}

/// Percent-encodes what cannot stand in an address. Sequences that are already encoded stay.
fn encode(text: &str, keep: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    for (i, b) in bytes.iter().enumerate() {
        let encoded = *b == b'%' && bytes.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit));
        if b.is_ascii_alphanumeric() || b"-._~".contains(b) || encoded || keep.as_bytes().contains(b) {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn join(pairs: &[(String, String)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", encode(k, "[]"), encode(v, ""))).collect::<Vec<_>>().join("&")
}

/// Fills in variables, sign-in and defaults. `inherited` is the folder's sign-in.
/// Also returns the names of variables that have no value.
pub fn resolve(r: &Request, inherited: &Auth, variables: &HashMap<String, String>, live: &live::Live) -> Result<(RequestSpec, Vec<String>), String> {
    let mut f = Filler { variables, missing: BTreeSet::new(), app: None };
    let mut url = f.fill(r.url.trim());
    if url.is_empty() {
        return Err(tl("Enter an address first").into());
    }
    if !url.contains("://") {
        let host = url.split(['/', ':', '?']).next().unwrap_or("");
        let local = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok();
        url = format!("{}://{url}", if local { "http" } else { "https" });
    }
    f.app = Some((live, url.clone()));
    let mut query = f.pairs(&r.params);
    let mut headers = f.pairs(&r.headers);
    let has = |headers: &[(String, String)], name: &str| headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));

    let auth = if r.auth.kind == AuthKind::Inherit { inherited } else { &r.auth };
    let header = match auth.kind {
        AuthKind::Inherit | AuthKind::None => None,
        AuthKind::Live => {
            let name = if auth.key.trim().is_empty() { "Authorization" } else { auth.key.trim() };
            match live.find(&url, name, &auth.value) {
                Some(found) => Some((name.to_owned(), found.value)),
                None if has(&headers, name) => None,
                None => {
                    let server = live::origin(&url).map_or(url.clone(), |o| collect::short(&o).to_owned());
                    let who = if auth.value.is_empty() { tl("No app") } else { &auth.value };
                    return Err(tr!("{} has sent {} to {} yet. Turn on the device, use the app once, then send again", who, name, server));
                }
            }
        }
        AuthKind::Bearer => Some(("Authorization".to_owned(), format!("Bearer {}", f.fill(auth.token.trim())))),
        AuthKind::Basic => {
            let both = format!("{}:{}", f.fill(&auth.user), f.fill(&auth.password));
            Some(("Authorization".to_owned(), format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(both))))
        }
        AuthKind::ApiKey => {
            let pair = (f.fill(auth.key.trim()), f.fill(&auth.value));
            if auth.in_query {
                query.push(pair);
                None
            } else {
                (!pair.0.is_empty()).then_some(pair)
            }
        }
    };
    // A header written by hand wins.
    headers.extend(header.filter(|(k, _)| !has(&headers, k)));

    let read = |path: &str| std::fs::read(path).map_err(|e| tr!("Could not read {}: {}", path, e));
    let b = &r.body;
    let (body, kind): (Vec<u8>, String) = match b.kind {
        BodyKind::None => (vec![], String::new()),
        BodyKind::Json => (f.fill(&b.text).into(), "application/json".into()),
        BodyKind::Text => (f.fill(&b.text).into(), "text/plain; charset=utf-8".into()),
        BodyKind::Xml => (f.fill(&b.text).into(), "application/xml".into()),
        BodyKind::Form => (join(&f.pairs(&b.form)).replace("%20", "+").into(), "application/x-www-form-urlencoded".into()),
        BodyKind::File if b.file.is_empty() => return Err(tl("Choose the file to send").into()),
        BodyKind::File => (read(&b.file)?, "application/octet-stream".into()),
        BodyKind::GraphQl => {
            let variables = f.fill(&b.variables);
            let variables: Value = if variables.trim().is_empty() {
                Value::Object(Default::default())
            } else {
                serde_json::from_str(&variables).map_err(|e| tr!("The GraphQL variables are not valid JSON: {}", e))?
            };
            (serde_json::json!({"query": f.fill(&b.text), "variables": variables}).to_string().into(), "application/json".into())
        }
        BodyKind::Multipart => {
            let boundary = format!("tapline-{}", generated("$uuid").unwrap_or_default());
            let mut out = vec![];
            for p in b.form.iter().filter(|p| p.on && !p.key.trim().is_empty()) {
                let quoted = |s: &str| s.replace('"', "%22").replace(['\r', '\n'], " ");
                let (name, value) = (f.fill(p.key.trim()), f.fill(&p.value));
                out.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"", quoted(&name)).bytes());
                if p.file {
                    if value.is_empty() {
                        return Err(tr!("Choose a file for \"{}\"", name));
                    }
                    let file = Path::new(&value).file_name().unwrap_or_default().to_string_lossy();
                    out.extend(format!("; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n", quoted(&file), content_type(&file)).bytes());
                    out.extend(read(&value)?);
                } else {
                    out.extend(b"\r\n\r\n");
                    out.extend(value.bytes());
                }
                out.extend(b"\r\n");
            }
            out.extend(format!("--{boundary}--\r\n").bytes());
            (out, format!("multipart/form-data; boundary={boundary}"))
        }
    };
    for (k, v) in [("Content-Type", kind.as_str()), ("Accept", "*/*"), ("Accept-Encoding", "gzip, deflate, br"), ("User-Agent", "Tapline")] {
        if !v.is_empty() && !has(&headers, k) {
            headers.push((k.to_owned(), v.to_owned()));
        }
    }
    // The part after # is for browsers and is never sent.
    let mut url = encode(url.split('#').next().unwrap_or(""), ":/?[]@!$&'()*+,;={}|");
    if !query.is_empty() {
        let glue = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{glue}{}", join(&query));
    }
    let method = r.method.trim().to_ascii_uppercase();
    Ok((RequestSpec { method, url, headers, body: body.into() }, f.missing.into_iter().collect()))
}

fn content_type(file: &str) -> &'static str {
    match file.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv",
        "txt" => "text/plain",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

// ---------------------------------------------------------------------------------------
// Reading the response

/// One response, decoded once for all checks.
pub struct Answer<'a> {
    flow: &'a Flow,
    text: String,
    json: Option<Value>,
}

impl<'a> Answer<'a> {
    pub fn new(flow: &'a Flow) -> Self {
        let data = decode(&flow.res_body, &flow.res_headers).data;
        Self { flow, json: parse_json(&data), text: String::from_utf8_lossy(&data).into_owned() }
    }

    pub fn get(&self, part: Part, name: &str) -> Option<String> {
        match part {
            Part::Status => self.flow.status.map(|s| s.to_string()),
            Part::Time => self.flow.timing.total.map(|t| t.as_millis().to_string()),
            Part::Text => Some(self.text.clone()),
            Part::Header => header(&self.flow.res_headers, name.trim()).map(str::to_owned),
            Part::Json => {
                let steps = jsonpath::parse(name.trim())?;
                match *jsonpath::get(self.json.as_ref()?, &steps).first()? {
                    Value::String(s) => Some(s.clone()),
                    v => Some(v.to_string()),
                }
            }
        }
    }

    pub fn check(&self, c: &Check, value: &str) -> Outcome {
        let got = self.get(c.part, &c.name);
        let value = value.trim();
        let number = |s: &str| s.trim().parse::<f64>().ok();
        let ok = match (&got, c.rule) {
            (g, Rule::Exists) => g.is_some(),
            (None, r) => r == Rule::Differs,
            (Some(g), Rule::Equals) => g == value || number(g).is_some_and(|a| number(value) == Some(a)),
            (Some(g), Rule::Differs) => g != value,
            (Some(g), Rule::Contains) => g.contains(value),
            (Some(g), Rule::Below) => number(g).zip(number(value)).is_some_and(|(a, b)| a < b),
            (Some(g), Rule::Above) => number(g).zip(number(value)).is_some_and(|(a, b)| a > b),
        };
        let part = Part::ALL.iter().find(|(p, _)| *p == c.part).map_or("", |(_, l)| tl(l));
        let rule = Rule::ALL.iter().find(|(r, _)| *r == c.rule).map_or("", |(_, l)| tl(l));
        let mut text = if c.part.needs_name() { c.name.trim().to_owned() } else { part.to_owned() };
        text += &format!(" {rule}");
        if c.rule != Rule::Exists {
            text += &format!(" {value}");
        }
        if !ok {
            let got = got.map_or(tl("nothing there").to_owned(), |g| {
                let short: String = g.chars().take(80).collect();
                tr!("got {}", if short.len() < g.len() { short + "…" } else { short })
            });
            text += &format!(" ({got})");
        }
        Outcome { ok, text }
    }
}

/// Where a redirect leads and how it is asked for, the way browsers do it.
pub fn redirect(spec: &RequestSpec, flow: &Flow) -> Option<RequestSpec> {
    let status = flow.status.filter(|s| matches!(s, 301 | 302 | 303 | 307 | 308))?;
    let to = header(&flow.res_headers, "location")?;
    let (scheme, rest) = spec.url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let url = if to.contains("://") {
        to.to_owned()
    } else if let Some(r) = to.strip_prefix("//") {
        format!("{scheme}://{r}")
    } else if to.starts_with('/') {
        format!("{scheme}://{host}{to}")
    } else {
        let path = rest[host.len()..].split(['?', '#']).next().unwrap_or("");
        let dir = path.rfind('/').map_or("/", |i| &path[..=i]);
        format!("{scheme}://{host}{dir}{to}")
    };
    let mut next = RequestSpec { url, ..spec.clone() };
    if status == 303 || (matches!(status, 301 | 302) && spec.method == "POST") {
        next.method = "GET".into();
        next.body = Default::default();
        next.headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
    }
    if live::origin(&next.url) != live::origin(&spec.url) {
        // Credentials are for the first server only.
        next.headers.retain(|(k, _)| !crate::redact::is_secret(k));
    }
    Some(next)
}

pub fn summary(f: &Flow) -> String {
    format!("{}, {}", f.status.map_or(tl("Failed").into(), |s| s.to_string()), f.timing.total.map(human_duration).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, Source, SourceKind};

    fn vars(v: &[(&str, &str)]) -> HashMap<String, String> {
        v.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn builds_what_is_sent() {
        let mut r = Request { method: "post".into(), url: "{{host}}/tìm?a=1".into(), ..Default::default() };
        r.params = vec![Pair::new("q", "nhà & đất"), Pair { on: false, ..Pair::new("off", "1") }, Pair::new("e", "a%20b")];
        r.body = Payload { kind: BodyKind::Json, text: r#"{"id": "{{id}}", "t": {"a": {"b": 1}}}"#.into(), ..Default::default() };
        let folder = Auth { kind: AuthKind::Bearer, token: "{{token}}".into(), ..Default::default() };
        let v = vars(&[("host", "{{scheme}}://api.dev"), ("scheme", "https"), ("token", "T")]);
        let (s, missing) = resolve(&r, &folder, &v, &Default::default()).unwrap();
        assert_eq!(s.url, "https://api.dev/t%C3%ACm?a=1&q=nh%C3%A0%20%26%20%C4%91%E1%BA%A5t&e=a%20b");
        assert_eq!((s.method.as_str(), missing), ("POST", vec!["id".to_owned()]));
        assert!(s.headers.contains(&("Authorization".into(), "Bearer T".into())));
        assert!(s.headers.contains(&("Content-Type".into(), "application/json".into())));
        assert!(String::from_utf8_lossy(&s.body).ends_with(r#""t": {"a": {"b": 1}}}"#));

        r.headers.push(Pair::new("authorization", "mine"));
        let (s, _) = resolve(&r, &folder, &v, &Default::default()).unwrap();
        assert_eq!(s.headers.iter().filter(|(k, _)| k.eq_ignore_ascii_case("authorization")).count(), 1);
        for (typed, url) in [("localhost:3000/a", "http://localhost:3000/a"), ("api.dev", "https://api.dev"), ("10.0.0.2", "http://10.0.0.2")] {
            assert_eq!(resolve(&Request { url: typed.into(), ..Default::default() }, &folder, &v, &Default::default()).unwrap().0.url, url);
        }
    }

    #[test]
    fn sends_forms_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, b"PNG").unwrap();
        let form = vec![Pair::new("n", "x y&z"), Pair { file: true, ..Pair::new("f", file.display().to_string()) }];
        let mut r = Request { url: "a.dev".into(), body: Payload { kind: BodyKind::Multipart, form, ..Default::default() }, ..Default::default() };
        let (s, _) = resolve(&r, &Auth::default(), &vars(&[]), &Default::default()).unwrap();
        let kind = header(&s.headers, "content-type").unwrap();
        let parts = crate::body::parse_multipart(kind, &s.body).unwrap();
        assert_eq!((parts[0].data.as_slice(), parts[1].filename.as_deref(), parts[1].data.as_slice()), (&b"x y&z"[..], Some("a.png"), &b"PNG"[..]));
        r.body.kind = BodyKind::Form;
        assert!(resolve(&r, &Auth::default(), &vars(&[]), &Default::default()).unwrap().0.body.starts_with(b"n=x+y%26z&f="));
        r.body = Payload { kind: BodyKind::GraphQl, text: "{ me }".into(), variables: "nope".into(), ..Default::default() };
        assert!(resolve(&r, &Auth::default(), &vars(&[]), &Default::default()).is_err());
    }

    #[test]
    fn reads_and_checks_responses() {
        let mut f = Flow::new(1, Source::new("c", "c", SourceKind::Composer), "GET", "https://a.dev/x/y");
        f.status = Some(200);
        f.res_headers = vec![("X-Id".into(), "9".into()), ("Location".into(), "../z".into())];
        f.res_body = Body { raw: bytes::Bytes::from_static(br#"{"data":{"token":"abc","n":[1,2]}}"#), ..Default::default() };
        let a = Answer::new(&f);
        assert_eq!(a.get(Part::Json, "data.token").as_deref(), Some("abc"));
        assert_eq!(a.get(Part::Header, "x-id").as_deref(), Some("9"));
        let check = |part, name: &str, rule, value: &str| a.check(&Check { part, name: name.into(), rule, value: value.into() }, value);
        assert!(check(Part::Status, "", Rule::Equals, "200").ok && check(Part::Json, "data.n[1]", Rule::Above, "1").ok);
        let bad = check(Part::Json, "data.none", Rule::Equals, "1");
        assert_eq!((bad.ok, bad.text.as_str()), (false, "data.none is 1 (nothing there)"));

        f.status = Some(302);
        let spec = RequestSpec { method: "POST".into(), url: "https://a.dev/x/y".into(), headers: vec![("Authorization".into(), "s".into())], body: "b".into() };
        let next = redirect(&spec, &f).unwrap();
        assert_eq!((next.method.as_str(), next.url.as_str(), next.headers.len(), next.body.len()), ("GET", "https://a.dev/x/../z", 1, 0));
        f.res_headers = vec![("Location".into(), "https://b.dev/".into())];
        assert!(redirect(&spec, &f).unwrap().headers.is_empty(), "no credentials for another host");
    }

    #[test]
    fn library_keeps_order_and_inherits() {
        let mut l = Library::default();
        let inner = Folder { requests: vec![Request::default()], ..Default::default() };
        let id = l.add_collection(Folder { auth: Auth { kind: AuthKind::Basic, ..Default::default() }, folders: vec![inner], ..Default::default() });
        let request = l.collections[0].all()[0].id;
        assert_ne!(request, id);
        assert_eq!(l.auth_for(Some(request)).kind, AuthKind::Basic);
        l.set_variable("a", "1");
        let env = l.add_environment(Environment { name: "dev".into(), ..Default::default() });
        l.set_variable("a", "2");
        assert_eq!((l.active, l.variables()["a"].as_str(), l.globals[0].value.as_str()), (Some(env), "2", "1"));
        let dir = tempfile::tempdir().unwrap();
        l.save(dir.path()).unwrap();
        assert_eq!(Library::load(dir.path()).unwrap(), l);
        l.remove(request);
        assert_eq!(l.collections[0].count(), 0);
    }

    #[test]
    fn captured_requests_become_editable() {
        let spec = crate::curl::parse(r#"curl 'https://a.dev/s?q=1&r=a%20b' -H 'Authorization: Bearer T' -H 'Content-Type: application/json' -d '{"a":1}'"#).unwrap();
        let r = Request::from_spec(&spec);
        assert_eq!((r.url.as_str(), r.params[1].value.as_str(), r.auth.token.as_str()), ("https://a.dev/s", "a b", "T"));
        assert_eq!((r.body.kind, r.headers.len(), r.title()), (BodyKind::Json, 0, "s"));
    }
}
