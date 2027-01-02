// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message's `http://` picture is asked for over `https`, and never otherwise by `fetch` (G2):
//! the address itself, and one a redirect leads to.
//!
//! The server here listens on this machine in the internet's stead and writes down the first bytes
//! it is sent: a TLS handshake, or a request anybody on the way could read.

use std::io::Read;
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc;
use std::time::Duration;

use super::{Cancel, Limits, PictureError, Reach, address, fetch_unencrypted_with, fetch_with, follow, over_https};

fn quick(limits: Limits) -> Limits {
    Limits { patience: Duration::from_secs(5), connect: Duration::from_secs(3), fair: Duration::from_millis(600), ..limits }
}

fn names(_: &str, _: u16, _: Duration, _: &Cancel) -> Vec<SocketAddr> {
    Vec::new()
}

/// A server that reads the start of what each connection sends, and hangs up.
fn listening() -> (SocketAddr, mpsc::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(3)));
            let mut start = [0u8; 16];
            let n = tcp.read(&mut start).unwrap_or(0);
            if tx.send(start[..n].to_vec()).is_err() {
                return;
            }
        }
    });
    (at, rx)
}

#[test]
fn an_http_address_is_asked_for_with_a_handshake_and_nothing_readable() {
    let (at, sent) = listening();
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    let url = format!("http://{at}/who-opened-it.gif");
    assert_eq!(fetch_with(&url, &reach, &quick(Limits::encrypted())), Err(PictureError::NoHttps));
    let first = sent.recv_timeout(Duration::from_secs(5)).unwrap();
    // A TLS record of a handshake (22, 3), not a GET.
    assert_eq!(first.get(..2), Some(&[22u8, 3][..]), "{first:?}");
    // It isn't tried again without: one connection was made.
    assert!(sent.recv_timeout(Duration::from_millis(300)).is_err());

    // The owner's yes is the other way, and it alone sends a request in the open.
    assert!(fetch_with(&url, &reach, &quick(Limits::default())).is_err());
    assert!(sent.recv_timeout(Duration::from_secs(5)).unwrap().starts_with(b"GET /who"));
}

/// A server that takes connections and never says a word.
#[test]
fn a_server_that_is_silent_on_https_has_none() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    let limits = Limits { patience: Duration::from_millis(400), ..quick(Limits::encrypted()) };
    assert_eq!(fetch_with(&format!("http://{at}/a.gif"), &reach, &limits), Err(PictureError::NoHttps));
    assert_eq!(fetch_with(&format!("https://{at}/a.gif"), &reach, &limits), Err(PictureError::TimedOut));
}

/// A name that isn't known has no server at all: that says nothing of its `https`.
#[test]
fn a_name_that_is_not_known_is_not_a_server_without_https() {
    let reach = Reach { lookup: &names, stand_ins: &[], dial: None };
    let result = fetch_with("http://pictures.example/a.gif", &reach, &quick(Limits::encrypted()));
    assert!(matches!(result, Err(PictureError::Net(_))), "{result:?}");
}

#[test]
fn an_https_address_that_fails_says_what_failed() {
    let (at, _sent) = listening();
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    let result = fetch_with(&format!("https://{at}/a.gif"), &reach, &quick(Limits::encrypted()));
    assert!(matches!(result, Err(PictureError::Net(_))), "{result:?}");
}

#[test]
fn a_refused_address_is_refused_as_before() {
    let reach = Reach { lookup: &names, stand_ins: &[], dial: None };
    for url in ["http://127.0.0.1/a.gif", "http://10.0.0.1/a.gif", "http://localhost/a.gif", "http://[::1]:80/a.gif"] {
        assert_eq!(fetch_with(url, &reach, &quick(Limits::encrypted())), Err(PictureError::NotPublic), "{url}");
    }
    assert_eq!(fetch_with("ftp://pictures.example/a.gif", &reach, &quick(Limits::encrypted())), Err(PictureError::Address));
}

#[test]
fn an_address_and_a_redirect_become_the_https_one_of_the_same_place() {
    for (from, port, was) in [
        ("http://pictures.example/a.gif?x=1", 0, true),
        ("http://pictures.example:80/a.gif?x=1", 0, true),
        ("http://pictures.example:8080/a.gif?x=1", 8080, true),
        ("https://pictures.example/a.gif?x=1", 0, false),
        ("https://pictures.example:80/a.gif?x=1", 80, false),
    ] {
        let mut at = address(from).unwrap();
        assert_eq!(over_https(&mut at), was, "{from}");
        assert!(at.secure && at.host == "pictures.example" && at.path == "/a.gif?x=1", "{from}: {at:?}");
        assert_eq!(at.port, port, "{from}");
    }
    let from = address("https://pictures.example/a.gif").unwrap();
    let mut led = follow(&from, "http://other.example/b.gif").unwrap();
    assert!(over_https(&mut led) && led.secure);
}

/// A server with no `https`, which answers a request in the open with `answer`; what each connection
/// began with, a handshake (`true`) or a request.
fn plain_only(answer: String) -> (SocketAddr, mpsc::Receiver<bool>) {
    use std::io::Write;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(3)));
            let mut start = [0u8; 2048];
            let n = tcp.read(&mut start).unwrap_or(0);
            let handshake = !start[..n].starts_with(b"GET ");
            // (Noted before it is answered: whoever has the answer finds the note there.)
            if tx.send(handshake).is_err() {
                return;
            }
            if !handshake {
                let _ = tcp.write_all(answer.as_bytes());
            }
        }
    });
    (at, rx)
}

/// The owner's yes to plain `http` is for the servers that have no `https`: each one on the way is
/// asked over `https` first, the first and the one it leads to.
#[test]
fn a_yes_to_http_still_asks_each_server_over_https_first() {
    let (last, seen_last) = plain_only("HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nGIF".into());
    let (first, seen_first) = plain_only(format!("HTTP/1.1 302 Found\r\nLocation: http://{last}/b.gif\r\nContent-Length: 0\r\n\r\n"));
    let stand_ins = [first, last];
    let reach = Reach { lookup: &names, stand_ins: &stand_ins, dial: None };
    let url = format!("http://{first}/a.gif");
    // (By the way the program goes, with its own limits.)
    assert_eq!(fetch_unencrypted_with(&url, &reach).as_deref(), Ok(&b"GIF"[..]));
    for seen in [seen_first, seen_last] {
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [true, false]);
    }
}

/// One found to have no `https` isn't tried again when it leads to itself, and going round ends.
#[test]
fn a_server_without_https_is_found_out_once() {
    let (at, seen) = plain_only("HTTP/1.1 302 Found\r\nLocation: /again.gif\r\nContent-Length: 0\r\n\r\n".into());
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    assert_eq!(fetch_with(&format!("http://{at}/a.gif"), &reach, &quick(Limits::or_plain())), Err(PictureError::TooManyRedirects));
    assert_eq!(seen.try_iter().filter(|handshake| *handshake).count(), 1);
}

/// An `https://` address is never asked for in the open, whatever was said.
#[test]
fn a_yes_to_http_is_not_for_an_https_address() {
    let (at, seen) = plain_only(String::new());
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    assert!(fetch_with(&format!("https://{at}/a.gif"), &reach, &quick(Limits::or_plain())).is_err());
    assert_eq!(seen.recv_timeout(Duration::from_secs(5)), Ok(true));
    assert!(seen.recv_timeout(Duration::from_millis(300)).is_err());
}

/// A server that says nothing to a handshake doesn't use up the time for the request in the open.
#[test]
fn a_silent_handshake_leaves_time_for_the_request() {
    use std::io::Write;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut silent = Vec::new();
        while let Ok((mut tcp, _)) = listener.accept() {
            let mut start = [0u8; 2048];
            let n = tcp.read(&mut start).unwrap_or(0);
            if start[..n].starts_with(b"GET ") {
                let _ = tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nGIF");
            } else {
                silent.push(tcp);
            }
        }
    });
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    let limits = Limits { patience: Duration::from_secs(1), ..quick(Limits::or_plain()) };
    assert_eq!(fetch_with(&format!("http://{at}/a.gif"), &reach, &limits).as_deref(), Ok(&b"GIF"[..]));
}

/// The first server has no `https` and is slow to lead on: the next one gets only a rest of the time, and
/// that it doesn't answer in it is no reason to ask it in the open.
#[test]
fn a_server_that_had_no_time_to_answer_is_not_asked_in_the_open() {
    use std::io::Write;
    let (next, sent) = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut slow = Vec::new();
            while let Ok((mut tcp, _)) = listener.accept() {
                let mut start = [0u8; 16];
                let n = tcp.read(&mut start).unwrap_or(0);
                slow.push(tcp);
                if tx.send(start[..n].starts_with(b"GET ")).is_err() {
                    return;
                }
            }
        });
        (at, rx)
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let first = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            let mut start = [0u8; 2048];
            let n = tcp.read(&mut start).unwrap_or(0);
            if start[..n].starts_with(b"GET ") {
                std::thread::sleep(Duration::from_millis(1_500));
                let _ = tcp.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{next}/b.gif\r\nContent-Length: 0\r\n\r\n").as_bytes());
            }
        }
    });
    let stand_ins = [first, next];
    let reach = Reach { lookup: &names, stand_ins: &stand_ins, dial: None };
    let limits = Limits { patience: Duration::from_secs(2), fair: Duration::from_secs(1), ..quick(Limits::or_plain()) };
    assert_eq!(fetch_with(&format!("http://{first}/a.gif"), &reach, &limits), Err(PictureError::TimedOut));
    assert_eq!(sent.recv_timeout(Duration::from_secs(5)), Ok(false));
    assert!(sent.recv_timeout(Duration::from_millis(300)).is_err());
}

/// The same when it was the looking up of its name that took the time.
#[test]
fn a_server_whose_name_took_the_time_is_not_asked_in_the_open() {
    use std::io::Write;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (tx, sent) = mpsc::channel();
    std::thread::spawn(move || {
        let mut silent = Vec::new();
        while let Ok((mut tcp, _)) = listener.accept() {
            let mut start = [0u8; 2048];
            let n = tcp.read(&mut start).unwrap_or(0);
            let handshake = !start[..n].starts_with(b"GET ");
            let _ = tx.send(handshake);
            if handshake {
                silent.push(tcp);
            } else {
                let _ = tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nGIF");
            }
        }
    });
    let slow = |_: &str, _: u16, _: Duration, _: &Cancel| {
        std::thread::sleep(Duration::from_millis(1_400));
        vec![at]
    };
    let reach = Reach { lookup: &slow, stand_ins: &[at], dial: None };
    let limits = Limits { patience: Duration::from_secs(2), fair: Duration::from_secs(1), ..quick(Limits::or_plain()) };
    assert_eq!(fetch_with("http://pictures.example/a.gif", &reach, &limits), Err(PictureError::TimedOut));
    assert_eq!(sent.recv_timeout(Duration::from_secs(5)), Ok(true));
    assert!(sent.recv_timeout(Duration::from_millis(300)).is_err());
}
