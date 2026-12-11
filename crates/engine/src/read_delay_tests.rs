// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options can wait some seconds before a message in the reading pane is marked read
//! (#1757, #1650): selecting it only starts the wait, and `mail.markShownRead`, which the window
//! runs when the time is up, marks it if the pane still shows it.
use mailcraft_model::Id;
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::session::Pane;
use crate::*;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// A session that waits `delay` seconds, and two unread messages of the list, one row after the
/// other.
fn with(delay: u32) -> (Session, Id, Id) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "file.options", json!({"readDelay": delay}));
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    let unread = |s: &Session, id: &Id| s.mailbox.message(*id).is_some_and(|m| !m.read && !m.draft);
    let i = (0..rows.len().saturating_sub(1)).find(|i| unread(&s, &rows[*i]) && unread(&s, &rows[i + 1])).unwrap();
    (s, rows[i], rows[i + 1])
}

fn read(s: &Session, id: Id) -> bool {
    s.mailbox.message(id).unwrap().read
}

#[test]
fn without_a_delay_selecting_marks_it_read_at_once() {
    let (mut s, a, _) = with(0);
    assert_eq!(s.prefs.read_delay, 0);
    run(&mut s, "mail.select", json!({"id": a}));
    assert!(read(&s, a));
    assert_eq!(s.read_waiting(), None);
}

#[test]
fn with_a_delay_it_waits_and_then_is_marked() {
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    assert!(!read(&s, a), "selecting only starts the wait");
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(a));
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, a));
    assert_eq!(s.read_waiting(), None);
}

#[test]
fn moving_on_before_the_time_is_up_leaves_it_unread() {
    let (mut s, a, b) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    run(&mut s, "mail.next", json!({}));
    assert_eq!(s.sel.messages, [b]);
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(b));
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a), "the first one was moved on from in time");
    assert!(read(&s, b));
}

#[test]
fn the_same_message_selected_again_starts_its_wait_again() {
    let (mut s, a, b) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    let first = s.read_waiting().unwrap();
    run(&mut s, "mail.select", json!({"id": b}));
    run(&mut s, "mail.select", json!({"id": a}));
    let again = s.read_waiting().unwrap();
    assert_eq!(again.0, a);
    assert_ne!(again, first, "the window counts the seconds again");
}

#[test]
fn opened_in_a_window_of_its_own_it_is_marked_at_once() {
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.select", json!({"id": a, "open": true}));
    assert!(read(&s, a));
    assert_eq!(s.read_waiting(), None);
}

#[test]
fn nothing_is_marked_once_the_pane_no_longer_shows_it_alone() {
    // The pane turned off while it waits.
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    s.view.reading_pane = Pane::Off;
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": false}));
    assert!(!read(&s, a));
    assert_eq!(s.read_waiting(), None);
    // Another message added to the selection.
    let (mut s, a, b) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    run(&mut s, "mail.select", json!({"id": b, "extend": true}));
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a) && !read(&s, b));
    // Marking opened mail turned off in the meantime.
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    run(&mut s, "file.options", json!({"markReadOnOpen": false}));
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a));
    // And with nothing waiting it does nothing.
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a));
}

#[test]
fn the_delay_is_saved_capped_and_a_wrong_one_is_refused() {
    let (mut s, _, _) = with(0);
    run(&mut s, "file.options", json!({"readDelay": 5}));
    let saved = serde_json::to_value(&s.prefs).unwrap();
    assert_eq!(saved["readDelay"], 5);
    assert_eq!(serde_json::from_value::<Prefs>(saved).unwrap().read_delay, 5);
    // Settings saved before there was a delay read as none, and none isn't written.
    let mut old = serde_json::to_value(Prefs::default()).unwrap();
    assert!(old.get("readDelay").is_none());
    old.as_object_mut().unwrap().remove("readDelay");
    assert_eq!(serde_json::from_value::<Prefs>(old).unwrap().read_delay, 0);
    run(&mut s, "file.options", json!({"readDelay": 100_000}));
    assert_eq!(s.prefs.read_delay, READ_DELAY_MAX);
    for wrong in [json!(-1), json!(2.5), json!("10"), Value::Null] {
        assert!(s.run("file.options", &json!({"readDelay": wrong, "markReadOnOpen": false})).is_err(), "{wrong}");
        assert_eq!(s.prefs.read_delay, READ_DELAY_MAX, "{wrong}");
        assert!(s.prefs.mark_read_on_open, "{wrong}: nothing else changes either");
    }
}

/// Away from the message without selecting another: nothing is marked. (A reply written in the
/// reading pane is the window's to see: `crate::read_delay` in the front end.)
#[test]
fn leaving_the_message_some_other_way_marks_nothing() {
    let ways: [(&str, fn(&mut Session, Id)); 4] = [
        ("calendar", |s, _| {
            run(s, "view.calendar", json!({}));
        }),
        ("another folder", |s, a| {
            let folder = s.mailbox.message(a).unwrap().folder;
            let other = s.mailbox.folders.iter().map(|f| f.id).find(|f| *f != folder).unwrap();
            run(s, "folder.select", json!({"id": other}));
        }),
        ("a search", |s, _| {
            run(s, "view.search", json!({"query": "zzzz nothing matches this"}));
        }),
        ("a filter", |s, _| {
            run(s, "view.filter", json!({"value": "flagged"}));
        }),
    ];
    for (name, way) in ways {
        let (mut s, a, _) = with(10);
        run(&mut s, "mail.select", json!({"id": a}));
        way(&mut s, a);
        let _ = s.run("mail.markShownRead", &json!({}));
        assert!(!read(&s, a), "{name}: selected {:?}", s.sel.messages);
    }
}

#[test]
fn marking_it_unread_on_purpose_ends_its_wait() {
    let (mut s, a, b) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    run(&mut s, "mail.markUnread", json!({"ids": [b]}));
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(a), "another message marked unread changes nothing");
    run(&mut s, "mail.markUnread", json!({"ids": [a]}));
    assert_eq!(s.read_waiting(), None);
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a), "the time running out doesn't undo Mark as Unread");

    // Unread/ Read: marking it read leaves nothing to wait for; turning it back to unread ends
    // the wait too.
    let (mut s, a, _) = with(10);
    run(&mut s, "mail.select", json!({"id": a}));
    run(&mut s, "mail.toggleRead", json!({"ids": [a]}));
    assert!(read(&s, a));
    run(&mut s, "mail.toggleRead", json!({"ids": [a]}));
    assert!(!read(&s, a));
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, a));
}
