// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A copy in the text of a message writes HTML beside its plain text, so that a signature (or a
//! message, or a document) it is pasted into keeps the look: bold, colours, sizes, links.
//!
//! The people and addresses are invented.

use mailcraft_html::{BlockKind, parse_text};

use super::{html_message, in_frame, lay_out};
use crate::reading::copy_html::{copied_html, lone_picture};
use crate::reading::layout::Laid;
use crate::reading::select::{Point, copied};

fn laid(ctx: &egui::Context, html: &str) -> Laid {
    lay_out(ctx, &html_message(0, ("Avery Quinn", "avery@lumen.example"), "Signature", html), 600.0)
}

/// What a copy of all of `html` writes as HTML, and as text.
fn copy_all(html: &str) -> (Option<String>, String) {
    in_frame(false, |ctx| {
        let laid = laid(ctx, html);
        (copied_html(&laid, Point::START, Point::END), copied(&laid, Point::START, Point::END))
    })
}

const SIGNATURE: &str = "<p><b style=\"color:#1F6FEB\">Avery Quinn</b><br><i>Design lead</i> at <a href=\"https://lumen.example/studio\">Lumen Studio</a></p>\
     <p style=\"font-size:12px;font-family:Georgia,'Times New Roman',serif\">Tel +39 02 0000 000</p>";

#[test]
fn a_copy_keeps_the_look_the_message_gave_the_text() {
    let (html, text) = copy_all(SIGNATURE);
    let html = html.expect("a text with a look has HTML");
    assert!(text.starts_with("Avery Quinn") && text.contains("Lumen Studio") && text.contains("Tel +39"), "{text:?}");
    for want in [
        "color:#1f6feb;",
        "font-weight:bold;",
        "font-style:italic;",
        "<a href=\"https://lumen.example/studio\">",
        "font-size:12px;",
        "font-family:georgia,'times new roman',serif;",
        "Avery Quinn",
        "Tel +39 02 0000 000",
    ] {
        assert!(html.contains(want), "{want}: {html}");
    }
    // The colour is the message's own, not the one the pane draws it in.
    assert!(!html.contains("color:#ffffff") && !html.contains("rgba"), "{html}");
}

#[test]
fn what_is_pasted_back_is_read_with_the_same_look() {
    let (html, _) = copy_all(SIGNATURE);
    let blocks = parse_text(&html.unwrap());
    let spans: Vec<&mailcraft_html::Span> = blocks.iter().flat_map(|b| &b.spans).collect();
    let avery = spans.iter().find(|s| s.text.contains("Avery Quinn")).expect("the name");
    assert!(avery.bold && avery.color == Some(mailcraft_html::Rgb(0x1f, 0x6f, 0xeb)), "{avery:?}");
    assert!(spans.iter().any(|s| s.italic && s.text.contains("Design lead")));
    assert!(spans.iter().any(|s| s.link.as_deref() == Some("https://lumen.example/studio") && s.text == "Lumen Studio"));
    assert!(blocks.iter().any(|b| matches!(b.kind, BlockKind::Paragraph) && b.spans.iter().any(|s| s.size == Some(12))), "{blocks:?}");
}

#[test]
fn a_selection_of_a_part_copies_that_part_with_its_look() {
    in_frame(false, |ctx| {
        let laid = laid(ctx, "<p>Hello <b style=\"color:#c00\">brave new</b> world</p>");
        // "brave" alone: from the 6th character to the 11th of the one text.
        let (lo, hi) = (Point { seg: 0, at: 6 }, Point { seg: 0, at: 11 });
        assert_eq!(copied(&laid, lo, hi), "brave");
        let html = copied_html(&laid, lo, hi).unwrap();
        assert!(html.contains(">brave</span>") && html.contains("color:#cc0000;") && !html.contains("Hello") && !html.contains("new"), "{html}");
        // Nothing selected, nothing written.
        assert_eq!(copied_html(&laid, lo, lo), None);
    });
}

#[test]
fn text_without_a_look_has_no_html_and_the_plain_text_says_it_all() {
    let (html, text) = copy_all("<p>Just words, no look at all.</p>");
    assert_eq!((html, text.as_str()), (None, "Just words, no look at all."));
}

#[test]
fn nothing_a_message_writes_can_run_in_what_is_copied() {
    let (html, text) = copy_all(
        "<p><b>a &lt;script&gt;alert(1)&lt;/script&gt; &amp; \"quoted\"</b> <a href=\"javascript:alert(1)\">click</a> \
         <a href='https://lumen.example/?a=1&amp;b=\"2'>fine</a> <a href=\"cid:logo\">logo</a></p>",
    );
    let html = html.expect("the bold has a look");
    assert!(text.contains("<script>alert(1)</script>"), "{text:?}");
    assert!(!html.contains("<script") && !html.contains("javascript") && !html.contains("cid:"), "{html}");
    assert!(html.contains("a &lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;quoted&quot;"), "{html}");
    // A link a message may have is kept, its address as an attribute, whatever it holds.
    assert!(html.contains("<a href=\"https://lumen.example/?a=1&amp;b=&quot;2\">"), "{html}");
    // The words of the links that were not kept are still there.
    assert!(html.contains("click") && html.contains("logo"), "{html}");
}

#[test]
fn a_run_of_spaces_a_tab_and_the_lines_between_paragraphs_are_kept() {
    let (html, _) = copy_all("<p><b>one</b></p><p>two</p><pre><b>a  b\tc</b></pre>");
    let html = html.unwrap();
    // A line between the paragraphs.
    assert!(html.contains("one</span><br>"), "{html}");
    // Preformatted text keeps its spaces and its tab.
    assert!(html.contains("a &nbsp;b&emsp;c"), "{html}");
}

#[test]
fn a_run_of_spaces_across_two_spans_is_kept() {
    // "a" and a space in bold, then a space and "b" in italics: the second space is a hard one.
    let (html, _) = copy_all("<pre><b>a </b><i> b</i></pre>");
    let html = html.unwrap();
    assert!(html.contains("a </span><span style=\"font-style:italic;\">&nbsp;b"), "{html}");
}

/// A small picture that really decodes, as PNG.
fn small_png() -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

#[test]
fn a_picture_that_is_shown_is_copied_with_its_bytes_its_width_and_its_description() {
    let png = small_png();
    let html = format!(
        "<p><img src=\"data:image/png;base64,{}\" width=48 height=48 alt=\"Lumen logo\"></p><p><b>Avery Quinn</b></p><p>Lumen Studio</p>",
        crate::files::base64_lite::encode(&png)
    );
    let (copy, text) = copy_all(&html);
    let copy = copy.expect("a picture is more than the text says");
    assert!(text.contains("Avery Quinn") && !text.contains("data:"), "{text:?}");
    let src = format!("<img src=\"data:image/png;base64,{}\"", crate::files::base64_lite::encode(&png));
    assert!(copy.starts_with(&src) && copy.contains("alt=\"Lumen logo\"") && copy.contains("width=\""), "{copy}");
    // The picture, a line, then the name in bold.
    assert!(copy.contains("><br><span style=\"font-weight:bold;\">Avery Quinn</span>"), "{copy}");
    // What it is pasted into reads the same picture back.
    let blocks = mailcraft_html::parse(&copy);
    let read = blocks.iter().find_map(|b| match &b.kind {
        BlockKind::Image { data: Some(data), .. } => Some(data.0.to_vec()),
        _ => None,
    });
    assert_eq!(read.as_deref(), Some(png.as_slice()), "{blocks:?}");
}

/// What a copy of all of `html` is as a lone picture, beside the plain text it has.
fn copy_all_as_picture(html: &str) -> (Option<Vec<u8>>, String) {
    in_frame(false, |ctx| {
        let laid = laid(ctx, html);
        (lone_picture(&laid, Point::START, Point::END).map(|data| data.to_vec()), copied(&laid, Point::START, Point::END))
    })
}

#[test]
fn a_selection_that_is_one_picture_has_no_text_and_is_that_picture() {
    let png = small_png();
    let html = format!("<p><img src=\"data:image/png;base64,{}\" width=48 height=48 alt=\"\"></p>", crate::files::base64_lite::encode(&png));
    let (picture, text) = copy_all_as_picture(&html);
    // The plain text of it is nothing, which is why a copy of it used to put nothing on the clipboard.
    assert_eq!(text.trim(), "");
    assert_eq!(picture.as_deref(), Some(png.as_slice()));
}

#[test]
fn a_picture_with_words_beside_it_or_a_second_picture_is_not_a_lone_picture() {
    let png = crate::files::base64_lite::encode(&small_png());
    let img = format!("<img src=\"data:image/png;base64,{png}\" width=48 height=48 alt=\"\">");
    // Words and a picture: the picture is found, but the copy has words, so a copy is the text with
    // its picture as HTML (`select::copy` takes a picture alone only when there are no words).
    let (_, text) = copy_all_as_picture(&format!("<p>{img}</p><p>Avery Quinn</p>"));
    assert!(text.contains("Avery Quinn"), "{text:?}");
    // Two pictures are two, not one.
    assert!(copy_all_as_picture(&format!("<p>{img}</p><p>{img}</p>")).0.is_none());
    // A picture that is none by its own bytes, and no picture at all.
    let junk = crate::files::base64_lite::encode(b"<html>not a picture</html>");
    assert!(copy_all_as_picture(&format!("<p><img src=\"data:image/png;base64,{junk}\" alt=\"x\"></p>")).0.is_none());
    assert!(copy_all_as_picture("<p>Avery Quinn</p>").0.is_none());
}

#[test]
fn a_picture_that_is_not_one_or_is_not_the_messages_own_is_not_copied() {
    let junk = crate::files::base64_lite::encode(b"<html>not a picture</html>");
    let (copy, _) = copy_all(&format!("<p><img src=\"data:image/png;base64,{junk}\" alt=\"x\"></p><p><b>Name</b></p>"));
    assert!(copy.is_some_and(|c| !c.contains("<img")), "a placeholder is not a picture");
    // A picture on the web is not shown unless the owner asked for it, and a copy never fetches it.
    let (copy, _) = copy_all("<p><img src=\"https://pics.example/logo.png\" alt=\"Logo\"></p><p><b>Name</b></p>");
    assert!(copy.is_some_and(|c| !c.contains("<img") && !c.contains("pics.example")));
}

#[test]
fn hostile_markup_never_panics_a_copy() {
    for html in [
        "",
        "<p></p>",
        "<b></b>",
        "<font face=\"a,b,,,,,,,,,,,,c d e f\" size=7 color=red>x</font>",
        "<span style=\"font-family:'a;b\\\"c'\">x</span><b>y",
        &"<b>x</b>".repeat(500),
        "<table><tr><td><b>a</b></td><td><i>b</i></td></tr></table>",
        "<ul><li><b>one</b><li>two</ul>",
    ] {
        let (h, t) = copy_all(html);
        assert!(h.as_ref().is_none_or(|h| h.len() <= (2 << 20)), "{html:?}");
        let _ = t;
    }
}

#[test]
fn a_described_picture_that_is_not_shown_is_copied_as_its_words_in_the_html_too() {
    let (copy, text) = copy_all("<p><b>Name</b></p><p><img src=\"https://pics.example/logo.png\" alt=\"Lumen logo\"></p><p>Studio</p>");
    assert!(text.contains("Lumen logo"), "{text:?}");
    let copy = copy.expect("bold is a look");
    assert!(copy.contains("Lumen logo") && !copy.contains("<img") && copy.contains("Studio"), "{copy}");
}

#[test]
fn a_selection_of_only_a_picture_has_html_and_no_text() {
    let png = small_png();
    let html = format!("<p><img src=\"data:image/png;base64,{}\" width=48 alt=\"\"></p>", crate::files::base64_lite::encode(&png));
    let (copy, text) = copy_all(&html);
    assert!(text.trim().is_empty(), "{text:?}");
    assert!(copy.is_some_and(|c| c.starts_with("<img src=\"data:image/png")), "the picture alone can be copied");
}

#[test]
fn a_copy_keeps_superscript_and_subscript() {
    let (html, text) = copy_all("<p>the 5<sup>th</sup> and H<sub>2</sub>O</p>");
    assert_eq!(text, "the 5th and H2O");
    let html = html.expect("a raised text is a look");
    assert!(html.contains("vertical-align:super;") && html.contains("vertical-align:sub;"), "{html}");
    let rises: Vec<i8> = parse_text(&html).iter().flat_map(|b| &b.spans).map(|s| s.rise).collect();
    assert_eq!(rises, [0, 33, 0, -20, 0]);
}
