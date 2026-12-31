// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What was done to an Exchange server account goes up beside a long read of another account's
//! mail, not after it: a message deleted in one account while another's mail is coming down is
//! told to its server at once, by a run that only takes things up; the account that is being read
//! is not touched by it (its own run goes up first, as before).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, EwsMessagePage, GraphFolder, GraphMessage, ServerMessage};
use mailcraft_model::{Address, FolderKind};
use serde_json::json;

use crate::{MailApp, Services};

const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// Which runs the host was handed (account, whether it only goes up), and the end each answers through.
pub(crate) type Jobs = Arc<Mutex<Vec<(u64, bool)>>>;
pub(crate) type Pipes = Arc<Mutex<HashMap<u64, mpsc::Sender<EwsMailResult>>>>;

pub(crate) fn app() -> (MailApp, Jobs, Pipes) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let (jobs, pipes): (Jobs, Pipes) = Default::default();
    let (seen, feed) = (jobs.clone(), pipes.clone());
    a.services.ews = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        seen.lock().unwrap().push((job.request.account, job.request.push_only));
        feed.lock().unwrap().insert(job.request.account, tx);
        rx
    }));
    (a, jobs, pipes)
}

pub(crate) fn piece(account: u64, email: &str) -> EwsMailResult {
    EwsMailResult { account, email: email.into(), url: URL.into(), partial: true, ..Default::default() }
}

/// An Exchange server account whose folders and one message in its Inbox are the server's.
pub(crate) fn account(a: &mut MailApp, email: &str, message: &str) -> u64 {
    let added = a.execute("account.add", json!({"email": email, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let id = added["id"].as_u64().unwrap();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let folders = vec![folder("F1", "Inbox", FolderKind::Inbox), folder("F2", "Deleted Items", FolderKind::Deleted)];
    let deltas = EwsFolderDeltas { changed: folders, afresh: true, ..Default::default() };
    apply_ews_mail(&mut a.session, EwsMailResult { folders: Some(deltas), hierarchy: "H1".into(), ..piece(id, email) }).unwrap();
    let mail = GraphMessage {
        server: ServerMessage { id: message.into(), size: 1_200, change_key: "CK1".into(), ..Default::default() },
        message_id: format!("{message}@example.org"),
        subject: "Plan".into(),
        from: Address::new("Zoe Park", "zoe@example.org"),
        to: vec![Address::new("Ada", email)],
        sent: 1_699_999_940,
        received: 1_700_000_000,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F1".into(), messages: vec![mail], afresh: true, last: true, state: "S1".into(), ..Default::default() };
    apply_ews_mail(&mut a.session, EwsMailResult { pages: vec![page], ..piece(id, email) }).unwrap();
    apply_ews_mail(&mut a.session, EwsMailResult { whole: true, partial: false, ..piece(id, email) }).unwrap();
    a.passwords.insert(id, "invented-password".into());
    id
}

/// The message of `account` deleted here: the server hasn't been told.
fn delete_one(a: &mut MailApp, account: u64) {
    let id = a.session.mailbox.messages.values().find(|m| m.account == account).map(|m| m.id).unwrap();
    a.execute("mail.delete", json!({"id": id})).unwrap();
    assert!(a.waiting_to_go(account) > 0, "the deletion waits to go up");
}

#[test]
fn a_message_deleted_in_one_account_goes_up_while_another_is_read() {
    let (mut a, jobs, pipes) = app();
    let reading = account(&mut a, "ada@example.org", "M1");
    let other = account(&mut a, "bo@example.org", "M2");
    // The first account's mail is coming down: its run is under way, and goes on.
    assert_eq!(a.execute("ui.sync", json!({"account": reading, "password": "invented-password"})).unwrap()["started"], true);
    delete_one(&mut a, other);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(reading, false), (other, true)], "a run of its own goes up for the other account");
    assert!(a.syncing(), "the read goes on");

    // What the server answers is taken in, and the run ends without touching the read.
    pipes.lock().unwrap()[&other].send(EwsMailResult { partial: false, ..piece(other, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.ews_extra.is_empty() && a.syncing(), "the push is over and the read goes on");
}

#[test]
fn the_account_being_read_is_not_given_a_second_run() {
    let (mut a, jobs, _) = app();
    let reading = account(&mut a, "ada@example.org", "M1");
    assert_eq!(a.execute("ui.sync", json!({"account": reading, "password": "invented-password"})).unwrap()["started"], true);
    delete_one(&mut a, reading);
    a.auto_sync();
    assert_eq!(jobs.lock().unwrap().len(), 1, "its own run is called off to go up first, not shared");
    assert!(a.ews_extra.is_empty());
}

#[test]
fn a_change_goes_up_by_itself_while_nothing_is_read() {
    let (mut a, jobs, _) = app();
    let other = account(&mut a, "bo@example.org", "M2");
    delete_one(&mut a, other);
    // Nobody is reading: the round's own look takes it up in a run that only goes up. Read whole,
    // every folder and the calendar and contacts after them would be read again for one change made
    // here, and a run would follow each message filed (#2594). (The first look puts it in line,
    // the next starts it.)
    a.auto_sync();
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(other, true)], "the change goes up, and nothing is read");
    assert!(a.ews_extra.is_empty(), "the round's own run, not one beside it");
}

/// What a run was asked to read: whether it only goes up, whether it is light (the Inbox and the
/// folder on screen), and whether it reads the calendar and contacts.
type Asked = Arc<Mutex<Vec<(bool, bool, bool)>>>;

fn app_asked() -> (MailApp, Asked) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let asked: Asked = Default::default();
    let seen = asked.clone();
    a.services.ews = Some(Box::new(move |job| {
        let light = matches!(job.request.scope, mailcraft_model::sync::EwsScope::Light { .. });
        seen.lock().unwrap().push((job.request.push_only, light, job.request.directory.is_some()));
        mpsc::channel().1
    }));
    (a, asked)
}

#[test]
fn news_from_the_server_is_read_in_a_light_run_and_the_round_reads_everything() {
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    // The server said there is new mail ([`crate::idle_watch`]): the Inbox and the folder on
    // screen are read, not every folder, the calendar and the contacts.
    a.session.driver.round.queue.push_back((ews, true));
    a.session.driver.round.light_next.insert(ews);
    a.auto_sync();
    assert_eq!(*asked.lock().unwrap(), [(false, true, false)]);
    assert!(a.session.driver.round.light_next.is_empty());
    // The owner's Send/Receive reads everything, the calendar and contacts too.
    a.sync_rx = None;
    a.session.driver.round.light_next.insert(ews);
    assert_eq!(a.execute("ui.sync", json!({"account": ews})).unwrap()["started"], true);
    assert_eq!(asked.lock().unwrap().last(), Some(&(false, false, true)));
}

/// A run that read less than every folder says nothing of the folders it didn't read: what File >
/// Info said of them stays as the last whole run left it (#3027 review).
#[test]
fn a_light_run_leaves_what_was_said_of_folders_it_didnt_read() {
    let (mut a, jobs, pipes) = app();
    let ews = account(&mut a, "noor@example.org", "M1");
    a.ews_unreadable.insert(ews, vec!["Projects".into()]);
    a.session.driver.round.queue.push_back((ews, true));
    a.session.driver.round.light_next.insert(ews);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(ews, false)]);
    pipes.lock().unwrap()[&ews].send(EwsMailResult { partial: false, ..piece(ews, "noor@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.syncing(), "the run is over");
    assert_eq!(a.ews_unreadable.get(&ews), Some(&vec!["Projects".to_string()]));
    // A whole run, which read every folder, says it afresh.
    assert_eq!(a.execute("ui.sync", json!({"account": ews})).unwrap()["started"], true);
    pipes.lock().unwrap()[&ews].send(EwsMailResult { partial: false, ..piece(ews, "noor@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.ews_unreadable.contains_key(&ews));
}

/// An account the server's news marked for a light run (or a change here for one that only goes
/// up) isn't read whole beside another: it waits for the round's own run, which reads it as
/// marked. One the owner asked for is read whole there, and the mark goes with it (#3027 review).
#[test]
fn a_marked_account_waits_for_the_rounds_own_run() {
    let (mut a, jobs, _) = app();
    let first = account(&mut a, "ada@example.org", "M1");
    let second = account(&mut a, "bo@example.org", "M2");
    assert_eq!(a.execute("ui.sync", json!({"account": first, "password": "invented-password"})).unwrap()["started"], true);
    for light in [true, false] {
        let round = &mut a.session.driver.round;
        if light {
            round.light_next.insert(second)
        } else {
            round.push_only_next.insert(second)
        };
        round.queue.push_back((second, true));
        a.auto_sync();
        assert_eq!(*jobs.lock().unwrap(), [(first, false)], "nothing beside the first");
        assert!(a.ews_extra.is_empty());
        a.session.driver.round.queue.clear();
        a.session.driver.round.light_next.clear();
        a.session.driver.round.push_only_next.clear();
    }
    // Asked for by the owner: read whole beside the first, and marked no more.
    a.session.driver.round.light_next.insert(second);
    a.session.driver.round.push_only_next.insert(second);
    a.session.driver.round.queue.push_back((second, false));
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(first, false), (second, false)]);
    assert!(!a.session.driver.round.light_next.contains(&second) && !a.session.driver.round.push_only_next.contains(&second));
}

/// The round's accounts are sent and received together, three at most, not one after another.
#[test]
fn the_accounts_of_a_round_are_read_together_three_at_most() {
    let (mut a, jobs, pipes) = app();
    let ids: Vec<u64> =
        ["ada", "bo", "cy", "di"].iter().enumerate().map(|(n, who)| account(&mut a, &format!("{who}@example.org"), &format!("M{n}"))).collect();
    // The owner asks for a Send/Receive of all of them: the first goes at once, the rest wait their turn.
    assert_eq!(a.execute("ui.sync", json!({})).unwrap()["started"], true);
    assert_eq!(jobs.lock().unwrap().len(), 1, "one run under way");
    a.auto_sync();
    a.auto_sync();
    let started: Vec<(u64, bool)> = jobs.lock().unwrap().clone();
    assert_eq!(started, [(ids[0], false), (ids[1], false), (ids[2], false)], "three together, in the round's order");
    assert!(a.session.driver.round.queue.iter().any(|(account, _)| *account == ids[3]), "the fourth waits its turn");
    // One ends: the next in line goes, beside the two that go on.
    pipes.lock().unwrap()[&ids[1]].send(EwsMailResult { partial: false, ..piece(ids[1], "bo@example.org") }).unwrap();
    a.poll_sync();
    a.auto_sync();
    assert_eq!(jobs.lock().unwrap().len(), 4, "the fourth goes when one of them ends");
}

/// Two accounts of a round, the second read beside the first.
pub(crate) fn two_together() -> (MailApp, Jobs, Pipes, u64, u64) {
    let (mut a, jobs, pipes) = app();
    let first = account(&mut a, "ada@example.org", "M1");
    let second = account(&mut a, "bo@example.org", "M2");
    assert_eq!(a.execute("ui.sync", json!({})).unwrap()["started"], true);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(first, false), (second, false)]);
    (a, jobs, pipes, first, second)
}

/// What the owner does to an account read beside the first calls its run off, which goes up first.
#[test]
fn a_run_beside_the_first_is_called_off_for_what_the_owner_did_and_made_again() {
    let (mut a, _, pipes, _, second) = two_together();
    delete_one(&mut a, second);
    a.ews_extra_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().all(|run| run.is_cancelled()), "its run is told to stop at the next safe place");
    // It ends as a run called off does, and the account's turn comes again, first in line.
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, stopped: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.ews_extra.is_empty());
    assert_eq!(a.session.driver.round.queue.front().map(|(account, _)| *account), Some(second));
}

/// A password the server turned down is forgotten at the end of the run, as the first run's is.
#[test]
fn a_run_beside_the_first_whose_password_is_turned_down_forgets_it() {
    let (mut a, _, pipes, first, second) = two_together();
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, auth_refused: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.passwords.contains_key(&second), "the next Send/Receive asks for it again");
    assert!(a.passwords.contains_key(&first), "the other account is not touched");
}

/// Whether an account has to be signed in again (#1556) is said by a run beside the first as by
/// the first: turned down, its account is marked and its password goes, even when the run then
/// stops without its last piece; let in, the mark goes. A piece for the address the account had
/// before (it was edited meanwhile) says neither.
#[test]
fn a_run_beside_the_first_says_whether_its_account_has_to_be_signed_in_again() {
    let needed = |a: &MailApp, id: u64| a.session.mailbox.account(id).unwrap().sign_in_needed;
    // Turned down, and its thread ends before the last piece.
    let (mut a, _, pipes, first, second) = two_together();
    pipes.lock().unwrap()[&second].send(EwsMailResult { auth_refused: true, ..piece(second, "bo@example.org") }).unwrap();
    pipes.lock().unwrap().remove(&second);
    a.poll_sync();
    assert!(a.ews_extra.is_empty());
    assert!(needed(&a, second) && !needed(&a, first), "that account alone");
    assert!(!a.passwords.contains_key(&second), "the next Send/Receive asks for it again");
    // For the address it had before: no mark, and none taken away. Its own answer takes it away.
    let (mut a, _, pipes, _, second) = two_together();
    let before = |piece: EwsMailResult| EwsMailResult { email: "before@example.org".into(), ..piece };
    pipes.lock().unwrap()[&second].send(before(EwsMailResult { auth_refused: true, ..piece(second, "bo@example.org") })).unwrap();
    a.poll_sync();
    assert!(!needed(&a, second));
    a.note_sign_in_needed(second, true);
    let answer = || EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..piece(second, "bo@example.org") };
    pipes.lock().unwrap()[&second].send(before(answer())).unwrap();
    a.poll_sync();
    assert!(needed(&a, second));
    pipes.lock().unwrap()[&second].send(answer()).unwrap();
    a.poll_sync();
    assert!(!needed(&a, second));
    // Nor by a run that began with another trusted certificate.
    a.note_sign_in_needed(second, true);
    a.session.mailbox.account_mut(second).unwrap().ews.as_mut().unwrap().trusted = "ab".repeat(32);
    pipes.lock().unwrap()[&second].send(answer()).unwrap();
    a.poll_sync();
    assert!(needed(&a, second));
}

/// A new password given while the run beside the first went with the one before: the refusal is the
/// old one's, so the account isn't marked nor held back (#1556 review).
#[test]
fn a_run_beside_the_first_turned_down_for_the_password_before_marks_nothing() {
    let (mut a, _, pipes, _, second) = two_together();
    a.adopt_password(second, "a newer password".into());
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, auth_refused: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert_eq!(a.passwords.get(&second).map(|p| p.as_str()), Some("a newer password"));
    assert!(!a.session.mailbox.account(second).unwrap().sign_in_needed && a.can_sync_quietly(second));
}

/// A run whose thread ends early is over: nothing more comes, and it isn't started again at once.
#[test]
fn a_run_beside_the_first_that_ends_without_its_last_piece_is_let_go_of() {
    let (mut a, jobs, pipes, _, second) = two_together();
    pipes.lock().unwrap().remove(&second);
    a.poll_sync();
    assert!(a.ews_extra.is_empty());
    assert_eq!(jobs.lock().unwrap().len(), 2, "not started again by the look for what waits to go");
}

/// The reads are over and a run that only goes up is all that is left: Stop still reaches it.
#[test]
fn stop_reaches_a_run_that_only_goes_up_when_the_reads_are_over() {
    let (mut a, _, pipes) = app();
    let reading = account(&mut a, "ada@example.org", "M1");
    let other = account(&mut a, "bo@example.org", "M2");
    assert_eq!(a.execute("ui.sync", json!({"account": reading, "password": "invented-password"})).unwrap()["started"], true);
    delete_one(&mut a, other);
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.push_only), "a run of its own goes up");
    // The read ends first: nothing is read now, and the upload goes on.
    pipes.lock().unwrap()[&reading].send(EwsMailResult { partial: false, ..piece(reading, "ada@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.syncing() && !a.ews_extra.is_empty(), "only the upload is left");
    // What the window shows Stop by: the status bar's Cancel, Cancel All in the ribbon and the panel's Stop.
    assert!(a.stoppable(), "Stop is shown while the upload goes on");
    assert!(a.enabled("sync.cancel"), "Cancel All is on");
    a.execute("ui.cancelSync", json!({})).expect("Stop is for the upload too");
    assert!(a.ews_extra.iter().all(|run| run.is_cancelled()), "and it is told to stop");
}

/// The system's store, in memory.
#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>);

impl crate::SecretStore for Store {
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

/// The password an account read beside the first went with is kept once its server takes it, as the
/// first run's is: otherwise a second account would be asked for it again after every restart.
#[test]
fn the_password_of_a_run_beside_the_first_is_kept_once_the_server_takes_it() {
    let (mut a, _, pipes, _, second) = two_together();
    let store = Store::default();
    a.services.secrets = Some(Arc::new(store.clone()));
    a.ui.remember_sign_in = true;
    assert!(store.0.lock().unwrap().is_empty());
    let answer = EwsMailResult { folders: Some(EwsFolderDeltas::default()), ..piece(second, "bo@example.org") };
    pipes.lock().unwrap()[&second].send(answer).unwrap();
    a.poll_sync();
    let kept: Vec<String> = store.0.lock().unwrap().values().cloned().collect();
    assert_eq!(kept, ["invented-password"], "kept for that account alone");
}

/// A password the server turned down is not kept.
#[test]
fn the_password_a_server_turned_down_is_not_kept() {
    let (mut a, _, pipes, _, second) = two_together();
    let store = Store::default();
    a.services.secrets = Some(Arc::new(store.clone()));
    a.ui.remember_sign_in = true;
    let answer = EwsMailResult { auth_refused: true, folders: Some(EwsFolderDeltas::default()), ..piece(second, "bo@example.org") };
    pipes.lock().unwrap()[&second].send(answer).unwrap();
    a.poll_sync();
    assert!(store.0.lock().unwrap().is_empty());
}

/// The first run ends while two whole runs still go: the next account of the round waits, as it
/// waits for the first run, and is not left out of the round (an account that is not Exchange is
/// never read beside the others, so it is the one that would be).
#[test]
fn the_front_of_the_round_waits_while_whole_runs_beside_the_first_go() {
    let (mut a, jobs, pipes) = app();
    let ids: Vec<u64> =
        ["ada", "bo", "cy"].iter().enumerate().map(|(n, who)| account(&mut a, &format!("{who}@example.org"), &format!("M{n}"))).collect();
    let imap =
        a.execute("account.add", json!({"email": "di@imap.example", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(a.execute("ui.sync", json!({})).unwrap()["started"], true);
    a.auto_sync();
    a.auto_sync();
    assert_eq!(jobs.lock().unwrap().len(), 3, "three Exchange accounts together");
    pipes.lock().unwrap()[&ids[0]].send(EwsMailResult { partial: false, ..piece(ids[0], "ada@example.org") }).unwrap();
    a.poll_sync();
    a.auto_sync();
    assert!(a.session.driver.round.queue.iter().any(|(account, _)| *account == imap), "it waits its turn");
    assert!(a.ews_extra_syncing(), "the two whole runs go on");
}

/// What the owner did to an account whose run was stopped does not bring that run back.
#[test]
fn a_run_the_owner_stopped_is_not_made_again_for_a_change() {
    let (mut a, _, pipes, _, second) = two_together();
    a.execute("ui.cancelSync", json!({})).unwrap();
    delete_one(&mut a, second);
    a.ews_extra_checked = 0.0;
    a.auto_sync();
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, stopped: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.session.driver.round.queue.iter().all(|(account, _)| *account != second), "not put back in the round");
}

/// A change made after the server took earlier ones still calls off the read: what was waiting
/// when the run began is not the line, what is waiting now is.
#[test]
fn a_change_after_the_server_took_earlier_ones_still_calls_the_read_off() {
    let (mut a, _, _, _, second) = two_together();
    // Something waited when the run began, and the server has taken it since.
    a.ews_extra.iter_mut().filter(|run| run.account == second).for_each(|run| run.set_baseline(1));
    a.ews_extra_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().all(|run| !run.is_cancelled()), "nothing new: the line comes down to what is waiting");
    delete_one(&mut a, second);
    a.ews_extra_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == second && run.is_cancelled()), "the new change calls it off");
}

/// Stop reaches every run, and what a mailbox that takes the place of the open one leaves is let go of.
#[test]
fn stop_calls_off_every_run_under_way() {
    let (mut a, jobs, _) = app();
    for (n, who) in ["ada", "bo", "cy"].iter().enumerate() {
        account(&mut a, &format!("{who}@example.org"), &format!("M{n}"));
    }
    assert_eq!(a.execute("ui.sync", json!({})).unwrap()["started"], true);
    a.auto_sync();
    a.auto_sync();
    assert_eq!(jobs.lock().unwrap().len(), 3);
    a.execute("ui.cancelSync", json!({})).unwrap();
    assert!(a.services.sync_cancel.load(std::sync::atomic::Ordering::Relaxed), "the first run is told to stop");
    assert!(a.ews_extra.iter().all(|run| run.is_cancelled()), "and so are the ones beside it");
}

/// A run that only goes up reads no folder: a folder of its account that comes on screen while it
/// goes waits for it (and for whatever else is at work), and is read after (#2367 review).
#[test]
fn a_folder_on_screen_waits_for_a_run_that_only_goes_up_and_is_read_after() {
    use crate::ews_folder_look::SETTLE_MS;
    let (mut a, jobs, pipes) = app();
    a.session.prefs.sync_minutes = 5;
    a.session.driver.set_auto_sync(true);
    let reading = account(&mut a, "ada@example.org", "M1");
    let other = account(&mut a, "bo@example.org", "M2");
    assert_eq!(a.execute("ui.sync", json!({"account": reading, "password": "invented-password"})).unwrap()["started"], true);
    delete_one(&mut a, other);
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == other && run.push_only), "a run of its own goes up");
    // The other account's Inbox comes on screen and stays there.
    let inbox = a.session.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    a.session.view.folder = inbox;
    let t0 = 1_000_000.0;
    assert_eq!(a.folder_look_tick_at(t0), None);
    assert_eq!(a.folder_look_tick_at(t0 + SETTLE_MS + 10.0), None, "it waits");
    // The push ends, then the read of the first account: the folder is read now.
    pipes.lock().unwrap()[&other].send(EwsMailResult { partial: false, ..piece(other, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.ews_extra.is_empty());
    assert_eq!(a.folder_look_tick_at(t0 + 5_000.0), None, "the first account's read is under way");
    pipes.lock().unwrap()[&reading].send(EwsMailResult { partial: false, ..piece(reading, "ada@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.syncing());
    let before = jobs.lock().unwrap().len();
    assert_eq!(a.folder_look_tick_at(t0 + 6_000.0), Some(other), "read by itself after them");
    assert_eq!(jobs.lock().unwrap().len(), before + 1);
}

/// A run beside the first reads its account's calendar and may send a change to it: no read of
/// that calendar alone starts beside it, one in flight is called off when it starts, and the
/// days it read count as read (#2418).
#[test]
fn a_run_beside_the_first_keeps_the_calendar_read_away() {
    use mailcraft_model::remote::{CalendarsDownload, EventsDownload, RemoteCalendar};
    use mailcraft_model::sync::EwsDirectoryResult;
    let (mut a, _, pipes) = app();
    let asked: Arc<Mutex<Vec<u64>>> = Default::default();
    let seen = asked.clone();
    a.services.ews_calendar = Some(Box::new(move |job: crate::ews_calendar::EwsCalendarJob| {
        seen.lock().unwrap().push(job.request.account);
        mpsc::channel().1
    }));
    a.session.view.module = mailcraft_engine::Module::Calendar;
    let first = account(&mut a, "ada@example.org", "M1");
    let second = account(&mut a, "bo@example.org", "M2");
    let third = account(&mut a, "cy@example.org", "M3");
    assert_eq!(a.execute("ui.sync", json!({"account": first})).unwrap()["started"], true);
    a.session.driver.round.queue.push_back((second, false));
    a.auto_sync();
    assert!(a.ews_extra_for(second));
    // The first run ends; the second goes on beside nothing.
    pipes.lock().unwrap()[&first].send(EwsMailResult { partial: false, ..piece(first, "ada@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.ews_extra_for(second) && a.sync_rx.is_none());
    let window = a.session.calendar_window();
    a.ews_calendar_was_read(first, window.0, window.1, crate::now_ms());
    // Not the second's calendar: the third's.
    assert!(a.ews_calendar_tick_at(crate::now_ms()));
    assert_eq!(*asked.lock().unwrap(), [third]);
    // The third's turn comes beside the second: its read is called off.
    a.session.driver.round.queue.push_back((third, false));
    a.auto_sync();
    assert!(a.ews_extra_for(third) && !a.ews_calendar_reading());
    // The second's calendar part comes whole and is taken in: those days count as read.
    let events =
        EventsDownload { account: second, email: "bo@example.org".into(), from: window.0, to: window.1, complete: true, ..Default::default() };
    // (With the calendar list a run reads before its events: without it, nothing counts as read.)
    let main = RemoteCalendar { id: "cal-main".into(), main: true, ..Default::default() };
    let calendars =
        CalendarsDownload { account: second, email: "bo@example.org".into(), complete: true, calendars: vec![main], ..Default::default() };
    let directory = EwsDirectoryResult {
        account: second,
        email: "bo@example.org".into(),
        calendars: Some(calendars),
        events: vec![events],
        ..Default::default()
    };
    let last = EwsMailResult { partial: false, directory: Some(Box::new(directory)), ..piece(second, "bo@example.org") };
    pipes.lock().unwrap()[&second].send(last).unwrap();
    a.poll_sync();
    assert!(!a.ews_extra_for(second));
    // (The next round, which queued them all, aside.)
    a.call_off_ews_extras();
    a.session.driver.round.queue.clear();
    assert!(a.ews_calendar_tick_at(crate::now_ms()));
    assert_eq!(*asked.lock().unwrap(), [third, third], "the second's days were read just now");
}

/// A run beside the first ends turned down as the first run does (#1556 review): for the sign-in
/// the account had before it changed (another address), nothing is forgotten and no mark is set; for
/// the same sign-in, a password typed while it ran hasn't been tried: it is kept, and no mark is set
/// for the one before. At its end and when it stops without its last piece alike.
#[test]
fn a_run_beside_the_first_turned_down_forgets_only_the_sign_in_it_went_with() {
    let needed = |a: &MailApp, id: u64| a.session.mailbox.account(id).unwrap().sign_in_needed;
    for (edited, early) in [(true, false), (true, true), (false, false), (false, true)] {
        let (mut a, _, pipes, _, second) = two_together();
        pipes.lock().unwrap()[&second].send(EwsMailResult { auth_refused: true, ..piece(second, "bo@example.org") }).unwrap();
        a.poll_sync();
        if edited {
            // (Account Settings keeps an Exchange account's address once its mail is here; the
            // sign-in it is known by changes all the same, as an edit before that would.)
            a.session.mailbox.account_mut(second).unwrap().email = "bo.new@example.org".into();
        }
        a.passwords.insert(second, "new-password".into());
        if early {
            pipes.lock().unwrap().remove(&second);
        } else {
            pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, ..piece(second, "bo@example.org") }).unwrap();
        }
        a.poll_sync();
        assert!(a.ews_extra.is_empty(), "edited: {edited}, early: {early}");
        assert_eq!(a.passwords.get(&second).map(|p| p.as_str()), Some("new-password"), "edited: {edited}, early: {early}");
        assert!(!needed(&a, second), "edited: {edited}, early: {early}");
    }
}

/// Nothing typed meanwhile: the password the run beside the first went with is forgotten and its
/// account marked, at its end and when it stops without its last piece (#2555 review).
#[test]
fn a_run_beside_the_first_turned_down_with_nothing_typed_forgets_its_password() {
    for early in [false, true] {
        let (mut a, _, pipes, first, second) = two_together();
        assert!(a.passwords.contains_key(&second), "early: {early}");
        pipes.lock().unwrap()[&second].send(EwsMailResult { auth_refused: true, ..piece(second, "bo@example.org") }).unwrap();
        a.poll_sync();
        if early {
            pipes.lock().unwrap().remove(&second);
        } else {
            pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, ..piece(second, "bo@example.org") }).unwrap();
        }
        a.poll_sync();
        assert!(a.ews_extra.is_empty(), "early: {early}");
        assert!(!a.passwords.contains_key(&second), "early: {early}");
        assert!(a.session.mailbox.account(second).unwrap().sign_in_needed, "early: {early}");
        assert!(a.passwords.contains_key(&first), "early: {early}");
    }
}

/// News from the server that came while a run that only went up was called off (to take a change
/// made here up first) leaves both marks: the run started again reads the Inbox and the folder on
/// screen, not nothing (#3027 review).
#[test]
fn news_from_the_server_wins_over_a_run_that_only_goes_up() {
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    a.session.driver.round.queue.push_back((ews, true));
    a.session.driver.round.push_only_next.insert(ews);
    a.session.driver.round.light_next.insert(ews);
    a.auto_sync();
    assert_eq!(*asked.lock().unwrap(), [(false, true, false)]);
    assert!(a.session.driver.round.light_next.is_empty() && a.session.driver.round.push_only_next.is_empty());
}

/// A run that was to only go up, for an account whose folders aren't the server's yet, is a whole
/// one (that lists them): it reads every folder, so it says which can't be read (#3027 review).
#[test]
fn a_run_to_only_go_up_that_reads_whole_says_which_folders_cant_be_read() {
    let (mut a, jobs, pipes) = app();
    let added = a.execute("account.add", json!({"email": "noor@example.org", "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let ews = added["id"].as_u64().unwrap();
    a.passwords.insert(ews, "invented-password".into());
    a.ews_unreadable.insert(ews, vec!["Projects".into()]);
    a.session.driver.round.queue.push_back((ews, true));
    a.session.driver.round.push_only_next.insert(ews);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(ews, false)], "a whole run, not one that only goes up");
    pipes.lock().unwrap()[&ews].send(EwsMailResult { partial: false, ..piece(ews, "noor@example.org") }).unwrap();
    a.poll_sync();
    assert!(!a.syncing(), "the run is over");
    assert!(!a.ews_unreadable.contains_key(&ews));
}

/// A run that doesn't start (here: its server's address can't be used, so there is no request)
/// leaves the account's mark: the next run of it reads as marked, not every folder (#3027 review).
#[test]
fn a_mark_stays_when_its_run_doesnt_start() {
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    a.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().url = String::new();
    for light in [true, false] {
        let round = &mut a.session.driver.round;
        if light {
            round.light_next.insert(ews)
        } else {
            round.push_only_next.insert(ews)
        };
        round.queue.push_back((ews, true));
        a.auto_sync();
        assert!(asked.lock().unwrap().is_empty(), "nothing started");
        let round = &a.session.driver.round;
        assert!(if light { round.light_next.contains(&ews) } else { round.push_only_next.contains(&ews) }, "the mark is kept");
        a.session.driver.round.light_next.clear();
        a.session.driver.round.push_only_next.clear();
        a.session.driver.round.queue.clear();
    }
    // Started: read as marked, and the mark is taken.
    a.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().url = URL.into();
    a.session.driver.round.light_next.insert(ews);
    a.session.driver.round.queue.push_back((ews, true));
    a.auto_sync();
    assert_eq!(*asked.lock().unwrap(), [(false, true, false)]);
    assert!(a.session.driver.round.light_next.is_empty());
}

/// A mark a run that didn't start left is for the account's next run by news or by a change here:
/// the round that begins by itself reads every folder all the same (#3027 review).
#[test]
fn the_automatic_round_reads_whole_after_a_marked_run_that_didnt_start() {
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    a.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().url = String::new();
    a.session.driver.round.light_next.insert(ews);
    a.session.driver.round.queue.push_back((ews, true));
    a.auto_sync();
    assert!(asked.lock().unwrap().is_empty() && a.session.driver.round.light_next.contains(&ews), "nothing started");
    a.session.mailbox.account_mut(ews).unwrap().ews.as_mut().unwrap().url = URL.into();
    // The round is due (the first one is at once), and its account's turn comes.
    for _ in 0..4 {
        a.auto_sync();
    }
    assert_eq!(*asked.lock().unwrap(), [(false, false, true)], "every folder, the calendar and the contacts");
}

/// A background saver that writes nothing and says each save failed.
#[derive(Clone, Default)]
struct FailingSaver(Arc<Mutex<Vec<(std::path::PathBuf, u64)>>>);

impl mailcraft_engine::io::BackgroundSave for FailingSaver {
    fn follow(&self, _: &std::path::Path) {}
    fn submit(&self, path: &std::path::Path, _: &mailcraft_model::Mailbox, rev: u64) {
        self.0.lock().unwrap().push((path.to_path_buf(), rev));
    }
    fn reports(&self) -> Vec<mailcraft_engine::io::SaveReport> {
        std::mem::take(&mut *self.0.lock().unwrap())
            .into_iter()
            .map(|(path, rev)| mailcraft_engine::io::SaveReport { path, rev, result: Err("the disk is full".into()) })
            .collect()
    }
    fn flush(&self) {}
}

/// A run with something to send waits for the mailbox to be saved before it goes: when the save
/// fails it never goes, and the mark that made it light, or only go up, is kept for the next run
/// of the account, as for a run that couldn't start. The answer that stands in for it read no
/// folder, so what File > Info says of the folders stays as it was (#3027 review).
#[test]
fn a_mark_stays_when_its_run_waits_for_a_save_that_fails() {
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    a.services.saver = Some(Box::new(FailingSaver::default()));
    a.session.path = Some(std::path::PathBuf::from("kept.mailcraft"));
    a.autosave = true;
    let outbox = a.session.mailbox.folder_of_kind(ews, FolderKind::Outbox).expect("an Outbox");
    let note = mailcraft_model::Message {
        account: ews,
        folder: outbox,
        subject: "Agenda".into(),
        to: vec![Address::new("", "kit@example.net")],
        message_id: "agenda@example.org".into(),
        ..Default::default()
    };
    let message = a.session.mailbox.add_message(note).unwrap();
    a.session.mailbox_changed();
    for light in [true, false] {
        let round = &mut a.session.driver.round;
        if light {
            round.light_next.insert(ews)
        } else {
            round.push_only_next.insert(ews)
        };
        round.queue.push_back((ews, true));
        // (What File > Info says of the folders that can't be read, from the last whole run.)
        a.ews_unreadable.insert(ews, vec!["Archive".into()]);
        a.auto_sync();
        assert!(asked.lock().unwrap().is_empty(), "nothing goes before the mailbox is saved");
        assert!(a.send_gate.is_some(), "the run waits for the save");
        let failed = a.collect_saves();
        assert!(failed.is_some());
        a.send_gate_tick(failed.as_deref());
        for _ in 0..4 {
            a.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
        }
        assert!(a.sync_rx.is_none(), "the run ends");
        assert!(asked.lock().unwrap().is_empty(), "nothing went");
        assert!(!a.session.mailbox.message(message).unwrap().sending, "not marked as sending: it never went");
        let round = &a.session.driver.round;
        assert!(if light { round.light_next.contains(&ews) } else { round.push_only_next.contains(&ews) }, "light: {light}: the mark is kept");
        // (No folder was read: what File > Info says of them stays as the last whole run left it.)
        assert_eq!(a.ews_unreadable.get(&ews), Some(&vec!["Archive".to_owned()]), "light: {light}: File > Info is left alone");
        a.session.driver.round.light_next.clear();
        a.session.driver.round.push_only_next.clear();
        a.session.driver.round.queue.clear();
    }
}

/// A run that was to only go up, or to read the Inbox and the folder on screen, reads every
/// folder while a change to the contacts waits to go up; when it waits for a save that fails and
/// never goes, the marks it took are kept all the same (#3027 review).
#[test]
fn a_mark_stays_when_a_whole_run_for_a_change_waits_for_a_save_that_fails() {
    use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactFolder};
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    let folder = a.session.mailbox.add_contact_folder(ContactFolder::main(ews)).unwrap();
    a.session.mailbox.contact_changes.push(ContactChange {
        account: ews,
        kind: ContactChangeKind::Delete,
        folder,
        remote: "contact-1".into(),
        ..Default::default()
    });
    a.services.saver = Some(Box::new(FailingSaver::default()));
    a.session.path = Some(std::path::PathBuf::from("kept.mailcraft"));
    a.autosave = true;
    let outbox = a.session.mailbox.folder_of_kind(ews, FolderKind::Outbox).expect("an Outbox");
    let note = mailcraft_model::Message {
        account: ews,
        folder: outbox,
        subject: "Agenda".into(),
        to: vec![Address::new("", "kit@example.net")],
        message_id: "agenda@example.org".into(),
        ..Default::default()
    };
    a.session.mailbox.add_message(note).unwrap();
    a.session.mailbox_changed();
    for light in [true, false] {
        let round = &mut a.session.driver.round;
        if light {
            round.light_next.insert(ews)
        } else {
            round.push_only_next.insert(ews)
        };
        round.queue.push_back((ews, true));
        a.auto_sync();
        assert!(a.send_gate.is_some(), "the run waits for the save");
        assert!(a.session.driver.round.light_next.is_empty() && a.session.driver.round.push_only_next.is_empty(), "taken when handed over");
        let failed = a.collect_saves();
        assert!(failed.is_some());
        a.send_gate_tick(failed.as_deref());
        for _ in 0..4 {
            a.poll_ews(&mut crate::ews_mail::EwsFrame::new(std::time::Duration::from_secs(3_600)));
        }
        assert!(a.sync_rx.is_none(), "the run ends");
        assert!(asked.lock().unwrap().is_empty(), "nothing went");
        let round = &a.session.driver.round;
        assert!(if light { round.light_next.contains(&ews) } else { round.push_only_next.contains(&ews) }, "light: {light}: the mark is kept");
        a.session.driver.round.light_next.clear();
        a.session.driver.round.push_only_next.clear();
        a.session.driver.round.queue.clear();
    }
}

/// A change to the contacts or the calendar goes up only with a run of every folder: while one
/// waits, a run that was to only go up, or to read the Inbox and the folder on screen, reads
/// every folder, as it did before such runs were made lighter (#3027 review).
#[test]
fn a_change_to_the_contacts_has_a_marked_run_read_whole() {
    use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactFolder};
    let (mut a, asked) = app_asked();
    let ews = account(&mut a, "noor@example.org", "M1");
    let folder = a.session.mailbox.add_contact_folder(ContactFolder::main(ews)).unwrap();
    a.session.mailbox.contact_changes.push(ContactChange {
        account: ews,
        kind: ContactChangeKind::Delete,
        folder,
        remote: "contact-1".into(),
        ..Default::default()
    });
    for light in [true, false] {
        a.sync_rx = None;
        let round = &mut a.session.driver.round;
        if light {
            round.light_next.insert(ews)
        } else {
            round.push_only_next.insert(ews)
        };
        round.queue.push_back((ews, true));
        a.auto_sync();
        assert_eq!(asked.lock().unwrap().last(), Some(&(false, false, true)), "every folder, the calendar and the contacts");
        assert!(a.session.driver.round.light_next.is_empty() && a.session.driver.round.push_only_next.is_empty());
    }
    // Once nothing waits: as marked again.
    a.session.mailbox.contact_changes.clear();
    a.sync_rx = None;
    a.session.driver.round.light_next.insert(ews);
    a.session.driver.round.queue.push_back((ews, true));
    a.auto_sync();
    assert_eq!(asked.lock().unwrap().last(), Some(&(false, true, false)));
}

/// What is done to an account just before its run beside the first ends goes at the next look
/// (#3543), not five minutes later.
#[test]
fn a_change_made_just_before_a_run_beside_the_first_ends_goes_at_the_next_look() {
    let (mut a, jobs, pipes, first, second) = two_together();
    a.session.prefs.sync_minutes = 0;
    delete_one(&mut a, second);
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, whole: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert!(a.ews_extra.is_empty());
    for _ in 0..2 {
        a.ews_push_checked = 0.0;
        a.auto_sync();
    }
    assert_eq!(*jobs.lock().unwrap(), [(first, false), (second, false), (second, true)]);
}
