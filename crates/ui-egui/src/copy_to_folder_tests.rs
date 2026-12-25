// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Copy to Folder where it is looked for first (#1772): on a message's right-click menu, and a
//! drag out of the mail list let go over a folder with the copy key held (Ctrl, Option on a Mac).

use egui::{PointerButton, Pos2};
use egui_kittest::kittest::Queryable as _;
use mailcraft_model::{FolderKind, Id};
use serde_json::json;

use crate::MailApp;
use crate::people_view::testing;

type Window = egui_kittest::Harness<'static, MailApp>;

/// The key that makes a drop a copy on this system.
const COPY: egui::Modifiers = if cfg!(target_os = "macos") { egui::Modifiers::ALT } else { egui::Modifiers::CTRL };

/// The mail list in view, its first message, the folder it is in, and Archive of its account.
fn mail() -> (Window, Id, Id, Id) {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w.run_steps(3);
    let row = w.state_mut().session.rows().first().cloned().unwrap();
    let mb = &w.state().session.mailbox;
    let m = mb.message(row.id).unwrap();
    let (from, archive) = (m.folder, mb.folder_of_kind(m.account, FolderKind::Archive).unwrap());
    (w, row.id, from, archive)
}

/// How many messages with this subject are in `folder`.
fn with_subject(w: &Window, folder: Id, subject: &str) -> usize {
    w.state().session.mailbox.messages.values().filter(|m| m.folder == folder && m.subject == subject).count()
}

/// The message at `start` dragged in steps to `to`, the button let go there with `modifiers`.
fn drag(w: &mut Window, start: Pos2, to: Pos2, modifiers: egui::Modifiers) {
    w.event(egui::Event::PointerMoved(start));
    w.step();
    w.event(egui::Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers });
    w.step();
    for k in 1..=8 {
        w.event(egui::Event::PointerMoved(start + (to - start) * (k as f32 / 8.0)));
        w.step();
    }
    w.event(egui::Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers });
    w.run_steps(3);
}

#[test]
fn a_message_let_go_over_a_folder_with_the_copy_key_is_copied_there() {
    let (mut w, id, from, archive) = mail();
    let subject = w.state().session.mailbox.message(id).unwrap().subject.clone();
    let start = w.state().hit.rect("message", id).unwrap().center();
    let target = w.state().hit.rect("folder", archive).unwrap().center();
    drag(&mut w, start, target, COPY);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().folder, from, "the original stays where it was");
    assert_eq!(with_subject(&w, archive, &subject), 1, "a copy is in Archive");
    // One step to undo.
    assert!(w.state_mut().session.undo());
    assert_eq!(with_subject(&w, archive, &subject), 0);

    // Without the key, the same drag moves it, as before.
    w.run_steps(2);
    let start = w.state().hit.rect("message", id).unwrap().center();
    drag(&mut w, start, target, egui::Modifiers::NONE);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().folder, archive);
}

#[test]
fn the_right_click_menu_copies_the_message_to_a_folder() {
    let (mut w, id, from, archive) = mail();
    let subject = w.state().session.mailbox.message(id).unwrap().subject.clone();
    let archive_name = w.state().session.mailbox.folder(archive).unwrap().name.clone();
    let pos = w.state().hit.rect("message", id).unwrap().center();
    testing::click(&mut w, pos, PointerButton::Secondary, 1);
    w.get_by_label("Copy to Folder").click();
    w.run_steps(2);
    w.query_all_by_label(&archive_name).last().unwrap().click();
    w.run_steps(3);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().folder, from, "the original stays where it was");
    assert_eq!(with_subject(&w, archive, &subject), 1, "a copy is in {archive_name}");
}
