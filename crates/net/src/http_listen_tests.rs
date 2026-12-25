// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A stream with no end to wait for (#2405), against a web server on this machine that answers
//! with what each test scripts: chunked and not, cut off, silent, and stopped from outside.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::https::{self, Request};

/// One step of what the server does once it has read the request.
#[derive(Clone)]
enum Step {
    Send(&'static [u8]),
    Wait(u64),
}

/// A server that answers one connection with `steps` and then closes it (or holds it, with a long
/// wait last): its address, and the request it read.
fn server(steps: Vec<Step>) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(String::new()));
    let record = seen.clone();
    std::thread::spawn(move || {
        let Some(Ok(mut stream)) = listener.incoming().next() else { return };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut request = Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => request.extend_from_slice(&buf[..n]),
            }
        }
        *record.lock().unwrap() = String::from_utf8_lossy(&request).into_owned();
        for step in steps {
            match step {
                Step::Send(bytes) => {
                    if stream.write_all(bytes).is_err() {
                        return;
                    }
                    let _ = stream.flush();
                }
                Step::Wait(ms) => std::thread::sleep(Duration::from_millis(ms)),
            }
        }
    });
    (format!("http://127.0.0.1:{port}/events?ping=60"), seen)
}

fn get<'a>(url: &'a str, fields: &'a [(&'a str, &'a str)]) -> Request<'a> {
    Request { method: "GET", url, fields, body: &[], max_response: 0, trusted: "" }
}

const HEAD_CHUNKED: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";

/// The pieces of the body until they make `expected` (a read may bring a part of a chunk); it must
/// come before the body ends.
fn until(body: &mut https::Listening, within: Duration, expected: &[u8]) -> Vec<u8> {
    let mut all = Vec::new();
    while all.len() < expected.len() {
        match body.next(within, &|| false).unwrap() {
            Some(piece) => all.extend_from_slice(&piece),
            None => panic!("the body ended after {all:?}"),
        }
    }
    // A read may bring what comes after it too: that is handed back.
    assert_eq!(all.get(..expected.len()), Some(expected), "{all:?}");
    all.split_off(expected.len())
}

/// Every piece of the body up to its end, or the error that ended it.
fn drain(body: &mut https::Listening, within: Duration) -> (Vec<u8>, Option<crate::NetError>) {
    let mut all = Vec::new();
    loop {
        match body.next(within, &|| false) {
            Ok(Some(piece)) => all.extend_from_slice(&piece),
            Ok(None) => return (all, None),
            Err(error) => return (all, Some(error)),
        }
    }
}

#[test]
fn a_chunked_stream_comes_a_chunk_at_a_time_with_the_credential_in_its_header() {
    let (url, seen) = server(vec![
        Step::Send(HEAD_CHUNKED),
        Step::Send(b"7\r\nevent: \r\n"),
        Step::Wait(100),
        Step::Send(b"5\r\nping\n\r\n"),
        Step::Send(b"0\r\n\r\n"),
    ]);
    let fields = [("Authorization", "Bearer token-of-example.org"), ("Accept", "text/event-stream")];
    let (head, mut body) = https::listen(&get(&url, &fields), Duration::from_secs(5), &|| false).unwrap();
    assert_eq!(head.status, 200);
    assert_eq!(head.content_type.as_deref(), Some("text/event-stream"));
    assert!(head.body.is_empty());
    let mut rest = until(&mut body, Duration::from_secs(5), b"event: ");
    let (more, error) = drain(&mut body, Duration::from_secs(5));
    rest.extend_from_slice(&more);
    assert_eq!(rest, b"ping\n");
    assert!(error.is_none(), "{error:?}");
    let request = seen.lock().unwrap().clone();
    assert!(request.starts_with("GET /events?ping=60 HTTP/1.1\r\n"), "{request}");
    assert!(request.contains("Authorization: Bearer token-of-example.org\r\n"));
}

#[test]
fn a_stream_without_chunks_runs_to_its_length_or_to_the_end_of_the_connection() {
    let (url, _) = server(vec![Step::Send(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello and more")]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    assert_eq!(drain(&mut body, Duration::from_secs(5)).0, b"hello");

    let (url, _) = server(vec![Step::Send(b"HTTP/1.1 200 OK\r\n\r\ndata: 1\n\n"), Step::Wait(50), Step::Send(b"data: 2\n\n")]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    let (all, error) = drain(&mut body, Duration::from_secs(5));
    assert_eq!(all, b"data: 1\n\ndata: 2\n\n");
    assert!(error.is_none(), "{error:?}");
}

#[test]
fn a_stream_cut_off_is_closed() {
    let (url, _) = server(vec![Step::Send(HEAD_CHUNKED), Step::Send(b"10\r\nonly half")]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    let (all, error) = drain(&mut body, Duration::from_secs(5));
    assert_eq!(all, b"only half");
    assert!(https::is_closed(&error.unwrap()));

    let (url, _) = server(vec![Step::Send(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort")]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    assert!(https::is_closed(&drain(&mut body, Duration::from_secs(5)).1.unwrap()));
}

#[test]
fn garbled_chunks_are_refused() {
    let (url, _) = server(vec![Step::Send(HEAD_CHUNKED), Step::Send(b"zz\r\nnonsense\r\n")]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    let error = drain(&mut body, Duration::from_secs(5)).1.unwrap();
    assert!(!https::is_closed(&error) && !https::is_silent(&error));
}

#[test]
fn a_silent_stream_is_called_off_after_its_time_and_not_before() {
    let (url, _) = server(vec![Step::Send(HEAD_CHUNKED), Step::Wait(1_500), Step::Send(b"3\r\nyes\r\n"), Step::Wait(5_000)]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    // A wait longer than any one read's still brings what comes within the time given.
    assert!(until(&mut body, Duration::from_secs(4), b"yes").is_empty());
    let began = Instant::now();
    let error = body.next(Duration::from_millis(600), &|| false).unwrap_err();
    assert!(https::is_silent(&error), "{error}");
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn silence_is_counted_from_the_last_octets_not_from_the_call() {
    // A chunk's size line comes in pieces, each well within the silence allowed, the whole of it not.
    let (url, _) = server(vec![
        Step::Send(HEAD_CHUNKED),
        Step::Wait(400),
        Step::Send(b"3"),
        Step::Wait(400),
        Step::Send(b"\r\nyes\r\n"),
        Step::Send(b"0\r\n\r\n"),
    ]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    let (all, error) = drain(&mut body, Duration::from_millis(600));
    assert_eq!(all, b"yes");
    assert!(error.is_none(), "{error:?}");
}

#[test]
fn a_head_that_doesn_t_come_in_its_time_is_too_slow() {
    let (url, _) = server(vec![Step::Wait(5_000)]);
    let began = Instant::now();
    let error = https::listen(&get(&url, &[]), Duration::from_millis(700), &|| false).unwrap_err();
    assert!(https::is_too_slow(&error), "{error}");
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn a_refusal_is_given_back_with_its_head_alone() {
    let (url, _) = server(vec![Step::Send(
        b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\nContent-Type: application/problem+json\r\nRetry-After: 30\r\nContent-Length: 2\r\n\r\n{}",
    )]);
    let (head, _) = https::listen(&get(&url, &[("Authorization", "Bearer wrong")]), Duration::from_secs(5), &|| false).unwrap();
    assert_eq!(head.status, 401);
    assert_eq!(head.retry_after.as_deref(), Some("30"));
    assert!(head.body.is_empty());

    // A redirect is not followed: its head comes back as it is.
    let (url, _) = server(vec![Step::Send(b"HTTP/1.1 307 Elsewhere\r\nLocation: https://elsewhere.example.org/\r\nContent-Length: 0\r\n\r\n")]);
    let (head, _) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    assert_eq!((head.status, head.location.as_deref()), (307, Some("https://elsewhere.example.org/")));
}

#[test]
fn a_stop_ends_the_wait_for_the_head_and_for_the_body_at_once() {
    let flag = Arc::new(AtomicBool::new(false));
    let (url, _) = server(vec![Step::Wait(10_000)]);
    let setter = flag.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        setter.store(true, Ordering::Relaxed);
    });
    let began = Instant::now();
    let error = https::listen(&get(&url, &[]), Duration::from_secs(30), &|| flag.load(Ordering::Relaxed)).unwrap_err();
    assert!(https::is_stopped(&error), "{error}");
    assert!(began.elapsed() < Duration::from_secs(3));

    let flag = Arc::new(AtomicBool::new(false));
    let (url, _) = server(vec![Step::Send(HEAD_CHUNKED), Step::Wait(10_000)]);
    let (_, mut body) = https::listen(&get(&url, &[]), Duration::from_secs(5), &|| false).unwrap();
    let setter = flag.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        setter.store(true, Ordering::Relaxed);
    });
    let began = Instant::now();
    let error = body.next(Duration::from_secs(30), &|| flag.load(Ordering::Relaxed)).unwrap_err();
    assert!(https::is_stopped(&error), "{error}");
    assert!(began.elapsed() < Duration::from_secs(3));
}

#[test]
fn only_a_get_without_a_body_and_plain_http_only_to_this_computer() {
    let request = Request { method: "POST", url: "http://127.0.0.1:9/", fields: &[], body: &[], max_response: 0, trusted: "" };
    assert!(https::listen(&request, Duration::from_secs(1), &|| false).is_err());
    let request = Request { method: "GET", url: "http://127.0.0.1:9/", fields: &[], body: b"x", max_response: 0, trusted: "" };
    assert!(https::listen(&request, Duration::from_secs(1), &|| false).is_err());
    let error = https::listen(&get("http://mail.example.org/events", &[]), Duration::from_secs(1), &|| false).unwrap_err();
    assert!(matches!(error, crate::NetError::Config(_)));
}
