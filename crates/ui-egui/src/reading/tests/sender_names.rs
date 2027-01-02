// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #454: the reading pane's From line shows a sender's name as names are shown: one that shows
//! nothing gives way to the address, shown once, and one with a line break in it is one line. Its
//! To, Cc and Bcc lines show each person so too, beside the address. The people are made up.

use egui_kittest::kittest::Queryable as _;
use mailcraft_model::{Address, Message};

use super::{app_with, message, select, window};

fn from(n: usize, name: &str, email: &str) -> Message {
    Message {
        from: Address { name: name.into(), email: email.into() },
        ..message(n, ("A Sender", email), "Your invoice", None, "Please pay.".into())
    }
}

#[test]
fn a_name_that_shows_nothing_gives_way_to_the_address() {
    let (app, ids) = app_with(vec![from(0, "\u{200b}\u{202e}\u{3164}", "billing@pay.example"), from(1, "Dana\nLevi\u{200b}", "dana@example.org")]);
    let mut harness = window(app, (1280.0, 800.0));
    select(&mut harness, ids[0]);
    // The address in the name's place, and not again beside it.
    assert!(harness.query_by_label("billing@pay.example").is_some());
    assert!(harness.query_by_label("<billing@pay.example>").is_none());
    select(&mut harness, ids[1]);
    assert!(harness.query_by_label("Dana Levi").is_some());
    assert!(harness.query_by_label("<dana@example.org>").is_some());
}

/// An address that stands in for the name is all there, however long, so that it is copied
/// whole: the label cuts it to its width, not the text.
#[test]
fn a_long_address_in_the_names_place_is_all_there() {
    let address = format!("{}@{}.{}.{}.example", "l".repeat(64), "d".repeat(63), "e".repeat(63), "f".repeat(20));
    assert!(address.chars().count() > 200 && mailcraft_model::Address::new("", &address).is_valid());
    let (app, ids) = app_with(vec![from(0, "\u{200b}", &address)]);
    let mut harness = window(app, (1280.0, 800.0));
    select(&mut harness, ids[0]);
    assert!(harness.query_by_label(&address).is_some());
}

#[test]
fn the_recipients_are_shown_as_names_are_shown() {
    let who = |name: &str, email: &str| Address { name: name.into(), email: email.into() };
    let mut m = from(0, "Dana Levi", "dana@example.org");
    m.to = vec![who("Ann\u{200b}\nLee", "ann@example.org"), who("\u{200b}\u{202e}", "bo@example.org")];
    // Nobody on it shows anything: no Cc line at all.
    m.cc = vec![who("\u{200b}", "")];
    let (app, ids) = app_with(vec![m]);
    let mut harness = window(app, (1280.0, 800.0));
    select(&mut harness, ids[0]);
    assert!(harness.query_by_label("To: Ann Lee <ann@example.org>; bo@example.org").is_some());
    assert!(harness.query_by_label_contains("Cc:").is_none());
}
