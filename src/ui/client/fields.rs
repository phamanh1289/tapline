//! Input fields that know about variables, and the tables made of them.

use crate::i18n::{tl, tr};
use crate::api::{Pair, generated, placeholders};
use crate::ui::theme::{MONO, Palette, mono, palette};
use crate::ui::widgets::*;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, Margin, Response, RichText, TextEdit, Ui, vec2};
use egui_phosphor::regular as icon;
use std::collections::HashMap;

pub type Variables = HashMap<String, String>;

/// Colors `{{name}}`: known ones stand out, unknown ones look like the mistake they are.
fn mark(job: &mut LayoutJob, p: &Palette, text: &str, color: Color32, vars: &Variables) {
    let plain = |job: &mut LayoutJob, t: &str, c: Color32, ground: Color32| {
        job.append(t, 0.0, TextFormat { background: ground, ..TextFormat::simple(mono(MONO), c) });
    };
    let mut at = 0;
    for (range, name) in placeholders(text) {
        plain(job, &text[at..range.start], color, Color32::TRANSPARENT);
        let c = if vars.contains_key(name) || generated(name).is_some() { p.accent } else { p.error };
        plain(job, &text[range.clone()], c, c.gamma_multiply(0.14));
        at = range.end;
    }
    plain(job, &text[at..], color, Color32::TRANSPARENT);
}

/// One line of text with variables. Hovering shows what they stand for.
pub fn field(ui: &mut Ui, id: impl egui::AsIdSalt, text: &mut String, hint: &str, width: f32, vars: &Variables) -> Response {
    let p = palette(ui);
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, _: f32| {
        let mut job = LayoutJob::default();
        mark(&mut job, p, buf.as_str(), p.ink, vars);
        job.wrap.max_width = f32::INFINITY;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let r = ui.add(TextEdit::singleline(text).id_salt(id).font(mono(MONO)).hint_text(hint).margin(Margin::symmetric(8, 6)).desired_width(width).layouter(&mut layouter));
    if r.hovered() && !placeholders(text).is_empty() {
        r.clone().on_hover_ui(|ui| {
            for (_, name) in placeholders(text) {
                match vars.get(name) {
                    Some(v) => ui.label(format!("{name}: {}", v.chars().take(120).collect::<String>())),
                    None if generated(name).is_some() => ui.label(tr!("{}: made up for each request", name)),
                    None => ui.label(RichText::new(tr!("{} has no value", name)).color(p.error)),
                };
            }
        });
    }
    r
}

/// A larger editor. JSON is colored while it stays small enough to do that on every key.
pub fn code(ui: &mut Ui, id: impl egui::AsIdSalt, text: &mut String, hint: &str, json: bool, vars: &Variables) -> Response {
    let p = palette(ui);
    let height = ui.available_height();
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, width: f32| {
        let t = buf.as_str();
        let mut job = LayoutJob::default();
        if json && t.len() < 100_000 {
            color_json(&mut job, p, t, vars);
        } else {
            mark(&mut job, p, t, p.ink, vars);
        }
        job.wrap.max_width = width;
        ui.fonts_mut(|f| f.layout_job(job))
    };
    egui::ScrollArea::vertical().id_salt("code").auto_shrink(false).show(ui, |ui| {
        ui.add(TextEdit::multiline(text).id_salt(id).code_editor().hint_text(hint).margin(Margin::symmetric(10, 8)).desired_width(f32::INFINITY).min_size(vec2(0.0, height - 4.0)).layouter(&mut layouter))
    }).inner
}

fn color_json(job: &mut LayoutJob, p: &Palette, text: &str, vars: &Variables) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let color = match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                let key = text.get(i..).is_some_and(|r| r.trim_start().starts_with(':'));
                if key { p.key } else { p.string }
            }
            b'{' if text[i..].starts_with("{{") => {
                i = text[i..].find("}}").map_or(i + 2, |e| i + e + 2);
                p.ink
            }
            b'0'..=b'9' | b'-' => {
                while i < bytes.len() && matches!(bytes[i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E') {
                    i += 1;
                }
                p.number
            }
            b'a'..=b'z' => {
                while i < bytes.len() && bytes[i].is_ascii_lowercase() {
                    i += 1;
                }
                if matches!(&text[start..i], "true" | "false" | "null") { p.literal } else { p.ink }
            }
            _ => {
                while i < bytes.len() && !matches!(bytes[i], b'"' | b'0'..=b'9' | b'-' | b'a'..=b'z') && (i == start || bytes[i] != b'{') {
                    i += 1;
                }
                p.muted
            }
        };
        while !text.is_char_boundary(i) {
            i += 1;
        }
        mark(job, p, &text[start..i], color, vars);
    }
}

#[derive(Default)]
pub struct Table<'a> {
    pub key: &'a str,
    pub value: &'a str,
    /// Offer to hide values.
    pub secrets: bool,
    /// Offer files as values.
    pub files: bool,
}

impl Table<'_> {
    /// Rows of key and value with one empty row at the end, or the same as plain text.
    /// Returns true when something changed.
    pub fn show(&self, ui: &mut Ui, id: &str, rows: &mut Vec<Pair>, vars: &Variables) -> bool {
        let memory = ui.scope_id().with((id, "bulk"));
        let mut bulk: Option<String> = ui.data(|d| d.get_temp(memory));
        ui.horizontal(|ui| {
            let used = rows.iter().filter(|r| r.on && !r.key.is_empty()).count();
            muted(ui, if used == 1 { tl("1 in use").to_owned() } else { tr!("{} in use", used) });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.files && !self.secrets {
                    let label = if bulk.is_some() { tl("Edit as table") } else { tl("Edit as text") };
                    if ui.link(label).on_hover_text(tl("One per line as name: value. Lines that start with # are off")).clicked() {
                        bulk = match bulk {
                            Some(_) => None,
                            None => Some(to_text(rows)),
                        };
                    }
                }
            });
        });
        let mut changed = false;
        if let Some(text) = &mut bulk {
            let r = ui.add(TextEdit::multiline(text).id_salt((id, "text")).code_editor().desired_rows(8).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 8)).hint_text("name: value"));
            if r.changed() {
                *rows = from_text(text);
                changed = true;
            }
            ui.data_mut(|d| d.insert_temp(memory, text.clone()));
            return changed;
        }
        ui.data_mut(|d| d.remove::<String>(memory));
        if rows.last().is_none_or(|r| !r.is_blank()) {
            rows.push(Pair::default());
        }
        let last = rows.len() - 1;
        let mut remove = None;
        ui.spacing_mut().item_spacing.y = 4.0;
        for (i, row) in rows.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let spare = i == last;
                ui.add_enabled_ui(!spare, |ui| {
                    changed |= check(ui, &mut row.on, "").on_hover_text(tl("Use this row")).changed();
                });
                ui.spacing_mut().item_spacing.x = 4.0;
                if !row.on {
                    ui.multiply_opacity(0.55);
                }
                let extra = 32.0 * (1 + (self.files || self.secrets) as u8) as f32;
                let room = ui.available_width() - extra;
                changed |= field(ui, (id, i, "k"), &mut row.key, if spare { self.key } else { "" }, room * 0.38, vars).changed();
                let width = room * 0.62 - 8.0;
                if row.file {
                    let name = std::path::Path::new(&row.value).file_name().map_or(tl("Choose a file").into(), |n| n.to_string_lossy().into_owned());
                    let r = ui.add(egui::Button::new(format!("{}  {name}", icon::PAPERCLIP)).truncate().min_size(vec2(width, 30.0)));
                    if r.on_hover_text(if row.value.is_empty() { tl("Choose the file to upload") } else { &row.value }).clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_file()
                    {
                        row.value = path.display().to_string();
                        changed = true;
                    }
                } else if row.secret {
                    changed |= ui.add(TextEdit::singleline(&mut row.value).id_salt((id, i, "s")).password(true).font(mono(MONO)).margin(Margin::symmetric(8, 6)).desired_width(width)).changed();
                } else {
                    changed |= field(ui, (id, i, "v"), &mut row.value, if spare { self.value } else { "" }, width, vars).changed();
                }
                if self.files {
                    let hint = if row.file { tl("Send text instead") } else { tl("Send a file") };
                    if icon_toggle(ui, icon::FILE_ARROW_UP, hint, row.file).clicked() {
                        row.file = !row.file;
                        row.value.clear();
                        changed = true;
                    }
                }
                if self.secrets {
                    let (glyph, hint) = if row.secret { (icon::EYE_SLASH, tl("Show the value")) } else { (icon::EYE, tl("Hide the value")) };
                    if icon_toggle(ui, glyph, hint, row.secret).clicked() {
                        row.secret = !row.secret;
                        changed = true;
                    }
                }
                if !spare && icon_button(ui, icon::TRASH, tl("Remove")).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            rows.remove(i);
            changed = true;
        }
        changed
    }
}

fn to_text(rows: &[Pair]) -> String {
    let line = |p: &Pair| format!("{}{}: {}", if p.on { "" } else { "# " }, p.key, p.value);
    rows.iter().filter(|p| !p.is_blank()).map(line).collect::<Vec<_>>().join("\n")
}

fn from_text(text: &str) -> Vec<Pair> {
    let line = |l: &str| {
        let l = l.trim();
        let (on, l) = l.strip_prefix('#').map_or((true, l), |l| (false, l.trim()));
        let (k, v) = l.split_once(':').unwrap_or((l, ""));
        Pair { on, ..Pair::new(k.trim(), v.trim()) }
    };
    text.lines().map(line).filter(|p| !p.is_blank()).collect()
}

/// A menu that shows the chosen option.
pub fn choice<T: PartialEq + Copy>(ui: &mut Ui, id: impl egui::AsIdSalt, value: &mut T, options: &[(T, &str)], width: f32) -> bool {
    let before = *value;
    let shown = options.iter().find(|(v, _)| v == value).map_or("", |(_, l)| l);
    egui::ComboBox::from_id_salt(id).width(width).selected_text(shown).show_ui(ui, |ui| {
        for (v, label) in options {
            ui.selectable_value(value, *v, *label);
        }
    });
    before != *value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_table_agree() {
        let rows = from_text("Accept: a/b\n# Off: x: y\n\nflag");
        assert_eq!((rows.len(), rows[1].on, rows[1].value.as_str()), (3, false, "x: y"));
        assert_eq!(from_text(&to_text(&rows)), rows);
    }
}
