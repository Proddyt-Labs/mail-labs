// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A window of the system an agent opens while the main window is minimized (#1224): the backend
//! can't make it then (it never runs the callback, and egui panics), so it waits, open, until the
//! main window is on screen. So does one opened while the host has the main window in the tray
//! (#2767), which the system reports as neither minimized nor covered on Windows and X11; one the
//! owner opened asks for the main window back.

use std::cell::Cell;
use std::rc::Rc;

use mailcraft_engine::Session;
use mailcraft_engine::agent::Class;
use serde_json::json;

use crate::control::{ControlRequest, Outcome};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

/// A backend that makes a window only when asked from a main window that is on screen, as the
/// real one does; asked at any other time it does nothing, and egui's `expect` panics.
fn backend(asked: &Rc<Cell<u32>>) -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let asked = asked.clone();
    let made = Cell::new(false);
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        asked.set(asked.get() + 1);
        // A window that exists is shown whatever the main one does; one that doesn't is made only
        // from a main window that is on screen.
        if !made.get() && ctx.input(|i| i.viewport().visible()) == Some(false) {
            return;
        }
        made.set(true);
        let mut input = egui::RawInput { viewport_id: viewport.ids.this, ..Default::default() };
        input.viewports.insert(viewport.ids.this, egui::ViewportInfo::default());
        ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
    });
    ctx
}

fn frame(ctx: &egui::Context, app: &mut MailApp, minimized: bool) {
    let mut input = egui::RawInput::default();
    let info = egui::ViewportInfo { minimized: Some(minimized), occluded: Some(false), ..Default::default() };
    input.viewports.insert(egui::ViewportId::ROOT, info);
    ctx.run_ui(input, |ui| super::show(app, ui.ctx())).textures_delta.clear();
}

#[test]
fn a_window_opened_while_the_main_window_is_minimized_waits_for_it() {
    let asked = Rc::new(Cell::new(0));
    let ctx = backend(&asked);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    app.execute("ui.openWindow", json!({"message": message})).unwrap();
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, true);
    }
    assert_eq!(asked.get(), 0, "the backend is not asked for a window while the main one is minimized");
    assert!(!app.windows.is_empty(), "the window is still open");
    // Restored: it is made, once.
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert!(asked.get() >= 1);
    // Made, it goes on being shown if the main window is minimized again.
    let before = asked.get();
    frame(&ctx, &mut app, true);
    assert!(asked.get() > before);
}

/// A backend as [`backend`], for a main window the host has put away in the tray: the system
/// reports nothing of it, and a window is made only once `hidden` is clear.
fn tray_backend(asked: &Rc<Cell<u32>>, hidden: &Rc<Cell<bool>>) -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let (asked, hidden) = (asked.clone(), hidden.clone());
    let made = Cell::new(false);
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        asked.set(asked.get() + 1);
        if !made.get() && hidden.get() {
            return;
        }
        made.set(true);
        let mut input = egui::RawInput { viewport_id: viewport.ids.this, ..Default::default() };
        input.viewports.insert(viewport.ids.this, egui::ViewportInfo::default());
        ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).textures_delta.clear();
    });
    ctx
}

#[test]
fn a_window_opened_while_the_main_window_is_in_the_tray_waits_for_it() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": "mail.reply", "params": {"id": message}}));
    let Outcome::Done(said) = crate::control::handle(&mut app, &egui::Context::default(), &req.from_agent(Class::ALL.to_vec())) else {
        panic!("the agent's reply was not done")
    };
    let compose = said["result"]["compose"].as_u64().unwrap();
    assert!(app.windows.of_compose(compose).is_some(), "the reply has a window");
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert_eq!(asked.get(), 0, "the backend is not asked for a window while the main one is in the tray");
    assert!(!app.windows.is_empty(), "the window is still open");
    assert!(!app.wants_main, "an agent's window does not bring the main window back");
    let (req, _rx) = ControlRequest::new(
        "engine.execute",
        json!({"command": "compose.set", "params": {"compose": compose, "subject": "Written while it waited"}}),
    );
    assert!(matches!(crate::control::handle(&mut app, &egui::Context::default(), &req.from_agent(Class::ALL.to_vec())), Outcome::Done(_)));
    assert_eq!(app.session.composing_by_id(compose).map(|c| c.subject.as_str()), Some("Written while it waited"));
    // Out of the tray: it is made.
    app.in_tray = false;
    hidden.set(false);
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert!(asked.get() >= 1);
}

#[test]
fn a_window_the_owner_opened_asks_for_the_main_window_back_from_the_tray() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    app.ui.replies_in_window = true;
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    let compose = app.run("mail.reply", json!({"id": message})).unwrap()["compose"].as_u64().unwrap();
    assert!(app.windows.of_compose(compose).is_some(), "the reply has a window");
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert_eq!(asked.get(), 0);
    assert!(app.wants_main, "the owner's window waits for the main window and says so");
}

#[test]
fn an_agents_message_window_waits_in_the_tray_without_asking_for_the_main_window() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": "ui.openWindow", "params": {"message": message}}));
    assert!(matches!(crate::control::handle(&mut app, &egui::Context::default(), &req.from_agent(Class::ALL.to_vec())), Outcome::Done(_)));
    assert!(!app.windows.is_empty());
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert_eq!(asked.get(), 0, "it waits");
    assert!(!app.wants_main, "an agent's window does not bring the main window out of the tray");
}

#[test]
fn a_window_the_owner_opened_asks_for_the_main_window_once() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    app.run("ui.openWindow", json!({"message": message})).unwrap();
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert!(app.wants_main, "the owner's window asks");
    app.wants_main = false;
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert!(!app.wants_main, "and does not ask again while it waits");
}

#[test]
fn an_appointment_an_agent_drops_on_the_calendar_waits_in_the_tray_without_asking_for_the_main_window() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    let (req, _rx) = ControlRequest::new("engine.execute", json!({"command": "ui.dropOnModule", "params": {"module": "calendar", "ids": [message]}}));
    assert!(matches!(crate::control::handle(&mut app, &egui::Context::default(), &req.from_agent(Class::ALL.to_vec())), Outcome::Done(_)));
    assert!(!app.windows.is_empty(), "the appointment has a window");
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert_eq!(asked.get(), 0, "it waits");
    assert!(!app.wants_main, "an agent's appointment does not bring the main window out of the tray");
}

#[test]
fn a_window_the_control_channel_s_input_opens_waits_in_the_tray_without_asking_for_the_main_window() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    app.ui.replies_in_window = true;
    // As an agent's Ctrl+N (`ui.key`) runs New Email in a frame of its own: the window is driven,
    // and New Email opens in a window of its own as the owner's would.
    app.driven = true;
    app.run("mail.new", json!({})).unwrap();
    assert!(!app.windows.is_empty(), "New Email has a window");
    app.set_monitors(Vec::new());
    frame(&ctx, &mut app, false);
    app.driven = false;
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert_eq!(asked.get(), 0, "it waits");
    assert!(!app.wants_main, "the agent's input does not bring the main window out of the tray, then or later");
}

#[test]
fn the_owners_window_asks_for_the_main_window_even_just_after_an_unrelated_control_request() {
    let asked = Rc::new(Cell::new(0));
    let hidden = Rc::new(Cell::new(true));
    let ctx = tray_backend(&asked, &hidden);
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.in_tray = true;
    let (req, _rx) = ControlRequest::new("app.status", json!({}));
    let _ = crate::control::handle(&mut app, &egui::Context::default(), &req);
    let message = app.session.mailbox.messages.values().find(|m| !m.draft).map(|m| m.id).unwrap();
    app.run("ui.openWindow", json!({"message": message})).unwrap();
    app.set_monitors(Vec::new());
    for _ in 0..3 {
        frame(&ctx, &mut app, false);
    }
    assert!(app.wants_main, "the owner's window still brings the main window back");
}
