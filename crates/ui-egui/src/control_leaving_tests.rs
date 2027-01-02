// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What was asked for through the control channel and wasn't answered: a request whose caller
//! stopped waiting is left alone, and closing answers the rest and keeps a message that was begun
//! ([`crate::control_leaving`]). Every address is invented.

use std::path::PathBuf;
use std::sync::mpsc;

use mailcraft_engine::{Session, store};
use mailcraft_model::{FolderKind, Mailbox};
use serde_json::json;

use crate::{ControlRequest, MailApp, Services};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-control-leaving-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A window over a mailbox file, with an account.
struct Rig {
    app: MailApp,
    ctx: egui::Context,
    path: PathBuf,
    _tmp: Temp,
}

fn rig(name: &str) -> Rig {
    let tmp = Temp::new(name);
    let path = tmp.0.join("mailbox.mailcraft");
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = true;
    app.session.path = Some(path.clone());
    let server = |port| json!({"host": "mail.example.org", "port": port, "security": "tls"});
    app.execute("account.add", json!({"email": "noor@example.org", "incoming": server(993), "outgoing": server(465)})).unwrap();
    Rig { app, ctx: egui::Context::default(), path, _tmp: tmp }
}

impl Rig {
    fn on_disk(&self) -> Mailbox {
        store::open(&self.path).unwrap().mailbox
    }
}

fn asked(app: &mut MailApp, requests: Vec<ControlRequest>) {
    let (tx, rx) = mpsc::channel();
    for request in requests {
        tx.send(request).unwrap();
    }
    app.control_rx = Some(rx);
}

/// A window that was busy for a minute doesn't do what its caller was told it hadn't done, and may
/// have asked for again.
#[test]
fn a_request_whose_caller_stopped_waiting_is_left_alone() {
    let mut r = rig("late");
    let (late, late_answer) = ControlRequest::new("engine.execute", json!({"command": "mail.new", "params": {"subject": "Late"}}));
    let (now, now_answer) = ControlRequest::new("engine.execute", json!({"command": "mail.new", "params": {"subject": "Now"}}));
    let said = crate::control::unanswered(late.ticket(), false);
    assert!(said["error"].as_str().unwrap().contains("was not carried out"), "{said}");
    assert_eq!(said["reason"], json!("notTakenIn"));
    asked(&mut r.app, vec![late, now]);
    r.app.logic(&r.ctx);
    assert!(late_answer.try_recv().is_err());
    assert_eq!(now_answer.try_recv().unwrap()["ok"], json!(true));
    assert_eq!(r.app.session.compose.as_ref().map(|c| c.subject.as_str()), Some("Now"));
}

/// A send that the window hadn't taken in when it closed: its caller is told, and the message is in
/// Drafts, where closing puts it. So is one that the owner was still being asked about.
#[test]
fn a_send_that_came_as_the_window_closed_is_answered_and_the_message_is_in_drafts() {
    let mut r = rig("asked");
    let new = json!({"to": "ines@example.org", "subject": "Asked for", "body": "Half past two."});
    // As `send_message` of the MCP server does: nothing is changed in it after.
    let (begin, begun) = ControlRequest::new("engine.execute", json!({"command": "mail.new", "params": new}));
    asked(&mut r.app, vec![begin.from_agent(Vec::new())]);
    r.app.logic(&r.ctx);
    let compose = begun.try_recv().unwrap()["result"]["compose"].clone();
    let send = json!({"command": "compose.send", "params": {"compose": compose}});
    let (agents, agents_answer) = ControlRequest::new("engine.execute", send.clone());
    asked(&mut r.app, vec![agents.from_agent(Vec::new())]);
    r.app.logic(&r.ctx);
    assert_eq!(r.app.asking.len(), 1, "the owner is asked");
    let (script, script_answer) = ControlRequest::new("engine.execute", send);
    asked(&mut r.app, vec![script]);
    assert!(r.app.close_requested());
    r.app.save_on_exit().unwrap();
    let said = |answer: serde_json::Value| (answer["ok"].clone(), answer["error"].as_str().unwrap().to_string(), answer["reason"].clone());
    let (ok, why, reason) = said(script_answer.try_recv().unwrap());
    assert!(ok == json!(false) && why.contains("was not carried out"), "{why}");
    assert_eq!(reason, json!("notTakenIn"));
    let (ok, why, reason) = said(agents_answer.try_recv().unwrap());
    assert!(ok == json!(false) && why.contains("nothing was done"), "{why}");
    assert_eq!(reason, json!("ownerSilent"));
    // Whoever asks now is told as well: the channel is closed.
    assert!(r.app.control_rx.is_none());
    let mailbox = r.on_disk();
    let kinds: Vec<FolderKind> =
        mailbox.messages.values().filter(|m| m.subject == "Asked for").map(|m| mailbox.folder(m.folder).unwrap().kind).collect();
    assert_eq!(kinds, [FolderKind::Drafts]);
}

/// Ask `method` of the window as a script, or as an agent, and answer the message it began.
fn begun(r: &mut Rig, method: &str, params: serde_json::Value, agent: bool) -> u64 {
    let (request, answer) = ControlRequest::new(method, params);
    asked(&mut r.app, vec![if agent { request.from_agent(Vec::new()) } else { request }]);
    r.app.logic(&r.ctx);
    let answer = answer.try_recv().unwrap();
    answer["result"]["compose"].as_u64().unwrap_or_else(|| panic!("{answer}"))
}

/// A message begun with its text, which nobody has touched since.
fn begun_message(r: &mut Rig) -> u64 {
    begun(r, "mail.new", json!({"to": "ines@example.org", "subject": "Begun", "body": "Half past two."}), true)
}

fn drafts(r: &Rig, subject: &str) -> usize {
    let mailbox = &r.app.session.mailbox;
    mailbox.messages.values().filter(|m| m.subject == subject && mailbox.folder(m.folder).unwrap().kind == FolderKind::Drafts).count()
}

/// The kind of the account's Drafts folder: any other than Drafts, and nothing can be saved there.
fn drafts_kind(r: &mut Rig, was: FolderKind, kind: FolderKind) {
    let account = r.app.session.mailbox.accounts.iter().find(|a| a.email == "noor@example.org").unwrap().id;
    r.app.session.mailbox.folders.iter_mut().find(|f| f.account == account && f.kind == was).unwrap().kind = kind;
}

/// A command can be named in `engine.execute`, or be the request's method itself.
#[test]
fn a_message_begun_by_either_form_of_request_is_in_drafts_when_mailcraft_closes() {
    let mut r = rig("forms");
    let mut subjects = Vec::new();
    for agent in [false, true] {
        for method in ["engine.execute", "command", "mail.new"] {
            let subject = format!("By {method}, agent: {agent}");
            let new = json!({"subject": subject, "body": "Half past two."});
            let params = if method == "mail.new" { new } else { json!({"command": "mail.new", "params": new}) };
            begun(&mut r, method, params, agent);
            subjects.push(subject);
        }
    }
    assert!(r.app.close_requested());
    r.app.save_on_exit().unwrap();
    let mailbox = r.on_disk();
    for subject in subjects {
        let kinds: Vec<FolderKind> =
            mailbox.messages.values().filter(|m| m.subject == subject).map(|m| mailbox.folder(m.folder).unwrap().kind).collect();
        assert_eq!(kinds, [FolderKind::Drafts], "{subject}");
    }
}

/// Nowhere to save it: the window stays open and asks, as for a message the owner has written in.
#[test]
fn a_begun_message_that_cant_be_saved_holds_the_close() {
    for (answer, kept) in [("save", 1), ("discard", 0)] {
        let mut r = rig(&format!("held-{answer}"));
        begun_message(&mut r);
        drafts_kind(&mut r, FolderKind::Drafts, FolderKind::Custom);
        assert!(!r.app.close_requested(), "{answer}: it would be lost");
        assert!(matches!(&r.app.dialog, Some(crate::dialogs::Dialog::DiscardDraft { then, .. }) if then == "quit"), "{answer}");
        drafts_kind(&mut r, FolderKind::Custom, FolderKind::Drafts);
        r.app.dialog = None;
        crate::dialogs::leave_message(&mut r.app, answer, "quit", json!({}));
        assert!(r.app.quit_requested && r.app.close_requested(), "{answer}: answered, it closes");
        assert_eq!(drafts(&r, "Begun"), kept, "{answer}");
    }
}

/// Whatever else closes it while MailCraft stays open keeps it too, or asks the owner.
#[test]
fn a_begun_message_isnt_dropped_by_what_closes_it() {
    let asks = |r: &Rig| matches!(r.app.dialog, Some(crate::dialogs::Dialog::DiscardDraft { .. }));
    // The owner's Close Message, and another mailbox: asked about.
    for command in ["compose.close", "file.new"] {
        let mut r = rig(&format!("owner-{command}"));
        begun_message(&mut r);
        r.app.run(command, json!({})).unwrap();
        assert!(asks(&r) && r.app.session.composing_count() == 1, "{command}");
    }
    // The owner's click on another message in the list, for one in the reading pane (a script's).
    let mut r = rig("select");
    let account = r.app.session.mailbox.accounts.iter().find(|a| a.email == "noor@example.org").unwrap().id;
    let inbox = r.app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let other = mailcraft_model::Message { account, folder: inbox, subject: "Another".into(), ..Default::default() };
    let other = r.app.session.mailbox.add_message(other).unwrap();
    r.app.run("folder.select", json!({"id": inbox})).unwrap();
    begun(&mut r, "mail.new", json!({"subject": "Begun", "body": "Half past two."}), false);
    r.app.run("mail.select", json!({"id": other})).unwrap();
    assert_eq!((drafts(&r, "Begun"), r.app.session.composing_count()), (1, 0), "a click in the list");
    // A script's Close Message, which is asked nothing.
    let mut r = rig("script");
    begun_message(&mut r);
    r.app.execute("compose.close", json!({})).unwrap();
    assert_eq!(drafts(&r, "Begun"), 1, "a script's Close Message");
    // Another mailbox a script or an agent opens: it goes to Drafts of this one first.
    let mut r = rig("another");
    let compose = begun_message(&mut r);
    for agent in [None, Some(Vec::new())] {
        r.app.session.agent = agent;
        assert_eq!(mailcraft_engine::cmd::compose::saves_first(&r.app.session, "file.new", &json!({})), [compose], "another mailbox");
    }
    // Nobody closes MailCraft properly (the computer goes down): the five-minute save has it.
    let mut r = rig("timer");
    begun_message(&mut r);
    let now = r.app.session.now();
    for waited in [0, 300] {
        r.app.session.clock.now = Some(now + waited);
        r.app.draft_autosave_tick(&r.ctx);
    }
    assert_eq!(drafts(&r, "Begun"), 1, "the five-minute save");
}

/// Ask `method` of the window as an agent: what it is answered, `None` while the owner is asked.
fn by_an_agent(r: &mut Rig, method: &str, params: serde_json::Value) -> Option<serde_json::Value> {
    let (request, answer) = ControlRequest::new(method, params);
    asked(&mut r.app, vec![request.from_agent(Vec::new())]);
    r.app.logic(&r.ctx);
    answer.try_recv().ok()
}

/// The owner's script began it: an agent that closes it keeps it, and one that would throw it away
/// asks the owner first.
#[test]
fn a_message_a_script_began_isnt_an_agents_to_drop() {
    let new = json!({"subject": "Begun", "body": "Half past two."});
    let mut r = rig("scripts-closed");
    let compose = begun(&mut r, "mail.new", new.clone(), false);
    assert_eq!(by_an_agent(&mut r, "compose.close", json!({"compose": compose})).unwrap()["ok"], json!(true));
    assert_eq!((drafts(&r, "Begun"), r.app.session.composing_count()), (1, 0), "closed by an agent");
    let mut r = rig("scripts-discarded");
    let compose = begun(&mut r, "mail.new", new, false);
    assert_eq!(by_an_agent(&mut r, "compose.close", json!({"compose": compose, "discard": true})), None, "the owner is asked");
    assert_eq!(r.app.asking.front().map(|a| a.class), Some(mailcraft_engine::agent::Class::Delete));
    crate::agent_gate::answer(&mut r.app, false);
    assert_eq!(r.app.session.composing_count(), 1, "no leaves it open");
}

/// An agent that names the script's message with text of its own began nothing: the message stays the
/// script's, and an agent that closes it keeps it.
#[test]
fn a_message_a_script_began_stays_its_when_an_agent_names_it_with_text() {
    let mut r = rig("scripts-named");
    let compose = begun(&mut r, "mail.new", json!({"subject": "Begun", "body": "Half past two."}), false);
    assert_eq!(begun(&mut r, "compose.popOut", json!({"compose": compose, "subject": "x"}), true), compose, "the same message");
    assert_eq!(by_an_agent(&mut r, "compose.close", json!({"compose": compose})).unwrap()["ok"], json!(true));
    assert_eq!((drafts(&r, "Begun"), r.app.session.composing_count()), (1, 0));
}

/// `save: true` is asked for by name: the message goes to Drafts, whoever began it and closes it.
#[test]
fn closing_its_window_with_save_puts_an_agents_begun_message_in_drafts() {
    let mut r = rig("window-save");
    let compose = begun_message(&mut r);
    assert!(r.app.windows.of_compose(compose).is_some(), "an agent's opens in a window of its own");
    // (Closing a window asks the owner unless they allowed it in advance.)
    let (close, closed) = ControlRequest::new("ui.closeWindow", json!({"compose": compose, "save": true}));
    asked(&mut r.app, vec![close.from_agent(vec![mailcraft_engine::agent::Class::Delete])]);
    r.app.logic(&r.ctx);
    let said = closed.try_recv().unwrap();
    assert_eq!(said["ok"], json!(true), "{said}");
    assert_eq!((drafts(&r, "Begun"), r.app.session.composing_count()), (1, 0));
}

/// Put aside for another message, it goes to Drafts as one with changes does; and until it is
/// saved, `ui.inspect` says there is something in it that isn't.
#[test]
fn a_begun_message_put_aside_for_another_is_in_drafts() {
    let mut r = rig("aside");
    begun(&mut r, "mail.new", json!({"subject": "Begun", "body": "Half past two."}), false);
    let changed = |r: &mut Rig| {
        let said = crate::control::inspect(&mut r.app, &r.ctx.clone());
        let of = |c: &&serde_json::Value| c["subject"] == json!("Begun");
        said["beingWritten"].as_array().unwrap().iter().find(of).unwrap()["changed"].clone()
    };
    assert_eq!(changed(&mut r), json!(true));
    r.app.run("mail.new", json!({})).unwrap();
    assert_eq!((drafts(&r, "Begun"), changed(&mut r)), (1, json!(false)));
}

/// An agent that closes the message it began itself lets it go, as `send_message` does when the
/// owner says no; and a message begun with nothing in it is nobody's text.
#[test]
fn a_begun_message_its_agent_closes_or_with_nothing_in_it_isnt_kept() {
    let mut r = rig("let-go");
    let compose = begun_message(&mut r);
    let (close, closed) = ControlRequest::new("compose.close", json!({"compose": compose}));
    asked(&mut r.app, vec![close.from_agent(Vec::new())]);
    r.app.logic(&r.ctx);
    assert_eq!(closed.try_recv().unwrap()["ok"], json!(true));
    begun(&mut r, "mail.new", json!({"subject": " "}), true);
    assert!(r.app.close_requested());
    assert!(!r.app.session.mailbox.messages.values().any(|m| m.draft));
}
