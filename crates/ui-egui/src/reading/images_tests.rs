// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The budget of textures for the pictures of the message on screen holds, however large the
//! pictures are that the message declares small.

use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_model::{Address, Attachment, Body, Mailbox, Message};
use serde_json::json;

use super::images::{CACHE_BYTES, CACHE_PICTURES, Done, Picture, Pictures};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

/// A flat PNG of `w`×`h` pixels (a few kilobytes however large).
fn flat(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(w, h, image::Rgba([0x1f, 0x5f, 0x8b, 0xff]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// A message of `count` pictures, each declared `shown`×`shown` points, the n-th `w`×(`h`+n) pixels.
fn message(count: u32, w: u32, h: u32, shown: u32) -> Message {
    let html: String = (0..count).map(|i| format!("<img src=\"cid:p{i}@example.org\" width={shown} height={shown}>")).collect();
    Message {
        from: Address::new("A", "a@example.org"),
        to: vec![Address::new("Avery Quinn", "avery@lumen-works.example")],
        subject: "Pictures".into(),
        date: NOW - 3_600,
        received: NOW - 3_600,
        read: true,
        body: Body { text: String::new(), html: Some(html) },
        headers: vec![
            ("Authentication-Results".into(), "mx.example.org; dmarc=pass header.from=example.org".into()),
            ("Received".into(), "from mail.example.org (mail.example.org [198.51.100.7]) by mx.example.org with ESMTPS id 1".into()),
        ],
        hops_kept: true,
        attachments: (0..count)
            .map(|i| Attachment {
                content_id: format!("p{i}@example.org"),
                inline: true,
                ..Attachment::new(format!("p{i}.png"), "image/png", flat(w, h + i))
            })
            .collect(),
        ..Message::default()
    }
}

/// A window on a mailbox of the given message and one without pictures; both ids.
fn window(m: Message) -> (egui_kittest::Harness<'static, MailApp>, u64, u64) {
    let mut mailbox = Mailbox::with_local_account("Avery Quinn", "avery@lumen-works.example");
    let inbox = mailbox.inbox().unwrap();
    let mut plain = message(0, 1, 1, 1);
    plain.subject = "Nothing to see".into();
    plain.folder = inbox;
    let plain = mailbox.add_message(plain).unwrap();
    let mut m = m;
    m.folder = inbox;
    let id = mailbox.add_message(m).unwrap();
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let mut harness =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 800.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness.ctx.input_mut(|i| i.max_texture_side = 8192);
    (harness, id, plain)
}

/// How many pictures are kept, how many have a texture, and the bytes of those textures.
fn held(harness: &egui_kittest::Harness<'static, MailApp>) -> (usize, usize, usize) {
    let pictures = Pictures::of(&harness.ctx);
    let pictures = pictures.lock().unwrap();
    let (kept, decoded) = pictures.counts();
    (kept, decoded, pictures.texture_bytes())
}

#[test]
fn tall_pictures_declared_small_take_textures_of_the_size_they_are_shown_at() {
    let (mut harness, id, _) = window(message(40, 860, 8192, 4));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(80);
    let (kept, decoded, bytes) = held(&harness);
    assert_eq!(kept, 40);
    assert!(decoded > 0, "no texture was made");
    assert!(bytes <= CACHE_BYTES, "{bytes} bytes of textures");
    // 4×4 points: a texture is a few pixels wide, not the pane's width.
    assert!(bytes <= 8 * 1024 * 1024, "{decoded} textures, {bytes} bytes");
}

#[test]
fn pictures_on_screen_do_not_pass_the_picture_count() {
    let (mut harness, id, _) = window(message(100, 16, 16, 4));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(200);
    let (_, decoded, bytes) = held(&harness);
    assert!(decoded <= CACHE_PICTURES, "{decoded} textures");
    assert!(bytes <= CACHE_BYTES);
}

#[test]
fn a_picture_is_given_a_texture_for_the_size_it_is_shown_at() {
    let (mut harness, id, _) = window(message(1, 800, 600, 400));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(10);
    let (_, decoded, bytes) = held(&harness);
    assert_eq!(decoded, 1);
    // Not the picture's own 800 pixels across, and not much less than the 400 points asked for.
    assert!((300 * 225 * 4..=700 * 525 * 4).contains(&bytes), "{bytes}");
}

#[test]
fn pictures_scrolled_out_and_back_are_not_decoded_again() {
    let (mut harness, id, plain) = window(message(10, 64, 64, 32));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(40);
    let (_, decoded, _) = held(&harness);
    let decodes = Pictures::of(&harness.ctx).lock().unwrap().decodes();
    assert!(decoded > 0 && decodes >= decoded);
    // Frames with no picture in them (a gap in a long message, or another message) keep them.
    harness.state_mut().execute("mail.select", json!({"id": plain})).unwrap();
    harness.run_steps(10);
    assert_eq!(held(&harness).1, decoded);
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(10);
    assert_eq!(held(&harness).1, decoded);
    assert_eq!(Pictures::of(&harness.ctx).lock().unwrap().decodes(), decodes);
}

#[test]
fn textures_are_let_go_when_no_picture_has_been_shown_for_a_while() {
    let (mut harness, id, plain) = window(message(10, 64, 64, 32));
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(40);
    assert!(held(&harness).1 > 0);
    harness.state_mut().execute("mail.select", json!({"id": plain})).unwrap();
    harness.run_steps(4);
    assert!(held(&harness).1 > 0);
    Pictures::of(&harness.ctx).lock().unwrap().release_after(6.0);
    assert_eq!(held(&harness).1, 0);
    assert_eq!(held(&harness).2, 0);
    // And they come back with the message.
    harness.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    harness.run_steps(40);
    assert!(held(&harness).1 > 0);
}

/// Pictures shown by themselves, a frame (a tenth of a second) at a time.
struct Shelf {
    ctx: egui::Context,
    pictures: Pictures,
    time: f64,
}

/// What a picture was in a frame: its texture and how wide that is, on its way, or a stand-in.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Seen {
    Ready(egui::TextureId, usize),
    Pending,
    Failed,
}

impl Seen {
    fn width(self) -> usize {
        if let Seen::Ready(_, width) = self { width } else { 0 }
    }
}

impl Shelf {
    fn new() -> Shelf {
        Shelf { ctx: egui::Context::default(), pictures: Pictures::default(), time: 0.0 }
    }

    /// One frame with these pictures in it, drawn in this order, each in a rectangle of this size.
    fn frame(&mut self, shown: &[(&Arc<Vec<u8>>, egui::Vec2)]) -> Vec<Seen> {
        self.time += 0.1;
        let input = egui::RawInput { max_texture_side: Some(8_192), time: Some(self.time), ..Default::default() };
        let (pictures, mut seen) = (&mut self.pictures, Vec::new());
        let mut drawn = self.ctx.run_ui(input, |ui| {
            seen = shown
                .iter()
                .map(|(data, size)| match pictures.texture(ui.ctx(), data, *size) {
                    Picture::Ready(texture) => Seen::Ready(texture.id(), texture.size()[0]),
                    Picture::Pending => Seen::Pending,
                    Picture::Failed => Seen::Failed,
                })
                .collect();
        });
        // (Nothing draws here: what was to go to the graphics card is let go of.)
        drawn.textures_delta.clear();
        assert!(self.pictures.texture_bytes() <= CACHE_BYTES, "{} bytes of textures", self.pictures.texture_bytes());
        seen
    }

    /// The last of `frames` such frames.
    fn frames(&mut self, frames: usize, shown: &[(&Arc<Vec<u8>>, egui::Vec2)]) -> Vec<Seen> {
        (0..frames).map(|_| self.frame(shown)).last().unwrap()
    }
}

/// `count` screenshots of 2560 pixels across, no two alike (14.7 MB of texture each).
fn screenshots(count: u32) -> Vec<Arc<Vec<u8>>> {
    (0..count).map(|n| Arc::new(flat(2560, 1440 + n))).collect()
}

const WHOLE: egui::Vec2 = egui::vec2(2560.0, 1440.0);

#[test]
fn a_picture_shown_wider_than_a_column_of_text_is_given_a_texture_as_wide() {
    // A screenshot pasted into a message in a wide window is drawn across all of it: a texture of
    // a text column's width stretched over that is a blur.
    let data = Arc::new(flat(2560, 1440));
    let mut shelf = Shelf::new();
    for (shown, least) in [(1800.0, 1800), (2560.0, 2560), (4000.0, 2560)] {
        let width = shelf.frames(6, &[(&data, egui::vec2(shown, shown * 9.0 / 16.0))])[0].width();
        // Never more than the picture has.
        assert!((least..=2560).contains(&width), "shown {shown} wide from {width} pixels");
    }
}

#[test]
fn large_pictures_read_one_after_another_are_each_shown_whole() {
    // More of them than the memory for pictures holds: the ones read past make room.
    let (data, mut shelf) = (screenshots(8), Shelf::new());
    for (n, picture) in data.iter().enumerate() {
        assert_eq!(shelf.frames(4, &[(picture, WHOLE)])[0].width(), 2560, "picture {n}");
    }
    // And back again.
    for (n, picture) in data.iter().enumerate().rev() {
        assert_eq!(shelf.frames(4, &[(picture, WHOLE)])[0].width(), 2560, "picture {n}");
    }
}

#[test]
fn more_pictures_on_the_screen_than_fit_are_all_shown_and_keep_their_size() {
    // All of them in every frame: none can make room for another, so the later ones are less sharp.
    let (data, mut shelf) = (screenshots(10), Shelf::new());
    let shown: Vec<_> = data.iter().map(|d| (d, WHOLE)).collect();
    let mut last = vec![Seen::Pending; data.len()];
    for frame in 0..60 {
        let seen = shelf.frame(&shown);
        for (n, (now, before)) in seen.iter().zip(&last).enumerate() {
            assert_ne!(*now, Seen::Failed, "picture {n} is a stand-in in frame {frame}");
            // Once it is there, it is that texture that stays.
            assert!(*before == Seen::Pending || now == before, "picture {n} went from {before:?} to {now:?} in frame {frame}");
        }
        last = seen;
    }
    let widths: Vec<usize> = last.iter().map(|s| s.width()).collect();
    assert!(widths.iter().all(|w| *w >= 256), "{widths:?}");
    assert_eq!(widths[0], 2560);
    // Fewer of them on the screen: there is room for the rest to be sharp.
    assert_eq!(shelf.frames(20, &shown[8..])[1].width(), 2560);
}

#[test]
fn a_picture_coming_into_view_takes_no_texture_of_one_drawn_after_it() {
    // Scrolled up by a picture: the new one is drawn first, when the others were last seen in the
    // frame before.
    let (data, mut shelf) = (screenshots(7), Shelf::new());
    let shown: Vec<_> = data.iter().map(|d| (d, WHOLE)).collect();
    let before = shelf.frames(20, &shown[1..]);
    for frame in 0..20 {
        let seen = shelf.frame(&shown);
        assert_eq!(seen[1..], before, "in frame {frame}");
    }
    assert_ne!(shelf.frame(&shown)[0].width(), 0);
}

#[test]
fn more_pictures_than_are_kept_are_not_swapped_about_while_they_are_on_the_screen() {
    let data: Vec<_> = (0..80).map(|n| Arc::new(flat(16, 16 + n))).collect();
    let shown: Vec<_> = data.iter().map(|d| (d, egui::vec2(16.0, 16.0))).collect();
    let mut shelf = Shelf::new();
    let before = shelf.frames(80, &shown[20..]);
    assert!(before.iter().all(|s| s.width() > 0));
    // Twenty more come into view above them.
    for frame in 0..40 {
        assert_eq!(shelf.frame(&shown)[20..], before, "in frame {frame}");
    }
    // Those are shown once there is room for them.
    assert!(shelf.frames(40, &shown[..20]).iter().all(|s| s.width() > 0));
}

#[test]
fn a_drawing_being_drawn_has_its_room_kept() {
    // It is drawn on a thread of its own: pictures decoded meanwhile leave the room it will take.
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='2560' height='1440'><rect width='9' height='9'/></svg>";
    let (data, drawing, mut shelf) = (screenshots(9), Arc::new(svg.to_vec()), Shelf::new());
    // Read, and begun to be drawn.
    let begun = std::time::Instant::now();
    while shelf.pictures.decodes() < 2 {
        assert!(begun.elapsed() < std::time::Duration::from_secs(10), "never begun");
        shelf.frame(&[(&drawing, WHOLE)]);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let answer = shelf.pictures.hold_drawing();
    let mut shown: Vec<_> = data.iter().map(|d| (d, WHOLE)).collect();
    shown.push((&drawing, WHOLE));
    shelf.frames(20, &shown);
    if let Some(answer) = answer {
        answer.send(Done::Drawn(super::svg::decode(svg, 8_192, 2_560))).unwrap();
    }
    // (Every frame asserts that the cap holds.)
    let seen = shelf.frames(3, &shown);
    assert!(seen.iter().all(|s| s.width() > 0), "{seen:?}");
}

#[test]
fn a_picture_is_not_decoded_at_every_step_of_a_window_being_dragged_wider() {
    let data = Arc::new(flat(2560, 1440));
    let at = |width: f32| egui::vec2(width, width * 9.0 / 16.0);
    let mut shelf = Shelf::new();
    let small = shelf.frames(4, &[(&data, at(640.0))])[0];
    assert_eq!((small.width(), shelf.pictures.decodes()), (640, 1));
    for step in 1_u8..=20 {
        // What it has is stretched meanwhile.
        assert_eq!(shelf.frame(&[(&data, at(640.0 + 64.0 * f32::from(step)))])[0], small);
    }
    assert_eq!(shelf.frames(5, &[(&data, at(1920.0))])[0].width(), 1920);
    assert_eq!(shelf.pictures.decodes(), 2);
    // Shown in two places at once, each wider than what it has: one texture, for the wider.
    let both = [(&data, at(2200.0)), (&data, at(2400.0))];
    assert_eq!(shelf.frames(8, &both)[1].width(), 2432);
    assert!(shelf.pictures.decodes() <= 4);
}
