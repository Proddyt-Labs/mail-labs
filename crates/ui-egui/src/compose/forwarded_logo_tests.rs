// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Forwarded logo presentation uses the composer's actual attachment-strip snapshot.

use super::Shown;
use crate::{MailApp, Services};
use mailcraft_engine::{Session, sample};
use mailcraft_model::{Address, Attachment, Body, Message};
use serde_json::json;
use std::io::Cursor;

#[test]
fn a_forwarded_cid_logo_does_not_get_an_ordinary_attachment_chip() {
    let mut image = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba([32, 96, 160, 255])))
        .write_to(&mut image, image::ImageFormat::Png)
        .unwrap();
    let now = 1_791_993_600;
    let mut session = Session::at(sample::mailbox(now, 0), now, 0);
    let logo = Attachment { content_id: "logo@source.example".into(), inline: false, ..Attachment::new("logo.png", "image/png", image.into_inner()) };
    let message = Message {
        account: session.mailbox.accounts[0].id,
        folder: session.mailbox.inbox().unwrap(),
        from: Address::new("Synthetic sender", "sender@source.example"),
        subject: "Logo and menu".into(),
        date: now,
        body: Body { text: "Original".into(), html: Some("<p>Original <img src=\"cid:logo@source.example\"></p>".into()) },
        attachments: vec![logo, Attachment::new("menu.pdf", "application/pdf", b"%PDF-1.4 synthetic".to_vec())],
        ..Default::default()
    };
    let source = session.mailbox.add_message(message).unwrap();
    session.run("mail.forward", &json!({"id": source})).unwrap();
    let mut app = MailApp::new(session, Services::default());
    assert_eq!(Shown::of(&app).unwrap().attachments.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["menu.pdf"]);
    let draft = app.execute("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    app.execute("compose.close", json!({})).unwrap();
    app.execute("mail.editDraft", json!({"id": draft})).unwrap();
    assert_eq!(Shown::of(&app).unwrap().attachments.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["menu.pdf"]);
    // The first actual attachment chip is the PDF; its command index must not remove the logo.
    app.execute("compose.removeAttachment", json!({"index": 0})).unwrap();
    assert!(Shown::of(&app).unwrap().attachments.is_empty());
    let quote = app.session.compose.as_ref().unwrap().quote.as_ref().unwrap();
    assert!(quote.html.contains("cid:logo@source.example"));
    assert_eq!(quote.pictures.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["logo.png"]);
    app.execute("compose.set", json!({"to": "recipient@example.org"})).unwrap();
    let sent = app.execute("compose.send", json!({})).unwrap()["id"].as_u64().unwrap();
    let wire = mailcraft_mime_model::write(app.session.mailbox.message(sent).unwrap(), &mailcraft_mime_model::WriteOptions::default());
    let parsed = mailcraft_mime_model::parse(&wire);
    assert_eq!(parsed.attachments.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["logo.png"]);
    assert!(parsed.body.html.as_deref().unwrap().contains("cid:logo@source.example"));
}
