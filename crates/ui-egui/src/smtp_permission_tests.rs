// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A personal Microsoft account's mail waits for the owner's permission to go over SMTP (#2603):
//! the run says so, the one question for an older sign-in is put once and says sending, File ›
//! Info has the line with Ask again, and after the yes the account's Send/Receive runs. The host is
//! a fake; every address is invented.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{GraphMailResult, Tokens};
use mailcraft_model::{Directory, Id, OAuth, OAuthProvider};
use serde_json::json;

use crate::dialogs::Dialog;
use crate::task_sync::Permission;
use crate::{GraphRequest, GraphResult, MailApp, Services};

const OWNER: &str = "noor@example.org";

/// The runs the fake host was asked for, and whether each was told to send over SMTP.
type Runs = Arc<Mutex<Vec<(Id, bool)>>>;

/// A window with one personal Microsoft account signed in this session, whose every run finds its
/// sign-in doesn't cover sending over SMTP while `consent` says so.
fn window() -> (MailApp, Id, Runs, Arc<Mutex<bool>>) {
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let owner = app.execute("account.add", json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    app.session.mailbox.account_mut(owner).unwrap().oauth =
        Some(OAuth { provider: OAuthProvider::Microsoft, directory: Directory::Personal, ..Default::default() });
    app.tokens
        .insert(owner, Tokens { access: "own".into(), refresh: "ref-1".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() });
    let runs: Runs = Default::default();
    let consent = Arc::new(Mutex::new(true));
    let (note, needed) = (runs.clone(), consent.clone());
    app.services.graph = Some(Box::new(move |req: GraphRequest| {
        let mail = req.mail.clone().unwrap_or_default();
        note.lock().unwrap().push((req.account.id, mail.send_by_smtp));
        let (tx, rx) = mpsc::channel();
        if let Some(pieces) = req.mail_pieces.clone() {
            let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        }
        let smtp_consent_needed = *needed.lock().unwrap();
        tx.send(GraphResult { account: req.account.id, smtp_consent_needed, smtp_allowed: !smtp_consent_needed, ..Default::default() }).unwrap();
        rx
    }));
    app.services.sync = Some(Box::new(|_req: mailcraft_model::sync::SyncRequest| mpsc::channel().1));
    (app, owner, runs, consent)
}

fn drive(app: &mut MailApp) {
    for _ in 0..200 {
        app.poll_graph();
        if app.graph_rx.is_none() && !app.session.sync_progress.running() {
            break;
        }
    }
}

fn question(app: &MailApp) -> Option<(String, String)> {
    match &app.dialog {
        Some(Dialog::Confirm { command, ask, .. }) if command == "ui.allowSync" => Some((ask.title.clone(), ask.text.clone())),
        _ => None,
    }
}

#[test]
fn a_run_that_finds_sending_needs_permission_asks_once_and_says_so_after() {
    let (mut app, owner, runs, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert_eq!(runs.lock().unwrap().first(), Some(&(owner, true)), "the run is told to send over SMTP");
    // The one question, about sending alone.
    let (title, text) = question(&app).expect("the owner is asked");
    assert_eq!(title, "Send Mail");
    assert!(text.contains(OWNER) && text.contains("Outlook.com's mail server") && text.contains("waits in the Outbox"), "{text}");
    // File › Info: asking.
    let (_, details, _) = app.sync_line(owner).expect("a line");
    assert!(details.contains("Sending mail: asking"), "{details}");
    // It goes away unanswered: not put again by itself; the status line says the mail waits.
    app.dialog = None;
    app.sync_ask_tick();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert!(question(&app).is_none(), "asked once");
    assert!(app.session.sync_status.contains("sending it needs your permission"), "{}", app.session.sync_status);
    let (_, details, again) = app.sync_line(owner).expect("a line");
    assert!(details.contains("Sending mail: waiting for your permission") && again, "{details}");
}

#[test]
fn after_the_yes_the_accounts_send_receive_runs() {
    let (mut app, owner, runs, consent) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert!(app.smtp_send_waiting(owner));
    // The page came back with sending given.
    *consent.lock().unwrap() = false;
    app.dialog = None;
    let before = runs.lock().unwrap().len();
    assert!(app.smtp_send_answered(owner, true).is_none());
    drive(&mut app);
    assert!(runs.lock().unwrap().len() > before, "Send/Receive ran again");
    assert!(!app.smtp_send_waiting(owner));
    assert!(app.sync_line(owner).is_none_or(|(_, details, _)| !details.contains("Sending mail")));
}

#[test]
fn a_page_that_came_back_without_sending_leaves_the_mail_waiting() {
    let (mut app, owner, _, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    app.dialog = None;
    let said = app.smtp_send_answered(owner, false).expect("said");
    assert!(said.contains("waits in the Outbox"), "{said}");
    assert!(app.smtp_send_waiting(owner));
}

#[test]
fn a_work_account_is_never_asked_about_sending() {
    let (mut app, owner, runs, _) = window();
    app.session.mailbox.account_mut(owner).unwrap().oauth =
        Some(OAuth { provider: OAuthProvider::Microsoft, directory: Directory::Organisation, ..Default::default() });
    // (Its host never says so; were it to, the request says it doesn't send over SMTP.)
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert_eq!(runs.lock().unwrap().first(), Some(&(owner, false)));
    assert!(question(&app).is_none() && !app.smtp_send_waiting(owner));
}

/// A page that came back without sending isn't put again at every Send/Receive: the mail waits,
/// the status line says so, and File › Info's Ask again still puts it.
#[test]
fn a_page_without_sending_is_not_asked_again_by_itself_and_ask_again_still_works() {
    let (mut app, owner, _, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert!(question(&app).is_some());
    app.dialog = None;
    let tokens = Tokens { access: "a".into(), refresh: "ref-2".into(), email: OWNER.into(), shared_not_given: true, ..Default::default() };
    app.sync_signed_in(owner, Ok(tokens), None);
    assert!(app.status_msg.as_ref().is_some_and(|(said, _)| said.contains("waits in the Outbox")));
    // The next Send/Receive still finds it missing: no second question.
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert!(question(&app).is_none(), "not asked again by itself");
    assert!(app.smtp_send_waiting(owner));
    // Ask again puts it.
    assert!(app.ask_sync_again(owner));
    assert!(question(&app).is_some());
}

/// A personal account has no organisation: a page that gave nothing of keeping in step says
/// Microsoft didn't let it.
#[test]
fn a_personal_accounts_page_that_gave_nothing_names_no_organisation() {
    let (mut app, owner, _, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    app.dialog = None;
    let tokens = Tokens {
        access: "a".into(),
        refresh: "ref-2".into(),
        email: OWNER.into(),
        sync_not_given: true,
        shared_not_given: true,
        ..Default::default()
    };
    app.session.driver.tasks.perm.insert(owner, Permission::Needed);
    app.sync_signed_in(owner, Ok(tokens), None);
    let why = match app.session.driver.tasks.perm.get(&owner) {
        Some(Permission::Refused(why)) => why.clone(),
        other => panic!("{other:?}"),
    };
    assert!(why.starts_with("Microsoft doesn't let") && !why.contains("organisation"), "{why}");
}

/// A run that couldn't ask for a token at all (Microsoft busy) says nothing of the permission: the
/// wait stays, with its Ask again. A mailbox opened in place of this one forgets it.
#[test]
fn a_run_that_couldnt_ask_leaves_the_wait_and_another_mailbox_forgets_it() {
    let (mut app, owner, _, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    app.dialog = None;
    assert!(app.smtp_send_waiting(owner));
    app.services.graph = Some(Box::new(move |req: GraphRequest| {
        let (tx, rx) = mpsc::channel();
        if let Some(pieces) = req.mail_pieces.clone() {
            let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        }
        tx.send(GraphResult { account: req.account.id, errors: vec!["Mail waits to be sent: busy".into()], ..Default::default() }).unwrap();
        rx
    }));
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    assert!(app.smtp_send_waiting(owner), "the wait stays");
    // Another mailbox: its account ids may name others.
    let other = app.session.mailbox.clone();
    app.session.replace_mailbox(other, None);
    app.drop_secrets_if_replaced();
    assert!(!app.smtp_send_waiting(owner));
}

/// A sign-in that isn't remembered and whose Graph tokens went (a 401 elsewhere): the page's yes
/// keeps its refresh token in memory, and the Send/Receive it starts goes with it, never opening a
/// second page.
#[test]
fn after_the_yes_with_no_tokens_kept_the_retry_goes_with_the_pages_refresh_token() {
    let (mut app, owner, _, consent) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    app.dialog = None;
    // Nothing kept for it any more, and nothing remembered.
    app.tokens.remove(&owner);
    app.graph_tokens.remove(&owner);
    *consent.lock().unwrap() = false;
    let refreshes: Arc<Mutex<Vec<String>>> = Default::default();
    let seen = refreshes.clone();
    app.services.graph = Some(Box::new(move |req: GraphRequest| {
        seen.lock().unwrap().push(req.refresh.clone());
        let (tx, rx) = mpsc::channel();
        if let Some(pieces) = req.mail_pieces.clone() {
            let _ = pieces.send(GraphMailResult { account: req.account.id, email: req.account.email.clone(), ..Default::default() });
        }
        tx.send(GraphResult { account: req.account.id, smtp_allowed: true, ..Default::default() }).unwrap();
        rx
    }));
    let pages = Arc::new(Mutex::new(0));
    let opened = pages.clone();
    app.services.sign_in = Some(Box::new(move |_| {
        *opened.lock().unwrap() += 1;
        mpsc::channel().1
    }));
    let tokens = Tokens { access: "page-access".into(), refresh: "ref-2".into(), email: OWNER.into(), ..Default::default() };
    app.sync_signed_in(owner, Ok(tokens), None);
    drive(&mut app);
    assert_eq!(refreshes.lock().unwrap().as_slice(), ["ref-2"], "the retry goes with the page's refresh token");
    assert_eq!(*pages.lock().unwrap(), 0, "no second page");
    assert!(app.graph_tokens.get(&owner).is_some_and(|t| t.access.is_empty()), "never the page's access token");
}

/// The page that couldn't be opened for sending alone: what waits is the mail, and nothing is said
/// of rules or automatic replies. Not asked again by itself; Ask again stays.
#[test]
fn a_browser_that_doesnt_open_says_the_mail_waits() {
    let (mut app, owner, _, _) = window();
    app.execute("ui.sync", json!({"account": owner})).unwrap();
    drive(&mut app);
    app.dialog = None;
    app.sync_signed_in(owner, Err(crate::approval::NO_BROWSER.into()), None);
    let said = app.status_msg.as_ref().map(|(said, _)| said.clone()).unwrap_or_default();
    assert!(said.contains("Mail waits in the Outbox") && said.contains(crate::approval::NO_BROWSER), "{said}");
    assert!(!said.contains("automatic replies") && !said.contains("rules"), "{said}");
    app.sync_ask_tick();
    assert!(question(&app).is_none(), "not asked again by itself");
    let (_, _, again) = app.sync_line(owner).expect("a line");
    assert!(again, "Ask again stays");
}
