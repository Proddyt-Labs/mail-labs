// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent's question is answered by hand only once that very question has been on the screen for
//! a while, over everything in its window and with its buttons in one place: by a click that began
//! after that, by a screen reader or with Space, on any of its buttons. An agent changes nothing of
//! that while the owner reads it.

use std::sync::mpsc::Receiver;

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, ViewportId};
use egui_kittest::kittest::{NodeT, Queryable};
use mailcraft_engine::Session;
use serde_json::{Value, json};

use crate::people_view::testing::{self, Window};

/// Frames (1/60 s each) well short of the wait, and well past it.
const SOON: usize = 20;
const LATER: usize = 45;

/// The window with a message being written to people outside, so that all three buttons are there.
fn window() -> Window {
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "avery@lumen.example", "displayName": "Avery Quinn"})).unwrap();
    let mut h = testing::window_on(s.mailbox.clone(), "view.mail");
    let to = "a.one@brightfield.example; b.two@brightfield.example; c.three@brightfield.example; d.four@corvid.example; e.five@corvid.example";
    h.state_mut().execute("mail.new", json!({"to": to, "subject": "Plans"})).unwrap();
    h.run_steps(3);
    h
}

/// An agent asks to send the message. (That the owner said no to it before is another test's:
/// `agent_held_tests.rs`.)
fn ask(h: &mut Window) -> Receiver<Value> {
    h.state_mut().said_no.clear();
    let (req, rx) = crate::control::ControlRequest::new("engine.execute", json!({"command": "compose.send"}));
    let before = h.state().asking.len();
    let _ = crate::control::handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![]));
    assert_eq!(h.state().asking.len(), before + 1);
    rx
}

fn at(h: &Window, button: &str) -> Pos2 {
    h.state().hit.rect(button, 0).unwrap().center()
}

fn button(h: &mut Window, pos: Pos2, pressed: bool) {
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    h.step();
}

/// A click at once, with none of the waiting of `testing::click`.
fn click(h: &mut Window, pos: Pos2) {
    button(h, pos, true);
    button(h, pos, false);
}

fn main_window(h: &mut Window, change: impl FnOnce(&mut egui::ViewportInfo)) {
    change(h.input_mut().viewports.entry(ViewportId::ROOT).or_default());
}

#[test]
fn no_button_answers_a_question_that_just_came_up() {
    for name in ["agentYes", "agentNo", "agentBcc"] {
        let mut h = window();
        let rx = ask(&mut h);
        h.run_steps(4);
        let pos = at(&h, name);
        click(&mut h, pos);
        h.run_steps(SOON);
        click(&mut h, pos);
        assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "{name}: nobody can have read it yet");
        h.run_steps(LATER);
        click(&mut h, pos);
        assert!(h.state().asking.is_empty() && rx.try_recv().is_ok(), "{name}: read, and answered");
    }
}

#[test]
fn a_double_click_answers_one_question_and_the_next_has_its_own_wait() {
    let mut h = window();
    let first = ask(&mut h);
    h.run_steps(LATER);
    let pos = at(&h, "agentNo");
    click(&mut h, pos);
    let second = ask(&mut h);
    click(&mut h, pos);
    assert!(first.try_recv().is_ok());
    assert!(h.state().asking.len() == 1 && second.try_recv().is_err(), "the second click was for the first question");
    h.run_steps(SOON);
    click(&mut h, pos);
    assert!(second.try_recv().is_err());
    h.run_steps(LATER);
    click(&mut h, pos);
    assert!(h.state().asking.is_empty() && second.try_recv().is_ok());
}

#[test]
fn a_press_from_before_the_wait_was_over_answers_nothing_when_it_is_let_go() {
    // Held from the question's first moments.
    let mut h = window();
    let rx = ask(&mut h);
    h.run_steps(2);
    let pos = at(&h, "agentYes");
    button(&mut h, pos, true);
    h.run_steps(LATER - 5);
    button(&mut h, pos, false);
    assert!(h.state().asking.len() == 1 && rx.try_recv().is_err());
    // Pressed on the question before, in the very frame this one took its place.
    h.run_steps(LATER);
    let pos = at(&h, "agentNo");
    click(&mut h, pos);
    assert!(rx.try_recv().is_ok());
    let next = ask(&mut h);
    button(&mut h, pos, true);
    assert_eq!(at(&h, "agentNo"), pos);
    h.run_steps(LATER - 5);
    button(&mut h, pos, false);
    assert!(h.state().asking.len() == 1 && next.try_recv().is_err());
    // A click that began now answers it.
    click(&mut h, pos);
    assert!(next.try_recv().is_ok());
}

#[test]
fn the_wait_starts_again_when_the_window_was_out_of_sight() {
    type Change = fn(&mut Window, bool);
    let ways: [(&str, Change); 4] = [
        ("minimized", |h, away| main_window(h, |v| v.minimized = Some(away))),
        ("covered", |h, away| main_window(h, |v| v.occluded = Some(away))),
        ("hidden", |h, away| h.state_mut().window_hidden = away),
        ("not in front", |h, away| h.input_mut().focused = !away),
    ];
    for (how, change) in ways {
        for read_before in [false, true] {
            let mut h = window();
            if !read_before {
                change(&mut h, true);
            }
            let rx = ask(&mut h);
            h.run_steps(LATER);
            change(&mut h, true);
            h.run_steps(LATER);
            let pos = at(&h, "agentYes");
            change(&mut h, false);
            click(&mut h, pos);
            h.run_steps(SOON);
            click(&mut h, pos);
            assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "{how}, read before: {read_before}");
            h.run_steps(LATER);
            click(&mut h, pos);
            assert!(rx.try_recv().is_ok(), "{how}, read before: {read_before}");
        }
    }
}

/// The system doesn't always say that a window can't be seen: it may just draw no frames.
#[test]
fn the_wait_starts_again_when_no_frame_was_drawn_for_a_while() {
    for frames_before in [2, LATER] {
        let mut h = window();
        let rx = ask(&mut h);
        h.run_steps(frames_before);
        let pos = at(&h, "agentYes");
        let now = h.ctx.input(|i| i.time);
        h.input_mut().time = Some(now + 20.0);
        h.step();
        h.input_mut().time = None;
        click(&mut h, pos);
        h.run_steps(SOON);
        click(&mut h, pos);
        assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "{frames_before} frames before");
        h.run_steps(LATER);
        click(&mut h, pos);
        assert!(rx.try_recv().is_ok(), "{frames_before} frames before");
    }
}

#[test]
fn a_screen_reader_and_space_wait_too() {
    let mut h = window();
    let rx = ask(&mut h);
    h.run_steps(2);
    for name in [tl!("Send Anyway"), tl!("Move to Bcc"), tl!("Don't Send")] {
        h.get_by_role_and_label(Role::Button, name).click_accesskit();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, name).focus();
        h.run_steps(2);
        testing::key(&mut h, Key::Space);
        assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "{name}");
    }
    h.run_steps(LATER);
    assert!(!h.get_by_role_and_label(Role::Button, tl!("Don't Send")).accesskit_node().is_disabled());
    h.get_by_role_and_label(Role::Button, tl!("Don't Send")).click_accesskit();
    h.run_steps(2);
    assert!(h.state().asking.is_empty() && rx.try_recv().is_ok_and(|v| v["ok"] == false));
}

/// Out of sight, the window's logic runs and no frame of it: a short while of that counts too.
#[test]
fn the_wait_starts_again_when_only_the_logic_ran() {
    let mut h = window();
    let rx = ask(&mut h);
    h.run_steps(LATER);
    let pos = at(&h, "agentYes");
    let ctx = h.ctx.clone();
    h.state_mut().window_hidden = true;
    h.state_mut().logic(&ctx);
    h.state_mut().window_hidden = false;
    click(&mut h, pos);
    click(&mut h, pos);
    assert!(h.state().asking.len() == 1 && rx.try_recv().is_err());
    h.run_steps(LATER);
    click(&mut h, pos);
    assert!(rx.try_recv().is_ok());
}

fn on_top(h: &Window) -> bool {
    h.ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).last() == Some(crate::agent_gate::layer()))
}

#[test]
fn a_panel_that_comes_up_is_put_under_the_question() {
    let mut h = window();
    let rx = ask(&mut h);
    h.run_steps(SOON);
    let pos = at(&h, "agentYes");
    h.state_mut().execute("ui.dialog", json!({"name": "syncProgress"})).unwrap();
    h.run_steps(2);
    assert!(h.state().sync_panel.is_some() && on_top(&h));
    // It was over the question for a moment: the wait is a new one.
    h.run_steps(SOON);
    click(&mut h, pos);
    assert!(h.state().asking.len() == 1 && rx.try_recv().is_err());
    h.run_steps(LATER);
    click(&mut h, pos);
    assert!(rx.try_recv().is_ok());
}

#[test]
fn the_time_something_is_over_the_question_does_not_count() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    for order in [egui::Order::Foreground, egui::Order::Tooltip, egui::Order::Debug] {
        let mut h = window();
        let over = Arc::new(AtomicBool::new(true));
        let there = over.clone();
        h.ctx.on_begin_pass(
            "over it",
            Arc::new(move |ui: &mut egui::Ui| {
                let ctx = &ui.ctx().clone();
                if there.load(Ordering::SeqCst) {
                    let layer = egui::LayerId::new(order, egui::Id::unique("over it"));
                    egui::Area::new(layer.id).order(order).fixed_pos(Pos2::new(300.0, 200.0)).show(ctx, |ui| ui.label("over the question"));
                    ctx.move_to_top(layer);
                }
            }),
        );
        h.run_steps(2);
        let rx = ask(&mut h);
        h.run_steps(LATER);
        let pos = at(&h, "agentYes");
        let covered = !on_top(&h);
        over.store(false, Ordering::SeqCst);
        h.step();
        click(&mut h, pos);
        if covered {
            assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "{order:?}");
            h.run_steps(LATER);
            click(&mut h, pos);
        }
        assert!(covered || order == egui::Order::Foreground, "{order:?}: only the question's own order can be under it");
        assert!(rx.try_recv().is_ok(), "{order:?}");
    }
}

#[test]
fn buttons_that_moved_wait_again_and_always_come_to_answer() {
    let mut h = window();
    let rx = ask(&mut h);
    h.run_steps(LATER);
    let before = at(&h, "agentYes");
    // The owner makes the window smaller, step by step, for longer than the wait.
    for n in 0..60u8 {
        h.set_size(egui::vec2(1280.0 - 4.0 * f32::from(n), 800.0));
        h.step();
    }
    let pos = at(&h, "agentYes");
    assert!(before.x - pos.x > 50.0);
    click(&mut h, pos);
    h.run_steps(SOON);
    click(&mut h, pos);
    assert!(h.state().asking.len() == 1 && rx.try_recv().is_err(), "they stand still only since the last of it");
    h.run_steps(LATER);
    click(&mut h, pos);
    assert!(rx.try_recv().is_ok());
}

#[test]
fn a_question_fits_a_small_window_and_is_read_to_its_end_before_a_yes() {
    let mut h = window();
    h.set_size(egui::vec2(360.0, 200.0));
    h.run_steps(3);
    let rx = ask(&mut h);
    h.run_steps(LATER);
    let screen = h.ctx.content_rect();
    for name in ["agentYes", "agentNo", "agentBcc"] {
        assert!(screen.contains_rect(h.state().hit.rect(name, 0).unwrap()), "{name}");
    }
    let (yes, no) = (at(&h, "agentYes"), at(&h, "agentNo"));
    click(&mut h, yes);
    assert!(rx.try_recv().is_err(), "the end of it wasn't on the screen");
    h.input_mut().events.push(Event::PointerMoved(Pos2::new(screen.center().x, 60.0)));
    h.step();
    for _ in 0..20 {
        h.input_mut().events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -200.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        h.step();
    }
    h.run_steps(LATER);
    click(&mut h, yes);
    assert!(rx.try_recv().is_ok());
    // A no needs no reading to the end.
    let rx = ask(&mut h);
    h.run_steps(LATER);
    click(&mut h, no);
    assert!(rx.try_recv().is_ok_and(|v| v["ok"] == false));
}

/// What an agent sends while a question is up, allowed everything in advance: its answer, if any.
fn agents(h: &mut Window, method: &str, params: Value) -> Option<Value> {
    let (req, _rx) = crate::control::ControlRequest::new(method, params);
    let req = req.from_agent(mailcraft_engine::agent::Class::ALL.to_vec());
    match crate::control::handle(h.state_mut(), &egui::Context::default(), &req) {
        crate::control::Outcome::Done(v) => Some(v),
        _ => None,
    }
}

#[test]
fn an_agent_does_not_change_the_window_while_the_owner_is_asked() {
    // (The language is every window's in this process: the other tests wait.)
    let _restore = crate::i18n::RestoreLanguage::hold();
    let changes = [
        ("ui.resize", json!({"width": 900, "height": 600})),
        ("ui.focus", json!({})),
        ("ui.interfaceSize", json!({"value": 120})),
        ("ui.language", json!({"language": "de"})),
        ("ui.theme", json!({"value": "dark"})),
        ("ui.dialog", json!({"name": "syncProgress"})),
        ("ui.closeDialog", json!({})),
        ("view.newWindow", json!({"module": "calendar"})),
        ("mail.new", json!({"subject": "Another"})),
    ];
    let mut h = window();
    let rx = ask(&mut h);
    for (command, params) in &changes {
        let said = agents(&mut h, command, params.clone()).unwrap();
        assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("being asked"), "{command}: {said}");
    }
    // What reads the mailbox still runs.
    assert_eq!(agents(&mut h, "mail.list", json!({})).unwrap()["ok"], true);
    assert!(h.state().sync_panel.is_none() && h.state().windows.is_empty());
    // Once the owner has answered, they run as before.
    h.run_steps(LATER);
    let no = at(&h, "agentNo");
    click(&mut h, no);
    assert!(rx.try_recv().is_ok());
    for (command, params) in changes {
        let said = agents(&mut h, command, params).unwrap();
        assert_eq!(said["ok"], true, "{command}: {said}");
    }
}

/// Frames that take longer than the pause that means "not seen" still come to an answer: what the
/// window spent on them is no pause. In the window itself, whose frames here take a while or not.
#[test]
fn slow_frames_count_and_pauses_do_not() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    let slow = Arc::new(AtomicU64::new(0));
    let takes = slow.clone();
    let mut s = Session::empty();
    s.run("account.add", &json!({"email": "avery@lumen.example", "displayName": "Avery Quinn"})).unwrap();
    let mut app = crate::MailApp::new(s, crate::Services::default());
    app.autosave = false;
    let mut h = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            move |ui, app: &mut crate::MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                std::thread::sleep(std::time::Duration::from_millis(takes.load(Ordering::SeqCst)));
                app.ui(ui);
            },
            app,
        );
    h.run_steps(3);
    let mut now = h.ctx.input(|i| i.time);
    // Each frame is a little over a second after the last one.
    let mut frames = |h: &mut Window, event: fn(Pos2, bool) -> Event, pos: Option<Pos2>| {
        for n in 0..10 {
            now += 1.1;
            h.input_mut().time = Some(now);
            if let Some(pos) = pos.filter(|_| n == 0) {
                h.input_mut().events.push(Event::PointerMoved(pos));
                h.input_mut().events.extend([event(pos, true), event(pos, false)]);
            }
            h.step();
        }
    };
    let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let (req, rx) = crate::control::ControlRequest::new("engine.execute", json!({"command": "file.options", "params": {"clock": "24"}}));
    let _ = crate::control::handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![]));
    assert_eq!(h.state().asking.len(), 1);
    frames(&mut h, press, None);
    let pos = at(&h, "agentYes");
    frames(&mut h, press, Some(pos));
    assert!(rx.try_recv().is_err(), "a second with no frame each time");
    slow.store(200, Ordering::SeqCst);
    frames(&mut h, press, None);
    frames(&mut h, press, Some(pos));
    assert!(rx.try_recv().is_ok(), "frames that take long");
}
