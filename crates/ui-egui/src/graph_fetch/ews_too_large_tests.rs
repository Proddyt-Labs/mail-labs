// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message of an Exchange server account larger than MailCraft takes (#3129): the window says once
//! which it is, says in its place why it isn't here, and doesn't ask for it again.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{FolderKind, Mailbox, Message};
use serde_json::json;

use super::*;
use crate::Services;

type Jobs = Arc<Mutex<Vec<(Vec<String>, mpsc::Sender<GraphFetchResult>)>>>;

/// A window with an Exchange server account whose Inbox has "Drawings", only its headers here, and
/// a host that keeps what it is asked for.
fn window() -> (MailApp, Id, Id, Jobs) {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), 1_791_993_600, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let ews = json!({"url": "https://exchange.example.org/EWS/Exchange.asmx"});
    let ada = app.execute("account.add", json!({"email": "ada@example.org", "kind": "exchange", "ews": ews})).unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(ada, "invented-password".into());
    let jobs: Jobs = Default::default();
    let kept = jobs.clone();
    app.services.ews_fetch = Some(Box::new(move |job: EwsFetchJob| {
        let (tx, rx) = mpsc::channel();
        kept.lock().unwrap().push((job.request.ids, tx));
        rx
    }));
    let inbox = app.session.mailbox.folder_of_kind(ada, FolderKind::Inbox).unwrap();
    let server = Some(ServerMessage { id: "M0".into(), folder: "F1".into(), ..Default::default() });
    let m =
        Message { account: ada, folder: inbox, subject: "Drawings".into(), received: 1_791_990_000, unfetched: true, server, ..Default::default() };
    let drawings = app.session.mailbox.add_message(m).unwrap();
    (app, ada, drawings, jobs)
}

fn answer_too_large(jobs: &Jobs, account: Id) {
    let (ids, tx) = jobs.lock().unwrap().remove(0);
    assert_eq!(ids, ["M0"]);
    tx.send(GraphFetchResult { account, email: "ada@example.org".into(), failed: ids.clone(), too_large: ids, ..Default::default() }).unwrap();
}

fn assert_told_once_and_left(app: &mut MailApp, account: Id, drawings: Id, jobs: &Jobs) {
    let told = |app: &MailApp| {
        app.sync_problems.iter().filter(|(a, ..)| *a == account).flat_map(|(.., lines)| lines).filter(|l| l.to_string().contains("Drawings")).count()
    };
    assert!(app.status_msg.as_ref().is_some_and(|(said, _)| said.contains("Drawings") && said.contains("50.0 MB")), "{:?}", app.status_msg);
    assert_eq!(told(app), 1);
    let m = app.session.mailbox.message(drawings).unwrap().clone();
    assert!(crate::reading::unfetched_said(app, &m).starts_with("This message is too large to download."));
    app.session.driver.fetch.opened = None;
    app.resume_fetch();
    for _ in 0..3 {
        app.drive_fetch();
    }
    assert!(jobs.lock().unwrap().is_empty(), "it isn't asked for again");
    assert_eq!(told(app), 1);
}

#[test]
fn one_found_in_the_background_is_told_once_and_not_asked_for_again() {
    let (mut app, ada, drawings, jobs) = window();
    app.drive_fetch();
    answer_too_large(&jobs, ada);
    app.drive_fetch();
    assert_told_once_and_left(&mut app, ada, drawings, &jobs);
}

#[test]
fn one_the_owner_opened_is_told_once_and_not_asked_for_again() {
    let (mut app, ada, drawings, jobs) = window();
    app.session.sync_progress.full_paused = true;
    app.session.view.folder = app.session.mailbox.message(drawings).unwrap().folder;
    app.execute("mail.select", json!({"id": drawings})).unwrap();
    app.drive_fetch();
    answer_too_large(&jobs, ada);
    app.drive_fetch();
    app.session.sync_progress.full_paused = false;
    assert_told_once_and_left(&mut app, ada, drawings, &jobs);
}
