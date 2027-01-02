// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A series that came from a calendar document counts its days as RFC 5545 does. What is changed of
//! it here, by a form or a program that knows nothing of that, leaves it on the same days.

use mailcraft_model::Id;
use mailcraft_time::{Date, DateTime, Timestamp};
use serde_json::{Value, json};

use crate::Session;

fn d(y: i32, m: u8, day: u8) -> Date {
    Date::new(y, m, day).unwrap()
}

fn session() -> Session {
    let now: Timestamp = DateTime::at_midnight(d(2026, 12, 1)).to_timestamp(0);
    Session::at(crate::sample::mailbox(now, 0), now, 0)
}

/// The series of a document with these lines, in the mailbox.
fn series(s: &mut Session, start: &str, rule: &str) -> Id {
    let text =
        format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:rent@example.org\nSUMMARY:Rent\nDTSTART:{start}\nRRULE:{rule}\nEND:VEVENT\nEND:VCALENDAR\n");
    let mut event = mailcraft_ical::parse(&text, &|_| 0).events.remove(0);
    (event.id, event.calendar) = (900_001, s.mailbox.calendars[0].id);
    s.mailbox.events.insert(event.id, event.into());
    900_001
}

fn days(s: &Session, id: Id) -> Vec<String> {
    let all = s.mailbox.event(id).unwrap().occurrences_in(d(2027, 1, 1), d(2027, 12, 31), &|_| 0);
    all.into_iter().map(|o| o.start.date.iso()).collect()
}

#[test]
fn a_changed_detail_leaves_a_series_on_its_days() {
    let cases: [(&str, &str, Value, &[&str]); 3] = [
        (
            "20270131T090000",
            "FREQ=MONTHLY;COUNT=3",
            json!({"freq": "monthly", "interval": 1, "count": 3}),
            &["2027-01-31", "2027-03-31", "2027-05-31"],
        ),
        (
            "20270105T090000",
            "FREQ=WEEKLY;INTERVAL=2;COUNT=3;BYDAY=TU,SU;WKST=SU",
            json!({"freq": "weekly", "interval": 2, "byDay": ["tue", "sun"], "count": 3}),
            &["2027-01-05", "2027-01-17", "2027-01-19"],
        ),
        (
            "20270105T090000",
            "FREQ=WEEKLY;COUNT=3;BYDAY=MO",
            json!({"freq": "weekly", "interval": 1, "byDay": ["mon"], "count": 3}),
            &["2027-01-05", "2027-01-11", "2027-01-18"],
        ),
    ];
    for (start, rule, as_the_form_says, on) in cases {
        let mut s = session();
        let id = series(&mut s, start, rule);
        assert_eq!(days(&s, id), on, "{rule}");
        s.run("calendar.edit", &json!({"id": id, "title": "Rent, new", "location": "Bank", "recurrence": as_the_form_says})).unwrap();
        assert_eq!(days(&s, id), on, "{rule}: as the form says it");
        // As it is saved with the mailbox, too.
        let saved = serde_json::to_string(s.mailbox.event(id).unwrap()).unwrap();
        let back: mailcraft_model::Event = serde_json::from_str(&saved).unwrap();
        assert_eq!(&back, s.mailbox.event(id).unwrap(), "{saved}");
    }
}

#[test]
fn how_a_series_counts_its_days_can_be_said() {
    let mut s = session();
    let id = series(&mut s, "20270131T090000", "FREQ=MONTHLY;COUNT=3");
    let last_days = ["2027-01-31", "2027-02-28", "2027-03-31"];
    s.run("calendar.edit", &json!({"id": id, "recurrence": {"freq": "monthly", "count": 3, "skipShortMonths": false}})).unwrap();
    assert_eq!(days(&s, id), last_days);
    // A series made here has the last days, unless it is said otherwise.
    let made = |s: &mut Session, rule: Value| {
        s.run("calendar.new", &json!({"title": "Rent", "start": "2027-01-31T09:00", "recurrence": rule})).unwrap()["id"].as_u64().unwrap()
    };
    let id = made(&mut s, json!({"freq": "monthly", "count": 3}));
    assert_eq!(days(&s, id), last_days);
    let id = made(&mut s, json!({"freq": "monthly", "count": 3, "skipShortMonths": true}));
    assert_eq!(days(&s, id), ["2027-01-31", "2027-03-31", "2027-05-31"]);
    // 2027-01-31 is a Sunday: with weeks from Sunday, the Tuesday after it is in its week.
    let weekly = |start: &str| json!({"freq": "weekly", "interval": 2, "byDay": ["sun", "tue"], "count": 3, "weekStart": start});
    let id = made(&mut s, weekly("sun"));
    assert_eq!(days(&s, id), ["2027-01-31", "2027-02-02", "2027-02-14"]);
    let id = made(&mut s, weekly("mon"));
    assert_eq!(days(&s, id), ["2027-01-31", "2027-02-09", "2027-02-14"]);
    let id = made(&mut s, json!({"freq": "weekly", "byDay": ["mon"], "count": 2, "startCounts": true}));
    assert_eq!(days(&s, id), ["2027-01-31", "2027-02-01"]);
    assert!(s.run("calendar.edit", &json!({"id": id, "recurrence": weekly("noday")})).is_err());
}

/// A part of a series' days is one until the owner says other days: no server is given it as the
/// series.
#[test]
fn a_series_kept_in_part_stays_so_until_it_is_given_other_days() {
    let mut s = session();
    let id = series(&mut s, "20270101T090000", "FREQ=MONTHLY;BYMONTHDAY=1,15");
    let rule = |s: &Session| s.mailbox.event(id).unwrap().recurrence.clone().unwrap();
    let first = d(2027, 1, 1);
    s.run("calendar.edit", &json!({"id": id, "title": "Rent, new", "recurrence": {"freq": "monthly", "interval": 1}})).unwrap();
    assert!(rule(&s).partly && !rule(&s).as_outlook_counts(first));
    s.run("calendar.edit", &json!({"id": id, "recurrence": {"freq": "monthly", "interval": 2}})).unwrap();
    assert!(!rule(&s).partly && rule(&s).as_outlook_counts(first));
}

/// An opened file says which of its events aren't on all their days, and in which way.
#[test]
fn an_opened_file_says_what_of_it_cannot_be_kept() {
    let mut s = session();
    let event = |title: &str, rule: &str| {
        format!("BEGIN:VEVENT\nUID:{title}@example.org\nSUMMARY:{title}\nDTSTART:20270101T090000\nRRULE:{rule}\nEND:VEVENT\n")
    };
    let events = [
        event("Rent", "FREQ=MONTHLY;BYMONTHDAY=1,15"),
        event("Tax", "FREQ=YEARLY;BYYEARDAY=1,100"),
        event("Club", "FREQ=WEEKLY"),
        event("", "FREQ=HOURLY"),
    ];
    let said = crate::io::import(&mut s, "home.ics", format!("BEGIN:VCALENDAR\n{}END:VCALENDAR\n", events.concat()).as_bytes(), None).unwrap();
    let lines = [
        "Tax, (No title): shown on the first day only. How it repeats can't be kept.",
        "Rent: shown on some of its days only. How it repeats can't be kept.",
    ];
    assert_eq!((said["events"].as_u64(), said["messages"].clone()), (Some(4), json!(lines)));
}
