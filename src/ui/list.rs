//! Toolbar, device tabs and request table.

use crate::i18n::{count, tl, tr};
use super::dialogs::Dialog;
use super::theme::{Palette, palette, semibold};
use super::widgets::*;
use super::{App, clock, timeline};
use crate::body::{human_duration, human_size};
use crate::export;
use crate::filter::KindTab;
use crate::model::*;
use crate::proxy::Throttle;
use crate::settings::ThemeChoice;
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icon;
use std::sync::Arc;
use time::OffsetDateTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Started,
    Status,
    Method,
    Host,
    Path,
    Size,
    Duration,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Sort {
    pub by: SortBy,
    pub descending: bool,
}

impl Sort {
    pub fn apply(self, rows: &mut [Arc<Flow>]) {
        match self.by {
            SortBy::Started => {}
            SortBy::Status => rows.sort_by_key(|f| f.status.unwrap_or(0)),
            SortBy::Method => rows.sort_by(|a, b| a.method.cmp(&b.method)),
            SortBy::Host => rows.sort_by(|a, b| a.host.cmp(&b.host)),
            SortBy::Path => rows.sort_by(|a, b| a.path.cmp(&b.path)),
            SortBy::Size => rows.sort_by_key(|f| f.res_body.wire_len),
            SortBy::Duration => rows.sort_by_key(|f| f.timing.total),
            SortBy::Source => rows.sort_by(|a, b| (&a.source.name, &a.source.app).cmp(&(&b.source.name, &b.source.app))),
        }
        if self.descending {
            rows.reverse();
        }
    }

    /// Ascending, then descending, then back to arrival order.
    fn click(&mut self, by: SortBy) {
        *self = match (self.by == by, self.descending) {
            (false, _) => Self { by, descending: false },
            (true, false) => Self { by, descending: true },
            (true, true) => Self::default(),
        };
    }
}

pub struct HostStat {
    pub host: String,
    pub count: usize,
    pub errors: usize,
}

/// Hosts that are off stay in the list without traffic, so they can be turned on again.
pub fn host_stats(flows: &[Arc<Flow>], off: &std::collections::BTreeSet<String>) -> Vec<HostStat> {
    let mut map = std::collections::HashMap::<&str, (usize, usize)>::from_iter(off.iter().map(|h| (h.as_str(), (0, 0))));
    for f in flows {
        let e = map.entry(&f.host).or_default();
        e.0 += 1;
        e.1 += f.is_error() as usize;
    }
    let mut out: Vec<HostStat> =
        map.into_iter().map(|(h, (count, errors))| HostStat { host: h.to_owned(), count, errors }).collect();
    // Alphabetical, so rows do not jump around while traffic arrives.
    out.sort_by(|a, b| a.host.cmp(&b.host));
    out
}

/// Totals of the requests that are shown.
#[derive(Default)]
pub struct Stats {
    pub requests: usize,
    pub failed: usize,
    pub average: std::time::Duration,
    pub received: u64,
}

impl Stats {
    pub fn of(rows: &[Arc<Flow>]) -> Self {
        let times = rows.iter().filter(|f| f.method != "CONNECT" && !f.is_stream()).filter_map(|f| f.timing.total);
        let (sum, n) = times.fold((std::time::Duration::ZERO, 0u32), |(s, n), t| (s + t, n + 1));
        Self {
            requests: rows.len(),
            failed: rows.iter().filter(|f| f.is_error()).count(),
            average: sum / n.max(1),
            received: rows.iter().map(|f| f.res_body.wire_len).sum(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Jump {
    First,
    Last,
}

/// A device, browser or other origin of requests.
#[derive(Clone)]
pub struct SourceTab {
    pub key: Arc<str>,
    pub name: String,
    pub glyph: &'static str,
    pub color: Color32,
    pub count: usize,
    pub errors: usize,
    /// Has a tab. Turning a device off closes it; its requests stay under All.
    pub live: bool,
}

enum TabAction {
    Clear(Option<Arc<str>>),
    Stop(Arc<str>),
}

impl App {
    /// One tab per device or browser, attached to the list below. Only shown when there is a choice.
    pub(super) fn source_tabs(&mut self, ui: &mut Ui, sheet: &Palette) {
        let p = palette(ui);
        let mut chosen = None;
        let mut action = None;
        let height = ui.available_height();
        egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.add_space(14.0);
                let total = self.sources.iter().map(|s| s.count).sum();
                let failed = self.sources.iter().map(|s| s.errors).sum();
                let all = SourceTab { key: "".into(), name: tl("All").into(), glyph: icon::STACK, color: p.muted, count: total, errors: failed, live: true };
                for (i, s) in std::iter::once(&all).chain(self.sources.iter().filter(|s| s.live)).enumerate() {
                    let on = if i == 0 { self.filter.source.is_none() } else { self.filter.source.as_ref() == Some(&s.key) };
                    let ink = if on { sheet.ink } else { p.ink };
                    let quiet = if on { sheet.muted } else { p.muted };
                    let bad = if on { sheet.error } else { p.error };
                    let mut job = egui::text::LayoutJob::simple_singleline(s.name.clone(), semibold(13.5), ink);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(170.0);
                    let name = ui.painter().layout_job(job);
                    let count = ui.painter().layout_no_wrap(s.count.to_string(), FontId::proportional(12.0), quiet);
                    let errors = (s.errors > 0).then(|| ui.painter().layout_no_wrap(s.errors.to_string(), semibold(11.5), bad));
                    let badge = errors.as_ref().map_or(0.0, |g| g.size().x + 18.0);
                    let width = 14.0 + 22.0 + name.size().x + 9.0 + count.size().x + badge + 14.0;
                    let (rect, r) = ui.allocate_exact_size(vec2(width, height), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, &s.name));
                    let t = ui.ctx().animate_bool_responsive(r.id.with("on"), on);
                    let hover = ui.ctx().animate_bool_responsive(r.id.with("hover"), (r.hovered() || r.has_focus()) && !on);
                    let round = egui::CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
                    ui.painter().rect_filled(rect, round, p.hover.gamma_multiply(hover));
                    ui.painter().rect_filled(rect, round, sheet.ground.gamma_multiply(t));
                    let line = Rect::from_min_size(rect.min + vec2(10.0, 0.0), vec2(rect.width() - 20.0, 2.5));
                    ui.painter().rect_filled(line, 1, p.accent.gamma_multiply(t));
                    let y = rect.center().y;
                    let mut x = rect.left() + 14.0;
                    ui.painter().text(pos2(x, y), Align2::LEFT_CENTER, s.glyph, FontId::proportional(16.0), if i == 0 { quiet } else { s.color });
                    x += 22.0;
                    for (g, gap) in [(name, 9.0), (count, 8.0)] {
                        let w = g.size().x;
                        ui.painter().galley(pos2(x, y - g.size().y / 2.0), g, ink);
                        x += w + gap;
                    }
                    if let Some(g) = errors {
                        let pill = Rect::from_center_size(pos2(x + g.size().x / 2.0 + 5.0, y), g.size() + vec2(10.0, 2.0));
                        ui.painter().rect_filled(pill, 6, bad.gamma_multiply(0.16));
                        ui.painter().galley(pill.center() - g.size() / 2.0, g, bad);
                    }
                    let was_on = ui.data(|d| d.get_temp(r.id)).unwrap_or(false);
                    if on != was_on {
                        ui.data_mut(|d| d.insert_temp(r.id, on));
                        if on {
                            r.scroll_to_me(None);
                        }
                    }
                    if r.clicked() {
                        chosen = Some((i > 0).then(|| s.key.clone()));
                    }
                    let shortcut = if i < 9 { tr!(" (Cmd+{})", i + 1) } else { String::new() };
                    let hint = if i == 0 { tr!("Requests from every device{}", shortcut) } else { tr!("Only requests from {}{}", s.name, shortcut) };
                    let r = r.on_hover_text(hint);
                    r.context_menu(|ui| {
                        if ui.button(if i == 0 { tl("Clear all requests").to_owned() } else { tr!("Clear requests from {}", s.name) }).clicked() {
                            action = Some(TabAction::Clear((i > 0).then(|| s.key.clone())));
                        }
                        if i > 0 && self.can_stop(&s.key) && ui.button(tl("Stop inspecting")).clicked() {
                            action = Some(TabAction::Stop(s.key.clone()));
                        }
                    });
                }
            });
        });
        if let Some(key) = chosen {
            self.set_source(key);
        }
        match action {
            Some(TabAction::Clear(key)) => self.clear_source(key.as_deref()),
            Some(TabAction::Stop(key)) => self.stop_source(&key),
            None => {}
        }
    }

    pub(super) fn toolbar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let wide = ui.available_width() > 800.0;
        let named = |glyph: &str, text: &str| if wide { format!("{glyph}  {text}") } else { glyph.to_owned() };
        ui.horizontal(|ui| {
            let on = self.engine.is_capturing();
            let (glyph, text, color) =
                if on { (icon::PAUSE, tl("Pause"), p.ink) } else { (icon::RECORD, tl("Resume"), p.error) };
            let label = RichText::new(format!("{glyph}  {text}")).color(color);
            let hint = if on { tl("Stop recording. Apps keep working") } else { tl("Record new requests") };
            if ui.add(egui::Button::new(label).min_size(vec2(86.0, 28.0))).on_hover_text(hint).clicked() {
                self.engine.set_capturing(!on);
            }
            // Red only under the pointer: a red button at rest looks like a problem.
            ui.scope(|ui| {
                let hovered = &mut ui.visuals_mut().widgets.hovered;
                (hovered.fg_stroke.color, hovered.bg_stroke.color) = (p.error, p.error);
                let button = egui::Button::new(tr!("{}  Clear", icon::TRASH)).min_size(vec2(82.0, 28.0));
                let from = self.source_tab().map_or(tl("requests").to_owned(), |s| tr!("requests from {}", s.name));
                if ui.add_enabled(self.total > 0, button).on_hover_text(tr!("Delete {}, except pinned ones (Cmd+K)", from)).clicked() {
                    self.clear();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.more_menu(ui);
                let (glyph, hint) = if ui.ctx().theme() == egui::Theme::Dark { (icon::SUN, tl("Switch to light theme")) } else { (icon::MOON, tl("Switch to dark theme")) };
                if icon_button(ui, glyph, hint).clicked() {
                    self.toggle_theme(ui.ctx());
                }
                let active = self.settings.rules.iter().filter(|r| r.enabled).count();
                let label = if active > 0 { format!("{} ({active})", named(icon::SHUFFLE, tl("Rules"))) } else { named(icon::SHUFFLE, tl("Rules")) };
                if ui.button(label).on_hover_text(tl("Rules: mock, block, delay or redirect requests")).clicked() {
                    self.dialog = Some(Dialog::Rules);
                }
                let r = ui.button(named(icon::FLASK, tl("Test"))).on_hover_text(tl("Test sessions, checks, playback, crashes"));
                egui::Popup::menu(&r).show(|ui| self.test_menu(ui));
                let mut t = self.settings.throttle;
                let color = if t == Throttle::None { p.ink } else { p.warn };
                egui::ComboBox::from_id_salt("throttle").width(118.0).selected_text(RichText::new(t.label()).color(color)).show_ui(ui, |ui| {
                    for o in Throttle::ALL {
                        let r = ui.selectable_value(&mut t, o, o.label());
                        if !o.hint().is_empty() {
                            r.on_hover_text(o.hint());
                        }
                    }
                });
                if t != self.settings.throttle {
                    self.settings.throttle = t;
                    self.apply_settings();
                }
                self.filter_box(ui, p);
            });
        });
    }

    pub(super) fn toggle_theme(&mut self, ctx: &egui::Context) {
        self.settings.theme = if ctx.theme() == egui::Theme::Dark { ThemeChoice::Light } else { ThemeChoice::Dark };
        super::theme::set_theme(ctx, self.settings.theme);
        self.apply_settings();
    }

    fn filter_box(&mut self, ui: &mut Ui, p: &Palette) {
        let hint = tr!("{}  Filter by URL, or status:4xx  method:post  body:token", icon::MAGNIFYING_GLASS);
        let width = ui.available_width();
        let r = clearable(ui, "filter", &mut self.filter.text, hint, width);
        self.dirty |= r.changed();
        let r = r.on_hover_ui(|ui| {
            ui.set_max_width(340.0);
            ui.label(tl("Words match the URL, method and status. Narrow it down with:"));
            for (k, v) in [
                ("status:4xx", tl("status code, or status:failed")),
                ("method:post", "HTTP method"),
                ("host:api", tl("host name")),
                ("app:shop", tl("app, while chosen apps are inspected")),
                ("type:json", tl("content type")),
                ("body:token", tl("text inside bodies")),
                ("check:failed", tl("did not pass one of your checks")),
                ("larger:100k", tl("response size")),
                ("slower:500ms", tl("duration")),
                ("-images", tl("leave out matches")),
            ] {
                ui.horizontal(|ui| {
                    fixed_label(ui, 110.0, RichText::new(k).monospace().color(p.key));
                    muted(ui, v);
                });
            }
        });
        if std::mem::take(&mut self.focus_filter) {
            r.request_focus();
        }
    }

    pub(super) fn more_menu(&mut self, ui: &mut Ui) {
        let r = icon_button(ui, icon::DOTS_THREE_VERTICAL, tl("More"));
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(230.0);
            if ui.button(tl("All commands (Cmd+P)")).clicked() {
                self.palette = Some(Default::default());
            }
            if ui.button(tl("Find problems")).clicked() {
                self.open_insights();
            }
            if check(ui, &mut self.settings.no_cache, tl("No caching")).on_hover_text(tl("Servers send everything again instead of \"304 Not Modified\"")).changed() {
                self.apply_settings();
            }
            ui.separator();
            if ui.add_enabled(!self.rows.is_empty(), egui::Button::new(tl("Export shown requests (HAR)"))).clicked() {
                self.export_har();
            }
            if ui.button(tl("Import HAR file")).clicked()
                && let Some(path) = rfd::FileDialog::new().add_filter("HAR", &["har", "json"]).pick_file()
            {
                self.import_har(&path);
            }
            ui.separator();
            if ui.button(tl("User guide (F1)")).clicked() {
                self.open_help(None);
            }
            if ui.button(tl("Setup guide")).clicked() {
                self.dialog = Some(Dialog::Setup(Default::default()));
            }
            if ui.button(tl("Settings (Cmd+,)")).clicked() {
                self.dialog = Some(Dialog::Settings);
            }
            if ui.button(tl("Updates")).clicked() {
                self.open_update();
            }
            if ui.button(tl("About Tapline")).clicked() {
                self.dialog = Some(Dialog::About);
            }
        });
    }

    pub(super) fn status_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.style_mut().override_font_id = Some(FontId::proportional(12.0));
            if self.view.shared_port > 0 {
                let host = if self.view.lan {
                    self.addresses.first().map_or("0.0.0.0".into(), |a| a.ip.to_string())
                } else {
                    "127.0.0.1".into()
                };
                let addr = format!("{host}:{}", self.view.shared_port);
                let r = ui.add(egui::Label::new(RichText::new(tr!("Proxy {}", addr)).color(p.muted)).sense(Sense::click()));
                if r.on_hover_text(tl("Click to copy")).clicked() {
                    copy(ui, addr);
                }
            }
            if let Some(on) = &self.settings.playback {
                let text = RichText::new(tr!("{}  Playing back {} responses", icon::PLAY_CIRCLE, on.count)).color(p.violet);
                if ui.add(egui::Button::new(text).frame(false)).on_hover_text(tl("Requests are answered from a recording. Click to stop")).clicked() {
                    self.dialog = Some(Dialog::Playback);
                }
            }
            if self.settings.no_cache {
                ui.label(RichText::new(tl("No caching")).color(p.warn));
            }
            if self.mcp.is_some() {
                ui.label(RichText::new(tl("AI access on")).color(p.accent)).on_hover_text(tl("Assistants with the token can read captured traffic. Change this in Settings"));
            }
            if self.settings.accept_invalid_certs {
                let text = tl("Untrusted server certificates accepted");
                let label = if ui.available_width() > 560.0 { format!("{}  {text}", icon::WARNING) } else { icon::WARNING.to_owned() };
                ui.label(RichText::new(label).color(p.warn)).on_hover_text(text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.version_button(ui);
                ui.add_space(8.0);
                muted(ui, tr!("{} of {} MB in memory", self.bytes / 1_048_576, self.settings.memory_mb));
                ui.add_space(8.0);
                if self.total > 0 {
                    let on = self.settings.activity;
                    let text = RichText::new(tr!("{}  Activity", if on { icon::CARET_DOWN } else { icon::CARET_UP })).color(if on { p.ink } else { p.accent });
                    if ui.add(egui::Button::new(text).frame(false)).on_hover_text(if on { tl("Fold the activity away") } else { tl("Show requests over time") }).clicked() {
                        self.settings.activity = !on;
                        self.apply_settings();
                    }
                    if self.rows.len() != self.total {
                        muted(ui, tr!("{} of {} requests", self.rows.len(), self.total));
                    } else if !on {
                        muted(ui, count(self.total, "request"));
                    }
                }
            });
        });
    }

    pub(super) fn list(&mut self, ui: &mut Ui) {
        if self.total == 0 {
            return self.welcome(ui);
        }
        self.kind_tabs(ui);
        if self.rows.is_empty() && !self.filter.is_active() {
            let off = self.hosts.iter().any(|h| h.count > 0);
            let (glyph, title, text) = match self.source_tab() {
                _ if off => (icon::EYE_SLASH, tl("All hosts here are off").to_owned(), tl("Their requests are still captured. Turn a host on in the sidebar to see them.")),
                Some(s) => (s.glyph, tr!("Waiting for requests from {}", s.name), tl("Use your app or page. Requests appear here as they happen.")),
                None => (icon::BROADCAST, tl("Waiting for requests").to_owned(), tl("Use your app or page. Requests appear here as they happen.")),
            };
            blank(ui, glyph, &title, text);
            if off {
                ui.vertical_centered(|ui| {
                    ui.add_space(8.0);
                    if ui.button(tl("Turn on all hosts")).clicked() {
                        self.all_hosts_on();
                    }
                });
            }
            return;
        }
        if self.rows.is_empty() {
            blank(ui, icon::FUNNEL, tl("No request matches the filter"), tl("New matching requests will appear here."));
            ui.vertical_centered(|ui| {
                ui.add_space(8.0);
                if ui.button(tl("Clear filters")).clicked() {
                    self.filter.reset();
                    self.dirty = true;
                }
            });
            return;
        }
        self.table(ui);
    }

    fn kind_tabs(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(8.0);
            let items: Vec<_> = KindTab::ALL.iter().map(|t| (*t, t.label().to_owned())).collect();
            if let Some(t) = tabs(ui, "kinds", self.filter.tab, &items) {
                self.filter.tab = t;
                self.dirty = true;
            }
            if self.filter.is_active() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if ui.link(tl("Clear filters")).clicked() {
                        self.filter.reset();
                        self.dirty = true;
                    }
                });
            }
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.line));
        ui.add_space(1.0);
    }

    fn table(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let width = ui.available_width();
        let (wide, medium) = (width > 860.0, width > 640.0);
        let mut columns = vec![(SortBy::Status, tl("Status"), 62.0), (SortBy::Method, tl("Method"), 66.0)];
        if medium {
            columns.push((SortBy::Host, tl("Host"), (width * 0.2).clamp(120.0, 260.0)));
        }
        columns.push((SortBy::Path, tl("Path"), 0.0));
        columns.extend([(SortBy::Size, tl("Size"), 74.0), (SortBy::Duration, tl("Time"), 82.0)]);
        if wide {
            // Only useful while requests from several devices are mixed.
            if self.filter.source.is_none() && self.sources.len() > 1 {
                columns.push((SortBy::Source, tl("Source"), if self.many_apps { 150.0 } else { 116.0 }));
            } else if self.many_apps {
                columns.push((SortBy::Source, tl("App"), 130.0));
            }
        }
        let slowest = self.rows.iter().filter(|f| f.method != "CONNECT" && !f.is_stream()).filter_map(|f| f.timing.total).max().unwrap_or_default().as_secs_f32().max(0.001);

        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
        ui.visuals_mut().widgets.noninteractive.bg_stroke.color = Color32::TRANSPARENT;
        let now = OffsetDateTime::now_utc();
        let glow = animated(ui);
        let whole = ui.max_rect();
        let mut t = TableBuilder::new(ui)
            // Column sets keep separate widths.
            .id_salt(("requests", columns.len()))
            .sense(Sense::click())
            .striped(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .auto_shrink(false)
            .stick_to_bottom(self.sort == Sort::default());
        for (_, _, w) in &columns {
            t = t.column(if *w == 0.0 { Column::remainder().at_least(120.0).clip(true) } else { Column::initial(*w).at_least(44.0).clip(true).resizable(true) });
        }
        if std::mem::take(&mut self.scroll_to_selected)
            && let Some(i) = self.selected.and_then(|id| self.rows.iter().position(|f| f.id == id))
        {
            t = t.scroll_to_row(i, None);
        } else if let Some(j) = self.jump.take() {
            t = match j {
                Jump::First => t.scroll_to_row(0, Some(egui::Align::Min)),
                Jump::Last => t.scroll_to_row(self.rows.len().saturating_sub(1), Some(egui::Align::Max)),
            };
        }
        let mut sort = self.sort;
        let mut clicked = None;
        let mut action = None;
        let other = self.selected;
        let mixed = self.sources.len() > 1 && self.filter.source.is_none();
        let color_of = |f: &Flow| self.sources.iter().find(|s| s.key == f.source.key).map(|s| s.color);
        let devices = self.sources.len() > 1;
        let named = columns.iter().any(|c| c.0 == SortBy::Source);
        let out = t.header(28.0, |mut h| {
            for (i, (by, name, _)) in columns.iter().enumerate() {
                h.col(|ui| {
                    if i == 0 {
                        ui.add_space(12.0);
                    }
                    let mut text = (*name).to_owned();
                    if sort.by == *by && sort != Sort::default() {
                        text = format!("{text} {}", if sort.descending { icon::CARET_DOWN } else { icon::CARET_UP });
                    }
                    let l = egui::Label::new(RichText::new(text).size(12.5).color(if sort.by == *by && sort != Sort::default() { p.ink } else { p.muted })).selectable(false).sense(Sense::click());
                    if ui.add(l).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        sort.click(*by);
                    }
                });
            }
        })
        .body(|body| {
            const ROW: f32 = 30.0;
            // How much of a row is there while its host is being turned on or off.
            let moving = self.hosts_moved;
            let part = |f: &Flow| self.host_part(f);
            let draw = |mut row: egui_extras::TableRow| {
                let f = &self.rows[row.index()];
                let part = part(f);
                row.set_selected(self.selected == Some(f.id));
                for (i, (by, _, _)) in columns.iter().enumerate() {
                    row.col(|ui| {
                        ui.multiply_opacity(part);
                        // New requests light up briefly, so they are easy to spot.
                        let age = (now - f.started).as_seconds_f32();
                        if glow && (0.0..0.9).contains(&age) {
                            let all = ui.max_rect().expand2(vec2(3.0, 0.0));
                            ui.painter().rect_filled(all, 0, p.accent.gamma_multiply(0.22 * (1.0 - age / 0.9)));
                            ui.ctx().request_repaint();
                        }
                        let chosen = self.selected == Some(f.id);
                        if !chosen && (!f.broken.is_empty() || matches!((&f.state, f.status), (FlowState::Failed(_), _) | (_, Some(500..)))) {
                            // Across the gap to the next column, so it reads as one row.
                            let all = Rect::from_center_size(ui.max_rect().center(), vec2(ui.max_rect().width() + 9.0, 34.0));
                            ui.painter().with_clip_rect(all.intersect(whole)).rect_filled(all, 0, p.error.gamma_multiply(0.09));
                        }
                        if i == 0 {
                            // The edge names the device while there is no column for it.
                            let color = if chosen { Some(p.accent) } else { color_of(f).filter(|_| mixed && !named) };
                            if let Some(c) = color {
                                let edge = Rect::from_min_size(ui.max_rect().left_top(), vec2(3.0, ui.max_rect().height()));
                                ui.painter().rect_filled(edge.shrink2(vec2(0.0, if chosen { 0.0 } else { 5.0 })), if chosen { 0 } else { 2 }, c);
                            }
                            ui.add_space(12.0);
                        }
                        if *by == SortBy::Source && mixed && let Some(c) = color_of(f) {
                            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                            ui.painter().circle_filled(dot.center(), 3.5, c);
                        }
                        cell(ui, p, f, *by, medium, slowest);
                    });
                }
                let r = row.response();
                if r.clicked() {
                    clicked = Some(f.id);
                }
                r.context_menu(|ui| {
                    if let Some(a) = row_menu(ui, f, other.is_some_and(|o| o != f.id), devices) {
                        action = Some((a, f.clone()));
                        ui.close();
                    }
                });
            };
            if moving.is_some() {
                let heights: Vec<f32> = self.rows.iter().map(|f| ROW * part(f)).collect();
                body.heterogeneous_rows(heights.into_iter(), draw);
            } else {
                body.rows(ROW, self.rows.len(), draw);
            }
        });
        // Reading older requests: one click goes back to following new ones.
        let below = out.content_size.y - out.inner_rect.height() - out.state.clamped_offset().y;
        let shown = ui.ctx().animate_bool_responsive(ui.scope_id().with("latest"), below > 160.0 && self.sort == Sort::default());
        if shown > 0.0 {
            let spot = Rect::from_center_size(out.inner_rect.center_bottom() - vec2(0.0, 8.0 + 18.0 * shown), vec2(96.0, 28.0));
            let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot));
            side.set_opacity(shown);
            let label = RichText::new(tr!("{}  Latest", icon::ARROW_DOWN)).color(p.on_accent).font(semibold(12.5));
            let button = egui::Button::new(label).fill(p.accent).stroke(Stroke::NONE).corner_radius(14).min_size(spot.size());
            if side.add(button).on_hover_text(tl("Go to the newest request (Cmd+Down). Cmd+Up goes to the first")).clicked() {
                self.jump = Some(Jump::Last);
                ui.ctx().request_repaint();
            }
        }
        if sort != self.sort {
            self.sort = sort;
            self.dirty = true;
        }
        if let Some(id) = clicked {
            self.select(Some(id));
            ui.ctx().memory_mut(|m| {
                if let Some(focus) = m.focused() {
                    m.surrender_focus(focus);
                }
            });
        }
        if let Some((a, f)) = action {
            self.run(ui.ctx(), a, &f);
        }
    }

    pub(super) fn run(&mut self, ctx: &egui::Context, action: RowAction, f: &Arc<Flow>) {
        let copy = |text: String| ctx.copy_text(text);
        match action {
            RowAction::Resend => self.resend(f),
            RowAction::Edit => {
                self.edit_in_client(f);
            }
            RowAction::Mock => self.add_mock(f),
            RowAction::CopyUrl => copy(f.url.clone()),
            RowAction::CopyCurl => copy(export::curl(f)),
            RowAction::CopyOkHttp => copy(export::okhttp(f)),
            RowAction::CopyReport => {
                let device = self.view.devices.iter().find(|d| d.source_key() == f.source.key.as_ref());
                let device = device.map(|d| tr!("{}, Android {}", d.name, d.android));
                let when = super::local_time(f.started.unix_timestamp()).unwrap_or_default();
                copy(crate::report::markdown(f, device.as_deref(), &when));
                return self.toast(false, tl("Bug report copied. Tokens and passwords are hidden"));
            }
            RowAction::ComparePrevious => return self.compare_with_previous(f),
            RowAction::CompareSelected => {
                if let Some(other) = self.selected_flow() {
                    self.open_compare(other, f.clone());
                }
                return;
            }
            RowAction::CompareDevice => return self.compare_with_device(f),
            RowAction::PauseNext => return self.add_pause(f),
            RowAction::Check => return self.check_from_now_on(f),
            RowAction::CopyKotlin | RowAction::CopyTypeScript => {
                let data = crate::body::decode(&f.res_body, &f.res_headers).data;
                match crate::body::parse_json(&data) {
                    Some(v) if action == RowAction::CopyTypeScript => copy(export::typescript(&export::class_name_for(f), &v)),
                    Some(v) => copy(export::kotlin_classes(&export::class_name_for(f), &v)),
                    None => return self.toast(true, tl("The response is not JSON")),
                }
            }
            RowAction::Pin => self.store.lock().update(f.id, |f| f.pinned = !f.pinned),
            RowAction::OnlyHost => {
                self.filter.only_hosts = [f.host.clone()].into();
                self.dirty = true;
            }
            RowAction::HostOff => {
                self.set_host(&f.host, false);
                return self.toast(false, tr!("{} is off. Turn it on again in the sidebar", f.host));
            }
            RowAction::Exclude => self.exclude_host(&f.host),
            RowAction::Remove => {
                self.store.lock().remove(f.id);
                self.dirty = true;
            }
        }
        if matches!(action, RowAction::CopyUrl | RowAction::CopyCurl | RowAction::CopyOkHttp | RowAction::CopyKotlin | RowAction::CopyTypeScript) {
            self.toast(false, tl("Copied"));
        }
    }

    pub(super) fn set_host(&mut self, host: &str, on: bool) {
        let off = &mut self.settings.hosts_off;
        if on { off.remove(host) } else { off.insert(host.to_owned()) };
        self.hosts_changed();
    }

    pub(super) fn all_hosts_on(&mut self) {
        self.settings.hosts_off.clear();
        self.hosts_changed();
    }

    pub(super) fn hosts_changed(&mut self) {
        // Their requests fold away or open up in the list, so it is clear what a switch did.
        let (old, new) = (&self.filter.hosts_off, &self.settings.hosts_off);
        self.filter.leaving = new.difference(old).cloned().collect();
        self.coming = old.difference(new).cloned().collect();
        self.hosts_moved = Some(std::time::Instant::now());
        self.filter.hosts_off.clone_from(&self.settings.hosts_off);
        if self.selected_flow().is_some_and(|f| self.filter.hosts_off.contains(&f.host)) {
            self.select(None);
        }
        self.dirty = true;
        self.apply_settings();
    }

    pub(super) fn exclude_host(&mut self, host: &str) {
        if !self.settings.excluded_hosts.iter().any(|h| h == host) {
            self.settings.excluded_hosts.push(host.to_owned());
            self.apply_settings();
        }
        self.toast(false, tr!("{} will not be decrypted. Undo this in Settings", host));
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let any_on = self.view.devices.iter().any(|d| d.link == crate::sources::Link::On)
            || self.view.browsers.iter().any(|b| b.link == crate::sources::Link::On)
            || self.view.system_proxy == crate::sources::Link::On;
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.2).max(24.0));
            let (rect, _) = ui.allocate_exact_size(vec2(104.0, 104.0), Sense::hover());
            let grow = (self.opened.elapsed().as_secs_f32() / 0.9).min(1.0);
            if grow < 1.0 {
                ui.ctx().request_repaint();
            }
            brand_mark(ui, rect, if animated(ui) { grow } else { 1.0 });
            ui.add_space(18.0);
            let (title, detail) = if any_on {
                (tl("Waiting for requests"), tl("Use your app or page. Requests appear here as they happen."))
            } else {
                (tl("Choose what to inspect"), tl("Turn on a device in the sidebar, or open a page in a separate browser window."))
            };
            ui.label(RichText::new(title).font(semibold(23.0)));
            muted(ui, detail);
            ui.add_space(14.0);
            ui.scope(|ui| {
                ui.set_max_width(360.0);
                if !any_on {
                    self.quick_start(ui);
                }
                if ui.link(tl("What Tapline can do, and how")).clicked() {
                    self.open_help(Some("what"));
                }
                if ui.link(tl("How to read HTTPS from an Android app")).clicked() {
                    self.open_help(Some("https"));
                }
            });
        });
    }

    fn quick_start(&mut self, ui: &mut Ui) {
        let device = self.view.devices.iter().find(|d| d.status == "device").cloned();
        if let Some(d) = device {
            if primary_button(ui, &tr!("Inspect {}", d.name)).clicked() {
                self.hub.start_android(&d.serial);
            }
        } else if self.view.adb.is_some() {
            muted(ui, tl("No Android device found yet. Plug one in or start an emulator."));
        }
        if let Some(b) = self.view.browsers.first().cloned()
            && ui.button(format!("{} {}", if super::sidebar::can_follow() { tl("Inspect") } else { tl("Open") }, b.name)).clicked()
        {
            self.start_browser(&b);
        }
        ui.add_space(6.0);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum RowAction {
    Resend,
    Edit,
    Mock,
    CopyUrl,
    CopyCurl,
    CopyOkHttp,
    CopyKotlin,
    CopyTypeScript,
    CopyReport,
    ComparePrevious,
    CompareSelected,
    CompareDevice,
    PauseNext,
    Check,
    Pin,
    OnlyHost,
    HostOff,
    Exclude,
    Remove,
}

pub fn copy_menu(ui: &mut Ui, f: &Flow) -> Option<RowAction> {
    let mut out = None;
    for (label, a) in [
        (tl("Copy bug report (Markdown)"), RowAction::CopyReport),
        (tl("Copy URL"), RowAction::CopyUrl),
        (tl("Copy as cURL"), RowAction::CopyCurl),
        (tl("Copy as OkHttp (Kotlin)"), RowAction::CopyOkHttp),
    ] {
        if ui.button(label).clicked() {
            out = Some(a);
        }
    }
    let json = f.res_type() == ContentKind::Json;
    for (label, a) in [
        (tl("Copy response as Kotlin data class"), RowAction::CopyKotlin),
        (tl("Copy response as TypeScript"), RowAction::CopyTypeScript),
    ] {
        if ui.add_enabled(json, egui::Button::new(label)).clicked() {
            out = Some(a);
        }
    }
    out
}

fn row_menu(ui: &mut Ui, f: &Flow, can_compare: bool, devices: bool) -> Option<RowAction> {
    ui.set_min_width(220.0);
    let mut out = None;
    let mut item = |ui: &mut Ui, label: &str, a: RowAction| {
        if ui.button(label).clicked() {
            out = Some(a);
        }
    };
    if f.method != "CONNECT" {
        item(ui, tl("Send again"), RowAction::Resend);
        item(ui, tl("Open in API client"), RowAction::Edit);
        item(ui, tl("Mock this response"), RowAction::Mock);
        item(ui, tl("Pause it next time"), RowAction::PauseNext);
        item(ui, tl("Check it from now on"), RowAction::Check);
        ui.separator();
        item(ui, tl("Compare with previous call"), RowAction::ComparePrevious);
        if can_compare {
            item(ui, tl("Compare with selected request"), RowAction::CompareSelected);
        }
        if devices {
            item(ui, tl("Compare with another device"), RowAction::CompareDevice);
        }
        ui.separator();
    }
    let copied = copy_menu(ui, f);
    ui.separator();
    item(ui, if f.pinned { tl("Unpin") } else { tl("Pin (keep when clearing)") }, RowAction::Pin);
    item(ui, tl("Show only this host"), RowAction::OnlyHost);
    item(ui, tl("Turn off this host"), RowAction::HostOff);
    item(ui, tl("Do not decrypt this host"), RowAction::Exclude);
    ui.separator();
    item(ui, tl("Remove"), RowAction::Remove);
    out.or(copied)
}

fn cell(ui: &mut Ui, p: &Palette, f: &Flow, by: SortBy, host_shown: bool, slowest: f32) {
    let text = |ui: &mut Ui, s: &str, c: Color32| {
        ui.add(egui::Label::new(RichText::new(s).color(c)).truncate().selectable(false));
    };
    match by {
        SortBy::Status => match (&f.state, f.status) {
            (FlowState::Failed(e), _) => {
                ui.add(egui::Label::new(RichText::new(icon::WARNING_CIRCLE).color(p.error).size(15.0)).selectable(false)).on_hover_text(crate::i18n::shown(e));
            }
            (FlowState::Tunnel(_), _) => {
                ui.add(egui::Label::new(RichText::new(icon::LOCK_SIMPLE).color(p.muted)).selectable(false)).on_hover_text(tl("Not decrypted"));
            }
            (_, Some(s)) => {
                status_text(ui, s);
                if !f.broken.is_empty() {
                    ui.add(egui::Label::new(RichText::new(icon::SEAL_WARNING).color(p.error).size(15.0)).selectable(false)).on_hover_text(f.broken.join("\n"));
                }
            }
            _ => {
                ui.add(egui::Spinner::new().size(13.0).color(p.accent));
            }
        },
        SortBy::Method => {
            let c = method_color(p, &f.method);
            ui.add(egui::Label::new(RichText::new(&f.method).font(semibold(12.0)).color(c)).selectable(false));
        }
        SortBy::Host => {
            lock(ui, p, f);
            text(ui, &f.host, p.muted);
        }
        SortBy::Path => {
            if f.pinned {
                ui.label(RichText::new(icon::PUSH_PIN).color(p.accent));
            }
            if f.rule.is_some() {
                ui.add(egui::Label::new(RichText::new(icon::SHUFFLE).color(p.violet)).selectable(false)).on_hover_text(f.rule.as_deref().map_or(String::new(), |r| if r == crate::playback::NAME { tl("Answered from the recording").into() } else { tr!("Changed by a rule: {}", r) }));
            }
            if !host_shown {
                lock(ui, p, f);
            }
            let mut job = egui::text::LayoutJob::default();
            let mut add = |t: &str, c| job.append(t, 0.0, egui::TextFormat::simple(FontId::proportional(13.5), c));
            if f.method == "CONNECT" {
                add(&f.host, p.muted);
            }
            if f.method != "CONNECT" {
                add(&crate::body::percent_decode(&f.path, false), p.ink);
                if let Some(op) = &f.operation {
                    add(&format!("  {op}"), p.violet);
                }
                if let Some(q) = &f.query {
                    add(&format!("?{q}"), p.muted);
                }
                // After the path: a long host name must not push it out of a narrow column.
                if !host_shown {
                    add(&format!("   {}", f.host), p.muted.gamma_multiply(0.8));
                }
            }
            ui.add(egui::Label::new(job).truncate().selectable(false));
        }
        SortBy::Size => {
            if f.is_stream() {
                text(ui, &if f.is_ws { tr!("{} msg", f.ws_seen) } else { count(f.ws_seen as usize, "event") }, p.muted);
            } else if f.res_body.wire_len > 0 {
                text(ui, &human_size(f.res_body.wire_len), p.muted);
            }
        }
        SortBy::Duration => {
            if f.is_stream() && f.state == FlowState::Streaming {
                text(ui, tl("Open"), p.accent);
            } else if let Some(t) = f.timing.total.filter(|t| !t.is_zero()) {
                // A thin bar compares durations at a glance.
                let slow = t.as_secs_f32() >= 1.0 && !f.is_stream();
                if f.method != "CONNECT" && !f.is_stream() {
                    let r = ui.max_rect();
                    let w = (t.as_secs_f32() / slowest).clamp(0.03, 1.0) * (r.width() - 6.0);
                    let color = if f.is_error() { timeline::bar_color(p, f) } else if slow { p.bars[2] } else { p.edge };
                    ui.painter().rect_filled(Rect::from_min_size(pos2(r.left(), r.bottom() - 5.0), vec2(w, 2.0)), 1, color);
                }
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    text(ui, &human_duration(t), if slow { p.warn } else { p.ink });
                });
            }
        }
        SortBy::Source => match &f.source.app {
            // The end of a package name tells more than its start.
            Some(a) => {
                let end = a.rmatch_indices('.').nth(1).map_or(a.as_ref(), |(i, _)| &a[i + 1..]);
                text(ui, end, p.muted);
            }
            None => text(ui, &f.source.name, p.muted),
        },
        SortBy::Started => text(ui, &clock(f.started), p.muted),
    }
}

/// Whether the connection was encrypted, and whether it could be read.
fn lock(ui: &mut Ui, p: &Palette, f: &Flow) {
    let unread = matches!(f.state, FlowState::Tunnel(_)) || f.method == "CONNECT";
    let (glyph, color, hint) = match f.scheme.as_str() {
        "https" | "wss" if unread => (icon::LOCK_SIMPLE, p.muted, tl("HTTPS, not decrypted")),
        // The normal case needs no sign.
        "https" | "wss" => return,
        _ => (icon::WARNING, p.warn, tl("Plain HTTP, not encrypted")),
    };
    ui.add(egui::Label::new(RichText::new(glyph).size(14.0).color(color)).selectable(false)).on_hover_text(hint);
}
