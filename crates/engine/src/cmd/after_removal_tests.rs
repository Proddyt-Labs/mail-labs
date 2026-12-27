// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which message is selected after the selected one leaves the list (#1604): the one below, as
//! before, or, when the owner chose it in File › Options › Mail, the one above, or the way the
//! keyboard was going through the list.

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
    // (The default follows the arrow keys; picked by a click, there is no way yet.)
    assert_eq!(s.prefs.after_removal, AfterRemoval::Heading);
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
    // Settings saved before this was kept read as the default.
    let older: crate::Prefs = serde_json::from_value(json!({"markReadOnOpen": true})).unwrap();
    assert_eq!(older.after_removal, AfterRemoval::Heading);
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

// The way I was going: above after Up, below after Down, below after a click.

/// The sample's Inbox with "the way I was going" chosen.
fn heading() -> (Session, Vec<Id>) {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "heading"}));
    assert_eq!(s.prefs.after_removal, AfterRemoval::Heading);
    (s, rows)
}

#[test]
fn going_up_delete_walks_up_the_list_and_at_the_top_goes_to_the_new_top() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]], "Up, then Delete: the message above");
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[0]], "Delete again goes on up");
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]], "nothing above: the first row left");
}

#[test]
fn going_down_delete_walks_down_the_list_and_at_the_bottom_goes_to_the_new_bottom() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[1]}));
    run(&mut s, "mail.next", json!({}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]], "Down, then Delete: the message below");
    let end = rows.len() - 1;
    run(&mut s, "mail.last", json!({}));
    assert_eq!(s.sel.messages, [rows[end]]);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[end - 1]], "nothing below: the last row left");
}

#[test]
fn a_click_starts_again_from_below() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    assert_eq!(s.heading(), None, "nothing to go on from a click");
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[4]], "a click, then Delete: the message below");
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    run(&mut s, "mail.select", json!({"id": rows[1]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[2]], "Up, then a click elsewhere, then Delete: below");
}

#[test]
fn another_sort_folder_or_search_leaves_no_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "view.reverseSort", json!({}));
    assert_eq!(s.heading(), None, "another sort");
    run(&mut s, "view.reverseSort", json!({}));
    assert_eq!(s.heading(), None, "sorted back as it was, on the same row: not found again");
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "view.search", json!({"query": "a"}));
    assert_eq!(s.heading(), None, "a search");
    run(&mut s, "view.search", json!({"query": ""}));
    assert_eq!(s.heading(), None, "the search cleared, on the same row of the same list again");
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "folder.select", json!({"kind": "sent"}));
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    assert_eq!(s.heading(), None, "another folder");
}

#[test]
fn a_range_shift_selected_upwards_goes_up() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[4]}));
    run(&mut s, "mail.previous", json!({"extend": true}));
    run(&mut s, "mail.previous", json!({"extend": true}));
    assert_eq!(s.sel.messages.len(), 3);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]], "the message above the range");
}

#[test]
fn a_range_shift_selected_downwards_goes_down() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[1]}));
    run(&mut s, "mail.next", json!({"extend": true}));
    run(&mut s, "mail.next", json!({"extend": true}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[4]], "the message below the range");
}

#[test]
fn page_up_and_home_go_up_page_down_and_end_go_down() {
    for (key, way) in [
        ("mail.pageUp", AfterRemoval::Above),
        ("mail.first", AfterRemoval::Above),
        ("mail.pageDown", AfterRemoval::Below),
        ("mail.last", AfterRemoval::Below),
    ] {
        let (mut s, rows) = heading();
        run(&mut s, "mail.select", json!({"id": rows[2]}));
        run(&mut s, key, json!({"rows": 1}));
        assert_eq!(s.heading(), Some(way), "{key}");
    }
}

#[test]
fn going_up_move_and_junk_go_up_too() {
    let (mut s, rows) = heading();
    let account = s.mailbox.accounts[0].id;
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    run(&mut s, "mail.select", json!({"id": rows[4]}));
    run(&mut s, "mail.previous", json!({}));
    run(&mut s, "mail.move", json!({"folder": archive}));
    assert_eq!(s.sel.messages, [rows[2]], "Move goes up");
    run(&mut s, "mail.junk", json!({}));
    assert_eq!(s.sel.messages, [rows[1]], "Junk goes up");
}

#[test]
fn going_up_a_conversation_goes_to_the_row_above() {
    let (mut s, _) = heading();
    run(&mut s, "view.conversations", json!({"value": true}));
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]]);
}

#[test]
fn an_agents_moves_leave_no_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    s.agent = Some(Vec::new());
    run(&mut s, "mail.previous", json!({}));
    s.agent = None;
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.heading(), None, "where the owner's Delete goes is the owner's");
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
}

#[test]
fn the_way_i_was_going_is_kept_and_never_saved_with_the_selection() {
    let (mut s, rows) = heading();
    let saved = serde_json::to_value(&s.prefs).unwrap();
    assert_eq!(saved["afterRemoval"], "heading");
    let back: crate::Prefs = serde_json::from_value(saved).unwrap();
    assert_eq!(back.after_removal, AfterRemoval::Heading);
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    let sel = serde_json::to_value(&s.sel).unwrap();
    assert!(sel.get("heading").is_none(), "{sel}");
}

#[test]
fn with_below_or_above_chosen_the_keys_change_nothing() {
    // Below after Up, above after Down: the choice, not the keys.
    for (choice, from, key, expect) in [("below", 3, "mail.previous", 3), ("above", 1, "mail.next", 1)] {
        let (mut s, rows) = inbox();
        run(&mut s, "file.options", json!({"afterRemoval": choice}));
        run(&mut s, "mail.select", json!({"id": rows[from]}));
        run(&mut s, key, json!({}));
        assert_eq!(s.sel.messages, [rows[2]]);
        run(&mut s, "mail.delete", json!({}));
        assert_eq!(s.sel.messages, [rows[expect]], "{choice}");
    }
}

#[test]
fn undo_selects_again_and_goes_on_the_same_way() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]]);
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.sel.messages, [rows[2]], "Undo selects it again");
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]], "and Delete goes up again");
}

/// With nothing chosen in the options, going up the list by the arrow keys and deleting goes on
/// up, not back down to the message just left.
#[test]
fn by_default_delete_goes_on_the_way_the_arrow_keys_were_going() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[4]}));
    run(&mut s, "mail.previous", json!({}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[1]]);
    // Turned round (rows 2 and 3 are gone: down from 1 is 4), it goes on down.
    run(&mut s, "mail.next", json!({}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[5]]);
}

/// A click on the very row the keyboard came to is a click: below after it.
#[test]
fn a_click_on_the_row_the_keyboard_came_to_leaves_no_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    assert_eq!(s.heading(), None);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
}

/// An agent that moves through the list and comes back to the owner's row has taken the heading.
#[test]
fn an_agents_moves_take_the_owners_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    s.agent = Some(Vec::new());
    run(&mut s, "mail.next", json!({}));
    run(&mut s, "mail.previous", json!({}));
    s.agent = None;
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.heading(), None);
}

/// Undoing something of another module puts the mail selection back as it is now, heading and all.
#[test]
fn an_undo_elsewhere_keeps_the_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "tasks.new", json!({"title": "Call"}));
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
}

/// An agent that deletes the message the owner went up to leaves the owner no heading on the
/// row that takes its place: their next Delete goes below.
#[test]
fn an_agents_delete_takes_the_owners_heading() {
    let (mut s, rows) = heading();
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.previous", json!({}));
    assert_eq!(s.heading(), Some(AfterRemoval::Above));
    s.agent = Some(Vec::new());
    run(&mut s, "mail.delete", json!({}));
    s.agent = None;
    assert_eq!(s.sel.messages, [rows[1]], "the agent's own Delete went the owner's way");
    assert_eq!(s.heading(), None);
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
}
