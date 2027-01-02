// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent's question nobody answers is a no that reaches the agent, though the window is
//! minimized and draws nothing: it runs out in the frame's logic, which runs then, and not only
//! when the question is drawn. Else the agent hears only the control channel's "timeout" while
//! the question stays in the window.

use mailcraft_engine::Session;
use serde_json::json;

use super::*;
use crate::control::ControlRequest;

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), crate::Services::default());
    app.autosave = false;
    app
}

/// An agent asks to delete a message for good, which the owner is asked about.
fn ask(app: &mut MailApp) -> std::sync::mpsc::Receiver<Value> {
    let id = app.session.mailbox.messages.values().map(|m| m.id).min().unwrap();
    let (request, answer) = ControlRequest::new("engine.execute", json!({"command": "mail.deletePermanently", "params": {"ids": [id]}}));
    let request = request.from_agent(Vec::new());
    assert!(matches!(screen(app, &request, &[]), Some(Outcome::Pending)));
    answer
}

#[test]
fn a_question_runs_out_without_being_drawn() {
    let mut app = app();
    let ctx = egui::Context::default();
    let answer = ask(&mut app);
    // Not yet: it stays, and nothing is said.
    tick(&mut app, &ctx);
    assert_eq!(app.asking.len(), 1);
    assert!(answer.try_recv().is_err());
    // Its time is up: the agent hears that nobody answered, and the question goes.
    app.asking[0].deadline = 0.0;
    tick(&mut app, &ctx);
    assert!(app.asking.is_empty());
    let said = answer.try_recv().unwrap();
    assert_eq!(said["ok"], false);
    assert!(said["error"].as_str().unwrap().contains("in time"), "{said}");
}

#[test]
fn the_frames_logic_runs_a_question_out() {
    let mut app = app();
    let ctx = egui::Context::default();
    let answer = ask(&mut app);
    app.asking[0].deadline = 0.0;
    // (The logic of a frame alone, as when the window is minimized: nothing is drawn.)
    app.logic(&ctx);
    assert!(app.asking.is_empty());
    assert!(answer.try_recv().unwrap()["error"].as_str().unwrap().contains("in time"));
}
