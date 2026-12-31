//! The open request on one side, its response on the other.

use crate::i18n::{count, labels, tl, tr};
use super::fields::{Table, choice, code, field};
use super::{Ask, Pane, Reply, accept};
use crate::api::live::Found;
use crate::api::variants::{self, Variant};
use crate::api::*;
use crate::body::{human_duration, human_size, parse_json};
use crate::model::FlowState;
use crate::rules::Rule as TrafficRule;
use crate::ui::App;
use crate::ui::theme::{Palette, mono, palette, semibold};
use crate::ui::widgets::*;
use egui::{Align2, FontId, RichText, Sense, Stroke, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

pub(in crate::ui) const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

impl App {
    pub(super) fn client_toolbar(&mut self, ui: &mut Ui) {
        // Only the icons fit beside the environment in a small window.
        let narrow = ui.available_width() < 780.0;
        let button = |ui: &mut Ui, glyph: &str, name: &str, hint: &str| {
            let text = if narrow { glyph.to_owned() } else { format!("{glyph}  {name}") };
            let r = ui.add(egui::Button::new(text).min_size(vec2(32.0, 28.0)));
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            r.on_hover_text(if narrow { format!("{name}: {hint}") } else { hint.to_owned() }).clicked()
        };
        ui.horizontal(|ui| {
            if button(ui, icon::PLUS, tl("New request"), tl("Cmd+N")) {
                self.new_request();
            }
            if button(ui, icon::DOWNLOAD_SIMPLE, tl("Import"), tl("Collections and environments from Postman or Hoppscotch, or an OpenAPI file in JSON")) {
                self.import_api_file();
            }
            if button(ui, icon::PULSE, tl("From traffic"), tl("Build a collection from what your app has sent")) {
                self.collection_from_traffic();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.more_menu(ui);
                let (glyph, hint) = if ui.ctx().theme() == egui::Theme::Dark { (icon::SUN, tl("Switch to light theme")) } else { (icon::MOON, tl("Switch to dark theme")) };
                if icon_button(ui, glyph, hint).clicked() {
                    self.toggle_theme(ui.ctx());
                }
                if icon_button(ui, icon::SLIDERS_HORIZONTAL, tl("Edit variables")).clicked() {
                    self.client.ask = Some(Ask::Environments { shown: self.client.lib.active });
                }
                let lib = &mut self.client.lib;
                let mut options: Vec<(Option<Id>, &str)> = vec![(None, tl("No environment"))];
                options.extend(lib.environments.iter().map(|e| (Some(e.id), e.name.as_str())));
                let mut active = lib.active;
                choice(ui, "environment", &mut active, &options, 170.0);
                lib.active = active;
                if lib.environment().is_some_and(|e| e.production) {
                    pill(ui, tl("Production"), palette(ui).error).on_hover_text(tl("Asks before sending anything that can change data"));
                }
                if ui.available_width() > 110.0 {
                    ui.label(RichText::new(tl("Environment")).color(palette(ui).muted));
                }
            });
        });
    }

    fn import_api_file(&mut self) {
        let Some(paths) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_files() else { return };
        for path in paths {
            let result = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| files::import(&t));
            match result {
                Ok(new) => {
                    let text = self.client.take_in(new);
                    self.toast(false, text);
                }
                Err(e) => self.toast(true, e),
            }
        }
    }

    pub(super) fn client_tabs(&mut self, ui: &mut Ui, sheet: &Palette) {
        let p = palette(ui);
        let (mut open, mut close) = (None, None);
        let height = ui.available_height();
        let hidden = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
        egui::ScrollArea::horizontal().id_salt("client-tabs").scroll_bar_visibility(hidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.add_space(14.0);
                for (i, t) in self.client.tabs.iter().enumerate() {
                    let on = i == self.client.open;
                    let (ink, quiet, colors) = if on { (sheet.ink, sheet.muted, sheet) } else { (p.ink, p.muted, p) };
                    let method = ui.painter().layout_no_wrap(t.request.method.clone(), semibold(10.5), method_color(colors, &t.request.method));
                    let mut job = egui::text::LayoutJob::simple_singleline(t.request.title().to_owned(), FontId::proportional(13.5), ink);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(170.0);
                    let name = ui.painter().layout_job(job);
                    let size = vec2(14.0 + method.size().x + 8.0 + name.size().x + 34.0, height);
                    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, t.request.title()));
                    let hover = ui.ctx().animate_bool_responsive(r.id, r.contains_pointer() && !on);
                    let round = egui::CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 };
                    ui.painter().rect_filled(rect, round, if on { sheet.ground } else { p.hover.gamma_multiply(hover) });
                    if on {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min + vec2(10.0, 0.0), vec2(rect.width() - 20.0, 2.5)), 1, sheet.accent);
                    }
                    let y = rect.center().y;
                    let x = rect.left() + 14.0 + method.size().x + 8.0;
                    ui.painter().galley(pos2(rect.left() + 14.0, y - method.size().y / 2.0), method, ink);
                    ui.painter().galley(pos2(x, y - name.size().y / 2.0), name, ink);
                    // Unsaved changes show as a dot, which becomes the button to close.
                    let spot = egui::Rect::from_center_size(pos2(rect.right() - 16.0, y), vec2(20.0, 20.0));
                    let x = ui.interact(spot, r.id.with("close"), Sense::click()).on_hover_text(tl("Close (Cmd+W)"));
                    x.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("Close {}", t.request.title())));
                    if x.hovered() {
                        ui.painter().rect_filled(spot, 5, if on { sheet.hover } else { p.line });
                    }
                    if t.is_changed() && !x.hovered() {
                        ui.painter().circle_filled(spot.center(), 3.5, colors.warn);
                    } else if on || r.contains_pointer() {
                        ui.painter().text(spot.center(), Align2::CENTER_CENTER, icon::X, FontId::proportional(12.0), quiet);
                    }
                    if x.clicked() || r.middle_clicked() {
                        close = Some(i);
                    } else if r.clicked() {
                        open = Some(i);
                    }
                }
            });
        });
        if let Some(i) = open {
            self.client.open = i;
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
    }

    pub(super) fn close_tab(&mut self, i: usize) {
        self.client.close(i, &self.engine);
    }

    /// Saves over the request it came from, or asks where a new one goes.
    pub(super) fn save_request(&mut self) {
        let c = &mut self.client;
        let Some(t) = c.tabs.get_mut(c.open) else { return };
        if let Some(saved) = t.saved.and_then(|id| c.lib.request(id)) {
            *saved = Request { id: saved.id, shape: std::mem::take(&mut saved.shape), ..t.request.clone() };
            t.original = t.request.clone();
            self.toast(false, tl("Saved"));
        } else {
            let folder = c.lib.collections.first().map(|f| f.id);
            c.ask = Some(Ask::Save { name: t.request.title().to_owned(), folder, new_folder: tl("My requests").into() });
        }
    }

    /// Method, address and the buttons that act on the request.
    pub(super) fn address(&mut self, ui: &mut Ui, p: &Palette) {
        // Pasting a cURL command fills in everything, wherever the cursor is.
        let pasted = ui.input_mut(|i| {
            let at = i.events.iter().position(|e| matches!(e, egui::Event::Paste(t) if t.trim_start().starts_with("curl ")))?;
            match i.events.remove(at) {
                egui::Event::Paste(t) => crate::curl::parse(&t),
                _ => None,
            }
        });
        if let Some(spec) = pasted {
            self.client.open(Request::from_spec(&spec), None);
        }
        let vars = self.client.lib.variables();
        let Some(t) = self.client.tabs.get_mut(self.client.open) else { return };
        let (mut send, mut save, mut cancel, mut compare) = (false, false, false, None);
        let others: Vec<(Id, String)> = self.client.lib.environments.iter().filter(|e| Some(e.id) != self.client.lib.active).map(|e| (e.id, e.name.clone())).collect();
        let comparing = self.client.pair.is_some();
        let key = t.key;
        let row = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 32.0), row, |ui| {
            ui.spacing_mut().interact_size.y = 30.0;
            let method = RichText::new(&t.request.method).font(semibold(13.0)).color(method_color(p, &t.request.method));
            egui::ComboBox::from_id_salt(("method", key)).width(94.0).selected_text(method).show_ui(ui, |ui| {
                for m in METHODS {
                    ui.selectable_value(&mut t.request.method, m.to_owned(), RichText::new(m).color(method_color(p, m)));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                save = ui.add(egui::Button::new(tr!("{}  Save", icon::FLOPPY_DISK)).min_size(vec2(76.0, 32.0))).on_hover_text(tl("Cmd+S")).clicked();
                if comparing {
                    ui.add_sized([30.0, 30.0], egui::Spinner::new().size(16.0).color(p.accent));
                } else {
                    let r = icon_button(ui, icon::ARROWS_LEFT_RIGHT, tl("Compare with another environment"));
                    egui::Popup::menu(&r).show(|ui| {
                        ui.set_min_width(200.0);
                        muted(ui, if others.is_empty() { tl("Add another environment to compare the same request on both.") } else { tl("Send to both and compare with") });
                        for (id, name) in &others {
                            if ui.button(name).clicked() {
                                compare = Some(*id);
                            }
                        }
                    });
                }
                if t.call.is_some() {
                    cancel = ui.add(egui::Button::new(RichText::new(tl("Cancel")).color(p.error)).min_size(vec2(84.0, 32.0))).clicked();
                } else {
                    let label = RichText::new(tr!("{}  Send", icon::PAPER_PLANE_RIGHT)).font(semibold(13.5)).color(p.on_accent);
                    send = ui.add(egui::Button::new(label).fill(p.accent).stroke(Stroke::NONE).min_size(vec2(84.0, 32.0))).on_hover_text(tl("Cmd+Enter")).clicked();
                }
                let width = ui.available_width();
                let r = field(ui, ("url", key), &mut t.request.url, tl("https://…  or paste a cURL command"), width, &vars);
                if r.lost_focus() {
                    if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        send = true;
                    }
                    t.request.split_query();
                }
            });
        });
        if let Some(e) = &t.error {
            let missing = e.starts_with(tl("No value for {}. Add it to the environment").split("{}").next().unwrap_or("-"));
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}  {e}", icon::WARNING)).color(p.warn));
                if missing && ui.link(tl("Edit variables")).clicked() {
                    self.client.ask = Some(Ask::Environments { shown: self.client.lib.active });
                }
            });
        }
        if send {
            self.client.send(&self.engine, &self.store, false);
        }
        if cancel && let Some(c) = self.client.tabs.get(self.client.open).and_then(|t| t.call.as_ref()) {
            self.engine.cancel(c.id);
        }
        if let Some(id) = compare {
            self.client.compare(&self.engine, &self.store, id, false);
        }
        if save {
            self.save_request();
        }
    }

    pub(super) fn request(&mut self, ui: &mut Ui, p: &Palette) {
        let vars = self.client.lib.variables();
        let Some(t) = self.client.tabs.get(self.client.open) else { return };
        let inherited = self.client.lib.auth_for(t.saved);
        let app = AppHeaders::of(&self.store.lock().live, &t.request, &inherited, &vars);
        let Some(t) = self.client.tabs.get_mut(self.client.open) else { return };
        let r = &mut t.request;
        let named = |label: &str, rows: &[Pair]| match rows.iter().filter(|p| p.on && !p.key.is_empty()).count() {
            0 => label.to_owned(),
            n => format!("{label} ({n})"),
        };
        let after = r.captures.len() + r.checks.len();
        let items = [
            (Pane::Params, named(tl("Parameters"), &r.params)),
            (Pane::Body, if r.body.kind == BodyKind::None { tl("Body").to_owned() } else { tr!("Body ({})", r.body.kind.label()) }),
            (Pane::Headers, named(tl("Headers"), &r.headers)),
            (Pane::Auth, tl("Authorization").to_owned()),
            (Pane::After, if after == 0 { tl("After response").to_owned() } else { tr!("After response ({})", after) }),
        ];
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some(pane) = tabs(ui, "client-pane", t.pane, &items) {
                t.pane = pane;
            }
        });
        ui.add_space(8.0);
        ui.push_id(t.key, |ui| match t.pane {
            Pane::Params => {
                scroll(ui, "params", |ui| {
                    Table { key: tl("Name"), value: tl("Value"), ..Default::default() }.show(ui, "params", &mut r.params, &vars);
                    ui.add_space(8.0);
                    check(ui, &mut r.follow, tl("Follow redirects"));
                });
            }
            Pane::Headers => scroll(ui, "headers", |ui| {
                Table { key: tl("Name"), value: tl("Value"), ..Default::default() }.show(ui, "headers", &mut r.headers, &vars);
                ui.add_space(6.0);
                muted(ui, tl("Content-Type, Accept and User-Agent are added when they are not here."));
            }),
            Pane::Body => body(ui, p, &mut r.body, &vars),
            Pane::Auth => scroll(ui, "auth", |ui| sign_in(ui, &mut r.auth, Some(&inherited), &vars, &app)),
            Pane::After => scroll(ui, "after", |ui| after_response(ui, r, &vars)),
        });
    }

    pub(super) fn reply(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(t) = self.client.tabs.get_mut(self.client.open) else { return };
        let Some(flow) = t.flow.clone() else {
            if t.call.is_some() {
                ui.centered_and_justified(|ui| ui.add(egui::Spinner::new().size(26.0).color(p.accent)));
            } else {
                blank(ui, icon::PAPER_PLANE_TILT, tl("No response yet"), tl("Press Send, or Cmd+Enter."));
            }
            return;
        };
        ui.horizontal(|ui| {
            match (&flow.state, flow.status) {
                (FlowState::Failed(_), None) => pill(ui, tl("Failed"), p.error),
                (_, Some(s)) => pill(ui, format!("{s} {}", flow.reason).trim(), status_color(p, s)),
                _ => ui.add(egui::Spinner::new().size(16.0).color(p.accent)),
            };
            if let Some(time) = flow.timing.total {
                ui.label(human_duration(time)).on_hover_ui(|ui| {
                    let t = &flow.timing;
                    for (name, d) in [(tl("Name lookup"), t.dns), (tl("Connect"), t.connect), ("TLS", t.tls), (tl("First byte"), t.ttfb)] {
                        if let Some(d) = d {
                            ui.label(format!("{name}: {}", human_duration(d)));
                        }
                    }
                });
            }
            muted(ui, human_size(flow.res_body.wire_len));
            if let Some((_, hops)) = t.sent.as_ref().filter(|(_, h)| *h > 0) {
                muted(ui, count(usize::from(*hops), "redirect"));
            }
            if !t.result.drift.is_empty()
                && ui.add(egui::Button::new(RichText::new(tr!("{}  Response changed", icon::WARNING)).color(p.warn)).frame(false)).on_hover_text(tl("See what is different from before")).clicked()
            {
                t.reply = Reply::Changes;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !flow.res_body.raw.is_empty() && icon_button(ui, icon::DOWNLOAD_SIMPLE, tl("Save response body")).clicked() {
                    let data = crate::body::decode(&flow.res_body, &flow.res_headers).data;
                    let _ = crate::ui::save_file(&crate::ui::detail::file_name(&flow), &data);
                }
            });
        });
        let running = variants::running(&self.settings.rules, &flow).cloned();
        let mut test = None;
        ui.horizontal(|ui| if t.call.is_none() { test = app_test(ui, p, &t.offered, running.as_ref()) });
        ui.add_space(2.0);
        let failed = t.result.outcomes.iter().filter(|o| !o.ok).count() + t.result.captured.iter().filter(|c| c.1.is_none()).count();
        let total = t.result.outcomes.len() + t.result.captured.len();
        let mut items = vec![(Reply::Body, if flow.is_sse() { tr!("Events ({})", flow.ws_seen) } else { tl("Response").to_owned() }), (Reply::Headers, tr!("Headers ({})", flow.res_headers.len()))];
        if total > 0 {
            items.push((Reply::Checks, if failed == 0 { tr!("Checks ({} OK)", total) } else { tr!("Checks ({} of {} failed)", failed, total) }));
        }
        if !t.result.drift.is_empty() {
            items.push((Reply::Changes, tr!("Changed ({})", t.result.drift.len())));
        }
        items.push((Reply::Sent, tl("What was sent").to_owned()));
        let shown = if items.iter().any(|(r, _)| *r == t.reply) { t.reply } else { Reply::Body };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some(r) = tabs(ui, "client-reply-tabs", shown, &items) {
                t.reply = r;
            }
        });
        ui.add_space(6.0);
        ui.push_id(("reply", t.key), |ui| match shown {
            Reply::Body if flow.is_sse() => t.events.show(ui, &flow),
            Reply::Body => {
                t.view.show(ui, &flow, true);
                t.view.change = None;
            }
            Reply::Headers => scroll(ui, "reply-headers", |ui| pairs(ui, "reply-headers", &flow.res_headers)),
            Reply::Checks => scroll(ui, "checks", |ui| {
                for o in &t.result.outcomes {
                    outcome(ui, p, o.ok, &o.text);
                }
                for (name, value) in &t.result.captured {
                    match value {
                        Some(v) => outcome(ui, p, true, &tr!("Saved {} = {}", name, v.chars().take(120).collect::<String>())),
                        None => outcome(ui, p, false, &tr!("Nothing to save as {}", name)),
                    }
                }
            }),
            Reply::Changes => scroll(ui, "changes", |ui| {
                ui.label(tl("The response no longer looks the way it did. An app written for the old one may fail."));
                ui.add_space(6.0);
                for d in &t.result.drift {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(icon::WARNING).size(16.0).color(p.warn));
                        ui.label(RichText::new(&d.path).font(mono(12.5)));
                        ui.label(&d.text);
                    });
                }
                ui.add_space(8.0);
                if ui.button(tl("This is right from now on")).clicked()
                    && let Some(id) = t.saved
                {
                    accept(&mut self.client.lib, id, &flow);
                    t.result.drift.clear();
                }
            }),
            Reply::Sent => scroll(ui, "sent", |ui| {
                ui.horizontal(|ui| {
                    if ui.button(tl("Copy as cURL")).clicked() {
                        copy(ui, crate::export::curl(&flow));
                    }
                    if ui.button(tl("Copy as OkHttp")).clicked() {
                        copy(ui, crate::export::okhttp(&flow));
                    }
                });
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(format!("{} {}", flow.method, flow.url)).font(mono(12.5))).wrap());
                section(ui, tl("Headers"));
                pairs(ui, "sent-headers", &flow.req_headers);
                if !flow.req_body.raw.is_empty() {
                    section(ui, tl("Body"));
                    let text: String = String::from_utf8_lossy(&flow.req_body.raw).chars().take(20_000).collect();
                    ui.add(egui::Label::new(RichText::new(text).font(mono(12.5))).wrap());
                }
            }),
        });
        if let Some(v) = test {
            self.test_app(v, &flow);
        }
    }
}

pub(super) fn outcome(ui: &mut Ui, p: &Palette, ok: bool, text: &str) {
    ui.horizontal_wrapped(|ui| {
        let (glyph, color) = if ok { (icon::CHECK_CIRCLE, p.green) } else { (icon::X_CIRCLE, p.error) };
        ui.label(RichText::new(glyph).size(16.0).color(color));
        ui.label(text);
    });
}

fn scroll(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
        // Keeps the last column clear of the scroll bar.
        egui::Frame::new().inner_margin(egui::Margin { right: 8, ..Default::default() }).show(ui, add);
    });
}

fn body(ui: &mut Ui, p: &Palette, b: &mut Payload, vars: &super::fields::Variables) {
    ui.horizontal(|ui| {
        choice(ui, "body-kind", &mut b.kind, &labels(&BodyKind::ALL), 150.0);
        if b.kind == BodyKind::Json && !b.text.trim().is_empty() {
            match parse_json(b.text.as_bytes()) {
                Some(v) => {
                    if ui.link(tl("Format")).clicked() {
                        b.text = serde_json::to_string_pretty(&v).unwrap_or_default();
                    }
                }
                // Variables without quotes are fine once they are filled in.
                None if b.text.contains("{{") => {}
                None => {
                    let e = serde_json::from_str::<serde_json::Value>(&b.text).err().map(|e| e.to_string()).unwrap_or_default();
                    ui.label(RichText::new(tr!("{}  Not valid JSON", icon::WARNING)).color(p.warn)).on_hover_text(e);
                }
            }
        }
    });
    ui.add_space(6.0);
    match b.kind {
        BodyKind::None => muted(ui, tl("This request is sent without a body.")).rect.width(),
        BodyKind::Json => code(ui, "json", &mut b.text, "{\n  \"name\": \"value\"\n}", true, vars).rect.width(),
        BodyKind::Text | BodyKind::Xml => code(ui, "text", &mut b.text, "", false, vars).rect.width(),
        BodyKind::Form | BodyKind::Multipart => {
            let files = b.kind == BodyKind::Multipart;
            scroll(ui, "form", |ui| {
                Table { key: tl("Name"), value: tl("Value"), files, ..Default::default() }.show(ui, "form", &mut b.form, vars);
            });
            0.0
        }
        BodyKind::File => {
            if ui.button(tr!("{}  Choose a file", icon::PAPERCLIP)).clicked()
                && let Some(f) = rfd::FileDialog::new().pick_file()
            {
                b.file = f.display().to_string();
            }
            muted(ui, &b.file).rect.width()
        }
        BodyKind::GraphQl => {
            let half = (ui.available_height() - 40.0).max(120.0) * 0.6;
            ui.allocate_ui(vec2(ui.available_width(), half), |ui| code(ui, "query", &mut b.text, "query { me { id } }", false, vars));
            title(ui, tl("Variables"));
            code(ui, "variables", &mut b.variables, "{ }", true, vars).rect.width()
        }
    };
}

/// Lets the app receive something else than the server's answer. `Some(None)` ends the test.
pub(in crate::ui) fn app_test(ui: &mut Ui, p: &Palette, offered: &[Variant], running: Option<&TrafficRule>) -> Option<Option<Variant>> {
    let mut picked = None;
    if let Some(r) = running {
        ui.label(RichText::new(icon::DEVICE_MOBILE).size(16.0).color(p.warn));
        ui.label(RichText::new(tr!("The app gets: {}", r.name.trim_start_matches(variants::PREFIX))).color(p.warn));
        if ui.link(tl("Stop")).clicked() {
            picked = Some(None);
        }
    }
    let r = ui.button(format!("{}  {}", icon::DEVICE_MOBILE, if running.is_some() { tl("Change") } else { tl("Send to the app") }));
    egui::Popup::menu(&r).show(|ui| {
        ui.set_min_width(210.0);
        muted(ui, tl("The app gets this for the same address:"));
        for v in offered {
            if ui.button(v.label()).clicked() {
                picked = Some(Some(*v));
            }
            if *v == Variant::Same {
                ui.separator();
            }
        }
    });
    picked
}

/// What the app on a device sends to the server of a request, for "From the app".
#[derive(Default)]
pub(super) struct AppHeaders {
    server: String,
    found: Option<Found>,
    devices: Vec<std::sync::Arc<str>>,
}

impl AppHeaders {
    fn of(live: &live::Live, r: &Request, inherited: &Auth, vars: &super::fields::Variables) -> Self {
        let a = if r.auth.kind == AuthKind::Inherit { inherited } else { &r.auth };
        if a.kind != AuthKind::Live {
            return Self::default();
        }
        let url = Filler { variables: vars, missing: Default::default(), app: None }.fill(&r.url);
        let name = if a.key.trim().is_empty() { tl("Authorization") } else { a.key.trim() };
        let server = live::origin(&url).map(|o| collect::short(&o).to_owned()).unwrap_or_default();
        Self { found: live.find(&url, name, &a.value), server, devices: live.devices() }
    }
    pub fn devices(live: &live::Live) -> Self {
        Self { devices: live.devices(), ..Self::default() }
    }
    fn show(&self, ui: &mut Ui) {
        let p = palette(ui);
        let (glyph, color, text) = match &self.found {
            Some(f) => {
                let ago = (time::OffsetDateTime::now_utc() - f.at).whole_seconds().max(0);
                let ago = if ago < 60 { tl("just now").to_owned() } else if ago < 3600 { tr!("{} min ago", ago / 60) } else { tr!("{} h ago", ago / 3600) };
                (icon::CHECK_CIRCLE, p.green, tr!("Ready: sent by {} {}", f.device, ago))
            }
            None if self.server.is_empty() => return,
            None => (icon::CLOCK, p.warn, tr!("Nothing sent to {} yet. Turn on the device and use the app once.", self.server)),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(glyph).size(16.0).color(color));
            ui.label(text);
        });
    }
}

/// `inherited` is what the folders above say, for requests.
pub(super) fn sign_in(ui: &mut Ui, a: &mut Auth, inherited: Option<&Auth>, vars: &super::fields::Variables, app: &AppHeaders) {
    let name = |k: AuthKind| AuthKind::ALL.iter().find(|(x, _)| *x == k).map_or("", |(_, l)| tl(l));
    choice(ui, "auth-kind", &mut a.kind, &labels(&AuthKind::ALL), 170.0);
    ui.add_space(6.0);
    let width = (ui.available_width() - 16.0).min(520.0);
    let secret = |ui: &mut Ui, id: &str, text: &mut String| {
        // A variable is no secret and should be visible.
        if text.is_empty() || text.contains("{{") {
            field(ui, id, text, tl("Value or {{variable}}"), width, vars);
        } else {
            let shown = ui.scope_id().with((id, "shown"));
            let mut show = ui.data(|d| d.get_temp(shown)).unwrap_or(false);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(text).id_salt(id).password(!show).font(mono(13.0)).margin(egui::Margin::symmetric(8, 6)).desired_width(width - 34.0));
                if icon_toggle(ui, if show { icon::EYE } else { icon::EYE_SLASH }, tl("Show"), show).clicked() {
                    show = !show;
                    ui.data_mut(|d| d.insert_temp(shown, show));
                }
            });
        }
    };
    match a.kind {
        AuthKind::Inherit => {
            let text = match inherited.map(|i| i.kind) {
                Some(AuthKind::None | AuthKind::Inherit) | None => tl("The folders above set no authorization, so nothing is added.").to_owned(),
                Some(AuthKind::Live) => tl("The sign-in of the app is used, as set on the folder.").to_owned(),
                Some(k) => tr!("{} is used, as set on the folder.", name(k)),
            };
            muted(ui, text);
            app.show(ui);
        }
        AuthKind::Live => {
            muted(ui, tl("Uses what the app on your device sends right now, so signing in there is enough. It goes to the same server only and is never saved."));
            app.show(ui);
            title(ui, tl("Header"));
            field(ui, "live-header", &mut a.key, tl("Authorization"), width, vars);
            title(ui, tl("Device"));
            let mut names: Vec<&str> = app.devices.iter().map(|d| d.as_ref()).collect();
            if !a.value.is_empty() && !names.contains(&a.value.as_str()) {
                names.push(&a.value);
            }
            let mut at = names.iter().position(|n| *n == a.value).map_or(0, |i| i + 1);
            let mut options = vec![(0, tl("Whichever was used last"))];
            options.extend(names.iter().enumerate().map(|(i, n)| (i + 1, *n)));
            choice(ui, "live-device", &mut at, &options, 240.0);
            let device = if at == 0 { String::new() } else { names[at - 1].to_owned() };
            a.value = device;
        }
        AuthKind::None => {
            muted(ui, tl("Nothing is added, even if the folder has an authorization."));
        }
        AuthKind::Bearer => {
            title(ui, tl("Token"));
            secret(ui, "token", &mut a.token);
        }
        AuthKind::Basic => {
            title(ui, tl("User"));
            field(ui, "user", &mut a.user, "", width, vars);
            title(ui, tl("Password"));
            secret(ui, "password", &mut a.password);
        }
        AuthKind::ApiKey => {
            title(ui, tl("Name"));
            field(ui, "api-key", &mut a.key, tl("X-Api-Key"), width, vars);
            title(ui, tl("Value"));
            secret(ui, "api-value", &mut a.value);
            ui.add_space(4.0);
            choice(ui, "api-place", &mut a.in_query, &[(false, tl("In a header")), (true, tl("In the address"))], 150.0);
        }
    }
}

fn after_response(ui: &mut Ui, r: &mut Request, vars: &super::fields::Variables) {
    let name_hint = |part: Part| if part == Part::Header { tl("Header name") } else { "data.token" };
    title(ui, tl("Save as variable"));
    muted(ui, tl("Keeps something from the response for the next requests, such as a token after signing in."));
    ui.spacing_mut().item_spacing.y = 5.0;
    let mut remove = None;
    for (i, c) in r.captures.iter_mut().enumerate() {
        ui.push_id(("capture", i), |ui| {
            ui.horizontal(|ui| {
                choice(ui, "part", &mut c.part, &labels(&Part::ALL), 100.0);
                let room = ui.available_width() - 80.0;
                if c.part.needs_name() {
                    field(ui, "name", &mut c.name, name_hint(c.part), room * 0.62, vars);
                }
                muted(ui, tl("as"));
                field(ui, "variable", &mut c.variable, "token", room * 0.38, vars);
                if icon_button(ui, icon::TRASH, tl("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        r.captures.remove(i);
    }
    if ui.link(tr!("{}  Add", icon::PLUS)).clicked() {
        r.captures.push(Capture::default());
    }
    ui.add_space(12.0);
    title(ui, tl("Checks"));
    muted(ui, tl("Tell whether the response is what you expect."));
    let mut remove = None;
    for (i, c) in r.checks.iter_mut().enumerate() {
        ui.push_id(("check", i), |ui| {
            ui.horizontal(|ui| {
                choice(ui, "part", &mut c.part, &labels(&Part::ALL), 100.0);
                let room = ui.available_width() - 152.0;
                if c.part.needs_name() {
                    field(ui, "name", &mut c.name, name_hint(c.part), room * 0.55, vars);
                }
                choice(ui, "rule", &mut c.rule, &labels(&Rule::ALL), 84.0);
                if c.rule != Rule::Exists {
                    field(ui, "value", &mut c.value, "", room * 0.45, vars);
                }
                if icon_button(ui, icon::TRASH, tl("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        r.checks.remove(i);
    }
    if ui.link(tr!("{}  Add a check", icon::PLUS)).clicked() {
        r.checks.push(Check::default());
    }
}
