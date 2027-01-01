// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How the message list writes its dates (#2868): kept with the settings, and a wrong choice
//! changes nothing.

use serde_json::json;

use crate::{ListDates, Prefs, Session};

#[test]
fn the_choice_is_kept_and_a_wrong_one_changes_nothing() {
    let mut s = Session::new(Default::default());
    assert_eq!(s.prefs.list_dates, ListDates::Auto);
    for (code, want) in [("dateTime", ListDates::DateTime), ("auto", ListDates::Auto), ("date", ListDates::Date)] {
        s.run("file.options", &json!({"listDates": code})).unwrap();
        assert_eq!(s.prefs.list_dates, want);
        let saved = serde_json::to_value(&s.prefs).unwrap();
        assert_eq!(saved["listDates"], code);
        assert_eq!(serde_json::from_value::<Prefs>(saved).unwrap().list_dates, want);
    }
    assert!(s.run("file.options", &json!({"listDates": "long", "workStart": 3})).is_err());
    assert!(s.run("file.options", &json!({"listDates": true})).is_err());
    assert_eq!((s.prefs.list_dates, s.prefs.work_start), (ListDates::Date, 8));
    // Settings saved before this was kept read as the default.
    assert_eq!(serde_json::from_value::<Prefs>(json!({"twelveHour": false})).unwrap().list_dates, ListDates::Auto);
}

#[test]
fn a_format_of_ones_own_is_kept_checked_and_read_back() {
    let mut s = Session::at(crate::sample::mailbox(0, 0), 0, 0);
    s.run("file.options", &json!({"listDates": "custom"})).unwrap();
    assert_eq!((s.prefs.list_dates, s.prefs.list_date_format.as_str()), (ListDates::Custom, "d MMM yyyy"));
    s.run("file.options", &json!({"listDateFormat": " ddd d MMM "})).unwrap();
    assert_eq!((s.prefs.list_dates, s.prefs.list_date_format.as_str()), (ListDates::Custom, "ddd d MMM"));
    let saved = serde_json::to_value(&s.prefs).unwrap();
    assert_eq!((saved["listDates"].as_str(), saved["listDateFormat"].as_str()), (Some("custom"), Some("ddd d MMM")));
    assert_eq!(serde_json::from_value::<Prefs>(saved).unwrap(), s.prefs);
    // A wrong one is refused, and nothing else of the same call is taken.
    for bad in [json!("q"), json!(""), json!("d M\u{202e}"), json!(7), json!(null), json!("d".repeat(10_000))] {
        let e = s.run("file.options", &json!({"listDateFormat": bad, "workStart": 3}));
        assert!(e.is_err(), "{bad}");
        assert_eq!((s.prefs.list_date_format.as_str(), s.prefs.work_start), ("ddd d MMM", 8), "{bad}");
    }
}

/// A settings file written by hand, or by a later MailCraft, keeps every other setting.
#[test]
fn a_value_this_program_does_not_know_loses_no_other_setting() {
    for file in [
        json!({"listDates": "weekNumber", "workStart": 6, "listDateFormat": "d M"}),
        json!({"listDates": 5, "workStart": 6, "listDateFormat": "d M"}),
    ] {
        let prefs = serde_json::from_value::<Prefs>(file).unwrap();
        assert_eq!((prefs.list_dates, prefs.work_start, prefs.list_date_format.as_str()), (ListDates::Auto, 6, "d M"));
    }
    for format in [json!("qq"), json!(null), json!({"a": 1}), json!("d".repeat(10_000))] {
        let prefs = serde_json::from_value::<Prefs>(json!({"listDates": "custom", "listDateFormat": format, "workStart": 6})).unwrap();
        assert_eq!((prefs.list_dates, prefs.work_start, prefs.list_date_format.as_str()), (ListDates::Custom, 6, "d MMM yyyy"));
    }
}

/// The params text is shown as it is written (`mailcraft-cli commands`, MCP).
#[test]
fn the_params_of_file_options_have_no_backslashes() {
    let s = Session::at(crate::sample::mailbox(0, 0), 0, 0);
    let params = s.registry.get("file.options").unwrap().params;
    assert!(params.contains(r#""custom""#) && !params.contains('\\'), "{params}");
}
