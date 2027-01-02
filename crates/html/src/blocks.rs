// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Hostile HTML → display blocks.
//!
//! This is not a tree builder. Open elements live on one small stack, each with the style in
//! force inside it (the whitelist of `style.rs`, inherited the way a browser inherits it), so an
//! end tag can close what it belongs to and nothing else. Blocks are collected in frames: the
//! message, and inside it every table cell and every block with a background of its own.

use std::rc::Rc;
use std::sync::Arc;

use crate::bidi::{self, AlignFrom, Dir};
use crate::data::{self, Budget};
use crate::entities::unescape;
use crate::look::{Holder, Look, is_box};
use crate::media::Env;
use crate::sheet;
use crate::style::{self, BASE_FONT_PX, Css, MsoList, RAISED_SCALE, Rise, Size, TableDisplay, Weight, WhiteSpace};
use crate::tokenizer::{Tag, Token, Tokenizer};
use crate::{
    Align, BgPicture, Block, BlockKind, Cell, Insets, Length, Line, LineHeight, MAX_BLOCKS, MAX_BOX_PX, MAX_CELLS, MAX_INLINE_BOXES, MAX_INPUT,
    MAX_ROW_SPAN, MAX_TABLE_COLUMNS, MAX_TABLE_DEPTH, MAX_TABLE_ROWS, Marker, Rgb, Row, Sides, Span, Table, VAlign, is_blank, is_safe_url, truncate,
};

/// Deepest nesting of elements that is tracked; what is nested deeper keeps its text and loses its
/// structure and style.
const MAX_DEPTH: usize = 128;

/// What the spans and pictures of one document may repeat of the link addresses and font names
/// they carry, all told: this many times the input read, and [`COPY_FLOOR`] besides. A link cut
/// into many spans by the styles inside it is held once ([`Span::link`] is shared), but every span
/// still names it when the blocks are written out; past this, a span keeps its text and the rest
/// of its look but not its link and font, so what is made stays a small multiple of what was read.
const COPY_ALLOWANCE: usize = 4;

/// What the spans of a short document may repeat besides ([`COPY_ALLOWANCE`]).
const COPY_FLOOR: usize = 64 * 1024;

/// Longest written-out list marker read from an Outlook list paragraph, in bytes.
const MAX_MARKER: usize = 24;

/// Most open SVG and MathML elements followed; one deeper leaves a template inside it counted.
const MAX_FOREIGN: usize = 64;

/// Most blank lines kept between two blocks.
const MAX_SPACE: u8 = 3;

/// The largest picture size a message can ask for, in CSS pixels.
const MAX_IMAGE_PX: f32 = 8192.0;

/// What a picture of the composer's text is read as where it stands ([`Record::Composer`]): the
/// character its mark there starts with (`mailcraft_model::rich::OBJECT`).
const STAND_IN: char = '\u{FFFC}';

/// The shortest mark a picture of the composer's text has where it stands: [`STAND_IN`], one digit
/// of its id, and [`STAND_IN`] again.
const MIN_MARK: usize = 2 * STAND_IN.len_utf8() + 1;

/// The limit for text imported into the composer from elsewhere (not a draft written here).
const MAX_PASTE_FONT_PX: u8 = 32;

/// Most text a cell of a data table holds, in bytes; a table with more in a cell is laying things out.
const DATA_CELL_TEXT: usize = 240;

/// The most text a cell over all of a table's columns holds: a separator or a note under the
/// grid is not a column of it, and may say more than a cell of the grid may.
const DATA_NOTE_TEXT: usize = DATA_CELL_TEXT * 10;

/// Hostile HTML mail as display blocks.
///
/// Scripts, styles, the head, comments and unknown markup are dropped (the text inside unknown
/// elements is kept). Character references are decoded, except in `<xmp>`, and white space collapses
/// as in a browser, except in `<pre>`. A `<br>` is a `\n` in the span text. What a message hides (`display:none`
/// and the other tricks `style.rs` lists, the `hidden` attribute, one-pixel pictures) is not in
/// the result; text at a font size too small to read is not either, though what is inside it at
/// a size of its own is. Links and pictures are kept only when [`is_safe_url`] accepts their
/// address (a picture's that leaves its scheme out, `//host/x.png`, is read as `https`); a
/// picture without a safe address leaves its alt text.
///
/// A table becomes a [`Table`] with its cells' blocks inside, marked as data or layout; a table
/// that only wraps one thing is that thing. Lines that follow each other directly (`<div>` after
/// `<div>`, Outlook's `MsoNormal` paragraphs) have `space` 0, ordinary paragraphs 1, and a blank
/// paragraph is a blank line above the next block rather than a block.
///
/// A picture written into the message (`data:image/png;base64,…`) is shown as an attached one
/// is: a PNG, JPEG, GIF or WebP by its own bytes, within the caps for one and for a message
/// (`data.rs`); any other, or one past the caps, is a placeholder.
///
/// Never panics; reads at most [`MAX_INPUT`] bytes besides the pictures written into the
/// message, and gives at most [`MAX_BLOCKS`] blocks (plus the tables that hold some of them).
pub fn parse(html: &str) -> Vec<Block> {
    build(html, true, &Env::default(), false).blocks
}

/// What a message looks like in a pane of a width class and a theme (`env`): [`parse`], with
/// the `@media` of the message's style sheets (and a `<style media>`) tested against it.
pub fn parse_in(html: &str, env: &Env) -> Read {
    let built = build(html, true, env, false);
    Read { blocks: built.blocks, dark_design: built.dark_design }
}

/// A message read for a pane and a theme ([`parse_in`]).
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub blocks: Vec<Block>,
    /// The window is dark and the message's style sheet has rules for dark windows that apply:
    /// its colours are the sender's own design for the dark theme, and are not turned over to
    /// make them readable on it when they already are.
    pub dark_design: bool,
}

/// The most text of what a message hides that is kept, in bytes.
pub const MAX_HIDDEN_TEXT: usize = 16 * 1024;

/// [`parse`], without decoding the pictures written into the message: for when only the text
/// and the look are wanted (plain text or a paste in the composer). It uses the smaller font limit
/// of a paste; a draft written here keeps its larger sizes ([`parse_text_own`]).
pub fn parse_text(html: &str) -> Vec<Block> {
    build(html, false, &Env::default(), false).blocks
}

/// A text read in place of an `<img>` tag ([`parse_text_in_place`]): the tag's byte range in the
/// HTML, as [`crate::text_imgs`] gives it, and the text.
pub type InPlace = (std::ops::Range<usize>, String);

/// [`parse_text`], each `<img>` tag of `in_place` (in the order of the HTML) read as its text, in
/// its place, wherever the read draws it or leaves it out for its size alone: never where it is
/// hidden itself or inside what is hidden, in a `<template>` or in text too small to read. The
/// tags stay in the HTML, so the message's style sheet matches as it does without this (#2579).
/// The read goes as far as it would in the HTML with each such tag replaced by its text. With any
/// such tag, U+FFFC (the start of a picture's mark) comes only from these texts: the HTML's own
/// text never puts one, written or as a character reference (`&#65532;`), so whoever reads the
/// texts back finds each where its tag stands, and nowhere else.
pub fn parse_text_in_place(html: &str, in_place: &[InPlace]) -> Vec<Block> {
    build_in_place(html, false, &Env::default(), false, None, ComposeTables::Off, Record::No, in_place).blocks
}

/// [`parse_in`] without decoding the pictures written into the message (a `data:` picture's
/// block has no data), with the pane's own caps and counts: for when only what it shows is asked.
pub(crate) fn counted(html: &str, env: &Env) -> Vec<Block> {
    build_with(html, false, env, false, None, ComposeTables::Off, Record::Seen).blocks
}

/// What the pane shows of `html`, its pictures not decoded, and how many bytes of it the pane counts
/// against [`MAX_INPUT`]: all but the pictures written into it. With more than that, or with
/// [`MAX_BLOCKS`] blocks, it doesn't read it all.
pub fn measured(html: &str) -> (Vec<Block>, usize) {
    let built = build_with(html, false, &Env::default(), false, None, ComposeTables::Off, Record::Seen);
    (built.blocks, html.len().saturating_sub(built.pictures))
}

/// The `cid:` addresses of the pictures a pane `env` has a place for: those it draws, and the
/// spacers it leaves out for their size alone ([`Seen::spacers`]). Never one hidden, in a
/// `<template>` or past the caps.
pub(crate) fn cid_pictures(html: &str, env: &Env) -> Vec<String> {
    let built = build_with(html, false, env, false, None, ComposeTables::Off, Record::Seen);
    let drawn = crate::images(&built.blocks).into_iter().filter_map(|b| match &b.kind {
        BlockKind::Image { src, .. } if crate::is_cid(src) => Some(src.clone()),
        _ => None,
    });
    drawn.chain(built.seen.unwrap_or_default().spacers).collect()
}

/// What [`build`] made.
pub(crate) struct Built {
    pub blocks: Vec<Block>,
    pub dark_design: bool,
    /// The text of what the message hides, when it was asked for.
    pub hidden: String,
    /// What of it is shown, token by token, when that was asked for.
    pub seen: Option<Seen>,
    /// The bytes read that aren't counted against [`MAX_INPUT`]: the pictures written into the message.
    pub pictures: usize,
}

pub(crate) fn build(html: &str, decode: bool, env: &Env, keep_hidden: bool) -> Built {
    build_with(html, decode, env, keep_hidden, None, ComposeTables::Off, Record::No)
}

/// What the reading pane shows of the tokens of `html` (cut to [`crate::MAX_INPUT_WITH_PICTURES`]),
/// in their order: the one account of what is left out (hidden, in a `<template>`, too small to
/// read, past the caps), which the quote of a reply or forward follows (`quote.rs`), so that the
/// two can't disagree on where it starts and ends.
#[derive(Default)]
pub(crate) struct Seen {
    /// For each token read: a text whether it is shown, a tag whether what follows it is. The
    /// tokens past the end are not read.
    pub shown: Vec<bool>,
    /// The last text read was cut to this many bytes, at the end of what is read.
    pub cut: Option<usize>,
    /// Text the pane shows in place of what a token holds, written after it: Outlook's
    /// written-out list marker, as the pane makes it again (a number, a label or a bullet).
    pub after: Vec<(usize, String)>,
    /// The `<img>` tokens whose picture the pane drew, in order: each with whether it took it in
    /// the pictures written into a message that are decoded (always, for one on the web or
    /// attached), and the bytes it decoded of it, when it decoded.
    pub drawn: Vec<(usize, Drew)>,
    /// In the composer's read of a text whose pictures it takes ([`Record::Composer`]), the
    /// `<img>` tokens a picture of that text may stand for (`imgs.rs`), in order: each one drawn,
    /// and each one left out for its size alone (two pixels or less, as a tracker is), with
    /// whether it was; neither where text is too small to read (text there, as a picture's mark
    /// in the composer's text is, is left out). Empty in any other read.
    pub imgs: Vec<(usize, bool)>,
    /// For each token read: whether reading it put something into the blocks (a character that
    /// isn't white space, a picture's description, a picture, a rule).
    pub put: Vec<bool>,
    /// The read stopped short of the end: at a cap of blocks, rows or cells, or past what is read.
    pub stopped: bool,
    /// For each token that put something linked into the blocks, in order: the token and each
    /// link address it gave what it put.
    pub links: Vec<(usize, Arc<str>)>,
    /// For each token that put something into the blocks, in order: the token and the look of
    /// each block part it put there (its span's format with its block's kind, list marker,
    /// alignment, indent and line), as the keys [`span_key`] and [`block_key`] give.
    pub looks: Vec<(usize, LookKey, LookKey)>,
    /// A grid kept for the composer has a cell or a row in it that holds what isn't shown (its
    /// cell hidden in place, text too small to read, a token not shown but blank text linked to
    /// nothing), or a row of no cells no cell spans into.
    pub unshown_cell: bool,
    /// The addresses of the `<img>` pictures of the message's own parts (`cid:`) left out for
    /// their size alone ([`is_speck`]), in nothing hidden: spacers.
    pub spacers: Vec<String>,
}

/// A picture the pane drew ([`Seen::drawn`]).
#[derive(Clone, Default)]
pub(crate) struct Drew {
    /// Within the budget of the pictures written into a message (one on the web or attached is).
    pub taken: bool,
    /// What it decoded, when the reading decoded.
    pub picture: Option<data::Picture>,
}

/// [`Seen`] of `html` read for a pane of the width and theme `env`, as the pane reads it; the
/// pictures written into it decoded when `decode` (else only counted, as the pane counts them).
pub(crate) fn seen(html: &str, env: &Env, decode: bool) -> Seen {
    // lean: decoding, what the pane decodes (at most MAX_DATA_PICTURES_BYTES), in one look only.
    build_with(html, decode, env, false, None, ComposeTables::Off, Record::Seen).seen.unwrap_or_default()
}

/// [`Seen`] of `html` as each of the panes `envs` shows it: what is shown in every one of them,
/// the pictures decoded in the first when `decode`.
/// With none, in each look its `@media` gives it ([`crate::media_envs`]), for a message no pane
/// has said how it read; `None` when it has more looks than are told apart (what one of the
/// others shows can't be known).
pub(crate) fn seen_everywhere(html: &str, envs: &[Env], decode: bool) -> Option<Seen> {
    let looks_of_media;
    let envs = if envs.is_empty() {
        let (looks, every) = crate::media::envs(&crate::media_lists(html));
        if !every {
            return None;
        }
        looks_of_media = looks;
        &looks_of_media[..]
    } else {
        envs
    };
    let mut looks = envs.iter().enumerate().map(|(n, env)| seen(html, env, decode && n == 0));
    let Some(mut out) = looks.next() else { return Some(Seen::default()) };
    for other in looks {
        let (short, long) = if other.shown.len() < out.shown.len() { (other, out) } else { (out, other) };
        let cut = match (short.cut, long.cut) {
            (Some(a), Some(b)) if short.shown.len() == long.shown.len() => Some(a.min(b)),
            (a, b) if short.shown.len() == long.shown.len() => a.or(b),
            (a, _) => a,
        };
        let mut shown = short.shown;
        for (s, l) in shown.iter_mut().zip(&long.shown) {
            *s &= *l;
        }
        let mut put = short.put;
        for (s, l) in put.iter_mut().zip(&long.put) {
            *s &= *l;
        }
        let after = both(short.after, &long.after);
        let drawn = drawn_in_both(short.drawn, &long.drawn);
        let stopped = short.stopped || long.stopped;
        // (Only the composer's table read compares them.)
        out = Seen { shown, cut, after, drawn, put, stopped, ..Seen::default() };
    }
    Some(out)
}

/// The pictures drawn in both `a` and `b`, in token order, walked side by side once: taken when
/// both took it, with what either decoded of it then.
fn drawn_in_both(a: Vec<(usize, Drew)>, b: &[(usize, Drew)]) -> Vec<(usize, Drew)> {
    let mut b = b.iter().peekable();
    let mut out = Vec::new();
    for (at, drew) in a {
        while b.next_if(|other| other.0 < at).is_some() {}
        if let Some((_, other)) = b.next_if(|other| other.0 == at) {
            let taken = drew.taken && other.taken;
            let picture = drew.picture.or_else(|| other.picture.clone()).filter(|_| taken);
            out.push((at, Drew { taken, picture }));
        }
    }
    out
}

/// The markers in both `a` and `b`, each in token order: walked side by side, once.
pub(crate) fn both(a: Vec<(usize, String)>, b: &[(usize, String)]) -> Vec<(usize, String)> {
    let mut b = b.iter().peekable();
    let mut out = Vec::new();
    for item in a {
        while b.next_if(|other| (other.0, other.1.as_str()) < (item.0, item.1.as_str())).is_some() {}
        if b.next_if(|other| **other == item).is_some() {
            out.push(item);
        }
    }
    out
}

/// [`Seen`] of `html` read as the composer reads it ([`parse_text_own`], the reading pane's read
/// of [`parse_text_with_tables`]) once the pictures it takes stand in its text as marks
/// ([`Record::Composer`]): what the composer's text may hold of its pictures (`imgs.rs`).
pub(crate) fn seen_by_composer(html: &str) -> Seen {
    build_with(html, false, &Env::default(), false, None, ComposeTables::Off, Record::Composer).seen.unwrap_or_default()
}

/// [`parse_text`] for HTML the owner wrote (a draft of this program's): a link's address is
/// judged by `accept` (which gives the address to keep, or `None` for no link) instead of the
/// reading rule ([`is_safe_url`]), and sizes up to [`crate::MAX_FONT_PX`] stay. Never for received mail.
pub fn parse_text_own(html: &str, accept: fn(&str) -> Option<String>) -> Vec<Block> {
    build_with(html, false, &Env::default(), false, Some(accept), ComposeTables::Off, Record::No).blocks
}

/// Read spreadsheet geometry from the clipboard, or only from marked tables when reopening a draft.
///
/// The grid opens and closes rows its own way, so it could show, and send, what the reading pane
/// leaves out (hidden, in a `<template>`, too small to read). So both are read, token by token
/// alike, and the grid is given only when it shows nothing the pane's read doesn't
/// ([`shows_no_more`]); else the pane's read ([`parse_text`], or [`parse_text_own`] for a draft).
pub fn parse_text_with_tables(html: &str, own_link: Option<fn(&str) -> Option<String>>) -> Vec<Block> {
    parse_text_with_tables_in_place(html, own_link, &[])
}

/// [`parse_text_with_tables`], each `<img>` tag of `in_place` read as its text, in its place, as
/// [`parse_text_in_place`] reads it (in both reads). `own_link` is given only for a draft written
/// here: it also keeps that draft's marked tables and its sizes up to [`crate::MAX_FONT_PX`].
pub fn parse_text_with_tables_in_place(html: &str, own_link: Option<fn(&str) -> Option<String>>, in_place: &[InPlace]) -> Vec<Block> {
    let tables = if own_link.is_some() { ComposeTables::Marked } else { ComposeTables::All };
    let read = |tables| build_in_place(html, false, &Env::default(), false, own_link, tables, Record::Looks, in_place);
    let pane = read(ComposeTables::Off);
    // (Without a table the two reads are one; longer than is read, the pane's is given.)
    if !has_table(html) || in_place_len(html.len(), in_place) > crate::MAX_INPUT {
        return pane.blocks;
    }
    let grid = read(tables);
    match (&grid.seen, &pane.seen) {
        (Some(g), Some(p)) if shows_no_more(g, &grid.blocks, p, &pane.blocks) => grid.blocks,
        _ => pane.blocks,
    }
}

/// Whether `html` writes a `<table>` anywhere (the only element the grid reads its own way).
fn has_table(html: &str) -> bool {
    html.as_bytes().windows(6).any(|w| w.eq_ignore_ascii_case(b"<table"))
}

/// Whether a read (`grid`, `g`) shows nothing that another of the same HTML (`pane`, `p`)
/// doesn't: no token puts anything into it, gives it a link address or a look (format, list
/// marker, alignment, indent) that it doesn't put into the other; no written-out marker, and no
/// table or cell colour, line colour or picture is there that isn't in the other. Fails closed:
/// when either read stopped short or cut text, they read a different number of tokens, or the
/// grid keeps a cell or row that holds what isn't shown ([`Seen::unshown_cell`]).
fn shows_no_more(g: &Seen, grid: &[Block], p: &Seen, pane: &[Block]) -> bool {
    if g.stopped || p.stopped || g.cut.is_some() || p.cut.is_some() || g.put.len() != p.put.len() || g.unshown_cell {
        return false;
    }
    let pane_links: std::collections::BTreeSet<(usize, &str)> = p.links.iter().map(|(at, link)| (*at, &**link)).collect();
    let pane_looks: std::collections::BTreeSet<&(usize, LookKey, LookKey)> = p.looks.iter().collect();
    g.put.iter().zip(&p.put).all(|(g, p)| *p || !*g)
        && both(g.after.clone(), &p.after).len() == g.after.len()
        && g.links.iter().all(|(at, link)| pane_links.contains(&(*at, &**link)))
        && g.looks.iter().all(|look| pane_looks.contains(look))
        && marks(grid).is_subset(&marks(pane))
}

/// What the token being read (the next in `seen`) put into the blocks is linked to `link`
/// ([`Seen::links`]).
fn put_link(seen: &mut Seen, link: &Arc<str>) {
    let at = seen.shown.len();
    if seen.links.last().is_none_or(|last| last.0 != at || last.1 != *link) {
        seen.links.push((at, Arc::clone(link)));
    }
}

/// A look, written out ([`Seen::looks`]): compared whole, never as a hash of it.
type LookKey = Rc<[u8]>;

/// `text` into a key, its length first.
fn key_text(key: &mut Vec<u8>, text: Option<&str>) {
    match text {
        Some(text) => {
            key.push(1);
            key.extend((text.len() as u64).to_le_bytes());
            key.extend(text.as_bytes());
        }
        None => key.push(0),
    }
}

fn key_colour(key: &mut Vec<u8>, colour: Option<Rgb>) {
    match colour {
        Some(Rgb(r, g, b)) => key.extend([1, r, g, b]),
        None => key.push(0),
    }
}

/// `span`'s format into a key: all that shows of it but its text and link.
fn key_span(key: &mut Vec<u8>, span: &Span) {
    let flags = [span.bold, span.italic, span.underline, span.strike, span.code, span.bare];
    key.push(flags.iter().enumerate().fold(0u8, |out, (n, on)| out | (u8::from(*on) << n)));
    key.extend(span.weight.map_or([0, 0, 0], |w| {
        let [a, b] = w.to_le_bytes();
        [1, a, b]
    }));
    key_colour(key, span.color);
    key_colour(key, span.background);
    key.extend(span.size.map_or([0, 0], |size| [1, size]));
    key.extend(span.rise.to_le_bytes());
    key_text(key, span.font.as_deref());
}

/// The look of a span's format ([`Seen::looks`]).
fn span_key(span: &Span) -> LookKey {
    let mut key = Vec::new();
    key_span(&mut key, span);
    key.into()
}

/// The look of a block but its spans ([`Seen::looks`]): its kind, list marker, alignment,
/// direction, quote, indent and line, and a picture's address and size.
fn block_key(block: &Block) -> LookKey {
    // (Which kind, its level or depth, its number, its label or address, its size.)
    let (kind, level, number, text, width, height): (u8, u8, u32, Option<&str>, Option<u16>, Option<u16>) = match &block.kind {
        BlockKind::Paragraph => (0, 0, 0, None, None, None),
        BlockKind::Heading(level) => (1, *level, 0, None, None, None),
        BlockKind::ListItem { marker: Marker::Bullet, depth } => (2, *depth, 0, None, None, None),
        BlockKind::ListItem { marker: Marker::Number(n), depth } => (3, *depth, *n, None, None, None),
        BlockKind::ListItem { marker: Marker::Label(label), depth } => (4, *depth, 0, Some(label), None, None),
        BlockKind::ListItem { marker: Marker::None, depth } => (5, *depth, 0, None, None, None),
        BlockKind::Preformatted => (6, 0, 0, None, None, None),
        BlockKind::Rule => (7, 0, 0, None, None, None),
        BlockKind::Image { src, width, height, .. } => (8, 0, 0, Some(src), *width, *height),
        BlockKind::Table(_) => (9, 0, 0, None, None, None),
    };
    let mut key = vec![kind, level];
    key.extend(number.to_le_bytes());
    key_text(&mut key, text);
    for size in [width, height] {
        let [a, b] = size.unwrap_or(0).to_le_bytes();
        key.extend([u8::from(size.is_some()), a, b]);
    }
    let align = match block.align {
        Align::Left => 0,
        Align::Center => 1,
        Align::Right => 2,
    };
    let style = match block.line.style {
        crate::LineStyle::Solid => 0,
        crate::LineStyle::Dashed => 1,
        crate::LineStyle::Dotted => 2,
    };
    key.extend([align, u8::from(block.rtl), block.quote, u8::from(block.in_item), block.inset[0], block.inset[1], block.line.width, style]);
    key_colour(&mut key, block.line.color);
    key.into()
}

/// What blocks show beside their text, for [`shows_no_more`].
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Mark<'a> {
    Colour(u8, u8, u8),
    Picture(&'a str),
}

/// Every [`Mark`] of the tables in `blocks`, at any depth (what a block itself shows is in
/// [`Seen::looks`]).
fn marks(blocks: &[Block]) -> std::collections::BTreeSet<Mark<'_>> {
    let colour = |c: Rgb| Mark::Colour(c.0, c.1, c.2);
    let mut out = std::collections::BTreeSet::new();
    let mut todo = vec![blocks];
    while let Some(blocks) = todo.pop() {
        for block in blocks {
            if let BlockKind::Table(table) = &block.kind {
                out.extend(table.background.map(colour));
                out.extend(table.lines.iter().filter_map(|line| line.color).map(colour));
                out.extend(table.bg_picture.as_deref().map(|p| Mark::Picture(&p.src)));
                for cell in table.rows.iter().flat_map(|row| &row.cells) {
                    out.extend(cell.background.map(colour));
                    out.extend(cell.lines.iter().filter_map(|line| line.color).map(colour));
                    out.extend(cell.bg_picture.as_deref().map(|p| Mark::Picture(&p.src)));
                    todo.push(&cell.blocks);
                }
            }
        }
    }
    out
}

/// What a read records of what it shows ([`Seen`]).
enum Record {
    No,
    /// As [`seen`] does: the pictures written into the message counted, not decoded, unless the
    /// read decodes, and the reading pane's font limit.
    Seen,
    /// For a read whose blocks are given as well: the read itself unchanged, and the looks of
    /// what it puts ([`Seen::looks`]).
    Looks,
    /// The composer's read of a text whose pictures it takes ([`seen_by_composer`]): as
    /// [`Record::No`] reads, with what is shown noted, and a picture drawn from a `cid:` address
    /// read as the mark the composer's text puts in its place, which is text.
    Composer,
}

#[derive(Clone, Copy)]
enum ComposeTables {
    Off,
    All,
    Marked,
}

fn build_with(
    html: &str,
    decode: bool,
    env: &Env,
    keep_hidden: bool,
    own_link: Option<fn(&str) -> Option<String>>,
    compose_tables: ComposeTables,
    record: Record,
) -> Built {
    build_in_place(html, decode, env, keep_hidden, own_link, compose_tables, record, &[])
}

/// How long HTML `len` bytes long is with each tag of `in_place` replaced by its text.
fn in_place_len<'a>(len: usize, in_place: impl IntoIterator<Item = &'a InPlace>) -> usize {
    in_place.into_iter().fold(len, |len, (tag, text)| len.saturating_sub(tag.len()).saturating_add(text.len()))
}

fn build_in_place(
    html: &str,
    decode: bool,
    env: &Env,
    keep_hidden: bool,
    own_link: Option<fn(&str) -> Option<String>>,
    compose_tables: ComposeTables,
    record: Record,
    in_place: &[InPlace],
) -> Built {
    let mut builder = Builder::new(decode);
    builder.seen = (!matches!(record, Record::No)).then(Seen::default);
    builder.count_only = matches!(record, Record::Seen) && !decode;
    builder.looks = matches!(record, Record::Looks);
    builder.stand_in = matches!(record, Record::Composer);
    builder.own_link = own_link;
    builder.compose_tables = compose_tables;
    builder.unseen = keep_hidden.then(String::new);
    let html = truncate(html, crate::MAX_INPUT_WITH_PICTURES);
    // (A tag read as a text of its own counts as that text, as if the HTML held it instead.)
    let in_place: Vec<&InPlace> = in_place.iter().filter(|(tag, _)| tag.end <= html.len()).collect();
    builder.marks = !in_place.is_empty();
    builder.copies = in_place_len(html.len(), in_place.iter().copied()).saturating_mul(COPY_ALLOWANCE).saturating_add(COPY_FLOOR);
    let mut in_place = in_place.into_iter().peekable();
    // What the texts read in place of tags add to the input past the tags themselves.
    let mut longer = 0usize;
    // The message's style sheets, read once for the whole message; the nth start tag below is
    // the nth element of the tree they were matched against.
    let mut look = Look::new(html, env);
    let mut opened = 0usize;
    let mut tokens = Tokenizer::new(html);
    // The text of the pictures written into the message, which isn't counted against MAX_INPUT.
    let mut pictures = 0usize;
    while let Some(mut token) = tokens.next() {
        // An element a rule for dark windows gave colours to (checked once it is open).
        let mut dark_hit = false;
        if let Token::Open(tag) = &mut token {
            dark_hit = look.apply(opened, tag);
            opened = opened.saturating_add(1);
        }
        if builder.count >= MAX_BLOCKS {
            builder.stop();
            break;
        }
        if let Token::Open(tag) = &token
            && let Some(src) = picture_text(tag)
        {
            pictures = pictures.saturating_add(src.len());
        }
        // (In the composer's text an `<img>` of a `cid:` picture is a mark, as short as
        // `MIN_MARK`: it is read as far as that text would be read, `Record::Composer`.)
        if builder.stand_in
            && let Token::Open(tag) = &token
            && tag.name == "img"
            && cid_picture(tag)
        {
            pictures = pictures.saturating_add(tokens.pos().saturating_sub(tokens.start()).saturating_sub(MIN_MARK));
        }
        if let Token::Open(tag) = &token
            && tag.name == "img"
        {
            let start = tokens.start();
            while in_place.next_if(|(tag, _)| tag.start < start).is_some() {}
            if let Some((tag, text)) = in_place.next_if(|(tag, _)| tag.start == start && tag.end == tokens.pos()) {
                pictures = pictures.saturating_add(tag.len().saturating_sub(text.len()));
                longer = longer.saturating_add(text.len().saturating_sub(tag.len()));
                builder.in_place = Some(text.clone());
            }
        }
        let over = tokens.pos().saturating_add(longer).saturating_sub(pictures).saturating_sub(MAX_INPUT);
        if over > 0 {
            // The rest of the text that ends past the input read, as if the input ended there.
            if let Token::Text(text) = token {
                let text = truncate(text, text.len().saturating_sub(over));
                builder.token(Token::Text(text));
                if let Some(seen) = builder.seen.as_mut() {
                    seen.cut = Some(text.len());
                }
            }
            builder.stop();
            break;
        }
        builder.at = (tokens.pos(), opened);
        builder.boxed = match &token {
            Token::Open(tag) => box_holder(&builder, &mut look, tag),
            _ => None,
        };
        let took = builder.took;
        builder.token(token);
        builder.in_place = None;
        // Shown: the builder took the element, and neither it nor an element around it is hidden
        // (nor is it in a `<template>`).
        if dark_hit && builder.took > took && builder.hidden == 0 && builder.template == 0 {
            look.designed_for_dark();
        }
    }
    let dark_design = look.dark_design();
    let hidden = builder.unseen.take().unwrap_or_default();
    let (blocks, seen) = builder.finish();
    Built { blocks, dark_design, hidden, seen, pictures }
}

/// Whether a picture's address is a `cid:` one: an attached picture.
fn is_cid(src: &str) -> bool {
    src.get(..4).is_some_and(|scheme| scheme.eq_ignore_ascii_case("cid:"))
}

/// Whether an `<img>` shows a picture from a `cid:` address, as the reading takes its address.
fn cid_picture(tag: &Tag<'_>) -> bool {
    picture_url(tag.attr("src")).is_some_and(|src| is_cid(&src))
}

/// The text of a picture written into the element (an `<img>`'s, or the `background` of a table,
/// a cell or the body, #601), which isn't counted against [`MAX_INPUT`].
pub(crate) fn picture_text<'a>(tag: &'a Tag<'_>) -> Option<&'a str> {
    let attribute = match tag.name.as_ref() {
        "img" => "src",
        "table" | "td" | "th" | "body" => "background",
        _ => return None,
    };
    tag.raw_attr(attribute).filter(|src| data::is_data(src))
}

/// For an element that asks to be a box on a line: the id of what holds it, when everything
/// that holder holds besides boxes is white space (`look.rs`).
fn box_holder(builder: &Builder, look: &mut Look<'_>, tag: &Tag<'_>) -> Option<usize> {
    // (A quick look at the style first: only one that names an `inline-block` or a `table`
    // display is read whole.)
    let asks = tag.sheet.as_ref().is_some_and(|a| asks_box(tag, &a.css))
        || tag.raw_attr("style").is_some_and(|s| {
            let b = s.as_bytes();
            b.windows(12).any(|w| w.eq_ignore_ascii_case(b"inline-block"))
                || (b.windows(5).any(|w| w.eq_ignore_ascii_case(b"table")) && asks_box(tag, &Css::parse(s)))
        });
    // A table floated to a side stands beside the others its holder holds (and nothing else).
    let floats = !asks && tag.name == "table" && tag.raw_attr("align").is_some();
    if !(asks || floats) || builder.hidden > 0 || builder.inline_boxes >= MAX_INLINE_BOXES {
        return None;
    }
    let css = css_of(tag);
    if floats {
        floated(tag, &css)?;
        let holder = builder.holder(&tag.name)?;
        return look.only_floats(&holder).then_some(holder.id);
    }
    if !is_box(tag, &css) {
        return None;
    }
    let holder = builder.holder(&tag.name)?;
    look.only_boxes(&holder).then_some(holder.id)
}

/// The inline style in force.
#[derive(Clone, Debug, Default, PartialEq)]
struct Style {
    bold: bool,
    /// The weight, when it is neither 400 nor (bold) 700 ([`Span::weight`]).
    weight: Option<u16>,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    color: Option<Rgb>,
    background: Option<Rgb>,
    size: Option<u8>,
    /// How far the text is raised, or below 0 lowered ([`Span::rise`]).
    rise: i8,
    /// The size of the text on the line that raised text is raised from: what [`Style::rise`] is of.
    rise_from: f32,
    /// The size of a heading's text that names none: what the size of a superscript in it is a share of.
    heading: Option<u8>,
    font: Option<Rc<str>>,
    align: Align,
    /// Whether that alignment names a side or follows the direction ([`bidi::placed`]).
    align_from: AlignFrom,
    /// The direction asked for (`dir`, `direction`), inherited as in a browser.
    dir: Dir,
    /// How the text keeps its white space (`white-space`), inherited as in a browser.
    white_space: WhiteSpace,
    /// The alignment in force comes from the `align` of a cell, a row, a `<div>` or a `<p>`, or
    /// from a `<center>`, not from a style: a table inside starts again at the left, as in a
    /// browser (its `-webkit-` alignments).
    align_attr: bool,
    /// The alignment in force is the left a table started again from: a `<th>` in it is
    /// centred, as in a browser.
    align_reset: bool,
    line_height: Option<LineHeight>,
    link: Option<Arc<str>>,
    /// The link in force is drawn without its line ([`Span::bare`]).
    bare: bool,
    /// The font size in force is too small to be meant to be read (2 pixels or less): text
    /// written at it is not shown. It lasts until an element inside names a size that can be
    /// read, or carries a class or an id ([`Delta::hooked`]), and it hides nothing but text:
    /// newsletters set a size of nothing around their pictures and columns to close the gaps
    /// between them.
    tiny: bool,
    /// That size is more than nothing (`1px`, not `0`): its text, though not shown, still takes a
    /// line of a pixel or so, as a divider's `&nbsp;` does in a browser.
    tiny_some: bool,
    /// The element that asked for that size carries a class or an id itself: what is in the
    /// elements inside it is not held to it.
    tiny_hooked: bool,
}

impl Style {
    fn span(&self, text: String) -> Span {
        Span {
            text,
            bold: self.bold,
            weight: self.weight,
            italic: self.italic,
            underline: self.underline,
            strike: self.strike,
            code: self.code,
            link: self.link.clone(),
            inert: None,
            bare: self.bare && self.link.is_some(),
            found: false,
            cut: false,
            color: self.color,
            background: self.background,
            size: self.size,
            font: self.font.as_deref().map(str::to_string),
            rise: self.rise,
        }
    }

    fn matches(&self, span: &Span) -> bool {
        self.bold == span.bold
            && self.weight == span.weight
            && self.italic == span.italic
            && self.underline == span.underline
            && self.strike == span.strike
            && self.code == span.code
            && self.color == span.color
            && self.background == span.background
            && self.size == span.size
            && self.rise == span.rise
            && self.font.as_deref() == span.font.as_deref()
            && self.link.as_deref() == span.link.as_deref()
            && (self.bare && self.link.is_some()) == span.bare
    }

    /// What a span in this style repeats of the link and font it names ([`COPY_ALLOWANCE`]).
    fn copied(&self) -> usize {
        self.link.as_deref().map_or(0, str::len).saturating_add(self.font.as_deref().map_or(0, str::len))
    }

    /// A span of `text` in this style, when what it repeats fits in `room` (which it then takes
    /// from); else the same without its link (and so without a link's bare line) and font.
    fn span_within(&self, text: String, room: &mut usize) -> Span {
        let cost = self.copied();
        if cost <= *room {
            *room -= cost;
            self.span(text)
        } else {
            Span { link: None, bare: false, font: None, ..self.span(text) }
        }
    }
}

/// What one element changes in the style around it.
#[derive(Clone, Debug, Default)]
struct Delta {
    bold: Option<bool>,
    /// A `font-weight`, which `bold` stands in for where it is not read against the weight around.
    weight: Option<Weight>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    code: Option<bool>,
    /// `Some(None)`: back to the reader's own colour (a link doesn't take the colour around it).
    color: Option<Option<Rgb>>,
    background: Option<Rgb>,
    size: Option<Size>,
    /// How far an inline element raises its text (`<sup>`, `vertical-align: super`).
    rise: Option<Rise>,
    /// A heading's own size ([`Style::heading`]).
    heading: Option<u8>,
    font: Option<Rc<str>>,
    align: Option<Align>,
    /// Whether that alignment names a side or follows the direction.
    align_from: AlignFrom,
    dir: Option<Dir>,
    /// `white-space`: how the text keeps its white space.
    white_space: Option<WhiteSpace>,
    /// That alignment is one a table inside starts again from ([`Style::align_attr`]).
    align_attr: bool,
    /// A table: the `align` of a cell, a row, a `<div>` or a `<p>`, or a `<center>`, outside does
    /// not reach its text (a style's does).
    table: bool,
    /// `Some(None)`: `normal`.
    line_height: Option<Option<LineHeight>>,
    link: Option<Option<Arc<str>>>,
    /// Set with `link`: whether the link is drawn without its line.
    bare: bool,
    /// A table cell: formatting elements and highlights from outside stop here (an unclosed `<b>`
    /// above a table does not make the table bold). Colour, size and alignment are inherited, as
    /// in a browser, and a link around a table still leads somewhere.
    cell: bool,
    /// The element carries a `class` or an `id`: the hooks by which a style sheet gives sizes.
    /// Unless a style sheet gave the element a size, a size of nothing around such an element says nothing
    /// of the size its text really has (builders set nothing on every cell and the sizes that
    /// count by class), and its text is shown.
    hooked: bool,
    /// The element is not there at all (`display: none`), nor is anything in it.
    gone: bool,
}

impl Delta {
    /// What a `style` attribute asks for.
    fn of(css: &Css) -> Delta {
        Delta {
            bold: css.bold,
            weight: css.weight,
            italic: css.italic,
            underline: css.underline,
            strike: css.strike,
            color: css.color.map(Some),
            size: css.size,
            font: css.font.as_deref().map(Rc::from),
            align: css.align,
            align_from: css.align_from,
            dir: css.direction,
            white_space: css.white_space,
            line_height: css.line_height,
            gone: css.display_none,
            ..Delta::default()
        }
    }

    /// The alignment the `align` of a cell, a row, a `<div>` or a `<p>` (or a `<center>`) asks
    /// for, unless a style asks for one.
    fn or_attr_align(&mut self, value: Option<&str>) {
        if self.align.is_none() && self.or_attr_side(value) {
            self.align_attr = true;
        }
    }

    /// The side an `align` attribute names, for an element whose style names none; whether it
    /// gave one. `justify` is not a side: the text stays at the start of its line, as a style's
    /// `text-align: justify` does ([`AlignFrom::Flow`]).
    fn or_attr_side(&mut self, value: Option<&str>) -> bool {
        let Some(align) = value.and_then(style::attr_align) else {
            return false;
        };
        self.align = Some(align);
        self.align_from = if value.is_some_and(style::attr_justify) { AlignFrom::Flow } else { AlignFrom::Side };
        true
    }

    /// The style inside the element.
    fn apply(&self, parent: &Style, max_font_px: u8) -> Style {
        let mut style = parent.clone();
        // A size of nothing is inherited, as in a browser, but not past a class or an id: not
        // by an element that carries one, and not from an element that does.
        style.tiny = parent.tiny && !parent.tiny_hooked && !self.hooked;
        style.tiny_hooked = false;
        if self.cell {
            style.bold = false;
            style.weight = None;
            style.italic = false;
            style.underline = false;
            style.strike = false;
            style.code = false;
            style.background = None;
            style.rise = 0;
        }
        if let Some(weight) = self.weight {
            let n = weight.within(style.weight.unwrap_or(if style.bold { 700 } else { 400 }));
            style.bold = n >= 600;
            style.weight = Some(n).filter(|n| *n != 400 && *n != 700);
        } else if let Some(bold) = self.bold {
            style.bold = bold;
            style.weight = None;
        }
        style.italic = self.italic.unwrap_or(style.italic);
        style.underline = self.underline.unwrap_or(style.underline);
        style.strike = self.strike.unwrap_or(style.strike);
        style.code = self.code.unwrap_or(style.code);
        if let Some(color) = self.color {
            style.color = color;
        }
        if self.background.is_some() {
            style.background = self.background;
        }
        if self.table && style.align_attr {
            style.align = Align::Left;
            style.align_from = AlignFrom::Nothing;
            style.align_attr = false;
            style.align_reset = true;
        }
        if let Some(align) = self.align {
            style.align = align;
            // (`align`, given as an attribute, names a side.)
            style.align_from = if self.align_from == AlignFrom::Flow { AlignFrom::Flow } else { AlignFrom::Side };
            style.align_attr = self.align_attr;
            style.align_reset = false;
        }
        if let Some(dir) = self.dir {
            style.dir = dir;
        }
        if let Some(white_space) = self.white_space {
            style.white_space = white_space;
        }
        if let Some(line_height) = self.line_height {
            style.line_height = line_height;
        }
        if self.font.is_some() {
            style.font = self.font.clone();
        }
        if let Some(link) = &self.link {
            style.link = link.clone();
            style.bare = self.bare;
        }
        if let Some(rise) = self.rise {
            let around = parent.size.or(parent.heading).map_or(BASE_FONT_PX, f32::from);
            if style.rise == 0 {
                style.rise_from = around;
            }
            style.rise = rise.within(style.rise, around, style.rise_from);
        }
        if self.heading.is_some() {
            style.heading = self.heading;
        }
        if let Some(size) = self.size {
            // A share of a size that is nothing is nothing still.
            let resolved = if parent.tiny && matches!(size, Size::Scale(_)) {
                None
            } else {
                size.resolve(parent.size.or(parent.heading.filter(|_| self.rise.is_some())), max_font_px)
            };
            match resolved {
                Some(px) => {
                    style.size = Some(px);
                    style.tiny = false;
                }
                None => {
                    style.tiny_some = match size {
                        Size::Px(px) => px > 0.0,
                        Size::Scale(scale) => scale > 0.0 && (!parent.tiny || parent.tiny_some),
                    };
                    style.tiny = true;
                    style.tiny_hooked = self.hooked;
                }
            }
        }
        style
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numbering {
    Decimal,
    LowerAlpha,
    UpperAlpha,
    LowerRoman,
    UpperRoman,
}

/// A `<div>`, a `<p>` and the like.
#[derive(Debug, Default)]
struct BlockNode {
    /// A paragraph gap follows it.
    margin: bool,
    /// It has a left border: its content is shown as a quote.
    quote: bool,
    /// It has a bottom border: a rule follows it.
    rule: bool,
    /// How that rule looks.
    rule_line: Line,
    /// The room from the sides it adds for what is inside it, taken back when it ends.
    inset: [u8; 2],
    /// Its bottom margin in pixels, when it gives one: the gap that follows it.
    gap: u8,
    /// An Outlook list paragraph.
    mso: bool,
    /// It has a background or a frame: its blocks are collected apart.
    boxed: Option<BoxBuild>,
}

#[derive(Debug)]
struct BoxBuild {
    background: Option<Rgb>,
    outline: bool,
    /// A `max-width` caps it (the whole room when none), and automatic margins centre it.
    width: Option<Length>,
    align: Align,
    padding: Option<Insets>,
    lines: [Line; 4],
    radius: u8,
    /// The room left and right of the box.
    margin: [u8; 2],
    /// The height of a coloured bar, when the box holds nothing ([`bar_px`]).
    bar: Option<u8>,
    /// `display: inline-block`: a box on a line.
    inline: bool,
    /// `display: table`: a block as wide as what it holds, which stands at the left (or in the
    /// middle, by automatic margins) whatever the text-align round it.
    table: bool,
    /// What holds it, for telling whether a box before it is on its line ([`Frame::after_box`]).
    parent: usize,
    bg_picture: Option<Box<BgPicture>>,
}

#[derive(Debug)]
struct TableBuild {
    /// Spacing already queued when an implied table opened.
    before: (u8, u8, u8),
    rows: Vec<Row>,
    compose_grid: bool,
    row_group_start: usize,
    width: Option<Length>,
    background: Option<Rgb>,
    align: Align,
    /// The alignment round it that its text does not take ([`Style::align_attr`]: the `align` of
    /// a cell, a row, a `<div>` or a `<p>`, or a `<center>`), when it is not the left. A browser
    /// makes a table with no width of its own as wide as what is in it, up to the line, and
    /// stands it there; so when such a table is unwrapped into its blocks, what is at the left in
    /// it stands there instead (exact for a line; longer text is aligned line by line).
    outer_align: Option<Align>,
    /// `border="1"`.
    border: bool,
    /// A border on the table itself.
    outline: bool,
    lines: [Line; 4],
    radius: u8,
    margin: [u8; 2],
    /// Its bottom margin in pixels.
    gap_below: u8,
    /// `role="presentation"`.
    presentation: bool,
    /// It has `<th>`, `<thead>` or `<caption>`.
    header: bool,
    /// There was no `<table>`: a stray `<tr>` or `<td>` started it.
    implied: bool,
    /// This implied table came from styled rows or cells inside an ordinary element.
    css_implied: bool,
    /// Nested too deep to be a grid: its cells are not kept apart.
    flat: bool,
    /// At a cap: no more rows or cells are opened, the last cell takes what follows.
    full: bool,
    /// The row being read is the last one this table may have.
    last_row: bool,
    spacing: Option<u8>,
    /// `cellpadding`: the room inside each of its cells on the sides they give none of their own.
    cell_padding: Option<u8>,
    /// The table section being read (`<tbody>`, `<thead>`, `<tfoot>`) is not there (`display:
    /// none`, `hidden`): its rows are gone with it.
    section_gone: bool,
    inline: bool,
    bg_picture: Option<Box<BgPicture>>,
    /// A box on a line floated to the side `align` says ([`Table::float`]).
    float: bool,
    /// What holds it, when it is a box on a line ([`BoxBuild::parent`]).
    parent: usize,
}

#[derive(Debug)]
struct RowBuild {
    cells: Vec<Cell>,
    background: Option<Rgb>,
    /// What its cells take when they don't say.
    valign: Option<VAlign>,
    /// At [`MAX_TABLE_COLUMNS`]: the last cell takes what follows.
    full: bool,
    /// Not there at all (`display: none`, `hidden`): left out, with its cells. A row hidden in
    /// its place keeps it, its cells held ([`Cell::held`]).
    gone: bool,
}

#[derive(Debug)]
struct CellBuild {
    header: bool,
    colspan: u16,
    rowspan: u16,
    background: Option<Rgb>,
    width: Option<Length>,
    border: Sides,
    lines: [Line; 4],
    padding: Option<Insets>,
    radius: u8,
    valign: Option<VAlign>,
    bg_picture: Option<Box<BgPicture>>,
    /// The height of a coloured bar, when the cell holds nothing ([`bar_px`]).
    bar: Option<u8>,
    /// Not there at all (`display: none`, `hidden`): it is left out of its row, as in a browser.
    gone: bool,
    /// Hidden in its place ([`Cell::held`]).
    held: bool,
    /// It held text of a size more than nothing that was too small to keep ([`Style::tiny_some`]).
    faint: bool,
    /// [`Builder::unshown`] when it was opened.
    unshown_at: usize,
    /// Its own style gives it padding on a side (not the table's `cellpadding`).
    padded: bool,
    /// The room of spacer rows at its foot ([`Cell::room_below`]).
    room_below: u8,
}

/// What an open element is.
#[derive(Debug)]
enum Kind {
    /// `<b>`, `<a>`, `<font>`…: stays open across the end of a block, as in a browser.
    Format,
    /// `<span>` and the like.
    Inline,
    /// Outlook's written-out list marker (`mso-list:Ignore`): not shown, read for the marker.
    Marker,
    Block(BlockNode),
    /// An `<a>` or `<span>` laid out as a box on a line; `true` for a formatting element (`<a>`).
    InlineBox(Box<BoxBuild>, bool),
    List {
        /// The number of the next item of an ordered list.
        next: Option<u32>,
        numbering: Numbering,
        /// A paragraph gap follows the list (it has a bottom margin).
        margin: bool,
    },
    /// A list item: the depth of its list, and which one it is ([`Block::item`]).
    Item(u8, u32),
    /// `margin`: a paragraph gap follows it.
    Quote {
        margin: bool,
    },
    Pre,
    Heading(u8),
    Table(Box<TableBuild>),
    Row(RowBuild),
    Cell(CellBuild),
    /// A styled row or cell whose text stays in the last cell at the table's cap.
    CssTableOverflow,
}

/// An open element.
#[derive(Debug)]
struct Node {
    /// The element's name, with aliases folded (`strong` is `b`).
    name: &'static str,
    kind: Kind,
    delta: Delta,
    /// The style inside the element.
    style: Style,
    hidden: bool,
    /// Where its start tag ended in the input, and the number of the next start tag: where a
    /// look at what it holds begins ([`Look`]).
    at: (usize, usize),
}

/// What the blocks of a frame are numbered against, saved while an inner frame is being read.
#[derive(Debug, Default)]
struct Context {
    quote: usize,
    lists: usize,
    pre: usize,
    heading: Option<u8>,
    item: Option<BlockKind>,
    mso_item: bool,
    inset: [u16; 2],
}

/// Where blocks are collected: the message, a table cell, or a block with its own background.
#[derive(Debug, Default)]
struct Frame {
    blocks: Vec<Block>,
    /// Blank lines waiting for the next block.
    space: u8,
    /// The pixels of margin waiting for the next block.
    gap: u8,
    /// The pixels of spacer rows since the last block, kept by the cell when no block follows.
    spacer: u8,
    /// The last thing added was a box on a line, held by the element with this id.
    after_box: Option<usize>,
    /// White space was written since that box.
    box_space: bool,
    outer: Context,
}

struct Builder {
    root: Frame,
    /// The frames inside the message, innermost last.
    frames: Vec<Frame>,
    /// Blocks made so far, in every frame.
    count: usize,
    /// Elements the builder has taken so far: opened as a node, or drawn as a picture or a rule.
    /// Not the ones it skips (in a `<template>`, past [`MAX_DEPTH`], hidden, in the head).
    took: usize,
    /// Table cells made so far.
    cells: usize,
    /// The block being built; empty when none is.
    spans: Vec<Span>,
    kind: BlockKind,
    align: Align,
    /// Where that alignment came from, and the direction asked for: with the block's text, the
    /// side it stands at ([`bidi`]).
    align_from: AlignFrom,
    dir: Dir,
    /// It is part of a list item ([`Block::in_item`]).
    in_item: bool,
    /// Which one ([`Block::item`]).
    in_which: u32,
    /// The list items opened so far.
    items: u32,
    line_height: Option<LineHeight>,
    /// The enclosing block's value, when an inline element supplies a tentative override.
    block_line_height: Option<LineHeight>,
    /// Stack position and start tag of the inline element that supplied the override.
    inline_line_height: Option<(usize, usize)>,
    /// Room from the sides, left and right, that the open elements that are not boxes ask for
    /// (the margins and padding of a `<div>` that has no frame of its own), in pixels.
    inset: [u16; 2],
    /// The style may have changed since the last character: the next one may need a new span.
    fresh: bool,
    nodes: Vec<Node>,
    base: Style,
    /// Structural elements opened past [`MAX_DEPTH`], whose end tags are skipped.
    overflow: usize,
    /// The same for inline elements.
    inline_overflow: usize,
    /// Open elements that are hidden; while there is one, nothing is added.
    hidden: usize,
    /// The text of what is hidden, when it is wanted: only the owner's search and agents read it.
    unseen: Option<String>,
    /// How a link's address is judged, when the HTML is the owner's own ([`parse_text_own`]); such
    /// HTML also keeps its large sizes ([`Self::max_font_px`]). Never set for received mail.
    own_link: Option<fn(&str) -> Option<String>>,
    compose_tables: ComposeTables,
    /// A space is due before the next hidden word.
    unseen_gap: bool,
    /// Open tables that a stray `<tr>` or `<td>` started.
    implied: usize,
    quote: usize,
    lists: usize,
    pre: usize,
    heading: Option<u8>,
    /// The marker of a list item that has no text yet.
    item: Option<BlockKind>,
    /// The item is an Outlook list paragraph, whose marker is still to be read.
    mso_item: bool,
    /// Open written-out markers, and their text.
    capture: usize,
    marker: String,
    /// Right after `<pre>`: a first line break is not part of the text.
    pre_start: bool,
    /// Inside `<template>`, which is never shown.
    template: usize,
    /// The last thing added was a picture, and the line it is in goes on: what comes next in
    /// that line, before a line break or a block of its own, stands beside it.
    after_picture: bool,
    /// What was written in `spans` since they were empty: anything but spaces and tabs, and
    /// anything that shows ([`is_blank`]). Noted as it comes: white space kept by `white-space`
    /// can be as long as the message, and is not to be read again at each newline or element.
    written: bool,
    inked: bool,
    /// The last character of `spans` is white space its style keeps.
    kept_space: bool,
    /// Boxes on a line made so far ([`MAX_INLINE_BOXES`]).
    inline_boxes: usize,
    /// Where the start tag being read ended, and the number of the next one.
    at: (usize, usize),
    /// The element being opened may be a box on a line, held by the element with this id: all
    /// that its holder holds, besides boxes, is white space ([`Look`]).
    boxed: Option<usize>,
    /// Whether the pictures written into the message are decoded (not when only text is wanted).
    decode: bool,
    /// What those have taken so far.
    budget: Budget,
    /// What the spans and pictures still to be made may repeat of links and fonts
    /// ([`COPY_ALLOWANCE`]).
    copies: usize,
    /// What is shown of each token read, when it is asked for ([`seen`]).
    seen: Option<Seen>,
    /// The picture of the `<img>` being read was drawn, for `seen`.
    drew: Option<Drew>,
    /// The pictures written into the message are counted as the pane counts them, not decoded
    /// (a `seen` that doesn't decode).
    count_only: bool,
    /// A picture drawn from a `cid:` address is read as the mark the composer's text puts in its
    /// place, a character of text, not a picture block ([`Record::Composer`]).
    stand_in: bool,
    /// The text the `<img>` tag being read is read as, in its place ([`parse_text_in_place`]).
    in_place: Option<String>,
    /// A read with texts in place of tags ([`parse_text_in_place`]): [`STAND_IN`] is put only
    /// while one of them is (`marking`), never for the HTML's own text.
    marks: bool,
    marking: bool,
    /// How many times a token has put something into the blocks so far, for [`Seen::put`].
    put: usize,
    /// How many tokens read so far were not shown (but blank text linked to nothing), for
    /// [`Seen::unshown_cell`].
    unshown: usize,
    /// [`Seen::looks`] are recorded.
    looks: bool,
    /// The spans of the block being read, as the tokens that put them and their format's key,
    /// until the block is made ([`Seen::looks`]); and the token and span last noted there, with
    /// that span's look.
    pending: Vec<(usize, LookKey)>,
    noted: Option<(usize, usize, LookKey)>,
    /// Where in `seen` the written-out marker being read starts; once read, there and the
    /// marker the pane makes of it, until its item's text shows it.
    marker_at: Option<usize>,
    marker_due: Option<(usize, String)>,
    /// Open `<svg>` and `<math>`, whose `<template>` is none (foreign content, as in a browser):
    /// for each, how many nodes were open when it was (so that it ends with what holds it), and
    /// whether it is a `<math>`.
    foreign: Vec<(usize, bool)>,
    /// The text being read is raw text (inside `<xmp>`): shown as it is written, `&lt;` too (#3542).
    raw: bool,
}

/// Text as it is shown: its character references read, unless it is raw text (`as_written`).
fn decoded(as_written: bool, text: &str) -> String {
    if as_written { text.to_string() } else { unescape(text) }
}

impl Builder {
    fn new(decode: bool) -> Builder {
        Builder {
            root: Frame::default(),
            frames: Vec::new(),
            count: 0,
            took: 0,
            cells: 0,
            spans: Vec::new(),
            kind: BlockKind::Paragraph,
            align: Align::Left,
            align_from: AlignFrom::Nothing,
            dir: Dir::Ltr,
            in_item: false,
            in_which: 0,
            items: 0,
            line_height: None,
            block_line_height: None,
            inline_line_height: None,
            inset: [0, 0],
            fresh: true,
            nodes: Vec::new(),
            base: Style::default(),
            overflow: 0,
            inline_overflow: 0,
            hidden: 0,
            unseen: None,
            own_link: None,
            compose_tables: ComposeTables::Off,
            unseen_gap: false,
            implied: 0,
            quote: 0,
            lists: 0,
            pre: 0,
            heading: None,
            item: None,
            mso_item: false,
            capture: 0,
            marker: String::new(),
            pre_start: false,
            template: 0,
            after_picture: false,
            written: false,
            inked: false,
            kept_space: false,
            inline_boxes: 0,
            at: (0, 0),
            boxed: None,
            decode,
            budget: Budget::default(),
            copies: COPY_FLOOR,
            seen: None,
            drew: None,
            count_only: false,
            stand_in: false,
            in_place: None,
            marks: false,
            marking: false,
            put: 0,
            unshown: 0,
            looks: false,
            pending: Vec::new(),
            noted: None,
            marker_at: None,
            marker_due: None,
            foreign: Vec::new(),
            raw: false,
        }
    }

    fn token(&mut self, token: Token<'_>) {
        // (What is left out of the pane: everything while an element around it is hidden or a
        // `<template>` is open, and text too small to read.)
        let text = matches!(token, Token::Text(_));
        let shown = text && self.hidden == 0 && self.template == 0 && !self.style().tiny;
        let capture = self.capture;
        let put = self.put;
        // (Blank text, a no-break space, linked to nothing hides nothing: a spacer cell's.)
        let blank =
            self.seen.is_some() && matches!(&token, Token::Text(raw) if decoded(self.raw, raw).chars().all(is_blank)) && self.style().link.is_none();
        // (An `<xmp>`'s text is the token after its start tag.)
        let raw_next = matches!(&token, Token::Open(tag) if tag.name == "xmp");
        self.token_read(token);
        self.raw = raw_next;
        let Some(seen) = self.seen.as_mut() else { return };
        let at = seen.shown.len();
        let shown = if text { shown } else { self.hidden == 0 && self.template == 0 };
        seen.shown.push(shown);
        seen.put.push(self.put != put);
        if !shown && !blank {
            self.unshown = self.unshown.saturating_add(1);
        }
        if let Some(drew) = self.drew.take() {
            seen.drawn.push((at, drew));
        }
        // A written-out marker in nothing else hidden starts here.
        if capture == 0 && self.capture > 0 && self.hidden == self.capture && self.template == 0 {
            self.marker_at = Some(at);
        }
    }

    fn token_read(&mut self, token: Token<'_>) {
        match token {
            Token::Text(text) => {
                if self.template == 0 {
                    self.text(text);
                }
            }
            Token::Open(tag) => {
                self.pre_start = false;
                self.note_boundary(&tag.name);
                // A template counts while it is what leaves its content out: not inside SVG or
                // MathML, where it is no template, nor inside what is hidden already, which ends
                // where it would have ended without it. (An SVG or MathML element ends with what
                // holds it, if not before.)
                let open = self.nodes.len();
                self.foreign.retain(|(at, _)| *at <= open);
                // (An HTML element that can't be in SVG or MathML ends them, as in a browser.)
                if breaks_out_of_foreign(&tag) {
                    self.foreign.clear();
                }
                if tag.name == "template" && (self.template > 0 || (self.hidden == 0 && self.foreign.is_empty())) {
                    self.template = self.template.saturating_add(1);
                } else if self.template == 0 {
                    if matches!(tag.name.as_str(), "svg" | "math") && !tag.self_closing && self.foreign.len() < MAX_FOREIGN {
                        self.foreign.push((open, tag.name == "math"));
                    }
                    self.open(&tag);
                }
            }
            Token::Close(name) => {
                self.pre_start = false;
                self.note_boundary(&name);
                if name == "template" && self.template > 0 {
                    self.template -= 1;
                } else if self.template == 0 {
                    // (`</svg>` ends the innermost SVG element and what is open inside it; `</p>`
                    // and `</br>` end them all, as in a browser. lean: inside `<foreignObject>`,
                    // `<desc>` or `<title>` an HTML element ends them too, where a browser keeps
                    // them open: the pane then takes a `<template>` after for one, and shows less.)
                    if matches!(name.as_str(), "p" | "br") {
                        self.foreign.clear();
                    } else if matches!(name.as_str(), "svg" | "math")
                        && let Some(at) = self.foreign.iter().rposition(|(_, math)| *math == (name == "math"))
                    {
                        self.foreign.truncate(at);
                    }
                    self.end(&name);
                }
            }
        }
    }

    /// The spans read so far make no block: their looks are not noted.
    fn forget_looks(&mut self) {
        self.pending.clear();
        self.noted = None;
    }

    /// The read stops short of the end ([`Seen::stopped`]).
    fn stop(&mut self) {
        if let Some(seen) = self.seen.as_mut() {
            seen.stopped = true;
        }
    }

    /// The blocks read, and what was recorded of them ([`Seen`]), once what is still open ends.
    fn finish(mut self) -> (Vec<Block>, Option<Seen>) {
        self.flush();
        while let Some(node) = self.nodes.pop() {
            self.leave(node);
        }
        self.flush();
        // Every frame was closed with its element; this only guards against a slip above.
        while let Some(frame) = self.frames.pop() {
            self.root.blocks.extend(frame.blocks);
        }
        (self.root.blocks, self.seen)
    }

    fn frame(&mut self) -> &mut Frame {
        match self.frames.last_mut() {
            Some(frame) => frame,
            None => &mut self.root,
        }
    }

    fn style(&self) -> &Style {
        match self.nodes.last() {
            Some(node) => &node.style,
            None => &self.base,
        }
    }

    /// The style whose alignment and direction text or a picture that starts here takes. One
    /// written in a table or a row outside its cells (bare, or in an element there that doesn't
    /// align it) stands before the table, as in a browser, aligned as what is round the table is
    /// (a table starts again at the left from some alignments: [`Style::align_attr`]).
    fn loose_style(&self) -> &Style {
        for (i, node) in self.nodes.iter().enumerate().rev() {
            match node.kind {
                // (A table too deep to be laid out holds its cells' content itself.)
                Kind::Cell(_) => break,
                Kind::Table(ref t) if t.flat => break,
                Kind::Table(_) | Kind::Row(_) => {
                    let table = self.nodes.get(..=i).and_then(|below| below.iter().rposition(|n| matches!(n.kind, Kind::Table(_))));
                    return table.and_then(|t| self.nodes.get(..t)).and_then(<[Node]>::last).map_or(&self.base, |n| &n.style);
                }
                _ if node.delta.align.is_some() => break,
                _ => {}
            }
        }
        self.style()
    }

    // ---- text ----

    /// An element that is not inline ends the word before it: what is hidden on both sides of it
    /// is two words, as the visible text of two paragraphs is.
    fn note_boundary(&mut self, name: &str) {
        const INLINE: [&str; 22] = [
            "span", "a", "b", "i", "u", "em", "strong", "font", "small", "big", "sub", "sup", "code", "abbr", "cite", "s", "strike", "mark", "q",
            "tt", "del", "ins",
        ];
        if self.unseen.is_some() && !INLINE.contains(&name) {
            self.unseen_gap = true;
        }
    }

    /// Keep the words of text the message hides, when they are wanted. Invisible characters that
    /// pad a preheader are dropped; text in two inline elements that touch (`<span>Hel</span>
    /// <span>lo</span>`) is one word, as it is when it is shown; white space, a line break or a
    /// block element between two is a space.
    fn note_unseen(&mut self, raw: &str) {
        let Some(buf) = self.unseen.as_mut() else { return };
        if buf.len() >= MAX_HIDDEN_TEXT {
            return;
        }
        let text = decoded(self.raw, truncate(raw, MAX_HIDDEN_TEXT));
        let text: String = text
            .chars()
            .filter(|c| c.is_whitespace() || !c.is_control())
            .filter(|c| !matches!(c, '\u{AD}' | '\u{34F}' | '\u{200B}'..='\u{200F}' | '\u{2060}' | '\u{FEFF}'))
            .collect();
        if text.starts_with(char::is_whitespace) {
            self.unseen_gap = true;
        }
        for (n, word) in text.split_whitespace().enumerate() {
            let space = usize::from(!buf.is_empty());
            if buf.len() + space + word.len() > MAX_HIDDEN_TEXT {
                return;
            }
            if (n > 0 || self.unseen_gap) && !buf.is_empty() {
                buf.push(' ');
            }
            self.unseen_gap = false;
            buf.push_str(word);
        }
        self.unseen_gap = text.ends_with(char::is_whitespace) || self.unseen_gap;
    }

    fn text(&mut self, raw: &str) {
        if self.hidden > 0 {
            if self.capture > 0 && self.marker.len() < MAX_MARKER {
                let room = MAX_MARKER - self.marker.len();
                let text = decoded(self.raw, truncate(raw, 256));
                self.marker.extend(text.chars().take(room));
            }
            self.note_unseen(raw);
            return;
        }
        if self.style().tiny {
            // (White space alone draws no line in a browser; a no-break space does.)
            if self.style().tiny_some && decoded(self.raw, raw).chars().any(|c| !c.is_ascii_whitespace()) {
                // (The cell it is in is a divider of a pixel, when it holds nothing else.)
                let cell = self.nodes.iter_mut().rev().take_while(|n| !matches!(n.kind, Kind::Table(_))).find_map(|n| match &mut n.kind {
                    Kind::Cell(cell) => Some(cell),
                    _ => None,
                });
                if let Some(cell) = cell {
                    cell.faint = true;
                }
            }
            self.note_unseen(raw);
            return;
        }
        let text = decoded(self.raw, raw);
        if self.frame().after_box.is_some() && text.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{a0}')) {
            // White space between two boxes is the gap between them.
            self.frame().box_space = true;
        }
        let white_space = self.style().white_space;
        if white_space != WhiteSpace::Normal && self.pre == 0 && self.only_layout(&text) {
            return;
        }
        if self.pre > 0 || white_space == WhiteSpace::Keep {
            // (The one newline a `<pre>` element's start tag is written before is the element's
            // own and is dropped; a `white-space` asks for none of that.)
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                let c = match c {
                    '\r' if chars.peek() == Some(&'\n') => continue,
                    '\r' => '\n',
                    c => c,
                };
                if std::mem::take(&mut self.pre_start) && c == '\n' {
                    continue;
                }
                if c == '\n' && self.pre == 0 && self.end_picture_line() {
                    continue;
                }
                if c == '\n' || c == '\t' || !c.is_control() {
                    self.push(c);
                }
            }
            return;
        }
        if white_space == WhiteSpace::Breaks {
            // (`pre-line`: the white space collapses, but a newline in the text breaks the line.)
            let mut chars = text.chars().peekable();
            while let Some(c) = chars.next() {
                let c = match c {
                    '\r' if chars.peek() == Some(&'\n') => continue,
                    '\r' => '\n',
                    c => c,
                };
                match c {
                    // (Room above the first block is none, but this line is of the text.)
                    '\n' if self.spans.is_empty() && self.frame().blocks.is_empty() => self.push(c),
                    '\n' => self.line_break(),
                    ' ' | '\t' | '\x0C' => self.space(),
                    c if !c.is_control() => self.push(c),
                    _ => {}
                }
            }
            return;
        }
        for c in text.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C') {
                self.space();
            } else if !c.is_control() {
                self.push(c);
            }
        }
    }

    /// Whether `text` is the white space the source is laid out with, though the style keeps white
    /// space: between a table's own tags, where a browser draws none, or before the first text of
    /// a list item, whose marker would go to an empty line.
    fn only_layout(&self, text: &str) -> bool {
        self.spans.is_empty()
            && text.chars().all(|c| c.is_ascii_whitespace())
            && (self.item.is_some()
                || self.nodes.iter().rev().find_map(|n| match &n.kind {
                    Kind::Table(_) | Kind::Row(_) => Some(true),
                    Kind::Cell(_) | Kind::InlineBox(..) => Some(false),
                    Kind::Block(block) if block.boxed.is_some() => Some(false),
                    _ => None,
                }) == Some(true))
    }

    /// Collapsible white space: at most one space, and none at the start of a block or line.
    fn space(&mut self) {
        if self.spans.last().is_some_and(|last| !last.text.ends_with([' ', '\n'])) {
            self.append(' ');
        }
    }

    /// One visible character of the current block.
    fn push(&mut self, c: char) {
        // (A text read in place of a tag puts the only ones, `marks`.)
        if c == STAND_IN && self.marks && !self.marking {
            return;
        }
        if self.spans.is_empty() {
            self.settle();
            self.kind = if self.pre > 0 {
                BlockKind::Preformatted
            } else if let Some(item) = self.item.take() {
                // (Its written-out marker is shown with it, as the pane makes it.)
                if let (Some(seen), Some((at, marker))) = (self.seen.as_mut(), self.marker_due.take()) {
                    if let Some(shown) = seen.shown.get_mut(at) {
                        *shown = true;
                    }
                    seen.after.push((at, marker));
                }
                item
            } else if let Some(level) = self.heading {
                BlockKind::Heading(level)
            } else if let Some(depth) = self.item_depth() {
                // A further paragraph of a list item stays under it.
                BlockKind::ListItem { marker: Marker::None, depth }
            } else {
                BlockKind::Paragraph
            };
            let loose = self.loose_style();
            (self.align, self.align_from, self.dir) = (loose.align, loose.align_from, loose.dir);
            self.in_item = matches!(self.kind, BlockKind::ListItem { .. }) || self.inside_item();
            self.in_which = self.which_item();
            self.start_line_height();
            self.fresh = true;
        }
        self.append(c);
    }

    /// Add a character in the current style, to the last span when it has the same style.
    fn append(&mut self, c: char) {
        let style = match self.nodes.last() {
            Some(node) => &node.style,
            None => &self.base,
        };
        if self.spans.is_empty() {
            (self.written, self.inked) = (false, false);
        }
        self.written |= !matches!(c, ' ' | '\t');
        self.inked |= !is_blank(c);
        self.kept_space = c == ' ' && style.white_space == WhiteSpace::Keep;
        if let Some((index, start)) = self.inline_line_height
            && !is_blank(c)
            && (self.nodes.get(index).is_none_or(|node| node.at.1 != start) || self.line_height != style.line_height)
        {
            self.line_height = self.block_line_height;
            self.inline_line_height = None;
        }
        match self.spans.last_mut() {
            Some(last) if !self.fresh || style.matches(last) => last.text.push(c),
            _ => self.spans.push(style.span_within(c.to_string(), &mut self.copies)),
        }
        self.fresh = false;
        if !is_blank(c) {
            self.put = self.put.saturating_add(1);
        }
        // (A link on white space is a link too.)
        if let (Some(seen), Some(link)) = (self.seen.as_mut(), self.spans.last().and_then(|span| span.link.as_ref())) {
            put_link(seen, link);
        }
        if let (Some(seen), true) = (self.seen.as_ref(), self.looks) {
            let (at, index) = (seen.shown.len(), self.spans.len());
            let noted = self.noted.as_ref().filter(|noted| noted.1 == index);
            if noted.is_none_or(|noted| noted.0 != at)
                && let Some(span) = self.spans.last()
            {
                // (The same span read on into another token has the same look.)
                let look = noted.map_or_else(|| span_key(span), |noted| Rc::clone(&noted.2));
                self.pending.push((at, Rc::clone(&look)));
                self.noted = Some((at, index, look));
            }
        }
    }

    /// Use an inline line height for a self-contained run such as a newsletter button.
    /// If the text goes on beyond that run, the paragraph keeps its own line height.
    fn start_line_height(&mut self) {
        self.line_height = self.style().line_height;
        self.inline_line_height = None;
        self.block_line_height = self.base.line_height;
        for (index, node) in self.nodes.iter().enumerate().rev() {
            if !matches!(node.kind, Kind::Inline | Kind::Format | Kind::Marker) {
                self.block_line_height = node.style.line_height;
                break;
            }
            if self.inline_line_height.is_none() && node.delta.line_height.is_some() {
                self.inline_line_height = Some((index, node.at.1));
            }
        }
    }

    fn line_break(&mut self) {
        // A line of text too small to see is as high as nothing.
        if self.hidden > 0 || self.style().tiny {
            return;
        }
        if self.pre > 0 {
            self.push('\n');
            return;
        }
        // A break with no text before it is an empty line; right after a picture, it only ends
        // the picture's line.
        if self.end_picture_line() {
            return;
        }
        if self.spans.is_empty() {
            self.add_space();
            return;
        }
        if !self.kept_space
            && let Some(last) = self.spans.last_mut()
        {
            let kept = last.text.trim_end_matches(' ').len();
            last.text.truncate(kept);
            if last.text.is_empty() {
                self.spans.pop();
                self.noted = None;
                self.fresh = true;
            }
        }
        if !self.spans.is_empty() {
            self.append('\n');
        }
    }

    /// Whether a line break here only ends the line of the picture before it: nothing but spaces
    /// (kept by `white-space`) was written beside it. They go.
    fn end_picture_line(&mut self) -> bool {
        if !self.after_picture || (!self.spans.is_empty() && self.written) {
            return false;
        }
        if !self.spans.is_empty() {
            self.spans.clear();
            self.forget_looks();
            self.fresh = true;
        }
        self.after_picture = false;
        true
    }

    /// Drop white space at the end of the block being built; the number of line breaks dropped.
    fn trim_tail(&mut self, pre: bool) -> usize {
        let mut breaks = 0;
        while let Some(last) = self.spans.last_mut() {
            let kept = if pre { last.text.trim_end_matches('\n').len() } else { last.text.trim_end_matches([' ', '\n']).len() };
            breaks += last.text.get(kept..).map_or(0, |tail| tail.matches('\n').count());
            last.text.truncate(kept);
            if !last.text.is_empty() {
                break;
            }
            self.spans.pop();
            self.noted = None;
            self.fresh = true;
        }
        breaks
    }

    // ---- blocks ----

    /// At least `lines` blank lines above the next block.
    fn want_space(&mut self, lines: u8) {
        if self.hidden == 0 {
            let frame = self.frame();
            frame.space = frame.space.max(lines.min(MAX_SPACE));
        }
    }

    /// At least `px` pixels of margin above the next block.
    fn want_gap(&mut self, px: u8) {
        if self.hidden == 0 && px > 0 {
            let frame = self.frame();
            frame.gap = frame.gap.max(px.min(MAX_BOX_PX));
        }
    }

    /// Room that adds to the room already asked for above the next block: a spacer row is as tall
    /// as its padding, and two of them are as tall as both.
    fn add_gap(&mut self, px: u8) {
        if self.hidden == 0 && px > 0 {
            let frame = self.frame();
            frame.gap = frame.gap.saturating_add(px).min(MAX_BOX_PX);
            frame.spacer = frame.spacer.saturating_add(px).min(MAX_BOX_PX);
        }
    }

    /// One more blank line above the next block.
    fn add_space(&mut self) {
        if self.hidden == 0 {
            let frame = self.frame();
            frame.space = frame.space.saturating_add(1).min(MAX_SPACE);
        }
    }

    /// End the block being built.
    fn flush(&mut self) {
        self.fresh = true;
        if self.spans.is_empty() {
            // Nothing in the line since the picture: whatever ends the block ends its line too.
            self.after_picture = false;
            return;
        }
        let pre = self.kind == BlockKind::Preformatted;
        let breaks = self.trim_tail(pre);
        let spans = std::mem::take(&mut self.spans);
        let kind = std::mem::replace(&mut self.kind, BlockKind::Paragraph);
        if spans.iter().all(|s| s.text.chars().all(is_blank)) {
            self.forget_looks();
            // A paragraph that holds only a no-break space is how mail programs write an empty
            // line; but the spaces between two pictures in a line only part them.
            if !self.after_picture {
                self.add_space();
            }
            return;
        }
        let beside = std::mem::take(&mut self.after_picture);
        let mut spans = spans;
        if beside {
            // The spaces between the picture and the text are the gap between them, drawn as such.
            // One pass: drop the blank spans in front in a single drain, then trim the first
            // span that has text (at a char boundary: `trim_start_matches` ends on one).
            let lead = spans.iter().position(|s| !s.text.chars().all(is_blank)).unwrap_or(spans.len());
            spans.drain(..lead);
            if let Some(first) = spans.first_mut() {
                let trimmed = first.text.trim_start_matches(is_blank);
                if trimmed.len() != first.text.len() {
                    first.text = trimmed.to_string();
                }
            }
        }
        // Text in the line of a picture stays in that line, at the picture's side, unless the
        // message says which way it reads.
        let dir = if beside && self.dir == Dir::Auto { Dir::Ltr } else { self.dir };
        let rtl = bidi::rtl(dir, spans.iter().flat_map(|s| s.text.chars()));
        let align = bidi::placed(self.align, self.align_from, rtl);
        let block = Block {
            quote: self.quote_depth(),
            align,
            rtl,
            beside,
            in_item: self.in_item,
            item: self.in_which,
            line_height: self.line_height,
            ..Block::new(kind, spans)
        };
        self.emit(block, false);
        // `text<br><br>` ends with an empty line.
        if !pre && breaks >= 2 {
            self.add_space();
        }
    }

    /// Add a block to the frame being read, under the blank lines that were waiting. Tables are
    /// `forced`: they hold blocks that were counted already, and must not be lost at the cap.
    fn emit(&mut self, mut block: Block, forced: bool) {
        if self.count >= MAX_BLOCKS && !forced {
            self.stop();
            return;
        }
        self.count = self.count.saturating_add(1);
        let frame = self.frame();
        frame.after_box = None;
        block.space = if frame.blocks.is_empty() { 0 } else { frame.space.min(MAX_SPACE) };
        block.gap = if frame.blocks.is_empty() { 0 } else { frame.gap };
        frame.space = 0;
        frame.gap = 0;
        frame.spacer = 0;
        frame.blocks.push(block);
        let inset = self.inset_now();
        if let Some(block) = self.frame().blocks.last_mut() {
            block.inset = [block.inset[0].saturating_add(inset[0]), block.inset[1].saturating_add(inset[1])];
        }
        self.note_looks();
    }

    /// The looks of the block just made, for each token that put it ([`Seen::looks`]): the
    /// spans read for it, or, for a block of its own (a picture, a rule), the token being read.
    /// (A table's blocks were noted when they were made.)
    fn note_looks(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        self.noted = None;
        let Some(at) = self.seen.as_ref().map(|seen| seen.shown.len()).filter(|_| self.looks) else { return };
        let Some(block) = self.frames.last().unwrap_or(&self.root).blocks.last() else { return };
        if matches!(block.kind, BlockKind::Table(_)) {
            return;
        }
        let key = block_key(block);
        let looks: Vec<(usize, LookKey, LookKey)> = if pending.is_empty() {
            let mut spans = Vec::new();
            for span in &block.spans {
                key_span(&mut spans, span);
            }
            vec![(at, spans.into(), key)]
        } else {
            pending.into_iter().map(|(at, span)| (at, span, Rc::clone(&key))).collect()
        };
        if let Some(seen) = self.seen.as_mut() {
            for look in looks {
                if seen.looks.last() != Some(&look) {
                    seen.looks.push(look);
                }
            }
        }
    }

    /// Add the blocks of a table that only wrapped them to the frame being read.
    ///
    /// The room a cell had inside (`padding`) is kept as far as a flow of blocks can: above the
    /// first block, below the last, and to the left and right of all of them.
    fn splice(&mut self, blocks: Vec<Block>, padding: Option<Insets>, room_below: u8) {
        let quote = self.quote_depth();
        let mut pad = padding.unwrap_or_default();
        pad.bottom = pad.bottom.saturating_add(room_below).min(MAX_BOX_PX);
        let inset = self.inset_now();
        if blocks.is_empty() {
            self.add_gap(pad.top.saturating_add(pad.bottom));
            return;
        }
        let frame = self.frame();
        for (i, mut block) in blocks.into_iter().enumerate() {
            if i == 0 {
                block.space = if frame.blocks.is_empty() { 0 } else { block.space.max(frame.space).min(MAX_SPACE) };
                block.gap = if frame.blocks.is_empty() { 0 } else { block.gap.max(frame.gap).max(pad.top) };
                frame.space = 0;
                frame.gap = 0;
                frame.spacer = 0;
            }
            block.quote = block.quote.saturating_add(quote);
            block.inset =
                [block.inset[0].saturating_add(inset[0]).saturating_add(pad.left), block.inset[1].saturating_add(inset[1]).saturating_add(pad.right)];
            frame.blocks.push(block);
        }
        self.want_gap(pad.bottom);
        // (Spacer room is still spacer room a table further out: kept if no block follows.)
        if self.hidden == 0 {
            self.frame().spacer = room_below;
        }
    }

    /// The room blocks made now stand in from the sides, from the elements that are open.
    fn inset_now(&self) -> [u8; 2] {
        [u8::try_from(self.inset[0]).unwrap_or(u8::MAX), u8::try_from(self.inset[1]).unwrap_or(u8::MAX)]
    }

    fn quote_depth(&self) -> u8 {
        u8::try_from(self.quote).unwrap_or(u8::MAX)
    }

    fn rule(&mut self, line: Line) {
        if self.hidden > 0 {
            return;
        }
        self.flush();
        self.settle();
        let leads = match self.pending_item() {
            Some(BlockKind::ListItem { marker, depth }) => Some((marker.clone(), *depth)),
            _ => None,
        };
        let block = Block {
            quote: self.quote_depth(),
            in_item: self.inside_item(),
            line,
            item: self.which_item(),
            leads,
            ..Block::new(BlockKind::Rule, Vec::new())
        };
        self.emit(block, false);
        self.put = self.put.saturating_add(1);
    }

    /// The picture behind an element (#601), when it may have one: what its style says, else its
    /// `background` attribute where `attribute` (a table, a cell, the body), as written for one
    /// written into the message (`data:`), else a `cid:` address (one attached to the message).
    /// An address on the web is none: such a picture is never used, so never asked for. None for
    /// an element that is hidden or inside one that is (what is not shown is never asked for),
    /// and none for one that says it is 2 pixels or less across or high: a tracking pixel, as
    /// such an `<img>` is. Nothing is decoded here ([`Builder::bg_picture`]).
    fn bg_source(&self, tag: &Tag<'_>, css: &Css, attribute: bool) -> Option<String> {
        if self.hidden > 0 || css.hidden || tag.has("hidden") {
            return None;
        }
        // (Any size it is given, by an attribute or a style, as for an `<img>`: a style of 1 px
        // beside an attribute of 100 still says it is a pixel.)
        let px = |name: &str| tag.attr(name).and_then(|v| style::attr_px(&v));
        let tiny = |v: Option<f32>| v.is_some_and(|v| v <= 2.0);
        if tiny(px("width")) || tiny(px("height")) || tiny(css.width) || tiny(css.height) {
            return None;
        }
        let raw = match &css.bg.image {
            Some(image) => image.clone(),
            None if attribute => tag.attr("background"),
            None => None,
        }?;
        if data::is_data(&raw) { Some(raw) } else { bg_url(raw) }
    }

    /// The picture behind a box that is shown, from what [`Builder::bg_source`] gave: one attached
    /// to the message kept by its address; one written into it decoded within the caps the
    /// message's pictures share, and no picture when it can't be. For a table or a cell use
    /// [`Builder::bg_pending`] and [`Builder::bg_decoded`] instead, which decode only for a box
    /// that is kept.
    fn bg_picture(&mut self, source: Option<String>, css: &Css) -> Option<Box<BgPicture>> {
        let pending = Self::bg_pending(source, css);
        self.bg_decoded(pending)
    }

    /// The picture behind a box as far as it is known before it is known that the box stays: a
    /// picture written into the message is not yet decoded (`data` is `None` and `src` is all of
    /// it), as that takes from the budget every picture of the message shares.
    fn bg_pending(source: Option<String>, css: &Css) -> Option<Box<BgPicture>> {
        let bg = &css.bg;
        Some(Box::new(BgPicture {
            src: source?,
            data: None,
            repeat: bg.repeat.unwrap_or_default(),
            position: bg.position.unwrap_or_default(),
            size: bg.size.unwrap_or_default(),
        }))
    }

    /// What [`Builder::bg_pending`] made, for a box that is kept: a picture written into the
    /// message is decoded now, and is no picture when it can't be.
    fn bg_decoded(&mut self, pending: Option<Box<BgPicture>>) -> Option<Box<BgPicture>> {
        let mut picture = pending?;
        if data::is_data(&picture.src) && picture.data.is_none() {
            if self.count_only {
                // (Counted only: kept when taken, whether its bytes are a picture or not.)
                let (src, taken) = data::counted(&picture.src, &mut self.budget);
                picture.src = src;
                return taken.then_some(picture);
            }
            let (src, data) = data::picture(&picture.src, self.decode, &mut self.budget);
            picture.src = src;
            // A drawing (#565) is shown as a picture of an `<img>` only, not behind a box (#601).
            picture.data = Some(data.filter(|p| !data::looks_like_svg(&p.0))?);
        }
        Some(picture)
    }

    fn image(&mut self, tag: &Tag<'_>) {
        let in_place = self.in_place.take();
        if self.hidden > 0 {
            return;
        }
        let css = css_of(tag);
        if let Some(text) = in_place {
            // Read as text where it stands, whatever its size ([`parse_text_in_place`]), unless it
            // hides itself; text too small to read leaves it out, as it leaves out any text.
            if !hides(tag, &css) {
                self.marking = true;
                self.text(&text);
                self.marking = false;
            }
            return;
        }
        if left_out(tag, &css) {
            if let Some(seen) = self.seen.as_mut()
                && !hides(tag, &css)
                && let Some(src) = tag.attr("src").filter(|src| crate::is_cid(src)).and_then(|src| picture_url(Some(src)))
            {
                seen.spacers.push(src);
            }
            if !hides(tag, &css) {
                self.note_img(true);
            }
            return;
        }
        self.took = self.took.saturating_add(1);
        let px = |name: &str| tag.attr(name).and_then(|v| style::attr_px(&v));
        let (width, height) = (px("width"), px("height"));
        let alt = tag.attr("alt").unwrap_or_default();
        let alt: String = alt.split_whitespace().collect::<Vec<_>>().join(" ").chars().filter(|c| !c.is_control()).collect();
        let raw = tag.attr("src");
        let mut taken = true;
        let picture = match raw.as_deref().filter(|src| data::is_data(src)) {
            Some(written) if self.count_only => {
                let (src, counted) = data::counted(written, &mut self.budget);
                taken = counted;
                Some((src, None))
            }
            Some(written) => {
                let (src, took, data) = data::picture_taken(written, self.decode, &mut self.budget);
                taken = took;
                Some((src, data))
            }
            None => picture_url(raw).map(|src| (src, None)),
        };
        match picture {
            Some((src, _)) if self.stand_in && is_cid(&src) => {
                // (Text too small to read leaves the mark out, as it leaves the composer's out.)
                self.note_img(false);
                if !self.style().tiny {
                    self.push(STAND_IN);
                }
            }
            Some((src, data)) => {
                // Text in the line before it, or a picture with nothing but spaces since: the
                // picture stands in that line.
                let beside = !self.line_is_blank() || self.after_picture;
                self.flush();
                self.settle();
                let style = self.style().clone();
                let spans = if alt.is_empty() { Vec::new() } else { vec![style.span_within(alt, &mut self.copies)] };
                // The size the attributes give; where they give none, the one the style gives in
                // pixels (`width:100%` and `height:auto` say nothing here: the picture's own shape does).
                let size = |v: Option<f32>| v.map(|v| v.round().clamp(1.0, MAX_IMAGE_PX) as u16);
                let (width, height) = (size(width.or(css.width)), size(height.or(css.height)));
                let cost = style.link.as_deref().map_or(0, str::len);
                let link = if cost <= self.copies {
                    self.copies -= cost;
                    style.link.clone()
                } else {
                    None
                };
                let drew = self.seen.is_some().then(|| Drew { taken, picture: data.clone() });
                let kind = BlockKind::Image { src, width, height, link, data };
                let count = self.frame().blocks.len();
                // A picture where the message says its text reads from the right stands where
                // that text does, so that it and the text beside it keep to one line.
                let loose = self.loose_style();
                let align = if css.centred() { Align::Center } else { bidi::placed(loose.align, loose.align_from, loose.dir == Dir::Rtl) };
                let block = Block {
                    quote: self.quote_depth(),
                    align,
                    rtl: loose.dir == Dir::Rtl,
                    beside,
                    in_item: self.inside_item(),
                    image_padding: css.padding_insets().filter(|padding| padding.any()),
                    ..Block::new(kind, spans)
                };
                self.emit(block, false);
                // (Only when it was added: past the cap there is no line to go on, and no picture.)
                self.after_picture = self.frame().blocks.len() > count;
                if self.after_picture {
                    self.note_img(false);
                    self.drew = drew;
                    self.put = self.put.saturating_add(1);
                    let link = self.frame().blocks.last().and_then(|b| match &b.kind {
                        BlockKind::Image { link, .. } => link.clone(),
                        _ => None,
                    });
                    if let (Some(seen), Some(link)) = (self.seen.as_mut(), link) {
                        put_link(seen, &link);
                    }
                }
            }
            // No picture to load: its description is all there is, where text can be read.
            None if self.style().tiny => {}
            None => {
                for c in alt.chars() {
                    if c == ' ' { self.space() } else { self.push(c) }
                }
            }
        }
    }

    /// The `<img>` being read is one a picture of the composer's text may stand for
    /// ([`Seen::imgs`]): drawn, or left out for its size alone (`small`). Noted only in the
    /// composer's read of such a text ([`Record::Composer`]).
    fn note_img(&mut self, small: bool) {
        if !self.stand_in || self.style().tiny {
            return;
        }
        if let Some(seen) = self.seen.as_mut() {
            let at = seen.shown.len();
            seen.imgs.push((at, small));
        }
    }

    // ---- the stack of open elements ----

    /// Open an element; `false` when the stack is full.
    fn push_node(&mut self, name: &'static str, kind: Kind, delta: Delta, hidden: bool) -> bool {
        if self.nodes.len() >= MAX_DEPTH {
            return false;
        }
        let style = delta.apply(self.style(), self.max_font_px());
        if hidden {
            self.hidden = self.hidden.saturating_add(1);
        }
        self.nodes.push(Node { name, kind, delta, style, hidden, at: self.at });
        self.took = self.took.saturating_add(1);
        self.fresh = true;
        true
    }

    /// Work out again the styles of the nodes from `index` up, after the stack changed below them.
    fn restyle(&mut self, index: usize) {
        let max_font_px = self.max_font_px();
        for i in index..self.nodes.len() {
            let parent = match i.checked_sub(1).and_then(|p| self.nodes.get(p)) {
                Some(parent) => parent.style.clone(),
                None => self.base.clone(),
            };
            if let Some(node) = self.nodes.get_mut(i) {
                node.style = node.delta.apply(&parent, max_font_px);
            }
        }
        self.fresh = true;
    }

    /// Keep the composer's original cap when no pictures are being decoded, but for the owner's own
    /// HTML: a draft keeps every size the composer offers (#3532).
    fn max_font_px(&self) -> u8 {
        if self.decode || self.count_only || self.own_link.is_some() { crate::MAX_FONT_PX } else { MAX_PASTE_FONT_PX }
    }

    /// Close the node at `index` and what is open inside it. Formatting elements opened inside
    /// stay open, as in a browser (`<p><b>a</p><p>b</b>` is bold twice), unless `all` is set (the
    /// end of a table cell ends everything in it).
    fn close_at(&mut self, index: usize, all: bool) {
        self.close_at_retaining(index, |kind| !all && matches!(kind, Kind::Format));
    }

    fn close_at_retaining(&mut self, index: usize, retain: impl Fn(&Kind) -> bool) {
        let mut kept = Vec::new();
        while self.nodes.len() > index {
            let Some(node) = self.nodes.pop() else { break };
            let target = self.nodes.len() == index;
            if !target && !node.hidden && retain(&node.kind) {
                kept.push(node);
            } else {
                self.leave(node);
            }
        }
        while let Some(node) = kept.pop() {
            self.nodes.push(node);
        }
        self.restyle(index);
    }

    /// The nearest open node that `wanted` accepts, looking no further out than one `barrier` accepts.
    fn find(&self, wanted: impl Fn(&Node) -> bool, barrier: impl Fn(&Node) -> bool) -> Option<usize> {
        for (i, node) in self.nodes.iter().enumerate().rev() {
            if wanted(node) {
                return Some(i);
            }
            if barrier(node) {
                return None;
            }
        }
        None
    }

    /// Find an open element, settling a cell-less implied table if it is the only
    /// barrier. Leave unmatched lookups and real tables alone.
    fn find_end(&mut self, wanted: impl Fn(&Node) -> bool, barrier: impl Fn(&Kind) -> bool) -> Option<usize> {
        self.find_end_if(wanted, |node| barrier(&node.kind), |_| true)
    }

    /// Apply the extra condition to the nearest match before settling a table.
    fn find_end_if(&mut self, wanted: impl Fn(&Node) -> bool, barrier: impl Fn(&Node) -> bool, accepts: impl Fn(&Node) -> bool) -> Option<usize> {
        let accepted = |builder: &Self, index| builder.nodes.get(index).is_some_and(&accepts);
        if let Some(index) = self.find(&wanted, &barrier) {
            return accepted(self, index).then_some(index);
        }
        let table = self.settle_index()?;
        // A CSS-implied grid still holds its row's styles. Closing it here
        // could reveal content that the row leaves out.
        if matches!(&self.nodes.get(table)?.kind, Kind::Table(grid) if grid.css_implied)
            || self.nodes.iter().skip(table + 1).any(|node| matches!(node.kind, Kind::Row(_)) && !matches!(node.name, "" | "tr"))
        {
            return None;
        }
        // Look at the stack as it will be after settlement, including retained
        // elements above the table. A nearer match or barrier still takes precedence.
        let (index, after) = self
            .nodes
            .iter()
            .enumerate()
            .rev()
            .filter(|&(index, node)| index < table || (index > table && !node.hidden && Self::kept_when_settling(&node.kind)))
            .find(|(_, node)| wanted(node) || barrier(node))?;
        if !wanted(after) || !accepts(after) {
            return None;
        }
        if index > table {
            // The caller can close this element without ending the native row.
            return Some(index);
        }
        self.settle();
        self.find(wanted, barrier).filter(|&index| accepted(self, index))
    }

    /// The nearest open table.
    fn table_index(&self) -> Option<usize> {
        self.nodes.iter().rposition(|n| matches!(n.kind, Kind::Table(_)))
    }

    fn table_at(&mut self, index: usize) -> Option<&mut TableBuild> {
        match self.nodes.get_mut(index).map(|n| &mut n.kind) {
            Some(Kind::Table(table)) => Some(table),
            _ => None,
        }
    }

    fn row_at(&mut self, index: usize) -> Option<&mut RowBuild> {
        match self.nodes.get_mut(index).map(|n| &mut n.kind) {
            Some(Kind::Row(row)) => Some(row),
            _ => None,
        }
    }

    /// The first node above `index` that `wanted` accepts.
    fn above(&self, index: usize, wanted: impl Fn(&Kind) -> bool) -> Option<usize> {
        self.nodes.iter().enumerate().skip(index + 1).find(|(_, n)| wanted(&n.kind)).map(|(i, _)| i)
    }

    /// The depth of the list item being read, inside the frame being read.
    fn item_depth(&self) -> Option<u8> {
        for node in self.nodes.iter().rev() {
            match &node.kind {
                Kind::Item(depth, _) => return Some(*depth),
                Kind::Cell(_) => return None,
                Kind::Block(block) if block.boxed.is_some() => return None,
                Kind::InlineBox(..) => return None,
                _ => {}
            }
        }
        None
    }

    /// Whether a list item is open, however far inside it: in a table or a box of its own too.
    fn inside_item(&self) -> bool {
        self.which_item() != 0
    }

    /// The marker of the innermost list item, while none of its text has been read: with what
    /// stands around the cell or the box being read, when the item was opened outside it.
    fn pending_item(&self) -> Option<&BlockKind> {
        let mut out = 0usize;
        for node in self.nodes.iter().rev() {
            match &node.kind {
                Kind::Item(..) if out > 0 => return self.frames.get(self.frames.len().checked_sub(out)?)?.outer.item.as_ref(),
                Kind::Item(..) => break,
                Kind::Cell(_) | Kind::InlineBox(..) => out = out.saturating_add(1),
                Kind::Block(block) if block.boxed.is_some() => out = out.saturating_add(1),
                _ => {}
            }
        }
        self.item.as_ref()
    }

    /// Which list item is open, the innermost one; 0 for none ([`Block::item`]).
    fn which_item(&self) -> u32 {
        self.nodes.iter().rev().find_map(|n| if let Kind::Item(_, which) = n.kind { Some(which) } else { None }).unwrap_or(0)
    }

    /// Whether something open has a background of its own.
    fn tinted(&self) -> bool {
        self.nodes.iter().any(|n| match &n.kind {
            Kind::Block(block) => block.boxed.as_ref().is_some_and(|b| b.background.is_some() || b.bg_picture.is_some()),
            Kind::Cell(cell) => cell.background.is_some() || cell.bg_picture.is_some(),
            Kind::Row(row) => row.background.is_some(),
            Kind::Table(table) => table.background.is_some() || table.bg_picture.is_some(),
            _ => false,
        })
    }

    /// The nearest background something open has: what a block that names none is painted on.
    fn backdrop(&self) -> Option<Rgb> {
        self.nodes.iter().rev().find_map(|n| match &n.kind {
            Kind::Block(block) => block.boxed.as_ref().and_then(|b| b.background),
            Kind::Cell(cell) => cell.background,
            Kind::Row(row) => row.background,
            Kind::Table(table) => table.background,
            _ => None,
        })
    }

    /// The implied table that the next visible content outside a cell can end.
    fn settle_index(&self) -> Option<usize> {
        if self.implied == 0 || self.hidden > 0 || self.template > 0 {
            return None;
        }
        for (i, node) in self.nodes.iter().enumerate().rev() {
            match &node.kind {
                Kind::Cell(_) => return None,
                Kind::Block(block) if block.boxed.is_some() => return None,
                Kind::Table(table) => return table.implied.then_some(i),
                _ => {}
            }
        }
        None
    }

    fn kept_when_settling(kind: &Kind) -> bool {
        matches!(
            kind,
            Kind::Format | Kind::Inline | Kind::Block(_) | Kind::Quote { .. } | Kind::Pre | Kind::Heading(_) | Kind::List { .. } | Kind::Item(..)
        )
    }

    /// Visible text or a picture outside the cells of an implied table ends it.
    fn settle(&mut self) {
        if let Some(index) = self.settle_index() {
            // Keep the inline and unboxed block elements that enclose the content after the
            // table. Their quote, preformatted mode and inset apply once the table has been emitted.
            let (mut quote, mut pre, mut inset) = (0usize, 0usize, [0u16; 2]);
            for node in self.nodes.iter().skip(index + 1) {
                match &node.kind {
                    Kind::Block(block) => {
                        quote = quote.saturating_add(usize::from(block.quote));
                        inset[0] = inset[0].saturating_add(u16::from(block.inset[0]));
                        inset[1] = inset[1].saturating_add(u16::from(block.inset[1]));
                    }
                    Kind::Quote { .. } => quote = quote.saturating_add(1),
                    Kind::Pre => pre = pre.saturating_add(1),
                    _ => {}
                }
            }
            self.quote = self.quote.saturating_sub(quote);
            self.pre = self.pre.saturating_sub(pre);
            self.inset = std::array::from_fn(|side| self.inset[side].saturating_sub(inset[side]));
            self.close_at_retaining(index, Self::kept_when_settling);
            self.quote = self.quote.saturating_add(quote);
            self.pre = self.pre.saturating_add(pre);
            self.inset = std::array::from_fn(|side| self.inset[side].saturating_add(inset[side]));
        }
    }

    /// Whether an element with this style may be a box on a line (`display: inline-block`, or a
    /// table floated to a side): the message has not had too many, and there is room to nest one. Only a box that was made
    /// counts ([`Builder::made_box`]).
    /// It gives the id of what holds the box.
    fn can_box(&self, tag: &Tag<'_>, css: &Css) -> Option<usize> {
        let parent = self.boxed?;
        let room = self.inline_boxes < MAX_INLINE_BOXES && self.frames.len() < MAX_TABLE_DEPTH && self.hidden == 0;
        // (A list item's marker, a heading and preformatted text are kept as they are.)
        let plain = self.item.is_none() && self.heading.is_none() && self.pre == 0;
        let asks = asks_box(tag, css) || floated(tag, css).is_some();
        (asks && !left_out(tag, css) && room && plain && self.line_is_blank()).then_some(parent)
    }

    /// What holds the element about to open, if a box may stand in it: the nearest element that
    /// holds blocks (a `<p>` that the element ends is not it), with the place its start tag ended.
    /// None where a box would lose what the holder is (a list item, a heading, `<pre>`, a quote, a
    /// list or a table's own rows).
    fn holder(&self, name: &str) -> Option<Holder> {
        let ends_paragraph = block_name(name).is_some() || name == "table";
        let mut skipped = false;
        for node in self.nodes.iter().rev() {
            match &node.kind {
                Kind::Format | Kind::Inline | Kind::Marker => {}
                Kind::Block(_) if node.name == "p" && ends_paragraph && !skipped => skipped = true,
                Kind::Block(_) | Kind::Cell(_) | Kind::InlineBox(..) => {
                    return Some(Holder { id: node.at.0, at: node.at, name: node.name });
                }
                _ => return None,
            }
        }
        Some(Holder { id: 0, at: (0, 0), name: "" })
    }

    fn made_box(&mut self) {
        self.inline_boxes = self.inline_boxes.saturating_add(1);
    }

    /// Whether what is written in this line so far is nothing (white space): a box may stand here
    /// as one of its own. In the middle of a sentence it stays in the sentence.
    fn line_is_blank(&self) -> bool {
        self.spans.is_empty() || !self.inked
    }

    /// Start collecting blocks apart, for a cell or a block with a background.
    fn enter_frame(&mut self) {
        self.flush();
        let outer = Context {
            quote: std::mem::take(&mut self.quote),
            lists: std::mem::take(&mut self.lists),
            pre: std::mem::take(&mut self.pre),
            heading: self.heading.take(),
            item: self.item.take(),
            mso_item: std::mem::take(&mut self.mso_item),
            inset: std::mem::take(&mut self.inset),
        };
        self.frames.push(Frame { blocks: Vec::new(), space: 0, gap: 0, spacer: 0, after_box: None, box_space: false, outer });
    }

    /// The blocks collected since [`Builder::enter_frame`].
    fn exit_frame(&mut self) -> Vec<Block> {
        self.exit_frame_spaced().0
    }

    /// The blocks collected since [`Builder::enter_frame`], and the room of spacer rows after them.
    fn exit_frame_spaced(&mut self) -> (Vec<Block>, u8) {
        self.flush();
        let Some(frame) = self.frames.pop() else { return (Vec::new(), 0) };
        self.quote = frame.outer.quote;
        self.lists = frame.outer.lists;
        self.pre = frame.outer.pre;
        self.heading = frame.outer.heading;
        self.item = frame.outer.item;
        self.mso_item = frame.outer.mso_item;
        self.inset = frame.outer.inset;
        (frame.blocks, frame.spacer)
    }

    fn leave(&mut self, node: Node) {
        if node.hidden {
            self.hidden = self.hidden.saturating_sub(1);
        }
        match node.kind {
            Kind::Format | Kind::Inline => {}
            Kind::Marker => {
                self.capture = self.capture.saturating_sub(1);
                if self.capture == 0 {
                    let at = self.marker_at.take();
                    self.marker_due = None;
                    if self.mso_item
                        && let Some(BlockKind::ListItem { marker, .. }) = &mut self.item
                    {
                        *marker = written_marker(&self.marker);
                        let shown = match marker {
                            Marker::Number(n) => format!("{n}."),
                            Marker::Label(label) => label.clone(),
                            Marker::Bullet | Marker::None => "\u{2022}".to_string(),
                        };
                        self.marker_due = at.map(|at| (at, format!("{shown}\u{a0}")));
                    }
                    self.marker.clear();
                }
            }
            Kind::Block(block) => {
                self.flush();
                if block.mso {
                    self.item = None;
                    self.marker_due = None;
                    self.mso_item = false;
                }
                if let Some(boxed) = block.boxed {
                    let blocks = self.exit_frame();
                    self.end_box(boxed, blocks);
                }
                if block.quote {
                    self.quote = self.quote.saturating_sub(1);
                }
                if block.rule {
                    self.rule(block.rule_line);
                }
                self.inset = [self.inset[0].saturating_sub(u16::from(block.inset[0])), self.inset[1].saturating_sub(u16::from(block.inset[1]))];
                self.want_gap(block.gap);
                if block.margin {
                    self.want_space(1);
                }
            }
            Kind::InlineBox(boxed, _) => {
                let blocks = self.exit_frame();
                self.end_box(*boxed, blocks);
            }
            Kind::List { margin, .. } => {
                self.flush();
                self.lists = self.lists.saturating_sub(1);
                if self.lists == 0 && margin {
                    self.want_space(1);
                }
            }
            Kind::Item(..) => {
                self.flush();
                self.item = None;
                self.marker_due = None;
            }
            Kind::Quote { margin } => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
                if margin {
                    self.want_space(1);
                }
            }
            Kind::Pre => {
                self.flush();
                self.pre = self.pre.saturating_sub(1);
                self.want_space(1);
            }
            Kind::Heading(_) => {
                self.flush();
                self.heading = self.nodes.iter().rev().find_map(|n| match n.kind {
                    Kind::Heading(level) => Some(level),
                    _ => None,
                });
                self.want_space(1);
            }
            Kind::Table(table) => {
                self.flush();
                let below = table.gap_below;
                if table.implied {
                    self.implied = self.implied.saturating_sub(1);
                    let frame = self.frame();
                    let after = (frame.space, frame.gap, frame.spacer);
                    (frame.space, frame.gap, frame.spacer) = table.before;
                    self.end_table(*table);
                    let frame = self.frame();
                    frame.space = frame.space.max(after.0);
                    frame.gap = frame.gap.max(after.1);
                    frame.spacer = frame.spacer.max(after.2);
                } else {
                    self.end_table(*table);
                }
                self.want_gap(below);
            }
            Kind::Row(row) => {
                self.flush();
                self.end_row(row);
            }
            Kind::CssTableOverflow => self.flush(),
            Kind::Cell(mut cell) => {
                let (blocks, spacer) = self.exit_frame_spaced();
                // (Spacer rows at the foot of a cell keep their room below what it holds; a cell of
                // nothing but them is a spacer of that room.)
                if spacer > 0 && blocks.is_empty() {
                    let mut padding = cell.padding.unwrap_or_default();
                    padding.bottom = padding.bottom.saturating_add(spacer).min(MAX_BOX_PX);
                    cell.padding = Some(padding);
                    cell.padded = true;
                } else {
                    let said = cell.padding.map_or(0, |p| p.bottom);
                    cell.room_below = spacer.min(MAX_BOX_PX.saturating_sub(said));
                }
                self.end_cell(cell, blocks);
            }
        }
    }

    // ---- tables ----

    /// A block with a background or a frame of its own: one cell as wide as there is room.
    fn end_box(&mut self, boxed: BoxBuild, blocks: Vec<Block>) {
        let (blocks, padding) = match boxed.bar {
            Some(height) if blank(&blocks) => (Vec::new(), bar(boxed.padding, height)),
            _ if blocks.is_empty() => return,
            _ => (blocks, boxed.padding),
        };
        let cell = Cell { blocks, background: boxed.background, padding, radius: boxed.radius, bg_picture: boxed.bg_picture, ..Cell::default() };
        let table = Table {
            rows: vec![Row { cells: vec![cell] }],
            columns: 1,
            layout: true,
            outline: boxed.outline,
            width: boxed.width,
            lines: boxed.lines,
            radius: boxed.radius,
            box_margin: if boxed.inline { boxed.margin } else { [0, 0] },
            ..Table::default()
        };
        // A box on a line stands where the text-align of what holds it puts the line. A
        // `display: table` box is a block, as a browser lays one out: at the left, or in the middle
        // by its own automatic margins (`margin: 0 auto`); only what it holds follows the text-align.
        let align = if boxed.inline && !boxed.table && boxed.align == Align::Left { self.style().align } else { boxed.align };
        let table = Table { inline: boxed.inline, ..table };
        // A box that follows another with nothing between them stands in its line.
        let beside = boxed.inline && self.frame().after_box == Some(boxed.parent);
        let spaced = beside && std::mem::take(&mut self.frame().box_space);
        let table = Table { spaced, ..table };
        // (The margins of a box on a line are the table's own: the line is placed as a whole.)
        let inset = if boxed.inline { [0, 0] } else { boxed.margin };
        let block =
            Block { quote: self.quote_depth(), align, beside, in_item: self.inside_item(), inset, ..Block::new(BlockKind::Table(table), Vec::new()) };
        self.emit(block, true);
        let frame = self.frame();
        frame.after_box = boxed.inline.then_some(boxed.parent);
        frame.box_space = false;
    }

    fn end_cell(&mut self, cell: CellBuild, blocks: Vec<Block>) {
        if cell.gone {
            return;
        }
        let faint = cell.faint;
        // (What of it isn't shown, in a grid kept for the composer, gives the pane's read instead.)
        let grid = self.nodes.iter().rev().find_map(|n| match &n.kind {
            Kind::Table(table) => Some(table.compose_grid),
            _ => None,
        }) == Some(true);
        // (A cell hidden in its place, or one of text too small, holds a token not shown: its own
        // tag or its text.)
        let unshown = grid && self.unshown != cell.unshown_at;
        let (blocks, padding) = match cell.bar {
            Some(height) if blank(&blocks) => (Vec::new(), bar(cell.padding, height)),
            _ => (blocks, cell.padding),
        };
        let spacer = cell.padded && blocks.is_empty();
        let cell = Cell {
            blocks,
            header: cell.header,
            colspan: cell.colspan,
            rowspan: cell.rowspan,
            background: cell.background,
            width: cell.width,
            border: cell.border,
            lines: cell.lines,
            padding,
            radius: cell.radius,
            valign: cell.valign,
            bg_picture: cell.bg_picture,
            held: cell.held,
            spacer,
            room_below: cell.room_below,
        };
        // Its row is the nearest one, this side of the table.
        for node in self.nodes.iter_mut().rev() {
            match &mut node.kind {
                Kind::Row(row) => {
                    if unshown
                        && !row.gone
                        && let Some(seen) = self.seen.as_mut()
                    {
                        seen.unshown_cell = true;
                    }
                    let mut cell = cell;
                    // A cell of colour that holds nothing but text too small to keep, and is given
                    // no room, is a divider: a pixel, as a browser draws it. (Nothing at all in it,
                    // or text of no size, is nothing.)
                    if faint
                        && cell.blocks.is_empty()
                        && cell.background.or(row.background).is_some()
                        && let Some(pad) = cell.padding.as_mut()
                        && pad.top == 0
                        && pad.bottom == 0
                    {
                        pad.top = 1;
                    }
                    row.cells.push(cell);
                    return;
                }
                Kind::Table(_) => break,
                _ => {}
            }
        }
        self.splice(cell.blocks, cell.padding, cell.room_below);
    }

    fn end_row(&mut self, row: RowBuild) {
        // (A row that is not there shows nothing, not even its place in a grid kept for the
        // composer; one hidden in its place keeps it, its cells held.)
        if row.gone {
            return;
        }
        let mut cells = row.cells;
        for cell in cells.iter_mut().filter(|c| !c.held) {
            cell.background = cell.background.or(row.background);
        }
        let table = self.nodes.iter_mut().rev().find_map(|n| match &mut n.kind {
            Kind::Table(table) => Some(table),
            _ => None,
        });
        if let Some(table) = table {
            // (A grid row of no cells is one only under a cell that spans into it.)
            if cells.is_empty() && table.compose_grid && self.seen.as_ref().is_some_and(|seen| !seen.unshown_cell) {
                let at = table.rows.len();
                let spanned = table
                    .rows
                    .iter()
                    .enumerate()
                    .any(|(i, row)| row.cells.iter().any(|c| c.rowspan == 0 || i.saturating_add(usize::from(c.rowspan)) > at));
                if !spanned && let Some(seen) = self.seen.as_mut() {
                    seen.unshown_cell = true;
                }
            }
            if !cells.is_empty() || table.compose_grid {
                table.rows.push(Row { cells });
            }
            return;
        }
        for cell in cells {
            self.splice(cell.blocks, cell.padding, cell.room_below);
        }
    }

    /// Turn what was read of a table into a block: a data table, a layout table, or, for a table
    /// that only wrapped a column of things, those things.
    fn end_table(&mut self, mut table: TableBuild) {
        if table.flat {
            return;
        }
        table.finish_row_group();
        let mut rows = std::mem::take(&mut table.rows);
        // A cell's picture written into the message is decoded now that its table is made, and not
        // before: a cell that was not kept (past the caps, or in a table that is flat) takes
        // nothing from the budget. One that can't be decoded is no picture, so a cell without
        // anything else is still one that only makes room.
        for cell in rows.iter_mut().flat_map(|r| &mut r.cells) {
            cell.bg_picture = self.bg_decoded(cell.bg_picture.take());
        }
        // (A cell hidden in its place holds its column.)
        // (A cell its own style gives padding, holding nothing, keeps its room: a spacer row or column.)
        let blank = |cell: &Cell| cell.blocks.is_empty() && cell.background.is_none() && cell.bg_picture.is_none() && !cell.border.any();
        let empty = |cell: &Cell| blank(cell) && !cell.held && !cell.spacer;
        // Rows and columns that only make room make none here. (A row of cells hidden in their
        // places keeps its place, under a row span too; a table of nothing else shows nothing.)
        // (A grid kept for the composer too: one that shows nothing is no grid to write in, its
        // spacers included.)
        if rows.iter().flat_map(|r| &r.cells).all(|c| c.held || if table.compose_grid { blank(c) } else { empty(c) }) {
            return;
        }
        if !table.compose_grid {
            rows.retain(|r| !r.cells.iter().all(empty));
        }
        let nested = rows.iter().flat_map(|r| &r.cells).any(|c| c.blocks.iter().any(|b| matches!(b.kind, BlockKind::Table(_))));
        let layout = if table.compose_grid {
            false
        } else if table.presentation {
            true
        } else if table.header || table.border {
            false
        } else {
            nested || !looks_like_data(&rows)
        };
        if layout {
            // A column that only makes room in every row makes none: an empty cell loses the
            // columns of its span that nothing else fills, and goes with the last of them. (A cell
            // that spans columns fills them all, so the empty cells beside it keep their place.)
            if let Some(places) = places(&rows) {
                let mut used = [false; MAX_TABLE_COLUMNS];
                for (row, places) in rows.iter().zip(&places) {
                    for (cell, &(col, cols)) in row.cells.iter().zip(places) {
                        if !empty(cell) {
                            used.iter_mut().skip(col).take(cols).for_each(|slot| *slot = true);
                        }
                    }
                }
                for (row, places) in rows.iter_mut().zip(&places) {
                    let mut place = places.iter();
                    row.cells.retain_mut(|cell| {
                        let Some(&(col, cols)) = place.next() else { return true };
                        let kept = used.iter().skip(col).take(cols).filter(|u| **u).count();
                        if kept < cols {
                            cell.colspan = u16::try_from(kept).unwrap_or(1);
                        }
                        kept > 0
                    });
                }
            } else {
                for row in &mut rows {
                    row.cells.retain(|c| !empty(c));
                }
            }
            rows.retain(|r| !r.cells.is_empty());
        }
        if rows.is_empty() {
            return;
        }
        // The table's own picture, now that there is a table to put it behind.
        table.bg_picture = self.bg_decoded(table.bg_picture.take());
        let columns = if table.compose_grid {
            grid_width(&rows)
        } else {
            rows.iter().map(|r| r.cells.iter().map(|c| usize::from(c.colspan)).sum::<usize>()).max().unwrap_or(1).clamp(1, MAX_TABLE_COLUMNS)
        };
        // A table that only wraps a column of things is those things. Unless the things are
        // pictures and nothing else, a row each: those are slices of one picture, and stay the
        // rows of a table, for whoever draws them to set them edge to edge.
        let framed = table.lines.iter().any(Line::is_set);
        let plain = table.background.is_none()
            && table.bg_picture.is_none()
            && !table.outline
            && !framed
            && !table.border
            && table.margin == [0, 0]
            && !table.inline
            // (A table that asks for a width, in pixels or a share of the line short of all of it,
            // keeps it: a picture centred in the left 30% of a column stays there.)
            && !matches!(table.width, Some(Length::Px(_)))
            && !matches!(table.width, Some(Length::Percent(p)) if p < 100);
        let picture = |cell: &Cell| !cell.blocks.is_empty() && cell.blocks.iter().all(|b| matches!(b.kind, BlockKind::Image { .. }));
        let slices = rows.len() >= 2 && rows.iter().all(|r| r.cells.iter().all(picture));
        let bare = |c: &Cell| c.background.is_none() && c.bg_picture.is_none() && !c.border.any();
        // A table its text stands apart from ([`TableBuild::outer_align`]) stays one when it is
        // narrower than the line or holds tables floated to a side: it is stood where that
        // alignment says, a share of the line wide or as wide as the floats together, with its
        // text at the left, as in a browser.
        let floated = |b: &Block| matches!(&b.kind, BlockKind::Table(t) if t.float);
        let shrink_wrapped = table.width.is_none() && table.align != Align::Left && nested;
        let stands = shrink_wrapped
            || table.outer_align.is_some()
                && (matches!(table.width, Some(Length::Percent(p)) if p < 100)
                    || rows.iter().flat_map(|r| &r.cells).flat_map(|c| &c.blocks).any(floated));
        if layout && plain && !slices && !stands && rows.iter().all(|r| r.cells.len() == 1 && r.cells.iter().all(bare)) {
            let outer = table.outer_align.filter(|_| table.width.is_none());
            for (i, row) in rows.into_iter().enumerate() {
                for mut cell in row.cells {
                    if i > 0
                        && let Some(first) = cell.blocks.first_mut()
                    {
                        first.space = first.space.max(1);
                    }
                    if let Some(align) = outer {
                        cell.blocks.iter_mut().filter(|b| b.align == Align::Left).for_each(|b| b.align = align);
                    }
                    self.splice(cell.blocks, cell.padding, cell.room_below);
                }
            }
            return;
        }
        let mut kind = BlockKind::Table(Table {
            rows,
            compose_grid: table.compose_grid,
            columns: u16::try_from(columns).unwrap_or(u16::MAX),
            layout,
            border: table.border,
            outline: table.outline,
            width: table.width,
            background: table.background,
            lines: table.lines,
            radius: table.radius,
            spacing: table.spacing,
            inline: table.inline,
            bg_picture: table.bg_picture,
            float: table.float,
            // (The margins of a box on a line are the table's own: the line is placed as a whole.)
            box_margin: if table.inline { table.margin } else { [0, 0] },
            ..Table::default()
        });
        // A box that follows another with nothing between them stands in its line, as for a
        // block that is a box ([`Builder::end_box`]); white space parts boxes, never floats.
        let beside = table.inline && self.frame().after_box == Some(table.parent);
        let spaced = beside && std::mem::take(&mut self.frame().box_space) && !table.float;
        if let BlockKind::Table(t) = &mut kind {
            t.spaced = spaced;
        }
        let inset = if table.inline { [0, 0] } else { table.margin };
        let block =
            Block { quote: self.quote_depth(), align: table.align, beside, in_item: self.inside_item(), inset, ..Block::new(kind, Vec::new()) };
        self.emit(block, true);
        let frame = self.frame();
        frame.after_box = table.inline.then_some(table.parent);
        frame.box_space = false;
    }

    /// Open a table that a stray `<tr>` or `<td>` implies; its index, or `None` when the stack is full.
    fn imply_table(&mut self, css_implied: bool) -> Option<usize> {
        self.flush();
        let build = TableBuild {
            before: (0, 0, 0),
            rows: Vec::new(),
            compose_grid: false,
            row_group_start: 0,
            width: None,
            background: None,
            align: Align::Left,
            border: false,
            outline: false,
            lines: [Line::default(); 4],
            radius: 0,
            margin: [0, 0],
            gap_below: 0,
            presentation: false,
            header: false,
            implied: true,
            css_implied,
            flat: self.frames.len() >= MAX_TABLE_DEPTH,
            full: false,
            last_row: false,
            spacing: None,
            cell_padding: None,
            section_gone: false,
            inline: false,
            bg_picture: None,
            float: false,
            parent: 0,
            outer_align: None,
        };
        if !self.push_node("table", Kind::Table(Box::new(build)), Delta::default(), false) {
            return None;
        }
        let frame = self.frame();
        let before = (std::mem::take(&mut frame.space), std::mem::take(&mut frame.gap), std::mem::take(&mut frame.spacer));
        if let Some(Kind::Table(table)) = self.nodes.last_mut().map(|n| &mut n.kind) {
            table.before = before;
        }
        self.implied = self.implied.saturating_add(1);
        Some(self.nodes.len().saturating_sub(1))
    }

    fn open_table(&mut self, tag: &Tag<'_>) {
        self.close_paragraph();
        self.flush();
        let css = css_of(tag);
        let border = tag.attr("border").is_some_and(|b| style::attr_px(&b).map_or(b.trim().is_empty(), |px| px > 0.0));
        let role = tag.attr("role").map(|r| r.trim().to_ascii_lowercase());
        let parent = self.can_box(tag, &css);
        let inline = parent.is_some();
        let float = if inline { floated(tag, &css) } else { None };
        let source = if self.frames.len() < MAX_TABLE_DEPTH { self.bg_source(tag, &css, true) } else { None };
        // (Decoded when the table is made, if it stays: [`Builder::end_table`].)
        let bg_picture = Self::bg_pending(source, &css);
        // (A table after a stray cell ends the table that cell started, as text there does.)
        self.settle();
        let build = TableBuild {
            before: (0, 0, 0),
            rows: Vec::new(),
            row_group_start: 0,
            compose_grid: match self.compose_tables {
                ComposeTables::Off => false,
                ComposeTables::All => true,
                ComposeTables::Marked => tag.attr("data-mailcraft-grid").as_deref() == Some("1"),
            },
            width: sized(&css, tag.attr("width").and_then(|w| style::attr_length(&w))),
            background: css.background.or_else(|| tag.attr("bgcolor").and_then(|c| style::attr_color(&c))).filter(|bg| Some(*bg) != self.backdrop()),
            align: float
                .or_else(|| tag.attr("align").and_then(|a| style::attr_align(&a)))
                .or(css.centred().then_some(Align::Center))
                .unwrap_or(self.style().align),
            border,
            outline: css.framed(),
            lines: css.lines,
            radius: css.radius,
            margin: [css.margin_insets().left, css.margin_insets().right],
            gap_below: css.margin_insets().bottom,
            presentation: matches!(role.as_deref(), Some("presentation" | "none")),
            header: false,
            implied: false,
            css_implied: false,
            flat: self.frames.len() >= MAX_TABLE_DEPTH,
            full: false,
            last_row: false,
            spacing: css.spacing.or_else(|| tag.attr("cellspacing").and_then(|v| style::spacing(&v))),
            section_gone: false,
            cell_padding: tag.attr("cellpadding").and_then(|v| style::attr_px(&v)).map(|px| px.round().min(f32::from(MAX_BOX_PX)) as u8),
            inline,
            bg_picture,
            float: float.is_some(),
            parent: parent.unwrap_or(0),
            outer_align: (self.style().align_attr && self.style().align != Align::Left).then_some(self.style().align),
        };
        let hidden = css.hidden || tag.has("hidden");
        self.want_gap(css.margin_insets().top);
        if !self.push_node("table", Kind::Table(Box::new(build)), Delta { hooked: hooked(tag), table: true, ..Delta::of(&css) }, hidden) {
            self.overflow = self.overflow.saturating_add(1);
        } else if inline {
            self.made_box();
        }
    }

    /// Start a native or CSS row in the nearest table, making an implied table if needed.
    fn open_row(&mut self, tag: &Tag<'_>, name: &'static str) {
        if self.overflow > 0 {
            self.overflow = self.overflow.saturating_add(1);
            self.flush();
            return;
        }
        let Some(table) = self.table_index().or_else(|| self.imply_table(false)) else {
            self.overflow = self.overflow.saturating_add(1);
            return;
        };
        if self.table_at(table).is_none_or(|t| t.flat || t.full) {
            if self.table_at(table).is_some_and(|t| t.full) {
                self.stop();
            }
            self.flush();
            return;
        }
        if let Some(row) = self.above(table, |k| matches!(k, Kind::Row(_))) {
            self.close_at(row, true);
        }
        self.flush();
        if let Some(t) = self.table_at(table) {
            if t.rows.len() >= MAX_TABLE_ROWS {
                t.full = true;
                self.stop();
                return;
            }
            t.last_row = t.rows.len() + 1 >= MAX_TABLE_ROWS;
        }
        let css = css_of(tag);
        let attr = |attribute| if name == "tr" { tag.attr(attribute) } else { None };
        let mut delta = Delta { hooked: hooked(tag), ..Delta::of(&css) };
        delta.or_attr_align(attr("align").as_deref());
        // (A row of a table section that is not there is gone with it; nothing past its table counts.)
        let section_gone = self.table_at(table).is_some_and(|t| t.section_gone);
        let gone = css.display_none || section_gone;
        let hidden = css.hidden || tag.has("hidden") || section_gone;
        let unseen = self.hidden > 0 || hidden;
        let background =
            css.background.or_else(|| attr("bgcolor").and_then(|c| style::attr_color(&c))).filter(|bg| !unseen && Some(*bg) != self.backdrop());
        let valign = css.valign.or_else(|| attr("valign").and_then(|v| style::valign(&v)));
        let row = RowBuild { cells: Vec::new(), background, valign, full: false, gone };
        if !self.push_node(name, Kind::Row(row), delta, hidden) {
            self.overflow = self.overflow.saturating_add(1);
        }
    }

    /// Start a native or CSS cell, with the same limits on the grid, spans and dimensions.
    fn open_cell(&mut self, tag: &Tag<'_>, name: &'static str, header: bool) {
        if self.overflow > 0 {
            self.overflow = self.overflow.saturating_add(1);
            self.flush();
            return;
        }
        let Some(table) = self.table_index().or_else(|| self.imply_table(false)) else {
            self.overflow = self.overflow.saturating_add(1);
            return;
        };
        if self.table_at(table).is_none_or(|t| t.flat || t.full) {
            if self.table_at(table).is_some_and(|t| t.full) {
                self.stop();
            }
            self.flush();
            return;
        }
        let row = match self.above(table, |k| matches!(k, Kind::Row(_))) {
            Some(row) => row,
            None => {
                // A cell without a row gets one, as in a browser.
                self.flush();
                if let Some(t) = self.table_at(table) {
                    t.last_row = t.rows.len() + 1 >= MAX_TABLE_ROWS;
                }
                if !self.push_node(
                    "",
                    Kind::Row(RowBuild { cells: Vec::new(), background: None, valign: None, full: false, gone: false }),
                    Delta::default(),
                    false,
                ) {
                    self.overflow = self.overflow.saturating_add(1);
                    return;
                }
                self.nodes.len().saturating_sub(1)
            }
        };
        if self.row_at(row).is_none_or(|r| r.full) {
            if self.row_at(row).is_some_and(|r| r.full) {
                self.stop();
            }
            self.flush();
            return;
        }
        if self.cells >= MAX_CELLS {
            self.stop();
            if let Some(t) = self.table_at(table) {
                t.full = true;
            }
            self.flush();
            return;
        }
        if let Some(cell) = self.above(row, |k| matches!(k, Kind::Cell(_))) {
            self.close_at(cell, true);
        }
        self.flush();
        let css = css_of(tag);
        let attr = |attribute: &str| if matches!(name, "td" | "th") { tag.attr(attribute) } else { None };
        let source = self.bg_source(tag, &css, matches!(name, "td" | "th"));
        // (Decoded when its table is made, if it stays: [`Builder::end_table`].)
        let bg_picture = Self::bg_pending(source, &css);
        let grid = self.table_at(table).is_some_and(|t| t.compose_grid);
        let span =
            |name: &str, min: u32, max: u16| attr(name).and_then(|v| v.trim().parse::<u32>().ok()).map_or(1, |n| n.clamp(min, u32::from(max)) as u16);
        let background = css.background.or_else(|| attr("bgcolor").and_then(|c| style::attr_color(&c))).filter(|bg| Some(*bg) != self.backdrop());
        // (A bar takes its row's colour where it has none of its own, as the cell does.)
        let colour = background.or_else(|| self.row_at(row).and_then(|r| r.background));
        // `cellpadding` fills the sides the cell's own style leaves open.
        let cell_padding = self.table_at(table).and_then(|t| t.cell_padding);
        let mut padding = css.padding;
        if let Some(px) = cell_padding {
            padding.iter_mut().for_each(|side| *side = side.or(Some(px)));
        }
        let build = CellBuild {
            header,
            colspan: span("colspan", 1, MAX_TABLE_COLUMNS as u16),
            rowspan: span("rowspan", u32::from(!grid), MAX_ROW_SPAN),
            background,
            width: sized(&css, attr("width").and_then(|w| style::attr_length(&w))),
            border: {
                let [top, right, bottom, left] = css.borders;
                Sides { top, right, bottom, left }
            },
            lines: css.lines,
            padding: padding.iter().any(Option::is_some).then(|| {
                let [top, right, bottom, left] = padding.map(|side| side.unwrap_or(0));
                Insets { top, right, bottom, left }
            }),
            radius: css.radius,
            valign: css.valign.or_else(|| attr("valign").and_then(|v| style::valign(&v))).or_else(|| self.row_at(row).and_then(|r| r.valign)),
            bg_picture,
            bar: colour.and(bar_px(css.height.or_else(|| attr("height").and_then(|h| style::attr_px(&h))))),
            gone: css.display_none,
            held: self.hidden > 0 || css.hidden,
            faint: false,
            unshown_at: self.unshown,
            padded: css.padding.iter().flatten().any(|px| *px > 0),
            room_below: 0,
        };
        // A cell hidden in its place (`visibility: hidden` and the like, its own or round it) keeps
        // its room and shows nothing: no colour, picture, lines or bar.
        let build = if build.held {
            CellBuild { background: None, bg_picture: None, border: Sides::default(), lines: [Line::default(); 4], bar: None, ..build }
        } else {
            build
        };
        let mut delta = Delta { hooked: hooked(tag), ..Delta::of(&css) };
        delta.cell = true;
        delta.bold = delta.bold.or(header.then_some(true));
        delta.or_attr_align(attr("align").as_deref());
        if header && delta.align.is_none() && self.style().align_reset {
            delta.align = Some(Align::Center);
        }
        let hidden = css.hidden || tag.has("hidden");
        if !self.push_node(name, Kind::Cell(build), delta, hidden) {
            self.overflow = self.overflow.saturating_add(1);
            return;
        }
        self.enter_frame();
        self.cells = self.cells.saturating_add(1);
        if let Some(r) = self.row_at(row) {
            r.full = r.cells.len() + 1 >= MAX_TABLE_COLUMNS;
        }
        if let Some(t) = self.table_at(table) {
            t.header |= header;
            t.full |= t.last_row;
        }
    }

    /// `<thead>`, `<caption>` and the like say the table holds data, when they belong to it.
    fn table_part(&mut self, data: bool) {
        self.flush();
        if !data {
            return;
        }
        for node in self.nodes.iter_mut().rev() {
            match &mut node.kind {
                Kind::Cell(_) => return,
                Kind::Table(table) => {
                    table.header = true;
                    return;
                }
                _ => {}
            }
        }
    }

    fn table_row_group(&mut self, data: bool, gone: bool) {
        // (A section tag inside a cell is ignored, as in a browser: it neither starts nor ends one.)
        if let Some(index) = self.table_index()
            && !self.nodes.iter().skip(index.saturating_add(1)).any(|n| matches!(n.kind, Kind::Cell(_)))
            && let Some(table) = self.table_at(index)
        {
            table.section_gone = gone;
        }
        let grid =
            self.overflow == 0 && self.table_index().is_some_and(|index| self.table_at(index).is_some_and(|table| table.compose_grid && !table.full));
        if grid {
            // A group boundary also ends its last row when the row's end tag was omitted.
            self.end_row_tag();
            if let Some(table) = self.table_index().and_then(|index| self.table_at(index)) {
                table.finish_row_group();
            }
        }
        self.table_part(data);
    }

    /// End a cell. One begun as the other kind stays open, as in a browser (`<td>A</th>`).
    fn end_cell_tag(&mut self, name: &str) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let Some(cell) = self.find(|n| matches!(n.kind, Kind::Cell(_)) && n.name == name, |n| matches!(n.kind, Kind::Table(_))) else { return };
        // A cell that takes what is left of a capped row or table stays open.
        let stays = self.nodes.iter().take(cell).rev().find_map(|n| match &n.kind {
            Kind::Row(row) => Some(row.full),
            _ => None,
        }) == Some(true)
            || self.table_index().and_then(|t| self.nodes.get(t)).is_some_and(|n| matches!(&n.kind, Kind::Table(t) if t.full));
        if stays {
            self.flush();
        } else {
            self.close_at(cell, true);
        }
    }

    fn end_row_tag(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let Some(row) = self.find(|n| matches!(n.kind, Kind::Row(_)), |n| matches!(n.kind, Kind::Table(_))) else { return };
        if self.table_index().and_then(|t| self.nodes.get(t)).is_some_and(|n| matches!(&n.kind, Kind::Table(t) if t.full)) {
            self.flush();
        } else {
            self.close_at(row, true);
        }
    }

    fn end_table_tag(&mut self) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        if let Some(table) = self.table_index() {
            self.close_at(table, true);
        }
    }

    // ---- elements ----

    /// Read a CSS table role only where a grid can stand on its own. Store its source name
    /// on the table node itself, so closing a native table or cell also forgets the CSS role.
    fn open_css_table_part(&mut self, tag: &Tag<'_>, name: &'static str) -> bool {
        if tag.raw_attr("style").is_none() && tag.sheet.as_ref().is_none_or(|applied| applied.css.table_display.is_none()) {
            return false;
        }
        let Some(display) = css_of(tag).table_display else { return false };
        let parent = self.nodes.last();
        let in_grid =
            parent.is_some_and(|n| matches!(n.kind, Kind::Table(_) | Kind::Row(_)) || (matches!(n.kind, Kind::Cell(_)) && n.name.is_empty()));
        let block = parent.is_none_or(|n| matches!(n.kind, Kind::Block(_)) && n.name != "p");
        let inline = self
            .nodes
            .iter()
            .rev()
            .take_while(|n| !matches!(n.kind, Kind::Table(_) | Kind::Row(_) | Kind::Cell(_)))
            .any(|n| matches!(n.kind, Kind::Inline | Kind::Format | Kind::Marker | Kind::InlineBox(..)));
        if !(in_grid || block)
            || inline
            || self.item_depth().is_some()
            || self.after_picture
            || !self.line_is_blank()
            || self.overflow > 0
            || self.inline_overflow > 0
            || self.nodes.len().saturating_add(3) > MAX_DEPTH
        {
            return false;
        }
        if !in_grid && self.imply_table(true).is_none() {
            return false;
        }
        match display {
            TableDisplay::Row => self.open_row(tag, name),
            TableDisplay::Cell => self.open_cell(tag, name, false),
        }
        if self.nodes.last().is_none_or(|n| n.at != self.at || n.name != name) {
            // A capped grid can keep taking text without opening another row or cell. Give
            // that source element a bounded node so its end tag cannot close the grid's holder.
            self.push_node(name, Kind::CssTableOverflow, Delta::default(), left_out(tag, &css_of(tag)));
        }
        true
    }

    /// Close a styled row or cell by its source name, or finish the anonymous grid at its holder.
    fn end_css_table_part(&mut self, name: &str) -> bool {
        for (index, node) in self.nodes.iter().enumerate().rev() {
            if node.name == name {
                match node.kind {
                    Kind::Row(_) | Kind::Cell(_) => {
                        let row = matches!(node.kind, Kind::Row(_));
                        // The table builder can retain a capped row or cell for overflow text.
                        // Its source tag still ends here.
                        if let Some(node) = self.nodes.get_mut(index) {
                            node.name = "";
                        }
                        if row {
                            self.end_row_tag();
                        } else {
                            self.end_cell_tag("");
                        }
                    }
                    Kind::CssTableOverflow => self.close_at(index, true),
                    _ => return false,
                }
                return true;
            }
            if let Kind::Table(table) = &node.kind {
                if table.css_implied && index.checked_sub(1).and_then(|i| self.nodes.get(i)).is_some_and(|holder| holder.name == name) {
                    self.close_at(index, true);
                }
                break;
            }
        }
        false
    }

    /// A native end tag belongs to the native table outside an anonymous CSS grid unless
    /// the grid itself contains the matching native row or cell. One that ends no cell there
    /// ends no grid either.
    fn close_css_grids_before_native_end(&mut self, name: &str) {
        let native_table = |n: &Node| matches!(&n.kind, Kind::Table(table) if !table.css_implied);
        if matches!(name, "td" | "th") && self.find(|n| n.name == name, native_table).is_none() {
            return;
        }
        while let Some(index) = self.table_index()
            && self.table_at(index).is_some_and(|table| table.css_implied)
        {
            let matching = |node: &Node| match name {
                "td" | "th" | "tr" => node.name == name,
                _ => false,
            };
            if self.nodes.iter().skip(index + 1).any(matching) {
                break;
            }
            self.close_at(index, true);
        }
    }

    /// Once the last styled row or cell ends, ordinary siblings belong to the holder.
    fn finish_css_grid_before_sibling(&mut self) {
        if self.implied > 0
            && let Some(index) = self.table_index()
            && self.table_at(index).is_some_and(|table| table.css_implied)
            && self.nodes.iter().skip(index + 1).all(|n| matches!(n.kind, Kind::Row(_) | Kind::Cell(_)) && n.name.is_empty())
        {
            self.close_at(index, true);
        }
    }

    /// An inline element: a formatting element (`format`) or a `<span>`.
    fn open_inline(&mut self, name: &'static str, format: bool, tag: &Tag<'_>, mut delta: Delta) {
        let css = css_of(tag);
        let own = Delta::of(&css);
        delta.bold = own.bold.or(delta.bold);
        delta.weight = own.weight.or(delta.weight);
        delta.italic = own.italic.or(delta.italic);
        delta.underline = own.underline.or(delta.underline);
        delta.strike = own.strike.or(delta.strike);
        delta.color = own.color.or(delta.color);
        delta.size = own.size.or(delta.size);
        // (Read for text in a line alone: a cell's `vertical-align` is another thing.)
        delta.rise = css.rise.or(delta.rise);
        delta.font = own.font.or(delta.font);
        delta.line_height = own.line_height.or(delta.line_height);
        delta.white_space = own.white_space.or(delta.white_space);
        delta.background = css.background.or(delta.background);
        delta.hooked = hooked(tag);
        delta.gone = own.gone;
        // (What is in a box takes the box's own `text-align`, a button's words in its middle.)
        let own_align = own.align;
        let marker = css.mso_list == Some(MsoList::Ignore);
        let hidden = marker || css.hidden || tag.has("hidden");
        // A box on a line, with something to show of its own: it becomes a block of its own.
        // (Not in the middle of a sentence: there it is a run of text with a highlight, as before.)
        let parent = if has_box_look(&css) && !hidden { self.can_box(tag, &css) } else { None };
        if let Some(parent) = parent {
            // End a stray table before the frame saves and resets the surrounding inset.
            self.settle();
            // (White space in front of it is not a line of its own.)
            self.spans.clear();
            self.forget_looks();
            self.flush();
            self.after_picture = false;
            let margins = css.margin_insets();
            let background = css.background.filter(|bg| !(near_white(*bg) && !self.tinted()) && Some(*bg) != self.backdrop());
            let outline = css.framed();
            let boxed = BoxBuild {
                background,
                outline,
                width: line_box_width(&css),
                align: if css.table && css.centred() { Align::Center } else { Align::Left },
                padding: css.padding_insets(),
                lines: if outline { css.lines } else { [Line::default(); 4] },
                radius: if background.is_some() || outline { css.radius } else { 0 },
                margin: [margins.left, margins.right],
                bar: None,
                inline: true,
                table: css.table,
                parent,
                bg_picture: {
                    let source = self.bg_source(tag, &css, false);
                    self.bg_picture(source, &css)
                },
            };
            delta.background = None;
            delta.align = own_align.or(delta.align);
            if self.push_node(name, Kind::InlineBox(Box::new(boxed), format), delta, false) {
                self.made_box();
                self.enter_frame();
            } else {
                self.inline_overflow = self.inline_overflow.saturating_add(1);
            }
            return;
        }
        let kind = if marker {
            Kind::Marker
        } else if format {
            Kind::Format
        } else {
            Kind::Inline
        };
        if !self.push_node(name, kind, delta, hidden) {
            self.inline_overflow = self.inline_overflow.saturating_add(1);
        } else if marker {
            self.capture = self.capture.saturating_add(1);
        }
    }

    fn end_format(&mut self, name: &str) {
        if self.inline_overflow > 0 {
            self.inline_overflow -= 1;
            return;
        }
        let Some(index) = self.find_end(
            |n| n.name == name && matches!(n.kind, Kind::Format | Kind::InlineBox(_, true)),
            |k| matches!(k, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_)),
        ) else {
            return;
        };
        self.close_format(index);
    }

    /// Close the formatting element at `index`. One that is a box has its frame, which is the
    /// innermost, closed after what was opened inside it.
    fn close_format(&mut self, index: usize) {
        // (A box, or a link opened as a block, ends as a block does.)
        if self.nodes.get(index).is_some_and(|n| matches!(n.kind, Kind::InlineBox(..) | Kind::Block(_))) {
            self.close_end_at(index);
            return;
        }
        self.drop_open_element(index);
    }

    fn drop_open_element(&mut self, index: usize) {
        let node = self.nodes.remove(index);
        self.leave(node);
        self.restyle(index);
    }

    /// An end tag can close an element between an implied table and its
    /// current native row without closing the row itself.
    fn close_end_at(&mut self, index: usize) {
        if let Some(table) = self.settle_index().filter(|&table| index > table)
            && let Some(row) = self.above(index, |kind| matches!(kind, Kind::Row(_)))
        {
            if matches!(&self.nodes[table].kind, Kind::Table(grid) if !grid.css_implied) && matches!(self.nodes[row].name, "" | "tr") {
                // Close the element's children from the inside out, keeping visible formatting
                // open as in close_at. The native row and its contents stay on the stack.
                for child in (index + 1..row).rev() {
                    let node = &self.nodes[child];
                    if node.hidden || !matches!(node.kind, Kind::Format) {
                        let node = self.nodes.remove(child);
                        self.leave(node);
                    }
                }
            }
            self.drop_open_element(index);
        } else {
            self.close_at(index, false);
        }
    }

    fn end_inline(&mut self, name: &str) {
        if self.inline_overflow > 0 {
            self.inline_overflow -= 1;
            return;
        }
        // As in a browser, the end tag is ignored when a block was opened inside the element.
        let inline = |k: &Kind| matches!(k, Kind::Inline | Kind::Marker | Kind::InlineBox(_, false));
        let barrier = |k: &Kind| !matches!(k, Kind::Inline | Kind::Marker | Kind::Format | Kind::InlineBox(..));
        if let Some(index) = self.find_end(|n| n.name == name && inline(&n.kind), barrier) {
            self.close_end_at(index);
        }
    }

    /// End an open `<p>`: every block element does, as in a browser.
    fn close_paragraph(&mut self) {
        let wanted = |n: &Node| n.name == "p" && matches!(n.kind, Kind::Block(_));
        // (A block that starts inside a link or a span opened as a block (`open_block_box`) doesn't
        // end the `<p>` round them: closed with it, the link and its box would go, where a browser
        // opens the link again inside the block. The block is laid out inside the link's box.)
        let barrier = |n: &Node| matches!(n.kind, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_)) || is_block_box(n);
        if let Some(index) = self.find_end_if(wanted, barrier, |_| true) {
            self.close_end_at(index);
        }
    }

    /// A `<div>`, a `<p>`, `<body>` and the like: a new line, and a style of its own.
    fn open_block(&mut self, name: &'static str, tag: &Tag<'_>) {
        if !self.open_block_with(name, tag, None) {
            self.overflow = self.overflow.saturating_add(1);
        }
    }

    /// A link or a span that asks to be a block (`display: block`) and has a look of its own (a
    /// background, a frame, padding or a width, the whole line too: `width: 100%` on a link is
    /// what a button written so asks for, though a block has it anyway): a block as wide as its
    /// line, as such a button is drawn, with `delta` (the link it opens) over what is in it. Whether
    /// it was opened as one; when it isn't, the element is opened inline as before. Its end tag is
    /// [`Builder::end_block_box`].
    fn open_block_box(&mut self, name: &'static str, tag: &Tag<'_>, delta: &Delta) -> bool {
        let css = css_of(tag);
        // (While an inline element's end tag is owed to the overflow count, a link or a span is
        // opened inline, so that its end tag is counted the same way and nothing stays open.)
        let look = has_box_look(&css) || line_box_width(&css).is_some();
        if !css.block || !look || left_out(tag, &css) || self.hidden > 0 || self.inline_overflow > 0 {
            return false;
        }
        // (A list item's marker, a heading and preformatted text are kept as they are.)
        if self.item.is_some() || self.heading.is_some() || self.pre > 0 {
            return false;
        }
        // Taken out of the line it was in, the element can't be told apart from an inline one
        // that overflowed: one that can't be pushed counts as inline for its end tag.
        if !self.open_block_with(name, tag, Some(delta)) {
            self.inline_overflow = self.inline_overflow.saturating_add(1);
        }
        true
    }

    /// The end tag of a link or a span: whether it ended one opened as a block
    /// ([`Builder::open_block_box`]).
    fn end_block_box(&mut self, name: &str) -> bool {
        if self.inline_overflow > 0 {
            return false;
        }
        // The nearest open element of that name, whatever it is: an inline `<span>` inside a
        // `<span>` opened as a block ends itself, not the block around it.
        let named = self.find_end_if(
            |n| n.name == name,
            |n| matches!(n.kind, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_)),
            |n| matches!(n.kind, Kind::Block(_)),
        );
        if let Some(index) = named {
            self.close_end_at(index);
            true
        } else {
            false
        }
    }

    /// A block element; `own`, for a link or a span opened as one, what its own tag gives what
    /// is in it (the link). Whether its node was pushed.
    fn open_block_with(&mut self, name: &'static str, tag: &Tag<'_>, own: Option<&Delta>) -> bool {
        if self.boxed.is_some() && self.line_is_blank() {
            // (White space between boxes is not a paragraph of its own.)
            self.spans.clear();
            self.forget_looks();
        }
        // (A link or a span is phrasing: it never ends the `<p>` it is in, and the button it
        // makes takes the paragraph's alignment, colour and size, as does the text after it.)
        if own.is_none() {
            self.close_paragraph();
        }
        self.flush();
        let css = css_of(tag);
        let mut delta = Delta { hooked: hooked(tag), ..Delta::of(&css) };
        let align = if name == "center" { Some("center".into()) } else { tag.attr("align") };
        if matches!(name, "div" | "p" | "center") {
            delta.or_attr_align(align.as_deref());
        } else if delta.align.is_none() {
            // (`<body align>`, `<section align>` and the like align as a style does.)
            delta.or_attr_side(align.as_deref());
        }
        if let Some(own) = own {
            delta.link = own.link.clone();
            delta.bare = own.bare;
            delta.color = delta.color.or(own.color);
        }
        let mut background = css.background;
        if name == "body" {
            delta.color = delta.color.or_else(|| tag.attr("text").and_then(|c| style::attr_color(&c)).map(Some));
            background = background.or_else(|| tag.attr("bgcolor").and_then(|c| style::attr_color(&c)));
        }
        if css.hidden || tag.has("hidden") {
            return self.push_node(name, Kind::Block(BlockNode::default()), delta, true);
        }
        // Outlook's own paragraphs have no margin (its style sheet says so, and nothing is read
        // from style sheets); any other `<p>` has one unless it says it has none.
        let outlook = tag.attr("class").is_some_and(|c| c.split_whitespace().any(|c| c.starts_with("Mso")));
        let paragraph = name == "p" && !outlook;
        // A box on a line (`display: inline-block`) that has something to show of its own: padding,
        // a background, a frame or a width. Without them it is a block as any other.
        let source = self.bg_source(tag, &css, name == "body");
        let asks = background.is_some() || source.is_some() || has_box_look(&css);
        let parent = if asks && name != "body" { self.can_box(tag, &css) } else { None };
        let inline = parent.is_some();
        let margin_above = !inline && css.margin_top_zero.map_or(paragraph, |zero| !zero);
        let margin_below = !inline && css.margin_bottom_zero.map_or(paragraph, |zero| !zero);
        // White on what is white anyway is no background, and neither is the colour all around.
        let background = background.filter(|bg| (!near_white(*bg) || self.tinted()) && Some(*bg) != self.backdrop());
        let outline = css.framed();
        let [top, _, bottom, left] = css.borders;
        // (Only a `max-width` makes a block a card; automatic margins alone have nothing to centre.)
        let capped = css.max_width.filter(|_| !paragraph && name != "body");
        let boxed = (background.is_some() || source.is_some() || outline || capped.is_some() || inline) && self.frames.len() < MAX_TABLE_DEPTH;
        // (Decoded only for a box that is made.)
        let bg_picture = if boxed { self.bg_picture(source, &css) } else { None };
        let padding = css.padding_insets().unwrap_or_default();
        // (A box on a line takes no margins above and below: the lines of boxes have their own gap.)
        let margins = if inline { Insets { top: 0, bottom: 0, ..css.margin_insets() } } else { css.margin_insets() };
        let quote = left && !outline && !inline;
        // A box keeps its padding inside it; any other block has it as room round what it holds.
        // (A quote has its own indent, and an Outlook list paragraph its level's.)
        let mso = matches!(css.mso_list, Some(MsoList::Level(_)));
        let plain = !boxed && !mso;
        let room = |margin: u8, padding: u8, padded: bool| margin.saturating_add(if padded { padding } else { 0 });
        let node = BlockNode {
            margin: margin_below,
            gap: room(margins.bottom, padding.bottom, !boxed),
            quote,
            rule: bottom && !outline && !inline,
            rule_line: css.lines[2],
            inset: if plain { [room(margins.left, padding.left, !quote), room(margins.right, padding.right, true)] } else { [0, 0] },
            mso,
            boxed: boxed.then_some(BoxBuild {
                background,
                outline,
                width: if inline { line_box_width(&css) } else { capped.or(Some(Length::Percent(100))) },
                // (A `display: table` box with automatic margins stands in the middle of its line.)
                // (Automatic margins do nothing on an `inline-block` box, whatever its `max-width`.)
                align: if css.centred() && ((capped.is_some() && !inline) || (inline && css.table)) { Align::Center } else { Align::Left },
                inline,
                table: inline && css.table,
                parent: parent.unwrap_or(0),
                padding: css.padding_insets(),
                lines: if outline { css.lines } else { [Line::default(); 4] },
                radius: if background.is_some() || bg_picture.is_some() || outline { css.radius } else { 0 },
                margin: [margins.left, margins.right],
                bar: background.filter(|_| self.hidden == 0).and(bar_px(css.height)),
                bg_picture,
            }),
        };
        // A box has its own frame and may draw even with no text. Plain blocks settle the table
        // only once they show content.
        if boxed {
            self.settle();
        }
        if margin_above {
            self.want_space(1);
        }
        self.want_gap(room(margins.top, padding.top, !boxed));
        if top && !outline && !inline {
            self.rule(css.lines[0]);
        }
        let (quote, mso, inset) = (node.quote, node.mso, node.inset);
        if !self.push_node(name, Kind::Block(node), delta, false) {
            return false;
        }
        if inline {
            self.made_box();
        }
        if quote {
            self.quote = self.quote.saturating_add(1);
        }
        self.inset = [self.inset[0].saturating_add(u16::from(inset[0])), self.inset[1].saturating_add(u16::from(inset[1]))];
        if boxed {
            self.enter_frame();
        }
        if mso && let Some(MsoList::Level(level)) = css.mso_list {
            self.item = Some(BlockKind::ListItem { marker: Marker::Bullet, depth: level.saturating_sub(1) });
            self.marker_due = None;
            self.mso_item = true;
        }
        true
    }

    fn end_block(&mut self, name: &str) {
        if self.overflow > 0 {
            self.overflow -= 1;
            self.flush();
            return;
        }
        let wanted = |n: &Node| n.name == name && matches!(n.kind, Kind::Block(_));
        match self.find_end(wanted, |k| matches!(k, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_))) {
            Some(index) => self.close_end_at(index),
            None => {
                self.flush();
                // A stray `</p>` is an empty paragraph in a browser.
                if name == "p" {
                    self.want_space(1);
                }
            }
        }
    }

    /// An end tag of a list, a quote, a heading or `<pre>`.
    fn end_structure(&mut self, wanted: impl Fn(&Kind) -> bool, stop_at_list: bool) {
        if self.overflow > 0 {
            self.overflow -= 1;
            return;
        }
        let barrier = |k: &Kind| matches!(k, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_)) || (stop_at_list && matches!(k, Kind::List { .. }));
        if let Some(index) = self.find_end(|n| wanted(&n.kind), barrier) {
            self.close_end_at(index);
        }
    }

    fn open_structure(&mut self, name: &'static str, kind: Kind, tag: &Tag<'_>) -> bool {
        self.open_structure_of(name, kind, tag, &css_of(tag))
    }

    /// [`Builder::open_structure`], with the element's style read already.
    fn open_structure_of(&mut self, name: &'static str, kind: Kind, tag: &Tag<'_>, css: &Css) -> bool {
        let mut delta = Delta { hooked: hooked(tag), ..Delta::of(css) };
        // (A heading's or a list's `align` aligns as a style does, into a table too.)
        if delta.align.is_none() {
            delta.or_attr_side(tag.attr("align").as_deref());
        }
        // A heading is bold unless it says it is not.
        if let Kind::Heading(level) = kind {
            delta.bold = delta.bold.or(Some(true));
            // (Text to write on with has no headings: theirs is ordinary text there, and so are its superscripts.)
            delta.heading = (self.decode || self.count_only).then(|| style::heading_px(level));
        }
        if self.push_node(name, kind, delta, css.hidden || tag.has("hidden")) {
            true
        } else {
            self.overflow = self.overflow.saturating_add(1);
            false
        }
    }

    fn open_item(&mut self, tag: &Tag<'_>) {
        if let Some(index) =
            self.find_end(|n| matches!(n.kind, Kind::Item(..)), |k| matches!(k, Kind::List { .. } | Kind::Cell(_) | Kind::Row(_) | Kind::Table(_)))
        {
            self.close_end_at(index);
        }
        self.close_paragraph();
        self.flush();
        let depth = u8::try_from(self.lists.saturating_sub(1)).unwrap_or(u8::MAX);
        let value = tag.attr("value").and_then(|v| v.trim().parse::<u32>().ok());
        let barrier = |k: &Kind| matches!(k, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_));
        let list = self.find_end(|n| matches!(n.kind, Kind::List { .. }), barrier);
        let css = css_of(tag);
        // An item that isn't there, or is in something that isn't, takes no number, as in a browser
        // (one that only keeps its room does).
        let gone = css.display_none || self.nodes.iter().skip(list.unwrap_or(0)).any(|n| n.delta.gone);
        let mut marker = Marker::Bullet;
        if !gone
            && let Some(index) = list
            && let Some(Node { kind: Kind::List { next: Some(next), numbering, .. }, .. }) = self.nodes.get_mut(index)
        {
            let number = value.unwrap_or(*next);
            *next = number.saturating_add(1);
            marker = numbered(*numbering, number);
        }
        self.items = self.items.saturating_add(1);
        if self.open_structure_of("li", Kind::Item(depth, self.items), tag, &css) {
            self.item = Some(BlockKind::ListItem { marker, depth });
            self.marker_due = None;
        }
    }

    /// Route an opening tag to its native builder or its whitelisted CSS table role.
    fn open(&mut self, tag: &Tag<'_>) {
        if let Some(name) = table_source(&tag.name)
            && self.open_css_table_part(tag, name)
        {
            return;
        }
        self.finish_css_grid_before_sibling();
        let on = Some(true);
        match canon(&tag.name) {
            "b" => self.open_inline("b", true, tag, Delta { bold: on, ..Delta::default() }),
            "i" => self.open_inline("i", true, tag, Delta { italic: on, ..Delta::default() }),
            "cite" => self.open_inline("cite", true, tag, Delta { italic: on, ..Delta::default() }),
            "u" => self.open_inline("u", true, tag, Delta { underline: on, ..Delta::default() }),
            "s" => self.open_inline("s", true, tag, Delta { strike: on, ..Delta::default() }),
            "code" => self.open_inline("code", true, tag, Delta { code: on, ..Delta::default() }),
            "small" => self.open_inline("small", true, tag, Delta { size: Some(Size::Scale(0.85)), ..Delta::default() }),
            "big" => self.open_inline("big", true, tag, Delta { size: Some(Size::Scale(1.2)), ..Delta::default() }),
            "sub" => {
                // (Its own `style` can put it on the line. A style sheet that does nearly always moves it by
                // `top` instead, and so does a `style` made from such a sheet: those leave it raised.)
                let on_line = tag.attr("style").map(|s| Css::parse(&s)).is_some_and(|own| own.on_line && own.moved == [false; 2]);
                let rise = match tag.name.as_str() {
                    _ if on_line => Rise::Px(0.0),
                    "sup" => Rise::SUPER,
                    _ => Rise::SUB,
                };
                self.open_inline("sub", true, tag, Delta { size: Some(Size::Scale(RAISED_SCALE)), rise: Some(rise), ..Delta::default() });
            }
            "mark" => self.open_inline("mark", true, tag, Delta { background: Some(Rgb(0xff, 0xff, 0x00)), ..Delta::default() }),
            "font" => {
                let delta = Delta {
                    color: tag.attr("color").and_then(|c| style::attr_color(&c)).map(Some),
                    size: tag.attr("size").and_then(|s| style::font_tag_size(&s)),
                    font: tag.attr("face").and_then(|f| style::family(&f)).map(|f| Rc::from(f.as_str())),
                    ..Delta::default()
                };
                self.open_inline("font", true, tag, delta);
            }
            "a" => {
                // A link doesn't nest in a link.
                if let Some(index) = self.find_end(|n| n.name == "a", |k| matches!(k, Kind::Cell(_) | Kind::Row(_) | Kind::Table(_))) {
                    self.close_format(index);
                }
                let link: Option<Arc<str>> = match self.own_link {
                    Some(accept) => own_url(tag.attr("href"), accept),
                    None => safe_url(tag.attr("href")),
                }
                .map(Arc::from);
                // A link has the reader's link colour unless it names one itself, and is
                // underlined unless it says otherwise itself (`text-decoration: none` in its style
                // or a rule of the message's style sheet), as in a browser: neither what is around
                // it nor what is inside it takes its line away.
                let color = link.is_some().then_some(None);
                let bare = link.is_some() && css_of(tag).underline == Some(false);
                let delta = Delta { link: Some(link), color, bare, ..Delta::default() };
                if !self.open_block_box("a", tag, &delta) {
                    self.open_inline("a", true, tag, delta);
                }
            }
            "span" => {
                if !self.open_block_box("span", tag, &Delta::default()) {
                    self.open_inline("span", false, tag, Delta::default());
                }
            }
            "label" | "abbr" | "acronym" | "q" | "time" | "bdi" | "bdo" | "data" | "nobr" => {
                self.open_inline(inline_name(&tag.name), false, tag, Delta::default());
            }
            "br" => self.line_break(),
            "hr" => {
                self.close_paragraph();
                let css = css_of(tag);
                if !left_out(tag, &css) {
                    self.took = self.took.saturating_add(1);
                    // (An `hr` is drawn by its own look, a border of its own makes it neither thicker nor coloured.)
                    self.rule(Line::default());
                }
            }
            "img" => self.image(tag),
            "h1" => {
                let level = tag.name.as_bytes().get(1).map_or(1, |d| d.saturating_sub(b'0')).clamp(1, 6);
                self.close_paragraph();
                // A heading does not nest in a heading.
                if let Some(index) = self.find_end(|n| matches!(n.kind, Kind::Heading(_)), |_| true) {
                    self.close_end_at(index);
                }
                self.flush();
                self.want_space(1);
                if self.open_structure("h", Kind::Heading(level), tag) {
                    self.heading = Some(level);
                }
            }
            "ul" => {
                self.close_paragraph();
                self.flush();
                // A list has a margin above and below unless it says it has none.
                let css = css_of(tag);
                if self.lists == 0 && css.margin_top_zero != Some(true) {
                    self.want_space(1);
                }
                let margin = css.margin_bottom_zero != Some(true);
                let start = || tag.attr("start").and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(1);
                let next = (tag.name == "ol").then(start);
                let numbering = match tag.attr("type").as_deref().map(str::trim) {
                    Some("a") => Numbering::LowerAlpha,
                    Some("A") => Numbering::UpperAlpha,
                    Some("i") => Numbering::LowerRoman,
                    Some("I") => Numbering::UpperRoman,
                    _ => Numbering::Decimal,
                };
                if self.open_structure("ul", Kind::List { next, numbering, margin }, tag) {
                    self.lists += 1;
                }
            }
            "li" => self.open_item(tag),
            "blockquote" => {
                self.close_paragraph();
                self.flush();
                let css = css_of(tag);
                if css.margin_top_zero != Some(true) {
                    self.want_space(1);
                }
                if self.open_structure("blockquote", Kind::Quote { margin: css.margin_bottom_zero != Some(true) }, tag) {
                    self.quote += 1;
                }
            }
            "pre" => {
                self.close_paragraph();
                self.flush();
                self.want_space(1);
                if self.open_structure("pre", Kind::Pre, tag) {
                    self.pre += 1;
                }
                self.pre_start = true;
            }
            "table" => self.open_table(tag),
            "tr" => self.open_row(tag, "tr"),
            "td" => self.open_cell(tag, "td", false),
            "th" => self.open_cell(tag, "th", true),
            "thead" | "tfoot" | "tbody" => self.table_row_group(tag.name != "tbody", css_of(tag).display_none),
            "caption" => self.table_part(true),
            "html" => {
                // (The whole message reads the way `<html dir>` says, under what its body says.)
                if let Some(dir) = css_of(tag).direction {
                    self.base.dir = dir;
                }
                self.table_part(false);
            }
            "head" | "option" | "optgroup" => self.table_part(false),
            name => {
                if let Some(name) = block_name(name) {
                    self.open_block(name, tag);
                }
            }
        }
    }

    /// End an element, using its original tag name even when CSS gave it a table role.
    fn end(&mut self, name: &str) {
        let name = canon(name);
        if table_source(name).is_some() && self.end_css_table_part(name) {
            return;
        }
        if self.implied > 0 && matches!(name, "td" | "th" | "tr" | "table") {
            self.close_css_grids_before_native_end(name);
        }
        match name {
            "a" | "span" if self.end_block_box(name) => {}
            "b" | "i" | "cite" | "u" | "s" | "code" | "sub" | "small" | "big" | "mark" | "font" | "a" => self.end_format(name),
            "span" | "label" | "abbr" | "acronym" | "q" | "time" | "bdi" | "bdo" | "data" | "nobr" => self.end_inline(name),
            // Browsers read `</br>` as `<br>`.
            "br" => self.line_break(),
            "h1" => self.end_structure(|k| matches!(k, Kind::Heading(_)), false),
            "ul" => self.end_structure(|k| matches!(k, Kind::List { .. }), false),
            "li" => self.end_structure(|k| matches!(k, Kind::Item(..)), true),
            "blockquote" => self.end_structure(|k| matches!(k, Kind::Quote { .. }), false),
            "pre" => self.end_structure(|k| matches!(k, Kind::Pre), false),
            "table" => self.end_table_tag(),
            "tr" => self.end_row_tag(),
            "td" | "th" => self.end_cell_tag(name),
            // The message's own style lasts to its end, whatever follows `</body>`.
            "thead" | "tbody" | "tfoot" => self.table_row_group(false, false),
            "caption" | "html" | "head" | "body" | "option" | "optgroup" => self.flush(),
            name => {
                if block_name(name).is_some() {
                    self.end_block(name);
                }
            }
        }
    }
}

/// Ordinary elements whose styling can supply a row or cell without replacing a native role.
fn table_source(name: &str) -> Option<&'static str> {
    if name == "span" { Some("span") } else { block_name(name).filter(|name| *name != "body") }
}

/// The whitelisted facts of a tag's `style` attribute.
/// The width a table or cell asks for: its style's, else its attribute's, held to its `max-width`.
fn sized(css: &Css, attr: Option<Length>) -> Option<Length> {
    use Length::{Percent, Px};
    match (css.layout_width.or(attr), css.max_width) {
        (width, None) => width,
        (Some(Px(w)), Some(Px(m))) => Some(Px(w.min(m))),
        (Some(Px(w)), Some(Percent(_))) => Some(Px(w)),
        (Some(Percent(w)), Some(Percent(m))) => Some(Percent(w.min(m))),
        (Some(Percent(100)) | None, Some(Px(m))) => Some(Px(m)),
        (Some(Percent(w)), Some(Px(_))) => Some(Percent(w)),
        (None, Some(Percent(m))) => Some(Percent(m)),
    }
}

/// The width a box on a line asks for. The whole line (`width:100%`, what column builders write
/// on every column) is what a block has anyway, and asks for nothing.
fn box_width(css: &Css) -> Option<Length> {
    sized(css, None).filter(|w| *w != Length::Percent(100))
}

/// The width a box on a line is laid out at: the one it asks for, the whole line too (a button
/// written `display:inline-block; width:100%` is as wide as its column, not as its words).
fn line_box_width(css: &Css) -> Option<Length> {
    sized(css, None)
}

/// The side a table floats to, as a browser floats it: `align="left"` or `"right"` on a table that
/// is shown, isn't a box on a line by its style (`display: inline-block`; `display: table` is a
/// table's own display and takes nothing from its float), and isn't the whole width (which nothing
/// can stand beside). Whether it stands beside others is for what holds it to say (`Look::only_floats`).
pub(crate) fn floated(tag: &Tag<'_>, css: &Css) -> Option<Align> {
    if tag.name != "table" || asks_box(tag, css) || left_out(tag, css) {
        return None;
    }
    let align = tag.attr("align")?;
    let align = align.trim();
    let side = if align.eq_ignore_ascii_case("left") {
        Align::Left
    } else if align.eq_ignore_ascii_case("right") {
        Align::Right
    } else {
        return None;
    };
    (sized(css, tag.attr("width").and_then(|w| style::attr_length(&w))) != Some(Length::Percent(100))).then_some(side)
}

/// Whether an element asks to be a box on a line: `display: inline-block`, or `display: table` on
/// anything but a `<table>`, whose display that is anyway (a `<table style="display:table">` is
/// laid out as any table is, and floats to the side its `align` names).
pub(crate) fn asks_box(tag: &Tag<'_>, css: &Css) -> bool {
    // (One `display` value is read of an element, so a table part, `Css::table_display`, is
    // never a box as well: it is read first, by `open_css_table_part`.)
    css.table_display.is_none() && (css.inline_block || (css.table && tag.name != "table"))
}

/// Whether an open node is a link or a span opened as a block ([`Builder::open_block_box`]): the
/// one way an `<a>` or a `<span>` is a block node.
fn is_block_box(node: &Node) -> bool {
    matches!(node.kind, Kind::Block(_)) && matches!(node.name, "a" | "span")
}

/// Whether a style gives an element something to show of its own as a box: a background, a frame,
/// padding that is more than none, or a width.
pub(crate) fn has_box_look(css: &Css) -> bool {
    css.background.is_some()
        || css.bg.image.as_ref().and_then(Option::as_ref).is_some_and(|url| data::is_data(url) || bg_url(url.clone()).is_some())
        || css.framed()
        || css.padding_insets().is_some_and(Insets::any)
        || box_width(css).is_some()
}

/// Whether the element is one the blocks leave out: hidden by its style or its `hidden`
/// attribute, or a picture of two pixels or less in either direction (a tracker, not something to
/// show). The one test of it, for the blocks and for a message's design for dark windows.
pub(crate) fn left_out(tag: &Tag<'_>, css: &Css) -> bool {
    hides(tag, css) || (tag.name == "img" && is_speck(tag, css))
}

/// Whether the element is hidden, by its style or its `hidden` attribute.
fn hides(tag: &Tag<'_>, css: &Css) -> bool {
    css.hidden || tag.has("hidden")
}

/// Whether a picture is of two pixels or less in either direction.
fn is_speck(tag: &Tag<'_>, css: &Css) -> bool {
    let px = |name: &str| tag.attr(name).and_then(|v| style::attr_px(&v));
    let tiny = |v: Option<f32>| v.is_some_and(|v| v <= 2.0);
    tiny(px("width")) || tiny(px("height")) || tiny(css.width) || tiny(css.height)
}

/// What an element's style sheet rules and its `style` attribute say, in the order of the
/// cascade (`sheet::css_with`).
pub(crate) fn css_of(tag: &Tag<'_>) -> Css {
    let mut css = match &tag.sheet {
        None => tag.attr("style").map(|s| Css::parse(&s)).unwrap_or_default(),
        Some(applied) => sheet::css_with(applied, tag.attr("style").as_deref()),
    };
    // Native table cells can grow to fit their content even with a zero maximum width.
    if css.zero_max_width_only && matches!(tag.name.as_str(), "td" | "th") {
        css.hidden = false;
        css.max_width = None;
    }
    // (`hidden` is `display: none`.)
    css.display_none |= tag.has("hidden");
    // (`dir` is a style a browser gives the element, which the message's own beats.)
    css.direction = css.direction.or_else(|| tag.attr("dir").as_deref().and_then(Dir::attr));
    css
}

/// The tallest coloured bar an empty block or cell may be, in pixels: an accent above a card or a
/// divider is a few pixels, and past this a bar of nothing but colour would only push the message
/// down the pane (a sender could fill the screen with it). The same as the room a box may have.
const MAX_BAR_PX: u8 = MAX_BOX_PX;

/// The height of a coloured bar: whole pixels of a `height` (a style's, or a cell's attribute), 1
/// to [`MAX_BAR_PX`]; nothing for none, zero, a negative one or nonsense.
fn bar_px(height: Option<f32>) -> Option<u8> {
    height.filter(|h| h.is_finite() && *h >= 0.5).map(|h| h.round().min(f32::from(MAX_BAR_PX)) as u8)
}

/// Whether blocks hold nothing to see: no blocks, or only paragraphs of white space.
fn blank(blocks: &[Block]) -> bool {
    blocks.iter().all(|b| matches!(b.kind, BlockKind::Paragraph) && b.spans.iter().all(|s| s.text.trim().is_empty()))
}

/// The room inside a coloured bar: its height above, on top of its own padding.
// lean: the height rides as room above in a cell that holds nothing, which both renderers draw
// as they are; a `Cell::height` of its own if a cell with content ever needs one.
fn bar(padding: Option<Insets>, height: u8) -> Option<Insets> {
    let pad = padding.unwrap_or_default();
    Some(Insets { top: pad.top.saturating_add(height).min(MAX_BOX_PX), ..pad })
}

/// Whether an element carries a class or an id ([`Delta::hooked`]).
fn hooked(tag: &Tag<'_>) -> bool {
    // (An element whose size a style sheet gave is held to it, as to a size of its own.)
    (tag.has("class") || tag.has("id")) && !tag.sheet.as_ref().is_some_and(|a| a.css.size.is_some())
}

/// Whether a background is white, or as good as.
fn near_white(color: Rgb) -> bool {
    color.0 >= 0xF8 && color.1 >= 0xF8 && color.2 >= 0xF8
}

/// The address of a link or picture, when it may be used. As in a browser, tabs and line breaks
/// inside it are removed and the ends are trimmed first; the check is made on what is left, so
/// `java&#10;script:` is seen for what it is.
fn safe_url(raw: Option<String>) -> Option<String> {
    let url: String = raw?.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let url = url.trim();
    is_safe_url(url).then(|| url.to_string())
}

/// [`safe_url`] for the owner's own HTML: tabs and line breaks removed as there, then `accept`.
fn own_url(raw: Option<String>, accept: fn(&str) -> Option<String>) -> Option<String> {
    let url: String = raw?.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    accept(url.trim()).filter(|url| url.len() <= mailcraft_link::MAX_LINK)
}

/// The address of a picture, when it may be used: [`safe_url`], and besides an address that
/// leaves its scheme out (`//host/picture.png`, which a web page reads as "the way this page
/// came") is read as `https://`. A message came no such way, and `https` is the one that tells
/// the networks in between the least. Only for pictures: a link goes where it says, or nowhere.
pub(crate) fn picture_url(raw: Option<String>) -> Option<String> {
    let url: String = raw?.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let url = url.trim();
    // Two slashes and then a host: not `///`, and not a path on some file server (`\\host\share`).
    let schemeless = url.strip_prefix("//").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
    let url = if schemeless { format!("https:{url}") } else { url.to_string() };
    is_safe_url(&url).then_some(url)
}

impl TableBuild {
    fn finish_row_group(&mut self) {
        if !self.compose_grid {
            return;
        }
        let explicit_end = self.rows.len();
        let implied_end = self
            .rows
            .iter()
            .enumerate()
            .skip(self.row_group_start)
            .flat_map(|(row, data)| data.cells.iter().map(move |cell| row + usize::from(cell.rowspan)))
            .max()
            .unwrap_or(explicit_end);
        let end = explicit_end.max(implied_end);
        if end > MAX_TABLE_ROWS {
            // Keep the existing text fallback rather than let a span cross into the next group.
            self.compose_grid = false;
        } else {
            self.rows.resize_with(end, || Row { cells: Vec::new() });
        }
        for (offset, row) in self.rows.iter_mut().skip(self.row_group_start).enumerate() {
            let remaining = end - self.row_group_start - offset;
            for cell in &mut row.cells {
                if cell.rowspan == 0 {
                    // An over-limit group cannot be represented faithfully in a draft.
                    cell.rowspan = if !self.compose_grid {
                        1
                    } else if remaining > usize::from(MAX_ROW_SPAN) {
                        u16::MAX
                    } else {
                        remaining as u16
                    };
                }
            }
        }
        self.row_group_start = end;
    }
}

/// Grid width including cells carried down from earlier rows. A result above the reader's
/// column cap is kept above it so that the composer can fall back to text.
fn grid_width(rows: &[Row]) -> usize {
    let mut covered = [0usize; MAX_TABLE_COLUMNS];
    let mut width = 1;
    for row in rows {
        let mut col = 0;
        for cell in &row.cells {
            while covered.get(col).is_some_and(|n| *n > 0) {
                col += 1;
            }
            let end = col + usize::from(cell.colspan);
            let Some(area) = covered.get_mut(col..end) else { return MAX_TABLE_COLUMNS + 1 };
            area.iter_mut().for_each(|n| *n = (*n).max(usize::from(cell.rowspan)));
            col = end;
        }
        width = width.max(col);
        covered.iter_mut().for_each(|n| *n = n.saturating_sub(1));
    }
    width
}

/// The address of a picture behind a box attached to the message, when it may be used:
/// [`picture_url`], and `cid:` alone. An address on the web is never used for one.
fn bg_url(raw: String) -> Option<String> {
    let src = picture_url(Some(raw))?;
    let scheme = src.split_once(':').map_or("", |(scheme, _)| scheme);
    scheme.eq_ignore_ascii_case("cid").then_some(src)
}

/// Where each cell of `rows` sits, as the reading pane places it: its first column and how many it
/// covers, minding the cells above that span rows, a span held to the columns there are. `None`
/// when a row has more than the widest row's columns (as a cell above that spans rows can make
/// it), which the pane puts on in a row of its own.
fn places(rows: &[Row]) -> Option<Vec<Vec<(usize, usize)>>> {
    let columns = rows.iter().map(|r| r.cells.iter().map(|c| usize::from(c.colspan)).sum::<usize>()).max().unwrap_or(1).clamp(1, MAX_TABLE_COLUMNS);
    // Per column, how many rows a cell from above still covers.
    let mut covered = [0usize; MAX_TABLE_COLUMNS];
    let covered = covered.get_mut(..columns)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let mut places = Vec::with_capacity(row.cells.len());
        let mut col = 0usize;
        for cell in &row.cells {
            while covered.get(col).is_some_and(|c| *c > 0) {
                col += 1;
            }
            let wanted = usize::from(cell.colspan).clamp(1, columns.checked_sub(col).filter(|n| *n > 0)?);
            let cols = covered.iter().skip(col).take(wanted).take_while(|c| **c == 0).count().max(1);
            covered.iter_mut().skip(col).take(cols).for_each(|c| *c = usize::from(cell.rowspan).max(1));
            places.push((col, cols));
            col += cols;
        }
        covered.iter_mut().for_each(|c| *c = c.saturating_sub(1));
        out.push(places);
    }
    Some(out)
}

/// Whether the rows read like a grid of short texts: at least two rows with something in two
/// cells, nearly every row as wide as the widest, and nothing in a cell but a little text and
/// rules; a cell over all the columns is a separator or a note, and may hold more text.
fn looks_like_data(rows: &[Row]) -> bool {
    let width = |row: &Row| row.cells.iter().map(|c| usize::from(c.colspan)).sum::<usize>();
    let columns = rows.iter().map(width).max().unwrap_or(0);
    let filled = rows.iter().filter(|r| r.cells.iter().filter(|c| !c.blocks.is_empty()).count() >= 2).count();
    if filled < 2 || columns < 2 {
        return false;
    }
    let regular = rows.iter().filter(|r| width(r) == columns).count();
    if regular.saturating_mul(5) < rows.len().saturating_mul(4) {
        return false;
    }
    rows.iter().flat_map(|r| &r.cells).all(|cell| {
        // (A cell over every column separates the grid or notes what it says; it is not a column
        // of it, and is held to the wider of the two limits.)
        let note = usize::from(cell.colspan) == columns;
        cell.blocks.len() <= 3
            && cell.blocks.iter().all(|b| matches!(b.kind, BlockKind::Paragraph | BlockKind::Rule))
            && cell.blocks.iter().flat_map(|b| &b.spans).map(|s| s.text.len()).sum::<usize>() <= if note { DATA_NOTE_TEXT } else { DATA_CELL_TEXT }
    })
}

/// The marker of item `n` of an ordered list.
fn numbered(numbering: Numbering, n: u32) -> Marker {
    let label = match numbering {
        Numbering::Decimal => None,
        Numbering::LowerAlpha => alphabetic(n),
        Numbering::UpperAlpha => alphabetic(n).map(|s| s.to_ascii_uppercase()),
        Numbering::LowerRoman => roman(n),
        Numbering::UpperRoman => roman(n).map(|s| s.to_ascii_uppercase()),
    };
    match label {
        Some(label) => Marker::Label(format!("{label}.")),
        None => Marker::Number(n),
    }
}

/// `a`, `b`, … `z`, `aa`, `ab`, …
fn alphabetic(mut n: u32) -> Option<String> {
    if n == 0 {
        return None;
    }
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    Some(letters.iter().rev().collect())
}

/// `i`, `ii`, … up to 3999.
fn roman(mut n: u32) -> Option<String> {
    if !(1..=3999).contains(&n) {
        return None;
    }
    let mut out = String::new();
    for (value, numeral) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= value {
            out.push_str(numeral);
            n -= value;
        }
    }
    Some(out)
}

/// The marker Outlook wrote in front of a list paragraph: `1.` and `a)` are kept, a bullet
/// character (whatever symbol font it was meant for) is a bullet.
fn written_marker(text: &str) -> Marker {
    let text: String = text.chars().filter(|c| !is_blank(*c)).collect();
    let body = text.strip_suffix(['.', ')']).unwrap_or("");
    if body.is_empty() || body.chars().count() > 6 || !body.chars().all(char::is_alphanumeric) {
        return Marker::Bullet;
    }
    match body.parse::<u32>() {
        Ok(n) if text.ends_with('.') => Marker::Number(n),
        _ => Marker::Label(text),
    }
}

/// The name an inline container is kept under.
fn inline_name(name: &str) -> &'static str {
    match name {
        "label" => "label",
        "abbr" => "abbr",
        "acronym" => "acronym",
        "q" => "q",
        "time" => "time",
        "bdi" => "bdi",
        "bdo" => "bdo",
        "data" => "data",
        "nobr" => "nobr",
        _ => "span",
    }
}

/// The name the build keeps an element under: the end tag of any of the elements that are read as
/// one closes the one that is open (`</b>` ends a `<strong>`, `</ol>` a `<ul>`, `</h3>` an `<h2>`).
pub(crate) fn canon(name: &str) -> &str {
    match name {
        "strong" => "b",
        "em" => "i",
        "var" | "dfn" => "cite",
        "ins" => "u",
        "strike" | "del" => "s",
        "tt" | "kbd" | "samp" => "code",
        "sup" => "sub",
        "h2" | "h3" | "h4" | "h5" | "h6" => "h1",
        "ol" | "menu" | "dir" => "ul",
        "xmp" | "listing" => "pre",
        name => name,
    }
}

/// Whether a start tag ends the SVG or MathML it is in, as a browser reads it (the HTML standard's
/// rules for foreign content): an HTML element that has no place there.
pub(crate) fn breaks_out_of_foreign(tag: &Tag<'_>) -> bool {
    const OUT: [&str; 44] = [
        "b",
        "big",
        "blockquote",
        "body",
        "br",
        "center",
        "code",
        "dd",
        "div",
        "dl",
        "dt",
        "em",
        "embed",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "head",
        "hr",
        "i",
        "img",
        "li",
        "listing",
        "menu",
        "meta",
        "nobr",
        "ol",
        "p",
        "pre",
        "ruby",
        "s",
        "small",
        "span",
        "strong",
        "strike",
        "sub",
        "sup",
        "table",
        "tt",
        "u",
        "ul",
        "var",
    ];
    OUT.contains(&tag.name.as_str()) || (tag.name == "font" && ["color", "face", "size"].iter().any(|a| tag.has(a)))
}

/// Elements that start on a new line and carry no meaning of their own here.
pub(crate) fn block_name(name: &str) -> Option<&'static str> {
    const BLOCKS: [&str; 25] = [
        "p",
        "div",
        "body",
        "center",
        "section",
        "article",
        "aside",
        "header",
        "footer",
        "main",
        "nav",
        "address",
        "figure",
        "figcaption",
        "form",
        "fieldset",
        "legend",
        "dl",
        "dt",
        "dd",
        "details",
        "summary",
        "hgroup",
        "dialog",
        "noscript",
    ];
    BLOCKS.iter().copied().find(|b| *b == name)
}

#[cfg(test)]
mod grid_guard_tests;
#[cfg(test)]
pub(crate) mod tests;
