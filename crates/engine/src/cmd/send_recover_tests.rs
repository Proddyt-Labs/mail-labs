// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Taking back a message held before anything of it was handed over (#1686). Open Draft and
//! Cancel Send work on a message held because it couldn't go as it was, so a wrong address can be
//! corrected and it goes once; a message that may already have gone, one a Bcc copy of went, and
//! a 5xx refusal stay held and can't be taken back.

use mailcraft_model::Message;
use mailcraft_model::sync::SyncResult;
use mailcraft_model::{FolderKind, Id};
use serde_json::json;

use crate::Session;
use crate::cmd::account::sync_request;

/// An IMAP account; the session and its id.
fn imap() -> (Session, Id) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    (s, a)
}

/// Queue a message with Send; its id in the Outbox.
fn queued(s: &mut Session, a: Id) -> Id {
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
    s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap()
}

/// What `sync_request` would send from `a`'s Outbox.
fn to_send(s: &Session, a: Id) -> Vec<Id> {
    sync_request(s, a).unwrap().outbox.iter().map(|m| m.id).collect()
}

fn apply(s: &mut Session, r: SyncResult) {
    s.run("sync.apply", &json!({"result": r})).unwrap();
}

/// benandez's first case: held for a wrong address, opened as a draft, and it goes once.
#[test]
fn a_hold_before_handover_opens_as_a_draft_and_goes_once() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(
        &mut s,
        SyncResult { account: a, refused_unsent: vec![(id, "\"maya@@lumen\" isn't an address mail can be sent to".into())], ..Default::default() },
    );
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && m.held_unsent, "held, with the fact that nothing went stored");
    assert!(to_send(&s, a).is_empty(), "a held message is not about to go");

    // Open Draft takes it back out of the Outbox.
    s.run("mail.editDraft", &json!({"id": id})).unwrap();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(m.folder, drafts, "it is a draft now");
    assert!(m.draft && m.held.is_empty() && !m.held_unsent, "the hold and its fact are gone");

    // Written again (address corrected in the compose) and sent: it goes once, no second copy.
    let again = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(to_send(&s, a), vec![again], "it goes once");
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    assert_eq!(s.mailbox.messages_in(outbox).map(|m| m.id).collect::<Vec<_>>(), vec![again], "one copy in the Outbox");
    assert_eq!(s.mailbox.messages_in(drafts).count(), 0, "the draft became the message, none left");
    assert!(again == id || s.mailbox.message(id).is_none(), "the held copy is not left behind");
}

/// benandez's second case: a message that may already have gone is refused by both commands.
#[test]
fn a_message_that_may_have_gone_cannot_be_taken_back() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    // Handed over, the answer lost: it may have gone.
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent, "held, but not takeable");
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err(), "Open Draft is refused");
    assert!(s.run("mail.cancelSend", &json!({"id": id})).is_err(), "Cancel Send is refused");
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().folder, outbox, "it stays in the Outbox, still held");
}

/// A 5xx refusal (#2347) is held but not takeable: the same message would be refused again.
#[test]
fn a_5xx_refusal_cannot_be_taken_back() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(&mut s, SyncResult { account: a, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() });
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent, "a 5xx hold stores no takeable fact");
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err());
    assert!(s.run("mail.cancelSend", &json!({"id": id})).is_err());
}

/// A hold where a Bcc copy already went (an Encrypted send cut off part way) is never takeable.
#[test]
fn a_hold_with_a_bcc_copy_gone_is_not_takeable() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    s.mailbox.message_mut(id).unwrap().blind_sent = vec!["bo@example.org".into()];
    apply(
        &mut s,
        SyncResult { account: a, refused_unsent: vec![(id, "\"maya@@lumen\" isn't an address mail can be sent to".into())], ..Default::default() },
    );
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent, "part-sent: held but not takeable");
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err());
    assert!(s.run("mail.cancelSend", &json!({"id": id})).is_err());
}

/// Cancel Send takes back a message held with no recipient at all.
#[test]
fn cancel_send_takes_back_a_held_message_with_no_recipient() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    s.mailbox.message_mut(id).unwrap().to.clear();
    apply(&mut s, SyncResult { account: a, refused_unsent: vec![(id, "the message has no recipients".into())], ..Default::default() });
    assert!(s.mailbox.message(id).unwrap().held_unsent, "a no-recipient hold before handover is takeable");
    s.run("mail.cancelSend", &json!({"id": id})).unwrap();
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(m.folder, drafts, "Cancel Send moved it to Drafts");
    assert!(m.draft && m.held.is_empty() && !m.held_unsent);
}

/// Send Again clears the fact, so a lost answer on the next try is not takeable.
#[test]
fn send_again_then_a_lost_answer_is_not_takeable() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(
        &mut s,
        SyncResult { account: a, refused_unsent: vec![(id, "\"maya@@lumen\" isn't an address mail can be sent to".into())], ..Default::default() },
    );
    assert!(s.mailbox.message(id).unwrap().held_unsent);
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().held_unsent, "Send Again clears the fact");
    // Handed over this time, the answer lost.
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent, "a lost answer is not takeable");
    assert!(s.run("mail.cancelSend", &json!({"id": id})).is_err());
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err());
}

/// Each guard of `held_recoverable` on its own: remove any one and one of these assertions flips.
#[test]
fn held_recoverable_needs_every_guard() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(
        &mut s,
        SyncResult { account: a, refused_unsent: vec![(id, "\"maya@@lumen\" isn't an address mail can be sent to".into())], ..Default::default() },
    );
    let base = s.mailbox.message(id).unwrap().clone();
    assert!(crate::cmd::send_later::held_recoverable(&s, &base), "the recoverable baseline");
    let mut m = base.clone();
    m.blind_sent = vec!["bo@example.org".into()];
    assert!(!crate::cmd::send_later::held_recoverable(&s, &m), "not once a Bcc copy went");
    let mut m = base.clone();
    m.sending = true;
    assert!(!crate::cmd::send_later::held_recoverable(&s, &m), "not while it is being sent");
    let mut m = base.clone();
    m.held.clear();
    assert!(!crate::cmd::send_later::held_recoverable(&s, &m), "not with no hold");
    let mut m = base;
    m.held_unsent = false;
    assert!(!crate::cmd::send_later::held_recoverable(&s, &m), "not without the stored fact");
}

/// The "nothing went" fact is the send path's, not a move's: when the server moves a held message
/// out of the Outbox and back in, it keeps its reason but is no longer takeable (#1686), so Open
/// Draft and Cancel Send can't leave a stale offer on a message the owner has filed elsewhere.
#[test]
fn a_held_message_moved_out_of_the_outbox_and_back_is_no_longer_takeable() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(
        &mut s,
        SyncResult { account: a, refused_unsent: vec![(id, "\"maya@@lumen\" isn't an address mail can be sent to".into())], ..Default::default() },
    );
    assert!(s.mailbox.message(id).unwrap().held_unsent, "takeable to start with");
    let m = s.mailbox.message(id).unwrap().clone();
    assert!(crate::cmd::send_later::held_recoverable(&s, &m), "and recoverable to start with");
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.move_message(id, drafts).unwrap();
    assert!(!s.mailbox.message(id).unwrap().held_unsent, "the fact goes when it leaves the Outbox");
    s.mailbox.move_message(id, outbox).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent, "held in place, but the fact did not come back");
    assert!(!crate::cmd::send_later::held_recoverable(&s, m), "so it is not takeable after the round trip");
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err(), "Open Draft is refused");
}

/// The fact is saved and loaded, is omitted when false, and an older file loads without it.
#[test]
fn the_fact_survives_save_and_load_and_an_older_file_has_none() {
    let m = Message { held: "held".into(), held_unsent: true, ..Default::default() };
    let json = serde_json::to_string(&m).unwrap();
    assert!(json.contains("heldUnsent"), "the fact is saved");
    let back: Message = serde_json::from_str(&json).unwrap();
    assert!(back.held_unsent, "and loaded");
    let old: Message = serde_json::from_str(r#"{"held":"held"}"#).unwrap();
    assert!(!old.held_unsent, "an older file loads without the fact (the safe side)");
    let plain = Message { held: "held".into(), ..Default::default() };
    assert!(!serde_json::to_string(&plain).unwrap().contains("heldUnsent"), "omitted when false");
}
