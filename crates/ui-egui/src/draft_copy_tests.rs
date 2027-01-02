// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A clear copy of a draft left on its server: the window says so, and a yes to closing windows
//! doesn't take it. Invented people.

use mailcraft_engine::Session;
use mailcraft_engine::agent::Class;
use mailcraft_model::{Id, Pending};
use serde_json::{Value, json};

use crate::agent_gate::answer;
use crate::control::{ControlRequest, Outcome};
use crate::people_view::testing;
use crate::{MailApp, Services};

fn agent(a: &mut MailApp, command: &str, params: Value) -> Option<Value> {
    let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    match crate::control::handle(a, &egui::Context::default(), &req.from_agent(Vec::new())) {
        Outcome::Done(v) => Some(v),
        _ => None,
    }
}

/// A draft the owner wrote elsewhere, as an IMAP server has it.
fn server_draft(a: &mut MailApp) -> Id {
    let account =
        a.execute("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("mail.new", json!({"to": "kit@lumen.example", "subject": "Plan", "body": "Written", "account": account})).unwrap();
    let id = a.execute("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    a.execute("compose.close", json!({})).unwrap();
    let folder = a.session.mailbox.message(id).unwrap().folder;
    // (Its listing said that the folder is the account's own.)
    let f = a.session.mailbox.folder_mut(folder).unwrap();
    (f.remote, f.theirs) = ("Drafts".into(), Some(false));
    a.session.mailbox.message_mut(id).unwrap().uid = 7;
    id
}

fn told_to_delete(a: &MailApp) -> bool {
    a.session.mailbox.pending.iter().any(|p| matches!(p, Pending::Delete { uid: 7, .. }))
}

#[test]
fn a_yes_to_closing_windows_doesnt_take_the_servers_copy_of_a_draft() {
    let mut w = testing::window("view.calendar");
    w.state_mut().autosave = false;
    let draft = server_draft(w.state_mut());
    let event = w.state().session.mailbox.events.values().find(|e| !e.title.is_empty() && e.recurrence.is_none()).unwrap().id;
    w.state_mut().run("ui.openWindow", json!({"event": event})).unwrap();
    w.run_steps(4);
    testing::text(&mut w, " (moved)");
    // The agent's own window, with Encrypt turned on by it.
    assert_eq!(agent(w.state_mut(), "ui.openWindow", json!({"message": draft})).unwrap()["ok"], true);
    w.run_steps(4);
    let compose = w.state().session.compose_id().unwrap();
    assert_eq!(agent(w.state_mut(), "compose.encrypt", json!({"value": true, "compose": compose})).unwrap()["ok"], true);
    let (request, reply) = ControlRequest::new("engine.execute", json!({"command": "ui.closeWindow", "params": {"all": true, "save": true}}));
    let out = crate::control::handle(w.state_mut(), &egui::Context::default(), &request.from_agent(Vec::new()));
    assert!(!matches!(out, Outcome::Done(_)), "asked first");
    assert_eq!(w.state().asking.front().unwrap().class, Class::Delete);
    answer(w.state_mut(), true);
    let said = reply.try_recv().unwrap();
    assert_eq!(said["result"]["clearCopyLeft"], true, "{said}");
    assert_eq!(w.state().windows.len(), 0);
    assert!(!told_to_delete(w.state()));
    assert!(w.state().session.mailbox.message(draft).is_some());
}

/// The draft open in the reading pane, with Encrypt turned on by an agent.
fn encrypted_by_agent() -> (MailApp, Id) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let draft = server_draft(&mut a);
    a.execute("mail.editDraft", json!({"id": draft})).unwrap();
    assert_eq!(agent(&mut a, "compose.encrypt", json!({"value": true})).unwrap()["ok"], true);
    a.status_msg = None;
    (a, draft)
}

fn said(a: &MailApp) -> Option<&str> {
    a.status_msg.as_ref().map(|(m, _)| m.as_str())
}

#[test]
fn a_save_that_leaves_the_copy_says_so() {
    let (mut a, _) = encrypted_by_agent();
    a.run("compose.saveDraft", json!({})).unwrap();
    assert_eq!(said(&a), Some(crate::encryption::copy_left_note()));
}

#[test]
fn closing_a_message_says_when_the_save_it_made_left_the_copy() {
    let (mut a, _) = encrypted_by_agent();
    a.execute("compose.close", json!({})).unwrap();
    assert_eq!(said(&a), Some(crate::encryption::copy_left_note()));
}

#[test]
fn selecting_another_message_says_when_the_save_it_made_left_the_copy() {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let draft = server_draft(&mut a);
    a.execute("mail.new", json!({"to": "kit@lumen.example", "subject": "Other"})).unwrap();
    let other = a.execute("compose.saveDraft", json!({})).unwrap()["draft"].as_u64().unwrap();
    a.execute("compose.close", json!({})).unwrap();
    a.execute("mail.editDraft", json!({"id": draft})).unwrap();
    assert_eq!(agent(&mut a, "compose.encrypt", json!({"value": true})).unwrap()["ok"], true);
    a.status_msg = None;
    a.run("mail.select", json!({"id": other})).unwrap();
    assert_eq!(said(&a), Some(crate::encryption::copy_left_note()));
}
