// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars on the stand-in (JMAP for Calendars, draft-ietf-jmap-calendars-35), once a test turns them
//! on ([`Calendars::on`]): the capability in the session, for the account and for another one a person
//! shared calendars from ([`Calendars::shared`]), and `Calendar/get`, `CalendarEvent/query` and
//! `CalendarEvent/get`. Read only: there is no `/set` here.
//!
//! - **Events** are JSON as a test wrote them, in UTC (`timeZone` `Etc/UTC` or none), or in a zone a query
//!   reads them in when they have a `timeZone` of the IANA database; a repeating one has a
//!   `recurrenceRule` of a `frequency` (`daily` or `weekly`), an `interval` and a `count`, which is all
//!   this server expands.
//! - **`CalendarEvent/query`** wants `after` and `before` with `expandRecurrences` (draft §5.11), reads them
//!   and the start of an event with no `timeZone` (a floating one) in the query's `timeZone`, refuses a
//!   stretch longer than [`Calendars::longest`] days with `expandDurationTooLarge`, and lists each
//!   occurrence of a repeating event by an id of its own, `<id>-<n>`, which `CalendarEvent/get` answers
//!   with the occurrence (its own `start`, `recurrenceId` and `baseEventId`, no rule).
//! - **Trouble on demand.** [`Calendars::query_moves`] gives every query a state of its own, as a server
//!   does whose events change while they are read.

use std::collections::BTreeMap;

use mailcraft_time::{DateTime, Timestamp, Zone};
use serde_json::{Map, Value, json};

use super::{ACCOUNT, Data, Outcome, allow_only, ids, invalid, number, refuse};

/// The capability of calendars.
pub const CALENDARS: &str = "urn:ietf:params:jmap:calendars";

/// A calendar on the stand-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cal {
    /// The account it is in: [`ACCOUNT`], or the shared one's id.
    pub account: String,
    pub id: String,
    pub name: String,
    pub color: Option<String>,
    pub default: bool,
    pub subscribed: bool,
    pub may_read: bool,
    pub sort: u32,
}

/// What the stand-in holds of calendars.
#[derive(Default)]
pub struct Calendars {
    /// The session offers calendars, and their methods are there.
    pub on: bool,
    /// Another account, a person's who shared calendars: its id and its name.
    pub shared: Option<(String, String)>,
    pub calendars: Vec<Cal>,
    /// The events, by id: the account each is in, and the event.
    pub events: BTreeMap<String, (String, Value)>,
    /// The longest stretch expanded at once, in days (none: 1,000).
    pub longest: Option<u32>,
    pub query_moves: bool,
    version: u32,
    next: u32,
}

impl Calendars {
    /// A calendar of `account`: its id.
    pub fn calendar(&mut self, account: &str, name: &str, default: bool) -> String {
        self.next = self.next.saturating_add(1);
        let id = format!("K{}", self.next);
        self.calendars.push(Cal {
            account: account.into(),
            id: id.clone(),
            name: name.into(),
            color: None,
            default,
            subscribed: true,
            may_read: true,
            sort: self.next,
        });
        id
    }

    /// An event made on the server: its id.
    pub fn event(&mut self, account: &str, mut event: Value) -> String {
        self.next = self.next.saturating_add(1);
        self.version = self.version.saturating_add(1);
        let id = format!("V{}", self.next);
        if let Some(map) = event.as_object_mut() {
            map.insert("id".into(), json!(id));
        }
        self.events.insert(id.clone(), (account.to_string(), event));
        id
    }

    /// An event deleted on the server.
    pub fn remove(&mut self, id: &str) -> bool {
        self.version = self.version.saturating_add(1);
        self.events.remove(id).is_some()
    }

    fn readable(&self, event: &Value) -> bool {
        event
            .get("calendarIds")
            .and_then(Value::as_object)
            .is_some_and(|ids| ids.keys().any(|c| self.calendars.iter().any(|cal| &cal.id == c && cal.may_read)))
    }
}

/// When an event starts and ends (UTC), as the stand-in reckons it.
fn span(event: &Value) -> Option<(Timestamp, Timestamp)> {
    let start = event.get("start").and_then(Value::as_str)?;
    let wall = parse(start)?;
    let start = Zone::UTC.instant(wall);
    let length = event.get("duration").and_then(Value::as_str).map_or(0, seconds_of);
    Some((start, start.saturating_add(length)))
}

fn parse(text: &str) -> Option<DateTime> {
    let date = mailcraft_time::Date::parse_iso(text.get(..10)?)?;
    let n = |at: usize| text.get(at..at + 2).and_then(|p| p.parse::<u8>().ok());
    DateTime::new(date, n(11)?, n(14)?, n(17)?)
}

fn text(instant: Timestamp) -> String {
    let wall = DateTime::from_timestamp(instant, 0);
    format!("{}T{:02}:{:02}:{:02}", wall.date.iso(), wall.hour, wall.minute, wall.second)
}

/// The seconds of a duration as the tests write them (`P1D`, `PT1H30M`).
fn seconds_of(text: &str) -> i64 {
    let mut total = 0i64;
    let mut number = 0i64;
    for c in text.chars().skip(1) {
        match c {
            '0'..='9' => number = number * 10 + i64::from(c as u8 - b'0'),
            'W' => (total, number) = (total + number * 7 * 86_400, 0),
            'D' => (total, number) = (total + number * 86_400, 0),
            'H' => (total, number) = (total + number * 3_600, 0),
            'M' => (total, number) = (total + number * 60, 0),
            'S' => (total, number) = (total + number, 0),
            _ => {}
        }
    }
    total
}

/// The occurrences of an event (itself, for one that doesn't repeat): the id each is listed by, its start,
/// and the event as `CalendarEvent/get` answers it.
fn occurrences(id: &str, event: &Value) -> Vec<(String, Timestamp, Timestamp, Value)> {
    let Some((start, end)) = span(event) else { return Vec::new() };
    let Some(rule) = event.get("recurrenceRule").filter(|r| r.is_object()) else {
        return vec![(id.to_string(), start, end, event.clone())];
    };
    let step = match rule.get("frequency").and_then(Value::as_str) {
        Some("weekly") => 7 * 86_400,
        _ => 86_400,
    } * rule.get("interval").and_then(Value::as_i64).unwrap_or(1).max(1);
    let count = rule.get("count").and_then(Value::as_i64).unwrap_or(10).clamp(1, 500);
    (0..count)
        .map(|n| {
            let (s, e) = (start + n * step, end + n * step);
            let mut one = event.clone();
            if let Some(map) = one.as_object_mut() {
                map.insert("id".into(), json!(format!("{id}-{n}")));
                map.insert("start".into(), json!(text(s)));
                map.insert("recurrenceId".into(), json!(text(s)));
                map.insert("baseEventId".into(), json!(id));
                map.insert("recurrenceRule".into(), Value::Null);
            }
            (format!("{id}-{n}"), s, e, one)
        })
        .collect()
}

impl Data {
    /// The account a calendars method names: this one, or the shared one.
    fn calendars_account(&self, args: &Map<String, Value>) -> Outcome<String> {
        match args.get("accountId").and_then(Value::as_str) {
            Some(ACCOUNT) => Ok(ACCOUNT.to_string()),
            Some(id) if self.calendars.shared.as_ref().is_some_and(|(shared, _)| shared == id) => Ok(id.to_string()),
            Some(_) => Err(refuse("accountNotFound", "no such account")),
            None => Err(invalid("accountId is needed")),
        }
    }

    /// The session, with calendars in it when they are on.
    pub(super) fn with_calendars(&self, mut session: Value) -> Value {
        if !self.calendars.on {
            return session;
        }
        let longest = format!("P{}D", self.calendars.longest.unwrap_or(1_000));
        let capability = json!({"maxCalendarsPerEvent": null, "minDateTime": "1900-01-01T00:00:00Z", "maxDateTime": "2200-01-01T00:00:00Z",
            "maxExpandedQueryDuration": longest, "maxParticipantsPerEvent": null, "mayCreateCalendar": false});
        for (at, says) in [
            ("/capabilities".to_string(), json!({})),
            (format!("/accounts/{ACCOUNT}/accountCapabilities"), capability.clone()),
            ("/primaryAccounts".to_string(), json!(ACCOUNT)),
        ] {
            if let Some(Value::Object(map)) = session.pointer_mut(&at) {
                map.insert(CALENDARS.to_string(), says);
            }
        }
        if let Some((id, name)) = &self.calendars.shared
            && let Some(Value::Object(accounts)) = session.pointer_mut("/accounts")
        {
            let entry = accounts
                .entry(id.clone())
                .or_insert_with(|| json!({"name": name, "isPersonal": false, "isReadOnly": true, "accountCapabilities": {}}));
            if let Some(Value::Object(caps)) = entry.pointer_mut("/accountCapabilities") {
                caps.insert(CALENDARS.to_string(), capability);
            }
        }
        session
    }

    /// One of the methods of calendars.
    pub(super) fn calendars_method(&mut self, name: &str, args: &Map<String, Value>) -> Outcome<Value> {
        match name {
            "Calendar/get" => self.calendar_get(args),
            "CalendarEvent/query" => self.event_query(args),
            _ => self.event_get(args),
        }
    }

    fn calendar_get(&self, args: &Map<String, Value>) -> Outcome<Value> {
        allow_only(args, &["accountId", "ids", "properties"])?;
        let account = self.calendars_account(args)?;
        let wanted = ids(args, self.max_get)?;
        let list: Vec<Value> = self
            .calendars
            .calendars
            .iter()
            .filter(|c| c.account == account && wanted.as_ref().is_none_or(|w| w.contains(&c.id)))
            .map(|c| {
                json!({"id": c.id, "name": c.name, "color": c.color, "sortOrder": c.sort, "isSubscribed": c.subscribed, "isVisible": true,
                    "isDefault": c.default, "defaultAlertsWithTime": null, "defaultAlertsWithoutTime": null,
                    "myRights": {"mayReadFreeBusy": true, "mayReadItems": c.may_read, "mayWriteAll": false, "mayWriteOwn": false,
                        "mayUpdatePrivate": false, "mayRSVP": false, "mayShare": false, "mayDelete": false}})
            })
            .collect();
        Ok(json!({"accountId": account, "state": format!("k{}", self.calendars.version), "list": list, "notFound": []}))
    }

    fn event_query(&mut self, args: &Map<String, Value>) -> Outcome<Value> {
        allow_only(args, &["accountId", "filter", "sort", "position", "limit", "calculateTotal", "expandRecurrences", "timeZone"])?;
        let account = self.calendars_account(args)?;
        let filter = args.get("filter").and_then(Value::as_object).cloned().unwrap_or_default();
        let zone = args.get("timeZone").and_then(Value::as_str).map_or(Some(Zone::UTC), Zone::named);
        let Some(zone) = zone else { return Err(invalid("no such timeZone")) };
        let after = filter.get("after").and_then(Value::as_str).and_then(parse).map(|w| zone.instant(w));
        let before = filter.get("before").and_then(Value::as_str).and_then(parse).map(|w| zone.instant(w));
        let expand = args.get("expandRecurrences").and_then(Value::as_bool).unwrap_or(false);
        let (Some(after), Some(before)) = (after, before) else {
            return Err(invalid("expandRecurrences needs after and before"));
        };
        if !expand {
            return Err(invalid("this server lists only expanded events"));
        }
        let longest = i64::from(self.calendars.longest.unwrap_or(1_000)) * 86_400;
        if before - after > longest {
            return Err(refuse("expandDurationTooLarge", "that stretch is longer than the server expands at once"));
        }
        let in_calendar = filter.get("inCalendar").and_then(Value::as_str).map(str::to_string);
        let mut all: Vec<(Timestamp, String)> = Vec::new();
        for (id, (a, event)) in &self.calendars.events {
            if *a != account || !self.calendars.readable(event) {
                continue;
            }
            if in_calendar.as_ref().is_some_and(|c| event.pointer(&format!("/calendarIds/{c}")) != Some(&Value::Bool(true))) {
                continue;
            }
            let floating = event.get("timeZone").is_none_or(Value::is_null);
            let own = event.get("timeZone").and_then(Value::as_str).and_then(Zone::named);
            for (one, s, e, _) in occurrences(id, event) {
                // (A floating one's wall-clock times, read in the query's zone; another's in its own.)
                let shift = match own {
                    _ if floating => zone.instant(DateTime::from_timestamp(s, 0)) - s,
                    Some(own) => own.instant(DateTime::from_timestamp(s, 0)) - s,
                    None => 0,
                };
                let (s, e) = (s + shift, e + shift);
                if e > after && s < before {
                    all.push((s, one));
                }
            }
        }
        all.sort();
        let position = number(args, "position")?.unwrap_or(0);
        let limit = number(args, "limit")?.unwrap_or(usize::MAX).min(self.max_get);
        let ids: Vec<&String> = all.iter().skip(position).take(limit).map(|(_, id)| id).collect();
        let query_state = if self.calendars.query_moves {
            self.calendars.next = self.calendars.next.saturating_add(1);
            format!("q{}", self.calendars.next)
        } else {
            format!("k{}", self.calendars.version)
        };
        Ok(json!({"accountId": account, "queryState": query_state, "canCalculateChanges": false, "position": position,
            "ids": ids, "total": all.len(), "limit": limit}))
    }

    fn event_get(&self, args: &Map<String, Value>) -> Outcome<Value> {
        allow_only(args, &["accountId", "ids", "properties"])?;
        let account = self.calendars_account(args)?;
        let Some(wanted) = ids(args, self.max_get)? else { return Err(invalid("this server answers events by id only")) };
        let properties: Option<Vec<String>> = match args.get("properties") {
            None | Some(Value::Null) => None,
            Some(Value::Array(items)) => Some(items.iter().filter_map(Value::as_str).map(str::to_string).collect()),
            Some(_) => return Err(invalid("properties is a list, or null")),
        };
        let shown = |e: &Value| match &properties {
            None => e.clone(),
            Some(names) => Value::Object(
                e.as_object().into_iter().flatten().filter(|(k, _)| *k == "id" || names.contains(k)).map(|(k, v)| (k.clone(), v.clone())).collect(),
            ),
        };
        let (mut list, mut not_found) = (Vec::new(), Vec::new());
        for id in wanted {
            let base = id.rsplit_once('-').map_or(id.as_str(), |(base, _)| base);
            let found = [id.as_str(), base]
                .into_iter()
                .filter_map(|key| self.calendars.events.get(key))
                .filter(|(a, e)| *a == account && self.calendars.readable(e))
                .find_map(|(_, e)| occurrences(base, e).into_iter().find(|(one, ..)| *one == id).map(|(.., v)| v));
            match found {
                Some(event) => list.push(shown(&event)),
                None => not_found.push(id),
            }
        }
        Ok(json!({"accountId": account, "state": format!("k{}", self.calendars.version), "list": list, "notFound": not_found}))
    }
}
