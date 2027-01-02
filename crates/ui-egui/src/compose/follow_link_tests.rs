// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A link in a message being written is followed with the command key and a click; a plain click
//! only puts the caret there, so that the link's text can be edited.

use egui::{Event, Key, Modifiers, Pos2};
use serde_json::json;

use super::editor::{self, Which};
use super::tests::{Window, key_with, type_in, writing};

const LINK: &str = "https://lumen.example/plan";

/// A message whose whole text is a link, and the middle of that text on the screen.
fn a_link() -> (Window, Pos2) {
    let mut h = writing();
    type_in(&mut h, "the plan");
    key_with(&mut h, Modifiers::COMMAND, Key::A);
    h.state_mut().run("compose.link", json!({"url": LINK})).unwrap();
    h.run_steps(2);
    let body = h.state().hit.rect("composeBody", 0).unwrap();
    let at = body.min + editor::caret_rect(&h.ctx, h.state(), Which::Message, 4).center().to_vec2();
    assert_eq!(editor::link_under(&h.ctx, h.state(), Which::Message, at - body.min).as_deref(), Some(LINK));
    (h, at)
}

/// A click at `at` with `held` down; what the window asked to open while it lasted.
fn click(h: &mut Window, at: Pos2, held: Modifiers) -> Vec<String> {
    let mut opened = Vec::new();
    h.event(Event::ModifiersChanged(held));
    h.event(Event::PointerMoved(at));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: held });
        h.step();
        opened.extend(h.output().platform_output.commands.iter().filter_map(|c| match c {
            egui::OutputCommand::OpenUrl(open) => Some(open.url.clone()),
            _ => None,
        }));
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(1);
    opened
}

#[test]
fn a_plain_click_on_a_link_opens_nothing() {
    let (mut h, at) = a_link();
    assert!(click(&mut h, at, Modifiers::NONE).is_empty());
}

#[test]
fn the_command_key_and_a_click_follow_the_link_once() {
    let (mut h, at) = a_link();
    assert_eq!(click(&mut h, at, Modifiers::COMMAND), vec![LINK.to_string()]);
    // The pointer still over it, nothing held and nothing pressed: no second time.
    h.run_steps(2);
    assert!(click(&mut h, at, Modifiers::NONE).is_empty());
}

#[test]
fn with_shift_held_too_the_click_selects_and_opens_nothing() {
    let (mut h, at) = a_link();
    assert!(click(&mut h, at, Modifiers::COMMAND | Modifiers::SHIFT).is_empty());
}

#[test]
fn the_pointer_is_a_hand_over_a_link_only_with_the_command_key_held() {
    let (mut h, at) = a_link();
    h.event(Event::PointerMoved(at));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text);
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    h.run_steps(2);
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::PointingHand);
}
