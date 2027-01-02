// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which character sets read ASCII bytes as ASCII (GHSA-pmw2-38rr-fqq9): an inline signature is
//! looked for only in a text whose lines are the lines it shows.

use crate::{decode, keeps_ascii};

#[test]
fn ascii_is_kept_by_the_usual_sets_and_not_by_utf16_or_iso2022jp() {
    for label in ["", "us-ascii", "UTF-8", "\"utf-8\"", "iso-8859-1", "latin-2", "windows-1252", "koi8-r", "shift_jis", "gbk", "big5", "x-unknown"] {
        assert!(keeps_ascii(label), "{label}");
    }
    for label in ["utf-16", "UTF-16LE", "utf-16be", "iso-2022-jp"] {
        assert!(!keeps_ascii(label), "{label}");
    }
    // What that means: in UTF-16 the bytes of a line are not that line.
    assert_ne!(decode(b"-----BEGIN PGP SIGNED MESSAGE-----\n", "utf-16le"), "-----BEGIN PGP SIGNED MESSAGE-----\n");
}
