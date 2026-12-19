// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Option+S that types a letter on a Mac is not Send or Save in a window of its own either
//! (#2697): the window of a message being written, and the window of an appointment.

use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers};
use mailcraft_engine::Session;
use serde_json::{Value, json};

use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Harness = egui_kittest::Harness<'static, MailApp>;

fn window() -> Harness {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1400.0, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(3);
    harness
}

fn run(h: &mut Harness, command: &str, params: Value) -> Value {
    let answer = h.state_mut().execute(command, params).unwrap_or_else(|e| panic!("{command}: {e}"));
    h.run_steps(3);
    answer
}

fn type_text(h: &mut Harness, text: &str) {
    h.event(Event::Text(text.into()));
    h.run_steps(3);
}

fn alt_s(h: &mut Harness, os: OperatingSystem, text: &str) {
    h.ctx.set_os(os);
    let events = &mut h.input_mut().events;
    events.push(Event::Key { key: Key::S, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT });
    events.push(Event::Text(text.into()));
    h.step();
    h.event(Event::Key { key: Key::S, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::ALT });
    h.run_steps(3);
}

fn written(h: &mut Harness) -> (u64, usize) {
    let was = std::mem::replace(&mut h.state_mut().ui.replies_in_window, true);
    let compose = h.state_mut().run("mail.new", json!({})).unwrap_or_default()["compose"].as_u64().unwrap_or_default();
    h.run_steps(3);
    h.state_mut().ui.replies_in_window = was;
    assert!(h.state().windows.of_compose(compose).is_some(), "message {compose} has no window");
    run(h, "compose.set", json!({"compose": compose, "to": "maya@lumen.example"}));
    let window = h.state().windows.of_compose(compose).unwrap_or_default();
    let pos = h.state().hit.rect("window", window).map(|r| r.min + egui::vec2(12.0, 12.0)).unwrap_or_default();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
    h.state_mut().want_body_focus();
    h.run_steps(3);
    assert!(h.ctx.egui_wants_keyboard_input(), "the body has no keyboard");
    type_text(h, "Hi ");
    (compose, h.state().session.composing_count())
}

fn unfocus(h: &mut Harness) {
    for _ in 0..4 {
        if let Some(id) = h.ctx.memory(|m| m.focused()) {
            h.ctx.memory_mut(|m| m.surrender_focus(id));
        }
        h.run_steps(1);
    }
    h.ctx.memory_mut(|m| m.stop_text_input());
    assert!(!h.ctx.egui_wants_keyboard_input(), "a field still has the keyboard");
}

fn gone(h: &Harness, compose: u64) -> bool {
    h.state().session.composing_by_id(compose).is_none()
}

#[test]
fn option_s_that_types_a_letter_in_a_message_window_on_a_mac_does_not_send() {
    let mut h = window();
    let (compose, _) = written(&mut h);
    alt_s(&mut h, OperatingSystem::Mac, "ś");
    assert!(!gone(&h, compose), "the message was sent");
    assert!(h.state().session.composing_by_id(compose).is_some_and(|c| c.body.plain().contains("Hi ś")), "the letter was not typed");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn alt_s_in_a_message_window_sends_on_windows_with_any_letter() {
    for text in ["s", "ы"] {
        let mut h = window();
        let (compose, _) = written(&mut h);
        alt_s(&mut h, OperatingSystem::Windows, text);
        assert!(gone(&h, compose), "Alt+S with {text:?} did not send");
    }
}

#[test]
fn option_s_that_types_a_letter_in_an_appointment_window_on_a_mac_does_not_save() {
    let mut h = window();
    run(&mut h, "ui.openWindow", json!({"new": "appointment"}));
    type_text(&mut h, "Quick");
    alt_s(&mut h, OperatingSystem::Mac, "ß");
    assert!(h.state().windows.len() == 1 && !h.state().session.mailbox.events.values().any(|e| e.title.starts_with("Quick")), "it saved");
}

#[test]
fn alt_s_in_an_appointment_window_saves_on_windows_with_any_letter() {
    for (n, text) in ["s", "ы"].into_iter().enumerate() {
        let mut h = window();
        run(&mut h, "ui.openWindow", json!({"new": "appointment"}));
        type_text(&mut h, &format!("Quick {n}"));
        alt_s(&mut h, OperatingSystem::Windows, text);
        assert!(
            h.state().session.mailbox.events.values().any(|e| e.title.starts_with(&format!("Quick {n}"))) && h.state().windows.is_empty(),
            "{text:?}"
        );
    }
}

#[test]
fn option_s_with_no_field_focused_in_an_appointment_window_saves_it_and_sends_nothing_else() {
    let mut h = window();
    let pane = h.state_mut().run("mail.new", json!({"to": "maya@lumen.example"})).unwrap_or_default()["compose"].as_u64().unwrap_or_default();
    h.run_steps(3);
    run(&mut h, "ui.openWindow", json!({"new": "appointment"}));
    type_text(&mut h, "Quick");
    unfocus(&mut h);
    alt_s(&mut h, OperatingSystem::Mac, "ß");
    assert!(h.state().session.mailbox.events.values().any(|e| e.title.starts_with("Quick")) && h.state().windows.is_empty(), "it did not save");
    assert!(!gone(&h, pane), "the message in the reading pane was sent");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn option_s_with_no_field_focused_in_a_message_window_still_sends_where_alt_s_is_send() {
    let mut h = window();
    let (compose, _) = written(&mut h);
    unfocus(&mut h);
    alt_s(&mut h, OperatingSystem::Mac, "ß");
    assert!(gone(&h, compose), "the message was not sent");
}
