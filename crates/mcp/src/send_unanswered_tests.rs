// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `send_message` when the window doesn't answer the send: the message goes to Drafts, never
//! nowhere. (Over the control port, to the window's own gate: `send_unanswered_flow` of the app.)

use mailcraft_engine::agent::Unanswered;
use mailcraft_engine::model::FolderKind;
use mailcraft_engine::{Session, sample};
use serde_json::{Value, json};

use crate::backend::Backend;
use crate::tools::{Policy, call_tool};

/// A window that is too busy to take in one command, and carries out the others.
struct Busy {
    session: Session,
    over: &'static [&'static str],
    unanswered: Option<Unanswered>,
    /// Somebody else closes the message while the send waits.
    closes: bool,
}

impl Backend for Busy {
    fn call(&mut self, _: &str, params: Value) -> Result<Value, String> {
        let id = params["command"].as_str().unwrap_or_default().to_string();
        self.unanswered = self.over.contains(&id.as_str()).then_some(Unanswered::NotTakenIn);
        if self.unanswered.is_some() {
            if std::mem::take(&mut self.closes) {
                self.session.run("compose.close", &params["params"]).unwrap();
            }
            return Err("it was not carried out".into());
        }
        self.session.run(&id, &params["params"]).map_err(|e| e.to_string())
    }
    fn unanswered(&self) -> Option<Unanswered> {
        self.unanswered
    }
    fn has_ui(&self) -> bool {
        true
    }
    fn describe(&self) -> String {
        "a busy window".into()
    }
}

fn send(over: &'static [&'static str]) -> (Busy, String) {
    send_while(over, false)
}

fn send_while(over: &'static [&'static str], closes: bool) -> (Busy, String) {
    let mut window = Busy { session: Session::new(sample::mailbox(1_791_993_600, 0)), over, unanswered: None, closes };
    let message = json!({"to": "ines@example.org", "subject": "Half past two", "body": "At the usual place."});
    let answer = call_tool(&mut window, &Policy::default(), "send_message", &message);
    assert!(answer.is_error, "{answer:?}");
    let said = answer.content[0]["text"].as_str().unwrap().to_string();
    (window, said)
}

fn folders(window: &Busy) -> Vec<FolderKind> {
    let mailbox = &window.session.mailbox;
    mailbox.messages.values().filter(|m| m.subject == "Half past two").map(|m| mailbox.folder(m.folder).unwrap().kind).collect()
}

#[test]
fn a_message_whose_send_wasnt_answered_is_in_drafts() {
    let (window, said) = send(&["compose.send"]);
    assert_eq!(folders(&window), [FolderKind::Drafts], "{said}");
    assert!(said.contains("was not carried out") && said.contains("in Drafts"), "{said}");
    assert!(window.session.all_composing().next().is_none(), "nothing half-written is left open");
}

/// Nor could it be saved: it stays open, and closing MailCraft puts it in Drafts.
#[test]
fn a_message_that_couldnt_be_saved_either_stays_open() {
    let (window, said) = send(&["compose.send", "compose.saveDraft"]);
    assert_eq!(window.session.all_composing().count(), 1, "{said}");
    assert!(said.contains("couldn't be saved to Drafts") && said.contains("being written"), "{said}");
}

/// It was closed meanwhile, by another program: it isn't said to be open.
#[test]
fn a_message_closed_while_its_send_waited_is_not_said_to_be_open() {
    let (window, said) = send_while(&["compose.send"], true);
    assert!(window.session.all_composing().next().is_none() && folders(&window).is_empty(), "{said}");
    assert!(said.contains("was not carried out") && said.contains("isn't known") && !said.contains("still open"), "{said}");
}
