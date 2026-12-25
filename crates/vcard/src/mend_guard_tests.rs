// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mending a character that a fold cut in two can change what `parse` reads: a version, a
//! `BEGIN` or a name that `trim` reads otherwise, a line that a quoted-printable soft line break
//! takes in, a card that becomes empty. Which lines are in a vCard 2.1 card, and which cards it
//! reaches, are then read again in the mended text, and characters are mended only where it reads
//! the lines as the ones they were mended by; where it goes on reading them otherwise, only up to
//! the first line it reads otherwise.

use crate::lines::text_from_bytes;
use crate::read::MAX_CARDS;
use crate::{mended, parse_bytes};

/// A 3.0 card whose name's `ë` a fold cut in two, and the same card mended.
const ORDINARY: &[u8] = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n";
const ORDINARY_WHOLE: &[u8] = b"BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Zo\xc3\xab\r\n \r\nEND:VCARD\r\n";

/// A card that `parse` reads otherwise both times it is mended by what `parse` read before (the
/// most `read_whole` mends a text). Each line read on its own, it is 3.0 (`Â`, a no-break space
/// and 2.1 is no 2.1, then `VERSION:3.0`). Mended, its version is 2.1, and its quoted-printable
/// value ends in `=` and a no-break space, which `trim_end` drops: a soft line break, which takes
/// `VERSION:3.0` into the value, so the name is in a 2.1 card. Mended again by that, the value is
/// left as it came, `VERSION:3.0` is a line again, and the name is in a 3.0 card. Only the
/// version, which comes before either way, is mended; then the name, read in a 3.0 card, keeps
/// its cut as it came.
const UNSETTLED: &[u8] = b"BEGIN:VCARD\r\nVERSION:\xc2\r\n \xa02.1\r\nX-A;ENCODING=QUOTED-PRINTABLE:Zo\xc3\r\n \xab=\xc2\xa0\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n";
const UNSETTLED_KEPT: &[u8] = b"BEGIN:VCARD\r\nVERSION:\xc2\xa0\r\n 2.1\r\nX-A;ENCODING=QUOTED-PRINTABLE:Zo\xc3\r\n \xab=\xc2\xa0\r\nVERSION:3.0\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n";

/// A card whose first lines `head` are mended (`whole`) into a 2.1 card, with a note after them:
/// only the cut's own line moves, which comes before the card says its version either way, and
/// the note keeps its fold's white space, as in vCard 2.1.
fn only_the_cut_line_moves(head: &[u8], whole: &[u8]) {
    let note = b"NOTE:CAF\xc9\r\n \x96 BAR\r\nEND:VCARD\r\n";
    let (card, whole) = ([head, note].concat(), [whole, note].concat());
    assert_eq!(&*mended(&card), &whole[..], "{}", String::from_utf8_lossy(&card));
    assert_eq!(text_from_bytes(&whole), text_from_bytes(&card));
    let read = parse_bytes(&card);
    assert_eq!(read.len(), 1, "{}", String::from_utf8_lossy(&card));
    assert_eq!(read[0].notes, "CAFÉ – BAR");
}

#[test]
fn a_card_that_mending_makes_2_1_keeps_the_rest_of_its_bytes() {
    // Martin's card: a no-break space cut after its first byte, before 2.1 in the version. Each
    // line read on its own, `Â`, a no-break space and 2.1 is no 2.1; mended, `trim` drops the
    // no-break space, and `parse` reads a 2.1 card.
    only_the_cut_line_moves(b"BEGIN:VCARD\r\nVERSION:\xc2\r\n \xa02.1\r\n", b"BEGIN:VCARD\r\nVERSION:\xc2\xa0\r\n 2.1\r\n");
}

#[test]
fn a_begin_that_mending_makes_a_2_1_card_keeps_the_rest_of_its_bytes() {
    // The same no-break space after `BEGIN:VCARD`: each line read on its own, `VCARDÂ` begins no
    // card; mended, it begins one, which says it is 2.1.
    only_the_cut_line_moves(b"BEGIN:VCARD\xc2\r\n \xa0\r\nVERSION:2.1\r\n", b"BEGIN:VCARD\xc2\xa0\r\n \r\nVERSION:2.1\r\n");
}

#[test]
fn a_card_that_mending_takes_its_version_from_is_mended_as_3_0() {
    // Each line read on its own, the quoted-printable value ends in `«=Â` and a no-break space,
    // and `VERSION:2.1` is a line of its own. Mended, it ends in `=` and a no-break space, which
    // `trim_end` drops: a soft line break, which takes the version into the value. The card is read
    // as 3.0, so its name's cut character is read whole too.
    let card = b"BEGIN:VCARD\r\nX-A;ENCODING=QUOTED-PRINTABLE:Zo\xc3\r\n \xab=\xc2\xa0\r\nVERSION:2.1\r\nFN:Zo\xc3\r\n \xab\r\nEND:VCARD\r\n";
    let whole = b"BEGIN:VCARD\r\nX-A;ENCODING=QUOTED-PRINTABLE:Zo\xc3\xab\r\n =\xc2\xa0\r\nVERSION:2.1\r\nFN:Zo\xc3\xab\r\n \r\nEND:VCARD\r\n";
    assert_eq!(&*mended(card), &whole[..]);
    let read = parse_bytes(card);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].display_name, "Zoë");
}

#[test]
fn a_card_that_mending_empties_lets_parse_reach_the_next_one_mended() {
    // The last card `parse` reads has a name that is only a no-break space cut after its first
    // byte: each line read on its own, `Â` and a no-break space, which is a name; mended, white
    // space, and a card with nothing in it, which `parse` skips. It reads the 3.0 card after it
    // instead, and that card's cut character is read whole too.
    let ordinary = b"BEGIN:VCARD\r\nFN:a\r\nEND:VCARD\r\n".repeat(MAX_CARDS - 1);
    let tail = [&b"BEGIN:VCARD\r\nFN:\xc2\r\n \xa0\r\nEND:VCARD\r\n"[..], ORDINARY].concat();
    let whole = [&b"BEGIN:VCARD\r\nFN:\xc2\xa0\r\n \r\nEND:VCARD\r\n"[..], ORDINARY_WHOLE].concat();
    let bytes = [&ordinary[..], &tail[..]].concat();
    let read = parse_bytes(&bytes);
    assert_eq!(read.len(), MAX_CARDS);
    assert_eq!(read.last().map(|c| c.display_name.as_str()), Some("Zoë"));
    let got = mended(&bytes);
    assert!(got.starts_with(&ordinary));
    assert_eq!(&got[ordinary.len()..], &whole[..]);
}

#[test]
fn cards_that_mending_empties_one_after_another_are_mended_as_far_as_the_last_reading() {
    // Cards that mending empties, one after the other, from the last one `parse` reads: each time
    // the text is mended by what `parse` read in it, it reaches one card more, not mended. The
    // first card's name is a no-break space cut after its first byte (`Â` read on its own), the
    // others' an em space cut after its second (`â€ƒ`). The text is mended twice (`MEND_ROUNDS`):
    // the first card, then it and the next. After the second mending, each card it mended is
    // still one `parse` reads (and skips, empty), so that mending is kept; the card after them is
    // the last one `parse` reads, with each line read on its own.
    let ordinary = b"BEGIN:VCARD\r\nFN:a\r\nEND:VCARD\r\n".repeat(MAX_CARDS - 1);
    let first = b"BEGIN:VCARD\r\nFN:\xc2\r\n \xa0\r\nEND:VCARD\r\n";
    let other = b"BEGIN:VCARD\r\nFN:\xe2\x80\r\n \x83\r\nEND:VCARD\r\n";
    let kept = 1;
    let bytes = [&ordinary[..], first, &other.repeat(8)].concat();
    let whole = [
        &b"BEGIN:VCARD\r\nFN:\xc2\xa0\r\n \r\nEND:VCARD\r\n"[..],
        &b"BEGIN:VCARD\r\nFN:\xe2\x80\x83\r\n \r\nEND:VCARD\r\n".repeat(kept),
        &other.repeat(8 - kept),
    ]
    .concat();
    let got = mended(&bytes);
    assert!(got.starts_with(&ordinary));
    assert_eq!(&got[ordinary.len()..], &whole[..]);
    let read = parse_bytes(&bytes);
    assert_eq!(read.len(), MAX_CARDS);
    assert_eq!(read.last().map(|c| c.display_name.as_str()), Some("â€ƒ"));
}

#[test]
fn a_card_before_an_unsettled_one_is_still_mended() {
    // The readings of the unsettled card differ only from its own lines on: the card before it is
    // read the same way each time, and mended.
    let bytes = [ORDINARY, UNSETTLED].concat();
    assert_eq!(&*mended(&bytes), &[ORDINARY_WHOLE, UNSETTLED_KEPT].concat()[..]);
    let read = parse_bytes(&bytes);
    let names: Vec<&str> = read.iter().map(|c| c.display_name.as_str()).collect();
    assert_eq!(names, ["Zoë", "ZoÃ«"]);
}

#[test]
fn a_card_after_an_unsettled_one_is_still_mended() {
    // Nor does the card after it: in each reading the unsettled card ends at its `END:VCARD`, and
    // the card after it is read the same way. The lines the last mending chose in the unsettled
    // card are still read as they were mended, so all of that mending is kept, this card's too.
    let bytes = [UNSETTLED, ORDINARY].concat();
    assert_eq!(&*mended(&bytes), &[UNSETTLED_KEPT, ORDINARY_WHOLE].concat()[..]);
    let read = parse_bytes(&bytes);
    let names: Vec<&str> = read.iter().map(|c| c.display_name.as_str()).collect();
    assert_eq!(names, ["ZoÃ«", "Zoë"]);
}

#[test]
fn a_card_that_mending_pushes_past_the_last_one_parse_reads_is_left_as_it_came() {
    // Before the last two cards `parse` reads comes a card with Martin's version and a name that
    // is only a no-break space cut after its first byte. Each line read on its own, it is no 2.1
    // card, and its name is `Â` and a no-break space. Mended, it is 2.1 and empty, so `parse`
    // reads one card more. Mended again by that, the name, in a 2.1 card, is left as it came: `Â`,
    // a card again, and the last 3.0 card, which that mending mended, is past the last one `parse`
    // reads. So the mending is kept up to that card, which is left as it came.
    let ordinary = b"BEGIN:VCARD\r\nFN:a\r\nEND:VCARD\r\n".repeat(MAX_CARDS - 2);
    let card = b"BEGIN:VCARD\r\nVERSION:\xc2\r\n \xa02.1\r\nFN:\xc2\r\n \xa0\r\nEND:VCARD\r\n";
    let kept = b"BEGIN:VCARD\r\nVERSION:\xc2\xa0\r\n 2.1\r\nFN:\xc2\r\n \xa0\r\nEND:VCARD\r\n";
    let bytes = [&ordinary[..], card, ORDINARY, ORDINARY].concat();
    let got = mended(&bytes);
    assert!(got.starts_with(&ordinary));
    assert_eq!(&got[ordinary.len()..], &[&kept[..], ORDINARY_WHOLE, ORDINARY].concat()[..]);
    let read = parse_bytes(&bytes);
    assert_eq!(read.len(), MAX_CARDS);
    let last: Vec<&str> = read.iter().skip(MAX_CARDS - 2).map(|c| c.display_name.as_str()).collect();
    assert_eq!(last, ["Â", "Zoë"]);
}
