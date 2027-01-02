// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The input trail `ui.inspect` gives the owner's own script keeps no names of keys that type, and
//! an agent isn't given the trail. The window is the real one, the mailbox made up; no file, server
//! or real account.

use std::sync::mpsc::channel;

use mailcraft_engine::Session;
use mailcraft_model::Mailbox;
use serde_json::{Value, json};

use crate::control::trail_key_name;
use crate::{ControlRequest, MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn key(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE }
}

#[test]
fn neither_an_agent_nor_a_script_can_spell_out_what_is_typed() {
    let mb = Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let mut app = MailApp::new(Session::at(mb, NOW, 0), Services::default());
    app.autosave = false;
    let (tx, rx) = channel();
    let mut h =
        egui_kittest::Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1000.0, 700.0)).build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app.with_control(rx),
        );
    h.run_steps(3);
    // Typing "Pw 2" as a keyboard gives it, a key and a text event a character, then Enter.
    for (k, text) in [(egui::Key::P, "P"), (egui::Key::W, "w"), (egui::Key::Space, " "), (egui::Key::Num2, "2")] {
        h.input_mut().events.push(key(k, true));
        h.input_mut().events.push(egui::Event::Text(text.into()));
        h.input_mut().events.push(key(k, false));
        h.step();
    }
    h.input_mut().events.push(key(egui::Key::Enter, true));
    h.step();
    // An agent the owner allowed nothing, as `mailcraft-cli mcp --connect` marks its requests.
    let (mut req, reply) = ControlRequest::new("ui.inspect", json!({}));
    req.agent = Some(vec![]);
    tx.send(req).unwrap();
    h.run_steps(3);
    let answer: Value = reply.try_recv().unwrap();
    assert_eq!(answer["ok"], json!(true), "{answer}");
    assert!(answer["result"]["input"].is_object() && answer["result"]["input"].get("trail").is_none(), "{answer}");
    // The owner's own script has the trail, and can't spell it out either.
    let (req, reply) = ControlRequest::new("ui.inspect", json!({}));
    tx.send(req).unwrap();
    h.run_steps(3);
    let answer: Value = reply.try_recv().unwrap();
    let trail: Vec<&str> = answer["result"]["input"]["trail"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let keys: Vec<&str> = trail.iter().filter_map(|e| e.split_once(" key ").map(|(_, rest)| rest)).collect();
    assert_eq!(keys, ["down", "up", "down", "up", "down", "up", "down", "up", "Enter down"], "{trail:?}");
    // The text is kept as a count, as before.
    assert_eq!(trail.iter().filter(|e| e.ends_with(" text 1")).count(), 4, "{trail:?}");
}

#[test]
fn only_keys_that_type_nothing_are_named() {
    for &k in egui::Key::ALL {
        let name = k.name();
        let arrow = matches!(k, egui::Key::ArrowDown | egui::Key::ArrowLeft | egui::Key::ArrowRight | egui::Key::ArrowUp);
        // Letters and digits are named by their character, punctuation drawn as it.
        let one_char = name.chars().count() == 1 || (!arrow && k.symbol_or_name().chars().count() == 1);
        let types = one_char || matches!(k, egui::Key::Space | egui::Key::Quote);
        if types {
            assert_eq!(trail_key_name(k), None, "{name} types a character and is kept without its name");
        }
    }
    for k in [egui::Key::Enter, egui::Key::Escape, egui::Key::Tab, egui::Key::Backspace, egui::Key::ArrowLeft, egui::Key::F1, egui::Key::F35] {
        assert_eq!(trail_key_name(k), Some(k.name()));
    }
    for k in [egui::Key::A, egui::Key::Z, egui::Key::Num0, egui::Key::Space, egui::Key::Minus, egui::Key::Quote, egui::Key::Backtick, egui::Key::F] {
        assert_eq!(trail_key_name(k), None, "{}", k.name());
    }
}
