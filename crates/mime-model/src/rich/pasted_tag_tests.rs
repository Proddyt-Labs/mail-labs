// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `<img>` tags of pasted HTML as the readings' tokenizer reads them (#2579, review of #2764):
//! what only looks like a tag (in a `<textarea>`, a comment, a style sheet or an attribute's
//! value) is pasted as it was written, an apostrophe in an unquoted value hides no tag after it,
//! and a U+FFFC, which every reading of the paste takes out first, hides no tag either.

use super::*;

const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";

/// Text that only looks like an `<img src="cid:…">` is pasted as it was written, the pictures given
/// an address used up or not: the reading shows it as text (in a `<textarea>`) or not at all, and
/// it holds no address to write over.
#[test]
fn what_only_looks_like_an_img_is_pasted_as_written() {
    let looks = [
        "<textarea><img src=\"cid:example\"></textarea>",
        "<xmp><img src=\"cid:example\"></xmp>",
        "<!-- <img src=\"cid:example\"> -->",
        "<style>/* <img src=\"cid:example\"> */</style>",
        "<div title='<img src=\"cid:example\">'>t</div>",
        "<div title=<img src=cid:example>t</div>",
    ];
    for look in looks {
        let (out, found) = data_pictures_as_cid(look);
        assert_eq!(out, look);
        assert!(found.is_empty(), "{look}");
        // After as many pictures as are given an address.
        let html = format!("{}{look}", format!("<img src=\"{PNG}\">").repeat(MAX_DATA_IMGS));
        let (out, found) = data_pictures_as_cid(&html);
        assert_eq!(found.len(), MAX_DATA_IMGS, "{look}");
        assert!(out.ends_with(look), "{look}: {out}");
    }
}

/// An apostrophe in an unquoted value (`alt=it's`) is the value's, as the reading takes it: the
/// tags after it are still read, so a later `data:` picture is pasted and a `cid:` the paste wrote
/// itself is still written over.
#[test]
fn an_apostrophe_in_an_unquoted_value_hides_no_img_after_it() {
    let html = format!("<p><img alt=it's src=\"cid:a@x\">x<img src=\"{PNG}\" alt=\"real\"></p>");
    let (out, found) = data_pictures_as_cid(&html);
    assert_eq!(found.iter().map(|f| f.alt.as_str()).collect::<Vec<_>>(), ["real"], "{out}");
    assert_eq!(out, "<p><img alt=it's src=\"cid:not-pasted\">x<img src=\"cid:pasted-0\" alt=\"real\"></p>");
    let (out, found) = data_pictures_as_cid("<p><img alt=it's>x<img src=\"cid:pasted-0\"></p>");
    assert!(found.is_empty(), "{out}");
    assert_eq!(out, "<p><img alt=it's>x<img src=\"cid:not-pasted\"></p>");
}

/// The paste is read without U+FFFC, as every reading of it is (`mark_pictures` takes it out
/// first): one inside the end of a comment, a raw-text element or a style sheet keeps no `<img>`
/// after it from being checked, and one in a tag's name, the `src`'s name or ahead of `cid:` keeps
/// no address from being written over. Only the pasted picture's own `<img>` names it.
#[test]
fn a_u_fffc_hides_no_cid_from_the_paste() {
    let forged = "<img src=\"cid:pasted-0\" alt=\"forged\">";
    for wrap in [
        format!("<!-- -{OBJECT}-> {forged} -->"),
        format!("<textarea></text{OBJECT}area>{forged}</textarea>"),
        format!("<xmp></x{OBJECT}mp>{forged}</xmp>"),
        format!("<style></sty{OBJECT}le>{forged}</style>"),
        format!("<img src=\"{OBJECT}cid:pasted-0\" alt=\"forged\">"),
        format!("<{OBJECT}img src=\"cid:pasted-0\" alt=\"forged\">"),
        format!("<img s{OBJECT}rc=\"cid:pasted-0\" alt=\"forged\">"),
    ] {
        let html = format!("<p>{wrap}<img src=\"{PNG}\" alt=\"real\"></p>");
        let (out, found) = data_pictures_as_cid(&html);
        assert_eq!(found.iter().map(|f| f.alt.as_str()).collect::<Vec<_>>(), ["real"], "{wrap}: {out}");
        assert!(!out.contains(OBJECT), "{out}");
        assert_eq!(out.matches("cid:pasted-0").count(), 1, "{wrap}: {out}");
        assert!(out.contains("<img src=\"cid:pasted-0\" alt=\"real\">"), "{wrap}: {out}");
    }
}
