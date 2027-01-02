// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text of an attachment, for the word index (#2166, stage 1): Office Open XML documents
//! (`.docx`, `.xlsx`, `.pptx` and their macro-enabled twins) and the plain-text family. PDF is
//! stage 2 and deliberately not here.
//!
//! Everything read here is hostile until proven otherwise, so the module holds to these rules:
//!
//! - **Never a panic.** Every offset into the container is checked; a container that is cut,
//!   lying or not what its name says is an [`Err`], and the words of the error are all it
//!   costs. A document part whose XML doesn't parse to its end gives the text read before the
//!   first error — what was said is still true, and bounded like everything else.
//! - **Bounded.** At most [`MAX_INPUT`] bytes are looked at, at most [`MAX_MEMBERS`] members of
//!   a container are opened, a member yields at most [`MAX_MEMBER_OUT`] bytes of text and a
//!   whole file at most [`MAX_TOTAL_OUT`], of which at most [`MAX_TEXT`] characters are kept.
//!   No more compressed bytes are inflated, all members together, than the container holds
//!   (members that share one stream are not each inflated in full). A zip bomb ends at a cap,
//!   not in memory.
//! - **Fresh from the specs.** The container is read as ECMA-376 / APPNOTE.TXT describe it
//!   (End of Central Directory, central directory, local headers; methods *stored* and
//!   *deflate* only), the documents as OOXML's main parts say (`word/document.xml`,
//!   `xl/sharedStrings.xml` and `xl/worksheets/*`, `ppt/slides/*`). Nothing here comes from
//!   another mail or office program's code.

use std::io::Read;

/// Most bytes of an attachment looked at at all.
pub const MAX_INPUT: usize = 25 << 20;
/// Most characters of text kept of one attachment.
pub const MAX_TEXT: usize = 200_000;
/// Most members of a container opened.
const MAX_MEMBERS: usize = 200;
/// Most bytes one member gives, decompressed.
const MAX_MEMBER_OUT: usize = 8 << 20;
/// Most bytes a whole container gives, decompressed.
const MAX_TOTAL_OUT: usize = 24 << 20;

/// Text formats read as they are (decoded by [`mailcraft_charset`]), by file extension.
const TEXT_EXT: &[&str] = &["txt", "csv", "log", "md", "json", "xml", "ics", "vcf", "ini", "cfg", "yaml", "yml", "sql", "rtf"];

/// The text of the attachment `name` of type `mime` whose bytes are `data`, bounded as the
/// module's documentation says. `Err` says in a few words why there is none; a file whose kind
/// is not read has an empty text and no error.
pub fn text(name: &str, mime: &str, data: &[u8]) -> Result<String, &'static str> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    if data.len() > MAX_INPUT {
        return Err("larger than the input cap");
    }
    if matches!(ext.as_str(), "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm") {
        return office_text(&ext, data);
    }
    let _ = mime;
    if TEXT_EXT.contains(&ext.as_str()) {
        // `guess` decodes: UTF-8 when the bytes are valid UTF-8, else Windows-1252.
        return Ok(cap(mailcraft_charset::guess(data)));
    }
    Ok(String::new())
}

fn cap(text: String) -> String {
    if text.chars().count() <= MAX_TEXT {
        return text;
    }
    text.chars().take(MAX_TEXT).collect()
}

// ---- Office Open XML ----

/// The text of the OOXML document `data` of kind `ext`: the main part(s) of its kind, tags
/// taken off, in the order the container lists them.
fn office_text(ext: &str, data: &[u8]) -> Result<String, &'static str> {
    let wanted: fn(&str) -> bool = match ext {
        "docx" | "docm" => |name| name == "word/document.xml",
        "xlsx" | "xlsm" => |name| name == "xl/sharedStrings.xml" || (name.starts_with("xl/worksheets/") && name.ends_with(".xml")),
        _ => |name| name.starts_with("ppt/slides/") && name.ends_with(".xml"),
    };
    let mut zip = Zip::open(data)?;
    let mut out = String::new();
    let mut total_out = 0usize;
    let mut opened = 0usize;
    let mut chars = 0usize;
    // Compressed bytes inflated, all members together: entries of the directory may all point at
    // one stream (that gives nothing, so `total_out` never grows), and each would be inflated in
    // full. No more than the container itself holds is read.
    let mut comp_read = 0usize;
    while let Some(member) = zip.next()? {
        if !wanted(member.name()) {
            continue;
        }
        opened += 1;
        if opened > MAX_MEMBERS {
            break;
        }
        comp_read = comp_read.saturating_add(member.comp);
        if comp_read > data.len() {
            // The first part alone is more than the file holds: the container is corrupt.
            if out.is_empty() {
                return Err("member past the end");
            }
            break;
        }
        let bytes = member.read_capped(MAX_MEMBER_OUT.min(MAX_TOTAL_OUT.saturating_sub(total_out)))?;
        total_out = total_out.saturating_add(bytes.len());
        let piece = xml_text(&bytes);
        // Counted in characters, as `cap` counts: bytes would stop a non-ASCII document early.
        chars = chars.saturating_add(piece.chars().count()).saturating_add(1);
        out.push_str(&piece);
        out.push('\n');
        if chars >= MAX_TEXT || total_out >= MAX_TOTAL_OUT {
            break;
        }
    }
    if opened == 0 {
        // A document of this kind has its main part; a container without one isn't it.
        return Err("no document part of its kind");
    }
    Ok(cap(out))
}

/// The character data of the XML document `bytes`, entities resolved and whitespace collapsed.
/// A document that doesn't parse gives what was read before the first error.
fn xml_text(bytes: &[u8]) -> String {
    // A part may be UTF-16 (XML 1.0 §4.3.3, Appendix F); the reader below reads UTF-8.
    let utf8 = utf16_to_utf8(bytes);
    let bytes = utf8.as_deref().map_or(bytes, str::as_bytes);
    let mut raw = String::new();
    let mut reader = quick_xml::Reader::from_reader(std::io::BufReader::new(bytes));
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(quick_xml::events::Event::Text(e)) => {
                raw.push_str(&e.xml_content(quick_xml::XmlVersion::Implicit1_0));
                if raw.len() >= MAX_MEMBER_OUT {
                    break;
                }
            }
            // quick-xml gives a reference (`&amp;`, `&#252;`) as an event of its own.
            Ok(quick_xml::events::Event::GeneralRef(e)) => {
                let name = e.xml_content(quick_xml::XmlVersion::Implicit1_0);
                let ch = match name.as_ref() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ => match name.as_ref().strip_prefix('#') {
                        Some(digits) => {
                            let (digits, radix) = match digits.strip_prefix(['x', 'X']) {
                                Some(hex) => (hex, 16),
                                None => (digits, 10),
                            };
                            u32::from_str_radix(digits, radix).ok().and_then(char::from_u32)
                        }
                        None => None,
                    },
                };
                if let Some(c) = ch {
                    raw.push(c);
                }
            }
            Ok(quick_xml::events::Event::CData(e)) => {
                raw.push_str(&e.xml_content(quick_xml::XmlVersion::Implicit1_0));
                if raw.len() >= MAX_MEMBER_OUT {
                    break;
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                // Block ends separate words (a paragraph, a table row or cell, a shared
                // string, a sheet row or cell); an inline end must not — Word splits a run in
                // the middle of a word as it pleases ("In" + "voice" is "Invoice").
                let name = e.name();
                let local = name.local_name();
                if matches!(local.as_ref(), "p" | "tr" | "tc" | "si" | "row" | "c") {
                    raw.push(' ');
                }
            }
            // Word's tab and line breaks stand between words too, written empty (`<w:tab/>`)
            // or as a pair (`<w:tab></w:tab>`).
            Ok(quick_xml::events::Event::Empty(e) | quick_xml::events::Event::Start(e)) => {
                let name = e.name();
                if matches!(name.local_name().as_ref(), "tab" | "br" | "cr") {
                    raw.push(' ');
                }
            }
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    // One space where the document had any whitespace, none at the ends.
    let mut out = String::with_capacity(raw.len().min(MAX_MEMBER_OUT));
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The XML document `bytes` as UTF-8 when it is UTF-16, known by its byte order mark or, without
/// one, by how `<?` begins it (XML 1.0 Appendix F); `None` for anything else, which is read as it
/// is. At most [`MAX_MEMBER_OUT`] bytes of text come out; an unpaired surrogate becomes U+FFFD.
fn utf16_to_utf8(bytes: &[u8]) -> Option<String> {
    let (little, body) = match bytes {
        [0xFF, 0xFE, rest @ ..] => (true, rest),
        [0xFE, 0xFF, rest @ ..] => (false, rest),
        [0x3C, 0x00, 0x3F, 0x00, ..] => (true, bytes),
        [0x00, 0x3C, 0x00, 0x3F, ..] => (false, bytes),
        _ => return None,
    };
    // (An odd last byte is no unit, and is dropped.)
    let units = body.as_chunks::<2>().0.iter().map(|&pair| if little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) });
    let mut out = String::with_capacity(body.len().min(MAX_MEMBER_OUT));
    for c in char::decode_utf16(units) {
        let c = c.unwrap_or(char::REPLACEMENT_CHARACTER);
        if out.len().saturating_add(c.len_utf8()) > MAX_MEMBER_OUT {
            break;
        }
        out.push(c);
    }
    Some(out)
}

// ---- the container, from APPNOTE.TXT ----

/// A ZIP archive read from `data` in memory: the central directory found from the end, each
/// member's bytes inflated on request, every offset checked.
struct Zip<'a> {
    data: &'a [u8],
    /// Where the central directory starts, and the offset of the entry read next.
    at: usize,
    left: u64,
}

impl<'a> Zip<'a> {
    /// The archive in `data`, by its End of Central Directory record. `Err` for what isn't one.
    /// A candidate is believed only when what it says holds (the directory it names lies inside
    /// `data` and, when it has entries, starts as an entry does): a comment may itself end with
    /// the record's signature.
    fn open(data: &'a [u8]) -> Result<Zip<'a>, &'static str> {
        // The record is 22 bytes and may be followed by a comment of up to 65535 bytes.
        let from = data.len().saturating_sub(22 + 65535);
        for at in (from..data.len().saturating_sub(3)).rev() {
            if !signed(data, at, b"PK\x05\x06") {
                continue;
            }
            let (Some(count), Some(cd_at)) = (u16le(data, at + 10), u32le(data, at + 16)) else { continue };
            let (count, cd_at) = (u64::from(count), cd_at as usize);
            if cd_at == 0xFFFF_FFFF {
                return Err("zip64 not read");
            }
            let inside = cd_at.checked_add(4).is_some_and(|end| end <= data.len());
            let starts_right = count == 0 || signed(data, cd_at, b"PK\x01\x02");
            if inside && starts_right {
                return Ok(Zip { data, at: cd_at, left: count });
            }
        }
        Err("no end of central directory")
    }

    /// The next member, or `None` at the end of the directory.
    fn next(&mut self) -> Result<Option<Member<'a>>, &'static str> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        let at = self.at;
        if !signed(self.data, at, b"PK\x01\x02") {
            return Err("central directory entry expected");
        }
        let method = u16le(self.data, at + 10).ok_or("cut short")?;
        let comp = u32le(self.data, at + 20).ok_or("cut short")? as usize;
        let name_len = u16le(self.data, at + 28).ok_or("cut short")? as usize;
        let extra_len = u16le(self.data, at + 30).ok_or("cut short")? as usize;
        let comment_len = u16le(self.data, at + 32).ok_or("cut short")? as usize;
        let local_at = u32le(self.data, at + 42).ok_or("cut short")? as usize;
        let name = at
            .checked_add(46)
            .and_then(|from| self.data.get(from..from.checked_add(name_len)?))
            .and_then(|n| std::str::from_utf8(n).ok())
            .ok_or("member name unreadable")?;
        self.at = at.checked_add(46 + name_len + extra_len + comment_len).ok_or("entry too long")?;
        Ok(Some(Member { data: self.data, name, method, comp, local_at }))
    }
}

/// One member of the directory: its name, and its bytes when asked for.
struct Member<'a> {
    data: &'a [u8],
    name: &'a str,
    method: u16,
    comp: usize,
    local_at: usize,
}

impl<'a> Member<'a> {
    fn name(&self) -> &str {
        self.name
    }

    /// The member's bytes, at most `cap` of them; more is cut, not an error.
    fn read_capped(&self, cap: usize) -> Result<Vec<u8>, &'static str> {
        // The local header repeats name and extra with lengths of their own (APPNOTE 4.3.6).
        let at = self.local_at;
        if !signed(self.data, at, b"PK\x03\x04") {
            return Err("local header expected");
        }
        let name_len = u16le(self.data, at + 26).ok_or("cut short")? as usize;
        let extra_len = u16le(self.data, at + 28).ok_or("cut short")? as usize;
        let start = at.checked_add(30 + name_len + extra_len).ok_or("local header too long")?;
        let body = self.data.get(start..start.checked_add(self.comp).ok_or("member too long")?).ok_or("member past the end")?;
        match self.method {
            0 => Ok(body.get(..cap).unwrap_or(body).to_vec()),
            8 => {
                let mut out = Vec::with_capacity(cap.min(1 << 20));
                flate2::read::DeflateDecoder::new(body).take(cap as u64).read_to_end(&mut out).map_err(|_| "deflate stream broken")?;
                Ok(out)
            }
            _ => Err("compression method not read"),
        }
    }
}

/// Whether `data` holds the signature `sig` at `at`. An offset a hostile container gives may be
/// near `usize::MAX` on a 32-bit target: its end is checked before it is used, never wrapped.
fn signed(data: &[u8], at: usize, sig: &[u8; 4]) -> bool {
    at.checked_add(4).and_then(|end| data.get(at..end)) == Some(sig.as_slice())
}

fn u16le(data: &[u8], at: usize) -> Option<u16> {
    let b = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

fn u32le(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([*b.first()?, *b.get(1)?, *b.get(2)?, *b.get(3)?]))
}

#[cfg(test)]
#[path = "attext_tests.rs"]
mod tests;
