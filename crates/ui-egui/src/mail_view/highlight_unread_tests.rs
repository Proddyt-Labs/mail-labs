// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! View › Highlight Unread Messages (#2817): an unread message wears a bar in the accent down its
//! row's left edge in place of the dot; read messages wear neither. It is off from the start, so
//! the list looks as before, with the dot, until the owner turns it on.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

fn window(app: MailApp) -> Window {
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1280.0, 1400.0))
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

fn app() -> MailApp {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.overlay_scroll_bars = false;
    app
}

/// The sample mailbox with View › Highlight Unread Messages turned on.
fn highlighted() -> MailApp {
    let mut app = app();
    app.execute("view.highlightUnread", json!({"value": true})).unwrap();
    app
}

/// The rows that were drawn, top to bottom, each with where it is.
fn drawn(harness: &mut Window) -> Vec<(Row, Rect)> {
    let rows = harness.state_mut().session.rows();
    rows.iter().filter_map(|row| harness.state().hit.rect("message", row.id).map(|rect| (row.clone(), rect))).collect()
}

#[test]
fn unread_rows_wear_a_bar_down_their_left_edge() {
    let mut harness = window(highlighted());
    let rows = drawn(&mut harness);
    assert!(rows.iter().any(|(row, _)| row.unread > 0) && rows.iter().any(|(row, _)| row.unread == 0), "read and unread rows");
    for (row, rect) in &rows {
        let hit = &harness.state().hit;
        assert!(hit.rect("messageUnreadDot", row.id).is_none(), "row {}: no dot with the bar", row.id);
        match hit.rect("messageUnreadBar", row.id) {
            Some(bar) => {
                assert!(row.unread > 0, "row {}: only unread rows wear the bar", row.id);
                assert!((bar.width() - UNREAD_BAR_W).abs() < 0.5, "row {}: {bar:?}", row.id);
                assert!(bar.min.x < rect.min.x + 8.0, "row {}: at the row's left edge: {bar:?} in {rect:?}", row.id);
                assert!(bar.height() > rect.height() - 6.0, "row {}: down the whole row: {bar:?} in {rect:?}", row.id);
            }
            None => assert_eq!(row.unread, 0, "row {}: an unread row wears the bar", row.id),
        }
    }
}

#[test]
fn by_default_unread_rows_wear_the_dot() {
    let mut harness = window(app());
    let rows = drawn(&mut harness);
    for (row, _) in &rows {
        let hit = &harness.state().hit;
        assert!(hit.rect("messageUnreadBar", row.id).is_none(), "row {}: no bar unless turned on", row.id);
        assert_eq!(hit.rect("messageUnreadDot", row.id).is_some(), row.unread > 0, "row {}: the dot as before", row.id);
    }
}

/// In Classic Light a selected row's edge is a bar too (#1203): a selected unread row shows both,
/// the selection's bar first and the unread bar just right of it, never one over the other.
#[test]
fn the_unread_bar_stays_clear_of_the_selection_bar() {
    let mut w = window(highlighted());
    w.state_mut().execute("ui.theme", json!({"value": "classicLight"})).unwrap();
    w.run_steps(3);
    let rows = drawn(&mut w);
    let id = rows.iter().find(|(row, _)| row.unread > 0).map(|(row, _)| row.id).expect("an unread row");
    w.state_mut().execute("mail.select", json!({"id": id})).unwrap();
    w.state_mut().execute("mail.markUnread", json!({"ids": [id]})).unwrap();
    w.run_steps(3);
    let selection = w.state().hit.rect("messageSelectionBar", id).expect("the selection's bar");
    let unread = w.state().hit.rect("messageUnreadBar", id).expect("the unread bar");
    assert!(selection.max.x < unread.min.x, "selection bar {selection:?} overlaps unread bar {unread:?}");
    let text = w.state().hit.rect("messageSender", id).unwrap();
    assert!(unread.max.x < text.min.x, "unread bar {unread:?} runs into the sender {text:?}");
}

/// The pictures for the pull request, in both themes, when `MAILCRAFT_SHOTS_DIR` names a folder:
/// the list as it is, and with View › Highlight Unread Messages on.
#[test]
fn shots() {
    let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else { return };
    let dir = std::path::Path::new(&dir);
    let mut w = window(app());
    for (name, on) in [("unread-dot", false), ("unread-bar", true)] {
        w.state_mut().execute("view.highlightUnread", json!({"value": on})).unwrap();
        for theme in ["light", "dark"] {
            w.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
            w.run_steps(4);
            w.render().unwrap().save(dir.join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
    // With it on, a read row under the pointer: the bar's faint outline in the ring's place.
    let rows = drawn(&mut w);
    if let Some((_, rect)) = rows.iter().find(|(row, _)| row.unread == 0) {
        let at = pos2(rect.min.x + 3.0, rect.center().y);
        for theme in ["light", "dark"] {
            w.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
            w.hover_at(at);
            w.run_steps(4);
            w.render().unwrap().save(dir.join(format!("read-hover-outline-{theme}.png"))).unwrap();
        }
    }
}

/// With the option on, a read row under the pointer shows the bar's faint outline where the bar
/// would be, in place of the dot's ring, inside the read switch.
#[test]
fn a_read_row_under_the_pointer_shows_the_bar_outline() {
    let mut w = window(highlighted());
    let rows = drawn(&mut w);
    let (row, rect) = rows.iter().find(|(row, _)| row.unread == 0).cloned().expect("a read row");
    w.hover_at(pos2(rect.min.x + 3.0, rect.center().y));
    w.run_steps(3);
    let outline = w.state().hit.rect("messageReadBarOutline", row.id).expect("the bar's outline");
    assert!((outline.width() - UNREAD_BAR_W).abs() < 0.5, "{outline:?}");
    let switch = w.state().hit.rect("messageRead", row.id).unwrap();
    assert!(switch.min.x <= outline.min.x && switch.max.x >= outline.max.x, "switch {switch:?} covers {outline:?}");
    assert!(w.state().hit.rect("messageUnreadBar", row.id).is_none());
}
