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
