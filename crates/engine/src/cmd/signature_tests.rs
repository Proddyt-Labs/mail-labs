// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Signatures through commands (R4.5.1): rich text, pictures, the two defaults, and mailboxes
//! from before there were any of these.

use mailcraft_model::rich::Align;
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Session, sample};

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

#[test]
fn embedded_html_signature_keeps_its_style_and_picture_in_drafts_and_sent_mail() {
    let mut s = session();
    let html = format!(
        "<p style=\"line-height:1.2;margin-top:0pt\"><span style=\"font-family:Verdana;color:#35559A;font-size:11.333333px;font-weight:700\">Avery Quinn</span></p>\
         <p><img src=\"data:image/png;base64,{}\" width=\"179\" height=\"38\"></p>\
         <p><a href=\"https://lumen.example\">Lumen Studio</a></p>",
        png()
    );
    run(&mut s, "signature.html", json!({"name": "Standard", "html": html}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    run(&mut s, "compose.saveDraft", json!({}));
    let draft = s.compose.as_ref().unwrap().draft.unwrap();
    let m = s.mailbox.message(draft).unwrap();
    let draft_html = m.body.html.as_ref().unwrap();
    for kept in [
        "font-family:Verdana",
        "color:#35559A",
        "font-size:11.333333px",
        "font-weight:700",
        "line-height:1.2",
        "https://lumen.example",
        "width=\"179\"",
        "height=\"38\"",
    ] {
        assert!(draft_html.contains(kept), "{kept} missing from {draft_html}");
    }
    assert!(!draft_html.contains("data:"));
    assert_eq!(m.attachments.len(), 1);
    let picture = &m.attachments[0];
    assert!(picture.inline && picture.mime == "image/png");
    assert_eq!(picture.data.as_slice(), b"\x89PNG\r\n\x1a\nIHDR....");
    assert!(draft_html.contains(&format!("src=\"cid:{}\"", picture.content_id)));
    let draft_cid = picture.content_id.clone();
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert_eq!(m.attachments.len(), 1);
    assert!(m.body.html.as_ref().unwrap().contains(&format!("src=\"cid:{}\"", m.attachments[0].content_id)));
    assert_ne!(m.attachments[0].content_id, draft_cid);
    assert!(m.body.text.contains("Avery Quinn"));
    let wire = mailcraft_mime_model::write(m, &mailcraft_mime_model::WriteOptions::default());
    assert!(String::from_utf8_lossy(&wire).contains("Content-Type: multipart/related;"));
    let received = mailcraft_mime::parse(&wire);
    assert_eq!(received.attachments.len(), 1);
    assert_eq!(received.attachments[0].data, m.attachments[0].data);
    assert!(received.attachments[0].inline);
    assert!(received.body.html.as_ref().unwrap().contains(&format!("src=\"cid:{}\"", received.attachments[0].content_id)));
}

#[test]
fn embedded_html_signature_adds_no_picture_to_plain_text_or_an_edited_copy() {
    for plain in [true, false] {
        let mut s = session();
        run(
            &mut s,
            "signature.html",
            json!({"name": "Standard", "html": format!("<p>Avery Quinn</p><img src=\"data:image/png;base64,{}\">", png())}),
        );
        run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
        run(&mut s, if plain { "compose.formatPlain" } else { "compose.formatHtml" }, json!({}));
        if !plain {
            run(&mut s, "compose.signatureAsText", json!({"value": true}));
        }
        let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
        let m = s.mailbox.message(id).unwrap();
        assert!(m.attachments.is_empty());
        assert!(m.body.text.contains("Avery Quinn"));
    }
}

#[test]
fn image_only_signature_alt_survives_plain_draft_reopening_and_sending() {
    let mut s = session();
    run(
        &mut s,
        "signature.html",
        json!({"name": "Standard", "html": format!("<html><body><img src=\"data:image/png;base64,{}\" alt=\"Synthetic studio logo\"></body></html>", png())}),
    );
    let fallback = s.mailbox.signature("Standard").unwrap().plain();
    assert_eq!(fallback, "[Synthetic studio logo]");
    run(&mut s, "mail.new", json!({"to": "recipient@example.org", "body": "Hello"}));
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "compose.saveDraft", json!({}));
    let draft = s.compose.as_ref().unwrap().draft.unwrap();
    for _ in 0..2 {
        run(&mut s, "compose.close", json!({}));
        run(&mut s, "mail.editDraft", json!({"id": draft}));
        let c = s.compose.as_ref().unwrap();
        assert_eq!(c.format, crate::BodyFormat::Plain);
        assert_eq!(c.signature.as_ref().unwrap().text.to_plain(), fallback);
        assert!(c.body.plain().contains(&fallback));
        run(&mut s, "compose.saveDraft", json!({}));
        let m = s.mailbox.message(draft).unwrap();
        assert!(m.body.text.contains(&fallback));
        assert_eq!(m.attachments.len(), 1);
        assert!(m.body.html.as_ref().unwrap().contains("alt=\"Synthetic studio logo\""));
    }
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.body.text.contains(&fallback));
    assert!(m.body.html.is_none() && m.attachments.is_empty());
}

#[test]
fn draft_signature_markers_cannot_expose_hidden_content() {
    for (open, close) in [("<div hidden>", "</div>"), ("<template>", "</template>"), ("<script>", "</script>")] {
        let mut s = session();
        run(&mut s, "mail.new", json!({"to": "recipient@example.org", "body": "Visible message"}));
        run(&mut s, "compose.saveDraft", json!({}));
        let id = s.compose.as_ref().unwrap().draft.unwrap();
        run(&mut s, "compose.close", json!({}));
        let m = s.mailbox.message_mut(id).unwrap();
        m.body.html = Some(format!(
            "<html><body><p>Visible message</p>{open}<!--mailcraft-signature--><p>Hidden signature</p><!--/mailcraft-signature-->{close}</body></html>"
        ));
        // Known as the signature, so that only its being hidden speaks against it.
        m.signature = Some(Box::new(mailcraft_model::KeptSignature { html: "<p>Hidden signature</p>".into(), at: 0 }));
        run(&mut s, "mail.editDraft", json!({"id": id}));
        assert!(s.compose.as_ref().unwrap().body.plain().contains("Visible message"));
        assert!(!s.compose.as_ref().unwrap().body.plain().contains("Hidden signature"));
        run(&mut s, "compose.saveDraft", json!({}));
        assert!(!s.mailbox.message(id).unwrap().body.html.as_ref().unwrap().contains("Hidden signature"));
    }
}

#[test]
fn truncated_draft_signature_keeps_its_picture_as_a_file() {
    for remaining in [1, 4] {
        let part = signature_part("logo@draft.example", b"one");
        let before = format!("<p>{}</p>", "x".repeat(mailcraft_model::rich::MAX_CHARS - remaining));
        let (mut s, draft) = marked_signature_draft(&before, "<p>Bounded signature</p><img src=\"cid:logo@draft.example\">", vec![part.clone()]);
        run(&mut s, "mail.editDraft", json!({"id": draft}));
        let c = s.compose.as_ref().unwrap();
        assert!(c.signature.is_none());
        assert_eq!(c.attachments, vec![part.clone()]);
        run(&mut s, "compose.saveDraft", json!({}));
        assert_eq!(s.mailbox.message(draft).unwrap().attachments, vec![part]);
    }
}

#[test]
fn signature_cid_renaming_keeps_exact_and_encoded_matches_distinct() {
    let first = signature_part("Logo@draft.example", b"one");
    let second = signature_part("logo@draft.example", b"two");
    let html = "<p>Signature</p><img src=\"cid:Logo@draft.example\"><img src=\"cid:logo@draft.example\">\
                <img src=\"cid:%4Cogo@draft.example\"><img src=\"CID:LOGO@draft.example\">";
    let (mut s, draft) = marked_signature_draft("<p>Message</p>", html, vec![first.clone(), second.clone()]);
    for _ in 0..2 {
        run(&mut s, "mail.editDraft", json!({"id": draft}));
        run(&mut s, "compose.saveDraft", json!({}));
        let m = s.mailbox.message(draft).unwrap();
        assert_eq!(m.attachments.len(), 2);
        assert_ne!(m.attachments[0].content_id.to_ascii_lowercase(), m.attachments[1].content_id.to_ascii_lowercase());
        let blocks = mailcraft_html::parse_text(m.body.html.as_ref().unwrap());
        let parts = mailcraft_model::shown::PartIndex::new(&m.attachments);
        let drawn: Vec<_> = mailcraft_html::images(&blocks)
            .into_iter()
            .filter_map(|b| match &b.kind {
                mailcraft_html::BlockKind::Image { src, .. } => Some(parts.find(src).unwrap().1.data.as_slice()),
                _ => None,
            })
            .collect();
        assert_eq!(drawn, vec![first.data.as_slice(), second.data.as_slice(), first.data.as_slice(), first.data.as_slice()]);
        run(&mut s, "compose.close", json!({}));
    }
}

#[test]
fn repeated_signature_sources_are_remapped_together_on_a_collision() {
    let part = signature_part("logo@draft.example", b"one");
    // Separate storage with the same CID leaves a second file outside the restored snapshot.
    let other = signature_part("logo@draft.example", b"two");
    let count = 10_000;
    let html = format!("<p>Signature</p>{}", "<img src=\"cid:logo@draft.example\">".repeat(count));
    let (mut s, draft) = marked_signature_draft("<p>Message</p>", &html, vec![part.clone(), other.clone()]);
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    run(&mut s, "compose.saveDraft", json!({}));
    let m = s.mailbox.message(draft).unwrap();
    assert_eq!(m.attachments.len(), 2);
    assert!(m.attachments.contains(&other));
    let remapped = m.attachments.iter().find(|p| p.data == part.data).unwrap();
    assert_ne!(remapped.content_id, part.content_id);
    let html = m.body.html.as_ref().unwrap();
    assert_eq!(html.matches(&format!("src=\"cid:{}\"", remapped.content_id)).count(), count);
    assert!(!html.contains("src=\"cid:logo@draft.example\""));
}

#[test]
fn many_signature_cid_spellings_are_remapped_in_one_save_and_send() {
    let part = signature_part("picture@draft.example", b"one");
    let other = signature_part("picture@draft.example", b"two");
    let count = 10_000;
    let mut html = String::from("<p>Signature</p>");
    let mut spellings = std::collections::HashSet::new();
    for n in 0..count {
        let mut src = String::from("cid:");
        for (i, c) in "picture".bytes().enumerate() {
            let c = if n & (1 << (i * 2)) == 0 { c } else { c.to_ascii_uppercase() };
            if n & (2 << (i * 2)) == 0 {
                src.push(char::from(c));
            } else {
                src.push_str(&format!("%{c:02X}"));
            }
        }
        src.push_str("@draft.example");
        html.push_str(&format!("<img alt=\"Synthetic logo\" src=\"{src}\" width=\"16\">"));
        spellings.insert(src);
    }
    assert_eq!(spellings.len(), count);
    let (mut s, draft) = marked_signature_draft("<p>Message</p>", &html, vec![part.clone(), other.clone()]);
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    assert_eq!(s.compose.as_ref().unwrap().signature.as_ref().unwrap().parts.len(), 1);
    for send in [false, true] {
        let result = run(&mut s, if send { "compose.send" } else { "compose.saveDraft" }, json!({}));
        let id = if send { result["id"].as_u64().unwrap() } else { draft };
        let m = s.mailbox.message(id).unwrap();
        assert_eq!(m.attachments.len(), 2);
        assert!(m.attachments.contains(&other));
        let remapped = m.attachments.iter().find(|p| p.data == part.data).unwrap();
        assert_ne!(remapped.content_id, part.content_id);
        let html = m.body.html.as_ref().unwrap();
        assert_eq!(html.matches(&format!("src=\"cid:{}\"", remapped.content_id)).count(), count);
        assert_eq!(html.matches("alt=\"Synthetic logo\"").count(), count);
        assert_eq!(html.matches("width=\"16\"").count(), count);
    }
}

#[test]
fn signature_source_rewrite_preserves_other_attributes_and_text() {
    let source = "cid:logo&amp;mark@draft.example";
    let html = format!(
        "<p>src=\"{source}\" &lt;img src=\"{source}\"&gt;</p>\
         <a href=\"{source}\">Link</a><img alt=\"src=&quot;{source}&quot;\" src=\"{source}\" width=\"16\">\
         <img src=\"cid:other@draft.example\" alt=\"Other\">"
    );
    let replacements = std::collections::HashMap::from([(source.to_string(), "cid:new@draft.example".to_string())]);
    let result = super::compose::remap_signature_sources(&html, &replacements);
    assert_eq!(result, html.replace(&format!(" src=\"{source}\" width"), " src=\"cid:new@draft.example\" width"));
}

fn signature_part(cid: &str, suffix: &[u8]) -> mailcraft_model::Attachment {
    let mut bytes = b"\x89PNG\r\n\x1a\nIHDR....".to_vec();
    bytes.extend_from_slice(suffix);
    mailcraft_model::Attachment { content_id: cid.to_string(), inline: true, ..mailcraft_model::Attachment::new("synthetic.png", "image/png", bytes) }
}

fn marked_signature_draft(before: &str, signature: &str, parts: Vec<mailcraft_model::Attachment>) -> (Session, u64) {
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "recipient@example.org", "body": "Message"}));
    run(&mut s, "compose.formatHtml", json!({}));
    run(&mut s, "compose.saveDraft", json!({}));
    let draft = s.compose.as_ref().unwrap().draft.unwrap();
    run(&mut s, "compose.close", json!({}));
    let m = s.mailbox.message_mut(draft).unwrap();
    m.body.html = Some(format!("<html><body>{before}<!--mailcraft-signature-->{signature}<!--/mailcraft-signature--></body></html>"));
    m.attachments = parts;
    // The signature it was written with, so that what stands there is known for it.
    m.signature = Some(Box::new(mailcraft_model::KeptSignature { html: signature.into(), at: 0 }));
    (s, draft)
}

#[test]
fn reopened_draft_signature_parts_over_the_caps_fall_back_without_a_big_part() {
    let small = b"\x89PNG\r\n\x1a\nIHDR....".to_vec();
    let mut big = small.clone();
    big.resize(mailcraft_html::MAX_DATA_PICTURE_BYTES.saturating_add(1), 0);
    let too_many = mailcraft_html::MAX_DATA_PICTURES.saturating_add(1);
    // (parts, whether they are restored as the signature's own): two small ones are, as a control.
    for (parts, restored) in [(vec![small.clone(); 2], true), (vec![small; too_many], false), (vec![big], false)] {
        let mut s = session();
        run(&mut s, "mail.new", json!({"to": "recipient@example.org", "body": "Visible message"}));
        run(&mut s, "compose.formatHtml", json!({}));
        run(&mut s, "compose.saveDraft", json!({}));
        let id = s.compose.as_ref().unwrap().draft.unwrap();
        run(&mut s, "compose.close", json!({}));
        let m = s.mailbox.message_mut(id).unwrap();
        let mut imgs = String::new();
        let count = parts.len();
        for (n, data) in parts.into_iter().enumerate() {
            let cid = format!("sig-{}@draft.example", n + 1);
            imgs.push_str(&format!("<img src=\"cid:{cid}\">"));
            m.attachments.push(mailcraft_model::Attachment {
                content_id: cid,
                inline: true,
                ..mailcraft_model::Attachment::new(format!("signature-{n}.png"), "image/png", data)
            });
        }
        m.body.html = Some(format!(
            "<html><body><p>Visible message</p><!--mailcraft-signature--><p>Avery Quinn</p>{imgs}<!--/mailcraft-signature--></body></html>"
        ));
        m.signature = Some(Box::new(mailcraft_model::KeptSignature { html: format!("<p>Avery Quinn</p>{imgs}"), at: 0 }));
        run(&mut s, "mail.editDraft", json!({"id": id}));
        let c = s.compose.as_ref().unwrap();
        let kept = c.signature.as_ref().map_or(0, |sig| sig.parts.len());
        assert_eq!(kept, if restored { count } else { 0 });
        assert!(c.signature.iter().flat_map(|sig| &sig.parts).all(|p| p.data.len() <= mailcraft_html::MAX_DATA_PICTURE_BYTES));
        assert!(c.pictures.iter().all(|p| p.data.len() <= mailcraft_model::pictures::MAX_PICTURE_BYTES));
        // Refused as the signature's own, they stay the draft's files or, as any part the text
        // shows (#2579), come back as pictures of the text: nothing is lost.
        assert_eq!(c.attachments.len() + c.pictures.len(), if restored { 0 } else { count });
        assert!(c.body.plain().contains("Visible message"));
        run(&mut s, "compose.saveDraft", json!({}));
    }
}

fn account(s: &Session) -> u64 {
    s.mailbox.default_account().unwrap().id
}

#[test]
fn an_account_has_one_signature_for_new_mail_and_one_for_replies() {
    let mut s = session();
    let a = account(&s);
    // The sample's account is from before there were two: it has "Standard" for both.
    let acct = s.mailbox.account(a).unwrap();
    assert_eq!((acct.signature.as_str(), acct.reply_signature()), ("Standard", "Standard"));
    run(&mut s, "signature.set", json!({"name": "Short", "text": "Avery"}));
    let r = run(&mut s, "signature.defaults", json!({"account": a, "reply": "short"}));
    assert_eq!((r["new"].as_str(), r["reply"].as_str()), (Some("Standard"), Some("Short")));
    // New gets the long one, a reply the short one.
    run(&mut s, "mail.new", json!({"account": a}));
    assert!(s.compose.as_ref().unwrap().body.plain().ends_with("Avery Quinn\nLumen Studio"));
    run(&mut s, "compose.discard", json!({}));
    let id = s.mailbox.messages.values().find(|m| m.account == a).unwrap().id;
    run(&mut s, "mail.select", json!({"id": id}));
    run(&mut s, "mail.reply", json!({}));
    let body = s.compose.as_ref().unwrap().body.plain();
    assert!(body.starts_with("\n\nAvery") && !body.contains("Lumen Studio\n\n"), "{body:?}");
    run(&mut s, "compose.discard", json!({}));
    // None for replies; changing the new one leaves replies alone.
    run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
    run(&mut s, "signature.defaults", json!({"account": a, "new": "Short"}));
    let acct = s.mailbox.account(a).unwrap();
    assert_eq!((acct.signature.as_str(), acct.reply_signature()), ("Short", ""));
    assert!(s.run("signature.defaults", &json!({"account": a, "new": "Nope"})).is_err());
    // Renaming follows into the accounts; removing leaves them none.
    run(&mut s, "signature.rename", json!({"name": "short", "to": "Brief"}));
    assert_eq!(s.mailbox.account(a).unwrap().signature, "Brief");
    assert!(s.run("signature.rename", &json!({"name": "Brief", "to": "standard"})).is_err());
    run(&mut s, "signature.remove", json!({"name": "Brief"}));
    let acct = s.mailbox.account(a).unwrap();
    assert_eq!((acct.signature.as_str(), acct.reply_signature()), ("", ""));
}

#[test]
fn a_signature_takes_rich_text_pasted_html_and_pictures_within_the_caps() {
    let mut s = session();
    run(
        &mut s,
        "signature.set",
        json!({"name": "Work", "html": "<p><b style=\"color:#1F6FEB\">Avery Quinn</b><br><img src=\"https://example.org/logo.png\">Lumen</p>"}),
    );
    let sig = s.mailbox.signature("work").unwrap();
    // The web picture in the paste is not taken; the colour and the bold are.
    assert_eq!((sig.plain().as_str(), sig.pictures().len()), ("Avery Quinn\nLumen", 0));
    assert_eq!(sig.body().style_at(2).color.as_deref(), Some("#1f6feb"));
    let r = run(&mut s, "signature.picture.add", json!({"name": "Work", "data": png(), "file": "lumen-logo.png"}));
    let id = r["id"].as_u64().unwrap();
    assert_eq!(r["heavy"], false);
    run(&mut s, "signature.picture.set", json!({"name": "Work", "id": id, "width": 120, "alt": "Lumen Studio"}));
    run(&mut s, "signature.layout", json!({"name": "Work", "value": "pictureLeft"}));
    let sig = s.mailbox.signature("Work").unwrap();
    assert_eq!(sig.plain(), "[Lumen Studio]Avery Quinn\nLumen");
    assert_eq!(sig.picture(u32::try_from(id).unwrap()).unwrap().width, Some(120));
    // Not a picture, a web address, and a picture that isn't there.
    let junk = { mailcraft_charset::base64::STANDARD.encode(b"<html>") };
    assert!(s.run("signature.picture.add", &json!({"name": "Work", "data": junk})).unwrap_err().to_string().contains("PNG, JPEG or GIF"));
    assert!(
        s.run("signature.picture.add", &json!({"name": "Work", "path": "https://example.org/logo.png"}))
            .unwrap_err()
            .to_string()
            .contains("not downloaded")
    );
    assert!(s.run("signature.picture.set", &json!({"name": "Work", "id": 99, "width": 10})).is_err());
    run(&mut s, "signature.picture.remove", json!({"name": "Work", "id": id}));
    assert!(s.mailbox.signature("Work").unwrap().pictures().is_empty());
    // A save and an open keep all of it.
    run(&mut s, "signature.picture.add", json!({"name": "Work", "data": png()}));
    let json = serde_json::to_string(&s.mailbox).unwrap();
    let back: mailcraft_model::Mailbox = serde_json::from_str(&json).unwrap();
    assert_eq!(back.signatures, s.mailbox.signatures);
}

#[test]
fn colour_and_font_are_formats_of_the_message() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    run(&mut s, "compose.set", json!({"format": "html"}));
    run(&mut s, "compose.type", json!({"text": "Hello"}));
    run(&mut s, "format.color", json!({"value": "#C00", "from": 0, "to": 5}));
    run(&mut s, "format.font", json!({"value": "georgia", "from": 0, "to": 5}));
    let body = &s.compose.as_ref().unwrap().body;
    let style = body.text().style_at(3);
    assert_eq!((style.color.as_deref(), style.font.as_ref().map(|f| f.label().to_string())), (Some("#cc0000"), Some("Georgia".to_string())));
    assert!(s.run("format.color", &json!({"value": "red"})).is_err());
    // Any family can be asked for (#1493): the engine neither has the fonts of this computer nor
    // guesses at them. What isn't a name at all is refused, and the message is left as it was.
    run(&mut s, "format.font", json!({"value": "Comic Sans", "from": 0, "to": 5}));
    assert_eq!(s.compose.as_ref().unwrap().body.text().style_at(3).font.as_ref().map(|f| f.label()), Some("comic sans"));
    assert!(s.run("format.font", &json!({"value": "!!!"})).is_err());
    assert!(s.run("format.font", &json!({"value": ""})).is_err());
    assert!(s.run("format.font", &json!({"value": "z".repeat(5000)})).is_err());
    assert_eq!(s.compose.as_ref().unwrap().body.text().style_at(3).font.as_ref().map(|f| f.label()), Some("comic sans"));
    run(&mut s, "format.color", json!({"value": null, "from": 0, "to": 5}));
    assert_eq!(s.compose.as_ref().unwrap().body.text().style_at(3).color, None);
}

#[test]
fn a_mailbox_from_before_has_its_signatures_and_defaults_as_they_were() {
    let json = r#"{"accounts": [{"id": 1, "email": "avery@lumen.example", "signature": "Standard"}],
        "signatures": [{"name": "Standard", "text": "Avery Quinn\nLumen Studio"}]}"#;
    let mb: mailcraft_model::Mailbox = serde_json::from_str(json).unwrap();
    let a = mb.account(1).unwrap();
    assert_eq!((a.signature.as_str(), a.reply_signature()), ("Standard", "Standard"));
    assert_eq!(mb.signature("standard").unwrap().plain(), "Avery Quinn\nLumen Studio");
}

/// A signature with a logo beside the words, the default account's for new mail.
fn logo(s: &mut Session) {
    run(s, "signature.set", json!({"name": "Logo", "text": "Avery Quinn\nLumen Studio", "default": true}));
    let id =
        run(s, "signature.picture.add", json!({"name": "Logo", "data": png(), "file": "lumen-logo.png", "alt": "Lumen Studio logo"}))["id"].clone();
    run(s, "signature.picture.set", json!({"name": "Logo", "id": id, "width": 96}));
    run(s, "signature.layout", json!({"name": "Logo", "value": "pictureLeft"}));
}

#[test]
fn a_signature_with_a_logo_goes_out_with_the_picture_inside_the_message() {
    let mut s = session();
    logo(&mut s);
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap().clone();
    let pic = m.attachments.iter().find(|a| a.inline).expect("the logo goes with the message");
    assert!(pic.content_id.starts_with("sig-") && pic.content_id.ends_with("@mailcraft.invalid") && pic.mime == "image/png");
    let html = m.body.html.clone().unwrap();
    assert!(html.contains(&format!("cid:{}", pic.content_id)) && html.contains("Lumen Studio logo") && html.contains("Hello"), "{html}");
    // The plain-text part has the words, and the picture said in words.
    assert!(m.body.text.starts_with("Hello\n\n[Lumen Studio logo]Avery Quinn\nLumen Studio"), "{:?}", m.body.text);
    // On the wire the picture is part of the HTML, and it reads back.
    let bytes = mailcraft_mime_model::write(&m, &mailcraft_mime_model::WriteOptions::default());
    assert!(String::from_utf8_lossy(&bytes).contains("multipart/related"));
    let back = mailcraft_mime_model::parse(&bytes);
    let read = back.attachments.iter().find(|a| a.content_id == pic.content_id).expect("the picture reads back");
    assert_eq!(read.data, pic.data);
}

#[test]
fn alignment_in_the_open_signature_is_saved_and_goes_out_inside_the_table_and_above_the_picture() {
    let mut s = session();
    logo(&mut s);
    run(&mut s, "signature.open", json!({"name": "Logo"}));
    // The line the logo stands in centred, the next one right.
    run(&mut s, "format.align", json!({"value": "center", "from": 0}));
    run(&mut s, "format.align", json!({"value": "right", "from": 13}));
    run(&mut s, "signature.save", json!({}));
    run(&mut s, "signature.close", json!({}));
    let aligns: Vec<Align> = s.mailbox.signature("Logo").unwrap().body().paragraphs().iter().map(|p| p.align).collect();
    assert_eq!(aligns, [Align::Center, Align::Right]);
    let sent = |s: &mut Session| {
        run(s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
        run(s, "compose.formatHtml", json!({}));
        let id = run(s, "compose.send", json!({}))["id"].as_u64().unwrap();
        s.mailbox.message(id).unwrap().body.html.clone().unwrap()
    };
    // Beside the picture, its lines are aligned inside the text's cell.
    let html = sent(&mut s);
    assert!(
        html.contains("<td style=\"vertical-align:top\">\r\n<div style=\"text-align:center\">Avery Quinn</div>\r\n<div style=\"text-align:right\">Lumen Studio</div>"),
        "{html}"
    );
    // Above the text, the picture is centred as the line it stood in was.
    run(&mut s, "signature.layout", json!({"name": "Logo", "value": "pictureAbove"}));
    let html = sent(&mut s);
    assert!(html.contains("<div style=\"text-align:center\"><img src=\"cid:sig-"), "{html}");
}

/// File › Signatures' bar has the Message tab's Text Highlight Color too (#580, part 3): a
/// highlight in the open signature is saved and goes out with it.
#[test]
fn a_highlight_in_the_open_signature_is_saved_and_goes_out() {
    let mut s = session();
    logo(&mut s);
    run(&mut s, "signature.open", json!({"name": "Logo"}));
    run(&mut s, "format.highlight", json!({"value": "#ffff00", "from": 1, "to": 6}));
    run(&mut s, "signature.save", json!({}));
    run(&mut s, "signature.close", json!({}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let html = s.mailbox.message(id).unwrap().body.html.clone().unwrap();
    assert!(html.contains("<span style=\"background-color:#ffff00\">Avery</span>"), "{html}");
}

#[test]
fn a_plain_text_message_has_the_signature_in_words_and_no_pictures() {
    let mut s = session();
    logo(&mut s);
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatPlain", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.body.html.is_none() && m.attachments.is_empty());
    assert!(m.body.text.ends_with("[Lumen Studio logo]Avery Quinn\nLumen Studio"), "{:?}", m.body.text);
}

#[test]
fn changing_the_account_swaps_the_signature_unless_the_owner_edited_it() {
    let mut s = session();
    let a = account(&s);
    let b = run(&mut s, "account.add", json!({"email": "ada@example.org", "name": "Ada"}))["id"].as_u64().unwrap();
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.set", json!({"name": "Ada", "text": "Ada Byron"}));
    run(&mut s, "signature.defaults", json!({"account": b, "new": "Ada"}));
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    run(&mut s, "mail.new", json!({"account": a, "body": "Hi"}));
    run(&mut s, "compose.set", json!({"account": b}));
    assert_eq!(body(&s), "Hi\n\nAda Byron");
    run(&mut s, "compose.set", json!({"account": none}));
    assert!(!body(&s).contains("Ada"), "{:?}", body(&s));
    run(&mut s, "compose.discard", json!({}));
    // Edited, it stays as the owner made it.
    run(&mut s, "mail.new", json!({"account": b, "body": "Hi"}));
    let end = s.compose.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": ", PhD"}));
    run(&mut s, "compose.set", json!({"account": a}));
    assert_eq!(body(&s), "Hi\n\nAda Byron, PhD");
}

#[test]
fn choosing_a_signature_replaces_the_one_in_the_message() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Short", "text": "Avery"}));
    run(&mut s, "mail.new", json!({"body": "Hi"}));
    run(&mut s, "compose.signature", json!({"name": "Short"}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi\n\nAvery");
    run(&mut s, "compose.signature", json!({}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi\n\nAvery Quinn\nLumen Studio");
    // With none in it, it goes where the caret is.
    run(&mut s, "compose.discard", json!({}));
    run(&mut s, "signature.defaults", json!({"new": ""}));
    run(&mut s, "mail.new", json!({"body": "Hi"}));
    run(&mut s, "compose.select", json!({"from": 2}));
    run(&mut s, "compose.signature", json!({"name": "Short"}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi\nAvery");
}

#[test]
fn a_signature_is_edited_as_a_message_is_and_saved() {
    let mut s = session();
    run(&mut s, "mail.new", json!({}));
    let message = s.compose.as_ref().unwrap().body.text().clone();
    run(&mut s, "signature.open", json!({"name": "standard"}));
    // The editing commands now work on the signature, not on the message.
    let end = s.signature_edit.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": "\nDirector"}));
    run(&mut s, "format.bold", json!({"from": end + 1, "to": end + 9}));
    run(&mut s, "format.color", json!({"value": "#1f4e79"}));
    run(&mut s, "format.font", json!({"value": "Georgia"}));
    assert_eq!(s.compose.as_ref().unwrap().body.text(), &message);
    assert_eq!(s.mailbox.signature("Standard").unwrap().plain(), "Avery Quinn\nLumen Studio");
    // Unsaved, it can't be closed or another opened without saying so.
    run(&mut s, "signature.set", json!({"name": "Short", "text": "Avery"}));
    assert!(s.run("signature.open", &json!({"name": "Short"})).is_err());
    assert!(s.run("signature.close", &json!({})).is_err());
    run(&mut s, "compose.undo", json!({}));
    run(&mut s, "compose.redo", json!({}));
    run(&mut s, "signature.save", json!({}));
    let sig = s.mailbox.signature("Standard").unwrap();
    assert_eq!(sig.plain(), "Avery Quinn\nLumen Studio\nDirector");
    let last = sig.body().paragraphs().last().unwrap().runs.first().unwrap().style.clone();
    assert!(last.bold && last.color.as_deref() == Some("#1f4e79") && last.font.is_some(), "{last:?}");
    // Saving is a change of the mailbox, and undone as one.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.mailbox.signature("Standard").unwrap().plain(), "Avery Quinn\nLumen Studio");
    run(&mut s, "signature.close", json!({"discard": true}));
    assert!(s.signature_edit.is_none());
    // With it closed, typing goes to the message again.
    run(&mut s, "compose.type", json!({"text": "Hi"}));
    assert!(s.compose.as_ref().unwrap().body.plain().starts_with("Hi"));
}

#[test]
fn pictures_go_in_at_the_caret_of_the_open_signature_and_out_with_it() {
    let mut s = session();
    run(&mut s, "signature.open", json!({"name": "Standard"}));
    run(&mut s, "compose.select", json!({"from": 0}));
    let r = run(&mut s, "signature.picture.add", json!({"data": png(), "file": "lumen-logo.png"}));
    let id = r["id"].as_u64().unwrap() as u32;
    let e = s.signature_edit.as_ref().unwrap();
    assert_eq!(e.body.text().pictures(), [id]);
    assert_eq!(super::signature::picture_places(e.body.text(), id), [0]);
    run(&mut s, "signature.picture.set", json!({"id": id, "width": 120}));
    run(&mut s, "signature.layout", json!({"value": "pictureLeft"}));
    run(&mut s, "signature.save", json!({}));
    let sig = s.mailbox.signature("Standard").unwrap();
    assert_eq!((sig.pictures().len(), sig.picture(id).unwrap().width, sig.layout), (1, Some(120), mailcraft_model::signature::Layout::PictureLeft));
    // Taken out of the text, it is let go when saved.
    run(&mut s, "signature.picture.remove", json!({"id": id}));
    assert!(s.signature_edit.as_ref().unwrap().body.text().pictures().is_empty());
    run(&mut s, "signature.save", json!({}));
    assert!(s.mailbox.signature("Standard").unwrap().pictures().is_empty());
    // Renaming it follows into the open one; deleting it closes it.
    run(&mut s, "signature.rename", json!({"name": "Standard", "to": "Full"}));
    assert_eq!(s.signature_edit.as_ref().unwrap().signature.name, "Full");
    run(&mut s, "signature.remove", json!({"name": "Full"}));
    assert!(s.signature_edit.is_none());
}

#[test]
fn a_signature_pasted_from_outlook_on_the_web_keeps_its_formatting() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Pasted", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Pasted"}));
    let html = r#"<div style="font-family: Calibri, Arial, Helvetica, sans-serif; font-size: 12pt; color: rgb(0, 0, 0);"><b>Avery Quinn</b><br><span style="color:#1F4E79">Lumen Studio</span><br><a href="https://lumen.example/">lumen.example</a><br><img src="https://lumen.example/logo.png" alt="logo"></div>"#;
    let r = run(&mut s, "edit.paste", json!({"html": html}));
    assert!(r["note"].as_str().is_some_and(|n| n.contains("Insert Picture")), "{r}");
    let text = s.signature_edit.as_ref().unwrap().body.text().clone();
    assert_eq!(text.to_plain(), "Avery Quinn\nLumen Studio\nlumen.example <https://lumen.example/>");
    let runs: Vec<_> = text.paragraphs().iter().flat_map(|p| p.runs.clone()).collect();
    let name = runs.iter().find(|r| r.text == "Avery Quinn").unwrap();
    assert!(name.style.bold && name.style.font == Some(mailcraft_model::rich::Built::Calibri.font()) && name.style.size == Some(12), "{name:?}");
    let org = runs.iter().find(|r| r.text == "Lumen Studio").unwrap();
    assert_eq!(org.style.color.as_deref(), Some("#1f4e79"));
    assert!(runs.iter().any(|r| r.style.link.as_deref() == Some("https://lumen.example/")));
    assert!(text.pictures().is_empty());
}

#[test]
fn a_signature_made_from_details_has_working_links_and_follows_them_until_edited_by_hand() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Card", "text": ""}));
    run(&mut s, "signature.picture.add", json!({"name": "Card", "data": png(), "file": "lumen-logo.png"}));
    let details = json!({"name": "Avery Quinn", "title": "Designer", "organisation": "Lumen Studio", "phone": "+44 (0)20 7946 0000", "mobile": "07700 900000", "email": "avery@lumen.example", "website": "lumen.example", "address": "1 Example Street\nLondon"});
    let r = run(&mut s, "signature.details", json!({"name": "Card", "details": details}));
    assert_eq!((r["laidOut"].as_bool(), r["handEdited"].as_bool()), (Some(true), Some(false)));
    let sig = s.mailbox.signature("Card").unwrap();
    assert_eq!(sig.layout, mailcraft_model::signature::Layout::PictureLeft);
    assert_eq!(sig.body().pictures().len(), 1);
    let html = mailcraft_mime_model::rich::signature_html(sig, &|p| format!("p{}", p.id));
    for link in ["href=\"tel:+442079460000\"", "href=\"tel:07700900000\"", "href=\"mailto:avery@lumen.example\"", "href=\"https://lumen.example\""] {
        assert!(html.contains(link), "{link} in {html}");
    }
    assert!(html.contains("<table") && html.contains("cid:p1"), "{html}");
    // In plain text a number says its link, so it isn't written out again.
    assert!(sig.plain().contains("Phone: +44 (0)20 7946 0000\n") && !sig.plain().contains("<tel:"), "{}", sig.plain());
    // Changing a detail lays it out again.
    let mut changed = details.clone();
    changed["title"] = json!("Director");
    run(&mut s, "signature.details", json!({"name": "Card", "details": changed}));
    assert!(s.mailbox.signature("Card").unwrap().plain().contains("Director"));
    // After a hand edit the details are kept but no longer lay it out, until the owner starts again.
    run(&mut s, "signature.open", json!({"name": "Card"}));
    // (The logo is the first paragraph.)
    run(&mut s, "compose.select", json!({"from": 2}));
    run(&mut s, "compose.type", json!({"text": "Dr "}));
    changed["title"] = json!("Partner");
    let r = run(&mut s, "signature.details", json!({"details": changed}));
    assert_eq!((r["laidOut"].as_bool(), r["handEdited"].as_bool()), (Some(false), Some(true)));
    let e = s.signature_edit.as_ref().unwrap();
    assert!(e.body.plain().contains("Dr Avery") && !e.body.plain().contains("Partner"));
    assert_eq!(e.signature.details.as_ref().unwrap().title, "Partner");
    let r = run(&mut s, "signature.details", json!({"details": changed, "restart": true}));
    assert_eq!(r["laidOut"].as_bool(), Some(true));
    let e = s.signature_edit.as_ref().unwrap();
    assert!(e.body.plain().contains("Partner") && !e.body.plain().contains("Dr "));
    // Starting again is one step of the editor's undo.
    run(&mut s, "compose.undo", json!({}));
    assert!(s.signature_edit.as_ref().unwrap().body.plain().contains("Dr Avery"));
    run(&mut s, "signature.save", json!({}));
    assert!(s.mailbox.signature("Card").unwrap().details.is_some());
    // Junk is refused.
    assert!(s.run("signature.details", &json!({"name": "Card", "details": "x"})).is_err());
}

/// A signature laid out by a signature generator: a table, a logo on the web, and what a hostile
/// paste could carry along.
const GENERATED: &str = r#"<html><head><style>td{color:red}</style><script>alert(1)</script></head><body>
<table cellpadding="0" style="font-family:Arial"><tr><td style="padding-right:12px"><img src="https://logo.example/lumen.png" width="80" alt="Lumen Studio" onerror="alert(2)"></td>
<td><b>Avery Quinn</b><br><a href="https://lumen.example">lumen.example</a> <a href="javascript:alert(3)">click</a><img src="https://track.example/p.gif" width="1" height="1"></td></tr></table></body></html>"#;

#[test]
fn an_html_signature_goes_out_as_written_cleaned_of_what_runs_or_tracks() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    let sig = s.mailbox.signature("Generated").unwrap();
    assert_eq!(sig.html(), Some(GENERATED));
    // A message being written shows its words.
    assert!(sig.plain().contains("Avery Quinn"), "{:?}", sig.plain());
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    let html = m.body.html.clone().unwrap();
    assert!(html.contains("<table") && html.contains("https://logo.example/lumen.png") && html.contains("padding-right:12px"), "{html}");
    assert!(html.contains("Hello") && html.contains("https://lumen.example"), "{html}");
    for gone in ["<script", "alert", "<style", "onerror", "javascript:", "track.example"] {
        assert!(!html.contains(gone), "{gone} in {html}");
    }
    assert!(m.attachments.is_empty());
    assert!(m.body.text.starts_with("Hello\n\n") && m.body.text.contains("Avery Quinn"), "{:?}", m.body.text);
}

#[test]
fn an_html_signature_edited_in_the_message_goes_out_as_edited() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    // Shown as it goes out, it is out of reach until the owner chooses to edit it as text.
    run(&mut s, "compose.signatureAsText", json!({"value": true}));
    let end = s.compose.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": " PhD"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let html = s.mailbox.message(id).unwrap().body.html.clone().unwrap();
    assert!(html.contains("PhD") && !html.contains("<table"), "{html}");
    // In plain text, the words alone.
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatPlain", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.body.html.is_none() && m.body.text.contains("Avery Quinn") && !m.body.text.contains('<'), "{:?}", m.body.text);
}

/// Chosen to be edited as text, an HTML signature goes out as its simpler copy, though unedited;
/// going back to the HTML takes the caret out of the copy, which is then no longer shown.
#[test]
fn an_html_signature_chosen_as_text_goes_out_as_text_and_back_leaves_the_caret_in_the_text() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    run(&mut s, "compose.signatureAsText", json!({"value": true}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature_unedited() && c.signature_html().is_none());
    // Back to the HTML, with the caret at the end of the text, in the copy.
    let end = c.body.text().len();
    let start = c.body.text().signature_start().unwrap();
    run(&mut s, "compose.select", json!({"from": 2, "to": end}));
    run(&mut s, "compose.signatureAsText", json!({"value": false}));
    let c = s.compose.as_ref().unwrap();
    assert_eq!((c.body.selection().anchor, c.body.selection().head), (2, start - 1));
    assert!(c.signature_html().is_some());
    run(&mut s, "compose.type", json!({"text": "!"}));
    assert!(s.compose.as_ref().unwrap().signature_unedited());
    // As text, it goes out as the copy.
    run(&mut s, "compose.signatureAsText", json!({"value": true}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let html = s.mailbox.message(id).unwrap().body.html.clone().unwrap();
    assert!(html.contains("Avery Quinn") && !html.contains("padding-right:12px"), "{html}");
    // Once the copy is edited, there is no way back to the HTML; without one, nothing to choose.
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.signatureAsText", json!({"value": true}));
    let end = s.compose.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": " PhD"}));
    assert!(s.run("compose.signatureAsText", &json!({"value": false})).is_err());
    run(&mut s, "signature.set", json!({"name": "Plain", "text": "Avery", "default": true}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example"}));
    assert!(s.run("compose.signatureAsText", &json!({"value": true})).is_err());
}

#[test]
fn a_drafts_stylesheet_keeps_hidden_signature_text_out_of_the_editor_and_send() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Styled", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Styled", "html": "<p>Visible sign-off</p><blockquote>Template note</blockquote>"}));
    run(&mut s, "mail.new", json!({"to": "kit@example.org", "subject": "Draft", "body": "Hello Kit"}));
    let draft = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    run(&mut s, "compose.close", json!({}));
    let message = s.mailbox.message_mut(draft).unwrap();
    let html = message.body.html.as_mut().unwrap();
    assert!(html.contains("Template note"));
    *html = html.replacen("</head>", "<style>blockquote { display: none; }</style></head>", 1);

    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let compose = s.compose.as_ref().unwrap();
    let shown = compose.body.plain();
    assert!(shown.contains("Hello Kit") && shown.contains("Visible sign-off"), "{shown}");
    assert!(!shown.contains("Template note"), "{shown}");
    assert!(compose.signature_html_shown().is_none_or(|html| !html.contains("Template note")));

    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let sent = s.mailbox.message(sent).unwrap();
    let body = &sent.body.text;
    let html = sent.body.html.as_deref().unwrap();
    assert!(body.contains("Visible sign-off") && html.contains("Visible sign-off"));
    assert!(!body.contains("Template note") && !html.contains("Template note"));
}

/// The caret never stays in an HTML signature shown as it goes out, however it got there: the
/// next key typed would edit the signature, and its simpler copy would go out in its place.
#[test]
fn a_caret_never_stays_in_an_html_signature_that_is_not_shown() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    let caret = |s: &Session| {
        let sel = s.compose.as_ref().unwrap().body.selection();
        (sel.anchor, sel.head)
    };
    // In Plain the signature is text, and Ctrl+End goes to its end; then HTML.
    run(&mut s, "compose.formatPlain", json!({}));
    let end = s.compose.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.formatHtml", json!({}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature_html_shown().is_some());
    let text_end = c.body.text().signature_start().unwrap() - 1;
    assert_eq!(caret(&s), (text_end, text_end));
    // An agent's selection into it, and typing after it.
    run(&mut s, "compose.select", json!({"from": 2, "to": end}));
    assert_eq!(caret(&s), (2, text_end));
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": "!"}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature_unedited() && c.body.text().text().starts_with("Hello\n!\nAvery Quinn"), "{:?}", c.body.text().text());
    // Nor does an undo put it back there.
    run(&mut s, "edit.undo", json!({}));
    let c = s.compose.as_ref().unwrap();
    assert!(caret(&s).1 < c.body.text().signature_start().unwrap());
}

#[test]
fn an_html_signature_is_rich_text_again_with_its_words_and_refuses_what_it_would_lose() {
    let mut s = session();
    // A logo alone still has a place in the message: its description.
    run(&mut s, "signature.set", json!({"name": "Logo", "text": ""}));
    run(&mut s, "signature.html", json!({"name": "Logo", "html": r#"<img src="https://logo.example/l.png" alt="Lumen Studio">"#}));
    assert_eq!(s.mailbox.signature("Logo").unwrap().plain(), "[Lumen Studio]");
    run(&mut s, "signature.html", json!({"name": "Logo", "html": null}));
    let sig = s.mailbox.signature("Logo").unwrap();
    assert!(sig.html().is_none() && sig.plain() == "[Lumen Studio]");
    // One with pictures would lose them; too much HTML is refused; nothing changes.
    logo(&mut s);
    assert!(s.run("signature.html", &json!({"name": "Logo", "html": "<b>Avery</b>"})).is_err());
    assert!(s.mailbox.signature("Logo").unwrap().html().is_none() && s.mailbox.signature("Logo").unwrap().pictures().len() == 1);
    let big = "x".repeat(mailcraft_model::signature::MAX_HTML + 1);
    assert!(s.run("signature.html", &json!({"name": "Standard", "html": big})).is_err());
    assert!(s.run("signature.html", &json!({"name": "Standard", "html": 7})).is_err());
    assert!(s.mailbox.signature("Standard").unwrap().html().is_none());
}

#[test]
fn the_open_signature_becomes_html_and_is_saved() {
    let mut s = session();
    run(&mut s, "signature.open", json!({"name": "Standard"}));
    run(&mut s, "signature.html", json!({"html": "<p><b>Avery Quinn</b></p>"}));
    let e = s.signature_edit.as_ref().unwrap();
    assert!(e.dirty && e.body.text().to_plain() == "Avery Quinn" && e.signature.html().is_some());
    // Saved, it keeps its HTML.
    run(&mut s, "signature.save", json!({}));
    assert_eq!(s.mailbox.signature("Standard").unwrap().html(), Some("<p><b>Avery Quinn</b></p>"));
}

#[test]
fn new_words_for_an_html_signature_make_it_rich_text_and_the_message_says_them_alone() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "", "default": true}));
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    // Through a command: the old table goes with the old words.
    run(&mut s, "signature.set", json!({"name": "Generated", "text": "Jo Bloggs"}));
    assert!(s.mailbox.signature("Generated").unwrap().html().is_none());
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    let html = m.body.html.clone().unwrap();
    assert!(html.contains("Jo Bloggs") && !html.contains("<table") && !html.contains("Avery Quinn"), "{html}");
    assert!(m.body.text.contains("Jo Bloggs") && !m.body.text.contains("Avery Quinn"), "{:?}", m.body.text);
    // Edited while open and saved: the same.
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    run(&mut s, "signature.open", json!({"name": "Generated"}));
    let end = s.signature_edit.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": end}));
    run(&mut s, "compose.type", json!({"text": " PhD"}));
    run(&mut s, "signature.save", json!({}));
    let sig = s.mailbox.signature("Generated").unwrap();
    assert!(sig.html().is_none() && sig.plain().contains("PhD"), "{:?}", sig.plain());
    // Opened and saved unchanged, it stays HTML.
    run(&mut s, "signature.html", json!({"name": "Generated", "html": GENERATED}));
    run(&mut s, "signature.save", json!({}));
    assert_eq!(s.mailbox.signature("Generated").unwrap().html(), Some(GENERATED));
}

#[test]
fn a_signature_in_the_fixed_width_font_is_kept_in_it() {
    // #969: text art in a signature keeps its font through a save and the mailbox file.
    let mut s = session();
    run(&mut s, "signature.open", json!({"name": "standard"}));
    let end = s.signature_edit.as_ref().unwrap().body.text().len();
    run(&mut s, "format.font", json!({"value": "courier new", "from": 0, "to": end}));
    run(&mut s, "signature.save", json!({}));
    let json = serde_json::to_string(&s.mailbox).unwrap();
    let back: mailcraft_model::Mailbox = serde_json::from_str(&json).unwrap();
    let first = back.signature("Standard").unwrap().body().paragraphs().first().unwrap().runs.first().unwrap().style.font.clone();
    assert_eq!(first.as_ref().map(|f| f.label()), Some("Courier New"));
}

#[test]
fn a_signature_an_earlier_version_named_is_found_by_that_name() {
    // An earlier version kept a name with two spaces (#454): set by it, it is that one, changed.
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Old name", "text": "Before"}));
    let at = s.mailbox.signatures.iter().position(|x| x.name == "Old name").unwrap();
    s.mailbox.signatures[at].name = "Old  name".into();
    let count = s.mailbox.signatures.len();
    run(&mut s, "signature.set", json!({"name": "Old  name", "text": "After"}));
    assert_eq!(s.mailbox.signatures.len(), count);
    let kept = s.mailbox.signature("Old  name").unwrap();
    assert_eq!((kept.name.as_str(), kept.plain().as_str()), ("Old  name", "After"));
    // And one it kept under a name of nothing that shows, which a new one can't take.
    s.mailbox.signatures[at].name = "\u{200b}".into();
    run(&mut s, "signature.set", json!({"name": "\u{200b}", "text": "Again"}));
    assert_eq!(s.mailbox.signature("\u{200b}").map(|x| x.plain()), Some("Again".to_string()));
    assert!(s.run("signature.set", &json!({"name": "\u{200c}", "text": "New"})).is_err());
}

#[test]
fn reopening_a_signed_reply_draft_keeps_the_quote_separate_when_signature_recovery_fails() {
    use super::compose::QUOTE_MARK;

    for case in ["valid", "cross-boundary styles", "limit after quote", "limit before quote", "too many media environments"] {
        let mut s = session();
        let account = account(&s);
        run(&mut s, "signature.set", json!({"name": "Styled", "text": ""}));
        run(&mut s, "signature.html", json!({"name": "Styled", "html": "<p>Visible sign-off</p><blockquote>Hidden template text</blockquote>"}));
        run(&mut s, "signature.defaults", json!({"account": account, "reply": "Styled"}));
        let inbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
        let original = s
            .mailbox
            .add_message(mailcraft_model::Message {
                account,
                folder: inbox,
                from: mailcraft_model::Address::new("Kit", "kit@example.org"),
                subject: "Original".into(),
                body: mailcraft_model::Body { text: "Original words".into(), html: Some("<p>Original words</p>".into()) },
                ..Default::default()
            })
            .unwrap();
        run(&mut s, "mail.reply", json!({"id": original}));
        run(&mut s, "compose.type", json!({"text": "My reply"}));
        let draft = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
        run(&mut s, "compose.close", json!({}));
        let html = s.mailbox.message_mut(draft).unwrap().body.html.as_mut().unwrap();
        assert!(html.contains(QUOTE_MARK) && html.contains("mailcraft-signature"), "{html}");
        if matches!(case, "cross-boundary styles" | "limit after quote") {
            *html = html.replacen(
                "My reply",
                r#"<span class="authored" style="font-weight:normal;font-style:italic"><a href="sms:+12025550123">My reply</a></span> <a href="ftp://files.example.org/report">Report</a>"#,
                1,
            );
            *html = html.replacen("</head>", "<style>.authored {font-weight:bold!important}</style></head>", 1);
            *html = html.replacen("Original words", r#"<a href="sms:+12025550123">Original words</a>"#, 1);
        }
        if case == "cross-boundary styles" {
            *html = html.replacen(
                "<!--mailcraft-signature-->",
                r#"<table data-mailcraft-grid="1"><tr><td>Draft cell</td></tr></table><!--mailcraft-signature-->"#,
                1,
            );
            *html = html.replacen(QUOTE_MARK, &format!("{QUOTE_MARK}<style>blockquote {{display:none}}</style>"), 1);
            *html = html.replacen("</head>", "<style>.not-carried {display:none}</style></head>", 1);
            *html = html.replacen("Original words", "<span class='not-carried'>Hidden quote text</span>Original words", 1);
        } else if case == "limit after quote" {
            let padding = " ".repeat(mailcraft_html::MAX_INPUT + 1);
            *html = html.replacen("</body>", &format!("{padding}</body>"), 1);
            assert!(html.len() > mailcraft_html::MAX_INPUT);
        } else if case == "limit before quote" {
            // Escaped characters can exceed the parser's byte limit before the quote.
            let body = "&amp;".repeat(mailcraft_html::MAX_INPUT / "&amp;".len() + 32);
            *html = html.replacen("My reply", &body, 1);
            assert!(html.find(QUOTE_MARK).unwrap() > mailcraft_html::MAX_INPUT);
        } else if case == "too many media environments" {
            let widths: String = (1..=8).map(|step| format!("@media (min-width:{}px) {{ .example {{ color: red }} }}", step * 100)).collect();
            let style = format!("<style>{widths}@media (prefers-color-scheme:dark) {{ .example {{ color: white }} }}</style>");
            *html = html.replacen("</head>", &format!("{style}</head>"), 1);
            assert!(!mailcraft_html::media_envs(&mailcraft_html::media_lists(html)).1);
        }

        if matches!(case, "limit before quote" | "too many media environments") {
            let saved = s.mailbox.message(draft).unwrap().body.clone();
            let error = s.run("mail.editDraft", &json!({"id": draft})).unwrap_err().to_string();
            assert!(error.contains("this draft's HTML can't be read safely enough to edit it"), "{case}: {error}");
            assert!(s.compose.is_none(), "{case}");
            assert!(s.run("compose.saveDraft", &json!({})).is_err(), "{case}");
            assert_eq!(s.mailbox.message(draft).unwrap().body, saved, "{case}");
            continue;
        }

        run(&mut s, "mail.editDraft", json!({"id": draft}));
        let c = s.compose.as_ref().unwrap();
        let shown = c.body.plain();
        assert!(shown.contains("My reply") && shown.contains("Visible sign-off"), "{case}: {shown}");
        assert!(!shown.contains("Original words"), "{case}: {shown}");
        assert_eq!(c.signature_html_shown().is_some(), case == "valid", "{case}");
        let quote = c.quote.as_ref().expect("the original is still a separate quote");
        assert!(quote.text.contains("Original words"), "{case}: {:?}", quote.text);
        let runs = || c.body.text().paragraphs().iter().flat_map(|p| &p.runs);
        if matches!(case, "cross-boundary styles" | "limit after quote") {
            assert!(
                runs().any(|r| r.text == "My reply" && r.style.bold && r.style.italic && r.style.link.as_deref() == Some("sms:+12025550123")),
                "{case}: the stylesheet's important font weight and the inline italic should both survive"
            );
            assert!(runs().any(|r| r.text == "Report" && r.style.link.as_deref() == Some("ftp://files.example.org/report")), "{case}");
            assert!(!quote.html.contains("sms:"), "{case}: {}", quote.html);
        }
        if case == "cross-boundary styles" {
            assert!(runs().any(|r| r.table.is_some()), "the draft's grid remains editable");
            assert!(!shown.contains("Hidden template text"));
            assert!(!quote.text.contains("Hidden quote text"));
            let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
            let sent = &s.mailbox.message(id).unwrap().body;
            for hidden in ["Hidden template text", "Hidden quote text"] {
                assert!(!sent.text.contains(hidden) && !sent.html.as_ref().unwrap().contains(hidden));
            }
        }
    }
}

#[test]
fn reopening_keeps_the_description_of_an_authored_picture_when_signature_recovery_fails() {
    let cid = format!("pic-{}.draft@mailcraft.invalid", mailcraft_model::pictures::FIRST_ID);
    let picture = format!(r#"<p>My reply <img src="cid:{cid}" alt="Status diagram"></p>"#);
    let (mut s, draft) = marked_signature_draft(
        &picture,
        "<p>Visible sign-off</p><blockquote>Hidden template text</blockquote>",
        vec![signature_part(&cid, b"diagram")],
    );
    let html = s.mailbox.message_mut(draft).unwrap().body.html.as_mut().unwrap();
    *html = html
        .replace("</body>", &format!("{}<style>blockquote {{display:none}}</style><p>Original words</p></div></body>", super::compose::QUOTE_MARK));
    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature_html_shown().is_none(), "the reply opened through the fallback");
    assert!(!c.body.plain().contains("Hidden template text"));
    assert_eq!(c.pictures.len(), 1);
    assert_eq!(c.pictures[0].alt, "Status diagram");
    let saved = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
    let saved_html = s.mailbox.message(saved).unwrap().body.html.as_deref().unwrap();
    assert!(saved_html.contains(r#"alt="Status diagram""#), "{saved_html}");
    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let message = s.mailbox.message(sent).unwrap();
    assert!(message.body.text.contains("Status diagram"), "{:?}", message.body.text);
}

#[test]
fn reopening_does_not_restore_signature_text_hidden_in_the_default_environment() {
    let (mut s, draft) = marked_signature_draft(
        "<p>My reply</p>",
        "<style>@media (prefers-color-scheme: dark) { .internal { display:none } }</style>\
         <p>Visible sign-off</p><p class=internal>Internal template text</p>",
        Vec::new(),
    );
    let html = s.mailbox.message_mut(draft).unwrap().body.html.as_mut().unwrap();
    *html = html
        .replace("<html>", "<html><head><style>.internal { display:none }</style></head>")
        .replace("</body>", &format!("{}<p>Original words</p></div></body>", super::compose::QUOTE_MARK));

    run(&mut s, "mail.editDraft", json!({"id": draft}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.signature_html_shown().is_none(), "the isolated signature is unsafe to restore");
    assert!(c.body.plain().contains("Visible sign-off"));
    assert!(!c.body.plain().contains("Internal template text"));
    assert!(c.quote.as_ref().unwrap().text.contains("Original words"));

    let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let body = &s.mailbox.message(sent).unwrap().body;
    assert!(body.text.contains("Visible sign-off"));
    assert!(!body.text.contains("Internal template text"));
    assert!(!body.html.as_deref().unwrap().contains("Internal template text"));
}

#[test]
fn an_expanded_draft_prefix_that_would_be_truncated_leaves_the_saved_draft_intact() {
    let own = format!("<p>{}Last words of the draft</p>", "<span class=authored>word </span>".repeat(12_000));
    let (mut s, draft) = marked_signature_draft(&own, "<p>Visible sign-off</p><blockquote>Internal template text</blockquote>", Vec::new());
    let html = s.mailbox.message_mut(draft).unwrap().body.html.as_mut().unwrap();
    let style = format!("<style>.authored {{font-family: \"{}\"}}</style>", "x".repeat(200));
    *html = html
        .replace("<html>", &format!("<html><head>{style}</head>"))
        .replace("</body>", &format!("{}<style>blockquote {{display:none}}</style><p>Original words</p></div></body>", super::compose::QUOTE_MARK));
    assert!(html.len() < mailcraft_html::MAX_INPUT, "the stored HTML fits the read limit");
    let saved = s.mailbox.message(draft).unwrap().body.clone();

    let error = s.run("mail.editDraft", &json!({"id": draft})).unwrap_err().to_string();
    assert!(error.contains("this draft's HTML can't be read safely enough to edit it"), "{error}");
    assert!(s.compose.is_none());
    assert!(s.run("compose.saveDraft", &json!({})).is_err());
    assert_eq!(s.mailbox.message(draft).unwrap().body, saved);
}

#[test]
fn only_replies_with_an_html_signature_promote_plain_text_to_html() {
    use mailcraft_model::{Address, Body, FolderKind, Message};

    let mut s = session();
    let account = account(&s);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let original = s
        .mailbox
        .add_message(Message {
            account,
            folder: inbox,
            from: Address::new("Kit", "kit@example.org"),
            subject: "Original".into(),
            body: Body { text: "Original <plain> words".into(), html: None },
            ..Default::default()
        })
        .unwrap();
    let signature = r#"<p><a href="https://example.org/signature">My sign-off</a></p>"#;
    run(&mut s, "signature.set", json!({"name": "Reply Plain", "text": "My sign-off"}));
    run(&mut s, "signature.set", json!({"name": "Reply HTML", "text": ""}));
    run(&mut s, "signature.html", json!({"name": "Reply HTML", "html": signature}));

    for (command, rich_signature, expect_html) in [
        ("mail.reply", false, false),
        ("mail.replyAll", false, false),
        ("mail.forward", true, false),
        ("mail.reply", true, true),
        ("mail.replyAll", true, true),
    ] {
        let selected = if rich_signature { "Reply HTML" } else { "Reply Plain" };
        run(&mut s, "signature.defaults", json!({"account": account, "reply": selected}));
        run(&mut s, command, json!({"id": original}));
        let compose = s.compose.as_ref().unwrap();
        assert!(compose.body.plain().contains("Original <plain> words"), "{command}");
        assert!(compose.body.plain().contains("My sign-off"), "{command}");
        let draft = run(&mut s, "compose.saveDraft", json!({}))["draft"].as_u64().unwrap();
        let body = &s.mailbox.message(draft).unwrap().body;
        assert_eq!(body.html.is_some(), expect_html, "{command} with {selected}");
        if expect_html {
            let html = body.html.as_deref().unwrap();
            assert!(html.contains("https://example.org/signature"), "{html}");
            assert!(html.contains("Original &lt;plain&gt; words"), "{html}");
            run(&mut s, "compose.formatPlain", json!({}));
            run(&mut s, "compose.saveDraft", json!({}));
            let body = &s.mailbox.message(draft).unwrap().body;
            assert!(body.html.is_none());
            assert!(body.text.contains("My sign-off") && body.text.contains("Original <plain> words"));
        }
        run(&mut s, "compose.discard", json!({}));
    }
}

/// #1652: an HTML signature is not saved with a picture that is a file on this computer, which
/// would be missing from every message without a word.
#[test]
fn an_html_signature_with_a_picture_from_a_file_is_refused_when_it_is_saved() {
    let html = |src: &str| format!("<p>Avery Quinn</p><img src=\"{src}\" alt=\"Lumen Studio\">");
    for src in ["logo.png", "file:///home/avery/logo.png", r"C:\Signatures\logo.png"] {
        // One that isn't open is saved as it is changed.
        let mut s = session();
        run(&mut s, "signature.html", json!({"name": "Standard", "html": "<p>Avery</p>"}));
        let before = s.mailbox.signature("Standard").cloned();
        let refused = s.run("signature.html", &json!({"name": "Standard", "html": html(src)})).unwrap_err().to_string();
        assert!(refused.contains(src), "{refused}");
        assert_eq!(s.mailbox.signature("Standard").cloned(), before);

        // The open one can hold it while it is written, and not be saved.
        run(&mut s, "signature.open", json!({"name": "Standard"}));
        run(&mut s, "signature.html", json!({"html": html(src)}));
        let refused = s.run("signature.save", &json!({})).unwrap_err().to_string();
        assert!(refused.contains(src), "{refused}");
        assert_eq!(s.mailbox.signature("Standard").cloned(), before);
        let open = s.signature_edit.as_ref().unwrap();
        assert!(open.dirty && open.signature.html() == Some(html(src).as_str()), "what was written is still there");

        // Put right, or made rich text, it is saved.
        let mut rich = s.signature_edit.clone();
        run(&mut s, "signature.html", json!({"html": html("https://lumen.example/logo.png")}));
        run(&mut s, "signature.save", json!({}));
        std::mem::swap(&mut s.signature_edit, &mut rich);
        run(&mut s, "signature.html", json!({"html": null}));
        run(&mut s, "signature.save", json!({}));
        assert!(s.mailbox.signature("Standard").unwrap().html().is_none());
    }
}

/// A picture's address is said at a length that can be read, without what isn't seen of it.
#[test]
fn a_refused_picture_is_named_in_a_few_words() {
    let why = super::signature::file_picture(&format!("<img src=\"a\u{202e}{}.png\">", "é".repeat(500))).unwrap().to_string();
    assert!(why.contains(&format!("\"a{}…\"", "é".repeat(79))), "{why}");
}

/// One saved before that was refused still starts a message, and the message goes out.
#[test]
fn a_signature_saved_with_a_picture_from_a_file_still_goes_out() {
    let mut s = session();
    let old = s.mailbox.signatures.iter_mut().find(|x| x.name == "Standard").unwrap();
    let words = old.body().clone();
    old.set_html(Some("<p><b>Avery Quinn</b></p><img src=\"logo.png\">".into())).unwrap();
    assert_eq!(old.body(), &words);
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "body": "Hello"}));
    run(&mut s, "compose.formatHtml", json!({}));
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let sent = s.mailbox.message(id).unwrap().body.html.clone().unwrap();
    assert!(sent.contains("<b>Avery Quinn</b>") && !sent.contains("logo.png"), "{sent}");
}

/// Moved to an account without a signature, a message loses it; moved on to one with a
/// signature, it takes that one again, as it does when it starts there.
#[test]
fn an_account_without_a_signature_in_between_leaves_the_next_ones_signature_to_come_in() {
    let mut s = session();
    let a = account(&s);
    let b = run(&mut s, "account.add", json!({"email": "ada@example.org", "name": "Ada"}))["id"].as_u64().unwrap();
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.set", json!({"name": "Ada", "text": "Ada Byron"}));
    run(&mut s, "signature.defaults", json!({"account": b, "new": "Ada"}));
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    run(&mut s, "mail.new", json!({"account": a, "body": "Hi"}));
    assert_eq!(body(&s), "Hi\n\nAvery Quinn\nLumen Studio");
    // The blank line above it goes with it.
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    assert_eq!(body(&s), "Hi");
    // Back to the account it started from.
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(body(&s), "Hi\n\nAvery Quinn\nLumen Studio");
    // On to another with a signature.
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    run(&mut s, "compose.set", json!({"account": b, "from": ""}));
    assert_eq!(body(&s), "Hi\n\nAda Byron");
}

/// Started from an account without a signature, a message takes that of the account it is moved to.
#[test]
fn a_message_started_without_a_signature_takes_that_of_the_account_it_is_moved_to() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    run(&mut s, "mail.new", json!({"account": none, "body": "Hi"}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi");
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi\n\nAvery Quinn\nLumen Studio");
    // One put in by hand meanwhile is in it once, whatever account the message moves to.
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    run(&mut s, "compose.signature", json!({"name": "Standard"}));
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain().matches("Avery Quinn").count(), 1);
}

/// A reply moved to an account without a signature and back has its signature where it started,
/// above an original quoted in the text, and the text the owner wrote stays above it.
#[test]
fn a_reply_gets_its_signature_back_above_the_quoted_original() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    for html in [false, true] {
        let id = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_some() == html && !m.draft).unwrap().id;
        run(&mut s, "mail.reply", json!({"id": id}));
        let started = body(&s);
        assert!(started.starts_with("\n\nAvery Quinn\nLumen Studio"), "{started:?}");
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        assert!(!body(&s).contains("Avery Quinn\nLumen"), "{:?}", body(&s));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        assert_eq!(body(&s), started);
        // Started without one, with the owner's words on its first line.
        run(&mut s, "compose.discard", json!({}));
        run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
        run(&mut s, "mail.reply", json!({"id": id}));
        run(&mut s, "compose.select", json!({"from": 0}));
        run(&mut s, "compose.type", json!({"text": "Thanks"}));
        run(&mut s, "signature.defaults", json!({"account": a, "reply": "Standard"}));
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        let written = body(&s);
        assert!(written.starts_with("Thanks\n\nAvery Quinn\nLumen Studio"), "{written:?}");
        if !html {
            assert!(written.contains("Lumen Studio\n\n-----Original Message-----"), "{written:?}");
        }
        run(&mut s, "compose.discard", json!({}));
    }
}

/// The original's From line in the quoted text is written with the sender's shown name, so a
/// signature put back finds it even when that differs from the written one (review of #2712).
#[test]
fn a_signature_put_back_goes_above_an_original_whose_sender_shows_another_name() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    // The zero-width space is dropped where the name is shown, so the written and shown names differ.
    s.mailbox.message_mut(plain).unwrap().from.name = "Lumen\u{200b}Studio".into();
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    run(&mut s, "mail.reply", json!({"id": plain}));
    let started = body(&s);
    assert!(started.contains("LumenStudio <"), "{started:?}");
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    assert!(!body(&s).contains("Avery Quinn\nLumen Studio"), "{:?}", body(&s));
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    let back = body(&s);
    assert_eq!(back, started);
    assert!(back.contains("Avery Quinn\nLumen Studio\n\n-----Original Message-----"), "{back:?}");
}

/// Taking the signature out for an account without one leaves the caret where it was in the text
/// above it, with the blank line above the signature gone (review of #2712).
#[test]
fn taking_the_signature_out_leaves_the_caret_where_it_was() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    run(&mut s, "mail.new", json!({"account": a, "body": "Hello world"}));
    run(&mut s, "compose.select", json!({"from": 1}));
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    let c = s.compose.as_ref().unwrap();
    assert_eq!((c.body.plain().as_str(), c.body.selection().head), ("Hello world", 1));
    run(&mut s, "compose.type", json!({"text": "X"}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "HXello world");
}

/// In a new message, a pasted opening line of an original is the owner's text: the signature of
/// the account it is moved to goes after all of it, as it does in a message started there
/// (review of #2712).
#[test]
fn in_a_new_message_the_signature_goes_after_a_pasted_original_line() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    let text = "Hi\n\n-----Original Message-----\nThis is my text\nBye";
    run(&mut s, "mail.new", json!({"account": none, "body": text}));
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), format!("{text}\n\nAvery Quinn\nLumen Studio"));
}

/// A reply started without its original in the text, and a forward as an attachment, have no
/// original there: a pasted opening line is the owner's text, and the signature goes after all
/// of it, however the owner's setting for quoting stands meanwhile (review of #2712).
#[test]
fn without_an_original_in_the_text_the_signature_goes_after_a_pasted_original_line() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let text = "Hi\n\n-----Original Message-----\nThis is my text\nBye";
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    run(&mut s, "file.options", json!({"quoteOnReply": false}));
    for start in ["mail.reply", "mail.forwardAsAttachment"] {
        run(&mut s, start, json!({"id": plain}));
        run(&mut s, "compose.set", json!({"account": none, "from": "", "body": text}));
        // Quoting is turned on again while the message is written.
        run(&mut s, "file.options", json!({"quoteOnReply": true}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        assert_eq!(s.compose.as_ref().unwrap().body.plain(), format!("{text}\n\nAvery Quinn\nLumen Studio"), "{start}");
        run(&mut s, "compose.discard", json!({}));
        run(&mut s, "file.options", json!({"quoteOnReply": false}));
    }
}

/// A reply with its original quoted in the text, started from an account without a signature:
/// moved to one with a signature, it has it above that original, told by the From line under its
/// opening line, not above an opening line the owner pasted in their own text; and with a blank
/// line between it and the original when the owner took that one away (review of #2712).
#[test]
fn a_signature_put_back_goes_above_the_original_and_not_a_pasted_opening_line() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    let sig = "Avery Quinn\nLumen Studio";
    let pasted = "Hi\n\n-----Original Message-----\nThis is my text\nBye";
    // (The owner's own words, then the original as the reply started with it.)
    for (own, between) in [(pasted, "\n\n"), ("Hi\n", "")] {
        run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
        run(&mut s, "mail.reply", json!({"id": plain}));
        let original = body(&s);
        assert!(original.starts_with("\n\n-----Original Message-----\n"), "{original:?}");
        let original = if between.is_empty() { original.trim_start_matches('\n').to_string() } else { original };
        run(&mut s, "compose.set", json!({"body": format!("{own}{original}")}));
        run(&mut s, "signature.defaults", json!({"account": a, "reply": "Standard"}));
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        let own = own.trim_end_matches('\n');
        let original = original.trim_start_matches('\n');
        assert_eq!(body(&s), format!("{own}\n\n{sig}\n\n{original}"));
        run(&mut s, "compose.discard", json!({}));
    }
}

/// The opening line and the From line of the original, copied into the owner's own text, don't draw
/// the signature there; nor does the same sender's message quoted inside the original.
#[test]
fn a_signature_put_back_goes_above_the_original_and_not_a_copy_of_its_header() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    run(&mut s, "mail.reply", json!({"id": plain}));
    let header = body(&s).trim_start().lines().take(2).collect::<Vec<_>>().join("\n");
    run(&mut s, "compose.discard", json!({}));
    s.mailbox.message_mut(plain).unwrap().body.text = format!("Again:\n\n{header}\nThe first one\n");
    let copied = format!("Hi\n\n{header}\nThis is my text\nBye");
    // (Also with more written under the original.)
    for (own, under) in [("Hi", ""), (copied.as_str(), ""), (copied.as_str(), "And below")] {
        run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
        run(&mut s, "mail.reply", json!({"id": plain}));
        let original = body(&s);
        assert_eq!(original.matches(&header).count(), 2, "{original:?}");
        run(&mut s, "compose.set", json!({"body": format!("{own}{original}{under}")}));
        run(&mut s, "signature.defaults", json!({"account": a, "reply": "Standard"}));
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        assert_eq!(body(&s), format!("{own}\n\nAvery Quinn\nLumen Studio{original}{under}"));
        run(&mut s, "compose.discard", json!({}));
    }
}

/// The caret stays where it was in the text when a signature is put back after it (review of
/// #2712).
#[test]
fn putting_a_signature_back_leaves_the_caret_where_it_was() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": ""}));
    run(&mut s, "mail.new", json!({"account": none, "body": "Hi"}));
    run(&mut s, "compose.select", json!({"from": 2}));
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(s.compose.as_ref().unwrap().body.selection().head, 2);
    run(&mut s, "compose.type", json!({"text": "!"}));
    assert_eq!(s.compose.as_ref().unwrap().body.plain(), "Hi!\n\nAvery Quinn\nLumen Studio");
}

/// A selection that starts where a signature is put back never takes the signature in, so that
/// typing doesn't replace it: it starts after it, and one that ends there ends before it (review
/// of #2712).
#[test]
fn a_selection_where_a_signature_is_put_back_doesnt_take_it_in() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    let selected = |s: &Session| {
        let c = s.compose.as_ref().unwrap();
        let sel = c.body.selection();
        let (from, to) = (sel.anchor.min(sel.head), sel.anchor.max(sel.head));
        c.body.plain().chars().skip(from).take(to - from).collect::<String>()
    };
    // With the blank line above the original, and without it; the signature goes in at the
    // third character (after "Hi" and its line break), the selection starts or ends there.
    for (own, trim) in [("Hi", false), ("Hi\n", true)] {
        for (from, to) in [(3, 8), (8, 3), (1, 3)] {
            run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
            run(&mut s, "mail.reply", json!({"id": plain}));
            let original = s.compose.as_ref().unwrap().body.plain();
            let original = if trim { original.trim_start_matches('\n').to_string() } else { original };
            run(&mut s, "compose.set", json!({"body": format!("{own}{original}")}));
            run(&mut s, "compose.select", json!({"from": from, "to": to}));
            let before = selected(&s);
            run(&mut s, "signature.defaults", json!({"account": a, "reply": "Standard"}));
            run(&mut s, "compose.set", json!({"account": none, "from": ""}));
            run(&mut s, "compose.set", json!({"account": a, "from": ""}));
            assert!(s.compose.as_ref().unwrap().body.plain().contains("Avery Quinn"));
            assert_eq!(selected(&s), before, "{own:?} {from}..{to}");
            run(&mut s, "compose.discard", json!({}));
        }
    }
}

/// A selection from the owner's words into the original, across the place where a signature is put
/// back, is let go for a caret where its moving end was: what is typed next replaces neither the
/// signature nor anything else.
#[test]
fn a_selection_across_where_a_signature_is_put_back_is_let_go() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let plain = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_none() && !m.draft).unwrap().id;
    let sig = "Avery Quinn\nLumen Studio";
    // With the blank line above the original, and without it.
    for (own, trim) in [("Hi", false), ("Hi\n", true)] {
        for (from, to) in [(1, 8), (8, 1)] {
            run(&mut s, "signature.defaults", json!({"account": a, "reply": ""}));
            run(&mut s, "mail.reply", json!({"id": plain}));
            let original = s.compose.as_ref().unwrap().body.plain();
            let original = if trim { original.trim_start_matches('\n').to_string() } else { original };
            let text = format!("{own}{original}");
            run(&mut s, "compose.set", json!({"body": text}));
            run(&mut s, "compose.select", json!({"from": from, "to": to}));
            run(&mut s, "signature.defaults", json!({"account": a, "reply": "Standard"}));
            run(&mut s, "compose.set", json!({"account": none, "from": ""}));
            run(&mut s, "compose.set", json!({"account": a, "from": ""}));
            let c = s.compose.as_ref().unwrap();
            let (body, sel) = (c.body.plain(), c.body.selection());
            assert!(body.contains(sig), "{body:?}");
            assert_eq!(sel.anchor, sel.head, "{own:?} {from}..{to}");
            // The caret is before the same text as the selection's moving end was.
            let rest = |text: &str, at: usize| text.chars().skip(at).take(4).collect::<String>();
            let before = if to == 1 { "i".to_string() } else { rest(&text, to) };
            assert!(rest(&body, sel.head).starts_with(&before), "{own:?} {from}..{to}: {:?}", rest(&body, sel.head));
            run(&mut s, "compose.type", json!({"text": "!"}));
            let typed = s.compose.as_ref().unwrap().body.plain();
            assert_eq!(typed.chars().count(), body.chars().count() + 1, "{typed:?}");
            assert!(typed.contains(sig), "{typed:?}");
            run(&mut s, "compose.discard", json!({}));
        }
    }
}

/// An original in HTML that Edit Original made text of the message is an original in it too: a
/// signature put back goes above it. Put back as it was carried, it is below the text again.
#[test]
fn a_signature_put_back_goes_above_an_original_in_html_made_text() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let id = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_some() && !m.draft).unwrap().id;
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    let there_and_back = |s: &mut Session| {
        run(s, "compose.set", json!({"account": none, "from": ""}));
        assert!(!body(s).contains("Avery Quinn\nLumen"), "{:?}", body(s));
        run(s, "compose.set", json!({"account": a, "from": ""}));
    };
    for start in ["mail.reply", "mail.forward"] {
        for opening in [false, true] {
            run(&mut s, start, json!({"id": id}));
            let carried = body(&s);
            run(&mut s, "compose.editQuote", json!({"opening": opening}));
            let made = body(&s);
            assert!(made.starts_with("\n\nAvery Quinn\nLumen Studio\n") && made.contains("\nFrom: "), "{made:?}");
            there_and_back(&mut s);
            assert_eq!(body(&s), made, "{start} {opening}");
            run(&mut s, "compose.discard", json!({}));
            // Carried below the text again, it isn't in it.
            run(&mut s, start, json!({"id": id}));
            run(&mut s, "compose.editQuote", json!({}));
            run(&mut s, "compose.undo", json!({}));
            there_and_back(&mut s);
            assert_eq!(body(&s), carried, "{start}");
            run(&mut s, "compose.discard", json!({}));
        }
    }
}

/// Edit Original undone, or followed by Remove Original, leaves no original in the text: a copy of
/// its first lines there is the owner's. Done again, the signature goes above the original again.
#[test]
fn a_signature_put_back_knows_when_the_original_left_the_text() {
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let id = s.mailbox.messages.values().find(|m| m.account == a && m.body.html.is_some() && !m.draft).unwrap().id;
    let body = |s: &Session| s.compose.as_ref().unwrap().body.plain();
    let mut wrong = Vec::new();
    for steps in [&["compose.undo"][..], &["compose.undo", "compose.removeQuote"], &["compose.undo", "compose.redo", "compose.undo"]] {
        run(&mut s, "mail.reply", json!({"id": id}));
        run(&mut s, "compose.editQuote", json!({}));
        let made = body(&s);
        let from = made.lines().find(|line| line.starts_with("From: ")).unwrap().to_string();
        for step in steps {
            run(&mut s, step, json!({}));
        }
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        let own = format!("Hi\n\n-----Original Message-----\n{from}\nThis is my text\nBye");
        run(&mut s, "compose.set", json!({"body": own}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        if body(&s) != format!("{own}\n\nAvery Quinn\nLumen Studio") {
            wrong.push((steps, body(&s)));
        }
        run(&mut s, "compose.discard", json!({}));
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    run(&mut s, "mail.reply", json!({"id": id}));
    run(&mut s, "compose.editQuote", json!({}));
    let made = body(&s);
    run(&mut s, "compose.undo", json!({}));
    run(&mut s, "compose.redo", json!({}));
    run(&mut s, "compose.set", json!({"account": none, "from": ""}));
    run(&mut s, "compose.set", json!({"account": a, "from": ""}));
    assert_eq!(body(&s), made);
}

/// The original is found by its From line as it is written there: a sender's name with characters
/// that aren't shown, or too long to be shown whole, reads otherwise there than in the message.
#[test]
fn a_signature_put_back_goes_above_the_original_of_a_sender_shown_otherwise() {
    use mailcraft_model::{Address, Body, FolderKind, Message};
    let mut s = session();
    let a = account(&s);
    let none = run(&mut s, "account.add", json!({"email": "bo@example.org", "name": "Bo"}))["id"].as_u64().unwrap();
    run(&mut s, "signature.defaults", json!({"account": none, "new": "", "reply": ""}));
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    for name in ["Kit\u{202e} Moss\u{200b}".to_string(), "Kit ".repeat(500)] {
        let from = Address::new(&name, "kit@example.org");
        let body = Body { text: "Original words".into(), html: None };
        let original = Message { account: a, folder: inbox, from: from.clone(), subject: "Plans".into(), body, ..Default::default() };
        let id = s.mailbox.add_message(original).unwrap();
        run(&mut s, "mail.reply", json!({"id": id}));
        run(&mut s, "compose.set", json!({"account": none, "from": ""}));
        run(&mut s, "compose.set", json!({"account": a, "from": ""}));
        let written = s.compose.as_ref().unwrap().body.plain();
        assert!(!written.contains(&from.full()), "the name is shown as it is: {written:?}");
        assert!(written.starts_with("\n\nAvery Quinn\nLumen Studio\n\n-----Original Message-----"), "{written:?}");
        run(&mut s, "compose.discard", json!({}));
    }
}
