// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: the background fetch chooses its next batch with cheap tests per message (the Outboxes
//! found once, the ids passed over asked without a copy, the window's date test first) and
//! chooses exactly what it chose before, whatever the messages are.

use std::collections::HashSet;

use mailcraft_model::sync::{ServerDraft, ServerMessage};
use mailcraft_model::{AccountKind, Folder, FolderKind, KeepOffline, Mailbox, Message, ServerFolder};

use super::*;

const DAY: i64 = 86_400;
const NOW: i64 = 1_797_000_000;

/// The queue as it was chosen before #2594: every test asked of every message, in this order.
fn chosen_before(mb: &Mailbox, account: Id, most: usize, now: Timestamp, passed_over: &HashSet<(Id, String)>) -> Vec<String> {
    let skip = |id: &str| passed_over.contains(&(account, id.to_string()));
    let mut out: Vec<String> = mb
        .messages
        .values()
        .filter(|m| (still_to_fetch(mb, m) || wants_from_source(m)) && !m.incomplete)
        .filter_map(|m| m.moving_out.as_ref().filter(|out| out.account == account && !skip(&out.id)).map(|out| out.id.clone()))
        .take(most)
        .collect();
    let most = most.saturating_sub(out.len());
    let limit = keeps_whole(mb, account);
    let window = OfflineWindow::of(mb, now);
    let mut waiting: Vec<(i64, &str)> = mb
        .messages
        .values()
        .filter(|m| m.account == account && still_to_fetch(mb, m) && window.within(m))
        .filter_map(|m| {
            m.server.as_ref().filter(|s| !s.gone && limit.is_none_or(|limit| s.size <= limit) && !skip(&s.id)).map(|s| (m.received, s.id.as_str()))
        })
        .collect();
    let most = most.min(waiting.len());
    if most > 0 {
        if most < waiting.len() {
            waiting.select_nth_unstable_by(most - 1, |a, b| b.0.cmp(&a.0));
            waiting.truncate(most);
        }
        waiting.sort_by_key(|w| std::cmp::Reverse(w.0));
        out.extend(waiting.into_iter().map(|(_, id)| id.to_string()));
    }
    out
}

/// Two Exchange accounts, each with an Inbox, an Outbox, a folder of its own and a folder not on
/// the server, and messages in every state that matters to the queue: whole or headers only, in
/// an Outbox, with a draft's change waiting to go up, gone from the server, larger than the
/// account fetches, in a folder other than the one the server has it in, inside and outside the
/// mail to keep offline, with no received date, from the other account.
fn mailbox(keep: KeepOffline) -> (Mailbox, Id, Vec<String>) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let first = mb.accounts[0].id;
    let mut second_account = mb.accounts[0].clone();
    second_account.id = mb.alloc_id();
    second_account.email = "kit@mail.example".into();
    mb.accounts.push(second_account);
    let mut folders = Vec::new();
    for a in 0..2 {
        let account = mb.accounts[a].id;
        mb.accounts[a].kind = AccountKind::Exchange;
        mb.accounts[a].keep_offline = keep;
        for (n, kind) in [FolderKind::Inbox, FolderKind::Outbox, FolderKind::Custom, FolderKind::Custom].into_iter().enumerate() {
            let id = mb.alloc_id();
            // The last folder isn't on the server: what is in it is always kept in full.
            let server = (n < 3).then(|| ServerFolder { id: format!("F{a}{n}"), ..Default::default() });
            mb.folders.push(Folder { id, account, name: format!("Folder {a}{n}"), kind, server, ..Default::default() });
            folders.push((account, id, format!("F{a}{n}")));
        }
    }
    let mut passed = Vec::new();
    for n in 0..600usize {
        let Some((account, folder, server_folder)) = folders.get(n % folders.len()).cloned() else { continue };
        // Every few messages the server has it in another folder than here.
        let server_folder = if n % 11 == 0 { "F02".to_string() } else { server_folder };
        let received = if n % 13 == 0 { 0 } else { NOW - (n as i64 * 7 % 900) * DAY };
        let id = format!("AAMk{n:0>6}");
        if n % 17 == 0 {
            passed.push(id.clone());
        }
        let server =
            ServerMessage { id, folder: server_folder, size: if n % 19 == 0 { 30 << 20 } else { 20_000 }, gone: n % 23 == 0, ..Default::default() };
        let server_draft = (n % 29 == 0).then(|| ServerDraft { pending: n % 58 == 0, ..Default::default() });
        let m = Message {
            folder,
            account,
            unfetched: n % 5 != 0,
            received,
            server: Some(server),
            server_draft,
            draft: n % 31 == 0,
            subject: format!("Message {n}"),
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    (mb, first, passed)
}

#[test]
fn the_next_batch_is_what_it_was_before_the_tests_were_made_cheap() {
    for keep in [KeepOffline::All, KeepOffline::Months12, KeepOffline::Month1] {
        let (mb, first, passed) = mailbox(keep);
        for account in mb.accounts.iter().map(|a| a.id) {
            let none = HashSet::new();
            let some: HashSet<(Id, String)> = passed.iter().map(|id| (first, id.clone())).collect();
            for passed_over in [&none, &some] {
                for most in [1, 7, 25, 100, 10_000] {
                    let now = fetch_queue_passing_over(&mb, account, most, NOW, passed_over, None);
                    assert_eq!(now, chosen_before(&mb, account, most, NOW, passed_over), "{keep:?}, account {account}, {most} at most");
                    assert!(now.len() <= most);
                }
            }
            assert!(!fetch_queue(&mb, account, 10_000, NOW).is_empty(), "{keep:?}: something to fetch, so the test tells");
        }
    }
}

/// [`waits_to_be_fetched`] says what [`still_to_fetch`] says of every message.
#[test]
fn a_message_waits_to_be_fetched_as_still_to_fetch_says() {
    let (mb, _, _) = mailbox(KeepOffline::All);
    let outboxes: Vec<Id> = mb.folders.iter().filter(|f| f.kind == FolderKind::Outbox).map(|f| f.id).collect();
    assert!(outboxes.len() >= 2, "{outboxes:?}");
    let mut both = (0, 0);
    for m in mb.messages.values() {
        let waits = waits_to_be_fetched(m, &outboxes);
        assert_eq!(waits, still_to_fetch(&mb, m), "message {}", m.subject);
        if waits {
            both.0 += 1;
        } else {
            both.1 += 1;
        }
    }
    assert!(both.0 > 0 && both.1 > 0, "{both:?}");
}
