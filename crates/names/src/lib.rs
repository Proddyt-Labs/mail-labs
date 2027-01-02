// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Names: the people, folders, categories, calendars, accounts, signatures and rules that come
//! into MailCraft from messages, servers, files and what the owner types (#454).
//!
//! [`is_format`] is the one list of Unicode's format characters (general category Cf, Unicode
//! 17.0): bidirectional marks, embeddings, overrides and isolates, zero-width marks and joiners,
//! the byte-order mark, the soft hyphen, tags and the rest. Most show nothing themselves (a few, such
//! as the Arabic number signs, are drawn across the digits after them), but they can turn the text
//! around them, or make two names that look the same differ.
//!
//! A name takes two steps, both from the same cleaning:
//! - [`incoming`], for a name as it is kept: one line, without control characters or characters
//!   that show nothing, trimmed, at most a given length; nothing when nothing is left.
//! - [`shown`], for a name as it is shown: the same, and cut with an ellipsis where it doesn't
//!   fit. Only what is shown is cut; the name as kept stays as it is.
//!
//! A name a server finds something by (a category) doesn't go through [`incoming`]: the same name
//! cleaned here would be another there. It keeps the server's spelling but for its line breaks
//! and other control characters, which become spaces, and its length.
//!
//! A name loses control characters, format characters and the rest of Unicode's default-ignorable
//! code points (`Default_Ignorable_Code_Point`, Unicode 17.0: the Hangul fillers, the combining
//! grapheme joiner, the Khmer inherent vowels and the code points Unicode keeps for more such
//! characters, which show nothing; a name of them alone would look empty). The format characters
//! that are drawn, such as the Arabic number signs, go too. The braille blank is a symbol drawn
//! blank, the space between words in braille, so it parts words as white space does.
//!
//! Two kinds of them stay where they are part of what shows:
//! - a zero-width joiner or non-joiner ([`is_joiner`]) between two characters that show, inside
//!   a word: an emoji made of several, and words of Persian and the Indic scripts, need it there;
//! - one variation selector right after a character that shows: it picks how that character is
//!   drawn (an emoji in colour, a variant of an ideograph in a person's name). More of them
//!   would draw nothing and could only carry hidden text.
//!
//! Anywhere else they go. Tags are format characters, so they go too: the flags of England,
//! Scotland and Wales, made of 🏴 and tags, show as 🏴. A country's flag is two symbols that
//! show, and stays.
//!
//! Lengths are in characters (Unicode scalar values). A name kept ([`incoming`]) is cut at the
//! character, so a cut may part a letter from an accent written after it, or an emoji from its
//! variation selector. A name shown ([`shown`]) is cut where a letter ends (a grapheme cluster,
//! Unicode's UAX #29): a letter goes with its accents, an emoji with its skin tone, its keycap or
//! the emoji joined to it, and a flag with both its letters. What is made is bounded by the length
//! asked for, whatever the text, and nothing panics.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

use unicode_segmentation::UnicodeSegmentation;

#[cfg(test)]
mod tests;

/// Whether `c` is one of Unicode's format characters (general category Cf, Unicode 17.0): the
/// soft hyphen, the Arabic number signs and end-of-ayah marks, the Syriac abbreviation mark, the
/// Arabic pound and piastre marks above, the Mongolian vowel separator, zero-width marks and
/// joiners, bidirectional marks, embeddings, overrides and isolates, the word joiner and
/// invisible operators, the deprecated shaping controls, the byte-order mark, interlinear
/// annotations, the Kaithi number signs, the Egyptian hieroglyph, shorthand and musical format
/// controls, and tags.
pub fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{00ad}'
            | '\u{0600}'..='\u{0605}'
            | '\u{061c}'
            | '\u{06dd}'
            | '\u{070f}'
            | '\u{0890}'..='\u{0891}'
            | '\u{08e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Whether `c` is the zero-width non-joiner or joiner (U+200C, U+200D): format characters that
/// are part of a word where they stand inside one.
pub fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

/// A name as it is kept: one line (a line break, a tab or any other white space parts words, and
/// words are parted by one space), without control characters or the characters Unicode marks as
/// showing nothing (a joiner inside a word and one variation selector after a character stay),
/// trimmed, at most `max` characters. `None` when nothing is left.
pub fn incoming(text: &str, max: usize) -> Option<String> {
    let (name, _) = clean(text, max, Step::Incoming);
    (!name.is_empty()).then_some(name)
}

/// A name as it is shown: cleaned as [`incoming`] cleans it, and at most `max` characters, the
/// last of them an ellipsis when the name was longer (at a length of 0, nothing). It is cut where
/// a letter ends, and no more than its first 65,536 characters are read. Empty when nothing is
/// left.
pub fn shown(text: &str, max: usize) -> String {
    let (name, cut) = clean(text, max, Step::Shown);
    if !cut || max == 0 {
        return name;
    }
    let (mut name, _) = clean(text, max.saturating_sub(1), Step::Shown);
    name.push('…');
    name
}

/// How many characters of a name [`shown`] reads: what lies past them is not looked at, and a
/// name that shows nothing in them shows nothing (#454: a window shows its names again on every
/// repaint, and a file or a message may hold a name of any length).
const MAX_READ: usize = 65_536;

/// Which of the two steps [`clean`] takes.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    /// [`incoming`]: the whole name read, cut at the character.
    Incoming,
    /// [`shown`]: at most [`MAX_READ`] characters read, cut where a letter ends.
    Shown,
}

/// Whether `c` is one of the rest of Unicode's default-ignorable code points
/// (`Default_Ignorable_Code_Point`, Unicode 17.0, less the format characters and the variation
/// selectors): the combining grapheme joiner, the Hangul fillers, the Khmer inherent vowels, and
/// the code points Unicode keeps for more characters that show nothing.
pub fn is_ignorable(c: char) -> bool {
    matches!(
        c,
        '\u{034f}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{2065}'
            | '\u{3164}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{e0000}'
            | '\u{e0002}'..='\u{e001f}'
            | '\u{e0080}'..='\u{e00ff}'
            | '\u{e01f0}'..='\u{e0fff}'
    )
}

/// Whether `c` is a variation selector (`Variation_Selector`, Unicode 17.0): it picks how the
/// character before it is drawn.
fn is_selector(c: char) -> bool {
    matches!(c, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// The braille pattern blank: a symbol to Unicode, and in braille the space between words.
const BRAILLE_BLANK: char = '\u{2800}';

/// `text` cleaned and cut to at most `max` characters, and whether something was left out for
/// the length. Nothing past it is read, nor, for [`Step::Shown`], past [`MAX_READ`] characters:
/// what lies there counts as left out when something was kept before it.
fn clean(text: &str, max: usize, step: Step) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0usize;
    // A space between words, and a joiner inside one, come only with the character after them.
    let mut space = false;
    let mut joiner: Option<char> = None;
    // Whether the last character written shows, so that a variation selector may follow it.
    let mut selectable = false;
    let mut chars = text.chars();
    let read = if step == Step::Shown { MAX_READ } else { usize::MAX };
    for c in chars.by_ref().take(read) {
        if is_joiner(c) {
            if count > 0 && !space {
                joiner = Some(c);
            }
        } else if c.is_whitespace() || c == BRAILLE_BLANK {
            space = count > 0;
            joiner = None;
        } else if is_selector(c) {
            if selectable && !space && joiner.is_none() {
                if count >= max {
                    if step == Step::Shown {
                        leave_unfinished_letter(&mut out, None, c);
                    }
                    return (out, true);
                }
                out.push(c);
                count = count.saturating_add(1);
                selectable = false;
            }
        } else if !c.is_control() && !is_format(c) && !is_ignorable(c) {
            let needed = 1 + usize::from(space) + usize::from(joiner.is_some());
            if count.saturating_add(needed) > max {
                if step == Step::Shown && !space {
                    leave_unfinished_letter(&mut out, joiner, c);
                }
                return (out, true);
            }
            if std::mem::take(&mut space) {
                out.push(' ');
            }
            if let Some(j) = joiner.take() {
                out.push(j);
            }
            out.push(c);
            count = count.saturating_add(needed);
            selectable = true;
        }
    }
    let more = chars.next().is_some();
    let left_out = more && !out.is_empty();
    (out, left_out)
}

/// `out` without its last letter (grapheme cluster) when `next`, after `joiner` when there is one,
/// would be part of that letter: an accent of it, an emoji joined to it, a flag's second half.
/// A space or a joiner the letter leaves at the end goes with it.
fn leave_unfinished_letter(out: &mut String, joiner: Option<char>, next: char) {
    let Some((at, last)) = out.grapheme_indices(true).next_back() else { return };
    let mut tail = String::from(last);
    tail.extend(joiner);
    tail.push(next);
    if tail.graphemes(true).nth(1).is_none() {
        out.truncate(at);
        while out.ends_with(|c: char| c == ' ' || is_joiner(c)) {
            out.pop();
        }
    }
}
