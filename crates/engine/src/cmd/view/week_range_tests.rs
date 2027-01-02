// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use mailcraft_time::{Date, Weekday};

fn session() -> Session {
    let now = 1_791_993_600;
    Session::at(crate::sample::mailbox(now, 0), now, 0)
}

#[test]
fn invalid_options_leave_an_existing_selection_intact() {
    let mut s = session();
    s.run("view.month", &json!({"weeks": 3, "start": "2026-12-29"})).unwrap();
    let before = s.view.clone();
    for weeks in [json!(-1), json!(0), json!(1), json!(7), json!(2.5), json!("3"), Value::Null] {
        assert!(s.run("view.month", &json!({"weeks": weeks, "start": "2027-01-05"})).is_err(), "{weeks}");
        assert_eq!(s.view, before);
    }
    assert!(s.run("view.month", &json!({"weeks": 2, "start": "2026-02-29"})).is_err());
    assert_eq!(s.view, before);
}

#[test]
fn leap_day_is_in_range_for_every_week_start_and_survives_reload() {
    let mut s = session();
    let leap = Date::new(2028, 2, 29).unwrap();
    for week_start in Weekday::ALL {
        s.prefs.week_start = week_start;
        s.run("view.goToDate", &json!({"date": "2028-02-29"})).unwrap();
        s.run("view.month", &json!({"weeks": 2})).unwrap();
        let (first, last) = calendar_range(&s);
        assert_eq!(first.weekday(), week_start);
        assert!((first..=first.add_days(6)).contains(&leap));
        assert_eq!(first.days_until(last), 13);
        let saved = serde_json::to_value(&s.view).unwrap();
        s.view = serde_json::from_value(saved).unwrap();
        assert_eq!(calendar_range(&s), (first, last));
        s.run("view.next", &json!({})).unwrap();
        assert_eq!(calendar_range(&s).0, last.add_days(1));
        s.run("view.previous", &json!({})).unwrap();
        assert_eq!(calendar_range(&s), (first, last));
    }
}

#[test]
fn old_settings_and_out_of_range_saved_counts_show_the_full_month() {
    let mut s = session();
    s.prefs.week_start = Weekday::Sun;
    s.run("view.month", &json!({"weeks": 2, "start": "2026-10-14"})).unwrap();
    let mut saved = serde_json::to_value(&s.view).unwrap();
    saved.as_object_mut().unwrap().remove("weeks");
    for count in [None, Some(0), Some(1), Some(7), Some(255)] {
        if let Some(count) = count {
            saved["weeks"] = json!(count);
        }
        s.view = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(calendar_range(&s), (Date::new(2026, 9, 27).unwrap(), Date::new(2026, 10, 31).unwrap()));
    }
}

#[test]
fn six_week_ranges_stay_inside_the_supported_calendar() {
    let mut s = session();
    for (date, step) in [("0001-01-01", "view.previous"), ("9999-12-31", "view.next")] {
        s.run("view.month", &json!({"weeks": 6, "start": date})).unwrap();
        let range = calendar_range(&s);
        s.run(step, &json!({})).unwrap();
        assert_eq!(calendar_range(&s), range);
        assert!((0..=41).contains(&range.0.days_until(range.1)));
        assert!((range.0..=range.1).contains(&Date::parse_iso(date).unwrap()));
    }
}

/// #2832: whichever day the week starts on, the Week and Month views begin on it, and the Work Week
/// is Monday to Friday of the same week, never the weekend between two halves of one.
#[test]
fn every_first_day_of_the_week_gives_whole_weeks_and_one_work_week() {
    let mut s = session();
    let day = |n| Date::new(2026, 10, n).unwrap();
    for name in ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"] {
        s.run("file.options", &json!({"weekStart": name})).unwrap();
        for view in ["view.week", "view.month"] {
            s.run(view, &json!({})).unwrap();
            let (first, last) = calendar_range(&s);
            assert_eq!((first.weekday().name(), (first.days_until(last) + 1) % 7), (name, 0), "{view}");
        }
        s.run("view.workWeek", &json!({})).unwrap();
        for n in 12..=16 {
            s.view.date = day(n);
            assert_eq!(calendar_range(&s), (day(12), day(16)), "{name}, on the {n}th");
        }
        s.run("view.next", &json!({})).unwrap();
        assert_eq!(calendar_range(&s), (day(19), day(23)), "{name}, the next");
    }
    // On the weekend, in a week that starts on Wednesday: the Work Week before it.
    s.run("file.options", &json!({"weekStart": "wed"})).unwrap();
    for n in [17, 18] {
        s.view.date = day(n);
        assert_eq!(calendar_range(&s), (day(12), day(16)), "on the {n}th");
    }
    // Working days all week long are the week itself.
    s.run("file.options", &json!({"workDays": ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]})).unwrap();
    assert_eq!(calendar_range(&s), (day(14), day(20)));
    // In the calendar's first week, whose start is before its first day, the date is in range too.
    s.run("file.options", &json!({"weekStart": "sun", "workDays": ["sat", "sun"]})).unwrap();
    s.view.date = Date::new(1, 1, 6).unwrap();
    assert_eq!(calendar_range(&s), (Date::new(1, 1, 6).unwrap(), Date::new(1, 1, 7).unwrap()));
}
