// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the window shows when MailCraft starts (#1400): Mail by default, or the module that was
//! open when it was closed; the command, `ui.json`, and the choice in File › Options.

use mailcraft_engine::{Module, Session};
use serde_json::{Value, json};

use crate::start_view::StartView;
use crate::{MailApp, Services, UiState};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a
}

/// Closes `a` in `module` and starts a new window with what it saved.
fn restart_from(a: &mut MailApp, module: &str) -> MailApp {
    a.execute(module, json!({})).unwrap();
    let saved: Value = serde_json::to_value(a.prefs()).unwrap();
    let mut next = app();
    next.apply_prefs(serde_json::from_value(saved).unwrap());
    next
}

#[test]
fn mail_is_the_default_and_the_command_refuses_anything_else() {
    let mut a = app();
    assert_eq!(a.ui.start_view, StartView::Mail);
    assert_eq!(a.execute("ui.startView", json!({"value": "last"})).unwrap()["value"], "last");
    assert_eq!(a.ui.start_view, StartView::Last);
    for junk in [json!({}), json!(null), json!([]), json!("last"), json!({"value": 1}), json!({"value": "calendar"}), json!({"value": null})] {
        assert!(a.execute("ui.startView", junk).is_err());
    }
    assert_eq!(a.ui.start_view, StartView::Last);
    assert_eq!(a.execute("ui.startView", json!({"value": " Mail "})).unwrap()["value"], "mail");
}

#[test]
fn the_choice_is_saved_and_a_missing_or_unreadable_one_is_mail() {
    let ui = UiState { start_view: StartView::Last, ..UiState::default() };
    let saved: Value = serde_json::to_value(&ui).unwrap();
    assert_eq!(saved["startView"], "last");
    let back: UiState = serde_json::from_value(saved).unwrap();
    assert_eq!(back.start_view, StartView::Last);
    let old: UiState = serde_json::from_value(json!({"theme": "dark"})).unwrap();
    assert_eq!(old.start_view, StartView::Mail);
    for junk in [json!("calendar"), json!(5), json!(null), json!([1]), json!({"a": 1})] {
        let bad: UiState = serde_json::from_value(json!({"theme": "dark", "startView": junk})).unwrap();
        assert_eq!(bad.start_view, StartView::Mail);
    }
}

#[test]
fn by_default_a_run_starts_on_mail_whatever_was_open() {
    for module in ["view.calendar", "view.people", "view.tasks"] {
        let next = restart_from(&mut app(), module);
        assert_eq!(next.session.view.module, Module::Mail, "{module}");
    }
}

#[test]
fn with_last_a_run_starts_where_it_was_closed() {
    for (module, expected) in
        [("view.calendar", Module::Calendar), ("view.people", Module::People), ("view.tasks", Module::Tasks), ("view.mail", Module::Mail)]
    {
        let mut a = app();
        a.execute("ui.startView", json!({"value": "last"})).unwrap();
        let next = restart_from(&mut a, module);
        assert_eq!(next.session.view.module, expected, "{module}");
        assert_eq!(next.ui.start_view, StartView::Last, "the choice itself carries over");
    }
}

#[test]
fn the_choice_is_in_file_options() {
    use crate::people_view::testing;
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("optionStartView", 0).is_some_and(|r| r.is_positive()), "the row is drawn in File › Options");
}
