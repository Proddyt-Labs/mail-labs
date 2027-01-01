// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! New mail on an Exchange server account heard through the host's own transport
//! ([`crate::ews_watch`], [`crate::ews_runner::Transport`], `mailcraft_net::https`), against a
//! loopback server that speaks HTTP for real: the streaming answer goes out in chunks, one now and
//! one when the test says so, and stays open in between. Nothing here leaves the machine; every
//! name, address and id is invented.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_ews::Secret;
use mailcraft_model::sync::{IdleEnd, IdleNote, SyncRequest};
use mailcraft_model::{Account, AccountKind, EwsServer};

use crate::ews_known_sign_in::{Refusal, of_this_run};
use crate::ews_watch::{Timing, watch_timed};

const USER: &str = "CORP\\ada";
const PASSWORD: &str = "an invented password";
const MESSAGES: &str = "http://schemas.microsoft.com/exchange/services/2006/messages";
const TYPES: &str = "http://schemas.microsoft.com/exchange/services/2006/types";

fn soap(body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><m:{body}</s:Body></s:Envelope>"
    )
}

fn subscribed(watermark: &str) -> String {
    let mark = if watermark.is_empty() { String::new() } else { format!("<m:Watermark>{watermark}</m:Watermark>") };
    soap(&format!(
        "SubscribeResponse xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><m:ResponseMessages><m:SubscribeResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:SubscriptionId>SUB-1</m:SubscriptionId>{mark}</m:SubscribeResponseMessage></m:ResponseMessages></m:SubscribeResponse>"
    ))
}

fn refused(code: &str) -> String {
    soap(&format!(
        "SubscribeResponse xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><m:ResponseMessages><m:SubscribeResponseMessage ResponseClass=\"Error\"><m:ResponseCode>{code}</m:ResponseCode></m:SubscribeResponseMessage></m:ResponseMessages></m:SubscribeResponse>"
    ))
}

fn events(new_mail: bool) -> String {
    let event = if new_mail {
        "<t:NewMailEvent><t:Watermark>W2</t:Watermark></t:NewMailEvent>"
    } else {
        "<t:StatusEvent><t:Watermark>W2</t:Watermark></t:StatusEvent>"
    };
    soap(&format!(
        "GetEventsResponse xmlns:m=\"{MESSAGES}\" xmlns:t=\"{TYPES}\"><m:ResponseMessages><m:GetEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Notification><t:SubscriptionId>SUB-1</t:SubscriptionId><t:PreviousWatermark>W1</t:PreviousWatermark><t:MoreEvents>false</t:MoreEvents>{event}</m:Notification></m:GetEventsResponseMessage></m:ResponseMessages></m:GetEventsResponse>"
    ))
}

const STREAM_HEAD: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\"><s:Body><m:GetStreamingEventsResponse xmlns:m=\"http://schemas.microsoft.com/exchange/services/2006/messages\" xmlns:t=\"http://schemas.microsoft.com/exchange/services/2006/types\"><m:ResponseMessages>";
const STREAM_ALIVE: &str = "<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:ConnectionStatus>OK</m:ConnectionStatus></m:GetStreamingEventsResponseMessage>";
const STREAM_MAIL: &str = "<m:GetStreamingEventsResponseMessage ResponseClass=\"Success\"><m:ResponseCode>NoError</m:ResponseCode><m:Notifications><m:Notification><t:SubscriptionId>SUB-1</t:SubscriptionId><t:NewMailEvent><t:Watermark>W2</t:Watermark></t:NewMailEvent></m:Notification></m:Notifications></m:GetStreamingEventsResponseMessage>";

/// What the server does, and how the test talks to it.
struct Server {
    url: String,
    /// Said once to the test when a stream is open.
    opened: Receiver<()>,
    /// Said once to the test each time the client ends its subscription (`Unsubscribe`).
    ended: Receiver<()>,
    /// One token makes the server send new mail (in the stream, or to the next `GetEvents`).
    release: Sender<()>,
    stop: Arc<AtomicBool>,
    password: Arc<Password>,
}

/// What became of the right password: whether it was changed since (an open stream then ends), and
/// how often it was refused.
#[derive(Default)]
struct Password {
    changed: AtomicBool,
    refused: AtomicUsize,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.url.trim_start_matches("http://").split('/').next().unwrap_or_default());
    }
}

/// What the server is like.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Knows streaming: the stream stays open and says what happens.
    Streaming,
    /// Doesn't know `StreamingSubscriptionRequest`; knows pull.
    NoStreaming,
    /// Opens the stream, says one thing and then nothing (a network that dropped the connection).
    Mute,
}

/// A server on this machine.
fn serve(mode: Mode) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/EWS/Exchange.asmx", listener.local_addr().unwrap());
    let (opened_tx, opened) = channel();
    let (ended_tx, ended) = channel();
    let (release, release_rx) = channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let stop = Arc::new(AtomicBool::new(false));
    let password = Arc::new(Password::default());
    let (halt, kept) = (stop.clone(), password.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if halt.load(Ordering::Relaxed) {
                return;
            }
            let Ok(stream) = stream else { continue };
            let (opened_tx, ended_tx, release_rx, halt) = (opened_tx.clone(), ended_tx.clone(), release_rx.clone(), halt.clone());
            let kept = kept.clone();
            std::thread::spawn(move || {
                let _ = answer(stream, mode, &opened_tx, &ended_tx, &release_rx, &halt, &kept);
            });
        }
    });
    Server { url, opened, ended, release, stop, password }
}

fn chunk(stream: &mut TcpStream, text: &str) -> std::io::Result<()> {
    stream.write_all(format!("{:x}\r\n{text}\r\n", text.len()).as_bytes())?;
    stream.flush()
}

fn answer(
    mut stream: TcpStream,
    mode: Mode,
    opened: &Sender<()>,
    ended: &Sender<()>,
    release: &Mutex<Receiver<()>>,
    halt: &AtomicBool,
    password: &Password,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte)? == 0 {
            return Ok(());
        }
        head.extend_from_slice(&byte);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let field = |name: &str| {
        head.lines().find_map(|line| line.split_once(':').filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned()))
    };
    let mut body = vec![0u8; field("content-length").and_then(|n| n.parse().ok()).unwrap_or(0)];
    stream.read_exact(&mut body)?;
    let body = String::from_utf8_lossy(&body).into_owned();
    // The first request of a run goes with no credential: the server says how to sign in.
    let right = field("authorization").as_deref() == Some(Secret::basic(USER, PASSWORD).unwrap().expose());
    let changed = right && password.changed.load(Ordering::Relaxed);
    password.refused.fetch_add(usize::from(changed), Ordering::Relaxed);
    if !right || changed {
        return stream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"exchange\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    }
    let whole = |stream: &mut TcpStream, text: String| {
        stream.write_all(
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len()).as_bytes(),
        )?;
        stream.flush()
    };
    if body.contains("m:Unsubscribe") {
        let _ = ended.send(());
        return whole(&mut stream, subscribed(""));
    }
    if body.contains("StreamingSubscriptionRequest") {
        return whole(&mut stream, if mode == Mode::NoStreaming { refused("ErrorInvalidRequest") } else { subscribed("") });
    }
    if body.contains("PullSubscriptionRequest") {
        return whole(&mut stream, subscribed("W1"));
    }
    if body.contains("m:GetEvents") {
        let news = release.lock().unwrap().try_recv().is_ok();
        return whole(&mut stream, events(news));
    }
    if body.contains("GetStreamingEvents") {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nTransfer-Encoding: chunked\r\n\r\n")?;
        chunk(&mut stream, &format!("{STREAM_HEAD}{STREAM_ALIVE}"))?;
        let _ = opened.send(());
        if mode == Mode::Mute {
            // Nothing more, for as long as the test lasts.
            for _ in 0..300 {
                if halt.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            return Ok(());
        }
        // Open until the test says there is mail, then until the client goes away or the test is over.
        for _ in 0..300 {
            if halt.load(Ordering::Relaxed) || password.changed.load(Ordering::Relaxed) {
                return Ok(());
            }
            if release.lock().unwrap().recv_timeout(Duration::from_millis(100)).is_ok() {
                chunk(&mut stream, STREAM_MAIL)?;
            } else {
                chunk(&mut stream, STREAM_ALIVE)?;
            }
        }
        return Ok(());
    }
    whole(&mut stream, refused("ErrorInvalidRequest"))
}

fn request(server: &Server) -> SyncRequest {
    let account = Account {
        kind: AccountKind::Exchange,
        email: "ada@example.org".into(),
        ews: Some(EwsServer { url: server.url.clone(), username: USER.into(), ..Default::default() }),
        ..Default::default()
    };
    SyncRequest { account, password: PASSWORD.into(), ..Default::default() }
}

/// Runs a watch on a thread; what it says comes through the receiver.
fn start(server: &Server, timing: Timing) -> (Arc<AtomicBool>, Receiver<IdleNote>, std::thread::JoinHandle<()>) {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (request, flag) = (request(server), stop.clone());
    let handle = std::thread::spawn(move || {
        watch_timed(&request, &flag, timing, &mut |note| {
            let _ = tx.send(note);
        });
    });
    (stop, rx, handle)
}

fn soon() -> Duration {
    Duration::from_secs(20)
}

#[test]
fn new_mail_in_a_stream_that_stays_open_is_news_at_once() {
    let server = serve(Mode::Streaming);
    let (stop, notes, handle) = start(&server, Timing::default());
    // The stream is open, signed in with Basic as the server asked; nothing has been said yet.
    server.opened.recv_timeout(soon()).expect("the stream is opened");
    assert!(notes.recv_timeout(Duration::from_millis(300)).is_err(), "no news before there is mail");
    server.release.send(()).unwrap();
    assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Arrived));
    // Told to stop, the watch ends within a few seconds, with the stream still open, and the
    // subscription is ended at the server.
    stop.store(true, Ordering::Relaxed);
    assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Stopped)));
    server.ended.recv_timeout(soon()).expect("the subscription is ended at the server");
    handle.join().unwrap();
}

#[test]
fn a_connection_that_goes_silent_is_taken_for_dead_and_made_again() {
    let server = serve(Mode::Mute);
    let timing = Timing { silence: Duration::from_millis(1500), backoff: Duration::from_millis(50), ..Timing::default() };
    let (stop, notes, handle) = start(&server, timing);
    server.opened.recv_timeout(soon()).expect("the first stream is opened");
    // No word for longer than the limit: the watch lets go and asks again, with the same subscription.
    server.opened.recv_timeout(soon()).expect("a second stream is opened after the silence");
    stop.store(true, Ordering::Relaxed);
    assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Stopped)));
    handle.join().unwrap();
}

#[test]
fn a_server_without_streaming_is_asked_now_and_then() {
    let server = serve(Mode::NoStreaming);
    let timing = Timing { pull_every: Duration::from_millis(200), ..Timing::default() };
    let (stop, notes, handle) = start(&server, timing);
    assert!(notes.recv_timeout(Duration::from_millis(700)).is_err(), "nothing to say while there is no mail");
    server.release.send(()).unwrap();
    assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Arrived));
    stop.store(true, Ordering::Relaxed);
    assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Stopped)));
    handle.join().unwrap();
}

#[test]
fn a_wrong_password_ends_the_watch_as_refused() {
    let server = serve(Mode::Streaming);
    let mut wrong = request(&server);
    wrong.password = "not the password".into();
    let (tx, rx) = channel();
    let flag = AtomicBool::new(false);
    watch_timed(&wrong, &flag, Timing::default(), &mut |note| {
        let _ = tx.send(note);
    });
    assert_eq!(rx.try_iter().last(), Some(IdleNote::Ended(IdleEnd::Refused)));
}

/// How the one more try of another account with the same sign-in ends (#2325).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Try {
    /// Not before the watch is told to stop.
    Slow,
    Refused,
    Taken,
}

#[test]
fn a_watch_refused_while_another_account_tries_sends_nothing_before_that_is_over() {
    for became in [Try::Slow, Try::Refused, Try::Taken] {
        let server = serve(Mode::Streaming);
        let wait = Duration::from_millis(50);
        let timing = Timing { poll: wait, backoff: wait, backoff_most: wait, attempts: 10_000, ..Timing::default() };
        let (stop, notes, handle) = start(&server, timing);
        server.opened.recv_timeout(soon()).expect("the stream is opened");
        // The password is changed. Another account is refused first, and tries once more.
        let known = of_this_run();
        let asked = known.asking(&server.url, Secret::basic(USER, PASSWORD).unwrap().expose());
        let Refusal::TryOnce(trial) = known.refused(&asked, Some(b"".as_slice()), true, Instant::now()) else { panic!("it is tried") };
        server.password.changed.store(true, Ordering::Relaxed);
        let refused = || server.password.refused.load(Ordering::Relaxed);
        let began = Instant::now();
        while refused() == 0 && began.elapsed() < soon() {
            std::thread::sleep(Duration::from_millis(20));
        }
        // The watch would ask for the stream again many times over.
        assert!(notes.recv_timeout(wait * 10).is_err());
        assert_eq!(refused(), 1);
        match became {
            Try::Slow => {
                stop.store(true, Ordering::Relaxed);
                assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Stopped)));
            }
            Try::Refused => {
                trial.refused();
                assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Refused)));
            }
            Try::Taken => {
                server.password.changed.store(false, Ordering::Relaxed);
                trial.taken(None);
                server.opened.recv_timeout(soon()).expect("the watch goes on");
                stop.store(true, Ordering::Relaxed);
                assert_eq!(notes.recv_timeout(soon()), Ok(IdleNote::Ended(IdleEnd::Stopped)));
            }
        }
        handle.join().unwrap();
        assert_eq!(refused(), 1, "no `Unsubscribe` with the refused password");
        assert_eq!(server.ended.try_recv().is_ok(), became == Try::Taken);
    }
}
