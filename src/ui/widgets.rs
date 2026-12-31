//! Small building blocks shared by all views.

use crate::i18n::tl;
use super::theme::{Palette, palette, semibold};
use egui::{Color32, Response, RichText, Role, Sense, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, vec2};
use egui_phosphor::regular as icon;

/// Borderless icon button with a tooltip that doubles as its accessible name.
pub fn icon_button(ui: &mut Ui, icon: &str, hint: &str) -> Response {
    icon_toggle(ui, icon, hint, false)
}

pub fn icon_toggle(ui: &mut Ui, icon: &str, hint: &str, on: bool) -> Response {
    let p = palette(ui);
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), hint));
    let hover = ui.ctx().animate_bool_responsive(r.id, r.hovered() && ui.is_enabled());
    let fill = if on { p.selected } else { p.hover.gamma_multiply(hover) };
    let press = if r.is_pointer_button_down_on() { 1.5 } else { 0.0 };
    ui.painter().rect_filled(rect.shrink(press), 7, fill);
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 5, Stroke::new(1.5, p.accent), StrokeKind::Inside);
    }
    let color = if !ui.is_enabled() {
        p.line
    } else if on {
        p.accent
    } else {
        p.ink
    };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(17.0), color);
    r.on_hover_text(hint)
}

pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let p = palette(ui);
    ui.add(egui::Button::new(RichText::new(text).color(p.on_accent).font(semibold(13.5))).fill(p.accent).stroke(Stroke::NONE))
}

/// On/off switch.
pub fn switch(ui: &mut Ui, on: bool, name: &str) -> Response {
    let p = palette(ui);
    let size = vec2(32.0, 18.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let radius = size.y / 2.0;
    r.widget_info(|| WidgetInfo::selected(Role::Switch, ui.is_enabled(), on, name));
    let t = ui.ctx().animate_bool_with_time_and_easing(r.id, on, ui.style().animation_time * 1.5, egui::emath::easing::cubic_out);
    let track = p.edge.lerp_to_gamma(p.accent, t);
    let track = if r.hovered() { track.lerp_to_gamma(p.muted, 0.25) } else { track };
    ui.painter().rect_filled(rect, radius, track);
    if r.has_focus() {
        ui.painter().rect_stroke(rect.expand(2.0), 11, Stroke::new(1.5, p.accent), StrokeKind::Inside);
    }
    let x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
    let knob = p.ground.lerp_to_gamma(p.on_accent, t);
    // Stretches while it moves.
    let half = vec2(radius - 3.0 + 3.0 * (t * std::f32::consts::PI).sin(), radius - 3.0);
    ui.painter().rect_filled(egui::Rect::from_center_size(egui::pos2(x, rect.center().y), half * 2.0), radius - 3.0, knob);
    r
}

/// Checkbox with an outline that stays visible on every background.
pub fn check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let color = palette(ui).muted;
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.bg_stroke.color = color;
        ui.checkbox(on, text)
    })
    .inner
}

pub fn animated(ui: &Ui) -> bool {
    ui.style().animation_time > 0.0
}

/// Row of tabs. The underline slides to the selected one. Returns the tab that was clicked.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, id: &str, selected: T, items: &[(T, String)]) -> Option<T> {
    let p = palette(ui);
    let mut clicked = None;
    let mut line = None;
    let left = ui.cursor().left();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (value, text) in items {
            let on = *value == selected;
            let font = if on { semibold(13.5) } else { egui::FontId::proportional(13.5) };
            // Measured in bold, so tabs keep their place when the selection moves.
            let width = ui.painter().layout_no_wrap(text.clone(), semibold(13.5), p.ink).size().x + 20.0;
            let (rect, r) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Tab, ui.is_enabled(), on, text));
            let hover = ui.ctx().animate_bool_responsive(r.id.with("hover"), r.hovered() && !on);
            ui.painter().rect_filled(rect.shrink2(vec2(2.0, 5.0)), 6, p.hover.gamma_multiply(hover));
            if r.has_focus() {
                ui.painter().rect_stroke(rect.shrink(3.0), 6, Stroke::new(1.5, p.accent), StrokeKind::Inside);
            }
            let color = if on { p.ink } else { p.muted.lerp_to_gamma(p.ink, hover) };
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, font, color);
            if on {
                line = Some(rect);
            }
            if r.clicked() {
                clicked = Some(*value);
            }
        }
    });
    if let Some(rect) = line {
        // Animated relative to the row, so resizing the panel does not drag it behind.
        let id = ui.scope_id().with(id);
        let time = ui.style().animation_time;
        let x = left + ui.ctx().animate_value_with_time(id.with("x"), rect.left() + 10.0 - left, time);
        let w = ui.ctx().animate_value_with_time(id.with("w"), rect.width() - 20.0, time);
        let bar = egui::Rect::from_min_size(egui::pos2(x, rect.bottom() - 3.0), vec2(w, 3.0));
        ui.painter().rect_filled(bar, 1.5, p.accent);
    }
    clicked
}

/// Row of mutually exclusive choices. The marker slides to the chosen one.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui);
    let mut changed = false;
    egui::Frame::new().fill(p.hover).corner_radius(8).inner_margin(3).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let slot = ui.painter().add(egui::Shape::Noop);
        ui.horizontal(|ui| {
            let left = ui.cursor().left();
            let mut first = None;
            for (v, label) in options {
                let on = *value == *v;
                let galley = ui.painter().layout_no_wrap((*label).to_owned(), egui::FontId::proportional(12.5), p.ink);
                let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 20.0, 23.0), Sense::click());
                // Two of these in one place must not share a marker.
                let id = first.get_or_insert(r.id).with("marker");
                r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, *label));
                if on {
                    let time = ui.style().animation_time;
                    let x = left + ui.ctx().animate_value_with_time(id.with("x"), rect.left() - left, time);
                    let w = ui.ctx().animate_value_with_time(id.with("w"), rect.width(), time);
                    let pill = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height()));
                    ui.painter().set(slot, egui::epaint::RectShape::new(pill, 6, p.raised, Stroke::new(1.0, p.edge), StrokeKind::Inside));
                }
                if r.has_focus() {
                    ui.painter().rect_stroke(rect, 6, Stroke::new(1.5, p.accent), StrokeKind::Inside);
                }
                let t = ui.ctx().animate_bool_responsive(r.id.with("ink"), on || r.hovered());
                let color = p.muted.lerp_to_gamma(p.ink, t);
                ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, color);
                if r.clicked() && !on {
                    *value = *v;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Colored label, used for methods, status codes and protocol facts.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), semibold(11.5), color);
    let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 20.0), Sense::hover());
    ui.painter().rect_filled(rect, 6, color.gamma_multiply(if ui.visuals().dark_mode { 0.18 } else { 0.12 }));
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    r
}

/// Status in a list: silent when all went well, loud when the server failed.
pub fn status_text(ui: &mut Ui, status: u16) {
    let p = palette(ui);
    let text = status.to_string();
    if status >= 500 {
        let galley = ui.painter().layout_no_wrap(text, semibold(12.0), p.ground);
        let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 12.0, 19.0), Sense::hover());
        ui.painter().rect_filled(rect, 5, p.error);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, p.ground);
        return;
    }
    let (font, color) = if status >= 400 { (semibold(13.0), p.warn) } else { (egui::FontId::proportional(13.0), p.muted) };
    ui.add(egui::Label::new(RichText::new(text).font(font).color(color)).selectable(false));
}

/// Copy button that turns into a check mark for a moment.
pub fn copy_button(ui: &mut Ui, id: egui::Id, hint: &str, text: impl FnOnce() -> String) {
    let p = palette(ui);
    let now = ui.input(|i| i.time);
    let done = ui.data(|d| d.get_temp::<f64>(id)).is_some_and(|t| now - t < 1.2);
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, hint));
    let hover = ui.ctx().animate_bool_responsive(r.id, r.hovered() || r.has_focus());
    ui.painter().rect_filled(rect, 6, p.hover.gamma_multiply(hover));
    let pop = ui.ctx().animate_bool_responsive(id.with("pop"), done);
    let (glyph, color) = if done { (icon::CHECK, p.green) } else { (icon::COPY, p.muted.lerp_to_gamma(p.ink, hover)) };
    let size = 14.0 + 3.0 * (pop * std::f32::consts::PI).sin().abs();
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(size), color);
    if r.clicked() {
        copy(ui, text());
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(1250));
    }
    r.on_hover_text(if done { tl("Copied") } else { hint });
}

/// Text field with a button that clears it.
pub fn clearable(ui: &mut Ui, id: &str, text: &mut String, hint: String, width: f32) -> Response {
    let p = palette(ui);
    let right = if text.is_empty() { 9 } else { 28 };
    let margin = egui::Margin { left: 9, right, top: 6, bottom: 6 };
    let mut r = ui.add(egui::TextEdit::singleline(text).id_salt(id).hint_text(hint).margin(margin).desired_width(width));
    if !text.is_empty() {
        let spot = egui::Rect::from_center_size(egui::pos2(r.rect.right() - 15.0, r.rect.center().y), Vec2::splat(20.0));
        let x = ui.interact(spot, r.id.with("clear"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        x.widget_info(|| WidgetInfo::labeled(Role::Button, true, tl("Clear")));
        let t = ui.ctx().animate_bool_responsive(x.id, x.hovered());
        ui.painter().circle_filled(spot.center(), 8.0, p.hover.lerp_to_gamma(p.line, t));
        ui.painter().text(spot.center(), egui::Align2::CENTER_CENTER, icon::X, egui::FontId::proportional(10.0), p.muted.lerp_to_gamma(p.ink, t));
        if x.clicked() {
            text.clear();
            r.request_focus();
            r.mark_changed();
        }
    }
    r
}

/// Fades and nudges content in when what it shows changes.
#[derive(Default)]
pub struct Entrance {
    key: Option<u64>,
    since: f64,
}

impl Entrance {
    pub fn show<R>(&mut self, ui: &mut Ui, key: impl std::hash::Hash, add: impl FnOnce(&mut Ui) -> R) -> R {
        use std::hash::{DefaultHasher, Hasher};
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        let key = h.finish();
        let now = ui.input(|i| i.time);
        if self.key != Some(key) {
            self.since = if self.key.is_some() && animated(ui) { now } else { now - 1.0 };
            self.key = Some(key);
        }
        let t = ((now - self.since) / 0.16).clamp(0.0, 1.0) as f32;
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        let eased = egui::emath::easing::cubic_out(t);
        let mut rect = ui.available_rect_before_wrap();
        rect.min.y += (1.0 - eased) * 7.0;
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            ui.set_opacity(0.15 + 0.85 * eased);
            add(ui)
        })
        .inner
    }
}

/// The app icon, drawn as shapes so it stays sharp. `grow` from 0 to 1 draws the bars in.
pub fn brand_mark(ui: &Ui, rect: egui::Rect, grow: f32) {
    use super::theme::{DARK, NAVY};
    let s = rect.width();
    ui.painter().rect(rect, s * 0.22, NAVY, Stroke::new((s * 0.012).max(1.0), DARK.line), StrokeKind::Inside);
    let (x0, w) = (rect.left() + s * 0.146, s * 0.708);
    for (i, (lane, a, b, color)) in [
        (0, 0.0, 0.46, DARK.accent),
        (0, 0.58, 1.0, DARK.accent),
        (1, 0.2, 0.72, DARK.accent),
        (1, 0.84, 1.0, DARK.accent),
        (2, 0.0, 0.34, DARK.violet),
        (2, 0.46, 0.68, DARK.warn),
        (3, 0.1, 0.56, DARK.accent),
        (3, 0.68, 0.92, DARK.error),
    ]
    .into_iter()
    .enumerate()
    {
        // Bars start one after another, like requests on the timeline.
        let t = egui::emath::easing::cubic_out((grow * 2.0 - i as f32 * 0.13).clamp(0.0, 1.0));
        let y = rect.top() + s * (0.197 + lane as f32 * 0.1626);
        let bar = egui::Rect::from_min_max(egui::pos2(x0 + a * w, y), egui::pos2(x0 + (a + (b - a) * t) * w, y + s * 0.102));
        if t > 0.0 {
            ui.painter().rect_filled(bar, s * 0.027, color);
        }
    }
}

/// Chevron that turns when something opens.
pub fn chevron(painter: &egui::Painter, center: egui::Pos2, open: f32, color: Color32) {
    let rot = egui::emath::Rot2::from_angle(open * std::f32::consts::FRAC_PI_2);
    let at = |x: f32, y: f32| center + rot * vec2(x, y);
    painter.line(vec![at(-1.8, -3.6), at(1.8, 0.0), at(-1.8, 3.6)], Stroke::new(1.5, color));
}

pub fn method_color(p: &Palette, method: &str) -> Color32 {
    match method {
        "GET" | "HEAD" | "OPTIONS" | "CONNECT" => p.muted,
        // Everything else can change data on the server.
        _ => p.violet,
    }
}

pub fn status_color(p: &Palette, status: u16) -> Color32 {
    match status {
        500.. => p.error,
        400..500 => p.warn,
        100..200 | 300..400 => p.muted,
        _ => p.green,
    }
}

/// Title of a group of settings or details.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    title(ui, text);
}

/// Same look as [`section`] without space above, for use inside a row.
pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(13.5)));
}

pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let c = palette(ui).muted;
    ui.label(RichText::new(text).color(c))
}

pub fn copy(ui: &Ui, text: impl Into<String>) {
    ui.ctx().copy_text(text.into());
}

/// Name and value pairs, one per line, each with its own copy button.
pub fn pairs(ui: &mut Ui, id: &str, rows: &[(String, String)]) {
    let p = palette(ui);
    let key_width = (ui.available_width() * 0.32).clamp(110.0, 230.0);
    ui.spacing_mut().item_spacing.y = 0.0;
    for (i, (k, v)) in rows.iter().enumerate() {
        ui.push_id((id, i), |ui| {
            let background = ui.painter().add(egui::Shape::Noop);
            let full = ui.max_rect().x_range();
            let r = ui
                .horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.add_space(4.0);
                    ui.allocate_ui_with_layout(vec2(key_width, 26.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(key_width);
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(k).color(p.key).monospace()).wrap());
                        ui.add_space(4.0);
                    });
                    let width = (ui.available_width() - 34.0).max(60.0);
                    ui.allocate_ui_with_layout(vec2(width, 26.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(width);
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(v).monospace()).wrap().selectable(true));
                        ui.add_space(4.0);
                    });
                    ui.add_space(-6.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        copy_button(ui, egui::Id::unique(("copy", id, i, k)), tl("Copy value"), || v.clone());
                    });
                })
                .response;
            let row = egui::Rect::from_x_y_ranges(full, r.rect.y_range());
            let hover = ui.ctx().animate_bool_responsive(r.id.with("row"), ui.rect_contains_pointer(row));
            ui.painter().set(background, egui::epaint::RectShape::filled(row, 6, p.hover.gamma_multiply(hover * 0.8)));
            r.interact(Sense::click()).context_menu(|ui| {
                if ui.button(tl("Copy value")).clicked() {
                    copy(ui, v.clone());
                }
                if ui.button(tl("Copy name and value")).clicked() {
                    copy(ui, format!("{k}: {v}"));
                }
            });
        });
    }
    ui.add_space(4.0);
}

/// Left-aligned label that always takes `width`, so what follows lines up.
pub fn fixed_label(ui: &mut Ui, width: f32, text: impl Into<egui::WidgetText>) {
    let height = ui.spacing().interact_size.y.min(18.0);
    ui.allocate_ui_with_layout(vec2(width, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(width);
        ui.add(egui::Label::new(text).truncate());
    });
}

/// Message with an icon, for empty and problem states.
pub fn blank(ui: &mut Ui, icon: &str, title: &str, detail: &str) {
    let p = palette(ui);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.25).min(120.0));
        ui.label(RichText::new(icon).size(30.0).color(p.muted));
        ui.label(RichText::new(title).font(semibold(14.5)));
        ui.scope(|ui| {
            ui.set_max_width(380.0);
            muted(ui, detail);
        });
    });
}

pub fn semibold_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(semibold(13.0)));
}
