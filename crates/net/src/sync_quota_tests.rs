// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How full the mailbox is on its server (QUOTA, RFC 9208, #2089): asked after the folders are
//! read where the server offers it; one that refuses it still has its mail read.

use mailcraft_model::{AccountKind, Quota, Server};

use super::*;
use crate::fake::{Fake, FakeMailbox, ImapWorld};

fn run(quota: &str) -> SyncResult {
    run_with(quota, "", Vec::new())
}

fn run_with(quota: &str, quota_after: &str, ops: Vec<RemoteOp>) -> SyncResult {
    let (_server, request) = request(quota, quota_after, ops);
    sync(&request)
}

/// The server, which answers for as long as it is held, and what to ask it.
fn request(quota: &str, quota_after: &str, ops: Vec<RemoteOp>) -> (Fake<ImapWorld>, SyncRequest) {
    let messages = vec![crate::fake::FakeMessage::new(1, "", "Subject: Offer\r\n\r\nHello\r\n")];
    let inbox = FakeMailbox { raw: "INBOX".into(), flags: String::new(), uid_validity: 7, messages, refuse_open: false, next_uid: 0 };
    let filed = vec![crate::fake::FakeMessage::new(1, "", "Subject: Filed\r\n\r\nHello\r\n")];
    let archive = FakeMailbox { raw: "Archive".into(), flags: String::new(), uid_validity: 7, messages: filed, refuse_open: false, next_uid: 0 };
    let imap = Fake::imap(ImapWorld {
        user: "ada".into(),
        password: "hunter2".into(),
        mailboxes: vec![inbox, archive],
        uidplus: true,
        quota: quota.into(),
        quota_after: quota_after.into(),
        ..Default::default()
    });
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
        username: "ada".into(),
        ..Default::default()
    };
    let folders = vec![FolderState { id: 1, remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, ..Default::default() }];
    (imap, SyncRequest { account, password: "hunter2".into(), folders, ops, ..Default::default() })
}

#[test]
fn a_run_says_how_full_the_mailbox_is() {
    let full = run("900 1000");
    assert_eq!(full.quota, Some(Quota { used: 900 * 1024, limit: 1000 * 1024 }));
    // Not offered, offered and refused, or without a limit: nothing is said, and the run goes on.
    for quota in ["", "NO", "5 0"] {
        let result = run(quota);
        assert_eq!((result.quota, result.errors.len(), result.listed.len()), (None, 0, 2), "{quota}: {:?}", result.errors);
    }
}

/// Messages deleted for good make room, and the run says so: it is asked once, after them. A
/// server that refuses then doesn't say, and nothing has failed.
#[test]
fn a_run_that_deletes_says_how_full_it_is_afterwards() {
    for (after, used) in [("100 1000", Some(100)), ("NO", None)] {
        let result = run_with("950 1000", after, vec![RemoteOp::Delete { from: "INBOX".into(), uid: 1 }]);
        assert_eq!((result.deleted.len(), result.errors.len()), (1, 0), "{after}: {:?}", result.errors);
        assert_eq!(result.quota, used.map(|used| Quota { used: used * 1024, limit: 1000 * 1024 }), "{after}");
    }
}

/// An answer that can't be had at all (the connection goes) costs no mail: the figure is asked
/// after the folders are read.
#[test]
fn a_quota_answer_that_breaks_the_connection_leaves_the_folders_read() {
    let result = run("DROP");
    assert_eq!(result.folders.iter().map(|f| f.new.len()).sum::<usize>(), 2, "{:?}", result.errors);
    assert_eq!((result.errors.len(), result.quota), (1, None), "{:?}", result.errors);
}

/// A run that only tells the server what changed can be called off while the server is slow to
/// finish about the quota, and what it deleted is still said. (A server that says nothing at all
/// is noticed at the socket's own timeout, as anywhere in a run.)
#[test]
fn a_slow_quota_after_a_deletion_can_be_called_off() {
    let (_server, ask) = request("950 1000", "TRICKLE", vec![RemoteOp::Delete { from: "INBOX".into(), uid: 1 }]);
    let ask = SyncRequest { push_only: true, ..ask };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let started = std::time::Instant::now();
    let mut deleted = 0;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(2));
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        sync_with(&ask, &cancel, &mut |piece| deleted += piece.deleted.len());
    });
    assert_eq!(deleted, 1);
    assert!(started.elapsed() < std::time::Duration::from_secs(20), "{:?}", started.elapsed());
}
