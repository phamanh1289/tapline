//! Tools for testing an app: sessions with a report, crashes, phone settings, checks,
//! playback and comparing two recordings.

use crate::i18n::{count, labels, of, tl, tr};
use super::client::fields::choice;
use super::dialogs::Dialog;
use super::theme::{mono, palette, semibold};
use super::widgets::*;
use super::{App, clock, local_time, save_file};
use crate::api::{Part, Rule};
use crate::body::human_duration;
use crate::captures::{self, Difference, Weight};
use crate::crash::Crash;
use crate::model::*;
use crate::playback::Playback;
use crate::session::{Evidence, Session, Step, Verdict, html, markdown};
use crate::sources::Link;
use crate::watch::{Watch, broken};
use egui::{Margin, RichText, TextEdit, Ui, vec2};
use egui_phosphor::regular as icon;
use std::collections::HashMap;
use std::sync::Arc;
use time::OffsetDateTime;

/// Requests kept to compare with later ones.
struct Before {
    name: String,
    flows: Vec<Arc<Flow>>,
    /// Requests after this one belong to the new side.
    until: FlowId,
}

#[derive(Default)]
pub struct Testing {
    pub session: Option<Session>,
    step: String,
    next_step: u64,
    pictures: HashMap<u64, egui::TextureHandle>,
    /// Which crash is open, and how many were announced.
    crash: usize,
    pub crashes: Vec<Arc<Crash>>,
    /// The device whose settings are open.
    device: String,
    clear_asked: bool,
    strict: bool,
    playing: String,
    before: Option<Before>,
    differences: Vec<Difference>,
    /// How many new requests they were worked out from, and when.
    compared: Option<(usize, std::time::Instant)>,
}

impl Testing {
    pub fn has_before(&self) -> bool {
        self.before.is_some()
    }
}

fn ago(t: std::time::Duration) -> String {
    let s = t.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

impl App {
    /// Everything for testing in one menu.
    pub(super) fn test_menu(&mut self, ui: &mut Ui) {
        ui.set_min_width(250.0);
        let running = self.testing.session.as_ref().is_some_and(|s| s.ended.is_none());
        if ui.button(if running { tl("Finish the test session") } else { tl("Start a test session") }).on_hover_text(tl("Write down steps; Tapline adds pictures, requests and crashes, and makes a report")).clicked() {
            if running { self.finish_session() } else { self.start_session() }
        }
        if !running && self.testing.session.is_some() && ui.button(tl("Open the last session")).clicked() {
            self.dialog = Some(Dialog::Session);
        }
        ui.separator();
        if ui.button(tl("Check every response")).on_hover_text(tl("For example: code is always 0, answers within a second")).clicked() {
            self.dialog = Some(Dialog::Checks);
        }
        if ui.button(tl("Compare with an earlier recording")).on_hover_text(tl("What a new version of the app or the server changed")).clicked() {
            self.dialog = Some(Dialog::Captures);
        }
        if ui.button(tl("Run the app without its server")).on_hover_text(tl("Answers with the responses that were recorded")).clicked() {
            self.dialog = Some(Dialog::Playback);
        }
        let n = self.testing.crashes.len();
        if ui.add_enabled(n > 0, egui::Button::new(if n > 0 { tr!("Crashes ({})", n) } else { tl("Crashes").into() })).clicked() {
            self.open_crash(n - 1);
        }
        let on: Vec<(String, String)> = self.view.devices.iter().filter(|d| d.status == "device").map(|d| (d.serial.clone(), d.name.clone())).collect();
        if !on.is_empty() {
            ui.separator();
            for (serial, name) in on {
                if ui.button(tr!("Test settings of {}", name)).clicked() {
                    self.open_conditions(&serial);
                }
            }
        }
    }

    // -- Session ------------------------------------------------------------------------

    /// The device whose tab is open, or the only one that is on.
    fn session_source(&self) -> Option<Arc<str>> {
        if let Some(s) = self.filter.source.clone() {
            return Some(s);
        }
        let mut on = self.view.devices.iter().filter(|d| matches!(d.link, Link::On | Link::Waiting));
        let first = on.next()?;
        on.next().is_none().then(|| first.source_key().into())
    }

    pub(super) fn start_session(&mut self) {
        let source = self.session_source();
        let when = local_time(OffsetDateTime::now_utc().unix_timestamp()).unwrap_or_default();
        let session = Session::new(tr!("Test on {}", when), source);
        if let Some(serial) = session_serial(&session) {
            self.hub.load_facts(&serial);
        }
        self.testing.session = Some(session);
        self.testing.pictures.clear();
        self.testing.step.clear();
        self.in_client = false;
        self.toast(false, tl("Test session started. Write down what you do in the bar on top"));
    }

    pub(super) fn finish_session(&mut self) {
        if let Some(s) = &mut self.testing.session {
            s.ended.get_or_insert_with(OffsetDateTime::now_utc);
            self.dialog = Some(Dialog::Session);
        }
    }

    fn add_step(&mut self, verdict: Verdict) {
        let text = std::mem::take(&mut self.testing.step).trim().to_owned();
        self.testing.next_step += 1;
        let id = self.testing.next_step;
        let Some(s) = &mut self.testing.session else { return };
        // A verdict without text is about the step that was just written.
        if text.is_empty() {
            if let Some(last) = s.steps.last_mut().filter(|l| l.verdict == Verdict::Note) {
                last.verdict = verdict;
                return;
            }
            if verdict == Verdict::Note {
                return;
            }
        }
        let text = if text.is_empty() { tr!("Step {}", s.steps.len() + 1) } else { text };
        s.steps.push(Step { id, at: OffsetDateTime::now_utc(), text, verdict, picture: None });
        if let Some(serial) = session_serial(s) {
            self.hub.step_picture(&serial, id);
        }
    }

    /// The bar on top while a session runs.
    pub(super) fn session_bar(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let Some(s) = &self.testing.session else { return };
        let (steps, length) = (s.steps.len(), s.length());
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        ui.horizontal_centered(|ui| {
            ui.add_space(12.0);
            let (dot, _) = ui.allocate_exact_size(vec2(9.0, 9.0), egui::Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.5, p.accent);
            ui.label(RichText::new(tl("Test session")).font(semibold(13.5)));
            fixed_label(ui, 38.0, RichText::new(ago(length)).color(p.muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(12.0);
                if primary_button(ui, tl("Finish")).on_hover_text(tl("End the session and make the report")).clicked() {
                    self.finish_session();
                }
                if ui.button(count(steps, "step")).on_hover_text(tl("Look at the steps so far")).clicked() {
                    self.dialog = Some(Dialog::Session);
                }
                let mut verdict = None;
                for (glyph, name, color, v) in [(icon::X, tl("Failed"), p.error, Verdict::Failed), (icon::CHECK, tl("Passed"), p.green, Verdict::Passed)] {
                    let mut job = egui::text::LayoutJob::default();
                    let body = egui::FontId::proportional(13.5);
                    job.append(glyph, 0.0, egui::TextFormat::simple(body.clone(), color));
                    job.append(name, 7.0, egui::TextFormat::simple(body, p.ink));
                    if ui.button(job).clicked() {
                        verdict = Some(v);
                    }
                }
                let hint = tl("What did you just do? Enter adds a note");
                let r = ui.add(TextEdit::singleline(&mut self.testing.step).hint_text(hint).margin(Margin::symmetric(10, 5)).desired_width(ui.available_width() - 8.0));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    verdict = Some(Verdict::Note);
                }
                if let Some(v) = verdict {
                    self.add_step(v);
                    r.request_focus();
                }
            });
        });
    }

    pub(super) fn session_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let Some(mut s) = self.testing.session.take() else {
            return blank(ui, icon::CLIPBOARD_TEXT, tl("No test session"), tl("Start one from the Test menu."));
        };
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut s.name).hint_text(tl("Name of the test")).margin(Margin::symmetric(10, 6)).desired_width(ui.available_width() - 4.0));
        });
        let (flows, crashes) = self.evidence(&s);
        let failed = flows.iter().filter(|f| f.is_error()).count();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            muted(ui, human_duration(s.length()));
            ui.label(count(flows.len(), "request"));
            if failed > 0 {
                ui.label(RichText::new(tr!("{} failed", failed)).color(p.error));
            }
            if !crashes.is_empty() {
                ui.label(RichText::new(count(crashes.len(), "crash")).color(p.error));
            }
            let facts = session_serial(&s).and_then(|x| self.view.facts.get(&x)).and_then(|f| f.first());
            if let Some((_, app)) = facts {
                ui.add(egui::Label::new(RichText::new(app).color(p.muted)).truncate());
            }
        });
        ui.add_space(6.0);
        let mut remove = None;
        let room = ui.available_height() - 44.0;
        egui::ScrollArea::vertical().auto_shrink(false).max_height(room).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            if s.steps.is_empty() {
                blank(ui, icon::LIST_CHECKS, tl("No steps yet"), tl("The report still lists every request and crash. Steps make it easier to follow."));
            }
            for (i, step) in s.steps.iter_mut().enumerate() {
                ui.push_id(step.id, |ui| {
                    ui.horizontal(|ui| {
                        let size = vec2(44.0, 64.0);
                        match self.testing.pictures.get(&step.id) {
                            Some(t) => {
                                let fit = t.resolution_vec2() * (size / t.resolution_vec2()).min_elem();
                                ui.allocate_ui_with_layout(size, egui::Layout::centered_and_justified(egui::Direction::TopDown), |ui| {
                                    ui.add(egui::Image::new((t.id(), fit)).corner_radius(4)).on_hover_ui(|ui| {
                                        ui.add(egui::Image::new((t.id(), t.resolution_vec2() * (460.0 / t.resolution_vec2().y).min(1.0))));
                                    });
                                });
                            }
                            None => {
                                let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                                ui.painter().rect_filled(r, 4, p.raised);
                                ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, icon::IMAGE, egui::FontId::proportional(16.0), p.muted);
                            }
                        }
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                muted(ui, format!("{}.", i + 1));
                                ui.add(TextEdit::singleline(&mut step.text).margin(Margin::symmetric(8, 5)).desired_width(ui.available_width() - 36.0));
                                if icon_button(ui, icon::TRASH, tl("Remove this step")).clicked() {
                                    remove = Some(i);
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(20.0);
                                segmented(ui, &mut step.verdict, &[(Verdict::Note, tl("Note")), (Verdict::Passed, tl("Passed")), (Verdict::Failed, tl("Failed"))]);
                                muted(ui, clock(step.at));
                            });
                        });
                    });
                    ui.add_space(6.0);
                });
            }
        });
        if let Some(i) = remove {
            s.steps.remove(i);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary_button(ui, tl("Save report")).on_hover_text(tl("One HTML page with steps, pictures, requests and crashes. Opens in any browser")).clicked() {
                let page = self.with_evidence(&s, &flows, &crashes, html);
                match save_file(&format!("{}.html", file_safe(&s.name)), page.as_bytes()) {
                    Some(Ok(())) => self.toast(false, tl("Report saved. Tokens and passwords are hidden, other data is not")),
                    Some(Err(e)) => self.toast(true, tr!("Could not save: {}", e)),
                    None => {}
                }
            }
            if ui.button(tl("Copy for a ticket")).on_hover_text(tl("Markdown without pictures")).clicked() {
                let text = self.with_evidence(&s, &flows, &crashes, markdown);
                copy(ui, text);
                self.toast(false, tl("Copied. Tokens and passwords are hidden"));
            }
            if ui.button(tl("Save requests (HAR)")).on_hover_text(tl("To compare with a later version. It includes tokens")).clicked()
                && let Some(Err(e)) = save_file(&format!("{}.har", file_safe(&s.name)), crate::har::export(&flows).to_string().as_bytes())
            {
                self.toast(true, tr!("Could not save: {}", e));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if s.ended.is_none() {
                    if ui.button(tl("Finish")).clicked() {
                        s.ended = Some(OffsetDateTime::now_utc());
                    }
                } else if ui.button(tl("Continue testing")).clicked() {
                    s.ended = None;
                    self.dialog = None;
                }
            });
        });
        self.testing.session = Some(s);
    }

    fn evidence(&self, s: &Session) -> (Vec<Arc<Flow>>, Vec<Arc<Crash>>) {
        let store = self.store.lock();
        let flows = store.flows().filter(|f| s.covers(f) && f.source.key.as_ref() != crate::proxy::API_SOURCE && f.source.kind != SourceKind::Imported).cloned().collect();
        (flows, store.crashes.iter().filter(|c| s.covers_crash(c)).cloned().collect())
    }

    fn with_evidence(&self, s: &Session, flows: &[Arc<Flow>], crashes: &[Arc<Crash>], make: fn(&Session, &Evidence) -> String) -> String {
        let mut facts = session_serial(s).and_then(|x| self.view.facts.get(&x)).cloned().unwrap_or_default();
        if let Some(d) = session_serial(s).and_then(|x| self.view.conditions_changed.contains(&x).then(|| self.view.conditions.get(&x)).flatten()) {
            facts.push((tl("Test settings").into(), describe(d)));
        }
        let date = local_time(s.started.unix_timestamp()).unwrap_or_default();
        make(s, &Evidence { facts: &facts, flows, crashes, clock: &|t| clock(t), date })
    }

    /// Takes over what arrived from the devices.
    pub(super) fn testing_news(&mut self, ctx: &egui::Context, pictures: Vec<(u64, bytes::Bytes)>, crashes: Vec<Arc<Crash>>, recording: Option<std::path::PathBuf>) {
        for (step, jpeg) in pictures {
            if let Ok(img) = image::load_from_memory(&jpeg) {
                let img = img.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let image = egui::ColorImage::from_rgba_unmultiplied(size, &img);
                self.testing.pictures.insert(step, ctx.load_texture(format!("step-{step}"), image, egui::TextureOptions::LINEAR));
            }
            if let Some(s) = self.testing.session.as_mut().and_then(|s| s.steps.iter_mut().find(|s| s.id == step)) {
                s.picture = Some(jpeg);
            }
        }
        if let Some(c) = crashes.last()
            && self.testing.crashes.last().is_none_or(|l| !Arc::ptr_eq(l, c))
        {
            log::info!("{:?} of {}", c.kind, c.app);
            self.show_toast(true, tr!("{} of {}: {}", c.kind.label(), c.app, c.title.chars().take(140).collect::<String>()));
        }
        self.testing.crashes = crashes;
        if let Some(from) = recording {
            // A dialog in the middle of a frame is fine: it was asked for a moment ago.
            if let Some(to) = rfd::FileDialog::new().set_file_name("screen.mp4").save_file() {
                match std::fs::copy(&from, to) {
                    Ok(_) => self.toast(false, tl("Video saved")),
                    Err(e) => self.toast(true, tr!("Could not save the video: {}", e)),
                }
            }
            let _ = std::fs::remove_file(from);
        }
    }

    // -- Crashes ------------------------------------------------------------------------

    pub(super) fn open_crash(&mut self, i: usize) {
        self.testing.crash = i;
        self.dialog = Some(Dialog::Crash);
    }

    pub(super) fn crash_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let all = self.testing.crashes.clone();
        let Some(c) = all.get(self.testing.crash.min(all.len().saturating_sub(1))).cloned() else {
            return blank(ui, icon::BUG, tl("No crashes"), tl("Crashes and freezes of apps on your devices appear here."));
        };
        let before: Vec<Arc<Flow>> = {
            let store = self.store.lock();
            let mut l: Vec<_> = store.flows().rev().filter(|f| f.source.key == c.source && f.started <= c.at && f.method != "CONNECT").take(5).cloned().collect();
            l.reverse();
            l
        };
        ui.horizontal(|ui| {
            pill(ui, c.kind.label(), p.error);
            muted(ui, format!("{}   {}", clock(c.at), c.device));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if all.len() > 1 {
                    let i = self.testing.crash;
                    if ui.add_enabled(i + 1 < all.len(), egui::Button::new(icon::CARET_RIGHT)).on_hover_text(tl("Next crash")).clicked() {
                        self.testing.crash += 1;
                    }
                    muted(ui, of(i + 1, all.len()));
                    if ui.add_enabled(i > 0, egui::Button::new(icon::CARET_LEFT)).on_hover_text(tl("Previous crash")).clicked() {
                        self.testing.crash -= 1;
                    }
                }
                if ui.button(tl("Copy for a ticket")).clicked() {
                    let mut s = Session::new(tr!("{} of {}", c.kind.label(), c.app), Some(c.source.clone()));
                    s.started = before.first().map_or(c.at, |f| f.started);
                    s.ended = Some(c.at);
                    let text = self.with_evidence(&s, &before, std::slice::from_ref(&c), markdown);
                    copy(ui, text);
                    self.toast(false, tl("Copied, with the requests before it"));
                }
            });
        });
        ui.add(egui::Label::new(RichText::new(&c.title).font(semibold(15.0))).wrap().selectable(true));
        muted(ui, c.place().map_or_else(|| c.app.clone(), |at| tr!("{}   in {}", c.app, at)));
        ui.add_space(6.0);
        let mut open = None;
        if !before.is_empty() {
            title(ui, tl("Requests before it"));
            ui.spacing_mut().item_spacing.y = 1.0;
            for f in &before {
                ui.horizontal(|ui| {
                    fixed_label(ui, 92.0, RichText::new(clock(f.started)).color(p.muted).size(12.5));
                    ui.scope(|ui| {
                        ui.set_width(46.0);
                        match f.status {
                            Some(s) => status_text(ui, s),
                            None => drop(ui.label(RichText::new(icon::WARNING_CIRCLE).color(p.error))),
                        }
                    });
                    if ui.add(egui::Button::new(format!("{} {}", f.method, f.path)).frame(false).truncate()).on_hover_text(tl("Show this request")).clicked() {
                        open = Some(f.id);
                    }
                });
            }
            ui.add_space(6.0);
        }
        ui.spacing_mut().item_spacing.y = 4.0;
        egui::Frame::new().fill(p.ground).corner_radius(6).inner_margin(10).show(ui, |ui| {
            egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                let own: String = c.app.split('.').take(2).collect::<Vec<_>>().join(".");
                let mut job = egui::text::LayoutJob::default();
                for l in c.text.lines() {
                    // The app's own lines are where to start reading.
                    let ours = own.len() > 3 && l.trim_start().strip_prefix("at ").is_some_and(|r| r.starts_with(&own));
                    let color = if ours { p.accent } else if l.trim_start().starts_with("at ") { p.muted } else { p.ink };
                    job.append(&format!("{}\n", l.replace('\t', "    ")), 0.0, egui::TextFormat::simple(mono(12.5), color));
                }
                job.wrap.max_width = f32::INFINITY;
                ui.add(egui::Label::new(job).extend().selectable(true));
            });
        });
        if open.is_some() {
            self.dialog = None;
            self.in_client = false;
            self.select(open);
            self.scroll_to_selected = true;
        }
    }

    // -- Test settings of a phone -------------------------------------------------------

    pub(super) fn open_conditions(&mut self, serial: &str) {
        self.testing.device = serial.to_owned();
        self.testing.clear_asked = false;
        self.hub.load_conditions(serial);
        self.dialog = Some(Dialog::Conditions);
    }

    pub(super) fn conditions_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let serial = self.testing.device.clone();
        let Some(d) = self.view.devices.iter().find(|d| d.serial == serial).cloned() else {
            return blank(ui, icon::DEVICE_MOBILE, tl("The phone is gone"), tl("Plug it in again to continue."));
        };
        muted(ui, tr!("Try your app on {} as other people see it. Everything is put back when you reset it or close Tapline.", d.name));
        let Some(now) = self.view.conditions.get(&serial).cloned() else {
            ui.horizontal(|ui| {
                ui.spinner();
                muted(ui, tl("Reading the settings"));
            });
            return;
        };
        let get = |k: &str| now.get(k).map_or("", String::as_str);
        ui.add_space(8.0);
        let row = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
            // Its own id: the sliding markers would share their position otherwise.
            ui.push_id(name, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(34.0);
                    fixed_label(ui, 170.0, RichText::new(name));
                    add(ui);
                });
            });
        };
        let mut set: Option<Vec<(&'static str, &'static str)>> = None;
        row(ui, tl("Appearance"), &mut |ui| {
            let mut dark = get("dark") == "yes";
            if segmented(ui, &mut dark, &[(false, tl("Light")), (true, tl("Dark"))]) {
                set = Some(vec![("dark", if dark { "yes" } else { "no" })]);
            }
        });
        row(ui, tl("Text size"), &mut |ui| {
            let size: f32 = get("font").parse().unwrap_or(1.0);
            const SIZES: [(&str, &str); 4] = [("0.85", "Small"), ("1.0", "Normal"), ("1.3", "Large"), ("2.0", "Largest")];
            let mut at = SIZES.iter().position(|s| s.0.parse() == Ok(size)).unwrap_or(9);
            if segmented(ui, &mut at, &[(0, tl("Small")), (1, tl("Normal")), (2, tl("Large")), (3, tl("Largest"))]) {
                set = Some(vec![("font", SIZES[at].0)]);
            }
        });
        const MOTION: [&str; 3] = ["window_anim", "transition_anim", "animator"];
        let moving = MOTION.iter().any(|k| get(k).parse::<f32>().unwrap_or(1.0) > 0.0);
        let mut toggle = |ui: &mut Ui, name: &'static str, on: bool, keys: &[&'static str], values: [&'static str; 2]| {
            row(ui, name, &mut |ui| {
                if switch(ui, on, name).clicked() {
                    set = Some(keys.iter().map(|k| (*k, values[!on as usize])).collect());
                }
            });
        };
        toggle(ui, tl("Animations"), moving, &MOTION, ["0", "1"]);
        toggle(ui, tl("Show touches"), get("touches") == "1", &["touches"], ["0", "1"]);
        if now.contains_key("airplane") {
            toggle(ui, tl("Airplane mode"), get("airplane") == "enable", &["airplane"], ["disable", "enable"]);
        }
        if let Some(values) = set {
            self.hub.set_conditions(&serial, &values);
        }
        ui.add_space(8.0);
        section(ui, tl("The app on screen"));
        ui.horizontal_wrapped(|ui| {
            if ui.button(tl("End it in the background")).on_hover_text(tl("As Android does when memory runs low. When the app opens again, the same screen and input should be there")).clicked() {
                self.hub.end_in_background(&serial);
            }
            if ui.button(tl("Restart it")).clicked() {
                self.hub.restart_app(&serial);
            }
            if self.testing.clear_asked {
                let sure = RichText::new(tl("Really delete its data and sign out?")).color(p.error);
                if ui.button(sure).clicked() {
                    self.testing.clear_asked = false;
                    self.hub.clear_app(&serial);
                }
                if ui.button(tl("Keep")).clicked() {
                    self.testing.clear_asked = false;
                }
            } else if ui.button(tl("Clear its data")).on_hover_text(tl("Like a fresh installation")).clicked() {
                self.testing.clear_asked = true;
            }
        });
        section(ui, tl("Screen"));
        ui.horizontal(|ui| {
            self.record_button(ui, &serial);
            if ui.button(tl("Copy screenshot")).clicked() {
                self.hub.screenshot(&serial);
            }
        });
        if self.view.conditions_changed.contains(&serial) {
            ui.add_space(12.0);
            if primary_button(ui, tl("Put everything back")).clicked() {
                self.hub.reset_conditions(&serial);
            }
        }
    }

    fn record_button(&mut self, ui: &mut Ui, serial: &str) {
        let since = self.view.recording.get(serial).map(|t| t.elapsed());
        let label = match since {
            Some(t) => {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                RichText::new(tr!("{}  Stop recording  {}", icon::STOP, ago(t))).color(palette(ui).error)
            }
            None => RichText::new(tl("Record the screen")),
        };
        if ui.button(label).on_hover_text(tl("Up to 3 minutes. Asks where to save the video when it ends")).clicked() {
            self.hub.toggle_recording(serial);
        }
    }

    /// Below a device in the sidebar: what a test left running, and crashes.
    pub(super) fn device_news(&mut self, ui: &mut Ui, serial: &str, key: &str) {
        let p = palette(ui);
        let of_device = self.testing.crashes.iter().filter(|c| c.source.as_ref() == key).count();
        if of_device > 0 && ui.link(RichText::new(format!("{}  {}", icon::BUG, count(of_device, "crash"))).color(p.error)).clicked() {
            let last = self.testing.crashes.iter().rposition(|c| c.source.as_ref() == key).unwrap_or(0);
            self.open_crash(last);
        }
        if self.view.recording.contains_key(serial) {
            self.record_button(ui, serial);
        }
        if self.view.conditions_changed.contains(serial) && ui.link(RichText::new(tr!("{}  Test settings are on", icon::SLIDERS_HORIZONTAL)).color(p.violet)).clicked() {
            self.open_conditions(serial);
        }
    }

    // -- Checks -------------------------------------------------------------------------

    /// Applies changed checks to what was captured already.
    fn check_again(&self) {
        let (store, list) = (self.store.clone(), self.settings.checks.clone());
        self.rt.spawn_blocking(move || {
            let flows: Vec<Arc<Flow>> = store.lock().flows().cloned().collect();
            for f in flows {
                let now = broken(&list, &f);
                if now != f.broken {
                    store.lock().update(f.id, |f| f.broken = now);
                }
            }
        });
    }

    /// The host of the open request, or the busiest one.
    fn usual_host(&self) -> String {
        let flow = self.selected_flow().or_else(|| {
            let busiest = self.hosts.iter().max_by_key(|h| h.count)?;
            self.rows.iter().find(|f| f.host == busiest.host).cloned()
        });
        // From the address, which also has the port.
        let host = flow.as_ref().and_then(|f| f.url.split_once("://")?.1.split(['/', '?']).next().map(str::to_owned));
        host.map_or("/".into(), |h| format!("{h}/"))
    }

    pub(super) fn check_from_now_on(&mut self, f: &Flow) {
        let mut w = Watch::new(&crate::ui::dialogs::base_url(f), Part::Status, "", Rule::Below, "400");
        w.method = f.method.clone();
        self.settings.checks.push(w);
        self.dialog = Some(Dialog::Checks);
        self.checks_changed();
    }

    pub(super) fn checks_changed(&mut self) {
        self.apply_settings();
        self.check_again();
    }

    pub(super) fn checks_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        muted(ui, tl("Responses of your apps that break one of these are marked, and count as failed in the list and in reports."));
        ui.add_space(4.0);
        let before = self.settings.checks.clone();
        let vars = Default::default();
        let mut remove = None;
        let room = ui.available_height() - 78.0;
        egui::ScrollArea::vertical().auto_shrink(false).max_height(room).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            if self.settings.checks.is_empty() {
                blank(ui, icon::SEAL_CHECK, tl("No checks yet"), tl("Add one below. \"code is 0\" finds errors that hide behind status 200."));
            }
            for (i, w) in self.settings.checks.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    egui::Frame::new().fill(p.panel).corner_radius(9).inner_margin(10).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if switch(ui, w.enabled, tl("Use this check")).clicked() {
                                w.enabled = !w.enabled;
                            }
                            let methods = ["", "GET", "POST", "PUT", "PATCH", "DELETE"];
                            let mut at = methods.iter().position(|m| *m == w.method).unwrap_or(0);
                            let names: Vec<(usize, &str)> = methods.iter().enumerate().map(|(i, m)| (i, if m.is_empty() { tl("Any method") } else { m })).collect();
                            if choice(ui, "method", &mut at, &names, 104.0) {
                                w.method = methods[at].into();
                            }
                            ui.add(TextEdit::singleline(&mut w.pattern).font(mono(12.5)).hint_text(tl("Part of the address")).margin(Margin::symmetric(8, 5)).desired_width(ui.available_width() - 40.0));
                            if icon_button(ui, icon::TRASH, tl("Remove this check")).clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add_space(46.0);
                            choice(ui, "part", &mut w.check.part, &labels(&Part::ALL), 104.0);
                            let room = ui.available_width() - 104.0;
                            if w.check.part.needs_name() {
                                let hint = if w.check.part == Part::Header { tl("Header name") } else { "data.id" };
                                super::client::fields::field(ui, "name", &mut w.check.name, hint, room * 0.5, &vars);
                            }
                            choice(ui, "rule", &mut w.check.rule, &labels(&Rule::ALL), 84.0);
                            if w.check.rule != Rule::Exists {
                                super::client::fields::field(ui, "value", &mut w.check.value, "", (ui.available_width() - 4.0).max(60.0), &vars);
                            }
                        });
                    });
                });
            }
        });
        if let Some(i) = remove {
            self.settings.checks.remove(i);
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            self.share_menu(ui);
            muted(ui, tl("Add"));
            let at = self.usual_host();
            for (label, part, name, rule, value) in [
                (tl("code is 0"), Part::Json, "code", Rule::Equals, "0"),
                (tl("Status below 400"), Part::Status, "", Rule::Below, "400"),
                (tl("Answers within 1 s"), Part::Time, "", Rule::Below, "1000"),
                (tl("Another one"), Part::Json, "", Rule::Exists, ""),
            ] {
                if ui.button(label).clicked() {
                    self.settings.checks.push(Watch::new(&at, part, name, rule, value));
                }
            }
        });
        let tested = self.rows.iter().filter(|f| f.state == FlowState::Done && self.settings.checks.iter().any(|w| w.applies(f))).count();
        let bad = self.rows.iter().filter(|f| !f.broken.is_empty()).count();
        ui.horizontal(|ui| {
            if bad > 0 {
                ui.label(RichText::new(tr!("{} did not pass", count(bad, "response"))).color(p.error));
                if ui.link(tl("Show them")).clicked() {
                    self.show_only("check:failed".into());
                }
            } else if tested > 0 {
                ui.label(RichText::new(tr!("{}  {} checked, all fine", icon::CHECK, count(tested, "response"))).color(p.green));
            } else if !self.settings.checks.is_empty() && self.total > 0 {
                muted(ui, tl("No request in the list has such an address"));
            }
        });
        if self.settings.checks != before {
            self.checks_changed();
        }
    }

    // -- Playback -----------------------------------------------------------------------

    fn play(&mut self, flows: &[Arc<Flow>], name: String) {
        let playback = Playback::new(flows.iter(), self.testing.strict);
        if playback.count == 0 {
            return self.toast(true, tl("There is no complete response to play back"));
        }
        self.testing.playing = name;
        self.settings.playback = Some(Arc::new(playback));
        self.apply_settings();
    }

    pub(super) fn stop_playback(&mut self) {
        self.settings.playback = None;
        self.apply_settings();
        self.toast(false, tl("Playback stopped. The app talks to its server again"));
    }

    fn read_har(&mut self) -> Option<(String, Vec<Arc<Flow>>)> {
        let path = rfd::FileDialog::new().add_filter("HAR", &["har", "json"]).pick_file()?;
        let engine = self.engine.clone();
        let read = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| crate::har::import(&t, || engine.next_id()));
        match read {
            Ok(f) => Some((path.file_name().unwrap_or_default().to_string_lossy().into_owned(), f.into_iter().map(Arc::new).collect())),
            Err(e) => {
                self.toast(true, tr!("Could not open the file: {}", e));
                None
            }
        }
    }

    pub(super) fn playback_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.add(egui::Label::new(RichText::new(tl("The app gets the responses that were recorded, in the same order. Good for a demo, for work while the server is down, and for testing the same data again and again.")).color(p.muted)).wrap());
        ui.add_space(10.0);
        if let Some(on) = self.settings.playback.clone() {
            egui::Frame::new().fill(p.violet.gamma_multiply(0.14)).corner_radius(9).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::PLAY_CIRCLE).size(20.0).color(p.violet));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(tr!("Playing back {} from {}", count(on.count, "response"), count(on.endpoints(), "endpoint"))).font(semibold(14.0)));
                        muted(ui, format!("{}. {}", self.testing.playing, if on.strict { tl("Other requests fail") } else { tl("Other requests go to the server") }));
                    });
                });
            });
            ui.add_space(8.0);
            if primary_button(ui, tl("Stop playback")).clicked() {
                self.stop_playback();
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.label(tl("Requests that were not recorded"));
            segmented(ui, &mut self.testing.strict, &[(false, tl("Ask the server")), (true, tl("Fail"))]);
        });
        ui.add_space(10.0);
        let n = self.rows.len();
        ui.horizontal(|ui| {
            let start = ui.add_enabled_ui(n > 0, |ui| primary_button(ui, &tr!("Play back the {} in the list", count(n, "request")))).inner;
            if start.clicked() {
                let rows = self.rows.clone();
                self.play(&rows, tl("Recorded in this window").into());
            }
            if ui.button(tl("Open a recording (HAR)")).clicked()
                && let Some((name, flows)) = self.read_har()
            {
                self.play(&flows, name);
            }
        });
        ui.add_space(4.0);
        muted(ui, tl("To keep a recording for another day: More > Export shown requests (HAR)."));
    }

    // -- Two recordings -----------------------------------------------------------------

    fn compare_captures(&mut self) {
        let Some(b) = &self.testing.before else { return };
        let now: Vec<Arc<Flow>> = self.store.lock().flows().filter(|f| f.id > b.until && f.source.kind != SourceKind::Imported && !self.filter.hosts_off.contains(&f.host)).cloned().collect();
        self.testing.differences = if now.is_empty() { vec![] } else { captures::compare(&b.flows, &now) };
    }

    pub(super) fn captures_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let mut chosen = None;
        let Some(b) = &self.testing.before else {
            ui.add(egui::Label::new(RichText::new(tl("Keep a recording of the old version, use the new version the same way, and see what changed: new and missing calls, fields that are gone, more errors, slower answers.")).color(p.muted)).wrap());
            ui.add_space(12.0);
            title(ui, tl("What was it like before?"));
            ui.horizontal(|ui| {
                let start = ui.add_enabled_ui(!self.rows.is_empty(), |ui| primary_button(ui, &tr!("Use the {} in the list", count(self.rows.len(), "request")))).inner;
                if start.on_hover_text(tl("They are kept, even when you clear the list")).clicked() {
                    chosen = Some((tl("Requests from this window").to_owned(), self.rows.clone(), self.engine.next_id()));
                }
                if ui.button(tl("Open a recording (HAR)")).clicked()
                    && let Some((name, flows)) = self.read_har()
                {
                    chosen = Some((name, flows, 0));
                }
            });
            if let Some((name, flows, until)) = chosen {
                self.testing.before = Some(Before { name, flows, until });
                self.testing.compared = None;
            }
            return;
        };
        let (name, before, until) = (b.name.clone(), b.flows.len(), b.until);
        let after = self.store.lock().flows().filter(|f| f.id > until && f.source.kind != SourceKind::Imported && f.method != "CONNECT").count();
        // Keeps up with new traffic, without doing the work on every frame.
        let due = self.testing.compared.is_none_or(|(n, at)| n != after && at.elapsed() > std::time::Duration::from_secs(1));
        if due {
            self.testing.compared = Some((after, std::time::Instant::now()));
            self.compare_captures();
        } else if self.testing.compared.is_some_and(|(n, _)| n != after) {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
        ui.horizontal(|ui| {
            muted(ui, tr!("Before: {}, {}.   Now: {}.", name, count(before, "request"), count(after, "request")));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tl("Start over")).on_hover_text(tl("Choose another recording as the old one")).clicked() {
                    chosen = Some(Default::default());
                }
            });
        });
        if chosen.is_some() {
            (self.testing.before, self.testing.differences) = (None, vec![]);
            return;
        }
        ui.add_space(6.0);
        if after == 0 {
            return blank(ui, icon::GIT_DIFF, tl("Now use the new version"), tl("Do the same as before. What changed appears here."));
        }
        if self.testing.differences.is_empty() {
            return blank(ui, icon::EQUALS, tl("No differences that matter"), tl("The same endpoints, fields and speed as before."));
        }
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            let mut last = "";
            for d in &self.testing.differences {
                if d.endpoint != last {
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(&d.endpoint).font(mono(13.0))).truncate());
                    last = &d.endpoint;
                }
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    let (glyph, color) = match d.weight {
                        Weight::Serious => (icon::WARNING_CIRCLE, p.error),
                        Weight::Notable => (icon::WARNING, p.warn),
                        Weight::Info => (icon::INFO, p.muted),
                    };
                    ui.label(RichText::new(glyph).color(color).size(15.0));
                    let both = d.old.is_some() && d.new.is_some();
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width() - 110.0);
                        ui.add(egui::Label::new(&d.text).wrap().selectable(true));
                    });
                    if both {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.link(tl("Side by side")).clicked() {
                                open = d.old.clone().zip(d.new.clone());
                            }
                        });
                    }
                });
            }
        });
        if let Some((a, b)) = open {
            self.open_compare_ordered(a, b);
        }
    }
}

fn session_serial(s: &Session) -> Option<String> {
    s.source.as_ref()?.strip_prefix("android:").map(str::to_owned)
}

fn describe(c: &crate::sources::android::Conditions) -> String {
    let get = |k: &str| c.get(k).map_or("", String::as_str);
    let mut out = vec![if get("dark") == "yes" { tl("dark") } else { tl("light") }.to_owned(), tr!("text size {}", get("font"))];
    if get("animator").parse::<f32>() == Ok(0.0) {
        out.push(tl("no animations").into());
    }
    if get("airplane") == "enable" {
        out.push(tl("airplane mode").into());
    }
    out.join(", ")
}

fn file_safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || " ._-".contains(c) { c } else { ' ' }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty() { tl("Test session").into() } else { s }
}
