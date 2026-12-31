//! The user guide. Its text is in guide/en.md and guide/vi.md, in a small subset of Markdown:
//! `# group`, `## id | title`, `### heading`, `1. step`, `- point`, `> action | label`, `**bold**`,
//! code between backticks, and `*name*` for the name of a button. Names are written in English in
//! both files and shown as they are on screen.

use super::App;
use super::dialogs::{Dialog, Guide};
use super::theme::{Palette, mono, palette, semibold};
use super::tools::Command;
use super::widgets::*;
use crate::i18n::{Lang, lang, name, plain, tl};
use egui::text::LayoutJob;
use egui::{FontId, Margin, RichText, Sense, TextFormat, Ui, vec2};
use egui_phosphor::regular as icon;
use std::sync::OnceLock;

struct Topic {
    group: &'static str,
    id: &'static str,
    title: &'static str,
    lines: Vec<&'static str>,
    /// What the search looks at.
    words: String,
}

#[derive(Default)]
pub struct Help {
    topic: usize,
    find: String,
    /// Scrolls back to the top after another topic was chosen.
    moved: bool,
}

fn parse(text: &'static str) -> Vec<Topic> {
    let mut out: Vec<Topic> = vec![];
    let mut group = "";
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if let Some(head) = line.strip_prefix("## ") {
            let (id, title) = head.split_once(" | ").unwrap_or((head, head));
            out.push(Topic { group, id, title, lines: vec![], words: plain(title) });
        } else if let Some(g) = line.strip_prefix("# ") {
            group = g;
        } else if let Some(t) = out.last_mut() {
            t.lines.push(line);
            t.words.push('\n');
            t.words += &plain(&spans(line).into_iter().map(|(_, s)| s).collect::<String>());
        }
    }
    out
}

fn topics() -> &'static [Topic] {
    static EN: OnceLock<Vec<Topic>> = OnceLock::new();
    static VI: OnceLock<Vec<Topic>> = OnceLock::new();
    match lang() {
        Lang::En => EN.get_or_init(|| parse(include_str!("guide/en.md"))),
        Lang::Vi => VI.get_or_init(|| parse(include_str!("guide/vi.md"))),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Style {
    Plain,
    Strong,
    Code,
    /// A button or tab of Tapline.
    Name,
}

fn spans(line: &str) -> Vec<(Style, &str)> {
    let mut out = vec![];
    let mut rest = line;
    while let Some(at) = rest.find(['*', '`']) {
        let (mark, style) = if rest[at..].starts_with("**") { ("**", Style::Strong) } else if rest[at..].starts_with('*') { ("*", Style::Name) } else { ("`", Style::Code) };
        let inside = &rest[at + mark.len()..];
        let Some(end) = inside.find(mark) else { break };
        out.push((Style::Plain, &rest[..at]));
        let text = &inside[..end];
        out.push((style, if style == Style::Name { name(text) } else { text }));
        rest = &inside[end + mark.len()..];
    }
    out.push((Style::Plain, rest));
    out.retain(|(_, s)| !s.is_empty());
    out
}

fn job(p: &Palette, line: &str) -> LayoutJob {
    let mut job = LayoutJob::default();
    for (style, text) in spans(line) {
        let format = match style {
            Style::Plain => TextFormat::simple(FontId::proportional(14.0), p.ink),
            Style::Strong | Style::Name => TextFormat::simple(semibold(14.0), p.ink),
            Style::Code => TextFormat { background: p.panel, ..TextFormat::simple(mono(12.5), p.key) },
        };
        let format = TextFormat { line_height: Some(21.0), ..format };
        for (i, part) in text.split('⋮').enumerate() {
            if i > 0 {
                job.append(icon::DOTS_THREE_VERTICAL, 0.0, TextFormat { font_id: FontId::proportional(16.0), ..format.clone() });
            }
            job.append(part, 0.0, format.clone());
        }
    }
    job
}

/// What the button at the end of a topic opens.
fn action(id: &str) -> Option<Command> {
    Some(match id {
        "pair" => Command::Open(Dialog::Pair),
        "setup" => Command::Open(Dialog::Setup(Guide::Android)),
        "phone" => Command::Open(Dialog::Phone),
        "problems" => Command::Insights,
        "rules" => Command::Open(Dialog::Rules),
        "session" => Command::Open(Dialog::Session),
        "crashes" => Command::Open(Dialog::Crash),
        "checks" => Command::Open(Dialog::Checks),
        "playback" => Command::Open(Dialog::Playback),
        "versions" => Command::Open(Dialog::Captures),
        "api" => Command::NewRequest,
        "collection" => Command::FromTraffic,
        "update" => Command::Update,
        "about" => Command::Open(Dialog::About),
        "settings" => Command::Open(Dialog::Settings),
        _ => return None,
    })
}

impl App {
    /// Opens the guide, at one topic or where it was left.
    pub(super) fn open_help(&mut self, topic: Option<&str>) {
        if let Some(at) = topic.and_then(|id| topics().iter().position(|t| t.id == id)) {
            self.help = Help { topic: at, moved: true, ..Default::default() };
        }
        self.dialog = Some(Dialog::Help);
    }

    pub(super) fn help_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let all = topics();
        let mut run = None;
        egui::Panel::left("help-topics").exact_size(238.0).resizable(false).show_separator_line(false).frame(egui::Frame::new().inner_margin(Margin { right: 14, ..Margin::ZERO })).show(ui, |ui| {
            let hint = format!("{}  {}", icon::MAGNIFYING_GLASS, tl("Search the guide"));
            let width = ui.available_width();
            clearable(ui, "find-help", &mut self.help.find, hint, width);
            ui.add_space(4.0);
            let words: Vec<String> = plain(&self.help.find).split_whitespace().map(str::to_owned).collect();
            let hit = |t: &Topic| words.iter().all(|w| t.words.contains(w.as_str()));
            if !words.is_empty() && !hit(&all[self.help.topic]) && let Some(first) = all.iter().position(hit) {
                self.help.topic = first;
                self.help.moved = true;
            }
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let mut group = "";
                for (i, t) in all.iter().enumerate().filter(|(_, t)| hit(t)) {
                    if t.group != group {
                        group = t.group;
                        ui.add_space(8.0);
                        ui.label(RichText::new(group).font(semibold(12.5)).color(p.muted));
                        ui.add_space(2.0);
                    }
                    let on = i == self.help.topic;
                    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, t.title));
                    if on || r.hovered() || r.has_focus() {
                        ui.painter().rect_filled(rect, 6, if on { p.selected } else { p.hover });
                    }
                    let font = if on { semibold(13.0) } else { FontId::proportional(13.0) };
                    let mut line = LayoutJob::simple_singleline(t.title.to_owned(), font, p.ink);
                    line.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 18.0);
                    let g = ui.painter().layout_job(line);
                    ui.painter().galley(egui::pos2(rect.left() + 10.0, rect.center().y - g.size().y / 2.0), g, p.ink);
                    if r.clicked() {
                        self.help.topic = i;
                        self.help.moved = true;
                    }
                }
                if !all.iter().any(hit) {
                    muted(ui, tl("Nothing found."));
                }
            });
        });
        let t = &all[self.help.topic];
        let mut area = egui::ScrollArea::vertical().id_salt("help-text").auto_shrink(false);
        if std::mem::take(&mut self.help.moved) {
            area = area.vertical_scroll_offset(0.0);
        }
        area.show(ui, |ui| {
            ui.set_width((ui.available_width() - 16.0).min(620.0));
            ui.label(RichText::new(t.title).font(semibold(21.0)));
            ui.add_space(4.0);
            let mut step = 0;
            for line in &t.lines {
                if let Some(head) = line.strip_prefix("### ") {
                    ui.add_space(10.0);
                    ui.label(RichText::new(head).font(semibold(15.5)));
                    step = 0;
                } else if let Some(text) = line.strip_prefix("1. ").or_else(|| line.split_once(". ").filter(|(n, _)| n.parse::<u8>().is_ok()).map(|x| x.1)) {
                    step += 1;
                    let number = RichText::new(step.to_string()).font(semibold(14.0)).color(p.accent);
                    item(ui, p, number, text);
                } else if let Some(text) = line.strip_prefix("- ") {
                    item(ui, p, RichText::new("•").color(p.muted), text);
                } else if let Some((id, label)) = line.strip_prefix("> ").and_then(|l| l.split_once(" | ")) {
                    ui.add_space(8.0);
                    if primary_button(ui, label).clicked() {
                        run = action(id);
                    }
                } else {
                    ui.add(egui::Label::new(job(p, line)).wrap());
                }
            }
            ui.add_space(12.0);
        });
        if let Some(c) = run {
            self.dialog = None;
            let ctx = ui.ctx().clone();
            self.execute(&ctx, c);
        }
    }
}

fn item(ui: &mut Ui, p: &Palette, mark: RichText, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (rect, _) = ui.allocate_exact_size(vec2(22.0, 21.0), Sense::hover());
        ui.put(rect, egui::Label::new(mark).selectable(false));
        ui.add_space(4.0);
        ui.add(egui::Label::new(job(p, text)).wrap());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names of buttons. The tests run in English, so they come as written.
    fn names(line: &str) -> Vec<String> {
        spans(line).into_iter().filter(|(s, _)| *s == Style::Name).map(|(_, n)| n.to_owned()).collect()
    }

    #[test]
    fn both_languages_tell_the_same_with_names_that_are_on_screen() {
        let (en, vi) = (parse(include_str!("guide/en.md")), parse(include_str!("guide/vi.md")));
        assert!(en.len() > 20 && en.len() == vi.len());
        for (a, b) in en.iter().zip(&vi) {
            assert_eq!((a.id, a.lines.len()), (b.id, b.lines.len()), "{}", a.id);
            for (x, y) in a.lines.iter().zip(&b.lines) {
                let kind = |l: &str| l.split(' ').next().filter(|k| ["###", "-", ">"].contains(k) || k.ends_with('.') && k.len() == 2).map(str::to_owned);
                assert_eq!(kind(x), kind(y), "{x}\n{y}");
                let (mut m, mut n) = (names(x), names(y));
                m.sort();
                n.sort();
                assert_eq!(m, n, "{x}\n{y}");
                for name in m {
                    assert!(crate::i18n::is_name(&name) || ["API client", "JSON"].contains(&name.as_str()), "no button is called \"{name}\"");
                }
                if let Some((id, _)) = x.strip_prefix("> ").and_then(|l| l.split_once(" | ")) {
                    assert!(action(id).is_some() && y.starts_with(&format!("> {id} | ")), "{x}");
                }
            }
        }
    }

    #[test]
    fn reads_the_markup() {
        assert_eq!(spans("Turn **on** `a*b` now"), [(Style::Plain, "Turn "), (Style::Strong, "on"), (Style::Plain, " "), (Style::Code, "a*b"), (Style::Plain, " now")]);
        assert_eq!(spans("*Rules*"), [(Style::Name, "Rules")]);
        assert_eq!(spans("2 * 3"), [(Style::Plain, "2 * 3")]);
    }
}
