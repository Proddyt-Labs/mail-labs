// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Invitations to a JMAP account whose calendars are read (#1072): answered by mail, the meeting
//! shown from its calendar left as the server has it, and the answer given here the one said.

use mailcraft_model::remote::{EventsDownload, RemoteEvent};
use mailcraft_model::sync::JmapMailResult;
use mailcraft_model::{Id, Response};
use mailcraft_time::DateTime;
use serde_json::{Value, json};

use super::tests::{clock, mail, now, outbox, run, serve, theirs};
use crate::Session;
use crate::cmd::remote;

/// A JMAP account, `ada@example.org`, whose one calendar was read (#1072).
fn jmap_with_calendar(s: &mut Session) -> Id {
    let server = mailcraft_model::JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true };
    let jmap = mailcraft_model::Account {
        name: "Ada".into(),
        email: "ada@example.org".into(),
        kind: mailcraft_model::AccountKind::Jmap,
        jmap: Some(server),
        ..Default::default()
    };
    let account = s.mailbox.add_account(jmap);
    let list = mailcraft_model::remote::CalendarsDownload {
        account,
        email: "ada@example.org".into(),
        complete: true,
        calendars: vec![mailcraft_model::remote::RemoteCalendar {
            id: "K1".into(),
            name: "Work".into(),
            rights: mailcraft_model::Rights::Read,
            main: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    remote::apply_calendars(s, &list).unwrap();
    account
}

/// A JMAP account whose calendars are read (#1072) still answers by mail: a meeting that isn't on
/// its calendar yet is answered as before its calendars were read, and one shown from there is
/// answered without being changed, as the server has it.
#[test]
fn a_jmap_account_whose_calendars_are_read_answers_by_mail() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    serve(&mut s, account, vec![theirs("V1", "uid-shown", clock(15, 14, 0))]);
    let shown = s.mailbox.events.values().find(|e| e.uid == "uid-shown").map(|e| (**e).clone()).unwrap();
    assert!(remote::keeper(&s.mailbox, &shown.origin).is_some(), "on the JMAP account's calendar");

    // Not on its calendar yet: answered by mail, the meeting put here, as before.
    let request = mail(&mut s, account, "REQUEST", "uid-new", "");
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["answerable"].as_bool(), said["canSend"].as_bool(), said["served"].as_bool()), (Some(true), Some(true), Some(false)));
    let events = s.mailbox.events.len();
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    assert_eq!((answered["onServer"].as_bool(), s.mailbox.events.len()), (Some(false), events + 1), "{answered}");
    let waiting = outbox(&s, account);
    assert!(matches!(waiting.as_slice(), [(subject, part)] if subject.starts_with("Accepted:") && part.contains("METHOD:REPLY")), "{waiting:?}");

    // Shown from its calendar: answered by mail, the meeting left as the server has it.
    let request = mail(&mut s, account, "REQUEST", "uid-shown", "");
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["answerable"].as_bool(), said["blocked"].clone(), said["canSend"].as_bool()), (Some(true), Value::Null, Some(true)));
    assert_eq!((said["event"].as_u64(), said["onServer"].as_bool()), (Some(shown.id), Some(false)));
    let events = s.mailbox.events.len();
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "tentative", "send": true}));
    assert_eq!((answered["event"].as_u64(), answered["onServer"].as_bool()), (Some(shown.id), Some(false)), "{answered}");
    assert_eq!(s.mailbox.events.len(), events, "not put a second time beside it");
    assert_eq!(s.mailbox.event(shown.id), Some(&shown), "not changed");
    let waiting = outbox(&s, account);
    assert!(waiting.iter().any(|(subject, part)| subject.starts_with("Tentative:") && part.contains("METHOD:REPLY")), "{waiting:?}");
    // Declined: the answer goes, and the meeting is not taken off a calendar that is only read.
    let request = mail(&mut s, account, "REQUEST", "uid-shown", "SEQUENCE:1\r\n");
    run(&mut s, "calendar.respond", json!({"message": request, "response": "decline", "send": true}));
    assert_eq!(s.mailbox.event(shown.id), Some(&shown));
    // (In place of the answer before it, which still lay in the Outbox: the organizer hears one.)
    let waiting: Vec<String> = outbox(&s, account).into_iter().map(|(subject, _)| subject).collect();
    assert!(waiting.len() == 2 && !waiting.iter().any(|subject| subject.starts_with("Tentative:")), "{waiting:?}");
}

/// A JMAP calendar shows a series as its occurrences, each an event of its own with the series'
/// `UID` and no rule (#1072). An invitation to one of them is about the one it names, by its
/// time or else its day, and answering it puts no second meeting beside it.
#[test]
fn an_invitation_to_one_occurrence_a_jmap_calendar_shows_is_about_that_occurrence() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    serve(&mut s, account, vec![theirs("V1", "uid-weekly", clock(15, 14, 0)), theirs("V2", "uid-weekly", clock(22, 14, 0))]);
    let shown = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| (**e).clone()).unwrap();
    let (first, second) = (shown(&s, "V1"), shown(&s, "V2"));

    // By its time: the 22nd.
    let one = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T140000Z\r\nDTEND:20261022T150000Z\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-weekly", one);
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["event"].as_u64(), said["answerable"].as_bool(), said["blocked"].clone()), (Some(second.id), Some(true), Value::Null));
    let events = s.mailbox.events.len();
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    assert_eq!((answered["event"].as_u64(), answered["onServer"].as_bool()), (Some(second.id), Some(false)), "{answered}");
    assert_eq!(s.mailbox.events.len(), events, "no second meeting beside it");
    assert_eq!(s.mailbox.event(second.id), Some(&second), "not changed");
    let waiting = outbox(&s, account);
    assert!(matches!(waiting.as_slice(), [(subject, part)] if subject.starts_with("Accepted:") && part.contains("RECURRENCE-ID")), "{waiting:?}");

    // Moved to four o'clock, and shown at two still: by its day, the 15th.
    let moved = "RECURRENCE-ID:20261015T140000Z\r\nDTSTART:20261015T160000Z\r\nDTEND:20261015T170000Z\r\nSEQUENCE:1\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-weekly", moved);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), Some(first.id));
    run(&mut s, "calendar.respond", json!({"message": request, "response": "decline", "send": true}));
    assert_eq!((s.mailbox.events.len(), s.mailbox.event(first.id)), (events, Some(&first)));

    // A day it doesn't show: nothing of it is there.
    let other = "RECURRENCE-ID:20261029T140000Z\r\nDTSTART:20261029T140000Z\r\nDTEND:20261029T150000Z\r\nSEQUENCE:22\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-weekly", other);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"], Value::Null);
}

/// A meeting shown from a JMAP calendar is not changed by an answer from here (#1072): the
/// invitation, opened again, says what was answered, whatever the calendar still lists.
#[test]
fn an_answer_to_a_meeting_a_jmap_calendar_shows_is_what_the_message_says() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    let mut accepted = theirs("V3", "uid-accepted", clock(16, 9, 0));
    accepted.attendees[0].response = Response::Accepted;
    serve(&mut s, account, vec![theirs("V1", "uid-none", clock(15, 14, 0)), accepted]);
    let response = |said: &Value| said["answered"]["response"].as_str().map(str::to_string);

    // The calendar lists no answer: the one given from here is the one said.
    let request = mail(&mut s, account, "REQUEST", "uid-none", "");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["answered"], Value::Null);
    run(&mut s, "calendar.respond", json!({"message": request, "response": "tentative", "send": true}));
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((response(&said).as_deref(), said["answered"]["at"].is_i64()), (Some("tentative"), true), "{said}");

    // The calendar lists an earlier acceptance, and it was declined from here since.
    let request = mail(&mut s, account, "REQUEST", "uid-accepted", "DTSTART:20261016T090000Z\r\nDTEND:20261016T100000Z\r\n");
    assert_eq!(response(&run(&mut s, "calendar.invitation", json!({"message": request}))).as_deref(), Some("accepted"));
    run(&mut s, "calendar.respond", json!({"message": request, "response": "decline", "send": true}));
    assert_eq!(response(&run(&mut s, "calendar.invitation", json!({"message": request}))).as_deref(), Some("declined"));
}

/// A meeting the owner answered while the JMAP calendar didn't show it yet went into a calendar on
/// this computer (#1072). When the server's copy comes with a later read, the copy made here goes and
/// the meeting is there once: the whole meeting, and one occurrence of a series, which the server
/// shows as an event of its own with the series' `UID`. The invitation, opened again, is about the
/// server's copy and says the answer given here. An occurrence the server doesn't show stays here.
#[test]
fn a_meeting_answered_before_its_jmap_calendar_showed_it_is_there_once_when_it_comes() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    let copies = |s: &Session, uid: &str| {
        let mut found: Vec<(bool, String)> = s
            .mailbox
            .events
            .values()
            .filter(|e| e.uid.split('#').next() == Some(uid))
            .map(|e| (e.origin.account == account, e.uid.clone()))
            .collect();
        found.sort();
        found
    };
    let whole = mail(&mut s, account, "REQUEST", "uid-later", "");
    run(&mut s, "calendar.respond", json!({"message": whole, "response": "accept", "send": false}));
    let one = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T140000Z\r\nDTEND:20261022T150000Z\r\n";
    let occurrence = mail(&mut s, account, "REQUEST", "uid-weekly", one);
    run(&mut s, "calendar.respond", json!({"message": occurrence, "response": "tentative", "send": false}));
    let unshown = "RECURRENCE-ID:20261029T140000Z\r\nDTSTART:20261029T140000Z\r\nDTEND:20261029T150000Z\r\n";
    let other = mail(&mut s, account, "REQUEST", "uid-weekly", unshown);
    run(&mut s, "calendar.respond", json!({"message": other, "response": "accept", "send": false}));
    assert_eq!(copies(&s, "uid-later").len(), 1);
    assert_eq!(copies(&s, "uid-weekly").len(), 2);

    // The next read brings the server's copies: the meeting, and the series as two occurrences.
    let events =
        vec![theirs("V1", "uid-later", clock(15, 14, 0)), theirs("V2", "uid-weekly", clock(15, 14, 0)), theirs("V3", "uid-weekly", clock(22, 14, 0))];
    let download = EventsDownload {
        account,
        email: "ada@example.org".into(),
        from: clock(1, 0, 0).to_timestamp(0),
        to: clock(28, 0, 0).to_timestamp(0),
        complete: true,
        events,
        ..Default::default()
    };
    let read = JmapMailResult { account, email: "ada@example.org".into(), partial: true, calendar_events: vec![download], ..Default::default() };
    crate::cmd::jmap_mail::apply_jmap_mail(&mut s, read).unwrap();
    assert_eq!(copies(&s, "uid-later"), vec![(true, "uid-later".to_string())]);
    let weekly = copies(&s, "uid-weekly");
    assert_eq!(weekly, vec![(false, "uid-weekly#20261029T140000Z".to_string()), (true, "uid-weekly".to_string()), (true, "uid-weekly".to_string())]);

    // Opened again: about the server's copy, with the answer given here.
    let shown = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id);
    let said = run(&mut s, "calendar.invitation", json!({"message": whole}));
    assert_eq!((said["event"].as_u64(), said["answered"]["response"].as_str()), (shown(&s, "V1"), Some("accepted")), "{said}");
    let said = run(&mut s, "calendar.invitation", json!({"message": occurrence}));
    assert_eq!((said["event"].as_u64(), said["answered"]["response"].as_str()), (shown(&s, "V3"), Some("tentative")), "{said}");

    // A meeting shown already, answered: still once (the occurrence shown is not put a second time).
    let events = s.mailbox.events.len();
    let again = mail(&mut s, account, "REQUEST", "uid-weekly", one);
    run(&mut s, "calendar.respond", json!({"message": again, "response": "accept", "send": false}));
    assert_eq!(s.mailbox.events.len(), events);
}

/// Two occurrences of a series on one day, at nine and at three, the one at three moved to four,
/// as a JMAP calendar shows them: each with when the series has it (#1072).
fn nine_and_moved_three(zone: &str, nine: DateTime, three: DateTime, four: DateTime) -> Vec<RemoteEvent> {
    let mut first = theirs("V1", "uid-daily", nine);
    first.original = Some(first.start);
    let mut moved = theirs("V2", "uid-daily", four);
    moved.original = Some(three.to_timestamp(0));
    for event in [&mut first, &mut moved] {
        (event.start_zone, event.end_zone) = (zone.to_string(), zone.to_string());
    }
    vec![first, moved]
}

/// An invitation to one occurrence of a series is about the occurrence its `RECURRENCE-ID` names,
/// by when the series has it, as the JMAP calendar says (#1072): not another one on that day,
/// however the occurrence was moved since. The answer is mailed, and nothing is put beside it.
#[test]
fn an_invitation_to_one_of_two_occurrences_on_a_day_is_about_the_one_it_names() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    serve(&mut s, account, nine_and_moved_three("", clock(15, 9, 0), clock(15, 15, 0), clock(15, 16, 0)));
    let shown = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id);
    let moved = shown(&s, "V2");

    // Moved to four, as the calendar shows it.
    let four = "RECURRENCE-ID:20261015T150000Z\r\nDTSTART:20261015T160000Z\r\nDTEND:20261015T170000Z\r\nSEQUENCE:1\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", four);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), moved);
    // Moved on to five, which the calendar doesn't show yet.
    let five = "RECURRENCE-ID:20261015T150000Z\r\nDTSTART:20261015T170000Z\r\nDTEND:20261015T180000Z\r\nSEQUENCE:2\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", five);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), moved);
    let events = s.mailbox.events.len();
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    assert_eq!((answered["event"].as_u64(), s.mailbox.events.len()), (moved, events), "{answered}");
    let waiting = outbox(&s, account);
    assert!(matches!(waiting.as_slice(), [(subject, part)] if subject.starts_with("Accepted:") && part.contains("METHOD:REPLY")), "{waiting:?}");

    // One the series doesn't have at that time: none of them.
    let other = "RECURRENCE-ID:20261015T120000Z\r\nDTSTART:20261015T120000Z\r\nDTEND:20261015T130000Z\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", other);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"], Value::Null);
}

/// The same in a zone of its own: the `RECURRENCE-ID` is read by the clock its `TZID` names.
#[test]
fn an_invitation_to_one_of_two_occurrences_on_a_day_in_a_zone_is_about_the_one_it_names() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    // Nine, three and four in Berlin, in summer time: seven, one and two in UTC.
    serve(&mut s, account, nine_and_moved_three("Europe/Berlin", clock(15, 7, 0), clock(15, 13, 0), clock(15, 14, 0)));
    let moved = s.mailbox.events.values().find(|e| e.origin.id == "V2").map(|e| e.id);
    let five = "RECURRENCE-ID;TZID=Europe/Berlin:20261015T150000\r\nDTSTART;TZID=Europe/Berlin:20261015T170000\r\n\
                DTEND;TZID=Europe/Berlin:20261015T180000\r\nSEQUENCE:2\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", five);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), moved);
    // Three in UTC is five in Berlin: no occurrence the series has.
    let utc = "RECURRENCE-ID;TZID=Etc/UTC:20261015T150000\r\nDTSTART;TZID=Etc/UTC:20261015T170000\r\nDTEND;TZID=Etc/UTC:20261015T180000\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", utc);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"], Value::Null);
}

/// A server that doesn't say when the series has its occurrences: of two on the day the
/// `RECURRENCE-ID` names, neither is taken for it (#1072). It is answered as one that isn't shown:
/// put into a calendar here, with the answer mailed.
#[test]
fn of_two_occurrences_on_a_day_a_server_doesnt_place_none_is_taken() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    serve(&mut s, account, vec![theirs("V1", "uid-daily", clock(15, 9, 0)), theirs("V2", "uid-daily", clock(15, 16, 0))]);
    // Starting when the invitation says: that one.
    let four = "RECURRENCE-ID:20261015T150000Z\r\nDTSTART:20261015T160000Z\r\nDTEND:20261015T170000Z\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", four);
    let v2 = s.mailbox.events.values().find(|e| e.origin.id == "V2").map(|e| e.id);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), v2);
    // Else neither.
    let five = "RECURRENCE-ID:20261015T150000Z\r\nDTSTART:20261015T170000Z\r\nDTEND:20261015T180000Z\r\nSEQUENCE:1\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-daily", five);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"], Value::Null);
    let events = s.mailbox.events.len();
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    assert_eq!((answered["onServer"].as_bool(), s.mailbox.events.len()), (Some(false), events + 1), "{answered}");
    let waiting = outbox(&s, account);
    assert!(matches!(waiting.as_slice(), [(subject, part)] if subject.starts_with("Accepted:") && part.contains("METHOD:REPLY")), "{waiting:?}");
}

/// An occurrence answered before the JMAP calendar showed it goes when the calendar shows the one
/// its `RECURRENCE-ID` names, by the same rule (#1072): by when the series has it; of two on that day
/// that the server doesn't place, by neither, and the copy here stays.
#[test]
fn an_occurrence_answered_before_its_jmap_calendar_showed_it_goes_for_the_one_it_names() {
    let read = read_calendar;
    let copy = |s: &Session| s.mailbox.events.values().any(|e| e.uid == "uid-daily#20261015T150000Z");
    let five = "RECURRENCE-ID:20261015T150000Z\r\nDTSTART:20261015T170000Z\r\nDTEND:20261015T180000Z\r\n";

    // Not placed by the server: two on that day, neither taken; the copy stays.
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    let request = mail(&mut s, account, "REQUEST", "uid-daily", five);
    run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": false}));
    assert!(copy(&s));
    read(&mut s, account, vec![theirs("V1", "uid-daily", clock(15, 9, 0)), theirs("V2", "uid-daily", clock(15, 16, 0))]);
    assert!(copy(&s), "not taken for the one at nine");

    // Placed: the copy goes for the one moved to four, which the invitation is about.
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    let request = mail(&mut s, account, "REQUEST", "uid-daily", five);
    run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": false}));
    read(&mut s, account, nine_and_moved_three("", clock(15, 9, 0), clock(15, 15, 0), clock(15, 16, 0)));
    assert!(!copy(&s));
    let moved = s.mailbox.events.values().find(|e| e.origin.id == "V2").map(|e| e.id);
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["event"].as_u64(), said["answered"]["response"].as_str()), (moved, Some("accepted")), "{said}");
}

/// What a JMAP account's calendar holds in October, read as its server says it (#1072).
fn read_calendar(s: &mut Session, account: Id, events: Vec<RemoteEvent>) {
    let download = EventsDownload {
        account,
        email: "ada@example.org".into(),
        from: clock(1, 0, 0).to_timestamp(0),
        to: clock(28, 0, 0).to_timestamp(0),
        complete: true,
        events,
        ..Default::default()
    };
    let read = JmapMailResult { account, email: "ada@example.org".into(), partial: true, calendar_events: vec![download], ..Default::default() };
    crate::cmd::jmap_mail::apply_jmap_mail(s, read).unwrap();
}

/// A series in New York with occurrences at nine and at three there, as a JMAP calendar shows
/// them, each with when the series has it: nine in New York is three in Berlin (#1072).
fn nine_and_three_in_new_york() -> Vec<RemoteEvent> {
    // In summer time: nine and three in New York are one and seven in UTC.
    let mut nine = theirs("V1", "uid-daily", clock(15, 13, 0));
    let mut three = theirs("V2", "uid-daily", clock(15, 19, 0));
    for event in [&mut nine, &mut three] {
        event.original = Some(event.start);
        (event.start_zone, event.end_zone) = ("America/New_York".into(), "America/New_York".into());
    }
    vec![nine, three]
}

/// Moved to eleven in New York, named by three in Berlin.
const BERLIN_THREE: &str = "RECURRENCE-ID;TZID=Europe/Berlin:20261015T150000\r\nDTSTART;TZID=America/New_York:20261015T110000\r\nDTEND;TZID=America/New_York:20261015T120000\r\nSEQUENCE:1\r\n";

/// A `RECURRENCE-ID` in another zone than the event's start is read by the clock of its own zone
/// (#1072): three in Berlin is the occurrence at nine in New York, not the one at three there.
#[test]
fn an_invitation_naming_its_occurrence_in_another_zone_is_about_the_one_it_names() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    serve(&mut s, account, nine_and_three_in_new_york());
    let nine = s.mailbox.events.values().find(|e| e.origin.id == "V1").map(|e| e.id);
    let request = mail(&mut s, account, "REQUEST", "uid-daily", BERLIN_THREE);
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": request}))["event"].as_u64(), nine);
}

/// A copy answered before the JMAP calendar showed it goes by the same rule (#1072): not for the
/// occurrence at three in New York, but for the one at three in Berlin.
#[test]
fn an_occurrence_named_in_another_zone_answered_before_its_calendar_showed_it_goes_for_the_one_it_names() {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    let account = jmap_with_calendar(&mut s);
    let request = mail(&mut s, account, "REQUEST", "uid-daily", BERLIN_THREE);
    run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": false}));
    let copy = |s: &Session| s.mailbox.events.values().any(|e| e.uid == "uid-daily#20261015T150000");
    assert!(copy(&s));
    let mut shown = nine_and_three_in_new_york();
    let three = shown.pop().unwrap();
    read_calendar(&mut s, account, vec![three]);
    assert!(copy(&s), "not taken for the one at three in New York");
    read_calendar(&mut s, account, nine_and_three_in_new_york());
    assert!(!copy(&s));
    let nine = s.mailbox.events.values().find(|e| e.origin.id == "V1").map(|e| e.id);
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["event"].as_u64(), said["answered"]["response"].as_str()), (nine, Some("accepted")), "{said}");
}
