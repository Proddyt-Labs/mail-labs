// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3227: a GIF that moves has a circle in its middle, plays on a click there and stops on another;
//! told from its blocks, whatever a hostile file has in them.
//!
//! The people, addresses and pictures are invented.

use std::sync::Arc;

use egui::{Pos2, Rect, pos2, vec2};

use super::written_pictures::b64;
use super::{Window, app_with, gif, message, png, select, window};
use crate::reading::gif::{circle, moves, takes};
use crate::reading::images::{Picture, Pictures};
use crate::reading::layout::ItemKind;

/// A GIF of `frames` frames, each of one colour of its own, shown for `ms` each.
fn moving(w: u32, h: u32, frames: u8, ms: u32) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
        for n in 0..frames {
            let shade = 40 + n * 60;
            let picture = image::RgbaImage::from_pixel(w, h, image::Rgba([shade, 0, 255 - shade, 255]));
            encoder.encode_frame(image::Frame::from_parts(picture, 0, 0, image::Delay::from_numer_denom_ms(ms, 1))).unwrap();
        }
    }
    out
}

#[test]
fn only_a_gif_of_more_than_one_frame_moves() {
    assert!(moves(&moving(20, 10, 2, 100), [20, 10]));
    assert!(moves(&moving(20, 10, 3, 100), [20, 10]));
    assert!(!moves(&moving(20, 10, 1, 100), [20, 10]));
    assert!(!moves(&gif(20, 10), [20, 10]) && !moves(&png(20, 10), [20, 10]) && !moves(b"", [1, 1]));
    // One too large to play is a still picture.
    assert!(!moves(&moving(20, 10, 2, 100), [8_000, 8_000]));
}

#[test]
fn a_damaged_gif_is_walked_without_harm() {
    let whole = moving(20, 10, 3, 100);
    for end in 0..whole.len() {
        let _ = moves(whole.get(..end).unwrap(), [20, 10]);
    }
    for at in 0..whole.len() {
        let mut bytes = whole.clone();
        bytes[at] ^= 0xff;
        let _ = moves(&bytes, [20, 10]);
    }
}

#[test]
fn the_circle_takes_the_click_and_a_playing_gif_all_of_it() {
    let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(200.0, 100.0));
    let (centre, radius) = circle(rect).unwrap();
    assert_eq!(centre, rect.center());
    assert!(takes(rect, false, centre) && !takes(rect, false, centre + vec2(radius + 2.0, 0.0)));
    assert!(takes(rect, true, rect.min + vec2(2.0, 2.0)) && !takes(rect, true, rect.min - vec2(2.0, 2.0)));
    assert!(circle(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 16.0))).is_none(), "none on a small picture");
    let small = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 16.0));
    assert!(!takes(small, false, small.center()) && takes(small, true, small.center()), "made small while it plays, it can be stopped");
}

/// Draws `data` until `done` says so of its texture, or fails after a while.
fn draw_until(ctx: &egui::Context, data: &Arc<Vec<u8>>, mut done: impl FnMut(egui::TextureId) -> bool) {
    let store = Pictures::of(ctx);
    for step in 0..500 {
        let mut last = None;
        let time = Some(f64::from(step) * 0.02);
        let mut out = ctx.run_ui(egui::RawInput { time, ..Default::default() }, |ui| {
            if let Picture::Ready(t) = store.lock().unwrap().texture(ui.ctx(), data, vec2(40.0, 20.0)) {
                last = Some(t.id());
            }
        });
        // (Nothing paints here.)
        out.textures_delta.clear();
        if last.is_some_and(&mut done) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("it never came to that");
}

#[test]
fn it_plays_when_asked_stops_when_asked_and_goes_no_further_unseen() {
    let ctx = egui::Context::default();
    let data = Arc::new(moving(40, 20, 3, 50));
    let store = Pictures::of(&ctx);
    let mut still = None;
    draw_until(&ctx, &data, |id| still.replace(id).is_some());
    let still = still.unwrap();
    assert_eq!(store.lock().unwrap().plays(&data), Some(false), "never by itself");
    store.lock().unwrap().play_or_stop(&ctx, &data);
    assert_eq!(store.lock().unwrap().plays(&data), Some(true));
    draw_until(&ctx, &data, |id| id != still);
    store.lock().unwrap().play_or_stop(&ctx, &data);
    assert_eq!(store.lock().unwrap().plays(&data), Some(false));
    draw_until(&ctx, &data, |id| id == still);
    // Out of view, it doesn't go on.
    store.lock().unwrap().play_or_stop(&ctx, &data);
    draw_until(&ctx, &data, |id| id != still);
    store.lock().unwrap().release_after(crate::reading::gif::UNSEEN_SECONDS + 10.0);
    assert_eq!(store.lock().unwrap().plays(&data), Some(false));
}

#[test]
fn one_gone_out_of_view_asks_for_the_frame_that_stops_it() {
    let ctx = egui::Context::default();
    let store = Pictures::of(&ctx);
    // (Each frame is shown for long, so that the GIF itself asks for nothing soon.)
    let data = Arc::new(moving(40, 20, 2, 30_000));
    let mut still = None;
    draw_until(&ctx, &data, |id| still.replace(id).is_some());
    store.lock().unwrap().play_or_stop(&ctx, &data);
    draw_until(&ctx, &data, |id| Some(id) != still);
    let at = |time: f64| {
        let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| {
            store.lock().unwrap().release_unseen(ui.ctx());
        });
        out.textures_delta.clear();
        out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.as_secs_f64()
    };
    let gone = ctx.input(|i| i.time) + 0.1;
    // (What was asked for before is waited out.)
    at(gone);
    at(gone + 0.01);
    let wait = at(gone + 0.02);
    assert_eq!(store.lock().unwrap().plays(&data), Some(true));
    assert!(wait <= crate::reading::gif::UNSEEN_SECONDS + 0.05, "{wait}");
    at(gone + 0.02 + crate::reading::gif::UNSEEN_SECONDS);
    assert_eq!(store.lock().unwrap().plays(&data), Some(false));
}

/// A GIF of two frames whose second is damaged: its blocks can be walked, and it can't be decoded.
fn damaged_second() -> Vec<u8> {
    let mut data = moving(40, 20, 2, 50);
    // (The place of the last frame, put outside the picture's canvas.)
    let at = data.windows(9).rposition(|w| w[0] == 0x2c && w[5..9] == [40, 0, 20, 0]).unwrap();
    data[at + 5..at + 9].copy_from_slice(&[0xff; 4]);
    data
}

#[test]
fn a_gif_with_one_frame_that_can_be_shown_stops_and_is_a_still_picture() {
    let ctx = egui::Context::default();
    let store = Pictures::of(&ctx);
    let data = Arc::new(damaged_second());
    assert!(moves(&data, [40, 20]), "its blocks say that it moves");
    draw_until(&ctx, &data, |_| true);
    store.lock().unwrap().play_or_stop(&ctx, &data);
    assert_eq!(store.lock().unwrap().plays(&data), Some(true));
    draw_until(&ctx, &data, |_| store.lock().unwrap().plays(&data).is_none());
}

#[test]
fn gifs_that_play_stay_within_what_the_pictures_may_take() {
    use crate::reading::images::CACHE_BYTES;
    let ctx = egui::Context::default();
    let store = Pictures::of(&ctx);
    let all: Vec<Arc<Vec<u8>>> = (0..2u32).map(|n| Arc::new(moving(880, 8_000 + n, 2, 50))).collect();
    let mut held = Vec::new();
    for data in &all {
        // (Tall ones: two stills fit with one that plays, and not with both.)
        let size = vec2(880.0, 8_000.0);
        for step in 0..5 {
            let mut out =
                ctx.run_ui(egui::RawInput { time: Some(f64::from(step) * 0.02), max_texture_side: Some(8_192), ..Default::default() }, |ui| {
                    for data in &all {
                        let _ = store.lock().unwrap().texture(ui.ctx(), data, size);
                    }
                });
            out.textures_delta.clear();
        }
        store.lock().unwrap().play_or_stop(&ctx, data);
        held.push(store.lock().unwrap().bytes());
    }
    assert!(held.iter().all(|b| *b <= CACHE_BYTES), "{held:?}");
    assert!(held.iter().any(|b| *b > CACHE_BYTES / 4 * 3), "large enough to tell: {held:?}");
    assert_eq!(all.iter().map(|d| store.lock().unwrap().plays(d)).collect::<Vec<_>>(), [Some(false), Some(true)], "the first made room");
}

#[test]
fn a_click_on_one_of_two_same_gifs_is_not_lost() {
    let ctx = egui::Context::default();
    let store = Pictures::of(&ctx);
    let first = Arc::new(moving(40, 20, 2, 50));
    let second = Arc::new(first.as_ref().clone());
    draw_until(&ctx, &first, |_| true);
    draw_until(&ctx, &second, |_| true);
    // The first was clicked, the second drawn after it.
    store.lock().unwrap().play_or_stop(&ctx, &first);
    assert_eq!(store.lock().unwrap().plays(&second), Some(true));
    store.lock().unwrap().play_or_stop(&ctx, &first);
    assert_eq!(store.lock().unwrap().plays(&second), Some(false));
}

#[test]
fn no_more_than_a_few_play_at_once() {
    let ctx = egui::Context::default();
    let store = Pictures::of(&ctx);
    let all: Vec<Arc<Vec<u8>>> = (0..=crate::reading::gif::MAX_PLAYING).map(|n| Arc::new(moving(40, 20 + n as u32, 2, 50))).collect();
    for data in &all {
        draw_until(&ctx, data, |_| true);
        store.lock().unwrap().play_or_stop(&ctx, data);
    }
    let playing: Vec<bool> = all.iter().map(|d| store.lock().unwrap().plays(d) == Some(true)).collect();
    assert_eq!(playing.iter().filter(|p| **p).count(), crate::reading::gif::MAX_PLAYING, "{playing:?}");
    assert_eq!(playing.last(), Some(&true), "the one just asked for plays");
    // One not drawn yet can't begin, and stops none of the others.
    let late = Arc::new(moving(40, 60, 2, 50));
    store.lock().unwrap().size(&late, 1);
    assert_eq!(store.lock().unwrap().plays(&late), Some(false));
    store.lock().unwrap().play_or_stop(&ctx, &late);
    let after: Vec<bool> = all.iter().map(|d| store.lock().unwrap().plays(d) == Some(true)).collect();
    assert_eq!((store.lock().unwrap().plays(&late), after), (Some(false), playing));
}

/// Where the first picture of message `id` is, and its bytes.
fn picture(h: &Window, id: u64) -> (Rect, Arc<Vec<u8>>) {
    crate::reading::view::kept(&h.ctx, id, |laid, origin| {
        laid.items.iter().find_map(|i| match &i.kind {
            ItemKind::Picture(p) => Some((i.rect.translate(origin.to_vec2()), p.data.clone())),
            _ => None,
        })
    })
    .flatten()
    .unwrap()
}

fn click(h: &mut Window, at: Pos2) {
    h.event(egui::Event::PointerMoved(at));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
    h.step();
    // (So that the next click is not the second of a double one.)
    h.event(egui::Event::PointerMoved(at + vec2(40.0, 0.0)));
    h.run_steps(60);
}

/// The circles' word as painted.
fn says_gif(h: &Window) -> bool {
    h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "GIF"))
}

#[test]
fn a_gif_received_plays_on_its_circle_and_its_link_is_followed_beside_it() {
    let source = b64(&moving(200, 160, 3, 100));
    let html = format!("<p>Season's greetings</p><img src=\"data:image/gif;base64,{source}\" width=200 height=160>");
    let linked = format!("<p>A shop</p><a href=\"https://shop.example/\"><img src=\"data:image/gif;base64,{source}\" width=200 height=160></a>");
    let still = format!("<p>A picture</p><img src=\"data:image/gif;base64,{}\" width=200 height=160>", b64(&gif(200, 160)));
    let from = ("Rowan Ash", "rowan@example.org");
    let (app, ids) = app_with(vec![
        message(0, from, "Greetings", Some(html), "Greetings".into()),
        message(1, from, "Shop", Some(linked), "A shop".into()),
        message(2, from, "Still", Some(still), "A picture".into()),
    ]);
    let mut h = window(app, (1100.0, 900.0));
    let plays = |h: &Window, data: &Arc<Vec<u8>>| Pictures::of(&h.ctx).lock().unwrap().plays(data);

    select(&mut h, ids[0]);
    let (rect, data) = picture(&h, ids[0]);
    assert!(says_gif(&h));
    assert_eq!(plays(&h, &data), Some(false));
    click(&mut h, rect.min + vec2(5.0, 5.0));
    assert_eq!(plays(&h, &data), Some(false), "beside the circle");
    click(&mut h, rect.center());
    assert_eq!(plays(&h, &data), Some(true));
    assert!(!says_gif(&h), "the circle is gone while it plays");
    click(&mut h, rect.min + vec2(5.0, 5.0));
    assert_eq!(plays(&h, &data), Some(false), "a click anywhere on it stops it");
    assert!(says_gif(&h));

    select(&mut h, ids[1]);
    let (rect, data) = picture(&h, ids[1]);
    click(&mut h, rect.center());
    assert_eq!(plays(&h, &data), Some(true), "the circle is not the link");

    select(&mut h, ids[2]);
    assert!(!says_gif(&h), "one frame: a picture like any other");
}
