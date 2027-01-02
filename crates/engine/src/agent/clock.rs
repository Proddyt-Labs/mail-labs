// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The times in an agent's question, and the clock they are by.
//!
//! The time of an appointment, of a to-do's reminder or of automatic replies is by the clock of the
//! zone the calendar is shown in, which an agent may change without a question (`view.timeZone`),
//! or by that of a zone the call names beside it (`startZone`); an offset written with it is not
//! read ([`p::datetime`]). The owner reads a time as one by the clock of their computer. So a time
//! in a question is the one its command takes, with the clock named when it isn't the computer's
//! own; and the yes holds only while the calendar's zone and the computer's are the ones it was
//! asked by ([`Clocks`]).

use mailcraft_model::Event;
use mailcraft_model::zoned::{OffsetAt, instant_at, instant_of, wall_of};
use mailcraft_time::{Date, Timestamp, Zone};
use serde_json::Value;

use crate::cmd::remote::offset_of;
use crate::cmd::zones::Times;
use crate::{Session, p};

/// What a question calls `zone`; `None` for this computer's own.
fn name(s: &Session, zone: Zone) -> Option<String> {
    if zone == s.system_zone() {
        return None;
    }
    let id = zone.id();
    // (`Etc/GMT-5` is five hours east of UTC, and `EST` keeps the winter's hour in summer: read as
    // they are written they are other clocks. The system's zone may have no name.)
    let misleads = id.is_empty() || id.starts_with("Etc/") || matches!(id.as_str(), "EST" | "MST" | "HST");
    Some(if misleads { zone.offset_label(s.now()) } else { mailcraft_names::shown(&id, 60) })
}

/// ` by the clock in Asia/Tokyo`: said after a time that is by the clock of `zone`. Nothing for
/// this computer's own zone.
fn by_clock(s: &Session, zone: Zone) -> String {
    name(s, zone).map(|name| format!(" by the clock in {name}")).unwrap_or_default()
}

/// [`by_clock`] for the zone the calendar is shown in, which a time, or a day of one, is by when
/// the call names no other.
pub(super) fn by_calendar(s: &Session) -> String {
    by_clock(s, s.zone())
}

/// Said after the days a rule reads, which go by the calendar's zone whichever that is when the
/// rule runs.
pub(super) fn by_the_calendar_then(s: &Session) -> String {
    name(s, s.zone()).map(|name| format!(" by the calendar's clock (now in {name})")).unwrap_or_default()
}

/// The day the calendar shows the occurrence of the series' day `day` on: for a series that
/// repeats by the clock of a zone of its own it can be the day beside the one it counts by.
pub(super) fn day_shown(s: &Session, event: &Event, day: Date) -> Date {
    event.occurrence_times(day, &offset_of(s)).0.date
}

/// `at` as the clock with these offsets shows it (`2026-10-16T09:00`, `sep` between the day and
/// the time); of a time it shows twice, as it goes back, which of the two.
fn moment(at: Timestamp, sep: char, offset_at: OffsetAt) -> String {
    let (wall, repeated) = wall_of(at, offset_at);
    let twice = instant_of(wall, true, offset_at) != instant_of(wall, false, offset_at);
    let which = match (twice, repeated) {
        (false, _) => "",
        (true, false) => " (before the clocks go back)",
        (true, true) => " (after the clocks go back)",
    };
    let seconds = if wall.second == 0 { String::new() } else { format!(":{:02}", wall.second) };
    format!("{}{sep}{:02}:{:02}{seconds}{which}", wall.date.iso(), wall.hour, wall.minute)
}

/// The time mail waits for, to the minute, by the calendar's clock.
pub(super) fn send_time(s: &Session, at: Timestamp) -> String {
    moment(at.div_euclid(60).saturating_mul(60), ' ', &offset_of(s)) + &by_calendar(s)
}

const NO_TIME: &str = "a time not given";

/// ` from … to …`: the range that automatic replies set with `params` go out in, by the calendar's
/// clock, as the command reads it.
pub(super) fn replies_range(s: &Session, params: &Value) -> String {
    let Ok((start, end)) = crate::cmd::auto_replies::range(s, params) else {
        // (Not a time, or not an account that has them: the command refuses it.)
        let given = |key: &str| p::str(params, key).map_or_else(|| NO_TIME.to_string(), super::quoted);
        return format!(" from {} to {}", given("start"), given("end"));
    };
    let said = |at: Option<Timestamp>| at.map_or_else(|| NO_TIME.to_string(), |at| moment(at, 'T', &offset_of(s)));
    format!(" from {} to {}{}", said(start), said(end), by_calendar(s))
}

/// The time `text` gives and the clock it is by, as a command takes it: by the clock of `zone`
/// (`None`: the calendar's), whatever else the text says. One that clock never shows is said as
/// what it shows instead. A whole day (`whole`) is by no clock. `None` for a text that is no time,
/// which the command refuses.
pub(super) fn given(s: &Session, text: &str, zone: Option<Zone>, whole: bool) -> Option<(String, String)> {
    let (wall, _) = mailcraft_time::parse_iso(text)?;
    if whole {
        return Some((wall.date.iso(), String::new()));
    }
    let calendar = offset_of(s);
    let offset_at = |at| zone.map_or_else(|| calendar(at), |zone| zone.offset_at(at));
    Some((moment(instant_at(wall, &offset_at), 'T', &offset_at), by_clock(s, zone.unwrap_or_else(|| s.zone()))))
}

/// The zones that a start and an end given to `id` are by (`None`: the calendar's), and whether
/// the event takes whole days, as the command reads them.
fn of_event(s: &Session, id: &str, params: &Value) -> (Option<Zone>, Option<Zone>, bool) {
    let new = Event::default();
    let before = if id == "calendar.edit" { super::named_event(s, params).unwrap_or(&new) } else { &new };
    // (A zone the call names wrongly is refused by the command.)
    let (start, end) = Times::of(s, before).clocks(params).ok().flatten().unwrap_or_default();
    (start, end, p::bool(params, "allDay").unwrap_or(before.all_day))
}

/// When the event that `id` makes starts, with its clock. `None` for a call the command refuses.
pub(super) fn new_event_start(s: &Session, id: &str, params: &Value) -> Option<String> {
    let Some(text) = p::str(params, "start").filter(|text| !text.trim().is_empty()) else { return start_left_out(s, params) };
    let (zone, _, whole) = of_event(s, id, params);
    Some(given(s, text, zone, whole).map_or_else(|| super::quoted(text), |(at, by)| at + &by))
}

/// The start that a new event gets when the call gives none: by the day in view, which an agent
/// changes unasked. `None` when it gives one, or the command refuses the call.
fn start_left_out(s: &Session, params: &Value) -> Option<String> {
    if p::str(params, "start").is_some_and(|text| !text.trim().is_empty()) {
        return None;
    }
    let event = crate::cmd::calendar::drafted(s, params).ok()?;
    if event.all_day {
        return Some(event.start.date.iso());
    }
    let offset_at = offset_of(s);
    Some(moment(event.instants(&offset_at).0, 'T', &offset_at) + &by_calendar(s))
}

/// The params of `id` for a question that shows the call as it came, each time in them with its
/// clock ([`given`]), and a new event's start when the call leaves it out. A text that is no time
/// stays as it is.
pub(super) fn params_said(s: &Session, id: &str, params: &Value) -> Value {
    let mut said = params.clone();
    let mut say = |key: &str, as_said: &dyn Fn(&str) -> Option<String>| {
        if let Some(Value::String(text)) = said.get_mut(key)
            && let Some(time) = as_said(text)
        {
            *text = time;
        }
    };
    match id {
        "calendar.new" | "calendar.newMeeting" | "calendar.edit" | "people.meeting" => {
            let (start, end, whole) = of_event(s, id, params);
            say("start", &|text| given(s, text, start, whole).map(|(at, by)| at + &by));
            say("end", &|text| given(s, text, end, whole).map(|(at, by)| at + &by));
        }
        // (These read no zone beside their times; a whole-day item goes to a day.)
        "calendar.move" | "calendar.propose" => {
            let whole = id == "calendar.move" && super::named_event(s, params).is_some_and(|event| event.all_day);
            for key in ["start", "end"] {
                say(key, &|text| given(s, text, None, whole).map(|(at, by)| at + &by));
            }
        }
        "calendar.copy" => {
            let whole = p::bool(params, "allDay").unwrap_or_else(|| super::named_event(s, params).is_some_and(|event| event.all_day));
            for key in ["start", "end"] {
                say(key, &|text| given(s, text, None, whole).map(|(at, by)| at + &by));
            }
        }
        // (`due` and `start` are days, by no clock.)
        "tasks.new" | "tasks.edit" => say("reminder", &|_| {
            let at = crate::cmd::tasks::reminder(s, params).ok()??;
            Some(moment(at, 'T', &offset_of(s)) + &by_calendar(s))
        }),
        _ => {}
    }
    // (The day an occurrence starts on by the calendar's clock.)
    if matches!(id, "calendar.edit" | "calendar.move" | "calendar.propose" | "calendar.respond" | "calendar.forward") {
        let timed = super::named_event(s, params).is_some_and(|event| !event.all_day);
        say("occurrence", &|text| Date::parse_iso(text).filter(|_| timed).map(|day| day.iso() + &by_calendar(s)));
    }
    // (A number of seconds, which nobody reads, or a time with an offset of its own.)
    if id == "mail.snooze"
        && let (Ok(at), Some(until)) = (crate::cmd::snooze::until(s, params), said.get_mut("until"))
    {
        *until = send_time(s, at).into();
    }
    // The other time that goes along with an answer.
    if id == "calendar.respond"
        && let Some(Value::Object(propose)) = said.get_mut("propose")
    {
        for key in ["start", "end"] {
            if let Some(Value::String(text)) = propose.get_mut(key)
                && let Some((at, by)) = given(s, text, None, false)
            {
                *text = at + &by;
            }
        }
    }
    if matches!(id, "calendar.new" | "calendar.newMeeting" | "people.meeting")
        && let Value::Object(said) = &mut said
        && let Some(start) = start_left_out(s, params)
    {
        said.insert("start".into(), start.into());
    }
    said
}

/// The zones a question was asked by, and with them the moments its call gives: a zone without a
/// name ([`Zone::LOCAL`]) is told from another only by the hours it keeps, and what the call names
/// is the same while they are the same at those.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Clocks {
    calendar: Zone,
    computer: Zone,
    times: [Option<Timestamp>; 5],
}

impl Clocks {
    pub(super) fn now(s: &Session, params: &Value) -> Clocks {
        let of = |v: &Value, key: &str| p::datetime(v, key).ok().flatten().map(|at| s.instant_of(at));
        let given = |key: &str| of(params, key);
        // (Another time that goes along with an answer.)
        let proposed = |key: &str| params.get("propose").and_then(|v| of(v, key));
        let reminder = crate::cmd::tasks::reminder(s, params).ok().flatten();
        Clocks { calendar: s.zone(), computer: s.system_zone(), times: [given("start"), given("end"), reminder, proposed("start"), proposed("end")] }
    }

    /// Whether a time in the question is still the moment it was.
    pub(super) fn hold(&self, s: &Session, params: &Value) -> bool {
        *self == Self::now(s, params)
    }
}
