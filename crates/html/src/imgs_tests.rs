// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `<img>` tags a picture of the composer's text may stand for (`imgs.rs`, #2579): the ones
//! the reading of the text draws, and the ones it leaves out for their size alone, each with the
//! first `src`, `alt` and `width` and where its tag is; never one it leaves out otherwise.

use proptest::prelude::*;

use crate::{InPlace, TextImg, parse_text_in_place, parse_text_with_tables_in_place, text_imgs};

/// The `src` of each `<img>` of `html` a picture of the text may stand for.
fn srcs(html: &str) -> Vec<String> {
    text_imgs(html).into_iter().map(|img| img.src.unwrap_or_default()).collect()
}

#[test]
fn an_img_the_text_draws_is_given_with_where_its_tag_is_and_what_it_read() {
    let html = "<p>See <IMG SRC=\"cid:a@x\" alt=\"A &amp; B\" width=\" 120 \" src=\"cid:b@x\" alt=\"no\" width=\"9\"> and</p>";
    let imgs = text_imgs(html);
    assert_eq!(imgs.len(), 1, "{imgs:?}");
    let img = &imgs[0];
    assert_eq!(&html[img.start..img.end], "<IMG SRC=\"cid:a@x\" alt=\"A &amp; B\" width=\" 120 \" src=\"cid:b@x\" alt=\"no\" width=\"9\">");
    assert_eq!(
        img,
        &TextImg {
            start: img.start,
            end: img.end,
            src: Some("cid:a@x".into()),
            src_at: img.src_at.clone(),
            alt: Some("A & B".into()),
            width: Some(" 120 ".into()),
            small: false
        }
    );
    // Where the first `src`'s value is written, as written.
    assert_eq!(img.src_at.clone().and_then(|at| html.get(at)), Some("cid:a@x"));
    let html = "<img alt=x src=data:image/png;base64,AA== src='cid:b@x'>";
    let at = text_imgs(html).first().and_then(|img| img.src_at.clone());
    assert_eq!(at.and_then(|at| html.get(at)), Some("data:image/png;base64,AA=="));
    // The address as the reading takes it: tabs and line breaks out, the ends trimmed.
    assert_eq!(srcs("<img src=\" ci&#9;d:a@x\n \">"), ["cid:a@x"]);
    // A picture written into the HTML, or at an address no picture is shown from, has none.
    assert_eq!(
        srcs("<img src=\"data:image/png;base64,iVBORw0KGgo=\" width=\"20\"><img src=\"https://example.org/a.png\">"),
        ["", "https://example.org/a.png"]
    );
    // One never ended runs to the end of the HTML, as the reading has it.
    let html = "<p>a</p><img src=\"cid:a@x\" alt=\"x";
    let imgs = text_imgs(html);
    assert_eq!((imgs.len(), imgs[0].end), (1, html.len()), "{imgs:?}");
}

#[test]
fn an_img_the_text_leaves_out_is_not_given() {
    let img = "<img src=\"cid:a@x\">";
    for html in [
        format!("<!-- {img} -->"),
        format!("<div title='{img}'>x</div>"),
        format!("<style>{img}</style>"),
        format!("<textarea>{img}</textarea>"),
        format!("<template>{img}</template>"),
        format!("<div hidden>{img}</div>"),
        format!("<div style=\"display:none\"><p>{img}</p></div>"),
        format!("<span style=\"font-size:0\">{img}</span>"),
        "<img hidden src=\"cid:a@x\">".to_string(),
        "<img style=\"opacity:0\" src=\"cid:a@x\">".to_string(),
        "<style>img.t { visibility: hidden }</style><img class=\"t\" src=\"cid:a@x\">".to_string(),
    ] {
        assert!(text_imgs(&format!("<p>a</p>{html}<p>b</p>")).is_empty(), "{html}");
    }
    // After what is hidden, one is given again.
    assert_eq!(srcs(&format!("<div hidden>{img}</div><p>{}</p>", img.replace("a@x", "b@x"))), ["cid:b@x"]);
}

#[test]
fn an_img_left_out_for_its_size_alone_is_given_as_small() {
    for (html, small) in [
        ("<img src=\"cid:a@x\" width=\"2\">", true),
        ("<img src=\"cid:a@x\" height=\"1\">", true),
        ("<img src=\"cid:a@x\" style=\"width:1px\">", true),
        ("<img src=\"cid:a@x\" width=\"3\">", false),
    ] {
        let imgs = text_imgs(&format!("<p>a{html}</p>"));
        assert_eq!(imgs.iter().map(|i| i.small).collect::<Vec<_>>(), [small], "{html}");
    }
    // Hidden as well, it is not given.
    assert!(text_imgs("<p><img hidden src=\"cid:a@x\" width=\"1\"></p>").is_empty());
    assert!(text_imgs("<div hidden><img src=\"cid:a@x\" width=\"1\"></div>").is_empty());
}

#[test]
fn past_what_the_reading_reads_no_img_is_given() {
    let many = "<p>x</p>".repeat(crate::MAX_BLOCKS + 10);
    assert!(text_imgs(&format!("{many}<img src=\"cid:a@x\">")).is_empty());
    let long = "x".repeat(crate::MAX_INPUT_WITH_PICTURES);
    assert!(text_imgs(&format!("{long}<img src=\"cid:a@x\">")).is_empty());
}

#[test]
fn hostile_runs_are_linear() {
    for s in [
        "<img src=\"cid:a@x\">".repeat(200_000),
        "<div hidden><img src=\"cid:a@x\">".repeat(100_000),
        "<template><img src=\"cid:a@x\">".repeat(100_000),
        "<img src=\"cid:a@x\" width=1>".repeat(150_000),
        "<img ".repeat(300_000),
        "<img src=\"".repeat(200_000),
    ] {
        let started = std::time::Instant::now();
        let imgs = text_imgs(&s);
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "took {:?}", started.elapsed());
        assert!(imgs.len() <= s.len());
    }
}

fn piece() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "<img src=\"cid:a@x\">",
        "<img src=\"cid:a@x\" width=\"1\">",
        "<img hidden src=\"cid:a@x\">",
        "<div hidden>",
        "</div>",
        "<div>",
        "<template>",
        "</template>",
        "<!--",
        "-->",
        "<style>",
        "</style>",
        "<div title=\"",
        "\"",
        "<p>",
        "x",
        ">",
        "<",
    ])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Each tag given is an `<img>` tag where the HTML has it, in order, and the ones not small are
    /// as many as the pictures the composer's reading draws.
    #[test]
    fn the_imgs_given_are_tags_in_order_and_the_drawn_ones_are_the_composers_pictures(pieces in prop::collection::vec(piece(), 0..24)) {
        let html = pieces.concat();
        let imgs = text_imgs(&html);
        let mut last = 0usize;
        for img in &imgs {
            prop_assert!(img.start >= last && img.end > img.start, "{}", html);
            prop_assert!(html[img.start..img.end].starts_with("<img "), "{}", html);
            last = img.end;
        }
        let drawn = imgs.iter().filter(|img| !img.small).count();
        prop_assert_eq!(drawn, crate::images(&crate::parse_text(&html)).len(), "{}", html);
    }
}

/// The text of `blocks`, cells and all.
fn text_of(blocks: &[crate::Block]) -> String {
    let mut out = String::new();
    for block in blocks {
        out.extend(block.spans.iter().map(|span| span.text.as_str()));
        if let crate::BlockKind::Table(table) = &block.kind {
            for cell in table.rows.iter().flat_map(|row| &row.cells) {
                out.push_str(&text_of(&cell.blocks));
            }
        }
    }
    out
}

/// A tag read in place (#2579, review of #2764) is its text where the reading draws it or leaves
/// it out for its size alone, and nothing where it leaves it out otherwise. The tag stays in the
/// HTML, so the style sheet's rules that name an `<img>` match as they do without it.
#[test]
fn a_tag_read_in_place_is_its_text_where_the_text_shows_it() {
    let html = "<style>img + span{display:none}</style><p>a<img src=\"cid:a@x\"><span>hid</span>b<img hidden src=\"cid:b@x\">c<img src=\"cid:c@x\" width=\"1\">d</p>";
    let tag = |src: &str| {
        let start = html.find(&format!("<img {src}")).or_else(|| html.find(&format!("<img hidden {src}"))).unwrap_or_default();
        start..html[start..].find('>').map_or(html.len(), |end| start + end + 1)
    };
    let mut in_place: Vec<InPlace> =
        ["src=\"cid:a@x\"", "src=\"cid:b@x\"", "src=\"cid:c@x\""].iter().map(|src| (tag(src), "X".to_string())).collect();
    in_place.sort_by_key(|(at, _)| at.start);
    assert_eq!(text_of(&parse_text_in_place(html, &in_place)), "aXbcXd");
    assert_eq!(text_of(&parse_text_with_tables_in_place(html, None, &in_place)), "aXbcXd");
    // A range that is not where a tag is, or runs past it, stands for nothing.
    let off: Vec<InPlace> = in_place.iter().map(|(at, text)| (at.start + 1..at.end, text.clone())).chain([(0..3, "Y".to_string())]).collect();
    assert_eq!(text_of(&parse_text_in_place(html, &off)), "abcd");
    let long: Vec<InPlace> = in_place.iter().map(|(at, text)| (at.start..at.end + 1, text.clone())).collect();
    assert_eq!(text_of(&parse_text_in_place(html, &long)), "abcd");
    // In a table's cell, in both reads.
    let html = "<table data-mailcraft-grid=\"1\"><tr><td>a<img src=\"cid:a@x\">b</td></tr></table>";
    let imgs = text_imgs(html);
    let in_place: Vec<InPlace> = imgs.iter().map(|img| (img.start..img.end, "X".to_string())).collect();
    assert_eq!(text_of(&parse_text_with_tables_in_place(html, Some(|url: &str| Some(url.to_string())), &in_place)), "aXb");
}

/// In a read with a tag read in place, U+FFFC comes only from the texts read in place: never from
/// the HTML's own text, written as a character reference or in a picture's description read as
/// text, so a mark found in the blocks is where its tag stands (review of #2764). With no tag read
/// in place the read is as it was.
#[test]
fn a_mark_comes_only_from_a_tag_read_in_place() {
    let mark = "\u{FFFC}1\u{FFFC}";
    for forged in ["&#65532;1&#xfffc;", "<pre>&#65532;1&#65532;</pre>", "<img alt=\"&#65532;1&#65532;\">"] {
        let html = format!("<p>{forged}a<img src=\"cid:a@x\"></p>");
        let in_place: Vec<InPlace> = text_imgs(&html).iter().map(|img| (img.start..img.end, mark.to_string())).collect();
        assert_eq!(in_place.len(), 1, "{forged}");
        let text = text_of(&parse_text_in_place(&html, &in_place));
        assert_eq!(text.matches('\u{FFFC}').count(), 2, "{forged}: {text:?}");
        assert!(text.ends_with(&format!("a{mark}")), "{forged}: {text:?}");
        let text = text_of(&parse_text_with_tables_in_place(&html, None, &in_place));
        assert!(text.ends_with(&format!("a{mark}")) && text.matches('\u{FFFC}').count() == 2, "{forged}: {text:?}");
        assert_eq!(text_of(&parse_text_in_place(&html, &[])).matches('\u{FFFC}').count(), 2, "{forged}");
    }
}
