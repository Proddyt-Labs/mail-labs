// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Content lines (iCalendar, vCard) that a writer folded in the middle of a UTF-8 character.
//!
//! A long line of an iCalendar or vCard file is folded: a line break and a space or a tab go in,
//! and the reader takes them out again. Very simple writers fold after 75 bytes wherever that is,
//! and so cut a character in two; RFC 5545 §3.1 and RFC 6350 §3.2 ask the reader to put the
//! sequence back together. Bytes turned into text before the folds come out, or line by line,
//! make each half a wrong character of its own: U+FFFD, or Windows-1252 where the set is guessed.

use std::borrow::Cow;

use encoding_rs::UTF_8;

/// How [`crate::decode`] reads bytes in a character set, as far as a cut UTF-8 character goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    /// As UTF-8, with U+FFFD for what isn't: UTF-8 by any of its names, and a set `decode`
    /// doesn't know.
    Utf8,
    /// As UTF-8 when the bytes are, else as Windows-1252 ([`crate::guess`]): no set named, or
    /// US-ASCII by any of its names.
    Guessed,
    /// In a set that isn't UTF-8, where no character is cut the UTF-8 way.
    Other,
}

/// How [`crate::decode`] reads bytes in the set `label` names, by the same names and rules: a
/// reader mends the folds ([`mended`], [`split_character`]) of text read as UTF-8 or guessed, and
/// of no other.
pub fn reading(label: &str) -> Reading {
    let label = crate::normalised(label);
    if crate::guessed(&label) {
        Reading::Guessed
    } else if crate::encoding(&label).is_none_or(|set| set == UTF_8) {
        Reading::Utf8
    } else {
        Reading::Other
    }
}

/// How far into `after`, what comes after a fold's space or tab, the UTF-8 character that `before`
/// stops in the middle of goes on: the bytes that finish it, and the folds (line break, then a
/// space or a tab) between them when a line holds less than the rest of it. 0 when `before` doesn't
/// stop inside a character, or when what comes after doesn't finish one UTF-8 allows.
pub fn split_character(before: &[u8], after: &[u8]) -> usize {
    // A character is at most four bytes, so one that isn't finished began at most three back.
    let from = before.len().saturating_sub(3);
    let Some(start) = (from..before.len()).rev().find(|&i| before.get(i).is_some_and(|b| !(0x80..=0xBF).contains(b))) else {
        return 0;
    };
    let begun = before.get(start..).unwrap_or(&[]);
    let width: usize = match begun.first() {
        Some(0xC2..=0xDF) => 2,
        Some(0xE0..=0xEF) => 3,
        Some(0xF0..=0xF4) => 4,
        _ => return 0,
    };
    if begun.len() >= width {
        return 0;
    }
    let mut character = begun.to_vec();
    let mut at = 0usize;
    while character.len() < width {
        match after.get(at) {
            Some(b'\r' | b'\n') => {
                let fold = at.saturating_add(if after.get(at..at.saturating_add(2)) == Some(b"\r\n") { 2 } else { 1 });
                // A line break that isn't a fold ends the property, and the character with it.
                if !matches!(after.get(fold), Some(b' ' | b'\t')) {
                    return 0;
                }
                at = fold.saturating_add(1);
            }
            Some(&byte) => {
                character.push(byte);
                at = at.saturating_add(1);
            }
            None => return 0,
        }
    }
    if std::str::from_utf8(&character).is_ok() { at } else { 0 }
}

/// `bytes`, content lines that are read as UTF-8 (iCalendar's are; [`reading`] says which named sets
/// are, or may be), with every character that a
/// fold cut in two whole again before the fold: the bytes that finish it come up from after the
/// fold's space or tab, and from after the folds that follow it when a line holds less than the
/// rest of the character; the folds stay, one after the other. Nothing else moves, so a text folded
/// between characters, or not folded at all, comes back as it was (borrowed). The text unfolded is
/// the same either way.
///
/// Only for content lines whose folds come out whole, line break and space: a vCard 2.1 fold,
/// whose white space is part of the value, or a vCard value in a `CHARSET` of its own, is no place
/// for it (`mailcraft-vcard` looks at each line with [`split_character`], and its own `mended`
/// moves a card's bytes only where it reads them whole).
pub fn mended(bytes: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Vec::new();
    // How much of `bytes` is in `out` already, and where the line looked at starts (after the
    // bytes that went up to the line before it, when some did).
    let (mut copied, mut line) = (0usize, 0usize);
    while let Some(rest) = bytes.get(line..).filter(|rest| !rest.is_empty()) {
        let end = line.saturating_add(rest.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(rest.len()));
        let next = end.saturating_add(match (bytes.get(end), bytes.get(end.saturating_add(1))) {
            (Some(b'\r'), Some(b'\n')) => 2,
            (Some(_), _) => 1,
            (None, _) => 0,
        });
        line = next;
        if !matches!(bytes.get(next), Some(b' ' | b'\t')) {
            continue;
        }
        let after = next.saturating_add(1);
        // (A line break is no part of a character, so the look back never goes past this line.)
        let span = split_character(bytes.get(copied..end).unwrap_or(&[]), bytes.get(after..).unwrap_or(&[]));
        if span > 0 {
            let finish = after.saturating_add(span);
            out.extend_from_slice(bytes.get(copied..end).unwrap_or(&[]));
            // From this fold to the character's end: its bytes, none of them ASCII, then the line
            // breaks and spaces or tabs of the folds it went on across, each in its order.
            let folded = bytes.get(end..finish).unwrap_or(&[]);
            out.extend(folded.iter().filter(|b| !b.is_ascii()));
            out.extend(folded.iter().filter(|b| b.is_ascii()));
            (copied, line) = (finish, finish);
        }
    }
    if copied == 0 {
        return Cow::Borrowed(bytes);
    }
    out.extend_from_slice(bytes.get(copied..).unwrap_or(&[]));
    Cow::Owned(out)
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod fold_tests;
