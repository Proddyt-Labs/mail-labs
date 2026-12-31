// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message's HTML made fit to quote under a reply or forward.
//!
//! The original goes out to other people, who read it in programs that run what we never would,
//! so [`quotable`] writes it anew from its tokens and keeps only its look: the elements and
//! attributes that lay out and dress text, tables and pictures, by list. Nothing that runs, embeds
//! another document, sends a form or sets a style for the whole message is carried, nor anything
//! the sender hid, nor a picture the reading pane didn't draw. Pictures in the message (`cid:`)
//! and ordinary pictures on the web that it drew stay: the recipient's program decides whether to
//! fetch those. A picture written into the message (`data:`) is left out by [`quotable`];
//! [`quotable_with_pictures`] hands each one the reading pane drew (as it decoded it) to its caller, to go as a
//! part of its own, and refers to it by the Content-ID the caller gives it (#602).

use crate::blocks::{self, css_of, picture_url};
use crate::data::{self, Budget, Picture};
use crate::entities::{escape, unescape};
use crate::media::Env;
use crate::sheet::Sheet;
use crate::tokenizer::{Tag, Token, Tokenizer};
use crate::{MAX_INPUT_WITH_PICTURES, is_embedded, is_safe_url, truncate};

/// What is given a picture written into the message being quoted, with its type (`image/png`,
/// `image/jpeg`, `image/gif` or `image/webp`) and its bytes: the Content-ID it goes out under, or
/// `None` to leave it out.
pub type WrittenPicture<'w> = dyn FnMut(&str, &Picture) -> Option<String> + 'w;

/// The editor's policy for links in the owner's text.
type DraftLink = fn(&str) -> Option<String>;

/// Deepest elements may nest in what is written; tags opened deeper are left out, their text kept.
const MAX_DEPTH: usize = 128;

/// The elements carried. Anything else loses its tags and keeps its text, unless [`DROPPED`]
/// takes the text too.
const KEPT: [&str; 69] = [
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nobr",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];

/// Elements left out with everything inside them: what runs, embeds or asks, and the head.
const DROPPED: [&str; 18] = [
    "script", "style", "iframe", "frameset", "object", "applet", "button", "select", "textarea", "option", "optgroup", "datalist", "svg", "math",
    "template", "noscript", "title", "head",
];

/// Elements that never have content or an end tag.
const VOID: [&str; 20] = [
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "image", "img", "input", "isindex", "keygen", "link", "meta",
    "param", "source", "track", "wbr",
];

/// Elements that close an open paragraph.
const BLOCKS: [&str; 33] = [
    "address",
    "article",
    "aside",
    "blockquote",
    "center",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
];

/// Attributes carried on any kept element (`href` and `src` have rules of their own).
const ATTRIBUTES: [&str; 34] = [
    "align",
    "alt",
    "bgcolor",
    "border",
    "cellpadding",
    "cellspacing",
    "class",
    "clear",
    "color",
    "colspan",
    "dir",
    "face",
    "frame",
    "headers",
    "height",
    "hspace",
    "id",
    "lang",
    "noshade",
    "nowrap",
    "reversed",
    "role",
    "rowspan",
    "rules",
    "scope",
    "size",
    "span",
    "start",
    "style",
    "type",
    "valign",
    "value",
    "vspace",
    "width",
];

/// What, once CSS escapes, comments and spaces are gone, makes a `style` attribute fetch or run
/// something; a style holding one of these is left out whole.
const RISKY_STYLE: [&str; 9] = ["url(", "image(", "image-set(", "expression(", "@import", "behavior", "-moz-binding", "javascript:", "vbscript:"];

/// `html` reduced to what may go out under a reply or forward: the inside of its `<body>` (all of
/// it when it has none), written anew with the elements and attributes that give it its look.
///
/// Left out with what is inside them: scripts, style sheets, frames, objects, form controls, SVG
/// and MathML, templates, `noscript`, the head, comments, and every element hidden inline
/// (`display:none` and the rest `style.rs` reads as hidden, or the `hidden` attribute); and,
/// whatever it is in, everything the reading pane leaves out ([`parse`](crate::parse): what is
/// hidden, by a style sheet too, in a template, too small to read, or past what it reads), ended
/// where the pane ends it. Left out alone: every other element not on the list, every attribute
/// not on the list (`on…` handlers, `srcset`, `background`, `ping`, `formaction`, and `title`,
/// `summary` and `abbr`, which the pane never shows, among them; and the `alt` of a picture in the
/// message, which the pane draws), a link to anything but `http`, `https`, `mailto`, `tel` or
/// `cid`, a picture the pane didn't draw (too small to see, hidden, past its caps) or from
/// anywhere but the message itself or the web, and a `style` that loads or runs something. Text is escaped again, tags left open are closed at the end, and nesting deeper
/// than a limit keeps its text and loses its tags. Takes any string, never panics, reads what the
/// reading pane reads (at most [`MAX_INPUT`](crate::MAX_INPUT) bytes besides the pictures written
/// into the message) and is linear in it.
pub fn quotable(html: &str) -> String {
    quote(html, None, &[Env::default()], None, None, false).html
}

/// [`quotable`], read as the panes `envs` read it, as [`quotable_with_pictures`] reads them,
/// without the pictures written into the message (nothing of them is decoded).
pub fn quotable_in(html: &str, envs: &[Env]) -> String {
    quote(html, None, envs, None, None, false).html
}

/// Split a draft at the quote's opening tag, using its whole-document visibility rules.
/// Keep the prefix as written when reading it by itself would carry the same content.
/// Otherwise keep the visible prefix with the editor's links and table markers. The quote
/// always uses the received-mail rules. Returns `None` if the pass cannot reach the split
/// or if the rewritten prefix would be cut short when read back into the editor.
pub fn split_draft_quote(html: &str, split_at: usize, draft_link: DraftLink) -> Option<(String, String)> {
    let Quoted { before, html: quoted, .. } = quote(html, None, &[], Some(split_at), Some(draft_link), false);
    let visible_prefix = before?;
    let raw_prefix = html.get(..split_at)?;
    let stand_alone = quote(raw_prefix, None, &[Env::default()], None, Some(draft_link), false).html;
    if stand_alone == visible_prefix {
        return Some((raw_prefix.to_string(), quoted));
    }
    // Inlining stylesheet rules can make the full prefix exceed the next reader's input
    // cap even when the stored HTML fitted. Keep the draft closed in that case.
    (visible_prefix.len() <= crate::MAX_INPUT).then_some((visible_prefix, quoted))
}

/// [`quotable`], with the pictures written into the message (`data:`) carried as parts of their
/// own: each that the reading pane would show (a PNG, JPEG, GIF or WebP by its own bytes, never an SVG drawing, within
/// [`MAX_DATA_PICTURES`](crate::MAX_DATA_PICTURES), [`MAX_DATA_PICTURE_BYTES`](crate::MAX_DATA_PICTURE_BYTES)
/// and [`MAX_DATA_PICTURES_BYTES`](crate::MAX_DATA_PICTURES_BYTES), and not hidden) is given to
/// `written`, and its `<img>` refers to it by the Content-ID `written` answers (`cid:…`); the
/// others are left out. As in the reading pane, the pictures' text is not counted against
/// [`MAX_INPUT`](crate::MAX_INPUT): the rest of the message is read as far as it would be without
/// them. A picture given to `written` may still be left out of what is written (one before a
/// `<body>` that comes later, which counts against the caps all the same, as in the reading
/// pane): the caller keeps only those the result refers to.
///
/// The message is read as the panes it was read in read it, at their widths and in their themes
/// (`envs`, as for [`parse_in`](crate::parse_in)): what its `@media` hid in any of them is left
/// out. With none (no pane said how it read it), only what every look its `@media` gives it
/// shows is carried, and nothing of it when it has more looks than are told apart
/// ([`crate::MAX_MEDIA_ENVS`]).
pub fn quotable_with_pictures(html: &str, written: &mut WrittenPicture<'_>, envs: &[Env]) -> String {
    quote(html, Some(written), envs, None, None, false).html
}

/// Clean the owner's signature with the same bounds as quoted mail, keeping picture
/// descriptions for its plain-text stand-in. Only pictures the reader draws are carried.
/// Supplying `written` carries embedded pictures as parts; `None` cleans existing CID HTML.
pub fn signature_html(html: &str, written: Option<&mut WrittenPicture<'_>>) -> String {
    quote(html, written, &[Env::default()], None, None, true).html
}

/// The first picture that [`signature_html`] leaves out of the owner's signature because its
/// address names a file on this computer (`file:`, a drive or a network share's path, or an address
/// relative to where the HTML was): that address, as it is written. Not one that is hidden or too small
/// to see, which would not go out from the web either.
pub fn signature_file_picture(html: &str) -> Option<String> {
    quote(html, None, &[Env::default()], None, None, true).file_picture
}

/// What [`quote`] wrote.
#[derive(Default)]
struct Quoted {
    /// What comes before the place the caller asked to split at, when it was reached.
    before: Option<String>,
    html: String,
    /// See [`signature_file_picture`]; only looked for in a signature.
    file_picture: Option<String>,
}

fn quote(
    html: &str,
    written: Option<&mut WrittenPicture<'_>>,
    envs: &[Env],
    split_at: Option<usize>,
    draft_link: Option<DraftLink>,
    signature: bool,
) -> Quoted {
    let html = truncate(html, MAX_INPUT_WITH_PICTURES);
    // What the reading pane shows, token by token: nothing it leaves out is carried, and it is
    // read as far as the pane reads it.
    // (Decoded once, in one look, and only when the pictures written into it go somewhere.)
    let decode = written.is_some();
    let seen = match envs {
        [env] => blocks::seen(html, env, decode),
        // lean: a message whose looks can't all be told is not quoted at all.
        _ => match blocks::seen_everywhere(html, envs, decode) {
            Some(seen) => seen,
            None => return Quoted::default(),
        },
    };
    let env = envs.first().copied().unwrap_or_default();
    let env = &env;
    let last = seen.shown.len().checked_sub(1);
    let mut after = seen.after.iter().peekable();
    let mut drawn = seen.drawn.iter().peekable();
    let mut q = Quoter { written, draft_link, signature, draft_style_left: crate::MAX_INPUT, ..Quoter::default() };
    // The message's style sheets are read to see what the sender hid with them; they are not
    // carried.
    let mut sheet = Sheet::read_in(html, env);
    let mut opened = 0usize;
    let mut before = None;
    let mut tokens = Tokenizer::new(html);
    for (at, (end, mut token)) in std::iter::from_fn(|| tokens.next().map(|token| (tokens.pos(), token))).enumerate() {
        if let Token::Open(tag) = &mut token {
            if let Some(sheet) = &mut sheet {
                sheet.apply(opened, tag);
            }
            opened = opened.saturating_add(1);
        }
        let Some(&shown) = seen.shown.get(at) else { break };
        let cut = seen.cut.filter(|_| Some(at) == last);
        // A hidden opening tag is still a boundary, but a token cut short before the
        // boundary is not evidence that the reader reached it.
        if before.is_none() && cut.is_none() && split_at.is_some_and(|split_at| end > split_at) {
            before = Some(Quoter { out: std::mem::take(&mut q.out), open: q.open.clone(), ..Quoter::default() }.finish());
            q.draft_link = None;
        }
        if !shown {
            continue;
        }
        if let (Some(cut), Token::Text(text)) = (cut, &token) {
            q.token(Token::Text(truncate(text, cut)));
            break;
        }
        while drawn.next_if(|(i, _)| *i < at).is_some() {}
        q.drawn = drawn.next_if(|(i, _)| *i == at).map(|(_, drew)| drew.clone());
        q.token(token);
        q.drawn = None;
        while let Some((_, text)) = after.next_if(|(i, _)| *i == at) {
            q.token(Token::Text(text));
        }
    }
    let file_picture = q.file_picture.take();
    Quoted { before, html: q.finish(), file_picture }
}

#[derive(Default)]
struct Quoter<'a, 'w> {
    draft_link: Option<DraftLink>,
    /// It is the owner's signature: it keeps its picture descriptions for the plain-text part, and
    /// `file_picture` is looked for.
    signature: bool,
    /// The first picture left out because it is a file on this computer.
    file_picture: Option<String>,
    /// Limit the copied styles that one sheet can add to a draft prefix.
    draft_style_left: usize,
    /// Where the pictures written into the message go, when they are carried.
    written: Option<&'a mut WrittenPicture<'w>>,
    /// The `<img>` being written was drawn by the reading pane, with the picture written into the
    /// message it decoded: the only pictures carried ([`blocks::Seen::drawn`]).
    drawn: Option<blocks::Drew>,
    out: String,
    /// Kept elements open in what is written, outermost first.
    open: Vec<&'static str>,
    /// The element being left out with its content.
    skip: Option<Skip>,
    /// The `<body>` has been seen: what came before it is gone.
    body: bool,
    /// The next text is raw text (inside `xmp`): written as it is, not decoded first.
    raw: bool,
}

struct Skip {
    name: String,
    /// Elements of the same name opened inside it and not yet closed.
    nested: usize,
}

impl Quoter<'_, '_> {
    fn token(&mut self, token: Token<'_>) {
        if let Token::Open(tag) = &token
            && tag.name == "body"
        {
            // What is before the body is the head, or out of place: only the body is carried.
            if !self.body {
                // Where the pictures go and the signature's description policy stay.
                let written = self.written.take();
                *self = Quoter {
                    body: true,
                    written,
                    draft_link: self.draft_link,
                    signature: self.signature,
                    draft_style_left: self.draft_style_left,
                    ..Quoter::default()
                };
            }
            return;
        }
        if self.skipping(&token) {
            return;
        }
        let raw = std::mem::take(&mut self.raw);
        match token {
            Token::Text(text) if raw => self.out.push_str(&escape(text)),
            Token::Text(text) => self.out.push_str(&escape(&unescape(text))),
            Token::Open(tag) => self.open_tag(&tag),
            Token::Close(name) => self.close_tag(&name),
        }
    }

    /// Whether `token` is inside an element being left out (and so goes too).
    fn skipping(&mut self, token: &Token<'_>) -> bool {
        let Some(skip) = &mut self.skip else { return false };
        let ends_itself = ends_itself(&skip.name);
        match token {
            Token::Text(_) => true,
            Token::Open(tag) => {
                if matches!(skip.name.as_str(), "svg" | "math") && blocks::breaks_out_of_foreign(tag) {
                    // `<svg><p>`: an HTML element ends the SVG it is in (as in the reading pane).
                    self.skip = None;
                    return false;
                }
                if skip.nested == 0 && ends_itself && closed_by(&skip.name, &tag.name) {
                    // `<p hidden>a<p>b`: the second paragraph ends the first.
                    self.skip = None;
                    return false;
                }
                if tag.name == skip.name && !VOID.contains(&tag.name.as_str()) {
                    skip.nested = skip.nested.saturating_add(1);
                }
                true
            }
            Token::Close(name) => {
                if *name == skip.name {
                    match skip.nested.checked_sub(1) {
                        Some(n) => skip.nested = n,
                        None => self.skip = None,
                    }
                    return true;
                }
                if matches!(skip.name.as_str(), "svg" | "math") && matches!(name.as_str(), "p" | "br") {
                    // `<svg></p>`: those end tags end the SVG too (as in the reading pane).
                    self.skip = None;
                    return false;
                }
                if skip.nested == 0 && (ends_itself || matches!(skip.name.as_str(), "svg" | "math")) && self.open.iter().any(|o| o == name) {
                    // `<tr><td hidden>x</tr>`: the row's end ends the cell; `<div><svg></div>`:
                    // the end of what holds an SVG picture ends it (as in the reading pane).
                    self.skip = None;
                    return false;
                }
                true
            }
        }
    }

    fn open_tag(&mut self, tag: &Tag<'_>) {
        let name = tag.name.as_str();
        if name == "xmp" {
            self.raw = true;
            return;
        }
        // (An SVG or MathML element written `<svg/>` has nothing in it to leave out.)
        if DROPPED.contains(&name) && !(tag.self_closing && matches!(name, "svg" | "math")) {
            self.skip = Some(Skip { name: name.to_string(), nested: 0 });
            return;
        }
        let void = VOID.contains(&name);
        let kept = KEPT.iter().copied().find(|k| *k == name);
        if hidden(tag) {
            if !void {
                self.skip = Some(Skip { name: name.to_string(), nested: 0 });
            }
            return;
        }
        let Some(kept) = kept else { return };
        let picture = if kept == "img" {
            match self.picture(tag) {
                Some(src) => Some(src),
                None => {
                    if self.signature && self.file_picture.is_none() && !blocks::left_out(tag, &css_of(tag)) {
                        self.file_picture = tag.attr("src").filter(|src| names_a_file(src));
                    }
                    return;
                }
            }
        } else {
            None
        };
        self.close_implied(kept);
        if !void && self.open.len() >= MAX_DEPTH {
            return;
        }
        self.out.push('<');
        self.out.push_str(kept);
        let style = self.draft_style(tag);
        if let Some(style) = &style {
            self.out.push_str(" style=\"");
            self.out.push_str(style);
            self.out.push('"');
        }
        let mut seen: Vec<String> = Vec::new();
        for (attr, value) in tag.attributes() {
            let attr = attr.to_ascii_lowercase();
            // The first of a name counts, as in browsers.
            if seen.contains(&attr) {
                continue;
            }
            seen.push(attr.clone());
            let value = match (&picture, attr.as_str()) {
                (Some(src), "src") => src.clone(),
                (_, "style") if style.is_some() => continue,
                // A picture in the message is drawn; its description is not shown.
                (Some(src), "alt") if !self.signature && self.draft_link.is_none() && !web(src) => continue,
                (_, "href") if kept == "a" && self.draft_link.is_some() => {
                    let Some(link) = self.draft_link.and_then(|accept| accept(&value)) else { continue };
                    link
                }
                (_, "data-mailcraft-grid") if kept == "table" && self.draft_link.is_some() && value == "1" => value,
                _ if attribute_kept(kept, &attr, &value) => value,
                _ => continue,
            };
            self.out.push(' ');
            self.out.push_str(&attr);
            self.out.push_str("=\"");
            self.out.push_str(&escape(&value));
            self.out.push('"');
        }
        self.out.push('>');
        if !void {
            self.open.push(kept);
        }
    }

    /// The draft editor sees the prefix without its sheet. Carry safe declarations at their
    /// original priority so the visible text keeps the look it had in the whole document.
    fn draft_style(&mut self, tag: &Tag<'_>) -> Option<String> {
        self.draft_link?;
        let applied = tag.sheet.as_ref()?;
        let cascade = applied.cascade(tag.attr("style").as_deref());
        let mut declarations: Vec<_> = crate::style::declarations(&cascade).collect();
        let mut kept = Vec::new();
        let mut left = crate::style::MAX_STYLE;
        // With too many declarations, keep the end of the cascade as the sheet reader does.
        while let Some((property, value)) = declarations.pop() {
            if risky_style(property) || risky_style(value) {
                continue;
            }
            let len = property.len() + value.len() + 2;
            if len > left || kept.len() == crate::style::MAX_DECLARATIONS {
                break;
            }
            left -= len;
            kept.push(format!("{property}:{value}"));
        }
        kept.reverse();
        let style = escape(&kept.join(";"));
        if style.is_empty() || style.len() > self.draft_style_left {
            return None;
        }
        self.draft_style_left -= style.len();
        Some(style)
    }

    /// A picture's address as it is carried, when it is carried at all: only one the reading pane
    /// drew ([`Quoter::drawn`]), with an address it may have; for a picture written into the
    /// message, the Content-ID it goes out under (its bytes as the pane decoded them), when there
    /// is somewhere for it to go.
    fn picture(&mut self, tag: &Tag<'_>) -> Option<String> {
        let drawn = self.drawn.take()?;
        let Some(src) = tag.attr("src").filter(|src| data::is_data(src)) else { return picture_src(tag.attr("src")) };
        let written = self.written.as_mut()?;
        let bytes = drawn.picture.filter(|_| drawn.taken)?;
        let (kept, _) = data::picture(&src, false, &mut Budget::default());
        let mime = kept.strip_prefix("data:").unwrap_or_default();
        // The reading pane draws an SVG drawing (#565), a reply does not hand one over: it is an
        // active format, and the recipient's program is not ours. It counted against the caps as
        // in the reading pane, and is left out like any picture that is not carried.
        if mime == data::SVG {
            return None;
        }
        let cid = written(mime, &bytes)?;
        Some(format!("cid:{cid}"))
    }

    fn close_tag(&mut self, name: &str) {
        if VOID.contains(&name) {
            return;
        }
        // An end tag does not reach out of the table (or cell) it is in, as in browsers.
        let bounds: &[&str] = match name {
            "table" => &[],
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "caption" | "colgroup" => &["table"],
            _ => &["table", "td", "th", "caption"],
        };
        if let Some(at) = self.find_open(&[name], bounds) {
            self.close_to(at);
        }
    }

    /// Close what opening `name` closes by itself: the paragraph before a block, the item before
    /// an item, the cell before a cell or a row, and so on.
    fn close_implied(&mut self, name: &str) {
        let (targets, bounds): (&[&str], &[&str]) = match name {
            "li" => (&["li"], &["ul", "ol", "menu", "table", "td", "th", "caption"]),
            "dt" | "dd" => (&["dt", "dd"], &["dl", "table", "td", "th", "caption"]),
            "td" | "th" => (&["td", "th"], &["tr", "table"]),
            "tr" => (&["tr"], &["table"]),
            "thead" | "tbody" | "tfoot" => (&["thead", "tbody", "tfoot"], &["table"]),
            n if BLOCKS.contains(&n) => (&["p"], &["table", "td", "th", "caption"]),
            _ => return,
        };
        if let Some(at) = self.find_open(targets, bounds) {
            self.close_to(at);
        }
    }

    /// Where the innermost open element named in `targets` is, looking outwards no further than
    /// an element named in `bounds`.
    fn find_open(&self, targets: &[&str], bounds: &[&str]) -> Option<usize> {
        for (i, open) in self.open.iter().enumerate().rev() {
            if targets.contains(open) {
                return Some(i);
            }
            if bounds.contains(open) {
                return None;
            }
        }
        None
    }

    /// Close every open element from the innermost out to the one at `at`, that one included.
    fn close_to(&mut self, at: usize) {
        while self.open.len() > at {
            let Some(name) = self.open.pop() else { break };
            self.out.push_str("</");
            self.out.push_str(name);
            self.out.push('>');
        }
    }

    fn finish(mut self) -> String {
        self.close_to(0);
        self.out
    }
}

/// Whether the element ends where another of its kind (or its row, list…) starts, so that its end
/// tag is often left out.
fn ends_itself(name: &str) -> bool {
    matches!(name, "p" | "li" | "dt" | "dd" | "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "option" | "optgroup")
}

/// Whether opening `opening` ends an open `name` whose end tag is left out.
fn closed_by(name: &str, opening: &str) -> bool {
    match name {
        "p" => BLOCKS.contains(&opening),
        "li" => opening == "li",
        "dt" | "dd" => matches!(opening, "dt" | "dd"),
        "td" | "th" => matches!(opening, "td" | "th" | "tr" | "thead" | "tbody" | "tfoot"),
        "tr" => matches!(opening, "tr" | "thead" | "tbody" | "tfoot"),
        "thead" | "tbody" | "tfoot" => matches!(opening, "thead" | "tbody" | "tfoot"),
        "option" | "optgroup" => matches!(opening, "option" | "optgroup"),
        _ => false,
    }
}

/// Whether the sender hid the element: the way the reading pane reads it.
fn hidden(tag: &Tag<'_>) -> bool {
    tag.has("hidden") || css_of(tag).hidden
}

/// A picture's address as it is carried, when it may be: one in the message, or one on the web
/// (read the way the reading pane reads it: without line breaks, `https:` before a bare `//host`).
fn picture_src(raw: Option<String>) -> Option<String> {
    picture_url(raw).filter(|url| is_embedded(url) || web(url))
}

/// Whether a picture's address names a file on the computer the HTML was written on: `file:`, a
/// path on a drive (`C:\\logo.png`) or a network share (`\\\\server\\logo.png`), or an address with
/// neither a scheme nor a host (`logo.png`, `/images/logo.png`). Read without tabs and line
/// breaks, as [`picture_url`] reads it.
fn names_a_file(src: &str) -> bool {
    let url: String = src.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    let url = url.trim();
    let scheme = url.split_once(':').map(|(scheme, _)| scheme).filter(|scheme| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    match scheme {
        // (One letter is a drive.)
        Some(scheme) => scheme.len() == 1 || scheme.eq_ignore_ascii_case("file"),
        // (An address that names a host and leaves its scheme out is one on the web.)
        None => !url.is_empty() && picture_url(Some(url.to_string())).is_none(),
    }
}

fn web(url: &str) -> bool {
    ["http:", "https:"].iter().any(|s| url.get(..s.len()).is_some_and(|p| p.eq_ignore_ascii_case(s)))
}

fn attribute_kept(element: &str, attr: &str, value: &str) -> bool {
    match attr {
        "href" => element == "a" && is_safe_url(value),
        "style" => !risky_style(value),
        _ => ATTRIBUTES.contains(&attr),
    }
}

/// Whether a `style` attribute could fetch or run something, read the way a CSS reader would:
/// with its escapes (`\75 rl(`) decoded and its comments and white space gone.
fn risky_style(style: &str) -> bool {
    let mut plain = String::with_capacity(style.len());
    let mut chars = style.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let mut code: u32 = 0;
                let mut digits = 0;
                while digits < 6 {
                    let Some(d) = chars.peek().and_then(|h| h.to_digit(16)) else { break };
                    code = code.saturating_mul(16).saturating_add(d);
                    digits += 1;
                    chars.next();
                }
                if digits == 0 {
                    if let Some(next) = chars.next() {
                        plain.push(next.to_ascii_lowercase());
                    }
                } else {
                    plain.push(char::from_u32(code).unwrap_or('\u{fffd}').to_ascii_lowercase());
                    if chars.peek().is_some_and(|c| c.is_whitespace()) {
                        chars.next();
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut star = false;
                for c in chars.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            c if c.is_whitespace() || c.is_control() => {}
            c => plain.push(c.to_ascii_lowercase()),
        }
    }
    RISKY_STYLE.iter().any(|r| plain.contains(r))
}

#[cfg(test)]
mod shown_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod written_tests;
