// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options › Keep downloaded pictures on this computer (#1346): on by default, remembered,
//! and, once off, the host is told to read and write no picture cache.

use std::sync::atomic::Ordering;

use mailcraft_engine::Session;
use mailcraft_model::Mailbox;

use super::*;

fn app() -> MailApp {
    let mut app =
        MailApp::new(Session::at(Mailbox::with_local_account("Avery Quinn", "avery@lumen-works.example"), 1_791_993_600, 0), Services::default());
    app.autosave = false;
    app
}

#[test]
fn keeping_is_on_by_default_and_settings_without_it_keep() {
    assert!(UiState::default().keep_pictures);
    let old: UiState = serde_json::from_str(r#"{"senderImages": true}"#).unwrap();
    assert!(old.keep_pictures);
    assert!(!app().services.pictures_memory_only.load(Ordering::Relaxed));
}

#[test]
fn turning_it_off_tells_the_host_at_once_and_is_remembered() {
    let mut app = app();
    let flag = app.services.pictures_memory_only.clone();
    assert_eq!(app.execute("ui.keepPictures", json!({"value": false})).unwrap()["value"], false);
    assert!(flag.load(Ordering::Relaxed));
    let saved = serde_json::to_string(&app.ui).unwrap();
    assert!(saved.contains(r#""keepPictures":false"#));
    assert!(!serde_json::from_str::<UiState>(&saved).unwrap().keep_pictures);
    // No value toggles it back.
    assert_eq!(app.execute("ui.keepPictures", json!({})).unwrap()["value"], true);
    assert!(!flag.load(Ordering::Relaxed));
    // Junk is no switch: it toggles, as for the neighbouring options.
    assert_eq!(app.execute("ui.keepPictures", json!({"value": "no"})).unwrap()["value"], false);
}
