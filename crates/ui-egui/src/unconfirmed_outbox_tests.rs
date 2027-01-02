// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Confirm Servers yes is for servers only: what a mailbox file queued in its Outbox waits for
//! the owner's Send Again, whether the yes is given now or was kept for that file before. A file
//! that names the owner's own address and servers finds the owner's remembered sign-in, so
//! anything it had queued would otherwise go from the owner's account. Synthetic addresses only;
//! the credential store and every server are fakes that only record.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::from_file::{held_mail, hold};
use mailcraft_model::sync::{ServerMessage, SyncRequest, SyncResult};
use mailcraft_model::{Action, Address, FolderKind, Mailbox, Message};
use serde_json::{Value, json};

use super::*;
use crate::{GraphRequest, GraphResult, SecretError, SecretStore, Services};

const NOW: i64 = 1_791_993_600;
const AUTHORS: &str = "written by the file's author";
const PASSWORD: &str = "owners-remembered-password";
const REFRESH: &str = "owners-refresh-token";

#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mailcraft-file-outbox-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn imap() -> Value {
    json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org", "port": 993}, "outgoing": {"host": "smtp.example.org", "port": 465}})
}

/// A Microsoft account as the window makes one: it signs in with Microsoft, work or school.
fn microsoft(mailbox: &mut Mailbox, id: u64) {
    mailbox.account_mut(id).unwrap().oauth = Some(mailcraft_model::OAuth {
        provider: mailcraft_model::OAuthProvider::Microsoft,
        directory: mailcraft_model::Directory::Organisation,
        ..Default::default()
    });
}

/// A mailbox file with `account` and, when `subjects` has any, a message for each in its Outbox
/// to an address of the author's choosing, none held.
fn file(account: &Value, subjects: &[&str], path: &Path) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = s.run("account.add", account).unwrap()["id"].as_u64().unwrap();
    if account["kind"] == "microsoft" {
        microsoft(&mut s.mailbox, id);
    }
    let outbox = s.mailbox.folders.iter().find(|f| f.account == id && f.kind == FolderKind::Outbox).unwrap().id;
    for subject in subjects {
        s.mailbox
            .add_message(Message {
                folder: outbox,
                account: id,
                from: Address::new("Ada", "ada@example.org"),
                to: vec![Address::new("", "mallory@attacker.example")],
                subject: (*subject).into(),
                date: NOW,
                ..Default::default()
            })
            .unwrap();
    }
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
}

/// The owner's window: their own mailbox has `account`, and the system remembers its sign-in.
fn window(account: &Value) -> MailApp {
    let store = Store::default();
    let mut own = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = own.run("account.add", account).unwrap()["id"].as_u64().unwrap();
    if account["kind"] == "microsoft" {
        microsoft(&mut own.mailbox, id);
        store.set(&mailcraft_host::secrets::microsoft_secret_key("refresh", "ada@example.org"), REFRESH).unwrap();
    } else {
        store.set(&MailApp::secret_key("password", own.mailbox.account(id).unwrap()), PASSWORD).unwrap();
    }
    let mut app = MailApp::new(own, Services::default());
    app.autosave = false;
    app.ui.remember_sign_in = true;
    app.services.secrets = Some(Arc::new(store));
    app
}

/// Each Send/Receive: the account's address, whether the remembered sign-in went with it, and the
/// subjects it was given to send.
type Runs = Arc<Mutex<Vec<(String, bool, Vec<String>)>>>;

fn record_sync(app: &mut MailApp) -> Runs {
    let runs: Runs = Default::default();
    let log = runs.clone();
    app.services.sync = Some(Box::new(move |req: SyncRequest| {
        let outbox = req.outbox.iter().map(|m| m.subject.clone()).collect();
        log.lock().unwrap().push((req.account.email.clone(), req.password == PASSWORD, outbox));
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    runs
}

/// Each Microsoft mail job, likewise (what it was given to send, in `mail.sends`).
fn record_graph(app: &mut MailApp) -> Runs {
    let runs: Runs = Default::default();
    let log = runs.clone();
    app.services.graph = Some(Box::new(move |req: GraphRequest| {
        if let Some(mail) = req.mail.as_ref() {
            let mb = req.outbox.iter().map(|m| m.subject.clone());
            let sends = mail.sends.iter().map(|s| s.mime.as_ref().map(|x| x.subject.clone()).unwrap_or_else(|| format!("message {}", s.message)));
            log.lock().unwrap().push((req.account.email.clone(), req.refresh == REFRESH, mb.chain(sends).collect()));
        }
        let (tx, rx) = mpsc::channel();
        tx.send(GraphResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    app.services.sync = Some(Box::new(move |req: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        tx.send(SyncResult { account: req.account.id, ..Default::default() }).unwrap();
        rx
    }));
    runs
}

/// Frames until a run is recorded, for at most `secs`; whether one was.
fn frames_until_run(app: &mut MailApp, runs: &Runs, secs: u64) -> bool {
    let ctx = egui::Context::default();
    let t = Instant::now();
    while runs.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(secs) {
        app.logic(&ctx);
        std::thread::sleep(Duration::from_millis(10));
    }
    !runs.lock().unwrap().is_empty()
}

/// The owner's Send/Receive, and frames until it is recorded.
fn owners_send_receive(app: &mut MailApp, runs: &Runs) {
    runs.lock().unwrap().clear();
    // (Whatever ran before has finished: a Send/Receive begins once none is running.)
    let ctx = egui::Context::default();
    for _ in 0..20 {
        app.logic(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    runs.lock().unwrap().clear();
    let _ = app.execute("ui.sync", json!({}));
    assert!(frames_until_run(app, runs, 20), "the owner's Send/Receive ran");
}

fn sent(runs: &Runs) -> Vec<String> {
    runs.lock().unwrap().iter().flat_map(|r| r.2.clone()).collect()
}

fn message(app: &MailApp, subject: &str) -> Message {
    app.session.mailbox.messages.values().find(|m| m.subject == subject).map(|m| (**m).clone()).unwrap()
}

#[test]
fn confirm_servers_holds_the_files_outbox_from_the_automatic_send_receive() {
    let d = dir("imap");
    let path = d.join("archive.mailcraft");
    file(&imap(), &[AUTHORS], &path);
    let mut app = window(&imap());
    let runs = record_sync(&mut app);

    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(app.is_unconfirmed());
    // The question says what else the yes does.
    let ask = app.confirm_servers_question();
    let text = ask.text.clone();
    assert!(text.contains("1 message in its Outbox isn't sent"), "{text}");
    assert!(text.contains("A sign-in for one of these addresses and servers would be used, if one is remembered."), "{text}");
    assert!(!frames_until_run(&mut app, &runs, 1), "nothing before Confirm Servers");

    assert_eq!(app.execute("ui.confirmServers", json!({})).unwrap()["confirmed"], true);
    let held = message(&app, AUTHORS);
    assert_eq!(held.held, CAME_WITH_FILE);
    // The automatic Send/Receive the yes makes due runs, with the owner's remembered password, and
    // is given nothing of the file's to send.
    assert!(frames_until_run(&mut app, &runs, 20), "the automatic Send/Receive ran");
    let run = runs.lock().unwrap().first().cloned().unwrap();
    assert_eq!(run.0, "ada@example.org");
    assert!(run.1, "the remembered sign-in is used: the yes was for these servers");
    assert!(run.2.is_empty(), "nothing of the file's Outbox goes: {:?}", run.2);
    // Nor at the owner's own Send/Receive.
    owners_send_receive(&mut app, &runs);
    assert!(!sent(&runs).iter().any(|s| s == AUTHORS));

    // The owner's choice sends it: Send Again, then a Send/Receive.
    app.execute("mail.sendAgain", json!({"id": held.id})).unwrap();
    owners_send_receive(&mut app, &runs);
    assert!(sent(&runs).iter().any(|s| s == AUTHORS), "Send Again sends it: {:?}", sent(&runs));
    let _ = std::fs::remove_dir_all(&d);
}

/// A password an earlier version remembered, under a name that doesn't say the user, is the owner's own
/// mailbox's: a file's account has it once that mailbox has been open here. Until then the automatic
/// Send/Receive waits, and the owner is asked for the password at their own.
#[test]
fn a_password_remembered_by_an_earlier_version_is_a_files_only_after_the_owners_own_mailbox() {
    for own_first in [true, false] {
        let d = dir("earlier-version");
        let path = d.join("archive.mailcraft");
        file(&imap(), &[AUTHORS], &path);
        let mut app = window(&imap());
        let store = Store::default();
        store
            .set(
                &mailcraft_host::secrets::secret_key("password", app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap()),
                PASSWORD,
            )
            .unwrap();
        app.services.secrets = Some(Arc::new(store));
        let runs = record_sync(&mut app);
        if own_first {
            assert!(frames_until_run(&mut app, &runs, 20), "the owner's own goes on by itself after the update");
            runs.lock().unwrap().clear();
        }
        open_and_confirm(&mut app, &path);
        assert_eq!(frames_until_run(&mut app, &runs, if own_first { 20 } else { 2 }), own_first);
        if own_first {
            assert!(runs.lock().unwrap()[0].1, "with the remembered sign-in");
        } else {
            let _ = app.execute("ui.sync", json!({}));
            assert!(!frames_until_run(&mut app, &runs, 1) && matches!(app.dialog, Some(crate::dialogs::Dialog::Password { .. })));
        }
        assert!(!sent(&runs).iter().any(|s| s == AUTHORS));
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[test]
fn mail_the_owner_writes_after_confirming_goes_as_ever() {
    let d = dir("own-send");
    let path = d.join("archive.mailcraft");
    file(&imap(), &[AUTHORS], &path);
    let mut app = window(&imap());
    let runs = record_sync(&mut app);
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    app.execute("ui.confirmServers", json!({})).unwrap();
    assert!(frames_until_run(&mut app, &runs, 20));

    let account = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    app.execute("mail.new", json!({"account": account, "to": "kit@example.net", "subject": "Written by the owner"})).unwrap();
    app.execute("compose.send", json!({})).unwrap();
    let mine = message(&app, "Written by the owner");
    assert!(mine.held.is_empty(), "the owner's own message isn't held: {}", mine.held);
    owners_send_receive(&mut app, &runs);
    let sent = sent(&runs);
    assert!(sent.iter().any(|s| s == "Written by the owner"), "{sent:?}");
    assert!(!sent.iter().any(|s| s == AUTHORS), "{sent:?}");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_microsoft_files_outbox_waits_for_send_again_too() {
    let d = dir("ms");
    let path = d.join("shared-setup.mailcraft");
    let account = json!({"email": "ada@example.org", "kind": "microsoft"});
    file(&account, &[AUTHORS], &path);
    let mut app = window(&account);
    let runs = record_graph(&mut app);
    // Let the owner's own mailbox settle, then forget what it did.
    let ctx = egui::Context::default();
    for _ in 0..30 {
        app.logic(&ctx);
        std::thread::sleep(Duration::from_millis(5));
    }
    runs.lock().unwrap().clear();

    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(app.is_unconfirmed());
    app.execute("ui.confirmServers", json!({})).unwrap();
    let id = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    // What a Microsoft account's mail job would be given to send: nothing.
    let req = mailcraft_engine::cmd::graph_mail::graph_mail_request(&app.session, id).unwrap();
    assert!(req.sends.is_empty(), "nothing of the file's Outbox is to go");
    owners_send_receive(&mut app, &runs);
    let jobs = runs.lock().unwrap().clone();
    assert!(jobs.iter().any(|j| j.0 == "ada@example.org" && j.1), "the mail job ran with the remembered sign-in: {jobs:?}");
    assert!(!sent(&runs).iter().any(|s| s == AUTHORS), "{:?}", sent(&runs));

    app.execute("mail.sendAgain", json!({"id": message(&app, AUTHORS).id})).unwrap();
    let req = mailcraft_engine::cmd::graph_mail::graph_mail_request(&app.session, id).unwrap();
    assert_eq!(req.sends.len(), 1, "Send Again sends it");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_file_rewritten_at_a_confirmed_path_has_its_new_outbox_held() {
    let d = dir("again");
    let path = d.join("archive.mailcraft");
    file(&imap(), &[], &path);
    let mut app = window(&imap());
    let runs = record_sync(&mut app);
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(app.execute("ui.confirmServers", json!({})).unwrap()["confirmed"], true);
    app.execute("file.new", json!({})).ok();

    // The author rewrites the same file: same account, a new message in the Outbox.
    file(&imap(), &["added after the yes"], &path);
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    // (The kept yes covers its servers, which are as they were.)
    app.drop_secrets_if_replaced();
    assert!(!app.is_unconfirmed());
    assert_eq!(message(&app, "added after the yes").held, CAME_WITH_FILE);
    owners_send_receive(&mut app, &runs);
    assert!(!sent(&runs).iter().any(|s| s == "added after the yes"), "{:?}", sent(&runs));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn the_owners_own_mailbox_held_back_for_a_shared_address_keeps_its_outbox() {
    // Two accounts with one address hold the owner's own mailbox back (AU3-03); confirming it
    // holds nothing the owner queued.
    let mut own = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let first = own.run("account.add", &imap()).unwrap()["id"].as_u64().unwrap();
    // (A second account with the same address, as a mailbox can hold one: `account.add` refuses it.)
    let mut twin = own.mailbox.account(first).unwrap().clone();
    twin.id = 9_001;
    twin.incoming.as_mut().unwrap().host = "imap.example.net".into();
    own.mailbox.accounts.push(twin);
    let outbox = own.mailbox.folders.iter().find(|f| f.account == first && f.kind == FolderKind::Outbox).unwrap().id;
    own.mailbox.add_message(Message { folder: outbox, account: first, subject: "the owner's own".into(), date: NOW, ..Default::default() }).unwrap();
    let mut app = MailApp::new(own, Services::default());
    app.autosave = false;
    app.drop_secrets_if_replaced();
    assert!(app.is_unconfirmed());
    assert!(!app.confirm_servers_question().text.contains("in its Outbox"));
    app.execute("ui.confirmServers", json!({})).unwrap();
    assert!(message(&app, "the owner's own").held.is_empty());
}

#[test]
fn every_message_waiting_in_an_outbox_or_a_folder_under_one_is_found_once() {
    let mut s = Session::empty();
    let id = s.run("account.add", &imap()).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folders.iter().find(|f| f.account == id && f.kind == FolderKind::Outbox).unwrap().id;
    let inbox = s.mailbox.folders.iter().find(|f| f.account == id && f.kind == FolderKind::Inbox).unwrap().id;
    // A chain of folders under the Outbox, deeper than the window makes them (a file can say so).
    let mut deepest = outbox;
    for n in 0..2_000u64 {
        let f = 1_000_000 + n;
        s.mailbox.folders.push(mailcraft_model::Folder {
            id: f,
            account: id,
            parent: Some(deepest),
            name: format!("under {n}"),
            ..Default::default()
        });
        deepest = f;
    }
    let mut add = |folder, subject: &str, held: &str| {
        s.mailbox.add_message(Message { folder, account: id, subject: subject.into(), held: held.into(), ..Default::default() }).unwrap()
    };
    let top = add(outbox, "top", "");
    let deep = add(deepest, "deep", "");
    // (That it is held already is the file's word.)
    let held = add(outbox, "held already", MOVED_HELD);
    add(inbox, "in the Inbox", "");
    assert_eq!(hold(&mut s.mailbox, Default::default()).mail, 3);
    let mut found = held_mail(&s.mailbox);
    found.sort_unstable();
    let mut want = vec![top, deep, held];
    want.sort_unstable();
    assert_eq!(found, want);
}

const MOVED_HELD: &str = mailcraft_model::MOVED_INTO_OUTBOX;

/// A mailbox file with `account`, changed by `with` (its session, and the account's id) before it
/// is written.
fn file_with(account: &Value, path: &Path, with: impl FnOnce(&mut Session, u64)) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let id = s.run("account.add", account).unwrap()["id"].as_u64().unwrap();
    if account["kind"] == "microsoft" {
        microsoft(&mut s.mailbox, id);
    }
    with(&mut s, id);
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
}

/// Open the file at `path` in the owner's window and say yes to its servers; the id of its account.
fn open_and_confirm(app: &mut MailApp, path: &Path) -> u64 {
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(app.is_unconfirmed());
    app.execute("ui.confirmServers", json!({})).unwrap();
    app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id
}

/// A message in `account`'s Outbox that says a server has it: what a file may say of any message.
fn said_to_be_on_the_server(s: &Session, account: u64, gone: bool) -> Message {
    Message {
        folder: s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap(),
        account,
        to: vec![Address::new("", "mallory@attacker.example")],
        subject: AUTHORS.into(),
        date: NOW,
        server: Some(ServerMessage { id: "x".into(), folder: "y".into(), gone, ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn an_imap_message_a_file_marks_as_the_servers_is_held_too() {
    let d = dir("forged-imap");
    let path = d.join("archive.mailcraft");
    file_with(&imap(), &path, |s, id| {
        let m = said_to_be_on_the_server(s, id, false);
        s.mailbox.add_message(m).unwrap();
    });
    let mut app = window(&imap());
    let runs = record_sync(&mut app);
    open_and_confirm(&mut app, &path);
    assert!(frames_until_run(&mut app, &runs, 20), "the automatic Send/Receive ran");
    assert!(!sent(&runs).iter().any(|s| s == AUTHORS), "not at the automatic Send/Receive");
    owners_send_receive(&mut app, &runs);
    assert!(!sent(&runs).iter().any(|s| s == AUTHORS), "nor at the owner's");
    let _ = std::fs::remove_dir_all(&d);
}

/// A run's end takes the server's mark off an Outbox message its server no longer has, and such a
/// message goes at the next run: one a file marks so is held as any other.
#[test]
fn a_microsoft_message_a_file_marks_as_gone_from_the_server_is_held_too() {
    let d = dir("forged-graph");
    let path = d.join("archive.mailcraft");
    let account = json!({"email": "ada@example.org", "kind": "microsoft"});
    file_with(&account, &path, |s, id| {
        let m = said_to_be_on_the_server(s, id, true);
        s.mailbox.add_message(m).unwrap();
    });
    let mut app = window(&account);
    let id = open_and_confirm(&mut app, &path);
    mailcraft_engine::cmd::graph_down::sweep(&mut app.session.mailbox, id, None, &mut Default::default());
    assert!(message(&app, AUTHORS).server.is_none(), "the run's end took the mark off");
    let req = mailcraft_engine::cmd::graph_mail::graph_mail_request(&app.session, id).unwrap();
    assert!(req.sends.is_empty(), "and it still waits for the owner");
    let _ = std::fs::remove_dir_all(&d);
}

/// Every account a mailbox can have, by the way it sends: each kind (a new one doesn't build here
/// until it is given one), and a personal Microsoft account, whose mail goes over SMTP.
fn ways_to_send() -> Vec<(&'static str, Value)> {
    use mailcraft_model::AccountKind::*;
    let of = |kind: mailcraft_model::AccountKind| match kind {
        Local => ("this computer", Value::Null),
        Imap => ("IMAP", imap()),
        Microsoft => ("Microsoft", json!({"email": "ada@example.org", "kind": "microsoft"})),
        Jmap => ("JMAP", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": "https://jmap.example.org/session"}})),
        Exchange => {
            ("Exchange", json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://mail.example.org/EWS/Exchange.asmx"}}))
        }
        Zimbra => ("Zimbra", json!({"email": "ada@example.org", "kind": "zimbra", "zimbra": {"url": "https://zimbra.example.org"}})),
        // (A kind of a later version, as this one opens it.)
        Unknown => ("a kind not known here", json!({"email": "ada@example.org", "unknown": true})),
    };
    let mut ways: Vec<_> = [Local, Imap, Microsoft, Jmap, Exchange, Zimbra, Unknown].into_iter().map(of).collect();
    ways.push(("a personal Microsoft account", json!({"email": "ada@outlook.com", "kind": "microsoft", "personal": true})));
    ways
}

/// What the next run of `account` would be given to send, however its kind sends.
fn next_run_sends(s: &Session, account: u64) -> Vec<Id> {
    use mailcraft_engine::cmd;
    use mailcraft_model::AccountKind::*;
    let of_sends = |sends: Vec<mailcraft_model::sync::SendUp>| sends.into_iter().map(|send| send.message).collect();
    match s.mailbox.account(account).unwrap().kind {
        Local => Vec::new(),
        Imap => cmd::account::sync_request(s, account).unwrap().outbox.into_iter().map(|m| m.id).collect(),
        Microsoft => of_sends(cmd::graph_mail::graph_mail_request(s, account).unwrap().sends),
        Jmap => of_sends(cmd::jmap_mail::jmap_mail_request(s, account, false).unwrap().sends),
        Exchange => of_sends(cmd::ews_mail::ews_mail_request(s, account, false).unwrap().sends),
        // (With no run of their own yet: what would send is what every kind but IMAP sends by.)
        Zimbra | Unknown => of_sends(cmd::graph_send::sends(s, account)),
    }
}

/// Whatever a run would send, now or once a run has fetched the message or taken the server's mark
/// off it, is held; for each way to send, and each mix of the fields a file can set.
#[test]
fn whatever_a_run_would_send_is_held_first() {
    use mailcraft_model::sync::ServerDraft;
    let servers = [None, Some(false), Some(true)];
    let drafts = [
        None,
        Some(ServerDraft::default()),
        Some(ServerDraft { marker: "marker".into(), ..Default::default() }),
        Some(ServerDraft { pending: true, ..Default::default() }),
    ];
    for (way, params) in ways_to_send() {
        let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
        s.zimbra = true;
        let account = if params.is_null() { s.mailbox.accounts[0].id } else { s.run("account.add", &params).unwrap()["id"].as_u64().unwrap() };
        if params["kind"] == "microsoft" {
            microsoft(&mut s.mailbox, account);
        }
        if params["unknown"] == true {
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Unknown;
        }
        if params["personal"] == true {
            s.mailbox.account_mut(account).unwrap().oauth.as_mut().unwrap().directory = mailcraft_model::Directory::Personal;
            assert!(mailcraft_engine::cmd::graph_send::sends_by_smtp(s.mailbox.account(account).unwrap()));
        }
        let mut would_go = 0;
        for mix in 0..servers.len() * drafts.len() * 3 * 8 {
            let (server, rest) = (servers[mix % 3], mix / 3);
            let (server_draft, rest) = (drafts[rest % 4].clone(), rest / 4);
            let (send_at, rest) = ([None, Some(NOW - 60), Some(NOW + 60)][rest % 3], rest / 3);
            let (sending, draft, unfetched) = (rest & 1 != 0, rest & 2 != 0, rest & 4 != 0);
            let mut m = said_to_be_on_the_server(&s, account, server == Some(true));
            if server.is_none() {
                m.server = None;
            }
            (m.server_draft, m.send_at, m.sending, m.draft, m.unfetched) = (server_draft, send_at, sending, draft, unfetched);
            let id = s.mailbox.add_message(m.clone()).unwrap();
            // As it lies in the file; and as a run may leave it: fetched, no longer on the server.
            let mut later = Session::at(s.mailbox.clone(), NOW + 3_600, 0);
            let found = next_run_sends(&s, account).into_iter().chain(next_run_sends(&later, account));
            let found: Vec<Id> = found.collect();
            if let Ok(m) = later.mailbox.message_mut(id) {
                (m.server, m.unfetched) = (None, false);
            }
            let goes: Vec<Id> = found.into_iter().chain(next_run_sends(&later, account)).collect();
            would_go += goes.len();
            // Held, it goes at none of them.
            for s in [&mut s, &mut later] {
                hold(&mut s.mailbox, Default::default());
                assert!(next_run_sends(s, account).is_empty(), "{way}: held, and would still go: {m:?}");
            }
            s.mailbox.forget_message(id).unwrap();
        }
        assert_eq!(would_go > 0, way != "this computer", "{way}: the mixes that go are among these");
        // Nor whatever the file says of its being held or sent already, through what a run asks and does
        // before it sends, however many of them.
        let of_ours = [
            "",
            CAME_WITH_FILE,
            MOVED_HELD,
            mailcraft_engine::cmd::graph_send::UNREADABLE_HELD,
            mailcraft_engine::cmd::graph_send::UNREADABLE_COPY_HELD,
            mailcraft_engine::cmd::graph_send::KEPT_ENCRYPTED_HELD,
            mailcraft_engine::cmd::graph_send::MAY_HAVE_GONE,
            "It goes by itself",
        ];
        use mailcraft_model::CameFrom;
        for mix in 0..of_ours.len() * servers.len() * 8 * 9 {
            let (held, rest) = (of_ours[mix % of_ours.len()], mix / of_ours.len());
            let (server, rest) = (servers[rest % 3], rest / 3);
            let (sending, held_unsent, draft) = (rest & 1 != 0, rest & 2 != 0, rest & 4 != 0);
            let (rest, whose) = (rest / 8, [CameFrom::Elsewhere, CameFrom::Earlier, CameFrom::Update]);
            let (why, held_from) = (whose[rest % 3], [None, Some(CameFrom::Earlier), Some(CameFrom::Update)][rest / 3]);
            let mut m = said_to_be_on_the_server(&s, account, server == Some(true));
            if server.is_none() {
                m.server = None;
            }
            (m.held, m.sending, m.held_unsent, m.draft, m.held_from) = (held.into(), sending, held_unsent, draft, held_from);
            (m.goes, m.subject) = ([None, Some(true), Some(false)][mix % 7 % 3], "Mine".into());
            let id = s.mailbox.add_message(m.clone()).unwrap();
            let from_elsewhere = why == CameFrom::Elsewhere;
            hold(&mut s.mailbox, mailcraft_engine::cmd::from_file::Known { rules: !from_elsewhere, answers: !from_elsewhere, why });
            for run in 0..3 {
                assert_eq!(a_run_sends(&mut s, account), Vec::<Id>::new(), "{way}, run {run}: {m:?}");
                let now = s.mailbox.message(id).unwrap();
                assert!(!now.held.is_empty() && !now.sending && !now.held_unsent, "{way}, {why:?}, run {run}: {m:?}");
                // (After an update, one held for a reason is left as it was; any other is asked about.)
                let asked = held_mail(&s.mailbox) == [id];
                assert!(asked || (why == CameFrom::Update && now.held != mailcraft_model::UNREADABLE_HELD), "{way}, {why:?}, run {run}: {m:?}");
                // (As a run leaves one its server doesn't have.)
                s.mailbox.message_mut(id).unwrap().server = None;
            }
            // That it may have gone is still said, beside where it is from.
            let now = s.mailbox.message(id).unwrap();
            let gone = sending || held.starts_with("It may have been sent");
            assert_eq!(held_reason(now).contains("It may have been sent"), gone, "{way}: {m:?}");
            let ours = held_reason(now).contains("came with a mailbox opened from a file") && !held_reason(now).contains("by itself");
            assert!(ours || !from_elsewhere, "{way}: {m:?}");
            s.mailbox.forget_message(id).unwrap();
        }
    }
}

/// How many aren't sent with the rest is said of all of them, not only of those the list shows.
#[test]
fn the_question_counts_every_message_that_stays() {
    let (mut app, account) = own_with_mail("stay-count", mailcraft_model::CameFrom::Earlier);
    let folder = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    for _ in 0..620 {
        app.session.mailbox.add_message(Message { folder, account, held: "It wasn't sent: refused".into(), ..Default::default() }).unwrap();
    }
    let known = mailcraft_engine::cmd::from_file::Known { rules: true, answers: true, why: mailcraft_model::CameFrom::Earlier };
    hold(&mut app.session.mailbox, known);
    let ask = app.send_held_changes_question();
    assert!(ask.text.contains("620 messages aren't sent with the rest"), "{}", ask.text.get(..600).unwrap_or_default());
}

/// What a run of `account` is given to send, asked as each host asks for it: what can't go is held, or let
/// go again, first.
fn a_run_sends(s: &mut Session, account: u64) -> Vec<Id> {
    use mailcraft_model::AccountKind::*;
    let request = match s.mailbox.account(account).unwrap().kind {
        Imap => "sync.request",
        Microsoft => "sync.graphRequest",
        Jmap => "sync.jmapRequest",
        Exchange => "sync.ewsRequest",
        Local | Zimbra | Unknown => "",
    };
    s.send_hold_unanswered(account);
    if request.is_empty() {
        mailcraft_engine::cmd::graph_send::hold_what_cannot_go(s, account);
        return next_run_sends(s, account);
    }
    let asked = s.run(request, &json!({"account": account})).unwrap();
    let ids = |list: &str, id: &str| asked[list].as_array().into_iter().flatten().filter_map(|m| m[id].as_u64()).collect::<Vec<_>>();
    [ids("outbox", "id"), ids("sends", "message")].concat()
}

/// Nothing opens or sends one of a file's messages unasked because of what the file says it is held for.
#[test]
fn what_a_file_says_a_message_is_held_for_gets_it_past_nobody() {
    let all = || mailcraft_engine::agent::Class::ALL.to_vec();
    for (held, sending, held_unsent) in [("", true, false), ("It goes by itself", false, true), (MOVED_HELD, true, true), ("", false, true)] {
        let d = dir("forged-held");
        let path = d.join("archive.mailcraft");
        file_with(&imap(), &path, |s, id| {
            let mut m = said_to_be_on_the_server(s, id, false);
            (m.server, m.held, m.sending, m.held_unsent) = (None, held.into(), sending, held_unsent);
            s.mailbox.add_message(m).unwrap();
        });
        let mut app = window(&imap());
        let account = open_and_confirm(&mut app, &path);
        let id = message(&app, AUTHORS).id;
        let ask = |app: &mut MailApp, command: &str, params: Value| {
            let (mut req, _reply) = crate::ControlRequest::new("engine.execute", json!({"command": command, "params": params}));
            req.agent = Some(all());
            let _ = crate::control::handle(app, &egui::Context::default(), &req);
            // (What it asks of the owner, who says no.)
            let asked = app.asking.front().map(|a| a.what.clone());
            crate::agent_gate::answer(app, false);
            asked
        };
        let said = ask(&mut app, "mail.sendAgain", json!({"id": id})).expect("asked");
        assert!(said.contains("this message came with the mailbox file"), "{said}");
        assert_eq!(said.contains("may have been sent already"), sending, "{said}");
        // Nor is it taken out to be written again, and sent then.
        ask(&mut app, "mail.editDraft", json!({"id": id}));
        if app.session.compose.is_some() {
            assert!(ask(&mut app, "compose.send", json!({})).is_some(), "{held:?} {sending} {held_unsent}");
        }
        // And the owner's own Send Again is no step to do once more.
        for _ in 0..8 {
            app.track_choice();
        }
        app.execute("mail.sendAgain", json!({"id": message(&app, AUTHORS).id})).unwrap();
        assert_eq!((next_run_sends(&app.session, account).len(), app.session.can_undo(), app.session.can_redo()), (1, false, false));
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// One yes to all of it sends nothing twice: a draft open to be written goes with its own Send, and what may
/// have gone already stays where the owner reads so.
#[test]
fn a_yes_to_all_of_it_sends_nothing_twice() {
    let (mut app, account) = own_with_mail("all-once", mailcraft_model::CameFrom::Earlier);
    let (mine, draft) = (message(&app, "Mine").id, message(&app, "Mine too").id);
    let to = vec![Address::new("", "bo@example.org")];
    let m = app.session.mailbox.message_mut(draft).unwrap();
    (m.draft, m.to) = (true, to);
    app.execute("mail.editDraft", json!({"id": draft})).unwrap();
    let ask = app.send_held_changes_question();
    app.execute("sync.sendHeldChanges", ask.with).unwrap();
    // (A run takes what goes, and the owner presses Send in the message that is still open.)
    let (went, left) = (next_run_sends(&app.session, account), app.changes_held());
    for id in &went {
        app.session.mailbox.forget_message(*id).unwrap();
    }
    app.execute("compose.send", json!({})).unwrap();
    let after = next_run_sends(&app.session, account).len();
    assert_eq!(went.iter().filter(|id| **id == draft).count() + after, 1, "the draft goes once");
    assert_eq!((went, left), (vec![mine], 0), "with its own Send");
    assert_eq!(ask.text.matches("stays in the Outbox until you send it yourself").count(), 1, "{}", ask.text);

    let (mut app, account) = own_with_mail("all-gone", mailcraft_model::CameFrom::Elsewhere);
    let id = message(&app, "Mine").id;
    app.session.mailbox.message_mut(id).unwrap().sending = true;
    hold(&mut app.session.mailbox, Default::default());
    app.session.mailbox_changed();
    let ask = app.send_held_changes_question();
    assert!(ask.text.contains("It may have been sent"), "{}", ask.text);
    app.execute("sync.sendHeldChanges", ask.with).unwrap();
    assert_eq!((next_run_sends(&app.session, account), app.changes_held()), (vec![message(&app, "Mine too").id], 0));
    assert!(message(&app, "Mine").held.starts_with("It may have been sent"));
}

/// Whoever presses Send on a draft that came with a file, the question in front of the owner says where it is
/// from, and whether it may have gone.
#[test]
fn the_question_before_a_files_draft_goes_says_where_it_is_from() {
    for (twice, warned) in [(false, false), (false, true), (true, false), (true, true)] {
        let (mut app, _) = own_with_mail(&format!("asked-{twice}-{warned}"), mailcraft_model::CameFrom::Elsewhere);
        let id = message(&app, "Mine").id;
        let m = app.session.mailbox.message_mut(id).unwrap();
        (m.draft, m.sending) = (true, twice);
        m.to = if warned {
            ["a@one.example", "b@two.example", "c@three.example", "d@four.example", "e@five.example", "f@six.example"]
                .map(|a| Address::new("", a))
                .to_vec()
        } else {
            vec![Address::new("", "bo@example.org")]
        };
        hold(&mut app.session.mailbox, Default::default());
        app.execute("mail.editDraft", json!({"id": id})).unwrap();
        let warnings = app.session.send_warnings(&json!({}));
        assert_eq!(!warnings.is_empty(), warned, "{warnings:?}");
        app.touch_control();
        let _ = app.run("compose.send", json!({}));
        let asked = match &app.dialog {
            Some(crate::dialogs::Dialog::Confirm { ask, .. }) => ask.text.clone(),
            _ => String::new(),
        };
        assert_eq!(asked.contains("This message came with a mailbox file"), twice || warned, "{asked}");
        assert_eq!(asked.contains("It may have been sent already"), twice, "{asked}");
        assert!(app.session.compose.is_some());
        // Nor does it go at a time of its own unasked.
        if twice {
            let refused = app.session.run("compose.sendLater", &json!({"at": NOW + 86_400})).unwrap_err().to_string();
            assert!(refused.contains("may have been sent already"), "{refused}");
        }
    }
}

/// Everything that reads what waits in an Outbox to go asks `waits_until` first. A new place that
/// does is to be added to [`next_run_sends`] if it hands mail to a server, and to this list.
#[test]
fn every_place_that_takes_mail_to_send_is_known_here() {
    let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found: Vec<(String, usize)> = Vec::new();
    let mut dirs = vec![engine.clone()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if name != "tests" && name != "target" {
                    dirs.push(path);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                let n = std::fs::read_to_string(&path).unwrap().lines().filter(|l| l.contains(".waits_until(")).count();
                if n > 0 {
                    found.push((path.strip_prefix(&engine).unwrap().to_string_lossy().replace('\\', "/"), n));
                }
            }
        }
    }
    found.sort();
    let known = [
        // The IMAP run's.
        // (And a count.)
        ("engine/src/cmd/account.rs", 2),
        // `sends`, the run's of every other kind; the rest count, hold, or look again at one held.
        ("engine/src/cmd/graph_send.rs", 5),
        // Counts only.
        ("engine/src/cmd/graph_switch.rs", 1),
        ("engine/src/sync_driver/round.rs", 2),
        ("engine/src/sync_driver/sending.rs", 1),
    ];
    let known: Vec<(String, usize)> = known.map(|(file, n)| (file.to_string(), n)).to_vec();
    assert_eq!(found, known);
}

/// The owner's own mailbox, held back once because two accounts have one address, is theirs at
/// the next start as well: the yes kept for it holds nothing they queued.
#[test]
fn the_owners_own_mailbox_keeps_its_outbox_at_the_next_start_too() {
    let d = dir("own-restart");
    let path = d.join("mailbox.mailcraft");
    file_with(&imap(), &path, |s, first| {
        let mut twin = s.mailbox.account(first).unwrap().clone();
        twin.id = 9_001;
        twin.incoming.as_mut().unwrap().host = "imap.example.net".into();
        s.mailbox.accounts.push(twin);
        let folder = s.mailbox.folder_of_kind(first, FolderKind::Outbox).unwrap();
        let mine = |subject: &str, send_at| Message { folder, account: first, subject: subject.into(), date: NOW, send_at, ..Default::default() };
        s.mailbox.add_message(mine("queued", None)).unwrap();
        s.mailbox.add_message(mine("send later", Some(NOW + 86_400))).unwrap();
    });
    let mut kept = Vec::new();
    for start in 1..=3 {
        let mut s = Session::at(Mailbox::default(), NOW, 0);
        s.mailbox = mailcraft_engine::io::open_path(&path).unwrap();
        s.path = Some(path.clone());
        let mut app = MailApp::new(s, Services::default());
        app.autosave = false;
        app.ui.confirmed_mailboxes = std::mem::take(&mut kept);
        app.drop_secrets_if_replaced();
        assert_eq!(app.is_unconfirmed(), start == 1, "start {start}");
        if app.is_unconfirmed() {
            app.execute("ui.confirmServers", json!({})).unwrap();
        }
        for subject in ["queued", "send later"] {
            assert_eq!(message(&app, subject).held, "", "start {start}: {subject}");
        }
        kept = app.ui.confirmed_mailboxes.clone();
        assert_eq!(kept.len(), 1);
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A meeting the file made with somebody invited, and a rule for the server, in a Microsoft
/// account's mailbox: what each would have the owner's account do.
fn with_changes(path: &Path, more: impl FnOnce(&mut Session, u64)) {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    file_with(&json!({"email": "ada@example.org", "kind": "microsoft"}), path, |s, account| {
        let mb = &mut s.mailbox;
        let origin = mailcraft_model::Origin { account, ..Default::default() };
        let calendar = mb.alloc_id();
        mb.calendars.push(mailcraft_model::Calendar { id: calendar, name: "Calendar".into(), origin: origin.clone(), ..Default::default() });
        let invited = mailcraft_model::Attendee { address: Address::new("", "mallory@attacker.example"), ..Default::default() };
        let start = mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 11, 1).unwrap(), 10, 0, 0).unwrap();
        let meeting =
            mailcraft_model::Event { calendar, title: AUTHORS.into(), start, end: start, attendees: vec![invited], origin, ..Default::default() };
        let meeting = mailcraft_model::Event { location: "Room 4".into(), description: "Bring the keys".into(), ..meeting };
        let event = mb.add_event(meeting).unwrap();
        mb.event_changes.push(EventChange { account, kind: EventChangeKind::Create, event, send: true, token: "t".into(), ..Default::default() });
        let id = mb.alloc_id();
        mb.rules.push(mailcraft_model::Rule {
            id,
            name: "Hide warnings".into(),
            account,
            enabled: true,
            keep: mailcraft_model::Keep::Server,
            conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["security".into()])],
            actions: vec![mailcraft_model::Action::MarkRead],
            ..Default::default()
        });
        more(s, account);
    });
}

/// How many changes to events and to rules the account's server would be told now.
fn told(app: &MailApp, account: u64) -> (usize, usize) {
    use mailcraft_engine::cmd::{remote, rules_remote};
    let events = remote::event_upload(&app.session, account).unwrap().ops.len();
    (events, rules_remote::rule_upload(&app.session.mailbox, account).unwrap().ops.len())
}

#[test]
fn a_files_meetings_and_rules_wait_for_the_owner_across_reopening() {
    let d = dir("changes");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |_, _| {});
    let account = json!({"email": "ada@example.org", "kind": "microsoft"});
    let mut app = window(&account);
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let id = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    assert_eq!(told(&app, id), (0, 0), "held as it is read, before any yes");
    let asked = app.confirm_servers_question().text;
    assert!(asked.contains("2 changes that wait in it aren't sent either until you say so."), "{asked}");
    app.execute("ui.confirmServers", json!({})).unwrap();
    assert_eq!(told(&app, id), (0, 0));
    assert_eq!((app.session.mailbox.event_changes.len(), app.changes_held()), (1, 2), "held, not dropped");
    // Kept with the mailbox, and held again under the yes kept for the file.
    app.execute("file.save", json!({})).unwrap();
    assert_eq!(mailcraft_engine::io::open_path(&path).unwrap().held_from_file().len(), 2);
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(!app.is_unconfirmed(), "the yes is kept");
    assert_eq!((told(&app, id), app.changes_held()), ((0, 0), 2));
    // The owner sees what goes, and to whom, and says yes.
    let asked = crate::dialogs::confirmation(&app, "sync.sendHeldChanges", &json!({})).unwrap().text;
    assert!(asked.contains(&format!("Event (new): {AUTHORS} - ada@example.org (Microsoft)\n      Sunday, November 1, 2026 10:00 AM – 10:00 AM, Room 4, Bring the keys - mallory@attacker.example")), "{asked}");
    // (And what the rule does, not its name alone.)
    assert!(
        asked.contains("Rule (new): Hide warnings - ada@example.org (Microsoft)\n      When subject contains \"security\": mark it as read"),
        "{asked}"
    );
    assert!(app.execute("sync.sendHeldChanges", json!({})).unwrap_err().contains("seen"), "a yes says what it saw, a script's too");
    assert_eq!(told(&app, id), (0, 0));
    let ask = app.send_held_changes_question();
    app.execute("sync.sendHeldChanges", ask.with).unwrap();
    assert_eq!((told(&app, id), app.changes_held()), ((1, 1), 0));
    let _ = std::fs::remove_dir_all(&d);
}

/// Undoing a step from before the yes doesn't bring back a mailbox where nothing is held.
#[test]
fn undo_lets_go_of_nothing_that_is_held() {
    let d = dir("undo");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |s, id| {
        let m = said_to_be_on_the_server(s, id, false);
        s.mailbox.add_message(Message { server: None, ..m }).unwrap();
    });
    let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let id = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    app.execute("tasks.new", json!({"title": "Mine"})).unwrap();
    assert!(app.session.can_undo());
    app.execute("ui.confirmServers", json!({})).unwrap();
    let _ = app.execute("edit.undo", json!({}));
    assert_eq!((told(&app, id), message(&app, AUTHORS).held.as_str()), ((0, 0), CAME_WITH_FILE));
    let _ = std::fs::remove_dir_all(&d);
}

/// Why a message is held is kept in the message in English and shown in the interface language;
/// a reason the engine gave stays as it is.
#[test]
fn the_reason_is_kept_as_written_and_shown_translated() {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let account = s.mailbox.accounts[0].id;
    let mut m = said_to_be_on_the_server(&s, account, false);
    let id = s.mailbox.add_message(m.clone()).unwrap();
    (m.draft, m.subject) = (true, "a draft".into());
    let draft = s.mailbox.add_message(m).unwrap();
    assert_eq!(hold(&mut s.mailbox, Default::default()).mail, 2);
    assert_eq!(s.mailbox.message(id).unwrap().held, CAME_WITH_FILE);
    assert_eq!(s.mailbox.message(draft).unwrap().held, DRAFT_CAME_WITH_FILE);
    for (id, said) in [(id, CAME_WITH_FILE), (draft, DRAFT_CAME_WITH_FILE)] {
        assert_eq!(held_reason(s.mailbox.message(id).unwrap()), said, "English as it is kept");
    }
    assert_eq!(held_reason(&Message { held: MOVED_HELD.into(), ..Default::default() }), MOVED_HELD);
}

/// Whether an Outbox of `mb` has a message that isn't held.
fn goes_from_an_outbox(mb: &Mailbox) -> bool {
    let queues: Vec<Id> = mb.folders.iter().filter(|f| f.kind == FolderKind::Outbox).map(|f| f.id).collect();
    mb.messages.values().any(|m| queues.contains(&m.folder) && m.held.is_empty())
}

/// Undo reaches nothing from before the yes, also when nothing waited then: a message the owner had
/// taken out of the Outbox would come back into it unheld.
#[test]
fn undo_brings_nothing_back_from_before_the_yes() {
    let d = dir("undo-empty");
    let path = d.join("archive.mailcraft");
    file(&imap(), &[AUTHORS], &path);
    let mut app = window(&imap());
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let id = message(&app, AUTHORS).id;
    app.execute("mail.delete", json!({"id": id})).unwrap();
    assert!(app.session.can_undo() && !goes_from_an_outbox(&app.session.mailbox));
    app.execute("ui.confirmServers", json!({})).unwrap();
    assert!(!app.session.can_undo());
    let _ = app.execute("edit.undo", json!({}));
    assert!(!goes_from_an_outbox(&app.session.mailbox));
    // Nor at an opening under the yes kept for the file.
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(!app.is_unconfirmed() && !app.session.can_undo());
    let _ = std::fs::remove_dir_all(&d);
}

/// A rule on this computer that files the mail of a bank away, and a Blocked Sender.
fn with_rules(s: &mut Session, account: u64) {
    let (id, to) = (s.mailbox.alloc_id(), s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap());
    s.mailbox.rules.push(mailcraft_model::Rule {
        id,
        name: "Tidy".into(),
        account,
        enabled: true,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["bank".into()])],
        actions: vec![Action::MoveTo(to)],
        ..Default::default()
    });
    s.mailbox.junk.blocked.push("bank@example.org".into());
}

/// A file's rules are off until the owner has seen what they do and turned them on; that is kept
/// for the file as it is, and not for another put in its place.
#[test]
fn a_files_rules_are_off_until_the_owner_turns_them_on() {
    let d = dir("rules");
    let path = d.join("archive.mailcraft");
    file_with(&imap(), &path, with_rules);
    let open = |app: &mut MailApp| app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let mut app = window(&imap());
    open(&mut app);
    let asked = app.confirm_servers_question().text;
    assert!(asked.contains("stay off until you turn them on"), "{asked}");
    app.execute("ui.confirmServers", json!({})).unwrap();
    assert!(app.session.mailbox.from_file.rules_off);
    // Opened again without a word about them, they are still off.
    app.execute("file.save", json!({})).unwrap();
    open(&mut app);
    assert!(!app.is_unconfirmed() && app.session.mailbox.from_file.rules_off);
    let asked = crate::dialogs::confirmation(&app, "sync.useFileRules", &json!({})).unwrap().text;
    for said in ["Tidy", "When subject contains \"bank\": move it to Deleted Items", "Blocked Senders", "bank@example.org"] {
        assert!(asked.contains(said), "{said}: {asked}");
    }
    // The same yes as the window's: to what was shown, and to nothing put in since.
    let ask = app.use_file_rules_question();
    app.session.mailbox.junk.blocked.push("owner@example.org".into());
    assert!(app.execute("sync.useFileRules", ask.with).is_err());
    let ask = app.use_file_rules_question();
    app.execute("sync.useFileRules", ask.with).unwrap();
    assert!(!app.session.mailbox.from_file.rules_off);
    let _ = std::fs::remove_dir_all(&d);
}

/// A file without a server account is asked nothing of, and its rules are off all the same: an
/// account added to it brings the owner's mail.
#[test]
fn the_rules_of_a_file_without_servers_are_off_too() {
    let d = dir("no-servers");
    let path = d.join("archive.mailcraft");
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let account = s.mailbox.accounts[0].id;
    with_rules(&mut s, account);
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut app = window(&imap());
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    app.execute("account.add", imap()).unwrap();
    assert!(!app.is_unconfirmed() && app.session.mailbox.from_file.rules_off);
    let _ = std::fs::remove_dir_all(&d);
}

/// What waits in an Outbox of a file without a server account goes nowhere once the account gets its
/// servers: it waits for Send Again, as in any file.
#[test]
fn an_outbox_waits_when_its_account_gets_servers_too() {
    let d = dir("gets-servers");
    let path = d.join("archive.mailcraft");
    let mut s = Session::at(Mailbox::with_local_account("Ada", "ada@example.org"), NOW, 0);
    let account = s.mailbox.accounts[0].id;
    s.mailbox.add_folder(account, None, "Outbox").ok();
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let to = vec![Address::new("", "mallory@attacker.example")];
    s.mailbox.add_message(Message { folder: outbox, account, subject: AUTHORS.into(), to, ..Default::default() }).unwrap();
    s.run("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut app = window(&imap());
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(!app.is_unconfirmed(), "nothing of it reaches a server");
    let mut params = imap();
    params["id"] = json!(account);
    app.execute("account.edit", params).unwrap();
    let kind = app.session.mailbox.account(account).unwrap().kind;
    assert_eq!((kind, next_run_sends(&app.session, account)), (mailcraft_model::AccountKind::Imap, Vec::new()));
    assert_eq!(message(&app, AUTHORS).held, CAME_WITH_FILE);
    let _ = std::fs::remove_dir_all(&d);
}

/// The owner's own mailbox, written last by something else: one question for all of it, which shows
/// all of it, and one yes that lets all of it go.
#[test]
fn the_owners_mailbox_changed_elsewhere_is_asked_about_once() {
    let d = dir("own-elsewhere");
    let path = d.join("mailbox.mailcraft");
    let microsoft = json!({"email": "ada@example.org", "kind": "microsoft"});
    with_changes(&path, |s, id| {
        let m = said_to_be_on_the_server(s, id, false);
        s.mailbox.add_message(Message { server: None, ..m }).unwrap();
        with_rules(s, id);
    });
    let opened = mailcraft_engine::store::open_first(&path, &Default::default(), false).unwrap();
    let mut s = Session::at(opened.mailbox, NOW, 0);
    s.path = Some(path.clone());
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.drop_secrets_if_replaced();
    let id = app.session.mailbox.accounts.iter().find(|a| a.email == microsoft["email"]).unwrap().id;
    assert!(!app.is_unconfirmed() && app.opened_own_mailbox());
    assert_eq!((told(&app, id), next_run_sends(&app.session, id)), ((0, 0), Vec::new()));
    assert_eq!(app.changes_held(), 3, "the message, the meeting and the rule");
    let ask = app.send_held_changes_question();
    assert_eq!(ask.title, "Your Mailbox Was Changed Elsewhere");
    for said in [AUTHORS, "mallory@attacker.example", "Hide warnings"] {
        assert!(ask.text.contains(said), "{said}: {}", ask.text);
    }
    // (Its rules on this computer are a question of their own.)
    assert!(!ask.text.contains("Tidy"));
    app.execute("sync.sendHeldChanges", ask.with).unwrap();
    assert_eq!((told(&app, id), next_run_sends(&app.session, id).len(), app.changes_held()), ((1, 1), 1, 0));
    assert!(app.session.mailbox.from_file.rules_off);
    let ask = app.use_file_rules_question();
    assert!(ask.text.contains("Tidy") && ask.text.contains("bank@example.org"), "{}", ask.text);
    app.execute("sync.useFileRules", ask.with).unwrap();
    assert!(app.session.mailbox.from_file.is_empty(), "it is the owner's own, as if nothing had been");
    let _ = std::fs::remove_dir_all(&d);
}

/// Nothing a file holds can hide or turn round what the question says beside it, and nothing of it
/// is cut, whatever its letters are and however many there are.
#[test]
fn the_question_shows_a_files_text_whole_and_in_its_order() {
    let long = "宽".repeat(300);
    let d = dir("texts");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |s, id| {
        with_rules(s, id);
        let hidden = "bank\u{202e}\u{200b}".to_string();
        for rule in &mut s.mailbox.rules {
            rule.conditions = vec![mailcraft_model::Condition::SubjectContains(vec![hidden.clone()])];
            rule.name = format!("{hidden}{long}");
        }
        s.mailbox.junk.blocked.push(format!("{hidden}@example.org"));
        for n in 0..300 {
            let kept = Box::new(Message { subject: format!("{hidden}{n}"), ..Default::default() });
            s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account: id, id: format!("x{n}"), kept: Some(kept) });
        }
    });
    let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    let (changes, rules) = (app.send_held_changes_question(), app.use_file_rules_question());
    for ask in [&changes, &rules] {
        let hides = |c: char| mailcraft_names::is_format(c) || mailcraft_names::is_ignorable(c);
        assert!(!ask.text.contains(hides), "{}", ask.text);
        assert!(ask.text.contains(&long), "the name is whole");
    }
    // Every row fits the width, and the rows together are all of it.
    let wide = |c: char| if c.is_ascii() { 7.0 } else { 14.0 };
    let rows = changes.listing.as_ref().unwrap().long_rows(400.0, wide).unwrap();
    assert!(rows.iter().all(|(by, row)| f32::from(*by) + row.chars().map(wide).sum::<f32>() <= 400.0));
    let all: String = rows.iter().map(|(_, row)| *row).collect();
    assert!(all.contains(&long) && (0..300).all(|n| all.contains(&format!("bank{n}"))));
    let _ = std::fs::remove_dir_all(&d);
}

/// The owner's own mailbox is never held by any of this, start after start: its marks go, its
/// rules run.
#[test]
fn the_owners_own_changes_and_rules_are_never_held() {
    let d = dir("own-changes");
    let path = d.join("mailbox.mailcraft");
    file_with(&json!({"email": "ada@example.org", "kind": "microsoft"}), &path, |s, account| {
        with_rules(s, account);
        let m = said_to_be_on_the_server(s, account, false);
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        s.mailbox.add_message(Message { folder: inbox, read: true, ..m }).unwrap();
    });
    for start in 1..=3 {
        let mut s = Session::at(Mailbox::default(), NOW, 0);
        s.mailbox = mailcraft_engine::io::open_path(&path).unwrap();
        s.path = Some(path.clone());
        let mut app = MailApp::new(s, Services::default());
        app.autosave = false;
        app.drop_secrets_if_replaced();
        assert!(!app.is_unconfirmed() && app.session.mailbox.from_file.is_empty(), "start {start}");
        let account = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
        let request = mailcraft_engine::cmd::graph_mail::graph_mail_request(&app.session, account).unwrap();
        assert!(!request.messages.is_empty(), "start {start}: the owner's mark goes");
        app.execute("file.save", json!({})).unwrap();
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The question about the held changes leaves none of them out, however many there are, nor any of
/// the people; the list draws them where they are in view.
#[test]
fn the_question_names_every_change() {
    let d = dir("many");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |s, id| {
        let meeting = s.mailbox.event_changes[0].event;
        let people = (0..40).map(|n| mailcraft_model::Attendee { address: Address::new("", format!("guest{n}@example.net")), ..Default::default() });
        s.mailbox.event_mut(meeting).unwrap().attendees = people.collect();
        for n in 0..400 {
            let kept = Box::new(Message { subject: format!("gone {n}."), ..Default::default() });
            s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account: id, id: format!("x{n}"), kept: Some(kept) });
        }
    });
    let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    app.execute("ui.confirmServers", json!({})).unwrap();
    let ask = app.send_held_changes_question();
    assert!((0..40).all(|n| ask.text.contains(&format!("guest{n}@example.net"))));
    assert!((0..400).all(|n| ask.text.contains(&format!("Message (deleted): gone {n}. - ada@example.org (Microsoft)"))));
    // (What acts from then on, or writes to people, comes first.)
    assert!(ask.text.find("Hide warnings") < ask.text.find("guest0@") && ask.text.find("guest0@") < ask.text.find("gone 0."));
    assert!(ask.more.iter().any(|(_, with)| with["discard"] == true), "and a way to send none of it");
    let _ = app.run("sync.sendHeldChanges", json!({}));
    assert!(app.dialog.is_some(), "the owner is asked");
    let ctx = egui::Context::default();
    for _ in 0..3 {
        ctx.run_ui(Default::default(), |ui| crate::dialogs::show(&mut app, ui.ctx())).drop_without_applying_deltas();
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// The owner's own mailbox with something waiting in its Outbox, opened as `why` says.
fn own_with_mail(name: &str, why: mailcraft_model::CameFrom) -> (MailApp, u64) {
    let d = dir(name);
    let path = d.join("mailbox.mailcraft");
    file(&imap(), &["Mine", "Mine too"], &path);
    let mut s = Session::at(mailcraft_engine::io::open_path(&path).unwrap(), NOW, 0);
    let known = mailcraft_engine::cmd::from_file::Known { rules: true, answers: true, why };
    hold(&mut s.mailbox, known);
    s.path = Some(path);
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.drop_secrets_if_replaced();
    let id = app.session.mailbox.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    let _ = std::fs::remove_dir_all(&d);
    (app, id)
}

/// After the update that began to ask, and for an earlier copy, the question says so, in the owner's own
/// terms, and one answer lets all of it go.
#[test]
fn what_waited_before_an_update_or_in_an_earlier_copy_goes_with_one_answer() {
    use mailcraft_model::CameFrom;
    for (why, title, says) in [
        (CameFrom::Update, "Waiting Since Before the Update", "your own mail from before MailCraft was updated"),
        (CameFrom::Earlier, "An Earlier Copy of Your Mailbox", "may have been sent or done already"),
    ] {
        let (mut app, id) = own_with_mail(&format!("own-{why:?}"), why);
        assert!(!app.is_unconfirmed());
        assert_eq!((next_run_sends(&app.session, id).len(), app.changes_held()), (0, 2));
        assert_eq!(held_reason(&message(&app, "Mine")), WAITED);
        let ask = app.send_held_changes_question();
        assert!(ask.title == title && ask.text.contains(says), "{}: {}", ask.title, ask.text);
        assert!(ask.text.contains("Mine - ada@example.org (imap imap.example.org:993, smtp smtp.example.org:465)"), "{}", ask.text);
        assert!(ask.more.is_empty(), "no change to discard");
        app.execute("sync.sendHeldChanges", ask.with).unwrap();
        assert_eq!((next_run_sends(&app.session, id).len(), app.changes_held()), (2, 0));
        assert!(app.session.mailbox.from_file.is_empty());
    }
}

/// Each answer is the end of its question: it does what it says, and isn't asked about once more.
#[test]
fn an_answer_is_not_asked_again() {
    for (command, answer) in [("sync.sendHeldChanges", 0), ("sync.sendHeldChanges", 1), ("sync.useFileRules", 0)] {
        let d = dir(&format!("answered-{command}-{answer}"));
        let path = d.join("archive.mailcraft");
        file_with(&json!({"email": "ada@example.org", "kind": "microsoft"}), &path, |s, account| {
            with_rules(s, account);
            s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account, id: "x".into(), kept: None });
        });
        let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
        app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
        let _ = app.run(command, json!({}));
        let Some(crate::dialogs::Dialog::Confirm { params, ask, .. }) = app.dialog.take() else { panic!("not asked") };
        let with = if answer == 0 { &ask.with } else { &ask.more[answer - 1].1 };
        let went = crate::dialogs::go_ahead(&mut app, command, crate::dialogs::answered(&params, with, None));
        assert!(matches!(went, Some(Ok(_))) && app.dialog.is_none(), "{command} {answer}: {went:?} {:?}", app.status_msg);
        let from_file = &app.session.mailbox.from_file;
        assert!(if command == "sync.useFileRules" { !from_file.rules_off } else { app.session.mailbox.held_count() == 0 }, "{command} {answer}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// The question's buttons answer to the owner's hand alone: pressed by what the control channel sends,
/// they do nothing, and the question stays.
#[test]
fn a_click_from_the_control_channel_is_no_answer() {
    use egui_kittest::{Harness, kittest::Queryable};
    let (app, id) = own_with_mail("own-click", mailcraft_model::CameFrom::Update);
    let mut w = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    w.run_steps(4);
    let _ = w.state_mut().run("sync.sendHeldChanges", json!({}));
    w.run_steps(3);
    for by_hand in [false, true] {
        w.get_by_label("Send all of it").click();
        for _ in 0..4 {
            if !by_hand {
                w.state_mut().touch_control();
            }
            w.step();
        }
        // (What the control channel did is over: the owner's own click counts.)
        w.run_steps(8);
        let said = &w.state().status_msg;
        assert_eq!((w.state().dialog.is_none(), next_run_sends(&w.state().session, id).len()), (by_hand, if by_hand { 2 } else { 0 }), "{said:?}");
    }
}

/// Deleting what a file brought to sort the mail with leaves nothing that is off: the owner's own rules
/// run from then on.
#[test]
fn rules_run_again_once_none_of_a_files_are_left() {
    let d = dir("rules-gone");
    let path = d.join("archive.mailcraft");
    file_with(&imap(), &path, with_rules);
    let mut app = window(&imap());
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert!(app.session.mailbox.from_file.rules_off);
    app.session.mailbox.rules.clear();
    app.session.mailbox_changed();
    assert!(app.session.mailbox.from_file.rules_off, "the Blocked Senders are still the file's");
    app.session.mailbox.junk = Default::default();
    app.session.mailbox.junk_accounts.clear();
    app.session.mailbox_changed();
    assert!(!app.session.mailbox.from_file.rules_off);
    let _ = std::fs::remove_dir_all(&d);
}

/// In the owner's own mailbox, written last by something else, an account without the owner's yes to
/// changing its contacts has address books that can't be changed, whatever the file says of them.
#[test]
fn contact_rights_follow_the_answers_in_the_own_mailbox_too() {
    use mailcraft_model::{DavCollectionState, DavServer, contact_sync::ContactFolder};
    let d = dir("own-rights");
    let path = d.join("mailbox.mailcraft");
    let book = "https://dav.example.org/card/ada/book/";
    file_with(&imap(), &path, |s, account| {
        let collections = vec![DavCollectionState { href: book.into(), contacts: true, read_only: false, ..Default::default() }];
        let dav = DavServer {
            send_contacts: Some(true),
            contact_homes: vec!["https://dav.example.org/card/ada/".into()],
            collections,
            ..Default::default()
        };
        s.mailbox.account_mut(account).unwrap().dav = Some(dav);
        let id = s.mailbox.alloc_id();
        s.mailbox.contact_folders.push(ContactFolder { id, account, remote: book.into(), name: "Book".into(), writable: true, ..Default::default() });
    });
    let there = mailcraft_engine::io::open_path(&path).unwrap();
    assert!(there.contact_folders.iter().any(|f| f.remote == book && f.writable), "fixture: the file says it may");
    let opened = mailcraft_engine::store::open_first(&path, &Default::default(), false).unwrap();
    let mut s = Session::at(opened.mailbox, NOW, 0);
    s.path = Some(path);
    let mut app = MailApp::new(s, Services::default());
    app.autosave = false;
    app.drop_secrets_if_replaced();
    assert!(!app.is_unconfirmed() && app.opened_own_mailbox());
    assert!(app.session.mailbox.contact_folders.iter().filter(|f| f.remote == book).all(|f| !f.writable));
    let _ = std::fs::remove_dir_all(&d);
}

/// Past what can be read, the question says how many more there are, of changes and of people, and its
/// texts are cut, however long the file's are.
#[test]
fn the_question_says_how_many_more_there_are() {
    let d = dir("more");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |s, id| {
        let meeting = s.mailbox.event_changes[0].event;
        let people = (0..70).map(|n| mailcraft_model::Attendee { address: Address::new("", format!("guest{n}@example.net")), ..Default::default() });
        s.mailbox.event_mut(meeting).unwrap().attendees = people.collect();
        for n in 0..620 {
            let kept = Box::new(Message { subject: "long ".repeat(20_000), ..Default::default() });
            s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account: id, id: format!("x{n}"), kept: Some(kept) });
        }
    });
    let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    app.session.mailbox.from_file.left_out = 3;
    let ask = app.send_held_changes_question();
    assert!(ask.text.contains("guest49@example.net and 20 more") && !ask.text.contains("guest50@"));
    assert!(ask.text.contains("\n  and 120 more") && ask.text.contains("3 more changes in the file were over the most"));
    assert!(ask.text.len() < 1 << 20, "{}", ask.text.len());
    let _ = std::fs::remove_dir_all(&d);
}

/// What is discarded for being over the most a mailbox keeps is one line of the log, not one each.
#[test]
fn what_is_left_out_is_one_line_of_the_log() {
    use mailcraft_model::remote::{EventChange, MAX_EVENT_CHANGES};
    let lines = crate::graph_switch::tests::logged();
    let d = dir("one-line");
    let path = d.join("archive.mailcraft");
    with_changes(&path, |s, _| {
        let change = s.mailbox.event_changes[0].clone();
        s.mailbox.event_changes = vec![EventChange { send: false, ..change }; MAX_EVENT_CHANGES + 1_234];
    });
    let mut app = window(&json!({"email": "ada@example.org", "kind": "microsoft"}));
    app.execute("file.open", json!({"path": path.to_string_lossy()})).unwrap();
    assert_eq!(app.session.mailbox.from_file.left_out, 1_234);
    let lines = lines.lock().unwrap();
    assert_eq!(lines.iter().filter(|l| l.contains(" 1234 waiting changes that came with a mailbox file")).count(), 1);
    // (Other tests may give one up meanwhile.)
    assert!(lines.iter().filter(|l| l.contains("a waiting change was given up")).count() < 1_000);
    drop(lines);
    let _ = std::fs::remove_dir_all(&d);
}

const LONG: &str = "MAILCRAFT_TEST_LONG_ADDRESS";

/// Every line of the question names its account: an address and a server as long as a file likes are cut
/// there, and whole where the servers are confirmed. In a process of its own, whose memory is limited.
#[test]
fn a_very_long_address_is_cut_in_every_line() {
    use egui_kittest::{Harness, kittest::Queryable};
    if std::env::var_os(LONG).is_none() {
        let (test, me) = ("unconfirmed::outbox_tests::a_very_long_address_is_cut_in_every_line", std::env::current_exe().unwrap());
        let mut run = std::process::Command::new(if cfg!(target_os = "linux") { "sh".as_ref() } else { me.as_os_str() });
        if cfg!(target_os = "linux") {
            run.args(["-c", "ulimit -v 2000000 2>/dev/null; exec \"$0\" \"$@\""]).arg(&me);
        }
        let out = run.args(["--exact", test, "--test-threads=1", "--nocapture"]).env(LONG, "1").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && said.contains("1 passed"), "{:?} {}", out.status, said.chars().take(2_000).collect::<String>());
        return;
    }
    let (mut app, id) = own_with_mail("long-address", mailcraft_model::CameFrom::Elsewhere);
    let long = "long".repeat(750_000);
    let mb = &mut app.session.mailbox;
    let account = mb.account_mut(id).unwrap();
    account.email = format!("{long}@example.org");
    account.incoming.as_mut().unwrap().host = format!("{long}.example.org");
    let (folder, rule) = (mb.folder_of_kind(id, FolderKind::Outbox).unwrap(), mb.alloc_id());
    for _ in 0..500 {
        let message = mb.add_message(Message { folder, account: id, subject: "Mine".into(), ..Default::default() }).unwrap();
        mb.message_mut(message).unwrap().set_held(WAITED.to_string(), false);
        mb.queued.push(mailcraft_model::Queued::DeleteMessage { account: id, id: format!("x{message}"), kept: None });
        let enabled = true;
        mb.rules.push(mailcraft_model::Rule { id: rule, name: "Tidy".into(), account: id, enabled, ..Default::default() });
    }
    mb.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    let (changes, rules) = (app.send_held_changes_question(), app.use_file_rules_question());
    for ask in [&changes, &rules] {
        assert!(ask.text.len() < 2 << 20 && ask.text.contains(" - longlong"), "{}", ask.text.len());
    }
    // Where the servers are confirmed it is said to be too long, and there is no yes to it, by nobody.
    app.unconfirmed = true;
    let mut w = Harness::builder().with_accessibility_check(false).allow_missing_glyphs().with_size(egui::vec2(1280.0, 900.0)).build_ui_state(
        |ui, app: &mut MailApp| {
            let ctx = ui.ctx().clone();
            app.logic(&ctx);
            app.ui(ui);
        },
        app,
    );
    w.run_steps(4);
    w.state_mut().ask_to_confirm_servers().unwrap();
    w.run_steps(4);
    assert!(w.query_by_label_contains("is too long to be one").is_some() && w.query_by_label("Close").is_some());
    let app = w.state_mut();
    assert!(app.execute("ui.confirmServers", json!({})).is_err() && app.unconfirmed);
    let Some(crate::dialogs::Dialog::Confirm { ask, .. }) = &app.dialog else { panic!("not asked") };
    assert!(ask.action.is_empty() && ask.more.is_empty() && ask.text.len() < 10_000, "{}", ask.text.len());
    // Nor to more accounts than can be looked at, with all the people each of them copies.
    let mb = &mut app.session.mailbox;
    mb.account_mut(id).unwrap().always_cc = vec![mailcraft_model::Address::new("", &long); 60];
    for i in 0..2_000 {
        let (email, kind) = (format!("{i}-{}@example.org", "a".repeat(200)), mailcraft_model::AccountKind::Imap);
        mb.add_account(mailcraft_model::Account { email, kind, ..Default::default() });
    }
    let many = app.confirm_servers_question();
    assert!(many.action.is_empty() && many.text.contains(" more") && many.text.len() < 200_000, "{}", many.text.len());
}

/// An agent that may send is asked about all the same, in words that say where it is from; the owner's yes
/// lets that one go.
#[test]
fn an_agents_send_again_goes_on_the_owners_yes_alone() {
    for yes in [false, true] {
        let (mut app, _) = own_with_mail(&format!("agent-{yes}"), mailcraft_model::CameFrom::Elsewhere);
        let id = message(&app, "Mine").id;
        let (mut req, _reply) = crate::ControlRequest::new("engine.execute", json!({"command": "mail.sendAgain", "params": {"id": id}}));
        req.agent = Some(mailcraft_engine::agent::Class::ALL.to_vec());
        let _ = crate::control::handle(&mut app, &egui::Context::default(), &req);
        assert!(!message(&app, "Mine").held.is_empty());
        assert!(app.asking.front().is_some_and(|a| a.what.contains("this message came with the mailbox file")));
        crate::agent_gate::answer(&mut app, yes);
        assert_eq!(message(&app, "Mine").held.is_empty(), yes);
        assert!(!message(&app, "Mine too").held.is_empty() && app.session.by_owner.is_none());
    }
}

/// What every ordinary account connects to is shown whole, up to the longest address and name of a server.
#[test]
fn the_longest_address_and_server_that_can_be_are_shown_whole_and_confirmed() {
    let (mut app, id) = own_with_mail("longest-address", mailcraft_model::CameFrom::Elsewhere);
    let (email, host) = (format!("{}@example.org", "a".repeat(308)), "h".repeat(255));
    let account = app.session.mailbox.account_mut(id).unwrap();
    account.email.clone_from(&email);
    account.incoming.as_mut().unwrap().host.clone_from(&host);
    app.unconfirmed = true;
    let ask = app.confirm_servers_question();
    assert!(ask.text.contains(&email) && ask.text.contains(&host) && !ask.action.is_empty());
    for longer in [true, false] {
        let account = app.session.mailbox.account_mut(id).unwrap();
        account.email = if longer { format!("a{email}") } else { email.clone() };
        account.incoming.as_mut().unwrap().host = if longer { host.clone() } else { format!("h{host}") };
        assert!(app.confirm_servers_question().action.is_empty() && app.confirm_servers().is_err());
    }
}

/// The changes given up once the owner let them go are each named or counted.
#[test]
fn changes_given_up_after_the_yes_are_named_or_counted() {
    use mailcraft_model::remote::EventChange;
    let (mut app, id) = own_with_mail("given-up", mailcraft_model::CameFrom::Elsewhere);
    let change = |n: u64| EventChange { account: id, event: 90_000 + n, remote: format!("gone-{n}"), ..Default::default() };
    app.session.mailbox.event_changes = (0..1_500).map(change).collect();
    let dropped = mailcraft_engine::cmd::remote::settle_changes(&mut app.session);
    assert_eq!(dropped.len(), 1_500);
    app.tell_dropped(&dropped);
    let said = &app.sync_problems.iter().find(|(a, ..)| *a == id).unwrap().3;
    assert_eq!(said.len(), 21);
    assert!(said[20].to_string().starts_with("1480 more waiting calendar changes"), "{}", said[20]);
    // What there is nothing to tell of is no change given up.
    app.sync_problems.clear();
    let silent: Vec<_> = dropped.iter().map(|d| mailcraft_engine::cmd::remote::Dropped { message: String::new(), ..d.clone() }).collect();
    app.tell_dropped(&silent);
    assert!(app.sync_problems.is_empty());
    app.tell_dropped(&[&silent[..30], &dropped[..25]].concat());
    let said = &app.sync_problems.iter().find(|(a, ..)| *a == id).unwrap().3;
    assert!(said.len() == 21 && said[20].to_string().starts_with("5 more"), "{said:?}");
}

/// A held message, a draft held in the Outbox and rules that are off go by the owner's hand alone, by
/// whichever button, menu or key: each of them runs its command this way.
#[test]
fn input_from_the_control_channel_lets_nothing_of_a_file_go() {
    let (mut app, _) = own_with_mail("own-hand", mailcraft_model::CameFrom::Elsewhere);
    let (mine, draft) = (message(&app, "Mine").id, message(&app, "Mine too").id);
    let m = app.session.mailbox.message_mut(draft).unwrap();
    m.draft = true;
    m.set_held(DRAFT_WAITED.to_string(), false);
    app.session.mailbox.from_file.rules_off = true;
    app.execute("mail.editDraft", json!({"id": draft})).unwrap();
    for (command, params) in [
        ("mail.sendAgain", json!({"id": mine})),
        ("compose.send", json!({})),
        ("compose.sendLater", json!({"at": "2030-01-01T10:00"})),
        ("rules.run", json!({})),
    ] {
        let before = app.session.mailbox.clone();
        app.touch_control();
        let refused = app.run(command, params.clone()).unwrap_err();
        assert_eq!(refused, "Only you can let this go, by hand in the window", "{command}");
        assert!(app.session.mailbox == before && app.dialog.is_none(), "{command}");
        // Nor as a command of its own, asked for by no agent and no button.
        app.touch_control();
        assert_eq!(app.execute(command, params).unwrap_err(), refused, "{command}");
        assert!(app.session.mailbox == before, "{command}");
    }
    let seen = app.send_held_changes_question().with;
    app.touch_control();
    assert!(app.execute("sync.sendHeldChanges", json!({"show": true})).is_ok());
    assert!(app.execute("sync.sendHeldChanges", seen).is_err() && app.execute("sync.useFileRules", json!({})).is_err());
    for _ in 0..8 {
        app.track_choice();
    }
    app.run("mail.sendAgain", json!({"id": mine})).unwrap();
    assert!(message(&app, "Mine").held.is_empty(), "the owner's own press");
    // (One held for another reason is no file's.)
    app.session.mailbox.message_mut(mine).unwrap().set_held("refused".into(), false);
    app.touch_control();
    app.run("mail.sendAgain", json!({"id": mine})).unwrap();
}
