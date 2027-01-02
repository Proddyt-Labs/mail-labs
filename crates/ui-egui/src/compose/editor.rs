// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's text in a message being written, drawn as it will be sent: bold, italic,
//! underline, a font size, links, bulleted and numbered lists, paragraphs aligned left, centred
//! or right, and a signature's pictures (`mailcraft_model::rich`). The same editor edits a
//! signature in File › Signatures ([`Which`]); while one is open there, the message's body is
//! only drawn.
//!
//! The widget only draws and listens. Every change, the caret and the selection included, is a
//! command (`compose.select`, `compose.type`, `compose.delete`, `format.*`, `compose.link`,
//! `edit.paste`, `compose.undo`/`redo`), so the keyboard, the ribbon, a script and an agent do the
//! same thing to the same text. Formatting marks (Format Text › Show/Hide ¶) are painted over
//! that text while editing; they are not characters of it.
//!
//! Each paragraph is laid out once and kept with what it was laid out from ([`Layout`]); a
//! change lays out again only the paragraphs it touched, and a frame paints only the paragraphs
//! in view, so a long message costs what is on screen.
//!
//! The formatting keys (Ctrl+B, I, U, K, L, E, R, Z, Y; Cmd on a Mac) are the body's only while it
//! has the keyboard: elsewhere Ctrl+U marks a message unread, Ctrl+E goes to the search, Ctrl+R
//! replies and Ctrl+Z undoes what was done to the mailbox (`keys::global_shortcuts` leaves them to
//! the body, [`owns_chord`]).
//!
//! On Linux and the BSDs it has the primary selection as egui's text fields do: what the owner
//! selects goes there once it settles ([`settle`]), and a middle click pastes it where the pointer
//! is, as plain text.

use std::sync::{Arc, Mutex};

use egui::epaint::text::CharIndex;
use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Align2, Event, FontId, Galley, Key, Modifiers, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use mailcraft_model::RichBody;
use mailcraft_model::rich::{Align, LINE_BREAK, ListKind, OBJECT, Paragraph, Selection, Style, numbers};
use mailcraft_model::signature::Picture;
use serde_json::{Value, json};

#[path = "table.rs"]
mod table;

use crate::MailApp;
use crate::clicks::{Anchor, Unit};
use crate::fonts::{Chooser, Pick};
use crate::raised::Marks;
use crate::reading::gif;
use crate::spelling;
use crate::theme::{Tokens, regular, semibold};

/// The message's own font size on screen, in points (the reading pane's).
pub const BASE_SIZE: f32 = 13.0;

/// How far a list item's text stands in for each level, its bullet or number in the last step.
const INDENT: f32 = 28.0;

/// How far the text of a paragraph stands in: a list item by its level and its bullet or number,
/// an ordinary paragraph by its level alone (Increase Indent, #1658).
fn indent_of(p: &Paragraph) -> f32 {
    let marker = if p.list == ListKind::None { 0.0 } else { 1.0 };
    INDENT * (f32::from(p.level) + marker)
}

/// How large the text of `which` is drawn, as a factor: the message being written follows the
/// owner's zoom (`view.zoom`, #2484), as the message being read does; a signature in File ›
/// Signatures is drawn as it comes. The zoom is the screen's alone: what is sent keeps its sizes.
fn zoom_of(app: &MailApp, which: Which) -> f32 {
    match which {
        Which::Message => f32::from(app.session.prefs.zoom_percent()) / 100.0,
        Which::Signature => 1.0,
    }
}

/// `format` drawn `zoom` times as large.
fn zoomed(mut format: TextFormat, zoom: f32) -> TextFormat {
    format.font_id.size *= zoom;
    format
}

/// Longest text an input method is shown composing.
const MAX_PREEDIT: usize = 256;

/// What a picture is laid out as when egui must be able to break the line before it: a kana
/// letter, never shown (a picture is laid out as [`OBJECT`] otherwise).
const BREAKS_BEFORE: char = '\u{30A2}';

/// The most times a paragraph's text is laid out to find the pictures that start a row
/// ([`Layout::lay`]), with one more after that.
const MOST_LAYOUTS: usize = 32;

/// How wide the sliver is that shows a paragraph's break selected.
const SLIVER: f32 = 5.0;

/// The room between a signature's picture and the text beside it, as it goes out
/// (`padding-right` of the picture's cell, #2068).
const BESIDE_GAP: f32 = 12.0;

/// The narrowest the text beside a signature's picture is drawn: in a narrower body the signature
/// is drawn as it stands in the text, the picture above it.
const MIN_BESIDE: f32 = 120.0;

/// Which text the editor shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// The message being written.
    Message,
    /// The signature open in File › Signatures.
    Signature,
}

impl Which {
    fn id(self, app: &MailApp) -> egui::Id {
        match self {
            Which::Message => id(app),
            Which::Signature => egui::Id::unique("mailcraft-signature-body"),
        }
    }
}

/// The id of the body of the message being written `compose`: what has the keyboard when it
/// does. Each message has its own (#286), so that two never share a caret, a layout or the keyboard.
pub fn id_of(compose: u64) -> egui::Id {
    egui::Id::unique("mailcraft-compose-body").with(compose)
}

/// The body's id of the current message being written.
pub fn id(app: &MailApp) -> egui::Id {
    id_of(app.session.compose_id().unwrap_or_default())
}

/// What marks the id of a body drawn (of any message being written, or of a signature).
const BODY: &str = "mailcraft-body";

/// Whether `id` is the body of a message being written, or of a signature being edited.
pub fn is_body(ctx: &egui::Context, id: egui::Id) -> bool {
    ctx.data(|d| d.get_temp::<bool>(id.with(BODY))).unwrap_or(false)
}

/// Whether a body (of a message being written, or of a signature being edited) has the keyboard.
pub fn has_focus(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused()).is_some_and(|id| is_body(ctx, id))
}

/// The key a command has in the body (shown in tooltips and menus). They are not the registry's
/// shortcuts: they mean something else outside the body.
pub fn key_of(command: &str) -> Option<&'static str> {
    key_in(command, cfg!(target_arch = "wasm32"))
}

/// The key a command has in the body, in the browser (`browser`) or out of it. The browser keeps
/// Ctrl+L, Ctrl+E and Ctrl+R (see [`align_key`]), so the alignments have none there.
pub(crate) fn key_in(command: &str, browser: bool) -> Option<&'static str> {
    Some(match command {
        "format.bold" => "Mod+B",
        "format.italic" => "Mod+I",
        "format.underline" => "Mod+U",
        "compose.link" => "Mod+K",
        "compose.undo" => "Mod+Z",
        "compose.redo" => "Mod+Y",
        // The three alignments run one command; their controls go by these names.
        "format.alignLeft" if !browser => "Mod+L",
        "format.alignCenter" if !browser => "Mod+E",
        "format.alignRight" if !browser => "Mod+R",
        "edit.cut" => "Mod+X",
        "edit.copy" => "Mod+C",
        "edit.paste" => "Mod+V",
        _ => return None,
    })
}

/// The keys that, with Mod and `modifiers`, are the body's while it has the keyboard. L, E and R
/// are its own with Mod alone, and only where its text can be aligned: with Shift or Alt as well
/// they are the window's, from the body as from anywhere else (Ctrl+Shift+R replies to all,
/// Ctrl+Shift+E makes a folder), and so they are in a plain-text message (Ctrl+R replies,
/// Ctrl+E goes to the search). In the browser, which keeps the three for itself, the body holds
/// them whatever its text, so that nothing of the mailbox's acts on them as well.
pub fn owns_chord(app: &MailApp, ctx: &egui::Context, key: Key, modifiers: Modifiers) -> bool {
    owns_chord_in(app, ctx, key, modifiers, cfg!(target_arch = "wasm32"))
}

/// [`owns_chord`] in the browser (`browser`) or out of it.
pub(crate) fn owns_chord_in(app: &MailApp, ctx: &egui::Context, key: Key, modifiers: Modifiers, browser: bool) -> bool {
    match key {
        Key::B | Key::I | Key::U | Key::K | Key::Z | Key::Y | Key::A => true,
        Key::L | Key::E | Key::R => !modifiers.shift && !modifiers.alt && (browser || focused_can_align(app, ctx)),
        _ => false,
    }
}

/// Whether the text of the body that has the keyboard can be aligned now: the signature open in
/// File › Signatures, or a message being written in HTML. Asked of the session as it is, not as
/// the body was last drawn: a message made plain, or closed, since then can't be.
fn focused_can_align(app: &MailApp, ctx: &egui::Context) -> bool {
    let Some(focused) = ctx.memory(|m| m.focused()) else { return false };
    let session = &app.session;
    if focused == Which::Signature.id(app) {
        return session.signature_edit.is_some();
    }
    session
        .compose
        .iter()
        .chain(session.composing.iter())
        .find(|c| id_of(c.id) == focused)
        .is_some_and(|c| c.format != mailcraft_engine::BodyFormat::Plain)
}

/// A size in points as the screen draws it (as the reading pane draws `font-size: Npt`).
fn on_screen(size: Option<u8>) -> f32 {
    size.map_or(BASE_SIZE, |pt| f32::from(pt) * 4.0 / 3.0)
}

/// How a run looks on screen; in a plain-text message everything is plain.
///
/// The font it asks for is picked by `fonts` ([`Chooser`]): the family installed on this computer,
/// the window's own while its face is being read or when the family isn't installed, and the
/// window's monospaced font for a list that asks for `monospace`.
pub(super) fn text_format(style: &Style, plain: bool, t: &Tokens, fonts: &mut Chooser) -> TextFormat {
    if plain {
        return TextFormat::simple(regular(BASE_SIZE), t.text);
    }
    let size = on_screen(style.size);
    // The font chosen, from the face installed on this computer; the window's own when there is
    // none (#582). A fixed-width family keeps its columns: its own regular face for want of a bold
    // one, else the window's own fixed-width font (#969) — which the chooser answers for every
    // family, not Courier New alone.
    let font = match style.font.as_ref().map(|f| fonts.pick(f.list(), style.bold)) {
        Some(Pick::Family(family)) => FontId::new(size, family),
        Some(Pick::Mono) => egui::FontId::monospace(size),
        Some(Pick::Own) | None if style.bold => semibold(size),
        Some(Pick::Own) | None => regular(size),
    };
    let own = style.color.as_deref().and_then(|c| egui::Color32::from_hex(c).ok()).map(|c| crate::reading::colors::readable(c, t.surface));
    let color = if style.link.is_some() { t.accent_text } else { own.unwrap_or(t.text) };
    // A highlight is drawn as it is chosen, and the text over it kept readable on it.
    let background = style.highlight.as_deref().and_then(|c| egui::Color32::from_hex(c).ok());
    let color = background.map_or(color, |paper| crate::reading::colors::readable(color, paper));
    let underline = if style.underline || style.link.is_some() { Stroke::new(1.0, color) } else { Stroke::NONE };
    TextFormat { font_id: font, color, italics: style.italic, underline, background: background.unwrap_or_default(), ..Default::default() }
}

/// What a layout was made for: when any of it changes, every paragraph is laid out again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayoutKey {
    width: u32,
    /// The zoom the text is drawn at ([`zoom_of`]), as the bits of its factor.
    zoom: u32,
    dark: bool,
    scale: u32,
    plain: bool,
    /// The pictures' ids and widths.
    pictures: u64,
    /// Show/Hide ¶: a pasted table keeps room for the paragraph mark.
    marks: bool,
    /// Which message and document fonts egui has: a family read for a font arrives a frame after
    /// it was asked for, and what is drawn in it is laid out again ([`crate::fonts::generation`]).
    fonts: u64,
    /// The palette's colours the text and pasted tables are laid out in ([`ink_key`]): turning High
    /// Contrast on or off, or another accent, lays every paragraph out again in the new ones (#2172).
    ink: u64,
}

#[cfg(test)]
impl LayoutKey {
    /// A key for laying out one paragraph `plain` or not, with the marks shown or not, unzoomed.
    pub(super) fn at(plain: bool, marks: bool) -> Self {
        Self { width: 0, zoom: 1f32.to_bits(), dark: false, scale: 1f32.to_bits(), plain, pictures: 0, marks, fonts: 0, ink: 0 }
    }
}

/// A picture in a paragraph, laid out: where it stands in the paragraph's text and where it is
/// drawn, in the paragraph.
#[derive(Clone)]
struct PictureBox {
    local: usize,
    id: u32,
    rect: Rect,
}

/// How thick the strips that add a row or a column to a table are, and their gap from it.
const GROW_STRIP: f32 = 14.0;
const GROW_GAP: f32 = 2.0;

struct TableBox {
    local: usize,
    rect: Rect,
    grid: table::TableLayout,
}

/// How tall the room of a horizontal line is; the line is drawn in the middle of it.
const RULE_HEIGHT: f32 = 13.0;

/// One paragraph, laid out.
struct Para {
    /// What it was laid out from.
    source: Paragraph,
    /// Its number in a numbered list (0 otherwise).
    number: u32,
    galley: Arc<Galley>,
    /// The highlights and underlines that go on through its superscripts and subscripts.
    raised: Marks,
    /// How far its text stands in, at the zoom it was laid out at.
    indent: f32,
    /// How wide the room its rows stand in is (epaint wraps them at that width rounded to a whole
    /// point, `galley.job.wrap.max_width`).
    room: f32,
    chars: usize,
    /// Its first character's position in the text, and its top in the body.
    start: usize,
    top: f32,
    pictures: Vec<PictureBox>,
    spelling: Option<spelling::Checked>,
    spelling_retry_at: f64,
    tables: Vec<TableBox>,
    /// The horizontal lines, each with its place in the paragraph.
    rules: Vec<(usize, Rect)>,
    /// How far right of its indent it is drawn: beside a signature's picture (#2068), else 0.
    left: f32,
    /// It holds a signature's picture alone, drawn left of the rest of the signature (#2068): it
    /// takes no height of its own in the body, the paragraphs beside it do.
    lead: bool,
}

impl Para {
    fn needs_spelling(&self, locale: &str, now: f64, rev: u64) -> bool {
        self.spelling
            .as_ref()
            .is_none_or(|checked| checked.locale != locale || checked.rev != rev || (!checked.available && now >= self.spelling_retry_at))
    }

    /// Check this paragraph when the cache is missing or from an older revision.
    fn ensure(&mut self, app: &MailApp, locale: &str, now: f64) {
        let rev = app.spelling_rev;
        if !self.needs_spelling(locale, now, rev) {
            return;
        }
        let checked = spelling::check_in(app, locale, &self.source);
        self.spelling_retry_at = now + 5.0;
        self.spelling = Some(checked);
    }

    fn indent(&self) -> f32 {
        self.indent + self.left
    }

    fn height(&self) -> f32 {
        self.galley.size().y.max(1.0)
    }

    /// How far it moves what follows it down: nothing for a signature's picture with the text
    /// beside it (#2068).
    fn flow(&self) -> f32 {
        if self.lead { 0.0 } else { self.height() }
    }

    fn end(&self) -> usize {
        self.start + self.chars
    }

    /// The picture at a place in the paragraph.
    fn picture_at(&self, local: usize) -> Option<&PictureBox> {
        self.pictures.iter().find(|b| b.local == local)
    }

    /// The rectangle reserved for a picture, a table or a horizontal line at a place in the paragraph.
    fn object_at(&self, local: usize) -> Option<Rect> {
        self.picture_at(local)
            .map(|b| b.rect)
            .or_else(|| self.tables.iter().find(|b| b.local == local).map(|b| b.rect))
            .or_else(|| self.rules.iter().find(|(at, _)| *at == local).map(|(_, rect)| *rect))
    }

    /// The style of the character at `local` (the one after that offset).
    fn style_at(&self, local: usize) -> Option<&Style> {
        let mut seen = 0;
        for run in &self.source.runs {
            let n = run.text.chars().count();
            if local < seen + n {
                return Some(&run.style);
            }
            seen += n;
        }
        None
    }
}

/// The body's paragraphs as they were last laid out.
#[derive(Default)]
pub(crate) struct Layout {
    key: Option<LayoutKey>,
    paras: Vec<Para>,
    height: f32,
    /// How full the font atlas was when the paragraphs were last checked. It only fills up,
    /// except when it is made anew (the theme's text settings changed, or it was full): then the
    /// glyphs the galleys point at are gone, and everything is laid out again.
    atlas: f32,
    /// How many paragraphs were laid out so far, for tests.
    laid: usize,
    /// How many times egui laid out a paragraph's text so far, for tests.
    layouts: usize,
    /// Paragraphs checked in the last paint, and squiggles drawn, for tests.
    spelling_checks: usize,
    spelling_marks: usize,
    /// The scroll area's visible clip from the last paint, in screen coordinates.
    /// `None` until the body has been painted.
    visible: Option<Rect>,
    /// The paragraph holding a signature's picture drawn beside the rest of it (#2068).
    lead: Option<usize>,
}

impl Layout {
    /// Bring the layout up to `doc`: the paragraphs that changed (and only those) are laid out
    /// again. Whether anything did. `beside`: the paragraph holding a signature's picture to draw
    /// left of the rest of the signature ([`beside`]).
    #[allow(clippy::too_many_arguments)]
    fn sync(
        &mut self,
        ctx: &egui::Context,
        paragraphs: &[Paragraph],
        pictures: &[Picture],
        beside: Option<usize>,
        key: LayoutKey,
        t: &Tokens,
        width: f32,
    ) -> bool {
        let atlas = ctx.fonts(|f| f.font_atlas_fill_ratio());
        if self.key != Some(key) || atlas < self.atlas {
            self.paras.clear();
            self.key = Some(key);
        }
        self.atlas = atlas;
        let numbers = numbers(paragraphs);
        // A signature laid out with its picture beside the text (#2068): the picture's paragraph,
        // and the rest of the signature after it right of the picture, as it goes out. Where the
        // body is too narrow for the text beside it, it is drawn as it stands.
        let column = beside.and_then(|lead| {
            let p = paragraphs.get(lead)?;
            let id = p.runs.iter().find_map(|r| r.picture)?;
            let picture = pictures.iter().find(|x| x.id == id)?;
            let left = size_of(ctx, picture, (width - indent_of(p) * f32::from_bits(key.zoom)).max(24.0)).x + BESIDE_GAP;
            let end = lead + 1 + paragraphs.get(lead + 1..)?.iter().take_while(|p| p.signature).count();
            (end > lead + 1 && width - left >= MIN_BESIDE).then_some((lead, end, left))
        });
        let place = |i: usize| match column {
            Some((lead, _, _)) if i == lead => (0.0, true),
            Some((lead, end, left)) if i > lead && i < end => (left, false),
            _ => (0.0, false),
        };
        self.lead = column.map(|(lead, ..)| lead);
        let same = |new: usize, old: usize| matches!((paragraphs.get(new), numbers.get(new), self.paras.get(old)), (Some(p), Some(n), Some(o)) if o.number == *n && o.source == *p && (o.left, o.lead) == place(new));
        let (n_new, n_old) = (paragraphs.len(), self.paras.len());
        let shorter = n_new.min(n_old);
        let prefix = (0..shorter).take_while(|&i| same(i, i)).count();
        if prefix == n_new && n_new == n_old {
            return false;
        }
        let suffix = (0..shorter - prefix).take_while(|&k| same(n_new - 1 - k, n_old - 1 - k)).count();
        // One chooser for the paragraphs laid out now: what they ask for is looked up once, and
        // what isn't there yet is asked for once, at the end.
        let mut fonts = Chooser::new(ctx);
        let fresh: Vec<Para> = (prefix..n_new - suffix)
            .filter_map(|i| {
                let (left, lead) = place(i);
                let mut p = self.lay(ctx, paragraphs.get(i)?, numbers.get(i).copied().unwrap_or(0), key, pictures, t, width - left, &mut fonts);
                p.left = left;
                p.lead = lead;
                Some(p)
            })
            .collect();
        fonts.finish(ctx);
        self.paras.splice(prefix..n_old - suffix, fresh);
        // A signature's picture drawn beside the text takes no height of its own: the text beside
        // it starts at its top, and what follows the signature under the taller of the two.
        let (mut start, mut top, mut picture_bottom) = (0, 0.0, 0.0_f32);
        for p in &mut self.paras {
            if p.left == 0.0 {
                top = f32::max(top, picture_bottom);
            }
            p.start = start;
            p.top = top;
            start += p.chars + 1;
            if p.lead {
                picture_bottom = top + p.height();
            }
            top += p.flow();
        }
        self.height = f32::max(top, picture_bottom);
        true
    }

    fn lay(
        &mut self,
        ctx: &egui::Context,
        p: &Paragraph,
        number: u32,
        key: LayoutKey,
        pictures: &[Picture],
        t: &Tokens,
        width: f32,
        fonts: &mut Chooser,
    ) -> Para {
        let LayoutKey { plain, marks, .. } = key;
        // The text is zoomed, and the indents with it; pictures and tables keep their own sizes.
        let zoom = f32::from_bits(key.zoom);
        let indent = indent_of(p) * zoom;
        let room = (width - indent).max(24.0);
        // A picture is a gap in the line as wide as the picture before an unseen character, in a
        // line as tall as the picture; it is painted into the gap.
        let object = TextFormat { font_id: regular(1.0), color: egui::Color32::TRANSPARENT, ..Default::default() };
        // Each picture shown: its run, its place in the paragraph, its id, its size and whether it
        // comes right after a character egui does not break a line after (a word, or another
        // picture).
        let mut sized = Vec::new();
        let mut tables = std::collections::BTreeMap::new();
        let (mut local, mut last) = (0, None::<char>);
        for (r, run) in p.runs.iter().enumerate() {
            if let Some((id, size)) =
                run.picture.filter(|_| !plain).and_then(|id| Some((id, size_of(ctx, pictures.iter().find(|x| x.id == id)?, room))))
            {
                let glued = last.is_some_and(|c| !c.is_whitespace() || c == '\u{A0}');
                sized.push((r, local, Some(id), size, glued));
            } else if let Some(source) = &run.table {
                // Room is kept at its right and under it for the strips that grow it (`grow_table`),
                // so that they never lie over text: a press there is always the strip's. The grid
                // is laid out narrower by as much, so that the strip at its right stays in the body.
                let strips = if plain { Vec2::ZERO } else { Vec2::splat(GROW_GAP + GROW_STRIP) };
                let grid = if plain {
                    table::TableLayout::plain(ctx, source, t, room)
                } else {
                    table::TableLayout::new(ctx, source, t, (room - strips.x).max(24.0), marks)
                };
                sized.push((r, local, None, grid.size + strips, true));
                tables.insert(r, grid);
            } else if run.rule {
                sized.push((r, local, None, vec2(room, RULE_HEIGHT), true));
            }
            local += run.text.chars().count();
            last = run.text.chars().last().or(last);
        }
        // But egui drops a gap that starts a wrapped row, and a gap at the start of a paragraph
        // makes it put an empty row first when the line is too narrow: the picture was then drawn
        // left of the body (#792). A picture that starts a row stands right of its character
        // instead, and its gap goes before what follows it. That is every picture at the start of
        // its paragraph, and those found to wrap once laid out. egui breaks a line only after a
        // space (or by a CJK letter), so a picture right after a word or another picture would go
        // along with it and stand past the right edge: such a picture is laid out as a kana letter
        // instead, which egui may break before. That is settled before the first layout, so only
        // the gaps change from one layout to the next: and only the first picture found to start
        // a row is marked each time, as the gap it moves shifts everything after it but nothing
        // before it. That is one layout more for each picture that starts a row, and a draft can
        // repeat a picture any number of times in a paragraph: after [`MOST_LAYOUTS`], every
        // picture not marked yet is marked, and laid out once more. A marked picture keeps both
        // gaps, the one before its character (which egui drops at the start of a row) and the
        // one after it, and is drawn in whichever its row has: one marked that needn't be only
        // leaves a blank as wide as itself, and nothing is ever drawn over it.
        // The superscripts and subscripts of the job last laid out.
        let mut pieces;
        let mut wrapped: Vec<bool> = sized.iter().map(|(_, local, ..)| *local == 0).collect();
        let starts_row = |glyph: Rect, size: Vec2| glyph.min.x < size.x - 0.5;
        let mut galley;
        let mut passes = 0;
        loop {
            let mut job = LayoutJob::default();
            job.wrap.max_width = room;
            // How many characters are raised how far.
            let mut rises: Vec<(usize, i8)> = Vec::with_capacity(p.runs.len());
            let (mut k, mut carry) = (0, 0.0);
            for (r, run) in p.runs.iter().enumerate() {
                match sized.get(k).filter(|(at, ..)| *at == r) {
                    Some((_, local, _, size, glued)) => {
                        let before = if *local == 0 { 0.0 } else { size.x };
                        let mark = if *glued { BREAKS_BEFORE } else { OBJECT };
                        job.append(&mark.to_string(), carry + before, TextFormat { line_height: Some(size.y), ..object.clone() });
                        carry = if wrapped.get(k).copied().unwrap_or(false) { size.x } else { 0.0 };
                        rises.push((1, 0));
                        k += 1;
                    }
                    None => {
                        // A manual line break is one character, laid out as a line break, so the
                        // caret's positions stay the text's.
                        let laid = layout_text(&run.text);
                        job.append(&laid, carry, zoomed(text_format(&run.style, plain, t, fonts), zoom));
                        rises.push((laid.chars().count(), if plain { 0 } else { crate::raised::rise(run.style.raised) }));
                        carry = 0.0;
                    }
                }
            }
            if job.sections.is_empty() {
                job.append("", 0.0, zoomed(text_format(&Style::default(), plain, t, fonts), zoom));
            }
            pieces = crate::raised::split(&mut job, &rises);
            galley = ctx.fonts_mut(|f| f.layout_job(job));
            passes += 1;
            self.layouts += 1;
            if wrapped.iter().all(|w| *w) {
                break;
            }
            if passes >= MOST_LAYOUTS {
                wrapped.iter_mut().for_each(|w| *w = true);
                continue;
            }
            let found = sized.iter().zip(&wrapped).position(|((_, local, _, size, _), w)| {
                !*w && starts_row(galley.pos_from_cursor(CCursor { index: (*local).into(), prefer_next_row: true }), *size)
            });
            match found.and_then(|i| wrapped.get_mut(i)) {
                Some(w) => *w = true,
                None => break,
            }
        }
        let mut raised = Marks::default();
        if let Some(pieces) = pieces {
            // (No row changes its height or its place: what was found out above holds.)
            galley = ctx.fonts_mut(|f| crate::raised::lay_again(f, &galley, &pieces, Some(&mut raised)));
        }
        self.laid += 1;
        // Each picture is drawn where its gap is: in the gap before its character, or right of
        // its character when it starts its row (whether or not it was marked, so a picture is
        // never drawn away from its gap). That is found with the rows at the left; a picture or a
        // table then moves with its row when the paragraph is aligned.
        let mut pictures: Vec<(usize, PictureBox)> = Vec::new();
        let mut grids: Vec<(usize, TableBox)> = Vec::new();
        // (As wide as the body, so there is no row to move it with.)
        let mut rules: Vec<(usize, Rect)> = Vec::new();
        for (run, local, id, size, _) in sized {
            let cursor = CCursor { index: local.into(), prefer_next_row: true };
            let glyph = galley.pos_from_cursor(cursor);
            let left = if local == 0 || starts_row(glyph, size) { glyph.min.x } else { glyph.min.x - size.x };
            let rect = Rect::from_min_size(pos2(left, glyph.max.y - size.y), size);
            if rect.is_finite() {
                let row = galley.layout_from_cursor(cursor).row;
                if let Some(id) = id {
                    pictures.push((row, PictureBox { local, id, rect }));
                } else if let Some(grid) = tables.remove(&run) {
                    // (The table itself, at the top left of the room kept for it.)
                    let rect = Rect::from_min_size(rect.min, grid.size);
                    grids.push((row, TableBox { local, rect, grid }));
                } else {
                    rules.push((local, rect));
                }
            }
        }
        // A plain-text message goes out left, and is drawn as it goes.
        if !plain {
            let reach: Vec<(usize, f32)> =
                // (A table reaches as far as the room kept at its right for its strip.)
                pictures.iter().map(|(row, b)| (*row, b.rect.max.x)).chain(grids.iter().map(|(row, g)| (*row, g.rect.max.x + GROW_GAP + GROW_STRIP))).collect();
            let shifts = align_rows(&mut galley, p.align, room, ctx.pixels_per_point(), &reach);
            let shift = |row: usize| vec2(shifts.get(row).copied().unwrap_or(0.0), 0.0);
            raised.shift(&shifts);
            for (row, b) in &mut pictures {
                b.rect = b.rect.translate(shift(*row));
            }
            for (row, g) in &mut grids {
                g.rect = g.rect.translate(shift(*row));
            }
        }
        Para {
            chars: p.chars(),
            source: p.clone(),
            number,
            galley,
            raised,
            indent,
            room,
            start: 0,
            top: 0.0,
            pictures: pictures.into_iter().map(|(_, b)| b).collect(),
            tables: grids.into_iter().map(|(_, g)| g).collect(),
            rules,
            spelling: None,
            spelling_retry_at: 0.0,
            left: 0.0,
            lead: false,
        }
    }

    /// Characters in the text.
    fn len(&self) -> usize {
        self.paras.last().map_or(0, Para::end)
    }

    /// The paragraph a height in the body is in (the nearest one above or below it).
    fn para_at_y(&self, y: f32) -> Option<&Para> {
        let i = self.paras.partition_point(|p| p.top + p.flow() <= y);
        self.paras.get(i.min(self.paras.len().saturating_sub(1)))
    }

    /// The paragraph a point of the body is in: a signature's picture drawn beside the text where
    /// the point is on it or left of the text (#2068), otherwise by its height.
    fn para_at_point(&self, at: Vec2) -> Option<&Para> {
        self.para_toward(at, false)
    }

    /// As [`Self::para_at_point`], for a point the caret moves to: `up` from below. Right of a
    /// picture taller than the text beside it and under that text, Up goes to the text's last
    /// paragraph, so it reaches the text from what follows the signature rather than finding
    /// that line again; Down (and the pointer) goes on to what follows, as before.
    fn para_toward(&self, at: Vec2, up: bool) -> Option<&Para> {
        let beside = self.lead.filter(|&i| self.paras.get(i).is_some_and(|p| p.lead && at.y >= p.top && at.y < p.top + p.height()));
        if let Some(i) = beside {
            let p = self.paras.get(i)?;
            let right = p.indent() + p.pictures.first().map_or(0.0, |b| b.rect.max.x) + BESIDE_GAP / 2.0;
            if at.x < right {
                return Some(p);
            }
            let last = self.paras.get(i + 1..)?.iter().take_while(|q| q.left > 0.0).last();
            if let Some(last) = last.filter(|q| up && at.y >= q.top + q.height()) {
                return Some(last);
            }
        }
        self.para_at_y(at.y)
    }

    /// The paragraph a position is in.
    fn para_at(&self, pos: usize) -> Option<&Para> {
        let i = self.paras.partition_point(|p| p.end() < pos);
        self.paras.get(i.min(self.paras.len().saturating_sub(1)))
    }

    fn para_at_mut(&mut self, pos: usize) -> Option<&mut Para> {
        if self.paras.is_empty() {
            return None;
        }
        let last = self.paras.len().saturating_sub(1);
        let i = self.paras.partition_point(|p| p.end() < pos);
        self.paras.get_mut(i.min(last))
    }

    /// The position nearest to a point of the body.
    fn hit(&self, at: Vec2) -> usize {
        self.para_at_point(at).map_or(0, |p| Self::hit_in(p, at))
    }

    /// As [`Self::hit`], for the caret moving `up` or down to the point ([`Self::para_toward`]).
    /// A point in the gap beside a tall signature picture is off the rows of the paragraph it
    /// goes to, so it is taken to that paragraph's nearest row, keeping the caret's column.
    fn hit_toward(&self, at: Vec2, up: bool) -> usize {
        let Some(p) = self.para_toward(at, up) else { return 0 };
        let gap = !p.lead && self.lead.and_then(|i| self.paras.get(i)).is_some_and(|l| l.lead && at.y >= l.top && at.y < l.top + l.height());
        let rows = p.galley.rows.first().zip(p.galley.rows.last()).map(|(a, b)| (a.rect().center().y, b.rect().center().y));
        let at = match rows {
            Some((first, last)) if gap => vec2(at.x, (at.y - p.top).clamp(first, last.max(first)) + p.top),
            _ => at,
        };
        Self::hit_in(p, at)
    }

    /// The position nearest to a point of the body in one paragraph.
    fn hit_in(p: &Para, at: Vec2) -> usize {
        let local = vec2(at.x - p.indent(), at.y - p.top);
        if let Some(b) = p.pictures.iter().find(|b| b.rect.contains(local.to_pos2())) {
            return p.start + b.local + usize::from(local.x > b.rect.center().x);
        }
        if let Some(b) = p.tables.iter().find(|b| b.rect.contains(local.to_pos2())) {
            return p.start + b.local + usize::from(local.x > b.rect.center().x);
        }
        if let Some((at, rect)) = p.rules.iter().find(|(_, rect)| rect.contains(local.to_pos2())) {
            return p.start + at + usize::from(local.x > rect.center().x);
        }
        p.start + p.galley.cursor_from_pos(local).index.0.min(p.chars)
    }

    /// The character under a point of the body, when it is on one (not the nearest gap, as for
    /// the caret): what a double click takes the word of.
    fn char_under(&self, at: Vec2) -> Option<usize> {
        let p = self.para_at_point(at)?;
        let local = vec2(at.x - p.indent(), at.y - p.top);
        if let Some(b) = p.pictures.iter().find(|b| b.rect.contains(local.to_pos2())) {
            return Some(p.start + b.local);
        }
        crate::reading::char_at(&p.galley, local).filter(|c| *c < p.chars).map(|c| p.start + c)
    }

    /// The picture under a point of the body: its place in the text, its id and where it is.
    fn picture_hit(&self, at: Vec2) -> Option<(usize, u32, Rect)> {
        let p = self.para_at_point(at)?;
        let local = vec2(at.x - p.indent(), at.y - p.top);
        let b = p.pictures.iter().find(|b| b.rect.contains(local.to_pos2()))?;
        Some((p.start + b.local, b.id, b.rect.translate(vec2(p.indent(), p.top))))
    }

    /// The table cell at `at`: the table's place, and the cell.
    fn cell_hit(&self, at: Vec2) -> Option<(usize, (usize, usize))> {
        let p = self.para_at_y(at.y)?;
        let local = pos2(at.x - p.indent(), at.y - p.top);
        let b = p.tables.iter().find(|b| b.rect.contains(local))?;
        Some((p.start + b.local, b.grid.cell_at(pos2(local.x - b.rect.min.x, local.y - b.rect.min.y))?))
    }

    /// Where the cell `cell` of the table at `place` is, and the one Tab goes to.
    fn cell_box(&self, place: usize, cell: (usize, usize), back: bool) -> Option<(Rect, Option<(usize, usize)>)> {
        self.paras.iter().find_map(|p| {
            let b = p.tables.iter().find(|b| p.start + b.local == place)?;
            let rect = b.grid.cell_rect(cell)?.translate(b.rect.min.to_vec2() + vec2(p.indent(), p.top));
            Some((rect, b.grid.next_cell(cell, back)))
        })
    }

    /// The two strips that grow the table at `place`: one at its right that adds a column, one
    /// under it that adds a row.
    fn grow_strips(&self, place: usize) -> Option<(Rect, Rect)> {
        self.paras.iter().find_map(|p| {
            let b = p.tables.iter().find(|b| p.start + b.local == place)?;
            let r = b.rect.translate(vec2(p.indent(), p.top));
            let right = Rect::from_min_size(pos2(r.max.x + GROW_GAP, r.min.y), vec2(GROW_STRIP, r.height()));
            let below = Rect::from_min_size(pos2(r.min.x, r.max.y + GROW_GAP), vec2(r.width(), GROW_STRIP));
            Some((right, below))
        })
    }

    /// The table the pointer at `at` is over, or over one of its strips.
    fn table_near(&self, at: Vec2) -> Option<usize> {
        let at = at.to_pos2();
        self.paras.iter().find_map(|p| {
            p.tables.iter().find_map(|b| {
                let r = b.rect.translate(vec2(p.indent(), p.top));
                let near = Rect::from_min_max(r.min, r.max + vec2(GROW_GAP + GROW_STRIP, GROW_GAP + GROW_STRIP));
                near.contains(at).then_some(p.start + b.local)
            })
        })
    }

    fn table_hit(&self, at: Vec2) -> Option<usize> {
        let p = self.para_at_point(at)?;
        let local = pos2(at.x - p.indent(), at.y - p.top);
        p.tables.iter().find(|b| b.rect.contains(local)).map(|b| p.start + b.local)
    }

    /// The picture that is the selection, alone: its id and where it is in the body.
    fn selected_picture(&self, sel: Selection) -> Option<(u32, Rect)> {
        if sel.end() != sel.start() + 1 {
            return None;
        }
        let p = self.para_at(sel.start())?;
        let b = p.picture_at(sel.start().checked_sub(p.start)?)?;
        Some((b.id, b.rect.translate(vec2(p.indent(), p.top))))
    }

    /// Where the link under a point of the body leads: the link of the letter or the picture the
    /// point is on, and none in the room before or after a row.
    fn link_at(&self, at: Vec2) -> Option<String> {
        let c = self.char_under(at)?;
        let p = self.para_at(c)?;
        p.style_at(c.saturating_sub(p.start))?.link.clone()
    }

    /// How the line a position is on is drawn: as its paragraph is aligned, and left in a
    /// plain-text message.
    fn align_at(&self, pos: usize) -> Align {
        match self.para_at(pos) {
            Some(p) if !self.key.is_some_and(|k| k.plain) => p.source.align,
            _ => Align::Left,
        }
    }

    /// The caret at a position, in the body.
    fn caret(&self, pos: usize) -> Rect {
        let Some(p) = self.para_at(pos) else { return Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, BASE_SIZE * 1.3)) };
        let local = pos.saturating_sub(p.start).min(p.chars);
        if let Some(rect) = p.object_at(local) {
            return Rect::from_min_max(pos2(rect.min.x, rect.min.y), pos2(rect.min.x, rect.max.y)).translate(vec2(p.indent(), p.top));
        }
        if let Some(rect) = local.checked_sub(1).and_then(|l| p.object_at(l)) {
            return Rect::from_min_max(pos2(rect.max.x, rect.min.y), pos2(rect.max.x, rect.max.y)).translate(vec2(p.indent(), p.top));
        }
        let r = p.galley.pos_from_cursor(CCursor::new(local)).translate(vec2(p.indent(), p.top));
        if r.height() < 1.0 { Rect::from_min_size(pos2(p.indent(), p.top), vec2(0.0, p.height())) } else { r }
    }

    /// The start and the end of the line a position is on.
    fn line_ends(&self, pos: usize) -> (usize, usize) {
        let Some(p) = self.para_at(pos) else { return (0, 0) };
        let c = CCursor::new(pos.saturating_sub(p.start).min(p.chars));
        let begin = p.galley.cursor_begin_of_row(&c).index.0.min(p.chars);
        let end = p.galley.cursor_end_of_row(&c).index.0.min(p.chars);
        (p.start + begin, p.start + end)
    }

    /// The paragraph a position is in, as `[from, to)`.
    fn paragraph_ends(&self, pos: usize) -> (usize, usize) {
        self.para_at(pos).map_or((0, 0), |p| (p.start, p.end()))
    }

    /// The word a position is in or at the start of, as `[from, to)`.
    fn word_ends(&self, pos: usize) -> (usize, usize) {
        let Some(p) = self.para_at(pos) else { return (pos, pos) };
        let chars: Vec<char> = p.source.text().chars().collect();
        let at = pos.saturating_sub(p.start).min(chars.len());
        let kind = |i: usize| chars.get(i).map(|c| class(*c));
        let here = kind(at).or_else(|| at.checked_sub(1).and_then(kind));
        let Some(here) = here else { return (pos, pos) };
        let mut a = at.min(chars.len());
        while a > 0 && kind(a - 1) == Some(here) {
            a -= 1;
        }
        let mut b = at;
        while kind(b) == Some(here) {
            b += 1;
        }
        (p.start + a, p.start + b.max(a))
    }

    /// Where Ctrl+Left goes from a position: the start of this word or the one before.
    fn word_left(&self, pos: usize) -> usize {
        let Some(p) = self.para_at(pos) else { return 0 };
        let chars: Vec<char> = p.source.text().chars().collect();
        let mut i = pos.saturating_sub(p.start).min(chars.len());
        if i == 0 {
            return pos.saturating_sub(1);
        }
        while i > 0 && chars.get(i - 1).is_some_and(|c| class(*c) != 2) {
            i -= 1;
        }
        while i > 0 && chars.get(i - 1).is_some_and(|c| class(*c) == 2) {
            i -= 1;
        }
        p.start + i
    }

    /// Where Ctrl+Right goes from a position: the end of this word or the next.
    fn word_right(&self, pos: usize) -> usize {
        let Some(p) = self.para_at(pos) else { return 0 };
        let chars: Vec<char> = p.source.text().chars().collect();
        let mut i = pos.saturating_sub(p.start).min(chars.len());
        if i >= chars.len() {
            return (pos + 1).min(self.len());
        }
        while chars.get(i).is_some_and(|c| class(*c) != 2) {
            i += 1;
        }
        while chars.get(i).is_some_and(|c| class(*c) == 2) {
            i += 1;
        }
        p.start + i
    }
}

/// Move the rows of a paragraph laid out at the left to where `align` puts them in `room`, each by
/// the whole number of the screen's pixels nearest, and never beyond the room. `reach` is how far
/// right, in the galley, a picture of a row is drawn (by its row): a picture that starts a row
/// stands right of its unseen character, past the row's glyphs (`Layout::lay`, #792), and counts
/// in the row's width. How far each row moved, by row.
///
/// It is laid out left and moved after, not laid out with epaint's own alignment
/// (`LayoutJob::halign`): epaint 0.37.0 lines a centred or right row up by its first glyph that
/// isn't a space and leaves out the room before that glyph, and a picture is exactly such room
/// (before an unseen character, see `Layout::lay`), so a picture alone on a centred line would
/// stand its own width left of the middle. What this counts on, in epaint 0.37.0: a row stands at
/// `pos` in the galley and is `size` wide, the room before its first glyph and the spaces after
/// its last included (`PlacedRow::rect`); `pos.x` is 0 except in a paragraph too wide for the room
/// with nowhere to break it, where it holds the room before the first glyph, so the shift is added
/// to it; an empty row is 0 wide, so its caret stands in the middle or at the right edge; a row
/// that wraps keeps every space it wraps after, and the caret, a click and the selection go by a
/// glyph's `pos` and `advance_width`, which can be changed for a space, while the painting goes by
/// the mesh made before, where a space is nothing but its underline, drawn after the letters
/// (`RowVisuals::glyph_vertex_range`). The caret, a click, the selection and the painting all add
/// `pos`, so only the galley's bounds are made again here, as epaint makes them. To be checked
/// again when egui is upgraded.
fn align_rows(galley: &mut Arc<Galley>, align: Align, room: f32, ppp: f32, reach: &[(usize, f32)]) -> Vec<f32> {
    let part = match align {
        Align::Left => return Vec::new(),
        Align::Center => 0.5,
        Align::Right => 1.0,
    };
    let g = Arc::make_mut(galley);
    let wrapped = g.rows.len().saturating_sub(1);
    let mut shifts = Vec::with_capacity(g.rows.len());
    for (i, row) in g.rows.iter_mut().enumerate() {
        // A row that wraps ends with the space it was broken at, which is not counted. The last
        // row's spaces are counted on purpose: a paragraph's last space, and a space after
        // another, are sent as `&nbsp;` (`mailcraft_mime_model::rich`), which a reader's
        // `text-align` counts, so the line is drawn where the recipient will see it.
        let last = row.glyphs.iter().rev().find(|c| !c.chr.is_whitespace());
        let glyphs = match last {
            Some(c) if i < wrapped => c.max_x(),
            _ => row.size.x,
        };
        let end = reach.iter().filter(|(r, _)| *r == i).fold(glyphs, |end, (_, x)| end.max(x - row.pos.x));
        let free = (room - row.pos.x - end).max(0.0) * ppp;
        let shift = (free * part).round().min(free.floor()) / ppp;
        row.pos.x += shift;
        shifts.push(shift);
        // The spaces it wraps after that would reach beyond the room stand at its edge, none of
        // them wide, as a word processor keeps them: the caret goes through them there, where a
        // click reaches and the selection is drawn.
        let edge = (room - row.pos.x).max(end);
        if i < wrapped && row.size.x > edge {
            let row = Arc::make_mut(&mut row.row);
            for c in row.glyphs.iter_mut().rev().take_while(|c| c.chr.is_whitespace()) {
                c.pos.x = c.pos.x.min(edge);
                c.advance_width = c.advance_width.min(edge - c.pos.x).max(0.0);
            }
            row.size.x = edge;
            // Their underline ends where they do.
            let v = &mut row.visuals;
            let letters = v.glyph_vertex_range.clone();
            for (i, x) in v.mesh.vertices.iter_mut().enumerate() {
                if !letters.contains(&i) {
                    x.pos.x = x.pos.x.min(edge);
                }
            }
            v.mesh_bounds = v.mesh.calc_bounds();
        }
    }
    g.rect = g.rows.iter().fold(Rect::ZERO, |r, row| r | row.rect());
    g.mesh_bounds = g.rows.iter().fold(Rect::NOTHING, |r, row| r | row.visuals.mesh_bounds.translate(row.pos.to_vec2()));
    shifts
}

/// The alignment Mod and `key` gives a paragraph of the body: left, centre or right for L, E and
/// R, and none in the browser (`browser`), which keeps those keys: eframe 0.37 lets it act on them
/// (Ctrl+L and Ctrl+E go to its address bar or its search, Ctrl+R loads the page again) and passes
/// them on too, so the paragraph would change behind what the browser does. The buttons align it
/// there.
pub(crate) fn align_key(key: Key, browser: bool) -> Option<&'static str> {
    match key {
        _ if browser => None,
        Key::L => Some("left"),
        Key::E => Some("center"),
        Key::R => Some("right"),
        _ => None,
    }
}

/// What a character is for moving by words: 0 blank, 1 punctuation, 2 part of a word.
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphanumeric() || c == '_' || c == '\'' {
        2
    } else {
        1
    }
}

/// The size a picture is shown at, in points (a CSS pixel each), within `room`: the width the
/// owner gave it or its own, its height in proportion.
fn size_of(ctx: &egui::Context, p: &Picture, room: f32) -> Vec2 {
    let [w, h] = own_size(ctx, p);
    let width = p.width.map_or(w, f32::from).min(room).max(8.0);
    vec2(width, (width * h / w).clamp(4.0, 2000.0))
}

/// A picture's own size in pixels, or a stand-in when it can't be read; never zero.
pub(super) fn own_size(ctx: &egui::Context, p: &Picture) -> [f32; 2] {
    let frame = crate::reading::images::frame(ctx);
    let own = crate::reading::images::Pictures::of(ctx).lock().ok().and_then(|mut c| c.size(&p.data, frame));
    own.map_or([120.0, 40.0], |[w, h]| [w.max(1) as f32, h.max(1) as f32])
}

/// The widest the corner of picture `id` makes it, in a body `room` wide; `None` when it has no
/// corner there: a signature's pictures are sized in File › Signatures, even in a message.
fn widest(which: Which, id: u32, room: f32) -> Option<f32> {
    match which {
        Which::Signature => Some(f32::from(mailcraft_model::signature::MAX_WIDTH)),
        Which::Message => (id >= mailcraft_model::pictures::FIRST_ID).then(|| room.min(f32::from(mailcraft_model::pictures::MAX_SHOWN_WIDTH))),
    }
}

/// A short fingerprint of the pictures' ids and widths, so that the layout follows them.
fn pictures_key(pictures: &[Picture]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for p in pictures {
        (p.id, p.width, std::sync::Arc::as_ptr(&p.data)).hash(&mut h);
    }
    h.finish()
}

/// A key for the colours of `t` that a paragraph's laid-out text keeps ([`text_format`] and the
/// pasted tables'), so a layout made in other colours isn't drawn on.
fn ink_key(t: &Tokens) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (t.dark, t.high_contrast, t.text, t.accent_text, t.surface, t.border).hash(&mut h);
    h.finish()
}

/// The layout of the body, kept from frame to frame.
fn store(ctx: &egui::Context, id: egui::Id) -> Arc<Mutex<Layout>> {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<Arc<Mutex<Layout>>>(id.with("layout")).clone())
}

pub(crate) fn selected_spelling(app: &MailApp, ctx: &egui::Context, locale: &str) -> Option<(spelling::Issue, usize)> {
    let (selection, _) = now(app, Which::Message)?;
    let store = store(ctx, id(app));
    let mut layout = store.lock().ok()?;
    let now = ctx.input(|input| input.time);
    let paragraph = layout.para_at_mut(selection.start())?;
    // On demand, including when as-you-type checking is off.
    paragraph.ensure(app, locale, now);
    let start = paragraph.start;
    let checked = paragraph.spelling.as_ref().filter(|checked| checked.locale == locale && checked.rev == app.spelling_rev)?;
    let issue = checked.issues.iter().find(|issue| start + issue.span.start == selection.start() && start + issue.span.end == selection.end())?;
    Some((issue.clone(), start))
}

/// Squiggles drawn in the last paint of this message, for tests.
#[cfg(test)]
pub(crate) fn spelling_marks(ctx: &egui::Context, app: &MailApp) -> usize {
    store(ctx, id(app)).lock().map_or(0, |layout| layout.spelling_marks)
}

/// Paragraphs the last paint sent to the spelling host, for tests.
#[cfg(test)]
pub(crate) fn spelling_checks(ctx: &egui::Context, app: &MailApp) -> usize {
    store(ctx, id(app)).lock().map_or(0, |layout| layout.spelling_checks)
}

#[cfg(test)]
pub(crate) fn preedit(app: &MailApp, ctx: &egui::Context) -> String {
    ctx.data(|data| data.get_temp::<State>(id(app).with("state"))).map_or_else(String::new, |state| state.preedit)
}

pub(crate) fn reveal_spelling(app: &MailApp, ctx: &egui::Context) {
    let which = if app.session.signature_edit.is_some() { Which::Signature } else { Which::Message };
    ctx.data_mut(|data| data.insert_temp(which.id(app).with("reveal-spelling"), true));
}

/// The body [`spelling_selection_rect`] is about: the signature's being edited, else that of the
/// message being written, in the window it is in. (Another one may be in the reading pane.)
pub(crate) fn body_rect(app: &MailApp) -> Option<Rect> {
    if app.session.signature_edit.is_some() {
        return app.hit.rect("signatureBody", 0);
    }
    let window = app.session.compose_id().and_then(|c| app.windows.of_compose(c)).unwrap_or(0);
    app.hit.rect_in(window, "composeBody", 0)
}

/// The part of that body on screen, where the Find box goes.
pub(crate) fn shown_body(app: &MailApp, ctx: &egui::Context) -> Option<Rect> {
    let which = if app.session.signature_edit.is_some() { Which::Signature } else { Which::Message };
    let kept = store(ctx, which.id(app));
    let visible = kept.lock().unwrap_or_else(|e| e.into_inner()).visible?;
    Some(body_rect(app)?.intersect(visible)).filter(|r| r.is_positive())
}

/// Where `[from, to)` sits on screen, from the layout painted this frame: over the whole width of
/// the body when it goes on over a line's end. `None` when that text is not on screen (a Subject
/// word, the body has not been drawn yet, or the span is scrolled out of the body's visible clip).
pub(crate) fn spelling_selection_rect(app: &MailApp, ctx: &egui::Context, from: usize, to: usize) -> Option<Rect> {
    if to <= from {
        return None;
    }
    let which = if app.session.signature_edit.is_some() { Which::Signature } else { Which::Message };
    let body = body_rect(app)?;
    let kept = store(ctx, which.id(app));
    let layout = kept.lock().unwrap_or_else(|e| e.into_inner());
    let (start, end) = (layout.caret(from), layout.caret(to));
    let mut rect = start.union(end);
    if end.center().y > start.max.y {
        rect = Rect::from_x_y_ranges(0.0..=body.width(), rect.y_range());
    }
    let rect = rect.translate(body.min.to_vec2());
    let shown = rect.intersect(layout.visible?);
    (shown.height() >= 1.0).then_some(shown)
}

/// How many paragraphs of the current message's body were laid out since the window opened, for tests.
#[cfg(test)]
pub(crate) fn laid(ctx: &egui::Context, app: &MailApp) -> usize {
    store(ctx, id(app)).lock().map_or(0, |l| l.laid)
}

/// Where the caret stands at `pos` of the text `which` names, in the body (from its top left
/// corner), as it was last laid out; for tests.
#[cfg(test)]
pub(crate) fn caret_rect(ctx: &egui::Context, app: &MailApp, which: Which, pos: usize) -> Rect {
    store(ctx, which.id(app)).lock().map_or(Rect::NOTHING, |l| l.caret(pos))
}

/// The position a point of the body (from its top left corner) puts the caret at; for tests.
#[cfg(test)]
pub(crate) fn hit_at(ctx: &egui::Context, app: &MailApp, which: Which, at: Vec2) -> usize {
    store(ctx, which.id(app)).lock().map_or(0, |l| l.hit(at))
}

/// Where each row of the text `which` names begins and where its last letter ends, in the body
/// (a space a row was broken at is not counted); for tests.
#[cfg(test)]
pub(crate) fn row_ends(ctx: &egui::Context, app: &MailApp, which: Which) -> Vec<(f32, f32)> {
    let store = store(ctx, which.id(app));
    let Ok(layout) = store.lock() else { return Vec::new() };
    let ends = |p: &Para, row: &egui::epaint::text::PlacedRow| {
        let first = row.glyphs.first().map_or(0.0, |g| g.pos.x);
        let last = row.glyphs.iter().rev().find(|g| !g.chr.is_whitespace()).map_or(first, |g| g.max_x());
        (p.indent() + row.pos.x + first, p.indent() + row.pos.x + last)
    };
    layout.paras.iter().flat_map(|p| p.galley.rows.iter().map(move |row| ends(p, row))).collect()
}

/// Where the link under a point of the body (from its top left corner) leads; for tests.
#[cfg(test)]
pub(crate) fn link_under(ctx: &egui::Context, app: &MailApp, which: Which, at: Vec2) -> Option<String> {
    store(ctx, which.id(app)).lock().ok()?.link_at(at)
}

/// A picture's corner being dragged: the picture, the corner (top left, top right, bottom left,
/// bottom right), the width it has so far, and whether Escape gave the drag up (it then sets
/// nothing, and the button is still the drag's until it comes up).
#[derive(Clone, Copy, Debug)]
struct Resizing {
    id: u32,
    corner: usize,
    width: f32,
    cancelled: bool,
}

/// A rectangle's corners: top left, top right, bottom left, bottom right.
fn corners(r: Rect) -> [egui::Pos2; 4] {
    [r.left_top(), r.right_top(), r.left_bottom(), r.right_bottom()]
}

/// What `ui.inspect` calls the corner `i` of a selected picture: the bottom right one is
/// `pictureCorner`, as it was when it was the only one.
const CORNER_NAMES: [&str; 4] = ["pictureCornerTopLeft", "pictureCornerTopRight", "pictureCornerBottomLeft", "pictureCorner"];

/// The picture `r` shown `width` wide in proportion, from the corner opposite corner `i`, which
/// stays where it is; on a centred line (`align`) about its middle across, and on a right-aligned
/// one from its right edge, which it keeps once the line is laid out again.
pub(super) fn sized_from(r: Rect, i: usize, width: f32, align: Align) -> Rect {
    let size = vec2(width, width * r.height() / r.width().max(1.0));
    let x = match align {
        Align::Center => r.center().x - size.x / 2.0,
        Align::Right => r.max.x - size.x,
        _ if i % 2 == 1 => r.min.x,
        _ => r.max.x - size.x,
    };
    let y = if i >= 2 { r.min.y } else { r.max.y - size.y };
    Rect::from_min_size(egui::pos2(x, y), size)
}

/// What the body remembers between frames besides its layout.
#[derive(Clone, Default)]
struct State {
    spelling_menu: Option<spelling::Suggestions>,
    /// The link under the last right click, when it is one of the original that opens without its
    /// tracking codes: its menu offers the address as written.
    original_link: Option<String>,
    spelling_typed_until: f64,
    /// Where the caret goes up and down from (the column it was in before it went up or down).
    column: Option<f32>,
    /// The zoom [`State::column`] was measured at: a new zoom lays the lines out anew, and the
    /// column is measured again from where the caret is then.
    column_zoom: u32,
    /// What the pointer took where it went down, for dragging a selection from there.
    anchor: Option<Anchor<usize>>,
    /// What an input method is composing, not yet typed.
    preedit: String,
    /// A picture's corner being dragged.
    resizing: Option<Resizing>,
    /// The selection as the body last saw it, and whether the owner made it here ([`own`]).
    seen: Option<Selection>,
    mine: bool,
    /// What was last put in the primary selection, `[from, to)`; `None` once nothing is selected.
    told: Option<(usize, usize)>,
    /// The table cell being typed in.
    cell: Option<CellEdit>,
    /// What was typed after a Tab, an undo or a redo in its frame: it goes into the cell open in
    /// the next frame, after the Tab or the undo did its part.
    carried: Vec<egui::Event>,
}

/// Typing in a cell: the table's place in the text, the cell (row, place in it), whether it has
/// changed the text yet (further changes are one step with that one), and, until the box has
/// shown once, where the pointer pressed.
#[derive(Clone, Copy)]
struct CellEdit {
    place: usize,
    cell: (usize, usize),
    changed: bool,
    new: bool,
    click: Option<egui::Pos2>,
}

/// What the keyboard and the pointer do to the text, as the command that does it.
struct Ask {
    command: &'static str,
    params: Value,
}

fn ask(command: &'static str, params: Value) -> Option<Ask> {
    Some(Ask { command, params })
}

fn select(anchor: usize, head: usize) -> Option<Ask> {
    ask("compose.select", json!({"from": anchor, "to": head}))
}

/// The text `which` names, and whether it is plain.
fn body(app: &MailApp, which: Which) -> Option<(&RichBody, bool)> {
    match which {
        Which::Message => app.session.compose.as_ref().map(|c| (&c.body, c.format == mailcraft_engine::BodyFormat::Plain)),
        Which::Signature => app.session.signature_edit.as_ref().map(|e| (&e.body, false)),
    }
}

/// The pictures the text `which` names may show.
fn pictures(app: &MailApp, which: Which) -> Vec<Picture> {
    match which {
        // The signature's, and those the owner put in the text (#547).
        Which::Message => app
            .session
            .compose
            .as_ref()
            .map(|c| c.signature.iter().flat_map(|s| s.pictures.iter()).chain(c.pictures.iter()).cloned().collect())
            .unwrap_or_default(),
        Which::Signature => app.session.signature_edit.as_ref().map(|e| e.signature.pictures().to_vec()).unwrap_or_default(),
    }
}

/// The signature's own HTML while the message shows it as it goes out, under the text in place of
/// its simpler copy ([`crate::compose`] draws it): an unedited HTML signature, unless the owner
/// chose to edit it as text (`compose.signatureAsText`).
pub(crate) fn html_signature(app: &MailApp) -> Option<&str> {
    app.session.compose.as_ref()?.signature_html_shown()
}

/// Whether the signature is drawn under the text as its HTML, not laid out in the text: the one
/// test for it, so that the room kept under the text and the signature drawn there agree.
pub(crate) fn signature_below_text(app: &MailApp) -> bool {
    html_signature(app).is_some()
}

/// Whether the message being written has a signature laid out in its text (not one drawn under it
/// as its HTML).
pub(crate) fn signature_in_text(app: &MailApp) -> bool {
    app.session.compose.as_ref().is_some_and(|c| c.body.text().paragraphs().iter().any(|p| p.signature)) && !signature_below_text(app)
}

/// The signature's own HTML while it is still unedited: an HTML signature that ends an HTML
/// message with text before it, shown as it goes out or as its simpler copy.
pub(crate) fn unedited_html_signature(app: &MailApp) -> Option<&str> {
    let c = app.session.compose.as_ref()?;
    let html = c.signature.as_ref()?.html.as_deref()?;
    let paragraphs = c.body.text().paragraphs();
    let ends = paragraphs.first().is_some_and(|p| !p.signature) && paragraphs.last().is_some_and(|p| p.signature);
    (c.format == mailcraft_engine::BodyFormat::Html && ends && c.signature_unedited()).then_some(html)
}

/// The paragraph holding a signature's picture to draw left of the rest of the signature, as it
/// goes out (#2068): in a message in HTML whose signature is laid out with its picture beside the
/// text, the signature's first paragraph when it holds that picture alone and more of the
/// signature follows it.
fn beside(app: &MailApp, which: Which, plain: bool, all: &[Paragraph]) -> Option<usize> {
    if which != Which::Message || plain {
        return None;
    }
    let inserted = app.session.compose.as_ref()?.signature.as_ref()?;
    if inserted.layout != mailcraft_model::signature::Layout::PictureLeft {
        return None;
    }
    let lead = all.iter().position(|p| p.signature)?;
    let p = all.get(lead)?;
    // The picture alone in its paragraph and first in it: no other picture, table or text, no
    // manual line break (whitespace to `trim`, but a line of its own beside the picture), and no
    // spaces before it (they would push it into the text beside it; they go out in the text).
    let alone = p.runs.first().is_some_and(|r| r.picture.is_some())
        && p.runs.iter().filter(|r| r.picture.is_some()).count() == 1
        && p.runs.iter().all(|r| r.picture.is_some() || (!r.is_object() && !r.text.contains(LINE_BREAK) && r.text.trim().is_empty()));
    // And at the left margin, where it goes out (the first cell of the table): a centred,
    // right-aligned or indented picture paragraph is drawn as it stands.
    let at_margin = p.align == Align::Left && indent_of(p) == 0.0;
    (alone && at_margin && all.get(lead + 1).is_some_and(|n| n.signature)).then_some(lead)
}

/// The selection, the caret and whether the text is plain.
fn now(app: &MailApp, which: Which) -> Option<(Selection, bool)> {
    body(app, which).map(|(b, plain)| (b.selection(), plain))
}

/// The body in the room `ui` has, at least `min_height` tall. `take_focus`: it gets the keyboard
/// now (a reply that just opened).
pub(crate) fn show(app: &mut MailApp, ui: &mut Ui, min_height: f32, take_focus: bool) {
    show_doc(app, ui, Which::Message, min_height, take_focus);
}

/// The text `which` names, edited. The message's body is only drawn while a signature is open:
/// the editing commands are the signature's then.
pub(crate) fn show_doc(app: &mut MailApp, ui: &mut Ui, which: Which, min_height: f32, take_focus: bool) {
    let ctx = ui.ctx().clone();
    // Once a frame, as the reading pane does: what the threads brought in is taken in and given
    // to egui, so a font chosen here is drawn in a frame or two.
    crate::fonts::tick(&ctx);
    // On a light page, in the light theme's colours, when the owner asked for one (#2172).
    let t = if crate::reading::on_light_page(app, crate::reading::Place::Quote) { Tokens::light_of(&ctx) } else { Tokens::get(&ctx) };
    let id = which.id(app);
    ctx.data_mut(|d| d.insert_temp(id.with(BODY), true));
    let width = ui.available_width().max(40.0);
    let Some((_, plain)) = now(app, which) else { return };
    let editable = which == Which::Signature || app.session.signature_edit.is_none();
    let shown = pictures(app, which);
    let zoom = zoom_of(app, which);
    let key = LayoutKey {
        width: width as u32,
        zoom: zoom.to_bits(),
        dark: t.dark,
        scale: ctx.pixels_per_point().to_bits(),
        plain,
        pictures: pictures_key(&shown),
        marks: app.ui.show_formatting_marks,
        fonts: crate::fonts::generation(&ctx),
        ink: ink_key(&t),
    };
    let store = store(&ctx, id);
    let mut layout = store.lock().unwrap_or_else(|e| e.into_inner());
    let resync = |layout: &mut Layout, app: &MailApp| {
        if let Some((b, _)) = body(app, which) {
            let all = b.text().paragraphs();
            // An HTML signature drawn as it goes out is not in the text laid out here.
            let html = which == Which::Message && signature_below_text(app);
            let end = if html { all.iter().position(|p| p.signature).unwrap_or(all.len()) } else { all.len() };
            let all = all.get(..end).unwrap_or(all);
            layout.sync(&ctx, all, &shown, beside(app, which, plain, all), key, &t, width);
        }
    };
    resync(&mut layout, app);

    let (rect, _) = ui.allocate_exact_size(vec2(width, layout.height.max(min_height)), Sense::hover());
    // Ctrl with the wheel over the message being written zooms it, as over one being read (#2484):
    // the next frame lays it out at the new size.
    if which == Which::Message && ui.rect_contains_pointer(rect) {
        crate::reading::wheel_zoom(app, ui);
    }
    let resp = ui.interact(rect, id, if editable { Sense::click_and_drag() } else { Sense::hover() });
    app.hit.add(if which == Which::Message { "composeBody" } else { "signatureBody" }, 0, rect);
    let origin = rect.min;
    let state_id = id.with("state");
    let mut st: State = ctx.data(|d| d.get_temp(state_id)).unwrap_or_default();
    if st.column_zoom != key.zoom {
        (st.column, st.column_zoom) = (None, key.zoom);
    }
    // Changed since the last frame, by a command from elsewhere (an agent's or a script's
    // `compose.select`, the ribbon's): not selected by the owner here.
    own(app, which, &mut st, None);
    if editable && (take_focus || (which == Which::Message && app.take_body_focus()) || (which == Which::Signature && app.take_signature_focus())) {
        resp.request_focus();
    }
    let mut reveal = ctx.data_mut(|d| d.remove_temp::<bool>(id.with("reveal-spelling")).unwrap_or_default());
    let spelling_locale = (editable && which == Which::Message).then(|| spelling::locale(app, &ctx)).flatten();
    let spelling_time = ctx.input(|input| input.time);
    let capital_language = if editable && which == Which::Message {
        spelling_locale.clone().or_else(|| spelling::writing_locale(app, &ctx)).filter(|locale| !locale.is_empty())
    } else {
        None
    };

    // A selected picture is made wider or narrower by any of its four corners: only its outline
    // follows the pointer (every paragraph is laid out again for a new width), from the corner
    // opposite the one held, and the width is set once the button is let go. Escape while a
    // corner is held puts the picture back as it was and does nothing else. (egui ends the drag
    // on Escape itself, in the same pass: the press is taken before the corners are asked. Until
    // the button comes up, a press of Escape again is the drag's too, and does nothing.)
    if let Some(z) = st.resizing.as_mut()
        && crate::keys::take_escape_any(&ctx, ui.layer_id())
    {
        z.cancelled = true;
    }
    if editable
        && let Some((sel, _)) = now(app, which)
        && let Some((pid, r)) = layout.selected_picture(sel)
        && let Some(most) = widest(which, pid, width)
    {
        let align = layout.align_at(sel.start());
        let r = r.translate(origin.to_vec2());
        for (i, (at, name)) in corners(r).into_iter().zip(CORNER_NAMES).enumerate() {
            let corner = Rect::from_center_size(at, vec2(10.0, 10.0));
            let handle = ui.interact(corner, id.with(("corner", pid, i)), Sense::drag());
            app.hit.add(name, u64::from(pid), corner);
            if handle.hovered() || handle.dragged() {
                ctx.set_cursor_icon(if i == 0 || i == 3 { egui::CursorIcon::ResizeNwSe } else { egui::CursorIcon::ResizeNeSw });
            }
            // (A right corner widens the picture going right, a left one going left; on a
            // centred line by twice as much, since it grows on both sides.)
            let outward = if i % 2 == 1 { 1.0 } else { -1.0 } * if align == Align::Center { 2.0 } else { 1.0 };
            // (The primary button's, as a click's: Escape's hold on a drag ends when it comes up.
            // The resize is a drag the primary button started by its press on the corner: one
            // another button started is nothing, though the primary button was down already or
            // is pressed as well. A corner senses drags alone, so egui starts one as it is pressed.)
            let primary = egui::PointerButton::Primary;
            if handle.drag_started() && ui.input(|i| i.pointer.button_pressed(primary)) && st.resizing.is_none() {
                st.resizing = Some(Resizing { id: pid, corner: i, width: r.width(), cancelled: false });
            }
            if handle.dragged_by(primary)
                && let Some(z) = st.resizing.as_mut()
                && !z.cancelled
                && z.id == pid
                && z.corner == i
            {
                z.width = (z.width + outward * handle.drag_delta().x).clamp(8.0, most);
            }
            // (A drag given up stays until the button comes up, below.)
            // A drag that ends however it ends (egui ends one on Escape with Shift, too) is let go
            // of; only the primary button coming up sets the width.
            if handle.drag_stopped()
                && st.resizing.is_some_and(|z| !z.cancelled && z.id == pid && z.corner == i)
                && let Some(z) = st.resizing.take()
                && handle.drag_stopped_by(primary)
                && (z.width.round() - r.width().round()).abs() >= 1.0
            {
                let command = if which == Which::Signature { "signature.picture.set" } else { "compose.picture.set" };
                let _ = app.run(command, json!({"id": z.id, "width": z.width.round() as u16}));
            }
        }
    }
    // The drag is kept while its picture stays selected, so letting go still sets the width
    // on a frame that did not move the corner. A command that moves the selection while the
    // corner is held drops it, and a click in the text places the caret again.
    if let Some(z) = st.resizing {
        let still = now(app, which).and_then(|(sel, _)| layout.selected_picture(sel)).is_some_and(|(id, _)| id == z.id);
        if !still {
            st.resizing = None;
        }
    }
    // A drag given up by Escape is the button's until it comes up: it neither sizes nor selects.
    // None is left once the button is up, whatever ended it.
    if st.resizing.is_some() && !ui.input(|i| i.pointer.primary_down()) {
        st.resizing = None;
    }
    // (Said once the drag is known to go on: an Escape in the pass after it ended is the window's.)
    if st.resizing.is_some() {
        crate::keys::hold_escape(&ctx, ui.layer_id(), id);
    }

    // The pointer: a click puts the caret, or selects a picture; a drag selects, a double click a
    // word and a triple click the paragraph as the button goes down, and a drag from them goes on
    // by words or paragraphs, keeping that one; Shift and a click selects from where the
    // selection started. Asked in every pass, so that every click is counted.
    let unit = crate::clicks::pressed(&ctx).unwrap_or(Unit::Char);
    // The table whose strips show: the one the pointer is over (or over its strips), only then,
    // so that a table being typed in looks as it will be sent.
    let grow = if editable && body(app, which).is_some_and(|(_, plain)| !plain) {
        ctx.pointer_hover_pos().and_then(|p| layout.table_near(p - origin))
    } else {
        None
    };
    if editable
        && st.resizing.is_none()
        && let Some(pointer) = resp.interact_pointer_pos()
        && let Some((sel, _)) = now(app, which)
    {
        let at = layout.hit(pointer - origin);
        let on = layout.char_under(pointer - origin).unwrap_or(at);
        let (pressed, shift) = ui.input(|i| (i.pointer.primary_pressed(), i.modifiers.shift));
        // A press on a strip that grows a table is the strip's (`grow_table`).
        let local = (pointer - origin).to_pos2();
        let on_strip = grow.and_then(|place| layout.grow_strips(place)).is_some_and(|(right, below)| right.contains(local) || below.contains(local));
        let pressed = pressed && !on_strip;
        // A press in a table's cell types in it; one on its outline takes the whole table.
        if pressed
            && !shift
            && let Some((place, cell)) = layout.cell_hit(pointer - origin)
        {
            st.cell = Some(CellEdit { place, cell, changed: false, new: true, click: Some(pointer) });
            st.carried.clear();
            st.anchor = None;
            // (The table is selected for the commands that act on it, not for the owner: the
            // primary selection is not given the whole table for a click in a cell.)
            let _ = app.execute("compose.select", json!({"from": place, "to": place + 1}));
            own(app, which, &mut st, None);
        } else if pressed {
            st.cell = None;
            st.carried.clear();
        }
        let in_cell = st.cell.is_some();
        let object = if pressed && !shift && !in_cell {
            layout.picture_hit(pointer - origin).map(|(place, _, _)| place).or_else(|| layout.table_hit(pointer - origin))
        } else {
            None
        };
        let under = |unit: Unit| match unit {
            Unit::Char => (at, at),
            Unit::Word => layout.word_ends(on),
            Unit::Paragraph => layout.paragraph_ends(at),
        };
        let asked = if in_cell {
            None
        } else if let Some(place) = object {
            st.anchor = None;
            resp.request_focus();
            select(place, place + 1)
        // A press let go of in the same frame (a tap on a touchpad) is a press all the same.
        } else if pressed && (resp.is_pointer_button_down_on() || resp.clicked()) {
            let anchor = if shift { Anchor::new(Unit::Char, (sel.anchor, sel.anchor)) } else { Anchor::new(unit, under(unit)) };
            st.anchor = Some(anchor);
            resp.request_focus();
            let (a, b) = anchor.reach(under(anchor.unit));
            select(a, b)
        } else if resp.dragged() {
            reveal = true;
            st.anchor.map(|a| a.reach(under(a.unit))).filter(|ends| *ends != (sel.anchor, sel.head)).and_then(|(a, b)| select(a, b))
        } else {
            None
        };
        if let Some(Ask { command, params }) = asked {
            let _ = app.execute(command, params);
            st.column = None;
            own(app, which, &mut st, Some(command));
        }
        // Format Painter: the look it copied goes on what the pointer has just selected.
        if (resp.drag_stopped() || resp.clicked()) && body(app, which).is_some_and(|(b, _)| b.painter().is_some() && !b.selection().is_empty()) {
            let _ = app.run("edit.formatPainter", json!({"apply": true}));
            own(app, which, &mut st, Some("edit.formatPainter"));
        }
    }
    // A middle click on X11 and Wayland pastes the primary selection where the pointer is, as
    // plain text (egui-winit gives the event; elsewhere there is none), through the commands a
    // paste of text takes: its limits, and one step back.
    if editable
        && resp.contains_pointer()
        && let Some((pos, text)) = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                Event::MiddleClickPaste { pos, text } => Some((*pos, text.clone())),
                _ => None,
            })
        })
    {
        let pos = ctx.layer_transform_from_global(ui.layer_id()).map_or(pos, |from_global| from_global * pos);
        resp.request_focus();
        if app.execute("compose.select", json!({"from": layout.hit(pos - origin)})).is_ok() {
            let _ = app.run("edit.paste", json!({"text": text}));
        }
        resync(&mut layout, app);
        (st.anchor, st.column, reveal) = (None, None, true);
        own(app, which, &mut st, Some("edit.paste"));
    }
    if resp.hovered() && editable {
        ctx.set_cursor_icon(egui::CursorIcon::Text);
        if let Some(url) = ui.input(|i| i.pointer.hover_pos()).and_then(|p| layout.link_at(p - origin)) {
            // A plain click edits the link's text, so the link is followed with the command key
            // held, as in Outlook and Word; the tip says so under the address.
            let (held, shift) = ui.input(|i| (i.modifiers.command, i.modifiers.shift));
            if held {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            // A link of the original opens without its tracking codes; the owner's as written.
            let clean = (which == Which::Message).then(|| crate::links::from_original(app, &url)).flatten();
            if held && !shift && resp.clicked() {
                ctx.open_url(egui::OpenUrl::new_tab(clean.clone().unwrap_or_else(|| url.clone())));
            }
            let key = if ctx.os() == egui::os::OperatingSystem::Mac { "\u{2318}" } else { "Ctrl" };
            let how = crate::i18n::fmt(tl!("{key}+click to open the link"), &[("key", key)]);
            resp.clone().on_hover_text(match clean {
                Some(clean) => format!("{clean}\n{}\n{how}", crate::links::removed()),
                None => format!("{url}\n{how}"),
            });
        }
    }
    // A right click: the caret goes where it is, unless that is on the selection; then the text's
    // menu, whose items do what their keys do (`crate::text_menu`).
    if editable {
        let secondary = resp.secondary_clicked();
        if secondary {
            st.original_link = ui
                .input(|input| input.pointer.interact_pos())
                .and_then(|pointer| layout.link_at(pointer - origin))
                .filter(|url| which == Which::Message && crate::links::from_original(app, url).is_some())
                .map(|url| url.to_string());
            st.spelling_menu = (|| {
                let locale = spelling_locale.as_deref()?;
                let pointer = ui.input(|input| input.pointer.interact_pos())?;
                let at = layout.char_under(pointer - origin)?;
                let index = layout.paras.partition_point(|p| p.start <= at).checked_sub(1)?;
                let (issue, start) = {
                    let p = layout.paras.get_mut(index)?;
                    let start = p.start;
                    // On demand, including when as-you-type checking is off.
                    p.ensure(app, locale, spelling_time);
                    let issue = p.spelling.as_ref()?.issues.iter().find(|issue| issue.span.contains(&(at - start)))?.clone();
                    (issue, start)
                };
                let host = app.services.spelling.as_deref()?;
                Some(spelling::Suggestions::new(host, locale, issue, start, app.ui.custom_dictionary.as_slice()))
            })();
        }
        if resp.hovered()
            && ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
            && let (Some(pointer), Some((sel, _))) = (ui.input(|i| i.pointer.interact_pos()), now(app, which))
            && let at = layout.hit(pointer - origin)
            && (sel.is_empty() || at < sel.start() || at > sel.end())
        {
            let _ = app.execute("compose.select", json!({"from": at, "to": at}));
            st.column = None;
        }
        // Both take pictures: a signature, and a message's text since #547.
        let takes = crate::text_menu::Takes::Pictures;
        let mut chosen = None;
        let (selected, plain) = now(app, which).map_or((false, false), |(sel, plain)| (!sel.is_empty(), plain));
        crate::text_menu::body(&resp, selected, takes, plain, |ui| {
            let spelling = st.spelling_menu.as_ref().is_some_and(|suggestions| suggestions.show(ui, &mut chosen));
            let link = st.original_link.as_deref().is_some_and(|url| crate::links::original_items(ui, url));
            spelling || link
        });
        if let Some(choice) = chosen
            && let Some(suggestions) = st.spelling_menu.take()
        {
            match choice {
                spelling::Choice::Replace(word) => suggestions.apply(app, word),
                spelling::Choice::IgnoreAll => {
                    let _ = app.run("ui.dictionary.ignore", json!({"word": suggestions.word()}));
                }
                spelling::Choice::Add => {
                    let _ = app.run("ui.dictionary.add", json!({"word": suggestions.word()}));
                }
            }
            resp.request_focus();
            resync(&mut layout, app);
        }
    }

    // The keyboard.
    // (While a cell is being written in, the keyboard is the cell's, from the frame its press
    // began it: the body never takes what is typed for it, which would replace the table.)
    let focused = editable && st.cell.is_none() && (resp.has_focus() || ctx.memory(|m| m.has_focus(id)));
    // What was typed after an undo that took the table away, in the frame of the undo: the
    // message's, before what this frame brings.
    if focused && !st.carried.is_empty() {
        let carried = std::mem::take(&mut st.carried);
        ui.input_mut(|i| {
            let now = std::mem::replace(&mut i.events, carried);
            i.events.extend(now);
        });
    }
    // Coming back to the window: the system's input method is armed again (some desktops leave
    // it off after the window was left, and then nothing typed arrives), and what it was
    // composing when the window was left is forgotten.
    let (left, came_back) = ui.input(|i| {
        let seen = |to: bool| i.events.iter().any(|e| matches!(e, Event::WindowFocused(f) if *f == to));
        (seen(false), seen(true))
    });
    if !focused || left || came_back {
        st.preedit.clear();
    }
    let mut ime_composition = !st.preedit.is_empty();
    if focused {
        ctx.memory_mut(|m| {
            // (While a corner is held, given up or not, Escape is the drag's: the body keeps the
            // keyboard, on the key's repeats too.)
            let escape = st.resizing.is_some();
            m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape })
        });
        let page = ui.clip_rect().height().max(40.0) - 20.0;
        for event in ui.input(|i| i.events.clone()) {
            resync(&mut layout, app);
            let Some((sel, plain)) = now(app, which) else { break };
            // The clipboard's HTML, when a still frame pasted now may be a GIF to come (`web_gif`).
            let mut gif_html: Option<String> = None;
            let asked = match event {
                // (A space may start a list, #973: the engine looks at the paragraph.)
                Event::Text(text) if text == " " => {
                    ask("compose.type", json!({"text": text, "autoList": true, "autoLink": true, "autoCapitalize": true}))
                }
                Event::Text(text) if !text.is_empty() => ask("compose.type", json!({"text": text})),
                Event::Ime(egui::ImeEvent::Commit(text)) => {
                    st.preedit.clear();
                    (!text.is_empty() && text != "\n" && text != "\r").then(|| Ask { command: "compose.type", params: json!({"text": text}) })
                }
                Event::Ime(egui::ImeEvent::Preedit { text, .. }) => {
                    st.preedit = text.chars().take(MAX_PREEDIT).collect();
                    ime_composition |= !st.preedit.is_empty();
                    None
                }
                Event::Copy | Event::Cut if !sel.is_empty() => {
                    // HTML of the set and its text, through the host's clipboard where it has
                    // one that takes HTML (the desktop); egui's takes the text.
                    let cut = matches!(event, Event::Cut);
                    if let Ok(got) = app.execute(if cut { "edit.cut" } else { "edit.copy" }, json!({})) {
                        let text = got.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                        let html = got.get("html").and_then(Value::as_str);
                        let put = match (&app.services.clipboard, html) {
                            (Some(board), Some(html)) => board.put(html, &text),
                            (Some(board), None) => board.put_text(&text),
                            (None, _) => Err(String::new()),
                        };
                        if put.is_err() {
                            ctx.copy_text(text);
                        }
                        reveal = true;
                    }
                    None
                }
                // What is pasted comes as HTML when the clipboard has some (reduced to the set
                // by `edit.paste`, which takes the text egui read instead in a plain-text message
                // and when the HTML comes to no text, a picture alone), else as that text; into a signature, a picture on the
                // clipboard comes as a picture. Nothing to paste changes nothing. What a text's
                // menu read when its Paste was chosen stands for the clipboard (`crate::text_menu`);
                // its Paste Text Only read no HTML, and the text comes alone.
                Event::Paste(text) => {
                    let (html, image) = match crate::text_menu::taken_paste(&ctx, id) {
                        Some(found) => (found.html, None),
                        None => {
                            let board = app.services.clipboard.as_ref();
                            let html = board.and_then(|b| b.html()).filter(|h| !h.trim().is_empty());
                            // Into the message, a picture only when nothing else is on the clipboard (#547),
                            // or when the HTML is that picture alone: a browser's Copy Image puts an
                            // `<img>` of its web address beside the picture itself, which would paste
                            // as a link and a caption (#1217).
                            let alone = html.as_deref().is_some_and(pictures_only) && board.is_some_and(|b| b.has_image());
                            let image = (alone || (text.is_empty() && (which == Which::Signature || html.is_none())))
                                .then(|| board.and_then(|b| b.image().map(|png| ("picture.png".to_string(), png))))
                                .flatten();
                            // A GIF the HTML names by its web address, beside its still frame (Windows'
                            // emoji panel): the still frame goes in now, and the GIF in its place when it
                            // has come (`crate::web_gif`); only in a message, and only with the bitmap.
                            if alone && image.is_some() && which == Which::Message {
                                gif_html = html.clone();
                            }
                            (html, image)
                        }
                    };
                    match (image, html) {
                        (Some((file, bytes)), _) => {
                            let command = if which == Which::Signature { "signature.picture.add" } else { "insert.picture" };
                            ask(command, json!({"data": crate::files::base64_lite::encode(&bytes), "file": file}))
                        }
                        (None, Some(html)) => ask("edit.paste", json!({"html": html, "text": text})),
                        (None, None) if !text.is_empty() => ask("edit.paste", json!({"text": text})),
                        (None, None) => None,
                    }
                }
                // A picture alone on the clipboard, as the system hands one over for Ctrl+V: a picture
                // in the signature or the message (#547), as the menu's Paste brings it
                // (`crate::clipboard_picture_png`).
                Event::PasteImage(picture) => {
                    let command = if which == Which::Signature { "signature.picture.add" } else { "insert.picture" };
                    // The still frame of a GIF the clipboard names by its web address is replaced by
                    // the GIF itself when that has come (`crate::web_gif`), in a message.
                    if which == Which::Message {
                        gif_html = app.services.clipboard.as_ref().and_then(|b| b.html());
                    }
                    let [width, height] = picture.size;
                    let fits = width <= crate::MAX_PICTURE_SIDE && height <= crate::MAX_PICTURE_SIDE;
                    let rgba: Vec<u8> = if fits { picture.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect() } else { Vec::new() };
                    crate::clipboard_picture_png(width, height, &rgba)
                        .and_then(|png| ask(command, json!({"data": crate::files::base64_lite::encode(&png), "file": "picture.png"})))
                }
                // The Tab that brought the keyboard here (from the Subject line) is not a tab in the text.
                Event::Key { key: Key::Tab, pressed: true, .. } if resp.gained_focus() => None,
                Event::Key { key, pressed: true, modifiers, .. } => {
                    let (asked, vertical) = key_press(&layout, &mut st, sel, plain, key, modifiers, page);
                    if !vertical {
                        st.column = None;
                    }
                    asked
                }
                _ => None,
            };
            if let Some(Ask { command, mut params }) = asked {
                if params.get("autoCapitalize") == Some(&Value::Bool(true))
                    && let Some(language) = &capital_language
                {
                    params["capitalLanguage"] = json!(language);
                }
                reveal = true;
                // `run`: the link's dialog opens from Ctrl+K, and what goes wrong is said. A
                // picture pasted into a signature goes as Paste Picture's does: made smaller when
                // it is too big as it is.
                let enabled = app.enabled(command);
                if command == "signature.picture.add" {
                    crate::signatures::add_picture(app, params);
                } else if enabled
                    || !matches!(command, "compose.undo" | "compose.redo" | "format.bold" | "format.italic" | "format.underline" | "compose.link")
                {
                    let inserted =
                        app.run(command, params).ok().and_then(|done| done.get("id").and_then(Value::as_u64)).and_then(|id| u32::try_from(id).ok());
                    if let (Some(html), Some(picture), Some(compose), "insert.picture") =
                        (gif_html.take(), inserted, app.session.compose_id(), command)
                    {
                        crate::web_gif::start(app, &ctx, compose, picture, &html);
                    }
                }
                st.spelling_typed_until =
                    if matches!(command, "compose.type" | "compose.delete") { spelling_time + spelling::TYPING_PAUSE } else { 0.0 };
                own(app, which, &mut st, Some(command));
            }
        }
        resync(&mut layout, app);
    }

    if which == Which::Message {
        // A pending review must not move the caret beneath an IME candidate.
        let review_locale = if ime_composition { None } else { spelling_locale.as_deref() };
        spelling::advance_review(app, &ctx, review_locale);
    }
    let typing = focused && spelling_time < st.spelling_typed_until;
    if typing {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(st.spelling_typed_until - spelling_time));
    }
    // Paint what is in view.
    let Some((sel, _)) = now(app, which) else { return };
    let painter = ui.painter();
    let clip = ui.clip_rect();
    layout.visible = Some(clip);
    let fill = ui.visuals().selection.bg_fill;
    let fill = if focused { fill } else { fill.gamma_multiply(0.55) };
    let first = layout.paras.partition_point(|p| origin.y + p.top + p.flow() < clip.min.y);
    // A signature's picture beside the text takes no height of its own: drawn while any of it shows.
    let first =
        layout.lead.filter(|&l| l < first && layout.paras.get(l).is_some_and(|p| origin.y + p.top + p.height() >= clip.min.y)).unwrap_or(first);
    let mut checks = 0;
    let mut marks = 0;
    let as_you_type = app.ui.check_spelling_as_you_type;
    let spelling_rev = app.spelling_rev;
    for p in layout.paras.iter_mut().skip(first) {
        if origin.y + p.top > clip.max.y {
            break;
        }
        let at = origin + vec2(p.indent(), p.top);
        if !sel.is_empty() && sel.start() <= p.end() && sel.end() >= p.start {
            paint_selection(painter, p, at, sel, fill);
        }
        p.raised.paint_under(painter, at);
        painter.galley(at, p.galley.clone(), t.text);
        p.raised.paint_over(painter, at);
        if app.ui.show_formatting_marks {
            paint_marks(painter, p, at, t.blue);
        }
        // As-you-type off: no squiggles and no background checks. Find next and the menu check on demand.
        if as_you_type && let Some(locale) = spelling_locale.as_deref() {
            // The paragraph being typed in waits for a pause in the typing: checked whole at
            // every key, a long one held each key back (#2907). A frame is due when the pause
            // ends (`spelling_typed_until`), and it is checked then.
            let typed_in = typing && sel.head >= p.start && sel.head <= p.end();
            if !typed_in && p.needs_spelling(locale, spelling_time, spelling_rev) {
                if checks < 8 {
                    p.ensure(app, locale, spelling_time);
                    checks += 1;
                } else {
                    ctx.request_repaint();
                }
            }
            if let Some(checked) = p.spelling.as_ref().filter(|checked| checked.locale == locale && checked.rev == spelling_rev) {
                if !checked.available {
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64((p.spelling_retry_at - spelling_time).max(0.0)));
                }
                let mut row_cursor = (0, 0);
                for issue in &checked.issues {
                    let is_typing = typing && sel.is_empty() && sel.head > p.start + issue.span.start && sel.head <= p.start + issue.span.end;
                    if !is_typing {
                        paint_spelling(painter, p, at, issue.span.clone(), t.icon_red, &mut row_cursor);
                        marks += 1;
                    }
                }
            }
        }
        for (local, rect) in &p.rules {
            let rect = rect.translate(at.to_vec2());
            let index = p.start + local;
            if sel.start() <= index && sel.end() > index {
                let tint = if focused { t.text_selection } else { t.text_selection.gamma_multiply(0.55) };
                painter.rect_filled(rect, 0.0, tint);
            }
            painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0, t.border_strong));
        }
        for table in &p.tables {
            let rect = table.rect.translate(at.to_vec2());
            table.grid.paint(painter, rect.min, &t, app.ui.show_formatting_marks.then_some(t.blue));
            let index = p.start + table.local;
            // A selected table is tinted all over and outlined, in the colours of a selection (a
            // table a cell of which is being typed in is selected only for the commands on it).
            let typed_in = st.cell.is_some_and(|c| c.place == index);
            if sel.start() <= index && sel.end() > index && !typed_in {
                let (tint, edge) =
                    if focused { (t.text_selection, t.selection_edge) } else { (t.text_selection.gamma_multiply(0.55), t.selection_edge_unfocused) };
                painter.rect_filled(rect, 0.0, tint);
                painter.rect_stroke(rect, 0.0, Stroke::new(2.0, edge), egui::StrokeKind::Inside);
            }
        }
        for b in &p.pictures {
            let r = b.rect.translate(at.to_vec2());
            // (One of a long paragraph that is out of view isn't asked for: a GIF there would play on.)
            if !r.intersects(clip) {
                continue;
            }
            let picture = shown.iter().find(|x| x.id == b.id);
            let cache = crate::reading::images::Pictures::of(&ctx);
            let texture = picture.and_then(|x| cache.lock().ok().map(|mut c| c.texture(&ctx, &x.data, r.size())));
            match texture {
                Some(crate::reading::images::Picture::Ready(tex)) => {
                    painter.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), egui::Color32::WHITE);
                    // A GIF that moves has a circle saying so; a click there plays it, and one on it
                    // while it plays stops it (#3227). The message keeps the GIF as it is either way.
                    if let Some(x) = picture
                        && let Some(playing) = cache.lock().ok().and_then(|c| c.plays(&x.data))
                    {
                        let on = resp.hover_pos().is_some_and(|p| gif::takes(r, playing, p));
                        if !playing {
                            gif::paint_circle(painter, r, on);
                        }
                        if on && editable && st.resizing.is_none() {
                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            // The tip it has in a message read, shown in the same way: not under a
                            // drag, nor over a menu, which opens right where the pointer is.
                            if !resp.dragged() && !egui::Popup::is_any_open(&ctx) {
                                let tip = egui::Tooltip::always_open(ctx.clone(), ui.layer_id(), id.with("gif tip"), egui::PopupAnchor::Pointer);
                                tip.gap(12.0).show(|ui| ui.label(gif::tip(playing)));
                            }
                            if resp.clicked()
                                && !resp.double_clicked()
                                && !resp.triple_clicked()
                                && let Ok(mut c) = cache.lock()
                            {
                                c.play_or_stop(&ctx, &x.data);
                            }
                        }
                    }
                }
                Some(crate::reading::images::Picture::Pending) => {
                    painter.rect_filled(r, 2.0, t.panel);
                    ctx.request_repaint();
                }
                _ => {
                    painter.rect_stroke(r, 2.0, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
                    let alt = picture.map(|x| x.alt.clone()).unwrap_or_default();
                    painter.with_clip_rect(r).text(r.left_top() + vec2(4.0, 4.0), Align2::LEFT_TOP, alt, regular(11.0), t.text_dim);
                }
            }
        }
        let row = p.galley.rows.first().map_or(Rect::from_min_size(at, vec2(0.0, p.height())), |r| r.rect().translate(at.to_vec2()));
        let ink = if plain { t.text } else { p.source.runs.first().map_or(t.text, |r| if r.style.link.is_some() { t.accent_text } else { t.text }) };
        let size = zoom * if plain { BASE_SIZE } else { on_screen(p.source.runs.first().and_then(|r| r.style.size)) };
        // The marker stands in the last step of the indent: a bullet of the level's kind (filled
        // circle, open circle, square, and round again), or the item's number.
        let last_step = INDENT * zoom;
        let step = origin.x + p.indent() - last_step;
        match p.source.list {
            ListKind::None => {}
            ListKind::Bullet => {
                let c = pos2(step + last_step * 0.45, row.center().y);
                let r = (size * 0.19).clamp(2.0, 5.0 * zoom.max(1.0));
                match p.source.level % 3 {
                    0 => {
                        painter.circle_filled(c, r, ink);
                    }
                    1 => {
                        painter.circle_stroke(c, r * 0.9, Stroke::new(1.0, ink));
                    }
                    _ => {
                        painter.rect_filled(Rect::from_center_size(c, vec2(r * 1.6, r * 1.6)), 0.0, ink);
                    }
                }
            }
            ListKind::Numbered => {
                painter.text(pos2(step + last_step - 7.0 * zoom, row.center().y), Align2::RIGHT_CENTER, format!("{}.", p.number), regular(size), ink);
            }
        }
    }
    layout.spelling_checks = checks;
    layout.spelling_marks = marks;
    if layout.len() == 0 && !focused {
        let hint = if which == Which::Message { tl!("Write your message") } else { tl!("Write your signature") };
        painter.text(origin, Align2::LEFT_TOP, hint, regular(BASE_SIZE * zoom), t.text_disabled);
    }
    // The selected picture: a frame, and the corners that size it.
    if let Some((pid, r)) = layout.selected_picture(sel) {
        let align = layout.align_at(sel.start());
        let mut r = r.translate(origin.to_vec2());
        if let Some(z) = st.resizing.filter(|z| z.id == pid && !z.cancelled) {
            r = sized_from(r, z.corner, z.width, align);
        }
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, t.accent), egui::StrokeKind::Outside);
        if editable && widest(which, pid, width).is_some() {
            for at in corners(r) {
                painter.rect_filled(Rect::from_center_size(at, vec2(8.0, 8.0)), 1.0, t.accent);
            }
        }
    }
    let caret = layout.caret(sel.head).translate(origin.to_vec2());
    if focused {
        if st.preedit.is_empty() {
            painter.line_segment([caret.center_top(), caret.center_bottom()], Stroke::new(1.5, t.text));
        } else {
            // What the input method is composing, over the text at the caret until it is typed.
            let galley = ctx.fonts_mut(|f| f.layout_no_wrap(st.preedit.clone(), regular(BASE_SIZE * zoom), t.text));
            let r = Rect::from_min_size(caret.left_top(), galley.size());
            painter.rect_filled(r.expand(1.0), 2.0, t.input);
            painter.galley(r.min, galley, t.text);
            painter.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, t.text));
        }
        let to_global = ctx.layer_transform_to_global(ui.layer_id()).unwrap_or_default();
        ctx.output_mut(|o| {
            o.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: to_global * rect,
                cursor_rect: to_global * caret,
                should_interrupt_composition: came_back,
            });
        });
    }
    if reveal {
        ui.scroll_to_rect(caret.expand2(vec2(2.0, 6.0)), None);
    }
    if editable {
        type_in_cell(app, ui, which, &mut st, &layout, origin, &resp);
        if let Some(place) = grow {
            grow_table(app, ui, which, &mut st, &layout, origin, place, resp.id);
        }
    } else {
        st.cell = None;
        st.carried.clear();
    }
    drop(layout);
    if editable {
        own(app, which, &mut st, None);
        settle(app, ui, which, &mut st);
    }
    ctx.data_mut(|d| d.insert_temp(state_id, st));
}

/// The strips at the right of the table at `place` and under it, with a + on each: a click adds
/// a column or a row there, as one step of undo. A cell being typed in stays so.
#[allow(clippy::too_many_arguments)]
fn grow_table(app: &mut MailApp, ui: &mut Ui, which: Which, st: &mut State, layout: &Layout, origin: egui::Pos2, place: usize, body: egui::Id) {
    let Some((right, below)) = layout.grow_strips(place) else { return };
    let ctx = ui.ctx().clone();
    let t = Tokens::get(&ctx);
    for (rect, column) in [(right, true), (below, false)] {
        let rect = rect.translate(origin.to_vec2());
        let resp = ui.interact(rect, body.with(("grow", place, column)), Sense::click());
        let resp = resp.on_hover_text(if column { tl!("Add a column") } else { tl!("Add a row") });
        let fill = if resp.hovered() { t.accent_soft } else { t.hover_subtle };
        let ink = if resp.hovered() { t.accent_soft_text } else { t.text };
        ui.painter().rect(rect, 2.0, fill, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(13.0), ink);
        if resp.clicked() {
            let command = if column { "compose.addTableColumn" } else { "compose.addTableRow" };
            if app.execute(command, json!({"at": place})).is_ok() {
                own(app, which, st, Some(command));
                ctx.request_repaint();
            }
        }
    }
}

/// What ends a run of typing in a cell: a Tab (`true`: with Shift), or the message's undo or
/// redo.
#[derive(Clone, Copy, PartialEq, Debug)]
enum CellStop {
    Tab(bool),
    History(&'static str),
}

/// What `event` is, when it ends a run of typing in a cell. (Redo is asked first: the chord for
/// undo would take Shift with it.)
fn cell_stop(event: &egui::Event) -> Option<CellStop> {
    let egui::Event::Key { key, pressed: true, modifiers, .. } = event else { return None };
    match key {
        Key::Tab if !modifiers.command && !modifiers.alt && !modifiers.ctrl => Some(CellStop::Tab(modifiers.shift)),
        Key::Z if modifiers.matches_logically(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT) => Some(CellStop::History("compose.redo")),
        Key::Y if modifiers.matches_logically(egui::Modifiers::COMMAND) => Some(CellStop::History("compose.redo")),
        Key::Z if modifiers.matches_logically(egui::Modifiers::COMMAND) => Some(CellStop::History("compose.undo")),
        _ => None,
    }
}

/// The input of a frame in a cell, cut at the first Tab, undo or redo: that one is taken out
/// and given back, what came before it stays for the cell, and what typing came after it is
/// taken out too, in its order, for the frames after (each one to the cell that is open then).
fn cut_at_stop(events: &mut Vec<egui::Event>) -> (Option<CellStop>, Vec<egui::Event>) {
    let Some((at, stop)) = events.iter().enumerate().find_map(|(at, e)| Some((at, cell_stop(e)?))) else { return (None, Vec::new()) };
    let after = events.split_off(at.saturating_add(1));
    events.truncate(at);
    let typing = |e: &egui::Event| {
        matches!(
            e,
            egui::Event::Text(_) | egui::Event::Key { .. } | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Ime(_)
        )
    };
    let (later, others): (Vec<_>, Vec<_>) = after.into_iter().partition(typing);
    events.extend(others);
    (Some(stop), later)
}

/// The box of the table cell being typed in, over that cell, and what is typed there.
fn type_in_cell(app: &mut MailApp, ui: &mut Ui, which: Which, st: &mut State, layout: &Layout, origin: egui::Pos2, body_resp: &egui::Response) {
    let Some(mut edit) = st.cell else {
        st.carried.clear();
        return;
    };
    let ctx = ui.ctx().clone();
    let t = Tokens::get(&ctx);
    let id = body_resp.id.with(("cell", edit.place, edit.cell));
    let found = layout.cell_box(edit.place, edit.cell, false);
    let table = body(app, which).filter(|(_, plain)| !plain).and_then(|(b, _)| b.text().table_at(edit.place).cloned());
    let (Some((rect, _)), Some(table)) = (found, table) else {
        let (stop, _) = ui.input_mut(|i| cut_at_stop(&mut i.events));
        cell_history(app, which, st, if let Some(CellStop::History(command)) = stop { Some(command) } else { None }, &ctx);
        // The table is gone (an undo took it away): the writing goes on in the message.
        st.cell = None;
        st.carried.clear();
        body_resp.request_focus();
        return;
    };
    if edit.new {
        ctx.memory_mut(|m| m.request_focus(id));
    }
    // What was typed after a Tab, an undo or a redo in a frame before, once the box has the
    // keyboard: before what this frame brings, in the order it was typed.
    let replay = !st.carried.is_empty() && ctx.memory(|m| m.has_focus(id));
    let carried = if replay { std::mem::take(&mut st.carried) } else { Vec::new() };
    // Tab and Shift+Tab go from cell to cell, and undo and redo are the message's (the box's own
    // history never sees them), once what came before them was typed in this cell: one of them
    // a frame, and what comes after it waits for the next frame.
    let (stop, later) = ui.input_mut(|i| {
        if !carried.is_empty() {
            let now = std::mem::replace(&mut i.events, carried);
            i.events.extend(now);
        }
        cut_at_stop(&mut i.events)
    });
    let history = if let Some(CellStop::History(command)) = stop { Some(command) } else { None };
    let tab = if let Some(CellStop::Tab(back)) = stop { Some(back) } else { None };
    let click = edit.click.take();
    let Some((typed, resp)) = table::edit_cell(ui, id, &table, edit.cell, rect.translate(origin.to_vec2()), click, &t) else {
        cell_history(app, which, st, history, &ctx);
        st.cell = None;
        st.carried.clear();
        return;
    };
    // (Escape is the cell's: it leaves the cell, not the message.)
    crate::keys::hold_escape(&ctx, ui.layer_id(), id);
    let (row, cell) = edit.cell;
    // Only a change of the text is a change: a frame whose typing left it as it was does not
    // make the next one join the step of an earlier visit to this cell.
    if let Some(text) = typed.filter(|text| table.cell_text(row, cell).as_ref() != Some(text)) {
        let params = json!({"at": edit.place, "row": row, "cell": cell, "text": text, "more": edit.changed});
        if app.execute("compose.setTableCell", params).is_ok() {
            edit.changed = true;
            own(app, which, st, Some("compose.setTableCell"));
            ctx.request_repaint();
        }
    }
    st.carried.extend(later);
    if !st.carried.is_empty() {
        ctx.request_repaint();
    }
    // Undo and redo after what was typed before them in the frame, so that they undo it too.
    if cell_history(app, which, st, history, &ctx) {
        // (What is typed next is a step of its own.)
        edit.changed = false;
        // An undo that took the table or the cell away: the message has the keyboard at once.
        let there = body(app, which)
            .filter(|(_, plain)| !plain)
            .and_then(|(b, _)| b.text().table_at(edit.place).map(|t| t.rows().get(row).and_then(|r| r.get(cell)).is_some()))
            .unwrap_or(false);
        if !there {
            // (What was typed after the undo goes into the message in the next frame.)
            st.cell = None;
            body_resp.request_focus();
            ctx.request_repaint();
            return;
        }
    }
    if let Some(back) = tab
        && let Some((_, Some(cell))) = layout.cell_box(edit.place, edit.cell, back)
    {
        st.cell = Some(CellEdit { place: edit.place, cell, changed: false, new: true, click: None });
        ctx.request_repaint();
        return;
    }
    if !edit.new && resp.lost_focus() {
        st.cell = None;
        st.carried.clear();
        if crate::keys::take_escape_any(&ctx, ui.layer_id()) {
            body_resp.request_focus();
        }
        return;
    }
    // (The press that began it went down before the box was there: it holds on to the keyboard
    // until the button is up again and the box has it.)
    if edit.new && resp.has_focus() && ctx.input(|i| !i.pointer.primary_down() && !i.pointer.primary_released()) {
        edit.new = false;
    } else if edit.new {
        ctx.request_repaint();
    }
    st.cell = Some(edit);
}

/// Run the message's undo or redo pressed in a cell (`command`); whether one was pressed.
fn cell_history(app: &mut MailApp, which: Which, st: &mut State, command: Option<&str>, ctx: &egui::Context) -> bool {
    let Some(command) = command else { return false };
    if app.execute(command, json!({})).is_ok() {
        own(app, which, st, Some(command));
    }
    ctx.request_repaint();
    true
}

/// Whose the selection is, after the body ran `command` for the pointer or the keys (`None`:
/// nothing, it only looks). What the owner selects (`compose.select`, in a frame whose input is
/// theirs) is theirs, and is told again even when it is what was selected; anything else that
/// changes it is not: what undo or redo brings back, a command from elsewhere, the control
/// channel's input.
fn own(app: &MailApp, which: Which, st: &mut State, command: Option<&str>) {
    let sel = now(app, which).map(|(sel, _)| sel);
    if command == Some("compose.select") && !app.driven {
        (st.mine, st.told) = (true, None);
    } else if sel != st.seen {
        st.mine = false;
    }
    st.seen = sel;
}

/// What is selected, once it has settled (no button is down), goes to the primary selection of
/// Linux and the BSDs: `TextSelectionSettled`, which egui-winit puts there and the other systems
/// and the browser leave alone. As a text field does it: the text a copy has, once, and again
/// only when the selection changes or the owner selects it again. Only what the owner selected
/// here ([`own`]): what an agent or a script did through the control channel, or undo brought
/// back, is not told to every other program.
fn settle(app: &MailApp, ui: &Ui, which: Which, st: &mut State) {
    let Some((body, _)) = body(app, which) else { return };
    let sel = body.selection();
    let span = (!sel.is_empty()).then(|| (sel.start(), sel.end()));
    if span == st.told || ui.input(|i| i.pointer.any_down()) {
        return;
    }
    let Some((from, to)) = span else {
        st.told = None;
        return;
    };
    if !st.mine {
        return;
    }
    let Ok(part) = body.text().slice(from, to) else { return };
    st.told = span;
    let text = part.to_plain();
    if !text.is_empty() {
        ui.ctx().send_cmd(egui::OutputCommand::TextSelectionSettled(text));
    }
}

/// The text as it is laid out: a manual line break is a line break of one character.
fn layout_text(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains(LINE_BREAK) { std::borrow::Cow::Owned(text.replace(LINE_BREAK, "\n")) } else { std::borrow::Cow::Borrowed(text) }
}

/// A space the editor marks with a dot. A tab and a line break have their own marks.
fn marked_space(c: char) -> bool {
    c != '\t' && c != '\n' && c != '\r' && c != LINE_BREAK && c.is_whitespace()
}

/// Formatting marks over one paragraph: a dot in each space, an arrow in each tab, a return
/// mark at each manual line break, and a paragraph mark at the paragraph's end. Painted, not
/// written into the text. A picture or a table is drawn past the placeholder character, so the
/// mark at the end of that row stands to the right of it.
fn paint_marks(painter: &egui::Painter, p: &Para, at: egui::Pos2, ink: egui::Color32) {
    // (Not the horizontal lines: after one, which is as wide as the body, a mark would not be seen.)
    let mut objects = Vec::with_capacity(p.pictures.len() + p.tables.len());
    objects.extend(p.pictures.iter().map(|b| b.rect));
    objects.extend(p.tables.iter().map(|b| b.rect));
    paint_galley_marks(painter, &p.galley, at, ink, &objects);
}

/// Formatting marks over a laid-out galley. `objects` are pictures and tables in the galley's
/// coordinates; a row that holds one ends after it. Rows outside the clip are left alone.
fn paint_galley_marks(painter: &egui::Painter, galley: &Galley, at: egui::Pos2, ink: egui::Color32, objects: &[Rect]) {
    let stroke = Stroke::new(1.25, ink);
    let clip = painter.clip_rect();
    let rows = galley.rows.len();
    for (i, row) in galley.rows.iter().enumerate() {
        let base = at + row.pos.to_vec2();
        let height = row.size.y.max(BASE_SIZE);
        let top = base.y;
        if top + height < clip.min.y || top > clip.max.y {
            continue;
        }
        for g in &row.glyphs {
            let left = base.x + g.pos.x;
            let baseline = base.y + g.pos.y;
            let mid_y = baseline - g.font_ascent * 0.36;
            if g.chr == '\t' {
                paint_tab(painter, left, left + g.advance_width, mid_y, stroke);
            } else if marked_space(g.chr) && g.advance_width >= 1.0 {
                let r = (g.font_ascent * 0.13).clamp(1.15, 2.4);
                painter.circle_filled(pos2(left + g.advance_width * 0.5, mid_y), r, ink);
            }
        }
        let row_box = row.rect();
        let mut end = row.glyphs.last().map(|g| row.pos.x + g.max_x()).unwrap_or(row.pos.x);
        for object in objects {
            if object.min.y < row_box.max.y && object.max.y > row_box.min.y {
                end = end.max(object.max.x);
            }
        }
        let end_x = at.x + end;
        let mid = base.y + height * 0.5;
        let mark = height.clamp(11.0, 18.0);
        if row.ends_with_newline {
            paint_return(painter, pos2(end_x + 1.0, mid), mark, stroke);
        }
        if i + 1 == rows {
            paint_pilcrow(painter, pos2(end_x + 1.0, mid), mark, stroke);
        }
    }
}

/// A tab: a line and an arrow head across the room the tab takes.
fn paint_tab(painter: &egui::Painter, left: f32, right: f32, y: f32, stroke: Stroke) {
    let tip = right - 1.0;
    if !(tip > left + 3.0 && y.is_finite()) {
        return;
    }
    painter.line_segment([pos2(left + 1.0, y), pos2(tip - 3.0, y)], stroke);
    painter.line_segment([pos2(tip - 3.5, y - 2.4), pos2(tip, y)], stroke);
    painter.line_segment([pos2(tip - 3.5, y + 2.4), pos2(tip, y)], stroke);
}

/// A paragraph mark: a bowl and two stems, drawn rather than taken from a typeface.
fn paint_pilcrow(painter: &egui::Painter, at: egui::Pos2, size: f32, stroke: Stroke) {
    let bowl = pos2(at.x + size * 0.34, at.y - size * 0.06);
    painter.circle_stroke(bowl, size * 0.26, stroke);
    let stem = at.x + size * 0.56;
    painter.line_segment([pos2(stem, at.y - size * 0.40), pos2(stem, at.y + size * 0.40)], stroke);
    painter.line_segment([pos2(stem + size * 0.16, at.y - size * 0.40), pos2(stem + size * 0.16, at.y + size * 0.40)], stroke);
}

/// A manual line break: a stroke down, then left, with an arrow head.
fn paint_return(painter: &egui::Painter, at: egui::Pos2, size: f32, stroke: Stroke) {
    let x = at.x + size * 0.55;
    let top = pos2(x, at.y - size * 0.36);
    let corner = pos2(x, at.y + size * 0.26);
    let left = pos2(at.x + size * 0.08, corner.y);
    painter.line_segment([top, corner], stroke);
    painter.line_segment([corner, left], stroke);
    painter.line_segment([left, pos2(left.x + size * 0.16, left.y - size * 0.14)], stroke);
    painter.line_segment([left, pos2(left.x + size * 0.16, left.y + size * 0.14)], stroke);
}

/// The selection's part of a paragraph, behind its text.
fn paint_selection(painter: &egui::Painter, p: &Para, at: egui::Pos2, sel: Selection, fill: egui::Color32) {
    let a = sel.start().saturating_sub(p.start).min(p.chars);
    let b = sel.end().saturating_sub(p.start).min(p.chars);
    // The paragraph's break is selected too: a sliver after its end says so.
    let breaks = sel.end() > p.end();
    let mut seen = 0usize;
    let rows = p.galley.rows.len();
    for (i, row) in p.galley.rows.iter().enumerate() {
        let n = row.char_count_including_newline().0;
        let (rs, re) = (seen, seen + n);
        seen = re;
        let last = i + 1 == rows;
        let (lo, hi) = (a.max(rs), b.min(re));
        if lo >= hi && !(breaks && last && hi >= lo) {
            continue;
        }
        let x0 = row.pos.x + row.x_offset(CharIndex(lo.saturating_sub(rs)));
        let x1 = row.pos.x + row.x_offset(CharIndex(hi.saturating_sub(rs)));
        let band = |from: f32, to: f32| Rect::from_min_max(pos2(from, row.min_y()), pos2(to, row.max_y())).translate(at.to_vec2());
        // Inside the body: before the edge, over the end of the row, when the row reaches it (a
        // right-aligned one always does).
        let sliver = |at: f32| {
            let from = at.min(p.room - SLIVER).max(0.0);
            band(from, from + SLIVER)
        };
        let text = if x1 > x0 {
            Some(band(x0, x1))
        } else if hi > lo {
            // Only spaces a centred or right row wraps after, which stand at its edge, none of
            // them wide (`align_rows`).
            Some(sliver(x0))
        } else {
            None
        };
        // One rectangle for the text and the break, which touch or overlap: the fill shows
        // through, so a part painted twice would show darker.
        let shown = match (text, breaks && last) {
            (Some(r), true) => Some(r.union(sliver(x1))),
            (None, true) => Some(sliver(x1)),
            (r, false) => r,
        };
        let Some(r) = shown else { continue };
        // A selected table is marked over itself when it is drawn: neither it nor the room kept
        // at its right for its strip is painted here, so no bar of the selection stands beside it.
        let mut skip: Vec<(f32, f32)> = p
            .tables
            .iter()
            .filter(|b| (lo..hi).contains(&b.local))
            .map(|b| b.rect.translate(at.to_vec2()))
            .filter(|t| t.min.y < r.max.y && t.max.y > r.min.y)
            .map(|t| (t.min.x, t.max.x + GROW_GAP + GROW_STRIP))
            .collect();
        skip.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut from = r.min.x;
        for (start, end) in skip {
            if start > from {
                painter.rect_filled(Rect::from_min_max(pos2(from, r.min.y), pos2(start.min(r.max.x), r.max.y)), 0.0, fill);
            }
            from = from.max(end);
        }
        if r.max.x > from {
            painter.rect_filled(Rect::from_min_max(pos2(from, r.min.y), r.max), 0.0, fill);
        }
    }
}

fn paint_spelling(painter: &egui::Painter, p: &Para, at: egui::Pos2, span: std::ops::Range<usize>, ink: egui::Color32, cursor: &mut (usize, usize)) {
    let (mut row_index, mut start) = *cursor;
    for row in p.galley.rows.iter().skip(row_index) {
        let end = start + row.char_count_including_newline().0;
        if end <= span.start {
            row_index += 1;
            start = end;
            *cursor = (row_index, start);
            continue;
        }
        let (lo, hi) = (span.start.max(start), span.end.min(end));
        if lo < hi {
            let x = at.x + row.pos.x;
            let left = x + row.x_offset(CharIndex(lo - start));
            let right = x + row.x_offset(CharIndex(hi - start));
            let y = at.y + row.max_y() - 1.0;
            spelling::paint_squiggle(painter, left, right, y, ink);
        }
        start = end;
        if start >= span.end {
            break;
        }
    }
}

/// What a key does: the command, and whether it moved the caret up or down (which keeps the
/// column it goes up and down in).
fn key_press(layout: &Layout, st: &mut State, sel: Selection, plain: bool, key: Key, m: Modifiers, page: f32) -> (Option<Ask>, bool) {
    let len = layout.len();
    let head = sel.head;
    // Moving by words: Ctrl (Alt on a Mac); to the ends of a line: Cmd on a Mac.
    let word = m.alt || (m.ctrl && !m.mac_cmd);
    let to = |target: usize| {
        let anchor = if m.shift { sel.anchor } else { target };
        select(anchor, target.min(len))
    };
    let chord = m.command && !m.alt;
    let vertical = |st: &mut State, dy: f32| {
        let caret = layout.caret(head);
        let column = *st.column.get_or_insert(caret.center().x);
        let y = if dy < 0.0 { caret.min.y + dy } else { caret.max.y + dy };
        layout.hit_toward(vec2(column, y), dy < 0.0)
    };
    let asked = match key {
        Key::B | Key::I | Key::U if chord && !m.shift => {
            if plain {
                None
            } else {
                ask(
                    match key {
                        Key::B => "format.bold",
                        Key::I => "format.italic",
                        _ => "format.underline",
                    },
                    json!({}),
                )
            }
        }
        Key::L | Key::E | Key::R if chord && !m.shift => match align_key(key, cfg!(target_arch = "wasm32")) {
            Some(value) if !plain => ask("format.align", json!({"value": value})),
            _ => None,
        },
        Key::K if chord && !plain => ask("compose.link", json!({})),
        Key::Z if chord => ask(if m.shift { "compose.redo" } else { "compose.undo" }, json!({})),
        Key::Y if chord => ask("compose.redo", json!({})),
        Key::A if chord => select(0, len),
        Key::ArrowLeft => {
            let target = if !sel.is_empty() && !m.shift {
                sel.start()
            } else if m.mac_cmd {
                layout.line_ends(head).0
            } else if word {
                layout.word_left(head)
            } else {
                head.saturating_sub(1)
            };
            to(target)
        }
        Key::ArrowRight => {
            let target = if !sel.is_empty() && !m.shift {
                sel.end()
            } else if m.mac_cmd {
                layout.line_ends(head).1
            } else if word {
                layout.word_right(head)
            } else {
                (head + 1).min(len)
            };
            to(target)
        }
        Key::ArrowUp if m.mac_cmd => to(0),
        Key::ArrowDown if m.mac_cmd => to(len),
        Key::ArrowUp => return (to(vertical(st, -2.0)), true),
        Key::ArrowDown => return (to(vertical(st, 2.0)), true),
        Key::PageUp => return (to(vertical(st, -page)), true),
        Key::PageDown => return (to(vertical(st, page)), true),
        Key::Home => to(if m.ctrl || m.command { 0 } else { layout.line_ends(head).0 }),
        Key::End => to(if m.ctrl || m.command { len } else { layout.line_ends(head).1 }),
        // Shift+Enter is a line break inside the paragraph; Enter starts another paragraph.
        Key::Enter if m.shift && !m.command && !m.alt => {
            ask("compose.type", json!({"text": LINE_BREAK.to_string(), "autoLink": true, "autoCapitalize": true}))
        }
        Key::Enter if !m.command && !m.alt => ask("compose.type", json!({"text": "\n", "autoLink": true, "autoCapitalize": true})),
        Key::Backspace if sel.is_empty() && word && head > 0 => ask("compose.delete", json!({"from": layout.word_left(head), "to": head})),
        Key::Backspace => ask("compose.delete", json!({})),
        // (At the end, nothing: not the paragraph break before a signature that isn't shown.)
        Key::Delete if sel.is_empty() && head >= len => None,
        Key::Delete if sel.is_empty() && word && head < len => ask("compose.delete", json!({"from": head, "to": layout.word_right(head)})),
        Key::Delete => ask("compose.delete", json!({"forward": true})),
        // In a list, Tab at an item's start (or over a selection) takes it a level deeper and
        // Shift+Tab a level out (out of the list from the outermost); elsewhere Tab is a tab.
        Key::Tab if !m.command && !m.alt && !m.shift => {
            let in_list = layout.para_at(head).is_some_and(|p| p.source.list != ListKind::None);
            let at_start = layout.paragraph_ends(head).0 == head;
            if in_list && !plain && (at_start || !sel.is_empty()) {
                ask("format.indent", json!({}))
            } else {
                ask("compose.type", json!({"text": "\t"}))
            }
        }
        Key::Tab if m.shift && !plain && layout.para_at(head).is_some_and(|p| p.source.list != ListKind::None) => ask("format.outdent", json!({})),
        _ => None,
    };
    (asked, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_letters_and_digits() {
        assert_eq!([class(' '), class(','), class('é'), class('7')], [0, 1, 2, 2]);
    }
}

#[cfg(test)]
#[path = "wide_picture_tests.rs"]
mod wide_picture_tests;

#[cfg(test)]
#[path = "spreadsheet_tests.rs"]
mod spreadsheet_tests;

#[cfg(test)]
#[path = "formatting_marks_tests.rs"]
mod formatting_marks_tests;

#[cfg(test)]
#[path = "signature_beside_tests.rs"]
mod signature_beside_tests;

#[cfg(test)]
#[path = "light_page_tests.rs"]
mod light_page_tests;

#[cfg(test)]
#[path = "zoom_tests.rs"]
mod zoom_tests;

/// The HTML is one picture and nothing else that reads (a browser's Copy Image, #1217). A table
/// or a rule (whose words `Block::text` doesn't hold) or a second picture is more than the one
/// picture the clipboard has beside it.
fn pictures_only(html: &str) -> bool {
    use mailcraft_html::BlockKind;
    let blocks = mailcraft_html::parse_text(html);
    let pictures = blocks.iter().filter(|b| matches!(b.kind, BlockKind::Image { .. })).count();
    pictures == 1
        && blocks.iter().all(|b| match b.kind {
            BlockKind::Image { .. } => true,
            BlockKind::Table(_) | BlockKind::Rule => false,
            _ => b.text().trim().is_empty(),
        })
}
