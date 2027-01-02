// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #30 part 5: Sign in a message being written, an account's key and Always, and a message to
//! be signed that its host couldn't sign held in the Outbox.

use mailcraft_model::signing::Unsigned;
use mailcraft_model::sync::SyncResult;
use mailcraft_model::{FolderKind, Id};
use serde_json::json;

use crate::Session;
use crate::cmd::account::sync_request;

const FP: &str = "abababababababababababababababababababababababababababababababab";

fn imap() -> (Session, Id) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    (s, a)
}

fn key(s: &mut Session, a: Id, always: bool) {
    s.run("account.setSigning", &json!({"account": a, "key": {"format": "smime", "fingerprint": FP, "label": "Ada"}, "always": always})).unwrap();
}

#[test]
fn a_message_sent_with_sign_on_carries_the_accounts_key() {
    let (mut s, a) = imap();
    key(&mut s, a, false);
    assert_eq!(s.mailbox.account(a).unwrap().signing.key.as_ref().unwrap().fingerprint, FP.to_ascii_uppercase());
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Signed", "account": a})).unwrap();
    let on = s.run("compose.sign", &json!({})).unwrap();
    assert_eq!(on["sign"], json!(true), "toggled on from the account's default, off");
    assert_eq!(on["key"], json!("Ada"));
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert_eq!(m.sign_with.unwrap().fingerprint, FP.to_ascii_uppercase());
}

#[test]
fn always_signs_and_sign_off_in_the_message_doesnt() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Unsigned", "account": a})).unwrap();
    assert_eq!(s.run("compose.sign", &json!({"value": false})).unwrap()["sign"], json!(false));
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.message(id).unwrap().sign_with.is_none());
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Signed", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.message(id).unwrap().sign_with.is_some(), "Always");
}

#[test]
fn sign_without_a_key_refuses_the_send_and_keeps_the_message() {
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "No key", "account": a})).unwrap();
    s.run("compose.sign", &json!({"value": true})).unwrap();
    let e = s.run("compose.send", &json!({})).unwrap_err().to_string();
    assert!(e.contains("choose the certificate"), "{e}");
    assert!(s.compose.is_some(), "the message is still being written");
}

#[test]
fn bad_keys_and_values_are_refused() {
    let (mut s, a) = imap();
    assert!(s.run("account.setSigning", &json!({"account": a, "key": {"format": "smime", "fingerprint": "not hex"}})).is_err());
    assert!(s.run("account.setSigning", &json!({"account": a, "key": {"format": "x509", "fingerprint": FP}})).is_err());
    assert!(s.run("account.setSigning", &json!({"account": a, "key": 7})).is_err());
    assert!(s.mailbox.account(a).unwrap().signing.key.is_none());
    s.run("mail.new", &json!({"account": a})).unwrap();
    assert!(s.run("compose.sign", &json!({"value": "yes"})).is_err());
}

#[test]
fn a_message_that_couldnt_be_signed_is_held_with_why() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![Unsigned { message: id, why: "the smartcard needs its PIN".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(a, FolderKind::Outbox));
    assert!(m.held.contains("PIN"), "{}", m.held);
    assert!(sync_request(&s, a).unwrap().outbox.iter().all(|m| m.id != id), "not sent again by itself");
}

#[test]
fn always_signs_what_goes_by_another_way_than_send() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    // Sent with Sign off, then put back in the Outbox and sent with Send Again (a meeting's
    // answer goes otherwise than with Send alike): Always signs it.
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Again", "account": a})).unwrap();
    s.run("compose.sign", &json!({"value": false})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.message_mut(id).unwrap().sign = None;
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_some(), "the account's Always");
    s.mailbox.message_mut(id).unwrap().sign = Some(false);
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_none(), "Sign off for that message");
}

#[test]
fn always_needs_a_key() {
    let (mut s, a) = imap();
    assert!(s.run("account.setSigning", &json!({"account": a, "always": true})).is_err());
    key(&mut s, a, true);
    assert!(s.run("account.setSigning", &json!({"account": a, "key": null})).is_err(), "not while Always is on");
    s.run("account.setSigning", &json!({"account": a, "key": null, "always": false})).unwrap();
}

/// Security review of #1036: a message held because it couldn't be signed is said among the
/// run's problems, not only in passing: the run's answer can't say all is well without it.
#[test]
fn a_message_held_unsigned_is_among_the_runs_problems() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![Unsigned { message: id, why: "the smartcard needs its PIN".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    let answer = s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    let errors = answer["errors"].as_array().unwrap();
    assert!(errors.iter().any(|e| e.as_str().is_some_and(|e| e.contains("Rota") && e.contains("PIN"))), "{answer}");
}

/// Security review of #1036: a message to be signed whose account has no key that can be used
/// (none, or one that can't be read from the file) is never handed out unsigned; it carries a
/// key nothing signs with, the run holds it with why, and Send Again doesn't send it unsigned
/// either.
#[test]
fn a_message_to_be_signed_without_a_usable_key_is_never_handed_out_unsigned() {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::signing::{AccountSigning, SigningKey};
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Unreadable key", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    // Queued with no record of what Send decided (as a meeting's answer is, #2168): the account's
    // setting as it is at the run holds.
    s.mailbox.message_mut(id).unwrap().unsigned_at_send = false;
    let unreadable = SigningKey { format: SignatureFormat::Smime, fingerprint: "not a fingerprint".into(), label: "Ada".into() };
    for (signing, sign) in [
        // Always, with a key the file has spoiled.
        (AccountSigning { key: Some(unreadable.clone()), always: true }, None),
        // Always, and no key at all (a file written by hand).
        (AccountSigning { key: None, always: true }, None),
        // Sign on for the message, and no key.
        (AccountSigning::default(), Some(true)),
    ] {
        s.mailbox.account_mut(a).unwrap().signing = signing.clone();
        s.mailbox.message_mut(id).unwrap().sign = sign;
        let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
        let key = m.sign_with.clone().expect("never handed out without a key to sign with");
        assert!(key.checked().is_none(), "{signing:?}: nothing can sign with it");
        assert!(mailcraft_mime_model::signature_missing(&m), "{signing:?}: every sending path refuses it");
    }
    // The host says it couldn't sign it: held with a notice.
    let unsigned = vec![Unsigned { message: id, why: crate::cmd::signing::NO_USABLE_KEY.into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email: email.clone(), unsigned: unsigned.clone(), ..Default::default() }}))
        .unwrap();
    assert!(s.mailbox.message(id).unwrap().held.contains("Digital Signatures"), "{}", s.mailbox.message(id).unwrap().held);
    assert!(sync_request(&s, a).unwrap().outbox.iter().all(|m| m.id != id), "held");
    // Send Again (#704): it goes out to be signed again, still not unsigned.
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_some_and(|k| k.checked().is_none()), "Send Again doesn't send it unsigned");
}

/// Review of #1036: a message held already (for another reason) that a run couldn't sign keeps
/// its reason, and the owner is still told it didn't go.
#[test]
fn a_message_held_already_that_couldnt_be_signed_is_still_said() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.message_mut(id).unwrap().held = "held before".into();
    let unsigned = vec![Unsigned { message: id, why: "the smartcard needs its PIN".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    let answer = s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().held, "held before");
    let errors = answer["errors"].as_array().unwrap();
    assert!(errors.iter().any(|e| e.as_str().is_some_and(|e| e.contains("Rota") && e.contains("PIN"))), "{answer}");
}

/// Review of #1036: a message held because its key couldn't sign goes with Send Again with the
/// key its account signs with now, and is still to be signed when the account has none.
#[test]
fn send_again_signs_with_the_key_chosen_since() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![Unsigned { message: id, why: "the smartcard isn't there".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    let other = "cd".repeat(32);
    s.run("account.setSigning", &json!({"account": a, "key": {"format": "smime", "fingerprint": other, "label": "Ada (new card)"}})).unwrap();
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert_eq!(m.sign_with.unwrap().fingerprint, other.to_ascii_uppercase());
    // No key now: still to be signed, with one nothing signs with.
    s.mailbox.message_mut(id).unwrap().held = "held again".into();
    s.mailbox.account_mut(a).unwrap().signing = Default::default();
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert_eq!(m.sign_with, Some(crate::cmd::signing::no_usable_key()));
}

/// A message with Sign on in the Outbox of an account that can't sign (a JMAP account's, moved
/// there from another): handed to its run as one to be signed with no usable key, so that the
/// run refuses it and holds it, never sending it unsigned.
#[test]
fn sign_on_in_an_account_that_cant_sign_is_never_offered_unsigned() {
    use mailcraft_model::{Account, AccountKind, JmapServer, Mailbox};
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let server = JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true };
    let jmap = mb.add_account(Account { email: "ada@jmap.example".into(), kind: AccountKind::Jmap, jmap: Some(server), ..Default::default() });
    let mut s = Session::new(mb);
    s.run("mail.new", &json!({"account": jmap, "to": "bo@example.org", "subject": "Moved in"})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.message_mut(id).unwrap().sign = Some(true);
    let request = crate::cmd::jmap_mail::jmap_mail_request(&s, jmap, true).unwrap();
    let up = request.sends.iter().find(|up| up.message == id).unwrap();
    let m = up.mime.as_ref().unwrap();
    assert!(m.sign_with.as_ref().is_some_and(|k| k.checked().is_none()), "to be signed, with no key that can sign");
    assert!(mailcraft_mime_model::signature_missing(m), "so every path that sends refuses it");
}

/// Review of #1036: a message held because it couldn't be signed keeps the requirement the run
/// acted on, though it was queued without one (moved into the Outbox, say): with Always turned
/// off and no key since, Send Again still doesn't let it go unsigned.
#[test]
fn a_message_held_unsigned_stays_to_be_signed_after_the_account_stops_signing() {
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Moved in", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.message(id).unwrap().sign_with.is_none(), "queued unsigned");
    // As one moved in carries: no record of what Send decided (#2168).
    s.mailbox.message_mut(id).unwrap().unsigned_at_send = false;
    key(&mut s, a, true);
    // The run signs it (Always) and can't.
    assert!(sync_request(&s, a).unwrap().outbox.iter().any(|m| m.id == id && m.sign_with.is_some()));
    let unsigned = vec![Unsigned { message: id, why: "the smartcard isn't there".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().sign_with.as_ref().map(|k| k.fingerprint.clone()), Some(FP.to_ascii_uppercase()));
    s.run("account.setSigning", &json!({"account": a, "key": null, "always": false})).unwrap();
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert_eq!(m.sign_with, Some(crate::cmd::signing::no_usable_key()), "still to be signed, with a key nothing signs with");
    assert!(mailcraft_mime_model::signature_missing(&m));

    // Sign off for a message: never given a requirement, held or not.
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Plain", "account": a})).unwrap();
    s.run("compose.sign", &json!({"value": false})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![Unsigned { message: id, why: "stray".into(), encrypting: false }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    assert!(s.mailbox.message(id).unwrap().sign_with.is_none());
}

/// #2168: what Send decided is what goes. A message sent unsigned (its account's Always add a
/// Digital signature off, Sign left alone) isn't signed because Always is turned on before
/// Send/Receive takes it from the Outbox: not in that session, nor once the mailbox has been
/// saved and opened again. Sign on in the message still wins over that record: never unsigned in
/// doubt.
#[test]
fn a_message_sent_unsigned_isnt_signed_when_always_is_turned_on_before_it_goes() {
    let (mut s, a) = imap();
    key(&mut s, a, false);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Plain", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    key(&mut s, a, true);
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_none(), "sent unsigned, it goes unsigned");
    // Saved and opened again, as a restart does.
    let dir = crate::import_pst_memory_tests::Temp::new("sign-decided-at-send");
    crate::store::save(&dir.mailbox(), &s.mailbox).unwrap();
    let mut back = Session::new(crate::store::open(&dir.mailbox()).unwrap().mailbox);
    assert!(back.mailbox.account(a).unwrap().signing.always);
    let m = sync_request(&back, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_none(), "still unsigned after a restart");
    // A file that says both Sign on and unsigned at Send: Sign on holds.
    let kept = back.mailbox.message_mut(id).unwrap();
    assert!(kept.unsigned_at_send, "the record is kept in the file");
    kept.sign = Some(true);
    let m = sync_request(&back, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert_eq!(m.sign_with.map(|k| k.fingerprint), Some(FP.to_ascii_uppercase()), "Sign on wins over the record");
}

/// #2168: so for a Microsoft account, whose run hands out its Outbox otherwise.
#[test]
fn a_microsoft_accounts_message_sent_unsigned_isnt_signed_when_always_is_turned_on() {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@contoso.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    key(&mut s, a, false);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Plain", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    key(&mut s, a, true);
    let up = crate::cmd::graph_send::sends(&s, a).into_iter().find(|up| up.message == id).unwrap();
    assert!(up.mime.as_ref().is_none_or(|m| m.sign_with.is_none()), "sent unsigned, it goes unsigned");
}

/// #2168: a message Send queued unsigned that its run holds (here as one it couldn't Encrypt)
/// isn't given a signing requirement by Always turned on since, and Send Again sends it
/// unsigned, as it was decided.
#[test]
fn a_message_sent_unsigned_and_held_isnt_signed_by_always_turned_on_since() {
    let (mut s, a) = imap();
    key(&mut s, a, false);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    key(&mut s, a, true);
    let unsigned = vec![Unsigned { message: id, why: "the key holder didn't answer".into(), encrypting: true }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty(), "held");
    assert!(m.sign_with.is_none(), "no signing requirement it didn't have");
    s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap();
    assert!(m.sign_with.is_none(), "Send Again sends it as Send decided");
}

/// #2168, the other way round (as before): what Send decided to sign, by Always or by Sign on,
/// goes signed though Always is turned off and the key taken away before it goes.
#[test]
fn a_message_sent_signed_stays_signed_when_always_is_turned_off_before_it_goes() {
    let (mut s, a) = imap();
    key(&mut s, a, true);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "By Always", "account": a})).unwrap();
    let by_always = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setSigning", &json!({"account": a, "always": false})).unwrap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "By Sign", "account": a})).unwrap();
    s.run("compose.sign", &json!({"value": true})).unwrap();
    let by_sign = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setSigning", &json!({"account": a, "key": null, "always": false})).unwrap();
    let outbox = sync_request(&s, a).unwrap().outbox;
    for id in [by_always, by_sign] {
        let m = outbox.iter().find(|m| m.id == id).unwrap();
        assert_eq!(m.sign_with.as_ref().map(|k| k.fingerprint.clone()), Some(FP.to_ascii_uppercase()), "{}", m.subject);
    }
}

/// #2168: a message in the Outbox that carries no record of what Send decided, as a build
/// before this one kept it, follows Always as it is when it goes, as before; so does one moved
/// out of the Outbox and back in, which Send Again sends.
#[test]
fn a_message_without_sends_decision_follows_always_when_it_goes() {
    let (mut s, a) = imap();
    key(&mut s, a, false);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Older", "account": a})).unwrap();
    let older = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    // As the file of a build before #2168 has it: the message, and nothing of Send's decision.
    let mut kept = serde_json::to_value(s.mailbox.message(older).unwrap()).unwrap();
    kept.as_object_mut().unwrap().remove("unsignedAtSend");
    *s.mailbox.message_mut(older).unwrap() = serde_json::from_value(kept).unwrap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Moved", "account": a})).unwrap();
    let moved = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let (inbox, outbox) = (s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap(), s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap());
    s.run("mail.move", &json!({"ids": [moved], "folder": inbox})).unwrap();
    s.run("mail.move", &json!({"ids": [moved], "folder": outbox})).unwrap();
    s.run("mail.sendAgain", &json!({"id": moved})).unwrap();
    key(&mut s, a, true);
    let queue = sync_request(&s, a).unwrap().outbox;
    for id in [older, moved] {
        let m = queue.iter().find(|m| m.id == id).unwrap();
        assert!(m.sign_with.is_some(), "{}: the account's Always", m.subject);
    }
}

/// What #2168 leaves as it was: mail queued otherwise than by Send (a meeting's answer, an item
/// of a calendar kept here forwarded as mail; so too a reaction and an unsubscribe by mail) gets
/// no decision when it is queued, neither a key nor the record Send makes, so it still follows
/// Always as it is when it goes. This pins only that the record is Send's alone; deciding these
/// when they are queued would be a change of its own, and would change this test.
#[test]
fn mail_queued_otherwise_than_by_send_still_follows_always_as_it_is_when_it_goes() {
    use mailcraft_model::{Address, Attachment, Message};
    let now = 1_791_993_600; // Wednesday 2026-10-14, 16:00 UTC.
    let mut s = Session::at(crate::sample::mailbox(now, 0), now, 0);
    let review = s.mailbox.events.values().find(|e| e.title.starts_with("Design review")).map(|e| e.id).unwrap();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    key(&mut s, a, false);
    // Bo's invitation to a meeting tomorrow, answered by mail.
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:uid-rota\r\nSUMMARY:Rota\r\n\
               DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\nORGANIZER;CN=Bo Marsh:mailto:bo@lumen.example\r\n\
               ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;CN=Ada:mailto:ada@mail.example\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let invitation = s
        .mailbox
        .add_message(Message {
            folder: s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap(),
            message_id: "rota@lumen.example".into(),
            from: Address::new("Bo Marsh", "bo@lumen.example"),
            to: vec![Address::new("Ada", "ada@mail.example")],
            subject: "Rota".into(),
            attachments: vec![Attachment::new("invite.ics", "text/calendar", ics.as_bytes().to_vec())],
            ..Default::default()
        })
        .unwrap();
    s.run("calendar.respond", &json!({"message": invitation, "response": "accept", "send": true})).unwrap();
    s.run("calendar.forward", &json!({"id": review, "to": "dana@lumen.example", "send": true})).unwrap();
    key(&mut s, a, true);
    let outbox = sync_request(&s, a).unwrap().outbox;
    assert_eq!(outbox.len(), 2, "the answer and the forward");
    for m in &outbox {
        assert!(m.sign_with.is_some(), "{}: the account's Always", m.subject);
    }
}

/// #2168: a message Send queued, taken back to be written again (Undo Send, Cancel Send, Open
/// Draft), has Sign as the owner left it: not the decision made at that Send. Left alone, it
/// follows the account's Always again, and the next Send decides.
#[test]
fn a_message_taken_back_from_the_outbox_has_sign_as_the_owner_left_it() {
    let (mut s, a) = imap();
    key(&mut s, a, false);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Again", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.run("mail.editDraft", &json!({"id": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().sign, None, "left to the account's setting");
    key(&mut s, a, true);
    let again = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = sync_request(&s, a).unwrap().outbox.into_iter().find(|m| m.id == again).unwrap();
    assert!(m.sign_with.is_some(), "Always, as it is at this Send");
}
