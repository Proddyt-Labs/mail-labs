// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The question of keeping an IMAP account's categories on its mail server is the owner's to answer
//! and nobody else's, is put once, and is changed in Account Settings.

use std::sync::mpsc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::agent::{Access, Class, access};
use mailcraft_engine::cmd::account::sync_request;
use mailcraft_model::sync::{RemoteFlags, RemoteOp};
use mailcraft_model::{Mailbox, Message};

use super::*;
use crate::people_view::testing::{self, Window};

const YES: &str = "Keep on Server";
const NO: &str = "Keep on This Computer";
const TICK: &str = "Keep categories on the mail server";

/// A mailbox with an IMAP account whose server has a message the owner gave a category, before there
/// was a question.
fn mailbox() -> (Mailbox, Id) {
    let mut s = mailcraft_engine::Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let server = json!({"host": "mail.example.org", "port": 993, "security": "tls"});
    let account = s.run("account.add", &json!({"email": "ada@example.org", "incoming": server, "outgoing": server})).unwrap()["id"].as_u64().unwrap();
    s.run("category.set", &json!({"name": "Private", "color": "#ff0000"})).unwrap();
    let inbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    let mut m = Message { folder: inbox, account, uid: 7, subject: "Hello".into(), categories: vec!["Private".into()], ..Default::default() };
    m.synced = Some(RemoteFlags::of(&m, 7));
    s.mailbox.add_message(m).unwrap();
    let folder = s.mailbox.folder_mut(inbox).unwrap();
    (folder.remote, folder.uid_validity) = ("INBOX".into(), 12);
    (s.mailbox, account)
}

fn window() -> (Window, Id) {
    let (mb, account) = mailbox();
    let mut w = testing::window_on(mb, "view.mail");
    w.state_mut().services.sync = Some(Box::new(|_| mpsc::channel().1));
    w.state_mut().session.prefs.offline = true;
    w.run_steps(3);
    (w, account)
}

fn asked(w: &Window) -> bool {
    matches!(&w.state().dialog, Some(Dialog::Confirm { command, .. }) if command == COMMAND)
}

fn answer(w: &Window, account: Id) -> Option<bool> {
    w.state().session.mailbox.account(account).unwrap().categories_on_server()
}

/// The categories the next Send/Receive would send.
fn going(w: &Window, account: Id) -> Vec<String> {
    let ops = sync_request(&w.state().session, account).unwrap().ops;
    ops.into_iter().flat_map(|op| if let RemoteOp::Keywords { add, .. } = op { add } else { Vec::new() }).collect()
}

fn click(w: &mut Harness<'static, MailApp>, label: &str) {
    // (Time to read the question, which came up by itself.)
    w.run_steps(45);
    w.get_by_label(label).click();
    w.run_steps(4);
}

#[test]
fn the_question_is_put_once_and_nothing_goes_before_a_yes() {
    for (label, said) in [(YES, true), (NO, false)] {
        let (mut w, account) = window();
        assert!(asked(&w) && w.query_by_label_contains("ada@example.org can be kept").is_some());
        assert_eq!((answer(&w, account), going(&w, account).len()), (None, 0));
        click(&mut w, label);
        assert!(!asked(&w));
        assert_eq!(answer(&w, account), Some(said));
        assert_eq!(going(&w, account), if said { vec!["Private".to_string()] } else { Vec::new() });
        // Not again, in this run or the next.
        let kept: Mailbox = serde_json::from_value(serde_json::to_value(&w.state().session.mailbox).unwrap()).unwrap();
        w.state_mut().session.mailbox_changed();
        w.state_mut().categories_put_off.clear();
        w.run_steps(3);
        assert!(!asked(&w));
        assert_eq!(kept.account(account).unwrap().categories_on_server(), Some(said));
    }
}

#[test]
fn not_now_is_no_answer_and_the_next_start_asks_again() {
    let (mut w, account) = window();
    click(&mut w, "Not Now");
    w.state_mut().session.mailbox_changed();
    w.run_steps(3);
    assert!(!asked(&w) && answer(&w, account).is_none() && going(&w, account).is_empty());
    // (A start has put none off.)
    w.state_mut().categories_put_off.clear();
    w.state_mut().session.mailbox_changed();
    w.run_steps(3);
    assert!(asked(&w));
}

/// The account's server, or the name it signs in with, changes while the question is open: the yes
/// was to the other one, and the owner is asked about this one.
#[test]
fn an_answer_about_another_server_is_none() {
    let changes = [json!({"incoming": {"host": "other.example", "port": 993, "security": "tls"}}), json!({"username": "someone.else"})];
    for mut change in changes {
        let (mut w, account) = window();
        assert!(asked(&w));
        change["id"] = json!(account);
        w.state_mut().execute("account.edit", change.clone()).unwrap();
        w.run_steps(4);
        click(&mut w, YES);
        assert_eq!((answer(&w, account), going(&w, account).len()), (None, 0), "{change}");
        w.run_steps(4);
        assert!(asked(&w), "{change}");
        click(&mut w, YES);
        assert_eq!(answer(&w, account), Some(true), "{change}");
    }
}

#[test]
fn no_question_without_a_category_that_waits_for_it() {
    let (mut mb, account) = mailbox();
    let id = mb.messages.values().find(|m| m.subject == "Hello").unwrap().id;
    mb.message_mut(id).unwrap().categories.clear();
    let mut w = testing::window_on(mb, "view.mail");
    w.state_mut().services.sync = Some(Box::new(|_| mpsc::channel().1));
    w.state_mut().session.prefs.offline = true;
    w.run_steps(3);
    assert!(!asked(&w));
    // The first one given asks.
    w.state_mut().execute("mail.categorize", json!({"id": id, "category": "Private", "value": true})).unwrap();
    w.run_steps(3);
    assert!(asked(&w) && answer(&w, account).is_none());
}

/// An agent, whatever it was allowed, and a script on the control channel can't answer, by the
/// command or by the window's buttons; nor can they through a setting or an undo.
#[test]
fn nobody_but_the_owner_answers() {
    let (mut w, account) = window();
    assert_eq!(access(COMMAND), Some(Access::Never));
    let ctx = w.ctx.clone();
    let params = json!({"account": account, "value": true});
    for agent in [None, Some(Vec::new()), Some(Class::ALL.to_vec())] {
        let requests = [
            ("engine.execute", json!({"command": COMMAND, "params": params})),
            (COMMAND, params.clone()),
            (
                "engine.execute",
                json!({"command": "account.edit", "params": {"id": account, "categoriesOnServer": true, "keepCategories": {"keep": true}}}),
            ),
        ];
        for (method, p) in requests {
            let (mut req, _reply) = crate::ControlRequest::new(method, p.clone());
            req.agent.clone_from(&agent);
            let _ = crate::control::handle(w.state_mut(), &ctx, &req);
            assert_eq!(answer(&w, account), None, "{agent:?} {method} {p}");
        }
    }
    // (What an agent asked the owner about, if anything, isn't this.)
    w.state_mut().asking.clear();
    // A click the control channel sends on a button of the question.
    for kind in ["questionAction", "questionCancel"] {
        w.run_steps(6);
        if !asked(&w) {
            w.state_mut().ask_categories(account);
            w.run_steps(6);
        }
        let (req, _reply) = crate::ControlRequest::new("ui.click", json!({"kind": kind, "id": 0}));
        let _ = crate::control::handle(w.state_mut(), &ctx, &req);
        for _ in 0..8 {
            let mut raw = std::mem::take(w.input_mut());
            w.state_mut().raw_input_hook(&mut raw);
            *w.input_mut() = raw;
            w.step();
        }
        assert_eq!(answer(&w, account), None, "{kind}");
    }
    // The owner's own click is another matter.
    w.run_steps(6);
    w.state_mut().set_dialog(None);
    w.state_mut().ask_categories(account);
    w.run_steps(6);
    click(&mut w, YES);
    assert_eq!(answer(&w, account), Some(true));
}

#[test]
fn account_settings_changes_the_answer_and_an_injected_tick_does_not() {
    let (mut w, account) = window();
    click(&mut w, NO);
    w.state_mut().run("account.add", json!({"id": account})).unwrap();
    w.run_steps(4);
    // Injected: neither ticked nor saved.
    w.get_by_label(TICK).scroll_to_me();
    w.run_steps(4);
    w.get_by_label(TICK).click();
    for _ in 0..4 {
        w.state_mut().touch_control();
        w.step();
    }
    w.run_steps(6);
    assert_eq!(egui_kittest::kittest::NodeT::accesskit_node(&w.get_by_label(TICK)).toggled(), Some(egui::accesskit::Toggled::False));
    click(&mut w, TICK);
    click(&mut w, "Save");
    assert_eq!((answer(&w, account), going(&w, account)), (Some(true), vec!["Private".to_string()]));
    // And back.
    w.state_mut().run("account.add", json!({"id": account})).unwrap();
    w.run_steps(4);
    w.get_by_label(TICK).scroll_to_me();
    w.run_steps(4);
    click(&mut w, TICK);
    click(&mut w, "Save");
    assert_eq!((answer(&w, account), going(&w, account).len()), (Some(false), 0));
}

/// A mailbox from a file brings no yes with it.
#[test]
fn an_answer_in_a_file_from_elsewhere_is_not_the_owners() {
    let (mut w, account) = window();
    click(&mut w, YES);
    let app = w.state_mut();
    app.own_mailbox = None;
    app.judge_mailbox();
    assert!(app.unconfirmed);
    assert_eq!(answer(&w, account), None);
}
