//! Object viewer for JSON. The document is parsed straight into one flat arena with shared
//! key names, and only rows on screen are laid out, so documents with hundreds of thousands
//! of values stay smooth and small in memory.

use crate::i18n::tl;
use super::theme::{MONO, Palette, mono, palette};
use super::rows::{self, Fold};
use super::widgets::{chevron, copy};
use crate::filter::contains;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use serde::de::{DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Number, Value};
use std::collections::HashSet;
use std::fmt::Write;
use std::sync::Arc;

const ROW: f32 = 22.0;
const INDENT: f32 = 18.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Root,
    Name(Arc<str>),
    Index(u32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Object(u32),
    Array(u32),
    String(Box<str>),
    Number(Number),
    Bool(bool),
    Null,
}

pub struct Item {
    parent: u32,
    depth: u16,
    key: Key,
    node: Node,
    /// Index just past the last descendant.
    end: u32,
    open: bool,
}

pub struct Tree {
    items: Vec<Item>,
    visible: Vec<u32>,
    pub selected: Option<u32>,
    pub query: String,
    searched: String,
    pub hits: Vec<u32>,
    pub hit: usize,
    scroll_to: Option<u32>,
    fold: Option<Fold>,
}

impl Tree {
    /// Returns `None` when `data` is not valid JSON.
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut arena = Arena::default();
        let mut de = serde_json::Deserializer::from_slice(crate::body::json_bytes(data));
        Slot { arena: &mut arena, key: Key::Root, parent: 0, depth: 0 }.deserialize(&mut de).ok()?;
        de.end().ok()?;
        let mut items = arena.items;
        items.shrink_to_fit();
        open_first_rows(&mut items);
        let mut t = Self {
            items,
            visible: vec![],
            selected: None,
            query: String::new(),
            searched: String::new(),
            hits: vec![],
            hit: 0,
            scroll_to: None,
            fold: None,
        };
        t.layout();
        Some(t)
    }

    fn layout(&mut self) {
        self.fold = None;
        self.visible.clear();
        let mut i = 0;
        while i < self.items.len() {
            self.visible.push(i as u32);
            let it = &self.items[i];
            let skip = !it.open && matches!(it.node, Node::Object(_) | Node::Array(_));
            i = if skip { it.end as usize } else { i + 1 };
        }
    }

    pub fn set_all(&mut self, open: bool) {
        for it in &mut self.items {
            it.open = open || it.depth == 0;
        }
        self.layout();
    }

    fn set_open(&mut self, i: u32, open: bool, deep: bool) {
        let end = if deep { self.items[i as usize].end } else { i + 1 };
        for it in &mut self.items[i as usize..end as usize] {
            it.open = open;
        }
        self.layout();
    }

    /// Opens or closes one item and slides its rows. Closing rows stay until they are gone.
    fn toggle(&mut self, ui: &Ui, i: u32, deep: bool) {
        if self.fold.is_some() {
            self.layout();
        }
        let open = !self.items[i as usize].open;
        let end = self.items[i as usize].end;
        let count = |rows: &[u32], at: usize| rows[at..].iter().take_while(|r| **r < end).count();
        if open {
            self.set_open(i, true, deep);
        }
        let Ok(row) = self.visible.binary_search(&i) else { return self.set_open(i, open, deep) };
        let fold = Fold::new(ui, row + 1, count(&self.visible, row + 1), open);
        if !open {
            if fold.is_none() {
                return self.set_open(i, false, deep);
            }
            self.items[i as usize].open = false;
        }
        self.fold = fold;
    }

    fn reveal(&mut self, i: u32) {
        let mut p = self.items[i as usize].parent;
        loop {
            self.items[p as usize].open = true;
            if p == 0 {
                break;
            }
            p = self.items[p as usize].parent;
        }
        self.layout();
        self.scroll_to = Some(i);
        self.selected = Some(i);
    }

    pub fn search(&mut self) {
        if self.query == self.searched {
            return;
        }
        self.searched = self.query.clone();
        self.hits.clear();
        self.hit = 0;
        let q = self.query.to_lowercase();
        if q.is_empty() {
            return;
        }
        for (i, it) in self.items.iter().enumerate() {
            let in_key = matches!(&it.key, Key::Name(k) if contains(k, &q));
            let in_value = match &it.node {
                Node::String(s) => contains(s, &q),
                Node::Number(n) => contains(&n.to_string(), &q),
                Node::Bool(b) => contains(if *b { "true" } else { "false" }, &q),
                Node::Null => contains("null", &q),
                _ => false,
            };
            if in_key || in_value {
                self.hits.push(i as u32);
            }
        }
        if let Some(&first) = self.hits.first() {
            self.reveal(first);
        }
    }

    pub fn next_hit(&mut self, step: isize) {
        if !self.hits.is_empty() {
            self.hit = (self.hit as isize + step).rem_euclid(self.hits.len() as isize) as usize;
            self.reveal(self.hits[self.hit]);
        }
    }

    /// Path as typed in code: `data.items[0].name`.
    pub fn path(&self, i: u32) -> String {
        let mut parts = vec![];
        let mut cur = i;
        while cur != 0 {
            parts.push(cur);
            cur = self.items[cur as usize].parent;
        }
        let mut out = String::new();
        for i in parts.into_iter().rev() {
            match &self.items[i as usize].key {
                Key::Index(n) => out.push_str(&format!("[{n}]")),
                Key::Name(k) if k.chars().all(|c| c.is_alphanumeric() || c == '_') && !k.is_empty() => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(k);
                }
                Key::Name(k) => out.push_str(&format!("[{}]", Value::from(k.as_ref()))),
                Key::Root => {}
            }
        }
        out
    }

    /// Formatted JSON of a value and everything inside it.
    pub fn pretty(&self, i: u32) -> String {
        let mut out = String::new();
        self.write_pretty(i, 0, &mut out);
        out
    }

    fn write_pretty(&self, i: u32, indent: usize, out: &mut String) {
        let quote = |s: &str| serde_json::to_string(s).unwrap_or_default();
        let node = &self.items[i as usize].node;
        let (open, close) = match node {
            Node::Object(0) => return out.push_str("{}"),
            Node::Array(0) => return out.push_str("[]"),
            Node::Object(_) => ('{', '}'),
            Node::Array(_) => ('[', ']'),
            Node::String(s) => return out.push_str(&quote(s)),
            // Writing to a String cannot fail.
            Node::Number(n) => return write!(out, "{n}").unwrap_or(()),
            Node::Bool(b) => return out.push_str(if *b { "true" } else { "false" }),
            Node::Null => return out.push_str("null"),
        };
        out.push(open);
        for (n, c) in self.children(i).enumerate() {
            out.push_str(if n == 0 { "\n" } else { ",\n" });
            out.extend(std::iter::repeat_n("  ", indent + 1));
            if let Key::Name(k) = &self.items[c as usize].key {
                out.push_str(&quote(k));
                out.push_str(": ");
            }
            self.write_pretty(c, indent + 1, out);
        }
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", indent));
        out.push(close);
    }

    /// Arrays of objects, largest first, each with its path and the columns to show.
    pub fn tables(&self, max_columns: usize) -> Vec<Table> {
        let mut out = vec![];
        for (i, it) in self.items.iter().enumerate() {
            // Only near the top: nested lists inside rows are better read as objects.
            if it.depth > 4 || self.inside_array(i as u32) || !matches!(it.node, Node::Array(2..)) {
                continue;
            }
            let rows: Vec<u32> = self.children(i as u32).collect();
            if !rows.iter().all(|r| matches!(self.items[*r as usize].node, Node::Object(_))) {
                continue;
            }
            let mut columns: Vec<Arc<str>> = vec![];
            for c in rows.iter().take(200).flat_map(|r| self.children(*r)) {
                if let Key::Name(k) = &self.items[c as usize].key
                    && columns.len() < max_columns
                    && !columns.contains(k)
                {
                    columns.push(k.clone());
                }
            }
            out.push(Table { path: self.path(i as u32), columns, rows });
        }
        out.sort_by_key(|t| std::cmp::Reverse(t.rows.len()));
        out
    }

    fn inside_array(&self, mut i: u32) -> bool {
        while i != 0 {
            i = self.items[i as usize].parent;
            if matches!(self.items[i as usize].node, Node::Array(_)) {
                return true;
            }
        }
        false
    }

    pub fn member(&self, object: u32, name: &str) -> Option<u32> {
        self.children(object).find(|c| matches!(&self.items[*c as usize].key, Key::Name(k) if k.as_ref() == name))
    }
    pub fn node(&self, i: u32) -> &Node {
        &self.items[i as usize].node
    }

    fn children(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let end = self.items[i as usize].end;
        let mut next = i + 1;
        std::iter::from_fn(move || {
            (next < end).then(|| {
                let c = next;
                next = self.items[c as usize].end;
                c
            })
        })
    }

    /// Plain text of a value: strings without quotes, containers as formatted JSON.
    pub fn text(&self, i: u32) -> String {
        match &self.items[i as usize].node {
            Node::String(s) => s.to_string(),
            _ => self.pretty(i),
        }
    }

    /// `editable` offers to change a value in future responses; returns the item chosen for it.
    pub fn show(&mut self, ui: &mut Ui, editable: bool) -> Option<u32> {
        let p = palette(ui);
        self.keyboard(ui);
        let mut area = egui::ScrollArea::vertical().id_salt("tree").auto_shrink(false);
        if let Some(target) = self.scroll_to.take()
            && let Ok(row) = self.visible.binary_search(&target)
        {
            let y = row as f32 * ROW - ui.available_height() * 0.4;
            area = area.vertical_scroll_offset(y.max(0.0));
        }
        if self.fold.as_ref().is_some_and(|f| f.finished(ui)) {
            self.layout();
        }
        let mut action = None;
        rows::show(ui, area, ROW, self.visible.len(), 0.0, self.fold.as_ref(), |ui, row, rect| {
            self.row(ui, p, self.visible[row], rect, editable, &mut action);
        });
        match action {
            Some(Action::Toggle(i, deep)) => {
                self.toggle(ui, i, deep);
            }
            Some(Action::Select(i)) => self.selected = (self.selected != Some(i)).then_some(i),
            Some(Action::Deep(i, open)) => self.set_open(i, open, true),
            Some(Action::Change(i)) => return Some(i),
            None => {}
        }
        None
    }

    fn keyboard(&mut self, ui: &mut Ui) {
        let Some(sel) = self.selected else { return };
        if ui.ctx().memory(|m| m.focused().is_some()) || !ui.ui_contains_pointer() {
            return;
        }
        let (left, right) = ui.input(|i| (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight)));
        if (left || right) && self.items[sel as usize].open != right {
            self.toggle(ui, sel, false);
        }
    }

    fn row(&self, ui: &mut Ui, p: &Palette, i: u32, rect: Rect, editable: bool, action: &mut Option<Action>) {
        let it = &self.items[i as usize];
        let r = ui.interact(rect, ui.scope_id().with(i), Sense::click());
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let current = self.hits.get(self.hit) == Some(&i);
        if self.selected == Some(i) {
            painter.rect_filled(rect, 4, p.selected);
        } else {
            let hover = ui.ctx().animate_bool_responsive(r.id, r.hovered());
            painter.rect_filled(rect, 5, p.hover.gamma_multiply(hover));
        }
        for d in 1..=it.depth {
            let x = rect.left() + 9.0 + (d - 1) as f32 * INDENT;
            painter.vline(x, rect.y_range(), Stroke::new(1.0, p.line));
        }
        let x = rect.left() + it.depth as f32 * INDENT;
        let container = matches!(it.node, Node::Object(n) | Node::Array(n) if n > 0);
        if container {
            let open = ui.ctx().animate_bool_responsive(r.id.with("open"), it.open);
            chevron(&painter, pos2(x + 9.0, rect.center().y), open, p.muted);
        }

        let mut job = LayoutJob::default();
        let q = self.searched.to_lowercase();
        let mut push = |text: &str, color: Color32| append_marked(&mut job, text, color, &q, if current { p.mark_current } else { p.mark });
        match &it.key {
            Key::Root => {}
            Key::Name(k) => push(k, p.key),
            Key::Index(n) => push(&n.to_string(), p.muted),
        }
        let mut plain = |text: &str, color: Color32| {
            job.append(text, 0.0, TextFormat::simple(mono(MONO), color));
        };
        if it.key != Key::Root {
            plain("  ", p.muted);
        }
        match &it.node {
            Node::Object(0) => plain("{ }", p.muted),
            Node::Array(0) => plain("[ ]", p.muted),
            Node::Object(n) => {
                plain(&if it.open { format!("{{ {n} }}") } else { self.preview(i) }, p.muted);
            }
            Node::Array(n) => plain(&format!("[ {n} ]"), p.muted),
            Node::String(s) => {
                let line = first_line(s, 400);
                append_marked(&mut job, &line, p.string, &q, if current { p.mark_current } else { p.mark });
            }
            Node::Number(n) => append_marked(&mut job, &n.to_string(), p.number, &q, p.mark),
            Node::Bool(b) => plain(if *b { "true" } else { "false" }, p.literal),
            Node::Null => plain("null", p.literal),
        }
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let note = annotate(&it.key, &it.node);
        let mut right = rect.right() - 8.0;
        if let Some(Note::Text(t)) = &note {
            let g = painter.layout_no_wrap(t.clone(), egui::FontId::proportional(12.0), p.muted);
            right -= g.size().x + 8.0;
            painter.galley(pos2(right + 8.0, rect.center().y - g.size().y / 2.0), g, p.muted);
        }
        let tx = x + 20.0;
        if let Some(Note::Color(c)) = note {
            let sw = Rect::from_center_size(pos2(right - 14.0, rect.center().y), vec2(28.0, 12.0));
            painter.rect(sw, 2, c, Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
            right -= 36.0;
        }
        job.wrap.max_width = (right - tx).max(20.0);
        let galley = painter.layout_job(job);
        painter.galley(pos2(tx, rect.center().y - galley.size().y / 2.0), galley, p.ink);

        if r.clicked() {
            let deep = ui.input(|i| i.modifiers.alt);
            *action = Some(if container { Action::Toggle(i, deep) } else { Action::Select(i) });
        }
        r.context_menu(|ui| self.menu(ui, i, container, editable, action));
    }

    fn menu(&self, ui: &mut Ui, i: u32, container: bool, editable: bool, action: &mut Option<Action>) {
        let it = &self.items[i as usize];
        if editable && i != 0 {
            if ui.button(tl("Change this value from now on")).clicked() {
                *action = Some(Action::Change(i));
                ui.close();
            }
            ui.separator();
        }
        if ui.button(tl("Copy value")).clicked() {
            copy(ui, self.text(i));
            ui.close();
        }
        if ui.button(tl("Copy path")).clicked() {
            copy(ui, self.path(i));
            ui.close();
        }
        if let Key::Name(k) = &it.key
            && ui.button(tl("Copy key")).clicked()
        {
            copy(ui, k.as_ref());
            ui.close();
        }
        if let Node::String(s) = &it.node
            && is_link(s)
            && ui.button(tl("Open link in browser")).clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(s.as_ref()));
            ui.close();
        }
        if container {
            ui.separator();
            for (label, open) in [(tl("Expand all inside"), true), (tl("Collapse all inside"), false)] {
                if ui.button(label).clicked() {
                    *action = Some(Action::Deep(i, open));
                    ui.close();
                }
            }
        }
    }

    /// A few leading fields of a closed object, enough to tell list items apart.
    fn preview(&self, i: u32) -> String {
        let mut parts = vec![];
        for c in self.children(i).take(8) {
            let it = &self.items[c as usize];
            let Key::Name(k) = &it.key else { continue };
            let v = match &it.node {
                Node::String(s) => format!("\"{}\"", first_line(s, 28)),
                Node::Number(n) => n.to_string(),
                Node::Bool(b) => b.to_string(),
                _ => continue,
            };
            parts.push(format!("{k}: {v}"));
            if parts.len() == 4 {
                break;
            }
        }
        let Node::Object(total) = self.items[i as usize].node else { return String::new() };
        if parts.is_empty() {
            return format!("{{ {total} }}");
        }
        let more = if parts.len() < total as usize { ", …" } else { "" };
        format!("{{ {}{more} }}", parts.join(", "))
    }
}

enum Action {
    Toggle(u32, bool),
    Deep(u32, bool),
    Select(u32),
    Change(u32),
}

/// Opens containers level by level until about one screen of rows is showing.
fn open_first_rows(items: &mut [Item]) {
    const ROWS: usize = 60;
    items.iter_mut().for_each(|i| i.open = false);
    let mut queue = std::collections::VecDeque::from([0usize]);
    let mut rows = 1;
    while let Some(i) = queue.pop_front() {
        let (Node::Object(n) | Node::Array(n)) = items[i].node else { continue };
        if i > 0 && rows + n as usize > ROWS {
            continue;
        }
        rows += n as usize;
        items[i].open = true;
        let mut c = i + 1;
        while c < items[i].end as usize && queue.len() < 1000 {
            queue.push_back(c);
            c = items[c].end as usize;
        }
    }
}

/// An array of objects shown as rows and columns. Rows point into the tree.
pub struct Table {
    pub path: String,
    pub columns: Vec<Arc<str>>,
    pub rows: Vec<u32>,
}

#[derive(Default)]
struct Arena {
    items: Vec<Item>,
    /// The same few keys repeat in every list item, so each name is stored once.
    names: HashSet<Arc<str>>,
}

impl Arena {
    fn name(&mut self, s: &str) -> Arc<str> {
        if let Some(n) = self.names.get(s) {
            return n.clone();
        }
        let n: Arc<str> = s.into();
        self.names.insert(n.clone());
        n
    }
}

/// Place in the tree the next parsed value goes to.
struct Slot<'a> {
    arena: &'a mut Arena,
    key: Key,
    parent: u32,
    depth: u16,
}

impl Slot<'_> {
    fn push(self, node: Node) {
        let end = self.arena.items.len() as u32 + 1;
        self.arena.items.push(Item { parent: self.parent, depth: self.depth, key: self.key, node, end, open: false });
    }
}

impl<'de> DeserializeSeed<'de> for Slot<'_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Slot<'_> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<(), E> {
        self.push(Node::Null);
        Ok(())
    }
    fn visit_bool<E>(self, v: bool) -> Result<(), E> {
        self.push(Node::Bool(v));
        Ok(())
    }
    fn visit_i64<E>(self, v: i64) -> Result<(), E> {
        self.push(Node::Number(v.into()));
        Ok(())
    }
    fn visit_u64<E>(self, v: u64) -> Result<(), E> {
        self.push(Node::Number(v.into()));
        Ok(())
    }
    fn visit_f64<E>(self, v: f64) -> Result<(), E> {
        self.push(Number::from_f64(v).map_or(Node::Null, Node::Number));
        Ok(())
    }
    fn visit_str<E>(self, v: &str) -> Result<(), E> {
        self.push(Node::String(v.into()));
        Ok(())
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let (at, depth, arena) = (self.arena.items.len(), self.depth + 1, self.arena);
        Slot { arena: &mut *arena, key: self.key, parent: self.parent, depth: self.depth }.push(Node::Array(0));
        let mut n = 0;
        while seq.next_element_seed(Slot { arena: &mut *arena, key: Key::Index(n), parent: at as u32, depth })?.is_some() {
            n += 1;
        }
        let end = arena.items.len() as u32;
        (arena.items[at].node, arena.items[at].end) = (Node::Array(n), end);
        Ok(())
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        let (at, depth, arena) = (self.arena.items.len(), self.depth + 1, self.arena);
        Slot { arena: &mut *arena, key: self.key, parent: self.parent, depth: self.depth }.push(Node::Object(0));
        let mut n = 0;
        while let Some(k) = map.next_key::<std::borrow::Cow<str>>()? {
            let key = Key::Name(arena.name(&k));
            map.next_value_seed(Slot { arena: &mut *arena, key, parent: at as u32, depth })?;
            n += 1;
        }
        let end = arena.items.len() as u32;
        (arena.items[at].node, arena.items[at].end) = (Node::Object(n), end);
        Ok(())
    }
}

fn first_line(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).map(|c| if c.is_control() { '⏎' } else { c }).collect();
    if out.len() < s.len() {
        out.push('…');
    }
    out
}

/// Adds `text`, highlighting case-insensitive matches of `needle` (already lowercase).
pub fn append_marked(job: &mut LayoutJob, text: &str, color: Color32, needle: &str, mark: Color32) {
    let base = TextFormat::simple(mono(MONO), color);
    let lower = text.to_lowercase();
    // Offsets only carry over when lowercasing kept the byte length.
    if needle.is_empty() || lower.len() != text.len() {
        job.append(text, 0.0, base);
        return;
    }
    let mut at = 0;
    for (start, m) in lower.match_indices(needle) {
        let end = start + m.len();
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            continue;
        }
        if at < start {
            job.append(&text[at..start], 0.0, base.clone());
        }
        job.append(&text[start..end], 0.0, TextFormat { background: mark, ..base.clone() });
        at = end;
    }
    job.append(&text[at..], 0.0, base);
}

pub fn is_link(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace)
}

enum Note {
    Text(String),
    Color(Color32),
}

/// Extra meaning shown next to a value: readable dates for timestamps, swatches for colors.
fn annotate(key: &Key, node: &Node) -> Option<Note> {
    match node {
        Node::Number(n) => {
            let n = n.as_i64()?;
            let Key::Name(k) = key else { return None };
            let k = k.to_lowercase();
            let is_time = ["time", "date", "_at", "at", "exp", "iat", "nbf", "created", "updated", "expires", "ts"]
                .iter()
                .any(|w| k.ends_with(w) || k.starts_with(w));
            let secs = match n {
                946_684_800..4_102_444_800 => n,
                946_684_800_000..4_102_444_800_000 => n / 1000,
                _ => return None,
            };
            is_time.then(|| super::local_time(secs).map(Note::Text)).flatten()
        }
        Node::String(s) if s.starts_with("eyJ") => {
            let (_, claims) = crate::body::decode_jwt(s)?;
            let Some(exp) = claims.get("exp").and_then(serde_json::Value::as_i64) else { return Some(Note::Text("JWT".into())) };
            let word = if exp < time::OffsetDateTime::now_utc().unix_timestamp() { tl("expired") } else { tl("valid until") };
            Some(Note::Text(format!("JWT, {word} {}", super::local_time(exp)?)))
        }
        Node::String(s) if s.starts_with('#') && matches!(s.len(), 7 | 9) => {
            Color32::from_hex(s).ok().map(Note::Color)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({"data": {"items": [{"id": 1, "full name": "Hà"}, {"id": 2.5}], "ok": true, "e": [], "o": {}}, "n": null})
    }
    fn tree() -> Tree {
        Tree::parse(sample().to_string().as_bytes()).unwrap()
    }

    #[test]
    fn keeps_structure() {
        let t = tree();
        assert_eq!(t.pretty(0), serde_json::to_string_pretty(&sample()).unwrap());
        assert!(Tree::parse(b"{\"a\":1").is_none() && Tree::parse(b"{} x").is_none());
        let i = t.items.iter().position(|i| i.node == Node::String("Hà".into())).unwrap() as u32;
        assert_eq!(t.path(i), "data.items[0][\"full name\"]");
        assert_eq!(t.text(i), "Hà");
    }

    #[test]
    fn finds_tables() {
        let t = Tree::parse(br#"{"d":{"few":[{"a":1},{"b":2}],"many":[{"a":1},{"a":2},{"a":3}]},"n":[1,2]}"#).unwrap();
        let tables = t.tables(24);
        assert_eq!(tables.iter().map(|t| (t.path.as_str(), t.rows.len())).collect::<Vec<_>>(), [("d.many", 3), ("d.few", 2)]);
        assert_eq!(tables[1].columns.iter().map(|c| c.as_ref()).collect::<Vec<_>>(), ["a", "b"]);
        assert!(t.member(tables[1].rows[0], "b").is_none());
        let b = t.member(tables[1].rows[1], "b").unwrap();
        assert_eq!((t.text(b), t.path(b)), ("2".into(), "d.few[1].b".into()));
    }

    #[test]
    fn collapses_and_reveals_hits() {
        let mut t = tree();
        let all = t.visible.len();
        t.set_all(false);
        assert_eq!(t.visible.len(), 3, "root and its two members");
        t.query = "HÀ".into();
        t.search();
        assert_eq!(t.hits.len(), 1);
        assert!(t.visible.contains(&t.hits[0]));
        t.set_all(true);
        assert_eq!(t.visible.len(), all);
    }

    #[test]
    fn marks_without_splitting_characters() {
        let mut job = LayoutJob::default();
        append_marked(&mut job, "Đường đường", Color32::WHITE, "đư", Color32::RED);
        assert_eq!(job.text, "Đường đường");
        assert_eq!(job.sections.len(), 4);
    }
}
