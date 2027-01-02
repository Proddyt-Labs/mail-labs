// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The window's own questions beside an agent: each holds it while it is up, an agent brings up none of
//! them by name, what loses something answers only once it could be read, and the answer is for what
//! the question was about. The mailbox is the sample, the accounts made up.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::agent::{Access, Class, access};
use mailcraft_model::GraphSwitch;
use serde_json::{Value, json};

use crate::MailApp;
use crate::agent_gate::{self, OPENS, QUIET_MS, WAIT_MS};
use crate::agent_held_tests::{agent, all, held, window};
use crate::control::{ControlRequest, handle};
use crate::dialogs::Dialog;
use crate::people_view::testing::{self, Window};

/// Press and let go at `pos`, at once: no time to read anything.
fn press(h: &mut Window, pos: egui::Pos2) {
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
    h.step();
}

/// The button called `label` of what is in front (a message in the reading pane has a Discard too).
fn button(h: &Window, label: &str) -> egui::Pos2 {
    h.query_all_by_label(label).last().unwrap_or_else(|| panic!("no {label}")).rect().center()
}

fn press_label(h: &mut Window, label: &str) {
    let pos = button(h, label);
    press(h, pos);
}

fn new_message(app: &mut MailApp, subject: &str) -> u64 {
    let id = app.execute("mail.new", json!({"to": "maya@lumen.example", "subject": subject})).unwrap()["compose"].as_u64().unwrap();
    app.execute("compose.set", json!({"compose": id, "body": "Half a thought"})).unwrap();
    id
}

fn in_drafts(app: &MailApp, subject: &str) -> bool {
    app.session.mailbox.messages.values().any(|m| m.draft && m.subject == subject)
}

/// A Microsoft account on IMAP, which the page that offers the switch is about.
pub(crate) fn on_imap(app: &mut MailApp) -> u64 {
    let account = json!({"email": "owner@contoso.example", "auth": "oauth2", "provider": "microsoft", "incoming": {"host": "outlook.office365.com"}, "outgoing": {"host": "smtp.office365.com", "port": 587, "security": "starttls"}});
    app.execute("account.add", account).unwrap()["id"].as_u64().unwrap()
}

/// An appointment's window with something typed in it.
fn changed_window(h: &mut Window) -> u64 {
    let w = h.state_mut().execute("ui.openWindow", json!({"new": "appointment", "title": "Lunch"})).unwrap()["window"].as_u64().unwrap();
    h.run_steps(4);
    let private = h.state().hit.rect("windowBar", crate::forms::kit::bar::hit_id(w, "private")).unwrap().center();
    testing::click(h, private, egui::PointerButton::Primary, 1);
    w
}

fn rule(app: &mut MailApp, name: &str) {
    let rule = json!({"name": name, "conditions": [{"type": "subjectContains", "value": "x"}], "actions": [{"type": "markRead"}]});
    app.execute("rules.add", rule).unwrap();
}

/// Each question of the window's own, brought up as the window brings it up, and the button of it that
/// loses something.
type Bring = fn(&mut Window);
const QUESTIONS: [(&str, Bring, &str); 7] = [
    (
        "Unsaved Message",
        |h| {
            new_message(h.state_mut(), "Asked about");
            h.state_mut().run("compose.close", json!({})).unwrap();
        },
        "Discard",
    ),
    (
        "the switch to Graph",
        |h| {
            let account = on_imap(h.state_mut());
            h.state_mut().set_dialog(Some(Dialog::GraphSwitch { account }));
        },
        "Switch",
    ),
    (
        "a switch that waits",
        |h| {
            let account = on_imap(h.state_mut());
            let mb = &mut h.state_mut().session.mailbox;
            mb.account_mut(account).unwrap().graph_switch = GraphSwitch::Switching;
            // (With nothing waiting for the server there is nothing to switch without.)
            let folder = mb.folder_of_kind(account, mailcraft_model::FolderKind::Outbox).unwrap();
            mb.add_message(mailcraft_model::Message { folder, account, subject: "Waits".into(), ..Default::default() }).unwrap();
            h.state_mut().set_dialog(Some(Dialog::GraphSwitch { account }));
        },
        "Switch without Them",
    ),
    (
        "the stop before an Encrypted send",
        |h| {
            let account = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}});
            let account = h.state_mut().execute("account.add", account).unwrap()["id"].clone();
            let id = new_message(h.state_mut(), "Asked about");
            h.state_mut().execute("compose.set", json!({"compose": id, "account": account})).unwrap();
            h.state_mut().execute("compose.encrypt", json!({"value": true})).unwrap();
            let stop = crate::encryption::before_send(h.state()).unwrap();
            h.state_mut().set_dialog(Some(Dialog::EncryptStop(Box::new(stop))));
        },
        "Send unencrypted",
    ),
    (
        "a window that closes",
        |h| {
            let w = changed_window(h);
            h.state_mut().execute("ui.eventWindow", json!({"window": w, "do": "close"})).unwrap();
        },
        "Don't Save",
    ),
    (
        "a form another dialog waits for",
        |h| {
            h.state_mut().execute("ui.dialog", json!({"name": "contact"})).unwrap();
            h.run_steps(3);
            testing::text(h, "Ada");
            h.state_mut().execute("ui.dialog", json!({"name": "goToDate"})).unwrap();
        },
        "Don't Save",
    ),
    (
        "Delete Rule",
        |h| {
            rule(h.state_mut(), "One");
            h.state_mut().execute("ui.dialog", json!({"name": "rules"})).unwrap();
            h.run_steps(6);
            press_label(h, "More for the rule One");
            h.run_steps(3);
            press_label(h, "Delete Rule");
        },
        "Delete",
    ),
];

fn up(h: &Window) -> bool {
    agent_gate::asks(h.state())
}

/// Whatever an agent was allowed, it only reads while one of them is up, and its click is no answer.
#[test]
fn each_question_of_the_window_holds_an_agent_until_it_is_over() {
    for (what, bring, loses) in QUESTIONS {
        let mut h = window();
        bring(&mut h);
        h.run_steps(45);
        assert!(up(&h), "{what}");
        let at = button(&h, loses);
        for (method, params) in [
            ("ui.click", json!({"x": at.x, "y": at.y})),
            ("ui.key", json!({"key": "Escape"})),
            ("compose.close", json!({})),
            ("compose.set", json!({"body": "Other words"})),
            ("ui.closeDialog", json!({})),
            ("ui.dialog", json!({"name": "about"})),
        ] {
            let said = all(h.state_mut(), method, params);
            assert!(held(&said), "{what}: {method}: {said}");
        }
        assert_eq!(all(h.state_mut(), "folder.list", json!({}))["ok"], true, "{what}");
        h.run_steps(5);
        assert!(up(&h), "{what}: nobody answered it");
        // The owner can always say no, and it is over for the agent too.
        let no = match loses {
            "Switch" => "Later",
            "Switch without Them" => "Keep Waiting",
            _ => "Cancel",
        };
        press_label(&mut h, no);
        assert!(!up(&h), "{what}");
        assert!(!agent_gate::held(h.state()), "{what}");
    }
}

/// The ones that aren't drawn here, by what the gate reads.
#[test]
fn the_first_close_to_the_tray_and_a_key_to_verify_hold_an_agent_too() {
    let mut h = window();
    h.state_mut().ui.close_to_tray = true;
    assert!(!crate::close_to_tray::confirm_hide(&h.ctx.clone(), h.state()));
    h.run_steps(2);
    assert!(up(&h));
    press_label(&mut h, "Cancel");
    h.run_steps(2);
    assert!(!up(&h));
    let verify = crate::security::VerifyDialog { address: "kit@lumen.example".into(), fingerprint: "AB".into(), verified: false };
    h.state_mut().set_dialog(Some(Dialog::Security(Box::new(crate::security::SecurityDialog::Verify(verify)))));
    assert!(up(&h));
}

/// The button that loses something answers once its question has been in front of the owner for half a
/// second, and that starts again when something was over it or its buttons moved.
#[test]
fn what_loses_something_waits_and_waits_again_when_covered_or_moved() {
    for (what, bring, loses) in QUESTIONS {
        for disturb in ["nothing", "cover", "move"] {
            let mut h = window();
            // (As a tip or a menu is over it, away from its buttons.)
            let over = Arc::new(AtomicBool::new(false));
            let there = over.clone();
            h.ctx.on_begin_pass(
                "over it",
                Arc::new(move |ui: &mut egui::Ui| {
                    if there.load(Ordering::SeqCst) {
                        let area = egui::Area::new(egui::Id::unique("over it")).order(egui::Order::Tooltip).fixed_pos(egui::pos2(5.0, 5.0));
                        area.show(&ui.ctx().clone(), |ui| ui.label("over it"));
                    }
                }),
            );
            // (So that no press brought it up.)
            h.state_mut().touch_control();
            bring(&mut h);
            h.run_steps(2);
            press_label(&mut h, loses);
            assert!(up(&h), "{what}: nobody can have read it yet");
            h.run_steps(20);
            match disturb {
                "cover" => {
                    over.store(true, Ordering::SeqCst);
                    h.run_steps(20);
                    over.store(false, Ordering::SeqCst);
                    h.step();
                }
                "move" => {
                    h.set_size(egui::vec2(1100.0, 760.0));
                    h.run_steps(20);
                }
                _ => {}
            }
            if disturb != "nothing" {
                press_label(&mut h, loses);
                assert!(up(&h), "{what}: {disturb}: the wait starts again");
            }
            h.run_steps(45);
            press_label(&mut h, loses);
            h.run_steps(3);
            assert!(!up(&h), "{what}: {disturb}: read, and answered");
        }
    }
}

/// What would have left, or been taken away or changed for good: the Outbox, the accounts, the calendars,
/// how much there is of the rest, and the message the owner is writing.
fn outside(app: &MailApp) -> Value {
    let mb = &app.session.mailbox;
    let queued = |folder: u64| mb.folder(folder).is_some_and(|f| f.kind == mailcraft_model::FolderKind::Outbox);
    json!([
        mb.messages.values().filter(|m| queued(m.folder)).map(|m| m.id).collect::<Vec<_>>(),
        mb.accounts.iter().map(|a| a.email.clone()).collect::<Vec<_>>(),
        [mb.calendars.len(), mb.contacts.len(), mb.events.len(), mb.tasks.len()],
        app.session.all_composing().filter(|c| c.subject.starts_with("The owner's")).map(|c| c.id).collect::<Vec<_>>(),
    ])
}

/// The owner's messages as they stand: every field of them.
fn written(app: &MailApp) -> Vec<mailcraft_engine::Compose> {
    app.session.all_composing().cloned().collect()
}

/// Nothing in them is another than it was.
fn untouched(app: &MailApp, before: &[mailcraft_engine::Compose]) -> bool {
    let now = written(app);
    now.len() == before.len() && now.iter().zip(before).all(|(a, b)| crate::dialogs::same_message(a, b) && a.body.text() == b.body.text())
}

/// A window where the dialogs have something to be about.
fn furnished(writing: bool) -> Window {
    let mut h = window();
    let app = h.state_mut();
    on_imap(app);
    let pick = |app: &MailApp| {
        let mb = &app.session.mailbox;
        let meeting = mb.events.values().find(|e| !e.attendees.is_empty() && e.recurrence.is_none()).map(|e| e.id).unwrap();
        (meeting, mb.contacts.keys().next().copied().unwrap(), mb.tasks.keys().next().copied().unwrap())
    };
    let (event, contact, task) = pick(app);
    app.session.sel.event = Some(event);
    app.session.sel.contact = Some(contact);
    app.session.sel.task = Some(task);
    let read = app.session.rows().first().map(|r| r.id).unwrap();
    app.execute("mail.select", json!({"id": read})).unwrap();
    if writing {
        let id = new_message(app, "The owner's, half written");
        app.execute("compose.set", json!({"compose": id, "body": "Half a thuoght"})).unwrap();
    }
    h.run_steps(3);
    h
}

/// A dialog an agent opens by name changes nothing, whatever is pressed in it; the others say which command
/// to call instead.
#[test]
fn an_agent_opens_no_dialog_that_does_what_it_would_be_asked_about() {
    let (mut opened, mut refused) = (Vec::new(), Vec::new());
    for writing in [false, true] {
        for name in OPENS {
            let mut h = furnished(writing);
            let account = h.state().session.mailbox.accounts.last().map(|a| a.id);
            let params = match *name {
                "accountSettings" | "davPassword" | "davSettings" | "digitalSignatures" | "password" => {
                    json!({"name": name, "id": account, "account": account})
                }
                _ => json!({"name": name}),
            };
            let Some(dialog) = crate::dialogs::open_dialog(h.state_mut(), name, &params) else { continue };
            // (By default none that runs anything.)
            let fine = dialog.runs(h.state()).is_empty();
            let Ok(said) = agent(h.state_mut(), "ui.dialog", params, Vec::new()) else { panic!("{name}: asked about") };
            assert_eq!(said["ok"], fine, "{name}: {said}");
            if !fine {
                assert!(h.state().dialog.is_none(), "{name}");
                assert!(said["error"].as_str().unwrap().contains("button or a key that runs `"), "{name}: {said}");
                refused.push(*name);
                continue;
            }
            opened.push(*name);
            // The owner's stray keys in it: nothing leaves, nothing is queued, nothing of theirs changes.
            h.state_mut().touch_control();
            let (before, message) = (outside(h.state()), written(h.state()));
            h.run_steps(3);
            // (Once it is closed a key is the owner's own typing.)
            while h.state().dialog.is_some() {
                let was = h.state().dialog.as_ref().map(|d| d.name());
                testing::key(&mut h, egui::Key::Enter);
                h.run_steps(3);
                if h.state().dialog.as_ref().map(|d| d.name()) == was {
                    break;
                }
            }
            let after = outside(h.state());
            assert_eq!(after, before, "{name}");
            assert!(untouched(h.state(), &message), "{name}: the owner's message");
        }
    }
    opened.sort_unstable();
    opened.dedup();
    assert_eq!(opened, ["about", "contributors", "folderProperties", "testers", "tracking", "viewSource", "wordCount"]);
    // (These want an account or a message the sample doesn't have. What they run is asked about.)
    let app = window();
    for id in ["account.add", "account.davSet", "account.addSharedMailbox", "mail.setSendTime", "ui.dictionary.add"] {
        let said = mailcraft_engine::agent::check(&app.state().session, id, &json!({}), &[]);
        assert!(!matches!(said, mailcraft_engine::agent::Verdict::Run), "{id}");
    }
    let wanting =
        ["accountSettings", "davPassword", "davSettings", "gnomeAccounts", "sendTime", "sharedMailbox", "spelling", "syncProblems", "syncProgress"];
    let never: Vec<_> = OPENS.iter().filter(|name| !opened.contains(name) && !refused.contains(name)).collect();
    assert!(never.iter().all(|name| wanting.contains(name)), "{never:?}");
}

/// Nor does a dialog come up that way by another command, a window for a meeting included: its keys ask.
#[test]
fn no_other_command_of_an_agents_brings_up_a_way_to_send() {
    let mut h = furnished(false);
    let before = outside(h.state());
    let what = json!({"new": "meeting", "title": "Plans", "attendees": "x@elsewhere.example"});
    assert_eq!(agent(h.state_mut(), "ui.openWindow", what, Vec::new()).unwrap()["ok"], true);
    h.run_steps(4);
    let send = egui::Modifiers { ctrl: !cfg!(target_os = "macos"), mac_cmd: cfg!(target_os = "macos"), command: true, ..Default::default() };
    for _ in 0..3 {
        testing::key(&mut h, egui::Key::Enter);
        h.key_press_modifiers(send, egui::Key::Enter);
        h.run_steps(3);
    }
    // (Kept in the calendar on this computer, as its Save would: nobody is invited.)
    let after = outside(h.state());
    assert_eq!((&after[0], &after[1], &after[3]), (&before[0], &before[1], &before[3]));
    // (Granted, the agent does it itself, and its dialog opens.)
    let mut h = furnished(false);
    assert_eq!(agent(h.state_mut(), "ui.dialog", json!({"name": "subscribe"}), vec![Class::Accounts]).unwrap()["ok"], true);
    // The address is the owner's to give.
    let mut h = furnished(false);
    let said = agent(h.state_mut(), "ui.dialog", json!({"name": "subscribe", "address": "https://x.example/a.ics"}), Vec::new()).unwrap();
    assert!(said["error"].as_str().unwrap().contains("call `calendar.subscribe` itself"), "{said}");
}

/// An agent opens no question of the window's own by its name, nor a dialog nobody listed.
#[test]
fn an_agent_brings_up_no_question_of_the_windows_own() {
    let mut h = window();
    new_message(h.state_mut(), "The owner's");
    for name in ["discardDraft", "confirm", "graphSwitch", "encryptStop", "verifyKey", "checkNames", "no.such", ""] {
        assert!(!OPENS.contains(&name));
        let said = all(h.state_mut(), "ui.dialog", json!({"name": name}));
        assert!(said["ok"] == false && said["error"].as_str().unwrap().contains("nothing was done"), "{name}: {said}");
        assert!(h.state().dialog.is_none(), "{name}");
    }
    // Nor does one of those listed ask anything, an item that repeats included.
    let app = h.state_mut();
    let (series, start) = app.session.mailbox.events.values().find(|e| e.recurrence.is_some()).map(|e| (e.id, e.start.date)).unwrap();
    app.session.sel.event = Some(series);
    app.session.sel.event_day = Some(start);
    assert_eq!(all(h.state_mut(), "ui.dialog", json!({"name": "editEvent", "id": series}))["ok"], false);
    for name in OPENS {
        let _ = agent(h.state_mut(), "ui.dialog", json!({"name": name}), Class::ALL.to_vec());
        h.state_mut().asking.clear();
        assert!(!up(&h), "{name}");
        h.state_mut().set_dialog(None);
        h.state_mut().sync_panel = None;
        h.state_mut().secret_at = f64::NEG_INFINITY;
    }
    // Nor a window's, about changes in it that aren't saved.
    let w = changed_window(&mut h);
    let said = all(h.state_mut(), "ui.eventWindow", json!({"window": w, "do": "close"}));
    assert_eq!(said["ok"], false, "{said}");
    assert!(!up(&h));
    // A script still does.
    h.state_mut().execute("ui.dialog", json!({"name": "discardDraft"})).unwrap();
    assert!(up(&h));
}

/// The message in the reading pane is asked about; it goes by other hands while the question is up, and
/// another one is the current one. Discard is not for that one.
#[test]
fn discard_is_for_the_message_it_was_asked_about_alone() {
    let mut h = window();
    let app = h.state_mut();
    let theirs = new_message(app, "The owner's");
    app.execute("compose.set", json!({"body": "Written by the owner"})).unwrap();
    app.execute("compose.saveDraft", json!({})).unwrap();
    app.execute("ui.openWindow", json!({"compose": theirs})).unwrap();
    app.execute("compose.set", json!({"compose": theirs, "body": "Written by the owner, and more"})).unwrap();
    let pane = new_message(app, "In the pane");
    app.execute("compose.set", json!({"compose": pane, "body": "Set by an agent"})).unwrap();
    h.run_steps(4);
    h.state_mut().run("compose.close", json!({"compose": pane})).unwrap();
    h.run_steps(3);
    assert!(matches!(h.state().dialog, Some(Dialog::DiscardDraft { .. })));
    // No agent closes it meanwhile.
    let said = all(h.state_mut(), "compose.close", json!({"compose": pane}));
    assert!(held(&said), "{said}");
    // (The owner's own script may.)
    h.state_mut().execute("compose.close", json!({"compose": pane})).unwrap();
    h.run_steps(45);
    press_label(&mut h, "Discard");
    h.run_steps(3);
    let left = h.state().session.composing_by_id(theirs).expect("still being written");
    assert_eq!(left.body.plain(), "Written by the owner, and more");
    assert!(in_drafts(h.state(), "The owner's"), "and its draft is there");
    assert!(h.state().dialog.is_none(), "there is nothing left to ask about");
}

/// A message that was written in meanwhile is asked about anew, and that question waits to be read.
#[test]
fn discard_asks_anew_about_a_message_that_changed_meanwhile() {
    let mut h = window();
    let id = new_message(h.state_mut(), "Asked about");
    h.state_mut().run("compose.close", json!({})).unwrap();
    h.run_steps(45);
    h.state_mut().execute("compose.set", json!({"compose": id, "body": "Something new"})).unwrap();
    press_label(&mut h, "Discard");
    assert!(h.state().session.composing_by_id(id).is_some() && matches!(h.state().dialog, Some(Dialog::DiscardDraft { .. })));
    // (A double click isn't an answer to the new one.)
    press_label(&mut h, "Discard");
    assert!(h.state().session.composing_by_id(id).is_some());
    h.run_steps(45);
    press_label(&mut h, "Discard");
    h.run_steps(2);
    assert!(h.state().session.composing_by_id(id).is_none() && h.state().dialog.is_none());
}

/// Let `ms` go by for the questions.
fn later(h: &mut Window, ms: f64) {
    let now = crate::now_ms() + ms;
    agent_gate::begin(h.state_mut(), now);
}

/// A question an agent brought up and nobody answers goes as Cancel makes it go, and isn't brought up
/// again for a while; one of the owner's waits for as long as it takes.
#[test]
fn a_question_an_agent_brought_up_goes_by_itself() {
    // By a command it was allowed in advance.
    let mut h = window();
    let account = on_imap(h.state_mut());
    assert_eq!(access("ui.graphSwitch"), Some(Access::Owner(Class::Accounts)));
    assert_eq!(all(h.state_mut(), "ui.graphSwitch", json!({"account": account}))["ok"], true);
    h.run_steps(3);
    assert!(up(&h));
    later(&mut h, WAIT_MS - 5_000.0);
    assert!(up(&h));
    later(&mut h, WAIT_MS + 1.0);
    assert!(!up(&h));
    assert_eq!(h.state().session.mailbox.account(account).unwrap().graph_switch, GraphSwitch::NotAsked, "not answered");
    let said = all(h.state_mut(), "ui.graphSwitch", json!({"account": account}));
    assert!(said["error"].as_str().is_some_and(|e| e.contains("isn't asked about it again")), "{said}");
    // By its input.
    let mut h = window();
    let id = new_message(h.state_mut(), "The owner's");
    h.run_steps(3);
    let (req, _rx) = ControlRequest::new("ui.key", json!({"key": "Escape"}));
    let _ = handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![Class::Input]));
    h.state_mut().raw_input_hook(&mut egui::RawInput::default());
    later(&mut h, 0.0);
    h.state_mut().run("compose.close", json!({})).unwrap();
    later(&mut h, 0.0);
    later(&mut h, WAIT_MS + 1.0);
    assert!(!up(&h) && h.state().session.composing_by_id(id).is_some(), "it stays as it was");
    assert_eq!(all(h.state_mut(), "ui.key", json!({"key": "Escape"}))["ok"], false, "no more of it for now");
    // The owner's: with nothing of an agent's before it, after a command of one's, and with the owner's
    // own press in the frame its input was played in.
    for before in ["nothing", "mail.list", "mail.markRead", "input"] {
        let mut h = window();
        new_message(h.state_mut(), "The owner's");
        h.run_steps(3);
        let first = h.state().session.mailbox.messages.keys().next().copied();
        match before {
            "nothing" => {}
            "input" => {
                let (req, _rx) = ControlRequest::new("ui.move", json!({"x": 3.0, "y": 3.0}));
                let _ = handle(h.state_mut(), &egui::Context::default(), &req.from_agent(vec![Class::Input]));
                let press =
                    egui::Event::Key { key: egui::Key::F1, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
                h.state_mut().raw_input_hook(&mut egui::RawInput { events: vec![press], ..Default::default() });
            }
            command => assert_eq!(all(h.state_mut(), command, json!({"ids": [first]}))["ok"], true, "{command}"),
        }
        later(&mut h, 0.0);
        h.state_mut().run("compose.close", json!({})).unwrap();
        later(&mut h, 0.0);
        later(&mut h, 100.0 * WAIT_MS);
        assert!(up(&h), "{before}");
    }
}

/// No answer is a no: the kind of thing isn't asked about again at once.
#[test]
fn a_question_nobody_answered_is_a_no() {
    let mut h = window();
    let ask = |h: &mut Window| agent(h.state_mut(), "sync.offline", json!({"value": true}), Vec::new());
    let rx = ask(&mut h).expect_err("asked");
    later(&mut h, WAIT_MS + 1.0);
    let said: Value = rx.try_recv().unwrap();
    assert!(said["error"].as_str().is_some_and(|e| e.contains("in time")), "{said}");
    let said = ask(&mut h).expect("answered at once");
    assert!(said["error"].as_str().is_some_and(|e| e.contains("isn't asked about it again")), "{said}");
    assert!(h.state().said_no[&Class::Settings].1 - crate::now_ms() <= WAIT_MS + QUIET_MS + 1.0);
}

/// What is being written is saved before an agent's question goes up, when it is due: the question keeps
/// no save waiting behind it, and the yes is for the message as it was saved.
#[test]
fn a_save_that_is_due_comes_before_an_agents_question() {
    let mut h = window();
    let app = h.state_mut();
    let start = app.session.now();
    new_message(app, "Being written");
    app.session.clock.now = Some(start);
    app.draft_autosave_tick(&egui::Context::default());
    app.session.clock.now = Some(start + 5 * 60);
    assert!(!in_drafts(app, "Being written"));
    let rx = agent(app, "compose.send", json!({}), Vec::new()).expect_err("asked");
    assert!(in_drafts(app, "Being written"));
    agent_gate::answer(app, true);
    assert_eq!(rx.try_recv().unwrap()["ok"], true, "the save is no change to what was asked about");
}

/// The stop before an Encrypted send: Remove and Use this key wait to be read as Send unencrypted does.
#[test]
fn remove_and_use_this_key_wait_too() {
    use mailcraft_engine::cmd::encrypting::{Candidate, KeyConflict};
    for label in ["Remove", "Use this key"] {
        let mut h = window();
        let app = h.state_mut();
        let compose = new_message(app, "Asked about");
        let candidates = vec![Candidate { fingerprint: "AB".repeat(20), seen: app.session.now(), from_file: false }];
        let stop = crate::encryption::Stop {
            addresses: vec!["maya@lumen.example".into()],
            conflicts: vec![KeyConflict { address: "kit@lumen.example".into(), candidates }],
            format: mailcraft_model::digital_signature::SignatureFormat::OpenPgp,
            compose,
            shown: Box::new(app.session.compose.clone().unwrap()),
        };
        app.touch_control();
        app.set_dialog(Some(Dialog::EncryptStop(Box::new(stop))));
        h.run_steps(3);
        let to = |h: &Window| h.state().session.composing_by_id(compose).unwrap().to.clone();
        press_label(&mut h, label);
        assert!(up(&h) && to(&h).contains("maya"), "{label}: nobody can have read it yet");
        h.run_steps(20);
        press_label(&mut h, label);
        assert!(up(&h) && to(&h).contains("maya"), "{label}: still not");
        h.run_steps(45);
        press_label(&mut h, label);
        h.run_steps(2);
        assert!(!up(&h), "{label}: read, and answered");
        assert_eq!(to(&h).contains("maya"), label != "Remove");
    }
}

/// Don't Save in a window of the system answers whatever became of the main window; while that window
/// itself can't be seen, it doesn't.
#[test]
fn a_question_in_a_window_of_the_system_is_judged_by_that_window() {
    use egui::{Event, ViewportId, ViewportInfo};
    use std::{cell::RefCell, rc::Rc};
    let shown = || ViewportInfo { focused: Some(true), ..Default::default() };
    let minimized = || ViewportInfo { minimized: Some(true), ..Default::default() };
    let covered = || ViewportInfo { occluded: Some(true), ..Default::default() };
    for (what, root, child, answers) in [
        ("both shown", shown(), shown(), true),
        ("the main one minimized", minimized(), shown(), true),
        ("the main one covered", covered(), shown(), true),
        ("its own covered", shown(), covered(), false),
    ] {
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let events: Rc<RefCell<Vec<Event>>> = Rc::default();
        // (All shown while it opens: a window can't be made while the main one is out of sight.)
        let now = Rc::new(RefCell::new((shown(), shown())));
        let (waiting, of) = (events.clone(), now.clone());
        // (A stand-in backend: as eframe does, it tells each window how all of them are.)
        egui::Context::set_immediate_viewport_renderer(move |ctx, mut viewport| {
            let mut input = egui::RawInput { viewport_id: viewport.ids.this, ..Default::default() };
            input.viewports.insert(ViewportId::ROOT, of.borrow().0.clone());
            input.viewports.insert(viewport.ids.this, of.borrow().1.clone());
            input.events = std::mem::take(&mut *waiting.borrow_mut());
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
                input.viewports.insert(ViewportId::ROOT, now.borrow().0.clone());
                let mut out = ctx.run_ui(input, |ui| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                });
                out.textures_delta.clear();
            }
        };
        let w = app.execute("ui.openWindow", json!({"new": "appointment", "title": "Lunch"})).unwrap()["window"].as_u64().unwrap();
        frames(&mut app, 4);
        let click = |app: &mut MailApp, at: egui::Pos2| {
            for pressed in [true, false] {
                let button = Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
                events.borrow_mut().extend([Event::PointerMoved(at), button]);
                frames(app, 1);
            }
            frames(app, 2);
        };
        let private = app.hit.rect("windowBar", crate::forms::kit::bar::hit_id(w, "private")).unwrap().center();
        click(&mut app, private);
        *now.borrow_mut() = (root, child);
        app.execute("ui.eventWindow", json!({"window": w, "do": "close"})).unwrap();
        frames(&mut app, 45);
        assert!(agent_gate::asks(&app), "{what}");
        let at = app.hit.rect("unsavedDiscard", w).unwrap().center();
        click(&mut app, at);
        assert_eq!(agent_gate::asks(&app), !answers, "{what}");
    }
}

/// Allowed something, an agent opens a dialog only when that is all the dialog can do; never the one that
/// runs any command; and none that works on a message the owner has written in.
#[test]
fn a_grant_opens_only_the_dialogs_that_do_no_more() {
    let open = |h: &mut Window, params: Value, allow: &[Class]| {
        let Ok(said) = agent(h.state_mut(), "ui.dialog", params, allow.to_vec()) else { panic!("asked about") };
        let up = h.state().dialog.is_some();
        assert_eq!(said["ok"], up, "{said}");
        h.state_mut().set_dialog(None);
        up
    };
    for writing in [false, true] {
        let mut h = furnished(writing);
        for query in ["", "Work Offline"] {
            assert!(!open(&mut h, json!({"name": "commands", "query": query}), &[Class::Send]));
            assert!(!open(&mut h, json!({"name": "commands", "query": query}), &Class::ALL));
        }
        assert!(open(&mut h, json!({"name": "subscribe"}), &[Class::Accounts]) && !open(&mut h, json!({"name": "subscribe"}), &[Class::Send]));
        assert!(!open(&mut h, json!({"name": "senders"}), &[Class::Send]), "it deletes, too");
        for name in ["attachItem", "businessCard", "dateTime", "delay", "link", "replyTo", "replace", "symbol", "sendLater", "spelling"] {
            assert!(!open(&mut h, json!({"name": name}), &Class::ALL), "{name}");
        }
    }
}

/// A form is judged by what it is filled in with: a rule that puts mail onto another account's server needs
/// `send`, as `rules.add` does, and a rule already in the list with a button that would do so too.
#[test]
fn a_form_is_judged_by_what_it_is_filled_in_with() {
    let mut h = furnished(false);
    let app = h.state_mut();
    let id = app.session.rows().first().map(|r| r.id).unwrap();
    let own = app.session.mailbox.message(id).unwrap().folder;
    let other = app.execute("account.add", json!({"email": "elsewhere@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let there = app.session.mailbox.folder_of_kind(other, mailcraft_model::FolderKind::Inbox).unwrap();
    let mut open = |folder: u64, allow: &[Class]| {
        let what = json!({"name": "rules", "id": id, "folder": folder});
        let Ok(said) = agent(h.state_mut(), "ui.dialog", what, allow.to_vec()) else { panic!("asked about") };
        let up = h.state().dialog.is_some();
        assert_eq!(said["ok"], up, "{said}");
        h.state_mut().set_dialog(None);
        up
    };
    let all = Class::ALL;
    let without_send: Vec<Class> = all.iter().copied().filter(|c| *c != Class::Send).collect();
    assert!(open(own, &without_send), "within the account");
    assert!(!open(there, &[Class::Settings]) && !open(there, &without_send));
    assert!(open(there, &all));
}

/// An agent's read while the owner is asked about a message doesn't save it behind the question.
#[test]
fn a_read_while_the_owner_is_asked_saves_nothing() {
    for asked in [true, false] {
        let mut h = window();
        let app = h.state_mut();
        new_message(app, "The owner's");
        app.execute("compose.set", json!({"body": "Half a thought"})).unwrap();
        if asked {
            let _ = app.run("compose.close", json!({}));
            assert!(agent_gate::asks(app), "Unsaved Message");
        }
        app.draft_saved_at = Some(app.session.now() - 3600);
        let saved = |app: &MailApp| app.session.mailbox.messages.values().filter(|m| m.draft && m.subject == "The owner's").count();
        let before = saved(app);
        let Ok(said) = agent(app, "mail.list", json!({}), Vec::new()) else { panic!("asked about") };
        assert_eq!(said["ok"], true, "{said}");
        assert_eq!(saved(app) - before, usize::from(!asked), "asked: {asked}");
    }
}
