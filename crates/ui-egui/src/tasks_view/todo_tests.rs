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
fn space_marks_the_selected_message_complete_and_again_flags_it() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    // All: a message marked complete stays in the list, under Completed.
    w.state_mut().execute("view.taskFilter", json!({"value": "all"})).unwrap();
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    w.run_steps(3);
    testing::key(&mut w, egui::Key::Space);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Complete);
    testing::key(&mut w, egui::Key::Space);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Flagged);
}

#[test]
fn up_and_down_select_a_messages_row() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let l = lists(w.state(), &ctx);
    // The row before the first message's: a task's, selected; Down then selects the message.
    let at = l.layout.rows.iter().position(|r| l.mail.contains_key(&r.id)).unwrap();
    assert!(at > 0, "the sample's undated messages come after its dated tasks");
    let (before, message) = (l.layout.rows[at - 1].id, l.layout.rows[at].id);
    w.state_mut().execute("tasks.select", json!({"id": before})).unwrap();
    w.run_steps(3);
    testing::key(&mut w, egui::Key::ArrowDown);
    assert_eq!((w.state().session.sel.task, w.state().session.sel.todo_message), (None, Some(message)));
    testing::key(&mut w, egui::Key::ArrowUp);
    assert_eq!((w.state().session.sel.task, w.state().session.sel.todo_message), (Some(before), None));
}

#[test]
fn two_presses_in_a_frame_go_two_rows() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    let l = lists(w.state(), &ctx);
    // From the task before the first message's row: the message's row is one press, the row
    // after it the second, whether a task's or a message's.
    let at = l.layout.rows.iter().position(|r| l.mail.contains_key(&r.id)).unwrap();
    let (before, after) = (l.layout.rows[at - 1].id, l.layout.rows[at + 1].id);
    w.state_mut().execute("tasks.select", json!({"id": before})).unwrap();
    w.run_steps(3);
    for _ in 0..2 {
        for pressed in [true, false] {
            w.input_mut().events.push(egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
    w.run_steps(2);
    assert_eq!(selected_row(w.state()), Some(after));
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

/// The flag of a message the list doesn't show, though it is still selected, never changes unseen.
fn space_leaves(w: &mut testing::Window, id: Id, flag: FlagStatus) {
    w.run_steps(3);
    testing::key(w, egui::Key::Space);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, flag);
}

#[test]
fn space_leaves_a_message_moved_to_deleted_items_alone() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    let s = &w.state().session;
    let account = s.mailbox.message(id).unwrap().account;
    let deleted = s.mailbox.folders.iter().find(|f| f.account == account && f.kind == mailcraft_model::FolderKind::Deleted).map(|f| f.id).unwrap();
    w.state_mut().execute("mail.move", json!({"ids": [id], "folder": deleted})).unwrap();
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Flagged, "it goes to Deleted Items still flagged");
    space_leaves(&mut w, id, FlagStatus::Flagged);
}

#[test]
fn space_leaves_a_message_the_filter_no_longer_shows_alone() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    w.run_steps(3);
    // Active: marked complete, it leaves the list; a second Space doesn't flag it again unseen.
    testing::key(&mut w, egui::Key::Space);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Complete);
    space_leaves(&mut w, id, FlagStatus::Complete);
}

/// Space and then Enter, both pressed and let go of within one frame.
fn space_and_enter_in_a_frame(w: &mut testing::Window) {
    for key in [egui::Key::Space, egui::Key::Enter] {
        for pressed in [true, false] {
            w.input_mut().events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE });
        }
    }
    w.run_steps(2);
}

#[test]
fn enter_in_the_frame_of_a_space_that_took_the_row_away_opens_nothing() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    // Active: Space marks it complete and its row goes, so Enter has nothing to open.
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    w.run_steps(3);
    space_and_enter_in_a_frame(&mut w);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Complete);
    assert_eq!(w.state().windows.len(), 0);
    // All: the row stays, selected, and Enter opens it.
    w.state_mut().execute("view.taskFilter", json!({"value": "all"})).unwrap();
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    w.run_steps(3);
    space_and_enter_in_a_frame(&mut w);
    assert_eq!(w.state().session.mailbox.message(id).unwrap().flag, FlagStatus::Flagged);
    assert_eq!(w.state().windows.len(), 1);
}

#[test]
fn space_leaves_the_message_alone_under_the_tasks_alone_after_undo() {
    let mut w = testing::window("view.tasks");
    let id = flagged(&w)[0];
    w.state_mut().execute("todo.select", json!({"message": id})).unwrap();
    w.state_mut().execute("view.todoList", json!({"value": false})).unwrap();
    // Undo brings the owner's earlier selection back whole; the tasks alone don't show it.
    w.state_mut().session.sel.todo_message = Some(id);
    assert!(w.state().session.view.tasks_only);
    space_leaves(&mut w, id, FlagStatus::Flagged);
}

#[test]
fn with_nothing_selected_two_presses_in_a_frame_go_to_the_second_row() {
    let mut w = testing::window("view.tasks");
    let ctx = w.state().ctx.clone().unwrap();
    w.state_mut().execute("tasks.select", json!({"id": null})).unwrap();
    w.state_mut().execute("todo.select", json!({"message": null})).unwrap();
    w.run_steps(3);
    let second = lists(w.state(), &ctx).layout.rows[1].id;
    for _ in 0..2 {
        for pressed in [true, false] {
            w.input_mut().events.push(egui::Event::Key {
                key: egui::Key::ArrowDown,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
    w.run_steps(2);
    assert_eq!(selected_row(w.state()), Some(second));
}

/// The Start and Due of a task are written as every other date is: in the owner's language.
#[test]
fn a_tasks_dates_are_in_the_owners_language() {
    let _language = crate::i18n::RestoreLanguage::hold();
    for (lang, start, due) in [("en", "Oct 20, 2026", "Oct 28, 2026"), ("de", "20. Okt. 2026", "28. Okt. 2026")] {
        let mut w = testing::window("view.tasks");
        w.state_mut().execute("ui.language", json!({"language": lang})).unwrap();
        let task = json!({"title": "Book the hall", "start": "2026-10-20", "due": "2026-10-28"});
        let id = w.state_mut().execute("tasks.new", task).unwrap()["id"].as_u64().unwrap();
        w.state_mut().execute("tasks.select", json!({"id": id})).unwrap();
        w.run_steps(3);
        let output = w.output();
        let painted: Vec<(&str, f32)> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text) => Some((text.galley.text(), text.pos.x)),
                _ => None,
            })
            .collect();
        // (The row in the list says the due date too: the one meant stands under the start, which
        // only the details say.)
        let x = painted.iter().find(|(said, _)| *said == start).unwrap_or_else(|| panic!("{lang}: {painted:?}")).1;
        assert!(painted.iter().any(|(said, at)| *said == due && (at - x).abs() < 1.0), "{lang}: {painted:?}");
    }
}
