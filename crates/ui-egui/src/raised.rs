// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Superscript and subscript: text raised above, or lowered below, the line it stands in.
//!
//! egui sets each section of a row by the bottom of its own line box (`TextFormat::valign`), so a
//! smaller text hangs lower than the text beside it, and it has no way to say "raised by so much".
//! But where a section's text stands follows from the height of its line box and the side of the
//! row that box is held to: with the row laid out once, both can be worked out so that the text
//! comes to stand exactly where it should, whatever else is in the row ([`place`]). The box never
//! becomes taller than the row, so no line changes its height and nothing else moves.

use std::ops::Range;
use std::sync::Arc;

use egui::epaint::text::{FontsView, Glyph};
use egui::text::{LayoutJob, LayoutSection, TextFormat};
use egui::{Align, Color32, Galley, Painter, Pos2, Rect, Stroke, pos2, vec2};
use mailcraft_model::rich::Raised;

/// How much of its font's size a capital letter or a digit takes above the baseline, with a little
/// to spare: a raised text is not pushed out of the top of its row.
const CAPITAL: f32 = 0.72;

/// How far a superscript or subscript of a message being written is raised ([`place`]), as one of a
/// message being read is.
pub fn rise(raised: Option<Raised>) -> i8 {
    match raised {
        Some(Raised::Super) => 33,
        Some(Raised::Sub) => -20,
        None => 0,
    }
}

/// What goes on through a raised text from the text beside it: a highlight and an underline, where
/// that text has them, from the galley's origin. egui would draw them round the raised text alone, a
/// step away from its neighbour's.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// (The row each is on, first.)
    fills: Vec<(usize, Rect, Color32)>,
    lines: Vec<(usize, [Pos2; 2], Stroke)>,
}

impl Marks {
    /// The highlights, to paint before the galley at `at`.
    pub fn paint_under(&self, painter: &Painter, at: Pos2) {
        for (_, rect, color) in &self.fills {
            painter.rect_filled(rect.translate(at.to_vec2()), 0.0, *color);
        }
    }

    /// The underlines, to paint after the galley at `at`.
    pub fn paint_over(&self, painter: &Painter, at: Pos2) {
        for (_, ends, stroke) in &self.lines {
            painter.line_segment(ends.map(|p| p + at.to_vec2()), *stroke);
        }
    }

    /// Move those of each row right by that row's shift, as its text was (a paragraph aligned after
    /// it was laid out).
    pub fn shift(&mut self, shifts: &[f32]) {
        let by = |row: &usize| vec2(shifts.get(*row).copied().unwrap_or(0.0), 0.0);
        for (row, rect, _) in &mut self.fills {
            *rect = rect.translate(by(row));
        }
        for (row, ends, _) in &mut self.lines {
            *ends = ends.map(|p| p + by(row));
        }
    }
}

/// The text a raised one stands beside: what it is raised from.
#[derive(Clone, Copy)]
struct Beside {
    baseline: f32,
    size: f32,
    top: f32,
    bottom: f32,
    background: Color32,
    underlined: bool,
}

/// The characters of one section on one row.
struct Part {
    section: usize,
    glyphs: Range<usize>,
}

/// A raised section from its character `from` on: its format there, when it is another than it had.
struct Placed {
    section: usize,
    from: usize,
    format: Option<TextFormat>,
}

/// Where the baseline of `glyph`'s font is in its row (the glyph itself may come from another face
/// than its font's first, with a place of its own).
fn baseline(glyph: &Glyph) -> f32 {
    glyph.pos.y - glyph.font_face_ascent - 0.5 * (glyph.font_height - glyph.font_face_height) + glyph.font_ascent
}

/// Where the sections of a job end, in characters, and how far each is raised ([`split`]).
pub struct Pieces {
    ends: Vec<usize>,
    rises: Vec<i8>,
}

/// Set the raised and lowered text of `job`, cut into `pieces` by [`split`], where it belongs.
/// `galley` is that job laid out: laid out before it was cut, letters that are kerned with one
/// another across a cut would be elsewhere. With `marks`, a highlight and an underline that the
/// text beside it has too are taken out of the job and put there, to be painted in one with that text's.
///
/// The text beside it is the last ordinary one before it on its row, else the first after it. A row
/// with none, or one that is as tall as it is for the raised text alone, is left as it is.
pub fn place(job: &mut LayoutJob, Pieces { ends, rises }: &Pieces, galley: &Galley, mut marks: Option<&mut Marks>) {
    let rise_of = |section: usize| rises.get(section).copied().unwrap_or(0);
    let mut placed: Vec<Placed> = Vec::new();
    // The first character of the row, and the section the reading has got to.
    let (mut start, mut section) = (0usize, 0usize);
    for (n, row) in galley.rows.iter().enumerate() {
        let glyphs = &row.glyphs;
        let mut parts: Vec<Part> = Vec::new();
        let mut at = 0;
        while at < glyphs.len() {
            while ends.get(section).is_some_and(|end| *end <= start + at) {
                section += 1;
            }
            let Some(end) = ends.get(section) else { return };
            let stop = (end - start).min(glyphs.len());
            parts.push(Part { section, glyphs: at..stop });
            at = stop;
        }
        if parts.iter().any(|part| rise_of(part.section) != 0) {
            let height = row.height();
            let mut held = 0.0f32;
            // What each part stands beside: the last ordinary text before it.
            let mut before: Vec<Option<Beside>> = Vec::with_capacity(parts.len());
            let (mut last, mut first) = (None, None);
            for part in &parts {
                if rise_of(part.section) == 0
                    && let (Some(glyph), Some(section)) = (glyphs.get(part.glyphs.start), job.sections.get(part.section))
                {
                    held = held.max(glyph.line_height);
                    // (A picture's place in a line of the composer is a character nobody sees.)
                    if section.format.color != Color32::TRANSPARENT {
                        let top = glyph.pos.y - glyph.font_ascent;
                        last = Some(Beside {
                            baseline: baseline(glyph),
                            size: section.format.font_id.size,
                            top,
                            bottom: top + glyph.line_height,
                            background: section.format.background,
                            underlined: !section.format.underline.is_empty(),
                        });
                        first = first.or(last);
                    }
                }
                before.push(last);
            }
            for (part, beside) in parts.iter().zip(before) {
                let rise = rise_of(part.section);
                if rise == 0 {
                    continue;
                }
                let own = job.sections.get(part.section).map(|section| &section.format);
                let set = match (beside.or(first), own, glyphs.get(part.glyphs.clone())) {
                    (Some(beside), Some(own), Some(drawn)) if held + 1.0 > height => drawn.first().map(|glyph| {
                        let mut format = set_at(own, glyph, beside.baseline - f32::from(rise) / 100.0 * beside.size, height);
                        if let Some(marks) = marks.as_deref_mut() {
                            let x = drawn.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |x, g| (x.0.min(g.pos.x), x.1.max(g.max_x())));
                            go_on(&mut format, &beside, (row.pos.x + x.0, row.pos.x + x.1), (n, row.pos.y), marks);
                        }
                        format
                    }),
                    _ => None,
                };
                placed.push(Placed { section: part.section, from: start + part.glyphs.start, format: set });
            }
        }
        start += glyphs.len() + usize::from(row.ends_with_newline);
    }
    rebuild(job, ends, &placed);
}

/// Cut the sections of `job` where its text changes from raised to not, or to another rise: egui
/// makes one section of neighbours that look the same, and a superscript as small as the text round
/// it does. `rises` has the pieces of the text in turn: how many characters, and how far they are
/// raised (below 0: lowered), in hundredths of the size of the text beside them; 0 for ordinary
/// text. `None`, and `job` as it was, when nothing is raised.
pub fn split(job: &mut LayoutJob, rises: &[(usize, i8)]) -> Option<Pieces> {
    if rises.iter().all(|(_, rise)| *rise == 0) {
        return None;
    }
    let mut pieces = rises.iter().copied().filter(|(chars, _)| *chars > 0);
    // What is left of the piece being read, and its rise.
    let (mut left, mut rise) = pieces.next().unwrap_or((usize::MAX, 0));
    let sections = std::mem::take(&mut job.sections);
    let mut out: Vec<LayoutSection> = Vec::with_capacity(sections.len() + 4);
    let (mut ends, mut own) = (Vec::with_capacity(sections.len() + 4), Vec::with_capacity(sections.len() + 4));
    let mut chars = 0usize;
    for mut section in sections {
        let from = section.byte_range.start;
        let text = job.text.get(from.0..section.byte_range.end.0).unwrap_or_default();
        for (at, _) in text.char_indices() {
            if left == 0 {
                let (next, next_rise) = pieces.next().unwrap_or((usize::MAX, 0));
                if next_rise != rise && from + at > section.byte_range.start {
                    let mut head = section.clone();
                    head.byte_range.end = from + at;
                    out.push(head);
                    ends.push(chars);
                    own.push(rise);
                    section.byte_range.start = from + at;
                    section.leading_space = 0.0;
                }
                (left, rise) = (next, next_rise);
            }
            left -= 1;
            chars += 1;
        }
        out.push(section);
        ends.push(chars);
        own.push(rise);
    }
    job.sections = out;
    Some(Pieces { ends, rises: own })
}

/// `format` with the line box that puts `glyph`'s baseline at `y` of a row `height` tall.
fn set_at(format: &TextFormat, glyph: &Glyph, y: f32, height: f32) -> TextFormat {
    let (ascent, font) = (glyph.font_ascent, glyph.font_height);
    let y = y.min(height).max(format.font_id.size * CAPITAL);
    // The text stands in the middle of its box, and the box at the top or at the bottom of the
    // row: whichever leaves the box no taller than the row.
    let (valign, line) = if y <= ascent + (height - font) / 2.0 {
        (Align::TOP, 2.0 * (y - ascent) + font)
    } else {
        (Align::BOTTOM, 2.0 * (ascent + height - y) - font)
    };
    TextFormat { valign, line_height: Some(line.min(height).max(1.0)), ..format.clone() }
}

/// Take the highlight and the underline that go on from the text `beside` out of `format`, into `marks`.
fn go_on(format: &mut TextFormat, beside: &Beside, (left, right): (f32, f32), (n, row): (usize, f32), marks: &mut Marks) {
    if format.background != Color32::TRANSPARENT && format.background == beside.background {
        // (egui draws a highlight that much larger than the text.)
        let rect = Rect::from_min_max(pos2(left, row + beside.top), pos2(right, row + beside.bottom)).expand(format.expand_bg);
        marks.fills.push((n, rect, format.background));
        format.background = Color32::TRANSPARENT;
    }
    if !format.underline.is_empty() && beside.underlined {
        let y = row + beside.bottom;
        marks.lines.push((n, [pos2(left, y), pos2(right, y)], format.underline));
        format.underline = Stroke::NONE;
    }
}

/// `job` with each of its raised sections in the parts `placed` says, one for each row it is on.
fn rebuild(job: &mut LayoutJob, ends: &[usize], placed: &[Placed]) {
    let mut placed = placed.iter().peekable();
    let sections = std::mem::take(&mut job.sections);
    let mut out: Vec<LayoutSection> = Vec::with_capacity(sections.len() + 4);
    for (n, mut section) in sections.into_iter().enumerate() {
        let format = section.format.clone();
        // The character the part being gathered starts at.
        let mut start = n.checked_sub(1).and_then(|before| ends.get(before)).copied().unwrap_or(0);
        let mut first = true;
        while let Some(part) = placed.next_if(|part| part.section == n) {
            if !std::mem::take(&mut first) {
                // The part before ends where this one starts.
                let from = section.byte_range.start;
                let text = job.text.get(from.0..section.byte_range.end.0).unwrap_or_default();
                if let Some((at, _)) = text.char_indices().nth(part.from.saturating_sub(start)) {
                    let mut head = section.clone();
                    head.byte_range.end = from + at;
                    out.push(head);
                    section.byte_range.start = from + at;
                    section.leading_space = 0.0;
                    start = part.from;
                }
            }
            section.format = part.format.clone().unwrap_or_else(|| format.clone());
        }
        out.push(section);
    }
    job.sections = out;
}

/// `galley`, a job cut into `pieces` laid out, with its raised text where it belongs ([`place`]).
pub fn lay_again(fonts: &mut FontsView<'_>, galley: &Galley, pieces: &Pieces, marks: Option<&mut Marks>) -> Arc<Galley> {
    let mut job = (*galley.job).clone();
    place(&mut job, pieces, galley, marks);
    fonts.layout_job(job)
}
