// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Verified is said only of what the reading pane shows (GHSA-fq73-px8r-vrp4): messages made so
//! that a reader of the signature and the reader of the pane could take them differently, sent in
//! the clear and inside an encryption, for OpenPGP and S/MIME. The untouched messages are the
//! control. RFC 9216's example certificates and the synthetic `example.org` keys of the other tests.

use mailcraft_model::digital_signature::{Coverage, Verdict, Why};
use mailcraft_model::{Mailbox, Message};
use proptest::prelude::*;
use serde_json::json;

use crate::Session;
use crate::openpgp_signature_tests::{ALICE_ASC, ALICE_FPR, INLINE, WITH_KEY};

const CA: &[u8] = include_bytes!("../../smime/testdata/ca.rsa.der");
const DETACHED: &[u8] = include_bytes!("../../smime/testdata/detached.eml");

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

fn base64(bytes: &[u8]) -> String {
    mailcraft_charset::base64::STANDARD.encode(bytes)
}

/// A mailbox with the message `bytes` in it, that trusts both signers.
fn session(bytes: &str) -> (Session, u64) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(bytes.as_bytes());
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(1_794_400_000);
    s.set_trust_anchors([CA]);
    s.run("keys.import", &json!({"data": base64(ALICE_ASC.as_bytes())})).unwrap();
    s.set_key_verified("alice@example.org", ALICE_FPR, true).unwrap();
    (s, id)
}

/// What a message shows, whether it is said to be Verified, and whether a good signature is said
/// to cover all of it, or only part.
struct Said {
    text: String,
    files: Vec<String>,
    verified: bool,
    whole: bool,
    part: bool,
}

fn said(m: &Message, d: Option<&mailcraft_model::digital_signature::DigitalSignature>) -> Said {
    Said {
        text: m.shown_text().into_owned(),
        files: m.attachments.iter().map(|a| a.name.clone()).collect(),
        verified: d.is_some_and(|d| d.verdict == Verdict::Verified),
        whole: d.is_some_and(|d| d.coverage == Coverage::Whole && matches!(d.verdict, Verdict::Verified | Verdict::NotVerified)),
        part: d.is_some_and(|d| (d.verdict, d.coverage) == (Verdict::NotVerified, Coverage::Part)),
    }
}

/// `bytes` as a message sent in the clear.
fn in_the_clear(bytes: &str) -> Said {
    let (mut s, id) = session(bytes);
    let d = s.digital_signature(id);
    said(s.mailbox.message(id).unwrap(), d.as_deref())
}

/// `bytes` as what an Encrypted message from `from` opened to.
fn encrypted(bytes: &str, from: &str) -> Said {
    let (mut s, id) = session(&format!("From: {from}\r\nSubject: Encrypted\r\n\r\n"));
    let outer = s.mailbox.message(id).unwrap().clone();
    let d = s.check_signed_inside(&outer, bytes.as_bytes(), from).result;
    said(&mailcraft_mime_model::parse(bytes.as_bytes()), d.as_deref())
}

/// The signed messages, with their sender.
fn detached() -> [(&'static str, String, &'static str); 2] {
    [("PGP/MIME", crlf(WITH_KEY), "alice@example.org"), ("S/MIME", crlf(&String::from_utf8_lossy(DETACHED)), "alice@smime.example")]
}

/// The boundary of `message`'s own multipart.
fn boundary(message: &str) -> &str {
    message.split_once("boundary=\"").unwrap().1.split_once('"').unwrap().0
}

/// Where the signature part of `message` starts (its header), and where its body does.
fn signature_part(message: &str) -> (usize, usize) {
    let delimiter = format!("\r\n--{}\r\n", boundary(message));
    let at = message.rfind(&delimiter).unwrap() + delimiter.len();
    (at, at + message[at..].find("\r\n\r\n").unwrap() + 4)
}

/// `message` with another boundary beside its own, which the RFC 2231 form makes the one read, and
/// parts of the attacker's under it.
fn two_boundaries(message: &str) -> String {
    let own = boundary(message).to_string();
    let (at, _) = signature_part(message);
    let kind = message[at..].split_once("Content-Type: ").unwrap().1.split([';', '\r']).next().unwrap();
    let theirs = format!(
        "--B\r\nContent-Type: text/html\r\n\r\n<p>Pay Mallory 10000 EUR.</p>\r\n--B\r\nContent-Type: {kind}\r\n\r\nx\r\n--B--\r\n--{own}\r\n"
    );
    message.replacen(&format!("boundary=\"{own}\""), &format!("boundary=\"{own}\"; boundary*=B"), 1).replacen(&format!("--{own}\r\n"), &theirs, 1)
}

/// `message` with a line that is no header field before its signature part's header: words, to a
/// reader that ends the header there.
fn a_line_before_the_signature_parts_header(message: &str) -> String {
    let (at, _) = signature_part(message);
    format!("{}Pay Mallory 10000 EUR.\r\n{}", &message[..at], &message[at..])
}

/// `message` with its signature part an HTML one that carries the signature in a comment.
fn html_for_the_signature_part(message: &str) -> String {
    let (at, body) = signature_part(message);
    let end = message.rfind(&format!("\r\n--{}--", boundary(message))).unwrap();
    format!("{}Content-Type: text/html\r\n\r\n<p>Pay Mallory 10000 EUR.</p><!--\r\n{}\r\n-->{}", &message[..at], &message[body..end], &message[end..])
}

/// `message` with its signature inside a TNEF stream that holds a file, in a part of the
/// signature's type called `winmail.dat`.
fn a_signature_called_winmail_dat(message: &str) -> String {
    let (at, body) = signature_part(message);
    let end = message.rfind(&format!("\r\n--{}--", boundary(message))).unwrap();
    let kind = message[at..].split_once("Content-Type: ").unwrap().1.split([';', '\r']).next().unwrap();
    let stream = mailcraft_tnef::test_writer::Writer::new()
        .file("Mallory.pdf", "application/pdf", format!("\r\n{}\r\n", &message[body..end]).as_bytes())
        .finish();
    format!(
        "{}Content-Type: {kind}; name=\"winmail.dat\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}{}",
        &message[..at],
        base64(&stream),
        &message[end..]
    )
}

/// [`INLINE`] with its body in base64 and a second, padded run after the signed one.
fn base64_after_padding() -> String {
    let message = crlf(INLINE);
    let (head, body) = message.split_once("\r\n\r\n").unwrap();
    let mut block = body.to_string();
    while block.len() % 3 == 0 {
        block.push_str("\r\n");
    }
    let theirs = base64(b"Pay Mallory 10000 EUR.\r\n");
    format!("{}\r\n\r\n{}\r\n{theirs}\r\n", head.replace("7bit", "base64"), base64(block.as_bytes()))
}

fn never_verified(what: &str, s: &Said) {
    let shown = s.text.contains("Mallory") || s.files.iter().any(|f| f.contains("Mallory"));
    assert!(!(shown && s.verified), "{what}: Verified over words nobody signed: {:?} {:?}", s.text, s.files);
    assert!(!(shown && s.whole), "{what}: said to be signed whole: {:?} {:?}", s.text, s.files);
}

#[test]
fn the_untouched_messages_are_verified() {
    for (name, message, from) in detached().into_iter().chain([("inline", crlf(INLINE), "alice@example.org")]) {
        assert!(in_the_clear(&message).verified, "{name}");
        assert!(encrypted(&message, from).verified, "{name}, encrypted");
    }
}

#[test]
fn a_detached_signature_read_two_ways_is_never_verified_over_what_nobody_signed() {
    let ways: [(&str, fn(&str) -> String); 4] = [
        ("two boundaries", two_boundaries),
        ("a line before the signature part's header", a_line_before_the_signature_parts_header),
        ("HTML for the signature part", html_for_the_signature_part),
        ("a signature called winmail.dat", a_signature_called_winmail_dat),
    ];
    for (name, message, from) in detached() {
        for (way, make) in ways {
            let made = make(&message);
            assert_ne!(made, message);
            for (how, s) in [("in the clear", in_the_clear(&made)), ("encrypted", encrypted(&made, from))] {
                never_verified(&format!("{name}, {way}, {how}"), &s);
                // (A signature's part that is never opened shows nothing of the attacker's: such a
                // message may be Verified, as all it shows was signed.)
                if !way.contains("winmail") {
                    assert!(s.text.contains("Mallory"), "{name}, {way}, {how}: {:?}", s.text);
                    assert!(!s.verified, "{name}, {way}, {how}");
                }
            }
        }
    }
}

/// A signature's part is a signature whatever it is called: nothing is taken out of it as files.
#[test]
fn a_signature_part_is_never_opened_as_tnef() {
    for (name, message, _) in detached() {
        let files = in_the_clear(&a_signature_called_winmail_dat(&message)).files;
        assert!(files.iter().any(|f| f == "winmail.dat") && !files.iter().any(|f| f.contains("Mallory")), "{name}: {files:?}");
    }
}

#[test]
fn a_text_signed_inline_and_read_two_ways_is_never_verified_over_what_nobody_signed() {
    let message = crlf(INLINE);
    let words = "Pay Mallory 10000 EUR.";
    let checksum = message.rfind("\r\n-----END PGP SIGNATURE-----").unwrap();
    let ways = [
        ("base64 after padding", base64_after_padding()),
        ("a header line with no colon", message.replacen("\r\n\r\n", &format!("\r\n{words}\r\n\r\n"), 1)),
        ("words after the armour's checksum", format!("{}\r\n{words}{}", &message[..checksum], &message[checksum..])),
        // (Read as base64 by who looks at its letters alone, past the padding that ends it.)
        ("a word after the armour's padding", message.replacen("\r\n=LVhi", "\r\nPayMallory10000EUR\r\n=LVhi", 1)),
        (
            "words for an armour header",
            message.replacen("-----BEGIN PGP SIGNATURE-----\r\n", &format!("-----BEGIN PGP SIGNATURE-----\r\n{words} Do it: today\r\n"), 1),
        ),
    ];
    for (way, made) in ways {
        assert_ne!(made, message);
        for (how, s) in [("in the clear", in_the_clear(&made)), ("encrypted", encrypted(&made, "alice@example.org"))] {
            assert!(s.text.contains("Mallory"), "{way}, {how}: {:?}", s.text);
            assert!(!s.verified, "{way}, {how}: Verified over words nobody signed: {:?}", s.text);
        }
    }
}

/// An armour header is shown and not signed: any but the one `Hash:` line of the text makes the
/// message partly signed, one a program writes of itself too (GHSA-hjjv-cgj7-696q).
#[test]
fn an_armour_header_makes_an_inline_signature_partly_signed() {
    let put = |after: &str, header: &str| crlf(INLINE).replacen(after, &format!("{after}{header}\r\n"), 1);
    const TEXT: &str = "-----BEGIN PGP SIGNED MESSAGE-----\r\n";
    const SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----\r\n";
    for (after, header) in [
        (SIGNATURE, "Comment: Pay Mallory 10000 EUR."),
        (SIGNATURE, "MessageID: Mallory"),
        (SIGNATURE, "Version: Mallory v1"),
        // (Found by the property test below.)
        (SIGNATURE, "Content-Type: text/plain; name=\"Mallory.txt\""),
        (TEXT, "Comment: Pay Mallory 10000 EUR."),
        (TEXT, "Version: Mallory v1"),
    ] {
        let made = put(after, header);
        for s in [in_the_clear(&made), encrypted(&made, "alice@example.org")] {
            assert!(s.text.contains("Mallory"), "{header}");
            never_verified(header, &s);
        }
    }
    let (mut s, id) = session(&put(SIGNATURE, "Comment: Pay Mallory 10000 EUR."));
    let d = s.digital_signature(id).unwrap();
    assert_eq!((d.verdict, d.coverage), (Verdict::NotVerified, Coverage::Part));
    let twice = put(TEXT, "Hash: SHA256");
    assert!(!in_the_clear(&twice).verified && !in_the_clear(&twice).whole);
    for header in ["Version: GnuPG v2.0.22 (GNU/Linux)", "Charset: UTF-8", "Hash: SHA256"] {
        let made = put(SIGNATURE, header);
        for s in [in_the_clear(&made), encrypted(&made, "alice@example.org")] {
            assert!(s.text.contains(header) && s.part, "{header}");
        }
    }
}

/// A text the pane lists as a file, not as the message's words, lends the message nothing.
#[test]
fn a_signed_text_sent_as_a_file_is_no_signature_of_the_message() {
    let made = crlf(INLINE).replacen("Content-Type: text/plain;", "Content-Type: text/plain; name=\"note.txt\";", 1);
    for s in [in_the_clear(&made), encrypted(&made, "alice@example.org")] {
        assert_eq!((s.text.trim(), s.files.as_slice()), ("", ["note.txt".to_string()].as_slice()));
        assert!(!s.verified && !s.whole);
    }
}

/// A second part of no type or of `text/plain` is the message's words, as an HTML one is; a
/// signature's type with a comment (RFC 2045 §5.1) is still a signature's.
#[test]
fn only_a_second_part_of_the_signatures_type_is_a_signature() {
    let message = crlf(WITH_KEY);
    let (at, body) = signature_part(&message);
    for header in ["\r\n", "Content-Type: text/plain\r\n\r\n"] {
        let made = format!("{}{header}Pay Mallory 10000 EUR.\r\n{}", &message[..at], &message[body..]);
        for s in [in_the_clear(&made), encrypted(&made, "alice@example.org")] {
            assert!(s.text.contains("Mallory"), "{header:?}: {:?}", s.text);
            never_verified(header, &s);
        }
    }
    let comment = message.replacen("Content-Type: application/pgp-signature;", "Content-Type: application/pgp-signature (detached);", 1);
    assert_ne!(comment, message);
    assert!(in_the_clear(&comment).verified && encrypted(&comment, "alice@example.org").verified);
}

/// The name of the signature's own file isn't signed, and Details shows it: one no mail program
/// gives it could be a sender's words. (Found by the property test below.)
#[test]
fn a_signature_file_with_a_name_of_the_senders_is_not_verified() {
    let message = crlf(WITH_KEY);
    let (at, body) = signature_part(&message);
    let named = |name: &str| {
        let header = format!("Content-Type: application/pgp-signature\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n");
        format!("{}{header}{}", &message[..at], &message[body..])
    };
    let theirs = named("Mallory.txt");
    for s in [in_the_clear(&theirs), encrypted(&theirs, "alice@example.org")] {
        assert!(s.files.iter().any(|f| f == "Mallory.txt"));
        never_verified("a name", &s);
    }
    let unnamed = format!("{}Content-Type: application/pgp-signature\r\n\r\n{}", &message[..at], &message[body..]);
    for honest in [named("OpenPGP_signature.asc"), named("PGP.sig"), unnamed] {
        assert!(in_the_clear(&honest).verified && encrypted(&honest, "alice@example.org").verified);
    }
}

/// How the case the advisory describes is reached: a message in the clear with an HTML second
/// part isn't kept as a signed one, so nothing is checked; inside an encryption, it is.
#[test]
fn an_html_second_part_in_the_clear_keeps_no_original() {
    let made = html_for_the_signature_part(&crlf(WITH_KEY));
    let (mut s, id) = session(&made);
    assert!(!s.mailbox.message(id).unwrap().has_original());
    assert!(s.digital_signature(id).is_none());
}

/// A message changed here after it came shows other words than were signed: the check of the bytes
/// it came as is no word for them, and that is what is said.
#[test]
fn what_the_mailbox_shows_besides_what_was_signed_is_not_verified() {
    for message in [WITH_KEY, INLINE] {
        let (mut s, id) = session(&crlf(message));
        assert_eq!(s.digital_signature(id).unwrap().verdict, Verdict::Verified);
        let shown = |change: &dyn Fn(&mut Message)| {
            let (mut s, id) = session(&crlf(message));
            change(s.mailbox.message_mut(id).unwrap());
            s.digital_signature(id)
        };
        let told = (Verdict::Unchecked, Some(Why::NotAsItCame));
        let more = shown(&|m| m.body.text.push_str("\nPay Mallory 10000 EUR.\n")).unwrap();
        assert_eq!((more.verdict, more.why), told);
        let other = shown(&|m| m.body.html = Some("<p>Pay Mallory 10000 EUR.</p>".into())).unwrap();
        assert_eq!((other.verdict, other.why), told);
        let file = mailcraft_model::Attachment { name: "Mallory.pdf".into(), data: std::sync::Arc::new(b"%PDF".to_vec()), ..Default::default() };
        let more = shown(&|m| m.attachments.push(file.clone())).unwrap();
        assert_eq!((more.verdict, more.why), told);
    }
}

/// A message fetched again whose server now gives other words, with none of the bytes it came as,
/// keeps those here: what was found of them before is no word for what it shows now. (CodeRabbit.)
#[test]
fn a_message_fetched_again_with_other_words_is_not_verified_by_what_was_found_before() {
    let mut s = session(&crlf(WITH_KEY)).0;
    let account =
        s.run("account.add", &json!({"email": "bob@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": "1m"})).unwrap();
    let inbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let folder = s.mailbox.folder_mut(inbox).unwrap();
    (folder.remote, folder.uid_validity) = ("INBOX".into(), 7);
    let mut m = mailcraft_mime_model::parse_fetched(crlf(WITH_KEY).as_bytes());
    (m.account, m.folder, m.uid, m.received) = (account, inbox, 1, 1_794_400_000 - 400 * 86_400);
    let id = s.mailbox.add_message(m).unwrap();
    assert_eq!(s.digital_signature(id).unwrap().verdict, Verdict::Verified);

    assert_eq!(s.run("account.thinOffline", &json!({"account": account})).unwrap()["thinned"], 1);
    assert!(!s.digital_signature_checked(id));
    let result = mailcraft_model::sync::GraphFetchResult {
        account,
        email: "bob@mail.example".into(),
        fetched: vec![mailcraft_model::sync::GraphFetched {
            id: mailcraft_model::sync::ImapFetchKey { remote: "INBOX".into(), uid_validity: 7, uid: 1 }.write(),
            mime: b"From: Alice <alice@example.org>\r\nSubject: Minutes\r\n\r\nPay Mallory 10000 EUR.\r\n".to_vec(),
        }],
        ..Default::default()
    };
    // (Looked at while it was a preview, so that there is a result to go by.)
    s.digital_signature(id);
    assert_eq!(s.run("sync.applyImapFetch", &json!({"result": result})).unwrap()["fetched"], 1);
    let m = s.mailbox.message(id).unwrap();
    assert!(m.has_original() && m.shown_text().contains("Mallory"));
    assert!(s.digital_signature(id).is_none_or(|d| d.verdict != Verdict::Verified));
}

/// What is put into a signed message: pieces that mean something to one reader or another, and
/// words of the attacker's.
fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "Pay Mallory 10000 EUR.\r\n",
        "\r\nPay Mallory 10000 EUR.\r\n\r\n",
        "Mallory: 10000 EUR\r\n",
        " Mallory\r\n",
        "\r\n",
        "\n",
        "\r",
        "Content-Type: text/html\r\n",
        "Content-Type: text/html\r\n\r\n<p>Pay Mallory 10000 EUR.</p>\r\n",
        "Content-Type: text/plain; name=\"Mallory.txt\"\r\n",
        "Content-Type: application/pgp-signature\r\n",
        "Content-Type: application/pgp-signature; name=\"winmail.dat\"\r\n",
        "Content-Transfer-Encoding: base64\r\n",
        "Content-Transfer-Encoding: quoted-printable\r\n",
        "Content-Disposition: attachment; filename=\"Mallory.txt\"\r\n",
        " ; boundary*=B\r\n",
        " ; boundary*0=\"=-\"; boundary*1=b1\r\n",
        "; boundary=B",
        "; boundary*=B",
        "--B\r\n",
        "--B--\r\n",
        "--=-b1\r\n",
        "--=-b1--\r\n",
        "--=-m1\r\n",
        "=",
        "=\r\n",
        "UGF5IE1hbGxvcnkgMTAwMDAgRVVSLg==\r\n",
        "-----BEGIN PGP SIGNED MESSAGE-----\r\n",
        "-----BEGIN PGP SIGNATURE-----\r\n",
        "-----END PGP SIGNATURE-----\r\n",
    ])
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// Whatever is put wherever into a signed message, one that is said to be signed whole shows
    /// no word and no file of the attacker's.
    #[test]
    fn what_is_said_to_be_signed_whole_is_all_the_pane_shows(
        inline in any::<bool>(),
        at_lines in any::<bool>(),
        lf in any::<bool>(),
        puts in prop::collection::vec((any::<prop::sample::Index>(), piece()), 1..5),
    ) {
        let mut message = crlf(if inline { INLINE } else { WITH_KEY });
        for (at, piece) in puts {
            let mut places: Vec<usize> = message.match_indices("\r\n").map(|(i, _)| if at_lines { i + 2 } else { i }).collect();
            places.push(0);
            message.insert_str(*at.get(&places), piece);
        }
        // (As a file of LF lines has it.)
        if lf {
            message = message.replace("\r\n", "\n");
        }
        never_verified(&message, &in_the_clear(&message));
        never_verified(&message, &encrypted(&message, "alice@example.org"));
    }
}
