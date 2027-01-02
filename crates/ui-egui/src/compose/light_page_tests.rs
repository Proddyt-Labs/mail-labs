// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Write on a light background (`ui.lightCompose`, #2172): in the dark theme, the message being
//! written is drawn on a light page in the light theme's colours, while the window stays dark,
//! and what is sent doesn't change.

use serde_json::json;

use super::super::tests::{Window, type_in, writing};
use super::{Which, store};
use crate::reading::{Place, on_light_page};
use crate::theme::Tokens;

/// The colour the first piece of the body's text was laid out in.
fn ink(h: &mut Window) -> egui::Color32 {
    h.run_steps(3);
    let kept = store(&h.ctx, Which::Message.id(h.state()));
    let layout = kept.lock().unwrap();
    let para = layout.paras.first().expect("a paragraph laid out");
    para.galley.job.sections.first().expect("some text").format.color
}

/// The light pages painted in the last frame: rectangles in the light theme's surface colour,
/// wider and taller than a line.
fn light_pages(h: &Window) -> usize {
    fn walk(shape: &egui::Shape, n: &mut usize) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, n)),
            egui::Shape::Rect(r) if r.fill == Tokens::light().surface && r.rect.width() > 300.0 && r.rect.height() > 200.0 => *n += 1,
            _ => {}
        }
    }
    let mut n = 0;
    h.output().shapes.iter().for_each(|s| walk(&s.shape, &mut n));
    n
}

fn html(h: &Window) -> String {
    mailcraft_mime_model::rich::to_html(h.state().session.compose.as_ref().unwrap().body.text())
}

#[test]
fn the_message_being_written_is_on_a_light_page_in_the_dark_theme() {
    let mut h = writing();
    h.state_mut().execute("ui.theme", json!({"value": "dark"})).unwrap();
    type_in(&mut h, "Thursday at ten works");
    assert_eq!(ink(&mut h), Tokens::dark().text);
    assert_eq!(light_pages(&h), 0);
    let sent = html(&h);

    assert_eq!(h.state_mut().execute("ui.lightCompose", json!({"value": true})).unwrap()["value"], true);
    assert_eq!(ink(&mut h), Tokens::light().text);
    assert_eq!(light_pages(&h), 1, "the body is painted on a light page");
    assert!(h.ctx.global_style().visuals.dark_mode, "the window stays dark");
    assert!(on_light_page(h.state(), Place::Quote) && on_light_page(h.state(), Place::Preview), "the original and a signature go with it");
    assert!(!on_light_page(h.state(), Place::Pane), "the messages being read have their own switch");
    assert_eq!(html(&h), sent, "what is sent doesn't change");

    // Without a value it turns over.
    assert_eq!(h.state_mut().execute("ui.lightCompose", json!({})).unwrap()["value"], false);
    assert_eq!(ink(&mut h), Tokens::dark().text);
    assert_eq!(light_pages(&h), 0);
}

#[test]
fn the_switch_is_kept_with_the_window_settings() {
    let mut ui = crate::UiState::default();
    assert!(!ui.light_compose, "off until the owner turns it on");
    ui.light_compose = true;
    let saved = serde_json::to_value(&ui).unwrap();
    assert_eq!(saved["lightCompose"], true);
    let read: crate::UiState = serde_json::from_value(saved).unwrap();
    assert!(read.light_compose);
    // A settings file from before the switch reads as off.
    let mut old = serde_json::to_value(crate::UiState::default()).unwrap();
    old.as_object_mut().unwrap().remove("lightCompose");
    assert!(!serde_json::from_value::<crate::UiState>(old).unwrap().light_compose);
}

/// With High Contrast on, the light page is High Contrast's light one: the message is written in
/// its stronger ink, not the ordinary light theme's.
#[test]
fn the_light_page_keeps_high_contrast() {
    let mut h = writing();
    h.state_mut().execute("ui.theme", json!({"value": "dark"})).unwrap();
    h.state_mut().execute("ui.highContrast", json!({"on": true})).unwrap();
    h.state_mut().execute("ui.lightCompose", json!({"value": true})).unwrap();
    type_in(&mut h, "Thursday at ten works");
    let strong = Tokens::light().high_contrast().text;
    assert_ne!(strong, Tokens::light().text);
    assert_eq!(ink(&mut h), strong);
}

/// A value that isn't true or false is refused, and the switch stays where it was: it isn't
/// turned over as if no value were given.
#[test]
fn a_value_that_is_not_true_or_false_is_refused() {
    let mut h = writing();
    assert!(h.state_mut().execute("ui.lightCompose", json!({"value": "false"})).is_err());
    assert!(!h.state().ui.light_compose);
    h.state_mut().execute("ui.lightCompose", json!({"value": true})).unwrap();
    assert!(h.state_mut().execute("ui.lightCompose", json!({"value": 0})).is_err());
    assert!(h.state().ui.light_compose);
}

/// Turning High Contrast on while a message is written on the light page draws the text already
/// there in High Contrast's ink at once, without an edit to lay it out again.
#[test]
fn high_contrast_turned_on_later_reaches_the_text_already_written() {
    let mut h = writing();
    h.state_mut().execute("ui.theme", json!({"value": "dark"})).unwrap();
    h.state_mut().execute("ui.lightCompose", json!({"value": true})).unwrap();
    type_in(&mut h, "Thursday at ten works");
    assert_eq!(ink(&mut h), Tokens::light().text);
    h.state_mut().execute("ui.highContrast", json!({"on": true})).unwrap();
    assert_eq!(ink(&mut h), Tokens::light().high_contrast().text);
}
