// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The quick actions (flag, delete) of the row under the pointer sit inside the selected row's
//! card: the shade a hovered action wears never reaches past the card's edge (#2955).

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

fn window(overlay: bool) -> Window {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.overlay_scroll_bars = overlay;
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

/// The first row drawn, with where it is.
fn first_row(harness: &mut Window) -> (Row, Rect) {
    let rows = harness.state_mut().session.rows();
    rows.iter().find_map(|row| harness.state().hit.rect("message", row.id).map(|rect| (row.clone(), rect))).unwrap_or_else(|| panic!("no rows drawn"))
}

/// Selected and under the pointer, a row's flag and Delete under it end inside its card's edge
/// (the card is drawn 4 points in from the list's right edge), and neither covers the other, with
/// or without a floating scroll bar.
#[test]
fn a_selected_rows_quick_actions_stay_inside_its_card() {
    for overlay in [false, true] {
        let mut harness = window(overlay);
        let (row, rect) = first_row(&mut harness);
        harness.state_mut().execute("mail.select", json!({"id": row.id})).unwrap();
        harness.event(egui::Event::PointerMoved(rect.center()));
        harness.run_steps(3);
        let t = Tokens::get(&harness.ctx);
        assert!(!t.row_bar, "the default look draws the selection as a card");
        assert!(harness.state().session.sel.messages.contains(&row.id), "overlay {overlay}: row {} is selected", row.id);
        let card_right = rect.max.x - ROW_CARD_INSET;
        let flag = harness.state().hit.rect("messageFlag", row.id).unwrap_or_else(|| panic!("no flag on row {}", row.id));
        let delete = harness.state().hit.rect("messageDelete", row.id).unwrap_or_else(|| panic!("no delete on row {}", row.id));
        assert!(flag.max.x <= card_right - QUICK_CARD_GAP + 0.01, "overlay {overlay}: flag {flag:?} reaches the card's edge at {card_right}");
        assert!(delete.max.x <= card_right - QUICK_CARD_GAP + 0.01, "overlay {overlay}: delete {delete:?} reaches the card's edge at {card_right}");
        // They may meet along an edge (Delete is under the flag, in its column), never overlap.
        let both = flag.intersect(delete);
        assert!(both.width() <= 0.0 || both.height() <= 0.0, "overlay {overlay}: delete {delete:?} and flag {flag:?} overlap");
    }
}

/// With the selection drawn as a bar (Classic Light, #1203), the row runs to the list's edge and
/// has no card to keep inside: the flag keeps only the room a floating scroll bar needs.
#[test]
fn a_selection_drawn_as_a_bar_leaves_the_quick_actions_at_the_edge() {
    for overlay in [false, true] {
        let mut harness = window(overlay);
        harness.state_mut().execute("ui.theme", json!({"value": "classicLight"})).unwrap();
        harness.run_steps(3);
        let (row, rect) = first_row(&mut harness);
        harness.state_mut().execute("mail.select", json!({"id": row.id})).unwrap();
        harness.event(egui::Event::PointerMoved(rect.center()));
        harness.run_steps(3);
        let t = Tokens::get(&harness.ctx);
        assert!(t.row_bar, "Classic Light draws the selection as a bar");
        assert!(harness.state().session.sel.messages.contains(&row.id), "overlay {overlay}: row {} is selected", row.id);
        let inset = if overlay { crate::widgets::OVERLAY_SCROLL_INSET } else { 0.0 };
        let flag = harness.state().hit.rect("messageFlag", row.id).unwrap_or_else(|| panic!("no flag on row {}", row.id));
        let delete = harness.state().hit.rect("messageDelete", row.id).unwrap_or_else(|| panic!("no delete on row {}", row.id));
        assert!((flag.max.x - (rect.max.x - inset)).abs() < 0.01, "overlay {overlay}: flag {flag:?} not at {}", rect.max.x - inset);
        // Delete may sit beside the flag or under it: either way it stays inside that edge and
        // doesn't cover the flag (they may meet along one); under it, it ends at the same edge.
        assert!(delete.max.x <= rect.max.x - inset + 0.01, "overlay {overlay}: delete {delete:?} passes {}", rect.max.x - inset);
        if delete.min.y >= flag.max.y - 0.01 {
            assert!((delete.max.x - flag.max.x).abs() < 0.01, "overlay {overlay}: delete {delete:?} under flag {flag:?} ends at another edge");
        }
        let shared = delete.intersect(flag);
        assert!(shared.width() <= 0.0 || shared.height() <= 0.0, "overlay {overlay}: delete {delete:?} and flag {flag:?} overlap");
    }
}
