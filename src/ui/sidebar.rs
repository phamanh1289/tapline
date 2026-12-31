//! Devices, browsers and hosts.

use crate::i18n::{count, tl, tr};
use super::App;
use super::dialogs::{Dialog, Guide};
use super::theme::{Palette, palette, semibold};
use super::widgets::*;
use crate::model::PhoneStep;
pub(super) use crate::sources::can_follow;
use crate::sources::{Browser, CertState, Device, Link};
use egui::{Align2, FontId, Margin, RichText, Sense, Ui, vec2};
use egui_phosphor::regular as icon;

impl App {
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        egui::Frame::new().inner_margin(Margin { left: 14, right: 14, top: 12, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                let grow = (self.opened.elapsed().as_secs_f32() / 0.9).min(1.0);
                brand_mark(ui, rect, if animated(ui) { grow } else { 1.0 });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(tl("Tapline")).font(semibold(17.0)));
                    let on = self.engine.is_capturing();
                    let (text, color) = if on { (tl("Recording"), palette(ui).green) } else { (tl("Paused"), palette(ui).warn) };
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let (dot, _) = ui.allocate_exact_size(vec2(7.0, 14.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.2, color);
                        ui.label(RichText::new(text).size(11.5).color(palette(ui).muted));
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, icon::QUESTION, tl("User guide (F1)")).clicked() {
                        self.open_help(None);
                    }
                });
            });
        });
        egui::Frame::new().inner_margin(Margin { left: 14, right: 14, top: 4, bottom: 6 }).show(ui, |ui| {
            self.mode_switch(ui);
        });
        egui::ScrollArea::vertical().id_salt(("side", self.in_client)).auto_shrink(false).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin::symmetric(14, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.in_client {
                    return self.client_side(ui);
                }
                self.devices(ui);
                self.browsers(ui);
                if cfg!(target_os = "macos") {
                    self.this_mac(ui);
                }
                self.host_list(ui);
            });
        });
    }

    /// The two halves of Tapline: what apps send, and what is written here.
    fn mode_switch(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        ui.painter().rect_filled(rect, 9, p.hover);
        let at = ui.ctx().animate_bool_responsive(ui.scope_id().with("mode"), self.in_client);
        let half = vec2(rect.width() / 2.0, rect.height());
        let marker = egui::Rect::from_min_size(rect.min + vec2(half.x * at, 0.0), half).shrink(3.0);
        let fill = if ui.visuals().dark_mode { p.selected } else { p.raised };
        ui.painter().rect(marker, 7, fill, egui::Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
        for (i, (glyph, name, hint)) in [(icon::PULSE, tl("Traffic"), tl("What your apps and pages send (Cmd+E)")), (icon::PAPER_PLANE_TILT, "API client", tl("Write and send requests yourself (Cmd+E)"))].into_iter().enumerate() {
            let on = self.in_client == (i == 1);
            let area = egui::Rect::from_min_size(rect.min + vec2(half.x * i as f32, 0.0), half);
            let r = ui.interact(area, ui.scope_id().with(name), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, name));
            let color = if on || r.hovered() || r.has_focus() { p.ink } else { p.muted };
            let text = format!("{glyph}  {name}");
            ui.painter().text(area.center(), Align2::CENTER_CENTER, text, if on { semibold(13.0) } else { FontId::proportional(13.0) }, color);
            if r.on_hover_text(hint).clicked() {
                self.in_client = i == 1;
            }
        }
    }

    fn devices(&mut self, ui: &mut Ui) {
        section(ui, tl("Android"));
        if self.view.adb.is_none() {
            if let Some(progress) = self.view.adb_download.clone() {
                muted(ui, tl("Getting adb from Google"));
                super::updates::progress_bar(ui, progress.share());
                return;
            }
            muted(ui, tl("Tapline talks to Android phones through adb, a small tool from Google. It is not on this computer yet."));
            if ui.button(tl("Get adb")).on_hover_text(tl("Downloads Google's Android SDK Platform-Tools for Tapline only. By using them you accept Google's terms")).clicked() {
                self.hub.fetch_adb();
            }
            ui.horizontal(|ui| {
                if ui.link(tl("Google's terms")).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab("https://developer.android.com/tools/releases/platform-tools"));
                }
                if ui.link(tl("I have adb already")).clicked() {
                    self.dialog = Some(Dialog::Settings);
                }
            });
            return;
        }
        if let Some(e) = &self.view.adb_error {
            ui.label(RichText::new(e).color(palette(ui).error));
        }
        if self.view.devices.is_empty() {
            muted(ui, tl("Start an emulator, or connect a phone by cable or over Wi-Fi."));
        }
        for d in self.view.devices.clone() {
            self.device(ui, &d);
        }
        if ui.link(tr!("{}  Connect a phone over Wi-Fi", icon::QR_CODE)).on_hover_text(tl("Scan a QR code, as in Android Studio")).clicked() {
            self.open_pairing();
        }
    }

    fn device(&mut self, ui: &mut Ui, d: &Device) {
        let p = palette(ui);
        let key = d.source_key();
        let wireless = crate::sources::wireless::is_wireless(&d.serial);
        let glyph = if d.is_emulator { icon::DESKTOP } else { icon::DEVICE_MOBILE };
        let sub = match (d.status.as_str(), &d.link) {
            (_, Link::Working(w)) => (*w).to_owned(),
            (_, Link::Waiting) if wireless => tl("Out of reach. Resumes when it is back").into(),
            (_, Link::Waiting) => tl("Unplugged. Resumes when it is back").into(),
            ("unauthorized", _) => tl("Allow USB debugging on the phone").into(),
            ("device", _) if !d.android.is_empty() => tr!("Android {}{}", d.android, if wireless { tl(", Wi-Fi") } else { "" }),
            ("device", _) => tl("Ready").into(),
            (s, _) => s.to_owned(),
        };
        let usable = d.status == "device" || d.link == Link::Waiting;
        let filtered = self.filter.source.as_deref() == Some(&key);
        let (name, toggled, row) = source_row(ui, p, glyph, &d.name, &sub, &d.link, usable, filtered, d.status == "device");
        if let Some(dots) = row {
            egui::Popup::menu(&dots).show(|ui| self.device_menu(ui, &d.serial));
        }
        if name {
            self.filter_source(&key);
        }
        if toggled {
            if matches!(d.link, Link::On | Link::Waiting) {
                self.hub.stop_android(&d.serial);
            } else {
                self.hub.start_android(&d.serial);
            }
        }
        if let Link::Error(e) = &d.link {
            ui.label(RichText::new(e).color(p.error).small());
        }
        self.device_news(ui, &d.serial, &key);
        if d.link == Link::On {
            self.app_choice(ui, p, d);
            self.certificate_help(ui, p, d, &key);
        }
    }

    /// Which apps of the device are inspected: all of them, or the ones that were picked.
    fn app_choice(&mut self, ui: &mut Ui, p: &Palette, d: &Device) {
        let only = self.view.only_apps.get(&d.serial).cloned().unwrap_or_default();
        let on = !only.is_empty();
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
        let name = match only.as_slice() {
            [] => tl("All apps").to_owned(),
            [one] => one.clone(),
            more => tr!("{} apps", more.len()),
        };
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("Apps to inspect: {}", name)));
        let t = ui.ctx().animate_bool_responsive(r.id, r.hovered() || r.has_focus());
        let fill = p.raised;
        ui.painter().rect(rect, 7, fill.lerp_to_gamma(p.hover, t), egui::Stroke::new(1.0, p.edge), egui::StrokeKind::Inside);
        let ink = if on { p.accent } else { p.muted };
        let y = rect.center().y;
        ui.painter().text(egui::pos2(rect.left() + 9.0, y), Align2::LEFT_CENTER, icon::APP_WINDOW, FontId::proportional(14.0), ink);
        ui.painter().text(egui::pos2(rect.right() - 9.0, y), Align2::RIGHT_CENTER, icon::CARET_DOWN, FontId::proportional(11.0), p.muted);
        let mut job = egui::text::LayoutJob::simple_singleline(name, FontId::proportional(13.0), p.ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 56.0);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(rect.left() + 30.0, y - g.size().y / 2.0), g, p.ink);
        if r.clicked() {
            self.app_search.clear();
            self.hub.load_apps(&d.serial);
        }
        let hint = match only.as_slice() {
            [] => tl("Inspect only some apps instead").to_owned(),
            [_] => tl("Only this app is inspected. Other apps are passed on untouched").to_owned(),
            more => tr!("Only these are inspected. Other apps are passed on untouched\n{}", more.join("\n")),
        };
        let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
        let open = egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let picked = open.show(|ui| self.app_list(ui, d, &only)).and_then(|i| i.inner);
        r.on_hover_text(hint);
        if let Some(only) = picked {
            // The list stays open, so several apps can be ticked one after another.
            if only.is_empty() {
                self.settings.only_apps.remove(&d.serial);
            } else {
                self.settings.only_apps.insert(d.serial.clone(), only.clone());
            }
            self.hub.set_only_apps(&d.serial, only);
            self.apply_settings();
        }
    }

    /// Returns the new choice after a click. An empty one means all apps.
    fn app_list(&mut self, ui: &mut Ui, d: &Device, only: &[String]) -> Option<Vec<String>> {
        ui.set_width(290.0);
        let p = palette(ui);
        let search = clearable(ui, "app-search", &mut self.app_search, tl("Find an app").into(), ui.available_width());
        if self.app_search.is_empty() && !search.has_focus() {
            search.request_focus();
        }
        // The search field would take the focus back and keep the list open.
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            egui::Popup::close_all(ui.ctx());
        }
        let mut picked = None;
        let row = |ui: &mut Ui, name: &str, note: &str, on: bool| -> bool {
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, name));
            if r.hovered() || r.has_focus() {
                ui.painter().rect_filled(rect, 6, p.hover);
            }
            let tick = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), vec2(16.0, 16.0));
            let (fill, line) = if on { (p.accent, p.accent) } else { (egui::Color32::TRANSPARENT, p.muted) };
            ui.painter().rect(tick, 4, fill, egui::Stroke::new(1.2, line), egui::StrokeKind::Inside);
            if on {
                ui.painter().text(tick.center(), Align2::CENTER_CENTER, icon::CHECK, FontId::proportional(12.0), p.on_accent);
            }
            let note = ui.painter().layout_no_wrap(note.to_owned(), FontId::proportional(11.5), p.muted);
            let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), FontId::proportional(13.0), p.ink);
            job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 50.0 - note.size().x);
            let g = ui.painter().layout_job(job);
            ui.painter().galley(egui::pos2(rect.left() + 32.0, rect.center().y - g.size().y / 2.0), g, p.ink);
            ui.painter().galley(egui::pos2(rect.right() - 9.0 - note.size().x, rect.center().y - note.size().y / 2.0), note, p.muted);
            r.on_hover_text(name).clicked()
        };
        let chosen = |app: &str| only.iter().any(|o| o == app);
        let toggled = |app: &str| {
            let mut next = only.to_vec();
            if chosen(app) { next.retain(|o| o != app) } else { next.push(app.to_owned()) }
            next
        };
        let apps = self.view.apps.get(&d.serial).cloned();
        let find = self.app_search.trim().to_lowercase();
        ui.add_space(2.0);
        ui.spacing_mut().item_spacing.y = 1.0;
        if find.is_empty() && row(ui, tl("All apps"), "", only.is_empty()) {
            picked = Some(vec![]);
        }
        let Some(apps) = apps else {
            ui.horizontal(|ui| {
                ui.spinner();
                muted(ui, tl("Reading installed apps"));
            });
            return picked;
        };
        let screen = apps.on_screen.as_deref();
        if find.is_empty() && let Some(s) = screen && row(ui, s, tl("On screen"), chosen(s)) {
            picked = Some(toggled(s));
        }
        // System apps are only worth listing when someone looks for one.
        let shown: Vec<_> = apps.list.iter()
            .filter(|a| if find.is_empty() { (a.added || chosen(&a.package)) && Some(a.package.as_str()) != screen } else { a.package.to_lowercase().contains(&find) })
            .collect();
        if shown.is_empty() && !find.is_empty() {
            muted(ui, tl("No app matches. Search by package name."));
        }
        egui::ScrollArea::vertical().max_height(280.0).min_scrolled_height(280.0).auto_shrink([false, true]).show_rows(ui, 28.0, shown.len(), |ui, range| {
            for a in &shown[range] {
                if row(ui, &a.package, if a.added { "" } else { tl("System") }, chosen(&a.package)) {
                    picked = Some(toggled(&a.package));
                }
            }
        });
        picked
    }

    /// Shown while an app refuses our certificate, with the one action that fixes it.
    fn certificate_help(&mut self, ui: &mut Ui, p: &Palette, d: &Device, key: &str) {
        let locked = self.rejected.iter().filter(|(k, _)| k.as_ref() == key).count();
        let trusting = self.view.trusting.get(&d.serial).cloned().unwrap_or_default();
        if d.cert != CertState::System && let Some(first) = trusting.first() {
            let name = if trusting.len() == 1 { first.clone() } else { tr!("{} debug apps", trusting.len()) };
            let text = RichText::new(tr!("{}  Reads {}", icon::CHECK, name)).color(p.green);
            let hint = tr!("HTTPS works without a certificate on the phone, because these are debug builds:\n{}", trusting.join("\n"));
            ui.add(egui::Label::new(text).truncate()).on_hover_text(hint);
        }
        match d.cert {
            CertState::Installing => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    muted(ui, tl("Installing certificate. On a rooted phone, allow Shell if it asks."));
                });
            }
            CertState::NeedsUser if self.phones.iter().any(|p| p.key.as_ref() == key && p.step == PhoneStep::Trusted) => {
                ui.label(RichText::new(tr!("{}  Certificate trusted", icon::CHECK)).color(p.green));
            }
            CertState::NeedsUser => {
                egui::Frame::new().fill(p.raised).corner_radius(9).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(tl("On the phone, search Settings for \"CA certificate\", tap Install anyway and pick tapline-ca.crt."));
                    if ui.button(tl("Check on phone")).on_hover_text(tl("Opens a page that tests whether the certificate works")).clicked() {
                        self.hub.check_cert_android(&d.serial);
                    }
                    if ui.link(tl("Show me the steps")).clicked() {
                        self.dialog = Some(Dialog::Setup(Guide::Android));
                    }
                });
            }
            CertState::System if locked == 0 => {}
            _ if locked > 0 => {
                egui::Frame::new().fill(p.raised).corner_radius(9).inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let hosts = count(locked, "host");
                    ui.label(RichText::new(tr!("{}  HTTPS is locked for {}", icon::LOCK_SIMPLE, hosts)).color(p.warn));
                    if d.cert == CertState::System {
                        muted(ui, tl("These apps bring their own trust list or pin their certificate."));
                    } else if ui.button(tl("Install certificate")).clicked() {
                        self.hub.install_cert_android(&d.serial);
                    }
                    muted(ui, tl("The app keeps working, but these hosts cannot be read."));
                    ui.horizontal(|ui| {
                        if ui.link(tl("Try again")).on_hover_text(tl("After installing the certificate or a new build of your app")).clicked() {
                            self.try_again(Some(key));
                        }
                        if ui.link(tl("Why?")).clicked() {
                            self.dialog = Some(Dialog::Setup(Guide::Android));
                        }
                    });
                });
            }
            _ => {
                let label = if trusting.is_empty() { tl("Install HTTPS certificate") } else { tl("Certificate for other apps") };
                if ui.link(label).on_hover_text(tl("Debug builds do not need it")).clicked() {
                    self.hub.install_cert_android(&d.serial);
                }
            }
        }
    }

    /// Forgets which hosts refused the certificate, for one device or for all.
    pub(super) fn try_again(&mut self, source: Option<&str>) {
        match source {
            Some(s) => self.engine.reset_bypass_for(s),
            None => self.engine.reset_bypass(),
        }
        self.store.lock().rejected.retain(|(k, _)| source.is_some_and(|s| k.as_ref() != s));
        self.dirty = true;
        self.toast(false, tl("Open the app again to check"));
    }

    fn filter_source(&mut self, key: &str) {
        let tab = self.sources.iter().find(|s| s.key.as_ref() == key).map(|s| s.key.clone());
        // Brings back the tab of a device that is off.
        self.closed.remove(key);
        if let Some(s) = self.sources.iter_mut().find(|s| s.key.as_ref() == key) {
            s.live = true;
        }
        if self.filter.source.as_deref() == Some(key) {
            self.set_source(None);
        } else if tab.is_some() {
            self.set_source(tab);
        }
    }

    fn browsers(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        section(ui, tl("Web"));
        if self.view.browsers.is_empty() {
            muted(ui, tl("Install Chrome, Edge or Brave to inspect web pages."));
            return;
        }
        ui.add(
            egui::TextEdit::singleline(&mut self.browser_url)
                .hint_text(tl("Address to open, e.g. localhost:3000"))
                .margin(Margin::symmetric(8, 5))
                .desired_width(f32::INFINITY),
        );
        let p = palette(ui);
        for b in self.view.browsers.clone() {
            self.browser(ui, p, &b);
        }
    }

    /// Watches the browser the user has open. Where that is not possible, a separate one opens.
    pub(super) fn start_browser(&mut self, b: &Browser) {
        if can_follow() {
            self.hub.follow_browser(&b.name, &self.browser_url);
        } else {
            self.hub.open_browser(&b.name, &self.browser_url);
        }
    }

    fn browser(&mut self, ui: &mut Ui, p: &Palette, b: &Browser) {
        let key = b.source_key();
        let sub = match (&b.link, b.running) {
            (Link::On, _) if b.own => tl("Watching your window"),
            (Link::On, _) => tl("Separate window is open"),
            (Link::Working(w), _) => w,
            (_, Some(true)) => tl("Open on this Mac"),
            (_, Some(false)) => tl("Not open yet"),
            _ => tl("Opens a separate window"),
        };
        let filtered = self.filter.source.as_deref() == Some(&key);
        let menu = can_follow() && !matches!(b.link, Link::On | Link::Working(_));
        let (name, toggled, dots) = source_row(ui, p, icon::GLOBE, &b.name, sub, &b.link, true, filtered, menu);
        if let Some(dots) = dots {
            egui::Popup::menu(&dots).show(|ui| {
                ui.set_max_width(260.0);
                if ui.button(tl("Watch in a separate window")).clicked() {
                    self.hub.open_browser(&b.name, &self.browser_url);
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| muted(ui, tl("Starts clean, with its own logins. Leaves the system proxy alone.")));
            });
        }
        if name {
            self.filter_source(&key);
        }
        if toggled {
            if b.link == Link::On { self.hub.close_browser(&b.name) } else { self.start_browser(b) }
        }
        if let Link::Error(e) = &b.link {
            ui.label(RichText::new(e).color(p.error).small());
        }
        if b.own && b.link == Link::On && self.rejected.iter().any(|(k, _)| k.as_ref() == key) {
            egui::Frame::new().fill(p.raised).corner_radius(9).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(tr!("{}  {} does not trust the certificate yet", icon::LOCK_SIMPLE, b.name)).color(p.warn));
                muted(ui, tl("It was probably open when the certificate was added. Restart it once; your tabs come back."));
                ui.add_space(2.0);
                if primary_button(ui, tl("Restart browser")).on_hover_text(tl("Incognito windows and running downloads are lost")).clicked() {
                    self.try_again(Some(&key));
                    self.hub.restart_browser(&b.name, false);
                }
                if ui.link(tl("Restarted already? Add the certificate again")).clicked() {
                    self.try_again(Some(&key));
                    self.hub.restart_browser(&b.name, true);
                }
            });
        }
    }

    fn this_mac(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        ui.add_space(8.0);
        section(ui, tl("This Mac"));
        let link = self.view.system_proxy.clone();
        let filtered = self.filter.source.as_deref() == Some("shared");
        let (name, toggled, _) = source_row(ui, p, icon::LAPTOP, tl("System proxy"), tl("Mac apps and iOS Simulator"), &link, true, filtered, false);
        if name {
            self.filter_source("shared");
        }
        if toggled {
            self.hub.set_system_proxy(link != Link::On);
        }
        if let Link::Error(e) = &link {
            ui.label(RichText::new(e).color(p.error).small());
        }
        for s in self.view.simulators.clone().unwrap_or_default() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::DEVICE_MOBILE).size(16.0).color(p.muted));
                ui.label(&s.name).on_hover_text(&s.runtime);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.link(tl("Trust certificate")).clicked() {
                        self.hub.trust_in_simulator(&s);
                    }
                });
            });
        }
    }

    fn host_list(&mut self, ui: &mut Ui) {
        if self.hosts.is_empty() {
            return;
        }
        let p = palette(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            title(ui, tl("Hosts"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.filter.only_hosts.is_empty() {
                    if ui.link(tl("Show all")).clicked() {
                        self.filter.only_hosts.clear();
                        self.dirty = true;
                    }
                } else if !self.filter.hosts_off.is_empty() && ui.link(tl("Turn on all")).clicked() {
                    self.all_hosts_on();
                }
            });
        });
        ui.spacing_mut().item_spacing.y = 1.0;
        let mut switched = None;
        let mut exclude = None;
        let mut others_off = None;
        let most = self.hosts.iter().map(|h| h.count).max().unwrap_or(1).max(1) as f32;
        let slow = ui.style().animation_time * 2.0;
        for h in &self.hosts {
            let only = self.filter.only_hosts.contains(&h.host);
            let off = self.filter.hosts_off.contains(&h.host);
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
            if !ui.is_rect_visible(rect) {
                continue;
            }
            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, only, tr!("Show only {}", h.host)));
            let row = rect.expand2(vec2(6.0, 0.0));
            if only {
                ui.painter().rect_filled(row, 6, p.selected);
            } else {
                let t = ui.ctx().animate_bool_responsive(r.id, r.hovered() || r.has_focus());
                ui.painter().rect_filled(row, 6, p.hover.gamma_multiply(t));
            }
            let spot = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), vec2(32.0, 18.0));
            let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot).id_salt(("host", &h.host)));
            let hint = if off { tl("Show requests to this host. They were captured all along") } else { tl("Hide requests to this host") };
            if switch(&mut side, !off, &tr!("Show {}", h.host)).on_hover_text(hint).clicked() {
                switched = Some((h.host.clone(), off));
            }
            let dim = off || (!self.filter.only_hosts.is_empty() && !only);
            let shown = ui.ctx().animate_bool_with_time(r.id.with("ink"), !dim, slow);
            let color = p.muted.gamma_multiply(0.8).lerp_to_gamma(p.ink, shown);
            // Failures stand beside the count instead of behind a dot.
            let mut x = spot.left() - 10.0;
            let y = rect.center().y - 2.0;
            for (n, font, c) in [(h.count, FontId::proportional(12.0), p.muted), (h.errors, semibold(12.0), p.error)] {
                if n > 0 && !(c == p.error && off) {
                    let g = ui.painter().layout_no_wrap(n.to_string(), font, c);
                    x -= g.size().x;
                    ui.painter().galley(egui::pos2(x, y - g.size().y / 2.0), g, c);
                    x -= 8.0;
                }
            }
            let mut job = egui::text::LayoutJob::simple_singleline(h.host.clone(), egui::FontId::proportional(13.0), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(x - rect.left() - 6.0);
            let g = ui.painter().layout_job(job);
            ui.painter().galley(egui::pos2(rect.left(), y - g.size().y / 2.0), g, p.ink);
            // The share of all requests. It drains when the host is turned off.
            let share = ui.ctx().animate_value_with_time(r.id.with("share"), if off { 0.0 } else { h.count as f32 / most }, slow);
            let track = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.bottom() - 6.0), vec2(spot.left() - 10.0 - rect.left(), 2.0));
            ui.painter().rect_filled(track, 1, p.line);
            if share > 0.005 {
                ui.painter().rect_filled(egui::Rect::from_min_size(track.min, vec2((track.width() * share).max(3.0), 2.0)), 1, p.bars[0]);
            }
            let failed = if h.errors > 0 { format!("\n{}", tr!("{} failed", h.errors)) } else { String::new() };
            let r = r.on_hover_text(tr!("{}{}\nClick to show only this host", h.host, failed));
            if r.clicked() {
                // Plain click picks one host; Cmd+click adds to the choice.
                let add = ui.input(|i| i.modifiers.command);
                let chosen = &mut self.filter.only_hosts;
                if add {
                    if !chosen.remove(&h.host) {
                        chosen.insert(h.host.clone());
                    }
                } else if only && chosen.len() == 1 {
                    chosen.clear();
                } else {
                    *chosen = [h.host.clone()].into();
                }
                if off && chosen.contains(&h.host) {
                    switched = Some((h.host.clone(), true));
                }
                self.dirty = true;
            }
            r.context_menu(|ui| {
                if ui.button(tl("Turn off all other hosts")).clicked() {
                    others_off = Some(h.host.clone());
                }
                if ui.button(tl("Do not decrypt this host")).clicked() {
                    exclude = Some(h.host.clone());
                }
                if ui.button(tl("Copy host")).clicked() {
                    copy(ui, &h.host);
                }
            });
        }
        if let Some((host, on)) = switched {
            self.set_host(&host, on);
        }
        if let Some(host) = others_off {
            self.settings.hosts_off.extend(self.hosts.iter().map(|h| h.host.clone()));
            self.filter.only_hosts.clear();
            self.set_host(&host, true);
        }
        if let Some(h) = exclude {
            self.exclude_host(&h);
        }
    }
}

/// Icon, name, status line, optional menu button and switch.
/// Returns (name clicked, switch clicked, menu button).
#[allow(clippy::too_many_arguments)]
fn source_row(ui: &mut Ui, p: &Palette, glyph: &str, name: &str, sub: &str, link: &Link, usable: bool, filtered: bool, menu: bool) -> (bool, bool, Option<egui::Response>) {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, filtered, tr!("Show only {}", name)));
    let row = rect.expand2(vec2(6.0, 0.0));
    if filtered {
        ui.painter().rect_filled(row, 8, p.selected);
    } else {
        let t = ui.ctx().animate_bool_responsive(r.id, r.hovered() || r.has_focus());
        ui.painter().rect_filled(row, 8, p.hover.gamma_multiply(t));
    }
    let on = matches!(link, Link::On | Link::Waiting);
    // The tile lights up while traffic is captured.
    let lit = ui.ctx().animate_bool_responsive(r.id.with("on"), on);
    let icon_color = p.muted.lerp_to_gamma(p.accent, lit);
    let tile = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), vec2(32.0, 32.0));
    ui.painter().rect_filled(tile, 9, p.raised.lerp_to_gamma(p.selected, lit));
    ui.painter().text(tile.center(), egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(19.0), icon_color);
    let text_x = rect.left() + 42.0;
    let room = rect.right() - if menu { 70.0 } else { 42.0 } - text_x;
    for (text, font, color, y) in [
        (name, semibold(13.5), p.ink, rect.top() + 6.0),
        (sub, egui::FontId::proportional(12.0), p.muted, rect.top() + 24.0),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let g = ui.painter().layout_job(job);
        ui.painter().galley(egui::pos2(text_x, y), g, color);
    }
    let mut toggled = false;
    let spot = egui::Rect::from_center_size(egui::pos2(rect.right() - 16.0, rect.center().y), vec2(32.0, 20.0));
    // A detached child keeps the layout cursor below the whole row.
    let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot));
    if matches!(link, Link::Working(_)) {
        side.add(egui::Spinner::new().size(18.0));
    } else {
        side.add_enabled_ui(usable, |ui| toggled = switch(ui, on, &tr!("Inspect {}", name)).clicked());
    }
    let dots = menu.then(|| {
        let spot = egui::Rect::from_center_size(egui::pos2(rect.right() - 50.0, rect.center().y), vec2(28.0, 28.0));
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(spot));
        icon_button(&mut side, icon::DOTS_THREE_VERTICAL, tl("More"))
    });
    let clicked = r.on_hover_text(tl("Click to show only requests from here")).clicked();
    (clicked, toggled, dots)
}
