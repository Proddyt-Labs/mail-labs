// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2854 from end to end, against the in-process fake IMAP server: a folder already followed
//! whose mailbox the server now marks `\All`, `\Flagged` or `\Important` is still there. Over
//! several Send/Receives it stays, keeps its mail, takes new mail, and its rule stays on.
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
         Message-ID: <{uid}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nA note.\r\n"
    )
    .into_bytes();
    FakeMessage { uid, flags: String::new(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body, claimed_size: None }
}

fn mailbox(raw: &str, uid_validity: u32, messages: Vec<FakeMessage>) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: String::new(), uid_validity, messages, refuse_open: false, next_uid: 0 }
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
    let world = ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        namespace: Some((String::new(), "/".into())),
        special_use_on_request: true,
        mailboxes: vec![mailbox("INBOX", 11, Vec::new()), mailbox("Picks", 12, vec![message(1, "First")])],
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
    sync(&mut s, account);
    (imap, s, account)
}

#[test]
fn a_followed_folder_marked_as_a_view_stays_with_its_mail_and_rule() {
    for flag in ["\\All", "\\Flagged", "\\Important", "\\aLL"] {
        let (imap, mut s, account) = setup();
        let picks = s.mailbox.folders.iter().find(|f| f.account == account && f.remote == "Picks").map(|f| f.id).unwrap();
        let rule = json!({"name": "Picks", "account": account, "server": false,
            "conditions": [{"type": "subjectContains", "value": "pick"}], "actions": [{"type": "moveTo", "value": picks}]});
        s.run("rules.add", &rule).unwrap();
        imap.world().mailbox("Picks").flags = flag.into();
        imap.world().mailbox("Picks").messages.push(message(2, "Second"));
        // As a run on an earlier version left it: one more and it would be taken for gone.
        let followed = s.mailbox.folder_mut(picks).unwrap();
        (followed.unlisted, followed.unlisted_runs) = (true, 1);
        for run in 0..3 {
            let errors = sync(&mut s, account);
            assert!(errors.is_empty(), "{flag} run {run}: {errors:?}");
        }
        let folder = s.mailbox.folder(picks).unwrap_or_else(|| panic!("{flag}: the folder is gone"));
        assert_eq!((folder.account, folder.remote.as_str(), folder.unlisted, folder.unlisted_runs), (account, "Picks", false, 0), "{flag}");
        assert!(s.mailbox.rules.iter().all(|rule| rule.enabled), "{flag}");
        let mut subjects: Vec<&str> = s.mailbox.messages_in(picks).map(|m| m.subject.as_str()).collect();
        subjects.sort_unstable();
        assert_eq!(subjects, ["First", "Second"], "{flag}");
    }
}
