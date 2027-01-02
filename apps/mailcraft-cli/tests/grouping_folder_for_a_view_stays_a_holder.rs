// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3250 from end to end, against the in-process fake IMAP server: a grouping folder made here to
//! stand in for a view (Gmail's All Mail, left out of synchronising but needed in the tree above a
//! label under it) must not, on a later run, tie that view into a job and pull its every message
//! down a second time.
//!
//! A real Gmail client makes that grouping folder with `hold` (`crates/net/src/sync.rs`) on the
//! run that lists the label, keeping `holds_only`; the second run must build its request from the
//! stored folders and leave the holder out of the ties. `hold` only runs for an account its server
//! is known to be Gmail's, which a loopback fake cannot be, so the holder a first Gmail run would
//! have stored is injected here and the engine is driven a second time against the `\All` view.
//! Nothing here leaves this machine; every message is invented.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{SyncTotals, apply_sync_part, sync_request};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;

const PASSWORD: &str = "hunter2";

fn message(uid: u32, subject: &str) -> FakeMessage {
    let body = format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{subject}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nA note.\r\n"
    )
    .into_bytes();
    FakeMessage { uid, flags: String::new(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body, claimed_size: None }
}

fn mailbox(raw: &str, flags: &str, uid_validity: u32, messages: Vec<FakeMessage>) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages, refuse_open: false, next_uid: 0 }
}

fn sync(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let mut totals = SyncTotals::default();
    mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| {
        apply_sync_part(s, &mut totals, piece).unwrap();
    });
    totals.errors
}

fn setup() -> (FakeImap, Session, Id) {
    // All Mail is a view (`\All`) that holds every message, including the label's own copy; the
    // label "All Mail/2023" sits under it. All Mail also has a message of its own, to show plainly
    // whether the view was pulled down.
    let world = ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        namespace: Some((String::new(), "/".into())),
        special_use_on_request: true,
        mailboxes: vec![
            mailbox("INBOX", "", 11, Vec::new()),
            mailbox("All Mail", "\\All", 12, vec![message(1, "Shared"), message(2, "AllMailOnly")]),
            mailbox("All Mail/2023", "", 13, vec![message(1, "Shared")]),
        ],
        ..Default::default()
    };
    let imap = Fake::imap(world);
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let servers = json!({
        "email": "ada@example.org", "displayName": "Ada",
        "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
        "outgoing": {"host": "127.0.0.1", "port": 1, "security": "none"},
    });
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    (imap, s, account)
}

#[test]
fn a_grouping_folder_for_a_view_does_not_pull_the_view_down_again() {
    let (imap, mut s, account) = setup();

    // Run one: the label is synced with its own mail; All Mail, a view, is left out.
    assert!(sync(&mut s, account).is_empty(), "run 1");
    let label = s
        .mailbox
        .folders
        .iter()
        .find(|f| f.account == account && f.remote == "All Mail/2023")
        .map(|f| f.id)
        .unwrap_or_else(|| panic!("the label was not synced"));
    let subjects_in = |s: &Session, id: Id| {
        let mut v: Vec<String> = s.mailbox.messages_in(id).map(|m| m.subject.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(subjects_in(&s, label), ["Shared"], "the label's own mail after run 1");

    // What a first Gmail run's `hold` would have stored for All Mail: a folder that only holds
    // others, following the view's mailbox. (`hold` can't run against a loopback fake; this is the
    // stored state it produces.)
    let holder = s.mailbox.add_folder_free(account, None, "All Mail").unwrap();
    {
        let f = s.mailbox.folder_mut(holder).unwrap();
        f.remote = "All Mail".into();
        f.holds_only = true;
    }

    // Run two: its request is built from the stored folders. The holder is left out of the ties,
    // so All Mail is not followed, is not synced, and no second copy of any message is made.
    imap.world().log.clear();
    assert!(sync(&mut s, account).is_empty(), "run 2");

    let all: Vec<String> = {
        let mut v: Vec<String> = s.mailbox.messages.values().filter(|m| m.account == account).map(|m| m.subject.clone()).collect();
        v.sort();
        v
    };
    assert_eq!(all, ["Shared"], "no second copy, and All Mail's own mail was not pulled down: {all:?}");
    assert_eq!(subjects_in(&s, label), ["Shared"], "the label keeps its own mail");
    let holder = s.mailbox.folder(holder).unwrap_or_else(|| panic!("the grouping folder is gone"));
    assert!(holder.holds_only, "the grouping folder stays a holder");
    assert_eq!(s.mailbox.messages_in(holder.id).count(), 0, "the grouping folder takes no mail");
    assert!(
        !imap.world().log.iter().any(|line| line.contains("\"All Mail\"") && (line.contains("SELECT") || line.contains("EXAMINE"))),
        "All Mail was opened on run 2: {:?}",
        imap.world().log
    );
}
