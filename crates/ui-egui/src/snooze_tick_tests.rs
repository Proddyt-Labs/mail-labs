// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_model::{FolderKind, Mailbox, Message};
use serde_json::json;

use crate::{MailApp, Services};

const NOW: i64 = 1_800_000_000;

#[test]
fn snoozed_mail_that_is_due_comes_back_at_start_and_then_at_its_time() {
    let mut mailbox = Mailbox::with_local_account("Ann", "ann@example.org");
    let account = mailbox.accounts[0].id;
    let inbox = mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let a = mailbox.add_message(Message { account, folder: inbox, read: true, ..Default::default() }).unwrap();
    let b = mailbox.add_message(Message { account, folder: inbox, read: true, ..Default::default() }).unwrap();
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.execute("mail.snooze", json!({"ids": [a], "until": NOW + 30})).unwrap();
    app.execute("mail.snooze", json!({"ids": [b], "until": NOW + 70})).unwrap();
    // Closed past the Return time of the first: it comes back at the first look.
    app.session.clock.now = Some(NOW + 40);
    app.snooze_tick(&egui::Context::default());
    assert_eq!(app.session.mailbox.message(a).unwrap().folder, inbox);
    assert_ne!(app.session.mailbox.message(b).unwrap().folder, inbox);
    // At its own time, not up to a minute after it.
    app.session.clock.now = Some(NOW + 69);
    app.snooze_tick(&egui::Context::default());
    assert_ne!(app.session.mailbox.message(b).unwrap().folder, inbox);
    app.session.clock.now = Some(NOW + 70);
    app.snooze_tick(&egui::Context::default());
    assert_eq!(app.session.mailbox.message(b).unwrap().folder, inbox);
}

/// The wait `snooze_tick` asks a frame after, in a window nothing else happens in.
fn wakes_after(app: &mut MailApp) -> Option<Duration> {
    let ctx = egui::Context::default();
    // (After a first pass no frame is due.)
    for _ in 0..3 {
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    }
    let asked = Arc::new(Mutex::new(None));
    let to = asked.clone();
    ctx.set_request_repaint_callback(move |info| *to.lock().unwrap() = Some(info.delay));
    app.snooze_tick(&ctx);
    let asked = asked.lock().unwrap();
    *asked
}

#[test]
fn a_window_left_alone_wakes_for_the_next_return_time_and_not_before() {
    let mut mailbox = Mailbox::with_local_account("Ann", "ann@example.org");
    let account = mailbox.accounts[0].id;
    let inbox = mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let a = mailbox.add_message(Message { account, folder: inbox, read: true, ..Default::default() }).unwrap();
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    assert_eq!(wakes_after(&mut app), None, "nothing is snoozed: nothing to wake for");
    app.execute("mail.snooze", json!({"ids": [a], "until": NOW + 85})).unwrap();
    // A minute at most (a computer that slept isn't waited out), then what is left; every frame
    // asks again, whatever else drew it.
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(60)));
    app.session.clock.now = Some(NOW + 10);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(50)));
    app.session.clock.now = Some(NOW + 60);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(25)));
    app.session.clock.now = Some(NOW + 85);
    assert_eq!(wakes_after(&mut app), None, "back, and nothing more waits");
    assert_eq!(app.session.mailbox.message(a).unwrap().folder, inbox);
}

#[test]
fn mail_that_is_due_and_cant_come_back_is_tried_once_a_minute() {
    let mut mailbox = Mailbox::with_local_account("Ann", "ann@example.org");
    let account = mailbox.accounts[0].id;
    let inbox = mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let a = mailbox.add_message(Message { account, folder: inbox, read: true, ..Default::default() }).unwrap();
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.execute("mail.snooze", json!({"ids": [a], "until": NOW + 5})).unwrap();
    // With no folder to go back to it stays, due.
    app.session.mailbox.folders.retain(|f| f.id != inbox);
    app.session.clock.now = Some(NOW + 5);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(60)));
    app.session.clock.now = Some(NOW + 6);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(59)), "not every frame");
}

#[test]
fn mail_that_cant_come_back_does_not_hide_the_next_that_can() {
    let mut mailbox = Mailbox::with_local_account("Ann", "ann@example.org");
    let account = mailbox.accounts[0].id;
    let other = mailbox.add_account(mailcraft_model::Account { email: "two@example.org".into(), ..Default::default() });
    let [stuck, inbox] = [other, account].map(|a| mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap());
    let [a, b] = [(other, stuck), (account, inbox)]
        .map(|(account, folder)| mailbox.add_message(Message { account, folder, read: true, ..Default::default() }).unwrap());
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.execute("mail.snooze", json!({"ids": [a], "until": NOW + 5})).unwrap();
    app.execute("mail.snooze", json!({"ids": [b], "until": NOW + 15})).unwrap();
    app.session.mailbox.folders.retain(|f| f.id != stuck);
    app.session.clock.now = Some(NOW + 5);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(10)));
    app.session.clock.now = Some(NOW + 15);
    assert_eq!(wakes_after(&mut app), Some(Duration::from_secs(60)), "only the one that can't is left");
    assert_eq!(app.session.mailbox.message(b).unwrap().folder, inbox);
}
