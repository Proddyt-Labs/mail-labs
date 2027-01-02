// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2353: a Microsoft 365 group's calendar opened by address is changed as any calendar the
//! account may edit when the host lists it so, and, while the host says it can only be read,
//! refuses changes naming each thing that may be in the way.

use mailcraft_model::remote::{CalendarsDownload, RemoteCalendar, opened_id};
use mailcraft_model::{Address, Attendee, CalendarOwner, Event, Id, Origin, Response, Rights};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::Session;
use crate::cmd::remote;

const OWNER: &str = "ada@example.org";
const TEAM: &str = "team@example.org";
const GROUP: &str = "00000000-0000-4000-8000-000000000042";
const NOW: i64 = 1_791_993_600;

/// A session whose work account opened the group's calendar, which the host listed with `rights`:
/// the session and the calendar's id.
fn with_group(rights: Rights) -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let added = s.run("account.add", &json!({"email": OWNER, "kind": "microsoft", "provider": "microsoft", "tenant": "organizations"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    s.run("calendar.openShared", &json!({"address": TEAM})).unwrap();
    let main = RemoteCalendar { id: "c-main".into(), name: "Calendar".into(), main: true, rights: Rights::Edit, ..Default::default() };
    let group = RemoteCalendar {
        id: opened_id(TEAM),
        name: "Team".into(),
        rights,
        owner: Some(CalendarOwner { address: TEAM.into(), name: "Team".into() }),
        group_id: GROUP.into(),
        ..Default::default()
    };
    let download = CalendarsDownload { account, email: OWNER.into(), complete: true, calendars: vec![main, group], refused: Vec::new() };
    remote::apply_calendars(&mut s, &download).unwrap();
    let calendar = s.mailbox.calendars.iter().find(|c| c.name == "Team").map(|c| c.id).unwrap();
    (s, calendar)
}

#[test]
fn an_appointment_made_in_a_groups_calendar_the_owner_may_change_goes_to_its_server() {
    let (mut s, calendar) = with_group(Rights::Edit);
    let made = s.run("calendar.new", &json!({"title": "Sam: Off", "start": "2026-10-20T09:00", "calendar": calendar})).unwrap();
    let id = made["id"].as_u64().unwrap();
    assert_eq!(s.mailbox.event(id).map(|e| e.calendar), Some(calendar));
    assert!(s.mailbox.event_changes.iter().any(|change| change.event == id), "it waits to be sent");
}

#[test]
fn a_groups_calendar_that_can_only_be_read_says_what_may_be_in_the_way() {
    let (mut s, calendar) = with_group(Rights::Read);
    let refused = s.run("calendar.new", &json!({"title": "Sam: Off", "start": "2026-10-20T09:00", "calendar": calendar})).unwrap_err().to_string();
    // The permission, the membership, and a membership that couldn't be checked: never the
    // administrator alone, which may not be the reason.
    for reason in ["Group.ReadWrite.All", "isn't a member of the group", "couldn't be checked"] {
        assert!(refused.contains(reason), "{reason}: {refused}");
    }
}

#[test]
fn a_meeting_in_a_groups_calendar_is_never_answered() {
    let (mut s, calendar) = with_group(Rights::Edit);
    let account = s.mailbox.calendar(calendar).map(|c| c.origin.account).unwrap();
    let day = Date::new(2026, 10, 21).unwrap();
    let meeting = Event {
        calendar,
        title: "Planning".into(),
        start: DateTime::new(day, 9, 0, 0).unwrap(),
        end: DateTime::new(day, 10, 0, 0).unwrap(),
        organizer: Some(Address::new("Bo Marsh", "bo@example.org")),
        attendees: vec![Attendee { address: Address::new("Ada", OWNER), optional: false, response: Response::None }],
        origin: Origin { account, id: "e-planning".into(), guest: true, ..Default::default() },
        ..Default::default()
    };
    let id = s.mailbox.add_event(meeting).unwrap();
    let (before, changes) = (s.mailbox.event(id).cloned(), s.mailbox.event_changes.len());
    let refused = s.run("calendar.respond", &json!({"id": id, "response": "accept"})).unwrap_err().to_string();
    assert!(refused.contains("group's calendar takes no answers"), "{refused}");
    assert_eq!(s.mailbox.event(id).cloned(), before, "the event is as it was");
    assert_eq!(s.mailbox.event_changes.len(), changes, "nothing waits to be sent");
}
