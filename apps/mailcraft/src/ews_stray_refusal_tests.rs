// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One refusal of a password that is right (#2325), as a load-balanced Exchange server gives now
//! and then: through the window, the host's runner and the loopback server of [`crate::ews_up_flow`],
//! which counts every sign-in it refused. And a password that is no longer right: it goes out once
//! more than it did, and no more often, however many accounts sign in with it.

use std::sync::Barrier;

use mailcraft_model::Id;
use mailcraft_model::sync::{EwsDirectoryRequest, EwsFetchRequest, EwsResolveRequest};
use serde_json::json;

use super::*;
use crate::download_places::Places;
use crate::ews_up_flow::{Mode, PASSWORD, Server, USER, first_run, here, send_receive, serve, window, write_and_send};

const MODES: [Mode; 2] = [Mode::Basic, Mode::Ntlm];

fn refused(server: &Server) -> usize {
    std::mem::take(&mut server.misbehaves.lock().unwrap().refused)
}

#[test]
fn a_stray_refusal_keeps_the_password_and_the_run_goes_on() {
    for mode in MODES {
        let server = serve(mode);
        server.standin.state().deliver("inbox", "Kickoff", false);
        let (mut app, account) = window(&server);
        first_run(&mut app, account);
        // Now and then, for as long as the password is taken in between.
        for subject in ["Budget", "Agenda"] {
            server.misbehaves.lock().unwrap().stray = 1;
            server.standin.state().deliver("inbox", subject, false);
            let started = send_receive(&mut app, json!({"account": account}));
            assert_ne!(started["pending"], "password");
            assert!(app.session.sync_status.starts_with("Up to date"), "{}", app.session.sync_status);
            assert!(here(&app, account, subject).is_some() && app.dialog.is_none());
            assert_eq!(refused(&server), 1);
        }
    }
}

#[test]
fn a_message_that_met_a_stray_refusal_goes_once() {
    let server = serve(Mode::Basic);
    let (mut app, account) = window(&server);
    first_run(&mut app, account);
    let before = server.standin.state().requests.len();
    {
        let mut misbehaves = server.misbehaves.lock().unwrap();
        (misbehaves.stray, misbehaves.stray_of) = (1, Some("CreateItem"));
    }
    write_and_send(&mut app, account, "Agenda");
    send_receive(&mut app, json!({"account": account}));
    assert_eq!(refused(&server), 1);
    let state = server.standin.state();
    let sent = state.requests.iter().skip(before).filter(|request| format!("{request:?}").contains("CreateItem")).count();
    assert_eq!(sent, 1, "the server had it once");
}

#[test]
fn a_password_that_was_changed_goes_out_once_more_and_is_then_asked_for() {
    for mode in MODES {
        let server = serve(mode);
        let (mut app, account) = window(&server);
        first_run(&mut app, account);
        server.misbehaves.lock().unwrap().changed = true;
        send_receive(&mut app, json!({"account": account}));
        assert!(app.session.sync_status.starts_with("The server turned down the sign-in for"), "{}", app.session.sync_status);
        assert_eq!(refused(&server), 2, "the refusal, and the one more try");
        // It is asked for, and nothing goes meanwhile. The old one typed again gets no more credit.
        assert_eq!(send_receive(&mut app, json!({"account": account}))["pending"], "password");
        assert_eq!(refused(&server), 0);
        app.dialog = None;
        send_receive(&mut app, json!({"account": account, "password": PASSWORD}));
        assert_eq!(refused(&server), 1);
        // The new one, mistyped: never taken, so sent once.
        app.dialog = None;
        send_receive(&mut app, json!({"account": account, "password": "another invented one"}));
        assert_eq!(refused(&server), 1);
        assert!(app.session.sync_status.starts_with("The server turned down the sign-in for"), "{}", app.session.sync_status);
    }
}

#[test]
fn a_password_refused_the_first_time_is_sent_once() {
    let server = serve(Mode::Basic);
    server.misbehaves.lock().unwrap().changed = true;
    let (mut app, account) = window(&server);
    send_receive(&mut app, json!({"account": account, "password": PASSWORD}));
    assert_eq!(refused(&server), 1);
}

/// A transport of its own for `server` that shares `known`, and a request for it.
fn transport(server: &Server, known: &Arc<SignIns>) -> (Transport, HttpRequest) {
    let mut transport = Transport::new("").with_ntlm(ntlm_key(USER, "", PASSWORD));
    transport.known = known.clone();
    let request = HttpRequest::soap(&server.url, &Secret::basic(USER, PASSWORD).unwrap(), "<x/>".into()).unwrap();
    (transport, request)
}

fn taken(known: &Arc<SignIns>, request: &HttpRequest, certificate: &[u8]) {
    known.taken(&known.asking(request.url(), request.field("authorization").unwrap()), certificate);
}

#[test]
fn a_run_refused_while_another_tries_sends_nothing_and_is_no_refusal() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        // Two accounts with one sign-in: each its own transport.
        let (_, request) = transport(&server, &known);
        taken(&known, &request, b"");
        let asked = known.asking(request.url(), request.field("authorization").unwrap());
        let Refusal::TryOnce(trial) = known.refused(&asked, Some(b"".as_slice()), false, Instant::now()) else { panic!("it is tried") };
        server.misbehaves.lock().unwrap().changed = true;
        let (other, request) = transport(&server, &known);
        assert_eq!(other.send(&request).unwrap_err(), TransportError::Unreachable);
        assert_eq!(refused(&server), 1);
        // The other account's try was refused: so is this one, with no try of its own.
        trial.refused();
        let (other, request) = transport(&server, &known);
        assert_eq!(other.send(&request).unwrap().status(), 401);
        assert_eq!(refused(&server), 1);
    }
}

#[test]
fn a_message_fetched_whole_that_is_refused_gives_its_place_back_before_the_one_more_try() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        // One place in all: a try that kept it would wait for itself, until it is called off.
        let (places, over) = (Places::of(1), Arc::new(AtomicBool::new(false)));
        let transport = transport(&server, &known).0.with_places(&places).with_stop(&over);
        // (No such message, which the server says in an ordinary answer.)
        let client = mailcraft_ews::Client::new(&server.url, Secret::basic(USER, PASSWORD).unwrap()).unwrap();
        let request = client.request(&mailcraft_ews::GetItemMime::new("AAMk").element()).unwrap().with_larger_response_limit(64 * 1024 * 1024);
        assert_eq!(transport.send(&request).unwrap().status(), 200);
        transport.leave_place();
        server.misbehaves.lock().unwrap().stray = 1;
        let (ended, end) = std::sync::mpsc::channel::<()>();
        let stop = over.clone();
        let watch = std::thread::spawn(move || {
            if end.recv_timeout(Duration::from_secs(30)).is_err() {
                stop.store(true, Ordering::Relaxed);
            }
        });
        // (NTLM: on a new connection, so that it signs in and can be refused.)
        transport.sign_in.lock().unwrap().connection = None;
        let answer = transport.send(&request);
        ended.send(()).unwrap();
        watch.join().unwrap();
        assert_eq!(answer.unwrap().status(), 200);
        assert_eq!(refused(&server), 1);
        // A run called off by then tries nothing more.
        server.misbehaves.lock().unwrap().stray = 1;
        transport.sign_in.lock().unwrap().connection = None;
        over.store(true, Ordering::Relaxed);
        assert!(matches!(transport.send(&request), Err(TransportError::Aborted)));
        assert_eq!(refused(&server), 0);
    }
}

#[test]
fn a_server_that_shows_another_certificate_is_not_sent_the_password_again() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        server.misbehaves.lock().unwrap().changed = true;
        // Another one on the connection that was refused.
        let (first, request) = transport(&server, &known);
        taken(&known, &request, b"the one it had");
        assert_eq!(first.send(&request).unwrap().status(), 401);
        assert_eq!(refused(&server), 1);
        // Another one on the new connection, for a request and for a stream.
        let (second, request) = transport(&server, &known);
        let shows = || vec![b"the one it had".to_vec(), b"another".to_vec()];
        taken(&known, &request, b"the one it had");
        *second.shows.lock().unwrap() = shows();
        assert_eq!(second.send(&request).unwrap().status(), 401);
        assert_eq!(refused(&server), 1);
        taken(&known, &request, b"the one it had");
        *second.shows.lock().unwrap() = shows();
        assert_eq!(listen(&second, &request, &mut || {}), 401);
        assert_eq!(refused(&server), 1);
    }
}

/// The status of a stream asked for with `request`; `begun` is called at its first piece.
fn listen(transport: &Transport, request: &HttpRequest, begun: &mut dyn FnMut()) -> u16 {
    let (long, mut first) = (Duration::from_secs(20), true);
    let answer = transport.stream(request, long, long, &|| false, &mut |_| {
        if std::mem::take(&mut first) {
            begun();
        }
        true
    });
    answer.unwrap().status()
}

/// Whether the next refusal of `request` on a connection that shows `certificate` is worth a try,
/// which the server then takes.
fn worth_a_try(known: &Arc<SignIns>, request: &HttpRequest, certificate: &[u8]) -> bool {
    let asked = known.asking(request.url(), request.field("authorization").unwrap());
    match known.refused(&asked, Some(certificate), false, Instant::now()) {
        Refusal::TryOnce(trial) => {
            trial.taken(None);
            true
        }
        _ => false,
    }
}

#[test]
fn the_certificate_that_counts_is_the_one_the_password_went_to() {
    for mode in MODES {
        for stream in [false, true] {
            let (server, known) = (serve(mode), Arc::<SignIns>::default());
            server.misbehaves.lock().unwrap().chunked = true;
            let (transport, request) = transport(&server, &known);
            // The connections before this one, the one that learned how to sign in too, showed another.
            {
                let mut state = transport.sign_in.lock().unwrap();
                state.scheme = Some(if mode == Mode::Ntlm { Scheme::Ntlm } else { Scheme::Basic });
                state.certificate = Some(b"an earlier one".to_vec());
            }
            *transport.shows.lock().unwrap() = vec![b"its own".to_vec()];
            let status = if stream { listen(&transport, &request, &mut || {}) } else { transport.send(&request).unwrap().status() };
            assert_eq!(status, 200);
            assert!(worth_a_try(&known, &request, b"its own"), "{stream}");
            assert!(!worth_a_try(&known, &request, b"an earlier one"), "{stream}");
        }
    }
}

#[test]
fn a_watch_that_meets_one_stray_refusal_after_another_goes_on() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        server.misbehaves.lock().unwrap().chunked = true;
        let (transport, request) = transport(&server, &known);
        assert_eq!(transport.send(&request).unwrap().status(), 200);
        // Nothing but streams from here on, as the background watch has it. The first is taken as
        // soon as it begins.
        let mut at_once = false;
        assert_eq!(listen(&transport, &request, &mut || at_once = worth_a_try(&known, &request, b"")), 200);
        assert!(at_once);
        for _ in 0..2 {
            server.misbehaves.lock().unwrap().stray = 1;
            let mut at_once = false;
            assert_eq!(listen(&transport, &request, &mut || at_once = !known_is_being_tried(&known, &request)), 200);
            assert!(at_once, "the try is over when the stream begins");
            assert_eq!(refused(&server), 1);
        }
        // The password is changed: NTLM's directory took it a moment ago, and gets the refusal and
        // the one more try. With Basic the two tries of the half hour are used up: three in all.
        server.misbehaves.lock().unwrap().changed = true;
        assert_eq!(listen(&transport, &request, &mut || {}), 401);
        assert_eq!(refused(&server), if mode == Mode::Ntlm { 2 } else { 1 });
        // Asked again, the one whose own try was refused is told so, with nothing sent.
        assert_eq!(listen(&transport, &request, &mut || {}), 401);
        assert_eq!(refused(&server), if mode == Mode::Ntlm { 0 } else { 1 });
        // Whoever else is still about gets no try.
        let (other, request) = self::transport(&server, &known);
        assert_eq!(other.send(&request).unwrap().status(), 401);
        assert_eq!(refused(&server), 1);
    }
}

/// A stream that is taken and then breaks off before any of it has come was taken all the same: the
/// next stray refusal doesn't cost the password.
#[test]
fn a_stream_that_ends_after_its_head_was_taken() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        server.misbehaves.lock().unwrap().chunked = true;
        let (transport, request) = transport(&server, &known);
        assert_eq!(transport.send(&request).unwrap().status(), 200);
        let long = Duration::from_secs(20);
        // The one more try after a stray refusal, cut off; then another stray refusal.
        {
            let mut m = server.misbehaves.lock().unwrap();
            (m.stray, m.cut_after_head) = (1, true);
        }
        assert!(transport.stream(&request, long, long, &|| false, &mut |_| true).is_err());
        assert_eq!(refused(&server), 1);
        {
            let mut m = server.misbehaves.lock().unwrap();
            (m.stray, m.cut_after_head) = (1, false);
        }
        assert_eq!(listen(&transport, &request, &mut || {}), 200);
        assert_eq!(refused(&server), 1);
        // The test server knows a wrong password there too.
        if mode == Mode::Basic {
            let wrong = Secret::basic("ada", "an invented password").unwrap();
            let request = HttpRequest::soap(request.url(), &wrong, "<x/>".into()).unwrap();
            assert_eq!(listen(&transport, &request, &mut || {}), 401);
        }
    }
}

/// Whether somebody is trying the sign-in of `request` just now.
fn known_is_being_tried(known: &Arc<SignIns>, request: &HttpRequest) -> bool {
    known.is_trying(&known.asking(request.url(), request.field("authorization").unwrap()))
}

#[test]
fn a_stream_refused_once_is_asked_for_once_more() {
    for mode in MODES {
        for changed in [false, true] {
            let (server, known) = (serve(mode), Arc::<SignIns>::default());
            let (transport, request) = transport(&server, &known);
            // (A request goes first: it learns how to sign in.)
            assert_ne!(transport.send(&request).unwrap().status(), 401);
            taken(&known, &request, b"");
            {
                let mut misbehaves = server.misbehaves.lock().unwrap();
                (misbehaves.stray, misbehaves.changed) = (usize::from(!changed), changed);
            }
            let long = Duration::from_secs(20);
            let answer = transport.stream(&request, long, long, &|| false, &mut |_| true).unwrap();
            assert_eq!((answer.status() == 401, refused(&server)), (changed, if changed { 2 } else { 1 }));
        }
    }
}

/// The last piece of a whole Send/Receive of `account`, on a thread as the window runs it: the
/// mail, the calendar and the contacts, the conversations, the signature and the online archive.
fn whole_run(server: &Server, account: Id) -> EwsMailResult {
    let (email, url, username) = (format!("account{account}@example.org"), server.url.clone(), USER.to_owned());
    let directory = EwsDirectoryRequest {
        account,
        email: email.clone(),
        url: url.clone(),
        username: username.clone(),
        calendars: true,
        contacts: true,
        from: 1_791_993_600,
        to: 1_792_080_000,
        ..Default::default()
    };
    let request = EwsMailRequest {
        account,
        email,
        url,
        username,
        list_folders: true,
        directory: Some(Box::new(directory)),
        threads: vec!["an-invented-id".into()],
        signature: true,
        probe_archive: true,
        ..Default::default()
    };
    let mut last = None;
    run_mail_with(&request, PASSWORD, &AtomicBool::new(false), &mut |piece| last = Some(piece));
    let last = last.unwrap();
    assert!(!last.partial);
    last
}

/// `server` with a password it took from the accounts 1, 2 and 3 and no longer takes, and the one
/// more try of a fourth account, under way.
fn while_another_tries(mode: Mode) -> (Server, Trial) {
    let server = serve(mode);
    for account in 1..=3 {
        let went = whole_run(&server, account);
        assert!(went.errors.is_empty() && !went.auth_refused, "{:?}", went.errors);
    }
    server.misbehaves.lock().unwrap().changed = true;
    let known = crate::ews_known_sign_in::of_this_run();
    let asked = known.asking(&server.url, Secret::basic(USER, PASSWORD).unwrap().expose());
    let Refusal::TryOnce(trial) = known.refused(&asked, Some(b"".as_slice()), false, Instant::now()) else { panic!("it is tried") };
    (server, trial)
}

#[test]
fn a_whole_run_refused_while_another_tries_sends_the_password_once() {
    for mode in MODES {
        let (server, trial) = while_another_tries(mode);
        let went = whole_run(&server, 1);
        assert_eq!(refused(&server), 1, "nothing after the first refusal, the calendar's part included");
        assert!(!went.auth_refused && !went.whole && !went.errors.is_empty(), "{went:?}");
        // Nor in its next round, with the try still under way.
        assert!(!whole_run(&server, 1).auth_refused);
        assert_eq!(refused(&server), 0);
        // The try was refused: the next round is told so, and sends nothing for it.
        trial.refused();
        assert!(whole_run(&server, 1).auth_refused);
        assert_eq!(refused(&server), 0);
        // Told once: the same password typed again is sent, and an account that wasn't waiting sends its own.
        for account in [1, 2] {
            assert!(whole_run(&server, account).auth_refused);
            assert_eq!(refused(&server), 1);
        }
    }
}

#[test]
fn a_run_refused_while_another_tries_is_told_how_that_ended() {
    for mode in MODES {
        for stream in [false, true] {
            let (server, trial) = while_another_tries(mode);
            let known = crate::ews_known_sign_in::of_this_run();
            let (transport, request) = transport(&server, &known);
            assert_eq!(transport.send(&request).unwrap_err(), TransportError::Unreachable);
            assert_eq!(refused(&server), 1);
            let long = Duration::from_secs(20);
            let again = || match stream {
                true => transport.stream(&request, long, long, &|| false, &mut |_| true),
                false => transport.send(&request),
            };
            assert_eq!(again().unwrap_err(), TransportError::Unreachable, "still under way");
            trial.refused();
            assert_eq!(again().unwrap().status(), 401);
            assert_eq!(again().unwrap().status(), 401);
            assert_eq!(refused(&server), 0, "said without sending");
        }
    }
}

#[test]
fn after_a_try_that_came_to_nothing_one_request_settles_it_for_all() {
    for mode in MODES {
        let (server, trial) = while_another_tries(mode);
        for account in 1..=3 {
            assert!(!whole_run(&server, account).auth_refused);
        }
        assert_eq!(refused(&server), 3);
        // (The connection of the one more try failed.)
        drop(trial);
        for account in 1..=3 {
            assert!(whole_run(&server, account).auth_refused);
        }
        assert_eq!(refused(&server), 1, "the first of them asked, and the others were told");
    }
}

#[test]
fn a_run_whose_own_try_lost_its_answer_sends_nothing_more() {
    for mode in MODES {
        let server = serve(mode);
        assert!(whole_run(&server, 1).errors.is_empty());
        {
            let mut misbehaves = server.misbehaves.lock().unwrap();
            (misbehaves.changed, misbehaves.silent_at) = (true, Some(2));
        }
        assert!(!whole_run(&server, 1).auth_refused);
        assert_eq!(refused(&server), 2, "the refusal, and the try whose answer was lost");
        assert!(whole_run(&server, 1).auth_refused);
        assert_eq!(refused(&server), 1);
    }
}

#[test]
fn after_a_try_that_worked_the_others_go_on_by_themselves() {
    for mode in MODES {
        let (server, trial) = while_another_tries(mode);
        for account in 1..=3 {
            assert!(!whole_run(&server, account).auth_refused);
        }
        let known = crate::ews_known_sign_in::of_this_run();
        let (transport, request) = transport(&server, &known);
        assert_eq!(transport.send(&request).unwrap_err(), TransportError::Unreachable);
        assert_eq!(refused(&server), 4);
        // Right after all.
        server.misbehaves.lock().unwrap().changed = false;
        trial.taken(None);
        assert_ne!(transport.send(&request).unwrap().status(), 401, "nor is one that goes on for long held up for ever");
        for account in 1..=3 {
            let went = whole_run(&server, account);
            assert!(went.errors.is_empty() && !went.auth_refused, "{:?}", went.errors);
        }
        assert_eq!(refused(&server), 0);
    }
}

#[test]
fn three_accounts_with_one_sign_in_share_the_one_more_try() {
    for mode in MODES {
        let server = serve(mode);
        for account in 1..=3 {
            assert!(whole_run(&server, account).errors.is_empty());
        }
        let known = crate::ews_known_sign_in::of_this_run();
        let asked = known.asking(&server.url, Secret::basic(USER, PASSWORD).unwrap().expose());
        let before = known.now();
        server.misbehaves.lock().unwrap().changed = true;
        let (together, until) = (Barrier::new(3), Instant::now() + Duration::from_secs(60));
        // Each goes on, round after round, until the owner is asked for the password: in the first
        // round that begins once it was turned down, at the latest. (A round beside another's try
        // sends nothing and is over at once, so how many of them there are says nothing.)
        std::thread::scope(|threads| {
            for account in 1..=3 {
                let (server, together, known, asked) = (&server, &together, &known, &asked);
                threads.spawn(move || {
                    together.wait();
                    loop {
                        let turned_down = known.turned_down_since(asked, before);
                        let went = whole_run(server, account);
                        if went.auth_refused {
                            break;
                        }
                        assert!(!turned_down, "account {account} isn't told: {:?}", went.errors);
                        assert!(Instant::now() < until, "the one more try doesn't end: {:?}", went.errors);
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
            }
        });
        assert_eq!(refused(&server), 4, "one for each, and the one more try");
    }
}

/// A refusal of the address book's download is told to the owner, who types the password again, or
/// isn't, when nobody asked for that download.
#[test]
fn the_owner_is_told_of_an_address_book_turned_down_only_when_they_asked_for_it() {
    for mode in MODES {
        let (server, trial) = while_another_tries(mode);
        assert!(!whole_run(&server, 1).auth_refused);
        trial.refused();
        assert_eq!(refused(&server), 1);
        let download = |quiet: bool| {
            let request = EwsResolveRequest {
                account: 1,
                email: "account1@example.org".into(),
                url: server.url.clone(),
                username: USER.into(),
                address_list: true,
                quiet,
                ..Default::default()
            };
            assert!(run_resolve_with(&request, PASSWORD, &Arc::default()).auth_refused);
            refused(&server)
        };
        assert_eq!([download(true), download(true), download(false)], [0, 0, 0]);
        // The same password, typed again: right by now.
        server.misbehaves.lock().unwrap().changed = false;
        let went = whole_run(&server, 1);
        assert!(went.errors.is_empty() && !went.auth_refused, "{:?}", went.errors);
    }
}

/// A message's download asks nobody for the password: once it was turned down, no download sends it
/// again, and the account's next run is the one that asks for it.
#[test]
fn a_download_leaves_a_password_turned_down_for_the_next_run_to_ask_for() {
    for mode in MODES {
        let (server, trial) = while_another_tries(mode);
        assert!(!whole_run(&server, 1).auth_refused);
        trial.refused();
        assert_eq!(refused(&server), 1);
        let request = EwsFetchRequest {
            account: 1,
            email: "account1@example.org".into(),
            url: server.url.clone(),
            username: USER.into(),
            ids: vec!["an-invented-id".into()],
            ..Default::default()
        };
        for _ in 0..3 {
            let went = run_fetch_with(&request, PASSWORD, &Arc::default(), &Places::of(1));
            assert!(went.fetched.is_empty() && !went.offline && !went.errors.is_empty(), "{went:?}");
        }
        assert_eq!(refused(&server), 0, "nothing was sent for them");
        assert!(whole_run(&server, 1).auth_refused, "the owner is asked");
        assert_eq!(refused(&server), 0);
        // The same password, typed again: right by now.
        server.misbehaves.lock().unwrap().changed = false;
        let went = whole_run(&server, 1);
        assert!(went.errors.is_empty() && !went.auth_refused, "{:?}", went.errors);
        assert!(!run_fetch_with(&request, PASSWORD, &Arc::default(), &Places::of(1)).errors.iter().any(|line| line.contains("password")));
    }
}

/// The certificate shown when a waiting account's request settled it is the one that counts from
/// then on.
#[test]
fn the_certificate_of_the_request_that_settled_it_is_kept() {
    for mode in MODES {
        let (server, known) = (serve(mode), Arc::<SignIns>::default());
        server.misbehaves.lock().unwrap().chunked = true;
        let of_account = |shown: &[u8]| {
            let (transport, request) = transport(&server, &known);
            *transport.shows.lock().unwrap() = vec![shown.to_vec()];
            (transport.of_account(1), request)
        };
        let (first, request) = of_account(b"the one it had");
        assert_eq!(first.send(&request).unwrap().status(), 200);
        // Refused, and the one more try gets no answer.
        {
            let mut misbehaves = server.misbehaves.lock().unwrap();
            (misbehaves.stray, misbehaves.silent_at) = (2, Some(2));
        }
        assert!(first.send(&request).is_err());
        assert_eq!(refused(&server), 2);
        // The account's next run settles it, on a server that has a new certificate.
        let (second, request) = of_account(b"another");
        assert_eq!(second.send(&request).unwrap().status(), 200);
        // A stray refusal there is tried once more.
        server.misbehaves.lock().unwrap().stray = 1;
        let (third, request) = of_account(b"another");
        assert_eq!(third.send(&request).unwrap().status(), 200);
        assert_eq!(refused(&server), 1);
    }
}

/// Which request got the answer that breaks off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// A run's usual one.
    Usual,
    /// The one more try after a stray refusal.
    Try,
    /// The one that settles it for the account's next run, after a try with no answer.
    Settles,
}

/// The head of an answer says that the server took the sign-in, whatever becomes of its body.
#[test]
fn an_answer_that_breaks_off_after_its_head_was_taken() {
    for mode in MODES {
        for which in [Cut::Usual, Cut::Try, Cut::Settles] {
            let (server, known) = (serve(mode), Arc::<SignIns>::default());
            let set = |stray: usize, silent_at: Option<usize>, cut_after_head: bool| {
                let mut misbehaves = server.misbehaves.lock().unwrap();
                (misbehaves.chunked, misbehaves.stray, misbehaves.silent_at, misbehaves.cut_after_head) = (true, stray, silent_at, cut_after_head);
            };
            let next_run = || {
                let (transport, request) = transport(&server, &known);
                (transport.of_account(1), request)
            };
            set(0, None, false);
            if which != Cut::Usual {
                let (first, request) = next_run();
                assert_eq!(first.send(&request).unwrap().status(), 200);
            }
            if which == Cut::Settles {
                set(2, Some(2), false);
                let (lost, request) = next_run();
                assert!(lost.send(&request).is_err());
                assert_eq!(refused(&server), 2);
            }
            let stray = usize::from(which == Cut::Try);
            set(stray, None, true);
            let (cut, request) = next_run();
            assert!(cut.send(&request).is_err());
            assert_eq!(refused(&server), stray);
            // The same run goes on, and its next stray refusal is worth a try.
            set(1, None, false);
            assert_eq!(cut.send(&request).unwrap().status(), 200, "{which:?}");
            assert_eq!(refused(&server), 1);
        }
    }
}

/// Whoever waits to hear how the one more try ended goes on as soon as the server took it, however
/// long the rest of that answer is in coming: the try after a stray refusal, and the request of a
/// later run that settles it.
#[test]
fn who_waits_goes_on_once_the_head_of_the_answer_has_come() {
    for mode in MODES {
        for which in [Cut::Try, Cut::Settles] {
            let (server, known) = (serve(mode), Arc::<SignIns>::default());
            server.misbehaves.lock().unwrap().chunked = true;
            let run = || {
                let (transport, request) = transport(&server, &known);
                (transport.of_account(1), request)
            };
            let (first, request) = run();
            assert_eq!(first.send(&request).unwrap().status(), 200);
            if which == Cut::Settles {
                {
                    let mut misbehaves = server.misbehaves.lock().unwrap();
                    (misbehaves.stray, misbehaves.silent_at) = (2, Some(2));
                }
                assert!(run().0.send(&request).is_err());
            }
            let (go, held) = std::sync::mpsc::channel::<()>();
            {
                let mut misbehaves = server.misbehaves.lock().unwrap();
                (misbehaves.stray, misbehaves.held_after_head) = (usize::from(which == Cut::Try), vec![held]);
            }
            let asked = known.asking(request.url(), request.field("authorization").unwrap());
            std::thread::scope(|threads| {
                let slow = threads.spawn(|| run().0.send(&request).unwrap().status());
                let until = |done: &dyn Fn() -> bool| {
                    let began = Instant::now();
                    while !done() && began.elapsed() < Duration::from_secs(10) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                };
                // Its answer has begun, and no more of it comes.
                until(&|| server.misbehaves.lock().unwrap().held_after_head.is_empty());
                // (The head may still be on its way.)
                until(&|| !known.is_trying(&asked));
                let (other, request) = self::transport(&server, &known);
                other.waiting.lock().unwrap().begin(&known, &asked);
                let went = other.send(&request).map(|answer| answer.status());
                let over = slow.is_finished();
                drop(go);
                assert_eq!(slow.join().unwrap(), 200);
                assert_eq!((went, over), (Ok(200), false), "{which:?}");
            });
        }
    }
}

/// A download waits for its place while a run of its account is turned down for good, which the owner
/// is told: once it has the place it doesn't send the password again. Nor is it a refusal of its own.
#[test]
fn a_download_that_waited_for_its_place_does_not_send_a_password_turned_down_meanwhile() {
    for mode in MODES {
        for typed_again in [false, true] {
            let server = serve(mode);
            assert!(whole_run(&server, 1).errors.is_empty());
            let places = Places::of(1);
            let taken = places.wait(&|| false);
            let request = EwsFetchRequest {
                account: 1,
                email: "account1@example.org".into(),
                url: server.url.clone(),
                username: USER.into(),
                ids: vec!["an-invented-id".into()],
                ..Default::default()
            };
            std::thread::scope(|threads| {
                let waits = threads.spawn(|| run_fetch_with(&request, PASSWORD, &Arc::default(), &places));
                let began = Instant::now();
                while places.counts().1 == 0 && began.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                refused(&server);
                server.misbehaves.lock().unwrap().changed = true;
                assert!(whole_run(&server, 1).auth_refused, "the owner is told");
                assert_eq!(refused(&server), 2);
                if typed_again {
                    // The same one, right by now.
                    server.misbehaves.lock().unwrap().changed = false;
                    assert!(!whole_run(&server, 1).auth_refused);
                }
                let asked = server.standin.state().requests.len();
                drop(taken);
                let went = waits.join().unwrap();
                assert_eq!(refused(&server), 0, "typed again: {typed_again}");
                assert!(!went.auth_refused && !went.offline, "{went:?}");
                assert_eq!(server.standin.state().requests.len() > asked, typed_again);
            });
        }
    }
}
