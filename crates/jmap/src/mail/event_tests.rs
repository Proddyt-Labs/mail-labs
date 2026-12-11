// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A JSCalendar event and a JMAP calendar read for MailCraft (#1072): times in a zone, floating and whole
//! days, people and their answers, reminders, and whatever a server sends read without a panic.

use mailcraft_model::{Address, Response, Rgb, Rights, ShowAs};
use mailcraft_time::{Date, DateTime, Zone};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::event::{Reading, calendar, color, duration, earliest_alert, is_in, local_date_time, read, signed_duration, utc_date_time};
use crate::connection::tests::any_json;

const ME: &str = "ada@example.org";

fn reading() -> Reading<'static> {
    Reading { floating: Zone::UTC, email: ME, own: true, defaults: (Some(15), Some(720)) }
}

fn at(y: i32, m: u8, d: u8, h: u8, min: u8) -> i64 {
    DateTime::new(Date::new(y, m, d).unwrap(), h, min, 0).unwrap().to_timestamp(0)
}

/// A meeting as another program wrote it, with what MailCraft doesn't read beside what it does.
fn meeting() -> Value {
    json!({
        "@type": "Event", "id": "E1", "uid": "urn:uuid:meet", "calendarIds": {"K1": true, "K2": false},
        "title": "Planning", "description": "Bring the figures.", "descriptionContentType": "text/plain; charset=utf-8",
        "start": "2026-03-30T09:00:00", "duration": "PT1H30M", "timeZone": "Europe/Berlin",
        "locations": {"b": {"name": "Room B"}, "a": {"name": "Room A"}, "0": {"description": "no name"}},
        "virtualLocations": {"v": {"uri": "https://meet.example.org/x"}},
        "participants": {
            "p1": {"name": "Bo Park", "email": "bo@example.org", "roles": {"owner": true}, "participationStatus": "accepted"},
            "p2": {"name": "Ada", "sendTo": {"imip": "MAILTO:ada@example.org?subject=x"}, "roles": {"attendee": true}, "participationStatus": "tentative"},
            "p3": {"name": "Cy", "email": "cy@example.org", "roles": {"attendee": true, "optional": true}, "participationStatus": "declined"},
        },
        "isOrigin": false, "freeBusyStatus": "busy", "privacy": "private", "status": "confirmed",
        "alerts": {"a1": {"trigger": {"@type": "OffsetTrigger", "offset": "-PT10M"}}, "a2": {"trigger": {"offset": "-PT1H", "relativeTo": "start"}},
                   "a3": {"trigger": {"offset": "PT5M", "relativeTo": "end"}}, "a4": {"trigger": {"@type": "AbsoluteTrigger", "when": "2026-03-30T00:00:00Z"}}},
        "keywords": {"Work": true, "Old": false}, "updated": "2026-03-01T12:00:00Z",
    })
}

#[test]
fn a_meeting_is_read_in_its_own_zone_with_its_people_and_their_answers() {
    let e = read(&meeting(), "E1", &reading()).unwrap();
    // 09:00 in Berlin on the first Monday of summer time is 07:00 UTC.
    assert_eq!((e.start, e.end), (at(2026, 3, 30, 7, 0), at(2026, 3, 30, 8, 30)));
    assert_eq!((e.start_zone.as_str(), e.all_day), ("Europe/Berlin", false));
    assert_eq!((e.id.as_str(), e.uid.as_str(), e.title.as_str()), ("E1", "urn:uuid:meet", "Planning"));
    assert_eq!((e.location.as_str(), e.description.as_str()), ("Room A", "Bring the figures."));
    assert_eq!(e.organizer, Some(Address::new("Bo Park", "bo@example.org")));
    let people: Vec<(&str, bool, Response)> = e.attendees.iter().map(|a| (a.address.email.as_str(), a.optional, a.response)).collect();
    assert_eq!(people, vec![("ada@example.org", false, Response::Tentative), ("cy@example.org", true, Response::Declined)]);
    assert_eq!(e.response, Response::Tentative, "the account's own answer");
    assert_eq!(e.is_organizer, Some(false));
    assert!(e.private && !e.cancelled);
    assert_eq!(e.show_as, ShowAs::Busy);
    assert_eq!(e.reminder_minutes, Some(60), "the earliest before the start");
    assert_eq!(e.categories, vec!["Work".to_string()]);
    assert_eq!(e.modified, at(2026, 3, 1, 12, 0));
    assert!(is_in(&meeting(), "K1") && !is_in(&meeting(), "K2"));
}

/// An occurrence of an expanded series keeps when the series has it (`recurrenceId`, RFC 8984
/// §4.3.1), by the zone it is written in: `recurrenceIdTimeZone`, else the event's `timeZone`, else
/// floating as `start`; a whole day by its day. An event that is no occurrence has none.
#[test]
fn an_occurrence_keeps_when_its_series_has_it_in_the_zone_it_is_written_in() {
    let original = |change: &dyn Fn(&mut Value)| {
        let mut e = meeting();
        e["start"] = json!("2026-03-31T16:00:00");
        e["recurrenceId"] = json!("2026-03-31T15:00:00");
        change(&mut e);
        read(&e, "E1", &reading()).unwrap().original
    };
    // 15:00 in Berlin, summer time: 13:00 UTC.
    assert_eq!(original(&|_| {}), Some(at(2026, 3, 31, 13, 0)));
    assert_eq!(original(&|e| e["recurrenceIdTimeZone"] = json!("America/New_York")), Some(at(2026, 3, 31, 19, 0)));
    assert_eq!(original(&|e| e["recurrenceIdTimeZone"] = json!("Nowhere/Else")), Some(at(2026, 3, 31, 13, 0)), "a zone nobody knows: the event's");
    assert_eq!(original(&|e| e["timeZone"] = Value::Null), Some(at(2026, 3, 31, 15, 0)), "floating");
    assert_eq!(original(&|e| e["showWithoutTime"] = json!(true)), Some(at(2026, 3, 31, 0, 0)), "a whole day");
    assert_eq!(original(&|e| e["recurrenceId"] = json!("31 March")), None);
    assert_eq!(read(&meeting(), "E1", &reading()).unwrap().original, None);
}

/// The same meeting as a server of draft-35 writes it (JSCalendar as revised): the people by their
/// `calendarAddress`, the organizer by the event's `organizerCalendarAddress`, `role` and `isOwner`.
#[test]
fn a_meeting_of_draft_35_is_read_by_its_calendar_addresses() {
    let mut e = meeting();
    e["participants"] = json!({
        "p1": {"name": "Bo Park", "calendarAddress": "mailto:bo@example.org", "participationStatus": "accepted"},
        "p2": {"name": "Ada", "calendarAddress": "mailto:ada@example.org", "participationStatus": "tentative"},
        "p3": {"name": "Cy", "calendarAddress": "mailto:cy@example.org", "role": "optional", "participationStatus": "declined"},
        "p4": {"name": "Room 4", "calendarAddress": "urn:uuid:room-4", "kind": "location"},
    });
    e["organizerCalendarAddress"] = json!("mailto:bo@example.org");
    let read_as = |value: &Value| read(value, "E1", &reading()).unwrap();
    let got = read_as(&e);
    assert_eq!(got.organizer, Some(Address::new("Bo Park", "bo@example.org")), "the participant it names, with its name");
    let people: Vec<(&str, bool, Response)> = got.attendees.iter().map(|a| (a.address.email.as_str(), a.optional, a.response)).collect();
    assert_eq!(people, vec![("ada@example.org", false, Response::Tentative), ("cy@example.org", true, Response::Declined)]);
    assert_eq!(got.response, Response::Tentative, "the account's own answer");

    // Answers taken in at an address of the server's own: the owner of the event organizes it.
    e["organizerCalendarAddress"] = json!("mailto:3e87-1b18@itip.example.org");
    e["participants"]["p1"]["isOwner"] = json!(true);
    assert_eq!(read_as(&e).organizer, Some(Address::new("Bo Park", "bo@example.org")));
    // Nobody that owns it: the address itself.
    e["participants"]["p1"]["isOwner"] = json!(false);
    assert_eq!(read_as(&e).organizer, Some(Address::new("", "3e87-1b18@itip.example.org")));
    // A server from before: `replyTo`, when there is no `organizerCalendarAddress`.
    e.as_object_mut().unwrap().remove("organizerCalendarAddress");
    e["replyTo"] = json!({"imip": "mailto:bo@example.org"});
    assert_eq!(read_as(&e).organizer.map(|o| o.email), Some("bo@example.org".to_string()));
}

/// An alert the server mails is not the device's to show (draft-35 §6); one that says nothing of
/// how is shown.
#[test]
fn an_alert_the_server_mails_is_no_reminder_here() {
    let alerts = json!({
        "mail": {"action": "email", "trigger": {"offset": "-P1D"}},
        "show": {"action": "display", "trigger": {"offset": "-PT30M"}},
        "plain": {"trigger": {"offset": "-PT10M"}},
        "other": {"action": "x-example-call", "trigger": {"offset": "-PT2H"}},
    });
    assert_eq!(earliest_alert(Some(&alerts)), Some(30));
    assert_eq!(earliest_alert(Some(&json!({"mail": {"action": "email", "trigger": {"offset": "-PT15M"}}}))), None);
    assert_eq!(earliest_alert(Some(&json!({"plain": {"trigger": {"offset": "-PT15M"}}}))), Some(15));
}

#[test]
fn an_event_is_in_the_calendars_set_to_true_however_many_it_names() {
    let mut many: serde_json::Map<String, Value> = (0..1_000).map(|n| (format!("K{n:04}"), json!(n % 2 == 0))).collect();
    many.insert("Kx".into(), json!("true"));
    let event = json!({"id": "E", "calendarIds": many});
    // Past the first entries of the map too, and only those set to true.
    assert!(is_in(&event, "K0000") && is_in(&event, "K0998") && !is_in(&event, "K0999"));
    assert!(!is_in(&event, "Kx") && !is_in(&event, "K9999"));
    assert!(!is_in(&json!({"id": "E", "calendarIds": ["K1"]}), "K1"));
}

#[test]
fn whole_days_floating_events_and_what_the_calendar_reminds_of() {
    let day = json!({"id": "D", "start": "2026-12-24T00:00:00", "duration": "P2D", "showWithoutTime": true, "timeZone": "America/New_York",
        "useDefaultAlerts": true, "freeBusyStatus": "free"});
    let e = read(&day, "D", &reading()).unwrap();
    assert!(e.all_day && e.start_zone.is_empty());
    assert_eq!((e.start, e.end), (at(2026, 12, 24, 0, 0), at(2026, 12, 26, 0, 0)), "the days it names, as midnights in UTC");
    assert_eq!((e.reminder_minutes, e.show_as), (Some(720), ShowAs::Free));
    // A whole day without a duration is one day.
    let one = read(&json!({"start": "2026-12-24T00:00:00", "showWithoutTime": true}), "D", &reading()).unwrap();
    assert_eq!(one.end - one.start, 86_400);

    // No zone: read in the zone the request names.
    let floating = json!({"start": "2026-07-01T09:00:00", "duration": "PT1H", "useDefaultAlerts": true});
    let berlin = Reading { floating: Zone::named("Europe/Berlin").unwrap(), ..reading() };
    let e = read(&floating, "F", &berlin).unwrap();
    assert_eq!((e.start, e.end - e.start, e.start_zone.as_str()), (at(2026, 7, 1, 7, 0), 3_600, ""));
    assert_eq!(e.reminder_minutes, Some(15));
    // A zone nobody knows: as a floating one.
    let odd = read(&json!({"start": "2026-07-01T09:00:00", "timeZone": "Mars/Olympus"}), "F", &berlin).unwrap();
    assert_eq!(odd.start, at(2026, 7, 1, 7, 0));
}

#[test]
fn a_cancelled_or_tentative_event_an_html_text_and_no_start() {
    let e = read(
        &json!({"start": "2026-01-01T10:00:00", "status": "cancelled", "description": "<b>x</b>", "descriptionContentType": "text/html"}),
        "C",
        &reading(),
    )
    .unwrap();
    assert!(e.cancelled && e.description.is_empty());
    let t = read(&json!({"start": "2026-01-01T10:00:00", "status": "tentative"}), "T", &reading()).unwrap();
    assert_eq!(t.show_as, ShowAs::Tentative);
    assert!(read(&json!({"title": "no start"}), "N", &reading()).is_none());
    assert!(read(&json!({"start": "2026-02-30T10:00:00"}), "N", &reading()).is_none());
    // The organizer from `replyTo`, and an event in a shared calendar says nothing of who organizes it.
    let r = json!({"start": "2026-01-01T10:00:00", "replyTo": {"imip": "mailto:bo@example.org"}, "isOrigin": true,
        "participants": {"x": {"email": ME, "participationStatus": "accepted"}}});
    let e = read(&r, "R", &Reading { own: false, ..reading() }).unwrap();
    assert_eq!((e.organizer.map(|o| o.email), e.response, e.is_organizer), (Some("bo@example.org".to_string()), Response::Accepted, None));
}

#[test]
fn a_calendar_of_the_list_is_read_only_and_says_its_rights() {
    let l = calendar(
        &json!({"id": "K1", "name": "Work", "color": "#0a8", "sortOrder": 3, "isDefault": true, "isSubscribed": true,
            "myRights": {"mayReadItems": true, "mayWriteAll": true},
            "defaultAlertsWithTime": {"x": {"trigger": {"offset": "-PT30M"}}}}),
        None,
    )
    .unwrap();
    assert_eq!((l.id.as_str(), l.sort, l.default, l.subscribed, l.may_read), ("K1", 3, true, Some(true), true));
    assert_eq!((l.calendar.rights, l.calendar.color, l.defaults), (Rights::Read, Some(Rgb(0, 0xAA, 0x88)), (Some(30), None)));
    let hidden = calendar(&json!({"id": "K2", "myRights": {"mayReadItems": false}}), None).unwrap();
    assert!(!hidden.may_read);
    assert!(calendar(&json!({"id": "not an id!", "name": "x"}), None).is_none());
    assert_eq!(color("red"), None);
    assert_eq!(color("#FFAA00"), Some(Rgb(255, 170, 0)));
}

#[test]
fn durations_and_date_times_are_read_as_rfc_8984_writes_them() {
    assert_eq!(duration("P1W"), Some((7, 0)));
    assert_eq!(duration("P1DT2H3M4S"), Some((1, 7_384)));
    assert_eq!(duration("PT0S"), Some((0, 0)));
    assert_eq!(signed_duration("-PT15M"), Some((0, -900)));
    assert_eq!(duration("PT1.5S"), Some((0, 1)), "a fraction of a second is left out");
    assert_eq!(duration("PT1H0.250S"), Some((0, 3_600)));
    for bad in ["", "P", "PT", "1D", "P1", "PT1D", "P1H", "-P1D", "P99999999999999999999D", "P1DX", "PT1.S", "PT.5S", "PT1.5M", "PT1.5", "PT1.2.3S"] {
        assert_eq!(duration(bad), None, "{bad}");
    }
    assert_eq!(local_date_time("2026-01-02T03:04:05.250").map(|d| (d.hour, d.minute, d.second)), Some((3, 4, 5)));
    assert_eq!(local_date_time("2026-01-02 03:04:05"), None);
    assert_eq!(local_date_time("2026-01-02T03:04:05Z"), None);
    assert_eq!(utc_date_time("2026-01-02T00:00:00Z"), Some(at(2026, 1, 2, 0, 0)));
    assert_eq!(earliest_alert(Some(&json!({"a": {"trigger": {"offset": "PT5M"}}}))), None, "after the start reminds of nothing");
}

proptest! {
    #[test]
    fn whatever_a_server_sends_reads_without_panicking(value in any_json(), text in "\\PC{0,40}") {
        let _ = read(&value, "X", &reading());
        let _ = calendar(&value, None);
        let _ = is_in(&value, &text);
        let _ = earliest_alert(Some(&value));
        let _ = signed_duration(&text);
        let _ = local_date_time(&text);
        let _ = utc_date_time(&text);
        let _ = color(&text);
    }

    #[test]
    fn an_event_never_ends_before_it_starts(day in 1u8..=28, hour in 0u8..24, days in 0i64..40, secs in 0i64..200_000, whole in any::<bool>()) {
        let e = json!({"start": format!("2026-05-{day:02}T{hour:02}:00:00"), "duration": format!("P{days}DT{secs}S"),
            "timeZone": "Europe/London", "showWithoutTime": whole});
        let read = read(&e, "X", &reading()).unwrap();
        prop_assert!(read.end >= read.start);
        if whole {
            prop_assert_eq!(read.start.rem_euclid(86_400), 0);
            prop_assert!(read.end > read.start);
        }
    }
}
