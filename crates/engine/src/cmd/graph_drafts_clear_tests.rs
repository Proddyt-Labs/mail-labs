// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a look for the clear copies of a message sent Encrypted comes to here (#2222). Every name
//! is invented.

use mailcraft_model::sync::{ClearCopies, ClearMarker, LATE_SAVE, MAX_CLEAR_MARKERS, ServerDraft, ServerMessage};
use mailcraft_model::{FolderKind, Id, Message};
use serde_json::json;

use super::{add_marker, clear_copies_done, marker};
use crate::Session;

const NOW: i64 = 1_900_000_000;

/// A Microsoft account with a message in its Outbox going Encrypted, saved on the server with a
/// marker: the session, the account, the message and its marker.
fn waiting(server: Option<&str>, looked_for: bool) -> (Session, Id, Id, String) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let marker = marker("ab12cd34", 7, 9);
    let sd = ServerDraft { marker: marker.clone(), clear_looked: looked_for, ..Default::default() };
    let server = server.map(|id| ServerMessage { id: id.into(), ..Default::default() });
    let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd), server, ..Default::default() };
    let id = s.mailbox.add_message(m).unwrap();
    (s, a, id, marker)
}

fn look(s: &mut Session, account: Id, looked: &ClearCopies, now: i64) -> Vec<String> {
    let mut said = Vec::new();
    clear_copies_done(&mut s.mailbox, account, looked, now, s.interface_language, &mut said);
    said
}

/// A copy the mailbox's list found and took away, of a message looked for already, was the
/// server's copy that message knew of: it knows of none now.
#[test]
fn a_copy_taken_away_by_the_lists_look_is_forgotten_by_its_message() {
    let (mut s, a, id, marker) = waiting(Some("AAMkAD-clear"), true);
    super::add_marker(&mut s.mailbox, a, marker.clone(), NOW + LATE_SAVE);
    let looked = ClearCopies { marker, taken: vec!["AAMkAD-clear".into()], started: NOW, ..Default::default() };
    look(&mut s, a, &looked, NOW);
    assert!(s.mailbox.message(id).unwrap().server.is_none());
}

/// A copy the server keeps is said once, however many looks (unfinished, so made again) find it.
#[test]
fn a_copy_the_server_keeps_is_said_once() {
    let (mut s, a, _, marker) = waiting(None, false);
    let looked = ClearCopies { marker, refused: 1, unfinished: true, started: NOW, ..Default::default() };
    let first = look(&mut s, a, &looked, NOW);
    assert_eq!(first.iter().filter(|l| l.contains("wouldn't let it be taken away")).count(), 1, "{first:?}");
    let again = look(&mut s, a, &looked, NOW + 60);
    assert!(again.is_empty(), "{again:?}");
}

/// A look that set out while a late save could still arrive doesn't let go of the marker, though
/// its answer is taken in after that: the save may have arrived after its list was read.
#[test]
fn a_look_that_set_out_before_the_end_keeps_the_marker() {
    let (mut s, a, _, marker) = waiting(None, true);
    super::add_marker(&mut s.mailbox, a, marker.clone(), NOW + LATE_SAVE);
    let looked = ClearCopies { marker: marker.clone(), started: NOW + LATE_SAVE - 1, ..Default::default() };
    look(&mut s, a, &looked, NOW + LATE_SAVE + 5);
    assert!(s.mailbox.clear_markers.iter().any(|c| c.marker == marker));
    // One that set out once a save could no longer arrive does.
    let looked = ClearCopies { marker: marker.clone(), started: NOW + LATE_SAVE, ..Default::default() };
    look(&mut s, a, &looked, NOW + LATE_SAVE + 5);
    assert!(!s.mailbox.clear_markers.iter().any(|c| c.marker == marker));
}

/// Adding a marker to a list at or past the cap (a file's that `repair` didn't see) lets go of
/// the oldest all at once, keeping the newest and the one added; under it, nothing goes (#2432).
#[test]
fn adding_a_marker_keeps_the_newest_within_the_cap() {
    for len in [0, 1, MAX_CLEAR_MARKERS - 1, MAX_CLEAR_MARKERS, MAX_CLEAR_MARKERS + 1, 100_000] {
        let (mut s, a, _, _) = waiting(None, false);
        let old = |n: usize| marker("ab12cd34", 1, n as u64);
        s.mailbox.clear_markers = (0..len).map(|n| ClearMarker { account: a, marker: old(n), until: NOW, told: false }).collect();
        let new = marker("ab12cd34", 2, 0);
        assert!(add_marker(&mut s.mailbox, a, new.clone(), NOW + LATE_SAVE));
        let kept: Vec<String> = s.mailbox.clear_markers.iter().map(|c| c.marker.clone()).collect();
        let mut want: Vec<String> = (len.saturating_sub(MAX_CLEAR_MARKERS - 1)..len).map(old).collect();
        want.push(new);
        assert_eq!(kept, want, "a list of {len}");
    }
}
