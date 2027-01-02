// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The daily task list under the whole days of the day and week views (#2839).
use super::*;

/// The to-do of the sample mailbox whose title starts with `title`.
fn task(rig: &Rig, title: &str) -> Id {
    rig.app.session.mailbox.tasks.values().find(|t| t.title.starts_with(title)).map(|t| t.id).unwrap_or_else(|| panic!("no to-do \"{title}\""))
}

fn drawn(rig: &Rig, title: &str) -> Option<Rect> {
    rig.app.hit.rect("dueTask", task(rig, title))
}

#[test]
fn the_week_shows_each_to_do_on_the_day_it_is_due() {
    let mut rig = Rig::sample();
    rig.run("view.week", json!({}));
    let release = drawn(&rig, "Write the 4.2 release notes").expect("due on Friday, in view");
    let roadmap = drawn(&rig, "Review the Q4 roadmap draft").expect("due today");
    let lin = drawn(&rig, "Reply to Lin").expect("due tomorrow");
    // Each in its own day's column, in the order of the days.
    assert!(roadmap.center().x < lin.center().x && lin.center().x < release.center().x, "{roadmap:?} {lin:?} {release:?}");
    // The row is above the hours: every timed event starts under it.
    assert!(rig.at("Design review").min.y > roadmap.max.y);
    // Done and undated to-dos aren't there.
    assert!(drawn(&rig, "Renew the studio domain").is_none());
    assert!(drawn(&rig, "Read up on Lisbon").is_none());
}

#[test]
fn a_to_do_due_yesterday_is_on_yesterday() {
    let mut rig = Rig::sample();
    rig.run("view.week", json!({}));
    let late = drawn(&rig, "Submit the September expense report").expect("due yesterday, in view");
    let roadmap = drawn(&rig, "Review the Q4 roadmap draft").unwrap();
    assert!(late.center().x < roadmap.center().x, "{late:?} {roadmap:?}");
    assert!((late.min.y - roadmap.min.y).abs() < 1.0, "the same line of the row");
}

#[test]
fn a_double_click_opens_the_to_do() {
    let mut rig = Rig::sample();
    rig.run("view.day", json!({}));
    let id = task(&rig, "Review the Q4 roadmap draft");
    let at = rig.app.hit.rect("dueTask", id).expect("due today").center();
    rig.click(at, 1);
    assert_eq!(rig.dialog(), None, "one click only points at it");
    rig.click(at, 2);
    assert_eq!(rig.dialog(), Some("editTask"));
}

#[test]
fn a_week_without_to_dos_has_no_row() {
    let mut rig = Rig::sample();
    rig.run("view.week", json!({}));
    let with = rig.at("Design review");
    rig.run("view.next", json!({}));
    rig.run("view.next", json!({}));
    assert!(rig.app.hit.rect("dueTask", task(&rig, "Write the 4.2 release notes")).is_none());
    rig.run("view.previous", json!({}));
    rig.run("view.previous", json!({}));
    // Back on this week the row is there again, and the hours start where they did.
    assert_eq!(rig.at("Design review"), with);
}

#[test]
fn more_to_dos_than_fit_end_in_more_which_opens_tasks() {
    let mut rig = Rig::sample();
    for n in 0..4 {
        let task = mailcraft_model::Task { title: format!("Extra {n}"), due: Some(d(2026, 10, 16)), ..Default::default() };
        rig.app.session.mailbox.add_task(task);
    }
    rig.run("view.week", json!({}));
    // Friday is the sixth day of the week from Sunday, in the first block.
    let more = rig.app.hit.rect("dueTasksMore", 5).expect("+n more on Friday");
    rig.click(more.center(), 1);
    assert_eq!(rig.app.session.view.module, mailcraft_engine::Module::Tasks);
}

#[test]
fn the_month_shows_each_to_do_in_its_day() {
    let mut rig = Rig::sample();
    rig.run("view.month", json!({}));
    let release = drawn(&rig, "Write the 4.2 release notes").expect("due on Friday, in the month");
    let friday = rig.day("day", d(2026, 10, 16)).unwrap();
    assert!(friday.contains(release.center()), "{release:?} in {friday:?}");
    assert!(drawn(&rig, "Renew the studio domain").is_none());
    // A double click opens it.
    rig.click(release.center(), 2);
    assert_eq!(rig.dialog(), Some("editTask"));
}

#[test]
fn a_month_day_with_more_to_dos_than_room_ends_in_more_which_opens_tasks() {
    let mut rig = Rig::sample();
    for n in 0..30 {
        let task = mailcraft_model::Task { title: format!("Extra {n}"), due: Some(d(2026, 10, 16)), ..Default::default() };
        rig.app.session.mailbox.add_task(task);
    }
    rig.run("view.month", json!({}));
    // The month starts on Sunday, September 27: Friday the 16th is the twentieth day.
    let more = rig.app.hit.rect("dueTasksMore", 10_000 + 19).expect("+n more on the 16th");
    assert!(rig.day("day", d(2026, 10, 16)).unwrap().contains(more.center()));
    rig.click(more.center(), 1);
    assert_eq!(rig.app.session.view.module, mailcraft_engine::Module::Tasks);
}

#[test]
fn more_shows_its_to_dos_in_tasks_whatever_tasks_was_filtered_by() {
    let mut rig = Rig::sample();
    for n in 0..4 {
        let task = mailcraft_model::Task { title: format!("Extra {n}"), due: Some(d(2026, 10, 16)), ..Default::default() };
        rig.app.session.mailbox.add_task(task);
    }
    // Tasks was last left showing the completed ones, which these aren't.
    rig.run("view.taskFilter", json!({"value": "completed"}));
    let account = rig.app.session.view.task_account;
    rig.run("view.week", json!({}));
    let more = rig.app.hit.rect("dueTasksMore", 5).expect("+n more on Friday");
    rig.click(more.center(), 1);
    assert_eq!(rig.app.session.view.module, mailcraft_engine::Module::Tasks);
    assert_eq!(rig.app.session.view.task_filter, mailcraft_engine::TaskFilter::Active);
    // Which account Tasks shows is also where new to-dos go, so that stays as it was.
    assert_eq!(rig.app.session.view.task_account, account);
    // A filter that shows them is left as it was.
    rig.run("view.taskFilter", json!({"value": "all"}));
    rig.run("view.calendar", json!({}));
    let more = rig.app.hit.rect("dueTasksMore", 5).expect("+n more on Friday");
    rig.click(more.center(), 1);
    assert_eq!(rig.app.session.view.task_filter, mailcraft_engine::TaskFilter::All);
}
