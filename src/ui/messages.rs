//! Events of a server-sent stream and WebSocket messages: one line each, the chosen one below.

use crate::i18n::{count, tl, tr};
use super::clock;
use super::body_view::BodyView;
use super::theme::{Palette, palette, semibold};
use super::widgets::*;
use crate::body::{human_duration, human_size};
use crate::model::*;
use egui::{Align2, FontId, Margin, Rect, RichText, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

const ROW: f32 = 28.0;

#[derive(Default)]
pub struct Messages {
    pub find: String,
    chosen: Option<u64>,
    view: BodyView,
    /// Rows that match, and what they were worked out for.
    shown: Vec<usize>,
    made_for: Option<(FlowId, u64, String)>,
    at_end: bool,
    to_end: bool,
    /// Bring the message that was just opened into view.
    reveal: bool,
}

impl Messages {
    pub fn show(&mut self, ui: &mut Ui, flow: &Flow) {
        let p = palette(ui);
        if self.made_for.as_ref().is_none_or(|(id, ..)| *id != flow.id) {
            (self.chosen, self.at_end) = (None, true);
        }
        let key = (flow.id, flow.ws_seen, self.find.trim().to_lowercase());
        if self.made_for.as_ref() != Some(&key) {
            let find = key.2.as_str();
            let hit = |m: &WsMessage| find.is_empty() || m.name.to_lowercase().contains(find) || m.event_id.to_lowercase() == find || (m.is_text() && String::from_utf8_lossy(&m.data).to_lowercase().contains(find));
            self.shown = flow.ws.iter().enumerate().filter(|(_, m)| hit(m)).map(|(i, _)| i).collect();
            self.made_for = Some(key);
        }
        self.head(ui, p, flow);
        if flow.ws.is_empty() {
            let (title, detail) = match (&flow.state, flow.is_ws) {
                (FlowState::Streaming | FlowState::Pending, false) => (tl("Waiting for events"), tl("They appear here the moment the server sends them.")),
                (_, false) => (tl("No events"), tl("The server sent none. See Response for what it did send.")),
                _ => (tl("No messages yet"), tl("Messages appear here as they are sent or received.")),
            };
            return blank(ui, icon::CHATS, title, detail);
        }
        if let Some(m) = self.chosen.and_then(|seq| flow.ws.iter().find(|m| m.seq == seq)) {
            egui::Panel::bottom("message").resizable(true).default_size(240.0).size_range(90.0..=600.0)
                .frame(egui::Frame::new().inner_margin(Margin { top: 8, ..Default::default() }))
                .show(ui, |ui| {
                    // The body viewer takes a message as if it were a response.
                    let mut f = Flow::new(flow.id.wrapping_mul(1_000_000) + m.seq, flow.source.clone(), "GET", &flow.url);
                    f.state = FlowState::Done;
                    f.res_body = Body { raw: m.data.clone(), wire_len: m.len, truncated: (m.data.len() as u64) < m.len, evicted: false };
                    self.view.show(ui, &f, true);
                    self.view.change = None;
                });
        }
        if self.shown.is_empty() {
            return blank(ui, icon::MAGNIFYING_GLASS, tl("Nothing found"), tl("No message here contains this text."));
        }
        let names = flow.ws.iter().any(|m| !m.name.is_empty());
        let all = ui.max_rect();
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical().id_salt(("messages", flow.id)).auto_shrink(false).stick_to_bottom(self.chosen.is_none());
        if std::mem::take(&mut self.to_end) {
            area = area.vertical_scroll_offset(self.shown.len() as f32 * ROW);
        } else if std::mem::take(&mut self.reveal)
            && let Some(at) = self.shown.iter().position(|i| Some(flow.ws[*i].seq) == self.chosen)
        {
            area = area.vertical_scroll_offset((at as f32 * ROW - all.height() / 2.0).max(0.0));
        }
        let out = area.show_rows(ui, ROW, self.shown.len(), |ui, range| {
            for i in range {
                self.row(ui, p, &flow.ws[self.shown[i]], names);
            }
        });
        let hidden = out.content_size.y - out.inner_rect.height();
        self.at_end = hidden <= 0.0 || out.state.clamped_offset().y >= hidden - ROW;
        if !self.at_end {
            let spot = Rect::from_center_size(pos2(all.center().x, out.inner_rect.bottom() - 22.0), vec2(90.0, 26.0));
            let label = RichText::new(tr!("{}  Latest", icon::ARROW_DOWN)).font(semibold(12.5)).color(p.on_accent);
            if ui.put(spot, egui::Button::new(label).fill(p.accent).corner_radius(13)).clicked() {
                (self.to_end, self.chosen) = (true, None);
            }
        }
    }

    /// Search, and how the stream is doing.
    fn head(&mut self, ui: &mut Ui, p: &Palette, flow: &Flow) {
        let word = if flow.is_ws { "message" } else { "event" };
        ui.horizontal(|ui| {
            let (color, text) = match &flow.state {
                FlowState::Streaming | FlowState::Pending => (p.green, tl("Open").to_owned()),
                FlowState::Failed(_) => (p.error, tl("Interrupted").to_owned()),
                _ => {
                    let who = if flow.closed_by_app && flow.source.key.as_ref() == crate::proxy::API_SOURCE { tl("Closed by you") } else if flow.closed_by_app { tl("Closed by the app") } else if flow.is_ws { tl("Closed") } else { tl("Closed by the server") };
                    (p.muted, flow.timing.total.map_or(who.to_owned(), |t| tr!("{} after {}", who, human_duration(t))))
                }
            };
            let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.label(RichText::new(text).color(if color == p.green { p.ink } else { color }));
            let count = if self.shown.len() == flow.ws.len() { if flow.is_ws { count(flow.ws_seen as usize, "message") } else { count(flow.ws_seen as usize, "event") } } else { tr!("{} found", self.shown.len()) };
            muted(ui, count);
            let dropped = flow.ws.first().map_or(0, |m| m.seq);
            if dropped > 0 {
                muted(ui, tr!("({} oldest dropped)", dropped)).on_hover_text(tl("Only the newest are kept in memory"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                copy_button(ui, egui::Id::unique("copy-messages"), tl("Copy all shown"), || {
                    self.shown.iter().map(|i| String::from_utf8_lossy(&flow.ws[*i].data).into_owned()).collect::<Vec<_>>().join("\n")
                });
                let width = (ui.available_width() - 8.0).clamp(60.0, 200.0);
                clearable(ui, "find-message", &mut self.find, tr!("Find {}", word), width);
            });
        });
        ui.add_space(6.0);
    }

    fn row(&mut self, ui: &mut Ui, p: &Palette, m: &WsMessage, names: bool) {
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let text = if m.is_text() { String::from_utf8_lossy(&m.data[..m.data.len().min(600)]).replace(['\n', '\r'], " ") } else { format!("{} {}", m.kind(), human_size(m.len)) };
        let on = self.chosen == Some(m.seq);
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{} {text}", m.name)));
        if on || r.hovered() || r.has_focus() {
            ui.painter().rect_filled(rect, 4, if on { p.selected } else { p.hover });
        }
        let paint = ui.painter();
        let y = rect.center().y;
        let mut x = rect.left() + 8.0;
        let time = paint.layout_no_wrap(clock(m.at), FontId::proportional(12.0), p.muted);
        paint.galley(pos2(x, y - time.size().y / 2.0), time.clone(), p.muted);
        x += time.size().x + 10.0;
        let sent = m.direction == WsDirection::Sent;
        if names {
            let bad = m.name.to_lowercase().contains("error");
            let mut job = egui::text::LayoutJob::simple_singleline(if m.name.is_empty() { "message".into() } else { m.name.clone() }, semibold(12.5), if bad { p.error } else if m.name.is_empty() { p.muted } else { p.ink });
            job.wrap = egui::text::TextWrapping::truncate_at_width(92.0);
            let g = paint.layout_job(job);
            paint.galley(pos2(x, y - g.size().y / 2.0), g, p.ink);
            x += 100.0;
        } else if sent || m.event_id.is_empty() {
            let (glyph, color) = if sent { (icon::ARROW_UP, p.violet) } else { (icon::ARROW_DOWN, p.accent) };
            paint.text(pos2(x, y), Align2::LEFT_CENTER, glyph, FontId::proportional(14.0), color);
            x += 20.0;
        }
        let mut right = rect.right() - 8.0;
        if !m.event_id.is_empty() {
            let id: String = m.event_id.chars().take(16).collect();
            let g = paint.layout_no_wrap(id, FontId::proportional(12.0), p.muted);
            right -= g.size().x;
            paint.galley(pos2(right, y - g.size().y / 2.0), g, p.muted);
            right -= 10.0;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(text, super::theme::mono(12.5), p.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width((right - x).max(10.0));
        let g = paint.layout_job(job);
        paint.galley(pos2(x, y - g.size().y / 2.0), g, p.ink);
        if r.clicked() {
            self.chosen = (!on).then_some(m.seq);
            self.reveal = !on;
        }
        let mut hint = vec![];
        if !m.name.is_empty() {
            hint.push(tr!("Event: {}", m.name));
        }
        if !m.event_id.is_empty() {
            hint.push(tr!("Id: {}", m.event_id));
        }
        hint.push(human_size(m.len));
        r.on_hover_text(hint.join("\n"));
    }
}
