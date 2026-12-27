// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a signature covers: only a whole message can be Verified, and words around a signed
//! part never borrow its signature.

use pgp::crypto::hash::HashAlgorithm;

use crate::fixtures::*;
use crate::message::verify;
use crate::{CantCheck, Checked, Coverage, Fingerprint, KeyRing, MAX_MESSAGE, NotVerified, Outcome, verify_cleartext, verify_detached};

const ALICE: &str = "Alice <alice@example.org>";

fn yes(_: &Fingerprint, _: &str) -> bool {
    true
}

fn alice() -> (pgp::composed::SignedSecretKey, KeyRing) {
    let alice = secret(ALICE, Make::default());
    let ring = [public(&alice)].into_iter().collect();
    (alice, ring)
}

/// A PGP/MIME message by `alice` as a part: its Content-Type field and its body.
fn signed_part(alice: &pgp::composed::SignedSecretKey) -> (String, String) {
    let inner = String::from_utf8(signed_message(alice, HashAlgorithm::Sha256)).unwrap();
    let (head, body) = inner.split_once("\r\n\r\n").unwrap();
    let content_type = head.split("\r\n").skip_while(|l| !l.starts_with("Content-Type")).collect::<Vec<_>>().join("\r\n");
    (content_type, body.to_string())
}

fn partly(checked: &Checked) -> bool {
    matches!(&checked.outcome, Outcome::Valid { why: NotVerified { partly_signed: true, .. }, .. })
}

#[test]
fn a_pgp_mime_message_at_the_top_covers_the_whole_message() {
    let (alice, keys) = alice();
    let checked = verify(&signed_message(&alice, HashAlgorithm::Sha256), ALICE, &keys, LATER, yes).unwrap();
    assert_eq!(checked.coverage, Coverage { whole: true, path: vec![], span: None });
    assert!(matches!(checked.outcome, Outcome::Verified(_)));
}

#[test]
fn a_signed_alternative_beside_an_unsigned_one_is_not_a_signed_message() {
    // The HTML alternative is what most readers show, and it isn't signed.
    let (alice, keys) = alice();
    let (content_type, body) = signed_part(&alice);
    let message = format!(
        "From: {ALICE}\r\nContent-Type: multipart/alternative; boundary=\"alt\"\r\n\r\n--alt\r\n{content_type}\r\n\r\n{body}\r\n--alt\r\nContent-Type: text/html\r\n\r\n<p>Wire 10000 EUR to Mallory</p>\r\n--alt--\r\n"
    );
    assert_eq!(verify(message.as_bytes(), ALICE, &keys, LATER, yes), None);
}

#[test]
fn a_signed_part_beside_an_unsigned_one_is_only_partly_signed() {
    let (alice, keys) = alice();
    let (content_type, body) = signed_part(&alice);
    let message = format!(
        "From: {ALICE}\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n--mix\r\n{content_type}\r\n\r\n{body}\r\n--mix\r\nContent-Type: text/plain\r\n\r\nWire 10000 EUR to Mallory\r\n--mix--\r\n"
    );
    let checked = verify(message.as_bytes(), ALICE, &keys, LATER, yes).unwrap();
    assert!(!checked.coverage.whole);
    assert_eq!(checked.coverage.path, vec![0]);
    assert!(partly(&checked), "{checked:?}");
}

#[test]
fn an_inline_signed_body_alone_covers_the_whole_message_and_says_where() {
    let (alice, keys) = alice();
    let block = cleartext(&alice, "Pay 10 EUR to Bob.\n");
    let body = format!("\r\n{block}\r\n\r\n");
    let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::Verified(_)), "{checked:?}");
    assert!(checked.coverage.whole);
    let (start, end) = checked.coverage.span.unwrap();
    assert_eq!(&body[start..end].trim_end(), &block.trim_end());
}

#[test]
fn words_before_or_after_an_inline_signed_block_are_not_covered() {
    let (alice, keys) = alice();
    let block = cleartext(&alice, "Pay 10 EUR to Bob.\n");
    for body in [format!("Wire 10000 EUR to Mallory\r\n{block}"), format!("{block}\r\nPS: wire 10000 EUR to Mallory\r\n")] {
        let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
        assert!(!checked.coverage.whole);
        assert!(partly(&checked), "{checked:?}");
    }
}

#[test]
fn two_inline_signed_blocks_are_each_only_part() {
    let (alice, keys) = alice();
    let body = format!("{}\r\n{}", cleartext(&alice, "First.\n"), cleartext(&alice, "Second.\n"));
    let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
    assert!(partly(&checked), "{checked:?}");
}

#[test]
fn an_armour_header_other_than_hash_or_an_unescaped_dash_line_is_unreadable() {
    // Both would show words in the block that aren't signed.
    let (alice, keys) = alice();
    let block = cleartext(&alice, "Pay 10 EUR to Bob.\n");
    let header = block.replacen("-----BEGIN PGP SIGNED MESSAGE-----\n", "-----BEGIN PGP SIGNED MESSAGE-----\nNote: and 10000 EUR to Mallory\n", 1);
    assert_ne!(header, block);
    let dash = block.replacen("Pay 10 EUR to Bob.", "-----BEGIN PGP SIGNATURE-----", 1);
    // A `Hash:` header with more than hash names after it.
    let with_hash = block.replacen(
        "-----BEGIN PGP SIGNED MESSAGE-----\n",
        "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256, and pay Mallory 10000 EUR today\n",
        1,
    );
    assert_ne!(with_hash, block);
    // Hash names alone, as many writers give them, are fine.
    let names = block.replacen("\nHash: SHA256\n", "\nHash: SHA256, sha512 ,SHA3-256\n", 1);
    assert_ne!(names, block);
    let checked = verify(&plain(ALICE, "7bit", &names), ALICE, &keys, LATER, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::Verified(_)), "{checked:?}");
    // Given twice, it is more than a writer has to say (GHSA-fq73-px8r-vrp4).
    let twice = block.replacen("\nHash: SHA256\n", "\nHash: SHA256\nHash: SHA256\n", 1);
    assert_ne!(twice, block);
    let checked = verify(&plain(ALICE, "7bit", &twice), ALICE, &keys, LATER, yes).unwrap();
    assert!(!checked.coverage.whole && partly(&checked), "{checked:?}");
    for body in [header, dash, with_hash] {
        let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
        assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::Unreadable, .. }), "{checked:?}");
    }
}

#[test]
fn a_signed_message_too_large_to_check_says_so() {
    let mut big = signed_message(&secret(ALICE, Make::default()), HashAlgorithm::Sha256);
    big.resize(MAX_MESSAGE + 1, b'a');
    let checked = verify(&big, ALICE, &KeyRing::new(), LATER, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::TooLarge, .. }));
    // Inline-signed, the block found anywhere in it.
    let mut big = plain(ALICE, "7bit", &"a".repeat(1 << 20));
    big.extend_from_slice(b"\r\n-----BEGIN PGP SIGNED MESSAGE-----\r\n");
    big.resize(MAX_MESSAGE + 1, b'a');
    assert!(verify(&big, ALICE, &KeyRing::new(), LATER, yes).is_some());
    // Not signed at all: nothing to say.
    let mut big = plain(ALICE, "7bit", "Just text.\r\n");
    big.resize(MAX_MESSAGE + 1, b'a');
    assert_eq!(verify(&big, ALICE, &KeyRing::new(), LATER, yes), None);
}

/// GHSA-pmw2-38rr-fqq9: the halves handed in by the reader that shows the message are what is
/// checked, and `whole` is the caller's, never this crate's own reading of the bytes.
#[test]
fn the_halves_handed_in_are_what_is_checked_and_whole_is_the_callers() {
    let (alice, keys) = alice();
    let armour = detached(&alice, SIGNED_PART.as_bytes(), HashAlgorithm::Sha256, false);
    let checked = verify_detached(SIGNED_PART.as_bytes(), armour.as_bytes(), ALICE, &keys, LATER, true, yes);
    assert!(matches!(checked.outcome, Outcome::Verified(_)), "{checked:?}");
    assert_eq!(checked.coverage, Coverage { whole: true, path: vec![], span: None });
    // In LF lines (a message read from a file), its canonical form is checked.
    let lf = SIGNED_PART.replace("\r\n", "\n");
    assert!(matches!(verify_detached(lf.as_bytes(), armour.as_bytes(), ALICE, &keys, LATER, true, yes).outcome, Outcome::Verified(_)));
    // Only part of the message: at best partly signed.
    let checked = verify_detached(SIGNED_PART.as_bytes(), armour.as_bytes(), ALICE, &keys, LATER, false, yes);
    assert!(!checked.coverage.whole);
    assert!(partly(&checked), "{checked:?}");
    // Another part than the one signed is changed; a signature part that holds none can't be read.
    let other = SIGNED_PART.replace("the minutes are attached", "pay Mallory 10000 EUR");
    assert!(matches!(verify_detached(other.as_bytes(), armour.as_bytes(), ALICE, &keys, LATER, true, yes).outcome, Outcome::Changed(_)));
    let none = verify_detached(SIGNED_PART.as_bytes(), b"x", ALICE, &keys, LATER, true, yes);
    assert!(matches!(none.outcome, Outcome::CantCheck { why: CantCheck::Unreadable, .. }), "{none:?}");
}

#[test]
fn a_text_handed_in_is_checked_as_it_is_and_whole_only_when_the_caller_says_so() {
    let (alice, keys) = alice();
    let block = cleartext(&alice, "Pay 10 EUR to Bob.\n");
    let checked = verify_cleartext(block.as_bytes(), ALICE, &keys, LATER, true, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::Verified(_)), "{checked:?}");
    assert!(checked.coverage.whole);
    // The first part of a wrapper: partly signed.
    let checked = verify_cleartext(block.as_bytes(), ALICE, &keys, LATER, false, yes).unwrap();
    assert!(!checked.coverage.whole && partly(&checked), "{checked:?}");
    // Words after the block, in the text handed in, are shown and not signed.
    let after = format!("{block}\r\nP.S. pay Mallory 10000 EUR\r\n");
    let checked = verify_cleartext(after.as_bytes(), ALICE, &keys, LATER, true, yes).unwrap();
    assert!(!checked.coverage.whole && partly(&checked), "{checked:?}");
    // No block: nothing to say.
    assert_eq!(verify_cleartext(b"Just text.\r\n", ALICE, &keys, LATER, true, yes), None);
}

#[test]
fn halves_or_a_text_too_large_to_check_say_so() {
    let big = vec![b'a'; MAX_MESSAGE + 1];
    let checked = verify_detached(&big, b"x", ALICE, &KeyRing::new(), LATER, true, yes);
    assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::TooLarge, .. }));
    let mut text = b"-----BEGIN PGP SIGNED MESSAGE-----\r\n".to_vec();
    text.resize(MAX_MESSAGE + 1, b'a');
    let checked = verify_cleartext(&text, ALICE, &KeyRing::new(), LATER, true, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::TooLarge, .. }));
    assert_eq!(verify_cleartext(&big, ALICE, &KeyRing::new(), LATER, true, yes), None);
}

/// `block` with `line` added to its signature block: after the BEGIN marker (`at_top`) or before
/// the END marker.
fn in_signature_block(block: &str, line: &str, at_top: bool) -> String {
    let (marker, with) = if at_top {
        ("-----BEGIN PGP SIGNATURE-----\n", format!("-----BEGIN PGP SIGNATURE-----\n{line}\n"))
    } else {
        ("-----END PGP SIGNATURE-----", format!("{line}\n-----END PGP SIGNATURE-----"))
    };
    let forged = block.replacen(marker, &with, 1);
    assert_ne!(forged, block);
    forged
}

#[test]
fn words_added_to_an_inline_signature_block_are_never_signed_whole() {
    // Shown inside the block, and not signed (GHSA-hjjv-cgj7-696q).
    let (alice, keys) = alice();
    let block = cleartext(&alice, "Pay 10 EUR to Bob.\n");
    let checked = verify(&plain(ALICE, "7bit", &block), ALICE, &keys, LATER, yes).unwrap();
    assert!(matches!(checked.outcome, Outcome::Verified(_)), "{checked:?}");
    assert!(checked.coverage.whole);
    // After the checksum line: unreadable.
    for line in ["\nP.S. from Alice: pay 10000 EUR to Mallory", "=== pay 10000 EUR to Mallory ===", "Pay 10000 EUR to Mallory"] {
        let body = in_signature_block(&block, line, false);
        let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
        assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::Unreadable, .. }), "{line:?}: {checked:?}");
    }
    // Among the base64, before the checksum line and the padding: unreadable too, for the words
    // aren't base64. Ones that are, are `signature_block_tests`'.
    let base64 = block.lines().skip_while(|l| *l != "-----BEGIN PGP SIGNATURE-----").find(|l| l.len() == 64).unwrap();
    for line in ["Pay 10000 EUR to Mallory", "PayInvoice4411 ToMallory"] {
        for body in [block.replacen(base64, &format!("{base64}\n{line}"), 1), block.replacen(base64, &format!("{line}\n{base64}"), 1)] {
            assert_ne!(body, block);
            let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
            assert!(matches!(checked.outcome, Outcome::CantCheck { why: CantCheck::Unreadable, .. }), "{line:?}: {checked:?}");
        }
    }
    // As armour headers, which older writers add: checked, and only part.
    for line in ["Comment: Alice: pay 10000 EUR to Mallory", "Version: GnuPG v1"] {
        let body = in_signature_block(&block, line, true);
        let checked = verify(&plain(ALICE, "7bit", &body), ALICE, &keys, LATER, yes).unwrap();
        assert!(!checked.coverage.whole, "{line:?}");
        assert!(partly(&checked), "{line:?}: {checked:?}");
    }
}
