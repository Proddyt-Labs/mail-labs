// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2041: the pane at the window's left has one width in every module, and the dots of the
//! accounts' colours stand in one column at its right.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::people_view::testing;
use crate::tasks_view::{DETAILS_MIN, LIST_MIN, SIDE_MIN};

type Window = egui_kittest::Harness<'static, MailApp>;

/// The sample mailbox with a second account, both with a colour, in a window of its own.
fn window() -> (Window, Id, Id) {
    let mut s = Session::at(mailcraft_engine::sample::mailbox(testing::now(), 0), testing::now(), 0);
    let first = s.mailbox.accounts[0].id;
    let second = s.run("account.add", &json!({"email": "me@second.example"})).unwrap()["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": first, "color": "#2F6FD0"})).unwrap();
    let mut harness = testing::window_on(s.mailbox, "view.mail");
    harness.state_mut().session.driver.set_auto_sync(false);
    let _ = harness.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    harness.run_steps(3);
    (harness, first, second)
}

#[test]
fn the_dots_of_the_accounts_colours_stand_in_one_column() {
    let (harness, first, second) = window();
    let x = |account| harness.state().hit.rect("accountColor", account).unwrap_or_else(|| panic!("no dot for {account}")).center().x;
    assert_eq!(x(first), x(second), "the dots follow the end of the names, not one column");
    // At the pane's right, not beside a name.
    let heading = harness.state().hit.rect("folderHeading", first).unwrap();
    assert!(heading.max.x - x(first) < 30.0, "{} from the pane's right", heading.max.x - x(first));
}

/// The pane at the window's left as it is drawn.
fn side(harness: &Window) -> egui::Rect {
    harness.state().hit.rect("sidePane", 0).expect("the pane at the left is drawn")
}

#[test]
fn the_pane_at_the_left_has_the_same_width_in_every_module() {
    let (mut harness, _, _) = window();
    harness.state_mut().ui.folder_pane_width = 300.0;
    harness.run_steps(3);
    let width = side(&harness).width();
    assert!((width - 300.0).abs() < 1.0, "Mail draws the pane {width} wide");
    for module in ["view.calendar", "view.people", "view.tasks", "view.mail"] {
        harness.state_mut().execute(module, json!({})).unwrap();
        harness.run_steps(3);
        let drawn = side(&harness).width();
        assert!((drawn - width).abs() < 1.0, "{module}: the pane is drawn {drawn} wide, it was {width}");
        let kept = harness.state().ui.folder_pane_width;
        assert!((kept - width).abs() < 1.0, "{module}: the width kept is {kept}, it was {width}");
    }
}

/// A 760 px window in Tasks with the first task's details open, the pane at the left `width` wide
/// for the owner: the pane, the task's row and the details as they are drawn.
fn tasks_beside_details(width: f32) -> (Window, Id, egui::Rect, egui::Rect, egui::Rect) {
    let (mut harness, _, _) = window();
    harness.state_mut().ui.folder_pane_width = width;
    harness.set_size(egui::vec2(760.0, 700.0));
    harness.run_steps(3);
    harness.state_mut().execute("view.tasks", json!({})).unwrap();
    harness.run_steps(3);
    let task = *harness.state().session.mailbox.tasks.keys().next().expect("the sample has tasks");
    harness.state_mut().execute("tasks.select", json!({"id": task})).unwrap();
    harness.run_steps(4);
    let row = harness.state().hit.rect("task", task).expect("the task's row is listed");
    let details = harness.state().hit.rect("taskDetails", task).expect("the task's details are shown");
    let pane = side(&harness);
    (harness, task, pane, row, details)
}

/// The room the list keeps beside a task's details in a window `total` wide (from the pane at the
/// left to the window's right): 320, or what is left once the pane at the left and the details are
/// both at their narrowest.
fn list_room(total: f32) -> f32 {
    LIST_MIN.min(total - SIDE_MIN - DETAILS_MIN)
}

#[test]
fn beside_a_tasks_details_in_a_small_window_the_list_is_no_narrower_than_before() {
    // The owner's width as a new window has it.
    let (_harness, _, pane, _, details) = tasks_beside_details(crate::UiState::default().folder_pane_width);
    let total = details.max.x - pane.min.x;
    let list = details.min.x - pane.max.x;
    // Before #2041 Tasks had a pane of its own at the left, 200 wide, and the details took what
    // was left past 320 for the list, from 260 to 340: the list was what remained.
    let room = total - 200.0;
    let before = room - (room - 320.0).clamp(260.0, 340.0);
    assert!(list >= before, "the list is {list} wide beside the details, {before} before");
    assert!(list >= list_room(total) - 0.5, "the list is {list} wide, it keeps {}", list_room(total));
    // The pane at the left gave way first.
    assert!(pane.width() < 200.0, "the pane at the left is {} wide", pane.width());
}

#[test]
fn beside_a_tasks_details_in_a_small_window_the_list_keeps_room_and_the_owners_width_stays() {
    let (mut harness, _, pane, _, details) = tasks_beside_details(420.0);
    let list = details.min.x - pane.max.x;
    let room = list_room(details.max.x - pane.min.x);
    assert!(list >= room - 0.5, "the list is {list} wide beside the details, it keeps {room}");
    assert_eq!(harness.state().ui.folder_pane_width, 420.0, "the owner's width is kept");
    // Back in Mail, the pane has the owner's width again.
    harness.state_mut().execute("view.mail", json!({})).unwrap();
    harness.run_steps(4);
    let drawn = side(&harness).width();
    assert!((drawn - 420.0).abs() < 1.0, "the pane is {drawn} wide in Mail");
}
