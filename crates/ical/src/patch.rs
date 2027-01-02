// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An event changed here, written into the document a calendar server sent (#209 D6):
//! only the properties that changed here are replaced; every other line of the document (alarms,
//! attachments, another program's own properties, the zones it names) is kept as it came, folded
//! as it came (RFC 5545 section 3.1).

use crate::values::When;

/// The properties of the event that are always written anew: the stamps of a change.
const STAMPS: [&str; 2] = ["DTSTAMP", "LAST-MODIFIED"];

/// Most alarms looked at for the one the reminder is (as many as the reader keeps).
const MAX_ALARMS: usize = 16;

/// Most lines a document may have to be changed here (a document is at most a megabyte).
const MAX_LINES: usize = 100_000;

/// One content line with the lines folded into it, as they came, and its name in upper case.
struct Group<'a> {
    lines: Vec<&'a str>,
    name: String,
}

fn groups(doc: &str) -> Option<Vec<Group<'_>>> {
    let mut out: Vec<Group<'_>> = Vec::new();
    // (The mark some servers begin a file with is no part of its first line.)
    let doc = doc.strip_prefix('\u{feff}').unwrap_or(doc);
    for (n, line) in doc.split('\n').enumerate() {
        if n >= MAX_LINES {
            return None;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with([' ', '\t']) {
            // (A folded line goes with the one before; one with none before is no document.)
            out.last_mut()?.lines.push(line);
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let name = line.split([':', ';']).next().unwrap_or_default().trim().to_ascii_uppercase();
        out.push(Group { lines: vec![line], name });
    }
    Some(out)
}

/// The value of a group's first line after its name and parameters (`BEGIN:VEVENT` → `VEVENT`).
fn value<'a>(g: &Group<'a>) -> &'a str {
    g.lines.first().and_then(|l| l.split_once(':')).map(|(_, v)| v.trim()).unwrap_or_default()
}

/// The components a document's groups are in, for each group: the path of `BEGIN`s it is under.
fn paths(groups: &[Group<'_>]) -> Option<Vec<Vec<String>>> {
    let mut stack: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(groups.len());
    for g in groups {
        match g.name.as_str() {
            "BEGIN" => {
                out.push(stack.clone());
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(value(g).to_ascii_uppercase());
            }
            "END" => {
                let ends = value(g).to_ascii_uppercase();
                if stack.last() != Some(&ends) {
                    return None;
                }
                stack.pop();
                out.push(stack.clone());
            }
            _ => out.push(stack.clone()),
        }
    }
    stack.is_empty().then_some(out)
}

fn is_event(path: &[String]) -> bool {
    path.len() == 2 && path.first().is_some_and(|c| c == "VCALENDAR") && path.get(1).is_some_and(|c| c == "VEVENT")
}

/// Whether a group is a line of one of the event's alarms, or begins or ends one.
fn in_alarm(g: &Group<'_>, path: &[String]) -> bool {
    path.get(2).is_some_and(|c| c == "VALARM")
        || (is_event(path) && matches!(g.name.as_str(), "BEGIN" | "END") && value(g).eq_ignore_ascii_case("VALARM"))
}

fn events(groups: &[Group<'_>]) -> usize {
    groups.iter().filter(|g| g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VEVENT")).count()
}

/// A document's zones: each one's `TZID` and the groups of its block.
fn zones(groups: &[Group<'_>], paths: &[Vec<String>]) -> Vec<(String, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < groups.len() {
        let top = paths.get(at).is_some_and(|p| p.len() == 1);
        if top && groups.get(at).is_some_and(|g| g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VTIMEZONE")) {
            let start = at;
            let mut tzid = String::new();
            while at < groups.len() {
                let Some(g) = groups.get(at) else { break };
                if g.name == "TZID" && paths.get(at).is_some_and(|p| p.len() == 2) {
                    tzid = value(g).to_string();
                }
                at += 1;
                if g.name == "END" && value(g).eq_ignore_ascii_case("VTIMEZONE") && paths.get(at - 1).is_some_and(|p| p.len() == 1) {
                    break;
                }
            }
            out.push((tzid, start..at));
            continue;
        }
        at += 1;
    }
    out
}

/// The groups of each of the event's alarms, [`MAX_ALARMS`] at most.
fn alarms(groups: &[Group<'_>], paths: &[Vec<String>]) -> Vec<std::ops::Range<usize>> {
    let mut alarms: Vec<std::ops::Range<usize>> = Vec::new();
    let mut start = None;
    for (at, (g, p)) in groups.iter().zip(paths).enumerate() {
        if !is_event(p) || !in_alarm(g, p) {
            continue;
        }
        if g.name == "BEGIN" {
            start = Some(at);
        } else if let Some(from) = start.take() {
            alarms.push(from..at + 1);
            if alarms.len() >= MAX_ALARMS {
                break;
            }
        }
    }
    alarms
}

/// A group's line without its folds.
fn unfolded(g: &Group<'_>) -> String {
    g.lines.iter().enumerate().map(|(n, l)| if n == 0 { *l } else { l.get(1..).unwrap_or_default() }).collect()
}

/// Whether a `TRIGGER` goes by the event's end.
fn from_end(g: &Group<'_>) -> bool {
    unfolded(g).to_ascii_uppercase().replace('"', "").split(':').next().is_some_and(|head| head.contains("RELATED=END"))
}

/// A `TRIGGER` that names a moment, `minutes` later; `None` for one that doesn't.
fn moved_trigger(g: &Group<'_>, minutes: i64) -> Option<String> {
    let line = unfolded(g);
    let value = value_at(&line)?;
    let at = When::parse(line.get(value..)?)?;
    let utc = match at {
        When::Date(_) => return None,
        When::Local(_) => "",
        When::Utc(_) => "Z",
    };
    let (head, at) = (line.get(..value)?, at.wall().add_minutes(minutes));
    let d = at.date;
    // (A moment the form has no room for stays as it was.)
    (1..=9999).contains(&d.year).then(|| format!("{head}{:04}{:02}{:02}T{:02}{:02}{:02}{utc}", d.year, d.month, d.day, at.hour, at.minute, at.second))
}

/// Where the value of a content line begins: after the first colon outside quotes.
fn value_at(line: &str) -> Option<usize> {
    let mut quoted = false;
    line.char_indices().find_map(|(at, c)| {
        quoted ^= c == '"';
        (c == ':' && !quoted).then(|| at.saturating_add(1))
    })
}

/// The groups of the alarm of `groups` that MailCraft shows as the event's reminder: the first
/// the reader takes one from. Each is read by itself, with the event's times and the zones.
fn reminder_alarm(groups: &[Group<'_>], paths: &[Vec<String>], offset_at: &dyn Fn(i64) -> i32) -> Option<std::ops::Range<usize>> {
    let lines = |range: std::ops::Range<usize>| groups.get(range).into_iter().flatten().flat_map(|g| g.lines.iter().copied());
    let times = groups.iter().zip(paths).filter(|(g, p)| is_event(p) && TIMES.contains(&g.name.as_str())).flat_map(|(g, _)| g.lines.iter().copied());
    let mut head: Vec<&str> = vec!["BEGIN:VCALENDAR"];
    head.extend(zones(groups, paths).into_iter().flat_map(|(_, range)| lines(range)));
    head.push("BEGIN:VEVENT");
    head.extend(times);
    alarms(groups, paths).into_iter().find(|alarm| {
        let mut doc = head.clone();
        doc.extend(lines(alarm.clone()));
        doc.extend(["END:VEVENT", "END:VCALENDAR", ""]);
        crate::parse(&doc.join("\r\n"), offset_at).events.first().is_some_and(|e| e.reminder_minutes.is_some())
    })
}

/// What a calendar server's document of one event holds that decides whether the event read from
/// it shows all of it (#209 D6): a reader keeps what it knows and skips the rest, so a meeting
/// whose people it can't name, or days it doesn't read, would otherwise look like one appointment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// How many events (`VEVENT`) the document has, a day of a series changed on its own included.
    pub events: usize,
    /// Whether people are in it (`ORGANIZER`, `ATTENDEE`), however they are named.
    pub people: bool,
    /// Whether it gives days of its own: `RDATE`, `EXRULE`, `RECURRENCE-ID`.
    pub own_days: bool,
    /// How many rules (`RRULE`) it has.
    pub rules: usize,
}

/// The [`Shape`] of `raw`; `None` when it is no calendar whose components open and close in turn.
pub fn shape(raw: &str) -> Option<Shape> {
    let groups = groups(raw)?;
    let paths = paths(&groups)?;
    let mut out = Shape { events: events(&groups), ..Shape::default() };
    for (g, path) in groups.iter().zip(&paths) {
        if !is_event(path) {
            continue;
        }
        match g.name.as_str() {
            "ORGANIZER" | "ATTENDEE" => out.people = true,
            "RDATE" | "EXRULE" | "RECURRENCE-ID" => out.own_days = true,
            "RRULE" => out.rules = out.rules.saturating_add(1),
            _ => {}
        }
    }
    Some(out)
}

/// The properties that say when the event is: named together in what changed, or not at all.
pub const TIMES: [&str; 3] = ["DTSTART", "DTEND", "DURATION"];

/// `raw` (the server's document of one event) with the event's `changed` properties (`SUMMARY`,
/// [`TIMES`], `CATEGORIES`…) taken from `fresh` (a document [`crate::write_in`] made of the event
/// as it is now), its stamps new, its `SEQUENCE` one higher, and, with the times, the zones `fresh`
/// names that `raw` lacks added; everything else as it came. `VALARM` gives the alarm that is the
/// reminder the trigger of `fresh`'s (added when there is none, dropped when `fresh` has none);
/// every other alarm stays. With the times, the reminder gets that trigger too when its own names
/// a moment or goes by the event's end, or it would go off at another time than it says here; and
/// every other alarm that names a moment is put off by `later` minutes, as the event's start is
/// (but for an `ACTION:NONE`, which is no alarm). `None` when either is not a whole calendar of
/// exactly one event (a series with changed occurrences is not changed this way). `offset_at` is the
/// zone the event is shown in, as for [`crate::parse`].
pub fn patch_event(raw: &str, fresh: &str, changed: &[&str], later: i64, offset_at: &dyn Fn(i64) -> i32) -> Option<String> {
    let (old, new) = (groups(raw)?, groups(fresh)?);
    let (old_paths, new_paths) = (paths(&old)?, paths(&new)?);
    let top = |p: &Vec<String>| is_event(p);
    if events(&old) != 1 || events(&new) != 1 || !old_paths.iter().any(top) || !new_paths.iter().any(top) {
        return None;
    }
    let wanted = |g: &Group<'_>, p: &[String]| is_event(p) && (STAMPS.contains(&g.name.as_str()) || changed.contains(&g.name.as_str()));
    let timed = changed.contains(&"DTSTART");
    let shown = if timed || changed.contains(&"VALARM") { reminder_alarm(&old, &old_paths, offset_at) } else { None };
    let trigger_of = |r: &std::ops::Range<usize>| old.get(r.clone()).into_iter().flatten().find(|g| g.name == "TRIGGER");
    let stuck = timed
        && shown.as_ref().and_then(trigger_of).is_some_and(|t| from_end(t) || (later != 0 && moved_trigger(t, later).is_some()))
        && new.iter().zip(&new_paths).any(|(g, p)| in_alarm(g, p) && g.name == "TRIGGER");
    let alarms_change = changed.contains(&"VALARM") || stuck;
    let silent =
        |r: &std::ops::Range<usize>| old.get(r.clone()).into_iter().flatten().any(|g| g.name == "ACTION" && value(g).eq_ignore_ascii_case("NONE"));
    let put_off: Vec<std::ops::Range<usize>> =
        if timed && later != 0 { alarms(&old, &old_paths).into_iter().filter(|r| !silent(r)).collect() } else { Vec::new() };
    let new_alarm: Vec<&Group<'_>> = new.iter().zip(&new_paths).filter(|(g, p)| alarms_change && in_alarm(g, p)).map(|(g, _)| g).collect();
    let mut trigger = new_alarm.iter().find(|g| g.name == "TRIGGER");
    let stays = trigger.is_some();
    let reminder = shown.filter(|_| alarms_change);
    // (A new one goes before the others: the reader takes the first as the reminder.)
    let mut adding = if reminder.is_none() { new_alarm.as_slice() } else { &[] };
    let taken: Vec<&Group<'_>> = new.iter().zip(&new_paths).filter(|(g, p)| wanted(g, p)).map(|(g, _)| g).collect();
    let have: Vec<String> = zones(&old, &old_paths).into_iter().map(|(tzid, _)| tzid).collect();
    let missing: Vec<std::ops::Range<usize>> = if timed { zones(&new, &new_paths) } else { Vec::new() }
        .into_iter()
        .filter(|(tzid, _)| !tzid.is_empty() && !have.contains(tzid))
        .map(|(_, r)| r)
        .collect();
    let sequence = old
        .iter()
        .zip(&old_paths)
        .find(|(g, p)| is_event(p) && g.name == "SEQUENCE")
        .and_then(|(g, _)| value(g).parse::<u32>().ok())
        .map_or(1, |n| n.saturating_add(1));
    let mut out = String::with_capacity(raw.len().saturating_add(fresh.len()));
    let mut push = |line: &str| {
        out.push_str(line);
        out.push_str("\r\n");
    };
    for (at, (g, path)) in old.iter().zip(&old_paths).enumerate() {
        let opens_event = g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VEVENT");
        if opens_event {
            for range in &missing {
                for line in new.get(range.clone()).into_iter().flatten().flat_map(|g| g.lines.iter()) {
                    push(line);
                }
            }
        }
        // (The END of the event is the event's own line: its path is the calendar's.)
        let closes_event = g.name == "END" && value(g).eq_ignore_ascii_case("VEVENT") && path.len() == 1;
        if closes_event || (g.name == "BEGIN" && in_alarm(g, path) && is_event(path)) {
            for line in std::mem::take(&mut adding).iter().flat_map(|g| g.lines.iter()) {
                push(line);
            }
        }
        if closes_event {
            for line in taken.iter().flat_map(|g| g.lines.iter()) {
                push(line);
            }
            push(&format!("SEQUENCE:{sequence}"));
        }
        if reminder.as_ref().is_some_and(|r| r.contains(&at)) {
            // The reminder: all of it stays but when it goes off, and that it was seen.
            // (Seen already, and no other moment: it stays seen.)
            if !stays || (path.len() == 3 && g.name == "ACKNOWLEDGED" && (later != 0 || changed.contains(&"VALARM"))) {
                continue;
            }
            if path.len() == 3 && g.name == "TRIGGER" {
                for line in trigger.take().into_iter().flat_map(|t| t.lines.iter()) {
                    push(line);
                }
                continue;
            }
        }
        if path.len() == 3
            && g.name == "TRIGGER"
            && put_off.iter().any(|r| r.contains(&at))
            && let Some(line) = moved_trigger(g, later)
        {
            push(&line);
            continue;
        }
        let replaced = wanted(g, path) || (is_event(path) && g.name == "SEQUENCE");
        if !replaced {
            for line in &g.lines {
                push(line);
            }
        }
    }
    Some(out)
}

/// Whether MailCraft holds the whole rule of the series in `raw` (the server's document of one
/// event): written back, it says what it says there. Not when a part of it is ignored on reading
/// (`BYSETPOS` beside several days, several `BYMONTHDAY`, …); a part that only restates the start, or
/// the default, is nothing lost. Nor when it skips more days than are read: those beyond would be back.
pub fn rule_held(raw: &str) -> bool {
    held(raw).unwrap_or(true) && groups(raw).is_none_or(|groups| paths(&groups).is_none_or(|paths| days_held(&groups, &paths)))
}

/// Whether the reader takes in all the days a document's event skips.
fn days_held(groups: &[Group<'_>], paths: &[Vec<String>]) -> bool {
    let skips = groups.iter().zip(paths).filter(|(g, p)| is_event(p) && g.name == "EXDATE");
    skips.map(|(g, _)| unfolded(g).split(',').count()).sum::<usize>() <= crate::read::MAX_EXDATES
}

/// [`rule_held`]; `None` without a rule.
fn held(raw: &str) -> Option<bool> {
    let groups = groups(raw)?;
    let paths = paths(&groups)?;
    let line = |name: &str| groups.iter().zip(&paths).find(|(g, p)| is_event(p) && g.name == name).map(|(g, _)| unfolded(g));
    let rule = line("RRULE")?;
    let rule = rule.get(value_at(&rule)?..)?;
    let Some(first) = line("DTSTART").and_then(|l| When::parse(l.get(value_at(&l)?..)?)) else { return Some(false) };
    let start = first.wall();
    let read = crate::rrule::parse_with(rule, Some((start, matches!(first, When::Date(_)))), None);
    let Some(read) = read.filter(|read| !read.partly) else { return Some(false) };
    let parts = |rule: &str| -> Vec<(String, Vec<String>)> {
        let mut out = Vec::new();
        for part in rule.split(';').filter(|p| !p.trim().is_empty()) {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            let mut values: Vec<String> = value.split(',').map(|v| v.trim().trim_start_matches('+').to_ascii_uppercase()).collect();
            values.sort();
            values.dedup();
            out.push((key.trim().to_ascii_uppercase(), values));
        }
        out
    };
    let (there, here) = (parts(rule), parts(&crate::rrule::format_for(&read, start, false)));
    let is = |values: &[String], one: u32| matches!(values, [v] if v.parse() == Ok(one));
    let month = matches!(read.freq, mailcraft_model::Freq::Monthly | mailcraft_model::Freq::Yearly);
    let restates = |key: &str, values: &[String]| match key {
        "INTERVAL" => is(values, 1),
        // (The first day of the week is kept where the days hang on it.)
        "WKST" => read.week_start == mailcraft_time::Weekday::Mon,
        // (Without its month, a yearly rule means that day of every month.)
        "BYMONTHDAY" if read.freq == mailcraft_model::Freq::Yearly && !there.iter().any(|(k, _)| k == "BYMONTH") => false,
        "BYMONTHDAY" => month && read.nth.is_none() && is(values, start.date.day.into()),
        "BYMONTH" => read.freq == mailcraft_model::Freq::Yearly && is(values, start.date.month.into()),
        _ => false,
    };
    let kept = there.iter().all(|(key, values)| match here.iter().find(|(k, _)| k == key) {
        // (The end is the same day, however exactly it is given.)
        Some((_, ours)) => key == "UNTIL" || ours == values,
        None => restates(key, values),
    });
    Some(kept && here.iter().all(|(key, _)| there.iter().filter(|(k, _)| k == key).count() == 1))
}

/// `doc` (a calendar server's document of one series) skipping the days `now` instead of `was`, as
/// [`mailcraft_model::Event::exceptions`] names them for a series that starts on `start` here. Each
/// is named by the document's own `DTSTART`: its zone, its form and its time, or other programs
/// would not find the occurrence. What it skips already stays as it is written, unless one of
/// `was` is skipped no longer. `None` when it has no start that says how, or when they would all be
/// named anew and MailCraft doesn't hold them all.
pub fn skip_days(doc: &str, start: mailcraft_time::Date, was: &[mailcraft_time::Date], now: &[mailcraft_time::Date]) -> Option<String> {
    let groups = groups(doc)?;
    let paths = paths(&groups)?;
    let first = groups.iter().zip(&paths).find(|(g, p)| is_event(p) && g.name == "DTSTART").map(|(g, _)| unfolded(g))?;
    let value = value_at(&first)?;
    // (`;TZID=…:` as it is there.)
    let head = first.get("DTSTART".len()..value)?;
    let at = When::parse(first.get(value..)?)?;
    let named: std::collections::HashSet<_> = now.iter().collect();
    let anew = was.iter().any(|day| !named.contains(day));
    if anew && !days_held(&groups, &paths) {
        return None;
    }
    let mut seen: std::collections::HashSet<_> = if anew { Default::default() } else { was.iter().collect() };
    let mut out = String::with_capacity(doc.len().saturating_add(now.len().saturating_mul(48)));
    for (g, path) in groups.iter().zip(&paths) {
        if g.name == "END" && path.len() == 1 && self::value(g).eq_ignore_ascii_case("VEVENT") {
            for day in now.iter().filter(|day| seen.insert(day)) {
                let t = at.wall();
                let d = t.date.add_days(start.days_until(*day));
                let date = format!("{:04}{:02}{:02}", d.year, d.month, d.day);
                let time = format!("T{:02}{:02}{:02}", t.hour, t.minute, t.second);
                let text = match at {
                    When::Date(_) => date,
                    When::Local(_) => date + &time,
                    When::Utc(_) => date + &time + "Z",
                };
                crate::lines::fold(&mut out, &format!("EXDATE{head}{text}"));
            }
        }
        if anew && is_event(path) && g.name == "EXDATE" {
            continue;
        }
        for line in &g.lines {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
