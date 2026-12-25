// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! In the window: over a row of two lines, the quick flag stays at the end of the sender's line
//! and Delete sits under it, at the end of the time's line; the time keeps clear of that column
//! whether the pointer is over the row or not, so nothing moves when it comes.

use egui::{Event, PointerButton, Rect};
use mailcraft_model::Id;
use serde_json::json;

use crate::people_view::testing;

fn hit(w: &testing::Window, kind: &str, id: Id) -> Option<Rect> {
    w.state().hit.rect(kind, id)
}

fn hover(w: &mut testing::Window, at: egui::Pos2) {
    w.input_mut().events.push(Event::PointerMoved(at));
    w.run_steps(3);
}

fn window(one_line: bool) -> (testing::Window, Id) {
    let mut w = testing::window("view.mail");
    // The lane's scroll bar on every system, so the time's place doesn't depend on a Mac's.
    w.state_mut().overlay_scroll_bars = false;
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w.state_mut().execute("view.oneLine", json!({"value": one_line})).unwrap();
    w.run_steps(3);
    let id = w.state_mut().session.rows().get(1).map(|r| r.id).unwrap();
    (w, id)
}

#[test]
fn delete_sits_under_the_flag_on_the_times_line() {
    let (mut w, id) = window(false);
    let row = hit(&w, "message", id).unwrap();
    // Away from the row: where its time is.
    hover(&mut w, egui::pos2(row.center().x, row.min.y - 200.0));
    let time = hit(&w, "messageTime", id).unwrap_or_else(|| panic!("no time on {id}"));
    assert!(hit(&w, "messageDelete", id).is_none());

    hover(&mut w, row.center());
    let flag = hit(&w, "messageFlag", id).unwrap();
    let delete = hit(&w, "messageDelete", id).unwrap();
    // The flag at the end of the sender's line, above the time's.
    assert!(flag.max.x <= row.max.x && flag.max.y <= time.center().y, "{flag:?} {time:?}");
    // Delete in the flag's column, on the time's line, below the flag and not over it.
    assert_eq!((delete.min.x, delete.max.x), (flag.min.x, flag.max.x), "{delete:?} {flag:?}");
    assert!(delete.min.y >= flag.max.y, "{delete:?} {flag:?}");
    assert!(delete.min.y < time.center().y && time.center().y < delete.max.y, "{delete:?} {time:?}");
    assert!(delete.max.y <= row.max.y, "inside its row: {delete:?} {row:?}");
    // Still big enough to hit without aiming.
    for b in [flag, delete] {
        assert!(b.width() >= 18.0 && b.height() >= 16.0, "{b:?}");
    }
    // The time ends where the target's does, before Delete's column, and stays there.
    assert!((time.max.x - (row.max.x - super::TIME_RIGHT)).abs() <= 1.0, "{time:?} {row:?}");
    assert!(time.max.x <= delete.min.x, "{time:?} {delete:?}");
    assert_eq!(hit(&w, "messageTime", id), Some(time), "the time doesn't move under the pointer");

    // Delete does what it says.
    testing::click(&mut w, delete.center(), PointerButton::Primary, 1);
    w.run_steps(2);
    assert!(w.state().session.mailbox.message(id).is_none_or(|m| m.folder != w.state().session.view.folder), "deleted");
}

/// The marks on the sender's line (here a paperclip) stay where they are when the pointer comes
/// onto the row: the quick actions are in the flag's column, right of them.
#[test]
fn the_marks_on_the_senders_line_stay_put_under_the_pointer() {
    let (mut w, _) = window(false);
    let ids: Vec<Id> = w.state_mut().session.rows().iter().map(|r| r.id).collect();
    let row = hit(&w, "message", ids[0]).unwrap();
    hover(&mut w, egui::pos2(row.center().x, row.min.y - 200.0));
    let found = ids.iter().find_map(|&id| hit(&w, "messageAttach", id).map(|at| (id, at)));
    let Some((id, mark)) = found else { panic!("no row with a paperclip is drawn") };
    let row = hit(&w, "message", id).unwrap();

    hover(&mut w, row.center());
    let flag = hit(&w, "messageFlag", id).expect("the pointer is over the row");
    assert_eq!(hit(&w, "messageAttach", id), Some(mark), "the paperclip doesn't move");
    assert!(mark.max.x <= flag.min.x, "{mark:?} {flag:?}");
}

/// In a single line there is no line under the flag: Delete stays beside it.
#[test]
fn in_a_single_line_delete_stays_beside_the_flag() {
    let (mut w, id) = window(true);
    let row = hit(&w, "message", id).unwrap();
    hover(&mut w, row.center());
    let flag = hit(&w, "messageFlag", id).unwrap();
    let delete = hit(&w, "messageDelete", id).unwrap();
    assert_eq!(delete.center().y, flag.center().y);
    assert!(delete.max.x <= flag.min.x, "{delete:?} {flag:?}");
}

/// At rest, the time of a flagged or completed message in a single line ends clear of its mark;
/// one with no mark, and every row of two lines (the mark is on the line above), end it where the
/// column does.
#[test]
fn in_a_single_line_the_time_keeps_clear_of_the_mark() {
    for one_line in [true, false] {
        for command in ["mail.flag", "mail.complete", "mail.clearFlag"] {
            let (mut w, id) = window(one_line);
            w.state_mut().execute("mail.clearFlag", json!({"ids": [id]})).unwrap();
            w.state_mut().execute(command, json!({"ids": [id]})).unwrap();
            let row = hit(&w, "message", id).unwrap();
            hover(&mut w, egui::pos2(row.center().x, row.min.y - 200.0));
            assert!(hit(&w, "messageFlag", id).is_none(), "at rest");
            let time = hit(&w, "messageTime", id).unwrap_or_else(|| panic!("no time on {id}"));
            // The mark, 12 wide, is in the middle of where the quick flag comes.
            hover(&mut w, row.center());
            let mark = hit(&w, "messageFlag", id).unwrap().center().x - 6.0;
            let end = row.max.x - super::TIME_RIGHT;
            if one_line && command != "mail.clearFlag" {
                assert!((time.max.x - end.min(mark - 2.0)).abs() <= 0.01, "{command}: {time:?}, the mark from {mark}");
                assert!(time.max.x < end, "{command}: {time:?} makes room, {end}");
            } else {
                assert!((time.max.x - end).abs() <= 0.01, "one line {one_line}, {command}: {time:?} {end}");
            }
        }
    }
}

/// In the shortest row of two lines (Classic Light, tighter spacing, nothing previewed) Delete
/// still takes its clicks inside its row, under the flag and sharing its edge.
#[test]
fn delete_stays_inside_the_shortest_row() {
    let (mut w, id) = window(false);
    w.state_mut().execute("ui.theme", json!({"value": "classicLight"})).unwrap();
    w.state_mut().execute("view.density", json!({"value": true})).unwrap();
    w.state_mut().execute("view.previewLines", json!({"value": 0})).unwrap();
    w.run_steps(3);
    let row = hit(&w, "message", id).unwrap();
    hover(&mut w, row.center());
    let row = hit(&w, "message", id).unwrap();
    let flag = hit(&w, "messageFlag", id).unwrap();
    let delete = hit(&w, "messageDelete", id).unwrap();
    assert!(delete.max.y <= row.max.y, "inside its row: {delete:?} {row:?}");
    assert_eq!(delete.min.y, flag.max.y, "{delete:?} {flag:?}");
}
