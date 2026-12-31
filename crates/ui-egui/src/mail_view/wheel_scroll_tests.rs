// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mouse wheel's notch moves the message list about three lines, as other desktop programs
//! do; a touchpad's points move it exactly as far as egui is given them (#1513). On Linux and the
//! BSDs the program's `touchpad` plugin multiplies them first (#2763); these windows have none.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

/// The sample mailbox with 60 more messages in the Inbox, so that the list scrolls.
fn window() -> Window {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let inbox = app.session.view.folder;
    for i in 0..60u32 {
        let from = mailcraft_model::Address::new(format!("Sender {i}"), format!("s{i}@example.org"));
        let m = Message {
            folder: inbox,
            subject: format!("Message {i}"),
            from,
            date: NOW - 3600,
            received: NOW - 3600 - i64::from(i),
            ..Default::default()
        };
        app.session.mailbox.add_message(m).unwrap();
    }
    app.session.mailbox_changed();
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1280.0, 800.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    let _ = harness.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    harness.run_steps(3);
    harness
}

/// How far the first row moved up after one wheel event of `delta` in `unit` over the list.
fn moved(unit: egui::MouseWheelUnit, delta: f32) -> f32 {
    let mut harness = window();
    let first = harness.state_mut().session.rows().first().map(|r| r.id).unwrap();
    let before = harness.state().hit.rect("message", first).unwrap();
    harness.event(egui::Event::PointerMoved(before.center()));
    harness.step();
    harness.event(egui::Event::MouseWheel {
        unit,
        delta: vec2(0.0, delta),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Unknown,
    });
    // egui eases a wheel's step over a few frames.
    harness.run_steps(120);
    let after = harness.state().hit.rect("message", first).unwrap();
    before.min.y - after.min.y
}

#[test]
fn a_wheel_notch_scrolls_about_three_lines() {
    let step = moved(egui::MouseWheelUnit::Line, -1.0);
    assert!(step >= 50.0, "one notch moved the list {step} points");
}

#[test]
fn a_touchpad_scrolls_exactly_its_points() {
    let step = moved(egui::MouseWheelUnit::Point, -30.0);
    assert!((step - 30.0).abs() < 0.5, "30 points moved the list {step}");
}

fn touch_scroll(moves: usize, step_points: f32, release_with_last_move: bool) -> (f32, bool) {
    use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};

    let mut harness = window();
    let row = harness.state_mut().session.rows().get(3).unwrap().id;
    let before = harness.state().hit.rect("message", row).unwrap();
    let mut pos = before.center();
    let touch = |pos, phase| Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None };
    harness.event(touch(pos, TouchPhase::Start));
    harness.event(touch(pos, TouchPhase::Cancel));
    harness.step();
    harness.event(Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.extend([
        touch(pos, TouchPhase::Start),
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    harness.step();
    for step in 0..moves {
        pos.y -= step_points;
        harness.input_mut().events.extend([touch(pos, TouchPhase::Move), Event::PointerMoved(pos)]);
        if release_with_last_move && step + 1 == moves {
            harness.input_mut().events.extend([
                touch(pos, TouchPhase::End),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
                Event::PointerGone,
            ]);
        }
        harness.step();
    }
    harness.run_steps(4);
    let after = harness.state().hit.rect("message", row).unwrap();
    (before.min.y - after.min.y, harness.state_mut().session.acting_on() == [row])
}

#[test]
fn a_finger_dragging_a_message_row_scrolls_the_list() {
    let (moved, _) = touch_scroll(4, 25.0, false);
    assert!((moved - 100.0).abs() <= 1.0, "100 points of touch moved the list by {moved} points");
}

#[test]
fn the_last_touch_move_is_applied_once_when_released_in_the_same_frame() {
    let (moved, _) = touch_scroll(4, 25.0, true);
    assert!((moved - 100.0).abs() <= 1.0, "100 points ending in release moved the list by {moved} points");
}

#[test]
fn a_touch_can_start_dragging_and_release_in_the_same_frame() {
    let (moved, selected) = touch_scroll(1, 25.0, true);
    assert!((moved - 25.0).abs() <= 1.0, "25 points ending in release moved the list by {moved} points");
    assert!(!selected, "the drag did not select the row");
}

#[test]
fn a_tap_with_a_little_movement_still_selects_the_message() {
    let (moved, selected) = touch_scroll(1, 1.0, true);
    assert!(moved.abs() < 0.5, "the tap moved the list by {moved} points");
    assert!(selected, "the tap selected the row");
}

/// In the browser a second finger that lands presses again where the first one is, before its own
/// start: the first finger goes on scrolling. A finger that lands anew takes over.
#[test]
fn in_the_browser_a_second_finger_leaves_the_list_to_the_first() {
    use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};

    let touch = |id, pos, phase| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(id), phase, pos, force: None };
    let press = |pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
    let ctx = egui::Context::default();
    let mut active = None;
    let mut read = |events: Vec<Event>| {
        let mut moved = 0.0;
        let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            moved = ui.input(|input| super::ListTouch::read(input, &mut active, true)).0;
        });
        output.textures_delta.clear();
        moved
    };
    let (first, second) = (pos2(50.0, 200.0), pos2(90.0, 300.0));
    assert_eq!(read(vec![press(first), touch(1, first, TouchPhase::Start)]), 0.0);
    let first = pos2(50.0, 180.0);
    assert_eq!(read(vec![touch(1, first, TouchPhase::Move)]), -20.0);
    assert_eq!(read(vec![press(first), touch(2, second, TouchPhase::Start)]), 0.0);
    assert_eq!(read(vec![touch(1, pos2(50.0, 150.0), TouchPhase::Move)]), -30.0);
    assert_eq!(read(vec![touch(2, pos2(90.0, 200.0), TouchPhase::Move)]), 0.0, "the second finger moves nothing");
    // One whose lifting never came: the next that lands has the list.
    assert_eq!(read(vec![press(second), touch(3, second, TouchPhase::Start)]), 0.0);
    assert_eq!(read(vec![touch(3, pos2(90.0, 290.0), TouchPhase::Move)]), -10.0);
}

#[test]
fn a_mouse_still_drags_a_message_with_an_unrelated_touch_held_down() {
    use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};
    use mailcraft_model::FolderKind;

    let mut harness = window();
    let row = harness.state_mut().session.rows().get(3).unwrap().id;
    let mailbox = &harness.state().session.mailbox;
    let account = mailbox.message(row).unwrap().account;
    let archive = mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    let start = harness.state().hit.rect("message", row).unwrap().center();
    let end = harness.state().hit.rect("folder", archive).unwrap().center();
    harness.event(Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase: TouchPhase::Start, pos: end, force: None });
    harness.step();
    harness.event(Event::PointerMoved(start));
    harness.step();
    harness.event(Event::PointerButton { pos: start, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    harness.step();
    harness.event(Event::PointerMoved(start + vec2(-25.0, 0.0)));
    harness.step();
    harness.event(Event::PointerMoved(end));
    harness.step();
    harness.event(Event::PointerButton { pos: end, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    harness.run_steps(3);
    assert_eq!(harness.state().session.mailbox.message(row).unwrap().folder, archive);
}

#[test]
fn a_touch_drag_can_reverse_after_its_starting_row_leaves_view() {
    use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};

    let mut harness = window();
    let rows = harness.state_mut().session.rows();
    let first = rows[3].id;
    let later = rows[9].id;
    let rect = harness.state().hit.rect("message", first).unwrap();
    let mut pos = pos2(rect.center().x, rect.max.y - 5.0);
    let touch = |pos, phase| Event::Touch { device_id: TouchDeviceId(1), id: TouchId(1), phase, pos, force: None };
    harness.event(Event::PointerMoved(pos));
    harness.step();
    harness.input_mut().events.extend([
        touch(pos, TouchPhase::Start),
        Event::PointerMoved(pos),
        Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
    ]);
    harness.step();
    let move_by = |harness: &mut Window, pos: &mut egui::Pos2, dy| {
        pos.y += dy;
        harness.input_mut().events.extend([touch(*pos, TouchPhase::Move), Event::PointerMoved(*pos)]);
        harness.step();
    };
    for _ in 0..14 {
        move_by(&mut harness, &mut pos, -35.0);
    }
    harness.run_steps(4);
    let before = harness.state().hit.rect("message", later).unwrap().min.y;
    assert!(
        harness.state().hit.rect("message", first).is_none(),
        "the starting row should no longer be laid out: {:?}, later row at {before}, touch at {pos:?}",
        harness.state().hit.rect("message", first),
    );
    for _ in 0..2 {
        move_by(&mut harness, &mut pos, 35.0);
    }
    harness.run_steps(4);
    let after = harness.state().hit.rect("message", later).unwrap().min.y;
    assert!(after - before > 30.0, "reversing the drag moved the list by {} points", after - before);
}

#[test]
fn the_web_keeps_scrolling_with_the_first_finger_when_another_touches() {
    use egui::{Event, Modifiers, PointerButton, TouchDeviceId, TouchId, TouchPhase};

    let ctx = egui::Context::default();
    let mut active = None;
    let finger = |id, phase, pos| Event::Touch { device_id: TouchDeviceId(0), id: TouchId(id), phase, pos, force: None };
    let press = |pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE };
    let mut frame = |events| {
        let mut movement = 0.0;
        ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            (movement, _) = ui.input(|input| ListTouch::read(input, &mut active, true));
        })
        .textures_delta
        .clear();
        movement
    };
    let first = pos2(300.0, 400.0);
    let moved = first - vec2(0.0, 25.0);
    frame(vec![press(first), finger(1, TouchPhase::Start, first)]);
    assert_eq!(frame(vec![Event::PointerMoved(moved), finger(1, TouchPhase::Move, moved)]), -25.0);

    // eframe emits a press at the primary finger, then a Start for the changed touch.
    let second = pos2(450.0, 400.0);
    frame(vec![press(moved), finger(2, TouchPhase::Start, second)]);
    let again = moved - vec2(0.0, 25.0);
    assert_eq!(frame(vec![Event::PointerMoved(again), finger(1, TouchPhase::Move, again)]), -25.0);

    // A real mouse press has no paired Touch::Start and takes over from the touch.
    frame(vec![press(second)]);
    assert_eq!(frame(vec![finger(1, TouchPhase::Move, again - vec2(0.0, 25.0))]), 0.0);
}
