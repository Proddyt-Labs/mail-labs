// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A link put on a picture with Message › Include › Link goes out with it: a picture in the text
//! of a message (and in its draft), and a signature's logo, as File › Signatures makes it. In the
//! HTML the picture is inside its link; in the plain-text part the address follows the picture's
//! description. An original edited as text sends its pictures' links as it sends its words'.

use mailcraft_model::{Address, Attachment, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Session, sample};

const STUDIO: &str = "https://lumen.example/studio";

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn png() -> String {
    mailcraft_charset::base64::STANDARD.encode(b"\x89PNG\r\n\x1a\nIHDR....")
}

/// The link on the first picture of the text being edited.
fn picture_link(s: &Session) -> Option<String> {
    let (body, _) = s.doc()?;
    body.text().paragraphs().iter().flat_map(|p| &p.runs).find(|r| r.picture.is_some())?.style.link.clone()
}

/// Send the message being written, in HTML; the message that went.
fn send(s: &mut Session) -> Message {
    run(s, "compose.formatHtml", json!({}));
    let id = run(s, "compose.send", json!({}))["id"].as_u64().unwrap();
    s.mailbox.message(id).unwrap().clone()
}

/// Save the message being written as a draft, close it and open the draft again.
fn reopen_as_draft(s: &mut Session) {
    run(s, "compose.formatHtml", json!({}));
    run(s, "compose.saveDraft", json!({}));
    let draft = s.compose.as_ref().unwrap().draft.expect("saved");
    run(s, "compose.close", json!({}));
    run(s, "mail.editDraft", json!({"id": draft}));
}

/// The default signature "Logo": a logo, then two lines, with a link on the logo put on in
/// File › Signatures (the logo, the first character, selected, then Link).
fn linked_logo_signature(s: &mut Session) {
    run(s, "signature.set", json!({"name": "Logo", "text": "Avery Quinn\nLumen Studio", "default": true}));
    run(s, "signature.picture.add", json!({"name": "Logo", "data": png(), "file": "lumen-logo.png", "alt": "Lumen Studio logo"}));
    run(s, "signature.open", json!({"name": "Logo"}));
    run(s, "compose.link", json!({"url": STUDIO, "from": 0, "to": 1}));
    assert_eq!(picture_link(s).as_deref(), Some(STUDIO));
    run(s, "signature.save", json!({}));
    run(s, "signature.close", json!({}));
}

#[test]
fn a_link_on_a_signature_logo_goes_out_with_it_whatever_the_layout() {
    let mut s = session();
    linked_logo_signature(&mut s);
    // The signature keeps it.
    let saved = s.mailbox.signature("Logo").unwrap().body().paragraphs()[0].runs[0].clone();
    assert!(saved.picture.is_some() && saved.style.link.as_deref() == Some(STUDIO), "{saved:?}");
    for layout in ["pictureLeft", "pictureAbove", "inline"] {
        run(&mut s, "signature.layout", json!({"name": "Logo", "value": layout}));
        run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Hello"}));
        let m = send(&mut s);
        let html = m.body.html.unwrap();
        assert!(html.contains(&format!("<a href=\"{STUDIO}\"><img src=\"cid:sig-")), "{layout}: {html}");
        assert_eq!(html.matches("<a href=").count(), 1, "{layout}: {html}");
        assert!(m.body.text.contains(&format!("[Lumen Studio logo] <{STUDIO}>")), "{layout}: {}", m.body.text);
    }
}

#[test]
fn a_draft_keeps_the_link_on_a_signature_logo_whatever_the_layout() {
    let mut s = session();
    linked_logo_signature(&mut s);
    for layout in ["pictureLeft", "pictureAbove", "inline"] {
        run(&mut s, "signature.layout", json!({"name": "Logo", "value": layout}));
        run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Hello"}));
        reopen_as_draft(&mut s);
        assert_eq!(picture_link(&s).as_deref(), Some(STUDIO), "{layout}");
        let m = send(&mut s);
        let html = m.body.html.unwrap();
        assert!(html.contains(&format!("<a href=\"{STUDIO}\"><img src=\"cid:")), "{layout}: {html}");
        assert_eq!(html.matches("<a href=").count(), 1, "{layout}: {html}");
        assert!(m.body.text.contains(&format!("[Lumen Studio logo] <{STUDIO}>")), "{layout}: {}", m.body.text);
    }
}

#[test]
fn a_link_on_a_picture_in_the_message_goes_out_and_stays_in_its_draft() {
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    let end = s.compose.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": 0, "to": end}));
    run(&mut s, "compose.type", json!({"text": "Hello world"}));
    run(&mut s, "compose.select", json!({"from": 5}));
    run(&mut s, "insert.picture", json!({"data": png(), "file": "chart.png", "alt": "Sales"}));
    run(&mut s, "compose.link", json!({"url": STUDIO, "from": 5, "to": 6}));
    assert_eq!(picture_link(&s).as_deref(), Some(STUDIO));
    // Saved as a draft and opened again, the picture still has its link.
    reopen_as_draft(&mut s);
    assert_eq!(picture_link(&s).as_deref(), Some(STUDIO));
    let m = send(&mut s);
    let html = m.body.html.unwrap();
    assert!(html.contains(&format!("<a href=\"{STUDIO}\"><img src=\"cid:pic-")), "{html}");
    assert_eq!(html.matches("<a href=").count(), 1, "{html}");
    assert!(m.body.text.starts_with(&format!("Hello[Sales] <{STUDIO}> world")), "{}", m.body.text);
}

/// A message in HTML with two pictures, each inside a link: one to a web page, and one to the
/// picture's own part (`cid:`), which is not an address a message links to.
fn newsletter(s: &mut Session) -> Id {
    let inbox = s.mailbox.inbox().unwrap();
    let account = s.mailbox.accounts[0].id;
    let part = |name: &str, cid: &str, n: u8| Attachment {
        content_id: cid.into(),
        inline: true,
        ..Attachment::new(name, "image/png", [b"\x89PNG\r\n\x1a\n".as_slice(), &[n]].concat())
    };
    let html = "<html><body><p>Our news</p><a href=\"https://shop.example/sale\"><img src=\"cid:sale@shop.example\" alt=\"Sale\"></a>\
<p>Last month</p><a href=\"cid:chart@shop.example\"><img src=\"cid:chart@shop.example\" alt=\"Chart\"></a></body></html>";
    let m = Message {
        account,
        folder: inbox,
        message_id: "news.1@shop.example".into(),
        from: Address::new("Shop", "news@shop.example"),
        to: vec![Address::new("Avery Quinn", "avery@lumen.example")],
        subject: "News".into(),
        date: 1_791_000_000,
        body: mailcraft_model::Body { text: "Our news\n\nLast month".into(), html: Some(html.into()) },
        attachments: vec![part("sale.png", "sale@shop.example", 1), part("chart.png", "chart@shop.example", 2)],
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

#[test]
fn an_edited_original_sends_its_pictures_links_as_it_sends_its_words() {
    let mut s = session();
    let id = newsletter(&mut s);
    run(&mut s, "mail.forward", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({}));
    assert_eq!(s.compose.as_ref().unwrap().body.text().pictures().len(), 2);
    run(&mut s, "compose.set", json!({"to": "maya@lumen.example"}));
    let m = send(&mut s);
    let html = m.body.html.unwrap();
    assert!(html.contains("<a href=\"https://shop.example/sale\"><img src=\"cid:pic-"), "{html}");
    // The link to the picture's own part goes no further than the reader it was written for.
    assert!(!html.contains("href=\"cid:"), "{html}");
    assert_eq!(html.matches("<a href=").count(), 1, "{html}");
    assert!(m.body.text.contains("] <https://shop.example/sale>") && !m.body.text.contains("cid:"), "{}", m.body.text);
}
