// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An answer waited for while it comes ([`send_heard`]) and stopped from outside: the wait ends at
//! once, not at the next request, and the connection is closed. The servers say when they have sent
//! what they will; nothing here waits for a fixed time.

use std::net::TcpStream;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, channel};

use super::*;

/// Far longer than a stop takes to be heard, and well within the time that would end the
/// wait too.
const SOON: Duration = Duration::from_secs(20);

fn ask(url: &str) -> Request<'_> {
    Request { method: "POST", url, fields: &[], body: b"", max_response: 1 << 20, trusted: "" }
}

/// A server that answers its first request with half of the answer it promised, then sets the flag
/// it gives and says nothing more: its address, the flag, and word of when the client hung up.
fn half_sent() -> (String, Arc<AtomicBool>, Receiver<bool>) {
    half_sent_of("200 OK")
}

/// [`half_sent`], the answer's status being `status`.
fn half_sent_of(status: &'static str) -> (String, Arc<AtomicBool>, Receiver<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let sent = Arc::new(AtomicBool::new(false));
    let (flag, (tx, rx)) = (sent.clone(), channel());
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else { return };
        read_head(&mut stream);
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: 1000\r\n\r\n");
        let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&[b'x'; 500]));
        flag.store(true, Ordering::Relaxed);
        let _ = tx.send(hung_up(&mut stream));
    });
    (url, sent, rx)
}

fn read_head(stream: &mut TcpStream) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
        head.extend_from_slice(&byte);
    }
}

/// Whether the client closes the connection before the wait would have ended by itself.
fn hung_up(stream: &mut TcpStream) -> bool {
    let _ = stream.set_read_timeout(Some(SOON));
    match stream.read(&mut [0u8; 16]) {
        Ok(n) => n == 0,
        Err(e) => !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut),
    }
}

#[test]
fn an_answer_half_come_is_given_up_on_when_told_to_stop() {
    let (url, sent, gone) = half_sent();
    let began = std::time::Instant::now();
    let error = send_heard(&ask(&url), MOST_PATIENCE, &|| true, &|| sent.load(Ordering::Relaxed), &mut |_, _| {}).unwrap_err();
    assert!(is_stopped(&error), "{error}");
    assert!(!is_too_long(&error) && !is_closed(&error) && !is_too_slow(&error));
    assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
    assert!(gone.recv().unwrap(), "the connection is closed");
}

/// A refusal stopped in its body is stopped like any other answer, and its status was told.
#[test]
fn a_refusal_half_come_is_given_up_on_when_told_to_stop() {
    for held in [false, true] {
        let (url, _, gone) = half_sent_of("401 Unauthorized");
        // (Stopped once the head was read, which the server can't tell.)
        let read = AtomicBool::new(false);
        let stop = || read.load(Ordering::Relaxed);
        let mut heard = Vec::new();
        let answer = if held {
            let mut connection = Connection::open(&url, "").unwrap();
            connection.send_heard(&ask(&url), MOST_PATIENCE, &|| true, &stop, &mut |status| {
                heard.push(status);
                read.store(true, Ordering::Relaxed);
            })
        } else {
            send_heard(&ask(&url), MOST_PATIENCE, &|| true, &stop, &mut |status, _| {
                heard.push(status);
                read.store(true, Ordering::Relaxed);
            })
        };
        let error = answer.unwrap_err();
        assert!(is_stopped(&error), "{error}");
        assert_eq!(heard, [401]);
        assert!(gone.recv().unwrap());
    }
}

#[test]
fn a_held_connection_stopped_in_an_answer_is_not_used_again() {
    let (url, sent, gone) = half_sent();
    let mut connection = Connection::open(&url, "").unwrap();
    let error = connection.send_heard(&ask(&url), MOST_PATIENCE, &|| true, &|| sent.load(Ordering::Relaxed), &mut |_| {}).unwrap_err();
    assert!(is_stopped(&error), "{error}");
    assert!(!connection.is_open());
    assert!(is_closed(&connection.send(&ask(&url)).unwrap_err()), "the rest of that answer is never taken for another's");
    drop(connection);
    assert!(gone.recv().unwrap());
}

#[test]
fn told_to_stop_before_it_begins_nothing_is_sent() {
    let server = FakeHttp::answering(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec());
    let url = server.url("/");
    assert!(is_stopped(&send_heard(&ask(&url), MOST_PATIENCE, &|| true, &|| true, &mut |_, _| {}).unwrap_err()));
    let mut connection = Connection::open(&url, "").unwrap();
    assert!(is_stopped(&connection.send_heard(&ask(&url), MOST_PATIENCE, &|| true, &|| true, &mut |_| {}).unwrap_err()));
    assert!(!connection.is_open());
}

/// An answer that isn't stopped comes whole, a piece at a time or not, and its connection carries
/// the next request, which waits as usual.
#[test]
fn an_answer_that_is_not_stopped_comes_whole_and_leaves_its_connection_open() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else { return };
        for _ in 0..2 {
            read_head(&mut stream);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabc").and_then(|()| stream.write_all(b"def"));
        }
    });
    let mut connection = Connection::open(&url, "").unwrap();
    assert_eq!(connection.send_heard(&ask(&url), MOST_PATIENCE, &|| true, &|| false, &mut |_| {}).unwrap().body, b"abcdef");
    assert!(connection.is_open());
    assert_eq!(connection.send(&ask(&url)).unwrap().body, b"abcdef");
}

/// Over TLS too, and in the middle of a record that comes a byte at a time.
#[test]
fn a_tls_record_that_drips_does_not_hold_off_a_stop() {
    let (config, der) = self_signed(&["localhost"], year() - 1, year() + 1);
    let trusted = cert::fingerprint(&der);
    // (A record of 2000 octets, a byte every 50 ms: over a minute and a half before it is whole.)
    let port = dribbling(config, 2000, Duration::from_millis(50));
    let url = format!("https://localhost:{port}/");
    let request = Request { trusted: &trusted, ..ask(&url) };
    // Stopped once it has been looked at a few times: the head has come, and some of the record.
    let looks = AtomicUsize::new(0);
    let began = std::time::Instant::now();
    let error = send_heard(&request, MOST_PATIENCE, &|| true, &|| looks.fetch_add(1, Ordering::Relaxed) > 20, &mut |_, _| {}).unwrap_err();
    assert!(is_stopped(&error), "{error}");
    assert!(began.elapsed() < SOON, "{:?}", began.elapsed());
}

/// A read that hears a stop still has no more time than its command has: a server that drips an
/// answer can't keep the connection for ever.
#[test]
fn a_read_that_hears_a_stop_has_the_time_its_command_has() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let mut stream = http::connect(&url, SOON).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    server.write_all(b"more").unwrap();
    assert_eq!(stream.read_heard(&mut [0u8; 4], &mut || true).unwrap(), 4);
    server.write_all(b"more").unwrap();
    // (The command's time is up.)
    stream.wait_for_news(SOON, Duration::ZERO).unwrap();
    let error = stream.read_heard(&mut [0u8; 4], &mut || true).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
}
