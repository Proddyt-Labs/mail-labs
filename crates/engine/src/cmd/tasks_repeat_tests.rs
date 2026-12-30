// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tasks that repeat (#3122): completing one makes the next.

use mailcraft_model::{Freq, Id, LocalTasks, Recurrence, Task, TaskRepeat};
use mailcraft_time::{Date, DateTime, Weekday};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::tasks_remote::local_task_count;
use crate::Session;

fn d(year: i32, month: u8, day: u8) -> Date {
    Date::new(year, month, day).unwrap()
}

/// The sample at noon on `day`, UTC.
fn session(day: Date) -> Session {
    let now = DateTime { hour: 12, ..DateTime::at_midnight(day) }.to_timestamp(0);
    Session::at(crate::sample::mailbox(now, 0), now, 0)
}

fn on(s: &mut Session, day: Date) {
    s.clock.now = Some(DateTime { hour: 12, ..DateTime::at_midnight(day) }.to_timestamp(0));
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn made(s: &mut Session, params: Value) -> Id {
    let mut params = params;
    params["account"] = json!(0);
    run(s, "tasks.new", params)["id"].as_u64().unwrap()
}

/// Completes it; the task that follows, if one does.
fn complete(s: &mut Session, id: Id) -> Option<Id> {
    run(s, "tasks.complete", json!({"id": id, "value": true}))["next"].as_u64()
}

fn due(s: &Session, id: Id) -> Date {
    s.mailbox.task(id).unwrap().due.unwrap()
}

/// The due dates of the series, each completed on its day.
fn series(params: Value, today: Date, most: usize) -> Vec<Date> {
    let mut s = session(today);
    let mut id = Some(made(&mut s, params));
    let mut days = Vec::new();
    while let Some(this) = id.filter(|_| days.len() < most) {
        let day = due(&s, this);
        days.push(day);
        on(&mut s, day);
        id = complete(&mut s, this);
    }
    days
}

#[test]
fn completing_a_task_that_repeats_makes_the_next_one() {
    let mut s = session(d(2026, 12, 14));
    let id = made(
        &mut s,
        json!({"title": "Water the plants", "notes": "All of them", "due": "2026-12-14", "start": "2026-12-12", "reminder": "2026-12-14T09:00",
            "importance": "high", "categories": ["Blue category"], "recurrence": {"freq": "weekly"}}),
    );
    let before = s.mailbox.tasks.len();
    let next = complete(&mut s, id).unwrap();
    assert_eq!(s.mailbox.tasks.len(), before + 1);
    let (old, new) = (s.mailbox.task(id).unwrap(), s.mailbox.task(next).unwrap());
    assert!(old.is_complete() && old.repeat.is_none() && old.due == Some(d(2026, 12, 14)));
    assert_eq!((new.due, new.start, new.completed), (Some(d(2026, 12, 21)), Some(d(2026, 12, 19)), None));
    assert_eq!((&new.title, &new.notes, new.importance, &new.categories), (&old.title, &old.notes, old.importance, &old.categories));
    assert_eq!(s.local(new.reminder.unwrap()).iso(), "2026-12-21T09:00:00");
    // What the answer says of it.
    let told = run(&mut s, "tasks.get", json!({"id": next}));
    assert_eq!((&told["recurrence"]["rule"]["freq"], &told["recurrence"]["text"]), (&json!("weekly"), &json!("Every week on Monday")));
    // Done with already: marked incomplete and complete again, it makes no other.
    run(&mut s, "tasks.complete", json!({"id": id, "value": false}));
    assert_eq!(complete(&mut s, id), None);
    assert_eq!(s.mailbox.tasks.len(), before + 1);
}

#[test]
fn one_undo_takes_both_back() {
    let mut s = session(d(2026, 12, 14));
    let id = made(&mut s, json!({"title": "Backup", "due": "2026-12-14", "recurrence": {"freq": "daily"}}));
    let before = s.mailbox.task(id).cloned();
    let next = complete(&mut s, id).unwrap();
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((s.mailbox.task(id).cloned(), s.mailbox.task(next)), (before, None));
    run(&mut s, "edit.redo", json!({}));
    assert!(s.mailbox.task(id).unwrap().is_complete() && s.mailbox.task(next).is_some());
}

#[test]
fn a_long_overdue_task_gives_one_next_from_today_on() {
    let mut s = session(d(2026, 12, 1));
    let id = made(&mut s, json!({"title": "Report", "due": "2026-12-01", "recurrence": {"freq": "weekly"}}));
    let daily = made(&mut s, json!({"title": "Pills", "due": "2026-12-01", "recurrence": {"freq": "daily"}}));
    let before = s.mailbox.tasks.len();
    on(&mut s, d(2026, 12, 25));
    let (next, today) = (complete(&mut s, id).unwrap(), complete(&mut s, daily).unwrap());
    assert_eq!((due(&s, next), due(&s, today)), (d(2026, 12, 29), d(2026, 12, 25)));
    assert_eq!(s.mailbox.tasks.len(), before + 2);
}

#[test]
fn a_series_keeps_its_day_and_ends_when_it_says() {
    let monthly = json!({"title": "Rent", "due": "2027-01-31", "recurrence": {"freq": "monthly", "count": 4}});
    assert_eq!(series(monthly, d(2027, 1, 1), 9), [d(2027, 1, 31), d(2027, 2, 28), d(2027, 3, 31), d(2027, 4, 30)]);
    let leap = json!({"title": "Leap", "due": "2028-02-29", "recurrence": {"freq": "yearly"}});
    assert_eq!(series(leap, d(2028, 1, 1), 5).last(), Some(&d(2032, 2, 29)));
    let until = json!({"title": "Course", "due": "2026-12-14", "recurrence": {"freq": "weekly", "interval": 2, "byDay": ["mon", "wed"], "until": "2026-12-30"}});
    assert_eq!(series(until, d(2026, 12, 1), 9), [d(2026, 12, 14), d(2026, 12, 16), d(2026, 12, 28), d(2026, 12, 30)]);
    let last_friday = json!({"title": "Review", "due": "2026-12-01", "recurrence": {"freq": "monthly", "byDay": ["fri"], "nth": -1}});
    assert_eq!(series(last_friday, d(2026, 12, 1), 3), [d(2026, 12, 25), d(2027, 1, 29), d(2027, 2, 26)]);
    // The days missed count too.
    let mut s = session(d(2026, 12, 1));
    let id = made(&mut s, json!({"title": "Three times", "due": "2026-12-01", "recurrence": {"freq": "daily", "count": 3}}));
    on(&mut s, d(2026, 12, 4));
    assert_eq!(complete(&mut s, id), None);
}

#[test]
fn a_due_date_moved_by_hand_leaves_the_series_where_it_was() {
    let mut s = session(d(2026, 12, 14));
    let bins = json!({"title": "Bins", "start": "2026-12-13", "due": "2026-12-14", "reminder": "2026-12-14T07:00", "recurrence": {"freq": "weekly"}});
    let id = made(&mut s, bins);
    let dates = |s: &Session, id: Id| {
        let t = s.mailbox.task(id).unwrap();
        (t.start.unwrap(), t.due.unwrap(), s.local(t.reminder.unwrap()).iso())
    };
    run(&mut s, "tasks.edit", json!({"id": id, "due": "2026-12-12"}));
    assert_eq!(dates(&s, id), (d(2026, 12, 11), d(2026, 12, 12), "2026-12-12T07:00:00".into()));
    // Done early: not the same Monday again.
    let next = complete(&mut s, id).unwrap();
    assert_eq!(dates(&s, next), (d(2026, 12, 20), d(2026, 12, 21), "2026-12-21T07:00:00".into()));
    // What the call gives is taken as it is.
    run(&mut s, "tasks.edit", json!({"id": next, "due": "2026-12-23", "start": "2026-12-22", "reminder": "2026-12-23T07:00"}));
    assert_eq!(dates(&s, next), (d(2026, 12, 22), d(2026, 12, 23), "2026-12-23T07:00:00".into()));
    on(&mut s, d(2026, 12, 23));
    let next = complete(&mut s, next).unwrap();
    assert_eq!(dates(&s, next), (d(2026, 12, 27), d(2026, 12, 28), "2026-12-28T07:00:00".into()));
    // One that doesn't repeat keeps its reminder where it is.
    let once = made(&mut s, json!({"title": "Once", "start": "2026-12-13", "due": "2026-12-14", "reminder": "2026-12-14T07:00"}));
    run(&mut s, "tasks.edit", json!({"id": once, "due": "2026-12-16"}));
    assert_eq!(dates(&s, once), (d(2026, 12, 13), d(2026, 12, 16), "2026-12-14T07:00:00".into()));
}

#[test]
fn a_series_given_another_end_goes_on_as_it_was() {
    let mut s = session(d(2027, 1, 31));
    let id = made(&mut s, json!({"title": "Rent", "due": "2027-01-31", "recurrence": {"freq": "monthly", "count": 3}}));
    let id = complete(&mut s, id).unwrap();
    assert_eq!(due(&s, id), d(2027, 2, 28));
    let mut rule = run(&mut s, "tasks.get", json!({"id": id}))["recurrence"]["rule"].clone();
    run(&mut s, "tasks.edit", json!({"id": id, "recurrence": rule}));
    let last = s.mailbox.task(id).unwrap().next(d(2027, 2, 28)).unwrap();
    assert_eq!((last.due, last.next(d(2027, 3, 31))), (Some(d(2027, 3, 31)), None), "still three times in all");
    rule["count"] = Value::Null;
    rule["until"] = json!("2027-04-30");
    run(&mut s, "tasks.edit", json!({"id": id, "recurrence": rule}));
    let mut days = Vec::new();
    let mut at = s.mailbox.task(id).cloned();
    while let Some(t) = at {
        days.extend(t.due);
        at = t.next(d(2027, 2, 28));
    }
    assert_eq!(days, [d(2027, 2, 28), d(2027, 3, 31), d(2027, 4, 30)]);
}

#[test]
fn days_no_calendar_has_in_a_file_never_panic() {
    let mut s = session(d(2026, 12, 16));
    let odd = |year: i32| Date { year, month: 1, day: 1 };
    for freq in [Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly] {
        for (first, day) in [(i32::MIN, 2026), (i32::MAX, 2026), (2026, i32::MIN), (2026, 9999), (i32::MIN, i32::MIN)] {
            let repeat = Some(TaskRepeat { rule: Recurrence::every(freq), first: odd(first), day: odd(day), remind_at: Some(u16::MAX) });
            let id = s.mailbox.add_task(Task { title: "Odd".into(), repeat, ..Default::default() });
            run(&mut s, "tasks.complete", json!({"id": id}));
        }
    }
}

#[test]
fn a_rule_moves_the_task_to_its_first_day_and_can_be_taken_away() {
    let mut s = session(d(2026, 12, 16));
    let id = made(&mut s, json!({"title": "Plan", "start": "2026-12-15", "due": "2026-12-16", "reminder": "2026-12-16T08:30"}));
    run(&mut s, "tasks.edit", json!({"id": id, "recurrence": {"freq": "weekly", "byDay": ["mon"]}}));
    let t = s.mailbox.task(id).unwrap();
    assert_eq!((t.start, t.due), (Some(d(2026, 12, 20)), Some(d(2026, 12, 21))));
    assert_eq!(s.local(t.reminder.unwrap()).iso(), "2026-12-21T08:30:00");
    // No due date: from today.
    let undated = made(&mut s, json!({"title": "Stretch", "recurrence": {"freq": "daily"}}));
    assert_eq!(due(&s, undated), d(2026, 12, 16));
    // Moved to the rule's day, its start and reminder go along as from a due date of today.
    for given in [json!({}), json!({"due": "2026-12-16"})] {
        let mut task =
            json!({"title": "Plan", "start": "2026-12-15", "reminder": "2026-12-16T09:00", "recurrence": {"freq": "weekly", "byDay": ["mon"]}});
        task.as_object_mut().unwrap().extend(given.as_object().unwrap().clone());
        let made = made(&mut s, task);
        let t = s.mailbox.task(made).unwrap();
        assert_eq!((t.start, t.due), (Some(d(2026, 12, 20)), Some(d(2026, 12, 21))), "{given}");
        assert_eq!(s.local(t.reminder.unwrap()).iso(), "2026-12-21T09:00:00", "{given}");
    }
    // It needs one while it repeats.
    assert!(s.run("tasks.edit", &json!({"id": id, "due": null})).is_err());
    assert_eq!(due(&s, id), d(2026, 12, 21));
    run(&mut s, "tasks.edit", json!({"id": id, "due": null, "recurrence": null}));
    assert_eq!(complete(&mut s, id), None);
}

#[test]
fn a_rule_that_cannot_be_is_refused() {
    let mut s = session(d(2026, 12, 16));
    let id = made(&mut s, json!({"title": "Plan", "due": "2026-12-16"}));
    let before = s.mailbox.task(id).cloned();
    for rule in [
        json!("weekly"),
        json!([]),
        json!({}),
        json!({"freq": "hourly"}),
        json!({"freq": "daily", "until": "2026-12-15"}),
        json!({"freq": "daily", "interval": 7, "byDay": ["mon"]}),
        json!({"freq": "monthly", "nth": 9}),
    ] {
        assert!(s.run("tasks.edit", &json!({"id": id, "recurrence": rule})).is_err(), "{rule}");
        assert_eq!(s.mailbox.task(id).cloned(), before, "{rule}");
    }
    run(&mut s, "tasks.complete", json!({"id": id}));
    assert!(s.run("tasks.edit", &json!({"id": id, "recurrence": {"freq": "daily"}})).is_err());
}

#[test]
fn only_a_task_on_this_computer_repeats_and_it_stays_here() {
    let mut s = session(d(2026, 12, 16));
    let account = json!({"email": "work@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
    let account = run(&mut s, "account.add", account)["id"].as_u64().unwrap();
    let there = json!({"title": "There", "account": account, "recurrence": {"freq": "daily"}});
    assert!(s.run("tasks.new", &there).is_err());
    let id = run(&mut s, "tasks.new", json!({"title": "There", "account": account}))["id"].as_u64().unwrap();
    assert!(s.run("tasks.edit", &json!({"id": id, "recurrence": {"freq": "daily"}})).is_err());
    run(&mut s, "tasks.edit", json!({"id": id, "recurrence": null}));
    // The offer to send the tasks of this computer leaves it out, and so does the yes.
    s.mailbox.tasks.clear();
    s.mailbox.local_tasks = LocalTasks::Unasked;
    let daily = s.mailbox.add_task(Task {
        title: "Here".into(),
        due: Some(d(2026, 12, 16)),
        repeat: TaskRepeat::starting(Recurrence::every(Freq::Daily), d(2026, 12, 16)),
        ..Default::default()
    });
    let once = s.mailbox.add_task(Task { title: "Once".into(), ..Default::default() });
    assert_eq!(local_task_count(&s.mailbox), 1);
    run(&mut s, "tasks.sendLocal", json!({"account": account}));
    assert_eq!((s.mailbox.task(once).unwrap().origin.account, s.mailbox.task(daily).unwrap().origin.account), (account, 0));
    // The next one is of this computer too.
    let next = complete(&mut s, daily).unwrap();
    assert!(s.mailbox.task(next).unwrap().origin.is_local());
}

#[test]
fn a_reminder_keeps_its_time_when_the_clocks_change() {
    let mut s = session(d(2026, 10, 19));
    s.clock.offset = None;
    s.prefs.time_zone = "Europe/Berlin".into();
    let id = made(&mut s, json!({"title": "Call", "due": "2026-10-19", "recurrence": {"freq": "weekly"}}));
    let nine = DateTime { hour: 9, ..DateTime::at_midnight(d(2026, 10, 19)) };
    s.mailbox.task_mut(id).unwrap().reminder = Some(s.instant_of(nine));
    let next = complete(&mut s, id).unwrap();
    assert_eq!(s.local(s.mailbox.task(next).unwrap().reminder.unwrap()).iso(), "2026-10-26T09:00:00");
}

/// The clocks skip half past two on one day: the reminder comes an hour later then, and at its
/// time again after that.
#[test]
fn a_reminder_the_clocks_skip_is_at_its_time_again_on_the_next_day() {
    let mut s = session(d(2027, 3, 27));
    s.clock.offset = None;
    s.prefs.time_zone = "Europe/Berlin".into();
    let rule = json!({"freq": "daily"});
    let mut id = made(&mut s, json!({"title": "Feed", "due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": rule}));
    let mut times = Vec::new();
    for day in [28, 29, 30] {
        id = complete(&mut s, id).unwrap();
        times.push(s.local(s.mailbox.task(id).unwrap().reminder.unwrap()).iso());
        on(&mut s, d(2027, 3, day));
    }
    assert_eq!(times, ["2027-03-28T03:30:00", "2027-03-29T02:30:00", "2027-03-30T02:30:00"]);
    // One that goes along with another due date, as the form sends it, is as it was shown; the
    // later ones are at their time.
    for rule in [json!({}), json!({"recurrence": {"freq": "daily", "interval": 2}})] {
        let mut id = made(&mut s, json!({"title": "Feed", "due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": {"freq": "daily"}}));
        on(&mut s, d(2027, 3, 27));
        id = complete(&mut s, id).unwrap();
        let mut edit = json!({"id": id, "due": "2027-03-29", "reminder": "2027-03-29T03:30"});
        edit.as_object_mut().unwrap().extend(rule.as_object().unwrap().clone());
        run(&mut s, "tasks.edit", edit);
        let time = |s: &Session, id: u64| s.local(s.mailbox.task(id).unwrap().reminder.unwrap()).time_short(false);
        assert_eq!(time(&s, id), "03:30", "{rule}");
        // (Another title says nothing about its time.)
        run(&mut s, "tasks.edit", json!({"id": id, "title": "Feed the cat"}));
        assert_eq!(time(&s, id), "03:30", "{rule}");
        let next = complete(&mut s, id).unwrap();
        assert_eq!(time(&s, next), "02:30", "{rule}");
    }
    // One given for a time skipped that day, going along with the due date or of a new task, is at
    // that time on the days after.
    let rule = json!({"freq": "daily"});
    on(&mut s, d(2027, 3, 27));
    let moved = made(&mut s, json!({"title": "Feed", "due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": rule}));
    run(&mut s, "tasks.edit", json!({"id": moved, "due": "2027-03-28", "reminder": "2027-03-28T02:30"}));
    let new = made(&mut s, json!({"title": "Feed", "due": "2027-03-28", "reminder": "2027-03-28T02:30", "recurrence": rule}));
    for id in [moved, new] {
        let time = |s: &Session, id: u64| s.local(s.mailbox.task(id).unwrap().reminder.unwrap()).iso();
        assert_eq!(time(&s, id), "2027-03-28T03:30:00");
        // (The series of the one moved still has the 28th before it.)
        let mut next = complete(&mut s, id).unwrap();
        if id == moved {
            assert_eq!(time(&s, next), "2027-03-28T03:30:00");
            next = complete(&mut s, next).unwrap();
        }
        assert_eq!(time(&s, next), "2027-03-29T02:30:00");
    }
    // One the owner gives instead is the one that stays; so is one on its day while the due date
    // goes on to another.
    for (edit, days) in
        [(json!({"reminder": "2027-03-28T03:30"}), ["29", "30"]), (json!({"due": "2027-03-29", "reminder": "2027-03-28T03:30"}), ["28", "29"])]
    {
        let mut id = made(&mut s, json!({"title": "Feed", "due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": {"freq": "daily"}}));
        on(&mut s, d(2027, 3, 27));
        id = complete(&mut s, id).unwrap();
        let mut given = json!({"id": id});
        given.as_object_mut().unwrap().extend(edit.as_object().unwrap().clone());
        run(&mut s, "tasks.edit", given);
        for day in days {
            id = complete(&mut s, id).unwrap();
            assert_eq!(s.local(s.mailbox.task(id).unwrap().reminder.unwrap()).iso(), format!("2027-03-{day}T03:30:00"), "{edit}");
        }
    }
}

/// On the day the clocks skip 02:30 the reminder is shown at 03:30. Moved off that day with its
/// due date, it stays where the owner sees it until the next task, whatever else is changed; left
/// on the old day on purpose, 03:30 is the time the owner gave.
#[test]
fn a_reminder_moved_off_the_day_the_clocks_skip_stays_as_it_is_shown() {
    let time = |s: &Session, id: Id| s.wall_at(s.mailbox.task(id).unwrap().reminder.unwrap()).iso();
    let skipped = || {
        let mut s = session(d(2027, 3, 27));
        s.clock.offset = None;
        s.prefs.time_zone = "Europe/Berlin".into();
        let first = made(&mut s, json!({"title": "Feed", "due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": {"freq": "daily"}}));
        let id = complete(&mut s, first).unwrap();
        assert_eq!(time(&s, id), "2027-03-28T03:30:00");
        (s, id)
    };
    let (mut s, id) = skipped();
    run(&mut s, "tasks.edit", json!({"id": id, "due": "2027-03-29", "reminder": "2027-03-29T03:30"}));
    run(&mut s, "tasks.edit", json!({"id": id, "title": "Feed the cat"}));
    assert_eq!(time(&s, id), "2027-03-29T03:30:00", "only the title was changed");

    let (mut s, id) = skipped();
    run(&mut s, "tasks.edit", json!({"id": id, "due": "2027-03-29", "reminder": "2027-03-28T03:30"}));
    // (Two on, clear of the day the clocks skip.)
    let next = complete(&mut s, id).unwrap();
    let next = complete(&mut s, next).unwrap();
    assert!(time(&s, next).ends_with("T03:30:00"), "{}", time(&s, next));
}

/// A reminder given for the very day the clocks skip its time comes an hour later then, and the
/// next one is at the time that was given: for a new task, for one that repeats already, for one
/// that begins to, and for one moved to that day.
#[test]
fn a_reminder_given_in_the_hour_the_clocks_skip_keeps_its_time_for_the_next_ones() {
    let daily = json!({"freq": "daily"});
    let given = json!({"due": "2027-03-28", "reminder": "2027-03-28T02:30"});
    let time = |s: &Session, id: Id| s.wall_at(s.mailbox.task(id).unwrap().reminder.unwrap()).iso();
    for (first, then) in [
        (json!({"due": "2027-03-28", "reminder": "2027-03-28T02:30", "recurrence": daily}), json!({})),
        (json!({"due": "2027-03-28", "recurrence": daily}), json!({"reminder": "2027-03-28T02:30"})),
        (json!({"due": "2027-03-28"}), json!({"reminder": "2027-03-28T02:30", "recurrence": daily})),
        (json!({"due": "2027-03-27", "reminder": "2027-03-27T02:30", "recurrence": daily}), given),
    ] {
        let mut s = session(d(2027, 3, 27));
        s.clock.offset = None;
        s.prefs.time_zone = "Europe/Berlin".into();
        let mut new = json!({"title": "Feed"});
        new.as_object_mut().unwrap().extend(first.as_object().unwrap().clone());
        let id = made(&mut s, new);
        let mut edit = json!({"id": id});
        edit.as_object_mut().unwrap().extend(then.as_object().unwrap().clone());
        run(&mut s, "tasks.edit", edit);
        assert_eq!(time(&s, id), "2027-03-28T03:30:00", "{first} {then}");
        on(&mut s, d(2027, 3, 28));
        let mut next = complete(&mut s, id).unwrap();
        // (One moved to that day by hand leaves the series where it was: its next is that day's.)
        if due(&s, next) == d(2027, 3, 28) {
            next = complete(&mut s, next).unwrap();
        }
        assert_eq!(time(&s, next), "2027-03-29T02:30:00", "{first} {then}");
    }
    // One whose rule begins on a later day never was in that hour.
    let mut s = session(d(2027, 3, 27));
    s.clock.offset = None;
    s.prefs.time_zone = "Europe/Berlin".into();
    let weekly = json!({"freq": "weekly", "byDay": ["wed"]});
    let id = made(&mut s, json!({"title": "Feed", "due": "2027-03-28", "reminder": "2027-03-28T02:30", "recurrence": weekly}));
    assert_eq!((due(&s, id), time(&s, id)), (d(2027, 3, 31), "2027-03-31T02:30:00".into()));
}

/// Without a due date the rule counts from today: the start and the reminder move as far from
/// today as the task does.
#[test]
fn the_start_and_the_reminder_move_from_today_when_no_due_date_is_given() {
    let dates = |s: &Session, id: Id| {
        let t = s.mailbox.task(id).unwrap();
        (t.start.unwrap(), t.due.unwrap(), s.local(t.reminder.unwrap()).iso())
    };
    let moved = (d(2026, 12, 20), d(2026, 12, 21), "2026-12-21T08:30:00".to_string());
    let mondays = json!({"freq": "weekly", "byDay": ["mon"]});
    let mut s = session(d(2026, 12, 16));
    let id = made(&mut s, json!({"title": "Plan", "start": "2026-12-15", "reminder": "2026-12-16T08:30", "recurrence": mondays}));
    assert_eq!(dates(&s, id), moved);
    let id = made(&mut s, json!({"title": "Plan", "start": "2026-12-15", "reminder": "2026-12-16T08:30"}));
    run(&mut s, "tasks.edit", json!({"id": id, "recurrence": mondays}));
    assert_eq!(dates(&s, id), moved);
}

#[test]
fn a_reminder_after_the_clocks_change_is_at_the_time_given() {
    let mut s = session(d(2026, 10, 19));
    s.clock.offset = None;
    s.prefs.time_zone = "Europe/Berlin".into();
    let id = made(&mut s, json!({"title": "Call", "reminder": "2026-11-02T09:00"}));
    assert_eq!(s.wall_at(s.mailbox.task(id).unwrap().reminder.unwrap()).iso(), "2026-11-02T09:00:00");
}

#[test]
fn what_repeats_is_read_back_and_older_files_have_none() {
    let mut s = session(d(2026, 12, 16));
    let id = made(&mut s, json!({"title": "Plan", "recurrence": {"freq": "monthly", "count": 3}}));
    let task = s.mailbox.task(id).unwrap();
    let written = serde_json::to_value(task).unwrap();
    assert_eq!(&serde_json::from_value::<Task>(written).unwrap(), task);
    let plain = serde_json::to_value(Task { title: "Old".into(), ..Default::default() }).unwrap();
    assert!(plain.get("repeat").is_none());
    assert!(serde_json::from_value::<Task>(plain).unwrap().repeat.is_none());
}

proptest! {
    /// Whatever the rule and however late, the next day is after this one, not before today, and
    /// one the rule gives counted from the first day.
    #[test]
    fn the_next_day_is_always_one_of_the_series(
        freq in prop::sample::select(vec![Freq::Daily, Freq::Weekly, Freq::Monthly, Freq::Yearly]),
        interval in 0u32..5,
        days in prop::collection::vec(0i64..7, 0..4),
        nth in prop::option::of(prop::sample::select(vec![1i8, 2, 3, 4, 5, -1])),
        count in prop::option::of(1u32..12),
        from in 0i64..4000,
        late in -5i64..400,
    ) {
        let rule = Recurrence { freq, interval, by_day: days.into_iter().map(Weekday::from_index).collect(), nth, count, ..Default::default() };
        let from = d(2024, 1, 1).add_days(from);
        if let Some(mut at) = TaskRepeat::starting(rule.clone(), from) {
            prop_assert!(at.first >= from && at.day == at.first);
            let all = rule.dates(at.first, at.first, d(9999, 12, 31), &[]);
            prop_assert_eq!(all.first(), Some(&at.first));
            for _ in 0..4 {
                let today = at.day.add_days(late);
                let expected = all.iter().copied().find(|day| *day > at.day && *day >= today);
                let next = at.next(today);
                prop_assert_eq!(next.as_ref().map(|n| n.day), expected);
                let Some(next) = next else { break };
                at = next;
            }
        }
    }
}

#[test]
fn another_end_keeps_a_series_whose_rule_names_no_day() {
    let mut s = Session::at(crate::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    let task = json!({"title": "Back up", "due": "2026-10-16", "recurrence": {"freq": "weekly", "count": 5}});
    let id = s.run("tasks.new", &task).unwrap()["id"].as_u64().unwrap();
    let next = s.run("tasks.complete", &json!({"id": id})).unwrap()["next"].as_u64().unwrap();
    s.run("tasks.edit", &json!({"id": next, "recurrence": {"freq": "weekly", "byDay": ["fri"], "count": 6}})).unwrap();
    assert_eq!(s.mailbox.task(next).unwrap().repeat.as_ref().map(|r| r.first), Date::new(2026, 10, 16));
}

#[test]
fn the_recurrence_command_sets_and_removes_the_rule_alone() {
    let mut s = Session::at(crate::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0);
    let id = s.run("tasks.new", &json!({"title": "Back up", "due": "2026-10-16"})).unwrap()["id"].as_u64().unwrap();
    s.run("tasks.recurrence", &json!({"id": id, "recurrence": {"freq": "weekly"}, "title": "Not this"})).unwrap();
    let t = s.mailbox.task(id).unwrap();
    assert!(t.repeat.is_some() && t.title == "Back up");
    assert!(s.run("tasks.recurrence", &json!({"id": id})).is_err(), "it says nothing");
    s.run("tasks.recurrence", &json!({"id": id, "recurrence": null})).unwrap();
    assert!(s.mailbox.task(id).unwrap().repeat.is_none());
}
