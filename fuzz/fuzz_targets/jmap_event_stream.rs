// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fuzzes the event stream reader of JMAP push (the WHATWG event stream format, RFC 8620 §7.3) and what
//! its events say.
//!
//! Invariants: nothing panics; the stream read in one chunk gives what it gives read a few octets at a
//! time; no event holds more data than the reader's limit.

#![no_main]

use mailcraft_jmap::push::{EventParser, events::MAX_DATA, read_event};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&size, stream)) = data.split_first() else {
        return;
    };
    let whole = EventParser::new().feed(stream);
    let mut parser = EventParser::new();
    let mut split = Ok(Vec::new());
    for chunk in stream.chunks(usize::from(size).max(1)) {
        match (parser.feed(chunk), &mut split) {
            (Ok(mut events), Ok(so_far)) => so_far.append(&mut events),
            (Err(error), _) => {
                split = Err(error);
                break;
            }
            _ => break,
        }
    }
    assert_eq!(whole, split);
    if let Ok(events) = whole {
        for event in &events {
            assert!(event.data.len() <= MAX_DATA);
            let _ = read_event(event);
        }
    }
});
