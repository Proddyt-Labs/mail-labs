// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! While the owner is asked something, or the window has a field for a secret, an agent only reads
//! ([`READS`]), whatever it was allowed; and a kind of thing the owner said no to isn't asked about
//! again for a while. The mailbox is the sample, the accounts made up.

use std::sync::mpsc::Receiver;

use mailcraft_engine::agent::Class;
use serde_json::{Value, json};

use crate::MailApp;
use crate::agent_gate::{self, AFTER_SECRET_MS, MOST_QUIET_MS, QUIET_MS, READS, answer};
use crate::control::{ControlRequest, Outcome, handle};
use crate::dialogs::Dialog;
use crate::people_view::testing::{self, Window};
use crate::windows::DialogOwner;

pub(crate) fn window() -> Window {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.run_steps(3);
    h
}

/// What an agent allowed `allow` in advance is answered, or the question's own receiver.
pub(crate) fn agent(app: &mut MailApp, method: &str, params: Value, allow: Vec<Class>) -> Result<Value, Receiver<Value>> {
    let (req, rx) = ControlRequest::new(method, params);
    match handle(app, &egui::Context::default(), &req.from_agent(allow)) {
        Outcome::Done(v) => Ok(v),
        Outcome::Pending => Err(rx),
        Outcome::Screenshot { .. } => Ok(json!({"ok": true})),
    }
}

pub(crate) fn all(app: &mut MailApp, method: &str, params: Value) -> Value {
    agent(app, method, params, Class::ALL.to_vec()).unwrap_or_else(|_| panic!("{method} isn't asked about"))
}

pub(crate) fn held(said: &Value) -> bool {
    said["ok"] == false && said["error"].as_str().is_some_and(|e| e.contains("only reads") && e.contains("Try again later"))
}

/// Every command there is, and every method the control channel's own code names.
fn everything(app: &MailApp) -> Vec<String> {
    let mut all: Vec<String> = app.session.registry.all().iter().map(|c| c.id.to_string()).collect();
    all.extend(crate::UI_COMMANDS.iter().map(|c| c.0.to_string()));
    let named = include_str!("control.rs").split('"').filter(|word| {
        ["ui.", "app.", "engine.", "mailbox."].iter().any(|of| word.starts_with(of)) && word.chars().all(|c| c.is_ascii_alphabetic() || c == '.')
    });
    all.extend(named.map(str::to_string));
    all.extend(["auth".to_string(), "no.such".to_string(), String::new()]);
    all.sort();
    all.dedup();
    all
}

/// The owner is asked something.
fn asked(h: &mut Window) {
    assert!(agent(h.state_mut(), "sync.offline", json!({"value": true}), Vec::new()).is_err(), "the owner is asked");
    h.step();
}

fn password(app: &mut MailApp) {
    app.execute("ui.dialog", json!({"name": "password", "account": 1})).unwrap();
}

#[test]
fn whatever_is_not_listed_as_a_read_is_refused() {
    for by_question in [true, false] {
        let mut h = window();
        if by_question {
            asked(&mut h);
        } else {
            password(h.state_mut());
        }
        let everything = everything(h.state());
        for known in ["ui.click", "ui.text", "ui.key", "ui.move", "ui.drag", "ui.focus", "ui.resize", "ui.minimize", "ui.screenshot", "app.quit"] {
            assert!(everything.iter().any(|id| id == known), "{known}");
        }
        assert!(READS.iter().all(|read| everything.iter().any(|id| id == read)), "a read that isn't there any more");
        for id in &everything {
            let read = READS.contains(&id.as_str());
            for said in [
                all(h.state_mut(), id, json!({})),
                all(h.state_mut(), "engine.execute", json!({"command": id, "params": {}})),
                all(h.state_mut(), "command", json!({"id": id})),
            ] {
                // (A picture of a page that isn't given says so instead.)
                let refused = held(&said) || (id == "ui.screenshot" && said["ok"] == false);
                assert_ne!(refused, read, "`{id}`: {said}. List it in `READS` only if it changes nothing at all");
            }
        }
        assert!(h.state().synthetic.is_empty() && h.state().pending_shots.is_empty() && !h.state().quit_requested);
        assert_eq!(h.state().asking.len(), usize::from(by_question));
        assert_eq!(h.state().dialog.is_some(), !by_question);
    }
}

/// What a listed read must leave as it was.
fn state(app: &mut MailApp) -> Value {
    let mut said = crate::control::inspect(app, &egui::Context::default());
    said["perf"] = Value::Null;
    json!({
        "window": said,
        "inFront": app.windows.newest(),
        "searchFocus": app.search_focus,
        "input": app.synthetic.len(),
        "steps": app.session.undo_steps_moved(),
        "rev": app.session.rev(),
        "downloads": app.syncing(),
    })
}

#[test]
fn the_listed_reads_change_nothing() {
    for read in READS {
        let mut h = window();
        password(h.state_mut());
        let app = h.state_mut();
        let mb = &app.session.mailbox;
        let ids = [
            mb.messages.keys().next().copied(),
            mb.events.keys().next().copied(),
            mb.contacts.keys().next().copied(),
            mb.tasks.keys().next().copied(),
            mb.folders.first().map(|f| f.id),
            mb.accounts.first().map(|a| a.id),
        ];
        let (mailbox, before) = (mb.clone(), state(app));
        let junk = json!({"value": true, "remember": "x", "clear": true, "select": true, "query": "a", "account": 1, "limit": 2});
        for params in ids.iter().flatten().map(|id| json!({"id": id})).chain([json!({}), junk]) {
            assert!(!held(&all(app, read, params.clone())), "{read}");
            assert!(app.session.mailbox == mailbox, "{read} {params}");
            assert_eq!(state(app), before, "{read} {params}");
        }
    }
}

/// Opens one dialog with a field for a secret.
type Opens = fn(&mut MailApp);

const DIALOGS: [(&str, Opens); 9] = [
    ("password", password),
    ("account", |app| drop(app.execute("ui.dialog", json!({"name": "account"})).unwrap())),
    ("subscribe", |app| drop(app.execute("ui.dialog", json!({"name": "subscribe"})).unwrap())),
    ("davPassword", |app| {
        let id = own_server(app);
        app.execute("ui.dialog", json!({"name": "davPassword", "id": id})).unwrap();
    }),
    ("davSettings", |app| {
        let id = own_server(app);
        app.execute("ui.dialog", json!({"name": "davSettings", "id": id})).unwrap();
    }),
    ("importPst", |app| {
        let dialog = crate::import_pst::ImportPst::open(app, "no-such-file.pst");
        app.set_dialog(Some(Dialog::ImportPst(Box::new(dialog))));
    }),
    ("signingPin", |app| {
        let _ = app.set_dialog(Some(Dialog::SigningPin(Box::new(crate::digital_signatures::SigningPin::new("Card 7".into())))));
    }),
    ("importPrivateKey", |app| crate::security::picked(app, crate::security::PURPOSE_OPENPGP, "carol.asc", Ok(b"a key".to_vec()))),
    ("importPrivateKey", |app| crate::security::picked(app, crate::security::PURPOSE_SMIME, "carol.p12", Ok(b"a key".to_vec()))),
];

/// An account whose calendars are on a server with a password of its own.
fn own_server(app: &mut MailApp) -> u64 {
    app.session.dav_enabled = true;
    let account = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}});
    let id = app.execute("account.add", account).unwrap()["id"].as_u64().unwrap();
    let homes = json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"], "separatePassword": true});
    app.execute("account.davSet", homes).unwrap();
    mailcraft_engine::cmd::dav_account::answer_sending(&mut app.session, id, Some(true), Some(true)).unwrap();
    id
}

/// What an agent may not do there, and may once it is over.
fn tries() -> [(&'static str, Value); 8] {
    [
        ("ui.key", json!({"key": "Escape"})),
        ("ui.text", json!({"text": "x"})),
        ("ui.focus", json!({})),
        ("ui.resize", json!({"width": 900, "height": 700})),
        ("ui.focusSearch", json!({})),
        ("view.calendar", json!({})),
        ("folder.list", json!({})),
        ("ui.closeDialog", json!({})),
    ]
}

/// In each dialog with a field for a secret, in the main window and in one of its own, and no longer
/// than it is there.
#[test]
fn every_dialog_with_a_secret_holds_an_agent_and_lets_go_when_it_closes() {
    for (name, open) in DIALOGS {
        for own in [false, true] {
            let what = format!("{name}, in a window of its own: {own}");
            let mut h = window();
            let owner = own.then(|| {
                let w = h.state_mut().execute("view.newWindow", json!({"module": "calendar"})).unwrap()["window"].as_u64().unwrap();
                h.run_steps(3);
                DialogOwner::Module(w)
            });
            open(h.state_mut());
            if let Some(owner) = owner {
                h.state_mut().windows.claim_dialog(owner);
            }
            h.run_steps(3);
            assert_eq!(testing::dialog(&h), Some(name), "{what}");
            assert_eq!(crate::windows::dialog_owner(h.state()).is_some(), own, "{what}");
            for (method, params) in tries() {
                let said = all(h.state_mut(), method, params);
                assert_eq!(held(&said), method != "folder.list", "{what}: {method}: {said}");
            }
            h.run_steps(3);
            assert_eq!(testing::dialog(&h), Some(name), "{what}");
            // Closed by the owner: a moment more, and no longer.
            h.state_mut().set_dialog(None);
            h.run_steps(3);
            assert!(held(&all(h.state_mut(), "ui.text", json!({"text": "x"}))), "{what}: just after");
            h.state_mut().secret_at -= AFTER_SECRET_MS;
            h.run_steps(3);
            for (method, params) in tries() {
                let said = all(h.state_mut(), method, params);
                assert_eq!(said["ok"], true, "{what}: {method}: {said}");
            }
        }
    }
}

/// The address of a calendar typed again in File holds an agent while it is there, and not once the
/// calendar or the page has gone.
#[test]
fn the_address_typed_in_file_holds_an_agent_while_it_is_asked_for() {
    let mut h = window();
    let calendar = h.state().session.mailbox.calendars[0].id;
    let app = h.state_mut();
    app.subscribed.again = Some((calendar, "https://cal".into(), String::new()));
    assert!(app.subscription_needs_address(calendar));
    assert!(!agent_gate::held(app), "File isn't open");
    app.ui.backstage = true;
    assert!(agent_gate::held(app));
    // A message that was open in the reading pane isn't closed either, which would close File.
    assert!(held(&all(app, "compose.close", json!({}))));
    app.ui.backstage = false;
    assert!(!agent_gate::held(app));
}

/// A clock that was put back doesn't keep an agent out.
#[test]
fn a_clock_put_back_holds_nobody() {
    let mut h = window();
    h.state_mut().secret_at = crate::now_ms() + 3_600_000.0;
    assert!(!agent_gate::held(h.state()));
    h.state_mut().said_no.insert(Class::Settings, (1, crate::now_ms() + 10.0 * MOST_QUIET_MS));
    assert!(agent(h.state_mut(), "sync.offline", json!({"value": true}), Vec::new()).is_err(), "asked");
}

/// What the window still has to play of an agent's clicks and keys goes as soon as it is held; what
/// a script of the owner's sent stays.
#[test]
fn input_an_agent_sent_before_is_not_played() {
    let sent = [
        ("ui.key", json!({"key": "Escape"})),
        ("ui.text", json!({"text": "abc"})),
        ("ui.click", json!({"x": 5, "y": 5})),
        ("ui.move", json!({"x": 5, "y": 5})),
    ];
    for by_question in [true, false] {
        for from_agent in [true, false] {
            let mut h = window();
            for (method, params) in &sent {
                let (req, _rx) = ControlRequest::new(*method, params.clone());
                let req = if from_agent { req.from_agent(vec![Class::Input]) } else { req };
                assert!(matches!(handle(h.state_mut(), &egui::Context::default(), &req), Outcome::Done(v) if v["ok"] == true));
            }
            assert!(!h.state().synthetic.is_empty());
            if by_question {
                assert!(agent(h.state_mut(), "sync.offline", json!({"value": true}), Vec::new()).is_err());
            } else {
                password(h.state_mut());
            }
            let mut raw = egui::RawInput::default();
            h.state_mut().raw_input_hook(&mut raw);
            assert_eq!(raw.events.is_empty() && h.state().synthetic.is_empty(), from_agent, "by a question: {by_question}");
        }
    }
    // An agent's goes on being played where nothing holds it.
    let mut h = window();
    let _ = all(h.state_mut(), "ui.text", json!({"text": "abc"}));
    let mut raw = egui::RawInput::default();
    h.state_mut().raw_input_hook(&mut raw);
    assert_eq!(raw.events, [egui::Event::Text("abc".into())]);
}

/// The status bar's message, which an agent isn't told, isn't in its picture either.
#[test]
fn the_status_message_is_left_out_while_an_agents_picture_waits() {
    for from_agent in [true, false] {
        let mut h = window();
        h.state_mut().status("cal.example.org didn't answer");
        h.run_steps(2);
        assert!(h.state().hit.rect("statusMessage", 0).is_some());
        let asked = from_agent.then_some(h.state().epoch);
        let (tx, _rx) = std::sync::mpsc::channel();
        h.state_mut().pending_shots.push((99, None, true, tx, f64::MAX, asked));
        h.step();
        assert_eq!(h.state().hit.rect("statusMessage", 0).is_none(), from_agent);
        h.state_mut().pending_shots.clear();
        h.step();
        assert!(h.state().hit.rect("statusMessage", 0).is_some());
    }
}

/// After a no, the same kind of thing isn't asked about for a while, longer after each no; another
/// kind is, and so is what the owner allows.
#[test]
fn a_no_is_not_asked_again_at_once() {
    let mut h = window();
    let app = h.state_mut();
    let offline = |app: &mut MailApp, allow: Vec<Class>| agent(app, "sync.offline", json!({"value": true}), allow);
    let left = |app: &MailApp| app.said_no[&Class::Settings].1 - crate::now_ms();
    let mut quiet = QUIET_MS;
    for no in 1..=12 {
        assert!(offline(app, Vec::new()).is_err(), "asked, no {no}");
        answer(app, false);
        assert!((left(app) - quiet).abs() < 5_000.0, "no {no}: {} for {quiet}", left(app));
        // Refused with nothing put up, by another command of the kind too.
        for command in ["sync.offline", "file.options"] {
            let said = agent(app, command, json!({"value": true}), Vec::new()).expect("answered at once");
            assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("said no"), "{said}");
        }
        assert!(app.asking.is_empty());
        // Time goes by.
        app.said_no.get_mut(&Class::Settings).unwrap().1 = crate::now_ms() - 1.0;
        quiet = (quiet * 2.0).min(MOST_QUIET_MS);
    }
    assert_eq!(quiet, MOST_QUIET_MS);
    // Another kind has nothing to do with it.
    app.said_no.get_mut(&Class::Settings).unwrap().1 = crate::now_ms() + QUIET_MS;
    assert!(agent(app, "account.remove", json!({"id": 1}), Vec::new()).is_err(), "asked");
    answer(app, false);
    // Allowed in advance, it isn't asked about at all.
    assert_eq!(offline(app, vec![Class::Settings]).unwrap()["ok"], true);
    // A yes starts afresh, and so does a long quiet time.
    app.said_no.get_mut(&Class::Settings).unwrap().1 = crate::now_ms() - 1.0;
    assert!(offline(app, Vec::new()).is_err());
    answer(app, true);
    assert!(!app.said_no.contains_key(&Class::Settings));
    app.said_no.insert(Class::Settings, (9, crate::now_ms() - MOST_QUIET_MS - 1.0));
    assert!(offline(app, Vec::new()).is_err());
    answer(app, false);
    assert_eq!(app.said_no[&Class::Settings].0, 1);
    // Nobody there to answer is a no too.
    app.said_no.clear();
    assert!(offline(app, Vec::new()).is_err());
    agent_gate::expire(app, f64::MAX);
    assert!(app.asking.is_empty() && app.said_no[&Class::Settings].0 == 1);
}

/// The owner's yes to a command isn't carried out over a field for a secret that came up meanwhile.
#[test]
fn a_yes_does_nothing_over_a_password_that_came_up_since() {
    let mut h = window();
    let Err(rx) = agent(h.state_mut(), "sync.offline", json!({"value": true}), Vec::new()) else { panic!("asked") };
    password(h.state_mut());
    answer(h.state_mut(), true);
    assert!(held(&rx.try_recv().unwrap()) && !h.state().session.prefs.offline);
}

fn question(command: &str, permanent: bool, more: bool) -> Dialog {
    let more = if more { vec![("Another way".to_string(), json!({"other": true}))] } else { Vec::new() };
    let mut ask = crate::dialogs::Question::new("Send what waits?", "What came with this file waits.".into(), "Go Ahead", json!({}));
    (ask.permanent, ask.more) = (permanent, more);
    Dialog::Confirm { command: command.into(), params: json!({}), ask: Box::new(ask) }
}

/// A question of the window's own holds an agent as its own question does, whatever it is about and in
/// whichever window; and its ways of going ahead answer only once it has been on the screen for a
/// while, when the owner's hand didn't bring it up.
#[test]
fn a_question_of_the_windows_own_holds_an_agent_and_waits_to_be_read() {
    for (command, permanent, more, own) in [
        ("ui.confirmServers", false, false, false),
        ("view.calendar", true, false, false),
        ("view.calendar", false, true, false),
        ("view.calendar", false, false, true),
    ] {
        let what = format!("{command}, permanent: {permanent}, more: {more}, in a window of its own: {own}");
        let mut h = window();
        let owner = own.then(|| {
            let w = h.state_mut().execute("view.newWindow", json!({"module": "calendar"})).unwrap()["window"].as_u64().unwrap();
            h.run_steps(3);
            DialogOwner::Module(w)
        });
        // An agent's click that is still to be played goes too.
        let _ = all(h.state_mut(), "ui.click", json!({"x": 5, "y": 5}));
        h.state_mut().set_dialog(Some(question(command, permanent, more)));
        if let Some(owner) = owner {
            h.state_mut().windows.claim_dialog(owner);
        }
        h.state_mut().raw_input_hook(&mut egui::RawInput::default());
        assert!(h.state().synthetic.is_empty(), "{what}");
        h.run_steps(4);
        for (method, params) in tries().into_iter().chain([("ui.click", json!({"kind": "questionAction", "id": 0}))]) {
            let said = all(h.state_mut(), method, params);
            assert_eq!(held(&said), method != "folder.list", "{what}: {method}: {said}");
        }
        let click = |h: &mut Window| {
            let pos = h.state().hit.rect("questionAction", 0).unwrap().center();
            for pressed in [true, false] {
                h.input_mut().events.push(egui::Event::PointerMoved(pos));
                h.input_mut().events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
            }
        };
        click(&mut h);
        assert!(testing::dialog(&h) == Some("confirm"), "{what}: nobody can have read it yet");
        h.run_steps(45);
        click(&mut h);
        assert!(h.state().dialog.is_none(), "{what}: read, and answered");
        // And no longer than it is there.
        assert!(!agent_gate::held(h.state()), "{what}");
    }
}

/// The question the owner's own click brought up is answered at once, as ever; one that came up while
/// the control channel was at work isn't.
#[test]
fn a_question_the_owner_brought_up_answers_at_once() {
    for by_hand in [true, false] {
        let mut h = window();
        h.state_mut().by_hand = true;
        if !by_hand {
            h.state_mut().touch_control();
        }
        h.state_mut().set_dialog(Some(question("view.calendar", false, false)));
        h.run_steps(4);
        let yes = h.state().hit.rect("questionAction", 0).unwrap().center();
        for pressed in [true, false] {
            h.input_mut().events.push(egui::Event::PointerMoved(yes));
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: yes,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
        }
        assert_eq!(h.state().dialog.is_none(), by_hand);
    }
}
