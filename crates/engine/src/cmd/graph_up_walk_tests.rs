// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: [`message_changes`] works out where each folder's mail goes on the server once per
//! folder, not once per message (a walk over the folders and a copy of the folder's server id),
//! and finds the same changes as before. With a bench of a large Exchange account, ignored by
//! `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine message_changes_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build), the walk as it was and the count now
//! taking turns in one run: 212,000 messages in 300 folders, in runs of 50 a folder, nothing
//! waiting to go; 51 to 56 ms before, 29 to 32 ms now (medians of nine, three runs).

use std::time::Instant;

use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{Account, AccountKind, Folder, FolderKind, Mailbox, Message, ServerFolder};

use super::*;

const NOW: Timestamp = 1_797_000_000;

/// The changes of the walk over the account's messages as it was before #2594, in its order:
/// [`destination`] asked of every message.
fn walked_before(s: &Session, account: Id) -> Vec<MessageChange> {
    let mb = &s.mailbox;
    let mut changes = Vec::new();
    let today = s.instant_of(DateTime::at_midnight(s.today()));
    let now = s.now();
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let sent_items = mb.folder_of_kind(account, FolderKind::Sent);
    for m in mb.messages.values().filter(|m| m.account == account && Some(m.folder) != outbox) {
        let Some(server) = m.server.as_ref().filter(|server| !server.gone && !server.id.is_empty()) else { continue };
        if let Some(update) = update_of(m, server, today, now) {
            changes.push(update);
        }
        let filed_by_server = m.sent_here
            && Some(m.folder) == sent_items
            && mb.folder_by_server(account, &server.folder).and_then(|f| mb.folder(f)).is_some_and(|f| f.kind == FolderKind::Drafts);
        let refused = server.refused_move == Some(m.folder);
        if let Some((to, to_folder)) = destination(mb, account, m.folder).filter(|(to, _)| *to != server.folder && !filed_by_server && !refused) {
            changes.push(MessageChange::Move { message: m.id, id: server.id.clone(), to, to_folder });
        }
    }
    changes
}

/// An Exchange account with `folders` folders the server has, its Drafts, Sent Items, Outbox and
/// Archive, a folder made here and not on the server yet, and `messages` messages over them: some
/// moved here since the server said, some marked here, some gone or with no id, one in a folder
/// of the other account; when `changed` is false, every message as the server has it.
fn session(folders: usize, messages: usize, changed: bool) -> (Session, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.add_account(Account { email: "kit@work.example".into(), kind: AccountKind::Exchange, ..Default::default() });
    let other = mb.accounts[0].id;
    let mut ids = Vec::new();
    for kind in [FolderKind::Inbox, FolderKind::Drafts, FolderKind::Sent, FolderKind::Outbox, FolderKind::Archive] {
        let id = mb.folder_of_kind(account, kind).unwrap_or_else(|| {
            let id = mb.alloc_id();
            mb.folders.push(Folder { id, account, name: format!("{kind:?}"), kind, ..Default::default() });
            id
        });
        // The Outbox is the queue here, and the Archive isn't on the server yet.
        let server = (!matches!(kind, FolderKind::Outbox | FolderKind::Archive))
            .then(|| ServerFolder { id: format!("AAMkF{kind:?}{:0>100}", 0), ..Default::default() });
        mb.folder_mut(id).unwrap().server = server;
        ids.push(id);
    }
    for n in 0..folders {
        let id = mb.alloc_id();
        // The last is made here, and goes to the server with the next run.
        let server = (n + 1 < folders).then(|| ServerFolder { id: format!("AAMkF{n:0>110}"), ..Default::default() });
        mb.folders.push(Folder { id, account, name: format!("Folder {n}"), kind: FolderKind::Custom, server, ..Default::default() });
        ids.push(id);
    }
    let server_of = |mb: &Mailbox, f: Id| mb.folder(f).and_then(|f| f.server.as_ref()).map(|s| s.id.clone()).unwrap_or_default();
    for n in 0..messages {
        // (In runs of a folder, as a synchronisation brings them.)
        let folder = ids.get(n / 50 % ids.len()).copied().unwrap_or_default();
        let here = server_of(&mb, folder);
        // Moved here since: the server has it in the folder before.
        let moved = changed && n % 7 == 0;
        let server_folder = if moved { server_of(&mb, ids.get((n + 1) % ids.len()).copied().unwrap_or_default()) } else { here };
        let server = ServerMessage {
            id: if changed && n % 41 == 0 { String::new() } else { format!("AAMkM{n:0>140}") },
            folder: server_folder,
            read: Some(true),
            gone: changed && n % 43 == 0,
            refused_move: (changed && n % 59 == 0).then_some(folder),
            ..Default::default()
        };
        let m = Message {
            account: if changed && n % 97 == 0 { other } else { account },
            folder,
            read: !(changed && n % 5 == 0),
            sent_here: changed && n % 3 == 0,
            server: Some(server),
            subject: format!("Message {n}"),
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    (Session::at(mb, NOW, 0), account)
}

#[test]
fn the_changes_found_are_those_found_before() {
    let (s, account) = session(12, 2_000, true);
    let before = walked_before(&s, account);
    assert!(before.iter().any(|c| matches!(c, MessageChange::Move { .. })), "moves to find");
    assert!(before.iter().any(|c| matches!(c, MessageChange::Update { .. })), "updates to find");
    let (now, count) = message_changes(&s, account, usize::MAX);
    assert_eq!(now, before);
    assert_eq!(count, before.len());
    // Spelled out up to a limit, the count still the whole.
    let (some, count) = message_changes(&s, account, 10);
    assert_eq!((some.as_slice(), count), (&before[..10], before.len()));
}

#[test]
#[ignore]
fn message_changes_bench() {
    let n: usize = std::env::var("MAILCRAFT_CHANGES_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let (s, account) = session(300, n, false);
    let time = |f: &dyn Fn() -> usize| {
        let start = Instant::now();
        assert_eq!(f(), 0, "nothing waits");
        start.elapsed().as_secs_f64() * 1000.0
    };
    // Taking turns, so that both see the same machine: the walk as it was (without the walks
    // after it, for messages moved out and what is queued, which haven't changed) and the count.
    let (mut before, mut now) = (Vec::new(), Vec::new());
    for _ in 0..9 {
        before.push(time(&|| walked_before(&s, account).len()));
        now.push(time(&|| message_changes(&s, account, 0).1));
    }
    for t in [&mut before, &mut now] {
        t.sort_by(|a, b| a.total_cmp(b));
    }
    println!("{n} messages in 300 folders, nothing waiting: the walk before {:.1} ms, the count now {:.1} ms (medians of nine)", before[4], now[4]);
}
