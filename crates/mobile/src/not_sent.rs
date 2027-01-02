// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What no server has of the owner's, counted for the question before the data on the phone is
//! removed ([`crate::Core::not_sent`]). A message, event, to-do or contact that no server is known to
//! have is in one count, and so is a change of one that its server wasn't told of or wouldn't take.
//! What a server has as it is here is in none. (Nor are the marks no server is ever told of: a
//! pinned message, a Return time.)

use std::collections::HashSet;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::account;
use mailcraft_engine::cmd::contacts_remote::home;
use mailcraft_engine::cmd::graph_drafts::kept_from_server;
use mailcraft_engine::sync_driver::round::server_accounts;
use mailcraft_model::contact_sync::local_only;
use mailcraft_model::{AccountKind, Contact, FolderKind, Id, Mailbox, Message, Origin, Pending, Task};

use crate::text::count_of;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct NotSent {
    /// The messages in the Outbox, held ones and those with a Send time too.
    pub messages: u32,
    /// The changes to mail, calendars, to-dos and contacts that their servers haven't been told, or
    /// wouldn't take.
    pub changes: u32,
    /// What is kept on this phone alone, and waits for no server: mail, events, to-dos and contacts
    /// that are no server's (an imported calendar's, say), notes and journal entries.
    pub only_here: u32,
}

pub(crate) fn not_sent(s: &Session) -> NotSent {
    let mb = &s.mailbox;
    let outboxes: HashSet<Id> = mb.folders.iter().filter(|f| f.kind == FolderKind::Outbox).map(|f| f.id).collect();
    let messages = mb.messages.values().filter(|m| outboxes.contains(&m.folder)).count();
    let servers = server_accounts(s);
    let mail: usize = servers.iter().map(|id| account::unpushed(s, *id)).sum();
    let (mail_only_here, mail_refused) = mail_kept_back(s, &servers, &outboxes);
    let changes = mail + mail_refused + mb.event_changes.len() + mb.contact_changes.len() + contacts_refused(mb) + tasks_changed(mb);
    let only_here = mail_only_here + events_only_here(mb) + tasks_only_here(mb) + contacts_only_here(mb);
    NotSent { messages: count_of(messages), changes: count_of(changes), only_here: count_of(only_here + mb.notes.len() + mb.journal.len()) }
}

/// The mail outside the Outbox that no server is known to have, and the changes of the rest that
/// its server isn't told of (it wouldn't take them, say). None that [`account::unpushed`] counts.
fn mail_kept_back(s: &Session, servers: &[Id], outboxes: &HashSet<Id>) -> (usize, usize) {
    let mb = &s.mailbox;
    let mut elsewhere: HashSet<Id> = servers.iter().flat_map(|id| account::messages_to_place(s, *id)).collect();
    // On its way out of an account: that one's server has it until it is safe where it goes.
    elsewhere.extend(mb.pending.iter().filter_map(|p| match p {
        Pending::Move { account, message, uid, .. } if *uid != 0 && servers.contains(account) => Some(*message),
        _ => None,
    }));
    let moving = |m: &Message| m.moving_out.as_ref().is_some_and(|out| servers.contains(&out.account) && !out.id.is_empty());
    let (mut only_here, mut changes) = (0, 0);
    for m in mb.messages.values().filter(|m| !outboxes.contains(&m.folder) && !elsewhere.contains(&m.id) && !moving(m)) {
        if !servers.contains(&m.account) || !its_server_has(mb, m) {
            only_here += 1;
        } else {
            let move_refused = m.server.as_ref().is_some_and(|server| server.refused_move == Some(m.folder));
            changes += usize::from(move_refused) + usize::from(kept_from_server(s, m));
        }
    }
    (only_here, changes)
}

/// Whether the server of `m`'s account is known to have it, under an id or still to list it.
fn its_server_has(mb: &Mailbox, m: &Message) -> bool {
    if mb.account(m.account).is_some_and(|a| a.kind == AccountKind::Imap) {
        return m.uid != 0 || (m.synced.is_some() && !m.vanished && !mb.sent_copy_given_up(m));
    }
    // (One gone from its folder there is somewhere else, or goes from here too; but for one put
    // back after a move, which is kept here then, #451.)
    let listed = m.server.as_ref().is_some_and(|server| !server.id.is_empty() && !(server.gone && m.returned > 0));
    listed || m.sent_here || m.kept_as_sent_by(m.account)
}

fn on_no_server(origin: &Origin) -> bool {
    origin.is_local() || origin.id.is_empty()
}

/// (A copy of a calendar on the web is read again from there.)
fn events_only_here(mb: &Mailbox) -> usize {
    let waiting: HashSet<Id> = mb.event_changes.iter().map(|c| c.event).collect();
    let copied: HashSet<Id> = mb.calendars.iter().filter(|c| c.is_subscribed()).map(|c| c.id).collect();
    mb.events.values().filter(|e| on_no_server(&e.origin) && !waiting.contains(&e.id) && !copied.contains(&e.calendar)).count()
}

fn contacts_only_here(mb: &Mailbox) -> usize {
    let waiting: HashSet<Id> = mb.contact_changes.iter().map(|c| c.contact).collect();
    mb.contacts.values().filter(|c| (home(mb, c.folder).is_none() || on_no_server(&c.origin)) && !waiting.contains(&c.id)).count()
}

/// A server's contacts with an entry their server had no place for, or wouldn't take.
fn contacts_refused(mb: &Mailbox) -> usize {
    let waiting: HashSet<Id> = mb.contact_changes.iter().map(|c| c.contact).collect();
    let there = |c: &Contact| home(mb, c.folder).is_some() && !on_no_server(&c.origin);
    mb.contacts.values().filter(|c| there(c) && !waiting.contains(&c.id) && !local_only(mb, c).is_empty()).count()
}

/// Waiting to be made on its account's server.
fn to_be_made(t: &Task) -> bool {
    !t.origin.is_local() && t.origin.id.is_empty() && !t.local_only
}

fn tasks_changed(mb: &Mailbox) -> usize {
    let changed = |t: &Task| to_be_made(t) || (!on_no_server(&t.origin) && t.patch().is_some());
    mb.task_gone.len() + mb.tasks.values().filter(|t| changed(t)).count()
}

fn tasks_only_here(mb: &Mailbox) -> usize {
    mb.tasks.values().filter(|t| on_no_server(&t.origin) && !to_be_made(t)).count()
}
