// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A link on a picture in the plain-text part: its address after the picture's description, as a
//! text link's goes after its text.

use super::*;

const STUDIO: &str = "https://lumen.example/studio";

fn linked(url: &str) -> Style {
    Style { link: Some(url.into()), ..Style::default() }
}

/// `See `, picture 1 in `style`, ` here`.
fn text_with_picture(style: Style) -> RichText {
    RichText::from_paragraphs(vec![Paragraph::new(vec![Run::plain("See "), Run::picture(1, style), Run::plain(" here")], ListKind::None)])
}

fn logo(id: u32) -> Option<String> {
    (id == 1).then(|| "Lumen Studio logo".to_string())
}

#[test]
fn a_linked_picture_s_address_follows_its_description_in_plain_text() {
    assert_eq!(text_with_picture(linked(STUDIO)).to_plain_with(logo), format!("See [Lumen Studio logo] <{STUDIO}> here"));
    // Without a link, as before.
    assert_eq!(text_with_picture(Style::default()).to_plain_with(logo), "See [Lumen Studio logo] here");
}

#[test]
fn a_picture_s_address_is_written_only_after_its_description_and_only_where_the_html_has_it() {
    let text = text_with_picture(linked(STUDIO));
    // A picture left out leaves no address behind.
    assert_eq!(text.to_plain_with(|_| None), "See  here");
    assert_eq!(text.to_plain(), "See  here");
    // A description that already says the address is not followed by it again.
    assert_eq!(text.to_plain_with(|_| Some("lumen.example/studio".into())), "See [lumen.example/studio] here");
    // An address the HTML part doesn't write (a quoted original's `cid:` link) isn't written here.
    assert_eq!(text_with_picture(linked("cid:logo@lumen.example")).to_plain_with(logo), "See [Lumen Studio logo] here");
}

#[test]
fn a_description_or_link_text_that_differs_from_the_address_past_its_host_is_followed_by_it() {
    // `/SALE` and `/sale` can be different pages: only the scheme and host are the same in either
    // case.
    let sale = "https://lumen.example/sale";
    let text = text_with_picture(linked(sale));
    assert_eq!(text.to_plain_with(|_| Some("lumen.example/SALE".into())), format!("See [lumen.example/SALE] <{sale}> here"));
    let words = |shown: &str| RichText::from_paragraphs(vec![Paragraph::new(vec![Run::new(shown, linked(sale))], ListKind::None)]);
    assert_eq!(words("lumen.example/SALE").to_plain(), format!("lumen.example/SALE <{sale}>"));
    // A scheme, host or mail address in other capitals still says the address, as before.
    assert_eq!(text.to_plain_with(|_| Some("HTTPS://Lumen.Example/sale".into())), "See [HTTPS://Lumen.Example/sale] here");
    assert_eq!(words("Lumen.Example/sale").to_plain(), "Lumen.Example/sale");
    let ada =
        |shown: &str| RichText::from_paragraphs(vec![Paragraph::new(vec![Run::new(shown, linked("mailto:ada@lumen.example"))], ListKind::None)]);
    assert_eq!(ada("Ada@Lumen.example").to_plain(), "Ada@Lumen.example");
}

#[test]
fn a_description_or_link_text_whose_user_name_differs_from_the_address_s_is_followed_by_it() {
    // `Alice@` and `alice@` can be different accounts: a user name before the host is compared
    // letter for letter, as the path is, with or without the scheme.
    let alice = "https://alice@lumen.example/studio";
    let text = text_with_picture(linked(alice));
    for shown in ["https://Alice@lumen.example/studio", "Alice@lumen.example/studio"] {
        assert_eq!(text.to_plain_with(|_| Some(shown.into())), format!("See [{shown}] <{alice}> here"));
        let words = RichText::from_paragraphs(vec![Paragraph::new(vec![Run::new(shown, linked(alice))], ListKind::None)]);
        assert_eq!(words.to_plain(), format!("{shown} <{alice}>"));
    }
    // The same user name at a host in other capitals still says the address.
    assert_eq!(text.to_plain_with(|_| Some("HTTPS://alice@Lumen.Example/studio".into())), "See [HTTPS://alice@Lumen.Example/studio] here");
    assert_eq!(text.to_plain_with(|_| Some("alice@Lumen.Example/studio".into())), "See [alice@Lumen.Example/studio] here");
}
