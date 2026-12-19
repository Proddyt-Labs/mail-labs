// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A frame takes in Exchange pieces only while its time lasts (each one has the lists made again,
//! ~14 ms on a big mailbox): at least one a frame so the run goes on, the rest waits in the
//! channel and the window is asked to look again. The first run and the runs beside it share one
//! quota for the frame.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::sync::{EwsFolderDeltas, EwsMailResult, EwsMessagePage, GraphFolder, GraphMessage, ServerMessage};
use mailcraft_model::{Address, FolderKind};
use serde_json::json;

use crate::{MailApp, Services};

const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

type Pipes = Arc<Mutex<HashMap<u64, mpsc::Sender<EwsMailResult>>>>;

fn app() -> (MailApp, Pipes) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let pipes: Pipes = Default::default();
    let feed = pipes.clone();
    a.services.ews = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        feed.lock().unwrap().insert(job.request.account, tx);
        rx
    }));
    (a, pipes)
}

fn piece(account: u64, email: &str) -> EwsMailResult {
    EwsMailResult { account, email: email.into(), url: URL.into(), partial: true, ..Default::default() }
}

/// An Exchange server account with an Inbox and its server's folder list.
fn account(a: &mut MailApp, email: &str) -> u64 {
    let added = a.execute("account.add", json!({"email": email, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    let id = added["id"].as_u64().unwrap();
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let folders = vec![folder("F1", "Inbox", FolderKind::Inbox), folder("F2", "Deleted Items", FolderKind::Deleted)];
    let deltas = EwsFolderDeltas { changed: folders, afresh: true, ..Default::default() };
    apply_ews_mail(&mut a.session, EwsMailResult { folders: Some(deltas), hierarchy: "H1".into(), ..piece(id, email) }).unwrap();
    a.passwords.insert(id, "invented-password".into());
    id
}

/// A piece of `account`'s run that brings one new message, `n` of them, read from the state `from`
/// (empty: the folder's start) and going on from `S<n>`: a page that doesn't follow is left out.
fn with_message(account: u64, email: &str, n: usize, from: &str) -> EwsMailResult {
    let mail = GraphMessage {
        server: ServerMessage { id: format!("M{n}"), size: 1_200, change_key: "CK1".into(), ..Default::default() },
        message_id: format!("m{n}@example.org"),
        subject: format!("Plan {n}"),
        from: Address::new("Zoe Park", "zoe@example.org"),
        to: vec![Address::new("Ada", email)],
        sent: 1_699_999_940 + n as i64,
        received: 1_700_000_000 + n as i64,
        ..Default::default()
    };
    let page = EwsMessagePage { folder: "F1".into(), messages: vec![mail], from: from.into(), state: format!("S{n}"), ..Default::default() };
    EwsMailResult { pages: vec![page], ..piece(account, email) }
}

/// `count` pieces of `account`'s run, each going on from the one before, sent to the run.
fn send_chain(pipes: &Pipes, account: u64, email: &str, count: usize) {
    for n in 1..=count {
        let from = if n == 1 { String::new() } else { format!("S{}", n - 1) };
        pipes.lock().unwrap()[&account].send(with_message(account, email, n, &from)).unwrap();
    }
}

fn messages(a: &MailApp) -> usize {
    a.session.mailbox.messages.len()
}

fn start_read(a: &mut MailApp, account: u64) {
    assert_eq!(a.execute("ui.sync", json!({"account": account, "password": "invented-password"})).unwrap()["started"], true);
}

#[test]
fn a_frame_with_no_time_left_still_takes_one_piece_and_asks_for_another_frame() {
    let (mut a, pipes) = app();
    let ada = account(&mut a, "ada@example.org");
    start_read(&mut a, ada);
    a.ews_frame_budget = Duration::ZERO;
    send_chain(&pipes, ada, "ada@example.org", 6);
    a.poll_sync();
    assert_eq!(messages(&a), 1, "one piece, whatever the time");
    assert!(std::mem::take(&mut a.ews_more), "the rest waits and the window is asked to look again");
    // The work goes on a piece a frame, in the order it came.
    for taken in 2..=6 {
        a.poll_sync();
        assert_eq!(messages(&a), taken);
        // (Asked once more after the last, not knowing none is left: the next frame finds none.)
        assert!(std::mem::take(&mut a.ews_more));
    }
    a.poll_sync();
    assert_eq!(messages(&a), 6, "nothing is lost or taken twice");
    assert!(!a.ews_more, "nothing is left waiting");
}

#[test]
fn a_frame_with_time_takes_all_that_waits() {
    let (mut a, pipes) = app();
    let ada = account(&mut a, "ada@example.org");
    start_read(&mut a, ada);
    a.ews_frame_budget = Duration::from_secs(3_600);
    send_chain(&pipes, ada, "ada@example.org", 6);
    a.poll_sync();
    assert_eq!(messages(&a), 6, "no limit of four pieces a frame while time is left");
    assert!(!a.ews_more);
}

#[test]
fn the_first_run_and_the_runs_beside_it_share_one_quota() {
    let (mut a, pipes) = app();
    let ada = account(&mut a, "ada@example.org");
    let bo = account(&mut a, "bo@example.org");
    start_read(&mut a, ada);
    // A deletion in the other account goes up in a run beside the read.
    apply_ews_mail(&mut a.session, with_message(bo, "bo@example.org", 90, "")).unwrap();
    let id = a.session.mailbox.messages.values().find(|m| m.account == bo).map(|m| m.id).unwrap();
    a.execute("mail.delete", json!({"id": id})).unwrap();
    a.auto_sync();
    assert_eq!(a.ews_extra.len(), 1, "a run beside the read");
    let before = messages(&a);
    a.ews_frame_budget = Duration::ZERO;
    send_chain(&pipes, ada, "ada@example.org", 3);
    for (n, from) in [(11, "S90"), (12, "S11"), (13, "S12")] {
        pipes.lock().unwrap()[&bo].send(with_message(bo, "bo@example.org", n, from)).unwrap();
    }
    a.poll_sync();
    assert_eq!(messages(&a), before + 1, "one piece in all, not one for each run");
    // The runs take turns at going first: none of them waits for the others to run dry.
    let of = |a: &MailApp, account| a.session.mailbox.messages.values().filter(|m| m.account == account).count();
    let (ada_had, bo_had) = (of(&a, ada), of(&a, bo));
    a.poll_sync();
    a.poll_sync();
    assert_eq!((of(&a, ada), of(&a, bo)), (ada_had + 1, bo_had + 1), "a piece of each in two frames");
}
