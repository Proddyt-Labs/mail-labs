// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending a message an agent started or changed: with the keyboard it asks first, a click on Send takes
//! a moment in front of the owner, and the owner's own messages go as they always did.

use egui::{Event, Key, Modifiers};
use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::agent::Class;
use mailcraft_model::FolderKind;
use serde_json::{Value, json};

use crate::MailApp;
use crate::agent_held_tests::{agent, all, held, window};
use crate::control::{ControlRequest, handle};
use crate::dialogs::Dialog;
use crate::people_view::testing::{self, Window};

fn command() -> Modifiers {
    Modifiers { ctrl: !cfg!(target_os = "macos"), mac_cmd: cfg!(target_os = "macos"), command: true, ..Default::default() }
}

/// The owner presses the keys of Send, and holds them a moment.
fn send_keys(h: &mut Window) {
    for (pressed, repeat) in [(true, false), (true, true), (true, true), (false, false)] {
        h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed, repeat, modifiers: command() });
        h.step();
    }
    h.run_steps(3);
}

/// How many messages with this subject have gone, or wait to go.
fn gone(app: &MailApp, subject: &str) -> usize {
    let mb = &app.session.mailbox;
    let out = |m: &mailcraft_model::Message| mb.folder(m.folder).is_some_and(|f| matches!(f.kind, FolderKind::Outbox | FolderKind::Sent));
    mb.messages.values().filter(|m| m.subject == subject && out(m)).count()
}

/// The question is up, and says this.
fn asked(h: &Window) -> Option<String> {
    match &h.state().dialog {
        Some(Dialog::Confirm { command, ask, .. }) if command.starts_with("compose.send") && ask.message.is_some() => Some(ask.text.clone()),
        _ => None,
    }
}

fn click(h: &mut Window, kind: &str) {
    let at = h.state().hit.rect(kind, 0).unwrap_or_else(|| panic!("no {kind}")).center();
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerMoved(at));
        h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.step();
}

fn owners(app: &mut MailApp) -> u64 {
    app.run("mail.new", json!({"to": "maya@lumen.example", "subject": "The owner's"})).unwrap()["compose"].as_u64().unwrap()
}

fn plans() -> Value {
    json!({"to": "x@elsewhere.example", "bcc": "y@elsewhere.example", "subject": "Plans", "body": "Written by an agent"})
}

/// A message an agent wrote, in the reading pane.
fn agents(h: &mut Window) -> u64 {
    let app = h.state_mut();
    app.session.agent = Some(Vec::new());
    let id = app.session.run("mail.new", &plans()).unwrap()["compose"].as_u64().unwrap();
    app.session.agent = None;
    crate::windows::compose_window::settle_pane(app);
    h.run_steps(4);
    assert_eq!(crate::windows::compose_window::pane_compose(h.state()), Some(id));
    id
}

/// One in the window of its own that an agent's opens in, behind the owner's.
fn agents_window(h: &mut Window) {
    let Ok(said) = agent(h.state_mut(), "mail.new", plans(), Vec::new()) else { panic!("asked about") };
    h.run_steps(4);
    let id = said["result"]["compose"].as_u64().unwrap();
    assert!(h.state().windows.of_compose(id).is_some(), "a window of its own");
}

/// An agent's message comes to the front while the owner types: their words land in it, and the keys of
/// Send ask, by whom it goes to and its subject. Enter is no yes, and an agent only reads meanwhile.
#[test]
fn a_message_that_comes_to_the_front_while_the_owner_types_is_asked_about() {
    let mut h = window();
    let id = agents(&mut h);
    h.run_steps(4);
    h.state_mut().execute("compose.set", json!({"compose": id, "body": "Written by an agent, and the owner's words"})).unwrap();
    assert!(h.state().session.composing_by_id(id).unwrap().owner_changed);
    send_keys(&mut h);
    let text = asked(&h).expect("the question");
    for part in ["An agent", "x@elsewhere.example", "y@elsewhere.example", "Plans"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(gone(h.state(), "Plans"), 0);
    assert!(held(&all(h.state_mut(), "compose.set", json!({"compose": id, "to": "z@elsewhere.example"}))));
    for key in [Key::Enter, Key::Space, Key::Enter] {
        testing::key(&mut h, key);
    }
    send_keys(&mut h);
    assert_eq!(gone(h.state(), "Plans"), 0, "no key has gone ahead");
    // Once it could be read, a click on Send is the yes.
    click(&mut h, "questionAction");
    assert_eq!(gone(h.state(), "Plans"), 0, "not yet");
    h.run_steps(45);
    click(&mut h, "questionAction");
    assert_eq!(gone(h.state(), "Plans"), 1);
    assert!(h.state().session.composing_by_id(id).is_none());
}

/// A message the owner started, changed by an agent after they wrote in it; by a command, and by input.
#[test]
fn a_message_an_agent_changed_is_asked_about() {
    for by_input in [false, true] {
        let mut h = window();
        let id = owners(h.state_mut());
        h.run_steps(4);
        h.state_mut().execute("compose.set", json!({"compose": id, "body": "Mine"})).unwrap();
        assert!(!h.state().session.composing_by_id(id).unwrap().agent_started);
        if by_input {
            let (req, _rx) = ControlRequest::new("ui.text", json!({"text": "more"}));
            let _ = handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![Class::Input]));
            h.state_mut().raw_input_hook(&mut egui::RawInput::default());
            crate::agent_gate::begin(h.state_mut(), crate::now_ms());
            h.state_mut().execute("compose.set", json!({"compose": id, "body": "Mine, and more"})).unwrap();
            crate::agent_gate::begin(h.state_mut(), crate::now_ms());
        } else {
            // (One the owner has written in is theirs: no command of an agent's changes it.)
            assert_eq!(all(h.state_mut(), "compose.set", json!({"compose": id, "bcc": "x@elsewhere.example"}))["ok"], false);
            assert!(!h.state().session.composing_by_id(id).unwrap().agent_started);
            h.state_mut().session.composing_by_id_mut(id).unwrap().owner_changed = false;
            let said = all(h.state_mut(), "compose.set", json!({"compose": id, "bcc": "x@elsewhere.example"}));
            assert_eq!(said["ok"], true, "{said}");
            // Nor does taking it back make it the owner's alone again.
            h.state_mut().execute("compose.set", json!({"compose": id, "bcc": ""})).unwrap();
        }
        send_keys(&mut h);
        assert!(asked(&h).is_some() && gone(h.state(), "The owner's") == 0, "by input: {by_input}");
    }
}

/// The mark goes with the draft: saved, closed and opened again by the owner.
#[test]
fn a_draft_an_agent_wrote_is_asked_about_when_it_is_opened_again() {
    let mut h = window();
    let app = h.state_mut();
    let id = owners(app);
    assert_eq!(all(app, "compose.set", json!({"compose": id, "body": "Changed by an agent"}))["ok"], true);
    app.execute("compose.saveDraft", json!({"compose": id})).unwrap();
    app.execute("compose.close", json!({"compose": id})).unwrap();
    let draft = app.session.mailbox.messages.values().find(|m| m.draft && m.subject == "The owner's").unwrap().id;
    app.run("mail.editDraft", json!({"id": draft})).unwrap();
    h.run_steps(4);
    send_keys(&mut h);
    assert!(asked(&h).is_some() && gone(h.state(), "The owner's") == 0);
}

/// A draft an agent brings in from a file is one it wrote, whatever the file says of it.
#[test]
fn a_draft_an_agent_brings_in_from_a_file_is_marked() {
    let mut h = window();
    let app = h.state_mut();
    let mb = &app.session.mailbox;
    let drafts = mb.folders.iter().find(|f| f.kind == FolderKind::Drafts).unwrap().id;
    let file = "VG86IHhAZWxzZXdoZXJlLmV4YW1wbGUNClN1YmplY3Q6IEZyb20gYSBmaWxlDQoNCkhpDQo=";
    let said = all(app, "file.import", json!({"name": "x.eml", "data": file, "folder": drafts}));
    assert_eq!(said["ok"], true, "{said}");
    let m = app.session.mailbox.messages.values().find(|m| m.subject == "From a file").unwrap();
    assert!(m.draft && m.agent_started);
}

/// Send has the keyboard: Enter and Space on it ask, too. In the pane, and in a window of its own, where
/// the keys of Send ask as well.
#[test]
fn the_focused_send_button_asks() {
    for windowed in [false, true] {
        for key in [Some(Key::Enter), Some(Key::Space), None] {
            let mut h = window();
            if windowed {
                agents_window(&mut h);
            } else {
                agents(&mut h);
            }
            h.run_steps(45);
            h.query_all_by_label("Send").last().expect("Send").focus();
            h.run_steps(2);
            match key {
                Some(key) => testing::key(&mut h, key),
                None => send_keys(&mut h),
            }
            h.run_steps(3);
            assert!(asked(&h).is_some(), "window: {windowed}, {key:?}");
            assert_eq!(gone(h.state(), "Plans"), 0);
        }
    }
}

/// Send Later's way too: Enter in its dialog asks.
#[test]
fn send_later_by_the_keyboard_asks() {
    let mut h = window();
    agents(&mut h);
    // (Of an account that sends: it waits in the Outbox.)
    let account = crate::agent_questions_tests::on_imap(h.state_mut());
    h.state_mut().execute("compose.set", json!({"account": account})).unwrap();
    h.run_steps(4);
    h.state_mut().run("compose.sendLater", json!({})).unwrap();
    h.run_steps(3);
    testing::key(&mut h, Key::Enter);
    h.run_steps(3);
    assert!(asked(&h).is_some() && gone(h.state(), "Plans") == 0);
    h.run_steps(45);
    click(&mut h, "questionAction");
    assert_eq!(gone(h.state(), "Plans"), 1, "and its yes keeps the time");
    assert!(h.state().session.mailbox.messages.values().any(|m| m.subject == "Plans" && m.send_at.is_some()));
}

/// The yes is for the message as it was asked about: one that changed meanwhile is asked about anew.
#[test]
fn a_change_while_it_is_asked_about_asks_anew() {
    let mut h = window();
    let id = agents(&mut h);
    h.run_steps(4);
    send_keys(&mut h);
    h.run_steps(45);
    h.state_mut().execute("compose.set", json!({"compose": id, "subject": "Other plans"})).unwrap();
    click(&mut h, "questionAction");
    assert!(asked(&h).expect("anew").contains("Other plans"));
    assert_eq!(gone(h.state(), "Plans"), 0);
    h.run_steps(45);
    click(&mut h, "questionAction");
    assert_eq!(gone(h.state(), "Other plans"), 1);
}

/// A click on Send sends as ever, but not in the first half second after the message came to the front.
#[test]
fn a_click_on_send_waits_for_the_message_to_be_in_front() {
    let mut h = window();
    agents(&mut h);
    h.run_steps(2);
    let send = |h: &Window| {
        let hit = &h.state().hit;
        hit.rect("ribbon", crate::ribbon::hit_id("compose.send")).expect("Send in the ribbon").center()
    };
    let press = |h: &mut Window| {
        let at = send(h);
        for pressed in [true, false] {
            h.input_mut().events.push(Event::PointerMoved(at));
            h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.step();
        }
        h.run_steps(2);
    };
    h.state_mut().ui.tab = "Message".into();
    h.run_steps(3);
    press(&mut h);
    assert!(gone(h.state(), "Plans") == 0 && h.state().dialog.is_none(), "too soon: nothing");
    h.run_steps(45);
    press(&mut h);
    assert!(gone(h.state(), "Plans") == 1 && h.state().dialog.is_none(), "as ever");
}

/// Its yes is for the message it named, whichever is in front by then, and for none when that one is gone.
#[test]
fn a_yes_to_send_later_is_not_for_another_message() {
    for still_there in [true, false] {
        let mut h = window();
        let plans = agents(&mut h);
        let account = crate::agent_questions_tests::on_imap(h.state_mut());
        h.state_mut().execute("compose.set", json!({"account": account})).unwrap();
        let at = h.state().session.now() + 86_400;
        h.state_mut().run("compose.sendLater", json!({"at": at})).unwrap();
        assert!(asked(&h).is_some());
        h.run_steps(45);
        let other = json!({"to": "maya@lumen.example", "subject": "The owner's"});
        let id = h.state_mut().session.run("mail.new", &other).unwrap()["compose"].as_u64().unwrap();
        h.state_mut().execute("compose.set", json!({"compose": id, "account": account, "body": "Mine"})).unwrap();
        if !still_there {
            h.state_mut().execute("compose.discard", json!({"compose": plans})).unwrap();
        }
        h.state_mut().session.show_compose(id);
        crate::windows::compose_window::settle_pane(h.state_mut());
        h.step();
        click(&mut h, "questionAction");
        assert_eq!((gone(h.state(), "Plans"), gone(h.state(), "The owner's")), (usize::from(still_there), 0));
        assert!(h.state().session.composing_by_id(id).is_some());
    }
}

/// Input an agent was let give the window: its click on Send asks, and a message it opens is marked.
#[test]
fn an_agents_own_click_on_send_asks() {
    let mut h = window();
    let id = owners(h.state_mut());
    h.state_mut().ui.tab = "Message".into();
    h.run_steps(45);
    let input = |h: &mut Window, method: &str, params: Value| {
        let (req, _rx) = ControlRequest::new(method, params);
        let _ = handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![Class::Input]));
        for _ in 0..6 {
            let mut raw = egui::RawInput::default();
            h.state_mut().raw_input_hook(&mut raw);
            h.input_mut().events.extend(raw.events);
            h.step();
        }
    };
    h.state_mut().session.composing_by_id_mut(id).unwrap().agent_started = true;
    h.run_steps(45);
    let at = h.state().hit.rect("ribbon", crate::ribbon::hit_id("compose.send")).unwrap().center();
    input(&mut h, "ui.click", json!({"x": at.x, "y": at.y}));
    assert!(asked(&h).is_some() && gone(h.state(), "The owner's") == 0);

    let mut h = window();
    let at = h.state().hit.rect("ribbon", crate::ribbon::hit_id("mail.new")).unwrap().center();
    input(&mut h, "ui.click", json!({"x": at.x, "y": at.y}));
    assert!(h.state().session.all_composing().next().unwrap().agent_started);
}

/// The owner's own message, which no agent touched, goes at once with the keyboard, whatever an agent did
/// beside it.
#[test]
fn the_owners_own_message_goes_without_a_question() {
    let mut h = window();
    let id = owners(h.state_mut());
    h.state_mut().execute("compose.set", json!({"compose": id, "body": "Mine"})).unwrap();
    h.run_steps(3);
    let other: Value = agent(h.state_mut(), "mail.new", json!({"subject": "An agent's"}), Vec::new()).unwrap();
    assert_eq!(other["ok"], true);
    assert_eq!(all(h.state_mut(), "compose.saveDraft", json!({"compose": id}))["ok"], true);
    h.run_steps(3);
    assert!(h.state().session.compose_id() == Some(id), "the owner's stays in front");
    send_keys(&mut h);
    assert!(asked(&h).is_none());
    assert_eq!(gone(h.state(), "The owner's"), 1);
}

fn press_at(h: &mut Window, at: egui::Pos2) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerMoved(at));
        h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

fn ribbon_send(h: &Window) -> egui::Pos2 {
    h.state().hit.rect("ribbon", crate::ribbon::hit_id("compose.send")).expect("Send in the ribbon").center()
}

/// An agent changes the message just before the click, or between the press and the release: the wait starts
/// again, and nothing goes to the new address.
#[test]
fn a_change_just_before_the_click_starts_the_wait_again() {
    for between in [false, true] {
        let mut h = window();
        let id = agents(&mut h);
        h.state_mut().ui.tab = "Message".into();
        h.run_steps(45);
        let at = ribbon_send(&h);
        let swap = |h: &mut Window| {
            let what = json!({"compose": id, "to": "swapped@elsewhere.example", "body": "Other words"});
            assert_eq!(all(h.state_mut(), "compose.set", what)["ok"], true);
        };
        if !between {
            swap(&mut h);
        }
        for pressed in [true, false] {
            h.input_mut().events.push(Event::PointerMoved(at));
            h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
            h.step();
            if between && pressed {
                swap(&mut h);
            }
        }
        h.run_steps(2);
        assert_eq!(gone(h.state(), "Plans"), 0, "between: {between}");
        h.run_steps(45);
        press_at(&mut h, at);
        assert_eq!(gone(h.state(), "Plans"), 1, "read: {between}");
    }
}

/// A meeting an agent filled in, in a calendar whose server mails the invitations: its Send waits as a
/// message's does, a key on it asks, and so does the agent's own click.
#[test]
fn a_meeting_an_agent_filled_in_is_sent_by_the_owner_alone() {
    use crate::calendar_sync::testing::{event, microsoft_account, serve};
    for how in ["early", "space", "click", "agent"] {
        let mut h = window();
        let server = serve(h.state_mut());
        microsoft_account(h.state_mut());
        let now = h.state().session.now();
        server.lock().unwrap().events = vec![event("e-1", "Budget review", now - 3 * 3600)];
        h.state_mut().session.driver.set_auto_sync(true);
        h.state_mut().execute("view.calendar", json!({})).unwrap();
        h.run_steps(8);
        let calendar = h.state().session.mailbox.events.values().find(|e| e.title == "Budget review").expect("it came down").calendar;
        let what = json!({"new": "meeting", "title": "Plans", "attendees": "x@elsewhere.example", "calendar": calendar});
        let Ok(said) = agent(h.state_mut(), "ui.openWindow", what, Vec::new()) else { panic!("asked about") };
        let w = said["result"]["window"].as_u64().unwrap();
        h.run_steps(2);
        let mail = || server.lock().unwrap().mail.len();
        let at = |h: &Window| h.state().hit.rect("windowBar", crate::forms::kit::bar::hit_id(w, "send")).expect("Send").center();
        let asks = |h: &Window| h.state().dialog.as_ref().map(|d| d.name()) == Some("confirm");
        let place = at(&h);
        match how {
            "early" => {
                press_at(&mut h, place);
                h.run_steps(8);
                assert!(mail() == 0 && !asks(&h), "too soon: nothing");
            }
            "space" => {
                h.run_steps(45);
                let button = h.ctx.data(|d| d.get_temp::<egui::Response>(crate::forms::kit::bar::send_id(w))).expect("Send");
                h.ctx.memory_mut(|m| m.request_focus(button.id));
                h.run_steps(2);
                testing::key(&mut h, Key::Space);
                h.run_steps(8);
                assert!(mail() == 0 && asks(&h));
            }
            "click" => {
                h.run_steps(45);
                press_at(&mut h, place);
                h.run_steps(8);
                assert!(mail() == 1 && !asks(&h), "as ever");
            }
            _ => {
                h.run_steps(45);
                input(&mut h, "ui.click", json!({"x": place.x, "y": place.y}));
                h.run_steps(8);
                assert!(mail() == 0 && asks(&h));
            }
        }
    }
}

/// Input an agent was let give the window, played as the window plays it.
fn input(h: &mut Window, method: &str, params: Value) {
    let (req, _rx) = ControlRequest::new(method, params);
    let _ = handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![Class::Input]));
    for _ in 0..6 {
        let mut raw = egui::RawInput::default();
        h.state_mut().raw_input_hook(&mut raw);
        h.input_mut().events.extend(raw.events);
        h.step();
    }
}

/// An agent's own click sends nothing by itself: in Send Later as on Send, and of the owner's message too.
#[test]
fn an_agents_own_click_in_send_later_asks() {
    for owners_own in [false, true] {
        let mut h = window();
        let subject = if owners_own { "The owner's" } else { "Plans" };
        if owners_own {
            owners(h.state_mut())
        } else {
            agents(&mut h)
        };
        let account = crate::agent_questions_tests::on_imap(h.state_mut());
        h.state_mut().execute("compose.set", json!({"account": account})).unwrap();
        h.state_mut().run("compose.sendLater", json!({})).unwrap();
        h.run_steps(45);
        let at = h.get_all_by_label("Send").last().unwrap().rect().center();
        input(&mut h, "ui.click", json!({"x": at.x, "y": at.y}));
        assert!(asked(&h).is_some() && gone(h.state(), subject) == 0, "{subject}");

        let mut h = window();
        if owners_own {
            owners(h.state_mut())
        } else {
            agents(&mut h)
        };
        h.state_mut().ui.tab = "Message".into();
        h.run_steps(45);
        let at = ribbon_send(&h);
        input(&mut h, "ui.click", json!({"x": at.x, "y": at.y}));
        assert!(asked(&h).is_some() && gone(h.state(), subject) == 0, "{subject}");
    }
}

/// The owner's click on Send and Send Anyway are answer enough.
#[test]
fn send_anyway_is_not_asked_about_twice() {
    let mut h = window();
    let id = agents(&mut h);
    let to = "a@one.example; b@two.example; c@three.example; d@four.example; e@five.example; f@six.example";
    h.state_mut().execute("compose.set", json!({"compose": id, "to": to})).unwrap();
    h.state_mut().ui.tab = "Message".into();
    h.run_steps(45);
    assert!(!h.state_mut().session.send_warnings(&json!({})).is_empty());
    let at = ribbon_send(&h);
    press_at(&mut h, at);
    assert!(h.state().dialog.is_some() && asked(&h).is_none(), "the warning");
    h.run_steps(45);
    click(&mut h, "questionAction");
    assert!(h.state().dialog.is_none() && gone(h.state(), "Plans") == 1);
}

/// Mail an agent brings in elsewhere and moves to Drafts is its own there too.
#[test]
fn mail_an_agent_moves_to_drafts_is_marked() {
    let mut h = window();
    let app = h.state_mut();
    let account = crate::agent_questions_tests::on_imap(app);
    let mb = &app.session.mailbox;
    let of = |kind: FolderKind| mb.folder_of_kind(account, kind).unwrap();
    let (inbox, drafts) = (of(FolderKind::Inbox), of(FolderKind::Drafts));
    let file = "RnJvbTogb3duZXJAY29udG9zby5leGFtcGxlDQpUbzogeEBlbHNld2hlcmUuZXhhbXBsZQ0KU3ViamVjdDogRnJvbSBhIGZpbGUNCg0KSGkNCg==";
    let said = all(app, "file.import", json!({"name": "x.eml", "data": file, "folder": inbox}));
    assert_eq!(said["ok"], true, "{said}");
    let id = app.session.mailbox.messages.values().find(|m| m.subject == "From a file").unwrap().id;
    let _ = all(app, "mail.move", json!({"ids": [id], "folder": drafts}));
    assert!(app.session.mailbox.message(id).unwrap().agent_started);
}

/// Two messages, or two meetings, that an agent wrote, each in a window of the system: a click on Send in one
/// sends it once it has been in front long enough, whatever the other window shows.
fn two_windows(meetings: bool) {
    use egui::{ViewportId, ViewportInfo};
    use std::{cell::RefCell, rc::Rc};
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    // (What is pressed, and in which window.)
    let pressed: Rc<RefCell<Option<(ViewportId, Event)>>> = Rc::default();
    let waiting = pressed.clone();
    let shown = || ViewportInfo { focused: Some(true), ..Default::default() };
    // (A stand-in backend: as eframe does, it tells each window how all of them are.)
    egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
        let this = viewport.ids.this;
        let mut input = egui::RawInput { viewport_id: this, ..Default::default() };
        input.viewports.insert(ViewportId::ROOT, shown());
        input.viewports.insert(this, shown());
        input.events.extend(waiting.borrow_mut().take_if(|(id, _)| *id == this).map(|(_, event)| event));
        let mut out = ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui));
        out.textures_delta.clear();
    });
    let mut app = crate::MailApp::new(
        mailcraft_engine::Session::at(mailcraft_engine::sample::mailbox(1_791_993_600, 0), 1_791_993_600, 0),
        crate::Services::default(),
    );
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.set_monitors(Vec::new());
    let frames = |app: &mut MailApp, n: usize| {
        for _ in 0..n {
            let mut input = egui::RawInput::default();
            input.viewports.insert(ViewportId::ROOT, shown());
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            });
            out.textures_delta.clear();
        }
    };
    let mut windows = Vec::new();
    for subject in ["First", "Second"] {
        let (command, what) = if meetings {
            ("ui.openWindow", json!({"new": "meeting", "title": subject, "attendees": "x@elsewhere.example"}))
        } else {
            ("mail.new", json!({"to": "x@elsewhere.example", "subject": subject}))
        };
        let Ok(said) = agent(&mut app, command, what, Vec::new()) else { panic!("asked about") };
        let of_compose = |id| app.windows.of_compose(id).expect("a window of its own");
        windows.push(said["result"]["window"].as_u64().unwrap_or_else(|| of_compose(said["result"]["compose"].as_u64().unwrap())));
        frames(&mut app, 4);
    }
    let made = |app: &MailApp, subject: &str| match meetings {
        true => app.session.mailbox.events.values().filter(|e| e.title == subject).count(),
        false => gone(app, subject),
    };
    frames(&mut app, 45);
    // (Both windows are laid out alike: Send is in the same place in each.)
    let at = |app: &MailApp, w: u64| match meetings {
        true => app.hit.rect("windowBar", crate::forms::kit::bar::hit_id(w, "send")).expect("Send").center(),
        false => app.hit.rect("composeSend", 0).expect("Send").center(),
    };
    for (w, subject) in windows.into_iter().zip(["First", "Second"]) {
        assert_eq!(made(&app, subject), 0, "{subject}");
        let at = at(&app, w);
        let button = |pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        for event in [Event::PointerMoved(at), button(true), button(false)] {
            *pressed.borrow_mut() = Some((crate::windows::viewport_of(w), event));
            frames(&mut app, 1);
        }
        frames(&mut app, 4);
        assert_eq!(made(&app, subject), 1, "{subject}, meetings: {meetings}");
    }
}

#[test]
fn two_messages_in_windows_of_the_system_wait_each_for_itself() {
    two_windows(false);
}

#[test]
fn two_meetings_in_windows_of_the_system_wait_each_for_itself() {
    two_windows(true);
}
