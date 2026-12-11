// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The event stream format as the WHATWG HTML Standard reads it: line ends of every kind, chunks split
//! anywhere, comments, multi-line data, the fields that are passed over, and the limits.

use proptest::prelude::*;

use super::*;

fn event(kind: &str, data: &str) -> Event {
    Event { kind: kind.to_owned(), data: data.to_owned() }
}

/// Every event of `stream` read in one chunk.
fn whole(stream: &[u8]) -> Vec<Event> {
    EventParser::new().feed(stream).unwrap()
}

/// Every event of `stream` read in chunks of `size` octets.
fn in_chunks(stream: &[u8], size: usize) -> Vec<Event> {
    let mut parser = EventParser::new();
    stream.chunks(size).flat_map(|chunk| parser.feed(chunk).unwrap()).collect()
}

const STATE: &str = "event: state\ndata: {\"@type\":\"StateChange\",\"changed\":{\"A1\":{\"Mailbox\":\"s2\"}}}\n\n";

#[test]
fn a_state_event_and_a_ping_come_out_with_their_types_and_data() {
    let stream = format!("{STATE}event: ping\ndata: {{\"interval\": 60}}\n\n");
    assert_eq!(
        whole(stream.as_bytes()),
        vec![event("state", r#"{"@type":"StateChange","changed":{"A1":{"Mailbox":"s2"}}}"#), event("ping", r#"{"interval": 60}"#)]
    );
}

#[test]
fn chunks_split_anywhere_give_the_same_events() {
    let stream = format!(": hello\r\n{STATE}event: ping\r\ndata: {{\"interval\": 60}}\r\n\r\ndata: one\rdata: two\r\r");
    let all = whole(stream.as_bytes());
    assert_eq!(all.len(), 3);
    for size in 1..stream.len() {
        assert_eq!(in_chunks(stream.as_bytes(), size), all, "chunks of {size}");
    }
}

#[test]
fn a_cr_lf_split_between_two_chunks_is_one_line_end() {
    let mut parser = EventParser::new();
    assert!(parser.feed(b"data: a\r").unwrap().is_empty());
    // The LF that follows is no blank line: the event is still open.
    assert!(parser.feed(b"\n").unwrap().is_empty());
    assert_eq!(parser.feed(b"\r\n").unwrap(), vec![event("message", "a")]);
}

#[test]
fn every_kind_of_line_end_ends_a_line() {
    for stream in ["data: x\n\n", "data: x\r\n\r\n", "data: x\r\r", "data: x\r\n\n", "data: x\n\r"] {
        assert_eq!(whole(stream.as_bytes()), vec![event("message", "x")], "{stream:?}");
    }
}

#[test]
fn comments_say_nothing_and_keep_no_event_from_ending() {
    assert!(whole(b": keep-alive\n\n:\n\n").is_empty());
    assert_eq!(whole(b"data: a\n: between\ndata: b\n\n"), vec![event("message", "a\nb")]);
}

#[test]
fn data_lines_are_joined_with_lf_and_the_last_lf_comes_off() {
    assert_eq!(whole(b"data: one\ndata: two\ndata:three\n\n"), vec![event("message", "one\ntwo\nthree")]);
    // An empty data line is a line of data: the event is handed over, with its empty lines.
    assert_eq!(whole(b"data\n\n"), vec![event("message", "")]);
    assert_eq!(whole(b"data:\ndata:\n\n"), vec![event("message", "\n")]);
    // Only one space after the colon comes off.
    assert_eq!(whole(b"data:  two spaces\n\n"), vec![event("message", " two spaces")]);
    // A colon in the value stays.
    assert_eq!(whole(b"data: a: b\n\n"), vec![event("message", "a: b")]);
}

#[test]
fn an_event_without_data_is_dropped_and_its_type_with_it() {
    assert!(whole(b"event: state\n\n").is_empty());
    // The type named for the dropped one isn't the next one's.
    assert_eq!(whole(b"event: state\n\ndata: x\n\n"), vec![event("message", "x")]);
}

#[test]
fn what_has_no_blank_line_after_it_is_not_an_event_yet() {
    let mut parser = EventParser::new();
    assert!(parser.feed(b"event: state\ndata: x\n").unwrap().is_empty());
    assert!(parser.feed(b"data: y").unwrap().is_empty());
}

#[test]
fn unknown_fields_are_passed_over_and_names_are_exact() {
    assert_eq!(whole(b"Data: no\nevent : no\nfoo: bar\ndata: yes\n\n"), vec![event("message", "yes")]);
}

#[test]
fn retry_takes_digits_alone_and_id_takes_no_nul() {
    let mut parser = EventParser::new();
    parser.feed(b"retry: 3000\nretry: 4s\nretry: -1\nretry:\nid: 7\nid: a\0b\n\n").unwrap();
    assert_eq!(parser.reconnection_ms(), Some(3000));
    assert_eq!(parser.last_event_id(), "7");
    parser.feed(b"retry: 99999999999999999999999999\n").unwrap();
    assert_eq!(parser.reconnection_ms(), Some(MAX_RETRY_MS));
}

#[test]
fn a_byte_order_mark_at_the_start_alone_is_passed_over() {
    assert_eq!(whole(b"\xEF\xBB\xBFdata: x\n\n"), vec![event("message", "x")]);
    // Split over chunks, too.
    assert_eq!(in_chunks(b"\xEF\xBB\xBFdata: x\n\n", 1), vec![event("message", "x")]);
    // Later, it is part of the line: no field by that name.
    assert!(whole(b"\n\xEF\xBB\xBFdata: x\n\n").is_empty());
}

#[test]
fn what_is_not_utf_8_becomes_the_replacement_character() {
    assert_eq!(whole(b"data: \xFF\n\n"), vec![event("message", "\u{FFFD}")]);
    // A character split between chunks is still one character.
    assert_eq!(in_chunks("data: \u{e9}\n\n".as_bytes(), 1), vec![event("message", "\u{e9}")]);
}

#[test]
fn a_line_or_an_event_too_large_breaks_the_stream_for_good() {
    let mut parser = EventParser::new();
    let long = vec![b'a'; MAX_LINE + 1];
    assert_eq!(parser.feed(&long), Err(StreamError::LineTooLong));
    assert_eq!(parser.feed(b"data: x\n\n"), Err(StreamError::LineTooLong));
    // One line at the limit is read.
    let mut line = b"data:".to_vec();
    line.resize(MAX_LINE, b'b');
    line.extend_from_slice(b"\n\n");
    assert_eq!(EventParser::new().feed(&line).unwrap().len(), 1);
    // Many short data lines add up.
    let mut parser = EventParser::new();
    let many = "data: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n".repeat(MAX_DATA / 64);
    assert_eq!(parser.feed(many.as_bytes()), Err(StreamError::EventTooLarge));
}

#[test]
fn the_debug_form_shows_nothing_the_server_said() {
    let mut parser = EventParser::new();
    let events = parser.feed(b"data: ada@example.org\n\ndata: half").unwrap();
    assert!(!format!("{parser:?}{events:?}").contains("ada"));
}

proptest! {
    #[test]
    fn any_octets_in_any_chunks_never_panic_and_read_as_one_chunk_does(stream in proptest::collection::vec(any::<u8>(), 0..2048), size in 1usize..64) {
        let all = EventParser::new().feed(&stream);
        let mut parser = EventParser::new();
        let mut split = Ok(Vec::new());
        for chunk in stream.chunks(size) {
            match (parser.feed(chunk), &mut split) {
                (Ok(mut events), Ok(so_far)) => so_far.append(&mut events),
                (Err(error), _) => { split = Err(error); break; }
                _ => break,
            }
        }
        prop_assert_eq!(all, split);
    }
}
