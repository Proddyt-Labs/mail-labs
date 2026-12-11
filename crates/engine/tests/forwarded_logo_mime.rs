// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Issue1632: a valid CID picture labelled attachment stays in the forwarded HTML, while
//! ordinary files keep their bytes and disposition through saving, reopening and MIME output.

use std::io::Cursor;
use std::sync::Arc;

use mailcraft_engine::{Session, sample};
use mailcraft_model::{Id, Message};
use serde_json::{Value, json};

const CID: &str = "logo@source.example";
const PDF: &[u8] = b"%PDF-1.4\nSynthetic menu bytes; no private document.\n%%EOF\n";

type Expected = Vec<(&'static str, Vec<u8>, bool)>;

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let image = image::RgbaImage::from_pixel(1, 1, image::Rgba(color));
    image::DynamicImage::ImageRgba8(image).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

fn run(s: &mut Session, command: &str, params: Value) -> Value {
    s.run(command, &params).unwrap_or_else(|e| panic!("{command}: {e}"))
}

fn incoming(duplicate: bool, hidden: bool) -> (Session, Id, Expected) {
    let now = 1_791_993_600;
    let mut s = Session::at(sample::mailbox(now, 0), now, 0);
    let mut expected =
        vec![("logo.png", png([32, 96, 160, 255]), true), ("menu.pdf", PDF.to_vec(), false), ("photo.png", png([200, 80, 16, 255]), false)];
    if duplicate {
        expected.push(("second-logo.png", png([24, 180, 72, 255]), false));
    }
    if hidden {
        expected.push(("hidden.png", png([120, 32, 160, 255]), false));
    }
    let mut html = format!("<p>Original message <img src=\"cid:{CID}\"></p>");
    if hidden {
        html.push_str("<div style=\"display:none\"><img src=\"cid:hidden@source.example\"></div>");
    }
    let attachments = expected
        .iter()
        .map(|(name, data, _)| mailcraft_mime::Attachment {
            name: (*name).into(),
            mime: if *name == "menu.pdf" { "application/pdf" } else { "image/png" }.into(),
            content_id: match *name {
                "logo.png" | "second-logo.png" => CID,
                "hidden.png" => "hidden@source.example",
                _ => "",
            }
            .into(),
            inline: false,
            data: Arc::new(data.clone()),
        })
        .collect();
    // Use the raw MIME writer: no model projection can repair the intentionally wrong disposition.
    let raw = mailcraft_mime::Message {
        from: mailcraft_mime::Address { name: "Synthetic sender".into(), email: "sender@source.example".into() },
        to: vec![mailcraft_mime::Address { name: "Avery".into(), email: "avery@lumen.example".into() }],
        subject: "Forwarded logo and files".into(),
        date: now,
        body: mailcraft_mime::Body { text: "Original message".into(), html: Some(html) },
        attachments,
        ..Default::default()
    };
    let wire = mailcraft_mime::write(&raw, &mailcraft_mime::WriteOptions::default());
    let text = String::from_utf8_lossy(&wire);
    assert!(text.contains("Content-Disposition: attachment; filename=\"logo.png\""));
    assert!(text.contains(&format!("Content-ID: <{CID}>")));
    let mut source = mailcraft_mime_model::parse(&wire);
    // Also cover mail kept by an older reader, before normalization of the sender's
    // attachment disposition. Do not rely on the current parser repairing this flag.
    for attachment in &mut source.attachments {
        attachment.inline = false;
    }
    source.account = s.mailbox.accounts[0].id;
    source.folder = s.mailbox.inbox().unwrap();
    let id = s.mailbox.add_message(source).unwrap();
    (s, id, expected)
}

fn assert_wire(message: &Message, expected: &Expected) {
    let bytes = mailcraft_mime_model::write(message, &mailcraft_mime_model::WriteOptions::default());
    let wire = String::from_utf8_lossy(&bytes);
    assert!(wire.contains("Content-Type: multipart/mixed;"));
    assert!(wire.contains("Content-Type: multipart/related;"));
    assert_eq!(wire.matches("Content-Disposition: inline; filename=\"logo.png\"").count(), 1);
    let parsed = mailcraft_mime::parse(&bytes);
    let html = parsed.body.html.as_deref().unwrap();
    assert!(html.contains(&format!("cid:{CID}")), "{html}");
    assert_eq!(parsed.attachments.len(), expected.len());
    for (name, data, inline) in expected {
        let parts: Vec<_> = parsed.attachments.iter().filter(|a| a.name == *name).collect();
        assert_eq!(parts.len(), 1, "exactly one copy of {name}");
        let part = parts[0];
        assert_eq!(part.data.as_slice(), data.as_slice(), "{name}: exact decoded MIME bytes");
        assert_eq!(part.inline, *inline, "{name}: MIME disposition");
        assert_eq!(
            parsed.attachments.iter().filter(|a| a.data.as_slice() == data.as_slice()).count(),
            1,
            "{name}: bytes are not duplicated under another name"
        );
        if *inline {
            assert_eq!(part.content_id, CID);
        } else {
            assert!(wire.contains(&format!("Content-Disposition: attachment; filename=\"{name}\"")));
        }
    }
    assert_eq!(parsed.attachments.iter().filter(|a| a.inline && a.content_id == CID).count(), 1);
}

fn round_trip(duplicate: bool, hidden: bool, without_local_metadata: bool) {
    let (mut s, source, expected) = incoming(duplicate, hidden);
    let before = s.mailbox.message(source).unwrap().clone();
    let compose = run(&mut s, "mail.forward", json!({"id": source}))["compose"].as_u64().unwrap();
    let current = s.compose.as_ref().unwrap();
    assert!(current.quote.as_ref().unwrap().html.contains(&format!("cid:{CID}")));
    // A picture belongs to one container only: not copied into both quote and ordinary files.
    let pictures = &current.quote.as_ref().unwrap().pictures;
    for (name, data, _) in &expected {
        assert_eq!(
            pictures.iter().chain(current.attachments.iter()).filter(|a| a.data.as_slice() == data.as_slice()).count(),
            1,
            "{name}: initial forward"
        );
    }
    run(&mut s, "compose.set", json!({"compose": compose, "to": "recipient@example.org"}));
    let draft = run(&mut s, "compose.saveDraft", json!({"compose": compose}))["draft"].as_u64().unwrap();
    assert_wire(s.mailbox.message(draft).unwrap(), &expected);
    if without_local_metadata {
        // A server or older draft may retain the quote marker without local answer metadata.
        s.mailbox.message_mut(draft).unwrap().answers = None;
    }
    run(&mut s, "compose.close", json!({"compose": compose}));
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    assert_wire(s.mailbox.message(sent).unwrap(), &expected);
    let original = s.mailbox.message(source).unwrap();
    assert_eq!(original.body, before.body);
    assert_eq!(original.attachments, before.attachments, "the received message is not rewritten");
}

#[test]
fn a_mislabelled_cid_logo_and_ordinary_files_survive_a_saved_forward_on_the_wire() {
    round_trip(false, false, false);
}

#[test]
fn a_forward_draft_does_not_promote_a_second_picture_with_the_same_cid() {
    for without_local_metadata in [false, true] {
        round_trip(true, false, without_local_metadata);
    }
}

#[test]
fn a_forward_draft_keeps_an_undrawn_picture_as_an_ordinary_file() {
    round_trip(false, true, false);
}

#[test]
fn removing_the_quoted_original_drops_its_logo_and_keeps_the_ordinary_files() {
    let (mut s, source, expected) = incoming(false, false);
    run(&mut s, "mail.forward", json!({"id": source}));
    // Quote is an edit primitive; this does not add a new UI command to the PR.
    s.compose.as_mut().unwrap().quote = None;
    run(&mut s, "compose.set", json!({"to": "recipient@example.org"}));
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let bytes = mailcraft_mime_model::write(s.mailbox.message(sent).unwrap(), &mailcraft_mime_model::WriteOptions::default());
    let parsed = mailcraft_mime::parse(&bytes);
    assert!(!parsed.body.html.as_deref().unwrap_or_default().contains(CID));
    let expected: Vec<_> = expected.into_iter().filter(|(name, _, _)| *name != "logo.png").collect();
    assert_eq!(parsed.attachments.len(), expected.len());
    for (name, data, _) in expected {
        let file = parsed.attachments.iter().find(|a| a.name == name).unwrap();
        assert_eq!(file.data.as_slice(), data.as_slice());
        assert!(!file.inline);
    }
}

#[test]
fn a_plain_forward_keeps_its_quoted_logo_for_switching_back_to_html() {
    for restore_html in [false, true] {
        let (mut s, source, expected) = incoming(false, false);
        run(&mut s, "mail.forward", json!({"id": source}));
        run(&mut s, "compose.set", json!({"to": "recipient@example.org"}));
        run(&mut s, "compose.formatPlain", json!({}));
        assert!(s.compose.as_ref().unwrap().has_pictures());
        let draft = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
        run(&mut s, "compose.close", json!({}));
        run(&mut s, "mail.editDraft", json!({"id": draft}));
        assert!(s.compose.as_ref().unwrap().has_pictures());
        if restore_html {
            run(&mut s, "compose.formatHtml", json!({}));
        }
        let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
        let message = s.mailbox.message(sent).unwrap();
        if restore_html {
            assert_wire(message, &expected);
        } else {
            // In Plain Text a forward carries the logo too, as an ordinary file (#2424).
            assert!(message.body.html.is_none());
            assert_eq!(message.attachments.len(), expected.len());
            for (name, data, _) in expected {
                let part = message.attachments.iter().find(|a| a.name == name).unwrap();
                assert_eq!(part.data.as_slice(), data.as_slice());
                assert!(!part.inline);
            }
        }
    }
}
