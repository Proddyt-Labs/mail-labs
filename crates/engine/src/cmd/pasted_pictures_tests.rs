// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures written into pasted HTML as `data:` addresses, kept in the signature or the message they
//! are pasted into, where they stood in the text.

use serde_json::{Value, json};

use crate::{Session, sample};
use mailcraft_time::{Date, DateTime};

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    Session::at(sample::mailbox(now, 0), now, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\nIHDR....".to_vec();
    v.resize(v.len() + 40, 7);
    v
}

fn data_uri(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", mailcraft_charset::base64::STANDARD.encode(bytes))
}

/// What a copy of a logo above two lines of a signature writes.
fn copied(bytes: &[u8]) -> String {
    format!(
        "<img src=\"{}\" width=\"96\" alt=\"Lumen logo\"><br><span style=\"font-weight:bold;color:#1f6feb;\">Avery Quinn</span><br>Lumen Studio",
        data_uri(bytes)
    )
}

#[test]
fn a_logo_pasted_with_its_text_into_a_signature_is_kept_where_it_stood() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    let out = run(&mut s, "edit.paste", json!({"html": copied(&png()), "text": "Avery Quinn\nLumen Studio"}));
    assert!(out.get("note").is_none(), "{out}");
    let e = s.signature_edit.as_ref().unwrap();
    let pictures = e.signature.pictures();
    assert_eq!(pictures.len(), 1, "{pictures:?}");
    assert_eq!((pictures[0].mime.as_str(), pictures[0].data.to_vec(), pictures[0].width), ("image/png", png(), Some(96)));
    assert_eq!(pictures[0].alt, "Lumen logo");
    // The picture is the first thing in the text, then the name, in bold and blue.
    let plain = e.body.plain();
    assert!(plain.starts_with(mailcraft_model::rich::OBJECT) && plain.contains("Avery Quinn") && plain.contains("Lumen Studio"), "{plain:?}");
    let at = plain.chars().position(|c| c == 'A').unwrap();
    let style = e.body.text().style_at(at);
    assert!(style.bold && style.color.as_deref() == Some("#1f6feb"), "{style:?}");
    // Saved, it is the signature's.
    run(&mut s, "signature.save", json!({}));
    assert_eq!(s.mailbox.signature("Work").unwrap().pictures().len(), 1);
}

#[test]
fn a_picture_that_does_not_fit_a_signature_is_left_out_and_the_text_is_pasted_and_it_is_said() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    let mut big = png();
    big.resize(mailcraft_model::signature::MAX_PICTURE_BYTES + 1, 0);
    let out = run(&mut s, "edit.paste", json!({"html": copied(&big)}));
    assert!(out["note"].as_str().is_some_and(|n| n.contains("left out")), "{out}");
    let e = s.signature_edit.as_ref().unwrap();
    assert!(e.signature.pictures().is_empty() && e.body.plain().contains("Avery Quinn"), "{:?}", e.body.plain());
}

#[test]
fn what_is_not_a_picture_or_not_decodable_is_never_taken() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    for src in [
        "data:image/png;base64,!!!!",
        "data:text/html;base64,PGI+eDwvYj4=",
        "data:image/png,not-base64",
        &data_uri(b"<html>not a picture</html>"),
        "data:",
        "https://example.org/logo.png",
        "javascript:alert(1)",
    ] {
        let out = run(&mut s, "edit.paste", json!({"html": format!("<p>Hello</p><img src=\"{src}\">")}));
        let _ = out;
        assert!(s.signature_edit.as_ref().unwrap().signature.pictures().is_empty(), "{src}");
    }
}

#[test]
fn a_logo_pasted_into_a_message_is_kept_in_the_message() {
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    run(&mut s, "compose.set", json!({"format": "html"}));
    run(&mut s, "edit.paste", json!({"html": copied(&png())}));
    let c = s.compose.as_ref().unwrap();
    assert_eq!(c.pictures.len(), 1);
    assert_eq!((c.pictures[0].mime.as_str(), c.pictures[0].data.to_vec()), ("image/png", png()));
    assert!(c.body.plain().starts_with(mailcraft_model::rich::OBJECT), "{:?}", c.body.plain());
    // It goes out as part of the message.
    let id = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(m.attachments.iter().any(|a| a.inline && a.mime == "image/png"), "{:?}", m.attachments.iter().map(|a| &a.mime).collect::<Vec<_>>());
}

/// A picture of `len` bytes (a PNG's first bytes, then filler).
fn picture_of(len: usize) -> Vec<u8> {
    let mut v = png();
    v.resize(len, 0);
    v
}

#[test]
fn a_logo_of_100_kb_pasted_into_a_signature_is_kept() {
    let logo = picture_of(100 * 1024);
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    let out = run(&mut s, "edit.paste", json!({"html": copied(&logo)}));
    assert!(out.get("note").is_none(), "{out}");
    assert_eq!(s.signature_edit.as_ref().unwrap().signature.pictures().len(), 1, "in the signature");
}

#[test]
fn a_logo_of_100_kb_pasted_into_a_message_is_kept() {
    let logo = picture_of(100 * 1024);
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    run(&mut s, "compose.set", json!({"format": "html"}));
    let out = run(&mut s, "edit.paste", json!({"html": copied(&logo)}));
    let c = s.compose.as_ref().unwrap();
    let sizes: Vec<usize> = c.pictures.iter().map(|p| p.data.len()).collect();
    assert!(sizes.contains(&logo.len()), "the logo is in the message: {sizes:?} {out} {:?}", c.body.plain());
}

#[test]
fn a_paste_that_comes_to_the_pictures_cap_keeps_the_pictures_it_just_added() {
    // The message holds 20 pictures no text stands for (undo could bring them back), and the paste
    // brings 16: the cap of 30 is reached at the 11th. The 20 old ones make room; the 10 the paste
    // added before it are not dropped for being not yet in the text.
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    run(&mut s, "compose.set", json!({"format": "html"}));
    {
        let c = s.compose.as_mut().unwrap();
        for n in 0..20 {
            mailcraft_model::pictures::add(&mut c.pictures, &mut c.picture_seq, &Default::default(), "old.png", picture_of(100 + n), None, None)
                .unwrap();
        }
    }
    let imgs: String = (0..16).map(|n| format!("<img src=\"{}\">", data_uri(&picture_of(200 + n)))).collect();
    run(&mut s, "edit.paste", json!({"html": format!("<p>x</p>{imgs}")}));
    let c = s.compose.as_ref().unwrap();
    let held: std::collections::HashSet<u32> = c.body.text().pictures().into_iter().collect();
    assert_eq!(held.len(), 16, "all 16 stand in the text");
    assert!(held.iter().all(|id| c.pictures.iter().any(|p| p.id == *id)), "and every one of them is kept");
}

#[test]
fn a_picture_pasted_into_a_plain_text_message_is_not_kept() {
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    run(&mut s, "compose.formatPlain", json!({}));
    run(&mut s, "edit.paste", json!({"html": copied(&png())}));
    assert!(s.compose.as_ref().unwrap().pictures.is_empty());
}

#[test]
fn many_huge_or_hostile_pictures_in_a_paste_never_panic() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    let one = format!("<img src=\"{}\">", data_uri(&png()));
    let html = format!("<p>x</p>{}", one.repeat(40));
    let _ = s.run("edit.paste", &json!({"html": html}));
    assert!(s.signature_edit.as_ref().unwrap().signature.pictures().len() <= mailcraft_model::signature::MAX_PICTURES);
    for html in [
        "<img src=\"data:image/png;base64,",
        "<img src='data:image/png;base64,AAAA' width=-5 alt=\"\u{202e}\">",
        "<img data:",
        "<IMG SRC=DATA:image/gif;base64,R0lGODlhAQABAAAAACw=>",
    ] {
        let _ = s.run("edit.paste", &json!({"html": html}));
    }
}

#[test]
fn one_picture_named_ten_thousand_times_is_kept_once_and_fast() {
    let started = std::time::Instant::now();
    let mut s = session();
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
    run(&mut s, "compose.set", json!({"format": "html"}));
    let html = format!("<img src=\"{}\">{}", data_uri(&png()), "<img src=\"cid:pasted-0\">".repeat(10_000));
    run(&mut s, "edit.paste", json!({"html": html}));
    let c = s.compose.as_ref().unwrap();
    assert!(c.pictures.len() <= 1, "{}", c.pictures.len());
    assert!(c.body.text().pictures().len() <= 1);
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn a_picture_marker_written_as_text_in_a_paste_never_brings_back_a_kept_picture() {
    // A picture deleted from the text is still kept for undo. Pasted HTML that writes the picture
    // mark (U+FFFC) as a character reference, around that picture's id, beside a picture of its
    // own, must not make it stand in the text again, and so must not send it.
    let secret = picture_of(321);
    for reference in ["&#65532;", "&#xFFFC;", "&#x0fffc;", "\u{fffc}"] {
        let mut s = session();
        run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Plan"}));
        run(&mut s, "compose.set", json!({"format": "html"}));
        let id = {
            let c = s.compose.as_mut().unwrap();
            mailcraft_model::pictures::add(&mut c.pictures, &mut c.picture_seq, &Default::default(), "kept.png", secret.clone(), None, None).unwrap()
        };
        let html = format!("<img src=\"{}\"> a {reference}{id}{reference} b", data_uri(&png()));
        run(&mut s, "edit.paste", json!({"html": html}));
        let c = s.compose.as_ref().unwrap();
        assert!(!c.body.text().pictures().contains(&id), "{reference}: the kept picture stands in the text: {:?}", c.body.plain());
        let sent = run(&mut s, "compose.send", json!({}))["id"].as_u64().unwrap();
        let m = s.mailbox.message(sent).unwrap();
        assert!(!m.attachments.iter().any(|a| a.data.to_vec() == secret), "{reference}: the kept picture was sent");
        assert!(m.attachments.iter().any(|a| a.data.to_vec() == png()), "{reference}: the pasted one was");
    }
}

/// A picture's id in a signature being edited is never given out again (#2429): a picture pasted,
/// deleted and a second one pasted have two ids, so Undo bringing the first back never shows the
/// second in its place.
#[test]
fn a_signature_picture_deleted_and_another_pasted_have_two_ids() {
    let mut s = session();
    run(&mut s, "signature.set", json!({"name": "Work", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Work"}));
    let ids = |s: &Session| s.signature_edit.as_ref().unwrap().body.text().pictures();
    run(&mut s, "edit.paste", json!({"html": copied(&png()), "text": "Avery Quinn"}));
    let first = ids(&s);
    assert_eq!(first.len(), 1);
    let len = s.signature_edit.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": 0, "to": len}));
    run(&mut s, "compose.delete", json!({}));
    assert!(ids(&s).is_empty());
    let mut other = png();
    other.push(1);
    run(&mut s, "edit.paste", json!({"html": copied(&other), "text": "Avery Quinn"}));
    let second = ids(&s);
    assert_eq!(second.len(), 1);
    assert_ne!(first, second, "the second picture has an id of its own");
    // The picture added from a file after that has one of its own too.
    let added = run(&mut s, "signature.picture.add", json!({"data": mailcraft_charset::base64::STANDARD.encode(png()), "file": "logo.png"}));
    assert!(!first.contains(&(added["id"].as_u64().unwrap() as u32)) && !second.contains(&(added["id"].as_u64().unwrap() as u32)));
    // Opened with a picture it holds, that picture's id is not given out after it is deleted.
    run(&mut s, "signature.close", json!({"discard": true}));
    run(&mut s, "signature.set", json!({"name": "Home", "text": ""}));
    run(&mut s, "signature.open", json!({"name": "Home"}));
    run(&mut s, "edit.paste", json!({"html": copied(&png()), "text": "Avery Quinn"}));
    run(&mut s, "signature.save", json!({}));
    run(&mut s, "signature.close", json!({}));
    run(&mut s, "signature.open", json!({"name": "Home"}));
    let held = ids(&s);
    let len = s.signature_edit.as_ref().unwrap().body.text().len();
    run(&mut s, "compose.select", json!({"from": 0, "to": len}));
    run(&mut s, "compose.delete", json!({}));
    run(&mut s, "edit.paste", json!({"html": copied(&png()), "text": "Avery Quinn"}));
    assert!(ids(&s).iter().all(|id| !held.contains(id)), "{held:?} {:?}", ids(&s));
}
