// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The keyboard scrolls the reading pane once the pointer went down in it (#1739): the arrows,
//! Page Up and Down, Space and Home and End move the message, not the selection in the list.
//! Space and Shift+Space page it from the list too, without a click in it (#2022).

use egui::{Key, Modifiers, Pos2};
use mailcraft_engine::Session;
use serde_json::json;

use super::tests::{select, window};
use crate::{MailApp, Services};

type Window = egui_kittest::Harness<'static, MailApp>;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// The window on the sample mailbox, its first message made long and shown in the reading pane.
fn long_message() -> (Window, u64) {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let id = app.session.rows().first().map(|r| r.id).unwrap();
    let m = std::sync::Arc::make_mut(app.session.mailbox.messages.get_mut(&id).unwrap());
    m.body.html = None;
    m.body.text = (1..=300).map(|n| format!("Line {n} of a long message.\n")).collect();
    let mut harness = window(app, (1280.0, 900.0));
    let _ = harness.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    select(&mut harness, id);
    (harness, id)
}

/// Where the top of the message's body is on the screen.
fn top(harness: &Window, id: u64) -> f32 {
    super::view::kept(&harness.ctx, id, |_, origin| origin.y).unwrap()
}

fn click(harness: &mut Window, at: Pos2) {
    harness.event(egui::Event::PointerMoved(at));
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    harness.step();
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    harness.run_steps(2);
}

fn press(harness: &mut Window, key: Key) {
    harness.key_press(key);
    harness.run_steps(3);
}

fn selected(harness: &Window) -> Vec<u64> {
    harness.state().session.sel.messages.to_vec()
}

#[test]
fn after_a_click_in_the_message_the_keys_scroll_it() {
    let (mut harness, id) = long_message();
    let start = top(&harness, id);
    let at = super::view::kept(&harness.ctx, id, |_, origin| origin + egui::vec2(60.0, 40.0)).unwrap();
    click(&mut harness, at);
    let picked = selected(&harness);
    press(&mut harness, Key::ArrowDown);
    let line = start - top(&harness, id);
    assert!(line > 10.0, "Down scrolls a line: {line}");
    press(&mut harness, Key::PageDown);
    let page = start - top(&harness, id) - line;
    assert!(page > 300.0, "Page Down scrolls about what is seen: {page}");
    press(&mut harness, Key::Space);
    assert!(start - top(&harness, id) > line + page + 300.0, "Space pages down too");
    press(&mut harness, Key::End);
    let end = start - top(&harness, id);
    assert!(end > line + 2.0 * page + 1000.0, "End goes to the end: {end}");
    press(&mut harness, Key::PageUp);
    assert!(start - top(&harness, id) < end - 300.0, "Page Up goes back");
    press(&mut harness, Key::Home);
    assert!((top(&harness, id) - start).abs() < 0.5, "Home is the top");
    assert_eq!(selected(&harness), picked, "the list's selection never moved");
}

#[test]
fn without_a_click_in_the_message_the_keys_are_the_lists() {
    let (mut harness, id) = long_message();
    press(&mut harness, Key::ArrowDown);
    assert_ne!(selected(&harness), vec![id], "Down moves to the next message");
}

#[test]
fn without_a_click_in_the_message_space_pages_the_reading_pane() {
    let (mut harness, id) = long_message();
    let start = top(&harness, id);
    press(&mut harness, Key::Space);
    let page = start - top(&harness, id);
    assert!(page > 300.0, "Space pages down: {page}");
    assert_eq!(selected(&harness), vec![id], "the list's selection stays");
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    harness.run_steps(3);
    assert!((top(&harness, id) - start).abs() < 0.5, "Shift+Space pages back up");
    press(&mut harness, Key::ArrowDown);
    assert_ne!(selected(&harness), vec![id], "Down still moves in the list");
}

#[test]
fn space_in_a_text_field_is_typed_not_a_scroll() {
    let (mut harness, id) = long_message();
    let start = top(&harness, id);
    harness.state_mut().search_text.clear();
    let _ = harness.state_mut().run("ui.focusSearch", json!({}));
    harness.run_steps(2);
    harness.event(egui::Event::Text(" ".into()));
    press(&mut harness, Key::Space);
    assert!((top(&harness, id) - start).abs() < 0.5, "the message didn't move");
}

/// After a click on a message's row in the list, Space still pages the reading pane.
#[test]
fn after_a_click_in_the_list_space_pages_the_reading_pane() {
    let (mut harness, id) = long_message();
    let start = top(&harness, id);
    let row = harness.state().hit.rect("message", id).unwrap().center();
    click(&mut harness, row);
    press(&mut harness, Key::Space);
    assert!(start - top(&harness, id) > 300.0, "Space pages down");
}

/// Space on a widget that has the keyboard (a group's heading, a button) is that widget's: it
/// presses it and doesn't page the reading pane too (#2432: `typing` is any widget with the
/// keyboard, not only a text field).
#[test]
fn space_on_a_focused_button_is_the_buttons_not_a_scroll() {
    use egui_kittest::kittest::{By, Queryable as _};
    let (mut harness, id) = long_message();
    let start = top(&harness, id);
    let (group, key) = harness.state_mut().session.rows().iter().find_map(|r| r.group.clone().zip(r.group_key.clone())).expect("the list has groups");
    harness.query_all(By::new().role(egui::accesskit::Role::Button).label(&group)).next().expect("the group's heading").focus();
    harness.run_steps(2);
    assert!(harness.ctx.memory(|m| m.focused()).is_some(), "the heading has the keyboard");
    press(&mut harness, Key::Space);
    let s = &harness.state().session;
    assert!(s.prefs.is_collapsed(s.view.folder, &key), "Space pressed the heading");
    assert!((top(&harness, id) - start).abs() < 0.5, "the message didn't move");
}
