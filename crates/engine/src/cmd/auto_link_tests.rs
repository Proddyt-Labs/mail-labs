// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Links as you type through `compose.type`: only the keyboard's word (`autoLink`) asks for
//! them, only in an HTML message, and Undo leaves the address as text.

use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use crate::{Session, sample};

fn session() -> Session {
    let now = DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0);
    let mut s = Session::at(sample::mailbox(now, 0), now, 0);
    run(&mut s, "mail.new", json!({"to": "maya@lumen.example"}));
    s
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// Type the address, then `end` as the keyboard sends it.
fn key(s: &mut Session, end: &str) {
    run(s, "compose.type", json!({"text": "www.example.org"}));
    run(s, "compose.type", json!({"text": end, "autoLink": true}));
}

/// The address the first characters of the message link to.
fn linked(s: &Session) -> Option<String> {
    s.compose.as_ref().unwrap().body.text().style_at(1).link
}

#[test]
fn a_typed_address_is_a_link_after_a_space_or_a_line_end_and_undo_takes_it_back() {
    for end in [" ", "\n", "\u{2028}"] {
        let mut s = session();
        key(&mut s, end);
        assert_eq!(linked(&s).as_deref(), Some("https://www.example.org"), "{end:?}");
        run(&mut s, "compose.undo", json!({}));
        assert_eq!(linked(&s), None, "{end:?}");
        assert!(s.compose.as_ref().unwrap().body.plain().starts_with("www.example.org"), "{end:?}");
    }
}

#[test]
fn nothing_without_the_keyboards_word_or_in_plain_text() {
    // A command without the keyboard's word (an agent, a script) types it as text.
    let mut s = session();
    run(&mut s, "compose.type", json!({"text": "www.example.org"}));
    run(&mut s, "compose.type", json!({"text": " "}));
    assert_eq!(linked(&s), None);
    // Not after another character.
    let mut s = session();
    key(&mut s, "x");
    assert_eq!(linked(&s), None);
    // A plain-text message has no links.
    let mut s = session();
    run(&mut s, "compose.formatPlain", json!({}));
    key(&mut s, " ");
    assert_eq!(linked(&s), None);
}

/// Enter in an empty list item ends the list and types nothing: the address above, whose link
/// was undone, stays text.
#[test]
fn enter_that_only_ends_a_list_links_nothing() {
    let mut s = session();
    key(&mut s, "\n");
    run(&mut s, "compose.undo", json!({}));
    assert_eq!(linked(&s), None);
    run(&mut s, "format.bullets", json!({}));
    run(&mut s, "compose.type", json!({"text": "\n", "autoLink": true}));
    assert_eq!(linked(&s), None);
}
