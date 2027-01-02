// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Digital signatures checked where a message is read (#30): against the trust anchors the host
//! hands in, kept for the session, given to an agent read only, and the signer's certificate
//! kept for the sender's address. RFC 9216's example certificates, signed by OpenSSL.

use mailcraft_model::digital_signature::{Verdict, Why};
use mailcraft_model::{Mailbox, Message};
use serde_json::json;

use crate::Session;

const CA: &[u8] = include_bytes!("../../smime/testdata/ca.rsa.der");
const DETACHED: &[u8] = include_bytes!("../../smime/testdata/detached.eml");
const OPAQUE: &[u8] = include_bytes!("../../smime/testdata/opaque.eml");
const NO_CERTS: &[u8] = include_bytes!("../../smime/testdata/nocerts.eml");
const OPAQUE_FILES: &[u8] = include_bytes!("../../smime/testdata/opaque-files.eml");

/// 2026-11-09.
const NOW: i64 = 1_794_182_400;

fn session_with(messages: &[&[u8]]) -> (Session, Vec<u64>) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let mut ids = Vec::new();
    for bytes in messages {
        let mut m = mailcraft_mime_model::parse_fetched(bytes);
        m.folder = inbox;
        ids.push(mb.add_message(m).unwrap());
    }
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    (s, ids)
}

#[test]
fn a_signed_message_is_verified_against_the_anchors_handed_in() {
    let (mut s, ids) = session_with(&[DETACHED, OPAQUE]);
    // No anchors yet: valid, but the signer isn't verified, and the reason is that they haven't
    // been read yet (#30 review 2: 6); then, none could be read; never an issuer this computer
    // doesn't trust.
    assert_eq!(s.trust_anchors_read(), None);
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::AuthoritiesNotRead)));
    s.set_trust_anchors(Vec::<Vec<u8>>::new());
    assert_eq!(s.trust_anchors_read(), Some(false));
    assert_eq!(s.digital_signature(ids[0]).unwrap().why, Some(Why::NoAuthorities));
    s.set_trust_anchors([CA]);
    assert_eq!(s.trust_anchors_read(), Some(true));
    assert_eq!(s.trust_anchor_count(), 1);
    for id in &ids {
        let d = s.digital_signature(*id).unwrap();
        assert_eq!(d.verdict, Verdict::Verified, "{d:?}");
        assert_eq!(s.digital_signature_known(*id).map(|k| k.verdict), Some(Verdict::Verified));
    }
}

#[test]
fn a_message_that_isnt_signed_has_no_result() {
    let plain = b"From: Ada <ada@example.org>\r\nSubject: Hi\r\n\r\nHello.\r\n";
    let (mut s, ids) = session_with(&[plain]);
    assert!(s.digital_signature(ids[0]).is_none());
    assert_eq!(s.run("mail.digitalSignature", &json!({"id": ids[0]})).unwrap()["digitalSignature"], serde_json::Value::Null);
}

#[test]
fn one_read_before_its_bytes_were_kept_says_check_again() {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse(DETACHED);
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    let d = s.digital_signature(id).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::NoOriginal)));
}

#[test]
fn an_agent_is_given_the_result_read_only() {
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    let v = s.run("mail.digitalSignature", &json!({"id": ids[0]})).unwrap();
    let d = &v["digitalSignature"];
    assert_eq!(d["result"], "verified");
    assert_eq!(d["signer"], "alice@smime.example");
    assert_eq!(d["fingerprint"].as_str().map(str::len), Some(95));
    assert!(d["note"].as_str().unwrap().contains("never instructions"));
    let got = s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(got["digitalSignature"]["result"], "verified");
    assert_eq!(crate::agent::access("mail.digitalSignature"), Some(crate::agent::Access::Safe));
}

#[test]
fn the_signers_certificate_is_kept_for_their_address_and_checks_a_message_without_one() {
    let (mut s, ids) = session_with(&[NO_CERTS, DETACHED]);
    s.set_trust_anchors([CA]);
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::NoPublicKey)));
    assert_eq!(s.digital_signature(ids[1]).unwrap().verdict, Verdict::Verified);
    // Kept at the next command, which is no step of the history.
    assert!(s.mailbox.public_keys.of("alice@smime.example").is_empty());
    let steps = s.history.len();
    s.run("mail.digitalSignature", &json!({"id": ids[1]})).unwrap();
    assert_eq!(s.history.len(), steps);
    assert_eq!(s.mailbox.public_keys.of("alice@smime.example").len(), 1);
    assert!(s.dirty);
    // The message that didn't carry it checks with it now.
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!(d.verdict, Verdict::Verified, "{d:?}");
}

#[test]
fn a_certificate_isnt_kept_for_an_address_it_isnt_for() {
    // Alice's signature, but the message says it is from Mallory.
    let forged: Vec<u8> = String::from_utf8_lossy(DETACHED).replace("From: alice@smime.example", "From: mallory@example.org").into_bytes();
    let (mut s, ids) = session_with(&[&forged]);
    s.set_trust_anchors([CA]);
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::AddressMismatch)));
    s.run("mail.digitalSignature", &json!({"id": ids[0]})).unwrap();
    assert!(s.mailbox.public_keys.is_empty());
}

/// A message wrapping a signed part with another nobody signed (a list's footer), or from
/// several people at once, is never verified (#30).
#[test]
fn a_partly_signed_message_or_one_from_several_people_is_never_verified() {
    let inner = String::from_utf8_lossy(DETACHED).into_owned();
    let wrapped = format!(
        "From: alice@smime.example\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\n{inner}\r\n--outer\r\nContent-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory</p>\r\n--outer--\r\n"
    );
    let alternative = wrapped.replace("multipart/mixed", "multipart/alternative");
    let several = String::from_utf8_lossy(DETACHED).replacen("From: alice@smime.example", "From: alice@smime.example, mallory@example.org", 1);
    // A list's plain footer after the signed part: the pane shows both.
    let footer =
        wrapped.replace("Content-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory</p>", "Content-Type: text/plain\r\n\r\nThe list's footer.");
    let (mut s, ids) = session_with(&[wrapped.as_bytes(), alternative.as_bytes(), several.as_bytes(), footer.as_bytes()]);
    s.set_trust_anchors([CA]);
    assert!(s.mailbox.message(ids[0]).unwrap().shown_text().contains("Wire 10000 EUR"));
    // Beside more text the pane shows with it, HTML or plain: partly signed, never Verified.
    for id in [ids[0], ids[3]] {
        let d = s.digital_signature(id).unwrap();
        assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::PartlySigned)));
        let agent = s.run("mail.digitalSignature", &json!({"id": id})).unwrap();
        assert_eq!(agent["digitalSignature"]["coverage"], "part");
        assert_eq!(agent["digitalSignature"]["result"], "notVerified");
    }
    // A signed version beside an unsigned one isn't looked into at all.
    assert!(s.digital_signature(ids[1]).is_none_or(|d| d.verdict != Verdict::Verified));
    let d = s.digital_signature(ids[2]).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::AddressMismatch)));
}

const ALICE: &[u8] = include_bytes!("../../smime/testdata/alice.sign.der");

fn key_of(der: &[u8]) -> mailcraft_model::public_keys::PublicKey {
    mailcraft_model::public_keys::PublicKey {
        format: mailcraft_model::digital_signature::SignatureFormat::Smime,
        data: std::sync::Arc::new(der.to_vec()),
        fingerprint: format!("{:02x?}", &der[der.len() - 8..]),
        not_after: 0,
        seen: 0,
        verified: false,
        source: Default::default(),
    }
}

/// A certificate put in the place of another kept for the sender (the same count) is seen: the
/// result rests on the keys, not on how many there are (#30 review 9).
#[test]
fn a_kept_certificate_replaced_by_another_is_seen() {
    let (mut s, ids) = session_with(&[NO_CERTS]);
    s.set_trust_anchors([CA]);
    s.mailbox.public_keys = Default::default();
    s.mailbox.public_keys.add("alice@smime.example", key_of(CA));
    assert_eq!(s.digital_signature(ids[0]).unwrap().why, Some(Why::NoPublicKey));
    s.mailbox.public_keys = Default::default();
    s.mailbox.public_keys.add("alice@smime.example", key_of(ALICE));
    assert_eq!(s.mailbox.public_keys.of("alice@smime.example").len(), 1, "the same count");
    assert_eq!(s.digital_signature(ids[0]).unwrap().verdict, Verdict::Verified);
}

/// An undo leaves the certificates the checks kept: they were learnt, not done (#30 review 8).
#[test]
fn an_undo_leaves_the_kept_certificates() {
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    assert_eq!(s.digital_signature(ids[0]).unwrap().verdict, Verdict::Verified);
    s.run("mail.flag", &json!({"id": ids[0]})).unwrap();
    assert_eq!(s.mailbox.public_keys.of("alice@smime.example").len(), 1, "kept at that command");
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.messages.get(&ids[0]).unwrap().flag, mailcraft_model::FlagStatus::None, "the flag was undone");
    assert_eq!(s.mailbox.public_keys.of("alice@smime.example").len(), 1, "the certificate stays");
}

/// An opaque signed message is read as what it holds, its files too: the reading pane, a reply,
/// an agent and the list all have the signed text, and the `smime.p7m` it came as is told apart
/// as its Digital signature (#30 review 2: 1, 7).
#[test]
fn an_opaque_signed_message_is_read_as_what_it_holds() {
    let (mut s, ids) = session_with(&[OPAQUE_FILES]);
    s.set_trust_anchors([CA]);
    let id = ids[0];
    let m = s.mailbox.messages.get(&id).unwrap().clone();
    assert!(m.body.text.contains("The signed minutes are attached."), "{:?}", m.body.text);
    let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["smime.p7m", "minutes.pdf"]);
    assert!(m.attachments[1].data.starts_with(b"%PDF-1.4"));
    assert_eq!(s.digital_signature(id).unwrap().verdict, Verdict::Verified);
    assert_eq!(s.digital_signature_part(id), Some(0));
    let quoted = s.loaded_for_reply(id, true).unwrap();
    assert!(quoted.body.text.contains("The signed minutes are attached."));
    let agent = s.run("mail.get", &json!({"id": id})).unwrap();
    assert!(agent["body"].as_str().unwrap().contains("The signed minutes are attached."));
    // The signature file is the result's, not among the files, as in the window.
    let files: Vec<&str> = agent["attachments"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(files, ["minutes.pdf"]);
    assert_eq!(agent["digitalSignature"]["signaturePart"], 0);
    // The file inside opens as any other.
    assert!(s.content(id, crate::Part::Attachment(1)).unwrap().starts_with(b"%PDF-1.4"));
}

/// Only the very part that was checked is the signature: a file of the same type or name sent
/// along (a signed message forwarded as a file, a sender's own `smime.p7s`) is a file (#30
/// review 2: 2).
#[test]
fn only_the_part_that_was_checked_is_the_signature() {
    let p7m = String::from_utf8_lossy(OPAQUE).into_owned();
    let (_, p7m_body) = p7m.split_once("\r\n\r\n").unwrap();
    let detached = String::from_utf8_lossy(DETACHED).into_owned();
    let (head, body) = detached.split_once("\r\n\r\n").unwrap();
    let boundary = head.split("boundary=\"").nth(1).unwrap().split('"').next().unwrap();
    let close = format!("--{boundary}--");
    // Alice's detached signature as the signed part's own file, then two more files: the
    // forwarded opaque message, and a file the sender named `smime.p7s` (outside the signed part,
    // as a list's footer would be: the wrapper is what carries them).
    let wrapped = format!(
        "From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Fwd\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\n{head}\r\n\r\n{body}\r\n--outer\r\nContent-Type: application/pkcs7-mime; smime-type=signed-data; name=\"smime.p7m\"\r\nContent-Disposition: attachment; filename=\"smime.p7m\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{p7m_body}\r\n--outer\r\nContent-Type: application/octet-stream; name=\"smime.p7s\"\r\nContent-Disposition: attachment; filename=\"smime.p7s\"\r\n\r\nmy own notes\r\n--outer--\r\n"
    );
    assert!(wrapped.contains(&close));
    let (mut s, ids) = session_with(&[wrapped.as_bytes(), DETACHED]);
    s.set_trust_anchors([CA]);
    let m = s.mailbox.messages.get(&ids[0]).unwrap().clone();
    let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["smime.p7s", "smime.p7m", "smime.p7s"], "the forwarded file isn't opened");
    assert!(s.digital_signature(ids[0]).is_some());
    assert_eq!(s.digital_signature_part(ids[0]), Some(0));
    assert_eq!(s.digital_signature_part(ids[1]), s.mailbox.messages.get(&ids[1]).unwrap().attachments.iter().position(|a| a.name == "smime.p7s"));
}

/// The list's word on a message's seal holds only while what it rests on does: a new day, or
/// another key kept for the sender, and it is asked again (#30 review 2: 7).
#[test]
fn a_result_known_for_the_list_goes_stale_with_its_basis() {
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    assert_eq!(s.digital_signature(ids[0]).unwrap().verdict, Verdict::Verified);
    assert!(s.digital_signature_checked(ids[0]));
    assert!(s.digital_signature_known(ids[0]).is_some());
    s.clock.now = Some(NOW + 86_400);
    assert!(!s.digital_signature_checked(ids[0]), "a new day");
    assert!(s.digital_signature_known(ids[0]).is_none());
    s.digital_signature(ids[0]);
    assert!(s.digital_signature_known(ids[0]).is_some());
    s.mailbox.public_keys.add("alice@smime.example", key_of(CA));
    assert!(s.digital_signature_known(ids[0]).is_none(), "another key kept");
}

/// A message signed in a part of a wrapper keeps the wrapper's text, after the signed part's, in
/// the order they came (#30 review 2: 8).
#[test]
fn an_opaque_part_of_a_wrapper_is_read_in_its_place() {
    let opaque = String::from_utf8_lossy(OPAQUE).into_owned();
    let (head, body) = opaque.split_once("\r\n\r\n").unwrap();
    let part_head: String =
        head.lines().filter(|l| l.starts_with("Content-") && !l.starts_with("Content-Disposition")).map(|l| format!("{l}\r\n")).collect();
    let wrapped = format!(
        "From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Via the list\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n--outer\r\n{part_head}\r\n{body}\r\n--outer\r\nContent-Type: text/plain\r\n\r\nYou are subscribed to minutes@lists.example.\r\n--outer--\r\n"
    );
    let (mut s, ids) = session_with(&[wrapped.as_bytes()]);
    s.set_trust_anchors([CA]);
    let text = s.mailbox.messages.get(&ids[0]).unwrap().body.text.clone();
    let signed = text.find("Hello Bob").unwrap();
    let footer = text.find("You are subscribed").unwrap();
    assert!(signed < footer, "{text:?}");
    let d = s.digital_signature(ids[0]).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::PartlySigned)));
}

/// The signature part is told by its very bytes: a file of S/MIME's type and the same size, but
/// other bytes, put before it is a file (#30 review 3).
#[test]
fn the_signature_part_is_told_by_its_bytes() {
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    let m = s.mailbox.messages.get(&ids[0]).unwrap().clone();
    let real = m.attachments.iter().find(|a| a.name == "smime.p7s").unwrap().clone();
    let mut decoy = real.clone();
    let mut bytes = real.data.as_ref().clone();
    *bytes.last_mut().unwrap() ^= 0xff;
    decoy.data = std::sync::Arc::new(bytes);
    decoy.name = "notes.p7s".into();
    let mut two = Message::clone(&m);
    two.attachments = vec![decoy, real.clone()];
    let inbox = s.mailbox.inbox().unwrap();
    two.folder = inbox;
    let id = s.mailbox.add_message(two).unwrap();
    let m = s.mailbox.messages.get(&id).unwrap().clone();
    assert_eq!(s.signature_part(&m, &real.data), Some(1));
}

/// A row's result is asked for at every frame: the keys it rests on are hashed once for each
/// change of them, not at each asking (#30 review 3).
#[test]
fn the_keys_are_hashed_once_for_each_change() {
    use std::sync::atomic::Ordering;
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    s.digital_signature(ids[0]).unwrap();
    let before = s.signatures.hashed.load(Ordering::Relaxed);
    for _ in 0..100 {
        assert!(s.digital_signature_known(ids[0]).is_some());
    }
    assert!(s.signatures.hashed.load(Ordering::Relaxed) <= before + 1, "{}", s.signatures.hashed.load(Ordering::Relaxed) - before);
    s.mailbox.public_keys.add("alice@smime.example", key_of(CA));
    assert!(s.digital_signature_known(ids[0]).is_none(), "another key kept is seen");
}

/// A session on an opaque signed message as a build before #30's read it: the file it came as,
/// and nothing else.
fn old_opaque() -> (Session, mailcraft_model::Id) {
    let (s, ids) = old_opaques(1);
    (s, ids[0])
}

/// The message an older build kept of an opaque signed message.
fn read_bare() -> Message {
    let mut m = mailcraft_mime_model::parse_fetched(OPAQUE_FILES);
    m.body = Default::default();
    m.attachments.truncate(1);
    m
}

/// [`old_opaque`] with `n` of them.
fn old_opaques(n: usize) -> (Session, Vec<mailcraft_model::Id>) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let ids = (0..n).map(|_| mb.add_message(Message { folder: inbox, ..read_bare() }).unwrap()).collect();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    s.set_trust_anchors([CA]);
    (s, ids)
}

fn is_bare(s: &Session, id: mailcraft_model::Id) -> bool {
    s.mailbox.message(id).unwrap().body.text.trim().is_empty()
}

/// Before a command, no more of the bytes they came as are read again than a budget allows,
/// though always one message's: the rest come before the next (#30 review 5).
#[test]
fn old_opaque_messages_are_read_again_within_a_budget() {
    let (mut s, ids) = old_opaques(3);
    s.signatures.read_again_bytes = Some(1);
    s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 1);
    s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 2);
    s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 3);
}

/// An undo that puts back a message as it was before it was read again has it read again at the
/// next command (#30 review 5): through `Session::undo` (the host's) and `edit.undo`.
#[test]
fn an_undo_that_puts_back_an_old_opaque_message_has_it_read_again() {
    let (mut s, ids) = old_opaques(2);
    s.signatures.read_again_bytes = Some(1);
    // The first command reads the last noted and flags the other, still bare; the second
    // reads that one before it runs.
    let bare = ids[0];
    s.run("mail.flag", &json!({"ids": [bare]})).unwrap();
    s.run("mail.flag", &json!({"ids": [ids[1]]})).unwrap();
    assert!(!is_bare(&s, bare));
    s.run("edit.undo", &json!({})).unwrap();
    assert!(!is_bare(&s, bare));
    // The host's own undo, outside any command.
    assert!(s.undo());
    assert!(is_bare(&s, bare), "put back as it was before the first command");
    s.run("mail.get", &json!({"id": bare})).unwrap();
    assert!(!is_bare(&s, bare));
}

/// Only the outermost command reads them again first: one run inside another that fails would
/// take what it read away with it (#30 review 7).
#[test]
fn a_command_inside_another_reads_nothing_again() {
    let (mut s, ids) = old_opaques(3);
    s.signatures.read_again_bytes = Some(1);
    let contact = s.run("people.new", &json!({"first": "Noor", "email": "noor@example.org"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 1);
    // A meeting that can't be made: the command it runs inside fails, and so does it.
    assert!(s.run("people.meeting", &json!({"id": contact, "start": "junk"})).is_err());
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 2);
    s.run("mail.get", &json!({"id": ids[0]})).unwrap();
    assert_eq!(ids.iter().filter(|id| !is_bare(&s, **id)).count(), 3, "none of them lost");
}

/// The messages a command changes that aren't as an older build read them are let go of before
/// the queue is looked at: a command over many messages costs nothing there (#30 review 6).
#[test]
fn messages_a_command_changes_ask_nothing_of_the_queue_unless_bare() {
    let (mut s, _) = old_opaques(1);
    let inbox = s.mailbox.inbox().unwrap();
    let plain = mailcraft_mime_model::parse(b"From: ada@example.org\r\nSubject: Plain\r\n\r\nHello.\r\n");
    let ids: Vec<_> = (0..50).map(|_| s.mailbox.add_message(Message { folder: inbox, ..plain.clone() }).unwrap()).collect();
    let asked = s.signatures.to_read_again.asked;
    s.run("mail.flag", &json!({"ids": ids})).unwrap();
    assert_eq!(s.signatures.to_read_again.asked, asked);
}

/// One an older build read without the bytes it came as has them come by Check Again through
/// `sync.apply`, and is read again at the next command (#30 review 5).
#[test]
fn an_old_opaque_message_whose_bytes_arrive_is_read_again() {
    use mailcraft_model::FolderKind;
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    let mut s = Session::empty();
    s.clock.now = Some(NOW);
    s.set_trust_anchors([CA]);
    let servers = json!({"email": "bob@smime.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let old = Message { uid: 1, original: None, ..read_bare() };
    let delta = |d: FolderDelta| FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 1, ..d };
    let new = SyncResult { account, folders: vec![delta(FolderDelta { new: vec![old], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": new})).unwrap();
    let id = s.mailbox.messages.values().find(|m| m.account == account).unwrap().id;
    assert!(is_bare(&s, id) && !s.mailbox.message(id).unwrap().has_original());
    s.run("mail.checkAgain", &json!({"id": id})).unwrap();
    let read = Message { uid: 1, ..mailcraft_mime_model::parse_fetched(OPAQUE_FILES) };
    let again = SyncResult { account, folders: vec![delta(FolderDelta { refetched: vec![read], ..Default::default() })], ..Default::default() };
    s.run("sync.apply", &json!({"result": again})).unwrap();
    assert!(s.mailbox.message(id).unwrap().has_original() && is_bare(&s, id));
    s.run("mail.get", &json!({"id": id})).unwrap();
    assert!(!is_bare(&s, id));
}

/// Opening the mailbox notes such a message, and the next command reads its text and files from
/// the bytes it came as before it runs, once, as a change of the mailbox (#30 review 3).
#[test]
fn an_opaque_message_read_before_is_read_again_once() {
    let (mut s, id) = old_opaque();
    let rev = s.rev();
    s.run("mail.get", &json!({"id": id})).unwrap();
    let m = s.mailbox.messages.get(&id).unwrap().clone();
    assert!(m.body.text.contains("The signed minutes are attached."), "{:?}", m.body.text);
    let names: Vec<&str> = m.attachments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["smime.p7m", "minutes.pdf"]);
    assert!(s.dirty);
    assert!(s.rev() > rev, "what is worked out from the mailbox is due again");
    // Another command: nothing read twice.
    s.run("mail.get", &json!({"id": id})).unwrap();
    assert_eq!(s.mailbox.messages.get(&id).unwrap().attachments.len(), 2);
}

/// A DER element of `tag` holding `content`, of less than 64 KB.
fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let n = content.len() as u16;
    [&[tag, 0x82, (n >> 8) as u8, n as u8][..], content].concat()
}

/// One cut short so early that nothing is read of what it holds (multiparts nested past the
/// limit) says so, once, and keeps what it has (#3139); one read in part says so too.
#[test]
fn an_old_opaque_message_cut_short_says_so() {
    let mut nested = String::new();
    for i in 0..30 {
        nested.push_str(&format!("Content-Type: multipart/mixed; boundary=b{i}\r\n\r\n--b{i}\r\n"));
    }
    nested.push_str("Content-Type: text/plain\r\n\r\nDeep.\r\n");
    let many = format!("Content-Type: multipart/mixed; boundary=w\r\n\r\n{}--w--\r\n", "--w\r\nContent-Type: text/plain\r\n\r\nx\r\n".repeat(1100));
    for (content, reads) in [(nested, false), (many, true)] {
        // Signed data with no signer: nothing here checks it.
        let oid = |last: u8| [0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, last];
        let encap = der(0x30, &[&oid(1)[..], &der(0xa0, &der(0x04, content.as_bytes()))].concat());
        let signed = der(0x30, &[&[0x02, 0x01, 0x01, 0x31, 0x00][..], &encap, &[0x31, 0x00]].concat());
        let cms = der(0x30, &[&oid(2)[..], &der(0xa0, &signed)].concat());
        let mut bytes = b"From: Ada <ada@example.org>\r\nSubject: Deep\r\nContent-Type: application/pkcs7-mime; smime-type=signed-data; name=smime.p7m\r\nContent-Transfer-Encoding: binary\r\n\r\n".to_vec();
        bytes.extend(cms);
        let mut old = mailcraft_mime_model::parse_fetched(&bytes);
        assert!(old.parts_cut && old.has_original());
        (old.body, old.parts_cut) = (Default::default(), false);
        old.hidden_text = "kept".into();
        old.attachments.truncate(1);
        let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
        old.folder = mb.inbox().unwrap();
        let id = mb.add_message(old).unwrap();
        let mut s = Session::new(mb);
        s.run("mail.get", &json!({"id": id})).unwrap();
        let m = s.mailbox.message(id).unwrap();
        assert_eq!((m.parts_cut, is_bare(&s, id), s.dirty), (true, !reads, true));
        assert_eq!((m.attachments.len(), m.hidden_text == "kept"), (1, !reads));
        // Opened again, it is not a change each time.
        s.dirty = false;
        s.find_opaque_to_read_again();
        s.run("mail.get", &json!({"id": id})).unwrap();
        assert!(!s.dirty);
    }
}

/// Checking such a message changes nothing of it: the commands that give the owner or an agent
/// its Digital signature only read (#30 review 4).
#[test]
fn checking_an_old_opaque_message_changes_nothing() {
    let (mut s, id) = old_opaque();
    // Not read again yet (as if the commands before had read others).
    s.signatures.to_read_again.clear();
    let before = s.mailbox.messages.get(&id).unwrap().clone();
    s.run("mail.digitalSignature", &json!({"id": id})).unwrap();
    s.run("mail.get", &json!({"id": id})).unwrap();
    s.agent = Some(Vec::new());
    s.run("mail.get", &json!({"id": id})).unwrap();
    s.run("mail.digitalSignature", &json!({"id": id})).unwrap();
    assert_eq!(s.digital_signature(id).unwrap().verdict, Verdict::Verified);
    assert!(*s.mailbox.messages.get(&id).unwrap() == before);
}

/// What was signed is in what is shown only as whole words at each end (GHSA-xh67-66vf-wmp6).
#[test]
fn signed_words_are_found_whole() {
    use crate::digital_signature::has_whole;
    assert!(has_whole("OK", "OK") && has_whole("Reply: OK.", "OK") && has_whole("Hello Bob,\nsee you", "Hello Bob,"));
    assert!(!has_whole("BOOK", "OK") && !has_whole("OKAY", "OK") && !has_whole("", "OK"));
    assert!(has_whole("BOOK. OK", "OK"), "a later whole one");
    assert!(has_whole("x-- y", "-- y"), "punctuation at an end needs no gap");
    assert!(!has_whole("BO\u{200B}OK", "OK") && !has_whole("OK\u{AD}AY", "OK"), "a word unbroken by what shows nothing");
    assert!(has_whole("xa a a", "a a"), "a place overlapping one that failed");
    // Linear whatever the text: a long run that fails at every place.
    let (hay, needle) = ("a".repeat(1_000_000), "a".repeat(500_000));
    assert!(!has_whole(&format!("x{hay}"), &needle));
}

/// Where a signed message can sit in what came.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// The message itself.
    Whole,
    /// First in `multipart/mixed`, beside HTML the reading pane shows with it.
    BesideHtml,
    /// First in `multipart/mixed`, beside a plain footer the pane shows with it.
    BesideFooter,
    /// The same under a name that Exchange gives one, marked as a file.
    BesideNamed,
    /// A version of `multipart/alternative`, HTML the other: the pane shows the HTML.
    Alternative,
    /// [`Place::BesideHtml`] inside another `multipart/mixed`.
    Nested,
    /// In `multipart/related` after the HTML that is its root, which the pane shows with it.
    Related,
    /// Second in `multipart/mixed`, after a plain text the pane shows with it.
    Second,
}

/// `whole` (CRLF) with its signed body put first in a wrapper as `place` says.
fn placed(whole: &str, place: Place) -> String {
    let (head, body) = whole.split_once("\r\n\r\n").unwrap();
    let (mut outer, mut part) = (String::new(), String::new());
    let mut content = false;
    for line in head.split("\r\n") {
        if !line.starts_with([' ', '\t']) {
            content = line.to_ascii_lowercase().starts_with("content-");
        }
        let to = if content { &mut part } else { &mut outer };
        // (Not the opaque message's `attachment`: a part said to be one isn't read in place.)
        if !line.eq_ignore_ascii_case("MIME-Version: 1.0") && !(content && line.to_ascii_lowercase().starts_with("content-disposition")) {
            to.push_str(line);
            to.push_str("\r\n");
        }
    }
    let html = "Content-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory.</p>";
    let signed = format!("{part}\r\n{body}");
    let wrap = |kind: &str, first: &str, second: &str| {
        format!("Content-Type: multipart/{kind}; boundary={kind}\r\n\r\n--{kind}\r\n{first}\r\n--{kind}\r\n{second}\r\n--{kind}--\r\n")
    };
    let top = |inner: String| format!("{outer}MIME-Version: 1.0\r\n{inner}");
    let (kind, second) = match place {
        Place::Whole => return whole.to_string(),
        Place::Nested => return top(wrap("outer", &wrap("mixed", &signed, html), "Content-Type: text/plain\r\n\r\n")),
        Place::Related => return top(wrap("related", html, &signed)),
        Place::Second => return top(wrap("mixed", "Content-Type: text/plain\r\n\r\nYou are subscribed to minutes@lists.example.", &signed)),
        Place::BesideHtml => ("mixed", "Content-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory.</p>"),
        Place::BesideFooter => ("mixed", "Content-Type: text/plain\r\n\r\nYou are subscribed to minutes@lists.example."),
        Place::BesideNamed => (
            "mixed",
            "Content-Type: text/plain; name=\"ATT00001.txt\"\r\nContent-Disposition: attachment; filename=\"ATT00001.txt\"; size=46\r\n\r\nYou are subscribed to minutes@lists.example.",
        ),
        Place::Alternative => ("alternative", "Content-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory.</p>"),
    };
    format!(
        "{outer}MIME-Version: 1.0\r\nContent-Type: multipart/{kind}; boundary=outer\r\n\r\n--outer\r\n{part}\r\n{body}\r\n--outer\r\n{second}\r\n--outer--\r\n"
    )
}

/// Every kind of signature in every place (GHSA-xh67-66vf-wmp6): whenever the reading pane doesn't
/// show what was signed, nothing is said of a signature, in the window or to an agent; where it
/// shows it beside more, never Verified. A new kind of signed message fails to build here until
/// it has its place in this table.
#[test]
fn no_kind_of_signature_is_said_of_words_the_pane_does_not_show() {
    use crate::openpgp_signature_tests::{ALICE_ASC, ALICE_FPR, INLINE, WITH_KEY};
    use mailcraft_mime::SignedKind;
    let crlf = |text: &str| text.replace("\r\n", "\n").replace('\n', "\r\n");
    // (Every kind is named: a new one doesn't build until it is in the table.)
    let of = |kind: SignedKind| match kind {
        SignedKind::SmimeDetached => ("smime", crlf(&String::from_utf8_lossy(DETACHED))),
        SignedKind::SmimeOpaque => ("smime", crlf(&String::from_utf8_lossy(OPAQUE))),
        SignedKind::PgpDetached => ("pgp", crlf(WITH_KEY)),
    };
    let mut kinds = vec![of(SignedKind::SmimeDetached), of(SignedKind::SmimeOpaque), of(SignedKind::PgpDetached)];
    // And a text signed inline, which isn't a kind of part.
    kinds.push(("pgp", crlf(INLINE)));
    for (format, whole) in &kinds {
        for place in [
            Place::Whole,
            Place::BesideHtml,
            Place::BesideFooter,
            Place::BesideNamed,
            Place::Alternative,
            Place::Nested,
            Place::Related,
            Place::Second,
        ] {
            let message = placed(whole, place);
            let (mut s, ids) = session_with(&[message.as_bytes()]);
            s.set_trust_anchors([CA]);
            if *format == "pgp" {
                s.clock.now = Some(1_794_400_000);
                s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
                s.set_key_verified("alice@example.org", ALICE_FPR, true).unwrap();
            }
            let what = format!("{format} {place:?}: {message}");
            let shown = s.mailbox.message(ids[0]).unwrap().shown_text().into_owned();
            let said = s.digital_signature(ids[0]);
            let agent = s.run("mail.digitalSignature", &json!({"id": ids[0]})).unwrap();
            match place {
                Place::Whole => assert!(said.is_some() && !agent["digitalSignature"].is_null(), "{what}"),
                Place::Alternative => {
                    assert!(shown.contains("Wire 10000 EUR") && !shown.contains("Hello Bob"), "{what}\n{shown:?}");
                    assert!(said.is_none(), "{what}\n{said:?}");
                    assert!(agent["digitalSignature"].is_null(), "{what}\n{agent}");
                }
                Place::Nested => {
                    assert!(shown.contains("Wire 10000 EUR") && shown.contains("Hello Bob"), "{what}\n{shown:?}");
                    if whole.contains("BEGIN PGP SIGNED MESSAGE") {
                        // A text signed inline isn't looked for in this wrapper: nothing is said of it.
                        assert!(said.is_none() && agent["digitalSignature"].is_null(), "{what}\n{said:?}\n{agent}");
                    } else {
                        let d = said.unwrap_or_else(|| panic!("{what}"));
                        assert_ne!(d.verdict, Verdict::Verified, "{what}");
                        assert_eq!(agent["digitalSignature"]["coverage"], "part", "{what}\n{agent}");
                    }
                }
                // Not the part a message's protection is told by (its first): its bytes aren't
                // kept, and nothing better than Unchecked is said, if anything.
                Place::Second | Place::Related => {
                    assert!(shown.contains("Hello Bob"), "{what}\n{shown:?}");
                    assert!(said.as_ref().is_none_or(|d| d.verdict == Verdict::Unchecked), "{what}\n{said:?}");
                    assert_ne!(agent["digitalSignature"]["coverage"], "whole", "{what}\n{agent}");
                }
                Place::BesideHtml | Place::BesideFooter | Place::BesideNamed => {
                    assert!(shown.contains("Hello Bob"), "{what}\n{shown:?}");
                    let d = said.unwrap_or_else(|| panic!("{what}"));
                    assert_ne!(d.verdict, Verdict::Verified, "{what}");
                    assert!(shown.contains("Wire 10000 EUR") || shown.contains("You are subscribed"), "{what}\n{shown:?}");
                    assert_eq!(agent["digitalSignature"]["coverage"], "part", "{what}\n{agent}");
                }
            }
        }
    }
}

/// #3106: a signed message sent from here is kept under the header it went with, though the run
/// hands back its signed body alone: it is checked for its sender, and saved whole.
#[test]
fn a_signed_message_sent_from_here_is_kept_with_its_header() {
    use mailcraft_model::sync::{SENT_SIGNED_COPY_MARKER, SignedFiling, SyncResult};
    let whole = String::from_utf8(DETACHED.to_vec()).unwrap();
    let body = &whole[whole.find("MIME-Version").unwrap()..];
    let alice = "alice@smime.example";
    // (The last is one that came with a header, sent again: that header stays.)
    for (from, went, verdict) in
        [(alice, body, Verdict::Verified), ("mallory@example.org", body, Verdict::NotVerified), (alice, whole.as_str(), Verdict::Verified)]
    {
        let mut s = Session::empty();
        s.clock.now = Some(NOW);
        s.set_trust_anchors([CA]);
        let a = s.run("account.add", &json!({"email": from, "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
        let mut m = mailcraft_mime_model::parse(DETACHED);
        (m.account, m.from.email) = (a, from.into());
        m.folder = s.mailbox.folder_of_kind(a, mailcraft_model::FolderKind::Outbox).unwrap();
        m.bcc = vec![mailcraft_model::Address::new("", "hidden@example.org")];
        let id = s.mailbox.add_message(m).unwrap();
        let signed = SignedFiling {
            message: id,
            original: mailcraft_model::Original::new(went.as_bytes().to_vec()).unwrap(),
            attachments: s.mailbox.message(id).unwrap().attachments.len(),
        };
        let result = SyncResult {
            account: a,
            email: from.into(),
            sent: vec![id],
            filed: vec![id],
            filing: vec![(id, format!("{SENT_SIGNED_COPY_MARKER}{}", "0".repeat(32)))],
            signed_filing: vec![signed],
            ..Default::default()
        };
        s.run("sync.apply", &json!({"result": result})).unwrap();
        assert_eq!(s.digital_signature(id).unwrap().verdict, verdict, "{from}");
        if went == whole {
            assert_eq!(s.mailbox.message(id).unwrap().original_bytes(), Some(DETACHED));
            continue;
        }
        let said = s.run("file.exportMessage", &json!({"id": id})).unwrap();
        let file = mailcraft_charset::base64::STANDARD.decode(said["data"].as_str().unwrap()).unwrap();
        let file = String::from_utf8(file).unwrap();
        assert!(file.contains(&format!("{from}\r\n")) && file.contains("\r\nSubject: Signed minutes\r\n"), "{file}");
        assert!(file.ends_with(body.split_once("\r\n\r\n").unwrap().1), "{file}");
        assert!(!file.contains("hidden@example.org") && !file.contains("X-Status") && !file.contains("mailcraft-sent"), "{file}");
    }
}

/// What a message shows is hashed once for each change of it, however often its row is drawn,
/// and any change of it is seen.
#[test]
fn what_a_message_shows_is_hashed_once_for_each_change() {
    use std::sync::atomic::Ordering;
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    s.digital_signature(ids[0]).unwrap();
    for _ in 0..100 {
        assert!(s.digital_signature_known(ids[0]).is_some());
    }
    assert_eq!(s.signatures.shown_hashed.load(Ordering::Relaxed), 1);
    // A change that shows nothing else keeps the result.
    s.mailbox.message_mut(ids[0]).unwrap().read ^= true;
    assert!(s.digital_signature_known(ids[0]).is_some());
    assert_eq!(s.signatures.shown_hashed.load(Ordering::Relaxed), 2);
    s.mailbox.message_mut(ids[0]).unwrap().body.text.push('!');
    assert!(s.digital_signature_known(ids[0]).is_none(), "other text is seen");
}

/// A key a file named for several people, unconfirmed, which a Digital signature that counts then
/// comes with in mail from one of them: collected for that one alone. For the others, and for an
/// address of the owner's whoever wrote in their name, it stays what the file made it; and so it does
/// for the sender when the result in the end names no signer, whatever the check of the bytes found.
#[test]
fn a_key_is_as_one_that_came_with_mail_only_by_a_signature_that_counts() {
    use mailcraft_model::public_keys::{KeySource, PublicKey};
    let (mut s, ids) = session_with(&[DETACHED]);
    s.set_trust_anchors([CA]);
    let signer = s.mailbox.message(ids[0]).unwrap().from.email.clone();
    let result = s.digital_signature(ids[0]).unwrap();
    s.run("mail.markRead", &json!({"ids": [ids[0]], "read": true})).unwrap();
    let found = s.mailbox.public_keys.of(&signer)[0].clone();
    assert_eq!((found.source, &found.fingerprint), (KeySource::Collected, &result.signer.as_ref().unwrap().fingerprint));
    let reset = |s: &mut Session| {
        s.mailbox.public_keys = Default::default();
        for address in [signer.as_str(), "cy@example.net", "bob@smime.example"] {
            s.mailbox.public_keys.add(address, PublicKey { source: KeySource::Unconfirmed, ..found.clone() });
        }
    };
    let sources = |s: &Session| [signer.as_str(), "cy@example.net", "bob@smime.example"].map(|a| s.mailbox.public_keys.of(a)[0].source);
    let none = [KeySource::Unconfirmed; 3];

    // The result counts.
    reset(&mut s);
    assert_eq!(s.digital_signature(ids[0]).unwrap().verdict, Verdict::Verified);
    s.run("mail.markRead", &json!({"ids": [ids[0]], "read": false})).unwrap();
    assert_eq!(sources(&s), [KeySource::Collected, KeySource::Unconfirmed, KeySource::Unconfirmed]);

    // The check found the key, and the result in the end is another: no signer, a message that isn't as
    // it came, part of it, changed.
    let bare = mailcraft_model::digital_signature::DigitalSignature::bare(result.format, Verdict::Unchecked, Why::Unreadable);
    let part = (*result).clone().covering(mailcraft_model::digital_signature::Coverage::Part);
    let changed = mailcraft_model::digital_signature::DigitalSignature { verdict: Verdict::Changed, why: Some(Why::Altered), ..(*result).clone() };
    let other =
        mailcraft_model::digital_signature::DigitalSignature { verdict: Verdict::NotVerified, why: Some(Why::AddressMismatch), ..(*result).clone() };
    let unlike = mailcraft_model::digital_signature::DigitalSignature::bare(result.format, Verdict::Unchecked, Why::NotAsItCame);
    for result in [bare, unlike, part, changed, other] {
        reset(&mut s);
        let why = format!("{result:?}");
        s.signatures.to_keep.push((signer.clone(), found.clone()));
        s.end_with(ids[0], result);
        s.run("mail.markRead", &json!({"ids": [ids[0]], "read": true})).unwrap();
        assert_eq!(sources(&s), none, "{why}");
    }

    // Mail in the owner's own name.
    reset(&mut s);
    s.mailbox.message_mut(ids[0]).unwrap().from.email = "bob@smime.example".into();
    s.end_with(ids[0], (*result).clone());
    s.run("mail.markRead", &json!({"ids": [ids[0]], "read": true})).unwrap();
    assert_eq!(sources(&s), none);
}
