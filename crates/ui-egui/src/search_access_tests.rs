// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use mailcraft_engine::Session;
use mailcraft_model::sync::Tokens;
use serde_json::json;
use std::sync::{Arc, Mutex};

type Jobs = Arc<Mutex<Vec<(Access, Sender<Renewal>)>>>;
fn app() -> (MailApp, Id, Id, Jobs) {
    let mut app = MailApp::new(Session::empty(), crate::Services::default());
    let a = app.execute("account.add", json!({"email":"first@example.org","kind":"microsoft"})).unwrap()["id"].as_u64().unwrap();
    let b = app.execute("account.add", json!({"email":"second@example.org","kind":"microsoft"})).unwrap()["id"].as_u64().unwrap();
    for (id, refresh) in [(a, "first-refresh"), (b, "second-refresh")] {
        app.seed_graph_token(id, Tokens { refresh: refresh.into(), ..Default::default() });
    }
    let jobs: Jobs = Default::default();
    let capture = jobs.clone();
    app.services.graph_mail_access = Some(Box::new(move |access| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push((access, tx));
        rx
    }));
    (app, a, b, jobs)
}

fn renew(jobs: &Jobs, expected: &str, email: &str, access: &str, rotated: &str) {
    let (a, tx) = jobs.lock().unwrap().remove(0);
    assert!(matches!(a, Access::Renew { refresh, .. } if refresh == expected));
    tx.send(Renewal {
        tokens: Some(Tokens {
            access: access.into(),
            refresh: rotated.into(),
            email: email.into(),
            expires_at: mailcraft_time::now() + 3600,
            granted_scope: "Mail.ReadWrite".into(),
            ..Default::default()
        }),
        ..Default::default()
    })
    .unwrap();
}

fn request(app: &mut MailApp, account: Id) -> Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    app.request_graph_mail_access(account, tx);
    rx
}

#[test]
fn expired_access_is_renewed_once_and_reused_without_send_receive() {
    let (mut app, a, b, jobs) = app();
    let one = request(&mut app, a);
    let two = request(&mut app, a);
    let other = request(&mut app, b);
    assert_eq!(jobs.lock().unwrap().len(), 1);
    assert!(app.calendar_job_for(a));
    renew(&jobs, "first-refresh", "first@example.org", "first-access", "rotated-first");
    app.drive_server_search();
    assert_eq!(one.try_recv().unwrap().unwrap(), "first-access");
    assert_eq!(two.try_recv().unwrap().unwrap(), "first-access");
    assert_eq!(jobs.lock().unwrap().len(), 1);
    renew(&jobs, "second-refresh", "second@example.org", "second-access", "rotated-second");
    app.drive_server_search();
    assert_eq!(other.try_recv().unwrap().unwrap(), "second-access");
    assert_eq!(request(&mut app, a).try_recv().unwrap().unwrap(), "first-access");
    assert_eq!(app.tokens[&a].refresh, "rotated-first");
    assert!(jobs.lock().unwrap().is_empty());
    assert!(!app.syncing());
}

#[test]
fn foreign_or_stale_renewal_never_authorizes_a_read() {
    let (mut app, a, _, jobs) = app();
    let one = request(&mut app, a);
    renew(&jobs, "first-refresh", "foreign@example.org", "foreign-access", "foreign-refresh");
    app.drive_server_search();
    assert!(one.try_recv().unwrap().is_err());
    assert!(app.search_token(a).is_none());
    let two = request(&mut app, a);
    app.seed_graph_token(a, Tokens { refresh: "new-sign-in".into(), ..Default::default() });
    renew(&jobs, "first-refresh", "first@example.org", "old-access", "old-refresh");
    app.drive_server_search();
    assert!(two.try_recv().unwrap().is_err());
    assert_eq!(app.tokens[&a].refresh, "new-sign-in");
}

#[test]
fn offline_and_missing_permission_refuse_without_repeating_the_renewal() {
    let (mut app, a, _, jobs) = app();
    app.session.prefs.offline = true;
    assert!(request(&mut app, a).try_recv().unwrap().is_err());
    assert!(jobs.lock().unwrap().is_empty());
    app.session.prefs.offline = false;
    let one = request(&mut app, a);
    let (_, tx) = jobs.lock().unwrap().remove(0);
    tx.send(Renewal { consent_needed: true, ..Default::default() }).unwrap();
    app.drive_server_search();
    assert!(one.try_recv().unwrap().unwrap_err().contains("consent"));
    app.drive_server_search();
    assert!(jobs.lock().unwrap().is_empty());
}

#[test]
fn remembered_sign_in_renews_during_an_unrelated_imap_download() {
    let (mut app, a, _, jobs) = app();
    app.tokens.clear();
    app.graph_tokens.clear();
    app.ui.remember_sign_in = true;
    let key = MailApp::secret_key("refresh", app.session.mailbox.account(a).unwrap());
    app.secret_cache.insert(key, "remembered-refresh".into());
    let (_tx, rx) = mpsc::channel();
    app.sync_rx = Some(crate::MailRun::Imap { account: 900, opening: app.session.openings(), rx });
    let answer = request(&mut app, a);
    renew(&jobs, "remembered-refresh", "first@example.org", "fresh-access", "new-refresh");
    app.drive_server_search();
    assert_eq!(answer.try_recv().unwrap().unwrap(), "fresh-access");
    assert!(matches!(app.sync_rx, Some(crate::MailRun::Imap { account: 900, .. })));
}

#[test]
fn a_native_graph_job_keeps_precedence_and_no_stale_result_survives_replacement() {
    let (mut app, a, _, jobs) = app();
    let (_tx, rx) = mpsc::channel();
    app.graph_rx = Some((a, true, false, app.session.openings(), rx));
    let answer = request(&mut app, a);
    assert!(jobs.lock().unwrap().is_empty());
    app.graph_rx = None;
    app.drive_server_search();
    assert_eq!(jobs.lock().unwrap().len(), 1);
    app.server_searching = Default::default();
    let (_, tx) = jobs.lock().unwrap().remove(0);
    assert!(tx.send(Renewal::default()).is_err());
    assert!(answer.try_recv().is_err());
    assert!(app.search_token(a).is_none());
}

struct LockedStore;

impl mailcraft_host::secrets::SecretStore for LockedStore {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        Err(mailcraft_host::SecretError::Refused)
    }
    fn delete(&self, _: &str) {}
}

#[test]
fn failed_store_write_keeps_rotated_refresh_in_native_session() {
    let (mut app, a, _, jobs) = app();
    app.tokens.clear();
    app.graph_tokens.clear();
    app.ui.remember_sign_in = true;
    let key = MailApp::secret_key("refresh", app.session.mailbox.account(a).unwrap());
    app.secret_cache.insert(key, "remembered-refresh".into());
    app.services.secrets = Some(Arc::new(LockedStore));
    let one = request(&mut app, a);
    renew(&jobs, "remembered-refresh", "first@example.org", "fresh-access", "rotated-refresh");
    app.drive_server_search();
    assert_eq!(one.try_recv().unwrap().unwrap(), "fresh-access");
    assert_eq!(app.tokens[&a].refresh, "rotated-refresh");
    assert_eq!(app.graph_tokens[&a].refresh, "rotated-refresh");
    assert!(app.remembered("refresh", a).is_none());
    let status = &app.status_msg.as_ref().unwrap().0;
    assert!(status.contains("could not be saved") && !status.contains("rotated-refresh"));
    app.graph_tokens.get_mut(&a).unwrap().expires_at = mailcraft_time::now() - 1;
    let next = request(&mut app, a);
    renew(&jobs, "rotated-refresh", "first@example.org", "next-access", "next-refresh");
    app.drive_server_search();
    assert_eq!(next.try_recv().unwrap().unwrap(), "next-access");
}

type Searches = Arc<Mutex<Vec<(GraphSearchJob, Sender<GraphSearchResult>)>>>;

fn search_window() -> (MailApp, Id, Id, Jobs, Searches) {
    let (mut app, a, b, jobs) = app();
    app.autosave = false;
    for (account, email) in [(a, "first@example.org"), (b, "second@example.org")] {
        let listing = mailcraft_model::sync::GraphMailResult {
            account,
            email: email.into(),
            listing: Some(mailcraft_model::sync::FolderListing {
                folders: vec![mailcraft_model::sync::GraphFolder {
                    id: "in".into(),
                    name: "Inbox".into(),
                    kind: mailcraft_model::FolderKind::Inbox,
                    ..Default::default()
                }],
                complete: true,
            }),
            ..Default::default()
        };
        mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut app.session, listing).unwrap();
    }
    app.session.view.folder = app.session.mailbox.folder_of_kind(a, mailcraft_model::FolderKind::Inbox).unwrap();
    let searches: Searches = Default::default();
    let capture = searches.clone();
    app.services.graph_search = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push((job, tx));
        rx
    }));
    (app, a, b, jobs, searches)
}

#[test]
fn changed_scope_discards_old_search_and_allows_new_click() {
    let (mut app, a, _, jobs, searches) = search_window();
    app.graph_tokens.get_mut(&a).unwrap().access = "expired-access".into();
    app.graph_tokens.get_mut(&a).unwrap().expires_at = mailcraft_time::now() - 1;
    app.run("view.search", json!({"query":"budget","scope":"everywhere"})).unwrap();
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    assert_eq!(app.server_link(), Link::Searching);
    assert!(searches.lock().unwrap().is_empty());
    assert_eq!(jobs.lock().unwrap().len(), 1);
    app.run("view.search", json!({"query":"budget","scope":"mailbox"})).unwrap();
    assert_eq!(app.server_link(), Link::Ask);
    renew(&jobs, "first-refresh", "first@example.org", "fresh-access", "rotated-first");
    app.drive_server_search();
    assert!(searches.lock().unwrap().is_empty(), "old click must not send a stale query");
    assert_eq!(app.server_link(), Link::Ask);
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    let (job, tx) = searches.lock().unwrap().pop().unwrap();
    assert_eq!(job.request.account, a);
    assert_eq!(job.access, "fresh-access");
    tx.send(GraphSearchResult { account: a, email: job.request.email, ticket: job.request.ticket, ..Default::default() }).unwrap();
    app.drive_server_search();
    assert_eq!(app.server_link(), Link::End);
}

#[test]
fn changing_the_address_during_renewal_allows_a_new_server_search() {
    let (mut app, account, _, renewals, searches) = search_window();
    app.run("view.search", json!({"query":"budget","scope":"mailbox"})).unwrap();
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    assert_eq!(app.server_link(), Link::Searching);
    let old_ticket = app.session.server_search.ticket;

    app.execute("account.edit", json!({"id":account,"email":"changed@example.org"})).unwrap();
    renew(&renewals, "first-refresh", "first@example.org", "old-access", "old-refresh");
    app.drive_server_search();
    assert!(searches.lock().unwrap().is_empty());
    assert!(!app.session.server_search.waiting());
    assert_ne!(app.session.server_search.ticket, old_ticket);

    app.seed_graph_token(
        account,
        Tokens { access: "new-access".into(), email: "changed@example.org".into(), expires_at: mailcraft_time::now() + 3600, ..Default::default() },
    );
    assert_eq!(app.server_link(), Link::Ask);
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    let (job, tx) = searches.lock().unwrap().pop().unwrap();
    assert_eq!(job.request.email, "changed@example.org");
    assert_eq!(job.access, "new-access");
    tx.send(GraphSearchResult { account, email: job.request.email, ticket: job.request.ticket, ..Default::default() }).unwrap();
    app.drive_server_search();
    assert_eq!(app.server_link(), Link::End);
}

#[test]
fn click_renews_and_searches_and_reports_authorization_refusal() {
    let (mut app, a, _, jobs, searches) = search_window();
    app.run("view.search", json!({"query":"budget","scope":"mailbox"})).unwrap();
    assert!(jobs.lock().unwrap().is_empty());
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    let (_, tx) = jobs.lock().unwrap().remove(0);
    tx.send(Renewal { consent_needed: true, ..Default::default() }).unwrap();
    app.drive_server_search();
    assert!(app.session.server_search.errors.iter().any(|e| e.contains("consent")));
    assert_eq!(app.server_link(), Link::NotConnected { retry: true });
    assert!(searches.lock().unwrap().is_empty());
    app.run("ui.moreResultsOnServer", json!({})).unwrap();
    renew(&jobs, "first-refresh", "first@example.org", "fresh-access", "rotated-first");
    app.drive_server_search();
    let (job, tx) = searches.lock().unwrap().pop().unwrap();
    assert_eq!(job.request.account, a);
    tx.send(GraphSearchResult { account: a, email: job.request.email, ticket: job.request.ticket, ..Default::default() }).unwrap();
    app.drive_server_search();
    assert_eq!(app.server_link(), Link::End);
}

#[test]
fn a_blocked_first_account_does_not_hold_an_eligible_waiter() {
    let (mut app, a, b, jobs) = app();
    let (_tx, rx) = mpsc::channel();
    app.signing_in = Some(crate::SigningIn {
        refresh_refused: Default::default(),
        graph: false,
        favorites: false,
        quiet: true,
        account: a,
        snapshot: app.session.mailbox.account(a).cloned(),
        shared: None,
        sync: false,
        browser: false,
        opening: app.session.openings(),
        client: String::new(),
        rx,
        cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
    });
    let first = request(&mut app, a);
    assert!(jobs.lock().unwrap().is_empty());
    let second = request(&mut app, b);
    renew(&jobs, "second-refresh", "second@example.org", "second-access", "rotated-second");
    app.drive_server_search();
    assert_eq!(second.try_recv().unwrap().unwrap(), "second-access");
    assert!(first.try_recv().is_err());
    app.signing_in = None;
    app.drive_server_search();
    renew(&jobs, "first-refresh", "first@example.org", "first-access", "rotated-first");
    app.drive_server_search();
    assert_eq!(first.try_recv().unwrap().unwrap(), "first-access");
}

#[test]
fn inbox_check_keeps_precedence_and_manual_sync_names_the_renewal() {
    let (mut app, a, _, jobs, _) = search_window();
    let held = Arc::new(Mutex::new(Vec::new()));
    let capture = held.clone();
    app.services.graph = Some(Box::new(move |req| {
        let (tx, rx) = mpsc::channel();
        capture.lock().unwrap().push((req, tx));
        rx
    }));
    assert!(app.start_inbox_pass(a, false, true).is_some());
    let one = request(&mut app, a);
    assert!(jobs.lock().unwrap().is_empty());
    let (req, tx) = held.lock().unwrap().pop().unwrap();
    drop(req);
    tx.send(crate::GraphResult { account: a, ..Default::default() }).unwrap();
    app.poll_graph();
    app.drive_server_search();
    assert_eq!(jobs.lock().unwrap().len(), 1);
    assert!(app.execute("ui.sync", json!({"account":a})).unwrap_err().contains("Renewing the sign-in"));
    renew(&jobs, "first-refresh", "first@example.org", "first-access", "rotated-first");
    app.drive_server_search();
    assert_eq!(one.try_recv().unwrap().unwrap(), "first-access");
}

/// A shared mailbox can't renew a sign-in of its own (its token comes with its owner's Graph
/// runs): without one it is not connected, which is no fault of the owner's sign-in (#2432).
#[test]
fn a_shared_mailbox_without_a_token_is_not_connected() {
    let (mut app, a, _, jobs) = app();
    let shared = app.execute("account.addSharedMailbox", json!({"account": a, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    let why = request(&mut app, shared).try_recv().unwrap().unwrap_err();
    assert_eq!(why, "Not connected");
    assert!(jobs.lock().unwrap().is_empty());
}
