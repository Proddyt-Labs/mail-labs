// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Finding the addresses in a message's text (#3259) takes time linear in the message, whatever
//! a sender puts there: next to reading the message it is little.

use std::time::{Duration, Instant};

use mailcraft_html::{MAX_FOUND_LINKS, link_addresses, parse};

/// `unit` over and over in one paragraph, as much as is read of a message.
fn message(unit: &str) -> String {
    format!("<p>{}</p>", unit.repeat(2 * 1024 * 1024 / unit.len()))
}

#[test]
fn addresses_are_found_in_linear_time() {
    let zero_width = format!("a@example.org{}", "\u{200b}".repeat(500));
    let long = format!("https://example.org/{} ", "a,".repeat(900));
    for (what, unit) in [
        ("addresses", "a@example.org "),
        ("at signs", "@"),
        ("schemes", "http://"),
        ("schemes apart", "http:// "),
        ("closing brackets", "https://example.org/)))))))) "),
        ("a span a letter", "<b>a</b>@<i>e</i>.<b>o</b>r<i>g</i> "),
        ("the sender's links between", "<a href=\"cid:x\">x</a>a@example.org"),
        ("invisible characters", zero_width.as_str()),
        ("long addresses", long.as_str()),
        ("a paragraph each", "</p><p>a@example.org"),
    ] {
        let html = message(unit);
        let start = Instant::now();
        let blocks = parse(&html);
        let read = start.elapsed();
        let linking = (0..3)
            .map(|_| {
                let mut linked = blocks.clone();
                let start = Instant::now();
                let added = link_addresses(&mut linked);
                assert!(added <= 2 * MAX_FOUND_LINKS, "{what}: {added} spans");
                start.elapsed()
            })
            .min()
            .unwrap_or_default();
        assert!(linking <= read.max(Duration::from_millis(50)) * 4, "{what}: {linking:?}, read in {read:?}");
    }
}
