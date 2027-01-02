// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a mailbox file says of messages and a server (that one waits for its copy there, was put
//! there, lies elsewhere) changes nothing on the server: not before the owner's word on the file,
//! and not after it, in run after run. Fake servers and invented mail only.
#![cfg(not(target_arch = "wasm32"))]

#[allow(dead_code)]
#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{apply_sync, sync_request};
use mailcraft_model::sync::RemoteFlags;
use mailcraft_model::{FlagStatus, FolderKind, Id, Mailbox, Message};
use serde_json::json;

const PASSWORD: &str = "hunter2";

fn run(s: &mut Session, account: Id) {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    apply_sync(s, mailcraft_net::sync(&request)).unwrap();
}

/// A mailbox whose folders follow those of a server that has one message in Sent and one in the
/// Inbox, neither of which is here yet.
fn world() -> (FakeImap, Session, Id) {
    let boxes = [("INBOX", ""), ("Sent", "\\Sent"), ("Trash", "\\Trash")];
    let mailboxes = boxes.iter().zip(1..).map(|((raw, flags), n)| FakeMailbox::new(raw, flags, n, Vec::new())).collect();
    let imap = Fake::imap(ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        uidplus: true,
        can_move: true,
        mailboxes,
        ..Default::default()
    });
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let servers = json!({
        "email": "ada@example.org",
        "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
        "outgoing": {"host": "127.0.0.1", "port": 1, "security": "none"},
    });
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    run(&mut s, account);
    let mail =
        |id: &str| format!("Message-ID: <{id}@example.org>\r\nFrom: ada@example.org\r\nTo: kit@example.org\r\nSubject: {id}\r\n\r\nHello.\r\n");
    imap.world().mailbox("Sent").messages.push(FakeMessage::new(1, "\\Seen", mail("sent")));
    imap.world().mailbox("INBOX").messages.push(FakeMessage::new(1, "", mail("arrived")));
    (imap, s, account)
}

/// Each mailbox of the server, with its messages' UIDs and flags.
fn there(imap: &FakeImap) -> Vec<(String, Vec<(u32, String)>)> {
    let world = imap.world();
    world.mailboxes.iter().map(|m| (m.raw.clone(), m.messages.iter().map(|m| (m.uid, m.flags.clone())).collect())).collect()
}

#[test]
fn what_a_file_says_of_an_imap_server_changes_nothing_there() {
    let known = Some(RemoteFlags::default());
    let claims: [(&str, FolderKind, Message); 4] = [
        (
            "the copy of a sent message, moved on",
            FolderKind::Deleted,
            Message { message_id: "sent@example.org".into(), placed: "mailcraft-sent-x".into(), ..Default::default() },
        ),
        (
            "waiting for its copy, with other marks",
            FolderKind::Inbox,
            Message { message_id: "arrived@example.org".into(), synced: known, read: true, flag: FlagStatus::Flagged, ..Default::default() },
        ),
        (
            "put there, with other marks",
            FolderKind::Inbox,
            Message {
                message_id: "arrived@example.org".into(),
                synced: known,
                flag: FlagStatus::Flagged,
                vanished: true,
                original_placed: 1,
                ..Default::default()
            },
        ),
        (
            "sent, and waiting for its copy",
            FolderKind::Sent,
            Message { message_id: "sent@example.org".into(), synced: known, flag: FlagStatus::Flagged, sent_clear: true, ..Default::default() },
        ),
    ];
    for (claim, kind, message) in claims {
        for came_with_a_file in [false, true] {
            let (imap, mut s, account) = world();
            let folder = s.mailbox.folder_of_kind(account, kind).unwrap();
            s.mailbox.add_message(Message { folder, account, ..message.clone() }).unwrap();
            let before = there(&imap);
            if came_with_a_file {
                mailcraft_engine::cmd::from_file::hold(&mut s.mailbox, Default::default());
                run(&mut s, account);
                // (The owner's yes, when there is anything to say it to.)
                if let Ok(shown) = s.run("sync.sendHeldChanges", &json!({"show": true})) {
                    s.run("sync.sendHeldChanges", &json!({"seen": shown["seen"]})).unwrap();
                }
            }
            for _ in 0..3 {
                run(&mut s, account);
            }
            assert_eq!(there(&imap) == before, came_with_a_file, "{claim}: {:?}", there(&imap));
            // And the server's message is here, as it is there.
            let here = s.mailbox.messages.values().filter(|m| m.account == account && m.uid == 1).count();
            assert!(here >= 1, "{claim}");
        }
    }
}
