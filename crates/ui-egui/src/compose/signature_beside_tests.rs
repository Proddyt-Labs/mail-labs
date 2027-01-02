// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A signature laid out "Picture beside text" is drawn in the message as it goes out (#2068): its
//! picture on the left and the rest of the signature on its right, not the picture above the text.

use serde_json::json;

use super::*;
use crate::compose::tests::{Window, app, window};

/// A picture 200 by 100 pixels.
fn png() -> Vec<u8> {
    use image::ImageEncoder as _;
    let rgb: Vec<u8> = (0..200 * 100).flat_map(|i: u32| [(i % 251) as u8, 90, 160]).collect();
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out).write_image(&rgb, 200, 100, image::ExtendedColorType::Rgb8).unwrap();
    out
}

/// A new message in HTML with a signature of a picture and two lines under it, laid out as
/// `layout` (the steps of the issue).
fn writing_with(layout: &str) -> Window {
    writing_with_lead(layout, json!({}))
}

/// As [`writing_with`], the picture's paragraph also given `lead` (its alignment, level or a
/// line break after the picture).
fn writing_with_lead(layout: &str, lead: serde_json::Value) -> Window {
    writing_on(layout, lead, |a| {
        a.execute("mail.new", json!({})).unwrap();
    })
}

/// As [`writing_with_lead`], the message started by `start` (a new one, or a reply that puts the
/// original after the signature).
fn writing_on(layout: &str, lead: serde_json::Value, start: impl FnOnce(&mut crate::MailApp)) -> Window {
    let mut a = app();
    a.execute("signature.set", json!({"name": "Test", "text": " "})).unwrap();
    a.execute("signature.picture.add", json!({"name": "Test", "data": crate::files::base64_lite::encode(&png()), "file": "logo.png"})).unwrap();
    let id = a.session.mailbox.signature("Test").unwrap().pictures().first().unwrap().id;
    let mut first = json!({"runs": [{"picture": id}]});
    if let (Some(first), Some(extra)) = (first.as_object_mut(), lead.as_object()) {
        for (k, v) in extra {
            if k == "break" {
                first["runs"].as_array_mut().unwrap().push(json!({"text": LINE_BREAK.to_string()}));
            } else if k == "before" {
                first["runs"].as_array_mut().unwrap().insert(0, json!({"text": v}));
            } else {
                first.insert(k.clone(), v.clone());
            }
        }
    }
    let body = json!({"paragraphs": [first, {"runs": [{"text": "Avery Quinn"}]}, {"runs": [{"text": "Lumen Studio"}]}]});
    a.execute("signature.set", json!({"name": "Test", "body": body})).unwrap();
    a.execute("signature.layout", json!({"name": "Test", "value": layout})).unwrap();
    start(&mut a);
    a.execute("compose.signature", json!({"name": "Test"})).unwrap();
    let mut h = window(a);
    h.run_steps(4);
    h
}

/// The signature's paragraphs as drawn: where each starts on the left (past its indent) and its top,
/// and the picture's right edge (none in plain text, which shows no pictures).
fn drawn(h: &Window) -> (Vec<(f32, f32)>, Option<f32>) {
    let store = store(&h.ctx, id(h.state()));
    let layout = store.lock().unwrap();
    let first = layout.paras.iter().position(|p| p.source.signature).expect("the signature is in the text");
    let paras: Vec<(f32, f32)> = layout.paras[first..].iter().filter(|p| p.source.signature).map(|p| (p.indent(), p.top)).collect();
    let picture = layout.paras[first].pictures.first().map(|b| b.rect.max.x);
    (paras, picture)
}

/// Pictures of the message being written, in both themes, when `MAILCRAFT_SHOTS_DIR` is set.
fn shots(h: &mut Window, name: &str) {
    if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
        for theme in ["light", "dark"] {
            h.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
            h.run_steps(3);
            h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
}

#[test]
fn the_text_of_a_signature_laid_out_picture_beside_text_is_drawn_right_of_its_picture() {
    let mut h = writing_with("pictureLeft");
    shots(&mut h, "signature-beside");
    let (paras, picture) = drawn(&h);
    let picture = picture.expect("its first paragraph is the picture");
    assert_eq!(paras.len(), 3, "{paras:?}");
    let (lead, name, studio) = (paras[0], paras[1], paras[2]);
    assert!(name.0 >= picture + BESIDE_GAP - 0.5 && studio.0 == name.0, "the text starts right of the picture: {paras:?}, picture to {picture}");
    assert_eq!(name.1, lead.1, "the text starts level with the picture's top: {paras:?}");
    assert!(studio.1 > name.1, "{paras:?}");
}

#[test]
fn a_signature_laid_out_in_line_or_picture_above_text_keeps_its_picture_above_the_text() {
    for layout in ["inline", "pictureAbove"] {
        let h = writing_with(layout);
        let (paras, _) = drawn(&h);
        let (lead, name) = (paras[0], paras[1]);
        assert_eq!(name.0, lead.0, "{layout}: {paras:?}");
        assert!(name.1 > lead.1, "{layout}: the text is under the picture: {paras:?}");
    }
}

#[test]
fn in_plain_text_the_signature_is_drawn_as_it_stands() {
    let mut h = writing_with("pictureLeft");
    h.state_mut().execute("compose.formatPlain", json!({})).unwrap();
    h.run_steps(3);
    let (paras, _) = drawn(&h);
    assert_eq!(paras[0].0, paras[1].0, "{paras:?}");
}

/// A reply to a plain-text message, made HTML: its original follows the signature in the text.
fn replying() -> Window {
    writing_on("pictureLeft", json!({}), |a| {
        let id =
            a.session.mailbox.messages.values().find(|m| m.subject == "Q4 roadmap review moved to Thursday" && m.body.html.is_none()).unwrap().id;
        a.execute("mail.reply", json!({"id": id})).unwrap();
        a.execute("compose.formatHtml", json!({})).unwrap();
    })
}

#[test]
fn what_follows_the_signature_starts_under_its_picture_and_the_picture_is_still_picked_by_the_pointer() {
    let h = replying();
    let store = store(&h.ctx, id(h.state()));
    let layout = store.lock().unwrap();
    let first = layout.paras.iter().position(|p| p.source.signature).unwrap();
    let lead = &layout.paras[first];
    let bottom = lead.top + lead.height();
    // Nothing is drawn over the picture: what follows the signature starts under it,
    // and the body is at least as tall as it.
    let after = layout.paras.iter().skip(first + 1).find(|p| !p.source.signature).expect("the original follows the signature");
    assert!(after.top >= bottom - 0.5, "{} under {}", after.top, bottom);
    assert!(layout.height >= bottom - 0.5);
    // A point on the picture is the picture's; a point right of it, on the text, is the text's.
    let b = lead.pictures.first().unwrap();
    let on_picture = vec2(lead.indent() + b.rect.center().x, lead.top + b.rect.center().y);
    let (place, _, _) = layout.picture_hit(on_picture).expect("the picture is under the pointer");
    assert_eq!(place, lead.start);
    let name = &layout.paras[first + 1];
    let on_text = vec2(name.indent() + 2.0, name.top + name.height() / 2.0);
    assert!(layout.picture_hit(on_text).is_none());
    assert_eq!(layout.hit(on_text), name.start, "the start of the name");
    let studio = &layout.paras[first + 2];
    assert!(studio.top + studio.height() < bottom - 4.0, "the picture is taller than the text");
}

/// With the picture taller than the text beside it, Up and Down cross the gap under the text both
/// ways: Down from the text's last line goes on to what follows the signature, and Up from there
/// comes back to that line, not stuck on either.
#[test]
fn up_and_down_cross_the_gap_under_the_text_beside_a_tall_picture() {
    use egui::Key;

    use crate::compose::tests::{key, sel};

    let mut h = replying();
    let (studio, column) = {
        let store = store(&h.ctx, id(h.state()));
        let layout = store.lock().unwrap();
        let first = layout.paras.iter().position(|p| p.source.signature).unwrap();
        let studio = &layout.paras[first + 2];
        // Six characters into the text's last line: the column the caret keeps.
        ((studio.start, studio.end()), layout.caret(studio.start + 6).center().x)
    };
    let x = |h: &Window| {
        let store = store(&h.ctx, id(h.state()));
        let layout = store.lock().unwrap();
        layout.caret(sel(h).head).center().x
    };
    h.state_mut().execute("compose.select", json!({"from": studio.0 + 6})).unwrap();
    h.state_mut().want_body_focus();
    h.run_steps(2);
    assert!(super::has_focus(&h.ctx));
    // The reply's empty line follows the signature: Down goes to it.
    key(&mut h, Key::ArrowDown);
    let next = sel(&h).head;
    assert_eq!(next, studio.1 + 1, "Down from the text's last line goes to what follows");
    key(&mut h, Key::ArrowUp);
    assert_eq!(sel(&h).head, studio.0 + 6, "Up comes back to the text's last line, in the same column");
    // With text there instead, Down lands in it in the same column, and Up comes back.
    key(&mut h, Key::ArrowDown);
    key(&mut h, Key::Delete);
    h.state_mut().execute("compose.select", json!({"from": studio.0 + 6})).unwrap();
    h.run_steps(2);
    key(&mut h, Key::ArrowDown);
    let down = sel(&h).head;
    assert!(down > next, "Down keeps the column, not the start of what follows: {down}");
    let (pointer, line) = {
        let store = store(&h.ctx, id(h.state()));
        let layout = store.lock().unwrap();
        let p = layout.paras.iter().find(|p| p.start == next).unwrap();
        let row = p.galley.rows.first().unwrap().rect();
        (layout.hit(vec2(column, p.top + row.center().y)), layout.paras.iter().find(|p| p.start == next).map(|p| p.chars))
    };
    assert_eq!(down, pointer, "where a click in that column on its first line goes ({line:?} characters, at {})", x(&h));
    key(&mut h, Key::ArrowUp);
    assert_eq!(sel(&h).head, studio.0 + 6, "and Up comes back to it");
}

/// A centred, right-aligned or indented picture, or one after spaces or before a line break, is not where
/// the sent table puts it, so the signature is drawn as it stands (picture above the text).
#[test]
fn a_picture_off_the_margin_or_with_a_line_break_keeps_the_signature_as_it_stands() {
    for lead in [json!({"align": "center"}), json!({"align": "right"}), json!({"level": 1}), json!({"break": true}), json!({"before": "   "})] {
        let h = writing_with_lead("pictureLeft", lead.clone());
        let (paras, _) = drawn(&h);
        let (first, name) = (paras[0], paras[1]);
        assert!(name.1 > first.1, "{lead}: the text is under the picture: {paras:?}");
        assert_eq!(name.0, 0.0, "{lead}: the text is not moved right of the picture: {paras:?}");
    }
}
