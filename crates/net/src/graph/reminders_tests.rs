// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A reminder dismissed or snoozed here, told to Microsoft's server (#2860), through the strict
//! Graph stand-in. Nothing leaves this machine and everything is invented.

use mailcraft_model::remote::{EventChangeKind, EventFields, EventOp, EventResult, EventTime, EventsUpload};
use mailcraft_model::remote_reminders::{ReminderAction, ReminderDo, ReminderOutcome};
use serde_json::json;

use super::standin::{StandIn, TOKEN};
use super::{EventOptions, push_events_at};

/// Wednesday 2026-10-14, 13:00 UTC.
const NOW: i64 = 1_791_982_800;

fn upload(reminders: Vec<ReminderAction>) -> EventsUpload {
    EventsUpload { account: 3, email: "owner@example.org".into(), reminders, ..Default::default() }
}

fn dismiss(remote: &str) -> ReminderAction {
    ReminderAction { account: 3, remote: remote.into(), at: NOW, ..Default::default() }
}

fn results(outcomes: &[ReminderOutcome]) -> Vec<EventResult> {
    outcomes.iter().map(|o| o.result).collect()
}

#[test]
fn a_dismissal_and_a_snooze_reach_the_event() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let lunch = server.state().add_event(&main, "Lunch", NOW + 3_600);
    let snooze = ReminderAction { action: ReminderDo::Snooze, until: NOW + 600, ..dismiss(&lunch) };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss(&budget), snooze.clone()]), &EventOptions::default());
    assert!(!sent.token_refused && sent.outcomes.is_empty());
    assert_eq!(results(&sent.reminders), [EventResult::Done, EventResult::Done], "{:?}", sent.reminders);
    assert_eq!(sent.reminders[1].action, snooze, "the action comes back with its answer");
    assert_eq!(server.state().reminders, [format!("dismiss:{budget}"), format!("snooze:{lunch}:2026-10-14T13:10:00Z")]);
}

#[test]
fn one_occurrence_of_a_series_is_found_and_the_series_is_left_alone() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let series = server.state().add_event(&main, "Stand-up", NOW);
    {
        let mut state = server.state();
        let stored = state.events.iter_mut().find(|e| e.id == series).unwrap();
        stored.recurrence = Some(json!({"pattern": {"type": "daily", "interval": 1}, "range": {"type": "noEnd", "startDate": "2026-10-14"}}));
    }
    let tomorrow = ReminderAction { account: 3, series: series.clone(), occurrence: NOW + 86_400, at: NOW, ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Done], "{:?}", sent.reminders);
    let done = server.state().reminders.clone();
    assert_eq!(done.len(), 1);
    assert!(done[0].starts_with("dismiss:") && done[0] != format!("dismiss:{series}"), "the occurrence's own id: {done:?}");
    // A time the series has no occurrence at: gone, and nothing is done.
    let never = ReminderAction { account: 3, series, occurrence: NOW + 86_400 + 7 * 3_600, at: NOW, ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![never]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Gone]);
    assert_eq!(server.state().reminders.len(), 1);
}

#[test]
fn what_the_server_no_longer_has_is_gone_and_a_malformed_id_is_refused() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let kept = server.state().add_event(&main, "Budget review", NOW);
    let missing = "AAMkAGQ4NmQ5ZTEzLTk0YTAtNDg2Yy1hYzI5LTk5MDAwMDAwMDAwMA=";
    let actions = vec![dismiss(missing), dismiss("short"), ReminderAction::default(), dismiss(&kept)];
    let sent = push_events_at(&server.url(), TOKEN, &upload(actions), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Gone, EventResult::Refused, EventResult::Refused, EventResult::Done]);
    // What the owner reads says nothing that was sent.
    assert!(sent.reminders.iter().all(|o| !o.error.contains(missing) && !o.error.contains(TOKEN)), "{:?}", sent.reminders);
}

#[test]
fn a_busy_server_is_asked_nothing_more_and_the_upload_says_so() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let lunch = server.state().add_event(&main, "Lunch", NOW + 3_600);
    server.state().fail_next.push(("POST".into(), 503, "ServiceUnavailable".into()));
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss(&budget), dismiss(&lunch)]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Failed], "the second waits, untried");
    assert!(sent.paused && !sent.token_refused);
    assert!(server.state().reminders.is_empty());
    // One the server only refuses says nothing of the kind.
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss("short"), dismiss(&lunch)]), &EventOptions::default());
    assert!(!sent.paused);
    assert_eq!(server.state().reminders, [format!("dismiss:{lunch}")]);
}

#[test]
fn a_refused_sign_in_stops_and_a_shared_mailbox_is_never_told() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let sent = push_events_at(&server.url(), "not-the-token", &upload(vec![dismiss(&budget), dismiss(&budget)]), &EventOptions::default());
    assert!(sent.token_refused && sent.reminders.is_empty());
    let shared = EventOptions { shared: "team@example.org".into(), ..Default::default() };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![dismiss(&budget)]), &shared);
    assert!(sent.reminders.is_empty());
    assert!(server.state().reminders.is_empty());
}

/// The stand-in with a stand-up every day from [`NOW`], and the reminder of tomorrow's.
fn standup() -> (StandIn, ReminderAction) {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let series = server.state().add_event(&main, "Stand-up", NOW);
    let daily = json!({"pattern": {"type": "daily", "interval": 1}, "range": {"type": "noEnd", "startDate": "2026-10-14"}});
    server.state().events.iter_mut().find(|e| e.id == series).unwrap().recurrence = Some(daily);
    (server, ReminderAction { account: 3, series, occurrence: NOW + 86_400, at: NOW, ..Default::default() })
}

/// A change of that occurrence's place, to be found the same way.
fn moved(reminder: &ReminderAction) -> EventOp {
    let fields = EventFields { location: Some("Room 2".into()), ..Default::default() };
    EventOp { kind: EventChangeKind::Update, series: reminder.series.clone(), occurrence: reminder.occurrence, fields, ..Default::default() }
}

/// CodeRabbit on #2863: a server in trouble when the occurrence is asked for hasn't refused the
/// reminder: it is told again later. One that won't say is a refusal, for good. The same for a
/// change to an occurrence.
#[test]
fn an_occurrence_a_server_in_trouble_couldnt_name_is_tried_again() {
    let (server, tomorrow) = standup();
    for (status, result) in [(500, EventResult::Failed), (502, EventResult::Failed), (400, EventResult::Refused)] {
        server.state().fail_next.push(("GET".into(), status, "ErrorInternalServerError".into()));
        let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow.clone()]), &EventOptions::default());
        assert_eq!((results(&sent.reminders), sent.reminders[0].status), (vec![result], status), "{:?}", sent.reminders);
        assert!(!sent.paused, "the rest needn't wait");
        server.state().fail_next.push(("GET".into(), status, "ErrorInternalServerError".into()));
        let change = EventsUpload { ops: vec![moved(&tomorrow)], ..upload(Vec::new()) };
        let sent = push_events_at(&server.url(), TOKEN, &change, &EventOptions::default());
        assert_eq!(sent.outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [result], "{:?}", sent.outcomes);
    }
    assert!(server.state().reminders.is_empty());
    // Asked again, it is told.
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Done]);
}

/// CodeRabbit on #2863: an occurrence that isn't on the first page of the answer is looked for on
/// the next, and is gone only when no page has it. Pages without an end are no answer.
#[test]
fn an_occurrence_is_gone_only_when_no_page_has_it() {
    let (server, tomorrow) = standup();
    let page = |n: usize| {
        let window = "startDateTime=2026-10-14T13%3A00%3A00Z&endDateTime=2026-10-16T13%3A00%3A00Z&%24top=50";
        let next = format!("{}/v1.0/me/events/{}/instances?{window}&page={n}", server.url(), crate::http::encode(&tomorrow.series));
        ("GET".to_string(), 200, json!({"value": [], "@odata.nextLink": next}).to_string())
    };
    let first = page(2);
    server.state().fail_next.push(first);
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow.clone()]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Done], "{:?}", sent.reminders);
    assert_eq!(server.state().reminders.len(), 1);
    let endless: Vec<_> = (2..20).map(page).collect();
    server.state().fail_next.extend(endless);
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Failed], "tried again another time");
    assert_eq!(server.state().reminders.len(), 1);
}

/// CodeRabbit on #2863: when the last change meets a busy server, no reminder is sent after it.
#[test]
fn no_reminder_is_sent_after_a_change_met_a_busy_server() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let fields = EventFields { location: Some("Room 2".into()), ..Default::default() };
    let change = EventOp { kind: EventChangeKind::Update, remote: budget.clone(), fields, ..Default::default() };
    let both = EventsUpload { ops: vec![change], ..upload(vec![dismiss(&budget)]) };
    server.state().fail_next.push(("PATCH".into(), 503, "ServiceUnavailable".into()));
    let sent = push_events_at(&server.url(), TOKEN, &both, &EventOptions::default());
    assert_eq!(sent.outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Failed]);
    assert!(sent.paused && sent.reminders.is_empty() && server.state().reminders.is_empty(), "{:?}", sent.reminders);
    // Once it has time again, both go.
    let sent = push_events_at(&server.url(), TOKEN, &both, &EventOptions::default());
    assert!(!sent.paused);
    assert_eq!((results(&sent.reminders), server.state().reminders.len()), (vec![EventResult::Done], 1));
}

/// benandez on #2863: what the owner answered was the reminder of the start they saw. An event
/// moved since has another, for its new time, and neither a dismissal nor a snooze that waited is
/// told of it. Asked for by its name, and for one occurrence of a series.
#[test]
fn the_reminder_of_an_event_moved_since_is_left_alone() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let dismissal = ReminderAction { start: NOW, ..dismiss(&budget) };
    let snooze = ReminderAction { action: ReminderDo::Snooze, until: NOW + 600, ..dismissal.clone() };
    let both = upload(vec![dismissal, snooze]);
    let sent = push_events_at(&server.url(), TOKEN, &both, &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Done, EventResult::Done], "{:?}", sent.reminders);
    assert_eq!(std::mem::take(&mut server.state().reminders).len(), 2);
    // A minute is a move too.
    for by in [3_600, 60, -60] {
        server.state().events.iter_mut().find(|e| e.id == budget).unwrap().start = NOW + by;
        let sent = push_events_at(&server.url(), TOKEN, &both, &EventOptions::default());
        assert_eq!(results(&sent.reminders), [EventResult::Gone, EventResult::Gone], "nothing left to tell, moved by {by}: {:?}", sent.reminders);
        assert!(server.state().reminders.is_empty() && !sent.paused);
    }

    let (server, tomorrow) = standup();
    let tomorrow = ReminderAction { start: tomorrow.occurrence, ..tomorrow };
    let time = EventTime { start: tomorrow.start + 1_800, end: tomorrow.start + 3_600, all_day: false };
    let later = EventOp { fields: EventFields { time: Some(time), ..Default::default() }, ..moved(&tomorrow) };
    let sent = push_events_at(&server.url(), TOKEN, &EventsUpload { ops: vec![later], ..upload(vec![tomorrow]) }, &EventOptions::default());
    assert_eq!(sent.outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Done], "{:?}", sent.outcomes);
    assert_eq!(results(&sent.reminders), [EventResult::Gone], "{:?}", sent.reminders);
    assert!(server.state().reminders.is_empty());
}

/// A whole day starts at midnight where the event was made, which is another instant than the
/// midnight its day is known by here: it is the day that is compared.
#[test]
fn a_whole_day_is_compared_by_its_day_wherever_it_was_made() {
    // Midnight of the 14th, UTC; in Auckland, 13 hours ahead then, it came 13 hours before.
    let day = NOW - 13 * 3_600;
    for (zone, midnight) in [("UTC", day), ("New Zealand Standard Time", day - 13 * 3_600), ("Eastern Standard Time", day + 4 * 3_600)] {
        let server = StandIn::start().unwrap();
        let main = server.state().main_calendar();
        let fair = server.state().add_event(&main, "Trade fair", midnight);
        {
            let mut state = server.state();
            let stored = state.events.iter_mut().find(|e| e.id == fair).unwrap();
            (stored.all_day, stored.zone, stored.end) = (true, zone.into(), midnight + 86_400);
        }
        let dismissal = upload(vec![ReminderAction { start: day, ..dismiss(&fair) }]);
        let sent = push_events_at(&server.url(), TOKEN, &dismissal, &EventOptions::default());
        assert_eq!(results(&sent.reminders), [EventResult::Done], "{zone}: {:?}", sent.reminders);
        for by in [86_400, -86_400] {
            server.state().events.iter_mut().find(|e| e.id == fair).unwrap().start = midnight + by;
            let sent = push_events_at(&server.url(), TOKEN, &dismissal, &EventOptions::default());
            assert_eq!(results(&sent.reminders), [EventResult::Gone], "{zone}, moved by {by}: {:?}", sent.reminders);
        }
        assert_eq!(server.state().reminders.len(), 1, "{zone}");
    }
}

/// CodeRabbit on #2863: an occurrence of a whole-day series is found by its day wherever the series
/// was made, for its reminder and for a change to it: a day of Auckland's begins nearer to the
/// midnight, UTC, that the day before is known by.
#[test]
fn a_whole_day_occurrence_is_found_by_its_day_wherever_it_was_made() {
    let day = NOW - 13 * 3_600;
    for (zone, midnight) in [("UTC", day), ("New Zealand Standard Time", day - 13 * 3_600), ("Eastern Standard Time", day + 4 * 3_600)] {
        let (server, reminder) = standup();
        {
            let mut state = server.state();
            let series = state.events.iter_mut().find(|e| e.id == reminder.series).unwrap();
            (series.all_day, series.zone, series.start, series.end) = (true, zone.into(), midnight, midnight + 86_400);
        }
        let tomorrow = ReminderAction { occurrence: day + 86_400, start: day + 86_400, ..reminder };
        let sent = push_events_at(&server.url(), TOKEN, &upload(vec![tomorrow.clone()]), &EventOptions::default());
        assert_eq!(results(&sent.reminders), [EventResult::Done], "{zone}: {:?}", sent.reminders);
        let change = EventsUpload { ops: vec![moved(&tomorrow)], ..upload(Vec::new()) };
        let sent = push_events_at(&server.url(), TOKEN, &change, &EventOptions::default());
        assert_eq!(sent.outcomes.iter().map(|o| o.result).collect::<Vec<_>>(), [EventResult::Done], "{zone}: {:?}", sent.outcomes);
        let state = server.state();
        let changed: Vec<_> = state.events.iter().filter(|e| !e.series.is_empty()).collect();
        assert_eq!(changed.iter().map(|e| (e.original, e.location.as_str())).collect::<Vec<_>>(), [(midnight + 86_400, "Room 2")], "{zone}");
        assert_eq!(state.reminders, [format!("dismiss:{}", changed[0].id)], "{zone}: tomorrow's too");
    }
}

/// An event that couldn't be asked when it starts is told later, as when the reminder itself met
/// that answer; one the server no longer has is gone; and an id that is a step up a path is
/// refused with nothing asked.
#[test]
fn an_event_that_couldnt_be_asked_first_is_told_later() {
    let server = StandIn::start().unwrap();
    let main = server.state().main_calendar();
    let budget = server.state().add_event(&main, "Budget review", NOW);
    let dismissal = upload(vec![ReminderAction { start: NOW, ..dismiss(&budget) }]);
    for (status, result, paused) in [(503, EventResult::Failed, true), (500, EventResult::Failed, false), (404, EventResult::Gone, false)] {
        server.state().fail_next.push(("GET".into(), status, "ServiceUnavailable".into()));
        let sent = push_events_at(&server.url(), TOKEN, &dismissal, &EventOptions::default());
        assert_eq!((results(&sent.reminders), sent.paused), (vec![result], paused), "{status}: {:?}", sent.reminders);
    }
    server.state().fail_next.push(("GET".into(), 401, "InvalidAuthenticationToken".into()));
    let sent = push_events_at(&server.url(), TOKEN, &dismissal, &EventOptions::default());
    assert!(sent.token_refused && sent.reminders.is_empty());
    assert!(server.state().reminders.is_empty());
    let asked = server.state().requests.len();
    let up = ReminderAction { start: NOW, ..dismiss("..") };
    let sent = push_events_at(&server.url(), TOKEN, &upload(vec![up, dismiss(".")]), &EventOptions::default());
    assert_eq!(results(&sent.reminders), [EventResult::Refused, EventResult::Refused]);
    assert_eq!(server.state().requests.len(), asked, "nothing is asked");
}
