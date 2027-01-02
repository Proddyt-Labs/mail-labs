// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An undo or a redo after the computer was carried to another zone leaves a subscribed
//! calendar's events at the times its file gives (#1709). The undo keeps those events as they are
//! now (`subscribed_stay`), while the rest of what it puts back is by the step's clock and is
//! moved to this zone's by the settle that follows (`Session::settle_zone`): the subscribed ones
//! must not be moved a second time. One that happens once, a series in UTC whose day in New York
//! is the day before (with a day it skips), a series with no zone of its own, and events at a
//! time the clocks show twice, all through the real commands, in a session carried from New York
//! to London (and on to Tokyo); and one on the last day a date can name, at times the step's clock
//! can't show, in a session set from an hour ahead of UTC to UTC, and again, selected, in one set
//! from fourteen hours ahead of UTC to twelve behind, where the selection must be dated by the day
//! the event is put back on. And the redo an undo after a move leaves doesn't count the subscribed
//! calendar's events among those it changes.

use mailcraft_model::{Event, Id};
use mailcraft_time::{Date, DateTime, Timestamp, Zone, format_iso_utc};
use serde_json::{Value, json};

use crate::Session;

/// An instant, by the clock in UTC.
fn at(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> Timestamp {
    DateTime::new(Date::new(year, month, day).unwrap(), hour, minute, 0).unwrap().to_timestamp(0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

const ADDRESS: &str = "webcal://cal.example.org/club/basic.ics";

/// "Match one", at 10:00 UTC on Thursday 15 October 2026 (06:00 in New York, 11:00 in London):
/// the issue's event.
const MATCH_ONE: &str = "UID:u-1\r\nSUMMARY:Match one\r\nDTSTART:20261015T100000Z\r\nDTEND:20261015T120000Z\r\n";

/// "Training", every Thursday at 02:30 UTC (the Wednesday evening before in New York), six times,
/// but not on 29 October.
const TRAINING: &str =
    "UID:u-2\r\nSUMMARY:Training\r\nDTSTART:20261015T023000Z\r\nDTEND:20261015T040000Z\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:20261029T023000Z\r\n";

/// "Club night", every Thursday at 19:00 by the clock the calendar is shown in (the file names no
/// zone), six times, but not on 12 November. On 29 October London has left summer time and New
/// York has not yet: by which clock it repeats shows there.
const CLUB_NIGHT: &str =
    "UID:u-3\r\nSUMMARY:Club night\r\nDTSTART:20261015T190000\r\nDTEND:20261015T220000\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:20261112T190000\r\n";

fn ics(events: &[&str]) -> String {
    let mut text = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//EN\r\n");
    for event in events {
        text.push_str("BEGIN:VEVENT\r\n");
        text.push_str(event);
        text.push_str("END:VEVENT\r\n");
    }
    text.push_str("END:VCALENDAR\r\n");
    text
}

/// A subscribed calendar's file, come down as a host brings it.
fn came(s: &mut Session, calendar: Id, text: &str, etag: &str) {
    let outcome = json!({"kind": "changed", "text": text, "etag": etag, "lastModified": "Tue, 03 Nov 2026 10:00:00 GMT"});
    run(s, "sync.applySubscription", json!({"calendar": calendar, "outcome": outcome}));
}

/// The publisher's server says the file hasn't changed (it was asked with `If-None-Match`).
fn unchanged(s: &mut Session, calendar: Id) {
    run(s, "sync.applySubscription", json!({"calendar": calendar, "outcome": {"kind": "notModified"}}));
}

/// The sample mailbox on Wednesday 2026-10-14, 16:00 UTC, on a computer in New York, subscribed to
/// a calendar whose file holds `events`. Answers the session and the calendar.
fn subscribed(events: &[&str]) -> (Session, Id) {
    let now = at(2026, 10, 14, 16, 0);
    let mut s = Session::in_zone(crate::sample::mailbox(now, -240), now, Zone::named("America/New_York").unwrap());
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "America/New_York");
    let calendar = run(&mut s, "calendar.subscribe", json!({"address": ADDRESS}))["id"].as_u64().unwrap();
    came(&mut s, calendar, &ics(events), "\"1\"");
    // What was there before the owner did anything is not a step to undo.
    s.forget_history();
    (s, calendar)
}

/// The owner's own appointment the step leaves alone.
fn own(s: &Session) -> Id {
    s.mailbox.events.values().find(|e| e.origin.is_local() && e.recurrence.is_none() && e.attendees.is_empty()).map(|e| e.id).unwrap()
}

/// The step: "Lunch here", 15 October at 12:00, in the owner's own calendar.
fn lunch(s: &mut Session) {
    let calendar = s.mailbox.event(own(s)).map(|e| e.calendar).unwrap();
    run(s, "calendar.new", json!({"title": "Lunch here", "start": "2026-10-15T12:00", "calendar": calendar}));
}

fn has_lunch(s: &Session) -> bool {
    s.mailbox.events.values().any(|e| e.title == "Lunch here")
}

fn called(s: &Session, title: &str) -> Event {
    let found = s.mailbox.events.values().find(|e| e.title == title);
    found.map(|e| e.as_ref().clone()).unwrap_or_else(|| panic!("no event {title}"))
}

/// When each time the event called `title` happens from October to the end of November 2026
/// starts, read by the clock of the zone the mailbox's times are written in.
fn starts(s: &Session, title: &str) -> Vec<Timestamp> {
    let zone = s.mailbox.written_in().unwrap();
    let here = |instant: Timestamp| zone.offset_at(instant);
    let e = called(s, title);
    let (from, to) = (Date::new(2026, 10, 1).unwrap(), Date::new(2026, 11, 30).unwrap());
    e.occurrences_in(from, to, &here).iter().map(|o| e.occurrence_instant(o.day, &here)).collect()
}

/// When the owner's appointment `id` starts.
fn own_start(s: &Session, id: Id) -> Timestamp {
    let zone = s.mailbox.written_in().unwrap();
    s.mailbox.event(id).unwrap().instants(&|instant| zone.offset_at(instant)).0
}

/// What the file's events read as when it came down in New York: the times of each.
fn as_the_file_says() -> Vec<(&'static str, Vec<Timestamp>)> {
    vec![
        ("Match one", vec![at(2026, 10, 15, 10, 0)]),
        (
            "Training",
            vec![at(2026, 10, 15, 2, 30), at(2026, 10, 22, 2, 30), at(2026, 11, 5, 2, 30), at(2026, 11, 12, 2, 30), at(2026, 11, 19, 2, 30)],
        ),
        // 19:00 in New York: four hours behind UTC until 1 November, five after.
        (
            "Club night",
            vec![at(2026, 10, 15, 23, 0), at(2026, 10, 22, 23, 0), at(2026, 10, 29, 23, 0), at(2026, 11, 6, 0, 0), at(2026, 11, 20, 0, 0)],
        ),
    ]
}

/// Each event of `want` starts at its times; every one that doesn't is said.
fn check(s: &Session, label: &str, want: &[(&str, Vec<Timestamp>)]) {
    let wrong: Vec<String> = want
        .iter()
        .filter_map(|(title, times)| {
            let got = starts(s, title);
            (got != *times).then(|| format!("{title}: starts at {got:?}, not {times:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{label}: {wrong:#?}");
}

#[test]
fn an_undo_after_a_move_to_another_zone_leaves_a_subscribed_calendars_events_where_its_file_puts_them() {
    // The issue's steps: the appointment is made in New York, the computer is taken to London, and
    // the undo takes the appointment away again. Whether a frame showed the calendar in London's
    // time before the undo (the zone settled) or not, the file's events stay at its times.
    for settled in [true, false] {
        let (mut s, calendar) = subscribed(&[MATCH_ONE, TRAINING, CLUB_NIGHT]);
        let want = as_the_file_says();
        check(&s, "in New York", &want);
        // 1792058400: 2026-10-15 10:00 UTC, as the issue has it.
        assert_eq!(starts(&s, "Match one"), [1_792_058_400]);
        let mine = own(&s);
        let mine_at = own_start(&s, mine);
        lunch(&mut s);
        s.clock.zone = Zone::named("Europe/London");
        if settled {
            s.settle_zone();
            assert_eq!(s.mailbox.zone, "Europe/London");
            check(&s, "in London before the undo", &want);
        }
        run(&mut s, "edit.undo", json!({}));
        let label = format!("undone in London, settled before: {settled}");
        assert!(!has_lunch(&s), "{label}: the undo left the appointment");
        assert_eq!(s.mailbox.zone, "Europe/London", "{label}");
        check(&s, &label, &want);
        assert_eq!(own_start(&s, mine), mine_at, "{label}: the owner's own appointment moved");
        // The publisher's server says the file hasn't changed: nothing moves.
        unchanged(&mut s, calendar);
        check(&s, &format!("{label}, then not modified"), &want);
        // On to Tokyo, not settled yet, and the redo: the appointment comes back, and the file's
        // events are where they were.
        s.clock.zone = Zone::named("Asia/Tokyo");
        run(&mut s, "edit.redo", json!({}));
        let label = format!("redone in Tokyo, settled before the undo: {settled}");
        assert!(has_lunch(&s), "{label}: the redo left out the appointment");
        assert_eq!(s.mailbox.zone, "Asia/Tokyo", "{label}");
        check(&s, &label, &want);
        assert_eq!(own_start(&s, mine), mine_at, "{label}: the owner's own appointment moved");
    }
}

#[test]
fn a_redo_after_a_move_to_another_zone_leaves_a_subscribed_calendars_events_where_its_file_puts_them() {
    // Made and undone in New York, then the computer is taken to London: the redo, too, puts back
    // a mailbox by New York's clock.
    for settled in [true, false] {
        let (mut s, _) = subscribed(&[MATCH_ONE, TRAINING, CLUB_NIGHT]);
        let want = as_the_file_says();
        let mine = own(&s);
        let mine_at = own_start(&s, mine);
        lunch(&mut s);
        run(&mut s, "edit.undo", json!({}));
        assert!(!has_lunch(&s));
        check(&s, "undone in New York", &want);
        s.clock.zone = Zone::named("Europe/London");
        if settled {
            s.settle_zone();
        }
        run(&mut s, "edit.redo", json!({}));
        let label = format!("redone in London, settled before: {settled}");
        assert!(has_lunch(&s), "{label}: the redo left out the appointment");
        assert_eq!(s.mailbox.zone, "Europe/London", "{label}");
        check(&s, &label, &want);
        assert_eq!(own_start(&s, mine), mine_at, "{label}: the owner's own appointment moved");
    }
}

#[test]
fn a_series_without_a_zone_of_its_own_keeps_its_times_and_its_clock_through_an_undo_after_a_move() {
    // The file comes down again in London after the move, now with "Club night": read there, the
    // series has no zone of its own and repeats by London's clock. The undo puts back a mailbox by
    // New York's clock; the series must come through it at the same times, still by London's
    // clock (on 29 October, by New York's, it would be an hour early), and skipping the same day.
    let (mut s, calendar) = subscribed(&[MATCH_ONE]);
    lunch(&mut s);
    s.clock.zone = Zone::named("Europe/London");
    s.settle_zone();
    came(&mut s, calendar, &ics(&[MATCH_ONE, CLUB_NIGHT]), "\"2\"");
    let before = called(&s, "Club night");
    assert!(before.zone().is_none(), "read in London, the series has a zone of its own: {:?}", before.start_zone);
    // 19:00 in London: an hour ahead of UTC until 25 October.
    let want = vec![
        ("Match one", vec![at(2026, 10, 15, 10, 0)]),
        (
            "Club night",
            vec![at(2026, 10, 15, 18, 0), at(2026, 10, 22, 18, 0), at(2026, 10, 29, 19, 0), at(2026, 11, 5, 19, 0), at(2026, 11, 19, 19, 0)],
        ),
    ];
    check(&s, "in London", &want);
    run(&mut s, "edit.undo", json!({}));
    assert!(!has_lunch(&s), "the undo left the appointment");
    check(&s, "undone in London", &want);
    let after = called(&s, "Club night");
    assert_eq!(after.exceptions, before.exceptions, "the day it skips");
    assert_eq!((after.start, after.end, after.recurrence.clone()), (before.start, before.end, before.recurrence.clone()));
    // It repeats by London's clock still: with none of its own, or London's as its own.
    let london = Zone::named("Europe/London").unwrap();
    assert!(after.zone().is_none_or(|zone| zone == london), "the series repeats by {:?}", after.start_zone);
    // And the redo, from Tokyo.
    s.clock.zone = Zone::named("Asia/Tokyo");
    run(&mut s, "edit.redo", json!({}));
    assert!(has_lunch(&s), "the redo left out the appointment");
    check(&s, "redone in Tokyo", &want);
}

/// Events of a quarter of an hour at 01:30, a time the clocks show twice the night they go back:
/// in New York on Sunday 1 November (05:30 UTC the first time, 06:30 the second) and in London on
/// Sunday 25 October (00:30 and 01:30 UTC). Each with when its file says it starts and ends.
fn shown_twice() -> Vec<(&'static str, (Timestamp, Timestamp))> {
    let quarter = |start: Timestamp| (start, start + 15 * 60);
    vec![
        ("New York's first 01:30", quarter(at(2026, 11, 1, 5, 30))),
        ("New York's second 01:30", quarter(at(2026, 11, 1, 6, 30))),
        ("London's first 01:30", quarter(at(2026, 10, 25, 0, 30))),
        ("London's second 01:30", quarter(at(2026, 10, 25, 1, 30))),
    ]
}

/// The events of [`shown_twice`] as a file writes them.
fn shown_twice_in_a_file() -> Vec<String> {
    let utc = |instant: Timestamp| format_iso_utc(instant).replace(['-', ':'], "");
    let event = |(n, (title, (start, end))): (usize, (&str, (Timestamp, Timestamp)))| {
        format!("UID:t-{n}\r\nSUMMARY:{title}\r\nDTSTART:{}\r\nDTEND:{}\r\n", utc(start), utc(end))
    };
    shown_twice().into_iter().enumerate().map(event).collect()
}

/// When the event called `title`, which happens once, starts and ends.
fn instants(s: &Session, title: &str) -> (Timestamp, Timestamp) {
    let zone = s.mailbox.written_in().unwrap();
    called(s, title).instants(&|instant| zone.offset_at(instant))
}

/// Each event of [`shown_twice`] starts and ends at its file's times; every one that doesn't is
/// said.
fn check_shown_twice(s: &Session, label: &str) {
    let wrong: Vec<String> = shown_twice()
        .into_iter()
        .filter_map(|(title, want)| {
            let got = instants(s, title);
            (got != want).then(|| format!("{title}: at {got:?}, not {want:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{label}: {wrong:#?}");
}

#[test]
fn an_undo_after_a_move_keeps_a_subscribed_event_at_a_time_the_clocks_show_twice_at_its_instant() {
    // The step is by New York's clock, and after the move to London the undo puts the file's
    // events back by that clock: the second 01:30 there must come back as the second, not an hour
    // early. One at a time London's clocks show twice keeps which of the two it is as well.
    for settled in [true, false] {
        let file = shown_twice_in_a_file();
        let (mut s, _) = subscribed(&file.iter().map(String::as_str).collect::<Vec<_>>());
        check_shown_twice(&s, "in New York");
        assert!(called(&s, "New York's second 01:30").start_repeated, "in New York, the second 01:30 is not kept as the second");
        lunch(&mut s);
        s.clock.zone = Zone::named("Europe/London");
        if settled {
            s.settle_zone();
            check_shown_twice(&s, "in London before the undo");
        }
        run(&mut s, "edit.undo", json!({}));
        let label = format!("undone in London, settled before: {settled}");
        assert!(!has_lunch(&s), "{label}: the undo left the appointment");
        assert_eq!(s.mailbox.zone, "Europe/London", "{label}");
        check_shown_twice(&s, &label);
        // And the redo, from Tokyo.
        s.clock.zone = Zone::named("Asia/Tokyo");
        run(&mut s, "edit.redo", json!({}));
        let label = format!("redone in Tokyo, settled before the undo: {settled}");
        assert!(has_lunch(&s), "{label}: the redo left out the appointment");
        check_shown_twice(&s, &label);
    }
}

/// "Last quarter", from 23:30 to 23:45 UTC on 31 December 9999: times a clock an hour ahead of
/// UTC can't show, its next day being past the last day a date can name.
const LAST_QUARTER: &str = "UID:u-9\r\nSUMMARY:Last quarter\r\nDTSTART:99991231T233000Z\r\nDTEND:99991231T234500Z\r\n";

/// The sample mailbox on a computer an hour ahead of UTC, subscribed to a calendar with "Match
/// one" in it; the step is "Lunch here", undone too when `undone`. Then the computer is set to UTC
/// and the file comes down again with "Last quarter". Answers the session.
fn an_hour_ahead_then_utc(undone: bool) -> Session {
    let now = at(2026, 10, 14, 16, 0);
    let mut s = Session::in_zone(crate::sample::mailbox(now, 60), now, Zone::named("UTC+01:00").unwrap());
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "UTC+01:00");
    let calendar = run(&mut s, "calendar.subscribe", json!({"address": ADDRESS}))["id"].as_u64().unwrap();
    came(&mut s, calendar, &ics(&[MATCH_ONE]), "\"1\"");
    s.forget_history();
    lunch(&mut s);
    if undone {
        run(&mut s, "edit.undo", json!({}));
        assert!(!has_lunch(&s));
    }
    s.clock.zone = Some(Zone::UTC);
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "UTC");
    came(&mut s, calendar, &ics(&[MATCH_ONE, LAST_QUARTER]), "\"2\"");
    assert_eq!(instants(&s, "Last quarter"), (at(9999, 12, 31, 23, 30), at(9999, 12, 31, 23, 45)), "in UTC");
    s
}

#[test]
fn an_undo_or_redo_after_a_move_keeps_a_subscribed_event_the_steps_clock_cannot_show_at_its_times() {
    // The step's mailbox is by the clock an hour ahead, which can't show the file's last event:
    // it must come through the undo (and the redo) at the times its file gives, a quarter of an
    // hour long, not at the last second that clock can show, moved back an hour by the settle.
    let want = (at(9999, 12, 31, 23, 30), at(9999, 12, 31, 23, 45));
    let mut s = an_hour_ahead_then_utc(false);
    run(&mut s, "edit.undo", json!({}));
    assert!(!has_lunch(&s), "the undo left the appointment");
    assert_eq!(s.mailbox.zone, "UTC");
    assert_eq!(instants(&s, "Last quarter"), want, "undone");
    assert_eq!(instants(&s, "Match one"), (at(2026, 10, 15, 10, 0), at(2026, 10, 15, 12, 0)), "undone");
    let mut s = an_hour_ahead_then_utc(true);
    run(&mut s, "edit.redo", json!({}));
    assert!(has_lunch(&s), "the redo left out the appointment");
    assert_eq!(s.mailbox.zone, "UTC");
    assert_eq!(instants(&s, "Last quarter"), want, "redone");
    assert_eq!(instants(&s, "Match one"), (at(2026, 10, 15, 10, 0), at(2026, 10, 15, 12, 0)), "redone");
}

/// "Last quarter" as the file has it first, a day earlier: from 23:30 to 23:45 UTC on 30 December
/// 9999, times every clock can show.
const LAST_QUARTER_A_DAY_EARLIER: &str = "UID:u-9\r\nSUMMARY:Last quarter\r\nDTSTART:99991230T233000Z\r\nDTEND:99991230T234500Z\r\n";

/// The sample mailbox on a computer fourteen hours ahead of UTC, subscribed to a calendar with
/// "Last quarter" a day earlier than its last times in it, the event selected when the step
/// ("Lunch here") is taken and, when `undone`, when it is undone. Then the computer is set to
/// twelve hours behind UTC and the file comes down again with "Last quarter" at its last times:
/// from 11:30 on 31 December 9999 by that clock. Answers the session and the event.
fn far_ahead_then_far_behind(undone: bool) -> (Session, Id) {
    let now = at(2026, 10, 14, 16, 0);
    let mut s = Session::in_zone(crate::sample::mailbox(now, 14 * 60), now, Zone::named("UTC+14:00").unwrap());
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "UTC+14:00");
    let calendar = run(&mut s, "calendar.subscribe", json!({"address": ADDRESS}))["id"].as_u64().unwrap();
    came(&mut s, calendar, &ics(&[MATCH_ONE, LAST_QUARTER_A_DAY_EARLIER]), "\"1\"");
    s.forget_history();
    let quarter = called(&s, "Last quarter").id;
    let select = |s: &mut Session| run(s, "calendar.select", json!({"items": [{"id": quarter}]}));
    select(&mut s);
    lunch(&mut s);
    if undone {
        select(&mut s);
        run(&mut s, "edit.undo", json!({}));
        assert!(!has_lunch(&s));
    }
    s.clock.zone = Zone::named("UTC-12:00");
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "UTC-12:00");
    came(&mut s, calendar, &ics(&[MATCH_ONE, LAST_QUARTER]), "\"2\"");
    assert_eq!(called(&s, "Last quarter").id, quarter, "the file's event keeps its id");
    assert_eq!(instants(&s, "Last quarter"), (at(9999, 12, 31, 23, 30), at(9999, 12, 31, 23, 45)), "twelve hours behind UTC");
    (s, quarter)
}

#[test]
fn an_undo_or_redo_after_a_move_dates_a_selected_subscribed_event_by_the_day_it_is_put_back_on() {
    // The step's selection has "Last quarter" in it, and the step's clock is twenty-six hours ahead
    // of this one: its last times came through the settle at the last second that clock shows,
    // 21:59:59 on 30 December by this one, before the undo put them back as they are, on 31
    // December. The selected event's date is the day it is on.
    let day = Date::new(9999, 12, 31).unwrap();
    for undo in [true, false] {
        let (mut s, quarter) = far_ahead_then_far_behind(!undo);
        run(&mut s, if undo { "edit.undo" } else { "edit.redo" }, json!({}));
        let label = if undo { "undone" } else { "redone" };
        assert_eq!(has_lunch(&s), !undo, "{label}: the appointment");
        assert_eq!(s.mailbox.zone, "UTC-12:00", "{label}");
        assert_eq!(instants(&s, "Last quarter"), (at(9999, 12, 31, 23, 30), at(9999, 12, 31, 23, 45)), "{label}");
        assert_eq!(s.mailbox.event(quarter).map(|e| e.start.date), Some(day), "{label}: the event's day");
        assert_eq!((s.sel.event, s.sel.event_day), (Some(quarter), Some(day)), "{label}: the selection");
    }
}

#[test]
fn an_undo_after_a_move_leaves_a_subscribed_calendars_events_out_of_what_its_redo_changes() {
    // The undo puts the file's events back by the step's clock only for the settle that follows
    // to move them: they are now's, never the redo's to put back, and must not count among the
    // events the redo changes (Martin's note on #2731). The appointment the undo took away does.
    let (mut s, calendar) = subscribed(&[MATCH_ONE, TRAINING, CLUB_NIGHT]);
    let theirs: Vec<Id> = s.mailbox.events.values().filter(|e| e.calendar == calendar).map(|e| e.id).collect();
    assert_eq!(theirs.len(), 3, "the file's events");
    lunch(&mut s);
    let made = called(&s, "Lunch here").id;
    s.clock.zone = Zone::named("Europe/London");
    s.settle_zone();
    assert_eq!(s.mailbox.zone, "Europe/London");
    run(&mut s, "edit.undo", json!({}));
    assert!(!has_lunch(&s), "the undo left the appointment");
    let redo = &s.redo.last().unwrap().touched;
    let counted: Vec<&Id> = theirs.iter().filter(|id| redo.changed_events.contains(id)).collect();
    assert!(counted.is_empty(), "the redo counts the subscribed calendar's events {counted:?} as its own");
    assert!(redo.changed_events.contains(&made), "the redo doesn't count the appointment as its own");
}
