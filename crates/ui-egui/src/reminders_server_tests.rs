// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The reminders window's Dismiss and Snooze, told to the server that keeps a Microsoft
//! account's events (#2860), and never by an agent. Everyone and everything is invented.

use mailcraft_engine::Session;
use mailcraft_engine::cmd::remote::apply_events;
use mailcraft_model::remote::{EventsDownload, RemoteEvent};
use mailcraft_model::remote_reminders::ReminderDo;
use mailcraft_model::{Id, Mailbox};
use mailcraft_time::{Date, DateTime, Timestamp};
use serde_json::json;

use crate::{MailApp, Services};

/// An instant, by the clock in UTC, in October 2026.
fn at(day: u8, hour: u8, minute: u8) -> Timestamp {
    DateTime::new(Date::new(2026, 10, day).unwrap(), hour, minute, 0).unwrap().to_timestamp(0)
}

/// Wednesday the 14th, 08:50 in a zone four hours behind UTC.
const OFFSET: i32 = -240;

struct Rig {
    app: MailApp,
    /// "Budget review" at nine here, kept by a Microsoft account's server.
    served: Id,
    /// "Walk" at nine here, kept on this computer only.
    local: Id,
}

fn rig() -> Rig {
    let now = at(14, 12, 50);
    let mut s = Session::at(Mailbox::with_local_account("Ann", "ann@example.org"), now, OFFSET);
    let walk = json!({"title": "Walk", "start": "2026-10-14T09:00", "end": "2026-10-14T09:30", "reminder": 15});
    let local = s.run("calendar.new", &walk).unwrap()["id"].as_u64().unwrap();
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let start = at(14, 13, 0);
    let budget = RemoteEvent {
        id: "AAMkBudget-1=".into(),
        change_key: "ck-1".into(),
        title: "Budget review".into(),
        start,
        end: start + 1_800,
        reminder_minutes: Some(15),
        ..Default::default()
    };
    let download = EventsDownload {
        account,
        email: "ada@example.org".into(),
        from: at(1, 0, 0),
        to: at(31, 0, 0),
        complete: true,
        events: vec![budget],
        ..Default::default()
    };
    apply_events(&mut s, &download).unwrap();
    let served = s.mailbox.events.values().find(|e| e.origin.id == "AAMkBudget-1=").unwrap().id;
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    super::refresh(&mut app);
    let showing: Vec<Id> = app.reminders.showing.iter().map(|r| r.event).collect();
    assert!(showing.contains(&served) && showing.contains(&local), "both are due: {showing:?}");
    Rig { app, served, local }
}

#[test]
fn the_owners_dismiss_all_reaches_the_server_for_the_servers_events_alone() {
    let Rig { mut app, served, .. } = rig();
    app.execute("ui.dismissReminder", json!({"all": true})).unwrap();
    assert!(app.reminders.showing.is_empty());
    assert_eq!(app.ui.dismissed_reminders.len(), 2, "both are dismissed here");
    // The server is told of its own event's; the walk is nobody's but this computer's.
    let waiting = &app.session.mailbox.reminder_actions;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!((waiting[0].action, waiting[0].remote.as_str()), (ReminderDo::Dismiss, "AAMkBudget-1="));
    assert!(app.session.mailbox.event(served).is_some());
}

#[test]
fn the_owners_snooze_of_one_reminder_reaches_the_server() {
    let Rig { mut app, served, local } = rig();
    let now = app.session.now();
    app.execute("ui.snoozeReminders", json!({"minutes": 10, "event": served, "occurrence": "2026-10-14T09:00:00"})).unwrap();
    let waiting = &app.session.mailbox.reminder_actions;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!((waiting[0].action, waiting[0].until), (ReminderDo::Snooze, now + 600));
    // One kept here only is put off here only.
    app.execute("ui.snoozeReminders", json!({"minutes": 10, "event": local, "occurrence": "2026-10-14T09:00:00"})).unwrap();
    assert_eq!(app.session.mailbox.reminder_actions.len(), 1);
    assert!(app.reminders.showing.is_empty());
}

/// benandez on #2863: closing the window is no answer to a reminder. What it shows is put off on
/// this computer alone, or every device of the owner's would ring again five minutes later, also
/// for what they had put off for longer there; and an answer that waits stays as it was given.
#[test]
fn closing_the_window_puts_off_here_alone() {
    let Rig { mut app, served, .. } = rig();
    let ctx = egui::Context::default();
    super::lock(&app.reminders.shared).actions.push(super::Action::Close);
    super::apply(&mut app, &ctx);
    assert!(app.reminders.showing.is_empty(), "the window closes");
    assert_eq!((app.reminders.snoozed.len(), app.ui.dismissed_reminders.len()), (2, 0), "both come up again here");
    assert!(app.session.mailbox.reminder_actions.is_empty(), "nothing waits for the server");
    // The window's Snooze All is the owner's answer: the server is told, and closing the window
    // later changes nothing of it.
    app.reminders.snoozed.clear();
    super::refresh(&mut app);
    super::lock(&app.reminders.shared).actions.push(super::Action::Snooze(60));
    super::apply(&mut app, &ctx);
    let told = app.session.mailbox.reminder_actions.clone();
    assert_eq!(told.iter().map(|a| (a.action, a.remote.as_str())).collect::<Vec<_>>(), [(ReminderDo::Snooze, "AAMkBudget-1=")]);
    app.reminders.snoozed.clear();
    super::refresh(&mut app);
    assert!(app.reminders.showing.iter().any(|r| r.event == served));
    super::lock(&app.reminders.shared).actions.push(super::Action::Close);
    super::apply(&mut app, &ctx);
    assert_eq!(app.session.mailbox.reminder_actions, told);
}

#[test]
fn an_agent_neither_dismisses_nor_snoozes_and_nothing_reaches_the_server() {
    let Rig { mut app, .. } = rig();
    for (command, params) in [
        ("ui.dismissReminder", json!({"all": true})),
        ("ui.snoozeReminders", json!({"minutes": 10})),
        ("calendar.dismissReminder", json!({"event": 1})),
        ("calendar.snoozeReminder", json!({"event": 1, "minutes": 10})),
    ] {
        let (request, _answer) = crate::ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
        let request = request.from_agent(Vec::new());
        let Some(crate::control::Outcome::Done(reply)) = crate::agent_gate::screen(&mut app, &request, &[]) else { panic!("settled by the gate") };
        assert_ne!(reply["ok"], true, "{command}: {reply}");
    }
    assert!(app.session.mailbox.reminder_actions.is_empty());
    assert!(app.ui.dismissed_reminders.is_empty());
    assert_eq!(app.reminders.showing.len(), 2, "still showing");
}
