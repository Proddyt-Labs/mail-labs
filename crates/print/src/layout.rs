// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Display blocks laid out on pages. Lengths are points, y grows down from the top of the page.
//!
//! Each block becomes slabs, pieces that are never cut (a line of text, a picture, a table row),
//! stacked in order; the slabs are then dealt onto pages, a slab that doesn't fit starting the
//! next one.

use std::sync::Arc;

use mailcraft_html::{Align, Block, BlockKind, Cell, Length, Line, LineStyle, Marker, Rgb, Span, Table, VAlign};

use crate::font::{FaceSet, Style};
use crate::picture::Pictures;
use crate::{Doc, MAX_PAGES, Options, Paper};

/// Points to a CSS pixel.
const PX: f32 = 0.75;
/// The size of body text, in points.
const BASE: f32 = 10.5;
/// The room round the page's content, in points.
const MARGIN: f32 = 54.0;
/// Whether `paper` holds its margins and at least an inch of text each way: A4 and Letter do.
pub(crate) fn fits(paper: Paper) -> bool {
    let least = 2.0 * MARGIN + 72.0;
    paper.width.is_finite() && paper.height.is_finite() && paper.width >= least && paper.height >= least
}
/// The deepest tables and quotes are nested before what is deeper is laid out flat.
const MAX_DEPTH: usize = 12;
/// The most columns a table is laid out with.
const MAX_COLUMNS: usize = 64;
const TEXT: Rgb = Rgb(0x1f, 0x1f, 0x1f);
const MUTED: Rgb = Rgb(0x60, 0x60, 0x60);
const RULE: Rgb = Rgb(0xb0, 0xb0, 0xb0);
const QUOTE_BAR: Rgb = Rgb(0xc4, 0xc4, 0xc4);
const LINK: Rgb = Rgb(0x0b, 0x57, 0xd0);

/// Something drawn on a page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    /// Glyphs (new ids of the face's subset) from `x` on the baseline `y`, in the line whose own
    /// baseline is `line`: another for text that is raised or lowered.
    Text {
        x: f32,
        y: f32,
        line: f32,
        face: usize,
        size: f32,
        glyphs: Vec<u16>,
        text: String,
        color: Rgb,
        italic: bool,
        fake_bold: bool,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: Rgb,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: Rgb,
        style: LineStyle,
    },
    Image {
        index: usize,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    Link {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        url: Arc<str>,
    },
}

impl Op {
    fn moved(mut self, dx: f32, dy: f32) -> Op {
        match &mut self {
            Op::Text { x, y, line, .. } => {
                *x += dx;
                *y += dy;
                *line += dy;
            }
            Op::Rect { x, y, .. } | Op::Image { x, y, .. } | Op::Link { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Op::Line { x1, y1, x2, y2, .. } => {
                *x1 += dx;
                *x2 += dx;
                *y1 += dy;
                *y2 += dy;
            }
        }
        self
    }
}

/// A page: what is drawn on it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    pub ops: Vec<Op>,
}

impl Page {
    /// Its text, a line for each line's baseline, top to bottom.
    pub fn text(&self) -> String {
        let mut runs: Vec<(f32, f32, &str)> = self
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Text { x, line, text, .. } => Some((*line, *x, text.as_str())),
                _ => None,
            })
            .collect();
        runs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut out = String::new();
        let mut last: Option<f32> = None;
        for (y, _, text) in runs {
            match last {
                Some(l) if (y - l).abs() < 0.5 => {}
                Some(_) => out.push('\n'),
                None => {}
            }
            out.push_str(text);
            last = Some(y);
        }
        out
    }
}

/// A piece that is never cut across pages.
#[derive(Clone, Debug, Default)]
struct Slab {
    height: f32,
    ops: Vec<Op>,
    /// Room between pieces: dropped at the top of a page.
    space: bool,
    /// A heading: kept on the page of what follows it.
    keep: bool,
    /// Where a line's text stands, from the top: not where a superscript in it does.
    baseline: Option<f32>,
}

impl Slab {
    fn gap(height: f32) -> Slab {
        Slab { height, space: true, ..Slab::default() }
    }
}

struct Ctx<'a> {
    faces: &'a mut FaceSet,
    pictures: &'a mut Pictures,
    doc: &'a Doc,
    /// The tallest a slab may be: the page's content height.
    page_height: f32,
    /// How much may still be laid out at the top level, in points: what fills the pages left
    /// before [`MAX_PAGES`]. What is past it is never laid out.
    budget: f32,
    /// Set when something was left out for want of pages.
    cut: bool,
}

/// The pages of `docs`, each starting on a page of its own, with the page labels at their feet.
pub(crate) fn pages(docs: &[Doc], faces: &mut FaceSet, pictures: &mut Pictures, options: &Options) -> Vec<Page> {
    pages_cut(docs, faces, pictures, options).0
}

/// [`pages`], and whether something was left out for want of pages (past [`MAX_PAGES`]).
pub(crate) fn pages_cut(docs: &[Doc], faces: &mut FaceSet, pictures: &mut Pictures, options: &Options) -> (Vec<Page>, bool) {
    let paper = options.paper;
    let width = (paper.width - 2.0 * MARGIN).max(72.0);
    let top = MARGIN;
    let bottom = (paper.height - MARGIN).max(top + 72.0);
    let mut pages: Vec<Page> = Vec::new();
    let mut cut = false;
    for doc in docs {
        if pages.len() >= MAX_PAGES {
            cut = true;
            break;
        }
        pictures.start_doc();
        let left = MAX_PAGES.saturating_sub(pages.len()) as f32;
        let mut ctx = Ctx { faces, pictures, doc, page_height: bottom - top, budget: left * (bottom - top), cut: false };
        let mut slabs = header(&mut ctx, doc, width);
        lay_blocks(&mut ctx, &doc.blocks, width, 0, &mut slabs);
        deal(slabs, &mut pages, top, bottom);
        cut |= ctx.cut;
    }
    cut |= pages.len() > MAX_PAGES;
    pages.truncate(MAX_PAGES);
    if !options.page_label.is_empty() {
        let count = pages.len();
        for (n, page) in pages.iter_mut().enumerate() {
            let label = options.page_label.replace("{n}", &(n + 1).to_string()).replace("{m}", &count.to_string());
            let line = text_line(faces, &[Span::plain(label)], Style::Regular, 8.0, MUTED);
            let x = paper.width - MARGIN - line.width;
            let y = paper.height - MARGIN / 2.0;
            page.ops.extend(line.ops(x, y, paper.height));
        }
    }
    (pages, cut)
}

/// `slabs` onto pages from a new page on.
fn deal(slabs: Vec<Slab>, pages: &mut Vec<Page>, top: f32, bottom: f32) {
    pages.push(Page::default());
    let mut y = top;
    let keeps: Vec<f32> = (0..slabs.len())
        .map(|i| {
            let keep = slabs.get(i).is_some_and(|s| s.keep);
            // What follows a kept slab: the gaps before the next content, and that content.
            // Only for a kept slab: counting the gaps after every slab would be quadratic.
            if !keep {
                return 0.0;
            }
            let rest = slabs.get(i + 1..).unwrap_or_default();
            let gaps: f32 = rest.iter().take_while(|s| s.space).map(|s| s.height).sum();
            rest.iter().find(|s| !s.space).map_or(0.0, |s| gaps + s.height)
        })
        .collect();
    for (i, slab) in slabs.into_iter().enumerate() {
        if pages.len() > MAX_PAGES {
            return;
        }
        if slab.space {
            if y > top && y + slab.height <= bottom {
                if let Some(page) = pages.last_mut() {
                    page.ops.extend(slab.ops.into_iter().map(|op| op.moved(MARGIN, y)));
                }
                y += slab.height;
            } else if y > top {
                pages.push(Page::default());
                y = top;
            }
            continue;
        }
        let next = keeps.get(i).copied().unwrap_or(0.0);
        if y > top && (y + slab.height > bottom || (slab.keep && y + slab.height + next > bottom)) {
            pages.push(Page::default());
            y = top;
        }
        if let Some(page) = pages.last_mut() {
            page.ops.extend(slab.ops.into_iter().map(|op| op.moved(MARGIN, y)));
        }
        y += slab.height;
    }
}

/// The heading and the label lines over a document, and the line under them.
fn header(ctx: &mut Ctx, doc: &Doc, width: f32) -> Vec<Slab> {
    let mut out = Vec::new();
    if !doc.title.trim().is_empty() {
        let spans = [Span::plain(doc.title.trim())];
        out.extend(paragraph(ctx, &spans, &Para { style: Style::Bold, size: 15.0, width, ..Para::default() }));
        out.push(Slab::gap(6.0));
    }
    let label_width = doc
        .fields
        .iter()
        .map(|(label, _)| text_line(ctx.faces, &[Span::plain(label.as_str())], Style::Bold, 9.5, MUTED).width)
        .fold(0.0, f32::max)
        .min(width / 3.0);
    for (label, value) in &doc.fields {
        let label_line = text_line(ctx.faces, &[Span::plain(label.as_str())], Style::Bold, 9.5, MUTED);
        let indent = if label_width > 0.0 { label_width + 10.0 } else { 0.0 };
        // A label wider than the room kept for labels goes on lines of its own, above its value.
        let own_lines = label_line.width > label_width;
        if own_lines {
            out.extend(paragraph(
                ctx,
                &[Span::plain(label.as_str())],
                &Para { style: Style::Bold, size: 9.5, width, color: MUTED, ..Para::default() },
            ));
        }
        let lines = paragraph(ctx, &[Span::plain(value.as_str())], &Para { size: 9.5, width: width - indent, ..Para::default() });
        for (n, mut line) in lines.into_iter().enumerate() {
            line.ops = line.ops.into_iter().map(|op| op.moved(indent, 0.0)).collect();
            if n == 0 && !own_lines {
                let baseline =
                    line.ops.iter().find_map(|op| if let Op::Text { line, .. } = op { Some(*line) } else { None }).unwrap_or(line.height * 0.8);
                line.ops.extend(label_line.ops(0.0, baseline, line.height));
            }
            out.push(line);
        }
    }
    out.push(Slab::gap(6.0));
    out.push(Slab {
        height: 1.0,
        ops: vec![Op::Line { x1: 0.0, y1: 0.5, x2: width, y2: 0.5, width: 1.0, color: TEXT, style: LineStyle::Solid }],
        ..Slab::default()
    });
    out.push(Slab::gap(14.0));
    out
}

/// How a paragraph is set.
#[derive(Clone)]
struct Para {
    style: Style,
    size: f32,
    width: f32,
    align: Align,
    /// Line height as a factor of the size, or points.
    line_height: Option<mailcraft_html::LineHeight>,
    pre: bool,
    color: Rgb,
    /// Room on the left, before the text: a list's, a quote's.
    indent: f32,
}

impl Default for Para {
    fn default() -> Para {
        Para { style: Style::Regular, size: BASE, width: 400.0, align: Align::Left, line_height: None, pre: false, color: TEXT, indent: 0.0 }
    }
}

/// A run of glyphs in one face, size and look.
#[derive(Clone, Debug)]
struct Run {
    face: usize,
    size: f32,
    glyphs: Vec<u16>,
    text: String,
    width: f32,
    color: Rgb,
    background: Option<Rgb>,
    underline: bool,
    strike: bool,
    italic: bool,
    fake_bold: bool,
    link: Option<Arc<str>>,
    ascent: f32,
    descent: f32,
    /// How far it is raised above the line (superscript), or below 0 lowered, in hundredths of
    /// the size of the text beside it.
    rise: i8,
}

impl Run {
    /// Whether `other`, right after this run on a line, is drawn as more of it.
    fn looks_like(&self, other: &Run) -> bool {
        self.face == other.face
            && self.size == other.size
            && self.color == other.color
            && self.background == other.background
            && self.underline == other.underline
            && self.strike == other.strike
            && self.italic == other.italic
            && self.fake_bold == other.fake_bold
            && self.link == other.link
            && self.ascent == other.ascent
            && self.descent == other.descent
            && self.rise == other.rise
    }
}

/// How much of its size a capital letter or a digit takes above the baseline: raised text is not
/// pushed out of the top of its line.
const CAPITAL: f32 = 0.72;

/// What a line may be broken between: a word, a space, a line break.
#[derive(Clone, Debug, Default)]
struct Atom {
    runs: Vec<Run>,
    width: f32,
    space: bool,
    newline: bool,
}

/// A line of runs, laid out from x = 0.
#[derive(Clone, Debug, Default)]
struct TextLine {
    runs: Vec<(f32, Run)>,
    width: f32,
}

impl TextLine {
    /// The line with each run that looks like the one before it joined to it: a line of words
    /// in one face is drawn as one piece of text, not as a piece for each word.
    fn merged(self) -> TextLine {
        let mut runs: Vec<(f32, Run)> = Vec::with_capacity(self.runs.len());
        for (x, run) in self.runs {
            if let Some((_, last)) = runs.last_mut()
                && last.looks_like(&run)
            {
                last.glyphs.extend_from_slice(&run.glyphs);
                last.text.push_str(&run.text);
                last.width += run.width;
                continue;
            }
            runs.push((x, run));
        }
        TextLine { runs, width: self.width }
    }

    /// The runs as ops with the baseline at `y`, from `x`, in a line from 0 to `height` (which
    /// raised text keeps to).
    fn ops(&self, x: f32, y: f32, height: f32) -> Vec<Op> {
        let mut ops = Vec::new();
        let line = y;
        // The text on the line a raised one stands beside: the last before it, else the first after.
        let mut beside = self.runs.iter().map(|(_, r)| r).find(|r| r.rise == 0);
        for (rx, run) in &self.runs {
            let x0 = x + rx;
            if run.rise == 0 {
                beside = Some(run);
            }
            // (Alone on its line, it is raised from nothing.)
            let y =
                beside.filter(|_| run.rise != 0).map_or(line, |b| (line - f32::from(run.rise) / 100.0 * b.size).min(height).max(run.size * CAPITAL));
            // A highlight and an underline that the text beside it has go on through it.
            let filled = beside.filter(|b| b.background == run.background).map_or((y, run), |b| (line, b));
            if let Some(bg) = run.background {
                let (y, r) = filled;
                ops.push(Op::Rect { x: x0, y: y - r.ascent, w: run.width, h: r.ascent - r.descent, color: bg });
            }
            if !run.glyphs.is_empty() {
                ops.push(Op::Text {
                    x: x0,
                    y,
                    line,
                    face: run.face,
                    size: run.size,
                    glyphs: run.glyphs.clone(),
                    text: run.text.clone(),
                    color: run.color,
                    italic: run.italic,
                    fake_bold: run.fake_bold,
                });
            }
            let thick = (run.size * 0.06).max(0.5);
            if run.underline {
                let uy = beside.filter(|b| b.underline).map_or(y + run.size * 0.12, |b| line + b.size * 0.12);
                ops.push(Op::Line { x1: x0, y1: uy, x2: x0 + run.width, y2: uy, width: thick, color: run.color, style: LineStyle::Solid });
            }
            if run.strike {
                let sy = y - run.size * 0.3;
                ops.push(Op::Line { x1: x0, y1: sy, x2: x0 + run.width, y2: sy, width: thick, color: run.color, style: LineStyle::Solid });
            }
            if let Some(url) = &run.link {
                ops.push(Op::Link { x: x0, y: y - run.ascent, w: run.width, h: run.ascent - run.descent, url: url.clone() });
            }
        }
        ops
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF
        | 0x20000..=0x2FFFD | 0x30000..=0x3FFFD)
}

/// Text that shows nothing and is left out: soft hyphens, zero-width marks, direction marks.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{34f}')
}

/// The style of a span in a paragraph set as `para`.
fn span_style(span: &Span, para: &Para) -> Style {
    if span.code || para.pre || para.style == Style::Mono {
        Style::Mono
    } else if span.bold || para.style == Style::Bold {
        Style::Bold
    } else {
        Style::Regular
    }
}

#[cfg(test)]
thread_local! {
    /// How many atoms this thread has made, for the tests that bound it.
    pub(crate) static ATOMS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where atoms go as they are made: `each` takes one and says whether to go on.
struct Sink<F: FnMut(Atom) -> bool> {
    each: F,
    done: bool,
    /// Whether the last atom given was a space or a line break (or none was given yet).
    after_gap: bool,
}

impl<F: FnMut(Atom) -> bool> Sink<F> {
    fn give(&mut self, atom: &mut Atom) {
        if atom.runs.is_empty() {
            return;
        }
        let atom = std::mem::take(atom);
        if self.done {
            return;
        }
        #[cfg(test)]
        ATOMS_MADE.with(|n| n.set(n.get() + 1));
        self.after_gap = atom.space || atom.newline;
        if !(self.each)(atom) {
            self.done = true;
        }
    }
}

/// The spans as atoms (words, spaces and line breaks), handed to `each` one at a time until it
/// returns false, so that no more of a paragraph is made than is laid out. In preformatted text a
/// run of spaces and tabs is one atom, and a tab is the spaces to the next column of eight.
fn each_atom(faces: &mut FaceSet, spans: &[Span], para: &Para, each: impl FnMut(Atom) -> bool) {
    let mut sink = Sink { each, done: false, after_gap: true };
    let mut word = Atom::default();
    // Spaces not yet given: preformatted text's run of them.
    let mut gap = Atom::default();
    // The column of preformatted text, for its tabs.
    let mut column = 0usize;
    for span in spans {
        if sink.done {
            return;
        }
        // A word goes on across spans (`foo<b>bar</b>` is one word): its next span starts a run
        // of its own, for its style, but not an atom.
        let mut fresh = true;
        let style = span_style(span, para);
        let size = span.size.map_or(para.size, |px| (f32::from(px) * PX).clamp(5.0, 48.0));
        let (asc, desc) = faces.extent(style);
        let color = span.color.unwrap_or(if span.link.is_some() { LINK } else { para.color });
        // One address for every run of the span, however many there are.
        let link: Option<Arc<str>> = span
            .link
            .as_deref()
            .filter(|u| mailcraft_html::is_safe_url(u) && !u.trim_start().to_ascii_lowercase().starts_with("cid:"))
            .map(Arc::from);
        let make_run = |face: usize, fake_bold: bool| Run {
            face,
            size,
            glyphs: Vec::new(),
            text: String::new(),
            width: 0.0,
            color,
            background: span.background,
            underline: span.underline || (span.link.is_some() && span.color.is_none()),
            strike: span.strike,
            italic: span.italic,
            fake_bold,
            link: link.clone(),
            ascent: asc * size,
            descent: desc * size,
            rise: span.rise,
        };
        for c in span.text.chars() {
            if sink.done {
                return;
            }
            let newline = c == '\n' || c == '\u{2028}' || c == '\u{2029}';
            let repeat = if para.pre && c == '\t' { 8 - column % 8 } else { 1 };
            if is_invisible(c) {
                if c == '\u{200b}' {
                    sink.give(&mut word);
                }
                continue;
            }
            // Only what takes a column moves the next tab stop: not a character never drawn.
            column = if newline { 0 } else { column.saturating_add(repeat) };
            if newline {
                sink.give(&mut word);
                sink.give(&mut gap);
                sink.give(&mut Atom { newline: true, runs: vec![make_run(0, false)], ..Atom::default() });
                continue;
            }
            let (c, is_space) = match c {
                '\t' | ' ' => (' ', true),
                '\u{a0}' => (' ', false),
                c if c.is_whitespace() => (' ', true),
                c if c.is_control() => continue,
                c => (c, false),
            };
            if is_space {
                sink.give(&mut word);
                if !para.pre && sink.after_gap {
                    continue;
                }
            } else {
                sink.give(&mut gap);
            }
            let cjk = is_cjk(c);
            if cjk {
                sink.give(&mut word);
            }
            let placed = faces.place(c, style);
            // The missing glyph stands for every character no face has: what it stands for is
            // said where it is drawn (`ActualText`), never in the face's own map.
            let said = if placed.gid == 0 { String::new() } else { c.to_string() };
            let gid = faces.used.get_mut(placed.face).map_or(0, |u| u.use_glyph(placed.gid, &said));
            let advance = placed.advance * size;
            let atom = if is_space { &mut gap } else { &mut word };
            atom.space = is_space;
            let fits = !fresh && atom.runs.last().is_some_and(|r| r.face == placed.face && r.fake_bold == placed.fake_bold && r.size == size);
            if !fits {
                atom.runs.push(make_run(placed.face, placed.fake_bold));
            }
            fresh = false;
            if let Some(run) = atom.runs.last_mut() {
                for _ in 0..repeat {
                    run.glyphs.push(gid);
                    run.text.push(c);
                }
                run.width += advance * repeat as f32;
            }
            atom.width += advance * repeat as f32;
            if is_space && !para.pre {
                sink.give(&mut gap);
            } else if cjk {
                sink.give(&mut word);
            }
        }
        // Spaces end with the span; a word goes on into the next one.
        sink.give(&mut gap);
    }
    sink.give(&mut word);
    sink.give(&mut gap);
}

/// An atom too wide for a line, cut into pieces that fit `width`, character by character.
fn split_atom(atom: Atom, width: f32) -> Vec<Atom> {
    let mut out = Vec::new();
    let mut piece = Atom::default();
    for run in atom.runs {
        // A run of its own for the piece, for its colour and the rest of its style.
        let mut fresh = true;
        let per = if run.glyphs.is_empty() { 0.0 } else { run.width / run.glyphs.len() as f32 };
        let chars: Vec<char> = run.text.chars().collect();
        for (i, gid) in run.glyphs.iter().enumerate() {
            if piece.width + per > width && piece.width > 0.0 {
                out.push(std::mem::take(&mut piece));
            }
            let fits = !fresh && piece.runs.last().is_some_and(|r| r.face == run.face && r.size == run.size);
            if !fits {
                piece.runs.push(Run { glyphs: Vec::new(), text: String::new(), width: 0.0, ..run.clone() });
            }
            fresh = false;
            if let Some(r) = piece.runs.last_mut() {
                r.glyphs.push(*gid);
                if let Some(c) = chars.get(i) {
                    r.text.push(*c);
                }
                r.width += per;
            }
            piece.width += per;
        }
    }
    if !piece.runs.is_empty() {
        out.push(piece);
    }
    out
}

/// Atoms broken into lines of at most `width`, given one at a time; each line is in `lines` as soon
/// as it is finished. Preformatted text (`pre`) keeps the spaces a line starts with: its
/// indentation.
struct Breaker {
    width: f32,
    pre: bool,
    line: TextLine,
    lines: Vec<TextLine>,
    ended_by_break: bool,
}

impl Breaker {
    fn new(width: f32, pre: bool) -> Breaker {
        Breaker { width, pre, line: TextLine::default(), lines: Vec::new(), ended_by_break: false }
    }

    fn finish(&mut self) {
        let line = &mut self.line;
        while line.runs.last().is_some_and(|(_, r)| !r.text.is_empty() && r.text.chars().all(|c| c == ' ')) {
            if let Some((_, r)) = line.runs.pop() {
                line.width -= r.width;
            }
        }
        // Spaces a line starts with (preformatted text's indentation) are where its text starts,
        // not glyphs drawn before it.
        let lead = line.runs.iter().take_while(|(_, r)| !r.text.is_empty() && r.text.chars().all(|c| c == ' ')).count();
        line.runs.drain(..lead);
        self.lines.push(std::mem::take(line).merged());
    }

    fn add(&mut self, atom: Atom) {
        for run in atom.runs {
            let w = run.width;
            self.line.runs.push((self.line.width, run));
            self.line.width += w;
        }
    }

    /// Preformatted text's indentation (a line of nothing but spaces so far) narrowed so that a
    /// word `w` wide still starts on the line: as much of it as leaves room for the word, none
    /// when the word is as wide as the line.
    fn fit_indent(&mut self, w: f32) {
        if !self.pre || self.line.runs.is_empty() || self.line.width + w <= self.width {
            return;
        }
        if !self.line.runs.iter().all(|(_, r)| r.text.chars().all(|c| c == ' ')) {
            return;
        }
        let keep = (self.width - w).max(0.0);
        let runs = std::mem::take(&mut self.line.runs);
        self.line.width = 0.0;
        for (_, mut run) in runs {
            let per = if run.glyphs.is_empty() { 0.0 } else { run.width / run.glyphs.len() as f32 };
            if self.line.width + run.width > keep {
                let n = if per > 0.0 { ((keep - self.line.width) / per).floor().max(0.0) as usize } else { 0 };
                run.glyphs.truncate(n);
                // The run is spaces, a byte each.
                run.text = " ".repeat(run.glyphs.len());
                run.width = per * run.glyphs.len() as f32;
            }
            if run.glyphs.is_empty() {
                break;
            }
            let rw = run.width;
            self.line.runs.push((self.line.width, run));
            self.line.width += rw;
        }
    }

    /// An atom onto the current line, or a new one when it doesn't fit.
    fn place(&mut self, atom: Atom) {
        if self.line.width + atom.width > self.width && self.line.width > 0.0 && !atom.space {
            self.finish();
        }
        self.add(atom);
    }

    fn push(&mut self, atom: Atom) {
        if atom.newline {
            if self.line.runs.is_empty()
                && let Some(run) = atom.runs.first()
            {
                self.line.runs.push((0.0, Run { glyphs: Vec::new(), text: String::new(), width: 0.0, ..run.clone() }));
            }
            self.finish();
            self.ended_by_break = true;
            return;
        }
        self.ended_by_break = false;
        if atom.space && self.line.runs.is_empty() && !self.pre {
            return;
        }
        if !atom.space {
            self.fit_indent(atom.width);
        }
        if atom.width > self.width && !atom.space {
            if self.line.width > 0.0 {
                self.finish();
            }
            for piece in split_atom(atom, self.width) {
                // A single character wider than the line is a line of its own.
                if piece.width > self.width {
                    if self.line.width > 0.0 {
                        self.finish();
                    }
                    self.add(piece);
                    self.finish();
                } else {
                    self.place(piece);
                }
            }
            return;
        }
        self.place(atom);
    }

    /// The last line, if anything is on it or a line break ended the one before.
    fn end(&mut self) {
        if !self.line.runs.is_empty() || self.ended_by_break {
            self.finish();
        }
        self.ended_by_break = false;
    }
}

/// One line of text, not broken.
fn text_line(faces: &mut FaceSet, spans: &[Span], style: Style, size: f32, color: Rgb) -> TextLine {
    let para = Para { style, size, color, ..Para::default() };
    let mut line = TextLine::default();
    each_atom(faces, spans, &para, |atom| {
        for run in atom.runs {
            let w = run.width;
            line.runs.push((line.width, run));
            line.width += w;
        }
        true
    });
    line
}

/// A paragraph as slabs, a line each. Its atoms are made and broken into lines as they are laid
/// out, and no further than the pages left can show.
fn paragraph(ctx: &mut Ctx, spans: &[Span], para: &Para) -> Vec<Slab> {
    let width = (para.width - para.indent).max(12.0);
    let (asc, desc) = ctx.faces.extent(para.style);
    let budget = ctx.budget;
    let mut breaker = Breaker::new(width, para.pre);
    let mut out = Vec::new();
    let mut laid = 0.0;
    let mut cut = false;
    // The lines finished so far as slabs: false once the paragraph is taller than every page left.
    let mut lay = |breaker: &mut Breaker, out: &mut Vec<Slab>| -> bool {
        for line in breaker.lines.drain(..) {
            if laid > budget {
                cut = true;
                return false;
            }
            let ascent = line.runs.iter().map(|(_, r)| r.ascent).fold(asc * para.size, f32::max);
            let descent = line.runs.iter().map(|(_, r)| r.descent).fold(desc * para.size, f32::min);
            let size = line.runs.iter().map(|(_, r)| r.size).fold(para.size, f32::max);
            let height = para.line_height.map_or(size * 1.3, |lh| lh.of(size)).max(ascent - descent);
            let baseline = (height - (ascent - descent)) / 2.0 + ascent;
            let x = para.indent
                + match para.align {
                    Align::Left => 0.0,
                    Align::Center => ((width - line.width) / 2.0).max(0.0),
                    Align::Right => (width - line.width).max(0.0),
                };
            laid += height;
            out.push(Slab { height, ops: line.ops(x, baseline, height), baseline: Some(baseline), ..Slab::default() });
        }
        true
    };
    let mut more = true;
    each_atom(ctx.faces, spans, para, |atom| {
        breaker.push(atom);
        more = lay(&mut breaker, &mut out);
        more
    });
    if more {
        breaker.end();
        lay(&mut breaker, &mut out);
    }
    ctx.cut |= cut;
    out
}

/// The size and style of a block's text.
fn block_text(kind: &BlockKind) -> (f32, Style) {
    match kind {
        BlockKind::Heading(level) => {
            let scale = match level {
                1 => 1.6,
                2 => 1.35,
                3 => 1.17,
                4 => 1.0,
                5 => 0.9,
                _ => 0.85,
            };
            (BASE * scale, Style::Bold)
        }
        BlockKind::Preformatted => (BASE * 0.9, Style::Mono),
        _ => (BASE, Style::Regular),
    }
}

/// `blocks` as slabs into `out`, `width` wide from x = 0.
fn lay_blocks(ctx: &mut Ctx, blocks: &[Block], width: f32, depth: usize, out: &mut Vec<Slab>) {
    let mut i = 0;
    while let Some(block) = blocks.get(i) {
        if i > 0 {
            let (size, _) = block_text(&block.kind);
            let gap = if block.gap > 0 { f32::from(block.gap) * PX } else { f32::from(block.space.min(3)) * size * 0.8 };
            if gap > 0.0 {
                let mut slab = Slab::gap(gap);
                let shared = blocks.get(i - 1).map_or(0, |b| b.quote).min(block.quote).min(8);
                for level in 0..shared {
                    let x = f32::from(level) * 12.0 + 3.0;
                    slab.ops.push(Op::Line { x1: x, y1: 0.0, x2: x, y2: gap, width: 1.5, color: QUOTE_BAR, style: LineStyle::Solid });
                }
                out.push(slab);
            }
        }
        let quote = f32::from(block.quote.min(8)) * 12.0;
        let left = (f32::from(block.inset[0]) * PX).min(width / 3.0) + quote;
        let right = (f32::from(block.inset[1]) * PX).min(width / 3.0);
        let inner = (width - left - right).max(24.0);
        let start = out.len();
        match &block.kind {
            BlockKind::Image { .. } => {
                let mut row = vec![block];
                while let Some(next) = blocks.get(i + 1).filter(|b| b.beside && matches!(b.kind, BlockKind::Image { .. })) {
                    row.push(next);
                    i += 1;
                }
                pictures_row(ctx, &row, inner, out);
            }
            BlockKind::Rule => {
                let w = f32::from(block.line.width.max(1)) * PX;
                let color = block.line.color.unwrap_or(RULE);
                let h = w + 8.0;
                out.push(Slab {
                    height: h,
                    // Never past the room it is given, however narrow (a rule in a column of 1 %).
                    ops: vec![Op::Line {
                        x1: 0.0,
                        y1: h / 2.0,
                        x2: (width - left - right).max(0.0),
                        y2: h / 2.0,
                        width: w,
                        color,
                        style: block.line.style,
                    }],
                    ..Slab::default()
                });
            }
            BlockKind::Table(table) => {
                if depth >= MAX_DEPTH {
                    for cell in table.rows.iter().flat_map(|r| &r.cells) {
                        lay_blocks(ctx, &cell.blocks, inner, depth + 1, out);
                    }
                } else {
                    lay_table(ctx, table, block.align, inner, depth, out);
                }
            }
            kind => {
                let (size, style) = block_text(kind);
                let (indent, marker) = match kind {
                    BlockKind::ListItem { marker, depth } => (18.0 * f32::from(depth.saturating_add(1).min(8)), Some((marker, *depth))),
                    _ => (0.0, None),
                };
                let para = Para {
                    style,
                    size,
                    width: inner,
                    align: block.align,
                    line_height: block.line_height,
                    pre: matches!(kind, BlockKind::Preformatted),
                    color: TEXT,
                    indent,
                };
                let mut lines = paragraph(ctx, &block.spans, &para);
                if lines.is_empty() && marker.is_some() {
                    lines.push(Slab { height: size * 1.3, ..Slab::default() });
                }
                if let (Some((marker, level)), Some(first)) = (marker, lines.first_mut()) {
                    let label = match marker {
                        Marker::Bullet => ["•", "◦", "▪"].get(usize::from(level % 3)).copied().unwrap_or("•").to_string(),
                        Marker::Number(n) => format!("{n}."),
                        Marker::Label(l) => l.chars().take(12).collect(),
                        Marker::None => String::new(),
                    };
                    if !label.is_empty() {
                        let line = text_line(ctx.faces, &[Span::plain(label)], Style::Regular, size, TEXT);
                        let baseline = first.baseline.unwrap_or(first.height * 0.78);
                        first.ops.extend(line.ops((indent - 5.0 - line.width).max(0.0), baseline, first.height));
                    }
                }
                if let BlockKind::Heading(_) = kind
                    && let Some(last) = lines.last_mut()
                {
                    last.keep = true;
                }
                out.extend(lines);
            }
        }
        let mut laid = 0.0;
        for slab in out.iter_mut().skip(start) {
            laid += slab.height;
            if slab.space {
                continue;
            }
            slab.ops = std::mem::take(&mut slab.ops).into_iter().map(|op| op.moved(left, 0.0)).collect();
            for level in 0..block.quote.min(8) {
                let x = f32::from(level) * 12.0 + 3.0;
                slab.ops.push(Op::Line { x1: x, y1: 0.0, x2: x, y2: slab.height, width: 1.5, color: QUOTE_BAR, style: LineStyle::Solid });
            }
        }
        if depth == 0 {
            ctx.budget -= laid;
            if ctx.budget < 0.0 {
                ctx.cut = true;
                return;
            }
        }
        i += 1;
    }
}

/// The bytes of the picture a block shows, when the message carries them.
fn picture_bytes<'a>(doc: &'a Doc, block: &'a Block) -> Option<&'a [u8]> {
    let BlockKind::Image { src, data, .. } = &block.kind else { return None };
    if let Some(picture) = data {
        return Some(picture.0.as_slice());
    }
    doc.pictures.get(src.trim()).map(|b| b.as_slice())
}

/// Pictures side by side on a line, wrapping when it is full; one that can't be printed shows its
/// alternative text.
fn pictures_row(ctx: &mut Ctx, row: &[&Block], width: f32, out: &mut Vec<Slab>) {
    // A picture as its width, height and drawing; or the lines of a missing one's alternative
    // text, each a slab of its own so that a long text breaks across pages.
    let mut placed: Vec<Result<(f32, f32, Vec<Op>), Vec<Slab>>> = Vec::new();
    for block in row {
        let BlockKind::Image { width: w_attr, height: h_attr, link, .. } = &block.kind else { continue };
        let pad = block.image_padding.unwrap_or_default();
        let (pl, pr, pt, pb) = (f32::from(pad.left) * PX, f32::from(pad.right) * PX, f32::from(pad.top) * PX, f32::from(pad.bottom) * PX);
        let picture = picture_bytes(ctx.doc, block).and_then(|bytes| ctx.pictures.add(bytes));
        let Some((index, pw, ph)) = picture else {
            let alt: Vec<Span> = block.spans.iter().filter(|s| !s.text.trim().is_empty()).cloned().collect();
            if !alt.is_empty() {
                let para = Para { width, color: MUTED, ..Para::default() };
                placed.push(Err(paragraph(ctx, &alt, &para)));
            }
            continue;
        };
        let (iw, ih) = (pw as f32 * PX, ph as f32 * PX);
        let (mut w, mut h) = match (w_attr, h_attr) {
            (Some(w), Some(h)) => (f32::from(*w) * PX, f32::from(*h) * PX),
            (Some(w), None) => (f32::from(*w) * PX, f32::from(*w) * PX * ih / iw.max(0.01)),
            (None, Some(h)) => (f32::from(*h) * PX * iw / ih.max(0.01), f32::from(*h) * PX),
            (None, None) => (iw, ih),
        };
        let room = (width - pl - pr).max(12.0);
        if w > room {
            h *= room / w;
            w = room;
        }
        let tall = (ctx.page_height - pt - pb).max(12.0);
        if h > tall {
            w *= tall / h;
            h = tall;
        }
        if w <= 0.0 || h <= 0.0 || !w.is_finite() || !h.is_finite() {
            continue;
        }
        let mut ops = vec![Op::Image { index, x: pl, y: pt, w, h }];
        if let Some(url) = link.as_deref().filter(|u| mailcraft_html::is_safe_url(u)) {
            ops.push(Op::Link { x: pl, y: pt, w, h, url: Arc::from(url) });
        }
        placed.push(Ok((w + pl + pr, h + pt + pb, ops)));
    }
    let align = row.first().map_or(Align::Left, |b| b.align);
    let mut line: Vec<(f32, f32, Vec<Op>)> = Vec::new();
    let emit = |line: &mut Vec<(f32, f32, Vec<Op>)>, out: &mut Vec<Slab>| {
        if line.is_empty() {
            return;
        }
        let total: f32 = line.iter().map(|p| p.0).sum();
        let height = line.iter().map(|p| p.1).fold(0.0, f32::max);
        let mut x = match align {
            Align::Left => 0.0,
            Align::Center => ((width - total) / 2.0).max(0.0),
            Align::Right => (width - total).max(0.0),
        };
        let mut ops = Vec::new();
        for (w, h, item) in line.drain(..) {
            ops.extend(item.into_iter().map(|op| op.moved(x, height - h)));
            x += w;
        }
        out.push(Slab { height, ops, ..Slab::default() });
    };
    for item in placed {
        let item = match item {
            Ok(item) => item,
            Err(lines) => {
                emit(&mut line, out);
                out.extend(lines);
                continue;
            }
        };
        let used: f32 = line.iter().map(|p| p.0).sum();
        if used + item.0 > width + 0.5 && !line.is_empty() {
            emit(&mut line, out);
        }
        line.push(item);
    }
    emit(&mut line, out);
}

/// The narrowest and widest a run of blocks wants to be: its longest word or picture, and its
/// longest line unbroken.
fn measure(ctx: &mut Ctx, blocks: &[Block], depth: usize) -> (f32, f32) {
    let mut min: f32 = 0.0;
    let mut max: f32 = 0.0;
    let mut row = 0.0;
    for block in blocks {
        let inset = (f32::from(block.inset[0]) + f32::from(block.inset[1])) * PX + f32::from(block.quote.min(8)) * 12.0;
        let (lo, hi) = match &block.kind {
            BlockKind::Image { width, height, .. } => {
                let w = match (width, picture_bytes(ctx.doc, block).and_then(|b| ctx.pictures.add(b))) {
                    (Some(w), _) => f32::from(*w) * PX,
                    (None, Some((_, pw, ph))) => height.map_or(pw as f32 * PX, |h| f32::from(h) * PX * pw as f32 / (ph as f32).max(1.0)),
                    (None, None) => 0.0,
                };
                (w, w)
            }
            BlockKind::Rule => (0.0, 0.0),
            BlockKind::Table(table) if depth < MAX_DEPTH => {
                let (lo, hi) = measure_table(ctx, table, depth + 1);
                match table.width {
                    Some(Length::Px(px)) => {
                        let w = f32::from(px) * PX;
                        (lo.max(w.min(lo.max(1.0) * 4.0)), w.max(lo))
                    }
                    _ => (lo, hi),
                }
            }
            BlockKind::Table(_) => (0.0, 0.0),
            kind => {
                let (size, style) = block_text(kind);
                let para = Para { style, size, pre: matches!(kind, BlockKind::Preformatted), ..Para::default() };
                let indent = if let BlockKind::ListItem { depth, .. } = kind { 18.0 * f32::from(depth.saturating_add(1).min(8)) } else { 0.0 };
                let mut lo: f32 = 0.0;
                let mut line: f32 = 0.0;
                let mut hi: f32 = 0.0;
                each_atom(ctx.faces, &block.spans, &para, |atom| {
                    if atom.newline {
                        hi = hi.max(line);
                        line = 0.0;
                    } else {
                        if !atom.space {
                            lo = lo.max(atom.width);
                        }
                        line += atom.width;
                    }
                    true
                });
                hi = hi.max(line);
                (lo + indent, hi + indent)
            }
        };
        if block.beside {
            row += hi;
            max = max.max(row);
        } else {
            row = hi;
            max = max.max(hi + inset);
        }
        min = min.max(lo.min(240.0) + inset);
    }
    (min, max)
}

/// A table's grid: for each row, each cell with the column it starts in.
fn grid(table: &Table) -> Vec<Vec<(usize, usize, &Cell)>> {
    let columns = usize::from(table.columns).clamp(1, MAX_COLUMNS);
    let mut taken: Vec<usize> = vec![0; columns];
    let mut rows = Vec::new();
    for row in &table.rows {
        let mut cells = Vec::new();
        let mut col = 0;
        for cell in &row.cells {
            while taken.get(col).is_some_and(|t| *t > 0) {
                col += 1;
            }
            if col >= columns {
                break;
            }
            let span = usize::from(cell.colspan.max(1)).min(columns - col);
            for t in taken.iter_mut().skip(col).take(span) {
                *t = usize::from(cell.rowspan.max(1));
            }
            cells.push((col, span, cell));
            col += span;
        }
        for t in taken.iter_mut() {
            *t = t.saturating_sub(1);
        }
        rows.push(cells);
    }
    rows
}

fn padding(table: &Table, cell: &Cell) -> [f32; 4] {
    let mut pad = given_padding(table, cell);
    pad[2] += f32::from(cell.room_below) * PX;
    pad
}

/// [`padding`] without the room of spacer rows at the cell's foot.
fn given_padding(table: &Table, cell: &Cell) -> [f32; 4] {
    match cell.padding {
        Some(p) => [f32::from(p.top) * PX, f32::from(p.right) * PX, f32::from(p.bottom) * PX, f32::from(p.left) * PX],
        None if table.border || cell.border.any() => [2.5, 3.5, 2.5, 3.5],
        None => [1.0, 1.5, 1.0, 1.5],
    }
}

fn spacing(table: &Table) -> f32 {
    table.spacing.map_or(if table.border { 1.5 } else { 0.0 }, |s| f32::from(s) * PX)
}

/// The spacing of `table` with `n` columns laid out `width` wide: as asked, or less when the gaps
/// would leave its columns less than 6 points each.
fn fitted_spacing(table: &Table, n: usize, width: f32) -> f32 {
    let n = n.max(1) as f32;
    spacing(table).min(((width - n * 6.0) / (n + 1.0)).max(0.0))
}

/// The width column `c` wants: its widest, or the width its cells ask for, never under its narrowest.
fn wanted(c: &(f32, f32, Option<f32>)) -> f32 {
    c.2.map_or(c.1, |w| w.max(c.0))
}

/// The narrowest and widest each column wants to be.
fn columns(ctx: &mut Ctx, table: &Table, depth: usize) -> Vec<(f32, f32, Option<f32>)> {
    let count = usize::from(table.columns).clamp(1, MAX_COLUMNS);
    let mut cols = vec![(0.0f32, 0.0f32, None::<f32>); count];
    let grid = grid(table);
    let mut spanned = Vec::new();
    for row in &grid {
        for (col, span, cell) in row {
            let pad = padding(table, cell);
            let (lo, hi) = if cell.header { measure(ctx, &emboldened(&cell.blocks), depth) } else { measure(ctx, &cell.blocks, depth) };
            let (lo, hi) = (lo + pad[1] + pad[3], hi + pad[1] + pad[3]);
            if *span == 1 {
                if let Some(c) = cols.get_mut(*col) {
                    c.0 = c.0.max(lo);
                    c.1 = c.1.max(hi);
                    if let Some(Length::Px(px)) = cell.width {
                        let w = f32::from(px) * PX;
                        c.2 = Some(c.2.map_or(w, |o: f32| o.max(w)));
                    }
                }
            } else {
                spanned.push((*col, *span, lo, hi));
            }
        }
    }
    for (col, span, lo, hi) in spanned {
        let range = col..col + span;
        let (have_lo, have_hi) = cols.get(range.clone()).map_or((0.0, 0.0), |c| c.iter().fold((0.0, 0.0), |a, x| (a.0 + x.0, a.1 + x.1)));
        let n = span as f32;
        for c in cols.iter_mut().skip(col).take(span) {
            if lo > have_lo {
                c.0 += (lo - have_lo) / n;
            }
            if hi > have_hi {
                c.1 += (hi - have_hi) / n;
            }
        }
    }
    for c in cols.iter_mut() {
        if let Some(fixed) = c.2 {
            c.1 = c.1.max(fixed.max(c.0));
        }
        c.1 = c.1.max(c.0);
    }
    cols
}

fn measure_table(ctx: &mut Ctx, table: &Table, depth: usize) -> (f32, f32) {
    let cols = columns(ctx, table, depth);
    let gaps = spacing(table) * (cols.len() as f32 + 1.0);
    let lo: f32 = cols.iter().map(|c| c.0).sum::<f32>() + gaps;
    let hi: f32 = cols.iter().map(wanted).sum::<f32>() + gaps;
    (lo, hi.max(lo))
}

/// The width of each column for a table `width` wide (or less, when it wants less).
fn column_widths(ctx: &mut Ctx, table: &Table, width: f32, depth: usize) -> (Vec<f32>, f32) {
    let cols = columns(ctx, table, depth);
    let gaps = fitted_spacing(table, cols.len(), width) * (cols.len() as f32 + 1.0);
    // The narrowest a column is laid out: 6 points, or its share of a table narrower than that.
    let room = (width - gaps).max(cols.len() as f32 * 6.0f32.min(width / cols.len().max(1) as f32));
    let asked = match table.width {
        Some(Length::Px(px)) => Some((f32::from(px) * PX - gaps).min(room)),
        Some(Length::Percent(p)) => Some(room * f32::from(p.min(100)) / 100.0),
        None => None,
    };
    let lo: f32 = cols.iter().map(|c| c.0).sum();
    let hi: f32 = cols.iter().map(wanted).sum();
    let target = asked.unwrap_or(hi.min(room)).max(lo.min(room));
    let widths: Vec<f32> = if target >= hi && hi > 0.0 {
        cols.iter().map(|c| wanted(c) * target / hi).collect()
    } else if target >= lo && hi > lo {
        let k = (target - lo) / (hi - lo);
        cols.iter().map(|c| c.0 + (wanted(c) - c.0) * k).collect()
    } else if lo > 0.0 {
        cols.iter().map(|c| c.0 * target / lo).collect()
    } else {
        vec![target / cols.len().max(1) as f32; cols.len()]
    };
    let pcts = percents(table, cols.len());
    let widths = if pcts.iter().any(Option::is_some) { with_percents(&cols, &pcts, target) } else { widths };
    let total = widths.iter().sum::<f32>() + gaps;
    (widths, total)
}

/// The share of the table each column asks for, from its cells of one column (`width="25%"`).
fn percents(table: &Table, count: usize) -> Vec<Option<f32>> {
    let mut out = vec![None; count];
    for row in grid(table) {
        for (col, span, cell) in row {
            if let (1, Some(Length::Percent(p)), Some(slot)) = (span, cell.width, out.get_mut(col)) {
                let p = f32::from(p.min(100)) / 100.0;
                *slot = Some(slot.map_or(p, |o: f32| o.max(p)));
            }
        }
    }
    out
}

/// Column widths for a table `target` wide where some columns ask for a share of it: each of
/// those gets its share (never less than its longest word), the others what is left by what they
/// want, and a table of shares alone is stretched to its width. The shares together are at most
/// the whole width; and when the columns still come to more than `target` (their longest words,
/// a share of all of it beside other columns), every column is scaled down to fit, its words
/// then broken where they must be.
fn with_percents(cols: &[(f32, f32, Option<f32>)], pcts: &[Option<f32>], target: f32) -> Vec<f32> {
    let asked: f32 = pcts.iter().flatten().sum();
    let scale = if asked > 1.0 { 1.0 / asked } else { 1.0 };
    // A share never leaves less than the narrowest a cell is laid out at (6 points inside its
    // padding): a rule or a picture in a column of 1 % would run past it.
    let mut widths: Vec<f32> = cols.iter().zip(pcts).map(|(c, p)| p.map_or(0.0, |p| (target * p * scale).max(c.0 + 6.0))).collect();
    let used: f32 = widths.iter().sum();
    let rest: Vec<usize> = pcts.iter().enumerate().filter(|(_, p)| p.is_none()).map(|(i, _)| i).collect();
    if rest.is_empty() {
        if used > 0.0 && used < target {
            widths.iter_mut().for_each(|w| *w *= target / used);
        }
    } else {
        let lo: f32 = rest.iter().filter_map(|i| cols.get(*i)).map(|c| c.0).sum();
        let hi: f32 = rest.iter().filter_map(|i| cols.get(*i)).map(|c| c.2.unwrap_or(c.1)).sum();
        let room = (target - used).max(lo);
        let unasked = rest.len().max(1) as f32;
        for i in rest {
            let (Some(c), Some(w)) = (cols.get(i), widths.get_mut(i)) else { continue };
            let want = c.2.unwrap_or(c.1);
            *w = if hi > 0.0 { (want * room / hi).max(c.0) } else { room / unasked };
        }
    }
    let total: f32 = widths.iter().sum();
    if total > target && total > 0.0 {
        // What is over the longest words goes first; only when those alone don't fit is every
        // column made narrower alike.
        let mins: Vec<f32> = widths.iter().zip(cols).map(|(w, c)| w.min(c.0)).collect();
        let least: f32 = mins.iter().sum();
        if least <= target && total > least {
            let k = (total - target) / (total - least);
            widths.iter_mut().zip(&mins).for_each(|(w, m)| *w -= (*w - m) * k);
        } else {
            widths.iter_mut().for_each(|w| *w *= target / total);
        }
    }
    widths
}

/// `blocks` with all their text bold: a header cell's.
fn emboldened(blocks: &[Block]) -> Vec<Block> {
    blocks
        .iter()
        .map(|b| {
            let mut b = b.clone();
            for span in &mut b.spans {
                span.bold = true;
            }
            b
        })
        .collect()
}

/// The lines a cell draws on its sides (top, right, bottom, left), as width and colour.
fn cell_lines(table: &Table, cell: &Cell) -> [Option<(f32, Rgb, LineStyle)>; 4] {
    let sides = [cell.border.top, cell.border.right, cell.border.bottom, cell.border.left];
    let mut out = [None; 4];
    for (i, slot) in out.iter_mut().enumerate() {
        let line: Line = cell.lines.get(i).copied().unwrap_or_default();
        if line.is_set() {
            *slot = Some((f32::from(line.width) * PX, line.color.unwrap_or(RULE), line.style));
        } else if table.border || sides.get(i).copied().unwrap_or(false) {
            *slot = Some((0.75, RULE, LineStyle::Solid));
        }
    }
    out
}

/// A table as slabs, a row each; a row taller than a page is laid out cell after cell instead.
fn lay_table(ctx: &mut Ctx, table: &Table, align: Align, width: f32, depth: usize, out: &mut Vec<Slab>) {
    let (widths, total) = column_widths(ctx, table, width, depth);
    let gap = fitted_spacing(table, widths.len(), width);
    let x0 = match align {
        Align::Left => 0.0,
        Align::Center => ((width - total) / 2.0).max(0.0),
        Align::Right => (width - total).max(0.0),
    };
    let starts: Vec<f32> = widths
        .iter()
        .scan(x0 + gap, |x, w| {
            let at = *x;
            *x += w + gap;
            Some(at)
        })
        .collect();
    let grid = grid(table);
    let rows = grid.len();
    let (mut seen, mut laid) = (out.len(), 0.0);
    for (r, row) in grid.iter().enumerate() {
        // A table at the top level stops where the pages left end, as a paragraph does: what is
        // laid of it so far is charged once the table is done, by the caller.
        laid += out.iter().skip(seen).map(|s| s.height).sum::<f32>();
        seen = out.len();
        if depth == 0 && laid > ctx.budget {
            ctx.cut = true;
            break;
        }
        let mut cells: Vec<(f32, f32, [f32; 4], Vec<Slab>, &Cell)> = Vec::new();
        for (col, span, cell) in row {
            let x = starts.get(*col).copied().unwrap_or(x0);
            let w = widths.iter().skip(*col).take(*span).sum::<f32>() + gap * (*span as f32 - 1.0);
            let mut pad = padding(table, cell);
            // Padding wider than the column leaves its content 6 points: the sides shrink to fit.
            let (sides, room) = (pad[1] + pad[3], (w - 6.0).max(0.0));
            if sides > room {
                pad[1] *= room / sides;
                pad[3] *= room / sides;
            }
            let mut slabs = Vec::new();
            let bold;
            let blocks = if cell.header {
                bold = emboldened(&cell.blocks);
                &bold
            } else {
                &cell.blocks
            };
            // A picture in a cell is no taller than a page holds under the row's spacing and padding.
            let page_height = ctx.page_height;
            ctx.page_height = (page_height - 2.0 * gap - pad[0] - pad[2]).max(12.0);
            lay_blocks(ctx, blocks, (w - pad[1] - pad[3]).max(6.0), depth + 1, &mut slabs);
            ctx.page_height = page_height;
            let mut slabs: Vec<Slab> = slabs.into_iter().skip_while(|s| s.space).collect();
            while slabs.last().is_some_and(|s| s.space) {
                slabs.pop();
            }
            cells.push((x, w, pad, slabs, cell));
        }
        let content = |c: &(f32, f32, [f32; 4], Vec<Slab>, &Cell)| c.3.iter().map(|s| s.height).sum::<f32>() + c.2[0] + c.2[2];
        let height = cells.iter().map(content).fold(0.0, f32::max);
        let top = if r == 0 { gap } else { 0.0 };
        let bottom = gap;
        // A row taller than a page is cut into pieces, each cell between its own lines, and each
        // piece is drawn as the row is: its cells where they are, with their frames and colours.
        let pieces = if height + top + bottom > ctx.page_height {
            let (pieces, left_out) = cut_row(cells, ctx.page_height - top - bottom);
            ctx.cut |= left_out;
            pieces
        } else {
            vec![(height, cells)]
        };
        let count = pieces.len();
        for (n, (height, cells)) in pieces.into_iter().enumerate() {
            let (first, last) = (n == 0, n + 1 == count);
            let top = if first { top } else { 0.0 };
            let slab_h = height + top + bottom;
            let mut ops = Vec::new();
            if let Some(bg) = table.background {
                ops.push(Op::Rect { x: x0, y: 0.0, w: total, h: slab_h, color: bg });
            }
            for (x, w, pad, slabs, cell) in cells {
                let ch = slabs.iter().map(|s| s.height).sum::<f32>() + pad[0] + pad[2];
                if let Some(bg) = cell.background {
                    ops.push(Op::Rect { x, y: top, w, h: height, color: bg });
                }
                let shift = match cell.valign {
                    _ if count > 1 => 0.0,
                    Some(VAlign::Middle) => (height - ch) / 2.0,
                    Some(VAlign::Bottom) => height - ch,
                    _ => 0.0,
                };
                let mut y = top + pad[0] + shift.max(0.0);
                for slab in slabs {
                    ops.extend(slab.ops.into_iter().map(|op| op.moved(x + pad[3], y)));
                    y += slab.height;
                }
                let lines = cell_lines(table, cell);
                let (l, t, rr, b) = (x, top, x + w, top + height);
                let edges = [(l, t, rr, t), (rr, t, rr, b), (l, b, rr, b), (l, t, l, b)];
                for (side, (line, (x1, y1, x2, y2))) in lines.iter().zip(edges).enumerate() {
                    // A row cut across pages has its top on the first piece and its foot on the last.
                    if (side == 0 && !first) || (side == 2 && !last) {
                        continue;
                    }
                    if let Some((lw, color, style)) = line {
                        ops.push(Op::Line { x1, y1, x2, y2, width: *lw, color: *color, style: *style });
                    }
                }
            }
            outline(table, &mut ops, (x0, x0 + total, slab_h), (r == 0 && first, r + 1 == rows && last));
            out.push(Slab { height: slab_h, ops, ..Slab::default() });
        }
    }
}

/// A cell laid out in a row: where it starts, how wide it is, its padding, its pieces, the cell.
type Laid<'a> = (f32, f32, [f32; 4], Vec<Slab>, &'a Cell);

/// A row's cells cut into pieces no taller than `room`, each cell at its own lines: every piece
/// takes what of each cell fits under the last one's, and at least one piece of each cell that
/// has some left. Each piece's height comes with it, and whether some of a cell was left out
/// at [`MAX_PAGES`] pieces.
fn cut_row(cells: Vec<Laid<'_>>, room: f32) -> (Vec<(f32, Vec<Laid<'_>>)>, bool) {
    let mut rest: Vec<(f32, f32, [f32; 4], std::collections::VecDeque<Slab>, &Cell)> =
        cells.into_iter().map(|(x, w, pad, slabs, cell)| (x, w, pad, slabs.into(), cell)).collect();
    let mut pieces = Vec::new();
    loop {
        let mut piece = Vec::new();
        let mut height: f32 = 0.0;
        for (x, w, pad, slabs, cell) in rest.iter_mut() {
            let avail = (room - pad[0] - pad[2]).max(1.0);
            let mut taken = Vec::new();
            let mut used = 0.0;
            while let Some(next) = slabs.front() {
                if used > 0.0 && used + next.height > avail {
                    break;
                }
                used += next.height;
                taken.extend(slabs.pop_front());
            }
            height = height.max(used + pad[0] + pad[2]);
            piece.push((*x, *w, *pad, taken, *cell));
        }
        pieces.push((height, piece));
        let done = rest.iter().all(|c| c.3.is_empty());
        if done || pieces.len() >= MAX_PAGES {
            return (pieces, !done);
        }
    }
}

/// The lines a table with an outline draws round a row's slab `x1`..`x2`, `h` tall: its sides,
/// its top over the first and its foot under the last.
fn outline(table: &Table, ops: &mut Vec<Op>, (x1, x2, h): (f32, f32, f32), (first, last): (bool, bool)) {
    if !table.outline {
        return;
    }
    let lines = table.lines;
    let get = |i: usize| -> (f32, Rgb, LineStyle) {
        let l = lines.get(i).copied().unwrap_or_default();
        if l.is_set() { (f32::from(l.width) * PX, l.color.unwrap_or(RULE), l.style) } else { (0.75, RULE, LineStyle::Solid) }
    };
    if first {
        let (w, c, s) = get(0);
        ops.push(Op::Line { x1, y1: 0.0, x2, y2: 0.0, width: w, color: c, style: s });
    }
    let (w, c, s) = get(1);
    ops.push(Op::Line { x1: x2, y1: 0.0, x2, y2: h, width: w, color: c, style: s });
    let (w, c, s) = get(3);
    ops.push(Op::Line { x1, y1: 0.0, x2: x1, y2: h, width: w, color: c, style: s });
    if last {
        let (w, c, s) = get(2);
        ops.push(Op::Line { x1, y1: h, x2, y2: h, width: w, color: c, style: s });
    }
}
