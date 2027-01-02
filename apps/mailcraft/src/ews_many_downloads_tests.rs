// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Many messages asked for whole at the same time (#3158): only so many are ever on their way
//! ([`Places`]), each run is connected and signed in before it takes its place, and one that is
//! given up neither has a place while it connects nor waits for one. The server here says nothing
//! until the test lets it, so nothing depends on how fast anything is; every message is a few bytes.

use std::thread::JoinHandle;

use super::*;
use crate::download_places::MOST;

/// Far longer than anything here takes: a test that waits this long has failed.
const NEVER: Duration = Duration::from_secs(20);

fn until(what: &str, done: impl Fn() -> bool) {
    let began = Instant::now();
    while !done() {
        assert!(began.elapsed() < NEVER, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A run on a thread of its own that asks `url` for a whole message, once it has a place.
fn download(url: &str, places: &Places, stop: &Arc<AtomicBool>) -> JoinHandle<Result<HttpResponse, TransportError>> {
    let transport = transport().with_stop(stop).with_places(places);
    let request = asking(url, Some(1 << 20));
    std::thread::spawn(move || transport.send(&request))
}

#[test]
fn however_many_messages_are_asked_for_only_so_many_are_downloaded_at_a_time() {
    for server in [Server::basic(), Server::ntlm()] {
        let (holds, go) = holding(At::Answer);
        let server = Server { holds, ..server };
        let (ntlm, asked) = (server.ntlm, server.asked.clone());
        let (url, places, stop) = (server.start(), Places::new(), Arc::default());
        let runs: Vec<_> = (0..10).map(|_| download(&url, &places, &stop)).collect();
        // Once each has a place or waits for one, all of them have got as far as they can.
        let most = u32::try_from(MOST).unwrap();
        until("each has a place or waits", || places.counts().0 + places.counts().1 == runs.len());
        assert_eq!(places.counts(), (MOST, 10 - MOST, MOST), "ntlm {ntlm}");
        until("those with a place ask", || asked.load(Ordering::Relaxed) == most);
        // One that has its message makes room for one more.
        go.send(()).unwrap();
        until("the next one asks", || asked.load(Ordering::Relaxed) == most + 1);
        until("and no other", || places.counts() == (MOST, 9 - MOST, MOST));
        assert_eq!(asked.load(Ordering::Relaxed), most + 1);
        drop(go);
        for run in runs {
            let answer = run.join().unwrap().unwrap();
            assert_eq!((answer.status(), answer.body()), (200, WHOLE.as_bytes()), "ntlm {ntlm}");
        }
        assert_eq!((places.counts(), asked.load(Ordering::Relaxed)), ((0, 0, MOST), 10), "ntlm {ntlm}");
    }
}

#[test]
fn a_run_called_off_while_it_waits_for_its_place_ends_and_asks_for_nothing() {
    for server in [Server::basic(), Server::ntlm()] {
        let (holds, go) = holding(At::Answer);
        let server = Server { holds, ..server };
        let (ntlm, asked) = (server.ntlm, server.asked.clone());
        let (url, places, off) = (server.start(), Places::of(1), Arc::new(AtomicBool::new(false)));
        let first = download(&url, &places, &Arc::default());
        until("the first is asked for", || asked.load(Ordering::Relaxed) == 1);
        let waits = download(&url, &places, &off);
        until("the second has a place or waits", || places.counts().0 + places.counts().1 == 2);
        assert_eq!(places.counts(), (1, 1, 1), "ntlm {ntlm}: it waits");
        off.store(true, Ordering::Relaxed);
        assert_eq!(waits.join().unwrap().unwrap_err(), TransportError::Aborted, "ntlm {ntlm}");
        assert_eq!((places.counts(), asked.load(Ordering::Relaxed)), ((1, 0, 1), 1), "ntlm {ntlm}");
        drop(go);
        assert!(first.join().unwrap().is_ok());
    }
}

/// Connecting and signing in can't be interrupted: a run given up there may be a while in ending, and
/// the reply the owner waits for goes meanwhile.
#[test]
fn a_run_given_up_while_it_signs_in_keeps_nobody_waiting() {
    let (holds, go) = holding(At::SigningIn);
    let slow = Server { holds, ..Server::ntlm() };
    let (asked, signing_in, places) = (slow.asked.clone(), slow.signing_in.clone(), Places::new());
    let (url, off) = (slow.start(), Arc::new(AtomicBool::new(false)));
    let given_up: Vec<_> = (0..=MOST).map(|_| download(&url, &places, &off)).collect();
    until("they all sign in", || signing_in.load(Ordering::Relaxed) as usize == given_up.len());
    off.store(true, Ordering::Relaxed);
    assert_eq!(places.counts(), (0, 0, 0));
    for server in [Server::basic(), Server::ntlm()] {
        let answer = download(&server.start(), &places, &Arc::default()).join().unwrap().unwrap();
        assert_eq!(answer.body(), WHOLE.as_bytes());
    }
    drop(go);
    for run in given_up {
        assert_eq!(run.join().unwrap().unwrap_err(), TransportError::Aborted);
    }
    assert_eq!((places.counts(), asked.load(Ordering::Relaxed)), ((0, 0, 1), 0));
}

/// A run keeps its place until what it read is decoded, which is until it asks for something else or
/// is over, and has none after a request that failed.
#[test]
fn a_place_is_kept_while_the_message_is_and_no_longer() {
    for server in [Server::basic(), Server::ntlm()] {
        let (ntlm, url, places) = (server.ntlm, server.start(), Places::new());
        let transport = transport().with_places(&places);
        let exchange = |whole| crate::block_on::block_on(transport.exchange(&asking(&url, whole)));
        assert!(exchange(Some(1 << 20)).is_ok());
        assert_eq!(places.counts().0, 1, "ntlm {ntlm}: it is being decoded");
        assert!(exchange(Some(1 << 20)).is_ok());
        assert_eq!(places.counts(), (1, 0, 1), "ntlm {ntlm}: the next has a place in its turn, not a second one");
        assert!(exchange(None).is_ok());
        assert_eq!(places.counts().0, 0, "ntlm {ntlm}: any other answer needs none");
        assert_eq!(exchange(Some(1)).unwrap_err(), TransportError::BodyTooLarge);
        assert_eq!(places.counts().0, 0, "ntlm {ntlm}: nothing came of it");
        assert!(exchange(Some(1 << 20)).is_ok());
        drop(transport);
        assert_eq!(places.counts().0, 0, "ntlm {ntlm}");
    }
}
