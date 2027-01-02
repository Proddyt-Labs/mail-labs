// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use mailcraft_model::rich::{
    Align, Built, Font, Format, ListKind, MAX_LEVEL, MAX_SIZE, MIN_SIZE, Paragraph, RichText, Run, Style, safe_color, safe_link,
};
use mailcraft_model::signature::{Layout, MAX_WIDTH, Signature};
use proptest::prelude::*;

use super::*;

#[test]
fn html_signature_parts_keep_only_visible_raster_images_and_strip_active_content() {
    let png = "data:image/png;base64,iVBORw0KGgo=";
    let html = format!(
        "<script>alert(1)</script><p style=\"color:#35559A\">Avery</p>\
         <img src=\"{png}\" width=\"179\" height=\"38\" onerror=\"alert(2)\">\
         <img src=\"{png}\" hidden><img src=\"{png}\" width=\"1\">\
         <img src=\"data:image/svg+xml;base64,PHN2Zy8+\">\
         <img src=\"data:image/png;base64,bm90IGEgcGljdHVyZQ==\">\
         <img src=\"file:///signature.png\"><img src=\"signature.png\">"
    );
    let (html, pictures) = html_signature_parts(&html, &|n| format!("sig-{n}.html@example.invalid"));
    assert_eq!(pictures.len(), 1);
    assert!(pictures[0].inline);
    assert_eq!(pictures[0].data.as_slice(), b"\x89PNG\r\n\x1a\n");
    assert_eq!(pictures[0].mime, "image/png");
    assert!(html.contains("src=\"cid:sig-1.html@example.invalid\""));
    assert!(html.contains("color:#35559A") && html.contains("width=\"179\"") && html.contains("height=\"38\""));
    for gone in ["data:", "script", "alert", "onerror", "file:", "signature.png"] {
        assert!(!html.contains(gone), "{gone} in {html}");
    }
}

#[test]
fn html_signature_parts_drop_orphaned_pictures_and_obey_the_image_count_limit() {
    let image = "<img src=\"data:image/png;base64,iVBORw0KGgo=\">";
    let (html, pictures) = html_signature_parts(&format!("{image}<body><p>Avery</p></body>"), &|n| format!("p{n}"));
    assert!(pictures.is_empty(), "a picture discarded before body must not be attached: {html}");
    let (html, pictures) = html_signature_parts(&image.repeat(mailcraft_html::MAX_DATA_PICTURES + 1), &|n| format!("p{n}"));
    assert_eq!(pictures.len(), mailcraft_html::MAX_DATA_PICTURES);
    assert_eq!(html.matches("src=\"cid:").count(), pictures.len());
}

#[test]
fn html_signature_parts_detect_the_attachment_type_from_its_bytes() {
    // The address says PNG, but the bytes are a JPEG or WebP: the MIME part must say so.
    for (data, mime, extension) in [("/9j/4AAA", "image/jpeg", "jpg"), ("UklGRgAAAABXRUJQVlA4IA==", "image/webp", "webp")] {
        let (html, pictures) = html_signature_parts(&format!("<img src=\"data:image/png;base64,{data}\">"), &|_| "p1".into());
        assert_eq!(pictures.len(), 1, "{html}");
        assert_eq!(pictures[0].mime, mime);
        assert!(pictures[0].name.ends_with(extension));
    }
}

/// Every tag in `html` is one the set writes, with only the attributes it writes, and no `<`
/// stands alone in text. The whole check of "nothing outside the set".
fn assert_in_set(html: &str) {
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        let after = &rest[at..];
        let end = after.find('>').unwrap_or_else(|| panic!("an unclosed tag in {html:?}"));
        let tag = &after[..=end];
        let ok = matches!(
            tag,
            "<div>"
                | "<div style=\"text-align:center\">"
                | "<div style=\"text-align:right\">"
                | "</div>"
                | "<br>"
                | "<hr>"
                | "<li>"
                | "</li>"
                | "</ul>"
                | "</ol>"
                | "<b>"
                | "</b>"
                | "<i>"
                | "</i>"
                | "<u>"
                | "</u>"
                | "</span>"
                | "</a>"
        ) || tag == "<ul style=\"margin-top:0;margin-bottom:0\">"
            || tag == "<div style=\"margin-left:40px\">"
            || tag == "<ol style=\"margin-top:0;margin-bottom:0\">"
            || tag
                .strip_prefix("<span style=\"font-size:")
                .and_then(|t| t.strip_suffix("pt\">"))
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (MIN_SIZE..=MAX_SIZE).contains(&n))
            || tag
                .strip_prefix("<a href=\"")
                .and_then(|t| t.strip_suffix("\">"))
                .is_some_and(|url| !url.contains(['"', '<', '>']) && safe_link(&mailcraft_html::unescape(url)).is_some())
            || tag.strip_prefix("<span style=\"color:").and_then(|t| t.strip_suffix("\">")).is_some_and(|c| safe_color(c).as_deref() == Some(c))
            || tag.strip_prefix("<span style=\"font-family:").and_then(|t| t.strip_suffix("\">")).is_some_and(|f| {
                // A `font-family` as it comes out of a `Font`: the six's own lists, or the
                // families named here quoted where they need it, lower case, escaped.
                let un = mailcraft_html::unescape(f);
                Built::ALL.iter().any(|font| font.css() == un) || Font::parse(&un).is_some_and(|font| font.css() == un)
            })
            || is_cid_img(tag)
            || SIGNATURE_TABLE.contains(&tag);
        assert!(ok, "{tag:?} is outside the set in {html:?}");
        rest = &after[end + 1..];
    }
    assert!(!html.contains(['\0']));
}

/// The tags of a signature's picture-beside-text table.
const SIGNATURE_TABLE: [&str; 7] = [
    "<table cellpadding=\"0\" cellspacing=\"0\" border=\"0\">",
    "<tr>",
    "<td style=\"vertical-align:top;padding-right:12px\">",
    "<td style=\"vertical-align:top\">",
    "</td>",
    "</tr>",
    "</table>",
];

/// `<img src="cid:…" [width="n"] alt="…" style="border:0">`, nothing else in it.
fn is_cid_img(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix("<img src=\"cid:").and_then(|t| t.strip_suffix("\" style=\"border:0\">")) else { return false };
    let Some((cid, rest)) = rest.split_once('"') else { return false };
    let rest = match rest.strip_prefix(" width=\"") {
        Some(w) => match w.split_once('"') {
            Some((n, rest)) if n.parse::<u16>().is_ok_and(|n| (1..=MAX_WIDTH).contains(&n)) => rest,
            _ => return false,
        },
        None => rest,
    };
    let Some(alt) = rest.strip_prefix(" alt=\"") else { return false };
    !cid.is_empty() && !cid.contains(['<', '>', ' ']) && !alt.contains(['"', '<', '>'])
}

/// What any document read from HTML holds is within the set.
fn assert_clean(t: &RichText) {
    for p in t.paragraphs() {
        for r in &p.runs {
            assert!(!r.text.is_empty() && r.text.chars().all(|c| c == '\t' || !c.is_control()), "{r:?}");
            assert!(r.style.size.is_none_or(|n| (MIN_SIZE..=MAX_SIZE).contains(&n)), "{r:?}");
            assert!(r.style.link.as_deref().is_none_or(|l| safe_link(l).as_deref() == Some(l)), "{r:?}");
            assert!(r.style.color.as_deref().is_none_or(|c| safe_color(c).as_deref() == Some(c)), "{r:?}");
            assert!(r.picture.is_none(), "a picture came in from HTML: {r:?}");
        }
    }
}

fn styled(text: &str, style: Style) -> Run {
    Run::new(text, style)
}

fn aligned(text: &str, align: Align) -> Paragraph {
    Paragraph::new(vec![Run::plain(text)], ListKind::None).aligned(align)
}

fn aligns(t: &RichText) -> Vec<Align> {
    t.paragraphs().iter().map(|p| p.align).collect()
}

#[test]
fn the_set_is_written_as_html() {
    let t = RichText::from_paragraphs(vec![
        Paragraph::new(vec![Run::plain("Hi "), styled("Ada", Style { bold: true, ..Style::default() }), Run::plain(",")], ListKind::None),
        Paragraph::default(),
        Paragraph::new(vec![styled("one", Style { italic: true, underline: true, ..Style::default() })], ListKind::Bullet),
        Paragraph::new(vec![Run::plain("two")], ListKind::Bullet),
        Paragraph::new(vec![styled("big", Style { size: Some(18), ..Style::default() })], ListKind::Numbered),
        Paragraph::new(
            vec![styled("the <site> & \"more\"", Style { link: Some("https://example.org/?a=1&b=\"2\"".into()), ..Style::default() })],
            ListKind::None,
        ),
        aligned("in the middle", Align::Center),
    ]);
    let html = to_html(&t);
    assert_eq!(
        html,
        "<div>Hi <b>Ada</b>,</div>\r\n<div><br></div>\r\n\
         <ul style=\"margin-top:0;margin-bottom:0\"><li><i><u>one</u></i></li>\r\n<li>two</li>\r\n</ul>\
         <ol style=\"margin-top:0;margin-bottom:0\"><li><span style=\"font-size:18pt\">big</span></li>\r\n</ol>\
         <div><a href=\"https://example.org/?a=1&amp;b=&quot;2&quot;\">the &lt;site&gt; &amp; &quot;more&quot;</a></div>\r\n\
         <div style=\"text-align:center\">in the middle</div>\r\n"
    );
    assert_in_set(&html);
    assert_eq!(from_html(&html), t);
}

#[test]
fn white_space_is_kept_as_typed() {
    let t = RichText::from_plain("  two  spaces \tand a tab ");
    let html = to_html(&t);
    assert_eq!(html, "<div>&nbsp;&nbsp;two &nbsp;spaces &nbsp;&nbsp;&nbsp;&nbsp;and a tab&nbsp;</div>\r\n");
    // A tab comes back as spaces.
    assert_eq!(from_html(&html).text(), "  two  spaces     and a tab ");
}

#[test]
fn a_document_has_the_text_and_what_goes_below() {
    let t = RichText::from_plain("\n\nThanks!\n\n");
    let doc = document(&to_html(&t), Some("<div id=\"x\">quoted</div>"));
    assert!(doc.starts_with("<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"></head><body>\r\n<div><br></div>"));
    assert!(doc.ends_with("<div id=\"x\">quoted</div>\r\n</body></html>\r\n"));
    // Blank lines at the edges come back too.
    let own = document(&to_html(&t), None);
    assert_eq!(from_html(&own), t);
    assert_eq!(from_html(&document(&to_html(&RichText::from_plain("\n\n")), None)).text(), "\n\n");
    assert_eq!(from_html(""), RichText::new());
}

#[test]
fn pasted_html_is_reduced_to_the_set() {
    let pasted = r#"<html><head><style>p{color:red}</style><script>alert(1)</script></head><body>
        <h1 style="font-family:Comic Sans">Title</h1>
        <p style="color:#f00;text-align:center;font-size:40px">Big <s>struck</s> <code>code</code> <strong>strong</strong> <em>em</em></p>
        <img src="https://tracker.example/x.png" alt="pixel"><hr>
        <ol><li>first</li><li><a href="javascript:alert(1)">bad link</a> <a href="cid:logo">cid</a> <a href="mailto:ada@example.org">ok</a></li></ol>
        <table><tr><td>cell 1</td><td><ul><li>in a cell</li></ul></td></tr></table>
        <p>line<br>break</p>
        </body></html>"#;
    let t = from_html(pasted);
    assert_clean(&t);
    assert_eq!(t.text(), "Title\n\nBig struck code strong em\n\u{fffc}\n\nfirst\nbad link cid ok\n\ncell 1\nin a cell\n\nline\nbreak");
    let p = t.paragraphs();
    assert!(p[2].runs.iter().all(|r| r.style.size == Some(24)), "40px is shown at the most, 32px: 24pt");
    assert!(p[2].runs.iter().any(|r| r.style.bold && r.text == "strong"));
    assert_eq!(p[2].align, Align::Center);
    assert!(p[3].runs[0].rule, "the line stays one");
    assert_eq!(p[5].list, ListKind::Numbered);
    assert_eq!(p[6].runs.iter().filter_map(|r| r.style.link.as_deref()).collect::<Vec<_>>(), ["mailto:ada@example.org"]);
    assert_eq!(p[9].list, ListKind::Bullet);
    assert_eq!(p[11].list, ListKind::None);
    assert_in_set(&to_html(&t));
}

#[test]
fn alignment_is_read_from_a_style_or_an_align_attribute_and_justify_start_and_end_reduce_to_left_left_and_right() {
    let t = from_html(
        r#"<div style="text-align:center">a</div><div align="right">b</div><div style="text-align:justify">c</div>
        <div style="text-align:start">d</div><div style="text-align:end">e</div><div align=center>f</div><div>g</div>"#,
    );
    assert_eq!(t.text(), "a\nb\nc\nd\ne\nf\ng");
    assert_eq!(aligns(&t), [Align::Center, Align::Right, Align::Left, Align::Left, Align::Right, Align::Center, Align::Left]);
    assert_in_set(&to_html(&t));
}

#[test]
fn a_center_wrapper_or_a_centred_cell_aligns_the_paragraphs_inside_it_but_not_its_list_items() {
    let t = from_html(
        r#"<center><div>a</div><ul><li>b<ul><li>c</li></ul></li></ul></center>
        <table><tr><td align="center">d</td><td align="right"><div>e</div><ol><li>f</li></ol></td></tr></table>"#,
    );
    let read: Vec<(String, ListKind, Align)> = t.paragraphs().iter().filter(|p| !p.is_empty()).map(|p| (p.text(), p.list, p.align)).collect();
    assert_eq!(
        read,
        [
            ("a".to_string(), ListKind::None, Align::Center),
            ("b".to_string(), ListKind::Bullet, Align::Left),
            ("c".to_string(), ListKind::Bullet, Align::Left),
            ("d".to_string(), ListKind::None, Align::Center),
            ("e".to_string(), ListKind::None, Align::Right),
            ("f".to_string(), ListKind::Numbered, Align::Left),
        ]
    );
    // Written again, no list item is styled.
    let html = to_html(&t);
    assert!(!html.contains("<li style"), "{html}");
    assert_in_set(&html);
}

#[test]
fn the_further_paragraphs_of_a_list_item_in_a_centred_wrapper_are_left_too() {
    // A paragraph inside an item, and the text after a list inside one, are part of that item.
    let t = from_html(
        r#"<center><ul><li>first<div>second</div></li></ul></center>
        <div align="right"><ol><li>a<ul><li>b</li></ul>c</li></ol></div>"#,
    );
    let read: Vec<(String, ListKind, Align)> = t.paragraphs().iter().filter(|p| !p.is_empty()).map(|p| (p.text(), p.list, p.align)).collect();
    assert_eq!(
        read,
        [
            ("first".to_string(), ListKind::Bullet, Align::Left),
            ("second".to_string(), ListKind::None, Align::Left),
            ("a".to_string(), ListKind::Numbered, Align::Left),
            ("b".to_string(), ListKind::Bullet, Align::Left),
            ("c".to_string(), ListKind::None, Align::Left),
        ]
    );
    // Written again, nothing is aligned.
    let html = to_html(&t);
    assert!(!html.contains("text-align"), "{html}");
    assert_in_set(&html);
}

#[test]
fn a_heading_or_preformatted_text_inside_a_list_item_in_a_centred_wrapper_is_left_too() {
    // They look like a heading and preformatted text, but they are part of the item all the same,
    // and so is a paragraph in a table inside one.
    let t = from_html(
        r#"<center><ul><li>first<pre>second</pre></li><li>third<h2>fourth</h2></li>
        <li>fifth<table><tr><td>sixth</td><td>seventh</td></tr></table></li></ul></center>"#,
    );
    let read: Vec<(String, Align)> = t.paragraphs().iter().filter(|p| !p.is_empty()).map(|p| (p.text(), p.align)).collect();
    let left = |s: &str| (s.to_string(), Align::Left);
    assert_eq!(read, [left("first"), left("second"), left("third"), left("fourth"), left("fifth"), left("sixth"), left("seventh")]);
    // Written again, nothing is aligned.
    let html = to_html(&t);
    assert!(!html.contains("text-align"), "{html}");
    assert_in_set(&html);
}

#[test]
fn an_empty_paragraph_is_written_bare_whatever_its_alignment_so_a_blank_lines_alignment_is_not_kept_by_a_draft() {
    let t = RichText::from_paragraphs(vec![
        aligned("", Align::Center),
        aligned("Avery", Align::Center),
        aligned("", Align::Right),
        aligned("Lumen", Align::Right),
        aligned("", Align::Center),
    ]);
    let html = to_html(&t);
    assert_eq!(
        html,
        "<div><br></div>\r\n<div style=\"text-align:center\">Avery</div>\r\n<div><br></div>\r\n<div style=\"text-align:right\">Lumen</div>\r\n<div><br></div>\r\n"
    );
    // The blank lines come back, left; the lines with text as they were.
    let back = from_html(&document(&to_html(&t), None));
    assert_eq!(back.text(), "\nAvery\n\nLumen\n");
    assert_eq!(aligns(&back), [Align::Left, Align::Center, Align::Left, Align::Right, Align::Left]);
}

#[test]
fn sizes_survive_the_trip_in_points() {
    for pt in MIN_SIZE..=24 {
        let mut t = RichText::from_plain("x");
        t.format(0, 1, &Format::Size(Some(pt))).unwrap();
        assert_eq!(from_html(&to_html(&t)), t, "{pt}");
    }
    assert_eq!(px_to_points(10), MIN_SIZE);
    assert_eq!(px_to_points(255), MAX_SIZE);
}

#[test]
fn nested_lists_are_lists_in_items_and_come_back_at_their_levels() {
    let item = |text: &str, list, level| Paragraph::new(vec![Run::plain(text)], list).at_level(level);
    let t = RichText::from_paragraphs(vec![
        item("a", ListKind::Numbered, 0),
        item("a1", ListKind::Bullet, 1),
        item("deep", ListKind::Bullet, 3),
        item("b", ListKind::Numbered, 0),
        item("end", ListKind::None, 0),
    ]);
    let html = to_html(&t);
    let ol = "<ol style=\"margin-top:0;margin-bottom:0\">";
    let ul = "<ul style=\"margin-top:0;margin-bottom:0\">";
    assert_eq!(html, format!("{ol}<li>a\r\n{ul}<li>a1\r\n{ul}{ul}<li>deep</li>\r\n</ul></ul></li></ul></li><li>b</li>\r\n</ol><div>end</div>\r\n"));
    assert_in_set(&html);
    assert_eq!(from_html(&document(&to_html(&t), None)), t);
    // What Outlook, Word and the web's editors paste: lists in items, a level per list, as deep
    // as the model goes.
    let pasted = from_html(
        "<ul><li>one<ul><li>two<ol><li>three<ul><ul><ul><ul><ul><ul><ul><li>far</li></ul></ul></ul></ul></ul></ul></ul></li></ol></li></ul></li></ul>",
    );
    let levels: Vec<(ListKind, u8)> = pasted.paragraphs().iter().map(|p| (p.list, p.level)).collect();
    assert_eq!(levels, [(ListKind::Bullet, 0), (ListKind::Bullet, 1), (ListKind::Numbered, 2), (ListKind::Bullet, MAX_LEVEL)]);
}

/// An indented ordinary paragraph is written with a left margin of 40 pixels a level, as Outlook
/// on the web and Gmail write Increase Indent, and comes back at its level (#1658). A little
/// padding round pasted text isn't an indent; Outlook's half inch a level is.
#[test]
fn an_indented_paragraph_is_a_left_margin_and_comes_back_at_its_level() {
    let para = |text: &str, level| Paragraph::new(vec![Run::plain(text)], ListKind::None).at_level(level);
    let t = RichText::from_paragraphs(vec![para("in", 1), para("further", 2), para("deepest", MAX_LEVEL), para("back", 0)]);
    let html = to_html(&t);
    let step = "<div style=\"margin-left:40px\">";
    assert!(html.starts_with(&format!("{step}<div>in</div></div>\r\n{step}{step}<div>further</div></div></div>\r\n")), "{html}");
    assert!(html.ends_with("<div>back</div>\r\n"), "{html}");
    assert_in_set(&html);
    assert_eq!(from_html(&document(&to_html(&t), None)), t);
    let levels = |html: &str| from_html(html).paragraphs().iter().map(|p| p.level).collect::<Vec<_>>();
    assert_eq!(levels("<div style=\"padding-left:12px\">a</div><div style=\"margin-left:.5in\">b</div>"), [0, 1]);
}

/// An indented paragraph that is centred or right is written in its margins with `text-align`
/// on its own `<div>`, and comes back with both (#580, #1658).
#[test]
fn an_indented_aligned_paragraph_keeps_its_indent_and_its_alignment() {
    let t = RichText::from_paragraphs(vec![
        aligned("in", Align::Center).at_level(1),
        aligned("further", Align::Right).at_level(2),
        aligned("back", Align::Left),
    ]);
    let html = to_html(&t);
    let step = "<div style=\"margin-left:40px\">";
    assert!(
        html.starts_with(&format!(
            "{step}<div style=\"text-align:center\">in</div></div>\r\n{step}{step}<div style=\"text-align:right\">further</div></div></div>\r\n"
        )),
        "{html}"
    );
    assert_in_set(&html);
    assert_eq!(from_html(&document(&to_html(&t), None)), t);
    let back = from_html("<div style=\"margin-left:40px\"><div style=\"margin-left:40px;text-align:right\">a</div></div>");
    assert_eq!(back.paragraphs().iter().map(|p| (p.level, p.align)).collect::<Vec<_>>(), [(2, Align::Right)]);
}

fn arb_style() -> impl Strategy<Value = Style> {
    (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        proptest::option::of(any::<u8>()),
        proptest::option::of(prop_oneof![
            Just("https://example.org/a?b=c&d=\"e\"".to_string()),
            Just("mailto:ada@example.org".to_string()),
            Just("javascript:alert(1)".to_string()),
            "\\PC{0,20}",
        ]),
    )
        .prop_map(|(bold, italic, underline, size, link)| Style { bold, italic, underline, size, link, ..Style::default() })
        .prop_flat_map(|s| {
            (
                Just(s),
                proptest::option::of(prop_oneof![Just("#1f6feb".to_string()), Just("red".to_string()), "\\PC{0,8}"]),
                proptest::option::of(prop_oneof![Just("Fira Code".to_string()), Just("Noto Sans".to_string()), Just("Trebuchet MS".to_string())]),
            )
                .prop_map(|(s, color, font)| Style { color, font: font.as_deref().and_then(Font::parse), ..s })
        })
}

fn arb_text() -> impl Strategy<Value = RichText> {
    proptest::collection::vec((proptest::collection::vec(("\\PC{0,12}", arb_style()), 0..4), 0u8..3, any::<u8>(), 0usize..3), 1..8).prop_map(|ps| {
        RichText::from_paragraphs(
            ps.into_iter()
                .map(|(runs, list, level, align)| {
                    Paragraph::new(
                        runs.into_iter().map(|(t, s)| Run::new(t, s)).collect(),
                        [ListKind::None, ListKind::Bullet, ListKind::Numbered][list as usize],
                    )
                    .at_level(level)
                    .aligned([Align::Left, Align::Center, Align::Right][align])
                })
                .collect(),
        )
    })
}

/// Documents the HTML form can carry exactly: words separated by one space, sizes up to 24pt,
/// list items with text, and paragraphs with text indented and aligned any way (a blank line is
/// at the margin and left).
fn arb_exact() -> impl Strategy<Value = RichText> {
    let style = (
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        proptest::option::of(MIN_SIZE..=24u8),
        proptest::option::of(Just("https://example.org/x".to_string())),
    )
        .prop_map(|(bold, italic, underline, size, link)| Style { bold, italic, underline, size, link, ..Style::default() })
        .prop_flat_map(|s| (Just(s), proptest::option::of(Just("#1f6feb".to_string()))).prop_map(|(s, color)| Style { color, ..s }));
    let paragraph = (proptest::collection::vec(("[a-zA-Z0-9&<>\"'é]{1,6}", style), 0..4), 0u8..3, 0..=MAX_LEVEL, 0usize..3).prop_map(
        |(runs, list, level, align)| {
            let runs: Vec<Run> = runs.into_iter().enumerate().map(|(i, (t, s))| Run::new(if i == 0 { t } else { format!(" {t}") }, s)).collect();
            // A blank line is a blank line in HTML: no list, no indent (#1658) and left.
            let (list, level, align) = if runs.is_empty() {
                (ListKind::None, 0, Align::Left)
            } else {
                ([ListKind::None, ListKind::Bullet, ListKind::Numbered][list as usize], level, [Align::Left, Align::Center, Align::Right][align])
            };
            Paragraph::new(runs, list).at_level(level).aligned(align)
        },
    );
    proptest::collection::vec(paragraph, 1..8).prop_map(|ps| RichText::from_paragraphs(at_most_three_blank_lines(ps)))
}

/// `crates/html` keeps at most 3 blank lines between blocks (`MAX_SPACE`, a bound against
/// hostile mail), so a longer run between two lines of text comes back as 3.
// ponytail: 4+ blank lines inside a draft reopen as 3; carry the count in the HTML if anyone minds.
fn at_most_three_blank_lines(ps: Vec<Paragraph>) -> Vec<Paragraph> {
    let first = ps.iter().position(|p| !p.runs.is_empty());
    let last = ps.iter().rposition(|p| !p.runs.is_empty());
    let mut blank = 0;
    let mut out = Vec::new();
    for (i, p) in ps.into_iter().enumerate() {
        let inside = first.is_some_and(|f| i > f) && last.is_some_and(|l| i < l);
        blank = if p.runs.is_empty() { blank + 1 } else { 0 };
        if !(inside && blank > 3) {
            out.push(p);
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Whatever is pasted, what comes of it is within the set, and so is its HTML.
    #[test]
    fn pasted_html_never_escapes_the_set(html in "(<(/?)(b|i|u|s|a|p|div|ul|ol|li|table|tr|td|span|font|img|script|style|br|h1|pre|blockquote)( href=\"(javascript:x|https://example.org|cid:y|mailto:a@b.example|data:,x)\"| style=\"(font-size:[0-9]{1,3}(px|pt)|color:red|margin:0)\"| src=\"https://example.org/p.png\")?>|[a-z &;<>\"\u{a0}\\x00\\r\\n\\t]{0,8}|&nbsp;|&#0;|&lt;script&gt;){0,40}") {
        let t = from_html(&html);
        assert_clean(&t);
        assert_in_set(&to_html(&t));
        assert_in_set(&document(&to_html(&t), None).replace("<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"></head><body>", "").replace("</body></html>", ""));
    }

    /// Bytes that aren't HTML at all, too.
    #[test]
    fn any_text_pasted_as_html_stays_in_the_set(html in "\\PC{0,200}") {
        let t = from_html(&html);
        assert_clean(&t);
        assert_in_set(&to_html(&t));
    }

    /// Whatever the owner wrote, the HTML that goes out holds only the set.
    #[test]
    fn any_text_is_written_within_the_set(t in arb_text()) {
        assert_in_set(&to_html(&t));
    }

    /// What is written comes back as it was.
    #[test]
    fn the_set_survives_the_trip(t in arb_exact()) {
        prop_assert_eq!(from_html(&document(&to_html(&t), None)), t);
    }

    /// However hostile the text and the subject, a message written from them has no header
    /// line that isn't a header, and no NUL or bare CR or LF anywhere in its header.
    #[test]
    fn a_message_from_any_text_keeps_its_headers(t in arb_text(), subject in "\\PC{0,40}|[\\r\\n\\x00a-z:]{0,20}") {
        let m = mailcraft_model::Message {
            subject,
            from: mailcraft_model::Address::new("Ada", "ada@example.org"),
            to: vec![mailcraft_model::Address::new("Bob\r\nBcc: x@example.org", "bob@example.org")],
            body: mailcraft_model::Body { text: t.to_plain(), html: Some(document(&to_html(&t), None)) },
            ..Default::default()
        };
        let bytes = crate::write(&m, &crate::WriteOptions::default());
        let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(bytes.len());
        let head = &bytes[..end];
        prop_assert!(!head.contains(&0));
        for (i, line) in head.split(|b| *b == b'\n').enumerate() {
            prop_assert!(line.ends_with(b"\r") || i == head.split(|b| *b == b'\n').count() - 1, "a bare LF");
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            prop_assert!(!line.contains(&b'\r'), "a bare CR");
            let folded = line.first().is_some_and(|b| *b == b' ' || *b == b'\t');
            let field = line.iter().position(|b| *b == b':').is_some_and(|c| c > 0 && line[..c].iter().all(|b| b.is_ascii_graphic()));
            prop_assert!(folded || field, "not a header line: {:?}", String::from_utf8_lossy(line));
            let name = String::from_utf8_lossy(line).to_ascii_lowercase();
            prop_assert!(!name.starts_with("bcc:"), "an injected field");
        }
        // And the body comes back as it was sent.
        let back = crate::parse(&bytes);
        prop_assert_eq!(back.body.html.as_deref().map(from_html), Some(from_html(&document(&to_html(&t), None))));
    }
}

/// A PNG's signature and a few bytes.
fn png() -> Vec<u8> {
    b"\x89PNG\r\n\x1a\nIHDR".to_vec()
}

fn logo_signature(layout: Layout) -> Signature {
    let mut sig = Signature::plain_text("Work", "Avery Quinn\nLumen Studio");
    let mut body = sig.body().clone();
    body.format(0, 11, &Format::Color(Some("#1f6feb".into()))).unwrap();
    body.format(0, 11, &Format::Font(Some(Built::Georgia.font()))).unwrap();
    body.set_align(12, 12, Align::Right).unwrap();
    sig.set_body(body).unwrap();
    let id = sig.add_picture("lumen-logo.png", png(), Some("Lumen \"Studio\" <logo>"), Some(0)).unwrap();
    sig.set_picture(id, Some(Some(120)), None).unwrap();
    sig.layout = layout;
    sig
}

#[test]
fn a_signature_is_written_with_its_colours_fonts_and_pictures() {
    let cid = |p: &mailcraft_model::signature::Picture| format!("sig-{}@mailcraft.invalid", p.id);
    let inline = signature_html(&logo_signature(Layout::Inline), &cid);
    assert!(
        inline.starts_with(
            "<div><img src=\"cid:sig-1@mailcraft.invalid\" width=\"120\" alt=\"Lumen &quot;Studio&quot; &lt;logo&gt;\" style=\"border:0\">"
        ),
        "{inline}"
    );
    assert!(inline.contains("<span style=\"color:#1f6feb\"><span style=\"font-family:Georgia, serif\">Avery Quinn</span></span>"), "{inline}");
    assert!(inline.contains("<div style=\"text-align:right\">Lumen Studio</div>\r\n"), "{inline}");
    assert_in_set(&inline);
    let left = signature_html(&logo_signature(Layout::PictureLeft), &cid);
    assert!(
        left.starts_with(
            "<table cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td style=\"vertical-align:top;padding-right:12px\"><img src=\"cid:sig-1@"
        ),
        "{left}"
    );
    assert_eq!(left.matches("<img").count(), 1);
    // A line aligned right is so inside the text's cell.
    assert!(left.contains("<div style=\"text-align:right\">Lumen Studio</div>\r\n</td>"), "{left}");
    assert_in_set(&left);
    let above = signature_html(&logo_signature(Layout::PictureAbove), &cid);
    assert!(above.starts_with("<div><img") && !above.contains("<table"), "{above}");
    assert_in_set(&above);
    // What a reader gets back is the words in their colour, and no picture.
    let back = from_html(&left);
    assert_eq!(back.text(), "Avery Quinn\nLumen Studio");
    assert_eq!(back.style_at(3).color.as_deref(), Some("#1f6feb"));
    assert_eq!(aligns(&back), [Align::Left, Align::Right]);
}

#[test]
fn a_picture_above_the_signature_is_aligned_as_its_paragraph_was() {
    let cid = |p: &mailcraft_model::signature::Picture| format!("sig-{}@mailcraft.invalid", p.id);
    let mut sig = logo_signature(Layout::PictureAbove);
    let mut body = sig.body().clone();
    body.set_align(0, 0, Align::Center).unwrap();
    sig.set_body(body).unwrap();
    let above = signature_html(&sig, &cid);
    assert!(above.starts_with("<div style=\"text-align:center\"><img src=\"cid:sig-1@mailcraft.invalid\""), "{above}");
    assert!(above.contains("</div>\r\n<div style=\"text-align:center\"><span style=\"color:#1f6feb\">"), "{above}");
    assert_in_set(&above);
}

#[test]
fn a_logo_standing_twice_goes_out_beside_the_text_and_once_in_it() {
    let logo =
        Picture { id: 1, name: "logo.png".into(), mime: "image/png".into(), data: std::sync::Arc::new(png()), width: None, alt: "Lumen".into() };
    let body = RichText::from_paragraphs(vec![
        Paragraph::new(vec![Run::picture(1, Style::default()), Run::plain("Avery Quinn")], ListKind::None),
        Paragraph::new(vec![Run::plain("Lumen Studio"), Run::picture(1, Style::default())], ListKind::None),
    ]);
    let sig = Signature::assemble("Work", body, &[logo], Layout::PictureLeft);
    let left = signature_html(&sig, &|p| format!("sig-{}@mailcraft.invalid", p.id));
    // Once on the left, and once where it stood the second time; the first time it is the lead.
    assert_eq!(left.matches("<img").count(), 2, "{left}");
    assert!(left.contains("<div>Lumen Studio<img src=\"cid:sig-1@mailcraft.invalid\""), "{left}");
    assert!(left.contains("<div>Avery Quinn</div>"), "{left}");
    assert_in_set(&left);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    /// Whatever a signature holds, and however its pictures are named, its HTML is within the set.
    #[test]
    fn any_signature_is_written_within_the_set(t in arb_text(), pictures in 0usize..4, layout in 0usize..3, cid in "\\PC{0,12}", alt in "\\PC{0,12}", width in proptest::option::of(any::<u16>())) {
        let mut sig = Signature::plain_text("S", "");
        sig.set_body(t).unwrap();
        for n in 0..pictures {
            let id = sig.add_picture("p.png", png(), Some(&alt), Some(n * 3)).unwrap();
            sig.set_picture(id, Some(width), None).unwrap();
        }
        sig.layout = [Layout::Inline, Layout::PictureLeft, Layout::PictureAbove][layout];
        let html = signature_html(&sig, &|p| format!("{cid}{}", p.id));
        assert_in_set(&html);
        prop_assert!(html.matches("<img").count() <= pictures);
    }
}

/// A message's text with pictures in it, as a draft reads it back.
#[test]
fn pictures_of_a_draft_come_back_in_their_places() {
    let pic = |id: u32, width: Option<u16>, alt: &str| {
        let mut p = Picture { id, mime: "image/png".into(), width, alt: alt.into(), ..Default::default() };
        p.data = std::sync::Arc::new(png());
        p
    };
    let (a, b) = (pic(1 << 20, Some(120), "A \"quoted\" <alt> & more"), pic((1 << 20) + 1, None, ""));
    let mut text = RichText::from_plain("one two\nthree");
    text.insert_rich(4, &RichText::from_paragraphs(vec![Paragraph::new(vec![Run::picture(a.id, Style::default())], Default::default())])).unwrap();
    let end = text.len();
    text.insert_rich(end, &RichText::from_paragraphs(vec![Paragraph::new(vec![Run::picture(b.id, Style::default())], Default::default())])).unwrap();
    let html = to_html_with(&text, &|id| [&a, &b].into_iter().find(|p| p.id == id).map(|p| Img::of(p, format!("pic-{}.x@mailcraft.invalid", p.id))));
    let mut seen = Vec::new();
    let back = from_html_with_pictures(&html, &mut |img| {
        seen.push(img.clone());
        img.cid.strip_prefix("pic-")?.split('.').next()?.parse().ok()
    });
    assert_eq!(back.pictures(), vec![a.id, b.id], "{html}");
    assert_eq!(back.text(), text.text());
    assert_eq!(seen[0].width, Some(120));
    assert_eq!(seen[0].alt, "A \"quoted\" <alt> & more");
    assert_eq!(seen[1].width, None);
    // Without a claim a picture is left out, as ever.
    assert!(from_html_with_pictures(&html, &mut |_| None).pictures().is_empty());
    assert!(from_html(&html).pictures().is_empty());
}

#[test]
fn a_cid_src_is_read_with_its_character_references_decoded() {
    let html = "<img src=\"cid:a&amp;b\" alt=\"A &amp; B\">";
    let mut seen = None;
    let _ = from_quote_with_pictures(html, &mut |img| {
        seen = Some(img.clone());
        None
    });
    let img = seen.expect("the cid picture");
    assert_eq!(img.cid, "a&b");
    assert_eq!(img.alt, "A & B");
}

#[test]
fn only_pictures_claimed_and_never_a_stray_object_character() {
    let html = format!(
        "<div>a{}b<img src=\"https://x.example/p.png\">c<IMG SRC='CID:q@x' width=5>d<imgx src=\"cid:q@x\"></div>",
        mailcraft_model::rich::OBJECT
    );
    let back = from_html_with_pictures(&html, &mut |img| (img.cid == "q@x").then_some(7));
    assert_eq!(back.pictures(), vec![7]);
    assert!(!back.text().replace(mailcraft_model::rich::OBJECT, "").contains(mailcraft_model::rich::OBJECT));
    assert_eq!(back.text().chars().filter(|c| *c == mailcraft_model::rich::OBJECT).count(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Whatever the HTML is, reading it for pictures does not panic and holds only claimed ones.
    #[test]
    fn any_html_reads_for_pictures(html in "(<img [a-z=\"' /:@0-9.>-]{0,30}|\\PC{0,20}){0,12}") {
        let back = from_html_with_pictures(&html, &mut |img| (img.cid.len() % 2 == 0).then_some(img.cid.len() as u32));
        prop_assert!(back.pictures().iter().all(|id| id % 2 == 0));
    }
}

#[test]
fn only_the_owners_own_draft_keeps_a_link_a_reader_would_not_follow() {
    let html = "<div>see <a href=\"ms-settings:network-vpn\">this</a> and <a href=\"java&#9;script:x\">that</a></div>";
    let links = |t: &RichText| t.paragraphs().iter().flat_map(|p| p.runs.iter()).filter_map(|r| r.style.link.clone()).collect::<Vec<_>>();
    assert!(links(&super::from_html(html)).is_empty());
    assert_eq!(links(&super::from_html_with_pictures(html, &mut |_| None)), vec!["ms-settings:network-vpn".to_string()]);
}

#[test]
fn a_family_installed_here_is_written_and_comes_back_through_a_paste() {
    // #1493: the composer offers what is installed on this computer, so a message carries a family
    // of its own; a paste keeps the first name of the list it came from.
    let style = Style { font: Font::parse("Fira Code, monospace"), ..Style::default() };
    let t = RichText::from_paragraphs(vec![Paragraph::new(vec![styled("code", style)], ListKind::None)]);
    let html = to_html(&t);
    assert!(html.contains("<span style=\"font-family:&#39;fira code&#39;, monospace\">code</span>"), "{html}");
    assert_eq!(from_html(&html), t);
    // A list that names a family keeps the family and what the list asks for after it; a list that
    // asks only for a kind of font keeps what MailCraft has for that kind — `monospace` is the one
    // fixed-width font of the set, so pasted text art keeps its columns (#969).
    let serif = Style { font: Font::parse("Noto Serif, serif"), ..Style::default() };
    assert_eq!(
        from_html("<div><span style=\"font-family:'Noto Serif', serif\">x</span></div>"),
        RichText::from_paragraphs(vec![Paragraph::new(vec![styled("x", serif)], ListKind::None)])
    );
    let mono = Style { font: Font::from_css("monospace"), ..Style::default() };
    assert_eq!(
        from_html("<div><span style=\"font-family:monospace\">x</span></div>"),
        RichText::from_paragraphs(vec![Paragraph::new(vec![styled("x", mono)], ListKind::None)])
    );
    // And one that asks only for a kind with no font of its own keeps nothing.
    let plain = RichText::from_paragraphs(vec![Paragraph::new(vec![styled("x", Style::default())], ListKind::None)]);
    assert_eq!(from_html("<div><span style=\"font-family:cursive\">x</span></div>"), plain);
}

#[test]
fn text_art_in_the_fixed_width_font_keeps_its_shape_and_its_font() {
    // #969: a signature drawn with spaces in Courier New comes back as it was written.
    let courier = Style { font: Font::parse("Courier New"), ..Style::default() };
    let t = RichText::from_paragraphs(vec![
        Paragraph::new(vec![styled("+------+", courier.clone())], ListKind::None),
        Paragraph::new(vec![styled("|  Hi  |", courier.clone())], ListKind::None),
        Paragraph::new(vec![styled("+------+", courier)], ListKind::None),
    ]);
    let html = to_html(&t);
    assert!(html.contains("<span style=\"font-family:&#39;Courier New&#39;, Courier, monospace\">| &nbsp;Hi &nbsp;|</span>"), "{html}");
    assert_in_set(&html);
    assert_eq!(from_html(&html), t);
}

#[test]
fn a_cid_written_into_pasted_html_never_stands_for_a_picture() {
    let html = "<p>a<img src=\"CID:pasted-0\" alt=\"x\">b<img src=\"data:image/png;base64,AAAA\">c</p>";
    let (out, found) = data_pictures_as_cid(html);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].cid, "pasted-0");
    assert_eq!(out.to_ascii_lowercase().matches("cid:pasted-").count(), 1, "{out}");
    assert!(!out.contains("CID:") && out.contains("<p>a<img src=\"cid:not-pasted\" alt=\"x\">b<img src=\"cid:pasted-0\""), "{out}");
}

#[test]
fn a_long_description_is_cut_and_its_picture_still_found() {
    let alt = "é".repeat(70 * 1024);
    let html = format!("<img src=\"data:image/png;base64,AAAA\" alt=\"{alt}\">");
    let (out, found) = data_pictures_as_cid(&html);
    assert_eq!(found.len(), 1);
    let mut claimed = 0;
    let _ = from_html_with_pasted_pictures(&out, false, &mut |img| {
        claimed += 1;
        assert_eq!(img.cid, "pasted-0");
        assert_eq!(img.alt.chars().count(), mailcraft_model::signature::MAX_ALT);
        Some(1)
    });
    assert_eq!(claimed, 1, "the tag was read for its picture");
}

#[test]
fn a_quote_is_taken_whole_or_not_at_all() {
    let whole = from_quote_with_pictures("<p>Hello <b>there</b></p>", &mut |_| None).expect("a short original");
    assert!(whole.text().contains("Hello there"), "{}", whole.text());

    // One block past the cap, and the tail past it: the read stops, so this is not whole.
    let mut blocks = "<p>x</p>".repeat(mailcraft_html::MAX_BLOCKS);
    blocks.push_str("<p>NOT-WHOLE</p>");
    assert!(from_quote_with_pictures(&blocks, &mut |_| None).is_none(), "past the block cap");

    // Longer than what the read looks at. Checked before the read, so it stays cheap.
    let long = "a".repeat(mailcraft_html::MAX_INPUT + 1);
    assert!(from_quote_with_pictures(&long, &mut |_| None).is_none(), "past the input cap");

    let chars = format!("<p>{}</p>", "a".repeat(mailcraft_model::rich::MAX_CHARS + 1));
    assert!(from_quote_with_pictures(&chars, &mut |_| None).is_none(), "past the character cap");

    let lines = format!("<pre>{}</pre>", "x\n".repeat(mailcraft_model::rich::MAX_PARAGRAPHS + 1));
    assert!(from_quote_with_pictures(&lines, &mut |_| None).is_none(), "past the paragraph cap");

    // Each line of the link is charged the address again, past the copy allowance. The address
    // stays under the link cap, or it would be left off for that and not for the allowance.
    let href = format!("https://example.com/{}", "a".repeat(2_000));
    let linked = format!("<pre><a href=\"{href}\">{}</a></pre>", "x\n".repeat(80));
    assert!(from_quote_with_pictures(&linked, &mut |_| None).is_none(), "a link the copy allowance cannot keep");

    // Further rows are not a loss: their text stays, in the last cell.
    let rows: String = (0..mailcraft_html::MAX_TABLE_ROWS + 5).map(|i| format!("<tr><td>r{i}</td></tr>")).collect();
    let last = mailcraft_html::MAX_TABLE_ROWS + 4;
    let table = from_quote_with_pictures(&format!("<table>{rows}</table>"), &mut |_| None).expect("further rows stay in the last cell");
    assert!(table.text().contains(&format!("r{last}")), "{}", table.text());
}

#[test]
fn characters_rich_text_cleans_do_not_make_a_short_original_too_large() {
    // `clean_line` drops a control other than a tab, and an object character; `lines` turns `\r`
    // into a paragraph break. Neither is a cap, so a short original that holds them is taken whole.
    let html = format!("<p>Keep\rthis\tline\u{0001}\u{0007}{OBJECT}please</p>");
    let rich = from_quote_with_pictures(&html, &mut |_| None).expect("cleaning is not a cap");
    let text = rich.text();
    assert!(text.contains("Keep") && text.contains("please"), "{text}");
    // The same characters still in a run, which is where a comparison with the cleaned text would
    // disagree (`\r` becomes a break, the others go).
    let run = Run::new(format!("Keep\rthis\tline\u{0001}\u{0007}{OBJECT}please"), Style::default());
    assert!(paragraphs_fit(&[Paragraph::new(vec![run], ListKind::None)]));
}

/// Superscript and subscript that are pasted, or in a draft, go out as they came in.
#[test]
fn superscript_and_subscript_survive_the_round_trip() {
    use mailcraft_model::rich::Raised;
    let text =
        from_html("<p>the 5<sup>th</sup>, H<sub>2</sub>O, <a href=\"https://example.org\">x<span style=\"vertical-align:super\">1</span></a></p>");
    assert_eq!(text.to_plain().lines().next().unwrap().split(',').next(), Some("the 5th"));
    let raised: Vec<(&str, Option<Raised>)> = text.paragraphs()[0].runs.iter().map(|r| (r.text.as_str(), r.style.raised)).collect();
    assert_eq!(
        raised,
        [
            ("the 5", None),
            ("th", Some(Raised::Super)),
            (", H", None),
            ("2", Some(Raised::Sub)),
            ("O, ", None),
            ("x", None),
            ("1", Some(Raised::Super))
        ]
    );
    let html = to_html(&text);
    assert!(html.contains("the 5<sup><span style=\"font-size:8pt\">th</span></sup>") && html.contains("<sub>"), "{html}");
    let back = from_html_with_pictures(&html, &mut |_| None);
    assert_eq!(back, text, "a draft reopens as it was");
    // A heading is bold text of the ordinary size here: what is raised in it is smaller than that.
    let heading = from_html("<h1>The 5<sup>th</sup></h1><p>a <span style=\"font-size:32px\">5<sup>th</sup></span></p>");
    let sizes: Vec<Option<u8>> =
        heading.paragraphs().iter().flat_map(|p| &p.runs).filter(|r| r.style.raised.is_some()).map(|r| r.style.size).collect();
    assert_eq!(sizes, [Some(8), Some(17)]);
    // In a table's cell too.
    let table = from_html_for_compose("<table border=1><tr><td>m<sup>2</sup></td><td>b</td></tr></table>");
    assert!(to_html(&table).contains("m<sup>"), "{}", to_html(&table));
}

/// A superscript of a size of its own keeps it, pasted and when its draft is opened again.
#[test]
fn a_superscript_keeps_the_size_it_was_given() {
    use mailcraft_model::rich::Raised;
    let sizes = |text: &RichText| -> Vec<Option<u8>> {
        text.paragraphs().iter().flat_map(|p| &p.runs).filter(|r| r.style.raised.is_some()).map(|r| r.style.size).collect()
    };
    assert_eq!(sizes(&from_html("<p>x<sup style=\"font-size:24px\">n</sup></p>")), [Some(18)]);
    assert_eq!(sizes(&from_html("<h1>x<sup style=\"font-size:24px\">n</sup></h1>")), [Some(18)]);
    let large = Style { raised: Some(Raised::Super), size: Some(18), ..Style::default() };
    let own = Style { raised: Some(Raised::Sub), ..Style::default() };
    let runs = vec![Run::new("x", Style::default()), Run::new("n", large), Run::new("y", Style::default()), Run::new("2", own)];
    let text = RichText::from_paragraphs(vec![Paragraph::new(runs, ListKind::None)]);
    assert_eq!(from_html_with_pictures(&to_html(&text), &mut |_| None), text, "{}", to_html(&text));
}

#[test]
fn a_horizontal_line_stays_a_line_and_one_in_a_kept_table_leaves_no_character_behind() {
    let html = r#"<div>a</div><hr><div style="border-bottom:2px solid red">b</div><div>c</div>"#;
    let t = from_html(html);
    let lines = |t: &RichText| t.paragraphs().iter().flat_map(|p| &p.runs).filter(|r| r.rule).count();
    assert_eq!(lines(&t), 2);
    assert_eq!(from_html(&to_html(&t)), t, "it comes back as it went");
    assert_eq!(t.to_plain().matches("----------").count(), 2);
    assert_eq!(serde_json::from_str::<RichText>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
    // Words beside a line stay beside it, in their order.
    let beside = RichText::from_paragraphs(vec![Paragraph::new(vec![Run::plain("x"), Run::rule(), Run::plain("y")], ListKind::None)]);
    assert_eq!(beside.to_plain(), "x\n----------\ny");
    assert_eq!(from_html(&to_html(&beside)).to_plain().split_whitespace().collect::<Vec<_>>(), ["x", "----------", "y"]);
    // A kept table's cells hold text alone.
    let table = from_html_for_compose("<table border=1><tr><td>a<hr>b</td><td>c</td></tr></table>");
    let run = &table.paragraphs()[0].runs[0];
    assert!(run.table.as_ref().is_some_and(|t| !t.plain().contains(mailcraft_model::rich::OBJECT)), "{run:?}");
}

#[test]
fn a_line_in_a_numbered_item_leaves_the_numbers_going() {
    for html in [
        "<ol><li>One<hr></li><li>Two</li></ol>",
        "<ol><li><div style='border-bottom:1px solid #ccc'>One</div></li><li>Two</li></ol>",
        "<ol><li style='border-bottom:1px solid #ccc'>One</li><li>Two</li></ol>",
        "<ol><li>One</li><li><div style='border-top:1px solid #ccc'>Two</div></li></ol>",
    ] {
        let t = from_html(html);
        assert!(t.to_plain().replace("----------\n", "").contains("2. Two"), "{html}: {:?}", t.to_plain());
        assert_eq!(from_html(&to_html(&t)), t, "{html}");
    }
}

#[test]
fn a_line_at_the_start_of_an_item_is_that_items() {
    let items = |html: &str| {
        let t = from_html(html);
        assert_eq!(from_html(&to_html(&t)), t, "{html}");
        t.paragraphs().iter().map(|p| (p.list, p.text().replace('\u{fffc}', "-"))).collect::<Vec<_>>()
    };
    let (n, b) = (ListKind::Numbered, ListKind::Bullet);
    let of = |list: &[(ListKind, &str)]| list.iter().map(|(k, t)| (*k, t.to_string())).collect::<Vec<_>>();
    assert_eq!(items("<ol><li>One</li><li><hr>Two</li><li>Three</li></ol>"), of(&[(n, "One"), (n, "-Two"), (n, "Three")]));
    assert_eq!(items("<ol><li><hr><hr>One<hr></li><li>Two</li></ol>"), of(&[(n, "--One-"), (n, "Two")]));
    assert_eq!(items("<ol><li>One</li><li><div style='border-top:1px solid #ccc'>Two</div></li></ol>"), of(&[(n, "One"), (n, "-Two")]));
    // An item of a line alone keeps its number.
    assert_eq!(items("<ol><li>One</li><li><hr></li><li>Three</li></ol>"), of(&[(n, "One"), (n, "-"), (n, "Three")]));
    assert_eq!(items("<ul><li>One</li><li><hr>Two<ul><li><hr>In</li></ul></li></ul>"), of(&[(b, "One"), (b, "-Two"), (b, "-In")]));
    // So does a bullet, and the first of a list after another list.
    assert_eq!(items("<ul><li><hr></li><li><hr></li><li>Two</li></ul>"), of(&[(b, "-"), (b, "-"), (b, "Two")]));
    assert_eq!(items("<ol><li><hr></li></ol><ol><li>Two</li></ol>"), of(&[(n, "-"), (ListKind::None, ""), (n, "Two")]));
    // With text on both sides the item stays one, with the blank line it has.
    assert_eq!(items("<ol><li>Intro<hr>Two<hr>End</li><li>Three</li></ol>"), of(&[(n, "Intro-Two-End"), (n, "Three")]));
    assert_eq!(items("<ol><li><hr><br>Two</li><li>Three</li></ol>"), of(&[(n, "-\u{2028}Two"), (n, "Three")]));
    // A blank line below it at the end of an item is the item's.
    assert_eq!(from_html("<ol><li>One<hr><br></li><li>Two</li><li><hr><br></li><li><hr>Four</li></ol>").to_plain().matches(". ").count(), 4);
    assert!(from_html("<ol><li>One<hr><br><ul><li>In</li></ul></li><li>Two</li></ol>").to_plain().contains("2. Two"));
    // The blank lines before a line stay too.
    let blank = to_html(&from_html_with_pictures("<ol><li>One<br><br><hr>Two</li><li><hr><br><hr>x</li></ol>", &mut |_| None));
    assert!(blank.contains("One<br><br><hr>Two") && blank.contains("<hr><br><hr>x"), "{blank}");
    assert_eq!(to_html(&from_html_with_pictures(&blank, &mut |_| None)), blank);
    // An item of several lines, each an item where a break starts one, goes on as a list.
    let several = items("<ol><li>a<br>b<hr>c<br>d</li><li>e</li></ol>");
    assert_eq!(several, of(&[(n, "a"), (n, "b-c"), (n, "d"), (n, "e")]));
    // A line isn't put in the item before its own, and one after an inner list keeps the outer numbers going.
    // In a box the item starts with, it brings the item's number, once.
    let boxed = |inner: &str| items(&format!("<ol><li>One</li><li><div style='background:#ffc'>{inner}</li><li>Three</li></ol>"));
    assert_eq!(boxed("<hr></div>"), of(&[(n, "One"), (n, "-"), (n, "Three")]));
    assert_eq!(boxed("<hr>Two</div>"), of(&[(n, "One"), (n, "-Two"), (n, "Three")]));
    assert_eq!(boxed("<hr></div>Two"), of(&[(n, "One"), (n, "-Two"), (n, "Three")]));
    let nested = "<ol><li>One</li><li><div style='background:#ffc'><div style='background:#cff'><hr>a</div></div>b</li><li>Three</li></ol>";
    assert_eq!(from_html(nested).to_plain(), "1. One\n2. ----------\na\nb\n3. Three");
    // A list inside the box has markers of its own.
    let inner = boxed("<ul><li>In<hr></li></ul></div>");
    assert!(inner.contains(&(b, "In-".to_string())), "{inner:?}");
    let outer = from_html("<ol><li>One<ul><li>In</li></ul><hr></li><li>Two</li></ol>").to_plain();
    assert!(outer.contains("2. Two"), "{outer}");
    // Text of the outer item after an inner list isn't the inner one's.
    assert_eq!(items("<ul><li>One<ul><li>In</li></ul>Out</li></ul>").len(), 3);
    // Between two lists it is nobody's.
    assert_eq!(items("<ol><li>One</li></ol><hr><p>After</p>").iter().filter(|(k, _)| *k == n).count(), 1);
}

#[test]
fn a_line_in_a_box_inside_an_item_leaves_the_numbers_going() {
    for html in [
        "<ol><li>One<div style='background:#ffc'><hr></div></li><li>Two</li></ol>",
        "<ol><li>One<div style='background:#ffc'><hr>more</div></li><li>Two</li></ol>",
    ] {
        let t = from_html(html);
        assert!(t.has_rules() && t.to_plain().contains("2. Two"), "{html}: {:?}", t.to_plain());
        assert_eq!(from_html(&to_html(&t)), t, "{html}");
    }
}

#[test]
fn a_line_counts_when_an_original_is_near_the_size_limit() {
    let fits = |n: usize| {
        let text = Run::new("x".repeat(mailcraft_model::rich::MAX_CHARS - n), Style::default());
        paragraphs_fit(&[Paragraph::new(vec![text, Run::rule()], ListKind::None)])
    };
    assert!(fits(3) && !fits(2));
}

#[test]
fn a_line_between_two_items_leaves_the_numbers_going() {
    let word = |n: u32, look: &str, t: &str| {
        format!("<p class=MsoListParagraph style='mso-list:l0 level1 lfo1{look}'><span style='mso-list:Ignore'>{n}.</span>{t}</p>")
    };
    for html in [
        "<ol><li>One</li><hr><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><hr><hr><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><ul><li>a</li></ul><hr><ul><li>b</li></ul><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><ol><li>a</li></ol><hr><ol><li>b</li></ol><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><div style='background:#ffc'><hr><br><hr></div><li>Two</li></ol>".to_string(),
        "<ol type=a><li>One</li><hr><li>Two</li></ol>".to_string(),
        "<ol type=I><li>One</li><hr><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><br><hr><li>Two</li></ol>".to_string(),
        "<ol><li>One</li><br><hr><br><hr><br><li>Two</li></ol>".to_string(),
        format!("{}<hr>{}", word(1, "", "One"), word(2, "", "Two")),
        format!("{}{}", word(1, ";border-bottom:solid windowtext 1.0pt", "One"), word(2, "", "Two")),
    ] {
        let t = from_html(&html);
        assert!(t.has_rules() && t.to_plain().contains("2. Two"), "{html}: {:?}", t.to_plain());
        let pictures = |html: &str| from_html_with_pictures(html, &mut |_| None);
        assert_eq!(pictures(&to_html(&t)), t, "{html}");
    }
    // Between two lists it is a paragraph of its own.
    for kind in ["1", "a", "I"] {
        let apart = from_html(&format!("<ol type={kind}><li>One</li></ol><hr><ol type={kind}><li>Two</li></ol>")).to_plain();
        assert!(apart.contains("1. Two"), "{apart}");
    }
    // So it is with markers of other alphabets, and with lists that are indented.
    let other = "<p style='mso-list:l0 level1 lfo1'><span style='mso-list:Ignore'>\u{430})</span>One</p><hr>";
    let indented = "<ol><ol><li>One</li></ol></ol><div><br></div><hr><div><br></div>";
    for html in [other, indented] {
        let apart = from_html(&html.repeat(2)).to_plain();
        assert!(!apart.contains("2. One"), "{apart}");
    }
    // `i.` after `h.` is the ninth letter, and the first of a list below another.
    let letters = "<li>x</li>".repeat(8);
    let below = from_html(&format!("<ol type=a>{letters}</ol><p>x</p><ol><li>One</li></ol><hr><ol type=i><li>Two</li></ol>")).to_plain();
    assert!(below.contains("1. Two"), "{below}");
    let ninth = from_html(&format!("<ol type=a>{}<hr><li>Nine</li></ol>", "<li>x</li>".repeat(8))).to_plain();
    assert!(ninth.contains("9. Nine"), "{ninth}");
    let blank = from_html_with_pictures("<ol><li>One</li><br><hr><li>Two</li></ol>", &mut |_| None);
    assert_eq!(blank.to_plain(), "1. One\n\n----------\n2. Two");
    // The plain part has the blank lines the HTML has.
    let spaced = from_html_with_pictures("<ol><li>One<br><br><hr><br>Two</li></ol>", &mut |_| None);
    assert_eq!(spaced.to_plain(), "1. One\n\n----------\n\nTwo");
}

#[test]
fn word_paragraphs_in_one_item_stay_items_of_their_own() {
    let word = |n: u32, t: &str| format!("<p style='mso-list:l0 level1 lfo1;margin:0'><span style='mso-list:Ignore'>{n}.</span>{t}</p>");
    let read = |inner: &str| {
        let t = from_html(&format!("<ol><li>{inner}</li></ol>"));
        assert_eq!(from_html(&to_html(&t)), t, "{inner}");
        t.to_plain()
    };
    let (one, two) = (word(1, "One"), word(2, "Two"));
    assert_eq!(read(&format!("{one}{two}")), "1. One\n2. Two");
    assert_eq!(read(&format!("{one}<hr>{two}")), "1. One\n----------\n2. Two");
    // With the room paragraphs have, they are apart as they are without the `<li>`, line or none.
    let roomy = |t: &str| t.replace(";margin:0", "");
    assert_eq!(read(&roomy(&format!("{one}{two}"))), from_html(&roomy(&format!("{one}{two}"))).to_plain());
    let ruled = read(&roomy(&format!("{one}<hr>{two}")));
    assert!(ruled.starts_with("1. One\n") && ruled.contains("----------") && ruled.ends_with("\n2. Two"), "{ruled}");
    // A line before both is the first one's, and takes its number once.
    assert_eq!(read(&format!("<hr>{one}{two}")), "1. ----------\nOne\n2. Two");
    assert_eq!(read(&format!("<div style='background:#ffc'><hr></div>{one}<hr>{two}")), "1. ----------\nOne\n----------\n2. Two");
}

#[test]
fn an_indented_line_keeps_its_indent() {
    let t = from_html("<p>a</p><div style='margin-left:48px'><hr></div><p>b</p>");
    let levels = |t: &RichText| t.paragraphs().iter().filter(|p| p.runs.iter().any(|r| r.rule)).map(|p| p.level).collect::<Vec<_>>();
    assert_eq!(levels(&t), [1]);
    assert_eq!(from_html(&to_html(&t)), t);
    // One at the margin, or between the items of a list, has none.
    assert_eq!(levels(&from_html("<p>a</p><hr><ol><li>One</li><hr><li>Two</li></ol>")), [0, 0]);
}

/// Every size the composer offers is there again when a draft is opened; text pasted from
/// elsewhere keeps its smaller limit (#3532).
#[test]
fn a_draft_keeps_its_large_text() {
    for size in [8, 24, 26, 28, MAX_SIZE] {
        let html = format!("<p><span style=\"font-size:{size}pt\">Hello</span></p>");
        let sized = |text: &RichText| text.paragraphs()[0].runs[0].style.size;
        assert_eq!(sized(&from_html_with_pictures(&html, &mut |_| None)), Some(size));
        assert_eq!(sized(&from_html(&html)), Some(size.min(24)));
    }
}
