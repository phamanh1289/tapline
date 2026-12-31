//! Application window.

mod body_view;
mod client;
mod detail;
mod about;
mod dialogs;
mod json_tree;
mod help;
mod list;
mod rows;
mod messages;
mod sidebar;
mod testing;
pub mod theme;
mod timeline;
mod tools;
mod updates;
mod widgets;

use crate::i18n::{tl, tr};
use crate::ca::CertAuthority;
use crate::filter::Filter;
use crate::model::*;
use crate::proxy::{Engine, LanAddress, Listener, RequestSpec, lan_addresses};
use crate::rules::RuleChange;
use crate::settings::Settings;
use crate::sources::{Hub, View};
use crate::store::Store;
use detail::DetailTab;
use dialogs::Dialog;
use egui::{Frame, Margin};
use list::{HostStat, Sort, SourceTab};
use parking_lot::Mutex;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

static LOCAL_OFFSET: OnceLock<UtcOffset> = OnceLock::new();

/// Must run before any thread starts: reading the time zone is not thread-safe on Unix.
pub fn init_local_time() {
    let _ = LOCAL_OFFSET.set(UtcOffset::current_local_offset().unwrap_or(UtcOffset::UTC));
}

fn to_local(t: OffsetDateTime) -> OffsetDateTime {
    t.to_offset(LOCAL_OFFSET.get().copied().unwrap_or(UtcOffset::UTC))
}

pub(crate) fn local_time(unix: i64) -> Option<String> {
    let t = to_local(OffsetDateTime::from_unix_timestamp(unix).ok()?);
    if crate::i18n::lang() == crate::i18n::Lang::Vi {
        return t.format(format_description!("[day]/[month]/[year], [hour]:[minute]:[second]")).ok();
    }
    t.format(format_description!("[day padding:none] [month repr:short] [year], [hour]:[minute]:[second]")).ok()
}

pub(crate) fn clock(t: OffsetDateTime) -> String {
    to_local(t).format(format_description!("[hour]:[minute]:[second].[subsecond digits:3]")).unwrap_or_default()
}

struct Toast {
    notice: Notice,
    since: Instant,
    until: Instant,
}

pub struct App {
    dir: PathBuf,
    settings: Settings,
    /// Port and LAN choice the shared listener was last opened with.
    open_port: (u16, bool),
    engine: Engine,
    hub: Hub,
    store: Arc<Mutex<Store>>,
    /// Checks for responses as they arrive.
    watches: Arc<Mutex<Vec<crate::watch::Watch>>>,
    testing: testing::Testing,
    /// Address and digits, when pairing without a QR code.
    pairing_code: Option<(String, String)>,
    pairing_since: std::time::Instant,
    rt: tokio::runtime::Runtime,

    filter: Filter,
    sort: Sort,
    /// Filtered and sorted snapshot of the store.
    rows: Vec<Arc<Flow>>,
    /// Flows passing every filter except the time range, for the timeline.
    timeline: Vec<Arc<Flow>>,
    /// Last request on the timeline after scrolling back. `None` follows new traffic.
    timeline_end: Option<FlowId>,
    timeline_scroll: f32,
    /// Hosts that were just turned on, and when hosts last changed.
    coming: BTreeSet<String>,
    hosts_moved: Option<Instant>,
    /// Devices and browsers that are on, and when others were turned off.
    running: HashSet<String>,
    closed: HashMap<String, OffsetDateTime>,
    /// Devices and browsers with traffic or turned on, in the order they appeared.
    sources: Vec<SourceTab>,
    /// Every source seen since the start, so tabs keep their place and color.
    source_order: Vec<Arc<str>>,
    /// The request that was open in each tab.
    selected_in: std::collections::HashMap<Option<Arc<str>>, FlowId>,
    hosts: Vec<HostStat>,
    total: usize,
    /// Requests of more than one known app are listed.
    many_apps: bool,
    bytes: usize,
    stats: list::Stats,
    /// What the detail panel shows, kept while it slides away.
    detail: Option<Arc<Flow>>,
    detail_entrance: widgets::Entrance,
    opened: Instant,
    seen_rev: u64,
    dirty: bool,
    rebuilt: Instant,
    rejected: Vec<(Arc<str>, String)>,

    selected: Option<FlowId>,
    scroll_to_selected: bool,
    /// Go to the first or last row on the next frame.
    jump: Option<list::Jump>,
    tab: DetailTab,
    body: [body_view::BodyView; 2],
    messages: messages::Messages,
    /// The stream whose events were brought up already.
    stream_opened: Option<FlowId>,

    /// This computer's addresses, refreshed every few seconds.
    addresses: Vec<LanAddress>,
    addresses_at: Option<Instant>,
    address: usize,
    /// Open only while the phone setup dialog is showing.
    setup: Option<Listener>,
    qr: Option<(String, qrcode::QrCode)>,
    phones: Vec<Phone>,
    view: View,
    browser_url: String,
    dialog: Option<Dialog>,
    client: client::Client,
    /// The API client is shown instead of the traffic.
    in_client: bool,
    rule_index: usize,
    compare: Option<tools::Compare>,
    insights: Option<tools::Insights>,
    palette: Option<tools::Palette>,
    paused: Vec<Paused>,
    pause_edit: Option<tools::PauseEdit>,
    link: String,
    link_device: String,
    app_search: String,
    mcp: Option<crate::mcp::Handle>,
    mcp_applied: crate::settings::McpSettings,
    mcp_token: String,
    help: help::Help,
    about: about::About,
    updates: updates::Updates,
    ctx: egui::Context,
    toasts: Vec<Toast>,
    focus_filter: bool,
}

impl App {
    pub fn new(ctx: &egui::Context, dir: PathBuf) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let was_here = dir.join("settings.json").exists();
        let settings = Settings::load(&dir);
        crate::i18n::set(settings.language);
        theme::install(ctx, settings.theme);
        let ca = Arc::new(CertAuthority::load_or_create(&dir)?);
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("tapline").enable_all().build()?;
        let store = Arc::new(Mutex::new(Store::default()));
        let watches = Arc::new(Mutex::new(settings.checks.clone()));
        let sink = {
            let (store, ctx, watches) = (store.clone(), ctx.clone(), watches.clone());
            Arc::new(move |event: Event| {
                let done = if let Event::ResponseDone { id, .. } = &event { Some(*id) } else { None };
                store.lock().apply(event);
                // Outside the lock: reading a large body takes a moment.
                if let Some(id) = done
                    && let list = watches.lock().clone()
                    && !list.is_empty()
                    && let Some(f) = { store.lock().get(id).cloned() }
                {
                    let broken = crate::watch::broken(&list, &f);
                    if !broken.is_empty() {
                        store.lock().update(id, |f| f.broken = broken);
                    }
                }
                // Bursts of traffic share one frame.
                ctx.request_repaint_after(Duration::from_millis(40));
            })
        };
        let engine = Engine::new(ca, settings.proxy_options(), rt.handle().clone(), sink);
        let repaint = ctx.clone();
        let hub = Hub::new(engine.clone(), dir.clone(), settings.adb_path.clone(), move || repaint.request_repaint());
        hub.open_shared_port(settings.port, settings.allow_lan);
        clean_up_on_signal(&rt, hub.clone());
        hub.restore_only_apps(settings.only_apps.clone());
        hub.set_auto(settings.auto_devices.clone());
        hub.set_trust(settings.trust_debug_apps);
        let mcp_token = crate::mcp::token(&dir)?;
        let (client, client_error) = client::Client::new(&dir);
        let mut filter = Filter::default();
        filter.hosts_off.clone_from(&settings.hosts_off);
        let mut app = Self {
            open_port: (settings.port, settings.allow_lan),
            dir,
            engine,
            hub,
            store,
            watches,
            testing: Default::default(),
            pairing_code: None,
            pairing_since: std::time::Instant::now(),
            rt,
            filter,
            sort: Sort::default(),
            rows: vec![],
            timeline: vec![],
            timeline_end: None,
            timeline_scroll: 0.0,
            coming: Default::default(),
            hosts_moved: None,
            running: Default::default(),
            closed: Default::default(),
            sources: vec![],
            source_order: vec![],
            selected_in: Default::default(),
            hosts: vec![],
            total: 0,
            many_apps: false,
            bytes: 0,
            stats: Default::default(),
            detail: None,
            detail_entrance: Default::default(),
            opened: Instant::now(),
            seen_rev: 0,
            dirty: true,
            rebuilt: Instant::now(),
            rejected: vec![],
            selected: None,
            scroll_to_selected: false,
            jump: None,
            tab: DetailTab::Response,
            body: Default::default(),
            messages: Default::default(),
            stream_opened: None,
            addresses: vec![],
            addresses_at: None,
            address: 0,
            setup: None,
            qr: None,
            phones: vec![],
            view: View::default(),
            browser_url: String::new(),
            dialog: None,
            client,
            in_client: false,
            rule_index: 0,
            compare: None,
            insights: None,
            palette: None,
            paused: vec![],
            pause_edit: None,
            link: String::new(),
            link_device: String::new(),
            app_search: String::new(),
            mcp: None,
            mcp_applied: crate::settings::McpSettings { on: false, ..Default::default() },
            mcp_token,
            help: Default::default(),
            about: Default::default(),
            updates: Default::default(),
            ctx: ctx.clone(),
            toasts: vec![],
            focus_filter: false,
            settings,
        };
        if let Some(e) = client_error {
            app.toast(true, e);
        }
        // A test someone forgot about would look like a broken app the next day.
        app.settings.rules.retain(|r| !r.name.starts_with(crate::api::variants::PREFIX));
        app.welcome_update(was_here);
        app.apply_settings();
        Ok(app)
    }

    /// Pushes settings to the parts that use them and saves the file.
    fn apply_settings(&mut self) {
        self.engine.set_options(self.settings.proxy_options());
        self.watches.lock().clone_from(&self.settings.checks);
        self.hub.set_trust(self.settings.trust_debug_apps);
        {
            let mut s = self.store.lock();
            s.max_flows = self.settings.max_requests as usize;
            s.max_bytes = self.settings.memory_mb as usize * 1024 * 1024;
            s.enforce_limits();
        }
        self.sync_mcp();
        if let Err(e) = self.settings.save(&self.dir) {
            self.toast(true, tr!("Could not save settings: {}", e));
        }
    }

    /// Starts, restarts or stops the server for AI assistants to match the settings.
    fn sync_mcp(&mut self) {
        let wanted = self.settings.mcp.clone();
        if wanted == self.mcp_applied {
            return;
        }
        self.mcp_applied = wanted.clone();
        let was_on = self.mcp.take().is_some();
        if !wanted.on {
            return;
        }
        let (engine, store, token) = (self.engine.clone(), self.store.clone(), self.mcp_token.clone());
        let api = self.client.shared();
        let port = wanted.port;
        let result = self.rt.block_on(async {
            if was_on {
                // Give the old listener a moment to release the port.
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
            crate::mcp::start(engine, store, api, wanted, token).await
        });
        match result {
            Ok(h) => self.mcp = Some(h),
            Err(e) => self.toast(true, tr!("Could not open port {} for AI assistants: {}", port, e)),
        }
    }

    fn toast(&mut self, error: bool, text: impl Into<String>) {
        let text = text.into();
        if error {
            log::warn!("{text}");
        }
        self.show_toast(error, text);
    }

    /// Without writing to the log, for text that comes from an inspected app.
    fn show_toast(&mut self, error: bool, text: String) {
        let secs = if error { 10 } else { 4 };
        self.toasts.push(Toast { notice: Notice { error, text }, since: Instant::now(), until: Instant::now() + Duration::from_secs(secs) });
    }

    /// Takes a fresh snapshot when traffic or filters changed, at most every 80 ms.
    fn refresh(&mut self, ctx: &egui::Context) {
        let links = |v: &View| {
            let on = |l: &crate::sources::Link| matches!(l, crate::sources::Link::On | crate::sources::Link::Waiting);
            v.devices.iter().map(|d| on(&d.link)).chain(v.browsers.iter().map(|b| on(&b.link))).chain([on(&v.system_proxy)]).collect::<Vec<_>>()
        };
        let before = links(&self.view);
        self.view = self.hub.view();
        // Turning a device on or off adds or removes its tab.
        self.dirty |= links(&self.view) != before;
        if self.addresses_at.is_none_or(|t| t.elapsed() > Duration::from_secs(3)) {
            self.addresses = lan_addresses();
            self.addresses_at = Some(Instant::now());
        }
        let shared = self.store.clone();
        let mut store = shared.lock();
        for n in std::mem::take(&mut store.notices) {
            self.toast(n.error, n.text);
        }
        let rules = std::mem::take(&mut store.rule_changes);
        let screenshot = store.screenshot.take();
        let news = (std::mem::take(&mut store.step_pictures), store.recording.take());
        if !news.0.is_empty() || news.1.is_some() || store.crashes.len() != self.testing.crashes.len() || store.crashes.last().map(Arc::as_ptr) != self.testing.crashes.last().map(Arc::as_ptr) {
            let crashes = store.crashes.clone();
            drop(store);
            self.testing_news(ctx, news.0, crashes, news.1);
            store = shared.lock();
        }
        if self.paused != store.paused {
            self.paused.clone_from(&store.paused);
        }
        let traffic = store.rev() != self.seen_rev;
        if let Some(t) = self.hosts_moved {
            if t.elapsed().as_secs_f32() >= HOST_FOLD || !self.settings.animations {
                self.hosts_moved = None;
                self.filter.leaving.clear();
                self.coming.clear();
                self.dirty = true;
            }
            ctx.request_repaint();
        }
        if !rules.is_empty() || screenshot.is_some() {
            drop(store);
            for change in rules {
                let text = match &change {
                    RuleChange::Add(r) => tr!("An assistant added the rule \"{}\"", r.name),
                    RuleChange::Remove(id) => {
                        let Some(at) = self.settings.rules.iter().position(|r| r.id() == *id) else { continue };
                        // The rule being looked at stays the same one.
                        self.rule_index -= (at < self.rule_index) as usize;
                        tr!("An assistant removed the rule \"{}\"", self.settings.rules[at].name)
                    }
                };
                self.toast(false, text);
                change.apply(&mut self.settings.rules);
                self.apply_settings();
            }
            if let Some(png) = screenshot {
                self.receive_screenshot(ctx, &png);
            }
            return ctx.request_repaint();
        }
        if !self.dirty {
            if !traffic {
                return;
            }
            let since = self.rebuilt.elapsed();
            if since < Duration::from_millis(80) {
                ctx.request_repaint_after(Duration::from_millis(80) - since);
                return;
            }
        }
        self.dirty = false;
        self.seen_rev = store.rev();
        self.rebuilt = Instant::now();
        self.bytes = store.bytes();
        self.rejected.clone_from(&store.rejected);
        self.phones.clone_from(&store.phones);
        // Cloning the Arcs is cheap and lets the proxy continue while we filter.
        let all: Vec<Arc<Flow>> = store.flows().filter(|f| f.source.key.as_ref() != crate::proxy::API_SOURCE).cloned().collect();
        drop(store);
        self.total = all.len();
        let mut apps = all.iter().filter_map(|f| f.source.app.as_ref());
        let first = apps.next();
        self.many_apps = apps.any(|a| Some(a) != first);
        self.update_sources(&all);
        let base: Vec<Arc<Flow>> = all.into_iter().filter(|f| self.filter.matches_base(f)).collect();
        self.hosts = list::host_stats(&base, &self.filter.hosts_off);
        self.timeline = base.into_iter().filter(|f| self.filter.matches_host(f)).collect();
        self.rows = self.timeline.iter().filter(|f| self.filter.matches_range(f)).cloned().collect();
        self.stats = list::Stats::of(&self.rows);
        self.sort.apply(&mut self.rows);
    }

    fn selected_flow(&self) -> Option<Arc<Flow>> {
        self.store.lock().get(self.selected?).cloned()
    }

    fn select(&mut self, id: Option<FlowId>) {
        if self.selected != id {
            self.selected = id;
        }
    }

    fn move_selection(&mut self, step: isize) {
        if self.rows.is_empty() {
            return;
        }
        let at = self.selected.and_then(|id| self.rows.iter().position(|f| f.id == id));
        let next = match at {
            Some(i) => (i as isize + step).clamp(0, self.rows.len() as isize - 1) as usize,
            None => self.rows.len() - 1,
        };
        self.select(Some(self.rows[next].id));
        self.scroll_to_selected = true;
    }

    /// Clears what the open tab shows: one device, or everything.
    fn clear(&mut self) {
        let source = self.filter.source.clone().filter(|_| self.sources.len() > 1);
        self.clear_source(source.as_deref());
    }

    fn clear_source(&mut self, source: Option<&str>) {
        self.store.lock().clear(source);
        self.filter.range = None;
        self.timeline_end = None;
        if self.selected_flow().is_none() {
            self.select(None);
        }
        self.dirty = true;
    }

    /// From 0 to 1: how much of a request is there while its host is being turned on or off.
    fn host_part(&self, f: &Flow) -> f32 {
        let Some(at) = self.hosts_moved else { return 1.0 };
        let t = egui::emath::easing::cubic_in_out((at.elapsed().as_secs_f32() / HOST_FOLD).min(1.0));
        if self.filter.leaving.contains(&f.host) {
            1.0 - t
        } else if self.coming.contains(&f.host) {
            t
        } else {
            1.0
        }
    }

    fn source_tab(&self) -> Option<&SourceTab> {
        let key = self.filter.source.as_ref()?;
        self.sources.iter().find(|s| s.key == *key && s.live)
    }

    /// Switches to the tab of a device. Each tab keeps its own open request.
    fn set_source(&mut self, key: Option<Arc<str>>) {
        if self.filter.source == key {
            return;
        }
        match self.selected {
            Some(id) => self.selected_in.insert(self.filter.source.clone(), id),
            None => self.selected_in.remove(&self.filter.source),
        };
        let open = self.selected_in.get(&key).copied().filter(|id| self.store.lock().get(*id).is_some());
        self.filter.source = key;
        self.filter.range = None;
        self.timeline_end = None;
        self.select(open);
        self.scroll_to_selected = open.is_some();
        self.dirty = true;
    }

    /// Collects the tabs: everything that sent a request, plus what is being inspected.
    fn update_sources(&mut self, flows: &[Arc<Flow>]) {
        use crate::sources::Link;
        use egui_phosphor::regular as icon;
        let mut found: Vec<SourceTab> = vec![];
        let mut add = |order: &mut Vec<Arc<str>>, key: &str, name: &str, glyph: &'static str| -> usize {
            if let Some(i) = found.iter().position(|s| s.key.as_ref() == key) {
                return i;
            }
            let at = order.iter().position(|k| k.as_ref() == key).unwrap_or_else(|| {
                order.push(key.into());
                order.len() - 1
            });
            let color = theme::SOURCES[at % theme::SOURCES.len()];
            found.push(SourceTab { key: order[at].clone(), name: name.to_owned(), glyph, color, count: 0, errors: 0, live: false });
            found.len() - 1
        };
        let on = |l: &Link| matches!(l, Link::On | Link::Waiting);
        let now = OffsetDateTime::now_utc();
        let mut running: HashSet<String> = self.view.devices.iter().filter(|d| on(&d.link)).map(|d| d.source_key()).collect();
        running.extend(self.view.browsers.iter().filter(|b| on(&b.link)).map(|b| b.source_key()));
        if on(&self.view.system_proxy) {
            running.insert("shared".into());
        }
        // What was just turned off loses its tab, until it sends something again.
        for key in self.running.difference(&running) {
            self.closed.insert(key.clone(), now);
        }
        self.closed.retain(|k, _| !running.contains(k));
        self.running = running;
        let mut latest = HashMap::<usize, OffsetDateTime>::new();
        for d in self.view.devices.iter().filter(|d| on(&d.link)) {
            add(&mut self.source_order, &d.source_key(), &d.name, if d.is_emulator { icon::DESKTOP } else { icon::DEVICE_MOBILE });
        }
        for b in self.view.browsers.iter().filter(|b| on(&b.link)) {
            add(&mut self.source_order, &b.source_key(), &b.name, icon::GLOBE);
        }
        let mut counts = std::collections::HashMap::<usize, (usize, usize)>::new();
        for f in flows {
            let glyph = match f.source.kind {
                SourceKind::Android if f.source.is_emulator => icon::DESKTOP,
                SourceKind::Android | SourceKind::IosSimulator => icon::DEVICE_MOBILE,
                SourceKind::Browser => icon::GLOBE,
                SourceKind::Shared if f.source.key.starts_with("lan:") => icon::DEVICE_MOBILE,
                SourceKind::Shared => icon::LAPTOP,
                SourceKind::Composer => icon::PENCIL_SIMPLE_LINE,
                SourceKind::Imported => icon::FILE_TEXT,
            };
            let i = add(&mut self.source_order, &f.source.key, &f.source.name, glyph);
            let at = latest.entry(i).or_insert(f.started);
            *at = (*at).max(f.started);
            let c = counts.entry(i).or_default();
            if !self.filter.hosts_off.contains(&f.host) {
                c.0 += 1;
                c.1 += f.is_error() as usize;
            }
        }
        for (i, (count, errors)) in counts {
            (found[i].count, found[i].errors) = (count, errors);
        }
        for (i, s) in found.iter_mut().enumerate() {
            s.live = self.running.contains(s.key.as_ref()) || self.closed.get(s.key.as_ref()).is_none_or(|off| latest.get(&i).is_some_and(|at| at > off));
        }
        // Two phones of the same model need more than the model name.
        let names: Vec<String> = found.iter().map(|s| s.name.clone()).collect();
        for s in &mut found {
            if names.iter().filter(|n| **n == s.name).count() > 1 {
                let id = s.key.rsplit(':').next().unwrap_or_default();
                let tail: String = id.chars().skip(id.chars().count().saturating_sub(4)).collect();
                s.name = format!("{} ({tail})", s.name);
            }
        }
        found.sort_by_key(|s| self.source_order.iter().position(|k| *k == s.key));
        self.sources = found;
        if self.filter.source.is_some() && self.source_tab().is_none() {
            self.filter.source = None;
        }
    }

    fn can_stop(&self, key: &str) -> bool {
        use crate::sources::Link;
        self.view.devices.iter().any(|d| d.source_key() == key && matches!(d.link, Link::On | Link::Waiting))
            || self.view.browsers.iter().any(|b| b.source_key() == key && b.link == Link::On)
    }

    fn stop_source(&mut self, key: &str) {
        if let Some(d) = self.view.devices.iter().find(|d| d.source_key() == key) {
            self.hub.stop_android(&d.serial);
        } else if let Some(b) = self.view.browsers.iter().find(|b| b.source_key() == key) {
            self.hub.close_browser(&b.name);
        }
    }

    fn send(&mut self, spec: RequestSpec) -> Result<(), String> {
        let id = self.engine.send(spec)?;
        // Make sure the new request is visible.
        self.set_source(None);
        if self.filter.range.take().is_some() {
            self.dirty = true;
        }
        self.select(Some(id));
        self.tab = DetailTab::Response;
        self.scroll_to_selected = true;
        Ok(())
    }

    fn keys(&mut self, ctx: &egui::Context) {
        if self.about.is_removing() {
            return;
        }
        use egui::{Key, KeyboardShortcut as S, Modifiers as M};
        let pressed = |m: M, k: Key| ctx.input_mut(|i| i.consume_shortcut(&S::new(m, k)));
        if pressed(M::COMMAND, Key::E) {
            self.in_client = !self.in_client;
        }
        if pressed(M::NONE, Key::F1) {
            self.open_help(None);
        }
        if self.in_client {
            // The rest would act on traffic that is not on screen.
            if pressed(M::COMMAND, Key::N) || pressed(M::COMMAND, Key::T) {
                self.new_request();
            }
            return self.client_keys(ctx);
        }
        if pressed(M::COMMAND | M::SHIFT, Key::F) {
            self.focus_filter = true;
        }
        if pressed(M::COMMAND, Key::F) {
            let in_body = self.selected.is_some() && matches!(self.tab, DetailTab::Response | DetailTab::Payload);
            match (in_body, self.tab) {
                (true, DetailTab::Response) => self.body[1].focus_search = true,
                (true, _) => self.body[0].focus_search = true,
                _ => self.focus_filter = true,
            }
        }
        if pressed(M::COMMAND, Key::P) {
            self.palette = if self.palette.is_some() { None } else { Some(Default::default()) };
        }
        if pressed(M::COMMAND, Key::K) {
            self.clear();
        }
        if pressed(M::COMMAND, Key::N) {
            self.new_request();
        }
        if pressed(M::COMMAND, Key::R)
            && let Some(f) = self.selected_flow()
        {
            self.resend(&f);
        }
        for (i, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].into_iter().enumerate() {
            let tabs: Vec<Arc<str>> = self.sources.iter().filter(|s| s.live).map(|s| s.key.clone()).collect();
            if tabs.len() > 1 && i <= tabs.len() && pressed(M::COMMAND, key) {
                self.set_source((i > 0).then(|| tabs[i - 1].clone()));
            }
        }
        if pressed(M::COMMAND, Key::Comma) {
            self.dialog = Some(Dialog::Settings);
        }
        if self.dialog.is_some() || self.palette.is_some() || self.pause_edit.is_some() || ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        if pressed(M::COMMAND, Key::ArrowUp) || pressed(M::NONE, Key::Home) {
            self.jump = Some(list::Jump::First);
        }
        if pressed(M::COMMAND, Key::ArrowDown) || pressed(M::NONE, Key::End) {
            self.jump = Some(list::Jump::Last);
        }
        if pressed(M::NONE, Key::ArrowDown) {
            self.move_selection(1);
        }
        if pressed(M::NONE, Key::ArrowUp) {
            self.move_selection(-1);
        }
        if pressed(M::NONE, Key::Escape) {
            self.select(None);
        }
    }

    fn resend(&mut self, f: &Flow) {
        if f.method == "CONNECT" || f.is_ws {
            return self.toast(true, tl("Only regular HTTP requests can be sent again"));
        }
        if f.req_body.truncated || f.req_body.evicted {
            return self.toast(true, tl("The full request body is no longer in memory, so it cannot be sent again"));
        }
        let spec = RequestSpec {
            method: f.method.clone(),
            url: f.url.clone(),
            headers: f.req_headers.clone(),
            body: f.req_body.raw.clone(),
        };
        if let Err(e) = self.send(spec) {
            self.toast(true, e);
        }
    }

    fn import_har(&mut self, path: &std::path::Path) {
        let engine = self.engine.clone();
        let result = std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|t| crate::har::import(&t, || engine.next_id()));
        match result {
            Ok(flows) => {
                self.toast(false, tr!("Imported {} requests", flows.len()));
                let mut store = self.store.lock();
                flows.into_iter().for_each(|f| store.insert(f));
            }
            Err(e) => self.toast(true, tr!("Could not open the file: {}", e)),
        }
    }

    fn export_har(&mut self) {
        let har = crate::har::export(&self.rows);
        let count = har["log"]["entries"].as_array().map_or(0, Vec::len);
        match save_file("tapline.har", har.to_string().as_bytes()) {
            Some(Ok(())) => self.toast(false, tr!("Exported {} requests. The file includes cookies and tokens", count)),
            Some(Err(e)) => self.toast(true, tr!("Could not save: {}", e)),
            None => {}
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.refresh(&ctx);
        self.client_work(&ctx);
        self.keys(&ctx);
        for file in ctx.input(|i| i.raw.dropped_files.clone()) {
            let ours = file.path().extension().is_some_and(|e| e == "json") && std::fs::read_to_string(file.path()).is_ok_and(|t| t.contains("\"tapline\""));
            if ours { self.import_rules(file.path()) } else { self.import_har(file.path()) }
        }
        theme::set_animations(&ctx, self.settings.animations);
        let p = theme::palette(ui);
        let around = |m: Margin| Frame::new().fill(p.frame).inner_margin(m);
        egui::Panel::left("sidebar").default_size(264.0).size_range(220.0..=400.0).resizable(true).show_separator_line(false)
            .frame(around(Margin::ZERO))
            .show(ui, |ui| {
                self.sidebar(ui);
            });
        if self.in_client {
            self.show_client(ui);
            self.dialogs(&ctx);
            self.palette_ui(&ctx);
            self.pause_dialog(&ctx);
            return self.show_toasts(&ctx);
        }
        egui::Panel::top("toolbar").show_separator_line(false).frame(around(Margin { left: 4, right: 12, top: 10, bottom: 8 })).show(ui, |ui| {
            self.toolbar(ui);
        });
        if self.sources.iter().filter(|s| s.live).count() > 1 {
            egui::Panel::top("sources").exact_size(36.0).show_separator_line(false).frame(around(Margin::ZERO)).show(ui, |ui| {
                self.source_tabs(ui, p);
            });
        }
        if self.testing.session.as_ref().is_some_and(|s| s.ended.is_none()) {
            egui::Panel::top("session").exact_size(44.0).show_separator_line(false).frame(Frame::new().fill(p.frame.lerp_to_gamma(p.accent, 0.14))).show(ui, |ui| self.session_bar(ui));
        }
        // The content is a sheet lying on the frame.
        let sheet = egui::CornerRadius { nw: 14, ..Default::default() };
        let area = ui.available_rect_before_wrap();
        ui.painter().rect_filled(area, 0, p.frame);
        ui.painter().rect_filled(area, sheet, p.ground);
        egui::Panel::bottom("status").show_separator_line(false).frame(Frame::new().fill(p.panel).inner_margin(Margin::symmetric(14, 5))).show(ui, |ui| self.status_bar(ui));
        let mut activity = self.settings.activity && self.total > 0;
        egui::Panel::bottom("activity").exact_size(timeline::HEIGHT).show_separator_line(false).frame(Frame::new().fill(p.panel))
            .show_collapsible(ui, &mut activity, |ui| self.activity(ui));

        if let Some(f) = self.selected_flow() {
            self.detail = Some(f);
        }
        let mut open = self.selected.is_some();
        let max = (ui.available_width() - 360.0).max(340.0);
        let shown = egui::Panel::right("detail").default_size(580.0).size_range(340.0..=max).resizable(true)
            .frame(Frame::new().fill(p.ground))
            .show_collapsible(ui, &mut open, |ui| {
                if let Some(flow) = self.detail.clone() {
                    self.show_detail(ui, &flow);
                }
            })
            .is_some();
        if !shown && self.detail.is_some() && self.selected.is_none() {
            // Fully closed: free the parsed body.
            self.detail = None;
            self.body = Default::default();
        }
        egui::CentralPanel::no_frame().show(ui, |ui| self.list(ui));
        self.dialogs(&ctx);
        self.palette_ui(&ctx);
        self.pause_dialog(&ctx);
        self.show_toasts(&ctx);
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| t.until > now);
        let Some(next) = self.toasts.iter().map(|t| t.until).min() else { return };
        ctx.request_repaint_after(next - now);
        let mut dismissed = None;
        egui::Area::new(egui::Id::unique("toasts")).order(egui::Order::Tooltip)
            .anchor(egui::Align2::RIGHT_BOTTOM, [-16.0, -42.0])
            .show(ctx, |ui| {
                let p = theme::palette(ui);
                for (i, t) in self.toasts.iter().enumerate() {
                    let color = if t.notice.error { p.error } else { p.accent };
                    // Slides in from the right, fades out at the end.
                    let age = t.since.elapsed().as_secs_f32();
                    let left = t.until.saturating_duration_since(Instant::now()).as_secs_f32();
                    let come = if widgets::animated(ui) { egui::emath::easing::cubic_out((age / 0.22).min(1.0)) } else { 1.0 };
                    if age < 0.25 || left < 0.25 {
                        ctx.request_repaint();
                    }
                    ui.set_opacity(come.min((left / 0.2).min(1.0)));
                    let r = Frame::popup(ui.style()).outer_margin(Margin { left: ((1.0 - come) * 40.0) as i8, ..Default::default() }).inner_margin(Margin::symmetric(14, 10)).stroke(egui::Stroke::new(1.0, color)).show(ui, |ui| {
                        ui.set_max_width(400.0);
                        ui.horizontal(|ui| {
                            let icon = if t.notice.error { egui_phosphor::regular::WARNING } else { egui_phosphor::regular::CHECK };
                            ui.label(egui::RichText::new(icon).color(color));
                            ui.add(egui::Label::new(&t.notice.text).wrap());
                        });
                    });
                    if r.response.interact(egui::Sense::click()).on_hover_text(tl("Dismiss")).clicked() {
                        dismissed = Some(i);
                    }
                }
            });
        if let Some(i) = dismissed {
            self.toasts.remove(i);
        }
    }

    /// Restores proxies on devices and the system. Safe to call more than once.
    pub fn shut_down(&mut self) {
        self.client.store();
        self.rt.block_on(self.hub.shut_down());
    }
}

impl eframe::App for App {
    // Also runs while the window is hidden.
    fn logic(&mut self, _: &egui::Context, _: &mut eframe::Frame) {
        self.update_work();
    }
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.about.wait(&self.rt);
        if self.about.is_removed() {
            // The window is written to its file once more at about this moment.
            for _ in 0..5 {
                crate::uninstall::clear(&self.dir);
                std::thread::sleep(Duration::from_millis(100));
            }
            return;
        }
        // After a removal that did not go through, this tries once more.
        self.hub.shut_down_again();
        self.shut_down();
    }
}

/// Ctrl+C in a terminal must not leave a phone pointing at a dead proxy.
fn clean_up_on_signal(rt: &tokio::runtime::Runtime, hub: Hub) {
    rt.spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else { return };
            tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
        }
        #[cfg(not(unix))]
        if tokio::signal::ctrl_c().await.is_err() {
            return;
        }
        hub.shut_down().await;
        std::process::exit(0);
    });
}

/// Seconds that requests take to fold away when their host is turned off.
const HOST_FOLD: f32 = 0.3;

/// Asks where to save. `None` means the user cancelled.
pub(crate) fn save_file(name: &str, data: &[u8]) -> Option<std::io::Result<()>> {
    let path = rfd::FileDialog::new().set_file_name(name).save_file()?;
    Some(std::fs::write(path, data))
}
