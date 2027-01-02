// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mbox file read as a stream (#3366): the same messages as a reader with the whole file in
//! memory finds, whatever pieces the file comes in; a message over the cap passed over without its
//! neighbours; an error of the file said.

use std::io::{BufReader, Cursor, Read};

use proptest::prelude::*;

use crate::{MboxItem, MboxReader};

/// The rule written a second time, over the whole file in memory: the messages it holds.
fn whole(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let (mut open, mut blank_before) = (false, true);
    for whole in bytes.split_inclusive(|b| *b == b'\n') {
        let line = whole.strip_suffix(b"\n").unwrap_or(whole);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let timed = line.windows(5).any(|w| w[2] == b':' && [0, 1, 3, 4].iter().all(|i| w[*i].is_ascii_digit()));
        if line.starts_with(b"From ") && (blank_before || timed) {
            out.push(Vec::new());
            open = true;
        } else if open || !line.is_empty() {
            if !open {
                out.push(Vec::new());
                open = true;
            }
            let unquoted = line.starts_with(b">") && line.iter().skip_while(|b| **b == b'>').copied().take(5).eq(*b"From ");
            out.last_mut().unwrap().extend_from_slice(&whole[usize::from(unquoted)..]);
        }
        blank_before = line.is_empty();
    }
    for m in &mut out {
        let cut = if m.ends_with(b"\n\r\n") { 2 } else { usize::from(m.ends_with(b"\n\n")) };
        m.truncate(m.len() - cut);
    }
    out.retain(|m| !m.iter().all(u8::is_ascii_whitespace));
    out
}

/// The messages read through a buffer of `piece` bytes.
fn streamed(bytes: &[u8], piece: usize) -> Vec<Vec<u8>> {
    let items = MboxReader::new(BufReader::with_capacity(piece, Cursor::new(bytes)), usize::MAX);
    items
        .map(|item| match item.unwrap() {
            MboxItem::Message(bytes) => bytes,
            MboxItem::TooLarge(n) => panic!("no message is over the cap ({n})"),
        })
        .collect()
}

proptest! {
    #[test]
    fn a_stream_finds_what_a_reader_of_the_whole_file_finds(s in "(From |>From |>|\n|\r\n|\r|a|12:34| |: ){0,60}", piece in 1usize..9) {
        prop_assert_eq!(streamed(s.as_bytes(), piece), whole(s.as_bytes()));
    }

    #[test]
    fn any_bytes_stream(data in proptest::collection::vec(any::<u8>(), 0..600), piece in 1usize..9) {
        prop_assert_eq!(streamed(&data, piece), whole(&data));
    }

    #[test]
    fn a_capped_reader_finds_as_many(s in "(From |>From |\n|\r\n|a|12:34|: ){0,60}", cap in 0usize..20) {
        let want: Vec<bool> = whole(s.as_bytes()).iter().map(|m| m.len() <= cap).collect();
        let got: Vec<MboxItem> = MboxReader::new(s.as_bytes(), cap).map(Result::unwrap).collect();
        prop_assert_eq!(got.len(), want.len());
        for (item, fits) in got.iter().zip(want) {
            // (The empty line that ends a message counts against the cap while it is read.)
            if let MboxItem::Message(m) = item {
                prop_assert!(fits && m.len() <= cap);
            }
        }
    }
}

const SEPARATOR: &[u8] = b"From a@example.org Tue Jul  1 08:52:37 2003\n";

#[test]
fn a_message_over_the_cap_is_passed_over_and_its_neighbours_are_read() {
    // One long line, and one that looks like a separator far into it.
    let mut long = vec![b'x'; 300_000];
    long.extend_from_slice(b"From b@example.org 12:34\n");
    let mbox = [SEPARATOR, b"Subject: one\n\n1\n\n", SEPARATOR, b"Subject: big\n\n", &long, b"\n", SEPARATOR, b"Subject: two\n\n2\n"].concat();
    let got: Vec<MboxItem> = MboxReader::new(&mbox[..], 1000).map(Result::unwrap).collect();
    let size = b"Subject: big\n\n".len() + long.len() + 1;
    assert_eq!(
        got,
        [MboxItem::Message(b"Subject: one\n\n1\n".to_vec()), MboxItem::TooLarge(size as u64), MboxItem::Message(b"Subject: two\n\n2\n".to_vec())]
    );
    assert_eq!(streamed(&mbox, 7), whole(&mbox), "and whole without a cap, its long line in one piece");
}

/// What a line is, told wherever in it the reader's pieces end (64 KB): a separator by its time, a
/// quoted `From ` by what follows its `>`s.
#[test]
fn a_very_long_line_is_what_it_is_wherever_it_is_cut() {
    const PIECE: usize = 64 << 10;
    for n in (PIECE - 8..PIECE + 4).chain([3 * PIECE]) {
        let (a, quotes) = ("a".repeat(n), ">".repeat(n));
        for line in [format!("From {a} 12:34"), format!("From {a}"), format!("{quotes}From x"), format!("{quotes}Fro"), format!("{quotes}\r"), a] {
            let mbox = format!("From a@example.org\nSubject: one\n\nbody\n{line}\nSubject: two\n\nbody\n");
            let got = streamed(mbox.as_bytes(), 1 << 13);
            assert!(got == whole(mbox.as_bytes()), "{} and {n}", line.trim_matches(['>', 'a']));
            assert_eq!(got.len(), crate::count_mbox(mbox.as_bytes()));
            // Unfinished, at the end of the file.
            let mbox = mbox.split_inclusive('\n').take(5).collect::<String>();
            assert!(streamed(mbox.trim_end().as_bytes(), 1 << 13) == whole(mbox.trim_end().as_bytes()));
        }
    }
    // Never held past the cap: such a line without an end is a message passed over.
    for byte in *b">a" {
        let line = BufReader::new(Cursor::new(b"x\nFrom ".to_vec()).chain(Endless(48 << 20, byte)));
        assert_eq!(MboxReader::new(line, 1 << 20).map(Result::unwrap).collect::<Vec<_>>(), [MboxItem::TooLarge((48 << 20) + 7)]);
    }
}

#[test]
fn counting_goes_on_without_holding_a_message() {
    let mbox = [SEPARATOR, b"Subject: x\n\nx\n\n"].concat().repeat(5);
    let mut it = MboxReader::new(&mbox[..], usize::MAX);
    assert!(matches!(it.next(), Some(Ok(MboxItem::Message(_)))));
    it.only_count();
    assert!(it.all(|item| matches!(item, Ok(MboxItem::TooLarge(_)))));
    let mut it = MboxReader::new(&mbox[..], usize::MAX);
    it.next();
    it.only_count();
    assert_eq!(it.count(), 4);
}

#[test]
fn an_error_of_the_file_is_said_once_and_ends_it() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the disk went"))
        }
    }
    let mbox = [SEPARATOR, b"Subject: x\n\nx\n\n"].concat().repeat(2);
    let mut it = MboxReader::new(BufReader::new(Cursor::new(mbox).chain(Broken)), usize::MAX);
    assert!(matches!(it.next(), Some(Ok(MboxItem::Message(_)))));
    assert!(matches!(it.next(), Some(Err(_))), "the message the error cut is not taken for a whole one");
    assert!(it.next().is_none());
}

/// A file of one byte repeated, as long as asked: never held in one piece.
struct Endless(u64, u8);

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(usize::try_from(self.0).unwrap_or(usize::MAX));
        buf.iter_mut().take(n).for_each(|b| *b = self.1);
        self.0 -= n as u64;
        Ok(n)
    }
}

#[test]
fn a_file_with_no_newline_at_all_is_one_message_passed_over_whatever_its_length() {
    // 48 MB without a line end: no line is ever held whole, and nothing of it past the cap.
    let mut it = MboxReader::new(BufReader::new(Endless(48 << 20, b'x')), 1 << 20);
    assert_eq!(it.next().unwrap().unwrap(), MboxItem::TooLarge(48 << 20));
    assert!(it.next().is_none());
    // Of nothing but white space it is no message at all.
    let mut it = MboxReader::new(BufReader::new(Endless(48 << 20, b' ')), 1 << 20);
    assert!(it.next().is_none());
}

#[test]
fn a_great_many_empty_messages_are_never_held() {
    let mbox = b"From a@example.org Mon Oct 12 10:00:00 2026\n\n".repeat(300_000);
    let mut it = MboxReader::new(&mbox[..], 1 << 20);
    assert!(it.next().is_none(), "separators with nothing between them are no messages");
    let mbox = [SEPARATOR, b"x\n\n"].concat().repeat(100_000);
    assert_eq!(MboxReader::new(&mbox[..], 1 << 20).filter(|i| matches!(i, Ok(MboxItem::Message(_)))).count(), 100_000);
}

#[test]
fn a_byte_order_mark_before_the_first_separator_is_no_part_of_a_message() {
    let text =
        "From a@example.org Mon Oct 12 10:00:00 2026\nSubject: One\n\nBody\n\nFrom b@example.org Mon Oct 12 10:00:00 2026\nSubject: Two\n\nBody\n";
    let marked = format!("\u{feff}{text}");
    assert_eq!(streamed(marked.as_bytes(), 1), whole(text.as_bytes()));
    let subjects: Vec<String> = crate::parse_mbox(marked.as_bytes()).into_iter().map(|m| m.subject).collect();
    assert_eq!(subjects, ["One", "Two"]);
    assert_eq!(crate::count_mbox(marked.as_bytes()), 2);
}
