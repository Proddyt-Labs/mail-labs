// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which pages of the window an agent is given a picture of, and the places of the controls: mail,
//! the calendar, people, tasks and the dialogs listed. The owner's own scripts get them all.

use std::sync::Arc;
use std::sync::mpsc::channel;

use serde_json::{Value, json};

use crate::control::{ControlRequest, Outcome, handle};
use crate::dialogs::Dialog;
use crate::people_view::testing::{self, Window};

fn window() -> Window {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.run_steps(3);
    h
}

/// What `ui.screenshot` comes to at once: `None` when a picture is to be taken.
fn shot(h: &mut Window, agent: bool) -> Option<Value> {
    let (req, _rx) = ControlRequest::new("ui.screenshot", json!({}));
    let req = if agent { req.from_agent(Vec::new()) } else { req };
    match handle(h.state_mut(), &egui::Context::default(), &req) {
        Outcome::Done(v) => Some(v),
        Outcome::Screenshot { .. } => None,
        Outcome::Pending => panic!("nobody is asked"),
    }
}

fn items(h: &mut Window, agent: bool) -> usize {
    let (req, _rx) = ControlRequest::new("ui.inspect", json!({}));
    let req = if agent { req.from_agent(Vec::new()) } else { req };
    match handle(h.state_mut(), &egui::Context::default(), &req) {
        Outcome::Done(v) => v["result"]["items"].as_array().unwrap().len(),
        _ => panic!("answered at once"),
    }
}

/// The answer to a screenshot whose picture is taken after `h` ran `meanwhile`.
fn late(h: &mut Window, agent: bool, meanwhile: impl FnOnce(&mut Window)) -> Value {
    let (tx, reply) = channel();
    let asked = agent.then_some(h.state().epoch);
    h.state_mut().pending_shots.push((99, None, true, tx, f64::MAX, asked));
    meanwhile(h);
    let app = h.state_mut();
    app.shot_images.lock().unwrap().push((99, Arc::new(egui::ColorImage::example())));
    app.collect_screenshots();
    reply.try_recv().expect("answered")
}

fn refused(h: &mut Window, page: &str) {
    let said = shot(h, true).unwrap_or_else(|| panic!("{page}: an agent is given a picture"));
    assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("Go back to Mail"), "{page}: {said}");
    assert!(shot(h, false).is_none(), "{page}: the owner's script gets it");
    assert_eq!(items(h, true), 0, "{page}");
    assert!(items(h, false) > 0, "{page}");
    assert_eq!(late(h, true, |h| h.run_steps(2))["ok"], false, "{page}");
    assert_eq!(late(h, false, |h| h.run_steps(2))["ok"], true, "{page}");
}

fn given(h: &mut Window, page: &str) {
    assert!(shot(h, true).is_none() && shot(h, false).is_none(), "{page}");
    assert!(items(h, true) > 0, "{page}");
    assert_eq!(late(h, true, |h| h.run_steps(2))["ok"], true, "{page}");
}

#[test]
fn mail_the_calendar_people_and_tasks_are_given_as_before() {
    let mut h = window();
    for module in ["view.mail", "view.calendar", "view.people", "view.tasks"] {
        h.state_mut().execute(module, json!({})).unwrap();
        h.run_steps(3);
        given(&mut h, module);
    }
    h.state_mut().execute("view.mail", json!({})).unwrap();
    let message = h.state().session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    h.state_mut().execute("ui.openWindow", json!({"message": message})).unwrap();
    h.state_mut().execute("mail.new", json!({"subject": "Plans"})).unwrap();
    h.state_mut().execute("ui.dialog", json!({"name": "syncProgress"})).unwrap();
    h.run_steps(5);
    given(&mut h, "messages open, and Send/Receive Progress");
    h.state_mut().execute("ui.closeDialog", json!({})).unwrap();
    for name in ["event", "contact", "task", "goToDate", "about", "commands"] {
        h.state_mut().execute("ui.dialog", json!({"name": name})).unwrap();
        h.run_steps(5);
        assert!(h.state().dialog.is_some(), "{name}");
        given(&mut h, name);
        h.state_mut().set_dialog(None);
        h.run_steps(3);
    }
}

#[test]
fn no_page_of_file_is_given() {
    let mut h = window();
    for (page, ..) in crate::backstage::PAGES {
        h.state_mut().execute("ui.backstage", json!({"value": true, "page": page})).unwrap();
        h.run_steps(3);
        refused(&mut h, page);
    }
    h.state_mut().execute("ui.backstage", json!({"value": false})).unwrap();
    h.run_steps(3);
    given(&mut h, "back in Mail");
}

#[test]
fn dialogs_about_settings_accounts_and_what_the_owner_typed_are_not_given() {
    let mut h = window();
    for name in ["rules", "junkOptions", "account", "reportProblem"] {
        h.state_mut().execute("ui.dialog", json!({"name": name})).unwrap();
        h.run_steps(3);
        assert!(h.state().dialog.is_some(), "{name}");
        refused(&mut h, name);
        h.state_mut().set_dialog(None);
        h.run_steps(3);
    }
    let account = h.state().session.mailbox.accounts[0].id;
    let password = Dialog::Password { account, password: Default::default(), shown: false, outgoing: false, asked_for: None };
    let subscribe = Dialog::Subscribe { address: "https://calendar.example/secret".into(), name: String::new(), error: String::new(), offer: None };
    // One that is new, which nobody has listed.
    let new = Dialog::Report { name: "addedLater", title: "New".into(), lines: vec!["New".into()] };
    for dialog in [password, subscribe, new] {
        let name = dialog.name();
        h.state_mut().dialog = Some(dialog);
        h.run_steps(3);
        refused(&mut h, name);
        h.state_mut().dialog = None;
        h.run_steps(3);
    }
    h.state_mut().secret_at = f64::NEG_INFINITY;
    given(&mut h, "no dialog");
}

/// A picture that was asked for before the page came up isn't given, nor one of a window the page
/// has gone from since.
#[test]
fn a_page_that_came_up_while_the_picture_was_waiting_counts() {
    let mut h = window();
    let open = |h: &mut Window, value: bool| {
        h.state_mut().execute("ui.backstage", json!({"value": value, "page": "options"})).unwrap();
        h.run_steps(3);
    };
    assert_eq!(late(&mut h, true, |h| open(h, true))["ok"], false);
    open(&mut h, false);
    let gone = |h: &mut Window| {
        open(h, true);
        open(h, false);
    };
    let said = late(&mut h, true, gone);
    assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("Go back to Mail"), "{said}");
    assert_eq!(late(&mut h, false, gone)["ok"], true);
    // And one still to be taken isn't taken.
    let (tx, requests) = channel();
    h.state_mut().control_rx = Some(requests);
    let (req, reply) = ControlRequest::new("ui.screenshot", json!({}));
    tx.send(req.from_agent(Vec::new())).unwrap();
    h.step();
    assert!(reply.try_recv().is_err() && h.state().queued_shots.len() == 1);
    h.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    for q in &mut h.state_mut().queued_shots {
        q.1 = f64::MAX;
    }
    h.run_steps(4);
    for q in &mut h.state_mut().queued_shots {
        q.1 = 0.0;
    }
    h.step();
    assert_eq!(reply.try_recv().expect("answered")["ok"], false);
    assert!(h.state().pending_shots.is_empty());
}

/// A list, a menu or anything else that came over the window and isn't known is not in a picture.
#[test]
fn what_is_open_over_the_window_is_not_given() {
    for order in [egui::Order::Middle, egui::Order::Foreground, egui::Order::Debug] {
        let mut h = window();
        h.ctx.on_begin_pass(
            "new",
            Arc::new(move |ui: &mut egui::Ui| {
                let ctx = &ui.ctx().clone();
                egui::Area::new(egui::Id::unique("added later")).order(order).fixed_pos(egui::pos2(300.0, 200.0)).show(ctx, |ui| ui.label("new"));
            }),
        );
        assert_eq!(late(&mut h, true, |h| h.run_steps(3))["ok"], false, "{order:?}");
        assert_eq!(items(&mut h, true), 0, "{order:?}");
        assert_eq!(late(&mut h, false, |h| h.run_steps(3))["ok"], true, "{order:?}");
    }
    let mut h = window();
    h.state_mut().ui.tab = "Home".into();
    h.run_steps(3);
    let menu = h.state().hit.rect("ribbonMenu", crate::ribbon::hit_id("mail.new")).unwrap().center();
    let said = late(&mut h, true, |h| testing::click(h, menu, egui::PointerButton::Primary, 1));
    assert!(egui::Popup::is_any_open(&h.ctx));
    assert_eq!(said["ok"], false);
}
