// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which message is selected after the selected one leaves the list (#1604): the one below, as
//! before, or, when the owner chose it in File › Options › Mail, the one above.

use mailcraft_model::{FolderKind, Id};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{AfterRemoval, Session, sample};

/// Wednesday 2026-10-14 16:00 UTC.
fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The sample's Inbox, and its rows from the top.
fn inbox() -> (Session, Vec<Id>) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    assert!(rows.len() >= 5, "the sample's Inbox has rows to walk");
    (s, rows)
}

#[test]
fn by_default_the_message_below_is_selected() {
    let (mut s, rows) = inbox();
    assert_eq!(s.prefs.after_removal, AfterRemoval::Below);
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
}

#[test]
fn with_above_chosen_delete_and_move_walk_up_the_list() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    assert_eq!(s.prefs.after_removal, AfterRemoval::Above);
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[2]], "Delete goes to the message above");
    let account = s.mailbox.accounts[0].id;
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    run(&mut s, "mail.move", json!({"folder": archive}));
    assert_eq!(s.sel.messages, [rows[1]], "Move goes up too");
}

#[test]
fn with_above_chosen_several_messages_go_to_the_one_above_the_first() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"ids": [rows[2], rows[3], rows[4]]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]]);
}

#[test]
fn with_above_chosen_the_top_message_goes_to_the_new_top() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"id": rows[0]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]], "nothing above: the first row left");
}

#[test]
fn with_above_chosen_a_conversation_goes_to_the_row_above() {
    let (mut s, _) = inbox();
    run(&mut s, "view.conversations", json!({"value": true}));
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]]);
}

#[test]
fn the_choice_is_kept_and_a_wrong_one_changes_nothing() {
    let (mut s, _) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    assert!(s.run("file.options", &json!({"afterRemoval": "sideways"})).is_err());
    assert!(s.run("file.options", &json!({"afterRemoval": true})).is_err());
    assert_eq!(s.prefs.after_removal, AfterRemoval::Above);
    let saved = serde_json::to_value(&s.prefs).unwrap();
    assert_eq!(saved["afterRemoval"], "above");
    let back: crate::Prefs = serde_json::from_value(saved).unwrap();
    assert_eq!(back.after_removal, AfterRemoval::Above);
    // Settings saved before this was kept read as today's behaviour.
    let older: crate::Prefs = serde_json::from_value(json!({"markReadOnOpen": true})).unwrap();
    assert_eq!(older.after_removal, AfterRemoval::Below);
    run(&mut s, "file.options", json!({"afterRemoval": "below"}));
    assert_eq!(s.prefs.after_removal, AfterRemoval::Below);
}

/// The inbox arranged by categories (#327), the rows `[a, c, d]` under Blue and `[a, b]` under
/// Red: a is listed twice, its second row under Red.
fn two_rows_of_a() -> (Session, [Id; 4]) {
    let (mut s, _) = inbox();
    let every: Vec<Id> = s.mailbox.messages.keys().copied().collect();
    for id in every {
        s.mailbox.message_mut(id).unwrap().categories.clear();
    }
    let ids: Vec<Id> = s.rows().iter().map(|r| r.id).filter(|id| s.mailbox.message(*id).is_some_and(|m| !m.pinned)).take(4).collect();
    let ids = [ids[0], ids[1], ids[2], ids[3]];
    let cats: [&[&str]; 4] = [&["Red category", "Blue category"], &["Red category"], &["Blue category"], &["Blue category"]];
    for (k, (id, names)) in ids.iter().zip(cats).enumerate() {
        let m = s.mailbox.message_mut(*id).unwrap();
        m.received = now() + 1000 - k as i64;
        m.categories = names.iter().map(|c| c.to_string()).collect();
    }
    run(&mut s, "view.sort", json!({"by": "categories"}));
    let [a, b, c, d] = ids;
    let rows: Vec<(Id, u16)> = s.rows().iter().filter(|r| ids.contains(&r.id)).map(|r| (r.id, r.copy)).collect();
    assert_eq!(rows, [(a, 0), (c, 0), (d, 0), (a, 1), (b, 0)]);
    (s, ids)
}

#[test]
fn a_message_listed_twice_is_selected_on_the_row_next_to_the_one_removed() {
    // Above: b's row is under a's second one, not its first.
    let (mut s, [a, b, ..]) = two_rows_of_a();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"id": b}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [a]);
    assert_eq!(s.sel.focus_copy(), 1, "a's row under Red, just above b's");

    // Below: d's row is over a's second one.
    let (mut s, [a, _, _, d]) = two_rows_of_a();
    run(&mut s, "mail.select", json!({"id": d}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [a]);
    assert_eq!(s.sel.focus_copy(), 1, "a's row under Red, just below d's");

    // A message listed once keeps going to its only row.
    let (mut s, [_, _, c, d]) = two_rows_of_a();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"id": d}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [c]);
    assert_eq!(s.sel.focus_copy(), 0);
}

#[test]
fn a_shift_range_after_it_runs_from_the_row_selected_not_the_first_copy() {
    // Rows [a, c, d] under Blue and [a, b] under Red: deleting b goes up to a's row under Red.
    let (mut s, [a, b, c, d]) = two_rows_of_a();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"id": b}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.focus_copy(), 1);
    // Shift-click on d: from a's row under Red up to d, so c, above d, is left out.
    run(&mut s, "mail.select", json!({"id": d, "range": true}));
    let mut picked = s.sel.messages.clone();
    picked.sort_unstable();
    let mut want = vec![a, d];
    want.sort_unstable();
    assert_eq!(picked, want, "not c, between a's first row and d");
    assert!(!s.sel.messages.contains(&c));
}
