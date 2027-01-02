// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! mbox files (RFC 4155, in the `mboxrd` flavour): messages one after another, each after a
//! `From ` line.

use std::io::{BufRead, Read as _};

use crate::Message;
use mailcraft_time::{DateTime, month_short};

use crate::{WriteOptions, header, parse_fetched, write};

/// Read an mbox file.
///
/// A message starts at a line that begins with `From ` and either follows an empty line (or
/// starts the file) or holds a time (`12:08:34`), as the separator lines of every mbox writer
/// do. In the messages `>From ` lines lose one `>` (the `mboxrd` rule, which also reads `mboxo`
/// files). Bytes before the first separator are read as a message too, so a lone `.eml` gives one
/// message. Each message is read with [`crate::parse_fetched`], which never fails: a Digitally
/// signed or Encrypted one keeps the bytes it came as.
pub fn parse_mbox(bytes: &[u8]) -> Vec<Message> {
    mbox_messages(bytes).collect()
}

/// The messages of an mbox file one at a time, read as [`parse_mbox`] reads them. Lets a caller
/// stop early (an import caps how many it takes) without every message being built first.
pub fn mbox_messages(bytes: &[u8]) -> MboxMessages<'_> {
    MboxMessages(MboxReader::new(bytes, usize::MAX))
}

/// The iterator behind [`mbox_messages`].
pub struct MboxMessages<'a>(MboxReader<&'a [u8]>);

impl Iterator for MboxMessages<'_> {
    type Item = Message;

    fn next(&mut self) -> Option<Message> {
        // (Bytes in memory give no error, and no message is over a cap of all of them.)
        self.0.find_map(|item| match item {
            Ok(MboxItem::Message(bytes)) => Some(parse_fetched(&bytes)),
            _ => None,
        })
    }
}

/// One message of an mbox file as [`MboxReader`] cuts it out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MboxItem {
    /// Its bytes, `>From ` lines unquoted, without the empty line that ended it: for
    /// [`crate::parse_fetched`].
    Message(Vec<u8>),
    /// A message over the reader's cap, passed over without being held; how many bytes it has.
    TooLarge(u64),
}

/// The most of a line read at once. A longer line whose beginning doesn't say what it is yet is held
/// whole, up to the cap of a message ([`MboxReader::settle`]).
const LINE_HEAD: u64 = 64 << 10;

/// The UTF-8 byte order mark some programs begin a file with.
const BOM: &[u8] = "\u{feff}".as_bytes();

/// Cuts an mbox file (RFC 4155) into its messages as a stream: what is held is one message, never
/// more of it than the cap, so the file may be of any size. The separators are [`parse_mbox`]'s.
/// An error of the input ends it.
pub struct MboxReader<R> {
    input: R,
    cap: usize,
    line: Vec<u8>,
    current: Option<Cut>,
    previous_blank: bool,
    /// Nothing is read yet: a byte order mark here is no part of the first line.
    first: bool,
    done: bool,
}

/// The message being cut out.
struct Cut {
    bytes: Vec<u8>,
    len: u64,
    /// Nothing but white space so far.
    blank: bool,
}

impl Cut {
    fn push(&mut self, piece: &[u8], cap: usize) {
        self.len = self.len.saturating_add(piece.len() as u64);
        self.blank = self.blank && piece.iter().all(u8::is_ascii_whitespace);
        if self.len > cap as u64 {
            self.bytes = Vec::new();
        } else {
            self.bytes.extend_from_slice(piece);
        }
    }

    /// The message, without the empty line that ended it in the mbox; `None` for an empty one.
    fn finish(mut self, cap: usize) -> Option<MboxItem> {
        if self.blank {
            return None;
        }
        if self.len > cap as u64 {
            return Some(MboxItem::TooLarge(self.len));
        }
        let end = if self.bytes.ends_with(b"\n\r\n") { 2 } else { usize::from(self.bytes.ends_with(b"\n\n")) };
        self.bytes.truncate(self.bytes.len().saturating_sub(end));
        Some(MboxItem::Message(self.bytes))
    }
}

impl<R: BufRead> MboxReader<R> {
    /// The messages of `input`, each of at most `cap` bytes.
    pub fn new(input: R, cap: usize) -> MboxReader<R> {
        MboxReader { input, cap, line: Vec::new(), current: None, previous_blank: true, first: true, done: false }
    }

    /// From here on messages are only told apart, not held: each is [`MboxItem::TooLarge`].
    pub fn only_count(&mut self) {
        self.cap = 0;
        if let Some(cut) = &mut self.current {
            cut.bytes = Vec::new();
        }
    }

    /// The next line, or as much of it as [`LINE_HEAD`], into `self.line`.
    fn piece(&mut self) -> std::io::Result<()> {
        self.line.clear();
        // (After a very long line that was held whole.)
        self.line.shrink_to(LINE_HEAD as usize);
        (&mut self.input).take(LINE_HEAD).read_until(b'\n', &mut self.line)?;
        if std::mem::take(&mut self.first) && self.line.starts_with(BOM) {
            self.line.drain(..BOM.len());
        }
        Ok(())
    }

    /// Read on in a line longer than its first piece while that doesn't say what the line is: a
    /// separator has its time anywhere in it, and a quoted `From ` any number of `>` before it. One
    /// longer than a message may be is content.
    fn settle(&mut self) -> std::io::Result<()> {
        let text = self.line.iter().position(|b| *b != b'>').and_then(|i| self.line.get(i..)).unwrap_or_default();
        let open = if self.line.starts_with(b">") {
            text.len() < b"From ".len() && b"From ".starts_with(text)
        } else {
            !self.previous_blank && text.starts_with(b"From ") && !has_time(text)
        };
        if open && !self.line.ends_with(b"\n") {
            (&mut self.input).take((self.cap as u64).max(LINE_HEAD)).read_until(b'\n', &mut self.line)?;
        }
        Ok(())
    }

    fn cut_next(&mut self) -> std::io::Result<Option<MboxItem>> {
        loop {
            self.piece()?;
            if self.line.is_empty() {
                self.done = true;
                return Ok(self.current.take().and_then(|cut| cut.finish(self.cap)));
            }
            self.settle()?;
            let (line, _) = header::line_at(&self.line, 0);
            let blank = line.is_empty();
            let starts = line.starts_with(b"From ") && (self.previous_blank || has_time(line));
            // `>From ` was `From ` before it was stored; `>>From ` was `>From `.
            let quoted = line.iter().position(|b| *b != b'>').is_some_and(|i| i > 0 && line.get(i..).is_some_and(|rest| rest.starts_with(b"From ")));
            self.previous_blank = blank;
            let mut out = None;
            if starts {
                out = self.current.replace(Cut { bytes: Vec::new(), len: 0, blank: true }).and_then(|cut| cut.finish(self.cap));
            } else if self.current.is_some() || !blank {
                // (Before any separator: blank lines are nothing, anything else is a message.)
                let cut = self.current.get_or_insert_with(|| Cut { bytes: Vec::new(), len: 0, blank: true });
                cut.push(self.line.get(usize::from(quoted)..).unwrap_or_default(), self.cap);
            }
            // The rest of a long line: a separator's is dropped with it.
            while !self.line.ends_with(b"\n") {
                self.piece()?;
                if self.line.is_empty() {
                    break;
                }
                if !starts && let Some(cut) = &mut self.current {
                    cut.push(&self.line, self.cap);
                }
            }
            if out.is_some() {
                return Ok(out);
            }
        }
    }
}

impl<R: BufRead> Iterator for MboxReader<R> {
    type Item = std::io::Result<MboxItem>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let next = self.cut_next();
        self.done |= next.is_err();
        next.transpose()
    }
}

/// How many messages an mbox file holds, by the separator lines [`mbox_messages`] cuts it at,
/// without reading any of them (one that turns out empty is counted too): for a question asked
/// before an import (#1401).
pub fn count_mbox(bytes: &[u8]) -> usize {
    let bytes = bytes.strip_prefix(BOM).unwrap_or(bytes);
    let (mut pos, mut previous_blank, mut n, mut before) = (0usize, true, 0usize, false);
    while pos < bytes.len() {
        let (line, next) = header::line_at(bytes, pos);
        if line.starts_with(b"From ") && (previous_blank || has_time(line)) {
            n = n.saturating_add(1);
        } else if n == 0 && !line.is_empty() {
            before = true;
        }
        previous_blank = line.is_empty();
        if next <= pos {
            break;
        }
        pos = next;
    }
    n.saturating_add(usize::from(before))
}

/// Whether a line holds a clock time (`hh:mm`), as mbox separator lines do.
fn has_time(line: &[u8]) -> bool {
    line.windows(5).any(|w| matches!(w, [a, b, b':', c, d] if a.is_ascii_digit() && b.is_ascii_digit() && c.is_ascii_digit() && d.is_ascii_digit()))
}

/// Write messages as an mbox file.
///
/// Each message is what [`write()`] gives (CRLF line ends, kept so attachments survive byte for
/// byte), after a `From sender date` line and before an empty line. Lines that begin with
/// `From `, or with `>From `, get one more `>` (the `mboxrd` rule), which [`parse_mbox`] takes
/// off again.
pub fn write_mbox(messages: &[&Message], opts: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    for message in messages {
        let sender: String = message.from.email.chars().filter(|c| !c.is_control() && !c.is_whitespace()).collect();
        let t = DateTime::from_timestamp(message.date, 0);
        let (date, sender) = (t.date, if sender.is_empty() { "MAILER-DAEMON" } else { sender.as_str() });
        let stamp = format!(
            "{} {} {:>2} {:02}:{:02}:{:02} {:04}",
            date.weekday().short(),
            month_short(date.month),
            date.day,
            t.hour,
            t.minute,
            t.second,
            date.year
        );
        out.extend_from_slice(format!("From {sender} {stamp}\r\n").as_bytes());
        let bytes = write(message, opts);
        let mut pos = 0;
        while pos < bytes.len() {
            let (line, next) = header::line_at(&bytes, pos);
            let text = line.iter().position(|b| *b != b'>').and_then(|i| line.get(i..)).unwrap_or_default();
            if text.starts_with(b"From ") {
                out.push(b'>');
            }
            out.extend_from_slice(bytes.get(pos..next).unwrap_or_default());
            pos = next;
        }
        if !out.ends_with(b"\n") {
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{Address, Body};

    use super::*;

    fn message(subject: &str, text: &str) -> Message {
        Message {
            from: Address { name: "Ada".into(), email: "ada@example.org".into() },
            subject: subject.into(),
            date: 1_057_049_557,
            body: Body { text: text.into(), html: None },
            ..Message::default()
        }
    }

    #[test]
    fn reads_a_unix_mbox() {
        let mbox = b"From ada@example.org Tue Jul  1 08:52:37 2003\n\
Subject: One\n\
Status: RO\n\
\n\
First body\n\
>From the start, quoted\n\
>>From twice\n\
> From not quoted\n\
\n\
From bob@example.org Wed Jul  2 09:00:00 2003\n\
Subject: Two\n\
\n\
Second body\n";
        let got = parse_mbox(mbox);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].subject.as_str(), got[0].read), ("One", true));
        assert_eq!(got[0].body.text, "First body\nFrom the start, quoted\n>From twice\n> From not quoted");
        assert_eq!((got[1].subject.as_str(), got[1].read), ("Two", false));
        assert_eq!(got[1].body.text, "Second body");
    }

    #[test]
    fn separators_need_a_blank_line_or_a_time() {
        // No blank line between the messages, but the separator is dated.
        let tight =
            b"From a@example.org Tue Jul  1 08:52:37 2003\nSubject: One\n\nx\nFrom b@example.org Wed Jul  2 09:00:00 2003\nSubject: Two\n\ny\n";
        assert_eq!(parse_mbox(tight).len(), 2);
        // A body line that starts with "From " in the middle of a paragraph is text.
        let prose = b"From a@example.org Tue Jul  1 08:52:37 2003\nSubject: One\n\nHello\nFrom now on we meet on Fridays\n";
        let got = parse_mbox(prose);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].body.text, "Hello\nFrom now on we meet on Fridays");
    }

    #[test]
    fn empty_and_odd_files() {
        assert!(parse_mbox(b"").is_empty());
        assert!(parse_mbox(b"\n\n\r\n").is_empty());
        assert!(parse_mbox(b"From a@example.org Tue Jul  1 08:52:37 2003\n").is_empty());
        assert!(parse_mbox(b"From \n\nFrom \n\nFrom ").is_empty());
        // A `From ` line in the middle of a paragraph, without a time, is content.
        assert_eq!(parse_mbox(b"From \nFrom \n\nFrom ").len(), 1);
        // A lone message without a separator.
        let got = parse_mbox(b"\nSubject: Lone\n\nbody\n");
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].subject.as_str(), got[0].body.text.as_str()), ("Lone", "body"));
    }

    #[test]
    fn writes_separators_and_quotes_from_lines() {
        let m = message("Hi", "From here\n>From there\nplain");
        let out = String::from_utf8(write_mbox(&[&m], &WriteOptions::default())).unwrap();
        assert!(
            out.starts_with(
                "From ada@example.org Tue Jul  1 08:52:37 2003\r\nDate: Tue, 01 Jul 2003 08:52:37 +0000\r\nFrom: Ada <ada@example.org>\r\n"
            ),
            "{out}"
        );
        assert!(out.contains("\r\n\r\n>From here\r\n>>From there\r\nplain\r\n\r\n"), "{out}");
        assert!(out.ends_with("plain\r\n\r\n"));
        let nobody = Message { from: Address::default(), date: 0, ..m.clone() };
        let out = String::from_utf8(write_mbox(&[&nobody], &WriteOptions::default())).unwrap();
        assert!(out.starts_with("From MAILER-DAEMON Thu Jan  1 00:00:00 1970\r\n"));
        assert!(write_mbox(&[], &WriteOptions::default()).is_empty());
    }

    #[test]
    fn a_written_mbox_reads_back() {
        let one = message("One", "From the top\n\nFrom after a blank line\n>From quoted already\n");
        let two = message("Two — ünïcode", "Grüße\n\nFrom München");
        let three = message("", "");
        let out = write_mbox(&[&one, &two, &three], &WriteOptions::default());
        // (Without the lines of their headers read into them: the writer's Date and MIME-Version.)
        let got: Vec<Message> = parse_mbox(&out).into_iter().map(|m| Message { read_header: String::new(), ..m }).collect();
        assert_eq!(got, [one, two, three]);
    }

    #[test]
    fn hostile_senders_cannot_break_the_separator() {
        let mut m = message("x", "y");
        m.from.email = "a@example.org\r\nFrom evil@example.org Tue Jul  1 08:52:37 2003".into();
        let out = write_mbox(&[&m], &WriteOptions::default());
        assert_eq!(parse_mbox(&out).len(), 1);
    }

    proptest::proptest! {
        #[test]
        fn any_bytes_read(data in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..600)) {
            let _ = parse_mbox(&data);
        }

        #[test]
        fn from_soup_reads(s in "(From |>From |>|\n|\r\n|a|12:34| |: ){0,60}") {
            let _ = parse_mbox(s.as_bytes());
        }
    }
}
