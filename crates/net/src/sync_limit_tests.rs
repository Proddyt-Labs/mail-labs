// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A server that answers a user only so many commands in a while says NO `[LIMIT]` to the next
//! and then closes the connection. The run stops there: no message is held
//! back for it, however often it happens, and the next run goes on where this one stopped.

use mailcraft_model::sync::SyncResult;
use mailcraft_model::{Account, AccountKind, FolderKind, Security, Server};

use super::*;
use crate::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};

const PASSWORD: &str = "hunter2";

/// An Inbox of `count` messages and a folder of three.
fn server(count: u32) -> FakeImap {
    let mailbox = |raw: &str, uid_validity, count| FakeMailbox {
        raw: raw.into(),
        flags: "\\HasNoChildren".into(),
        uid_validity,
        messages: (1..=count)
            .map(|uid| FakeMessage {
                uid,
                flags: String::new(),
                internal_date: " 1-Jul-2003 09:52:37 +0000".into(),
                body: format!("From: Bob <bob@example.org>\r\nSubject: Hello {uid}\r\nMessage-ID: <m{uid}@example.org>\r\n\r\nHi.\r\n").into_bytes(),
                claimed_size: None,
            })
            .collect(),
        refuse_open: false,
        next_uid: 0,
    };
    Fake::imap(ImapWorld {
        user: "ada".into(),
        password: PASSWORD.into(),
        mailboxes: vec![mailbox("INBOX", 7, count), mailbox("Projects", 8, 3)],
        ..Default::default()
    })
}

fn request(imap: &FakeImap) -> SyncRequest {
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        username: "ada".into(),
        incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
        ..Default::default()
    };
    let folders = FolderKind::STANDARD.iter().zip(100..).map(|(kind, id)| FolderState { id, kind: *kind, ..Default::default() }).collect();
    SyncRequest { account, password: PASSWORD.into(), folders, ..Default::default() }
}

fn inbox(result: &SyncResult) -> Vec<u32> {
    let mut uids: Vec<u32> = result.folders.iter().filter(|f| f.remote == "INBOX").flat_map(|f| &f.new).map(|m| m.uid).collect();
    uids.sort_unstable();
    uids
}

/// How many commands a whole run sends once signed in.
fn commands_of_a_run(count: u32) -> usize {
    let imap = server(count);
    imap.world().commands_left = Some(100_000);
    assert_eq!(sync(&request(&imap)).errors, Vec::<String>::new());
    100_000 - imap.world().commands_left.unwrap()
}

#[test]
fn a_limit_reached_while_mail_comes_down_holds_no_message_back() {
    let all = commands_of_a_run(300);
    let mut stopped = 0;
    let mut said_more = Vec::new();
    for left in 1..=all {
        let imap = server(300);
        imap.world().commands_left = Some(left);
        let result = sync(&request(&imap));
        let came = inbox(&result);
        // What the server said, once; nothing of the lost connection that would come of asking on.
        if result.errors.len() > 1 {
            said_more.push(format!("{left} of {all}: {:?}", result.errors));
        }
        // Nor is a folder taken for one the server won't open.
        assert_eq!(result.not_opened, Vec::<String>::new(), "{left}");
        for delta in result.folders.iter().filter(|f| f.remote == "INBOX") {
            assert_eq!(delta.failed, Vec::<u32>::new(), "{left}");
            // Nothing below what is missing is said to have been read.
            assert!(came.len() == 300 || (!delta.complete && delta.uid_seen == 0), "{left}");
        }
        if !came.is_empty() && came.len() < 300 {
            stopped += 1;
            assert!(result.errors[0].contains("Too many requests"), "{:?}", result.errors);
            // The newest are here, and the run made no connection more after the refusal.
            assert_eq!(came, (301 - u32::try_from(came.len()).unwrap()..=300).collect::<Vec<_>>());
        }
        // Later, the server answers again: the rest comes down.
        imap.world().commands_left = None;
        let known =
            FolderState { id: 100, kind: FolderKind::Inbox, remote: "INBOX".into(), uid_validity: 7, known_uids: came.clone(), ..Default::default() };
        let mut again = request(&imap);
        again.folders[0] = known;
        let rest = sync(&again);
        assert_eq!(rest.errors, Vec::<String>::new());
        assert_eq!(came.len() + inbox(&rest).len(), 300, "{left}");
    }
    assert_eq!(said_more, Vec::<String>::new());
    assert!(stopped >= 4, "{stopped}");
}
