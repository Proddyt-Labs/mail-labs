// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Dock's unread count (#2859) is on unless the owner turns it off, kept with the window's
//! settings, and a command like the other Options switches. While it is on, the system is asked
//! once for the leave the Dock needs to draw it.

use crate::{MailApp, Services, UiState};
use serde_json::json;

#[test]
fn the_switch_is_on_for_old_settings_round_trips_and_a_damaged_one_reads_as_on() {
    let old: UiState = serde_json::from_value(json!({"theme": "dark"})).unwrap();
    assert!(old.dock_badge, "settings saved before the switch existed show the count");
    let saved = serde_json::to_value(UiState { dock_badge: false, ..old }).unwrap();
    assert_eq!(saved["dockBadge"], false);
    assert!(!serde_json::from_value::<UiState>(saved).unwrap().dock_badge);
    for junk in [json!("junk"), json!(0), json!(null), json!([]), json!({})] {
        let damaged: UiState = serde_json::from_value(json!({"dockBadge": junk, "theme": "dark"})).unwrap();
        assert!(damaged.dock_badge, "{junk}");
        assert_eq!(damaged.theme, crate::theme::Appearance::Dark, "a damaged switch doesn't lose the other settings");
    }
}

#[test]
fn the_command_sets_and_toggles_but_refuses_invalid_values() {
    let mut app = MailApp::new(mailcraft_engine::Session::new(mailcraft_model::Mailbox::default()), Services::default());
    assert!(app.ui.dock_badge);
    assert_eq!(app.execute("ui.dockBadge", json!({"value": false})).unwrap()["value"], false);
    for junk in [json!(null), json!(1), json!("true"), json!([]), json!({})] {
        assert!(app.execute("ui.dockBadge", json!({"value": junk})).is_err());
        assert!(!app.ui.dock_badge);
    }
    assert_eq!(app.execute("ui.dockBadge", json!({})).unwrap()["value"], true);
    assert!(app.ui.dock_badge);
}

#[cfg(target_os = "macos")]
#[test]
fn the_checkbox_is_in_general_on_by_default_in_light_and_dark() {
    use egui_kittest::kittest::Queryable as _;
    for theme in ["light", "dark"] {
        let mut app = MailApp::new(mailcraft_engine::Session::new(mailcraft_model::Mailbox::default()), Services::default());
        app.session.driver.set_auto_sync(false);
        app.autosave = false;
        app.execute("ui.theme", json!({"value": theme})).unwrap();
        app.execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(egui::vec2(1280.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, app: &mut MailApp| {
                    app.logic(ui.ctx());
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        assert!(harness.state().ui.dock_badge);
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("dock-badge-options-{theme}.png"))).unwrap();
        }
        harness.get_by_label("Show the unread count on the Dock icon").click();
        harness.run_steps(4);
        assert!(!harness.state().ui.dock_badge);
        harness.get_by_label("Show the unread count on the Dock icon").click();
        harness.run_steps(4);
        assert!(harness.state().ui.dock_badge);
    }
}

/// A stand-in for the system's notifications that counts how often it was asked for leave.
#[derive(Clone, Default)]
struct Asks(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl crate::alerts::AlertHost for Asks {
    fn show(&self, _: &crate::alerts::DesktopAlert) -> Result<(), String> {
        Ok(())
    }
    fn ask(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Asks {
    fn times(&self) -> usize {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn with(asks: &Asks) -> MailApp {
    let mut app = MailApp::new(
        mailcraft_engine::Session::new(mailcraft_model::Mailbox::default()),
        Services { alert: Some(Box::new(asks.clone())), ..Default::default() },
    );
    app.autosave = false;
    app
}

/// The Dock draws the count only for an app the notification centre knows and lets badge it, and
/// the centre learns of MailCraft only when it is asked: so the system is asked at the first
/// frame while the count is on, once, not at the first desktop alert (which never comes while the
/// window stays in front). Off, nothing is asked until it is turned on; no command asks.
#[test]
fn the_count_asks_the_system_for_leave_once_while_it_is_on() {
    let ctx = egui::Context::default();
    let asks = Asks::default();
    let mut app = with(&asks);
    assert!(app.ui.dock_badge);
    for _ in 0..5 {
        crate::alerts::tick(&mut app, &ctx);
    }
    assert_eq!(asks.times(), 1, "asked at the first frame, and only then");
    app.execute("ui.dockBadge", json!({"value": false})).unwrap();
    app.execute("ui.dockBadge", json!({"value": true})).unwrap();
    crate::alerts::tick(&mut app, &ctx);
    assert_eq!(asks.times(), 1, "once a run: the system remembers the answer");

    let asks = Asks::default();
    let mut app = with(&asks);
    app.execute("ui.dockBadge", json!({"value": false})).unwrap();
    crate::alerts::tick(&mut app, &ctx);
    crate::alerts::tick(&mut app, &ctx);
    assert_eq!(asks.times(), 0, "off: not asked");
    app.execute("ui.dockBadge", json!({"value": true})).unwrap();
    assert_eq!(asks.times(), 0, "the command itself asks nothing");
    crate::alerts::tick(&mut app, &ctx);
    crate::alerts::tick(&mut app, &ctx);
    assert_eq!(asks.times(), 1, "turned on: asked at the next frame, once");
}
