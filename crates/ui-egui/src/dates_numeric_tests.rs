// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The date fields of the forms follow the window's numeric date (#2517): the order learnt from
//! how the window writes one, `YYYY-MM-DD` understood in every order, and what is neither refused.

use egui_kittest::kittest::Queryable as _;
use mailcraft_time::Date;
use serde_json::json;

use crate::dates::{numeric_hint_of, parse_numeric_with};

const PROBE_DAY: mailcraft_i18n::date::Day = mailcraft_i18n::date::Day { year: 2026, month: 12, day: 30, weekday: 3 };
use crate::people_view::testing::{self, Window};

const US: &str = "11/23/2027";
const DAY_FIRST: &str = "23.11.2027";
const YEAR_FIRST: &str = "2027/11/23";

fn day(y: i32, m: u8, d: u8) -> Option<Date> {
    Date::new(y, m, d)
}

#[test]
fn the_hint_names_the_numbers_in_the_order_they_are_written() {
    assert_eq!(numeric_hint_of(US), "MM/DD/YYYY");
    assert_eq!(numeric_hint_of(DAY_FIRST), "DD.MM.YYYY");
    assert_eq!(numeric_hint_of(YEAR_FIRST), "YYYY/MM/DD");
    assert_eq!(numeric_hint_of("2027. 11. 23."), "YYYY. MM. DD.");
}

#[test]
fn a_day_is_read_in_the_order_the_window_writes_it() {
    assert_eq!(parse_numeric_with(US, "3/4/2027"), day(2027, 3, 4));
    assert_eq!(parse_numeric_with(DAY_FIRST, "3.4.2027"), day(2027, 4, 3));
    assert_eq!(parse_numeric_with(DAY_FIRST, "30.12.2026"), day(2026, 12, 30));
    assert_eq!(parse_numeric_with(YEAR_FIRST, "2026/12/30"), day(2026, 12, 30));
    // Any separator between the numbers.
    assert_eq!(parse_numeric_with(DAY_FIRST, "30/12/2026"), day(2026, 12, 30));
}

#[test]
fn yyyy_mm_dd_is_read_in_every_order() {
    for probe in [US, DAY_FIRST, YEAR_FIRST] {
        assert_eq!(parse_numeric_with(probe, "2026-12-30"), day(2026, 12, 30), "{probe}");
    }
}

#[test]
fn what_is_not_a_day_is_refused() {
    for text in
        ["", " ", "x", "30.12", "30.12.26", "31.02.2026", "32.01.2026", "30.13.2026", "1.2.3.2026", "30.12.2026.5", "2026-13-01", &"1".repeat(40)]
    {
        assert_eq!(parse_numeric_with(DAY_FIRST, text), None, "{text:?}");
    }
    // A probe that isn't a numeric date reads nothing, never panics.
    assert_eq!(parse_numeric_with("", "30.12.2026"), None);
    assert_eq!(parse_numeric_with("23", "30.12.2026"), None);
}

fn birthday_window() -> Window {
    let mut h = testing::window("view.people");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.state_mut().execute("ui.dialog", json!({"name": "contact"})).unwrap();
    h.run_steps(3);
    h
}

fn birthday(h: &Window) -> String {
    match &h.state().dialog {
        Some(crate::dialogs::Dialog::Form(crate::forms::Form::Contact(f))) => f.command().1["birthday"].as_str().unwrap_or_default().to_string(),
        other => panic!("no contact form: {:?}", other.as_ref().map(crate::dialogs::Dialog::name)),
    }
}

/// Types `text` into the form's birthday field, which has the keyboard once clicked.
fn type_birthday(h: &mut Window, text: &str) {
    // The first text field of the form with nothing in it: the birthday's.
    let fields: Vec<_> = h.get_all_by_role(egui::accesskit::Role::TextInput).collect();
    let field = fields.iter().rev().find(|f| f.value().is_none_or(|v| v.is_empty())).unwrap();
    field.click();
    h.run_steps(2);
    h.event(egui::Event::Text(text.into()));
    // Committed on Enter, as a typed day is (not on the way).
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
}

#[test]
fn a_birthday_typed_in_the_windows_order_is_kept_as_a_day() {
    let mut h = birthday_window();
    let shown = crate::dates::numeric(Date::new(2026, 12, 30).unwrap());
    type_birthday(&mut h, &shown);
    assert_eq!(birthday(&h), "2026-12-30", "typed as {shown}");
}

#[test]
fn a_birthday_typed_as_iso_is_still_a_day() {
    let mut h = birthday_window();
    type_birthday(&mut h, "2026-12-30");
    assert_eq!(birthday(&h), "2026-12-30");
}

#[test]
fn a_birthday_that_is_no_day_is_not_kept_as_one() {
    let mut h = birthday_window();
    type_birthday(&mut h, "31.31.2026");
    assert_ne!(birthday(&h), "2026-12-31");
    assert!(Date::parse_iso(&birthday(&h)).is_none(), "{}", birthday(&h));
}

#[test]
fn a_hungarian_date_reads_back_in_its_own_order_whole() {
    // Hungarian writes `2026. 12. 30.`, 13 characters. The field used to take 12 and cut a day
    // typed over a selection short (#2517, review); it takes what is typed, and the parser
    // refuses what is too long.
    let hungarian = mailcraft_i18n::Lang::from_code("hu").unwrap();
    let probe = mailcraft_i18n::date::numeric(&mailcraft_i18n::date::Dated::new(hungarian, None), PROBE_DAY);
    assert_eq!(probe, "2026. 12. 30.");
    assert_eq!(parse_numeric_with(&probe, &probe), day(2026, 12, 30));
    assert_eq!(parse_numeric_with(&probe, "2026. 12. 30. 1"), None);
}

#[test]
fn a_typed_day_is_the_forms_date_at_once_and_the_last_one_typed_stays() {
    // The form's date follows the typing (so Save and Close see it); a recurrence waits for the
    // typing to end, which the event form's own test covers.
    let mut h = birthday_window();
    let fields: Vec<_> = h.get_all_by_role(egui::accesskit::Role::TextInput).collect();
    let field = fields.iter().rev().find(|f| f.value().is_none_or(|v| v.is_empty())).unwrap();
    field.click();
    h.run_steps(2);
    h.event(egui::Event::Text("2026-12-3".into()));
    h.run_steps(2);
    assert_eq!(birthday(&h), "2026-12-03");
    h.event(egui::Event::Text("0".into()));
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(birthday(&h), "2026-12-30");
}

#[test]
fn a_hungarian_day_typed_over_a_selection_is_kept_whole() {
    // A birthday of 30 December shows as `2026. 12. 30.`, 13 characters. With `30` selected and
    // `15` typed over it the field keeps the whole text, and the birthday is the 15th, not the 1st
    // of a text cut short (#2621 review).
    let _language = crate::i18n::RestoreLanguage::hold();
    let mut h = testing::window("view.people");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.state_mut().ui.language = "hu".into();
    let id = mailcraft_engine::cmd::people::sorted(&h.state().session, "")[0];
    h.state_mut().session.mailbox.contact_mut(id).unwrap().birthday = Date::new(2026, 12, 30);
    h.state_mut().execute("ui.dialog", json!({"name": "editContact", "id": id})).unwrap();
    h.run_steps(3);
    let fields: Vec<_> = h.get_all_by_role(egui::accesskit::Role::TextInput).collect();
    let field = fields.iter().find(|f| f.value().as_deref() == Some("2026. 12. 30.")).unwrap();
    field.click();
    h.run_steps(2);
    h.key_press(egui::Key::End);
    h.key_press(egui::Key::ArrowLeft);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::ArrowLeft);
    h.run_steps(1);
    h.event(egui::Event::Text("15".into()));
    h.run_steps(2);
    assert_eq!(birthday(&h), "2026-12-15");
}

#[test]
fn a_year_without_four_digits_is_edited_as_iso_and_reads_back() {
    // The numeric date writes the year 999 short (`12/30/999`), which would not read back once a
    // day of it is changed; the field shows such a day as `YYYY-MM-DD` (#2621 review).
    let early = Date::new(999, 12, 30).unwrap();
    assert_eq!(crate::dates::editable(early), "0999-12-30");
    assert_eq!(crate::dates::parse_numeric(&crate::dates::editable(early)), Some(early));
    let usual = Date::new(2026, 12, 30).unwrap();
    assert_eq!(crate::dates::editable(usual), crate::dates::numeric(usual));
}
