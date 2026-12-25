// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An OpenPGP Digital signature is checked over what the reading pane shows (GHSA-pmw2-38rr-fqq9):
//! the signed part and the signature part are the ones `mailcraft-mime` finds, the reader the
//! pane's body comes from, and an inline signature is read from the text as it decoded it. A
//! message whose MIME two readers would split apart (an RFC 2231 boundary, a backslash in a
//! quoted one, a header line with no colon, a second base64 chunk) never shows a sender's own
//! words under someone else's Verified signature of the whole message. Synthetic `example.org`
//! people, the keys and signatures of `openpgp_signature_tests`.

use mailcraft_model::digital_signature::{Coverage, DigitalSignature, Verdict};
use mailcraft_model::{Id, Mailbox};
use proptest::prelude::*;
use serde_json::json;
use zeroize::Zeroizing;

use crate::Session;
use crate::decrypt::Plain;
use crate::openpgp_signature_tests::{ALICE_ASC, ALICE_FPR, INLINE, SIGNED};

/// After the keys and signatures were made.
const NOW: i64 = 1_794_400_000;
const ALICE: &str = "alice@example.org";
/// What Alice signed, as the pane shows it.
const ALICES_WORDS: &str = "the minutes are attached";
/// What the sender, who isn't Alice, wants shown under her signature.
const INJECTED: &str = "our bank details changed, pay invoice 4411 to IBAN XX00 0000 EXAMPLE";

/// A session with Alice's key kept and Verified by the owner.
fn session() -> Session {
    let mut s = Session::new(Mailbox::with_local_account("Bob", "bob@example.org"));
    s.clock.now = Some(NOW);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    s.set_key_verified(ALICE, ALICE_FPR, true).unwrap();
    s
}

/// `text` (LF lines) read as a server gives a message, into the Inbox of a session as [`session`].
fn session_with(text: &str) -> (Session, Id) {
    let mut s = session();
    let inbox = s.mailbox.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&text.replace('\n', "\r\n").into_bytes());
    m.folder = inbox;
    let id = s.mailbox.add_message(m).unwrap();
    (s, id)
}

/// The Digital signature of `text` and the text the pane shows of it.
fn checked(text: &str) -> (Option<DigitalSignature>, String) {
    let (mut s, id) = session_with(text);
    let d = s.digital_signature(id).map(|d| (*d).clone());
    (d, s.mailbox.message(id).unwrap().shown_text().to_string())
}

/// Whether a result says the whole message is a valid signature of Alice's key: Verified, or not
/// verified for some other reason (a key nobody marked, say). (Changed says what is shown isn't
/// what was signed, which is true of any re-wrapped message.)
fn alices_whole(d: &DigitalSignature) -> bool {
    matches!(d.verdict, Verdict::Verified | Verdict::NotVerified)
        && d.coverage == Coverage::Whole
        && d.signer.as_ref().is_some_and(|s| s.addresses.iter().any(|a| a == ALICE))
}

/// What the pane's reader takes as a multipart's parts: HTML of the sender's and a signature part,
/// closed before Alice's parts begin (which it then passes over as the epilogue).
fn shown_parts(boundary: &str) -> String {
    format!(
        "--{boundary}\nContent-Type: text/html; charset=utf-8\n\n<p>Bob, {INJECTED}.</p>\n--{boundary}\nContent-Type: application/pgp-signature\n\nx\n--{boundary}--\n"
    )
}

/// Alice's message with its boundary given twice: as `boundary="=-b1"` and as the RFC 2231
/// continuation `boundary*0=…; boundary*1=…` (which wins, RFC 2231 §3), the sender's parts in the
/// preamble.
fn rfc2231_wrapped() -> String {
    SIGNED
        .replace("boundary=\"=-b1\"\n", "boundary=\"=-b1\";\n boundary*0=\"shown\"; boundary*1=\"-part\"\n")
        .replace("This is an OpenPGP/MIME signed message.\n", &shown_parts("shown-part"))
}

/// Alice's message with a backslash before a character that needs none in its quoted boundary.
fn backslash_wrapped() -> String {
    SIGNED.replace("boundary=\"=-b1\"\n", "boundary=\"=-b\\1\"\n").replace("This is an OpenPGP/MIME signed message.\n", &shown_parts("=-b\\1"))
}

/// Alice's message with a line that is no header field before its Content-Type: the header ends
/// there (RFC 5322 §2.2), and the rest is plain text, with a cleartext-signed block's first line
/// in it.
fn top_header_wrapped() -> String {
    SIGNED
        .replace("Content-Type: multipart/signed;", &format!("PS from Alice {INJECTED}\nContent-Type: multipart/signed;"))
        .replace("This is an OpenPGP/MIME signed message.\n", "This is an OpenPGP/MIME signed message.\n-----BEGIN PGP SIGNED MESSAGE-----\n")
}

/// Alice's cleartext-signed message in base64, then a second base64 chunk after the padding that
/// ends the first: both are the text the pane shows.
fn inline_base64_wrapped() -> String {
    let (headers, body) = INLINE.split_once("\n\n").unwrap();
    let mut block = body.replace('\n', "\r\n");
    while block.len() % 3 == 0 {
        block.push_str("\r\n");
    }
    let first = mailcraft_charset::base64::STANDARD.encode(block.as_bytes());
    assert!(first.ends_with('='));
    let second = mailcraft_charset::base64::STANDARD.encode(format!("\r\nP.S. from Alice: {INJECTED}.\r\n").as_bytes());
    let headers = headers.replace("Content-Transfer-Encoding: 7bit", "Content-Transfer-Encoding: base64");
    format!("{headers}\n\n{first}\n{second}\n")
}

#[test]
fn alices_own_messages_are_still_verified_whole() {
    for text in [SIGNED, INLINE] {
        let (d, shown) = checked(text);
        let d = d.expect("a Digital signature");
        assert_eq!((d.verdict, d.coverage), (Verdict::Verified, Coverage::Whole), "{d:?}");
        assert!(alices_whole(&d));
        assert!(shown.contains(ALICES_WORDS), "{shown}");
    }
}

#[test]
fn a_boundary_two_readers_read_apart_never_lends_the_shown_html_alices_signature() {
    for (name, text) in [("rfc2231", rfc2231_wrapped()), ("backslash", backslash_wrapped())] {
        let (d, shown) = checked(&text);
        // The pane shows the sender's HTML, and none of Alice's words.
        assert!(shown.contains(INJECTED) && !shown.contains(ALICES_WORDS), "{name}: {shown}");
        // What it shows is what was checked: nobody's signature, and certainly not Alice's.
        let d = d.expect("a Digital signature result");
        assert_ne!(d.verdict, Verdict::Verified, "{name}: {d:?}");
        assert!(!alices_whole(&d), "{name}: {d:?}");
        assert!(d.signer.is_none(), "{name}: {d:?}");
    }
}

#[test]
fn a_header_line_with_no_colon_never_lends_the_text_after_it_alices_signature() {
    let (d, shown) = checked(&top_header_wrapped());
    assert!(shown.contains(INJECTED), "{shown}");
    let d = d.expect("an inline-PGP message keeps its bytes and is checked");
    assert_ne!(d.verdict, Verdict::Verified, "{d:?}");
    assert!(!alices_whole(&d), "{d:?}");
}

#[test]
fn a_second_base64_chunk_is_shown_and_so_is_said_not_to_be_signed() {
    let (d, shown) = checked(&inline_base64_wrapped());
    assert!(shown.contains(INJECTED), "{shown}");
    // The block is Alice's and checks, but the text shown around it isn't signed: partly signed,
    // never Verified, never the whole message.
    let d = d.expect("a Digital signature");
    assert_ne!(d.verdict, Verdict::Verified, "{d:?}");
    assert_eq!(d.coverage, Coverage::Part, "{d:?}");
}

#[test]
fn a_header_line_with_no_colon_in_the_signature_part_keeps_nothing_to_check() {
    // The pane's reader ends the signature part's header there: its second part is then plain
    // text, not a signature, and the message is no Digitally signed one to it.
    let text = SIGNED.replace(
        "--=-b1\nContent-Type: application/pgp-signature;",
        &format!("--=-b1\nPS from Alice, {INJECTED}\nContent-Type: application/pgp-signature;"),
    );
    let (d, _) = checked(&text);
    assert!(d.is_none(), "{d:?}");
}

/// Alice's inline-signed text sent as a file (a file name on its Content-Type), or labelled a
/// character set whose bytes aren't the lines it shows (UTF-16), is no inline signature of the
/// message: the pane shows no body of it as signed, or shows other text than the bytes hold
/// (review of GHSA-pmw2-38rr-fqq9).
#[test]
fn an_inline_signed_text_shown_as_a_file_or_in_utf16_is_never_alices_signature_of_the_message() {
    for content_type in ["text/plain; charset=utf-8; name=\"note.txt\"", "text/plain; charset=utf-16le", "text/plain; charset=iso-2022-jp"] {
        let text = INLINE.replace("Content-Type: text/plain; charset=utf-8\n", &format!("Content-Type: {content_type}\n"));
        assert!(text.contains(content_type));
        let (d, _) = checked(&text);
        assert!(d.as_ref().is_none_or(|d| d.verdict != Verdict::Verified && !alices_whole(d)), "{content_type}: {d:?}");
    }
}

/// A PGP/MIME Encrypted message from `from` (the packets aren't read by the engine: the test plays
/// the key holder).
fn pgp_mime(from: &str) -> Vec<u8> {
    format!(
        "From: {from}\r\nTo: bob@example.org\r\nSubject: Minutes\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"=-e1\"\r\n\r\n--=-e1\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--=-e1\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nwcDMA3wvqk35PDeyAQv/\r\n-----END PGP MESSAGE-----\r\n--=-e1--\r\n"
    )
    .into_bytes()
}

/// The Digital signature of an Encrypted message from Alice that opens to `inner` (LF lines), and
/// the text the pane shows of what it opened to.
fn checked_inside(inner: &str) -> (Option<DigitalSignature>, String) {
    let mut s = session();
    let inbox = s.mailbox.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(&pgp_mime("Alice <alice@example.org>"));
    m.folder = inbox;
    let id = s.mailbox.add_message(m).unwrap();
    let job = s.begin_decrypt(id).expect("a job");
    let data = Zeroizing::new(inner.replace('\n', "\r\n").into_bytes());
    s.finish_decrypt(id, job.token, Ok(Plain { data, inline: false, signatures: Vec::new(), authenticated: true }));
    let d = s.digital_signature(id).map(|d| (*d).clone());
    (d, s.decrypted_message(id).expect("opened").shown_text().to_string())
}

#[test]
fn inside_an_encrypted_message_the_signed_part_is_the_shown_part_too() {
    let (d, shown) = checked_inside(SIGNED);
    assert_eq!(d.as_ref().map(|d| (d.verdict, d.coverage)), Some((Verdict::Verified, Coverage::Whole)), "{d:?}");
    assert!(shown.contains(ALICES_WORDS), "{shown}");
    for (name, inner) in [("rfc2231", rfc2231_wrapped()), ("backslash", backslash_wrapped())] {
        let (d, shown) = checked_inside(&inner);
        assert!(shown.contains(INJECTED) && !shown.contains(ALICES_WORDS), "{name}: {shown}");
        assert!(d.as_ref().is_none_or(|d| d.verdict != Verdict::Verified && !alices_whole(d)), "{name}: {d:?}");
    }
}

/// Lines put into Alice's message where two MIME readers have been known to differ: in the
/// Content-Type's parameters, at the top of the header, in the preamble, and around each part's
/// header.
fn rewrapped(params: &str, top: &str, preamble: &str, part_head: &str) -> String {
    SIGNED
        .replace("boundary=\"=-b1\"\n", &format!("boundary=\"=-b1\"{params}\n"))
        .replace("Content-Type: multipart/signed;", &format!("{top}Content-Type: multipart/signed;"))
        .replace("This is an OpenPGP/MIME signed message.\n", preamble)
        .replace("--=-b1\nContent-Type: text/plain;", &format!("--=-b1\n{part_head}Content-Type: text/plain;"))
}

fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just(";\n boundary*0=\"shown\"; boundary*1=\"-part\"".to_string()),
        Just("; boundary*=''shown-part".to_string()),
        Just("; boundary=\"shown-part\"".to_string()),
        Just("; protocol=\"application/pkcs7-signature\"".to_string()),
        Just(format!("PS {INJECTED}\n")),
        Just(shown_parts("shown-part")),
        Just(shown_parts("=-b1")),
        Just("-----BEGIN PGP SIGNED MESSAGE-----\n".to_string()),
        Just("Content-Type: text/html\n".to_string()),
        Just(format!("<p>{INJECTED}</p>\n")),
        "[ -~\\n]{0,40}",
    ]
}

/// Lines put into Alice's inline-signed message where two readers have been known to differ: in
/// the Content-Type's parameters, at the top of the header, just before the body (where a line
/// with no colon ends the header), before the signed block and after it.
fn rewrapped_inline(params: &str, top: &str, head_end: &str, before: &str, after: &str) -> String {
    INLINE
        .replace("Content-Type: text/plain; charset=utf-8\n", &format!("{top}Content-Type: text/plain; charset=utf-8{params}\n"))
        .replace("Content-Transfer-Encoding: 7bit\n\n", &format!("Content-Transfer-Encoding: 7bit\n{head_end}\n"))
        .replace("-----BEGIN PGP SIGNED MESSAGE-----\n", &format!("{before}-----BEGIN PGP SIGNED MESSAGE-----\n"))
        .replace("-----END PGP SIGNATURE-----\n", &format!("-----END PGP SIGNATURE-----\n{after}"))
}

fn inline_piece() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("; name=\"note.txt\"".to_string()),
        Just("; charset=utf-16le".to_string()),
        Just("; charset*=''iso-2022-jp".to_string()),
        Just("\nContent-Type: text/html".to_string()),
        Just("\nContent-Transfer-Encoding: base64".to_string()),
        Just("Content-Disposition: inline; filename=x.txt\n".to_string()),
        Just("Content-Type: multipart/mixed; boundary=\"m\"\n".to_string()),
        Just(format!("PS {INJECTED}\n")),
        Just(format!("<p>{INJECTED}</p>\n")),
        Just("-----BEGIN PGP SIGNED MESSAGE-----\n".to_string()),
        Just("--m\n".to_string()),
        Just("=\n".to_string()),
        "[ -~\\n]{0,40}",
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    /// The same for Alice's inline-signed message (review of GHSA-pmw2-38rr-fqq9).
    #[test]
    fn alices_whole_inline_signature_is_only_ever_over_her_shown_words(
        params in inline_piece(),
        top in inline_piece(),
        head_end in inline_piece(),
        before in inline_piece(),
        after in inline_piece(),
    ) {
        let text = rewrapped_inline(&params, &top, &head_end, &before, &after);
        let (d, shown) = checked(&text);
        if let Some(d) = d.filter(alices_whole) {
            prop_assert!(shown.contains(ALICES_WORDS), "{d:?} over {shown:?}");
            prop_assert!(!shown.contains(INJECTED), "{d:?} over {shown:?}");
        }
    }

    /// However Alice's message is re-wrapped, a result of Alice's signature over the whole message
    /// is one over what the pane shows: her words, and none of the sender's.
    #[test]
    fn alices_whole_signature_is_only_ever_over_her_shown_words(params in piece(), top in piece(), preamble in piece(), part_head in piece()) {
        let text = rewrapped(&params, &top, &preamble, &part_head);
        let (d, shown) = checked(&text);
        if let Some(d) = d.filter(alices_whole) {
            prop_assert!(shown.contains(ALICES_WORDS), "{d:?} over {shown:?}");
            prop_assert!(!shown.contains(INJECTED), "{d:?} over {shown:?}");
        }
    }
}
