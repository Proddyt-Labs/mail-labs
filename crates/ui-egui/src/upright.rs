// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Numbers and Latin words that read from the left inside text written from the right (#2909).
//!
//! egui 0.37 shapes each run of text in one font in the direction of its first letter, so in an
//! Arabic or Hebrew run a number or a Latin word comes out mirrored: 2026 as 6202, `2,800` as
//! `008,2`, a name `كشف 2026.pdf` as `fdp.6202 كشف`. Until the toolkit orders the runs of a line
//! itself (emilk/egui#8822, `mailcraft_html::ltr_runs`), such a part is handed to it already
//! turned round (and its brackets swapped, which the shaper swaps back), so that the shaper's
//! turn puts it the right way again. Which parts come out mirrored depends on the fonts (one that
//! has both the Arabic letters and the digits shapes them in one run; with a font for each, the
//! digits are a run of their own and come out right), so each section is laid out alone to see
//! (egui shapes it on its own): only a part that the toolkit drew mirrored is turned. When the toolkit gets it right itself, none is.
//!
//! What is copied is the text as it was written: [`job`] gives it back beside the job it lays out,
//! with where each character handed to egui comes from ([`Written`]).

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use egui::epaint::text::FontsView;
use egui::text::{LayoutJob, LayoutSection, TextWrapping};

/// The text as it was written, beside the one handed to egui with some of its parts turned round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    text: Arc<str>,
    /// For each character handed to egui, the one of `text` it is (by their order in each).
    from: Arc<[u32]>,
}

impl Written {
    /// The text as it was written.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// What characters `part` of the text handed to egui (by their order) are as written, in the
    /// order they were written: a copy of a selection gives this. A part of a number that was
    /// turned round is the same digits as are highlighted.
    pub fn part(&self, part: Range<usize>) -> String {
        let Some(from) = self.from.get(part.start.min(self.from.len())..part.end.min(self.from.len())) else { return String::new() };
        let mut at: Vec<u32> = from.to_vec();
        at.sort_unstable();
        let mut wanted = at.into_iter().peekable();
        let mut out = String::new();
        for (n, c) in self.text.chars().enumerate() {
            let Some(&next) = wanted.peek() else { break };
            if next as usize == n {
                out.push(c);
                wanted.next();
            }
        }
        out
    }
}

impl Written {
    /// Where `ranges` of the text as written (by characters, in order) are in the text handed to
    /// egui: the same, but for a part turned round, which is where it is drawn.
    pub fn shown(&self, ranges: &[Range<usize>]) -> Vec<Range<usize>> {
        let mut at_shown = vec![0usize; self.from.len()];
        for (shown, &written) in self.from.iter().enumerate() {
            if let Some(slot) = at_shown.get_mut(written as usize) {
                *slot = shown;
            }
        }
        let mut out: Vec<Range<usize>> = Vec::new();
        for range in ranges {
            let mut shown: Vec<usize> = at_shown.get(range.start.min(at_shown.len())..range.end.min(at_shown.len())).unwrap_or_default().to_vec();
            shown.sort_unstable();
            for n in shown {
                match out.last_mut() {
                    Some(last) if last.end == n => last.end = n + 1,
                    _ => out.push(n..n + 1),
                }
            }
        }
        out.sort_by_key(|r| (r.start, r.end));
        out
    }

    /// The stretches of the text as written that `part` of the text handed to egui shows, in
    /// their written order: one, unless `part` cuts through a part that was turned round.
    pub fn stretches(&self, part: Range<usize>) -> Vec<Range<usize>> {
        let mut at: Vec<usize> =
            self.from.get(part.start.min(self.from.len())..part.end.min(self.from.len())).unwrap_or_default().iter().map(|&n| n as usize).collect();
        at.sort_unstable();
        let mut stretches: Vec<Range<usize>> = Vec::new();
        for n in at {
            match stretches.last_mut() {
                Some(last) if last.end == n => last.end = n + 1,
                _ => stretches.push(n..n + 1),
            }
        }
        stretches
    }
}

/// `job` as it is to be handed to egui, the numbers and Latin words egui would draw mirrored turned
/// round, and the text as it was written when that differs (for a copy).
pub fn job(fonts: &mut FontsView<'_>, job: LayoutJob) -> (LayoutJob, Option<Written>) {
    if !mailcraft_html::has_right_to_left(&job.text) {
        return (job, None);
    }
    let runs = mailcraft_html::ltr_runs(&job.text);
    if runs.is_empty() {
        return (job, None);
    }
    let mut turned: Vec<Range<usize>> = Vec::new();
    // egui shapes each section on its own, so a section is laid out alone to see how it is drawn,
    // and a number in one section is never taken for the same number in another. What a section
    // draws is kept as the words of each of its rows (`drawn_rows`), and the line a piece is on is
    // counted as the pieces go by: the text is read once, however many numbers it holds.
    let mut section: Option<Section> = None;
    for run in runs {
        // A run is shaped in pieces where it crosses from one section to the next.
        let first_section = job.sections.partition_point(|s| s.byte_range.end.0 <= run.start);
        for (n, layout) in job.sections.iter().enumerate().skip(first_section).take_while(|(_, s)| s.byte_range.start.0 < run.end) {
            let range = layout.byte_range.start.0..layout.byte_range.end.0;
            let (from, to) = (run.start.max(range.start), run.end.min(range.end));
            if section.as_ref().is_none_or(|at| at.n != n) {
                section = Some(Section { n, rows: drawn_rows(fonts, &job, layout), at: range.start, line: 0, from_the_right: Vec::new() });
            }
            let Some(at) = section.as_mut() else { continue };
            // Each word of a Latin phrase on its own: a phrase turned whole would be wrapped in the
            // wrong order. Its words keep the order of the line (#483).
            for word in words(&job.text, from..to) {
                // The row the word is drawn on: one for each line break before it in its section.
                if job.break_on_newline {
                    at.line += job.text.get(at.at..word.start).map_or(0, |t| t.matches('\n').count());
                }
                at.at = word.start;
                let Some(piece) = job.text.get(word.clone()) else { continue };
                let Some(row) = at.rows.get(at.line) else { continue };
                // Mirrored: the row has it the other way round and nowhere as written. When it has
                // both (`12` and `21` in one line, each drawn as the other), the shaper went by
                // the line's first letter, as it does in a line in one font: from the right, all
                // of it.
                let written: String = piece.chars().filter(|&c| !is_mark(c)).collect();
                if written.chars().eq(written.chars().rev()) {
                    continue;
                }
                // A font draws `fi`, `fl` and `ff` as one glyph, which names only the `f`.
                let forms = [without_ligatures(&written), written];
                if !forms.iter().any(|form| row.contains(&form.chars().rev().collect::<String>())) {
                    continue;
                }
                if forms.iter().any(|form| row.contains(form)) && !at.line_from_the_right(&job.text, range.clone(), job.break_on_newline) {
                    continue;
                }
                turned.push(word);
            }
        }
    }
    if turned.is_empty() {
        return (job, None);
    }
    // The text handed over, and where each of its characters comes from in the text as written.
    let mut shown = String::with_capacity(job.text.len());
    let mut from: Vec<u32> = Vec::with_capacity(job.text.len());
    let mut chars = 0u32;
    let mut done = 0usize;
    for piece in &turned {
        for c in job.text.get(done..piece.start).unwrap_or_default().chars() {
            shown.push(c);
            from.push(chars);
            chars += 1;
        }
        let mut clusters: Vec<Vec<(u32, char)>> = Vec::new();
        for c in job.text.get(piece.clone()).unwrap_or_default().chars() {
            match clusters.last_mut() {
                Some(last) if is_mark(c) => last.push((chars, c)),
                _ => clusters.push(vec![(chars, mirrored(c))]),
            }
            chars += 1;
        }
        for (at, c) in clusters.into_iter().rev().flatten() {
            shown.push(c);
            from.push(at);
        }
        done = piece.end;
    }
    for c in job.text.get(done..).unwrap_or_default().chars() {
        shown.push(c);
        from.push(chars);
        chars += 1;
    }
    let written = Written { text: Arc::from(job.text.as_str()), from: Arc::from(from) };
    (LayoutJob { text: shown, ..job }, Some(written))
}

/// A section of a job as it is drawn, and where the pieces looked at in it have got to.
struct Section {
    n: usize,
    /// The words of each of its rows ([`drawn_rows`]).
    rows: Vec<HashSet<String>>,
    /// The byte the last piece began at, and the line it is on.
    at: usize,
    line: usize,
    /// Whether each line read so far begins with a letter written from the right.
    from_the_right: Vec<bool>,
}

impl Section {
    /// Whether the line the last piece is on (in `range` of `text`, the section's) begins with a
    /// letter written from the right. Each line is read once.
    fn line_from_the_right(&mut self, text: &str, range: Range<usize>, break_on_newline: bool) -> bool {
        if self.from_the_right.is_empty() {
            let section = text.get(range).unwrap_or_default();
            let lines: Vec<&str> = if break_on_newline { section.split('\n').collect() } else { vec![section] };
            let mut utf8 = [0u8; 4];
            self.from_the_right = lines
                .iter()
                .map(|line| line.chars().find(|c| c.is_alphabetic()).is_some_and(|c| mailcraft_html::has_right_to_left(c.encode_utf8(&mut utf8))))
                .collect();
        }
        self.from_the_right.get(self.line).copied().unwrap_or(false)
    }
}

/// The words of `range` of `text`: its stretches with no white space in them.
fn words(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut start: Option<usize> = None;
    for (at, c) in text.get(range.clone()).unwrap_or_default().char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(from)) => {
                words.push(range.start + from..range.start + at);
                start = None;
            }
            (false, None) => start = Some(at),
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push(range.start + from..range.end);
    }
    words
}

/// The rows `section` of `job` is drawn in when it is laid out alone with no wrapping (one for
/// each line), each as the words it shows ([`drawn_words`]), in the order the toolkit draws its
/// glyphs. Glyphs that take no room are left out: the marks over a letter (egui names each after
/// its letter) and the empty glyphs egui adds after a run shaped from the right (one for each
/// character after the run's first, in written order, which would read as the run the right way
/// round).
fn drawn_rows(fonts: &mut FontsView<'_>, job: &LayoutJob, section: &LayoutSection) -> Vec<HashSet<String>> {
    let text = job.text.get(section.byte_range.start.0..section.byte_range.end.0).unwrap_or_default();
    let mut probe = LayoutJob::single_section(text.to_string(), section.format.clone());
    probe.wrap = TextWrapping::no_max_width();
    probe.break_on_newline = job.break_on_newline;
    let galley = fonts.layout_job(probe);
    let rows = galley.rows.iter().map(|row| {
        let drawn: String = row.row.glyphs.iter().filter(|g| g.advance_width > 0.0).map(|g| g.chr).collect();
        drawn_words(&drawn)
    });
    rows.collect()
}

/// Every stretch of `row` a number or a Latin word can be drawn as, standing alone: each stretch
/// between white space and letters written from the right, and each part of one between other
/// marks (brackets, quotes, then any), each also without up to four of the marks at either end. A word is
/// drawn whole when it is one of these; never the end of a longer number or word. The row is read
/// once, and each of its characters goes into at most a few dozen of these.
fn drawn_words(row: &str) -> HashSet<String> {
    let mut words = HashSet::new();
    let chunks = row.split(|c: char| {
        let mut utf8 = [0u8; 4];
        c.is_whitespace() || mailcraft_html::has_right_to_left(c.encode_utf8(&mut utf8))
    });
    for chunk in chunks.filter(|chunk| !chunk.is_empty()) {
        add_trimmed(&mut words, chunk);
        // Its parts between marks a number does not keep (`)43(21`), and between any marks at all
        // (`fdp.6202`, a name's parts).
        for part in chunk.split(|c: char| !joins(c) && !in_a_number(c)).chain(chunk.split(|c: char| !joins(c))) {
            if !part.is_empty() && part.len() < chunk.len() {
                add_trimmed(&mut words, part);
            }
        }
    }
    words
}

/// `word` as a font that joins `fi`, `fl`, `ff`, `ffi` and `ffl` into one glyph names its glyphs:
/// each such glyph carries the `f` it begins with, and the letters it takes in are not drawn on
/// their own.
fn without_ligatures(word: &str) -> String {
    let mut kept = String::with_capacity(word.len());
    let mut after_f = false;
    for c in word.chars() {
        if !(after_f && matches!(c, 'f' | 'i' | 'l')) {
            kept.push(c);
        }
        after_f = c == 'f';
    }
    kept
}

/// `word`, and `word` without up to four marks that are not a letter or a digit at its start, at its
/// end or both.
fn add_trimmed(words: &mut HashSet<String>, word: &str) {
    let starts: Vec<usize> =
        std::iter::once(0).chain(word.char_indices().take_while(|&(_, c)| !joins(c)).map(|(at, c)| at + c.len_utf8())).take(5).collect();
    let ends: Vec<usize> =
        std::iter::once(word.len()).chain(word.char_indices().rev().take_while(|&(_, c)| !joins(c)).map(|(at, _)| at)).take(5).collect();
    for &start in &starts {
        for &end in &ends {
            if let Some(part) = word.get(start..end).filter(|part| !part.is_empty()) {
                words.insert(part.to_string());
            }
        }
    }
}

/// A character a number keeps inside it: its separators and signs (`2,800`, `2026-12-16`, `50%`).
fn in_a_number(c: char) -> bool {
    matches!(c, ',' | '.' | '/' | ':' | '-' | '\u{066B}' | '\u{066C}' | '%' | '\u{066A}' | '\u{2030}' | '$' | '€' | '£' | '¥' | '°' | '#')
}

/// [`job`] for a text in one font and colour: the text to hand to egui, and the text as written
/// when that differs.
pub fn text(fonts: &mut FontsView<'_>, text: &str, font: egui::FontId) -> (String, Option<Written>) {
    let format = egui::text::TextFormat { font_id: font, ..Default::default() };
    let (job, written) = job(fonts, LayoutJob::single_section(text.to_string(), format));
    (job.text, written)
}

/// A digit or a letter that reads from the left: next to a number or a Latin word, it is part of it.
fn joins(c: char) -> bool {
    let mut utf8 = [0u8; 4];
    c.is_alphanumeric() && !mailcraft_html::has_right_to_left(c.encode_utf8(&mut utf8))
}

/// A combining mark: it goes with the letter before it.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}' | '\u{20D0}'..='\u{20FF}' | '\u{FE00}'..='\u{FE0F}' | '\u{FE20}'..='\u{FE2F}')
}

/// The other half of a bracket (Bidi_Mirroring_Glyph, for the pairs a Latin run has).
fn mirrored(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '\u{00AB}' => '\u{00BB}',
        '\u{00BB}' => '\u{00AB}',
        '\u{2039}' => '\u{203A}',
        '\u{203A}' => '\u{2039}',
        _ => c,
    }
}
