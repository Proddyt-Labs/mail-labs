// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Series with a count are not walked from their first day: the answer is the same, found at once.

use std::time::{Duration, Instant};

use mailcraft_time::{Date, Weekday};

use crate::{Freq, Recurrence};

fn d(y: i32, m: u8, day: u8) -> Date {
    Date::new(y, m, day).unwrap()
}

fn rules() -> Vec<Recurrence> {
    let mut out = Vec::new();
    for freq in [Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly] {
        for interval in [1, 2, 3] {
            for (by_day, nth) in [
                (vec![], None),
                (vec![Weekday::Mon, Weekday::Fri], None),
                (vec![Weekday::Wed], Some(2)),
                (vec![Weekday::Wed, Weekday::Sun, Weekday::Wed], Some(-1)),
                (vec![Weekday::Fri], Some(5)),
            ] {
                out.push(Recurrence { freq, interval, by_day, nth, count: Some(150), ..Default::default() });
            }
        }
    }
    out
}

#[test]
fn a_count_series_gives_the_same_days_as_walking_from_the_start() {
    let start = d(2020, 2, 29);
    for rule in rules() {
        let all = rule.dates(start, start, d(2200, 1, 1), &[]);
        assert!(all.len() <= 150);
        for from in [d(2020, 3, 1), d(2021, 6, 15), d(2024, 2, 29), d(2030, 1, 1), d(2035, 7, 7), d(2100, 1, 1), d(2150, 1, 1)] {
            let to = from.add_days(400);
            let expected: Vec<Date> = all.iter().copied().filter(|day| *day >= from && *day <= to).collect();
            assert_eq!(rule.dates(start, from, to, &[]), expected, "{rule:?} from {from:?}");
        }
    }
}

#[test]
fn a_huge_count_far_in_the_past_costs_almost_nothing() {
    let rule = Recurrence { freq: Freq::Daily, interval: 1, count: Some(4_000_000_000), ..Default::default() };
    let started = Instant::now();
    for _ in 0..2_000 {
        assert!(!rule.dates(d(1970, 1, 1), d(2026, 10, 1), d(2026, 10, 31), &[]).is_empty());
    }
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn many_excluded_days_are_cheap() {
    let rule = Recurrence { freq: Freq::Daily, interval: 1, ..Default::default() };
    let excluded: Vec<Date> = (0..5_000).map(|i| d(2000, 1, 1).add_days(i)).collect();
    let started = Instant::now();
    for _ in 0..200 {
        rule.dates(d(2000, 1, 1), d(2000, 1, 1), d(2020, 1, 1), &excluded);
    }
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

/// A mailbox written before a rule could say how it counts its days has them as it did, and a rule
/// that has nothing to say of it is written as it was then.
#[test]
fn a_rule_saved_before_it_said_how_it_counts_is_as_it_was() {
    let old = r#"{"freq":"monthly","interval":1,"byDay":[]}"#;
    let rule: Recurrence = serde_json::from_str(old).unwrap();
    assert_eq!(rule, Recurrence::every(Freq::Monthly));
    let on = [d(2027, 1, 31), d(2027, 2, 28), d(2027, 3, 31)];
    assert_eq!(rule.dates(d(2027, 1, 31), d(2027, 1, 1), d(2027, 3, 31), &[]), on);
    let written = serde_json::to_value(&rule).unwrap();
    for key in ["skipShortMonths", "weekStart", "startCounts"] {
        assert!(written.get(key).is_none(), "{written}");
    }
    let counted = Recurrence { skip_short_months: true, week_start: Weekday::Sun, start_counts: true, ..rule };
    let written = serde_json::to_string(&counted).unwrap();
    assert_eq!(serde_json::from_str::<Recurrence>(&written).unwrap(), counted, "{written}");
}

/// However far into a series the calendar looks, and however the rule counts its days, they are
/// those of the walk from its start.
#[test]
fn a_series_that_counts_as_a_calendar_document_does_is_the_same_from_anywhere() {
    for start in [d(2020, 1, 31), d(2020, 2, 29), d(2020, 1, 7)] {
        for rule in rules() {
            for week_start in [Weekday::Mon, Weekday::Sun, Weekday::Thu] {
                let rule = Recurrence { skip_short_months: true, week_start, start_counts: true, ..rule.clone() };
                let all = rule.dates(start, start, d(2150, 1, 1), &[]);
                assert_eq!(all.first(), Some(&start), "{rule:?}");
                assert!(all.len() <= 150 && all.is_sorted_by(|a, b| a < b), "{rule:?}");
                for from in [d(2020, 3, 1), d(2024, 2, 29), d(2035, 7, 7)] {
                    let to = from.add_days(400);
                    let expected: Vec<Date> = all.iter().copied().filter(|day| *day >= from && *day <= to).collect();
                    assert_eq!(rule.dates(start, from, to, &[]), expected, "{rule:?} from {from:?}");
                }
            }
        }
    }
}
