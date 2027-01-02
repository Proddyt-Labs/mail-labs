// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1420: a right click on a picture that is shown offers Save Picture As…, and on anything else
//! (a picture on the web the owner did not ask for, text) does not.
//!
//! The people, addresses and pictures are invented.

use super::written_pictures::b64;
use super::{app_with, choose, menu_click, message, png, select, window};
use egui_kittest::kittest::Queryable as _;

use crate::reading::layout::ItemKind;

const SAVE: &str = "Save Picture As…";

#[test]
fn a_picture_that_is_shown_offers_save_picture_as_and_one_that_is_not_does_not() {
    let html = format!(
        "<p>The chart:</p><img src=\"data:image/png;base64,{}\" width=80 height=60 alt=\"Chart\"><p>The web:</p>\
         <img src=\"https://img.example/remote.png\" width=80 height=60 alt=\"Remote\">",
        b64(&png(80, 60))
    );
    let (mut app, ids) = app_with(vec![message(0, ("Rowan Ash", "rowan@example.org"), "Figures", Some(html), "The chart.".into())]);
    let id = ids[0];
    // Handed over as a download (as in the browser), so what the command gave can be looked at.
    let saved: std::rc::Rc<std::cell::RefCell<Vec<(String, Vec<u8>)>>> = std::rc::Rc::default();
    let kept = saved.clone();
    app.services.download = Some(Box::new(move |name: &str, bytes: &[u8]| {
        kept.borrow_mut().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    let mut harness = window(app, (1100.0, 900.0));
    select(&mut harness, id);
    let named = |harness: &super::Window| harness.query_all_by_label(SAVE).count();
    let centre = |harness: &super::Window, shown: bool| {
        crate::reading::view::kept(&harness.ctx, id, |laid, origin| {
            laid.items
                .iter()
                .find(|i| matches!(i.kind, ItemKind::Picture(_)) == shown && matches!(i.kind, ItemKind::Picture(_) | ItemKind::Placeholder(_)))
                .map(|i| origin + i.rect.center().to_vec2())
        })
        .flatten()
        .unwrap()
    };
    assert_eq!(named(&harness), 0);
    // The blocked picture is a stand-in: no menu entry, and nothing was fetched for it.
    let blocked = centre(&harness, false);
    menu_click(&mut harness, blocked);
    assert_eq!(named(&harness), 0);
    harness.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    harness.run_steps(3);
    // The picture written into the message has it.
    let shown = centre(&harness, true);
    menu_click(&mut harness, shown);
    assert_eq!(named(&harness), 1);
    // Choosing it runs the command, which saves the picture's bytes under a picture's name.
    choose(&mut harness, SAVE, shown);
    harness.run_steps(3);
    assert_eq!(named(&harness), 0, "the menu shuts when something is chosen");
    assert_eq!(*saved.borrow(), vec![("picture.png".to_string(), png(80, 60))], "{:?}", harness.state().last_error);
}

/// #565: a drawing is shown as a picture, but is not one of the kinds Save Picture As writes (a
/// PNG, JPEG, GIF or WebP), so its menu has no entry for it, while a PNG beside it still has one.
#[test]
fn a_drawing_that_is_shown_offers_no_save_picture_as() {
    let svg = b"<svg xmlns='http://www.w3.org/2000/svg' width='80' height='60'><rect width='80' height='60' fill='#2e8b57'/></svg>";
    let html = format!(
        "<p>The drawing:</p><img src=\"data:image/svg+xml;base64,{}\" width=80 height=60 alt=\"Drawing\"><p>The chart:</p>\
         <img src=\"data:image/png;base64,{}\" width=80 height=60 alt=\"Chart\">",
        b64(svg),
        b64(&png(80, 60))
    );
    let (app, ids) = app_with(vec![message(0, ("Rowan Ash", "rowan@example.org"), "Figures", Some(html), "The figures.".into())]);
    let id = ids[0];
    let mut harness = window(app, (1100.0, 900.0));
    select(&mut harness, id);
    // The drawing is read on a thread of its own: frames go on until both pictures are shown.
    let pictures = |harness: &super::Window| {
        crate::reading::view::kept(&harness.ctx, id, |laid, origin| {
            laid.items
                .iter()
                .filter_map(|i| match &i.kind {
                    ItemKind::Picture(p) => Some((mailcraft_html::looks_like_svg(&p.data), origin + i.rect.center().to_vec2())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
    };
    for _ in 0..600 {
        if pictures(&harness).len() == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        harness.run_steps(1);
    }
    let shown = pictures(&harness);
    assert_eq!(shown.iter().map(|(svg, _)| *svg).collect::<Vec<_>>(), [true, false], "the drawing and the PNG are both shown");
    let named = |harness: &super::Window| harness.query_all_by_label(SAVE).count();
    menu_click(&mut harness, shown[0].1);
    assert_eq!(named(&harness), 0, "no Save Picture As on a drawing");
    harness.event(egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
    harness.run_steps(3);
    menu_click(&mut harness, shown[1].1);
    assert_eq!(named(&harness), 1, "the PNG beside it has one");
}
