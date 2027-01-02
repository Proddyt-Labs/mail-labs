// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! OpenPGP armour (RFC 9580 §6.2) and the Cleartext Signature Framework (RFC 9580 §7), read
//! here rather than in rPGP so that every size is ours to cap: the lines of a block are found,
//! its base64 is decoded up to a limit, and a cleartext-signed text is given back as the bytes
//! that were signed. Linear in the input; nothing here fails on any bytes.

use mailcraft_charset::base64::STANDARD;

use crate::mime;

/// The kinds of armour block this crate reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Signature,
    PublicKey,
    PrivateKey,
    /// An encrypted (or otherwise whole) OpenPGP message.
    Message,
}

impl Kind {
    fn label(self) -> &'static [u8] {
        match self {
            Kind::Message => b"MESSAGE",
            Kind::Signature => b"SIGNATURE",
            Kind::PublicKey => b"PUBLIC KEY BLOCK",
            Kind::PrivateKey => b"PRIVATE KEY BLOCK",
        }
    }
}

/// One line of `text`: its bytes without the line break, and without the white space it ends
/// in as well.
struct Line<'a> {
    raw: &'a [u8],
    text: &'a [u8],
    /// Where it starts in the text, and where the next line starts.
    start: usize,
    next: usize,
}

fn lines(text: &[u8]) -> impl Iterator<Item = Line<'_>> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        if at >= text.len() {
            return None;
        }
        let rest = text.get(at..).unwrap_or_default();
        let len = rest.iter().position(|b| *b == b'\n');
        let raw = rest.get(..len.unwrap_or(rest.len())).unwrap_or_default();
        let start = at;
        at = len.map_or(text.len(), |n| at.saturating_add(n).saturating_add(1));
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        Some(Line { raw, text: trim_end(raw), start, next: at })
    })
}

/// `line` without the spaces, tabs and CR it ends in.
pub(crate) fn trim_end(line: &[u8]) -> &[u8] {
    let end = line.iter().rposition(|b| !matches!(b, b' ' | b'\t' | b'\r')).map_or(0, |i| i.saturating_add(1));
    line.get(..end).unwrap_or_default()
}

fn marker(edge: &[u8], label: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(label.len().saturating_add(20));
    m.extend_from_slice(b"-----");
    m.extend_from_slice(edge);
    m.extend_from_slice(b" PGP ");
    m.extend_from_slice(label);
    m.extend_from_slice(b"-----");
    m
}

/// The decoded contents of every armour block of `kind` in `text`, at most `max_blocks`, each
/// at most `limit` bytes (a larger one is skipped). A byte-order mark before a line is allowed.
pub(crate) fn blocks(text: &[u8], kind: Kind, max_blocks: usize, limit: usize) -> Vec<Vec<u8>> {
    let begin = marker(b"BEGIN", kind.label());
    let end = marker(b"END", kind.label());
    let mut out = Vec::new();
    if max_blocks == 0 {
        return out;
    }
    let mut inside: Option<Body> = None;
    for line in lines(text) {
        let line_text = line.text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line.text);
        match inside.as_mut() {
            None if line_text == begin.as_slice() => inside = Some(Body::new(limit)),
            None => {}
            Some(body) if line_text == end.as_slice() => {
                if let Some(bytes) = body.finish() {
                    out.push(bytes);
                    if out.len() >= max_blocks {
                        return out;
                    }
                }
                inside = None;
            }
            Some(body) if line_text == begin.as_slice() => *body = Body::new(limit),
            Some(body) => body.line(line_text),
        }
    }
    out
}

/// The base64 of one block as its lines come: armour headers until the first empty line, then
/// data until the checksum line (`=` and four characters), which RFC 9580 lets a reader ignore.
struct Body {
    in_headers: bool,
    data: Vec<u8>,
    limit: usize,
    too_large: bool,
    done: bool,
    /// Every line is armour's: a header (`Name: value`), base64, the checksum. Words anywhere
    /// else in the block would be shown and are nobody's.
    clean: bool,
    /// It has armour headers.
    headers: bool,
    /// How long the first line of the base64 is, and how long the last one so far.
    width: usize,
    last: usize,
    /// The base64 is in lines as programs write them: no blank one, and each as long as the first
    /// but the last, which may be shorter.
    even: bool,
    /// The checksum line, without its `=`.
    checksum: Option<Vec<u8>>,
}

impl Body {
    fn new(limit: usize) -> Body {
        Body {
            in_headers: true,
            data: Vec::new(),
            limit,
            too_large: false,
            done: false,
            clean: true,
            headers: false,
            width: 0,
            last: 0,
            even: true,
            checksum: None,
        }
    }

    fn line(&mut self, line: &[u8]) {
        self.clean &= self.is_armour(line);
        self.even &= self.in_headers || !line.is_empty();
        if self.done || self.too_large {
            return;
        }
        if self.in_headers {
            if line.is_empty() {
                self.in_headers = false;
                return;
            }
            // Armour without headers or the empty line after them: data from the first line.
            if line.contains(&b':') {
                self.headers = true;
                return;
            }
            self.in_headers = false;
        }
        if let Some(checksum) = line.strip_prefix(b"=") {
            self.done = true;
            self.checksum = Some(checksum.to_vec());
            return;
        }
        // Four characters of base64 are three bytes: stop collecting well before the limit.
        if self.data.len().saturating_add(line.len()) / 4 * 3 > self.limit {
            self.too_large = true;
            return;
        }
        self.data.extend_from_slice(line);
        self.even &= self.last == self.width;
        if self.width == 0 {
            self.width = line.len();
        }
        self.even &= line.len() <= self.width;
        self.last = line.len();
    }

    /// Whether the block shows `bytes`, which it was decoded to, as a program writes them and in no
    /// other way: the one base64 they have, in even lines of a usual length, and their own checksum
    /// if there is one. Line breaks, spaces, stray bits or a checksum of a sender's choosing could
    /// spell words, and nobody signed them (GHSA-fq73-px8r-vrp4).
    fn as_written(&self, bytes: &[u8]) -> bool {
        let one_line = self.data.len() == self.width;
        self.even
            && (one_line && self.width <= *LINE_LENGTHS.end() || LINE_LENGTHS.contains(&self.width))
            && self.data == STANDARD.encode(bytes).as_bytes()
            && self.checksum.as_ref().is_none_or(|sum| *sum == STANDARD.encode(crc24(bytes)).as_bytes())
    }

    /// Whether `line`, which comes next, is one that belongs in armour (RFC 9580 §6.2).
    fn is_armour(&self, line: &[u8]) -> bool {
        let base64 = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/');
        if line.is_empty() {
            return true;
        }
        if self.done {
            return false;
        }
        if self.in_headers && line.contains(&b':') {
            return line.split(|b| *b == b':').next().is_some_and(|name| !name.is_empty() && name.iter().all(u8::is_ascii_graphic));
        }
        match line.strip_prefix(b"=") {
            Some(checksum) => checksum.len() == 4 && checksum.iter().all(base64),
            // (`=` only as the padding at the end.)
            None => {
                let data = line.iter().rposition(|b| *b != b'=').map_or(0, |i| i.saturating_add(1));
                // Nothing is decoded past the padding: more after it is only shown.
                let ended = self.data.last() == Some(&b'=');
                !ended && line.len().saturating_sub(data) <= 2 && line.iter().take(data).all(base64)
            }
        }
    }

    fn finish(&mut self) -> Option<Vec<u8>> {
        if self.too_large {
            return None;
        }
        let bytes = mime::base64(&self.data);
        (!bytes.is_empty() && bytes.len() <= self.limit).then_some(bytes)
    }
}

/// How long the lines of base64 are that programs write (GnuPG's are 64; RFC 9580 §6.2 allows 76).
const LINE_LENGTHS: std::ops::RangeInclusive<usize> = 60..=76;

/// The checksum of an armour block (RFC 9580 §6.1.1).
fn crc24(bytes: &[u8]) -> [u8; 3] {
    let crc = bytes.iter().fold(0x00B7_04CE_u32, |crc, byte| {
        (0..8).fold(crc ^ (u32::from(*byte) << 16), |crc, _| if crc & 0x0080_0000 == 0 { crc << 1 } else { (crc << 1) ^ 0x0186_4CFB } & 0x00FF_FFFF)
    });
    let [_, a, b, c] = crc.to_be_bytes();
    [a, b, c]
}

/// The hash names a `Hash:` armour header may give (RFC 9580 §7.1, the names of §9.5).
const HASH_NAMES: [&[u8]; 9] = [b"MD5", b"SHA1", b"RIPEMD160", b"SHA224", b"SHA256", b"SHA384", b"SHA512", b"SHA3-256", b"SHA3-512"];

/// Whether `line` is a `Hash:` header whose value is nothing but hash names, separated by
/// commas: any other words there would be shown and aren't signed.
fn hash_header(line: &[u8]) -> bool {
    let Some(value) = line.strip_prefix(b"Hash:") else { return false };
    value.split(|b| *b == b',').all(|name| {
        let name = name.trim_ascii();
        HASH_NAMES.iter().any(|known| name.eq_ignore_ascii_case(known))
    })
}

/// Whether a `Hash:` line, which is shown and which no signature covers, is no more than a program
/// writes: longer, or with other white space than spaces, it could put the signed words out of sight
/// or show lines of its own (GHSA-hjjv-cgj7-696q).
fn short(line: &[u8]) -> bool {
    line.len() <= MAX_HASH && line.iter().all(|b| b.is_ascii_graphic() || *b == b' ')
}

/// How long a `Hash:` line may be: every name of [`HASH_NAMES`] fits in it.
const MAX_HASH: usize = 80;

/// A cleartext-signed text (RFC 9580 §7): the bytes that were signed and the decoded
/// signature block after them.
#[derive(Debug)]
pub(crate) struct Cleartext {
    /// The text as it was signed: dash-escaping undone, white space at each line's end removed,
    /// lines joined by CR LF and no line break after the last one.
    pub(crate) signed: Vec<u8>,
    /// The signature packets, decoded from their armour.
    pub(crate) signature: Vec<u8>,
    /// Where the block is in the text: from its first line to the end of its last.
    pub(crate) span: (usize, usize),
    /// Nothing but a little white space ([`MAX_BLANK`]) around the block, and so no other block: the
    /// block is the text.
    pub(crate) alone: bool,
    /// Its armour headers are `Hash:` lines only, no line of the signed text is unescaped armour,
    /// and its signature block holds nothing but armour. One that isn't would show words that
    /// aren't signed, so it can't be checked.
    pub(crate) well_formed: bool,
    /// Something else shown in the block could be a sender's words, and isn't signed, so that the
    /// signature is of only part of the text: a `Hash:` line that is no program's ([`short`]), any
    /// armour header in the signature block (`Version:`, `Comment:`, RFC 9580 §6.2.2), a signature block spelled otherwise than a program writes it ([`Body::as_written`]), a `- `
    /// before a line that needed none, or more white space at a line's end than programs leave
    /// ([`padded`]).
    pub(crate) unsigned: bool,
}

/// How many bytes of white space there may be before a block, and after it: a few line ends. Nobody
/// signed them, and enough of them would put the signed words out of sight (GHSA-fq73-px8r-vrp4).
const MAX_BLANK: usize = 16;

/// How many spaces and tabs a line may end in, which aren't signed either (§7.2).
const MAX_TRAILING: usize = 80;

/// Whether the white space `line` ends in, which nobody signed, is more than a program leaves: a CR
/// beside the one of its line end is shown as a line of its own.
fn padded(line: &Line<'_>) -> bool {
    let space = line.raw.get(line.text.len()..).unwrap_or_default();
    space.len() > MAX_TRAILING || space.contains(&b'\r')
}

/// The first cleartext-signed text in `text`, if there is a whole one: `-----BEGIN PGP SIGNED
/// MESSAGE-----`, its `Hash:` headers and an empty line, the text, and a signature block, which
/// may be at most `limit` bytes.
pub(crate) fn cleartext(text: &[u8], limit: usize) -> Option<Cleartext> {
    let begin = marker(b"BEGIN", b"SIGNED MESSAGE");
    let sig_begin = marker(b"BEGIN", Kind::Signature.label());
    let sig_end = marker(b"END", Kind::Signature.label());
    #[derive(PartialEq)]
    enum At {
        Before,
        Headers,
        Text,
        Signature,
    }
    let mut at = At::Before;
    let mut signed: Vec<u8> = Vec::new();
    let mut first_line = true;
    let mut body = Body::new(limit);
    let mut hash = false;
    let (mut start, mut alone, mut well_formed, mut unsigned) = (0usize, true, true, false);
    for line in lines(text) {
        let line_text = line.text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line.text);
        unsigned |= padded(&line);
        match at {
            At::Before if line_text == begin.as_slice() => {
                at = At::Headers;
                start = line.start;
                alone &= start <= MAX_BLANK;
            }
            At::Before => alone &= line_text.iter().all(u8::is_ascii_whitespace),
            // RFC 9580 §7.1: `Hash:` lines (or none, in newer writers), then an empty line.
            // Anything else there would be shown and isn't signed.
            At::Headers if line_text.is_empty() => at = At::Text,
            At::Headers => {
                let names = hash_header(line_text);
                well_formed &= names;
                // (Given twice, it is more than a program has to say.)
                unsigned |= hash || !names || !short(line_text);
                hash = true;
            }
            At::Text if line_text == sig_begin.as_slice() => at = At::Signature,
            At::Text => {
                if !first_line {
                    signed.extend_from_slice(b"\r\n");
                }
                first_line = false;
                // Dash-escaping undone (§7.1), then the white space the line ends in removed
                // (§7.2). Every line that starts with a dash is escaped: one that isn't is
                // armour where text belongs.
                let raw = line.raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line.raw);
                if raw.starts_with(b"-") && !raw.starts_with(b"- ") {
                    well_formed = false;
                }
                let text = raw.strip_prefix(b"- ").unwrap_or(raw);
                // Only a line that starts with a dash has to be escaped, and one that starts with
                // `From ` often is (§7.1). Any other may be, and then shows a dash nobody signed.
                unsigned |= text.len() < raw.len() && !text.starts_with(b"-") && !text.starts_with(b"From ");
                signed.extend_from_slice(trim_end(text));
            }
            At::Signature if line_text == sig_end.as_slice() => {
                let signature = body.finish()?;
                well_formed &= body.clean;
                let after = text.get(line.next..).unwrap_or_default();
                alone &= after.len() <= MAX_BLANK && after.iter().all(u8::is_ascii_whitespace);
                unsigned |= body.headers || !body.as_written(&signature);
                return Some(Cleartext { signed, signature, span: (start, line.next), alone, well_formed, unsigned });
            }
            At::Signature => body.line(line_text),
        }
    }
    None
}
