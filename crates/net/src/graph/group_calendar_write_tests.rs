// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing to the calendar of a Microsoft 365 group opened by address (#2353), held against
//! the stand-in: every change goes to `/groups/{id}/…` and nowhere else, is asked again once (and
//! only once) when Graph calls a just-made event's id malformed, waits to be tried later when it
//! still does, and is denied when the token may only read groups or the owner isn't a member; no
//! event id climbs the path. Which groups the owner is a member of is asked in one request, and an
//! answer that isn't one is no answer. Every address is invented.

use mailcraft_model::remote::{EventReminder, opened_id};
use mailcraft_time::Timestamp;

use super::people::member_of_at;
use super::standin::{StandIn, TOKEN};
use super::*;

const NOW: Timestamp = 1_790_100_000;
const TEAM: &str = "team@example.org";

fn made(title: &str, token: &str) -> EventOp {
    EventOp {
        kind: EventChangeKind::Create,
        event: 1,
        token: token.into(),
        calendar: opened_id(TEAM),
        fields: EventFields {
            title: Some(title.into()),
            time: Some(EventTime { start: NOW + 3_600, end: NOW + 7_200, all_day: false }),
            reminder: Some(EventReminder { on: true, minutes: 15 }),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn push(server: &StandIn, group: &str, ops: Vec<EventOp>) -> Vec<EventOutcome> {
    let upload = EventsUpload { account: 4, email: "ada@example.org".into(), ops, ..Default::default() };
    let uploaded = push_events_at(&server.url(), TOKEN, &upload, &EventOptions { group: group.into(), ..Default::default() });
    assert!(!uploaded.token_refused);
    uploaded.outcomes
}

fn writes(server: &StandIn) -> Vec<String> {
    server.state().requests.iter().filter(|a| a.method != "GET").map(|a| format!("{} /{}", a.method, a.path.join("/"))).collect()
}

fn titles(server: &StandIn, group: &str) -> Vec<String> {
    let query = EventsQuery { calendar: opened_id(TEAM), from: NOW - 86_400, to: NOW + 86_400, group: group.into(), ..Default::default() };
    events_in_at(&server.url(), TOKEN, &query).unwrap().events.into_iter().map(|event| event.title).collect()
}

#[test]
fn a_groups_events_are_made_changed_and_deleted_at_the_group() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    let outcomes = push(&server, &id, vec![made("Sam: Off", "0f3c1d2e-aaaa-4bbb-8ccc-000000000001")]);
    assert_eq!(outcomes[0].result, EventResult::Done, "{}", outcomes[0].error);
    let remote = outcomes[0].remote.clone();
    let change = EventOp {
        kind: EventChangeKind::Update,
        event: 1,
        remote: remote.clone(),
        calendar: opened_id(TEAM),
        fields: EventFields { title: Some("Sam: Off (half day)".into()), ..Default::default() },
        ..Default::default()
    };
    assert_eq!(push(&server, &id, vec![change])[0].result, EventResult::Done);
    assert_eq!(titles(&server, &id), ["Sam: Off (half day)"]);
    let gone = EventOp { kind: EventChangeKind::Delete, event: 1, remote, calendar: opened_id(TEAM), ..Default::default() };
    assert_eq!(push(&server, &id, vec![gone])[0].result, EventResult::Done);
    assert!(titles(&server, &id).is_empty());
    let written = writes(&server);
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(written.iter().all(|line| line.contains(&format!("/v1.0/groups/{id}/events"))), "{written:?}");
}

#[test]
fn a_change_graph_calls_malformed_just_after_the_event_was_made_is_asked_again_once() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    let remote = push(&server, &id, vec![made("Rota", "0f3c1d2e-aaaa-4bbb-8ccc-000000000002")])[0].remote.clone();
    server.state().fail_next.push(("DELETE".into(), 400, "ErrorInvalidIdMalformed".into()));
    let gone = EventOp { kind: EventChangeKind::Delete, event: 1, remote: remote.clone(), calendar: opened_id(TEAM), ..Default::default() };
    assert_eq!(push(&server, &id, vec![gone.clone()])[0].result, EventResult::Done);
    assert_eq!(writes(&server).iter().filter(|line| line.starts_with("DELETE")).count(), 2);
    // Twice: once is a moment, twice is not settled yet. It fails, to be tried again later, and
    // nothing else is asked of it now (a change of a whole day, which a 400 about its zone would
    // ask again in UTC, included).
    let again = push(&server, &id, vec![made("Rota", "0f3c1d2e-aaaa-4bbb-8ccc-000000000003")])[0].remote.clone();
    for _ in 0..2 {
        server.state().fail_next.push(("PATCH".into(), 400, "ErrorInvalidIdMalformed".into()));
    }
    let day = EventTime { start: NOW + 86_400, end: NOW + 2 * 86_400, all_day: true };
    let change = EventOp { kind: EventChangeKind::Update, remote: again, fields: EventFields { time: Some(day), ..Default::default() }, ..gone };
    assert_eq!(push(&server, &id, vec![change.clone()])[0].result, EventResult::Failed);
    assert_eq!(writes(&server).iter().filter(|line| line.starts_with("PATCH")).count(), 2);
    // Tried later, once it has settled: made.
    assert_eq!(push(&server, &id, vec![change.clone()])[0].result, EventResult::Done);
    // Any other refusal after the second asking is the answer: refused, and asked no more.
    server.state().fail_next.push(("PATCH".into(), 400, "ErrorInvalidIdMalformed".into()));
    server.state().fail_next.push(("PATCH".into(), 400, "ErrorInvalidRequest".into()));
    assert_eq!(push(&server, &id, vec![change])[0].result, EventResult::Refused);
    assert_eq!(writes(&server).iter().filter(|line| line.starts_with("PATCH")).count(), 5);
}

#[test]
fn an_upload_waits_once_however_many_of_its_events_have_not_settled() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    let makes = (1..=3).map(|n| made(&format!("Rota {n}"), &format!("0f3c1d2e-aaaa-4bbb-8ccc-00000000001{n}"))).collect();
    let gone: Vec<EventOp> = push(&server, &id, makes)
        .into_iter()
        .map(|made| EventOp { kind: EventChangeKind::Delete, event: 1, remote: made.remote, calendar: opened_id(TEAM), ..Default::default() })
        .collect();
    let deletes = |server: &StandIn| writes(server).iter().filter(|line| line.starts_with("DELETE")).count();
    // None has settled: the first is asked again, the others only once, and all wait for later.
    for _ in 0..4 {
        server.state().fail_next.push(("DELETE".into(), 400, "ErrorInvalidIdMalformed".into()));
    }
    assert!(push(&server, &id, gone.clone()).iter().all(|outcome| outcome.result == EventResult::Failed));
    assert_eq!(deletes(&server), 4);
    // The next upload has a wait of its own, and they go through.
    server.state().fail_next.push(("DELETE".into(), 400, "ErrorInvalidIdMalformed".into()));
    assert!(push(&server, &id, gone).iter().all(|outcome| outcome.result == EventResult::Done));
    assert_eq!(deletes(&server), 8);
    assert!(titles(&server, &id).is_empty());
}

#[test]
fn an_id_that_climbs_the_path_is_never_sent() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    let up = EventOp { kind: EventChangeKind::Delete, remote: "..".into(), calendar: opened_id(TEAM), ..Default::default() };
    let series = EventOp { kind: EventChangeKind::Delete, series: ".".into(), occurrence: NOW, calendar: opened_id(TEAM), ..Default::default() };
    let outcomes = push(&server, &id, vec![up, series]);
    assert!(outcomes.iter().all(|outcome| outcome.result == EventResult::Refused), "{outcomes:?}");
    assert!(server.state().requests.is_empty(), "{:?}", writes(&server));
}

#[test]
fn a_groups_calendar_is_denied_to_a_token_that_only_reads_groups_and_to_somebody_not_in_it() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().groups_read_only = true;
    assert_eq!(push(&server, &id, vec![made("Off", "0f3c1d2e-aaaa-4bbb-8ccc-000000000004")])[0].result, EventResult::Denied);
    server.state().groups_read_only = false;
    if let Some(group) = server.state().person(TEAM) {
        group.member = false;
    }
    assert_eq!(push(&server, &id, vec![made("Off", "0f3c1d2e-aaaa-4bbb-8ccc-000000000005")])[0].result, EventResult::Denied);
    assert!(titles(&server, &id).is_empty());
}

#[test]
fn a_groups_upload_writes_nothing_but_the_groups_calendar() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    // The owner's own calendar: not from a group's upload.
    let own = EventOp { calendar: String::new(), ..made("Mine", "0f3c1d2e-aaaa-4bbb-8ccc-000000000006") };
    assert_eq!(push(&server, &id, vec![own])[0].result, EventResult::Refused);
    // An id that isn't a group's writes nothing either.
    let outcomes = push(&server, "../users/ada@example.org", vec![made("Off", "0f3c1d2e-aaaa-4bbb-8ccc-000000000008")]);
    assert_eq!(outcomes[0].result, EventResult::Refused);
    assert!(server.state().requests.is_empty(), "{:?}", writes(&server));
}

#[test]
fn membership_is_asked_once_for_every_group_and_only_ids_asked_about_are_believed() {
    let server = StandIn::start().unwrap();
    let team = server.state().add_group(TEAM, "Team", true);
    let other = server.state().add_group("other@example.org", "Other", true);
    if let Some(group) = server.state().person("other@example.org") {
        group.member = false;
    }
    // (What isn't a group's id isn't asked about.)
    let asked = [team.clone(), other.clone(), "../me".to_string()];
    assert_eq!(member_of_at(&server.url(), TOKEN, &asked), Some(vec![team.clone()]));
    assert_eq!(writes(&server), ["POST /v1.0/me/checkMemberGroups"]);
    assert!(!server.state().requests[0].body.contains("../me"));
    // Nothing asked about, nothing asked.
    assert_eq!(member_of_at(&server.url(), TOKEN, &[]), Some(Vec::new()));
    assert_eq!(server.state().requests.len(), 1);
    // An answer that isn't a list of some of the ids asked about: nothing is known, rather than
    // a member of none (which would refuse the owner's changes for good).
    let twice = format!(r#"{{"value": ["{team}", "{}"]}}"#, team.to_uppercase());
    for said in [r#"{"value": [null]}"#, r#"{"value": ["00000000-0000-4000-8000-0000000000ff"]}"#, r#"{"said": 1}"#, twice.as_str()] {
        server.state().fail_next.push(("POST".into(), 200, said.into()));
        assert_eq!(member_of_at(&server.url(), TOKEN, &[team.clone(), other.clone()]), None, "{said}");
    }
    // Without the permission to read groups: nothing is known.
    server.state().groups_refused = true;
    assert_eq!(member_of_at(&server.url(), TOKEN, &[team]), None);
}
