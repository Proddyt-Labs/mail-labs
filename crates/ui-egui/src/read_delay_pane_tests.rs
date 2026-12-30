// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message waiting to be marked read (#1757, #2004) while two messages are being written: a
//! reply in the reading pane, and another in a window of its own that has the keyboard, its
//! message the current one. The reading pane shows the reply all the same, so the message
//! selected under it isn't marked read until the reply is gone.

use egui::RawInput;
use mailcraft_engine::Session;
use mailcraft_model::Id;
use serde_json::json;

use crate::MailApp;
use crate::windows::compose_window::pane_compose;

// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// The window waiting `delay` seconds, with every message of the Inbox unread, and its rows.
fn app(delay: u32) -> (MailApp, Vec<Id>) {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), crate::Services::default());
    app.autosave = false;
    let s = &mut app.session;
    s.run("folder.select", &json!({"kind": "inbox"})).unwrap();
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    s.run("mail.markUnread", &json!({"ids": rows})).unwrap();
    s.run("file.options", &json!({"readDelay": delay})).unwrap();
    (app, rows)
}

/// A New Email in a window of its own, then `source` clicked and answered with Reply in the
/// reading pane, then the keyboard back in the New Email's window, which makes its message the
/// current one (as `compose_window::follow_focus` does). The reply's id.
fn reply_beside_a_window(app: &mut MailApp, source: Id) -> u64 {
    app.ui.replies_in_window = true;
    let other = app.run("mail.new", json!({})).unwrap()["compose"].as_u64().unwrap();
    app.ui.replies_in_window = false;
    assert!(app.windows.of_compose(other).is_some());
    app.run("mail.select", json!({"id": source})).unwrap();
    let reply = app.run("mail.reply", json!({})).unwrap()["compose"].as_u64().unwrap();
    assert!(app.session.show_compose(other));
    assert_eq!((pane_compose(app), app.session.compose_id()), (Some(reply), Some(other)));
    reply
}

/// The window's logic at `time` seconds, as eframe runs it each frame.
fn at(ctx: &egui::Context, app: &mut MailApp, time: f64) {
    ctx.run_ui(RawInput { time: Some(time), ..Default::default() }, |ui| app.logic(ui.ctx())).drop_without_applying_deltas();
}

fn read(app: &MailApp, id: Id) -> bool {
    app.session.mailbox.message(id).unwrap().read
}

/// A script deletes the message the reply answers: the message it goes to waits for the reading
/// pane, which shows the reply.
#[test]
fn the_message_a_delete_goes_to_waits_under_the_reply_while_another_window_has_the_keyboard() {
    let (mut app, rows) = app(0);
    let reply = reply_beside_a_window(&mut app, rows[0]);
    app.execute("mail.delete", json!({"ids": [rows[0]]})).unwrap();
    assert_eq!(app.session.sel.messages, [rows[1]]);
    let ctx = egui::Context::default();
    at(&ctx, &mut app, 1.0);
    at(&ctx, &mut app, 2.0);
    assert_eq!(pane_compose(&app), Some(reply));
    assert!(!read(&app, rows[1]), "the reading pane shows the reply");
    app.run("compose.discard", json!({"compose": reply})).unwrap();
    at(&ctx, &mut app, 3.0);
    assert!(read(&app, rows[1]), "the reply gone, the pane shows it, the other window open still");
}

/// File › Options' seconds don't count either while the reply hides the message clicked.
#[test]
fn the_seconds_dont_count_under_the_reply_while_another_window_has_the_keyboard() {
    let (mut app, rows) = app(5);
    let reply = reply_beside_a_window(&mut app, rows[0]);
    let ctx = egui::Context::default();
    at(&ctx, &mut app, 1.0);
    at(&ctx, &mut app, 7.0);
    assert!(!read(&app, rows[0]), "the reading pane shows the reply");
    app.run("compose.discard", json!({"compose": reply})).unwrap();
    at(&ctx, &mut app, 8.0);
    at(&ctx, &mut app, 12.9);
    assert!(!read(&app, rows[0]), "4.9 seconds in sight");
    at(&ctx, &mut app, 13.1);
    assert!(read(&app, rows[0]));
}

/// Reply and Delete with replies set to open in a window of their own leaves the reading pane
/// showing the next message, so it is marked read. When the reply opens in the reading pane, the
/// next message stays unread until the reply closes.
#[test]
fn reply_and_delete_in_its_own_window_marks_the_next_message_read() {
    let (mut in_window, rows) = app(0);
    in_window.ui.replies_in_window = true;
    in_window.run("mail.select", json!({"id": rows[0]})).unwrap();
    let r = in_window.run("mail.replyAndDelete", json!({})).unwrap();
    let reply = r["compose"].as_u64().unwrap();
    assert_eq!(pane_compose(&in_window), None);
    assert!(in_window.windows.of_compose(reply).is_some());
    assert_eq!(in_window.session.sel.messages, [rows[1]]);
    let ctx = egui::Context::default();
    at(&ctx, &mut in_window, 1.0);
    assert!(read(&in_window, rows[1]), "the reply is in a window of its own, so the pane shows the next message");

    let (mut in_pane, rows) = app(0);
    in_pane.ui.replies_in_window = false;
    in_pane.run("mail.select", json!({"id": rows[0]})).unwrap();
    let r = in_pane.execute("mail.replyAndDelete", json!({})).unwrap();
    let reply = r["compose"].as_u64().unwrap();
    assert_eq!(pane_compose(&in_pane), Some(reply));
    assert_eq!(in_pane.session.sel.messages, [rows[1]]);
    let ctx = egui::Context::default();
    at(&ctx, &mut in_pane, 1.0);
    assert!(!read(&in_pane, rows[1]), "the reply covers the reading pane");
    in_pane.run("compose.discard", json!({"compose": reply})).unwrap();
    at(&ctx, &mut in_pane, 2.0);
    assert!(read(&in_pane, rows[1]), "once the reply closes, the pane shows the next message");
}
