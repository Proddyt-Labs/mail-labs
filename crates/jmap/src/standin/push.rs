// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in's event source (RFC 8620 §7.3): `GET /jmap/eventsource/?types=…&closeafter=…&ping=…`, the
//! address its session names in `eventSourceUrl` (unless a test takes it away, [`Data::event_source`]).
//!
//! - **Who.** The credentials it lets in elsewhere, in the `Authorization` field (401 otherwise); a token
//!   due to expire ([`Data::drop_token_after`] at 0) is gone for a stream as for a request to the API.
//! - **What.** `types` is `*` or type names joined with commas (none of them empty), `closeafter` is `state` or `no`, `ping` is
//!   digits (400 otherwise). The answer is `200` and `text/event-stream`: a comment, then a `state` event for
//!   each change it has made since the last stream was read, with the types asked for (the others are
//!   passed over, and a change with none of them is no event), and a `ping` with the interval it uses (the
//!   one asked for, held to between 1 and 300 seconds) when one was asked for. With `closeafter=state` it
//!   ends after the first `state` event, with no ping.
//! - **And then.** It has no clock and no connection to keep: what it has to say is said, and the stream
//!   ends there, as a stream does that drops. A client reads that as it reads a dropped stream, and opens
//!   it again.
//! - **Which changes.** Each change of its mail is a change of `Email`, `Mailbox` and `Thread`, and mail
//!   delivered ([`Data::deliver`]) one of `EmailDelivery` too, at the state the session then says; a test
//!   adds others ([`Data::announce`]). The last [`MAX_PENDING`] are kept until a stream reads them.
//! - **Trouble on demand.** [`Data::refuse_next_stream`] answers the next streams with a status and a
//!   `Retry-After`; [`Data::refuse_event_source`] turns every stream down (401) while the session and the
//!   API let the same credentials in. [`Data::streams`] has the query of every stream it was asked to open.

use std::collections::BTreeMap;

use mailcraft_jmap_types::StateChange;

use super::{ACCOUNT, Data, MAX_SEEN, problem};

/// The path of the event source.
pub(super) const EVENT_SOURCE_PATH: &str = "/jmap/eventsource/";
/// The template the session names.
pub(super) const EVENT_SOURCE_URL: &str = "/jmap/eventsource/?types={types}&closeafter={closeafter}&ping={ping}";
/// Most changes kept for the next stream.
pub const MAX_PENDING: usize = 1_000;
/// The longest ping interval it uses, in seconds.
const MAX_PING: u64 = 300;

impl Data {
    /// A change of `types` (`AddressBook`, `ContactCard`…) of the account `account`, at the state the
    /// session says now, for the next stream to tell.
    pub fn announce(&mut self, account: &str, types: &[&str]) {
        let state = self.state();
        if self.pending.len() >= MAX_PENDING {
            self.pending.pop_front();
        }
        self.pending.push_back((account.to_owned(), types.iter().map(|name| (name.to_string(), state.clone())).collect()));
    }

    /// The account's mail changed: as [`Data::announce`] says, with `delivered` for new mail.
    pub(super) fn mail_changed(&mut self, delivered: bool) {
        let types: &[&str] = if delivered { &["Email", "EmailDelivery", "Mailbox", "Thread"] } else { &["Email", "Mailbox", "Thread"] };
        self.announce(ACCOUNT, types);
    }

    /// `GET` of the event source with `query`: the status and the body.
    pub(super) fn event_source(&mut self, fields: &[(&str, &str)], query: &str) -> (u16, Vec<u8>) {
        let refused = |status: u16, detail: &str| (status, serde_json::to_vec(&problem(status, "about:blank", detail)).unwrap_or_default());
        // A token due to expire is gone for a stream as it is for a request to the API.
        if self.drop_token_after == Some(0) {
            (self.token, self.drop_token_after) = (None, None);
        }
        if !self.authorized(fields) || self.refuse_event_source {
            return refused(401, "the credentials were refused");
        }
        if let Some((status, retry_after)) = self.refuse_next_stream.pop_front() {
            self.retry_after = retry_after;
            return refused(status, "the server can't take this stream just now");
        }
        let mut asked: BTreeMap<&str, String> = BTreeMap::new();
        for pair in query.split('&') {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let Ok(value) = crate::percent::decode(value) else { return refused(400, "a value of the address isn't percent-encoded") };
            asked.insert(name, value);
        }
        let (Some(types), Some(closeafter), Some(ping)) = (asked.get("types"), asked.get("closeafter"), asked.get("ping")) else {
            return refused(400, "an event source is asked for with types, closeafter and ping");
        };
        let close_after_state = match closeafter.as_str() {
            "state" => true,
            "no" => false,
            _ => return refused(400, "closeafter is state or no"),
        };
        if types.split(',').any(str::is_empty) {
            return refused(400, "types is * or type names joined with commas");
        }
        let Some(ping) = Some(ping).filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).map(|p| p.parse::<u64>().unwrap_or(u64::MAX))
        else {
            return refused(400, "ping is a number of seconds");
        };
        if self.streams.len() < MAX_SEEN {
            self.streams.push(query.to_owned());
        }
        let wanted: Vec<&str> = types.split(',').collect();
        let wants = |name: &str| wanted.contains(&"*") || wanted.contains(&name);
        let mut body = String::from(": the stand-in's event stream\n\n");
        while let Some((account, changed)) = self.pending.pop_front() {
            let changed: BTreeMap<String, String> = changed.into_iter().filter(|(name, _)| wants(name)).collect();
            if changed.is_empty() {
                continue;
            }
            let change = StateChange { kind: "StateChange".into(), changed: BTreeMap::from([(account, changed)]) };
            body.push_str("event: state\ndata: ");
            body.push_str(&serde_json::to_string(&change).unwrap_or_default());
            body.push_str("\n\n");
            if close_after_state {
                return (200, body.into_bytes());
            }
        }
        if ping > 0 {
            body.push_str(&format!("event: ping\ndata: {{\"interval\": {}}}\n\n", ping.clamp(1, MAX_PING)));
        }
        (200, body.into_bytes())
    }
}

#[cfg(test)]
#[path = "push_tests.rs"]
mod tests;
