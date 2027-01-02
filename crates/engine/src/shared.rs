// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What another program shared with MailCraft, to start a message with (#3374): a subject, text
//! and web addresses, and files. The phone apps hand over text; on a computer what was shared comes
//! in one file ([`read`]), written by whatever takes it from the system (macOS's Share menu), which
//! MailCraft opens as it does any file handed to it:
//!
//! ```text
//! MailCraft share 1
//! {"subject"?: string, "text"?: string, "links"?: [string], "files"?: [{"name": string, "size": number}], "leftOut"?: number}
//! the bytes of each file, one after the other
//! ```
//!
//! It is hostile, as everything from outside is. It names no path, so it can't have a file attached
//! that isn't in it; whom the message is for, and from which account, are the owner's to say, so it
//! can't name them either (what else is in it is left alone); and nothing is sent, opened or fetched.

use std::io::{BufRead as _, BufReader, Read};

use serde::Deserialize;
use serde_json::json;

use crate::cmd::compose::{MAX_ATTACHMENT, MAX_ATTACHMENTS};
use crate::cmd::fail;
use crate::{CmdError, Session};

/// The extension of a file with what was shared.
pub const EXTENSION: &str = "mailcraftshare";
/// The first line of the file: what it is, and which kind of it.
const FIRST_LINE: &[u8] = b"MailCraft share 1\n";
/// The most bytes of the line that says what is in the file.
const MAX_HEAD: u64 = 4 << 20;
/// The most bytes of the files shared at once, together.
pub const MAX_FILES_SIZE: u64 = 256 << 20;
/// The most characters of shared text taken, the most web addresses in it made links, the most
/// characters of one, and the most of a subject.
const MAX_CHARS: usize = 100_000;
const MAX_LINKS: usize = 20;
const MAX_LINK: usize = 4_096;
const MAX_SUBJECT: usize = 500;
/// What stands for a picture in text: a body leaves it out of text it is given.
const PICTURE: char = '\u{fffc}';

/// What was shared, cleaned and within the limits of a message.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Shared {
    pub subject: String,
    /// The text, with the web addresses shared beside it on lines of their own.
    pub text: String,
    /// Those addresses, each as it was shared.
    pub links: Vec<String>,
    pub files: Vec<SharedFile>,
    /// How many things couldn't be shared (a folder, say).
    pub left_out: u32,
}

/// A file that was shared: its own name, and what is in it.
#[derive(Debug, PartialEq, Eq)]
pub struct SharedFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The line that says what is in the file. (A field it doesn't know, such as whom to write to, is
/// no reason to refuse it, and is not looked at.)
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Head {
    subject: String,
    text: String,
    links: Vec<String>,
    files: Vec<HeadFile>,
    left_out: u32,
}

#[derive(Deserialize)]
struct HeadFile {
    name: String,
    size: u64,
}

/// Read what was shared. Nothing is kept of a file that isn't whole: every byte it says is there
/// is, and no other.
pub fn read(from: impl Read) -> Result<Shared, CmdError> {
    let unknown = || fail("it isn't something this version of MailCraft can take");
    let damaged = || fail("it is damaged");
    let unread = |e: std::io::Error| fail(e.to_string());
    let mut from = BufReader::new(from);
    let mut first = Vec::new();
    from.by_ref().take(FIRST_LINE.len() as u64).read_to_end(&mut first).map_err(unread)?;
    if first != FIRST_LINE {
        return Err(unknown());
    }
    let mut line = Vec::new();
    from.by_ref().take(MAX_HEAD).read_until(b'\n', &mut line).map_err(unread)?;
    // (A list would be read as the fields in their order.)
    if line.last() != Some(&b'\n') || line.first() != Some(&b'{') {
        return Err(damaged());
    }
    let head: Head = serde_json::from_slice(&line).map_err(|_| damaged())?;
    if head.files.len() > MAX_ATTACHMENTS {
        return Err(failed!("more than {n} files were shared at once", n = MAX_ATTACHMENTS));
    }
    // What it says of its size is looked at before anything of that size is read.
    if head.files.iter().any(|f| f.size > MAX_ATTACHMENT as u64) {
        return Err(failed!("a file is larger than {mb} MB", mb = MAX_ATTACHMENT >> 20));
    }
    if head.files.iter().fold(0u64, |all, f| all.saturating_add(f.size)) > MAX_FILES_SIZE {
        return Err(failed!("the files are larger than {mb} MB together", mb = MAX_FILES_SIZE >> 20));
    }
    let mut files = Vec::new();
    for f in head.files {
        let mut bytes = Vec::new();
        from.by_ref().take(f.size).read_to_end(&mut bytes).map_err(unread)?;
        if bytes.len() as u64 != f.size {
            return Err(damaged());
        }
        files.push(SharedFile { name: crate::opening::file_name_or(&f.name, "attachment"), bytes });
    }
    if from.by_ref().take(1).read_to_end(&mut Vec::new()).map_err(unread)? != 0 {
        return Err(damaged());
    }
    let links: Vec<String> = head.links.into_iter().filter(|l| is_web_address(l)).take(MAX_LINKS).collect();
    let text = with_links(text(&head.text), &links);
    let shared = Shared { subject: subject(&head.subject), text, links, files, left_out: head.left_out };
    if shared == Shared::default() {
        return Err(fail("there is nothing in it"));
    }
    Ok(shared)
}

/// `text` with the web addresses of `links` it doesn't have, each on a line of its own after it.
fn with_links(mut text: String, links: &[String]) -> String {
    for link in links {
        if !web_addresses(&text, links).any(|(_, _, there)| there == link) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(link);
        }
    }
    text
}

/// Shared text as a body: line breaks are `\n`, no other control character but the tab is kept, and
/// it is cut to [`MAX_CHARS`]. Nor is [`PICTURE`], as the addresses in it are found by their place.
pub fn text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let kept = |c: &char| (!c.is_control() || matches!(c, '\n' | '\t')) && !is_bidi_control(*c) && *c != PICTURE;
    clip(&text, MAX_CHARS).chars().filter(kept).collect()
}

/// A header line's worth of a shared subject.
pub fn subject(subject: &str) -> String {
    let line: String = subject.chars().filter(|c| !is_bidi_control(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    clip(line.trim(), MAX_SUBJECT).to_string()
}

/// Make the web addresses in `text`, which the message being written `compose` starts with, links,
/// and put the caret before it. Those of `links` were shared by themselves ([`Shared::links`]).
pub fn link_addresses(s: &mut Session, compose: u64, text: &str, links: &[String]) {
    // A signature open in File › Signatures is what these commands would change, before a message.
    let signature = s.signature_edit.take();
    let (mut shared, mut others) = (links.to_vec(), 0);
    for (from, to, url) in web_addresses(text, links) {
        // However many the text has, each of those shared by themselves is a link once.
        if let Some(at) = shared.iter().position(|l| l == url) {
            shared.swap_remove(at);
        } else if others < MAX_LINKS {
            others += 1;
        } else {
            continue;
        }
        // A link that can't be made leaves its address as plain text.
        if s.run("compose.select", &json!({"compose": compose, "from": from, "to": to})).is_ok() {
            let _ = s.run("compose.link", &json!({"compose": compose, "url": url}));
        }
    }
    let _ = s.run("compose.select", &json!({"compose": compose, "from": 0, "to": 0}));
    s.signature_edit = signature;
}

/// `s` cut to at most `max` characters.
fn clip(s: &str, max: usize) -> &str {
    s.char_indices().nth(max).and_then(|(end, _)| s.get(..end)).unwrap_or(s)
}

/// The characters that override or isolate the direction of text (U+202A to U+202E, U+2066 to U+2069):
/// a sender could use them to make shared text read in another order than it is written.
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Whether `word` is a web address (`http` or `https`) in one piece.
fn is_web_address(word: &str) -> bool {
    // (Each by its own length: the letter after `http://` may be one of several bytes.)
    let is = |scheme: &str| word.len() > scheme.len() && word.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme));
    (is("http://") || is("https://"))
        && word.len() <= MAX_LINK
        && !word.chars().any(|c| c.is_whitespace() || c.is_control() || is_bidi_control(c) || c == PICTURE)
}

/// The web addresses in `text`, as the range of characters each takes and the address.
fn web_addresses<'a>(text: &'a str, links: &'a [String]) -> impl Iterator<Item = (usize, usize, &'a str)> {
    let mut next = 0usize;
    text.split(char::is_whitespace).filter_map(move |word| {
        let start = next;
        next += word.chars().count() + 1;
        let opened = word.trim_start_matches(['(', '<', '"', '\'']);
        let from = start + word.chars().count() - opened.chars().count();
        let address = address(opened, links)?;
        Some((from, from + address.chars().count(), address))
    })
}

/// The web address `word` starts with, without the punctuation of the sentence it is in. One of
/// `links` is whole, whatever it ends with: it was shared by itself.
fn address<'a>(word: &'a str, links: &'a [String]) -> Option<&'a str> {
    let ends = |c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '>' | '"' | '\'');
    let shared = links.iter().filter(|l| word.strip_prefix(l.as_str()).is_some_and(|after| after.chars().all(ends)));
    if let Some(link) = shared.max_by_key(|l| l.len()) {
        return Some(link);
    }
    let count = |c: char| word.chars().filter(|w| *w == c).count();
    let (opened, mut closed) = (count('('), count(')'));
    let address = word.trim_end_matches(|c| {
        // (A bracket the address opened itself is part of it: `…/Function_(mathematics)`.)
        let bracket = c == ')';
        let trimmed = ends(c) && (!bracket || closed > opened);
        closed = closed.saturating_sub(usize::from(bracket && trimmed));
        trimmed
    });
    is_web_address(address).then_some(address)
}
