// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The event stream format (`text/event-stream`) that a JMAP event source speaks (RFC 8620 §7.3), read as
//! the WHATWG HTML Standard says a client interprets it ("Server-sent events", the event stream format and
//! its interpretation), with no I/O: the program hands over the octets as they come, in chunks of any size,
//! and gets back each event once its blank line has come.
//!
//! - The stream is UTF-8; a byte order mark at its very start is passed over, and what isn't UTF-8 becomes
//!   U+FFFD. A line ends with CR LF, LF or CR, and a CR LF split between two chunks is one line end.
//! - A line that starts with a colon is a comment, and says nothing. Any other line is a field: its name
//!   up to the first colon, its value after it (one space after the colon taken off), or the whole line as
//!   the name and nothing as the value.
//! - `event` names the type of the event being read; `data` adds a line to its data (the lines joined with
//!   LF); `id` sets the last event id, unless it holds a NUL; `retry` sets the reconnection time, in
//!   milliseconds, when it is digits alone. Other fields are passed over.
//! - A blank line ends the event: with data, it is handed over (of the type `message` when none was named),
//!   without, it is dropped. What is left at the end of the stream with no blank line after it is dropped.
//!
//! What a server sends is hostile: a line is held to [`MAX_LINE`] octets and an event's data to
//! [`MAX_DATA`], and a stream that passes either is broken ([`StreamError`]): the program closes it.

use std::fmt;

/// The longest line read, in octets, its line end left out.
pub const MAX_LINE: usize = 64 * 1024;
/// The most data one event may carry, in octets (its lines and the LF between them).
pub const MAX_DATA: usize = 256 * 1024;
/// The longest reconnection time a stream may ask for, in milliseconds (an hour).
pub const MAX_RETRY_MS: u64 = 60 * 60 * 1000;

/// One event of the stream.
#[derive(Clone, PartialEq, Eq)]
pub struct Event {
    /// Its type: the `event` field, or `message` when there was none.
    pub kind: String,
    /// Its data: the `data` lines, joined with LF.
    pub data: String,
}

/// The type and the length of the data: the data is the server's, and may name an account.
impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Event").field("kind", &self.kind.chars().take(64).collect::<String>()).field("data_len", &self.data.len()).finish()
    }
}

/// Why a stream can't be read on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamError {
    /// A line was longer than [`MAX_LINE`].
    LineTooLong,
    /// An event's data was more than [`MAX_DATA`].
    EventTooLarge,
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LineTooLong => "the server's event stream has a line longer than a client reads",
            Self::EventTooLarge => "the server's event stream has an event larger than a client reads",
        })
    }
}

impl std::error::Error for StreamError {}

/// Reads an event stream a chunk at a time. See the module documentation.
#[derive(Default)]
pub struct EventParser {
    /// The line being read, without its end.
    line: Vec<u8>,
    /// The last octet was a CR: an LF right after it ends no other line.
    after_cr: bool,
    /// A line has been read: a byte order mark is looked for in the first one alone.
    begun: bool,
    /// The type and the data of the event being read.
    kind: String,
    data: String,
    /// The last event id and the reconnection time the stream gave.
    last_id: String,
    retry: Option<u64>,
    /// Why the stream is broken, once it is.
    broken: Option<StreamError>,
}

/// What the parser shows: how far it is, nothing of what the server said.
impl fmt::Debug for EventParser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventParser")
            .field("line_len", &self.line.len())
            .field("data_len", &self.data.len())
            .field("retry", &self.retry)
            .field("broken", &self.broken)
            .finish_non_exhaustive()
    }
}

impl EventParser {
    /// A parser at the start of a stream.
    pub fn new() -> EventParser {
        EventParser::default()
    }

    /// Read the next octets of the stream: the events they end, in order. Once the stream has passed a
    /// limit, this and every later call is that error, and the events of the chunk that passed it are
    /// dropped with the stream.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Event>, StreamError> {
        if let Some(error) = self.broken {
            return Err(error);
        }
        let mut events = Vec::new();
        for &octet in chunk {
            let ended = match octet {
                b'\n' if self.after_cr => {
                    self.after_cr = false;
                    continue;
                }
                b'\r' | b'\n' => {
                    self.after_cr = octet == b'\r';
                    self.line_ended(&mut events)
                }
                _ => {
                    self.after_cr = false;
                    if self.line.len() >= MAX_LINE {
                        Err(StreamError::LineTooLong)
                    } else {
                        self.line.push(octet);
                        Ok(())
                    }
                }
            };
            if let Err(error) = ended {
                self.broken = Some(error);
                self.line = Vec::new();
                self.data = String::new();
                return Err(error);
            }
        }
        Ok(events)
    }

    /// The last event id the stream gave (empty when none).
    pub fn last_event_id(&self) -> &str {
        &self.last_id
    }

    /// The reconnection time the stream asked for, in milliseconds, at most [`MAX_RETRY_MS`].
    pub fn reconnection_ms(&self) -> Option<u64> {
        self.retry
    }

    fn line_ended(&mut self, events: &mut Vec<Event>) -> Result<(), StreamError> {
        let octets = std::mem::take(&mut self.line);
        let text = String::from_utf8_lossy(&octets);
        let mut line: &str = &text;
        if !self.begun {
            self.begun = true;
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            self.dispatch(events);
            return Ok(());
        }
        if line.starts_with(':') {
            return Ok(());
        }
        let (name, value) = match line.split_once(':') {
            Some((name, value)) => (name, value.strip_prefix(' ').unwrap_or(value)),
            None => (line, ""),
        };
        match name {
            "event" => value.clone_into(&mut self.kind),
            "data" => {
                if self.data.len().saturating_add(value.len()).saturating_add(1) > MAX_DATA {
                    return Err(StreamError::EventTooLarge);
                }
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => value.clone_into(&mut self.last_id),
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                // (Digits beyond what a u64 holds are more than the most anyway.)
                self.retry = Some(value.parse::<u64>().unwrap_or(u64::MAX).min(MAX_RETRY_MS));
            }
            _ => {}
        }
        Ok(())
    }

    fn dispatch(&mut self, events: &mut Vec<Event>) {
        let kind = std::mem::take(&mut self.kind);
        if self.data.is_empty() {
            return;
        }
        let mut data = std::mem::take(&mut self.data);
        if data.ends_with('\n') {
            data.pop();
        }
        events.push(Event { kind: if kind.is_empty() { "message".to_owned() } else { kind }, data });
    }
}

#[cfg(test)]
#[path = "events_tests.rs"]
mod tests;
