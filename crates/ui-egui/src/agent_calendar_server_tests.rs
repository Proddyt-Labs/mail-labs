// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An agent connected to the window copies an appointment of the owner's into a calendar on
//! another account's server, or redoes such a copy: the window asks, a yes
//! makes the copy the question named, and a no makes none.

use std::sync::mpsc::Receiver;

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Access, Class};
use mailcraft_engine::cmd::remote::{apply_calendars, event_upload};
use mailcraft_model::remote::{CalendarsDownload, RemoteCalendar};
use mailcraft_model::{Id, Rights};
use serde_json::{Value, json};

use crate::agent_gate::answer;
use crate::control::{ControlRequest, Outcome};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

/// The window over a mailbox with the owner's private appointment on this computer, and an
/// account whose server keeps a calendar: the window, the appointment, the calendar, the account.
fn app() -> (MailApp, Id, Id, Id) {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let email = "me@employer.example";
    let account = a.execute("account.add", json!({"email": email, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let work = RemoteCalendar { id: "w-main".into(), name: "Work".into(), main: true, rights: Rights::Edit, ..Default::default() };
    let down = CalendarsDownload { account, email: email.into(), complete: true, calendars: vec![work], refused: vec![] };
    apply_calendars(&mut a.session, &down).unwrap();
    let calendar = a.session.mailbox.calendars.iter().find(|c| c.origin.account == account).unwrap().id;
    let own = a.session.mailbox.calendars.iter().find(|c| c.origin.is_local()).unwrap().id;
    let made = a.execute("calendar.new", json!({"title": "Clinic visit", "start": "2026-12-01T08:00", "calendar": own, "private": true}));
    let event = made.unwrap()["id"].as_u64().unwrap();
    a.session.mailbox.event_mut(event).unwrap().private = true;
    (a, event, calendar, account)
}

/// `command` sent by an agent that was allowed nothing in advance: its answer, when it has one.
fn as_agent(a: &mut MailApp, command: &str, params: Value) -> (Option<Value>, Receiver<Value>) {
    let (req, rx) = ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
    let out = crate::control::handle(a, &egui::Context::default(), &req.from_agent(Vec::new()));
    (if let Outcome::Done(v) = out { Some(v) } else { None }, rx)
}

/// The titles going up to `account`'s server at the next Send/Receive.
fn uploads(a: &MailApp, account: Id) -> Vec<String> {
    event_upload(&a.session, account).map(|up| up.ops.iter().filter_map(|op| op.fields.title.clone()).collect()).unwrap_or_default()
}

/// The agent's `command` is asked about, naming the appointment and the account, and has done
/// nothing yet; then the owner answers. What the agent is told.
fn asked(a: &mut MailApp, command: &str, params: Value, account: Id, yes: bool) -> Value {
    let (now, rx) = as_agent(a, command, params);
    assert!(now.is_none(), "{command} is asked about: {now:?}");
    let question = a.asking.front().unwrap();
    assert_eq!(question.class, Class::Send);
    for named in ["Clinic visit", "(marked Private)", "me@employer.example"] {
        assert!(question.what.contains(named), "{named}: {}", question.what);
    }
    assert!(uploads(a, account).is_empty(), "nothing before the answer");
    answer(a, yes);
    rx.try_recv().unwrap()
}

#[test]
fn a_yes_makes_the_copy_and_a_no_makes_none() {
    for yes in [true, false] {
        let (mut a, event, calendar, account) = app();
        let params = json!({"id": event, "start": "2026-12-02T08:00", "calendar": calendar});
        let reply = asked(&mut a, "calendar.copy", params, account, yes);
        assert_eq!(reply["ok"], yes, "{reply}");
        assert_eq!(uploads(&a, account), if yes { vec!["Clinic visit"] } else { vec![] });
        assert!(a.session.mailbox.event(event).is_some_and(|e| e.origin.is_local()), "the original stays on this computer");
    }
}

#[test]
fn a_redo_of_a_copy_the_owner_took_back_waits_for_the_yes() {
    for yes in [true, false] {
        let (mut a, event, calendar, account) = app();
        a.execute("calendar.copy", json!({"id": event, "start": "2026-12-02T08:00", "calendar": calendar})).unwrap();
        a.execute("edit.undo", json!({})).unwrap();
        let reply = asked(&mut a, "edit.redo", json!({}), account, yes);
        assert_eq!(reply["ok"], yes, "{reply}");
        assert_eq!(uploads(&a, account), if yes { vec!["Clinic visit"] } else { vec![] });
    }
}

/// The window's own commands about the calendar, a drop or a paste, and why an agent can't put an
/// appointment on another account's server with one. (The engine's are listed in its
/// `calendar_copy_edit_onto_server_tests`.)
const WINDOW: &[(&str, &str)] = &[
    ("ui.allowSharedCalendars", "opens a sign-in's page, and is always asked about"),
    ("ui.calendarCopy", NEVER),
    ("ui.calendarCut", NEVER),
    ("ui.calendarPaste", NEVER),
    ("ui.checkCalendar", "makes an appointment of its own, and is always asked about"),
    ("ui.dropOnModule", "opens a new appointment filled in from a message, unsaved"),
    ("ui.eventWindow", "saving or sending the window's appointment is asked about as a send"),
    ("ui.joinMeeting", "opens a link"),
    ("ui.toggleCalendarGroup", "folds a heading"),
];

const NEVER: &str = "is never an agent's to run";

#[test]
fn every_window_command_about_the_calendar_is_listed_with_why_it_puts_nothing_on_a_server() {
    let about = |id: &str| ["calendar", "event", "meeting", "appointment", "drop", "paste"].iter().any(|word| id.to_lowercase().contains(word));
    let there: Vec<&str> = crate::UI_COMMANDS.iter().map(|c| c.0).filter(|id| about(id)).collect();
    let missing: Vec<&&str> = there.iter().filter(|id| !WINDOW.iter().any(|(listed, _)| listed == *id)).collect();
    assert!(missing.is_empty(), "say in WINDOW why an agent can't put an appointment on another account's server with these: {missing:?}");
    for (id, why) in WINDOW {
        assert!(there.contains(id), "{id} is no command");
        assert_eq!(agent::access(id) == Some(Access::Never), *why == NEVER, "{id}");
    }
}
