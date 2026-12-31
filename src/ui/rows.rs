//! Virtual list whose rows can fold: hidden rows slide in and out instead of jumping.

use egui::{Rect, ScrollArea, Ui, UiBuilder, pos2, vec2};

const SECONDS: f64 = 0.18;

/// A block of rows that is opening or closing.
pub struct Fold {
    pub at: usize,
    pub len: usize,
    since: f64,
    pub opening: bool,
}

impl Fold {
    pub fn new(ui: &Ui, at: usize, len: usize, opening: bool) -> Option<Self> {
        (len > 0 && super::widgets::animated(ui)).then(|| Self { at, len, since: ui.input(|i| i.time), opening })
    }
    fn progress(&self, now: f64) -> f32 {
        let t = ((now - self.since) / SECONDS).clamp(0.0, 1.0) as f32;
        let eased = egui::emath::easing::cubic_out(t);
        if self.opening { eased } else { 1.0 - eased }
    }
    pub fn finished(&self, ui: &Ui) -> bool {
        ui.input(|i| i.time) - self.since >= SECONDS
    }
}

/// Draws only the rows on screen. `width` makes the content scroll sideways when it is wider.
pub fn show(
    ui: &mut Ui,
    area: ScrollArea,
    height: f32,
    total: usize,
    width: f32,
    fold: Option<&Fold>,
    mut draw: impl FnMut(&mut Ui, usize, Rect),
) {
    let now = ui.input(|i| i.time);
    area.show_viewport(ui, |ui, view| {
        let (at, len) = fold.map_or((total, 0), |f| (f.at.min(total), f.len.min(total - f.at.min(total))));
        let full = len as f32 * height;
        // Rows past the bottom of the view cannot be seen, so there is no need to animate them.
        let block = fold.map_or(0.0, |f| full.min(view.height()) * f.progress(now));
        if fold.is_some() {
            ui.ctx().request_repaint();
        }
        let width = width.max(ui.available_width());
        ui.set_min_size(vec2(width, (total - len) as f32 * height + block));
        let origin = ui.min_rect().min;
        let top = at as f32 * height;
        for (salt, rows, y, clip_height) in [
            (0, 0..at, 0.0, top),
            (1, at..at + len, top, block),
            (2, at + len..total, top + block, f32::MAX / 4.0),
        ] {
            let first = rows.start + ((view.top() - y) / height).floor().max(0.0) as usize;
            let bottom = view.bottom().min(y + clip_height);
            if first >= rows.end || y >= view.bottom() || bottom <= view.top() {
                continue;
            }
            let last = rows.end.min(rows.start + ((bottom - y) / height).ceil().max(0.0) as usize);
            let clip = Rect::from_min_max(pos2(f32::MIN / 4.0, origin.y + y), pos2(f32::MAX / 4.0, origin.y + bottom));
            let mut part = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(ui.min_rect()));
            part.set_clip_rect(ui.clip_rect().intersect(clip));
            if salt == 1 {
                part.set_opacity((block / full.min(view.height()).max(1.0)).powf(0.6));
            }
            for row in first..last {
                let r = Rect::from_min_size(origin + vec2(0.0, y + (row - rows.start) as f32 * height), vec2(width, height));
                draw(&mut part, row, r);
            }
        }
    });
}
