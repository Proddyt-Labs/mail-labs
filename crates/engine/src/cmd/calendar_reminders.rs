// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dismiss and Snooze of an event's reminder, told to the server that keeps the event (#2860).
//!
//! The reminders window keeps what was dismissed and put off on this computer. A Microsoft 365
//! account's server keeps a reminder's state with its event, and Outlook on every device shows
//! the reminders the server says are due: one dismissed here only comes up again there.
//! `calendar.dismissReminder` and `calendar.snoozeReminder` note the owner's action for the
//! server ([`Mailbox::reminder_actions`]); the calendar's next job carries it up with the
//! calendar's changes ([`upload`]), and what the server made of it is taken in with theirs
//! ([`take_in`]).
//!
//! Nothing of the event changes, here or there, and it is no step of the history: a reminder
//! dismissed here stays dismissed here whatever the server says, and an action the server won't
//! take is given up without a word (the window has already done what the owner asked).
//!
//! Only the owner does either: an agent never dismisses or snoozes a reminder for the owner, as
//! for a message's follow-up reminder (#948).
//!
//! [`Mailbox::reminder_actions`]: mailcraft_model::Mailbox::reminder_actions

use mailcraft_model::remote::{EventResult, OPENED_PREFIX, at_address, clean_key};
use mailcraft_model::remote_reminders::{MAX_REMINDER_ACTIONS, MAX_REMINDER_OPS, ReminderAction, ReminderDo, ReminderOutcome};
use mailcraft_model::{Account, Id};
use mailcraft_time::{DateTime, Timestamp};
use serde_json::{Value, json};

use super::{bad, remote};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Most reminders one command names (as many as the window shows).
pub const MAX_NAMED: usize = 100;
/// The longest a reminder is put off (minutes): a week, as the window offers.
pub const MAX_SNOOZE_MINUTES: u64 = 10_080;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("calendar.dismissReminder", "Dismiss Reminder on the Server", "Reminders", dismiss)
            .params(r#"{"event": number, "occurrence"?: "YYYY-MM-DDTHH:MM" (when the occurrence starts, on this computer's clock; required for a series)} or {"reminders": [{"event": number, "occurrence"?: "YYYY-MM-DDTHH:MM"}]} (100 at most) — tells the server that keeps the event that the owner dismissed its reminder (#2860), so that Outlook on the owner's other devices doesn't raise it again: for the events of a Microsoft account's own calendars. The reminders window runs it with its own Dismiss, which hides the reminder on this computer. Noted at once, kept in the mailbox file until it is sent, and sent with the calendar's next changes; nothing of the event changes, and it isn't an undo step. An event that no such server keeps (one kept on this computer only, or not sent yet, a shared or an opened calendar's, an Exchange server account's) is refused when named alone and left out of a list. Answers {"noted": number, "skipped": number, "waiting": number (actions of every account that wait for their server)}. The owner's alone: never an agent's."#)
            .pure(),
        CommandSpec::new("calendar.snoozeReminder", "Snooze Reminder on the Server", "Reminders", snooze)
            .params(r#"{"minutes": number (1 to 10080), "event": number, "occurrence"?: "YYYY-MM-DDTHH:MM"} or {"minutes", "reminders": [{"event", "occurrence"?}]} — tells the server that keeps the event that the owner put its reminder off for `minutes` (#2860), so that Outlook on the owner's other devices raises it again then and not before; as `calendar.dismissReminder` in everything else. A Snooze that couldn't be sent before its time came is given up. Answers {"noted", "skipped", "waiting"}. The owner's alone: never an agent's."#)
            .pure(),
    ]
}

fn dismiss(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["event", "occurrence", "reminders"])?;
    note_all(s, v, ReminderDo::Dismiss, 0)
}

fn snooze(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["event", "occurrence", "reminders", "minutes"])?;
    let minutes = match v.get("minutes").and_then(Value::as_u64) {
        Some(minutes) if (1..=MAX_SNOOZE_MINUTES).contains(&minutes) => minutes,
        _ => return Err(bad("`minutes` is 1 to 10080")),
    };
    note_all(s, v, ReminderDo::Snooze, minutes)
}

/// The reminders the params name: their events and the occurrences' starts, and whether one was
/// named alone (`event`) rather than in a list (`reminders`).
fn named(v: &Value) -> Result<(bool, Vec<(Id, Option<DateTime>)>), CmdError> {
    let one = |v: &Value| -> Result<(Id, Option<DateTime>), CmdError> { Ok((p::req_id(v, "event")?, p::datetime(v, "occurrence")?)) };
    match v.get("reminders") {
        None | Some(Value::Null) => Ok((true, vec![one(v)?])),
        Some(_) if v.get("event").is_some() => Err(bad("name one reminder (`event`) or a list of them (`reminders`), not both")),
        Some(Value::Array(list)) if list.len() <= MAX_NAMED => Ok((false, list.iter().map(one).collect::<Result<_, _>>()?)),
        Some(Value::Array(_)) => Err(bad("`reminders` lists 100 at most")),
        Some(_) => Err(bad("`reminders` is a list of {\"event\": number, \"occurrence\"?: \"YYYY-MM-DDTHH:MM\"}")),
    }
}

/// Note `what` for each reminder the params name.
fn note_all(s: &mut Session, v: &Value, what: ReminderDo, minutes: u64) -> CmdResult {
    let (alone, named) = named(v)?;
    let now = s.now();
    let until = match what {
        ReminderDo::Dismiss => 0,
        ReminderDo::Snooze => now.saturating_add(i64::try_from(minutes.min(MAX_SNOOZE_MINUTES)).unwrap_or(0).saturating_mul(60)),
    };
    let mut actions: Vec<ReminderAction> = Vec::new();
    let mut skipped = 0usize;
    for (event, start) in named {
        match action_for(s, event, start) {
            Ok(mut action) => {
                (action.action, action.until) = (what, until);
                action.tidy();
                if !action.names_one() {
                    skipped += 1;
                    continue;
                }
                // The same reminder twice in one list: once.
                actions.retain(|other| !other.same_reminder(&action));
                actions.push(action);
            }
            Err(e) if alone => return Err(e),
            Err(_) => skipped += 1,
        }
    }
    let noted = actions.len();
    if noted > 0 {
        note(s, actions);
    }
    Ok(json!({"noted": noted, "skipped": skipped, "waiting": s.mailbox.reminder_actions.len()}))
}

/// Whether the server that keeps `event` is told of its reminder's Dismiss and Snooze: an event
/// of a Microsoft account's own calendar that the server has. For the window, to know which
/// reminders to name.
pub fn told_to_server(s: &Session, event: Id) -> bool {
    let Some(e) = s.mailbox.event(event) else { return false };
    let Some(account) = s.mailbox.account(e.origin.account).filter(|a| a.reminders_in_graph()) else { return false };
    // (Not a calendar server's, #209, whose events an account that signs in with Microsoft may
    // have too: Microsoft's server doesn't keep them.)
    let own = s.mailbox.calendar(e.calendar).is_some_and(|calendar| {
        calendar.origin.account == account.id
            && !calendar.origin.id.starts_with(OPENED_PREFIX)
            && !remote::from_dav(&s.mailbox, calendar)
            && remote::is_own_calendar(&s.mailbox, calendar)
    });
    own && !clean_key(&e.origin.id).is_empty() && !at_address(&e.origin.id)
}

/// What the server is to be told of the reminder of `event`'s occurrence that starts at `start`
/// on this computer's clock (any for an event that happens once); `Err` with why it isn't told.
fn action_for(s: &Session, event: Id, start: Option<DateTime>) -> Result<ReminderAction, CmdError> {
    let e = s.mailbox.event(event).ok_or_else(|| failed!("no event with id {event}", event))?;
    if !told_to_server(s, event) {
        return Err(failed!("The reminders of this event are kept on this computer only: its server isn't told when one is dismissed or snoozed."));
    }
    let (account, id, now) = (e.origin.account, clean_key(&e.origin.id), s.now());
    if e.recurrence.is_none() {
        // An event that happens once, or an occurrence the server named for itself.
        if start.is_some_and(|start| start != e.start) {
            return Err(failed!("The event doesn't start then."));
        }
        // (That occurrence is known by its series too: a snooze of it that still waits from before
        // it had a name gives way to what is done with it now.)
        let here = remote::offset_of(s);
        let begins = if e.all_day { remote::occurrence_instant(e, e.start.date, &here) } else { e.instants(&here).0 };
        let master = s.mailbox.events.values().find(|m| m.origin.account == account && m.origin.id == e.origin.series && m.recurrence.is_some());
        let (series, occurrence) = match (master, e.origin.occurrence) {
            (Some(master), Some(day)) => (clean_key(&master.origin.id), remote::occurrence_instant(master, day, &here)),
            // The series isn't kept here as one any more (its rule can't be said here): the
            // occurrence that something still waits for, when that is at this very time. (One
            // that was moved is at another: no two of a series are ever at the same.)
            _ => {
                let series = clean_key(&e.origin.series);
                let waits = |old: &&ReminderAction| old.account == account && old.of_occurrence() && old.series == series && old.occurrence == begins;
                s.mailbox.reminder_actions.iter().find(waits).map(|old| (old.series.clone(), old.occurrence)).unwrap_or_default()
            }
        };
        return Ok(ReminderAction { account, remote: id, series, occurrence, start: begins, at: now, ..Default::default() });
    }
    // One occurrence of a series: named by the series and when the series has it.
    let start = start.ok_or_else(|| bad("say which occurrence of the series (`occurrence`)"))?;
    let here = remote::offset_of(s);
    let occurrence = e
        .occurrences_in(start.date.add_days(-1), start.date.add_days(2), &here)
        .into_iter()
        .find(|o| o.start == start)
        .ok_or_else(|| failed!("The series has no occurrence that starts then."))?;
    let begins = remote::occurrence_instant(e, occurrence.day, &here);
    Ok(ReminderAction { account, series: id, occurrence: begins, start: begins, at: now, ..Default::default() })
}

/// Note `actions`: each takes the place of what was noted before about the same reminder, and
/// the oldest give way past [`MAX_REMINDER_ACTIONS`].
fn note(s: &mut Session, actions: Vec<ReminderAction>) {
    let now = s.now();
    let list = &mut s.mailbox.reminder_actions;
    list.retain(|old| !old.stale(now) && !actions.iter().any(|new| new.same_reminder(old)));
    list.extend(actions);
    let extra = list.len().saturating_sub(MAX_REMINDER_ACTIONS);
    list.drain(..extra);
    s.mailbox_changed();
}

/// Whether `action` of `account` is one to send at all (now or later).
fn to_send(account: &Account, action: &ReminderAction, now: Timestamp) -> bool {
    // (Never an address: that is a calendar server's event, which no file should have put here.)
    action.account == account.id && action.names_one() && !action.stale(now) && !at_address(&action.remote) && !at_address(&action.series)
}

/// How many reminder actions of `account` wait, how many may go now, and when the next of those
/// held back after a failure may (Unix seconds).
pub(crate) fn waiting(s: &Session, account: Id) -> (usize, usize, Option<Timestamp>) {
    let Some(owner) = s.mailbox.account(account).filter(|a| a.reminders_in_graph() && !s.mailbox.from_file.mail) else { return (0, 0, None) };
    let now = s.now();
    let (mut total, mut due, mut next) = (0usize, 0usize, None::<Timestamp>);
    for action in s.mailbox.reminder_actions.iter().filter(|action| to_send(owner, action, now)) {
        total += 1;
        if action.retry_at <= now {
            due += 1;
        } else {
            next = Some(next.map_or(action.retry_at, |next| next.min(action.retry_at)));
        }
    }
    (total, due, next)
}

/// The reminder actions of `account` that go up now, oldest first, [`MAX_REMINDER_OPS`] at most.
pub(crate) fn upload(s: &Session, account: Id) -> Vec<ReminderAction> {
    let Some(owner) = s.mailbox.account(account).filter(|a| a.reminders_in_graph() && !s.mailbox.from_file.mail) else { return Vec::new() };
    let now = s.now();
    s.mailbox.reminder_actions.iter().filter(|action| to_send(owner, action, now) && action.retry_at <= now).take(MAX_REMINDER_OPS).cloned().collect()
}

/// What became of the reminder actions an upload carried ([`take_in`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemindersTaken {
    /// Told: the server took it, or no longer has the event, or not at that time (nothing to tell).
    pub told: usize,
    /// Given up: the server won't take it, or it was tried too often, or has nothing left to say.
    pub given_up: usize,
    /// To be tried again.
    pub failed: usize,
}

impl RemindersTaken {
    pub fn json(&self) -> Value {
        json!({"told": self.told, "givenUp": self.given_up, "failed": self.failed})
    }
}

/// Take in what `account`'s server made of the reminder actions an upload carried. An answer about
/// an action that isn't noted any more (the owner did something else with that reminder since)
/// changes nothing: what was noted since goes next. Whether anything changed is for the caller to
/// see in the mailbox.
pub(crate) fn take_in(s: &mut Session, account: Id, outcomes: &[ReminderOutcome]) -> RemindersTaken {
    let now = s.now();
    let mut taken = RemindersTaken::default();
    let list = &mut s.mailbox.reminder_actions;
    for outcome in outcomes.iter().take(MAX_REMINDER_OPS) {
        let mut outcome = outcome.clone();
        outcome.tidy();
        let Some(at) = list.iter().position(|action| action.account == account && action.same_action(&outcome.action)) else { continue };
        match outcome.result {
            EventResult::Done | EventResult::Gone => {
                list.remove(at);
                taken.told += 1;
            }
            EventResult::Refused | EventResult::Denied => {
                list.remove(at);
                taken.given_up += 1;
                log::info!("calendar: a reminder's {:?} wasn't taken by the server ({}), and is given up", outcome.action.action, outcome.error);
            }
            EventResult::Failed => {
                let Some(action) = list.get_mut(at) else { continue };
                action.failures = action.failures.saturating_add(1);
                action.retry_at = now.saturating_add(remote::wait_after(action.failures, outcome.retry_after));
                action.error.clone_from(&outcome.error);
                // (Tried too often, it goes below, and isn't one to be tried again.)
                taken.failed += usize::from(!action.stale(now));
            }
        }
    }
    // What has nothing left to say goes: a Snooze whose time came, what was tried too often.
    let before = list.len();
    list.retain(|action| !(action.account == account && action.stale(now)));
    taken.given_up = taken.given_up.saturating_add(before.saturating_sub(list.len()));
    taken
}

#[cfg(test)]
#[path = "calendar_reminders_tests.rs"]
mod tests;
