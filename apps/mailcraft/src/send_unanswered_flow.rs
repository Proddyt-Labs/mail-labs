// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `send_message` of the MCP server, over its bridge and the control port to the window's own gate
//! for agents: the message goes to Drafts when the owner doesn't answer the question about it.

use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use mailcraft_engine::{Session, sample};
use mailcraft_mcp::tools::{Policy, call_tool};
use mailcraft_model::FolderKind;
use mailcraft_ui_egui::{MailApp, Services, agent_gate};
use serde_json::json;

use crate::control_server::{Waits, serve_waiting};

const KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NOW: i64 = 1_791_993_600;

/// An agent sends a message, and `owner` does what becomes of each question the window asks:
/// where the message is after, and what the agent was told.
fn sent_by_an_agent(owner: fn(&mut MailApp)) -> (Vec<FolderKind>, String) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let ctx = egui::Context::default();
    let waits = Waits { first: Duration::from_secs(30), answer: Duration::from_secs(30) };
    let rx = serve_waiting(listener, ctx.clone(), KEY.into(), waits, false);
    let mut app = MailApp::new(Session::at(sample::mailbox(NOW, 0), NOW, 0), Services::default()).with_control(rx);
    app.autosave = false;
    let agent = thread::spawn(move || {
        let mut bridge = mailcraft_mcp::Remote::connect_with_key(&addr, KEY).unwrap();
        let message = json!({"to": "ines@example.org", "subject": "Half past two", "body": "At the usual place."});
        call_tool(&mut bridge, &Policy::default(), "send_message", &message)
    });
    while !agent.is_finished() {
        app.logic(&ctx);
        owner(&mut app);
        thread::sleep(Duration::from_millis(5));
    }
    let answer = agent.join().unwrap();
    assert!(answer.is_error, "{answer:?}");
    assert!(app.session.all_composing().next().is_none(), "nothing half-written is left open");
    let mailbox = &app.session.mailbox;
    let kinds = mailbox.messages.values().filter(|m| m.subject == "Half past two").map(|m| mailbox.folder(m.folder).unwrap().kind).collect();
    (kinds, answer.content[0]["text"].as_str().unwrap().to_string())
}

#[test]
fn a_message_the_owner_wasnt_there_to_answer_about_is_in_drafts() {
    let (kinds, said) = sent_by_an_agent(|app| agent_gate::expire(app, f64::INFINITY));
    assert_eq!(kinds, [FolderKind::Drafts], "{said}");
    assert!(said.contains("didn't answer") && said.contains("nothing was done") && said.contains("in Drafts"), "{said}");
}

#[test]
fn a_message_the_owner_said_no_to_is_closed_and_not_kept() {
    let (kinds, said) = sent_by_an_agent(|app| agent_gate::answer(app, false));
    assert_eq!(kinds, [], "{said}");
    assert!(said.contains("the owner said no") && !said.contains("Drafts"), "{said}");
}
