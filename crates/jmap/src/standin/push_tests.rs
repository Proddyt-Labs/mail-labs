// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in's event source: who is let in, what is asked, the changes it tells, `closeafter` and the
//! ping.

use crate::push::{Event, EventParser};
use crate::standin::{ACCOUNT, SESSION, StandIn, TOKEN};

const STREAM: &str = "https://jmap.standin.example/jmap/eventsource/";
const ALL: &str = "Mailbox%2CEmailDelivery%2CAddressBook%2CContactCard";

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

/// The stream at `query`, as the stand-in answers it: status, content type and events.
fn open(server: &StandIn, query: &str, authorization: &str) -> (u16, Option<String>, Vec<Event>) {
    let answer = server.answer("GET", &format!("{STREAM}?{query}"), &[("Authorization", authorization)], b"").unwrap();
    let events = if answer.status() == 200 { EventParser::new().feed(answer.body()).unwrap() } else { Vec::new() };
    (answer.status(), answer.content_type().map(str::to_string), events)
}

#[test]
fn the_session_names_the_event_source_unless_a_test_takes_it_away() {
    let server = StandIn::new();
    let session = |server: &StandIn| {
        let answer = server.answer("GET", SESSION, &[("Authorization", &bearer())], b"").unwrap();
        serde_json::from_slice::<serde_json::Value>(answer.body()).unwrap()
    };
    assert_eq!(session(&server)["eventSourceUrl"], "/jmap/eventsource/?types={types}&closeafter={closeafter}&ping={ping}");
    server.with(|d| d.event_source = false);
    assert!(session(&server).get("eventSourceUrl").is_none());
    assert_eq!(open(&server, &format!("types={ALL}&closeafter=no&ping=60"), &bearer()).0, 404);
}

#[test]
fn a_stream_needs_the_credentials_and_well_formed_values() {
    let server = StandIn::new();
    assert_eq!(open(&server, "types=*&closeafter=no&ping=60", "Bearer wrong").0, 401);
    assert_eq!(open(&server, "types=*&closeafter=no&ping=60", "").0, 401);
    for query in ["types=*&closeafter=maybe&ping=60", "types=*&closeafter=no&ping=-1", "types=*&closeafter=no", "closeafter=no&ping=60"] {
        assert_eq!(open(&server, query, &bearer()).0, 400, "{query}");
    }
    let (status, content_type, events) = open(&server, "types=*&closeafter=no&ping=0", &bearer());
    assert_eq!((status, content_type.as_deref()), (200, Some("text/event-stream")));
    assert!(events.is_empty(), "nothing changed, no ping asked for");
    assert_eq!(server.with(|d| d.streams.len()), 1, "only the stream that was opened is noted");
}

#[test]
fn new_mail_is_told_once_with_the_types_asked_for() {
    let server = StandIn::new();
    let inbox = server.with(|d| d.mailbox("Inbox", None, Some("inbox")));
    // What was there before is read by the first stream.
    open(&server, "types=*&closeafter=no&ping=0", &bearer());
    server.with(|d| d.deliver(&inbox, b"Subject: hi\r\n\r\nhello\r\n", &[], "2026-10-15T06:00:00Z"));
    let (_, _, events) = open(&server, &format!("types={ALL}&closeafter=no&ping=0"), &bearer());
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, "state");
    let change: serde_json::Value = serde_json::from_str(&events[0].data).unwrap();
    assert_eq!(change["@type"], "StateChange");
    let types: Vec<&str> = change["changed"][ACCOUNT].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(types, ["EmailDelivery", "Mailbox"], "Email and Thread weren't asked for");
    // Told: the next stream has nothing more to say.
    assert!(open(&server, &format!("types={ALL}&closeafter=no&ping=0"), &bearer()).2.is_empty());
    // A change of a type nobody asked for is no event.
    server.with(|d| d.announce(ACCOUNT, &["Identity"]));
    assert!(open(&server, &format!("types={ALL}&closeafter=no&ping=0"), &bearer()).2.is_empty());
}

#[test]
fn closeafter_state_ends_the_stream_after_the_first_change_and_the_ping_comes_last_otherwise() {
    let server = StandIn::new();
    server.with(|d| {
        d.announce(ACCOUNT, &["Mailbox"]);
        d.announce(ACCOUNT, &["AddressBook"]);
    });
    let (_, _, events) = open(&server, "types=*&closeafter=state&ping=60", &bearer());
    assert_eq!(events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["state"]);
    assert!(events[0].data.contains("Mailbox"));
    // The other change waits for the next stream; this one is kept open and pings.
    let (_, _, events) = open(&server, "types=*&closeafter=no&ping=60", &bearer());
    assert_eq!(events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["state", "ping"]);
    assert!(events[0].data.contains("AddressBook"));
    assert_eq!(events[1].data, r#"{"interval": 60}"#);
    // The ping is held to five minutes.
    assert_eq!(open(&server, "types=*&closeafter=no&ping=86400", &bearer()).2[0].data, r#"{"interval": 300}"#);
}

#[test]
fn a_stream_can_be_refused_with_a_retry_after() {
    let server = StandIn::new();
    server.with(|d| d.refuse_next_stream.push_back((429, Some(120))));
    let answer = server.answer("GET", &format!("{STREAM}?types=*&closeafter=no&ping=60"), &[("Authorization", &bearer())], b"").unwrap();
    assert_eq!((answer.status(), answer.retry_after()), (429, Some("120")));
    assert_eq!(open(&server, "types=*&closeafter=no&ping=60", &bearer()).0, 200);
}

#[test]
fn the_event_source_alone_can_turn_the_credentials_down() {
    let server = StandIn::new();
    server.with(|d| d.refuse_event_source = true);
    assert_eq!(open(&server, "types=*&closeafter=no&ping=60", &bearer()).0, 401);
    // The session and the API let the same credentials in.
    assert_eq!(server.answer("GET", SESSION, &[("Authorization", &bearer())], b"").unwrap().status(), 200);
    let body = serde_json::to_vec(&serde_json::json!({
        "using": ["urn:ietf:params:jmap:core", "urn:ietf:params:jmap:mail"],
        "methodCalls": [["Mailbox/get", {"accountId": ACCOUNT}, "0"]],
    }))
    .unwrap();
    let api =
        server.answer("POST", "https://jmap.standin.example/jmap/api", &[("Content-Type", "application/json"), ("Authorization", &bearer())], &body);
    assert_eq!(api.unwrap().status(), 200);
}

#[test]
fn no_more_changes_are_kept_than_the_most() {
    let server = StandIn::new();
    server.with(|d| {
        for _ in 0..crate::standin::MAX_PENDING + 10 {
            d.announce(ACCOUNT, &["Mailbox"]);
        }
    });
    assert_eq!(open(&server, "types=*&closeafter=no&ping=0", &bearer()).2.len(), crate::standin::MAX_PENDING);
}

#[test]
fn an_empty_type_is_refused_and_the_changes_wait_for_a_stream_that_asks_well() {
    let server = StandIn::new();
    server.with(|d| d.announce(ACCOUNT, &["Mailbox"]));
    for query in ["types=&closeafter=no&ping=0", "types=Mailbox%2C%2CEmailDelivery&closeafter=no&ping=0", "types=%2C&closeafter=no&ping=0"] {
        assert_eq!(open(&server, query, &bearer()).0, 400, "{query}");
    }
    assert_eq!(open(&server, "types=Mailbox&closeafter=no&ping=0", &bearer()).2.len(), 1, "the change was kept");
}

#[test]
fn a_token_due_to_expire_is_gone_for_a_stream_too() {
    let server = StandIn::new();
    server.with(|d| {
        d.announce(ACCOUNT, &["Mailbox"]);
        d.drop_token_after = Some(0);
    });
    assert_eq!(open(&server, "types=*&closeafter=no&ping=0", &bearer()).0, 401);
    assert!(server.with(|d| d.token.is_none() && d.drop_token_after.is_none()));
    // A new token: the change is still there to tell.
    server.with(|d| d.token = Some(TOKEN.into()));
    assert_eq!(open(&server, "types=*&closeafter=no&ping=0", &bearer()).2.len(), 1);
}
