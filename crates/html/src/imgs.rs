// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `<img>` tags of HTML that a picture of the composer's text may stand for (#2579): the
//! reading of the text decides, once. The composer's text holds a picture where the reading draws
//! one, with the address, description and width the reading takes from its tag; never where it
//! leaves one out (hidden by the tag itself or by what holds it, in a `<template>`, past the
//! caps), so whoever turns a tag into a picture of the text keeps to what the text shows.

use crate::blocks;
use crate::tokenizer::{Token, Tokenizer};

/// An `<img>` tag a picture of the composer's text may stand for ([`text_imgs`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextImg {
    /// Where its `<` is in the HTML, in bytes.
    pub start: usize,
    /// Just past its end (its `>`, or the end of the HTML for one never ended), in bytes.
    pub end: usize,
    /// The address the reading takes the picture from: the first `src`, character references
    /// decoded, tabs and line breaks taken out and the ends trimmed, when it is one a picture is
    /// shown from (`cid:`, the web; not one written into the HTML, `data:`).
    pub src: Option<String>,
    /// Where the first `src`'s value is written in the HTML (inside its quotes, character
    /// references and all), in bytes: what to write over to give the tag another address and
    /// leave the rest of it as it was.
    pub src_at: Option<std::ops::Range<usize>>,
    /// The first `alt`, character references decoded.
    pub alt: Option<String>,
    /// The first `width`, character references decoded.
    pub width: Option<String>,
    /// The reading leaves it out for its size alone: two pixels or less wide or high, as a
    /// tracker is. Every other one here the reading draws.
    pub small: bool,
}

/// Each `<img>` of `html` that the composer's reading of it ([`crate::parse_text_own`], and the
/// reading pane's read of [`crate::parse_text_with_tables`]) draws, or leaves out for its size
/// alone, in order; never one it leaves out otherwise, nor one where text is too small to read
/// (what stands for a picture there in the composer's text, as text, is left out). Read at least
/// as far as that reading reads ([`crate::MAX_INPUT_WITH_PICTURES`], [`crate::MAX_BLOCKS`]),
/// with each `<img>` of a `cid:` picture counted as the shortest mark the composer's text puts in
/// its place: a few past where it stops can be listed (when the marks are longer, or a tag here
/// is not taken), never one short of it.
///
/// Linear in `html`: one reading, and one walk of its tokens beside what it noted.
pub fn text_imgs(html: &str) -> Vec<TextImg> {
    let html = crate::truncate(html, crate::MAX_INPUT_WITH_PICTURES);
    let seen = blocks::seen_by_composer(html);
    let mut noted = seen.imgs.iter().peekable();
    let mut out = Vec::new();
    let mut tokens = Tokenizer::new(html);
    let mut at = 0usize;
    while noted.peek().is_some() {
        let Some(token) = tokens.next() else { break };
        while noted.next_if(|(i, _)| *i < at).is_some() {}
        if let Some((_, small)) = noted.next_if(|(i, _)| *i == at)
            && let Token::Open(tag) = &token
            && tag.name == "img"
        {
            out.push(TextImg {
                start: tokens.start(),
                end: tokens.pos(),
                src: blocks::picture_url(tag.attr("src")),
                src_at: tag.raw_attr("src").and_then(|value| at_in(html, value)),
                alt: tag.attr("alt"),
                width: tag.attr("width"),
                small: *small,
            });
        }
        at = at.saturating_add(1);
    }
    out
}

/// An `<img>` start tag as the reading's tokenizer reads it ([`img_tags`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImgTag {
    /// Where its `<` is in the HTML, in bytes.
    pub start: usize,
    /// Just past its end (its `>`, or the end of the HTML for one never ended), in bytes.
    pub end: usize,
    /// Where the first `src`'s value is written in the HTML (inside its quotes, character
    /// references and all), in bytes: the `src` the reading takes.
    pub src_at: Option<std::ops::Range<usize>>,
}

/// Every `<img>` start tag of `html`, in order, as the tokenizer the readings share reads it:
/// shown or not (hidden, in a `<template>`, past what a reading reads), all of `html` read, where
/// [`text_imgs`] stops at [`crate::MAX_INPUT_WITH_PICTURES`]; within that, with the start and
/// `src` of each as [`text_imgs`] gives them for the ones it lists. Never text that only looks
/// like one: inside a comment, a `<textarea>`, a `<script>` or a `<style>`, or inside an
/// attribute's value, quoted or not, is no tag to the tokenizer.
///
/// Linear in `html`, one tag at a time.
pub fn img_tags(html: &str) -> impl Iterator<Item = ImgTag> + '_ {
    let mut tokens = Tokenizer::new(html);
    std::iter::from_fn(move || {
        loop {
            if let Token::Open(tag) = tokens.next()?
                && tag.name == "img"
            {
                return Some(ImgTag { start: tokens.start(), end: tokens.pos(), src_at: tag.raw_attr("src").and_then(|value| at_in(html, value)) });
            }
        }
    })
}

/// Where `part`, a slice of `html`, is in it, in bytes.
fn at_in(html: &str, part: &str) -> Option<std::ops::Range<usize>> {
    let start = (part.as_ptr() as usize).checked_sub(html.as_ptr() as usize)?;
    let at = start..start.checked_add(part.len())?;
    html.get(at.clone()).filter(|found| std::ptr::eq(found.as_ptr(), part.as_ptr())).map(|_| at)
}
