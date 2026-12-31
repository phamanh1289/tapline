//! Everything about the selected request.

use crate::i18n::{tl, tr};
use super::App;
use super::list::{RowAction, copy_menu};
use super::theme::{Palette, palette, semibold};
use super::widgets::*;
use super::{clock, local_time};
use crate::body::{decode_jwt, human_duration, human_size, parse_pairs};
use crate::api::variants;
use crate::model::*;
use egui::{Margin, RichText, Sense, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailTab {
    Overview,
    Headers,
    Payload,
    Response,
    Messages,
}

impl App {
    pub(super) fn show_detail(&mut self, ui: &mut Ui, flow: &Arc<Flow>) {
        ui.painter().vline(ui.max_rect().left() + 0.5, ui.max_rect().y_range(), Stroke::new(1.0, palette(ui).line));
        let mut entrance = std::mem::take(&mut self.detail_entrance);
        entrance.show(ui, flow.id, |ui| self.detail(ui, flow));
        self.detail_entrance = entrance;
    }

    fn detail(&mut self, ui: &mut Ui, flow: &Arc<Flow>) {
        let p = palette(ui);
        ui.set_min_size(ui.available_size());
        egui::Frame::new().inner_margin(Margin { left: 14, right: 10, top: 10, bottom: 2 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            self.detail_head(ui, p, flow);
        });
        let mut items = vec![(DetailTab::Overview, tl("Overview").to_owned())];
        if flow.method != "CONNECT" {
            items.push((DetailTab::Headers, tl("Headers").into()));
            items.push((DetailTab::Payload, tl("Payload").into()));
            items.push((DetailTab::Response, tl("Response").into()));
        }
        if flow.is_ws {
            items.pop();
            items.push((DetailTab::Messages, tr!("Messages ({})", flow.ws_seen)));
        } else if flow.is_sse() {
            items.insert(3, (DetailTab::Messages, tr!("Events ({})", flow.ws_seen)));
            // The events are what one looks for in a stream. The raw response stays a click away.
            if self.stream_opened != Some(flow.id) {
                self.stream_opened = Some(flow.id);
                if self.tab == DetailTab::Response {
                    self.tab = DetailTab::Messages;
                }
            }
        }
        // Keep the chosen tab for the next request, but never point at a missing one.
        let shown = match self.tab {
            t if items.iter().any(|(x, _)| *x == t) => t,
            DetailTab::Response if flow.is_ws => DetailTab::Messages,
            DetailTab::Messages if flow.method != "CONNECT" => DetailTab::Response,
            _ => DetailTab::Overview,
        };
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.x = 0.0;
            if let Some(t) = tabs(ui, "detail", shown, &items) {
                self.tab = t;
            }
        });
        let y = ui.min_rect().bottom();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.line));
        egui::Frame::new().inner_margin(Margin { left: 12, right: 8, top: 6, bottom: 8 }).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            match shown {
                DetailTab::Overview => scroll(ui, "overview", |ui| overview(ui, p, flow)),
                DetailTab::Headers => scroll(ui, "headers", |ui| headers(ui, p, flow)),
                DetailTab::Payload => self.payload(ui, flow),
                DetailTab::Response => {
                    self.body[1].show(ui, flow, true);
                    if let Some((path, value)) = self.body[1].change.take() {
                        self.add_edit(flow, path, value);
                    }
                }
                DetailTab::Messages => self.messages.show(ui, flow),
            }
        });
    }

    fn detail_head(&mut self, ui: &mut Ui, p: &Palette, flow: &Arc<Flow>) {
        ui.horizontal(|ui| {
            pill(ui, &flow.method, method_color(p, &flow.method));
            match (&flow.state, flow.status) {
                (FlowState::Failed(_), None) => {
                    pill(ui, tl("Failed"), p.error);
                }
                (_, Some(s)) => {
                    pill(ui, format!("{s} {}", flow.reason).trim(), status_color(p, s));
                }
                (FlowState::Tunnel(_), _) => {
                    pill(ui, tl("Not decrypted"), p.muted);
                }
                _ => {
                    ui.add(egui::Spinner::new().size(16.0).color(p.accent));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if icon_button(ui, icon::X, tl("Close (Esc)")).clicked() {
                    self.select(None);
                }
                if icon_toggle(ui, icon::PUSH_PIN, tl("Keep when clearing"), flow.pinned).clicked() {
                    self.run(ui.ctx(), RowAction::Pin, flow);
                }
                if !flow.res_body.raw.is_empty() && icon_button(ui, icon::DOWNLOAD_SIMPLE, tl("Save response body")).clicked() {
                    let data = crate::body::decode(&flow.res_body, &flow.res_headers).data;
                    if let Some(Err(e)) = super::save_file(&file_name(flow), &data) {
                        self.toast(true, tr!("Could not save: {}", e));
                    }
                }
                let r = icon_button(ui, icon::COPY, tl("Copy as"));
                let picked = egui::Popup::menu(&r).show(|ui| {
                    ui.set_min_width(230.0);
                    copy_menu(ui, flow)
                });
                if let Some(a) = picked.and_then(|r| r.inner) {
                    self.run(ui.ctx(), a, flow);
                }
                if flow.method != "CONNECT" && !flow.is_ws {
                    let running = variants::running(&self.settings.rules, flow).cloned();
                    let r = icon_toggle(ui, icon::SHUFFLE, tl("Give the app another response"), running.is_some());
                    let picked = egui::Popup::menu(&r).show(|ui| {
                        ui.set_min_width(210.0);
                        let mut picked = None;
                        if let Some(r) = &running {
                            muted(ui, tr!("The app gets: {}", r.name.trim_start_matches(variants::PREFIX)));
                            if ui.button(tl("Stop")).clicked() {
                                picked = Some(None);
                            }
                            ui.separator();
                        }
                        if ui.button(tl("Write it yourself")).clicked() {
                            self.run(ui.ctx(), RowAction::Mock, flow);
                        }
                        for v in variants::offered(flow).into_iter().filter(|v| *v != variants::Variant::Same) {
                            if ui.button(v.label()).clicked() {
                                picked = Some(Some(v));
                            }
                        }
                        picked
                    });
                    if let Some(v) = picked.and_then(|r| r.inner) {
                        self.test_app(v, flow);
                    }
                    if icon_button(ui, icon::PENCIL_SIMPLE_LINE, tl("Open in API client")).clicked() {
                        self.run(ui.ctx(), RowAction::Edit, flow);
                    }
                    if icon_button(ui, icon::ARROW_CLOCKWISE, tl("Send again (Cmd+R)")).clicked() {
                        self.run(ui.ctx(), RowAction::Resend, flow);
                    }
                }
            });
        });
        egui::ScrollArea::vertical().id_salt("url").max_height(56.0).show(ui, |ui| {
            let mut job = egui::text::LayoutJob::default();
            let font = super::theme::mono(12.5);
            let mut add = |t: &str, c| job.append(t, 0.0, egui::TextFormat::simple(font.clone(), c));
            let (base, query) = flow.url.split_once('?').unwrap_or((&flow.url, ""));
            let at = base.find("://").map_or(0, |i| i + 3);
            let path_at = base[at..].find('/').map_or(base.len(), |i| at + i);
            add(&base[..path_at], p.muted);
            add(&base[path_at..], p.ink);
            if !query.is_empty() {
                add(&format!("?{query}"), p.muted);
            }
            job.wrap.break_anywhere = true;
            ui.add(egui::Label::new(job).wrap().selectable(true));
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            let secure = matches!(flow.scheme.as_str(), "https" | "wss");
            let protocol = match &flow.conn.tls_version {
                Some(v) => format!("{}  {v}", icon::LOCK_SIMPLE),
                None if secure => format!("{}  HTTPS", icon::LOCK_SIMPLE),
                None => tr!("{}  Not encrypted", icon::WARNING),
            };
            ui.spacing_mut().item_spacing.x = 16.0;
            ui.label(RichText::new(protocol).color(if secure { p.muted } else { p.warn }));
            for fact in [&flow.conn.server_http, &flow.source.label().to_string()] {
                if !fact.is_empty() {
                    muted(ui, fact);
                }
            }
            if flow.res_body.wire_len > 0 {
                muted(ui, human_size(flow.res_body.wire_len));
            }
            if let Some(r) = &flow.rule {
                pill(ui, if r == crate::playback::NAME { crate::i18n::shown(r) } else { tl("Changed by a rule") }, p.violet);
            }
        });
        for b in &flow.broken {
            ui.add(egui::Label::new(RichText::new(tr!("{}  Check not passed: {}", icon::SEAL_WARNING, b)).color(p.error)).wrap());
        }
        if flow.timing.total.is_some_and(|t| !t.is_zero()) && flow.method != "CONNECT" {
            trace(ui, p, &flow.timing);
        }
    }

    fn payload(&mut self, ui: &mut Ui, flow: &Flow) {
        let query = flow.query.as_deref().map(parse_pairs).unwrap_or_default();
        if query.is_empty() {
            return self.body[0].show(ui, flow, false);
        }
        let has_body = flow.req_body.wire_len > 0;
        section(ui, tl("Query"));
        let max = if has_body { ui.available_height() * 0.4 } else { ui.available_height() };
        egui::ScrollArea::vertical().id_salt("query").max_height(max).auto_shrink([false, true]).show(ui, |ui| {
            pairs(ui, "query", &query);
        });
        if has_body {
            section(ui, tl("Body"));
            self.body[0].show(ui, flow, false);
        }
    }
}

fn scroll(ui: &mut Ui, id: &str, f: impl FnOnce(&mut Ui)) {
    egui::ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
        ui.set_width(ui.available_width() - 6.0);
        f(ui);
    });
}

fn overview(ui: &mut Ui, p: &Palette, f: &Flow) {
    match &f.state {
        FlowState::Failed(e) => problem(ui, p, crate::i18n::shown(e)),
        FlowState::Tunnel(reason) => problem(ui, p, match reason {
            TunnelReason::Excluded => tl("This host is on the \"do not decrypt\" list in Settings, so it was passed through untouched."),
            TunnelReason::AutoBypass => tl("The app refused the Tapline certificate, so this host is passed through to keep the app working. After installing the certificate or changing the app, choose \"Try again\" next to the device."),
            TunnelReason::NotHttp => tl("This connection does not carry HTTP, so it was passed through untouched."),
        }),
        _ => {}
    }
    let mut rows = vec![(tl("Source").into(), f.source.name.to_string()), (tl("Started").into(), clock(f.started))];
    let mut add = |k: &str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.is_empty()) {
            rows.push((k.into(), v));
        }
    };
    add(tl("App"), f.source.app.as_ref().map(|a| a.to_string()));
    add(tl("Rule applied"), f.rule.clone());
    add(tl("Operation"), f.operation.clone());
    add(tl("Server address"), f.conn.remote_addr.clone());
    let (c, s) = (&f.conn.client_http, &f.conn.server_http);
    add(tl("Protocol"), Some(if s.is_empty() || c == s { c.clone() } else { tr!("{} from the app, {} to the server", c, s) }));
    add("TLS", f.conn.tls_version.as_ref().map(|v| format!("{v}, {}", f.conn.cipher.as_deref().unwrap_or(""))));
    add(tl("Request body"), (f.req_body.wire_len > 0).then(|| human_size(f.req_body.wire_len)));
    add(tl("Response body"), (f.res_body.wire_len > 0).then(|| {
        let enc = header(&f.res_headers, "content-encoding").map(|e| format!(" ({e})")).unwrap_or_default();
        format!("{}{enc}", human_size(f.res_body.wire_len))
    }));
    section(ui, tl("General"));
    pairs(ui, "general", &rows);
    if f.timing.total.is_some() && f.method != "CONNECT" {
        section(ui, tl("Timing"));
        timing(ui, p, &f.timing);
    }
}

fn problem(ui: &mut Ui, p: &Palette, text: &str) {
    egui::Frame::new().fill(p.panel).stroke(Stroke::new(1.0, p.line)).corner_radius(6).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(icon::WARNING).color(p.warn).size(16.0));
            ui.add(egui::Label::new(text).wrap().selectable(true));
        });
    });
}

type Phase = (&'static str, Duration, Duration, egui::Color32);

/// Name, start, length and color of each phase, plus the length of all of them.
fn phases(p: &Palette, t: &Timing) -> (Vec<Phase>, f32) {
    let total = t.total.unwrap_or_default();
    let setup: Duration = [t.dns, t.connect, t.tls].iter().flatten().sum();
    let ttfb = t.ttfb.unwrap_or(total);
    let mut at = Duration::ZERO;
    let mut phases = vec![];
    for (name, d, color) in [
        (tl("Find host (DNS)"), t.dns, p.edge),
        (tl("Connect"), t.connect, p.muted),
        ("TLS handshake", t.tls, p.edge),
        (tl("Wait for server"), Some(ttfb.saturating_sub(setup)), p.bars[0]),
        (tl("Download"), Some(total.saturating_sub(ttfb)), p.bars[0].lerp_to_gamma(p.ground, 0.45)),
    ] {
        if let Some(d) = d {
            phases.push((name, at, d, color));
            at += d;
        }
    }
    (phases, total.max(at).as_secs_f32().max(1e-6))
}

/// The request as one line of colored bars, like a row of the app icon.
fn trace(ui: &mut Ui, p: &Palette, t: &Timing) {
    let (list, scale) = phases(p, t);
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 74.0).max(80.0);
        let (rect, r) = ui.allocate_exact_size(vec2(width, 14.0), Sense::hover());
        let gap = 2.0;
        let usable = width - gap * list.len().saturating_sub(1) as f32;
        // Short phases stay visible; the rest shares what is left.
        let floors: Vec<f32> = list.iter().map(|x| (x.2.as_secs_f32() / scale * usable).max(5.0)).collect();
        let shrink = usable / floors.iter().sum::<f32>().max(1.0);
        let mut x = rect.left();
        for (phase, w) in list.iter().zip(floors) {
            let bar = egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 3.5), vec2(w * shrink, 7.0));
            ui.painter().rect_filled(bar, 3.5, phase.3);
            x += w * shrink + gap;
        }
        r.on_hover_ui(|ui| {
            for (name, _, d, color) in &list {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::SQUARE).color(*color));
                    ui.label(format!("{name}  {}", human_duration(*d)));
                });
            }
        });
        ui.label(RichText::new(human_duration(t.total.unwrap_or_default())).font(semibold(13.0)));
    });
}

fn timing(ui: &mut Ui, p: &Palette, t: &Timing) {
    let (phases, scale) = phases(p, t);
    for (name, start, d, color) in phases {
        ui.horizontal(|ui| {
            fixed_label(ui, 124.0, RichText::new(name).color(p.muted));
            let width = (ui.available_width() - 80.0).max(40.0);
            let (rect, _) = ui.allocate_exact_size(vec2(width, 10.0), Sense::hover());
            ui.painter().rect_filled(rect, 5, p.panel);
            let x = rect.left() + start.as_secs_f32() / scale * width;
            let w = (d.as_secs_f32() / scale * width).max(2.0).min(rect.right() - x + 2.0);
            ui.painter().rect_filled(egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w.max(5.0), rect.height())), 5, color);
            ui.label(human_duration(d));
        });
    }
    if t.reused {
        muted(ui, tl("An open connection was reused, so there was nothing to set up."));
    }
}

fn headers(ui: &mut Ui, p: &Palette, f: &Flow) {
    if !f.res_headers.is_empty() {
        header_group(ui, tl("Response headers"), "res", &f.res_headers);
    }
    header_group(ui, tl("Request headers"), "req", &f.req_headers);
    if !f.res_trailers.is_empty() {
        header_group(ui, tl("Response trailers"), "trailers", &f.res_trailers);
    }
    let token = header(&f.req_headers, "authorization").and_then(|v| v.split_once(' ')).and_then(|(_, t)| decode_jwt(t));
    if let Some((_, claims)) = token {
        section(ui, tl("Access token (JWT)"));
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        if let Some(exp) = claims.get("exp").and_then(serde_json::Value::as_i64) {
            let when = local_time(exp).unwrap_or_default();
            let (text, color) = if exp < now { (tr!("Expired {}", when), p.error) } else { (tr!("Valid until {}", when), p.green) };
            ui.label(RichText::new(text).color(color));
        }
        let rows: Vec<_> = claims.as_object().into_iter().flatten()
            .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
            .collect();
        pairs(ui, "jwt", &rows);
    }
}

fn header_group(ui: &mut Ui, name: &str, id: &str, list: &Headers) {
    ui.horizontal(|ui| {
        title(ui, name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            copy_button(ui, egui::Id::unique(("copy-all", id)), tl("Copy all headers"), || {
                list.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n")
            });
        });
    });
    pairs(ui, id, list);
    ui.add_space(6.0);
}

/// File name for a saved body, with an extension that matches its type.
pub(super) fn file_name(f: &Flow) -> String {
    let last = f.path.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("response");
    let last: String = last.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    if last.contains('.') {
        return last;
    }
    let ext = match f.res_type() {
        ContentKind::Json => "json",
        ContentKind::Html => "html",
        ContentKind::Css => "css",
        ContentKind::Script => "js",
        ContentKind::Xml => "xml",
        ContentKind::Image => header(&f.res_headers, "content-type").and_then(|m| m.split(['/', ';', '+']).nth(1)).unwrap_or("png"),
        ContentKind::Text | ContentKind::Form | ContentKind::EventStream => "txt",
        _ => "bin",
    };
    format!("{last}.{ext}")
}
