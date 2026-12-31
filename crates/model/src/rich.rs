// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The text of a message being written, in rich text: paragraphs of runs.
//!
//! The set is deliberately small (the roadmap's minimal rich-text reply): bold, italic,
//! underline, one font size, a text colour, a highlight behind the text, a font ([`Font`]: any
//! family installed on this computer), links to `http`,
//! `https`, `mailto` and `tel` addresses, and paragraphs that are plain, bulleted or numbered.
//! Nothing else can be expressed, so nothing else can be sent: pasted formatting is reduced to
//! this set before it gets here (`mailcraft_mime_model::rich`), and the HTML that goes out is written
//! from it.
//!
//! A picture is a run of its own holding one [`OBJECT`] character and the picture's id
//! ([`Run::picture`]); the picture itself (its bytes, width and description) is kept beside the
//! text by whatever holds it (a signature, R4.5). Typed or pasted text never holds the object
//! character, so only that holder can put a picture in. A horizontal line is such a character too
//! ([`Run::rule`]).
//!
//! A position is a count of characters into [`RichText::text`]: the paragraphs' text joined by
//! one `\n` each. That is also the text a plain editor shows, so a position means the same in
//! both. Every edit takes any positions and any text: positions past the end are an error, text
//! loses its control characters, and sizes are capped ([`MAX_CHARS`], [`MAX_PARAGRAPHS`]).
//! A manual line break ([`LINE_BREAK`]) is one character inside a paragraph. It goes out as
//! `<br>` in HTML and as a new line in the plain part.
//!
//! [`RichBody`] adds what writing needs on top: the selection, the formatting the next typed
//! character takes, and undo inside the message.

use serde::{Deserialize, Serialize};
use std::ops::Range;

use crate::ModelError;

mod body;
mod find;

pub use body::{MAX_UNDO, Mark, RichBody, Selection};
pub use find::{MAX_FIND, Place};

/// Most characters one body holds (counting one for each paragraph break).
pub const MAX_CHARS: usize = 1 << 20;

/// Most paragraphs one body holds.
pub const MAX_PARAGRAPHS: usize = 50_000;

/// The smallest font size, in points.
pub const MIN_SIZE: u8 = 8;

/// The largest font size, in points.
pub const MAX_SIZE: u8 = 36;

/// Longest link address, in bytes.
pub const MAX_LINK: usize = 2048;

/// The deepest a list item may be indented: levels 0 (the outermost) to this, eight in all.
pub const MAX_LEVEL: u8 = 7;

/// The character a picture, a table or a horizontal line stands as in the text (U+FFFC OBJECT REPLACEMENT CHARACTER).
pub const OBJECT: char = '\u{fffc}';

/// A line break inside a paragraph (Shift+Enter in the composer). It is not a new paragraph:
/// the paragraph's list and indent continue. The HTML that goes out writes it as `<br>`, and the
/// plain part as a new line. The editor may draw a return mark over it while editing; that mark
/// is not this character and is not sent.
pub const LINE_BREAK: char = '\u{2028}';

/// The most families one font asks for, and the longest of their names: the same shape a
/// message's `font-family` is kept in (`mailcraft_html::style::family`), so a list that goes out
/// comes back as it went.
pub const MAX_FONT_NAMES: usize = 8;
pub const MAX_FONT_NAME: usize = 32;

/// The longest font a file or a command may name, in bytes: longer is junk, and a list that fits
/// these limits never comes near [`MAX_FONT_NAMES`] of [`MAX_FONT_NAME`] characters.
const MAX_FONT_TEXT: usize = 1024;

/// One of the families MailCraft writes a list of fallbacks of its own for: the metric-compatible
/// open face a recipient is likely to have where the named one is missing (Calibri where there is
/// Carlito, Arial where there is Liberation Sans), and the six whose faces are read when the
/// window starts, so the menu's first entries are drawn at once (#582). No font is shipped with
/// MailCraft, and nothing is ever fetched: a list is a wish, and the reader draws it in the first
/// of its names that is installed on *their* computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Built {
    Arial,
    Calibri,
    /// Fixed width, for text art and columns lined up with spaces (#969).
    CourierNew,
    Georgia,
    Verdana,
    /// The reader's own interface font (Segoe UI on Windows, the system's elsewhere).
    System,
}

impl Built {
    pub const ALL: [Built; 6] = [Built::Arial, Built::Calibri, Built::CourierNew, Built::Georgia, Built::Verdana, Built::System];

    /// The name a menu shows.
    pub fn label(self) -> &'static str {
        match self {
            Built::Arial => "Arial",
            Built::Calibri => "Calibri",
            Built::CourierNew => "Courier New",
            Built::Georgia => "Georgia",
            Built::Verdana => "Verdana",
            Built::System => "System",
        }
    }

    /// The CSS `font-family` it is written as.
    pub fn css(self) -> &'static str {
        match self {
            Built::Arial => "Arial, Helvetica, sans-serif",
            Built::Calibri => "Calibri, Carlito, sans-serif",
            Built::CourierNew => "'Courier New', Courier, monospace",
            Built::Georgia => "Georgia, serif",
            Built::Verdana => "Verdana, Geneva, sans-serif",
            Built::System => "'Segoe UI', system-ui, sans-serif",
        }
    }

    /// The same list as a [`Font`] keeps it: lower case, joined by commas, unquoted.
    pub fn list(self) -> &'static str {
        match self {
            Built::Arial => "arial,helvetica,sans-serif",
            Built::Calibri => "calibri,carlito,sans-serif",
            Built::CourierNew => "courier new,courier,monospace",
            Built::Georgia => "georgia,serif",
            Built::Verdana => "verdana,geneva,sans-serif",
            Built::System => "segoe ui,system-ui,sans-serif",
        }
    }

    /// This family's own name, lower case: what a menu deduplicates by and what its face is
    /// looked up under.
    pub fn key(self) -> &'static str {
        match self {
            Built::Arial => "arial",
            Built::Calibri => "calibri",
            Built::CourierNew => "courier new",
            Built::Georgia => "georgia",
            Built::Verdana => "verdana",
            Built::System => "segoe ui",
        }
    }

    /// This, as the font the composer writes.
    pub fn font(self) -> Font {
        Font(self.list().to_string())
    }

    /// Whether every character is as wide as the next, so text lined up with spaces stays lined up.
    pub fn is_fixed_width(self) -> bool {
        self == Built::CourierNew
    }

    /// The built-in a family of that exact name (lower case) is, if one is.
    pub fn from_key(name: &str) -> Option<Built> {
        let name = name.trim();
        Built::ALL.into_iter().find(|b| b.key() == name)
    }

    /// The built-in a name means however it is written: `"Courier New"`, `"CourierNew"`,
    /// `"courier-new"` and the name a mailbox file of 0.13 wrote, `"courierNew"`, are all Courier
    /// New, and so is `"System"`, the name that file gave the interface font. Letters only, so the
    /// case and the spacing of the original don't matter.
    pub fn from_loose(name: &str) -> Option<Built> {
        let flat: String = name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
        if flat.is_empty() {
            return None;
        }
        Built::ALL.into_iter().find(|b| {
            let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
            letters(b.key()) == flat || letters(b.label()) == flat
        })
    }

    /// The built-in a CSS `font-family` list asks for, by its first name: one of these six, by the
    /// name it is written under, or the generic a kind of font is asked for by (`monospace` for
    /// the one fixed-width font of the set, #969). A family that is merely *like* one of the six —
    /// Carlito for Calibri, Helvetica for Arial, Liberation Mono for Courier New — is kept as the
    /// family it names: a message that asks for Carlito asks for Carlito, and the window draws it
    /// in whatever is installed.
    fn from_css_name(first: &str) -> Option<Built> {
        if let Some(built) = Built::from_loose(first) {
            return Some(built);
        }
        match first {
            "monospace" | "ui-monospace" => Some(Built::CourierNew),
            "system-ui" | "-apple-system" => Some(Built::System),
            _ => None,
        }
    }
}

/// The words that stand for a kind of font rather than a family, and for "as my parent has it":
/// a list that begins with one of them asks for no family of its own.
const FONT_KEYWORDS: [&str; 15] = [
    "serif",
    "sans-serif",
    "cursive",
    "fantasy",
    "system-ui",
    "ui-serif",
    "ui-sans-serif",
    "ui-rounded",
    "math",
    "emoji",
    "fangsong",
    "inherit",
    "initial",
    "unset",
    "revert",
];

/// The font a run is written in: a `font-family` list, lower case and joined by commas, of at
/// most [`MAX_FONT_NAMES`] names of at most [`MAX_FONT_NAME`] plain characters each — the shape a
/// message's own list is kept in, so what the composer sends comes back through a paste unchanged.
///
/// It is a wish, not a promise: the composer draws it in the first name installed on this
/// computer (the window's font index) and the recipient's program does the same on theirs. The
/// names come from the fonts installed here, from a message being quoted or pasted, or from a
/// command; none is ever fetched, and no font is shipped with MailCraft.
///
/// Two fonts are the same when their whole list is: a run asking for `"fira code,monospace"` and
/// one asking for `"fira code"` alone ask for different things, and joining them would drop what
/// one of them asks for. Where a menu or a ribbon wants to know which family a list begins with,
/// it asks [`Font::key`].
#[derive(Clone, Debug, Serialize, PartialEq, Eq, Hash)]
#[serde(transparent)]
pub struct Font(String);

/// A font as a command names it: one family, or a list, as a string. What isn't a usable list is
/// an error to say so about — a command that fails leaves the message as it was.
impl<'de> Deserialize<'de> for Font {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Font, D::Error> {
        let name = String::deserialize(deserializer)?;
        Font::stored(&name).ok_or_else(|| serde::de::Error::custom("not a font family"))
    }
}

impl Font {
    /// From a menu's name, a command's (`"arial"`, `"Fira Code"`) or a whole list
    /// (`"Fira Code, monospace"`): the names kept whole, lower case, at most [`MAX_FONT_NAMES`]
    /// of them. A name that is one of the six of [`Built`] gives that one and its fallbacks.
    /// `None` when nothing usable is left.
    pub fn parse(list: &str) -> Option<Font> {
        if list.len() > MAX_FONT_TEXT {
            return None;
        }
        let first = list.split(',').next().unwrap_or("").trim().trim_matches(['\'', '"']).trim();
        if let Some(built) = Built::from_loose(first) {
            return Some(built.font());
        }
        font_names(list).map(Font)
    }

    /// What a mailbox file holds. The same as [`Font::parse`]: a name of the old six, however it
    /// was written, still means that one and its fallbacks, and anything that isn't a usable
    /// list is no font at all rather than a broken file.
    pub fn stored(name: &str) -> Option<Font> {
        Font::parse(name)
    }

    /// The font a CSS `font-family` list asks for: one of the six when its first name is one of
    /// theirs or stands for one, nothing when it asks only for a kind of font, and otherwise the
    /// list as it is — a paste keeps the first family's name (#37).
    pub fn from_css(families: &str) -> Option<Font> {
        if families.len() > MAX_FONT_TEXT {
            return None;
        }
        let first = families.split(',').next()?.trim().trim_matches(['\'', '"']).trim().to_lowercase();
        if let Some(built) = Built::from_css_name(&first) {
            return Some(built.font());
        }
        if FONT_KEYWORDS.contains(&first.as_str()) {
            return None;
        }
        Font::parse(families)
    }

    /// The same font, cleaned: what a file holds that is too long or empty is no font.
    pub fn clean(self) -> Option<Font> {
        Font::stored(&self.0)
    }

    /// The whole list, as it is kept: lower case, joined by commas.
    pub fn list(&self) -> &str {
        &self.0
    }

    /// The first family's name, lower case: what one font is the same as.
    pub fn key(&self) -> &str {
        self.0.split(',').next().unwrap_or("")
    }

    /// The name a menu shows: the first family's, in its own spelling where that is one of the
    /// six, as it was written otherwise.
    pub fn label(&self) -> &str {
        match self.built() {
            Some(built) => built.label(),
            None => self.key(),
        }
    }

    /// The CSS `font-family` it is written as: the six keep their own lists; any other family is
    /// written as it is named, quoted where its name has a space, with whatever else the list
    /// asks for after it.
    pub fn css(&self) -> String {
        match self.built() {
            Some(built) => built.css().to_string(),
            None => self.0.split(',').map(quote_family).collect::<Vec<_>>().join(", "),
        }
    }

    /// Which of the six this is, if it is one: whose face was read at start, and which a menu has
    /// already listed.
    pub fn built(&self) -> Option<Built> {
        Built::from_key(self.key())
    }

    /// Whether every character is as wide as the next, so text lined up with spaces stays lined
    /// up. Only the six are known here: the window knows it of any other family from the face
    /// installed here (`FontIndex::fixed`).
    pub fn is_fixed_width(&self) -> bool {
        self.built().is_some_and(Built::is_fixed_width)
    }
}

/// A family name as CSS wants it: quoted when it has a space in it, or when it isn't an identifier
/// to begin with — a name beginning with a digit or a dash is only a name when it is quoted
/// (<https://www.w3.org/TR/css-fonts-3/>).
fn quote_family(name: &str) -> String {
    if name.contains(' ') || !name.chars().next().is_some_and(|c| c.is_alphabetic()) { format!("'{name}'") } else { name.to_string() }
}

/// The families of a `font-family` list, lower case and joined by commas: each a plain name
/// (letters of any script, digits, spaces and hyphens, at most [`MAX_FONT_NAME`] characters), at
/// most [`MAX_FONT_NAMES`] of them, each once. A name that is not plain is left out and the rest
/// kept; `None` when none is left. The same rules `mailcraft_html::style::family` gives a
/// message's own list, on purpose: what goes out comes back as it went.
fn font_names(list: &str) -> Option<String> {
    let mut names: Vec<String> = Vec::new();
    for name in list.split(',') {
        if names.len() >= MAX_FONT_NAMES {
            break;
        }
        let name = name.trim().trim_matches(['\'', '"']).trim().to_lowercase();
        let count = name.chars().count();
        if count == 0 || count > MAX_FONT_NAME || !name.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') || names.contains(&name) {
            continue;
        }
        names.push(name);
    }
    (!names.is_empty()).then(|| names.join(","))
}

/// A font read from a file: whatever isn't a usable list is no font at all, so one bad value in
/// a mailbox of five thousand messages costs one run its font and not its text.
fn font_lenient<'de, D>(deserializer: D) -> Result<Option<Font>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::String(name) => Font::stored(&name),
        _ => None,
    })
}

/// A text colour as `#rrggbb` (lower case), from `#rgb`, `#rrggbb` or `rrggbb`; `None` otherwise.
pub fn safe_color(value: &str) -> Option<String> {
    let hex = value.trim().trim_start_matches('#');
    let full: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_string(),
        _ => return None,
    };
    full.chars().all(|c| c.is_ascii_hexdigit()).then(|| format!("#{}", full.to_ascii_lowercase()))
}

/// What a paragraph is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ListKind {
    /// An ordinary paragraph.
    #[default]
    None,
    /// An item of a bulleted list.
    Bullet,
    /// An item of a numbered list; the number is its place among the numbered items of its level
    /// right above it (see [`numbers`]).
    Numbered,
}

/// How a paragraph's lines sit between its margins. A list item is always left.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// Text raised above its line, or lowered below it. It comes with what is pasted or opened (an
/// ordinal's `5<sup>th</sup>`) and is kept as it goes out; there is no command that makes one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Raised {
    Super,
    Sub,
}

impl Raised {
    /// Of a text a message raises by `rise` hundredths of the size of the text round it (lowers,
    /// below 0): `None` for a slight shift (a badge's
    /// `vertical-align: 2px`), which is no superscript.
    pub fn of(rise: i8) -> Option<Raised> {
        match rise {
            20.. => Some(Raised::Super),
            ..=-15 => Some(Raised::Sub),
            _ => None,
        }
    }
}

/// How a run of text looks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Style {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub underline: bool,
    /// Font size in points, [`MIN_SIZE`] to [`MAX_SIZE`]; `None` for the message's own size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u8>,
    /// Where the text leads: always an address [`safe_link`] accepts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Text colour, `#rrggbb` ([`safe_color`]); `None` for the message's own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Font; `None` for the message's own. A list this version can't read (a font a later
    /// version added, junk of any kind) is read as the message's own, so the rest of the look
    /// stays (#969).
    #[serde(skip_serializing_if = "Option::is_none", default, deserialize_with = "font_lenient")]
    pub font: Option<Font>,
    /// A highlight behind the text, `#rrggbb` ([`safe_color`]); `None` for none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<String>,
    /// Superscript or subscript; `None` for text on its line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raised: Option<Raised>,
}

impl Style {
    /// The same style with its size clamped and an unsafe link dropped.
    pub fn clean(mut self) -> Style {
        self.size = self.size.map(clamp_size);
        self.link = self.link.as_deref().and_then(safe_link);
        self.color = self.color.as_deref().and_then(safe_color);
        self.highlight = self.highlight.as_deref().and_then(safe_color);
        self.font = self.font.take().and_then(Font::clean);
        self
    }

    /// Whether the text has a look of its own (bold, italic, underline, a colour, a highlight, a
    /// font or a size). A link is where the text leads, not a look.
    pub fn has_look(&self) -> bool {
        self.bold || self.italic || self.underline || self.color.is_some() || self.highlight.is_some() || self.font.is_some() || self.size.is_some()
    }

    /// The same text written plainly, as the rest of the message is: only the link stays.
    pub fn without_look(self) -> Style {
        Style { link: self.link, ..Style::default() }
    }

    /// No formatting at all.
    pub fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

/// A size in points, within [`MIN_SIZE`]..=[`MAX_SIZE`].
pub fn clamp_size(points: u8) -> u8 {
    points.clamp(MIN_SIZE, MAX_SIZE)
}

const UNSAFE_SCHEMES: [&str; 5] = ["javascript", "vbscript", "data", "file", "cid"];

/// A link address as it may be kept and written into outgoing mail: any well-formed URI scheme
/// (RFC 3986: a letter, then letters, digits, `+`, `-` or `.`, then `:` and something after it)
/// except the ones that run or embed content (`javascript`, `vbscript`, `data`, `file`) and `cid`
/// (an attachment reference, not an address), the scheme in any letter case; at most
/// [`MAX_LINK`] bytes, nothing invisible or blank inside. `http` and `https` need a host. Spaces
/// around it are dropped; anything else is `None`. This is only for what the owner writes: the
/// links of received mail are followed by a narrower rule (`mailcraft_link`).
pub fn safe_link(url: &str) -> Option<String> {
    let url = url.trim_matches(' ');
    if url.is_empty() || url.len() > MAX_LINK || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let (scheme, rest) = url.split_once(':')?;
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    if UNSAFE_SCHEMES.iter().any(|s| scheme.eq_ignore_ascii_case(s)) {
        return None;
    }
    let web = ["http", "https"].iter().any(|s| scheme.eq_ignore_ascii_case(s));
    let ok = if web {
        rest.strip_prefix("//").is_some_and(|host| !host.is_empty() && !host.starts_with('/')) && mailcraft_link::WebLink::parse(url).is_some()
    } else {
        !rest.is_empty()
    };
    ok.then(|| url.to_string())
}

/// Text as a body may hold it: no control characters but the tab, no line breaks (they split
/// paragraphs, see [`lines`]), and no [`OBJECT`] (only a picture, a table and a line hold one). A manual line
/// break is named beside the tab so it is obvious that it stays. It is not a control character,
/// so the filter would keep it without that name. It is one character of the paragraph, not a
/// new paragraph.
fn clean_line(s: &str) -> String {
    s.chars().filter(|c| is_kept(*c) && *c != OBJECT).collect()
}

fn is_kept(c: char) -> bool {
    c == '\t' || c == LINE_BREAK || !c.is_control()
}

/// The lines of `text`, whatever ends them (`\r\n`, `\r`, `\n`), each cleaned.
fn lines(text: &str) -> Vec<String> {
    text.replace("\r\n", "\n").split(['\n', '\r']).map(clean_line).collect()
}

/// Text that looks one way, or one picture, table or horizontal line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Run {
    pub text: String,
    #[serde(flatten)]
    pub style: Style,
    /// A picture's id, kept by the text's holder: the run's text is then one [`OBJECT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picture: Option<u32>,
    /// A table occupies one character in the editor, like an inline picture.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "read_pasted_table")]
    pub table: Option<std::sync::Arc<PastedTable>>,
    /// A horizontal line across the text (`<hr>`), one character like a table.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rule: bool,
}

pub const MAX_PASTED_ROWS: usize = 256;
pub const MAX_PASTED_COLUMNS: usize = 32;
pub const MAX_PASTED_CELLS: usize = 2_048;
pub const MAX_PASTED_SPANS: usize = 8_192;

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct PastedTable {
    columns: u16,
    rows: Vec<Vec<TableCell>>,
    #[serde(skip)]
    size: usize,
}

#[derive(Deserialize)]
struct RawPastedTable {
    columns: u16,
    rows: Vec<Vec<TableCell>>,
}

// An invalid table in an old or externally written draft is ignored without losing its other runs.
fn read_pasted_table<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<std::sync::Arc<PastedTable>>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value
        .and_then(|value| serde_json::from_value::<RawPastedTable>(value).ok())
        .and_then(|raw| PastedTable::new(raw.columns, raw.rows))
        .map(std::sync::Arc::new))
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TableCell {
    pub lines: Vec<Vec<CellText>>,
    pub header: bool,
    pub colspan: u16,
    pub rowspan: u16,
    pub background: Option<String>,
    pub alignment: CellAlignment,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CellAlignment {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CellText {
    pub text: String,
    pub style: Style,
}

impl PastedTable {
    /// Whether a cell has a background or text with a look of its own ([`Style::has_look`]).
    pub fn has_look(&self) -> bool {
        self.rows.iter().flatten().any(|cell| cell.background.is_some() || cell.lines.iter().flatten().any(|piece| piece.style.has_look()))
    }

    /// The table with no cell background and every cell's text written plainly
    /// ([`Style::without_look`]): links keep their addresses, and the grid stays. (A background goes with the text colour, or pale text on a dark cell would leave dark
    /// text on it.)
    pub fn without_look(&self) -> Self {
        let mut table = self.clone();
        for cell in table.rows.iter_mut().flatten() {
            cell.background = None;
            for piece in cell.lines.iter_mut().flatten() {
                piece.style = std::mem::take(&mut piece.style).without_look();
            }
        }
        table
    }

    /// What this table costs against [`MAX_CHARS`] when rich text keeps it: its grid and the
    /// bytes of its cells.
    pub fn size(&self) -> usize {
        self.size
    }

    pub fn new(columns: u16, mut rows: Vec<Vec<TableCell>>) -> Option<Self> {
        let width = usize::from(columns);
        let height = rows.len();
        if !(1..=MAX_PASTED_COLUMNS).contains(&width) || !(1..=MAX_PASTED_ROWS).contains(&height) {
            return None;
        }
        let mut size = height;
        let mut cells = 0;
        let mut spans = 0;
        let mut occupied = [0; MAX_PASTED_COLUMNS];
        for (r, row) in rows.iter_mut().enumerate() {
            cells += row.len();
            if cells > MAX_PASTED_CELLS || row.len() > width {
                return None;
            }
            let mut column = 0;
            for cell in row {
                while column < width && occupied.get(column).is_some_and(|end| *end > r) {
                    column += 1;
                }
                let end_column = column + usize::from(cell.colspan);
                let end_row = r + usize::from(cell.rowspan);
                if end_column == column || end_column > width || end_row == r || end_row > height {
                    return None;
                }
                let area = occupied.get_mut(column..end_column)?;
                if area.iter().any(|end| *end > r) {
                    return None;
                }
                area.fill(end_row);
                column = end_column;

                cell.background = cell.background.as_deref().and_then(safe_color);
                size = size.saturating_add(1);
                for line in &mut cell.lines {
                    size = size.saturating_add(1);
                    for run in line {
                        spans += 1;
                        if spans > MAX_PASTED_SPANS {
                            return None;
                        }
                        size = size.saturating_add(1 + run.text.len());
                        size = size.saturating_add(run.style.link.as_deref().map_or(0, str::len));
                        if size > MAX_CHARS {
                            return None;
                        }
                        run.text = clean_line(&run.text);
                        run.style = std::mem::take(&mut run.style).clean();
                    }
                }
                if size > MAX_CHARS {
                    return None;
                }
            }
        }
        Some(Self { columns, rows, size })
    }

    pub fn columns(&self) -> u16 {
        self.columns
    }

    pub fn rows(&self) -> &[Vec<TableCell>] {
        &self.rows
    }

    /// The text of the cell `cell` of the row `row`, its lines joined by `\n`.
    pub fn cell_text(&self, row: usize, cell: usize) -> Option<String> {
        let lines = &self.rows.get(row)?.get(cell)?.lines;
        Some(lines.iter().map(|line| line.iter().map(|run| run.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n"))
    }

    /// This table with the text of one cell made `text`. What stays of the old text at its start
    /// and end keeps its look; what is new takes the look of the character before it (not its
    /// link, unless the link goes on after it; not its rise, unless it is inside raised text).
    /// `None` when there is no such cell, or the table would pass a cap.
    pub fn with_cell_text(&self, row: usize, cell: usize, text: &str) -> Option<Self> {
        if text.len() > MAX_CHARS {
            return None;
        }
        // The same text: the same table (its runs are not joined anew, which would be a change).
        if self.cell_text(row, cell)? == text.replace("\r\n", "\n").replace('\r', "\n") {
            return Some(self.clone());
        }
        let lines = &self.rows.get(row)?.get(cell)?.lines;
        // Each old character with the look of its run, by reference: a style is copied only for a
        // run that is made (a long cell with a long link would otherwise copy the link for every
        // character).
        let plain = Style::default();
        let mut old: Vec<(char, &Style)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                old.push(('\n', &plain));
            }
            for run in line {
                old.extend(run.text.chars().map(|c| (c, &run.style)));
            }
        }
        let new: Vec<char> = text.replace("\r\n", "\n").replace('\r', "\n").chars().collect();
        let start = old.iter().zip(&new).take_while(|((a, _), b)| a == *b).count();
        let most = old.len().min(new.len()).saturating_sub(start);
        let end = old.iter().rev().zip(new.iter().rev()).take(most).take_while(|((a, _), b)| a == *b).count();
        let kept_from = old.len().saturating_sub(end);
        let before = start.checked_sub(1).and_then(|i| old.get(i)).filter(|(c, _)| *c != '\n');
        // The first character that stays after the new text: a link goes on only into it.
        let after = old.get(kept_from);
        // (At the start of a cell with nothing kept around it, the look of what it replaces.)
        let mut look = before.or(after).or_else(|| old.get(start)).map(|(_, style)| (*style).clone()).unwrap_or_default();
        // (After a superscript or a subscript, or before one at the start, it is on the line: as
        // [`RichText::typing_style_at`] has it. Not in place of the end of one.)
        let raised = |c: Option<&(char, &Style)>| c.is_some_and(|(_, style)| style.raised.is_some());
        let replaced = old.get(start..kept_from).and_then(<[_]>::first);
        if look.raised.is_some() && !(before.is_some() && (raised(after) || raised(replaced))) {
            let line = old.get(..start).unwrap_or_default().iter().rev().take_while(|(c, _)| *c != '\n');
            look = match line.map(|(_, style)| *style).find(|style| style.raised.is_none()) {
                Some(style) => style.clone(),
                None => Style { raised: None, size: None, ..look },
            };
        }
        // (Nor when the look is that of an earlier run, and the text just before is in no link or another.)
        let same = |c: Option<&(char, &Style)>| c.is_some_and(|(_, style)| style.link == look.link);
        if look.link.is_some() && !(same(after) && (before.is_none() || same(before))) {
            look.link = None;
        }
        let inserted = new.get(start..new.len().saturating_sub(end))?;
        let styled = old.get(..start)?.iter().copied().chain(inserted.iter().map(|c| (*c, &look))).chain(old.get(kept_from..)?.iter().copied());
        let mut out: Vec<Vec<CellText>> = vec![Vec::new()];
        for (c, style) in styled {
            if c == '\n' {
                out.push(Vec::new());
                continue;
            }
            let Some(line) = out.last_mut() else { continue };
            match line.last_mut() {
                Some(run) if run.style == *style => run.text.push(c),
                _ => line.push(CellText { text: c.to_string(), style: style.clone() }),
            }
        }
        let mut rows = self.rows.clone();
        rows.get_mut(row)?.get_mut(cell)?.lines = out;
        Self::new(self.columns, rows)
    }

    /// An empty cell with the look of `like` (its colour, alignment and heading), one row and
    /// one column wide.
    fn empty_like(like: Option<&TableCell>) -> TableCell {
        TableCell {
            lines: vec![Vec::new()],
            header: like.is_some_and(|c| c.header),
            colspan: 1,
            rowspan: 1,
            background: like.and_then(|c| c.background.clone()),
            alignment: like.map(|c| c.alignment).unwrap_or_default(),
        }
    }

    /// This table with an empty row after its last one. Each of its cells looks as the cell
    /// above it, whichever row that cell starts in and however many columns it spans. `None` past
    /// a cap.
    pub fn with_row_added(&self) -> Option<Self> {
        let columns = usize::from(self.columns);
        // The cell that covers each column in the last row, as the rows are laid out.
        let mut covering: Vec<Option<(&TableCell, usize)>> = vec![None; columns];
        for (r, row) in self.rows.iter().enumerate() {
            let mut at = 0;
            for cell in row {
                while covering.get(at).is_some_and(|c| c.is_some_and(|(_, end)| end > r)) {
                    at += 1;
                }
                let span = usize::from(cell.colspan.max(1));
                let end = r.saturating_add(usize::from(cell.rowspan.max(1)));
                for slot in covering.iter_mut().take(at.saturating_add(span).min(columns)).skip(at) {
                    *slot = Some((cell, end));
                }
                at = at.saturating_add(span);
            }
        }
        let last = self.rows.len().saturating_sub(1);
        let row = covering.iter().map(|c| Self::empty_like(c.filter(|(_, end)| *end > last).map(|(cell, _)| cell))).collect();
        let mut rows = self.rows.clone();
        rows.push(row);
        Self::new(self.columns, rows)
    }

    /// This table with an empty column after its last one: each row gets one cell more, in the
    /// new column, with the look of the cell beside it (one of a row above that reaches into this
    /// row too), else of the row's last cell. A row that is short of the old columns (counting
    /// the cells of rows above that reach into it) gets empty cells first, so that its new cell
    /// is in the new column too. `None` past a cap.
    pub fn with_column_added(&self) -> Option<Self> {
        let columns = usize::from(self.columns);
        // The cell that covers each column, as the rows are laid out: its row, its place in the
        // row, and the row it ends before.
        let mut covering: Vec<Option<(usize, usize, usize)>> = vec![None; columns];
        let mut rows = self.rows.clone();
        for (r, row) in rows.iter_mut().enumerate() {
            let mut taken: Vec<bool> = covering.iter().map(|c| c.is_some_and(|(_, _, end)| end > r)).collect();
            let mut at = 0;
            for (i, cell) in row.iter().enumerate() {
                while taken.get(at).copied().unwrap_or(false) {
                    at += 1;
                }
                let span = usize::from(cell.colspan.max(1));
                let end = r.saturating_add(usize::from(cell.rowspan.max(1)));
                for column in at..at.saturating_add(span).min(columns) {
                    if let (Some(slot), Some(cover)) = (taken.get_mut(column), covering.get_mut(column)) {
                        (*slot, *cover) = (true, Some((r, i, end)));
                    }
                }
                at = at.saturating_add(span);
            }
            let short = taken.iter().filter(|slot| !**slot).count();
            let beside = covering.last().copied().flatten().filter(|(_, _, end)| *end > r).and_then(|(from, i, _)| self.rows.get(from)?.get(i));
            let cell = Self::empty_like(beside.or(row.last()));
            row.extend((0..short).map(|_| Self::empty_like(None)));
            row.push(cell);
        }
        Self::new(self.columns.checked_add(1)?, rows)
    }

    pub fn plain(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| {
                        cell.lines
                            .iter()
                            .map(|line| {
                                let mut text = String::new();
                                for run in line {
                                    append_plain_run(&mut text, &run.text, &run.style);
                                }
                                text
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn append_plain_run(out: &mut String, text: &str, style: &Style) {
    // A manual line break is a new line in the plain part, never the separator character itself.
    if text.contains(LINE_BREAK) {
        out.push_str(&text.replace(LINE_BREAK, "\n"));
    } else {
        out.push_str(text);
    }
    // Only an address the HTML part would write, as it writes it (trimmed).
    if let Some(url) = style.link.as_deref().and_then(safe_link) {
        append_plain_link(out, text, &url);
    }
}

/// ` <url>` after `shown` (a link's text, or a picture's description), unless it already says it.
fn append_plain_link(out: &mut String, shown: &str, url: &str) {
    let shown = shown.trim();
    let bare = url.split_once(':').map_or(url, |(_, r)| r.trim_start_matches('/'));
    // A telephone number says its link however it is spaced (`+44 (0)20…`).
    let digits = |t: &str| t.replace("(0)", "").chars().filter(char::is_ascii_digit).collect::<String>();
    let number = url.to_ascii_lowercase().starts_with("tel:") && digits(shown) == digits(bare);
    // A host after `//` (`https://`, not `mailto:`) may have a user name before it.
    let authority = url.split_once(':').is_some_and(|(_, r)| r.starts_with("//"));
    if !number && !same_address(shown, url, authority) && !same_address(shown, bare, authority) {
        out.push_str(&format!(" <{url}>"));
    }
}

/// Whether two addresses are the same: their scheme and host (`https://Lumen.example` of
/// `https://Lumen.example/Sale`, `Lumen.example` of `Lumen.example/Sale`) in either case, what
/// follows (path, query) letter for letter, as `/Sale` and `/sale` can be different pages. With an
/// `authority`, a user name before the host (`Ada@` of `https://Ada@Lumen.example`) is letter for
/// letter too; a mail address (`Ada@Lumen.example` of `mailto:`) has none and is in either case.
fn same_address(a: &str, b: &str, authority: bool) -> bool {
    // Where the user name starts (after the scheme), where the host starts and where it ends.
    let bounds = |s: &str| {
        let user = s.find("://").filter(|&i| !s[..i].contains(['/', '?', '#'])).map_or(0, |i| i + 3);
        let end = s[user..].find(['/', '?', '#']).map_or(s.len(), |i| user + i);
        let host = if authority { s[user..end].rfind('@').map_or(user, |i| user + i + 1) } else { user };
        (user, host, end)
    };
    let ((a_user, a_host, a_end), (b_user, b_host, b_end)) = (bounds(a), bounds(b));
    a[..a_user].eq_ignore_ascii_case(&b[..b_user])
        && a[a_user..a_host] == b[b_user..b_host]
        && a[a_host..a_end].eq_ignore_ascii_case(&b[b_host..b_end])
        && a[a_end..] == b[b_end..]
}

impl Run {
    pub fn new(text: impl Into<String>, style: Style) -> Run {
        Run { text: text.into(), style, picture: None, table: None, rule: false }
    }

    /// The picture `id`, as it stands in the text.
    pub fn picture(id: u32, style: Style) -> Run {
        Run { picture: Some(id), ..Run::new(OBJECT, style) }
    }

    pub fn table(table: std::sync::Arc<PastedTable>) -> Run {
        Run { table: Some(table), ..Run::plain(OBJECT.to_string()) }
    }

    /// A horizontal line.
    pub fn rule() -> Run {
        Run { rule: true, ..Run::plain(OBJECT) }
    }

    /// Whether it is one thing that isn't text: a picture, a table or a horizontal line.
    pub fn is_object(&self) -> bool {
        self.picture.is_some() || self.table.is_some() || self.rule
    }

    pub fn plain(text: impl Into<String>) -> Run {
        Run::new(text, Style::default())
    }

    fn chars(&self) -> usize {
        self.text.chars().count()
    }
}

/// One paragraph: its runs, whether it is a list item, and how deep in its list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Paragraph {
    pub runs: Vec<Run>,
    #[serde(skip_serializing_if = "is_none_list")]
    pub list: ListKind,
    /// How deep the paragraph is indented, 0 to [`MAX_LEVEL`]: a list item's level in its list, or
    /// the steps of Increase Indent on an ordinary paragraph (#1658). (Stored before levels
    /// existed, it is missing, and 0.)
    #[serde(skip_serializing_if = "is_zero")]
    pub level: u8,
    /// How its lines sit; a list item is always left. (Stored before alignment existed, it is
    /// missing, and left; a value this version doesn't know reads as left.)
    #[serde(deserialize_with = "crate::sync::lenient_or_default", skip_serializing_if = "is_left")]
    pub align: Align,
    /// Part of the signature put in a message (R4.5): what choosing another replaces, and what is
    /// swapped when the From account changes.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub signature: bool,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn is_none_list(l: &ListKind) -> bool {
    *l == ListKind::None
}

fn is_left(a: &Align) -> bool {
    *a == Align::Left
}

impl Paragraph {
    pub fn new(runs: Vec<Run>, list: ListKind) -> Paragraph {
        let mut p = Paragraph { runs, list, level: 0, align: Align::Left, signature: false };
        p.normalize();
        p
    }

    /// The same paragraph at an indent level (kept within 0 to [`MAX_LEVEL`]).
    pub fn at_level(mut self, level: u8) -> Paragraph {
        self.level = level.min(MAX_LEVEL);
        self
    }

    /// The same paragraph aligned `align` (a list item stays left).
    pub fn aligned(mut self, align: Align) -> Paragraph {
        self.align = if self.list == ListKind::None { align } else { Align::Left };
        self
    }

    /// The same paragraph (its kind, level, alignment and all) holding `runs` instead.
    pub fn with_runs(&self, runs: Vec<Run>) -> Paragraph {
        let mut p = Paragraph { runs, ..self.clone() };
        p.normalize();
        p
    }

    /// The paragraph's text without formatting.
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    pub fn chars(&self) -> usize {
        self.runs.iter().map(Run::chars).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.iter().all(|r| r.text.is_empty())
    }

    /// An empty paragraph of the same kind.
    fn same_kind(&self) -> Paragraph {
        Paragraph { runs: Vec::new(), list: self.list, level: self.level, align: self.align, signature: self.signature }
    }

    /// Drop empty runs and join neighbours that look the same.
    fn normalize(&mut self) {
        let mut out: Vec<Run> = Vec::with_capacity(self.runs.len());
        for run in std::mem::take(&mut self.runs) {
            if run.text.is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.style == run.style && !last.is_object() && !run.is_object() => last.text.push_str(&run.text),
                _ => out.push(run),
            }
        }
        self.runs = out;
    }

    /// Make a run start at character `offset` (clamped to the paragraph); the index of that run
    /// (`runs.len()` at the end).
    fn split_at(&mut self, offset: usize) -> usize {
        let mut seen = 0;
        for i in 0..self.runs.len() {
            let Some(run) = self.runs.get_mut(i) else { break };
            let n = run.chars();
            if offset <= seen {
                return i;
            }
            if offset < seen + n {
                let byte = run.text.char_indices().nth(offset - seen).map_or(run.text.len(), |(b, _)| b);
                let tail = run.text.split_off(byte);
                let style = run.style.clone();
                self.runs.insert(i + 1, Run::new(tail, style));
                return i + 1;
            }
            seen += n;
        }
        self.runs.len()
    }

    /// Cut the paragraph at `offset`: what follows becomes a paragraph of the same kind.
    fn split_off(&mut self, offset: usize) -> Paragraph {
        let i = self.split_at(offset);
        let tail = if i < self.runs.len() { self.runs.split_off(i) } else { Vec::new() };
        Paragraph { runs: tail, list: self.list, level: self.level, align: self.align, signature: self.signature }
    }

    /// [`RichText::typing_style_at`], its link still in it.
    fn typing_style_at(&self, offset: usize) -> Style {
        let style = self.style_at(offset);
        let next = || self.style_at(offset.saturating_add(1)).raised;
        if style.raised.is_none() || (offset > 0 && offset < self.chars() && next().is_some()) {
            return style;
        }
        let mut seen = 0;
        let mut on_the_line = None;
        for run in &self.runs {
            if seen >= offset {
                break;
            }
            seen += run.chars();
            if run.style.raised.is_none() && run.picture.is_none() && run.table.is_none() {
                on_the_line = Some(&run.style);
            }
        }
        on_the_line.cloned().unwrap_or(Style { raised: None, size: None, ..style })
    }

    /// The style of the character before `offset`, or of the first character at the start.
    fn style_at(&self, offset: usize) -> Style {
        if offset == 0 {
            return self.runs.first().map(|r| r.style.clone()).unwrap_or_default();
        }
        let mut seen = 0;
        for run in &self.runs {
            let n = run.chars();
            if offset > seen && offset <= seen + n {
                return run.style.clone();
            }
            seen += n;
        }
        self.runs.last().map(|r| r.style.clone()).unwrap_or_default()
    }

    /// Apply `f` to the runs between two offsets of this paragraph.
    fn restyle(&mut self, from: usize, to: usize, f: &impl Fn(&mut Style)) {
        if from >= to {
            return;
        }
        let a = self.split_at(from);
        let b = self.split_at(to);
        for run in self.runs.iter_mut().take(b).skip(a) {
            f(&mut run.style);
        }
        self.normalize();
    }

    /// The tables between two offsets, their cells' text written plainly.
    fn plain_tables(&mut self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        let a = self.split_at(from);
        let b = self.split_at(to);
        for run in self.runs.iter_mut().take(b).skip(a) {
            let plain = run.table.as_ref().filter(|t| t.has_look()).map(|t| std::sync::Arc::new(t.without_look()));
            if plain.is_some() {
                run.table = plain;
            }
        }
        self.normalize();
    }

    /// Whether every run between two offsets passes `f` (an empty span: the style at `from`).
    fn all(&self, from: usize, to: usize, f: &impl Fn(&Style) -> bool) -> bool {
        if from >= to {
            return true;
        }
        let mut seen = 0;
        for run in &self.runs {
            let n = run.chars();
            let (start, end) = (seen, seen + n);
            if end > from && start < to && !f(&run.style) {
                return false;
            }
            seen = end;
        }
        true
    }
}

/// A change of formatting over a span of text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Bold(bool),
    Italic(bool),
    Underline(bool),
    /// Points, clamped to [`MIN_SIZE`]..=[`MAX_SIZE`]; `None` for the message's own size.
    Size(Option<u8>),
    /// An address [`safe_link`] accepts, or `None` to remove the link.
    Link(Option<String>),
    /// A `#rrggbb` colour ([`safe_color`]), or `None` for the message's own.
    Color(Option<String>),
    /// A font, or `None` for the message's own.
    Font(Option<Font>),
    /// A `#rrggbb` highlight ([`safe_color`]), or `None` for none.
    Highlight(Option<String>),
    /// Every look of another piece of text (Format Painter): all of [`Style`] but the link, which
    /// is where the text leads, not how it looks.
    Look(Style),
    /// Back to plain text, links and all.
    Clear,
}

impl Format {
    fn apply(&self, style: &mut Style) {
        match self {
            Format::Bold(on) => style.bold = *on,
            Format::Italic(on) => style.italic = *on,
            Format::Underline(on) => style.underline = *on,
            Format::Size(size) => style.size = size.map(clamp_size),
            Format::Link(url) => style.link = url.as_deref().and_then(safe_link),
            Format::Color(color) => style.color = color.as_deref().and_then(safe_color),
            Format::Font(font) => style.font = font.clone(),
            Format::Highlight(color) => style.highlight = color.as_deref().and_then(safe_color),
            Format::Look(look) => {
                let link = style.link.take();
                *style = Style { link, ..look.clone().clean() };
            }
            Format::Clear => *style = Style::default(),
        }
    }
}

/// A rich-text document: at least one paragraph, runs never empty, neighbouring runs never
/// alike, no control characters but the tab. Deserializing cleans whatever comes in.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "RawText")]
pub struct RichText {
    paragraphs: Vec<Paragraph>,
}

/// A document as it was stored or sent, before it is cleaned.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawText {
    paragraphs: Vec<Paragraph>,
}

impl From<RawText> for RichText {
    fn from(raw: RawText) -> RichText {
        RichText::from_paragraphs(raw.paragraphs)
    }
}

impl Default for RichText {
    fn default() -> Self {
        RichText::new()
    }
}

impl RichText {
    /// One empty paragraph.
    pub fn new() -> RichText {
        RichText { paragraphs: vec![Paragraph::default()] }
    }

    /// Plain text, one paragraph per line.
    pub fn from_plain(text: &str) -> RichText {
        let paragraphs = lines(text).into_iter().map(|l| Paragraph::new(vec![Run::plain(l)], ListKind::None)).collect();
        RichText::from_paragraphs(paragraphs)
    }

    /// Paragraphs from anywhere, cleaned: line breaks inside a run start a new paragraph of the
    /// same kind, styles are cleaned, and what is over the caps is dropped.
    pub fn from_paragraphs(paragraphs: Vec<Paragraph>) -> RichText {
        let mut out: Vec<Paragraph> = Vec::new();
        let mut budget = MAX_CHARS;
        'all: for p in paragraphs {
            let level = p.level.min(MAX_LEVEL);
            let align = if p.list == ListKind::None { p.align } else { Align::Left };
            let mut cur = Paragraph { runs: Vec::new(), list: p.list, level, align, signature: p.signature };
            for run in p.runs {
                let style = run.style.clean();
                if let Some(table) = run.table {
                    if table.size < budget {
                        budget -= table.size + 1;
                        cur.runs.push(Run::table(table));
                    }
                    continue;
                }
                if let Some(id) = run.picture {
                    if budget == 0 {
                        break;
                    }
                    budget -= 1;
                    cur.runs.push(Run::picture(id, style));
                    continue;
                }
                if run.rule {
                    if budget == 0 {
                        break;
                    }
                    budget -= 1;
                    cur.runs.push(Run::rule());
                    continue;
                }
                for (i, line) in lines(&run.text).into_iter().enumerate() {
                    if i > 0 {
                        cur.normalize();
                        out.push(std::mem::replace(&mut cur, Paragraph { runs: Vec::new(), list: p.list, level, align, signature: p.signature }));
                        budget = budget.saturating_sub(1);
                        if out.len() >= MAX_PARAGRAPHS || budget == 0 {
                            break 'all;
                        }
                    }
                    let n = line.chars().count();
                    let line = if n > budget { line.chars().take(budget).collect() } else { line };
                    budget = budget.saturating_sub(n.min(budget));
                    cur.runs.push(Run::new(line, style.clone()));
                }
            }
            cur.normalize();
            out.push(cur);
            budget = budget.saturating_sub(1);
            if out.len() >= MAX_PARAGRAPHS || budget == 0 {
                break;
            }
        }
        if out.is_empty() {
            out.push(Paragraph::default());
        }
        RichText { paragraphs: out }
    }

    pub fn paragraphs(&self) -> &[Paragraph] {
        &self.paragraphs
    }

    /// The text without formatting: the paragraphs joined by `\n`. Positions count its characters.
    pub fn text(&self) -> String {
        self.paragraphs.iter().map(Paragraph::text).collect::<Vec<_>>().join("\n")
    }

    /// Characters in [`RichText::text`].
    pub fn len(&self) -> usize {
        self.paragraphs.iter().map(Paragraph::chars).sum::<usize>() + self.paragraphs.len().saturating_sub(1)
    }

    /// No text at all (one empty paragraph).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether it says anything in words: a picture or a horizontal line has none.
    pub fn has_words(&self) -> bool {
        self.paragraphs.iter().flat_map(|p| &p.runs).any(|r| match &r.table {
            Some(table) => !table.plain().trim().is_empty(),
            None => !r.is_object() && !r.text.trim().is_empty(),
        })
    }

    /// Whether it holds a horizontal line.
    pub fn has_rules(&self) -> bool {
        self.paragraphs.iter().flat_map(|p| &p.runs).any(|r| r.rule)
    }

    /// Whether anything in it is more than plain text.
    pub fn has_formatting(&self) -> bool {
        self.paragraphs.iter().any(|p| {
            p.list != ListKind::None || p.level != 0 || p.align != Align::Left || p.runs.iter().any(|r| !r.style.is_plain() || r.is_object())
        })
    }

    /// The pictures' ids, in the order they stand.
    pub fn pictures(&self) -> Vec<u32> {
        self.paragraphs.iter().flat_map(|p| &p.runs).filter_map(|r| r.picture).collect()
    }

    /// The text as it goes in a plain-text part: bullets as `- `, numbers as `1. `, and a link's
    /// address after its text when the text doesn't say it, a horizontal line as `----------`.
    /// Pictures are left out.
    pub fn to_plain(&self) -> String {
        self.to_plain_with(|_| None)
    }

    /// [`RichText::to_plain`], with a picture as its description in brackets when `describe` has
    /// one for it (`[Lumen Studio logo]`), its link's address after it as a text link's is (one
    /// [`safe_link`] accepts), else left out.
    pub fn to_plain_with(&self, describe: impl Fn(u32) -> Option<String>) -> String {
        let mut out = String::new();
        let numbers = numbers(&self.paragraphs);
        for (i, p) in self.paragraphs.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for _ in 0..p.level {
                out.push_str("   ");
            }
            match p.list {
                ListKind::None => {}
                ListKind::Bullet => out.push_str("- "),
                ListKind::Numbered => out.push_str(&format!("{}. ", numbers.get(i).copied().unwrap_or(1))),
            }
            for (n, run) in p.runs.iter().enumerate() {
                // (A horizontal line has a line of its own.)
                if n > 0 && !out.ends_with('\n') && (run.rule || p.runs.get(n - 1).is_some_and(|r| r.rule)) {
                    out.push('\n');
                }
                if let Some(table) = &run.table {
                    out.push_str(&table.plain());
                    continue;
                }
                if run.rule {
                    // (As a message's own line reads in text, `mailcraft_html::to_text`.)
                    out.push_str("----------");
                    continue;
                }
                if let Some(id) = run.picture {
                    if let Some(text) = describe(id).map(|t| clean_line(&t)).filter(|t| !t.trim().is_empty()) {
                        out.push_str(&format!("[{}]", text.trim()));
                        // Only an address the HTML part would write.
                        if let Some(url) = run.style.link.as_deref().and_then(safe_link) {
                            append_plain_link(&mut out, &text, &url);
                        }
                    }
                    continue;
                }
                append_plain_run(&mut out, &run.text, &run.style);
            }
        }
        out
    }

    /// The first and last paragraph of the signature put in it.
    fn signature_paragraphs(&self) -> Option<(usize, usize)> {
        let first = self.paragraphs.iter().position(|p| p.signature)?;
        let last = self.paragraphs.iter().rposition(|p| p.signature)?;
        Some((first, last))
    }

    /// The position the signature put in it starts at.
    pub fn signature_start(&self) -> Option<usize> {
        let (a, _) = self.signature_paragraphs()?;
        Some(self.paragraphs.iter().take(a).map(|p| p.chars() + 1).sum())
    }

    /// The signature put in it, as a document of its own; `None` when there is none.
    pub fn signature(&self) -> Option<RichText> {
        let (a, b) = self.signature_paragraphs()?;
        let paragraphs = self.paragraphs.get(a..=b)?.iter().map(|p| Paragraph { signature: false, ..p.clone() }).collect();
        Some(RichText::from_paragraphs(paragraphs))
    }

    /// The text before the signature, the signature, and the text after it, when it has one.
    pub fn around_signature(&self) -> Option<(Option<RichText>, RichText, Option<RichText>)> {
        let (a, b) = self.signature_paragraphs()?;
        let part = |range: &[Paragraph]| (!range.is_empty()).then(|| RichText::from_paragraphs(range.to_vec()));
        Some((self.paragraphs.get(..a).and_then(part), self.signature()?, self.paragraphs.get(b + 1..).and_then(part)))
    }

    /// Put `sig` in as the signature: in place of the one there, else as paragraphs of their own
    /// at `at` (the paragraph there is cut; an empty rest of the last paragraph is left out).
    pub fn put_signature(&mut self, sig: &RichText, at: usize) -> Result<(), ModelError> {
        let marked: Vec<Paragraph> = sig.paragraphs.iter().map(|p| Paragraph { signature: true, ..p.clone() }).collect();
        let too_much = || ModelError::Invalid("the message can't hold that much text".into());
        let combined = self.storage_len().saturating_add(sig.storage_len());
        let lines = self.paragraphs.len().saturating_add(marked.len());
        if let Some((a, b)) = self.signature_paragraphs() {
            let Some(replaced) = self.paragraphs.get(a..=b) else { return Err(ModelError::Invalid("no such signature".into())) };
            let replaced_size =
                replaced.iter().flat_map(|p| &p.runs).map(|r| r.text.chars().count() + r.table.as_ref().map_or(0, |table| table.size)).sum::<usize>()
                    + replaced.len().saturating_sub(1);
            if combined.saturating_sub(replaced_size) > MAX_CHARS || lines.saturating_sub(replaced.len()) > MAX_PARAGRAPHS {
                return Err(too_much());
            }
            self.paragraphs.splice(a..=b, marked);
            return Ok(());
        }
        let (pi, off) = self.locate(at)?;
        let last = pi + 1 == self.paragraphs.len();
        let Some(target) = self.paragraphs.get_mut(pi) else { return Err(ModelError::Invalid("no such paragraph".into())) };
        let keep_tail = !last || off < target.chars();
        if combined.saturating_add(1 + usize::from(keep_tail)) > MAX_CHARS || lines.saturating_add(usize::from(keep_tail)) > MAX_PARAGRAPHS {
            return Err(too_much());
        }
        let tail = target.split_off(off);
        let mut new = marked;
        if keep_tail {
            new.push(Paragraph { signature: false, ..tail });
        }
        self.paragraphs.splice(pi + 1..pi + 1, new);
        Ok(())
    }

    /// Take the signature out, if there is one.
    pub fn remove_signature(&mut self) {
        if let Some((a, b)) = self.signature_paragraphs() {
            self.paragraphs.drain(a..=b);
            if self.paragraphs.is_empty() {
                self.paragraphs.push(Paragraph::default());
            }
        }
    }

    /// The level of the list item `pos` is in (0 outside a list).
    pub fn level_at(&self, pos: usize) -> u8 {
        self.locate(pos).ok().and_then(|(p, _)| self.paragraphs.get(p)).map_or(0, |p| p.level)
    }

    /// Paragraph and offset of a position.
    fn locate(&self, pos: usize) -> Result<(usize, usize), ModelError> {
        let mut rest = pos;
        for (i, p) in self.paragraphs.iter().enumerate() {
            let n = p.chars();
            if rest <= n {
                return Ok((i, rest));
            }
            rest -= n + 1;
        }
        Err(ModelError::Invalid(format!("position {pos} is past the end of the text ({} characters)", self.len())))
    }

    /// `from` and `to` in order, both checked.
    fn span(&self, from: usize, to: usize) -> Result<(usize, usize), ModelError> {
        let (a, b) = (from.min(to), from.max(to));
        self.locate(b)?;
        Ok((a, b))
    }

    /// The table standing at the position `at`.
    pub fn table_at(&self, at: usize) -> Option<&std::sync::Arc<PastedTable>> {
        let (p, mut rest) = self.locate(at).ok()?;
        for run in &self.paragraphs.get(p)?.runs {
            if rest < run.chars() {
                return run.table.as_ref();
            }
            rest -= run.chars();
        }
        None
    }

    /// Make the text of one cell of the table at `at` be `text` ([`PastedTable::with_cell_text`]).
    pub fn set_table_cell(&mut self, at: usize, row: usize, cell: usize, text: &str) -> Result<(), ModelError> {
        self.change_table(at, "there is no table cell there, or the text is too long for it", |t| t.with_cell_text(row, cell, text))
    }

    /// Put an empty row after the last one of the table at `at` ([`PastedTable::with_row_added`]).
    pub fn add_table_row(&mut self, at: usize) -> Result<(), ModelError> {
        self.change_table(at, "there is no table there, or it has as many rows as a table can", PastedTable::with_row_added)
    }

    /// Put an empty column after the last one of the table at `at` ([`PastedTable::with_column_added`]).
    pub fn add_table_column(&mut self, at: usize) -> Result<(), ModelError> {
        self.change_table(at, "there is no table there, or it has as many columns as a table can", PastedTable::with_column_added)
    }

    /// The table at `at` made what `change` makes of it, within the text's caps.
    fn change_table(&mut self, at: usize, reason: &str, change: impl FnOnce(&PastedTable) -> Option<PastedTable>) -> Result<(), ModelError> {
        let none = || ModelError::Invalid(reason.into());
        let old = self.table_at(at).ok_or_else(none)?;
        let new = change(old).ok_or_else(none)?;
        if new == **old {
            return Ok(());
        }
        // The whole message counts: its text and every table's, this one as it would be.
        if self.storage_len().saturating_sub(old.size()).saturating_add(new.size()) > MAX_CHARS {
            return Err(none());
        }
        let (p, mut rest) = self.locate(at)?;
        for run in &mut self.paragraphs.get_mut(p).ok_or_else(none)?.runs {
            if rest < run.chars() {
                run.table = Some(std::sync::Arc::new(new));
                return Ok(());
            }
            rest -= run.chars();
        }
        Err(none())
    }

    /// The style of the character before `pos` (at a paragraph's start, of its first one).
    pub fn style_at(&self, pos: usize) -> Style {
        match self.locate(pos) {
            Ok((p, o)) => self.paragraphs.get(p).map(|p| p.style_at(o)).unwrap_or_default(),
            Err(_) => Style::default(),
        }
    }

    /// The style of what is typed at `pos`: of the character before it, without its link (a link
    /// doesn't grow by typing at its end); right after a superscript or a subscript, of the text
    /// on the line before it.
    pub fn typing_style_at(&self, pos: usize) -> Style {
        let mut style = match self.locate(pos) {
            Ok((p, o)) => self.paragraphs.get(p).map(|p| p.typing_style_at(o)).unwrap_or_default(),
            Err(_) => Style::default(),
        };
        style.link = None;
        style
    }

    /// How the paragraph `pos` is in is aligned (left past the end).
    pub fn align_at(&self, pos: usize) -> Align {
        self.locate(pos).ok().and_then(|(p, _)| self.paragraphs.get(p)).map_or(Align::Left, |p| p.align)
    }

    /// The kind of the paragraph `pos` is in.
    pub fn list_at(&self, pos: usize) -> ListKind {
        self.locate(pos).ok().and_then(|(p, _)| self.paragraphs.get(p)).map_or(ListKind::None, |p| p.list)
    }

    /// Whether the paragraph `pos` is in has no text (false past the end).
    pub fn paragraph_is_empty(&self, pos: usize) -> bool {
        self.locate(pos).ok().and_then(|(p, _)| self.paragraphs.get(p)).is_some_and(Paragraph::is_empty)
    }

    /// Where the paragraph `pos` is in starts and ends, as `[from, to)` (the break after it not
    /// included); `None` past the end.
    pub fn paragraph_span(&self, pos: usize) -> Option<(usize, usize)> {
        let (p, off) = self.locate(pos).ok()?;
        let n = self.paragraphs.get(p)?.chars();
        Some((pos - off, pos - off + n))
    }

    /// The whole link the position is in or at an end of, as `[from, to)`.
    pub fn link_span(&self, pos: usize) -> Option<(usize, usize)> {
        let (pi, off) = self.locate(pos).ok()?;
        let p = self.paragraphs.get(pi)?;
        let base = pos - off;
        let mut bounds = Vec::with_capacity(p.runs.len());
        let mut seen = 0;
        for run in &p.runs {
            let n = run.chars();
            bounds.push((seen, seen + n, run.style.link.as_deref()));
            seen += n;
        }
        let i = bounds
            .iter()
            .position(|(a, b, l)| l.is_some() && *a < off && off <= *b)
            .or_else(|| bounds.iter().position(|(a, b, l)| l.is_some() && *a <= off && off < *b))?;
        let link = bounds.get(i)?.2;
        let mut first = i;
        while first > 0 && bounds.get(first - 1).is_some_and(|b| b.2 == link) {
            first -= 1;
        }
        let mut last = i;
        while bounds.get(last + 1).is_some_and(|b| b.2 == link) {
            last += 1;
        }
        Some((base + bounds.get(first)?.0, base + bounds.get(last)?.1))
    }

    /// Each paragraph `[from, to)` touches (at least the one `from` is in), with the offsets
    /// inside it.
    fn pieces(&self, from: usize, to: usize) -> Result<Vec<(usize, usize, usize)>, ModelError> {
        let (from, to) = self.span(from, to)?;
        let (pa, oa) = self.locate(from)?;
        let (pb, ob) = self.locate(to)?;
        let mut out = Vec::new();
        for i in pa..=pb {
            let n = self.paragraphs.get(i).map_or(0, Paragraph::chars);
            let start = if i == pa { oa } else { 0 };
            let end = if i == pb { ob } else { n };
            out.push((i, start, end));
        }
        Ok(out)
    }

    /// Whether all the text in `[from, to)` passes `f`; for an empty span, the style at `from`.
    pub fn all(&self, from: usize, to: usize, f: impl Fn(&Style) -> bool) -> Result<bool, ModelError> {
        let (from, to) = self.span(from, to)?;
        if from == to {
            return Ok(f(&self.style_at(from)));
        }
        let pieces = self.pieces(from, to)?;
        let any_text = pieces.iter().any(|(_, a, b)| a < b);
        if !any_text {
            return Ok(f(&self.style_at(from)));
        }
        Ok(pieces.iter().all(|(i, a, b)| self.paragraphs.get(*i).is_none_or(|p| p.all(*a, *b, &f))))
    }

    /// Whether every paragraph `[from, to)` takes in (see [`RichText::set_list`]) is of `kind`.
    pub fn all_lists(&self, from: usize, to: usize, kind: ListKind) -> Result<bool, ModelError> {
        Ok(self.whole_paragraphs(from, to)?.iter().all(|i| self.paragraphs.get(*i).is_some_and(|p| p.list == kind)))
    }

    /// Whether every ordinary paragraph `[from, to)` takes in (see [`RichText::set_align`]) is
    /// aligned `align`.
    pub fn all_aligned(&self, from: usize, to: usize, align: Align) -> Result<bool, ModelError> {
        let paragraphs = self.whole_paragraphs(from, to)?;
        Ok(paragraphs.iter().filter_map(|i| self.paragraphs.get(*i)).filter(|p| p.list == ListKind::None).all(|p| p.align == align))
    }

    /// The paragraphs `[from, to)` takes in, for what is set on a whole paragraph (its kind, its
    /// alignment): each one it touches, but not one that starts where a selection ends, which
    /// only the break before it reaches (a line selected with its break ends there). An empty
    /// last line is the exception: Select All ends there.
    fn whole_paragraphs(&self, from: usize, to: usize) -> Result<Vec<usize>, ModelError> {
        let (from, to) = self.span(from, to)?;
        let pieces = self.pieces(from, to)?;
        let mut out: Vec<usize> = pieces.iter().map(|(i, _, _)| *i).collect();
        if from < to && to < self.len() && matches!(pieces.last(), Some((_, 0, 0))) {
            out.pop();
        }
        Ok(out)
    }

    /// A copy of `[from, to)`, formatting and all.
    pub fn slice(&self, from: usize, to: usize) -> Result<RichText, ModelError> {
        let pieces = self.pieces(from, to)?;
        let mut out = Vec::new();
        for (i, a, b) in pieces {
            let Some(p) = self.paragraphs.get(i) else { continue };
            let mut p = p.clone();
            let mut mid = p.split_off(a);
            mid.split_off(b - a);
            out.push(mid);
        }
        Ok(RichText::from_paragraphs(out))
    }

    // ---- edits ----

    /// Put `text` at `at` in `style`; line breaks in it start paragraphs of the kind (and the
    /// alignment) of the one it goes into. The position after it. Text that is over the caps by
    /// itself is refused like text there is no room left for: never put in without its end.
    pub fn insert(&mut self, at: usize, text: &str, style: &Style) -> Result<usize, ModelError> {
        let (p, _) = self.locate(at)?;
        let (list, level, align) = self.paragraphs.get(p).map_or((ListKind::None, 0, Align::Left), |p| (p.list, p.level, p.align));
        let style = style.clone().clean();
        let lines = lines(text);
        let whole = lines.iter().map(|l| l.chars().count()).sum::<usize>().saturating_add(lines.len().saturating_sub(1));
        let fragment = RichText::from_paragraphs(
            lines.into_iter().map(|l| Paragraph::new(vec![Run::new(l, style.clone())], list).at_level(level).aligned(align)).collect(),
        );
        if fragment.len() != whole {
            return Err(ModelError::Invalid("the message can't hold that much text".into()));
        }
        self.insert_rich(at, &fragment)
    }

    /// Put another document's paragraphs at `at` (pasting). Its first paragraph joins the one at
    /// `at` (and, when it goes in at that paragraph's start, gives it its kind if it is a list
    /// item; if it isn't and that paragraph is no list item, its alignment if it isn't left, and
    /// its indent if it is indented and that paragraph is empty); the others that are left take
    /// that paragraph's alignment, as typed lines do; its last is followed by the rest of that
    /// one, which so takes the last one's kind and alignment. The position after it.
    pub fn insert_rich(&mut self, at: usize, fragment: &RichText) -> Result<usize, ModelError> {
        let (pi, off) = self.locate(at)?;
        let added = fragment.len();
        if self.storage_len().saturating_add(fragment.storage_len()) > MAX_CHARS
            || self.paragraphs.len().saturating_add(fragment.paragraphs.len().saturating_sub(1)) > MAX_PARAGRAPHS
        {
            return Err(ModelError::Invalid("the message can't hold that much text".into()));
        }
        let Some(target) = self.paragraphs.get_mut(pi) else { return Err(ModelError::Invalid("no such paragraph".into())) };
        let mut tail = target.split_off(off);
        let own = target.align;
        let mut parts = fragment.paragraphs.iter().cloned();
        let Some(first) = parts.next() else { return Ok(at) };
        if off == 0 && first.list != ListKind::None {
            target.list = first.list;
            target.level = first.level;
            target.align = Align::Left;
        } else if off == 0 && target.list == ListKind::None {
            if first.align != Align::Left {
                target.align = first.align;
            }
            if tail.is_empty() && first.level != 0 {
                // An indented paragraph pasted on an empty line keeps its indent (#1658).
                target.level = first.level;
            }
        }
        target.runs.extend(first.runs);
        let rest: Vec<Paragraph> = parts.map(|p| if p.align == Align::Left { p.aligned(own) } else { p }).collect();
        match rest.split_last() {
            None => {
                target.runs.append(&mut tail.runs);
                target.normalize();
            }
            Some((last, middle)) => {
                target.normalize();
                let mut last = last.clone();
                last.runs.append(&mut tail.runs);
                last.normalize();
                let at_index = pi + 1;
                let mut new: Vec<Paragraph> = middle.to_vec();
                new.push(last);
                self.paragraphs.splice(at_index..at_index, new);
            }
        }
        Ok(at + added)
    }

    /// Put another document's paragraphs after the last one, as paragraphs of their own: none
    /// joins the paragraph there, and none is part of a signature. Nothing when it has none.
    pub fn append(&mut self, fragment: &RichText) -> Result<(), ModelError> {
        if self.storage_len().saturating_add(fragment.storage_len()).saturating_add(1) > MAX_CHARS
            || self.paragraphs.len().saturating_add(fragment.paragraphs.len()) > MAX_PARAGRAPHS
        {
            return Err(ModelError::Invalid("the message can't hold that much text".into()));
        }
        self.paragraphs.extend(fragment.paragraphs.iter().map(|p| Paragraph { signature: false, ..p.clone() }));
        Ok(())
    }

    /// Text plus the data held by table objects, for storage and history limits.
    pub(super) fn storage_len(&self) -> usize {
        self.pasted_tables().fold(self.len(), |size, table| size.saturating_add(table.size))
    }

    fn pasted_tables(&self) -> impl Iterator<Item = &std::sync::Arc<PastedTable>> {
        self.paragraphs.iter().flat_map(|p| &p.runs).filter_map(|run| run.table.as_ref())
    }

    /// Remove `[from, to)`; a paragraph break inside it joins the paragraphs on either side
    /// (the first one's kind stays).
    pub fn delete(&mut self, from: usize, to: usize) -> Result<(), ModelError> {
        let (from, to) = self.span(from, to)?;
        if from == to {
            return Ok(());
        }
        let (pa, oa) = self.locate(from)?;
        let (pb, ob) = self.locate(to)?;
        if pa == pb {
            if let Some(p) = self.paragraphs.get_mut(pa) {
                let a = p.split_at(oa);
                let b = p.split_at(ob);
                if a < b {
                    p.runs.drain(a..b);
                }
                p.normalize();
            }
            return Ok(());
        }
        let tail = match self.paragraphs.get_mut(pb) {
            Some(p) => p.split_off(ob),
            None => return Ok(()),
        };
        if let Some(p) = self.paragraphs.get_mut(pa) {
            p.split_off(oa);
            p.runs.extend(tail.runs);
            p.normalize();
        }
        self.paragraphs.drain(pa + 1..=pb.min(self.paragraphs.len().saturating_sub(1)));
        Ok(())
    }

    /// Whether some text here has a look of its own ([`Style::has_look`]: bold, italic, underline,
    /// a colour, a highlight, a font or a size), or a table a cell background. A link alone is not one.
    pub fn has_look(&self) -> bool {
        self.paragraphs.iter().flat_map(|p| &p.runs).any(|run| match &run.table {
            Some(table) => table.has_look(),
            None => run.picture.is_none() && run.style.has_look(),
        })
    }

    /// Take the look off the cells of every table `[from, to)` touches ([`PastedTable::without_look`]):
    /// no background, the text written plainly; links, the cells, their lines and the grid stay.
    pub fn plain_tables(&mut self, from: usize, to: usize) -> Result<(), ModelError> {
        for (i, a, b) in self.pieces(from, to)? {
            if let Some(p) = self.paragraphs.get_mut(i) {
                p.plain_tables(a, b);
            }
        }
        Ok(())
    }

    /// Change how `[from, to)` looks. A link must be to an address [`safe_link`] accepts.
    pub fn format(&mut self, from: usize, to: usize, change: &Format) -> Result<(), ModelError> {
        if let Format::Link(Some(url)) = change
            && safe_link(url).is_none()
        {
            return Err(ModelError::Invalid(
                "a link goes to an address like https://..., mailto:... or ms-settings:..., never javascript:, vbscript:, data: or file:".into(),
            ));
        }
        if let Format::Color(Some(color)) | Format::Highlight(Some(color)) = change
            && safe_color(color).is_none()
        {
            return Err(ModelError::Invalid("a colour is written #rrggbb".into()));
        }
        for (i, a, b) in self.pieces(from, to)? {
            if let Some(p) = self.paragraphs.get_mut(i) {
                p.restyle(a, b, &|s: &mut Style| change.apply(s));
            }
        }
        Ok(())
    }

    /// Make every paragraph `[from, to)` touches a paragraph of `kind` (a list item is left), but
    /// for one only the break before it reaches.
    pub fn set_list(&mut self, from: usize, to: usize, kind: ListKind) -> Result<(), ModelError> {
        for i in self.whole_paragraphs(from, to)? {
            if let Some(p) = self.paragraphs.get_mut(i) {
                p.list = kind;
                if kind == ListKind::None {
                    p.level = 0;
                } else {
                    p.align = Align::Left;
                }
            }
        }
        Ok(())
    }

    /// Align every ordinary paragraph `[from, to)` touches, but for one only the break before
    /// it reaches; list items stay left.
    pub fn set_align(&mut self, from: usize, to: usize, align: Align) -> Result<(), ModelError> {
        for i in self.whole_paragraphs(from, to)? {
            if let Some(p) = self.paragraphs.get_mut(i).filter(|p| p.list == ListKind::None) {
                p.align = align;
            }
        }
        Ok(())
    }

    /// Move the paragraphs `[from, to)` takes in (see [`RichText::set_list`]) `by` levels deeper
    /// (or shallower when negative), within 0 to [`MAX_LEVEL`]: a list item in its list, an
    /// ordinary paragraph in from the left (#1658). Whether anything moved.
    pub fn indent(&mut self, from: usize, to: usize, by: i8) -> Result<bool, ModelError> {
        let mut moved = false;
        for i in self.whole_paragraphs(from, to)? {
            if let Some(p) = self.paragraphs.get_mut(i) {
                let level = p.level.saturating_add_signed(by).min(MAX_LEVEL);
                moved |= level != p.level;
                p.level = level;
            }
        }
        Ok(moved)
    }

    /// Make the text `text` with as small an edit as there is: the characters both share at the
    /// start and at the end keep their formatting, and what is typed in between takes the style
    /// of the character before it. What a plain editor's change becomes.
    ///
    /// A manual line break is a newline in `text`, one character for one, as in
    /// [`RichBody::plain`](crate::rich::RichBody::plain). One that was already there stays a
    /// manual line break when this text is written back. A newline in the part that changed
    /// starts a paragraph. A paragraph break already in the text keeps a newline of its own: a
    /// manual break beside it is not what an unchanged newline matches.
    pub fn set_text(&mut self, text: &str) -> Result<(), ModelError> {
        // (An [`OBJECT`] stays while the two are compared: a picture, a table or a line that is
        // still where it was stays, and the text around it keeps its look. One in what is new is
        // left out when it is put in.)
        let new: Vec<char> = text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| *c == '\n' || is_kept(*c)).collect();
        let old: Vec<char> = self.text().chars().collect();
        let (old_nl, new_nl) = (newline_counts(&old), newline_counts(&new));
        // The part of `old` in `a` and of `new` in `b` without what they share at their ends.
        let changed = |mut a: Range<usize>, mut b: Range<usize>| {
            while !a.is_empty() && !b.is_empty() && same_char(&old, a.start, &new, b.start, &old_nl, &new_nl) {
                (a.start, b.start) = (a.start + 1, b.start + 1);
            }
            while !a.is_empty() && !b.is_empty() && same_char(&old, a.end - 1, &new, b.end - 1, &old_nl, &new_nl) {
                (a.end, b.end) = (a.end - 1, b.end - 1);
            }
            (a, b)
        };
        let (was, now) = changed(0..old.len(), 0..new.len());
        // The objects between two changes stay as well, in their order. With fewer of them than
        // there were nothing says which one went, so none of them stays.
        let objects = |chars: &[char], r: &Range<usize>| -> Vec<usize> { r.clone().filter(|i| chars.get(*i) == Some(&OBJECT)).collect() };
        let (stood, stand) = (objects(&old, &was), objects(&new, &now));
        let kept = if stand.len() < stood.len() { 0 } else { stood.len() };
        let mut edits = Vec::with_capacity(kept + 1);
        let (mut a, mut b) = (was.start, now.start);
        for (o, n) in stood.iter().zip(&stand).take(kept) {
            edits.push(changed(a..*o, b..*n));
            (a, b) = (o + 1, n + 1);
        }
        edits.push(changed(a..was.end, b..now.end));
        let next = self.edited(&old, &new, &edits)?;
        *self = next;
        Ok(())
    }

    /// The text with the characters of `new` in place of those of `old` (its own), for each pair of
    /// ranges, in order. Built in one pass, however many there are. A paragraph break that goes
    /// joins the paragraphs on either side, and one that is new starts a paragraph of the same kind.
    fn edited(&self, old: &[char], new: &[char], edits: &[(Range<usize>, Range<usize>)]) -> Result<RichText, ModelError> {
        // The run each character is of; `None` for a paragraph break.
        let mut source: Vec<Option<&Run>> = Vec::with_capacity(old.len());
        for (i, p) in self.paragraphs.iter().enumerate() {
            if i > 0 {
                source.push(None);
            }
            for run in &p.runs {
                source.extend(std::iter::repeat_n(Some(run), run.chars()));
            }
        }
        let run_at = |i: usize| source.get(i).copied().flatten();
        let mut kinds = self.paragraphs.iter().map(Paragraph::same_kind);
        let mut cur = kinds.next().unwrap_or_default();
        let mut out = Vec::with_capacity(self.paragraphs.len());
        let (mut at, mut typed) = (0, false);
        for (was, now) in edits.iter().cloned().chain([(old.len()..old.len(), 0..0)]) {
            let mut last: Option<&Run> = None;
            for i in at..was.start {
                let Some(run) = run_at(i) else {
                    out.push(std::mem::replace(&mut cur, kinds.next().unwrap_or_default()));
                    last = None;
                    continue;
                };
                match (cur.runs.last_mut(), old.get(i)) {
                    (Some(end), Some(c)) if !run.is_object() && last.is_some_and(|l| std::ptr::eq(l, run)) => end.text.push(*c),
                    (_, Some(c)) if !run.is_object() => cur.runs.push(Run::new(*c, run.style.clone())),
                    _ => cur.runs.push(run.clone()),
                }
                last = Some(run);
            }
            if let Some(text) = new.get(now).filter(|t| !t.is_empty()) {
                // (As [`RichText::style_at`]: of the character before it, or of its paragraph's first.)
                let mut style = was.start.checked_sub(1).and_then(run_at).or_else(|| run_at(was.start)).map(|r| r.style.clone()).unwrap_or_default();
                // (Right after a superscript or a subscript, of the text on the line.)
                if style.raised.is_some() {
                    style = self.typing_style_at(was.start);
                }
                style.link = None;
                // (What alone is over the caps is cut to them.)
                let text = Paragraph::new(vec![Run::new(text.iter().collect::<String>(), style)], ListKind::None);
                for (n, line) in RichText::from_paragraphs(vec![text]).paragraphs.into_iter().enumerate() {
                    if n > 0 {
                        let next = Paragraph { signature: false, ..cur.same_kind() };
                        out.push(std::mem::replace(&mut cur, next));
                    }
                    cur.runs.extend(line.runs);
                }
                typed = true;
            }
            for _ in was.clone().filter(|i| run_at(*i).is_none()) {
                kinds.next();
            }
            at = was.end;
        }
        out.push(cur);
        out.iter_mut().for_each(Paragraph::normalize);
        let next = RichText { paragraphs: out };
        if typed && (next.storage_len() > MAX_CHARS || next.paragraphs.len() > MAX_PARAGRAPHS) {
            return Err(ModelError::Invalid("the message can't hold that much text".into()));
        }
        Ok(next)
    }
}

/// How many `\n` each prefix of `chars` holds. Index `i` is the count in `chars[..i]`.
fn newline_counts(chars: &[char]) -> Vec<u32> {
    let mut count = 0u32;
    let mut out = Vec::with_capacity(chars.len().saturating_add(1));
    out.push(0);
    for c in chars {
        if *c == '\n' {
            count = count.saturating_add(1);
        }
        out.push(count);
    }
    out
}

/// The same character, or a manual break standing for a newline that no paragraph break still needs.
fn same_char(old: &[char], oi: usize, new: &[char], ni: usize, old_nl: &[u32], new_nl: &[u32]) -> bool {
    match (old.get(oi), new.get(ni)) {
        (Some(a), Some(b)) if a == b => true,
        (Some(&LINE_BREAK), Some(&'\n')) => {
            let old_after = old_nl.get(old.len()).copied().unwrap_or(0).saturating_sub(old_nl.get(oi.saturating_add(1)).copied().unwrap_or(0));
            let new_after = new_nl.get(new.len()).copied().unwrap_or(0).saturating_sub(new_nl.get(ni.saturating_add(1)).copied().unwrap_or(0));
            let old_before = old_nl.get(oi).copied().unwrap_or(0);
            let new_before = new_nl.get(ni).copied().unwrap_or(0);
            old_after <= new_after && old_before <= new_before
        }
        _ => false,
    }
}

/// The number of each paragraph that is an item of a numbered list (0 for the others), as the
/// window, the plain-text part and the HTML part (`<ol>` in `<ol>`) all number them: an item
/// counts on from the item before it at its level, and a list starts again at 1 after anything
/// that ends it there: an ordinary paragraph, an item of the other kind at that level, or an item
/// at a shallower level.
pub fn numbers(paragraphs: &[Paragraph]) -> Vec<u32> {
    // Per level: the kind of the list open there, and how far it has counted.
    let mut open: Vec<(ListKind, u32)> = Vec::new();
    paragraphs
        .iter()
        .map(|p| {
            if p.list == ListKind::None {
                open.clear();
                return 0;
            }
            let level = usize::from(p.level.min(MAX_LEVEL));
            open.truncate(level + 1);
            while open.len() <= level {
                open.push((ListKind::None, 0));
            }
            let Some(here) = open.get_mut(level) else { return 0 };
            if here.0 != p.list {
                *here = (p.list, 0);
            }
            here.1 = here.1.saturating_add(1);
            if p.list == ListKind::Numbered { here.1 } else { 0 }
        })
        .collect()
}

#[cfg(test)]
mod align_tests;
#[cfg(test)]
mod auto_link_tests;
#[cfg(test)]
mod picture_link_tests;
#[cfg(test)]
mod plain_link_tests;
#[cfg(test)]
mod raised_tests;
#[cfg(test)]
mod table_cell_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod find_tests;
