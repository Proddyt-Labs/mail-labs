// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars of other people that the owner opened by address (Open Shared Calendar, #70).
//!
//! Graph has no call that adds somebody's calendar to the owner's list, so MailCraft reads it at
//! `/users/{address}/calendar` with the owner's token (`Calendars.ReadWrite.Shared`) and keeps
//! the address in its own list. Such a calendar is known here by an id that names the address
//! ([`mailcraft_model::remote::opened_id`]); every request for it goes to
//! `/users/{address}/calendar/…`, and none reaches `/me`: the paths below are the only ones that
//! differ from an ordinary calendar's, and an id that says "opened by address" with an address
//! that isn't one is refused before anything is sent.
//!
//! What the server lets the owner do with it is read from the calendar itself: `canEdit` says
//! read or edit. When the calendar can't be read at all (the person shares only when they are
//! free and busy, which is every colleague's default) the schedule is asked about instead, and
//! the calendar is shown as blocks marked Busy, Tentative, Out of Office or Working Elsewhere,
//! never with a subject, and never changed here.
//!
//! The blocks of such a calendar are drawn by the same code as a shared mailbox's (the `Graph`
//! is simply at the person's address): nothing of the calendar itself goes through `/me`.

use mailcraft_model::remote::{FreeBusyAsk, OPENED_PREFIX, OpenedWhy, RemoteCalendar, opened_address};
use mailcraft_model::{CalendarOwner, Rights};
use serde_json::Value;

use super::{ASK_TIMEOUT, CALENDAR_FIELDS, Graph, MAX_PAGE, calendar_of, group_path, is_group_address, schedule_at, shared_mailbox_path};
use crate::http;

/// What an answer of Graph's says, as JSON (`null` when it isn't any).
fn json_of(reply: &http::Reply) -> Value {
    serde_json::from_slice::<Value>(&reply.body).unwrap_or(Value::Null)
}

/// The address a calendar's id names, when it is one that was opened by address.
pub(super) fn address_of(calendar: &str) -> Option<String> {
    opened_address(calendar)
}

/// An id that says it was opened by address but doesn't name an address that could be one: not
/// to be asked of the server at all (it would otherwise be taken for an ordinary calendar's).
pub(super) fn unsafe_id(calendar: &str) -> bool {
    calendar.starts_with(OPENED_PREFIX) && opened_address(calendar).is_none()
}

/// How opening a calendar by address went.
#[derive(Clone, Debug, PartialEq)]
pub enum Opened {
    /// It can be read: its name, rights and owner, under the id it has here.
    Read(Box<RemoteCalendar>),
    /// The server wouldn't give it, and why.
    Refused(OpenedWhy),
    /// The sign-in itself was refused (it ran out or was taken back).
    SignInRefused,
}

/// Ask the server for the calendar of the person at `address` (`GET /users/{address}/calendar`),
/// as the owner of `token`, and say what the owner may do with it. Nothing is changed.
pub fn open_calendar(token: &str, address: &str) -> Opened {
    open_calendar_at(&super::graph_base(), token, address)
}

/// [`open_calendar`] from Graph at `base`.
pub(super) fn open_calendar_at(base: &str, token: &str, address: &str) -> Opened {
    let Some(address) = mailcraft_model::mailbox_address(address) else { return Opened::Refused(OpenedWhy::NoSuchPerson) };
    let id = mailcraft_model::remote::opened_id(&address);
    let Ok(root) = shared_mailbox_path(&address).map(|path| format!("/v1.0{path}/calendar")) else { return Opened::Refused(OpenedWhy::NoSuchPerson) };
    let Ok(graph) = Graph::at(base, token) else { return Opened::SignInRefused };
    let url = graph.url(&format!("{root}?{}", http::form(&[("$select", CALENDAR_FIELDS)])));
    let reply = match graph.ask(&url, "GET", &[], None, ASK_TIMEOUT, MAX_PAGE) {
        Ok(reply) => reply,
        Err(e) if e.is_refused_sign_in() => return Opened::SignInRefused,
        Err(_) => return Opened::Refused(OpenedWhy::Unreachable),
    };
    let said = json_of(&reply);
    // A Microsoft 365 group's address (#2360): its calendar is only at `/groups/{id}`, and Graph
    // says so by its code, not by the status.
    if reply.status != 200 && is_group_address(&said) {
        return Opened::Refused(OpenedWhy::IsGroup);
    }
    match reply.status {
        200 => match listed_as(&said, &address, &id) {
            Some(calendar) => Opened::Read(Box::new(calendar)),
            None => Opened::Refused(OpenedWhy::Unreachable),
        },
        401 => Opened::SignInRefused,
        // The calendar can't be read: perhaps its time is shared as free and busy, and that can.
        403 => match free_busy_only(base, token, &address) {
            Some(calendar) => Opened::Read(Box::new(calendar)),
            None => Opened::Refused(OpenedWhy::NoRights),
        },
        404 => Opened::Refused(OpenedWhy::NoSuchPerson),
        _ => Opened::Refused(OpenedWhy::Unreachable),
    }
}

/// What looking up the Microsoft 365 group at an address found (#2353).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupLookup {
    /// A Microsoft 365 group (a unified group) has that address: its id in Graph.
    Found(String),
    /// No Microsoft 365 group has it: a distribution list or a security group may, which has no
    /// calendar.
    NotFound,
    /// The sign-in doesn't carry the permission to read groups (`Group.Read.All`).
    NoPermission,
    /// The sign-in itself was refused (it ran out or was taken back).
    SignInRefused,
    /// It couldn't be asked just now, or the answer couldn't be read: nothing is known.
    Unreachable,
}

/// Most groups an answer to looking one up by its address is read for: one is the answer; a few
/// more cover a server that lists a distribution list beside it.
const MOST_GROUPS_LOOKED_AT: usize = 5;

/// Look up the Microsoft 365 group whose address is `address` (#2353), with a token that may read
/// groups: `GET /groups?$filter=mail eq '{address}'`, one request, its address written as an
/// OData string (a `'` doubled) and the whole query as a form. Only a unified group with that very
/// address (whatever its case) and an id that is one ([`mailcraft_model::remote::group_id`]) is
/// found. Nothing is changed.
pub fn group_of(token: &str, address: &str) -> GroupLookup {
    group_of_at(&super::graph_base(), token, address)
}

/// [`group_of`] from Graph at `base`.
pub(super) fn group_of_at(base: &str, token: &str, address: &str) -> GroupLookup {
    let Some(address) = mailcraft_model::mailbox_address(address) else { return GroupLookup::NotFound };
    let Ok(graph) = Graph::at(base, token) else { return GroupLookup::SignInRefused };
    let filter = format!("mail eq '{}'", address.replace('\'', "''"));
    let top = MOST_GROUPS_LOOKED_AT.to_string();
    let query = http::form(&[("$filter", filter.as_str()), ("$select", "id,mail,groupTypes"), ("$top", top.as_str())]);
    let url = graph.url(&format!("/v1.0/groups?{query}"));
    let reply = match graph.ask(&url, "GET", &[], None, ASK_TIMEOUT, MAX_PAGE) {
        Ok(reply) => reply,
        Err(e) if e.is_refused_sign_in() => return GroupLookup::SignInRefused,
        Err(_) => return GroupLookup::Unreachable,
    };
    match reply.status {
        200 => {}
        401 => return GroupLookup::SignInRefused,
        403 => return GroupLookup::NoPermission,
        _ => return GroupLookup::Unreachable,
    }
    let said = json_of(&reply);
    let Some(groups) = said.get("value").and_then(Value::as_array) else { return GroupLookup::Unreachable };
    let unified = |group: &&Value| {
        let types = group.get("groupTypes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        types.iter().take(MOST_GROUPS_LOOKED_AT).any(|kind| kind.as_str().is_some_and(|kind| kind.eq_ignore_ascii_case("Unified")))
    };
    let same = |group: &&Value| group.get("mail").and_then(Value::as_str).is_some_and(|mail| mail.trim().eq_ignore_ascii_case(&address));
    let found = groups.iter().take(MOST_GROUPS_LOOKED_AT).filter(same).filter(unified);
    let id = found.filter_map(|group| group.get("id").and_then(Value::as_str)).find_map(mailcraft_model::remote::group_id);
    id.map_or(GroupLookup::NotFound, GroupLookup::Found)
}

/// Which of the Microsoft 365 groups `groups` (their ids) the owner of `token` is a member of
/// (#2353): `POST /me/checkMemberGroups`, one request for all of them (Graph takes twenty at
/// most, as many as can be opened). Only ids that are ones ([`mailcraft_model::remote::group_id`])
/// are asked about. `None` when it couldn't be asked, or the answer isn't a list of some of those
/// very ids: nothing is known. Nothing is changed.
pub fn member_of(token: &str, groups: &[String]) -> Option<Vec<String>> {
    member_of_at(&super::graph_base(), token, groups)
}

/// [`member_of`] from Graph at `base`.
pub(super) fn member_of_at(base: &str, token: &str, groups: &[String]) -> Option<Vec<String>> {
    let asked: Vec<String> =
        groups.iter().filter_map(|id| mailcraft_model::remote::group_id(id)).take(mailcraft_model::MAX_OPENED_CALENDARS).collect();
    if asked.is_empty() {
        return Some(Vec::new());
    }
    let graph = Graph::at(base, token).ok()?;
    let body = serde_json::json!({"groupIds": asked}).to_string();
    let url = graph.url("/v1.0/me/checkMemberGroups");
    let reply =
        graph.ask(&url, "POST", &[("Content-Type", "application/json")], Some(&body), ASK_TIMEOUT, MAX_PAGE).ok().filter(|r| r.status == 200)?;
    let said = json_of(&reply);
    let ids = said.get("value").and_then(Value::as_array).filter(|ids| ids.len() <= asked.len())?;
    let of = |id: &Value| id.as_str().and_then(|id| asked.iter().find(|group| group.eq_ignore_ascii_case(id)).cloned());
    let members: Vec<String> = ids.iter().map(of).collect::<Option<_>>()?;
    // (One id twice is no answer either: the other would be taken for a group he isn't in.)
    let twice = members.iter().enumerate().any(|(at, id)| members.iter().take(at).any(|before| before == id));
    (!twice).then_some(members)
}

/// Ask the server for the calendar of the Microsoft 365 group `group` (its id) that the owner
/// opened by its address `address` (#2353): `GET /groups/{id}/calendar`, with a token that may
/// read groups. It is kept under the id a calendar opened by `address` has, named and owned as
/// the server says (the group), with the group's id beside it. It can be changed only with `edit`
/// (#2353: the owner is a member, and the token may change groups): Graph says a group's
/// calendar can't be changed (`canEdit` is false) even to a member who may, so that isn't asked.
/// Nothing is changed.
pub fn open_group_calendar(token: &str, address: &str, group: &str, edit: bool) -> Opened {
    open_group_calendar_at(&super::graph_base(), token, address, group, edit)
}

/// [`open_group_calendar`] from Graph at `base`.
pub(super) fn open_group_calendar_at(base: &str, token: &str, address: &str, group: &str, edit: bool) -> Opened {
    let Some(address) = mailcraft_model::mailbox_address(address) else { return Opened::Refused(OpenedWhy::NoSuchPerson) };
    let Some(group) = mailcraft_model::remote::group_id(group) else { return Opened::Refused(OpenedWhy::IsGroup) };
    let id = mailcraft_model::remote::opened_id(&address);
    let Ok(root) = group_path(&group).map(|path| format!("/v1.0{path}/calendar")) else { return Opened::Refused(OpenedWhy::IsGroup) };
    let Ok(graph) = Graph::at(base, token) else { return Opened::SignInRefused };
    let url = graph.url(&format!("{root}?{}", http::form(&[("$select", CALENDAR_FIELDS)])));
    let reply = match graph.ask(&url, "GET", &[], None, ASK_TIMEOUT, MAX_PAGE) {
        Ok(reply) => reply,
        Err(e) if e.is_refused_sign_in() => return Opened::SignInRefused,
        Err(_) => return Opened::Refused(OpenedWhy::Unreachable),
    };
    match reply.status {
        200 => {
            let entry = json_of(&reply);
            match listed_as(&entry, &address, &id) {
                Some(mut calendar) => {
                    calendar.rights = if edit { Rights::Edit } else { Rights::Read };
                    calendar.group_id = group;
                    Opened::Read(Box::new(calendar))
                }
                None => Opened::Refused(OpenedWhy::Unreachable),
            }
        }
        401 => Opened::SignInRefused,
        // (A private group the owner isn't a member of, or a sign-in that may not read groups.)
        403 => Opened::Refused(OpenedWhy::NoRights),
        404 => Opened::Refused(OpenedWhy::NoSuchPerson),
        _ => Opened::Refused(OpenedWhy::Unreachable),
    }
}

/// The calendar an answer of the server describes, as it is kept here: under `id`, named by its
/// owner, owned by the person at `address` whatever the answer says of that, and with no more
/// rights than the answer gives (an answer that doesn't say is read).
fn listed_as(entry: &Value, address: &str, id: &str) -> Option<RemoteCalendar> {
    if !entry.is_object() {
        return None;
    }
    // (`calendar_of` wants an id of the server's: the id here is put in its place.)
    let mut seen = entry.clone();
    seen["id"] = Value::String("opened".into());
    let mut calendar = calendar_of(&seen, "")?;
    let owner = calendar.owner.take().unwrap_or_default();
    let name = if owner.name.trim().is_empty() { address.to_string() } else { owner.name.clone() };
    calendar.id = id.to_string();
    calendar.name = name.clone();
    calendar.main = false;
    calendar.group = String::new();
    calendar.online_providers = None;
    calendar.rights = match entry.get("canEdit").and_then(Value::as_bool) {
        Some(true) => Rights::Edit,
        _ => Rights::Read,
    };
    // Whose it is: the person the owner asked for (an answer that names somebody else, a
    // delegate, say, is not believed with the address).
    calendar.owner = CalendarOwner { address: address.to_string(), name }.cleaned();
    Some(calendar)
}

/// The calendar of a person who shares only when they are free and busy, when that is so: the
/// schedule can be asked about them.
fn free_busy_only(base: &str, token: &str, address: &str) -> Option<RemoteCalendar> {
    let now = mailcraft_time::now();
    let ask = FreeBusyAsk { people: vec![address.to_string()], from: now, to: now.saturating_add(mailcraft_time::DAY) };
    let schedule = schedule_at(base, token, &ask).ok()?;
    let person = schedule.people.iter().find(|person| person.email.eq_ignore_ascii_case(address))?;
    if !person.error.is_empty() {
        return None;
    }
    Some(RemoteCalendar {
        id: mailcraft_model::remote::opened_id(address),
        name: address.to_string(),
        rights: Rights::FreeBusy,
        owner: CalendarOwner { address: address.to_string(), name: address.to_string() }.cleaned(),
        ..Default::default()
    })
}
