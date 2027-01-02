// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An IMAP account's message that its mail to keep offline left as its headers and preview
//! (#653) is fetched whole by its UID when it is opened, and before a reply, with the password
//! its Send/Receive goes with; without one nothing is asked of the server.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::{GraphFetchResult, GraphFetched, ImapFetchKey};
use mailcraft_model::{Body, FolderKind, Message};

use super::*;
use crate::Services;

type Jobs = Arc<Mutex<Vec<(ImapFetchJob, mpsc::Sender<GraphFetchResult>)>>>;

const NOW: i64 = 1_791_993_600;

/// A window with an IMAP account keeping a month, whose Inbox holds a message of a year ago of
/// which only the headers and a preview are here, and a host that keeps every job for the test
/// to answer. The password is known when `password` is.
fn window(password: bool) -> (MailApp, Id, Jobs) {
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::default(), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let account =
        app.execute("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    app.execute("account.edit", json!({"id": account, "keepOffline": "1m"})).unwrap();
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = app.session.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.uid_validity) = ("INBOX".into(), 7);
    let message = Message {
        account,
        folder: inbox,
        uid: 42,
        subject: "A year ago".into(),
        received: NOW - 365 * 86_400,
        unfetched: true,
        body: Body { text: "A preview".into(), html: None },
        ..Default::default()
    };
    let waiting = app.session.mailbox.add_message(message).unwrap();
    if password {
        app.passwords.insert(account, "hunter2".into());
    }
    app.session.view.folder = inbox;
    app.session.sync_progress.full_paused = true;
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.imap_fetch = Some(Box::new(move |job: ImapFetchJob| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job, tx));
        rx
    }));
    (app, waiting, jobs)
}

fn key() -> String {
    ImapFetchKey { remote: "INBOX".into(), uid_validity: 7, uid: 42 }.write()
}

/// Every message asked for comes whole.
fn answer(jobs: &Jobs) {
    for (job, tx) in std::mem::take(&mut *jobs.lock().unwrap()) {
        let mut result = GraphFetchResult { account: job.request.account.id, email: job.request.account.email.clone(), ..Default::default() };
        for id in &job.request.ids {
            let mime = b"From: Bob <bob@example.org>\r\nSubject: A year ago\r\n\r\nAll of it, from the server.\r\n".to_vec();
            result.fetched.push(GraphFetched { id: id.clone(), mime });
        }
        tx.send(result).unwrap();
    }
}

#[test]
fn opening_a_preview_only_imap_message_fetches_it_by_its_uid() {
    let (mut app, waiting, jobs) = window(true);
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    {
        let asked = jobs.lock().unwrap();
        assert_eq!(asked.len(), 1);
        let (job, _) = &asked[0];
        assert_eq!(job.request.ids, vec![key()]);
        assert_eq!(job.secret, "hunter2");
        assert!(!job.request.background);
    }
    assert!(app.fetching.fetching(waiting));
    answer(&jobs);
    app.drive_fetch();
    let m = app.session.mailbox.message(waiting).unwrap();
    assert!(!m.unfetched && m.body.text.contains("All of it"), "{:?}", m.body.text);
    // Older than the window: whole for the rest of the session, not thinned again meanwhile.
    assert_eq!(app.session.run("account.thinOffline", &json!({})).unwrap()["thinned"], 0);
}

#[test]
fn a_reply_waits_for_the_whole_message() {
    let (mut app, waiting, jobs) = window(true);
    let said = app.run("mail.reply", json!({"id": waiting})).unwrap();
    assert_eq!(said["pending"], "download");
    assert_eq!(jobs.lock().unwrap().len(), 1);
    answer(&jobs);
    app.drive_fetch();
    assert!(!app.session.mailbox.message(waiting).unwrap().unfetched);
    let subject = app.session.compose.as_ref().map(|c| c.subject.clone());
    assert!(subject.as_deref().is_some_and(|s| s.contains("A year ago")), "{subject:?}");
}

#[test]
fn without_the_password_nothing_is_asked_of_the_server() {
    let (mut app, waiting, jobs) = window(false);
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    assert!(jobs.lock().unwrap().is_empty());
    assert!(app.session.mailbox.message(waiting).unwrap().unfetched);
    assert!(app.session.driver.fetch.offline);
}

/// A password the server turned down is not tried again by every round of the background: as for
/// a JMAP or Exchange server, nothing more is asked until the owner signs in again (#653).
#[test]
fn a_password_the_imap_server_refused_is_not_tried_again_this_session() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    let refused = {
        let mut asked = jobs.lock().unwrap();
        assert_eq!(asked.len(), 1);
        asked.pop().unwrap()
    };
    let result = GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() };
    refused.1.send(result).unwrap();
    app.drive_fetch();
    assert!(app.jmap_refused.contains(&account) && !app.passwords.contains_key(&account));
    // And the window says it, as it does for a run turned down (#1556).
    assert!(app.session.mailbox.account(account).unwrap().sign_in_needed);
    // Every round after it, the background and the opened message alike: no way to fetch, the
    // password the window still held or typed again before is no good either.
    assert!(way(&app, account, SignInFor::Owner).is_none());
    app.passwords.insert(account, "hunter2".into());
    assert!(way(&app, account, SignInFor::Owner).is_none());
    app.drive_fetch();
    assert!(jobs.lock().unwrap().is_empty());
    // The owner signs in again (a Send/Receive's password, or account setup's): it is asked anew.
    app.adopt_password(account, "hunter3".into());
    assert!(matches!(way(&app, account, SignInFor::Owner), Some(Way::Imap(secret)) if secret == "hunter3"));
}

/// The owner types another password while a message is fetched with the old one: its refusal costs the
/// new one nothing.
#[test]
fn a_password_typed_during_a_download_outlives_the_old_one_s_refusal() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    app.adopt_password(account, "hunter3".into());
    let (_, tx) = jobs.lock().unwrap().pop().unwrap();
    tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
    app.drive_fetch();
    assert!(!app.jmap_refused.contains(&account));
    assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("hunter3"));
}

/// After a no that doesn't call the password wrong (#2804), only what the owner opens shows it again:
/// the background waits until a round was let in.
#[test]
fn the_background_waits_while_the_server_turns_the_sign_in_away() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.session.note_sign_in_no(account, false, &mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true });
    assert!(way(&app, account, SignInFor::Background).is_none());
    assert!(matches!(way(&app, account, SignInFor::Owner), Some(Way::Imap(_))));
    // (The message is recent: the background's to bring.)
    app.session.mailbox.message_mut(waiting).unwrap().received = NOW - 86_400;
    app.session.sync_progress.full_paused = false;
    app.drive_fetch();
    assert!(jobs.lock().unwrap().is_empty());
    app.session.end_sign_in_wait(account, false);
    app.session.driver.fetch.wake();
    app.drive_fetch();
    let (job, tx) = jobs.lock().unwrap().pop().unwrap();
    assert!(job.request.background);
    // Its no is to the password it went with, not to one typed meanwhile.
    app.adopt_password(account, "hunter2".into());
    let no = mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true };
    tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), sign_in_unclear: Some(no.clone()), ..Default::default() }).unwrap();
    app.session.sync_progress.full_paused = true;
    app.drive_fetch();
    assert!(app.session.sign_in_trouble(account, false).is_none());
    app.session.note_sign_in_no(account, false, &no);
    // Let in by what the owner asked for, it goes on.
    app.run("mail.reply", json!({"id": waiting})).unwrap();
    answer(&jobs);
    app.drive_fetch();
    assert!(matches!(way(&app, account, SignInFor::Background), Some(Way::Imap(_))));
}

/// A download is the sign-in it started with: one turned down by the server the account had before
/// an edit, or with a password another has taken the place of since, forgets and marks nothing,
/// whether the owner opened the message or the background fetched it (#1556).
#[test]
fn a_download_turned_down_for_another_server_or_password_forgets_and_marks_nothing() {
    for (background, changed) in [false, true].into_iter().flat_map(|b| ["server", "address", "password"].map(|c| (b, c))) {
        let label = format!("background: {background}, changed: {changed}");
        let (mut app, waiting, jobs) = window(true);
        let account = app.session.mailbox.message(waiting).unwrap().account;
        if background {
            app.execute("account.edit", json!({"id": account, "keepOffline": "all"})).unwrap();
            app.resume_fetch();
        } else {
            app.session.sel.messages = vec![waiting];
        }
        app.drive_fetch();
        let (job, tx) = jobs.lock().unwrap().pop().unwrap();
        assert_eq!(job.request.background, background, "{label}");
        // (An edit lets go of the password: the same one is typed for the new sign-in.)
        let edit = match changed {
            "server" => json!({"id": account, "incoming": {"host": "imap.mail.example", "port": 1993}}),
            "address" => json!({"id": account, "email": "ada.new@mail.example"}),
            _ => json!({"id": account}),
        };
        app.execute("account.edit", edit).unwrap();
        let now = if changed == "password" { "hunter3" } else { "hunter2" };
        app.passwords.insert(account, now.into());
        tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
        app.drive_fetch();
        assert!(!app.session.mailbox.account(account).unwrap().sign_in_needed, "{label}");
        assert!(!app.jmap_refused.contains(&account) && app.passwords.get(&account).is_some_and(|p| p == now), "{label}");
    }
}

/// A message that came down is a sign-in that went through: the account needs none any more (#1556),
/// whether the owner opened it or the background fetched it. Not one that brought nothing, nor one
/// that went with a password or to a server the account no longer has.
#[test]
fn a_download_that_was_let_in_takes_the_mark_away() {
    let cases = ["", "nothing", "password", "server"];
    for (background, changed) in [false, true].into_iter().flat_map(|b| cases.map(|c| (b, c))) {
        let label = format!("background: {background}, changed: {changed}");
        let (mut app, waiting, jobs) = window(true);
        let account = app.session.mailbox.message(waiting).unwrap().account;
        if background {
            app.execute("account.edit", json!({"id": account, "keepOffline": "all"})).unwrap();
            app.resume_fetch();
        } else {
            app.session.sel.messages = vec![waiting];
        }
        app.note_sign_in_needed(account, true);
        app.drive_fetch();
        assert_eq!(jobs.lock().unwrap().len(), 1, "{label}");
        match changed {
            "password" => drop(app.passwords.insert(account, "hunter3".into())),
            "server" => {
                app.execute("account.edit", json!({"id": account, "incoming": {"host": "imap.elsewhere.example", "port": 993}})).unwrap();
                app.note_sign_in_needed(account, true);
            }
            _ => {}
        }
        if changed == "nothing" {
            let (_, tx) = jobs.lock().unwrap().pop().unwrap();
            tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), ..Default::default() }).unwrap();
        } else {
            answer(&jobs);
        }
        app.drive_fetch();
        assert_eq!(app.session.mailbox.account(account).unwrap().sign_in_needed, !changed.is_empty(), "{label}");
    }
}

/// A server that cannot be reached, or fails some other way, is no refusal: it is asked again.
#[test]
fn an_imap_server_that_failed_for_another_reason_is_asked_again() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    let (_, tx) = jobs.lock().unwrap().pop().unwrap();
    tx.send(GraphFetchResult { account, offline: true, errors: vec!["no route".into()], ..Default::default() }).unwrap();
    app.drive_fetch();
    assert!(!app.jmap_refused.contains(&account) && app.passwords.contains_key(&account));
}

#[test]
fn a_reply_the_control_channel_s_input_asked_for_opens_as_its_own_once_the_message_comes() {
    // #2767: Reply from an agent's key waits for the download and runs in a later frame.
    let (mut app, waiting, jobs) = window(true);
    app.ui.replies_in_window = true;
    app.driven = true;
    let said = app.run("mail.reply", json!({"id": waiting})).unwrap();
    assert_eq!(said["pending"], "download");
    app.driven = false;
    answer(&jobs);
    app.drive_fetch();
    let compose = app.session.compose.as_ref().map(|c| c.id).expect("the reply is being written");
    let window = app.windows.of_compose(compose).expect("in a window of its own");
    assert!(app.windows.is_agents(window), "the window is the control channel's, as the key that asked for it");
    assert!(!app.driven, "and the window is no longer driven afterwards");
}

/// A reply an agent's key asked for, whose message comes while the owner types a password, waits until the
/// owner is done.
#[test]
fn an_agents_reply_whose_message_comes_during_a_password_waits_until_it_is_typed() {
    let (mut app, waiting, jobs) = window(true);
    (app.driven, app.agents_input) = (true, true);
    assert_eq!(app.run("mail.reply", json!({"id": waiting})).unwrap()["pending"], "download");
    (app.driven, app.agents_input) = (false, false);
    app.execute("ui.dialog", json!({"name": "subscribe"})).unwrap();
    answer(&jobs);
    for _ in 0..3 {
        app.drive_fetch();
        assert!(app.session.compose.is_none() && app.dialog.is_some());
    }
    app.set_dialog(None);
    app.secret_at = f64::NEG_INFINITY;
    app.drive_fetch();
    assert!(app.session.compose.is_some(), "it goes on afterwards");
}

// ---- fourth review ----

fn r4_no() -> mailcraft_model::sync::SignInNo {
    mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true }
}

type R4Runs = Arc<Mutex<Vec<mpsc::Sender<mailcraft_model::sync::SyncResult>>>>;

/// An account whose server said an unclear no to its password, a recent message still to download.
fn r4_window() -> (MailApp, Id, Id, Jobs, R4Runs) {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.session.mailbox.message_mut(waiting).unwrap().received = NOW - 86_400;
    app.session.sync_progress.full_paused = false;
    app.session.note_sign_in_no(account, false, &r4_no());
    let runs: R4Runs = Default::default();
    let kept = runs.clone();
    app.services.sync = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push(tx);
        rx
    }));
    (app, account, waiting, jobs, runs)
}

/// A slip typed in the box while mail still waits to be downloaded: the run and the download beside it
/// both hear that it is wrong. Is the password no server called wrong still there after?
#[test]
fn r4_a_slip_refused_to_a_run_and_to_the_download_beside_it_does_not_cost_the_older_password() {
    for run_first in [true, false] {
        let (mut app, account, waiting, jobs, runs) = r4_window();
        app.start_sync(&json!({"account": account, "password": "a slip"})).unwrap();
        // (The background waits for the run now: the owner's own command is what goes beside it.)
        app.run("mail.reply", json!({"id": waiting})).unwrap();
        let (job, tx) = jobs.lock().unwrap().pop().expect("what the owner asks for goes beside the run");
        assert_eq!(job.secret, "a slip");
        tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
        let answer = mailcraft_model::sync::SyncResult { account, auth_refused: Some(true), errors: vec!["wrong".into()], ..Default::default() };
        runs.lock().unwrap().pop().unwrap().send(answer).unwrap();
        app.session.sync_progress.full_paused = true;
        if run_first {
            app.poll_sync();
            assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("hunter2"), "given back");
            app.drive_fetch();
        } else {
            app.drive_fetch();
            app.poll_sync();
        }
        assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("hunter2"), "run first: {run_first}");
        assert!(app.session.sign_in_waits(account, false), "run first: {run_first}: its wait is gone");
    }
}

/// The download alone hears that the slip is wrong, and the older password is given back; a round is let
/// in with it. Does mail still download?
#[test]
fn r4_downloads_go_on_once_the_older_password_is_back_and_let_in() {
    let (mut app, account, waiting, jobs, _) = r4_window();
    app.type_password(account, false, "a slip".into());
    app.run("mail.reply", json!({"id": waiting})).unwrap();
    let (_, tx) = jobs.lock().unwrap().pop().unwrap();
    tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
    app.drive_fetch();
    assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("hunter2"));
    app.session.end_sign_in_wait(account, false);
    assert!(app.can_sync_quietly(account));
    assert!(way(&app, account, SignInFor::Background).is_some(), "rounds go, downloads never do");
}

/// How many jobs show a password just typed, which no server has taken yet, at the same time?
#[test]
fn r4_a_typed_password_is_shown_by_one_job_until_a_server_takes_it() {
    let (mut app, account, _, jobs, runs) = r4_window();
    let watches = Arc::new(Mutex::new(0));
    let count = watches.clone();
    app.services.idle = Some(Box::new(move |_| {
        *count.lock().unwrap() += 1;
        crate::idle_watch::IdleWatch { notes: mpsc::channel().1, stop: Default::default() }
    }));
    app.session.driver.set_auto_sync(true);
    app.session.prefs.sync_minutes = 5;
    app.start_sync(&json!({"account": account, "password": "a slip"})).unwrap();
    app.drive_fetch();
    app.idle_tick();
    let all = (runs.lock().unwrap().len(), jobs.lock().unwrap().len(), *watches.lock().unwrap());
    assert_eq!(all, (1, 0, 0), "(runs, downloads, watches)");
}

/// Going through the list with the arrow keys while the server turns the sign-in away.
#[test]
fn r4_going_through_the_list_does_not_show_a_turned_down_password_each_time() {
    let (mut app, account, first, jobs, _) = r4_window();
    app.session.sync_progress.full_paused = true;
    let like = app.session.mailbox.message(first).unwrap().clone();
    let mut ids = vec![first];
    for uid in 50..59 {
        ids.push(app.session.mailbox.add_message(Message { id: 0, uid, ..like.clone() }).unwrap());
    }
    let mut shown = 0;
    for id in ids {
        app.session.sel.messages = vec![id];
        app.drive_fetch();
        for (_, tx) in std::mem::take(&mut *jobs.lock().unwrap()) {
            shown += 1;
            tx.send(GraphFetchResult {
                account,
                email: "ada@mail.example".into(),
                sign_in_unclear: Some(r4_no()),
                errors: vec!["no".into()],
                ..Default::default()
            })
            .unwrap();
        }
        app.drive_fetch();
    }
    assert!(shown <= 1, "shown {shown} times in as many key presses");
}

/// The message on screen when the wait began, or was moved to since, comes once the server lets the
/// password in: nobody has to leave it and come back.
#[test]
fn the_message_on_screen_comes_once_the_sign_in_waits_no_more() {
    let (mut app, account, waiting, jobs, _) = r4_window();
    app.session.sync_progress.full_paused = true;
    app.session.sel.messages = vec![waiting];
    for _ in 0..3 {
        app.drive_fetch();
    }
    assert!(jobs.lock().unwrap().is_empty());
    let m = app.session.mailbox.message(waiting).unwrap().clone();
    let said = |app: &MailApp| crate::reading::unfetched_said(app, &m);
    assert_eq!(said(&app), "The server turned down the sign-in for this account. Use Send/Receive to sign in again.");
    app.type_password(account, false, "another".into());
    app.drive_fetch();
    assert_eq!(said(&app), "Only the beginning of this message is here. The rest downloads with the next Send/Receive.");
    app.session.end_sign_in_wait(account, false);
    app.drive_fetch();
    assert_eq!(jobs.lock().unwrap().len(), 1);
}

/// An access token its server refuses is let go; one renewed meanwhile is another, and stays.
#[test]
fn a_refused_token_costs_the_one_the_download_went_with_alone() {
    use mailcraft_model::secret::Secret;
    for renewed in [false, true] {
        let (mut app, waiting, jobs) = window(false);
        let account = app.session.mailbox.message(waiting).unwrap().account;
        app.session.mailbox.account_mut(account).unwrap().oauth = Some(Default::default());
        let token = |access: &str| mailcraft_model::sync::Tokens {
            access: Secret::new(access),
            expires_at: mailcraft_time::now() + 3_600,
            ..Default::default()
        };
        app.tokens.insert(account, token("one"));
        app.session.sel.messages = vec![waiting];
        app.drive_fetch();
        let (job, tx) = jobs.lock().unwrap().pop().unwrap();
        assert_eq!(job.secret, "one");
        if renewed {
            app.tokens.insert(account, token("two"));
        }
        tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
        app.drive_fetch();
        assert_eq!(app.tokens.get(&account).map(|t| t.access.as_str()), Some(if renewed { "two" } else { "" }));
    }
}

// ---- fifth review ----

/// The owner corrects the server while a download from the old one is under way, and gives the same
/// password again: the old server's refusal is about nothing the account has now.
#[test]
fn r5_a_refusal_by_the_server_from_before_does_not_cost_the_password_for_the_new_one() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.run("mail.reply", json!({"id": waiting})).unwrap();
    app.execute("account.edit", json!({"id": account, "incoming": {"host": "imap.right.example", "port": 993}})).unwrap();
    app.adopt_password(account, "hunter2".into());
    let (_, tx) = jobs.lock().unwrap().pop().unwrap();
    tx.send(GraphFetchResult { account, email: "ada@mail.example".into(), auth_refused: true, ..Default::default() }).unwrap();
    app.drive_fetch();
    assert_eq!(app.passwords.get(&account).map(|p| p.as_str()), Some("hunter2"));
    assert!(!app.jmap_refused.contains(&account));
}

/// The secret of a download is let go of once nobody can hear of it any more.
#[test]
fn r5_a_removed_account_leaves_no_password_with_its_downloads() {
    let (mut app, waiting, jobs) = window(true);
    let account = app.session.mailbox.message(waiting).unwrap().account;
    app.run("mail.reply", json!({"id": waiting})).unwrap();
    app.execute("account.remove", json!({"id": account, "confirmed": true})).unwrap();
    assert!(app.session.mailbox.account(account).is_none());
    answer(&jobs);
    app.drive_fetch();
    assert!(!app.fetching.busy());
    assert!(app.fetching.with.is_empty(), "the removed account's password is still in memory");
}

/// A run that ends without a word (offline) after a password was typed: what is selected, once the
/// connection is back and a round was let in, comes by itself.
#[test]
fn r5_after_an_offline_run_the_next_round_lets_everything_go_on() {
    let (mut app, account, waiting, jobs, runs) = r4_window();
    app.session.sync_progress.full_paused = true;
    app.start_sync(&json!({"account": account, "password": "good"})).unwrap();
    app.session.sel.messages = vec![waiting];
    app.drive_fetch();
    let off = mailcraft_model::sync::SyncResult { account, errors: vec!["unreachable".into()], ..Default::default() };
    runs.lock().unwrap().pop().unwrap().send(off).unwrap();
    app.poll_sync();
    app.drive_fetch();
    assert!(jobs.lock().unwrap().is_empty());
    assert!(app.can_sync_quietly(account));
    app.start_sync(&json!({"account": account, "quiet": true})).unwrap();
    let yes = mailcraft_model::sync::SyncResult { account, signed_in: true, partial: true, ..Default::default() };
    runs.lock().unwrap().pop().unwrap().send(yes).unwrap();
    app.poll_sync();
    app.drive_fetch();
    // (What is selected, and the background, which the run had go on.)
    assert_eq!(jobs.lock().unwrap().len(), 2);
}
