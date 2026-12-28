// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Rich text (`mailcraft_model::rich`) to HTML and back.
//!
//! [`to_html`] writes the owner's text as the HTML part of a message: `<div>` paragraphs (an
//! indented one inside a 40-pixel left margin a level, a centred or right one with `text-align`
//! on it, inline, as Outlook writes it), `<ul>` and `<ol>` lists, `<b>`, `<i>`, `<u>`,
//! `<span style="…">` with a font size, a colour and a font from the model's list, `<a href>`,
//! and pictures as `<img src="cid:…">` when the text's holder says which ([`to_html_with`]), one
//! with a link inside its `<a href>` as text with one is, bounded tables, and horizontal lines (`<hr>`). Every character of
//! text and of an address is escaped, and a link is written only when its address is one the
//! model accepts (`rich::safe_link`: any scheme but `javascript`, `vbscript`, `data`, `file` and
//! `cid`). [`signature_html`] lays a signature out, its first picture beside or above the text
//! when it asks for that, in a two-cell table, as Outlook writes it.
//!
//! HTML is read by
//! `mailcraft_html` (which never runs or fetches anything) and what it gives is reduced to the
//! set (a link keeps only an address a reader follows, `http`, `https`, `mailto`, `tel` or `cid`; a
//! draft of this program's, [`from_html_with_pictures`], keeps any the model accepts).
//! [`from_html_for_compose`] and draft reopening preserve bounded text tables with cell alignment,
//! colours, and merged cells. [`from_html`] and tables outside those bounds give their cells'
//! paragraphs in reading order. A horizontal line stays one, whatever drew it (an `<hr>`, the border
//! of a block), but for one in a cell of a table that is kept. A paragraph's indent and its alignment (a list item's excepted)
//! are kept.

pub use mailcraft_html::COPIED_CELL_MARK;
use mailcraft_html::{Block, BlockKind, CopiedCells, Marker, Span};
use mailcraft_model::rich::{
    Align, CellAlignment, CellText, Font, LINE_BREAK, ListKind, MAX_LEVEL, MAX_PARAGRAPHS, MAX_PASTED_CELLS, MAX_PASTED_COLUMNS, MAX_PASTED_ROWS,
    MAX_PASTED_SPANS, MAX_SIZE, MIN_SIZE, OBJECT, Paragraph, PastedTable, RichText, Run, Style, TableCell, safe_color, safe_link,
};
use mailcraft_model::signature::{Layout, Picture, Signature};

/// Clean an owner's HTML signature, carrying its embedded raster pictures as inline parts.
/// Uses the same bounded reader as quoted mail; nothing is fetched. Only pictures still
/// referenced by the cleaned HTML are returned, with IDs supplied by the caller.
pub fn html_signature_parts(html: &str, content_id: &dyn Fn(usize) -> String) -> (String, Vec<mailcraft_model::Attachment>) {
    let mut pictures = Vec::new();
    let html = mailcraft_html::signature_html(
        html,
        Some(&mut |mime, picture| {
            let id = content_id(pictures.len().saturating_add(1));
            let mime = if picture.get(..4) == Some(b"RIFF") && picture.get(8..12) == Some(b"WEBP") {
                "image/webp"
            } else {
                mailcraft_model::signature::picture_mime(picture).unwrap_or(mime)
            };
            let extension = match mime {
                "image/jpeg" => "jpg",
                "image/gif" => "gif",
                "image/webp" => "webp",
                _ => "png",
            };
            pictures.push(mailcraft_model::Attachment {
                content_id: id.clone(),
                inline: true,
                data: picture.0.clone(),
                ..mailcraft_model::Attachment::new(format!("signature-{}.{extension}", pictures.len().saturating_add(1)), mime, Vec::new())
            });
            Some(id)
        }),
    );
    pictures.retain(|p| html.contains(&format!("src=\"cid:{}\"", mailcraft_html::escape(&p.content_id))));
    (html, pictures)
}

/// How a picture of the text is written: its `cid:` address (without the scheme), the width it
/// is shown at and its description.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Img {
    pub content_id: String,
    pub width: Option<u16>,
    pub alt: String,
}

impl Img {
    /// A signature's picture, sent as the inline part `content_id`.
    pub fn of(picture: &Picture, content_id: impl Into<String>) -> Img {
        Img { content_id: content_id.into(), width: picture.width, alt: picture.alt.clone() }
    }
}

/// The text as an HTML fragment (what goes inside `<body>`). A list item a level deeper than the
/// one before it is in a list of its own inside that item (`<ul><li>a<ul><li>b</li></ul></li></ul>`),
/// as Outlook, Word and the web's editors write nested lists; so an item is never aligned, or the
/// items inside it would be too.
pub fn to_html(text: &RichText) -> String {
    to_html_with(text, &|_| None)
}

/// [`to_html`], with each picture written as `pictures` says (left out when it says nothing).
pub fn to_html_with(text: &RichText, pictures: &dyn Fn(u32) -> Option<Img>) -> String {
    let mut out = String::new();
    // The lists open, outermost first: each with its kind and whether an item of it is open.
    let mut open: Vec<(ListKind, bool)> = Vec::new();
    let paragraphs = text.paragraphs();
    for (i, p) in paragraphs.iter().enumerate() {
        if p.list == ListKind::None {
            close_to(&mut out, &mut open, 0);
            // Increased indent (#1658): a left margin a level, each in a block of its own, as a
            // reader takes no more than 64 pixels from one. A blank line is a blank line however
            // far in it is, and reads back as one at the margin; it is written as it always was,
            // left, so that blank lines at the edges are known again ([`edge_blank_lines`]).
            let levels = if p.is_empty() { 0 } else { usize::from(p.level.min(MAX_LEVEL)) };
            out.push_str(&INDENT_OPEN.repeat(levels));
            out.push_str(div(if p.is_empty() { Align::Left } else { p.align }));
            paragraph(&mut out, p, pictures);
            out.push_str("</div>");
            out.push_str(&"</div>".repeat(levels));
            out.push_str("\r\n");
            continue;
        }
        let depth = usize::from(p.level.min(MAX_LEVEL)) + 1;
        close_to(&mut out, &mut open, depth);
        // A list of the other kind at this level ends the one that is open there.
        if open.len() == depth && open.last().is_some_and(|(kind, _)| *kind != p.list) {
            close_to(&mut out, &mut open, depth - 1);
        }
        // The item before at this level ends here.
        if open.len() == depth
            && let Some((_, item)) = open.last_mut()
            && *item
        {
            out.push_str("</li>");
            *item = false;
        }
        while open.len() < depth {
            out.push_str(if p.list == ListKind::Numbered {
                "<ol style=\"margin-top:0;margin-bottom:0\">"
            } else {
                "<ul style=\"margin-top:0;margin-bottom:0\">"
            });
            open.push((p.list, false));
        }
        out.push_str("<li>");
        if let Some((_, item)) = open.last_mut() {
            *item = true;
        }
        paragraph(&mut out, p, pictures);
        // The item stays open for a deeper list that follows it.
        let deeper = paragraphs.get(i + 1).is_some_and(|next| next.list != ListKind::None && next.level > p.level);
        if !deeper {
            out.push_str("</li>");
            if let Some((_, item)) = open.last_mut() {
                *item = false;
            }
        }
        out.push_str("\r\n");
    }
    close_to(&mut out, &mut open, 0);
    out
}

/// The `<div>` a paragraph aligned `align` opens with (`text-align` inline, nothing for left).
fn div(align: Align) -> &'static str {
    match align {
        Align::Left => "<div>",
        Align::Center => "<div style=\"text-align:center\">",
        Align::Right => "<div style=\"text-align:right\">",
    }
}

/// How far each level of Increase Indent moves an ordinary paragraph in, in CSS pixels: what Outlook
/// on the web and Gmail write, and a browser's own step for a quote or a list.
const INDENT_PX: u32 = 40;

/// What opens one level of Increase Indent ([`INDENT_PX`]).
const INDENT_OPEN: &str = "<div style=\"margin-left:40px\">";

/// The indent level of an ordinary paragraph that stands `inset` CSS pixels in from the left: whole
/// steps of [`INDENT_PX`], a step counted from 32 pixels on, so a little padding round the text
/// isn't an indent and Outlook's half inch (48 pixels) a step is one. The reading stops at 255
/// pixels, which is anything from there on: the deepest level, which is written further in.
fn level_of_inset(inset: u8) -> u8 {
    if inset == u8::MAX {
        return MAX_LEVEL;
    }
    let steps = (u32::from(inset) + INDENT_PX / 5) / INDENT_PX;
    u8::try_from(steps).unwrap_or(MAX_LEVEL).min(MAX_LEVEL)
}

/// Close lists (and their open items) until `depth` are left open.
fn close_to(out: &mut String, open: &mut Vec<(ListKind, bool)>, depth: usize) {
    while open.len() > depth {
        let Some((kind, item)) = open.pop() else { break };
        if item {
            out.push_str("</li>");
        }
        out.push_str(if kind == ListKind::Numbered { "</ol>" } else { "</ul>" });
    }
}

/// A paragraph's runs, or a line break for an empty one.
fn paragraph(out: &mut String, p: &Paragraph, pictures: &dyn Fn(u32) -> Option<Img>) {
    if p.is_empty() {
        out.push_str("<br>");
    } else {
        runs(out, p, pictures);
    }
}

/// Write the table using fixed markup and the same escaped text runs as the rest of the body.
fn write_table(out: &mut String, table: &PastedTable) {
    // The fixed grid makes cell boundaries visible in the editor and in the mail it sends.
    out.push_str("<table data-mailcraft-grid=\"1\" border=\"1\" cellpadding=\"4\" cellspacing=\"0\" style=\"border-collapse:collapse\">");
    for row in table.rows() {
        out.push_str("<tr>");
        for cell in row {
            let tag = if cell.header { "th" } else { "td" };
            let align = match cell.alignment {
                CellAlignment::Left => "left",
                CellAlignment::Center => "center",
                CellAlignment::Right => "right",
            };
            out.push_str(&format!("<{tag} colspan=\"{}\" rowspan=\"{}\" align=\"{align}\"", cell.colspan, cell.rowspan));
            let color = cell.background.as_deref().and_then(safe_color);
            if cell.header || color.is_some() {
                out.push_str(" style=\"");
                if cell.header {
                    out.push_str("font-weight:normal;");
                }
                if let Some(color) = color {
                    out.push_str(&format!("background-color:{color}"));
                }
                out.push('"');
            }
            out.push('>');
            for (i, line) in cell.lines.iter().enumerate() {
                if i > 0 {
                    out.push_str("<br>");
                }
                let text = Paragraph::new(line.iter().map(|run| Run::new(&run.text, run.style.clone())).collect(), ListKind::None);
                runs(out, &text, &|_| None);
            }
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
}

/// A picture as `<img>`: its `cid:` address, width and description, all escaped.
fn img(out: &mut String, img: &Img) {
    let cid: String = img.content_id.chars().filter(|c| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '"')).collect();
    out.push_str("<img src=\"cid:");
    out.push_str(&mailcraft_html::escape(&cid));
    out.push('"');
    if let Some(w) = img.width {
        out.push_str(&format!(" width=\"{}\"", w.clamp(1, mailcraft_model::pictures::MAX_SHOWN_WIDTH)));
    }
    out.push_str(" alt=\"");
    out.push_str(&mailcraft_html::escape(&img.alt.chars().filter(|c| !c.is_control()).collect::<String>()));
    out.push_str("\" style=\"border:0\">");
}

/// A picture as [`img`] writes it, inside `<a href>` when it has a link (one [`Style::clean`]
/// kept), its address escaped as a text link's is.
fn linked_img(out: &mut String, found: &Img, link: Option<&str>) {
    let Some(url) = link else {
        img(out, found);
        return;
    };
    out.push_str("<a href=\"");
    out.push_str(&mailcraft_html::escape(url));
    out.push_str("\">");
    img(out, found);
    out.push_str("</a>");
}

/// A signature as HTML, its pictures written as `content_id` names them. Laid out with its first
/// picture on the left of the text or above it when it asks for that: a two-cell table, or the
/// picture in a paragraph of its own, aligned as the one it stood in. That picture keeps its link.
pub fn signature_html(sig: &Signature, content_id: &dyn Fn(&Picture) -> String) -> String {
    let pictures = |id: u32| sig.picture(id).map(|p| Img::of(p, content_id(p)));
    let first = sig.body().pictures().first().copied().filter(|_| sig.layout != Layout::Inline);
    let Some((first, lead)) = first.and_then(|id| pictures(id).map(|i| (id, i))) else {
        return to_html_with(sig.body(), &pictures);
    };
    // The text without that picture where it first stands (the paragraph it stood in kept as it
    // was), how that paragraph is aligned, and the picture's link.
    let mut found = None;
    let rest = RichText::from_paragraphs(
        sig.body()
            .paragraphs()
            .iter()
            .map(|p| {
                let mut runs = p.runs.clone();
                if found.is_none()
                    && let Some(i) = runs.iter().position(|r| r.picture == Some(first))
                {
                    found = Some((p.align, runs.remove(i).style.clean().link));
                }
                p.with_runs(runs)
            })
            .collect(),
    );
    let (align, link) = found.unwrap_or_default();
    let text = to_html_with(&rest, &pictures);
    let mut out = String::new();
    if sig.layout == Layout::PictureLeft {
        out.push_str("<table cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td style=\"vertical-align:top;padding-right:12px\">");
        linked_img(&mut out, &lead, link.as_deref());
        out.push_str("</td><td style=\"vertical-align:top\">\r\n");
        out.push_str(&text);
        out.push_str("</td></tr></table>\r\n");
    } else {
        out.push_str(div(align));
        linked_img(&mut out, &lead, link.as_deref());
        out.push_str("</div>\r\n");
        out.push_str(&text);
    }
    out
}

/// A whole HTML document holding `fragment` (HTML this module wrote), and under it `below` as it
/// is.
pub fn document(fragment: &str, below: Option<&str>) -> String {
    let mut out = String::from("<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"></head><body>\r\n");
    out.push_str(fragment);
    if let Some(below) = below {
        out.push_str(below);
        out.push_str("\r\n");
    }
    out.push_str("</body></html>\r\n");
    out
}

/// The runs of a paragraph. White space is kept as typed: a space at the start or the end of the
/// paragraph, or after another, is a no-break space, and a tab is four.
fn runs(out: &mut String, p: &Paragraph, pictures: &dyn Fn(u32) -> Option<Img>) {
    let total: usize = p.runs.iter().map(|r| r.text.chars().count()).sum();
    let mut index = 0usize;
    let mut after_space = true;
    for run in &p.runs {
        let style = run.style.clone().clean();
        if let Some(table) = &run.table {
            write_table(out, table);
            index += 1;
            after_space = true;
            continue;
        }
        if run.rule {
            out.push_str("<hr>");
            index += 1;
            after_space = true;
            continue;
        }
        if let Some(id) = run.picture {
            index += 1;
            after_space = false;
            if let Some(found) = pictures(id) {
                linked_img(out, &found, style.link.as_deref());
            }
            continue;
        }
        let mut close: Vec<&str> = Vec::new();
        if let Some(url) = &style.link {
            out.push_str("<a href=\"");
            out.push_str(&mailcraft_html::escape(url));
            out.push_str("\">");
            close.push("</a>");
        }
        for (on, open, end) in [(style.bold, "<b>", "</b>"), (style.italic, "<i>", "</i>"), (style.underline, "<u>", "</u>")] {
            if on {
                out.push_str(open);
                close.push(end);
            }
        }
        if let Some(size) = style.size {
            out.push_str(&format!("<span style=\"font-size:{}pt\">", size.clamp(MIN_SIZE, MAX_SIZE)));
            close.push("</span>");
        }
        if let Some(color) = style.color.as_deref().and_then(safe_color) {
            out.push_str(&format!("<span style=\"color:{color}\">"));
            close.push("</span>");
        }
        if let Some(font) = &style.font {
            out.push_str(&format!("<span style=\"font-family:{}\">", mailcraft_html::escape(&font.css())));
            close.push("</span>");
        }
        if let Some(highlight) = style.highlight.as_deref().and_then(safe_color) {
            out.push_str(&format!("<span style=\"background-color:{highlight}\">"));
            close.push("</span>");
        }
        for c in run.text.chars() {
            index += 1;
            match c {
                ' ' if after_space || index == total => out.push_str("&nbsp;"),
                ' ' => out.push(' '),
                '\t' => out.push_str("&nbsp;&nbsp;&nbsp;&nbsp;"),
                // A manual line break stays inside the paragraph (`<br>`), never a mark.
                LINE_BREAK => out.push_str("<br>"),
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                '\'' => out.push_str("&#39;"),
                c if c.is_control() => {}
                c => out.push(c),
            }
            after_space = c == ' ' || c == '\t' || c == LINE_BREAK;
        }
        for end in close.iter().rev() {
            out.push_str(end);
        }
    }
}

/// Any HTML (a message, or what was pasted) reduced to rich text.
///
/// Blank lines at the very start and end of the text are kept when they are written the way
/// [`to_html`] writes them (`<div><br></div>`): a reader shows nothing there, but the owner put
/// them there.
pub fn from_html(html: &str) -> RichText {
    read(html, Claimed::new(), Tables::Text, false, false)
}

/// Paste into a message body, keeping the cells of a table as an editor object. One cell copied
/// alone (in a spreadsheet, as a rule: [`mailcraft_html::copied_cells`]) is no table but what it
/// holds, to go into the line it is pasted in (#3249).
pub fn from_html_for_compose(html: &str) -> RichText {
    read_pasted(html, Claimed::new())
}

/// An `<img src="cid:…">` of an HTML draft this program wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImgRef {
    /// The Content-ID, without `cid:`.
    pub cid: String,
    /// The `width` it was written with.
    pub width: Option<u16>,
    /// The `alt` it was written with.
    pub alt: String,
}

/// [`from_html`] for a draft of this program's: each `<img src="cid:…">` that `claim` takes (it
/// answers the id the picture has in the text) stands in the text where it was, as a picture
/// run. Any other picture is left out, as in [`from_html`].
///
/// The HTML is the owner's own, so a link keeps any address [`safe_link`] accepts (a link to
/// `ms-settings:` they wrote comes back); [`from_html`] holds to what a reader follows. A `<br>`
/// inside a block stays a manual line break in that paragraph (a list item stays one item);
/// a block that is only `<br>` stays an empty paragraph. [`from_html`] still starts a paragraph
/// at each `<br>`. Never for received mail.
pub fn from_html_with_pictures(html: &str, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> RichText {
    let (marked, claimed) = mark_pictures(html, claim);
    read(&marked, claimed, Tables::Grid, true, true)
}

/// [`from_html_with_pictures`] for the original a reply or forward carries (#1006), received
/// mail made fit to quote: its pictures that `claim` takes stand in the text, and a link keeps
/// only an address a reader follows, as in [`from_html`].
///
/// `None` when the original would not be taken whole, so a caller can refuse instead of sending
/// the shorter text. Longer than [`mailcraft_html::MAX_INPUT`] is not whole: the read stops there
/// (`data:` picture text is not credited against it; a quote does not carry it). So is a read
/// that reaches [`mailcraft_html::MAX_BLOCKS`], rich text cut at [`mailcraft_model::rich::MAX_CHARS`]
/// or [`mailcraft_model::rich::MAX_PARAGRAPHS`], or a link left off because the copy allowance ran
/// out. A table past its row, column or cell cap keeps the further text in the last cell, so that
/// stays whole.
pub fn from_quote_with_pictures(html: &str, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> Option<RichText> {
    // Past what the read looks at, the tail is dropped before any block is built.
    if html.len() > mailcraft_html::MAX_INPUT {
        return None;
    }
    let (marked, claimed) = mark_pictures(html, claim);
    // A mark can be longer than the tag it replaces, and the read then cuts the tail.
    if marked.len() > mailcraft_html::MAX_INPUT {
        return None;
    }
    // Received mail: a `<br>` starts a paragraph, as in [`from_html`], so the paragraph cap covers it.
    let (rich, whole) = read_in(&marked, claimed, Tables::Grid, false, false, true);
    whole.then_some(rich)
}

/// `html` with each picture `claim` takes written as `OBJECT id OBJECT` in its place, and no
/// other literal `OBJECT`; and the ids written, with how many times each was. The HTML can still
/// write an `OBJECT` as a character reference (`&#65532;`), which reading decodes: only a mark
/// whose id is one of these, each taken as often as it was written, becomes a picture
/// ([`Reader::paragraph`]). No more pictures are taken than a text can hold
/// ([`mailcraft_model::rich::MAX_CHARS`], one each); a picture past them is left out, as one
/// `claim` does not take.
fn mark_pictures(html: &str, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> (String, Claimed) {
    // No more than the reading after this looks at.
    let html = cut(html, mailcraft_html::MAX_INPUT_WITH_PICTURES).replace(OBJECT, "");
    let lower = html.to_ascii_lowercase();
    let (mut out, mut at) = (String::with_capacity(html.len()), 0usize);
    let mut claimed = Claimed::new();
    let mut taken = 0usize;
    while let Some(start) = lower.get(at..).and_then(|rest| rest.find("<img")).map(|rel| at + rel) {
        let after = start + 4;
        let boundary = html.as_bytes().get(after).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'));
        let end = if boundary { tag_end(&html, after, MAX_TAG) } else { Err(after) };
        let end = match end {
            Ok(end) => end,
            Err(looked) => {
                // Not a tag of its own (`<imgx>`) or not closed in time: kept as it is, with what
                // was looked through for its end, which isn't looked through again.
                let mut skip = looked.max(after);
                while !html.is_char_boundary(skip) {
                    skip = skip.saturating_sub(1);
                }
                out.push_str(html.get(at..skip).unwrap_or(""));
                at = skip;
                continue;
            }
        };
        out.push_str(html.get(at..start).unwrap_or(""));
        let tag = html.get(after..end).unwrap_or("");
        match img_ref(tag).filter(|_| taken < mailcraft_model::rich::MAX_CHARS).and_then(|img| claim(&img)) {
            Some(id) => {
                out.push_str(&format!("{OBJECT}{id}{OBJECT}"));
                give(&mut claimed, id);
                taken += 1;
            }
            None => out.push_str(html.get(start..end).unwrap_or("")),
        }
        at = end;
    }
    out.push_str(html.get(at..).unwrap_or(""));
    (out, claimed)
}

/// Longest `<img>` tag looked through for its end, in bytes; a longer one is kept as it is.
const MAX_TAG: usize = 64 * 1024;

/// Longest `<img>` tag looked through when it may hold a `data:` picture: the biggest picture kept,
/// written in base64 (a third larger), and the tag's other attributes. A picture over about 48 KB
/// would otherwise run past [`MAX_TAG`] and be lost on paste.
const MAX_DATA_TAG: usize = mailcraft_model::pictures::MAX_PICTURE_BYTES / 3 * 4 + MAX_TAG;

/// Where the tag whose attributes start at `from` ends (just past its `>`), quotes respected;
/// else how far it was looked through (`max` at most).
fn tag_end(html: &str, from: usize, max: usize) -> Result<usize, usize> {
    let bytes = html.as_bytes();
    let limit = from.saturating_add(max).min(bytes.len());
    let Some(window) = bytes.get(from..limit) else { return Err(bytes.len()) };
    let mut quote = None;
    for (i, b) in window.iter().enumerate() {
        match (quote, *b) {
            (Some(q), b) if b == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(*b),
            (None, b'>') => return Ok(from + i + 1),
            _ => {}
        }
    }
    Err(limit)
}

/// The `src`, `width` and `alt` of an `<img>` whose attributes are `attrs`, when `src` is a `cid:`.
fn img_ref(attrs: &str) -> Option<ImgRef> {
    let (src, mut img) = img_parts(attrs)?;
    let cid = src.get(..4).filter(|p| p.eq_ignore_ascii_case("cid:")).and_then(|_| src.get(4..))?;
    img.cid = cid.to_string();
    Some(img)
}

/// The `src` of an `<img>` whose attributes are `attrs`, trimmed, with the `width` and `alt` it was
/// written with (the `cid` left empty).
fn img_parts(attrs: &str) -> Option<(String, ImgRef)> {
    let chars: Vec<char> = attrs.trim_end_matches('>').chars().collect();
    let (mut i, mut img, mut src) = (0usize, ImgRef::default(), None);
    while i < chars.len() {
        while chars.get(i).is_some_and(|c| c.is_whitespace() || *c == '/') {
            i += 1;
        }
        let name_start = i;
        while chars.get(i).is_some_and(|c| !c.is_whitespace() && !matches!(c, '=' | '/')) {
            i += 1;
        }
        let name: String = chars.get(name_start..i).unwrap_or(&[]).iter().collect::<String>().to_ascii_lowercase();
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        let mut value = String::new();
        if chars.get(i) == Some(&'=') {
            i += 1;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            match chars.get(i) {
                Some(q @ ('"' | '\'')) => {
                    i += 1;
                    while let Some(c) = chars.get(i).filter(|c| *c != q) {
                        value.push(*c);
                        i += 1;
                    }
                    i += 1;
                }
                _ => {
                    while let Some(c) = chars.get(i).filter(|c| !c.is_whitespace()) {
                        value.push(*c);
                        i += 1;
                    }
                }
            }
        }
        match name.as_str() {
            "src" if src.is_none() => src = Some(mailcraft_html::unescape(&value)),
            "width" => img.width = value.trim().parse().ok(),
            "alt" => img.alt = mailcraft_html::unescape(&value),
            _ => {}
        }
    }
    let src = src?;
    Some((src.trim().to_string(), img))
}

/// A picture written into pasted HTML as a `data:` address, taken out by [`data_pictures_as_cid`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataImg {
    /// The `cid:` address it was given in the HTML (without the scheme).
    pub cid: String,
    /// The `data:` address itself, as written.
    pub src: String,
    pub width: Option<u16>,
    pub alt: String,
}

/// Most pictures written into pasted HTML that are taken out.
pub const MAX_DATA_IMGS: usize = 16;

/// `html` with each `<img src="data:…">` (up to [`MAX_DATA_IMGS`]) given a `cid:` address of its own
/// (`pasted-0`, `pasted-1`…) and listed, so that [`from_html_with_pasted_pictures`] can stand them
/// in the text where they were once the caller has decoded and kept them. What `html` holds that
/// is not such a picture is as it was. Nothing is decoded here.
pub fn data_pictures_as_cid(html: &str) -> (String, Vec<DataImg>) {
    let lower = html.to_ascii_lowercase();
    let (mut out, mut at, mut found) = (String::with_capacity(html.len()), 0usize, Vec::new());
    while found.len() < MAX_DATA_IMGS
        && let Some(start) = lower.get(at..).and_then(|rest| rest.find("<img")).map(|rel| at + rel)
    {
        let after = start + 4;
        let boundary = html.as_bytes().get(after).is_some_and(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'));
        let end = if boundary { tag_end(html, after, MAX_DATA_TAG) } else { Err(after) };
        let Ok(end) = end else {
            // Not a tag of its own, or not closed in time: kept as it is, and not looked at again.
            let mut skip = end.err().unwrap_or(after).max(after);
            while !html.is_char_boundary(skip) {
                skip = skip.saturating_sub(1);
            }
            out.push_str(html.get(at..skip).unwrap_or(""));
            at = skip;
            continue;
        };
        out.push_str(html.get(at..start).unwrap_or(""));
        let tag = html.get(after..end).unwrap_or("");
        let parts = img_parts(tag);
        // A paste can never resolve a `cid:` of its own: one the HTML wrote could stand in for a
        // picture it did not hold, or collide with the address given below. It is dropped.
        if parts.as_ref().is_some_and(|(src, _)| src.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("cid:"))) {
            at = end;
            continue;
        }
        match parts.filter(|(src, _)| src.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"))) {
            Some((src, img)) => {
                let cid = format!("pasted-{}", found.len());
                out.push_str(&format!("<img src=\"cid:{cid}\""));
                if let Some(width) = img.width {
                    out.push_str(&format!(" width=\"{width}\""));
                }
                out.push_str(" alt=\"");
                // The description as kept is short: a longer one is cut here, or it would stop the tag
                // being read for its picture.
                let alt: String = img.alt.chars().take(mailcraft_model::signature::MAX_ALT).collect();
                out.push_str(&alt.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"));
                out.push_str("\">");
                found.push(DataImg { cid, src, width: img.width, alt: img.alt });
            }
            None => out.push_str(html.get(start..end).unwrap_or("")),
        }
        at = end;
    }
    out.push_str(html.get(at..).unwrap_or(""));
    (out, found)
}

/// Pasted HTML reduced to rich text, each `<img src="cid:…">` that `claim` takes standing in the text
/// where it was, as a picture run ([`data_pictures_as_cid`] gives the pictures written into it
/// that address). Links hold to what a reader follows, as in [`from_html`], and `tables` says
/// whether the cells of a table stay an editor object, as in [`from_html_for_compose`].
pub fn from_html_with_pasted_pictures(html: &str, tables: bool, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> RichText {
    let (marked, claimed) = mark_pictures(html, claim);
    if tables { read_pasted(&marked, claimed) } else { read(&marked, claimed, Tables::Text, false, false) }
}

/// What a read makes of a table.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tables {
    /// Its cells' paragraphs.
    Text,
    /// An editor object.
    Grid,
    /// An editor object, but for a table of one cell with nothing beside it: what the cell holds.
    CopiedCells,
}

/// Pasted HTML as [`read`] has it for a message body. Rows or cells with no table around them get
/// one to be read in, or they would be loose lines of text.
fn read_pasted(html: &str, claimed: Claimed) -> RichText {
    match mailcraft_html::copied_cells(html) {
        Some(CopiedCells::Loose) => read(&format!("<table>{html}</table>"), claimed, Tables::CopiedCells, false, false),
        Some(CopiedCells::Spreadsheet) => read(html, claimed, Tables::CopiedCells, false, false),
        None => read(html, claimed, Tables::Grid, false, false),
    }
}

/// What the only cell of `blocks` holds, when they are one table of one cell and nothing else. The
/// cell's own look is left with it: its fill, and where its text sits in it, which would otherwise
/// become the alignment of the paragraph it is pasted into.
fn only_cell(blocks: &mut [Block]) -> Option<Vec<Block>> {
    let [Block { kind: BlockKind::Table(table), .. }] = blocks else { return None };
    if !table.compose_grid {
        return None;
    }
    let mut cells = table.rows.iter_mut().flat_map(|row| &mut row.cells);
    let cell = cells.next()?;
    if cells.next().is_some() {
        return None;
    }
    let mut held = std::mem::take(&mut cell.blocks);
    for block in &mut held {
        block.align = mailcraft_html::Align::Left;
    }
    Some(held)
}

/// `html` as rich text: the pictures `claimed` ([`mark_pictures`]) as picture runs, the cells of a
/// table as `tables` says, and a link keeping any address the model accepts when
/// `own_links` (the owner's own HTML), else only what a reader follows. A `<br>` inside a block
/// stays a manual line break when `keep_breaks` (a draft of this program's); otherwise it starts
/// a paragraph.
fn read(html: &str, claimed: Claimed, tables: Tables, own_links: bool, keep_breaks: bool) -> RichText {
    read_in(html, claimed, tables, own_links, keep_breaks, false).0
}

/// [`read`], and whether `html` was taken whole when `report`: no block cap, no rich-text cap,
/// no link dropped for the copy allowance, and, when `keep_breaks`, no line left out because the
/// paragraph or the document already holds [`MAX_PARAGRAPHS`] lines. The text is the same either way.
fn read_in(html: &str, claimed: Claimed, tables: Tables, own_links: bool, keep_breaks: bool, report: bool) -> (RichText, bool) {
    // The look and the text only: pictures written into the HTML are not decoded for this.
    let mut blocks = match tables {
        Tables::Text => mailcraft_html::parse_text(html),
        Tables::Grid | Tables::CopiedCells => mailcraft_html::parse_text_with_tables(html, own_links.then_some(safe_link)),
    };
    if tables == Tables::CopiedCells
        && let Some(held) = only_cell(&mut blocks)
    {
        blocks = held;
    }
    // At the block cap the read has stopped and what follows is not in `blocks`. Exactly the cap
    // with nothing after it is the same count, and is treated as not whole.
    let capped = report && blocks_hit_cap(&blocks);
    let read = html.len().min(mailcraft_html::MAX_INPUT_WITH_PICTURES);
    let copies = read.saturating_mul(COPY_ALLOWANCE).saturating_add(COPY_FLOOR);
    let mut reader = Reader {
        out: Vec::new(),
        claimed,
        copies,
        tables: tables != Tables::Text,
        short: false,
        keep_breaks,
        lines: 0,
        in_cell: false,
        after_h: false,
    };
    reader.blocks(&blocks);
    let short = reader.short;
    let (lead, trail) = edge_blank_lines(html);
    let found = !reader.out.is_empty();
    let mut out: Vec<Paragraph> = std::iter::repeat_with(Paragraph::default).take(lead).collect();
    out.append(&mut reader.out);
    if found {
        out.extend(std::iter::repeat_with(Paragraph::default).take(trail));
    }
    // [`RichText::from_paragraphs`] drops text past its own caps. Counted before it runs, and high,
    // so a miss is a refusal near the cap rather than a shorter original.
    let over = report && !paragraphs_fit(&out);
    let rich = RichText::from_paragraphs(out);
    let whole = !capped && !short && !over;
    (rich, whole)
}

/// Whether [`RichText::from_paragraphs`] would keep `paragraphs`. The cost is high: every
/// character counts, and each `\n` or `\r` counts again as a paragraph it may start, so a text
/// near the cap can be refused when it would have fitted. A table costs its stored size plus one
/// (it is dropped unless that size is under the budget), a picture costs one, a horizontal
/// line its one character, and each paragraph costs one.
fn paragraphs_fit(paragraphs: &[Paragraph]) -> bool {
    if paragraphs.len() >= mailcraft_model::rich::MAX_PARAGRAPHS {
        return false;
    }
    let mut cost = 0usize;
    let mut made = paragraphs.len();
    for paragraph in paragraphs {
        cost = cost.saturating_add(1);
        for run in &paragraph.runs {
            let add = if let Some(table) = &run.table {
                table.size().saturating_add(1)
            } else if run.picture.is_some() {
                1
            } else {
                let breaks = run.text.chars().filter(|c| matches!(c, '\n' | '\r')).count();
                made = made.saturating_add(breaks);
                run.text.chars().count().saturating_add(breaks)
            };
            cost = cost.saturating_add(add);
        }
    }
    made < mailcraft_model::rich::MAX_PARAGRAPHS && cost < mailcraft_model::rich::MAX_CHARS
}

/// Whether `blocks` holds [`mailcraft_html::MAX_BLOCKS`] or more. Tables count, and the blocks
/// in their cells. Nesting past the table cap counts as hit, so the walk stays bounded.
fn blocks_hit_cap(blocks: &[Block]) -> bool {
    fn walk(blocks: &[Block], n: &mut usize, depth: usize) -> bool {
        if depth > mailcraft_html::MAX_TABLE_DEPTH.saturating_add(2) {
            return true;
        }
        for block in blocks {
            *n = n.saturating_add(1);
            if *n >= mailcraft_html::MAX_BLOCKS {
                return true;
            }
            if let BlockKind::Table(table) = &block.kind {
                for row in &table.rows {
                    for cell in &row.cells {
                        if walk(&cell.blocks, n, depth.saturating_add(1)) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
    walk(blocks, &mut 0, 0)
}

/// The empty paragraphs [`to_html`] wrote before the first paragraph with text and after the last.
fn edge_blank_lines(html: &str) -> (usize, usize) {
    const BLANK: &str = "<div><br></div>";
    let start = html.find("<body>").map_or(0, |at| at + "<body>".len());
    let end = html.rfind("</body>").unwrap_or(html.len());
    let Some(inner) = html.get(start..end.max(start)) else { return (0, 0) };
    let mut lead = 0;
    let mut rest = inner.trim_start();
    while let Some(r) = rest.strip_prefix(BLANK) {
        lead += 1;
        rest = r.trim_start();
    }
    let mut trail = 0;
    let mut rest = inner.trim_end();
    while let Some(r) = rest.strip_suffix(BLANK) {
        trail += 1;
        rest = r.trim_end();
    }
    (lead, trail)
}

/// What the runs of one document may repeat of the link addresses they carry, all told: this
/// many times the HTML read, and [`COPY_FLOOR`] besides. Every line of a span is a run of its own
/// with the span's link (as is each picture in it); past this, a run keeps its text and style but not the link, so what is
/// made stays a small multiple of what was read.
const COPY_ALLOWANCE: usize = 4;

/// What the runs of a short document may repeat besides ([`COPY_ALLOWANCE`]).
const COPY_FLOOR: usize = 64 * 1024;

#[cfg(test)]
mod table_tests;

/// The ids of pictures, with how many times each may still be taken.
type Claimed = std::collections::HashMap<u32, usize>;

/// One more `id` to take.
fn give(claimed: &mut Claimed, id: u32) {
    let n = claimed.entry(id).or_insert(0);
    *n = n.saturating_add(1);
}

/// `id` taken once, when it may still be.
fn take(claimed: &mut Claimed, id: u32) -> Option<u32> {
    let n = claimed.get_mut(&id)?;
    *n = n.saturating_sub(1);
    if *n == 0 {
        claimed.remove(&id);
    }
    Some(id)
}

struct Reader {
    out: Vec<Paragraph>,
    /// The ids of the pictures written as `OBJECT id OBJECT` ([`mark_pictures`]) not yet read:
    /// a mark becomes a picture only by taking one of these.
    claimed: Claimed,
    /// What the runs still to be made may repeat of links ([`COPY_ALLOWANCE`]).
    copies: usize,
    tables: bool,
    /// A cap dropped text, or a link the copy allowance could not keep. While `keep_breaks`, a
    /// line past [`MAX_PARAGRAPHS`] in the paragraph or in the document counts too: it never
    /// becomes a paragraph, so the paragraph cap would not see it.
    short: bool,
    /// A `<br>` inside a block stays [`LINE_BREAK`] in that paragraph. A table's cells always
    /// split on `<br>`, because that is how one cell holds several lines.
    keep_breaks: bool,
    /// Visual lines kept while `keep_breaks`. A manual break starts a line and does not open a
    /// paragraph, so the paragraph cap does not count it. The same cap applies to the whole
    /// document: each paragraph may keep [`MAX_PARAGRAPHS`] lines, and the document may keep
    /// that many in total. Past it, a later line is not made into a run.
    lines: usize,
    /// The last item of an outermost list was `h.`.
    after_h: bool,
    /// The cells of a table that is kept are read: they hold text alone, so a line in one is left out.
    in_cell: bool,
}

impl Reader {
    fn blocks(&mut self, blocks: &[Block]) {
        self.blocks_in(blocks, &mut None);
    }

    /// `open`: the list item read last, which paragraph it is, and whether a line brought its
    /// marker, which the text it stands before still has to come with.
    fn blocks_in(&mut self, blocks: &[Block], open: &mut Option<(u32, usize, bool)>) {
        for b in blocks {
            if self.out.len() >= mailcraft_model::rich::MAX_PARAGRAPHS {
                self.short = true;
                return;
            }
            // Whether the last paragraph is the item this block is in.
            let here = b.item != 0 && open.is_some_and(|(item, at, _)| item == b.item && at.saturating_add(1) == self.out.len());
            match &b.kind {
                BlockKind::Table(table) => {
                    self.gap(b.space);
                    if self.tables
                        && table.compose_grid
                        && let Some(table) = self.table(table)
                    {
                        self.out.push(Paragraph::new(vec![Run::table(std::sync::Arc::new(table))], ListKind::None));
                    } else {
                        for cell in table.rows.iter().flat_map(|r| &r.cells) {
                            self.blocks_in(&cell.blocks, open);
                        }
                    }
                }
                BlockKind::Rule if !self.in_cell => {
                    let leads = b.leads.as_ref().filter(|(marker, _)| *marker != Marker::None);
                    // A line inside a list item is that item's: a paragraph of its own would end the
                    // list, and its numbers would start again.
                    // (One after a list inside the item stands at the end of that list.)
                    let inner = leads.is_none() && open.is_some_and(|(item, ..)| b.item != 0 && item > b.item);
                    if let Some(item) = self.out.last_mut().filter(|p| here || (inner && p.list != ListKind::None)) {
                        // The blank lines before it: a line of text is ended by a break of its own.
                        if b.space > 0 {
                            let ends = usize::from(item.runs.last().is_some_and(|r| !r.rule));
                            item.runs.push(Run::plain(LINE_BREAK.to_string().repeat(usize::from(b.space).saturating_add(ends))));
                            self.lines = self.lines.saturating_add(usize::from(b.space));
                        }
                        item.runs.push(Run::rule());
                    } else {
                        self.gap_before(leads.map(|(marker, depth)| (marker, *depth)), b.space);
                        let (list, level) = leads.map_or((ListKind::None, level_of_inset(b.inset[0])), |(marker, depth)| list_of(marker, *depth));
                        if leads.is_some() {
                            *open = Some((b.item, self.out.len(), true));
                        }
                        self.out.push(Paragraph { level: level.min(MAX_LEVEL), ..Paragraph::new(vec![Run::rule()], list) });
                    }
                }
                BlockKind::Rule | BlockKind::Image { .. } => {}
                kind => {
                    // A nested list keeps its level, as deep as the model goes; an item is left,
                    // and so is everything inside one, whatever it looks like (a further paragraph
                    // is an ordinary paragraph here, and so are a heading and preformatted text).
                    let (list, level) = match kind {
                        BlockKind::ListItem { marker, depth } => list_of(marker, *depth),
                        // A paragraph moved in from the left keeps its indent (#1658).
                        _ => (ListKind::None, level_of_inset(b.inset[0])),
                    };
                    let align = match b.align {
                        _ if b.in_item || matches!(kind, BlockKind::ListItem { .. }) => Align::Left,
                        mailcraft_html::Align::Left => Align::Left,
                        mailcraft_html::Align::Center => Align::Center,
                        mailcraft_html::Align::Right => Align::Right,
                    };
                    // The text after a line in an item goes on in it, a blank line before it too. So
                    // does text with the item's marker, when a line brought that before it: once, as
                    // further text with a marker (Word's paragraphs in one `<li>`) is an item of its own.
                    let after_line = self.out.last().and_then(|p| p.runs.last()).is_some_and(|r| r.rule);
                    let marked = list != ListKind::None;
                    let led = here && open.is_some_and(|(.., led)| led);
                    let goes_on = here && if marked { led } else { after_line };
                    if !goes_on {
                        self.gap_before(if let BlockKind::ListItem { marker, depth } = kind { Some((marker, *depth)) } else { None }, b.space);
                    }
                    // (What splits off it is of its kind, as the lines of any item are.)
                    let (list, level) = self.out.last().filter(|_| goes_on).map_or((list, level), |item| (item.list, item.level));
                    let at = self.out.len();
                    self.paragraph(&b.spans, list, level.min(MAX_LEVEL), align);
                    if goes_on && at < self.out.len() {
                        let text = self.out.remove(at);
                        if let Some(item) = at.checked_sub(1).and_then(|i| self.out.get_mut(i)) {
                            let breaks = usize::from(b.space).saturating_add(usize::from(!after_line));
                            if breaks > 0 {
                                item.runs.push(Run::plain(LINE_BREAK.to_string().repeat(breaks)));
                                self.lines = self.lines.saturating_add(breaks);
                            }
                            item.runs.extend(text.runs);
                        }
                    }
                    if list != ListKind::None {
                        *open = Some((b.item, self.out.len().saturating_sub(1), led && !marked));
                    }
                }
            }
        }
    }

    fn table(&mut self, source: &mailcraft_html::Table) -> Option<PastedTable> {
        if !(1..=MAX_PASTED_ROWS).contains(&source.rows.len()) || !(1..=MAX_PASTED_COLUMNS).contains(&usize::from(source.columns)) {
            return None;
        }
        let cells = source.rows.iter().map(|row| row.cells.len()).sum::<usize>();
        if !(1..=MAX_PASTED_CELLS).contains(&cells) {
            return None;
        }
        let mut spans = 0;
        let mut copies = self.copies;
        let mut short = false;
        let mut rows = Vec::with_capacity(source.rows.len());
        for row in &source.rows {
            let mut cells = Vec::with_capacity(row.cells.len());
            for cell in &row.cells {
                // (A picture in a cell leaves the table out, and the cells are read again as text:
                // the cell lends the pictures still to take, not a copy of them for each cell, and
                // gives back any it took (#2414).)
                let mut reader = Reader {
                    out: Vec::new(),
                    claimed: std::mem::take(&mut self.claimed),
                    copies,
                    tables: false,
                    short: false,
                    keep_breaks: false,
                    lines: 0,
                    after_h: false,
                    in_cell: true,
                };
                reader.blocks(&cell.blocks);
                self.claimed = std::mem::take(&mut reader.claimed);
                let mut pictures = reader.out.iter().flat_map(|p| &p.runs).filter_map(|run| run.picture).peekable();
                if pictures.peek().is_some() {
                    pictures.for_each(|id| give(&mut self.claimed, id));
                    return None;
                }
                copies = reader.copies;
                short |= reader.short;
                spans += reader.out.iter().map(|p| p.runs.len()).sum::<usize>();
                if spans > MAX_PASTED_SPANS {
                    return None;
                }
                let lines =
                    reader.out.into_iter().map(|p| p.runs.into_iter().map(|run| CellText { text: run.text, style: run.style }).collect()).collect();
                let alignment = match cell.blocks.first().map(|block| block.align) {
                    Some(mailcraft_html::Align::Center) => CellAlignment::Center,
                    Some(mailcraft_html::Align::Right) => CellAlignment::Right,
                    _ => CellAlignment::Left,
                };
                let background = cell.background.or(source.background).map(|c| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2));
                cells.push(TableCell { lines, header: cell.header, colspan: cell.colspan, rowspan: cell.rowspan, background, alignment });
            }
            rows.push(cells);
        }
        let table = PastedTable::new(source.columns, rows)?;
        self.copies = copies;
        self.short |= short;
        Some(table)
    }

    /// What stands between a list item (its marker and depth) and the item before it: lines, and
    /// `space` blank lines below one. They are that item's when the list goes on: paragraphs of
    /// their own would end it, and its numbers start again.
    fn gap_before(&mut self, item: Option<(&Marker, u8)>, space: u8) {
        // Whether it is an item after the first of its list, as far as its marker says.
        let later = match item {
            Some((Marker::Label(label), depth)) => {
                let label = label.trim_end_matches(['.', ')']).to_ascii_lowercase();
                // (`i.` is the first of a Roman list, or what follows `h.`.)
                let letter = label != "a" && (label != "i" || self.after_h) && label.bytes().all(|b| b.is_ascii_lowercase());
                if depth == 0 {
                    self.after_h = label == "h";
                }
                label.parse::<u32>().map_or(letter, |n| n > 1)
            }
            Some((marker @ (Marker::Number(_) | Marker::Bullet), depth)) => {
                self.after_h &= depth > 0;
                matches!(marker, Marker::Number(n) if *n > 1)
            }
            _ => false,
        };
        let ruled = |p: &Paragraph| p.runs.last().is_some_and(|r| r.rule);
        let between = |p: &Paragraph| p.list == ListKind::None && p.runs.iter().all(|r| r.rule);
        let deeper = item.filter(|(_, depth)| *depth > 0);
        let at = self.out.len().saturating_sub(self.out.iter().rev().take_while(|p| (later || deeper.is_some()) && between(p)).count());
        // The first item of a list in another goes on in that one, when that one is still open; below
        // a numbered item as deep as it is, with no list around both, it starts a list of its own.
        // (Only a line makes a difference, so without one the list above is not gone through.)
        let near = self.out.iter().skip(at.saturating_sub(1)).any(ruled);
        let goes_on = later
            || deeper.filter(|_| near).is_some_and(|(marker, depth)| {
                let (list, level) = list_of(marker, depth.min(MAX_LEVEL));
                let mut above = self.out.iter().take(at).rev().take_while(|p| p.list != ListKind::None);
                list != ListKind::Numbered
                    || above.clone().next().is_none_or(|p| (p.list, p.level) != (list, level))
                    || above.any(|p| p.level < level)
            });
        let of_list = at.checked_sub(1).and_then(|i| self.out.get(i)).is_some_and(|p| p.list != ListKind::None);
        if goes_on && of_list && self.out.iter().skip(at).any(ruled) {
            let lines = self.out.split_off(at);
            if let Some(item) = self.out.last_mut() {
                for p in lines {
                    if p.runs.is_empty() {
                        // (A line of text is ended by a break of its own.)
                        let breaks = 1 + usize::from(item.runs.last().is_some_and(|r| !r.rule && !r.text.ends_with(LINE_BREAK)));
                        item.runs.push(Run::plain(LINE_BREAK.to_string().repeat(breaks)));
                        self.lines = self.lines.saturating_add(1);
                    }
                    item.runs.extend(p.runs);
                }
            }
        }
        match self.out.last_mut().filter(|p| goes_on && space > 0 && p.list != ListKind::None && ruled(p)) {
            Some(item) => {
                item.runs.push(Run::plain(LINE_BREAK.to_string().repeat(usize::from(space))));
                self.lines = self.lines.saturating_add(usize::from(space));
            }
            None => self.gap(space),
        }
    }

    /// The blank lines above a block, as empty paragraphs (none above the first).
    fn gap(&mut self, space: u8) {
        if self.out.is_empty() {
            return;
        }
        for _ in 0..space {
            self.out.push(Paragraph::default());
            if self.out.len() > mailcraft_model::rich::MAX_PARAGRAPHS {
                self.short = true;
            }
        }
    }

    fn paragraph(&mut self, spans: &[Span], list: ListKind, level: u8, align: Align) {
        let mut cur: Vec<Run> = Vec::new();
        // Visual lines in this paragraph. The first line is one. A later span that continues
        // that line does not count again; only a manual break starts another. A break does not
        // open a paragraph, so the paragraph cap would not apply. This many lines is the most
        // the paragraph keeps, and (`self.lines`) the most the document keeps.
        let mut lines = 1usize;
        if self.keep_breaks {
            if self.lines >= MAX_PARAGRAPHS {
                self.short = true;
                return;
            }
            self.lines = self.lines.saturating_add(1);
        }
        for span in spans {
            let style = Style {
                bold: span.bold,
                italic: span.italic,
                underline: span.underline,
                size: span.size.map(px_to_points),
                link: span.link.as_deref().and_then(safe_link),
                color: span.color.map(|c| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)),
                font: span.font.as_deref().and_then(Font::from_css),
                highlight: span.background.map(|c| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)),
            };
            let text = span.text.replace('\u{a0}', " ");
            if self.keep_breaks {
                // A `<br>` the HTML reader left as `\n` inside this block is a manual line break,
                // not another paragraph (and not another item of the same list). The link is
                // charged for each line, as when a break starts a paragraph: one span must not
                // copy its link once per break with nothing counting it.
                let mut started = false;
                let mut full = false;
                for line in text.split('\n') {
                    if started {
                        if lines >= MAX_PARAGRAPHS || self.lines >= MAX_PARAGRAPHS {
                            self.short = true;
                            full = true;
                            break;
                        }
                        lines += 1;
                        self.lines = self.lines.saturating_add(1);
                    }
                    if started {
                        push_text(&mut cur, &LINE_BREAK.to_string(), &self.charged(&style));
                    }
                    started = true;
                    self.push_line(&mut cur, line, &style);
                }
                if full {
                    break;
                }
                continue;
            }
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    if self.out.len() >= mailcraft_model::rich::MAX_PARAGRAPHS {
                        self.short = true;
                        return;
                    }
                    self.out.push(Paragraph::new(std::mem::take(&mut cur), list).at_level(level).aligned(align));
                }
                self.push_line(&mut cur, line, &style);
            }
        }
        if self.out.len() < mailcraft_model::rich::MAX_PARAGRAPHS {
            self.out.push(Paragraph::new(cur, list).at_level(level).aligned(align));
        } else {
            self.short = true;
        }
    }

    /// One line of a span: a picture run for each id, otherwise the line as one run (an empty
    /// line included, so a `<br>` that splits paragraphs leaves the empty paragraph).
    fn push_line(&mut self, cur: &mut Vec<Run>, line: &str, style: &Style) {
        if !self.claimed.is_empty() && line.contains(OBJECT) {
            // Text, a picture's id between two marks, text… A mark the HTML wrote itself (as
            // `&#65532;`) is only text: an id between two marks is a picture when it is one
            // `mark_pictures` wrote and not yet read, else its digits stay as text.
            let parts: Vec<&str> = line.split(OBJECT).collect();
            let mut n = 0;
            while let Some(part) = parts.get(n) {
                let taken = (n > 0 && n + 1 < parts.len()).then(|| part.parse::<u32>().ok()).flatten().and_then(|id| take(&mut self.claimed, id));
                if let Some(id) = taken {
                    cur.push(Run::picture(id, self.charged(style)));
                } else if !part.is_empty() {
                    cur.push(Run::new(*part, self.charged(style)));
                }
                n += 1;
            }
            return;
        }
        cur.push(Run::new(line, self.charged(style)));
    }

    /// `style` for one more run, when what its link repeats fits in what is left
    /// ([`COPY_ALLOWANCE`]); else the same without its link.
    fn charged(&mut self, style: &Style) -> Style {
        let cost = style.link.as_deref().map_or(0, str::len);
        if cost <= self.copies {
            self.copies -= cost;
            style.clone()
        } else {
            // The text stays; the link does not, so the original was not taken whole.
            self.short = true;
            Style { link: None, ..style.clone() }
        }
    }
}

/// `text` on the run being built when it looks the same, otherwise a run of its own.
fn push_text(cur: &mut Vec<Run>, text: &str, style: &Style) {
    if let Some(run) = cur.last_mut()
        && !run.is_object()
        && run.style == *style
    {
        run.text.push_str(text);
    } else {
        cur.push(Run::new(text, style.clone()));
    }
}

/// Whether `rich`, read from `html`, can stand for it where it is edited: it has words, or a
/// horizontal line and nothing else. A logo alone is better told by its description.
pub fn stands_for(rich: &RichText, html: &str) -> bool {
    rich.has_words() || (rich.has_rules() && mailcraft_html::to_text(html).chars().all(|c| c == '-' || c.is_whitespace()))
}

/// The kind and the level a list item with `marker` has here.
fn list_of(marker: &Marker, depth: u8) -> (ListKind, u8) {
    match marker {
        Marker::Bullet => (ListKind::Bullet, depth),
        Marker::Number(_) | Marker::Label(_) => (ListKind::Numbered, depth),
        Marker::None => (ListKind::None, 0),
    }
}

/// CSS pixels to points, within the model's sizes.
fn px_to_points(px: u8) -> u8 {
    let points = (u16::from(px) * 3 + 2) / 4;
    u8::try_from(points).unwrap_or(MAX_SIZE).clamp(MIN_SIZE, MAX_SIZE)
}

/// `text` cut to at most `max` bytes, at a character boundary.
fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("")
}

#[cfg(test)]
mod line_break_tests;
#[cfg(test)]
mod one_cell_tests;
#[cfg(test)]
mod picture_link_tests;
#[cfg(test)]
mod tests;
