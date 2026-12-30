// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a copy in the text of a message being read writes as HTML, beside its plain text.
//!
//! The plain text of a copy ([`super::select::copied`]) has no look: pasted into a signature, a
//! message or a document, it comes without its bold, its colours, its sizes and its links. The
//! HTML here is made from the spans each text was laid out from ([`super::layout::TextItem::spans`]),
//! as the message gave them, not as the pane draws them: the pane's colours are the window's theme
//! (light text on a dark window), which on the white page of a signature would not be read.
//!
//! Only what a span says is written: its bold, italic, underline and strike-through, its colour,
//! highlight, size and font, and its link when that is one a message may have (`http`, `https`,
//! `mailto`, `tel`) and the sender made it: one MailCraft made of an address in the text to read
//! by ([`Span::found`]) is not carried into what the owner writes. What stands between two texts
//! (line breaks, tabs) is written as the plain copy writes it.
//! A picture that is shown, whole in the selection, goes as an `<img>` that carries
//! its own bytes (`data:`, its own bytes checked to be a picture, at most [`MAX_HTML`] all told): a
//! signature or a message it is pasted into keeps it (`edit.paste`, `cmd::pasted_pictures`). Nothing
//! of a message is ever run or followed for it, and everything is escaped.

use std::fmt::Write as _;
use std::ops::Range;

use mailcraft_html::Span;
use mailcraft_model::rich::Raised;

use mailcraft_model::pictures::picture_mime;

use super::layout::{ItemKind, Join, Laid, PictureItem};
use super::select::{Point, Surface, char_slice, part};

/// The longest HTML a copy writes: more is not put on the clipboard (the plain text still is).
const MAX_HTML: usize = 2 << 20;

/// The bytes of the picture that is all that lies between `lo` and `hi`: one picture that is shown,
/// whole in the selection, and nothing else but what stands between (no word, no second picture).
/// `None` for any other selection. The caller says there is no text in it.
pub fn lone_picture(laid: &Laid, lo: Point, hi: Point) -> Option<std::sync::Arc<Vec<u8>>> {
    let last = laid.count().checked_sub(1)?;
    let mut found = None;
    for seg in lo.seg..=hi.seg.min(last) {
        let Some(item) = laid.segment(seg) else { continue };
        let Some(range) = part(lo, hi, seg, laid.len(seg)) else { continue };
        if let ItemKind::Picture(picture) = &item.kind {
            // Part of a picture is none, and a second one makes it more than a picture.
            if !(range.start == 0 && range.end >= 1) || found.is_some() || picture_mime(&picture.data).is_none() {
                return None;
            }
            found = Some(picture.data.clone());
        }
    }
    found
}

/// What lies between `lo` and `hi` as HTML; `None` when nothing in it has a look to keep (the plain
/// text says it all) or it is too long.
pub fn copied_html(laid: &Laid, lo: Point, hi: Point) -> Option<String> {
    let last = laid.count().checked_sub(1)?;
    let mut out = String::new();
    let mut first = true;
    let mut styled = false;
    // What was last written is a space: a space after it, in this span or the next, is a hard one.
    let mut space = false;
    for seg in lo.seg..=hi.seg.min(last) {
        let Some(item) = laid.segment(seg) else { continue };
        let Some(range) = part(lo, hi, seg, laid.len(seg)) else { continue };
        // A picture that is shown, whole in the selection, goes as the picture it is.
        if let ItemKind::Picture(picture) = &item.kind {
            let mut tag = String::new();
            if range.start == 0
                && range.end >= 1
                && picture_html(&mut tag, picture, item.rect.width(), out.len())
                && out.len().saturating_add(tag.len()).saturating_add(4) <= MAX_HTML
            {
                if !first {
                    out.push_str("<br>");
                }
                out.push_str(&tag);
                (first, styled, space) = (false, true, false);
            }
            continue;
        }
        // A picture that is not shown, described, is copied as the words it says it shows.
        if let ItemKind::Placeholder(stand_in) = &item.kind {
            if stand_in.described && range.start == 0 && range.end >= 1 {
                if !first {
                    join_html(&mut out, stand_in.join, &mut space);
                }
                push_text(&mut out, &stand_in.label, &mut space);
                first = false;
                if out.len() > MAX_HTML {
                    return None;
                }
            }
            continue;
        }
        let ItemKind::Text(text) = &item.kind else { continue };
        // Written as it will stand (after what joins it), and kept only when it has text.
        let (mut piece, mut after) = (String::new(), space);
        if !first {
            join_html(&mut piece, text.join, &mut after);
        }
        if range.start == 0 {
            push_text(&mut piece, &text.lead, &mut after);
        }
        // The spans are the text as written: a part of a number turned round to be drawn is the
        // written characters it shows, in their order (#2909).
        let stretches = match &text.written {
            Some(written) => written.stretches(range),
            None => vec![range],
        };
        let (mut any, mut look) = (false, false);
        for stretch in stretches {
            let (some, styled) = spans_html(&mut piece, &text.spans, stretch, &mut after);
            (any, look) = (any || some, look || styled);
        }
        if !any {
            continue;
        }
        styled |= look;
        out.push_str(&piece);
        (first, space) = (false, after);
        if out.len() > MAX_HTML {
            return None;
        }
    }
    (styled && !out.is_empty()).then_some(out)
}

/// A picture of the message as an `<img>` that carries its own bytes (`data:`), at the width it is
/// shown, with its description, and inside its link when it has one a message may have. Whether it
/// was written: one that is not a picture by its own bytes, or would take the HTML past its
/// limit (`so_far` is what is written), is left out.
fn picture_html(out: &mut String, picture: &PictureItem, width: f32, so_far: usize) -> bool {
    let Some(mime) = picture_mime(&picture.data) else { return false };
    if so_far.saturating_add(picture.data.len() / 3 * 4 + 512) > MAX_HTML {
        return false;
    }
    let link = picture.link.as_deref().filter(|url| safe_link(url));
    if let Some(url) = link {
        out.push_str("<a href=\"");
        push_attr(out, url);
        out.push_str("\">");
    }
    out.push_str("<img src=\"data:");
    out.push_str(mime);
    out.push_str(";base64,");
    out.push_str(&crate::files::base64_lite::encode(&picture.data));
    out.push('"');
    if width.is_finite() && width >= 1.0 {
        let _ = write!(out, " width=\"{}\"", width.round().min(2000.0) as u32);
    }
    if !picture.alt.is_empty() {
        out.push_str(" alt=\"");
        push_attr(out, &picture.alt);
        out.push('"');
    }
    out.push('>');
    if link.is_some() {
        out.push_str("</a>");
    }
    true
}

/// What stands between two texts, as the plain copy has it.
fn join_html(out: &mut String, join: Join, space: &mut bool) {
    for _ in 0..join.lines {
        out.push_str("<br>");
    }
    for _ in 0..join.tabs {
        out.push_str("&emsp;");
    }
    if join.lines > 0 || join.tabs > 0 {
        *space = false;
    }
    if join.lines == 0
        && join.tabs == 0
        && let Some(glue) = join.glue
    {
        push_text(out, &glue.to_string(), space);
    }
}

/// Characters `part` of the text `spans` make, each as the span says. Whether anything was written,
/// and whether any of it has a look (a link, a colour, bold...) that the plain text lacks.
fn spans_html(out: &mut String, spans: &[Span], part: Range<usize>, space: &mut bool) -> (bool, bool) {
    let (mut any, mut look) = (false, false);
    let mut at = 0usize;
    for span in spans {
        let (from, to) = (at, at.saturating_add(span.text.chars().count()));
        at = to;
        let (a, b) = (part.start.max(from), part.end.min(to));
        if a >= b {
            continue;
        }
        let text = char_slice(&span.text, a - from, b - from);
        if text.is_empty() {
            continue;
        }
        any = true;
        look |= span_html(out, span, text, space);
    }
    (any, look)
}

/// One span's text as HTML. Whether it has a look.
fn span_html(out: &mut String, span: &Span, text: &str, space: &mut bool) -> bool {
    let css = style(span);
    let link = span.link.as_deref().filter(|url| !span.found && safe_link(url));
    if let Some(url) = link {
        out.push_str("<a href=\"");
        push_attr(out, url);
        out.push_str("\">");
    }
    if css.is_empty() {
        push_text(out, text, space);
    } else {
        out.push_str("<span style=\"");
        out.push_str(&css);
        out.push_str("\">");
        push_text(out, text, space);
        out.push_str("</span>");
    }
    if link.is_some() {
        out.push_str("</a>");
    }
    link.is_some() || !css.is_empty()
}

/// A link a message may have and a copy keeps: not one that runs or reads something of this
/// computer, nor an embedded picture's.
fn safe_link(url: &str) -> bool {
    mailcraft_html::is_safe_url(url) && !mailcraft_html::is_embedded(url) && !url.to_ascii_lowercase().starts_with("cid:")
}

/// The CSS of a span: only what it says, in values this writes itself.
fn style(span: &Span) -> String {
    let mut css = String::new();
    if let Some(c) = span.color {
        let _ = write!(css, "color:#{:02x}{:02x}{:02x};", c.0, c.1, c.2);
    }
    if let Some(c) = span.background {
        let _ = write!(css, "background-color:#{:02x}{:02x}{:02x};", c.0, c.1, c.2);
    }
    if let Some(px) = span.size {
        let _ = write!(css, "font-size:{px}px;");
    }
    match Raised::of(span.rise) {
        Some(Raised::Super) => css.push_str("vertical-align:super;"),
        Some(Raised::Sub) => css.push_str("vertical-align:sub;"),
        None => {}
    }
    if span.code {
        css.push_str("font-family:monospace;");
    } else if let Some(font) = span.font.as_deref().and_then(family) {
        let _ = write!(css, "font-family:{font};");
    }
    match span.weight {
        Some(w) if w != 400 => {
            let _ = write!(css, "font-weight:{w};");
        }
        None if span.bold => css.push_str("font-weight:bold;"),
        _ => {}
    }
    if span.italic {
        css.push_str("font-style:italic;");
    }
    // A link's line is the browser's, unless it said it has none.
    match (span.underline, span.strike, span.link.is_some() && span.bare) {
        (true, true, _) => css.push_str("text-decoration:underline line-through;"),
        (true, false, _) => css.push_str("text-decoration:underline;"),
        (false, true, _) => css.push_str("text-decoration:line-through;"),
        (false, false, true) => css.push_str("text-decoration:none;"),
        (false, false, false) => {}
    }
    css
}

/// The font families of a span as a CSS list: the names it gave (lower case, at most eight), each
/// only of letters, digits, spaces, hyphens and underscores, a name of several words in quotes.
fn family(list: &str) -> Option<String> {
    let names: Vec<String> = list
        .split(',')
        .take(8)
        .map(|name| name.trim().chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')).collect::<String>())
        .filter(|name| !name.is_empty() && name.len() <= 64)
        .map(|name| if name.contains(' ') { format!("'{name}'") } else { name })
        .collect();
    (!names.is_empty()).then(|| names.join(","))
}

/// `text` as HTML text: escaped, a run of spaces kept (a space after a space is a hard one, also
/// across spans: `before_space` says what was written last, and is left so), a tab and a line
/// break written out.
fn push_text(out: &mut String, text: &str, before_space: &mut bool) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&emsp;"),
            '\n' => out.push_str("<br>"),
            '\r' => {}
            ' ' if *before_space => out.push_str("&nbsp;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
        *before_space = c == ' ';
    }
}

/// `value` as the text of an attribute in double quotes.
fn push_attr(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}
