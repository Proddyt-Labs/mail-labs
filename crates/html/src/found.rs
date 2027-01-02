// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Web and e-mail addresses written in an HTML message as ordinary text, as links for the one who
//! reads it (#3259), as [`crate::text_blocks`] gives them in a plain-text message.
//!
//! It is a step of its own, for the panes that show a message to be read, and no part of
//! [`crate::parse`]: what else reads the blocks (the check of links that go elsewhere than their
//! text says, replies, printing, search) goes on seeing the links the sender made, and no others.

use std::ops::Range;
use std::sync::Arc;

use crate::style::{BASE_FONT_PX, heading_px};
use crate::text::{addresses, is_atext, is_cased};
use crate::{Block, BlockKind, Span, is_format};

/// Most links [`link_addresses`] makes in one message; the addresses after them stay text.
pub const MAX_FOUND_LINKS: usize = 1_000;

/// What the found links of one message may repeat of their addresses, and of the font names of
/// the spans they cut, all told: this many times the text, and [`COPY_FLOOR`] besides. An address
/// whose every letter has a look of its own is a span a letter, each naming the whole address.
const COPY_ALLOWANCE: usize = 2;

/// What the found links of a short message may repeat besides ([`COPY_ALLOWANCE`]).
const COPY_FLOOR: usize = 16 * 1024;

/// Makes links of the web and e-mail addresses that stand in `blocks` as ordinary text
/// ([`Span::found`]), and says how many spans that added.
///
/// The addresses are those [`crate::autolink`] finds in a paragraph's text, its spans read as one,
/// so one whose formatting changes part way is one link and each of its spans keeps its look. The
/// text, its look and its order stay as they are. Never a link:
///
/// - what the sender linked already, nor an address that runs into a link of the sender's: what
///   is read there as one address would lead to two places;
/// - an address across a line break, a picture, a paragraph or a table cell;
/// - a superscript or a subscript as a part of an address on the line: a footnote's number against
///   an address is none of it, and the address ends there. (Only one that is seen to be: see
///   [`stands_off`].)
/// - an address with an invisible character in it, or with one between it and more of what looks
///   like the same address: what is shown would not be where it goes;
/// - anything after a character that changes the direction of the text in its paragraph (an
///   embedding, an override or an isolate): it may not be shown in the order it is written in;
/// - what [`crate::is_safe_url`] refuses, and what is past [`MAX_FOUND_LINKS`].
///
/// What the message hides is not in the blocks, so it is never brought to light and counts for
/// nothing here. Linear in the text.
pub fn link_addresses(blocks: &mut [Block]) -> usize {
    let mut finder = Finder { links: MAX_FOUND_LINKS, copies: COPY_FLOOR, added: 0, text: String::new() };
    finder.blocks(blocks);
    finder.added
}

/// Takes every link off `blocks`, on text and on pictures, in tables too: what they say and how
/// they look stays, and nothing of them leads anywhere. Where a text led is kept to be told ([`Span::inert`]).
pub fn without_links(blocks: &mut [Block]) {
    for block in blocks {
        for span in &mut block.spans {
            // (An address that stands in the text says itself where it leads.)
            span.inert = span.link.take().filter(|_| !span.found);
            span.found = false;
        }
        match &mut block.kind {
            BlockKind::Table(table) => table.rows.iter_mut().flat_map(|r| &mut r.cells).for_each(|cell| without_links(&mut cell.blocks)),
            BlockKind::Image { link, .. } => *link = None,
            BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::ListItem { .. } | BlockKind::Preformatted | BlockKind::Rule => {}
        }
    }
}

/// An address found in a paragraph's text: its bytes there, and where it leads.
type Found = (Range<usize>, Arc<str>);

struct Finder {
    /// How many more links may be made.
    links: usize,
    /// What they may still repeat ([`COPY_ALLOWANCE`]).
    copies: usize,
    /// How many more spans there are than before.
    added: usize,
    /// The text of the paragraph being read (kept for its room).
    text: String,
}

impl Finder {
    fn blocks(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            if self.links == 0 {
                return;
            }
            match &mut block.kind {
                BlockKind::Table(table) => {
                    for cell in table.rows.iter_mut().flat_map(|r| &mut r.cells) {
                        self.blocks(&mut cell.blocks);
                    }
                }
                // (A picture's spans are its description.)
                BlockKind::Image { .. } | BlockKind::Rule => {}
                BlockKind::Paragraph | BlockKind::Heading(_) | BlockKind::ListItem { .. } | BlockKind::Preformatted => {
                    let plain = if let BlockKind::Heading(level) = &block.kind { f32::from(heading_px(*level)) } else { BASE_FONT_PX };
                    let found = self.find(&block.spans, plain);
                    if !found.is_empty() {
                        let before = block.spans.len();
                        block.spans = linked(std::mem::take(&mut block.spans), &found);
                        self.added = self.added.saturating_add(block.spans.len().saturating_sub(before));
                    }
                }
            }
        }
    }

    /// The addresses in the text of `spans` that are to be links, in order; `plain` is the size of
    /// text that names none.
    fn find(&mut self, spans: &[Span], plain: f32) -> Vec<Found> {
        self.text.clear();
        // Where each span ends in the text, where the sender's links are, and the runs of text that
        // stand on the line or off it.
        let mut ends = Vec::with_capacity(spans.len());
        let mut senders: Vec<Range<usize>> = Vec::new();
        let mut runs: Vec<(&Span, Range<usize>)> = Vec::new();
        for span in spans {
            let start = self.text.len();
            self.text.push_str(&span.text);
            ends.push(self.text.len());
            if span.link.is_some() && !span.text.is_empty() {
                senders.push(start..self.text.len());
            }
            match runs.last_mut() {
                Some((_, run)) if span.text.is_empty() => run.end = self.text.len(),
                Some((before, run)) if !stands_off(before, span, plain) => (*before, run.end) = (span, self.text.len()),
                _ => runs.push((span, start..self.text.len())),
            }
        }
        let text = self.text.as_str();
        self.copies = self.copies.saturating_add(text.len().saturating_mul(COPY_ALLOWANCE));
        let straight = text.find(turns).unwrap_or(text.len());
        let mut senders = senders.iter().peekable();
        let mut found = Vec::new();
        let written = runs.iter().flat_map(|(_, run)| {
            let placed = |at: usize| at.saturating_add(run.start);
            addresses(text.get(run.clone()).unwrap_or("")).map(move |(at, url)| (placed(at.start)..placed(at.end), url))
        });
        for (at, url) in written {
            if self.links == 0 || at.end > straight {
                break;
            }
            while senders.next_if(|link| link.end <= at.start).is_some() {}
            if senders.peek().is_some_and(|link| link.start < at.end) || !shown_whole(text, &at) {
                continue;
            }
            // Every span it covers names it, and the spans at its two ends are cut.
            let (first, last) = (ends.partition_point(|end| *end <= at.start), ends.partition_point(|end| *end < at.end));
            let font = |span: usize| spans.get(span).and_then(|s| s.font.as_deref()).map_or(0, str::len);
            let cost = url.len().saturating_mul(last.saturating_sub(first).saturating_add(1)).saturating_add(font(first)).saturating_add(font(last));
            let Some(left) = self.copies.checked_sub(cost) else { continue };
            self.copies = left;
            self.links = self.links.saturating_sub(1);
            found.push((at, Arc::from(url)));
        }
        found
    }
}

/// The least rise, in hundredths of the size of the text beside it, that is seen at a glance.
/// (`<sup>` has 33, `<sub>` -20.)
const SEEN_RISE: u8 = 15;

/// Whether of two texts that follow one another one is on the line and the other a superscript or a
/// subscript that is seen to be one, so that nobody reads them as one word. How far a text is
/// raised is the sender's to say, and a link must lead where its text reads as leading: raised by a
/// little it looks as if it weren't. Neither is one enough that isn't clearly smaller than the text on
/// the line: the display makes no line taller for it, and draws it on the line when it has no room,
/// as it does where nothing is on the line beside it.
fn stands_off(a: &Span, b: &Span, plain: f32) -> bool {
    let (line, off) = match (a.rise, b.rise) {
        (0, _) => (a, b),
        (_, 0) => (b, a),
        _ => return false,
    };
    let size = |span: &Span| span.size.map_or(plain, f32::from);
    off.rise.unsigned_abs() >= SEEN_RISE && size(off) * 6.0 <= size(line) * 5.0
}

/// Whether what is shown at `at` is the address as it is written, and all of it: no invisible
/// character in it, nor one that parts it from more that reads as the same address
/// (`ada@example.co`, a zero-width space and `m`).
fn shown_whole(text: &str, at: &Range<usize>) -> bool {
    let goes_on = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-' | '@');
    let (Some(before), Some(address), Some(after)) = (text.get(..at.start), text.get(at.clone()), text.get(at.end..)) else { return false };
    if address.contains(invisible) {
        return false;
    }
    let left = before.trim_end_matches(invisible);
    let right = after.trim_start_matches(invisible);
    !(left.len() < before.len() && left.ends_with(runs_on)) && !(right.len() < after.len() && right.starts_with(goes_on))
}

/// Whether an address right after the character `c` may be the end of a longer one.
fn runs_on(c: char) -> bool {
    matches!(c, '.' | '@') || is_atext(c) || is_cased(c)
}

/// Whether a character shows nothing and takes no room: a format character, a control character,
/// a variation selector, or another that Unicode has programs ignore.
fn invisible(c: char) -> bool {
    is_format(c)
        || mailcraft_names::is_ignorable(c)
        || (c.is_control() && !c.is_whitespace())
        || matches!(c, '\u{180b}'..='\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

/// Whether a character changes the direction of the text after it: an embedding, an override or
/// an isolate, or the end of one.
fn turns(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `spans` with the addresses `found` in their joined text made into links: a span an address
/// starts, ends or falls in is cut where the address does, and each part keeps its look (every
/// part but the first is [`Span::cut`]).
fn linked(spans: Vec<Span>, found: &[Found]) -> Vec<Span> {
    let mut out = Vec::with_capacity(spans.len().saturating_add(found.len().saturating_mul(2)));
    let mut found = found.iter().peekable();
    let mut start = 0usize;
    for mut span in spans {
        let end = start.saturating_add(span.text.len());
        if found.peek().is_none_or(|(at, _)| at.start >= end) {
            out.push(span);
            start = end;
            continue;
        }
        let text = std::mem::take(&mut span.text);
        let whole = out.len();
        let mut piece = |from: usize, to: usize, link: Option<&Arc<str>>| {
            if let Some(words) = text.get(from.saturating_sub(start)..to.saturating_sub(start)).filter(|words| !words.is_empty()) {
                let link = link.cloned();
                let goes_on = span.cut || out.len() > whole;
                out.push(Span { text: words.to_string(), found: link.is_some(), cut: goes_on, link, ..span.clone() });
            }
        };
        let mut cut = start;
        while let Some((at, url)) = found.peek().filter(|(at, _)| at.start < end) {
            let (from, to) = (at.start.max(cut), at.end.min(end));
            piece(cut, from, None);
            piece(from, to, Some(url));
            cut = to;
            if at.end > end {
                break;
            }
            found.next();
        }
        // (What is left of a span an address ends in is no link: the sender's own were left out.)
        piece(cut, end, None);
        start = end;
    }
    out
}
