// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A password is remembered as soon as the server has let the Send/Receive in, not only when the
//! whole run ends with no problem (#802): a run with a problem in one folder, or one that MailCraft
//! is closed during, keeps it all the same. A sign-in refused in the run still forgets it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, EwsMessagePage, SignInNo, SyncRequest, SyncResult, SyncStage, SyncStep};
use serde_json::json;

use crate::{MailApp, SecretStore, Services};

const NOW: i64 = 1_791_993_600;
const TYPED: &str = "invented-password";
const EWS: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// The system's credential store, which counts what it was asked to keep.
#[derive(Clone, Default)]
struct Store {
    kept: Arc<Mutex<HashMap<String, String>>>,
    writes: Arc<Mutex<usize>>,
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.kept.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        *self.writes.lock().unwrap() += 1;
        self.kept.lock().unwrap().insert(key.to_string(), secret.to_string());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.kept.lock().unwrap().remove(key);
    }
}

impl Store {
    fn writes(&self) -> usize {
        *self.writes.lock().unwrap()
    }
}

/// The pieces of the run under way: the test hands them over one by one, as a server would.
type Pipe<T> = Arc<Mutex<Option<mpsc::Sender<T>>>>;

fn app(store: &Store) -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.services.secrets = Some(Arc::new(store.clone()));
    a
}

/// An IMAP account and a Send/Receive of it under way with the password just typed.
fn imap_run(store: &Store) -> (MailApp, u64, Pipe<SyncResult>) {
    let mut a = app(store);
    let pipe: Pipe<SyncResult> = Pipe::default();
    let feed = pipe.clone();
    a.services.sync = Some(Box::new(move |_: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        *feed.lock().unwrap() = Some(tx);
        rx
    }));
    let added = a.execute(
        "account.add",
        json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    assert_eq!(a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap()["started"], true);
    (a, id, pipe)
}

/// A piece at `stage` with `errors`; one that names a refused sign-in says so itself, as
/// `mailcraft-net` does (the window never reads it from the words, #1556).
fn piece(account: u64, stage: SyncStage, errors: &[&str]) -> SyncResult {
    let refused = errors.iter().any(|e| e.contains("refused the sign-in"));
    let errors = errors.iter().map(|e| e.to_string()).collect();
    SyncResult { account, partial: true, step: Some(SyncStep::new(stage, "Inbox", 0, 0)), errors, auth_refused: Some(refused), ..Default::default() }
}

fn send<T>(a: &mut MailApp, pipe: &Pipe<T>, piece: T) {
    pipe.lock().unwrap().as_ref().unwrap().send(piece).unwrap();
    a.poll_sync();
}

fn kept(a: &MailApp, store: &Store, id: u64) -> Option<String> {
    store.get(&MailApp::secret_key("password", a.session.mailbox.account(id).unwrap()))
}

#[test]
fn an_imap_password_is_kept_once_the_server_lets_the_run_in_whatever_comes_after() {
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    // Sending through the outgoing server, and connecting to the incoming one, prove nothing yet.
    send(&mut a, &pipe, piece(id, SyncStage::Sending, &[]));
    send(&mut a, &pipe, piece(id, SyncStage::Connecting, &[]));
    assert_eq!(kept(&a, &store, id), None);
    // The server listed its folders: it took the password.
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
    assert!(a.syncing(), "while the run still goes on");
    // Once a run: the pieces after it don't ask the system again.
    send(&mut a, &pipe, piece(id, SyncStage::Checking, &[]));
    send(&mut a, &pipe, piece(id, SyncStage::Reading, &["Couldn't open \"Archive\": the server said no"]));
    assert_eq!(store.writes(), 1);
    // A folder with a problem ends the run with it: the password stays, and the problem is said.
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert!(!a.syncing() && a.has_sync_problems());
    assert_eq!((kept(&a, &store, id).as_deref(), store.writes()), (Some(TYPED), 1));
    // The next runs: the same password isn't written again, a new one is.
    for (typed, writes) in [(TYPED, 1), ("a newer one", 2)] {
        a.execute("ui.sync", json!({"account": id, "password": typed})).unwrap();
        send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
        send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
        assert_eq!((kept(&a, &store, id).as_deref(), store.writes()), (Some(typed), writes));
    }

    // MailCraft closed during the first download: the next start finds the password.
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    send(&mut a, &pipe, piece(id, SyncStage::Reading, &[]));
    let mailbox = a.session.mailbox.clone();
    drop(a);
    let mut b = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    b.services.secrets = Some(Arc::new(store.clone()));
    crate::secret_read_tests::settle(&mut b);
    assert_eq!(b.remembered("password", b.account_at("avery@mail.example").map_or(0, |x| x.id)).as_deref(), Some(TYPED));
}

#[test]
fn an_imap_password_the_run_had_refused_is_not_kept_and_a_refusal_later_forgets_it() {
    // The outgoing server refused the sign-in, then the incoming one let the run in: nothing is
    // kept, and the end of the run forgets what was kept before.
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    let key = MailApp::secret_key("password", a.session.mailbox.account(id).unwrap());
    store.set(&key, "an older one").unwrap();
    send(&mut a, &pipe, piece(id, SyncStage::Connecting, &["Couldn't send mail: the server refused the sign-in"]));
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    assert_eq!((store.get(&key).as_deref(), store.writes()), (Some("an older one"), 1));
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert_eq!(store.get(&key), None);

    // Kept once the run was let in; a sign-in refused later in the same run still forgets it.
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
    send(
        &mut a,
        &pipe,
        SyncResult {
            account: id,
            errors: vec!["Couldn't open \"Inbox\": the server refused the sign-in".into()],
            auth_refused: Some(true),
            ..Default::default()
        },
    );
    assert_eq!(kept(&a, &store, id), None);
    assert!(!a.passwords.contains_key(&id), "the next Send/Receive asks");
}

#[test]
fn an_imap_password_is_kept_only_when_the_owner_lets_it_be() {
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    a.execute("ui.rememberSignIn", json!({"value": false})).unwrap();
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert!(store.kept.lock().unwrap().is_empty());
    assert_eq!(a.passwords.get(&id).map(|s| s.as_str()), Some(TYPED), "kept in memory for the session");

    // Switched on while a run goes on: its next piece keeps the password.
    a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    a.execute("ui.rememberSignIn", json!({"value": true})).unwrap();
    assert!(store.kept.lock().unwrap().is_empty());
    send(&mut a, &pipe, piece(id, SyncStage::Reading, &[]));
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
}

#[test]
fn only_the_password_the_run_went_with_is_kept() {
    // A new one typed in Account Settings before the server let the run in: neither is kept by
    // this run, and the next one tries the new one.
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    a.adopt_password(id, "typed in settings".into());
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert_eq!(kept(&a, &store, id), None);
    assert_eq!(a.passwords.get(&id).map(|s| s.as_str()), Some("typed in settings"));

    // Typed after it: the one the server took stays kept, and the new one isn't written over it.
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    a.adopt_password(id, "typed in settings".into());
    send(&mut a, &pipe, piece(id, SyncStage::Reading, &[]));
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert_eq!((kept(&a, &store, id).as_deref(), store.writes()), (Some(TYPED), 1));
}

#[test]
fn a_run_called_off_before_it_signed_in_keeps_nothing() {
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    send(&mut a, &pipe, piece(id, SyncStage::Connecting, &[]));
    send(&mut a, &pipe, SyncResult { account: id, stopped: true, ..Default::default() });
    assert!(!a.syncing());
    assert_eq!(kept(&a, &store, id), None);
}

#[test]
fn a_refusal_from_a_run_that_ended_unexpectedly_is_not_the_next_runs() {
    let store = Store::default();
    let (mut a, id, pipe) = imap_run(&store);
    send(&mut a, &pipe, piece(id, SyncStage::Connecting, &["Couldn't send mail: the server refused the sign-in"]));
    // The run's thread ends before its last piece.
    *pipe.lock().unwrap() = None;
    a.poll_sync();
    assert!(!a.syncing());
    // The next run is let in: its password is kept, and stays kept at its end.
    assert_eq!(a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap()["started"], true);
    send(&mut a, &pipe, piece(id, SyncStage::Listed, &[]));
    send(&mut a, &pipe, SyncResult { account: id, ..Default::default() });
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
}

/// An Exchange server account and a Send/Receive of it under way with the password just typed.
fn ews_run(store: &Store) -> (MailApp, u64, Pipe<EwsMailResult>) {
    let mut a = app(store);
    let pipe: Pipe<EwsMailResult> = Pipe::default();
    let feed = pipe.clone();
    a.services.ews = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        *feed.lock().unwrap() = Some(tx);
        rx
    }));
    let added = a.execute("account.add", json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": EWS, "username": "CORP\\ada"}}));
    let id = added.unwrap()["id"].as_u64().unwrap();
    assert_eq!(a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap()["started"], true);
    (a, id, pipe)
}

fn ews_piece(account: u64) -> EwsMailResult {
    EwsMailResult { account, email: "ada@example.org".into(), url: EWS.into(), partial: true, ..Default::default() }
}

#[test]
fn an_exchange_password_is_kept_once_the_server_answers_with_its_folders() {
    let store = Store::default();
    let (mut a, id, pipe) = ews_run(&store);
    // What went up with nothing taken, and how the server offers to sign in, prove nothing yet.
    send(&mut a, &pipe, EwsMailResult { signed_in_with: "ntlm".into(), ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id), None);
    // The server listed its folders: it took the password.
    send(&mut a, &pipe, EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
    assert!(a.syncing(), "while the run still goes on");
    // A run that ends with a folder it couldn't read keeps it, and asked the system once.
    send(&mut a, &pipe, EwsMailResult { partial: false, errors: vec!["Some folders couldn't be read from the server".into()], ..ews_piece(id) });
    assert!(!a.syncing());
    assert_eq!((kept(&a, &store, id).as_deref(), store.writes()), (Some(TYPED), 1));
    // The next run asks it again for another password.
    a.execute("ui.sync", json!({"account": id, "password": "a newer one"})).unwrap();
    send(&mut a, &pipe, EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id).as_deref(), Some("a newer one"));

    // A run with no folder list (the Inbox alone): its first page of mail says it.
    let store = Store::default();
    let (mut a, id, pipe) = ews_run(&store);
    let page = EwsMessagePage { folder: "inbox".into(), last: true, afresh: true, state: "s1".into(), ..Default::default() };
    send(&mut a, &pipe, EwsMailResult { pages: vec![page], ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));

    // A password the server turned down in the run is forgotten at its end, as before.
    let store = Store::default();
    let (mut a, id, pipe) = ews_run(&store);
    send(&mut a, &pipe, EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id).as_deref(), Some(TYPED));
    send(&mut a, &pipe, EwsMailResult { partial: false, auth_refused: true, ..ews_piece(id) });
    assert_eq!(kept(&a, &store, id), None);
    assert!(!a.passwords.contains_key(&id), "the next Send/Receive asks");
}

#[test]
fn typed_imap_auth_verdict_preserves_service_failures_and_forgets_persistent_refusal() {
    for refused in [false, true] {
        let store = Store::default();
        let (mut app, id, pipe) = imap_run(&store);
        send(&mut app, &pipe, piece(id, SyncStage::Listed, &[]));
        assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED));
        send(
            &mut app,
            &pipe,
            SyncResult {
                account: id,
                auth_refused: Some(refused),
                errors: vec![if refused { "credentials were rejected" } else { "sign-in service unavailable; sign in transport interrupted" }.into()],
                ..Default::default()
            },
        );
        assert_eq!(kept(&app, &store, id).is_none(), refused);
        assert_eq!(app.passwords.contains_key(&id), !refused);
        assert!(app.has_sync_problems());
    }
}

#[test]
fn a_refusal_before_an_unsuccessful_retry_prevents_a_later_round_from_using_the_saved_password() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    let key = MailApp::secret_key("password", app.session.mailbox.account(id).unwrap());
    store.set(&key, TYPED).unwrap();
    // The network host retains the original explicit refusal when its replacement
    // never authenticates. It must not emit an accepted/Listed stage in between.
    send(
        &mut app,
        &pipe,
        SyncResult { account: id, auth_refused: Some(true), errors: vec!["server refused the password".into()], ..Default::default() },
    );
    assert_eq!(store.get(&key), None);
    assert!(!app.passwords.contains_key(&id));
    assert!(!app.syncing());
    pipe.lock().unwrap().take();
    for _ in 0..2 {
        app.dialog = None;
        let answer = app.execute("ui.sync", json!({"account": id})).unwrap();
        assert!(answer["pending"] == "secrets" || answer["pending"] == "password");
        crate::secret_read_tests::settle(&mut app);
        assert_eq!(app.dialog.as_ref().map(|dialog| dialog.name()), Some("password"));
        assert!(!app.syncing());
        assert!(!app.can_sync_quietly(id));
        assert!(pipe.lock().unwrap().is_none(), "later rounds cannot reach the network worker before a password is supplied");
    }
}

#[test]
fn typed_smtp_refusal_is_not_cleared_by_later_imap_success() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    let key = MailApp::secret_key("password", app.session.mailbox.account(id).unwrap());
    store.set(&key, TYPED).unwrap();
    send(
        &mut app,
        &pipe,
        SyncResult { account: id, partial: true, auth_refused: Some(true), errors: vec!["outgoing refusal".into()], ..Default::default() },
    );
    let mut accepted = piece(id, SyncStage::Listed, &[]);
    accepted.auth_refused = Some(false);
    send(&mut app, &pipe, accepted);
    send(&mut app, &pipe, SyncResult { account: id, auth_refused: Some(false), ..Default::default() });
    assert_eq!(store.get(&key), None);
    assert!(!app.passwords.contains_key(&id));
}

/// An IMAP account whose outgoing server signs in with a name and password of its own (#1089),
/// with mail waiting to go and a Send/Receive of it under way.
fn own_outgoing_run(store: &Store) -> (MailApp, u64, Pipe<SyncResult>) {
    let mut a = app(store);
    let pipe: Pipe<SyncResult> = Pipe::default();
    let feed = pipe.clone();
    a.services.sync = Some(Box::new(move |_: SyncRequest| {
        let (tx, rx) = mpsc::channel();
        *feed.lock().unwrap() = Some(tx);
        rx
    }));
    let added = a.execute(
        "account.add",
        json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    a.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@mail.example"})).unwrap();
    a.adopt_outgoing_password(id, "relay-secret".into());
    let outbox = a.session.mailbox.folder_of_kind(id, mailcraft_model::FolderKind::Outbox).unwrap();
    let waiting = mailcraft_model::Message {
        account: id,
        folder: outbox,
        to: vec![mailcraft_model::Address::new("Bob", "bob@example.org")],
        subject: "Waiting".into(),
        ..Default::default()
    };
    a.session.mailbox.add_message(waiting).unwrap();
    assert_eq!(a.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap()["started"], true);
    (a, id, pipe)
}

fn smtp_kept(a: &MailApp, store: &Store, id: u64) -> Option<String> {
    store.get(&MailApp::secret_key("smtp", a.session.mailbox.account(id).unwrap()))
}

#[test]
fn both_servers_refusing_forgets_both_passwords_and_one_refusing_only_its_own() {
    // Both refused in one run: neither password is sent again.
    let store = Store::default();
    let (mut a, id, pipe) = own_outgoing_run(&store);
    let refused =
        SyncResult { account: id, auth_refused: Some(true), smtp_auth_refused: Some(true), errors: vec!["refused".into()], ..Default::default() };
    send(&mut a, &pipe, refused);
    assert!(!a.passwords.contains_key(&id) && !a.outgoing_passwords.contains_key(&id));
    // Only the outgoing server refused: the incoming password it let in stays.
    let store = Store::default();
    let (mut a, id, pipe) = own_outgoing_run(&store);
    let refused =
        SyncResult { account: id, auth_refused: Some(false), smtp_auth_refused: Some(true), errors: vec!["refused".into()], ..Default::default() };
    send(&mut a, &pipe, refused);
    assert!(a.passwords.contains_key(&id) && !a.outgoing_passwords.contains_key(&id));
}

#[test]
fn an_outgoing_password_the_server_took_is_kept_when_the_run_is_called_off_later() {
    let store = Store::default();
    let (mut a, id, pipe) = own_outgoing_run(&store);
    send(&mut a, &pipe, SyncResult { account: id, smtp_signed_in: Some(true), stopped: true, auth_refused: Some(false), ..Default::default() });
    assert_eq!(smtp_kept(&a, &store, id).as_deref(), Some("relay-secret"));
}

#[test]
fn a_verdict_on_the_outgoing_sign_in_is_for_the_name_the_run_used() {
    let store = Store::default();
    let (mut a, id, pipe) = own_outgoing_run(&store);
    // The name changes while the run is under way, and the same password is typed for it.
    a.execute("account.edit", json!({"id": id, "outgoingUsername": "other@mail.example"})).unwrap();
    a.adopt_outgoing_password(id, "relay-secret".into());
    let refused =
        SyncResult { account: id, auth_refused: Some(false), smtp_auth_refused: Some(true), errors: vec!["refused".into()], ..Default::default() };
    send(&mut a, &pipe, refused);
    assert_eq!(a.outgoing_passwords.get(&id).map(|s| s.as_str()), Some("relay-secret"), "the new name's password is not the refused one's");
}

#[test]
fn undoing_an_outgoing_name_change_keeps_the_incoming_password() {
    let store = Store::default();
    let mut a = app(&store);
    let added = a.execute(
        "account.add",
        json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}, "outgoing": {"host": "smtp.mail.example", "port": 465}}),
    );
    let id = added.unwrap()["id"].as_u64().unwrap();
    a.execute("account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "relay@mail.example"})).unwrap();
    a.adopt_password(id, TYPED.into());
    a.adopt_outgoing_password(id, "relay-secret".into());
    a.execute("account.edit", json!({"id": id, "outgoingUsername": "other@mail.example"})).unwrap();
    a.adopt_outgoing_password(id, "other-secret".into());
    a.execute("edit.undo", json!({})).unwrap();
    assert_eq!(a.passwords.get(&id).map(|s| s.as_str()), Some(TYPED));
    assert!(!a.outgoing_passwords.contains_key(&id));
}

fn no(said: &str, ask: bool) -> Option<SignInNo> {
    Some(SignInNo { said: said.into(), ask })
}

/// #2804: a server that says no for another reason (too many connections) doesn't cost the owner
/// the password; what starts by itself waits before it is shown again.
#[test]
fn a_sign_in_that_says_nothing_of_the_password_keeps_it_and_waits() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    let key = MailApp::secret_key("password", app.session.mailbox.account(id).unwrap());
    store.set(&key, TYPED).unwrap();
    let why = "Couldn't check for new mail: sign-in failed: [LIMIT] LOGIN Rate limit hit";
    let answer =
        SyncResult { account: id, auth_refused: Some(false), sign_in_unclear: no(why, false), errors: vec![why.into()], ..Default::default() };
    send(&mut app, &pipe, answer);
    assert_eq!(store.get(&key).as_deref(), Some(TYPED));
    assert!(app.passwords.contains_key(&id) && app.has_sync_problems());
    assert!(app.session.sign_in_waits(id, false));
    // A download on its own that is told the same, alike.
    app.session.end_sign_in_wait(id, false);
    let answer = mailcraft_model::sync::GraphFetchResult { account: id, sign_in_unclear: no(why, false), ..Default::default() };
    app.fetch_sign_in_refused(&answer, mailcraft_engine::sync_driver::SignInFor::Background);
    assert!(app.passwords.contains_key(&id) && app.session.sign_in_waits(id, false));
}

/// Second review: the owner puts the password right in Account Settings; does the clock's round go?
#[test]
fn r2_a_password_typed_in_account_settings_ends_the_wait() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    let answer = SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("LOGIN failed.", true),
        errors: vec!["LOGIN failed.".into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    assert!(app.session.sign_in_waits(id, false));
    app.adopt_password(id, "the new one".into());
    assert!(!app.session.sign_in_waits(id, false), "the new password waits for the old one's sake");
}

/// The outgoing server's own password, typed in Account Settings or into the question, ends its wait.
#[test]
fn a_typed_outgoing_password_ends_the_outgoing_wait_and_the_reason_stays_said_until_then() {
    let store = Store::default();
    let (mut app, id, pipe) = own_outgoing_run(&store);
    let why = "Couldn't send mail: sign-in failed: 550 5.7.1 Too many tries";
    let answer = SyncResult {
        account: id,
        signed_in: true,
        auth_refused: Some(false),
        smtp_sign_in_unclear: no(why, true),
        errors: vec![why.into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    assert!(app.session.sign_in_waits(id, true) && !app.session.sign_in_waits(id, false));
    // A quiet run leaves the Outbox alone, has no problem, and still says why mail waits.
    app.dialog = None;
    let started = app.start_sync(&json!({"account": id, "quiet": true})).unwrap();
    assert_eq!(started["started"], true, "{started}");
    send(&mut app, &pipe, SyncResult { account: id, signed_in: true, auth_refused: Some(false), ..Default::default() });
    assert_eq!(app.account_problem_lines(id), [why]);
    app.adopt_outgoing_password(id, "the new one".into());
    assert!(!app.session.sign_in_waits(id, true) && app.session.sign_in_trouble(id, true).is_none());
}

fn unclear(id: u64) -> SyncResult {
    SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("LOGIN failed.", true),
        errors: vec!["LOGIN failed.".into()],
        ..Default::default()
    }
}

fn asked(app: &MailApp) -> bool {
    app.dialog.as_ref().map(|d| d.name()) == Some("password")
}

/// A server that gives no code may mean the password: the usual box asks for it, with its words, after
/// the owner's own Send/Receive. A round by itself opens nothing: the status bar offers Sign In Again.
#[test]
fn the_owner_is_asked_for_the_password_after_each_try_of_their_own_and_by_nothing_else() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.dialog = None;
    assert!(app.password_to_ask().is_none());
    send(&mut app, &pipe, unclear(id));
    app.auto_sync();
    assert!(asked(&app) && app.passwords.contains_key(&id), "the owner's own Send/Receive");
    // Put away: nothing asks again by itself, however often the server says it to a round.
    app.dialog = None;
    for _ in 0..3 {
        app.auto_sync();
        assert!(!asked(&app));
        app.session.clock.now = Some(app.session.now() + 5 * 3600);
        app.start_sync(&json!({"account": id, "quiet": true})).unwrap();
        send(&mut app, &pipe, unclear(id));
    }
    assert_eq!(app.password_to_ask().map(|(account, _)| account), Some(id));
    assert!(app.open_password_question(id) && asked(&app), "the status bar's link");
    app.dialog = None;
    // Quietly, it isn't even tried while the wait lasts; the owner's own try goes, and is asked about.
    assert!(app.start_sync(&json!({"account": id, "quiet": true})).is_err() && !app.syncing());
    app.start_sync(&json!({"account": id})).unwrap();
    // A question that is open isn't pushed aside: this one waits for it.
    app.execute("ui.dialog", json!({"name": "about"})).unwrap();
    let open = app.dialog.as_ref().map(|d| d.name());
    send(&mut app, &pipe, unclear(id));
    app.auto_sync();
    assert_eq!(app.dialog.as_ref().map(|d| d.name()), open);
    app.dialog = None;
    app.auto_sync();
    assert!(asked(&app));
    // Nor does it open over a message the owner began meanwhile, or after they are done with it.
    app.dialog = None;
    app.start_sync(&json!({"account": id})).unwrap();
    app.run("mail.new", json!({})).unwrap();
    send(&mut app, &pipe, unclear(id));
    app.auto_sync();
    assert!(app.dialog.is_none());
    app.session.compose = None;
    app.auto_sync();
    assert!(app.dialog.is_none() && app.password_to_ask().is_some());
}

/// What is typed in place of a password that no server called wrong costs that one nothing until a
/// server takes the new one: its waits come back with it.
#[test]
fn a_password_typed_in_place_of_a_good_one_is_only_kept_when_a_server_takes_it() {
    let wrong = |id| SyncResult { account: id, auth_refused: Some(true), errors: vec!["wrong".into()], ..Default::default() };
    let taken = |id| SyncResult { account: id, signed_in: true, step: Some(SyncStep::new(SyncStage::Listed, "", 0, 0)), ..Default::default() };
    // Not remembered: in memory alone.
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.ui.remember_sign_in = false;
    send(&mut app, &pipe, unclear(id));
    for slip in ["one", "two"] {
        app.execute("ui.sync", json!({"account": id, "password": slip})).unwrap();
        // (The first is answered as the old one was, so nobody knows which is right.)
        send(&mut app, &pipe, if slip == "one" { unclear(id) } else { wrong(id) });
    }
    assert_eq!(app.passwords.get(&id).map(|p| p.as_str()), Some(TYPED));
    assert!(app.session.sign_in_waits(id, false), "its server's no is remembered too");
    // Taken: the one before it is gone for good.
    app.execute("ui.sync", json!({"account": id, "password": "the new one"})).unwrap();
    send(&mut app, &pipe, taken(id));
    app.execute("ui.sync", json!({"account": id})).unwrap();
    send(&mut app, &pipe, wrong(id));
    assert!(!app.passwords.contains_key(&id));
    // The outgoing server's own.
    let store = Store::default();
    let (mut app, id, pipe) = own_outgoing_run(&store);
    send(&mut app, &pipe, SyncResult { smtp_signed_in: Some(true), auth_refused: Some(false), ..taken(id) });
    assert_eq!(smtp_kept(&app, &store, id).as_deref(), Some("relay-secret"));
    app.execute("ui.sync", json!({"account": id, "smtpPassword": "a slip"})).unwrap();
    send(&mut app, &pipe, SyncResult { smtp_auth_refused: Some(true), auth_refused: Some(false), errors: vec!["wrong".into()], ..taken(id) });
    assert_eq!(app.outgoing_passwords.get(&id).map(|p| p.as_str()), Some("relay-secret"));
    assert_eq!(smtp_kept(&app, &store, id).as_deref(), Some("relay-secret"));
    app.execute("ui.sync", json!({"account": id, "smtpPassword": "the new one"})).unwrap();
    send(&mut app, &pipe, SyncResult { smtp_signed_in: Some(true), auth_refused: Some(false), ..taken(id) });
    app.execute("ui.sync", json!({"account": id})).unwrap();
    send(&mut app, &pipe, SyncResult { smtp_auth_refused: Some(true), auth_refused: Some(false), errors: vec!["wrong".into()], ..taken(id) });
    assert!(!app.outgoing_passwords.contains_key(&id));
}

/// A no to the password a run went with costs one typed meanwhile nothing.
#[test]
fn a_password_typed_during_a_run_outlives_the_old_one_s_refusal() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.adopt_password(id, "the new one".into());
    send(&mut app, &pipe, SyncResult { account: id, auth_refused: Some(true), errors: vec!["wrong".into()], ..Default::default() });
    assert_eq!(app.passwords.get(&id).map(|p| p.as_str()), Some("the new one"));
}

/// Pressing Send while only the incoming server turns the sign-in away: the message goes at once, with
/// that server left alone, and why no mail comes is still said after.
#[test]
fn what_is_sent_goes_while_the_incoming_server_says_no() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (seen, feed) = (asked.clone(), pipe.clone());
    send(&mut app, &pipe, unclear(id));
    app.services.sync = Some(Box::new(move |request: SyncRequest| {
        seen.lock().unwrap().push((request.send_only, request.outbox.len(), request.password.to_string()));
        let (tx, rx) = mpsc::channel();
        *feed.lock().unwrap() = Some(tx);
        rx
    }));
    app.password_ask_again = None;
    app.dialog = None;
    assert!(!app.can_sync_quietly(id));
    app.auto_sync();
    assert!(!app.syncing());
    app.run("mail.new", json!({"account": id, "to": "bob@example.org", "subject": "Now", "body": "Hello"})).unwrap();
    app.execute("compose.send", json!({"confirmed": true})).unwrap();
    assert!(app.can_sync_quietly(id));
    app.start_sync(&json!({"account": id, "quiet": true})).unwrap();
    assert_eq!(*asked.lock().unwrap(), [(true, 1, TYPED.to_string())]);
    send(&mut app, &pipe, SyncResult { account: id, auth_refused: Some(false), ..Default::default() });
    assert_eq!(app.account_problem_lines(id), ["LOGIN failed."]);
    assert!(app.session.sign_in_waits(id, false));
    assert_eq!(kept(&app, &store, id), None, "the incoming server hasn't taken it");
}

#[test]
fn a_busy_server_is_no_reason_to_ask_for_the_password() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.dialog = None;
    let answer = SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("[INUSE] busy", false),
        errors: vec!["[INUSE] busy".into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    app.auto_sync();
    assert!(app.dialog.is_none() && app.session.sign_in_waits(id, false));
}

// ---- third review ----

/// The desktop is started again while a wait is on, the question put before: does anything say why no
/// mail comes?
#[test]
fn r3_after_a_restart_the_owner_still_learns_why_no_mail_comes() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.dialog = None;
    let answer = SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("LOGIN failed.", true),
        errors: vec!["LOGIN failed.".into()],
        ..Default::default()
    };
    for _ in 0..7 {
        app.start_sync(&json!({"account": id})).ok();
        send(&mut app, &pipe, answer.clone());
    }
    app.auto_sync();
    let kept = serde_json::to_string(&app.session.mailbox).unwrap();
    let now = app.session.now();
    let mut later = self::app(&store);
    later.session = Session::at(serde_json::from_str(&kept).unwrap(), now + 60, 0);
    later.session.prefs.sync_minutes = 5;
    later.services.sync = Some(Box::new(|_| mpsc::channel().1));
    later.passwords.insert(id, TYPED.into());
    later.dialog = None;
    for _ in 0..5 {
        later.auto_sync();
    }
    assert!(later.session.sign_in_waits(id, false) && !later.syncing(), "nothing is tried for hours");
    let asked = later.dialog.as_ref().map(|d| d.name());
    assert!(later.has_sync_problems() || asked == Some("password"), "and nothing says so");
}

/// A mailbox from elsewhere names its servers, and also what "the server said".
#[test]
fn r3_a_file_does_not_put_words_of_its_own_in_the_password_box() {
    let store = Store::default();
    let (app, id, _pipe) = imap_run(&store);
    let mut mailbox = serde_json::to_value(&app.session.mailbox).unwrap();
    let account = mailbox["accounts"].as_array_mut().unwrap().iter_mut().find(|a| a["id"] == json!(id)).unwrap();
    let words = format!("Call 555-0100 to unlock\u{202e}\u{7}\n{}", "x".repeat(2_000_000));
    account["signInWaits"] =
        json!([{"outgoing": false, "server": "imap.mail.example:993 avery@mail.example", "said": words, "ask": true, "since": 0, "until": 0}]);
    let mut later = self::app(&store);
    later.session = Session::at(serde_json::from_value(mailbox).unwrap(), 1_791_993_600, 0);
    // (Confirm servers was pressed: it names the servers and nothing of this.)
    later.services.sync = Some(Box::new(|_| mpsc::channel().1));
    later.dialog = None;
    later.auto_sync();
    let said = later.session.password_question(id).map(|(_, w)| w.said.clone()).unwrap_or_default();
    let asked = later.dialog.as_ref().map(|d| d.name());
    assert!(asked != Some("password"), "the box opens before any server was asked, with {} characters of the file's words", said.chars().count());
    assert!(said.chars().count() <= 400 && !said.contains(['\u{7}', '\n']), "{} characters", said.chars().count());
}

/// The outgoing server's own password is typed while the run that still goes with the old one is
/// under way: that run's no is not about the new one.
#[test]
fn r3_an_outgoing_password_typed_during_a_run_does_not_wait_for_the_old_one_s_sake() {
    let store = Store::default();
    let (mut app, id, pipe) = own_outgoing_run(&store);
    app.adopt_outgoing_password(id, "the new one".into());
    let answer = SyncResult {
        account: id,
        signed_in: true,
        auth_refused: Some(false),
        smtp_sign_in_unclear: no("Couldn't send mail: 550 no", true),
        errors: vec!["Couldn't send mail: 550 no".into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    assert!(!app.session.sign_in_waits(id, true));
}

/// A round nobody asked for ends in an unclear no while the owner writes a message in the window: the
/// box takes the keyboard (`text_menu::hold`), and Enter sends what was typed as the password.
#[test]
fn r3_a_round_by_itself_does_not_open_the_password_box_over_a_message_being_written() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    send(&mut app, &pipe, SyncResult { account: id, signed_in: true, ..Default::default() });
    app.dialog = None;
    app.run("mail.new", json!({})).unwrap();
    assert!(app.session.compose.is_some());
    app.start_sync(&json!({"account": id, "quiet": true})).unwrap();
    let answer = SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("LOGIN failed.", true),
        errors: vec!["LOGIN failed.".into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    app.auto_sync();
    assert!(app.dialog.is_none(), "{:?}", app.dialog.as_ref().map(|d| d.name()));
}

/// The box says that MailCraft keeps the password, which may be good. The owner types another there,
/// a wrong one: is the kept one still there after?
#[test]
fn r3_a_wrong_password_typed_in_the_box_does_not_cost_the_kept_one() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    send(&mut app, &pipe, SyncResult { account: id, signed_in: true, step: Some(SyncStep::new(SyncStage::Listed, "", 0, 0)), ..Default::default() });
    assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED));
    app.start_sync(&json!({"account": id})).unwrap();
    let answer = SyncResult {
        account: id,
        auth_refused: Some(false),
        sign_in_unclear: no("LOGIN failed.", true),
        errors: vec!["LOGIN failed.".into()],
        ..Default::default()
    };
    send(&mut app, &pipe, answer);
    assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED), "kept, as the box says");
    app.execute("ui.sync", json!({"account": id, "password": "a slip"})).unwrap();
    send(&mut app, &pipe, SyncResult { account: id, auth_refused: Some(true), errors: vec!["sign-in failed".into()], ..Default::default() });
    assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED), "the password no server called wrong is gone");
}

// ---- fourth review ----

fn r4_wrong(id: u64) -> SyncResult {
    SyncResult { account: id, auth_refused: Some(true), errors: vec!["wrong".into()], ..Default::default() }
}

/// A credential store that refuses (locked, say), and counts what it is asked.
#[derive(Clone, Default)]
struct R4Locked(Arc<Mutex<usize>>);
impl SecretStore for R4Locked {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        *self.0.lock().unwrap() += 1;
        Err(mailcraft_host::SecretError::Refused)
    }
    fn delete(&self, _: &str) {}
}

/// `keep_accepted_password` says the system is asked once a run at most.
#[test]
fn r4_a_store_that_refuses_is_asked_once_a_run() {
    let (mut app, id, pipe) = imap_run(&Store::default());
    let store = R4Locked::default();
    app.services.secrets = Some(Arc::new(store.clone()));
    for _ in 0..50 {
        send(&mut app, &pipe, piece(id, SyncStage::Reading, &[]));
    }
    assert_eq!(*store.0.lock().unwrap(), 1);
}

/// The slip is typed in Account Settings, not in the box.
#[test]
fn r4_a_slip_in_account_settings_does_not_cost_the_kept_password() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    send(&mut app, &pipe, piece(id, SyncStage::Listed, &[]));
    send(&mut app, &pipe, SyncResult { account: id, signed_in: true, ..Default::default() });
    assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED));
    app.adopt_password(id, "a slip".into());
    app.start_sync(&json!({"account": id})).unwrap();
    send(&mut app, &pipe, r4_wrong(id));
    assert_eq!(kept(&app, &store, id).as_deref(), Some(TYPED));
}

/// The owner types a slip, then the older password again, and the server now says that one is wrong.
#[test]
fn r4_an_older_password_that_is_then_called_wrong_is_not_given_back() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    send(&mut app, &pipe, unclear(id));
    app.execute("ui.sync", json!({"account": id, "password": "a slip"})).unwrap();
    send(&mut app, &pipe, unclear(id));
    app.execute("ui.sync", json!({"account": id, "password": TYPED})).unwrap();
    send(&mut app, &pipe, r4_wrong(id));
    assert_eq!(
        app.passwords.get(&id).map(|p| p.as_str()),
        None,
        "a password its server called wrong goes again by itself: {}",
        app.can_sync_quietly(id)
    );
}

/// A run that only sends is under way with the old password as the owner puts it right in Account
/// Settings; the outgoing server says the old one is wrong.
#[test]
fn r4_a_password_typed_during_a_run_that_only_sends_outlives_the_old_one() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    send(&mut app, &pipe, unclear(id));
    app.password_ask_again = None;
    app.dialog = None;
    app.run("mail.new", json!({"account": id, "to": "bob@example.org", "subject": "Now", "body": "Hello"})).unwrap();
    app.execute("compose.send", json!({"confirmed": true})).unwrap();
    app.start_sync(&json!({"account": id, "quiet": true})).unwrap();
    app.adopt_password(id, "the new one".into());
    send(&mut app, &pipe, r4_wrong(id));
    assert_eq!(app.passwords.get(&id).map(|p| p.as_str()), Some("the new one"));
}

/// Two accounts are turned away in one Send/Receive of the owner's: both are asked about.
#[test]
fn r4_both_accounts_of_a_round_are_asked_about() {
    let store = Store::default();
    let (mut app, one, pipe) = imap_run(&store);
    send(&mut app, &pipe, unclear(one));
    let added = app.execute("account.add", json!({"email": "bo@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}}));
    let two = added.unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(two, "other".into());
    app.dialog = None;
    app.password_ask_again = None;
    for id in [one, two] {
        app.start_sync(&json!({"account": id})).unwrap();
        send(&mut app, &pipe, unclear(id));
    }
    let mut asked_for = Vec::new();
    for _ in 0..4 {
        app.auto_sync();
        if let Some(crate::dialogs::Dialog::Password { account, .. }) = app.dialog.take() {
            asked_for.push(account);
        }
    }
    asked_for.sort_unstable();
    assert_eq!(asked_for, [one, two]);
}

/// The one from before it was for the account's old server: the new one is never shown it, and has one
/// of its own to come back to.
#[test]
fn an_older_password_is_given_back_only_to_the_server_it_was_for() {
    for good_first in [false, true] {
        let store = Store::default();
        let (mut app, id, pipe) = imap_run(&store);
        send(&mut app, &pipe, unclear(id));
        app.adopt_password(id, "a slip".into());
        app.execute("account.edit", json!({"id": id, "incoming": {"host": "imap.elsewhere.example", "port": 993}})).unwrap();
        if good_first {
            app.adopt_password(id, "good".into());
        }
        app.adopt_password(id, "another slip".into());
        app.start_sync(&json!({"account": id})).unwrap();
        send(&mut app, &pipe, r4_wrong(id));
        assert_eq!(app.passwords.get(&id).map(|p| p.as_str()), good_first.then_some("good"));
    }
}

/// Nor is another user of the same server given it, whose credential-store name is the same; the same user
/// again (an Undo) is.
#[test]
fn an_older_password_is_given_back_only_to_the_user_it_was_for() {
    for undone in [false, true] {
        let store = Store::default();
        let (mut app, id, pipe) = imap_run(&store);
        send(&mut app, &pipe, unclear(id));
        app.adopt_password(id, "a slip".into());
        app.execute("account.edit", json!({"id": id, "username": "somebody.else"})).unwrap();
        if undone {
            app.execute("edit.undo", json!({})).unwrap();
        }
        app.adopt_password(id, "another slip".into());
        app.start_sync(&json!({"account": id})).unwrap();
        send(&mut app, &pipe, r4_wrong(id));
        let left = app.passwords.get(&id).map(|p| p.as_str());
        assert_eq!(left == Some(TYPED), undone, "{left:?}");
    }
}

/// A message being written in a window of its own takes the keyboard as one in the main window does.
#[test]
fn the_password_box_does_not_open_over_a_message_in_its_own_window() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.dialog = None;
    app.run("mail.new", json!({})).unwrap();
    let writing = app.session.compose.as_ref().unwrap().id;
    crate::windows::compose_window::pop_out(&mut app, writing).unwrap();
    assert!(app.windows.of_compose(writing).is_some());
    send(&mut app, &pipe, unclear(id));
    app.auto_sync();
    assert!(app.dialog.is_none());
}

// ---- fifth review ----

/// An account turned away and then removed is not asked about, and the one after it is.
#[test]
fn r5_an_account_removed_meanwhile_is_not_asked_about() {
    let store = Store::default();
    let (mut app, one, pipe) = imap_run(&store);
    send(&mut app, &pipe, unclear(one));
    let added = app.execute("account.add", json!({"email": "bo@mail.example", "incoming": {"host": "imap.mail.example", "port": 993}}));
    let two = added.unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(two, "other".into());
    app.dialog = None;
    app.password_ask_again = None;
    for id in [one, two] {
        app.start_sync(&json!({"account": id})).unwrap();
        send(&mut app, &pipe, unclear(id));
    }
    app.execute("account.remove", json!({"id": one, "confirmed": true})).unwrap();
    app.dialog = None;
    let mut asked_for = Vec::new();
    for _ in 0..4 {
        app.auto_sync();
        if let Some(crate::dialogs::Dialog::Password { account, .. }) = app.dialog.take() {
            asked_for.push(account);
        }
    }
    assert_eq!(asked_for, [two]);
}

/// Exchange: the password from before one typed in Account Settings is let go of once that one is refused
/// (nothing gives it back there).
#[test]
fn r5_an_exchange_account_keeps_no_older_password() {
    let store = Store::default();
    let (mut a, id, pipe) = ews_run(&store);
    send(&mut a, &pipe, EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..ews_piece(id) });
    send(&mut a, &pipe, EwsMailResult { partial: false, ..ews_piece(id) });
    a.adopt_password(id, "a slip".into());
    a.ews_password_refused(id, Some("a slip"));
    assert!(!a.passwords.contains_key(&id));
    assert!(a.older_passwords.is_empty(), "kept in memory with nobody to give it back to");
}

/// The same as `r5_a_refusal_by_the_server_from_before…`, for a run.
#[test]
fn r5_a_run_refused_by_the_server_from_before_does_not_cost_the_password_for_the_new_one() {
    let store = Store::default();
    let (mut app, id, pipe) = imap_run(&store);
    app.execute("account.edit", json!({"id": id, "incoming": {"host": "imap.right.example", "port": 993}})).unwrap();
    app.adopt_password(id, TYPED.into());
    send(&mut app, &pipe, r4_wrong(id));
    assert_eq!(app.passwords.get(&id).map(|p| p.as_str()), Some(TYPED));
}

/// Another user of the same mail server: what the one before signed in with, in memory and in the
/// credential store under the name both have, is not theirs. Nor is it by an undo.
#[test]
fn another_user_of_the_same_server_gets_nothing_of_the_one_before() {
    let store = Store::default();
    let (mut a, id, _) = imap_run(&store);
    a.adopt_password(id, TYPED.into());
    let key = MailApp::secret_key("password", a.session.mailbox.account(id).unwrap());
    a.remember("password", id, TYPED);
    assert_eq!(store.get(&key).as_deref(), Some(TYPED));
    a.execute("account.edit", json!({"id": id, "name": "Avery"})).unwrap();
    assert!(a.passwords.contains_key(&id) && store.get(&key).is_some(), "a name changes nothing");
    a.execute("account.edit", json!({"id": id, "username": "grace"})).unwrap();
    let of_grace = MailApp::secret_key("password", a.session.mailbox.account(id).unwrap());
    assert_ne!(of_grace, key, "the store has a name for each");
    assert!(!a.passwords.contains_key(&id) && !a.secret_cache.contains_key(&key) && store.get(&key).is_none());
    a.adopt_password(id, "of-grace".into());
    a.remember("password", id, "of-grace");
    a.execute("edit.undo", json!({})).unwrap();
    assert_ne!(a.session.mailbox.account(id).unwrap().login(), "grace");
    assert!(!a.passwords.contains_key(&id) && !a.secret_cache.contains_key(&key) && store.get(&key).is_none());
}

/// A password for the outgoing server that waits for the credential store with its Send/Receive
/// goes to the server and the user it was typed for, or nowhere.
#[test]
fn a_password_that_waits_goes_only_to_the_server_it_was_typed_for() {
    for changed in [false, true] {
        let mut a = app(&Store::default());
        let sent: Arc<Mutex<Vec<String>>> = Default::default();
        let log = sent.clone();
        a.services.sync = Some(Box::new(move |request: SyncRequest| {
            log.lock().unwrap().push(format!("{request:?}"));
            mpsc::channel().1
        }));
        let added = a.execute(
            "account.add",
            json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example", "port": 993},
                "outgoing": {"host": "smtp.mail.example", "port": 465}, "outgoingOwnSignIn": true, "outgoingUsername": "sender"}),
        );
        let id = added.unwrap()["id"].as_u64().unwrap();
        let held = a.execute("ui.sync", json!({"account": id, "smtpPassword": "of-the-outgoing"})).unwrap();
        assert_eq!(held["pending"], "secrets", "it waits for the store");
        if changed {
            a.execute("account.edit", json!({"id": id, "outgoing": {"host": "smtp.other.example", "port": 465}})).unwrap();
        }
        for _ in 0..500 {
            a.poll_secret_read();
            if a.sync_after_secrets.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(a.sync_after_secrets.is_empty(), "the store answered");
        assert_eq!(a.outgoing_passwords.contains_key(&id), !changed);
        let said = a.status_msg.as_ref().map(|(said, _)| said.clone()).unwrap_or_default();
        assert_eq!(said.contains("nothing was sent"), changed, "{said}");
    }
}
