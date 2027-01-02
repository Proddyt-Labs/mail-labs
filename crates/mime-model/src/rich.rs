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
    MAX_PASTED_SPANS, MAX_SIZE, MIN_SIZE, OBJECT, Paragraph, PastedTable, Raised, RichText, Run, Style, TableCell, safe_color, safe_link,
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
        if let Some(raised) = style.raised {
            // (Outside the size, which is the raised text's own. `<sup>` alone makes a text smaller:
            // one that is not is raised by its style.)
            let (open, end) = match (raised, style.size) {
                (Raised::Super, Some(_)) => ("<sup>", "</sup>"),
                (Raised::Sub, Some(_)) => ("<sub>", "</sub>"),
                (Raised::Super, None) => ("<span style=\"vertical-align:super\">", "</span>"),
                (Raised::Sub, None) => ("<span style=\"vertical-align:sub\">", "</span>"),
            };
            out.push_str(open);
            close.push(end);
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
    read(html, &Marked::default(), Tables::Text, false, false)
}

/// Paste into a message body, keeping the cells of a table as an editor object. One cell copied
/// alone (in a spreadsheet, as a rule: [`mailcraft_html::copied_cells`]) is no table but what it
/// holds, to go into the line it is pasted in (#3249).
pub fn from_html_for_compose(html: &str) -> RichText {
    read_pasted(html, |html, tables| read(html, &Marked::default(), tables, false, false))
}

/// An `<img src="cid:…">` of an HTML draft this program wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImgRef {
    /// The Content-ID, without `cid:`.
    pub cid: String,
    /// The `width` it was written with.
    pub width: Option<u16>,
    /// The `alt` it was written with, as a picture keeps it: no control characters, and no more
    /// than [`mailcraft_model::signature::MAX_ALT`] of them.
    pub alt: String,
    /// The reading of the text leaves it out for its size alone: two pixels or less wide or high,
    /// as a tracker is ([`mailcraft_html::TextImg::small`]). Whoever takes it decides: a picture
    /// this program put in the text may be that small (its owner can make it so), another
    /// program's that small is no picture the text shows.
    pub small: bool,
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
    from_html_with_selected_pictures(html, &|_| true, claim)
}

/// Read a draft while omitting picture candidates the caller has ruled out.
/// Omitted copies do not take precedence over other copies of the same part.
pub fn from_html_with_selected_pictures(html: &str, eligible: &dyn Fn(&ImgRef) -> bool, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> RichText {
    let (html, marked) = mark_pictures(html, eligible, claim);
    read(&html, &marked, Tables::Grid, true, true)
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
    let (html, marked) = mark_pictures(html, &|_| true, claim);
    // A mark can be longer than the tag it stands for, and the read then cuts the tail.
    if marked.len(&html) > mailcraft_html::MAX_INPUT {
        return None;
    }
    // Received mail: a `<br>` starts a paragraph, as in [`from_html`], so the paragraph cap covers it.
    let (rich, whole) = read_in(&html, &marked, Tables::Grid, false, false, true);
    whole.then_some(rich)
}

/// The pictures `claim` takes, each an `<img>` tag of `html` to be read as `OBJECT id OBJECT` in
/// its place ([`mailcraft_html::parse_text_in_place`]), with the ids written and how many times
/// each was; and `html` as it is read, with no literal `OBJECT`. The HTML can still write an
/// `OBJECT` as a character reference (`&#65532;`), which reading decodes; the read with tags in
/// place leaves those out, so each mark is where its tag stands, never where the text wrote one.
/// Only a mark whose id is one of these, each taken as often as it was written, becomes a picture
/// ([`Reader::paragraph`]).
/// No more pictures are taken than a text can hold ([`mailcraft_model::rich::MAX_CHARS`], one
/// each); a picture past them is left out, as one `claim` does not take.
///
/// `claim` is asked only about an `<img>` the reading after this draws, or leaves out for its
/// size alone ([`ImgRef::small`]): [`mailcraft_html::text_imgs`], the reading's own account,
/// which also says where the tag starts and ends and which `src`, `alt` and `width` it read (the
/// first of each). One the reading leaves out otherwise (in an HTML comment, another tag's quoted
/// value or a `<style>`; hidden itself, by its `hidden` attribute, its style or a rule of the
/// message's style sheet; inside what is hidden, a `<template>`, or text too small to read) shows
/// nothing, and `claim` is never asked about it: a picture taken for it would take up the room a
/// message has for the pictures the text shows, and would carry that tag's `alt` and `width` to
/// an `<img>` the text shows under the same Content-ID (#2579). Nor is it asked about one left out
/// for its size where another `<img>` of the same Content-ID is drawn: that one describes it.
///
/// The tags stay in the HTML that is read: a mark written over a tag would leave the message's
/// style sheet to match its rules (`img + span`, `:first-child`) against other elements, and hide
/// or show other text than the reading did.
fn mark_pictures(html: &str, eligible: &dyn Fn(&ImgRef) -> bool, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> (String, Marked) {
    // No more than the reading after this looks at.
    let html = cut(html, mailcraft_html::MAX_INPUT_WITH_PICTURES).replace(OBJECT, "");
    let mut marked = Marked::default();
    let imgs: Vec<(std::ops::Range<usize>, ImgRef)> = mailcraft_html::text_imgs(&html)
        .iter()
        .filter_map(|img| Some((img.start..img.end, img_ref(img)?)))
        .filter(|(_, img)| eligible(img))
        .collect();
    let drawn: std::collections::HashSet<&str> = imgs.iter().filter(|(_, img)| !img.small).map(|(_, img)| img.cid.as_str()).collect();
    for (tag, img) in &imgs {
        if marked.in_place.len() >= mailcraft_model::rich::MAX_CHARS {
            break;
        }
        if img.small && drawn.contains(img.cid.as_str()) {
            continue;
        }
        let Some(id) = claim(img) else { continue };
        marked.in_place.push((tag.clone(), format!("{OBJECT}{id}{OBJECT}")));
        give(&mut marked.claimed, id);
    }
    (html, marked)
}

/// The pictures [`mark_pictures`] took: the `<img>` tags read as their marks, and the ids written.
#[derive(Default)]
struct Marked {
    in_place: Vec<mailcraft_html::InPlace>,
    claimed: Claimed,
}

impl Marked {
    /// How long `html` reads with each tag taken replaced by its mark.
    fn len(&self, html: &str) -> usize {
        self.in_place.iter().fold(html.len(), |len, (tag, mark)| len.saturating_sub(tag.len()).saturating_add(mark.len()))
    }
}

/// The picture an `<img>` the reading read ([`mailcraft_html::text_imgs`]) asks for, when its
/// address is a `cid:`: the Content-ID, and the `alt` and `width` the reading read (the
/// description no longer than a picture keeps it, [`ImgRef::alt`]).
fn img_ref(img: &mailcraft_html::TextImg) -> Option<ImgRef> {
    let src = img.src.as_deref()?;
    let cid = src.get(..4).filter(|p| p.eq_ignore_ascii_case("cid:")).and_then(|_| src.get(4..))?;
    let width = img.width.as_deref().and_then(|w| w.trim().parse().ok());
    let alt = img.alt.as_deref().unwrap_or_default().chars().filter(|c| !c.is_control()).take(mailcraft_model::signature::MAX_ALT).collect();
    Some(ImgRef { cid: cid.to_string(), width, alt, small: img.small })
}

/// The address an `<img>`'s `src` written as `raw` is read as: character references decoded, tabs
/// and line breaks taken out, the ends trimmed (`picture_url` in `mailcraft_html`).
fn read_src(raw: &str) -> String {
    let src: String = mailcraft_html::unescape(raw).chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    src.trim().to_string()
}

/// What [`data_pictures_as_cid`] writes for the address of an `<img src="cid:…">` the pasted HTML
/// wrote itself: a Content-ID no picture of a paste has (those are `pasted-0`, `pasted-1`…).
const NOT_PASTED: &str = "cid:not-pasted";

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
/// is not such a picture (nor a `cid:` of its own, below) is as it was. Nothing is decoded here.
///
/// Only an `<img>` the reading draws, or leaves out for its size alone, is given one
/// ([`mailcraft_html::text_imgs`]), by the first `src`, the address the reading takes. One the
/// reading leaves out otherwise (hidden by itself or by what holds it, in a `<template>` or a
/// comment) stays as it was written, and is never taken: it would show what the paste hid, and
/// take up a place another picture may need. Of a tag given one only that `src`'s value changes;
/// the rest of it (its `hidden`, `style`, `class`, `alt`, `width`) is as it was written.
///
/// A paste can never resolve a `cid:` of its own: one the HTML wrote could stand in for a picture
/// it did not hold, or name an address given here. Every `<img>` whose first `src` reads as a
/// `cid:` (as the reading reads it: character references decoded, tabs and line breaks taken out)
/// has that address written over with `NOT_PASTED`, hidden or past the [`MAX_DATA_IMGS`] given one
/// too. The tag stays, so the message's style sheet matches the `<img>`s it matched
/// (`:first-child`).
///
/// An `<img>` here is a tag as the readings' tokenizer reads it ([`mailcraft_html::img_tags`]):
/// what only looks like one, in a `<textarea>`, a comment or an attribute's value, is text or
/// nothing to the reading, and stays as it was written. The HTML is read, and given back, without
/// any U+FFFC (`OBJECT`), as [`mark_pictures`] takes it out before every reading of the paste.
pub fn data_pictures_as_cid(html: &str) -> (String, Vec<DataImg>) {
    // Read as every reading of the paste reads it, without the U+FFFC that [`mark_pictures`] takes
    // out first: one left in could keep a comment, a `<textarea>` or a style sheet open here, or
    // keep a `src` from reading as a `cid:`, only for it to close or read as one once it is gone.
    let html = &html.replace(OBJECT, "");
    let drawn: std::collections::HashMap<usize, mailcraft_html::TextImg> =
        mailcraft_html::text_imgs(html).into_iter().map(|img| (img.start, img)).collect();
    let (mut out, mut at, mut found) = (String::with_capacity(html.len()), 0usize, Vec::new());
    for tag in mailcraft_html::img_tags(html) {
        // The first `src`'s value, where it is written: the one the reading takes.
        let Some(value) = tag.src_at.filter(|v| tag.start < v.start && v.end <= tag.end && at <= v.start) else {
            continue;
        };
        let raw = html.get(value.clone()).unwrap_or("");
        let to = if read_src(raw).get(..4).is_some_and(|p| p.eq_ignore_ascii_case("cid:")) {
            Some(NOT_PASTED.to_string())
        } else {
            drawn.get(&tag.start).filter(|_| found.len() < MAX_DATA_IMGS).and_then(|img| {
                let src = mailcraft_html::unescape(raw).trim().to_string();
                if !src.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:")) {
                    return None;
                }
                let cid = format!("pasted-{}", found.len());
                let width = img.width.as_deref().and_then(|w| w.trim().parse().ok());
                let to = format!("cid:{cid}");
                found.push(DataImg { cid, src, width, alt: img.alt.clone().unwrap_or_default() });
                Some(to)
            })
        };
        if let Some(to) = to {
            out.push_str(html.get(at..value.start).unwrap_or(""));
            out.push_str(&to);
            at = value.end;
        }
    }
    out.push_str(html.get(at..).unwrap_or(""));
    (out, found)
}

/// Pasted HTML reduced to rich text, each `<img src="cid:…">` that `claim` takes standing in the text
/// where it was, as a picture run ([`data_pictures_as_cid`] gives the pictures written into it
/// that address). Links hold to what a reader follows, as in [`from_html`], and `tables` says
/// whether the cells of a table stay an editor object, as in [`from_html_for_compose`].
pub fn from_html_with_pasted_pictures(html: &str, tables: bool, claim: &mut dyn FnMut(&ImgRef) -> Option<u32>) -> RichText {
    let mut read = |html: &str, tables| {
        let (html, marked) = mark_pictures(html, &|_| true, claim);
        self::read(&html, &marked, tables, false, false)
    };
    if tables { read_pasted(html, read) } else { read(html, Tables::Text) }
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
fn read_pasted(html: &str, read: impl FnOnce(&str, Tables) -> RichText) -> RichText {
    match mailcraft_html::copied_cells(html) {
        Some(CopiedCells::Loose) => read(&format!("<table>{html}</table>"), Tables::CopiedCells),
        Some(CopiedCells::Spreadsheet) => read(html, Tables::CopiedCells),
        None => read(html, Tables::Grid),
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
fn read(html: &str, marked: &Marked, tables: Tables, own_links: bool, keep_breaks: bool) -> RichText {
    read_in(html, marked, tables, own_links, keep_breaks, false).0
}

/// [`read`], and whether `html` was taken whole when `report`: no block cap, no rich-text cap,
/// no link dropped for the copy allowance, and, when `keep_breaks`, no line left out because the
/// paragraph or the document already holds [`MAX_PARAGRAPHS`] lines. The text is the same either way.
fn read_in(html: &str, marked: &Marked, tables: Tables, own_links: bool, keep_breaks: bool, report: bool) -> (RichText, bool) {
    // The look and the text only: pictures written into the HTML are not decoded for this.
    let in_place = &marked.in_place;
    let mut blocks = match tables {
        Tables::Text => mailcraft_html::parse_text_in_place(html, in_place),
        Tables::Grid | Tables::CopiedCells => mailcraft_html::parse_text_with_tables_in_place(html, own_links.then_some(safe_link), in_place),
    };
    if tables == Tables::CopiedCells
        && let Some(held) = only_cell(&mut blocks)
    {
        blocks = held;
    }
    // At the block cap the read has stopped and what follows is not in `blocks`. Exactly the cap
    // with nothing after it is the same count, and is treated as not whole.
    let capped = report && blocks_hit_cap(&blocks);
    let read = marked.len(html).min(mailcraft_html::MAX_INPUT_WITH_PICTURES);
    let copies = read.saturating_mul(COPY_ALLOWANCE).saturating_add(COPY_FLOOR);
    let mut reader = Reader {
        out: Vec::new(),
        claimed: marked.claimed.clone(),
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
                raised: Raised::of(span.rise),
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
            // `mark_pictures` wrote and not yet read, else its digits stay as text. The marks
            // come in pairs (the HTML's own are left out of a read with tags in place), so an id
            // is only ever an odd part: what stands between two pictures (a typed `1048577`) is
            // text, even when it reads as the id of the picture after it.
            let parts: Vec<&str> = line.split(OBJECT).collect();
            let mut n = 0;
            while let Some(part) = parts.get(n) {
                let taken =
                    (n % 2 == 1 && n + 1 < parts.len()).then(|| part.parse::<u32>().ok()).flatten().and_then(|id| take(&mut self.claimed, id));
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
mod commented_picture_tests;
#[cfg(test)]
mod line_break_tests;
#[cfg(test)]
mod mark_pair_tests;
#[cfg(test)]
mod one_cell_tests;
#[cfg(test)]
mod pasted_tag_tests;
#[cfg(test)]
mod picture_in_place_tests;
#[cfg(test)]
mod picture_link_tests;
#[cfg(test)]
mod tests;
