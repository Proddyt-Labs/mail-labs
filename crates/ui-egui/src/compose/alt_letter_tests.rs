// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Option+S on a Polish Mac keyboard types "ś": while writing it is a letter, not Send (#2697);
//! on Windows and Linux Alt+S sends whatever letter the layout puts next to it.

use egui::os::OperatingSystem;
use egui::{Event, Key, Modifiers};

use super::tests::{Window, writing};

fn alt_s(h: &mut Window, os: OperatingSystem, text: Option<&str>) {
    h.ctx.set_os(os);
    let events = &mut h.input_mut().events;
    events.push(Event::Key { key: Key::S, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT });
    if let Some(text) = text {
        events.push(Event::Text(text.into()));
    }
    h.step();
    h.event(Event::Key { key: Key::S, physical_key: None, pressed: false, repeat: false, modifiers: Modifiers::ALT });
    h.run_steps(3);
}

fn body_text(h: &Window) -> String {
    h.state().session.compose.as_ref().map(|c| c.body.plain()).unwrap_or_default()
}

fn sent(h: &Window, before: usize) -> bool {
    h.state().session.composing_count() < before || h.state().session.compose.is_none()
}

#[test]
fn option_s_that_types_a_letter_on_a_mac_does_not_send() {
    let mut h = writing();
    let one = h.state().session.composing_count();
    alt_s(&mut h, OperatingSystem::Mac, Some("ś"));
    assert!(!sent(&h, one), "the message was sent");
    assert_eq!(body_text(&h), "ś");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn alt_s_sends_on_windows_and_linux_whatever_text_comes_with_it() {
    for os in [OperatingSystem::Windows, OperatingSystem::Nix] {
        for text in [None, Some("s"), Some("S"), Some("ы")] {
            let mut h = writing();
            let one = h.state().session.composing_count();
            alt_s(&mut h, os, text);
            assert!(sent(&h, one), "Alt+S with {text:?} on {os:?} did not send");
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn option_s_in_the_browser_on_a_mac_with_no_field_having_the_keyboard_still_sends() {
    let mut h = writing();
    if let Some(id) = h.ctx.memory(|m| m.focused()) {
        h.ctx.memory_mut(|m| m.surrender_focus(id));
    }
    h.run_steps(2);
    assert!(!h.ctx.egui_wants_keyboard_input(), "a field still has the keyboard");
    let one = h.state().session.composing_count();
    alt_s(&mut h, OperatingSystem::Mac, Some("ß"));
    assert!(sent(&h, one), "Option+S did not send");
}

#[cfg(target_os = "macos")]
#[test]
fn option_s_does_not_send_on_a_mac_whatever_it_types() {
    for text in [None, Some("ś")] {
        let mut h = writing();
        let one = h.state().session.composing_count();
        alt_s(&mut h, OperatingSystem::Mac, text);
        assert!(!sent(&h, one), "Option+S with {text:?} sent");
    }
}
