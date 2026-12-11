// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars read over JMAP (#1072, draft-ietf-jmap-calendars-35), against the stand-in and against
//! servers that answer anything: the list and what is left out of it, a shared person's calendars,
//! repeating events as their occurrences, a stretch asked for in parts, a list that moves while it is
//! read, a busy server, hostile answers. Every person and event is invented.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use mailcraft_model::remote::{CalendarsDownload, EventsDownload};
use mailcraft_model::sync::{JmapCalendarsRequest, JmapMailRequest, JmapMailResult};
use mailcraft_model::{CalendarOwner, Rights};
use mailcraft_time::{Date, DateTime, Zone};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::calendars::{CAPABILITY_CALENDARS, MAX_ACCOUNTS, MAX_BYTES, MAX_PARTS, MAX_SPLITS, parts, size, window};
use super::changes_tests::{Answer, Fake, ME, api_reply, asks, json_reply, last, run_fake, run_over, run_stand_in};
use crate::connection::tests::any_json;
use crate::standin::{ACCOUNT, SESSION, StandIn, TOKEN};
use crate::{CAPABILITY_CORE as CORE, CAPABILITY_MAIL as MAIL, Method};

const ZOE: &str = "zoe@example.org";

fn at(y: i32, m: u8, d: u8, h: u8) -> i64 {
    DateTime::new(Date::new(y, m, d).unwrap(), h, 0, 0).unwrap().to_timestamp(0)
}

/// October to December 2026.
fn stretch() -> JmapCalendarsRequest {
    JmapCalendarsRequest { from: at(2026, 10, 1, 0), to: at(2027, 1, 1, 0), zone: "UTC".into() }
}

fn ask(calendars: JmapCalendarsRequest) -> JmapMailRequest {
    JmapMailRequest { calendars: Some(calendars), ..asks(SESSION) }
}

fn event(title: &str, start: &str, calendars: &[&str]) -> Value {
    let ids: serde_json::Map<String, Value> = calendars.iter().map(|c| ((*c).to_string(), json!(true))).collect();
    json!({"@type": "Event", "uid": format!("urn:uuid:{title}"), "title": title, "start": start, "duration": "PT1H",
        "timeZone": "Etc/UTC", "calendarIds": ids})
}

/// A stand-in with an Inbox and calendars: the account's own Work (default) and Home, one not subscribed
/// to, one the user may not read, and Zoe's, shared. Their ids, in that order.
fn served() -> (StandIn, [String; 5]) {
    let stand_in = StandIn::new();
    let ids = stand_in.with(|d| {
        d.mailbox("Inbox", None, Some("inbox"));
        d.calendars.on = true;
        d.calendars.shared = Some(("A2".into(), ZOE.into()));
        let home = d.calendars.calendar(ACCOUNT, "Home", false);
        let work = d.calendars.calendar(ACCOUNT, "Work", true);
        let quiet = d.calendars.calendar(ACCOUNT, "Holidays", false);
        let hidden = d.calendars.calendar(ACCOUNT, "Hidden", false);
        let zoes = d.calendars.calendar("A2", "Zoe's", true);
        for c in d.calendars.calendars.iter_mut() {
            c.subscribed = c.id != quiet;
            c.may_read = c.id != hidden;
            if c.id == work {
                c.color = Some("#336699".into());
            }
        }
        [work, home, quiet, hidden, zoes]
    });
    (stand_in, ids)
}

fn list(pieces: &[JmapMailResult]) -> CalendarsDownload {
    pieces.iter().find_map(|p| p.calendar_list.clone()).expect("a list of calendars")
}

fn events(pieces: &[JmapMailResult]) -> Vec<EventsDownload> {
    pieces.iter().flat_map(|p| p.calendar_events.iter().cloned()).collect()
}

/// Every download of events, among them one of the account's main calendar (the run names it ""):
/// what is said of all of them is then not said of none.
fn all_events(pieces: &[JmapMailResult]) -> Vec<EventsDownload> {
    let got = events(pieces);
    of(&got, "");
    got
}

fn titles(d: &EventsDownload) -> BTreeSet<String> {
    d.events.iter().map(|e| e.title.clone()).collect()
}

fn of<'a>(downloads: &'a [EventsDownload], calendar: &str) -> &'a EventsDownload {
    downloads.iter().find(|d| d.calendar == calendar).unwrap_or_else(|| panic!("no {calendar}: {downloads:?}"))
}

#[test]
fn the_calendars_come_read_only_with_the_shared_ones_and_repeating_events_as_occurrences() {
    let (stand_in, [work, home, quiet, hidden, zoes]) = served();
    stand_in.with(|d| {
        d.calendars.event(ACCOUNT, event("Standup", "2026-10-05T09:00:00", &[&work]));
        let mut weekly = event("Swim", "2026-11-02T18:00:00", &[&home]);
        weekly["recurrenceRule"] = json!({"@type": "RecurrenceRule", "frequency": "weekly", "count": 3});
        d.calendars.event(ACCOUNT, weekly);
        d.calendars.event(ACCOUNT, event("Both", "2026-10-06T09:00:00", &[&home, &work]));
        d.calendars.event(ACCOUNT, event("Off", "2026-10-07T09:00:00", &[&quiet]));
        d.calendars.event(ACCOUNT, event("Secret", "2026-10-08T09:00:00", &[&hidden]));
        d.calendars.event(ACCOUNT, event("Last year", "2025-10-08T09:00:00", &[&work]));
        d.calendars.event("A2", event("Zoe's trip", "2026-12-01T08:00:00", &[&zoes]));
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    let end = last(&pieces);
    assert!(end.errors.is_empty() && end.whole && end.calendars_read, "{end:?}");

    let listed = list(&pieces);
    assert!(listed.complete && listed.account == 3 && listed.email == ME);
    let shown: Vec<(&str, &str, bool)> = listed.calendars.iter().map(|c| (c.id.as_str(), c.name.as_str(), c.main)).collect();
    let zoe_id = format!("A2/{zoes}");
    assert_eq!(shown, vec![(work.as_str(), "Work", true), (home.as_str(), "Home", false), (zoe_id.as_str(), "Zoe's", false)]);
    assert!(listed.calendars.iter().all(|c| c.rights == Rights::Read), "read only, whatever the server's rights");
    assert_eq!(listed.calendars[0].color, Some(mailcraft_model::Rgb(0x33, 0x66, 0x99)));
    assert_eq!(listed.calendars[2].owner, Some(CalendarOwner { address: ZOE.into(), name: ZOE.into() }));

    let got = events(&pieces);
    assert_eq!(got.len(), 3, "{got:?}");
    let main = of(&got, "");
    assert_eq!(titles(main), ["Standup".to_string(), "Both".to_string()].into(), "an event in two calendars is in the first");
    assert!(main.complete && main.has_categories && (main.from, main.to) == (stretch().from, stretch().to));
    let swims: Vec<(&str, i64)> = of(&got, &home).events.iter().map(|e| (e.id.as_str(), e.start)).collect();
    assert_eq!(swims.len(), 3, "each occurrence an event of its own: {swims:?}");
    assert_eq!(swims[1].1 - swims[0].1, 7 * 86_400);
    assert!(of(&got, &home).events.iter().all(|e| e.kind == mailcraft_model::remote::RemoteEventKind::Single && e.series.is_empty()));
    assert_eq!(BTreeSet::from_iter(swims.iter().map(|s| s.0)).len(), 3);
    let shared = of(&got, &zoe_id);
    assert_eq!(titles(shared), ["Zoe's trip".to_string()].into());
    assert!(shared.events[0].id.starts_with("A2/"), "an event of another account is known by that account too");
    // Nothing is written.
    assert!(stand_in.calls().iter().all(|c| !c.ends_with("/set")));
}

#[test]
fn the_account_s_own_meetings_say_whether_it_organizes_them() {
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        let mut meeting = event("Planning", "2026-10-09T09:00:00", &[&work]);
        meeting["isOrigin"] = json!(true);
        meeting["participants"] = json!({
            "a": {"@type": "Participant", "email": ME, "roles": {"owner": true, "attendee": true}, "participationStatus": "accepted"},
            "b": {"@type": "Participant", "email": ZOE, "roles": {"attendee": true}, "participationStatus": "needs-action"},
        });
        d.calendars.event(ACCOUNT, meeting);
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    let main = of(&events(&pieces), "").clone();
    let planning = main.events.iter().find(|e| e.title == "Planning").expect("the meeting");
    assert_eq!(planning.is_organizer, Some(true), "isOrigin is asked for, and read");
    assert_eq!(planning.response, mailcraft_model::Response::Accepted);
}

#[test]
fn an_account_with_no_calendar_of_its_own_shows_the_shared_ones() {
    let stand_in = StandIn::new();
    let zoes = stand_in.with(|d| {
        d.mailbox("Inbox", None, Some("inbox"));
        d.calendars.on = true;
        d.calendars.shared = Some(("A2".into(), ZOE.into()));
        let zoes = d.calendars.calendar("A2", "Zoe's", true);
        let other = d.calendars.calendar("A2", "Zoe's travel", false);
        d.calendars.event("A2", event("Zoe's trip", "2026-12-01T08:00:00", &[&zoes]));
        d.calendars.event("A2", event("Flight", "2026-12-02T08:00:00", &[&other]));
        zoes
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let listed = list(&pieces);
    let shown: Vec<(&str, bool)> = listed.calendars.iter().map(|c| (c.id.as_str(), c.main)).collect();
    let zoe_id = format!("A2/{zoes}");
    assert_eq!(shown.first(), Some(&(zoe_id.as_str(), true)), "the first shared one is the main one: {shown:?}");
    assert_eq!(shown.iter().filter(|c| c.1).count(), 1);
    assert_eq!(listed.calendars[0].owner, Some(CalendarOwner { address: ZOE.into(), name: ZOE.into() }));
    let got = events(&pieces);
    assert_eq!(titles(of(&got, "")), ["Zoe's trip".to_string()].into(), "its events are the main one's");
    assert_eq!(got.len(), 2);

    // More calendars of its own than the cap, all but the last not subscribed to: those are left out
    // before the cap, and the last is its main one.
    let most = mailcraft_model::remote::MAX_REMOTE_CALENDARS;
    stand_in.with(|d| {
        for n in 0..=most {
            let id = d.calendars.calendar(ACCOUNT, &format!("Quiet {n}"), false);
            if n < most {
                d.calendars.calendars.iter_mut().filter(|c| c.id == id).for_each(|c| c.subscribed = false);
            }
        }
    });
    let listed = list(&run_stand_in(&stand_in, &ask(stretch())));
    let shown: Vec<(&str, bool)> = listed.calendars.iter().map(|c| (c.name.as_str(), c.main)).collect();
    assert!(listed.complete, "{shown:?}");
    assert_eq!(shown, vec![("Quiet 100", true), ("Zoe's", false), ("Zoe's travel", false)]);

    // More to show than the cap: as many as it allows, its own first, and the list is not complete.
    stand_in.with(|d| d.calendars.calendars.iter_mut().for_each(|c| c.subscribed = true));
    let listed = list(&run_stand_in(&stand_in, &ask(stretch())));
    assert!(!listed.complete && listed.calendars.len() == most, "{}", listed.calendars.len());
    assert!(listed.calendars[0].main && listed.calendars.iter().all(|c| c.owner.is_none()));
}

#[test]
fn no_calendar_at_all_takes_the_main_one_s_events_away() {
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        d.calendars.event(ACCOUNT, event("Standup", "2026-10-05T09:00:00", &[&work]));
        d.calendars.calendars.iter_mut().for_each(|c| c.subscribed = false);
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let listed = list(&pieces);
    assert!(listed.complete && listed.calendars.is_empty(), "{listed:?}");
    // The main calendar's events, none of them, and all of them: what it had in the stretch goes.
    let got = events(&pieces);
    assert_eq!(got.len(), 1, "{got:?}");
    let main = of(&got, "");
    assert!(main.complete && main.events.is_empty() && (main.from, main.to) == (stretch().from, stretch().to), "{main:?}");

    // A list that could not be read whole says nothing of the main calendar's events.
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "not an id!"}]})),
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    assert!(!list(&pieces).complete && events(&pieces).is_empty(), "{:?}", events(&pieces));
}

#[test]
fn a_server_without_calendars_is_asked_nothing_and_no_request_leaves_them_alone() {
    let stand_in = StandIn::new();
    stand_in.with(|d| d.mailbox("Inbox", None, Some("inbox")));
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    assert!(pieces.iter().all(|p| p.calendar_list.is_none()) && last(&pieces).errors.is_empty());
    assert!(last(&pieces).calendars_read, "not asked again for a while");
    assert!(stand_in.calls().iter().all(|c| !c.starts_with("Calendar")));

    let (stand_in, _) = served();
    let pieces = run_stand_in(&stand_in, &asks(SESSION));
    assert!(pieces.iter().all(|p| p.calendar_list.is_none()) && !last(&pieces).calendars_read);
    assert!(stand_in.calls().iter().all(|c| !c.starts_with("Calendar")));
}

#[test]
fn a_server_that_expands_a_short_stretch_is_asked_in_parts() {
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        d.calendars.longest = Some(31);
        // Across the end of the first part: read once.
        let mut long = event("Overnight", "2026-10-31T22:00:00", &[&work]);
        long["duration"] = json!("PT6H");
        d.calendars.event(ACCOUNT, long);
        d.calendars.event(ACCOUNT, event("December", "2026-12-20T09:00:00", &[&work]));
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let queries = stand_in.calls().iter().filter(|c| *c == "CalendarEvent/query").count();
    assert!(queries >= 3 * 2, "three parts for each account: {queries}");
    let main = of(&events(&pieces), "").clone();
    assert!(main.complete);
    assert_eq!(main.events.iter().filter(|e| e.title == "Overnight").count(), 1);
    assert_eq!(titles(&main), ["Overnight".to_string(), "December".to_string()].into());

    assert_eq!(parts(0, 10, None), (vec![(0, 10)], true));
    assert_eq!(parts(10, 0, None), (vec![], true));
    let (many, all) = parts(0, 3_600 * (MAX_PARTS as i64 + 5), Some(3_600));
    assert_eq!((many.len(), all), (MAX_PARTS, false), "so many parts at the most");
    // A server that expands half an hour at once is asked for half an hour, not more.
    assert_eq!(parts(0, 5_400, Some(1_800)), (vec![(0, 1_800), (1_800, 3_600), (3_600, 5_400)], true));
    let (_, pieces, all) = window(at(2026, 10, 1, 0), at(2026, 10, 1, 2), Zone::UTC, Some(1_800));
    // (Two hours, and fourteen more at either end: see `cover`.)
    assert_eq!((pieces.len(), all), (60, true), "{pieces:?}");
    assert!(pieces.iter().all(|(a, b)| civil(b) - civil(a) == 1_800), "{pieces:?}");
}

#[test]
fn a_stretch_too_long_for_the_server_is_a_line_and_the_list_still_comes() {
    // A server that says it expands a long stretch, and then won't.
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => Answer::Error("expandDurationTooLarge", "too long".into()),
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    let end = last(&pieces);
    assert!(!end.whole && end.errors.iter().any(|e| e.starts_with("Couldn't read the calendars")), "{end:?}");
    assert!(list(&pieces).complete && list(&pieces).calendars[0].main);
    assert!(all_events(&pieces).iter().all(|d| !d.complete), "nothing is taken as gone");

    // The stand-in, which expands ten days at once: asked in parts of ten days, it answers.
    let (stand_in, _) = served();
    stand_in.with(|d| d.calendars.longest = Some(10));
    let short = JmapCalendarsRequest { to: stretch().from + 40 * 86_400, ..stretch() };
    let pieces = run_stand_in(&stand_in, &ask(short));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    assert!(all_events(&pieces).iter().all(|d| d.complete));
}

#[test]
fn a_list_that_moves_while_it_is_read_is_not_complete() {
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        d.calendars.event(ACCOUNT, event("Standup", "2026-10-05T09:00:00", &[&work]));
        d.calendars.event(ACCOUNT, event("Review", "2026-10-06T09:00:00", &[&work]));
        d.calendars.query_moves = true;
        // A page of one: the query is asked twice, and has moved by then.
        d.max_get = 1;
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    let main = of(&events(&pieces), "").clone();
    assert!(!main.complete, "nothing is taken as gone from it");
    assert!(list(&pieces).complete, "the calendars themselves were listed whole");
}

/// The session of a scripted server with calendars, its own account and a shared one.
fn session_with_calendars(longest: &str) -> super::changes_tests::Reply {
    json_reply(
        200,
        &json!({
            "capabilities": {CORE: {"maxCallsInRequest": 16, "maxObjectsInGet": 50}, MAIL: {}, CAPABILITY_CALENDARS: {}},
            "accounts": {"A1": {"name": ME, "isPersonal": true, "accountCapabilities": {MAIL: {}, CAPABILITY_CALENDARS: {"maxExpandedQueryDuration": longest}}}},
            "primaryAccounts": {MAIL: "A1", CAPABILITY_CALENDARS: "A1"},
            "apiUrl": "https://jmap.example.org/jmap/api",
            "downloadUrl": "/jmap/download/{accountId}/{blobId}/{name}?type={type}",
            "uploadUrl": "/jmap/upload/{accountId}/",
            "state": "1",
        }),
    )
}

#[test]
fn a_busy_server_ends_the_calendars_with_what_was_read() {
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        if String::from_utf8_lossy(req.body()).contains("CalendarEvent/query") {
            return json_reply(429, &json!({"type": "about:blank", "status": 429}));
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    assert!(last(&pieces).busy_for.is_some() && !last(&pieces).whole);
    assert!(!last(&pieces).calendars_read, "asked for again after the wait, not a quarter of an hour on");
    assert_eq!(list(&pieces).calendars.len(), 1);
    let got = all_events(&pieces);
    assert!(got.iter().all(|d| !d.complete && d.events.is_empty()), "{got:?}");
}

#[test]
fn a_sign_in_refused_while_the_calendars_are_read_does_not_count_as_read() {
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        if String::from_utf8_lossy(req.body()).contains("CalendarEvent/query") {
            return json_reply(401, &json!({"type": "about:blank", "status": 401}));
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    let end = last(&pieces);
    assert!(end.auth_refused && !end.whole, "{end:?}");
    assert!(!end.calendars_read, "asked for again once the owner has signed in");
    assert!(all_events(&pieces).iter().all(|d| !d.complete), "nothing is taken as gone");
}

#[test]
fn a_sign_in_refused_while_the_threads_are_asked_for_asks_nothing_more() {
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        if String::from_utf8_lossy(req.body()).contains(r#"["id","threadId"]"#) {
            return json_reply(401, &json!({"type": "about:blank", "status": 401}));
        }
        api_reply(req, super::changes_tests::reading)
    });
    let request = JmapMailRequest { calendars: Some(stretch()), threads: vec!["Mold".into()], ..asks(super::changes_tests::FAKE_SESSION) };
    let pieces = run_fake(&fake, &request);
    let end = last(&pieces);
    assert!(end.auth_refused && !end.whole && !end.calendars_read, "{end:?}");
    assert!(fake.args_of("Email/get").iter().any(|a| a["properties"] == json!(["id", "threadId"])), "the threads were asked for");
    assert!(fake.args_of("Calendar/get").is_empty(), "nothing more is asked with the credentials refused");
    assert!(events(&pieces).is_empty());
}

/// A server that expands fifty days at once, whose events have the state `state` says (given how
/// often it was asked), and that lists none in any part.
fn in_parts(state: impl Fn(usize) -> &'static str + 'static) -> Fake {
    let asked = std::cell::Cell::new(0usize);
    Fake::new(move |req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P50D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": 0, "ids": [], "total": 0})),
            "CalendarEvent/get" => {
                asked.set(asked.get() + 1);
                Answer::Is(json!({"accountId": "A1", "state": state(asked.get()), "list": [], "notFound": []}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    })
}

#[test]
fn events_that_change_while_the_parts_are_read_are_not_complete() {
    let request = JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) };
    // The same state before the first part and after the last: complete.
    let fake = in_parts(|_| "s1");
    let pieces = run_fake(&fake, &request);
    assert!(fake.args_of("CalendarEvent/query").len() >= 2, "in parts");
    assert_eq!(fake.args_of("CalendarEvent/get").len(), 2, "before and after");
    assert!(of(&events(&pieces), "").complete);
    // Changed in between (an event that moved from a part not read yet to one read already would
    // be in none of them): nothing is taken as gone.
    let fake = in_parts(|n| if n == 1 { "s1" } else { "s2" });
    let pieces = run_fake(&fake, &request);
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    assert!(!of(&events(&pieces), "").complete);
    // A state that can't be had says nothing either.
    let fake = in_parts(|_| "");
    assert!(!of(&events(&run_fake(&fake, &request)), "").complete);
}

#[test]
fn a_server_that_refuses_a_property_it_does_not_know_is_asked_for_every_property() {
    // A server that takes `organizerCalendarAddress` for an invalid property (RFC 8620 §5.1).
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": 0, "ids": ["E1"], "total": 1})),
            "CalendarEvent/get" if args["properties"].as_array().is_some_and(|p| p.contains(&json!("organizerCalendarAddress"))) => {
                Answer::Error("invalidArguments", "unknown property".into())
            }
            "CalendarEvent/get" => {
                let mut e = event("Planning", "2026-11-02T09:00:00", &["K1"]);
                e["id"] = json!("E1");
                e["replyTo"] = json!({"imip": "mailto:bo@example.org"});
                e["participants"] = json!({"p1": {"name": "Ada", "email": ME, "participationStatus": "accepted"}});
                Answer::Is(json!({"accountId": "A1", "state": "s", "notFound": [], "list": [e]}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let asked = fake.args_of("CalendarEvent/get");
    assert_eq!(asked.len(), 2, "{asked:?}");
    let first: Vec<&str> = asked[0]["properties"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(first.contains(&"organizerCalendarAddress") && first.contains(&"replyTo"), "{first:?}");
    assert!(asked[1].get("properties").is_none(), "every property: {:?}", asked[1]);
    let main = of(&events(&pieces), "").clone();
    assert!(main.complete);
    let read = main.events.first().unwrap();
    assert_eq!((read.title.as_str(), read.organizer.as_ref().map(|o| o.email.as_str())), ("Planning", Some("bo@example.org")));
}

#[test]
fn an_answer_that_is_not_a_list_is_a_line_and_the_mail_is_not_swept() {
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => Answer::Is(json!({"accountId": "A1", "list": "nope"})),
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    let end = last(&pieces);
    assert!(!end.whole && end.errors.iter().any(|e| e.starts_with("Couldn't read the calendars")), "{end:?}");
    assert!(!list(&pieces).complete, "an account whose list failed: nothing is taken as gone");
}

#[test]
fn a_floating_event_is_filtered_in_the_zone_it_is_read_in() {
    // Berlin is two hours ahead in October: its 1 a.m. on the 2nd is 11 p.m. on the 1st in UTC.
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        let mut late = event("Late", "2026-10-02T01:00:00", &[&work]);
        late["timeZone"] = Value::Null;
        d.calendars.event(ACCOUNT, late);
        let mut early = event("Early", "2026-09-30T22:00:00", &[&work]);
        early["timeZone"] = Value::Null;
        d.calendars.event(ACCOUNT, early);
    });
    let day = JmapCalendarsRequest { from: at(2026, 10, 1, 0), to: at(2026, 10, 2, 0), zone: "Europe/Berlin".into() };
    let pieces = run_stand_in(&stand_in, &ask(day));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    let got: Vec<(&str, i64)> = main.events.iter().map(|e| (e.title.as_str(), e.start)).collect();
    assert_eq!(got, vec![("Late", at(2026, 10, 1, 23))], "in the stretch as it is read, and only that one");

    let berlin = Zone::named("Europe/Berlin").unwrap();
    // The stretch on Berlin's clock, and on UTC's for the days of an event shown without a time, and
    // fourteen hours more at either end for those days in a zone of their own.
    assert_eq!(
        one(at(2026, 10, 1, 0), at(2026, 10, 2, 0), berlin),
        ("Europe/Berlin".into(), "2026-09-30T10:00:00".into(), "2026-10-02T16:00:00".into())
    );
    // An end the clocks show twice (half past two in the night they go back): not cut short.
    let (_, _, before) = one(at(2026, 10, 24, 0), at(2026, 10, 25, 1) + 1_800, berlin);
    assert_eq!(before, "2026-10-25T17:30:00");
    // A bare offset has no name: asked in UTC, widened by it.
    assert_eq!(
        one(at(2026, 10, 1, 0), at(2026, 10, 2, 0), Zone::fixed(-300).unwrap()),
        ("Etc/UTC".into(), "2026-09-30T05:00:00".into(), "2026-10-02T14:00:00".into())
    );
    assert_eq!(
        one(at(2026, 10, 1, 0), at(2026, 10, 2, 0), Zone::UTC),
        ("Etc/UTC".into(), "2026-09-30T10:00:00".into(), "2026-10-02T14:00:00".into())
    );
}

/// The one query [`window`] makes for a stretch, with no limit: its zone, `after` and `before`.
fn one(from: i64, to: i64, floating: Zone) -> (String, String, String) {
    let (zone, parts, all) = window(from, to, floating, None);
    assert!(all && parts.len() == 1, "{parts:?}");
    let (after, before) = parts[0].clone();
    (zone, after, before)
}

/// The wall-clock time a query's `after` or `before` names, in civil seconds.
fn civil(text: &str) -> i64 {
    super::event::local_date_time(text).unwrap().civil_seconds()
}

#[test]
fn the_end_of_the_stretch_is_covered_after_a_long_fall_back() {
    // Casey's clocks went back three hours on 9 March 2023: half past midnight came twice.
    let casey = Zone::named("Antarctica/Casey").unwrap();
    let to = at(2023, 3, 8, 16) + 1_800;
    assert!(casey.instant(casey.wall(to + 2 * 3_600)) < to, "two hours on is still short");
    let (_, after, before) = one(at(2023, 3, 8, 0), to, casey);
    assert!(casey.instant(super::event::local_date_time(&before).unwrap()) >= to, "{before}");
    assert!(casey.instant(super::event::local_date_time(&after).unwrap()) <= at(2023, 3, 8, 0), "{after}");
    // A whole night in Berlin, across its change: both ends covered.
    let berlin = Zone::named("Europe/Berlin").unwrap();
    for minutes in (0..180).step_by(10) {
        let to = at(2026, 10, 25, 0) + minutes * 60;
        let (_, _, before) = one(at(2026, 10, 24, 0), to, berlin);
        assert!(berlin.instant(super::event::local_date_time(&before).unwrap()) >= to, "{before}");
    }
}

#[test]
fn an_all_day_event_is_asked_for_by_its_days() {
    // Los Angeles is seven hours behind in October: the stretch ends at 8 p.m. on the 1st there, and the
    // 2nd, a day shown without a time, is read as midnight UTC on the 2nd, inside the stretch.
    let la = Zone::named("America/Los_Angeles").unwrap();
    let (from, to) = (at(2026, 10, 1, 3), at(2026, 10, 2, 3));
    assert_eq!(one(from, to, la), ("America/Los_Angeles".into(), "2026-09-30T06:00:00".into(), "2026-10-02T17:00:00".into()));

    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        let mut day = event("Holiday", "2026-10-02T00:00:00", &[&work]);
        day["timeZone"] = Value::Null;
        day["duration"] = json!("P1D");
        day["showWithoutTime"] = json!(true);
        d.calendars.event(ACCOUNT, day);
    });
    let pieces = run_stand_in(&stand_in, &ask(JmapCalendarsRequest { from, to, zone: "America/Los_Angeles".into() }));
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    let day = main.events.iter().find(|e| e.title == "Holiday").expect("the day is read");
    assert!(day.all_day && day.start == at(2026, 10, 2, 0));

    // A day in Los Angeles' own zone, asked for in UTC: the server takes it for 7 a.m. UTC on the 2nd,
    // after the stretch ends; here it is the 2nd, inside it. Found all the same, and nothing outside
    // the stretch is kept.
    stand_in.with(|d| {
        for (title, start) in [("Vacation", "2026-10-02T00:00:00"), ("Too late", "2026-10-03T00:00:00"), ("Too early", "2026-09-30T00:00:00")] {
            let mut day = event(title, start, &[&work]);
            day["timeZone"] = json!("America/Los_Angeles");
            day["duration"] = json!("P1D");
            day["showWithoutTime"] = json!(true);
            d.calendars.event(ACCOUNT, day);
        }
    });
    let pieces = run_stand_in(&stand_in, &ask(JmapCalendarsRequest { from, to, zone: "UTC".into() }));
    let main = of(&events(&pieces), "").clone();
    assert!(main.complete);
    assert_eq!(titles(&main), ["Holiday".to_string(), "Vacation".to_string()].into());
}

#[test]
fn every_query_is_within_what_the_server_expands() {
    // A bare offset five hours behind UTC, and a server that expands an hour at once: what is asked
    // for, widened by the offset, comes in parts of an hour.
    let (from, to) = (at(2026, 10, 1, 0), at(2026, 10, 2, 0));
    let (zone, parts, all) = window(from, to, Zone::fixed(-300).unwrap(), Some(3_600));
    assert!(all && zone == "Etc/UTC");
    assert_eq!(parts.len(), 57);
    assert_eq!((parts[0].0.as_str(), parts[56].1.as_str()), ("2026-09-30T05:00:00", "2026-10-02T14:00:00"));
    assert!(parts.windows(2).all(|w| w[0].1 == w[1].0), "no gap between them");
    assert!(parts.iter().all(|(a, b)| civil(b) - civil(a) <= 3_600));
    // Across Berlin's change, counted on the clock and in time: an hour at the most either way.
    let berlin = Zone::named("Europe/Berlin").unwrap();
    let (_, parts, all) = window(at(2026, 10, 24, 12), at(2026, 10, 25, 12), berlin, Some(7_200));
    assert!(all);
    let instant = |text: &str| berlin.instant(super::event::local_date_time(text).unwrap());
    assert!(parts.iter().all(|(a, b)| civil(b) - civil(a) <= 7_200 && instant(b) - instant(a) <= 7_200), "{parts:?}");

    // A server that refuses anything longer than an hour on its clock: every query answered.
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("PT1H");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => {
                let (after, before) = (args["filter"]["after"].as_str().unwrap_or(""), args["filter"]["before"].as_str().unwrap_or(""));
                if civil(before) - civil(after) > 3_600 {
                    return Answer::Error("expandDurationTooLarge", "too long".into());
                }
                Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": 0, "ids": [], "total": 0}))
            }
            "CalendarEvent/get" => Answer::Is(json!({"accountId": "A1", "state": "s", "list": [], "notFound": []})),
            _ => super::changes_tests::reading(name, args),
        })
    });
    let day = JmapCalendarsRequest { from, to, zone: "UTC-05:00".into() };
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(day), ..asks(super::changes_tests::FAKE_SESSION) });
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    assert_eq!(fake.args_of("CalendarEvent/query").len(), 57);
    assert!(all_events(&pieces).iter().all(|d| d.complete));
}

/// A scripted server with calendars whose `CalendarEvent/query` answers as `query` says (given the
/// position asked for), and whose events are never found.
fn listing_for_ever(query: impl Fn(u64) -> Value + 'static) -> Fake {
    Fake::new(move |req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => Answer::Is(query(args["position"].as_u64().unwrap_or(0))),
            "CalendarEvent/get" => Answer::Is(json!({"accountId": "A1", "state": "s", "list": [], "notFound": args["ids"].clone()})),
            _ => super::changes_tests::reading(name, args),
        })
    })
}

#[test]
fn a_server_that_lists_ids_for_ever_is_asked_so_much_and_no_more() {
    let request = JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) };
    // The same id on every page, with no total: the second page ends it.
    let fake = listing_for_ever(|_| json!({"accountId": "A1", "queryState": "q", "position": 0, "ids": ["E1"]}));
    let pieces = run_fake(&fake, &request);
    assert_eq!(fake.args_of("CalendarEvent/query").len(), 2);
    assert!(all_events(&pieces).iter().all(|d| !d.complete), "nothing is taken as gone");

    // A new id on every page, none of them an event: asked a bounded number of times.
    let fake = listing_for_ever(|at| json!({"accountId": "A1", "queryState": "q", "position": at, "ids": [format!("E{at}")]}));
    let pieces = run_fake(&fake, &request);
    let queries = fake.args_of("CalendarEvent/query").len();
    let most = (MAX_PARTS + mailcraft_model::remote::MAX_EVENTS.div_ceil(50)) * 2;
    assert_eq!(queries, most, "the budget, whatever the events");
    assert!(all_events(&pieces).iter().all(|d| !d.complete));
}

#[test]
fn an_event_s_text_is_cut_to_size_as_it_is_read() {
    let (stand_in, [work, ..]) = served();
    stand_in.with(|d| {
        let mut big = event("Big", "2026-10-05T09:00:00", &[&work]);
        big["title"] = json!(format!("Big\n{}", "t".repeat(20_000)));
        big["description"] = json!("d".repeat(400_000));
        big["locations"] = json!({"l1": {"@type": "Location", "name": "p".repeat(20_000)}});
        let people: serde_json::Map<String, Value> = (0..256)
            .map(|n| (format!("p{n:03}"), json!({"@type": "Participant", "name": "n".repeat(10_000), "email": format!("p{n}@example.org")})))
            .collect();
        big["participants"] = Value::Object(people);
        d.calendars.event(ACCOUNT, big);
    });
    let pieces = run_stand_in(&stand_in, &ask(stretch()));
    let main = of(&events(&pieces), "").clone();
    let big = main.events.first().expect("the event");
    assert!(main.complete, "cut, not left out");
    assert!(!big.title.contains('\n') && big.title.chars().count() <= 500, "{}", big.title.len());
    assert!(big.location.chars().count() <= 500 && big.description.chars().count() <= 100_000);
    assert!(big.attendees.iter().all(|a| a.address.name.chars().count() <= 500));
    assert!(size(big) < 400_000, "what the run holds of it: {}", size(big));
}

#[test]
fn the_events_of_a_run_are_held_to_a_budget_of_bytes() {
    const LISTED: usize = 1_000;
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => {
                let at = args["position"].as_u64().unwrap_or(0) as usize;
                let ids: Vec<String> = (at..(at + 50).min(LISTED)).map(|n| format!("E{n}")).collect();
                Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": at, "ids": ids, "total": LISTED}))
            }
            "CalendarEvent/get" => {
                let list: Vec<Value> = args["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| {
                        let mut e = event("Long", "2026-10-05T09:00:00", &["K1"]);
                        e["id"] = id.clone();
                        e["description"] = json!("d".repeat(100_000));
                        e
                    })
                    .collect();
                Answer::Is(json!({"accountId": "A1", "state": "s", "list": list, "notFound": []}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    let main = of(&events(&pieces), "").clone();
    let held: usize = main.events.iter().map(size).sum();
    assert!(!main.complete, "nothing is taken as gone");
    assert!(held <= MAX_BYTES && held + size(&main.events[0]) > MAX_BYTES, "as much as fits: {held}");
    assert!(main.events.len() < LISTED);
    // Nothing more is asked once it is spent.
    let gets = fake.args_of("CalendarEvent/get").len();
    assert_eq!(gets, main.events.len() / 50 + 1, "{gets} for {} events", main.events.len());
    assert_eq!(fake.args_of("CalendarEvent/query").len(), gets);
    assert!(last(&pieces).errors.is_empty() && last(&pieces).calendars_read, "{:?}", last(&pieces).errors);
}

/// A scripted server with calendars that lists `listed` events (fifty at once, as `maxObjectsInGet`
/// says), each as `made` makes it of its number.
fn listing_events(listed: usize, made: impl Fn(usize) -> Value + 'static) -> Fake {
    Fake::new(move |req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => {
                let at = args["position"].as_u64().unwrap_or(0) as usize;
                let ids: Vec<String> = (at..(at + 50).min(listed)).map(|n| format!("E{n}")).collect();
                Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": at, "ids": ids, "total": listed}))
            }
            "CalendarEvent/get" => {
                let list: Vec<Value> = args["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|id| {
                        let mut e = made(id.as_str().unwrap()[1..].parse().unwrap());
                        e["id"] = id.clone();
                        e
                    })
                    .collect();
                Answer::Is(json!({"accountId": "A1", "state": "s", "list": list, "notFound": []}))
            }
            _ => super::changes_tests::reading(name, args),
        })
    })
}

#[test]
fn a_page_of_events_too_large_at_once_is_read_in_halves() {
    let request = JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) };
    let long = |n: usize, bytes: usize| {
        let mut e = event(&format!("Long {n}"), "2026-10-05T09:00:00", &["K1"]);
        e["description"] = json!("d".repeat(bytes));
        e
    };
    // Forty events of 300 kB: more than an answer may be at once, and each half less.
    let fake = listing_events(40, move |n| long(n, 300_000));
    let pieces = run_fake(&fake, &request);
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    assert!(main.complete && main.events.len() == 40, "{} events", main.events.len());
    let asked: Vec<usize> = fake.args_of("CalendarEvent/get").iter().map(|a| a["ids"].as_array().unwrap().len()).collect();
    assert_eq!(asked, vec![40, 20, 20]);

    // A meeting whose every occurrence repeats its many people: too many objects at once, in fewer
    // bytes than an answer may be.
    let crowded = |n: usize| {
        let mut e = event(&format!("Crowded {n}"), "2026-10-05T09:00:00", &["K1"]);
        let people: serde_json::Map<String, Value> =
            (0..2_500).map(|p| (format!("p{p}"), json!({"@type": "Participant", "email": format!("p{p}@example.org")}))).collect();
        e["participants"] = Value::Object(people);
        e
    };
    let pieces = run_fake(&listing_events(50, crowded), &request);
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    assert!(main.complete && main.events.len() == 50, "{} events", main.events.len());

    // One event larger than an answer may be, on its own: left out, the rest read, and not complete.
    let fake = listing_events(41, move |n| long(n, if n == 40 { 9 << 20 } else { 300_000 }));
    let pieces = run_fake(&fake, &request);
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    assert!(!main.complete, "nothing is taken as gone");
    assert_eq!(main.events.len(), 40);
    assert!(main.events.iter().all(|e| e.title != "Long 40"));
}

#[test]
fn a_server_that_takes_no_page_of_events_is_asked_in_halves_so_much_and_no_more() {
    // Every `CalendarEvent/get` refused for asking too many at once, down to one (RFC 8620 §5.1).
    let fake = Fake::new(|req, _| {
        if req.method() == Method::Get {
            return session_with_calendars("P400D");
        }
        api_reply(req, |name, args| match name {
            "Calendar/get" => {
                Answer::Is(json!({"accountId": "A1", "state": "1", "notFound": [], "list": [{"id": "K1", "name": "Mine", "isDefault": true}]}))
            }
            "CalendarEvent/query" => {
                let at = args["position"].as_u64().unwrap_or(0) as usize;
                let ids: Vec<String> = (at..(at + 50).min(500)).map(|n| format!("E{n}")).collect();
                Answer::Is(json!({"accountId": "A1", "queryState": "q", "position": at, "ids": ids, "total": 500}))
            }
            "CalendarEvent/get" => Answer::Error("requestTooLarge", "too many".into()),
            _ => super::changes_tests::reading(name, args),
        })
    });
    let pieces = run_fake(&fake, &JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) });
    assert!(last(&pieces).errors.is_empty(), "{:?}", last(&pieces).errors);
    let main = of(&events(&pieces), "").clone();
    assert!(!main.complete && main.events.is_empty());
    // Each of the ten pages asked for once, and two halves for each time one is halved, as often as
    // the cap allows.
    assert_eq!(fake.args_of("CalendarEvent/get").len(), 10 + MAX_SPLITS * 2);
    assert_eq!(fake.args_of("CalendarEvent/query").len(), 10);
}

#[test]
fn accounts_left_out_for_the_cap_make_the_list_incomplete() {
    let with_shared = |others: usize| {
        Fake::new(move |req, _| {
            if req.method() == Method::Get {
                let mut session: Value = serde_json::from_slice(session_with_calendars("P400D").unwrap().body()).unwrap();
                for n in 0..others {
                    session["accounts"][format!("S{n:02}")] =
                        json!({"name": format!("p{n}@example.org"), "isPersonal": false, "accountCapabilities": {CAPABILITY_CALENDARS: {}}});
                }
                return json_reply(200, &session);
            }
            api_reply(req, |name, args| match name {
                "Calendar/get" => Answer::Is(json!({"accountId": args["accountId"].clone(), "state": "1", "notFound": [], "list": []})),
                _ => super::changes_tests::reading(name, args),
            })
        })
    };
    let request = JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) };
    // The own account and as many others as fit: all of them read, the list whole.
    let fake = with_shared(MAX_ACCOUNTS - 1);
    assert!(list(&run_fake(&fake, &request)).complete);
    assert_eq!(fake.args_of("Calendar/get").len(), MAX_ACCOUNTS);
    // One more: it is left out, and the list says so.
    let fake = with_shared(MAX_ACCOUNTS);
    assert!(!list(&run_fake(&fake, &request)).complete);
    assert_eq!(fake.args_of("Calendar/get").len(), MAX_ACCOUNTS);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn whatever_a_server_answers_about_calendars_never_panics(calendars in any_json(), query in any_json(), got in any_json(), longest in "[ -~]{0,12}") {
        let fake = Fake::new(move |req, _| {
            if req.method() == Method::Get {
                return session_with_calendars(&longest);
            }
            api_reply(req, |name, args| match name {
                "Calendar/get" => Answer::Is(calendars.clone()),
                "CalendarEvent/query" => Answer::Is(query.clone()),
                "CalendarEvent/get" => Answer::Is(got.clone()),
                _ => super::changes_tests::reading(name, args),
            })
        });
        let request = JmapMailRequest { calendars: Some(stretch()), ..asks(super::changes_tests::FAKE_SESSION) };
        let pieces = run_over(fake, super::changes_tests::FAKE_TOKEN, &request, &AtomicBool::new(false));
        prop_assert!(last(&pieces).calendars_read);
        for d in events(&pieces) {
            prop_assert!(d.events.len() <= mailcraft_model::remote::MAX_EVENTS);
        }
    }
}

#[test]
fn a_cancelled_run_reads_no_calendars() {
    let (stand_in, _) = served();
    let pieces = run_over(stand_in.clone(), TOKEN, &ask(stretch()), &AtomicBool::new(true));
    assert!(pieces.iter().all(|p| p.calendar_list.is_none()) && last(&pieces).stopped && !last(&pieces).calendars_read);
}
