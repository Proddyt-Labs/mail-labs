// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! New mail in an Inbox of the owner's own accounts (R7.1, Desktop Alerts): what a Send/Receive
//! brought that is worth telling the owner of while they are elsewhere.
//!
//! The window marks the mailbox before a run ([`mark`]) and asks, once the run is over, what
//! arrived since ([`arrivals`], or [`arrivals_holding`], which leaves out new mail whose rules
//! still wait to run: [`released`] says when it is told of, #2144). Only a message that is in an
//! Inbox of one of the owner's own accounts when the run is over (held mail: when it is
//! released), unread, and was not in the mailbox before counts. So these never do:
//!
//! - an account's first download (its Inbox had never been read from its server when the run
//!   began: no UID seen and not found empty, or for a Microsoft account no round of the folder ever ended; a run that
//!   stopped partway through a later round does not make it one again, #609);
//! - mail a rule moved out of the Inbox as it arrived, and mail in Junk E-mail or any other
//!   folder;
//! - the mail of a shared mailbox, of a local account, and of an account a newer MailCraft
//!   added, which no run here keeps in step (nothing arrives in either by itself);
//! - an Inbox the server numbered anew during the run (UIDVALIDITY changed), whose mail all comes
//!   down again;
//! - mail already read (on another device, or by a rule);
//! - for a Gmail account whose owner asked for alerts for Primary alone (#911), mail Gmail put in
//!   another of its categories.
//!
//! But a message a rule that shows a desktop alert acted on as it arrived counts in whichever
//! folder of its account the rule put it (not once moved out of the account), read or not
//! ([`Arrival::rule`]; `Message::rule_alert`), as long as its account's Inbox had been read from
//! its server before: an account's first download tells of nothing.
//! So does one such a rule acted on only once it was fetched whole, after the run that brought it
//! (#566): the fetch names it, and [`alerted`] says who it is from.
//!
//! Nothing here shows anything: it only says which messages, and who they are from. The text is
//! the message's own, hostile, and the window cleans it before it goes anywhere.

use mailcraft_model::{FolderKind, Id, Mailbox};

/// The mailbox as a run found it ([`mark`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InboxMark {
    /// The highest message id there was: a message with a higher one was added since (ids are
    /// handed out in increasing order and never again).
    last_id: Id,
    /// The Inboxes of the owner's own accounts that had been read from their server, each with
    /// the UIDVALIDITY it had (0 for a Microsoft account's).
    inboxes: Vec<(Id, u32)>,
}

/// A message that arrived ([`arrivals`]): its text as the message has it, not cleaned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub message: Id,
    pub account: Id,
    /// The folder it is in: an Inbox, or where a rule that asked for its alert put it.
    pub folder: Id,
    /// Who it is from: the sender's name, or the address when there is no name.
    pub sender: String,
    pub subject: String,
    /// A rule asked for its alert (Outlook's "display a Desktop Alert"): it is told of when new
    /// mail isn't, as in Outlook, where the owner who wants alerts for some mail alone turns them
    /// off and has a rule show them.
    pub rule: bool,
}

/// How many arrivals one run reports at most: the window shows a few, and only counts the rest.
pub const MOST: usize = 1_000;

/// Mark the mailbox before a run.
pub fn mark(mailbox: &Mailbox) -> InboxMark {
    // (Handed out, not only held: a message forgotten since that comes back under its own id, as
    // mail moved between a mailbox and its online archive does, is no new mail, #1834 review.)
    let last_id = mailbox.messages.keys().next_back().copied().unwrap_or(0).max(mailbox.last_id_handed_out());
    let inboxes = mailbox
        .folders
        .iter()
        .filter(|f| f.kind == FolderKind::Inbox && own(mailbox, f.account))
        // (An IMAP Inbox that was empty when it was read has no UID seen, #3456.)
        .filter(|f| {
            let empty_when_read = f.uid_validity > 0 && f.whole == Some(true);
            f.uid_seen > 0 || empty_when_read || f.server.as_ref().is_some_and(|s| s.round_ended || s.caught_up)
        })
        .map(|f| (f.id, f.uid_validity))
        .collect();
    InboxMark { last_id, inboxes }
}

/// An account of the owner's own that a server keeps mail for, and a run here keeps in step:
/// there, not a shared mailbox, not an online archive (#1818: it only holds mail moved there), not
/// one that lives in this mailbox only, and not one a newer MailCraft added.
fn own(mailbox: &Mailbox, account: Id) -> bool {
    mailbox.account(account).is_some_and(|a| !a.is_shared() && a.kind.has_server()) && mailbox.counts_as_new_mail(account)
}

/// What arrived in the Inboxes since `before` was marked, oldest first; at most [`MOST`], the
/// mail a rule shows an alert for kept before other new mail, which another account can bring a
/// flood of while alerts for new mail are off.
pub fn arrivals(mailbox: &Mailbox, before: &InboxMark) -> Vec<Arrival> {
    collect(mailbox, before, false).0
}

/// As [`arrivals`], but new mail whose rules still wait to run ([`waits`]) isn't told of yet: its
/// ids come back second (at most [`MOST`]; the rest is in the first, within its own cap), for [`released`] to say when.
/// A rule may move it out of the Inbox or mark it read, which the alert should not have told of
/// (#2144).
pub fn arrivals_holding(mailbox: &Mailbox, before: &InboxMark) -> (Vec<Arrival>, Vec<Id>) {
    collect(mailbox, before, true)
}

/// Whether the rules of `m` wait for a later turn, to read what its body shows, with the message
/// here whole: they will run. (Those of a message not here whole wait for it to be, or for good,
/// [`mailcraft_model::Message::partly_here`]; such mail is told of at once.)
fn waits(m: &mailcraft_model::Message) -> bool {
    m.rules_waiting.is_some() && !m.partly_here()
}

/// Of the messages `held` ([`arrivals_holding`]), those whose turn has come, and those that still
/// wait. A message whose rules have run counts as new mail if it is still unread in an Inbox, or
/// as a rule's alert if one acted ([`Arrival::rule`]; the window tells of those once, whichever
/// way they come). One `expired` is told of though its rules haven't run, so that none is held for
/// good (if it is still unread in an Inbox); one gone, read, or moved out of the Inbox by its
/// rules is let go of.
pub fn released(mailbox: &Mailbox, held: &[Id], expired: impl Fn(Id) -> bool) -> (Vec<Arrival>, Vec<Id>) {
    let (mut ready, mut waiting) = (Vec::new(), Vec::new());
    for id in held.iter().take(MOST) {
        let Some(m) = mailbox.message(*id).filter(|m| !m.draft && own(mailbox, m.account)) else { continue };
        if waits(m) && !expired(*id) {
            waiting.push(*id);
        } else if m.rule_alert || (unread_in_inbox(mailbox, m) && alerts_for(mailbox, m)) {
            ready.push(arrival(m));
        }
    }
    ready.sort_by_key(|a| a.message);
    (ready, waiting)
}

/// Whether `m` is unread, in an Inbox.
fn unread_in_inbox(mailbox: &Mailbox, m: &mailcraft_model::Message) -> bool {
    !m.read && mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Inbox)
}

fn collect(mailbox: &Mailbox, before: &InboxMark, hold: bool) -> (Vec<Arrival>, Vec<Id>) {
    let Some(from) = before.last_id.checked_add(1) else { return (Vec::new(), Vec::new()) };
    // An Inbox that was read from its server before, and that the server didn't number anew.
    let watched = |folder: Id| -> bool {
        let Some((_, validity)) = before.inboxes.iter().find(|(id, _)| *id == folder) else { return false };
        mailbox.folder(folder).is_some_and(|f| f.kind == FolderKind::Inbox && (*validity == 0 || f.uid_validity == *validity))
    };
    // An account whose Inbox was read before: a rule's alert for its mail is told of.
    let known = |account: Id| before.inboxes.iter().any(|(id, _)| mailbox.folder(*id).is_some_and(|f| f.account == account));
    let (mut ruled, mut new, mut held) = (Vec::new(), Vec::new(), Vec::new());
    for m in mailbox.messages.range(from..).map(|(_, m)| &**m).filter(|m| !m.draft && own(mailbox, m.account)) {
        if m.rule_alert && known(m.account) {
            ruled.push(m);
            if ruled.len() == MOST {
                break;
            }
        } else if new.len() < MOST && unread_in_inbox(mailbox, m) && watched(m.folder) && alerts_for(mailbox, m) {
            if hold && waits(m) && held.len() < MOST {
                held.push(m.id);
            } else {
                new.push(m);
            }
        }
    }
    new.truncate(MOST - ruled.len());
    let mut all: Vec<&mailcraft_model::Message> = ruled.into_iter().chain(new).collect();
    all.sort_by_key(|m| m.id);
    (all.into_iter().map(arrival).collect(), held)
}

/// Of `ids`, the messages a rule shows a desktop alert for that are still here, in the owner's
/// own accounts, in the order given; at most [`MOST`]. (A fetch names them: a rule that waited for
/// them to be here whole acted on them, [`crate::cmd::graph_mail::apply_graph_fetch`].)
pub fn alerted(mailbox: &Mailbox, ids: &[Id]) -> Vec<Arrival> {
    ids.iter().filter_map(|id| mailbox.message(*id)).filter(|m| m.rule_alert && !m.draft && own(mailbox, m.account)).take(MOST).map(arrival).collect()
}

/// Of `ids`, snoozed mail that came back at its time (#949) and is still unread: it is told of as
/// new mail is, in whichever folder it went back to and whatever kind of account it is in. Once: a
/// return the server refused is tried again, and was told of the first time.
pub fn returned(mailbox: &Mailbox, ids: &[Id]) -> Vec<Arrival> {
    ids.iter()
        .filter_map(|id| mailbox.message(*id))
        .filter(|m| !m.draft && m.came_back() && m.snooze.is_some_and(|z| z.refusals == 0))
        .take(MOST)
        .map(|m| Arrival { rule: false, ..arrival(m) })
        .collect()
}

/// The messages an answer the engine took in (`said`) names in its `alerts`: a rule that waited for
/// them (for time to read them, or for them to be here whole) marked them for an alert then, or at
/// [`crate::Session::rules_tick`]. [`alerted`] says who they are from.
pub fn alerts_in(said: &serde_json::Value) -> Vec<Id> {
    said.get("alerts").and_then(serde_json::Value::as_array).into_iter().flatten().filter_map(serde_json::Value::as_u64).collect()
}

fn arrival(m: &mailcraft_model::Message) -> Arrival {
    Arrival {
        message: m.id,
        account: m.account,
        folder: m.folder,
        sender: m.from.display().to_string(),
        subject: m.subject.clone(),
        rule: m.rule_alert,
    }
}

/// Whether `m` is new mail its account alerts for: any, but for a Gmail account that alerts for
/// Primary alone (#911), mail Gmail put in another category. One whose category isn't known yet
/// is alerted for: better told once too often than not at all. (A rule's alert is the owner's own
/// ask, and is told of whatever the category.)
fn alerts_for(mailbox: &Mailbox, m: &mailcraft_model::Message) -> bool {
    let primary_only = mailbox.account(m.account).is_some_and(|a| a.is_gmail() && a.alert_primary_only);
    !primary_only || m.gmail_category.is_none_or(|c| c == mailcraft_model::GmailCategory::Primary)
}

#[cfg(test)]
#[path = "arrivals_tests.rs"]
mod tests;
