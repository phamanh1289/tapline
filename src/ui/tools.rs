//! Compare, insights, paused traffic, device tools and the command palette.

use crate::i18n::{Lang, plain, tl, tr};
use super::dialogs::{Dialog, Guide};
use super::list::RowAction;
use super::theme::{MONO, mono, palette, semibold};
use super::widgets::*;
use super::json_tree::Tree;
use super::{App, clock};
use crate::body::{decode, human_duration, human_size, looks_like_text};
use crate::insights::{self, Endpoint, Finding};
use crate::model::*;
use crate::proxy::Decision;
use crate::rules::parse_header_lines;
use crate::sources::Link;
use egui::text::{LayoutJob, TextFormat};
use egui::{Margin, RichText, Sense, TextEdit, Ui, vec2};
use egui_phosphor::regular as icon;
use std::sync::Arc;

// ---------------------------------------------------------------------------------------
// Compare

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Part {
    #[default]
    Response,
    Request,
    Headers,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Same,
    Different,
    /// Unchanged lines that are not shown.
    Gap,
}

struct Line {
    change: Change,
    left: Option<(usize, String)>,
    right: Option<(usize, String)>,
}

pub struct Compare {
    a: Arc<Flow>,
    b: Arc<Flow>,
    part: Part,
    everything: bool,
    lines: Option<Vec<Line>>,
}

impl Compare {
    /// The older request goes on the left.
    pub fn new(a: Arc<Flow>, b: Arc<Flow>) -> Self {
        if a.id <= b.id { Self::ordered(a, b) } else { Self::ordered(b, a) }
    }

    fn ordered(a: Arc<Flow>, b: Arc<Flow>) -> Self {
        Self { a, b, part: Part::default(), everything: false, lines: None }
    }

    fn text(&self, f: &Flow) -> String {
        let (body, headers) = match self.part {
            Part::Response => (&f.res_body, &f.res_headers),
            Part::Request => (&f.req_body, &f.req_headers),
            Part::Headers => {
                let list = |title: &str, h: &Headers| {
                    let mut lines: Vec<String> = h.iter().map(|(k, v)| format!("  {k}: {v}")).collect();
                    lines.sort();
                    format!("{title}\n{}\n", lines.join("\n"))
                };
                let status = f.status.map(|s| s.to_string()).unwrap_or_default();
                return format!("{} {}\nStatus {status}\n{}{}", f.method, f.url, list(tl("Request headers"), &f.req_headers), list(tl("Response headers"), &f.res_headers));
            }
        };
        let data = decode(body, headers).data;
        if !looks_like_text(&data) {
            return tr!("{} bytes of binary data", data.len());
        }
        Tree::parse(&data).map_or_else(|| String::from_utf8_lossy(&data).into_owned(), |t| t.pretty(0))
    }

    fn build(&self) -> Vec<Line> {
        diff_lines(&self.text(&self.a), &self.text(&self.b), self.everything)
    }
}

fn diff_lines(a: &str, b: &str, everything: bool) -> Vec<Line> {
    const CONTEXT: usize = 3;
    let diff = similar::TextDiff::configure().timeout(std::time::Duration::from_secs(2)).diff_lines(a, b);
    let (old, new): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = |list: &[&str], i: usize| list.get(i).map(|s| (i + 1, (*s).to_owned()));
    let mut out = vec![];
    let ops = diff.ops();
    for (n, op) in ops.iter().enumerate() {
        let (l, r) = (op.old_range(), op.new_range());
        if op.tag() != similar::DiffTag::Equal {
            for i in 0..l.len().max(r.len()) {
                let left = (i < l.len()).then(|| at(&old, l.start + i)).flatten();
                let right = (i < r.len()).then(|| at(&new, r.start + i)).flatten();
                if left.is_some() || right.is_some() {
                    out.push(Line { change: Change::Different, left, right });
                }
            }
            continue;
        }
        let same = |i: usize| Line { change: Change::Same, left: at(&old, l.start + i), right: at(&new, r.start + i) };
        let head = if n == 0 { 0 } else { CONTEXT };
        let tail = if n + 1 == ops.len() { 0 } else { CONTEXT };
        if everything || l.len() <= head + tail + 1 {
            out.extend((0..l.len()).map(same));
            continue;
        }
        out.extend((0..head).map(same));
        let hidden = l.len() - head - tail;
        out.push(Line { change: Change::Gap, left: Some((hidden, String::new())), right: None });
        out.extend((l.len() - tail..l.len()).map(same));
    }
    out
}

impl App {
    pub(super) fn compare_with_previous(&mut self, f: &Arc<Flow>) {
        let path = insights::template(&f.path);
        let previous = self.store.lock().flows().rev()
            .find(|o| o.id < f.id && o.method == f.method && o.host == f.host && insights::template(&o.path) == path)
            .cloned();
        match previous {
            Some(o) => self.open_compare(o, f.clone()),
            None => self.toast(true, tl("There is no earlier call to this endpoint")),
        }
    }

    /// The latest call to the same endpoint from a different device, the exact address first.
    pub(super) fn compare_with_device(&mut self, f: &Arc<Flow>) {
        let path = insights::template(&f.path);
        let other = {
            let store = self.store.lock();
            let same = || store.flows().rev().filter(|o| o.source.key != f.source.key && o.method == f.method && insights::template(&o.path) == path);
            same().find(|o| o.url == f.url).or_else(|| same().next()).cloned()
        };
        match other {
            Some(o) => self.open_compare(o, f.clone()),
            None => self.toast(true, tl("No other device has called this endpoint")),
        }
    }

    pub(super) fn open_compare(&mut self, a: Arc<Flow>, b: Arc<Flow>) {
        self.compare = Some(Compare::new(a, b));
        self.dialog = Some(Dialog::Compare);
    }

    /// Keeps the first one on the left, whatever its age.
    pub(super) fn open_compare_ordered(&mut self, a: Arc<Flow>, b: Arc<Flow>) {
        self.compare = Some(Compare::ordered(a, b));
        self.dialog = Some(Dialog::Compare);
    }

    pub(super) fn compare_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let Some(c) = &mut self.compare else { return };
        ui.horizontal(|ui| {
            let mut changed = segmented(ui, &mut c.part, &[(Part::Response, tl("Response")), (Part::Request, tl("Request body")), (Part::Headers, tl("Headers"))]);
            changed |= check(ui, &mut c.everything, tl("Show unchanged lines")).changed();
            if changed {
                c.lines = None;
            }
        });
        if c.lines.is_none() {
            c.lines = Some(c.build());
        }
        let lines = c.lines.as_deref().unwrap_or_default();
        let half = (ui.available_width() - 12.0) / 2.0;
        ui.horizontal(|ui| {
            for f in [&c.a, &c.b] {
                let status = f.status.map(|s| s.to_string()).unwrap_or_default();
                let time = f.timing.total.map(human_duration).unwrap_or_default();
                let device = if c.a.source.key == c.b.source.key { String::new() } else { format!("{}   ", f.source.name) };
                fixed_label(ui, half, RichText::new(format!("{device}{}   {status}   {time}", clock(f.started))).color(p.muted));
            }
        });
        if !lines.iter().any(|l| l.change == Change::Different) {
            return blank(ui, icon::EQUALS, tl("No differences"), tl("Both sides are the same here."));
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical().id_salt("diff").auto_shrink(false).show_rows(ui, 19.0, lines.len(), |ui, range| {
            for line in &lines[range] {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 19.0), Sense::hover());
                if let (Change::Gap, Some((n, _))) = (line.change, &line.left) {
                    ui.painter().rect_filled(rect, 0, p.panel);
                    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, tr!("{} unchanged lines", n), egui::FontId::proportional(12.0), p.muted);
                    continue;
                }
                for (side, x, color) in [(&line.left, rect.left(), p.error), (&line.right, rect.left() + half + 12.0, p.green)] {
                    let area = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(half, 19.0));
                    let Some((n, text)) = side else { continue };
                    if line.change == Change::Different {
                        ui.painter().rect_filled(area, 0, color.gamma_multiply(0.16));
                    }
                    let mut job = LayoutJob::default();
                    job.append(&format!("{n:>4}  "), 0.0, TextFormat::simple(mono(11.0), p.muted));
                    job.append(&text[..text.floor_char_boundary(400)], 0.0, TextFormat::simple(mono(MONO), p.ink));
                    job.wrap = egui::text::TextWrapping::truncate_at_width(half - 6.0);
                    let g = ui.painter().layout_job(job);
                    ui.painter().galley(egui::pos2(area.left() + 2.0, area.center().y - g.size().y / 2.0), g, p.ink);
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------------------
// Insights

pub struct Insights {
    findings: Vec<Finding>,
    endpoints: Vec<Endpoint>,
}

impl App {
    pub(super) fn open_insights(&mut self) {
        let flows: Vec<Arc<Flow>> = self.store.lock().flows().filter(|f| !self.filter.hosts_off.contains(&f.host)).cloned().collect();
        self.insights = Some(Insights { findings: insights::findings(&flows), endpoints: insights::endpoints(&flows) });
        self.dialog = Some(Dialog::Insights);
    }

    pub(super) fn show_only(&mut self, filter: String) {
        self.set_source(None);
        self.filter.reset();
        self.filter.text = filter;
        self.dirty = true;
        self.dialog = None;
    }

    pub(super) fn insights_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let Some(data) = &self.insights else { return };
        if data.endpoints.is_empty() {
            return blank(ui, icon::CHART_BAR, tl("Nothing to look at yet"), tl("Use your app for a moment, then open this again."));
        }
        let mut chosen = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            if data.findings.is_empty() {
                ui.label(RichText::new(tr!("{}  No common problems found", icon::CHECK_CIRCLE)).color(p.green));
            }
            for f in &data.findings {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(vec2(width, 20.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                    let (glyph, color) = if f.serious { (icon::WARNING_CIRCLE, p.error) } else { (icon::INFO, p.warn) };
                    ui.label(RichText::new(glyph).size(17.0).color(color));
                    ui.vertical(|ui| {
                        ui.set_width(width - 160.0);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(RichText::new(&f.title).font(semibold(13.5))).wrap());
                        ui.add(egui::Label::new(RichText::new(&f.detail).color(p.muted)).wrap());
                    });
                    if ui.button(tl("Show requests")).clicked() {
                        chosen = Some(f.filter.clone());
                    }
                });
                ui.add_space(4.0);
            }
            section(ui, tl("Endpoints, longest total wait first"));
            egui::Grid::new("endpoints").num_columns(6).striped(true).spacing([18.0, 6.0]).show(ui, |ui| {
                for h in [tl("Endpoint"), tl("Calls"), tl("Failed"), tl("Average"), tl("95% under"), tl("Received")] {
                    ui.label(RichText::new(h).small().color(p.muted));
                }
                ui.end_row();
                for e in data.endpoints.iter().take(100) {
                    ui.scope(|ui| {
                        ui.set_max_width(360.0);
                        ui.add(egui::Label::new(&e.name).truncate()).on_hover_text(format!("{}{}", e.host, e.name));
                    });
                    ui.label(e.count.to_string());
                    ui.label(RichText::new(e.errors.to_string()).color(if e.errors > 0 { p.error } else { p.muted }));
                    ui.label(human_duration(e.average));
                    ui.label(human_duration(e.p95));
                    ui.label(human_size(e.bytes));
                    ui.end_row();
                }
            });
        });
        if let Some(f) = chosen {
            self.show_only(f);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Paused requests and responses

pub struct PauseEdit {
    original: Paused,
    method: String,
    url: String,
    status: u16,
    headers: String,
    /// `None` for binary bodies, which pass through unchanged.
    body: Option<String>,
}

impl PauseEdit {
    fn new(p: Paused) -> Self {
        let text = looks_like_text(&p.body).then(|| {
            Tree::parse(&p.body).map_or_else(|| String::from_utf8_lossy(&p.body).into_owned(), |t| t.pretty(0))
        });
        Self {
            method: p.method.clone(),
            url: p.url.clone(),
            status: p.status.unwrap_or(0),
            headers: p.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"),
            body: text,
            original: p,
        }
    }

    fn finish(&self) -> Paused {
        Paused {
            id: self.original.id,
            status: self.original.status.map(|_| self.status),
            method: self.method.clone(),
            url: self.url.trim().to_owned(),
            headers: parse_header_lines(&self.headers),
            body: self.body.as_ref().map_or_else(|| self.original.body.clone(), |b| b.clone().into()),
        }
    }
}

impl App {
    pub(super) fn pause_dialog(&mut self, ctx: &egui::Context) {
        let current = self.paused.first().cloned();
        match (&current, &self.pause_edit) {
            (None, _) => {
                self.pause_edit = None;
                return;
            }
            (Some(p), Some(e)) if e.original == *p => {}
            (Some(p), _) => {
                self.pause_edit = Some(PauseEdit::new(p.clone()));
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
            }
        }
        let Some(e) = &mut self.pause_edit else { return };
        let waiting = self.paused.len() - 1;
        let is_response = e.original.status.is_some();
        let style = ctx.global_style();
        let frame = egui::Frame::window(&style).inner_margin(Margin::symmetric(20, 16));
        let size = vec2(700.0, 560.0).min(ctx.content_rect().size() - vec2(80.0, 80.0));
        let mut decision = None;
        egui::Modal::new(egui::Id::unique("paused")).frame(frame).show(ctx, |ui| {
            let p = palette(ui);
            ui.set_width(size.x);
            ui.set_height(size.y);
            ui.horizontal(|ui| {
                ui.label(RichText::new(if is_response { tl("Response paused") } else { tl("Request paused") }).font(semibold(18.0)));
                if waiting > 0 {
                    muted(ui, tr!("{} more waiting", waiting));
                }
            });
            muted(ui, tl("The app is waiting and may time out."));
            ui.horizontal(|ui| {
                if is_response {
                    ui.label(tl("Status"));
                    ui.add(egui::DragValue::new(&mut e.status).range(200..=599));
                    ui.add(egui::Label::new(RichText::new(format!("{} {}", e.method, e.url)).monospace().color(p.muted)).truncate());
                } else {
                    ui.add(TextEdit::singleline(&mut e.method).desired_width(70.0).margin(Margin::symmetric(8, 5)));
                    ui.add(TextEdit::singleline(&mut e.url).font(mono(MONO)).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 5)));
                }
            });
            egui::Panel::bottom("pause_actions").frame(egui::Frame::new().inner_margin(Margin { top: 10, ..Default::default() })).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(tl("Stop it")).on_hover_text(tl("The app gets a 403")).clicked() {
                        decision = Some(Decision::Abort);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let key = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
                        if primary_button(ui, tl("Continue")).on_hover_text(tl("Cmd+Enter")).clicked() || key {
                            decision = Some(Decision::Continue(e.finish()));
                        }
                        if ui.button(tl("Continue unchanged")).clicked() {
                            decision = Some(Decision::Continue(e.original.clone()));
                        }
                    });
                });
            });
            section(ui, tl("Headers"));
            egui::ScrollArea::vertical().id_salt("ph").max_height(120.0).show(ui, |ui| {
                ui.add(TextEdit::multiline(&mut e.headers).code_editor().desired_rows(4).desired_width(f32::INFINITY));
            });
            section(ui, tl("Body"));
            match &mut e.body {
                Some(b) => {
                    egui::ScrollArea::vertical().id_salt("pb").auto_shrink(false).show(ui, |ui| {
                        let h = ui.available_height() - 4.0;
                        ui.add(TextEdit::multiline(b).code_editor().desired_width(f32::INFINITY).min_size(vec2(0.0, h)));
                    });
                }
                None => {
                    muted(ui, tr!("{} of binary data, passed on unchanged", human_size(e.original.body.len() as u64)));
                }
            }
        });
        if let Some(d) = decision {
            let id = e.original.id;
            self.pause_edit = None;
            self.paused.remove(0);
            if !self.engine.resolve(id, d) {
                self.toast(true, tl("The app stopped waiting before you continued"));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Device tools

impl App {
    pub(super) fn device_menu(&mut self, ui: &mut Ui, serial: &str) {
        ui.set_min_width(210.0);
        if ui.button(tl("Copy screenshot")).clicked() {
            self.hub.screenshot(serial);
        }
        if ui.button(tl("Restart the app on screen")).clicked() {
            self.hub.restart_app(serial);
        }
        if ui.button(tl("Open a link on the device")).clicked() {
            self.link_device = serial.to_owned();
            self.dialog = Some(Dialog::OpenLink);
        }
        if ui.button(tl("Test settings")).on_hover_text(tl("Dark mode, text size, airplane mode, low memory, screen recording")).clicked() {
            self.open_conditions(serial);
        }
        ui.separator();
        let mut auto = self.settings.auto_devices.iter().any(|s| s == serial);
        if check(ui, &mut auto, tl("Inspect whenever connected")).changed() {
            self.settings.auto_devices.retain(|s| s != serial);
            if auto {
                self.settings.auto_devices.push(serial.to_owned());
            }
            self.hub.set_auto(self.settings.auto_devices.clone());
            self.apply_settings();
        }
    }

    /// Returns true when the link was sent.
    pub(super) fn link_ui(&mut self, ui: &mut Ui) -> bool {
        muted(ui, tl("A web address or a deep link into your app."));
        let r = ui.add(TextEdit::singleline(&mut self.link).font(mono(MONO)).hint_text("myapp://listing/42").desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
        if !r.has_focus() && self.link.is_empty() {
            r.request_focus();
        }
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(4.0);
        let ready = self.link.contains(':');
        let go = ui.add_enabled_ui(ready, |ui| primary_button(ui, tl("Open on device"))).inner.clicked() || (enter && ready);
        if go {
            self.hub.open_link(&self.link_device, self.link.trim());
        }
        go
    }

    pub(super) fn receive_screenshot(&mut self, ctx: &egui::Context, png: &[u8]) {
        match image::load_from_memory(png) {
            Ok(img) => {
                let img = img.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(size, &img));
                self.toast(false, tl("Screenshot copied. Paste it into your ticket or chat"));
            }
            Err(e) => self.toast(true, tr!("The device sent an unreadable screenshot: {}", e)),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Command palette

#[derive(Default)]
pub struct Palette {
    query: String,
    index: usize,
}

#[derive(Clone)]
pub(super) enum Command {
    Row(RowAction),
    Open(Dialog),
    Insights,
    NewRequest,
    FromTraffic,
    Clear,
    Capture,
    NoCache,
    Theme,
    Update,
    Language(Lang),
    Export,
    ResetFilter,
    Device(String),
    Browser(String),
    Screenshot(String),
    Restart(String),
    Link(String),
    Conditions(String),
    Record(String),
    Session,
    StopPlayback,
}

impl App {
    fn commands(&self) -> Vec<(String, Command)> {
        let mut out = vec![];
        if let Some(f) = self.selected_flow() {
            if f.method != "CONNECT" {
                out.extend([
                    (tl("Send this request again").into(), Command::Row(RowAction::Resend)),
                    (tl("Open this request in the API client").into(), Command::Row(RowAction::Edit)),
                    (tl("Compare with previous call").into(), Command::Row(RowAction::ComparePrevious)),
                    (tl("Mock this response").into(), Command::Row(RowAction::Mock)),
                    (tl("Pause this request next time").into(), Command::Row(RowAction::PauseNext)),
                    (tl("Copy bug report (Markdown)").into(), Command::Row(RowAction::CopyReport)),
                    (tl("Copy as cURL").into(), Command::Row(RowAction::CopyCurl)),
                    (tl("Copy as OkHttp (Kotlin)").into(), Command::Row(RowAction::CopyOkHttp)),
                ]);
            }
            if f.res_type() == ContentKind::Json {
                out.push((tl("Copy response as Kotlin data class").into(), Command::Row(RowAction::CopyKotlin)));
                out.push((tl("Copy response as TypeScript").into(), Command::Row(RowAction::CopyTypeScript)));
            }
        }
        for d in &self.view.devices {
            let on = matches!(d.link, Link::On | Link::Waiting);
            if !on && d.status != "device" {
                continue;
            }
            let verb = if on { tl("Stop inspecting") } else { tl("Inspect") };
            out.push((format!("{verb} {}", d.name), Command::Device(d.serial.clone())));
            if d.status == "device" {
                out.push((tr!("Copy screenshot from {}", d.name), Command::Screenshot(d.serial.clone())));
                out.push((tr!("Restart the app on {}", d.name), Command::Restart(d.serial.clone())));
                out.push((tr!("Open a link on {}", d.name), Command::Link(d.serial.clone())));
                out.push((tr!("Test settings of {}", d.name), Command::Conditions(d.serial.clone())));
                let verb = if self.view.recording.contains_key(&d.serial) { tl("Stop recording") } else { tl("Record") };
                out.push((tr!("{} the screen of {}", verb, d.name), Command::Record(d.serial.clone())));
            }
        }
        for b in &self.view.browsers {
            let verb = if b.link == Link::On { tl("Close") } else { tl("Open") };
            out.push((format!("{verb} {}", b.name), Command::Browser(b.name.clone())));
        }
        out.extend([
            (tl("Find problems in captured traffic").into(), Command::Insights),
            (tl("New API request, or paste cURL").into(), Command::NewRequest),
            (tl("Build an API collection from this traffic").into(), Command::FromTraffic),
            (tl("Rules: mock, change, pause, block, delay").into(), Command::Open(Dialog::Rules)),
            (if self.testing.session.as_ref().is_some_and(|s| s.ended.is_none()) { tl("Finish the test session") } else { tl("Start a test session") }.into(), Command::Session),
            (tl("Check every response").into(), Command::Open(Dialog::Checks)),
            (tl("Compare with an earlier recording").into(), Command::Open(Dialog::Captures)),
            if self.settings.playback.is_some() { (tl("Stop playback").into(), Command::StopPlayback) } else { (tl("Run the app without its server (playback)").into(), Command::Open(Dialog::Playback)) },
            (tl("Crashes").into(), Command::Open(Dialog::Crash)),
            (tl("Connect a phone over Wi-Fi").into(), Command::Open(Dialog::Pair)),
            (tl("Set up an iPhone or other phone by hand").into(), Command::Open(Dialog::Phone)),
            (if self.settings.no_cache { tl("Allow caching again") } else { tl("Turn off caching") }.into(), Command::NoCache),
            (if self.engine.is_capturing() { tl("Pause recording") } else { tl("Resume recording") }.into(), Command::Capture),
            (tl("Clear requests").into(), Command::Clear),
            (tl("Clear filters").into(), Command::ResetFilter),
            (tl("Export shown requests (HAR)").into(), Command::Export),
            (tl("Connect Claude Code (MCP)").into(), Command::Open(Dialog::Settings)),
            (tl("Switch between light and dark").into(), Command::Theme),
            if self.settings.language == Lang::En { ("Tiếng Việt (Vietnamese)".into(), Command::Language(Lang::Vi)) } else { ("English (Tiếng Anh)".into(), Command::Language(Lang::En)) },
            (tl("Settings").into(), Command::Open(Dialog::Settings)),
            (tl("User guide").into(), Command::Open(Dialog::Help)),
            (tl("Updates and what is new").into(), Command::Update),
            (tl("About Tapline: log, remove").into(), Command::Open(Dialog::About)),
            (tl("Setup guide").into(), Command::Open(Dialog::Setup(Guide::Android))),
        ]);
        out
    }

    pub(super) fn palette_ui(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.palette.take() else { return };
        let words: Vec<String> = plain(&state.query).split_whitespace().map(str::to_owned).collect();
        let list: Vec<_> = self.commands().into_iter()
            .filter(|(label, _)| {
                let l = plain(label);
                words.iter().all(|w| l.contains(w.as_str()))
            })
            .collect();
        let (up, down, enter) = ctx.input_mut(|i| {
            let mut key = |k| i.consume_key(egui::Modifiers::NONE, k);
            (key(egui::Key::ArrowUp), key(egui::Key::ArrowDown), key(egui::Key::Enter))
        });
        if down {
            state.index += 1;
        }
        if up {
            state.index = state.index.saturating_sub(1);
        }
        state.index = state.index.min(list.len().saturating_sub(1));
        let mut run = enter.then(|| list.get(state.index).map(|c| c.1.clone())).flatten();
        let style = ctx.global_style();
        let id = egui::Id::unique("palette");
        let area = egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, [0.0, 90.0]);
        let modal = egui::Modal::new(id).area(area).frame(egui::Frame::window(&style).inner_margin(10)).show(ctx, |ui| {
            let p = palette(ui);
            ui.set_width(520.0);
            let r = ui.add(TextEdit::singleline(&mut state.query).hint_text(tl("What do you want to do?")).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY));
            r.request_focus();
            if r.changed() {
                state.index = 0;
            }
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            if list.is_empty() {
                muted(ui, tl("Nothing matches"));
            }
            egui::ScrollArea::vertical().max_height(360.0).auto_shrink([false, true]).show(ui, |ui| {
                for (i, (label, command)) in list.iter().enumerate() {
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, i == state.index, label));
                    if i == state.index {
                        ui.painter().rect_filled(rect, 5, p.selected);
                        if up || down {
                            r.scroll_to_me(None);
                        }
                    } else if r.hovered() {
                        ui.painter().rect_filled(rect, 5, p.hover);
                    }
                    ui.painter().text(rect.left_center() + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(13.5), p.ink);
                    if r.clicked() {
                        run = Some(command.clone());
                    }
                }
            });
        });
        if let Some(c) = run {
            self.execute(ctx, c);
        } else if !modal.should_close() {
            self.palette = Some(state);
        }
    }

    pub(super) fn execute(&mut self, ctx: &egui::Context, c: Command) {
        match c {
            Command::Row(a) => {
                if let Some(f) = self.selected_flow() {
                    self.run(ctx, a, &f);
                }
            }
            Command::Open(d) => self.dialog = Some(d),
            Command::Insights => self.open_insights(),
            Command::NewRequest => self.new_request(),
            Command::FromTraffic => self.collection_from_traffic(),
            Command::Clear => self.clear(),
            Command::Capture => self.engine.set_capturing(!self.engine.is_capturing()),
            Command::NoCache => {
                self.settings.no_cache = !self.settings.no_cache;
                self.apply_settings();
            }
            Command::Update => self.open_update(),
            Command::Theme => self.toggle_theme(ctx),
            Command::Language(l) => {
                self.settings.language = l;
                crate::i18n::set(l);
                self.apply_settings();
            }
            Command::Export => self.export_har(),
            Command::ResetFilter => {
                self.filter.reset();
                self.dirty = true;
            }
            Command::Device(s) => {
                let on = self.view.devices.iter().any(|d| d.serial == s && matches!(d.link, Link::On | Link::Waiting));
                if on { self.hub.stop_android(&s) } else { self.hub.start_android(&s) }
            }
            Command::Browser(b) => {
                let on = self.view.browsers.iter().any(|x| x.name == b && x.link == Link::On);
                if on { self.hub.close_browser(&b) } else { self.hub.open_browser(&b, &self.browser_url) }
            }
            Command::Screenshot(s) => self.hub.screenshot(&s),
            Command::Conditions(s) => self.open_conditions(&s),
            Command::Record(s) => self.hub.toggle_recording(&s),
            Command::Session => {
                if self.testing.session.as_ref().is_some_and(|s| s.ended.is_none()) { self.finish_session() } else { self.start_session() }
            }
            Command::StopPlayback => self.stop_playback(),
            Command::Restart(s) => self.hub.restart_app(&s),
            Command::Link(s) => {
                self.link_device = s;
                self.dialog = Some(Dialog::OpenLink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_pairs_changes_and_folds_the_rest() {
        let a: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let b = a.replace("line 10\n", "line ten\n") + "extra\n";
        let short = diff_lines(&a, &b, false);
        let changed: Vec<_> = short.iter().filter(|l| l.change == Change::Different).collect();
        assert_eq!(changed.len(), 2);
        assert_eq!(changed[0].left, Some((11, "line 10".into())));
        assert_eq!(changed[0].right, Some((11, "line ten".into())));
        assert_eq!((&changed[1].left, &changed[1].right), (&None, &Some((21, "extra".into()))));
        assert_eq!(short.iter().filter(|l| l.change == Change::Gap).count(), 2);
        assert_eq!(diff_lines(&a, &b, true).len(), 21);
    }
}
