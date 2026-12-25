// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: the status bar's note of delayed mail reads the Outboxes' own messages from the folders'
//! counts, while they are of the mailbox as it is, rather than walking every message each second.
//! It says what the walk said. With a bench, ignored by `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine send_later_note_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build), 212,016 messages, 16 with a Send time, the
//! folders counted: a walk over every message 9.0 ms; the Outboxes' own 0.02 ms (medians of nine).

use std::time::Instant;

use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::json;

use super::*;

const T0: i64 = 1_800_000_000;

/// [`Session::send_later_note`] as it was before #2594: a walk over every message.
fn note_before(s: &Session) -> Option<SendLaterNote> {
    let now = s.now();
    let mut note = SendLaterNote::default();
    for m in s.mailbox.messages.values().filter(|m| m.send_at.is_some() && Some(m.id) != s.undo_send && waits_in_outbox(s, m)) {
        let Some(at) = m.send_at else { continue };
        if at > now {
            note.waiting = note.waiting.saturating_add(1);
            note.next = Some(note.next.map_or(at, |n| n.min(at)));
        } else if now.saturating_sub(at) >= LATE_AFTER {
            note.late = note.late.saturating_add(1);
            note.late_account.get_or_insert(m.account);
        }
    }
    (note != SendLaterNote::default()).then_some(note)
}

/// Two IMAP accounts, `filler` messages in each Inbox, and mail with a Send time: waiting, late,
/// held, being sent, in Drafts, and in the Outbox of each.
fn session(filler: usize) -> Session {
    let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
    let mut accounts = Vec::new();
    for name in ["avery", "kit"] {
        let a = s
            .run("account.add", &json!({"email": format!("{name}@mail.example"), "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example", "port": 587, "security": "starttls"}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        accounts.push(a);
    }
    for (n, a) in accounts.iter().enumerate() {
        let inbox = s.mailbox.folder_of_kind(*a, FolderKind::Inbox).unwrap();
        let outbox = s.mailbox.folder_of_kind(*a, FolderKind::Outbox).unwrap();
        let drafts = s.mailbox.folder_of_kind(*a, FolderKind::Drafts).unwrap();
        for i in 0..filler {
            s.mailbox.add_message(Message { account: *a, folder: inbox, subject: format!("Filler {i}"), ..Default::default() }).unwrap();
        }
        let at = |after: i64| Some(T0 + after + n as i64);
        let queued = [
            (outbox, at(600), false, false),
            (outbox, at(7200), false, false),
            (outbox, at(-3600), false, false),
            (outbox, at(-30), false, false),
            (outbox, at(900), true, false),
            (outbox, at(-3600), false, true),
            (drafts, at(300), false, false),
            (inbox, at(-3600), false, false),
        ];
        for (folder, send_at, sending, held) in queued {
            let mut m = Message { account: *a, folder, send_at, sending, subject: "Later".into(), ..Default::default() };
            if held {
                m.held = "a file it names can't be read".into();
            }
            s.mailbox.add_message(m).unwrap();
        }
    }
    s.mailbox_changed();
    s
}

#[test]
fn the_note_is_the_one_a_walk_over_every_message_gives() {
    let mut s = session(3_000);
    for counted in [false, true] {
        if counted {
            let _ = s.folder_counts();
        }
        assert_eq!(s.send_later_note(), note_before(&s), "{counted}");
        assert!(s.send_later_note().is_some_and(|n| n.waiting > 0 && n.late > 0), "{counted}");
        // The one Undo Send waits on isn't counted.
        let outbox = s.mailbox.folders.iter().find(|f| f.kind == FolderKind::Outbox).map(|f| f.id).unwrap();
        s.undo_send = s.mailbox.messages.values().find(|m| m.folder == outbox && m.send_at.is_some()).map(|m| m.id);
        assert_eq!(s.send_later_note(), note_before(&s), "{counted}: with Undo Send");
        s.undo_send = None;
    }
    // A message moved out of the Outbox, the counts made after it.
    let id: Id = s.mailbox.messages.values().filter(|m| m.send_at.is_some()).map(|m| m.id).next().unwrap();
    let inbox = s.mailbox.folders.iter().find(|f| f.kind == FolderKind::Inbox).map(|f| f.id).unwrap();
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap()).folder = inbox;
    s.mailbox_changed();
    assert_eq!(s.send_later_note(), note_before(&s), "moved, not counted yet");
    let _ = s.folder_counts();
    assert_eq!(s.send_later_note(), note_before(&s), "moved, counted");
}

#[test]
#[ignore]
fn send_later_note_bench() {
    let mut s = session(106_000);
    let _ = s.folder_counts();
    let ms = |f: &mut dyn FnMut()| {
        let start = Instant::now();
        f();
        start.elapsed().as_secs_f64() * 1000.0
    };
    let (mut before, mut now) = (Vec::new(), Vec::new());
    for _ in 0..9 {
        before.push(ms(&mut || assert!(note_before(&s).is_some())));
        now.push(ms(&mut || assert!(s.send_later_note().is_some())));
    }
    before.sort_by(|a, b| a.total_cmp(b));
    now.sort_by(|a, b| a.total_cmp(b));
    println!(
        "{} messages, 16 with a Send time: a walk over every message {:.2} ms, the Outboxes' own {:.3} ms (medians of nine)",
        s.mailbox.messages.len(),
        before[4],
        now[4]
    );
}
