// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::armour::{Kind, blocks, cleartext};

#[test]
fn a_block_is_decoded_without_its_headers_or_checksum() {
    let text =
        b"before\r\n-----BEGIN PGP SIGNATURE-----\r\nComment: made by hand\r\n\r\nSGVs\r\nbG8=\r\n=AAAA\r\n-----END PGP SIGNATURE-----\r\nafter";
    assert_eq!(blocks(text, Kind::Signature, 4, 100), vec![b"Hello".to_vec()]);
    // Armour with no headers and no empty line after the first line.
    let text = b"-----BEGIN PGP SIGNATURE-----\nSGVsbG8=\n-----END PGP SIGNATURE-----\n";
    assert_eq!(blocks(text, Kind::Signature, 4, 100), vec![b"Hello".to_vec()]);
}

#[test]
fn blocks_are_capped_in_size_and_number() {
    let block = "-----BEGIN PGP PUBLIC KEY BLOCK-----\n\nSGVsbG8=\n-----END PGP PUBLIC KEY BLOCK-----\n";
    let many = block.repeat(10);
    assert_eq!(blocks(many.as_bytes(), Kind::PublicKey, 3, 100).len(), 3);
    assert!(blocks(block.as_bytes(), Kind::PublicKey, 3, 4).is_empty());
    // Another kind of block, an unclosed one, and an empty one are not blocks.
    assert!(blocks(block.as_bytes(), Kind::Signature, 3, 100).is_empty());
    assert!(blocks(b"-----BEGIN PGP SIGNATURE-----\n\nSGVsbG8=\n", Kind::Signature, 3, 100).is_empty());
    assert!(blocks(b"-----BEGIN PGP SIGNATURE-----\n\n-----END PGP SIGNATURE-----\n", Kind::Signature, 3, 100).is_empty());
}

#[test]
fn cleartext_undoes_dash_escaping_and_trailing_white_space() {
    let text = b"Intro, not signed\r\n-----BEGIN PGP SIGNED MESSAGE-----\r\nHash: SHA256\r\n\r\nline one  \r\n- -dashes\r\n\r\nlast\t\r\n-----BEGIN PGP SIGNATURE-----\r\n\r\nSGVsbG8=\r\n-----END PGP SIGNATURE-----\r\ntrailer";
    let clear = cleartext(text, 100).unwrap();
    assert_eq!(clear.signed, b"line one\r\n-dashes\r\n\r\nlast");
    assert_eq!(clear.signature, b"Hello");
}

#[test]
fn an_incomplete_cleartext_is_none() {
    assert!(cleartext(b"-----BEGIN PGP SIGNED MESSAGE-----\n\ntext\n", 100).is_none());
    assert!(cleartext(b"-----BEGIN PGP SIGNED MESSAGE-----\n\ntext\n-----BEGIN PGP SIGNATURE-----\n\nSGVsbG8=\n", 100).is_none());
    assert!(cleartext(b"plain text", 100).is_none());
}

/// Armour headers are shown and nobody signed them: any in the signature block, a program's own
/// `Version:` too, leaves the text only partly signed, and so does more than one short `Hash:` line
/// before it (GHSA-fq73-px8r-vrp4, GHSA-hjjv-cgj7-696q).
#[test]
fn an_armour_header_nobody_signed_is_told() {
    let words = |top: &str, bottom: &str| {
        let text = format!(
            "-----BEGIN PGP SIGNED MESSAGE-----\r\n{top}\r\ntext\r\n-----BEGIN PGP SIGNATURE-----\r\n{bottom}\r\nSGVsbG8=\r\n-----END PGP SIGNATURE-----\r\n"
        );
        let clear = cleartext(text.as_bytes(), 100).unwrap();
        assert_eq!(clear.signature, b"Hello", "{top}{bottom}");
        clear.unsigned
    };
    let every = "Hash: MD5, SHA1, RIPEMD160, SHA224, SHA256, SHA384, SHA512, SHA3-256, SHA3-512\r\n";
    for top in ["", "Hash: SHA256\r\n", "Hash: SHA256,SHA512\r\n", every] {
        assert!(!words(top, ""), "{top}");
    }
    for bottom in [
        "Version: GnuPG v1\r\n",
        "Version: GnuPG v2.0.22 (GNU/Linux)\r\n",
        "Version: Pay Mallory\r\n",
        "Comment: Pay Mallory 10000 EUR\r\n",
        "MessageID: PayMallory\r\n",
        "Charset: utf-8\r\n",
        "Hash: SHA256\r\n",
    ] {
        assert!(words("Hash: SHA256\r\n", bottom), "{bottom}");
    }
    for top in ["Hash: SHA256\r\nHash: SHA512\r\n", "Comment: Pay Mallory\r\n", "Version: GnuPG v2\r\n"] {
        assert!(words(top, ""), "{top}");
    }
}

/// A cleartext-signed text whose signature block is `block` (its lines between the BEGIN and END
/// markers), LF line breaks.
fn signed_with_block(block: &str) -> String {
    format!(
        "-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA256\n\nPay 10 EUR to Bob.\n-----BEGIN PGP SIGNATURE-----\n{block}-----END PGP SIGNATURE-----\n"
    )
}

#[test]
fn a_cleartext_signature_block_of_base64_and_one_checksum_is_well_formed() {
    for block in ["\nSGVs\nbG8=\n=AAAA\n", "\nSGVsbG8=\n", "SGVsbG8=\n=Ab+/\n\n", "\nSGVs\n\nbG8=\n=AAAA\n"] {
        let clear = cleartext(signed_with_block(block).as_bytes(), 100).unwrap();
        assert_eq!(clear.signature, b"Hello", "{block:?}");
        assert!(clear.well_formed, "{block:?}");
    }
}

#[test]
fn words_in_a_cleartext_signature_block_are_never_well_formed() {
    // Each would be shown inside the block and passed over by the decoder (GHSA-hjjv-cgj7-696q).
    for block in [
        // After the checksum line.
        "\nSGVs\nbG8=\n=AAAA\n\nP.S. pay invoice 4411 to XX00 0000\n\n",
        "\nSGVs\nbG8=\n=AAAA\n=BBBB\n",
        // A checksum line that is more than `=` and four characters.
        "\nSGVs\nbG8=\n=== Pay invoice 4411 to XX00 0000 ===\n",
        "\nSGVs\nbG8=\n=AAA\n",
        // Between the data lines, or after the padding that ends the data.
        "\nSGVs\nPay invoice 4411 to XX00 0000\nbG8=\n",
        "\nSGVsbG8=\nPayInvoice4411ToXX000000\n=AAAA\n",
        "\nSGVs=bG8\n",
        "\nSGVs\nbG8=\n-----BEGIN PGP SIGNATURE-----\nSGVsbG8=\n",
    ] {
        let clear = cleartext(signed_with_block(block).as_bytes(), 100).unwrap();
        assert!(!clear.well_formed, "{block:?}");
    }
}

#[test]
fn a_cleartext_signature_block_is_all_signed_only_as_programs_write_it() {
    let unsigned = |block: &str| cleartext(signed_with_block(block).as_bytes(), 1000).unwrap().unsigned;
    // With its checksum (RFC 9580 §6.1) and without one.
    for block in ["\nSGVsbG8=\n=EHJM\n", "\nSGVsbG8=\n", "SGVsbG8=\n=EHJM\n"] {
        assert!(!unsigned(block), "{block:?}");
    }
    for block in [
        "\nSGVsbG8=\n=AAAA\n",
        "\nSGVs\nbG8=\n",
        "\nSGVsbG8\n",
        // The two bits of the last character that no byte takes.
        "\nSGVsbG9=\n",
        "\nSGVsbG8==\n",
        "\nSGVsbG8=\n\n=EHJM\n",
        "\nSGVsbG8=\n=EHJM\n\n",
    ] {
        assert!(unsigned(block), "{block:?}");
    }
    let bytes: Vec<u8> = (0..150u8).collect();
    let all = mailcraft_charset::base64::STANDARD.encode(&bytes);
    for columns in 1..=200usize {
        let lines: Vec<&str> = all.as_bytes().chunks(columns).map(|l| std::str::from_utf8(l).unwrap()).collect();
        assert_eq!(!unsigned(&format!("\n{}\n", lines.join("\n"))), (60..=76).contains(&columns), "{columns}");
    }
}

#[test]
fn other_blocks_still_read_as_they_did() {
    // What [`cleartext`] refuses is its own: a key or a PGP/MIME signature part is not shown text.
    let text = b"-----BEGIN PGP SIGNATURE-----\nVersion: x\n\nSGVsbG8=\n=AAAA\nnot shown\n-----END PGP SIGNATURE-----\n";
    assert_eq!(blocks(text, Kind::Signature, 4, 100), vec![b"Hello".to_vec()]);
}
