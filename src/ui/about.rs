//! Version, the log, sharing rules, and removing Tapline.

use super::App;
use super::theme::{palette, semibold};
use super::widgets::*;
use crate::i18n::{tl, tr};
use crate::update;
use egui::{RichText, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Default)]
pub struct About {
    removing: Arc<Mutex<Removing>>,
}

/// Removing Tapline, while its window stays open to tell how it went.
#[derive(Clone, Default)]
enum Removing {
    #[default]
    No,
    /// The question before it is open.
    Ask,
    Working,
    /// These still have settings from Tapline.
    Owes(Vec<String>),
    /// Everything is gone, except for these files.
    Done(Vec<PathBuf>),
}

impl About {
    /// From here on Tapline is only good for quitting, so its window stays in front.
    pub(super) fn is_removing(&self) -> bool {
        matches!(*self.removing.lock(), Removing::Working | Removing::Owes(_) | Removing::Done(_))
    }

    /// Lets a removal that is under way come to its end.
    pub(super) fn wait(&self, rt: &tokio::runtime::Runtime) {
        rt.block_on(async {
            // As long as the Mac may ask for a password.
            for _ in 0..2000 {
                if !matches!(*self.removing.lock(), Removing::Working) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
    }

    pub(super) fn is_removed(&self) -> bool {
        matches!(*self.removing.lock(), Removing::Done(_))
    }
}

impl App {
    pub(super) fn about_ui(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
            brand_mark(ui, rect, 1.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(tr!("Tapline {}", update::VERSION)).font(semibold(17.0)));
                muted(ui, tl("See, change and test what your apps send."));
            });
        });
        ui.add_space(8.0);
        section(ui, tl("Updates"));
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.about.is_removing(), egui::Button::new(tl("Updates and what is new"))).clicked() {
                self.open_update();
            }
        });

        section(ui, tl("Something does not work?"));
        muted(ui, tl("The log tells what Tapline did, such as connecting a phone. It has no requests, tokens or passwords."));
        ui.horizontal(|ui| {
            if ui.button(tl("Save log")).clicked() {
                let text = self.log_text();
                if let Some(Err(e)) = super::save_file(&format!("tapline-{}-log.txt", update::VERSION), text.as_bytes()) {
                    self.toast(true, tr!("Could not save: {}", e));
                }
            }
            if ui.button(tl("Report a problem")).on_hover_text(tl("Opens GitHub. Everyone can read what you write there")).clicked() {
                self.ctx.open_url(egui::OpenUrl::new_tab(format!("{}/issues/new", update::PAGE)));
            }
        });

        section(ui, tl("Remove Tapline"));
        self.remove_ui(ui);
    }

    fn remove_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let text = |ui: &mut Ui, t: String| ui.add(egui::Label::new(t).wrap());
        let now = self.about.removing.lock().clone();
        match now {
            Removing::No => {
                let idle = !self.updates.is_installing();
                if ui.add_enabled(idle, egui::Button::new(tl("Remove Tapline from this computer"))).clicked() {
                    *self.about.removing.lock() = Removing::Ask;
                }
            }
            Removing::Ask => {
                text(ui, tl("This deletes the app, its settings, rules, collections, browser windows and certificate. Phones and the system proxy get their own settings back first. A certificate that you installed on a phone stays until you remove it there.").into());
                ui.horizontal(|ui| {
                    let idle = !self.updates.is_installing();
                    if ui.add_enabled(idle, egui::Button::new(RichText::new(tl("Delete everything")).color(p.error))).clicked() {
                        self.remove(false);
                    }
                    if ui.button(tl("Keep")).clicked() {
                        *self.about.removing.lock() = Removing::No;
                    }
                });
            }
            Removing::Working => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                    ui.label(tl("Putting settings back and deleting"));
                });
            }
            Removing::Owes(names) => {
                ui.add(egui::Label::new(RichText::new(tr!("Nothing was deleted yet. These still have settings from Tapline: {}. Connect the phone and try again.", names.join(", "))).color(p.warn)).wrap());
                ui.horizontal(|ui| {
                    if ui.button(tl("Try again")).clicked() {
                        self.hub.shut_down_again();
                        self.remove(false);
                    }
                    if ui.button(RichText::new(tl("Delete anyway")).color(p.error)).clicked() {
                        self.remove(true);
                    }
                    if ui.button(tl("Quit without deleting")).clicked() {
                        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            }
            Removing::Done(left) => {
                if left.is_empty() {
                    text(ui, tl("Tapline is removed.").into());
                } else {
                    let names: Vec<String> = left.iter().map(|p| p.display().to_string()).collect();
                    text(ui, tr!("Almost everything is removed. Delete these yourself:\n{}", names.join("\n")));
                }
                if primary_button(ui, tl("Quit")).clicked() {
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Puts everything back and then deletes. Without `anyway` it stops when something could not be put back.
    fn remove(&mut self, anyway: bool) {
        *self.about.removing.lock() = Removing::Working;
        let (hub, dir, removing, ctx) = (self.hub.clone(), self.dir.clone(), self.about.removing.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            hub.shut_down().await;
            let owes = hub.owes();
            let next = if owes.is_empty() || anyway {
                hub.browsers_ended().await;
                Removing::Done(crate::uninstall::run(&dir, update::installed_app().as_deref()).await)
            } else {
                Removing::Owes(owes)
            };
            *removing.lock() = next;
            ctx.request_repaint();
        });
    }

    /// The log, with what is needed to understand it on top.
    fn log_text(&self) -> String {
        let system = if cfg!(target_os = "macos") {
            self.rt.block_on(crate::sources::cmd::run(std::path::Path::new("/usr/bin/sw_vers"), &["-productVersion"])).unwrap_or_default()
        } else {
            String::new()
        };
        let mut out = format!("Tapline {}, {} {} {}\n", update::VERSION, std::env::consts::OS, system.trim(), std::env::consts::ARCH);
        out += &format!("adb: {}\n", self.view.adb.as_ref().map_or("not found".into(), |p| p.display().to_string()));
        if let Some(e) = &self.view.adb_error {
            out += &format!("adb error: {e}\n");
        }
        for d in &self.view.devices {
            out += &format!("device: {}, Android {}, {}, {:?}, certificate {:?}\n", d.name, d.android, d.status, d.link, d.cert);
        }
        for b in &self.view.browsers {
            out += &format!("browser: {}, {:?}\n", b.name, b.link);
        }
        let s = &self.settings;
        out += &format!(
            "settings: port {}, network {}, untrusted servers {}, debug apps {}, let through {}, throttle {:?}, playback {}, rules {}, checks {}, hosts off {}\n\n",
            s.port, s.allow_lan, s.accept_invalid_certs, s.trust_debug_apps, s.auto_bypass, s.throttle, s.playback.is_some(),
            s.rules.iter().filter(|r| r.enabled).count(), s.checks.len(), s.hosts_off.len()
        );
        out + &crate::logs::read(&self.dir)
    }

    /// Menu to give rules and checks to someone else, or to take theirs.
    pub(super) fn share_menu(&mut self, ui: &mut Ui) {
        let r = icon_button(ui, icon::SHARE_NETWORK, tl("Share rules and checks"));
        egui::Popup::menu(&r).show(|ui| {
            ui.set_min_width(210.0);
            let some = !self.settings.rules.is_empty() || !self.settings.checks.is_empty();
            if ui.add_enabled(some, egui::Button::new(tl("Export rules and checks"))).clicked() {
                let text = crate::share::export(&self.settings.rules, &self.settings.checks);
                match super::save_file("tapline-rules.json", text.as_bytes()) {
                    Some(Ok(())) => self.toast(false, tl("Exported. Check the headers and responses in your rules before you share the file")),
                    Some(Err(e)) => self.toast(true, tr!("Could not save: {}", e)),
                    None => {}
                }
            }
            if ui.button(tl("Import rules and checks")).clicked()
                && let Some(path) = rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file()
            {
                self.import_rules(&path);
            }
        });
    }

    pub(super) fn import_rules(&mut self, path: &std::path::Path) {
        let read = std::fs::read_to_string(path).map_err(|e| e.to_string());
        let s = &mut self.settings;
        match read.and_then(|t| crate::share::import(&t, &mut s.rules, &mut s.checks)) {
            Ok((0, 0)) => self.toast(false, tl("Everything in this file is here already")),
            Ok((rules, checks)) => {
                self.checks_changed();
                self.toast(false, tr!("Added {} rules and {} checks. The rules are off: turn on the ones you need", rules, checks));
            }
            Err(e) => self.toast(true, e),
        }
    }
}
