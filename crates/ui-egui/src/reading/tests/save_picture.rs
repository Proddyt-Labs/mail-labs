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
    let (app, ids) = app_with(vec![message(0, ("Rowan Ash", "rowan@example.org"), "Figures", Some(html), "The chart.".into())]);
    let id = ids[0];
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
    // Choosing it runs the command; without a file dialog here it answers with the picture's bytes.
    choose(&mut harness, SAVE, shown);
    harness.run_steps(3);
    assert_eq!(named(&harness), 0, "the menu shuts when something is chosen");
}
