// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1089: the outgoing server may sign in with a user name and password of its own.

use super::*;
use crate::SecretStore as _;

fn account_with_outgoing(app: &mut MailApp) -> Id {
    app.execute(
        "account.add",
        json!({"email": "noor@lumen.example",
            "incoming": {"host": "imap.lumen.example", "port": 993, "security": "tls"},
            "outgoing": {"host": "smtp.lumen.example", "port": 587, "security": "startTls"}}),
    )
    .unwrap()["id"]
        .as_u64()
        .unwrap()
}

#[test]
fn account_settings_keeps_the_outgoing_sign_in_with_its_server() {
    let mut app = app(true);
    let id = account_with_outgoing(&mut app);
    let mut h = open(app, json!({"id": id}));
    h.run();
    let tick = "My outgoing server uses different sign-in details";
    assert!(h.query_by_label(tick).is_some());
    h.get_by_label(tick).click();
    h.run();
    let w = wizard(&h).unwrap();
    assert!(w.outgoing_own_sign_in);
    assert_eq!(w.edit_command(), Some(("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": ""}))));

    // A name of its own, and a password that never reaches the mailbox file.
    wizard_mut(&mut h).outgoing_username = "relay@lumen.example".into();
    wizard_mut(&mut h).outgoing_password.0 = "relay-secret".into();
    h.run();
    let w = wizard(&h).unwrap();
    assert_eq!(w.edit_command(), Some(("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@lumen.example"}))));
    assert!(w.account().unwrap().outgoing_own_sign_in);
    assert_eq!(w.account().unwrap().outgoing_username, "relay@lumen.example");
}

#[test]
fn a_new_account_needs_the_outgoing_password_and_is_checked_with_it() {
    let mut w = AccountSetup::blank(Page::Password);
    w.email = "noor@lumen.example".into();
    w.incoming = ServerFields { host: "imap.lumen.example".into(), port: String::new(), security: Security::Tls, ..Default::default() };
    w.outgoing = ServerFields { host: "smtp.lumen.example".into(), port: String::new(), security: Security::StartTls, ..Default::default() };
    w.outgoing_own_sign_in = true;
    w.outgoing_username = "relay@lumen.example".into();
    // Said, rather than an account added with a password nobody gave.
    assert_eq!(w.settings_problem(true).as_deref(), Some("Type the outgoing server's password"));
    w.outgoing_password.0 = "relay-secret".into();
    assert_eq!(w.settings_problem(true), None);
    let (_, params) = w.add_command("").unwrap();
    assert_eq!(params["outgoingOwnSignIn"], true);
    assert_eq!(params["outgoingUsername"], "relay@lumen.example");

    // The host is given the outgoing password apart from the account's.
    let mut app = app(false);
    let checked = checks(&mut app, Some(Ok(())));
    let mut h = open(app, json!({}));
    connect(&mut h, "noor@lumen.example");
    assert_eq!(page(&h), Some(Page::Password));
    type_password(&mut h);
    wizard_mut(&mut h).outgoing_own_sign_in = true;
    wizard_mut(&mut h).outgoing_username = "relay@lumen.example".into();
    wizard_mut(&mut h).outgoing_password.0 = "relay-secret".into();
    click(&mut h, "Connect");
    let asked = checked.lock().unwrap();
    assert_eq!(asked.len(), 1, "the host was asked once");
    assert_eq!(asked[0].2.as_deref(), Some("relay-secret"));
    assert_eq!(asked[0].1, TYPED);
}

#[test]
fn a_send_receive_carries_the_outgoing_servers_own_name_and_password() {
    let mut app = app(true);
    let id = account_with_outgoing(&mut app);
    app.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@lumen.example"})).unwrap();
    app.adopt_password(id, TYPED.into());
    app.adopt_outgoing_password(id, "relay-secret".into());
    // A message waiting to go: only then is the outgoing password needed.
    let outbox = app.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    app.session
        .mailbox
        .add_message(mailcraft_model::Message {
            account: id,
            folder: outbox,
            to: vec![mailcraft_model::Address::new("Bob", "bob@example.org")],
            subject: "Waiting".into(),
            ..Default::default()
        })
        .unwrap();

    let seen: Log<SyncRequest> = Default::default();
    let log = seen.clone();
    app.services.sync = Some(Box::new(move |request| {
        log.lock().unwrap().push(request);
        let (_tx, rx) = std::sync::mpsc::channel();
        rx
    }));
    app.execute("ui.sync", json!({"account": id})).unwrap();
    let asked = seen.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].smtp_username.as_deref(), Some("relay@lumen.example"));
    assert_eq!(asked[0].smtp_password.as_deref(), Some("relay-secret"));
    assert_eq!(asked[0].password, TYPED);
}

#[test]
fn a_run_with_nothing_to_send_does_not_need_the_outgoing_password() {
    let mut app = app(true);
    let id = account_with_outgoing(&mut app);
    app.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@lumen.example"})).unwrap();
    app.adopt_password(id, TYPED.into());
    // No outgoing password at all.

    let seen: Log<SyncRequest> = Default::default();
    let log = seen.clone();
    app.services.sync = Some(Box::new(move |request| {
        log.lock().unwrap().push(request);
        let (_tx, rx) = std::sync::mpsc::channel();
        rx
    }));
    app.execute("ui.sync", json!({"account": id})).unwrap();
    let asked = seen.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].smtp_password, None, "nothing waits to be sent");
    assert_eq!(asked[0].smtp_username.as_deref(), Some("relay@lumen.example"));
}

/// A run nobody asked for, with mail to send and no outgoing password at hand, still brings the
/// mail in: only the sending waits for the owner (#1089).
#[test]
fn a_quiet_run_with_mail_to_send_and_no_outgoing_password_still_receives() {
    let mut app = app(true);
    let id = account_with_outgoing(&mut app);
    app.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@lumen.example"})).unwrap();
    app.adopt_password(id, TYPED.into());
    let outbox = app.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    app.session
        .mailbox
        .add_message(mailcraft_model::Message {
            account: id,
            folder: outbox,
            to: vec![mailcraft_model::Address::new("Bob", "bob@example.org")],
            subject: "Waiting".into(),
            ..Default::default()
        })
        .unwrap();
    let seen: Log<SyncRequest> = Default::default();
    let log = seen.clone();
    app.services.sync = Some(Box::new(move |request| {
        log.lock().unwrap().push(request);
        let (_tx, rx) = std::sync::mpsc::channel();
        rx
    }));
    assert!(app.can_sync_quietly(id), "an automatic round doesn't leave the account out");
    let started = app.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    assert_eq!(started["started"], true);
    assert!(app.dialog.is_none(), "nobody is asked");
    let asked = seen.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].password, TYPED);
    assert_eq!(asked[0].smtp_password, None);
    assert!(asked[0].outbox.is_empty(), "nothing is sent without the outgoing server's own password");
}

/// Mail a quiet run left in the Outbox for want of the outgoing password is named among the
/// account's problems, once however many runs leave it there (#1089).
#[test]
fn mail_a_quiet_run_left_waiting_for_the_outgoing_password_is_said_once() {
    let mut app = app(true);
    let id = account_with_outgoing(&mut app);
    app.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@lumen.example"})).unwrap();
    app.adopt_password(id, TYPED.into());
    let outbox = app.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    app.session
        .mailbox
        .add_message(mailcraft_model::Message {
            account: id,
            folder: outbox,
            to: vec![mailcraft_model::Address::new("Bob", "bob@example.org")],
            subject: "Waiting".into(),
            ..Default::default()
        })
        .unwrap();
    app.services.sync = Some(Box::new(move |request| {
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(SyncResult { account: request.account.id, partial: false, ..Default::default() });
        rx
    }));
    let said = "Mail in the Outbox waits: the outgoing server's password is needed. Use Send/Receive.";
    for _ in 0..3 {
        assert_eq!(app.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap()["started"], true);
        app.poll_sync();
        assert!(!app.syncing());
        assert_eq!(app.account_problem_lines(id), vec![said.to_string()]);
    }
    // Once nothing waits, nothing is said.
    let waiting: Vec<Id> = app.session.mailbox.messages_in(outbox).map(|m| m.id).collect();
    app.session.mailbox.remove_messages(&waiting).unwrap();
    app.execute("ui.sync", json!({"account": id, "quiet": true})).unwrap();
    app.poll_sync();
    assert!(app.account_problem_lines(id).is_empty());
}

/// The credential store, as the test keeps it.
#[derive(Clone, Default)]
struct Kept(Arc<Mutex<std::collections::HashMap<String, String>>>);

impl crate::SecretStore for Kept {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

/// An outgoing password the Add-account check signed in with is remembered then, not only after
/// the first message goes: a restart before that never asks for it again (#1089).
#[test]
fn an_outgoing_password_the_check_accepted_is_remembered() {
    let mut app = app(false);
    let kept = Kept::default();
    app.services.secrets = Some(Arc::new(kept.clone()));
    let _checked = checks(&mut app, Some(Ok(())));
    let _runs = syncs(&mut app);
    let mut h = open(app, json!({}));
    connect(&mut h, "noor@lumen.example");
    type_password(&mut h);
    wizard_mut(&mut h).outgoing_own_sign_in = true;
    wizard_mut(&mut h).outgoing_username = "relay@lumen.example".into();
    wizard_mut(&mut h).outgoing_password.0 = "relay-secret".into();
    click(&mut h, "Connect");
    h.run();
    let app = h.state();
    let account = app.session.mailbox.accounts.iter().find(|a| a.email == "noor@lumen.example").unwrap();
    assert!(account.outgoing_own_sign_in);
    assert_eq!(kept.get(&MailApp::secret_key("smtp", account)).as_deref(), Some("relay-secret"));
}

/// A password that was never checked (no host to check it, or working offline) waits for the
/// server to take it before it is remembered.
#[test]
fn an_outgoing_password_nobody_checked_is_not_remembered_yet() {
    let mut app = app(false);
    let kept = Kept::default();
    app.services.secrets = Some(Arc::new(kept.clone()));
    let _runs = syncs(&mut app);
    let mut h = open(app, json!({}));
    connect(&mut h, "noor@lumen.example");
    type_password(&mut h);
    wizard_mut(&mut h).outgoing_own_sign_in = true;
    wizard_mut(&mut h).outgoing_username = "relay@lumen.example".into();
    wizard_mut(&mut h).outgoing_password.0 = "relay-secret".into();
    click(&mut h, "Connect");
    h.run();
    let app = h.state();
    let account = app.session.mailbox.accounts.iter().find(|a| a.email == "noor@lumen.example").unwrap();
    assert_eq!(kept.get(&MailApp::secret_key("smtp", account)), None);
    assert_eq!(app.outgoing_passwords.get(&account.id).map(|s| s.as_str()), Some("relay-secret"));
}
