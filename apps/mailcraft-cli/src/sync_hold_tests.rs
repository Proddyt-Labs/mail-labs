// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Review of #1116: `sync` holds what waits in the Outbox and can't go, with why, before it asks
//! anything of a server, as the window's runs do.

use mailcraft_engine::Session;
use mailcraft_model::{FolderKind, Mailbox, Message};
use serde_json::json;

use super::hold_before_sync;

#[test]
fn sync_holds_a_message_kept_encrypted_in_the_outbox_with_why() {
    for kind in ["microsoft", "imap"] {
        let mut s = Session::new(Mailbox::default());
        let mut add = json!({"email": "ada@mail.example", "kind": kind});
        if kind == "imap" {
            add["incoming"] = json!({"host": "imap.mail.example"});
            add["outgoing"] = json!({"host": "smtp.mail.example"});
        }
        let a = s.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
        let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
        let id =
            s.mailbox.add_message(Message { folder: outbox, account: a, subject: "Kept".into(), sealed_draft: true, ..Default::default() }).unwrap();
        hold_before_sync(&mut s, a);
        assert_eq!(s.mailbox.message(id).unwrap().held, mailcraft_engine::cmd::graph_send::KEPT_ENCRYPTED_HELD, "{kind}");
        // (The line `sync` prints says so; a second run, holding nothing new, says nothing.)
        assert_eq!(s.send_hold_unanswered(a).as_deref(), None, "{kind}");
    }
}

#[test]
fn the_hold_of_a_message_kept_encrypted_is_said() {
    let mut s = Session::new(Mailbox::default());
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { folder: outbox, account: a, subject: "Kept".into(), sealed_draft: true, ..Default::default() }).unwrap();
    assert_eq!(s.send_hold_unanswered(a).as_deref(), Some(mailcraft_engine::cmd::graph_send::KEPT_ENCRYPTED_HELD));
}
