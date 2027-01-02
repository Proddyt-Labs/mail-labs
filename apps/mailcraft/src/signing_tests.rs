// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Signing at Send (#30 part 5): what can't be signed is taken out of the run and said, never
//! sent; what is signed goes as its signed bytes. Every name and message is invented.

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::signing::SigningKey;
use mailcraft_model::sync::{SendUp, SyncRequest, SyncResult};
use mailcraft_model::{Address, Body, Message};
use mailcraft_ui_egui::digital_signatures::SigningHost;

use crate::key_holders::TokenRef;
use crate::signing::*;

fn message(id: u64, sign: bool) -> Message {
    Message {
        id,
        from: Address::new("Owner", "owner@example.org"),
        to: vec![Address::new("Kit", "kit@example.net")],
        subject: "Rota".into(),
        date: 1_790_000_000,
        message_id: format!("rota.{id}@example.org"),
        body: Body { text: "Hello Kit,\n".into(), html: None },
        sign_with: sign.then(|| SigningKey::new(SignatureFormat::Smime, &"AB".repeat(32), "Owner").unwrap()),
        ..Message::default()
    }
}

/// A stand-in signer: signs message 1, can't sign the rest.
fn stand_in(m: &mut Message) -> Result<(), Refused> {
    if m.sign_with.is_none() {
        return Ok(());
    }
    if m.id != 1 {
        return Err("the smartcard Kit needs its PIN".into());
    }
    let entity = mailcraft_mime_model::signable(m);
    finish(m, &entity, mailcraft_mime::SignatureKind::Smime, "sha-256", &[0x30, 0x03, 0x02, 0x01, 0x01]).map_err(Refused::from)
}

#[test]
fn what_cant_be_signed_is_taken_out_and_said() {
    let mut outbox = vec![message(1, true), message(2, true), message(3, false)];
    let unsigned = sign_outbox_with(&mut outbox, &stand_in, &|| false);
    assert_eq!(outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [1, 3]);
    assert_eq!(unsigned.len(), 1);
    assert_eq!(unsigned[0].message, 2);
    assert!(unsigned[0].why.contains("PIN"));
    assert!(!mailcraft_mime_model::signature_missing(&outbox[0]), "signed");
    let wire = mailcraft_mime_model::write(&outbox[0], &Default::default());
    let parts = mailcraft_mime::signed_parts(&wire).unwrap();
    assert_eq!(parts.content, mailcraft_mime_model::signable(&message(1, true)));
}

#[test]
fn a_send_that_cant_be_signed_is_held() {
    let up = |id| SendUp { message: id, draft: None, mime: Some(Box::new(message(id, true))), discard: String::new(), ..Default::default() };
    let mut sends = vec![up(1), up(2)];
    let held = sign_sends_with(&mut sends, &stand_in, &|| false);
    assert_eq!(sends.len(), 1);
    assert!(matches!(&held[..], [u] if u.message == 2 && !u.encrypting && u.why.contains("PIN")), "{held:?}");
}

#[test]
fn a_pin_goes_to_the_token_it_was_asked_for() {
    let host = Host::default();
    assert_eq!(host.pin_wanted(), None);
    host.give_pin("1234".into());
    let token = TokenRef { slot: 1, serial: "0001".into(), label: "Owner's card".into() };
    assert!(host.pin_for(&token).is_none(), "a PIN nobody asked for is let go of");
    host.want_pin(token.clone());
    assert_eq!(host.pin_wanted().as_deref(), Some("Owner's card"));
    assert_eq!(host.pin_wanted(), None, "asked once");
    host.give_pin("1234".into());
    assert_eq!(host.pin_for(&token).map(|p| p.expose().to_string()).as_deref(), Some("1234"));
    host.forget_pin(&token);
    assert!(host.pin_for(&token).is_none());
}

#[test]
fn agent_answers_are_read() {
    let rsa = mailcraft_assuan::sexp::parse(b"(10:public-key(3:rsa(1:n3:\x01\x02\x03)(1:e1:\x03)))").unwrap();
    assert!(matches!(agent_key(&rsa), Some(mailcraft_openpgp::AgentKey::Rsa { n: [1, 2, 3], e: [3] })));
    let ecc = mailcraft_assuan::sexp::parse(b"(10:public-key(3:ecc(5:curve10:NIST P-384)(1:q2:\x04\x01)))").unwrap();
    let key = agent_key(&ecc).unwrap();
    assert_eq!(key.hash(), mailcraft_openpgp::HashAlgorithm::Sha384);
    // Every name the OpenPGP crate knows the curve by takes the hash it needs (#2422).
    for (curve, hash) in [
        ("p-384", mailcraft_openpgp::HashAlgorithm::Sha384),
        (" NIST P-521 ", mailcraft_openpgp::HashAlgorithm::Sha512),
        ("ed25519", mailcraft_openpgp::HashAlgorithm::Sha256),
    ] {
        assert_eq!(mailcraft_openpgp::AgentKey::Ecc { curve, q: &[4, 1] }.hash(), hash, "{curve}");
    }
    assert!(agent_key(&mailcraft_assuan::sexp::parse(b"(10:public-key(3:dsa))").unwrap()).is_none());
}

#[test]
fn one_bad_fingerprint_doesnt_lose_the_owners_other_keys() {
    let listed = ["".to_string(), "AB12".to_string(), "zz".to_string(), "0".repeat(65), "cd34".to_string()];
    assert_eq!(exportable(&listed), ["AB12", "cd34"], "#2422");
    assert!(exportable(&["--export-secret-keys".to_string()]).is_empty());
}

#[test]
fn certificates_are_named_by_their_sha256() {
    assert_eq!(sha256_named(&"0A".repeat(32)), Some([0x0A; 32]));
    assert_eq!(sha256_named("0A"), None);
    assert_eq!(sha256_named(&"ZZ".repeat(32)), None);
}

#[test]
fn the_owners_own_keys_are_read_from_gpgs_listing() {
    let listing = b"sec:u:255:22:AAAAAAAAAAAAAAAA:1700000000:::u:::scESC:::+::ed25519:::0:\n\
fpr:::::::::0123456789ABCDEF0123456789ABCDEF01234567:\n\
grp:::::::::0000000000000000000000000000000000000000:\n\
uid:u::::1700000000::X::Owner <owner@example.org>::::::::::0:\n\
ssb:u:255:18:BBBBBBBBBBBBBBBB:1700000000::::::e:::+::cv25519::\n\
fpr:::::::::FEDCBA9876543210FEDCBA9876543210FEDCBA98:\n\
sec:u:2048:1:CCCCCCCCCCCCCCCC:1700000000:::u:::scESC:::+:::23::0:\n\
fpr:::::::::not hex at all:\n\
fpr:::::::::1111111111111111111111111111111111111111:\n";
    // The keys signing lists are those File › Options › Security lists (`own_keys::gnupg`).
    let hex = |l: &[u8]| -> Vec<String> {
        crate::own_keys::gnupg::secret_in(l, 0).into_iter().map(|k| k.fingerprint.chars().filter(char::is_ascii_hexdigit).collect()).collect()
    };
    assert_eq!(hex(listing), ["0123456789ABCDEF0123456789ABCDEF01234567"], "primary keys only; a subkey's and a broken one aren't");
    assert!(hex(&[0xFF; 64]).is_empty());
}

/// Security review of #1036: a message that can't be signed is said in a piece that isn't the
/// run's last, so the window keeps listening while the rest of the Outbox goes, and the run's own
/// last piece still comes and is the only last one (else what was sent after it is sent again).
#[test]
fn a_message_that_cant_be_signed_doesnt_end_the_run_for_the_rest_of_the_outbox() {
    let mut request = SyncRequest { outbox: vec![message(2, true), message(3, false)], ..Default::default() };
    request.account.id = 7;
    let mut pieces: Vec<SyncResult> = Vec::new();
    let mut ran_with = Vec::new();
    signed_run(
        request,
        &stand_in,
        &|| false,
        |request, deliver| {
            ran_with = request.outbox.iter().map(|m| m.id).collect();
            deliver(SyncResult { account: 7, sent: vec![3], partial: true, ..Default::default() });
            deliver(SyncResult { account: 7, ..Default::default() });
        },
        &mut |piece| {
            pieces.push(piece);
            true
        },
    );
    assert_eq!(ran_with, [3], "the message that couldn't be signed is out of the run, the other goes");
    assert_eq!(pieces.len(), 3);
    assert_eq!(pieces[0].unsigned.iter().map(|u| u.message).collect::<Vec<_>>(), [2]);
    assert!(pieces[0].partial, "the held message's piece isn't the last");
    assert_eq!(pieces[1].sent, [3], "what went after it is said");
    assert_eq!(pieces.iter().filter(|p| !p.partial).count(), 1, "one last piece");
    assert!(pieces.last().is_some_and(|p| !p.partial), "and it is the run's own, at the end");

    // Nobody listening: nothing more is done.
    let mut ran = false;
    let request = SyncRequest { outbox: vec![message(2, true)], ..Default::default() };
    signed_run(request, &stand_in, &|| false, |_, _| ran = true, &mut |_| false);
    assert!(!ran);

    // An Exchange run's piece for what it couldn't sign isn't its last either.
    // (Said as unsigned, held by the engine as an IMAP run's are, never as a send's outcome, #2424.)
    let held = vec![mailcraft_model::signing::Unsigned { message: 2, why: "no PIN".into(), encrypting: false }];
    let piece = held_piece(7, "owner@example.org".into(), held).unwrap();
    assert!(piece.partial && piece.unsigned.len() == 1 && piece.sent.is_empty());
    assert!(held_piece(7, String::new(), Vec::new()).is_none(), "nothing held, no piece");
}

/// Review of #1036: a certificate of an authority, though for mail and in its dates, is no
/// choice to sign with (the signer refuses it, and the message would only be held); the same
/// certificate without the authority's marks is.
#[test]
fn an_authoritys_certificate_is_no_signing_choice() {
    use crate::key_holders::certificate::HeldCertificate;
    let made = |ca: bool| {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut p = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        p.subject_alt_names = vec![rcgen::SanType::Rfc822Name("ada@example.org".try_into().unwrap())];
        if ca {
            p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        }
        let der = p.self_signed(&key).unwrap().der().to_vec();
        HeldCertificate::read(der, Some(1_800_000_000)).unwrap()
    };
    let authority = made(true);
    assert!(authority.authority);
    assert!(!signs_mail(&authority));
    let own = made(false);
    assert!(!own.authority);
    assert!(signs_mail(&own));
}

/// Review of #1036: two tokens that want their PIN before the window asks are both asked for,
/// one at a time, each once.
#[test]
fn every_token_that_wants_its_pin_is_asked_for_in_turn() {
    let host = Host::default();
    let a = TokenRef { slot: 1, serial: "0001".into(), label: "First card".into() };
    let b = TokenRef { slot: 2, serial: "0002".into(), label: "Second card".into() };
    host.want_pin(a.clone());
    host.want_pin(b.clone());
    host.want_pin(a.clone());
    assert_eq!(host.pin_wanted().as_deref(), Some("First card"));
    host.want_pin(a.clone());
    host.give_pin("1111".into());
    assert_eq!(host.pin_wanted().as_deref(), Some("Second card"), "the first isn't asked for twice");
    host.give_pin("2222".into());
    assert_eq!(host.pin_wanted(), None);
    assert_eq!(host.pin_for(&a).map(|p| p.expose().to_string()).as_deref(), Some("1111"));
    assert_eq!(host.pin_for(&b).map(|p| p.expose().to_string()).as_deref(), Some("2222"));
}

/// Review of #1036: once the owner stops the run, nothing more is signed (no PIN or passphrase
/// asked for): what was held stays held, a message still to be signed waits in the Outbox
/// unsaid, and one that needs no signature is left to the run, which stops by itself.
#[test]
fn a_stopped_run_signs_nothing_more() {
    let stop = std::cell::Cell::new(false);
    let asked = std::cell::Cell::new(0);
    let sign = |m: &mut Message| {
        if m.sign_with.is_some() {
            asked.set(asked.get() + 1);
            // The owner stops while the first is at the key holder.
            stop.set(true);
        }
        stand_in(m)
    };
    let mut outbox = vec![message(2, true), message(1, true), message(3, false)];
    let unsigned = sign_outbox_with(&mut outbox, &sign, &|| stop.get());
    assert_eq!(asked.get(), 1, "nothing signed after the stop");
    assert_eq!(unsigned.iter().map(|u| u.message).collect::<Vec<_>>(), [2], "the one tried is held");
    assert_eq!(outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [3], "the one not tried waits, unsaid");

    let up =
        |id, signed| SendUp { message: id, draft: None, mime: Some(Box::new(message(id, signed))), discard: String::new(), ..Default::default() };
    let mut sends = vec![up(1, true), up(2, true)];
    let held = sign_sends_with(&mut sends, &stand_in, &|| true);
    assert!(held.is_empty() && sends.is_empty(), "stopped before it began: nothing asked, nothing held");
}

/// Review of #1036: a token wanted again while it is being asked about isn't queued a second
/// time (the owner would be asked twice for one PIN).
#[test]
fn a_token_being_asked_about_isnt_wanted_again() {
    let host = Host::default();
    let token = TokenRef { slot: 1, serial: "0001".into(), label: "Owner's card".into() };
    host.want_pin(token.clone());
    assert!(host.pin_wanted().is_some());
    host.want_pin(token.clone());
    assert_eq!(host.pin_wanted(), None, "asked once");
    host.give_pin("1234".into());
    assert!(host.pin_for(&token).is_some());
}

/// CodeRabbit on #3222: a question the owner closed is said as that, not as a key that failed.
#[test]
fn a_cancelled_question_is_not_said_as_a_key_that_failed() {
    use crate::key_holders::KeyHolderError;
    use mailcraft_smime::SignError;
    let cancelled = crate::signing::not_signed(SignError::Holder(KeyHolderError::Cancelled));
    assert_eq!(cancelled, "the question about its key was cancelled");
    let unanswered = crate::signing::not_signed(SignError::Holder(KeyHolderError::NotAnswered));
    assert_eq!(unanswered, "the question about its key wasn't answered");
    let failed = crate::signing::not_signed(SignError::Holder(KeyHolderError::System("x".into())));
    assert!(failed.contains("couldn't sign"), "{failed}");
}

/// CodeRabbit on #3222: the system's question about a key can be open when the owner stops the
/// run. A yes to it afterwards signs the message, but doesn't send it, nor one signed before it.
#[test]
fn a_yes_after_the_stop_sends_nothing() {
    let stop = std::cell::Cell::new(false);
    let sign = |m: &mut Message| {
        let id = std::mem::replace(&mut m.id, 1);
        // The owner stops while the second is asked about, and then says yes.
        stop.set(stop.get() || id == 5);
        let signed = stand_in(m);
        m.id = id;
        signed
    };
    let mut outbox = vec![message(4, true), message(5, true), message(6, false)];
    let unsigned = sign_outbox_with(&mut outbox, &sign, &|| stop.get());
    assert!(unsigned.is_empty(), "nothing failed, so nothing is held");
    assert_eq!(outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [6], "the signed ones wait for the next run");

    stop.set(false);
    let up =
        |id, signed| SendUp { message: id, draft: None, mime: Some(Box::new(message(id, signed))), discard: String::new(), ..Default::default() };
    let mut sends = vec![up(4, true), up(5, true), up(6, false)];
    assert!(sign_sends_with(&mut sends, &sign, &|| stop.get()).is_empty());
    assert_eq!(sends.iter().map(|s| s.message).collect::<Vec<_>>(), [6]);
}

/// The same for a Microsoft Graph run, which didn't ask whether it was stopped at all.
#[test]
fn a_graph_run_is_signed_for_with_its_own_stop() {
    let source = include_str!("main.rs").replace("\r\n", "\n");
    let body = source.split("fn signed_graph(").nth(1).and_then(|rest| rest.split("\n}\n").next()).unwrap();
    assert!(body.contains("request.cancel.clone()"));
    assert!(body.contains("sign_outbox(&mut request.outbox, &stopped)") && body.contains("sign_sends(&mut mail.sends, &stopped)"));
}

/// CodeRabbit on #3222: another mailbox is opened while the system asks about a key, and its
/// Send/Receive starts before the answer. The yes still sends nothing from the old one.
#[test]
fn a_yes_after_the_next_run_started_sends_nothing() {
    use std::sync::atomic::Ordering::Relaxed;
    let runs = mailcraft_ui_egui::run_stop::RunStop::default();
    let old = runs.begin();
    let sign = |m: &mut Message| {
        runs.store(true, Relaxed);
        runs.begin();
        stand_in(m)
    };
    let mut outbox = vec![message(1, true)];
    assert!(sign_outbox_with(&mut outbox, &sign, &|| old.load(Relaxed)).is_empty());
    assert!(outbox.is_empty() && !runs.load(Relaxed));
    // The desktop's IMAP run takes its flag the same way.
    let host = include_str!("main.rs").replace("\r\n", "\n");
    assert!(host.contains("let (wake, cancel) = (sync_ctx.clone(), runs.begin());"));
}
