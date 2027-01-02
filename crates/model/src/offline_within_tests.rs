// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: [`OfflineWindow::within`] looks a message's folder up once, by its id, and answers the
//! date test first; it says what it said when it looked the folder up by its server id, of every
//! message, whatever the folders are.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::sync::ServerMessage;
use crate::{Account, AccountKind, Folder, ServerFolder};

const NOW: Timestamp = 1_792_000_000; // 2026-10-15
const DAY: Timestamp = 86_400;

/// [`OfflineWindow::within`] as it was before #2594: the folders by account and server id.
fn within_before(mb: &Mailbox, now: Timestamp, m: &Message) -> bool {
    let since: HashMap<Id, Timestamp> =
        mb.accounts.iter().filter(|a| a.kind.keeps_offline_window()).filter_map(|a| mb.keep_offline_of(a.id).since(now).map(|t| (a.id, t))).collect();
    let imap: HashSet<Id> = mb.accounts.iter().filter(|a| a.kind == AccountKind::Imap && since.contains_key(&a.id)).map(|a| a.id).collect();
    let on_server = |f: &Folder| if imap.contains(&f.account) { !f.remote.is_empty() && !f.unlisted } else { f.server.is_some() };
    let always: HashSet<Id> =
        mb.folders.iter().filter(|f| matches!(f.kind, FolderKind::Drafts | FolderKind::Outbox) || !on_server(f)).map(|f| f.id).collect();
    let mut by_server: HashMap<Id, HashMap<String, Id>> = HashMap::new();
    for f in &mb.folders {
        if let Some(s) = &f.server {
            by_server.entry(f.account).or_default().insert(s.id.clone(), f.id);
        }
    }
    let moving = if since.is_empty() { HashSet::new() } else { mb.moving_out_of_servers() };
    let recent = |since: Timestamp| {
        let received = if m.received != 0 { m.received } else { m.date };
        received == 0 || received >= since
    };
    let Some(since) = since.get(&m.account) else { return true };
    if always.contains(&m.folder) || m.draft || !m.held.is_empty() || m.incomplete || m.moving_out.is_some() || m.server_draft.is_some() {
        return true;
    }
    if m.not_downloaded > 0 || m.refetch || m.returned > 0 || moving.contains(&m.id) {
        return true;
    }
    if imap.contains(&m.account) {
        return m.uid == 0 || recent(*since);
    }
    let Some(server) = m.server.as_ref().filter(|s| !s.gone && !s.id.is_empty()) else { return true };
    if by_server.get(&m.account).and_then(|f| f.get(server.folder.as_str())) != Some(&m.folder) {
        return true;
    }
    recent(*since)
}

/// A Microsoft, an Exchange and an IMAP account keeping 12 months, each with folders the server
/// has (two of them with the same server id, as a server never says but a file may hold), one it
/// hasn't, a Drafts and an Outbox; and messages of every age in each, some filed where the
/// server doesn't have them, some in another account's folder.
fn mailbox() -> Mailbox {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let mut folders = Vec::new();
    for (n, kind) in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Imap].into_iter().enumerate() {
        let account = mb.add_account(Account { email: format!("a{n}@example.org"), kind, keep_offline: KeepOffline::Months12, ..Default::default() });
        for (k, fkind) in [FolderKind::Inbox, FolderKind::Custom, FolderKind::Custom, FolderKind::Custom, FolderKind::Drafts, FolderKind::Outbox]
            .into_iter()
            .enumerate()
        {
            let id = mb.alloc_id();
            // The second and third share a server id; the fourth isn't on the server.
            let server = (k != 3).then(|| ServerFolder { id: format!("S{n}{}", if k == 2 { 1 } else { k }), ..Default::default() });
            let remote = if k == 3 { String::new() } else { format!("Folder{k}") };
            mb.folders.push(Folder { id, account, name: format!("F{n}{k}"), kind: fkind, server, remote, ..Default::default() });
            folders.push((account, id, n, k));
        }
    }
    for i in 0..900usize {
        let Some(&(account, folder, n, k)) = folders.get(i % folders.len()) else { continue };
        // Now and then the message's own account is another's than its folder's.
        let account = if i % 37 == 0 { folders.get((i + 7) % folders.len()).map_or(account, |f| f.0) } else { account };
        let server_folder = if i % 11 == 0 { format!("S{n}0") } else { format!("S{n}{}", if k == 2 { 1 } else { k }) };
        let received = if i % 13 == 0 { 0 } else { NOW - (i as i64 * 3 % 800) * DAY };
        let server = ServerMessage {
            id: if i % 41 == 0 { String::new() } else { format!("M{i}") },
            folder: server_folder,
            gone: i % 43 == 0,
            ..Default::default()
        };
        let m = Message {
            account,
            folder,
            received,
            date: if i % 17 == 0 { NOW - 30 * DAY } else { 0 },
            server: (i % 19 != 0).then_some(server),
            uid: if i % 3 == 0 { 0 } else { i as u32 },
            draft: i % 29 == 0,
            refetch: i % 31 == 0,
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    mb
}

#[test]
fn a_message_is_within_as_it_was_before_the_folder_was_looked_up_by_id() {
    let mb = mailbox();
    let window = OfflineWindow::of(&mb, NOW);
    let (mut inside, mut outside) = (0, 0);
    for m in mb.messages.values() {
        let now = window.within(m);
        assert_eq!(now, within_before(&mb, NOW, m), "message {} in folder {}", m.id, m.folder);
        if now {
            inside += 1;
        } else {
            outside += 1;
        }
    }
    assert!(inside > 100 && outside > 100, "{inside} within, {outside} outside");
}
