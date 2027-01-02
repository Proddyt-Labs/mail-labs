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

/// Without `--mine`, `sync` refuses a mailbox written somewhere else that would send mail, change its
/// server or sort the mail that comes: nobody said that what the file has waiting is theirs.
#[test]
fn sync_refuses_what_came_with_a_file_unless_it_is_said_to_be_ones_own() {
    let dir = std::env::temp_dir().join(format!("mailcraft-cli-came-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("box.mailcraft");
    let path = path.to_str().unwrap();
    let write = |with: fn(&mut Session, u64)| {
        let mut s = Session::new(Mailbox::default());
        let a = s.run("account.add", &json!({"email": "ada@mail.example", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        with(&mut s, a);
        s.run("file.saveAs", &json!({"path": path})).unwrap();
    };
    let refused = || super::refuse_what_came_with(super::open_as(path, false).unwrap().1);
    write(|_, _| {});
    assert!(refused().is_ok(), "nothing waits");
    write(|s, a| {
        let outbox = s.mailbox.folder_of_kind(a, FolderKind::Outbox).unwrap();
        s.mailbox.add_message(Message { folder: outbox, account: a, ..Default::default() }).unwrap();
    });
    assert!(refused().unwrap_err().contains("1 message(s) waiting to be sent"));
    // The owner's word: nothing is held, and nothing is noted in the mailbox.
    let (s, came) = super::open_as(path, true).unwrap();
    assert!(super::refuse_what_came_with(came).is_ok() && s.mailbox.from_file.is_empty());
    assert!(s.mailbox.messages.values().all(|m| m.held.is_empty()));
    write(|s, a| s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account: a, id: "m".into(), kept: None }));
    assert!(refused().unwrap_err().contains("1 change(s)"));
    // (Held in the window before, it waits on and is no reason to refuse the rest.)
    write(|s, a| {
        s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account: a, id: "m".into(), kept: None });
        s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    });
    assert!(refused().is_ok() && super::open(path).unwrap().mailbox.from_file.mail);
    write(|s, _| s.mailbox.junk.blocked.push("bo@example.org".into()));
    assert!(refused().unwrap_err().contains("--mine"));
    let _ = std::fs::remove_dir_all(&dir);
}
