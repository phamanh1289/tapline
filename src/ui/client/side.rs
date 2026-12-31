//! Collections and history in the sidebar, and the dialogs that belong to them.

use crate::i18n::{count, of, tl, tr};
use super::editor::{AppHeaders, outcome, sign_in};
use super::fields::{Table, choice};
use super::{Ask, Plan, Traffic, accept};
use crate::api::*;
use crate::ui::App;
use crate::ui::theme::{Palette, palette, semibold};
use crate::ui::widgets::*;
use egui::{Align2, FontId, RichText, Sense, TextEdit, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

enum Act {
    Open(Id),
    Copy(Id),
    New(Id),
    NewFolder(Id),
    Run(Id),
    SignIn(Id),
    Rename(Id, String),
    Export(Id),
    Delete(Id, String, usize),
}

impl App {
    pub(in crate::ui) fn client_side(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let items = [(false, tl("Collections").to_owned()), (true, tl("History").to_owned())];
            if let Some(h) = tabs(ui, "client-side", self.client.history, &items) {
                self.client.history = h;
            }
        });
        ui.add_space(8.0);
        let hint = if self.client.history { tl("Find in history") } else { tl("Find a request") };
        clearable(ui, "client-find", &mut self.client.find, hint.into(), ui.available_width() - 18.0);
        ui.add_space(6.0);
        if self.client.history { self.history(ui) } else { self.collections(ui) }
    }

    fn collections(&mut self, ui: &mut Ui) {
        let find = self.client.find.trim().to_lowercase();
        let open = self.client.tabs.get(self.client.open).and_then(|t| t.saved);
        let mut act = None;
        ui.spacing_mut().item_spacing.y = 1.0;
        for f in &self.client.lib.collections {
            folder(ui, f, 0, &find, open, &mut act);
        }
        if self.client.lib.collections.is_empty() {
            muted(ui, tl("Saved requests are kept here. Save one with Cmd+S, or import a collection from Postman or Hoppscotch."));
        }
        ui.add_space(6.0);
        if ui.link(tr!("{}  New collection", icon::PLUS)).clicked() {
            let id = self.client.lib.add_collection(Folder { name: tl("New collection").into(), ..Default::default() });
            self.client.ask = Some(Ask::Rename { id, name: tl("New collection").into() });
        }
        if let Some(a) = act {
            self.act(a);
        }
    }

    fn act(&mut self, a: Act) {
        let c = &mut self.client;
        match a {
            Act::Open(id) => {
                if let Some(r) = c.lib.request(id).cloned() {
                    c.open(r, Some(id));
                }
            }
            Act::Copy(id) => {
                if let Some(r) = c.lib.request(id).cloned() {
                    c.open(Request { id: 0, name: tr!("{} copy", r.title()), ..r }, None);
                }
            }
            Act::New(folder) => {
                let id = c.lib.new_id();
                let r = Request { id, name: tl("New request").into(), ..Default::default() };
                if let Some(f) = c.lib.folder(folder) {
                    f.requests.push(r.clone());
                    c.open(r, Some(id));
                    c.ask = Some(Ask::Rename { id, name: tl("New request").into() });
                }
            }
            Act::NewFolder(parent) => {
                let id = c.lib.new_id();
                if let Some(f) = c.lib.folder(parent) {
                    f.folders.push(Folder { id, name: tl("New folder").into(), ..Default::default() });
                    c.ask = Some(Ask::Rename { id, name: tl("New folder").into() });
                }
            }
            Act::Run(id) => c.start_run(&self.store, id, None),
            Act::SignIn(id) => c.ask = Some(Ask::SignIn { id }),
            Act::Rename(id, name) => c.ask = Some(Ask::Rename { id, name }),
            Act::Delete(id, name, count) => c.ask = Some(Ask::Delete { id, name, count }),
            Act::Export(id) => {
                let Some(f) = c.lib.folder(id) else { return };
                let data = serde_json::to_vec_pretty(&files::postman(f)).unwrap_or_default();
                let name: String = f.name.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
                match crate::ui::save_file(&format!("{name}.postman_collection.json"), &data) {
                    Some(Ok(())) => self.toast(false, tl("Exported. Postman and Hoppscotch can import this file")),
                    Some(Err(e)) => self.toast(true, tr!("Could not save: {}", e)),
                    None => {}
                }
            }
        }
    }

    fn history(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let find = self.client.find.trim().to_lowercase();
        let shown: Vec<usize> = self.client.lib.history.iter().enumerate()
            .filter(|(_, s)| find.is_empty() || s.request.url.to_lowercase().contains(&find) || s.request.title().to_lowercase().contains(&find))
            .map(|(i, _)| i)
            .collect();
        if shown.is_empty() {
            muted(ui, if find.is_empty() { tl("Requests you send are listed here.") } else { tl("Nothing found.") });
            return;
        }
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let mut open = None;
        for i in &shown {
            let s = &self.client.lib.history[*i];
            let status = s.status.map_or(tl("Failed").to_owned(), |c| c.to_string());
            let color = s.status.map_or(p.error, |c| status_color(p, c));
            let ago = match now - s.at {
                t if t < 60 => tl("now").to_owned(),
                t if t < 3600 => tr!("{} min", t / 60),
                t if t < 86_400 => format!("{} h", t / 3600),
                t => format!("{} d", t / 86_400),
            };
            let r = row(ui, p, 0, &s.request.method, s.request.title(), false, Some((&status, color)), &ago);
            if r.on_hover_text(&s.request.url).clicked() {
                open = Some(s.request.clone());
            }
        }
        ui.add_space(6.0);
        if ui.link(tl("Clear history")).clicked() {
            self.client.lib.history.clear();
        }
        if let Some(r) = open {
            self.client.open(Request { id: 0, ..r }, None);
        }
    }

    pub(super) fn client_dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut ask) = self.client.ask.take() else { return };
        let (title, size) = match &ask {
            Ask::Save { .. } => (tl("Save request").to_owned(), vec2(420.0, 230.0)),
            Ask::Rename { .. } => (tl("Rename").to_owned(), vec2(380.0, 110.0)),
            Ask::Delete { name, .. } => (tr!("Delete {}?", name), vec2(400.0, 100.0)),
            Ask::SignIn { .. } => (tl("Authorization for this folder").to_owned(), vec2(520.0, 260.0)),
            Ask::Environments { .. } => (tl("Variables").to_owned(), vec2(820.0, 480.0)),
            Ask::Run => (tl("Run").to_owned(), vec2(680.0, 480.0)),
            Ask::Confirm { title, .. } => (title.clone(), vec2(440.0, 130.0)),
            Ask::Traffic(_) => (tl("Collection from traffic").to_owned(), vec2(560.0, 400.0)),
        };
        let size = size.min(ctx.content_rect().size() - vec2(90.0, 80.0));
        let frame = egui::Frame::window(&ctx.global_style()).inner_margin(egui::Margin::symmetric(20, 16));
        let modal = egui::Modal::new(egui::Id::unique("client-dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(size.x);
            ui.set_height(size.y);
            let mut close = false;
            ui.horizontal(|ui| {
                ui.label(RichText::new(title).font(semibold(18.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = icon_button(ui, icon::X, tl("Close (Esc)")).clicked();
                });
            });
            ui.add_space(6.0);
            close | self.ask_ui(ui, &mut ask)
        });
        if !modal.inner && !modal.should_close() {
            self.client.ask.get_or_insert(ask);
        } else if matches!(ask, Ask::Run) && let Some(run) = self.client.run.take() && let Some((_, call)) = run.current {
            self.engine.cancel(call.id);
        }
    }

    /// Returns true when the dialog is finished.
    fn ask_ui(&mut self, ui: &mut Ui, ask: &mut Ask) -> bool {
        let p = palette(ui);
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let c = &mut self.client;
        let line = |ui: &mut Ui, text: &mut String| {
            let r = ui.add(TextEdit::singleline(text).margin(egui::Margin::symmetric(8, 6)).desired_width(f32::INFINITY));
            if ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
        };
        match ask {
            Ask::Save { name, folder, new_folder } => {
                title(ui, tl("Name"));
                line(ui, name);
                title(ui, tl("Collection"));
                let mut options = vec![];
                for f in &c.lib.collections {
                    places(f, "", &mut options);
                }
                let mut options: Vec<(Option<Id>, &str)> = options.iter().map(|(id, n)| (Some(*id), n.as_str())).collect();
                options.push((None, tl("New collection")));
                choice(ui, "save-in", folder, &options, ui.available_width());
                if folder.is_none() {
                    ui.add(TextEdit::singleline(new_folder).margin(egui::Margin::symmetric(8, 6)).desired_width(f32::INFINITY));
                }
                ui.add_space(8.0);
                if !(primary_button(ui, tl("Save")).clicked() || enter) {
                    return false;
                }
                let id = c.lib.new_id();
                let to = folder.unwrap_or_else(|| c.lib.add_collection(Folder { name: new_folder.clone(), ..Default::default() }));
                let (Some(t), Some(f)) = (c.tabs.get_mut(c.open), c.lib.folder(to)) else { return true };
                t.request.name = name.trim().to_owned();
                t.request.id = id;
                f.requests.push(t.request.clone());
                (t.saved, t.original) = (Some(id), t.request.clone());
                if let Some(flow) = t.flow.clone().filter(|f| f.status.is_some_and(|s| (200..300).contains(&s))) {
                    accept(&mut c.lib, id, &flow);
                }
                true
            }
            Ask::Rename { id, name } => {
                line(ui, name);
                ui.add_space(8.0);
                if !(primary_button(ui, tl("Rename")).clicked() || enter) || name.trim().is_empty() {
                    return false;
                }
                let name = name.trim().to_owned();
                if let Some(f) = c.lib.folder(*id) {
                    f.name = name;
                } else if let Some(r) = c.lib.request(*id) {
                    r.name.clone_from(&name);
                    if let Some(t) = c.tabs.iter_mut().find(|t| t.saved == Some(*id)) {
                        t.original.name.clone_from(&name);
                        t.request.name = name;
                    }
                }
                true
            }
            Ask::Delete { id, count, .. } => {
                if *count > 0 {
                    ui.label(if *count == 1 { tl("Its request is deleted too.").to_owned() } else { tr!("Its {} requests are deleted too.", count) });
                }
                ui.label(tl("This cannot be undone."));
                ui.add_space(8.0);
                let label = RichText::new(tl("Delete")).color(p.error);
                if !ui.add(egui::Button::new(label).stroke(egui::Stroke::new(1.0, p.error))).clicked() {
                    return false;
                }
                c.lib.remove(*id);
                // Open tabs stay, as requests that are not saved.
                for i in 0..c.tabs.len() {
                    if c.tabs[i].saved.is_some_and(|s| c.lib.request(s).is_none()) {
                        c.tabs[i].saved = None;
                    }
                }
                true
            }
            Ask::SignIn { id } => {
                let vars = c.lib.variables();
                let app = AppHeaders::devices(&self.store.lock().live);
                muted(ui, tl("Used by every request inside that is set to \"From the folder\"."));
                if let Some(f) = c.lib.folder(*id) {
                    sign_in(ui, &mut f.auth, None, &vars, &app);
                }
                false
            }
            Ask::Environments { shown } => {
                self.environments(ui, p, shown);
                false
            }
            Ask::Run => {
                self.run_ui(ui, p);
                false
            }
            Ask::Confirm { text, plan, .. } => {
                ui.label(text.as_str());
                ui.add_space(12.0);
                let mut picked = None;
                ui.horizontal(|ui| {
                    let label = if matches!(plan, Plan::Run(_)) { tl("Run everything") } else { tl("Send") };
                    if ui.add(egui::Button::new(RichText::new(label).color(p.error)).stroke(egui::Stroke::new(1.0, p.error))).clicked() {
                        picked = Some(true);
                    }
                    if matches!(plan, Plan::Run(_)) && ui.button(tl("Skip those")).on_hover_text(tl("Runs only what reads data")).clicked() {
                        picked = Some(false);
                    }
                    if ui.button(tl("Cancel")).clicked() {
                        plan.clone_from(&Plan::Nothing);
                        picked = Some(false);
                    }
                });
                let Some(all) = picked else { return false };
                match plan {
                    Plan::Send => c.send(&self.engine, &self.store, true),
                    Plan::Compare(id) => c.compare(&self.engine, &self.store, *id, true),
                    Plan::Run(folder) => c.start_run(&self.store, *folder, Some(all)),
                    Plan::Nothing => {}
                }
                true
            }
            Ask::Traffic(t) => {
                if !self.traffic_ui(ui, t) {
                    return false;
                }
                let text = self.client.build(t);
                self.toast(false, text);
                true
            }
        }
    }

    /// Returns true when it should be built.
    fn traffic_ui(&mut self, ui: &mut Ui, t: &mut Traffic) -> bool {
        let lib = &self.client.lib;
        muted(ui, tl("One request for each endpoint, with ids and server as variables. Passwords and tokens are left out; the sign-in is taken from the app each time."));
        title(ui, tl("Servers"));
        egui::ScrollArea::vertical().max_height(130.0).show(ui, |ui| {
            for (origin, n, on) in &mut t.servers {
                ui.horizontal(|ui| {
                    check(ui, on, collect::short(origin));
                    muted(ui, count(*n, "endpoint"));
                });
            }
        });
        let width = ui.available_width() - 4.0;
        title(ui, tl("Collection"));
        let mut options: Vec<(Option<Id>, &str)> = vec![(None, tl("New collection"))];
        options.extend(lib.collections.iter().map(|f| (Some(f.id), f.name.as_str())));
        choice(ui, "traffic-into", &mut t.into, &options, width);
        if t.into.is_none() {
            ui.add(TextEdit::singleline(&mut t.name).margin(egui::Margin::symmetric(8, 6)).desired_width(f32::INFINITY));
        } else {
            muted(ui, tl("Only endpoints that are not there yet are added."));
        }
        title(ui, tl("Environment"));
        let mut options: Vec<(Option<Id>, &str)> = vec![(None, tl("New environment"))];
        options.extend(lib.environments.iter().map(|e| (Some(e.id), e.name.as_str())));
        choice(ui, "traffic-environment", &mut t.environment, &options, width);
        ui.add_space(10.0);
        let ready = t.servers.iter().any(|s| s.2) && (t.into.is_some() || !t.name.trim().is_empty());
        ui.add_enabled_ui(ready, |ui| primary_button(ui, tl("Build collection")).clicked()).inner
    }

    fn environments(&mut self, ui: &mut Ui, p: &Palette, shown: &mut Option<Id>) {
        let lib = &mut self.client.lib;
        let vars = lib.variables();
        muted(ui, tl("Write {{name}} anywhere in a request. {{$uuid}}, {{$timestamp}}, {{$isoTimestamp}} and {{$randomInt}} are made up each time."));
        ui.add_space(6.0);
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(vec2(190.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(190.0);
                ui.spacing_mut().item_spacing.y = 1.0;
                let mut pick = |ui: &mut Ui, id: Option<Id>, name: &str, active: bool| {
                    let (rect, r) = ui.allocate_exact_size(vec2(190.0, 30.0), Sense::click());
                    if *shown == id || r.hovered() {
                        ui.painter().rect_filled(rect, 6, if *shown == id { p.selected } else { p.hover });
                    }
                    ui.painter().text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, name, FontId::proportional(13.5), p.ink);
                    if active {
                        ui.painter().text(rect.right_center() - vec2(10.0, 0.0), Align2::RIGHT_CENTER, icon::CHECK, FontId::proportional(13.0), p.accent);
                    }
                    if r.on_hover_text(if active { tl("In use") } else { "" }).clicked() {
                        *shown = id;
                    }
                };
                pick(ui, None, tl("Shared"), false);
                for e in &lib.environments {
                    pick(ui, Some(e.id), &e.name, lib.active == Some(e.id));
                }
                ui.add_space(6.0);
                if ui.link(tr!("{}  New environment", icon::PLUS)).clicked() {
                    *shown = Some(lib.add_environment(Environment { name: tl("New environment").into(), ..Default::default() }));
                }
            });
            ui.add_space(8.0);
            ui.vertical(|ui| {
                let table = Table { key: tl("Name"), value: tl("Value"), secrets: true, ..Default::default() };
                let Some(id) = *shown else {
                    muted(ui, tl("These work in every environment. A variable of the same name in the environment wins."));
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| table.show(ui, "globals", &mut lib.globals, &vars));
                    return;
                };
                let (mut activate, mut delete) = (false, false);
                if let Some(e) = lib.environments.iter_mut().find(|e| e.id == id) {
                    ui.horizontal(|ui| {
                        ui.add(TextEdit::singleline(&mut e.name).margin(egui::Margin::symmetric(8, 6)).desired_width(220.0));
                        ui.add_enabled_ui(lib.active != Some(id), |ui| activate = ui.button(tl("Use this one")).clicked());
                        delete = icon_button(ui, icon::TRASH, tl("Delete this environment")).clicked();
                    });
                    check(ui, &mut e.production, tl("Production: ask before sending anything that can change data"));
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| ui.push_id(id, |ui| table.show(ui, "variables", &mut e.variables, &vars)));
                }
                if activate {
                    lib.active = Some(id);
                }
                if delete {
                    lib.environments.retain(|e| e.id != id);
                    if lib.active == Some(id) {
                        lib.active = None;
                    }
                    *shown = None;
                }
            });
        });
    }

    fn run_ui(&mut self, ui: &mut Ui, p: &Palette) {
        let Some(run) = &self.client.run else { return };
        let done = run.current.is_none() && run.queue.is_empty();
        let bad = run.rows.iter().filter(|r| r.ok == Some(false)).count();
        ui.horizontal(|ui| {
            if done {
                let (glyph, color, text) = if bad == 0 {
                    (icon::CHECK_CIRCLE, p.green, tr!("All {} requests in {} worked", run.rows.len(), run.name))
                } else {
                    (icon::X_CIRCLE, p.error, tr!("{} of {} requests in {} failed", bad, run.rows.len(), run.name))
                };
                ui.label(RichText::new(glyph).size(18.0).color(color));
                ui.label(RichText::new(text).font(semibold(14.0)));
            } else {
                ui.spinner();
                ui.label(of(run.rows.len(), run.rows.len() + run.queue.len()));
            }
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(!done).show(ui, |ui| {
            for r in &run.rows {
                ui.horizontal(|ui| {
                    match r.ok {
                        Some(ok) => {
                            let (glyph, color) = if ok { (icon::CHECK_CIRCLE, p.green) } else { (icon::X_CIRCLE, p.error) };
                            ui.label(RichText::new(glyph).size(16.0).color(color));
                        }
                        None => drop(ui.add(egui::Spinner::new().size(14.0))),
                    }
                    ui.label(RichText::new(&r.method).font(semibold(11.0)).color(method_color(p, &r.method)));
                    ui.label(&r.name);
                    muted(ui, &r.summary);
                });
                for o in &r.outcomes {
                    ui.horizontal(|ui| {
                        ui.add_space(24.0);
                        outcome(ui, p, o.ok, &o.text);
                    });
                }
            }
        });
    }
}

fn places(f: &Folder, above: &str, out: &mut Vec<(Id, String)>) {
    let name = if above.is_empty() { f.name.clone() } else { format!("{above} / {}", f.name) };
    out.push((f.id, name.clone()));
    f.folders.iter().for_each(|f| places(f, &name, out));
}

fn matches(f: &Folder, find: &str) -> bool {
    f.requests.iter().any(|r| hit(r, find)) || f.folders.iter().any(|f| matches(f, find))
}
fn hit(r: &Request, find: &str) -> bool {
    find.is_empty() || r.title().to_lowercase().contains(find) || r.url.to_lowercase().contains(find)
}

fn folder(ui: &mut Ui, f: &Folder, depth: usize, find: &str, open: Option<Id>, act: &mut Option<Act>) {
    if !find.is_empty() && !matches(f, find) {
        return;
    }
    let p = palette(ui);
    let memory = ui.scope_id().with(("folder", f.id));
    let mut shown = ui.data(|d| d.get_temp::<bool>(memory)).unwrap_or(depth == 0);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, shown, &f.name));
    hover(ui, p, &r, rect, false);
    let left = rect.left() + depth as f32 * 14.0;
    let turn = ui.ctx().animate_bool_responsive(memory, shown || !find.is_empty());
    chevron(ui.painter(), pos2(left + 6.0, rect.center().y), turn, p.muted);
    let count = ui.painter().layout_no_wrap(f.count().to_string(), FontId::proportional(12.0), p.muted);
    let mut job = egui::text::LayoutJob::simple_singleline(f.name.clone(), semibold(13.0), p.ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.right() - left - 34.0 - count.size().x);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(left + 18.0, rect.center().y - g.size().y / 2.0), g, p.ink);
    let dots = egui::Rect::from_center_size(pos2(rect.right() - 6.0, rect.center().y), vec2(24.0, 24.0));
    let more = ui.interact(dots, r.id.with("more"), Sense::click()).on_hover_text(tl("More"));
    more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("More for {}", f.name)));
    if r.contains_pointer() || more.has_focus() {
        if more.hovered() {
            ui.painter().rect_filled(dots, 5, p.line);
        }
        ui.painter().text(dots.center(), Align2::CENTER_CENTER, icon::DOTS_THREE_VERTICAL, FontId::proportional(16.0), p.ink);
    } else {
        ui.painter().galley(pos2(rect.right() - count.size().x, rect.center().y - count.size().y / 2.0), count, p.muted);
    }
    if r.clicked() {
        shown = !shown;
        ui.data_mut(|d| d.insert_temp(memory, shown));
    }
    let mut menu = |ui: &mut Ui| {
        ui.set_min_width(190.0);
        let mut item = |ui: &mut Ui, text: &str, a: Act| {
            if ui.button(text).clicked() {
                *act = Some(a);
            }
        };
        item(ui, tl("New request"), Act::New(f.id));
        item(ui, tl("New folder"), Act::NewFolder(f.id));
        ui.add_enabled_ui(f.count() > 0, |ui| item(ui, tl("Run all requests"), Act::Run(f.id)));
        ui.separator();
        item(ui, tl("Authorization"), Act::SignIn(f.id));
        item(ui, tl("Rename"), Act::Rename(f.id, f.name.clone()));
        item(ui, tl("Export for Postman"), Act::Export(f.id));
        item(ui, tl("Delete"), Act::Delete(f.id, f.name.clone(), f.count()));
    };
    egui::Popup::menu(&more).show(&mut menu);
    r.context_menu(menu);
    if !shown && find.is_empty() {
        return;
    }
    for sub in &f.folders {
        folder(ui, sub, depth + 1, find, open, act);
    }
    for q in f.requests.iter().filter(|q| hit(q, find)) {
        let r = row(ui, p, depth + 1, &q.method, q.title(), open == Some(q.id), None, "");
        if r.clicked() {
            *act = Some(Act::Open(q.id));
        }
        r.on_hover_text(&q.url).context_menu(|ui| {
            if ui.button(tl("Duplicate")).clicked() {
                *act = Some(Act::Copy(q.id));
            }
            if ui.button(tl("Rename")).clicked() {
                *act = Some(Act::Rename(q.id, q.title().to_owned()));
            }
            if ui.button(tl("Delete")).clicked() {
                *act = Some(Act::Delete(q.id, q.title().to_owned(), 0));
            }
        });
    }
}

fn hover(ui: &Ui, p: &Palette, r: &egui::Response, rect: egui::Rect, on: bool) {
    let t = ui.ctx().animate_bool_responsive(r.id.with("hover"), r.hovered() || r.has_focus());
    let fill = if on { p.selected } else { p.hover.gamma_multiply(t) };
    ui.painter().rect_filled(rect.expand2(vec2(6.0, 0.0)), 6, fill);
}

#[expect(clippy::too_many_arguments)]
fn row(ui: &mut Ui, p: &Palette, depth: usize, method: &str, name: &str, on: bool, status: Option<(&str, egui::Color32)>, note: &str) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("{method} {name}")));
    hover(ui, p, &r, rect, on);
    let left = rect.left() + depth as f32 * 14.0;
    let y = rect.center().y;
    let short = if method.len() > 6 { &method[..3] } else { method };
    ui.painter().text(pos2(left, y), Align2::LEFT_CENTER, short, semibold(10.0), method_color(p, method));
    let mut right = rect.right();
    let note = ui.painter().layout_no_wrap(note.to_owned(), FontId::proportional(11.5), p.muted);
    ui.painter().galley(pos2(right - note.size().x, y - note.size().y / 2.0), note.clone(), p.muted);
    right -= note.size().x + 8.0;
    if let Some((text, color)) = status {
        let g = ui.painter().layout_no_wrap(text.to_owned(), semibold(11.0), color);
        ui.painter().galley(pos2(right - g.size().x, y - g.size().y / 2.0), g.clone(), color);
        right -= g.size().x + 8.0;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), FontId::proportional(13.0), p.ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(right - left - 46.0);
    let g = ui.painter().layout_job(job);
    ui.painter().galley(pos2(left + 44.0, y - g.size().y / 2.0), g, p.ink);
    r
}
