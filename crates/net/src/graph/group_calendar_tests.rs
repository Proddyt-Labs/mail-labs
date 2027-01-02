// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendars of Microsoft 365 groups opened by address (#2353), held against the stand-in:
//! only a unified group with that very address is found; its calendar and events are asked at
//! `/groups/{id}/…` and nowhere else, can only be read, and remind nobody; an id that isn't one
//! asks nothing.

use mailcraft_model::Rights;
use mailcraft_model::remote::{OpenedWhy, opened_id};
use mailcraft_time::Timestamp;

use super::people::{group_of_at, open_calendar_at, open_group_calendar_at};
use super::standin::{Asked, StandIn, TOKEN};
use super::*;

const NOW: Timestamp = 1_790_100_000;
const TEAM: &str = "team@example.org";

fn seen(server: &StandIn) -> Vec<String> {
    server.state().requests.iter().map(|asked| format!("{} /{}", asked.method, asked.path.join("/"))).collect()
}

fn filter_of(asked: &Asked) -> String {
    asked.query.iter().find(|(name, _)| name == "$filter").map(|(_, value)| value.clone()).unwrap_or_default()
}

fn group_query(group: &str) -> EventsQuery {
    EventsQuery { calendar: opened_id(TEAM), from: NOW - 86_400, to: NOW + 7 * 86_400, group: group.to_string(), ..Default::default() }
}

#[test]
fn only_a_unified_group_with_that_very_address_is_found() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    let quoted = server.state().add_group("o'brien.team@example.org", "O'Brien", true);
    server.state().add_group("list@example.org", "List", false);
    assert_eq!(group_of_at(&server.url(), TOKEN, "Team@Example.org"), GroupLookup::Found(id));
    assert_eq!(filter_of(&server.state().requests[0]), "mail eq 'Team@Example.org'");
    // A quote stays inside the filter's string.
    assert_eq!(group_of_at(&server.url(), TOKEN, "o'brien.team@example.org"), GroupLookup::Found(quoted));
    assert_eq!(filter_of(&server.state().requests[1]), "mail eq 'o''brien.team@example.org'");
    // A distribution list, or nobody: no group.
    assert_eq!(group_of_at(&server.url(), TOKEN, "list@example.org"), GroupLookup::NotFound);
    assert_eq!(group_of_at(&server.url(), TOKEN, "nobody@example.org"), GroupLookup::NotFound);
    // Without the permission to read groups.
    server.state().groups_refused = true;
    assert_eq!(group_of_at(&server.url(), TOKEN, TEAM), GroupLookup::NoPermission);
    // Every question at `/groups` and nowhere else.
    assert!(seen(&server).iter().all(|asked| asked == "GET /v1.0/groups"), "{:?}", seen(&server));
}

#[test]
fn a_groups_calendar_is_read_at_the_group_and_changed_only_when_the_owner_may() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    // Where a person's would be asked, a group's address is refused as a group's.
    assert_eq!(open_calendar_at(&server.url(), TOKEN, TEAM), Opened::Refused(OpenedWhy::IsGroup));
    // (The stand-in says `canEdit: true`: only what MailCraft knows decides.)
    let Opened::Read(calendar) = open_group_calendar_at(&server.url(), TOKEN, TEAM, &id, false) else { panic!("read") };
    assert_eq!(
        (calendar.id, calendar.name.as_str(), calendar.rights, calendar.group_id.as_str()),
        (opened_id(TEAM), "Team", Rights::Read, id.as_str())
    );
    let Opened::Read(calendar) = open_group_calendar_at(&server.url(), TOKEN, TEAM, &id, true) else { panic!("read") };
    assert_eq!(calendar.rights, Rights::Edit);
    let missing = "00000000-0000-4000-8000-999999999999";
    assert_eq!(open_group_calendar_at(&server.url(), TOKEN, TEAM, missing, false), Opened::Refused(OpenedWhy::NoSuchPerson));
    server.state().groups_refused = true;
    assert_eq!(open_group_calendar_at(&server.url(), TOKEN, TEAM, &id, true), Opened::Refused(OpenedWhy::NoRights));
}

#[test]
fn a_groups_events_come_from_the_group_and_remind_nobody() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    server.state().add_group_event(TEAM, "Sam: Off", NOW + 3_600);
    let before = mailcraft_time::now();
    let download = events_in_at(&server.url(), TOKEN, &group_query(&id)).unwrap();
    assert!((before..=mailcraft_time::now()).contains(&download.read_at), "it says when it was asked for");
    assert_eq!(download.events.iter().map(|event| (event.title.as_str(), event.reminder_minutes)).collect::<Vec<_>>(), [("Sam: Off", None)]);
    assert!(seen(&server).iter().all(|asked| asked.starts_with(&format!("GET /v1.0/groups/{id}/"))), "{:?}", seen(&server));
}

#[test]
fn an_id_that_isnt_a_groups_or_a_calendar_that_wasnt_opened_by_address_asks_nothing() {
    let server = StandIn::start().unwrap();
    let id = server.state().add_group(TEAM, "Team", true);
    for hostile in ["../users/ada@example.org", "00000000-0000-4000-8000-00000000000g", "00000000-0000-4000-8000-000000000001/calendar"] {
        assert_eq!(open_group_calendar_at(&server.url(), TOKEN, TEAM, hostile, true), Opened::Refused(OpenedWhy::IsGroup), "{hostile}");
        assert!(events_in_at(&server.url(), TOKEN, &group_query(hostile)).is_err(), "{hostile}");
    }
    let mine = EventsQuery { calendar: "AAMkOwnCalendar".into(), ..group_query(&id) };
    assert!(events_in_at(&server.url(), TOKEN, &mine).is_err());
    assert!(server.state().requests.is_empty(), "{:?}", seen(&server));
}
