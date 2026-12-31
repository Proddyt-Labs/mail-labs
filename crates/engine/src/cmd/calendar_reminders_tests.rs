// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Dismiss and Snooze of an event's reminder, told to the server that keeps the event (#2860).
//! The server's side is written out by hand, as `mailcraft-net` brings it from Microsoft Graph;
//! everyone and everything is invented.

use mailcraft_model::remote::{EventResult, EventsDownload, EventsUploaded, RemoteEvent, RemoteEventKind};
use mailcraft_model::remote_reminders::{MAX_REMINDER_ACTIONS, MAX_REMINDER_TRIES, ReminderAction, ReminderDo, ReminderOutcome};
use mailcraft_model::{Freq, Id, Mailbox, Recurrence};
use mailcraft_time::{Date, DateTime, Timestamp, Weekday};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::remote::{apply_event_outcomes, apply_events, event_upload, events_waiting};

/// A zone four hours behind UTC.
const OFFSET: i32 = -240;

/// An instant, by the clock in UTC.
fn at(month: u8, day: u8, hour: u8, minute: u8) -> Timestamp {
    DateTime::new(Date::new(2026, month, day).unwrap(), hour, minute, 0).unwrap().to_timestamp(0)
}

/// Wednesday 2026-10-14, 08:50 here.
fn now() -> Timestamp {
    at(10, 14, 12, 50)
}

struct Rig {
    s: Session,
    account: Id,
    /// "Budget review", once, at nine here today.
    once: Id,
    /// The stand-up: Monday, Wednesday and Friday at nine here, from Monday the 5th.
    series: Id,
    /// An event of the mailbox's own calendar, which no server keeps.
    local: Id,
}

/// What the server has in October: "Budget review" and the stand-up, whose occurrence of the day
/// `later` was put off by an hour on its own.
fn october(account: Id, later: Option<u8>) -> EventsDownload {
    let event = |id: &str, title: &str, start: Timestamp| RemoteEvent {
        id: id.into(),
        change_key: format!("ck-{id}"),
        title: title.into(),
        start,
        end: start + 1_800,
        reminder_minutes: Some(15),
        ..Default::default()
    };
    let rule = Recurrence { by_day: vec![Weekday::Mon, Weekday::Wed, Weekday::Fri], ..Recurrence::every(Freq::Weekly) };
    let standup = RemoteEvent {
        kind: RemoteEventKind::SeriesMaster,
        recurrence: Some(rule),
        series_day: Date::new(2026, 10, 5),
        ..event("AAMkSeries-1=", "Stand-up", at(10, 5, 13, 0))
    };
    // Its occurrences, each just as the series has it but for the one put off.
    let instances = [5, 7, 9, 12, 14, 16, 19, 21, 23, 26, 28, 30].map(|day| {
        let (kind, hour) = if later == Some(day) { (RemoteEventKind::Exception, 14) } else { (RemoteEventKind::Occurrence, 13) };
        RemoteEvent {
            kind,
            series: "AAMkSeries-1=".into(),
            original: Some(at(10, day, 13, 0)),
            ..event(&format!("AAMkSeries-1-{day}="), "Stand-up", at(10, day, hour, 0))
        }
    });
    EventsDownload {
        account,
        email: "ada@example.org".into(),
        from: at(10, 1, 0, 0),
        to: at(11, 1, 0, 0),
        complete: true,
        events: [event("AAMkOnce-1=", "Budget review", at(10, 14, 13, 0)), standup].into_iter().chain(instances).collect(),
        ..Default::default()
    }
}

fn rig() -> Rig {
    let mut s = Session::at(Mailbox::with_local_account("Ann", "ann@example.org"), now(), OFFSET);
    let local =
        s.run("calendar.new", &json!({"title": "Walk", "start": "2026-10-14T09:00", "end": "2026-10-14T10:00"})).unwrap()["id"].as_u64().unwrap();
    let added = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap();
    let account = added["id"].as_u64().unwrap();
    apply_events(&mut s, &october(account, None)).unwrap();
    let called = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id).unwrap();
    let (once, series) = (called(&s, "AAMkOnce-1="), called(&s, "AAMkSeries-1="));
    // (What made the rig is no step to undo in the tests.)
    s.forget_history();
    Rig { s, account, once, series, local }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The answer of a server that said `result` to every reminder action of the upload.
fn answer(s: &Session, account: Id, result: EventResult) -> EventsUploaded {
    let upload = event_upload(s, account).unwrap();
    let outcome = |action: &ReminderAction| ReminderOutcome { action: action.clone(), result, error: "said no".into(), ..Default::default() };
    EventsUploaded { account, email: "ada@example.org".into(), reminders: upload.reminders.iter().map(outcome).collect(), ..Default::default() }
}

#[test]
fn a_dismissal_is_noted_and_goes_up_with_the_calendars_changes() {
    let Rig { mut s, account, once, .. } = rig();
    s.dirty = false;
    let said = run(&mut s, "calendar.dismissReminder", json!({"event": once, "occurrence": "2026-10-14T09:00"}));
    assert_eq!(said, json!({"noted": 1, "skipped": 0, "waiting": 1}));
    assert!(s.dirty, "kept in the mailbox file");
    assert!(!s.can_undo(), "not a step of the history: nothing of the event changed");
    let want = ReminderAction { account, remote: "AAMkOnce-1=".into(), start: at(10, 14, 13, 0), at: now(), ..Default::default() };
    assert_eq!(s.mailbox.reminder_actions, std::slice::from_ref(&want));
    // The calendar's next job carries it, though no change to an event waits.
    assert_eq!(events_waiting(&s, account).due, 1);
    let upload = s.calendar_changes(account).expect("something to send");
    assert!(upload.ops.is_empty());
    assert_eq!(upload.reminders, [want]);
    // The server took it: nothing waits any more, and nothing else changed.
    let events = s.mailbox.events.clone();
    let applied = {
        let said = answer(&s, account, EventResult::Done);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!((applied.reminders.told, applied.reminders.given_up, applied.reminders.failed), (1, 0, 0));
    assert!(applied.messages.is_empty(), "nothing to tell the owner");
    assert!(s.mailbox.reminder_actions.is_empty());
    assert_eq!(s.mailbox.events, events);
    assert!(s.calendar_changes(account).is_none());
}

#[test]
fn an_occurrence_of_a_series_is_named_by_the_series_and_when_the_series_has_it() {
    let Rig { mut s, account, series, .. } = rig();
    let said = run(&mut s, "calendar.snoozeReminder", json!({"event": series, "occurrence": "2026-10-16T09:00", "minutes": 10}));
    assert_eq!(said["noted"], 1);
    let want = ReminderAction {
        account,
        action: ReminderDo::Snooze,
        series: "AAMkSeries-1=".into(),
        occurrence: at(10, 16, 13, 0),
        start: at(10, 16, 13, 0),
        until: now() + 600,
        at: now(),
        ..Default::default()
    };
    assert_eq!(s.mailbox.reminder_actions, [want]);
    // Which occurrence is said, and it is one the series has.
    for bad in [json!({"event": series, "minutes": 10}), json!({"event": series, "occurrence": "2026-10-15T09:00", "minutes": 10})] {
        assert!(s.run("calendar.snoozeReminder", &bad).is_err(), "{bad}");
    }
    // An event that happens once starts when it starts.
    let once = rig();
    let mut t = once.s;
    assert!(t.run("calendar.dismissReminder", &json!({"event": once.once, "occurrence": "2026-10-14T10:00"})).is_err());
    assert!(t.run("calendar.dismissReminder", &json!({"event": once.once})).is_ok(), "or isn't said at all");
}

#[test]
fn what_no_server_is_told_of_is_refused_alone_and_left_out_of_a_list() {
    let Rig { mut s, once, local, .. } = rig();
    let refused = s.run("calendar.dismissReminder", &json!({"event": local, "occurrence": "2026-10-14T09:00"})).unwrap_err().to_string();
    assert!(refused.contains("kept on this computer only"), "{refused}");
    assert!(s.run("calendar.dismissReminder", &json!({"event": 999_999})).is_err());
    assert!(s.mailbox.reminder_actions.is_empty() && !s.can_undo());
    let list = json!({"reminders": [
        {"event": local, "occurrence": "2026-10-14T09:00"},
        {"event": once, "occurrence": "2026-10-14T09:00"},
        {"event": 999_999},
    ]});
    assert_eq!(run(&mut s, "calendar.dismissReminder", list), json!({"noted": 1, "skipped": 2, "waiting": 1}));
    // Only what the params can mean.
    for bad in [
        json!({"event": once, "reminders": []}),
        json!({"reminders": "all"}),
        json!({"reminders": [{"occurrence": "2026-10-14T09:00"}]}),
        json!({"event": once, "all": true}),
        json!({"reminders": (0..101).map(|_| json!({"event": once})).collect::<Vec<_>>()}),
    ] {
        assert!(s.run("calendar.dismissReminder", &bad).is_err(), "{bad}");
    }
    for minutes in [json!(0), json!(10_081), json!("10"), json!(-5), Value::Null] {
        assert!(s.run("calendar.snoozeReminder", &json!({"event": once, "minutes": minutes})).is_err(), "{minutes}");
    }
}

#[test]
fn a_shared_mailboxs_and_another_kind_of_accounts_reminders_stay_here() {
    let Rig { mut s, account, once, .. } = rig();
    // An account that is no Microsoft one is told nothing.
    s.mailbox.accounts.iter_mut().find(|a| a.id == account).unwrap().oauth = None;
    assert!(!super::told_to_server(&s, once));
    assert!(s.run("calendar.dismissReminder", &json!({"event": once})).is_err());
    // And what waited for it isn't sent.
    s.mailbox.reminder_actions.push(ReminderAction { account, remote: "AAMkOnce-1=".into(), at: now(), ..Default::default() });
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
    assert_eq!(events_waiting(&s, account).total, 0);
}

#[test]
fn the_last_word_about_a_reminder_counts() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 5}));
    // The snooze is on its way when the owner dismisses the reminder.
    let sent = answer(&s, account, EventResult::Done);
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    assert_eq!(s.mailbox.reminder_actions.len(), 1);
    assert_eq!(s.mailbox.reminder_actions[0].action, ReminderDo::Dismiss);
    // The answer to the snooze leaves the dismissal waiting: it goes next.
    let applied = apply_event_outcomes(&mut s, &sent).unwrap();
    assert_eq!(applied.reminders.told, 0);
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 1);
    assert_eq!(event_upload(&s, account).unwrap().reminders[0].action, ReminderDo::Dismiss);
}

#[test]
fn a_failure_waits_longer_each_time_and_a_refusal_is_given_up() {
    let Rig { mut s, account, once, series, .. } = rig();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    let applied = {
        let said = answer(&s, account, EventResult::Failed);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!(applied.reminders.failed, 1);
    let held = s.mailbox.reminder_actions[0].clone();
    assert!(held.failures == 1 && held.retry_at > now() && held.error == "said no", "{held:?}");
    let waiting = events_waiting(&s, account);
    assert_eq!((waiting.total, waiting.due, waiting.next), (1, 0, Some(held.retry_at)));
    assert!(event_upload(&s, account).unwrap().reminders.is_empty(), "held back");
    // Once its time came it goes again; tried too often, it is given up.
    s.clock.now = Some(held.retry_at);
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 1);
    s.mailbox.reminder_actions[0].failures = MAX_REMINDER_TRIES - 1;
    let applied = {
        let said = answer(&s, account, EventResult::Failed);
        apply_event_outcomes(&mut s, &said)
    }
    .unwrap();
    assert_eq!((applied.reminders.given_up, applied.reminders.failed), (1, 0));
    assert!(s.mailbox.reminder_actions.is_empty());
    // Refused, denied: given up at once. Gone: nothing to tell.
    for (result, told) in [(EventResult::Refused, 0), (EventResult::Denied, 0), (EventResult::Gone, 1)] {
        run(&mut s, "calendar.dismissReminder", json!({"event": series, "occurrence": "2026-10-16T09:00"}));
        let applied = {
            let said = answer(&s, account, result);
            apply_event_outcomes(&mut s, &said)
        }
        .unwrap();
        assert_eq!(applied.reminders.told, told, "{result:?}");
        assert!(s.mailbox.reminder_actions.is_empty(), "{result:?}");
        assert!(applied.messages.is_empty(), "{result:?}: the reminder stays dismissed here; nothing to say");
    }
}

#[test]
fn a_snooze_whose_time_came_before_it_could_go_is_not_sent() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 1}));
    assert_eq!(events_waiting(&s, account).due, 1);
    s.clock.now = Some(now() + 61);
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
    assert_eq!(events_waiting(&s, account).total, 0);
    assert!(s.calendar_changes(account).is_none());
    // A dismissal two weeks old has nothing left to say either.
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    s.clock.now = Some(now() + 15 * 86_400);
    assert!(event_upload(&s, account).unwrap().reminders.is_empty());
}

#[test]
fn what_waits_is_capped_and_kept_in_the_mailbox_file_and_goes_with_its_account() {
    let Rig { mut s, account, once, .. } = rig();
    let filler = |n: usize| ReminderAction { account, remote: format!("AAMkOther-{n}="), at: now(), ..Default::default() };
    s.mailbox.reminder_actions = (0..MAX_REMINDER_ACTIONS + 20).map(filler).collect();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    assert_eq!(s.mailbox.reminder_actions.len(), MAX_REMINDER_ACTIONS);
    assert_eq!(s.mailbox.reminder_actions.last().unwrap().remote, "AAMkOnce-1=", "the newest is kept, the oldest give way");
    assert_eq!(event_upload(&s, account).unwrap().reminders.len(), 50, "an upload carries so many");
    // Through a file, as it was; an entry that makes no sense in it is passed over.
    let mut file: Value = serde_json::to_value(&s.mailbox).unwrap();
    let list = file["reminderActions"].as_array_mut().unwrap();
    list.push(json!("not an action"));
    list.push(json!({"account": "x"}));
    let back: Mailbox = serde_json::from_value(file).unwrap();
    assert_eq!(back.reminder_actions, s.mailbox.reminder_actions);
    // An account that goes takes what waited for it along.
    s.mailbox.remove_account(account).unwrap();
    assert!(s.mailbox.reminder_actions.is_empty());
}

/// CodeRabbit on #2863: a Dismiss or a Snooze is no step to undo, so an undo of something else
/// leaves what the server is still to be told as it is now, never as it was at that step.
#[test]
fn an_undo_leaves_what_the_server_is_still_to_be_told() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 5}));
    run(&mut s, "calendar.new", json!({"title": "Tea", "start": "2026-10-14T16:00", "end": "2026-10-14T16:30"}));
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    let waiting = s.mailbox.reminder_actions.clone();
    assert_eq!((waiting.len(), waiting[0].action), (1, ReminderDo::Dismiss));
    let tea = |s: &Session| s.mailbox.events.values().any(|e| e.title == "Tea");
    run(&mut s, "edit.undo", json!({}));
    assert!(!tea(&s));
    assert_eq!(s.mailbox.reminder_actions, waiting, "the dismissal waits, not the snooze it replaced");
    run(&mut s, "edit.redo", json!({}));
    assert!(tea(&s));
    assert_eq!(s.mailbox.reminder_actions, waiting);
    assert_eq!(event_upload(&s, account).unwrap().reminders, waiting);
    // Told since: an undo doesn't bring it back to be told again.
    let said = answer(&s, account, EventResult::Done);
    apply_event_outcomes(&mut s, &said).unwrap();
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.reminder_actions.is_empty());
}

/// CodeRabbit on #2863: an occurrence snoozed while it was known by its series alone, which the
/// server then named for itself, is the same reminder: dismissed since, the snooze is not sent.
#[test]
fn an_occurrence_named_since_is_the_same_reminder() {
    let Rig { mut s, account, series, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": series, "occurrence": "2026-10-16T09:00", "minutes": 60}));
    let snoozed = s.mailbox.reminder_actions[0].clone();
    assert!(snoozed.of_occurrence());
    apply_events(&mut s, &october(account, Some(16))).unwrap();
    let named = s.mailbox.events.values().find(|e| e.origin.id == "AAMkSeries-1-16=").map(|e| e.id).unwrap();
    run(&mut s, "calendar.dismissReminder", json!({"event": named}));
    let [dismissed] = s.mailbox.reminder_actions.as_slice() else { panic!("{:?}", s.mailbox.reminder_actions) };
    assert_eq!((dismissed.action, dismissed.remote.as_str()), (ReminderDo::Dismiss, "AAMkSeries-1-16="));
    assert_eq!((&dismissed.series, dismissed.occurrence), (&snoozed.series, snoozed.occurrence), "known by its series too");
    // It goes by its own name, and its answer is known for its own.
    assert!(!dismissed.of_occurrence());
    let said = answer(&s, account, EventResult::Done);
    assert_eq!(apply_event_outcomes(&mut s, &said).unwrap().reminders.told, 1);
    assert!(s.mailbox.reminder_actions.is_empty());
}

/// CodeRabbit on #2863: the same when the series is no longer kept here as one, since the server
/// gave it a rule that can't be said here: its occurrences are events of their own, and the one
/// snoozed before is known by its time. Another of them, or one that was moved, isn't taken for it.
#[test]
fn an_occurrence_whose_series_is_gone_since_is_the_same_reminder() {
    let without_rule = |account: Id, later: Option<u8>| {
        let mut october = october(account, later);
        october.events.iter_mut().for_each(|event| event.recurrence = None);
        october
    };
    let called = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id).unwrap();
    // (Which occurrence is dismissed, which was moved by an hour, and what waits then.)
    let cases: [(&str, Option<u8>, &[ReminderDo]); 3] = [
        ("AAMkSeries-1-16=", None, &[ReminderDo::Dismiss]),
        ("AAMkSeries-1-19=", None, &[ReminderDo::Snooze, ReminderDo::Dismiss]),
        ("AAMkSeries-1-19=", Some(19), &[ReminderDo::Snooze, ReminderDo::Dismiss]),
    ];
    for (dismissed, later, want) in cases {
        let Rig { mut s, account, series, .. } = rig();
        run(&mut s, "calendar.snoozeReminder", json!({"event": series, "occurrence": "2026-10-16T09:00", "minutes": 60}));
        apply_events(&mut s, &without_rule(account, later)).unwrap();
        assert!(s.mailbox.event(series).is_none(), "the series isn't kept");
        let event = called(&s, dismissed);
        run(&mut s, "calendar.dismissReminder", json!({"event": event}));
        let waits: Vec<ReminderDo> = s.mailbox.reminder_actions.iter().map(|action| action.action).collect();
        assert_eq!(waits, want, "{dismissed} {later:?}: {:?}", s.mailbox.reminder_actions);
        assert_eq!(s.mailbox.reminder_actions.last().unwrap().remote, dismissed);
    }
}

/// benandez on #2863: an action says the start its reminder was for, an occurrence's own when it
/// was moved, and midnight UTC of its day for a whole day. What the server makes of the one for the
/// old start is no answer to the one for the new.
#[test]
fn an_action_says_the_start_its_reminder_was_for() {
    let Rig { mut s, account, once, .. } = rig();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    let sent = answer(&s, account, EventResult::Gone);
    let mut later = october(account, Some(16));
    later.events[0].start += 3_600;
    later.events[0].end += 3_600;
    let fair = RemoteEvent { id: "AAMkFair-1=".into(), all_day: true, start: at(10, 15, 0, 0), end: at(10, 16, 0, 0), ..later.events[0].clone() };
    later.events.push(fair);
    apply_events(&mut s, &later).unwrap();
    run(&mut s, "calendar.dismissReminder", json!({"event": once}));
    let waits = |s: &Session| s.mailbox.reminder_actions.iter().map(|a| a.start).collect::<Vec<_>>();
    assert_eq!(waits(&s), [at(10, 14, 14, 0)], "one reminder, the last word");
    assert_eq!(apply_event_outcomes(&mut s, &sent).unwrap().reminders.told, 0);
    assert_eq!(waits(&s), [at(10, 14, 14, 0)], "the new one is still to be told");
    let called = |s: &Session, id: &str| s.mailbox.events.values().find(|e| e.origin.id == id).map(|e| e.id).unwrap();
    let (moved, fair) = (called(&s, "AAMkSeries-1-16="), called(&s, "AAMkFair-1="));
    run(&mut s, "calendar.dismissReminder", json!({"reminders": [{"event": moved}, {"event": fair}]}));
    assert_eq!(waits(&s)[1..], [at(10, 16, 14, 0), at(10, 15, 0, 0)]);
    assert_eq!(s.mailbox.reminder_actions[1].occurrence, at(10, 16, 13, 0), "and which occurrence it is");
}

/// CodeRabbit on #2863: a snooze whose time came goes when an answer is taken in, and doesn't hide
/// that another reminder failed and is to be tried again.
#[test]
fn a_failure_is_counted_beside_a_snooze_whose_time_came() {
    let Rig { mut s, account, once, series, .. } = rig();
    run(&mut s, "calendar.snoozeReminder", json!({"event": once, "minutes": 1}));
    run(&mut s, "calendar.dismissReminder", json!({"event": series, "occurrence": "2026-10-16T09:00"}));
    s.clock.now = Some(now() + 61);
    let said = answer(&s, account, EventResult::Failed);
    assert_eq!(said.reminders.len(), 1, "the snooze has nothing left to say");
    let taken = apply_event_outcomes(&mut s, &said).unwrap().reminders;
    assert_eq!((taken.told, taken.given_up, taken.failed), (0, 1, 1));
    assert_eq!(s.mailbox.reminder_actions.len(), 1);
}
