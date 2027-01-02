// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2907: the paragraph being typed in is checked for spelling when the typing pauses, not at
//! every key, which held each key back in a long paragraph.

use std::sync::{Arc, Mutex};

use egui::Event;
use serde_json::json;

use super::*;

/// Keeps every text it is asked to check; "sopratutto" is misspelt.
struct Counting(Arc<Mutex<Vec<String>>>);

impl HostChecker for Counting {
    fn locales(&self) -> Vec<String> {
        vec!["it-IT".to_string()]
    }

    fn check(&self, locale: &str, text: &str) -> Option<Vec<Range<usize>>> {
        if locale != "it-IT" {
            return None;
        }
        if let Ok(mut asked) = self.0.lock() {
            asked.push(text.to_string());
        }
        Some(text.match_indices("sopratutto").map(|(at, word)| at..at + word.len()).collect())
    }

    fn suggest(&self, _locale: &str, _word: &str) -> Vec<String> {
        Vec::new()
    }
}

#[test]
fn the_paragraph_being_typed_in_is_checked_when_the_typing_pauses() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut app = MailApp::new(
        mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(0, 0), 0, 0),
        crate::Services { spelling: Some(Box::new(Counting(Arc::clone(&asked)))), ..Default::default() },
    );
    app.autosave = false;
    let body = "Prima riga\nsopratutto";
    app.execute("mail.new", json!({})).unwrap();
    app.execute("compose.set", json!({"body": body})).unwrap();
    app.execute("compose.select", json!({"from": body.chars().count()})).unwrap();
    app.want_body_focus();
    // A frame every 50 ms: keys typed one a frame come well inside the pause.
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    let ctx = harness.ctx.clone();
    let language = editor::id(harness.state()).with("spelling-language");
    ctx.data_mut(|d| d.insert_temp(language, "it-IT".to_string()));
    harness.run_steps(3);
    assert!(editor::has_focus(&ctx));
    let checked = |text: &str| asked.lock().unwrap().iter().filter(|t| t.as_str() == text).count();
    assert_eq!(checked("sopratutto"), 1, "the paragraph is checked once it is shown");
    assert_eq!(checked("Prima riga"), 1);

    let mut typed = String::from("sopratutto");
    for c in " e poi".chars() {
        harness.event(Event::Text(c.to_string()));
        harness.step();
        typed.push(c);
        assert_eq!(checked(&typed), 0, "not checked while the typing goes on: {typed:?}");
    }
    assert_eq!(harness.state().session.compose.as_ref().unwrap().body.plain(), "Prima riga\nsopratutto e poi");
    assert_eq!(checked("Prima riga"), 1, "the paragraph not typed in isn't checked again");

    // A second later, past the pause: checked once, and its misspelling marked again.
    harness.run_steps(20);
    assert_eq!(checked("sopratutto e poi"), 1);
    let partial: usize = asked.lock().unwrap().iter().filter(|t| t.starts_with("sopratutto ")).count();
    assert_eq!(partial, 1, "only the text as it stood at the pause was checked: {:?}", asked.lock().unwrap());
}

#[test]
fn holding_backspace_in_a_long_paragraph_checks_it_once_at_the_pause() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let mut app = MailApp::new(
        mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(0, 0), 0, 0),
        crate::Services { spelling: Some(Box::new(Counting(Arc::clone(&asked)))), ..Default::default() },
    );
    app.autosave = false;
    let body = "Prima riga\nsopratutto e poi ancora";
    app.execute("mail.new", json!({})).unwrap();
    app.execute("compose.set", json!({"body": body})).unwrap();
    app.execute("compose.select", json!({"from": body.chars().count()})).unwrap();
    app.want_body_focus();
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_step_dt(0.05)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                app.logic(ui.ctx());
                app.ui(ui);
            },
            app,
        );
    let ctx = harness.ctx.clone();
    let language = editor::id(harness.state()).with("spelling-language");
    ctx.data_mut(|d| d.insert_temp(language, "it-IT".to_string()));
    harness.run_steps(3);
    assert!(editor::has_focus(&ctx));
    let checked = |text: &str| asked.lock().unwrap().iter().filter(|t| t.as_str() == text).count();
    assert_eq!(checked("sopratutto e poi ancora"), 1, "the paragraph is checked once it is shown");

    // Backspace held: a key a frame, each well inside the pause.
    let mut left = String::from("sopratutto e poi ancora");
    for _ in 0..7 {
        harness.key_press(egui::Key::Backspace);
        harness.step();
        left.pop();
        assert_eq!(checked(&left), 0, "not checked while the deleting goes on: {left:?}");
    }
    assert_eq!(harness.state().session.compose.as_ref().unwrap().body.plain(), format!("Prima riga\n{left}"));

    // Past the pause: checked once, as it stands.
    harness.run_steps(20);
    assert_eq!(checked(&left), 1);
    let partial: usize = asked.lock().unwrap().iter().filter(|t| t.starts_with("sopratutto ")).count();
    assert_eq!(partial, 2, "the paragraph as shown, then as it stood at the pause: {:?}", asked.lock().unwrap());
}
