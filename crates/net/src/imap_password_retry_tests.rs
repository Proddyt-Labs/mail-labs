// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Initial password authentication retries never replay delivery or mailbox work.

use crate::fake::{Fake, ImapWorld, SmtpWorld};
use crate::sync::{Host, Limits, sync_as};
use mailcraft_model::sync::{SyncRequest, SyncResult};
use mailcraft_model::{Account, Address, Message, OAuth, Security, Server};
use mailcraft_proto::ProtoError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

const PASSWORD: &str = "synthetic-password";
const REFUSAL: &str = "NO [AUTHENTICATIONFAILED] synthetic refusal";

fn peer(replies: &[&str], plain: bool) -> crate::fake::FakeImap {
    Fake::imap(ImapWorld {
        user: "user@example.org".into(),
        password: PASSWORD.into(),
        plain,
        sasl_ir: true,
        password_replies: replies.iter().map(|reply| reply.to_string()).collect(),
        ..Default::default()
    })
}

fn request(port: u16) -> SyncRequest {
    SyncRequest {
        account: Account {
            id: 7,
            email: "user@example.org".into(),
            incoming: Some(Server { host: "127.0.0.1".into(), port, security: Security::None }),
            ..Default::default()
        },
        password: PASSWORD.into(),
        ..Default::default()
    }
}

fn limits(delay: Duration) -> Limits {
    Limits { password_retry_delay: Some(delay), ..Limits::in_pieces() }
}

fn run(request: &SyncRequest, limits: Limits, stop: &AtomicBool, files_sent: bool) -> (SyncResult, Vec<SyncResult>) {
    let mut result = SyncResult::default();
    let mut pieces = Vec::new();
    sync_as(request, limits, Host { files_sent, ..Default::default() }, stop, &mut |piece| {
        pieces.push(piece.clone());
        result.absorb(piece);
    });
    (result, pieces)
}

#[test]
fn a_first_password_refusal_reconnects_once_after_a_delay_without_replaying_smtp() {
    for (plain, files_sent) in [(false, false), (false, true), (true, false), (true, true)] {
        let imap = peer(&[REFUSAL], plain);
        if !files_sent {
            imap.world().mailboxes.push(crate::fake::FakeMailbox {
                raw: "Sent".into(),
                flags: "\\Sent".into(),
                uid_validity: 11,
                messages: Vec::new(),
                refuse_open: false,
                next_uid: 1,
            });
        }
        let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
        let mut request = request(imap.port);
        request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
        request.outbox = vec![Message {
            id: 41,
            to: vec![Address::new("Recipient", "recipient@example.org")],
            subject: "Synthetic delivery".into(),
            ..Default::default()
        }];
        let start = Instant::now();
        let (result, pieces) = run(&request, limits(Duration::from_millis(20)), &AtomicBool::new(false), files_sent);
        assert!(start.elapsed() >= Duration::from_millis(20));
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.auth_refused, Some(false));
        assert!(pieces.iter().all(|piece| piece.auth_refused == Some(false) && piece.errors.is_empty()));
        assert_eq!(result.sent, [41]);
        assert_eq!(smtp.world().delivered.len(), 1);
        assert_eq!(smtp.world().connections, 1);
        let world = imap.world();
        assert_eq!(world.connections, 2);
        assert_eq!(world.log.iter().filter(|line| line.contains(" APPEND ")).count(), usize::from(!files_sent));
        let command = if plain { " AUTHENTICATE PLAIN" } else { " LOGIN " };
        assert_eq!(world.log.iter().filter(|line| line.contains(command)).count(), 2);
        let second_auth = world.log.iter().rposition(|line| line.contains(command)).unwrap();
        assert!(!world.log.iter().take(second_auth).any(|line| line.contains(" LIST ") || line.contains(" SELECT ") || line.contains(" APPEND ")));
    }
}

#[test]
fn a_failed_replacement_preserves_the_first_refusal_but_an_initial_service_failure_does_not_invent_one() {
    for (replies, refused, expected_connections, expected_errors) in [
        (vec![REFUSAL, REFUSAL], true, 2, 1),
        (vec![REFUSAL, "DROP"], true, 2, 1),
        (vec![REFUSAL, "NO [UNAVAILABLE] sign-in service unavailable"], true, 2, 1),
        // The password went out inline (SASL-IR): BAD is about it, so no LOGIN sends it again.
        (vec![REFUSAL, "BAD unsupported authentication"], true, 2, 1),
        (vec!["NO [UNAVAILABLE] sign-in service unavailable"], false, 1, 1),
        (vec!["BAD unsupported authentication"], false, 1, 1),
    ] {
        let imap = peer(&replies, true);
        let (result, _) = run(&request(imap.port), limits(Duration::from_millis(1)), &AtomicBool::new(false), false);
        assert_eq!(imap.world().connections, expected_connections);
        assert_eq!(result.auth_refused, Some(refused), "{:?}", result.errors);
        assert_eq!(result.errors.len(), expected_errors, "{:?}", result.errors);
        if refused {
            assert!(result.errors[0].contains("synthetic refusal"), "{:?}", result.errors);
        }
        assert!(!format!("{result:?}").contains(PASSWORD));
    }
}

#[test]
fn a_bad_answer_falls_back_to_login_only_before_the_password_went_out_and_never_on_the_retry() {
    // SASL-IR: the password went out with the command, so a BAD never leads to LOGIN.
    let imap = peer(&["BAD unsupported authentication"], true);
    let (result, _) = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    assert!(!imap.world().log.iter().any(|line| line.contains(" LOGIN ")));
    // Without SASL-IR, a BAD before the `+` on the first attempt falls back to LOGIN.
    let imap = peer(&["EARLY BAD unsupported authentication"], true);
    imap.world().sasl_ir = false;
    let (result, _) = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.auth_refused, Some(false));
    assert_eq!(imap.world().log.iter().filter(|line| line.contains(" LOGIN ")).count(), 1);
    // A refusal, then the same BAD on the retry: the refusal stands and the mechanism never changes.
    for sasl_ir in [true, false] {
        let bad = if sasl_ir { "BAD unsupported authentication" } else { "EARLY BAD unsupported authentication" };
        let imap = peer(&[REFUSAL, bad], true);
        imap.world().sasl_ir = sasl_ir;
        let (result, _) = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
        assert_eq!(imap.world().connections, 2);
        assert_eq!(result.auth_refused, Some(true), "{:?}", result.errors);
        assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
        assert!(result.errors[0].contains("synthetic refusal"), "{:?}", result.errors);
        assert!(!imap.world().log.iter().any(|line| line.contains(" LOGIN ")));
    }
}

#[test]
fn cancelling_the_delay_prevents_the_second_connection_even_when_a_sent_copy_is_owed() {
    for sent_copy in [false, true] {
        let imap = peer(&[REFUSAL], true);
        let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
        let mut request = request(imap.port);
        if sent_copy {
            request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
            request.outbox.push(Message {
                id: 41,
                to: vec![Address::new("Recipient", "recipient@example.org")],
                subject: "Synthetic delivery".into(),
                ..Default::default()
            });
        }
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let task = scope.spawn(|| run(&request, limits(Duration::from_secs(2)), &stop, false));
            let deadline = Instant::now() + Duration::from_secs(10);
            while !imap.world().password_replies.is_empty() {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            std::thread::sleep(Duration::from_millis(25));
            stop.store(true, Ordering::Relaxed);
            let (result, _) = task.join().unwrap();
            assert!(result.stopped);
            assert_eq!(result.auth_refused, Some(false));
            assert!(result.errors.is_empty());
            if sent_copy {
                // The copy waits to go up with the next run (#2657).
                assert!(result.unfiled.is_empty() && result.filing.iter().map(|(id, _)| *id).eq([41]), "{result:?}");
            }
        });
        assert_eq!(imap.world().connections, 1);
        assert_eq!(smtp.world().delivered.len(), usize::from(sent_copy));
    }
}

#[test]
fn cancelling_the_replacement_greeting_never_submits_the_password_even_when_a_sent_copy_is_owed() {
    for sent_copy in [false, true] {
        let imap = peer(&[REFUSAL], true);
        let greeting = Arc::new(Barrier::new(2));
        imap.world().greeting_barrier_after_first = Some(greeting.clone());
        let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
        let mut request = request(imap.port);
        if sent_copy {
            request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
            request.outbox.push(Message {
                id: 41,
                to: vec![Address::new("Recipient", "recipient@example.org")],
                subject: "Synthetic delivery".into(),
                ..Default::default()
            });
        }
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let task = scope.spawn(|| run(&request, limits(Duration::ZERO), &stop, false));
            let deadline = Instant::now() + Duration::from_secs(10);
            while imap.world().connections < 2 {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            stop.store(true, Ordering::Relaxed);
            greeting.wait();
            let (result, _) = task.join().unwrap();
            assert!(result.stopped);
            assert_eq!(result.auth_refused, Some(false));
            assert!(result.errors.is_empty(), "{:?}", result.errors);
            assert!(result.unfiled.is_empty());
            assert_eq!(result.filing.iter().map(|(id, _)| *id).collect::<Vec<_>>(), if sent_copy { vec![41] } else { Vec::new() });
        });
        assert_eq!(imap.world().connections, 2);
        assert_eq!(imap.world().log.iter().filter(|line| line.contains(" AUTHENTICATE PLAIN")).count(), 1);
        assert_eq!(smtp.world().delivered.len(), usize::from(sent_copy));
    }
}

#[test]
fn replacement_tls_failure_preserves_the_first_refusal_unless_cancelled() {
    for cancelled in [false, true] {
        crate::tls_test_support::with_tls(|config| {
            let stop = Arc::new(AtomicBool::new(false));
            let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let cancel = stop.clone();
            let handshakes = seen.clone();
            let imap = peer(&[REFUSAL], true);
            {
                let mut world = imap.world();
                world.offer_starttls = true;
                world.starttls_upgrade = Some(Arc::new(move |mut stream| -> Box<dyn crate::fake::MailIo> {
                    if handshakes.fetch_add(1, Ordering::Relaxed) == 0 {
                        let connection = rustls::ServerConnection::new(config.clone()).unwrap();
                        return Box::new(rustls::StreamOwned::new(connection, stream));
                    }
                    // Leave the replacement's ClientHello unanswered. Its timeout
                    // retains the first refusal unless the owner cancelled.
                    let mut first_byte = [0];
                    std::io::Read::read_exact(&mut stream, &mut first_byte).unwrap();
                    cancel.store(cancelled, Ordering::Relaxed);
                    let _ = std::io::copy(&mut stream, &mut std::io::sink());
                    stream
                }));
            }
            let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
            let mut request = request(imap.port);
            request.account.incoming.as_mut().unwrap().security = Security::StartTls;
            request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
            request.outbox.push(Message {
                id: 41,
                to: vec![Address::new("Recipient", "recipient@example.org")],
                subject: "Synthetic delivery".into(),
                ..Default::default()
            });
            let mut limits = limits(Duration::ZERO);
            limits.patience.io = Duration::from_millis(500);
            let (result, _) = run(&request, limits, &stop, false);
            assert_eq!(seen.load(Ordering::Relaxed), 2);
            assert_eq!(result.stopped, cancelled);
            assert_eq!(result.auth_refused, Some(!cancelled));
            assert_eq!(result.errors.is_empty(), cancelled, "{:?}", result.errors);
            if !cancelled {
                assert!(result.errors[0].contains("synthetic refusal"));
            }
            assert!(result.unfiled.is_empty() && result.filing.iter().map(|(id, _)| *id).eq([41]), "{result:?}");
            assert_eq!(smtp.world().delivered.len(), 1);
            assert_eq!(imap.world().log.iter().filter(|line| line.contains(" AUTHENTICATE PLAIN")).count(), 1);
        });
    }
}

#[test]
fn ordinary_sync_oauth_tls_and_local_validation_do_not_gain_password_retries() {
    let imap = peer(&[REFUSAL], true);
    let (result, _) = run(&request(imap.port), Limits::in_pieces(), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1);
    assert_eq!(result.auth_refused, Some(true));
    let imap = peer(&[], true);
    let mut ask = request(imap.port);
    ask.account.oauth = Some(OAuth::default());
    ask.access_token = "synthetic-token".into();
    let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1);
    assert!(!result.errors.is_empty());
    let imap = peer(&[], false);
    imap.world().login_disabled = true;
    let _ = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1);
    let mut ask = request(imap.port);
    ask.password.clear();
    let _ = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1);
    let imap = peer(&[], true);
    let mut ask = request(imap.port);
    ask.account.incoming.as_mut().unwrap().security = Security::StartTls;
    let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1);
    assert_eq!(result.auth_refused, Some(false));
    assert!(!result.errors.is_empty());
}

#[test]
fn successful_authentication_allows_a_fresh_single_retry_in_a_new_run() {
    let imap = peer(&[REFUSAL], true);
    let ask = request(imap.port);
    for _ in 0..2 {
        let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.auth_refused, Some(false));
        imap.world().password_replies = vec![REFUSAL.into()];
    }
    assert_eq!(imap.world().connections, 4);
}

#[test]
fn desktop_entrypoint_uses_the_bounded_two_second_retry() {
    let imap = peer(&[REFUSAL], true);
    let mut result = SyncResult::default();
    let start = Instant::now();
    crate::sync_with_password_retry(&request(imap.port), &AtomicBool::new(false), &mut |piece| result.absorb(piece));
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.auth_refused, Some(false));
    assert_eq!(imap.world().connections, 2);
    assert!(start.elapsed() >= Duration::from_secs(2));
}

#[test]
fn changed_password_methods_never_downgrade_or_erase_the_first_refusal() {
    for (first_plain, second_plain, login_disabled) in [(true, false, false), (false, true, false), (false, false, true)] {
        let imap = peer(&[REFUSAL], first_plain);
        imap.world().password_methods_after_reply = Some((second_plain, login_disabled));
        let (result, _) = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
        assert_eq!(imap.world().connections, 2);
        assert_eq!(result.auth_refused, Some(true), "{:?}", result.errors);
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("synthetic refusal"));
        let world = imap.world();
        assert_eq!(world.log.iter().filter(|line| line.contains(" AUTHENTICATE PLAIN") || line.contains(" LOGIN ")).count(), 1);
        if first_plain {
            assert!(!world.log.iter().any(|line| line.contains(" LOGIN ")));
        }
    }
}

#[test]
fn oauth_post_authentication_token_expiry_is_a_refusal_the_run_says_itself() {
    let imap = Fake::imap(ImapWorld {
        user: "user@example.org".into(),
        token: "synthetic-token".into(),
        sasl_ir: true,
        answers: vec![(" LIST ".into(), "{tag} NO [AUTHENTICATIONFAILED] AccessTokenExpired\r\n".into())],
        ..Default::default()
    });
    let mut ask = request(imap.port);
    ask.account.oauth = Some(OAuth::default());
    ask.access_token = "synthetic-token".into();
    let (result, pieces) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(imap.world().connections, 1, "OAuth never gains the password retry");
    assert_eq!(result.auth_refused, Some(true), "the run says a token let go of part-way, not the words of its problem");
    assert!(pieces.iter().all(|piece| piece.auth_refused.is_some()));
    assert!(result.errors.iter().any(|error| error.contains("AccessTokenExpired")), "{:?}", result.errors);
    assert!(!format!("{result:?}").contains("synthetic-token"));
}

/// A setting that keeps an OAuth run from going (a Microsoft sign-in for a server that isn't
/// Microsoft's) is no refused sign-in, though its words say "sign-in": the run's verdict is
/// `Some(false)`, so the window never marks the account for a sign-in that wouldn't help (#1556,
/// review thread 14). A password account's is the same.
#[test]
fn a_setting_that_stops_an_oauth_run_is_no_refused_sign_in() {
    let mut ask = request(1);
    ask.account.oauth = Some(OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() });
    ask.account.incoming = Some(Server { host: "imap.example.org".into(), port: 993, security: Security::Tls });
    ask.access_token = "synthetic-token".into();
    let (result, pieces) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert!(result.errors.iter().any(|error| error.contains("sign-in")), "{:?}", result.errors);
    assert_eq!(result.auth_refused, Some(false));
    assert!(pieces.iter().all(|piece| piece.auth_refused == Some(false)), "{pieces:?}");
    // The same with no token to go with ("sign in to … first"): no server was asked.
    ask.account.incoming = Some(Server { host: "127.0.0.1".into(), port: 1, security: Security::None });
    ask.access_token.clear();
    let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert!(result.errors.iter().any(|error| error.contains("sign in")), "{:?}", result.errors);
    assert_eq!(result.auth_refused, Some(false));
}

/// Microsoft ends the session with a BYE when the token runs out part-way: a refusal of the run's
/// own saying for an account signed in on the page; the same words from a password account's
/// server are not a sign-in turned down.
#[test]
fn a_session_ended_for_a_spent_token_is_a_refusal() {
    let bye = "* BYE Session invalidated - AccessTokenExpired\r\n";
    let imap = Fake::imap(ImapWorld {
        user: "user@example.org".into(),
        token: "synthetic-token".into(),
        sasl_ir: true,
        answers: vec![(" LIST ".into(), bye.into())],
        ..Default::default()
    });
    let mut ask = request(imap.port);
    ask.account.oauth = Some(OAuth::default());
    ask.access_token = "synthetic-token".into();
    let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert_eq!(result.auth_refused, Some(true), "{:?}", result.errors);
    // The same BYE, and the same code on a command, from a password account's server: no sign-in
    // turned down, so its password is kept (#1556 review).
    for answer in [bye.to_string(), "{tag} NO [AUTHENTICATIONFAILED] AccessTokenExpired\r\n".to_string()] {
        let imap = Fake::imap(ImapWorld {
            user: "user@example.org".into(),
            password: PASSWORD.into(),
            plain: true,
            sasl_ir: true,
            answers: vec![(" LIST ".into(), answer.clone())],
            ..Default::default()
        });
        let (result, _) = run(&request(imap.port), limits(Duration::ZERO), &AtomicBool::new(false), false);
        assert!(result.errors.iter().any(|error| error.contains("AccessTokenExpired")), "{answer}: {:?}", result.errors);
        assert_eq!(result.auth_refused, Some(false), "{answer}: {:?}", result.errors);
    }
}

/// A token let go of is known by the server's code or its BYE, never by the words of an error:
/// a recipient refused whose address reads `accesstokenexpired@…`, or a folder the server
/// refuses with those words but without the code, is no sign-in turned down (#1556 review).
#[test]
fn words_that_name_a_spent_token_are_no_refusal() {
    let rcpt = "accesstokenexpired@example.org";
    let imap = Fake::imap(ImapWorld {
        user: "user@example.org".into(),
        token: "synthetic-token".into(),
        sasl_ir: true,
        answers: vec![(" LIST ".into(), "{tag} NO [TRYCREATE] no folder [AUTHENTICATIONFAILED] AccessTokenExpired\r\n".into())],
        ..Default::default()
    });
    let smtp =
        Fake::smtp(SmtpWorld { user: "user@example.org".into(), token: "synthetic-token".into(), refuse: vec![rcpt.into()], ..Default::default() });
    let mut ask = request(imap.port);
    ask.account.oauth = Some(OAuth::default());
    ask.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
    ask.access_token = "synthetic-token".into();
    ask.outbox = vec![Message { id: 9, to: vec![Address::new("", rcpt)], subject: "Hello".into(), ..Default::default() }];
    let (result, _) = run(&ask, limits(Duration::ZERO), &AtomicBool::new(false), false);
    assert!(result.errors.iter().any(|error| error.contains(rcpt) && error.contains("550")), "{:?}", result.errors);
    assert!(result.errors.iter().any(|error| error.contains("no folder [AUTHENTICATIONFAILED]")), "{:?}", result.errors);
    assert_eq!(result.auth_refused, Some(false), "{:?}", result.errors);
}

/// #2804: a NO that doesn't say the password is wrong is no refusal of it, and isn't answered by
/// showing the password again.
#[test]
fn a_no_for_another_reason_is_not_a_refused_password_and_is_not_tried_again() {
    for (reply, ask) in [
        ("NO [LIMIT] LOGIN Rate limit hit", false),
        ("NO [UNAVAILABLE] Try later", false),
        ("NO [INUSE] Mailbox in use", false),
        ("NO [ALERT] Too many simultaneous connections. (Failure)", true),
        ("NO Login failed", true),
    ] {
        for plain in [false, true] {
            let imap = peer(&[reply], plain);
            let (result, _) = run(&request(imap.port), limits(Duration::from_millis(20)), &AtomicBool::new(false), false);
            let no = result.sign_in_unclear.as_ref().unwrap();
            assert_eq!((result.auth_refused, no.ask, &no.said), (Some(false), ask, &result.errors[0]), "{reply}");
            assert!(result.errors[0].contains("sign-in failed: ") && !result.errors[0].contains(PASSWORD), "{:?}", result.errors);
            assert_eq!(imap.world().connections, 1, "{reply}");
        }
    }
}

/// The same of the outgoing server: the password is kept, what waits stays, and mail still comes in.
#[test]
fn an_outgoing_server_that_says_no_for_another_reason_holds_up_only_what_is_sent() {
    let imap = peer(&[], false);
    let smtp = Fake::smtp(SmtpWorld {
        user: "user@example.org".into(),
        password: PASSWORD.into(),
        auth: true,
        refused_sign_in: "550 5.7.1 Too many sign-ins today".into(),
        ..Default::default()
    });
    let mut request = request(imap.port);
    request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
    request.outbox = vec![Message { id: 41, to: vec![Address::new("", "recipient@example.org")], subject: "Waits".into(), ..Default::default() }];
    let (result, _) = run(&request, limits(Duration::from_millis(20)), &AtomicBool::new(false), true);
    assert_eq!((result.auth_refused, result.sign_in_unclear, result.signed_in), (Some(false), None, true));
    let no = result.smtp_sign_in_unclear.unwrap();
    assert!(no.ask && no.said == result.errors[0], "{no:?}");
    assert!(result.sent.is_empty() && smtp.world().delivered.is_empty());
    assert_eq!((result.errors.len(), smtp.world().connections, imap.world().connections), (1, 1, 1), "{:?}", result.errors);
}

/// Third review: the server answers a password with BAD (or anything but NO). Is the run's answer one
/// that makes the next automatic try wait?
#[test]
fn r3_a_password_answered_with_bad_is_an_unclear_sign_in_too() {
    for plain in [false, true] {
        let imap = peer(&["BAD Invalid user name or password"], plain);
        let (result, _) = run(&request(imap.port), limits(Duration::from_millis(20)), &AtomicBool::new(false), false);
        assert!(result.auth_refused == Some(true) || result.sign_in_unclear.is_some(), "{:?} {:?}", result.auth_refused, result.errors);
    }
}

/// The server hangs up on the password, or the network does: it may be good, so nobody is asked for
/// another, and it waits before it is shown again. Before the password went out it is only trouble with
/// the connection.
#[test]
fn hanging_up_on_a_password_is_a_sign_in_turned_away_that_asks_nobody() {
    for plain in [false, true] {
        let imap = peer(&["DROP"], plain);
        let (result, _) = run(&request(imap.port), limits(Duration::from_millis(20)), &AtomicBool::new(false), false);
        let no = result.sign_in_unclear.unwrap();
        assert_eq!((result.auth_refused, no.ask, imap.world().connections), (Some(false), false, 1), "{:?}", result.errors);
    }
    let imap = peer(&[], true);
    imap.world().sasl_ir = false;
    imap.world().hang_up_on = Some("AUTHENTICATE".into());
    let (result, _) = run(&request(imap.port), limits(Duration::from_millis(20)), &AtomicBool::new(false), false);
    assert!(result.sign_in_unclear.is_none() && !result.errors.is_empty(), "{result:?}");
    // The outgoing server.
    let imap = peer(&[], false);
    let smtp = Fake::smtp(SmtpWorld { auth: true, refused_sign_in: "DROP".into(), ..Default::default() });
    let mut request = request(imap.port);
    request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
    request.outbox = vec![Message { id: 41, to: vec![Address::new("", "recipient@example.org")], subject: "Waits".into(), ..Default::default() }];
    let (result, _) = run(&request, limits(Duration::from_millis(20)), &AtomicBool::new(false), true);
    assert_eq!(result.smtp_sign_in_unclear.map(|no| no.ask), Some(false), "{:?}", result.errors);
}

/// A run that only sends leaves the incoming server alone, and the copy for Sent goes up with a later one.
#[test]
fn a_run_that_only_sends_never_signs_in_to_the_incoming_server() {
    let imap = peer(&[], false);
    let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
    let mut request = request(imap.port);
    request.send_only = true;
    request.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
    request.outbox = vec![Message { id: 41, to: vec![Address::new("", "recipient@example.org")], subject: "Goes".into(), ..Default::default() }];
    let (result, _) = run(&request, limits(Duration::from_millis(20)), &AtomicBool::new(false), false);
    assert_eq!((result.errors, result.sent, result.unfiled, result.signed_in), (vec![], vec![41], vec![], false));
    assert_eq!((smtp.world().delivered.len(), imap.world().connections), (1, 0));
}

/// Called off here once the password went out: that is no word of the server's.
#[test]
fn a_sign_in_called_off_after_the_password_went_out_is_not_a_no() {
    let io = |why: &'static str| ProtoError::Io(why.into());
    assert_eq!(crate::sync::after_password(io(crate::transport::STOPPED), true), io(crate::transport::STOPPED));
    assert!(matches!(crate::sync::after_password(io("the server closed the connection"), true), ProtoError::SignInBusy(_)));
}

/// An outgoing 535 to the shared password says that it is wrong only where no incoming server is
/// there to say so (#2804).
#[test]
fn an_outgoing_no_is_the_password_s_only_without_an_incoming_server() {
    let smtp = Fake::smtp(SmtpWorld { user: "user@example.org".into(), password: "another".into(), auth: true, ..Default::default() });
    let to = vec![Address::new("Bob", "bob@example.org")];
    let mut base = request(1);
    base.account.outgoing = Some(Server { host: "127.0.0.1".into(), port: smtp.port, security: Security::None });
    base.outbox = vec![Message { id: 9, account: 7, to, subject: "Goes".into(), ..Default::default() }];
    let run = |request: &SyncRequest, stop: &AtomicBool| run(request, limits(Duration::ZERO), stop, false).0;
    let go = || AtomicBool::new(false);
    let ask = |result: &SyncResult| result.smtp_sign_in_unclear.as_ref().map(|no| no.ask);

    // Out of reach; busy; not to be asked.
    let result = run(&base, &go());
    assert!(result.auth_refused != Some(true) && ask(&result) == Some(true), "{result:?}");
    let busy = peer(&["NO [UNAVAILABLE] later"], true);
    let mut asked = base.clone();
    asked.account.incoming = request(busy.port).account.incoming;
    let result = run(&asked, &go());
    assert!(result.auth_refused != Some(true) && ask(&result) == Some(true), "{result:?}");
    let result = run(&SyncRequest { send_only: true, ..base.clone() }, &go());
    assert!(result.auth_refused != Some(true) && ask(&result) == Some(true), "{result:?}");
    // It takes the password, and it refuses it.
    let result = run(&asked, &go());
    assert!(result.auth_refused != Some(true) && result.signed_in && ask(&result) == Some(false), "{result:?}");
    let no = peer(&[REFUSAL, REFUSAL], true);
    asked.account.incoming = request(no.port).account.incoming;
    assert_eq!(run(&asked, &go()).auth_refused, Some(true));
    // There is none.
    base.account.incoming = None;
    assert_eq!(run(&base, &go()).auth_refused, Some(true));
}
