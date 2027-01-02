// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The desktop's push host over real sockets (#2405): the crate's JMAP server in the process
//! (`mailcraft_jmap::standin`) behind a small HTTP server on this computer's loopback, its event
//! stream sent in chunks or not, cut off, or held open and silent. Nothing here leaves this
//! computer; every name, address and message is invented.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_jmap::push::Timing;
use mailcraft_jmap::standin::{PASSWORD, SESSION, StandIn, TOKEN, USER};
use mailcraft_model::sync::{IdleEnd, IdleNote, JmapMailRequest};

use super::*;

/// How the event stream's body is sent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// In one chunk and the last, then the connection is closed.
    Chunked,
    /// With its `Content-Length`.
    Length,
    /// In a chunk that says it is longer than what comes, and the connection closed.
    CutOff,
    /// In a chunk, and then nothing more, the connection held open for ten seconds.
    Silent,
}

/// The stand-in served on a loopback port of its own: its session's address, and the request line and
/// `Authorization` field of every event stream it was asked for.
struct Served {
    session: String,
    streams: Arc<Mutex<Vec<(String, Option<String>)>>>,
}

fn serve(server: &StandIn, framing: Framing) -> Served {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let streams = Arc::new(Mutex::new(Vec::new()));
    let (server, seen) = (server.clone(), streams.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (server, seen) = (server.clone(), seen.clone());
            std::thread::spawn(move || {
                let _ = answer(&server, stream, framing, &seen);
            });
        }
    });
    Served { session: format!("http://127.0.0.1:{port}/jmap/session"), streams }
}

/// One request on `stream`, answered by the stand-in, and the connection closed (or held).
fn answer(server: &StandIn, stream: TcpStream, framing: Framing, seen: &Mutex<Vec<(String, Option<String>)>>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or_default().to_string(), parts.next().unwrap_or("/").to_string());
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        let mut field = String::new();
        if reader.read_line(&mut field)? == 0 || field.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = field.split_once(':') {
            fields.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    let length = fields.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse().ok()).unwrap_or(0usize);
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let events = target.starts_with("/jmap/eventsource/");
    if events {
        let authorization = fields.iter().find(|(name, _)| name.eq_ignore_ascii_case("authorization")).map(|(_, value)| value.clone());
        seen.lock().unwrap().push((line.trim().to_string(), authorization));
    }
    let origin = SESSION.trim_end_matches("/jmap/session");
    let named: Vec<(&str, &str)> = fields.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
    let mut stream = stream;
    let Ok(answer) = server.answer(&method, &format!("{origin}{target}"), &named, &body) else {
        return write!(stream, "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    let out = answer.body();
    let mut head = format!("HTTP/1.1 {} Answer\r\nConnection: close\r\n", answer.status());
    if let Some(kind) = answer.content_type() {
        head.push_str(&format!("Content-Type: {kind}\r\n"));
    }
    if !events || answer.status() != 200 || framing == Framing::Length {
        head.push_str(&format!("Content-Length: {}\r\n\r\n", out.len()));
        stream.write_all(head.as_bytes())?;
        return stream.write_all(out);
    }
    head.push_str("Transfer-Encoding: chunked\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    match framing {
        Framing::CutOff => write!(stream, "{:x}\r\n", out.len() + 100)?,
        _ => write!(stream, "{:x}\r\n", out.len())?,
    }
    stream.write_all(out)?;
    match framing {
        Framing::Chunked => stream.write_all(b"\r\n0\r\n\r\n"),
        Framing::Silent => {
            stream.write_all(b"\r\n")?;
            stream.flush()?;
            std::thread::sleep(Duration::from_secs(10));
            Ok(())
        }
        _ => Ok(()),
    }
}

/// A stand-in with an Inbox and new mail in it, which its next stream tells.
fn with_new_mail() -> StandIn {
    let server = StandIn::new();
    server.with(|d| {
        let inbox = d.mailbox("Inbox", None, Some("inbox"));
        let raw = b"From: Zoe Park <zoe@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: Hello\r\nMessage-ID: <1@example.org>\r\nDate: Thu, 15 Oct 2026 09:01:00 +0200\r\n\r\nHello Ada.\r\n";
        d.deliver(&inbox, raw, &[], "2026-10-15T07:01:00Z");
    });
    server
}

fn request(session: &str, email: &str, bearer: bool) -> JmapMailRequest {
    JmapMailRequest { account: 7, email: email.into(), session: session.into(), bearer, ..Default::default() }
}

/// A watch that opens its stream once and then gives up: no wait between two openings, and one
/// opening an hour.
fn once() -> Timing {
    Timing { ping: 60, backoff: 0, backoff_most: 0, attempts: 1, lasting: 3600 }
}

/// Every note of a watch of `request` with `secret`, until it ends or `cancel` is set.
fn watch_all(request: &JmapMailRequest, secret: &str, cancel: &Arc<AtomicBool>, timing: Timing) -> Vec<IdleNote> {
    let mut notes = Vec::new();
    listen_with(request, secret.to_string(), cancel, timing, &mut |note| notes.push(note));
    notes
}

const OPENED_AND_NEWS: [IdleNote; 3] = [IdleNote::Arrived, IdleNote::Arrived, IdleNote::Ended(IdleEnd::TooOften)];

#[test]
fn a_stream_in_chunks_says_new_mail_with_the_credential_in_its_header_alone() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Chunked);
    let notes = watch_all(&request(&served.session, USER, true), TOKEN, &Arc::new(AtomicBool::new(false)), once());
    // The opening's catch-up, the new mail, and the end once the stream dropped and the hour's openings are spent.
    assert_eq!(notes, OPENED_AND_NEWS);
    let streams = served.streams.lock().unwrap().clone();
    assert_eq!(streams.len(), 1);
    let (line, authorization) = &streams[0];
    assert!(line.starts_with("GET /jmap/eventsource/?types=Mailbox"), "{line}");
    assert!(line.contains("closeafter=no"));
    assert!(!line.contains(TOKEN));
    assert_eq!(authorization.as_deref(), Some(format!("Bearer {TOKEN}").as_str()));
}

#[test]
fn a_stream_with_its_length_says_new_mail_as_well() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Length);
    let notes = watch_all(&request(&served.session, USER, false), PASSWORD, &Arc::new(AtomicBool::new(false)), once());
    assert_eq!(notes, OPENED_AND_NEWS);
    assert!(served.streams.lock().unwrap()[0].1.as_deref().is_some_and(|a| a.starts_with("Basic ")));
}

#[test]
fn a_stream_cut_off_says_what_came_and_is_opened_again() {
    let server = with_new_mail();
    let served = serve(&server, Framing::CutOff);
    let notes = watch_all(&request(&served.session, USER, true), TOKEN, &Arc::new(AtomicBool::new(false)), once());
    assert_eq!(notes, OPENED_AND_NEWS);
    // With openings to spare, it is opened again.
    let timing = Timing { attempts: 2, ..once() };
    let served = serve(&with_new_mail(), Framing::CutOff);
    let notes = watch_all(&request(&served.session, USER, true), TOKEN, &Arc::new(AtomicBool::new(false)), timing);
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::TooOften)));
    assert_eq!(served.streams.lock().unwrap().len(), 2);
}

#[test]
fn a_silent_stream_is_taken_for_gone() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Silent);
    // (No ping asked for: silent for ten seconds is gone.)
    let timing = Timing { ping: 0, ..once() };
    let began = Instant::now();
    let notes = watch_all(&request(&served.session, USER, true), TOKEN, &Arc::new(AtomicBool::new(false)), timing);
    assert_eq!(notes, OPENED_AND_NEWS);
    assert!(began.elapsed() >= Duration::from_secs(9), "{:?}", began.elapsed());
}

#[test]
fn a_refused_credential_ends_the_watch_as_refused() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Chunked);
    // (It is asked for once more before the watch ends: two openings.)
    let timing = Timing { attempts: 3, ..once() };
    let notes = watch_all(&request(&served.session, USER, true), "not-the-token", &Arc::new(AtomicBool::new(false)), timing);
    assert_eq!(notes, [IdleNote::Ended(IdleEnd::Refused)]);
    assert!(served.streams.lock().unwrap().is_empty());
    // No secret at all sends nothing.
    let notes = watch_all(&request(&served.session, USER, true), "", &Arc::new(AtomicBool::new(false)), timing);
    assert_eq!(notes, [IdleNote::Ended(IdleEnd::Refused)]);
}

#[test]
fn an_event_source_that_alone_refuses_the_credential_is_no_push() {
    let server = with_new_mail();
    server.with(|d| d.refuse_event_source = true);
    let served = serve(&server, Framing::Chunked);
    let notes = watch_all(&request(&served.session, USER, true), TOKEN, &Arc::new(AtomicBool::new(false)), Timing { attempts: 3, ..once() });
    assert_eq!(notes, [IdleNote::Ended(IdleEnd::NoIdle)]);
}

#[test]
fn a_watch_stopped_while_it_waits_ends_at_once() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Silent);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let watch_request = request(&served.session, USER, true);
    std::thread::spawn(move || {
        let notes = watch_all(&watch_request, TOKEN, &flag, Timing::default());
        let _ = tx.send((notes, Instant::now()));
    });
    // Once the stream is open and has told the new mail, it waits for more.
    let deadline = Instant::now() + Duration::from_secs(5);
    while served.streams.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    let stopped = Instant::now();
    cancel.store(true, Ordering::Relaxed);
    let (notes, ended) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(ended.duration_since(stopped) < Duration::from_secs(2));
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
}

#[test]
fn a_watch_stopped_between_two_openings_ends_at_once() {
    let server = with_new_mail();
    let served = serve(&server, Framing::Chunked);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let watch_request = request(&served.session, USER, true);
    // A wait of five minutes after the first stream ends.
    let timing = Timing { backoff: 300, backoff_most: 300, attempts: 5, ..once() };
    std::thread::spawn(move || {
        let _ = tx.send(watch_all(&watch_request, TOKEN, &flag, timing));
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while served.streams.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    cancel.store(true, Ordering::Relaxed);
    let notes = rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(notes, [IdleNote::Arrived, IdleNote::Arrived, IdleNote::Ended(IdleEnd::Stopped)]);
}

#[test]
fn a_watch_stopped_while_its_session_is_awaited_ends_before_the_session_gives_up() {
    // A server that takes the connection and the request and never answers.
    let (session, taken, server) = scripted(vec![Vec::new()]);
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let watch_request = request(&session, USER, true);
    std::thread::spawn(move || {
        let _ = tx.send(watch_all(&watch_request, TOKEN, &flag, Timing::default()));
    });
    // (Not before the server has the connection, or it would wait for one for ever.)
    taken.recv_timeout(Duration::from_secs(15)).unwrap();
    cancel.store(true, Ordering::Relaxed);
    // (A session is given 30 seconds; the stop is heard far sooner, whatever the machine.)
    let notes = rx.recv_timeout(Duration::from_secs(15)).unwrap();
    assert_eq!(notes.last(), Some(&IdleNote::Ended(IdleEnd::Stopped)));
    server.join().unwrap();
}

/// A server that answers one connection after another with `answers`, each a list of what is sent and
/// the milliseconds before it, and then holds each until its client closes it: the session's address
/// there, word of each connection as it is taken, and the thread, which ends with the last of them.
fn scripted(answers: Vec<Vec<(u64, &'static str)>>) -> (String, std::sync::mpsc::Receiver<()>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let session = format!("http://127.0.0.1:{}/jmap/session", listener.local_addr().unwrap().port());
    let (tx, taken) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = tx.send(());
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            for (wait, text) in answer {
                std::thread::sleep(Duration::from_millis(wait));
                if stream.write_all(text.as_bytes()).is_err() {
                    break;
                }
            }
            // (A client that closes with something unread resets the connection: closed all the same.)
            let _ = stream.read_to_end(&mut Vec::new());
        }
    });
    (session, taken, thread)
}

/// The fetch of the session at `address`, its redirects followed, with `within` for all of it.
fn fetched(address: &str, within: Duration) -> Result<(), mailcraft_jmap::Error> {
    let http = Session { cancel: Arc::new(AtomicBool::new(false)), until: Instant::now() + within };
    let credentials = mailcraft_jmap::Credentials::bearer(TOKEN).unwrap();
    crate::block_on::block_on(mailcraft_jmap::Connection::connect(http, address, credentials)).map(|_| ())
}

#[test]
fn a_session_sent_a_little_at_a_time_has_one_time_for_all_of_it() {
    // Never silent for as long as the fetch has, and whole only after it.
    let (session, _taken, _server) = scripted(vec![vec![
        (0, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"),
        (700, "2"),
        (700, "\r"),
        (700, "\n{}\r\n0\r\n\r\n"),
    ]]);
    let error = fetched(&session, Duration::from_millis(1500)).unwrap_err();
    assert!(matches!(error, mailcraft_jmap::Error::Transport(TransportError::TimedOut)), "{error:?}");
}

#[test]
fn a_session_and_its_redirects_have_one_time_between_them() {
    let elsewhere = "HTTP/1.1 307 Elsewhere\r\nLocation: /jmap/session\r\nContent-Length: 0\r\n\r\n";
    // Each comes well within the time there is; the two together don't.
    let (session, _taken, _server) = scripted(vec![vec![(700, elsewhere)], vec![(1000, "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")]]);
    let error = fetched(&session, Duration::from_millis(1500)).unwrap_err();
    assert!(matches!(error, mailcraft_jmap::Error::Transport(TransportError::TimedOut)), "{error:?}");
}

#[test]
fn a_session_that_says_it_is_too_long_is_refused_before_its_body() {
    // One octet over what a session may weigh, and none of them comes.
    let (session, _taken, server) = scripted(vec![vec![(0, "HTTP/1.1 200 OK\r\nContent-Length: 4194305\r\n\r\n")]]);
    let error = fetched(&session, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(error, mailcraft_jmap::Error::Unusable(mailcraft_jmap::Unusable::BodyTooLarge)), "{error:?}");
    server.join().unwrap();
}
