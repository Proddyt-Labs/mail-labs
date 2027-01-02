// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A calendar event as JMAP for Calendars keeps it (a JSCalendar Event, RFC 8984, with the properties
//! draft-ietf-jmap-calendars-35 §5 adds) read as MailCraft's [`RemoteEvent`], and a calendar
//! (draft §4) as a [`RemoteCalendar`]. Read only: nothing here writes an event.
//!
//! - **Times.** `start` is a local date-time in the event's `timeZone` (an IANA name); an event with no
//!   zone (a floating one) is read in the zone the request names. Its end is `start` plus `duration`
//!   (RFC 8984 §1.4.6: days are counted on the calendar, the time part in seconds). An event that is
//!   shown without a time (`showWithoutTime`) is whole days: the days its `start` and `duration` name,
//!   as midnights in UTC, as the model keeps them.
//! - **An occurrence** of a repeating event comes as an event of its own, the server having expanded the
//!   series (`expandRecurrences`, draft §5.11): no rule and no series is read, and it is a single event
//!   here, under the id the server gave it. When the series has it is kept with it (`recurrenceId`,
//!   RFC 8984 §4.3.1: a local date-time in `recurrenceIdTimeZone`, else in the event's `timeZone`, else
//!   floating as `start` is; for whole days, midnight UTC of its day): what a `RECURRENCE-ID` names it by.
//! - **People.** A participant's address is its `email`, else the `mailto:` of its `calendarAddress`
//!   (draft-35, JSCalendar as revised), else that of its `sendTo` (RFC 8984, as older servers write it).
//!   The organizer is the participant whose `calendarAddress` is the event's `organizerCalendarAddress`,
//!   else the one that owns the event (`isOwner`, or `roles` that say `owner`), else the `mailto:` the
//!   event's `organizerCalendarAddress` or (older servers) `replyTo` names; the others are those
//!   invited, `optional` when their `role` or `roles` say so, each with their answer
//!   (`participationStatus`). The account's own answer is the one of the participant with the account's
//!   address.
//! - **The rest.** `locations` (the first by key with a name), `description` (plain text only),
//!   `freeBusyStatus` and `status`, `privacy`, `alerts` (the earliest offset before the start of those
//!   shown on the device, not those the server mails, draft §6; the calendar's own when
//!   `useDefaultAlerts` says so), `keywords` as categories, `updated`.
//!
//! Everything is hostile: a value of the wrong type is as good as none, numbers are bounded, nothing is
//! indexed; the run cuts every string to size as soon as an event is read ([`RemoteEvent::tidy`]).

use mailcraft_model::remote::{RemoteCalendar, RemoteEvent, RemoteEventKind};
use mailcraft_model::{Address, Attendee, CalendarOwner, Response, Rgb, Rights, ShowAs};
use mailcraft_time::{Date, DateTime, Timestamp, Zone};
use serde_json::{Map, Value};

/// The properties of an event that are read: the organizer's address as draft-35 names it
/// (`organizerCalendarAddress`) and as older servers did (`replyTo`); for an occurrence, when the
/// series has it (`recurrenceId`, in `recurrenceIdTimeZone`).
pub(super) const EVENT_PROPERTIES: [&str; 24] = [
    "id",
    "calendarIds",
    "uid",
    "title",
    "description",
    "descriptionContentType",
    "locations",
    "start",
    "duration",
    "timeZone",
    "recurrenceId",
    "recurrenceIdTimeZone",
    "showWithoutTime",
    "status",
    "freeBusyStatus",
    "privacy",
    "participants",
    "organizerCalendarAddress",
    "replyTo",
    "isOrigin",
    "alerts",
    "useDefaultAlerts",
    "keywords",
    "updated",
];

/// The properties of a calendar that are read.
pub(super) const CALENDAR_PROPERTIES: [&str; 9] =
    ["id", "name", "color", "sortOrder", "isSubscribed", "isDefault", "myRights", "defaultAlertsWithTime", "defaultAlertsWithoutTime"];

/// Most participants, locations, alerts and keywords of one event that are looked at.
const MAX_ENTRIES: usize = 256;
/// The longest duration taken (a hundred years, in days), and the longest reminder (four weeks, in minutes).
const MAX_DAYS: i64 = 36_600;
const MAX_REMINDER: i64 = 40_320;

/// What a run knows when it reads an event: the zone a floating one is in, the account's address (whose
/// answer is the owner's), whether the event is in the account's own calendars (only then does `isOrigin`
/// say the owner organizes it), and the calendar's default reminders, in minutes before the start (for
/// events with a time and for whole days).
pub(super) struct Reading<'a> {
    pub(super) floating: Zone,
    pub(super) email: &'a str,
    pub(super) own: bool,
    pub(super) defaults: (Option<u32>, Option<u32>),
}

/// A calendar as the run uses it: the server's id, where it comes in the list, and what it says.
#[derive(Clone, Debug)]
pub(super) struct Listed {
    pub(super) id: String,
    pub(super) sort: u64,
    pub(super) default: bool,
    pub(super) subscribed: Option<bool>,
    pub(super) may_read: bool,
    pub(super) calendar: RemoteCalendar,
    pub(super) defaults: (Option<u32>, Option<u32>),
}

/// A calendar of the list (draft §4), when it has an id that can be one: always read only here; whose it
/// is, for one in another person's account (`owner`).
pub(super) fn calendar(value: &Value, owner: Option<&CalendarOwner>) -> Option<Listed> {
    let id = value.get("id").and_then(Value::as_str).filter(|id| crate::Id::new(id).is_ok())?;
    let right = |name: &str| value.get("myRights").and_then(|r| r.get(name)).and_then(Value::as_bool);
    let name = value.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let calendar = RemoteCalendar {
        id: id.to_string(),
        name,
        color: value.get("color").and_then(Value::as_str).and_then(color),
        rights: Rights::Read,
        owner: owner.cloned(),
        ..Default::default()
    };
    Some(Listed {
        id: id.to_string(),
        sort: value.get("sortOrder").and_then(Value::as_u64).unwrap_or(0),
        default: value.get("isDefault").and_then(Value::as_bool).unwrap_or(false),
        subscribed: value.get("isSubscribed").and_then(Value::as_bool),
        // (A server that says nothing of the rights lets the events be read.)
        may_read: right("mayReadItems") != Some(false),
        calendar,
        defaults: (earliest_alert(value.get("defaultAlertsWithTime")), earliest_alert(value.get("defaultAlertsWithoutTime"))),
    })
}

/// A calendar's colour: `#rrggbb` or `#rgb` (CSS Color 3 §4.2.1); a colour's name is not read.
pub(super) fn color(text: &str) -> Option<Rgb> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        6 => Rgb::parse(hex),
        3 => {
            let doubled: String = hex.chars().flat_map(|c| [c, c]).collect();
            Rgb::parse(&doubled)
        }
        _ => None,
    }
}

/// The id of an event, when it is one.
pub(super) fn id_of(event: &Value) -> Option<String> {
    event.get("id").and_then(Value::as_str).filter(|id| crate::Id::new(id).is_ok()).map(str::to_string)
}

/// Whether an event is in the calendar `id` (its entry of `calendarIds` set to true): a look-up in the
/// whole map, however many entries it has, for each calendar read (a capped number of them).
pub(super) fn is_in(event: &Value, id: &str) -> bool {
    event.get("calendarIds").and_then(Value::as_object).and_then(|ids| ids.get(id)) == Some(&Value::Bool(true))
}

/// The event `value` as MailCraft takes it, under the id `id` (what the run calls it); `None` for one
/// whose start can't be read.
pub(super) fn read(value: &Value, id: &str, reading: &Reading<'_>) -> Option<RemoteEvent> {
    let text = |name: &str| value.get(name).and_then(Value::as_str).unwrap_or("").to_string();
    let wall = value.get("start").and_then(Value::as_str).and_then(local_date_time)?;
    let (days, seconds) = value.get("duration").and_then(Value::as_str).and_then(duration).unwrap_or((0, 0));
    let all_day = value.get("showWithoutTime").and_then(Value::as_bool).unwrap_or(false);
    let zone_name = value.get("timeZone").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let (start, end) = if all_day {
        // The days it names, whatever its zone: midnight UTC of the first, and of the day after the last.
        let first = wall.date;
        let count = if seconds > 0 { days.saturating_add(1) } else { days }.clamp(1, MAX_DAYS);
        (DateTime::at_midnight(first).to_timestamp(0), DateTime::at_midnight(first.add_days(count)).to_timestamp(0))
    } else {
        let zone = Zone::named(&zone_name).unwrap_or(reading.floating);
        let start = zone.instant(wall);
        let end = zone.instant(wall.add_days(days)).saturating_add(seconds);
        (start, end.max(start))
    };
    // For an occurrence: when the series has it, by the zone it is written in.
    let original = value.get("recurrenceId").and_then(Value::as_str).and_then(local_date_time).map(|wall| {
        if all_day {
            return DateTime::at_midnight(wall.date).to_timestamp(0);
        }
        let named = value.get("recurrenceIdTimeZone").and_then(Value::as_str).and_then(|name| Zone::named(name.trim()));
        named.or_else(|| Zone::named(&zone_name)).unwrap_or(reading.floating).instant(wall)
    });
    let zone = if all_day || Zone::named(&zone_name).is_none() { String::new() } else { zone_name };
    let description = match value.get("descriptionContentType").and_then(Value::as_str) {
        None => text("description"),
        Some(kind) if kind.trim().to_ascii_lowercase().starts_with("text/plain") => text("description"),
        // (HTML is not read as text here.)
        Some(_) => String::new(),
    };
    let (organizer, attendees, response) = people(value, reading.email);
    let is_organizer =
        (reading.own && (organizer.is_some() || !attendees.is_empty())).then(|| value.get("isOrigin").and_then(Value::as_bool)).flatten();
    let status = text("status");
    let show_as = match value.get("freeBusyStatus").and_then(Value::as_str) {
        Some("free") => ShowAs::Free,
        _ if status == "tentative" => ShowAs::Tentative,
        _ => ShowAs::Busy,
    };
    let reminder = if value.get("useDefaultAlerts").and_then(Value::as_bool) == Some(true) {
        if all_day { reading.defaults.1 } else { reading.defaults.0 }
    } else {
        earliest_alert(value.get("alerts"))
    };
    Some(RemoteEvent {
        id: id.to_string(),
        uid: text("uid"),
        title: text("title"),
        location: location(value),
        description,
        start,
        end,
        all_day,
        start_zone: zone.clone(),
        end_zone: zone,
        organizer,
        attendees,
        response,
        show_as,
        private: matches!(value.get("privacy").and_then(Value::as_str), Some("private" | "secret")),
        cancelled: status == "cancelled",
        kind: RemoteEventKind::Single,
        reminder_minutes: reminder,
        modified: value.get("updated").and_then(Value::as_str).and_then(utc_date_time).unwrap_or(0),
        is_organizer,
        categories: keywords(value),
        original,
        ..Default::default()
    })
}

/// The first location with a name, by key.
fn location(value: &Value) -> String {
    let Some(map) = value.get("locations").and_then(Value::as_object) else { return String::new() };
    let mut named: Vec<(&String, &str)> = map
        .iter()
        .take(MAX_ENTRIES)
        .filter_map(|(key, place)| Some((key, place.get("name").and_then(Value::as_str).filter(|n| !n.trim().is_empty())?)))
        .collect();
    named.sort_by(|a, b| a.0.cmp(b.0));
    named.first().map(|(_, name)| (*name).to_string()).unwrap_or_default()
}

/// The keywords set to true, as categories.
fn keywords(value: &Value) -> Vec<String> {
    let Some(map) = value.get("keywords").and_then(Value::as_object) else { return Vec::new() };
    map.iter().take(MAX_ENTRIES).filter(|(_, on)| **on == Value::Bool(true)).map(|(name, _)| name.clone()).collect()
}

/// A participant's address: its `email`, else the `mailto:` of its `calendarAddress`, else the `mailto:`
/// its `sendTo` names for iMIP.
fn address_of(participant: &Map<String, Value>) -> Option<Address> {
    let mail = participant
        .get("email")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| participant.get("calendarAddress").and_then(Value::as_str).and_then(mailto))
        .or_else(|| participant.get("sendTo").and_then(|s| s.get("imip")).and_then(Value::as_str).and_then(mailto))?;
    let name = participant.get("name").and_then(Value::as_str).unwrap_or("");
    Some(Address::new(name, mail.trim()))
}

/// The address of a `mailto:` URI (RFC 6068), without its query.
fn mailto(uri: &str) -> Option<String> {
    let rest = uri.trim();
    let scheme = rest.get(..7).filter(|s| s.eq_ignore_ascii_case("mailto:"))?;
    let address = rest.get(scheme.len()..)?.split('?').next().unwrap_or("").trim();
    (!address.is_empty()).then(|| address.to_string())
}

fn answer(participant: &Map<String, Value>) -> Response {
    match participant.get("participationStatus").and_then(Value::as_str) {
        Some("accepted") => Response::Accepted,
        Some("tentative") => Response::Tentative,
        Some("declined") => Response::Declined,
        _ => Response::None,
    }
}

/// The organizer, those invited, and the answer of the participant with the address `email`.
fn people(value: &Value, email: &str) -> (Option<Address>, Vec<Attendee>, Response) {
    let mut list: Vec<(&String, &Map<String, Value>)> = value
        .get("participants")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(|(k, p)| Some((k, p.as_object()?)))
        .collect();
    list.sort_by(|a, b| a.0.cmp(b.0));
    // (`roles` as RFC 8984 has them, `role` and `isOwner` as the revision draft-35 reads does.)
    let role = |p: &Map<String, Value>, name: &str| {
        p.get("roles").and_then(|r| r.get(name)) == Some(&Value::Bool(true)) || p.get("role").and_then(Value::as_str) == Some(name)
    };
    let owns = |p: &Map<String, Value>| role(p, "owner") || p.get("isOwner") == Some(&Value::Bool(true));
    let organizing = value.get("organizerCalendarAddress").and_then(Value::as_str).and_then(mailto);
    let calendar_address = |p: &Map<String, Value>| p.get("calendarAddress").and_then(Value::as_str).and_then(mailto);
    let is_organizing = |p: &Map<String, Value>| organizing.as_ref().is_some_and(|o| calendar_address(p).is_some_and(|a| a.eq_ignore_ascii_case(o)));
    let replying = || value.get("replyTo").and_then(|r| r.get("imip")).and_then(Value::as_str).and_then(mailto);
    let organizer = list
        .iter()
        .find(|(_, p)| is_organizing(p))
        .or_else(|| list.iter().find(|(_, p)| owns(p)))
        .and_then(|(_, p)| address_of(p))
        .or_else(|| organizing.clone().or_else(replying).map(|mail| Address::new("", &mail)));
    let same = |a: &Address, b: &str| !b.trim().is_empty() && a.email.trim().eq_ignore_ascii_case(b.trim());
    let mut response = Response::None;
    let mut attendees = Vec::new();
    for (_, p) in &list {
        let Some(address) = address_of(p) else { continue };
        if same(&address, email) {
            response = answer(p);
        }
        // The organizer is not among those invited, unless the roles say it attends too.
        if organizer.as_ref().is_some_and(|o| same(o, &address.email)) && !role(p, "attendee") {
            continue;
        }
        attendees.push(Attendee { address, optional: role(p, "optional"), response: answer(p) });
    }
    (organizer, attendees, response)
}

/// The earliest reminder of a map of alerts (RFC 8984 §4.5.2): minutes before the start, from an
/// `OffsetTrigger` relative to the start (the default) whose offset is not after it, of an alert shown
/// on the device (`action` `display`, the default). One the server mails (`email`) is not the
/// client's to act on (draft §6), nor one of another kind.
pub(super) fn earliest_alert(alerts: Option<&Value>) -> Option<u32> {
    let map = alerts?.as_object()?;
    map.values()
        .take(MAX_ENTRIES)
        .filter_map(|alert| {
            if alert.get("action").and_then(Value::as_str).is_some_and(|a| a != "display") {
                return None;
            }
            let trigger = alert.get("trigger")?;
            if trigger.get("@type").and_then(Value::as_str).is_some_and(|t| t != "OffsetTrigger") {
                return None;
            }
            if trigger.get("relativeTo").and_then(Value::as_str).is_some_and(|r| r != "start") {
                return None;
            }
            let (days, seconds) = signed_duration(trigger.get("offset")?.as_str()?)?;
            let before = days.saturating_mul(-86_400).saturating_sub(seconds);
            (before >= 0).then(|| (before / 60).min(MAX_REMINDER))
        })
        .max()
        .and_then(|minutes| u32::try_from(minutes).ok())
}

/// A `LocalDateTime` (RFC 8984 §1.4.4): `YYYY-MM-DDThh:mm:ss`, fractions of a second left out.
pub(super) fn local_date_time(text: &str) -> Option<DateTime> {
    let text = text.trim();
    if text.len() < 19 || !text.is_ascii() {
        return None;
    }
    let date = Date::parse_iso(text.get(..10)?)?;
    if !text.get(10..11)?.eq_ignore_ascii_case("T") {
        return None;
    }
    let part = |at: usize| text.get(at..at.saturating_add(2)).filter(|p| p.bytes().all(|b| b.is_ascii_digit())).and_then(|p| p.parse::<u8>().ok());
    if text.get(13..14) != Some(":") || text.get(16..17) != Some(":") {
        return None;
    }
    let rest = text.get(19..)?;
    if !(rest.is_empty() || (rest.starts_with('.') && rest.get(1..).is_some_and(|f| !f.is_empty() && f.bytes().all(|b| b.is_ascii_digit())))) {
        return None;
    }
    DateTime::new(date, part(11)?, part(14)?, part(17)?)
}

/// A `UTCDateTime` (RFC 8984 §1.4.3): a `LocalDateTime` and `Z`.
pub(super) fn utc_date_time(text: &str) -> Option<Timestamp> {
    let local = text.trim().strip_suffix('Z').or_else(|| text.trim().strip_suffix('z'))?;
    Some(local_date_time(local)?.to_timestamp(0))
}

/// A `Duration` (RFC 8984 §1.4.6): days (weeks counted as seven) and whole seconds, both not negative.
pub(super) fn duration(text: &str) -> Option<(i64, i64)> {
    let (days, seconds) = signed_duration(text)?;
    (days >= 0 && seconds >= 0).then_some((days, seconds))
}

/// A `SignedDuration` (RFC 8984 §1.4.7): `-` makes both parts negative.
pub(super) fn signed_duration(text: &str) -> Option<(i64, i64)> {
    let text = text.trim();
    if text.len() > 64 || !text.is_ascii() {
        return None;
    }
    let (sign, rest) = match text.as_bytes().first()? {
        b'-' => (-1, text.get(1..)?),
        b'+' => (1, text.get(1..)?),
        _ => (1, text),
    };
    let rest = rest.strip_prefix('P')?;
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut days: i64 = 0;
    let mut seconds: i64 = 0;
    let mut any = false;
    let mut number = String::new();
    for c in date.chars() {
        match c {
            '0'..='9' => number.push(c),
            'W' | 'D' => {
                let n: i64 = number.parse().ok()?;
                number.clear();
                let n = if c == 'W' { n.checked_mul(7)? } else { n };
                days = days.checked_add(n)?.min(MAX_DAYS);
                any = true;
            }
            _ => return None,
        }
    }
    if !number.is_empty() {
        return None;
    }
    if let Some(time) = time {
        if time.is_empty() {
            return None;
        }
        // (Seconds may have a fraction, `PT1.5S`: it is left out.)
        let mut fraction: Option<usize> = None;
        for c in time.chars() {
            match c {
                '0'..='9' if fraction.is_some() => fraction = fraction.map(|n| n.saturating_add(1)),
                '0'..='9' => number.push(c),
                '.' if fraction.is_none() && !number.is_empty() => fraction = Some(0),
                'H' | 'M' | 'S' => {
                    if (c != 'S' && fraction.is_some()) || fraction == Some(0) {
                        return None;
                    }
                    fraction = None;
                    let n: i64 = number.parse().ok()?;
                    number.clear();
                    let unit = match c {
                        'H' => 3_600,
                        'M' => 60,
                        _ => 1,
                    };
                    seconds = seconds.checked_add(n.checked_mul(unit)?)?.min(MAX_DAYS.saturating_mul(86_400));
                    any = true;
                }
                _ => return None,
            }
        }
        if !number.is_empty() || fraction.is_some() {
            return None;
        }
    }
    any.then_some((days.saturating_mul(sign), seconds.saturating_mul(sign)))
}

/// A `LocalDateTime` of a wall-clock time, for a query's `after` and `before`.
pub(super) fn local_text(wall: DateTime) -> String {
    format!("{}T{:02}:{:02}:{:02}", wall.date.iso(), wall.hour, wall.minute, wall.second)
}
