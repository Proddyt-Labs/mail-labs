// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `calendar.list` names its calendars and says each event's calendar, UID and marks (#1092).

use mailcraft_engine::Session;
use mailcraft_model::{Address, Attendee, Calendar, Event, Response};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

const NOW: i64 = 1_791_993_600;

fn at(hour: u8) -> DateTime {
    DateTime::new(Date::new(2026, 11, 4).unwrap(), hour, 0, 0).unwrap()
}

/// Two calendars, the second hidden; one event in each.
fn session() -> (Session, u64, u64) {
    let mut s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let shown = s.mailbox.default_calendar().unwrap();
    let hidden = s.mailbox.calendars.iter().map(|c| c.id).max().unwrap_or(0) + 1;
    s.mailbox.calendars.push(Calendar { id: hidden, name: "Hidden, synthetic".into(), visible: false, ..Default::default() });
    let me = s.mailbox.accounts.first().map(|a| a.email.clone()).unwrap_or_else(|| "me@example.org".into());
    let one = Event { calendar: shown, uid: "one@example.org".into(), title: "Shown one".into(), start: at(9), end: at(10), ..Default::default() };
    let two = Event {
        calendar: hidden,
        uid: "two@example.org".into(),
        title: "Hidden two".into(),
        start: at(11),
        end: at(12),
        private: true,
        cancelled: true,
        attendees: vec![Attendee { address: Address::new("", &me), response: Response::Tentative, ..Default::default() }],
        ..Default::default()
    };
    s.mailbox.add_event(one).unwrap();
    s.mailbox.add_event(two).unwrap();
    (s, shown, hidden)
}

fn with(extra: Value) -> Value {
    json!({"from": "2026-11-04", "to": "2026-11-04", "calendars": extra})
}

fn titles(v: &Value) -> Vec<String> {
    v["events"].as_array().unwrap().iter().map(|e| e["title"].as_str().unwrap().to_string()).collect()
}

#[test]
fn without_calendars_only_the_shown_ones_are_listed() {
    let (mut s, _, _) = session();
    let r = s.run("calendar.list", &json!({"from": "2026-11-04", "to": "2026-11-04"})).unwrap();
    assert!(titles(&r).contains(&"Shown one".to_string()));
    assert!(!titles(&r).contains(&"Hidden two".to_string()));
}

#[test]
fn a_named_calendar_is_listed_shown_or_not_and_only_it() {
    let (mut s, shown, hidden) = session();
    assert_eq!(titles(&s.run("calendar.list", &with(json!([hidden]))).unwrap()), ["Hidden two"]);
    let only = titles(&s.run("calendar.list", &with(json!([shown]))).unwrap());
    assert!(only.contains(&"Shown one".to_string()) && !only.contains(&"Hidden two".to_string()));
    let both = titles(&s.run("calendar.list", &with(json!([shown, hidden, hidden]))).unwrap());
    assert_eq!(both.iter().filter(|t| *t == "Hidden two").count(), 1);
}

#[test]
fn each_event_says_its_calendar_uid_and_marks() {
    let (mut s, shown, hidden) = session();
    let r = s.run("calendar.list", &with(json!([shown, hidden]))).unwrap();
    let ev = |t: &str| r["events"].as_array().unwrap().iter().find(|e| e["title"] == t).unwrap().clone();
    let two = ev("Hidden two");
    assert_eq!((&two["calendar"], &two["uid"]), (&json!(hidden), &json!("two@example.org")));
    assert_eq!((&two["private"], &two["cancelled"], &two["response"]), (&json!(true), &json!(true), &json!("tentative")));
    let one = ev("Shown one");
    assert_eq!((&one["calendar"], &one["private"], &one["cancelled"], &one["response"]), (&json!(shown), &json!(false), &json!(false), &Value::Null));
}

#[test]
fn a_calendars_list_that_is_not_one_is_refused_never_the_calendars_shown() {
    let (mut s, shown, _) = session();
    let many: Vec<u64> = (0..65).map(|_| shown).collect();
    for bad in [
        json!(null),
        json!([]),
        json!(shown),
        json!("1"),
        json!([shown.to_string()]),
        json!([0]),
        json!([1.5]),
        json!([-1]),
        json!([null]),
        json!([9999]),
        json!(many),
    ] {
        let r = s.run("calendar.list", &with(bad.clone()));
        assert!(r.is_err(), "{bad} was taken: {r:?}");
    }
}
