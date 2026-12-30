// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View › Open in New Window (#287, `view.newWindow`): the calendar or the contacts in a window of
//! their own, beside whatever the main window shows.
//!
//! Such a window draws its module with the main window's code, over the same mailbox. What says
//! where a module is and what is selected in it is the session's, and there is one session, so each
//! window keeps its own copy and has it stand in the session's place while it is laid out, while its
//! keys run, and while a dialog it opened is ([`inside`]). Everything else (the mailbox, undo, the
//! preferences, which calendars are ticked) is every window's alike.
//!
//! The window stays on its module. A command run in it that goes to another one (a contact's recent
//! mail, New Email, Ctrl+1) takes the main window there.

use egui::{LayerId, Ui};
use mailcraft_engine::{Module, Selection, ViewState};
use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;
use crate::theme::Tokens;
use crate::windows::DialogOwner;

/// The modules that can be opened in a window of their own.
pub(crate) const MODULES: [Module; 2] = [Module::Calendar, Module::People];

/// The size such a window first opens at, in points.
pub(crate) const SIZE: [f32; 2] = [1100.0, 760.0];

/// The room between the panes and the window's left, right and bottom edges: the main window's,
/// and the ribbon's.
pub(crate) const MARGIN: i8 = 8;

/// The least size of the calendar's window: under it the week's day names, the dates above them or
/// the list of calendars can't be read. It fits a 1024×768 screen.
const CALENDAR_MIN: [f32; 2] = [616.0, 508.0];

/// The least size of the contacts' window: the list, and beside it what an empty card says.
const PEOPLE_MIN: [f32; 2] = [496.0, 368.0];

/// The least size of the window of `module`.
pub(crate) fn min_size(module: Module) -> [f32; 2] {
    match module {
        Module::People => PEOPLE_MIN,
        _ => CALENDAR_MIN,
    }
}

/// The tabs of its ribbon.
const TABS: [&str; 2] = ["Home", "View"];

/// Height of the row with People's search box.
const SEARCH_ROW: f32 = 36.0;

/// Height of the row that says what became of something done in the window.
const SAID_ROW: f32 = 26.0;

thread_local! {
    /// The window of a module's own being laid out, by its number (0: the main window), and its layer.
    static HERE: std::cell::Cell<(u64, Option<LayerId>)> = const { std::cell::Cell::new((0, None)) };
}

/// The number of the module's window being laid out; 0 for the main window.
pub(crate) fn here() -> u64 {
    HERE.with(|here| here.get().0)
}

/// The layer the module being laid out is drawn on: its window's, where that is inside the main
/// one, else the background.
pub(crate) fn layer() -> LayerId {
    HERE.with(|here| here.get().1).unwrap_or(crate::keys::main_layer())
}

/// The egui id of something of a module that each window has for itself (the month the date
/// navigator shows, a drag, the search box).
pub(crate) fn id(name: &'static str) -> egui::Id {
    match here() {
        0 => egui::Id::unique(name),
        window => egui::Id::unique((name, window)),
    }
}

/// A module in a window of its own: where it is, and what is selected in it.
pub(crate) struct ModuleWindow {
    pub(crate) module: Module,
    /// Which tab of its ribbon is in view.
    tab: &'static str,
    /// Of the view, only the module's own part is this window's ([`ModuleWindow::swap`]).
    pub(crate) view: ViewState,
    pub(crate) sel: Selection,
    picked: Vec<Id>,
    search_text: String,
    search_focus: bool,
    after_search: Option<(String, u8)>,
    address_book: Option<crate::address_book::AddressBook>,
    /// The mailbox it was opened on ([`mailcraft_engine::Session::openings`]).
    pub(crate) opening: u64,
    /// The mailbox's revision its selection was last put right for.
    rev: u64,
    /// What the status bar last said of something done in this window, and when: it is said here
    /// too, since the main window may be minimized or on another monitor.
    said: Option<(String, f64)>,
}

impl ModuleWindow {
    fn new(app: &MailApp, module: Module) -> Self {
        let mut view = app.session.view.clone();
        // It has no switch between the modules.
        (view.module, view.nav_foot, view.folder_pane, view.folder_list) = (module, false, true, false);
        view.people_search.clear();
        view.people_book = None;
        ModuleWindow {
            module,
            tab: "Home",
            view,
            sel: Selection::default(),
            picked: Vec::new(),
            search_text: String::new(),
            search_focus: false,
            after_search: None,
            address_book: None,
            opening: app.session.openings(),
            rev: app.session.rev(),
            said: None,
        }
    }

    /// Change what is this window's for what is in the session.
    fn swap(&mut self, app: &mut MailApp) {
        use std::mem::swap;
        let (theirs, ours) = (&mut app.session.view, &mut self.view);
        swap(&mut theirs.module, &mut ours.module);
        swap(&mut theirs.nav_foot, &mut ours.nav_foot);
        swap(&mut theirs.folder_pane, &mut ours.folder_pane);
        swap(&mut theirs.folder_list, &mut ours.folder_list);
        match self.module {
            Module::Calendar => {
                swap(&mut theirs.calendar, &mut ours.calendar);
                swap(&mut theirs.date, &mut ours.date);
                swap(&mut theirs.days, &mut ours.days);
                swap(&mut theirs.weeks, &mut ours.weeks);
                swap(&mut theirs.in_calendar, &mut ours.in_calendar);
                swap(&mut theirs.overlay, &mut ours.overlay);
                swap(&mut theirs.overlay_front, &mut ours.overlay_front);
            }
            Module::People => {
                swap(&mut theirs.people_search, &mut ours.people_search);
                swap(&mut theirs.people_sort, &mut ours.people_sort);
                swap(&mut theirs.people_account, &mut ours.people_account);
                swap(&mut theirs.people_folder, &mut ours.people_folder);
                swap(&mut theirs.people_book, &mut ours.people_book);
            }
            Module::Mail | Module::Tasks => {}
        }
        // All of the selection: a command run here must not put the message list's right by what
        // this window shows (a message read under the Unread filter stays listed, #428).
        swap(&mut app.session.sel, &mut self.sel);
        swap(&mut app.people_picked, &mut self.picked);
        swap(&mut app.search_text, &mut self.search_text);
        swap(&mut app.search_focus, &mut self.search_focus);
        swap(&mut app.after_search, &mut self.after_search);
        swap(&mut app.address_book, &mut self.address_book);
    }

    /// What the window holds goes back, and the session's is the main window's again.
    fn leave(&mut self, app: &mut MailApp, ctx: &egui::Context, rev: u64) {
        let went = app.session.view.module;
        self.rev = app.session.rev();
        self.swap(app);
        if went != self.module {
            self.view.module = self.module;
            app.session.view.module = went;
            app.session.view.folder_list = std::mem::take(&mut self.view.folder_list);
            let (ours, theirs) = (&mut self.sel, &mut app.session.sel);
            match went {
                // (A message to write, with none selected, leaves the list's selection alone.)
                Module::Mail if ours.messages.is_empty() => {}
                Module::Mail => {
                    theirs.messages = std::mem::take(&mut ours.messages);
                    theirs.whole = std::mem::take(&mut ours.whole);
                    (theirs.focus_row, theirs.anchor_row) = (ours.focus_row.take(), ours.anchor_row.take());
                    theirs.stays = ours.stays.take();
                }
                Module::Calendar => {
                    (theirs.event, theirs.event_day) = (ours.event.take(), ours.event_day.take());
                    theirs.events = std::mem::take(&mut ours.events);
                }
                Module::People => theirs.contact = ours.contact.take(),
                Module::Tasks => theirs.task = ours.task.take(),
            }
            app.search_focus |= std::mem::take(&mut self.search_focus);
            app.session.normalize();
            // (Not behind File.)
            app.ui.backstage = false;
            if !ctx.embed_viewports() {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
            }
            ctx.request_repaint();
        } else if app.session.rev() != rev {
            app.session.normalize();
        }
    }
}

/// Run `f` with the window's module, numbered `window`, in the session's place. `layer` is the
/// window's, where it is inside the main one.
pub(crate) fn inside<R>(
    app: &mut MailApp,
    ctx: &egui::Context,
    window: u64,
    layer: Option<LayerId>,
    module: &mut ModuleWindow,
    f: impl FnOnce(&mut MailApp) -> R,
) -> R {
    /// Puts back what was being laid out before, whatever happens in between.
    struct Back((u64, Option<LayerId>));
    impl Drop for Back {
        fn drop(&mut self) {
            HERE.with(|here| here.set(self.0));
        }
    }
    let rev = app.session.rev();
    module.swap(app);
    // Something it has selected may have gone since, by another window or a synchronisation.
    if module.rev != rev {
        app.session.normalize();
    }
    let back = Back(HERE.with(|here| here.replace((window, layer))));
    let out = f(app);
    drop(back);
    module.leave(app, ctx, rev);
    out
}

/// `view.newWindow`, once the engine has said which module: its window opens.
pub(crate) fn open(app: &mut MailApp, answer: &Value) -> Result<Value, String> {
    let wanted = answer.get("module").and_then(|m| serde_json::from_value::<Module>(m.clone()).ok());
    let Some(module) = wanted.filter(|m| MODULES.contains(m)) else {
        return Err(tl!("That can't be opened in a window of its own").to_string());
    };
    crate::windows::let_go_of_gone(app);
    let state = ModuleWindow::new(app, module);
    let window = app.windows.add_module(state, app.driven)?;
    Ok(json!({"module": module, "window": window}))
}

/// What is in the window numbered `window`: its ribbon, and under it the module. `keys`: the
/// window has the keyboard. `embedded`: it is inside the main window.
pub(crate) fn contents(app: &mut MailApp, ui: &mut Ui, window: u64, module: &mut ModuleWindow, keys: bool, embedded: bool) {
    let ctx = ui.ctx().clone();
    let t = Tokens::get(&ctx);
    let (shown, mut tab) = (module.module, module.tab);
    // What the main window's logic does each frame for the module it shows. As the main window (0):
    // a dialog that comes up for it was not asked for here, and stays when this window closes.
    inside(app, &ctx, 0, None, module, |app| {
        app.poll_address_book(&ctx);
        if !app.data_removed {
            app.ews_calendar_tick(&ctx);
            if shown == Module::Calendar {
                app.calendar_window_tick_at(crate::now_ms());
            }
        }
    });
    let (dialog, dialog_gen) = (app.dialog.is_some(), app.windows.dialog_gen);
    let scope = app.hit.scope(window);
    let layer = embedded.then(|| ui.layer_id());
    let (whole, status) = (ui.max_rect(), app.status_msg.clone());
    inside(app, &ctx, window, layer, module, |app| {
        app.hit.add("moduleWindow", 0, whole);
        if keys {
            crate::calendar_view::after_search(app, &ctx);
            crate::keys::global_shortcuts(app, &ctx);
        }
        ui.push_id(("module-window", window), |ui| {
            if shown == Module::People {
                egui::Panel::top("module-search").exact_size(SEARCH_ROW).frame(egui::Frame::NONE.fill(t.title_bar)).show(ui, |ui| {
                    let row = ui.max_rect();
                    let size = egui::vec2((row.width() - 24.0).clamp(0.0, 480.0), 28.0);
                    crate::chrome::search_box(app, ui, egui::Rect::from_center_size(row.center(), size));
                });
            }
            crate::ribbon::show_module(app, ui, window, shown, &TABS, &mut tab);
            let margin = egui::Margin { left: MARGIN, right: MARGIN, top: 0, bottom: MARGIN };
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas).inner_margin(margin)).show(ui, |ui| {
                app.hit.add("modulePanes", 0, ui.max_rect());
                match shown {
                    Module::People => crate::people_view::show(app, ui),
                    _ => crate::calendar_view::show(app, ui),
                }
            });
        });
        // Inside the main window they share its input: what was pressed was this window's.
        if embedded && keys {
            ctx.input_mut(|i| {
                i.events.retain(|e| {
                    use egui::Event::{Copy, Cut, Key, Paste, Text};
                    !matches!(e, Key { .. } | Text(_) | Copy | Cut | Paste(_))
                });
            });
        }
    });
    module.tab = tab;
    if app.status_msg != status {
        module.said = app.status_msg.clone();
    }
    say(app, ui, module, &t, whole);
    app.hit.scope(scope);
    // A dialog that came up for what was done here is this window's, and acts on what it shows.
    if app.dialog.is_some() && (!dialog || app.windows.dialog_gen != dialog_gen) {
        app.windows.claim_dialog(DialogOwner::Module(window));
    }
}

/// What the status bar says of something done in the window, along its foot for as long as there.
fn say(app: &mut MailApp, ui: &mut Ui, module: &mut ModuleWindow, t: &Tokens, whole: egui::Rect) {
    module.said.take_if(|(_, at)| crate::now_ms() - *at >= crate::chrome::STATUS_MSG_MS);
    let Some((said, _)) = &module.said else { return };
    let foot = egui::Rect::from_min_max(egui::pos2(whole.min.x, whole.max.y - SAID_ROW), whole.max);
    ui.painter().rect_filled(foot, 0.0, t.status_bar);
    let text = egui::Label::new(egui::RichText::new(said).size(12.0).color(t.accent_text)).truncate().selectable(false);
    ui.scope_builder(
        egui::UiBuilder::new().max_rect(foot.shrink2(egui::vec2(12.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.add(text);
        },
    );
    app.hit.add("statusMessage", 0, foot);
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
}

#[cfg(test)]
#[path = "module_window_tests.rs"]
mod module_window_tests;
