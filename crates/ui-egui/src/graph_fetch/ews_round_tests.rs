// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How many messages a round of the background download asks for (#1911): an Exchange server
//! account's asks for a hundred, because every round of it signs in again first (about 15 s with an
//! old server) and a round of ten is mostly that wait; a JMAP account's, and a Microsoft one's, stay
//! at ten. The host is a stand-in that only counts the ids it is asked for.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::json;

use super::*;
use crate::Services;

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

fn window() -> MailApp {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app
}

/// `count` messages of `account` in its Inbox whose headers alone are here, at the server ids M0, M1, …
fn not_here_whole(app: &mut MailApp, account: Id, count: usize) {
    let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    for n in 0..count {
        let server = ServerMessage { id: format!("M{n}"), folder: "F1".into(), ..Default::default() };
        let received = NOW - i64::try_from(n).unwrap();
        let m = Message {
            account,
            folder: inbox,
            subject: format!("Message {n}"),
            received,
            unfetched: true,
            server: Some(server),
            ..Default::default()
        };
        app.session.mailbox.add_message(m).unwrap();
    }
}

#[test]
fn the_background_of_an_exchange_account_asks_for_a_hundred_messages_a_round() {
    let mut app = window();
    let added = app.execute(
        "account.add",
        json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}}),
    );
    let ada = added.unwrap()["id"].as_u64().unwrap();
    let asked: Arc<Mutex<Vec<usize>>> = Default::default();
    let kept = asked.clone();
    app.services.ews_fetch = Some(Box::new(move |job: EwsFetchJob| {
        assert!(job.request.background, "the round is the background's");
        kept.lock().unwrap().push(job.request.ids.len());
        mpsc::channel().1
    }));
    app.passwords.insert(ada, "invented-password".into());
    not_here_whole(&mut app, ada, 130);
    app.drive_fetch();
    assert_eq!(*asked.lock().unwrap(), [100], "one round, of a hundred of the hundred and thirty");
}

#[test]
fn the_background_of_a_jmap_account_still_asks_for_ten() {
    let mut app = window();
    let added =
        app.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": "https://jmap.example.org/jmap/session"}}));
    let ada = added.unwrap()["id"].as_u64().unwrap();
    let asked: Arc<Mutex<Vec<usize>>> = Default::default();
    let kept = asked.clone();
    app.services.jmap_fetch = Some(Box::new(move |job: JmapFetchJob| {
        assert!(job.request.background, "the round is the background's");
        kept.lock().unwrap().push(job.request.ids.len());
        mpsc::channel().1
    }));
    app.passwords.insert(ada, "invented-password".into());
    not_here_whole(&mut app, ada, 130);
    app.drive_fetch();
    assert_eq!(*asked.lock().unwrap(), [10], "one round, of ten");
}
