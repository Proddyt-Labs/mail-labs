// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Security review of #1036: an agent may turn Sign on for the message being written, but
//! turning it off is the owner's to say, every time; and the question about sending says whether
//! the message goes Digitally signed, and with what.

use serde_json::json;

use super::{Access, Class, Verdict, check, classify, describe};
use crate::Session;

const FP: &str = "abababababababababababababababababababababababababababababababab";

/// An IMAP account with a key; whether it always signs.
fn writing(always: bool) -> Session {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setSigning", &json!({"account": a, "key": {"format": "smime", "fingerprint": FP, "label": "Ada Example"}, "always": always}))
        .unwrap();
    s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Rota", "account": a})).unwrap();
    s
}

#[test]
fn an_agent_turns_sign_on_freely_and_off_only_with_the_owner() {
    let s = writing(true);
    // Signed now (Always): off, or the other way round, is asked about every time.
    for params in [json!({"value": false}), json!({})] {
        assert_eq!(classify(&s, "compose.sign", &params), Access::Asked(Class::Send), "{params}");
        match check(&s, "compose.sign", &params, &Class::ALL) {
            Verdict::Ask(Class::Send, what) => assert!(what.contains("without a Digital signature") && what.contains("Rota"), "{what}"),
            other => panic!("{params}: {other:?}"),
        }
    }
    // On again changes nothing that needs anybody.
    assert_eq!(check(&s, "compose.sign", &json!({"value": true}), &[]), Verdict::Run);

    let s = writing(false);
    // Unsigned now: on, the other way round (on) and off (no change) need nobody.
    for params in [json!({"value": true}), json!({}), json!({"value": false})] {
        assert_eq!(check(&s, "compose.sign", &params, &[]), Verdict::Run, "{params}");
    }
}

#[test]
fn the_question_about_sending_says_how_it_is_signed() {
    let mut s = writing(true);
    let d = describe(&s, "compose.send", &json!({}));
    assert!(d.contains("Digitally signed with the S/MIME certificate") && d.contains("Ada Example") && d.contains("…ABABABAB"), "{d}");
    s.run("compose.sign", &json!({"value": false})).unwrap();
    let d = describe(&s, "compose.send", &json!({}));
    assert!(d.contains("without a Digital signature"), "{d}");
    // To be signed, and no key: Send refuses it, and the question says so.
    let a = s.compose.as_ref().unwrap().account;
    s.run("compose.sign", &json!({"value": true})).unwrap();
    s.mailbox.account_mut(a).unwrap().signing.key = None;
    let d = describe(&s, "compose.send", &json!({}));
    assert!(d.contains("can't be yet"), "{d}");
}

/// Review of #1036: Sign turned off for a message named by its `compose` id is asked about by
/// that message, not by the one that is current.
#[test]
fn sign_off_for_a_message_named_by_its_id_is_asked_about_by_that_message() {
    let mut s = writing(true);
    let rota = s.compose_id().unwrap();
    let other = s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Lunch"})).unwrap()["compose"].as_u64().unwrap();
    s.run("compose.sign", &json!({"compose": other, "value": false})).unwrap();
    assert_eq!(s.compose_id(), Some(other), "the unsigned one is current");
    let params = json!({"compose": rota, "value": false});
    assert_eq!(classify(&s, "compose.sign", &params), Access::Asked(Class::Send));
    let what = describe(&s, "compose.sign", &params);
    assert!(what.contains("Rota") && what.contains("without a Digital signature"), "{what}");
    assert_eq!(classify(&s, "compose.sign", &json!({"compose": other, "value": false})), Access::Safe, "already off");
}

/// Which key an account signs with, and Always, are the owner's alone: never an agent's, with
/// any `--allow`.
#[test]
fn an_agent_never_chooses_the_signing_key() {
    let s = writing(false);
    let a = s.compose.as_ref().unwrap().account;
    for params in [json!({"account": a, "key": null}), json!({"account": a, "always": true})] {
        assert_eq!(classify(&s, "account.setSigning", &params), Access::Never, "{params}");
        assert!(!matches!(check(&s, "account.setSigning", &params, &Class::ALL), Verdict::Run | Verdict::Ask(..)), "{params}");
    }
}

/// #2410: a message that would go Digitally signed by its account's Always stays to be signed
/// when it is moved to another account that doesn't sign by default: never sent unsigned by a
/// change of From alone. With no key there, Send refuses it until the owner turns Sign off.
#[test]
fn moving_a_signed_message_to_another_account_keeps_sign_on() {
    let mut s = writing(true);
    let b = s.run("account.add", &json!({"email": "bo@lumen.example", "incoming": {"host": "imap.lumen.example"}})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.compose.as_ref().unwrap().sign, None, "Sign never touched");
    assert_eq!(check(&s, "compose.set", &json!({"account": b}), &[Class::Send]), Verdict::Run);
    s.run("compose.set", &json!({"account": b})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().sign, Some(true));
    let d = describe(&s, "compose.send", &json!({}));
    assert!(!d.contains("without a Digital signature") && d.contains("can't be yet"), "{d}");
    // Back to an account that signs by its own Always: nothing more to pin, nothing lost.
    let mut s = writing(true);
    let c = s.run("account.add", &json!({"email": "cy@lumen.example", "incoming": {"host": "imap.lumen.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setSigning", &json!({"account": c, "key": {"format": "smime", "fingerprint": FP, "label": "Cy"}, "always": true})).unwrap();
    s.run("compose.set", &json!({"account": c})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().sign, None, "its own Always governs it");
    // A message that wasn't to be signed stays as it was.
    let mut s = writing(false);
    let b = s.run("account.add", &json!({"email": "bo@lumen.example", "incoming": {"host": "imap.lumen.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("compose.set", &json!({"account": b})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().sign, None);
}

/// #2424: Send Later's question says how it is signed and from where, as Send's does, so that a
/// signing change between the question and the yes is another question.
#[test]
fn the_question_about_sending_later_says_how_it_is_signed() {
    let mut s = writing(true);
    let later = json!({"at": 2_000_000_000});
    let d = describe(&s, "compose.sendLater", &later);
    assert!(d.contains("Digitally signed with the S/MIME certificate") && d.contains("not before"), "{d}");
    s.compose.as_mut().unwrap().from = "team@mail.example".into();
    assert!(describe(&s, "compose.sendLater", &later).contains("from team@mail.example"));
    let a = s.compose.as_ref().unwrap().account;
    s.mailbox.account_mut(a).unwrap().signing.key = None;
    assert!(describe(&s, "compose.sendLater", &later).contains("can't be yet"));
}

/// #2424: the owner's yes to a send is for the signing key the question was asked with, whole: a
/// key replaced since, though it ends in the digits the question showed, refuses it.
#[test]
fn a_yes_to_a_send_is_refused_when_its_signing_key_changed_since() {
    let mut s = writing(true);
    let a = s.compose.as_ref().unwrap().account;
    let same_tail = format!("{}{}", "cd".repeat(24), &FP[48..]);
    for (id, params) in [("compose.send", json!({})), ("compose.sendLater", json!({"at": 2_000_000_000}))] {
        s.run("account.setSigning", &json!({"account": a, "key": {"format": "smime", "fingerprint": FP, "label": "Ada Example"}, "always": true}))
            .unwrap();
        let what = describe(&s, id, &params);
        let shown = super::bind::Shown::new(&s, id, &params, &what).unwrap();
        assert!(shown.check(&s, id, &params).is_ok(), "{id}: unchanged");
        s.run(
            "account.setSigning",
            &json!({"account": a, "key": {"format": "smime", "fingerprint": same_tail, "label": "Ada Example"}, "always": true}),
        )
        .unwrap();
        assert_eq!(describe(&s, id, &params), what, "{id}: the question reads the same");
        let refused = shown.check(&s, id, &params).err().unwrap();
        assert!(refused.contains("Digitally signed"), "{id}: {refused}");
    }
}
