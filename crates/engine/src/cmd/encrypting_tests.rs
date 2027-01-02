// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #30 part 7: Encrypt in a message being written, an account's Encrypt when every recipient has a
//! key, the stop when one has none, the sign-then-encrypt choice of form, drafts that stay on this
//! computer, and what an agent may do. Invented people; the keys are made in the S/MIME and
//! OpenPGP crates' tests (`testdata/`) and imported as the owner would.

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::public_keys::{KeySource, PublicKey};
use mailcraft_model::signing::Unsigned;
use mailcraft_model::sync::SyncResult;
use mailcraft_model::{FolderKind, Id, Message, Original};
use serde_json::{Value, json};

use crate::Session;
use crate::agent::{self, Access};
use crate::cmd::account::sync_request;
use crate::cmd::encrypting::{NotSealed, OwnKey, Will, addresses_of, plan, will_encrypt};

/// After the keys were made, before they expire (2030).
const NOW: i64 = 1_900_000_000;
const SMIME_MAYA: &[u8] = include_bytes!("../../../smime/testdata/maya.enc.der");
const SMIME_OWNER: &[u8] = include_bytes!("../../../smime/testdata/owner.enc.der");
const SMIME_KIT: &[u8] = include_bytes!("../../../smime/testdata/kit.enc.der");
const PGP_MAYA: &str = include_str!("../../../openpgp/testdata/maya.enc.asc");
const PGP_OWNER: &str = include_str!("../../../openpgp/testdata/owner.enc.asc");
const SIGN_FP: &str = "abababababababababababababababababababababababababababababababab";

fn b64(bytes: &[u8]) -> String {
    mailcraft_charset::base64::STANDARD.encode(bytes)
}

fn imap() -> (Session, Id) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    (s, a)
}

fn import(s: &mut Session, data: &[u8]) {
    s.run("keys.import", &json!({"data": b64(data)})).unwrap();
}

/// The owner's own key, said to be for their address: with none given it would wait for their word.
fn import_own(s: &mut Session, data: &[u8]) {
    s.run("keys.import", &json!({"data": b64(data), "address": "ada@mail.example"})).unwrap();
}

fn write(s: &mut Session, a: Id, to: &str) {
    s.run("mail.new", &json!({"to": to, "subject": "Rota", "account": a})).unwrap();
}

fn sign_key(s: &mut Session, a: Id, format: &str) {
    s.run("account.setSigning", &json!({"account": a, "key": {"format": format, "fingerprint": SIGN_FP, "label": "Ada"}})).unwrap();
}

fn outbox_message(s: &Session, a: Id, id: Id) -> Message {
    sync_request(s, a).unwrap().outbox.into_iter().find(|m| m.id == id).unwrap()
}

#[test]
fn a_message_sent_with_encrypt_on_carries_every_recipients_key_and_the_owners() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    write(&mut s, a, "maya@lumen.example");
    let on = s.run("compose.encrypt", &json!({})).unwrap();
    assert_eq!(on["encrypt"], json!(true), "toggled on from the account's default, off");
    assert_eq!(on["form"], json!("smime"));
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = outbox_message(&s, a, id);
    let to = m.encrypt_with.expect("encrypted at Send");
    assert_eq!(to.format, SignatureFormat::Smime);
    let named: Vec<(&str, bool)> = to.recipients.iter().map(|r| (r.address.as_str(), r.own)).collect();
    assert_eq!(named, [("maya@lumen.example", false), ("ada@mail.example", true)]);
    assert_eq!(to.recipients[0].key.as_slice(), SMIME_MAYA);
    assert!(!to.own_wanted(), "the store had the owner's own key");
    assert!(m.sign_with.is_none());
}

#[test]
fn without_the_owners_own_key_in_the_store_the_host_is_told_to_find_it() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let to = outbox_message(&s, a, id).encrypt_with.unwrap();
    assert!(to.own_wanted());
    assert_eq!(to.own_address, "ada@mail.example");
}

#[test]
fn a_recipient_without_a_key_stops_the_send_and_is_named() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example; kit@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let e = s.run("compose.send", &json!({})).unwrap_err().to_string();
    assert!(e.contains("kit@lumen.example") && !e.contains("maya@lumen.example"), "{e}");
    assert!(e.contains("send it unencrypted"), "{e}");
    assert!(s.compose.is_some(), "the message is still being written");
    assert!(sync_request(&s, a).unwrap().outbox.is_empty(), "nothing was queued");
    // The answer of Encrypt itself names them too, for whoever is asking.
    let on = s.run("compose.encrypt", &json!({"value": true})).unwrap();
    assert_eq!(on["missing"], json!(["kit@lumen.example"]));
    // Remove takes them off, and the message then goes.
    assert_eq!(s.run("compose.removeRecipients", &json!({"addresses": ["KIT@lumen.example"]})).unwrap()["removed"], json!(1));
    assert_eq!(s.compose.as_ref().unwrap().to, "maya@lumen.example");
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(outbox_message(&s, a, id).encrypt_with.is_some());
}

#[test]
fn sending_unencrypted_is_encrypt_turned_off_for_that_message() {
    let (mut s, a) = imap();
    write(&mut s, a, "kit@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    assert!(s.run("compose.send", &json!({})).is_err());
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = outbox_message(&s, a, id);
    assert!(m.encrypt_with.is_none());
    assert_eq!(m.encrypt, Some(false));
}

#[test]
fn encrypt_not_asked_for_changes_nothing() {
    let (mut s, a) = imap();
    write(&mut s, a, "kit@lumen.example");
    assert_eq!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Clear);
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = outbox_message(&s, a, id);
    assert!(m.encrypt_with.is_none() && m.encrypt.is_none());
}

#[test]
fn the_account_that_encrypts_when_it_can_encrypts_only_when_it_can() {
    let (mut s, a) = imap();
    assert!(!s.mailbox.account(a).unwrap().encryption.when_possible, "off by default");
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    // Every recipient has a key: encrypted.
    write(&mut s, a, "maya@lumen.example");
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(outbox_message(&s, a, id).encrypt_with.is_some());
    // One has none: it goes as it is, and isn't stopped (that is what the setting says).
    write(&mut s, a, "maya@lumen.example; kit@lumen.example");
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(outbox_message(&s, a, id).encrypt_with.is_none());
    // The owner turned Encrypt off for a message: not encrypted whatever the keys.
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(outbox_message(&s, a, id).encrypt_with.is_none());
    // And the open message follows a change of the setting meanwhile (R16a).
    write(&mut s, a, "maya@lumen.example");
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }));
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": false})).unwrap();
    assert_eq!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Clear);
    // The toggle goes the other way round from what it would be: off, when the account encrypts.
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    assert_eq!(s.run("compose.encrypt", &json!({})).unwrap()["encrypt"], json!(false));
    // One that goes in the clear for a recipient's missing key is turned on by the toggle (from
    // how it would go, not from the setting alone: CodeRabbit on #1116).
    write(&mut s, a, "maya@lumen.example; kit@lumen.example");
    assert_eq!(s.run("compose.encrypt", &json!({})).unwrap()["encrypt"], json!(true));
}

/// CodeRabbit on #1116: under an account's Encrypt when every recipient has a key, a message past
/// a limit of what is Encrypted, every recipient keyed, is refused (never sent in the clear for
/// the limit alone), and its draft stays on this computer; one with a recipient without a key
/// goes as before.
#[test]
fn a_message_past_an_encryption_limit_is_refused_not_sent_clear() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    let maya = s.mailbox.public_keys.of("maya@lumen.example").first().cloned().unwrap();
    let blind: Vec<String> = (0..=mailcraft_model::encrypting::MAX_BLIND).map(|n| format!("r{n}@lumen.example")).collect();
    for b in &blind {
        s.mailbox.public_keys.add(b, maya.clone());
    }
    write(&mut s, a, "maya@lumen.example");
    s.compose.as_mut().unwrap().bcc = blind.join("; ");
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Refused(_)));
    assert!(crate::cmd::encrypting::keeps_draft_here(&s, s.compose.as_ref().unwrap()));
    assert!(s.run("compose.send", &json!({})).is_err(), "refused, not sent in the clear");
    // The same draft past the limit, one Bcc recipient's key taken away: it goes unencrypted under
    // the setting, as any message with a recipient without a key, and isn't kept here (CodeRabbit
    // on #1116: the keys are read, not the draft refused for its size alone).
    s.mailbox.public_keys.remove("r0@lumen.example", &maya.fingerprint);
    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
    assert!(matches!(&will, Will::ClearBecause { addresses } if addresses == &["r0@lumen.example"]), "{will:?}");
    assert!(!crate::cmd::encrypting::keeps_draft_here(&s, s.compose.as_ref().unwrap()));
}

#[test]
fn the_form_follows_the_key_it_is_signed_with_and_the_keys_the_recipients_have() {
    let (mut s, a) = imap();
    // Maya has an OpenPGP key only; Kit an S/MIME certificate only.
    import(&mut s, PGP_MAYA.as_bytes());
    import(&mut s, SMIME_KIT);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.format, SignatureFormat::OpenPgp, "the form every recipient has a key for");
    // Signed with an S/MIME key, the signed part goes inside: it is encrypted as S/MIME, and
    // Maya's OpenPGP key isn't one it can use.
    sign_key(&mut s, a, "smime");
    s.run("compose.sign", &json!({"value": true})).unwrap();
    assert_eq!(
        will_encrypt(&s, s.compose.as_ref().unwrap()),
        Will::Missing { format: SignatureFormat::Smime, addresses: vec!["maya@lumen.example".to_string()] }
    );
    // Both recipients: whichever form the signature is in is the form it is encrypted in.
    s.run("compose.set", &json!({"to": "kit@lumen.example"})).unwrap();
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.format, SignatureFormat::Smime);
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = outbox_message(&s, a, id);
    assert!(m.sign_with.is_some() && m.encrypt_with.is_some(), "sign, then encrypt");
}

/// CodeRabbit on #1116: a message to the owner alone, whose own key is kept as OpenPGP only, is
/// Encrypted with it, not planned as S/MIME with no key at all.
#[test]
fn a_message_to_the_owner_alone_uses_the_form_their_key_is_in() {
    let (mut s, a) = imap();
    import_own(&mut s, PGP_OWNER.as_bytes());
    write(&mut s, a, "ada@mail.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
    let Will::Encrypted { to, .. } = will else { panic!("{will:?}") };
    assert_eq!(to.format, SignatureFormat::OpenPgp);
    assert_eq!(to.recipients.iter().map(|r| (r.address.as_str(), r.own)).collect::<Vec<_>>(), [("ada@mail.example", true)]);
}

#[test]
fn openpgp_keys_are_encrypted_to_with_the_owners_own() {
    let (mut s, a) = imap();
    import(&mut s, PGP_MAYA.as_bytes());
    import_own(&mut s, PGP_OWNER.as_bytes());
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let to = outbox_message(&s, a, id).encrypt_with.unwrap();
    assert_eq!(to.format, SignatureFormat::OpenPgp);
    assert_eq!(
        to.recipients.iter().map(|r| (r.address.as_str(), r.own)).collect::<Vec<_>>(),
        [("maya@lumen.example", false), ("ada@mail.example", true)]
    );
}

#[test]
fn a_key_the_owner_imported_is_used_before_one_that_only_came_with_mail() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    // Another certificate for Maya's address that only arrived with a message, newer.
    let collected = PublicKey {
        format: SignatureFormat::Smime,
        data: std::sync::Arc::new(SMIME_KIT.to_vec()),
        fingerprint: "AA".repeat(32),
        not_after: 0,
        seen: NOW,
        verified: false,
        source: KeySource::Collected,
    };
    assert!(s.mailbox.public_keys.add("maya@lumen.example", collected));
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { to, unverified, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.recipients[0].key.as_slice(), SMIME_MAYA, "the imported one");
    assert!(unverified.is_empty());
    // With only the collected one, it is used and said not to be the owner's.
    s.run("keys.remove", &json!({"address": "maya@lumen.example", "fingerprint": s.mailbox.public_keys.of("maya@lumen.example").iter().find(|k| k.is_owners()).unwrap().fingerprint})).unwrap();
    let Will::Encrypted { to, unverified, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.recipients[0].key.as_slice(), SMIME_KIT);
    assert_eq!(unverified, ["maya@lumen.example"]);
}

/// CodeRabbit on #1116: a key that expires within the hour is no key from its last second on,
/// asked earlier in the same hour or not.
#[test]
fn a_key_is_no_key_from_the_second_it_expires() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    let ends = mailcraft_smime::import::certificate_info(SMIME_MAYA).unwrap().not_after;
    // Its last second (valid through it, RFC 5280 §4.1.2.5), and the next, in one hour.
    let before = ends;
    let after = ends + 1;
    assert_eq!(before.div_euclid(3_600), after.div_euclid(3_600), "within one hour");
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    s.clock.now = Some(before);
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }));
    s.clock.now = Some(after);
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Missing { .. }));
    // Asked for each second as it is, whichever order the clock goes in (CodeRabbit on #1116).
    for (at, ok) in [(before - 1800, true), (after, false), (before, true), (after + 60, false), (before - 1, true)] {
        s.clock.now = Some(at);
        assert_eq!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }), ok, "at {at}");
    }
}

#[test]
fn a_key_that_cant_be_encrypted_to_is_no_key() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    // After the certificate expired (2060).
    s.clock.now = Some(3_000_000_000);
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Missing { .. }));
    // A key kept that isn't a key at all.
    let junk = PublicKey {
        format: SignatureFormat::OpenPgp,
        data: std::sync::Arc::new(b"not a key".to_vec()),
        fingerprint: "CC".repeat(20),
        not_after: 0,
        seen: NOW,
        verified: false,
        source: KeySource::Imported,
    };
    s.clock.now = Some(NOW);
    s.mailbox.public_keys.add("maya@lumen.example", junk);
    s.run("keys.remove", &json!({"address": "maya@lumen.example", "fingerprint": s.mailbox.public_keys.of("maya@lumen.example").iter().find(|k| k.format == SignatureFormat::Smime).unwrap().fingerprint})).unwrap();
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Missing { .. }));
}

#[test]
fn too_many_recipients_are_refused_when_asked_and_ignored_when_not() {
    let (mut s, a) = imap();
    let many: Vec<String> = (0..250).map(|i| format!("p{i}@lumen.example")).collect();
    assert!(matches!(plan(&s.mailbox, s.mailbox.account(a).unwrap(), &many, None, Some(true), NOW), Will::Refused(_)));
    // Under the account's setting (on), a recipient without a key: in the clear, as ever, and why.
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    let account = s.mailbox.account(a).unwrap();
    assert!(matches!(plan(&s.mailbox, account, &many, None, None, NOW), Will::ClearBecause { addresses } if addresses.len() == 250));
}

#[test]
fn a_message_to_the_owner_alone_with_no_key_of_theirs_kept_has_no_key() {
    let (mut s, a) = imap();
    let own = vec![s.mailbox.account(a).unwrap().email.to_lowercase()];
    assert!(
        matches!(plan(&s.mailbox, s.mailbox.account(a).unwrap(), &own, None, Some(true), NOW), Will::Missing { addresses, .. } if addresses == own)
    );
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    assert!(matches!(plan(&s.mailbox, s.mailbox.account(a).unwrap(), &own, None, None, NOW), Will::ClearBecause { addresses } if addresses == own));
}

#[test]
fn an_account_that_sends_nothing_from_here_cant_encrypt() {
    let (mut s, a) = imap();
    s.mailbox.account_mut(a).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    assert!(s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).is_err());
    let (mut s, _) = imap();
    assert!(s.run("account.setEncryption", &json!({"account": 999, "whenPossible": true})).is_err());
    assert!(s.run("account.setEncryption", &json!({"whenPossible": true})).is_err());
    assert!(s.run("account.setEncryption", &json!({"account": 1, "whenPossible": "yes"})).is_err());
}

#[test]
fn hostile_params_are_refused() {
    let (mut s, a) = imap();
    write(&mut s, a, "kit@lumen.example");
    for junk in [json!({"value": "yes"}), json!({"value": 1}), json!({"extra": true}), json!([1]), json!("x")] {
        assert!(s.run("compose.encrypt", &junk).is_err(), "{junk}");
    }
    for junk in [
        json!({}),
        json!({"addresses": 3}),
        json!({"addresses": [1]}),
        json!({"addresses": "kit@lumen.example"}),
        json!({"addresses": vec!["a"; 1001]}),
    ] {
        assert!(s.run("compose.removeRecipients", &junk).is_err(), "{junk}");
    }
    assert_eq!(s.compose.as_ref().unwrap().to, "kit@lumen.example");
    // Without a message being written, nothing.
    s.run("compose.discard", &json!({})).ok();
    s.compose = None;
    assert!(s.run("compose.encrypt", &json!({})).is_err());
}

#[test]
fn a_draft_with_encrypt_on_stays_on_this_computer() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    // A draft as it always was: put on the server by the next run.
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Plain", "account": a})).unwrap();
    let plain = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert!(!s.mailbox.message(plain).unwrap().local_only);
    assert!(s.mailbox.message(plain).unwrap().server_draft.as_ref().is_some_and(|d| d.pending));
    assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 1);
    s.run("compose.close", &json!({})).unwrap();
    // One with Encrypt on never is.
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Secret", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let secret = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let m = s.mailbox.message(secret).unwrap();
    assert!(m.local_only && m.server_draft.is_none() && m.encrypt == Some(true));
    assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 1, "only the other one waits");
    let (ups, count) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
    assert_eq!((ups.iter().map(|u| u.message).collect::<Vec<_>>(), count), (vec![plain], 1));
    // Saved again after turning Encrypt off: it may go up.
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    let again = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert_eq!(again, secret);
    assert!(!s.mailbox.message(again).unwrap().local_only);
    assert!(s.mailbox.message(again).unwrap().server_draft.as_ref().is_some_and(|d| d.pending));
    // Reopened, a draft is still to be Encrypted.
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    s.run("compose.close", &json!({})).unwrap();
    s.run("mail.editDraft", &json!({"id": secret})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
}

#[test]
fn an_account_that_encrypts_when_it_can_keeps_the_drafts_it_would_encrypt_here_too() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Quiet", "account": a})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert!(s.mailbox.message(id).unwrap().local_only, "it would be encrypted at Send");
    // One that wouldn't be (a recipient with no key) isn't kept back.
    s.run("compose.set", &json!({"to": "kit@lumen.example"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().local_only);
}

#[test]
fn a_reply_to_an_encrypted_message_is_encrypted_by_default() {
    let (mut s, a) = imap();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let body = mailcraft_mime::multipart_encrypted(b"-----BEGIN PGP MESSAGE-----\n\nwcBMA0hQ\n=abcd\n-----END PGP MESSAGE-----\n").unwrap();
    let mut m = Message {
        account: a,
        folder: inbox,
        from: mailcraft_model::Address::new("Kit", "kit@lumen.example"),
        to: vec![mailcraft_model::Address::new("Ada", "ada@mail.example")],
        subject: "Secret".into(),
        message_id: "secret@lumen.example".into(),
        original: Original::new(body),
        ..Default::default()
    };
    m.body.text = "(encrypted)".into();
    let id = s.mailbox.add_message(m).unwrap();
    s.run("mail.select", &json!({"id": id})).unwrap();
    s.run("mail.reply", &json!({})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
    // The owner may turn it off. A forward of it begins with it on too.
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(false));
    s.run("compose.discard", &json!({})).ok();
    s.compose = None;
    s.run("mail.forward", &json!({"id": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
    // So does a forward of it as an attachment (CodeRabbit on #1116).
    s.compose = None;
    s.run("mail.forwardAsAttachment", &json!({"id": id})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
    // A reply to a plain message doesn't.
    s.compose = None;
    let plain = s
        .mailbox
        .add_message(Message { account: a, folder: inbox, subject: "Hi".into(), message_id: "hi@lumen.example".into(), ..Default::default() })
        .unwrap();
    s.run("mail.reply", &json!({"id": plain})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, None);
}

#[test]
fn a_message_that_arrives_in_the_outbox_otherwise_is_still_encrypted_or_held_back() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let queued = |s: &mut Session, to: &str, encrypt: Option<bool>| {
        let m = Message {
            account: a,
            folder: outbox,
            subject: "Again".into(),
            to: vec![mailcraft_model::Address::new("", to)],
            message_id: format!("{to}@mail.example"),
            encrypt,
            ..Default::default()
        };
        s.mailbox.add_message(m).unwrap()
    };
    // Account default, all keys: encrypted (recorded so at the run's start, #2425).
    let one = queued(&mut s, "maya@lumen.example", None);
    crate::cmd::graph_send::hold_kept_encrypted(&mut s, a);
    assert!(outbox_message(&s, a, one).encrypt_with.is_some());
    // Account default, a key missing: as it is.
    let two = queued(&mut s, "kit@lumen.example", None);
    let m = outbox_message(&s, a, two);
    assert!(m.encrypt_with.is_none() && !mailcraft_mime_model::encryption_missing(&m));
    // Asked for, a key missing: nothing decides what it is encrypted to, and no path sends it.
    let three = queued(&mut s, "kit@lumen.example", Some(true));
    let m = outbox_message(&s, a, three);
    assert!(m.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&m));
    // Account default, every recipient keyed, past the Bcc limit: refused, so no path sends it
    // in the clear (CodeRabbit on #1116).
    let maya = s.mailbox.public_keys.of("maya@lumen.example").first().cloned().unwrap();
    let four = queued(&mut s, "maya@lumen.example", None);
    let blind: Vec<_> = (0..=mailcraft_model::encrypting::MAX_BLIND).map(|n| format!("r{n}@lumen.example")).collect();
    for b in &blind {
        s.mailbox.public_keys.add(b, maya.clone());
    }
    s.mailbox.message_mut(four).unwrap().bcc = blind.iter().map(|b| mailcraft_model::Address::new("", b)).collect();
    let m = outbox_message(&s, a, four);
    assert!(m.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn a_message_that_couldnt_be_encrypted_is_held_with_why() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![Unsigned { message: id, why: "none of your own keys could be found".into(), encrypting: true }];
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, unsigned, ..Default::default() }})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(a, FolderKind::Outbox));
    assert!(m.held.starts_with("It couldn't be Encrypted: none of your own keys"), "{}", m.held);
    assert!(sync_request(&s, a).unwrap().outbox.iter().all(|m| m.id != id), "not sent again by itself");
}

#[test]
fn what_was_sent_is_no_longer_to_be_encrypted() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.message(id).unwrap().encrypt_with.is_some());
    // (What the host hands back of what it went as.)
    s.mailbox.message(id).unwrap().sealed.put(Original::new(mailcraft_mime::smime_enveloped(b"0\x03\x02\x01\x01").unwrap()).unwrap());
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: vec![id], ..Default::default() }})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(a, FolderKind::Sent));
    assert!(m.encrypt_with.is_none(), "its encrypted copy is the server's");
}

#[test]
fn recipients_are_each_counted_once_and_only_when_they_are_addresses() {
    use mailcraft_model::Address;
    let to = vec![Address::new("", "Kit@Lumen.Example"), Address::new("", "not an address")];
    let cc = vec![Address::new("", "kit@lumen.example"), Address::new("", "maya@lumen.example")];
    assert_eq!(addresses_of(&[&to, &cc, &[]]), ["kit@lumen.example", "maya@lumen.example"]);
}

#[test]
fn an_agent_may_turn_encrypt_on_and_never_off() {
    let (mut s, a) = imap();
    write(&mut s, a, "kit@lumen.example");
    let class = |s: &Session, id: &str, params: Value| agent::classify(s, id, &params);
    assert_eq!(class(&s, "compose.encrypt", json!({"value": true})), Access::Safe);
    // Off, and the toggle (which may turn it off): the owner's choice alone.
    assert_eq!(class(&s, "compose.encrypt", json!({"value": false})), Access::Never);
    assert_eq!(class(&s, "compose.encrypt", json!({})), Access::Never);
    assert_eq!(class(&s, "compose.encrypt", json!({"value": "true"})), Access::Never);
    // Taking recipients off is as writing the To line; an account's setting is the owner's.
    assert_eq!(class(&s, "compose.removeRecipients", json!({"addresses": ["kit@lumen.example"]})), Access::Safe);
    assert_eq!(class(&s, "account.setEncryption", json!({"account": a, "whenPossible": true})), Access::Never);
}

/// A key as a message that arrived brought it, for `address`: collected, never vouched for.
fn collected(s: &mut Session, address: &str, der: &[u8], fingerprint: &str, seen: i64) {
    let key = PublicKey {
        format: SignatureFormat::Smime,
        data: std::sync::Arc::new(der.to_vec()),
        fingerprint: fingerprint.to_string(),
        not_after: 0,
        seen,
        verified: false,
        source: KeySource::Collected,
    };
    assert!(s.mailbox.public_keys.add(address, key));
}

#[test]
fn a_key_that_only_arrived_with_mail_is_never_the_owners_own() {
    // A forged message for the owner's own address brought a key; it is never encrypted to as the
    // owner's, and the host is told to find the real one.
    let (mut s, a) = imap();
    s.sealer = Some(std::sync::Arc::new(TestSealer));
    import(&mut s, SMIME_MAYA);
    collected(&mut s, "ada@mail.example", SMIME_KIT, &"AB".repeat(32), NOW);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert!(to.own_wanted(), "the host finds the owner's own key: {to:?}");
    assert!(to.recipients.iter().all(|r| r.key.as_slice() != SMIME_KIT));
    // Writing to oneself is no different: the collected key isn't the recipient's either.
    s.run("compose.discard", &json!({})).ok();
    s.compose = None;
    write(&mut s, a, "ada@mail.example; maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert!(to.own_wanted());
    // One the owner imported for it is theirs.
    import_own(&mut s, SMIME_OWNER);
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert!(!to.own_wanted());
    assert!(to.recipients.iter().any(|r| r.own && r.key.as_slice() == SMIME_OWNER));
}

#[test]
fn several_keys_that_came_with_mail_stop_the_send_until_the_owner_says_which() {
    let (mut s, a) = imap();
    collected(&mut s, "maya@lumen.example", SMIME_MAYA, &"11".repeat(32), NOW - 100);
    // A second, different key, and the newer one: that never decides.
    collected(&mut s, "maya@lumen.example", SMIME_KIT, &"22".repeat(32), NOW);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Conflict { conflicts, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("a conflict") };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].address, "maya@lumen.example");
    assert_eq!(conflicts[0].candidates.len(), 2);
    // Send is refused and says so; an agent has nothing to answer it with.
    let e = s.run("compose.send", &json!({})).unwrap_err().to_string();
    assert!(e.contains("maya@lumen.example") && e.contains("is known to be theirs"), "{e}");
    assert!(s.compose.is_some());
    // The answer is the owner's, in the window: that key is theirs from then on.
    s.run("keys.confirm", &json!({"address": "maya@lumen.example", "format": "smime", "fingerprint": "11".repeat(32)})).unwrap();
    let Will::Encrypted { to, unverified, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.recipients[0].key.as_slice(), SMIME_MAYA);
    assert!(unverified.is_empty(), "chosen keys are the owner's");
    // A third key that arrives later doesn't take its place.
    collected(&mut s, "maya@lumen.example", SMIME_OWNER, &"33".repeat(32), NOW + 1);
    let Will::Encrypted { to, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(to.recipients[0].key.as_slice(), SMIME_MAYA);
    // And no agent says it.
    let v = json!({"address": "maya@lumen.example", "format": "smime", "fingerprint": "33".repeat(32)});
    assert_eq!(crate::agent::classify(&s, "keys.confirm", &v), crate::agent::Access::Never);
}

#[test]
fn an_account_that_encrypts_when_it_can_says_why_a_message_goes_unencrypted() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example; kit@lumen.example");
    // (No choice made: the account's setting holds, and a recipient has no key.)
    assert_eq!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::ClearBecause { addresses: vec!["kit@lumen.example".to_string()] });
    // Several keys for a recipient stop Send, as under Encrypt asked for: never a message in the clear
    // because one forged message made a second key.
    collected(&mut s, "kit@lumen.example", SMIME_KIT, &"44".repeat(32), NOW);
    collected(&mut s, "kit@lumen.example", SMIME_OWNER, &"55".repeat(32), NOW);
    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
    assert!(matches!(&will, Will::Conflict { conflicts, .. } if conflicts[0].address == "kit@lumen.example"), "{will:?}");
    assert!(s.run("compose.send", &json!({})).is_err(), "Send stops");
    // (And one already queued is held, not sent as it was.)
    let queued = crate::cmd::encrypting::decided(
        &s.mailbox,
        Message { account: a, to: vec![mailcraft_model::Address::new("", "kit@lumen.example")], ..Default::default() },
        NOW,
    );
    assert!(queued.encrypt == Some(true) && queued.encrypt_with.is_none() && mailcraft_mime_model::encryption_missing(&queued));
}

#[test]
fn what_a_waiting_message_is_encrypted_to_is_worked_out_again_from_the_keys_kept_now() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let before = outbox_message(&s, a, id);
    assert_eq!(before.encrypt, Some(true), "decided at Send, whatever the account says later");
    assert!(before.encrypt_with.is_some());
    // The owner removes Maya's key (a forged one found out, say) and sends it again: the key
    // removed is not the one it is encrypted to.
    let removed = s.mailbox.public_keys.of("maya@lumen.example")[0].fingerprint.clone();
    s.run("keys.remove", &json!({"address": "maya@lumen.example", "fingerprint": removed})).unwrap();
    let after = outbox_message(&s, a, id);
    assert!(after.encrypt_with.is_none(), "no key now");
    assert!(mailcraft_mime_model::encryption_missing(&after), "so it is held, never sent in the clear");
    // The account's setting turned off meanwhile doesn't make a decided message clear either.
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": false})).unwrap();
    assert!(mailcraft_mime_model::encryption_missing(&outbox_message(&s, a, id)));
}

#[test]
fn bcc_recipients_are_encrypted_for_apart_and_are_not_in_the_others_keys() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import(&mut s, SMIME_KIT);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "bcc": "kit@lumen.example", "subject": "Rota", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { to, blind, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert_eq!(blind, ["kit@lumen.example"]);
    assert!(to.recipients.iter().any(|r| r.address == "kit@lumen.example"), "their key is kept for their own message");
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = outbox_message(&s, a, id);
    assert_eq!(m.blind_addresses(), ["kit@lumen.example"]);
    // Until the host has made their message, it isn't Encrypted: it is held, never sent as one.
    assert!(mailcraft_mime_model::encryption_missing(&m));
    // Someone on To and Bcc is known to the others and gets no message of their own.
    s.run("mail.new", &json!({"to": "maya@lumen.example", "bcc": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let Will::Encrypted { blind, .. } = will_encrypt(&s, s.compose.as_ref().unwrap()) else { panic!("encrypted") };
    assert!(blind.is_empty());
}

#[test]
fn too_many_bcc_recipients_are_refused() {
    let (s, a) = imap();
    let account = s.mailbox.account(a).unwrap();
    let many: Vec<String> = (0..60).map(|i| format!("p{i}@lumen.example")).collect();
    assert!(matches!(
        crate::cmd::encrypting::plan_with(&s.mailbox, account, &many, &many, None, Some(true), NOW, None, &|_, _| OwnKey::NotFound),
        Will::Refused(_)
    ));
}

/// What the desktop program does for a draft: Encrypts it to the owner's own key (here the
/// certificate of the tests' owner, and a fixed fill for the random numbers).
struct TestSealer;

impl crate::cmd::encrypting::Sealer for TestSealer {
    fn seal(&self, format: SignatureFormat, _: &str, entity: &[u8], now: i64) -> Result<Vec<u8>, NotSealed> {
        if format != SignatureFormat::Smime {
            return Err("no key of yours for that".into());
        }
        let request = mailcraft_smime::EncryptRequest { content: entity, recipients: &[SMIME_OWNER.to_vec()], now };
        let der = mailcraft_smime::encrypt(&request, &mut |b: &mut [u8]| {
            b.fill(7);
            true
        })
        .map_err(|e| e.to_string())?;
        mailcraft_mime::smime_enveloped(&der).map_err(|e| e.to_string().into())
    }
    fn finds_own_key(&self, format: SignatureFormat, _: &str, _: i64) -> OwnKey {
        if format == SignatureFormat::Smime { OwnKey::Found } else { OwnKey::NotFound }
    }
}

#[test]
fn a_draft_with_encrypt_on_is_kept_encrypted_and_waits_for_decrypting_to_be_opened() {
    let (mut s, a) = imap();
    s.sealer = Some(std::sync::Arc::new(TestSealer));
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Secret", "body": "The vault code is 4417.", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.sealed_draft && m.local_only && m.draft);
    assert!(m.original_bytes().is_some_and(mailcraft_mime::is_encrypted), "what is kept is the Encrypted message");
    // The clear text is nowhere in what the mailbox file would say of it.
    assert!(!m.body.text.contains("4417") && m.attachments.is_empty());
    assert!(!serde_json::to_string(m).unwrap().contains("4417"));
    assert_eq!(s.compose.as_ref().unwrap().draft_sealed, Some(true));
    // Saved again, it is still one message, and kept the same way.
    let again = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert_eq!(again, id);
    // Still being written, Open Draft shows what is being written (CodeRabbit on #1116).
    assert_eq!(s.run("mail.editDraft", &json!({"id": id})).unwrap()["composing"], json!(true));
    // It can't be opened to edit until decrypting is built; it can still be deleted.
    s.run("compose.close", &json!({})).unwrap();
    let e = s.run("mail.editDraft", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("kept Encrypted"), "{e}");
    assert!(s.compose.is_none());
}

#[test]
fn a_draft_that_cant_be_kept_encrypted_stays_here_as_written_and_says_so() {
    // No host that can (the command line, the browser, a test): as written, on this computer.
    let (mut s, a) = imap();
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Secret", "body": "The vault code is 4417.", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.local_only && !m.sealed_draft && m.body.text.contains("4417"));
    assert_eq!(s.compose.as_ref().unwrap().draft_sealed, Some(false));
    // And one whose key can't be found: the same.
    struct NoKey;
    impl crate::cmd::encrypting::Sealer for NoKey {
        fn seal(&self, _: SignatureFormat, _: &str, _: &[u8], _: i64) -> Result<Vec<u8>, NotSealed> {
            Err("none of your own keys could be found".into())
        }
        fn finds_own_key(&self, _: SignatureFormat, _: &str, _: i64) -> OwnKey {
            OwnKey::NotFound
        }
    }
    s.sealer = Some(std::sync::Arc::new(NoKey));
    s.run("compose.saveDraft", &json!({})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().draft_sealed, Some(false));
    assert!(s.mailbox.message(id).unwrap().body.text.contains("4417"));
    s.run("compose.close", &json!({})).unwrap();
    s.run("mail.editDraft", &json!({"id": id})).unwrap();
}

#[test]
fn a_clear_copy_of_a_draft_on_a_server_goes_from_it_when_encrypt_is_turned_on() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Plan", "body": "The vault code is 4417.", "account": a})).unwrap();
    let plain = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    // The server has it by now, in the clear.
    {
        let m = s.mailbox.message_mut(plain).unwrap();
        m.server = Some(mailcraft_model::sync::ServerMessage { id: "AAMkAD-clear".into(), folder: "drafts".into(), ..Default::default() });
    }
    // Encrypt is turned on, and it is saved again: the server's copy is taken away, and nothing of the
    // draft there is kept here.
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let kept = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    assert_ne!(kept, plain, "made again as a draft of this computer's alone");
    assert!(s.mailbox.message(plain).is_none());
    let m = s.mailbox.message(kept).unwrap();
    assert!(m.local_only && m.server.is_none() && m.server_draft.is_none());
    assert!(
        s.mailbox.queued.iter().any(|q| matches!(q, mailcraft_model::Queued::DeleteMessage { id, .. } if id == "AAMkAD-clear")),
        "the server is told to delete its copy: {:?}",
        s.mailbox.queued.len()
    );
    // (And nothing of it goes up again.)
    assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 0);
    assert_eq!(s.compose.as_ref().unwrap().draft, Some(kept));
    // The window says it is being deleted there, not that it is gone.
    assert_eq!(s.compose.as_ref().unwrap().clear_copy_deleted, Some(true));
}

#[test]
fn a_sent_encrypted_message_keeps_the_encrypted_message_and_never_the_clear_text() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "body": "The vault code is 4417.", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    // What the host does on its way out: encrypts the copy the run is handed and hands back what it went as.
    let run_copy = outbox_message(&s, a, id);
    let body = mailcraft_mime::smime_enveloped(b"0\x03\x02\x01\x01").unwrap();
    run_copy.sealed.put(Original::new(body.clone()).unwrap());
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: vec![id], ..Default::default() }})).unwrap();
    // Sent Items holds the Encrypted message; its text is a note.
    let sent = s.mailbox.message(id).unwrap();
    let kept = String::from_utf8(sent.original_bytes().unwrap().to_vec()).unwrap();
    // (Under the header it went with, #3106.)
    assert!(kept.ends_with("\r\n\r\nMAMCAQE=\r\n") && kept.contains("To: maya@lumen.example\r\n"), "{kept}");
    assert!(kept.contains("Subject: Rota\r\n") && !kept.contains("4417"), "{kept}");
    for field in [
        "MIME-Version: 1.0",
        "Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=\"smime.p7m\"",
        "Content-Transfer-Encoding: base64",
        "Content-Disposition: attachment; filename=\"smime.p7m\"",
    ] {
        let name = field.split(':').next().unwrap();
        assert_eq!(kept.lines().filter(|l| l.starts_with(name)).collect::<Vec<_>>(), [field]);
    }
    assert!(!sent.body.text.contains("4417") && sent.attachments.is_empty());
    assert!(sent.sealed.take().is_none(), "handed back once");
    // It can't be sent again as a new message: there is no text to send.
    let e = s.run("mail.resend", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("Encrypted"), "{e}");
}

/// CodeRabbit on #3208: under a header with more fields than are read, the kept message would no
/// longer be told for an Encrypted one: its body alone is kept.
#[test]
fn a_header_too_large_to_read_past_is_not_put_over_a_sent_body() {
    let body = Original::new(mailcraft_mime::smime_enveloped(b"0\x03\x02\x01\x01").unwrap()).unwrap();
    let with = |fields: usize| Message { headers: vec![("X-Note".into(), "a".into()); fields], ..Default::default() };
    let kept = |fields| super::account::under_its_header(&with(fields), body.clone());
    assert!(kept(5) != body && mailcraft_mime::is_encrypted(&kept(5).data));
    assert!(kept(5_000) == body);
}

/// Review of #1116: sent Encrypted, and what it went as isn't handed back here (the slot was lost,
/// as when the message is read again from the file): the clear text is never kept as the sent
/// message: it keeps who it went to and when, with the note (the server's copy is the Encrypted one).
#[test]
fn a_sent_encrypted_message_whose_encrypted_bytes_are_lost_is_never_kept_in_the_clear() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "body": "The vault code is 4417.", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: vec![id], ..Default::default() }})).unwrap();
    let sent = s.mailbox.message(id).unwrap();
    assert_eq!(Some(sent.folder), s.mailbox.folder_of_kind(a, FolderKind::Sent));
    assert!(sent.body.text.contains("Encrypted when it was sent") && sent.original.is_none());
    // Still known for one that went Encrypted, the note never taken for its text (CodeRabbit on #1116).
    assert!(crate::cmd::encrypting::was_encrypted(sent));
    assert!(
        crate::cmd::encrypting::was_encrypted(&serde_json::from_value::<Message>(serde_json::to_value(sent).unwrap()).unwrap()),
        "after a restart"
    );
    assert!(s.mailbox.messages.values().all(|m| !m.body.text.contains("4417")), "no clear copy kept");
    // Nor is its note forwarded as if it were the message (CodeRabbit on #1116).
    let e = s.run("mail.forwardAsAttachment", &json!({"id": id})).unwrap_err().to_string();
    assert!(e.contains("kept Encrypted"), "{e}");
}

/// CodeRabbit on #1116: Encrypted under the account's setting alone (the message records nothing
/// of it), and what it went as didn't come back: still never kept in the clear. One that went
/// unencrypted (a recipient with no key) keeps its text.
#[test]
fn a_message_encrypted_by_the_accounts_setting_is_never_kept_in_the_clear() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    // (Queued before the setting was turned on: nothing of it is on the message.)
    let mut sent = Vec::new();
    for to in ["maya@lumen.example", "nokey@lumen.example"] {
        s.run("mail.new", &json!({"to": to, "subject": "Rota", "body": "The vault code is 4417.", "account": a})).unwrap();
        let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
        assert_eq!(s.mailbox.message(id).unwrap().encrypt, None);
        sent.push(id);
    }
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    // (The run that sends them is planned with the setting on, #2222.)
    s.run("sync.request", &json!({"account": a})).unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: sent.clone(), ..Default::default() }})).unwrap();
    let encrypted = s.mailbox.message(sent[0]).unwrap();
    assert!(!encrypted.body.text.contains("4417") && crate::cmd::encrypting::was_encrypted(encrypted));
    assert!(s.mailbox.message(sent[1]).unwrap().body.text.contains("4417"), "went unencrypted: kept as it was");
}

/// CodeRabbit on #1116: what the run sends Encrypted under the account's setting is recorded on
/// the message when the run begins, so the setting turned off before Sent Items files it changes
/// nothing: its bytes not back, it keeps the note, never its text.
#[test]
fn a_message_the_run_encrypts_stays_so_whatever_the_setting_is_when_it_is_filed() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "body": "The vault code is 4417.", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    s.run("sync.request", &json!({"account": a})).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().encrypt, Some(true));
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = false;
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: vec![id], ..Default::default() }})).unwrap();
    assert!(!s.mailbox.message(id).unwrap().body.text.contains("4417"));
}

fn microsoft_draft(s: &mut Session, subject: &str) -> Id {
    let a = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": subject, "body": "The vault code is 4417.", "account": a})).unwrap();
    a
}

#[test]
fn an_encrypted_draft_with_no_key_of_the_owners_is_never_uploaded() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = microsoft_draft(&mut s, "Plan");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.local_only && !m.sealed_draft);
    assert_eq!(s.compose.as_ref().unwrap().draft_sealed, Some(false));
    assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 0);
}

#[test]
fn a_run_that_stopped_after_some_bcc_copies_is_remembered_and_the_message_stays_queued() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "body": "Hi.", "account": a})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    let result =
        SyncResult { account: a, email, blind_sent: vec![(id, vec!["Erin@Example.net".into(), "erin@example.net".into()])], ..Default::default() };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(m.blind_sent, ["erin@example.net"], "once, in lower case");
    // What went can't be undone: no undo puts back the message as it was before (CodeRabbit on #1116).
    assert!(!s.can_undo(), "a sending ends the history");
    // Still waiting in the Outbox: it is not sent, and a retry is told who has theirs.
    assert_eq!(m.folder, s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap());
    // (A message of another account is not touched.)
    assert!(!crate::cmd::graph_send::note_blind_sent(&mut s.mailbox, a + 1, id, &["x@example.net".into()]));
    // Moved out of the Outbox while it was being sent: what went is remembered all the same, so
    // that sent again it gives them nothing more (CodeRabbit on #1116).
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    s.mailbox.move_message(id, drafts).unwrap();
    assert!(crate::cmd::graph_send::note_blind_sent(&mut s.mailbox, a, id, &["finn@example.net".into()]));
    assert_eq!(s.mailbox.message(id).unwrap().blind_sent, ["erin@example.net", "finn@example.net"]);
    // Never written again and sent anew (which would give them a second copy): neither taken back
    // from the Outbox nor opened as a draft (CodeRabbit on #1116).
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.message_mut(id).unwrap().draft = true;
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err());
    s.mailbox.move_message(id, outbox).unwrap();
    s.mailbox.message_mut(id).unwrap().draft = false;
    assert!(crate::cmd::send_later::cancel_send(&mut s, id).is_err());
    assert_eq!(s.mailbox.message(id).unwrap().folder, outbox);
}

/// A draft written in an account of `kind`, with a host that keeps drafts Encrypted.
fn draft_in(kind: mailcraft_model::AccountKind) -> (Session, Id) {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    s.sealer = Some(std::sync::Arc::new(TestSealer));
    let a = microsoft_draft(&mut s, "Plan");
    s.mailbox.account_mut(a).unwrap().kind = kind;
    (s, a)
}

#[test]
fn a_draft_with_encrypt_on_never_goes_up_on_any_kind_of_account() {
    use mailcraft_model::AccountKind;
    // (Nothing a JMAP account sends is Encrypted yet, a draft included.)
    let (mut s, _) = draft_in(AccountKind::Jmap);
    assert!(s.run("compose.encrypt", &json!({"value": true})).is_err());
    for kind in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Imap] {
        let (mut s, a) = draft_in(kind);
        s.run("compose.encrypt", &json!({"value": true})).unwrap();
        // Saved again and again (the timer saves every few minutes): still nothing goes up.
        for _ in 0..3 {
            let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
            let m = s.mailbox.message(id).unwrap();
            // (A Microsoft draft saved before keeps only the marker that finds a copy a save whose
            // answer never came may have left: nothing of it goes up.)
            assert!(m.local_only && m.sealed_draft && m.server_draft.as_ref().is_none_or(|sd| !sd.pending), "{kind:?}");
            assert!(m.original_bytes().is_some_and(mailcraft_mime::is_encrypted), "{kind:?}");
        }
        // Not to Graph or an Exchange server (the drafts that go up, both from here), and IMAP and JMAP
        // drafts don't go up at all.
        assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 0, "{kind:?}");
        assert!(crate::cmd::graph_drafts::draft_changes(&s, a, 10).0.is_empty(), "{kind:?}");
        assert!(s.mailbox.queued.is_empty(), "{kind:?}: nothing to delete, nothing went");
    }
}

#[test]
fn a_clear_copy_in_the_account_it_was_written_from_before_is_deleted_there() {
    // A JMAP account's draft that came down from its server, carried on in a Microsoft account with
    // Encrypt on: the copy the JMAP server has is deleted there, in its own account.
    let (mut s, _) = draft_in(mailcraft_model::AccountKind::Microsoft);
    let j = s.run("account.add", &json!({"email": "ada@example.net", "kind": "imap"})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.account_mut(j).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    let plain = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    {
        let m = s.mailbox.message_mut(plain).unwrap();
        m.account = j;
        m.server = Some(mailcraft_model::sync::ServerMessage { id: "M-clear".into(), folder: "drafts".into(), ..Default::default() });
    }
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let answer = s.run("compose.saveDraft", &json!({})).unwrap();
    assert!(answer.get("clearCopyLeft").is_none(), "{answer}");
    let kept = answer["draft"].as_u64().unwrap();
    assert!(s.mailbox.message(plain).is_none());
    assert!(s.mailbox.message(kept).unwrap().local_only);
    assert!(
        s.mailbox.queued.iter().any(|q| matches!(q, mailcraft_model::Queued::DeleteMessage { account, id, .. } if *account == j && id == "M-clear")),
        "{:?}",
        s.mailbox.queued.len()
    );
    assert_eq!(s.compose.as_ref().unwrap().clear_copy_deleted, Some(true));
}

#[test]
fn a_clear_copy_on_an_imap_server_is_deleted_there() {
    let (mut s, _) = draft_in(mailcraft_model::AccountKind::Imap);
    let plain = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let folder = s.mailbox.message(plain).unwrap().folder;
    s.mailbox.folder_mut(folder).unwrap().remote = "Drafts".into();
    s.mailbox.message_mut(plain).unwrap().uid = 7;
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    assert!(s.mailbox.message(plain).is_none());
    assert!(s.mailbox.pending.iter().any(|p| matches!(p, mailcraft_model::Pending::Delete { uid: 7, .. })), "{:?}", s.mailbox.pending);
    assert_eq!(s.compose.as_ref().unwrap().clear_copy_deleted, Some(true));
}

#[test]
fn a_clear_copy_made_on_the_server_as_encrypt_was_turned_on_is_deleted_there() {
    let (mut s, a) = draft_in(mailcraft_model::AccountKind::Microsoft);
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    // A run sets out with it in the clear...
    let (ups, _) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
    assert_eq!(ups.len(), 1);
    // ...Encrypt is turned on meanwhile, and it is saved...
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    assert_eq!(s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64(), Some(id));
    // ...and the run's answer comes: the server made it. It is deleted there.
    let done = mailcraft_model::sync::DraftDone { change: ups[0].clone(), id: "AAMkAD-made".into(), fields: true, ..Default::default() };
    let mut said = Vec::new();
    assert!(crate::cmd::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut said));
    assert!(s.mailbox.queued.iter().any(|q| matches!(q, mailcraft_model::Queued::DeleteMessage { id, .. } if id == "AAMkAD-made")));
    let m = s.mailbox.message(id).unwrap();
    assert!(m.local_only && m.server.is_none() && m.server_draft.is_none(), "nothing of the server's is kept for it");
    // The owner is told it is being deleted there (CodeRabbit on #1116)...
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("is being deleted there"), "{said:?}");
    // (...once: told twice, it is asked and said once.)
    assert!(crate::cmd::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut said));
    assert_eq!(s.mailbox.queued.len(), 1);
    assert_eq!(said.len(), 1);
}

/// CodeRabbit on #1116: the answer for an earlier save of a draft kept here clears only that
/// save's marker; a later save's, which still finds what that one may have left, stays. And the
/// draft saved in the clear again goes up with a marker of its own, never one still looked for.
#[test]
fn a_draft_kept_here_keeps_the_marker_of_its_latest_save() {
    let (mut s, a) = draft_in(mailcraft_model::AccountKind::Microsoft);
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let (ups, _) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let kept = s.mailbox.message(id).unwrap().server_draft.clone().unwrap();
    // (A later save's marker, as when one set out again: stands for whatever saved last.)
    s.mailbox.message_mut(id).unwrap().server_draft.as_mut().unwrap().marker = "mailcraft-draft-later".into();
    let done = mailcraft_model::sync::DraftDone { change: ups[0].clone(), id: "AAMkAD-made".into(), fields: true, ..Default::default() };
    let mut said = Vec::new();
    assert!(crate::cmd::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut said));
    assert_eq!(s.mailbox.message(id).unwrap().server_draft.as_ref().map(|sd| sd.marker.as_str()), Some("mailcraft-draft-later"));
    // Saved in the clear again: a new marker; the old one is looked for by the mailbox's list.
    s.mailbox.message_mut(id).unwrap().server_draft.as_mut().unwrap().marker = kept.marker.clone();
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.local_only);
    let now = m.server_draft.as_ref().unwrap().marker.clone();
    assert!(!now.is_empty() && now != kept.marker, "{now} {:?} {:?}", kept.marker, s.mailbox.clear_markers);
    assert!(s.mailbox.clear_markers.iter().any(|c| c.marker == kept.marker));
}

/// CodeRabbit on #1116: more markers to look for than a run looks for, the first ones' looks not
/// finished: the rest get their turn next run.
#[test]
fn every_marker_gets_its_turn() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.draft_tag = "ab12cd34ab12cd34".into();
    let markers: Vec<String> = (0..11).map(|n| crate::cmd::graph_drafts::marker("ab12cd34ab12cd34", n, 9)).collect();
    for marker in &markers {
        let sd = mailcraft_model::sync::ServerDraft { marker: marker.clone(), ..Default::default() };
        let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd), ..Default::default() };
        s.mailbox.add_message(m).unwrap();
    }
    let first = crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies;
    assert_eq!(first.len(), 10);
    let email = s.mailbox.account(a).unwrap().email.clone();
    let cleared = first.iter().map(|m| mailcraft_model::sync::ClearCopies { unfinished: true, ..looked(m, &[], 0) }).collect();
    crate::cmd::graph_mail::apply_graph_mail(&mut s, mailcraft_model::sync::GraphMailResult { account: a, email, cleared, ..Default::default() })
        .unwrap();
    let next = crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies;
    let left: Vec<&String> = markers.iter().filter(|m| !first.contains(m)).collect();
    assert!(left.iter().all(|m| next.contains(m)), "{next:?}");
}

/// Review of #1116: a clear draft whose make set out before Encrypt was turned on and Send was
/// pressed (without a save between): the draft is now the Outbox message, and when the run's
/// answer names what the server made, that is deleted there and the owner is told.
#[test]
fn a_clear_draft_made_while_it_was_sent_encrypted_is_deleted_there_and_said() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    write(&mut s, a, "maya@lumen.example");
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let (ups, _) = crate::cmd::graph_drafts::draft_changes(&s, a, 10);
    assert_eq!(ups.len(), 1);
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    assert!(s.mailbox.message(draft).is_none());
    let done = mailcraft_model::sync::DraftDone { change: ups[0].clone(), id: "AAMkAD-made".into(), fields: true, ..Default::default() };
    let mut said = Vec::new();
    assert!(crate::cmd::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut said));
    assert!(s.mailbox.queued.iter().any(|q| matches!(q, mailcraft_model::Queued::DeleteMessage { id, .. } if id == "AAMkAD-made")));
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("being deleted"), "{said:?}");
    assert!(s.mailbox.message(sent).is_some(), "the message still goes");
    // (Told twice, it is asked once.)
    assert!(!crate::cmd::graph_drafts::draft_done(&mut s.mailbox, a, &done, Default::default(), &mut said));
    assert_eq!(s.mailbox.queued.len(), 1);
}

/// CodeRabbit on #1116: the message moved to another account through `compose.set` keeps Encrypt
/// on, and the approval of its send still says Encrypted. (The test below sets the account by
/// hand, for what the approval says when nothing pinned it.)
#[test]
fn a_message_moved_to_another_account_by_compose_set_stays_encrypted() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    write(&mut s, a, "maya@lumen.example");
    let b = s.run("account.add", &json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("compose.set", &json!({"account": b})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().account, b);
    let said = crate::agent::describe(&s, "compose.send", &json!({}));
    assert!(said.contains("(Encrypted)") && !said.contains("UNENCRYPTED"), "{said}");
}

/// CodeRabbit on #1116: the account of a message being written that goes Encrypted under its
/// setting is removed: the message, moved to another account, still goes Encrypted.
#[test]
fn a_message_whose_account_is_removed_stays_encrypted() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    let b = s.run("account.add", &json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}})).unwrap()["id"].as_u64().unwrap();
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    write(&mut s, a, "maya@lumen.example");
    s.run("account.remove", &json!({"id": a})).unwrap();
    let c = s.compose.as_ref().unwrap();
    assert_eq!((c.account, c.encrypt), (b, Some(true)));
    assert!(matches!(will_encrypt(&s, c), Will::Encrypted { .. }));
}

/// CodeRabbit on #1116: a message past the Bcc limit, every recipient keyed, is refused under its
/// account's setting and its draft kept here: moved to another account (by From or by the removal
/// of its own), it stays to be Encrypted.
#[test]
fn a_message_past_the_limit_moved_to_another_account_stays_encrypted() {
    for remove in [false, true] {
        let (mut s, a) = imap();
        import(&mut s, SMIME_MAYA);
        let maya = s.mailbox.public_keys.of("maya@lumen.example").first().cloned().unwrap();
        let blind: Vec<String> = (0..=mailcraft_model::encrypting::MAX_BLIND).map(|n| format!("r{n}@lumen.example")).collect();
        for b in &blind {
            s.mailbox.public_keys.add(b, maya.clone());
        }
        let b =
            s.run("account.add", &json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}})).unwrap()["id"].as_u64().unwrap();
        s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
        write(&mut s, a, "maya@lumen.example");
        s.compose.as_mut().unwrap().bcc = blind.join("; ");
        assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Refused(_)));
        if remove {
            s.run("account.remove", &json!({"id": a})).unwrap();
        } else {
            s.run("compose.set", &json!({"account": b})).unwrap();
        }
        let c = s.compose.as_ref().unwrap();
        assert_eq!((c.account, c.encrypt), (b, Some(true)), "removed: {remove}");
        assert!(crate::cmd::encrypting::keeps_draft_here(&s, c));
    }
}

/// Review of #1116: an agent moving the message to an account that doesn't encrypt, from one that
/// encrypts when it can, has the owner's approval of the send say it goes unencrypted.
#[test]
fn an_approval_says_when_a_message_goes_unencrypted_from_another_account() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    write(&mut s, a, "maya@lumen.example");
    assert!(crate::agent::describe(&s, "compose.send", &json!({})).contains("(Encrypted)"));
    let b = s.run("account.add", &json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}})).unwrap()["id"].as_u64().unwrap();
    s.compose.as_mut().unwrap().account = b;
    let said = crate::agent::describe(&s, "compose.send", &json!({}));
    assert!(said.contains("(goes UNENCRYPTED)"), "{said}");
    // A send at a later time says so too: it goes the same way (CodeRabbit on #1116).
    let said = crate::agent::describe(&s, "compose.sendLater", &json!({"at": NOW + 3600}));
    assert!(said.contains("(goes UNENCRYPTED)"), "{said}");
    // Turned off by the owner, nothing more is said than for any message.
    s.compose.as_mut().unwrap().encrypt = Some(false);
    assert!(!crate::agent::describe(&s, "compose.send", &json!({})).contains("UNENCRYPTED"));
    // Turned on by the owner, and moved to an account that can't encrypt: it is stopped, never sent
    // unencrypted, and the approval says so (review of #1116).
    s.mailbox.account_mut(b).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    s.compose.as_mut().unwrap().encrypt = Some(true);
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Refused(_)));
    let said = crate::agent::describe(&s, "compose.send", &json!({}));
    assert!(said.contains("(it will be stopped:") && !said.contains("UNENCRYPTED"), "{said}");
}

/// CodeRabbit on #1116: the owner's yes to a send is for the message Encrypted as the question
/// said: a recipient's key removed since (which leaves the message itself as it was) refuses it.
#[test]
fn a_yes_to_a_send_is_refused_when_its_encryption_changed_since() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    write(&mut s, a, "maya@lumen.example");
    let params = json!({});
    let what = crate::agent::describe(&s, "compose.send", &params);
    assert!(what.contains("(Encrypted)"), "{what}");
    let shown = crate::agent::bind::Shown::new(&s, "compose.send", &params, &what).unwrap();
    assert!(shown.check(&s, "compose.send", &params).is_ok(), "unchanged");
    let fingerprint = s.mailbox.public_keys.of("maya@lumen.example").first().unwrap().fingerprint.clone();
    s.run("keys.remove", &json!({"address": "maya@lumen.example", "fingerprint": fingerprint})).unwrap();
    let refused = shown.check(&s, "compose.send", &params).err().unwrap();
    assert!(refused.contains("Encrypted has changed"), "{refused}");
}

/// CodeRabbit on #1116: the Bcc copies' clean-up is run with every Outbox message it must leave
/// alone, or not at all: past the most it is told of, none is run.
#[test]
fn the_bcc_clean_up_never_runs_with_part_of_the_outbox() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let keep = |s: &Session| crate::cmd::graph_mail::graph_mail_request(s, a).unwrap().bcc_keep;
    assert_eq!(keep(&s), Some(Vec::new()));
    for n in 0..=crate::cmd::graph_mail::MAX_BCC_KEEP {
        let m = mailcraft_model::Message { folder: outbox, account: a, message_id: format!("m{n}@mail.example"), ..Default::default() };
        s.mailbox.add_message(m).unwrap();
    }
    assert_eq!(keep(&s), None);
}

/// CodeRabbit on #1116: held for its encryption, a message is given no signing requirement it
/// didn't have.
#[test]
fn a_message_held_for_its_encryption_is_not_made_to_be_signed() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let unsigned = vec![mailcraft_model::signing::Unsigned { message: id, why: "no own key".into(), encrypting: true }];
    assert!(crate::cmd::signing::hold_unsigned(&mut s.mailbox, a, &unsigned, NOW, Default::default(), &mut Vec::new()));
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty());
    assert!(m.sign_with.is_none());
}

/// CodeRabbit on #1116: a recipient with no key in one form and several in the other stops Send
/// on the conflict under the account's setting; never a message in the clear.
#[test]
fn a_conflict_in_one_form_is_not_hidden_by_a_missing_key_in_the_other() {
    let (mut s, a) = imap();
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    for (data, fingerprint) in [(PGP_MAYA, "66".repeat(20)), (PGP_OWNER, "77".repeat(20))] {
        let key = PublicKey {
            format: SignatureFormat::OpenPgp,
            data: std::sync::Arc::new(data.as_bytes().to_vec()),
            fingerprint,
            not_after: 0,
            seen: NOW,
            verified: false,
            source: KeySource::Collected,
        };
        assert!(s.mailbox.public_keys.add("kit@lumen.example", key));
    }
    write(&mut s, a, "kit@lumen.example");
    let will = will_encrypt(&s, s.compose.as_ref().unwrap());
    assert!(matches!(&will, Will::Conflict { format: SignatureFormat::OpenPgp, .. }), "{will:?}");
    // And the draft stays here, as one with Encrypt on does.
    assert!(crate::cmd::encrypting::keeps_draft_here(&s, s.compose.as_ref().unwrap()));
}

/// Review of #1116: a message going Encrypted by its account's setting stays to be Encrypted when it
/// is moved to an account that doesn't encrypt: never sent in the clear by a change of From alone.
#[test]
fn a_message_moved_to_an_account_that_doesnt_encrypt_stays_to_be_encrypted() {
    let (mut s, a) = imap();
    let b = s.run("account.add", &json!({"email": "ada@other.example", "incoming": {"host": "imap.other.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    write(&mut s, a, "maya@lumen.example");
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }));
    s.run("compose.set", &json!({"account": b})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
    assert_ne!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Clear);
    // One that wasn't going Encrypted is left as it was.
    write(&mut s, b, "maya@lumen.example");
    s.run("compose.set", &json!({"account": a})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, None);
    // Nor is one moved to an account that encrypts it by its own setting too: that setting goes on
    // governing it.
    s.run("account.setEncryption", &json!({"account": b, "whenPossible": true})).unwrap();
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.set", &json!({"account": b})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, None);
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Encrypted { .. }));
    // Moved, and a recipient without a key added in the same call: judged as the call leaves it, so
    // it stays to be Encrypted, and Send stops for the missing key (CodeRabbit on #1116).
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.set", &json!({"account": b, "to": "maya@lumen.example; kit@lumen.example"})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().encrypt, Some(true));
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Missing { .. }));
}

/// Review of #1116: a clear copy a save put in a Microsoft account's Drafts, whose answer never came
/// back before the owner sent the message Encrypted, is looked for by the message's marker (kept
/// across a restart), once; when one is found and taken away, the owner is told.
#[test]
fn a_clear_copy_whose_answer_was_lost_is_looked_for_by_its_marker_and_said() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.draft_tag = "ab12cd34ab12cd34".into();
    let marker = crate::cmd::graph_drafts::marker("ab12cd34ab12cd34", 7, 9);
    let sd = mailcraft_model::sync::ServerDraft { marker: marker.clone(), ..Default::default() };
    let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd.clone()), ..Default::default() };
    let id = s.mailbox.add_message(m).unwrap();
    // (A message sent in the clear isn't looked for.)
    let clear = Message { folder: outbox, account: a, subject: "Plain".into(), server_draft: Some(sd), ..Default::default() };
    s.mailbox.add_message(clear).unwrap();
    // Across a restart: the marker is saved with the message.
    let saved: Message = serde_json::from_value(serde_json::to_value(s.mailbox.message(id).unwrap()).unwrap()).unwrap();
    assert_eq!(saved.server_draft.unwrap().marker, marker);
    let request = crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap();
    assert_eq!(request.clear_copies, std::slice::from_ref(&marker));
    let email = s.mailbox.account(a).unwrap().email.clone();
    let result =
        mailcraft_model::sync::GraphMailResult { account: a, email, cleared: vec![looked(&marker, &["AAMkAD-other"], 0)], ..Default::default() };
    let answer = crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    assert!(answer.to_string().contains("found in Drafts there and moved to its Deleted Items"), "{answer}");
    assert!(s.mailbox.message(id).unwrap().server_draft.as_ref().is_some_and(|sd| sd.clear_looked && sd.marker == marker));
    // The message isn't looked for by itself again; its marker is, until a late save can't arrive.
    assert_eq!(s.mailbox.clear_markers.iter().map(|c| c.marker.as_str()).collect::<Vec<_>>(), [marker.as_str()]);
}

/// Review of #1116: the look for a clear copy leaves what the message knows of its server draft
/// alone: an Encrypted message still waiting to go (a Send time ahead) is sent when it is due, and
/// the server's draft it was saved as is taken away with it.
#[test]
fn a_delayed_encrypted_send_still_goes_after_the_look_for_its_clear_copy() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    write(&mut s, a, "maya@lumen.example");
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.mailbox.message_mut(draft).unwrap().server = Some(mailcraft_model::sync::ServerMessage {
        id: "AAMkAD-clear".into(),
        folder: "drafts".into(),
        change_key: "k1".into(),
        ..Default::default()
    });
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    s.compose.as_mut().unwrap().send_at = Some(NOW + 3600);
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let req = crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap();
    assert!(req.sends.is_empty(), "not due yet");
    let marker = req.clear_copies[0].clone();
    let email = s.mailbox.account(a).unwrap().email.clone();
    let mut later = Session::new(s.mailbox.clone());
    let result = mailcraft_model::sync::GraphMailResult {
        account: a,
        email: email.clone(),
        cleared: vec![looked(&marker, &["AAMkAD-other"], 0)],
        ..Default::default()
    };
    crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    s.clock.now = Some(NOW + 7200);
    assert!(!crate::cmd::graph_send::from_server(s.mailbox.message(sent).unwrap()));
    assert_eq!(crate::cmd::graph_send::waiting(&s, a), 1);
    let req = crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap();
    assert_eq!(req.clear_copies, std::slice::from_ref(&marker), "looked for while a late save may arrive");
    assert!(matches!(req.sends.as_slice(), [up] if up.message == sent && up.discard == "AAMkAD-clear"), "{:?}", req.sends);
    // Review of #1116: the server draft it was saved as was one of those taken to Deleted Items:
    // nothing is taken away when it goes (which would take it out of Deleted Items for good), and
    // it still goes.
    let result =
        mailcraft_model::sync::GraphMailResult { account: a, email, cleared: vec![looked(&marker, &["AAMkAD-clear"], 0)], ..Default::default() };
    crate::cmd::graph_mail::apply_graph_mail(&mut later, result).unwrap();
    later.clock.now = Some(NOW + 7200);
    assert!(later.mailbox.message(sent).unwrap().server.is_none());
    let req = crate::cmd::graph_mail::graph_mail_request(&later, a).unwrap();
    assert!(matches!(req.sends.as_slice(), [up] if up.message == sent && up.discard.is_empty()), "{:?}", req.sends);
}

/// What a look for clear copies came to.
fn looked(marker: &str, taken: &[&str], refused: u32) -> mailcraft_model::sync::ClearCopies {
    mailcraft_model::sync::ClearCopies {
        marker: marker.into(),
        taken: taken.iter().map(|t| (*t).to_string()).collect(),
        refused,
        ..Default::default()
    }
}

/// Review of #1116: a clear copy found that the server wouldn't let be taken away is told to the
/// owner, never left there unsaid; one of a marker the run couldn't look for is not looked for again.
#[test]
fn a_clear_copy_the_server_keeps_is_said() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.draft_tag = "ab12cd34ab12cd34".into();
    let marker = crate::cmd::graph_drafts::marker("ab12cd34ab12cd34", 7, 9);
    let sd = mailcraft_model::sync::ServerDraft { marker: marker.clone(), ..Default::default() };
    let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd), ..Default::default() };
    let id = s.mailbox.add_message(m).unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    let result = mailcraft_model::sync::GraphMailResult { account: a, email, cleared: vec![looked(&marker, &[], 1)], ..Default::default() };
    let answer = crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    assert!(answer.to_string().contains("wouldn't let it be taken away"), "{answer}");
    assert!(s.mailbox.message(id).unwrap().server_draft.as_ref().is_some_and(|sd| sd.clear_looked));
    // A look whose list wasn't read to its end is made again next run (CodeRabbit on #1116).
    s.mailbox.message_mut(id).unwrap().server_draft.as_mut().unwrap().clear_looked = false;
    let email = s.mailbox.account(a).unwrap().email.clone();
    let unfinished = mailcraft_model::sync::ClearCopies { unfinished: true, ..looked(&marker, &[], 0) };
    let result = mailcraft_model::sync::GraphMailResult { account: a, email, cleared: vec![unfinished], ..Default::default() };
    crate::cmd::graph_mail::apply_graph_mail(&mut s, result).unwrap();
    assert_eq!(crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies, [marker]);
}

/// CodeRabbit on #1116: a save whose answer was lost may still arrive after the first look: the
/// marker is looked for on every run until it can no longer arrive, and a copy found then is taken
/// away and said. A message sent before its look ended is still looked for once it is gone from
/// here.
#[test]
fn a_late_save_is_looked_for_until_it_can_no_longer_arrive() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.draft_tag = "ab12cd34ab12cd34".into();
    let marker = crate::cmd::graph_drafts::marker("ab12cd34ab12cd34", 7, 9);
    let sd = mailcraft_model::sync::ServerDraft { marker: marker.clone(), ..Default::default() };
    let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd), ..Default::default() };
    let id = s.mailbox.add_message(m).unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    let apply = |s: &mut Session, result: mailcraft_model::sync::GraphMailResult| crate::cmd::graph_mail::apply_graph_mail(s, result).unwrap();
    // Sent before any look: gone from here, its marker still looked for.
    let done = mailcraft_model::sync::SendDone { message: id, outcome: mailcraft_model::sync::SendOutcome::Sent, ..Default::default() };
    apply(&mut s, mailcraft_model::sync::GraphMailResult { account: a, email: email.clone(), sent: vec![done], ..Default::default() });
    assert!(s.mailbox.message(id).is_none());
    assert_eq!(crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies, std::slice::from_ref(&marker));
    // A whole look that found nothing: looked for again while a late save could still arrive.
    apply(
        &mut s,
        mailcraft_model::sync::GraphMailResult { account: a, email: email.clone(), cleared: vec![looked(&marker, &[], 0)], ..Default::default() },
    );
    assert_eq!(crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies, std::slice::from_ref(&marker));
    // Past that, a whole look that finds the late copy takes it away, says so, and is the last.
    s.clock.now = Some(NOW + mailcraft_model::sync::LATE_SAVE);
    let answer = apply(
        &mut s,
        mailcraft_model::sync::GraphMailResult {
            account: a,
            email,
            cleared: vec![mailcraft_model::sync::ClearCopies { started: NOW + mailcraft_model::sync::LATE_SAVE, ..looked(&marker, &["late"], 0) }],
            ..Default::default()
        },
    );
    assert!(answer.to_string().contains("moved to its Deleted Items"), "{answer}");
    assert!(crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().clear_copies.is_empty());
    assert!(s.mailbox.clear_markers.is_empty());
}

/// Review of #1116: a message sent Encrypted, looked for, and taken back to Drafts is looked for
/// afresh should it go Encrypted again.
#[test]
fn a_message_back_in_drafts_is_looked_for_afresh() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let sd = mailcraft_model::sync::ServerDraft { marker: "mailcraft-draft-ab12cd34-7-9".into(), clear_looked: true, ..Default::default() };
    let m = Message {
        folder: outbox,
        account: a,
        subject: "Rota".into(),
        encrypt: Some(true),
        server_draft: Some(sd),
        send_at: Some(NOW + 3600),
        ..Default::default()
    };
    let id = s.mailbox.add_message(m).unwrap();
    crate::cmd::send_later::cancel_send(&mut s, id).unwrap();
    assert!(s.mailbox.message(id).unwrap().server_draft.as_ref().is_some_and(|sd| !sd.clear_looked));
}

/// Review of #1116: an Encrypted message taken back to Drafts (Undo Send, Cancel Send, Edit on a
/// delayed one) with a save still waiting to go up never goes up as a clear draft, on Graph or EWS.
#[test]
fn an_encrypted_message_taken_back_to_drafts_never_goes_up_clear() {
    for kind in ["microsoft", "exchange"] {
        let mut s = Session::empty();
        s.clock.now = Some(NOW);
        let mut add = json!({"email": "ada@mail.example", "kind": kind});
        if kind == "exchange" {
            add["ews"] = json!({"url": "https://mail.example/EWS/Exchange.asmx"});
        }
        let a = s.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
        let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
        let sd = mailcraft_model::sync::ServerDraft { marker: "mailcraft-draft-ab12cd34-7-9".into(), pending: true, ..Default::default() };
        let m = Message {
            folder: outbox,
            account: a,
            subject: "Rota".into(),
            body: mailcraft_model::Body { text: "The vault code is 4417.".into(), html: None },
            to: vec![mailcraft_model::Address::new("", "maya@lumen.example")],
            encrypt: Some(true),
            server_draft: Some(sd),
            send_at: Some(NOW + 3600),
            ..Default::default()
        };
        let id = s.mailbox.add_message(m).unwrap();
        crate::cmd::send_later::cancel_send(&mut s, id).unwrap();
        assert!(s.mailbox.message(id).unwrap().local_only, "{kind}");
        // (And by the filter alone, whatever left it marked otherwise.)
        s.mailbox.message_mut(id).unwrap().local_only = false;
        assert_eq!(crate::cmd::graph_drafts::draft_changes(&s, a, 10).1, 0, "{kind}");
        assert_eq!(crate::cmd::graph_drafts::pending(&s.mailbox, a), 0, "{kind}");
    }
}

/// Review of #1116: a tag of no shape a marker can carry (a file edited by hand) is made again.
#[test]
fn a_draft_tag_of_another_shape_is_made_again() {
    let mut mb = mailcraft_model::Mailbox::default();
    mb.draft_tag = "a b'c\r\n".into();
    let tag = mb.draft_tag();
    assert!(tag.len() == 16 && tag.bytes().all(|b| b.is_ascii_hexdigit()), "{tag}");
}

/// Review of #1116: every run begins by holding a message kept Encrypted in the Outbox with why,
/// whatever path builds its request (the window's and the host's plan a Graph run themselves).
#[test]
fn a_run_of_any_path_holds_a_message_kept_encrypted_in_the_outbox() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let id = s.mailbox.add_message(Message { folder: outbox, account: a, subject: "Kept".into(), sealed_draft: true, ..Default::default() }).unwrap();
    // Each entry point leaves it out on its own, before anything held it (CodeRabbit on #1116).
    let planned = crate::sync_driver::plan_graph_mail(&mut s, a, true, "refresh".into());
    assert!(matches!(&planned, Ok(crate::sync_driver::MailStart::Run(plan)) if plan.mail.sends.is_empty()), "a run without it");
    assert!(crate::cmd::graph_mail::graph_mail_request(&s, a).unwrap().sends.is_empty());
    let _ = s.send_hold_unanswered(a);
    assert_eq!(s.mailbox.message(id).unwrap().held, crate::cmd::graph_send::KEPT_ENCRYPTED_HELD);
    assert_eq!(crate::cmd::graph_send::waiting(&s, a), 0);
}

/// Review of #1116: the markers a mailbox's drafts carry on a server begin with a tag of its own,
/// made once and kept, so that two installs' drafts with the same id here never share one.
#[test]
fn markers_carry_the_mailboxs_own_tag() {
    let mut one = mailcraft_model::Mailbox::default();
    let tag = one.draft_tag();
    assert_eq!(tag.len(), 16);
    assert_eq!(one.draft_tag(), tag, "made once");
    assert_ne!(mailcraft_model::Mailbox::default().draft_tag(), tag, "another mailbox has its own");
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    write(&mut s, a, "maya@lumen.example");
    let draft = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let marker = s.mailbox.message(draft).unwrap().server_draft.as_ref().unwrap().marker.clone();
    assert!(marker.starts_with(&format!("mailcraft-draft-{}-", s.mailbox.draft_tag)), "{marker}");
}

/// #2222: the limit counts keys, the owner's own once: a message to the owner and 199 others is
/// 200 keys, and is Encrypted.
#[test]
fn the_owner_among_the_recipients_is_counted_once_against_the_limit() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    let maya = s.mailbox.public_keys.of("maya@lumen.example").first().cloned().unwrap();
    let mut to: Vec<String> = (1..mailcraft_model::encrypting::MAX_ENCRYPT_TO).map(|n| format!("r{n}@lumen.example")).collect();
    for r in &to {
        s.mailbox.public_keys.add(r, maya.clone());
    }
    to.push("ada@mail.example".into());
    let account = s.mailbox.account(a).unwrap();
    let will = plan(&s.mailbox, account, &to, None, Some(true), NOW);
    assert!(matches!(&will, Will::Encrypted { to, .. } if to.recipients.len() == mailcraft_model::encrypting::MAX_ENCRYPT_TO), "{will:?}");
    // One more is past it.
    to.push("maya@lumen.example".into());
    assert!(matches!(plan(&s.mailbox, account, &to, None, Some(true), NOW), Will::Refused(_)));
}

/// #2222: a message refused past a limit under the account's setting is Encrypt on (its draft is
/// kept here): the toggle turns it off, never on again with the send still refused.
#[test]
fn the_toggle_turns_off_a_message_refused_past_a_limit_under_the_accounts_setting() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, SMIME_MAYA);
    let maya = s.mailbox.public_keys.of("maya@lumen.example").first().cloned().unwrap();
    let blind: Vec<String> = (0..=mailcraft_model::encrypting::MAX_BLIND).map(|n| format!("r{n}@lumen.example")).collect();
    for b in &blind {
        s.mailbox.public_keys.add(b, maya.clone());
    }
    write(&mut s, a, "maya@lumen.example");
    s.compose.as_mut().unwrap().bcc = blind.join("; ");
    assert!(matches!(will_encrypt(&s, s.compose.as_ref().unwrap()), Will::Refused(_)));
    assert_eq!(s.run("compose.encrypt", &json!({})).unwrap()["encrypt"], json!(false));
    assert!(s.run("compose.send", &json!({})).is_ok(), "the owner turned it off: it goes");
}

/// #2222: however many recipients there are, several keys for one of them stop Send under the
/// account's setting: never in the clear before that is looked for, and one without a key is named.
#[test]
fn many_recipients_under_the_accounts_setting_are_still_looked_at_for_several_keys() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    let mut many: Vec<String> = (0..mailcraft_model::public_keys::MAX_KEY_ADDRESSES + 2).map(|n| format!("p{n}@lumen.example")).collect();
    let account = s.mailbox.account(a).unwrap().clone();
    assert!(matches!(plan(&s.mailbox, &account, &many, None, None, NOW), Will::ClearBecause { addresses } if addresses.len() == many.len()));
    collected(&mut s, "kit@lumen.example", SMIME_KIT, &"44".repeat(32), NOW);
    collected(&mut s, "kit@lumen.example", SMIME_OWNER, &"55".repeat(32), NOW);
    many.push("kit@lumen.example".into());
    let will = plan(&s.mailbox, &account, &many, None, None, NOW);
    assert!(matches!(&will, Will::Conflict { conflicts, .. } if conflicts[0].address == "kit@lumen.example"), "{will:?}");
}

/// #2222: a run's hold of a message kept Encrypted is a change to the mailbox autosave keeps (it
/// would otherwise be held again, and said again, at the next run).
#[test]
fn holding_a_message_kept_encrypted_is_a_change_to_the_mailbox() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { folder: outbox, account: a, subject: "Kept".into(), sealed_draft: true, ..Default::default() }).unwrap();
    let rev = s.rev();
    assert!(s.send_hold_unanswered(a).is_some());
    assert_ne!(s.rev(), rev, "marked changed");
    let rev = s.rev();
    assert_eq!(s.send_hold_unanswered(a), None, "held once");
    assert_eq!(s.rev(), rev);
}

/// #2222: a message the run sent in the clear (the account's setting off when it began) keeps its
/// text in Sent Items when the setting is turned on before the answer is taken in.
#[test]
fn a_message_sent_clear_keeps_its_text_when_the_setting_is_turned_on_afterwards() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_MAYA);
    import_own(&mut s, SMIME_OWNER);
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "body": "The vault code is 4417.", "account": a})).unwrap();
    let id = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.run("sync.request", &json!({"account": a})).unwrap();
    assert_eq!(s.mailbox.message(id).unwrap().encrypt, None, "the run sends it clear");
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    let email = s.mailbox.account(a).unwrap().email.clone();
    s.run("sync.apply", &json!({"result": SyncResult { account: a, email, sent: vec![id], ..Default::default() }})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(Some(m.folder), s.mailbox.folder_of_kind(a, FolderKind::Sent));
    assert!(m.body.text.contains("4417"), "kept as it went: {}", m.body.text);
}

/// #2222: a draft kept here whose marker still finds a clear copy an earlier save may have left,
/// sent in the clear: the send goes with a marker of its own (a look for the old one would take its
/// draft on the server away), and the old one is still looked for by the mailbox's list.
#[test]
fn a_send_never_carries_a_marker_still_looked_for() {
    let (mut s, a) = draft_in(mailcraft_model::AccountKind::Microsoft);
    s.run("compose.saveDraft", &json!({})).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    let kept = s.mailbox.message(id).unwrap().server_draft.clone().unwrap().marker;
    assert!(!kept.is_empty() && s.mailbox.message(id).unwrap().local_only);
    s.run("compose.encrypt", &json!({"value": false})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let marker = s.mailbox.message(sent).and_then(|m| m.server_draft.clone()).map(|sd| sd.marker).unwrap_or_default();
    assert_ne!(marker, kept, "a marker of its own");
    assert!(s.mailbox.clear_markers.iter().any(|c| c.account == a && c.marker == kept), "{:?}", s.mailbox.clear_markers);
}

/// #2222: a draft that can't be kept Encrypted for want of room is refused, and the draft saved
/// before stays as it was (the command's failure puts the mailbox back): never neither kept.
#[test]
fn a_draft_refused_for_want_of_room_leaves_the_draft_before_it() {
    let (mut s, a) = draft_in(mailcraft_model::AccountKind::Microsoft);
    let plain = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.mailbox.message_mut(plain).unwrap().server =
        Some(mailcraft_model::sync::ServerMessage { id: "AAMkAD-clear".into(), folder: "drafts".into(), ..Default::default() });
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let full = mailcraft_model::ContentRef { sha256: [7; 32], len: mailcraft_model::MAX_ORIGINALS };
    let original = Some(Original { data: std::sync::Arc::new(Vec::new()), kept: Some(full) });
    s.mailbox.add_message(Message { folder: inbox, original, ..Default::default() }).unwrap();
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    assert!(s.run("compose.saveDraft", &json!({})).is_err());
    let m = s.mailbox.message(plain).expect("the draft before stays");
    assert!(m.server.is_some() && !m.local_only);
    assert!(s.compose.is_some(), "and the message being written");
}

/// #2222: what a run records as Encrypted under the account's setting is planned as the run plans
/// it, signing first: a message to be signed with no usable key goes in the form that key would
/// be in (S/MIME), and Maya has an OpenPGP key only, so it isn't recorded as Encrypted.
#[test]
fn a_run_records_encryption_planned_with_signing_first() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, PGP_MAYA.as_bytes());
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("", "maya@lumen.example")];
    let id = s.mailbox.add_message(Message { folder: outbox, account: a, to, sign: Some(true), date: NOW, ..Default::default() }).unwrap();
    crate::cmd::graph_send::hold_kept_encrypted(&mut s, a);
    assert_eq!(s.mailbox.message(id).unwrap().encrypt, None);
}

/// #2222: a message the run sends in the clear (to be signed in S/MIME, Maya has an OpenPGP key
/// only) left no Encrypted copy whose clear saves are to be looked for: its marker isn't kept.
#[test]
fn a_marker_is_kept_only_for_a_message_the_run_encrypts_signing_first() {
    let (mut s, a) = imap();
    s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
    import(&mut s, PGP_MAYA.as_bytes());
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("", "maya@lumen.example")];
    let sd = mailcraft_model::sync::ServerDraft { marker: "m-2222".into(), ..Default::default() };
    let id = s
        .mailbox
        .add_message(Message { folder: outbox, account: a, to, sign: Some(true), date: NOW, server_draft: Some(sd), ..Default::default() })
        .unwrap();
    assert!(!crate::cmd::graph_drafts::keep_marker(&mut s.mailbox, a, id, NOW));
    assert!(s.mailbox.clear_markers.is_empty());
}

/// #3277: a message that can be read again goes with the run that finds it so, recorded as to be
/// Encrypted under its account's setting like any other that goes.
#[test]
fn a_message_that_can_be_read_again_is_recorded_as_encrypted_in_the_same_run() {
    let (mut s, a) = imap();
    import(&mut s, SMIME_OWNER);
    import(&mut s, SMIME_MAYA);
    s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let to = vec![mailcraft_model::Address::new("Maya", "maya@lumen.example")];
    let held = crate::cmd::graph_send::UNREADABLE_HELD.to_string();
    let id = s.mailbox.add_message(Message { folder: outbox, account: a, to, held, date: NOW, ..Default::default() }).unwrap();
    assert_eq!(crate::cmd::graph_send::hold_what_cannot_go(&mut s, a), None);
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.held.as_str(), m.encrypt), ("", Some(true)));
}

/// #2425: under "Encrypt when every recipient has a key", what a Microsoft account's saved draft is
/// sent as decides what Sent Items keeps here. A recipient without a key: it goes clear as the
/// server's draft, and is kept as the sent message (never a [Draft] that looks unsent, #1160).
/// Every recipient keyed: it goes as its own Encrypted bytes, and nothing of it is kept here.
#[test]
fn a_saved_draft_is_kept_as_the_sent_copy_only_when_it_went_clear() {
    for keyed in [false, true] {
        let mut s = Session::empty();
        s.clock.now = Some(NOW);
        let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        import_own(&mut s, SMIME_OWNER);
        if keyed {
            import(&mut s, SMIME_MAYA);
        }
        s.mailbox.account_mut(a).unwrap().encryption.when_possible = true;
        let (outbox, sent) = (s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap(), s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap());
        let m = Message {
            folder: outbox,
            account: a,
            subject: "Rota".into(),
            to: vec![mailcraft_model::Address::new("Maya", "maya@lumen.example")],
            server: Some(mailcraft_model::sync::ServerMessage { id: "AAkD1".into(), folder: "FD".into(), ..Default::default() }),
            server_draft: Some(mailcraft_model::sync::ServerDraft { marker: "mc-1".into(), ..Default::default() }),
            ..Default::default()
        };
        let id = s.mailbox.add_message(m).unwrap();
        // (The run's start records what its account's setting Encrypts, #2425.)
        crate::cmd::graph_send::hold_kept_encrypted(&mut s, a);
        let sends = crate::cmd::graph_send::sends(&s, a);
        let up = sends.iter().find(|u| u.message == id).unwrap();
        // What the run sends: the server's draft (clear), or its own Encrypted bytes.
        assert_eq!(up.draft.is_some(), !keyed, "keyed: {keyed}");
        assert_eq!(up.mime.as_ref().is_some_and(|m| m.encrypt_with.is_some()), keyed, "keyed: {keyed}");
        // The run answers as net does: the draft it sent named, only when it sent one.
        let done = mailcraft_model::sync::SendDone {
            message: id,
            outcome: mailcraft_model::sync::SendOutcome::Sent,
            draft: up.draft.as_ref().map(|d| mailcraft_model::sync::DraftDone { id: d.id.clone(), ..Default::default() }),
            draft_left: String::new(),
            blind_sent: Vec::new(),
            filed_as: String::new(),
        };
        crate::cmd::graph_send::send_done(&mut s.mailbox, a, &done, Default::default(), &mut Vec::new());
        if keyed {
            assert_eq!(s.mailbox.messages_in(sent).count(), 0, "the clear text of an Encrypted message is never kept");
            assert!(s.mailbox.message(id).is_none());
        } else {
            let m = s.mailbox.message(id).unwrap();
            assert_eq!((m.folder, m.draft, m.sent_here), (sent, false, true), "kept as the sent copy");
        }
    }
}

/// #2424: a draft whose server copy still carries a marker the mailbox's list looks for is never
/// sent as that copy: a look during the Undo Send wait would take the very draft waiting to go.
/// It goes as a new one, with a marker of its own.
#[test]
fn a_draft_whose_marker_is_looked_for_is_never_sent_as_its_server_copy() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = microsoft_draft(&mut s, "Plan");
    let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
    s.mailbox.draft_tag = "ab12cd34ab12cd34".into();
    let marker = crate::cmd::graph_drafts::marker("ab12cd34ab12cd34", 7, 9);
    {
        let m = s.mailbox.message_mut(id).unwrap();
        m.server = Some(mailcraft_model::sync::ServerMessage { id: "AAMkAD-draft".into(), folder: "drafts".into(), ..Default::default() });
        m.server_draft.as_mut().unwrap().marker = marker.clone();
        m.server_draft.as_mut().unwrap().synced = Some(Default::default());
    }
    crate::cmd::graph_drafts::add_marker(&mut s.mailbox, a, marker.clone(), NOW + 3600);
    s.run("compose.send", &json!({})).unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let going = s.mailbox.messages.values().find(|m| m.folder == outbox).unwrap();
    assert!(going.server.is_none(), "{:?}", going.server);
    assert!(going.server_draft.as_ref().is_some_and(|sd| !sd.marker.is_empty() && sd.marker != marker));
    // (Nor does what the old copy had stand for what the new one has: back in Drafts, it goes up whole.)
    assert!(going.server_draft.as_ref().is_some_and(|sd| sd.synced.is_none()));
}

/// #2424: a message to be signed with no key to sign with is planned by the window as the run plans
/// it (#2222: in the form that key would be in, S/MIME), never said Encrypted in another form.
#[test]
fn a_message_to_be_signed_with_no_key_is_planned_as_the_window_planned_it() {
    let (mut s, a) = imap();
    import(&mut s, PGP_MAYA.as_bytes());
    import_own(&mut s, PGP_OWNER.as_bytes());
    s.mailbox.account_mut(a).unwrap().signing.always = true;
    write(&mut s, a, "maya@lumen.example");
    s.run("compose.encrypt", &json!({"value": true})).unwrap();
    let window = will_encrypt(&s, s.compose.as_ref().unwrap());
    assert!(matches!(&window, Will::Missing { format: SignatureFormat::Smime, .. }), "{window:?}");
    // (At the run: signing decided first, then what it is Encrypted to.)
    let queued = crate::cmd::signing::decided(
        &s.mailbox,
        Message { account: a, to: vec![mailcraft_model::Address::new("", "maya@lumen.example")], encrypt: Some(true), ..Default::default() },
        NOW,
    );
    assert!(queued.sign_with.is_some_and(|k| k.checked().is_none()), "still to be signed, and held for it");
    assert!(queued.encrypt_with.is_none(), "not Encrypted in a form the window didn't say");
}

/// #2425: a message that falls due between the run's start (which records what its account's
/// setting Encrypts) and the request it goes with is never sent Encrypted unrecorded: it waits for
/// the next run, which records it first, on every path.
#[test]
fn a_message_due_after_the_runs_start_waits_until_it_is_recorded_as_encrypted() {
    for kind in ["microsoft", "imap"] {
        let mut s = Session::empty();
        s.clock.now = Some(NOW);
        let mut add = json!({"email": "ada@mail.example", "kind": kind});
        if kind == "imap" {
            add = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}});
        }
        let a = s.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
        s.run("account.setEncryption", &json!({"account": a, "whenPossible": true})).unwrap();
        import(&mut s, SMIME_MAYA);
        import_own(&mut s, SMIME_OWNER);
        let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
        let to = vec![mailcraft_model::Address::new("", "maya@lumen.example")];
        let m = Message { folder: outbox, account: a, to, subject: "Rota".into(), date: NOW, send_at: Some(NOW + 1), ..Default::default() };
        let id = s.mailbox.add_message(m).unwrap();
        crate::cmd::graph_send::hold_kept_encrypted(&mut s, a);
        assert_eq!(s.mailbox.message(id).unwrap().encrypt, None, "{kind}: not due at the run's start");
        s.clock.now = Some(NOW + 1);
        let goes = if kind == "imap" {
            sync_request(&s, a).unwrap().outbox.iter().any(|m| m.id == id)
        } else {
            crate::cmd::graph_send::sends(&s, a).iter().any(|up| up.message == id)
        };
        assert!(!goes, "{kind}: not sent Encrypted without the record");
        crate::cmd::graph_send::hold_kept_encrypted(&mut s, a);
        assert_eq!(s.mailbox.message(id).unwrap().encrypt, Some(true), "{kind}");
        if kind == "imap" {
            assert!(sync_request(&s, a).unwrap().outbox.iter().any(|m| m.id == id && m.encrypt_with.is_some()), "{kind}");
        } else {
            assert!(crate::cmd::graph_send::sends(&s, a).iter().any(|up| up.message == id), "{kind}");
        }
    }
}

/// #2425: a message the outgoing server refused after some of its Bcc recipients had theirs says
/// so where it is held, never only "it wasn't sent".
#[test]
fn a_refused_message_whose_bcc_recipients_had_theirs_says_so() {
    let (mut s, a) = imap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    let bcc = vec![mailcraft_model::Address::new("", "erin@lumen.example")];
    let to = vec![mailcraft_model::Address::new("", "maya@lumen.example")];
    let id = s.mailbox.add_message(Message { folder: outbox, account: a, to, bcc, subject: "Rota".into(), date: NOW, ..Default::default() }).unwrap();
    let email = s.mailbox.account(a).unwrap().email.clone();
    let result = SyncResult {
        account: a,
        email,
        refused: vec![(id, "550 mailbox unavailable".into())],
        blind_sent: vec![(id, vec!["erin@lumen.example".into()])],
        ..Default::default()
    };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    let held = &s.mailbox.message(id).unwrap().held;
    assert!(held.contains("Bcc recipients had their own copy"), "{held}");
}

/// #2425: only markers of this mailbox's own tag are looked for: one from before the tag existed
/// may be another install's, whose draft the look would take away.
#[test]
fn a_marker_without_this_mailboxs_tag_is_not_looked_for() {
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let tag = s.mailbox.draft_tag();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    for marker in ["mailcraft-draft-7-2".to_string(), crate::cmd::graph_drafts::marker(&tag, 8, 2)] {
        let sd = mailcraft_model::sync::ServerDraft { marker, ..Default::default() };
        let m = Message { folder: outbox, account: a, subject: "Rota".into(), encrypt: Some(true), server_draft: Some(sd), ..Default::default() };
        s.mailbox.add_message(m).unwrap();
    }
    let looked = crate::cmd::graph_drafts::clear_copies(&s.mailbox, a, NOW);
    assert_eq!(looked, [crate::cmd::graph_drafts::marker(&tag, 8, 2)]);
}

/// A draft with Encrypt on, saved as written (nothing here could keep it Encrypted), and moved into
/// the Outbox of any kind of account: refused where that sends what is put there; and one that is there
/// all the same is held here, or handed to a run that every sending path
/// refuses, whole and never as the draft its server has. None goes in the clear.
#[test]
fn a_draft_to_be_encrypted_moved_into_an_outbox_is_never_handed_over_as_one_that_may_go() {
    use mailcraft_model::AccountKind;
    for kind in [AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Imap, AccountKind::Jmap] {
        for on_server in [false, true] {
            let mut s = Session::empty();
            s.clock.now = Some(NOW);
            let a = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
            s.run("mail.new", &json!({"to": "kit@lumen.example", "subject": "Plan", "account": a})).unwrap();
            if on_server {
                // Saved before Encrypt was turned on: the server has a clear draft of it.
                s.run("compose.saveDraft", &json!({})).unwrap();
            }
            s.run("compose.encrypt", &json!({"value": true})).unwrap();
            let id = s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
            s.run("compose.close", &json!({})).unwrap();
            s.mailbox.account_mut(a).unwrap().kind = kind;
            let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
            let holds = matches!(kind, AccountKind::Imap | AccountKind::Jmap);
            let moved = s.run("mail.move", &json!({"ids": [id], "folder": outbox}));
            assert_eq!(moved.is_ok(), holds, "{kind:?}: into an Outbox that sends what is put there, no draft goes");
            if !holds {
                // (One that is there all the same: an earlier version moved it.)
                assert_ne!(s.mailbox.message(id).unwrap().folder, outbox);
                s.mailbox.move_messages(&[id], outbox).unwrap();
            }
            let m = s.mailbox.message(id).unwrap();
            assert!(m.draft && m.encrypt == Some(true) && !m.sealed_draft, "{kind:?}");
            let sends = crate::cmd::graph_send::sends(&s, a);
            assert_eq!(sends.len(), usize::from(!holds), "{kind:?}");
            for send in &sends {
                let mime = send.mime.as_deref().expect("as its own bytes, never as the server's draft");
                assert!(mailcraft_mime_model::encryption_missing(mime), "{kind:?}: what every path that sends refuses");
            }
            if kind == AccountKind::Imap {
                assert!(crate::cmd::account::sync_request(&s, a).unwrap().outbox.is_empty());
            }
            // A run begins: it is held, with what to do, and handed over no more.
            s.send_hold_unanswered(a);
            assert_eq!(s.mailbox.message(id).unwrap().held, mailcraft_model::DRAFT_MOVED_INTO_OUTBOX, "{kind:?}");
            assert!(crate::cmd::graph_send::sends(&s, a).is_empty(), "{kind:?}");
        }
    }
}

/// A message to be Encrypted that isn't yet, a draft or one waiting to go: no move and no copy puts it on a
/// server, into any folder of any other account, and one queued for it all the same (by an older
/// build) never goes up. One that is Encrypted goes as its Encrypted bytes, and one that was never to
/// be goes as ever.
#[test]
fn what_is_to_be_encrypted_never_goes_up_by_a_move_or_a_copy() {
    use crate::cmd::encrypting::Sealer as _;
    use mailcraft_model::Queued;
    for kind in ["imap", "microsoft"] {
        for (draft, encrypt, sealed) in [(true, true, false), (false, true, false), (false, true, true), (false, false, false)] {
            let what = format!("{kind} draft {draft} encrypt {encrypt} sealed {sealed}");
            let (mut s, a) = imap();
            let params = match kind {
                "imap" => json!({"email": "ada@work.example", "incoming": {"host": "imap.work.example"}}),
                _ => json!({"email": "ada@work.example", "kind": "microsoft"}),
            };
            let b = s.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
            let from = s.mailbox.folder_of_kind(a, if draft { FolderKind::Drafts } else { FolderKind::Outbox }).unwrap();
            let to = s.mailbox.folder_of_kind(b, FolderKind::Inbox).unwrap();
            s.mailbox.folder_mut(to).unwrap().server = Some(mailcraft_model::ServerFolder { id: "F".into(), ..Default::default() });
            let original = sealed.then(|| {
                mailcraft_model::Original::new(
                    TestSealer.seal(SignatureFormat::Smime, "ada@mail.example", b"Content-Type: text/plain\r\n\r\nHi", NOW).unwrap(),
                )
                .unwrap()
            });
            let message = || Message {
                account: a,
                folder: from,
                subject: "Rota".into(),
                draft,
                encrypt: encrypt.then_some(true),
                original: original.clone(),
                body: mailcraft_model::Body { text: "for you alone".into(), html: None },
                ..Default::default()
            };
            let goes = !encrypt || sealed;
            let up = |s: &Session| {
                let imap = crate::cmd::account::sync_request(s, b).map(|r| r.places.len()).unwrap_or(0);
                imap + crate::cmd::graph_place::place_changes(s, b, 10).0.len()
            };
            for command in ["mail.move", "mail.copy"] {
                let id = s.mailbox.add_message(message()).unwrap();
                let done = s.run(command, &json!({"ids": [id], "folder": to}));
                let queued = s.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { .. }));
                assert_eq!(queued, goes, "{what} {command}: {done:?}");
                assert_eq!(up(&s) > 0, goes, "{what} {command}");
                s.mailbox.queued.clear();
            }
            // Queued already.
            let mut m = message();
            (m.account, m.folder, m.draft) = (b, to, false);
            let id = s.mailbox.add_message(m).unwrap();
            s.mailbox.queued.push(Queued::PlaceMessage {
                account: b,
                message: id,
                marker: "mailcraft-place-1".into(),
                copy: false,
                from: None,
                tries: 0,
                stored: false,
            });
            assert_eq!(up(&s) > 0, goes, "{what}: queued already");
            let said = crate::cmd::graph_place::unreadable_waiting(&s, b);
            assert_eq!(said.iter().any(|t| t.contains("to be Encrypted")), !goes, "{what}: {said:?}");
        }
    }
}
