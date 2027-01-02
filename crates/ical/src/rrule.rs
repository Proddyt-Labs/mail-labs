// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Recurrence rules (RFC 5545 §3.3.10), as far as the model holds them.

use mailcraft_model::zoned::instant_at;
use mailcraft_model::{Freq, Recurrence};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday};

use crate::lines::prefix;
use crate::values::{When, format_date, valid_time};

/// Longest rule read, in bytes, and most parts (and most `BYDAY` days) of one rule.
const MAX_RULE: usize = 4096;
const MAX_PARTS: usize = 64;
/// Most days, weeks, months or years between two occurrences that the model counts.
const MAX_INTERVAL: u32 = 1000;
/// Most occurrences counted, and most months or years looked through, for the last day of a rule
/// that is kept in part.
const MAX_COUNTED: u32 = 500;

/// `FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE` as a [`Recurrence`]; `None` for a rule whose days the model
/// can't hold (`HOURLY`, the last working day of a month, the 1st and the 15th, junk): another rule
/// near it would put the event on days that aren't its own.
///
/// `UNTIL` gives its date, whether it is written as a date or a date-time. `BYDAY=2TU`, `BYDAY=-1FR`
/// and `BYDAY=TU;BYSETPOS=2` give `nth`. Without the start, parts that can restate it (`BYMONTH`,
/// a day in `BYMONTHDAY`) are taken to do so.
pub fn parse_rrule(rule: &str) -> Option<Recurrence> {
    parse_with(rule, None, None)
}

/// [`parse_rrule`] for the rule of an event whose first start is `start` by the series' own clock
/// (and whether it is a whole day): what the rule leaves to the start, or says otherwise than it,
/// counts. With `offset_at`, a UTC `UNTIL` is a time by that clock. Of the 1st and the 15th, the one
/// that the series starts on is kept, and marked as a part ([`Recurrence::partly`]).
pub(crate) fn parse_with(rule: &str, start: Option<(DateTime, bool)>, offset_at: Option<&dyn Fn(Timestamp) -> i32>) -> Option<Recurrence> {
    let rule = prefix(rule.trim(), MAX_RULE);
    let rule = match rule.get(..6) {
        Some(name) if name.eq_ignore_ascii_case("RRULE:") => rule.get(6..).unwrap_or(""),
        _ => rule,
    };
    let mut out = Recurrence::default();
    let mut freq = None;
    let mut until = None;
    let mut picks = Picks::default();
    for part in rule.split(';').take(MAX_PARTS) {
        let Some((key, value)) = part.split_once('=') else { continue };
        let value = value.trim();
        let clock = |own: fn(DateTime) -> u8| {
            let said = numbers(value);
            match start {
                // (A whole day has no time.)
                Some((_, true)) => true,
                Some((at, _)) => said.iter().all(|said| *said == i32::from(own(at))),
                None => said.len() <= 1,
            }
        };
        match key.trim().to_ascii_uppercase().as_str() {
            "FREQ" => freq = Some(Freq::parse(value)?),
            "INTERVAL" => out.interval = value.parse().unwrap_or(1),
            "COUNT" => out.count = value.parse::<u32>().ok(),
            "UNTIL" => until = When::parse(value),
            "BYDAY" => picks.days = value.split(',').take(MAX_PARTS).filter_map(by_day).collect(),
            "BYSETPOS" => picks.positions = numbers(value),
            "BYMONTHDAY" => picks.month_days = numbers(value),
            // (Every month is no choice of months.)
            "BYMONTH" => picks.months = Some(numbers(value)).filter(|said| !(1..=12).all(|month| said.contains(&month))).unwrap_or_default(),
            "BYYEARDAY" | "BYWEEKNO" if !numbers(value).is_empty() => return None,
            // (Several times a day, or another time than the start's.)
            "BYHOUR" if !clock(|at| at.hour) => return None,
            "BYMINUTE" if !clock(|at| at.minute) => return None,
            "BYSECOND" if !clock(|at| at.second) => return None,
            "WKST" => out.week_start = Weekday::from_ical(value).unwrap_or_default(),
            _ => {}
        }
    }
    out.freq = freq?;
    out.interval = out.interval.max(1);
    let first = start.map(|(at, _)| at.date);
    if first.is_some() && out.interval > MAX_INTERVAL {
        return None;
    }
    out.until = until.map(|until| last_day(until, start, offset_at));
    let mut whole = out.clone();
    let last_days = match picks.put_in(&mut whole, first) {
        Some(last_days) => {
            out = whole;
            last_days
        }
        None => picks.put_part_in(&mut out, first?)?,
    };
    // (The first day of the week only where it decides which weeks are left out.)
    if out.freq != Freq::Weekly || out.same_weeks(first, Weekday::Mon) {
        out.week_start = Weekday::Mon;
    }
    if let Some(first) = first {
        out.skip_short_months = !last_days && out.meets_short_months(first);
        // (A series that ends before it starts has no days at all.)
        out.start_counts = out.count != Some(0) && out.until.is_none_or(|until| until >= first) && !out.names(first);
    }
    Some(out)
}

/// Whether `rule` says how often: a value without a `FREQ` is no rule.
pub(crate) fn is_rule(rule: &str) -> bool {
    rule.split(';').any(|part| part.split_once('=').is_some_and(|(key, _)| key.trim().eq_ignore_ascii_case("FREQ")))
}

/// The day a series ends on: that of its `UNTIL`, or the day before when the occurrence of that day
/// comes after the time `UNTIL` gives. An `UNTIL` that is only a day includes it whole.
fn last_day(until: When, start: Option<(DateTime, bool)>, offset_at: Option<&dyn Fn(Timestamp) -> i32>) -> Date {
    let offset_at = offset_at.unwrap_or(&|_| 0);
    let last = until.local(offset_at).date;
    let Some((first, all_day)) = start else { return last };
    let begins = DateTime { date: last, ..first };
    let late = match until {
        // (Whole days that end at a midnight in UTC end that day, wherever the calendar is shown.)
        When::Utc(at) if all_day => return if at.seconds_of_day() == 0 { at.date } else { last },
        When::Date(_) => false,
        When::Local(at) => begins > at,
        // (Of a time the clocks show twice that day, the first counts. One they skip may be meant by
        // the clock of before or of after: later than both is too late.)
        When::Utc(at) => {
            let instant = instant_at(begins, offset_at);
            let shown = When::Utc(DateTime::from_timestamp(instant, 0)).local(offset_at);
            let skipped = shown.to_timestamp(0).saturating_sub(begins.to_timestamp(0)).max(0);
            instant.saturating_sub(skipped) > at.to_timestamp(0)
        }
    };
    // (The start is an occurrence all the same.)
    if late && !all_day && last > first.date { last.add_days(-1) } else { last }
}

/// Whole numbers separated by commas, in order, each once; what is none is passed over.
fn numbers(value: &str) -> Vec<i32> {
    let mut out: Vec<i32> = value.split(',').take(MAX_PARTS).filter_map(|n| n.trim().parse().ok()).collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The parts of a rule that pick days.
#[derive(Clone, Default)]
struct Picks {
    days: Vec<(Option<i32>, Weekday)>,
    months: Vec<i32>,
    month_days: Vec<i32>,
    positions: Vec<i32>,
}

impl Picks {
    /// Puts the days picked into `rule`, for a series that starts on `first`; `None` when the model
    /// can't hold them. The answer says whether a month that lacks the day has the series on its
    /// last day.
    fn put_in(&self, rule: &mut Recurrence, first: Option<Date>) -> Option<bool> {
        for (_, day) in &self.days {
            if !rule.by_day.contains(day) {
                rule.by_day.push(*day);
            }
        }
        // The first, or the last, of one day is that day.
        let of_one = |many: bool| self.positions.is_empty() || (!many && matches!(self.positions[..], [1 | -1]));
        if matches!(rule.freq, Freq::Daily | Freq::Weekly) {
            // (No ordinal has a meaning here: `2TU` is a Tuesday.)
            let held = self.months.is_empty() && self.month_days.is_empty() && of_one(rule.freq == Freq::Weekly && rule.by_day.len() > 1);
            return held.then_some(false);
        }
        let yearly = rule.freq == Freq::Yearly;
        // The start's month is the only one a yearly rule can be in, and a monthly rule is in all.
        if !self.months.is_empty() && (!yearly || first.is_some_and(|first| self.months != [i32::from(first.month)]) || self.months.len() > 1) {
            return None;
        }
        if self.days.is_empty() {
            return self.by_month_day(rule, first);
        }
        if !self.month_days.is_empty() {
            return None;
        }
        // `1MO,1FR` is one position, `1MO,3MO` and `1MO,FR` aren't.
        let ordinal = self.days.first().and_then(|(ordinal, _)| *ordinal);
        if self.days.iter().any(|(other, _)| *other != ordinal) {
            return None;
        }
        let many = rule.by_day.len() > 1;
        let nth = match (ordinal, &self.positions[..]) {
            (Some(nth), _) if of_one(many) => nth,
            // A position in a set of several weekdays ("the last working day") isn't a weekday's.
            (None, [nth]) if !many => *nth,
            (None, []) if rule.interval == 1 && self.months.is_empty() => {
                // Every Monday of every month is every Monday.
                rule.freq = Freq::Weekly;
                return Some(false);
            }
            _ => return None,
        };
        // Without a month, a year's first Monday is January's, and its last is December's.
        let of_year = yearly && self.months.is_empty() && first.is_some_and(|first| !matches!((first.month, nth), (1, 1..=4) | (12, -1)));
        rule.nth = position(nth).filter(|_| !of_year);
        rule.nth.map(|_| false)
    }

    /// Puts a part of the days picked into `rule`, one that the model can hold and that the start
    /// `first` is in, where the days are a list of days of the month, of positions of a weekday, or
    /// of months; `None` when they are none. A `COUNT` is of all the days: the day of the last of
    /// them takes its place, or there is no part when it is too far to look for. Answers as
    /// [`put_in`](Self::put_in).
    fn put_part_in(&self, rule: &mut Recurrence, first: Date) -> Option<bool> {
        let monthly = rule.freq == Freq::Monthly;
        if !(monthly || rule.freq == Freq::Yearly) || (!self.days.is_empty() && !self.month_days.is_empty()) {
            return None;
        }
        let mut all = self.clone();
        // (The days of the month of a yearly rule without a month are those of every month. A
        // position in the days of several months counts through the year.)
        let every_month = !monthly && self.months.is_empty() && !self.month_days.is_empty();
        if every_month {
            all.months = (1..=12).collect();
        }
        if (monthly && !all.months.is_empty()) || (all.months.len() > 1 && !all.positions.is_empty()) {
            return None;
        }
        // `MO;BYSETPOS=1,3` is `1MO,3MO`.
        if let ([(None, day)], false) = (&self.days[..], self.positions.is_empty()) {
            all.days = self.positions.iter().map(|nth| (Some(*nth), *day)).collect();
            all.positions.clear();
        }
        if !all.positions.is_empty() || all.days.iter().any(|(nth, _)| nth.is_none()) {
            return None;
        }
        // (What no month has costs nothing to look for.)
        all.months.retain(|month| (1..=12).contains(month));
        all.month_days.retain(|day| matches!(day, -31..=-1 | 1..=31));
        all.days.retain(|(nth, _)| matches!(nth, Some(-5..=-1 | 1..=5)));
        let mut one = all.clone();
        one.months.retain(|month| *month == i32::from(first.month));
        if one.months.is_empty() != all.months.is_empty() {
            return None;
        }
        let from_end = i32::from(first.day) - i32::from(first.end_of_month().day) - 1;
        let month_days =
            [-1, i32::from(first.day), from_end].into_iter().filter(|day| all.month_days.contains(day)).map(|day| (vec![day], Vec::new()));
        let positions = all.days.iter().map(|(nth, _)| (Vec::new(), all.days.iter().filter(|(other, _)| other == nth).copied().collect()));
        let any_day = (self.month_days.is_empty() && self.days.is_empty()).then_some((Vec::new(), Vec::new()));
        let (mut part, last_days) = month_days.chain(positions).chain(any_day).find_map(|(month_days, days)| {
            (one.month_days, one.days) = (month_days, days);
            let mut part = rule.clone();
            let last_days = one.put_in(&mut part, Some(first))?;
            part.names(first).then_some((part, last_days))
        })?;
        if let Some(count) = part.count.take() {
            let last = all.last_of(rule, first, count)?;
            part.until = Some(part.until.map_or(last, |until| until.min(last)));
        }
        part.partly = true;
        *rule = part;
        Some(last_days)
    }

    /// The day of the last of `count` occurrences of a monthly or yearly `rule` from `first`, on the
    /// days of the month or the positions picked here; `None` when it is far.
    fn last_of(&self, rule: &Recurrence, first: Date, count: u32) -> Option<Date> {
        // (Positions in a year without a month count through the year.)
        if count == 0 || count > MAX_COUNTED || (rule.freq == Freq::Yearly && self.months.is_empty()) {
            return None;
        }
        let own_day = [i32::from(first.day)];
        let month_days = if self.month_days.is_empty() && self.days.is_empty() { &own_day[..] } else { &self.month_days[..] };
        let own_month = [i32::from(first.month)];
        let (months, step) = if rule.freq == Freq::Yearly { (&self.months[..], 12) } else { (&own_month[..], 1) };
        let mut left = count;
        for period in 0..i64::from(MAX_COUNTED) {
            let mut days: Vec<Date> = Vec::new();
            for month in months {
                let month = i64::from(first.year) * 12 + i64::from(*month) - 1 + period * i64::from(rule.interval) * step;
                let start = Date::new(i32::try_from(month.div_euclid(12)).ok()?, u8::try_from(month.rem_euclid(12)).ok()? + 1, 1)?;
                let length = i32::from(start.end_of_month().day);
                let on = |day: i32| u8::try_from(day).ok().and_then(|day| Date::new(start.year, start.month, day));
                days.extend(month_days.iter().filter_map(|day| on(if *day < 0 { length.saturating_add(*day).saturating_add(1) } else { *day })));
                days.extend(self.days.iter().filter_map(|(nth, weekday)| {
                    let nth = i64::from((*nth)?);
                    let ahead = i64::from(weekday.index()) - i64::from(start.weekday().index());
                    let on_first = 1 + ahead.rem_euclid(7);
                    // (The last one is the first of those that no other of the month follows.)
                    let on_last = on_first + (i64::from(length) - on_first).div_euclid(7) * 7;
                    let day = if nth > 0 { on_first + (nth - 1) * 7 } else { on_last + (nth + 1) * 7 };
                    if nth == 0 { None } else { on(i32::try_from(day).ok()?) }
                }));
            }
            days.sort_unstable();
            days.dedup();
            for day in days.into_iter().filter(|day| *day >= first) {
                left -= 1;
                if left == 0 {
                    return Some(day);
                }
            }
        }
        None
    }

    /// [`put_in`](Self::put_in) for a monthly or yearly rule without weekdays.
    fn by_month_day(&self, rule: &mut Recurrence, first: Option<Date>) -> Option<bool> {
        let yearly = rule.freq == Freq::Yearly;
        if self.month_days.is_empty() {
            // (A position alone is how [`format_rrule`], which knows no start, says "the start's
            // weekday". In a rule with one, it is the first, or the last, of the start's one day.)
            if let ([nth], None) = (&self.positions[..], first) {
                rule.nth = position(*nth);
            }
            return (rule.nth.is_some() || matches!(self.positions[..], [] | [1 | -1])).then_some(false);
        }
        let Some(first) = first else { return matches!(self.month_days[..], [1..=31]).then_some(false) };
        // (Of a yearly rule without a month, the day is one of every month.)
        if yearly && self.months.is_empty() {
            return None;
        }
        let (day, length) = (i32::from(first.day), i32::from(first.end_of_month().day));
        let short = rule.meets_short_months(first);
        // What [`format`] writes for a series that a short month has on its last day.
        let longest = if yearly { 29 } else { 31 };
        // (The first, or the last, of one day is that day; a second there isn't.)
        let of_one = matches!(self.positions[..], [] | [1 | -1]);
        if short
            && ((self.month_days == [-1] && of_one && day == longest)
                || (self.month_days == (28..=day).collect::<Vec<_>>() && self.positions == [-1]))
        {
            return Some(true);
        }
        let [said] = self.month_days[..] else { return None };
        // A day counted from the end of the month is the same day only in a month of one length.
        let same = said == day || (yearly && first.month != 2 && said == day - length - 1);
        (same && of_one).then_some(false)
    }
}

/// `MO`, `2TU`, `-1FR`: the position, when there is one, and the day.
fn by_day(item: &str) -> Option<(Option<i32>, Weekday)> {
    let item = item.trim();
    let split = item.len().checked_sub(2)?;
    let day = Weekday::from_ical(item.get(split..)?)?;
    let ordinal = item.get(..split)?;
    Some((if ordinal.is_empty() { None } else { Some(ordinal.parse::<i32>().ok()?) }, day))
}

/// A position the model holds: the first to the fifth, or the last.
fn position(n: i32) -> Option<i8> {
    if (1..=5).contains(&n) || n == -1 { i8::try_from(n).ok() } else { None }
}

/// A [`Recurrence`] as an RRULE value: `FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE`.
///
/// An `nth` without a `by_day` means "the start's weekday", which a rule alone can't say: it is
/// written as a bare `BYSETPOS`, which [`parse_rrule`] reads back but other programs may not.
/// [`write`](crate::write()) knows the start and writes the weekday (and the month of a yearly rule)
/// out, and how a month that lacks the start's day has the series. For monthly and yearly rules
/// without an `nth` the model ignores `by_day`, so it isn't written.
pub fn format_rrule(r: &Recurrence) -> String {
    format(r, None, None)
}

/// The rule of an event that starts at `start`: the start's weekday and month are spelled out
/// where the rule leans on them, and `UNTIL` has the start's value type.
pub(crate) fn format_for(r: &Recurrence, start: DateTime, all_day: bool) -> String {
    format(r, Some((valid_time(start), all_day)), None)
}

/// The rule of a timed event whose start is written in a zone: as [`format_for`], with `UNTIL`
/// as the instant `until` in UTC, which is how RFC 5545 has it beside such a start.
pub(crate) fn format_zoned(r: &Recurrence, start: DateTime, until: Option<Timestamp>) -> String {
    format(r, Some((valid_time(start), false)), until)
}

fn format(r: &Recurrence, start: Option<(DateTime, bool)>, until_at: Option<Timestamp>) -> String {
    let mut out = format!("FREQ={}", r.freq.code().to_ascii_uppercase());
    if r.interval > 1 {
        out.push_str(&format!(";INTERVAL={}", r.interval));
    }
    let mut days: Vec<Weekday> = Vec::new();
    for day in &r.by_day {
        if !days.contains(day) {
            days.push(*day);
        }
    }
    let list = |days: &[Weekday], position: &str| days.iter().map(|d| format!("{position}{}", d.ical())).collect::<Vec<_>>().join(",");
    match (r.freq, r.nth.filter(|n| *n != 0)) {
        (Freq::Daily | Freq::Weekly, _) => {
            if !days.is_empty() {
                out.push_str(&format!(";BYDAY={}", list(&days, "")));
            }
            if r.freq == Freq::Weekly && !r.same_weeks(start.map(|(start, _)| start.date), Weekday::Mon) {
                out.push_str(&format!(";WKST={}", r.week_start.ical()));
            }
        }
        // A rule passes over a month that lacks the day: the last day has to be asked for.
        (freq, None) => match start.map(|(start, _)| start.date).filter(|start| !r.skip_short_months && r.meets_short_months(*start)) {
            Some(_) if freq == Freq::Yearly => out.push_str(";BYMONTH=2;BYMONTHDAY=-1"),
            Some(start) if start.day == 31 => out.push_str(";BYMONTHDAY=-1"),
            Some(start) => {
                let days: Vec<String> = (28..=start.day).map(|day| day.to_string()).collect();
                out.push_str(&format!(";BYMONTHDAY={};BYSETPOS=-1", days.join(",")));
            }
            None => {}
        },
        (freq, Some(nth)) => {
            // Any negative position is "the last" to the model.
            let nth = nth.max(-1);
            if let Some((start, _)) = start {
                if days.is_empty() {
                    days.push(start.date.weekday());
                }
                if freq == Freq::Yearly {
                    out.push_str(&format!(";BYMONTH={}", start.date.month));
                }
            }
            if days.is_empty() {
                out.push_str(&format!(";BYSETPOS={nth}"));
            } else {
                out.push_str(&format!(";BYDAY={}", list(&days, &nth.to_string())));
            }
        }
    }
    if let Some(count) = r.count {
        out.push_str(&format!(";COUNT={count}"));
    }
    if let (Some(_), Some(at)) = (r.until, until_at) {
        out.push_str(&format!(";UNTIL={}", crate::values::format_utc(at)));
    } else if let Some(until) = r.until {
        out.push_str(&format!(";UNTIL={}", format_date(until)));
        // The whole last day of a timed series.
        if matches!(start, Some((_, false))) {
            out.push_str("T235959");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use mailcraft_time::Date;
    use proptest::prelude::*;

    use super::*;

    fn d(y: i32, m: u8, day: u8) -> Date {
        Date::new(y, m, day).unwrap()
    }

    fn rule(freq: Freq) -> Recurrence {
        Recurrence::every(freq)
    }

    #[test]
    fn parses_the_common_rules() {
        assert_eq!(parse_rrule("FREQ=DAILY"), Some(rule(Freq::Daily)));
        assert_eq!(
            parse_rrule("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE"),
            Some(Recurrence { interval: 2, by_day: vec![Weekday::Mon, Weekday::Wed], ..rule(Freq::Weekly) })
        );
        assert_eq!(
            parse_rrule("freq=weekly;byday=fr,mo;count=10;wkst=su"),
            Some(Recurrence { by_day: vec![Weekday::Fri, Weekday::Mon], count: Some(10), ..rule(Freq::Weekly) })
        );
        assert_eq!(
            parse_rrule("FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR"),
            Some(Recurrence { by_day: vec![Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri], ..rule(Freq::Daily) })
        );
        assert_eq!(parse_rrule("FREQ=MONTHLY;INTERVAL=3"), Some(Recurrence { interval: 3, ..rule(Freq::Monthly) }));
        assert_eq!(parse_rrule("FREQ=YEARLY"), Some(rule(Freq::Yearly)));
        // The property name and stray spaces are let through.
        assert_eq!(parse_rrule(" RRULE:FREQ=DAILY; INTERVAL = 4 ;"), Some(Recurrence { interval: 4, ..rule(Freq::Daily) }));
    }

    #[test]
    fn positions_come_from_ordinals_or_bysetpos() {
        let second_tue = Recurrence { by_day: vec![Weekday::Tue], nth: Some(2), ..rule(Freq::Monthly) };
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYDAY=2TU"), Some(second_tue.clone()));
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYDAY=+2TU"), Some(second_tue.clone()));
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYDAY=TU;BYSETPOS=2"), Some(second_tue));
        let last_fri = Recurrence { by_day: vec![Weekday::Fri], nth: Some(-1), ..rule(Freq::Monthly) };
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYDAY=-1FR"), Some(last_fri.clone()));
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYSETPOS=-1;BYDAY=FR"), Some(last_fri));
        // The fourth Thursday of November: the month restates the start.
        assert_eq!(
            parse_rrule("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH"),
            Some(Recurrence { by_day: vec![Weekday::Thu], nth: Some(4), ..rule(Freq::Yearly) })
        );
        assert_eq!(
            parse_rrule("FREQ=MONTHLY;BYDAY=1MO,1FR"),
            Some(Recurrence { by_day: vec![Weekday::Mon, Weekday::Fri], nth: Some(1), ..rule(Freq::Monthly) })
        );
        // Positions mean nothing in a weekly rule.
        assert_eq!(parse_rrule("FREQ=WEEKLY;BYDAY=2TU"), Some(Recurrence { by_day: vec![Weekday::Tue], ..rule(Freq::Weekly) }));
    }

    #[test]
    fn rules_the_model_cannot_hold_are_none() {
        // Two positions, the last working day, the second-to-last Friday, Friday the 13th, the first
        // of the first three days, the 20th Monday of the year, every Monday of every other month,
        // three months of the year.
        for r in [
            "FREQ=MONTHLY;BYDAY=1MO,3MO,1WE",
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            "FREQ=MONTHLY;BYDAY=-2FR",
            "FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13",
            "FREQ=MONTHLY;BYMONTHDAY=1,2,3;BYSETPOS=1",
            "FREQ=YEARLY;BYDAY=20MO",
            "FREQ=MONTHLY;INTERVAL=2;BYDAY=MO",
            "FREQ=YEARLY;BYMONTH=3,6,9",
        ] {
            assert_eq!(parse_rrule(r), None, "{r}");
        }
        // A day of the month is the start's, as far as the rule alone says.
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYMONTHDAY=15"), Some(rule(Freq::Monthly)));
        // Every Monday and Thursday of every month is weekly.
        assert_eq!(parse_rrule("FREQ=MONTHLY;BYDAY=MO,TH"), Some(Recurrence { by_day: vec![Weekday::Mon, Weekday::Thu], ..rule(Freq::Weekly) }));
    }

    #[test]
    fn until_is_a_date_whatever_its_form() {
        let until = |r: &str| parse_rrule(r).and_then(|r| r.until);
        assert_eq!(until("FREQ=DAILY;UNTIL=20261231"), Some(d(2026, 12, 31)));
        assert_eq!(until("FREQ=DAILY;UNTIL=20261231T235959"), Some(d(2026, 12, 31)));
        assert_eq!(until("FREQ=DAILY;UNTIL=20261231T030000Z"), Some(d(2026, 12, 31)));
        assert_eq!(until("FREQ=DAILY;UNTIL=someday"), None);
        // Read from a file, a UTC time is a local day.
        let west = parse_with("FREQ=DAILY;UNTIL=20261231T030000Z", None, Some(&|_| -300)).unwrap();
        assert_eq!(west.until, Some(d(2026, 12, 30)));
        let east = parse_with("FREQ=DAILY;UNTIL=20261230T220000Z", None, Some(&|_| 600)).unwrap();
        assert_eq!(east.until, Some(d(2026, 12, 31)));
        assert_eq!(parse_with("FREQ=DAILY;UNTIL=20261231", None, Some(&|_| -300)).unwrap().until, Some(d(2026, 12, 31)));
    }

    #[test]
    fn junk_and_fast_rules_are_none() {
        for bad in [
            "",
            "FREQ=",
            "FREQ=HOURLY",
            "FREQ=MINUTELY;INTERVAL=5",
            "FREQ=SECONDLY",
            "FREQ=SOMETIMES",
            "INTERVAL=2;BYDAY=MO",
            "weekly",
            ";;;===",
            "RRULE:",
        ] {
            assert_eq!(parse_rrule(bad), None, "{bad}");
        }
    }

    #[test]
    fn junk_parts_are_ignored() {
        let got = parse_rrule("FREQ=WEEKLY;INTERVAL=0;COUNT=many;BYDAY=MO,XX,,7,MO,é;BYSETPOS=x;X-THING=1;novalue").unwrap();
        assert_eq!(got, Recurrence { by_day: vec![Weekday::Mon], ..rule(Freq::Weekly) });
        assert_eq!(parse_rrule("FREQ=DAILY;INTERVAL=99999999999;COUNT=99999999999").unwrap(), rule(Freq::Daily));
        assert_eq!(parse_rrule("FREQ=DAILY;COUNT=0").unwrap().count, Some(0));
        let long = format!("FREQ=WEEKLY;BYDAY={}", "MO,".repeat(100_000));
        assert_eq!(parse_rrule(&long).unwrap().by_day, [Weekday::Mon]);
    }

    #[test]
    fn formats_rules() {
        assert_eq!(format_rrule(&rule(Freq::Daily)), "FREQ=DAILY");
        assert_eq!(
            format_rrule(&Recurrence { interval: 2, by_day: vec![Weekday::Mon, Weekday::Wed, Weekday::Mon], ..rule(Freq::Weekly) }),
            "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE"
        );
        assert_eq!(format_rrule(&Recurrence { count: Some(10), ..rule(Freq::Yearly) }), "FREQ=YEARLY;COUNT=10");
        assert_eq!(format_rrule(&Recurrence { until: Some(d(2026, 12, 31)), ..rule(Freq::Monthly) }), "FREQ=MONTHLY;UNTIL=20261231");
        assert_eq!(format_rrule(&Recurrence { by_day: vec![Weekday::Tue], nth: Some(2), ..rule(Freq::Monthly) }), "FREQ=MONTHLY;BYDAY=2TU");
        assert_eq!(
            format_rrule(&Recurrence { by_day: vec![Weekday::Mon, Weekday::Fri], nth: Some(-1), ..rule(Freq::Monthly) }),
            "FREQ=MONTHLY;BYDAY=-1MO,-1FR"
        );
        assert_eq!(format_rrule(&Recurrence { nth: Some(3), ..rule(Freq::Monthly) }), "FREQ=MONTHLY;BYSETPOS=3");
        // Interval 0 reads as 1, and the model ignores the days of a monthly rule without a position.
        assert_eq!(format_rrule(&Recurrence { interval: 0, by_day: vec![Weekday::Mon], nth: Some(0), ..rule(Freq::Monthly) }), "FREQ=MONTHLY");
    }

    #[test]
    fn an_event_s_rule_spells_out_what_the_start_implies() {
        let tuesday = DateTime::new(d(2026, 10, 13), 9, 0, 0).unwrap();
        let r = Recurrence { nth: Some(2), until: Some(d(2027, 6, 30)), ..rule(Freq::Monthly) };
        assert_eq!(format_for(&r, tuesday, false), "FREQ=MONTHLY;BYDAY=2TU;UNTIL=20270630T235959");
        assert_eq!(format_for(&r, tuesday, true), "FREQ=MONTHLY;BYDAY=2TU;UNTIL=20270630");
        let thanksgiving = Recurrence { by_day: vec![Weekday::Thu], nth: Some(4), ..rule(Freq::Yearly) };
        assert_eq!(format_for(&thanksgiving, DateTime::at_midnight(d(2026, 11, 26)), true), "FREQ=YEARLY;BYMONTH=11;BYDAY=4TH");
        assert_eq!(format_for(&Recurrence { nth: Some(i8::MIN), ..rule(Freq::Yearly) }, tuesday, false), "FREQ=YEARLY;BYMONTH=10;BYDAY=-1TU");
        // What it writes reads back as the same series.
        assert_eq!(parse_rrule("FREQ=YEARLY;BYMONTH=11;BYDAY=4TH"), Some(thanksgiving));
        // A hostile start is repaired rather than written out.
        let hostile = DateTime { date: Date { year: 2026, month: 77, day: 1 }, hour: 0, minute: 0, second: 0 };
        let written = format_for(&Recurrence { nth: Some(1), ..rule(Freq::Yearly) }, hostile, true);
        assert!(written.starts_with("FREQ=YEARLY;BYMONTH=") && !written.contains("77"), "{written}");
    }

    /// Every shape the model gives a meaning: weekly and daily rules with any days, monthly and
    /// yearly rules with a position (and then any days) or without.
    fn shapes() -> Vec<Recurrence> {
        let day_sets: [&[Weekday]; 5] =
            [&[], &[Weekday::Tue], &[Weekday::Sun, Weekday::Mon], &[Weekday::Fri, Weekday::Mon, Weekday::Wed], &Weekday::ALL];
        let mut out = Vec::new();
        for freq in [Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly] {
            for interval in [1, 2, 13, u32::MAX] {
                for count in [None, Some(0), Some(1), Some(u32::MAX)] {
                    for until in [None, Some(d(2030, 1, 31)), Some(d(1, 1, 1)), Some(d(9999, 12, 31))] {
                        for days in day_sets {
                            let positions: &[Option<i8>] = if matches!(freq, Freq::Monthly | Freq::Yearly) {
                                &[None, Some(1), Some(2), Some(3), Some(4), Some(5), Some(-1)]
                            } else {
                                &[None]
                            };
                            for nth in positions {
                                if nth.is_none() && !days.is_empty() && matches!(freq, Freq::Monthly | Freq::Yearly) {
                                    continue;
                                }
                                out.push(Recurrence { freq, interval, by_day: days.to_vec(), nth: *nth, count, until, ..rule(freq) });
                            }
                        }
                    }
                }
            }
        }
        out
    }

    #[test]
    fn every_shape_the_model_supports_round_trips() {
        let shapes = shapes();
        assert!(shapes.len() > 1000);
        for r in shapes {
            let text = format_rrule(&r);
            assert_eq!(parse_rrule(&text), Some(r.clone()), "{text}");
            // And as an event writes it: the start is a Tuesday, so a missing day reads back as Tuesday.
            for all_day in [false, true] {
                let text = format_for(&r, DateTime::new(d(2026, 10, 13), 9, 30, 0).unwrap(), all_day);
                let mut want = r.clone();
                if want.nth.is_some() && want.by_day.is_empty() {
                    want.by_day = vec![Weekday::Tue];
                }
                assert_eq!(parse_rrule(&text), Some(want), "{text}");
            }
        }
    }

    #[test]
    fn shapes_without_a_meaning_are_normalised() {
        let normal = |r: &Recurrence| parse_rrule(&format_rrule(r)).unwrap();
        // Interval 0 is 1, duplicate days are one, position 0 is none, any negative position is the last.
        assert_eq!(normal(&Recurrence { interval: 0, ..rule(Freq::Weekly) }).interval, 1);
        assert_eq!(normal(&Recurrence { by_day: vec![Weekday::Mon; 100], ..rule(Freq::Weekly) }).by_day, [Weekday::Mon]);
        assert_eq!(normal(&Recurrence { nth: Some(0), by_day: vec![Weekday::Mon], ..rule(Freq::Monthly) }), rule(Freq::Monthly));
        assert_eq!(normal(&Recurrence { nth: Some(-7), by_day: vec![Weekday::Mon], ..rule(Freq::Monthly) }).nth, Some(-1));
        // A position no month has isn't read back, nor another in its place.
        assert_eq!(parse_rrule(&format_rrule(&Recurrence { nth: Some(9), by_day: vec![Weekday::Mon], ..rule(Freq::Monthly) })), None);
        // A position means nothing in a weekly rule.
        assert_eq!(normal(&Recurrence { nth: Some(2), ..rule(Freq::Weekly) }), rule(Freq::Weekly));
    }

    fn recurrence() -> impl Strategy<Value = Recurrence> {
        let freq = prop_oneof![Just(Freq::Daily), Just(Freq::Weekly), Just(Freq::Monthly), Just(Freq::Yearly)];
        let days = proptest::sample::subsequence(Weekday::ALL.to_vec(), 0..=7).prop_shuffle();
        let nth = proptest::option::of(prop_oneof![1i8..=5, Just(-1i8)]);
        let until = proptest::option::of((1i32..=9999, 1u8..=12, 1u8..=28).prop_map(|(y, m, day)| d(y, m, day)));
        (freq, 1u32.., days, nth, proptest::option::of(any::<u32>()), until).prop_map(|(freq, interval, by_day, nth, count, until)| {
            let monthly = matches!(freq, Freq::Monthly | Freq::Yearly);
            let nth = if monthly { nth } else { None };
            let by_day = if monthly && nth.is_none() { Vec::new() } else { by_day };
            Recurrence { freq, interval, by_day, nth, count, until, ..rule(freq) }
        })
    }

    proptest! {
        #[test]
        fn any_supported_rule_round_trips(r in recurrence()) {
            prop_assert_eq!(parse_rrule(&format_rrule(&r)), Some(r));
        }

        #[test]
        fn any_rule_at_all_formats_and_reads_back_stably(freq in 0u8..4, interval in any::<u32>(), days in proptest::collection::vec(0i64..7, 0..12), nth in proptest::option::of(any::<i8>()), count in proptest::option::of(any::<u32>())) {
            let freq = [Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly][usize::from(freq)];
            let r = Recurrence { freq, interval, by_day: days.into_iter().map(Weekday::from_index).collect(), nth, count, ..rule(freq) };
            let text = format_rrule(&r);
            let back = parse_rrule(&text);
            prop_assert_eq!(back.is_none(), matches!(freq, Freq::Monthly | Freq::Yearly) && nth.is_some_and(|nth| nth > 5));
            // Reading normalises; a normal rule then round-trips.
            if let Some(back) = back {
                prop_assert_eq!(parse_rrule(&format_rrule(&back)), Some(back));
            }
        }

        #[test]
        fn rule_text_never_panics(s in any::<String>(), parts in proptest::collection::vec("(FREQ|INTERVAL|COUNT|UNTIL|BYDAY|BYSETPOS|BYMONTH|X)=[-+A-Z0-9,]{0,12}", 0..8)) {
            let _ = parse_rrule(&s);
            let _ = parse_rrule(&parts.join(";"));
            let _ = parse_with(&parts.join(";"), None, Some(&|_| i32::MIN));
        }
    }
}
