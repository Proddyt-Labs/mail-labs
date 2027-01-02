// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft or a paste read back with its pictures (#2579, review of #2764): the reading of the
//! text decides which `<img>` stands for a picture, and the text then read is the one that reading
//! shows. The tags stay in the HTML while it is read, so a rule of the message's style sheet that
//! names an `<img>` (`img + span`, `:first-child`) hides and shows what it did. A copy of a
//! picture too small to show takes nothing from the copy the text shows. A pasted `data:` picture
//! is taken by its first `src` and only where the reading draws it, and keeps the rest of its tag.

use super::*;

/// The text and the pictures of `html` read back, each `<img>` asked about taken under a new id,
/// from 1.
fn back(html: &str) -> (String, Vec<u32>) {
    let mut n = 0u32;
    let back = from_html_with_pictures(html, &mut |_| {
        n += 1;
        Some(n)
    });
    (back.text(), back.pictures())
}

/// A rule that hides what follows an `<img>` hides it still once the `<img>` is a picture of the
/// text: the hidden text never comes into the editor, to be sent on the next save.
#[test]
fn a_rule_naming_an_img_hides_what_it_hid() {
    let html = "<style>img + span{display:none}</style><div><img src=\"cid:a@x\"><span>secret<img src=\"cid:b@x\"></span></div>";
    let (text, pictures) = back(html);
    assert!(!text.contains("secret"), "{text:?}");
    assert_eq!(pictures, [1]);
}

/// A rule that hides an element only when no `<img>` comes before it (it is the first or only
/// child) hides nothing here: the text and the picture in it stay.
#[test]
fn a_rule_an_img_keeps_from_matching_hides_nothing() {
    for html in [
        "<style>span:first-child{display:none}</style><div><img src=\"cid:a@x\"><span>t<img src=\"cid:b@x\"></span></div>",
        "<style>div:only-child{display:none}</style><section><img src=\"cid:a@x\"><div>t<img src=\"cid:b@x\"></div></section>",
        "<style>span:nth-child(1){display:none}</style><div><img src=\"cid:a@x\"><span>t<img src=\"cid:b@x\"></span></div>",
    ] {
        let (text, pictures) = back(html);
        assert!(text.contains('t'), "{html}: {text:?}");
        assert_eq!(pictures, [1, 2], "{html}");
    }
}

/// The `alt` and `width` of each `<img>` that `claim` is asked about while `html` is read back,
/// with whether it is small, and the pictures the text then holds.
fn asked(html: &str) -> (Vec<(String, Option<u16>, bool)>, Vec<u32>) {
    let mut asked = Vec::new();
    let back = from_html_with_pictures(html, &mut |img| {
        asked.push((img.alt.clone(), img.width, img.small));
        Some(1)
    });
    (asked, back.pictures())
}

/// A copy of a picture two pixels wide, beside one the text shows of the same Content-ID, is not
/// asked about: the one the text shows describes the picture, and the small copy, which the text
/// doesn't show, doesn't stand in it.
#[test]
fn a_tiny_copy_of_a_picture_the_text_shows_describes_nothing() {
    let tiny = "<img src=\"cid:pic-1048576.x\" width=\"2\" alt=\"tiny\">";
    let shown = "<img src=\"cid:pic-1048576.x\" width=\"300\" alt=\"Chart\">";
    for html in [format!("<p>{tiny}{shown}</p>"), format!("<p>{shown}{tiny}</p>"), format!("<p>{tiny}</p><p>{shown}</p>")] {
        let (asked, pictures) = asked(&html);
        assert_eq!(asked, [("Chart".to_string(), Some(300), false)], "{html}");
        assert_eq!(pictures, [1], "{html}");
    }
    // Alone, it is asked about, said to be small.
    let (asked, pictures) = asked(&format!("<p>{tiny}</p>"));
    assert_eq!(asked, [("tiny".to_string(), Some(2), true)]);
    assert_eq!(pictures, [1]);
}

const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";

/// The Content-IDs that `claim` is asked about while pasted `html` is read, each taken under a
/// new id from 1, and the pictures and text then read.
fn pasted(html: &str) -> (Vec<String>, Vec<u32>, String) {
    let mut asked = Vec::new();
    let back = from_html_with_pasted_pictures(html, false, &mut |img| {
        asked.push(img.cid.clone());
        u32::try_from(asked.len()).ok()
    });
    (asked, back.pictures(), back.text())
}

/// Of a pasted `<img>` with two `src`s, the first is the picture the reading shows: a `data:` one
/// only after it is never taken.
#[test]
fn a_pasted_img_is_taken_by_its_first_src() {
    let html = format!("<p>a<img src=\"https://example.org/a.png\" src=\"{PNG}\">b</p>");
    let (out, found) = data_pictures_as_cid(&html);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(out, html);
    let html = format!("<p>a<img src=\"{PNG}\" src=\"https://example.org/a.png\">b</p>");
    let (out, found) = data_pictures_as_cid(&html);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].src, PNG);
    assert_eq!(pasted(&out).0, ["pasted-0"]);
}

/// A pasted `data:` picture the reading leaves out (hidden itself or by what holds it, in a
/// `<template>`) is never given an address, nor taken: it would show what the paste hid. Nor
/// does it take a place another picture needs.
#[test]
fn a_pasted_picture_the_text_leaves_out_is_never_taken() {
    for hider in [
        "<img hidden style=\"display:none\" src=\"{}\">",
        "<img hidden src=\"{}\">",
        "<img style=\"display:none\" src=\"{}\">",
        "<style>.gone{display:none}</style><img class=\"gone\" src=\"{}\">",
        "<span hidden><img src=\"{}\"></span>",
        "<template><img src=\"{}\"></template>",
    ] {
        let html = format!("<p>a{}b</p>", hider.replace("{}", PNG));
        let (out, found) = data_pictures_as_cid(&html);
        assert!(found.is_empty(), "{html}: {found:?}");
        let (asked, pictures, _) = pasted(&out);
        assert!(asked.is_empty() && pictures.is_empty(), "{html}: {asked:?} {pictures:?}");
        // Ahead of as many as are taken, and one shown after them: that one is taken.
        let hidden = hider.replace("{}", PNG).repeat(MAX_DATA_IMGS);
        let html = format!("<p>a{hidden}b<img src=\"{PNG}\" alt=\"shown\"></p>");
        let (out, found) = data_pictures_as_cid(&html);
        assert_eq!(found.iter().map(|f| f.alt.as_str()).collect::<Vec<_>>(), ["shown"], "{hider}");
        assert_eq!(pasted(&out).0, ["pasted-0"], "{hider}");
    }
}

/// A pasted `data:` picture keeps its tag as written but for its address, so the message's style
/// sheet matches as it did: a rule naming the picture's class hides what it hid.
#[test]
fn a_pasted_picture_keeps_the_rest_of_its_tag() {
    let html = format!("<p><img class=\"logo\" src=\"{PNG}\" alt=\"Logo\" width=\"40\"></p>");
    let (out, found) = data_pictures_as_cid(&html);
    assert_eq!(out, "<p><img class=\"logo\" src=\"cid:pasted-0\" alt=\"Logo\" width=\"40\"></p>");
    assert_eq!((found[0].alt.as_str(), found[0].width), ("Logo", Some(40)));
    let html = format!("<style>img.logo + span{{display:none}}</style><p><img class=\"logo\" src=\"{PNG}\"><span>secret</span>shown</p>");
    let (out, _) = data_pictures_as_cid(&html);
    let (asked, pictures, text) = pasted(&out);
    assert_eq!((asked.len(), pictures.len()), (1, 1));
    assert!(!text.contains("secret") && text.contains("shown"), "{text:?}");
}

/// What a paste's `claim` is asked about and takes, as `pasted_pictures::read` takes it (each
/// address it gave once, by the pictures it listed): the `alt` of each `<img>` taken, and the text
/// then read, each picture in it as [`OBJECT`].
fn pasted_once(html: &str) -> (Vec<String>, String) {
    let (out, found) = data_pictures_as_cid(html);
    let (mut taken, mut used) = (Vec::new(), std::collections::HashSet::new());
    let back = from_html_with_pasted_pictures(&out, false, &mut |img| {
        let n = found.iter().position(|f| f.cid == img.cid)?;
        if !used.insert(n) {
            return None;
        }
        taken.push(img.alt.clone());
        u32::try_from(n + 1).ok()
    });
    (taken, back.text())
}

/// A `cid:` the paste wrote itself names no picture of the paste, however it is written: the
/// reading decodes character references and takes out tabs and line breaks before it takes an
/// address, so the check does too. The picture the paste holds stands where its own `<img>` is.
#[test]
fn a_pasted_cid_names_no_pasted_picture_however_written() {
    for stray in ["cid:pasted-0", "c&#105;d:pasted-0", "&#99;id:pasted-0", "ci&#9;d:pasted-0", "c\nid:pasted-0", "cid&#58;pasted-0", " CID:pasted-0"]
    {
        let html = format!("<p><img src=\"{stray}\" alt=\"stray\">x<img src=\"{PNG}\" alt=\"real\"></p>");
        let (taken, text) = pasted_once(&html);
        assert_eq!(taken, ["real"], "{stray}");
        assert_eq!(text, format!("x{OBJECT}"), "{stray}");
    }
}

/// A `cid:` `<img>` the paste wrote itself stays in the HTML that is read, its address one no
/// picture has: a rule of the message's style sheet that counts the `<img>`s (`:first-child`)
/// matches what it matched, and the picture after it still shows.
#[test]
fn a_pasted_cid_keeps_its_place_among_the_imgs() {
    let html = format!("<style>img:first-child{{display:none}}</style><p><img src=\"cid:logo@x\"><img src=\"{PNG}\" alt=\"real\"></p>");
    let (taken, text) = pasted_once(&html);
    assert_eq!(taken, ["real"]);
    assert_eq!(text, OBJECT.to_string());
}

/// Past the pasted pictures given an address ([`MAX_DATA_IMGS`]), a `cid:` the paste wrote itself
/// still names none of them: here not the first, two pixels wide, which a picture shown under the
/// same address would otherwise stand in for.
#[test]
fn a_pasted_cid_past_the_pasted_pictures_names_none_of_them() {
    let more = format!("<img src=\"{PNG}\" alt=\"n\">").repeat(MAX_DATA_IMGS - 1);
    let html = format!("<p><img src=\"{PNG}\" width=\"1\" alt=\"tiny\">{more}x<img src=\"cid:pasted-0\" alt=\"stray\" width=\"300\"></p>");
    let (taken, text) = pasted_once(&html);
    assert!(!taken.iter().any(|alt| alt == "stray"), "{taken:?}");
    assert_eq!(taken.first().map(String::as_str), Some("tiny"), "{taken:?}");
    assert!(text.ends_with('x'), "{text:?}");
}

/// A picture's mark written by the text itself (`&#65532;1&#65532;`, ahead of the `<img>`, in an
/// `alt` read as text) never takes the picture the `<img>` stands for: the picture stands where
/// its `<img>` is, and the mark's digit is text.
#[test]
fn a_mark_the_text_writes_never_moves_a_picture() {
    for forged in ["&#65532;1&#65532;", "&#xfffc;1&#XFFFC;", "<b>&#65532;1&#65532;</b>", "<img alt=\"&#65532;1&#65532;\">"] {
        let html = format!("<p>{forged}x<img src=\"cid:a@x\"></p>");
        let (text, pictures) = back(&html);
        assert_eq!(text, format!("1x{OBJECT}"), "{forged}");
        assert_eq!(pictures, [1], "{forged}");
        // Read as a paste is, by either reading (with and without the cells of a table kept).
        for tables in [false, true] {
            let back = from_html_with_pasted_pictures(&html, tables, &mut |_| Some(1));
            assert_eq!(back.text(), format!("1x{OBJECT}"), "{forged} {tables}");
        }
    }
}
