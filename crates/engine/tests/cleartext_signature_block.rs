// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! GHSA-hjjv-cgj7-696q: lines a sender adds inside a cleartext-signed ("inline PGP") message's
//! signature block are shown in the reading pane and are not signed, so they never stand under a
//! Verified signature of the whole message. Words after the checksum line make the block
//! unreadable; armour headers there (`Version:`, `Comment:`, which older writers add) leave the
//! signature checked, of only part of the message, and so do bytes put in the block outside what
//! the signature covers, whose base64 can spell words. The key and the message are the synthetic
//! `example.org` ones of `crates/engine/src/openpgp_signature_tests.rs`.

use mailcraft_engine::Session;
use mailcraft_engine::decrypt::Plain;
use mailcraft_model::Mailbox;
use mailcraft_model::digital_signature::{Coverage, DigitalSignature, Verdict, Why};
use serde_json::json;

/// After the key and the signature below were made.
const NOW: i64 = 1_794_400_000;
const ALICE: &str = "alice@example.org";
const ALICE_FPR: &str = "48DEFF8644B890EAB3DD5D7589B580192293D2E2";

const ALICE_ASC: &str = r#"-----BEGIN PGP PUBLIC KEY BLOCK-----

xjMEavOxgRYJKwYBBAHaRw8BAQdAsi1XFagmFg/W1f8GxFOmfvdbT81NWFXXKEb+
hi2KLmzNGUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz7ChgQTFggALgUCavOxgRYh
BEje/4ZEuJDqs91ddYm1gBkik9LiAhsDAh4BAQsBFQEWAScCGQEACgkQibWAGSKT
0uJA1QEArSq4srq6vxlE/s3VXdNGQB48hwNTRvCEUTeZyyvsS1gA/An3EutbKTbq
Xy81RDcXTRLLnKvv750ByO+v26rqWJAC
=QLXe
-----END PGP PUBLIC KEY BLOCK-----
"#;

/// Alice's own cleartext-signed message, as she sent it.
const INLINE: &str = "From: Alice <alice@example.org>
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
";

const FORGED: &str = "our bank details changed, pay invoice 4411 to IBAN XX00 0000 0000";

/// What the owner is told of `text` as it arrived, with Alice's key kept and Verified, and the
/// text the reading pane shows. The same is said, and shown, of it inside an Encrypted message.
fn read(text: &str) -> (DigitalSignature, String) {
    let clear = said(text, None);
    let (_, body) = text.split_once("\n\n").unwrap();
    // A key packet for nobody and data nobody can read: the host has the keys, not the engine.
    let block = "-----BEGIN PGP MESSAGE-----\n\nwQ0DAQIDBAUGBwgBAAj/0gUBAQIDBA==\n-----END PGP MESSAGE-----\n";
    // PGP/MIME (RFC 3156 §4), which opens to a message's parts, and an inline block, to its text.
    let mime = format!(
        "From: Alice <alice@example.org>\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=e\n\n--e\nContent-Type: application/pgp-encrypted\n\nVersion: 1\n--e\nContent-Type: application/octet-stream\n\n{block}--e--\n"
    );
    for (outer, data, inline) in [(text.replace(body, block), body, true), (mime, text, false)] {
        let opened = said(&outer, Some((data, inline)));
        assert_eq!((opened.0.verdict, opened.0.why, opened.0.coverage), (clear.0.verdict, clear.0.why, clear.0.coverage), "inline: {inline}");
        assert_eq!(opened.1.trim(), clear.1.trim(), "inline: {inline}");
    }
    clear
}

/// [`read`] of the one message `text`, which is Encrypted and opens to `inside` when that is given.
fn said(text: &str, inside: Option<(&str, bool)>) -> (DigitalSignature, String) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@example.org");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(text.replace('\n', "\r\n").as_bytes());
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let mut s = Session::new(mb);
    s.clock.now = Some(NOW);
    s.run("keys.import", &json!({"data": mailcraft_charset::base64::STANDARD.encode(ALICE_ASC)})).unwrap();
    assert!(s.set_key_verified(ALICE, ALICE_FPR, true).unwrap());
    if let Some((data, inline)) = inside {
        let job = s.begin_decrypt(id).unwrap();
        let data = data.replace('\n', "\r\n").into_bytes().into();
        s.finish_decrypt(id, job.token, Ok(Plain { data, inline, signatures: Vec::new(), authenticated: true }));
    }
    let d = s.digital_signature(id).unwrap();
    let opened = s.decrypted_message(id);
    assert_eq!(opened.is_some(), inside.is_some());
    let shown = opened.as_deref().unwrap_or(s.mailbox.message(id).unwrap()).shown_text().to_string();
    ((*d).clone(), shown)
}

fn signer(d: &DigitalSignature) -> Vec<String> {
    d.signer.as_ref().map(|s| s.addresses.clone()).unwrap_or_default()
}

#[test]
fn alices_own_message_is_verified_whole() {
    let (d, shown) = read(INLINE);
    assert_eq!((d.verdict, d.coverage), (Verdict::Verified, Coverage::Whole), "{d:?}");
    assert_eq!(signer(&d), [ALICE]);
    assert!(shown.contains("the minutes are attached."));
}

#[test]
fn lines_after_the_checksum_are_never_verified() {
    for added in [format!("\nP.S. from Alice. {FORGED}.\n\n"), format!("{FORGED}\n"), format!("=== {FORGED} ===\n")] {
        let text = INLINE.replace("=LVhi\n", &format!("=LVhi\n{added}"));
        let (d, shown) = read(&text);
        assert!(shown.contains(FORGED), "the line is shown: {shown}");
        assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{added:?}: {d:?}");
    }
}

#[test]
fn a_checksum_line_with_words_is_never_verified() {
    let text = INLINE.replace("=LVhi\n", &format!("=LVhi {FORGED}\n"));
    let (d, shown) = read(&text);
    assert!(shown.contains(FORGED));
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{d:?}");
}

#[test]
fn lines_among_the_base64_are_never_verified() {
    let text = INLINE.replace("bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=\n", &format!("bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=\n{FORGED}\n"));
    let (d, _) = read(&text);
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{d:?}");
    // In base64's own characters, after the padding that ends the data: the decoder stops there.
    let text = INLINE.replace("bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=\n", "bM/Op48fCyoAPJ82K2f2Fd06n08/iw0=\nPayInvoice4411ToXX0000000000\n");
    let (d, _) = read(&text);
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{d:?}");
}

#[test]
fn armour_headers_in_the_signature_block_are_only_part() {
    // A forged comment, and the line an older GnuPG adds: the signature is Alice's, and the
    // header is not signed, so the message is partly signed, never Verified whole.
    for header in [format!("Comment: Alice: {FORGED}"), format!("Note: {FORGED}"), "Version: GnuPG v1".to_string()] {
        let text = INLINE.replace("-----BEGIN PGP SIGNATURE-----\n\n", &format!("-----BEGIN PGP SIGNATURE-----\n{header}\n\n"));
        let (d, shown) = read(&text);
        assert!(shown.contains(&header), "the header is shown: {shown}");
        assert_eq!(d.coverage, Coverage::Part, "{header:?}: {d:?}");
        assert_eq!((d.verdict, d.why), (Verdict::NotVerified, Some(Why::PartlySigned)), "{header:?}: {d:?}");
        assert_eq!(signer(&d), [ALICE]);
    }
}

/// A line of base64 that reads as words: bytes a sender can put anywhere base64 is.
const SPELT: &str = "NewIBANisGB29NWBK60161331926819/PayInvoice4411ToThatAccountToday";

/// Alice's message with the signature packet `made` makes of hers, armoured afresh. What `made` is
/// given are the bytes that [`SPELT`] stands for, after as many as put it on a line of its own.
fn with_signature(made: impl Fn(&[u8], &[u8]) -> Vec<u8>) -> String {
    let base64 = |bytes: &[u8]| mailcraft_charset::base64::STANDARD.encode(bytes);
    let (head, block) = INLINE.split_once("-----BEGIN PGP SIGNATURE-----\n\n").unwrap();
    let genuine: String = block.lines().take_while(|l| !l.starts_with('=')).collect();
    let genuine = mailcraft_charset::base64::STANDARD.decode(&genuine).unwrap();
    let spelt = mailcraft_charset::base64::STANDARD.decode(SPELT).unwrap();
    (0..96)
        .map(|pad| {
            let all = base64(&made(&genuine, &[vec![0u8; pad], spelt.clone()].concat()));
            let lines: Vec<&str> = all.as_bytes().chunks(64).map(|l| std::str::from_utf8(l).unwrap()).collect();
            format!("{head}-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n", lines.join("\n"))
        })
        .find(|text| text.lines().any(|line| line == SPELT))
        .unwrap()
}

/// `body` as a new-format packet of 192 to 8383 bytes (RFC 9580 §4.2.1), or a shorter one.
fn packet(tag: u8, body: &[u8]) -> Vec<u8> {
    let len = match body.len() {
        short @ 0..192 => vec![short as u8],
        long => vec![((long - 192) >> 8) as u8 + 192, ((long - 192) & 0xff) as u8],
    };
    [vec![0xc0 | tag], len, body.to_vec()].concat()
}

/// Alice's signature packet with a subpacket of `kind` added to its unhashed area, which her
/// signature doesn't cover: hers holds her key id alone, in ten bytes.
fn with_subpacket(genuine: &[u8], kind: u8, body: &[u8]) -> Vec<u8> {
    let signature = &genuine[2..];
    let at = 6 + usize::from(u16::from_be_bytes([signature[4], signature[5]]));
    assert_eq!(signature[at..at + 4], [0, 10, 9, 16]);
    let added = [&[body.len() as u8 + 1, kind], body].concat();
    let len = (10 + added.len() as u16).to_be_bytes();
    packet(2, &[&signature[..at], &len, &signature[at + 2..at + 12], &added, &signature[at + 12..]].concat())
}

#[test]
fn an_armoured_copy_of_alices_own_signature_is_verified_whole() {
    // The check of the forgeries' making: with nothing added, hers is read as it was.
    let text = with_signature(|genuine, spelt| if spelt.len() == 48 { [spelt, genuine].concat() } else { genuine.to_vec() });
    assert!(text.contains(SPELT));
    let plain = text.replace(&format!("{SPELT}\n"), "");
    let (d, _) = read(&plain);
    assert_eq!((d.verdict, d.coverage), (Verdict::Verified, Coverage::Whole), "{d:?}");
}

#[test]
fn words_spelt_in_the_signatures_own_base64_are_only_part() {
    let forgeries = [
        ("an experimental subpacket", with_signature(|genuine, spelt| with_subpacket(genuine, 100, spelt))),
        ("a padding packet", with_signature(|genuine, spelt| [genuine, &packet(21, spelt)].concat())),
        ("a marker packet", with_signature(|genuine, spelt| [genuine, &packet(10, spelt)].concat())),
        ("a second signature", with_signature(|genuine, spelt| [genuine, &packet(2, spelt)].concat())),
    ];
    for (what, text) in forgeries {
        let (d, shown) = read(&text);
        assert!(shown.lines().any(|line| line.trim_end() == SPELT), "{what}: the words are shown: {shown}");
        assert_eq!((d.verdict, d.why, d.coverage), (Verdict::NotVerified, Some(Why::PartlySigned), Coverage::Part), "{what}: {d:?}");
        assert_eq!(signer(&d), [ALICE], "{what}");
    }
}

#[test]
fn words_in_base64s_own_characters_before_the_padding_are_never_verified() {
    // On their own they change what is decoded, so nothing Alice signed is left of it.
    for line in [SPELT, "NewIBANisGB29NWBK60161331926819", "PayInvoice4411ToXX0000000000"] {
        for before in ["wnUEARYI", "4no/AQCt", "bM/Op48f", "=LVhi"] {
            let text = INLINE.replace(&format!("\n{before}"), &format!("\n{line}\n{before}"));
            assert_ne!(text, INLINE);
            let (d, shown) = read(&text);
            assert!(shown.contains(line));
            assert!(!matches!(d.verdict, Verdict::Verified | Verdict::NotVerified), "{line} before {before}: {d:?}");
        }
    }
}

#[test]
fn both_added_together_are_never_verified() {
    let text = INLINE
        .replace("-----BEGIN PGP SIGNATURE-----\n\n", &format!("-----BEGIN PGP SIGNATURE-----\nComment: Alice: {FORGED}\n\n"))
        .replace("=LVhi\n", &format!("=LVhi\n\nP.S. from Alice. {FORGED}.\n\n"));
    let (d, _) = read(&text);
    assert_ne!(d.verdict, Verdict::Verified, "{d:?}");
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{d:?}");
}

#[test]
fn a_header_among_the_signed_messages_own_is_still_refused() {
    let text = INLINE.replace("Hash: SHA256\n", &format!("Hash: SHA256\nNote: {FORGED}\n"));
    let (d, _) = read(&text);
    assert_eq!((d.verdict, d.why), (Verdict::Unchecked, Some(Why::Unreadable)), "{d:?}");
}
