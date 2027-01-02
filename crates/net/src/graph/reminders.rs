// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dismiss and Snooze of an event's reminder on Microsoft's server (#2860): `POST
//! /me/events/{id}/dismissReminder`, and `/snoozeReminder` with the time the reminder comes up
//! again (`newReminderTime`), as the Graph v1.0 reference has them. Outlook on every device shows
//! the reminders the server says are due, so one dismissed here is dismissed there.
//!
//! An occurrence of a series that has no name of its own here is asked for first, as for a change
//! to one ([`Graph::occurrence`]), and the action is taken on it, never on the series: the next
//! occurrence's reminder is left alone. An event is asked when it starts first: one moved since the
//! owner answered its reminder has another, which is left alone too. Nothing else of the event is
//! read, nothing is changed, and nothing of it is in an outcome or a log line.

use mailcraft_model::remote::EventResult;
use mailcraft_model::remote_reminders::{ReminderAction, ReminderDo, ReminderOutcome};
use mailcraft_proto::ProtoError;
use serde_json::json;

use super::{Doing, Found, Graph, MAX_WRITTEN, WRITE_TIMEOUT, climbs, date_time};
use crate::NetError;
use crate::http;

/// What became of one action.
pub(super) enum Reminded {
    /// What the server said, and whether the rest of the upload is better left for later (Graph
    /// is busy, or can't be reached).
    Outcome(Box<ReminderOutcome>, bool),
    /// Graph didn't take the token: nothing more goes with it.
    TokenRefused,
}

impl Graph<'_> {
    /// Tell Graph what the owner did with one reminder:
    /// - 2xx: [`EventResult::Done`].
    /// - 404 or 410: [`EventResult::Gone`], the server no longer has the event (or the series that
    ///   occurrence); so is one that is at another time than the reminder was for.
    /// - 403: [`EventResult::Denied`], the sign-in may not change the calendar.
    /// - 429, 503, 504, no connection: [`EventResult::Failed`], and the rest waits; any other 5xx:
    ///   [`EventResult::Failed`].
    /// - any other refusal (400…): [`EventResult::Refused`], for good.
    /// - 401: [`Reminded::TokenRefused`].
    pub(super) fn remind(&self, action: &ReminderAction) -> Reminded {
        let mut action = action.clone();
        action.tidy();
        let said = |action: ReminderAction, result: EventResult, status: u16, error: String| {
            Box::new(ReminderOutcome { action, result, status, error, retry_after: None })
        };
        if !action.names_one() {
            return Reminded::Outcome(said(action, EventResult::Refused, 0, "the reminder doesn't say which event it is about".into()), false);
        }
        if climbs(&action.remote) || climbs(&action.series) {
            return Reminded::Outcome(said(action, EventResult::Refused, 0, "that isn't an event the server could have".into()), false);
        }
        // (The account's own calendars alone: an event of any of them is at `/me/events/{id}`.)
        let events = self.mail_path("/events");
        let found = if action.of_occurrence() {
            self.occurrence(&events, &action.series, action.occurrence)
        } else if action.start != 0 {
            self.found(&events, &action.remote)
        } else {
            Ok(Some(Found { id: action.remote.clone(), ..Default::default() }))
        };
        let id = match found {
            // Moved since: what the owner answered was the reminder of another time, and the one it
            // has now is still to come (an action may have waited for days).
            Ok(Some(found)) if found.moved(action.start) => {
                return Reminded::Outcome(said(action, EventResult::Gone, 0, "the event is at another time now".into()), false);
            }
            Ok(Some(found)) => found.id,
            Ok(None) => return Reminded::Outcome(said(action, EventResult::Gone, 0, "the server no longer has the event".into()), false),
            Err(e) if e.error.is_refused_sign_in() => return Reminded::TokenRefused,
            Err(e) => {
                let (result, stop) = e.makes();
                let mut outcome = said(action, result, e.status, e.error.to_string());
                if let NetError::Busy { retry_after, .. } = e.error {
                    outcome.retry_after = retry_after;
                }
                return Reminded::Outcome(outcome, stop);
            }
        };
        let (verb, body) = match action.action {
            ReminderDo::Dismiss => ("dismissReminder", None),
            ReminderDo::Snooze => ("snoozeReminder", Some(json!({"newReminderTime": date_time(action.until, false, "")}).to_string())),
        };
        let url = self.url(&format!("{events}/{}/{verb}", http::encode(&id)));
        let headers: &[(&str, &str)] = if body.is_some() { &[("Content-Type", "application/json")] } else { &[] };
        let reply = match self.ask(&url, "POST", headers, body.as_deref(), WRITE_TIMEOUT, MAX_WRITTEN) {
            Ok(reply) => reply,
            // Whether it went is not known: told again later, which is the same thing twice.
            Err(e) => return Reminded::Outcome(said(action, EventResult::Failed, 0, e.to_string()), true),
        };
        let (result, stop) = match reply.status {
            401 => return Reminded::TokenRefused,
            200..=299 => return Reminded::Outcome(said(action, EventResult::Done, reply.status, String::new()), false),
            404 | 410 => (EventResult::Gone, false),
            403 => (EventResult::Denied, false),
            429 | 503 | 504 => (EventResult::Failed, true),
            500..=599 => (EventResult::Failed, false),
            _ => (EventResult::Refused, false),
        };
        let error = self.refusal(Doing::Writing, &reply, &format!("{id} {} {}", action.remote, action.series));
        // In Graph's own words where it has any.
        let words = match &error {
            NetError::Proto(ProtoError::Rejected(words)) => words.to_string(),
            other => other.to_string(),
        };
        let mut outcome = said(action, result, reply.status, words);
        if let NetError::Busy { retry_after, .. } = error {
            outcome.retry_after = retry_after;
        }
        Reminded::Outcome(outcome, stop)
    }
}
