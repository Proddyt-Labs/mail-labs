// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server account whose turn comes beside a run under way, while another run waits for
//! its "sending" marks to be written (the one send gate), waits for the gate as the round's own line
//! does: it keeps its place first in line and goes once the marks are on disk, rather than being
//! left out of the round. That matters most for a run called off for a message the owner sent
//! meanwhile: its read would otherwise not go on until the next round. The host and the background
//! saver are fakes; every address is invented.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, EwsMessagePage, GraphFolder, GraphMessage, ServerMessage};
use mailcraft_model::{Address, FolderKind, Id, Mailbox};
use serde_json::json;

use crate::{MailApp, Services};

const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// The runs the host was handed: account, whether it only goes up, the messages it sends.
type Jobs = Arc<Mutex<Vec<(Id, bool, Vec<Id>)>>>;
type Pipes = Arc<Mutex<HashMap<Id, mpsc::Sender<EwsMailResult>>>>;

/// A background saver that writes nothing and reports each state handed in once asked.
#[derive(Clone, Default)]
struct Saver(Arc<Mutex<Vec<(std::path::PathBuf, u64)>>>);

impl mailcraft_engine::io::BackgroundSave for Saver {
    fn follow(&self, _: &std::path::Path) {}
    fn submit(&self, path: &std::path::Path, _: &Mailbox, rev: u64) {
        self.0.lock().unwrap().push((path.to_path_buf(), rev));
    }
    fn reports(&self) -> Vec<mailcraft_engine::io::SaveReport> {
        std::mem::take(&mut *self.0.lock().unwrap())
            .into_iter()
            .map(|(path, rev)| mailcraft_engine::io::SaveReport { path, rev, result: Ok(()) })
            .collect()
    }
    fn flush(&self) {}
}

fn piece(account: Id, email: &str) -> EwsMailResult {
    EwsMailResult { account, email: email.into(), url: URL.into(), partial: true, ..Default::default() }
}

/// An Exchange server account whose folders and one message in its Inbox are the server's, with a
/// password in memory.
fn account(a: &mut MailApp, email: &str, message: &str) -> Id {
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

/// The owner writes a message from `account` and presses Send: its id, in the Outbox.
fn sent_now(a: &mut MailApp, account: Id) -> Id {
    a.execute("mail.new", json!({"account": account, "to": "zoe@example.org", "subject": "Re: Plan"})).unwrap();
    a.execute("compose.send", json!({})).unwrap()["id"].as_u64().unwrap()
}

/// The saver says the states handed in are written: a run waiting for its marks goes.
fn saved(a: &mut MailApp) {
    let failed = a.collect_saves();
    a.send_gate_tick(failed.as_deref());
}

/// An app whose host is a fake that keeps each run it is handed, with three Exchange server
/// accounts and a background saver: a run that sends waits for its marks.
fn three_accounts() -> (MailApp, Jobs, Pipes, [Id; 3]) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.session.prefs.sync_minutes = 0;
    a.session.driver.set_auto_sync(true);
    let (jobs, pipes): (Jobs, Pipes) = Default::default();
    let (seen, feed) = (jobs.clone(), pipes.clone());
    a.services.ews = Some(Box::new(move |job: crate::ews_mail::EwsJob| {
        let (tx, rx) = mpsc::channel();
        let sends = job.request.sends.iter().map(|up| up.message).collect();
        seen.lock().unwrap().push((job.request.account, job.request.push_only, sends));
        feed.lock().unwrap().insert(job.request.account, tx);
        rx
    }));
    let first = account(&mut a, "ada@example.org", "M1");
    let second = account(&mut a, "bo@example.org", "M2");
    let third = account(&mut a, "cy@example.org", "M3");
    // The mailbox is kept by the background saver: a run that sends waits for its marks.
    a.services.saver = Some(Box::new(Saver::default()));
    a.session.path = Some(std::path::PathBuf::from("kept.mailcraft"));
    a.autosave = true;
    (a, jobs, pipes, [first, second, third])
}

#[test]
fn a_run_called_off_beside_the_first_keeps_its_place_while_another_runs_marks_are_written() {
    let (mut a, jobs, pipes, [first, second, third]) = three_accounts();

    // The first account is read, and the second beside it.
    assert_eq!(a.execute("ui.sync", json!({"account": first})).unwrap()["started"], true);
    a.session.driver.round.queue.push_back((second, false));
    a.auto_sync();
    assert!(a.ews_extra_for(second), "the second account is read beside the first");

    // A message sent from the third goes up by itself, and waits for its mark to be written.
    sent_now(&mut a, third);
    a.ews_push_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == third && run.push_only), "a run of its own for the third");
    assert!(a.send_gate.is_some(), "it waits for its mark");

    // A message sent from the second calls its read off, to go up first.
    let reply = sent_now(&mut a, second);
    a.ews_extra_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == second && run.is_cancelled()), "the second's read is called off");
    pipes.lock().unwrap()[&second].send(EwsMailResult { partial: false, stopped: true, ..piece(second, "bo@example.org") }).unwrap();
    a.poll_sync();
    assert_eq!(a.session.driver.round.queue.front(), Some(&(second, false)), "it goes on after, first in line");

    // The third's mark isn't written yet: the second waits for it, and keeps its place.
    a.auto_sync();
    assert_eq!(a.session.driver.round.queue.front(), Some(&(second, false)), "it keeps its place while the gate is shut");
    assert!(!a.ews_extra_for(second));

    // Once the mark is written, the second's run is made again and sends the reply before it reads.
    saved(&mut a);
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == second && !run.push_only), "the second's read goes on");
    assert!(a.session.driver.round.queue.iter().all(|(account, _)| *account != second));
    saved(&mut a);
    let jobs = jobs.lock().unwrap();
    let again = jobs.iter().filter(|(account, push_only, _)| *account == second && !push_only).nth(1);
    assert_eq!(again.map(|(_, _, sends)| sends.clone()), Some(vec![reply]), "made again, with the reply");
}

#[test]
fn a_send_that_falls_due_as_the_run_is_made_keeps_the_account_first_in_line_while_marks_are_written() {
    let (mut a, jobs, _pipes, [first, second, third]) = three_accounts();

    // The first account is read; a message sent from the third goes up by itself and waits for its
    // mark to be written.
    assert_eq!(a.execute("ui.sync", json!({"account": first})).unwrap()["started"], true);
    sent_now(&mut a, third);
    a.ews_push_checked = 0.0;
    a.auto_sync();
    assert!(a.send_gate.is_some(), "it waits for its mark");

    // The second was looked at with nothing to send, and a message of its falls due just as its run
    // is made: the run would send while the gate is shut, so it doesn't go, and the second keeps its
    // place in the line rather than being left out of the round.
    a.session.driver.round.queue.push_back((second, false));
    let reply = sent_now(&mut a, second);
    a.start_front_extra(second, false);
    assert!(!a.ews_extra_for(second), "no run while the gate is shut");
    assert_eq!(a.session.driver.round.queue.front(), Some(&(second, false)), "it keeps its place");

    // Once the mark is written, the second's run goes, and sends the reply before it reads.
    saved(&mut a);
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == second && !run.push_only), "the second's read goes on");
    // (It too waits for the marks of what it sends to be written before it is handed to the host.)
    saved(&mut a);
    let jobs = jobs.lock().unwrap();
    let run = jobs.iter().find(|(account, push_only, _)| *account == second && !push_only);
    assert_eq!(run.map(|(_, _, sends)| sends.clone()), Some(vec![reply]), "with the reply");
}

#[test]
fn a_run_with_nothing_to_send_goes_beside_the_first_while_another_runs_marks_are_written() {
    let (mut a, _jobs, _pipes, [first, second, third]) = three_accounts();

    // The first account is read; a message sent from the third goes up by itself and waits for its
    // mark to be written.
    assert_eq!(a.execute("ui.sync", json!({"account": first})).unwrap()["started"], true);
    sent_now(&mut a, third);
    a.ews_push_checked = 0.0;
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == third && run.push_only), "a run of its own for the third");
    assert!(a.send_gate.is_some(), "it waits for its mark");

    // The second has nothing to send: the gate is not its concern, and it is read beside the first.
    a.session.driver.round.queue.push_back((second, false));
    a.auto_sync();
    assert!(a.ews_extra.iter().any(|run| run.account == second && !run.push_only), "the second is read beside the first");
    assert!(a.session.driver.round.queue.iter().all(|(account, _)| *account != second), "and is out of the line");
}
