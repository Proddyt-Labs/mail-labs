// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft read back with its pictures (#2579): an `<img>` the reading of the text doesn't find
//! (in an HTML comment, in another tag's quoted value, in a `<style>`) is never asked about, so a
//! picture is never taken with the `alt` and `width` of a tag the text doesn't show. A comment or
//! a tag ends where the reading of the text ends it. Nor is one the reading leaves out (hidden by
//! itself or by what holds it, in a `<template>`), and of an `<img>` with two `src`s, the first is
//! the one asked about, as the reading has it.

use proptest::prelude::*;

use super::*;

/// The `alt` of each `<img>` that `claim` is asked about while `html` is read back (each taken
/// under a new id, from 1), and the pictures the text then holds.
fn asked(html: &str) -> (Vec<String>, Vec<u32>) {
    let mut asked: Vec<String> = Vec::new();
    let back = from_html_with_pictures(html, &mut |img| {
        asked.push(img.alt.clone());
        u32::try_from(asked.len()).ok()
    });
    (asked, back.pictures())
}

fn img(alt: &str) -> String {
    format!("<img src=\"cid:chart@example.org\" alt=\"{alt}\" width=\"120\">")
}

#[test]
fn an_img_in_a_comment_is_never_asked_about() {
    let cases = [
        (format!("<!-- {} --><p>See{}</p>", img("hidden"), img("shown")), vec!["shown"]),
        (format!("<p>See{}</p><!--{}-->", img("shown"), img("hidden")), vec!["shown"]),
        (format!("<!-- {} --><p>See{}</p>", img("hidden").to_uppercase(), img("shown")), vec!["shown"]),
        // `<!-->` and `<!--->` are comments ended where they start.
        (format!("<p><!-->{}<!--->{}</p>", img("one"), img("two")), vec!["one", "two"]),
        // `-- >` and `--!->` don't end one; `-->` does, and so does `--!>` (#2788).
        (format!("<!-- -- >{} --!->{} --><p>{}</p>", img("hidden"), img("also hidden"), img("shown")), vec!["shown"]),
        (format!("<!-- {} --!><p>{}</p>", img("hidden"), img("shown")), vec!["shown"]),
        // One never ended runs to the end of the HTML.
        (format!("<p>See{}</p><!-- {}", img("shown"), img("hidden")), vec!["shown"]),
        // A `-->` with no comment open is text.
        (format!("<p>a --> b{}</p>", img("shown")), vec!["shown"]),
    ];
    for (html, shown) in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, shown, "{html}");
        assert_eq!(pictures, (1..=u32::try_from(asked.len()).unwrap()).collect::<Vec<_>>(), "each where it was: {html}");
    }
}

/// A `<!--` the reading of the text takes for something else (a quoted value, an end tag, a
/// doctype, the content of a `<style>` or a `<textarea>`) opens no comment: the `<img>` after it,
/// which the text shows, is asked about (#2579, review of #2764). So too in an `<img>` too long
/// to be read for a picture, which is stepped over whole.
#[test]
fn a_comment_opener_inside_a_tag_or_text_hides_no_img_after_it() {
    let shown = format!("<p>See{}</p>", img("shown"));
    let cases = [
        "<div title=\"<!--\">text</div><img src=\"cid:pic-1048576\" alt=\"shown\">".to_string(),
        format!("<div title='<!--'>text</div>{shown}"),
        format!("<div title = \"a <!-- b\" class=x>text</div>{shown}"),
        format!("<p>text</p title=\"<!--\">{shown}"),
        format!("<!doctype html <!-- >{shown}"),
        format!("<style>/* <!-- */</style>{shown}"),
        format!("<textarea><!--</textarea>{shown}"),
        format!("<title>a <!-- b</title>{shown}"),
        format!("<img src=\"data:image/png;base64,{}\" alt=\"<!--\">{shown}", "A".repeat(64 * 1024)),
    ];
    for html in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, ["shown"], "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
}

/// An `<img` the reading of the text takes for no tag (in a quoted value, in a `<style>`, a
/// `<textarea>`) shows nothing and is never asked about, while a comment after a tag still hides
/// one.
#[test]
fn an_img_the_reading_takes_for_no_tag_is_never_asked_about() {
    let cases = [
        format!("<div title='{}'>text</div><p>See{}</p>", img("hidden"), img("shown")),
        format!("<style>{}</style><p>See{}</p>", img("hidden"), img("shown")),
        format!("<textarea>{}</textarea><p>See{}</p>", img("hidden"), img("shown")),
        format!("<div title=\"x\"><!-- {} --><p>See{}</p></div>", img("hidden"), img("shown")),
        format!("<p>a<imgx title=\"{}\">b{}</p>", img("hidden").replace('"', "'"), img("shown")),
    ];
    for html in cases {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, ["shown"], "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
}

fn piece() -> impl Strategy<Value = &'static str> {
    let img = "<img src=\"cid:chart@example.org\">";
    prop::sample::select(vec![
        "<!--",
        "-->",
        "--!>",
        "<!-->",
        "<!--->",
        "-",
        "!",
        ">",
        " ",
        "x",
        "<p>",
        "</p>",
        img,
        // Tags whose quoted values, and elements whose content, can hold a `<!--` or an `<img`.
        "<div title=\"",
        "<div title='",
        "<b class=",
        "</p title=\"",
        "\"",
        "'",
        "<",
        "</",
        "<!doctype ",
        "<?x ",
        "<style>",
        "</style>",
        "<textarea>",
        "</textarea>",
    ])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// Whatever comments, tags and quotes the HTML has, the `<img>`s asked about are the ones the
    /// text shows: each stands in the text, and there are as many as the reading of the text finds.
    #[test]
    fn the_imgs_asked_about_are_the_ones_the_text_shows(pieces in prop::collection::vec(piece(), 0..24)) {
        let html = pieces.concat();
        let (asked, pictures) = asked(&html);
        prop_assert_eq!(&pictures, &(1..=u32::try_from(asked.len()).unwrap()).collect::<Vec<_>>(), "{}", html);
        prop_assert_eq!(asked.len(), mailcraft_html::quotable(&html).matches("<img").count(), "{}", html);
    }
}

/// The CIDs of each `<img>` that `claim` is asked about while `html` is read back, with the `alt`
/// and `width` each is asked with (each taken under a new id, from 1), and the pictures the text
/// then holds.
fn asked_full(html: &str) -> (Vec<(String, String, Option<u16>)>, Vec<u32>) {
    let mut asked = Vec::new();
    let back = from_html_with_pictures(html, &mut |img| {
        asked.push((img.cid.clone(), img.alt.clone(), img.width));
        u32::try_from(asked.len()).ok()
    });
    (asked, back.pictures())
}

/// Ways the reading of the text leaves an `<img>` out where it stands: the tag hidden itself (its
/// `hidden` attribute, its style, a rule of the message's style sheet, two pixels wide or high is
/// not this: it is asked about, `a_picture_left_out_for_its_size_alone_is_asked_about_as_small`),
/// or inside what is hidden, a `<template>` or text too small to read. Each `{}` is the `<img>`.
const HIDERS: [&str; 9] = [
    "<img hidden {}>",
    "<img style=\"display:none\" {}>",
    "<img style=\"visibility:hidden\" {}>",
    "<style>.gone { display: none }</style><img class=\"gone\" {}>",
    "<div hidden><img {}></div>",
    "<div style=\"display:none\"><p><img {}></p></div>",
    "<template><img {}></template>",
    "<template><div><template></template><img {}></div></template>",
    "<span style=\"font-size:0\"><img {}></span>",
];

/// `HIDERS` with `img`'s attributes in.
fn hidden_img(hider: &str, attrs: &str) -> String {
    hider.replace("{}", attrs)
}

/// An `<img>` the text leaves out is never asked about (#2579, review of #2764): it takes no
/// picture, so none goes past what a text holds, and none gives its `alt` and `width` to an `<img>`
/// the text shows under the same Content-ID; that one is asked about, with its own.
#[test]
fn an_img_the_text_leaves_out_is_never_asked_about() {
    let shown = "<p>See<img src=\"cid:chart@example.org\" alt=\"shown\" width=\"120\"></p>";
    for hider in HIDERS {
        let html = format!("{}{shown}", hidden_img(hider, "src=\"cid:chart@example.org\" alt=\"hidden\" width=\"30\""));
        let (asked, pictures) = asked_full(&html);
        assert_eq!(asked, [("chart@example.org".to_string(), "shown".to_string(), Some(120))], "{html}");
        assert_eq!(pictures, [1], "{html}");
        // Alone, it is no picture of the text.
        let html = format!("<p>a</p>{}", hidden_img(hider, "src=\"cid:chart@example.org\""));
        let (asked, pictures) = asked_full(&html);
        assert!(asked.is_empty() && pictures.is_empty(), "{html}: {asked:?} {pictures:?}");
    }
}

/// Thirty and more `<img>`s the text leaves out, each its own Content-ID, ahead of one it shows:
/// only the one it shows is asked about.
#[test]
fn many_imgs_the_text_leaves_out_are_never_asked_about() {
    let hidden: String = (0..40).map(|i| format!("<img src=\"cid:image{i:03}.png@01DA2B3C\">")).collect();
    for wrap in ["<div hidden>{}</div>", "<div style=\"display:none\">{}</div>", "<template>{}</template>"] {
        let html = format!("{}<p>See<img src=\"cid:pic-1048576.x\" alt=\"shown\"></p>", wrap.replace("{}", &hidden));
        let (asked, pictures) = asked_full(&html);
        assert_eq!(asked, [("pic-1048576.x".to_string(), "shown".to_string(), None)], "{wrap}");
        assert_eq!(pictures, [1], "{wrap}");
    }
}

/// The first `src` of an `<img>` is the picture the text shows, as in a browser and in the reading
/// of the text: the one asked about (#2579, review of #2764), and the other is never asked about.
/// So too for `alt` and `width`.
#[test]
fn the_first_src_of_an_img_is_the_one_asked_about() {
    let cases = [
        "<p><img src=\"cid:a@example.org\" src=\"cid:b@example.org\"></p>",
        "<p><img SRC='cid:a@example.org' alt=\"A\" src=\"cid:b@example.org\" alt=\"B\"></p>",
        "<p><img src=cid:a@example.org src=cid:b@example.org width=\"10\" width=\"20\"></p>",
    ];
    for html in cases {
        let (asked, pictures) = asked_full(html);
        assert_eq!(asked.len(), 1, "{html}: {asked:?}");
        assert_eq!(asked[0].0, "a@example.org", "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
    assert_eq!(asked_full(cases[1]).0[0].1, "A");
    assert_eq!(asked_full(cases[2]).0[0].2, Some(10));
    // A first `src` the reading takes for no picture (not `cid:`) is not passed over for a later
    // one that is.
    let (asked, pictures) = asked_full("<p><img src=\"https://example.org/a.png\" src=\"cid:b@example.org\"></p>");
    assert!(asked.is_empty() && pictures.is_empty(), "{asked:?}");
}

/// An `<img>` the reading of the text leaves out for its size alone (two pixels or less, as a
/// tracker is) is asked about, said to be small: a picture of this program's may be that small
/// (its owner made it so), and whoever answers knows whose it is. Hidden as well, it is not.
#[test]
fn a_picture_left_out_for_its_size_alone_is_asked_about_as_small() {
    let mut asked: Vec<(String, bool)> = Vec::new();
    let html = "<p>a<img src=\"cid:pic-1048576.x\" width=\"1\">b<img src=\"cid:c@x\" style=\"height:2px\">c<img src=\"cid:d@x\" width=\"3\">\
                <img hidden src=\"cid:e@x\" width=\"1\"></p><div style=\"display:none\"><img src=\"cid:f@x\" width=\"1\"></div>";
    let back = from_html_with_pictures(html, &mut |img| {
        asked.push((img.cid.clone(), img.small));
        u32::try_from(asked.len()).ok()
    });
    let want = [("pic-1048576.x", true), ("c@x", true), ("d@x", false)].map(|(cid, small)| (cid.to_string(), small));
    assert_eq!(asked, want);
    assert_eq!(back.pictures(), [1, 2, 3], "each where it was");
}
