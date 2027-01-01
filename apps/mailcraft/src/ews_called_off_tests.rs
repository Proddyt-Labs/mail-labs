// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A run of an Exchange server account called off while it waits for a whole message (#3158), against
//! a server on this machine: it ends wherever it waits, however it signs in, as one called off and
//! nothing else. And how many ask at a time is in `ews_many_downloads_tests.rs`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Sender, channel};

use mailcraft_ews::{Client, NtlmCredentials, Secret};

use super::*;

const WHOLE: &str = "<whole/>";

/// Far longer than a run called off takes to end, and sooner than it would end by itself.
const SOON: Duration = Duration::from_secs(20);

/// How the server has a run sign in, and what it says to the request once signed in.
#[derive(Clone)]
struct Server {
    ntlm: bool,
    /// The body of its answer to the first leg of an NTLM sign-in, which carries the challenge.
    challenge_body: usize,
    status: u16,
    body: Vec<u8>,
    /// Where it calls the run off, if it does.
    stops: Option<At>,
    /// What calls the run off.
    stop: Arc<AtomicBool>,
    /// The requests it had with a sign-in of their own: the run's, not those that only sign in.
    asked: Arc<AtomicU32>,
    /// The first legs of an NTLM sign-in it had.
    signing_in: Arc<AtomicU32>,
    /// Where it says nothing until it is let go on: each word through the channel lets one request
    /// go, and the end of the channel all of them.
    holds: Option<(At, Arc<Mutex<Receiver<()>>>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum At {
    /// Before the answer to the first leg of an NTLM sign-in.
    SigningIn,
    /// Once half of its answer is out; the rest never comes.
    Half,
    /// Before an answer that is all sent.
    Answer,
}

impl Server {
    fn basic() -> Server {
        Server {
            ntlm: false,
            challenge_body: 0,
            status: 200,
            body: WHOLE.into(),
            stops: None,
            stop: Arc::default(),
            asked: Arc::default(),
            signing_in: Arc::default(),
            holds: None,
        }
    }

    fn ntlm() -> Server {
        Server { ntlm: true, ..Server::basic() }
    }

    /// Its address.
    fn start(self) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/EWS/Exchange.asmx", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let server = self.clone();
                std::thread::spawn(move || server.serve(stream));
            }
        });
        url
    }

    fn serve(&self, mut stream: TcpStream) {
        while let Some(authorization) = request(&mut stream) {
            let negotiates = self.ntlm && authorization.starts_with("NTLM TlRMTVNTUAABAAAA");
            let asks = !authorization.is_empty() && !negotiates;
            if asks {
                self.asked.fetch_add(1, Ordering::Relaxed);
            }
            if negotiates {
                self.signing_in.fetch_add(1, Ordering::Relaxed);
            }
            if let Some((at, go)) = &self.holds
                && (*at == At::SigningIn && negotiates || *at == At::Answer && asks)
            {
                let _ = go.lock().unwrap().recv();
            }
            if self.stops == Some(At::SigningIn) && negotiates || self.stops == Some(At::Answer) && asks {
                self.stop.store(true, Ordering::Relaxed);
            }
            let (status, challenge, body) = if authorization.is_empty() {
                (401, if self.ntlm { "NTLM".to_owned() } else { "Basic realm=\"x\"".to_owned() }, Vec::new())
            } else if negotiates {
                (401, format!("NTLM {}", mailcraft_ews::standin_ntlm::challenge_token().0), vec![b' '; self.challenge_body])
            } else {
                (self.status, String::new(), self.body.clone())
            };
            let challenge = if challenge.is_empty() { String::new() } else { format!("WWW-Authenticate: {challenge}\r\n") };
            let head = format!("HTTP/1.1 {status} X\r\n{challenge}Content-Length: {}\r\n\r\n", body.len());
            let half = self.stops == Some(At::Half) && asks;
            let out = if half { body.len() / 2 } else { body.len() };
            if stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body[..out])).is_err() {
                return;
            }
            if half {
                self.stop.store(true, Ordering::Relaxed);
            }
        }
    }
}

/// Reads one request; its `Authorization` (empty for none), or `None` when the client is gone.
fn request(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).ok()?;
        head.extend_from_slice(&byte);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let field = |name: &str| {
        head.lines().filter_map(|line| line.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned())
    };
    let mut body = vec![0; field("Content-Length").and_then(|n| n.parse().ok()).unwrap_or(0)];
    stream.read_exact(&mut body).ok()?;
    Some(field("Authorization").unwrap_or_default())
}

/// [`Server::holds`] at `at`, and what lets it go on.
fn holding(at: At) -> (Option<(At, Arc<Mutex<Receiver<()>>>)>, Sender<()>) {
    let (go, wait) = channel();
    (Some((at, Arc::new(Mutex::new(wait)))), go)
}

fn transport() -> Transport {
    Transport::new("").with_ntlm(Some(NtlmCredentials::new("EXAMPLE\\ada", "an invented word").unwrap()))
}

/// A request to `url` whose answer carries a whole message of at most `limit` bytes, or (`None`)
/// any other.
fn asking(url: &str, whole: Option<usize>) -> HttpRequest {
    let client = Client::new(url, Secret::new("Basic invented")).unwrap();
    let request = client.request(&mailcraft_ews::GetItemMime::new("AAMk").element()).unwrap();
    match whole {
        Some(limit) => request.with_larger_response_limit(limit),
        None => request,
    }
}

/// Called off while its answer is waited for, with minutes to come in: the wait ends at
/// once, however the run signed in, whether it was the message that was coming or an error.
#[test]
fn a_run_called_off_while_a_whole_message_is_waited_for_ends_at_once() {
    for (server, status) in [(Server::basic(), 200), (Server::basic(), 500), (Server::ntlm(), 200), (Server::ntlm(), 500)] {
        let server = Server { stops: Some(At::Half), status, ..server };
        let (ntlm, stop, asked) = (server.ntlm, server.stop.clone(), server.asked.clone());
        let transport = transport().with_stop(&stop);
        let started = std::time::Instant::now();
        let why = transport.send(&asking(&server.start(), Some(1 << 20))).unwrap_err();
        assert_eq!(why, TransportError::Aborted, "ntlm {ntlm}, {status}");
        assert!(started.elapsed() < SOON, "ntlm {ntlm}, {status}: {:?}", started.elapsed());
        assert_eq!(asked.load(Ordering::Relaxed), 1, "ntlm {ntlm}, {status}: not asked again");
    }
}

/// Called off in the middle of a refusal: the password was turned down all the same, and that is not
/// lost with the rest, or it would go out once more.
#[test]
fn a_refusal_called_off_half_way_is_still_a_refusal() {
    for server in [Server::basic(), Server::ntlm()] {
        let server = Server { stops: Some(At::Half), status: 401, ..server };
        let (ntlm, asked) = (server.ntlm, server.asked.clone());
        // (Once the run has read that it is refused, and not by the server, which can't tell when.)
        let transport = Transport { stops_at_head: true, ..transport().with_stop(&Arc::default()) };
        let answer = transport.send(&asking(&server.start(), Some(1 << 20)));
        assert_eq!(answer.unwrap().status(), 401, "ntlm {ntlm}");
        assert_eq!(asked.load(Ordering::Relaxed), 1, "ntlm {ntlm}");
    }
}

/// Nor is it taken for a message too large, or for the server's error, when what came was too long
/// as well: the message is one still to be downloaded.
#[test]
fn a_run_called_off_is_never_a_message_too_large() {
    for (server, status) in [(Server::basic(), 200), (Server::basic(), 500), (Server::ntlm(), 200), (Server::ntlm(), 500)] {
        let server = Server { stops: Some(At::Answer), status, body: vec![b' '; 1_001], ..server };
        let (ntlm, stop) = (server.ntlm, server.stop.clone());
        let transport = transport().with_stop(&stop);
        let why = transport.send(&asking(&server.start(), Some(1_000))).unwrap_err();
        assert_eq!(why, TransportError::Aborted, "ntlm {ntlm}, {status}");
    }
}

/// Called off in the middle of an NTLM sign-in: the message is never asked for, also when the
/// server's challenge was too long to be read.
#[test]
fn a_run_called_off_while_it_signs_in_asks_for_no_message() {
    for challenge_body in [0, 64 * 1024 + 1] {
        let server = Server { stops: Some(At::SigningIn), challenge_body, ..Server::ntlm() };
        let (stop, asked) = (server.stop.clone(), server.asked.clone());
        let transport = transport().with_stop(&stop);
        let why = transport.send(&asking(&server.start(), Some(1 << 20))).unwrap_err();
        assert_eq!(asked.load(Ordering::Relaxed), 0, "{challenge_body}");
        assert_eq!(why, TransportError::Aborted, "{challenge_body}");
    }
}

#[path = "ews_many_downloads_tests.rs"]
mod many_downloads;
