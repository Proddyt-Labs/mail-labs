// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pieces of one text joined to be read together (#2397).

use super::*;

fn joined(pieces: &[&[u8]], label: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    for piece in pieces {
        append(&mut bytes, piece, label);
    }
    bytes
}

#[test]
fn iso_2022_jp_pieces_lose_the_escape_between_them() {
    // 日 + 本, each piece back in ASCII at its end, as an encoded-word must be (RFC 2047 section 3).
    let pieces: [&[u8]; 2] = [b"\x1B$BF|\x1B(B", b"\x1B$BK\\\x1B(B"];
    assert_eq!(decode(&pieces.concat(), "iso-2022-jp"), "日\u{fffd}本");
    for label in ["iso-2022-jp", "ISO-2022-JP", "csISO2022JP", " \"iso-2022-jp\" "] {
        let bytes = joined(&pieces, label);
        assert_eq!(bytes, b"\x1B$BF|\x1B$BK\\\x1B(B", "{label}");
        assert_eq!(decode(&bytes, label), "日本", "{label}");
    }
    // Whichever escape sequences meet; each opening one with text it can read.
    let escapes: [(&[u8], &[u8]); 5] = [(b"\x1B(B", b"x"), (b"\x1B(J", b"x"), (b"\x1B(I", b"1"), (b"\x1B$@", b"F|"), (b"\x1B$B", b"F|")];
    for (end, _) in escapes {
        for (start, text) in escapes {
            let bytes = joined(&[&[b"\x1B$BF|", end].concat(), &[start, text].concat()], "iso-2022-jp");
            assert_eq!(bytes, [b"\x1B$BF|", start, text].concat());
            assert!(!decode(&bytes, "iso-2022-jp").contains('\u{fffd}'), "{bytes:?}");
        }
    }
}

#[test]
fn only_an_escape_that_meets_an_escape_goes() {
    // Text after the closing escape sequence: nothing is dropped.
    assert_eq!(joined(&[b"\x1B$BF|\x1B(B", b"ab"], "iso-2022-jp"), b"\x1B$BF|\x1B(Bab");
    // A piece cut before going back to ASCII (an encoded-word must not be, RFC 2047 section 3) still reads whole.
    assert_eq!(decode(&joined(&[b"\x1B$BF|", b"K\\\x1B(B"], "iso-2022-jp"), "iso-2022-jp"), "日本");
    // Something after ESC that is no escape sequence of the set.
    assert_eq!(joined(&[b"\x1B$BF|\x1B(B", b"\x1B(Zx"], "iso-2022-jp"), b"\x1B$BF|\x1B(B\x1B(Zx");
    // Short pieces, and empty ones.
    assert_eq!(joined(&[b"(B", b"\x1B$B"], "iso-2022-jp"), b"(B\x1B$B");
    assert_eq!(joined(&[b"", b"\x1B$B", b""], "iso-2022-jp"), b"\x1B$B");
}

#[test]
fn other_sets_are_joined_as_they_are() {
    let pieces: [&[u8]; 2] = [b"a\x1B(B", b"\x1B$Bb"];
    for label in ["utf-8", "us-ascii", "", "shift_jis", "euc-jp", "iso-2022-kr", "x-unknown"] {
        assert_eq!(joined(&pieces, label), pieces.concat(), "{label}");
    }
    // A UTF-8 character cut between two pieces.
    assert_eq!(decode(&joined(&[b"caf\xC3", b"\xA9"], "utf-8"), "utf-8"), "café");
}
