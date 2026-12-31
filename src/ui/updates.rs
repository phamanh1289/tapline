//! The window with the version in use, the newest one, what changed, and the button to get it.

use super::App;
use super::dialogs::Dialog;
use super::theme::{Palette, palette, semibold};
use super::widgets::*;
use crate::i18n::{count, tl, tr};
use crate::net::Progress;
use crate::update::{self, Changes, Release, VERSION};
use egui::{Margin, RichText, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use parking_lot::Mutex;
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
    /// In place, and about to restart.
    Ready(Release),
    /// The release is kept, so that it can be tried again.
    Failed(String, Option<Release>),
}

#[derive(Default)]
pub struct Updates {
    step: Arc<Mutex<Step>>,
    checked: Option<Instant>,
    /// Set on the first start after an update.
    came_from: Option<String>,
    restarting: bool,
}

impl Updates {
    pub(super) fn is_installing(&self) -> bool {
        matches!(*self.step.lock(), Step::Getting(..) | Step::Ready(_))
    }
}

const EVERY: Duration = Duration::from_secs(6 * 3600);

impl App {
    pub(super) fn open_update(&mut self) {
        self.dialog = Some(Dialog::Update);
        if matches!(*self.updates.step.lock(), Step::Idle) {
            self.check_update(false);
        }
    }

    /// After an update, tells once what is new. `before` is the version that ran last, or
    /// nothing when it did not write that down yet.
    pub(super) fn welcome_update(&mut self, was_here: bool) {
        let before = std::mem::replace(&mut self.settings.last_version, VERSION.into());
        // Going back to an older version is no news.
        if was_here && (before.is_empty() || update::is_newer(VERSION, &before)) {
            self.updates.came_from = Some(before);
            self.dialog = Some(Dialog::Update);
        }
    }

    /// Looks for a new version now and then, without a word when that fails.
    pub(super) fn update_work(&mut self) {
        if matches!(*self.updates.step.lock(), Step::Ready(_)) && !self.has_session() {
            self.restart();
        }
        if !self.settings.check_updates {
            return;
        }
        if self.updates.checked.is_none() {
            // Nothing else may cause a frame at that moment.
            self.ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self.opened.elapsed() > Duration::from_secs(3) && self.updates.checked.is_none_or(|t| t.elapsed() > EVERY) {
            self.check_update(true);
        }
        self.update_unasked();
    }

    /// Clicks the button for scripts/try-mac.sh, which has no hands.
    fn update_unasked(&mut self) {
        let found = match &*self.updates.step.lock() {
            Step::Available(r) => r.clone(),
            _ => return,
        };
        if std::env::var_os("TAPLINE_TRY_UPDATE").is_some() {
            self.dialog = Some(Dialog::Update);
            self.get_update(found);
        }
    }

    fn check_update(&mut self, quiet: bool) {
        self.updates.checked = Some(Instant::now());
        // One that was found earlier may not be the newest any more, so only work in progress is left alone.
        let found = match self.updates.step.lock().clone() {
            Step::Checking | Step::Getting(..) | Step::Ready(_) => return,
            Step::Available(r) => Some(r),
            _ => None,
        };
        if !(quiet && found.is_some()) {
            *self.updates.step.lock() = Step::Checking;
        }
        let (step, ctx) = (self.updates.step.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let new = match (update::check().await, found) {
                (Ok(Some(r)), _) => Step::Available(r),
                (Ok(None), _) => Step::Latest,
                (Err(e), found) => {
                    log::info!("no answer about updates: {e}");
                    match found {
                        Some(r) => Step::Available(r),
                        None if quiet => Step::Idle,
                        None => Step::Failed(e, None),
                    }
                }
            };
            let mut step = step.lock();
            // The button may have been clicked in the meantime.
            if matches!(*step, Step::Checking | Step::Available(_)) {
                *step = new;
            }
            ctx.request_repaint();
        });
    }

    /// Downloads, installs and restarts, without another question.
    fn get_update(&mut self, r: Release) {
        // Where Tapline may not replace itself, the page of the release has the file.
        let Some(app) = update::installed_app().filter(|_| cfg!(target_os = "macos")) else {
            return self.ctx.open_url(egui::OpenUrl::new_tab(format!("{}/releases/latest", update::PAGE)));
        };
        let progress = Arc::new(Progress::default());
        *self.updates.step.lock() = Step::Getting(r.clone(), progress.clone());
        let (step, ctx) = (self.updates.step.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            match update::install(&r, &app, &progress).await {
                Ok(()) => *step.lock() = Step::Ready(r),
                Err(e) => {
                    log::warn!("update to {} failed: {e}", r.version);
                    *step.lock() = Step::Failed(e, Some(r));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Steps and pictures of a session are only in memory, also after it was finished.
    fn has_session(&self) -> bool {
        self.testing.session.is_some()
    }

    fn restart(&mut self) {
        if std::mem::replace(&mut self.updates.restarting, true) {
            return;
        }
        if let Some(app) = update::installed_app() {
            update::reopen_after_exit(&app);
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// The version in the status bar, which turns into a button when there is a newer one.
    pub(super) fn version_button(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let text = match &*self.updates.step.lock() {
            Step::Available(r) => RichText::new(tr!("{}  Update to {}", icon::ARROW_CIRCLE_UP, r.version)).color(p.accent).font(semibold(12.0)),
            Step::Getting(..) => RichText::new(tl("Updating")).color(p.accent),
            Step::Ready(_) => RichText::new(tl("Restart to update")).color(p.accent).font(semibold(12.0)),
            _ => RichText::new(VERSION).color(p.muted),
        };
        if ui.add(egui::Button::new(text).frame(false)).on_hover_text(tl("Updates and what is new")).clicked() {
            self.open_update();
        }
    }

    pub(super) fn update_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let step = self.updates.step.lock().clone();
        let newest = match &step {
            Step::Available(r) | Step::Getting(r, _) | Step::Ready(r) | Step::Failed(_, Some(r)) => Some(r.clone()),
            _ => None,
        };
        ui.columns(2, |c| {
            card(&mut c[0], p, tl("Your version"), VERSION, update::history().first().map(Changes::date).unwrap_or_default().as_str(), false);
            match (&newest, &step) {
                (Some(r), _) => card(&mut c[1], p, tl("Newest version"), &r.version, &r.since(VERSION).first().map(|x| x.date()).unwrap_or_default(), true),
                (None, Step::Latest) => card(&mut c[1], p, tl("Newest version"), VERSION, tl("You have it"), false),
                (None, Step::Checking) => card(&mut c[1], p, tl("Newest version"), "…", tl("Looking for updates"), false),
                _ => card(&mut c[1], p, tl("Newest version"), "?", tl("Not known"), false),
            }
        });
        ui.add_space(10.0);
        let changes: Vec<Changes> = match &newest {
            Some(r) => r.since(VERSION).into_iter().cloned().collect(),
            // After an update everything since the version before, otherwise what is in this one.
            None => match &self.updates.came_from {
                Some(v) if !v.is_empty() => update::history().iter().filter(|c| update::is_newer(&c.version, v)).cloned().collect(),
                _ => update::history().iter().take(1).cloned().collect(),
            },
        };
        let title = if newest.is_some() { tl("What is new") } else if self.updates.came_from.is_some() { tl("Tapline was updated. This is new") } else { tl("In this version") };
        ui.label(RichText::new(title).font(semibold(14.5)));
        let room = ui.available_height() - 104.0;
        egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).auto_shrink(false).show(ui, |ui| {
            for c in &changes {
                if changes.len() > 1 {
                    ui.add_space(4.0);
                    ui.label(RichText::new(format!("{}   {}", c.version, c.date())).font(semibold(12.5)).color(p.muted));
                }
                for line in c.lines() {
                    ui.horizontal_top(|ui| {
                        ui.label(RichText::new("•").color(p.accent));
                        ui.add(egui::Label::new(line).wrap());
                    });
                }
            }
        });
        ui.add_space(6.0);
        self.update_action(ui, p, step);
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            if check(ui, &mut self.settings.check_updates, tl("Look for updates by itself")).changed() {
                self.apply_settings();
            }
        });
    }

    /// The button, or how far the update is.
    fn update_action(&mut self, ui: &mut Ui, p: &Palette, step: Step) {
        match step {
            Step::Available(r) => {
                self.before_restart(ui, p);
                let free = !self.about.is_removing();
                let label = if update::installed_app().is_some() && cfg!(target_os = "macos") { tl("Update and restart") } else { tl("Open the download page") };
                if ui.add_enabled_ui(free, |ui| primary_button(ui, label)).inner.clicked() {
                    self.get_update(r);
                }
            }
            Step::Getting(_, progress) => {
                let share = progress.share();
                ui.label(if share == Some(1.0) { tl("Installing") } else { tl("Downloading") });
                progress_bar(ui, share);
            }
            Step::Ready(_) if !self.updates.restarting => {
                ui.label(tl("The new version is installed. Save the report of your test session, then restart."));
                if primary_button(ui, tl("Restart now")).clicked() {
                    self.restart();
                }
            }
            Step::Ready(_) => {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(15.0).color(p.accent));
                    ui.label(tl("Restarting"));
                });
            }
            Step::Failed(e, release) => {
                ui.add(egui::Label::new(RichText::new(e).color(p.error)).wrap());
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.about.is_removing(), egui::Button::new(tl("Try again"))).clicked() {
                        match release {
                            Some(r) => self.get_update(r),
                            None => self.check_update(false),
                        }
                    }
                    if ui.link(tl("Open the download page")).clicked() {
                        self.ctx.open_url(egui::OpenUrl::new_tab(format!("{}/releases/latest", update::PAGE)));
                    }
                });
            }
            Step::Checking => {}
            Step::Idle | Step::Latest => {
                if ui.button(tl("Look for updates")).clicked() {
                    self.check_update(false);
                }
            }
        }
    }

    /// What a restart ends, so that nobody loses work by surprise.
    fn before_restart(&mut self, ui: &mut Ui, p: &Palette) {
        if self.has_session() {
            ui.label(RichText::new(tl("There is a test session. Tapline will wait with the restart, so that you can save its report.")).color(p.warn));
        } else if self.total > 0 {
            ui.horizontal(|ui| {
                muted(ui, tr!("The restart clears {} and turns devices off.", count(self.total, "request")));
                if ui.link(tl("Export (HAR)")).clicked() {
                    self.export_har();
                }
            });
        }
    }
}

fn card(ui: &mut Ui, p: &Palette, title: &str, version: &str, note: &str, new: bool) {
    let line = egui::Stroke::new(if new { 1.5 } else { 1.0 }, if new { p.accent } else { p.line });
    egui::Frame::new().fill(p.panel).stroke(line).corner_radius(10).inner_margin(Margin::symmetric(16, 12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        muted(ui, title);
        ui.label(RichText::new(version).font(semibold(24.0)).color(if new { p.accent } else { p.ink }));
        muted(ui, note);
    });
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
