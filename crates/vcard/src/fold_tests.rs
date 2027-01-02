// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A character that a line fold splits in two, read from a file's bytes: very simple writers fold
//! at 75 bytes in the middle of a UTF-8 sequence, and RFC 6350 §3.2 says a reader puts the
//! sequence back together.

use std::borrow::Cow;

use mailcraft_model::Contact;
use proptest::prelude::*;

use crate::lines::text_from_bytes;
use crate::{mended, parse, parse_bytes};

/// The one contact of a file.
fn one(bytes: &[u8]) -> Contact {
    let mut got = parse_bytes(bytes);
    assert_eq!(got.len(), 1, "{}", String::from_utf8_lossy(bytes));
    got.remove(0)
}

#[test]
fn a_character_a_fold_splits_is_read_whole() {
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\n\
FN:Zo\xc3\r\n \xab Ng\r\n\
N;CHARSET=UTF-8:M\xc3\r\n \xbcller;J\xc3\xbcrgen;;;\r\n\
NOTE:\xe6\x9d\r\n \xb1\xe4\xba\xac\r\n\
item1.ORG:K\xc3\r\n \xb6ln GmbH\r\n\
TITLE:Caf\xc3\xa9 au lait, cr\xc3\r\n \xa8me br\xc3\xbbl\xc3\xa9e\r\n\
END:VCARD\r\n");
    assert_eq!((c.display_name.as_str(), c.last.as_str(), c.first.as_str()), ("Zoë Ng", "Müller", "Jürgen"));
    assert_eq!(c.notes, "東京");
    assert_eq!(c.company, "Köln GmbH");
    // The rest of the line isn't taken for Windows-1252 because one character on it was cut.
    assert_eq!(c.title, "Café au lait, crème brûlée");
    // A four-byte character cut after each of its first three bytes, folded with a space or a
    // tab, at a CRLF, a bare LF or a CR; vCard 4.0, and a card that names no version.
    for card in [
        &b"BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Party \xf0\r\n \x9f\x8e\x89 time\r\nEND:VCARD\r\n"[..],
        b"BEGIN:VCARD\nVERSION:3.0\nFN:Party \xf0\x9f\n\t\x8e\x89 time\nEND:VCARD\n",
        b"BEGIN:VCARD\rFN:Party \xf0\x9f\x8e\r \x89 time\rEND:VCARD\r",
        b"BEGIN:VCARD\r\nFN:Party \xf0\x9f\x8e\r\n \x89\r\n  time\r\nEND:VCARD",
        // A line that holds less than the rest of the character: it goes on across more folds than
        // one, an empty line among them, with or without a charset.
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Party \xf0\r\n \x9f\r\n \x8e\x89 time\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\nVERSION:4.0\nFN;CHARSET=UTF-8:Party \xf0\n \x9f\n\t\n \x8e\r \x89 time\nEND:VCARD\n",
    ] {
        assert_eq!(one(card).display_name, "Party 🎉 time", "{}", String::from_utf8_lossy(card));
    }
    // One more cut right after the character that went on across folds.
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:\xf0\r\n \x9f\r\n \x8e\x89 Zo\xc3\r\n \xab\r\nEND:VCARD\r\n");
    assert_eq!(c.display_name, "🎉 Zoë");
}

#[test]
fn a_charset_read_as_utf8_has_its_cut_character_read_whole() {
    // US-ASCII with 8-bit bytes is guessed as a value with no charset is, and so is a set that
    // raw 8-bit bytes can't be in; UTF-8 by another of its names, and a set the decoder doesn't
    // know, are read as UTF-8.
    for charset in ["US-ASCII", "UTF-16", "ISO-2022-JP", "unicode-1-1-utf-8", "x-unknown"] {
        let card = [&b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHARSET="[..], charset.as_bytes(), b":Zo\xc3\r\n \xab Ng\r\nEND:VCARD\r\n"].concat();
        assert_eq!(one(&card).display_name, "Zoë Ng", "{charset}");
    }
    // Guessed, a line that isn't UTF-8 anyway stays Windows-1252.
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE;CHARSET=us-ascii:Zo\xeb caf\xc3\r\n \xa9\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "Zoë cafÃ©");
}

#[test]
fn what_no_split_character_explains_is_read_as_before() {
    // vCard 2.1 folds where there is white space, and keeps it: bytes in Windows-1252 that would
    // make a UTF-8 character across such a fold stay as they are.
    let c = one(b"BEGIN:VCARD\r\nVERSION:2.1\r\nNOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "CAFÉ – BAR");
    // A charset of its own, where the same bytes mean two letters.
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE;CHARSET=windows-1250:IVI\xc6\r\n \x8aIMUN\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "IVIĆŠIMUN");
    // Without a charset, a line that isn't UTF-8 anyway is Windows-1252 as before, and so is a
    // line whose last byte would only make a character with the start of a line that isn't.
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE:Zo\xeb caf\xc3\r\n \xa9\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "Zoë cafÃ©");
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE:CAF\xc9\r\n \x96BAR \xe9t\xe9\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "CAFÉ–BAR été");
    // A first byte the next line doesn't finish, or no next line that goes on with it.
    assert_eq!(one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n Ng\r\nEND:VCARD\r\n").display_name, "ZoÃNg");
    assert_eq!(one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHARSET=UTF-8:Zo\xc3\r\n Ng\r\nEND:VCARD\r\n").display_name, "Zo\u{fffd}Ng");
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\nNOTE:\xab\r\nEND:VCARD\r\n");
    assert_eq!((c.display_name.as_str(), c.notes.as_str()), ("ZoÃ", "«"));
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:\xf0\r\n \x9f\r\nNOTE:\x8e\x89\r\nEND:VCARD\r\n");
    assert_eq!((c.display_name.as_str(), c.notes.as_str()), ("ðŸ", "Ž‰"));
    // Guessed, a line the character ends on that isn't UTF-8 anyway stays Windows-1252.
    let c = one(b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE:\xf0\r\n \x9f\r\n \x8e\x89 caf\xe9 x\r\nEND:VCARD\r\n");
    assert_eq!(c.notes, "ðŸŽ‰ café x");
    // Quoted-printable soft line breaks are untouched.
    let c = one(b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN:Zo\xc3\xab\r\nNOTE;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:M=C3=\r\n=BCller\r\nEND:VCARD\r\n");
    assert_eq!((c.display_name.as_str(), c.notes.as_str()), ("Zoë", "Müller"));
}

#[test]
fn a_charset_named_before_a_fold_says_how_a_cut_is_read() {
    // A set of its own, with a fold before the `:` that ends the parameters (in their name, or in
    // a quoted value among them): Windows-1252 bytes that would make a UTF-8 character across
    // the value's fold stay as they are.
    for card in [
        &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHARSET=windows-1252\r\n :\xc3\r\n \xbc\r\nEND:VCARD\r\n"[..],
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHAR\r\n SET=windows-1252:\xc3\r\n \xbc\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\nVERSION:4.0\nFN;TYPE=x;CHARSET=\"windows\n\t-1252\"\n :\xc3\n \n \xbc\nEND:VCARD\n",
    ] {
        assert_eq!(one(card).display_name, "Ã¼", "{}", String::from_utf8_lossy(card));
    }
    // UTF-8 named there, or no set at all: the cut character is read whole.
    for card in [
        &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHARSET=UTF-8\r\n :Zo\xc3\r\n \xab\r\nEND:VCARD\r\n"[..],
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;CHARSET=U\r\n TF-8:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN\r\n :Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
    ] {
        assert_eq!(one(card).display_name, "Zoë", "{}", String::from_utf8_lossy(card));
    }
}

#[test]
fn charset_written_inside_a_quoted_value_is_not_the_propertys() {
    // A `;` (or a `:`) inside double quotes is part of a parameter's value, as `ContentLine::parse`
    // reads it: `CHARSET=` in a quoted TYPE names no set, and the cut character is read whole,
    // with the fold before the `:` that ends the parameters, after it, or no fold at all.
    for card in [
        &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x;CHARSET=windows-1252\"\r\n :Zo\xc3\r\n \xab\r\nEND:VCARD\r\n"[..],
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x;CHARSET=windows-1252\":Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x:y;CHARSET=windows-1252\"\r\n :Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x:y;CHARSET=windows-1252\":Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x;CHARSET=windows-1252\":Zo\xc3\xab\r\nEND:VCARD\r\n",
    ] {
        assert_eq!(one(card).display_name, "Zoë", "{}", String::from_utf8_lossy(card));
    }
    // The property's own set, after a quoted value that names another: Windows-1252 bytes that
    // would make a UTF-8 character across the fold stay as they are.
    for card in [
        &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x;CHARSET=UTF-8\";CHARSET=windows-1252\r\n :\xc3\r\n \xbc\r\nEND:VCARD\r\n"[..],
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN;TYPE=\"x;CHARSET=UTF-8\";CHARSET=windows-1252:\xc3\r\n \xbc\r\nEND:VCARD\r\n",
    ] {
        assert_eq!(one(card).display_name, "Ã¼", "{}", String::from_utf8_lossy(card));
    }
}

#[test]
fn each_card_is_read_in_its_own_version() {
    // A 2.1 card with a card in it (an AGENT) that names no version, and one more card after it
    // that names none: the 2.1 card's fold keeps its white space after the card in it is over,
    // and the folds of the other two cut characters.
    let got = parse_bytes(
        b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN:Ada\r\nAGENT:\r\nBEGIN:VCARD\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n\
NOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n\
BEGIN:VCARD\r\nFN:Bj\xc3\r\n \xb6rk\r\nEND:VCARD\r\n",
    );
    let read: Vec<(&str, &str)> = got.iter().map(|c| (c.display_name.as_str(), c.notes.as_str())).collect();
    assert_eq!(read, [("Ada", "CAFÉ – BAR"), ("Zoë", ""), ("Björk", "")]);
}

#[test]
fn a_card_is_vcard_2_1_where_parse_reads_it_so() {
    // The cut that isn't (vCard 2.1 keeps a fold's white space), after a version that `parse` reads
    // as 2.1: folded, or with a version in a component of the card's own, or in a quoted-printable
    // value, which it doesn't read as the card's.
    let note = b"NOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n";
    for head in [
        &b"BEGIN:VCARD\r\nVERSION:\r\n 2.1\r\n"[..],
        b"BEGIN:VCARD\r\nVERSION:2\r\n .1\r\n",
        b"BEGIN:VCARD\r\nVERSION:2.1\r\nBEGIN:X-THING\r\nVERSION:3.0\r\nEND:X-THING\r\n",
        b"BEGIN:VCARD\r\nVERSION:2.1\r\nX-NOTE;ENCODING=QUOTED-PRINTABLE:a=\r\nVERSION:3.0\r\n",
    ] {
        let card = [head, note].concat();
        assert_eq!(one(&card).notes, "CAFÉ – BAR", "{}", String::from_utf8_lossy(&card));
    }
    // And a card it doesn't read as 2.1, though a 2.1 is written in it.
    let c = one(b"BEGIN:VCARD\r\nBEGIN:X-THING\r\nVERSION:2.1\r\nEND:X-THING\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n");
    assert_eq!(c.display_name, "Zoë");
}

#[test]
fn a_cards_bytes_are_mended_where_parse_bytes_reads_them_whole() {
    // Moved: a character cut in a 3.0 card (after a byte order mark too, which stays), one that
    // goes on across two folds in a 4.0 card, and the 3.0 card after a 2.1 card in one file.
    let v21 = b"BEGIN:VCARD\r\nVERSION:2.1\r\nNOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n";
    for (bytes, whole) in [
        (
            &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab Ng\r\nEND:VCARD\r\n"[..],
            &b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\xab\r\n  Ng\r\nEND:VCARD\r\n"[..],
        ),
        (
            b"\xef\xbb\xbfBEGIN:VCARD\nFN;CHARSET=UTF-8:Zo\xc3\n\t\xab\nEND:VCARD\n",
            b"\xef\xbb\xbfBEGIN:VCARD\nFN;CHARSET=UTF-8:Zo\xc3\xab\n\t\nEND:VCARD\n",
        ),
        (
            b"BEGIN:VCARD\r\nVERSION:4.0\r\nFN:\xf0\r\n \x9f\r\n \x8e\x89 x\r\nEND:VCARD\r\n",
            b"BEGIN:VCARD\r\nVERSION:4.0\r\nFN:\xf0\x9f\x8e\x89\r\n \r\n  x\r\nEND:VCARD\r\n",
        ),
        (
            &[&v21[..], b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n"].concat(),
            &[&v21[..], b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\xab\r\n \r\nEND:VCARD\r\n"].concat(),
        ),
    ] {
        assert_eq!(&*mended(bytes), whole, "{}", String::from_utf8_lossy(bytes));
        assert_eq!(text_from_bytes(whole), text_from_bytes(bytes));
    }
    // As they came: vCard 2.1, whose fold keeps its white space; a value in a set of its own; a
    // guessed one on a line that isn't UTF-8 anyway; UTF-16; and UTF-8, where nothing is cut.
    for bytes in [
        &v21[..],
        b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN:Zo\xc3\r\n \xab Ng\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE;CHARSET=windows-1252:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n",
        b"BEGIN:VCARD\r\nVERSION:3.0\r\nNOTE:Zo\xeb caf\xc3\r\n \xa9\r\nEND:VCARD\r\n",
        b"\xff\xfeB\x00:\x00\xc3\x00\r\x00\n\x00 \x00\xab\x00",
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\u{eb}\r\n Ng\r\nEND:VCARD\r\n".as_bytes(),
    ] {
        assert!(matches!(mended(bytes), Cow::Borrowed(same) if same == bytes), "{}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn a_card_past_the_ones_parse_reads_is_left_as_it_came() {
    // `parse` reads 100 000 cards and no more, so it says nothing of the version of one after
    // them: a vCard 2.1 card there keeps its fold's white space all the same.
    let v21 = b"BEGIN:VCARD\r\nVERSION:2.1\r\nNOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n";
    let bytes = [b"BEGIN:VCARD\r\nFN:a\r\nEND:VCARD\r\n".repeat(100_000), v21.to_vec()].concat();
    assert!(matches!(mended(&bytes), Cow::Borrowed(same) if same == bytes));
    // (Nor does a file read it.)
    let read = parse_bytes(&bytes);
    assert_eq!(read.len(), 100_000);
    assert!(read.iter().all(|c| c.display_name == "a" && c.notes.is_empty()));
}

proptest! {
    #[test]
    fn mended_bytes_read_as_they_did_and_have_nothing_more_to_move(
        note in prop::collection::vec(any::<u8>().prop_filter("one line", |b| !matches!(b, b'\r' | b'\n')), 0..60),
        width in 1usize..20,
        version in prop::sample::select(vec!["2.1", "3.0", "4.0"]),
        charset in prop::sample::select(vec!["", ";CHARSET=UTF-8", ";CHARSET=windows-1252", ";CHARSET=us-ascii"]),
    ) {
        // The note's bytes, whatever they are, folded by counting them.
        let mut card = format!("BEGIN:VCARD\r\nVERSION:{version}\r\nFN:x\r\nNOTE{charset}:").into_bytes();
        for (i, piece) in note.chunks(width).enumerate() {
            if i > 0 {
                card.extend_from_slice(b"\r\n ");
            }
            card.extend_from_slice(piece);
        }
        card.extend_from_slice(b"\r\nEND:VCARD\r\n");
        let whole = mended(&card);
        prop_assert_eq!(whole.len(), card.len());
        prop_assert_eq!(text_from_bytes(&whole), text_from_bytes(&card));
        prop_assert!(matches!(mended(&whole), Cow::Borrowed(_)));
        if version == "2.1" || charset.contains("1252") {
            prop_assert!(matches!(whole, Cow::Borrowed(_)));
        }
    }

    #[test]
    fn utf8_folded_at_any_byte_is_mended_as_calendar_text_is(
        text in "(\\PC|[aé東🎉 ]){0,100}",
        width in 1usize..80,
        version in prop::sample::select(vec!["3.0", "4.0"]),
    ) {
        // (In vCard 3.0 and 4.0 a fold goes whole, as in iCalendar.)
        let line = format!("NOTE:{text}");
        let mut card = format!("BEGIN:VCARD\r\nVERSION:{version}\r\nFN:x\r\n").into_bytes();
        for (i, piece) in line.as_bytes().chunks(width).enumerate() {
            if i > 0 {
                card.extend_from_slice(b"\r\n ");
            }
            card.extend_from_slice(piece);
        }
        card.extend_from_slice(b"\r\nEND:VCARD\r\n");
        let whole = mended(&card);
        prop_assert!(std::str::from_utf8(&whole).is_ok());
        prop_assert_eq!(&*whole, &*mailcraft_charset::fold::mended(&card));
    }

    #[test]
    fn a_value_folded_at_any_byte_reads_as_it_does_unfolded(
        text in "(\\PC|[aé東🎉 ]){0,100}",
        // Down to a byte a line, so that a character goes on across more folds than one.
        width in 1usize..80,
        version in prop::sample::select(vec!["3.0", "4.0"]),
    ) {
        // Folded by counting bytes, wherever the characters are.
        let line = format!("NOTE:{text}");
        let mut folded = Vec::new();
        for (i, piece) in line.as_bytes().chunks(width).enumerate() {
            if i > 0 {
                folded.extend_from_slice(b"\r\n ");
            }
            folded.extend_from_slice(piece);
        }
        let card = |note: &[u8]| [format!("BEGIN:VCARD\r\nVERSION:{version}\r\nFN:x\r\n").as_bytes(), note, b"\r\nEND:VCARD\r\n"].concat();
        let unfolded = String::from_utf8(card(line.as_bytes())).unwrap();
        prop_assert_eq!(parse_bytes(&card(&folded)), parse(&unfolded));
    }

    #[test]
    fn where_a_version_is_folded_changes_nothing(
        note in prop::collection::vec(any::<u8>().prop_filter("one line", |b| !matches!(b, b'\r' | b'\n')), 0..60),
        width in 1usize..20,
        version in prop::sample::select(vec!["2.1", "3.0", "4.0"]),
        at in 0usize..4,
    ) {
        // The note's bytes, whatever they are, folded by counting them.
        let mut folded = b"NOTE:".to_vec();
        for (i, piece) in note.chunks(width).enumerate() {
            if i > 0 {
                folded.extend_from_slice(b"\r\n ");
            }
            folded.extend_from_slice(piece);
        }
        let card = |version: &str| [b"BEGIN:VCARD\r\nVERSION:", version.as_bytes(), b"\r\nFN:x\r\n", &folded, b"\r\nEND:VCARD\r\n"].concat();
        let split = format!("{}\r\n {}", &version[..at.min(version.len())], &version[at.min(version.len())..]);
        prop_assert_eq!(parse_bytes(&card(&split)), parse_bytes(&card(version)));
    }
}
