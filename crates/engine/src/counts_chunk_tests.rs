// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: counts carried through the chunks of the mailbox that changed since they were counted
//! (mail taken in outside a command) are what counting every message gives, through messages
//! marked, moved, arriving and going, commands between, and more changes than are carried. With a
//! bench, ignored by `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine counts_chunk_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-19 (32 threads, release build): 212,000 messages in 300 folders, counted
//! afresh 45.5 ms; carried through one message changed outside a command 0.084 ms (medians of
//! nine).

use std::sync::Arc;
use std::time::Instant;

use mailcraft_model::{Folder, FolderKind, Mailbox, Message};
use serde_json::json;

use crate::Session;
use crate::counts::FolderCounts;

const NOW: i64 = 1_791_993_600;

/// `n` messages of the local account over `folders` folders, every third unread.
fn mailbox(n: usize, folders: usize) -> (Mailbox, Vec<u64>) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.accounts.first().map(|a| a.id).unwrap_or_default();
    let mut ids = Vec::new();
    for f in 0..folders {
        let id = mb.alloc_id();
        mb.folders.push(Folder { id, account, name: format!("Folder {f}"), kind: FolderKind::Custom, ..Default::default() });
        ids.push(id);
    }
    for i in 0..n {
        let folder = ids[i * folders / n.max(1)];
        mb.add_message(Message { account, folder, read: i % 3 != 0, subject: format!("Message {i}"), ..Default::default() }).unwrap();
    }
    (mb, ids)
}

/// The session's counts, now, are what counting every message gives.
fn as_counted(s: &mut Session, step: &str) {
    let counts = s.folder_counts();
    assert_eq!(*counts, FolderCounts::of(&s.mailbox), "{step}");
}

#[test]
fn counts_carried_through_the_chunks_that_changed_are_those_counted_afresh() {
    let (mb, folders) = mailbox(6_000, 7);
    let mut s = Session::at(mb, NOW, 0);
    as_counted(&mut s, "at first");
    let ids: Vec<u64> = s.mailbox.messages.values().map(|m| m.id).collect();
    // Outside a command, as a run takes mail in: marks, a move, a body that came.
    for (n, id) in ids.iter().step_by(97).enumerate() {
        let m = s.mailbox.message_mut(*id).unwrap();
        match n % 3 {
            0 => m.read = !m.read,
            1 => m.folder = folders[(n + 1) % folders.len()],
            _ => m.body.text = "Arrived whole.".into(),
        }
    }
    s.mailbox_changed();
    as_counted(&mut s, "marks and moves outside a command");
    // Mail that came and went.
    let account = s.mailbox.accounts.first().map(|a| a.id).unwrap();
    for i in 0..40 {
        s.mailbox.add_message(Message { account, folder: folders[i % folders.len()], subject: format!("New {i}"), ..Default::default() }).unwrap();
    }
    for id in ids.iter().skip(2_000).take(50) {
        s.mailbox.messages.remove(id);
    }
    s.mailbox_changed();
    as_counted(&mut s, "mail that came and went");
    // A command between (counts carried through its change in place), then a change outside one.
    s.run("mail.markRead", &json!({"id": ids[10]})).unwrap();
    as_counted(&mut s, "a command");
    s.mailbox.message_mut(ids[11]).unwrap().read = false;
    s.mailbox_changed();
    as_counted(&mut s, "after a command, outside one");
    // More than are carried (a large synchronisation): counted afresh.
    for id in ids.iter().take(3_000) {
        if let Ok(m) = s.mailbox.message_mut(*id) {
            m.read = true;
        }
    }
    s.mailbox_changed();
    as_counted(&mut s, "a large change");
    // Another mailbox altogether.
    s.mailbox = mailbox(500, 3).0;
    s.mailbox_changed();
    as_counted(&mut s, "another mailbox");
}

#[test]
fn counts_unchanged_are_the_same_counts() {
    let (mb, _) = mailbox(3_000, 4);
    let mut s = Session::at(mb, NOW, 0);
    let first = s.folder_counts();
    // A change that the counts don't count (a body arriving): counts like them, no walk needed.
    let id = s.mailbox.messages.values().nth(5).map(|m| m.id).unwrap();
    s.mailbox.message_mut(id).unwrap().body.text = "Arrived whole.".into();
    s.mailbox_changed();
    assert_eq!(*s.folder_counts(), *first);
    assert!(Arc::ptr_eq(&s.folder_counts(), &s.folder_counts()));
}

#[test]
#[ignore]
fn counts_chunk_bench() {
    let n: usize = std::env::var("MAILCRAFT_COUNTS_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let (mb, _) = mailbox(n, 300);
    let mut s = Session::at(mb, NOW, 0);
    let ids: Vec<u64> = s.mailbox.messages.values().map(|m| m.id).collect();
    assert!(!ids.is_empty(), "MAILCRAFT_COUNTS_BENCH_MESSAGES gives no messages");
    let (mut afresh, mut carried) = (Vec::new(), Vec::new());
    for i in 0..9 {
        let start = Instant::now();
        let _ = FolderCounts::of(&s.mailbox);
        afresh.push(start.elapsed().as_secs_f64() * 1000.0);
        let _ = s.folder_counts();
        // A message marked read by a run, outside a command.
        let m = s.mailbox.message_mut(ids[i * ids.len() / 9]).unwrap();
        m.read = !m.read;
        s.mailbox_changed();
        let start = Instant::now();
        let _ = s.folder_counts();
        carried.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    afresh.sort_by(|a, b| a.total_cmp(b));
    carried.sort_by(|a, b| a.total_cmp(b));
    println!(
        "{n} messages in 300 folders: counted afresh {:.1} ms; carried through one message changed {:.3} ms (medians of nine)",
        afresh[4], carried[4]
    );
}

/// A sync that sent mail moves it from the Outbox to Sent Items and lets go of the Undo steps
/// before it says the mailbox changed (#3025 review): the move, which leaves as many messages, is
/// counted once it says so.
#[test]
fn a_move_before_the_steps_are_let_go_of_is_counted() {
    let (mb, folders) = mailbox(3_000, 4);
    let mut s = Session::at(mb, NOW, 0);
    as_counted(&mut s, "at first");
    let id = s.mailbox.messages.values().nth(10).map(|m| m.id).unwrap();
    let m = s.mailbox.message_mut(id).unwrap();
    assert_ne!(m.folder, folders[3]);
    m.folder = folders[3];
    m.read = !m.read;
    s.forget_history();
    s.mailbox_changed();
    as_counted(&mut s, "moved, the steps let go of, then told");
}
