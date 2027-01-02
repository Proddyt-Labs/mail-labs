// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What went wrong with a file, said with the file's name and not where it is (D7): a path names the
//! owner's account on the computer and their folders, and the window may be in a screenshot or a
//! shared screen. The engine's errors carry the whole path, which is what a log and a script want;
//! the window puts them through [`names_only`] on their way to the owner.
//!
//! What is meant to say where something is keeps saying it: the recent files, Open MailCraft's data
//! folder, and the lists of what a removal of the data, or of a mailbox's copies in the clear, left behind, which the
//! owner is to remove.

const EITHER: &[char] = &['\\', '/'];
const SLASH: &[char] = &['/'];

/// `text` with every whole path in it (`/home/ada/mail/a.mailcraft`, `C:\Users\ada\a.mailcraft`,
/// `\\server\share\a.mailcraft`) cut to its last part. A web address and a lone `/` are left.
///
/// A path may have spaces in it, so it is taken to go on until what ends one in our own texts: a
/// colon and a space, a quote or bracket, a line's end, or another path. Of two readings the longer
/// path is taken: a word too many is lost rather than a folder shown.
pub(crate) fn names_only(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut before: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        if let Some(separators) = path_starts(before, rest) {
            let (path, after) = rest.split_at_checked(path_ends(rest)).unwrap_or((rest, ""));
            let trimmed = path.trim_end();
            out.push_str(trimmed.trim_end_matches(separators).rsplit(separators).next().unwrap_or(""));
            out.push_str(path.get(trimmed.len()..).unwrap_or(""));
            before = path.chars().next_back();
            rest = after;
            continue;
        }
        out.push(c);
        before = Some(c);
        rest = rest.get(c.len_utf8()..).unwrap_or("");
    }
    out
}

/// Whether a whole path of two parts at least starts here, after `before`: what separates its parts.
fn path_starts(before: Option<char>, rest: &str) -> Option<&'static [char]> {
    if before.is_some_and(|c| c.is_alphanumeric() || "/\\:.-_~@&=%".contains(c)) {
        return None;
    }
    let mut chars = rest.chars();
    let (first, second, third) = (chars.next()?, chars.next(), chars.next());
    let drive = first.is_ascii_alphabetic() && second == Some(':') && third.is_some_and(|c| EITHER.contains(&c));
    if drive || (first == '\\' && second == Some('\\')) {
        return Some(EITHER);
    }
    // (`/ 5`, `//example.org` and `/b` alone are none.)
    let named = first == '/' && second.is_some_and(|c| !c.is_whitespace() && c != '/');
    (named && rest.get(1..path_ends(rest)).is_some_and(|path| path.contains('/'))).then_some(SLASH)
}

/// Where the path that starts `rest` ends, in bytes (never 0).
fn path_ends(rest: &str) -> usize {
    let mut before = None;
    for (at, c) in rest.char_indices() {
        let last_of_word = rest.get(at + c.len_utf8()..).unwrap_or("").chars().next().is_none_or(char::is_whitespace);
        let ends = match c {
            '\n' | '\r' | '"' | '\u{201c}' | '\u{201d}' | '`' | '<' | '>' | '|' | ')' | ']' => true,
            ':' | ';' | ',' => last_of_word,
            // Another path, after a space.
            '/' | '\\' => before.is_some_and(char::is_whitespace),
            _ => false,
        };
        if ends && at > 0 {
            return at;
        }
        before = Some(c);
    }
    rest.len()
}

#[cfg(test)]
#[path = "file_names_tests.rs"]
mod tests;
