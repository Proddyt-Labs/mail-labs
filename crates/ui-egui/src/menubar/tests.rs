// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The menu bar's table: what each menu holds, which keys it shows, and what an item runs when.

use mailcraft_engine::Session;
use mailcraft_model::Mailbox;

use super::*;
use crate::Services;

fn app() -> MailApp {
    MailApp::new(Session::new(Mailbox::default()), Services::default())
}

fn items(block: &MenuBlock) -> impl Iterator<Item = &Item> {
    block.entries.iter().filter_map(|e| if let Entry::Item(i) = e { Some(i) } else { None })
}

#[test]
fn every_listed_command_exists_and_none_is_left_out() {
    let app = app();
    let tables: Vec<&[Row]> = TABLES.iter().map(|t| t.1).chain([HELP]).collect();
    for rows in &tables {
        for row in *rows {
            if let Row::Cmd(id) = row {
                assert!(app.session.registry.get(id).is_some(), "{id} is not a command");
            }
        }
    }
    let wanted: usize = tables.iter().flat_map(|r| r.iter()).filter(|r| !matches!(r, Row::Sep)).count();
    let built: usize = menus(&app).iter().map(|m| items(m).count()).sum();
    assert_eq!(wanted, built);
    // The `ui.*` commands the own items run exist too, with params that read.
    for own in [Own::Info, Own::Options, Own::About, Own::HelpTab, Own::Settings] {
        let Action::Command { id, params } = own.action() else { panic!("{own:?} is not a command") };
        assert!(app.enabled(id), "{id} is not a command");
        assert!(serde_json::from_str::<Value>(params).is_ok_and(|v| v.is_object()), "{params}");
    }
}

#[test]
fn no_menu_is_empty_and_separators_only_divide() {
    let app = app();
    let menus = menus(&app);
    assert_eq!(menus.len(), TABLES.len() + 1);
    for m in &menus {
        assert!(!m.title.is_empty());
        assert!(items(m).count() > 0, "{} is empty", m.title);
        assert!(!matches!(m.entries.first(), Some(Entry::Separator)));
        assert!(!matches!(m.entries.last(), Some(Entry::Separator)));
        assert!(m.entries.windows(2).all(|w| !matches!(w, [Entry::Separator, Entry::Separator])), "{}", m.title);
        assert!(items(m).all(|i| !i.label.is_empty()));
    }
    assert!(!window_title().is_empty());
    assert!(!app_items().is_empty());
    let t = app_text();
    assert!([t.about, t.hide, t.quit, t.minimize, t.zoom].iter().all(|s| !s.is_empty()));
}

#[test]
fn a_key_goes_to_one_item_and_none_is_one_a_text_field_needs() {
    let app = app();
    let mut seen = HashSet::new();
    for i in menus(&app).iter().flat_map(items) {
        if let Some(c) = &i.chord {
            assert!(seen.insert(c.clone()), "{c:?} twice");
            assert!(c.key == "Enter" || c.key.chars().count() == 1);
        }
    }
    assert!(seen.contains(&Chord::new(false, false, "Z")) && seen.contains(&Chord::new(false, false, "V")));
    assert!(chord("Delete").is_none() && chord("Escape").is_none() && chord("F9").is_none());
    assert!(chord("Mod+Q").is_none() && chord("Mod+Y").is_none() && chord("Mod+A").is_none());
    assert_eq!(chord("Delete / Mod+D"), Some(Chord::new(false, false, "D")));
    assert_eq!(chord("Mod+Shift+R"), Some(Chord::new(true, false, "R")));
    assert_eq!(chord("Mod+Alt+1"), Some(Chord::new(false, true, "1")));
    assert_eq!(chord("Mod+Enter / Alt+S"), Some(Chord::new(false, false, "Enter")));
    assert!(chord("").is_none() && chord("Mod+").is_none() && chord("Mod+Foo+R").is_none());
}

#[test]
fn commands_are_enabled_from_the_registry_and_unknown_ones_are_refused() {
    let mut app = app();
    // Nothing is selected in an empty mailbox, so Reply can't run; New Email can.
    assert!(!enabled(&app, &Action::Command { id: "mail.reply", params: "{}" }));
    assert!(enabled(&app, &Action::Command { id: "mail.new", params: "{}" }));
    assert!(!enabled(&app, &Action::Command { id: "no.such.command", params: "{}" }));
    assert!(enabled(&app, &Action::Edit(EditKey::Copy)));
    // Running something unknown, with junk params, does nothing and does not panic.
    run(&mut app, &Action::Command { id: "no.such.command", params: "{" }, String::new);
}

#[test]
fn edit_items_become_the_input_a_text_field_takes() {
    let mut app = app();
    run(&mut app, &Action::Edit(EditKey::Paste), || "pasted".to_string());
    run(&mut app, &Action::Edit(EditKey::SelectAll), String::new);
    assert!(app.edit_keys.iter().any(|e| matches!(e, Event::Paste(t) if t == "pasted")));
    assert!(app.edit_keys.iter().any(|e| matches!(e, Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command)));
    assert!(app.synthetic.is_empty(), "the owner's own menu isn't the control channel");
    for _ in 0..200 {
        run(&mut app, &Action::Edit(EditKey::Copy), String::new);
    }
    assert!(app.edit_keys.len() <= 70);
}

/// One frame's input, its main window with the keyboard or without.
fn raw(focused: bool) -> egui::RawInput {
    let mut raw = egui::RawInput::default();
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
    raw
}

/// Edit › Copy (⌘C) goes to the window with the keyboard (#1500). The main window takes it while
/// it has the keyboard; while a message or an appointment in a window of its own has it, that
/// window does, and the main window gets nothing. What no window takes in a whole frame is
/// dropped rather than landing in a text field later.
#[test]
fn edit_items_go_to_the_window_with_the_keyboard() {
    let copied = |events: &[Event]| events.iter().filter(|e| matches!(e, Event::Copy)).count();
    let mut app = app();
    run(&mut app, &Action::Edit(EditKey::Copy), String::new);
    let mut main = raw(true);
    app.raw_input_hook(&mut main);
    assert_eq!(copied(&main.events), 1, "the main window, with the keyboard, takes it");
    assert!(app.edit_keys.is_empty());

    // A window of its own has the keyboard: the main window leaves it to that window.
    run(&mut app, &Action::Edit(EditKey::Copy), String::new);
    let mut main = raw(false);
    app.raw_input_hook(&mut main);
    assert_eq!(copied(&main.events), 0);
    let ctx = egui::Context::default();
    let mut taken = 0;
    ctx.run_ui(raw(true), |ui| {
        crate::windows::edit_keys(&mut app, ui.ctx());
        taken = ui.ctx().input(|i| copied(&i.events));
    })
    .textures_delta
    .clear();
    assert_eq!(taken, 1, "the window with the keyboard takes it");
    assert!(app.edit_keys.is_empty());

    // A window without the keyboard takes nothing; left a whole frame, it is dropped.
    run(&mut app, &Action::Edit(EditKey::Copy), String::new);
    ctx.run_ui(raw(false), |ui| crate::windows::edit_keys(&mut app, ui.ctx())).textures_delta.clear();
    assert_eq!(app.edit_keys.len(), 1);
    app.raw_input_hook(&mut raw(false));
    app.raw_input_hook(&mut raw(false));
    assert!(app.edit_keys.is_empty(), "nothing waits to land in a text field later");
    let mut main = raw(true);
    app.raw_input_hook(&mut main);
    assert_eq!(copied(&main.events), 0);
}

/// Input left a whole frame for a window of its own that never took it is dropped, also when
/// the main window gets the keyboard back the next frame: the Paste doesn't land in the text
/// field the main window focuses then (#1500).
#[test]
fn edit_input_left_unclaimed_is_dropped_when_the_main_window_gets_the_keyboard() {
    let pasted = |events: &[Event]| events.iter().filter(|e| matches!(e, Event::Paste(_))).count();
    let mut app = app();
    run(&mut app, &Action::Edit(EditKey::Paste), || "pasted".to_string());
    app.raw_input_hook(&mut raw(false));
    assert!(!app.edit_keys.is_empty(), "a window of its own has this frame to take it");
    let mut main = raw(true);
    app.raw_input_hook(&mut main);
    assert_eq!(pasted(&main.events), 0, "no window took it in a whole frame");
    assert!(app.edit_keys.is_empty());

    // Fresh input while the main window has the keyboard still reaches it.
    run(&mut app, &Action::Edit(EditKey::Paste), || "pasted".to_string());
    let mut main = raw(true);
    app.raw_input_hook(&mut main);
    assert_eq!(pasted(&main.events), 1);
}

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// The sample mailbox, with a message selected in Mail.
fn sample() -> (MailApp, u64) {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    let id = app.session.rows().first().map(|r| r.id).unwrap();
    app.execute("mail.select", serde_json::json!({"id": id})).unwrap();
    (app, id)
}

fn cmd(id: &'static str) -> Action {
    Action::Command { id, params: "{}" }
}

/// The native menu receives ⌘T and ⌘U before the window sees them. While a separate
/// message window has focus, the main window's selection is left alone (#2720).
#[test]
fn native_read_items_follow_the_focused_message_window() {
    use serde_json::json;

    let (mut app, selected) = sample();
    app.session.prefs.mark_read_on_open = false;
    let shown = app.session.rows().iter().find(|row| row.id != selected).unwrap().id;
    app.execute("ui.openWindow", json!({"message": shown})).unwrap();
    let viewport = crate::windows::viewports(&app)[0];
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mark = |app: &mut MailApp, id, child_focused: bool| {
        let mut input = raw(!child_focused);
        input.viewports.entry(viewport).or_default().focused = Some(child_focused);
        let _ = ctx.run_logic(&input, |ctx| {
            let action = for_focus(app, ctx, &cmd(id)).unwrap();
            assert!(enabled(app, &action));
            run(app, &action, String::new);
        });
    };
    let is_read = |app: &MailApp, id| app.session.mailbox.message(id).unwrap().read;

    for (id, read) in [("mail.markRead", true), ("mail.markUnread", false)] {
        for message in [selected, shown] {
            app.session.mailbox.message_mut(message).unwrap().read = !read;
        }
        mark(&mut app, id, true);
        assert_eq!((is_read(&app, selected), is_read(&app, shown)), (!read, read));

        app.session.mailbox.message_mut(shown).unwrap().read = !read;
        app.windows.focused = app.windows.of_message(shown);
        mark(&mut app, id, false);
        assert_eq!((is_read(&app, selected), is_read(&app, shown)), (read, !read));
    }

    app.execute("mail.select", json!({"ids": []})).unwrap();
    app.session.mailbox.message_mut(shown).unwrap().read = false;
    mark(&mut app, "mail.markRead", true);
    assert!(is_read(&app, shown));
}

/// The windows of its own the menu bar can find the keyboard in, one of each kind.
struct Pops {
    message: egui::ViewportId,
    compose: u64,
    writing: egui::ViewportId,
    file: egui::ViewportId,
    appointment: egui::ViewportId,
    reminders: egui::ViewportId,
}

fn pops(app: &mut MailApp, shown: u64) -> Pops {
    use serde_json::json;
    let viewport_of = |w: u64| egui::ViewportId::from_hash_of(("mailcraft-window", w));
    app.execute("ui.openWindow", json!({"message": shown})).unwrap();
    let compose = app.execute("mail.new", json!({})).unwrap()["compose"].as_u64().unwrap();
    app.execute("ui.openWindow", json!({"compose": compose})).unwrap();
    let message = app.session.mailbox.messages.get(&shown).cloned().unwrap();
    let file = app.windows.add_file(message, std::sync::Arc::new(Vec::new()), 0).unwrap();
    let appointment = app.execute("ui.openWindow", json!({"new": "appointment"})).unwrap()["window"].as_u64().unwrap();
    Pops {
        message: viewport_of(app.windows.of_message(shown).unwrap()),
        compose,
        writing: viewport_of(app.windows.of_compose(compose).unwrap()),
        file: viewport_of(file),
        appointment: viewport_of(appointment),
        reminders: crate::reminders::viewport(),
    }
}

/// What the menu bar does with `id` in a frame where `focused` (none: the main window) has the
/// keyboard: whether it is enabled, or `None` when it is greyed for the focus.
fn chosen(app: &mut MailApp, id: &'static str, focused: Option<egui::ViewportId>, pops: &Pops) -> Option<Action> {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut input = raw(focused.is_none());
    for viewport in [pops.message, pops.writing, pops.file, pops.appointment, pops.reminders] {
        input.viewports.entry(viewport).or_default().focused = Some(focused == Some(viewport));
    }
    let mut found = None;
    let _ = ctx.run_logic(&input, |ctx| found = for_focus(app, ctx, &cmd(id)).filter(|action| enabled(app, action)));
    found
}

/// The native menu receives ⌘D and the rest before any window sees them. While a window of its own
/// has the keyboard, the items that take the main window's selection, folder or reading pane are
/// greyed, whatever kind of window it is (#2937); the ones that take none are as in the main window.
#[test]
fn selection_commands_are_greyed_in_every_window_of_its_own() {
    let (mut app, selected) = sample();
    let shown = app.session.rows().iter().find(|row| row.id != selected).unwrap().id;
    let pops = pops(&mut app, shown);
    let selection = ["mail.delete", "mail.reply", "mail.archive", "mail.toggleFlag", "mail.move", "folder.empty", "file.print", "file.saveAsPdf"];
    let folder = [
        "file.exportFolder",
        "file.exportMessage",
        "file.import",
        "junk.list",
        "mail.markAllRead",
        "rules.run",
        "folder.favorite",
        "folder.properties",
        "folder.new",
    ];
    let app_wide = ["mail.new", "view.tasks", "view.calendar"];
    for (name, focus) in [("compose", pops.writing), ("file", pops.file), ("appointment", pops.appointment), ("reminders", pops.reminders)] {
        for id in selection.into_iter().chain(folder) {
            assert!(chosen(&mut app, id, Some(focus), &pops).is_none(), "{id} in the {name} window");
        }
        for id in app_wide {
            assert!(chosen(&mut app, id, Some(focus), &pops).is_some(), "{id} in the {name} window");
        }
    }
    for id in selection.into_iter().chain(folder).filter(|id| !["mail.delete", "mail.reply", "mail.archive", "mail.toggleFlag"].contains(id)) {
        assert!(chosen(&mut app, id, Some(pops.message), &pops).is_none(), "{id} in the message window");
    }
    for id in app_wide {
        assert!(chosen(&mut app, id, Some(pops.message), &pops).is_some(), "{id} in the message window");
    }
    for id in selection.into_iter().chain(folder) {
        assert!(chosen(&mut app, id, None, &pops).is_some(), "{id} in the main window");
    }
}

/// A message being written in a window of its own keeps the commands for it, and they are not
/// the commands of the other windows.
#[test]
fn writing_commands_belong_to_the_window_that_writes() {
    let (mut app, selected) = sample();
    let shown = app.session.rows().iter().find(|row| row.id != selected).unwrap().id;
    let pops = pops(&mut app, shown);
    app.windows.focus = Some(pops.compose);
    assert!(chosen(&mut app, "compose.saveDraft", Some(pops.writing), &pops).is_some());
    for focus in [pops.message, pops.file, pops.appointment, pops.reminders] {
        assert!(chosen(&mut app, "compose.saveDraft", Some(focus), &pops).is_none());
    }
}

/// ⌘F is a key equivalent, which AppKit takes before the window sees it, so the menu bar has to
/// give it to the item the window would run (#3376): Find while the window with the keyboard writes
/// a message, Forward otherwise.
#[test]
fn command_f_is_finds_while_writing_and_forwards_otherwise() {
    use serde_json::json;
    const FIND: &str = "edit.find";
    const FORWARD: &str = "mail.forward";
    let f = || Some(Chord::new(false, false, "F"));
    let writing = Some(vec![(FORWARD, None), (FIND, f())]);
    let reading = Some(vec![(FIND, None), (FORWARD, f())]);
    let (mut app, selected) = sample();
    // As the menu bar is made, before a window has the keyboard.
    let key = |app: &MailApp, id: &str| {
        let bar = menus(app);
        bar.iter().flat_map(items).find(|i| matches!(&i.action, Action::Command { id: i, .. } if *i == id)).map(|i| i.chord.clone())
    };
    assert_eq!((key(&app, FIND), key(&app, FORWARD)), (Some(None), Some(f())));

    let shown = app.session.rows().iter().find(|row| row.id != selected).unwrap().id;
    let pops = pops(&mut app, shown);
    let shared = |app: &MailApp, focused: Option<egui::ViewportId>, main: bool| {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut input = raw(main);
        for viewport in [pops.message, pops.writing, pops.file, pops.appointment, pops.reminders] {
            input.viewports.entry(viewport).or_default().focused = Some(focused == Some(viewport));
        }
        let mut found = None;
        let _ = ctx.run_logic(&input, |ctx| found = shared_keys(app, ctx));
        found
    };
    // The message is written in a window of its own: only there.
    assert_eq!(shared(&app, None, true), reading);
    assert_eq!(shared(&app, Some(pops.writing), false), writing);
    for viewport in [pops.message, pops.file, pops.appointment, pops.reminders] {
        assert_eq!(shared(&app, Some(viewport), false), reading);
    }
    // No window has the keyboard: the items stay as they are.
    assert_eq!(shared(&app, None, false), None);
    // One is written in the reading pane.
    app.execute("mail.new", json!({})).unwrap();
    crate::windows::compose_window::settle_pane(&mut app);
    assert_eq!(shared(&app, None, true), writing);
    assert_eq!(shared(&app, Some(pops.message), false), reading);
    // It isn't on screen in Calendar; one in a window of its own still is.
    app.execute("view.calendar", json!({})).unwrap();
    assert_eq!(shared(&app, None, true), reading);
    assert_eq!(shared(&app, Some(pops.writing), false), writing);
}

/// The keys of the items are those of the key set in force (#2833), and so are the ones two items
/// have in turn: in this set ⌘F is Find's while a message is being written and Search's otherwise,
/// and Forward has a key of its own.
#[test]
fn the_items_have_the_keys_of_the_set() {
    use mailcraft_engine::keys::KeySet;
    use serde_json::json;
    const OTHER: KeySet =
        KeySet::new(&[("mail.forward", "Mod+Shift+F"), ("view.search", "F3 / Mod+F"), ("mail.archive", "Mod+Ctrl+A"), ("mail.reply", "")]);
    let (mut app, _) = sample();
    app.session.use_key_set(OTHER);
    let key = |app: &MailApp, id: &str| {
        let bar = menus(app);
        bar.iter().flat_map(items).find(|i| matches!(&i.action, Action::Command { id: i, .. } if *i == id)).and_then(|i| i.chord.clone())
    };
    let f = Chord::new(false, false, "F");
    assert_eq!((key(&app, "mail.forward"), key(&app, "view.search")), (Some(Chord::new(true, false, "F")), Some(f.clone())));
    assert_eq!((key(&app, "edit.find"), key(&app, "mail.archive"), key(&app, "mail.reply")), (None, None, None));
    let shared = |app: &MailApp| {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut found = None;
        let _ = ctx.run_logic(&raw(true), |ctx| found = shared_keys(app, ctx));
        found
    };
    assert_eq!(shared(&app), Some(vec![("edit.find", None), ("view.search", Some(f.clone()))]));
    app.execute("mail.new", json!({})).unwrap();
    crate::windows::compose_window::settle_pane(&mut app);
    assert_eq!(shared(&app), Some(vec![("view.search", None), ("edit.find", Some(f))]));
}

/// While the keyboard moves between windows (the main window reports none and no other has it
/// yet), what could act on the wrong window is greyed and the rest runs as from the main window.
#[test]
fn a_frame_where_no_window_reports_the_keyboard_greys_what_could_act_on_the_wrong_one() {
    let (mut app, selected) = sample();
    let shown = app.session.rows().iter().find(|row| row.id != selected).unwrap().id;
    let pops = pops(&mut app, shown);
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut input = raw(false);
    input.viewports.entry(pops.message).or_default().focused = Some(false);
    let mut seen = Vec::new();
    let _ = ctx.run_logic(&input, |ctx| {
        for id in ["mail.delete", "mail.markRead", "file.print", "compose.saveDraft", "mail.new"] {
            seen.push((id, for_focus(&app, ctx, &cmd(id)).is_some()));
        }
    });
    assert_eq!(seen, [("mail.delete", false), ("mail.markRead", false), ("file.print", false), ("compose.saveDraft", false), ("mail.new", true)]);
}

/// #253 review: Edit › Search (⌘E, which the window no longer sees) focuses the search box, as
/// the key did, instead of running `view.search` with no query.
#[test]
fn search_focuses_the_search_box_as_its_key_does() {
    let (mut app, _) = sample();
    app.execute("view.calendar", serde_json::json!({})).unwrap();
    assert_eq!(crate::keys::window_command(&app, "view.search"), Some("ui.focusSearch"));
    assert!(enabled(&app, &cmd("view.search")));
    run(&mut app, &cmd("view.search"), String::new);
    assert!(app.search_focus, "the search box was not given the keyboard");
    assert_eq!(app.session.view.module, mailcraft_engine::Module::Mail);
    assert!(app.session.view.search.is_empty());
}

/// #253 review: Folder › Send/Receive is the host's `ui.sync`, as F9 is: greyed where the window
/// can't send or receive, and starting a run where it can.
#[test]
fn send_receive_is_the_hosts_as_its_key_is() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (mut app, _) = sample();
    app.execute("account.add", serde_json::json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap();
    assert!(app.session.enabled("sync.request"));
    assert_eq!(crate::keys::window_command(&app, "sync.request"), Some("ui.sync"));
    // No host to talk to the server: the engine's command would run, the window's can't.
    assert!(!enabled(&app, &cmd("sync.request")));
    let started = Arc::new(AtomicUsize::new(0));
    let seen = started.clone();
    app.services.sync = Some(Box::new(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
        std::sync::mpsc::channel().1
    }));
    assert!(enabled(&app, &cmd("sync.request")));
    run(&mut app, &cmd("sync.request"), String::new);
    // A run starts, or asks for the account's password first, as the button does.
    assert!(started.load(Ordering::SeqCst) > 0 || app.sync_rx.is_some() || app.dialog.is_some(), "no run started");
}

/// #253 review: in Calendar, People or Tasks the Message menu's items are greyed and do nothing,
/// though a message is still selected in Mail (⌘D deleted it, ⌘R answered it).
#[test]
fn mail_commands_are_greyed_and_not_run_outside_mail() {
    let (mut app, id) = sample();
    let folder = app.session.mailbox.message(id).map(|m| m.folder);
    assert!(folder.is_some());
    for c in ["mail.reply", "mail.delete", "mail.toggleFlag"] {
        assert!(enabled(&app, &cmd(c)), "{c} in Mail");
    }
    for module in ["view.calendar", "view.people", "view.tasks"] {
        app.execute(module, serde_json::json!({})).unwrap();
        for c in ["mail.reply", "mail.delete", "mail.forward", "mail.toggleFlag", "folder.new", "compose.send"] {
            assert!(!enabled(&app, &cmd(c)), "{c} in {module}");
            assert_eq!(crate::keys::window_command(&app, c), None);
        }
        run(&mut app, &cmd("mail.delete"), String::new);
        run(&mut app, &cmd("mail.reply"), String::new);
        run(&mut app, &cmd("folder.new"), String::new);
        assert!(app.session.compose.is_none(), "a reply was started from {module}");
        assert!(app.dialog.is_none(), "a dialog opened from {module}");
        assert_eq!(app.session.mailbox.message(id).map(|m| m.folder), folder, "deleted from {module}");
    }
    // Commands of no module still run anywhere.
    assert!(enabled(&app, &cmd("view.mail")));
    run(&mut app, &cmd("view.mail"), String::new);
    assert_eq!(app.session.view.module, mailcraft_engine::Module::Mail);
    assert!(enabled(&app, &cmd("mail.reply")));
}

/// #253 review: while File or a dialog is open the window takes no command keys, and the menu bar
/// runs nothing but the Edit items, which the dialog's text fields need.
#[test]
fn nothing_runs_from_the_menu_while_file_or_a_dialog_is_open() {
    let (mut app, _) = sample();
    assert!(crate::keys::takes_commands(&app));
    app.ui.backstage = true;
    assert!(!crate::keys::takes_commands(&app));
    for c in ["mail.reply", "mail.new", "view.calendar", "view.search"] {
        assert!(!enabled(&app, &cmd(c)), "{c} with File open");
    }
    assert!(!enabled(&app, &Own::Settings.action()));
    assert!(enabled(&app, &Action::Edit(EditKey::Paste)));
    run(&mut app, &cmd("mail.reply"), String::new);
    assert!(app.session.compose.is_none() && app.ui.backstage, "File was closed and a reply started");

    app.ui.backstage = false;
    app.run("folder.new", serde_json::json!({})).unwrap();
    assert!(app.dialog.is_some(), "New Folder asks for a name");
    assert!(!crate::keys::takes_commands(&app));
    assert!(!enabled(&app, &cmd("mail.new")));
    assert!(enabled(&app, &Action::Edit(EditKey::Copy)));
    run(&mut app, &cmd("mail.new"), String::new);
    assert!(app.session.compose.is_none(), "a message was started under the New Folder dialog");
    assert!(app.dialog.is_some());
}
