// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every way the window mails something goes past one judge ([`crate::agent_gate::send_pressed`] for a
//! button that sends by itself, [`crate::agent_gate::send_question`] for whatever else runs a command).

use mailcraft_engine::agent;
use serde_json::{Value, json};

use crate::agent_gate::mails;
use crate::agent_held_tests::window;
use crate::dialogs::Dialog;

/// The commands that mail something, with the least that makes each do it. One that isn't here fails
/// [`every_command_that_mails_something_is_listed`].
const MAILS: &[(&str, &str)] = &[
    ("account.setAutomaticReplies", r#"{"on": true}"#),
    ("calendar.accept", r#"{"send": true}"#),
    ("calendar.decline", r#"{"send": true}"#),
    ("calendar.forward", r#"{"to": "x@elsewhere.example"}"#),
    ("calendar.newMeeting", r#"{"title": "Plans", "attendees": "x@elsewhere.example", "send": true}"#),
    ("calendar.propose", r#"{"start": "2026-10-16T10:00", "end": "2026-10-16T11:00"}"#),
    ("calendar.respond", r#"{"response": "accept", "send": true}"#),
    ("calendar.tentative", r#"{"send": true}"#),
    ("compose.send", "{}"),
    ("compose.sendLater", r#"{"at": 1}"#),
    ("mail.react", r#"{"emoji": "x"}"#),
    ("mail.sendAgain", r#"{"id": 1}"#),
    ("mail.setSendTime", r#"{"id": 1, "at": 1}"#),
    ("mail.unsubscribe", r#"{"id": 1, "send": true}"#),
    ("ui.unsubscribe", r#"{"message": 1}"#),
    ("ui.unsubscribeMany", r#"{"ids": [1]}"#),
];

fn params(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn every_command_that_mails_something_is_listed() {
    let h = window();
    let app = h.state();
    for (id, with) in MAILS {
        assert!(agent::access(id).is_none() || mails(app, id, &params(with)), "{id} mails nothing");
    }
    // (As it is, and told to send.)
    let missing: Vec<_> = agent::runnable()
        .filter(|id| mails(app, id, &json!({})) || !id.starts_with("calendar.") && mails(app, id, &json!({"send": true})))
        .filter(|id| !MAILS.iter().any(|(listed, _)| listed == id))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

/// Run by the window for an agent's input, each is asked about and does nothing yet.
#[test]
fn each_is_asked_about_when_an_agents_input_runs_it() {
    for (id, with) in MAILS.iter().filter(|(id, _)| agent::access(id).is_some()) {
        let mut h = window();
        let app = h.state_mut();
        app.run("mail.new", json!({"to": "maya@lumen.example", "subject": "The owner's"})).unwrap();
        (app.driven, app.agents_input) = (true, true);
        let said = app.run(id, params(with));
        assert!(matches!(&app.dialog, Some(Dialog::Confirm { command, .. }) if command == id), "{id}: {said:?}");
        assert!(app.session.compose.is_some());
    }
}

/// No part of the window runs one past the judge: by `execute`, or the engine's own `run`.
#[test]
fn no_code_of_the_window_mails_by_itself() {
    // (What is run by a name held in a variable, by file: each was looked at, and mails nothing, or only after
    // the judge: `agent_gate.rs` is where it is, `forms.rs` holds a meeting's Send to it.)
    let by_variable = |line: &str| {
        ["app.execute(", "self.execute(", "app.session.run(", "self.session.run("]
            .iter()
            .flat_map(|call| line.match_indices(call).map(move |(at, _)| &line[at + call.len()..]))
            .any(|rest| !rest.trim_start().starts_with('"'))
    };
    let mut counted = std::collections::BTreeMap::<String, usize>::new();
    for (name, src) in crate::key_chain_tests::sources() {
        let joined = src.split_whitespace().collect::<Vec<_>>().join(" ");
        for (id, _) in MAILS {
            for call in ["execute", "session.run"] {
                let found = joined.contains(&format!("{call}(\"{id}\"")) || joined.contains(&format!("{call}( \"{id}\""));
                // (The request an unsubscribe makes, after the question `ui.unsubscribe` asks.)
                assert!(!found || (name.as_str(), *id) == ("reading/unsubscribe.rs", "mail.unsubscribe"), "{name} runs `{id}` by `{call}`");
            }
        }
        let n = src.lines().filter(|line| by_variable(line)).count();
        if n > 0 {
            counted.insert(name, n);
        }
    }
    let known: std::collections::BTreeMap<String, usize> = KNOWN.iter().map(|(name, n)| (name.to_string(), *n)).collect();
    assert_eq!(counted, known, "a command run by a variable name: see that it can't mail anything past `agent_gate`");
}

const KNOWN: &[(&str, usize)] = &[
    ("account_setup.rs", 10),
    ("agent_gate.rs", 2),
    ("calendar_view.rs", 1),
    ("compose/editor.rs", 4),
    ("control.rs", 2),
    ("dialogs.rs", 1),
    ("files.rs", 3),
    ("find_replace.rs", 1),
    ("forms.rs", 6),
    ("forms/junk.rs", 1),
    ("gnome_accounts.rs", 1),
    ("lib.rs", 3),
    ("pick_item.rs", 1),
    ("reminders.rs", 1),
];
