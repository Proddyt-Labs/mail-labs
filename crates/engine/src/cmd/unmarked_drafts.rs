// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts an IMAP server doesn't mark `\Draft` (#3246). Some leave the flag out of what they say
//! (seen with Gmail), as other mail programs do of what they put there: what lies in the account's
//! Drafts is then a draft all the same, unless it is mail that came from somebody else and was
//! filed there. A draft can be opened to be written on; nothing is changed or sent by itself.
//!
//! The folder is the one the account uses as its Drafts, however it was found (the server's
//! `\Drafts`, or its name), never one under it. In any other, the server's flag alone says it.

use mailcraft_model::{AccountKind, FolderKind, Id, Mailbox, Message};

/// The Drafts of `account`, when that is an IMAP account.
pub(super) fn folder(mb: &Mailbox, account: Id) -> Option<Id> {
    mb.account(account).filter(|a| a.kind == AccountKind::Imap)?;
    mb.folder_of_kind(account, FolderKind::Drafts)
}

/// Whether `m`, in [`folder`], is a draft whatever its server's flags say.
///
/// Not one that came by mail, unless the owner wrote it: saved as a draft, what somebody else
/// wrote would be written over here, and sent, taken off the server. Nor one that couldn't be
/// written on and can be read as the message it is: one of which only a part is here, or that is
/// Digitally signed or Encrypted (which it may be without the bytes it came as: those are kept
/// while there is room for them).
pub(super) fn is_draft(mb: &Mailbox, m: &Message) -> bool {
    !m.only_a_part_here() && m.original.is_none() && !m.looks_protected() && (!came_by_mail(m) || mb.is_owners(&m.from.email))
}

/// Whether a server took `m` in from outside, by its `Received` lines (RFC 5322, 3.6.7), of which
/// the topmost stay on the message ([`Message::hops_kept`]). Of mail read before they did, one
/// whose other lines are kept out of memory counts as having come: they aren't read for this.
fn came_by_mail(m: &Message) -> bool {
    let hop = |name: &str| name.eq_ignore_ascii_case("Received");
    m.keeps_a_hop() || (!m.hops_kept && (m.header_block.kept.is_some() || m.header_block.lines().iter().any(|line| hop(&line.name))))
}

/// At the end of a run, and when messages were fetched whole: the messages in the Drafts of
/// `account` that are here already and were taken for received mail are drafts from now on. The
/// run may have passed their folder over, so this doesn't wait for the server to list them.
/// Returns how many.
pub(super) fn settle(mb: &mut Mailbox, account: Id) -> usize {
    let Some(drafts) = folder(mb, account) else { return 0 };
    let unmarked: Vec<Id> = mb.messages_in(drafts).filter(|m| !m.draft && m.uid != 0 && is_draft(mb, m)).map(|m| m.id).collect();
    for id in &unmarked {
        if let Ok(m) = mb.message_mut(*id) {
            m.draft = true;
            // (Not a change made here: nothing of it goes up.)
            if let Some(synced) = m.synced.as_mut() {
                synced.draft = true;
            }
        }
    }
    unmarked.len()
}
