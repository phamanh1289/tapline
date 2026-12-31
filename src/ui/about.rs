//! Version, updates, the log, and removing Tapline.

use super::App;
use super::theme::{palette, semibold};
use super::widgets::*;
use crate::i18n::{tl, tr};
use crate::net::Progress;
use crate::update::{self, Release};
use egui::{RichText, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
enum Step {
    #[default]
    Idle,
    Checking,
    Latest,
    Available(Release),
    Getting(Release, Arc<Progress>),
    /// In place. A restart runs it.
    Ready(Release),
    Failed(String),
}

#[derive(Default)]
pub struct About {
    step: Arc<Mutex<Step>>,
    checked: Option<Instant>,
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

const EVERY: Duration = Duration::from_secs(6 * 3600);

impl App {
    /// Looks for a new version now and then, without a word when that fails.
    pub(super) fn update_work(&mut self) {
        if self.settings.check_updates && self.about.checked.is_none() {
            // Nothing else may cause a frame at that moment.
            self.ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self.settings.check_updates && self.opened.elapsed() > Duration::from_secs(3) && self.about.checked.is_none_or(|t| t.elapsed() > EVERY) {
            self.check_update(true);
        }
    }

    fn check_update(&mut self, quiet: bool) {
        self.about.checked = Some(Instant::now());
        if matches!(*self.about.step.lock(), Step::Checking | Step::Available(_) | Step::Getting(..) | Step::Ready(_)) {
            return;
        }
        *self.about.step.lock() = Step::Checking;
        let (step, ctx) = (self.about.step.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let new = match update::check().await {
                Ok(Some(r)) => Step::Available(r),
                Ok(None) => Step::Latest,
                Err(e) => {
                    log::info!("no answer about updates: {e}");
                    if quiet { Step::Idle } else { Step::Failed(e) }
                }
            };
            *step.lock() = new;
            ctx.request_repaint();
        });
    }

    fn get_update(&mut self, r: Release) {
        // Where Tapline may not replace itself, the page of the release has the file.
        let Some(app) = update::installed_app().filter(|_| cfg!(target_os = "macos")) else {
            return self.ctx.open_url(egui::OpenUrl::new_tab(format!("{}/releases/latest", update::PAGE)));
        };
        let progress = Arc::new(Progress::default());
        *self.about.step.lock() = Step::Getting(r.clone(), progress.clone());
        let (step, ctx) = (self.about.step.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let out = update::install(&r, &app, &progress).await;
            if let Err(e) = &out {
                log::warn!("update to {} failed: {e}", r.version);
            }
            *step.lock() = out.map_or_else(Step::Failed, |()| Step::Ready(r));
            ctx.request_repaint();
        });
    }

    /// The version in the status bar, which turns into a button when there is a newer one.
    pub(super) fn version_button(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let step = self.about.step.lock().clone();
        let text = match &step {
            Step::Available(r) => RichText::new(tr!("{}  Update to {}", icon::ARROW_CIRCLE_UP, r.version)).color(p.accent).font(semibold(12.0)),
            Step::Getting(..) => RichText::new(tl("Getting the update")).color(p.accent),
            Step::Ready(_) => RichText::new(tl("Restart to update")).color(p.accent).font(semibold(12.0)),
            _ => RichText::new(update::VERSION).color(p.muted),
        };
        if ui.add(egui::Button::new(text).frame(false)).on_hover_text(tl("About Tapline")).clicked() {
            self.dialog = Some(super::Dialog::About);
        }
    }

    pub(super) fn about_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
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
        let step = self.about.step.lock().clone();
        match step {
            Step::Idle | Step::Latest => {
                ui.horizontal(|ui| {
                    if matches!(step, Step::Latest) {
                        ui.label(RichText::new(tr!("{}  This is the newest version", icon::CHECK)).color(p.green));
                    }
                    if ui.button(tl("Look for updates")).clicked() {
                        *self.about.step.lock() = Step::Idle;
                        self.check_update(false);
                    }
                });
            }
            Step::Checking => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                    ui.label(tl("Looking for updates"));
                });
            }
            Step::Available(r) => {
                ui.label(RichText::new(tr!("Version {} is ready to install", r.version)).font(semibold(14.0)));
                if !r.notes().is_empty() {
                    egui::ScrollArea::vertical().max_height(110.0).auto_shrink([false, true]).show(ui, |ui| ui.add(egui::Label::new(r.notes()).wrap()));
                }
                ui.add_space(4.0);
                let free = !self.about.is_removing();
                if ui.add_enabled_ui(free, |ui| primary_button(ui, tl("Get the update"))).inner.clicked() {
                    self.get_update(r);
                }
            }
            Step::Getting(r, progress) => {
                ui.label(tr!("Getting version {}", r.version));
                progress_bar(ui, progress.share());
            }
            Step::Ready(r) => {
                ui.label(RichText::new(tr!("Version {} is installed", r.version)).font(semibold(14.0)));
                muted(ui, tl("It runs after a restart, which clears the captured requests."));
                if primary_button(ui, tl("Restart now")).clicked() {
                    if let Some(app) = update::installed_app() {
                        update::reopen_after_exit(&app);
                    }
                    self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Step::Failed(e) => {
                ui.add(egui::Label::new(RichText::new(e).color(p.error)).wrap());
                ui.horizontal(|ui| {
                    if ui.button(tl("Try again")).clicked() {
                        *self.about.step.lock() = Step::Idle;
                        self.check_update(false);
                    }
                    if ui.link(tl("Open the download page")).clicked() {
                        self.ctx.open_url(egui::OpenUrl::new_tab(format!("{}/releases/latest", update::PAGE)));
                    }
                });
            }
        }
        if check(ui, &mut self.settings.check_updates, tl("Look for updates by itself")).changed() {
            self.apply_settings();
        }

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
                let idle = !matches!(*self.about.step.lock(), Step::Getting(..));
                if ui.add_enabled(idle, egui::Button::new(tl("Remove Tapline from this computer"))).clicked() {
                    *self.about.removing.lock() = Removing::Ask;
                }
            }
            Removing::Ask => {
                text(ui, tl("This deletes the app, its settings, rules, collections, browser windows and certificate. Phones and the system proxy get their own settings back first. A certificate that you installed on a phone stays until you remove it there.").into());
                ui.horizontal(|ui| {
                    let idle = !matches!(*self.about.step.lock(), Step::Getting(..));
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

/// Fills from the left, or shows a spinner while the size is unknown.
pub(super) fn progress_bar(ui: &mut Ui, share: Option<f32>) {
    let p = palette(ui);
    let Some(share) = share else {
        ui.add(egui::Spinner::new().size(15.0).color(p.accent));
        return;
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width().min(320.0), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, p.hover);
    ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, vec2(rect.width() * share, rect.height())), 3, p.accent);
    ui.ctx().request_repaint_after(Duration::from_millis(100));
}
