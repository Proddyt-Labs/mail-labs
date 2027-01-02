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

/// What is in the account's folders that could be sent, or sent again: `(in the Outbox, in Drafts)`.
fn left_to_send(s: &Session, a: Id) -> (Vec<Id>, Vec<Id>) {
    let of = |kind| s.mailbox.folder_of_kind(a, kind).map(|f| s.mailbox.messages_in(f).map(|m| m.id).collect()).unwrap_or_default();
    (of(FolderKind::Outbox), of(FolderKind::Drafts))
}

/// Undo neither hides a message that may have gone nor makes a draft of it, which would be sent
/// again with nothing said; and Redo doesn't let it go.
#[test]
fn undo_and_redo_leave_a_message_that_may_have_gone_where_it_is() {
    for (saved, edited) in [(false, false), (true, false), (false, true)] {
        let (mut s, a) = imap();
        // (Adding the account is a step too, and undoing that takes its mail along.)
        s.history.clear();
        s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
        if saved {
            s.run("compose.saveDraft", &json!({})).unwrap();
        }
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        if edited {
            s.run("mail.setSendTime", &json!({"id": id, "at": s.now() + 900})).unwrap();
        }
        apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
        let held = s.mailbox.message(id).unwrap().clone();
        for command in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
            let _ = s.run(command, &json!({}));
            let m = s.mailbox.message(id).map(|m| (m.folder, m.held.clone(), m.draft));
            assert_eq!(m, Some((held.folder, held.held.clone(), held.draft)), "{command}, saved: {saved}, edited: {edited}");
            assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "{command}, saved: {saved}, edited: {edited}");
            assert!(to_send(&s, a).is_empty(), "{command}: held as before");
        }
    }
}

/// The same for the accounts that send in other ways.
#[test]
fn undo_leaves_a_message_that_may_have_gone_whichever_server_it_was_for() {
    for kind in [json!({"kind": "microsoft"}), json!({"kind": "exchange", "ews": {"url": "https://mail.example/EWS/Exchange.asmx"}})] {
        let mut s = Session::empty();
        let mut account = kind.clone();
        account["email"] = json!("ada@mail.example");
        let a = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
        s.history.clear();
        s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.mailbox.message_mut(id).unwrap().set_held(crate::cmd::graph_send::MAY_HAVE_GONE.into(), false);
        for command in ["edit.undo", "edit.redo"] {
            let _ = s.run(command, &json!({}));
            assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "{command}, {kind}");
            assert!(!s.mailbox.message(id).unwrap().held.is_empty(), "{command}, {kind}");
        }
    }
}

/// Nor does the draft come back while the message is on its way.
#[test]
fn undo_gives_no_draft_back_of_a_message_being_sent() {
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(crate::cmd::graph_send::mark_sending(&mut s.mailbox, a, &[id]));
    let _ = s.run("edit.undo", &json!({}));
    assert_eq!(left_to_send(&s, a), (vec![id], vec![]));
    assert!(s.mailbox.message(id).unwrap().sending);
}

/// Everything that says a message may have gone is known by its beginning, a refusal isn't.
#[test]
fn a_message_that_may_have_gone_is_known_by_what_it_is_held_with() {
    use crate::cmd::graph_send::{MAY_HAVE_GONE, MAY_HAVE_GONE_BLIND, MAY_HAVE_GONE_JMAP, held_as_perhaps_gone};
    let held = |why: &str| Message { held: why.into(), ..Default::default() };
    for why in [MAY_HAVE_GONE, MAY_HAVE_GONE_BLIND, MAY_HAVE_GONE_JMAP] {
        assert!(held_as_perhaps_gone(&held(why)), "{why}");
    }
    assert!(!held_as_perhaps_gone(&held("")));
    assert!(!held_as_perhaps_gone(&held("It wasn't sent: 550 mailbox unavailable. Change it, or send it again.")));
    let some_went = Message { blind_sent: vec!["bo@example.org".into()], ..held("It wasn't sent: 550 mailbox unavailable.") };
    assert!(held_as_perhaps_gone(&some_went));
}

/// A message the server refused went nowhere: undoing its send still gives the draft back.
#[test]
fn undo_still_gives_back_the_draft_of_a_refused_message() {
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    apply(&mut s, SyncResult { account: a, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() });
    assert_eq!(left_to_send(&s, a), (vec![id], vec![]));
    s.run("edit.undo", &json!({})).unwrap();
    let (outbox, drafts) = left_to_send(&s, a);
    assert!(outbox.is_empty() && drafts.len() == 1, "{outbox:?} {drafts:?}");
}

/// What the owner does with a held message is undone as ever.
#[test]
fn undo_still_works_on_what_is_done_with_a_held_message() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let outbox = s.mailbox.message(id).unwrap().folder;
    s.run("mail.flag", &json!({"id": id})).unwrap();
    let flagged = s.mailbox.message(id).unwrap().flag;
    s.run("edit.undo", &json!({})).unwrap();
    assert_ne!(s.mailbox.message(id).unwrap().flag, flagged, "the flag is undone");
    s.run("mail.delete", &json!({"id": id})).unwrap();
    assert_ne!(s.mailbox.message(id).map(|m| m.folder), Some(outbox));
    s.run("edit.undo", &json!({})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.folder == outbox && !m.held.is_empty(), "back, and held");
    s.run("edit.redo", &json!({})).unwrap();
    assert_ne!(s.mailbox.message(id).map(|m| m.folder), Some(outbox), "deleted again");
}

/// Another draft, deleted before, comes back when its deletion is undone, whatever the send left.
#[test]
fn undo_gives_back_a_draft_that_another_step_deleted() {
    for doubtful in [true, false] {
        let (mut s, a) = imap();
        s.run("mail.new", &json!({"to": "bo@lumen.example", "subject": "Other", "account": a})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        s.run("compose.close", &json!({})).unwrap();
        let other = left_to_send(&s, a).1;
        assert_eq!(other.len(), 1);
        s.history.clear();
        s.run("mail.deletePermanently", &json!({"ids": other})).unwrap();
        assert!(left_to_send(&s, a).1.is_empty());
        s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        if doubtful {
            apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
        } else {
            assert!(crate::cmd::graph_send::mark_sending(&mut s.mailbox, a, &[id]));
        }
        let steps = s.history.len();
        assert!(steps >= 2, "{steps}");
        for _ in 0..steps {
            s.run("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(left_to_send(&s, a), (vec![id], other.clone()), "undone, doubtful: {doubtful}");
        for _ in 0..steps {
            s.run("edit.redo", &json!({})).unwrap();
        }
        assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "redone, doubtful: {doubtful}");
    }
}

/// A held message deleted for good goes again when that is redone.
#[test]
fn redo_deletes_a_message_that_may_have_gone_again() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    s.history.clear();
    s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    assert!(s.mailbox.message(id).is_none());
    s.run("edit.undo", &json!({})).unwrap();
    assert!(crate::cmd::graph_send::held_as_perhaps_gone(s.mailbox.message(id).unwrap()));
    s.run("edit.redo", &json!({})).unwrap();
    assert!(s.mailbox.message(id).is_none());
    s.run("edit.undo", &json!({})).unwrap();
    assert!(crate::cmd::graph_send::held_as_perhaps_gone(s.mailbox.message(id).unwrap()));
}

/// Refused, sent again, and then the answer was lost: Undo doesn't say again that it wasn't sent.
#[test]
fn undo_doesnt_call_a_message_refused_that_may_have_gone_since() {
    refused_then_lost(&[]);
    // Also when a Bcc recipient had their own copy before the refusal, and none since.
    refused_then_lost(&["ada@lumen.example"]);
}

fn refused_then_lost(had: &[&str]) {
    let (mut s, a) = imap();
    s.history.clear();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let had: Vec<String> = had.iter().map(|who| who.to_string()).collect();
    assert_eq!(crate::cmd::graph_send::note_blind_sent(&mut s.mailbox, a, id, &had), !had.is_empty());
    apply(&mut s, SyncResult { account: a, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() });
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    assert!(s.mailbox.message(id).unwrap().held.is_empty());
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let held = s.mailbox.message(id).unwrap().held.clone();
    for command in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
        let _ = s.run(command, &json!({}));
        assert_eq!(s.mailbox.message(id).map(|m| m.held.clone()), Some(held.clone()), "{command}");
        assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "{command}");
    }
}

/// A Bcc recipient has their own message, and the rest waits for the server to take it (a 4xx, which
/// holds nothing): Undo gives no draft back that knows nothing of that, whose sending would give
/// them a second one. (Cancel Send refuses it for the same reason.)
#[test]
fn undo_leaves_a_message_that_waits_after_a_bcc_recipient_had_theirs() {
    for saved in [true, false] {
        let (mut s, a) = imap();
        s.history.clear();
        s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
        if saved {
            s.run("compose.saveDraft", &json!({})).unwrap();
        }
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        assert!(crate::cmd::graph_send::note_blind_sent(&mut s.mailbox, a, id, &["ada@lumen.example".into()]));
        for command in ["edit.undo", "edit.undo", "edit.redo", "edit.redo"] {
            let _ = s.run(command, &json!({}));
            assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "{command}, saved: {saved}");
            assert_eq!(s.mailbox.message(id).unwrap().blind_sent, ["ada@lumen.example"], "{command}, saved: {saved}");
        }
    }
}

/// Flagged before its answer was lost, a message is unflagged by Undo and still held.
#[test]
fn undo_takes_back_a_flag_put_on_before_the_answer_was_lost() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    let before = s.mailbox.message(id).unwrap().flag;
    s.run("mail.flag", &json!({"id": id})).unwrap();
    let flagged = s.mailbox.message(id).unwrap().flag;
    assert_ne!(before, flagged);
    apply(&mut s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let held = s.mailbox.message(id).unwrap().held.clone();
    assert!(!held.is_empty());
    for (command, flag) in [("edit.undo", before), ("edit.redo", flagged)] {
        s.run(command, &json!({})).unwrap();
        let m = s.mailbox.message(id).unwrap();
        assert_eq!((m.flag, &m.held), (flag, &held), "{command}");
        assert_eq!(left_to_send(&s, a).0, [id], "{command}");
    }
}

/// Send Again undone before anything was sent: the message is held as it was, whoever had a copy of
/// theirs before, and that they had is kept. Redone, it waits to be sent once more.
#[test]
fn undo_holds_a_message_again_that_was_to_be_sent_again() {
    for had in [&[][..], &["ada@lumen.example".to_string()][..]] {
        let (mut s, a) = imap();
        let id = queued(&mut s, a);
        crate::cmd::graph_send::note_blind_sent(&mut s.mailbox, a, id, had);
        apply(&mut s, SyncResult { account: a, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() });
        let held = s.mailbox.message(id).unwrap().held.clone();
        assert!(!held.is_empty());
        s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        for (command, is) in [("edit.undo", held.as_str()), ("edit.redo", ""), ("edit.undo", held.as_str())] {
            s.run(command, &json!({})).unwrap();
            let m = s.mailbox.message(id).unwrap();
            assert_eq!((m.held.as_str(), m.blind_sent.as_slice()), (is, had), "{command} {had:?}");
            assert_eq!(to_send(&s, a).is_empty(), !is.is_empty(), "{command} {had:?}");
            assert_eq!(left_to_send(&s, a), (vec![id], vec![]), "{command} {had:?}");
        }
    }
}

/// What was done with a message before its send came back is undone, and nothing of what the server
/// said with it: a refused message isn't let go again, nor one that may have gone.
#[test]
fn undo_takes_back_the_marks_and_never_what_came_of_the_send() {
    for refused in [true, false] {
        for command in ["mail.markUnread", "mail.flag", "mail.categorize"] {
            let (mut s, a) = imap();
            let id = queued(&mut s, a);
            let marks = |s: &Session| {
                let m = s.mailbox.message(id).unwrap();
                (m.read, m.flag, m.categories.clone())
            };
            let before = marks(&s);
            let name = s.mailbox.categories[0].name.clone();
            s.run(command, &json!({"ids": [id], "category": name})).unwrap();
            let after = marks(&s);
            assert_ne!(before, after, "{command}");
            let result = match refused {
                true => SyncResult { account: a, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() },
                false => SyncResult { account: a, unsure: vec![id], ..Default::default() },
            };
            apply(&mut s, result);
            let held = s.mailbox.message(id).unwrap().held.clone();
            assert!(!held.is_empty());
            for (step, is) in [("edit.undo", &before), ("edit.redo", &after)] {
                s.run(step, &json!({})).unwrap();
                assert_eq!(&marks(&s), is, "{command} {step}, refused: {refused}");
                assert_eq!(s.mailbox.message(id).unwrap().held, held, "{command} {step}, refused: {refused}");
                assert!(to_send(&s, a).is_empty(), "{command} {step}, refused: {refused}");
            }
        }
    }
}

/// Send Again of a message that may have gone, undone and redone before anything is sent: the
/// warning comes back, and goes again. That of a later attempt is never taken away, by either.
#[test]
fn redo_lets_go_what_undo_held_again_and_never_what_a_later_attempt_did() {
    let lost = |s: &mut Session, a, id| apply(s, SyncResult { account: a, unsure: vec![id], ..Default::default() });
    let held = |s: &Session, id| !s.mailbox.message(id).unwrap().held.is_empty();
    let again = || {
        let (mut s, a) = imap();
        let id = queued(&mut s, a);
        lost(&mut s, a, id);
        s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        (s, a, id)
    };
    let (mut s, a, id) = again();
    for (command, is) in [("edit.undo", true), ("edit.redo", false), ("edit.undo", true), ("edit.redo", false)] {
        s.run(command, &json!({})).unwrap();
        assert_eq!((held(&s, id), to_send(&s, a).is_empty()), (is, is), "{command}");
    }
    // Tried again after that, and its answer lost once more.
    lost(&mut s, a, id);
    for command in ["edit.undo", "edit.redo", "edit.undo", "edit.redo"] {
        let _ = s.run(command, &json!({}));
        assert!(held(&s, id), "{command}");
    }
    // The answer of an attempt under way while it was undone, which says the same as the one before.
    let (mut s, a, id) = again();
    s.run("edit.undo", &json!({})).unwrap();
    lost(&mut s, a, id);
    let _ = s.run("edit.redo", &json!({}));
    assert!(held(&s, id) && to_send(&s, a).is_empty());
}

/// A file taken out of a message that waits, whose send then came to nothing sure: Undo brings it
/// back, Redo takes it out again, and the message stays held all the while.
#[test]
fn undo_brings_back_a_file_taken_out_before_the_answer_was_lost() {
    for refused in [true, false] {
        let (mut s, a) = imap();
        s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hi", "account": a})).unwrap();
        let file = mailcraft_model::Attachment::new("plan.txt", "text/plain", b"The plan".to_vec());
        s.compose.as_mut().unwrap().attachments.push(file);
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.run("mail.removeAttachment", &json!({"id": id, "index": 0})).unwrap();
        apply(&mut s, came_to(a, id, refused));
        let held = s.mailbox.message(id).unwrap().held.clone();
        assert!(!held.is_empty());
        for (command, files) in [("edit.undo", 1), ("edit.redo", 0), ("edit.undo", 1)] {
            s.run(command, &json!({})).unwrap();
            let m = s.mailbox.message(id).unwrap();
            assert_eq!((m.attachments.len(), m.parts_removed, &m.held), (files, files == 0, &held), "{command}, refused: {refused}");
            assert!(m.attachments.iter().all(|f| f.data.as_slice() == b"The plan"));
            assert_eq!((to_send(&s, a), left_to_send(&s, a)), (vec![], (vec![id], vec![])), "{command}, refused: {refused}");
        }
    }
}

fn came_to(account: Id, id: Id, refused: bool) -> SyncResult {
    match refused {
        true => SyncResult { account, refused: vec![(id, "550 mailbox unavailable".into())], ..Default::default() },
        false => SyncResult { account, unsure: vec![id], ..Default::default() },
    }
}

/// Whatever a step changed of a message goes back as it was, in every kind of account, and what came
/// of its send since stays: it is held, with its warning, and isn't sent by itself.
#[test]
fn undo_takes_back_whatever_was_changed_and_never_what_came_of_the_send() {
    use mailcraft_model::{Address, Attachment, FollowUp, Importance};
    type Change = fn(&mut Message);
    let changes: [(&str, Change); 12] = [
        ("files", |m| m.attachments.clear()),
        ("text", |m| m.body.text = "Other words".into()),
        ("html", |m| m.body.html = Some("<p>Other words</p>".into())),
        ("subject", |m| m.subject = "Other".into()),
        ("recipients", |m| m.to = vec![Address::new("", "kit@lumen.example")]),
        ("bcc", |m| m.bcc = vec![Address::new("", "kit@lumen.example")]),
        ("pin", |m| m.pinned = true),
        ("reminder", |m| m.follow_up = Some(FollowUp::new(2_000_000_000, false, 0))),
        ("send time", |m| (m.send_at, m.date, m.received) = (Some(2_000_000_000), 2_000_000_000, 2_000_000_000)),
        ("importance", |m| m.importance = Importance::High),
        ("warnings", |m| m.warnings_dismissed = vec!["links".into()]),
        ("marks", |m| (m.read, m.forwarded, m.categories) = (!m.read, true, vec!["Work".into()])),
    ];
    let accounts = [
        json!({"incoming": {"host": "imap.mail.example"}}),
        json!({"kind": "microsoft"}),
        json!({"kind": "exchange", "ews": {"url": "https://mail.example/EWS/Exchange.asmx"}}),
    ];
    for mut account in accounts {
        account["email"] = json!("ada@mail.example");
        let mut s = Session::empty();
        let a = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
        let id = queued(&mut s, a);
        s.mailbox.message_mut(id).unwrap().attachments.push(Attachment::new("plan.txt", "text/plain", b"The plan".to_vec()));
        for (what, change) in changes {
            for refused in [true, false] {
                let before = s.mailbox.clone();
                let mut after = before.clone();
                change(after.message_mut(id).unwrap());
                let mut now = after.clone();
                match refused {
                    true => crate::cmd::graph_send::hold_in_outbox(&mut now, a, &[(id, "550 mailbox unavailable".into())], false),
                    false => crate::cmd::graph_send::hold_lost(&mut now, a, &[id], "mail.example", Default::default(), &mut Vec::new()),
                };
                let expect = |of: &mailcraft_model::Mailbox| {
                    let held = now.message(id).unwrap();
                    Message { held: held.held.clone(), held_unsent: held.held_unsent, ..of.message(id).unwrap().clone() }
                };
                assert!(!now.message(id).unwrap().held.is_empty());
                let step = crate::undo::touched(&before, &after);
                let (undone, _) = crate::undo::keep_in_step(before.clone(), &step, &now, Default::default());
                assert_eq!(undone.message(id).unwrap(), &expect(&before), "{what} undone, refused: {refused}, {account}");
                let mut step = crate::undo::touched(&now, &undone);
                step.redo = true;
                let (redone, _) = crate::undo::keep_in_step(now.clone(), &step, &undone, Default::default());
                assert_eq!(redone.message(id).unwrap(), &expect(&after), "{what} redone, refused: {refused}, {account}");
            }
        }
    }
}

/// While it is being sent, what goes out is with the server already: the marks go back, and the file
/// that isn't in what goes doesn't.
#[test]
fn undo_while_a_message_is_being_sent_changes_nothing_of_what_goes_out() {
    let (mut s, a) = imap();
    let id = queued(&mut s, a);
    s.mailbox.message_mut(id).unwrap().attachments.push(mailcraft_model::Attachment::new("plan.txt", "text/plain", b"The plan".to_vec()));
    s.run("mail.removeAttachment", &json!({"id": id, "index": 0})).unwrap();
    s.run("mail.pin", &json!({"ids": [id]})).unwrap();
    assert!(crate::cmd::graph_send::mark_sending(&mut s.mailbox, a, &[id]));
    for _ in 0..2 {
        s.run("edit.undo", &json!({})).unwrap();
    }
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.pinned, m.attachments.len(), m.sending), (false, 0, true));
}

/// What was done with a message before it was moved into the Outbox goes back too, a file taken out
/// of it and its marks, when its send then came to nothing sure.
#[test]
fn undo_takes_back_what_was_done_before_the_message_was_in_the_outbox() {
    for refused in [true, false] {
        let (mut s, a) = imap();
        let folder = |s: &Session, kind| s.mailbox.folder_of_kind(a, kind).unwrap();
        let file = mailcraft_model::Attachment::new("plan.txt", "text/plain", b"The plan".to_vec());
        let m = Message {
            account: a,
            folder: folder(&s, FolderKind::Inbox),
            message_id: "q@mail.example".into(),
            from: mailcraft_model::Address::new("Ada", "ada@mail.example"),
            to: vec![mailcraft_model::Address::new("", "maya@lumen.example")],
            subject: "Hi".into(),
            attachments: vec![file],
            ..Default::default()
        };
        let id = s.mailbox.add_message(m).unwrap();
        s.mailbox_changed();
        s.run("mail.removeAttachment", &json!({"id": id, "index": 0})).unwrap();
        s.run("mail.pin", &json!({"ids": [id]})).unwrap();
        s.run("mail.flag", &json!({"ids": [id]})).unwrap();
        let outbox = folder(&s, FolderKind::Outbox);
        s.run("mail.move", &json!({"ids": [id], "folder": outbox})).unwrap();
        s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        apply(&mut s, came_to(a, id, refused));
        let held = s.mailbox.message(id).unwrap().held.clone();
        assert!(!held.is_empty());
        for (command, back) in [("edit.undo", true), ("edit.redo", false)] {
            for _ in 0..5 {
                s.run(command, &json!({})).unwrap();
                assert!(to_send(&s, a).is_empty(), "{command}, refused: {refused}");
            }
            let m = s.mailbox.message(id).unwrap();
            let marks = (m.pinned, m.flag == mailcraft_model::FlagStatus::None);
            assert_eq!((m.attachments.len(), marks, &m.held), (usize::from(back), (!back, back), &held), "{command}, refused: {refused}");
        }
    }
}
