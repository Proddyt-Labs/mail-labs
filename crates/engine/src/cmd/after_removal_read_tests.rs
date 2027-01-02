// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The message selected after the selected one leaves the list (deleted, archived, moved, sent to
//! Junk, snoozed) is read as one the owner steps to is (#2004, #2624): marked read when the
//! reading pane shows it and File › Options marks opened mail read, or once its seconds are up.

use mailcraft_model::{Address, Attachment, FolderKind, HeaderBlock, HeaderLine, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Session, sample};

/// Wednesday 2026-10-14 16:00 UTC.
fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The sample's Inbox with every message of it unread, and its rows from the top.
fn inbox() -> (Session, Vec<Id>) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "inbox"}));
    let rows: Vec<Id> = s.rows().iter().map(|r| r.id).collect();
    assert!(rows.len() >= 5, "the sample's Inbox has rows to walk");
    run(&mut s, "mail.markUnread", json!({"ids": rows}));
    assert!(rows.iter().all(|id| !read(&s, *id)));
    (s, rows)
}

fn read(s: &Session, id: Id) -> bool {
    s.mailbox.message(id).unwrap().read
}

#[test]
fn the_message_delete_goes_to_is_marked_read() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    assert!(read(&s, rows[2]), "a message clicked is read");
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(read(&s, rows[3]), "the message the reading pane shows now is read, as when it is clicked");
    assert!(!read(&s, rows[4]), "and only that one");
}

/// Every command that takes the selected message out of the list goes to the next one the same way.
#[test]
fn archive_move_junk_snooze_and_delete_for_good_do_the_same() {
    let commands: [(&str, fn(&Session) -> Value); 6] = [
        ("mail.delete", |_| json!({})),
        ("mail.deletePermanently", |_| json!({})),
        ("mail.archive", |_| json!({})),
        ("mail.junk", |_| json!({})),
        ("mail.move", |s| json!({"folder": s.mailbox.folder_of_kind(s.mailbox.accounts[0].id, FolderKind::Archive).unwrap()})),
        ("mail.snooze", |_| json!({"until": now() + 3600})),
    ];
    for (id, params) in commands {
        let (mut s, rows) = inbox();
        run(&mut s, "mail.select", json!({"id": rows[2]}));
        let params = params(&s);
        run(&mut s, id, params);
        assert_eq!(s.sel.messages, [rows[3]], "{id}");
        assert!(read(&s, rows[3]), "{id}: the message it goes to is read");
        assert!(!read(&s, rows[4]), "{id}: and only that one");
    }
    // Block Sender sends the message to Junk too.
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "junk.blockSender", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(read(&s, rows[3]), "junk.blockSender: the message it goes to is read");
}

#[test]
fn going_up_the_message_above_is_marked_read() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"afterRemoval": "above"}));
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert!(read(&s, rows[2]));
    assert!(!read(&s, rows[4]));
}

#[test]
fn several_messages_deleted_go_to_the_next_one_read() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"ids": [rows[1], rows[2]]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(read(&s, rows[3]));
    // One of two selected deleted by its id: the other, alone in the reading pane now, is read.
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"ids": [rows[1], rows[2]]}));
    assert!(!read(&s, rows[1]) && !read(&s, rows[2]), "two selected are in no reading pane");
    run(&mut s, "mail.delete", json!({"ids": [rows[1]]}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert!(read(&s, rows[2]));
}

/// In the Unread tab the message gone to is read, and stays listed while it is selected (#428), as
/// one clicked there does.
#[test]
fn in_the_unread_tab_the_message_gone_to_is_read_and_stays_listed() {
    let (mut s, rows) = inbox();
    run(&mut s, "view.filter", json!({"value": "unread"}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(read(&s, rows[3]));
    assert!(s.rows().iter().any(|r| r.id == rows[3]), "still listed while selected");
}

/// With File › Options waiting some seconds (#1757), the message gone to waits them, and the one
/// deleted waits no more.
#[test]
fn with_a_delay_the_message_gone_to_waits_its_seconds() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(rows[2]));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(!read(&s, rows[3]), "not marked before its seconds are up");
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(rows[3]), "it is the one that waits now");
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, rows[3]));
    // Marked once its seconds were up, as one clicked is, it was no part of the Delete: Undo
    // brings the message deleted back and leaves that one read.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert!(read(&s, rows[3]));
}

/// A draft gone to is shown as a draft is, and never marked read.
#[test]
fn a_draft_gone_to_is_not_marked_read() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    run(&mut s, "folder.select", json!({"kind": "drafts"}));
    let first = s.rows().first().map(|r| r.id).unwrap();
    let (account, folder) = s.mailbox.message(first).map(|m| (m.account, m.folder)).unwrap();
    let when = now() - 90 * 86_400;
    let older =
        Message { account, folder, draft: true, read: false, subject: "Half a thought".into(), date: when, received: when, ..Default::default() };
    let older = s.mailbox.add_message(older).unwrap();
    s.mailbox_changed();
    run(&mut s, "mail.select", json!({"id": first}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [older]);
    assert!(!read(&s, older));
}

#[test]
fn nothing_is_marked_when_options_say_not_or_the_pane_is_off() {
    // File › Options doesn't mark opened mail read.
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"markReadOnOpen": false}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(!read(&s, rows[3]));
    // The reading pane is off: the message selected isn't shown.
    let (mut s, rows) = inbox();
    run(&mut s, "view.readingPane", json!({"value": "off"}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(!read(&s, rows[3]));
    assert_eq!(s.read_waiting(), None);
}

/// Delete that lands on a collapsed group's row (#929, #1318) marks nothing of the group read: the
/// row stands for no message, and the reading pane shows none.
#[test]
fn a_collapsed_groups_row_gone_to_marks_nothing_read() {
    let (mut s, _) = inbox();
    let rows = s.rows().to_vec();
    // A group whose heading has a message row right above it.
    let at = rows.iter().enumerate().skip(1).find(|(i, r)| r.group.is_some() && rows[i - 1].under.is_none()).map(|(i, _)| i).unwrap();
    let (above, group) = (rows[at - 1].id, rows[at].group.clone().unwrap());
    run(&mut s, "view.collapseGroup", json!({"group": group}));
    let head = s.rows().iter().find(|r| r.folded.is_some()).cloned().unwrap();
    run(&mut s, "mail.select", json!({"id": above}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [head.id]);
    assert!(s.on_collapsed_group());
    assert!(head.members.iter().all(|id| !read(&s, *id)), "nothing of the collapsed group is read");
}

/// Reply and Delete leaves the next message unread while the reply is in the reading pane, and
/// queues it for `mail.markShownRead` once the reading pane shows it (such as when the reply opens
/// in a window of its own).
#[test]
fn reply_and_delete_leaves_the_next_message_unread() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    let r = run(&mut s, "mail.replyAndDelete", json!({}));
    assert_eq!(r["deleted"], true);
    assert!(s.compose.is_some());
    assert!(!read(&s, rows[3]));
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(rows[3]));
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, rows[3]));
}

/// The mark is no part of the Delete, as a click's is no step: Undo brings the message deleted
/// back, selected, and leaves the one gone to read, as it does with a delay; Redo deletes again.
#[test]
fn undo_brings_back_the_message_deleted_and_leaves_the_next_one_read() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert!(read(&s, rows[3]));
    run(&mut s, "edit.undo", json!({}));
    let folder = s.view.folder;
    assert_eq!(s.mailbox.message(rows[2]).unwrap().folder, folder);
    assert_eq!(s.sel.messages, [rows[2]]);
    assert!(read(&s, rows[2]), "the message deleted is back as it was, read");
    assert!(read(&s, rows[3]), "the one Delete went to stays read");
    assert!(!read(&s, rows[4]));
    run(&mut s, "edit.redo", json!({}));
    assert_ne!(s.mailbox.message(rows[2]).unwrap().folder, folder);
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(read(&s, rows[3]));
}

/// A removal that leaves the selection alone (the trash icon of another row, by its id) leaves
/// the message waiting its seconds as it was: its wait doesn't start again.
#[test]
fn deleting_another_row_leaves_the_wait_alone() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    let waiting = s.read_waiting();
    assert_eq!(waiting.map(|(id, _)| id), Some(rows[2]));
    run(&mut s, "mail.delete", json!({"ids": [rows[4]]}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.read_waiting(), waiting, "the same wait, not one started again");
    assert!(!read(&s, rows[2]) && !read(&s, rows[3]));
}

/// The sample with an account of Ada's whose Inbox has a meeting request (Bo's) and, below it, a
/// message (unread), and File › Options set to delete a request once it is answered (#755).
fn request_and_next() -> (Session, Id, Id) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = run(&mut s, "account.add", json!({"email": "ada@example.org", "name": "Ada", "incoming": {"host": "imap.example.org"}}));
    let account = added["id"].as_u64().unwrap();
    s.prefs.delete_answered_requests = true;
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:uid-2004\r\nSUMMARY:Design review\r\n\
               DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\nORGANIZER;CN=Bo:mailto:bo@example.org\r\n\
               ATTENDEE;CN=Ada:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let (early, late) = (now() - 7_200, now() - 3_600);
    let request = Message {
        account,
        folder,
        message_id: "request-2004@example.org".into(),
        from: Address::new("Bo", "bo@example.org"),
        to: vec![Address::new("Ada", "ada@example.org")],
        subject: "Design review".into(),
        attachments: vec![Attachment::new("invite.ics", "text/calendar", ics.as_bytes().to_vec())],
        date: late,
        received: late,
        ..Default::default()
    };
    let request = s.mailbox.add_message(request).unwrap();
    let next = Message { account, folder, subject: "Minutes".into(), date: early, received: early, ..Default::default() };
    let next = s.mailbox.add_message(next).unwrap();
    s.mailbox_changed();
    run(&mut s, "folder.select", json!({"id": folder}));
    assert_eq!(s.rows().iter().map(|r| r.id).collect::<Vec<_>>(), [request, next]);
    run(&mut s, "mail.select", json!({"id": request}));
    assert!(!read(&s, next));
    (s, request, next)
}

/// A meeting request answered in the reading pane, deleted with its answer, goes to the next
/// message as Delete does: read.
#[test]
fn a_meeting_request_deleted_once_answered_goes_to_the_next_one_read() {
    let (mut s, request, next) = request_and_next();
    let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
    assert_eq!(answer["deleted"], true);
    assert_eq!(s.sel.messages, [next]);
    assert!(read(&s, next));
}

/// With another module in view (the request answered in a window of its own, the Calendar in the
/// main one), no reading pane shows the message gone to: it is not marked read.
#[test]
fn with_mail_out_of_view_the_message_gone_to_is_not_marked_read() {
    let (mut s, request, next) = request_and_next();
    run(&mut s, "view.calendar", json!({}));
    let answer = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
    assert_eq!(answer["deleted"], true);
    assert_eq!(s.sel.messages, [next]);
    assert!(!read(&s, next));
    // A delete of the selected message by an agent or a script likewise.
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "view.calendar", json!({}));
    run(&mut s, "mail.delete", json!({"ids": [rows[2]]}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(!read(&s, rows[3]));
}

/// A reply written in the reading pane hides the message the Delete of its source goes to (the
/// trash icon of its row leaves the reply open). Whether the pane shows a message being written
/// is the window's to say, as for File › Options' seconds: the message is not marked at once but
/// waits for `mail.markShownRead`, which the window runs once the pane shows it, with no seconds
/// to wait too.
#[test]
fn with_a_message_being_written_the_message_gone_to_waits_for_the_pane() {
    let (mut s, rows) = inbox();
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.reply", json!({}));
    assert!(s.compose.is_some());
    run(&mut s, "mail.delete", json!({"ids": [rows[2]]}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert!(s.compose.is_some(), "the reply stays open");
    assert!(!read(&s, rows[3]), "not marked while the reply may hide it");
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(rows[3]), "it waits for the window");
    // The reply sent, discarded or in a window of its own, the pane shows the message.
    run(&mut s, "compose.discard", json!({}));
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, rows[3]));
    // With nothing being written, it is marked at once, as before.
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.sel.messages, [rows[4]]);
    assert!(read(&s, rows[4]));
}

/// Undo and Redo put a selection back; they open nothing. A message that waited its seconds in
/// the reading pane waits no more once the selection put back is another, so a Redo that selects
/// it again doesn't mark it read on the seconds counted before the Undo.
#[test]
fn undo_and_redo_end_the_wait_when_they_change_the_selection() {
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.delete", json!({}));
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(rows[3]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.read_waiting(), None, "the message deleted is selected again: the next one waits no more");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(s.sel.messages, [rows[3]]);
    assert_eq!(s.read_waiting(), None, "no wait carried over from before the Undo");
    run(&mut s, "mail.markShownRead", json!({}));
    assert!(!read(&s, rows[3]));
    // An Undo that leaves the selection as it is leaves its wait alone.
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    run(&mut s, "mail.toggleFlag", json!({"ids": [rows[4]]}));
    let waiting = s.read_waiting();
    assert_eq!(waiting.map(|(id, _)| id), Some(rows[2]));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.read_waiting(), waiting);
}

/// An Undo refused once it ran (an agent's that would take away the appointment the owner is
/// changing, #767) leaves the selection as it was, and the wait of the message selected with it:
/// that message is still marked read once its seconds are up.
#[test]
fn a_refused_undo_leaves_the_wait_as_it_was() {
    let (mut s, request, next) = request_and_next();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "calendar.respond", json!({"message": request, "response": "accept"}));
    assert_eq!(s.sel.messages, [next]);
    let waiting = s.read_waiting();
    assert_eq!(waiting.map(|(id, _)| id), Some(next));
    let event = s.mailbox.events.values().find(|e| e.uid == "uid-2004").map(|e| e.id).unwrap();
    s.owner_changing = vec![event];
    s.agent = Some(crate::agent::Class::ALL.to_vec());
    let refused = s.run("edit.undo", &json!({}));
    s.agent = None;
    s.owner_changing = Vec::new();
    assert!(refused.unwrap_err().to_string().contains("the owner is changing in the window"));
    assert_eq!(s.sel.messages, [next]);
    assert_eq!(s.read_waiting(), waiting, "the same wait as before the Undo");
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, next));
    // A removal refused once it ran (an agent's move into the Outbox, which it may not send
    // from) leaves the message selected waiting, not the one it went to.
    let (mut s, rows) = inbox();
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    let waiting = s.read_waiting();
    assert_eq!(waiting.map(|(id, _)| id), Some(rows[2]));
    let outbox = s.mailbox.folder_of_kind(s.mailbox.message(rows[2]).unwrap().account, FolderKind::Outbox).unwrap();
    s.agent = Some(Vec::new());
    let refused = s.run("mail.move", &json!({"folder": outbox}));
    s.agent = None;
    assert!(refused.is_err());
    assert_eq!(s.sel.messages, [rows[2]]);
    assert_eq!(s.read_waiting(), waiting, "the same wait as before the move");
}

/// A search of every folder lists two unread messages, and a Move takes both to a folder of the
/// owner's, where the search still lists them. The selection falls on one of the two, which the
/// Move moved too, and it is marked read. That mark is no part of the Move either: Undo puts the
/// message back where it was and leaves it read.
#[test]
fn a_message_the_move_moved_too_stays_read_after_undo() {
    for selected in [1, 2] {
        let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
        let account = s.mailbox.accounts[0].id;
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let (early, late) = (now() - 7_200, now() - 3_600);
        let first = Message { account, folder: inbox, subject: "Zebrafish tank one".into(), date: late, received: late, ..Default::default() };
        let first = s.mailbox.add_message(first).unwrap();
        let second = Message { account, folder: inbox, subject: "Zebrafish tank two".into(), date: early, received: early, ..Default::default() };
        let second = s.mailbox.add_message(second).unwrap();
        s.mailbox_changed();
        let projects = run(&mut s, "folder.new", json!({"name": "Projects", "account": account, "parent": null}))["id"].as_u64().unwrap();
        run(&mut s, "folder.select", json!({"id": inbox}));
        run(&mut s, "view.search", json!({"query": "zebrafish", "scope": "everywhere"}));
        assert_eq!(s.rows().iter().map(|r| r.id).collect::<Vec<_>>(), [first, second]);
        // The first alone (read once clicked), both moved by their ids; or both selected and moved.
        let picked = &[first, second][..selected];
        run(&mut s, "mail.select", json!({"ids": picked}));
        run(&mut s, "mail.move", json!({"ids": [first, second], "folder": projects}));
        assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == projects));
        assert_eq!(s.rows().iter().map(|r| r.id).collect::<Vec<_>>(), [first, second], "the search still lists both");
        assert_eq!(s.sel.messages, [second], "{selected} selected");
        assert!(read(&s, second), "{selected} selected: the message the selection fell on is read");
        run(&mut s, "edit.undo", json!({}));
        assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == inbox), "{selected} selected: both back");
        assert!(read(&s, second), "{selected} selected: Undo leaves the one the Move went to read");
        assert_eq!(read(&s, first), selected == 1, "{selected} selected: the first as it was before the Move");
    }
}

/// The same Move, of a message whose `List-Unsubscribe` line an earlier version left in its header
/// block: shown once the selection falls on it, the line is lifted onto it (#1751). Undo puts the
/// message back as the step holds it, from before that, and it gets the line again when shown.
#[test]
fn a_message_the_move_moved_too_gets_its_header_lines_again_after_undo() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let account = s.mailbox.accounts[0].id;
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let (early, late) = (now() - 7_200, now() - 3_600);
    let first = Message { account, folder: inbox, subject: "Zebrafish tank one".into(), date: late, received: late, ..Default::default() };
    let first = s.mailbox.add_message(first).unwrap();
    let unsubscribe = HeaderLine { at: 0, name: "List-Unsubscribe".into(), value: "<mailto:leave@example.org>".into() };
    let second = Message {
        account,
        folder: inbox,
        subject: "Zebrafish tank two".into(),
        date: early,
        received: early,
        header_block: HeaderBlock::of(&[unsubscribe]),
        ..Default::default()
    };
    let second = s.mailbox.add_message(second).unwrap();
    s.mailbox_changed();
    let projects = run(&mut s, "folder.new", json!({"name": "Projects", "account": account, "parent": null}))["id"].as_u64().unwrap();
    run(&mut s, "folder.select", json!({"id": inbox}));
    run(&mut s, "view.search", json!({"query": "zebrafish", "scope": "everywhere"}));
    let line = |s: &Session| s.mailbox.message(second).unwrap().header("List-Unsubscribe").map(str::to_string);
    assert_eq!(line(&s), None, "in the block until it is shown");
    run(&mut s, "mail.select", json!({"id": first}));
    run(&mut s, "mail.move", json!({"ids": [first, second], "folder": projects}));
    assert_eq!(s.sel.messages, [second]);
    assert_eq!(line(&s).as_deref(), Some("<mailto:leave@example.org>"), "lifted once shown");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.mailbox.message(second).unwrap().folder, inbox);
    assert!(read(&s, second), "Undo leaves it read");
    assert_eq!(line(&s), None, "the line back in the block, as the step holds it");
    run(&mut s, "mail.select", json!({"id": second}));
    assert_eq!(line(&s).as_deref(), Some("<mailto:leave@example.org>"), "lifted again once shown again");
}

/// The same Move with File › Options waiting some seconds (#1757): the message the selection fell
/// on is marked once they are up, by `mail.markShownRead`, after the Move was taken. While the Move
/// is the last step done, that mark is no part of it either, as one made at once isn't: Undo puts
/// the message back where it was and leaves it read.
#[test]
fn a_message_the_move_moved_too_stays_read_after_undo_once_its_seconds_are_up() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let account = s.mailbox.accounts[0].id;
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let (early, late) = (now() - 7_200, now() - 3_600);
    let first = Message { account, folder: inbox, subject: "Zebrafish tank one".into(), date: late, received: late, ..Default::default() };
    let first = s.mailbox.add_message(first).unwrap();
    let second = Message { account, folder: inbox, subject: "Zebrafish tank two".into(), date: early, received: early, ..Default::default() };
    let second = s.mailbox.add_message(second).unwrap();
    s.mailbox_changed();
    let projects = run(&mut s, "folder.new", json!({"name": "Projects", "account": account, "parent": null}))["id"].as_u64().unwrap();
    run(&mut s, "folder.select", json!({"id": inbox}));
    run(&mut s, "view.search", json!({"query": "zebrafish", "scope": "everywhere"}));
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": first}));
    run(&mut s, "mail.move", json!({"ids": [first, second], "folder": projects}));
    assert_eq!(s.sel.messages, [second]);
    assert!(!read(&s, second), "not marked before its seconds are up");
    assert_eq!(s.read_waiting().map(|(id, _)| id), Some(second));
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, second));
    run(&mut s, "edit.undo", json!({}));
    assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == inbox), "both back");
    assert!(read(&s, second), "Undo leaves the one the Move went to read");
    assert!(!read(&s, first), "the first as it was before the Move");
    run(&mut s, "edit.redo", json!({}));
    assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == projects));
    assert!(read(&s, second));
}

/// A removal refused once it ran (an agent's move into the Outbox, which it may not send from)
/// puts back the message it went to as it was, from before its header lines were lifted when it
/// was shown (#1751). It gets them when it is shown.
#[test]
fn a_refused_removal_leaves_the_message_it_went_to_with_its_header_lines_to_lift() {
    let (mut s, rows) = inbox();
    let unsubscribe = HeaderLine { at: 0, name: "List-Unsubscribe".into(), value: "<mailto:leave@example.org>".into() };
    s.mailbox.message_mut(rows[3]).unwrap().header_block = HeaderBlock::of(&[unsubscribe]);
    s.mailbox_changed();
    let line = |s: &Session| s.mailbox.message(rows[3]).unwrap().header("List-Unsubscribe").map(str::to_string);
    assert_eq!(line(&s), None, "in the block until it is shown");
    run(&mut s, "mail.select", json!({"id": rows[2]}));
    let outbox = s.mailbox.folder_of_kind(s.mailbox.message(rows[2]).unwrap().account, FolderKind::Outbox).unwrap();
    s.agent = Some(Vec::new());
    let refused = s.run("mail.move", &json!({"folder": outbox}));
    s.agent = None;
    assert!(refused.is_err());
    assert_eq!(s.sel.messages, [rows[2]]);
    assert!(!read(&s, rows[3]), "the message the move went to is put back as it was");
    assert_eq!(line(&s), None, "its line too");
    run(&mut s, "mail.select", json!({"id": rows[3]}));
    assert_eq!(line(&s).as_deref(), Some("<mailto:leave@example.org>"), "lifted once shown");
}

/// The same Move with File › Options waiting some seconds, of two messages out of the Outbox. An
/// agent's Undo, which would put them back in the Outbox (it may not send from there), is refused
/// once it ran: the Move is the last step done again, and the message the selection fell on still
/// waits. The mark made once its seconds are up goes into the Move as before: the owner's Undo
/// puts the message back and leaves it read.
#[test]
fn after_a_refused_undo_a_mark_made_once_the_seconds_are_up_still_stays_through_undo() {
    use crate::agent::Class;
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let account = s.mailbox.accounts[0].id;
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let (early, late) = (now() - 7_200, now() - 3_600);
    let first = Message { account, folder: outbox, subject: "Zebrafish tank one".into(), date: late, received: late, ..Default::default() };
    let first = s.mailbox.add_message(first).unwrap();
    let second = Message { account, folder: outbox, subject: "Zebrafish tank two".into(), date: early, received: early, ..Default::default() };
    let second = s.mailbox.add_message(second).unwrap();
    s.mailbox_changed();
    let projects = run(&mut s, "folder.new", json!({"name": "Projects", "account": account, "parent": null}))["id"].as_u64().unwrap();
    run(&mut s, "view.search", json!({"query": "zebrafish", "scope": "everywhere"}));
    run(&mut s, "file.options", json!({"readDelay": 10}));
    run(&mut s, "mail.select", json!({"id": first}));
    run(&mut s, "mail.move", json!({"ids": [first, second], "folder": projects}));
    assert_eq!(s.sel.messages, [second]);
    let waiting = s.read_waiting();
    assert_eq!(waiting.map(|(id, _)| id), Some(second));
    s.agent = Some(Class::ALL.into_iter().filter(|c| *c != Class::Send).collect());
    let refused = s.run("edit.undo", &json!({}));
    s.agent = None;
    assert!(refused.is_err(), "an agent without Send puts no mail in the Outbox");
    assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == projects), "the Move stands");
    assert_eq!(s.read_waiting(), waiting, "the same wait as before the Undo");
    assert_eq!(run(&mut s, "mail.markShownRead", json!({})), json!({"marked": true}));
    assert!(read(&s, second));
    run(&mut s, "edit.undo", json!({}));
    assert!([first, second].iter().all(|id| s.mailbox.message(*id).unwrap().folder == outbox), "both back");
    assert!(read(&s, second), "Undo leaves the one the Move went to read");
    assert!(!read(&s, first), "the first as it was before the Move");
}
