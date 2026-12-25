// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1903 review: a list's date counts the days between a message and now by the clock at each,
//! so a change of the clocks between them moves no message into the wrong day.

use mailcraft_time::{Date, DateTime, Timestamp, Zone};

use super::{list_label, list_label_in};

/// An instant, by the clock in UTC.
fn at(y: i32, m: u8, d: u8, h: u8, min: u8) -> Timestamp {
    DateTime::new(Date::new(y, m, d).unwrap(), h, min, 0).unwrap().to_timestamp(0)
}

#[test]
fn the_days_between_are_counted_by_the_clock_at_each() {
    let halifax = Zone::named("America/Halifax").unwrap();
    // Monday 2 March 2026, 11:00 in Halifax (UTC-4); now Monday 9 March, 00:30 there, after the
    // clocks went forward on the 8th (UTC-3): seven days ago, not six.
    let (message, now) = (at(2026, 3, 2, 15, 0), at(2026, 3, 9, 3, 30));
    let (then_offset, now_offset) = (halifax.offset_at(message), halifax.offset_at(now));
    assert_eq!((then_offset, now_offset), (-240, -180));
    let label = list_label_in(message, now, then_offset, now_offset, false);
    // The same as with one clock for both an hour later, when that clock has reached the 9th too.
    assert_eq!(label, list_label(message, now + 3600, then_offset, false));
    // By the message's clock alone, now would still be the 8th: six days, a weekday and a time.
    assert_ne!(label, list_label(message, now, then_offset, false));
    // With no change of the clocks it is the label it always was.
    assert_eq!(list_label_in(message, now, -240, -240, false), list_label(message, now, -240, false));
}
