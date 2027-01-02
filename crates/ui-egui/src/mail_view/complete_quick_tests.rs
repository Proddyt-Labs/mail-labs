// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! In the window: the quick action over a completed message clears its mark, and doesn't flag
//! it again (#2001).

use egui::{Event, PointerButton};
use mailcraft_model::{FlagStatus, Id};
use serde_json::json;

use crate::people_view::testing;

fn flag_of(w: &testing::Window, id: Id) -> FlagStatus {
    w.state().session.mailbox.message(id).map(|m| m.flag).unwrap()
}

/// Moves the pointer over the row of `id`, then clicks its quick flag.
fn click_quick_flag(w: &mut testing::Window, id: Id) {
    let row = w.state().hit.rect("message", id).unwrap().center();
    w.input_mut().events.push(Event::PointerMoved(row));
    w.run_steps(2);
    let flag = w.state().hit.rect("messageFlag", id).unwrap_or_else(|| panic!("no quick flag on {id}")).center();
    testing::click(w, flag, PointerButton::Primary, 1);
    w.run_steps(2);
}

#[test]
fn the_quick_action_over_a_completed_message_clears_its_mark() {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w.run_steps(3);
    let ids: Vec<Id> = w.state_mut().session.rows().iter().map(|r| r.id).take(2).collect();
    let (done, plain) = (ids[0], ids[1]);
    w.state_mut().execute("mail.complete", json!({"ids": [done]})).unwrap();
    w.state_mut().execute("mail.clearFlag", json!({"ids": [plain]})).unwrap();
    w.run_steps(2);
    let selected = w.state().session.sel.messages.clone();

    click_quick_flag(&mut w, done);
    assert_eq!(flag_of(&w, done), FlagStatus::None, "a click clears the check mark, it doesn't flag it again");
    assert_eq!(w.state().session.sel.messages, selected, "the selection is left alone");
    assert!(w.state_mut().session.undo());
    assert_eq!(flag_of(&w, done), FlagStatus::Complete, "Undo puts the check mark back");

    // A message with no mark is flagged, and a flagged one cleared, as before.
    click_quick_flag(&mut w, plain);
    assert_eq!(flag_of(&w, plain), FlagStatus::Flagged);
    click_quick_flag(&mut w, plain);
    assert_eq!(flag_of(&w, plain), FlagStatus::None);
}
