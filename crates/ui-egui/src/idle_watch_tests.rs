// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The wait for new mail in the window (#276): which accounts are listened for, what a watch
//! that says "more mail" starts, and when watches stop and are left alone. The host is a fake that
//! notes every watch it was asked for; every address is invented.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::Id;
use mailcraft_model::sync::{IdleEnd, IdleNote, JmapMailRequest, SyncRequest};
use serde_json::json;

use super::*;
use crate::{IdleWatch, Services};

/// What the fake host was asked, and the ends of the channels the watches say things through.
#[derive(Default)]
struct Host {
    asked: Vec<SyncRequest>,
    say: Vec<(Sender<IdleNote>, Arc<AtomicBool>)>,
}

fn window() -> (MailApp, Id, Arc<Mutex<Host>>) {
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = false;
    let account = app
        .execute("account.add", json!({"email": "noor@example.org", "incoming": {"host": "imap.example.org", "port": 993, "security": "tls"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let host: Arc<Mutex<Host>> = Default::default();
    let note = host.clone();
    app.services.idle = Some(Box::new(move |request| {
        let (tx, notes) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut host = note.lock().unwrap();
        host.asked.push(request);
        host.say.push((tx, stop.clone()));
        IdleWatch { stop, notes }
    }));
    (app, account, host)
}

#[test]
fn an_account_with_a_password_in_memory_is_listened_for_and_one_without_is_not() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    // Nothing to sign in with: no watch, and nothing is asked of anybody.
    app.idle_tick();
    assert!(host.lock().unwrap().asked.is_empty() && !app.idle.watching(account));
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 1, "one watch for one account");
    assert_eq!((asked[0].account.id, asked[0].secret()), (account, "hunter2"));
    assert!(app.idle.watching(account));
}

#[test]
fn more_mail_queues_the_accounts_run_once_and_quietly() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let tx = host.lock().unwrap().say[0].0.clone();
    tx.send(IdleNote::Arrived).unwrap();
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.iter().copied().collect::<Vec<_>>(), vec![(account, true)]);
    // Said again while it waits: still one.
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.len(), 1);
}

#[test]
fn more_mail_turns_a_waiting_push_only_run_into_a_whole_one() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    // The owner flagged a message: the account waits in line to send that change only.
    app.session.driver.round.queue.push_back((account, true));
    app.session.driver.round.push_only_next.insert(account);
    let tx = host.lock().unwrap().say[0].0.clone();
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.len(), 1);
    assert!(!app.session.driver.round.push_only_next.contains(&account));
}

#[test]
fn turning_send_receive_off_or_working_offline_stops_the_watch() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let stop = host.lock().unwrap().say[0].1.clone();
    assert!(!stop.load(Ordering::Relaxed));
    app.session.prefs.sync_minutes = 0;
    app.idle_tick();
    assert!(stop.load(Ordering::Relaxed) && !app.idle.watching(account));
    // Back on: a new watch.
    app.session.prefs.sync_minutes = 5;
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    let stop = host.lock().unwrap().say[1].1.clone();
    app.session.prefs.offline = true;
    app.idle_tick();
    assert!(stop.load(Ordering::Relaxed));
    // And the account removed.
    app.session.prefs.offline = false;
    app.idle_tick();
    let stop = host.lock().unwrap().say[2].1.clone();
    app.execute("account.remove", json!({"id": account})).unwrap();
    assert!(app.session.mailbox.account(account).is_none());
    app.idle_tick();
    assert!(stop.load(Ordering::Relaxed) && !app.idle.watching(account));
}

#[test]
fn the_drivers_switch_is_the_one_that_counts() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.session.driver.set_auto_sync(false);
    app.idle_tick();
    assert!(host.lock().unwrap().asked.is_empty());
    app.session.driver.set_auto_sync(true);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
}

#[test]
fn editing_the_account_or_losing_its_secret_ends_the_watch_and_a_new_one_has_the_new_server() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let first = host.lock().unwrap().say[0].1.clone();
    // The server is changed: the old watch stops, and the next one goes to the new host.
    app.execute("account.edit", json!({"id": account, "incoming": {"host": "imap2.example.org", "port": 993, "security": "tls"}})).unwrap();
    app.idle_tick();
    assert!(first.load(Ordering::Relaxed) && !app.idle.watching(account));
    // (The edit forgets the password; entered again, it is a new watch, at the new server.)
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].account.incoming.as_ref().map(|s| s.host.as_str()), Some("imap2.example.org"));
    // The secret leaves memory (signed out): the watch stops and none is started.
    let second = host.lock().unwrap().say[1].1.clone();
    app.passwords.remove(&account);
    app.idle_tick();
    assert!(second.load(Ordering::Relaxed) && !app.idle.watching(account));
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    // A changed password alone is a new watch too, and so is a changed server with the secret kept.
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let third = host.lock().unwrap().say[2].1.clone();
    app.session.mailbox.account_mut(account).unwrap().incoming.as_mut().unwrap().host = "imap3.example.org".into();
    app.idle_tick();
    assert!(third.load(Ordering::Relaxed));
    assert_eq!(host.lock().unwrap().asked.len(), 4);
    // A new password is a new watch.
    app.passwords.insert(account, "other".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 5);
}

#[test]
fn news_while_a_round_is_under_way_queues_the_account_without_wiping_the_rows() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.session.sync_progress.begin(&[account, 999]);
    assert!(app.session.sync_progress.running());
    let before = app.session.sync_progress.accounts.len();
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.len(), 1);
    assert_eq!(app.session.sync_progress.accounts.len(), before);
}

#[test]
fn a_server_that_cant_idle_or_keeps_dropping_is_left_alone_for_a_while() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let tx = host.lock().unwrap().say[0].0.clone();
    tx.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    assert!(!app.idle.watching(account));
    // Not tried again at once, nor within the day; after it, it is.
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    app.session.clock.now = Some(app.session.now() + 24 * 3600 + 1);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    // A watch that ended without a word (its thread is gone) is left alone for ten minutes.
    drop(host.lock().unwrap().say.remove(1));
    app.idle_tick();
    assert!(!app.idle.watching(account));
    assert_eq!(retry_after(IdleEnd::Stopped), None);
}

#[test]
fn a_mailbox_taking_the_place_of_the_open_one_stops_every_watch() {
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    let stop = host.lock().unwrap().say[0].1.clone();
    app.forget_mail_runs();
    assert!(stop.load(Ordering::Relaxed) && !app.idle.watching(account));
}

#[test]
fn more_mail_turns_an_exchange_accounts_waiting_push_only_run_into_a_light_one() {
    let (mut app, _imap, ews, host) = exchange_window();
    app.passwords.insert(ews, "hunter2".into());
    app.idle_tick();
    app.session.driver.round.queue.push_back((ews, true));
    app.session.driver.round.push_only_next.insert(ews);
    let tx = host.lock().unwrap().say[0].0.clone();
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.len(), 1);
    assert!(!app.session.driver.round.push_only_next.contains(&ews));
    assert!(app.session.driver.round.light_next.contains(&ews), "it reads the Inbox, not every folder");
}

/// The window of [`window`] with an Exchange server account as well (its server's notifications).
fn exchange_window() -> (MailApp, Id, Id, Arc<Mutex<Host>>) {
    let (mut app, imap, host) = window();
    let ews = app
        .execute(
            "account.add",
            json!({"email": "noor@corp.example", "kind": "exchange", "ews": {"url": "https://mail.corp.example/EWS/Exchange.asmx", "username": "CORP\\noor"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    app.session.prefs.sync_minutes = 5;
    (app, imap, ews, host)
}

#[test]
fn an_exchange_account_with_a_password_in_memory_is_listened_for_through_its_servers_notifications() {
    let (mut app, _imap, ews, host) = exchange_window();
    // No password: nothing is asked of anybody.
    app.idle_tick();
    assert!(host.lock().unwrap().asked.is_empty());
    app.passwords.insert(ews, "hunter2".into());
    app.idle_tick();
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 1, "one watch for one account");
    assert_eq!((asked[0].account.id, asked[0].account.kind, asked[0].secret()), (ews, mailcraft_model::AccountKind::Exchange, "hunter2"));
    assert!(app.idle.watching(ews));
}

#[test]
fn an_exchange_account_its_server_turned_down_is_not_listened_for_until_the_owner_signs_in_again() {
    let (mut app, _imap, ews, host) = exchange_window();
    app.passwords.insert(ews, "hunter2".into());
    app.jmap_refused.insert(ews);
    app.idle_tick();
    assert!(host.lock().unwrap().asked.is_empty() && !app.idle.watching(ews));
    app.jmap_refused.remove(&ews);
    app.idle_tick();
    assert!(app.idle.watching(ews));
}

#[test]
fn news_from_an_exchange_server_queues_the_accounts_run_and_a_changed_server_or_password_is_a_new_watch() {
    let (mut app, _imap, ews, host) = exchange_window();
    app.passwords.insert(ews, "hunter2".into());
    app.idle_tick();
    let (tx, first) = {
        let host = host.lock().unwrap();
        (host.say[0].0.clone(), host.say[0].1.clone())
    };
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.iter().copied().collect::<Vec<_>>(), vec![(ews, true)]);
    // A light run (the Inbox and the folder on screen): new mail doesn't read every folder, the
    // calendar and the contacts again (#2594).
    assert!(app.session.driver.round.light_next.contains(&ews));
    // A changed password alone is a new watch, so is a changed server, and so is a changed certificate.
    app.passwords.insert(ews, "other".into());
    app.idle_tick();
    assert!(first.load(Ordering::Relaxed));
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    app.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().url = "https://mail2.corp.example/EWS/Exchange.asmx".into();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 3);
    app.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().trusted = "ab".repeat(32);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 4);
}

#[test]
fn an_exchange_watch_whose_password_is_turned_down_forgets_it_tells_the_owner_and_is_not_started_again() {
    let (mut app, _imap, ews, host) = exchange_window();
    app.passwords.insert(ews, "hunter2".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    // Forgotten, as after a turned-down run: Sign In Again is offered and nothing goes by itself.
    assert!(!app.passwords.contains_key(&ews) && app.ews_turned_down(ews));
    assert!(app.jmap_refused.contains(&ews) && !app.idle.watching(ews));
    assert_eq!(
        app.status_msg.as_ref().map(|(said, _)| said.as_str()),
        Some("The server turned down the sign-in for noor@corp.example: sign in again")
    );
    // Not after the ten minutes either: the same password would be turned down again.
    app.session.clock.now = Some(app.session.now() + 3600);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);

    // A password typed while the watch was ending is the owner's new one: kept, and listened with.
    let (mut app, _imap, ews, host) = exchange_window();
    app.passwords.insert(ews, "hunter2".into());
    app.idle_tick();
    app.passwords.insert(ews, "new-one".into());
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    assert_eq!(app.passwords.get(&ews).map(|s| s.as_str()), Some("new-one"));
    assert!(!app.jmap_refused.contains(&ews));
    // ...and a new watch went out with it, the old one being gone.
    assert!(app.idle.watching(ews));
    assert_eq!(host.lock().unwrap().asked.len(), 2);
}

// JMAP accounts, where the host listens to their event source (#1522).

const SESSION: &str = "https://jmap.example.org/jmap/session";

/// What the fake host of push was asked, and the ends of the channels its watches say things through.
#[derive(Default)]
struct PushHost {
    asked: Vec<(JmapMailRequest, String)>,
    say: Vec<(Sender<IdleNote>, Arc<AtomicBool>)>,
}

/// A window with one JMAP account and a host that listens to its event source.
fn jmap_window() -> (MailApp, Id, Arc<Mutex<PushHost>>) {
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = false;
    app.session.prefs.sync_minutes = 5;
    let account =
        app.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": SESSION, "bearer": true}})).unwrap()["id"]
            .as_u64()
            .unwrap();
    let host: Arc<Mutex<PushHost>> = Default::default();
    let note = host.clone();
    app.services.jmap_push = Some(Box::new(move |job: crate::jmap_mail::JmapJob| {
        let (tx, notes) = mpsc::channel();
        let mut host = note.lock().unwrap();
        host.asked.push((job.request, job.secret.to_string()));
        host.say.push((tx, job.cancel.clone()));
        IdleWatch { stop: job.cancel, notes }
    }));
    (app, account, host)
}

#[test]
fn a_jmap_account_with_its_secret_at_hand_is_listened_to_with_its_session_and_secret() {
    let (mut app, account, host) = jmap_window();
    // Nothing to sign in with: no watch.
    app.idle_tick();
    assert!(host.lock().unwrap().asked.is_empty() && !app.idle.watching(account));
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 1);
    let (request, secret) = &asked[0];
    assert_eq!((request.account, request.email.as_str(), request.session.as_str(), request.bearer), (account, "ada@example.org", SESSION, true));
    assert_eq!(secret, "token-typed");
    assert!(app.idle.watching(account));
}

#[test]
fn a_jmap_account_whose_host_holds_the_credential_is_listened_to_with_none() {
    let (mut app, account, host) = jmap_window();
    app.services.jmap_host_credentials = Some(Box::new(|_| true));
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1, "", "the host asks for it itself");
    assert!(app.idle.watching(account));
}

#[test]
fn news_on_the_event_source_queues_the_accounts_run_once_and_quietly() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    let tx = host.lock().unwrap().say[0].0.clone();
    tx.send(IdleNote::Arrived).unwrap();
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.iter().copied().collect::<Vec<_>>(), vec![(account, true)]);
}

#[test]
fn a_jmap_account_turned_down_or_changed_stops_its_watch() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    let first = host.lock().unwrap().say[0].1.clone();
    // Its server turned the secret down in a run: no watch until the owner asks.
    app.jmap_refused.insert(account);
    app.idle_tick();
    assert!(first.load(Ordering::Relaxed) && !app.idle.watching(account));
    app.jmap_refused.remove(&account);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    // Another session address: the watch stops, and the next one goes to the new one.
    let second = host.lock().unwrap().say[1].1.clone();
    app.session.mailbox.account_mut(account).unwrap().jmap.as_mut().unwrap().session = "https://jmap2.example.org/jmap/session".into();
    app.idle_tick();
    assert!(second.load(Ordering::Relaxed));
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[2].0.session, "https://jmap2.example.org/jmap/session");
    // A new secret is a new watch; Send/Receive turned off stops it.
    app.passwords.insert(account, "token-renewed".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 4);
    let fourth = host.lock().unwrap().say[3].1.clone();
    app.session.prefs.sync_minutes = 0;
    app.idle_tick();
    assert!(fourth.load(Ordering::Relaxed) && !app.idle.watching(account));
}

#[test]
fn without_a_host_that_listens_a_jmap_account_keeps_to_its_timer() {
    let (mut app, account, _host) = jmap_window();
    app.services.jmap_push = None;
    // An IDLE host alone listens to IMAP accounts only.
    app.services.idle = Some(Box::new(|_| {
        let (_tx, notes) = mpsc::channel();
        IdleWatch { stop: Arc::new(AtomicBool::new(false)), notes }
    }));
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    assert!(!app.idle.watching(account));
}

#[test]
fn an_event_source_the_server_lacks_leaves_the_jmap_account_alone_for_a_day() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    app.session.clock.now = Some(app.session.now() + 24 * 3600 + 1);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
}

#[test]
fn an_event_source_that_alone_turns_the_secret_down_leaves_the_timer_running_and_is_tried_a_day_later() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    // The watch's end when the session took the secret and its event source turned it down.
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    assert!(!app.jmap_refused.contains(&account), "the secret still reads the mail");
    assert!(!app.idle.watching(account));
    // The timer's Send/Receive still goes by itself (and a message opened is still fetched: neither
    // waits for the owner, as they do for an account in `jmap_refused`).
    assert!(app.can_sync_quietly(account));
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1, "not listened to again at once");
    app.session.clock.now = Some(app.session.now() + 24 * 3600 + 1);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2, "listened to again a day later");
    assert!(app.idle.watching(account));
}

#[test]
fn a_jmap_watch_whose_secret_is_turned_down_waits_for_the_owner_and_an_imap_one_until_a_run_is_let_in() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    assert!(app.jmap_refused.contains(&account) && !app.idle.watching(account));
    // Not after the ten minutes either: the same secret would be turned down again.
    app.session.clock.now = Some(app.session.now() + 3600);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    // The owner's Send/Receive asks for it and tries it again.
    app.jmap_refused.remove(&account);
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    // Turned down again: the owner's Send/Receive within the ten minutes, with the same secret,
    // has it listened to again at once; no timed wait is kept beside the owner's.
    host.lock().unwrap().say[1].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    assert!(app.jmap_refused.contains(&account) && !app.idle.watching(account));
    app.jmap_refused.remove(&account);
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 3);
    assert!(app.idle.watching(account));

    // So does one whose host holds the credential (its key has no secret in it).
    let (mut app, account, host) = jmap_window();
    app.services.jmap_host_credentials = Some(Box::new(|_| true));
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    app.jmap_refused.remove(&account);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);

    // An IMAP account is left alone until a run was let in (#2804).
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    assert!(!app.jmap_refused.contains(&account));
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    app.session.clock.now = Some(app.session.now() + 10 * 60 + 1);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    app.session.end_sign_in_wait(account, false);
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
}

/// A host that takes JMAP runs and never answers them: enough for the owner's Send/Receive to begin.
fn runs_taken(app: &mut MailApp) {
    app.services.jmap = Some(Box::new(|_| mpsc::channel().1));
}

const TURNED_DOWN: &str = "The server turned down the sign-in for ada@example.org: sign in again";

#[test]
fn a_jmap_watch_whose_secret_is_turned_down_forgets_it_and_asks_the_owner_as_a_turned_down_run_does() {
    let (mut app, account, host) = jmap_window();
    runs_taken(&mut app);
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    assert!(app.can_sync_quietly(account));
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    // The secret is forgotten, and the timer's Send/Receive no longer goes by itself.
    assert!(!app.passwords.contains_key(&account));
    assert!(app.jmap_refused.contains(&account) && !app.can_sync_quietly(account));
    // The owner is told, in the status bar and in the account's problems, as after a run.
    assert_eq!(app.status_msg.as_ref().map(|(said, _)| said.as_str()), Some(TURNED_DOWN));
    assert!(app.has_sync_problems());
    assert_eq!(app.account_problem_lines(account), vec![TURNED_DOWN.to_string()]);
    // A round by itself leaves the account out and asks nothing.
    app.auto_sync();
    app.auto_sync();
    assert!(app.dialog.is_none());
    // The owner's own Send/Receive asks for the secret again.
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["pending"], "password");
    assert_eq!(app.dialog.as_ref().map(|d| d.name()), Some("password"));
}

#[test]
fn a_jmap_watch_turned_down_whose_host_holds_the_credential_waits_for_the_owner_who_is_never_asked_for_it() {
    let (mut app, account, host) = jmap_window();
    runs_taken(&mut app);
    app.services.jmap_host_credentials = Some(Box::new(|_| true));
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    // As a run of such an account that was turned down: told, and nothing by itself until the owner asks.
    assert!(app.jmap_refused.contains(&account) && !app.can_sync_quietly(account));
    assert_eq!(app.account_problem_lines(account), vec![TURNED_DOWN.to_string()]);
    // The owner's Send/Receive goes with the host's own, and asks for nothing.
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["jmap"], true);
    assert!(app.dialog.is_none() && app.can_sync_quietly(account));
}

#[test]
fn a_jmap_watch_that_ends_otherwise_keeps_the_secret_and_tells_nobody() {
    for end in [IdleEnd::NoIdle, IdleEnd::TooOften, IdleEnd::Stopped] {
        let (mut app, account, host) = jmap_window();
        runs_taken(&mut app);
        app.passwords.insert(account, "token-typed".into());
        app.idle_tick();
        host.lock().unwrap().say[0].0.send(IdleNote::Ended(end)).unwrap();
        app.idle_tick();
        assert_eq!(app.passwords.get(&account).map(|s| s.as_str()), Some("token-typed"), "{end:?}");
        assert!(!app.jmap_refused.contains(&account) && app.can_sync_quietly(account), "{end:?}");
        assert!(app.status_msg.is_none() && !app.has_sync_problems(), "{end:?}");
        assert!(app.dialog.is_none(), "{end:?}");
    }
}

#[test]
fn a_jmap_account_changed_while_it_is_left_alone_is_listened_to_again_at_once() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    // Another server: the day's wait was for the old one.
    app.session.mailbox.account_mut(account).unwrap().jmap.as_mut().unwrap().session = "https://jmap2.example.org/jmap/session".into();
    app.idle_tick();
    let asked = host.lock().unwrap().asked.clone();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].0.session, "https://jmap2.example.org/jmap/session");
    // And another secret after the new one too said it has no event source.
    host.lock().unwrap().say[1].0.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 2);
    app.passwords.insert(account, "token-renewed".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 3);

    // An IMAP account keeps its wait, as before.
    let (mut app, account, host) = window();
    app.session.prefs.sync_minutes = 5;
    app.passwords.insert(account, "hunter2".into());
    app.idle_tick();
    host.lock().unwrap().say[0].0.send(IdleNote::Ended(IdleEnd::NoIdle)).unwrap();
    app.idle_tick();
    app.session.mailbox.account_mut(account).unwrap().incoming.as_mut().unwrap().host = "imap2.example.org".into();
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
}

#[test]
fn a_state_change_heard_while_the_catch_up_run_waits_queues_nothing_more() {
    let (mut app, account, host) = jmap_window();
    app.passwords.insert(account, "token-typed".into());
    app.idle_tick();
    let tx = host.lock().unwrap().say[0].0.clone();
    // The catch-up of the opening, then, a tick later, the server's first StateChange: the run that
    // waits reads it too.
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    tx.send(IdleNote::Arrived).unwrap();
    app.idle_tick();
    assert_eq!(app.session.driver.round.queue.iter().copied().collect::<Vec<_>>(), vec![(account, true)]);
}

/// #2804, second review: a server said no to the password without a code. The run keeps it and waits
/// longer and longer; the watch for new mail must not go on showing it every ten minutes.
#[test]
fn r2_the_watch_minds_the_wait_after_an_unclear_sign_in() {
    let (mut app, account, host) = window();
    app.session.clock.now = Some(1_791_993_600);
    app.session.prefs.sync_minutes = 5;
    app.services.sync = Some(Box::new(|_| mpsc::channel().1));
    app.passwords.insert(account, "changed since".into());
    app.idle_tick();
    assert_eq!(host.lock().unwrap().asked.len(), 1);
    // The server turns the watch's sign-in away, and every one after it, for six hours.
    host.lock().unwrap().say.last().unwrap().0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
    app.idle_tick();
    let (began, mut tried) = (app.session.now(), Vec::new());
    for minute in 1..=6 * 60 {
        app.session.clock.now = Some(began + minute * 60);
        app.idle_tick();
        // (What the round does of it: the clock's own round asks this before it starts an account.)
        if app.can_sync_quietly(account) {
            tried.push(minute);
            let no = mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true };
            app.session.note_sign_in_no(account, false, &no);
        }
    }
    assert_eq!(host.lock().unwrap().asked.len(), 1, "the watch signed in again");
    // A watch under way ends when a run is turned away meanwhile.
    app.session.end_sign_in_wait(account, false);
    app.idle_tick();
    assert!(app.idle.watching(account), "let in, it is watched again");
    app.session.note_sign_in_no(account, false, &mailcraft_model::sync::SignInNo { said: "LOGIN failed.".into(), ask: true });
    app.idle_tick();
    assert!(!app.idle.watching(account));
    // (The first at once: a no to the watch says nothing of a run.)
    assert_eq!(tried, [1, 6, 16, 36, 76, 156, 316], "longer and longer");
}

/// Third review: a server that allows one connection says no to the watch alone, and lets every
/// Send/Receive in. How long do rounds and what the owner sends stand still for the watch's sake?
#[test]
fn r3_a_server_that_only_refuses_the_watch_does_not_hold_up_send_and_receive() {
    let (mut app, account, host) = window();
    app.session.clock.now = Some(1_791_993_600);
    app.session.prefs.sync_minutes = 5;
    app.services.sync = Some(Box::new(|_| mpsc::channel().1));
    app.passwords.insert(account, "good".into());
    let (began, mut held) = (app.session.now(), 0);
    for minute in 0..6 * 60 {
        app.session.clock.now = Some(began + minute * 60);
        app.idle_tick();
        let asked = host.lock().unwrap().asked.len();
        if app.idle.watching(account) {
            host.lock().unwrap().say.last().unwrap().0.send(IdleNote::Ended(IdleEnd::Refused)).unwrap();
            app.idle_tick();
        }
        if app.can_sync_quietly(account) {
            // The round goes, and the server lets it in.
            app.session.end_sign_in_wait(account, false);
        } else {
            held += 1;
        }
        let _ = asked;
    }
    assert!(held == 0, "{held} of 360 minutes nothing was sent or received, {} watches", host.lock().unwrap().asked.len());
}
