// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message an Exchange server account sent stays in its Sent Items here, in its conversation, from
//! the moment the server took it; the copy the server files comes down runs later and is taken for
//! it, never a second one. (Before, the message was forgotten when it went and its copy was in no
//! list, and in no conversation, for the two or three runs it took to come down.)

use mailcraft_model::sync::{EwsMailResult, EwsMessagePage, GraphMessage, SendDone, SendOutcome, ServerMessage};
use mailcraft_model::{Address, FolderKind, Id};
use serde_json::json;

use super::up_tests::{outbox_left_out, piece, setup, took, with_listed_outbox};
use super::{apply_ews_mail, ews_mail_request};
use crate::Session;

/// A reply to `original`, sent: its id and the run that offers it.
fn reply(s: &mut Session, account: Id, original: Id) -> Id {
    let id = reply_queued(s, original);
    assert!(asked(s, account).contains(&id), "it waits in the Outbox to be sent");
    id
}

/// A reply to `original` put in the Outbox, no run asked for yet.
fn reply_queued(s: &mut Session, original: Id) -> Id {
    s.run("mail.reply", &json!({"id": original})).unwrap();
    s.run("compose.set", &json!({"body": "Here is the list."})).unwrap();
    s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap()
}

/// A run asked for as the host asks for one: the messages it sends.
fn asked(s: &mut Session, account: Id) -> Vec<Id> {
    let request = s.run("sync.ewsRequest", &json!({"account": account})).unwrap();
    request["sends"].as_array().map(|sends| sends.iter().filter_map(|send| send["message"].as_u64()).collect()).unwrap_or_default()
}

fn went(s: &mut Session, account: Id, message: Id) {
    let done = SendDone { message, outcome: SendOutcome::Sent, ..Default::default() };
    took(s, account, EwsMailResult { sent: vec![done], partial: true, ..piece(account) });
}

#[test]
fn a_reply_that_went_stays_in_sent_items_and_in_its_conversation_while_the_servers_copy_is_to_come() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    went(&mut s, account, id);

    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let m = s.mailbox.message(id).expect("the message that went is not forgotten");
    assert_eq!((m.folder, m.account, m.read, m.draft), (sent, account, true, false), "in Sent Items, as what was sent");
    assert!(m.server.is_none() && m.held.is_empty() && !m.sending);
    // Sent: not offered to the server again.
    assert!(ews_mail_request(&s, account, false).unwrap().sends.is_empty());
    // The original says it was answered, and the conversation holds both.
    assert!(s.mailbox.message(original).unwrap().answered);
    let conversation = s.run("mail.get", &json!({"id": original})).unwrap()["conversation"].clone();
    assert!(conversation.as_array().is_some_and(|c| c.iter().any(|x| x.as_u64() == Some(id)) && c.len() == 2), "{conversation}");
}

#[test]
fn the_servers_copy_of_a_sent_reply_is_taken_for_the_message_kept_not_added_beside_it() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    assert!(!message_id.is_empty());
    went(&mut s, account, id);

    // A later run lists the copy the server filed in Sent Items: same Message-ID, an id of its own.
    let copy = GraphMessage {
        server: ServerMessage { id: "S1".into(), folder: "F2".into(), change_key: "CK".into(), ..Default::default() },
        message_id: message_id.clone(),
        subject: s.mailbox.message(id).unwrap().subject.clone(),
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Zoe", "zoe@example.org")],
        sent: 2_000,
        received: 2_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F2".into(), messages: vec![copy], afresh: true, last: true, state: "S1".into(), ..Default::default() };
    apply_ews_mail(&mut s, EwsMailResult { pages: vec![page], partial: true, ..piece(account) }).unwrap();

    let same: Vec<_> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).collect();
    assert_eq!(same.len(), 1, "one message, not the kept one and the server's");
    assert_eq!(same[0].id, id, "the one kept here");
    assert_eq!(same[0].server.as_ref().map(|server| server.id.as_str()), Some("S1"), "now the server's by its id");
    assert!(!same[0].draft);
}

/// The page that lists the copy the server filed in Sent Items for `id`.
fn copy_listed(s: &mut Session, account: Id, id: Id) {
    let kept = s.mailbox.message(id).unwrap();
    let copy = GraphMessage {
        server: ServerMessage { id: "S1".into(), folder: "F2".into(), change_key: "CK".into(), ..Default::default() },
        message_id: kept.message_id.clone(),
        subject: kept.subject.clone(),
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Zoe", "zoe@example.org")],
        sent: 2_000,
        received: 2_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F2".into(), messages: vec![copy], afresh: true, last: true, state: "S1".into(), ..Default::default() };
    apply_ews_mail(s, EwsMailResult { pages: vec![page], partial: true, ..piece(account) }).unwrap();
}

#[test]
fn a_message_moved_out_of_sent_items_before_the_servers_copy_is_listed_is_still_the_one_it_is_taken_for() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);

    // The owner moves it elsewhere (a move clears `sent_here`), then the copy is listed.
    let elsewhere = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    {
        let m = s.mailbox.message_mut(id).unwrap();
        (m.folder, m.sent_here) = (elsewhere, false);
    }
    copy_listed(&mut s, account, id);

    let same: Vec<_> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).collect();
    assert_eq!(same.len(), 1, "no second message in Sent Items, no local-only one left behind");
    assert_eq!((same[0].id, same[0].folder), (id, elsewhere), "the one moved, where it was put");
    assert_eq!(same[0].server.as_ref().map(|server| server.id.as_str()), Some("S1"));
}

#[test]
fn a_reply_sent_signed_is_not_kept_here_in_the_clear() {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::signing::SigningKey;
    let (mut s, account, original, _) = setup();
    let id = reply_queued(&mut s, original);
    s.mailbox.message_mut(id).unwrap().sign_with =
        Some(SigningKey { format: SignatureFormat::Smime, fingerprint: "AB".repeat(32), label: String::new() });
    assert!(asked(&mut s, account).contains(&id));
    went(&mut s, account, id);

    // Forgotten, as before: the server's copy (the protected one) comes down as the message sent.
    assert!(s.mailbox.message(id).is_none(), "the clear text is not kept");
}

#[test]
fn a_reply_the_server_has_not_taken_waits_in_the_outbox_and_is_offered_again() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    // A run that couldn't reach the server answered nothing: the message is where it was, and goes
    // with the next run.
    took(&mut s, account, EwsMailResult { partial: true, ..piece(account) });
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().folder, outbox);
    assert!(ews_mail_request(&s, account, false).unwrap().sends.iter().any(|send| send.message == id));
}

/// A message queued without Compose: what goes with it is decided on the copy sent, under its
/// account's settings, never stored on it.
fn queued_elsewhere(s: &mut Session, account: Id, held: bool) -> Id {
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let m = mailcraft_model::Message {
        account,
        folder: outbox,
        message_id: "answer@example.org".into(),
        from: Address::new("Ada", "ada@example.org"),
        to: vec![Address::new("Zoe", "zoe@example.org")],
        subject: "Accepted: Kickoff".into(),
        read: true,
        held: if held { "held".into() } else { String::new() },
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.encrypt_with.is_none() && m.sign_with.is_none() && m.encrypt.is_none());
    id
}

/// #2211 review: a meeting answer, or Send Again on a message moved into the Outbox, from an
/// account that always signs went Signed: its clear text is never kept. From an account that
/// does neither, or encrypts only when it can and has no key of the recipient's, it went clear
/// and is kept as any other.
#[test]
fn a_message_queued_without_compose_that_may_have_gone_protected_is_not_kept_in_the_clear() {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::signing::SigningKey;
    for setting in ["none", "encrypt", "sign"] {
        for send_again in [false, true] {
            let (mut s, account, _, _) = setup();
            {
                let a = s.mailbox.account_mut(account).unwrap();
                match setting {
                    "encrypt" => a.encryption.when_possible = true,
                    "sign" => {
                        a.signing.always = true;
                        a.signing.key = Some(SigningKey { format: SignatureFormat::Smime, fingerprint: "AB".repeat(32), label: String::new() });
                    }
                    _ => {}
                }
            }
            let id = queued_elsewhere(&mut s, account, send_again);
            if send_again {
                s.run("mail.sendAgain", &json!({"id": id})).unwrap();
            }
            assert!(asked(&mut s, account).contains(&id), "{setting} {send_again}");
            went(&mut s, account, id);
            let kept = s.mailbox.message(id).is_some();
            // (Encrypting when possible with no key of the recipient's: it went clear, and is kept.)
            assert_eq!(kept, setting != "sign", "{setting} {send_again}: kept {kept}");
        }
    }
}

/// An Exchange server account that always signs, or one that never does.
fn always_signs(s: &mut Session, account: Id, signs: bool) {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::signing::SigningKey;
    let a = s.mailbox.account_mut(account).unwrap();
    a.signing.always = signs;
    a.signing.key = Some(SigningKey { format: SignatureFormat::Smime, fingerprint: "AB".repeat(32), label: String::new() });
}

/// #2211 review: what is kept is decided by how the run sent it, not by the account's settings
/// when its answer comes: a message the run signed is not kept in the clear after Always is turned
/// off, one it sent clear is kept after it is turned on, and one no run was asked for here is
/// never kept (not known how it went).
#[test]
fn what_is_kept_is_what_the_run_sent_whatever_the_settings_are_when_its_answer_comes() {
    for signed_then in [true, false] {
        let (mut s, account, _, _) = setup();
        always_signs(&mut s, account, signed_then);
        let id = queued_elsewhere(&mut s, account, false);
        assert!(asked(&mut s, account).contains(&id));
        always_signs(&mut s, account, !signed_then);
        went(&mut s, account, id);
        assert_eq!(s.mailbox.message(id).is_some(), !signed_then, "signed when sent: {signed_then}");
    }
    // Answered with no run asked for here (a host's answer to a request this session never made).
    let (mut s, account, original, _) = setup();
    let id = reply_queued(&mut s, original);
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).is_none(), "not known how it went: not kept");
}

/// #2211 review: a message kept as sent that the owner deletes for good before the server's copy
/// is listed doesn't come back with that copy: the copy is deleted there too.
#[test]
fn a_sent_message_deleted_for_good_before_its_copy_is_listed_does_not_come_back() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let copy = s.mailbox.message(id).unwrap().clone();
    s.mailbox.remove_message(id).unwrap();
    assert!(s.mailbox.message(id).is_none());

    // The copy, listed in Sent Items, is not brought back: it is deleted on the server.
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let page = EwsMessagePage {
        folder: "F2".into(),
        messages: vec![GraphMessage {
            server: ServerMessage { id: "S1".into(), folder: "F2".into(), change_key: "CK".into(), ..Default::default() },
            message_id: message_id.clone(),
            subject: copy.subject.clone(),
            from: Address::new("Ada", "ada@example.org"),
            sent: 2_000,
            received: 2_000,
            ..Default::default()
        }],
        afresh: true,
        last: true,
        state: "S1".into(),
        ..Default::default()
    };
    apply_ews_mail(&mut s, EwsMailResult { pages: vec![page.clone()], partial: true, ..piece(account) }).unwrap();
    assert!(!s.mailbox.messages.values().any(|m| m.message_id == message_id), "the copy doesn't come back");
    assert!(!s.mailbox.messages_in(sent).any(|m| m.message_id == message_id));
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(
        request.messages.iter().any(|c| matches!(c, mailcraft_model::sync::MessageChange::Delete { id } if id == "S1")),
        "the server's copy is deleted there: {:?}",
        request.messages
    );
    // Once: a later listing of the same id (before the delete has gone up) is not taken again.
    assert!(s.mailbox.sent_copies_unwanted.is_empty());

    // One still in the Outbox (offered to a run, no answer yet), deleted, leaves nothing to
    // delete on the server: nothing says it went.
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    assert!(s.mailbox.message(id).unwrap().sent_clear);
    s.mailbox.remove_message(id).unwrap();
    assert!(s.mailbox.sent_copies_unwanted.is_empty(), "in the Outbox: nothing says it went");
}

/// What is kept to be deleted when listed is capped: the oldest goes first.
#[test]
fn sent_copies_to_delete_are_capped() {
    let (mut s, account, _, _) = setup();
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    for n in 0..(mailcraft_model::MAX_SENT_COPIES_UNWANTED + 5) {
        let m = mailcraft_model::Message { account, folder: sent, message_id: format!("m{n}@example.org"), sent_clear: true, ..Default::default() };
        let id = s.mailbox.add_message(m).unwrap();
        s.mailbox.remove_message(id).unwrap();
    }
    assert_eq!(s.mailbox.sent_copies_unwanted.len(), mailcraft_model::MAX_SENT_COPIES_UNWANTED);
    assert_eq!(s.mailbox.sent_copies_unwanted.first().map(|(_, id, _)| id.as_str()), Some("m5@example.org"));
}

/// The page that lists, in Sent Items, an item of `account` with the Message-ID `message_id` and
/// the server id `server`.
fn listed(s: &mut Session, account: Id, message_id: &str, server: &str) {
    let item = GraphMessage {
        server: ServerMessage { id: server.into(), folder: "F2".into(), change_key: "CK".into(), ..Default::default() },
        message_id: message_id.into(),
        subject: "Re: Kickoff".into(),
        from: Address::new("Ada", "ada@example.org"),
        sent: 2_000,
        received: 2_000,
        ..Default::default()
    };
    // (Read on from where Sent Items is: a page from elsewhere is left out.)
    let sent = s.mailbox.folder_by_server(account, "F2").unwrap();
    let from = s.mailbox.folder(sent).and_then(|f| f.server.as_ref()).map(|x| x.sync_state.clone()).unwrap_or_default();
    let page = EwsMessagePage { folder: "F2".into(), messages: vec![item], last: true, from, state: format!("S-{server}"), ..Default::default() };
    apply_ews_mail(s, EwsMailResult { pages: vec![page], partial: true, ..piece(account) }).unwrap();
}

/// Whether the next run deletes the server's item `server`.
fn deletes(s: &Session, account: Id, server: &str) -> bool {
    let request = ews_mail_request(s, account, false).unwrap();
    request.messages.iter().any(|c| matches!(c, mailcraft_model::sync::MessageChange::Delete { id } if id == server))
}

/// A reply kept as sent, then deleted for good before its copy is listed: its id and Message-ID.
fn sent_then_deleted(s: &mut Session, account: Id, original: Id) -> (Id, String) {
    let id = reply(s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(s, account, id);
    s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    assert!(s.mailbox.message(id).is_none());
    assert_eq!(s.mailbox.sent_copies_unwanted.len(), 1);
    (id, message_id)
}

/// #2211 review: undoing a change made between the delete and the listing that used its entry up
/// doesn't bring the entry back: a later item of that Message-ID in Sent Items (a list's echo,
/// another device's rule) would be deleted on the server for good.
#[test]
fn an_undo_never_brings_back_a_sent_copy_to_delete_that_a_listing_used_up() {
    let (mut s, account, original, _) = setup();
    let (_, message_id) = sent_then_deleted(&mut s, account, original);
    s.run("mail.flag", &json!({"id": original})).unwrap();
    listed(&mut s, account, &message_id, "S1");
    assert!(s.mailbox.sent_copies_unwanted.is_empty() && deletes(&s, account, "S1"));
    assert!(s.undo(), "the flag is undone");
    assert!(s.mailbox.sent_copies_unwanted.is_empty(), "used up: {:?}", s.mailbox.sent_copies_unwanted);

    // A later item of that Message-ID filed in Sent Items comes down, and is not deleted.
    listed(&mut s, account, &message_id, "S9");
    assert!(s.mailbox.messages.values().any(|m| m.message_id == message_id && m.server.as_ref().is_some_and(|x| x.id == "S9")));
    assert!(!deletes(&s, account, "S9"));
}

/// #2211 review: undoing the delete after its copy was deleted on the server brings the message
/// back as this computer's own: it takes no later item of its Message-ID for its copy.
#[test]
fn a_sent_message_brought_back_after_its_copy_was_deleted_waits_for_no_copy() {
    let (mut s, account, original, _) = setup();
    let (id, message_id) = sent_then_deleted(&mut s, account, original);
    listed(&mut s, account, &message_id, "S1");
    assert!(s.undo(), "the delete is undone");
    let back = s.mailbox.message(id).expect("brought back");
    assert!(!back.sent_clear && back.server.is_none());
    assert!(s.mailbox.sent_copies_unwanted.is_empty());
    listed(&mut s, account, &message_id, "S9");
    assert!(s.mailbox.message(id).is_some_and(|m| m.server.is_none()), "not bound to the later item");
    assert!(!deletes(&s, account, "S9"));
}

/// Undoing the delete before the copy is listed: the message is kept again and takes its copy;
/// redoing it deletes the copy when it is listed, as the delete did.
#[test]
fn undo_and_redo_of_the_delete_before_the_copy_is_listed_keep_the_entry_in_step() {
    let (mut s, account, original, _) = setup();
    let (id, message_id) = sent_then_deleted(&mut s, account, original);
    assert!(s.undo());
    assert!(s.mailbox.sent_copies_unwanted.is_empty(), "its message is back to take its copy");
    assert!(s.mailbox.message(id).is_some_and(|m| m.sent_clear));
    assert!(s.redo());
    assert!(s.mailbox.message(id).is_none());
    assert_eq!(s.mailbox.sent_copies_unwanted.iter().map(|(a, m, _)| (*a, m.as_str())).collect::<Vec<_>>(), [(account, message_id.as_str())]);
    listed(&mut s, account, &message_id, "S1");
    assert!(deletes(&s, account, "S1"));

    // Undone, then the copy listed: one message, the one kept.
    let (mut s, account, original, _) = setup();
    let (id, message_id) = sent_then_deleted(&mut s, account, original);
    assert!(s.undo());
    listed(&mut s, account, &message_id, "S1");
    let same: Vec<_> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).map(|m| m.id).collect();
    assert_eq!(same, [id]);
    assert!(!deletes(&s, account, "S1"));
}

/// #2211 review: a copy waited for past [`mailcraft_model::SENT_COPY_UNWANTED_KEPT`] (one the
/// server never filed) is let go of: a later item of that Message-ID comes down, not deleted.
#[test]
fn a_sent_copy_to_delete_is_waited_for_only_so_long() {
    let (mut s, account, _, _) = setup();
    let now = s.now();
    s.mailbox.sent_copies_unwanted =
        vec![(account, "old@example.org".into(), now - mailcraft_model::SENT_COPY_UNWANTED_KEPT - 1), (account, "new@example.org".into(), now - 60)];
    listed(&mut s, account, "old@example.org", "S1");
    assert!(s.mailbox.messages.values().any(|m| m.message_id == "old@example.org"), "it comes down");
    assert!(!deletes(&s, account, "S1"));
    listed(&mut s, account, "new@example.org", "S2");
    assert!(deletes(&s, account, "S2"), "one still waited for is deleted");
    assert!(s.mailbox.sent_copies_unwanted.is_empty());
}

/// #2211 review: removing the account lets go of its sent copies to delete.
#[test]
fn removing_the_account_lets_go_of_its_sent_copies_to_delete() {
    let (mut s, account, original, _) = setup();
    sent_then_deleted(&mut s, account, original);
    s.run("account.remove", &json!({"id": account})).unwrap();
    assert!(s.mailbox.sent_copies_unwanted.is_empty());
}

/// #2211 review: a copy of a kept message is a message of its own (never taken for the server's
/// copy); the kept message moved in its account stays kept; one put in another account is not.
#[test]
fn a_copy_or_a_move_to_another_account_is_not_kept_as_sent() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    went(&mut s, account, id);
    let projects = s.mailbox.folders.iter().find(|f| f.account == account && f.name == "Projects").map(|f| f.id).unwrap();
    s.run("mail.copy", &json!({"id": id, "folder": projects})).unwrap();
    let copy = s.mailbox.messages_in(projects).next().expect("copied").clone();
    assert!(!copy.sent_clear, "the copy is not the message sent");
    s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    assert!(s.mailbox.message(id).is_some_and(|m| m.sent_clear), "moved in its account, still the one sent");

    let mut m = (*s.mailbox.message(id).unwrap()).clone();
    m.lies_in(projects, account, 0, None);
    assert!(m.sent_clear);
    m.lies_in(projects, account + 1000, 0, None);
    assert!(!m.sent_clear, "another account's server files no copy of it");
}

/// #2211 review: a request never decides again for a message a run already carries.
#[test]
fn a_request_leaves_alone_how_a_message_in_flight_went() {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::signing::SigningKey;
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let mut sends = ews_mail_request(&s, account, false).unwrap().sends;
    super::super::graph_send::note_sends(&mut s, &sends);
    assert!(s.mailbox.message(id).unwrap().sent_clear);
    s.mailbox.message_mut(id).unwrap().sending = true;
    // A later request would sign it: the run carrying it sent it clear.
    for send in &mut sends {
        if let Some(mime) = send.mime.as_mut() {
            mime.sign_with = Some(SigningKey { format: SignatureFormat::Smime, fingerprint: "AB".repeat(32), label: String::new() });
        }
    }
    super::super::graph_send::note_sends(&mut s, &sends);
    assert!(s.mailbox.message(id).unwrap().sent_clear, "decided by the run that carries it");
}

/// #2211 review: the wait runs from when a listing first looks for the copy, not from the message's
/// date (when it was first offered from the Outbox, which may be weeks before it went).
#[test]
fn a_sent_message_long_in_the_outbox_deleted_for_good_still_has_its_copy_deleted() {
    let (mut s, account, _, _) = setup();
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    let date = s.now() - mailcraft_model::SENT_COPY_UNWANTED_KEPT - 100;
    let m = mailcraft_model::Message { account, folder: sent, message_id: "late@example.org".into(), date, sent_clear: true, ..Default::default() };
    let id = s.mailbox.add_message(m).unwrap();
    s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    listed(&mut s, account, "late@example.org", "S1");
    assert!(deletes(&s, account, "S1"), "the copy is deleted, not brought back");
    assert!(!s.mailbox.messages.values().any(|m| m.message_id == "late@example.org"));
}

/// #2211 review: a stamp later than now (a file's) is waited for from now, not for ever.
#[test]
fn a_far_future_stamp_from_a_file_is_waited_for_from_now() {
    let (mut s, account, _, _) = setup();
    let now = s.now();
    s.mailbox.sent_copies_unwanted = vec![(account, "future@example.org".into(), i64::MAX)];
    listed(&mut s, account, "other@example.org", "S1");
    assert_eq!(s.mailbox.sent_copies_unwanted.iter().map(|(_, _, since)| *since).collect::<Vec<_>>(), [now]);
}

/// #2952 review: a kept message moved to a folder on this computer before the server's copy is
/// listed: that copy is deleted there when it is, not brought down beside the message moved.
#[test]
fn a_sent_message_moved_to_another_account_before_its_copy_is_listed_does_not_come_back() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let local = s.run("account.add", &json!({"email": "ada@example.net"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": inbox})).unwrap();
    assert_eq!(s.mailbox.sent_copies_unwanted.iter().map(|(a, m, _)| (*a, m.as_str())).collect::<Vec<_>>(), [(account, message_id.as_str())]);
    listed(&mut s, account, &message_id, "S1");
    let same: Vec<Id> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).map(|m| m.id).collect();
    assert_eq!(same, [id], "only the message moved");
    // (Once the message is saved here, as any original moved out: #2964 review.)
    let goes = |s: &Session| {
        let out = mailcraft_model::sync::MessageChange::MovedOut { message: id, id: "S1".into() };
        ews_mail_request(s, account, false).unwrap().messages.contains(&out)
    };
    assert!(!goes(&s) && !deletes(&s, account, "S1"));
    s.note_saved();
    assert!(goes(&s));
}

/// #2964 review: moved to this computer and back before its copy is listed, the message waits for
/// that copy again: it is taken for it, and the server's only copy is not deleted.
#[test]
fn a_sent_message_moved_away_and_back_before_its_copy_is_listed_takes_it() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let local = s.run("account.add", &json!({"email": "ada@example.net"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": inbox})).unwrap();
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    assert!(s.mailbox.sent_copies_unwanted.is_empty());
    listed(&mut s, account, &message_id, "S1");
    s.note_saved();
    let same: Vec<Id> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).map(|m| m.id).collect();
    assert_eq!(same, [id], "one message, not two");
    assert_eq!(s.mailbox.message(id).unwrap().server.as_ref().map(|server| server.id.as_str()), Some("S1"));
    assert!(!deletes(&s, account, "S1"));
}

/// CodeRabbit on #2964: the copy listed while the message is on this computer, and the message then
/// moved back: it is that server's message again, and its copy is not deleted.
#[test]
fn a_sent_message_moved_back_after_its_copy_is_listed_is_the_servers_again() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let local = s.run("account.add", &json!({"email": "ada@example.net"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": inbox})).unwrap();
    listed(&mut s, account, &message_id, "S1");
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    s.note_saved();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.account == account && m.folder == sent && m.moving_out.is_none(), "{m:?}");
    assert_eq!(m.server.as_ref().map(|server| server.id.as_str()), Some("S1"));
    let asked = ews_mail_request(&s, account, false).unwrap().messages;
    let goes = |c: &mailcraft_model::sync::MessageChange| !matches!(c, mailcraft_model::sync::MessageChange::Update { .. });
    assert!(!asked.iter().any(goes), "nothing is deleted or moved there: {asked:?}");
    listed(&mut s, account, &message_id, "S1");
    assert_eq!(s.mailbox.messages.values().filter(|m| m.message_id == message_id).count(), 1);
}

/// CodeRabbit on #2964: put in Sent Items or filed elsewhere by its owner while it is being sent,
/// or after: the first answer is taken in, the same one again moves nothing.
#[test]
fn where_the_owner_puts_a_message_does_not_say_whether_its_answer_was_taken_in() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    s.mailbox.message_mut(id).unwrap().sending = true;
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).is_some_and(|m| m.sent_kept && m.sent_here), "the first answer is taken in");
    let deleted = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": deleted})).unwrap();
    went(&mut s, account, id);
    assert_eq!(s.mailbox.message(id).unwrap().folder, deleted, "it stays where its owner put it");
}

/// CodeRabbit on #3307: put in the server's own Outbox, listed as a folder of its own, and kept on
/// this computer when that folder is listed no more, then moved back: it was still its account that
/// sent it, and the same answer again leaves it there.
#[test]
fn a_kept_message_put_on_this_computer_by_a_run_still_says_which_account_sent_it() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    went(&mut s, account, id);
    let theirs = with_listed_outbox(&mut s, account);
    s.run("mail.move", &json!({"id": id, "folder": theirs})).unwrap();
    took(&mut s, account, EwsMailResult { account, email: "ada@example.org".into(), ..outbox_left_out() });
    assert!(s.mailbox.message(id).is_some_and(|m| m.account != account), "it is on this computer");
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": inbox})).unwrap();
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).is_some_and(|m| m.folder == inbox), "it stays where its owner put it");
}

/// CodeRabbit on #2964: a copy kept here of a message deleted for good is not that message: the
/// server's copy is deleted, not handed to it.
#[test]
fn a_copy_kept_here_is_not_taken_for_the_message_deleted_for_good() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let local = s.run("account.add", &json!({"email": "ada@example.net"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    let kept = s.run("mail.copy", &json!({"ids": [id], "folder": inbox})).unwrap()["copies"][0].as_u64().unwrap();
    s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    listed(&mut s, account, &message_id, "S1");
    assert!(deletes(&s, account, "S1"));
    assert!(s.mailbox.message(kept).is_some_and(|m| m.moving_out.is_none()));
}

/// The move back undone before the copy is listed: the message is on this computer again, and the
/// copy goes as that of any message moved out, once it is saved here.
#[test]
fn a_move_back_undone_before_the_copy_is_listed_lets_the_copy_go_again() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    let local = s.run("account.add", &json!({"email": "ada@example.net"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": inbox})).unwrap();
    let sent = s.mailbox.folder_of_kind(account, FolderKind::Sent).unwrap();
    s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    assert!(s.undo());
    listed(&mut s, account, &message_id, "S1");
    let same: Vec<Id> = s.mailbox.messages.values().filter(|m| m.message_id == message_id).map(|m| m.id).collect();
    assert_eq!(same, [id], "one message, not two");
    let m = s.mailbox.message(id).unwrap();
    assert!(m.account == local && m.moving_out.as_ref().is_some_and(|out| out.id == "S1"), "{m:?}");
    assert!(!deletes(&s, account, "S1"), "not unchecked");
}

/// #2964 review: the answer that it went taken in again once its copy is listed: the message stays,
/// and the copy isn't deleted on the server.
#[test]
fn an_answer_taken_in_twice_leaves_the_message_and_its_copy_alone() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    let message_id = s.mailbox.message(id).unwrap().message_id.clone();
    went(&mut s, account, id);
    listed(&mut s, account, &message_id, "S1");
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).is_some_and(|m| m.server.as_ref().is_some_and(|server| server.id == "S1")));
    assert!(!deletes(&s, account, "S1"));
}

/// #2952 review: a message with no Message-ID is not kept: the server files its copy under an id
/// of its own, which would never be taken for it.
#[test]
fn a_message_with_no_message_id_is_not_kept_beside_its_copy() {
    let (mut s, account, original, _) = setup();
    let id = reply_queued(&mut s, original);
    s.mailbox.message_mut(id).unwrap().message_id.clear();
    assert!(asked(&mut s, account).contains(&id));
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).is_none(), "the server's copy comes down as the message sent");
}

/// #1652: what is kept to write it again with goes once it is filed as sent.
#[test]
fn a_message_that_went_keeps_no_copy_of_its_signature() {
    let (mut s, account, original, _) = setup();
    let id = reply(&mut s, account, original);
    s.mailbox.message_mut(id).unwrap().signature = Some(Box::new(mailcraft_model::KeptSignature { html: "<p>Ada</p>".into(), at: 0 }));
    went(&mut s, account, id);
    assert!(s.mailbox.message(id).unwrap().sent_kept);
    assert_eq!(s.mailbox.message(id).unwrap().signature, None);
}
