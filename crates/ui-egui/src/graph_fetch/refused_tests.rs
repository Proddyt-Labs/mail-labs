// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A password that an Exchange or JMAP server turns down while a message is downloaded is let go of,
//! as after a Send/Receive: the messages read after it, by an agent or the owner, don't try it again
//! (a domain account is locked by a few of those). An IMAP server's no that doesn't call it wrong keeps
//! it, and the reads after it wait (#2804).

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{GraphFetchResult, ServerMessage, SignInNo};
use mailcraft_model::{Body, FolderKind, Mailbox, Message};

use super::*;
use crate::Services;
use crate::control::{ControlRequest, Outcome};

/// The secret each job went with, and where its answer goes.
type Jobs = Arc<Mutex<Vec<(String, mpsc::Sender<GraphFetchResult>)>>>;

const NOW: i64 = 1_791_993_600;

/// A window with an account of `kind` ("exchange", "jmap" or "imap") signed in with "old-password", whose Inbox
/// holds three old messages of which only the previews are here, and a host that keeps every job.
fn window(kind: &str) -> (MailApp, Id, Vec<Id>, Jobs) {
    let mut app = MailApp::new(Session::at(Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let server = if kind == "exchange" {
        json!({"email": "ada@example.org", "kind": kind, "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}})
    } else if kind == "imap" {
        json!({"email": "ada@example.org", "kind": kind, "incoming": {"host": "imap.example.org"}})
    } else {
        json!({"email": "ada@example.org", "kind": kind, "jmap": {"session": "https://jmap.example.org/jmap/session"}})
    };
    let account = app.execute("account.add", server).unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(account, "old-password".into());
    app.session.sync_progress.full_paused = true;
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    if kind == "imap" {
        let f = app.session.mailbox.folder_mut(inbox).unwrap();
        (f.remote, f.uid_validity) = ("INBOX".into(), 7);
    }
    let ids = (0..3)
        .map(|n| {
            let old = Message {
                account,
                folder: inbox,
                subject: "Old".into(),
                received: NOW - 400 * 86_400,
                unfetched: true,
                body: Body { text: "A preview".into(), html: None },
                uid: if kind == "imap" { n + 1 } else { 0 },
                server: (kind != "imap").then(|| ServerMessage { id: format!("M{n}"), folder: "F1".into(), ..Default::default() }),
                ..Default::default()
            };
            app.session.mailbox.add_message(old).unwrap()
        })
        .collect();
    let jobs: Jobs = Default::default();
    let (ews, jmap, imap) = (jobs.clone(), jobs.clone(), jobs.clone());
    app.services.imap_fetch = Some(Box::new(move |job: ImapFetchJob| keep(&imap, job.secret.to_string())));
    app.services.ews_fetch = Some(Box::new(move |job: EwsFetchJob| keep(&ews, job.secret.to_string())));
    app.services.jmap_fetch = Some(Box::new(move |job: JmapFetchJob| keep(&jmap, job.secret.to_string())));
    (app, account, ids, jobs)
}

fn keep(jobs: &Jobs, secret: String) -> mpsc::Receiver<GraphFetchResult> {
    let (tx, rx) = mpsc::channel();
    jobs.lock().unwrap().push((secret, tx));
    rx
}

/// An agent reads message `id`: whether it waits for its download.
fn read(app: &mut MailApp, id: Id) -> bool {
    let (request, _) = ControlRequest::new("engine.execute", json!({"command": "mail.get", "params": {"id": id}}));
    matches!(crate::agent_gate::screen(app, &request.from_agent(Vec::new()), &[]).unwrap(), Outcome::Pending)
}

/// The oldest job is answered: its server turned the sign-in down.
fn refuse(jobs: &Jobs, account: Id) {
    let (_, tx) = jobs.lock().unwrap().remove(0);
    let errors = vec!["turned down".to_string()];
    let _ = tx.send(GraphFetchResult { account, email: "ada@example.org".into(), auth_refused: true, errors, ..Default::default() });
}

#[test]
fn a_password_refused_to_an_agents_read_is_not_tried_for_the_next_message() {
    for kind in ["exchange", "jmap", "imap"] {
        let (mut app, account, ids, jobs) = window(kind);
        assert!(read(&mut app, ids[0]), "{kind}");
        refuse(&jobs, account);
        app.poll_agent_reads();
        assert!(!read(&mut app, ids[1]) && !read(&mut app, ids[2]), "{kind}: nothing more is asked of the server");
        assert!(jobs.lock().unwrap().is_empty(), "{kind}");
        assert!(!app.passwords.contains_key(&account) && app.jmap_refused.contains(&account), "{kind}");
    }
}

#[test]
fn a_password_refused_to_an_opened_message_is_not_tried_for_the_next_one() {
    for kind in ["exchange", "jmap", "imap"] {
        let (mut app, account, ids, jobs) = window(kind);
        app.session.view.folder = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        app.session.sel.messages = vec![ids[0]];
        app.drive_fetch();
        assert_eq!(jobs.lock().unwrap().len(), 1, "{kind}");
        refuse(&jobs, account);
        app.drive_fetch();
        app.session.sel.messages = vec![ids[1]];
        app.drive_fetch();
        assert!(jobs.lock().unwrap().is_empty(), "{kind}: nothing more is asked of the server");
        assert!(app.jmap_refused.contains(&account), "{kind}: the pane says to sign in again");
    }
}

/// Two were under way when the owner gave the new password: the second refusal is of the old one.
#[test]
fn a_late_refusal_of_the_old_password_leaves_the_new_one() {
    for kind in ["exchange", "jmap"] {
        let (mut app, account, ids, jobs) = window(kind);
        assert!(read(&mut app, ids[0]) && read(&mut app, ids[1]), "{kind}");
        refuse(&jobs, account);
        app.poll_agent_reads();
        app.adopt_password(account, "new-password".into());
        refuse(&jobs, account);
        app.poll_agent_reads();
        assert!(read(&mut app, ids[2]), "{kind}");
        assert_eq!(jobs.lock().unwrap()[0].0, "new-password", "{kind}");
    }
}

/// The owner corrected the user name meanwhile, with the same password: the refusal was of the name
/// before, and costs the password nothing (#1556).
#[test]
fn a_late_refusal_of_the_old_user_name_leaves_the_password() {
    for kind in ["exchange", "jmap"] {
        let (mut app, account, ids, jobs) = window(kind);
        assert!(read(&mut app, ids[0]), "{kind}");
        app.session.mailbox.accounts.iter_mut().find(|a| a.id == account).unwrap().username = "somebody.else".into();
        refuse(&jobs, account);
        app.poll_agent_reads();
        assert!(app.passwords.contains_key(&account) && !app.jmap_refused.contains(&account), "{kind}");
    }
}

/// A host that holds the credential itself renews it for its next Send/Receive: a download it is turned
/// down for doesn't end those.
#[test]
fn a_credential_the_host_holds_is_left_to_the_host() {
    let (mut app, account, ids, jobs) = window("jmap");
    app.services.jmap_host_credentials = Some(Box::new(|_| true));
    assert!(read(&mut app, ids[0]));
    refuse(&jobs, account);
    app.poll_agent_reads();
    assert!(!app.jmap_refused.contains(&account));
}

/// The oldest job is answered: its server wouldn't have the sign-in, and doesn't say why.
fn unclear(jobs: &Jobs, account: Id) {
    let (_, tx) = jobs.lock().unwrap().remove(0);
    let no = SignInNo { said: "too many connections".into(), ask: false };
    let _ = tx.send(GraphFetchResult { account, sign_in_unclear: Some(no), errors: vec!["no".into()], ..Default::default() });
}

/// #2804: the password is kept, and an agent's next read doesn't show it again before the wait is over.
#[test]
fn an_unclear_no_to_an_agents_read_keeps_the_password_and_the_next_reads_wait() {
    let (mut app, account, ids, jobs) = window("imap");
    assert!(read(&mut app, ids[0]));
    unclear(&jobs, account);
    app.poll_agent_reads();
    assert!(app.passwords.contains_key(&account) && !app.jmap_refused.contains(&account));
    assert!(app.session.sign_in_waits(account, false));
    assert!(!read(&mut app, ids[1]) && jobs.lock().unwrap().is_empty());
}

/// A password just typed is shown by the next Send/Receive first, not by an agent's read; and what is
/// still heard of the one before it says nothing of it.
#[test]
fn an_agents_read_leaves_a_password_just_typed_to_the_next_run() {
    let (mut app, account, ids, jobs) = window("imap");
    assert!(read(&mut app, ids[0]));
    app.adopt_password(account, "new-password".into());
    assert!(!read(&mut app, ids[1]), "a run tries it first");
    unclear(&jobs, account);
    app.poll_agent_reads();
    assert!(!app.session.sign_in_waits(account, false), "the no was to the old one");
    assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("new-password"));
}

/// So with the same password typed again, which may be right by now: what is still heard of the time
/// before says nothing of it, and a run tries it first.
#[test]
fn an_older_no_says_nothing_of_the_same_password_typed_again() {
    let (mut app, account, ids, jobs) = window("imap");
    assert!(read(&mut app, ids[0]));
    app.adopt_password(account, "old-password".into());
    unclear(&jobs, account);
    app.poll_agent_reads();
    assert!(!app.session.sign_in_waits(account, false), "the no was to the one before");
    assert!(!read(&mut app, ids[1]), "a run tries it first");
}

/// Removing MailCraft's data leaves no secret with an agent's read under way.
#[test]
fn an_agents_read_under_way_can_let_go_of_its_secret() {
    let (mut app, account, ids, jobs) = window("exchange");
    assert!(read(&mut app, ids[0]));
    app.fetching.agents.iter_mut().for_each(agents::AgentRead::forget_secret);
    refuse(&jobs, account);
    app.poll_agent_reads();
    assert!(app.fetching.agents.is_empty() && app.fetching.with.is_empty());
}
