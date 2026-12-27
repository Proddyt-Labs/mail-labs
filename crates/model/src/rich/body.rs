// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing in rich text: the document, the selection, the formatting the next character typed
//! takes, and undo inside the message.

use serde::{Deserialize, Deserializer, Serialize};
use std::{collections::HashMap, sync::Arc};

mod capitals;

use super::find::{Place, moved};
use super::{Align, Format, ListKind, MAX_CHARS, MAX_FIND, MAX_LINK, OBJECT, RichText, Style, clean_line};
use crate::ModelError;

/// Most undo steps one message keeps.
pub const MAX_UNDO: usize = 100;

/// Most characters the undo steps of one message keep between them; the oldest go first.
const MAX_UNDO_CHARS: usize = 4 * MAX_CHARS;

/// What is selected: from `anchor` (where the selection started) to `head` (where the caret
/// is). Equal for a caret with nothing selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Selection {
        Selection { anchor: at, head: at }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    fn clamp(self, len: usize) -> Selection {
        Selection { anchor: self.anchor.min(len), head: self.head.min(len) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Step {
    text: RichText,
    selection: Selection,
    /// A picture's width this step puts back, kept beside the text by its holder.
    mark: Option<Mark>,
}

/// The width a picture is shown at, as a step of undo puts it back: the picture is kept beside
/// the text (a message's pictures), so only its holder can set it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub picture: u32,
    /// `None`: its own width.
    pub width: Option<u16>,
}

/// The owner's text in a message being written, with its selection and its own undo.
///
/// Every edit is one undo step, except that characters typed one after another join the step of
/// the first. An edit that fails changes nothing. Only the text and the selection are saved;
/// the undo steps live as long as the message is open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RichBody {
    text: RichText,
    selection: Selection,
    /// The style the next typed character takes, when it was chosen with nothing selected.
    #[serde(skip)]
    pending: Option<Style>,
    #[serde(skip)]
    undo: Vec<Step>,
    #[serde(skip)]
    redo: Vec<Step>,
    /// The start and end of the typed text in the current undo step.
    #[serde(skip)]
    typing: Option<(usize, usize)>,
    /// Whether the next typed characters may join the last undo step.
    #[serde(skip)]
    typing_continues: bool,
    /// How many times a new undo step was stored. A step put back by redo is not one of these.
    #[serde(skip)]
    undo_pushes: u64,
    /// The table cell the last undo step changed (place, row, cell), and the pushes it left:
    /// more typing in that cell joins the step while nothing else was done.
    #[serde(skip)]
    cell_step: Option<((usize, usize, usize), u64)>,
    /// The look Format Painter copied, to be put on the next selection.
    #[serde(skip)]
    painter: Option<Style>,
    /// Where the last paste put text with a look of its own (start, end), and the number of undo
    /// steps just after it. The offer to take that look off stands while nothing else was edited.
    #[serde(skip)]
    pasted_look: Option<(usize, usize, u64)>,
}

/// A body as stored: plain text (what a message being written held before rich text), or the
/// document and its selection.
#[derive(Deserialize)]
#[serde(untagged)]
enum RawBody {
    Plain(String),
    Rich {
        #[serde(default)]
        text: RichText,
        #[serde(default)]
        selection: Selection,
    },
}

impl<'de> Deserialize<'de> for RichBody {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<RichBody, D::Error> {
        Ok(match RawBody::deserialize(d)? {
            RawBody::Plain(text) => RichBody::from_plain(&text),
            RawBody::Rich { text, selection } => {
                let selection = selection.clamp(text.len());
                RichBody { text, selection, ..RichBody::default() }
            }
        })
    }
}

impl RichBody {
    pub fn new(text: RichText) -> RichBody {
        RichBody { text, ..RichBody::default() }
    }

    pub fn from_plain(text: &str) -> RichBody {
        RichBody::new(RichText::from_plain(text))
    }

    pub fn text(&self) -> &RichText {
        &self.text
    }

    /// The text without formatting (positions count its characters). A manual line break is a
    /// newline here, one character for one, so the text an agent reads (`composing.body`) is
    /// ordinary text. The rich text still holds the line-break character.
    pub fn plain(&self) -> String {
        let text = self.text.text();
        if text.contains(super::LINE_BREAK) { text.replace(super::LINE_BREAK, "\n") } else { text }
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    /// The formatting chosen for the next typed character, if one was.
    pub fn pending(&self) -> Option<&Style> {
        self.pending.as_ref()
    }

    /// The style the next typed character takes: what was chosen for it, or the style of the
    /// character before the caret (a link doesn't grow by typing at its end).
    pub fn typing_style(&self) -> Style {
        self.pending.clone().unwrap_or_else(|| {
            let mut style = self.text.style_at(self.selection.start());
            style.link = None;
            style
        })
    }

    /// The look Format Painter copied and has yet to put down.
    pub fn painter(&self) -> Option<&Style> {
        self.painter.as_ref()
    }

    /// Format Painter: copy the look of the selection's first character (with nothing selected,
    /// what the next typed character would take), its link left out.
    pub fn copy_look(&mut self) {
        let sel = self.selection;
        let mut look = if sel.is_empty() { self.typing_style() } else { self.text.style_at(sel.start() + 1) };
        look.link = None;
        self.painter = Some(look);
    }

    /// Put the look Format Painter copied on the selection (with nothing selected, on the next
    /// typed character), as one step; it is then put away. Whether there was one.
    pub fn paste_look(&mut self) -> Result<bool, ModelError> {
        let Some(look) = self.painter.clone() else { return Ok(false) };
        self.format(Format::Look(look))?;
        self.painter = None;
        Ok(true)
    }

    /// Put away the look Format Painter copied.
    pub fn drop_look(&mut self) {
        self.painter = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// How many steps [`RichBody::undo`] can still take.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// How many new undo steps have been stored. Redo does not count.
    pub fn undo_pushes(&self) -> u64 {
        self.undo_pushes
    }

    /// The next typed characters start a step of their own.
    pub fn end_typing(&mut self) {
        self.typing = None;
    }

    /// Drop what Redo would put back. A new edit of another part of the message (the Subject)
    /// does this, as a new edit of the text itself does.
    pub fn clear_redo(&mut self) {
        // A paste that was undone and is now gone for good leaves nothing to offer.
        if !self.redo.is_empty() {
            self.pasted_look = None;
        }
        self.redo.clear();
    }

    /// Run an edit on a copy and keep it when it works, as one undo step (or as part of the last
    /// one, `typing`).
    fn edit(&mut self, typing: bool, f: impl FnOnce(&mut RichText, &mut Selection) -> Result<(), ModelError>) -> Result<(), ModelError> {
        let mut text = self.text.clone();
        let mut selection = self.selection;
        f(&mut text, &mut selection)?;
        let selection = selection.clamp(text.len());
        if text == self.text && selection == self.selection {
            return Ok(());
        }
        if text != self.text && !typing {
            self.push_undo();
        }
        if text != self.text {
            self.pasted_look = None;
        }
        self.text = text;
        self.selection = selection;
        Ok(())
    }

    fn push_undo(&mut self) {
        self.push_step(None);
    }

    /// A step of its own that changes no text: undoing it puts `mark` back (a picture's width
    /// before its holder changed it).
    pub fn push_mark(&mut self, mark: Mark) {
        self.push_step(Some(mark));
        self.typing = None;
    }

    /// Put `fragment` after the text as paragraphs of its own ([`RichText::append`]), as one step
    /// whose [`Mark`] its holder puts back when it is undone or redone. The selection stays.
    pub fn append_marked(&mut self, fragment: &RichText, mark: Mark) -> Result<(), ModelError> {
        let mut text = self.text.clone();
        text.append(fragment)?;
        self.push_step(Some(mark));
        self.text = text;
        self.pending = None;
        self.typing = None;
        self.pasted_look = None;
        Ok(())
    }

    /// Put `fragment` after the text as paragraphs of its own ([`RichText::append`]), as the
    /// text the message opened with: no undo step. The selection stays.
    pub fn append_initial(&mut self, fragment: &RichText) -> Result<(), ModelError> {
        let mut next = self.text.clone();
        next.append(fragment)?;
        self.text = next;
        self.pending = None;
        self.typing = None;
        Ok(())
    }

    fn push_step(&mut self, mark: Option<Mark>) {
        self.undo_pushes = self.undo_pushes.saturating_add(1);
        self.undo.push(Step { text: self.text.clone(), selection: self.selection, mark });
        self.redo.clear();
        let mut kept: usize = self.undo.iter().map(|s| s.text.len()).sum();
        // Snapshots share a table's immutable allocation, so charge it once across the history.
        let mut tables = HashMap::<_, usize>::new();
        for table in self.undo.iter().flat_map(|step| step.text.pasted_tables()) {
            let count = tables.entry(Arc::as_ptr(table)).or_default();
            if *count == 0 {
                kept = kept.saturating_add(table.size);
            }
            *count += 1;
        }
        while self.undo.len() > MAX_UNDO || (kept > MAX_UNDO_CHARS && self.undo.len() > 1) {
            let gone = self.undo.remove(0);
            kept = kept.saturating_sub(gone.text.len());
            for table in gone.text.pasted_tables() {
                if let Some(count) = tables.get_mut(&Arc::as_ptr(table)) {
                    *count -= 1;
                    if *count == 0 {
                        kept = kept.saturating_sub(table.size);
                    }
                }
            }
        }
    }

    /// Put the caret or the selection somewhere. The formatting chosen for the next character
    /// is forgotten.
    pub fn select(&mut self, anchor: usize, head: usize) -> Result<(), ModelError> {
        let len = self.text.len();
        if anchor > len || head > len {
            return Err(ModelError::Invalid(format!("the text has {len} characters")));
        }
        self.selection = Selection { anchor, head };
        self.pending = None;
        self.typing = None;
        Ok(())
    }

    /// Type `text` over the selection, in [`RichBody::typing_style`]. A line break starts a new
    /// paragraph of the same kind, except that a line break alone in an empty list item ends the
    /// list there (Enter on an empty bullet), as word processors do.
    pub fn type_text(&mut self, text: &str) -> Result<(), ModelError> {
        let style = self.typing_style();
        let sel = self.selection;
        if sel.is_empty()
            && matches!(text, "\n" | "\r" | "\r\n")
            && self.text.list_at(sel.head) != ListKind::None
            && self.text.paragraph_is_empty(sel.head)
        {
            // A level out first, then out of the list.
            if self.text.level_at(sel.head) > 0 {
                self.edit(false, |t, _| t.indent(sel.head, sel.head, -1).map(|_| ()))?;
            } else {
                self.edit(false, |t, _| t.set_list(sel.head, sel.head, ListKind::None))?;
            }
            self.typing = None;
            return Ok(());
        }
        let start = self.typing.filter(|&(_, end)| sel.is_empty() && end == sel.head && !ends_line(text) && self.can_undo());
        let mut end = 0;
        self.edit(start.is_some() && self.typing_continues, |t, s| {
            t.delete(sel.start(), sel.end())?;
            end = t.insert(sel.start(), text, &style)?;
            *s = Selection::caret(end);
            Ok(())
        })?;
        self.pending = None;
        self.typing = (!ends_line(text)).then_some((start.map_or(sel.start(), |(start, _)| start), end));
        self.typing_continues = true;
        Ok(())
    }

    /// Finish a typed word, then capitalize the first word of the sentence if needed.
    /// The correction is its own undo step, so Undo restores what was typed.
    pub fn type_with_auto_capitalization(&mut self, text: &str, language: &str) -> Result<(), ModelError> {
        let sel = self.selection;
        // (U+2028 is a manual line break, `LINE_BREAK`: Shift+Enter.)
        let initial = if sel.is_empty() && matches!(text, " " | "\n" | "\r" | "\r\n" | "\u{2028}") {
            self.typing.filter(|&(_, end)| end == sel.head).and_then(|(start, _)| capitals::find(&self.text, start, sel.head, language))
        } else {
            None
        };
        self.type_text(text)?;
        let Some(initial) = initial else { return Ok(()) };
        let extra = initial.extra_chars();
        if self.text.storage_len().saturating_add(extra) > MAX_CHARS {
            return Ok(());
        }
        self.edit(false, |text, selection| {
            initial.replace(text)?;
            *selection = Selection::caret(selection.head.saturating_add(extra));
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// After a space typed at the caret (#973): a paragraph that holds only `* ` or `- ` before
    /// the caret becomes a bulleted list item, `1. ` or `1) ` a numbered one, and the typed marker
    /// goes, as an undo step of its own (Undo puts the marker back as text). Nothing for a list item
    /// or anything else typed. Whether it changed.
    pub fn auto_list(&mut self) -> Result<bool, ModelError> {
        let sel = self.selection;
        if !sel.is_empty() || self.text.list_at(sel.head) != ListKind::None {
            return Ok(false);
        }
        let Some((start, _)) = self.text.paragraph_span(sel.head) else { return Ok(false) };
        if !(2..=3).contains(&sel.head.saturating_sub(start)) {
            return Ok(false);
        }
        let kind = match self.text.slice(start, sel.head)?.text().as_str() {
            "* " | "- " => ListKind::Bullet,
            "1. " | "1) " => ListKind::Numbered,
            _ => return Ok(false),
        };
        self.edit(false, |t, s| {
            t.delete(start, sel.head)?;
            t.set_list(start, start, kind)?;
            *s = Selection::caret(start);
            Ok(())
        })?;
        self.typing = None;
        Ok(true)
    }

    /// After a space or a line end typed at the caret: the word before it, when it is a web
    /// address (`http://`, `https://`, or `www.` which gets `https://`), becomes a link to itself,
    /// as an undo step of its own (Undo leaves the address as text). Punctuation that closes the
    /// sentence around it stays outside the link. Nothing for a word with a link in it already or an
    /// address [`safe_link`](super::safe_link) refuses. Whether it changed.
    pub fn auto_link(&mut self) -> Result<bool, ModelError> {
        let sel = self.selection;
        if !sel.is_empty() || sel.head == 0 {
            return Ok(false);
        }
        let end = sel.head - 1;
        let Some((start, _)) = self.text.paragraph_span(end) else { return Ok(false) };
        let before = self.text.slice(start, end)?.text();
        let word = before.rsplit(|c: char| c.is_whitespace() || c == OBJECT).next().unwrap_or("");
        let Some((skip, url)) = web_address(word) else { return Ok(false) };
        let to = end - (word.chars().count() - skip - url.chars().count());
        let from = to - url.chars().count();
        if self.text.slice(from, to)?.paragraphs().iter().flat_map(|p| &p.runs).any(|run| run.style.link.is_some()) {
            return Ok(false);
        }
        let www = url.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www."));
        let Some(address) = super::safe_link(&if www { format!("https://{url}") } else { url.to_string() }) else { return Ok(false) };
        self.edit(false, |t, _| t.format(from, to, &Format::Link(Some(address))))?;
        self.typing = None;
        Ok(true)
    }

    /// Put a pasted document over the selection.
    pub fn paste(&mut self, fragment: &RichText) -> Result<(), ModelError> {
        let sel = self.selection;
        self.edit(false, |t, s| {
            t.delete(sel.start(), sel.end())?;
            let end = t.insert_rich(sel.start(), fragment)?;
            *s = Selection::caret(end);
            Ok(())
        })?;
        self.pending = None;
        self.typing = None;
        let end = self.selection.head;
        // A paste that changed nothing (the same text over itself) made no undo step and left
        // Redo as it was: a redo could then put other text where the offer points, so none is made.
        self.pasted_look = (fragment.has_look() && end > sel.start() && self.redo.is_empty()).then_some((sel.start(), end, self.undo_pushes));
        Ok(())
    }

    /// The span the last paste filled with text that has a look of its own, while nothing was
    /// edited since (an undo or a redo that leaves it so counts as nothing).
    pub fn pasted_look(&self) -> Option<(usize, usize)> {
        let (from, to, pushes) = self.pasted_look?;
        (pushes == self.undo_pushes && self.redo.is_empty() && from < to && to <= self.text.len()).then_some((from, to))
    }

    /// Keep the look of what was pasted: the offer to take it off is dropped.
    pub fn keep_pasted_look(&mut self) {
        self.pasted_look = None;
    }

    /// Take the look off what the last paste put in, as one undo step: it is written as the rest
    /// of the message is (no bold, italic, underline or highlight; the message's own colour, font
    /// and size), and a link keeps its address. Lists, alignment and tables stay, and the cells
    /// lose their backgrounds. Whether there was something to do.
    pub fn drop_pasted_look(&mut self) -> Result<bool, ModelError> {
        let Some((from, to)) = self.pasted_look() else { return Ok(false) };
        self.edit(false, |t, _| {
            t.format(from, to, &Format::Look(Style::default()))?;
            t.plain_tables(from, to)
        })?;
        self.pasted_look = None;
        self.typing = None;
        Ok(true)
    }

    /// Remove `[from, to)`; the caret goes where it was.
    pub fn delete(&mut self, from: usize, to: usize) -> Result<(), ModelError> {
        self.edit(false, |t, s| {
            t.delete(from, to)?;
            *s = Selection::caret(from.min(to));
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Backspace: the selection, or the character (or paragraph break) before the caret. At the
    /// start of a list item it first makes the item an ordinary paragraph.
    pub fn backspace(&mut self) -> Result<(), ModelError> {
        let sel = self.selection;
        if !sel.is_empty() {
            return self.delete(sel.start(), sel.end());
        }
        let at = sel.head;
        // The paragraph's own start, not a newline in the plain view: a manual line break is a
        // newline there, and Backspace deletes that break rather than ending the list item.
        let at_start = self.text.paragraph_span(at).is_some_and(|(start, _)| start == at);
        if at_start && self.text.list_at(at) != ListKind::None {
            return self.edit(false, |t, _| t.set_list(at, at, ListKind::None));
        }
        if at == 0 {
            return Ok(());
        }
        let typing = self.typing.filter(|&(start, end)| start < at && end == at);
        self.delete(at - 1, at)?;
        self.typing = typing.map(|(start, _)| (start, at - 1));
        self.typing_continues = false;
        Ok(())
    }

    /// Delete: the selection, or the character (or paragraph break) after the caret.
    pub fn delete_forward(&mut self) -> Result<(), ModelError> {
        let sel = self.selection;
        if !sel.is_empty() {
            return self.delete(sel.start(), sel.end());
        }
        if sel.head >= self.text.len() {
            return Ok(());
        }
        self.delete(sel.head, sel.head + 1)
    }

    /// Make the whole text `text` (a plain editor's change), keeping the formatting of what
    /// didn't change. The caret goes to the end of what changed.
    pub fn set_plain(&mut self, text: &str) -> Result<(), ModelError> {
        let before = self.text.text();
        self.edit(false, |t, s| {
            t.set_text(text)?;
            let prefix = before.chars().zip(t.text().chars()).take_while(|(a, b)| a == b).count();
            *s = s.clamp(t.len());
            if t.text() != before {
                let suffix = before.chars().rev().zip(t.text().chars().rev()).take_while(|(a, b)| a == b).count();
                let end = t.len().saturating_sub(suffix).max(prefix).min(t.len());
                *s = Selection::caret(end);
            }
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Replace the whole text, as one step (a signature laid out again from its details).
    pub fn replace(&mut self, text: RichText) -> Result<(), ModelError> {
        self.edit(false, |t, s| {
            *t = text;
            *s = s.clamp(t.len());
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Put `sig` in as the message's signature (in place of the one there, else at `at`), or take
    /// it out (`None`), as one step. The caret stays where it was in the text around it.
    pub fn put_signature(&mut self, sig: Option<&RichText>, at: usize) -> Result<(), ModelError> {
        self.edit(false, |t, s| {
            let before = t.len();
            let caret = s.head.min(before);
            // What is at or after this moves with the change; what is before it stays.
            let pivot = t.signature_start().unwrap_or(at);
            match sig {
                Some(sig) => t.put_signature(sig, at)?,
                None => t.remove_signature(),
            }
            let moved = |p: usize| {
                if p < pivot {
                    p
                } else if t.len() >= before {
                    p + (t.len() - before)
                } else {
                    p.saturating_sub(before - t.len()).max(pivot)
                }
            };
            *s = Selection::caret(moved(caret).min(t.len()));
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Put `text` at `at` without moving what is selected (a signature, say), as one step.
    pub fn insert_at(&mut self, at: usize, text: &str, style: &Style) -> Result<(), ModelError> {
        self.edit(false, |t, s| {
            let end = t.insert(at, text, style)?;
            let shift = |p: usize| if p >= at { p + (end - at) } else { p };
            *s = Selection { anchor: shift(s.anchor), head: shift(s.head) };
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Put `with` in place of each of `places` ([`RichText::find`]), as one step: what goes in
    /// looks as the first character of its place did. The selection stays on the text it was on.
    pub fn replace_places(&mut self, places: &[Place], with: &str) -> Result<(), ModelError> {
        let with_chars = super::clean_line(with).chars().count();
        self.edit(false, |t, s| {
            t.replace_places(places, with)?;
            *s = Selection { anchor: moved(s.anchor, places, with_chars), head: moved(s.head, places, with_chars) };
            Ok(())
        })?;
        self.typing = None;
        Ok(())
    }

    /// Make the text of one cell of the table at `at` be `text`, and select the table. With
    /// `more`, part of the step the last change of that cell made, when nothing was done since.
    pub fn set_table_cell(&mut self, at: usize, row: usize, cell: usize, text: &str, more: bool) -> Result<(), ModelError> {
        let key = (at, row, cell);
        let join = more && self.redo.is_empty() && self.cell_step == Some((key, self.undo_pushes));
        let pushes = self.undo_pushes;
        self.edit(join, |t, s| {
            t.set_table_cell(at, row, cell, text)?;
            *s = Selection { anchor: at, head: at.saturating_add(1) };
            Ok(())
        })?;
        (self.typing, self.pending) = (None, None);
        // Only a step this cell's change made is this cell's: an edit that changed nothing leaves
        // the step before it (a paste, say) to itself.
        if self.undo_pushes != pushes {
            self.cell_step = Some((key, self.undo_pushes));
        }
        Ok(())
    }

    /// Put an empty row after the last one of the table at `at` (`column`: an empty column after
    /// its last one), as one undo step, and select the table.
    pub fn grow_table(&mut self, at: usize, column: bool) -> Result<(), ModelError> {
        self.edit(false, |t, s| {
            if column { t.add_table_column(at) } else { t.add_table_row(at) }?;
            *s = Selection { anchor: at, head: at.saturating_add(1) };
            Ok(())
        })?;
        (self.typing, self.pending) = (None, None);
        Ok(())
    }

    /// Replace the expected text at an exact position, as one undo step. The text
    /// keeps the formatting of its unchanged edges, and the caret goes just after it.
    pub fn replace_exact(&mut self, place: Place, expected: &str, with: &str) -> Result<(), ModelError> {
        let (from, to) = place;
        let valid_line = |text: &str| text.len() <= 4 * MAX_FIND && text.chars().count() <= MAX_FIND && clean_line(text) == text;
        if from >= to || to - from > MAX_FIND || !valid_line(expected) || !valid_line(with) {
            return Err(ModelError::Invalid("expected and replacement must be on one line".into()));
        }
        if to - from != expected.chars().count() || self.text.slice(from, to)?.text() != expected {
            return Err(ModelError::Invalid("the text has changed at the place to replace".into()));
        }
        let prefix = expected.chars().zip(with.chars()).take_while(|(a, b)| a == b).count();
        let suffix = expected
            .chars()
            .rev()
            .zip(with.chars().rev())
            .take((to - from - prefix).min(with.chars().count() - prefix))
            .take_while(|(a, b)| a == b)
            .count();
        let with_chars = with.chars().count();
        let changed: String = with.chars().skip(prefix).take(with_chars - prefix - suffix).collect();
        let (start, end) = (from + prefix, to - suffix);
        self.edit(false, |text, selection| {
            if start < end {
                text.replace_places(&[(start, end)], &changed)?;
            } else if !changed.is_empty() {
                let style = text.style_at(start + usize::from(prefix == 0));
                text.insert(start, &changed, &style)?;
            }
            *selection = Selection::caret(from + with_chars);
            Ok(())
        })?;
        self.pending = None;
        self.typing = None;
        Ok(())
    }

    /// Turn something on or off for the selection: on unless all of it has it already. With
    /// nothing selected it is the next typed character's. Whether it is on now.
    fn toggle(&mut self, has: fn(&Style) -> bool, set: fn(bool) -> Format) -> Result<bool, ModelError> {
        let sel = self.selection;
        if sel.is_empty() {
            let mut style = self.typing_style();
            let on = !has(&style);
            set(on).apply(&mut style);
            self.pending = Some(style);
            return Ok(on);
        }
        let on = !self.text.all(sel.start(), sel.end(), has)?;
        self.format(set(on))?;
        Ok(on)
    }

    pub fn toggle_bold(&mut self) -> Result<bool, ModelError> {
        self.toggle(|s| s.bold, Format::Bold)
    }

    pub fn toggle_italic(&mut self) -> Result<bool, ModelError> {
        self.toggle(|s| s.italic, Format::Italic)
    }

    pub fn toggle_underline(&mut self) -> Result<bool, ModelError> {
        self.toggle(|s| s.underline, Format::Underline)
    }

    /// Change how the selection looks; with nothing selected, how the next typed character will.
    pub fn format(&mut self, change: Format) -> Result<(), ModelError> {
        let sel = self.selection;
        if sel.is_empty() {
            if let Format::Link(Some(url)) = &change
                && super::safe_link(url).is_none()
            {
                return Err(ModelError::Invalid(
                    "a link goes to an address like https://..., mailto:... or ms-settings:..., never javascript:, vbscript:, data: or file:".into(),
                ));
            }
            let mut style = self.typing_style();
            change.apply(&mut style);
            self.pending = Some(style);
            return Ok(());
        }
        self.edit(false, |t, _| t.format(sel.start(), sel.end(), &change))?;
        self.typing = None;
        Ok(())
    }

    /// Make the selected text a link to `url`, or, with nothing selected, put the address in at
    /// the caret as a link. `None`: remove the link from the selection, or from the whole link
    /// the caret is in.
    pub fn set_link(&mut self, url: Option<&str>) -> Result<(), ModelError> {
        let sel = self.selection;
        match url {
            Some(url) => {
                let url = super::safe_link(url).ok_or_else(|| {
                    ModelError::Invalid(
                        "a link goes to an address like https://..., mailto:... or ms-settings:..., never javascript:, vbscript:, data: or file:"
                            .into(),
                    )
                })?;
                if sel.is_empty() {
                    let mut style = self.typing_style();
                    style.link = Some(url.clone());
                    let shown = url.strip_prefix("mailto:").unwrap_or(&url).to_string();
                    self.edit(false, |t, s| {
                        let end = t.insert(sel.head, &shown, &style)?;
                        *s = Selection::caret(end);
                        Ok(())
                    })?;
                    self.typing = None;
                    Ok(())
                } else {
                    self.format(Format::Link(Some(url)))
                }
            }
            None => {
                let (from, to) =
                    if sel.is_empty() { self.text.link_span(sel.head).unwrap_or((sel.head, sel.head)) } else { (sel.start(), sel.end()) };
                if from == to {
                    self.pending = self.pending.take().map(|mut s| {
                        s.link = None;
                        s
                    });
                    return Ok(());
                }
                self.edit(false, |t, _| t.format(from, to, &Format::Link(None)))?;
                self.typing = None;
                Ok(())
            }
        }
    }

    /// Make the paragraphs the selection touches list items of `kind`, or ordinary paragraphs
    /// when they all are already. What they are now.
    pub fn toggle_list(&mut self, kind: ListKind) -> Result<ListKind, ModelError> {
        let sel = self.selection;
        let now = if self.text.all_lists(sel.start(), sel.end(), kind)? { ListKind::None } else { kind };
        self.edit(false, |t, _| t.set_list(sel.start(), sel.end(), now))?;
        self.typing = None;
        Ok(now)
    }

    /// Align the ordinary paragraphs the selection touches (list items stay left).
    pub fn set_align(&mut self, align: Align) -> Result<(), ModelError> {
        let sel = self.selection;
        self.edit(false, |t, _| t.set_align(sel.start(), sel.end(), align))?;
        self.typing = None;
        Ok(())
    }

    /// Move the paragraphs the selection takes in (as for bullets) a level deeper (`by` 1) or
    /// shallower (-1): a list item in its list (one at the outermost level that goes shallower
    /// leaves its list), an ordinary paragraph in from the left or back (#1658). Whether anything
    /// changed.
    pub fn indent(&mut self, by: i8) -> Result<bool, ModelError> {
        let sel = self.selection;
        let before = self.text.clone();
        self.edit(false, |t, _| {
            let touched = t.whole_paragraphs(sel.start(), sel.end())?;
            t.indent(sel.start(), sel.end(), by)?;
            if by < 0 {
                for i in touched {
                    let outermost = before.paragraphs.get(i).is_some_and(|b| b.list != ListKind::None && b.level == 0);
                    if let Some(p) = t.paragraphs.get_mut(i).filter(|_| outermost) {
                        p.list = ListKind::None;
                    }
                }
            }
            Ok(())
        })?;
        self.typing = None;
        Ok(self.text != before)
    }

    /// Plain text again: the selection loses its formatting and its paragraphs their bullets,
    /// numbers, indent and alignment. With nothing selected, the next typed character is plain.
    pub fn clear_formatting(&mut self) -> Result<(), ModelError> {
        let sel = self.selection;
        self.edit(false, |t, _| {
            t.format(sel.start(), sel.end(), &Format::Clear)?;
            t.set_list(sel.start(), sel.end(), ListKind::None)?;
            t.set_align(sel.start(), sel.end(), Align::Left)
        })?;
        if sel.is_empty() {
            self.pending = Some(Style::default());
        }
        self.typing = None;
        Ok(())
    }

    /// Back one step. Whether there was one. A step's [`Mark`] is left as it is: see
    /// [`RichBody::undo_with`].
    pub fn undo(&mut self) -> bool {
        self.undo_with(|mark| mark)
    }

    /// Forward one step. Whether there was one.
    pub fn redo(&mut self) -> bool {
        self.redo_with(|mark| mark)
    }

    /// Back one step, `swap` putting back the [`Mark`] the step has and answering the one it
    /// replaced, which redo puts back in turn. Whether there was a step.
    pub fn undo_with(&mut self, swap: impl FnOnce(Mark) -> Mark) -> bool {
        let Some(step) = self.undo.pop() else { return false };
        let now = self.take_step(step, swap);
        self.redo.push(now);
        true
    }

    /// Forward one step, as [`RichBody::undo_with`].
    pub fn redo_with(&mut self, swap: impl FnOnce(Mark) -> Mark) -> bool {
        let Some(step) = self.redo.pop() else { return false };
        let now = self.take_step(step, swap);
        self.undo.push(now);
        true
    }

    /// Put `step` in place: the step that brings back what was there.
    fn take_step(&mut self, step: Step, swap: impl FnOnce(Mark) -> Mark) -> Step {
        let mark = step.mark.map(swap);
        self.pending = None;
        self.typing = None;
        // (A cell's next change after an undo or a redo is a step of its own.)
        self.cell_step = None;
        Step { text: std::mem::replace(&mut self.text, step.text), selection: std::mem::replace(&mut self.selection, step.selection), mark }
    }
}

/// Whether typing `text` ends a line: a new paragraph or a manual line break (Shift+Enter).
/// The web address a typed word holds, and how many characters of the word come before it: the
/// word without an opening bracket or quote, and without what closes the sentence after it (a
/// closing bracket goes only when the address did not open it, so `…/Rust_(language)` stays
/// whole). `None` when what is left does not start as a web address or is only its start, and
/// for a word too long to hold one.
fn web_address(word: &str) -> Option<(usize, &str)> {
    // No address is longer, and the trimming below is not for a page of brackets.
    if word.len() > 2 * MAX_LINK {
        return None;
    }
    let inner = word.trim_start_matches(['(', '[', '<', '"', '\'']);
    let skip = word.chars().count() - inner.chars().count();
    let count = |s: &str, c: char| s.chars().filter(|x| *x == c).count();
    let mut url = inner;
    loop {
        let cut = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '"', '\'', '>']);
        // A closing bracket is the sentence's when the address did not open it.
        let cut = match cut.chars().next_back() {
            Some(')') if count(cut, ')') > count(cut, '(') => cut.strip_suffix(')').unwrap_or(cut),
            Some(']') if count(cut, ']') > count(cut, '[') => cut.strip_suffix(']').unwrap_or(cut),
            _ => cut,
        };
        if cut.len() == url.len() {
            break;
        }
        url = cut;
    }
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        url.get(8..)?
    } else if lower.starts_with("http://") {
        url.get(7..)?
    } else if lower.starts_with("www.") {
        // `www.` alone, or with one more label only (`www.example`), is not an address yet.
        let rest = url.get(4..)?;
        let (name, tld) = rest.split(['/', '?', '#']).next()?.rsplit_once('.')?;
        if name.is_empty() || tld.is_empty() {
            return None;
        }
        rest
    } else {
        return None;
    };
    (!rest.is_empty()).then_some((skip, url))
}

fn ends_line(text: &str) -> bool {
    text.contains(['\n', '\r', super::LINE_BREAK])
}
