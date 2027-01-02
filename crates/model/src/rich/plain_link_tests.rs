// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A text link's address in the plain-text part: written only where the HTML part writes the
//! link, an address [`safe_link`] accepts, and trimmed as it is there.
//!
//! [`RichText::from_paragraphs`], [`PastedTable::new`] and the edits already clean every link they
//! take in, so the text here is built past them, as given: what these check is the plain part's own
//! rule, not the cleaning before it.

use super::*;

const STUDIO: &str = "https://lumen.example/studio";
const PADDED: &str = "  https://lumen.example/  ";

fn linked(url: &str) -> Style {
    Style { link: Some(url.into()), ..Style::default() }
}

/// `See `, then `shown` linked to `url`, the link kept as given.
fn words(shown: &str, url: &str) -> RichText {
    RichText { paragraphs: vec![Paragraph::new(vec![Run::plain("See "), Run::new(shown, linked(url))], ListKind::None)] }
}

/// A table of one cell holding `shown` linked to `url`, the link kept as given.
fn cell(shown: &str, url: &str) -> PastedTable {
    let cell = TableCell {
        lines: vec![vec![CellText { text: shown.into(), style: linked(url) }]],
        header: false,
        colspan: 1,
        rowspan: 1,
        background: None,
        alignment: CellAlignment::Left,
    };
    PastedTable { columns: 1, rows: vec![vec![cell]], size: 0 }
}

#[test]
fn a_text_link_the_html_part_leaves_out_has_no_address_in_plain_text() {
    let plain: Vec<String> = ["javascript:alert(1)", "cid:logo@lumen.example"].iter().map(|url| words("the logo", url).to_plain()).collect();
    assert_eq!(plain, ["See the logo", "See the logo"]);
    // A link the HTML part writes still has its address after its words.
    assert_eq!(words("the studio", STUDIO).to_plain(), format!("See the studio <{STUDIO}>"));
}

#[test]
fn a_table_cell_s_link_the_html_part_leaves_out_has_no_address_in_plain_text() {
    let plain: Vec<String> = ["javascript:alert(1)", "cid:logo@lumen.example"].iter().map(|url| cell("the logo", url).plain()).collect();
    assert_eq!(plain, ["the logo", "the logo"]);
    assert_eq!(cell("the studio", STUDIO).plain(), format!("the studio <{STUDIO}>"));
}

#[test]
fn a_text_link_s_address_is_trimmed_in_plain_text_as_in_the_html() {
    assert_eq!(words("the studio", PADDED).to_plain(), "See the studio <https://lumen.example/>");
    // Words that say the trimmed address say the link's address.
    assert_eq!(words("https://lumen.example/", PADDED).to_plain(), "See https://lumen.example/");
    assert_eq!(words("lumen.example/", PADDED).to_plain(), "See lumen.example/");
}

#[test]
fn a_table_cell_s_link_address_is_trimmed_in_plain_text_as_in_the_html() {
    assert_eq!(cell("the studio", PADDED).plain(), "the studio <https://lumen.example/>");
    assert_eq!(cell("https://lumen.example/", PADDED).plain(), "https://lumen.example/");
    assert_eq!(cell("lumen.example/", PADDED).plain(), "lumen.example/");
}
