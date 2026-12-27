// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: the count of changes waiting to go walks the messages chunk by chunk and keeps what each
//! chunk held ([`WalkMemo`]): asked again, it looks only into the chunks changed since, and finds
//! what a walk over every message finds, through marks, moves, mail that comes and goes, folders
//! changed, moves out of the account and drafts. With a bench of a large Exchange account,
//! ignored by `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine unpushed_chunks_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build): 212,000 messages of an Exchange account in
//! 300 folders, nothing waiting, the folders counted as the window counts them; the medians of nine.
//!
//! | The count of what waits to go                   | ms    |
//! |-------------------------------------------------|------:|
//! | A walk over every message (as before #2594)     | 62    |
//! | The first time (every chunk walked)             | 27    |
//! | Asked again, nothing changed                    | 0.07  |
//! | After one message changed (one chunk walked)    | 0.24  |
//!
//! (The first time is the walk of #3008, which works out each folder's destination once.)

use std::time::Instant;

use mailcraft_model::sync::{MovingOut, ServerDraft, ServerMessage};
use mailcraft_model::{Account, AccountKind, Folder, FolderKind, Mailbox, Message, ServerFolder};

use super::*;

const NOW: Timestamp = 1_797_000_000;

/// [`message_changes`] as it was before #2594: a walk over every message, each time.
fn changes_before(s: &Session, account: Id, limit: usize) -> (Vec<MessageChange>, usize) {
    let mb = &s.mailbox;
    let (mut changes, mut count) = (Vec::new(), 0usize);
    let mut note = |change: &dyn Fn() -> Option<MessageChange>| {
        if changes.len() < limit {
            let Some(change) = change() else { return };
            changes.push(change);
        }
        count += 1;
    };
    let today = s.instant_of(DateTime::at_midnight(s.today()));
    let now = s.now();
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let sent_items = mb.folder_of_kind(account, FolderKind::Sent);
    for m in mb.messages.values().filter(|m| m.account == account && Some(m.folder) != outbox) {
        let Some(server) = m.server.as_ref().filter(|server| !server.gone && !server.id.is_empty()) else { continue };
        if let Some(update) = update_of(m, server, today, now) {
            note(&|| Some(update.clone()));
        }
        let filed_by_server = m.sent_here
            && Some(m.folder) == sent_items
            && mb.folder_by_server(account, &server.folder).and_then(|f| mb.folder(f)).is_some_and(|f| f.kind == FolderKind::Drafts);
        let refused = server.refused_move == Some(m.folder);
        if let Some((to, to_folder)) = destination(mb, account, m.folder).filter(|(to, _)| *to != server.folder && !filed_by_server && !refused) {
            note(&|| Some(MessageChange::Move { message: m.id, id: server.id.clone(), to: to.clone(), to_folder }));
        }
    }
    for queued in mb.queued.iter().filter(|q| q.account() == account) {
        match queued {
            Queued::CopyMessage { id, to, copy, marker, .. } => {
                let Some(here) = mb.message(*copy) else { continue };
                let (to, to_folder) = match destination(mb, account, here.folder) {
                    Some(dest) => dest,
                    None if here.account == account => (to.clone(), None),
                    None => continue,
                };
                note(&|| Some(MessageChange::Copy { copy: *copy, id: id.clone(), to: to.clone(), to_folder, marker: marker.clone() }));
            }
            Queued::DeleteMessage { id, .. } => note(&|| Some(MessageChange::Delete { id: id.clone() })),
            Queued::DeleteFolder { .. } | Queued::PlaceMessage { .. } => {}
        }
    }
    let current = s.file_is_current();
    for m in mb.messages.values() {
        let Some(out) = m.moving_out.as_ref().filter(|out| out.account == account) else { continue };
        if super::super::graph_place::safe_here(s, m, current, false) {
            note(&|| {
                super::super::graph_place::safe_here(s, m, current, true).then(|| MessageChange::MovedOut { message: m.id, id: out.id.clone() })
            });
        }
    }
    (changes, count)
}

/// An Exchange account with `folders` folders the server has, its Drafts, Sent Items, Outbox and
/// Archive (not on the server yet), a Microsoft account beside it, and `messages` messages of the
/// first in runs of a folder, as the server has them (when `changed`, some marked or moved here
/// since, gone, refused, or of the other account).
fn session(folders: usize, messages: usize, changed: bool) -> (Session, Id, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.add_account(Account { email: "kit@work.example".into(), kind: AccountKind::Exchange, ..Default::default() });
    let other = mb.add_account(Account { email: "kit@cloud.example".into(), kind: AccountKind::Microsoft, ..Default::default() });
    let mut ids = Vec::new();
    for kind in [FolderKind::Inbox, FolderKind::Drafts, FolderKind::Sent, FolderKind::Outbox, FolderKind::Archive] {
        let id = mb.folder_of_kind(account, kind).unwrap_or_else(|| {
            let id = mb.alloc_id();
            mb.folders.push(Folder { id, account, name: format!("{kind:?}"), kind, ..Default::default() });
            id
        });
        let server =
            (!matches!(kind, FolderKind::Outbox | FolderKind::Archive)).then(|| ServerFolder { id: format!("AAMkF{kind:?}"), ..Default::default() });
        mb.folder_mut(id).unwrap().server = server;
        ids.push(id);
    }
    for n in 0..folders {
        let id = mb.alloc_id();
        let server = (n + 1 < folders).then(|| ServerFolder { id: format!("AAMkF{n:0>110}"), ..Default::default() });
        mb.folders.push(Folder { id, account, name: format!("Folder {n}"), kind: FolderKind::Custom, server, ..Default::default() });
        ids.push(id);
    }
    // (The Archive stays empty: it isn't made on the server until mail is put in it.)
    let archive = ids.get(4).copied().unwrap_or_default();
    let filing: Vec<Id> = ids.iter().copied().filter(|f| *f != archive).collect();
    let server_of = |mb: &Mailbox, f: Id| mb.folder(f).and_then(|f| f.server.as_ref()).map(|s| s.id.clone()).unwrap_or_default();
    for n in 0..messages {
        let folder = filing.get(n / 50 % filing.len()).copied().unwrap_or_default();
        let moved = changed && n % 7 == 0;
        let server_folder = server_of(&mb, if moved { filing.get((n / 50 + 1) % filing.len()).copied().unwrap_or_default() } else { folder });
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
    (Session::at(mb, NOW, 0), account, archive)
}

/// The counts and the changes spelled out are those of a walk over every message: before the
/// folders are counted after the change, and once they are (as the window counts them).
fn same_as_a_walk(s: &mut Session, account: Id, step: &str) {
    for counted in [false, true] {
        if counted {
            let _ = s.folder_counts();
        }
        for limit in [0, 1, 7, 50, usize::MAX] {
            assert_eq!(message_changes(s, account, limit), changes_before(s, account, limit), "{step} ({counted}): {limit} at most");
        }
        let drafts = crate::cmd::graph_drafts::pending(&s.mailbox, account);
        assert_eq!(counts(s, account), (changes_before(s, account, 0).1, drafts), "{step} ({counted}): the counts");
    }
}

#[test]
fn the_count_follows_each_change_as_a_walk_over_every_message_would() {
    let (mut s, account, archive) = session(12, 6_000, true);
    same_as_a_walk(&mut s, account, "at first");
    same_as_a_walk(&mut s, account, "asked again, nothing changed");
    // A mark made here, in one chunk.
    let id = s.mailbox.messages.values().filter(|m| m.account == account && m.read).nth(1_000).map(|m| m.id).unwrap();
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap()).read = false;
    same_as_a_walk(&mut s, account, "a mark");
    // A message moved into the Archive, which the server is to make now that it holds mail.
    let id = s.mailbox.messages.values().filter(|m| m.account == account).nth(2_000).map(|m| m.id).unwrap();
    std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap()).folder = archive;
    same_as_a_walk(&mut s, account, "into the Archive");
    // A folder the server gave another id (or one that came from its listing).
    let folder = s.mailbox.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Custom).map(|f| f.id).unwrap();
    s.mailbox.folder_mut(folder).unwrap().server = Some(ServerFolder { id: "AAMkFrenamed".into(), ..Default::default() });
    same_as_a_walk(&mut s, account, "a folder's server id");
    // Sent Items below another folder: it is no longer the one a draft sent here is filed in.
    let (sent, drafts) =
        (s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap(), s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap());
    let in_drafts = s.mailbox.folder(drafts).and_then(|f| f.server.as_ref()).map(|f| f.id.clone()).unwrap();
    let server = ServerMessage { id: "AAMkSent".into(), folder: in_drafts, read: Some(true), ..Default::default() };
    let id = s.mailbox.add_message(Message { folder: sent, read: true, sent_here: true, server: Some(server), ..Default::default() }).unwrap();
    let moves =
        |s: &Session| changes_before(s, account, usize::MAX).0.iter().any(|c| matches!(c, MessageChange::Move { message, .. } if *message == id));
    same_as_a_walk(&mut s, account, "sent here");
    assert!(!moves(&s), "the server files it");
    s.mailbox.folder_mut(sent).unwrap().parent = Some(folder);
    assert!(moves(&s), "nobody files it now");
    same_as_a_walk(&mut s, account, "Sent Items below another folder");
    s.mailbox.folder_mut(sent).unwrap().parent = None;
    // Mail that came, mail that went.
    let template = s.mailbox.messages.values().find(|m| m.account == account).map(|m| (**m).clone()).unwrap();
    for n in 0..30 {
        let mut m = template.clone();
        m.id = 0;
        m.read = n % 2 == 0;
        s.mailbox.add_message(m).unwrap();
    }
    let gone: Vec<Id> = s.mailbox.messages.values().filter(|m| m.account == account).skip(3_000).take(40).map(|m| m.id).collect();
    for id in gone {
        s.mailbox.messages.remove(&id);
    }
    same_as_a_walk(&mut s, account, "mail that came and went");
    // A message moving out of the account into the other one, and a draft waiting to go.
    let other = s.mailbox.accounts.iter().find(|a| a.kind == AccountKind::Microsoft).map(|a| a.id).unwrap();
    let inbox = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    let server = ServerMessage { id: "AAMkThere".into(), folder: "inbox".into(), read: Some(true), ..Default::default() };
    let moving_out = Some(MovingOut { account, id: "AAMkOut".into(), ..Default::default() });
    // (And one of the other account's with a mark of its own to send: not this account's to count.)
    let theirs = Message { folder: inbox, read: false, server: Some(server.clone()), ..Default::default() };
    s.mailbox.add_message(theirs).unwrap();
    s.mailbox.add_message(Message { account: other, folder: inbox, read: true, server: Some(server), moving_out, ..Default::default() }).unwrap();
    assert!(changes_before(&s, account, usize::MAX).0.iter().any(|c| matches!(c, MessageChange::MovedOut { .. })), "a move out to find");
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    let id = s.mailbox.messages.values().filter(|m| m.account == account).nth(4_000).map(|m| m.id).unwrap();
    let m = std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap());
    (m.folder, m.draft, m.server_draft) = (drafts, true, Some(ServerDraft { pending: true, ..Default::default() }));
    same_as_a_walk(&mut s, account, "a move out and a draft");
    assert_eq!(counts(&s, account).1, 1, "the draft is counted");
    // Another mailbox altogether.
    let (other, _, _) = session(12, 6_000, true);
    s.mailbox = other.mailbox;
    same_as_a_walk(&mut s, account, "another mailbox");
}

#[test]
#[ignore]
fn unpushed_chunks_bench() {
    let n: usize = std::env::var("MAILCRAFT_CHANGES_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let (mut s, account, _) = session(300, n, false);
    let ms = |f: &mut dyn FnMut()| {
        let start = Instant::now();
        f();
        start.elapsed().as_secs_f64() * 1000.0
    };
    let mut walk = Vec::new();
    let mut first = Vec::new();
    let mut again = Vec::new();
    let mut one = Vec::new();
    for i in 0..9 {
        walk.push(ms(&mut || assert_eq!(changes_before(&s, account, 0).1, 0)));
        // As if another mailbox: every chunk walked.
        s.walk_memo = Default::default();
        let _ = s.folder_counts();
        first.push(ms(&mut || assert_eq!(counts(&s, account), (0, 0))));
        again.push(ms(&mut || assert_eq!(counts(&s, account), (0, 0))));
        // One message marked read on the server and here alike: its chunk changed, nothing waits.
        let id = s.mailbox.messages.values().nth(i * 1_000).map(|m| m.id).unwrap();
        std::sync::Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap()).subject.push('.');
        // (The window counts the folders again after every change, before it asks.)
        s.mailbox_changed();
        let _ = s.folder_counts();
        one.push(ms(&mut || assert_eq!(counts(&s, account), (0, 0))));
    }
    for t in [&mut walk, &mut first, &mut again, &mut one] {
        t.sort_by(|a, b| a.total_cmp(b));
    }
    println!(
        "{n} messages in 300 folders, nothing waiting: a walk over every message {:.1} ms; the count the first time {:.1} ms, asked again {:.2} ms, after one message changed {:.2} ms (medians of nine)",
        walk[4], first[4], again[4], one[4]
    );
}
