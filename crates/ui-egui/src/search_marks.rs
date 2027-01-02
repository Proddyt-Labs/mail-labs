// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The words of the search in view, tinted where the list and the reading pane show them, so the
//! owner sees at once why a message matched and where in it the words are (#2086).

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use egui::Color32;
use egui::text::{ByteIndex, LayoutJob, LayoutSection};
use mailcraft_model::search::Query;
use mailcraft_model::words;

/// What the search in view looks for in one part of a message (a bit of [`words`]: the subject,
/// the body): each run of words it must find there, folded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    runs: Vec<Vec<String>>,
}

impl Found {
    /// The runs of words `search` looks for in `field` ([`Query::found_words`]).
    pub(crate) fn of(search: &str, field: u8) -> Found {
        let query = Query::parse(search);
        Found { runs: query.found_words(field).into_iter().map(<[String]>::to_vec).collect() }
    }

    /// [`Found::of`], parsed once for as long as the search stays the same, not for every row in
    /// every frame.
    pub(crate) fn kept(ctx: &egui::Context, search: &str, field: u8) -> Arc<Found> {
        let slot = egui::Id::unique(("search_marks", field));
        if let Some((kept, found)) = ctx.data(|d| d.get_temp::<(String, Arc<Found>)>(slot))
            && kept == search
        {
            return found;
        }
        let found = Arc::new(Found::of(search, field));
        ctx.data_mut(|d| d.insert_temp(slot, (search.to_string(), found.clone())));
        found
    }

    /// What the search in view of `app` looks for in `field`; none while no search is in view, or
    /// when it looks for no words there (`is:unread`, `subject:` for the body).
    pub(crate) fn in_view(app: &crate::MailApp, ctx: &egui::Context, field: u8) -> Option<Arc<Found>> {
        let search = &app.session.view.search;
        (!search.trim().is_empty()).then(|| Found::kept(ctx, search, field)).filter(|f| !f.is_empty())
    }

    /// [`Found::in_text`] in `part` of `text` alone, where `text` names them: the subject's words
    /// in a cell that writes more around it (`[Draft]`, a count), which is never searched.
    pub(crate) fn in_part(&self, text: &str, part: Range<usize>) -> Vec<Range<usize>> {
        let from = part.start;
        text.get(part).map(|t| self.in_text(t).into_iter().map(|r| r.start + from..r.end + from).collect()).unwrap_or_default()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Where in `text` they are, in bytes: in order, never overlapping, at most
    /// [`words::MAX_FOUND`].
    pub(crate) fn in_text(&self, text: &str) -> Vec<Range<usize>> {
        let mut all: Vec<Range<usize>> = self.runs.iter().flat_map(|run| words::found_in(text, run)).collect();
        all.sort_by_key(|r| (r.start, r.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(all.len());
        for r in all {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        merged.truncate(words::MAX_FOUND);
        merged
    }

    /// Where they are in each of `texts` (a key, what stands between it and the text before as the
    /// text is copied, and the text), in characters, found in all of them read one after another:
    /// a run of words a message's paragraphs split in two (`"budget review"` across a paragraph's
    /// end) is tinted where each part is, as search found it there, and a word a long paragraph
    /// was cut inside (nothing between) stays one word. Texts with nothing found are left out.
    pub(crate) fn in_texts<'a>(&self, texts: impl Iterator<Item = (usize, String, &'a str)>) -> HashMap<usize, Vec<Range<usize>>> {
        // The texts joined as they are copied, and where each starts in that.
        let mut whole = String::new();
        let mut starts: Vec<(usize, usize, &str)> = Vec::new();
        for (key, between, text) in texts {
            if !whole.is_empty() {
                whole.push_str(&between);
            }
            starts.push((key, whole.len(), text));
            whole.push_str(text);
        }
        let mut out = HashMap::new();
        let found = self.in_text(&whole);
        if found.is_empty() {
            return out;
        }
        for (key, from, text) in starts {
            let to = from.saturating_add(text.len());
            let mine: Vec<Range<usize>> = found
                .iter()
                .filter(|r| r.start < to && from < r.end)
                .map(|r| r.start.max(from).saturating_sub(from)..r.end.min(to).saturating_sub(from))
                .filter(|r| !r.is_empty())
                .collect();
            if !mine.is_empty() {
                out.insert(key, in_chars(text, mine));
            }
        }
        out
    }
}

/// `ranges` of bytes in `text` (in order) as ranges of characters.
fn in_chars(text: &str, ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    if ranges.is_empty() {
        return ranges;
    }
    // Each byte offset the ranges name, as a character index (one pass over the text).
    let mut out = Vec::with_capacity(ranges.len());
    let mut chars = 0usize;
    let mut bytes = text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).peekable();
    let mut at = |offset: usize| {
        while bytes.next_if(|b| *b < offset).is_some() {
            chars += 1;
        }
        chars
    };
    for r in ranges {
        let start = at(r.start);
        let end = at(r.end);
        out.push(start..end);
    }
    out
}

/// `job` with `fill` behind the bytes `marks` names ([`Found::in_text`] of its text): its sections
/// split where a mark begins or ends, nothing else changed, so it lays out as it did.
pub(crate) fn tint(job: &mut LayoutJob, marks: &[Range<usize>], fill: Color32) {
    if marks.is_empty() {
        return;
    }
    let mut out: Vec<LayoutSection> = Vec::with_capacity(job.sections.len().saturating_add(marks.len().saturating_mul(2)));
    for section in job.sections.drain(..) {
        let end = section.byte_range.end.0;
        let mut at = section.byte_range.start.0;
        let mut lead = section.leading_space;
        for mark in marks {
            let (lo, hi) = (mark.start.max(at), mark.end.min(end));
            if lo >= hi {
                continue;
            }
            if lo > at {
                out.push(LayoutSection { leading_space: lead, byte_range: ByteIndex(at)..ByteIndex(lo), format: section.format.clone() });
                lead = 0.0;
            }
            let mut format = section.format.clone();
            format.background = fill;
            out.push(LayoutSection { leading_space: lead, byte_range: ByteIndex(lo)..ByteIndex(hi), format });
            lead = 0.0;
            at = hi;
        }
        if at < end || out.last().is_none_or(|last| last.byte_range.end.0 < end) {
            out.push(LayoutSection { leading_space: lead, byte_range: ByteIndex(at)..ByteIndex(end), format: section.format });
        }
    }
    job.sections = out;
}

/// Tint `ranges` (characters, sorted, as [`Found::in_texts`] gives them) inside a laid-out text's
/// galley, as egui puts a selection there: after the backgrounds the message gives its spans, so a
/// word on a coloured background is still seen to be found, and before the letters. A selection
/// already in the galley stays over the tint: each is put at the row's first letter, in front of
/// what was put there before.
pub(crate) fn tint_galley(galley: &mut Arc<egui::Galley>, ranges: &[Range<usize>], fill: Color32) {
    let Some(last) = ranges.last().map(|r| r.end) else { return };
    let galley = Arc::make_mut(galley);
    let mut index = 0usize;
    for placed in &mut galley.rows {
        let glyphs = placed.row.glyphs.len();
        let spans: Vec<(f32, f32)> = ranges
            .iter()
            .filter(|r| r.start < index.saturating_add(glyphs) && r.end > index)
            .filter_map(|r| {
                let mut span: Option<(f32, f32)> = None;
                for (i, g) in placed.row.glyphs.iter().enumerate() {
                    if r.contains(&index.saturating_add(i)) {
                        let (left, right) = (g.pos.x, g.pos.x + g.advance_width);
                        span = Some(span.map_or((left, right), |(l, r)| (l.min(left), r.max(right))));
                    }
                }
                span
            })
            .collect();
        if !spans.is_empty() {
            let row = Arc::make_mut(&mut placed.row);
            let height = row.size.y;
            let mesh = &mut row.visuals.mesh;
            for (left, right) in spans {
                let before = mesh.indices.len();
                mesh.add_colored_rect(egui::Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(right, height)), fill);
                let added = mesh.indices.split_off(before.min(mesh.indices.len()));
                let at = row.visuals.glyph_index_start.min(mesh.indices.len());
                mesh.indices.splice(at..at, added);
            }
            row.visuals.mesh_bounds = mesh.calc_bounds();
        }
        index = index.saturating_add(glyphs).saturating_add(usize::from(placed.ends_with_newline));
        if index >= last {
            break;
        }
    }
}
