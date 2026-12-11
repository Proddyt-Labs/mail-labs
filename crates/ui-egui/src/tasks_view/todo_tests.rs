// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The To-Do List: the flagged messages among the tasks (#2369).

use mailcraft_model::FlagStatus;
use serde_json::json;

use super::*;
use crate::people_view::testing;

fn flagged(w: &testing::Window) -> Vec<Id> {
    let mut ids: Vec<Id> = w.state().session.mailbox.messages.values().filter(|m| m.flag == FlagStatus::Flagged).map(|m| m.id).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn the_flagged_messages_are_rows_of_the_list_and_count() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let ids = flagged(&w);
    assert_eq!(ids.len(), 2);
    let l = lists(w.state(), &ctx);
    let rows: Vec<Id> = l.layout.rows.iter().map(|r| r.id).collect();
    assert!(ids.iter().all(|id| rows.contains(id) && l.mail.contains_key(id)), "{rows:?}");
    let tasks = w.state().session.mailbox.tasks.values().filter(|t| !t.is_complete()).count();
    assert_eq!(l.counts[0], tasks + 2, "Active counts the flagged messages too");
    // Painted, each as a row of its own that can be clicked.
    w.run_steps(3);
    assert!(ids.iter().all(|id| w.state().hit.rect("todoMessage", *id).is_some()));
    // The tasks alone: no message.
    w.state_mut().execute("view.todoList", json!({"value": false})).unwrap();
    let l = lists(w.state(), &ctx);
    assert!(l.mail.is_empty() && l.layout.rows.iter().all(|r| !ids.contains(&r.id)));
    assert_eq!(l.counts[0], tasks);
}

#[test]
fn the_tick_marks_the_message_complete_and_again_flags_it() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    // All: a message marked complete moves to Completed, still in the list.
    w.state_mut().execute("view.taskFilter", json!({"value": "all"})).unwrap();
    // The tick at the row's left: Mark Complete, then flagged again.
    for expected in [FlagStatus::Complete, FlagStatus::Flagged] {
        w.run_steps(3);
        let tick = check_rect(w.state().hit.rect("todoMessage", id).unwrap()).center();
        testing::click(&mut w, tick, egui::PointerButton::Primary, 1);
        assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, expected);
    }
}

#[test]
fn the_keys_step_over_the_messages_rows() {
    let w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let l = lists(w.state(), &ctx);
    let rows: Vec<(Id, u16)> = l.layout.rows.iter().map(|r| (r.id, r.copy)).collect();
    let is_mail = |row: &(Id, u16)| l.mail.contains_key(&row.0);
    // From every row, either way: the next task's row, or where it was when only messages follow.
    for (i, at) in rows.iter().enumerate() {
        for step in [1i64, -1] {
            let to = task_row_from(&l, Some(*at), step).unwrap();
            let next_task = if step > 0 { rows.iter().skip(i + 1).find(|r| !is_mail(r)) } else { rows.iter().take(i).rev().find(|r| !is_mail(r)) };
            assert_eq!(to, *next_task.unwrap_or(at), "from {at:?} by {step}");
        }
    }
    assert!(rows.iter().any(is_mail));
}

#[test]
fn two_presses_go_two_tasks_whatever_lies_between() {
    let w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let rows: Vec<(Id, u16)> = lists(w.state(), &ctx).layout.rows.iter().map(|r| (r.id, r.copy)).collect();
    let l = lists(w.state(), &ctx);
    let tasks: Vec<(Id, u16)> = rows.iter().filter(|r| !l.mail.contains_key(&r.0)).copied().collect();
    assert!(tasks.len() >= 3, "{rows:?}");
    // [A, M, B, C]: a message's row between the first two tasks, by hand.
    let message = *l.mail.keys().next().unwrap();
    let (a, b, c) = (tasks[0], tasks[1], tasks[2]);
    let layout = Layout::new(ROW_H, [a, (message, 0), b, c].map(|(id, _)| (id, Heading::NoCategory)));
    let l = Lists { layout: Arc::new(layout), ..l };
    assert_eq!(task_row_from(&l, Some(a), 1), Some(b), "one press: past the message to B");
    assert_eq!(task_row_from(&l, Some(a), 2), Some(c), "two presses: C, not B");
    assert_eq!(task_row_from(&l, Some(c), -2), Some(a));
    assert_eq!(task_row_from(&l, Some(a), 5), Some(c), "no further than the last task");
    assert_eq!(task_row_from(&l, Some(a), -1), Some(a), "nothing above A");
    assert_eq!(task_row_from(&l, None, 2), Some(b), "from no selection: A is the first press");
}

#[test]
fn another_zone_reads_the_due_day_again() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let id = flagged(&w)[0];
    // Due at 01:00 UTC on the 15th: the 15th an hour east of UTC, the 14th (today) in New York.
    let due = mailcraft_time::DateTime::new(Date::new(2026, 10, 15).unwrap(), 1, 0, 0).unwrap().to_timestamp(0);
    w.state_mut().session.mailbox.message_mut(id).unwrap().flag_due = Some(due);
    w.state_mut().session.clock.offset = Some(60);
    let l = lists(w.state(), &ctx);
    assert_eq!(l.mail.get(&id).unwrap().due, Date::new(2026, 10, 15));
    let rev = w.state().session.rev();
    // Another zone, and nothing in the mailbox says so: the day is read again all the same.
    w.state_mut().session.clock.offset = Some(-5 * 60);
    assert_eq!(w.state().session.rev(), rev);
    assert_eq!(w.state().session.today(), Date::new(2026, 10, 14).unwrap(), "today is the same day");
    let l = lists(w.state(), &ctx);
    assert_eq!(l.mail.get(&id).unwrap().due, Date::new(2026, 10, 14));
}

#[test]
fn a_flag_due_next_week_is_under_next_week() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let id = flagged(&w)[0];
    // Wednesday the 14th: next week (from Sunday) runs to the 24th.
    w.state_mut().execute("mail.flag", json!({"ids": [id], "due": "2026-10-20"})).unwrap();
    let l = lists(w.state(), &ctx);
    let mut heading = None;
    let mut under = None;
    for r in &l.layout.rows {
        if let Some(Heading::Due(b)) = r.heading {
            heading = Some(b);
        }
        if r.id == id {
            under = heading;
        }
    }
    assert_eq!(under, Some(Bucket::NextWeek));
}
