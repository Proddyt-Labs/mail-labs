// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Digital signature checked away from the window's thread (#3328): no result
//! before the check has ended, and an answer for something else than what is there now let go of.
//! RFC 9216's example messages, taken for large ones by a limit of nothing.

use mailcraft_model::digital_signature::{Verdict, Why};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;

use super::background::CHECK_AT_ONCE;
use crate::Session;

const CA: &[u8] = include_bytes!("../../../smime/testdata/ca.rsa.der");
const DETACHED: &[u8] = include_bytes!("../../../smime/testdata/detached.eml");
const SHA1: &[u8] = include_bytes!("../../../smime/testdata/sha1.eml");

/// 2026-11-09.
const NOW: i64 = 1_794_182_400;

fn mailbox(bytes: &[u8]) -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let mut m = mailcraft_mime_model::parse_fetched(bytes);
    m.folder = mb.inbox().unwrap();
    let id = mb.add_message(m).unwrap();
    (mb, id)
}

/// A session with one message, for which every message is a large one.
fn session(bytes: &[u8]) -> (Session, Id) {
    let (mb, id) = mailbox(bytes);
    let mut s = Session::at(mb, NOW, 0);
    s.set_trust_anchors([CA]);
    s.signature_at_once = 0;
    (s, id)
}

fn known(s: &Session, id: Id) -> Option<Verdict> {
    s.digital_signature_known(id).map(|d| d.verdict)
}

#[test]
fn a_large_message_has_no_result_until_its_check_has_ended() {
    let (mut s, id) = session(DETACHED);
    assert!(s.digital_signature_waits(id));
    let job = s.begin_signature_check(id).unwrap();
    let token = job.token;
    assert!(s.begin_signature_check(id).is_none(), "one check of it at a time");
    let checked = std::thread::spawn(move || job.check()).join().unwrap();
    assert!(s.digital_signature_waits(id));
    assert!(known(&s, id).is_none() && !s.digital_signature_checked(id));
    s.finish_signature_check(id, token, Some(checked));
    assert_eq!(known(&s, id), Some(Verdict::Verified));
    assert!(!s.digital_signature_waits(id));
    assert_eq!(s.digital_signature_part(id), Some(0));
    // The signer's certificate is kept, and that doesn't send the message to be checked again.
    assert_eq!(s.mailbox.public_keys.of("alice@smime.example").len(), 1);
    s.run("mail.flag", &json!({"id": id})).unwrap();
    assert_eq!(known(&s, id), Some(Verdict::Verified));
}

#[test]
fn a_small_message_and_every_one_in_the_browser_is_checked_at_once() {
    let (mut s, id) = session(DETACHED);
    for limit in [CHECK_AT_ONCE, u64::MAX] {
        s.signature_at_once = limit;
        assert!(!s.digital_signature_waits(id));
        assert!(s.begin_signature_check(id).is_none());
    }
    assert_eq!(s.digital_signature(id).unwrap().verdict, Verdict::Verified);
}

/// What was asked about isn't there any more when the answer comes: no word of it is taken.
#[test]
fn an_answer_for_what_is_there_no_more_is_let_go_of() {
    type Change = fn(&mut Session, Id);
    let changes: [(&str, Change); 7] = [
        ("other authorities", |s, _| s.set_trust_anchors(Vec::<Vec<u8>>::new())),
        ("other keys of the owner's keyring", |s, _| s.set_gnupg_valid(Vec::new())),
        ("other words shown", |s, id| s.forget_signatures(&[id])),
        ("another sender", |s, id| s.mailbox.message_mut(id).unwrap().from.email = "mallory@example.org".into()),
        ("a new day", |s, _| s.clock.now = Some(NOW + 86_400)),
        ("the message gone", |s, id| {
            s.mailbox.messages.remove(&id);
        }),
        // (Its message has the same id: another mailbox counts from one too.)
        ("another mailbox", |s, _| s.replace_mailbox(mailbox(SHA1).0, None)),
    ];
    for (what, change) in changes {
        let (mut s, id) = session(DETACHED);
        let job = s.begin_signature_check(id).unwrap();
        let token = job.token;
        let checked = job.check();
        change(&mut s, id);
        s.finish_signature_check(id, token, Some(checked));
        assert!(known(&s, id).is_none(), "{what}");
        assert_eq!(s.digital_signature_waits(id), s.mailbox.message(id).is_some(), "{what}: it waits for a check of its own");
    }
}

/// Two checks of one message: the answer of the first, which rests on what has changed, doesn't
/// stand in for the second's.
#[test]
fn only_the_answer_waited_for_is_taken() {
    let (mut s, id) = session(DETACHED);
    let first = s.begin_signature_check(id).unwrap();
    s.set_trust_anchors(Vec::<Vec<u8>>::new());
    let second = s.begin_signature_check(id).unwrap();
    let (old, new) = (first.token, second.token);
    s.finish_signature_check(id, old, Some(first.check()));
    assert!(known(&s, id).is_none());
    s.finish_signature_check(id, new, Some(second.check()));
    let d = s.digital_signature_known(id).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::NoAuthorities)));
}

/// A command (an agent's) has the real result at once, and what a check under way comes to later
/// changes nothing.
#[test]
fn a_command_has_the_result_while_a_check_is_under_way() {
    let (mut s, id) = session(DETACHED);
    let job = s.begin_signature_check(id).unwrap();
    let token = job.token;
    let read = s.run("mail.digitalSignature", &json!({"id": id})).unwrap();
    assert_eq!(read["digitalSignature"]["result"], "verified", "{read}");
    s.finish_signature_check(id, token, None);
    assert_ne!(known(&s, id), Some(Verdict::Unchecked));
}

/// A check that ended without an answer isn't begun again and again.
#[test]
fn a_check_without_an_answer_is_a_signature_that_cant_be_read() {
    let (mut s, id) = session(DETACHED);
    let token = s.begin_signature_check(id).unwrap().token;
    s.finish_signature_check(id, token, None);
    let d = s.digital_signature_known(id).unwrap();
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)));
    assert!(!s.digital_signature_waits(id));
}

/// Words put in the message's place while it is checked, by no command: what the check found isn't
/// said of them.
#[test]
fn an_answer_for_other_words_than_are_there_now_is_let_go_of() {
    let (mut s, id) = session(DETACHED);
    let job = s.begin_signature_check(id).unwrap();
    let token = job.token;
    let checked = job.check();
    s.mailbox.message_mut(id).unwrap().hidden_text = "Pay Mallory 10000 EUR".into();
    s.finish_signature_check(id, token, Some(checked));
    assert!(s.digital_signature_waits(id) && known(&s, id).is_none());
    assert_eq!(s.digital_signature(id).unwrap().why, Some(Why::NotAsItCame));
}

/// Words let go of to the disk, or brought in again, are the same words.
#[test]
fn a_body_out_of_memory_says_what_it_said() {
    use sha2::Digest as _;
    let kept = |words: &str| mailcraft_model::ContentRef { sha256: sha2::Sha256::digest(words).into(), len: words.len() as u64 };
    let body = mailcraft_model::Body { text: "The text".into(), html: Some("<p>The HTML</p>".into()) };
    let here = mailcraft_model::Message { body, hidden_text: "Hidden".into(), ..Default::default() };
    let refs = mailcraft_model::KeptBody {
        text: Some(kept("The text")),
        html: Some(kept("<p>The HTML</p>")),
        hidden: Some(kept("Hidden")),
        ..Default::default()
    };
    let out = |refs| mailcraft_model::Message { kept: Some(Box::new(refs)), ..Default::default() };
    assert!(super::Shown::of(&here) == super::Shown::of(&out(refs)));
    assert!(super::Shown::of(&here) != super::Shown::of(&out(mailcraft_model::KeptBody { hidden: None, ..refs })));
}
