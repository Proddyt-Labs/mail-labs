// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2160: a server that stalls when many STATUS commands come at once still has all its folders
//! read, and is asked one at a time from then on; a server that takes them at once still gets
//! them at once.

use mailcraft_model::{AccountKind, Server};

use super::*;
use crate::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};

const PASSWORD: &str = "hunter2";
const FOLDERS: usize = 8;

fn mailbox(raw: &str, flags: &str) -> FakeMailbox {
    let messages = (1..=2)
        .map(|uid| FakeMessage {
            uid,
            flags: String::new(),
            internal_date: " 1-Jul-2003 09:52:37 +0000".into(),
            body: format!("From: Bob <bob@example.org>\r\nSubject: Hello {uid}\r\nMessage-ID: <m{uid}@example.org>\r\n\r\nHi.\r\n").into_bytes(),
            claimed_size: None,
        })
        .collect();
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity: 7, messages, refuse_open: false, next_uid: 0 }
}

/// An Inbox and [`FOLDERS`] more; `user` keeps each test's server apart in what is remembered.
fn server(user: &str, stall_over: Option<usize>) -> FakeImap {
    let mut mailboxes = vec![mailbox("INBOX", "\\HasNoChildren")];
    mailboxes.extend((0..FOLDERS).map(|n| mailbox(&format!("Label{n}"), "\\HasNoChildren")));
    Fake::imap(ImapWorld { user: user.into(), password: PASSWORD.into(), mailboxes, stall_on_status_over: stall_over, ..Default::default() })
}

fn request(imap: &FakeImap, user: &str) -> SyncRequest {
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
        username: user.into(),
        ..Default::default()
    };
    SyncRequest { account, password: PASSWORD.into(), ..Default::default() }
}

fn run(request: &SyncRequest) -> SyncResult {
    // A stalled answer is given up on after half a second.
    let limits = Limits { patience: Patience { io: Duration::from_millis(500), ..Patience::default() }, ..Limits::in_pieces() };
    let mut whole = SyncResult::default();
    sync_as(request, limits, Host::default(), &AtomicBool::new(false), &mut |piece| whole.absorb(piece));
    whole
}

fn read(result: &SyncResult) -> BTreeSet<String> {
    result.folders.iter().map(|f| f.remote.clone()).collect()
}

#[test]
fn a_server_that_stalls_on_many_status_at_once_still_has_every_folder_read() {
    let imap = server("stalls", Some(3));
    let request = request(&imap, "stalls");
    let first = run(&request);
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(read(&first).len(), FOLDERS + 1, "{:?}", read(&first));
    assert_eq!(imap.world().connections, 2, "one fresh connection after the stall");

    // The next run doesn't wait for the stall again: one connection, each folder asked alone.
    imap.world().status_at_once = 0;
    let second = run(&request);
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!(read(&second).len(), FOLDERS + 1);
    assert_eq!(imap.world().connections, 3);
    assert_eq!(imap.world().status_at_once, 1, "no batch was sent the second time");
}

#[test]
fn a_server_that_allows_one_session_still_has_every_folder_read_after_a_stall() {
    let imap = server("one-session", Some(3));
    imap.world().max_sessions = Some(1);
    let first = run(&request(&imap, "one-session"));
    assert!(first.errors.is_empty(), "{:?}", first.errors);
    assert_eq!(read(&first).len(), FOLDERS + 1, "{:?}", read(&first));
}

#[test]
fn a_server_that_takes_many_status_at_once_still_gets_them_at_once() {
    let imap = server("batches", None);
    let request = request(&imap, "batches");
    for _ in 0..2 {
        let result = run(&request);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(read(&result).len(), FOLDERS + 1);
    }
    let world = imap.world();
    assert_eq!(world.connections, 2);
    assert!(world.status_at_once > 3, "{}", world.status_at_once);
}
