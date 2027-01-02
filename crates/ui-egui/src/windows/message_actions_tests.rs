// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The filing buttons in a message's own window act on that message and close only after filing.

use egui::{Pos2, vec2};
use egui_kittest::Harness;
use mailcraft_engine::Session;
use mailcraft_model::{FolderKind, Id};
use serde_json::json;

use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

fn window() -> Harness<'static, MailApp> {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let mut harness = Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1280.0, 800.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    harness
}

fn click(harness: &mut Harness<'static, MailApp>, pos: Pos2) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.step();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(4);
}

/// Select one message in the main window and open a different one in its own window.
fn opened(harness: &mut Harness<'static, MailApp>) -> (Id, Id, Id) {
    let rows: Vec<Id> = harness.state_mut().session.rows().iter().map(|r| r.id).collect();
    let selected = rows[0];
    let target = rows
        .iter()
        .copied()
        .skip(1)
        .find(|id| {
            harness.state().session.mailbox.message(*id).is_some_and(|m| {
                let archive = harness.state().session.mailbox.folder_of_kind(m.account, FolderKind::Archive);
                Some(m.folder) != archive
            })
        })
        .unwrap();
    let account = harness.state().session.mailbox.message(target).unwrap().account;
    let archive = harness.state().session.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    harness.state_mut().execute("mail.select", json!({"id": selected})).unwrap();
    harness.state_mut().execute("ui.openWindow", json!({"message": target})).unwrap();
    harness.run_steps(4);
    (selected, target, archive)
}

fn button(harness: &Harness<'static, MailApp>, kind: &str, id: Id) -> Pos2 {
    harness.state().hit.rect(kind, id).unwrap_or_else(|| panic!("no {kind} button")).center()
}

#[test]
fn archive_button_files_its_own_message_and_closes_its_window() {
    let mut harness = window();
    let (selected, target, archive) = opened(&mut harness);
    let pos = button(&harness, "windowArchive", target);
    click(&mut harness, pos);
    assert_eq!(harness.state().session.mailbox.message(target).unwrap().folder, archive);
    assert!(harness.state().windows.of_message(target).is_none());
    assert_eq!(harness.state().session.sel.messages, [selected]);
}

#[test]
fn archive_button_keeps_the_window_open_when_the_account_has_no_archive_folder() {
    let mut harness = window();
    let (selected, target, archive) = opened(&mut harness);
    let from = harness.state().session.mailbox.message(target).unwrap().folder;
    harness.state_mut().session.mailbox.folder_mut(archive).unwrap().kind = FolderKind::Custom;
    harness.run_steps(3);
    let pos = button(&harness, "windowArchive", target);
    click(&mut harness, pos);
    assert_eq!(harness.state().session.mailbox.message(target).unwrap().folder, from);
    assert!(harness.state().windows.of_message(target).is_some());
    assert_eq!(harness.state().session.sel.messages, [selected]);
}

#[test]
fn move_button_chooses_a_folder_for_its_own_message_and_closes_after_moving() {
    let mut harness = window();
    let (selected, target, archive) = opened(&mut harness);
    let from = harness.state().session.mailbox.message(target).unwrap().folder;
    let pos = button(&harness, "windowMove", target);
    click(&mut harness, pos);
    assert_eq!(harness.state().session.mailbox.message(target).unwrap().folder, from);
    assert!(harness.state().windows.of_message(target).is_some());
    harness.event(egui::Event::Text("Archive".into()));
    harness.run_steps(3);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(4);
    assert_eq!(harness.state().session.mailbox.message(target).unwrap().folder, archive);
    assert!(harness.state().windows.of_message(target).is_none());
    assert_eq!(harness.state().session.sel.messages, [selected]);
}

#[test]
fn closing_move_menu_leaves_message_and_window_untouched() {
    let mut harness = window();
    let (selected, target, _) = opened(&mut harness);
    let from = harness.state().session.mailbox.message(target).unwrap().folder;
    let move_button = button(&harness, "windowMove", target);
    click(&mut harness, move_button);
    click(&mut harness, move_button);
    assert_eq!(harness.state().session.mailbox.message(target).unwrap().folder, from);
    assert!(harness.state().windows.of_message(target).is_some());
    assert_eq!(harness.state().session.sel.messages, [selected]);
}

/// The keys of a message's window, when it is one of the system's and has the keyboard to itself,
/// are those of the key set in force (#2833).
#[test]
fn a_message_windows_keys_are_those_of_the_set() {
    use egui::{Event, Key, Modifiers};
    use mailcraft_engine::keys::KeySet;

    use crate::windows::{What, contents};

    const MESSAGE: Id = 13;
    const OTHER: KeySet = KeySet::new(&[("mail.reply", "Mod+J")]);
    for (set, replies, doesnt) in [(KeySet::OUTLOOK, Key::R, Key::J), (OTHER, Key::J, Key::R)] {
        let mailbox = mailcraft_engine::sample::mailbox(NOW, 0);
        let what = What::Message { message: MESSAGE, seen: mailbox.messages.get(&MESSAGE).unwrap().clone(), opening: 0 };
        let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
        app.session.use_key_set(set);
        let mut h = Harness::builder().with_size(vec2(1000.0, 700.0)).allow_missing_glyphs().build_ui_state(
            |ui, (app, what)| {
                app.hit.clear();
                let _ = contents(app, ui, 1, what, true, None);
            },
            (app, what),
        );
        h.run_steps(5);
        for (key, written) in [(doesnt, 0), (replies, 1)] {
            h.event(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND });
            h.run_steps(2);
            assert_eq!(h.state().0.session.all_composing().count(), written, "{set:?}: {key:?}");
        }
    }
}
