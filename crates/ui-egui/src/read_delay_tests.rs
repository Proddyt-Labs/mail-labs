// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window counts File › Options' seconds before it marks a message in the reading pane read
//! (#1757).

use egui::RawInput;
use mailcraft_engine::Session;
use mailcraft_model::Id;
use serde_json::json;

use crate::MailApp;

// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// The window waiting `delay` seconds, and two unread messages of the list.
fn app(delay: u32) -> (MailApp, Id, Id) {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), crate::Services::default());
    app.autosave = false;
    app.session.run("file.options", &json!({"readDelay": delay})).unwrap();
    let s = &mut app.session;
    let unread: Vec<Id> = s.rows().iter().map(|r| r.id).filter(|id| s.mailbox.message(*id).is_some_and(|m| !m.read && !m.draft)).take(2).collect();
    (app, unread[0], unread[1])
}

/// The window's logic at `time` seconds, as eframe runs it each frame.
fn at(ctx: &egui::Context, app: &mut MailApp, time: f64) {
    ctx.run_ui(RawInput { time: Some(time), ..Default::default() }, |ui| app.logic(ui.ctx())).drop_without_applying_deltas();
}

fn read(app: &MailApp, id: Id) -> bool {
    app.session.mailbox.message(id).unwrap().read
}

#[test]
fn the_message_is_marked_read_when_its_seconds_are_up() {
    let (mut app, a, _) = app(5);
    let ctx = egui::Context::default();
    at(&ctx, &mut app, 1.0);
    app.session.run("mail.select", &json!({"id": a})).unwrap();
    at(&ctx, &mut app, 2.0);
    at(&ctx, &mut app, 6.9);
    assert!(!read(&app, a), "4.9 seconds after it was shown");
    at(&ctx, &mut app, 7.1);
    assert!(read(&app, a), "5 seconds after it was shown");
}

#[test]
fn another_message_selected_in_time_leaves_the_first_unread_and_starts_again() {
    let (mut app, a, b) = app(5);
    let ctx = egui::Context::default();
    app.session.run("mail.select", &json!({"id": a})).unwrap();
    at(&ctx, &mut app, 0.0);
    at(&ctx, &mut app, 3.0);
    app.session.run("mail.select", &json!({"id": b})).unwrap();
    at(&ctx, &mut app, 4.0);
    at(&ctx, &mut app, 8.5);
    assert!(!read(&app, a) && !read(&app, b), "b was shown 4.5 seconds");
    at(&ctx, &mut app, 9.1);
    assert!(!read(&app, a));
    assert!(read(&app, b));
    // The first one selected again waits its five seconds again.
    app.session.run("mail.select", &json!({"id": a})).unwrap();
    at(&ctx, &mut app, 10.0);
    at(&ctx, &mut app, 14.0);
    assert!(!read(&app, a));
    at(&ctx, &mut app, 15.1);
    assert!(read(&app, a));
}

#[test]
fn without_a_delay_nothing_waits() {
    let (mut app, a, _) = app(0);
    app.session.run("mail.select", &json!({"id": a})).unwrap();
    assert!(read(&app, a));
    let ctx = egui::Context::default();
    at(&ctx, &mut app, 0.0);
    assert_eq!(app.read_wait, None);
}

/// The seconds count only while the message is in sight, through the window's own commands: not
/// while Calendar is in view, nor while File is open, nor while a reply is written in the reading
/// pane. They start again when it is back.
#[test]
fn the_seconds_count_only_while_it_is_in_sight() {
    let (mut app, a, _) = app(5);
    let ctx = egui::Context::default();
    ctx.run_ui(RawInput { time: Some(0.0), ..Default::default() }, |ui| app.ui(ui)).drop_without_applying_deltas();
    app.run("mail.select", json!({"id": a})).unwrap();
    at(&ctx, &mut app, 1.0);
    app.run("view.calendar", json!({})).unwrap();
    at(&ctx, &mut app, 4.0);
    at(&ctx, &mut app, 9.0);
    assert!(!read(&app, a), "Calendar in view");
    app.run("view.mail", json!({})).unwrap();
    at(&ctx, &mut app, 10.0);
    at(&ctx, &mut app, 12.0);
    app.run("ui.backstage", json!({"value": true})).unwrap();
    assert!(app.ui.backstage);
    at(&ctx, &mut app, 13.0);
    at(&ctx, &mut app, 20.0);
    assert!(!read(&app, a), "File open over the mail");
    app.run("ui.backstage", json!({"value": false})).unwrap();
    at(&ctx, &mut app, 21.0);
    at(&ctx, &mut app, 23.0);
    app.run("mail.reply", json!({})).unwrap();
    at(&ctx, &mut app, 24.0);
    assert!(crate::windows::compose_window::pane_compose(&app).is_some(), "the reply is in the reading pane");
    at(&ctx, &mut app, 31.0);
    assert!(!read(&app, a), "a reply in the reading pane");
    app.run("compose.discard", json!({})).unwrap();
    at(&ctx, &mut app, 32.0);
    at(&ctx, &mut app, 36.9);
    assert!(!read(&app, a), "4.9 seconds back in sight");
    at(&ctx, &mut app, 37.1);
    assert!(read(&app, a));
}
