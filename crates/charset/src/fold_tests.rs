// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A character that a fold cut in two is found, and made whole before the fold; nothing else moves.

use std::borrow::Cow;

use proptest::prelude::*;

use super::{Reading, mended, reading, split_character};

#[test]
fn the_bytes_that_finish_a_cut_character_are_counted() {
    assert_eq!(split_character(b"Zo\xc3", b"\xab Ng"), 1);
    assert_eq!(split_character(b"\xe6\x9d", b"\xb1\xe4\xba\xac"), 1);
    assert_eq!(split_character(b"\xe6", b"\x9d\xb1"), 2);
    let cuts: [(usize, &[u8]); 3] = [(1, b"\x9f\x8e\x89"), (2, b"\x8e\x89"), (3, b"\x89")];
    for (cut, rest) in cuts {
        assert_eq!(split_character(&b"Party \xf0\x9f\x8e"[..6 + cut], rest), rest.len(), "{cut}");
    }
    // A line that holds less than the rest of the character: it goes on after the next fold, and
    // the folds it goes on across count too (an empty line among them).
    assert_eq!(split_character(b"\xf0", b"\x9f\r\n \x8e\x89"), 6);
    assert_eq!(split_character(b"\xf0", b"\x9f\n\t\x8e\r \x89 time"), 7);
    assert_eq!(split_character(b"\xc3", b"\r\n \xab"), 4);
    // Nothing cut, or no end for it.
    let whole: &[(&[u8], &[u8])] = &[
        (b"Zo\xc3\xab", b"\xab"),
        (b"Zo", b"\xab"),
        (b"", b"\xab"),
        (b"Zo\xc3", b""),
        (b"Zo\xc3", b"Ng"),
        (b"Zo\xe6\x9d", b"\r\n"),
        // A line break that isn't a fold, a fold's white space that isn't all of it, no end.
        (b"\xf0", b"\x9f\r\n\x8e\x89"),
        (b"\xf0", b"\x9f\r\n  \x8e\x89"),
        (b"\xf0", b"\x9f\r\n \x8e"),
        (b"\x9f\x8e\x89", b"\x89"),
        // Not a first byte UTF-8 has, or an end that makes no character it allows: an overlong
        // form, a surrogate, past U+10FFFF.
        (b"\xc0", b"\x80"),
        (b"\xe0", b"\x80\x80"),
        (b"\xed", b"\xa0\x80"),
        (b"\xf4", b"\x90\x80\x80"),
        (b"\xff", b"\x80"),
    ];
    for (before, after) in whole {
        assert_eq!(split_character(before, after), 0, "{before:?} {after:?}");
    }
}

#[test]
fn a_cut_character_comes_together_before_its_fold() {
    let mend = |bytes: &[u8]| mended(bytes).into_owned();
    assert_eq!(mend(b"SUMMARY:Zo\xc3\r\n \xab Ng\r\n"), b"SUMMARY:Zo\xc3\xab\r\n  Ng\r\n");
    assert_eq!(mend(b"A:\xf0\x9f\n\t\x8e\x89!\rB:\xc3\r \xa9"), b"A:\xf0\x9f\x8e\x89\n\t!\rB:\xc3\xa9\r ");
    // A line whose start went up, and that ends in a cut character of its own.
    assert_eq!(mend(b"X:\xc3\r\n \xabcd\xc3\r\n \xbc"), b"X:\xc3\xab\r\n cd\xc3\xbc\r\n ");
    assert_eq!(mend(b"X:\xc3\r\n \xab\xc3\r\n \xbc"), b"X:\xc3\xab\r\n \xc3\xbc\r\n ");
    // A character that goes on across more folds than one, an empty line among them: all of it
    // comes up before the first fold, and the folds stay, one after the other.
    assert_eq!(mend(b"SUMMARY:\xf0\r\n \x9f\r\n \x8e\x89"), b"SUMMARY:\xf0\x9f\x8e\x89\r\n \r\n ");
    assert_eq!(mend(b"A:\xf0\n \x9f\r\n\t\r\n \x8e\r \x89!"), b"A:\xf0\x9f\x8e\x89\n \r\n\t\r\n \r !");
    assert_eq!(mend(b"X:\xf0\r\n \x9f\r\n \x8e\x89\xc3\r\n \xa9"), b"X:\xf0\x9f\x8e\x89\r\n \r\n \xc3\xa9\r\n ");
    // Nothing to do: the same bytes, not a copy.
    let alone: [&[u8]; 9] = [
        b"SUMMARY:Zo\xc3\xab\r\n  Ng\r\n",
        b"",
        b"\r\n \r\n",
        b"X:\xc3\r\nY:\xab",
        b"X:\xc3\r\n  \xab",
        b"X:\xc3\r\n\xab",
        b"X:\xc3",
        b"X:\xf0\r\n \x9f\r\nY:\x8e\x89",
        b"X:\xf0\r\n \x9f\r\n \x8e",
    ];
    for same in alone {
        assert!(matches!(mended(same), Cow::Borrowed(b) if b == same), "{same:?}");
    }
}

#[test]
fn a_set_is_read_as_decode_reads_it() {
    let sets = [
        ("", Reading::Guessed),
        (" US-ASCII ", Reading::Guessed),
        ("'us-ascii'", Reading::Guessed),
        ("ascii", Reading::Guessed),
        ("ANSI_X3.4-1968", Reading::Guessed),
        ("iso646-us", Reading::Guessed),
        ("utf-8", Reading::Utf8),
        ("UTF8", Reading::Utf8),
        ("\"utf-8\"", Reading::Utf8),
        ("unicode-1-1-utf-8", Reading::Utf8),
        ("unicode11utf8", Reading::Utf8),
        ("unicode20utf8", Reading::Utf8),
        ("x-unicode20utf8", Reading::Utf8),
        // Read as UTF-8 for want of anything better.
        ("x-unknown", Reading::Utf8),
        ("iso-2022-kr", Reading::Utf8),
        ("windows-1252", Reading::Other),
        ("iso-8859-1", Reading::Other),
        ("latin-1", Reading::Other),
        ("cp-1250", Reading::Other),
        ("shift_jis", Reading::Other),
        ("gb18030", Reading::Other),
        ("utf-16", Reading::Other),
        ("utf-16be", Reading::Other),
    ];
    for (label, read) in sets {
        assert_eq!(reading(label), read, "{label:?}");
        // What `decode` makes of a UTF-8 character and a byte UTF-8 has no place for, and of the
        // character alone.
        let (mixed, alone) = (crate::decode(b"\xc3\xa9\xff", label), crate::decode(b"\xc3\xa9", label));
        let as_utf8 = mixed == "\u{e9}\u{fffd}";
        let guessed = mixed == "\u{c3}\u{a9}\u{ff}" && alone == "\u{e9}";
        assert_eq!((as_utf8, guessed), (read == Reading::Utf8, read == Reading::Guessed), "{label:?}: {mixed:?} {alone:?}");
    }
}

proptest! {
    #[test]
    fn text_folded_at_any_byte_unfolds_to_itself_with_every_line_utf8(
        text in "(\\PC|[aé東🎉 ]){0,200}",
        // Down to a byte a line, so that a character goes on across more folds than one.
        width in 1usize..80,
        fold in prop::sample::select(vec!["\r\n ", "\r\n\t", "\n "]),
    ) {
        // Folded by counting bytes, wherever the characters are.
        let mut folded = Vec::new();
        for (i, piece) in text.as_bytes().chunks(width).enumerate() {
            if i > 0 {
                folded.extend_from_slice(fold.as_bytes());
            }
            folded.extend_from_slice(piece);
        }
        let got = mended(&folded);
        let got = std::str::from_utf8(&got).unwrap();
        // The folds are where they were or a character later, and coming out they leave the text.
        prop_assert_eq!(got.replace(fold, ""), text);
        prop_assert_eq!(got.matches(fold).count(), folded.windows(fold.len()).filter(|w| *w == fold.as_bytes()).count());
    }

    #[test]
    fn text_folded_between_characters_is_left_alone(text in "\\PC*", width in 1usize..80) {
        let mut folded = String::new();
        let mut line = 0;
        for c in text.chars() {
            if line >= width {
                folded.push_str("\r\n ");
                line = 0;
            }
            folded.push(c);
            line += c.len_utf8();
        }
        prop_assert!(matches!(mended(folded.as_bytes()), Cow::Borrowed(_)));
    }

    #[test]
    fn any_bytes_are_mended_without_a_panic_and_lose_nothing(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        let got = mended(&bytes);
        let mut sorted = got.to_vec();
        sorted.sort_unstable();
        let mut want = bytes.clone();
        want.sort_unstable();
        prop_assert_eq!(sorted, want);
    }
}
