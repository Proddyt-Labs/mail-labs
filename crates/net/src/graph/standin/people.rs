// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Other people's calendars in the stand-in (#70, Open Shared Calendar): what
//! `/v1.0/users/{address}/calendar`, `/calendar/calendarView`, `/calendar/events[/{id}]` and
//! `/users/{address}/events[/{id}]` answer when the person shared their calendar with the owner
//! of the token, and `POST /me/calendar/getSchedule` for the time of people who share only when
//! they are free and busy.
//!
//! A person has a calendar of their own, answered as the owner's is (their events are found
//! through it only), and an [`Access`] that says what the owner of the token may do with it.
//! Nothing of theirs is ever answered at `/me`: a test looks at [`State::requests`].
//!
//! A Microsoft 365 group (#2353) is kept as a person with a group's id ([`State::add_group`]), as
//! the real service was seen to answer: its address at `/users/{address}/…` is 403
//! `ErrorGroupIsUsedInNonGroupURI`; `GET /groups?$filter=mail eq '{address}'` finds it (and a
//! group that isn't a unified one, without `Unified`); its calendar is at `/groups/{id}/calendar`,
//! `/calendar/calendarView` and `/events/{id}`, and says `canEdit: true` (where the service says
//! false), so that only MailCraft's own rule decides whether it is changed. A token that may not
//! read groups ([`State::groups_refused`]) gets 403 `ErrorAccessDenied` for all of `/groups`; one
//! that may only read them ([`State::groups_read_only`]), or whose owner isn't a member
//! ([`Person::member`]), gets it for any change there (#2353). `POST /me/checkMemberGroups`
//! says which of the groups asked about the owner is a member of.

use mailcraft_time::Timestamp;
use serde_json::{Value, json};

use super::{Answer, Asked, Calendar, Refusal, State, bad, refuse, stamp};

/// What the owner of the token may do with a person's calendar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Access {
    /// Nothing is shared: 403 `ErrorAccessDenied` for the calendar and everything in it.
    #[default]
    None,
    /// Free and busy only: the calendar can't be read (403), the schedule can.
    FreeBusy,
    /// The calendar and its events can be read.
    Read,
    /// And changed.
    Edit,
    /// There is no mailbox at the address (404 `ErrorInvalidUser`).
    Missing,
}

/// A person whose calendar the stand-in knows.
#[derive(Clone, Debug, Default)]
pub struct Person {
    pub address: String,
    pub name: String,
    pub access: Access,
    calendars: Vec<Calendar>,
    events: Vec<super::Stored>,
    /// When their time is taken, for the schedule: start, end and Graph's name for how it shows.
    pub busy: Vec<(Timestamp, Timestamp, String)>,
    /// For a group (#2353): its id at `/groups/{id}`; empty for a person.
    pub group: String,
    /// For a group: whether it is a Microsoft 365 group (`groupTypes: ["Unified"]`) rather than a
    /// distribution list.
    pub unified: bool,
    /// For a group (#2353): the owner of the token is a member, who may change its calendar.
    pub member: bool,
}

impl State {
    /// A person at `address` called `name`, whose calendar is shared as `access` says: the id of
    /// their calendar.
    pub fn add_person(&mut self, address: &str, name: &str, access: Access) -> String {
        let id = {
            self.made += 1;
            format!("AAMkAGVmMDEzMTM4LTZmYWUtNDdkNC1hMDZiLTU1OGY5OTZhYmY4OABGAAAAAAAiQ8W967B7TKBjgx9rVEURBwAiIsqMbYjsT5e-person{:04}AAA=", self.made)
        };
        let calendar =
            Calendar { id: id.clone(), name: "Calendar".into(), main: true, can_edit: access == Access::Edit, shared: true, online: Vec::new() };
        self.people.push(Person { address: address.into(), name: name.into(), access, calendars: vec![calendar], ..Default::default() });
        id
    }

    /// The person at `address`, to set up and to look at.
    pub fn person(&mut self, address: &str) -> Option<&mut Person> {
        self.people.iter_mut().find(|person| person.address.eq_ignore_ascii_case(address))
    }

    /// A group at `address` called `name` (#2353): a Microsoft 365 group when `unified`, a
    /// distribution list otherwise. Its id at `/groups/{id}`.
    pub fn add_group(&mut self, address: &str, name: &str, unified: bool) -> String {
        let calendar = self.add_person(address, name, Access::Edit);
        let id = format!("00000000-0000-4000-8000-{:012}", self.made);
        if let Some(group) = self.people.iter_mut().find(|person| person.calendars.first().is_some_and(|c| c.id == calendar)) {
            (group.group, group.unified, group.member) = (id.clone(), unified, true);
        }
        id
    }

    /// An event in the calendar of the person at `address`, an hour long: its id.
    pub fn add_person_event(&mut self, address: &str, subject: &str, start: Timestamp) -> String {
        let Some(at) = self.people.iter().position(|person| person.address.eq_ignore_ascii_case(address)) else { return String::new() };
        let main = self.people.get(at).and_then(|person| person.calendars.first()).map(|calendar| calendar.id.clone()).unwrap_or_default();
        self.swap_person(at);
        let id = self.add_event(&main, subject, start);
        self.swap_person(at);
        id
    }

    /// An event in the calendar of the group at `address`, with a reminder eighteen hours before
    /// it, as a group's events were seen to have (#2353). Its id.
    pub fn add_group_event(&mut self, address: &str, subject: &str, start: Timestamp) -> String {
        let id = self.add_person_event(address, subject, start);
        let Some(at) = self.people.iter().position(|person| person.address.eq_ignore_ascii_case(address)) else { return id };
        if let Some(event) = self.people.get_mut(at).and_then(|person| person.events.iter_mut().find(|event| event.id == id)) {
            (event.reminder_on, event.reminder_minutes) = (true, 1_080);
        }
        id
    }

    /// Put the calendars and events of the person `at` in place of the owner's, or back.
    fn swap_person(&mut self, at: usize) {
        if let Some(person) = self.people.get_mut(at) {
            std::mem::swap(&mut self.calendars, &mut person.calendars);
            std::mem::swap(&mut self.events, &mut person.events);
        }
    }

    /// `/v1.0/users/{address}/…` when the address is a person's: their calendar, as the owner's is.
    /// A group's is refused there, as Graph refuses it.
    pub(super) fn of_person(&mut self, asked: &Asked, method: &str, at: usize, rest: &[&str]) -> Result<Answer, Refusal> {
        if self.people.get(at).is_some_and(|person| !person.group.is_empty()) {
            return Err(refuse(403, "ErrorGroupIsUsedInNonGroupURI", "Group Shard is used in non-Groups URI."));
        }
        let whose =
            self.people.get(at).map(|person| format!("users/{}", crate::http::encode(&person.address).replace("%40", "@"))).unwrap_or_default();
        self.person_calendar(asked, method, at, rest, whose)
    }

    /// `/v1.0/groups…` (#2353): `GET /groups?$filter=mail eq '{address}'`, and a group's calendar
    /// at `/groups/{id}/…`.
    pub(super) fn of_groups(&mut self, asked: &Asked, method: &str, rest: &[&str]) -> Result<Answer, Refusal> {
        if self.groups_refused {
            return Err(refuse(403, "ErrorAccessDenied", "Access is denied. Check credentials and try again."));
        }
        match rest {
            [] if method == "GET" => {
                // Only `mail eq '…'` is understood, with a `'` written twice inside the quotes.
                let filter = asked.param("$filter").unwrap_or_default();
                let Some(wanted) = filter.strip_prefix("mail eq '").and_then(|rest| rest.strip_suffix('\'')) else {
                    return Err(refuse(400, "BadRequest", "Unsupported filter."));
                };
                let wanted = wanted.replace("''", "'");
                let value: Vec<Value> = self
                    .people
                    .iter()
                    .filter(|person| !person.group.is_empty() && person.address.eq_ignore_ascii_case(&wanted))
                    .map(|group| {
                        let kinds: Vec<&str> = if group.unified { vec!["Unified"] } else { Vec::new() };
                        json!({"id": group.group, "mail": group.address, "displayName": group.name, "groupTypes": kinds})
                    })
                    .collect();
                Ok((200, Some(json!({"value": value}))))
            }
            [id, tail @ ..] => {
                let Some(at) = self.people.iter().position(|person| !person.group.is_empty() && person.group.eq_ignore_ascii_case(id)) else {
                    return Err(refuse(404, "Request_ResourceNotFound", "Resource does not exist."));
                };
                if method != "GET" && (self.groups_read_only || self.people.get(at).is_some_and(|group| !group.member)) {
                    return Err(refuse(403, "ErrorAccessDenied", "Access is denied. Check credentials and try again."));
                }
                let whose = format!("groups/{id}");
                self.person_calendar(asked, method, at, tail, whose)
            }
            _ => Err(refuse(405, "MethodNotAllowed", "The method is not allowed on this resource.")),
        }
    }

    /// `POST /me/checkMemberGroups` (#2353): the groups asked about that the owner of the
    /// token is a member of.
    pub(super) fn check_member_groups(&self, asked: &Asked) -> Result<Answer, Refusal> {
        if self.groups_refused {
            return Err(refuse(403, "ErrorAccessDenied", "Access is denied. Check credentials and try again."));
        }
        let body = asked.json();
        let Some(ids) = body.get("groupIds").and_then(Value::as_array) else { return Err(bad("The groups to check are missing.")) };
        let member = |id: &&Value| id.as_str().is_some_and(|id| self.people.iter().any(|p| p.member && p.group.eq_ignore_ascii_case(id)));
        let value: Vec<Value> = ids.iter().filter(member).cloned().collect();
        Ok((200, Some(json!({"value": value}))))
    }

    /// The calendar of the person (or group) `at`, as the owner's is, its links naming `whose`.
    fn person_calendar(&mut self, asked: &Asked, method: &str, at: usize, rest: &[&str], whose: String) -> Result<Answer, Refusal> {
        let Some(person) = self.people.get(at) else { return Err(super::not_found()) };
        let denied = || refuse(403, "ErrorAccessDenied", "Access is denied. Check credentials and try again.");
        let (access, name, address) = (person.access, person.name.clone(), person.address.clone());
        // `POST /users/{address}/calendar/getSchedule`: free and busy times are what a person who
        // shares nothing else may still be asked for.
        if rest == ["calendar", "getSchedule"] && method == "POST" && access != Access::Missing {
            return self.get_schedule(asked);
        }
        match access {
            Access::Missing => return Err(refuse(404, "ErrorInvalidUser", format!("The requested user '{address}' is invalid."))),
            Access::None | Access::FreeBusy => return Err(denied()),
            Access::Read | Access::Edit => {}
        }
        let main = self.people.get(at).and_then(|person| person.calendars.first()).map(|calendar| calendar.id.clone()).unwrap_or_default();
        if rest == ["calendar"] && method == "GET" {
            let can_edit = access == Access::Edit;
            let body = json!({
                "id": main, "name": "Calendar", "color": "auto", "hexColor": "", "canEdit": can_edit, "canShare": false,
                "canViewPrivateItems": false, "isDefaultCalendar": true,
                "owner": {"name": name, "address": address},
            });
            return Ok((200, Some(body)));
        }
        self.swap_person(at);
        let owner = std::mem::replace(&mut self.owner, address.clone());
        let before = std::mem::replace(&mut self.at, whose);
        let answer = match rest {
            ["calendar", "calendarView"] | ["calendarView"] if method == "GET" => self.calendar_view(asked, None),
            ["calendar", "events", tail @ ..] | ["events", tail @ ..] => self.events_at(asked, method, Some(main.as_str()), tail),
            _ => Err(refuse(400, "BadRequest", "Resource not found for the segment.")),
        };
        self.at = before;
        self.owner = owner;
        self.swap_person(at);
        answer
    }

    /// `POST /me/calendar/getSchedule`: when the people asked about are busy.
    pub(super) fn get_schedule(&mut self, asked: &Asked) -> Result<Answer, Refusal> {
        let body = asked.json();
        let people: Vec<String> = body
            .get("schedules")
            .and_then(Value::as_array)
            .map(|all| all.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        if people.is_empty() {
            return Err(bad("The schedules to ask about are missing."));
        }
        let entries: Vec<Value> = people
            .iter()
            .map(|asked| match self.people.iter().find(|person| person.address.eq_ignore_ascii_case(asked)) {
                Some(person) if matches!(person.access, Access::FreeBusy | Access::Read | Access::Edit) => {
                    let items: Vec<Value> = person
                        .busy
                        .iter()
                        .map(|(start, end, status)| {
                            json!({"status": status, "start": {"dateTime": stamp(*start), "timeZone": "UTC"}, "end": {"dateTime": stamp(*end), "timeZone": "UTC"}})
                        })
                        .collect();
                    json!({"scheduleId": asked, "availabilityView": "0", "scheduleItems": items})
                }
                _ => json!({"scheduleId": asked, "availabilityView": "", "scheduleItems": [],
                    "error": {"message": "We couldn't find the mailbox.", "responseCode": "ErrorMailRecipientNotFound"}}),
            })
            .collect();
        Ok((200, Some(json!({"value": entries}))))
    }
}
