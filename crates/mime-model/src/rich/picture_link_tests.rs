// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A link on a picture goes out with it: around its `<img>` in the text, and around a signature's
//! picture beside or above the words. A draft of this program's reads it back onto the picture.

use mailcraft_model::rich::{Format, ListKind, Paragraph, RichText, Run, Style};
use mailcraft_model::signature::{Layout, Picture, Signature};

use super::{Img, from_html_with_pictures, signature_html, to_html, to_html_with};

/// A link address with a character that is escaped in HTML.
const STUDIO: &str = "https://lumen.example/studio?a=1&b=2";
/// [`STUDIO`] as an attribute holds it.
const STUDIO_HTML: &str = "https://lumen.example/studio?a=1&amp;b=2";

fn linked(url: &str) -> Style {
    Style { link: Some(url.into()), ..Style::default() }
}

fn logo() -> Img {
    Img { content_id: "pic-1@mailcraft.invalid".into(), width: Some(96), alt: "Lumen Studio logo".into() }
}

/// `See `, picture 1 in `style`, ` here`.
fn text_with_picture(style: Style) -> RichText {
    RichText::from_paragraphs(vec![Paragraph::new(vec![Run::plain("See "), Run::picture(1, style), Run::plain(" here")], ListKind::None)])
}

/// A PNG's signature and a few bytes.
fn png() -> Vec<u8> {
    b"\x89PNG\r\n\x1a\nIHDR".to_vec()
}

/// A signature with its logo first and a link on the logo, put on as the editor's Link does with
/// the logo selected.
fn linked_logo_signature(layout: Layout) -> Signature {
    let mut sig = Signature::plain_text("Work", "Avery Quinn\nLumen Studio");
    let id = sig.add_picture("lumen-logo.png", png(), Some("Lumen Studio logo"), Some(0)).unwrap();
    let mut body = sig.body().clone();
    body.format(0, 1, &Format::Link(Some(STUDIO.into()))).unwrap();
    sig.set_body(body).unwrap();
    sig.layout = layout;
    let lead = &sig.body().paragraphs()[0].runs[0];
    assert_eq!((lead.picture, lead.style.link.as_deref()), (Some(id), Some(STUDIO)), "the signature holds the link on its logo");
    sig
}

#[test]
fn a_linked_picture_in_the_text_goes_out_inside_its_link() {
    let html = to_html_with(&text_with_picture(linked(STUDIO)), &|id| (id == 1).then(logo));
    assert_eq!(
        html,
        format!(
            "<div>See <a href=\"{STUDIO_HTML}\"><img src=\"cid:pic-1@mailcraft.invalid\" width=\"96\" alt=\"Lumen Studio logo\" style=\"border:0\"></a> here</div>\r\n"
        )
    );
}

#[test]
fn a_picture_link_is_written_only_for_a_picture_written_and_an_address_the_model_accepts() {
    let plain = to_html_with(&text_with_picture(Style::default()), &|_| Some(logo()));
    assert!(!plain.contains("<a "), "{plain}");
    // An address the model refuses is not written: the picture goes out as one without a link.
    assert_eq!(to_html_with(&text_with_picture(linked("javascript:alert(1)")), &|_| Some(logo())), plain);
    // A picture left out leaves no empty link behind.
    assert_eq!(to_html(&text_with_picture(linked(STUDIO))), to_html(&text_with_picture(Style::default())));
}

#[test]
fn a_linked_logo_beside_or_above_the_signature_goes_out_inside_its_link() {
    let cid = |p: &Picture| format!("sig-{}@mailcraft.invalid", p.id);
    let img = "<img src=\"cid:sig-1@mailcraft.invalid\" alt=\"Lumen Studio logo\" style=\"border:0\">";
    let left = signature_html(&linked_logo_signature(Layout::PictureLeft), &cid);
    assert!(
        left.starts_with(&format!(
            "<table cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr><td style=\"vertical-align:top;padding-right:12px\"><a href=\"{STUDIO_HTML}\">{img}</a></td>"
        )),
        "{left}"
    );
    // The link is the logo's alone: the words beside it have none.
    assert_eq!(left.matches("<a href=").count(), 1, "{left}");
    let above = signature_html(&linked_logo_signature(Layout::PictureAbove), &cid);
    assert!(
        above.starts_with(&format!("<div><a href=\"{STUDIO_HTML}\">{img}</a></div>\r\n<div>Avery Quinn</div>\r\n<div>Lumen Studio</div>")),
        "{above}"
    );
    assert_eq!(above.matches("<a href=").count(), 1, "{above}");
    // In the line, as it stands in the text.
    let inline = signature_html(&linked_logo_signature(Layout::Inline), &cid);
    assert!(inline.starts_with(&format!("<div><a href=\"{STUDIO_HTML}\">{img}</a>Avery Quinn</div>")), "{inline}");
}

#[test]
fn a_draft_reads_the_link_back_onto_its_picture() {
    let text = text_with_picture(linked(STUDIO));
    let html = to_html_with(&text, &|id| (id == 1).then(logo));
    let back = from_html_with_pictures(&html, &mut |img| (img.cid == "pic-1@mailcraft.invalid").then_some(1));
    let picture = back.paragraphs().iter().flat_map(|p| &p.runs).find(|r| r.picture == Some(1)).expect("the picture comes back");
    assert_eq!(picture.style.link.as_deref(), Some(STUDIO), "{html}");
    // And the words beside it come back without it.
    assert_eq!(back, text, "{html}");
}
