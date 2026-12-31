//! Rules, settings and setup guide.

use crate::i18n::{Lang, tl, tr};
use super::App;
use super::theme::{self, palette, semibold};
use super::widgets::*;
use crate::body::{decode, looks_like_text};
use crate::model::*;
use crate::rules::{Action, Rule};
use crate::settings::ThemeChoice;
use crate::sources::Pairing;
use egui::{Margin, RichText, TextEdit, Ui, vec2};
use egui_phosphor::regular as icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Guide {
    #[default]
    Android,
    Ios,
    Web,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Rules,
    Help,
    About,
    Update,
    Settings,
    Setup(Guide),
    Phone,
    Compare,
    Insights,
    OpenLink,
    Session,
    Crash,
    Conditions,
    Checks,
    Playback,
    Captures,
    /// Connect a phone over Wi-Fi.
    Pair,
}

impl App {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if self.dialog != Some(Dialog::Phone) {
            self.setup = None;
        }
        // Closing the window ends the wait, but not a phone that is just being connected.
        if self.dialog != Some(Dialog::Pair) && matches!(self.view.pairing, Pairing::Waiting(_) | Pairing::Done(_) | Pairing::Failed(_)) {
            self.hub.stop_pairing();
            self.view.pairing = Pairing::Idle;
        }
        let Some(dialog) = self.dialog else { return };
        let (title, size) = match dialog {
            Dialog::Rules => (tl("Rules"), vec2(780.0, 540.0)),
            Dialog::Help => (tl("User guide"), vec2(880.0, 620.0)),
            Dialog::About => (tl("About Tapline"), vec2(520.0, 400.0)),
            Dialog::Update => (tl("Updates"), vec2(560.0, 440.0)),
            Dialog::Settings => (tl("Settings"), vec2(600.0, 600.0)),
            Dialog::Setup(_) => (tl("Setup guide"), vec2(680.0, 600.0)),
            Dialog::Phone => (tl("Set up a phone by hand"), vec2(720.0, 400.0)),
            Dialog::Pair => (tl("Connect a phone over Wi-Fi"), vec2(740.0, 430.0)),
            Dialog::Compare => (tl("Compare"), vec2(1100.0, 640.0)),
            Dialog::Insights => (tl("Find problems"), vec2(800.0, 600.0)),
            Dialog::OpenLink => (tl("Open a link"), vec2(460.0, 130.0)),
            Dialog::Session => (tl("Test session"), vec2(720.0, 580.0)),
            Dialog::Crash => (tl("Crashes"), vec2(860.0, 600.0)),
            Dialog::Conditions => (tl("Test settings"), vec2(520.0, 500.0)),
            Dialog::Checks => (tl("Check every response"), vec2(700.0, 500.0)),
            Dialog::Playback => (tl("Run the app without its server"), vec2(560.0, 230.0)),
            Dialog::Captures if !self.testing.has_before() => (tl("Compare with an earlier recording"), vec2(600.0, 190.0)),
            Dialog::Captures => (tl("Compare with an earlier recording"), vec2(760.0, 560.0)),
        };
        let room = ctx.content_rect().size() - vec2(48.0, 48.0);
        let size = size.min(room - vec2(40.0, 32.0));
        let style = ctx.global_style();
        let frame = egui::Frame::window(&style).inner_margin(Margin::symmetric(20, 16));
        let modal = egui::Modal::new(egui::Id::unique(title)).frame(frame).show(ctx, |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(semibold(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = icon_button(ui, icon::X, tl("Close (Esc)")).clicked();
                });
            });
            ui.add_space(4.0);
            match dialog {
                Dialog::Rules => self.rules_ui(ui),
                Dialog::Help => self.help_ui(ui),
                Dialog::About => self.about_ui(ui),
                Dialog::Update => self.update_ui(ui),
                Dialog::Settings => self.settings_ui(ui),
                Dialog::Setup(g) => self.setup_ui(ui, g),
                Dialog::Phone => self.phone_ui(ui),
                Dialog::Pair => self.pair_ui(ui),
                Dialog::Compare => self.compare_ui(ui),
                Dialog::Insights => self.insights_ui(ui),
                Dialog::OpenLink => close |= self.link_ui(ui),
                Dialog::Session => self.session_ui(ui),
                Dialog::Crash => self.crash_ui(ui),
                Dialog::Conditions => self.conditions_ui(ui),
                Dialog::Checks => self.checks_ui(ui),
                Dialog::Playback => self.playback_ui(ui),
                Dialog::Captures => self.captures_ui(ui),
            }
            close
        });
        // A click inside may already have opened another dialog.
        if (modal.inner || modal.should_close()) && self.dialog == Some(dialog) && !self.about.is_removing() {
            self.dialog = None;
        }
    }

    // -- Rules ------------------------------------------------------------------------

    pub(super) fn add_mock(&mut self, f: &Flow) {
        let data = decode(&f.res_body, &f.res_headers).data;
        let mut body = if looks_like_text(&data) { String::from_utf8_lossy(&data).into_owned() } else { String::new() };
        if let Some(v) = crate::body::parse_json(&data) {
            body = serde_json::to_string_pretty(&v).unwrap_or(body);
        }
        let mime = header(&f.res_headers, "content-type").unwrap_or("application/json");
        self.open_rule(Rule {
            enabled: true,
            name: tr!("Mock {}", last_segment(f)),
            method: f.method.clone(),
            pattern: base_url(f),
            action: Action::Mock { status: f.status.filter(|s| *s >= 200).unwrap_or(200), headers: tr!("Content-Type: {}", mime), body },
        });
    }

    fn open_rule(&mut self, rule: Rule) {
        self.settings.rules.push(rule);
        self.rule_index = self.settings.rules.len() - 1;
        self.dialog = Some(Dialog::Rules);
        self.apply_settings();
    }

    pub(super) fn add_edit(&mut self, f: &Flow, path: String, value: String) {
        self.open_rule(Rule {
            enabled: true,
            name: tr!("Change {}", path.rsplit('.').next().unwrap_or(&path)),
            method: f.method.clone(),
            pattern: base_url(f),
            action: Action::EditJson { path, value },
        });
    }

    pub(super) fn add_pause(&mut self, f: &Flow) {
        self.open_rule(Rule {
            enabled: true,
            name: tr!("Pause {}", last_segment(f)),
            method: f.method.clone(),
            pattern: base_url(f),
            action: Action::Pause { request: false, response: true },
        });
    }

    fn rules_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let before = self.settings.rules.clone();
        ui.horizontal(|ui| {
            if ui.button(tr!("{}  Add rule", icon::PLUS)).clicked() {
                self.settings.rules.push(Rule::default());
                self.rule_index = self.settings.rules.len() - 1;
            }
            self.share_menu(ui);
        });
        ui.add_space(4.0);
        let rules = &mut self.settings.rules;
        let index = &mut self.rule_index;
        egui::Panel::left("rules").exact_size(230.0).resizable(false).frame(egui::Frame::new().inner_margin(Margin { right: 12, ..Default::default() })).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for (i, r) in rules.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        if switch(ui, r.enabled, &r.name).clicked() {
                            r.enabled = !r.enabled;
                        }
                        let text = RichText::new(&r.name).color(if r.enabled { p.ink } else { p.muted });
                        let label = egui::Button::selectable(*index == i, text).truncate().right_text("");
                        if ui.add_sized([ui.available_width() - 4.0, 28.0], label).on_hover_text(r.action.label()).clicked() {
                            *index = i;
                        }
                    });
                }
            });
        });
        let mut remove = false;
        let pad = egui::Frame::new().inner_margin(Margin { left: 16, ..Default::default() });
        egui::CentralPanel::no_frame().frame(pad).show(ui, |ui| match rules.get_mut(*index) {
            Some(r) => remove = rule_editor(ui, r),
            None => blank(ui, icon::SHUFFLE, tl("No rules yet"), tl("A rule can answer for the server, block or slow down a request, or send it to your local server.")),
        });
        if remove {
            rules.remove(*index);
            *index = index.saturating_sub(1);
        }
        if self.settings.rules != before {
            self.apply_settings();
        }
    }

    // -- Settings ---------------------------------------------------------------------

    fn settings_ui(&mut self, ui: &mut Ui) {
        let before = self.settings.clone();
        let mut copied = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            let s = &mut self.settings;
            section(ui, tl("Appearance"));
            segmented(ui, &mut s.theme, &[(ThemeChoice::System, tl("Same as system")), (ThemeChoice::Light, tl("Light")), (ThemeChoice::Dark, tl("Dark"))]);

            section(ui, "Language / Ngôn ngữ");
            segmented(ui, &mut s.language, &Lang::ALL);
            ui.add_space(6.0);

            option(ui, &mut s.animations, tl("Animations"), tl("Turn off if you prefer less motion."));

            section(ui, tl("Proxy"));
            ui.horizontal(|ui| {
                ui.label(tl("Port"));
                ui.add(egui::DragValue::new(&mut s.port).range(1024..=65535).update_while_editing(false));
            });
            option(ui, &mut s.trust_debug_apps, tl("Read debug apps without a certificate"), tl("Debuggable apps on connected Android devices trust Tapline while they run. Nothing is installed."));
            option(ui, &mut s.allow_lan, tl("Allow devices on the network"), tl("Needed for iPhones and phones without adb. Anyone on this network can then use the proxy."));
            option(ui, &mut s.accept_invalid_certs, tl("Accept untrusted server certificates"), tl("For development servers with self-signed certificates. Turn it off afterwards."));
            option(ui, &mut s.auto_bypass, tl("Let apps through when they refuse the certificate"), tl("Keeps apps working. Those hosts are shown as not decrypted until you try again."));

            section(ui, tl("Hosts that are never decrypted"));
            muted(ui, tl("One per line. Use *.example.com to include subdomains."));
            let mut text = s.excluded_hosts.join("\n");
            if ui.add(TextEdit::multiline(&mut text).code_editor().desired_rows(3).desired_width(f32::INFINITY)).changed() {
                s.excluded_hosts = text.split('\n').map(|l| l.trim().to_owned()).collect();
            }

            section(ui, tl("AI assistants (MCP)"));
            option(ui, &mut s.mcp.on, tl("Let assistants on this computer read captured traffic"), tl("Claude Code, Cursor and others can then look at requests and find problems for you."));
            if s.mcp.on {
                option(ui, &mut s.mcp.redact, tl("Hide tokens and passwords"), tl("They are replaced before the assistant sees them. Other data in bodies is not hidden."));
                option(ui, &mut s.mcp.allow_changes, tl("Let them send and save requests, add and remove rules"), tl("Requests go to the real server, but never change data on production."));
                ui.horizontal(|ui| {
                    ui.label(tl("Port"));
                    ui.add(egui::DragValue::new(&mut s.mcp.port).range(1024..=65535).update_while_editing(false));
                    if ui.button(tl("Copy command for Claude Code")).on_hover_text(tl("Run it once in a terminal. It contains a secret token")).clicked() {
                        ui.ctx().copy_text(crate::mcp::claude_command(s.mcp.port, &self.mcp_token));
                        copied = true;
                    }
                });
            }

            section(ui, tl("Memory"));
            number(ui, tl("Requests to keep"), &mut s.max_requests, 100..=50_000, "");
            number(ui, tl("Memory for bodies"), &mut s.memory_mb, 32..=4096, " MB");
            number(ui, tl("Largest body to store"), &mut s.max_body_mb, 1..=256, " MB");
            muted(ui, tl("Oldest bodies are dropped first. Pinned requests stay."));

            section(ui, tl("Android"));
            ui.horizontal(|ui| {
                ui.label(tl("Path to adb"));
                let hint = self.view.adb.as_ref().map_or(tl("Not found").into(), |p| p.display().to_string());
                ui.add(TextEdit::singleline(&mut s.adb_path).hint_text(hint).desired_width(f32::INFINITY));
            });

            section(ui, tl("Certificate"));
            muted(ui, tl("Created on this computer. Its private key never leaves it."));
            ui.horizontal_wrapped(|ui| {
                if ui.button(tl("Save certificate")).clicked() {
                    let _ = super::save_file("tapline-ca.crt", self.engine.ca().pem().as_bytes());
                }
                if ui.button(tl("Copy fingerprint")).on_hover_text(self.engine.ca().fingerprint()).clicked() {
                    copy(ui, self.engine.ca().fingerprint());
                }
                if ui.button(tl("Try decrypting all hosts again")).clicked() {
                    self.try_again(None);
                }
                if cfg!(target_os = "macos") {
                    if ui.button(tl("Trust on this Mac")).on_hover_text(tl("Only needed with the system proxy. macOS asks for your password")).clicked() {
                        self.hub.trust_on_mac(true);
                    }
                    if ui.button(tl("Stop trusting on this Mac")).clicked() {
                        self.hub.trust_on_mac(false);
                    }
                }
            });
        });
        self.sync_port(ui);
        if copied {
            self.toast(false, tl("Copied. Run it once in a terminal"));
        }
        if self.settings == before {
            return;
        }
        if self.settings.theme != before.theme {
            theme::set_theme(ui.ctx(), self.settings.theme);
        }
        crate::i18n::set(self.settings.language);
        if self.settings.adb_path != before.adb_path {
            self.hub.set_adb_path(&self.settings.adb_path);
        }
        self.apply_settings();
    }

    fn sync_port(&mut self, ui: &Ui) {
        let wanted = (self.settings.port, self.settings.allow_lan);
        // Wait until a drag ends, so the port is not reopened for every value on the way.
        if wanted != self.open_port && !ui.input(|i| i.pointer.any_down()) {
            self.open_port = wanted;
            self.hub.open_shared_port(wanted.0, wanted.1);
        }
    }

    // -- Phone setup ------------------------------------------------------------------

    pub(super) fn open_pairing(&mut self) {
        self.pairing_code = None;
        self.dialog = Some(Dialog::Pair);
    }

    /// The same way of pairing as in Android Studio.
    fn pair_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        if self.view.adb.is_none() {
            return blank(ui, icon::WARNING, tl("adb was not found"), tl("Install Android platform tools, or set the path in Settings."));
        }
        if self.view.pairing == Pairing::Idle && self.pairing_code.is_none() {
            self.hub.start_pairing();
            self.view = self.hub.view();
            self.pairing_since = std::time::Instant::now();
        }
        const SIZE: f32 = 268.0;
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.set_width(SIZE);
                let state = |ui: &mut Ui, busy: bool, glyph: &str, color: egui::Color32, title: &str, detail: &str| {
                    egui::Frame::new().fill(p.raised).corner_radius(8).inner_margin(16).show(ui, |ui| {
                        ui.set_min_size(vec2(SIZE - 32.0, SIZE - 32.0));
                        ui.vertical_centered(|ui| {
                            ui.add_space(64.0);
                            if busy { ui.add(egui::Spinner::new().size(34.0)); } else { ui.label(RichText::new(glyph).size(38.0).color(color)); }
                            ui.add_space(8.0);
                            ui.label(RichText::new(title).font(semibold(15.0)));
                            muted(ui, detail);
                        });
                    });
                };
                match self.view.pairing.clone() {
                    Pairing::Waiting(text) => self.qr_code(ui, &text, SIZE),
                    Pairing::Idle => state(ui, false, icon::KEYBOARD, p.muted, tl("Enter the code"), tl("The phone shows an address and six digits.")),
                    Pairing::Pairing => state(ui, true, "", p.muted, tl("Pairing"), tl("The phone has answered.")),
                    Pairing::Connecting => state(ui, true, "", p.muted, tl("Connecting"), tl("Paired. This takes a few seconds.")),
                    Pairing::Done(name) => state(ui, false, icon::CHECK_CIRCLE, p.green, &tr!("{} is connected", name), tl("Open your app. Its requests appear in the list.")),
                    Pairing::Failed(e) => state(ui, false, icon::WARNING_CIRCLE, p.error, tl("That did not work"), &e),
                }
                ui.add_space(4.0);
                match &self.view.pairing {
                    Pairing::Waiting(_) => {
                        if ui.link(tl("Use a pairing code instead")).clicked() {
                            self.hub.stop_pairing();
                            self.view.pairing = Pairing::Idle;
                            self.pairing_code = Some(Default::default());
                        }
                    }
                    Pairing::Done(_) => {
                        if primary_button(ui, tl("Done")).clicked() {
                            self.dialog = None;
                        }
                    }
                    Pairing::Failed(_) if primary_button(ui, tl("Try again")).clicked() => {
                        self.hub.stop_pairing();
                        self.view.pairing = Pairing::Idle;
                    }
                    _ => {}
                }
                if self.view.pairing == Pairing::Idle && self.pairing_code.is_some() && ui.link(tl("Use a QR code instead")).clicked() {
                    self.pairing_code = None;
                }
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some((address, code)) = &mut self.pairing_code {
                    steps(ui, &[tl("On the phone, open Settings > Developer options > Wireless debugging and turn it on."), tl("Tap Pair device with pairing code, and copy what it shows.")]);
                    ui.add_space(4.0);
                    let field = |text, hint: &'static str| TextEdit::singleline(text).hint_text(hint).margin(Margin::symmetric(8, 5)).desired_width(230.0);
                    ui.add(field(address, "192.168.1.5:37199")).on_hover_text(tl("IP address and port"));
                    ui.add(field(code, tl("Six digits")));
                    let ready = address.contains(':') && code.trim().len() >= 6;
                    if ui.add_enabled_ui(ready, |ui| primary_button(ui, tl("Pair"))).inner.clicked() {
                        self.hub.pair_with_code(address, code);
                    }
                } else {
                    steps(ui, &[
                        tl("Connect the phone to the same Wi-Fi as this computer."),
                        tl("On the phone, open Settings > Developer options > Wireless debugging and turn it on."),
                        tl("Tap Pair device with QR code and scan this one. The camera app cannot read it."),
                    ]);
                    muted(ui, tl("Needs Android 11 or later. No Developer options? Tap Build number seven times in About phone."));
                    let waiting = matches!(self.view.pairing, Pairing::Waiting(_));
                    if waiting && self.pairing_since.elapsed().as_secs() > 25 {
                        ui.add(egui::Label::new(RichText::new(tr!("{}  Scanned, and nothing happens? Allow Tapline to find devices when the Mac asks (System Settings > Privacy & Security > Local Network). Guest networks and VPNs also block this.", icon::WARNING)).color(p.warn)).wrap());
                    } else if waiting {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                    }
                }
                if !self.view.paired.is_empty() {
                    section(ui, tl("Paired phones"));
                    muted(ui, tl("They connect by themselves while Wireless debugging is on."));
                    for phone in self.view.paired.clone() {
                        let there = self.view.devices.iter().any(|d| d.status == "device" && crate::sources::wireless::is_phone(&phone.id, &d.serial));
                        ui.horizontal(|ui| {
                            let name = if phone.name.is_empty() { &phone.id } else { &phone.name };
                            ui.label(RichText::new(if there { icon::CHECK_CIRCLE } else { icon::CIRCLE }).color(if there { p.green } else { p.muted }));
                            ui.label(name);
                            muted(ui, if there { tl("Connected") } else { tl("Not on this network") });
                            if ui.link(tl("Forget")).on_hover_text(tl("Stop connecting to it. The phone keeps this computer in its own list")).clicked() {
                                self.hub.forget_phone(&phone.id);
                            }
                        });
                    }
                }
                section(ui, tl("Another kind of phone?"));
                if ui.link(tl("iPhone, or Android without Developer options")).clicked() {
                    self.dialog = Some(Dialog::Phone);
                }
            });
        });
    }

    fn phone_ui(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        if self.setup.is_none() {
            match self.rt.block_on(self.engine.listen_setup(9095)) {
                Ok(l) => self.setup = Some(l),
                Err(e) => return blank(ui, icon::WARNING, tl("Could not open a port for the phone"), &e.to_string()),
            }
        }
        let port = self.setup.as_ref().map_or(0, |l| l.port);
        self.address = self.address.min(self.addresses.len().saturating_sub(1));
        let Some(address) = self.addresses.get(self.address).cloned() else {
            return blank(ui, icon::WIFI_SLASH, tl("This computer is not on a network"), tl("Connect it to the same Wi-Fi as the phone."));
        };
        let url = format!("http://{}:{port}", address.ip);
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.set_width(268.0);
                self.qr_code(ui, &url, 268.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add(egui::Label::new(RichText::new(&url).monospace()).selectable(true));
                    if icon_button(ui, icon::COPY, tl("Copy address")).clicked() {
                        copy(ui, &url);
                    }
                });
                if self.addresses.len() > 1 {
                    let label = |a: &crate::proxy::LanAddress| format!("{} ({})", a.ip, a.interface);
                    egui::ComboBox::from_id_salt("address").width(230.0).selected_text(label(&address)).show_ui(ui, |ui| {
                        for (i, a) in self.addresses.iter().enumerate() {
                            ui.selectable_value(&mut self.address, i, label(a));
                        }
                    });
                }
            });
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                steps(ui, &[
                    tl("Connect the phone to the same Wi-Fi as this computer."),
                    tl("Scan the code with its camera and open the page."),
                    tl("Download the certificate and follow the page to install it."),
                ]);
                muted(ui, tl("Keep this window open until the phone is done."));
                section(ui, tl("Phones"));
                if self.phones.is_empty() {
                    muted(ui, tl("Waiting for a phone to open the page. Guest networks often block this."));
                }
                for phone in &self.phones {
                    let (glyph, text, color) = match phone.step {
                        PhoneStep::Opened => (icon::CIRCLE, tl("opened the page"), p.muted),
                        PhoneStep::Downloaded => (icon::DOWNLOAD_SIMPLE, tl("downloaded it, now install it in Settings"), p.warn),
                        PhoneStep::Trusted => (icon::CHECK_CIRCLE, tl("trusts the certificate"), p.green),
                    };
                    ui.label(RichText::new(format!("{glyph}  {} {text}", phone.name)).color(color));
                }
                section(ui, tl("No cable?"));
                let before = self.settings.allow_lan;
                option(ui, &mut self.settings.allow_lan, tl("Inspect the phone over Wi-Fi"), tl("The page then shows the proxy to enter. Anyone on this network can use it while this is on."));
                if self.settings.allow_lan != before {
                    self.apply_settings();
                }
                self.sync_port(ui);
                ui.add_space(4.0);
                if ui.link(tl("Your app must also trust user certificates")).clicked() {
                    self.dialog = Some(Dialog::Setup(Guide::Android));
                }
            });
        });
    }

    /// Always dark on white with a quiet border, which cameras need in both themes.
    fn qr_code(&mut self, ui: &mut Ui, url: &str, size: f32) {
        if self.qr.as_ref().is_none_or(|(u, _)| u != url) {
            self.qr = qrcode::QrCode::new(url).ok().map(|c| (url.to_owned(), c));
        }
        let Some((_, code)) = &self.qr else { return };
        let (rect, r) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tr!("QR code for {}", url)));
        ui.painter().rect_filled(rect, 8, egui::Color32::WHITE);
        let n = code.width();
        // Whole pixels keep the modules crisp.
        let ppp = ui.ctx().pixels_per_point();
        let module = (size * ppp / (n + 8) as f32).floor() / ppp;
        let origin = rect.center() - vec2(module, module) * (n as f32 / 2.0);
        for (i, c) in code.to_colors().into_iter().enumerate() {
            if c == qrcode::Color::Dark {
                let at = origin + vec2((i % n) as f32, (i / n) as f32) * module;
                ui.painter().rect_filled(egui::Rect::from_min_size(at, vec2(module, module)), 0, egui::Color32::BLACK);
            }
        }
    }

    // -- Setup guide ------------------------------------------------------------------

    fn setup_ui(&mut self, ui: &mut Ui, mut guide: Guide) {
        if segmented(ui, &mut guide, &[(Guide::Android, tl("Android")), (Guide::Ios, "iOS"), (Guide::Web, tl("Web")), (Guide::Terminal, tl("Terminal"))]) {
            self.dialog = Some(Dialog::Setup(guide));
        }
        ui.add_space(6.0);
        let port = self.view.shared_port;
        egui::ScrollArea::vertical().id_salt(guide as u8).auto_shrink(false).show(ui, |ui| {
            ui.set_width(ui.available_width() - 10.0);
            match guide {
                Guide::Android => {
                    if android_guide(ui) {
                        self.dialog = Some(Dialog::Phone);
                    }
                }
                Guide::Ios => {
                    if ios_guide(ui) {
                        self.dialog = Some(Dialog::Phone);
                    }
                }
                Guide::Web => web_guide(ui),
                Guide::Terminal => {
                    section(ui, tl("Send command line traffic through Tapline"));
                    let pem = self.engine.ca().pem_path().display().to_string();
                    code(ui, &tr!("export http_proxy=http://127.0.0.1:{0}\nexport https_proxy=http://127.0.0.1:{0}\nexport CURL_CA_BUNDLE=\"{1}\"\nexport NODE_EXTRA_CA_CERTS=\"{1}\"\nexport REQUESTS_CA_BUNDLE=\"{1}\"", port, pem));
                    muted(ui, tl("This affects only the terminal window you paste it into."));
                }
            }
        });
    }
}

fn option(ui: &mut Ui, on: &mut bool, title: &str, detail: &str) {
    ui.horizontal_top(|ui| {
        if switch(ui, *on, title).clicked() {
            *on = !*on;
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(title);
            muted(ui, detail);
        });
    });
}

fn number(ui: &mut Ui, label: &str, v: &mut u32, range: std::ops::RangeInclusive<u32>, suffix: &str) {
    ui.horizontal(|ui| {
        fixed_label(ui, 170.0, label);
        ui.add(egui::DragValue::new(v).range(range).suffix(suffix));
    });
}

pub(super) fn base_url(f: &Flow) -> String {
    f.url.split('?').next().unwrap_or(&f.url).to_owned()
}

fn last_segment(f: &Flow) -> &str {
    f.path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(&f.host)
}

fn wide(text: &mut String) -> TextEdit<'_> {
    TextEdit::singleline(text).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 5))
}

/// Returns true when the rule should be deleted.
fn rule_editor(ui: &mut Ui, r: &mut Rule) -> bool {
    let p = palette(ui);
    let mut remove = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            remove = icon_button(ui, icon::TRASH, tl("Delete rule")).clicked();
            ui.add(TextEdit::singleline(&mut r.name).desired_width(ui.available_width()).margin(Margin::symmetric(8, 5)).hint_text(tl("Name")));
        });
    });
    section(ui, tl("When a request matches"));
    ui.horizontal(|ui| {
        let shown = if r.method.is_empty() { tl("Any method") } else { &r.method };
        egui::ComboBox::from_id_salt("rule_method").width(100.0).selected_text(shown).show_ui(ui, |ui| {
            ui.selectable_value(&mut r.method, String::new(), tl("Any method"));
            for m in super::client::METHODS {
                ui.selectable_value(&mut r.method, m.to_owned(), m);
            }
        });
        ui.add(wide(&mut r.pattern).font(theme::mono(theme::MONO)).hint_text("/v1/login  or  https://*.example.com/v1/*"));
    });
    muted(ui, tl("Part of a URL, a full address, or a pattern with *."));
    section(ui, tl("Do this"));
    let current = r.action.label();
    egui::ComboBox::from_id_salt("rule_action").width(170.0).selected_text(current).show_ui(ui, |ui| {
        for a in Action::defaults() {
            let label = a.label();
            if ui.selectable_label(label == current, label).clicked() && label != current {
                r.action = a;
            }
        }
    });
    if let Some(problem) = r.problem() {
        ui.label(RichText::new(format!("{}  {problem}", icon::WARNING)).color(p.warn));
    }
    ui.add_space(2.0);
    match &mut r.action {
        Action::Block => {
            muted(ui, tl("The app gets a 403 and nothing reaches the server."));
        }
        Action::Delay { ms } => {
            ui.horizontal(|ui| {
                ui.label(tl("Wait"));
                ui.add(egui::DragValue::new(ms).range(0..=120_000).speed(50).suffix(" ms"));
                ui.label(tl("before sending"));
            });
        }
        Action::Redirect { target } => {
            ui.add(wide(target).font(theme::mono(theme::MONO)));
            muted(ui, tl("Path and query stay the same."));
        }
        Action::SetHeader { name, value } => {
            ui.add(wide(name).hint_text(tl("Header name")));
            ui.add(wide(value).hint_text(tl("Value")));
        }
        Action::EditJson { path, value } => {
            ui.label(tl("Where"));
            ui.add(wide(path).font(theme::mono(theme::MONO)));
            muted(ui, tl("Use [*] instead of a number to change every item of a list."));
            ui.label(tl("New value"));
            ui.add(TextEdit::multiline(value).code_editor().desired_rows(3).desired_width(f32::INFINITY));
            let kind = match crate::jsonpath::parse_value(value) {
                serde_json::Value::String(_) => "text",
                serde_json::Value::Number(_) => tl("a number"),
                serde_json::Value::Bool(_) => tl("true or false"),
                serde_json::Value::Null => "null",
                _ => tl("an object or list"),
            };
            muted(ui, tr!("The app will receive {}.", kind));
        }
        Action::Pause { request, response } => {
            check(ui, request, tl("Before the request is sent"));
            check(ui, response, tl("Before the app gets the response"));
            muted(ui, tl("A window opens where you can change it. Apps usually wait 10 to 30 seconds."));
        }
        Action::Mock { status, headers, body } => {
            ui.horizontal(|ui| {
                ui.label(tl("Status"));
                ui.add(egui::DragValue::new(status).range(200..=599));
            });
            ui.add(TextEdit::multiline(headers).code_editor().desired_rows(2).desired_width(f32::INFINITY).hint_text(tl("Header: value, one per line")));
            egui::ScrollArea::vertical().id_salt("mock").auto_shrink(false).show(ui, |ui| {
                let h = ui.available_height() - 4.0;
                ui.add(TextEdit::multiline(body).code_editor().desired_width(f32::INFINITY).min_size(vec2(0.0, h)).hint_text(tl("Response body")));
            });
        }
    }
    remove
}

fn code(ui: &mut Ui, text: &str) {
    let p = palette(ui);
    egui::Frame::new().fill(p.hover).corner_radius(6).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if icon_button(ui, icon::COPY, tl("Copy")).clicked() {
                    copy(ui, text);
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).monospace()).wrap().selectable(true));
                });
            });
        });
    });
}

fn steps(ui: &mut Ui, list: &[&str]) {
    let p = palette(ui);
    for (i, s) in list.iter().enumerate() {
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(format!("{}.", i + 1)).color(p.muted));
            ui.add(egui::Label::new(*s).wrap());
        });
    }
}

/// Returns true when the QR code was asked for.
fn android_guide(ui: &mut Ui) -> bool {
    section(ui, tl("Debug builds: nothing to do"));
    ui.add(egui::Label::new(tl("With a cable, or paired over Wi-Fi, Tapline lets debuggable apps trust it while they run, the way Android Studio's inspectors work. Nothing is installed on the phone, and nothing in the app changes.")).wrap());
    section(ui, tl("Release builds: 1. Let the app trust user certificates"));
    muted(ui, tl("Since Android 7, apps ignore certificates installed by the user unless they opt in. Use this for internal builds only, never for the one in the store. Create res/xml/network_security_config.xml in their source folder:"));
    code(ui, r#"<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <base-config>
        <trust-anchors>
            <certificates src="system" />
            <certificates src="user" />
        </trust-anchors>
    </base-config>
</network-security-config>"#);
    muted(ui, tl("Then point to it in the application tag of AndroidManifest.xml."));
    code(ui, r#"android:networkSecurityConfig="@xml/network_security_config""#);
    section(ui, tl("Release builds: 2. Install the certificate"));
    ui.label(tl("With a cable or emulator, turn on the device in the sidebar and choose \"Install certificate\". Without one, scan a QR code."));
    let qr = ui.button(tr!("{}  Show QR code", icon::QR_CODE)).clicked();
    steps(ui, &[
        tl("Emulators with a Google APIs image: done automatically, for every app, until the emulator restarts. Step 1 is not needed."),
        tl("Phones and Play Store emulators: Tapline copies the file to Downloads. In Settings, search for \"CA certificate\", choose Install anyway and pick tapline-ca.crt."),
    ]);
    section(ui, tl("Still locked or missing?"));
    steps(ui, &[
        tl("Certificate pinning (OkHttp CertificatePinner) always refuses. Leave it out of internal builds."),
        tl("Clients built with Proxy.NO_PROXY skip the proxy. So does Flutter's HttpClient until you set findProxy."),
        tl("Restart the app after installing the certificate."),
        tl("Remove the certificate from the phone when you no longer need it."),
    ]);
    qr
}

/// Returns true when the QR code was asked for.
fn ios_guide(ui: &mut Ui) -> bool {
    section(ui, "iOS Simulator");
    steps(ui, &[
        tl("Boot the simulator. It appears under This Mac when Xcode is installed."),
        tl("Choose \"Trust certificate\" next to it."),
        tl("Turn on System proxy. The simulator uses the network settings of the Mac."),
    ]);
    section(ui, tl("iPhone or iPad"));
    let qr = ui.button(tr!("{}  Show QR code", icon::QR_CODE)).clicked();
    steps(ui, &[
        tl("Turn on \"Inspect the phone over Wi-Fi\" next to the code, then scan it."),
        tl("The page has the certificate, where to trust it, and the proxy to enter."),
        tl("Remove the proxy from the Wi-Fi settings when you are done."),
    ]);
    qr
}

fn web_guide(ui: &mut Ui) {
    section(ui, tl("Inspect a web page"));
    steps(ui, &[
        tl("Type an address in the sidebar if you like, such as localhost:3000."),
        tl("Turn on a browser. A separate window opens with its own profile, and HTTPS works right away."),
        tl("Close that window when you are done. Your normal browser is not changed."),
    ]);
    section(ui, tl("Good to know"));
    muted(ui, tl("Requests to localhost are captured too. The window has its own cookies, so sign in to your site once; it is remembered for next time."));
}
