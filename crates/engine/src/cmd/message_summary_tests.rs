// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message's times as agents see them (#2324): `received` is in UTC with its `Z`, like `date`,
//! whatever zone the owner's clock is in.

use mailcraft_model::Message;

use super::{message_json, message_summary};
use crate::Session;

fn message(date: i64, received: i64) -> Message {
    Message { subject: "Times".into(), date, received, ..Default::default() }
}

#[test]
fn received_is_utc_on_a_clock_ahead_of_utc() {
    let mut s = Session::empty();
    s.clock.offset = Some(60);
    let m = message(1_700_000_000, 1_700_000_005);
    let v = message_summary(&s, &m);
    assert_eq!(v["date"], "2023-11-14T22:13:20Z");
    assert_eq!(v["received"], "2023-11-14T22:13:25Z");
}

#[test]
fn received_is_utc_on_a_clock_behind_utc() {
    let mut s = Session::empty();
    s.clock.offset = Some(-5 * 60);
    let v = message_json(&s, &message(1_700_000_000, 1_700_000_005));
    assert_eq!(v["received"], "2023-11-14T22:13:25Z");
}

#[test]
fn received_falls_back_to_date_in_the_same_form() {
    let mut s = Session::empty();
    s.clock.offset = Some(60);
    let v = message_summary(&s, &message(1_700_000_000, 0));
    assert_eq!(v["received"], v["date"]);
}
