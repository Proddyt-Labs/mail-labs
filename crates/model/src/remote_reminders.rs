// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's Dismiss and Snooze of an event's reminder, for the server that keeps the event
//! (#2860), as plain data like [`crate::remote`]. Microsoft 365 keeps a reminder's state with its
//! event, and Outlook on every device shows the reminders the server says are due: a reminder
//! dismissed here and not there would come up again in Outlook.
//!
//! What the owner does in the reminders window is noted ([`crate::Mailbox::reminder_actions`]),
//! goes up with the account's calendar changes ([`crate::remote::EventsUpload::reminders`]), and
//! comes back answered ([`crate::remote::EventsUploaded::reminders`]). Unlike a change to an
//! event, nothing of the event changes, here or there: whatever the server says, the reminder
//! stays dismissed (or put off) here, and nothing is put back.
//!
//! All of it is hostile: it comes from a mailbox file, or from a host's answer.
//! [`ReminderAction::tidy`] cuts it to size before any of it is kept or sent.

use mailcraft_time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::Id;
use crate::remote::{EventResult, key, line};

/// Most reminder actions that wait for their servers at once, every account's together: the
/// oldest give way.
pub const MAX_REMINDER_ACTIONS: usize = 200;
/// Most reminder actions one upload carries; the rest go with the next.
pub const MAX_REMINDER_OPS: usize = 50;
/// How many failures in a row an action is tried after. A reminder is about a moment: one that
/// couldn't be told for that long has nothing left to say.
pub const MAX_REMINDER_TRIES: u32 = 8;
/// How long an action waits for its server at most (seconds): two weeks.
pub const MAX_REMINDER_AGE: Timestamp = 14 * 86_400;
/// The longest a reminder is put off (seconds): a week, as the window offers.
pub const MAX_SNOOZE: Timestamp = 7 * 86_400;
/// Longest text kept of why a server didn't take an action.
const MAX_WHY: usize = 300;

/// What the owner did with a reminder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReminderDo {
    /// Dismiss: the reminder of this occurrence doesn't come up again.
    #[default]
    Dismiss,
    /// Snooze: it comes up again at [`ReminderAction::until`].
    Snooze,
}

/// A reminder the owner dismissed or snoozed here, waiting to be told to its server.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReminderAction {
    pub account: Id,
    pub action: ReminderDo,
    /// What the server calls the event: one that happens once, or an occurrence of a series that
    /// the server named for itself (one that was changed on its own).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub remote: String,
    /// For an occurrence of a series that has no name of its own here: what the server calls the
    /// series, and when the series has the occurrence (Unix seconds; for a whole day, midnight UTC
    /// of its day), as [`crate::remote::EventOp::series`] says it. Whoever carries the action out
    /// asks the server for the occurrence first. An occurrence that has a name of its own says
    /// both when it can: what was noted before it had one is about the same reminder.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub series: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub occurrence: Timestamp,
    /// When what the reminder was for started, as the owner saw it (Unix seconds; for a whole day,
    /// midnight UTC of its day; 0: not said). At another time it has another reminder, which the
    /// owner hasn't answered: whoever carries the action out asks the server for the start first,
    /// and leaves one that was moved alone.
    #[serde(skip_serializing_if = "is_zero")]
    pub start: Timestamp,
    /// For a Snooze: when the reminder comes up again (Unix seconds, UTC).
    #[serde(skip_serializing_if = "is_zero")]
    pub until: Timestamp,
    /// When the owner did it (Unix seconds).
    #[serde(skip_serializing_if = "is_zero")]
    pub at: Timestamp,
    /// Failures in a row, and when it may be tried again (Unix seconds; 0: at once).
    #[serde(skip_serializing_if = "is_zero_count")]
    pub failures: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub retry_at: Timestamp,
    /// Why it couldn't be done the last time, in words for the owner; never anything that was sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

fn is_zero(t: &Timestamp) -> bool {
    *t == 0
}

fn is_zero_count(n: &u32) -> bool {
    *n == 0
}

fn is_no_status(status: &u16) -> bool {
    *status == 0
}

impl ReminderAction {
    /// It is about one occurrence of a series, known by its series and its time only.
    pub fn of_occurrence(&self) -> bool {
        self.remote.is_empty() && !self.series.is_empty()
    }

    /// Whether it says which reminder it is about: an event by name, or an occurrence by its
    /// series and its time.
    pub fn names_one(&self) -> bool {
        !self.remote.is_empty() || (!self.series.is_empty() && self.occurrence != 0)
    }

    /// Whether `other` is about the same reminder: the same event, or the same occurrence of the
    /// same series, of the same account. (Whatever was done with it, and whether or not the server
    /// had named the occurrence for itself yet when it was.)
    pub fn same_reminder(&self, other: &ReminderAction) -> bool {
        let event = !self.remote.is_empty() && self.remote == other.remote;
        let occurrence = !self.series.is_empty() && self.occurrence != 0 && self.series == other.series && self.occurrence == other.occurrence;
        self.account == other.account && (event || occurrence)
    }

    /// Whether it is the very action `other` is: the same reminder, for the same start, the same
    /// thing done with it.
    pub fn same_action(&self, other: &ReminderAction) -> bool {
        self.same_reminder(other) && self.action == other.action && self.until == other.until && self.start == other.start
    }

    /// Whether there is no point in telling it any more at `now`: a Snooze whose time came, or an
    /// action older than [`MAX_REMINDER_AGE`], or tried [`MAX_REMINDER_TRIES`] times.
    pub fn stale(&self, now: Timestamp) -> bool {
        (self.action == ReminderDo::Snooze && self.until <= now)
            || self.at.saturating_add(MAX_REMINDER_AGE) < now
            || self.failures >= MAX_REMINDER_TRIES
    }

    /// Cut to size, as everything from outside is: an id that can't be one is none, a Dismiss has
    /// no time to come again, a Snooze is a week at most from when it was done.
    pub fn tidy(&mut self) {
        self.remote = key(&self.remote);
        self.series = key(&self.series);
        if self.remote.is_empty() && self.series.is_empty() {
            self.occurrence = 0;
        }
        self.until = match self.action {
            ReminderDo::Dismiss => 0,
            ReminderDo::Snooze => self.until.clamp(0, self.at.max(0).saturating_add(MAX_SNOOZE)),
        };
        self.error = line(&self.error, MAX_WHY);
    }
}

/// `actions` as a mailbox file has them, cut to size ([`ReminderAction::tidy`]): what comes back
/// from a server is matched to them as they are sent. One that names no reminder goes, and past
/// [`MAX_REMINDER_ACTIONS`] the oldest do. Answers whether anything changed.
pub(crate) fn repair(actions: &mut Vec<ReminderAction>) -> bool {
    let was = actions.clone();
    actions.iter_mut().for_each(ReminderAction::tidy);
    actions.retain(ReminderAction::names_one);
    let over = actions.len().saturating_sub(MAX_REMINDER_ACTIONS);
    actions.drain(..over);
    *actions != was
}

/// What became of one [`ReminderAction`], with the action itself: the mailbox may have moved on
/// since it was sent (the owner did something else with the same reminder).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReminderOutcome {
    pub action: ReminderAction,
    /// Done; Gone (the server no longer has the event or the occurrence, or has it at another time
    /// than [`ReminderAction::start`]); Refused or Denied (for
    /// good: asking again would not help, or the sign-in may not); Failed (to be tried again).
    pub result: EventResult,
    /// The status of the server's answer; 0 when there was none.
    #[serde(skip_serializing_if = "is_no_status")]
    pub status: u16,
    /// Why not, in words for the owner; never anything that was sent.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    /// How many seconds the server asked to be left alone, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<u32>,
}

impl ReminderOutcome {
    /// Cut to size, as everything from outside is.
    pub fn tidy(&mut self) {
        self.action.tidy();
        self.error = line(&self.error, MAX_WHY);
    }
}

#[cfg(test)]
#[path = "remote_reminders_tests.rs"]
mod tests;
