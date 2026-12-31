// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The message list where scroll bars float over what they scroll, as a Mac's do: no lane, no
//! arrows, rows to the list's right edge.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

pub(super) type Window = egui_kittest::Harness<'static, MailApp>;

/// The sample mailbox with 60 more messages in the Inbox, so that the list scrolls.
pub(super) fn app(overlay: bool) -> MailApp {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.overlay_scroll_bars = overlay;
    let inbox = app.session.view.folder;
    for i in 0..60u32 {
        let from = mailcraft_model::Address::new(format!("Sender {i}"), format!("s{i}@example.org"));
        let m = Message {
            folder: inbox,
            subject: format!("Message {i}"),
            from,
            date: NOW - 3600,
            received: NOW - 3600 - i64::from(i),
            ..Default::default()
        };
        app.session.mailbox.add_message(m).unwrap();
    }
    app.session.mailbox_changed();
    app
}

pub(super) fn window(app: MailApp) -> Window {
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1280.0, 800.0))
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

/// The rows that were drawn, top to bottom, each with where it is.
pub(super) fn drawn(harness: &mut Window) -> Vec<(Row, Rect)> {
    let rows = harness.state_mut().session.rows();
    rows.iter().filter_map(|row| harness.state().hit.rect("message", row.id).map(|rect| (row.clone(), rect))).collect()
}

#[test]
fn rows_reach_the_lists_right_edge_and_there_are_no_arrows() {
    let mut lane = window(app(false));
    let mut overlay = window(app(true));
    let (with_lane, floating) = (drawn(&mut lane), drawn(&mut overlay));
    let (Some((_, kept)), Some((_, full))) = (with_lane.first(), floating.first()) else { panic!("no rows drawn") };
    // The same list, as wide: its rows start where they did and end where the lane would start.
    assert_eq!(kept.min.x, full.min.x);
    assert!((full.max.x - kept.max.x - SCROLL_LANE).abs() < 0.01, "{kept:?} {full:?}");
    // The header's arrangement moves out with them.
    let sort = |h: &Window| h.state().hit.rect("listSort", 1).unwrap();
    assert!((sort(&overlay).max.x - sort(&lane).max.x - SCROLL_LANE).abs() < 0.01);
    // The list scrolls, with the lane's arrows in one window and none in the other.
    assert!(lane.state().hit.rect("listScroll", 0).is_some() && lane.state().hit.rect("listScroll", 1).is_some());
    assert!(overlay.state().hit.rect("listScroll", 0).is_none() && overlay.state().hit.rect("listScroll", 1).is_none());
}

/// Without a lane or arrows, the list still scrolls under the wheel.
#[test]
fn a_list_with_a_floating_bar_still_scrolls() {
    let mut harness = window(app(true));
    let rows = drawn(&mut harness);
    let Some((row, was)) = rows.get(3).cloned() else { panic!("too few rows") };
    harness.event(egui::Event::PointerMoved(was.center()));
    harness.step();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, -200.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    harness.run_steps(30);
    let now = harness.state().hit.rect("message", row.id);
    assert!(now.is_none_or(|now| now.min.y < was.min.y), "{now:?} {was:?}");
    assert!(harness.state().hit.rect("listScroll", 0).is_none());
}

/// Both actions stay clear of the thumb in overlay mode; in lane mode they keep only the room the
/// selected row's card needs (#2955).
#[test]
fn quick_actions_make_room_only_for_a_floating_scrollbar() {
    for overlay in [false, true] {
        let mut harness = window(app(overlay));
        let (row, rect) = drawn(&mut harness)[0].clone();
        harness.event(egui::Event::PointerMoved(rect.center()));
        harness.run_steps(2);
        let flag = harness.state().hit.rect("messageFlag", row.id).unwrap();
        let delete = harness.state().hit.rect("messageDelete", row.id).unwrap();
        let card_room = ROW_CARD_INSET + QUICK_CARD_GAP;
        let inset = if overlay { crate::widgets::OVERLAY_SCROLL_INSET.max(card_room) } else { card_room };
        assert!((flag.max.x - (rect.max.x - inset)).abs() < 0.01);
        // Delete is under the flag, and the time ends before them both.
        assert_eq!((delete.min.x, delete.max.x), (flag.min.x, flag.max.x));
        let time = harness.state().hit.rect("messageTime", row.id).unwrap();
        assert!(time.max.x <= delete.min.x, "{time:?} {delete:?}");
    }
}

/// A Microsoft account's Inbox searched everywhere: a message found here and two on the server,
/// flagged there, in a window with a floating scroll bar or a lane.
pub(super) fn with_server_results(overlay: bool) -> Window {
    use mailcraft_model::sync::{FolderListing, GraphFolder, GraphMailResult, GraphMessage, GraphSearchResult, ServerMessage};
    const OWNER: &str = "owner@example.org";
    let mut app = app(overlay);
    let s = &mut app.session;
    let owner = s.run("account.add", &json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = GraphFolder { id: "in".into(), name: "Inbox".into(), kind: mailcraft_model::FolderKind::Inbox, ..Default::default() };
    let listing = FolderListing { folders: vec![inbox], complete: true };
    let result = GraphMailResult { account: owner, email: OWNER.into(), listing: Some(listing), ..Default::default() };
    s.run("sync.applyGraph", &json!({"result": result})).unwrap();
    s.run("view.search", &json!({"query": "checklist", "scope": "everywhere"})).unwrap();
    let asked = s.run("sync.graphSearchRequest", &json!({})).unwrap()["requests"][0].clone();
    let messages: Vec<GraphMessage> = (0..2)
        .map(|i| GraphMessage {
            server: ServerMessage { id: format!("AAkA-{i}"), folder: "in".into(), flag: FlagStatus::Flagged, ..Default::default() },
            subject: format!("Older checklist {i}"),
            received: NOW - 86_400 * (i + 40),
            ..Default::default()
        })
        .collect();
    let found = GraphSearchResult { account: owner, email: OWNER.into(), ticket: asked["ticket"].as_u64().unwrap(), messages, ..Default::default() };
    s.run("sync.applyGraphSearch", &json!({"result": found})).unwrap();
    window(app)
}

/// A search's results on the server end their times where the list's rows do, with a floating
/// scroll bar or a lane.
#[test]
fn the_servers_results_line_their_times_up_with_the_lists() {
    for overlay in [false, true] {
        let mut harness = with_server_results(overlay);
        let rows = drawn(&mut harness);
        let Some((row, _)) = rows.first() else { panic!("no local result drawn, overlay {overlay}") };
        let hit = &harness.state().hit;
        let local = hit.rect("messageTime", row.id).unwrap();
        let server = hit.rect("serverResultTime", 0).unwrap_or_else(|| panic!("no server result drawn, overlay {overlay}"));
        assert!((local.max.x - server.max.x).abs() < 0.01, "overlay {overlay}: {local:?} {server:?}");
        let inset = if overlay { crate::widgets::OVERLAY_SCROLL_INSET } else { 0.0 };
        let result = hit.rect("serverResult", 0).unwrap();
        assert!((server.max.x - (result.max.x - TIME_RIGHT - inset)).abs() <= 1.0, "overlay {overlay}: {server:?} {result:?}");
    }
}

/// A flagged result on the server wears its flag in the list's flag column, where a message row's
/// flag is, with a floating scroll bar or a lane, the row's selection a card or a bar.
#[test]
fn the_servers_results_put_their_flags_in_the_lists_flag_column() {
    for theme in ["light", "classicLight"] {
        for overlay in [false, true] {
            let mut harness = with_server_results(overlay);
            harness.state_mut().execute("ui.theme", json!({"value": theme})).unwrap();
            harness.run_steps(3);
            let (row, rect) = drawn(&mut harness)[0].clone();
            harness.event(egui::Event::PointerMoved(rect.center()));
            harness.run_steps(2);
            let hit = &harness.state().hit;
            let local = hit.rect("messageFlag", row.id).unwrap();
            let server = hit.rect("serverResultFlag", 0).unwrap_or_else(|| panic!("no server flag drawn, {theme} overlay {overlay}"));
            assert!((local.center().x - server.center().x).abs() < 0.01, "{theme} overlay {overlay}: {local:?} {server:?}");
        }
    }
}

/// Off a Mac, the choice is the lane's unless a test asks for the other.
#[test]
fn only_a_mac_floats_its_scroll_bars_by_default() {
    let app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    assert_eq!(app.overlay_scroll_bars, cfg!(target_os = "macos"));
}
