// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2868: the whole date in the message list leaves the sender's name its room, and its choice in
//! File › Options has a name for a screen reader.

use egui_kittest::kittest::{NodeT, Queryable};
use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

fn window(edit: impl FnOnce(&mut MailApp)) -> Window {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    // A scroll bar with a place of its own: the list's rows are as narrow as they get.
    app.overlay_scroll_bars = false;
    app.execute("file.options", json!({"listDates": "dateTime", "clock": "12"})).unwrap();
    edit(&mut app);
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1000.0, 800.0))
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

/// How wide the sender's name and the time are in each drawn row.
fn widths(harness: &mut Window) -> Vec<(Id, f32, f32)> {
    let rows = harness.state_mut().session.rows();
    let hit = &harness.state().hit;
    rows.iter().filter_map(|row| Some((row.id, hit.rect("messageSender", row.id)?.width(), hit.rect("messageTime", row.id)?.width()))).collect()
}

#[test]
fn a_narrow_single_line_keeps_the_sender_and_shortens_the_date() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut marked = Vec::new();
    let mut harness = window(|app| {
        app.ui.list_width = 240.0;
        let ids: Vec<Id> = app.session.rows().iter().map(|row| row.id).collect();
        // Every other row with three marks.
        for id in ids.into_iter().step_by(2) {
            let m = app.session.mailbox.message_mut(id).unwrap();
            m.from.name = "Bartholomew Featherstonehaugh".into();
            (m.importance, m.answered) = (Importance::High, true);
            m.attachments.push(mailcraft_model::Attachment::new("a.pdf", "application/pdf", vec![1]));
            marked.push(id);
        }
        app.execute("view.oneLine", json!({"value": true})).unwrap();
    });
    let narrow = widths(&mut harness);
    let crowded: Vec<_> = narrow.iter().filter(|(id, ..)| marked.contains(id)).collect();
    assert!(crowded.len() > 2, "{narrow:?}");
    // The name has its least room, or what Automatic leaves it where the marks take more.
    harness.state_mut().execute("file.options", json!({"listDates": "auto"})).unwrap();
    harness.run_steps(3);
    let automatic = widths(&mut harness);
    // A day of the past week with its time (`Mon 4:00 PM`) is wider than the whole date, which stays.
    harness.state_mut().execute("file.options", json!({"listDates": "date"})).unwrap();
    harness.run_steps(3);
    let dates = widths(&mut harness);
    let time = |rows: &[(Id, f32, f32)], id| rows.iter().find(|(other, ..)| *other == id).unwrap().2;
    assert!(crowded.iter().any(|(id, ..)| time(&dates, *id) < time(&automatic, *id) - 5.0), "{dates:?} {automatic:?}");
    harness.state_mut().execute("file.options", json!({"listDates": "dateTime"})).unwrap();
    for (id, sender, _) in &crowded {
        let (_, usual, _) = automatic.iter().find(|(other, ..)| other == id).unwrap();
        assert!(*sender > 0.0 && *sender >= usual.min(ONE_LINE_SENDER_MIN - 12.0), "row {id}: {sender}, with Automatic {usual}");
    }

    // With room for both, the same rows say the whole date.
    harness.state_mut().ui.list_width = 500.0;
    harness.run_steps(3);
    let wide = widths(&mut harness);
    for (id, _, short) in crowded {
        let (_, sender, whole) = wide.iter().find(|(other, ..)| other == id).unwrap();
        assert!(*whole > short + 20.0 && *sender >= ONE_LINE_SENDER_MIN - 12.0, "row {id}: {short} narrow, {whole} wide");
    }
}

#[test]
fn the_choice_of_dates_has_a_name_for_a_screen_reader() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = window(|_| {});
    harness.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    harness.run_steps(3);
    let combos: Vec<_> = harness.root().query_all_by_role(egui::accesskit::Role::ComboBox).collect();
    let said: Vec<_> = combos.iter().map(|c| (c.accesskit_node().label(), c.accesskit_node().value())).collect();
    let whole = "Whole date and time (10/14/2026 4:00 PM)";
    assert!(said.contains(&(Some("Dates in the message list".into()), Some(whole.into()))), "{said:?}");
}

/// The drawn time of each row: where the date and the time under it are together.
fn time_rects(harness: &mut Window) -> Vec<Rect> {
    let rows = harness.state_mut().session.rows();
    rows.iter().filter_map(|row| harness.state().hit.rect("messageTime", row.id)).collect()
}

fn set_dates(harness: &mut Window, dates: &str) {
    harness.state_mut().execute("file.options", json!({"listDates": dates})).unwrap();
    harness.run_steps(3);
}

/// Whole date and time in a row of two lines puts the time on the line below the date (#2868):
/// the box of the two is as wide as the date, which is wider than its time, and as high as two
/// lines. Where there is no line below (no preview, a single line), the two stay on one line.
#[test]
fn the_time_is_below_the_date_where_a_row_has_a_line_for_it() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    for compact in [false, true] {
        let mut harness = window(|app| {
            app.execute("view.compactRows", json!({"value": compact})).unwrap();
        });
        set_dates(&mut harness, "date");
        let date = time_rects(&mut harness);
        set_dates(&mut harness, "dateTime");
        let both = time_rects(&mut harness);
        assert!(!date.is_empty() && date.len() == both.len(), "compact {compact}");
        for (date, both) in date.iter().zip(&both) {
            assert!(both.height() > date.height() + 8.0, "compact {compact}: {date:?} {both:?}");
            assert!((both.width() - date.width()).abs() < 1.0, "compact {compact}: {date:?} {both:?}");
            assert!((both.right() - date.right()).abs() < 1.0, "right-aligned under the date");
        }
    }
    // No preview line, Compact off: the time is on the date's line.
    let mut harness = window(|app| {
        app.execute("view.previewLines", json!({"value": 0})).unwrap();
    });
    set_dates(&mut harness, "date");
    let date = time_rects(&mut harness);
    set_dates(&mut harness, "dateTime");
    let both = time_rects(&mut harness);
    for (date, both) in date.iter().zip(&both) {
        assert!((both.height() - date.height()).abs() < 1.0 && both.width() > date.width() + 20.0, "{date:?} {both:?}");
    }
    // A single line.
    let mut harness = window(|app| {
        app.execute("view.oneLine", json!({"value": true})).unwrap();
    });
    set_dates(&mut harness, "date");
    let date = time_rects(&mut harness);
    set_dates(&mut harness, "dateTime");
    let both = time_rects(&mut harness);
    for (date, both) in date.iter().zip(&both) {
        assert!((both.height() - date.height()).abs() < 1.0 && both.width() > date.width() + 20.0, "{date:?} {both:?}");
    }
}

/// With the time on a line of its own the sender, which shares the date's line in compact rows,
/// has the room Whole date gives it, not the whole date and time's.
#[test]
fn a_compact_rows_sender_has_as_much_room_with_the_time_below() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = window(|app| {
        app.ui.list_width = 240.0;
        app.execute("view.compactRows", json!({"value": true})).unwrap();
    });
    set_dates(&mut harness, "date");
    let date = widths(&mut harness);
    set_dates(&mut harness, "dateTime");
    let both = widths(&mut harness);
    for ((id, a, _), (_, b, _)) in date.iter().zip(&both) {
        assert!((a - b).abs() < 1.0, "row {id}: {a} with the date, {b} with the date and time");
    }
}

/// The results on the server put the time under the date as the list's rows do.
#[test]
fn a_server_results_time_is_below_its_date() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    for compact in [false, true] {
        let mut harness = super::overlay_scroll_tests::with_server_results(false);
        harness.state_mut().execute("view.compactRows", json!({"value": compact})).unwrap();
        set_dates(&mut harness, "date");
        let date = harness.state().hit.rect("serverResultTime", 0).unwrap();
        set_dates(&mut harness, "dateTime");
        let both = harness.state().hit.rect("serverResultTime", 0).unwrap();
        assert!(both.height() > date.height() + 8.0 && (both.right() - date.right()).abs() < 1.0, "compact {compact}: {date:?} {both:?}");
    }
}
