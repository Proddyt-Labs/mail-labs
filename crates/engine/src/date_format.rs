// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The date format an owner types for the message list (#2868): `d dd ddd dddd` the day and its
//! name, `M MM MMM MMMM` the month, `yy yyyy` the year, `h hh H HH` the hour of 12 or 24, `mm` the
//! minute, `tt` AM or PM. Any other character stands for itself, as does text in quotes; another
//! Latin letter outside quotes is refused, so that a mistyped one is said rather than shown.

use std::fmt;

use mailcraft_i18n::date::{self, Words};
use mailcraft_time::DateTime;

/// The most characters a format has.
pub const DATE_FORMAT_MAX: usize = 40;
/// The format of an owner who has typed none.
pub const DATE_FORMAT_DEFAULT: &str = "d MMM yyyy";

/// Why a format can't be used. The window says it in its own language; [`fmt::Display`] is the
/// English of commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DateFormatError {
    Empty,
    TooLong,
    /// A control, direction-changing or other invisible character.
    Character,
    /// A run of one Latin letter that means nothing (`q`, `yyy`).
    Letters(String),
    /// A quote opened and not closed.
    Quote,
    /// No day of the month or no month.
    NoDayMonth,
}

impl fmt::Display for DateFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the format is empty"),
            Self::TooLong => write!(f, "the format is longer than {DATE_FORMAT_MAX} characters"),
            Self::Character => f.write_str("the format can't have control or direction characters"),
            Self::Letters(run) => write!(f, "\"{run}\" isn't one of d dd ddd dddd M MM MMM MMMM yy yyyy h hh H HH mm tt (put other text in quotes)"),
            Self::Quote => f.write_str("a quote is opened and not closed"),
            Self::NoDayMonth => f.write_str("the format needs the day (d) and the month (M)"),
        }
    }
}

#[derive(Clone, Debug)]
enum Part {
    Plain(String),
    /// A run of one of the letters, this long.
    Field(char, usize),
}

/// A format that can be used.
#[derive(Clone, Debug)]
pub struct DateFormat(Vec<Part>);

impl DateFormat {
    /// `text` as a format; the spaces around it don't count.
    pub fn parse(text: &str) -> Result<DateFormat, DateFormatError> {
        use DateFormatError as E;
        // (Spaces alone: a line break at either end is refused like one inside.)
        let text = text.trim_matches(' ');
        if text.is_empty() {
            return Err(E::Empty);
        }
        if text.chars().nth(DATE_FORMAT_MAX).is_some() {
            return Err(E::TooLong);
        }
        if text.chars().any(|c| c.is_control() || mailcraft_names::is_format(c) || matches!(c, '\u{2028}' | '\u{2029}')) {
            return Err(E::Character);
        }
        let mut parts = Vec::new();
        let mut plain = String::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' || c == '"' {
                loop {
                    match chars.next() {
                        Some(q) if q == c => break,
                        Some(other) => plain.push(other),
                        None => return Err(E::Quote),
                    }
                }
            } else if c.is_ascii_alphabetic() {
                let mut n = 1_usize;
                while chars.next_if_eq(&c).is_some() {
                    n = n.saturating_add(1);
                }
                let known = match c {
                    'd' | 'M' => n <= 4,
                    'y' => n == 2 || n == 4,
                    'h' | 'H' => n <= 2,
                    'm' | 't' => n == 2,
                    _ => false,
                };
                if !known {
                    return Err(E::Letters(std::iter::repeat_n(c, n).collect()));
                }
                if !plain.is_empty() {
                    parts.push(Part::Plain(std::mem::take(&mut plain)));
                }
                parts.push(Part::Field(c, n));
            } else {
                plain.push(c);
            }
        }
        if !plain.is_empty() {
            parts.push(Part::Plain(plain));
        }
        let has = |want: char| parts.iter().any(|p| matches!(p, Part::Field(c, n) if *c == want && (want != 'd' || *n <= 2)));
        if !has('d') || !has('M') {
            return Err(E::NoDayMonth);
        }
        Ok(DateFormat(parts))
    }

    /// `at` written this way, the names of months and days in the words of `w`.
    pub fn write<W: Words + ?Sized>(&self, w: &W, at: DateTime) -> String {
        let DateTime { date, hour, minute, .. } = at;
        let weekday = date.weekday().index();
        let twelve = match hour % 12 {
            0 => 12,
            h => h,
        };
        let number = |value: u8, width: usize| format!("{value:0width$}");
        let mut out = String::new();
        for part in &self.0 {
            match part {
                Part::Plain(words) => out.push_str(words),
                Part::Field(c, n) => out.push_str(&match (c, n) {
                    ('d', 3) => date::weekday_short(w, weekday).to_string(),
                    ('d', 4) => date::weekday_name(w, weekday).to_string(),
                    ('d', &n) => number(date.day, n),
                    ('M', 3) => date::month_short(w, date.month).to_string(),
                    ('M', 4) => date::month_name(w, date.month).to_string(),
                    ('M', &n) => number(date.month, n),
                    ('y', 2) => format!("{:02}", date.year.rem_euclid(100)),
                    ('y', _) => format!("{:04}", date.year),
                    ('h', &n) => number(twelve, n),
                    ('H', &n) => number(hour, n),
                    ('m', &n) => number(minute, n),
                    _ => date::am_pm(w, hour).to_string(),
                }),
            }
        }
        out
    }
}
