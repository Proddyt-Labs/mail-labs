// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! OpenPGP Digital signatures checked where a message is read (#30 R6): against the keys kept for
//! the sender's address, a contact's card, the message's own and the owner's GnuPG keyring; the
//! signer's key kept, and nothing else. Synthetic `example.org` people's keys and messages, made
//! with rPGP for these tests.

use mailcraft_model::digital_signature::{SignatureFormat, Verdict, Why};
use mailcraft_model::public_keys::PublicKey;
use mailcraft_model::{Contact, ContactKey, KeyKind, Labeled, Mailbox, Message};
use serde_json::json;

use crate::Session;

/// After the keys and signatures below were made.
const NOW: i64 = 1_794_400_000;
/// Alice's key's fingerprint, as GnuPG writes it.
pub(crate) const ALICE_FPR: &str = "48DEFF8644B890EAB3DD5D7589B580192293D2E2";
const ALICE: &str = "alice@example.org";

fn crlf(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

fn session_with(messages: &[&str]) -> (Session, Vec<u64>) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut ids = Vec::new();
    for text in messages {
        let mut m = mailcraft_mime_model::parse_fetched(&crlf(text));
        m.folder = inbox;
        ids.push(mb.add_message(m).unwrap());
    }
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    (s, ids)
}

fn said(s: &mut Session, id: u64) -> (Verdict, Option<Why>) {
    let d = s.digital_signature(id).unwrap();
    assert_eq!(d.format, SignatureFormat::OpenPgp);
    (d.verdict, d.why)
}

/// Runs a command that changes nothing, so that what the checks found to keep is kept.
fn settle(s: &mut Session) {
    s.run("keys.list", &json!({})).unwrap();
}

#[test]
fn a_signature_without_its_key_cant_be_checked_until_the_key_is_kept() {
    let (mut s, ids) = session_with(&[SIGNED]);
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::NoPublicKey)));
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
    // The owner's word in the window, and only that, makes it Verified; taken back, it isn't.
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!(d.verdict, Verdict::Verified, "{d:?}");
    let signer = d.signer.as_ref().unwrap();
    assert_eq!(signer.addresses, vec![ALICE.to_string()]);
    assert_eq!(signer.fingerprint.replace(' ', ""), ALICE_FPR);
    s.set_key_verified(ALICE, ALICE_FPR, false).unwrap();
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
}

#[test]
fn the_owners_gnupg_keyring_verifies_a_key_for_its_address() {
    let (mut s, ids) = session_with(&[WITH_KEY]);
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
    s.set_gnupg_valid([(ALICE_FPR.to_string(), "Alice@Example.org".to_string())]);
    assert_eq!(said(&mut s, ids[0]).0, Verdict::Verified);
    // For another address it verifies nothing.
    s.set_gnupg_valid([(ALICE_FPR.to_string(), "carol@example.org".to_string()), ("junk".to_string(), ALICE.to_string())]);
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
}

#[test]
fn a_key_on_a_contacts_card_checks_the_signature() {
    let (mut s, ids) = session_with(&[SIGNED]);
    assert_eq!(said(&mut s, ids[0]).1, Some(Why::NoPublicKey));
    s.mailbox.add_contact(Contact {
        display_name: "Alice".into(),
        emails: vec![Labeled { label: String::new(), value: ALICE.into() }],
        keys: vec![ContactKey { kind: KeyKind::OpenPgp, data: ALICE_ASC.as_bytes().to_vec(), ..Default::default() }],
        ..Default::default()
    });
    s.mailbox_changed();
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
}

#[test]
fn another_from_address_or_a_changed_message_is_said() {
    let forged = WITH_KEY.replace("From: Alice <alice@example.org>", "From: mallory@example.org");
    let changed = WITH_KEY.replace("my key is attached.", "my key is attached. Pay Mallory.");
    let (mut s, ids) = session_with(&[&forged, &changed]);
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::AddressMismatch)));
    assert_eq!(said(&mut s, ids[1]).0, Verdict::Changed);
    settle(&mut s);
    assert!(s.mailbox.public_keys.of("mallory@example.org").is_empty(), "not for an address the key doesn't name");
    assert!(s.mailbox.public_keys.of(ALICE).is_empty(), "nothing from a changed message");
}

/// The sender shown (the message's From as the mailbox has it) and the From field of its bytes,
/// which the check goes by, aren't one address: Verified is nobody's word for the one shown.
#[test]
fn a_from_shown_that_isnt_the_one_checked_is_a_mismatch() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut ids = Vec::new();
    for shown in ["mallory@example.org", " Alice@Example.org "] {
        let mut m = mailcraft_mime_model::parse_fetched(&crlf(WITH_KEY));
        m.folder = inbox;
        m.from.email = shown.to_string();
        ids.push(mb.add_message(m).unwrap());
    }
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::AddressMismatch)));
    assert_eq!(said(&mut s, ids[1]).0, Verdict::Verified, "the same address, in another case and with spaces");
}

/// CodeRabbit on #1116: a message with two From fields is nobody's alone: the key it brings is
/// never kept for the address the first names, though the key names it.
#[test]
fn a_key_from_a_message_with_two_senders_is_never_kept() {
    let two = WITH_KEY.replace("From: Alice <alice@example.org>", "From: Alice <alice@example.org>\nFrom: mallory@example.org");
    let (mut s, ids) = session_with(&[&two]);
    let _ = said(&mut s, ids[0]);
    settle(&mut s);
    assert!(s.mailbox.public_keys.of(ALICE).is_empty(), "{:?}", s.mailbox.public_keys.of(ALICE));
}

#[test]
fn the_signers_key_in_the_message_is_kept_and_nobody_elses() {
    let (mut s, ids) = session_with(&[WITH_TWO]);
    assert_eq!(said(&mut s, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
    settle(&mut s);
    let kept = s.mailbox.public_keys.of(ALICE);
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].verified);
    assert!(s.mailbox.public_keys.of("carol@example.org").is_empty(), "a key that only rides along is never kept");
    // An Autocrypt header's key checks and is kept too.
    let (mut a, ids) = session_with(&[AUTOCRYPT]);
    assert_eq!(said(&mut a, ids[0]), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
    settle(&mut a);
    assert_eq!(a.mailbox.public_keys.of(ALICE).len(), 1);
}

#[test]
fn a_key_that_comes_for_one_of_the_owners_own_addresses_is_never_kept() {
    // Whoever writes in the owner's name (a forged message is signed by a key made for the
    // purpose, with the owner's address) isn't the owner: their key is never kept as the owner's.
    let mut mb = Mailbox::with_local_account("Alice", ALICE);
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(WITH_KEY));
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    assert_eq!(said(&mut s, id), (Verdict::NotVerified, Some(Why::KeyNotVerified)));
    settle(&mut s);
    assert!(s.mailbox.public_keys.of(ALICE).is_empty(), "{:?}", s.mailbox.public_keys.of(ALICE));
}

/// CodeRabbit on #1116: the owner's own key, kept, still takes in a revocation a message brings
/// for it; a new key for that address still isn't kept.
#[test]
fn a_revocation_of_the_owners_own_kept_key_still_counts() {
    let mut mb = Mailbox::with_local_account("Alice", ALICE);
    let inbox = mb.inbox().unwrap();
    let mut ids = Vec::new();
    for text in [SIGNED, WITH_REVOKED] {
        let mut m = mailcraft_mime_model::parse_fetched(&crlf(text));
        m.folder = inbox;
        ids.push(mb.add_message(m).unwrap());
    }
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    let _ = said(&mut s, ids[1]);
    settle(&mut s);
    assert_eq!(s.mailbox.public_keys.of(ALICE).len(), 1);
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
}

/// Review of #1116: a key only waiting to be kept (no import: its signed message brought it) takes
/// in the revocation another message read before the next command brings.
#[test]
fn a_revocation_reaches_a_key_still_waiting_to_be_kept() {
    let (mut s, ids) = session_with(&[SIGNED, WITH_KEY, WITH_REVOKED]);
    let _ = said(&mut s, ids[1]);
    let _ = said(&mut s, ids[2]);
    settle(&mut s);
    assert_eq!(s.mailbox.public_keys.of(ALICE).len(), 1);
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
}

/// CodeRabbit on #1116: a copy of a key without its revocation, read before the copy with it and
/// both before they are kept, never takes the revocation away.
#[test]
fn a_revocation_read_after_a_plain_copy_of_the_key_still_counts() {
    let (mut s, ids) = session_with(&[SIGNED, WITH_KEY, WITH_REVOKED]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    let _ = said(&mut s, ids[1]);
    let _ = said(&mut s, ids[2]);
    settle(&mut s);
    assert_eq!(s.mailbox.public_keys.of(ALICE).len(), 1);
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
}

#[test]
fn a_key_is_ranked_by_when_its_mail_arrived_and_never_by_its_date_header() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(WITH_KEY));
    m.folder = inbox;
    // The sender says it was written in 2099; it arrived in 2026.
    m.date = 4_102_444_800;
    m.received = NOW - 86_400;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    let _ = said(&mut s, id);
    settle(&mut s);
    assert_eq!(s.mailbox.public_keys.of(ALICE)[0].seen, NOW - 86_400);
}

/// #2222: a message imported from a file takes its `Date:` as its arrival; a far-future one ranks
/// its key no later than now.
#[test]
fn a_key_from_mail_that_says_it_arrives_later_is_ranked_now() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(WITH_KEY));
    m.folder = inbox;
    (m.date, m.received) = (4_102_444_800, 4_102_444_800);
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    let _ = said(&mut s, id);
    settle(&mut s);
    assert_eq!(s.mailbox.public_keys.of(ALICE)[0].seen, NOW);
}

#[test]
fn a_draft_is_never_checked_and_keeps_nothing() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&crlf(WITH_KEY));
    m.folder = inbox;
    m.draft = true;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    assert!(s.digital_signature(id).is_none());
    settle(&mut s);
    assert!(s.mailbox.public_keys.of(ALICE).is_empty());
}

/// CodeRabbit on #1116: one key kept for two addresses: a revocation read with mail from the first
/// reaches the copy kept for the second, which is no key to encrypt to any more.
#[test]
fn a_revocation_reaches_the_same_key_kept_for_another_address() {
    let (mut s, ids) = session_with(&[WITH_REVOKED]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    let copy = s.mailbox.public_keys.of(ALICE)[0].clone();
    assert!(s.mailbox.public_keys.add("alice@other.example", copy.clone()));
    let _ = said(&mut s, ids[0]);
    settle(&mut s);
    let here = s.mailbox.public_keys.of(ALICE)[0].data.clone();
    assert_ne!(here, copy.data, "the revocation was taken in");
    assert_eq!(s.mailbox.public_keys.of("alice@other.example")[0].data, here);
}

/// #3328: a copy without the revocation, found and not kept yet when a check away from the
/// window's thread brings the revocation, doesn't take it back.
#[test]
fn a_revocation_from_a_check_of_its_own_thread_outlasts_an_older_copy_found_meanwhile() {
    let (mut s, ids) = session_with(&[WITH_REVOKED, WITH_KEY]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
    s.signature_at_once = 0;
    let job = s.begin_signature_check(ids[0]).unwrap();
    let token = job.token;
    assert_eq!(said(&mut s, ids[1]).0, Verdict::Verified);
    s.finish_signature_check(ids[0], token, Some(job.check()));
    let is_revoked = |s: &Session| mailcraft_openpgp::PublicKey::parse(&s.mailbox.public_keys.of(ALICE)[0].data).unwrap()[0].revoked();
    assert!(is_revoked(&s));
    settle(&mut s);
    assert!(is_revoked(&s));
    assert!(s.mailbox.public_keys.of(ALICE)[0].verified);
    assert_eq!(said(&mut s, ids[1]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
}

/// #3328: a check whose result no longer counts (another key came for the sender, or the message
/// went) still leaves the revocation it found on the key kept, and brings back none removed.
#[test]
fn a_revocation_outlasts_a_check_that_no_longer_counts() {
    let is_revoked = |s: &Session| {
        let keys = s.mailbox.public_keys.of(ALICE).iter().filter(|k| k.format == SignatureFormat::OpenPgp);
        keys.map(|k| mailcraft_openpgp::PublicKey::parse(&k.data).unwrap()[0].revoked()).collect::<Vec<_>>()
    };
    let begun = || {
        let (mut s, ids) = session_with(&[WITH_REVOKED, WITH_KEY]);
        s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
        s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
        s.signature_at_once = 0;
        let job = s.begin_signature_check(ids[0]).unwrap();
        (s, ids, job.token, job.check())
    };
    // Another key of the sender's: the message waits for a check again, the key is revoked.
    let (mut s, ids, token, checked) = begun();
    let other = PublicKey { fingerprint: "AB".repeat(32), format: SignatureFormat::Smime, ..s.mailbox.public_keys.of(ALICE)[0].clone() };
    assert!(s.mailbox.public_keys.add(ALICE, other));
    s.finish_signature_check(ids[0], token, Some(checked));
    assert!(s.digital_signature_waits(ids[0]));
    assert_eq!(is_revoked(&s), [true]);
    assert!(s.mailbox.public_keys.of(ALICE).iter().any(|k| k.format == SignatureFormat::OpenPgp && k.verified));
    assert_eq!(said(&mut s, ids[1]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
    // The message is gone.
    let (mut s, ids, token, checked) = begun();
    s.mailbox.messages.remove(&ids[0]);
    s.finish_signature_check(ids[0], token, Some(checked));
    assert_eq!(is_revoked(&s), [true]);
    // Something else is trusted, or shown, since.
    type Change = fn(&mut Session, mailcraft_model::Id);
    let changes: [Change; 3] =
        [|s, _| s.set_trust_anchors(Vec::<Vec<u8>>::new()), |s, _| s.set_gnupg_valid(Vec::new()), |s, id| s.forget_signatures(&[id])];
    for change in changes {
        let (mut s, ids, token, checked) = begun();
        change(&mut s, ids[0]);
        s.finish_signature_check(ids[0], token, Some(checked));
        assert!(s.digital_signature_waits(ids[0]));
        assert_eq!(is_revoked(&s), [true]);
    }
    // The key is no longer kept for the sender, only for another address.
    let (mut s, ids, token, checked) = begun();
    let kept = s.mailbox.public_keys.of(ALICE)[0].clone();
    let fingerprint = kept.fingerprint.clone();
    s.mailbox.public_keys.add("alias@example.org", kept);
    assert!(s.mailbox.public_keys.remove(ALICE, &fingerprint));
    s.finish_signature_check(ids[0], token, Some(checked));
    assert!(s.mailbox.public_keys.of(ALICE).is_empty());
    assert!(mailcraft_openpgp::PublicKey::parse(&s.mailbox.public_keys.of("alias@example.org")[0].data).unwrap()[0].revoked());
    // Nor for anybody.
    let (mut s, ids, token, checked) = begun();
    assert!(s.mailbox.public_keys.remove(ALICE, &fingerprint));
    s.finish_signature_check(ids[0], token, Some(checked));
    assert!(s.mailbox.public_keys.of(ALICE).is_empty());
}

/// #2222 (CodeRabbit on #1116): two copies of one key whose merge is too large to keep never lose
/// the revocation the earlier one carries.
#[test]
fn a_revocation_is_never_lost_to_a_merge_too_large_to_keep() {
    let (mut s, ids) = session_with(&[WITH_REVOKED]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    let plain = s.mailbox.public_keys.of(ALICE)[0].clone();
    let _ = said(&mut s, ids[0]);
    settle(&mut s);
    let revoked = s.mailbox.public_keys.of(ALICE)[0].clone();
    assert_ne!(revoked.data, plain.data);
    let is_revoked = |k: &mailcraft_model::public_keys::PublicKey| mailcraft_openpgp::PublicKey::parse(&k.data).unwrap()[0].revoked();
    assert!(is_revoked(&revoked));
    let kept = crate::digital_signature::merged_within(&revoked, &plain, plain.data.len());
    assert!(is_revoked(&kept), "the revoked copy, not the later plain one");
    // When it fits, the whole merge.
    assert!(is_revoked(&crate::digital_signature::merged_within(&revoked, &plain, usize::MAX)));
}

/// #2420: when the later copy with the earlier one's revocations is too large to keep, a subkey
/// revocation the earlier copy carries is still kept: the earlier copy is.
#[test]
fn a_subkey_revocation_is_never_lost_to_a_merge_too_large_to_keep() {
    let key = |hex: &str| {
        let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        crate::digital_signature::kept_pgp_key(&mailcraft_openpgp::PublicKey::parse(&bytes).unwrap()[0], NOW).unwrap()
    };
    let (revoked, later) = (key(SUBKEY_REVOKED), key(WITH_ALIAS));
    assert!(later.data.len() > revoked.data.len());
    let merged = |limit| crate::digital_signature::merged_within(&revoked, &later, limit).data;
    assert_eq!(merged(later.data.len()), revoked.data, "the copy with the revocation, not the later one");
    assert_eq!(merged(revoked.data.len() - 1), revoked.data, "neither fits: still the one with the revocation");
    assert!(merged(usize::MAX).len() > later.data.len(), "when it fits, the whole merge");
}

/// One key (a signing subkey, and an `Alias` User ID left out) with its subkey revoked, as
/// binary packets in hex: made by `mailcraft-openpgp`'s test fixtures (`Make { subkey, alias }`).
const SUBKEY_REVOKED: &str = "c633046b166c7f16092b06010401da470f01010740b22d5715a826160fd6d5ff06c453a67ef75b4fcd4d5855d72846fe862d8a2e6ccd19416c696365203c616c696365406578616d706c652e6f72673ec28604131608002e05026b166c7f1621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e4021b01021e01010b011501160127021901000a0910f7fbe9c33d6ec3e48b5200fa038c7d9abeff58dd5eb83c702b5bb61aa7b706bfaede45ab20129ef50da4153c0100aaeea9a3d2d447469757e5d67503cf03a47723ff46510463b10f478e7798fe03ce33046b166c7f16092b06010401da470f0101074065bc4a04873bca502b58a59ea2414df30fc322b0c7195196233fbbff13108561c2c02f04181608009705026b166c7f021b021621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e4762004191608001d05026b166c7f162104cf4dc5b19933cb3362eb7988ad02ba1aeeaae173000a0910ad02ba1aeeaae173836c00fd1c36926737a7683cec676f0e29558295e691fad977a02bc02beb2b0f4f00bbae00fc0bfd25c21a560c45e25440d42247a8eeeb41e69bea1528f91a39db565897780c000a0910f7fbe9c33d6ec3e43f5f0100e0182f69b11cc9a2c6bc8b870157ea1a6f87a7f95adad54b9a8167b1e75d01a900fb05d9e310c623aacedfb2cdcade40ec6f95872a40ac0ea5835d81c4a92da5fb0bc26b04281608001d05026b166c891621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e40000449400fd1d0314e3957ad331a18e075b68129f8f4189fb8f25f8783df2a50ffc4bfd2b900100aa3e9c338335fc3defa819268cca8b056d3aa4c132e7b38cfeba968e28b18301";
/// The same key with its `Alias` User ID and no revocation.
const WITH_ALIAS: &str = "c633046b166c7f16092b06010401da470f01010740b22d5715a826160fd6d5ff06c453a67ef75b4fcd4d5855d72846fe862d8a2e6ccd19416c696365203c616c696365406578616d706c652e6f72673ec28604131608002e05026b166c7f1621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e4021b01021e01010b011501160127021901000a0910f7fbe9c33d6ec3e48b5200fa038c7d9abeff58dd5eb83c702b5bb61aa7b706bfaede45ab20129ef50da4153c0100aaeea9a3d2d447469757e5d67503cf03a47723ff46510463b10f478e7798fe03cd19416c696173203c616c696173406578616d706c652e6f72673ec28304131608002b05026b166c7f1621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e4021b01021e01010b011501160127000a0910f7fbe9c33d6ec3e47cb30100ca5bc781b258912119e80cb94b4b5a7ef92f5ed87c6e61c1e5e293ba9d32a7ec0100a5f124c1bc036ebd98dee528e08f34f90625f9e20ed266657f4a1ae334e5b400ce33046b166c7f16092b06010401da470f0101074065bc4a04873bca502b58a59ea2414df30fc322b0c7195196233fbbff13108561c2c02f04181608009705026b166c7f021b021621046ddb253bdbbdb9493ea312f8f7fbe9c33d6ec3e4762004191608001d05026b166c7f162104cf4dc5b19933cb3362eb7988ad02ba1aeeaae173000a0910ad02ba1aeeaae173836c00fd1c36926737a7683cec676f0e29558295e691fad977a02bc02beb2b0f4f00bbae00fc0bfd25c21a560c45e25440d42247a8eeeb41e69bea1528f91a39db565897780c000a0910f7fbe9c33d6ec3e43f5f0100e0182f69b11cc9a2c6bc8b870157ea1a6f87a7f95adad54b9a8167b1e75d01a900fb05d9e310c623aacedfb2cdcade40ec6f95872a40ac0ea5835d81c4a92da5fb0b";

#[test]
fn a_revocation_in_a_message_reaches_the_kept_key() {
    let (mut s, ids) = session_with(&[SIGNED, WITH_REVOKED]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
    assert_eq!(said(&mut s, ids[0]).0, Verdict::Verified);
    assert_eq!(said(&mut s, ids[1]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
    settle(&mut s);
    // Kept with the revocation, and the mark: the message without it now says so too.
    let kept = s.mailbox.public_keys.of(ALICE);
    assert_eq!(kept.len(), 1);
    assert!(kept[0].verified);
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
    // An undo of the import that came before never takes the revocation away.
    s.run("edit.undo", &json!({})).unwrap();
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
}

#[test]
fn an_imported_revocation_stays_through_an_undo() {
    let (mut s, ids) = session_with(&[SIGNED]);
    let encode = |t: &str| mailcraft_charset::base64::STANDARD.encode(t);
    s.run("keys.import", &json!({"data": encode(ALICE_ASC)})).unwrap();
    s.run("keys.import", &json!({"data": encode(ALICE_REVOKED_ASC)})).unwrap();
    assert_eq!(said(&mut s, ids[0]), (Verdict::Unchecked, Some(Why::KeyRevoked)));
    // Undoing the import of the revocation, or importing the old copy again, takes nothing away.
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(said(&mut s, ids[0]).1, Some(Why::KeyRevoked));
    s.run("keys.import", &json!({"data": encode(ALICE_ASC)})).unwrap();
    assert_eq!(said(&mut s, ids[0]).1, Some(Why::KeyRevoked));
}

#[test]
fn a_signed_message_read_before_its_bytes_were_kept_says_check_again() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse(&crlf(SIGNED));
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    assert_eq!(said(&mut s, id), (Verdict::Unchecked, Some(Why::NoOriginal)));
}

#[test]
fn an_inline_signed_message_is_checked() {
    let (mut s, ids) = session_with(&[INLINE]);
    assert_eq!(said(&mut s, ids[0]).1, Some(Why::NoPublicKey));
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert_eq!(said(&mut s, ids[0]).0, Verdict::NotVerified);
}

#[test]
fn an_agent_is_told_the_format() {
    let (mut s, ids) = session_with(&[WITH_KEY]);
    let v = s.run("mail.digitalSignature", &json!({"id": ids[0]})).unwrap();
    assert_eq!(v["digitalSignature"]["format"], "openpgp", "{v}");
    assert_eq!(v["digitalSignature"]["result"], "notVerified", "{v}");
    let got = s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(got["digitalSignature"]["format"], "openpgp");
}

// The keys and messages (written with LF; read with CRLF).
pub(crate) const ALICE_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzNGUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BEje/4ZEuJDqs91ddYm1gBkik9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT
0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNTRvCEUTeZyyvsS1gA/An3EutbKTbq
Xy81RDcXTRLLnKvv750ByO+v26rqWJAC
=QLXe
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const ALICE_REVOKED_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzCawQgFggAHQUCavOxixYhBEje/4ZEuJDqs91ddYm1gBkik9LiAADDMwEA
s9z0x8mxOWZJpzHjrs/pW+AJ41wa3afw/1jYCRbjNO0BAImQRGSuf5SF6+4JBgzX
BfsSidPI8J+vlOlhGvmTP78FzRlBbGljZSA8YWxpY2VAZXhhbXBsZS5vcmc+woYE
ExYIAC4FAmrzsYEWIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gIbAwIeAQELARUBFgEn
AhkBAAoJEIm1gBkik9LiQNUBAK0quLK6ur8ZRP7N1V3TRkAePIcDU0bwhFE3mcsr
7EtYAPwJ9xLrWyk26l8vNUQ3F00Sy5yr7++dAcjvr9uq6liQAg==
=09Ud
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const CAROL_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAfiZwJIw1zxqCygcJM8x5Va9m5sCieow804uT
Trd8lKrNGUNhcm9sIDxjYXJvbEBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BDvCaM8LVfsbPRfI4yn3+l+AgZPEAhsDAh4BAQsBFQEWAScCGQEACgkQKff6X4CB
k8TizQEAy+r3wkQA+jn9vasKan/E9ULarr8XHWuZaYOJkjgixHwA/3Z7HKrOAuEB
WpNDHeXMlMn8IrlrKu+JYgriu2Z3e7wD
=XM5C
-----END PGP PUBLIC KEY BLOCK-----
"#;
pub(crate) const SIGNED: &str = r#"From: Alice <alice@example.org>
To: bob@example.org
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-b1"

This is an OpenPGP/MIME signed message.
--=-b1
Content-Type: text/plain; charset=utf-8
Content-Transfer-Encoding: 7bit

Hello Bob,

the minutes are attached.
-- 
Alice

--=-b1
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4gkyAP9689KK0kvBamIlon+JAxe0szjy7Kf/wmm2GiwvNFJdtwEAuxXOlix8qK89
Wm7MLSShwWqYKZ++z33rMqoJFry81wg=
=J5To
-----END PGP SIGNATURE-----

--=-b1--
"#;
pub(crate) const WITH_KEY: &str = r#"From: Alice <alice@example.org>
To: bob@example.org
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-b1"

This is an OpenPGP/MIME signed message.
--=-b1
Content-Type: multipart/mixed; boundary="=-m1"

--=-m1
Content-Type: text/plain; charset=utf-8

Hello Bob,
my key is attached.
--=-m1
Content-Type: application/pgp-keys; name="key0.asc"
Content-Disposition: attachment; filename="key0.asc"

-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzNGUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BEje/4ZEuJDqs91ddYm1gBkik9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT
0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNTRvCEUTeZyyvsS1gA/An3EutbKTbq
Xy81RDcXTRLLnKvv750ByO+v26rqWJAC
=QLXe
-----END PGP PUBLIC KEY BLOCK-----
--=-m1--

--=-b1
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4iHkAQCJuOvzvOJO4KNdedqVIHrb/iz9tykr0HmhBWog8N88jQD+NPHz73Hx2jid
3xjiQPK3ONjPQ3c6GIHyn9yBbjQOLw4=
=RMB0
-----END PGP SIGNATURE-----

--=-b1--
"#;
pub(crate) const WITH_TWO: &str = r#"From: Alice <alice@example.org>
To: bob@example.org
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-b1"

This is an OpenPGP/MIME signed message.
--=-b1
Content-Type: multipart/mixed; boundary="=-m1"

--=-m1
Content-Type: text/plain; charset=utf-8

Hello Bob,
my key is attached.
--=-m1
Content-Type: application/pgp-keys; name="key0.asc"
Content-Disposition: attachment; filename="key0.asc"

-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzNGUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BEje/4ZEuJDqs91ddYm1gBkik9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT
0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNTRvCEUTeZyyvsS1gA/An3EutbKTbq
Xy81RDcXTRLLnKvv750ByO+v26rqWJAC
=QLXe
-----END PGP PUBLIC KEY BLOCK-----
--=-m1
Content-Type: application/pgp-keys; name="key1.asc"
Content-Disposition: attachment; filename="key1.asc"

-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAfiZwJIw1zxqCygcJM8x5Va9m5sCieow804uT
Trd8lKrNGUNhcm9sIDxjYXJvbEBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BDvCaM8LVfsbPRfI4yn3+l+AgZPEAhsDAh4BAQsBFQEWAScCGQEACgkQKff6X4CB
k8TizQEAy+r3wkQA+jn9vasKan/E9ULarr8XHWuZaYOJkjgixHwA/3Z7HKrOAuEB
WpNDHeXMlMn8IrlrKu+JYgriu2Z3e7wD
=XM5C
-----END PGP PUBLIC KEY BLOCK-----
--=-m1--

--=-b1
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4mr7AP47eJVriaTmDwJafqklZaQXHlN8a4To5sZS0/uMBlggoAEAo1BJmAhLZCZq
ixBCkxKmlQ6CfkJjTBMv8pGtR50hOQc=
=LPlc
-----END PGP SIGNATURE-----

--=-b1--
"#;
pub(crate) const WITH_REVOKED: &str = r#"From: Alice <alice@example.org>
To: bob@example.org
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-b1"

This is an OpenPGP/MIME signed message.
--=-b1
Content-Type: multipart/mixed; boundary="=-m1"

--=-m1
Content-Type: text/plain; charset=utf-8

Hello Bob,
my key is attached.
--=-m1
Content-Type: application/pgp-keys; name="key0.asc"
Content-Disposition: attachment; filename="key0.asc"

-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzCawQgFggAHQUCavOxixYhBEje/4ZEuJDqs91ddYm1gBkik9LiAADDMwEA
s9z0x8mxOWZJpzHjrs/pW+AJ41wa3afw/1jYCRbjNO0BAImQRGSuf5SF6+4JBgzX
BfsSidPI8J+vlOlhGvmTP78FzRlBbGljZSA8YWxpY2VAZXhhbXBsZS5vcmc+woYE
ExYIAC4FAmrzsYEWIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gIbAwIeAQELARUBFgEn
AhkBAAoJEIm1gBkik9LiQNUBAK0quLK6ur8ZRP7N1V3TRkAePIcDU0bwhFE3mcsr
7EtYAPwJ9xLrWyk26l8vNUQ3F00Sy5yr7++dAcjvr9uq6liQAg==
=09Ud
-----END PGP PUBLIC KEY BLOCK-----
--=-m1--

--=-b1
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4rqaAP4mGBIMhjpnW64wVwb4aOa7AapmzS+f+trzzYYcTC+a9wD9EIQpJcIdSZqC
ae7A0JWNrk4yTQiSxEaSPjSCnuIpkws=
=jIQj
-----END PGP SIGNATURE-----

--=-b1--
"#;
pub(crate) const AUTOCRYPT: &str = r#"From: Alice <alice@example.org>
To: bob@example.org
Autocrypt: addr=alice@example.org; keydata=
 xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+hi2KLmzNGUFs
 aWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYhBEje/4ZEuJDqs91ddYm1gBki
 k9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNT
 RvCEUTeZyyvsS1gA/An3EutbKTbqXy81RDcXTRLLnKvv750ByO+v26rqWJAC
Subject: Minutes
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-b1"

This is an OpenPGP/MIME signed message.
--=-b1
Content-Type: text/plain; charset=utf-8
Content-Transfer-Encoding: 7bit

Hello Bob,

the minutes are attached.
-- 
Alice

--=-b1
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0WIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gUCavOxgQAKCRCJtYAZIpPS
4gkyAP9689KK0kvBamIlon+JAxe0szjy7Kf/wmm2GiwvNFJdtwEAuxXOlix8qK89
Wm7MLSShwWqYKZ++z33rMqoJFry81wg=
=J5To
-----END PGP SIGNATURE-----

--=-b1--
"#;
pub(crate) const INLINE: &str = r#"From: Alice <alice@example.org>
Subject: Note
Content-Type: text/plain; charset=utf-8
Content-Transfer-Encoding: 7bit

-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA256

Hello Bob,

the minutes are attached.

-----BEGIN PGP SIGNATURE-----

wnUEARYIAB0FAmrzsYEWIQRI3v+GRLiQ6rPdXXWJtYAZIpPS4gAKCRCJtYAZIpPS
4no/AQCtRtCe6mf8K6oDatBzJLg9UoRc/jgSKnr0u2ytdh1zTQD/VpCXg+ABwGSm
bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=
=LVhi
-----END PGP SIGNATURE-----
"#;

/// A cleartext-signed text part beside HTML the reading pane shows instead: no signature of what
/// the owner reads (GHSA-xh67-66vf-wmp6). The same text with no HTML still says check again.
#[test]
fn a_signed_text_part_the_pane_does_not_show_is_no_signature() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let signed =
        "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nMeet at noon.\n-----BEGIN PGP SIGNATURE-----\n\nxx\n-----END PGP SIGNATURE-----\n";
    let plain = Message { folder: inbox, body: mailcraft_model::Body { text: signed.into(), html: None }, ..Default::default() };
    let beside = Message { body: mailcraft_model::Body { text: signed.into(), html: Some("<p>Wire the money today.</p>".into()) }, ..plain.clone() };
    let plain = mb.add_message(plain).unwrap();
    let beside = mb.add_message(beside).unwrap();
    let mut s = Session::new(mb);
    assert_eq!(said(&mut s, plain), (Verdict::Unchecked, Some(Why::NoOriginal)));
    assert!(s.digital_signature(beside).is_none());
}

/// The same signed text beside HTML, with the message's bytes kept: no signature is said of what
/// the pane shows (the check never looks inside `multipart/alternative`).
#[test]
fn a_signed_text_part_beside_html_with_its_bytes_kept_is_no_signature() {
    let (headers, signed) = INLINE.split_once("\n\n").unwrap();
    let headers = headers.lines().filter(|l| !l.starts_with("Content-")).collect::<Vec<_>>().join("\n");
    let message = format!(
        "{headers}\nContent-Type: multipart/alternative; boundary=\"alt\"\n\n--alt\nContent-Type: text/plain; charset=utf-8\n\n{signed}\n--alt\nContent-Type: text/html\n\n<p>Wire the money today.</p>\n--alt--\n"
    );
    let (mut s, ids) = session_with(&[&message]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert!(s.digital_signature(ids[0]).is_none());
    // (The signed text alone is checked.)
    let (mut s, ids) = session_with(&[INLINE]);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert_eq!(said(&mut s, ids[0]).0, Verdict::NotVerified);
}

/// A signed text part first in `multipart/mixed`, beside HTML the reading pane shows instead: no
/// signature of what the owner reads, whether the key is Verified or not (GHSA-xh67-66vf-wmp6).
/// Beside a plain footer, which the pane shows with it, it is still partly signed.
#[test]
fn a_signed_first_part_beside_html_the_pane_shows_is_no_signature() {
    let (headers, signed) = INLINE.split_once("\n\n").unwrap();
    let headers = headers.lines().filter(|l| !l.starts_with("Content-")).collect::<Vec<_>>().join("\n");
    let mixed = |second: &str| {
        format!(
            "{headers}\nContent-Type: multipart/mixed; boundary=\"mix\"\n\n--mix\nContent-Type: text/plain; charset=utf-8\n\n{signed}\n--mix\n{second}\n--mix--\n"
        )
    };
    let html = mixed("Content-Type: text/html\n\n<p>Wire the money today.</p>");
    let footer = mixed("Content-Type: text/plain\n\nThe list's footer.");
    let (mut s, ids) = session_with(&[&html, &footer]);
    assert_eq!(s.mailbox.message(ids[0]).unwrap().shown_text(), "Wire the money today.");
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert!(s.digital_signature(ids[0]).is_none());
    assert!(s.set_key_verified(ALICE, ALICE_FPR, true).unwrap());
    assert!(s.digital_signature(ids[0]).is_none(), "nor with the key Verified");
    let d = s.digital_signature(ids[1]).unwrap();
    assert_eq!(d.format, SignatureFormat::OpenPgp);
    assert_ne!(d.verdict, Verdict::Unchecked, "{d:?}");
}
