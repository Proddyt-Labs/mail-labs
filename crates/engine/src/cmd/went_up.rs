// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What became of what a run sent up, taken in: the one way of it for a Microsoft account
//! ([`super::graph_mail`]) and an Exchange server account ([`super::ews_mail`]).
//!
//! The parts are taken in in the order they went up: the folders, the messages, what was made here
//! from another mailbox, the drafts, the clear copies looked for, and what was sent. What one
//! service alone does with an answer stays with its own take-in. A JMAP run has changes of its own
//! kind ([`super::jmap_up`]) and shares what became of one message sent ([`one_sent`]).

use mailcraft_model::Id;
use mailcraft_model::sync::{ClearCopies, DraftDone, FolderChangeDone, MessageChangeDone, MessageOutcome, PlaceDone, SendDone, SendOutcome};

use super::graph_mail::{self, Taken};
use super::graph_up::{self, Refusals};
use super::{graph_drafts, graph_place, graph_send};
use crate::Session;

/// The answers of one piece of a run, already held to sizes.
pub(super) struct WentUp<'a> {
    pub(super) changes: &'a [FolderChangeDone],
    pub(super) messages: &'a [MessageChangeDone],
    /// Always empty for an Exchange server account ([`super::ews_up::bounded_up`]).
    pub(super) placed: &'a [PlaceDone],
    pub(super) drafts: &'a [DraftDone],
    pub(super) cleared: &'a [ClearCopies],
    pub(super) sent: &'a [SendDone],
    /// What is said of the folders is kept for the end of the run too, as what else was refused is.
    pub(super) folders_at_end: bool,
}

/// Take in what became of what went up from `account`. What the server refused is added to
/// `errors`, and kept for the status at the end of the run. How many messages were sent.
pub(super) fn take_in(s: &mut Session, account: Id, up: &WentUp, taken: &mut Taken, errors: &mut Vec<String>) -> usize {
    let folders = graph_mail::changes_done(&mut s.mailbox, account, up.changes, s.interface_language, taken);
    if up.folders_at_end {
        s.graph_said.entry(account).or_default().extend(folders.iter().cloned());
    }
    errors.extend(folders);
    // The changes of messages (R3.3): a refusal is said once per kind of change and reason, and
    // the status says it at the end of the run.
    let mut refusals = Refusals::default();
    // (Deletes for good that were carried out are taken in together: there can be many, #3700.)
    let deleted = graph_up::deletes_done(&mut s.mailbox, account, up.messages);
    if deleted > 0 {
        taken.pushed += deleted;
        s.graph_index = Default::default();
    }
    for done in up.messages.iter().filter(|done| !graph_up::delete_is_done(done)) {
        if graph_up::message_done(&mut s.mailbox, account, done, &mut refusals) {
            made_or_put_back(s, &done.outcome, taken);
        }
    }
    // What was made here from another mailbox of the same owner's (#70).
    for done in up.placed {
        if graph_place::place_done(&mut s.mailbox, account, done, &mut refusals) {
            made_or_put_back(s, &done.outcome, taken);
        }
    }
    let mut refused = refusals.lines();
    // The drafts (R3.4.1).
    for done in up.drafts {
        if graph_drafts::draft_done(&mut s.mailbox, account, done, s.interface_language, &mut refused) {
            taken.updated += 1;
            // A draft's server id is new or gone: where each message is, is looked at afresh.
            s.graph_index = Default::default();
        }
    }
    // The clear copies looked for of messages sent or kept Encrypted (#30 part 7, CodeRabbit on #1116).
    for looked in up.cleared {
        let now = s.now();
        if graph_drafts::clear_copies_done(&mut s.mailbox, account, looked, now, s.interface_language, &mut refused) {
            taken.updated += 1;
        }
    }
    // What was sent (R3.4.2).
    let mut sent = 0;
    for done in up.sent {
        let mut notices = Vec::new();
        if one_sent(s, account, done, taken, &mut sent, &mut refused, &mut notices) {
            refused.extend(notices);
        }
    }
    errors.extend(refused.iter().cloned());
    s.graph_said.entry(account).or_default().extend(refused);
    sent
}

/// Count a message changed here by an answer. Its server id is new or gone (a copy's, say, or a
/// moved message's in its new folder): where each message is, is looked at afresh (#566).
fn made_or_put_back(s: &mut Session, outcome: &MessageOutcome, taken: &mut Taken) {
    match outcome {
        MessageOutcome::Done { .. } => taken.pushed += 1,
        _ => taken.updated += 1,
    }
    s.graph_index = Default::default();
}

/// Take in what became of one message sent: gone from the Outbox (and counted in `sent`), or held
/// there with what happened, said in `refused`. A delivery receipt's notice goes in `notices`,
/// for the caller to say: the send went. Whether anything changed here.
pub(super) fn one_sent(
    s: &mut Session,
    account: Id,
    done: &SendDone,
    taken: &mut Taken,
    sent: &mut usize,
    refused: &mut Vec<String>,
    notices: &mut Vec<String>,
) -> bool {
    let sent_at = s.now();
    if !graph_send::send_done_at(&mut s.mailbox, account, done, s.interface_language, refused, notices, Some(sent_at)) {
        return false;
    }
    *sent += usize::from(matches!(done.outcome, SendOutcome::Sent));
    taken.updated += 1;
    s.graph_index = Default::default();
    true
}
