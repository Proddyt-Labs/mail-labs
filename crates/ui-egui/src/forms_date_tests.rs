// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendar after the forms' date fields (#329): a pick is written as typing would write it,
//! and None is offered only where the field may be empty.

use egui::Key;
use egui_kittest::kittest::Queryable as _;
use mailcraft_time::Date;
use serde_json::json;

use crate::people_view::testing::{self, Window};

fn window(module: &str, dialog: serde_json::Value) -> Window {
    let mut h = testing::window(module);
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.state_mut().execute("ui.dialog", dialog).unwrap();
    h.run_steps(3);
    h
}

fn today(h: &Window) -> Date {
    h.state().session.today()
}

/// Opens the `n`th calendar of the form.
fn calendar(h: &mut Window, n: usize) {
    h.get_all_by_label(tl!("Pick a date")).nth(n).unwrap().click();
    h.run_steps(3);
    assert!(egui::Popup::is_any_open(&h.ctx), "calendar {n} opened");
}

/// Today or None in the open calendar (the form may have its own, laid out before it).
fn pick(h: &mut Window, label: &str) {
    h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).last().unwrap().click();
}

/// What OK would send: the open form's fields.
fn fields(h: &Window) -> serde_json::Value {
    use crate::forms::Form;
    match &h.state().dialog {
        Some(crate::dialogs::Dialog::Form(form)) => match form {
            Form::Event(f) => f.command().1,
            Form::Task(f) => f.command().1,
            Form::Contact(f) => f.command().1,
            _ => panic!("not a form with dates"),
        },
        other => panic!("no form: {:?}", other.as_ref().map(crate::dialogs::Dialog::name)),
    }
}

fn field(h: &Window, key: &str) -> String {
    fields(h)[key].as_str().unwrap_or_default().to_string()
}

#[test]
fn the_appointments_start_day_moves_the_end_as_typing_does() {
    let mut h = window("view.calendar", json!({"name": "event", "title": "Planning"}));
    let next = today(&h).add_days(1).iso();
    calendar(&mut h, 0);
    assert!(h.query_by_label(tl!("None")).is_none(), "an appointment needs its days");
    testing::key(&mut h, Key::ArrowRight);
    testing::key(&mut h, Key::Enter);
    assert!(!egui::Popup::is_any_open(&h.ctx));
    assert!(field(&h, "start").starts_with(&next), "{}", fields(&h));
    assert!(field(&h, "end").starts_with(&next), "the end follows: {}", fields(&h));
}

#[test]
fn a_tasks_due_day_is_picked_and_none_empties_it() {
    let mut h = window("view.tasks", json!({"name": "task"}));
    let day = today(&h).add_days(7).iso();
    calendar(&mut h, 0);
    testing::key(&mut h, Key::ArrowDown);
    testing::key(&mut h, Key::Enter);
    assert_eq!(field(&h, "due"), day);
    calendar(&mut h, 0);
    pick(&mut h, tl!("None"));
    h.run_steps(3);
    assert_eq!(field(&h, "due"), "");
}

#[test]
fn a_reminder_day_picked_brings_a_time() {
    let mut h = window("view.tasks", json!({"name": "task"}));
    // Due, start, reminder.
    calendar(&mut h, 2);
    pick(&mut h, tl!("Today"));
    h.run_steps(3);
    let reminder = field(&h, "reminder");
    assert!(reminder.starts_with(&format!("{}T", today(&h).iso())), "a day and a time: {reminder}");
    // With a time, the day may not be emptied from the calendar; the row's None link still does.
    let before = h.query_all_by_label(tl!("None")).count();
    calendar(&mut h, 2);
    assert_eq!(h.query_all_by_label(tl!("None")).count(), before, "no None in the calendar");
}

#[test]
fn a_contacts_birthday_has_its_calendar() {
    let mut h = window("view.people", json!({"name": "contact"}));
    calendar(&mut h, 0);
    pick(&mut h, tl!("Today"));
    h.run_steps(3);
    assert_eq!(field(&h, "birthday"), today(&h).iso());
    calendar(&mut h, 0);
    pick(&mut h, tl!("None"));
    h.run_steps(3);
    assert_eq!(field(&h, "birthday"), "");
}

#[test]
fn a_start_set_by_a_button_is_not_held_back_by_an_old_typing() {
    // A form closed while its start was typed (Ctrl+Enter) leaves what was typed behind under the
    // field's id. It counts only for the day it made, and a day set by a button drops it (#2621).
    let mut h = monthly_appointment();
    let memory = crate::forms::kit::field_id("start_date").with("typed");
    h.ctx.data_mut(|d| d.insert_temp(memory, ("10/28/2026".to_string(), "2026-10-28".to_string())));
    assert!(crate::forms::kit::date_typing(&h.ctx, "start_date", "2026-10-28"));
    assert!(!crate::forms::kit::date_typing(&h.ctx, "start_date", "2026-10-29"));
    h.get_all_by_label(tl!("The day after")).next().unwrap().click();
    h.run_steps(3);
    assert!(h.ctx.data_mut(|d| d.get_temp::<(String, String)>(memory)).is_none());
}

/// A new appointment in the dialog, monthly on the fourth Wednesday from 28 October 2026.
fn monthly_appointment() -> Window {
    let rule = json!({"freq": "monthly", "byDay": ["wed"], "nth": 4});
    let mut h = testing::window("view.calendar");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    let made = h.state_mut().execute("calendar.new", json!({"title": "Review", "start": "2026-10-28T10:00", "recurrence": rule})).unwrap();
    h.state_mut().execute("ui.dialog", json!({"name": "editEvent", "id": made["id"], "scope": "series"})).unwrap();
    h.run_steps(3);
    // (A saved series sends only what was changed: nothing yet.)
    assert!(fields(&h).get("recurrence").is_none(), "{}", fields(&h));
    h.run_steps(1);
    h
}

/// Clicks into the start date, selects all of it and types `text`.
fn type_start(h: &mut Window, text: &str) {
    let shown = crate::dates::numeric(Date::new(2026, 10, 28).unwrap());
    h.get_all_by_value(&shown).next().unwrap().click();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    h.event(egui::Event::Text(text.into()));
    h.run_steps(2);
}

/// What the form would change of the series once the start field is left (Tab, not Enter, which
/// would save): its rule must be as it was.
fn rule_after_leaving(h: &mut Window) -> Option<serde_json::Value> {
    h.key_press(Key::Tab);
    h.run_steps(3);
    fields(h).get("recurrence").cloned()
}

#[test]
fn the_date_fields_own_menu_halfway_through_typing_leaves_the_monthly_rule() {
    // #2621 review: a day typed on the way (2 October), then the keyboard moved to the field's
    // menu (Tab, or a screen reader), Select All there, and the right day typed.
    let mut h = monthly_appointment();
    let shown = |y, m, d| crate::dates::numeric(Date::new(y, m, d).unwrap());
    type_start(&mut h, &shown(2026, 10, 2));
    let field = h.get_all_by_value(&shown(2026, 10, 2)).next().unwrap().rect();
    h.event(egui::Event::PointerMoved(field.center()));
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: field.center(),
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    h.run_steps(2);
    h.get_by_label_contains(tl!("Select All")).focus();
    h.run_steps(6);
    h.key_press(Key::Enter);
    h.run_steps(4);
    h.event(egui::Event::Text(shown(2026, 10, 28)));
    h.run_steps(2);
    assert_eq!(rule_after_leaving(&mut h), None, "the series keeps its fourth Wednesday: {}", fields(&h));
}

#[test]
fn a_typing_in_another_window_does_not_hold_back_this_one() {
    // Each window's field has an id of its own, so one that is typed holds back only its own form.
    use crate::forms::kit::{Host, date_typing, field_id, hosted};
    let ctx = egui::Context::default();
    let other = Host { id: 7, fill: true };
    let memory = hosted(other, || field_id("start_date")).with("typed");
    ctx.data_mut(|d| d.insert_temp(memory, ("10/28/2026".to_string(), "2026-10-28".to_string())));
    assert!(hosted(other, || date_typing(&ctx, "start_date", "2026-10-28")));
    assert!(!date_typing(&ctx, "start_date", "2026-10-28"));
}
