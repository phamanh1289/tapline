//! Viewer for one request or response body: object tree, table, text, image or hex.

use crate::i18n::{of, tl, tr};
use super::rows::{self, Fold};
use super::json_tree::{Node, Table, Tree, append_marked, is_link};
use super::theme::{MONO, Palette, mono, palette, semibold};
use super::widgets::{Entrance, blank, chevron, clearable, copy_button, fixed_label, icon_button, pairs, segmented};
use crate::body::{Part, decode, human_size, looks_like_text, parse_multipart, parse_pairs, sniff};
use crate::model::*;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, RichText, Sense, TextureHandle, Ui, vec2};
use egui_extras::{Column, TableBuilder};
use egui_phosphor::regular as icon;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, channel};

/// Bodies above this size are parsed off the UI thread.
const BACKGROUND_FROM: usize = 256 * 1024;
const MAX_LINE: usize = 5000;
const MAX_COLUMNS: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Object,
    Table,
    Fields,
    Image,
    Text,
    Raw,
    Hex,
}

#[derive(Clone, Debug, PartialEq)]
struct CacheKey {
    flow: FlowId,
    response: bool,
    len: usize,
    done: bool,
}

/// Everything derived from the bytes once, then reused every frame.
struct Prepared {
    data: Vec<u8>,
    note: Option<String>,
    kind: ContentKind,
    tree: Option<Tree>,
    tables: Vec<Table>,
    is_text: bool,
    /// Built when first shown: most bodies are only ever read in one view.
    text: OnceCell<Lines>,
    raw: OnceCell<Lines>,
    /// Columns the raw text was wrapped to.
    raw_columns: usize,
    fields: Vec<(String, String)>,
    parts: Vec<Part>,
    image: Option<Result<egui::ColorImage, String>>,
}

struct Lines {
    text: String,
    spans: Vec<(usize, usize)>,
    /// Line number, or 0 for the continuation of a wrapped line.
    numbers: Vec<u32>,
    longest: usize,
    json: bool,
}

/// Which blocks of a text are closed.
#[derive(Default)]
struct CodeState {
    ready: bool,
    /// First line of a block to its last.
    blocks: HashMap<u32, u32>,
    closed: HashSet<u32>,
    visible: Vec<u32>,
    fold: Option<Fold>,
}

impl CodeState {
    fn prepare(&mut self, lines: &Lines) {
        if !self.ready {
            self.ready = true;
            self.blocks = if lines.json { lines.blocks() } else { HashMap::new() };
            self.layout(lines.spans.len());
        }
    }

    fn layout(&mut self, total: usize) {
        self.fold = None;
        self.visible.clear();
        let mut i = 0u32;
        while (i as usize) < total {
            self.visible.push(i);
            i = if self.closed.contains(&i) { self.blocks.get(&i).map_or(i, |e| *e) + 1 } else { i + 1 };
        }
    }

    fn set_all(&mut self, open: bool, total: usize) {
        self.closed.clear();
        if !open {
            self.closed.extend(self.blocks.keys().filter(|l| **l > 0));
        }
        self.layout(total);
    }

    fn toggle(&mut self, ui: &Ui, line: u32, total: usize) {
        let Some(&end) = self.blocks.get(&line) else { return };
        if self.fold.is_some() {
            self.layout(total);
        }
        let opening = self.closed.remove(&line);
        if opening {
            self.layout(total);
        }
        let Ok(row) = self.visible.binary_search(&line) else { return };
        let count = self.visible[row + 1..].iter().take_while(|l| **l <= end).count();
        let fold = Fold::new(ui, row + 1, count, opening);
        if !opening {
            self.closed.insert(line);
            if fold.is_none() {
                return self.layout(total);
            }
        }
        self.fold = fold;
    }
}

#[derive(Default)]
pub struct BodyView {
    key: Option<CacheKey>,
    ready: Option<Prepared>,
    pending: Option<Receiver<Prepared>>,
    texture: Option<TextureHandle>,
    mode: Mode,
    table: usize,
    cell: Option<(usize, usize)>,
    query: String,
    searched: (String, Mode),
    line_hits: Vec<usize>,
    line_hit: usize,
    scroll_to_line: Option<usize>,
    code: CodeState,
    entrance: Entrance,
    pub focus_search: bool,
    /// Path and current value the user wants to change in future responses.
    pub change: Option<(String, String)>,
    response: bool,
}

impl BodyView {
    fn load(&mut self, ctx: &egui::Context, flow: &Flow, response: bool) {
        let (body, headers) =
            if response { (&flow.res_body, &flow.res_headers) } else { (&flow.req_body, &flow.req_headers) };
        let done = !matches!(flow.state, FlowState::Streaming | FlowState::Pending);
        let key = CacheKey { flow: flow.id, response, len: body.raw.len(), done };
        if self.key.as_ref() != Some(&key) {
            let same_flow = self.key.as_ref().is_some_and(|k| (k.flow, k.response) == (key.flow, key.response));
            self.key = Some(key);
            self.texture = None;
            self.cell = None;
            self.table = 0;
            self.searched = Default::default();
            self.code = CodeState::default();
            let (body, headers) = (body.clone(), headers.clone());
            if body.raw.len() < BACKGROUND_FROM {
                self.accept(prepare(&body, &headers), same_flow);
            } else {
                self.ready = None;
                let (tx, rx) = channel();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(prepare(&body, &headers));
                    ctx.request_repaint();
                });
                self.pending = Some(rx);
            }
        }
        if let Some(done) = self.pending.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.accept(done, false);
        }
    }

    fn accept(&mut self, p: Prepared, keep_mode: bool) {
        let modes = p.modes();
        if !(keep_mode && modes.iter().any(|(m, _)| *m == self.mode)) {
            // Remember "Table" or "Text" across requests when it still applies.
            let sticky = matches!(self.mode, Mode::Table | Mode::Text) && modes.iter().any(|(m, _)| *m == self.mode);
            if !sticky {
                self.mode = modes.first().map_or(Mode::Hex, |m| m.0);
            }
        }
        self.pending = None;
        self.ready = Some(p);
    }

    pub fn show(&mut self, ui: &mut Ui, flow: &Flow, response: bool) {
        let body = if response { &flow.res_body } else { &flow.req_body };
        if body.evicted {
            return blank(ui, icon::BROOM, tl("Body removed to free memory"), tl("Raise the memory limit in Settings, or pin requests you want to keep."));
        }
        if body.raw.is_empty() {
            let (title, detail) = match (&flow.state, response) {
                (FlowState::Failed(e), true) => (tl("No response"), crate::i18n::shown(e)),
                (FlowState::Pending, true) => (tl("Waiting for the response"), ""),
                (FlowState::Streaming, true) => (tl("Receiving"), ""),
                (FlowState::Tunnel(_), _) => (tl("Not decrypted"), tl("Only the host is known for this connection.")),
                (_, true) => (tl("Empty response"), tl("The server sent no body.")),
                (_, false) => (tl("No body"), tl("This request was sent without a body.")),
            };
            return blank(ui, icon::TRAY, title, detail);
        }
        self.response = response && flow.method != "CONNECT" && !flow.is_ws;
        self.load(ui.ctx(), flow, response);
        let Some(mut ready) = self.ready.take() else {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        };
        self.toolbar(ui, &mut ready, body);
        ui.add_space(2.0);
        let key = (self.key.as_ref().map(|k| (k.flow, k.response)), self.mode as u8, self.table);
        let mut entrance = std::mem::take(&mut self.entrance);
        entrance.show(ui, key, |ui| self.content(ui, &mut ready));
        self.entrance = entrance;
        self.ready = Some(ready);
    }

    fn toolbar(&mut self, ui: &mut Ui, ready: &mut Prepared, body: &Body) {
        let p = palette(ui);
        // In a narrow panel the search gets a line of its own.
        let narrow = ui.available_width() < 470.0;
        ui.horizontal(|ui| {
            if segmented(ui, &mut self.mode, &ready.modes()) {
                self.code = CodeState::default();
            }
            let folds = !self.code.blocks.is_empty() && matches!(self.mode, Mode::Text | Mode::Raw);
            if self.mode == Mode::Object || folds {
                let open = icon_button(ui, icon::ARROWS_OUT_LINE_VERTICAL, tl("Expand all")).clicked();
                let close = icon_button(ui, icon::ARROWS_IN_LINE_VERTICAL, tl("Collapse all")).clicked();
                if open || close {
                    let total = if self.mode == Mode::Raw { ready.raw() } else { ready.text() }.spans.len();
                    match (&mut ready.tree, self.mode) {
                        (Some(t), Mode::Object) => t.set_all(open),
                        _ => self.code.set_all(open, total),
                    }
                }
            }
            if self.mode == Mode::Table && ready.tables.len() > 1 {
                egui::ComboBox::from_id_salt("grid").width(120.0).selected_text(table_label(&ready.tables[self.table])).show_ui(ui, |ui| {
                    for (i, g) in ready.tables.iter().enumerate() {
                        ui.selectable_value(&mut self.table, i, table_label(g));
                    }
                });
            }
            if !narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.copy_and_search(ui, ready, 190.0));
            }
        });
        if narrow {
            let row = vec2(ui.available_width(), 30.0);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| self.copy_and_search(ui, ready, f32::INFINITY));
        }
        let mut notes = vec![];
        if body.truncated {
            notes.push(tr!("Showing the first {} of {}. Change the limit in Settings.", human_size(body.raw.len() as u64), human_size(body.wire_len)));
        }
        notes.extend(ready.note.clone());
        for n in notes {
            ui.label(RichText::new(format!("{}  {n}", icon::WARNING)).color(p.warn));
        }
    }

    fn copy_and_search(&mut self, ui: &mut Ui, ready: &mut Prepared, most: f32) {
        copy_button(ui, egui::Id::unique("copy-body"), tl("Copy body"), || ready.text().text.clone());
        if matches!(self.mode, Mode::Object | Mode::Text | Mode::Raw) {
            self.search_box(ui, ready, most);
        }
    }

    fn search_box(&mut self, ui: &mut Ui, ready: &mut Prepared, most: f32) {
        let p = palette(ui);
        let (count, at) = match (self.mode, &ready.tree) {
            (Mode::Object, Some(t)) => (t.hits.len(), t.hit),
            _ => (self.line_hits.len(), self.line_hit),
        };
        let mut step = 0;
        if !self.query.is_empty() {
            if icon_button(ui, icon::CARET_DOWN, tl("Next match")).clicked() {
                step = 1;
            }
            if icon_button(ui, icon::CARET_UP, tl("Previous match")).clicked() {
                step = -1;
            }
            let label = if count == 0 { tl("No match").into() } else { of(at + 1, count) };
            ui.label(RichText::new(label).small().color(p.muted));
        }
        let width = (ui.available_width() - 4.0).clamp(60.0, most);
        let r = clearable(ui, "find", &mut self.query, tr!("{}  Find in body", icon::MAGNIFYING_GLASS), width);
        if std::mem::take(&mut self.focus_search) {
            r.request_focus();
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
            r.request_focus();
        }
        let fresh = self.searched != (self.query.clone(), self.mode);
        self.searched = (self.query.clone(), self.mode);
        if self.mode == Mode::Object {
            if let Some(t) = &mut ready.tree {
                t.query.clone_from(&self.query);
                t.search();
                if step != 0 && !fresh {
                    t.next_hit(step);
                }
            }
            return;
        }
        let lines = if self.mode == Mode::Raw { ready.raw() } else { ready.text() };
        if fresh {
            // A match may sit inside a closed block.
            if !self.query.is_empty() && !self.code.closed.is_empty() {
                self.code.set_all(true, lines.spans.len());
            }
            let q = self.query.to_lowercase();
            self.line_hits = if q.is_empty() {
                vec![]
            } else {
                (0..lines.spans.len()).filter(|i| crate::filter::contains(lines.line(*i), &q)).collect()
            };
            self.line_hit = 0;
            self.scroll_to_line = self.line_hits.first().copied();
        } else if step != 0 && !self.line_hits.is_empty() {
            self.line_hit = (self.line_hit as isize + step).rem_euclid(self.line_hits.len() as isize) as usize;
            self.scroll_to_line = Some(self.line_hits[self.line_hit]);
        }
    }

    fn content(&mut self, ui: &mut Ui, ready: &mut Prepared) {
        match self.mode {
            Mode::Object => {
                if let Some(t) = &mut ready.tree {
                    if let Some(sel) = t.selected {
                        let (path, text) = (t.path(sel), t.text(sel));
                        value_panel(ui, &path, &text);
                    }
                    if let Some(i) = t.show(ui, self.response) {
                        self.change = Some((t.path(i), t.pretty(i)));
                    }
                }
            }
            Mode::Table => self.grid(ui, ready),
            Mode::Fields => {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    pairs(ui, "fields", &ready.fields);
                    for (i, part) in ready.parts.iter().enumerate() {
                        show_part(ui, i, part);
                    }
                });
            }
            Mode::Image => self.image(ui, ready),
            Mode::Text => self.lines(ui, ready.text()),
            Mode::Raw => {
                // Minified JSON is one endless line: wrap it to the panel without changing a character.
                let columns = (((ui.available_width() - 70.0) / 7.55) as usize / 5 * 5).max(20);
                if ready.raw_columns != columns {
                    ready.raw_columns = columns;
                    ready.raw.take();
                    self.code = CodeState::default();
                }
                self.lines(ui, ready.raw());
            }
            Mode::Hex => hex(ui, &ready.data),
        }
    }

    fn lines(&mut self, ui: &mut Ui, lines: &Lines) {
        const ROW: f32 = 20.0;
        let p = palette(ui);
        let q = self.query.to_lowercase();
        let total = lines.spans.len();
        self.code.prepare(lines);
        if self.code.fold.as_ref().is_some_and(|f| f.finished(ui)) {
            self.code.layout(total);
        }
        let mut area = egui::ScrollArea::both().id_salt("lines").auto_shrink(false);
        if let Some(l) = self.scroll_to_line.take() {
            area = area.vertical_scroll_offset((l as f32 * ROW - ui.available_height() * 0.4).max(0.0));
        }
        let gutter = total.to_string().len().max(2) as f32 * 7.6 + 26.0;
        let width = gutter + lines.longest.min(MAX_LINE) as f32 * 7.6 + 24.0;
        let code = &self.code;
        let hit = self.line_hits.get(self.line_hit);
        let mut toggled = None;
        rows::show(ui, area, ROW, code.visible.len(), width, code.fold.as_ref(), |ui, row, rect| {
            let i = code.visible[row] as usize;
            let y = rect.center().y;
            let r = ui.interact(rect, ui.scope_id().with(("line", i)), Sense::hover());
            let hover = ui.ctx().animate_bool_responsive(r.id, r.contains_pointer());
            ui.painter().rect_filled(rect, 4, p.hover.gamma_multiply(hover * 0.7));
            if lines.numbers[i] > 0 {
                let at = egui::pos2(rect.left() + gutter - 22.0, y);
                ui.painter().text(at, egui::Align2::RIGHT_CENTER, lines.numbers[i], mono(11.5), p.muted.gamma_multiply(0.75));
            }
            let closed = code.closed.contains(&(i as u32));
            if code.blocks.contains_key(&(i as u32)) {
                let spot = egui::Rect::from_center_size(egui::pos2(rect.left() + gutter - 11.0, y), vec2(18.0, ROW));
                let c = ui.interact(spot, r.id.with("fold"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let open = ui.ctx().animate_bool_responsive(c.id, !closed);
                chevron(ui.painter(), spot.center(), open, if c.hovered() { p.accent } else { p.muted });
                if c.clicked() {
                    toggled = Some(i as u32);
                }
            }
            let mark = if hit == Some(&i) { p.mark_current } else { p.mark };
            let mut job = LayoutJob::default();
            let line = cut(lines.line(i), MAX_LINE);
            if lines.json {
                highlight_json(&mut job, line, p);
                mark_matches(&mut job, &q, mark);
            } else {
                append_marked(&mut job, line, p.ink, &q, mark);
            }
            if closed && let Some(end) = code.blocks.get(&(i as u32)) {
                let last = lines.line(*end as usize).trim();
                job.append(&format!(" … {last}  {}", tr!("{} lines", *end as usize - i - 1)), 0.0, TextFormat::simple(mono(MONO), p.muted));
            }
            if line.len() < lines.line(i).len() {
                job.append(tl("  … line cut, use Copy to get all of it"), 0.0, TextFormat::simple(mono(MONO), p.warn));
            }
            job.wrap.max_width = f32::INFINITY;
            let text = egui::Rect::from_min_max(egui::pos2(rect.left() + gutter, rect.top()), rect.max);
            let mut cell = ui.new_child(egui::UiBuilder::new().id_salt(("text", i)).max_rect(text).layout(egui::Layout::left_to_right(egui::Align::Center)));
            cell.add(egui::Label::new(job).extend().selectable(true));
        });
        if let Some(line) = toggled {
            self.code.toggle(ui, line, total);
        }
    }

    fn grid(&mut self, ui: &mut Ui, ready: &Prepared) {
        let (Some(g), Some(tree)) = (ready.tables.get(self.table).or(ready.tables.first()), &ready.tree) else { return };
        let p = palette(ui);
        if let Some((r, c)) = self.cell
            && let Some(i) = g.rows.get(r).zip(g.columns.get(c)).and_then(|(row, name)| tree.member(*row, name))
        {
            value_panel(ui, &tree.path(i), &tree.text(i));
        }
        egui::ScrollArea::horizontal().id_salt(("grid", self.table)).auto_shrink(false).show(ui, |ui| {
            let mut t = TableBuilder::new(ui)
                .id_salt(("grid", self.table, &self.key.as_ref().map(|k| k.flow)))
                .striped(true)
                .sense(Sense::click())
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .auto_shrink(false)
                .column(Column::initial(44.0));
            for c in 0..g.columns.len() {
                t = t.column(Column::initial(column_width(tree, g, c)).at_least(40.0).clip(true).resizable(true));
            }
            t.header(26.0, |mut h| {
                h.col(|ui| {
                    ui.label(RichText::new("#").color(p.muted));
                });
                for c in &g.columns {
                    h.col(|ui| {
                        ui.add(egui::Label::new(RichText::new(c.as_ref()).font(semibold(12.5))).truncate());
                    });
                }
            })
            .body(|body| {
                body.rows(24.0, g.rows.len(), |mut row| {
                    let r = row.index();
                    row.col(|ui| {
                        ui.label(RichText::new(r.to_string()).color(p.muted).monospace());
                    });
                    for (c, name) in g.columns.iter().enumerate() {
                        let (_, resp) = row.col(|ui| {
                            if self.cell == Some((r, c)) {
                                ui.painter().rect_filled(ui.max_rect().expand(2.0), 3, p.selected);
                            }
                            let node = tree.member(g.rows[r], name).map(|i| tree.node(i));
                            let (text, color) = node.map_or((String::new(), p.muted), |n| (cell_text(n), value_color(p, n)));
                            ui.add(egui::Label::new(RichText::new(text).monospace().color(color)).truncate().selectable(false));
                        });
                        if resp.clicked() {
                            self.cell = (self.cell != Some((r, c))).then_some((r, c));
                        }
                    }
                });
            });
        });
    }

    fn image(&mut self, ui: &mut Ui, ready: &mut Prepared) {
        let p = palette(ui);
        let img = match &ready.image {
            Some(Ok(img)) => img,
            Some(Err(e)) => return blank(ui, icon::IMAGE_BROKEN, tl("This image cannot be shown"), e),
            None => return,
        };
        let size = img.resolution();
        let tex = self.texture.get_or_insert_with(|| ui.ctx().load_texture("body", img.clone(), Default::default()));
        ui.label(RichText::new(tr!("{} × {} pixels", size[0], size[1])).color(p.muted));
        let room = ui.available_size() - vec2(0.0, 8.0);
        let (w, h) = (size[0] as f32, size[1] as f32);
        // Small icons are enlarged a little; nothing is scaled past the panel.
        let scale = (room.x / w).min(room.y / h).min(if w.max(h) < 64.0 { 3.0 } else { 1.0 });
        ui.centered_and_justified(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(w, h) * scale, Sense::hover());
            checkerboard(ui, rect, p);
            ui.put(rect, egui::Image::new((tex.id(), rect.size())));
        });
    }
}

/// Strip at the bottom with the full text of the selected value.
fn value_panel(ui: &mut Ui, path: &str, text: &str) {
    let p = palette(ui);
    egui::Panel::bottom("value").resizable(true).default_size(96.0).size_range(60.0..=320.0)
        .frame(egui::Frame::new().fill(p.panel).inner_margin(8).corner_radius(6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let shown = if path.is_empty() { tl("(root)") } else { path };
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    copy_button(ui, egui::Id::unique("copy-value"), tl("Copy value"), || text.to_owned());
                    if ui.link(tl("Copy path")).clicked() {
                        ui.ctx().copy_text(path.to_owned());
                    }
                    if is_link(text) && icon_button(ui, icon::ARROW_SQUARE_OUT, tl("Open link in browser")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(text));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(shown).monospace().color(p.key)).truncate());
                    });
                });
            });
            egui::ScrollArea::vertical().id_salt("value").auto_shrink(false).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(cut(text, 100_000)).monospace()).wrap().selectable(true));
            });
        });
}

fn show_part(ui: &mut Ui, i: usize, part: &Part) {
    let p = palette(ui);
    let size = human_size(part.data.len() as u64);
    let detail = match (&part.filename, &part.content_type) {
        (Some(f), Some(t)) => format!("{f}, {t}, {size}"),
        (Some(f), None) => format!("{f}, {size}"),
        _ if looks_like_text(&part.data) => String::from_utf8_lossy(cut_bytes(&part.data, 4096)).into_owned(),
        (_, t) => format!("{} {size}", t.as_deref().unwrap_or(tl("binary"))),
    };
    ui.push_id(("part", i), |ui| {
        ui.horizontal(|ui| {
            pairs_line(ui, p, &part.name, &detail);
            if part.filename.is_some() && icon_button(ui, icon::DOWNLOAD_SIMPLE, tl("Save file")).clicked() {
                super::save_file(part.filename.as_deref().unwrap_or("file"), &part.data);
            }
        });
    });
}

fn pairs_line(ui: &mut Ui, p: &Palette, k: &str, v: &str) {
    fixed_label(ui, 140.0, RichText::new(k).monospace().color(p.key));
    ui.add(egui::Label::new(RichText::new(v).monospace()).wrap());
}

fn checkerboard(ui: &Ui, rect: egui::Rect, p: &Palette) {
    ui.painter().rect_filled(rect, 0, p.raised);
    let s = 8.0;
    let (nx, ny) = ((rect.width() / s) as usize, (rect.height() / s) as usize);
    if nx * ny > 20_000 {
        return;
    }
    for y in 0..=ny {
        for x in (y % 2..=nx).step_by(2) {
            let r = egui::Rect::from_min_size(rect.min + vec2(x as f32 * s, y as f32 * s), vec2(s, s));
            ui.painter().rect_filled(r.intersect(rect), 0, p.hover);
        }
    }
}

fn hex(ui: &mut Ui, data: &[u8]) {
    let p = palette(ui);
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::both().id_salt("hex").auto_shrink(false).show_rows(ui, 18.0, data.len().div_ceil(16), |ui, range| {
        for r in range {
            let chunk = &data[r * 16..data.len().min(r * 16 + 16)];
            let mut job = LayoutJob::default();
            let mut add = |t: String, c: Color32| job.append(&t, 0.0, TextFormat::simple(mono(MONO), c));
            add(format!("{:08x}  ", r * 16), p.muted);
            let mut bytes = String::with_capacity(50);
            for i in 0..16 {
                match chunk.get(i) {
                    Some(b) => bytes.push_str(&format!("{b:02x} ")),
                    None => bytes.push_str("   "),
                }
                if i == 7 {
                    bytes.push(' ');
                }
            }
            add(bytes, p.ink);
            let ascii: String = chunk.iter().map(|b| if (32..127).contains(b) { *b as char } else { '.' }).collect();
            add(format!(" {ascii}"), p.string);
            job.wrap.max_width = f32::INFINITY;
            ui.add(egui::Label::new(job).extend());
        }
    });
}

// ---------------------------------------------------------------------------------------
// Preparation

fn prepare(body: &Body, headers: &Headers) -> Prepared {
    let decoded = decode(body, headers);
    let kind = sniff(headers, &decoded.data);
    let mut out = Prepared {
        note: decoded.note,
        kind,
        tree: None,
        tables: vec![],
        is_text: false,
        text: OnceCell::new(),
        raw: OnceCell::new(),
        raw_columns: 0,
        fields: vec![],
        parts: vec![],
        image: None,
        data: decoded.data,
    };
    let mime = header(headers, "content-type").unwrap_or("");
    out.is_text = looks_like_text(&out.data);
    match kind {
        ContentKind::Json => {
            out.tree = Tree::parse(&out.data);
            out.tables = out.tree.as_ref().map(|t| t.tables(MAX_COLUMNS)).unwrap_or_default();
            if out.tree.is_none() && !body.truncated && out.note.is_none() {
                out.note = Some(tl("This is labelled JSON but could not be parsed").into());
            }
        }
        ContentKind::Form if mime.starts_with("multipart/") => {
            out.parts = parse_multipart(mime, &out.data).unwrap_or_default();
        }
        ContentKind::Form => out.fields = parse_pairs(&String::from_utf8_lossy(&out.data)),
        ContentKind::Image => out.image = Some(load_image(&out.data)),
        _ => {}
    }
    out
}

fn load_image(data: &[u8]) -> Result<egui::ColorImage, String> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let mut img = reader.decode().map_err(|e| tr!("{}. Use Hex or save the file instead.", e))?;
    // Graphics cards reject larger textures.
    if img.width().max(img.height()) > 4096 {
        img = img.thumbnail(4096, 4096);
    }
    let img = img.to_rgba8();
    Ok(egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img))
}

impl Prepared {
    /// Formatted text for JSON, plain text for everything else.
    fn text(&self) -> &Lines {
        match &self.tree {
            Some(t) => self.text.get_or_init(|| Lines::new(t.pretty(0), true)),
            None => self.text.get_or_init(|| Lines::new(String::from_utf8_lossy(&self.data).into_owned(), false)),
        }
    }
    fn raw(&self) -> &Lines {
        self.raw.get_or_init(|| {
            let lines = Lines::new(String::from_utf8_lossy(&self.data).into_owned(), self.tree.is_some());
            if self.raw_columns > 0 && lines.longest > self.raw_columns { lines.wrap(self.raw_columns) } else { lines }
        })
    }

    fn modes(&self) -> Vec<(Mode, &'static str)> {
        let mut m = vec![];
        if self.tree.is_some() {
            m.push((Mode::Object, tl("Object")));
        }
        if !self.tables.is_empty() {
            m.push((Mode::Table, tl("Table")));
        }
        if !self.fields.is_empty() || !self.parts.is_empty() {
            m.push((Mode::Fields, tl("Fields")));
        }
        if self.image.is_some() {
            m.push((Mode::Image, tl("Image")));
        }
        if self.is_text || self.tree.is_some() {
            m.push((Mode::Text, if self.kind == ContentKind::Json && self.tree.is_some() { "JSON" } else { tl("Text") }));
        }
        if self.tree.is_some() {
            m.push((Mode::Raw, tl("Raw")));
        }
        m.push((Mode::Hex, tl("Hex")));
        m
    }
}

impl Lines {
    fn new(text: String, json: bool) -> Self {
        let mut spans = vec![];
        let mut start = 0;
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                spans.push((start, if i > start && text.as_bytes()[i - 1] == b'\r' { i - 1 } else { i }));
                start = i + 1;
            }
        }
        if start < text.len() || spans.is_empty() {
            spans.push((start, text.len()));
        }
        let numbers = (1..=spans.len() as u32).collect();
        let longest = spans.iter().map(|(a, b)| b - a).max().unwrap_or(0);
        Self { text, spans, numbers, longest, json }
    }

    /// Breaks long lines at `columns` characters. The text itself is not touched.
    fn wrap(mut self, columns: usize) -> Self {
        let (mut spans, mut numbers) = (vec![], vec![]);
        for (n, &(a, b)) in self.spans.iter().enumerate() {
            let (mut at, mut first) = (a, true);
            while at < b || first {
                let step = self.text[at..b].char_indices().nth(columns).map_or(b - at, |(i, _)| i);
                spans.push((at, at + step));
                numbers.push(if first { n as u32 + 1 } else { 0 });
                (at, first) = (at + step, false);
            }
        }
        (self.spans, self.numbers, self.longest, self.json) = (spans, numbers, columns, false);
        self
    }

    /// Lines that open an object or list, with the line that closes it.
    fn blocks(&self) -> HashMap<u32, u32> {
        let (mut out, mut open) = (HashMap::new(), vec![]);
        for i in 0..self.spans.len() {
            let line = self.line(i).trim();
            if line.starts_with(['}', ']'])
                && let Some(start) = open.pop()
                && i as u32 > start + 1
            {
                out.insert(start, i as u32);
            }
            // Inside a string the last character would be a quote.
            if line.ends_with(['{', '[']) {
                open.push(i as u32);
            }
        }
        out
    }
    fn line(&self, i: usize) -> &str {
        let (a, b) = self.spans[i];
        &self.text[a..b]
    }
}

fn table_label(t: &Table) -> String {
    let name = if t.path.is_empty() { tl("root") } else { &t.path };
    format!("{name} ({})", t.rows.len())
}

fn column_width(tree: &Tree, t: &Table, c: usize) -> f32 {
    let name = &t.columns[c];
    let longest = t.rows.iter().take(50).filter_map(|r| tree.member(*r, name)).map(|i| cell_text(tree.node(i)).chars().count()).max();
    (longest.unwrap_or(0).max(name.chars().count()) as f32 * 8.0 + 16.0).clamp(56.0, 260.0)
}

fn cell_text(n: &Node) -> String {
    match n {
        Node::String(s) => cut(s, 300).to_owned(),
        Node::Number(n) => n.to_string(),
        Node::Bool(b) => b.to_string(),
        Node::Null => "null".into(),
        Node::Array(n) => format!("[ {n} ]"),
        Node::Object(n) => format!("{{ {n} }}"),
    }
}

fn value_color(p: &Palette, n: &Node) -> Color32 {
    match n {
        Node::String(_) => p.string,
        Node::Number(_) => p.number,
        Node::Bool(_) | Node::Null => p.literal,
        _ => p.muted,
    }
}

fn cut(s: &str, max: usize) -> &str {
    &s[..s.floor_char_boundary(max)]
}
fn cut_bytes(b: &[u8], max: usize) -> &[u8] {
    &b[..b.len().min(max)]
}

/// Adds a background to every match while keeping the text colors.
fn mark_matches(job: &mut LayoutJob, needle: &str, mark: Color32) {
    let lower = job.text.to_lowercase();
    if needle.is_empty() || lower.len() != job.text.len() {
        return;
    }
    let hits: Vec<_> = lower.match_indices(needle).map(|(at, m)| at..at + m.len()).collect();
    let mut out = Vec::with_capacity(job.sections.len() + hits.len() * 2);
    for s in std::mem::take(&mut job.sections) {
        let (mut at, end) = (s.byte_range.start.0, s.byte_range.end.0);
        while at < end {
            // The next place where the background changes.
            let hit = hits.iter().find(|h| h.end > at);
            let (stop, on) = match hit {
                Some(h) if h.start <= at => (h.end.min(end), true),
                Some(h) => (h.start.min(end), false),
                None => (end, false),
            };
            let mut format = s.format.clone();
            if on {
                format.background = mark;
            }
            let mut piece = s.clone();
            (piece.byte_range.start.0, piece.byte_range.end.0, piece.format) = (at, stop, format);
            out.push(piece);
            at = stop;
        }
    }
    job.sections = out;
}

/// Colors one line of formatted JSON. Strings never span lines there, so no state is needed.
fn highlight_json(job: &mut LayoutJob, line: &str, p: &Palette) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let color = match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                if line[i..].starts_with(':') { p.key } else { p.string }
            }
            b'-' | b'0'..=b'9' => {
                while i < b.len() && matches!(b[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    i += 1;
                }
                p.number
            }
            c if c.is_ascii_alphabetic() => {
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                p.literal
            }
            _ => {
                i += 1;
                while i < b.len() && !matches!(b[i], b'"' | b'-' | b'0'..=b'9') && !b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                p.muted
            }
        };
        i = line.ceil_char_boundary(i);
        job.append(&line[start..i], 0.0, TextFormat::simple(mono(MONO), color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(text: &str, mime: &str) -> Prepared {
        let b = Body { raw: text.to_owned().into(), wire_len: text.len() as u64, ..Default::default() };
        prepare(&b, &vec![("content-type".into(), mime.into())])
    }

    #[test]
    fn picks_views() {
        let names = |p: &Prepared| p.modes().iter().map(|m| m.1).collect::<Vec<_>>();
        assert_eq!(names(&body(r#"{"a":[{"x":1},{"y":2}]}"#, "application/json")), ["Object", "Table", "JSON", "Raw", "Hex"]);
        assert_eq!(names(&body(r#"{"a":1}"#, "text/plain")), ["Object", "JSON", "Raw", "Hex"], "JSON is recognised by content");
        assert_eq!(names(&body("{oops", "application/json")), ["Text", "Hex"]);
        assert_eq!(names(&body("a=1&b=2", "application/x-www-form-urlencoded")), ["Fields", "Text", "Hex"]);
        assert_eq!(names(&body("\0\u{1}", "application/octet-stream")), ["Hex"]);
    }

    #[test]
    fn highlighting_keeps_every_character() {
        for line in [r#"  "kéy \" x": "Hà Nội","#, r#"  "n": -1.5e+3,"#, "  true,", "\"\\", "é"] {
            let mut job = LayoutJob::default();
            highlight_json(&mut job, line, &super::super::theme::DARK);
            assert_eq!(job.text, line);
            mark_matches(&mut job, "nội", Color32::RED);
            assert_eq!(job.sections.iter().any(|s| s.format.background == Color32::RED), line.contains("Nội"));
        }
    }

    #[test]
    fn folds_blocks_and_wraps() {
        let l = Lines::new("{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {\n    \"c\": \"{\"\n  }\n}".into(), true);
        let mut b: Vec<_> = l.blocks().into_iter().collect();
        b.sort();
        assert_eq!(b, [(0, 8), (1, 4), (5, 7)]);
        let mut s = CodeState::default();
        s.prepare(&l);
        s.closed.insert(1);
        s.layout(9);
        assert_eq!(s.visible, [0, 1, 5, 6, 7, 8]);
        s.set_all(false, 9);
        assert_eq!(s.visible, [0, 1, 5, 8], "the outermost block stays open");
        let w = Lines::new("đường dài\nx".into(), false).wrap(4);
        assert_eq!((0..w.spans.len()).map(|i| w.line(i)).collect::<Vec<_>>(), ["đườn", "g dà", "i", "x"]);
        assert_eq!(w.numbers, [1, 0, 0, 2]);
    }

    #[test]
    fn splits_lines() {
        let l = Lines::new("a\r\nb\n\nc".into(), false);
        assert_eq!((0..l.spans.len()).map(|i| l.line(i)).collect::<Vec<_>>(), ["a", "b", "", "c"]);
        assert_eq!(Lines::new(String::new(), false).spans.len(), 1);
    }
}
