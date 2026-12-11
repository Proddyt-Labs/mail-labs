// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2160: a server that stalls when many STATUS commands come at once still has all its folders
//! read, and is asked one at a time from then on once it has done so twice in a row; a server
//! that takes them at once still gets them at once, also after one passing failure (#2426).

use mailcraft_model::{AccountKind, Server};

use std::sync::Arc;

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

    // Once may have been a passing drop: the batch is tried again, and stalls again.
    let second = run(&request);
    assert!(second.errors.is_empty(), "{:?}", second.errors);
    assert_eq!(imap.world().connections, 4, "a batch again, and a fresh connection after it");

    // Twice in a row: the next run doesn't wait for the stall again: one connection, each
    // folder asked alone.
    imap.world().status_at_once = 0;
    let third = run(&request);
    assert!(third.errors.is_empty(), "{:?}", third.errors);
    assert_eq!(read(&third).len(), FOLDERS + 1);
    assert_eq!(imap.world().connections, 5);
    assert_eq!(imap.world().status_at_once, 1, "no batch was sent the third time");
}

#[test]
fn a_batch_that_goes_between_two_failures_keeps_the_server_asked_in_batches() {
    // #2426: a passing drop now and then never makes a server one-at-a-time.
    let imap = server("now-and-then", Some(3));
    let request = request(&imap, "now-and-then");
    assert!(run(&request).errors.is_empty());
    imap.world().stall_on_status_over = None;
    assert!(run(&request).errors.is_empty());
    imap.world().stall_on_status_over = Some(3);
    assert!(run(&request).errors.is_empty());
    imap.world().stall_on_status_over = None;
    imap.world().status_at_once = 0;
    assert!(run(&request).errors.is_empty());
    assert!(imap.world().status_at_once > 3, "still asked in a batch: {}", imap.world().status_at_once);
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
fn a_password_refused_on_the_fresh_connection_is_sent_once_not_again() {
    // #2426: the password changes on the server while the batch stalls; the fresh connection's
    // refused sign-in is not tried again (that could lock the account out).
    let imap = server("changed", Some(3));
    imap.world().password_good_for = Some(1);
    let result = run(&request(&imap, "changed"));
    assert!(!result.errors.is_empty(), "the refusal is said");
    let world = imap.world();
    assert_eq!(world.sent("LOGIN"), 2, "the first sign-in and one refused one: {:?}", world.log);
    assert_eq!(world.connections, 2);
}

/// A STARTTLS account on `imap`; with `later_breaks`, only the first handshake is a real one.
fn starttls_request(imap: &FakeImap, user: &str, config: Arc<rustls::ServerConfig>, later_breaks: bool) -> SyncRequest {
    let handshakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    imap.world().offer_starttls = true;
    imap.world().starttls_upgrade = Some(Arc::new(move |mut stream| -> Box<dyn crate::fake::MailIo> {
        if !later_breaks || handshakes.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            return Box::new(rustls::StreamOwned::new(connection, stream));
        }
        // No handshake, as a certificate the client won't take ends it.
        let _ = std::io::Write::write_all(&mut stream, b"this is no handshake\r\n");
        stream
    }));
    let mut request = request(imap, user);
    request.account.incoming.as_mut().unwrap().security = Security::StartTls;
    request
}

#[test]
fn a_failed_handshake_on_the_fresh_connection_is_not_tried_again() {
    // #2426: a certificate the fresh connection won't take is no passing outage.
    crate::tls_test_support::with_tls(|config| {
        let imap = server("bad-cert", Some(3));
        let result = run(&starttls_request(&imap, "bad-cert", config, true));
        assert!(!result.errors.is_empty(), "the failure is said");
        let world = imap.world();
        assert_eq!(world.connections, 2, "{:?}", world.log);
    });
}

#[test]
fn a_refused_starttls_on_the_fresh_connection_is_not_tried_again() {
    // #2426: NO to STARTTLS is no refused session; it is said, not asked again.
    crate::tls_test_support::with_tls(|config| {
        let imap = server("no-tls", Some(3));
        let request = starttls_request(&imap, "no-tls", config, false);
        imap.world().starttls_good_for = Some(1);
        let result = run(&request);
        assert!(!result.errors.is_empty(), "the refusal is said");
        let world = imap.world();
        assert_eq!(world.sent("STARTTLS"), 2, "{:?}", world.log);
        assert_eq!(world.connections, 2);
    });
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
