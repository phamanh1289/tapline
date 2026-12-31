//! The activity dock: totals, and every request as a dash, stacked by the moment it was sent.
//! Long quiet periods are folded away.

use crate::i18n::{count, tl, tr};
use super::theme::{palette, semibold};
use super::widgets::{animated, muted, semibold_label};
use super::{App, clock};
use crate::body::{human_duration, human_size};
use crate::filter::KindTab;
use crate::model::*;
use egui::{Align2, Color32, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_phosphor::regular as icon;
use std::sync::Arc;
use time::OffsetDateTime;

pub const HEIGHT: f32 = 88.0;
/// A dash is one request, or several where more were sent than fit above each other.
const DASH: egui::Vec2 = vec2(15.0, 5.0);
const PITCH: egui::Vec2 = vec2(18.0, 7.5);
/// Bars drawn at once. Scrolling moves this window.
const WINDOW: usize = 400;
const IDLE_WIDTH: f32 = 52.0;
const BUSY_WIDTH: f32 = 66.0;
/// A single quick request must not fill the whole axis.
const MAX_SCALE: f32 = 420.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Section {
    /// Seconds.
    t0: f64,
    t1: f64,
    x0: f32,
    x1: f32,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Busy,
    /// Nothing was happening.
    Idle,
    /// Only waiting for something slow. Bars cross it.
    Waiting,
}

/// Start and end of a request in seconds. Without an end (open connections) it keeps nothing busy.
type Span = (f64, Option<f64>);

/// Places `spans`, in order of their start, on an axis of `width` points.
/// Returns the sections and the points per second inside busy ones.
fn layout(spans: &[Span], width: f32) -> (Vec<Section>, f32) {
    let mut events: Vec<(f64, i32)> = vec![];
    for (a, b) in spans {
        events.push((*a, b.is_some() as i32));
        events.extend(b.map(|b| (b.max(*a), -1)));
    }
    events.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
    let Some(first) = events.first() else { return (vec![], 1.0) };
    let mut parts = vec![(first.0, first.0, Kind::Busy)];
    let mut open = 0;
    for w in events.windows(2) {
        open += w[0].1;
        let (kind, limit) = if open > 0 { (Kind::Waiting, 4.0) } else { (Kind::Idle, 1.0) };
        if w[1].0 - w[0].0 > limit {
            parts.push((w[0].0, w[1].0, kind));
            parts.push((w[1].0, w[1].0, Kind::Busy));
        } else if let Some(p) = parts.last_mut() {
            p.1 = w[1].0;
        }
    }
    // The newest activity always fits; older parts are reached by scrolling.
    let fits = ((width + IDLE_WIDTH) / (BUSY_WIDTH + IDLE_WIDTH)).floor().max(1.0) as usize;
    let busy = parts.len().div_ceil(2);
    if busy > fits {
        parts.drain(..(busy - fits) * 2);
    }
    let idle = parts.len() / 2;
    let room = width - idle as f32 * IDLE_WIDTH;
    let lengths: Vec<f32> = parts.iter().step_by(2).map(|p| (p.1 - p.0) as f32).collect();
    // Short bursts get a minimum width; the rest share what is left on one scale.
    let mut scale = MAX_SCALE;
    let mut small = 0;
    loop {
        let long: Vec<f32> = lengths.iter().copied().filter(|l| small == 0 || l * scale > BUSY_WIDTH).collect();
        let sum: f32 = long.iter().sum();
        if sum <= 0.0 {
            break;
        }
        let next = ((room - (lengths.len() - long.len()) as f32 * BUSY_WIDTH) / sum).clamp(0.001, scale);
        let count = lengths.iter().filter(|l| **l * next <= BUSY_WIDTH).count();
        let settled = count == small && next == scale;
        (scale, small) = (next, count);
        if settled || small == lengths.len() {
            break;
        }
    }
    let mut x = 0.0;
    let sections = parts
        .into_iter()
        .map(|(t0, t1, kind)| {
            let w = if kind == Kind::Busy { ((t1 - t0) as f32 * scale).max(BUSY_WIDTH) } else { IDLE_WIDTH };
            x += w;
            Section { t0, t1, x0: x - w, x1: x, kind }
        })
        .collect();
    (sections, scale)
}

fn x_at(sections: &[Section], scale: f32, t: f64) -> f32 {
    let Some(s) = sections.iter().find(|s| t <= s.t1).or(sections.last()) else { return 0.0 };
    let t = t.clamp(s.t0, s.t1);
    match s.kind {
        Kind::Busy => s.x0 + (t - s.t0) as f32 * scale,
        _ => egui::remap(t, s.t0..=s.t1, s.x0 as f64..=s.x1 as f64) as f32,
    }
}

fn t_at(sections: &[Section], scale: f32, x: f32) -> f64 {
    let Some(s) = sections.iter().find(|s| x <= s.x1).or(sections.last()) else { return 0.0 };
    let x = x.clamp(s.x0, s.x1);
    match s.kind {
        Kind::Busy => (s.t0 + ((x - s.x0) / scale) as f64).min(s.t1),
        _ => egui::remap(x as f64, s.x0 as f64..=s.x1 as f64, s.t0..=s.t1),
    }
}

fn short(seconds: f64) -> String {
    match seconds {
        s if s < 60.0 => format!("{s:.0} s"),
        s if s < 3600.0 => tr!("{} min", format!("{:.0}", s / 60.0)),
        s => format!("{:.0} h", s / 3600.0),
    }
}

impl App {
    /// Drag selects a period, a click opens the request, scrolling goes back in time.
    pub(super) fn activity(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let all = ui.max_rect();
        ui.painter().hline(all.x_range(), all.top() + 0.5, Stroke::new(1.0, p.line));
        let left = Rect::from_min_size(all.min + vec2(14.0, 0.0), vec2(168.0, all.height()));
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::Min)));
        self.totals(&mut side);
        let chart = Rect::from_min_max(pos2(left.right() + 12.0, all.top() + 8.0), all.max - vec2(14.0, 6.0));
        self.draw_activity(ui, chart);
    }

    fn totals(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let s = &self.stats;
        ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
        ui.add_space(11.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(s.requests.to_string()).font(semibold(22.0)).color(p.ink));
            muted(ui, if s.requests == 1 { tl("request") } else { tl("requests") });
        });
        let errors = self.filter.tab == KindTab::Errors;
        if s.failed > 0 || errors {
            let text = RichText::new(tr!("{} failed", s.failed)).font(semibold(12.5)).color(if errors { p.ground } else { p.error });
            let fill = if errors { p.error } else { p.error.gamma_multiply(0.16) };
            let r = ui.add(egui::Button::new(text).fill(fill).stroke(Stroke::NONE).corner_radius(5).min_size(vec2(0.0, 20.0)));
            let hint = if errors { tl("Show all requests") } else { tl("Show only failed requests") };
            if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked() {
                self.filter.tab = if errors { KindTab::All } else { KindTab::Errors };
                self.dirty = true;
            }
        } else {
            muted(ui, tl("None failed"));
        }
        let s = &self.stats;
        let text = tr!("{} on average, {}", human_duration(s.average), human_size(s.received));
        ui.add(egui::Label::new(RichText::new(text).size(12.0).color(p.muted)).truncate()).on_hover_text(tl("Average duration, and data received"));
    }

    fn draw_activity(&mut self, ui: &mut Ui, rect: Rect) {
        let p = palette(ui);
        let r = ui.interact(rect, ui.scope_id().with("activity"), Sense::click_and_drag());
        let painter = ui.painter_at(rect.expand(1.0));
        if self.timeline.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, tl("No requests here yet"), FontId::proportional(12.5), p.muted);
            return;
        }
        let len = self.timeline.len();
        // The place we scrolled to may have been removed or filtered out since.
        self.timeline_end = self.timeline_end.filter(|id| *id >= self.timeline[0].id);
        if r.hovered() {
            let d = ui.input(|i| i.smooth_scroll_delta());
            self.timeline_scroll += (d.x + d.y) / 6.0;
        }
        let steps = self.timeline_scroll.trunc();
        self.timeline_scroll -= steps;
        let mut end = self.timeline_end.map_or(len, |id| self.timeline.partition_point(|f| f.id <= id)).clamp(1, len);
        if steps != 0.0 {
            end = end.saturating_add_signed(-steps as isize).clamp(WINDOW.min(len).div_ceil(4).max(1), len);
            self.timeline_end = (end < len).then(|| self.timeline[end - 1].id);
        }
        let start = end.saturating_sub(WINDOW);
        let flows: &[Arc<Flow>] = &self.timeline[start..end];
        let origin = flows[0].started;
        let secs = |t: OffsetDateTime| (t - origin).as_seconds_f64();
        // Only the moment of sending counts here; how long it took is in the list.
        let mut spans: Vec<Span> = flows.iter().map(|f| (secs(f.started), Some(secs(f.started) + 0.05))).collect();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (sections, scale) = layout(&spans, rect.width() - DASH.x);
        let from = sections[0].t0;
        let x_of = |t: f64| rect.left() + x_at(&sections, scale, t);
        let base = rect.bottom() - 15.0;

        for s in &sections {
            let (x0, x1) = (rect.left() + s.x0, rect.left() + s.x1 + if s.kind == Kind::Busy { DASH.x } else { 0.0 });
            if s.kind == Kind::Busy {
                painter.hline(x0..=x1, base + 2.5, Stroke::new(1.0, p.edge));
                let label = clock(origin + time::Duration::seconds_f64(s.t0));
                painter.text(pos2(x0, base + 4.0), Align2::LEFT_TOP, &label[..label.len().min(8)], FontId::proportional(11.0), p.muted);
            } else {
                // A pause, written where the line is broken.
                let at = pos2((x0 + DASH.x + x1) / 2.0, base + 2.0);
                painter.text(at, Align2::CENTER_CENTER, short(s.t1 - s.t0), FontId::proportional(11.0), p.muted);
            }
        }

        let range = self.filter.range.map(|(a, b)| (secs(a), secs(b)));
        if let Some((a, b)) = range {
            let sel = Rect::from_x_y_ranges(x_of(a)..=x_of(b).max(x_of(a) + 2.0) + DASH.x / 2.0, rect.top()..=base + 2.0);
            painter.rect(sel, 5, p.selected.gamma_multiply(0.75), Stroke::new(1.0, p.accent), StrokeKind::Inside);
        }

        let mut columns: std::collections::BTreeMap<(usize, i32), Vec<&Arc<Flow>>> = Default::default();
        for f in flows.iter().filter(|f| secs(f.started) >= from) {
            // Counted from the start of each busy period, so no dash slips into the pause before it.
            let t = secs(f.started);
            let i = sections.iter().rposition(|s| s.t0 <= t).unwrap_or(0);
            columns.entry((i, ((x_at(&sections, scale, t) - sections[i].x0) / PITCH.x) as i32)).or_default().push(f);
        }
        let room = (((base - rect.top()) / PITCH.y) as usize).max(1);
        let most = columns.values().map(Vec::len).max().unwrap_or(1);
        let each = most.div_ceil(room);
        let severity = |f: &Flow| match bar_color(p, f) {
            c if c == p.bars[3] => 3,
            c if c == p.bars[2] => 2,
            c if c == p.bars[1] => 1,
            _ => 0,
        };
        let pointer = r.hover_pos();
        let now = OffsetDateTime::now_utc();
        let mut hovered: Option<Vec<Arc<Flow>>> = None;
        for ((section, slot), list) in &mut columns {
            // Trouble sits on top, where it is seen.
            list.sort_by_key(|f| severity(f));
            let x = rect.left() + sections[*section].x0 + *slot as f32 * PITCH.x;
            let over = pointer.is_some_and(|at| (x - 1.0..x + PITCH.x - 1.0).contains(&at.x) && at.y < base + 2.0);
            if over {
                painter.rect_filled(Rect::from_x_y_ranges(x - 1.0..=x + DASH.x + 1.0, rect.top()..=base + 1.0), 3, p.hover);
                hovered = Some(list.iter().map(|f| (*f).clone()).collect());
            }
            for (row, part) in list.chunks(each).enumerate() {
                // The worst of what this dash stands for.
                let f = part[part.len() - 1];
                let y = base - (row + 1) as f32 * PITCH.y + (PITCH.y - DASH.y);
                let mut dash = Rect::from_min_size(pos2(x, y), DASH);
                // New ones drop in.
                let age = (now - f.started).as_seconds_f32();
                if animated(ui) && (0.0..0.25).contains(&age) {
                    dash = dash.translate(vec2(0.0, -10.0 * (1.0 - age / 0.25).powi(2)));
                    ui.ctx().request_repaint();
                }
                let outside = range.is_some_and(|(a, b)| secs(f.started) > b || secs(f.started) < a);
                painter.rect_filled(dash, 2.5, bar_color(p, f).gamma_multiply(if outside { 0.3 } else { 1.0 } * self.host_part(f)));
                if part.iter().any(|f| self.selected == Some(f.id)) {
                    painter.rect_stroke(dash.expand(1.0), 3, Stroke::new(1.5, p.ink), StrokeKind::Outside);
                }
            }
        }

        // Where this window sits in everything that was captured.
        let scrollable = start > 0 || end < len;
        if scrollable {
            let track = |i: usize| egui::lerp(rect.x_range(), i as f32 / len as f32);
            let thumb = Rect::from_x_y_ranges(track(start)..=track(end).max(track(start) + 16.0), rect.bottom() - 1.0..=rect.bottom() + 1.0);
            painter.rect_filled(thumb, 1, p.muted);
        }

        let time_at = |x: f32| origin + time::Duration::seconds_f64(t_at(&sections, scale, x - rect.left()));
        let anchor = ui.scope_id().with("range");
        let mut range_change = None;
        if r.drag_started()
            && let Some(pos) = ui.input(|i| i.pointer.press_origin())
        {
            ui.data_mut(|d| d.insert_temp(anchor, pos.x));
        }
        let mut open = None;
        if r.dragged()
            && let (Some(x0), Some(pos)) = (ui.data(|d| d.get_temp::<f32>(anchor)), r.interact_pointer_pos())
        {
            // Whole columns, so what is marked is what is listed.
            let column = |x: f32| ((x - rect.left()) / PITCH.x).floor() * PITCH.x + rect.left();
            let (a, b) = (column(x0.min(pos.x)), column(x0.max(pos.x)) + PITCH.x);
            if (x0 - pos.x).abs() > 3.0 {
                range_change = Some(Some((time_at(a), time_at(b))));
            }
        } else if r.clicked() {
            match &hovered {
                Some(list) => open = list.last().map(|f| f.id),
                None => range_change = Some(None),
            }
        }
        match hovered {
            Some(list) => {
                r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| {
                    let bad = list.iter().filter(|f| f.is_error()).count();
                    let total = count(list.len(), "request");
                    semibold_label(ui, &if bad > 0 { format!("{total}, {}", tr!("{} failed", bad)) } else { total });
                    for f in list.iter().rev().take(6) {
                        let status = f.status.map_or(tl("Failed").to_owned(), |s| s.to_string());
                        ui.horizontal(|ui| {
                            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                            ui.painter().rect_filled(Rect::from_center_size(dot.center(), vec2(10.0, 4.0)), 2, bar_color(p, f));
                            ui.label(format!("{status}  {} {}", f.method, f.path));
                        });
                    }
                    if list.len() > 6 {
                        muted(ui, tr!("and {} more", list.len() - 6));
                    }
                    muted(ui, tl("Click to open. Drag to pick a period."));
                });
            }
            None => {
                let hint = match (range.is_some(), scrollable) {
                    (true, _) => tl("Click to show all requests again"),
                    (_, true) => tl("Drag to pick a period. Scroll to see earlier requests"),
                    _ => tl("Drag to pick a period"),
                };
                r.on_hover_cursor(egui::CursorIcon::Crosshair).on_hover_text_at_pointer(hint);
            }
        }
        if end < len {
            let spot = Rect::from_min_size(rect.right_top() + vec2(-72.0, 0.0), vec2(72.0, 22.0));
            if ui.put(spot, egui::Button::new(RichText::new(tr!("Latest {}", icon::CARET_DOUBLE_RIGHT)).size(11.5))).clicked() {
                self.timeline_end = None;
            }
        }
        if let Some(range) = range_change {
            self.filter.range = range;
            self.dirty = true;
        }
        if let Some(id) = open {
            self.select(Some(id));
            self.scroll_to_selected = true;
        }
    }
}

pub fn bar_color(p: &super::theme::Palette, f: &Flow) -> Color32 {
    match (&f.state, f.status) {
        _ if !f.broken.is_empty() => p.bars[3],
        (FlowState::Failed(_), _) | (_, Some(500..)) => p.bars[3],
        (_, Some(400..500)) => p.bars[2],
        (FlowState::Tunnel(_), _) => p.muted.gamma_multiply(0.55),
        _ if !f.is_ws && !matches!(f.method.as_str(), "GET" | "HEAD" | "OPTIONS") => p.bars[1],
        _ => p.bars[0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &[Section]) -> Vec<Kind> {
        s.iter().map(|s| s.kind).collect()
    }

    #[test]
    fn folds_quiet_periods_and_fills_the_width() {
        // A burst, one request 28 s later, another burst with an open tunnel.
        let spans = [(0.0, Some(0.4)), (0.1, Some(1.5)), (28.0, Some(28.1)), (53.0, None), (53.2, Some(55.0))];
        let (s, scale) = layout(&spans, 800.0);
        assert_eq!(kinds(&s), [Kind::Busy, Kind::Idle, Kind::Busy, Kind::Idle, Kind::Busy]);
        assert!((s[4].x1 - 800.0).abs() < 0.5, "{s:?}");
        assert_eq!(s[2].x1 - s[2].x0, BUSY_WIDTH);
        for t in [0.0, 0.7, 1.5, 10.0, 28.05, 53.0, 54.9] {
            assert!((t_at(&s, scale, x_at(&s, scale, t)) - t).abs() < 0.02, "{t}");
        }
    }

    #[test]
    fn slow_requests_and_long_sessions() {
        let (s, _) = layout(&[(0.0, Some(30.0)), (0.2, Some(0.4))], 600.0);
        assert_eq!(kinds(&s), [Kind::Busy, Kind::Waiting, Kind::Busy]);
        let many: Vec<Span> = (0..50).map(|i| (i as f64 * 10.0, Some(i as f64 * 10.0 + 0.1))).collect();
        let (s, _) = layout(&many, 500.0);
        assert!(s.last().unwrap().x1 <= 500.0);
        assert_eq!(s.last().unwrap().t1, 490.1);
        let (s, scale) = layout(&[(5.0, Some(5.0))], 500.0);
        assert_eq!((s.len(), x_at(&s, scale, 5.0)), (1, 0.0));
        assert!(layout(&[], 500.0).0.is_empty());
    }
}
