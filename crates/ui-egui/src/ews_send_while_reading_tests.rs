// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message put in the Outbox of an Exchange server account while its long read is under way
//! doesn't wait for the read to end: the next look at the run calls it off, and the run made again
//! sends it first. That holds after the run has already taken up (or sent) what waited when it
//! began, which used to keep the line too high for one more message to cross it. The line comes
//! down by what each piece took, not to what waits after it, so that what the owner did before the
//! piece came still counts. The host is a fake that keeps each job; every address is invented.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::sync::{
    EwsFolderDeltas, EwsMailRequest, EwsMailResult, EwsMessagePage, GraphFolder, GraphMessage, MessageChange, MessageChangeDone, MessageOutcome,
    SendDone, SendOutcome, ServerMessage,
};
use mailcraft_model::{Address, FolderKind, Id};
use serde_json::json;

use crate::{MailApp, Services};

const EMAIL: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// A job the fake host was given: its request, its Cancel, and the way to answer it.
struct Job {
    request: EwsMailRequest,
    cancel: Arc<AtomicBool>,
    tx: Sender<EwsMailResult>,
}

type Jobs = Arc<Mutex<Vec<Job>>>;

fn piece(account: Id) -> EwsMailResult {
    piece_of(account, EMAIL)
}

fn piece_of(account: Id, email: &str) -> EwsMailResult {
    EwsMailResult { account, email: email.into(), url: URL.into(), partial: true, ..Default::default() }
}

/// A window with an Exchange server account whose Inbox, Deleted Items and two messages in the
/// Inbox are the server's, a password in memory, Send/Receive by itself on, and a host that keeps
/// each job. The account and its first message.
fn window() -> (MailApp, Id, Id, Jobs) {
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = false;
    app.session.prefs.sync_minutes = 0;
    app.session.driver.set_auto_sync(true);
    let (account, message) = exchange_account(&mut app, EMAIL, "M1");
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.ews = Some(Box::new(move |job: crate::ews_mail::EwsJob| -> Receiver<EwsMailResult> {
        let (tx, rx) = channel();
        kept.lock().unwrap().push(Job { request: job.request, cancel: job.cancel, tx });
        rx
    }));
    (app, account, message, jobs)
}

/// An Exchange server account at `email` whose Inbox, Deleted Items and two messages in the Inbox
/// (`server_id` and `server_id`-2 on the server) are the server's, with a password in memory: the
/// account and the first message.
fn exchange_account(app: &mut MailApp, email: &str, server_id: &str) -> (Id, Id) {
    let added = app.execute("account.add", json!({"email": email, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let folders = vec![folder("F1", "Inbox", FolderKind::Inbox), folder("F2", "Deleted Items", FolderKind::Deleted)];
    let deltas = EwsFolderDeltas { changed: folders, afresh: true, ..Default::default() };
    apply_ews_mail(&mut app.session, EwsMailResult { folders: Some(deltas), hierarchy: "H1".into(), ..piece_of(account, email) }).unwrap();
    let mail = |id: String| GraphMessage {
        server: ServerMessage { id: id.clone(), size: 1_200, change_key: "CK1".into(), ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: "Plan".into(),
        from: Address::new("Zoe Park", "zoe@example.org"),
        to: vec![Address::new("Ada", email)],
        sent: 1_699_999_940,
        received: 1_700_000_000,
        ..Default::default()
    };
    let messages = vec![mail(server_id.to_string()), mail(format!("{server_id}-2"))];
    let page = EwsMessagePage { folder: "F1".into(), messages, afresh: true, last: true, state: "S1".into(), ..Default::default() };
    apply_ews_mail(&mut app.session, EwsMailResult { pages: vec![page], ..piece_of(account, email) }).unwrap();
    apply_ews_mail(&mut app.session, EwsMailResult { whole: true, partial: false, ..piece_of(account, email) }).unwrap();
    app.passwords.insert(account, "an invented password".into());
    (account, by_server_id(app, server_id))
}

/// The message whose id on the server is `id`.
fn by_server_id(app: &MailApp, id: &str) -> Id {
    app.session.mailbox.messages.values().find(|m| m.server.as_ref().is_some_and(|s| s.id == id)).map(|m| m.id).unwrap()
}

/// What the server answers for a change of a message it made.
fn done(change: MessageChange) -> MessageChangeDone {
    MessageChangeDone {
        change,
        outcome: MessageOutcome::Done { categories: None, flag: None, folder: String::new(), id: String::new() },
        there: None,
    }
}

/// What the run's job `at` was asked to take up of the messages' changes.
fn changes_of(jobs: &Jobs, at: usize) -> Vec<MessageChange> {
    jobs.lock().unwrap()[at].request.messages.clone()
}

/// The owner writes a message from `account` and presses Send: its id, in the Outbox.
fn sent_now(app: &mut MailApp, account: Id) -> Id {
    app.execute("mail.new", json!({"account": account, "to": "bo@example.org", "subject": "Re: Plan"})).unwrap();
    app.execute("compose.send", json!({})).unwrap()["id"].as_u64().unwrap()
}

/// The look at the run under way for what the owner did meanwhile, due now.
fn look(app: &mut MailApp) {
    app.session.driver.round.push_checked = 0.0;
    app.auto_sync();
}

/// A run that began with a change waiting takes it up; a message the owner sends after that, while
/// the run goes on reading, calls the run off at the next look, and the run made again sends it.
#[test]
fn a_message_sent_after_the_run_took_up_what_waited_calls_the_read_off_and_goes_first() {
    let (mut app, account, message, jobs) = window();
    // Something waits when the run begins: the owner read the message here.
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    assert_eq!(app.waiting_to_go(account), 1);
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    let change = {
        let jobs = jobs.lock().unwrap();
        let [job] = jobs.as_slice() else { panic!("one run") };
        assert!(job.request.sends.is_empty());
        let [change] = job.request.messages.as_slice() else { panic!("the read mark goes up") };
        change.clone()
    };
    // The server takes the read mark; the run goes on reading the folders.
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { messages: vec![done(change)], ..piece(account) }).unwrap();
    app.poll_sync();
    assert!(app.syncing());
    assert_eq!(app.waiting_to_go(account), 0, "the read mark went up");
    // The owner sends a reply while the read goes on, before the next look at the run.
    let reply = sent_now(&mut app, account);
    assert_eq!(app.waiting_to_go(account), 1);
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "the read is called off for the message to go first");
    assert_eq!(app.session.sync_status, "Sending your changes…");
    // The run ends where it was, and the account's run made again sends the reply before it reads.
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { partial: false, stopped: true, ..piece(account) }).unwrap();
    app.poll_sync();
    app.auto_sync();
    let jobs = jobs.lock().unwrap();
    let [_, again] = jobs.as_slice() else { panic!("the run is made again") };
    assert_eq!(again.request.sends.iter().map(|up| up.message).collect::<Vec<_>>(), [reply]);
    assert!(!again.request.push_only, "and reads on after it");
}

/// A run that began with nothing waiting is called off by a message sent meanwhile, as before.
#[test]
fn a_message_sent_while_a_run_that_began_with_nothing_waiting_reads_calls_it_off() {
    let (mut app, account, _, jobs) = window();
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    sent_now(&mut app, account);
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed));
}

/// What the run didn't take up (it stopped after the first of two changes, say) still waits, and
/// is no change of the owner's: it calls nothing off, so the read is not called off again and again
/// for it. A change the owner makes after that still does.
#[test]
fn what_the_run_left_waiting_calls_nothing_off_and_a_change_after_it_still_does() {
    let (mut app, account, message, jobs) = window();
    let other = by_server_id(&app, "M1-2");
    app.execute("mail.markRead", json!({"ids": [message, other]})).unwrap();
    assert_eq!(app.waiting_to_go(account), 2);
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    let changes = changes_of(&jobs, 0);
    assert_eq!(changes.len(), 2, "both read marks go up");
    // The server took the first; the second was never answered (worked out again next run).
    let first = changes.into_iter().next().unwrap();
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { messages: vec![done(first)], ..piece(account) }).unwrap();
    app.poll_sync();
    assert_eq!(app.waiting_to_go(account), 1, "the one not taken up still waits");
    look(&mut app);
    assert!(!jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "nothing new waits");
    sent_now(&mut app, account);
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "a message sent after it calls the read off");
}

/// A change the owner makes after the run began but before its piece saying what went up comes,
/// with no look between, still calls the run off: the line comes down by what the piece took, not
/// to what waits after it (which would count the owner's change in).
#[test]
fn a_change_made_before_the_runs_piece_came_still_calls_the_read_off() {
    let (mut app, account, message, jobs) = window();
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    let [change]: [MessageChange; 1] = changes_of(&jobs, 0).try_into().unwrap();
    // The owner sends a message before the server's answer is taken in.
    sent_now(&mut app, account);
    assert_eq!(app.waiting_to_go(account), 2);
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { messages: vec![done(change)], ..piece(account) }).unwrap();
    app.poll_sync();
    assert_eq!(app.waiting_to_go(account), 1, "the read mark went up; the message waits");
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "the message calls the read off");
}

/// A run that began with a message in the Outbox sends it; a reply the owner sends after that, while
/// the run reads, calls the read off, and the run made again sends the reply.
#[test]
fn a_reply_sent_after_the_run_sent_the_outbox_calls_the_read_off_and_goes_first() {
    let (mut app, account, _, jobs) = window();
    let first = sent_now(&mut app, account);
    assert_eq!(app.waiting_to_go(account), 1);
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    assert_eq!(jobs.lock().unwrap()[0].request.sends.iter().map(|up| up.message).collect::<Vec<_>>(), [first]);
    let sent = vec![SendDone {
        message: first,
        outcome: SendOutcome::Sent,
        draft: None,
        draft_left: String::new(),
        blind_sent: Vec::new(),
        filed_as: String::new(),
    }];
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { sent, ..piece(account) }).unwrap();
    app.poll_sync();
    assert!(app.syncing());
    let outbox = app.session.mailbox.folder_of_kind(account, FolderKind::Outbox);
    assert!(app.session.mailbox.message(first).is_none_or(|m| Some(m.folder) != outbox), "the first message left the Outbox");
    assert_eq!(app.waiting_to_go(account), 0, "the first message went");
    let reply = sent_now(&mut app, account);
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "the read is called off for the reply to go first");
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { partial: false, stopped: true, ..piece(account) }).unwrap();
    app.poll_sync();
    app.auto_sync();
    let jobs = jobs.lock().unwrap();
    let [_, again] = jobs.as_slice() else { panic!("the run is made again") };
    assert_eq!(again.request.sends.iter().map(|up| up.message).collect::<Vec<_>>(), [reply]);
}

/// The same for an account read beside the first run (a round of several Exchange server
/// accounts): a message sent right after its run took up what waited when it began calls that run
/// off at the next look, not only once a later look has brought its line down.
#[test]
fn a_message_sent_right_after_a_run_beside_the_first_took_up_what_waited_calls_it_off() {
    let (mut app, first, _, jobs) = window();
    let (second, message) = exchange_account(&mut app, "bo@example.org", "M2");
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    assert_eq!(app.execute("ui.sync", json!({})).unwrap()["started"], true);
    app.auto_sync();
    assert!(app.ews_extra_for(second), "the second account is read beside the first");
    let at = jobs.lock().unwrap().iter().position(|job| job.request.account == second).unwrap();
    let change = changes_of(&jobs, at).into_iter().next().unwrap();
    jobs.lock().unwrap()[at].tx.send(EwsMailResult { messages: vec![done(change)], ..piece_of(second, "bo@example.org") }).unwrap();
    app.poll_sync();
    assert_eq!(app.waiting_to_go(second), 0, "the read mark went up");
    sent_now(&mut app, second);
    app.ews_extra_checked = 0.0;
    look(&mut app);
    assert!(jobs.lock().unwrap()[at].cancel.load(Ordering::Relaxed), "its run is called off for the message to go first");
    assert!(app.waiting_to_go(first) == 0 && !jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "the first account's read goes on");
}

/// A message the owner sent for later falls due while the run's piece saying what went up is taken
/// in. What waits is counted before and after that piece at one time: counted after at the later
/// time, the message would seem to stand for the change the piece took, the line would stay up, and
/// the message would wait for the whole read. Counted at one time, the piece took the change, the
/// line comes down, and the message, due by the next look, calls the read off and goes first. (The
/// extra runs beside the first take their pieces in the same way, [`MailApp::take_counted`].)
#[test]
fn a_message_falling_due_while_a_piece_is_taken_in_is_not_counted_as_what_the_piece_took() {
    const T: i64 = 1_700_000_100;
    let (mut app, account, message, jobs) = window();
    app.session.clock.now = Some(T);
    app.execute("mail.new", json!({"account": account, "to": "bo@example.org", "subject": "Later"})).unwrap();
    let later = app.execute("compose.sendLater", json!({"at": T + 120})).unwrap()["id"].as_u64().unwrap();
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    assert_eq!(app.waiting_to_go(account), 1, "the read mark waits; the message not yet");
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    assert!(jobs.lock().unwrap()[0].request.sends.is_empty(), "not before its time");
    let [change]: [MessageChange; 1] = changes_of(&jobs, 0).try_into().unwrap();
    // The server took the read mark; the message's time comes while that is taken in.
    let answer = EwsMailResult { messages: vec![done(change)], ..piece(account) };
    let (applied, took) = app.take_counted(account, answer, |s, p| {
        let applied = apply_ews_mail(s, p);
        s.clock.now = Some(T + 180);
        applied
    });
    applied.unwrap();
    assert_eq!(took, 1, "the piece took the read mark");
    app.run_line_down(account, took);
    assert_eq!(app.waiting_to_go(account), 1, "the message is due");
    look(&mut app);
    assert!(jobs.lock().unwrap()[0].cancel.load(Ordering::Relaxed), "the read is called off for the message to go first");
    jobs.lock().unwrap()[0].tx.send(EwsMailResult { partial: false, stopped: true, ..piece(account) }).unwrap();
    app.poll_sync();
    app.auto_sync();
    let jobs = jobs.lock().unwrap();
    let [_, again] = jobs.as_slice() else { panic!("the run is made again") };
    assert_eq!(again.request.sends.iter().map(|up| up.message).collect::<Vec<_>>(), [later]);
}

/// The last piece of the job `at`: the run is over, and says nothing of what it was to take up.
fn ends(app: &mut MailApp, account: Id, jobs: &Jobs, at: usize) {
    jobs.lock().unwrap()[at].tx.send(EwsMailResult { partial: false, whole: true, ..piece(account) }).unwrap();
    app.poll_sync();
    assert!(!app.syncing() && app.ews_extra.is_empty());
}

/// What the owner does while a run is under way that ends before the next look at it goes with a
/// run at the next look (#3543). It used to wait five minutes, as what a server turned down does;
/// what a run leaves undone still waits that long.
#[test]
fn what_is_done_just_before_a_run_ends_goes_at_the_next_look() {
    for what in ["a message", "a read mark"] {
        let (mut app, account, message, jobs) = window();
        assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
        if what == "a message" {
            sent_now(&mut app, account);
        } else {
            app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
        }
        ends(&mut app, account, &jobs, 0);
        look(&mut app);
        app.auto_sync();
        let went = jobs.lock().unwrap().get(1).map(|job| (job.request.sends.len(), job.request.messages.len()));
        assert_eq!(went, Some(if what == "a message" { (1, 0) } else { (0, 1) }), "{what}");
        // The server says nothing of it: that isn't asked again at every look.
        ends(&mut app, account, &jobs, 1);
        assert_eq!(app.waiting_to_go(account), 1);
        for _ in 0..3 {
            look(&mut app);
            app.auto_sync();
        }
        assert_eq!(jobs.lock().unwrap().len(), 2, "{what}: what a run left undone waits");
        // Another thing done while the next run is under way goes soon, beside what still waits.
        assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
        app.execute("mail.flag", json!({"ids": [by_server_id(&app, "M1-2")]})).unwrap();
        ends(&mut app, account, &jobs, 2);
        look(&mut app);
        app.auto_sync();
        assert_eq!(jobs.lock().unwrap().len(), 4, "{what}: a newer change");
    }
}

/// A run the owner stopped isn't followed by another for what was done while it ran.
#[test]
fn what_is_done_during_a_run_the_owner_stops_starts_none_after_it() {
    let (mut app, account, message, jobs) = window();
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    app.execute("ui.cancelSync", json!({})).unwrap();
    ends(&mut app, account, &jobs, 0);
    for _ in 0..3 {
        look(&mut app);
        app.auto_sync();
    }
    assert_eq!((jobs.lock().unwrap().len(), app.waiting_to_go(account)), (1, 1));
}

/// A run whose thread ended early is over as any other (#3543 review): what it was to take isn't
/// tried again at every look, and what was done during it goes at the next.
#[test]
fn a_run_that_breaks_off_isnt_followed_by_one_at_every_look() {
    let (mut app, account, message, jobs) = window();
    assert_eq!(app.execute("ui.sync", json!({"account": account})).unwrap()["started"], true);
    app.execute("mail.markRead", json!({"ids": [message]})).unwrap();
    for follows in [1, 0] {
        jobs.lock().unwrap().clear();
        app.poll_sync();
        assert!(!app.syncing());
        assert_eq!(app.waiting_to_go(account), 1);
        for _ in 0..3 {
            look(&mut app);
            app.auto_sync();
        }
        assert_eq!(jobs.lock().unwrap().len(), follows);
    }
}
