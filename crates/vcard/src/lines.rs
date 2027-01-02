// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content lines: unfolding (and quoted-printable soft line breaks) on the way in, folding on the
//! way out, and the `group.NAME;PARAM=value;PARAM:value` shape in between.

use std::borrow::Cow;

use mailcraft_charset::fold::Reading;

/// Longest logical line kept, in bytes; the rest of a longer line is dropped.
pub(crate) const MAX_LINE: usize = 1 << 20;
/// Most parameters read from one line, and most values of one parameter.
const MAX_PARAMS: usize = 64;
/// Octets per physical line when writing.
const FOLD_AT: usize = 75;
/// How far into a line the `:` that ends its parameters is looked for.
const MAX_HEAD: usize = 1024;
/// Most times [`read_whole`] mends a text and has `parse` read it again; then the last mending is
/// kept only up to the first line `parse` reads otherwise.
const MEND_ROUNDS: usize = 2;

/// The longest prefix of `s` of at most `max` bytes that ends on a char boundary.
pub(crate) fn prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("")
}

/// The text of a vCard file from its bytes, each property's value read in the `CHARSET` it names.
///
/// vCard 2.1 lets a value be raw 8-bit bytes in a character set of its own
/// (`FN;CHARSET=WINDOWS-1250:Gvo\xF0\xE6i\xE8`), so a file is read line by line: a value with
/// bytes above 0x7F is decoded with the `CHARSET` of its property (a folded line goes on with the
/// property above it), and without one it is UTF-8 when it is valid UTF-8, else Windows-1252. Names,
/// parameters and values in ASCII (quoted-printable and base64 among them, decoded later with
/// their charset) are kept as they are. A file that opens with a UTF-16 byte order mark is read as
/// UTF-16 throughout.
///
/// A UTF-8 character that a fold cut in two (a writer that counts 75 bytes and nothing else, RFC
/// 6350 §3.2) is read whole: the bytes that finish it come up from after the fold's space or tab
/// (and after the folds that follow, when a line holds less than the rest of it) to the line it
/// began on, so that no line is read with part of a character ([`cut_end`] says when). The text
/// unfolded is the same either way. Not in a card [`parse`](crate::parse) reads as vCard 2.1,
/// which folds where there is white space and keeps it, nor after the cards `parse` reads, which it
/// says no version of: which lines those are is read by `parse` itself, in the text as it is once
/// mended. Nor, in a text whose reading mending goes on changing, from the first line it would
/// mend that `parse` then reads otherwise ([`read_whole`]).
pub(crate) fn text_from_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return mailcraft_charset::decode(bytes, "utf-16");
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.is_ascii() {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    read_whole(bytes).0
}

/// `bytes`, vCards (a file, or a card a contacts server sends), with each UTF-8 character that a
/// fold cut in two whole again before the fold where [`parse_bytes`](crate::parse_bytes) reads it
/// whole, and nowhere else: the bytes that finish it come up from after the fold's space or tab
/// (and from after the folds that follow, when a line holds less than the rest of it), and the
/// folds stay, one after the other. Not in a vCard 2.1 card, where a fold's white space is part of
/// the value, nor in a value read in a set of its own or guessed on a line that isn't UTF-8 anyway,
/// nor after the cards `parse_bytes` reads (100 000), where it reads nothing: as `parse_bytes`
/// reads the bytes once mended, which mending can change. Nor, where mending goes on changing that,
/// from the first line it would mend that `parse_bytes` then reads otherwise. Everything else stays
/// as it came, so text read from it the lossy way still has U+FFFD for what isn't UTF-8. Borrowed
/// when nothing moves.
///
/// For a card that is kept as text read the lossy way (a contacts server's): a reader that moved
/// every cut character ([`mailcraft_charset::fold::mended`]) would make two vCard 2.1 cards that
/// differ in their folds' white space the same text.
pub fn mended(bytes: &[u8]) -> Cow<'_, [u8]> {
    // (No character is cut in UTF-8, and a file in UTF-16 is read as UTF-16.)
    if std::str::from_utf8(bytes).is_ok() || bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return Cow::Borrowed(bytes);
    }
    let bom = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let moves = read_whole(bytes.get(bom..).unwrap_or(&[])).1;
    if moves.is_empty() {
        return Cow::Borrowed(bytes);
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut copied = 0usize;
    for (from, to) in moves {
        let (from, to) = (from.saturating_add(bom), to.saturating_add(bom));
        out.extend_from_slice(bytes.get(copied..from).unwrap_or(&[]));
        // The character's bytes, none of them ASCII, then the line breaks and spaces or tabs of the
        // folds it went on across, each in its order.
        let folded = bytes.get(from..to).unwrap_or(&[]);
        out.extend(folded.iter().filter(|b| !b.is_ascii()));
        out.extend(folded.iter().filter(|b| b.is_ascii()));
        copied = to;
    }
    out.extend_from_slice(bytes.get(copied..).unwrap_or(&[]));
    Cow::Owned(out)
}

/// The text of `bytes` (after a byte order mark) as [`text_from_bytes`] reads it, and where a
/// character that a fold cut in two was read whole ([`lines_read`]).
///
/// A character is read whole only on a line that `parse` reads outside a vCard 2.1 card, among
/// the cards it reads, in the text as it is once mended. Mending can change what `parse` reads:
/// white space that `trim` drops (in a version, a `BEGIN`, a name, before a soft line break), a
/// card left empty, so that one more is read. So the lines are chosen by what `parse` reads with
/// every line read on its own, then by what it reads in the text so mended, until it reads the
/// mended text as it was mended ([`MEND_ROUNDS`] times at most). When it still reads it otherwise,
/// the last mending is kept up to the first line it chose that `parse` reads in a 2.1 card or not
/// at all (all of it when there is none), and the lines from there on are left as they came. How a
/// line is read depends only on the lines up to it and on what was mended among them, so up to
/// there each line is read as it was mended. Such a text isn't mended as far as it could be:
/// mended again, it can move more.
fn read_whole(bytes: &[u8]) -> (String, Vec<(usize, usize)>) {
    // No character cut at a fold, as in most files: read once.
    let (text, moved) = lines_read(bytes, |_| true);
    if moved.is_empty() {
        return (text, moved);
    }
    // Read again, leaving the lines of vCard 2.1 cards as they were, and those after the cards
    // `parse` reads (it reads 100 000), whose version it never says: first as `parse` reads them
    // with every line read on its own, as before anything moves.
    let mut by = crate::read::v21_lines(&lines_read(bytes, |_| false).0);
    let mut round = 1;
    loop {
        let (text, moved) = lines_read(bytes, |line| by.get(line) == Some(&false));
        // (Nothing to move where `parse` reads outside a 2.1 card: the text as it came.)
        if moved.is_empty() {
            return (text, moved);
        }
        let read = crate::read::v21_lines(&text);
        if read == by {
            return (text, moved);
        }
        if round >= MEND_ROUNDS {
            // Up to the first line chosen that `parse` reads in a 2.1 card or not at all, it reads
            // each line as the one it was mended by: the lines from there on are left as they came.
            let first = (0..by.len()).find(|&line| by.get(line) == Some(&false) && read.get(line) != Some(&false));
            return match first {
                None => (text, moved),
                Some(first) => lines_read(bytes, |line| line < first && by.get(line) == Some(&false)),
            };
        }
        by = read;
        round = round.saturating_add(1);
    }
}

/// The text of `bytes` line by line, as [`text_from_bytes`] reads it, with a character cut at a
/// fold read whole where `mend` says so for the physical line it began on (counted from 0); and
/// where each such character was, in order: from the end of the line it began on (before its line
/// break) to its own end.
fn lines_read(bytes: &[u8], mend: impl Fn(usize) -> bool) -> (String, Vec<(usize, usize)>) {
    let mut out = String::with_capacity(bytes.len());
    // The charset of the property being read, for the folded lines that go on with it: the one
    // named on the line the property begins on, which its value is read in. And the one its
    // parameters name when a fold comes before their `:` too, which says whether a character cut
    // in the value is read whole ([`cut_end`]).
    let (mut charset, mut named) = (String::new(), String::new());
    // How many bytes of the folded lines that come next, after their space or tab, were read with
    // a line before them, and where each character read whole was.
    let (mut owed, mut moved) = (0usize, Vec::new());
    let mut rest = bytes;
    let mut number = 0usize;
    while !rest.is_empty() {
        let start = bytes.len().saturating_sub(rest.len());
        let (line, ending, after) = physical(rest);
        rest = after;
        let value = match line.split_first() {
            Some((&fold @ (b' ' | b'\t'), more)) => {
                out.push(char::from(fold));
                let skip = owed.min(more.len());
                owed = owed.saturating_sub(skip);
                more.get(skip..).unwrap_or(&[])
            }
            _ => {
                owed = 0;
                match head_end(line) {
                    Some(colon) => {
                        let (head, value) = (line.get(..colon).unwrap_or(&[]), line.get(colon..).unwrap_or(&[]));
                        charset = charset_of(head);
                        named.clone_from(&charset);
                        out.push_str(&String::from_utf8_lossy(head));
                        value
                    }
                    None => {
                        // (Its value is guessed line by line, as before.)
                        charset.clear();
                        named = charset_across(line, rest);
                        line
                    }
                }
            }
        };
        let end = match rest.split_first() {
            Some((b' ' | b'\t', folded)) if mend(number) => folded.get(..cut_end(value, folded, &named)).unwrap_or(&[]),
            _ => &[],
        };
        let value = if end.is_empty() {
            Cow::Borrowed(value)
        } else {
            // The character's own bytes, without the folds it went on across.
            let finish: Vec<u8> = end.iter().copied().filter(|b| !b.is_ascii()).collect();
            owed = finish.len();
            // (From this line's end to the character's: `rest` starts with the fold's space or tab.)
            let to = bytes.len().saturating_sub(rest.len()).saturating_add(1).saturating_add(end.len());
            moved.push((start.saturating_add(line.len()), to));
            Cow::Owned([value, &finish].concat())
        };
        out.push_str(&value_text(&value, &charset));
        // The line break itself, as it was.
        out.push_str(&String::from_utf8_lossy(ending));
        number = number.saturating_add(1);
    }
    (out, moved)
}

/// The first physical line of `bytes` without its line break (CRLF, LF or CR), the line break,
/// and what comes after it.
fn physical(bytes: &[u8]) -> (&[u8], &[u8], &[u8]) {
    let end = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(bytes.len());
    let next = end.saturating_add(match (bytes.get(end), bytes.get(end.saturating_add(1))) {
        (Some(b'\r'), Some(b'\n')) => 2,
        (Some(_), _) => 1,
        (None, _) => 0,
    });
    (bytes.get(..end).unwrap_or(&[]), bytes.get(end..next).unwrap_or(&[]), bytes.get(next..).unwrap_or(&[]))
}

/// How far into `folded`, what comes after the space or tab of the fold that follows `value`, a
/// UTF-8 character that `value` stops in the middle of goes on (its bytes, and the folds between
/// them: [`mailcraft_charset::fold::split_character`]), for it to be read with `value`. Only when
/// the value is read as UTF-8 ([`value_text`]): its `CHARSET` is read as UTF-8, or the value is
/// guessed (no `CHARSET`, US-ASCII) and the line the character begins on and the one it ends on are
/// UTF-8 once its bytes have moved. Otherwise none move, and each line is read on its own as before
/// (Windows-1252 among them). `charset` is the one the parameters name, wherever a fold puts them
/// ([`charset_across`]): a set of its own named before a fold moves nothing either.
fn cut_end(value: &[u8], folded: &[u8], charset: &str) -> usize {
    let span = mailcraft_charset::fold::split_character(value, folded);
    if span == 0 {
        return 0;
    }
    // UTF-8 but for a character cut at the end.
    let utf8 = |bytes: &[u8]| std::str::from_utf8(bytes).err().is_none_or(|e| e.error_len().is_none());
    let reading = if guessed_set(charset) { Reading::Guessed } else { mailcraft_charset::fold::reading(charset) };
    let is_utf8 = match reading {
        Reading::Utf8 => true,
        Reading::Guessed => utf8(value) && utf8(physical(folded.get(span..).unwrap_or(&[])).0),
        Reading::Other => false,
    };
    if is_utf8 { span } else { 0 }
}

/// Where the `:` that ends a line's name and parameters is: outside quotes, in the first kilobyte.
fn head_end(line: &[u8]) -> Option<usize> {
    let mut quoted = false;
    for (i, b) in line.iter().enumerate().take(MAX_HEAD) {
        match b {
            b'"' => quoted = !quoted,
            b':' if !quoted => return Some(i),
            _ => {}
        }
    }
    None
}

/// The `CHARSET` named among a line's parameters; empty when there is none. A `;` inside double
/// quotes is part of a value, so `TYPE="x;CHARSET=y"` names none; quotes are read as [`head_end`]
/// reads them.
fn charset_of(head: &[u8]) -> String {
    let head = String::from_utf8_lossy(head);
    let mut params = Vec::new();
    let (mut quoted, mut start) = (false, 0);
    for (at, c) in head.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => {
                params.push(head.get(start..at).unwrap_or(""));
                start = at.saturating_add(1);
            }
            _ => {}
        }
    }
    params.push(head.get(start..).unwrap_or(""));
    let named = params.into_iter().skip(1).find_map(|param| {
        let (name, value) = param.split_once('=')?;
        name.trim().eq_ignore_ascii_case("CHARSET").then(|| value.trim().trim_matches('"').trim().to_string())
    });
    named.unwrap_or_default()
}

/// The `CHARSET` named among the parameters of the property that `line` begins, when the `:` that
/// ends them isn't on `line`: they go on across the folded lines that come next, in `rest`, as far
/// as [`head_end`] looks. Empty when there is none.
fn charset_across(line: &[u8], mut rest: &[u8]) -> String {
    let mut head = line.get(..MAX_HEAD).unwrap_or(line).to_vec();
    while head.len() < MAX_HEAD {
        let (next, _, after) = physical(rest);
        let Some((b' ' | b'\t', folded)) = next.split_first() else { break };
        head.extend_from_slice(folded.get(..MAX_HEAD.saturating_sub(head.len())).unwrap_or(folded));
        rest = after;
    }
    head_end(&head).map(|colon| charset_of(head.get(..colon).unwrap_or(&[]))).unwrap_or_default()
}

/// A value's bytes as text in `charset`, or guessed without one. ASCII stays as it is; a set that
/// ASCII isn't part of ([`guessed_set`]) is guessed too.
fn value_text(value: &[u8], charset: &str) -> String {
    if value.is_ascii() || guessed_set(charset) {
        return mailcraft_charset::guess(value);
    }
    mailcraft_charset::decode(value, charset)
}

/// Whether `charset` is one that ASCII isn't part of (UTF-16, ISO-2022): raw 8-bit bytes on a
/// line can't be in it, so a value said to be is guessed.
fn guessed_set(charset: &str) -> bool {
    let label = charset.to_ascii_lowercase();
    label.starts_with("utf-16") || label.contains("2022")
}

/// A cursor over the lines of a text. Lines end at CRLF, LF or CR.
#[derive(Clone, Copy)]
pub(crate) struct Lines<'a> {
    rest: &'a str,
    /// How many physical lines have been read.
    read: usize,
}

impl<'a> Lines<'a> {
    pub(crate) fn new(text: &'a str) -> Lines<'a> {
        Lines { rest: text.strip_prefix('\u{feff}').unwrap_or(text), read: 0 }
    }

    /// How many physical lines have been read so far.
    pub(crate) fn read(&self) -> usize {
        self.read
    }

    /// How many bytes of the text are still to come.
    pub(crate) fn left(&self) -> usize {
        self.rest.len()
    }

    /// The next physical line, without its line break.
    fn physical(&mut self) -> Option<&'a str> {
        if self.rest.is_empty() {
            return None;
        }
        let bytes = self.rest.as_bytes();
        let end = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(bytes.len());
        let skip = match (bytes.get(end), bytes.get(end.saturating_add(1))) {
            (Some(b'\r'), Some(b'\n')) => 2,
            (Some(_), _) => 1,
            (None, _) => 0,
        };
        let line = self.rest.get(..end).unwrap_or("");
        self.rest = self.rest.get(end.saturating_add(skip)..).unwrap_or("");
        self.read = self.read.saturating_add(1);
        Some(line)
    }

    /// The next logical line, or `None` at the end of the text.
    ///
    /// A line that starts with a space or a tab continues the one before. vCard 3.0 and 4.0 drop
    /// that first character; vCard 2.1 (`v21`) keeps it, since there a line is folded where it has
    /// white space anyway. A quoted-printable value that ends in `=` goes on with the next line,
    /// whatever that starts with.
    pub(crate) fn next_line(&mut self, v21: bool) -> Option<String> {
        let mut line = String::new();
        let mut last = self.physical()?;
        // Whether `line` holds all that was read; a line past the cap is still read to its end.
        let mut whole = push_capped(&mut line, last);
        let mut quoted_printable = None;
        loop {
            if quoted_printable.is_none() {
                quoted_printable = says_quoted_printable(&line);
            }
            let mut ahead = *self;
            let Some(next) = ahead.physical() else { break };
            if quoted_printable == Some(true) && last.trim_end().ends_with('=') && !starts_or_ends_a_card(next) {
                if whole {
                    line.truncate(line.trim_end().len());
                    line.pop();
                }
                whole &= push_capped(&mut line, next);
            } else if next.starts_with([' ', '\t']) {
                whole &= push_capped(&mut line, if v21 { next } else { next.get(1..).unwrap_or("") });
            } else {
                break;
            }
            last = next;
            *self = ahead;
        }
        Some(line)
    }
}

/// Append as much of `more` as the cap leaves room for; whether that was all of it.
fn push_capped(line: &mut String, more: &str) -> bool {
    let piece = prefix(more, MAX_LINE.saturating_sub(line.len()));
    line.push_str(piece);
    piece.len() == more.len()
}

/// Whether the parameters of `line` name the quoted-printable encoding; `None` while the `:` that
/// ends them hasn't been seen yet.
fn says_quoted_printable(line: &str) -> Option<bool> {
    let head = prefix(line, MAX_HEAD);
    match head.find(':') {
        Some(colon) => Some(head.get(..colon).unwrap_or("").to_ascii_uppercase().contains("QUOTED-PRINTABLE")),
        None if line.len() > MAX_HEAD => Some(false),
        None => None,
    }
}

/// A soft line break never swallows the line that ends the card.
fn starts_or_ends_a_card(line: &str) -> bool {
    let line = line.trim_start();
    let is = |word: &str| line.get(..word.len()).is_some_and(|start| start.eq_ignore_ascii_case(word));
    is("END:") || is("BEGIN:")
}

/// One property parameter: `TYPE=WORK,VOICE`, `ENCODING=QUOTED-PRINTABLE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Param {
    /// Upper-cased.
    pub name: String,
    pub values: Vec<String>,
}

/// One property: `item1.TEL;TYPE=CELL:+1 555 0100`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContentLine {
    /// The group before the name (`item1`), lower-cased; empty when there is none.
    pub group: String,
    /// Upper-cased, without the group.
    pub name: String,
    pub params: Vec<Param>,
    /// As written: still encoded and escaped.
    pub value: String,
}

impl ContentLine {
    /// Parse an unfolded line; `None` for a line without a name or without a `:`.
    ///
    /// A parameter without a name (vCard 2.1: `TEL;WORK;VOICE:`) is a `TYPE`, or an `ENCODING` when
    /// it names one.
    pub(crate) fn parse(line: &str) -> Option<ContentLine> {
        // Every delimiter is ASCII, so the byte positions found here are char boundaries.
        let bytes = line.as_bytes();
        let stop = |from: usize, at: &[u8]| {
            bytes.get(from..).and_then(|b| b.iter().position(|c| at.contains(c))).map_or(bytes.len(), |i| from.saturating_add(i))
        };
        let mut pos = stop(0, b";:");
        let full = line.get(..pos)?.trim();
        let (group, name) = full.rsplit_once('.').unwrap_or(("", full));
        if name.is_empty() {
            return None;
        }
        let mut params = Vec::new();
        while bytes.get(pos) == Some(&b';') {
            let start = pos.saturating_add(1);
            pos = stop(start, b"=;:");
            let written = line.get(start..pos)?.trim().to_ascii_uppercase();
            let param = if bytes.get(pos) == Some(&b'=') {
                let mut values = Vec::new();
                while matches!(bytes.get(pos), Some(b'=' | b',')) {
                    let from = pos.saturating_add(1);
                    let value = if bytes.get(from) == Some(&b'"') {
                        let open = from.saturating_add(1);
                        let close = stop(open, b"\"");
                        // A quote that never closes: the line has no value.
                        bytes.get(close)?;
                        pos = stop(close, b",;:");
                        line.get(open..close)?
                    } else {
                        pos = stop(from, b",;:");
                        line.get(from..pos)?
                    };
                    if values.len() < MAX_PARAMS {
                        values.push(value.trim().to_string());
                    }
                }
                Param { name: written, values }
            } else if matches!(written.as_str(), "QUOTED-PRINTABLE" | "BASE64" | "B" | "7BIT" | "8BIT") {
                Param { name: "ENCODING".into(), values: vec![written] }
            } else {
                Param { name: "TYPE".into(), values: vec![written] }
            };
            if !param.name.is_empty() && param.values.iter().any(|v| !v.is_empty()) && params.len() < MAX_PARAMS {
                params.push(param);
            }
        }
        if bytes.get(pos) != Some(&b':') {
            return None;
        }
        Some(ContentLine {
            group: group.trim().to_ascii_lowercase(),
            name: name.trim().to_ascii_uppercase(),
            params,
            value: line.get(pos.saturating_add(1)..)?.to_string(),
        })
    }

    /// The first value of the parameter `name` (upper case).
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|p| p.name == name).and_then(|p| p.values.first()).map(String::as_str)
    }

    /// Every `TYPE`, upper-cased: `TYPE=work,voice`, `TYPE=work;TYPE=voice`, `TYPE="work,voice"`
    /// and the bare `WORK;VOICE` all give `WORK` and `VOICE`.
    pub(crate) fn types(&self) -> Vec<String> {
        let values = self.params.iter().filter(|p| p.name == "TYPE").flat_map(|p| p.values.iter());
        values.flat_map(|v| v.split(',')).map(|v| v.trim().to_ascii_uppercase()).filter(|v| !v.is_empty()).take(MAX_PARAMS).collect()
    }
}

/// Append `line` to `out` with CRLF, folded so no physical line is longer than 75 octets and no
/// character is split.
pub(crate) fn fold(out: &mut String, line: &str) {
    let mut rest = line;
    let mut room = FOLD_AT;
    while rest.len() > room {
        let head = prefix(rest, room);
        if head.is_empty() {
            break;
        }
        out.push_str(head);
        out.push_str("\r\n ");
        rest = rest.get(head.len()..).unwrap_or("");
        // The leading space counts.
        room = FOLD_AT - 1;
    }
    out.push_str(rest);
    out.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, v21: bool) -> Vec<String> {
        let mut cursor = Lines::new(text);
        std::iter::from_fn(|| cursor.next_line(v21)).collect()
    }

    #[test]
    fn unfolds_every_kind_of_line_break() {
        assert_eq!(lines("A:1\r\nB:2\nC:3\rD:4", false), ["A:1", "B:2", "C:3", "D:4"]);
        assert_eq!(lines("NOTE:Lunch \r\n with Ada\r\n", false), ["NOTE:Lunch with Ada"]);
        assert_eq!(lines("NOTE:Lun\n\tch\n  twice\n", false), ["NOTE:Lunch twice"]);
        assert_eq!(lines("\u{feff}BEGIN:VCARD\r\n\r\nEND:VCARD", false), ["BEGIN:VCARD", "", "END:VCARD"]);
        assert!(lines("", false).is_empty());
    }

    #[test]
    fn version_2_1_keeps_the_white_space_of_a_fold() {
        let text = "NOTE:This is a long\r\n description\r\n\tin three pieces\r\nFN:x";
        assert_eq!(lines(text, true), ["NOTE:This is a long description\tin three pieces", "FN:x"]);
        assert_eq!(lines(text, false), ["NOTE:This is a longdescriptionin three pieces", "FN:x"]);
    }

    #[test]
    fn quoted_printable_soft_breaks_join_lines() {
        let text = "NOTE;ENCODING=QUOTED-PRINTABLE:first=0D=0A=\r\nsecond =\r\n third= \r\nfourth\r\nFN:x\r\n";
        assert_eq!(lines(text, true), ["NOTE;ENCODING=QUOTED-PRINTABLE:first=0D=0Asecond  thirdfourth", "FN:x"]);
        // The bare 2.1 spelling, in lower case.
        assert_eq!(lines("note;quoted-printable:a=\nb\nFN:x", false), ["note;quoted-printable:ab", "FN:x"]);
        // Without the encoding an `=` at the end is just an `=`.
        assert_eq!(lines("NOTE:1+1=\r\nFN:x", false), ["NOTE:1+1=", "FN:x"]);
        // The parameters may themselves be folded before the `:` comes.
        assert_eq!(lines("NOTE;CHARSET=UTF-8;\r\n ENCODING=QUOTED-PRINTABLE:a=\r\nb", false), ["NOTE;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:ab"]);
        // A soft break at the very end of a card doesn't eat the END line, and one at the end of the text is harmless.
        assert_eq!(lines("NOTE;QUOTED-PRINTABLE:a=\r\nEND:VCARD\r\n", false), ["NOTE;QUOTED-PRINTABLE:a=", "END:VCARD"]);
        assert_eq!(lines("NOTE;QUOTED-PRINTABLE:a=", false), ["NOTE;QUOTED-PRINTABLE:a="]);
    }

    #[test]
    fn parses_groups_names_parameters_and_values() {
        let l = ContentLine::parse("Item1.email;type=INTERNET;Type=pref:nadia@example.org").unwrap();
        assert_eq!((l.group.as_str(), l.name.as_str(), l.value.as_str()), ("item1", "EMAIL", "nadia@example.org"));
        assert_eq!(l.types(), ["INTERNET", "PREF"]);
        let plain = ContentLine::parse("NOTE:Budget: phase two; hiring").unwrap();
        assert_eq!(
            (plain.group.as_str(), plain.name.as_str(), plain.params.len(), plain.value.as_str()),
            ("", "NOTE", 0, "Budget: phase two; hiring")
        );
        assert_eq!(ContentLine::parse("FN:").unwrap().value, "");
        for bad in ["no colon here", ":value without a name", "item1.:x", ";WORK:x", "TEL;TYPE=\"never closed:1", "   ", ""] {
            assert_eq!(ContentLine::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn types_come_in_every_spelling() {
        let types = |line: &str| ContentLine::parse(line).unwrap().types();
        assert_eq!(types("TEL;TYPE=WORK,VOICE:1"), ["WORK", "VOICE"]);
        assert_eq!(types("TEL;type=work;type=voice:1"), ["WORK", "VOICE"]);
        assert_eq!(types("TEL;WORK;VOICE:1"), ["WORK", "VOICE"]);
        assert_eq!(types("TEL;VALUE=uri;TYPE=\"voice,cell\";PREF=1:tel:+1-555-0100"), ["VOICE", "CELL"]);
        assert_eq!(types("TEL;TYPE=:1").len(), 0);
        assert_eq!(types("TEL:1").len(), 0);
        let bare = ContentLine::parse("NOTE;CHARSET=utf-8;QUOTED-PRINTABLE;;X-THING:a").unwrap();
        assert_eq!(bare.param("ENCODING"), Some("QUOTED-PRINTABLE"));
        assert_eq!(bare.param("CHARSET"), Some("utf-8"));
        assert_eq!(bare.types(), ["X-THING"]);
        assert_eq!(ContentLine::parse("PHOTO;BASE64;JPEG:AAAA").unwrap().param("ENCODING"), Some("BASE64"));
    }

    #[test]
    fn folds_at_75_octets_without_splitting_characters() {
        let line = format!("NOTE:{}", "é東🎉x".repeat(40));
        let mut out = String::new();
        fold(&mut out, &line);
        let physical: Vec<&str> = out.trim_end_matches("\r\n").split("\r\n").collect();
        assert!(physical.len() > 3);
        assert!(physical.iter().all(|l| l.len() <= 75), "{physical:?}");
        assert!(physical.iter().skip(1).all(|l| l.starts_with(' ')));
        assert_eq!(lines(&out, false), [line]);
        let mut exact = String::new();
        fold(&mut exact, &"x".repeat(76));
        assert_eq!(exact, format!("{}\r\n x\r\n", "x".repeat(75)));
    }

    #[test]
    fn enormous_lines_are_capped() {
        let text = format!("PHOTO;ENCODING=b:{}\r\n {}\r\nFN:after", "A".repeat(MAX_LINE + 5000), "B".repeat(1000));
        let got = lines(&text, false);
        assert_eq!(got.len(), 2);
        assert!(got[0].len() <= MAX_LINE);
        assert_eq!(got[1], "FN:after");
        // A quoted-printable value that never stops.
        let endless = format!("NOTE;QUOTED-PRINTABLE:{}", "é=\r\n".repeat(700_000));
        let got = lines(&endless, true);
        assert_eq!(got.len(), 1);
        assert!(got[0].len() <= MAX_LINE);
        assert_eq!(prefix("héllo", 2), "h");
    }

    proptest::proptest! {
        #[test]
        fn folding_then_unfolding_gives_the_line_back(line in "[^\r\n]{0,400}") {
            let mut out = String::new();
            fold(&mut out, &line);
            proptest::prop_assert!(out.split("\r\n").all(|l| l.len() <= 75));
            // A byte order mark at the very start of a text isn't part of its first line.
            proptest::prop_assert_eq!(lines(&out, false), vec![line.strip_prefix('\u{feff}').unwrap_or(&line).to_string()]);
        }

        #[test]
        fn any_text_splits_into_lines(text in proptest::prelude::any::<String>(), v21 in proptest::prelude::any::<bool>()) {
            for line in lines(&text, v21) {
                let _ = ContentLine::parse(&line).map(|l| l.types());
            }
        }
    }
}
