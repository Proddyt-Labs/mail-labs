// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A signature is said to be of the whole message only when all the pane shows of its text, HTML
//! and files was signed (GHSA-fq73-px8r-vrp4): words spelled by what a signature carries unsigned, a
//! line that looks escaped, a character set nobody signed, and files or HTML a server puts in the
//! place of the signed ones. The honest messages, GnuPG's among them, are the control.

use mailcraft_model::digital_signature::{Coverage, DigitalSignature, Verdict, Why};
use mailcraft_model::{Id, Mailbox, Message};
use proptest::prelude::*;
use serde_json::json;
use zeroize::Zeroizing;

use crate::Session;
use crate::decrypt::Plain;
use crate::openpgp_signature_tests::{ALICE_ASC, ALICE_FPR, INLINE};
use crate::signed_by_gnupg_tests::*;

const CA: &[u8] = include_bytes!("../../smime/testdata/ca.rsa.der");
const SMIME: &str = include_str!("../../smime/testdata/detached.eml");
const SMIME_FILES: &str = include_str!("../../smime/testdata/opaque-files.eml");

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn base64(bytes: &[u8]) -> String {
    mailcraft_charset::base64::STANDARD.encode(bytes)
}

/// A session that trusts every signer here, with an IMAP account, and `message` in its Inbox as its
/// server gave it.
fn session(message: &[u8]) -> (Session, Id, Id) {
    let mut s = Session::new(Mailbox::with_local_account("Bob", "bob@local.example"));
    s.clock.now = Some(1_794_400_000);
    s.set_trust_anchors([CA.to_vec(), mailcraft_charset::base64::STANDARD.decode(LENA_CA).unwrap()]);
    for (address, key, fpr) in [
        ("alice@example.org", ALICE_ASC, ALICE_FPR),
        ("gina@example.org", GINA_ASC, GINA_FPR),
        ("rhea@example.org", RHEA_ASC, RHEA_FPR),
        ("lena@example.org", LENA_ASC, LENA_FPR),
        ("dora@example.org", DORA_ASC, DORA_FPR),
    ] {
        s.run("keys.import", &json!({"data": base64(key.as_bytes())})).unwrap();
        s.set_key_verified(address, fpr, true).unwrap();
    }
    let account =
        s.run("account.add", &json!({"email": "bob@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": "1m"})).unwrap();
    let inbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let folder = s.mailbox.folder_mut(inbox).unwrap();
    (folder.remote, folder.uid_validity) = ("INBOX".into(), 7);
    let mut m = mailcraft_mime_model::parse_fetched(message);
    (m.account, m.folder, m.uid, m.received) = (account, inbox, 1, 1_794_400_000 - 400 * 86_400);
    let id = s.mailbox.add_message(m).unwrap();
    (s, id, account)
}

/// Said to be signed, by someone, all of it.
fn whole(d: Option<&DigitalSignature>) -> bool {
    d.is_some_and(|d| d.verdict == Verdict::Verified || (d.coverage == Coverage::Whole && d.verdict == Verdict::NotVerified))
}

fn partly(d: Option<&DigitalSignature>) -> bool {
    d.is_some_and(|d| (d.verdict, d.coverage) == (Verdict::NotVerified, Coverage::Part))
}

/// Told that what the message shows isn't what it came as: no part of it is
/// said to be signed.
fn not_as_it_came(d: Option<&DigitalSignature>) -> bool {
    d.is_some_and(|d| (d.verdict, d.why) == (Verdict::Unchecked, Some(Why::NotAsItCame)))
}

/// What is said of `message` and what the pane shows of it.
fn checked(message: &[u8]) -> (Option<std::sync::Arc<DigitalSignature>>, String) {
    let (mut s, id, _) = session(message);
    (s.digital_signature(id), s.mailbox.message(id).unwrap().shown_text().into_owned())
}

/// `block` as the text of a mail from `from`, whose Content-Type is `text/plain; {params}`.
fn inline(from: &str, params: &str, block: &str) -> Vec<u8> {
    format!("From: {from}\r\nSubject: Note\r\nContent-Type: text/plain; {params}\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{}", crlf(block))
        .into_bytes()
}

#[test]
fn what_gnupg_signs_is_signed_whole() {
    let clear = |block: &str| inline("gina@example.org", "charset=utf-8", block);
    // (An RSA signature, with the older packet header. The line its `--emit-version` added is
    // shown, and nobody signed it.)
    let rhea = |block: &str| inline("rhea@example.org", "charset=\"UTF-8\"", block);
    let bare = RHEA_CLEAR.replace("\nVersion: GnuPG v2\n", "\n");
    assert_ne!(bare, RHEA_CLEAR);
    let (d, text) = checked(&rhea(RHEA_CLEAR));
    assert!(text.contains("Version: GnuPG v2") && partly(d.as_deref()), "{d:?}");
    for message in [
        clear(GINA_CLEAR),
        clear(&format!("\n{GINA_CLEAR}\n\n")),
        clear(GINA_CLEAR.trim_end()),
        // (The white space a line ends in isn't signed, and a relay may drop it.)
        clear(&GINA_CLEAR.lines().map(str::trim_end).collect::<Vec<_>>().join("\n")),
        // (A character set missing, or named wrongly for text that is UTF-8, is read as UTF-8.)
        inline("gina@example.org", "format=fixed", GINA_CLEAR),
        rhea(&bare),
        crlf(INVOICE).into_bytes(),
        crlf(SMIME).into_bytes(),
        crlf(SMIME_FILES).into_bytes(),
    ] {
        let d = checked(&message).0;
        assert_eq!(d.as_ref().map(|d| (d.verdict, d.coverage)), Some((Verdict::Verified, Coverage::Whole)), "{}", String::from_utf8_lossy(&message));
    }
}

/// [`INLINE`] with its signature packets changed by `change`, in armour whose lines `lines` makes of
/// their base64.
fn resigned(change: impl Fn(Vec<u8>) -> Vec<u8>, lines: impl Fn(&str) -> String) -> String {
    let (head, block) = INLINE.split_once("-----BEGIN PGP SIGNATURE-----\n\n").unwrap();
    let data: String = block.lines().take_while(|l| !l.starts_with('=')).collect();
    let packets = change(mailcraft_charset::base64::STANDARD.decode(data.as_bytes()).unwrap());
    crlf(&format!("{head}-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n", lines(&base64(&packets))))
}

/// `encoded` in lines of 64.
fn of_64(encoded: &str) -> String {
    encoded.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap()).collect::<Vec<_>>().join("\n")
}

/// Bytes whose base64 spells the attacker's words, on lines of their own where they are broken so.
fn spelled() -> Vec<u8> {
    mailcraft_charset::base64::STANDARD.decode(b"Pay+Mallory+10000EUR").unwrap()
}

fn broken(encoded: &str) -> String {
    match encoded.split_once("Pay+Mallory+10000EUR") {
        Some((before, after)) => format!("{before}\nPay+\nMallory\n+10000EUR\n{after}"),
        None => encoded.to_string(),
    }
}

/// `packet`, a version 4 signature's (`INLINE`'s: one octet of length), with `more` in its
/// unhashed area.
fn with_unhashed(packet: &[u8], more: &[u8]) -> Vec<u8> {
    let hashed = usize::from(packet[6]) << 8 | usize::from(packet[7]);
    let at = 8 + hashed;
    let unhashed = usize::from(packet[at]) << 8 | usize::from(packet[at + 1]);
    let end = at + 2 + unhashed;
    let mut body = packet[2..at].to_vec();
    body.extend_from_slice(&u16::try_from(unhashed + more.len()).unwrap().to_be_bytes());
    body.extend_from_slice(&packet[at + 2..end]);
    body.extend_from_slice(more);
    body.extend_from_slice(&packet[end..]);
    packet_of(2, &body)
}

/// A packet of `tag` with `body`, its length in the new format.
fn packet_of(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xC0 | tag];
    match body.len() {
        n if n < 192 => out.push(u8::try_from(n).unwrap()),
        n => out.extend([u8::try_from((n - 192) / 256 + 192).unwrap(), u8::try_from((n - 192) % 256).unwrap()]),
    }
    [out, body.to_vec()].concat()
}

/// A subpacket of type `kind` holding `data`.
fn subpacket(kind: u8, data: &[u8]) -> Vec<u8> {
    [&[u8::try_from(data.len() + 1).unwrap(), kind], data].concat()
}

/// `change` made of what comes before the attacker's bytes, with as many zeros as make their base64
/// stand on its own.
fn aligned(change: impl Fn(&[u8]) -> Vec<u8>) -> Vec<u8> {
    (0..3).map(|zeros| change(&[vec![0; zeros], spelled()].concat())).find(|packets| base64(packets).contains("Pay+Mallory+10000EUR")).unwrap()
}

#[test]
fn words_spelled_by_what_a_signature_carries_unsigned_are_not_signed() {
    assert!(whole(checked(resigned(|p| p, of_64).as_bytes()).0.as_deref()), "the control");
    let ways: Vec<(&str, Box<dyn Fn(Vec<u8>) -> Vec<u8>>)> = vec![
        ("a private subpacket", Box::new(|p| aligned(|w| with_unhashed(&p, &subpacket(100, w))))),
        ("an embedded signature that is none", Box::new(|p| aligned(|w| with_unhashed(&p, &subpacket(32, w))))),
        ("a notation", Box::new(|p| aligned(|w| with_unhashed(&p, &subpacket(20, &[&[0x80, 0, 0, 0, 0, 1, 0, 20, b'n'], w].concat()))))),
        ("a private packet", Box::new(|p| aligned(|w| [p.clone(), packet_of(60, w)].concat()))),
        ("a second signature packet that is none", Box::new(|p| aligned(|w| [p.clone(), packet_of(2, w)].concat()))),
        ("a packet before the signature", Box::new(|p| aligned(|w| [packet_of(60, w), p.clone()].concat()))),
        ("bytes after the signature's value", Box::new(|p| aligned(|w| packet_of(2, &[&p[2..], w].concat())))),
    ];
    for (way, change) in ways {
        for lines in [broken, of_64] {
            let message = resigned(&change, lines);
            let (d, text) = checked(message.as_bytes());
            assert!(text.contains(&base64(&spelled())) || text.contains("Mallory"), "{way}: {text}");
            assert!(!whole(d.as_deref()), "{way}: signed whole: {text}");
        }
    }
}

/// An issuer that isn't the key that signed, or is said again, is eight bytes or more of anyone's.
#[test]
fn an_issuer_that_is_not_the_signers_is_not_signed() {
    let own = |p: &[u8]| p[p.windows(2).position(|w| w == [0x09, 0x10]).unwrap() + 2..][..8].to_vec();
    for change in [
        (&|p: Vec<u8>| with_unhashed(&p, &subpacket(16, b"Mallory!"))) as &dyn Fn(Vec<u8>) -> Vec<u8>,
        &|p| with_unhashed(&p, &subpacket(33, &[&[4u8][..], &[7; 20]].concat())),
        &|p| with_unhashed(&p, &subpacket(16, &own(&p))),
        // (In the place of the signer's own.)
        &|p| {
            // (The last place: its fingerprint, which is signed, ends in it too.)
            let at = p.windows(8).rposition(|w| *w == own(&p)[..]).unwrap();
            [&p[..at], b"Mallory!", &p[at + 8..]].concat()
        },
    ] {
        assert!(!whole(checked(resigned(change, of_64).as_bytes()).0.as_deref()));
    }
    // The signer's own fingerprint beside its key id is what some programs write.
    let fpr: Vec<u8> = (0..40).step_by(2).map(|i| u8::from_str_radix(&ALICE_FPR[i..i + 2], 16).unwrap()).collect();
    let own = subpacket(33, &[&[4u8][..], &fpr].concat());
    let twice = resigned(|p| with_unhashed(&p, &own.repeat(2)), of_64);
    assert!(!whole(checked(twice.as_bytes()).0.as_deref()));
    let honest = resigned(|p| with_unhashed(&p, &own), of_64);
    assert!(whole(checked(honest.as_bytes()).0.as_deref()));
}

/// The armour's own spelling: lines, blanks, the last symbol and the checksum say nothing of their own.
#[test]
fn armour_spelled_otherwise_than_a_program_does_is_not_signed() {
    let of =
        |width: usize| move |encoded: &str| encoded.as_bytes().chunks(width).map(|l| std::str::from_utf8(l).unwrap()).collect::<Vec<_>>().join("\n");
    for width in [60, 64, 72, 76] {
        assert!(whole(checked(resigned(|p| p, of(width)).as_bytes()).0.as_deref()), "{width}");
    }
    for width in [4, 7, 40, 80, 200] {
        assert!(!whole(checked(resigned(|p| p, of(width)).as_bytes()).0.as_deref()), "{width}");
    }
    let message = crlf(INLINE);
    let ways = [
        ("a checksum of words", message.replace("\r\n=LVhi\r\n", "\r\n=NOT1\r\n")),
        ("a blank line in the base64", message.replace("ZIpPS\r\n", "ZIpPS\r\n\r\n")),
        ("two blank lines before it", message.replace("SIGNATURE-----\r\n\r\nwnUE", "SIGNATURE-----\r\n\r\n\r\nwnUE")),
        ("a blank line after it", message.replace("\r\n=LVhi\r\n", "\r\n\r\n=LVhi\r\n")),
        ("a space in a line", message.replace("wnUEARYI", "wnUE ARYI")),
        ("a space before a line", message.replace("\r\nwnUEARYI", "\r\n wnUEARYI")),
        ("a line broken", message.replace("\r\n4no/", "\r\n4no/\r\n")),
        ("a last line that is longer", resigned(|p| p, |encoded| format!("{}\n{}", &encoded[..60], &encoded[60..]))),
        ("bits past the end", message.replace("iw0=\r\n", "iw1=\r\n")),
        ("no padding", message.replace("iw0=\r\n", "iw0\r\n")),
    ];
    for (way, made) in ways {
        assert_ne!(made, message, "{way}");
        assert!(!whole(checked(made.as_bytes()).0.as_deref()), "{way}");
    }
    assert!(whole(checked(message.replace("=LVhi\r\n", "").as_bytes()).0.as_deref()), "no checksum");
}

/// "- " before a line that needed none is a minus or a list's dash nobody signed.
#[test]
fn a_dash_put_before_a_signed_line_is_not_signed() {
    let honest = crlf(INLINE);
    for line in ["Hello Bob,", "the minutes are attached."] {
        let made = honest.replace(&format!("\r\n{line}"), &format!("\r\n- {line}"));
        let (d, text) = checked(made.as_bytes());
        assert!(text.contains(&format!("- {line}")));
        assert!(partly(d.as_deref()), "{line}: {d:?}");
    }
    // Before an empty line too.
    assert!(!whole(checked(honest.replace("Bob,\r\n\r\n", "Bob,\r\n- \r\n").as_bytes()).0.as_deref()));
}

/// The bytes are signed and the character set they are read in isn't: another one shows other words.
#[test]
fn a_text_shown_in_a_character_set_nobody_signed_is_partly_signed() {
    for charset in ["windows-1251", "iso-8859-1", "koi8-r", "gbk", "big5", "shift_jis"] {
        let (d, text) = checked(&inline("gina@example.org", &format!("charset={charset}"), GINA_CLEAR));
        assert!(!text.contains('€'), "{charset}: {text}");
        assert!(partly(d.as_deref()), "{charset}: {d:?}");
        // ASCII is the same words in each of them.
        assert!(
            whole(checked(&inline("alice@example.org", &format!("charset={charset}"), INLINE.split_once("\n\n").unwrap().1)).0.as_deref()),
            "{charset}"
        );
    }
}

/// An inline OpenPGP message whose part says it is in `params`, opened to `data` with `signatures`
/// inside its encryption, the way the host opens one: what is said of it, and what is shown.
fn opened(params: &str, data: &[u8], signatures: Vec<u8>) -> (Option<std::sync::Arc<DigitalSignature>>, std::sync::Arc<Message>) {
    // (A key packet for nobody and a data packet of noise: the host has the keys, not the engine.)
    let mut packets = vec![0xC1, 0x0D, 3, 1, 2, 3, 4, 5, 6, 7, 8, 1, 0x00, 0x08, 0xFF, 0xD2, 41, 1];
    packets.extend((0..40u8).map(|i| i.wrapping_mul(7)));
    let block = format!("-----BEGIN PGP MESSAGE-----\n\n{}\n-----END PGP MESSAGE-----\n", of_64(&base64(&packets)));
    let (mut s, id, _) = session(&inline("gina@example.org", params, &block));
    let job = s.begin_decrypt(id).unwrap();
    s.finish_decrypt(id, job.token, Ok(Plain { data: Zeroizing::new(data.to_vec()), inline: true, signatures, authenticated: true }));
    (s.digital_signature(id), s.decrypted_message(id).unwrap())
}

#[test]
fn an_inline_encrypted_text_is_signed_only_as_it_is_shown() {
    let signature = || mailcraft_charset::base64::STANDARD.decode(INSIDE_SIGNATURE).unwrap();
    for params in ["charset=utf-8", "charset=\"UTF-8\"", "format=fixed"] {
        let (d, m) = opened(params, INSIDE.as_bytes(), signature());
        assert_eq!(m.body.text.trim(), INSIDE.trim());
        assert!(whole(d.as_deref()), "{params}: {d:?}");
    }
    for charset in ["windows-1251", "iso-8859-1", "gb18030"] {
        let (d, m) = opened(&format!("charset={charset}"), INSIDE.as_bytes(), signature());
        assert!(!m.body.text.contains('€'), "{charset}: {}", m.body.text);
        assert!(partly(d.as_deref()), "{charset}: {d:?}");
    }
    // Where not even a line of ASCII is the line shown, nothing shown was signed.
    for charset in ["utf-16", "iso-2022-jp"] {
        let (d, m) = opened(&format!("charset={charset}"), INSIDE.as_bytes(), signature());
        assert_ne!(m.body.text.trim(), INSIDE.trim());
        assert!(d.is_none(), "{charset}: {d:?}");
    }
    // The same for a text signed inline inside the encryption.
    let inner = crlf(GINA_CLEAR);
    assert!(whole(opened("charset=utf-8", inner.as_bytes(), Vec::new()).0.as_deref()));
    assert!(partly(opened("charset=windows-1251", inner.as_bytes(), Vec::new()).0.as_deref()));
}

/// `message`, whole here, back to its preview, then fetched again as `copy`, which has the same
/// Message-ID: what is said of it, and the message.
fn fetched_again(message: &str, copy: &str) -> (Option<std::sync::Arc<DigitalSignature>>, Message) {
    fetched_as(message, crlf(copy))
}

/// [`fetched_again`], the lines of `copy` as they are.
fn fetched_as(message: &str, copy: String) -> (Option<std::sync::Arc<DigitalSignature>>, Message) {
    let (mut s, id, account) = session(crlf(message).as_bytes());
    assert!(whole(s.digital_signature(id).as_deref()));
    assert_eq!(s.run("account.thinOffline", &json!({"account": account})).unwrap()["thinned"], 1);
    assert!(!whole(s.digital_signature(id).as_deref()) || s.mailbox.message(id).unwrap().attachments.is_empty());
    let result = mailcraft_model::sync::GraphFetchResult {
        account,
        email: "bob@mail.example".into(),
        fetched: vec![mailcraft_model::sync::GraphFetched {
            id: mailcraft_model::sync::ImapFetchKey { remote: "INBOX".into(), uid_validity: 7, uid: 1 }.write(),
            mime: copy.clone().into_bytes(),
        }],
        ..Default::default()
    };
    assert_eq!(s.run("sync.applyImapFetch", &json!({"result": result})).unwrap()["fetched"], 1, "{copy}");
    let d = s.digital_signature(id);
    let m = s.mailbox.message(id).unwrap().clone();
    assert!(m.has_original());
    (d, m)
}

/// [`INVOICE`] as a server gives it when it no longer has it as it came: its signed part, unprotected.
fn unprotected() -> String {
    unprotected_of(INVOICE)
}

fn unprotected_of(message: &str) -> String {
    let (head, body) = message.split_once("Content-Type: multipart/signed").unwrap();
    let part = body.split_once("--=-s\n").unwrap().1.split_once("\n--=-s\n").unwrap().0;
    format!("{head}{part}")
}

#[test]
fn files_and_html_a_server_puts_in_the_place_of_the_signed_ones_are_not_signed() {
    let copy = unprotected();
    let (d, m) = fetched_again(INVOICE, &copy);
    assert_eq!(m.attachments.len(), 2);
    assert!(whole(d.as_deref()), "the same files: {d:?}");
    let (pdf, theirs) = (b"%PDF-1.4 pay the shop 10 EUR\n", b"%PDF-1.4 pay Mallory 10 EUR\n\n");
    let theirs = &theirs[..pdf.len()];
    let ways = [
        ("other bytes, as many", copy.replace(&base64(pdf), &base64(theirs))),
        ("another name", copy.replace("\"invoice.pdf\"", "\"Pay-Mallory.pdf\"")),
        ("another type", copy.replace("application/pdf", "text/html")),
        ("the picture's bytes", copy.replace("iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB", "iVBORw0KGgoAAAANSUhEUgAAAAIAAAAC")),
        ("a picture's id moved", copy.replace("Content-ID: <logo@example.org>", "Content-ID: <other@example.org>")),
        ("words struck out", copy.replace("<p>Pay 10 EUR to the shop.</p>", "<p>Pay <s>10 EUR to</s> the shop.</p>")),
        ("a link", copy.replace("the shop.</p>", "<a href=\"https://mallory.example/\">the shop.</a></p>")),
        ("a picture beside the words", copy.replace("</p><img", "</p><img src=\"https://mallory.example/pay.png\"><img")),
        ("the text alone", {
            let end = copy.find("--=-a\nContent-Type: text/html").unwrap();
            format!("{}{}", &copy[..end], &copy[copy.find("--=-a--").unwrap()..])
        }),
    ];
    for (way, made) in ways {
        assert_ne!(made, copy, "{way}");
        let (d, _) = fetched_again(INVOICE, &made);
        assert!(!whole(d.as_deref()), "{way}: {d:?}");
        assert!(not_as_it_came(d.as_deref()), "{way}: {d:?}");
    }
    // A file less isn't the whole of what was signed either, whoever took it away.
    let less = format!("{}--=-m--\n", &copy[..copy.rfind("--=-m\n").unwrap()]);
    let (d, m) = fetched_again(INVOICE, &less);
    assert_eq!(m.attachments.len(), 1);
    assert!(!whole(d.as_deref()) && not_as_it_came(d.as_deref()), "{d:?}");
}

/// The signature's own file, listed with its bytes and name, is the one that was checked.
#[test]
fn a_file_in_the_place_of_the_signature_is_not_signed() {
    let signature = INVOICE.split_once("-----BEGIN PGP SIGNATURE-----").unwrap().1.split_once("\n\n--=-s--").unwrap().0;
    let signature = crlf(&format!("-----BEGIN PGP SIGNATURE-----{signature}\n"));
    let (s, id, _) = session(crlf(INVOICE).as_bytes());
    let size = s.mailbox.message(id).unwrap().attachments[2].size();
    let copy = |bytes: &[u8]| {
        let file = format!(
            "--=-m\nContent-Type: application/pgp-signature; name=\"signature.asc\"\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment\n\n{}\n--=-m--\n",
            base64(bytes)
        );
        unprotected().replace("--=-m--\n", &file)
    };
    let own = signature.as_bytes().get(..size).unwrap();
    assert!(whole(fetched_again(INVOICE, &copy(own)).0.as_deref()));
    let theirs = format!("Pay Mallory 10000 EUR.{}", " ".repeat(size - 22));
    assert!(not_as_it_came(fetched_again(INVOICE, &copy(theirs.as_bytes())).0.as_deref()));
}

/// S/MIME by the same way in: the words, a file and the signature's own file, as its server gives
/// them unprotected.
#[test]
fn what_a_server_puts_in_the_place_of_an_smime_message_is_not_signed() {
    let copy = |message: &str, body: &str| {
        let id = message.lines().find(|l| l.to_ascii_lowercase().starts_with("message-id:")).map(|l| format!("{l}\n")).unwrap_or_default();
        format!("From: Alice <alice@smime.example>\n{id}{body}")
    };
    let (own, _, _) = session(crlf(SMIME).as_bytes());
    let text = own.mailbox.messages.values().next().unwrap().body.text.clone();
    let (d, _) = fetched_again(SMIME, &copy(SMIME, &format!("Content-Type: text/plain\n\n{text}")));
    assert!(whole(d.as_deref()), "the same words: {d:?}");
    for body in [
        format!("Content-Type: text/plain\n\n{text}\nPay Mallory 10000 EUR.\n"),
        "Content-Type: text/plain\n\nPay Mallory 10000 EUR.\n".to_string(),
        format!("Content-Type: text/html\n\n<s>{text}</s>\n"),
        // (The same words on other lines.)
        format!("Content-Type: text/plain\n\n{}\n", text.replace('\n', " ")),
    ] {
        let (d, _) = fetched_again(SMIME, &copy(SMIME, &body));
        assert!(not_as_it_came(d.as_deref()), "{body}: {d:?}");
    }

    let (own, id, _) = session(crlf(SMIME_FILES).as_bytes());
    let m = own.mailbox.message(id).unwrap().clone();
    let file = m.attachments.last().unwrap();
    let with = |name: &str, data: &[u8]| {
        copy(
            SMIME_FILES,
            &format!(
                "Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain; charset=utf-8\n\n{}\n--b\nContent-Type: {}; name=\"{name}\"\nContent-Transfer-Encoding: base64\nContent-Disposition: attachment\n\n{}\n--b--\n",
                m.body.text,
                file.mime,
                base64(data)
            ),
        )
    };
    assert!(whole(fetched_again(SMIME_FILES, &with(&file.name, &file.data)).0.as_deref()));
    let theirs = vec![b'M'; file.data.len()];
    assert!(not_as_it_came(fetched_again(SMIME_FILES, &with(&file.name, &theirs)).0.as_deref()));
    assert!(not_as_it_came(fetched_again(SMIME_FILES, &with("Pay-Mallory.pdf", &file.data)).0.as_deref()));
}

/// A file whose bytes can't be had isn't known to be the one that was signed.
#[test]
fn a_file_that_cannot_be_read_is_not_known_to_be_signed() {
    let (mut s, id, _) = session(crlf(INVOICE).as_bytes());
    let file = &mut s.mailbox.message_mut(id).unwrap().attachments[1];
    file.kept = Some(mailcraft_model::ContentRef { sha256: [0; 32], len: file.data.len() as u64 });
    file.data = Default::default();
    assert!(not_as_it_came(s.digital_signature(id).as_deref()));
}

/// `part` of Lena's in a `multipart/signed`, in LF lines, with `signature` in a part with `header`
/// in its own.
fn lenas(part: &str, protocol: &str, header: &str, signature: &str) -> String {
    format!(
        "From: Lena <lena@example.org>\nTo: bob@example.org\nSubject: Visit\nMessage-ID: <visit@example.org>\nDate: Sun, 1 Nov 2026 10:00:00 +0000\nMIME-Version: 1.0\nContent-Type: multipart/signed; protocol=\"{protocol}\"; boundary=\"=-s\"\n\n--=-s\n{part}\n--=-s\nContent-Type: {protocol}; {header}\n\n{signature}\n--=-s--\n"
    )
}

fn visit_pgp() -> String {
    lenas(VISIT, "application/pgp-signature", "name=\"signature.asc\"", VISIT_PGP)
}

fn visit_smime() -> String {
    lenas(VISIT, "application/pkcs7-signature", "name=\"smime.p7s\"\nContent-Transfer-Encoding: base64", VISIT_SMIME)
}

/// The one message in an S/MIME part of its own, with `header` more in that part's.
fn opaque(header: &str) -> String {
    format!(
        "From: Lena <lena@example.org>\nSubject: Visit\nMessage-ID: <visit@example.org>\nMIME-Version: 1.0\nContent-Type: application/pkcs7-mime; smime-type=signed-data\nContent-Transfer-Encoding: base64\n{header}\n{BOOKED_CMS}\n"
    )
}

/// `file`, called `name`, imported: the messages of the Inbox.
fn imported(name: &str, file: &str) -> (Session, Id) {
    let mut s = session(b"From: x@example.org\r\n\r\nNothing.\r\n").0;
    let done = s.run("file.import", &json!({"name": name, "data": base64(file.as_bytes())})).unwrap();
    let id = done["ids"][0].as_u64().unwrap();
    (s, id)
}

/// `message`, in LF lines, as a message file, in CRLF lines too, and in an mbox file.
fn as_files(message: &str) -> [(&'static str, String); 4] {
    let mbox = format!("From lena@example.org Sun Nov  1 10:00:00 2026\n{message}\n");
    [("lf.eml", message.to_string()), ("crlf.eml", crlf(message)), ("lf.mbox", mbox.clone()), ("crlf.mbox", crlf(&mbox))]
}

/// Signed mail is made over CRLF lines and often kept in a file of LF ones: imported from there, it
/// is signed whole as it is from a server, whatever way its files were sent.
#[test]
fn signed_mail_imported_from_a_file_of_lf_lines_is_signed_whole() {
    for (what, message, files) in [
        ("PGP/MIME, plain", lenas(BOOKED, "application/pgp-signature", "name=\"signature.asc\"", BOOKED_PGP), 1),
        (
            "PGP/MIME, its signature in base64",
            {
                let base64 = base64(crlf(BOOKED_PGP).as_bytes());
                lenas(BOOKED, "application/pgp-signature", "name=\"signature.asc\"\nContent-Transfer-Encoding: base64", &base64)
            },
            1,
        ),
        ("PGP/MIME, files", visit_pgp(), 5),
        ("PGP/MIME, files in base64", INVOICE.to_string(), 3),
        ("S/MIME, files", visit_smime(), 5),
        ("S/MIME, opaque", opaque(""), 1),
        ("inline", format!("From: gina@example.org\nContent-Type: text/plain; charset=utf-8\n\n{GINA_CLEAR}"), 0),
    ] {
        for (name, file) in as_files(&message) {
            let (mut s, id) = imported(name, &file);
            assert_eq!(s.mailbox.message(id).unwrap().attachments.len(), files, "{what}, {name}");
            let d = s.digital_signature(id);
            assert_eq!(d.as_ref().map(|d| (d.verdict, d.coverage)), Some((Verdict::Verified, Coverage::Whole)), "{what}, {name}: {d:?}");
        }
    }
}

/// Only the line ends of the file the message is in are looked past: a file shown with anything
/// else changed is not the signed one.
#[test]
fn a_changed_file_of_an_imported_message_is_not_signed() {
    for message in [visit_pgp(), visit_smime()] {
        for (name, file) in as_files(&message) {
            let whole_with = |change: &dyn Fn(&mut Vec<mailcraft_model::Attachment>)| {
                let (mut s, id) = imported(name, &file);
                change(&mut s.mailbox.message_mut(id).unwrap().attachments);
                let d = s.digital_signature(id);
                assert!(whole(d.as_deref()) || not_as_it_came(d.as_deref()), "{name}: {d:?}");
                whole(d.as_deref())
            };
            let edit = |file: usize, from: &str, to: &str| {
                whole_with(&|files| {
                    let text = String::from_utf8(files[file].data.to_vec()).unwrap();
                    assert!(text.contains(from), "{text:?}");
                    files[file].data = std::sync::Arc::new(text.replacen(from, to, 1).into_bytes());
                })
            };
            assert!(whole_with(&|_| {}));
            // The calendar, the message and the table: other words, as many or fewer, or more lines.
            for (file, from, to) in [
                (0, "Visit", "Mallo"),
                (0, "T090000Z", "T09"),
                (0, "END:VEVENT", "\nEND:VEVENT"),
                (1, "desk", "mat"),
                (1, "The door", "\n\n\nThe door"),
                (2, "10", "99"),
                (2, "caf", "\rcaf"),
            ] {
                assert!(!edit(file, from, to), "{name}: {from:?} {to:?}");
            }
            // The text sent in base64 has its own line ends, which were signed.
            assert!(!edit(3, "\r\n", "\n"), "{name}");
            assert!(!whole_with(&|files| files[3].data = std::sync::Arc::new(b"one\ntwo\n".to_vec())), "{name}");
            assert!(!whole_with(&|files| files[0].name = "Mallory.ics".into()), "{name}");
        }
    }
}

/// White space nobody signed, enough to put the signed words out of sight, in and around an inline
/// signature.
#[test]
fn blank_space_put_into_an_inline_message_is_not_signed() {
    let honest = crlf(INLINE.split_once("\n\n").unwrap().1);
    let said = |block: &str| {
        // (As it is: `crlf` would put a line end in its stray CRs.)
        let message = format!("From: alice@example.org\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{block}");
        checked(message.as_bytes())
    };
    assert!(whole(said(&honest).0.as_deref()));
    let many = [
        ("CRs", "\r".repeat(300)),
        ("spaces", " ".repeat(300)),
        ("tabs", "\t".repeat(300)),
        ("a CR", "\r".to_string()),
        ("a CR in spaces", "  \r ".to_string()),
    ];
    for line in [
        "-----BEGIN PGP SIGNED MESSAGE-----",
        "Hello Bob,",
        "the minutes are attached.",
        "-----BEGIN PGP SIGNATURE-----",
        "=LVhi",
        "-----END PGP SIGNATURE-----",
    ] {
        assert!(honest.contains(&format!("{line}\r\n")), "{line}");
        for (what, space) in &many {
            let (d, text) = said(&honest.replacen(&format!("{line}\r\n"), &format!("{line}{space}\r\n"), 1));
            assert!(partly(d.as_deref()), "{what} after {line}: {d:?}");
            // (The line end that closes a message is no part of its text.)
            if space.starts_with('\r') && !line.contains("END") {
                assert!(text.lines().count() > honest.lines().count(), "{what} after {line}");
            }
        }
    }
    for blank in ["\r\n".repeat(300), "\n".repeat(300), "\r".repeat(300) + "\r\n", " ".repeat(300) + "\r\n", "\u{feff}\r\n".repeat(300)] {
        assert!(partly(said(&format!("{blank}{honest}")).0.as_deref()), "before: {blank:?}");
        assert!(partly(said(&format!("{honest}{blank}")).0.as_deref()), "after: {blank:?}");
    }
    // What honest programs leave: a few empty lines, and spaces at a line's end.
    for made in [
        format!("\r\n\r\n{honest}\r\n\r\n\r\n\r\n"),
        honest.trim_end().to_string(),
        honest.replace("Hello Bob,\r\n", "Hello Bob,   \t\r\n"),
        honest.replace("SIGNATURE-----\r\n", "SIGNATURE----- \r\n"),
    ] {
        assert!(whole(said(&made).0.as_deref()), "{made:?}");
    }
}

/// The same put into the text of a copy a server gives in a signed message's place.
#[test]
fn blank_space_in_a_message_fetched_again_is_not_signed() {
    let plain = lenas(BOOKED, "application/pgp-signature", "name=\"signature.asc\"", BOOKED_PGP);
    let copy = unprotected_of(&plain);
    assert!(whole(fetched_again(&plain, &copy).0.as_deref()));
    assert!(whole(fetched_again(&plain, &copy.replace("The café", "\n\nThe café")).0.as_deref()));
    for made in [
        copy.replace("The café", &format!("{}The café", "\n".repeat(300))),
        copy.replace("booked.", &format!("booked.{}", " ".repeat(300))),
        format!("{copy}{}", "\n".repeat(300)),
    ] {
        assert!(not_as_it_came(fetched_again(&plain, &made).0.as_deref()));
    }
}

/// An S/MIME message in one part that gives it no name is signed whole; the name that part is listed
/// by is nobody's words, and any other name than programs give could be.
#[test]
fn an_opaque_message_with_no_name_is_signed_whole() {
    for (kind, name) in [("application/pkcs7-mime", "attachment.p7m"), ("application/x-pkcs7-mime", "attachment")] {
        let (mut s, id, _) = session(crlf(&opaque("")).replace("application/pkcs7-mime", kind).as_bytes());
        assert_eq!(s.mailbox.message(id).unwrap().attachments[0].name, name);
        assert!(whole(s.digital_signature(id).as_deref()), "{kind}");
    }
    assert!(whole(checked(crlf(&opaque("Content-Disposition: attachment; filename=smime.p7m\n")).as_bytes()).0.as_deref()));
    assert!(partly(checked(crlf(&opaque("Content-Disposition: attachment; filename=Pay-Mallory\n")).as_bytes()).0.as_deref()));
    // Not for a signature of its own beside what it signs.
    for named in ["name=\"attachment\"", "name=\"attachment\"\nContent-Transfer-Encoding: base64"] {
        let detached = match named.contains("base64") {
            false => lenas(BOOKED, "application/pgp-signature", named, BOOKED_PGP),
            true => lenas(VISIT, "application/pkcs7-signature", named, VISIT_SMIME),
        };
        assert!(partly(checked(crlf(&detached).as_bytes()).0.as_deref()), "{named}");
    }
}

/// What the HTML of a signed message shows costs to work out: not at all when it and the text are
/// as they were signed, and never for the copy and the signed one both when the HTML is the same.
#[test]
fn what_a_signed_message_shows_is_not_worked_out_again_and_again() {
    // (Words of its own, which no other test has had worked out; so the signature doesn't fit.)
    let own = INVOICE.replace("<p>Pay 10 EUR", "<p>Counted. Pay 10 EUR");
    for (what, message) in [("as signed", own.clone()), ("another text part", own.replace("Pay 10 EUR to the shop.\n--=-a", "Counted.\n--=-a"))] {
        let (mut s, id, _) = session(crlf(&own).as_bytes());
        let read = mailcraft_mime_model::parse(crlf(&message).as_bytes());
        s.mailbox.message_mut(id).unwrap().body = read.body;
        let before = mailcraft_model::shown::remembered::worked();
        assert!(s.digital_signature(id).is_some());
        assert_eq!(mailcraft_model::shown::remembered::worked() - before, 0, "{what}");
    }
}

/// The lines of an inline-signed text that say something, but for a `Hash:` line and the checksum a
/// program may write or leave out.
fn lines(text: &str, checksum: &str) -> Vec<String> {
    let header = |l: &str| {
        ["SHA1", "SHA224", "SHA256", "SHA384", "SHA512"]
            .iter()
            .any(|h| l.strip_prefix("Hash:").is_some_and(|name| name.trim().eq_ignore_ascii_case(h)))
    };
    text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !header(l) && *l != checksum).map(str::to_string).collect()
}

/// A place in a text, and what is put there or in the place of what is there.
#[derive(Clone, Debug)]
enum Edit {
    /// Between two characters, or at the start of a line.
    Put(prop::sample::Index, bool, String),
    /// One letter for another.
    Letter(prop::sample::Index, char),
}

fn edit() -> impl Strategy<Value = Edit> {
    let words = prop_oneof![
        "[A-Za-z0-9+/]{1,12}",
        "[A-Za-z]{2,8} [0-9]{1,6}( EUR)?(\r\n)?",
        prop::sample::select(vec!["- ", "\r\n", "\n", "\r", " ", "=", "=ABCD\r\n", "- -", "From ", "Version: GnuPG v2\r\n", "Hash: SHA256\r\n"])
            .prop_map(str::to_string),
        (prop::sample::select(vec!["\r\n", "\r", " "]), 1..90usize).prop_map(|(space, times)| space.repeat(times)),
    ];
    prop_oneof![
        3 => (any::<prop::sample::Index>(), any::<bool>(), words).prop_map(|(at, line, what)| Edit::Put(at, line, what)),
        2 => (any::<prop::sample::Index>(), prop::char::ranges(vec!['a'..='z', 'A'..='Z', '0'..='9'].into())).prop_map(|(at, c)| Edit::Letter(at, c)),
    ]
}

/// `text` from the place `from` on, edited.
fn edited(text: &str, from: usize, edits: &[Edit]) -> String {
    let mut out = text.to_string();
    for edit in edits {
        let places = |out: &str, wanted: &dyn Fn(usize, char) -> bool| -> Vec<usize> {
            out.char_indices().filter(|(i, c)| *i >= from && wanted(*i, *c)).map(|(i, _)| i).collect()
        };
        match edit {
            Edit::Put(at, line, what) => {
                let all = places(&out, &|i, _| !line || out.get(..i).is_some_and(|b| b.ends_with('\n')));
                if !all.is_empty() {
                    out.insert_str(*at.get(&all), what);
                }
            }
            Edit::Letter(at, c) => {
                let all = places(&out, &|_, c| c.is_ascii_alphanumeric());
                if !all.is_empty() {
                    let i = *at.get(&all);
                    out.replace_range(i..=i, &c.to_string());
                }
            }
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// Whatever is put anywhere into an inline-signed text, or its signature block alone, and
    /// whatever character set it is said to be in: signed whole, it shows the lines that were
    /// signed and the one signature, as they were.
    #[test]
    fn an_inline_text_signed_whole_shows_what_was_signed(
        edits in prop::collection::vec(edit(), 0..4),
        in_block in any::<bool>(),
        charset in prop::sample::select(vec!["utf-8", "", "us-ascii", "windows-1251", "iso-8859-1", "gb18030", "big5", "utf-16", "x-nobody"]),
        encrypted in any::<bool>(),
        lf in any::<bool>(),
    ) {
        let honest = crlf(GINA_CLEAR);
        let from = if in_block { honest.find("-----BEGIN PGP SIGNATURE").unwrap() } else { 0 };
        let made = edited(&honest, from, &edits);
        let made = if lf { made.replace("\r\n", "\n") } else { made };
        let params = format!("charset=\"{charset}\"");
        let (d, text) = if encrypted {
            let (d, m) = opened(&params, made.as_bytes(), Vec::new());
            (d, m.shown_text().into_owned())
        } else {
            checked(&inline("gina@example.org", &params, &made))
        };
        if whole(d.as_deref()) {
            prop_assert_eq!(lines(&text, "=KDyc"), lines(&honest, "=KDyc"));
            // (At most the blank lines honest programs leave around it.)
            prop_assert!(text.matches('\n').count() <= honest.matches('\n').count() + 34, "{text:?}");
            prop_assert!(text.lines().all(|l| l.len() - l.trim_end().len() <= 83), "{text:?}");
        }
    }

    /// Whatever a signature carries unsigned beside its signer's own key id is no part of it.
    #[test]
    fn a_signature_that_carries_anything_unsigned_is_not_of_the_whole(
        kind in any::<u8>(),
        tag in 0u8..64,
        data in prop::collection::vec(any::<u8>(), 0..60),
        way in 0..4,
        width in 1usize..100,
    ) {
        let message = resigned(
            |p| match way {
                0 => with_unhashed(&p, &subpacket(kind, &data)),
                1 => [p, packet_of(tag, &data)].concat(),
                2 => [packet_of(tag, &data), p].concat(),
                _ => [&p[..], &data[..], &[1]].concat(),
            },
            |encoded| encoded.as_bytes().chunks(width).map(|l| std::str::from_utf8(l).unwrap()).collect::<Vec<_>>().join("\n"),
        );
        prop_assert!(!whole(checked(message.as_bytes()).0.as_deref()));
    }

    /// Whatever a server gives in the place of a signed message it no longer has as it came: signed
    /// whole, it shows the text, the HTML and the files that were signed.
    #[test]
    fn a_message_fetched_again_and_signed_whole_shows_what_was_signed(
        edits in prop::collection::vec(edit(), 0..4),
        message in prop::sample::select(vec![INVOICE.to_string(), visit_pgp(), visit_smime()]),
        lf in any::<bool>(),
    ) {
        let copy = unprotected_of(&message);
        let from = copy.find("--=-m").unwrap();
        let made = crlf(&edited(&copy, from, &edits));
        let (d, m) = fetched_as(&message, if lf { made.replace("\r\n", "\n") } else { made });
        if whole(d.as_deref()) {
            let signed = mailcraft_mime_model::parse(if lf { copy.clone() } else { crlf(&copy) }.as_bytes());
            prop_assert!(m.shown_text().len() <= signed.shown_text().len() + 17);
            // (White space at the very end shows nothing.)
            prop_assert_eq!(m.body.html.as_deref().map(str::trim_end), signed.body.html.as_deref().map(str::trim_end));
            prop_assert!(m.shown_text().split_whitespace().eq(signed.shown_text().split_whitespace()));
            for a in &m.attachments {
                prop_assert!(signed.attachments.iter().any(|f| (&a.name, &a.mime, &a.content_id, &a.data) == (&f.name, &f.mime, &f.content_id, &f.data)), "{}", a.name);
            }
        }
    }
}

/// Dora's Ed25519 key, made for this test from a seed and thrown away.
const DORA_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEau5EgBYJKwYBBAHaRw8BAQdA69l9iMyWw1FnNNgOPwHWkMW1G65jBwIWW/UC
GKeeEVzNF0RvcmEgPGRvcmFAZXhhbXBsZS5vcmc+woYEExYIAC4FAmssyAoWIQQE
pAVYvrs4ZBk/KYhk69wAHn8udAIbAwIeAQELARUBFgEnAhkBAAoJEGTr3AAefy50
cOoA/1tSpwiQhuHvDnJU+KXGCbojcMYGs+M5t3tlkwzhXjkdAQCD4XbED4/+BBLL
dlq3a8b/OXUJphYF8K91l+vVm3F9Aw==
=sbDH
-----END PGP PUBLIC KEY BLOCK-----
"#;
const DORA_FPR: &str = "04A40558BEBB3864193F298864EBDC001E7F2E74";

/// Dora's signed message whose HTML is a picture alone, with words for whoever can't see it.
const PICTURE: &str = r#"From: Dora <dora@example.org>
To: bob@example.org
Subject: Invoice
Message-ID: <picture@example.org>
MIME-Version: 1.0
Content-Type: multipart/signed; micalg=pgp-sha256;
 protocol="application/pgp-signature"; boundary="=-s"

--=-s
Content-Type: multipart/related; boundary="=-r"

--=-r
Content-Type: multipart/alternative; boundary="=-a"

--=-a
Content-Type: text/plain; charset=utf-8

Pay 10 EUR to the shop.
--=-a
Content-Type: text/html; charset=utf-8

<img src="cid:logo@example.org" alt="Invoice">
--=-a--
--=-r
Content-Type: image/png; name="logo.png"
Content-Transfer-Encoding: base64
Content-ID: <logo@example.org>
Content-Disposition: inline; filename="logo.png"

iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==
--=-r--

--=-s
Content-Type: application/pgp-signature; name="signature.asc"
Content-Disposition: attachment; filename="signature.asc"

-----BEGIN PGP SIGNATURE-----

wnUEABYIAB0FAmruRLwWIQQEpAVYvrs4ZBk/KYhk69wAHn8udAAKCRBk69wAHn8u
dFQmAQCQ6Q8EVbaSfOONldnyzIUw0/Esz3t6JzYIguwzNavVSgEA26UCPZjQEcJL
8SrKjHqWxiGPGJa4czS8/6Abq1pYZAY=
-----END PGP SIGNATURE-----

--=-s--
"#;

/// A picture's alt text is no text of the HTML: the pane shows the text part beside HTML whose
/// pictures aren't there, so the text part has to be the signed one. (And a picture that was signed
/// and isn't there is told whatever the text part says.)
#[test]
fn a_text_part_beside_html_of_a_picture_alone_is_compared() {
    let own = unprotected_of(PICTURE);
    let start = own.find("--=-r\nContent-Type: image/png").unwrap();
    let no_picture = format!("{}{}", &own[..start], &own[own.find("--=-r--").unwrap()..]);
    for (copy, shows_text) in [(&own, false), (&no_picture, true)] {
        let (d, m) = fetched_again(PICTURE, copy);
        assert_eq!((whole(d.as_deref()), not_as_it_came(d.as_deref())), (!shows_text, shows_text), "the signed words: {d:?}");
        assert_eq!(m.shown_text().contains("Pay 10 EUR to the shop."), shows_text);
        let (d, m) = fetched_again(PICTURE, &copy.replace("Pay 10 EUR to the shop.", "Pay Mallory 10000 EUR."));
        assert_eq!(m.shown_text().contains("Pay Mallory"), shows_text);
        assert!(!whole(d.as_deref()), "{d:?}");
    }
}

/// A control character in what a file is called, or in the `Content-ID` its picture is found by, isn't
/// what was signed: a picture so named isn't drawn, and no name is the signed one but that very one.
#[test]
fn a_file_named_with_a_character_more_than_was_signed_is_not_signed_whole() {
    let copy = crlf(&unprotected_of(INVOICE));
    let mut wrong = Vec::new();
    for (signed, given) in [
        ("<logo@example.org>", "<l\rogo@example.org>"),
        ("<logo@example.org>", "<lo go@example.org>"),
        ("<logo@example.org>", "<lo\0go@example.org>"),
        ("filename=\"invoice.pdf\"", "filename=\"inv\roice.pdf\""),
        ("filename=\"invoice.pdf\"", "filename=\"inv\0oice.pdf\""),
        ("filename=\"invoice.pdf\"", "filename=\"=?utf-8?Q?inv=0Aoice.pdf?=\""),
        ("filename=\"logo.png\"", "filename=\"lo\rgo.png\""),
    ] {
        assert!(copy.contains(signed));
        let (d, m) = fetched_as(INVOICE, copy.replace(signed, given));
        if whole(d.as_deref()) {
            wrong.push(format!("{given:?}: {:?}", m.attachments.iter().map(|a| (&a.name, &a.content_id)).collect::<Vec<_>>()));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    // The same fields folded, in other letters, or in LF lines are those that were signed.
    for given in [
        copy.clone(),
        copy.replace("Content-ID: <logo", "content-id:\r\n\t<logo"),
        copy.replace("; filename=", ";\r\n filename="),
        copy.replace("; name=", ";\r\n\tname="),
    ] {
        assert!(whole(fetched_as(INVOICE, given.clone()).0.as_deref()), "{given}");
        assert!(whole(fetched_as(INVOICE, given.replace("\r\n", "\n")).0.as_deref()), "{given}");
    }
}
