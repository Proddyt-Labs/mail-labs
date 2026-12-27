// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bytes to text, for the character sets mail and contact files still arrive in: one decoder for
//! `mailcraft-mime` (bodies, encoded words, RFC 2231 parameters) and `mailcraft-vcard` (vCard
//! 2.1's `CHARSET=`), so that both read a set the same way. [`fold`] finds a UTF-8 character
//! that an iCalendar or vCard line was folded in the middle of, for the readers of those files.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod base64;
pub mod fold;

use encoding_rs::{Encoding, ISO_2022_JP, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

/// Text from bytes in a named character set.
///
/// Knows every character set of the WHATWG Encoding Standard by any of its names (UTF-8, the
/// Windows and ISO-8859 sets, KOI8, Shift_JIS, EUC-JP, ISO-2022-JP, GBK, Big5, EUC-KR, UTF-16…),
/// as a browser does. ISO-8859-1 is read as Windows-1252, its superset, because mail that says
/// Latin-1 very often holds curly quotes and euro signs (the standard does the same). A missing
/// name, or US-ASCII with bytes above 0x7F, is guessed with [`guess`]. A name the standard doesn't
/// know, or one it reads as "replacement" (ISO-2022-KR, HZ…), is read as UTF-8, with U+FFFD for
/// what doesn't fit.
pub fn decode(bytes: &[u8], label: &str) -> String {
    let label = normalised(label);
    if guessed(&label) {
        return guess(bytes);
    }
    let encoding = encoding(&label).unwrap_or(UTF_8);
    // ASCII reads the same in every set that keeps it; UTF-16 and ISO-2022-JP don't.
    if bytes.is_ascii() && encoding.is_ascii_compatible() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    if encoding == UTF_16LE || encoding == UTF_16BE {
        // "UTF-16" names no byte order (it is read as little-endian): a byte order mark says which.
        return encoding.decode(bytes).0.into_owned();
    }
    // Elsewhere a byte order mark is text like any other (the reader drops one that opens a body).
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// Whether the lines and markers found in the bytes of a text in the set named `label` are the
/// lines and markers [`decode`] shows of it: true of every set but UTF-16 and ISO-2022-JP (and of
/// a name it doesn't know, or none, which it reads as UTF-8 or guesses). In such a set a line end
/// and `-` are never part of another character. A byte from 0x30 to 0x7E can be (a later byte of a
/// Shift_JIS, GBK/GB18030, Big5 or EUC-KR character), but only straight after a byte above 0x7F,
/// so a line of ASCII alone still reads as itself.
pub fn keeps_ascii(label: &str) -> bool {
    let label = normalised(label);
    guessed(&label) || encoding(&label).unwrap_or(UTF_8).is_ascii_compatible()
}

/// A name as [`decode`] reads it: without quotes and the white space around it, in lower case.
fn normalised(label: &str) -> String {
    label.trim().trim_matches(['"', '\'']).trim().to_ascii_lowercase()
}

/// Whether [`decode`] guesses the set of bytes under this name ([`normalised`]): none, or US-ASCII,
/// which bytes above 0x7F can't be.
fn guessed(label: &str) -> bool {
    matches!(label, "" | "us-ascii" | "ascii" | "ansi_x3.4-1968" | "iso646-us")
}

/// Adds the bytes of one more piece of a text to those of the pieces before it, all in the
/// character set `label`, to be read as one with [`decode`]. Mail cuts text into pieces (RFC 2047
/// encoded-words, RFC 2231 continuations), and a character cut between two of them comes out
/// whole only when they are read together.
///
/// An ISO-2022-JP encoded-word ends back in ASCII (RFC 2047 section 3), and senders close RFC 2231
/// pieces the same way, so where the cut falls inside Japanese text the next piece opens with an
/// escape sequence straight after the one that closed the piece before. The standard reads two
/// escape sequences in a row as an error, a U+FFFD between the pieces (#2397); the first of the
/// two changes nothing, so it is left out. Every other set, and every other byte, is joined as
/// it is.
pub fn append(bytes: &mut Vec<u8>, more: &[u8], label: &str) {
    if let Some(end) = bytes.len().checked_sub(3)
        && bytes.get(end..).is_some_and(is_iso_2022_jp_escape)
        && more.get(..3).is_some_and(is_iso_2022_jp_escape)
        && encoding(&normalised(label)) == Some(ISO_2022_JP)
    {
        bytes.truncate(end);
    }
    bytes.extend_from_slice(more);
}

/// Whether three bytes are an escape sequence of ISO-2022-JP: to ASCII, JIS X 0201 Roman or
/// Katakana, or JIS X 0208.
fn is_iso_2022_jp_escape(b: &[u8]) -> bool {
    matches!(b, b"\x1B(B" | b"\x1B(J" | b"\x1B(I" | b"\x1B$@" | b"\x1B$B")
}

/// The character set a name means: the standard's own names, and a few more that mail uses.
/// None for a name it doesn't know and for its "replacement" sets.
fn encoding(label: &str) -> Option<&'static Encoding> {
    let label = match label {
        "latin-1" => "latin1",
        "latin9" | "latin-9" => "iso-8859-15",
        "latin-2" => "latin2",
        "cp-1250" => "windows-1250",
        "cp-1252" => "windows-1252",
        other => other,
    };
    Encoding::for_label_no_replacement(label.as_bytes())
}

/// Text from bytes that don't say what they are: UTF-8 when they are valid UTF-8, else Windows-1252.
pub fn guess(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

#[cfg(test)]
mod append_tests;
#[cfg(test)]
mod keeps_ascii_tests;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_and_ascii() {
        assert_eq!(decode("héllo €".as_bytes(), "UTF-8"), "héllo €");
        assert_eq!(decode("héllo".as_bytes(), "utf8"), "héllo");
        assert_eq!(decode(b"plain", "x-unknown"), "plain");
        assert_eq!(decode(b"a\xFFb", "utf-8"), "a\u{fffd}b");
        assert_eq!(decode(b"", "utf-8"), "");
    }

    #[test]
    fn latin1_is_read_as_windows_1252() {
        assert_eq!(decode(b"caf\xE9 \xA4", "ISO-8859-1"), "café ¤");
        assert_eq!(decode(b"\x93hi\x94 \x80 \x85 \x99", "iso-8859-1"), "“hi” € … ™");
        assert_eq!(decode(b"\x93hi\x94 \x80", "\"Windows-1252\""), "“hi” €");
        assert_eq!(decode(b"\x81\x8D\x8F\x90\x9D", "cp1252"), "\u{81}\u{8d}\u{8f}\u{90}\u{9d}");
        // Every byte gives a character.
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode(&all, "windows-1252").chars().count(), 256);
    }

    #[test]
    fn latin9_has_the_euro() {
        assert_eq!(decode(b"\xA4 \xBC\xBD \xE9 \xA6\xA8\xB4\xB8\xBE", "ISO-8859-15"), "€ Œœ é ŠšŽžŸ");
        assert_eq!(decode(b"\x80", "latin9"), "\u{80}");
    }

    #[test]
    fn unlabelled_bytes_are_guessed() {
        assert_eq!(decode("naïve".as_bytes(), ""), "naïve");
        assert_eq!(decode(b"na\xEFve", ""), "naïve");
        assert_eq!(decode(b"na\xEFve", "us-ascii"), "naïve");
        assert_eq!(guess(b"\xE2\x82\xAC"), "€");
        assert_eq!(guess(b"\xE2\x82"), "\u{e2}\u{201a}");
    }

    #[test]
    fn unknown_charsets_fall_back_to_lossy_utf8() {
        assert_eq!(decode("grüße".as_bytes(), "x-unknown"), "grüße");
        assert_eq!(decode(b"\xC0\xC1", "x-unknown"), "\u{fffd}\u{fffd}");
        // The standard's "replacement" sets are read the same way.
        assert_eq!(decode("grüße".as_bytes(), "iso-2022-kr"), "grüße");
        assert_eq!(decode(b"a\xFFb", "hz-gb-2312"), "a\u{fffd}b");
    }

    #[test]
    fn central_european_sets() {
        // #178: windows-1250 and iso-8859-2 were read as UTF-8, every letter past ASCII a box.
        assert_eq!(decode(b"Gvo\x9E\xF0e we\x92ve \x96 \x8E\x9A\xE8\xE6", "windows-1250"), "Gvožđe we’ve – Žščć");
        assert_eq!(decode(b"Gvo\x9E\xF0e", "cp1250"), "Gvožđe");
        assert_eq!(decode(b"Gvo\xBE\xF0e \xAE\xB9\xE8\xE6", "ISO-8859-2"), "Gvožđe Žščć");
        assert_eq!(decode(b"\xBE", "latin2"), "ž");
        let all: Vec<u8> = (0..=255).collect();
        for label in ["windows-1250", "iso-8859-2"] {
            let text = decode(&all, label);
            assert_eq!(text.chars().count(), 256, "{label}");
            assert!(!text.contains('\u{fffd}'), "{label}");
        }
    }

    #[test]
    fn other_sets_of_the_standard() {
        assert_eq!(decode(b"\xD0\xD2\xC9\xD7\xC5\xD4", "koi8-r"), "привет");
        assert_eq!(decode(b"\x93\xFA\x96\x7B", "Shift_JIS"), "日本");
        // ISO-2022-JP is seven-bit, and still not ASCII.
        assert_eq!(decode(b"\x1B$BF|K\\\x1B(B", "iso-2022-jp"), "日本");
        assert_eq!(decode(b"h\0i\0", "utf-16le"), "hi");
        assert_eq!(decode(b"\xFE\xFF\0h\0i", "utf-16"), "hi");
        assert_eq!(decode(b"\xA4", "latin9"), "€");
    }

    proptest::proptest! {
        #[test]
        fn any_bytes_in_any_set_never_panic(bytes in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..256), label in "\\PC{0,24}") {
            let _ = (decode(&bytes, &label), guess(&bytes));
            for label in ["", "utf-16", "utf-16be", "iso-2022-jp", "shift_jis", "gb18030", "big5", "euc-kr", "windows-1250", "iso-8859-2"] {
                let _ = decode(&bytes, label);
            }
        }
    }
}
