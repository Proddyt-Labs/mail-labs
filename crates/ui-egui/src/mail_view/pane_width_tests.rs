// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The widths of the folder pane and of the message list, side by side with the reading pane: kept
//! as the owner set them while the window is made smaller, and back at those widths when the window
//! is made large again.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::{Services, UiState};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

/// The main window `width` wide, the owner's widths 300 (folders) and 500 (list), the reading pane
/// on the right.
fn window(width: f32) -> Window {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.overlay_scroll_bars = false;
    app.apply_prefs(UiState { folder_pane_width: 300.0, list_width: 500.0, ..Default::default() });
    app.execute("view.readingPane", json!({"value": "right"})).unwrap();
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(width, 900.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    let _ = harness.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    harness.run_steps(3);
    harness
}

fn list(harness: &Window) -> Rect {
    harness.state().hit.rect("messageList", 0).unwrap_or_else(|| panic!("no message list"))
}

fn resize(harness: &mut Window, width: f32) {
    harness.set_size(vec2(width, 900.0));
    harness.run_steps(4);
}

#[test]
fn the_owners_widths_come_back_when_the_window_is_large_again() {
    let mut harness = window(1600.0);
    // The list starts where the folder pane (and the strip of modules left of it) ends.
    let start = list(&harness);
    assert!((start.width() - 500.0).abs() < 4.0, "{start:?}");

    resize(&mut harness, 700.0);
    let small = list(&harness);
    assert!(small.width() < 450.0 && small.max.x <= 700.0, "{small:?}");
    // What the owner chose is kept; the window only limits what is drawn.
    assert_eq!((harness.state().ui.folder_pane_width, harness.state().ui.list_width), (300.0, 500.0));

    resize(&mut harness, 1600.0);
    let big = list(&harness);
    assert!((big.min.x - start.min.x).abs() < 4.0 && (big.width() - 500.0).abs() < 4.0, "{start:?} {big:?}");
    assert_eq!((harness.state().ui.folder_pane_width, harness.state().ui.list_width), (300.0, 500.0));
}
