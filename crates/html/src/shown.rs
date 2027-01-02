// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of a message's two bodies the reading pane shows, decided once for everyone who reads
//! the message: the pane itself, and whatever else takes a message's text as what it says (an
//! agent, search, a rule, an item made from the message). A message with HTML and a text part
//! may say one thing in each; the owner sees only the one the pane shows, so that is the one
//! everybody else reads too, never the other.
//!
//! The pane shows the HTML when it reads to some text, or shows a picture (one written into the
//! message, or a part of it a `cid:` address names), or the text part says nothing; else, in a
//! window that can download pictures, when the HTML has a picture on the web it would offer to
//! download. Otherwise it shows the text part. That is decided for each look the message's
//! `@media` gives it (a narrow pane's, a dark one's): what everyone else reads is what every look
//! shows ([`shown_text`]).

use std::borrow::Cow;

use crate::{Block, BlockKind, Env, has_text, images};

/// Whether the reading pane shows `blocks` (a message's HTML, read for a pane) rather than its
/// text part `text`. `can_download`: the window can download pictures on the web.
/// `names_a_part`: whether a picture's address (`cid:…`) names one of the message's parts.
pub fn shows_html(blocks: &[Block], text: &str, can_download: bool, names_a_part: impl Fn(&str) -> bool) -> bool {
    let pictures = images(blocks);
    has_text(blocks)
        || pictures.iter().any(|b| match &b.kind {
            BlockKind::Image { data: Some(_), .. } => true,
            BlockKind::Image { src, .. } => names_a_part(src),
            _ => false,
        })
        || text.trim().is_empty()
        || (can_download
            && pictures.iter().any(|b| matches!(&b.kind, BlockKind::Image { src, width, height, .. } if is_offered(src, *width, *height))))
}

/// Whether a picture is one the reading pane offers to download: on the web (`http`, `https`),
/// and not one that says it is two pixels or less (there to be counted, not seen).
pub fn is_offered(src: &str, width: Option<u16>, height: Option<u16>) -> bool {
    let tiny = |v: Option<u16>| v.is_some_and(|v| v <= 2);
    let src = src.trim_start();
    let remote = ["http://", "https://"].iter().any(|scheme| src.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme)));
    remote && !tiny(width) && !tiny(height)
}

/// Why some of what a message says was left out of what everyone else reads of it ([`shown`]):
/// its words differ from one look of it to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Withheld {
    /// One pane width or theme shows words another doesn't: only the lines every look shows are
    /// read.
    LooksDiffer,
    /// The message has more looks than are told apart ([`crate::MAX_MEDIA_ENVS`]): none of it is
    /// read.
    TooManyLooks,
}

impl Withheld {
    /// What it means, in a few words (for an agent).
    pub fn reason(self) -> &'static str {
        match self {
            Withheld::LooksDiffer => "the message shows different words at different pane widths or themes; only what every one shows is here",
            Withheld::TooManyLooks => "the message changes with pane width or theme in more ways than are told apart; none of its words are here",
        }
    }
}

/// What everyone who isn't the reading pane reads of a message ([`shown`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown<'a> {
    /// Its HTML as text, else its text part as it is (borrowed: only then).
    pub text: Cow<'a, str>,
    /// Something the wide light pane shows was left out of `text`, and why.
    pub withheld: Option<Withheld>,
}

/// The text of a message's body as every reading pane shows it ([`shown`]), whatever its width
/// and theme.
pub fn shown_text<'a>(html: Option<&str>, text: &'a str, can_download: bool, part: impl Fn(&str) -> Option<bool>) -> Cow<'a, str> {
    shown(html, text, can_download, part).text
}

/// What a message says to everyone who isn't the reading pane (an agent, search, a rule, an item
/// made from it): what every reading pane shows of it ([`shows_html`]), whatever its width and
/// theme. Its HTML as text, each picture as the pane shows it ([`as_pane_shows`]), else its text
/// part `text` as it is. `part`: what a picture's `cid:` address names: `None`, none of the
/// message's parts; `Some(true)`, a part that is a picture; `Some(false)`, another part.
///
/// A message whose `@media` gives it more than one look is read in each ([`crate::media_envs`]),
/// each look showing its HTML or its text part. The same words in every look are those words;
/// else only the lines of the wide light look that every other look shows too (as often), and
/// what the others don't show is left out ([`Withheld::LooksDiffer`]). Nothing at all of one with
/// more looks than are told apart ([`Withheld::TooManyLooks`]). Never words one look hides.
pub fn shown<'a>(html: Option<&str>, text: &'a str, can_download: bool, part: impl Fn(&str) -> Option<bool>) -> Shown<'a> {
    shown_counted(html, text, can_download, part).0
}

/// [`shown`], and how many looks of the HTML were read for it (each a reading of the whole of it;
/// 1 when it has no `@media`, or none was read): what it cost, for those who bound their work.
pub fn shown_counted<'a>(html: Option<&str>, text: &'a str, can_download: bool, part: impl Fn(&str) -> Option<bool>) -> (Shown<'a>, usize) {
    let whole = |text: Cow<'a, str>| Shown { text, withheld: None };
    let Some(html) = html else { return (whole(Cow::Borrowed(text)), 1) };
    let lists = crate::media_lists(html);
    let envs = if lists.is_empty() {
        vec![Env::default()]
    } else {
        let (envs, every) = crate::media::envs(&lists);
        // lean: a message with more looks than are told apart (MAX_MEDIA_ENVS) reads as nothing.
        if !every {
            return (Shown { text: Cow::Owned(String::new()), withheld: Some(Withheld::TooManyLooks) }, 1);
        }
        envs
    };
    let read = envs.len().max(1);
    let looks: Vec<Option<String>> = envs.iter().map(|env| html_shown_in(html, env, text, can_download, &part)).collect();
    if looks.iter().all(Option::is_none) {
        return (whole(Cow::Borrowed(text)), read);
    }
    let texts: Vec<&str> = looks.iter().map(|look| look.as_deref().unwrap_or(text)).collect();
    let Some((first, others)) = texts.split_first() else { return (whole(Cow::Borrowed(text)), read) };
    if others.iter().all(|other| other == first) {
        return (whole(Cow::Owned((*first).to_string())), read);
    }
    let (kept, dropped) = lines_in_all(first, others);
    (Shown { text: Cow::Owned(kept), withheld: dropped.then_some(Withheld::LooksDiffer) }, read)
}

/// Whether no pane shows the text part beside `html`: it has words of its own in every look, whatever
/// becomes of its pictures (one that isn't there leaves the text part shown, not its alt text).
pub fn never_shows_text_part(html: &str) -> bool {
    let (envs, every) = crate::media::envs(&crate::media_lists(html));
    every && envs.iter().all(|env| has_text(&crate::blocks::counted(html, env)))
}

/// The lines of `first` that each of `others` has too (as often, white space at their ends
/// aside), in order, a run of blank lines kept as one; and whether a line that says something
/// was left out.
fn lines_in_all(first: &str, others: &[&str]) -> (String, bool) {
    let mut counts: Vec<std::collections::HashMap<&str, usize>> = others
        .iter()
        .map(|other| {
            let mut m = std::collections::HashMap::new();
            for line in other.lines().map(str::trim).filter(|l| !l.is_empty()) {
                *m.entry(line).or_insert(0usize) += 1;
            }
            m
        })
        .collect();
    let mut out = String::new();
    let mut dropped = false;
    let mut blank = true;
    for line in first.lines() {
        let key = line.trim();
        if key.is_empty() {
            if !blank {
                out.push('\n');
                blank = true;
            }
            continue;
        }
        if counts.iter().all(|m| m.get(key).is_some_and(|n| *n > 0)) {
            for m in &mut counts {
                if let Some(n) = m.get_mut(key) {
                    *n -= 1;
                }
            }
            out.push_str(line);
            out.push('\n');
            blank = false;
        } else {
            dropped = true;
        }
    }
    (out.trim().to_string(), dropped)
}

/// The text the pane of look `env` shows of the HTML, or `None` when it shows the text part
/// ([`shows_html`]). Read without decoding the pictures written into the message, unless it has
/// some: then as the pane reads it, decoding them, so that one it can't draw keeps its alt text.
fn html_shown_in(html: &str, env: &Env, text: &str, can_download: bool, part: &impl Fn(&str) -> Option<bool>) -> Option<String> {
    let mut blocks = crate::blocks::counted(html, env);
    let written = |blocks: &[Block]| images(blocks).iter().any(|b| matches!(&b.kind, BlockKind::Image { src, .. } if crate::data::is_data(src)));
    if written(&blocks) {
        blocks = crate::parse_in(html, env).blocks;
    }
    if !shows_html(&blocks, text, can_download, |src| part(src).is_some()) {
        return None;
    }
    as_pane_shows(&mut blocks, can_download, part, true, &mut Vec::new());
    Some(crate::blocks_to_text(&blocks))
}

/// Most characters of a picture's alt text its stand-in in the reading pane shows.
pub const MAX_STAND_IN_CHARS: usize = 120;

/// Most pictures the reading pane draws for one message; past them, each has its stand-in.
pub const MAX_PICTURES: usize = 200;

/// What the reading pane's stand-in for a picture it doesn't draw says of it: its alt text, at
/// most [`MAX_STAND_IN_CHARS`] characters (wrapped, never cut, however narrow the stand-in);
/// nothing when it has none. The one rule for the pane and for everyone who reads what it shows
/// ([`as_pane_shows`]). (A picture on the web that is on its way keeps the room it asks for, which
/// may be too small for words: only where pictures can come, where no one else reads its alt.)
pub fn stand_in_label(alt: &str) -> Option<&str> {
    let alt = alt.trim();
    if alt.is_empty() {
        return None;
    }
    Some(alt.char_indices().nth(MAX_STAND_IN_CHARS).and_then(|(end, _)| alt.get(..end)).unwrap_or(alt))
}

/// Each picture in `blocks` as the reading pane shows it, for those who read its text: one the
/// pane draws, or may draw (one written into the message, one a `cid:` names a picture part for;
/// one on the web when `can_download`, as the owner may let it come) leaves no `[alt text]`; one
/// it stands in for keeps what its stand-in says ([`stand_in_label`]). What the pane doesn't show
/// of an alt text goes to `hidden`. `decoded`: the pictures written into the message were decoded
/// (else each is taken as drawn).
///
/// The pane draws at most [`MAX_PICTURES`] of a message, counting those whose bytes it could
/// decode, which only it knows; so a picture past them is still taken as one it may draw: its
/// stand-in's words go unread, never words the pane doesn't show.
pub(crate) fn as_pane_shows(blocks: &mut [Block], can_download: bool, part: &dyn Fn(&str) -> Option<bool>, decoded: bool, hidden: &mut Vec<String>) {
    for block in blocks {
        let (src, has_data) = match &mut block.kind {
            BlockKind::Image { src, data, .. } => (src.clone(), data.is_some()),
            BlockKind::Table(table) => {
                for cell in table.rows.iter_mut().flat_map(|r| r.cells.iter_mut()) {
                    as_pane_shows(&mut cell.blocks, can_download, part, decoded, hidden);
                }
                continue;
            }
            _ => continue,
        };
        let written = crate::data::is_data(&src);
        let surely = has_data || (!written && crate::is_embedded(&src) && part(&src) == Some(true));
        let remote =
            ["http://", "https://"].iter().any(|scheme| src.trim_start().get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme)));
        let may_draw = surely || (written && !decoded) || (can_download && remote);
        let alt = block.text();
        let alt = alt.trim();
        let label = if may_draw { None } else { stand_in_label(alt) };
        let shown = label.unwrap_or("");
        if let Some(rest) = alt.get(shown.len()..).map(str::trim).filter(|r| !r.is_empty()) {
            hidden.push(rest.to_string());
        }
        if shown.len() < alt.len() {
            block.spans = if shown.is_empty() { Vec::new() } else { vec![crate::Span::plain(shown)] };
        }
    }
}
