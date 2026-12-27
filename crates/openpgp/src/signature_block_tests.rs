// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! GHSA-hjjv-cgj7-696q: the signature block of a cleartext-signed text is shown as it came, so a
//! signature is one of the whole message only when nothing in that block is the sender's to
//! choose. Base64 can spell words, and OpenPGP has many places outside what is signed to put the
//! bytes that spell them: each is tried here, on a line of its own and at the usual columns, against
//! the guards of GHSA-fq73-px8r-vrp4. The blocks real programs write are checked to be Verified
//! still.

use pgp::composed::{Deserializable, DetachedSignature, SignedSecretKey};
use pgp::packet::{Notation, SignatureType, Subpacket, SubpacketData};
use pgp::ser::Serialize;
use pgp::types::{KeyDetails, Password};

use crate::armour::{self, Kind};
use crate::fixtures::*;
use crate::{Checked, Coverage, Fingerprint, KeyRing, NotVerified, Outcome, PublicKey};

const ALICE: &str = "Alice <alice@example.org>";
const TEXT: &str = "Pay 10 EUR to Bob.";

/// Sixty-four characters of base64: one whole line of armour, and what a sender would have read.
const WORDS: &str = "NewIBANisGB29NWBK60161331926819/PayInvoice4411ToThatAccountToday";

/// `text` as the body of a message from Alice, checked with `keys`, each marked Verified. `None`:
/// a message with no Digital signature.
fn read_any(text: &str, keys: &KeyRing) -> Option<Checked> {
    crate::message::verify(&plain(ALICE, "7bit", text), ALICE, keys, LATER, |_: &Fingerprint, _: &str| true)
}

fn read(text: &str, keys: &KeyRing) -> Checked {
    read_any(text, keys).unwrap()
}

fn is_whole(checked: &Checked) -> bool {
    matches!(checked.outcome, Outcome::Verified(_)) && checked.coverage.whole
}

/// A good signature by `key`, of only part of what is shown.
fn is_part(checked: &Checked, key: &PublicKey) -> bool {
    !checked.coverage.whole
        && matches!(&checked.outcome, Outcome::Valid { signer, why } if signer.fingerprint == *key.fingerprint() && *why == NotVerified { partly_signed: true, ..NotVerified::default() })
}

/// What no forged block may ever read as: a good signature of the whole message.
fn vouched_whole(checked: &Checked) -> bool {
    checked.coverage.whole && matches!(checked.outcome, Outcome::Verified(_) | Outcome::Valid { .. })
}

/// `bytes` as armour data lines of `columns` characters.
fn wrapped(bytes: &[u8], columns: usize) -> Vec<String> {
    let all: Vec<char> = base64(bytes).chars().filter(|c| !c.is_whitespace()).collect();
    all.chunks(columns).map(|line| line.iter().collect()).collect()
}

/// The checksum line of `bytes` (RFC 9580 §6.1.1), bit by bit.
fn checksum(bytes: &[u8]) -> String {
    let mut crc = 0x00b7_04ce_u32;
    for byte in bytes {
        crc ^= u32::from(*byte) << 16;
        for _ in 0..8 {
            crc <<= 1;
            if crc & 0x0100_0000 != 0 {
                crc ^= 0x0186_4cfb;
            }
        }
    }
    format!("={}", base64(&crc.to_be_bytes()[1..]).trim())
}

/// [`TEXT`] cleartext-signed, its signature block these lines.
fn signed_with(lines: &[String]) -> String {
    format!(
        "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\n{TEXT}\n-----BEGIN PGP SIGNATURE-----\n\n{}\n-----END PGP SIGNATURE-----\n",
        lines.join("\n")
    )
}

/// The same with `block` armoured as programs do: 64 columns and a checksum.
fn armoured(block: &[u8]) -> String {
    let mut lines = wrapped(block, 64);
    lines.push(checksum(block));
    signed_with(&lines)
}

/// A new-format packet (RFC 9580 §4.2.1).
fn packet(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![0xc0 | tag];
    out.extend(length(body.len()));
    out.extend_from_slice(body);
    out
}

/// `packet`, a signature's in the new format as rPGP writes it, with the older header GnuPG writes
/// (RFC 9580 §4.2.2): `0x88` and one octet of length, or `0x89` and two.
fn old_header(packet: &[u8]) -> Vec<u8> {
    let body = &packet[if packet[1] < 192 { 2 } else { 3 }..];
    assert_eq!(packet, self::packet(2, body));
    let header = match u8::try_from(body.len()) {
        Ok(one) => vec![0x88, one],
        Err(_) => [&[0x89], u16::try_from(body.len()).unwrap().to_be_bytes().as_slice()].concat(),
    };
    [header, body.to_vec()].concat()
}

/// A length as packets and subpackets of up to 8383 bytes give it.
fn length(len: usize) -> Vec<u8> {
    match len {
        0..192 => vec![len as u8],
        _ => vec![((len - 192) >> 8) as u8 + 192, ((len - 192) & 0xff) as u8],
    }
}

/// Alice's version 4 signature packet over [`TEXT`]: its fields up to the end of its hashed area,
/// its unhashed area, and what comes after that.
struct Parts {
    hashed: Vec<u8>,
    unhashed: Vec<u8>,
    rest: Vec<u8>,
}

impl Parts {
    fn of(signature: &[u8]) -> Parts {
        // New format, one-octet length: what rPGP writes for a signature of this size.
        let body = &signature[2..];
        assert_eq!((signature[0], usize::from(signature[1])), (0xc2, body.len()));
        let at = 6 + usize::from(u16::from_be_bytes([body[4], body[5]]));
        let after = at + 2 + usize::from(u16::from_be_bytes([body[at], body[at + 1]]));
        Parts { hashed: body[..at].to_vec(), unhashed: body[at + 2..after].to_vec(), rest: body[after..].to_vec() }
    }

    /// The packet with `extra` after its unhashed subpackets.
    fn with_unhashed(&self, extra: &[u8]) -> Vec<u8> {
        let unhashed = [self.unhashed.as_slice(), extra].concat();
        let len = u16::try_from(unhashed.len()).unwrap().to_be_bytes();
        packet(2, &[self.hashed.as_slice(), &len, &unhashed, &self.rest].concat())
    }
}

fn subpacket(kind: u8, body: &[u8]) -> Vec<u8> {
    [length(body.len() + 1), vec![kind], body.to_vec()].concat()
}

/// Alice's signature packet over [`TEXT`], her key id outside its hashed area, as rPGP writes it.
fn signature(alice: &SignedSecretKey) -> Vec<u8> {
    signature_with(alice, vec![], vec![SubpacketData::IssuerKeyId(alice.primary_key.legacy_key_id())])
}

/// Alice, whose key and signatures are dated, so that they are the same bytes on every run.
fn alice() -> (SignedSecretKey, KeyRing, PublicKey) {
    let alice = secret(ALICE, Make { created: Some(1_790_000_000), ..Make::default() });
    let key = public(&alice);
    (alice, [key.clone()].into_iter().collect(), key)
}

/// What the base64 of [`WORDS`] decodes to.
fn words() -> Vec<u8> {
    let bytes = crate::mime::base64(WORDS.as_bytes());
    assert_eq!(bytes.len(), 48);
    bytes
}

/// The two texts that show [`WORDS`] on a line of their own through the block `made` makes of the
/// bytes a sender chooses: broken out at any column, and at the usual ones, where the armour
/// itself is as it should be.
fn forged(what: &str, made: impl Fn(&[u8]) -> Vec<u8>) -> [String; 2] {
    let found = (0..96).find_map(|pad| {
        let block = made(&[vec![0u8; pad], words(), vec![0u8; 3]].concat());
        let text = armoured(&block);
        text.lines().any(|line| line == WORDS).then_some((block, text))
    });
    let (block, usual) = found.unwrap_or_else(|| panic!("{what}: the words don't fall on a line"));
    let all = wrapped(&block, usize::MAX).concat();
    let at = all.find(WORDS).unwrap();
    let mut lines: Vec<String> = all.as_bytes()[..at].chunks(60).map(|l| String::from_utf8(l.to_vec()).unwrap()).collect();
    lines.push(WORDS[..32].into());
    lines.push(WORDS[32..].into());
    lines.push(all[at + WORDS.len()..].into());
    lines.push(checksum(&block));
    [usual, signed_with(&lines)]
}

#[test]
fn words_spelt_by_what_a_signature_does_not_cover_are_only_part() {
    let (alice, keys, key) = alice();
    let genuine = signature(&alice);
    let parts = Parts::of(&genuine);
    assert_eq!(parts.with_unhashed(&[]), genuine);
    assert!(is_whole(&read(&armoured(&genuine), &keys)));
    let after = |tag: u8, bytes: &[u8]| [genuine.clone(), packet(tag, bytes)].concat();
    let forgeries: [(&str, Box<dyn Fn(&[u8]) -> Vec<u8> + '_>); 7] = [
        ("an experimental subpacket", Box::new(|b| parts.with_unhashed(&subpacket(100, b)))),
        (
            "a notation",
            Box::new(|b| {
                let value = u16::try_from(b.len()).unwrap().to_be_bytes();
                parts.with_unhashed(&subpacket(20, &[&[0x80, 0, 0, 0, 0, 3], value.as_slice(), b"a@b", b].concat()))
            }),
        ),
        ("a padding packet", Box::new(|b| after(21, b))),
        ("a marker packet", Box::new(|b| after(10, &[b"PGP", b].concat()))),
        ("a second signature that doesn't read", Box::new(|b| after(2, b))),
        ("a second signature that isn't one of the text", Box::new(|b| [genuine.clone(), parts.with_unhashed(&subpacket(100, b))].concat())),
        ("a padding packet before the signature", Box::new(|b| [packet(21, b), genuine.clone()].concat())),
    ];
    for (what, made) in &forgeries {
        for text in forged(what, made) {
            let checked = read(&text, &keys);
            assert!(is_part(&checked, &key), "{what}: {checked:?}\n{text}");
        }
    }
}

#[test]
fn no_unhashed_subpacket_but_the_signers_own_issuer_is_let_by() {
    // Every type there is, so that one rPGP learns to read later is no exception.
    let (alice, keys, _) = alice();
    let parts = Parts::of(&signature(&alice));
    for kind in 0..=255u8 {
        for text in forged("a subpacket", |b| parts.with_unhashed(&subpacket(kind, b))) {
            let checked = read(&text, &keys);
            assert!(!vouched_whole(&checked), "type {kind}: {checked:?}");
        }
        // As short as it can be: nothing is let by for reading as nothing.
        let checked = read(&armoured(&parts.with_unhashed(&subpacket(kind, b""))), &keys);
        assert!(!vouched_whole(&checked), "type {kind}, empty: {checked:?}");
    }
}

#[test]
fn no_packet_but_a_signature_is_let_by() {
    let (alice, keys, _) = alice();
    let genuine = signature(&alice);
    for tag in 0..64u8 {
        for text in forged("a packet", |b| [genuine.clone(), packet(tag, b)].concat()) {
            assert!(!vouched_whole(&read(&text, &keys)), "tag {tag} after");
        }
        for text in forged("a packet", |b| [packet(tag, b), genuine.clone()].concat()) {
            assert!(!vouched_whole(&read(&text, &keys)), "tag {tag} before");
        }
    }
    // Bytes that are no packet at all.
    for text in forged("bytes", |b| [genuine.clone(), b.to_vec()].concat()) {
        assert!(!vouched_whole(&read(&text, &keys)));
    }
}

#[test]
fn an_issuer_that_is_not_the_signer_is_only_part() {
    // Eight and twenty bytes for a sender to choose, about eleven and twenty-seven characters.
    let (alice, keys, key) = alice();
    let parts = Parts::of(&signature(&alice));
    let bare = Parts { unhashed: Vec::new(), ..Parts::of(&signature(&alice)) };
    let fingerprint = alice.primary_key.fingerprint().as_bytes().to_vec();
    let id = alice.primary_key.legacy_key_id().as_ref().to_vec();
    let spelt = &words()[..20];
    for (what, unhashed) in [
        ("another key id", subpacket(16, &spelt[..8])),
        ("another fingerprint", subpacket(33, &[&[4], spelt].concat())),
        ("a version 6 key's fingerprint", subpacket(33, &[&[6], &words()[..32]].concat())),
        ("the signer's key id twice", [subpacket(16, &id), subpacket(16, &id)].concat()),
    ] {
        let checked = read(&armoured(&bare.with_unhashed(&unhashed)), &keys);
        assert!(is_part(&checked, &key), "{what}: {checked:?}");
        assert!(!vouched_whole(&read(&armoured(&parts.with_unhashed(&unhashed)), &keys)), "{what}, beside the signer's");
    }
    for unhashed in [vec![], subpacket(16, &id), [subpacket(16, &id), subpacket(33, &[&[4], fingerprint.as_slice()].concat())].concat()] {
        assert!(is_whole(&read(&armoured(&bare.with_unhashed(&unhashed)), &keys)), "{unhashed:?}");
    }
}

#[test]
fn a_length_that_is_not_the_shortest_is_only_part() {
    let (alice, keys, key) = alice();
    let genuine = signature(&alice);
    let body = &genuine[2..];
    let len = u32::try_from(body.len()).unwrap().to_be_bytes();
    let long = [&[0xc2, 0xff], len.as_slice(), body].concat();
    assert!(is_part(&read(&armoured(&long), &keys), &key));
}

/// A signature over [`TEXT`] by `secret` whose hashed area has `extra` in it.
fn signature_with(secret: &SignedSecretKey, extra: Vec<SubpacketData>, unhashed: Vec<SubpacketData>) -> Vec<u8> {
    let key = signer(secret);
    let mut config = config(&key, SignatureType::Text, made(secret), extra);
    config.unhashed_subpackets = unhashed.into_iter().map(|d| Subpacket::regular(d).unwrap()).collect();
    DetachedSignature::new(config.sign(&key, &Password::empty(), TEXT.as_bytes()).unwrap()).to_bytes().unwrap()
}

#[test]
fn another_signers_good_signature_beside_alices_is_only_part() {
    // Mallory's key is here too (from an Autocrypt header, say), and his signature covers his own
    // notation, words and all.
    let (alice, _, key) = alice();
    let mallory = secret("Mallory <mallory@example.net>", Make { seed: 5, ..Make::default() });
    let keys: KeyRing = [key.clone(), public(&mallory)].into_iter().collect();
    let genuine = signature(&alice);
    let made = |b: &[u8]| {
        let notation = Notation { readable: false, name: "a@b".into(), value: b.to_vec().into() };
        signature_with(&mallory, vec![SubpacketData::Notation(notation)], vec![])
    };
    for text in forged("Mallory's signature", |b| [genuine.clone(), made(b)].concat()) {
        let checked = read(&text, &keys);
        assert!(is_part(&checked, &key), "{checked:?}");
    }
    for text in forged("Mallory's signature first", |b| [made(b), genuine.clone()].concat()) {
        assert!(!vouched_whole(&read(&text, &keys)));
    }
}

#[test]
fn more_than_one_signature_is_only_part_whoever_made_them() {
    // The signer's own twice, as many as are looked at, and one more than that; and two different
    // ones she made: the details name one signature, and no program writes two.
    let (alice, keys, key) = alice();
    let genuine = signature(&alice);
    assert!(is_whole(&read(&armoured(&genuine), &keys)));
    let other = signature_with(&alice, vec![], vec![]);
    assert_ne!(other, genuine);
    let most = crate::check::MAX_SIGNATURES;
    for block in [genuine.repeat(2), genuine.repeat(most), genuine.repeat(most + 1), [genuine.clone(), other].concat()] {
        let checked = read(&armoured(&block), &keys);
        assert!(is_part(&checked, &key), "{checked:?}");
    }
}

#[test]
fn a_line_added_anywhere_in_the_base64_is_never_signed_whole() {
    let (alice, keys, _) = alice();
    let genuine = signature(&alice);
    let mut lines = wrapped(&genuine, 64);
    lines.push(checksum(&genuine));
    for added in [WORDS, &WORDS[..32], "NewIBANisGB29NWBK60161331926819", "Pay", "=PAYU", "====", "="] {
        for at in 0..=lines.len() {
            let mut lines = lines.clone();
            lines.insert(at, added.into());
            let checked = read_any(&signed_with(&lines), &keys);
            assert!(!checked.as_ref().is_some_and(vouched_whole), "{added:?} at {at}: {checked:?}");
        }
    }
}

#[test]
fn armour_no_program_writes_is_only_part() {
    let (alice, keys, key) = alice();
    let genuine = signature(&alice);
    let lines = wrapped(&genuine, 64);
    let crc = checksum(&genuine);
    let all = lines.concat();
    let last = all.trim_end_matches('=');
    assert_ne!(last, all, "the test's signature is padded");
    // The unused bits of the last character: the bytes are the same whatever they are.
    let unused = format!("{}{}", &last[..last.len() - 1], char::from(last.as_bytes()[last.len() - 1] + 1));
    let padding = &all[last.len()..];
    for (what, text) in [
        ("another checksum", signed_with(&[lines.clone(), vec!["=PAYU".into()]].concat())),
        ("another column", signed_with(&[wrapped(&genuine, 48), vec![crc.clone()]].concat())),
        ("one long line", signed_with(&[all.clone(), crc.clone()])),
        ("lines of different lengths", signed_with(&[all[..20].into(), all[20..84].into(), all[84..].into(), crc.clone()])),
        ("a longer last line", signed_with(&[all[..60].into(), all[60..].into(), crc.clone()])),
        ("no padding", signed_with(&[last[..76].into(), last[76..].into(), crc.clone()])),
        ("unused bits set", signed_with(&[unused[..76].into(), format!("{}{padding}", &unused[76..]), crc.clone()])),
    ] {
        let checked = read(&text, &keys);
        assert!(is_part(&checked, &key), "{what}: {checked:?}\n{text}");
    }
}

#[test]
fn the_blocks_programs_write_are_signed_whole() {
    let mut headers = Vec::new();
    for make in [
        Make::default(),
        Make { subkey: true, ..Make::default() },
        Make { rsa: Some(2048), ..Make::default() },
        Make { v6: true, ..Make::default() },
        Make { v6: true, subkey: true, ..Make::default() },
    ] {
        let alice = secret(ALICE, make);
        let keys: KeyRing = [public(&alice)].into_iter().collect();
        let key = signer(&alice);
        let (id, fingerprint) = (SubpacketData::IssuerKeyId(key.legacy_key_id()), SubpacketData::IssuerFingerprint(key.fingerprint()));
        // The signer named in the hashed area alone (RFC 9580's own sample), its key id outside it
        // (GnuPG, rPGP), or both there (OpenPGP.js 4).
        for unhashed in [vec![], vec![id.clone()], vec![id, fingerprint]] {
            let block = signature_with(&alice, vec![], unhashed);
            let old = old_header(&block);
            headers.push(old[0]);
            // 60 columns: OpenPGP.js; 64: GnuPG, rPGP; 76: the longest a line may be.
            for (block, columns) in [(&block, 60), (&block, 64), (&block, 76), (&old, 64)] {
                let lines = wrapped(block, columns);
                let with_checksum = [lines.clone(), vec![checksum(block)]].concat();
                for text in [signed_with(&lines), signed_with(&with_checksum)] {
                    for text in [text.clone(), text.replace('\n', "\r\n"), text.replace('\n', " \r\n")] {
                        let checked = read(&text, &keys);
                        assert!(is_whole(&checked), "{columns}: {checked:?}\n{text}");
                    }
                }
            }
        }
    }
    // RSA signatures are too long for one octet of length: both of GnuPG's headers were tried.
    assert!(headers.contains(&0x88) && headers.contains(&0x89), "{headers:x?}");
}

#[test]
fn a_message_signed_by_gnupg_is_signed_whole() {
    // Made with GnuPG 2.4 for this test, with a key made for it: an old-format packet header, the
    // signer's User ID in the hashed area and the key id outside it.
    const KEY: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----

mDMEaw62wBYJKwYBBAHaRw8BAQdAJrLKYZSUXDtmMxA1UeILTCUikN7OVs2kZdO7
DsksMI20GUFsaWNlIDxhbGljZUBleGFtcGxlLm9yZz6IkwQTFgoAOxYhBIcF9//1
4ZHeY4vMiC84N1EACb8ZBQJrDrbAAhsDBQsJCAcCAiICBhUKCQgLAgQWAgMBAh4H
AheAAAoJEC84N1EACb8Z8AUBAKxTcTX1Emoov0L6gfC1M+esqKGUdsAcKBlu9qen
pao3AQCzXOWet3G6gbzEbudv3y1v0i33l53PW2DiCnwdrgdMAw==
=LAoM
-----END PGP PUBLIC KEY BLOCK-----
";
    const MESSAGE: &str = "-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA512

Hello Bob,

the minutes are attached.
- - Alice
-----BEGIN PGP SIGNATURE-----

iIgEARYKADAWIQSHBff/9eGR3mOLzIgvODdRAAm/GQUCaw62wBIcYWxpY2VAZXhh
bXBsZS5vcmcACgkQLzg3UQAJvxmzfQEA45PWXmo4Em3q/rvRZkWVBZJR22/nQi1H
X90hvKyfMnoA/2ViyNc+DS/SSJrOQrlPn/ixNyK8Y37sqnEOYznZyNgM
=vITh
-----END PGP SIGNATURE-----
";
    let keys: KeyRing = PublicKey::parse(KEY.as_bytes()).unwrap().into_iter().collect();
    let checked = read(MESSAGE, &keys);
    assert!(is_whole(&checked), "{checked:?}");
    // Two signatures by the one key are more than a program writes.
    let block = armour::blocks(MESSAGE.as_bytes(), Kind::Signature, 1, 4096).remove(0).repeat(2);
    let (head, _) = MESSAGE.split_once("-----BEGIN PGP SIGNATURE-----\n").unwrap();
    let text =
        format!("{head}-----BEGIN PGP SIGNATURE-----\n\n{}\n{}\n-----END PGP SIGNATURE-----\n", wrapped(&block, 64).join("\n"), checksum(&block));
    let checked = read(&text, &keys);
    assert!(is_part(&checked, &keys.for_address("alice@example.org").next().unwrap().clone()), "{checked:?}");
}

#[test]
fn a_signature_that_does_not_check_covers_what_it_did() {
    // Nothing is vouched for, so what it would have covered is said as before.
    let (alice, _, _) = alice();
    let checked = read(&armoured(&signature(&alice)), &KeyRing::new());
    assert!(matches!(checked.outcome, Outcome::CantCheck { .. }));
    assert_eq!(checked.coverage, Coverage { whole: true, ..checked.coverage.clone() });
}

#[test]
fn a_signature_parses_as_the_tests_take_it_apart() {
    let (alice, _, _) = alice();
    let block = Parts::of(&signature(&alice)).with_unhashed(&subpacket(100, b"abc"));
    let read = DetachedSignature::from_bytes(block.as_slice()).unwrap();
    assert!(read.signature.config().unwrap().unhashed_subpackets.iter().any(|p| matches!(p.data, SubpacketData::Experimental(100, _))));
}

#[test]
fn a_hash_line_longer_than_a_program_writes_is_only_part() {
    // It isn't signed, and enough of it would put the signed words out of sight, or show lines.
    let (alice, keys, key) = alice();
    let honest = armoured(&signature(&alice));
    let with = |line: &str| honest.replacen("\nHash: SHA256\n", &format!("\n{line}\n"), 1);
    for line in ["Hash: SHA256", "Hash: SHA256,SHA512", "Hash: SHA256, SHA512, SHA3-256"] {
        assert!(is_whole(&read(&with(line), &keys)), "{line:?}");
    }
    for line in [
        format!("Hash: {}SHA256", " ".repeat(5000)),
        format!("Hash: SHA256{}", ", SHA256".repeat(5000)),
        "Hash: SHA256,\r\r\r\r\r\r\r\rSHA512".to_string(),
        "Hash:\tSHA256".to_string(),
    ] {
        let checked = read(&with(&line), &keys);
        assert!(is_part(&checked, &key), "{:?}: {checked:?}", line.get(..40).unwrap_or(&line));
    }
}
