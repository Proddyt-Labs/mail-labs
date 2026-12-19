// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which to-dos the daily task list puts on which day (#2839).

use mailcraft_model::{Importance, Mailbox, Task};
use mailcraft_time::Date;

use egui::{Rect, pos2};

use super::daily_tasks::{Place, count_place, due_on};

fn day(d: u8) -> Date {
    Date::new(2026, 10, d).unwrap()
}

fn task(mailbox: &mut Mailbox, title: &str, due: Option<Date>) -> u64 {
    mailbox.add_task(Task { title: title.into(), due, ..Task::default() })
}

#[test]
fn a_to_do_is_on_the_day_it_is_due() {
    let mut m = Mailbox::default();
    let id = task(&mut m, "Send the slides", Some(day(15)));
    let shown = due_on(&m, day(12), day(18), day(14)).tasks;
    assert_eq!(shown.len(), 1);
    assert_eq!((shown[0].id, shown[0].day, shown[0].overdue), (id, day(15), false));
    assert_eq!(shown[0].title, "Send the slides");
}

#[test]
fn done_undated_and_out_of_view_to_dos_are_left_out() {
    let mut m = Mailbox::default();
    task(&mut m, "No date", None);
    task(&mut m, "Next month", Some(Date::new(2026, 11, 3).unwrap()));
    let done = task(&mut m, "Done", Some(day(15)));
    let mut finished = (**m.tasks.get(&done).unwrap()).clone();
    finished.completed = Some(1_791_993_600);
    m.tasks.insert(done, finished.into());
    assert!(due_on(&m, day(12), day(18), day(14)).is_empty());
}

#[test]
fn a_to_do_whose_day_is_past_stays_on_that_day_marked_overdue() {
    let mut m = Mailbox::default();
    let late = task(&mut m, "Late", Some(day(13)));
    let soon = task(&mut m, "Soon", Some(day(15)));
    let shown: Vec<(u64, Date, bool)> = due_on(&m, day(11), day(17), day(14)).tasks.iter().map(|t| (t.id, t.day, t.overdue)).collect();
    assert_eq!(shown, vec![(late, day(13), true), (soon, day(15), false)]);
    // Out of view, it isn't there, wherever today is.
    assert!(due_on(&m, day(14), day(14), day(14)).tasks.iter().all(|t| t.id != late));
}

#[test]
fn a_day_lists_the_important_first_then_by_title() {
    let mut m = Mailbox::default();
    let plain = task(&mut m, "A plain one", Some(day(14)));
    let high = m.add_task(Task { title: "Important".into(), due: Some(day(14)), importance: Importance::High, ..Task::default() });
    let other = task(&mut m, "B plain one", Some(day(14)));
    let order: Vec<u64> = due_on(&m, day(14), day(14), day(14)).tasks.iter().map(|t| t.id).collect();
    assert_eq!(order, vec![high, plain, other]);
}

#[test]
fn a_long_title_is_cut() {
    let mut m = Mailbox::default();
    task(&mut m, &"x".repeat(5_000), Some(day(14)));
    let shown = due_on(&m, day(14), day(14), day(14)).tasks;
    assert!(shown[0].title.len() <= 500);
}

#[test]
fn a_to_do_is_found_however_many_undated_ones_come_before_it() {
    let mut m = Mailbox::default();
    for n in 0..25_000 {
        task(&mut m, &format!("Someday {n}"), None);
    }
    let dated = task(&mut m, "Dated", Some(day(15)));
    let due = due_on(&m, day(12), day(18), day(14));
    assert_eq!(due.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), vec![dated]);
    assert_eq!(due.on(day(15)).total, 1);
}

#[test]
fn a_crowded_day_keeps_its_count_and_leaves_the_next_day_its_to_dos() {
    let mut m = Mailbox::default();
    for n in 0..600 {
        task(&mut m, &format!("Busy {n:03}"), Some(day(14)));
    }
    let next = task(&mut m, "Next day", Some(day(15)));
    let due = due_on(&m, day(12), day(18), day(14));
    let busy = due.on(day(14));
    assert_eq!(busy.total, 600, "every one is counted");
    assert!(busy.list.len() < 600, "only the first are kept");
    let after = due.on(day(15));
    assert_eq!((after.total, after.list.iter().map(|t| t.id).collect::<Vec<_>>()), (1, vec![next]));
    assert_eq!(due.on(day(16)).total, 0);
}

#[test]
fn a_month_day_s_count_moves_left_of_the_events_more_on_the_same_line() {
    let cell = Rect::from_min_max(pos2(100.0, 0.0), pos2(260.0, 60.0));
    let number = |beside| Place { beside, number_end: 124.0 };
    let alone = count_place(cell, number(None)).expect("room at the right");
    assert!((alone.max.x - 257.0).abs() < 0.5);
    // The events' `+n more` starts at 194: the count ends before it, after the day's number.
    let beside = count_place(cell, number(Some(194.0))).expect("room for both");
    assert!(beside.max.x <= 194.0 && beside.min.x >= 124.0, "{beside:?}");
    // A narrow cell has no room for both.
    let narrow = Rect::from_min_max(pos2(100.0, 0.0), pos2(190.0, 60.0));
    assert_eq!(count_place(narrow, number(Some(134.0))), None);
}

#[test]
fn a_month_day_s_count_keeps_clear_of_a_long_day_number() {
    // A 132-wide cell: `Oct 1` ends at 154, so the count can't sit left of a `+n more` at 166.
    let cell = Rect::from_min_max(pos2(100.0, 0.0), pos2(232.0, 60.0));
    assert_eq!(count_place(cell, Place { beside: Some(166.0), number_end: 154.0 }), None);
    // A plain number leaves it room.
    let place = count_place(cell, Place { beside: Some(166.0), number_end: 118.0 }).expect("room after `14`");
    assert!(place.min.x >= 120.0, "{place:?}");
    // At the right of a wide cell it clears `Oct 1` too.
    let wide = Rect::from_min_max(pos2(100.0, 0.0), pos2(260.0, 60.0));
    let place = count_place(wide, Place { beside: None, number_end: 154.0 }).expect("room at the right");
    assert!(place.min.x >= 156.0, "{place:?}");
}
