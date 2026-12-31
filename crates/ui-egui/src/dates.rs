// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dates and times as the window shows them: in the interface language
//! ([`mailcraft_i18n::date`]) the way of the system's region (`i18n::dated`: English in Britain
//! writes the day first, #978), from `mailcraft_time`'s days and clocks. `mailcraft_time`'s own
//! text (`Date::long`, `list_label`…) stays English for commands, the CLI and agents; the window
//! says dates through here.
//!
//! A time the owner types into a field is the exception: a field is filled with
//! `mailcraft_time::time_short`, which `mailcraft_time::parse_time` reads back.

use mailcraft_engine::ListDates;
use mailcraft_engine::date_format::DateFormat;
use mailcraft_i18n::date::{self, Day};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday};

use crate::i18n::{Lang, current, dated};

/// The window's language, for as long as the program runs (so that a name it gives is
/// `&'static`).
fn lang() -> &'static Lang {
    match current() {
        Lang::English => &Lang::English,
        Lang::French => &Lang::French,
        Lang::German => &Lang::German,
        Lang::Spanish => &Lang::Spanish,
        Lang::Italian => &Lang::Italian,
        Lang::Dutch => &Lang::Dutch,
        Lang::Romanian => &Lang::Romanian,
        Lang::Hungarian => &Lang::Hungarian,
        Lang::Polish => &Lang::Polish,
        Lang::Slovenian => &Lang::Slovenian,
        Lang::Czech => &Lang::Czech,
        Lang::ChineseSimplified => &Lang::ChineseSimplified,
        Lang::Georgian => &Lang::Georgian,
        Lang::Japanese => &Lang::Japanese,
        Lang::Hebrew => &Lang::Hebrew,
        Lang::PortugueseBrazil => &Lang::PortugueseBrazil,
        Lang::PortuguesePortugal => &Lang::PortuguesePortugal,
        Lang::Korean => &Lang::Korean,
        Lang::Turkish => &Lang::Turkish,
        Lang::Finnish => &Lang::Finnish,
        Lang::Pseudo => &Lang::Pseudo,
    }
}

/// The day as the i18n crate takes it.
pub fn day(d: Date) -> Day {
    Day { year: d.year, month: d.month, day: d.day, weekday: d.weekday().index() }
}

/// `Sunday, October 11, 2026`.
pub fn long(d: Date) -> String {
    date::long(&dated(), day(d))
}

/// `Oct 11, 2026`.
pub fn medium(d: Date) -> String {
    date::medium(&dated(), day(d))
}

/// `Wed, Oct 14, 2026`.
pub fn weekday_medium(d: Date) -> String {
    date::weekday_medium(&dated(), day(d))
}

/// `October 11, 2026`.
pub fn long_without_weekday(d: Date) -> String {
    date::long_without_weekday(&dated(), day(d))
}

/// `October 3`.
pub fn month_day_long(d: Date) -> String {
    date::month_day_long(&dated(), d.month, d.day)
}

/// `October 2026`.
pub fn month_year(d: Date) -> String {
    date::month_year(&dated(), d.year, d.month)
}

/// `Oct 3`.
pub fn month_day(d: Date) -> String {
    date::month_day(&dated(), d.month, d.day)
}

/// `Wed, Oct 14`.
pub fn weekday_month_day(d: Date) -> String {
    date::weekday_month_day(&dated(), day(d))
}

/// `Wednesday, October 14`.
pub fn weekday_month_day_long(d: Date) -> String {
    date::weekday_month_day_long(&dated(), day(d))
}

/// `October`.
pub fn month_name(month: u8) -> &'static str {
    date::month_name(lang(), month)
}

/// `Oct`.
pub fn month_short(month: u8) -> &'static str {
    date::month_short(lang(), month)
}

/// `Wednesday`.
pub fn weekday_name(d: Weekday) -> &'static str {
    date::weekday_name(lang(), d.index())
}

/// `Wed`.
pub fn weekday_short(d: Weekday) -> &'static str {
    date::weekday_short(lang(), d.index())
}

/// `9:30 AM`, or `09:30` on a 24-hour clock.
pub fn time(hour: u8, minute: u8, twelve_hour: bool) -> String {
    date::time(&dated(), hour, minute, twelve_hour)
}

/// The time of `t`.
pub fn clock(t: DateTime, twelve_hour: bool) -> String {
    time(t.hour, t.minute, twelve_hour)
}

/// `Oct 11, 2026 9:30 AM`: a day and a time.
pub fn medium_time(t: DateTime, twelve_hour: bool) -> String {
    format!("{} {}", medium(t.date), clock(t, twelve_hour))
}

/// The date column of a message list: the time today, `Sat 3:05 PM` within the last week,
/// `Oct 3` this year, `10/3/2025` before that.
pub fn list_label(ts: Timestamp, now: Timestamp, offset_minutes: i32, twelve_hour: bool) -> String {
    list_label_in(ts, now, offset_minutes, offset_minutes, twelve_hour)
}

/// [`list_label`] with the offset at `ts` and the offset at `now` each its own: across a change
/// of the clocks between them, the days between are counted by the clock at each.
pub fn list_label_in(ts: Timestamp, now: Timestamp, offset_minutes: i32, offset_now: i32, twelve_hour: bool) -> String {
    let (t, n) = (DateTime::from_timestamp(ts, offset_minutes), DateTime::from_timestamp(now, offset_now));
    let days_ago = t.date.days_until(n.date);
    date::list_label(&dated(), day(t.date), t.hour, t.minute, days_ago, t.date.year == n.date.year, twelve_hour)
}

/// When mail of `account` came, as a list says it (#1903): by that account's clock, its own zone's
/// when it has one ([`mailcraft_engine::Session::mail_offset_at`]), with today counted by the same
/// clock now.
pub fn mail_label(s: &mailcraft_engine::Session, account: mailcraft_model::Id, ts: Timestamp) -> String {
    let now = s.now();
    list_label_in(ts, now, s.mail_offset_at(account, ts), s.mail_offset_at(account, now), s.prefs.twelve_hour)
}

/// The date column of the message list: [`mail_label`], or the whole date always, as File ›
/// Options says (#2868).
pub fn list_date(s: &mailcraft_engine::Session, account: mailcraft_model::Id, ts: Timestamp) -> String {
    match list_date_split(s, account, ts) {
        (date, Some(time)) => format!("{date} {time}"),
        (date, None) => date,
    }
}

/// [`list_date`] in two parts where a row has a line for each: the whole date and its time, for
/// the choice Whole date and time; otherwise the date alone.
pub fn list_date_split(s: &mailcraft_engine::Session, account: mailcraft_model::Id, ts: Timestamp) -> (String, Option<String>) {
    let at = DateTime::from_timestamp(ts, s.mail_offset_at(account, ts));
    match s.prefs.list_dates {
        ListDates::Auto => (mail_label(s, account, ts), None),
        ListDates::Date => (numeric(at.date), None),
        ListDates::DateTime => (numeric(at.date), Some(clock(at, s.prefs.twelve_hour))),
        // (One line, as the owner wrote it: the time isn't moved under the date.)
        ListDates::Custom => (custom(&s.prefs.list_date_format, at), None),
    }
}

/// `at` in the owner's own format, names in the window's language; the numeric date for one that
/// can't be used.
pub fn custom(format: &str, at: DateTime) -> String {
    DateFormat::parse(format).map_or_else(|_| numeric(at.date), |f| f.write(&dated(), at))
}

/// The date line of an open message: `Sun 10/11/2026 9:30 AM`.
pub fn header_label(ts: Timestamp, offset_minutes: i32, twelve_hour: bool) -> String {
    let t = DateTime::from_timestamp(ts, offset_minutes);
    date::header_label(&dated(), day(t.date), t.hour, t.minute, twelve_hour)
}

/// A length of time: `30 minutes`, `1 hour`, `1.5 hours`, `2 days`.
pub fn duration(minutes: i64) -> String {
    date::duration(&dated(), minutes)
}

/// The day `numeric_hint` and `parse_numeric` learn the order of a numeric date from: its three
/// numbers differ and have two digits (or four), so each tells which one it is.
const PROBE: Day = Day { year: 2027, month: 11, day: 23, weekday: 1 };

/// `10/11/2026`, or `11.10.2026`: a day as the short numeric date of the window's language and
/// region (#2517).
pub fn numeric(d: Date) -> String {
    date::numeric(&dated(), day(d))
}

/// A day as a date field shows it to be edited: [`numeric`], or `YYYY-MM-DD` for a year that has
/// no four digits there (`0999-12-30`). The numeric date writes such a year short, which
/// [`parse_numeric`] would not take back once a day of it is changed (#2621 review).
pub fn editable(d: Date) -> String {
    if (1000..=9999).contains(&d.year) { numeric(d) } else { d.iso() }
}

/// How a numeric date is written here, as a hint for a field: `MM/DD/YYYY`, `DD.MM.YYYY`.
pub fn numeric_hint() -> String {
    numeric_hint_of(&date::numeric(&dated(), PROBE))
}

/// The day a field's text says: in the order of the window's numeric date, or as `YYYY-MM-DD`
/// (which stays understood in every language, so that a habit or a pasted date still works).
pub fn parse_numeric(text: &str) -> Option<Date> {
    parse_numeric_with(&date::numeric(&dated(), PROBE), text)
}

/// A numeric date's `probe` (the numeric text of [`PROBE`]) with its numbers named.
pub fn numeric_hint_of(probe: &str) -> String {
    let mut out = String::new();
    let mut digits = String::new();
    let flush = |out: &mut String, digits: &mut String| {
        out.push_str(match digits.as_str() {
            "" => "",
            "2027" => "YYYY",
            "11" | "1" => "MM",
            _ => "DD",
        });
        digits.clear();
    };
    for c in probe.chars() {
        if c.is_ascii_digit() {
            digits.push(c);
        } else {
            flush(&mut out, &mut digits);
            out.push(c);
        }
    }
    flush(&mut out, &mut digits);
    out
}

/// The numbers of a numeric date, in the order they are written, as `d`, `m` or `y`.
fn order_of(probe: &str) -> Option<[char; 3]> {
    let parts: Vec<char> = digit_runs(probe)
        .iter()
        .map(|run| match *run {
            "2027" => 'y',
            "11" => 'm',
            _ => 'd',
        })
        .collect();
    <[char; 3]>::try_from(parts).ok().filter(|o| ['d', 'm', 'y'].iter().all(|c| o.contains(c)))
}

fn digit_runs(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_digit()).filter(|run| !run.is_empty()).collect()
}

/// [`parse_numeric`] for the order `probe` shows.
pub fn parse_numeric_with(probe: &str, text: &str) -> Option<Date> {
    if text.len() > 32 {
        return None;
    }
    let runs = digit_runs(text);
    let [a, b, c] = <[&str; 3]>::try_from(runs).ok()?;
    let number =
        |run: &str, digits: std::ops::RangeInclusive<usize>| -> Option<u32> { if !digits.contains(&run.len()) { None } else { run.parse().ok() } };
    // Four digits first is year, month, day, whatever the order here is.
    if a.len() == 4 {
        return Date::new(i32::try_from(number(a, 4..=4)?).ok()?, u8::try_from(number(b, 1..=2)?).ok()?, u8::try_from(number(c, 1..=2)?).ok()?);
    }
    let (mut y, mut m, mut d) = (None, None, None);
    for (letter, run) in order_of(probe)?.into_iter().zip([a, b, c]) {
        match letter {
            'y' => y = number(run, 4..=4),
            'm' => m = number(run, 1..=2),
            _ => d = number(run, 1..=2),
        }
    }
    Date::new(i32::try_from(y?).ok()?, u8::try_from(m?).ok()?, u8::try_from(d?).ok()?)
}

#[cfg(test)]
mod list_dates_tests;

#[cfg(test)]
mod list_label_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// In English the window says dates exactly as `mailcraft_time` does (and always did).
    #[test]
    fn english_is_mailcraft_time_s_own() {
        // (The window's language is shared by the tests running alongside: only English here.)
        let now = 1_791_993_600; // Wednesday 2026-10-14 16:00 UTC.
        let mut ts: i64 = 1_600_000_000;
        while ts < now + 40 * 86_400 {
            let t = DateTime::from_timestamp(ts, 120);
            assert_eq!(long(t.date), t.date.long());
            assert_eq!(medium(t.date), t.date.medium());
            assert_eq!(month_year(t.date), t.date.month_year());
            for twelve in [true, false] {
                assert_eq!(clock(t, twelve), t.time_short(twelve));
                assert_eq!(list_label(ts, now, 120, twelve), mailcraft_time::list_label(ts, now, 120, twelve), "{ts}");
                assert_eq!(header_label(ts, 120, twelve), mailcraft_time::header_label(ts, 120, twelve));
            }
            ts += 3 * 86_400 + 3_917;
        }
        for m in [-1, 0, 1, 2, 45, 60, 90, 95, 120, 600, 1439, 1440, 2880, 100_000] {
            assert_eq!(duration(m), mailcraft_time::duration_label(m));
        }
        for d in Weekday::ALL {
            assert_eq!((weekday_name(d), weekday_short(d)), (d.name(), d.short()));
        }
        for m in 0..=13 {
            assert_eq!((month_name(m), month_short(m)), (mailcraft_time::month_name(m), mailcraft_time::month_short(m)));
        }
    }
}
