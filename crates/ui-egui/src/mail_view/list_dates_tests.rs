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

/// A format of the owner's own that no narrow row has room for.
const LONG: &str = "dddd, d. MMMM yyyy 'um' HH:mm";

fn custom(width: f32, edit: impl FnOnce(&mut MailApp)) -> Window {
    window(|app| {
        // The window takes its language from here at every frame.
        app.ui.language = "de".into();
        app.ui.list_width = width;
        app.execute("file.options", json!({"listDates": "custom", "listDateFormat": LONG})).unwrap();
        edit(app);
    })
}

fn german() -> crate::i18n::RestoreLanguage {
    let language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::German);
    crate::i18n::set_region(None);
    language
}

/// What the newest row's date says in full.
fn whole(harness: &mut Window) -> (Id, String) {
    let app = harness.state_mut();
    let id = app.session.rows()[0].id;
    let m = app.session.mailbox.message(id).unwrap();
    let said = crate::dates::list_date(&app.session, m.account, mailcraft_engine::list::when(m));
    // (The window draws in German too: a language set on the thread alone is gone at its first frame.)
    assert!(said.starts_with("Sonntag"), "{said}");
    (id, said)
}

/// #2868: a long date is cut in a narrow row, which keeps the sender's name and its height, and is
/// said whole under the pointer.
#[test]
fn a_long_format_is_cut_in_a_row_and_said_whole_on_hover() {
    let _language = german();
    for (compact, one, lines) in [(false, false, 1), (true, false, 1), (false, false, 0), (false, true, 1)] {
        let setup = |app: &mut MailApp| {
            app.execute("view.compactRows", json!({"value": compact})).unwrap();
            app.execute("view.oneLine", json!({"value": one})).unwrap();
            app.execute("view.previewLines", json!({"value": lines})).unwrap();
        };
        let case = format!("compact {compact}, one {one}, lines {lines}");
        let mut harness = custom(280.0, setup);
        let (id, said) = whole(&mut harness);
        let narrow = harness.state().hit.rect("messageTime", id).unwrap();
        let sender = harness.state().hit.rect("messageSender", id).unwrap();
        let subjects = widths(&mut harness);
        assert!(subjects.iter().all(|(_, sender, _)| *sender > 30.0), "{case}: {subjects:?}");
        if compact || one {
            assert!(sender.right() <= narrow.left(), "{case}: {sender:?} {narrow:?}");
        }
        // The same rows with the whole date of the program's own are as high.
        let tops = |harness: &mut Window| -> Vec<f32> { time_rects(harness).iter().map(|r| r.center().y).collect() };
        let before = tops(&mut harness);
        set_dates(&mut harness, "date");
        let after = tops(&mut harness);
        assert!(!before.is_empty() && before.len() == after.len(), "{case}");
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() < 1.0, "{case}: {a} {b}");
        }
        set_dates(&mut harness, "custom");

        // (In a single line Delete comes up over the end of the date.)
        let on_date = if one { pos2(narrow.left() + 4.0, narrow.center().y) } else { narrow.center() };
        harness.hover_at(on_date);
        harness.run_steps(90);
        assert!(harness.query_by_label(&said).is_some(), "{case}: no hover with {said}");
        // A click on the date selects the row, as anywhere else on it.
        harness.state_mut().session.sel.messages.clear();
        harness.drag_at(on_date);
        harness.drop_at(on_date);
        harness.run_steps(3);
        assert!(harness.state().session.sel.messages.contains(&id), "{case}");

        // (With no reading pane beside it the list has the window's width.)
        let mut wide = custom(900.0, |app| {
            setup(app);
            app.execute("view.readingPane", json!({"value": "off"})).unwrap();
        });
        let all = wide.state().hit.rect("messageTime", id).unwrap();
        assert!(all.width() > narrow.width() + 20.0, "{case}: {narrow:?} {all:?}");
        // A date shown whole says nothing more under the pointer.
        wide.hover_at(all.center());
        wide.run_steps(90);
        assert!(wide.query_by_label(&said).is_none(), "{case}");
    }
}

/// The Date column cuts it too, and says it whole on hover.
#[test]
fn a_long_format_is_cut_in_the_date_column_and_said_whole_on_hover() {
    let _language = german();
    let mut harness = custom(700.0, |app| {
        app.execute("view.columns", json!({"enabled": true})).unwrap();
        app.execute("view.readingPane", json!({"value": "off"})).unwrap();
    });
    // Wide enough that the columns fit.
    harness.set_size(vec2(1600.0, 800.0));
    harness.run_steps(3);
    let (id, said) = whole(&mut harness);
    let cell = harness.state().hit.rect("messageColumn", id * 16 + mailcraft_engine::columns::Column::Date as u64).unwrap();
    harness.hover_at(cell.center());
    harness.run_steps(90);
    assert!(harness.query_by_label(&said).is_some(), "no hover with {said}");
}

/// The field in File › Options: named, reached by Tab, what is wrong is said, and the last format
/// that can be used stays.
#[test]
fn the_field_says_what_is_wrong_and_keeps_the_last_good_format() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = window(|app| {
        app.execute("file.options", json!({"listDates": "custom"})).unwrap();
    });
    harness.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    harness.run_steps(3);
    harness.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Dates in the message list").focus();
    harness.run_steps(2);
    harness.key_press(egui::Key::Tab);
    harness.run_steps(2);
    let field = harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Date format");
    assert!(field.accesskit_node().is_focused(), "Tab from the choice reaches the field");
    type_over(&mut harness, "dddd d MMMM HH:mm");
    // The sample follows the typing; the format is taken when the field is left or Enter pressed.
    let sample = "Looks like: Saturday 5 September 15:07";
    assert!(harness.query_by_label(sample).is_some(), "no sample {sample}");
    assert_eq!(format_of(&harness), "d MMM yyyy");
    harness.key_press(egui::Key::Enter);
    harness.run_steps(3);
    assert_eq!(format_of(&harness), "dddd d MMMM HH:mm");
    for (bad, said) in [
        ("", "Type a format."),
        ("d MMM q", "“q” isn't one of the letters below. Put other text in quotes."),
        ("HH:mm", "The format needs the day (d) and the month (M)."),
        ("d MMM 'x", "A quote is opened and not closed."),
        ("d MMM \u{202e}", "The format can't have control or direction characters."),
        (&"d".repeat(41), "The format is longer than 40 characters."),
    ] {
        focus_field(&mut harness);
        type_over(&mut harness, bad);
        assert!(harness.query_by_label(said).is_some(), "{bad:?}: {said}");
        harness.key_press(egui::Key::Enter);
        harness.run_steps(3);
        assert!(harness.query_by_label(said).is_some(), "still said once left, {bad:?}: {said}");
        assert_eq!(format_of(&harness), "dddd d MMMM HH:mm", "{bad:?}");
    }
}

fn format_of(harness: &Window) -> String {
    harness.state().session.prefs.list_date_format.clone()
}

fn focus_field(harness: &mut Window) {
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Date format").focus();
    harness.run_steps(3);
}

fn field_text(harness: &Window) -> String {
    harness.get_by_role_and_label(egui::accesskit::Role::TextInput, "Date format").accesskit_node().value().unwrap_or_default()
}

fn type_over(harness: &mut Window, text: &str) {
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run_steps(2);
    if text.is_empty() {
        harness.key_press(egui::Key::Backspace);
    } else {
        harness.event(egui::Event::Text(text.into()));
    }
    harness.run_steps(3);
}

fn options_window() -> Window {
    let mut harness = window(|app| {
        app.execute("file.options", json!({"listDates": "custom"})).unwrap();
    });
    open_options(&mut harness);
    harness
}

fn open_options(harness: &mut Window) {
    harness.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    harness.run_steps(3);
}

#[test]
fn a_half_typed_format_is_never_taken_and_escape_brings_the_kept_one_back() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = options_window();
    focus_field(&mut harness);
    type_over(&mut harness, "");
    // `d MMM` can be used, on the way to `d MMM '`, which can't.
    for c in "d MMM '".chars() {
        harness.event(egui::Event::Text(c.to_string()));
        harness.run_steps(1);
    }
    assert_eq!(format_of(&harness), "d MMM yyyy");
    harness.key_press(egui::Key::Tab);
    harness.run_steps(3);
    assert_eq!(format_of(&harness), "d MMM yyyy");

    // Escape: the kept one is back, and File › Options stays.
    focus_field(&mut harness);
    type_over(&mut harness, "dd MM");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(3);
    assert_eq!((format_of(&harness).as_str(), field_text(&harness).as_str()), ("d MMM yyyy", "d MMM yyyy"));
    assert!(harness.state().ui.backstage);

    // Leaving the field takes a good one.
    focus_field(&mut harness);
    type_over(&mut harness, "dd MM");
    harness.key_press(egui::Key::Tab);
    harness.run_steps(3);
    assert_eq!(format_of(&harness), "dd MM");
}

#[test]
fn a_wrong_draft_is_gone_when_options_is_opened_again_and_a_good_one_is_not_lost() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = options_window();
    for page in ["info", "closed"] {
        focus_field(&mut harness);
        type_over(&mut harness, "d MMM q");
        let leave = if page == "closed" { json!({"value": false}) } else { json!({"value": true, "page": page}) };
        harness.state_mut().execute("ui.backstage", leave).unwrap();
        harness.run_steps(3);
        open_options(&mut harness);
        assert_eq!((field_text(&harness).as_str(), format_of(&harness).as_str()), ("d MMM yyyy", "d MMM yyyy"), "{page}");
    }
    // A click that leaves the page takes a good format with it.
    for (label, format) in [("About", "d M"), ("Back", "dd MM")] {
        open_options(&mut harness);
        focus_field(&mut harness);
        type_over(&mut harness, format);
        // (The rail's words are painted; Back stands above the first page.)
        let at = match label {
            "About" => harness.state().hit.rect("backstagePage_about", 0).unwrap().center(),
            _ => harness.state().hit.rect("backstagePage_info", 0).unwrap().center_top() - vec2(0.0, 30.0),
        };
        harness.drag_at(at);
        harness.run_steps(1);
        harness.drop_at(at);
        harness.run_steps(3);
        assert_eq!(format_of(&harness), format, "{label}");
        assert_eq!(harness.state().ui.backstage, label == "About", "{label}");
    }
}

/// In a single line the whole date is under the pointer only where the date is drawn.
#[test]
fn a_single_lines_cut_date_is_hovered_only_where_it_is_drawn() {
    let _language = german();
    let mut harness = custom(280.0, |app| {
        app.execute("view.oneLine", json!({"value": true})).unwrap();
    });
    let (id, said) = whole(&mut harness);
    let row = harness.state().hit.rect("message", id).unwrap();
    harness.hover_at(row.center());
    harness.run_steps(3);
    let date = harness.state().hit.rect("messageTime", id).expect("a cut date stays drawn under the pointer");
    let sender = harness.state().hit.rect("messageSender", id).unwrap();
    let delete = harness.state().hit.rect("messageDelete", id).unwrap();
    assert!(sender.right() <= date.left() && date.right() <= delete.left(), "{sender:?} {date:?} {delete:?}");
    // Left of it is the subject's: nothing about the date there.
    harness.hover_at(pos2(date.left() - 4.0, date.center().y));
    harness.run_steps(90);
    assert!(harness.query_by_label(&said).is_none(), "over the subject");
    harness.hover_at(date.center());
    harness.run_steps(90);
    assert!(harness.query_by_label(&said).is_some(), "over the date");
}

/// The row's accessible text has the whole date, however little of it is drawn.
#[test]
fn a_rows_accessible_text_has_the_whole_date() {
    let _language = german();
    let mut harness = custom(280.0, |_| {});
    let (_, said) = whole(&mut harness);
    assert!(harness.query_by_label_contains(&said).is_some(), "{said}");
    set_dates(&mut harness, "date");
    assert!(harness.query_by_label_contains(&said).is_none());
}

/// The columns view, wide enough to fit, with no reading pane beside it.
fn in_columns(harness: &mut Window) {
    for (command, params) in [("view.columns", json!({"enabled": true})), ("view.readingPane", json!({"value": "off"}))] {
        harness.state_mut().execute(command, params).unwrap();
    }
    // (And tall enough that no row is under the foot of the window.)
    harness.set_size(vec2(1600.0, 1400.0));
    harness.run_steps(4);
}

/// Each row whose accessible text has `said` says it whole over its Date cell.
fn each_date_cell_says_it(harness: &mut Window, said: &str, rows: usize) {
    let column = mailcraft_engine::columns::Column::Date;
    let x = harness.state().hit.rect("columnHeader", column as u64).unwrap().center().x;
    let found: Vec<Rect> = harness.query_all_by_label_contains(said).map(|n| n.rect()).collect();
    assert_eq!(found.len(), rows, "{said}: {found:?}");
    for row in found {
        harness.hover_at(pos2(1.0, 1.0));
        harness.run_steps(30);
        harness.hover_at(pos2(x, row.center().y));
        harness.run_steps(90);
        assert!(harness.query_by_label(said).is_some(), "no hover over the row at {row:?}");
    }
}

#[test]
fn a_message_under_two_categories_says_its_date_in_each_row() {
    let _language = german();
    let mut harness = custom(700.0, |_| {});
    // (A pinned message is listed once, under Pinned.)
    let app = harness.state_mut();
    let rows = app.session.rows();
    let id = rows.iter().map(|row| row.id).find(|id| app.session.mailbox.message(*id).is_some_and(|m| !m.pinned)).unwrap();
    let m = app.session.mailbox.message_mut(id).unwrap();
    m.categories = vec!["Private".into(), "Travel".into()];
    let (account, when) = (m.account, mailcraft_engine::list::when(m));
    let said = crate::dates::list_date(&app.session, account, when);
    harness.state_mut().execute("view.sort", json!({"by": "categories"})).unwrap();
    in_columns(&mut harness);
    let rows = harness.state_mut().session.rows().iter().filter(|row| row.id == id).count();
    assert!(rows >= 2, "{rows}");
    each_date_cell_says_it(&mut harness, &said, rows);
}

#[test]
fn every_result_on_the_server_says_its_own_date() {
    let _language = german();
    let mut harness = super::overlay_scroll_tests::with_server_results(false);
    harness.state_mut().execute("file.options", json!({"listDates": "custom", "listDateFormat": LONG})).unwrap();
    harness.run_steps(3);
    let results = &harness.state().session.server_search.results;
    let dates: Vec<String> = results
        .iter()
        .map(|r| {
            let m = mailcraft_engine::cmd::search_server::as_message(r.account, r.folder, &r.found);
            crate::dates::list_date(&harness.state().session, m.account, mailcraft_engine::list::when(&m))
        })
        .collect();
    assert_eq!(dates.len(), 2);
    // In rows of two lines: cut, said whole over it, and in the row's accessible text.
    for (i, said) in dates.iter().enumerate() {
        assert!(harness.query_by_label_contains(said).is_some(), "{said}");
        let date = harness.state().hit.rect("serverResultTime", i as u64).unwrap();
        harness.hover_at(date.center());
        harness.run_steps(90);
        assert!(harness.query_by_label(said).is_some(), "{i}: {said}");
        harness.hover_at(pos2(1.0, 1.0));
        harness.run_steps(30);
    }
    in_columns(&mut harness);
    for said in &dates {
        each_date_cell_says_it(&mut harness, said, 1);
    }
}

/// Where a narrow single line has no room left of Delete for the date, the row says it whole under
/// the pointer.
#[test]
fn a_single_line_with_no_room_for_the_date_says_it_under_the_pointer() {
    let _language = german();
    let marked = std::cell::Cell::new(0);
    let mut harness = custom(240.0, |app| {
        app.execute("view.oneLine", json!({"value": true})).unwrap();
        let id = app.session.rows()[0].id;
        let mut m = app.session.mailbox.message(id).unwrap().clone();
        m.pinned = true;
        m.answered = true;
        m.importance = mailcraft_model::Importance::High;
        app.session.mailbox.messages.insert(id, std::sync::Arc::new(m));
        marked.set(id);
    });
    let id = marked.get();
    let m = harness.state().session.mailbox.message(id).unwrap();
    let said = crate::dates::list_date(&harness.state().session, m.account, mailcraft_engine::list::when(m));
    let row = harness.state().hit.rect("message", id).unwrap();
    harness.hover_at(row.center());
    harness.run_steps(3);
    assert!(harness.state().hit.rect("messageTime", id).is_none(), "there is room for the date: the case isn't reached");
    harness.run_steps(90);
    assert!(harness.query_by_label(&said).is_some(), "no hover with {said}");
    // Over Delete the row's date is not said.
    let delete = harness.state().hit.rect("messageDelete", id).unwrap();
    harness.hover_at(pos2(1.0, 1.0));
    harness.run_steps(90);
    harness.hover_at(delete.center());
    harness.run_steps(90);
    assert!(harness.query_by_label(&said).is_none(), "over Delete");
}

/// File can close or change page with the field neither left nor pressed away from: an agent,
/// a screen reader, a reminder, quitting. A format that can be used is taken all the same.
#[test]
fn a_typed_format_is_not_lost_when_file_goes_from_under_the_field() {
    let _language = crate::i18n::RestoreLanguage::hold();
    crate::i18n::set_current(crate::i18n::Lang::English);
    crate::i18n::set_region(None);
    let mut harness = options_window();
    for (leave, format) in [(json!({"value": true, "page": "info"}), "d M"), (json!({"value": false}), "dd M")] {
        open_options(&mut harness);
        focus_field(&mut harness);
        type_over(&mut harness, format);
        harness.state_mut().execute("ui.backstage", leave).unwrap();
        harness.run_steps(3);
        assert_eq!(format_of(&harness), format);
    }
    // Quitting.
    open_options(&mut harness);
    focus_field(&mut harness);
    type_over(&mut harness, "d MM");
    assert!(harness.state_mut().close_requested());
    assert_eq!(format_of(&harness), "d MM");
    // A format set from elsewhere meanwhile is not written over.
    open_options(&mut harness);
    focus_field(&mut harness);
    type_over(&mut harness, "d M");
    harness.state_mut().execute("file.options", json!({"listDateFormat": "d M yy"})).unwrap();
    harness.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    harness.run_steps(3);
    assert_eq!(format_of(&harness), "d M yy");
}

/// Over a snooze's mark that is cut, the mark is said and not the date as well (#949).
#[test]
fn over_a_cut_snooze_mark_the_date_without_room_is_not_said_too() {
    let _language = german();
    let marked = std::cell::Cell::new(0);
    let mut harness = custom(230.0, |app| {
        app.execute("view.oneLine", json!({"value": true})).unwrap();
        let id = app.session.rows()[0].id;
        let m = app.session.mailbox.message_mut(id).unwrap();
        (m.pinned, m.answered, m.read) = (false, false, false);
        m.snooze = Some(mailcraft_model::Snooze { until: NOW, returned: Some(NOW), ..Default::default() });
        app.session.mailbox_changed();
        marked.set(id);
    });
    let id = marked.get();
    let m = harness.state().session.mailbox.message(id).unwrap().clone();
    let date = crate::dates::list_date(&harness.state().session, m.account, mailcraft_engine::list::when(&m));
    let mark = crate::snooze::mark(harness.state(), &m, &[]).unwrap();
    let row = harness.state().hit.rect("message", id).unwrap();
    harness.hover_at(row.center());
    harness.run_steps(3);
    assert!(harness.state().hit.rect("messageTime", id).is_none(), "there is room for the date: the case isn't reached");
    let at = harness.state().hit.rect("messageSnoozed", id).unwrap();
    assert!(at.width() > 5.0, "nothing of the mark is drawn: {at:?}");
    harness.hover_at(pos2(1.0, 1.0));
    harness.run_steps(30);
    harness.hover_at(at.center());
    harness.run_steps(90);
    assert!(harness.query_by_label(&mark).is_some(), "{at:?}");
    assert!(harness.query_by_label(&date).is_none(), "{date}");
}
