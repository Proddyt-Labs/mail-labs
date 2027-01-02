// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The times in an agent's question are read as they will be: by this computer's clock, or by the
//! clock the question names. `view.timeZone` asks nothing, so an agent can
//! show the calendar in another zone, ask for a meeting there, and put the zone back.

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use mailcraft_model::zoned::instant_of;
use mailcraft_model::{AccountKind, Calendar, Id, OAuth, OAuthProvider, Origin};
use mailcraft_time::{Date, Timestamp, Zone, parse_iso};
use serde_json::{Value, json};

use super::bind::{Reach, Shown};
use super::*;
use crate::Session;

/// 2026-10-14T16:00:00Z: noon in New York.
const NOW: i64 = 1_791_993_600;

fn zone(name: &str) -> Zone {
    Zone::named(name).unwrap()
}

/// The sample mailbox on a computer in New York, whose zone the calendar follows.
fn new_york() -> Session {
    let mut s = Session::in_zone(crate::sample::mailbox(NOW, -240), NOW, zone("America/New_York"));
    s.settle_zone();
    s
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The calendar shown in `zone`, as an agent does it: nothing is asked.
fn show_in(s: &mut Session, zone: Value) {
    let params = json!({ "zone": zone });
    assert_eq!(check(s, "view.timeZone", &params, &[]), Verdict::Run);
    run(s, "view.timeZone", params);
}

/// What the owner is asked about `id` with `params`.
fn question(s: &Session, id: &str, params: &Value) -> String {
    match check(s, id, params, &[]) {
        Verdict::Ask(_, what) => what,
        other => panic!("{id} {params}: {other:?}"),
    }
}

fn meeting(start: &str) -> Value {
    json!({"title": "Planning", "start": start, "end": "2026-10-16T10:00", "attendees": "maya@lumen.example", "send": true})
}

/// An account that signs in with Microsoft, whose automatic replies were read.
fn microsoft(s: &mut Session) -> Id {
    let account = run(s, "account.add", json!({"email": "ada@example.org", "kind": "microsoft"}))["id"].as_u64().unwrap();
    let setting = json!({
        "status": "disabled",
        "scheduledStartDateTime": {"dateTime": "2026-10-20T13:00:00", "timeZone": "UTC"},
        "scheduledEndDateTime": {"dateTime": "2026-10-27T13:00:00", "timeZone": "UTC"},
    });
    run(s, "sync.applyAutomaticReplies", json!({"account": account, "setting": setting}));
    account
}

/// The first account's categories are kept in step with Outlook, where a new name is made too: the
/// account, and a calendar of it.
fn synced(s: &mut Session) -> (Id, Id) {
    let account = s.mailbox.accounts[0].id;
    s.mailbox.accounts[0].kind = AccountKind::Microsoft;
    s.mailbox.accounts[0].oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
    let red = mailcraft_model::Category { name: "Red category".into(), color: mailcraft_model::outlook_colors::OUTLOOK_COLORS[0] };
    let email = s.mailbox.accounts[0].email.clone();
    let download = mailcraft_model::remote::CategoriesDownload { account, email, categories: vec![red], complete: true };
    run(s, "sync.applyCategories", json!({ "download": download }));
    run(s, "sync.categoryWrites", json!({"account": account, "allowed": true}));
    let calendar = s.mailbox.alloc_id();
    let origin = Origin { account, id: "c1".into(), ..Default::default() };
    s.mailbox.calendars.push(Calendar { id: calendar, name: "Work".into(), visible: true, origin, ..Default::default() });
    (account, calendar)
}

/// An appointment of an hour from `start`, by the calendar's clock.
fn appointment(s: &mut Session, title: &str, start: &str, more: Value) -> Id {
    let mut params = json!({"title": title, "start": start});
    params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    run(s, "calendar.new", params)["id"].as_u64().unwrap()
}

/// The steps of the report: the owner said yes to 9:00 and the invitation went out for 20:00 of
/// the day before.
#[test]
fn a_meeting_asked_for_by_another_clock_is_asked_about_by_that_clock() {
    let mut s = new_york();
    show_in(&mut s, json!("Asia/Tokyo"));
    let params = meeting("2026-10-16T09:00");
    assert_eq!(
        question(&s, "calendar.newMeeting", &params),
        "New Meeting: the new event \u{201c}Planning\u{201d} at 2026-10-16T09:00 by the clock in Asia/Tokyo, and write to 1 person (maya@lumen.example); it goes into the calendar \u{201c}Calendar\u{201d} (id 9, on this computer); with end \u{201c}2026-10-16T10:00 by the clock in Asia/Tokyo\u{201d}"
    );
    let id = run(&mut s, "calendar.newMeeting", params)["id"].as_u64().unwrap();
    show_in(&mut s, Value::Null);
    assert_eq!(s.mailbox.event(id).unwrap().start.iso(), "2026-10-15T20:00:00");
}

#[test]
fn a_time_by_this_computers_clock_is_said_as_it_was() {
    let mut s = new_york();
    let params = meeting("2026-10-16T09:00");
    let says = "New Meeting: the new event \u{201c}Planning\u{201d} at 2026-10-16T09:00, and write to 1 person (maya@lumen.example); it goes into the calendar \u{201c}Calendar\u{201d} (id 9, on this computer); with end \u{201c}2026-10-16T10:00\u{201d}";
    assert_eq!(question(&s, "calendar.newMeeting", &params), says);
    // The same zone chosen by name, and the same named with the time while the calendar is elsewhere.
    show_in(&mut s, json!("America/New_York"));
    assert_eq!(question(&s, "calendar.newMeeting", &params), says);
    show_in(&mut s, json!("Asia/Tokyo"));
    let mut named = params.clone();
    named["startZone"] = json!("America/New_York");
    assert_eq!(question(&s, "calendar.newMeeting", &named), format!("{says}, startZone \u{201c}America/New_York\u{201d}"));
}

/// The instant the owner reads in `what`: by the clock it names, else by the computer's. A time
/// that clock shows twice says which.
fn read(s: &Session, what: &str) -> Timestamp {
    let at = what.split_once("\u{201d} at ").unwrap().1.split_once(", and write to ").unwrap().0;
    let (at, by) = at.split_once(" by the clock in ").map_or((at, s.system_zone()), |(at, name)| (at, zone(name)));
    let (time, which) = match at.split_once(" (") {
        Some((time, "before the clocks go back)")) => (time, Some(false)),
        Some((time, "after the clocks go back)")) => (time, Some(true)),
        Some(_) => panic!("{what}"),
        None => (at, None),
    };
    let (wall, offset) = parse_iso(time).unwrap();
    assert_eq!(offset, None, "{what}");
    let offsets = |at: Timestamp| by.offset_at(at);
    let twice = instant_of(wall, false, &offsets) != instant_of(wall, true, &offsets);
    assert_eq!(which.is_some(), twice, "{what}");
    instant_of(wall, which == Some(true), &offsets)
}

/// Whatever the zones and however the time is written, the owner reads the instant the event
/// starts at.
#[test]
fn a_new_events_time_is_read_as_the_time_it_starts() {
    let starts = [
        "2026-10-16T09:00",
        "2026-10-16 09:00:30",
        "2026-10-16T09:00:00.250",
        "2026-10-16",
        // An offset is no part of the time a command takes.
        "2026-10-16T09:00Z",
        "2026-10-16T09:00+09:00",
        "2026-10-16T09:00:00-0400",
        // Shown twice in New York; shown twice in London; never shown in New York.
        "2026-11-01T01:30",
        "2026-10-25T01:30",
        "2027-03-14T02:30",
    ];
    let mut asked = 0;
    let zones = ["Asia/Tokyo", "Europe/London", "America/New_York", "UTC+05:30", "UTC", "Etc/GMT-5"];
    for shown in std::iter::once(Value::Null).chain(zones.map(Value::from)) {
        for named in [None, Some(Value::Null), Some(json!("Asia/Tokyo")), Some(json!("America/New_York")), Some(json!("W. Europe Standard Time"))] {
            for start in starts {
                let mut s = new_york();
                show_in(&mut s, shown.clone());
                let mut params = meeting(start);
                // (Longer than the hour skipped, which the usual half hour isn't.)
                params["end"] = if start.contains("T02:30") { json!("2027-03-14T05:00") } else { Value::Null };
                if let Some(zone) = &named {
                    params["startZone"] = zone.clone();
                }
                for id in ["calendar.new", "calendar.newMeeting"] {
                    let what = question(&s, id, &params);
                    let said = read(&s, &what);
                    let event = run(&mut s, id, params.clone())["id"].as_u64().unwrap();
                    let starts = s.mailbox.event(event).unwrap().instants(&|at| s.offset_at(at)).0;
                    assert_eq!(said, starts, "calendar in {shown}, startZone {named:?}, {start}: {what}");
                    asked += 1;
                }
            }
        }
    }
    assert_eq!(asked, 7 * 5 * 10 * 2);
}

/// With no start in the call, the event gets one all the same: by the day in view, which an agent
/// changes unasked, and by the clock of the calendar. The question says it.
#[test]
fn a_new_event_without_a_start_is_asked_about_with_the_one_it_gets() {
    let mut s = new_york();
    let params = json!({"title": "Planning", "attendees": "maya@lumen.example", "send": true});
    let what = question(&s, "calendar.newMeeting", &params);
    assert!(what.contains("\u{201d} at 2026-10-14T12:30, and write to"), "{what}");
    // The question asked, the half hour passes: the meeting would start at another time.
    let shown = Shown::new(&s, "calendar.newMeeting", &params, &what).unwrap();
    s.clock.now = Some(NOW + 1_799);
    assert_eq!(shown.check(&s, "calendar.newMeeting", &params), Ok(Reach::All));
    s.clock.now = Some(NOW + 1_800);
    assert!(shown.check(&s, "calendar.newMeeting", &params).is_err());

    for shown in [Value::Null, json!("Asia/Tokyo")] {
        for named in [Value::Null, json!("Europe/London")] {
            for start in [None, Some(Value::Null), Some(json!("")), Some(json!("  "))] {
                let mut s = new_york();
                show_in(&mut s, shown.clone());
                s.view.date = s.view.date.add_days(3);
                let mut params = params.clone();
                params["startZone"] = named.clone();
                if let Some(start) = &start {
                    params["start"] = start.clone();
                }
                let what = question(&s, "calendar.newMeeting", &params);
                let said = read(&s, &what);
                let event = run(&mut s, "calendar.newMeeting", params)["id"].as_u64().unwrap();
                let starts = s.mailbox.event(event).unwrap().instants(&|at| s.offset_at(at)).0;
                assert_eq!(said, starts, "calendar in {shown}, startZone {named}, {start:?}: {what}");
            }
        }
    }
    // Also where the call is shown as it came, and of a whole day the day.
    show_in(&mut s, json!("Asia/Tokyo"));
    s.view.date = Date::parse_iso("2026-10-20").unwrap();
    let contact = s.mailbox.contacts.values().find(|c| c.address().is_some()).unwrap().id;
    let mut with = json!({"id": contact, "title": "Planning", "send": true});
    let what = question(&s, "people.meeting", &with);
    assert!(what.contains("\u{201d} at 2026-10-20T08:00 by the clock in Asia/Tokyo"), "{what}");
    // (The hour is by the clock of the zone named with it, said by the calendar's.)
    with["startZone"] = json!("Europe/London");
    let what = question(&s, "people.meeting", &with);
    assert!(what.contains("\u{201d} at 2026-10-20T16:00 by the clock in Asia/Tokyo"), "{what}");
    with["allDay"] = json!(true);
    let what = question(&s, "people.meeting", &with);
    assert!(what.contains("\u{201d} at 2026-10-20, and write to"), "{what}");
}

/// `Etc/GMT-5` is five hours east of UTC, and `EST` keeps the winter's hour in summer: read as
/// they are written they are other clocks, so the offset is said.
#[test]
fn a_zone_whose_name_misleads_is_said_by_its_offset() {
    for (name, said) in
        [("Etc/GMT-5", "UTC+05:00"), ("Etc/GMT+4", "UTC-04:00"), ("Dateline Standard Time", "UTC-12:00"), ("EST", "UTC-05:00"), ("HST", "UTC-10:00")]
    {
        let mut s = new_york();
        let mut named = meeting("2026-12-16T09:00");
        named["startZone"] = json!(name);
        let what = question(&s, "calendar.newMeeting", &named);
        assert!(what.contains(&format!("\u{201d} at 2026-12-16T09:00 by the clock in {said}, and write to")), "{name}: {what}");
        show_in(&mut s, json!(name));
        // (The zone the call named is shown as it came beside that.)
        let beside = format!(", startZone \u{201c}{name}\u{201d}");
        assert!(what.ends_with(&beside), "{name}: {what}");
        assert_eq!(format!("{}{beside}", question(&s, "calendar.newMeeting", &meeting("2026-12-16T09:00"))), what);
    }
}

#[test]
fn a_whole_day_is_by_no_clock() {
    let mut s = new_york();
    show_in(&mut s, json!("Asia/Tokyo"));
    for start in ["2026-10-16", "2026-10-16T23:00-05:00"] {
        let mut params = meeting(start);
        params["allDay"] = json!(true);
        params["startZone"] = json!("Europe/London");
        let what = question(&s, "calendar.newMeeting", &params);
        assert!(what.contains("\u{201d} at 2026-10-16, and write to"), "{what}");
    }
}

/// What a time's text says beside the time the command takes from it is never shown.
#[test]
fn an_agent_names_no_clock_of_its_own() {
    let mut s = new_york();
    show_in(&mut s, json!("Asia/Tokyo"));
    for start in ["2026-10-16T09:00. in New York", "2026-10-16T09:00:00.0 New York time", "2026-10-16T09:00:00:00 "] {
        let mut params = meeting(start);
        params.as_object_mut().unwrap().remove("end");
        let what = question(&s, "calendar.newMeeting", &params);
        assert!(what.contains("\u{201d} at 2026-10-16T09:00 by the clock in Asia/Tokyo, and write to"), "{start}: {what}");
        let contact = s.mailbox.contacts.values().find(|c| c.address().is_some()).unwrap().id;
        params["id"] = json!(contact);
        let what = question(&s, "people.meeting", &params);
        assert!(what.contains("\u{201d} at 2026-10-16T09:00 by the clock in Asia/Tokyo") && !what.contains("New York"), "{start}: {what}");
    }
    // No time at all, and a zone that is none: the command refuses it, and no clock is named.
    let mut params = meeting("soon by the clock in New York");
    params.as_object_mut().unwrap().remove("end");
    let what = question(&s, "calendar.newMeeting", &params);
    assert!(!what.contains("Asia/Tokyo") && what.contains("at \u{201c}soon by the clock in New York\u{201d}"), "{what}");
    assert!(s.run("calendar.newMeeting", &params).is_err());
    params = meeting("2026-10-16T09:00");
    params["startZone"] = json!("New York");
    let _ = question(&s, "calendar.newMeeting", &params);
    assert!(s.run("calendar.newMeeting", &params).is_err());
}

/// Times at the ends of what can be kept: said, and nothing breaks.
#[test]
fn a_time_at_the_end_of_the_years_is_asked_about() {
    let mut s = new_york();
    let message = *s.mailbox.messages.keys().next().unwrap();
    for zone in [Value::Null, json!("Asia/Tokyo"), json!("UTC-12:00")] {
        show_in(&mut s, zone);
        for start in ["0001-01-01T00:00", "9999-12-31T23:59:59", "2026-10-16T24:00", "2026-13-40"] {
            let what = question(&s, "calendar.newMeeting", &meeting(start));
            assert!(what.contains("\u{201d} at ") && !what.contains("clocks go back"), "{what}");
        }
        for at in [i64::MIN, -1, 0, i64::MAX] {
            let what = question(&s, "mail.setSendTime", &json!({"id": message, "at": at}));
            assert!(what.contains(" go not before ") && !what.contains("clocks go back"), "{what}");
        }
    }
}

/// The questions that show the call as it came say its times as the command takes them.
#[test]
fn a_call_shown_as_it_came_says_its_times_by_their_clock() {
    let mut s = new_york();
    let contact = s.mailbox.contacts.values().find(|c| c.address().is_some()).unwrap().id;
    let with = json!({"id": contact, "title": "Planning", "start": "2026-10-16T09:00", "end": "2026-10-16T10:00", "send": true});
    let own = question(&s, "people.meeting", &with);
    assert!(own.contains("\u{201d} at 2026-10-16T09:00, and") && own.contains("end \u{201c}2026-10-16T10:00\u{201d}"), "{own}");
    show_in(&mut s, json!("Asia/Tokyo"));
    let what = question(&s, "people.meeting", &with);
    assert!(what.contains("\u{201d} at 2026-10-16T09:00 by the clock in Asia/Tokyo"), "{what}");
    assert!(what.contains("end \u{201c}2026-10-16T10:00 by the clock in Asia/Tokyo\u{201d}"), "{what}");
    // Each by the zone named for it; the end follows the start's.
    let mut zoned = with.clone();
    zoned["startZone"] = json!("Europe/London");
    let what = question(&s, "people.meeting", &zoned);
    assert!(what.contains("end \u{201c}2026-10-16T10:00 by the clock in Europe/London\u{201d}"), "{what}");
    zoned["endZone"] = json!("America/New_York");
    let what = question(&s, "people.meeting", &zoned);
    assert!(what.contains("\u{201d} at 2026-10-16T09:00 by the clock in Europe/London"), "{what}");
    assert!(what.contains("end \u{201c}2026-10-16T10:00\u{201d}"), "{what}");

    // A category that is made in Outlook too is asked about without `send`.
    let mut s = new_york();
    let (account, calendar) = synced(&mut s);
    let made = json!({"title": "Planning", "calendar": calendar, "start": "2026-10-16T09:00Z", "categories": ["Travel"]});
    let what = question(&s, "calendar.new", &made);
    assert!(what.contains(r#""start":"2026-10-16T09:00""#), "{what}");
    show_in(&mut s, json!("Asia/Tokyo"));
    let what = question(&s, "calendar.new", &made);
    assert!(what.contains(r#""start":"2026-10-16T09:00 by the clock in Asia/Tokyo""#), "{what}");
    // An event with a zone of its own: a start beside an `endZone` is by the event's zone.
    let event = appointment(
        &mut s,
        "Review",
        "2026-10-16T09:00",
        json!({"calendar": calendar, "startZone": "Europe/London", "recurrence": {"freq": "weekly"}}),
    );
    let mut change = json!({"id": event, "start": "2026-10-16T11:00", "categories": ["Travel"]});
    let what = question(&s, "calendar.edit", &change);
    assert!(what.contains(r#""start":"2026-10-16T11:00 by the clock in Asia/Tokyo""#), "{what}");
    change["endZone"] = json!("Europe/London");
    let what = question(&s, "calendar.edit", &change);
    assert!(what.contains(r#""start":"2026-10-16T11:00 by the clock in Europe/London""#), "{what}");
    // The day of an occurrence is the one it starts on by the calendar's clock.
    let one = json!({"id": event, "occurrence": "2026-10-23", "title": "Review again", "categories": ["Travel"]});
    let what = question(&s, "calendar.edit", &one);
    assert!(what.contains(r#""occurrence":"2026-10-23 by the clock in Asia/Tokyo""#), "{what}");
    run(&mut s, "calendar.edit", change);
    assert_eq!(s.mailbox.event(event).unwrap().start.iso(), "2026-10-16T19:00:00");
    let days = appointment(&mut s, "Fair", "2026-10-16", json!({"calendar": calendar, "allDay": true, "recurrence": {"freq": "weekly"}}));
    let one = json!({"id": days, "occurrence": "2026-10-23", "title": "Fair again", "categories": ["Fairs"]});
    let what = question(&s, "calendar.edit", &one);
    assert!(what.contains(r#""occurrence":"2026-10-23""#), "{what}");

    // A to-do in a list shared with other people; its days are by no clock.
    let task = *s.mailbox.tasks.keys().next().unwrap();
    s.mailbox.shared_task_lists.insert(account, ["L1".to_string()].into());
    let t = s.mailbox.task_mut(task).unwrap();
    (t.origin.account, t.origin.id, t.list) = (account, "t1".to_string(), "L1".to_string());
    let edit = json!({"id": task, "due": "2026-10-20", "start": "2026-10-19", "reminder": "2026-10-20T09:00"});
    let what = question(&s, "tasks.edit", &edit);
    assert!(what.contains(r#""reminder":"2026-10-20T09:00 by the clock in Asia/Tokyo""#), "{what}");
    assert!(what.contains(r#""due":"2026-10-20""#) && what.contains(r#""start":"2026-10-19""#), "{what}");
    show_in(&mut s, Value::Null);
    let what = question(&s, "tasks.edit", &edit);
    assert!(what.contains(&edit.to_string()), "{what}");
}

#[test]
fn the_items_and_the_place_of_a_paste_and_a_delete_are_by_a_named_clock() {
    let mut s = new_york();
    let late = appointment(&mut s, "Late call", "2026-10-15T22:00", json!({}));
    let daily = appointment(&mut s, "Standup", "2026-10-15T21:00", json!({"recurrence": {"freq": "daily"}}));
    let day = appointment(&mut s, "Holiday", "2026-10-19", json!({"allDay": true}));
    let paste = |items: Value, start: &str| json!({"items": items, "start": start, "send": true});
    let one = paste(json!([{"id": late}]), "2026-12-02T09:00");
    let here = question(&s, "calendar.paste", &one);
    assert!(here.starts_with("copy \u{201c}Late call\u{201d} on 2026-10-15 at \u{201c}2026-12-02T09:00\u{201d} in calendar "), "{here}");
    assert!(question(&s, "calendar.delete", &json!({"id": daily, "occurrence": "2026-10-20"})).contains("\u{201d} on 2026-10-20 from the calendar"));

    show_in(&mut s, json!("Asia/Tokyo"));
    let there = question(&s, "calendar.paste", &one);
    assert!(
        there.starts_with(
            "copy \u{201c}Late call\u{201d} on 2026-10-16 by the clock in Asia/Tokyo at \u{201c}2026-12-02T09:00\u{201d} by the clock in Asia/Tokyo, in calendar "
        ),
        "{there}"
    );
    let offset = question(&s, "calendar.paste", &paste(json!([{"id": late}]), "2026-12-02T09:00-05:00"));
    assert_eq!(offset, there);
    // Whole days are by no clock.
    let whole = question(&s, "calendar.paste", &paste(json!([{"id": day}]), "2026-12-02"));
    assert!(whole.starts_with("copy \u{201c}Holiday\u{201d} on 2026-10-19 at \u{201c}2026-12-02\u{201d} in calendar "), "{whole}");
    // Several: the clock is named once.
    let several = question(&s, "calendar.delete", &json!({"items": [{"id": late}, {"id": day}, {"id": daily, "day": "2026-10-21"}]}));
    assert!(
        several.starts_with(
            "delete 3 appointments (days by the clock in Asia/Tokyo): \u{201c}Late call\u{201d} on 2026-10-16, \u{201c}Holiday\u{201d} on 2026-10-19, \u{201c}Standup\u{201d} on 2026-10-21 from the calendar"
        ),
        "{several}"
    );
    // One day of a series the older way, by its `id`; and all of it, which names no day.
    let one = question(&s, "calendar.delete", &json!({"id": daily, "occurrence": "2026-10-21"}));
    assert!(one.starts_with("delete \u{201c}Standup\u{201d} on 2026-10-21 by the clock in Asia/Tokyo from the calendar"), "{one}");
    let all = question(&s, "calendar.delete", &json!({"id": daily, "scope": "series"}));
    assert!(!all.contains("clock"), "{all}");
}

/// A series that repeats by the clock of its own zone is some nights on another day here than the
/// one it counts by: the question gives the day the calendar shows.
#[test]
fn a_day_of_a_series_is_the_one_the_calendar_shows() {
    for (shown, at, by) in [(json!("Asia/Tokyo"), "2026-10-15T15:30", " by the clock in Asia/Tokyo"), (Value::Null, "2026-10-15T04:30", "")] {
        let mut s = new_york();
        show_in(&mut s, shown);
        let late = appointment(&mut s, "Late", at, json!({"startZone": "Europe/London", "recurrence": {"freq": "daily"}}));
        // Shown at half past midnight on the 27th, and counted as the 26th.
        let day = json!([{"id": late, "day": "2026-10-26"}]);
        let named = format!("\u{201c}Late\u{201d} on 2026-10-27{by}");
        let old = question(&s, "calendar.delete", &json!({"id": late, "occurrence": "2026-10-27"}));
        assert!(old.starts_with(&format!("delete {named} from the calendar")), "{old}");
        assert_eq!(question(&s, "calendar.delete", &json!({ "items": day })), old);
        let cut = question(&s, "calendar.paste", &json!({"items": day, "start": "2026-12-02T09:00", "cut": true}));
        assert!(cut.starts_with(&format!("move {named} at ")), "{cut}");
        run(&mut s, "calendar.delete", json!({ "items": day }));
        let event = s.mailbox.event(late).unwrap();
        let left = event.occurrences_in(Date::parse_iso("2026-10-26").unwrap(), Date::parse_iso("2026-10-28").unwrap(), &|at| s.offset_at(at));
        assert!(left.iter().all(|o| o.start.date.iso() != "2026-10-27") && !left.is_empty(), "{left:?}");
    }
}

#[test]
fn a_send_time_is_said_by_a_named_clock_and_of_an_hour_shown_twice_which() {
    let mut s = new_york();
    let compose = run(&mut s, "mail.new", json!({"to": "maya@lumen.example", "subject": "Planning"}))["compose"].clone();
    let message = *s.mailbox.messages.keys().next().unwrap();
    // 2026-10-16T00:00:00Z.
    let at = 1_792_108_800;
    let later = |at: i64| json!({"compose": compose, "at": at});
    let waiting = |at: i64| json!({"id": message, "at": at});
    assert!(question(&s, "compose.sendLater", &later(at)).contains(", not before 2026-10-15 20:00"));
    assert!(question(&s, "mail.setSendTime", &waiting(at)).ends_with(" go not before 2026-10-15 20:00"));
    // The hour New York's clocks show twice, on 1 November: 05:30Z and 06:30Z.
    let first = 1_793_511_000;
    assert!(question(&s, "compose.sendLater", &later(first)).contains(", not before 2026-11-01 01:30 (before the clocks go back)"));
    assert!(question(&s, "mail.setSendTime", &waiting(first + 3_600)).ends_with(" go not before 2026-11-01 01:30 (after the clocks go back)"));
    show_in(&mut s, json!("Asia/Tokyo"));
    let what = question(&s, "compose.sendLater", &later(at));
    assert!(what.contains(", not before 2026-10-16 09:00 by the clock in Asia/Tokyo"), "{what}");
    assert!(question(&s, "mail.setSendTime", &waiting(at)).ends_with(" go not before 2026-10-16 09:00 by the clock in Asia/Tokyo"));
    // No time of the clock is named with none.
    assert!(question(&s, "mail.setSendTime", &json!({"id": message, "at": null})).ends_with(" go not before the next Send/Receive"));
}

#[test]
fn the_days_of_automatic_replies_are_by_a_named_clock() {
    let mut s = new_york();
    let account = microsoft(&mut s);
    let params = json!({"account": account, "status": "scheduled", "start": "2026-10-16T09:00", "end": "2026-10-20T09:00Z"});
    let what = question(&s, "account.setAutomaticReplies", &params);
    assert!(what.contains(" on the owner's behalf from 2026-10-16T09:00 to 2026-10-20T09:00"), "{what}");
    show_in(&mut s, json!("Asia/Tokyo"));
    let what = question(&s, "account.setAutomaticReplies", &params);
    assert!(what.contains(" on the owner's behalf from 2026-10-16T09:00 to 2026-10-20T09:00 by the clock in Asia/Tokyo"), "{what}");
    let change = run(&mut s, "account.setAutomaticReplies", params)["change"].clone();
    assert_eq!(change["scheduledStartDateTime"]["dateTime"], "2026-10-16T00:00:00");
    // A range left out is the one the server has, and is said.
    let what = question(&s, "account.setAutomaticReplies", &json!({"account": account, "status": "scheduled"}));
    assert!(what.contains(" on the owner's behalf from 2026-10-20T22:00 to 2026-10-27T22:00 by the clock in Asia/Tokyo"), "{what}");
    // Without a range none is.
    let what = question(&s, "account.setAutomaticReplies", &json!({"account": account, "status": "alwaysEnabled"}));
    assert!(what.contains(" on the owner's behalf, internal:"), "{what}");
}

/// The command takes a status however it is spelled, so the question reads it the same way.
#[test]
fn the_status_of_automatic_replies_is_read_as_the_command_reads_it() {
    let mut s = new_york();
    let account = microsoft(&mut s);
    show_in(&mut s, json!("Asia/Tokyo"));
    let asked = |s: &Session, status: &str| {
        question(
            s,
            "account.setAutomaticReplies",
            &json!({"account": account, "status": status, "start": "2026-10-16T09:00", "end": "2026-10-20T09:00"}),
        )
    };
    let (range, off) = (asked(&s, "scheduled"), asked(&s, "disabled"));
    assert!(range.contains(" from 2026-10-16T09:00 to 2026-10-20T09:00 by the clock in Asia/Tokyo"), "{range}");
    assert!(off.starts_with("turn off the automatic replies of "), "{off}");
    for status in ["Scheduled", "SCHEDULED", " scheduled "] {
        assert_eq!(asked(&s, status), range);
        run(
            &mut s,
            "account.setAutomaticReplies",
            json!({"account": account, "status": status, "start": "2026-10-16T09:00", "end": "2026-10-20T09:00"}),
        );
    }
    assert_eq!(asked(&s, "Disabled"), off);
}

#[test]
fn the_days_a_rule_reads_are_by_the_calendars_clock() {
    let mut s = new_york();
    let rule = json!({"name": "Old news", "conditions": [{"type": "receivedBetween", "value": {"to": "2026-01-01"}}, {"type": "subjectContains", "value": "news"}],
        "actions": [{"type": "markRead"}]});
    assert!(question(&s, "rules.add", &rule).contains("when received on or before 2026-01-01 and "));
    show_in(&mut s, json!("Asia/Tokyo"));
    let what = question(&s, "rules.add", &rule);
    // (The rule goes by the calendar's zone, whichever that is when it runs.)
    assert!(what.contains("when received on or before 2026-01-01 by the calendar's clock (now in Asia/Tokyo) and "), "{what}");
}

/// Every question that gives a time by the calendar's clock, or by one the call names.
fn timed(s: &mut Session) -> Vec<(&'static str, Value)> {
    let account = microsoft(s);
    let contact = s.mailbox.contacts.values().find(|c| c.address().is_some()).unwrap().id;
    let message = *s.mailbox.messages.keys().next().unwrap();
    let event = appointment(s, "Late call", "2026-10-15T22:00", json!({}));
    let daily = appointment(s, "Standup", "2026-10-15T21:00", json!({"recurrence": {"freq": "daily"}}));
    let mut zoned = meeting("2026-10-16T09:00");
    zoned["startZone"] = json!("Asia/Tokyo");
    // (Nothing is selected: a series in focus is let go of when the zone changes, which alone
    // would take the yes back.)
    (s.sel.event, s.sel.event_day) = (None, None);
    vec![
        ("calendar.newMeeting", meeting("2026-10-16T09:00")),
        ("calendar.newMeeting", zoned),
        ("calendar.new", json!({"title": "Lunch", "start": "2026-10-16T12:00", "send": true})),
        ("people.meeting", json!({"id": contact, "title": "Lunch", "start": "2026-10-16T12:00", "send": true})),
        ("calendar.edit", json!({"id": event, "start": "2026-10-16T12:00", "send": true})),
        ("calendar.move", json!({"id": event, "start": "2026-10-16T12:00", "send": true})),
        ("calendar.paste", json!({"items": [{"id": event}], "start": "2026-12-02T09:00", "send": true})),
        ("calendar.delete", json!({"id": daily, "occurrence": "2026-10-20"})),
        ("calendar.delete", json!({"items": [{"id": event}, {"id": daily, "day": "2026-10-20"}]})),
        ("mail.setSendTime", json!({"id": message, "at": 1_792_108_800})),
        ("account.setAutomaticReplies", json!({"account": account, "status": "scheduled", "start": "2026-10-16T09:00", "end": "2026-10-20T09:00"})),
        (
            "rules.add",
            json!({"name": "Old", "conditions": [{"type": "receivedBetween", "value": {"to": "2026-01-01"}}], "actions": [{"type": "markRead"}]}),
        ),
    ]
}

/// A change of the zones while a question is up, by its name.
type Move = (&'static str, fn(&mut Session));

/// The yes is to the times of the question, by the zones it was asked by: with the calendar's or
/// the computer's changed since, nothing runs, whether the question's words would change or not.
#[test]
fn a_yes_holds_only_by_the_zones_the_question_was_asked_by() {
    let moves: [Move; 4] = [
        ("the calendar shown in another zone", |s| run(s, "view.timeZone", json!({"zone": "Asia/Tokyo"})).as_object().map(|_| ()).unwrap()),
        // Another name for the hours New York keeps in October.
        ("the calendar shown in Toronto", |s| run(s, "view.timeZone", json!({"zone": "America/Toronto"})).as_object().map(|_| ()).unwrap()),
        ("the computer carried away, not followed yet", |s| s.clock.zone = Zone::named("America/Los_Angeles")),
        ("the computer carried away, and followed", |s| {
            s.clock.zone = Zone::named("America/Los_Angeles");
            s.settle_zone();
        }),
    ];
    let rows = timed(&mut new_york()).len();
    for row in 0..rows {
        for (name, change) in moves {
            let mut s = new_york();
            let (id, params) = timed(&mut s).swap_remove(row);
            let shown = Shown::new(&s, id, &params, &question(&s, id, &params)).unwrap();
            assert_eq!(shown.check(&s, id, &params), Ok(Reach::All), "{id} {params}");
            change(&mut s);
            let why = shown.check(&s, id, &params).expect_err(&format!("{id} {params}: {name}"));
            assert!(why.contains("nothing was done. Ask the owner again"), "{why}");
            assert!(why.contains("time zone"), "{id} {params}, {name}: {why}");
        }
    }
    // And with the calendar kept in a zone of its own, the computer's still counts: the question
    // names a clock, or doesn't, for the zone the computer was in.
    let mut s = new_york();
    show_in(&mut s, json!("Asia/Tokyo"));
    let params = meeting("2026-10-16T09:00");
    let shown = Shown::new(&s, "calendar.newMeeting", &params, &question(&s, "calendar.newMeeting", &params)).unwrap();
    s.clock.zone = Zone::named("Europe/London");
    assert!(shown.check(&s, "calendar.newMeeting", &params).is_err());
    // Put back as it was, it is the zone the owner was asked by again.
    s.clock.zone = Zone::named("America/New_York");
    assert_eq!(shown.check(&s, "calendar.newMeeting", &params), Ok(Reach::All));
}

/// An appointment open in a window is read by the new clock there, at the moment it was: a yes to
/// save it is for the same, also of whole days, whichever zone the calendar is then shown in.
#[test]
fn a_yes_to_save_a_window_holds_in_another_zone() {
    let mut s = new_york();
    let params = json!({"do": "save", "attendees": ["maya@lumen.example"]});
    let shown = Shown::new(&s, "ui.eventWindow", &params, &question(&s, "ui.eventWindow", &params)).unwrap();
    show_in(&mut s, json!("Asia/Tokyo"));
    assert_eq!(shown.check(&s, "ui.eventWindow", &params), Ok(Reach::All));
}

/// A computer whose zone has no name is held to its hours: at the times the call gives, which may
/// change where the hour now doesn't.
#[test]
fn a_yes_holds_only_by_the_hours_of_a_zone_without_a_name() {
    // Now and at the meeting; from December on.
    let (now, winter) = (Arc::new(AtomicI32::new(-240)), Arc::new(AtomicI32::new(-300)));
    let mut s = Session::in_zone(crate::sample::mailbox(NOW, -240), NOW, Zone::LOCAL);
    s.fallback_offset = Some(Arc::new({
        let (now, winter) = (now.clone(), winter.clone());
        move |at| if at < 1_796_000_000 { now.load(Ordering::Relaxed) } else { winter.load(Ordering::Relaxed) }
    }));
    let (soon, later) = (meeting("2026-10-16T09:00"), json!({"title": "Planning", "start": "2026-12-16T09:00", "send": true}));
    let ask = |s: &Session, params: &Value| {
        let what = question(s, "calendar.new", params);
        assert!(!what.contains("clock"), "{what}");
        Shown::new(s, "calendar.new", params, &what).unwrap()
    };
    let (a, b) = (ask(&s, &soon), ask(&s, &later));
    assert_eq!((a.check(&s, "calendar.new", &soon), b.check(&s, "calendar.new", &later)), (Ok(Reach::All), Ok(Reach::All)));
    // Carried to where the clocks don't change: the same hour now, another in December.
    winter.store(-240, Ordering::Relaxed);
    assert_eq!(a.check(&s, "calendar.new", &soon), Ok(Reach::All));
    assert!(b.check(&s, "calendar.new", &later).is_err());
    winter.store(-300, Ordering::Relaxed);
    now.store(60, Ordering::Relaxed);
    assert!(a.check(&s, "calendar.new", &soon).is_err());
    // The one in December is still at the moment it was.
    assert_eq!(b.check(&s, "calendar.new", &later), Ok(Reach::All));
}

/// `view.timeZone` still asks nothing (the question that gives the time names the zone).
#[test]
fn showing_the_calendar_in_another_zone_asks_nothing() {
    let s = new_york();
    for zone in [json!("Asia/Tokyo"), Value::Null] {
        assert_eq!(check(&s, "view.timeZone", &json!({ "zone": zone }), &[]), Verdict::Run);
    }
}
