//! The API client: requests written here, instead of captured from an app.

mod editor;
pub(super) mod fields;
mod side;

pub(super) use editor::METHODS;

use crate::i18n::{tl, tr};
use super::App;
use super::body_view::BodyView;
use super::theme::palette;
use crate::api::send::{Call, Finished, LISTEN, Shared, accept, finish, prepare};
use crate::api::*;
use crate::model::{Flow, Source, SourceKind};
use crate::proxy::{Engine, RequestSpec};
use crate::store::Store;
use egui::{Frame, Margin};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Pane {
    #[default]
    Params,
    Body,
    Headers,
    Auth,
    After,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Reply {
    #[default]
    Body,
    Headers,
    Checks,
    Changes,
    Sent,
}

pub(super) struct Tab {
    key: u64,
    request: Request,
    saved: Option<Id>,
    /// As it was opened or last saved.
    original: Request,
    pane: Pane,
    reply: Reply,
    call: Option<Call>,
    /// The last call that was sent, for "what was sent" and redirects.
    sent: Option<(RequestSpec, u8)>,
    flow: Option<Arc<Flow>>,
    result: Finished,
    /// What the app can be given instead of this response.
    offered: Vec<variants::Variant>,
    error: Option<String>,
    view: BodyView,
    events: super::messages::Messages,
}

impl Tab {
    fn new(key: u64, mut request: Request, saved: Option<Id>) -> Self {
        // Kept with the saved request only, where every answer updates it.
        request.shape.clear();
        let pane = match request.body.kind {
            BodyKind::None => Pane::Params,
            _ => Pane::Body,
        };
        Self {
            key,
            original: request.clone(),
            request,
            saved,
            pane,
            reply: Reply::Body,
            call: None,
            sent: None,
            flow: None,
            result: Finished::default(),
            offered: vec![],
            error: None,
            view: BodyView::default(),
            events: Default::default(),
        }
    }
    fn is_changed(&self) -> bool {
        !self.request.same(&self.original)
    }
}

/// One line of a folder that is being run.
struct Row {
    name: String,
    method: String,
    summary: String,
    ok: Option<bool>,
    outcomes: Vec<Outcome>,
}

pub(super) struct Run {
    name: String,
    queue: VecDeque<Request>,
    current: Option<(Request, Call)>,
    rows: Vec<Row>,
}

pub(super) enum Ask {
    Save { name: String, folder: Option<Id>, new_folder: String },
    Rename { id: Id, name: String },
    Delete { id: Id, name: String, count: usize },
    SignIn { id: Id },
    Environments { shown: Option<Id> },
    Run,
    /// Something that needs a yes.
    Confirm { title: String, text: String, plan: Plan },
    Traffic(Box<Traffic>),
}

/// What to do after a yes.
#[derive(Clone)]
pub(super) enum Plan {
    Send,
    Run(Id),
    /// With the environment to compare to.
    Compare(Id),
    Nothing,
}

/// Building a collection from captured traffic.
pub(super) struct Traffic {
    flows: Vec<Arc<Flow>>,
    servers: Vec<(String, usize, bool)>,
    /// `None` makes a new one.
    into: Option<Id>,
    name: String,
    environment: Option<Id>,
}

/// The same request sent to two environments.
struct Pair2 {
    names: [String; 2],
    calls: [Call; 2],
    flows: [Option<Arc<Flow>>; 2],
    follow: bool,
}

pub(super) struct Client {
    lib: Library,
    dir: PathBuf,
    /// What is on disk, to notice changes.
    stored: Library,
    /// Set while there may be something to store.
    touched: Option<Instant>,
    /// The file could not be read, so it must not be overwritten.
    locked: bool,
    tabs: Vec<Tab>,
    open: usize,
    keys: u64,
    history: bool,
    find: String,
    run: Option<Run>,
    ask: Option<Ask>,
    pair: Option<Pair2>,
    shared: Shared,
}

impl Client {
    pub fn new(dir: &Path) -> (Self, Option<String>) {
        let (lib, error) = match Library::load(dir) {
            Ok(l) => (l, None),
            Err(e) => (Library::default(), Some(tr!("Saved API requests could not be read, so changes are not stored: {}", e))),
        };
        let mut c = Self {
            stored: lib.clone(),
            dir: dir.to_owned(),
            touched: None,
            locked: error.is_some(),
            tabs: vec![],
            open: 0,
            keys: 0,
            history: false,
            find: String::new(),
            run: None,
            ask: None,
            pair: None,
            shared: Shared::default(),
            lib,
        };
        for d in std::mem::take(&mut c.lib.tabs) {
            let original = d.saved.and_then(|id| c.lib.request(id).cloned());
            c.add(d.request, d.saved);
            if let (Some(o), Some(t)) = (original, c.tabs.last_mut()) {
                t.original = o;
            }
        }
        c.open = c.lib.open.min(c.tabs.len().saturating_sub(1));
        if c.tabs.is_empty() {
            c.add(Request::default(), None);
        }
        c.shared.lock().lib = c.lib.clone();
        (c, error)
    }

    fn add(&mut self, request: Request, saved: Option<Id>) {
        self.keys += 1;
        self.tabs.push(Tab::new(self.keys, request, saved));
        self.open = self.tabs.len() - 1;
        self.touched = Some(Instant::now());
    }

    /// Opens a request in a tab of its own, reusing an untouched empty one.
    pub fn open(&mut self, request: Request, saved: Option<Id>) {
        if let Some(i) = saved.and_then(|id| self.tabs.iter().position(|t| t.saved == Some(id))) {
            self.open = i;
            return;
        }
        let empty = |t: &Tab| t.saved.is_none() && t.flow.is_none() && t.call.is_none() && t.request.same(&Request::default());
        if self.tabs.get(self.open).is_some_and(empty) {
            self.tabs.remove(self.open);
        }
        self.add(request, saved);
    }

    fn close(&mut self, i: usize, engine: &Engine) {
        let t = self.tabs.remove(i);
        if let Some(c) = t.call {
            engine.cancel(c.id);
        }
        if self.open > i || self.open >= self.tabs.len() {
            self.open = self.open.saturating_sub(1);
        }
        if self.tabs.is_empty() {
            self.add(Request::default(), None);
        }
        self.touched = Some(Instant::now());
    }

    /// What assistants work with.
    pub fn shared(&self) -> Shared {
        self.shared.clone()
    }

    /// Takes in what assistants changed.
    fn catch_up(&mut self) {
        let pending = std::mem::take(&mut self.shared.lock().pending);
        if pending.is_empty() {
            return;
        }
        for c in &pending {
            c.apply(&mut self.lib);
        }
        for i in 0..self.tabs.len() {
            let Some(id) = self.tabs[i].saved else { continue };
            let now = self.lib.request(id).cloned();
            let t = &mut self.tabs[i];
            match now {
                Some(r) => {
                    let r = Request { shape: Default::default(), ..r };
                    if !t.is_changed() {
                        t.request = r.clone();
                    }
                    t.original = r;
                }
                None => t.saved = None,
            }
        }
        self.touched = Some(Instant::now());
    }

    pub fn store(&mut self) {
        self.touched = None;
        self.catch_up();
        self.touched = None;
        self.lib.tabs = self.tabs.iter().map(|t| Draft { request: t.request.clone(), saved: t.saved }).collect();
        self.lib.open = self.open;
        if self.lib == self.stored {
            return;
        }
        {
            let mut board = self.shared.lock();
            board.lib = self.lib.clone();
            // Anything that arrived since is still on its way here.
            let board = &mut *board;
            board.pending.iter().for_each(|c| c.apply(&mut board.lib));
        }
        if !self.locked && self.lib.save(&self.dir).is_ok() {
            self.stored.clone_from(&self.lib);
        }
    }

    /// Sends the open request. On production, changing data needs a yes first.
    fn send(&mut self, engine: &Engine, store: &Mutex<Store>, sure: bool) {
        let Some(t) = self.tabs.get_mut(self.open) else { return };
        if t.call.is_some() {
            return;
        }
        t.request.split_query();
        (t.result, t.error) = (Finished::default(), None);
        match prepare(&self.lib, &t.request, t.saved, store) {
            Err(e) => t.error = Some(e),
            Ok(spec) if !sure && changes_data(&t.request) && self.lib.is_production(&spec.url) => {
                let text = format!("{} {}", spec.method, spec.url.split('?').next().unwrap_or(""));
                self.ask = Some(Ask::Confirm { title: tl("Send to production?").into(), text, plan: Plan::Send });
            }
            Ok(spec) => match Call::start(engine, spec) {
                Ok(c) => (t.call, t.flow) = (Some(c), None),
                Err(e) => t.error = Some(e),
            },
        }
    }

    /// Sends the open request to the active environment and to another one.
    fn compare(&mut self, engine: &Engine, store: &Mutex<Store>, with: Id, sure: bool) {
        let Some(t) = self.tabs.get_mut(self.open) else { return };
        t.request.split_query();
        t.error = None;
        let mut other = self.lib.clone();
        other.active = Some(with);
        let name = |l: &Library| l.environment().map_or(tl("No environment").to_owned(), |e| e.name.clone());
        let names = [name(&self.lib), name(&other)];
        let both = prepare(&self.lib, &t.request, t.saved, store)
            .map_err(|e| format!("{}: {e}", names[0]))
            .and_then(|a| Ok((a, prepare(&other, &t.request, t.saved, store).map_err(|e| format!("{}: {e}", names[1]))?)));
        let (a, b) = match both {
            Ok(x) => x,
            Err(e) => return t.error = Some(e),
        };
        if !sure && changes_data(&t.request) {
            let live = self.lib.is_production(&a.url) || other.is_production(&b.url);
            let text = tr!("This sends {} twice, to {} and {}, and may change data in both.{}", a.method, names[0], names[1], if live { tl(" One of them is production.") } else { "" });
            self.ask = Some(Ask::Confirm { title: tl("Send to both?").into(), text, plan: Plan::Compare(with) });
            return;
        }
        let follow = t.request.follow;
        let listen = |c: Call| Call { listen: Some(LISTEN), ..c };
        match Call::start(engine, a).and_then(|a| Ok([listen(a), listen(Call::start(engine, b)?)])) {
            Ok(calls) => self.pair = Some(Pair2 { names, calls, flows: [None, None], follow }),
            Err(e) => t.error = Some(e),
        }
    }

    /// Both answers, once they are here, named after their environments.
    fn take_pair(&mut self, engine: &Engine, store: &Mutex<Store>) -> Option<[Arc<Flow>; 2]> {
        let p = self.pair.as_mut()?;
        let mut gone = false;
        for i in 0..2 {
            if p.flows[i].is_none()
                && let (flow, true) = p.calls[i].poll(engine, store, p.follow)
            {
                gone |= flow.is_none();
                p.flows[i] = flow.map(|f| {
                    let mut f = (*f).clone();
                    f.source = Source::new(&format!("environment {i}"), &p.names[i], SourceKind::Composer);
                    Arc::new(f)
                });
            }
        }
        let [Some(a), Some(b)] = &p.flows else {
            if gone {
                self.pair = None;
            }
            return None;
        };
        let both = [a.clone(), b.clone()];
        self.pair = None;
        Some(both)
    }

    /// Takes in what arrived. Called on every frame, whichever part of Tapline is shown.
    pub fn poll(&mut self, engine: &Engine, store: &Mutex<Store>) {
        self.catch_up();
        for i in 0..self.tabs.len() {
            let t = &mut self.tabs[i];
            let Some(call) = &mut t.call else { continue };
            let (flow, done) = call.poll(engine, store, t.request.follow);
            if flow.is_some() {
                t.flow = flow;
            }
            if !done {
                continue;
            }
            let call = t.call.take();
            t.sent = call.map(|c| (c.spec, c.hops));
            let (Some(flow), request) = (t.flow.clone(), t.request.clone()) else { continue };
            self.tabs[i].offered = variants::offered(&flow);
            let saved = self.tabs[i].saved;
            self.tabs[i].result = finish(&mut self.lib, &request, saved, &flow);
            self.touched = Some(Instant::now());
        }
        let Some(mut run) = self.run.take() else { return };
        if let Some((request, call)) = &mut run.current {
            let (flow, done) = call.poll(engine, store, request.follow);
            if done && flow.is_none() {
                if let Some(row) = run.rows.last_mut() {
                    (row.ok, row.summary) = (Some(false), tl("Too large to keep").into());
                }
                run.current = None;
            } else if let (Some(flow), true) = (flow, done) {
                let request = request.clone();
                let result = finish(&mut self.lib, &request, Some(request.id), &flow);
                if let Some(row) = run.rows.last_mut() {
                    (row.ok, row.summary) = (Some(result.ok(&flow)), summary(&flow));
                    row.outcomes = result.outcomes;
                    row.outcomes.extend(result.drift.iter().map(|d| Outcome { ok: false, text: format!("{} {}", d.path, d.text) }));
                }
                run.current = None;
            }
        }
        while run.current.is_none() && let Some(request) = run.queue.pop_front() {
            let mut row = Row { name: request.title().to_owned(), method: request.method.clone(), summary: String::new(), ok: None, outcomes: vec![] };
            let started = prepare(&self.lib, &request, Some(request.id), store).and_then(|spec| Call::start(engine, spec)).map(|c| Call { listen: Some(LISTEN), ..c });
            match started {
                Ok(c) => run.current = Some((request, c)),
                Err(e) => (row.ok, row.summary) = (Some(false), e),
            }
            run.rows.push(row);
        }
        self.run = Some(run);
    }

    /// Runs a folder in order. On production it asks what to do with requests that change data.
    fn start_run(&mut self, store: &Mutex<Store>, folder: Id, changing: Option<bool>) {
        let Some(f) = self.lib.folder(folder) else { return };
        let (name, mut list): (String, Vec<Request>) = (f.name.clone(), f.all().into_iter().cloned().collect());
        let vars = self.lib.variables();
        let risky = |r: &Request| {
            // An address that cannot be filled in is not sent either.
            changes_data(r) && resolve(r, &Auth { kind: AuthKind::None, ..Default::default() }, &vars, &store.lock().live).is_ok_and(|(s, _)| self.lib.is_production(&s.url))
                || changes_data(r) && self.lib.environment().is_some_and(|e| e.production)
        };
        let count = list.iter().filter(|r| risky(r)).count();
        match changing {
            None if count > 0 => {
                let text = tr!("{} of {} requests can change data on production.", count, list.len());
                self.ask = Some(Ask::Confirm { title: tr!("Run {} on production?", name), text, plan: Plan::Run(folder) });
                return;
            }
            Some(false) => list.retain(|r| !risky(r)),
            _ => {}
        }
        self.run = Some(Run { name, queue: list.into(), current: None, rows: vec![] });
        self.ask = Some(Ask::Run);
    }

    /// Opens the dialog that builds a collection from traffic.
    fn read_traffic(&mut self, flows: Vec<Arc<Flow>>) -> Result<(), String> {
        let servers = collect::servers(&flows);
        if servers.is_empty() {
            return Err(tl("No API calls captured yet. Turn on a device or a page, use the app for a while, then try again").into());
        }
        let device = flows.iter().rev().find(|f| f.source.kind != SourceKind::Composer).map_or(tl("App").to_owned(), |f| f.source.name.to_string());
        self.ask = Some(Ask::Traffic(Box::new(Traffic { flows, servers, into: None, name: tr!("{} API", device), environment: None })));
        Ok(())
    }

    fn build(&mut self, t: &Traffic) -> String {
        let origins: Vec<String> = t.servers.iter().filter(|s| s.2).map(|s| s.0.clone()).collect();
        let made = collect::collect(&t.flows, &origins);
        let total = made.folder.count();
        let (id, added) = match t.into {
            Some(id) => (id, self.lib.merge(id, made.folder)),
            None => (self.lib.add_collection(Folder { name: t.name.trim().to_owned(), ..made.folder }), total),
        };
        match t.environment.and_then(|id| self.lib.environments.iter_mut().find(|e| e.id == id)) {
            // Values someone entered are worth more than captured ones.
            Some(e) => {
                e.variables.retain(|p| !p.is_blank());
                let new: Vec<Pair> = made.variables.into_iter().filter(|p| !e.variables.iter().any(|x| x.key == p.key)).collect();
                e.variables.extend(new);
                self.lib.active = t.environment;
            }
            None => {
                let name = self.lib.folder(id).map(|f| f.name.clone()).unwrap_or_default();
                let production = sounds_like_production(&origins.join(" "));
                let id = self.lib.add_environment(Environment { name, variables: made.variables, production, ..Default::default() });
                self.lib.active = Some(id);
            }
        }
        self.history = false;
        self.touched = Some(Instant::now());
        match (added, total - added) {
            (n, 0) => tr!("Added {} requests", n),
            (n, m) => tr!("Added {} requests; {} were there already", n, m),
        }
    }

    /// Adds what was read from a file and returns what to tell the user.
    fn take_in(&mut self, new: files::Imported) -> String {
        let requests: usize = new.collections.iter().map(Folder::count).sum();
        let environments = new.environments.len();
        for f in new.collections {
            self.lib.add_collection(f);
        }
        for e in new.environments {
            let id = self.lib.add_environment(e);
            self.lib.active = Some(id);
        }
        self.history = false;
        self.touched = Some(Instant::now());
        match (requests, environments) {
            (0, _) => tl("Environment imported").into(),
            (n, 0) => tr!("Imported {} requests", n),
            (n, _) => tr!("Imported {} requests and their variables", n),
        }
    }
}

impl App {
    /// Opens a captured request for editing.
    pub(super) fn edit_in_client(&mut self, f: &Flow) {
        let partial = f.req_body.truncated || f.req_body.evicted;
        self.client.open(Request::from_flow(f), None);
        if partial && let Some(t) = self.client.tabs.last_mut() {
            t.error = Some(tl("Only part of the original body was kept. Check it before sending").into());
        }
        self.in_client = true;
    }

    pub(super) fn new_request(&mut self) {
        self.client.open(Request::default(), None);
        self.in_client = true;
    }

    pub(super) fn show_client(&mut self, ui: &mut egui::Ui) {
        let p = palette(ui);
        let around = |m: Margin| Frame::new().fill(p.frame).inner_margin(m);
        egui::Panel::top("client-toolbar").show_separator_line(false).frame(around(Margin { left: 4, right: 12, top: 10, bottom: 8 })).show(ui, |ui| {
            self.client_toolbar(ui);
        });
        egui::Panel::top("client-tabs").exact_size(36.0).show_separator_line(false).frame(around(Margin::ZERO)).show(ui, |ui| {
            self.client_tabs(ui, p);
        });
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0, p.frame);
        ui.painter().rect_filled(area, egui::CornerRadius { nw: 14, ..Default::default() }, p.ground);
        let ground = Frame::new().fill(egui::Color32::TRANSPARENT).inner_margin(Margin::symmetric(14, 10));
        egui::Panel::top("client-address").show_separator_line(false).frame(ground).show(ui, |ui| self.address(ui, p));
        let ground = ground.inner_margin(Margin { left: 14, right: 12, top: 4, bottom: 10 });
        // Side by side where there is room, otherwise one above the other.
        if ui.available_width() > 820.0 {
            let half = ui.available_width() * 0.5;
            egui::Panel::right("client-reply").default_size(half).size_range(320.0..=half * 1.4).resizable(true).frame(ground).show(ui, |ui| self.reply(ui, p));
        } else {
            let half = ui.available_height() * 0.5;
            egui::Panel::bottom("client-reply-below").default_size(half).size_range(140.0..=half * 1.5).resizable(true).frame(ground).show(ui, |ui| self.reply(ui, p));
        }
        egui::CentralPanel::no_frame().frame(ground).show(ui, |ui| self.request(ui, p));
        self.client_dialogs(ui.ctx());
    }

    /// Runs on every frame, whichever part of Tapline is shown.
    pub(super) fn client_work(&mut self, ctx: &egui::Context) {
        self.client.poll(&self.engine, &self.store);
        if let Some([a, b]) = self.client.take_pair(&self.engine, &self.store) {
            self.open_compare(a, b);
        }
        self.store_client(ctx);
    }

    pub(super) fn collection_from_traffic(&mut self) {
        let flows = self.store.lock().flows().cloned().collect();
        match self.client.read_traffic(flows) {
            Ok(()) => self.in_client = true,
            Err(e) => self.toast(true, e),
        }
    }

    /// Makes the app receive this variant of a response from now on.
    pub(super) fn test_app(&mut self, v: Option<variants::Variant>, f: &Flow) {
        let rules = &mut self.settings.rules;
        let text = match v {
            Some(v) => {
                variants::start(rules, variants::rule(v, f));
                tr!("The app now gets: {}. Open that screen again to see it", v.label())
            }
            None => {
                if let Some(r) = variants::running(rules, f).cloned() {
                    variants::stop(rules, &r.method, &r.pattern);
                }
                tl("The app gets the real response again").into()
            }
        };
        self.apply_settings();
        self.toast(false, text);
    }

    pub(super) fn client_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut as S, Modifiers as M};
        let pressed = |m: M, k: Key| ctx.input_mut(|i| i.consume_shortcut(&S::new(m, k)));
        if self.client.ask.is_some() || self.dialog.is_some() {
            return;
        }
        if pressed(M::COMMAND, Key::Enter) {
            self.client.send(&self.engine, &self.store, false);
        }
        if pressed(M::COMMAND, Key::S) {
            self.save_request();
        }
        if pressed(M::COMMAND, Key::W) {
            self.close_tab(self.client.open);
        }
        if pressed(M::COMMAND, Key::P) {
            self.palette = Some(Default::default());
        }
        if pressed(M::COMMAND, Key::F)
            && let Some(t) = self.client.tabs.get_mut(self.client.open)
        {
            t.view.focus_search = true;
        }
    }

    /// Writes changes shortly after the last key or click.
    fn store_client(&mut self, ctx: &egui::Context) {
        const REST: Duration = Duration::from_millis(900);
        if self.in_client && ctx.input(|i| i.events.iter().any(|e| !matches!(e, egui::Event::PointerMoved(_)))) {
            self.client.touched = Some(Instant::now());
        }
        match self.client.touched.map(|t| t.elapsed()) {
            Some(e) if e >= REST => self.client.store(),
            Some(e) => ctx.request_repaint_after(REST - e),
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FlowState;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Signs in with a token, sends `/old` elsewhere and never answers `/slow`.
    async fn server() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![0; 8192];
                    let n = s.read(&mut buf).await.unwrap();
                    let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                    let (status, extra, body) = match head.split(' ').nth(1).unwrap() {
                        "/slow" => return tokio::time::sleep(Duration::from_secs(60)).await,
                        "/login" => ("200 OK", "", r#"{"data":{"token":"abc"}}"#),
                        "/old" => ("302 Found", "location: /me\r\n", ""),
                        "/me" if head.contains("authorization: bearer abc") => ("200 OK", "", r#"{"name":"Anh"}"#),
                        _ => ("401 Unauthorized", "", "{}"),
                    };
                    let reply = format!("HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    s.write_all(reply.as_bytes()).await.unwrap();
                });
            }
        });
        host
    }

    fn setup(dir: &Path) -> (Engine, Arc<Mutex<Store>>, Client) {
        let ca = Arc::new(crate::ui::CertAuthority::load_or_create(&dir.join("ca")).unwrap());
        let store = Arc::new(Mutex::new(Store::default()));
        let sink = store.clone();
        let engine = Engine::new(ca, Default::default(), tokio::runtime::Handle::current(), Arc::new(move |e| sink.lock().apply(e)));
        (engine, store, Client::new(dir).0)
    }

    async fn settle(c: &mut Client, e: &Engine, s: &Mutex<Store>) {
        for _ in 0..500 {
            c.poll(e, s);
            if c.tabs.iter().all(|t| t.call.is_none()) && c.run.as_ref().is_none_or(|r| r.current.is_none()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("still sending");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn signs_in_once_and_uses_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, store, mut c) = setup(dir.path());
        let host = server().await;
        // Neither pausing nor clearing the traffic may touch these requests.
        engine.set_capturing(false);
        let get = |id, url: &str| Request { id, url: format!("{{{{host}}}}{url}"), ..Default::default() };
        let login = Request {
            auth: Auth { kind: AuthKind::None, ..Default::default() },
            captures: vec![Capture { part: Part::Json, name: "data.token".into(), variable: "token".into() }],
            checks: vec![Check { part: Part::Status, rule: Rule::Equals, value: "200".into(), ..Default::default() }],
            ..get(0, "/login")
        };
        let auth = Auth { kind: AuthKind::Bearer, token: "{{token}}".into(), ..Default::default() };
        let folder = c.lib.add_collection(Folder { name: "All".into(), auth, requests: vec![login, get(0, "/me"), get(0, "/old")], ..Default::default() });
        c.lib.set_variable("host", &host);

        // Without a token the request is not sent, and says why.
        let me = c.lib.folder(folder).unwrap().requests[1].clone();
        c.open(me.clone(), Some(me.id));
        c.send(&engine, &store, false);
        assert_eq!(c.tabs[c.open].error.as_deref(), Some("No value for token. Add it to the environment"));

        c.start_run(&store, folder, None);
        settle(&mut c, &engine, &store).await;
        store.lock().clear(None);
        settle(&mut c, &engine, &store).await;
        let run = c.run.as_ref().unwrap();
        assert_eq!(run.rows.iter().map(|r| r.ok).collect::<Vec<_>>(), [Some(true); 3], "{:?}", run.rows.iter().map(|r| &r.summary).collect::<Vec<_>>());

        // The redirect is followed, still signed in.
        let old = c.lib.folder(folder).unwrap().requests[2].clone();
        c.open(old.clone(), Some(old.id));
        c.send(&engine, &store, false);
        settle(&mut c, &engine, &store).await;
        let t = &c.tabs[c.open];
        assert_eq!((t.flow.as_ref().unwrap().status, t.sent.as_ref().unwrap().1), (Some(200), 1));
        c.tabs[c.open].request.follow = false;
        c.send(&engine, &store, false);
        settle(&mut c, &engine, &store).await;
        assert_eq!(c.tabs[c.open].flow.as_ref().unwrap().status, Some(302));

        assert!(store.lock().is_empty(), "finished requests must not pile up in the traffic");
        assert_eq!(store.lock().bytes(), 0);
        assert_eq!(c.lib.history.len(), 5);
        // Everything is there again after a restart.
        c.store();
        let again = Client::new(dir.path()).0;
        assert_eq!((again.lib.collections, again.tabs.len()), (c.lib.collections, c.tabs.len()));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn asks_before_changing_production() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, store, mut c) = setup(dir.path());
        let host = server().await;
        let vars = vec![Pair::new("host", &host)];
        c.lib.add_environment(Environment { name: "Staging".into(), ..Default::default() });
        let prod = c.lib.add_environment(Environment { name: "Prod".into(), variables: vars, production: true, ..Default::default() });
        // Typed by hand while another environment is active: still production.
        c.open(Request { method: "DELETE".into(), url: format!("{host}/me"), ..Default::default() }, None);
        c.send(&engine, &store, false);
        assert!(matches!(c.ask, Some(Ask::Confirm { plan: Plan::Send, .. })) && c.tabs[c.open].call.is_none());
        c.ask = None;
        c.send(&engine, &store, true);
        settle(&mut c, &engine, &store).await;
        assert_eq!(c.tabs[c.open].flow.as_ref().unwrap().status, Some(401));
        // Reading needs no question.
        c.tabs[c.open].request.method = "GET".into();
        c.send(&engine, &store, false);
        assert!(c.ask.is_none() && c.tabs[c.open].call.is_some());
        settle(&mut c, &engine, &store).await;

        // Running a folder asks once and can leave the risky ones out.
        c.lib.active = Some(prod);
        let get = |m: &str| Request { method: m.into(), url: "{{host}}/login".into(), ..Default::default() };
        let folder = c.lib.add_collection(Folder { name: "All".into(), requests: vec![get("GET"), get("POST")], ..Default::default() });
        c.start_run(&store, folder, None);
        assert!(c.run.is_none() && matches!(c.ask, Some(Ask::Confirm { plan: Plan::Run(f), .. }) if f == folder));
        c.start_run(&store, folder, Some(false));
        settle(&mut c, &engine, &store).await;
        assert_eq!(c.run.as_ref().unwrap().rows.iter().map(|r| (r.method.as_str(), r.ok)).collect::<Vec<_>>(), [("GET", Some(true))]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn uses_the_sign_in_of_the_app_and_compares() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, store, mut c) = setup(dir.path());
        let host = server().await;
        c.open(Request { url: format!("{host}/me"), auth: Auth { kind: AuthKind::Live, ..Default::default() }, ..Default::default() }, None);
        c.send(&engine, &store, false);
        assert!(c.tabs[c.open].error.as_ref().unwrap().starts_with("No app has sent Authorization to http://127.0.0.1"));
        let mut f = Flow::new(1, Source::new("p", "Pixel", SourceKind::Android), "GET", &format!("{host}/x"));
        f.req_headers = vec![("authorization".into(), "Bearer abc".into())];
        store.lock().live.see(&f);
        c.send(&engine, &store, false);
        settle(&mut c, &engine, &store).await;
        assert_eq!(c.tabs[c.open].flow.as_ref().unwrap().status, Some(200));
        c.store();
        assert!(!std::fs::read_to_string(dir.path().join("api.json")).unwrap().contains("abc"), "the token must never be saved");

        // Two environments, one request.
        c.lib.add_environment(Environment { name: "A".into(), variables: vec![Pair::new("path", "me")], ..Default::default() });
        let b = c.lib.add_environment(Environment { name: "B".into(), variables: vec![Pair::new("path", "login")], ..Default::default() });
        c.tabs[c.open].request.url = format!("{host}/{{{{path}}}}");
        c.compare(&engine, &store, b, false);
        let mut both = None;
        for _ in 0..300 {
            both = c.take_pair(&engine, &store);
            if both.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let [x, y] = both.expect("both answers");
        assert_eq!((x.source.name.as_ref(), y.source.name.as_ref()), ("A", "B"));
        assert!(x.url.ends_with("/me") && y.url.ends_with("/login") && store.lock().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn notices_a_changed_response_and_takes_in_outside_changes() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, store, mut c) = setup(dir.path());
        let host = server().await;
        let mut old = Request { url: format!("{host}/login"), name: "Login".into(), ..Default::default() };
        old.shape = shape::of(&serde_json::json!({"data": {"token": 1, "name": "x"}}));
        let folder = c.lib.add_collection(Folder { requests: vec![old], ..Default::default() });
        let saved = c.lib.folder(folder).unwrap().requests[0].clone();
        c.open(saved.clone(), Some(saved.id));
        c.send(&engine, &store, false);
        settle(&mut c, &engine, &store).await;
        let drift: Vec<_> = c.tabs[c.open].result.drift.iter().map(|d| format!("{} {}", d.path, d.text)).collect();
        assert_eq!(drift, ["data.name is gone", "data.token was number, now text"]);
        let flow = c.tabs[c.open].flow.clone().unwrap();
        accept(&mut c.lib, saved.id, &flow);
        c.send(&engine, &store, false);
        settle(&mut c, &engine, &store).await;
        assert!(c.tabs[c.open].result.drift.is_empty());

        // An assistant renames the request that is open here.
        c.store();
        let shared = c.shared();
        let mut request = shared.lock().lib.request(saved.id).cloned().unwrap();
        request.name = "Sign in".into();
        shared.lock().change(crate::api::send::Change::Save { collection: String::new(), folder: String::new(), request });
        c.poll(&engine, &store);
        let t = &c.tabs[c.open];
        assert!(t.request.name == "Sign in" && !t.is_changed() && !c.lib.request(saved.id).unwrap().shape.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_waiting_request_can_be_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let (engine, store, mut c) = setup(dir.path());
        let url = server().await + "/slow";
        c.open(Request { url, ..Default::default() }, None);
        c.send(&engine, &store, false);
        for _ in 0..20 {
            c.poll(&engine, &store);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        engine.cancel(c.tabs[c.open].call.as_ref().expect("still waiting").id);
        settle(&mut c, &engine, &store).await;
        assert!(matches!(&c.tabs[c.open].flow.as_ref().unwrap().state, FlowState::Failed(e) if e == "Cancelled"));
    }
}
