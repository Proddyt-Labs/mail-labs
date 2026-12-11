// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A picture a person chose to take over a secure connection alone (`fetch_secure_cancellable`):
//! an `http://` address is refused before anything is sent, and a redirect that leads from
//! `https://` to `http://` is never followed.
//!
//! The one server here is plain `http` on this machine, standing in for the internet: what it
//! can show is that it was never asked. The downgrade by redirect is judged where the loop
//! judges it, on the address a redirect leads to (`follow`, then `scheme_allowed`).

use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc;
use std::time::Duration;

use super::{Cancel, Limits, PictureError, Reach, address, fetch_with_cancel, follow, scheme_allowed};

fn secure() -> Limits {
    Limits { https_only: true, patience: Duration::from_secs(5), connect: Duration::from_secs(3), ..Limits::default() }
}

fn names(_: &str, _: u16, _: Duration, _: &Cancel) -> Vec<SocketAddr> {
    Vec::new()
}

#[test]
fn an_http_address_is_refused_before_anything_is_sent() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (seen, asked) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        if listener.accept().is_ok() {
            let _ = seen.send(());
        }
    });
    let reach = Reach { lookup: &names, stand_ins: &[at], dial: None };
    assert_eq!(fetch_with_cancel(&format!("http://{at}/a.gif"), &reach, &secure(), &Cancel::new()), Err(PictureError::Address));
    assert!(asked.recv_timeout(Duration::from_millis(300)).is_err(), "nothing connected");
}

#[test]
fn a_redirect_from_https_to_http_is_not_allowed_and_one_that_stays_secure_is() {
    let from = address("https://pictures.example/a/b.gif").unwrap();
    let strict = secure();
    let anything = Limits::default();
    for to in ["http://pictures.example/b.gif", "http://other.example/b.gif", "//other.example/b.gif", "HTTP://pictures.example/b.gif"] {
        let at = follow(&from, to).unwrap();
        // A scheme-relative address keeps the scheme of where it is written from.
        let secure_by_scheme = to.starts_with("//");
        assert_eq!(scheme_allowed(&strict, &at).is_ok(), secure_by_scheme, "{to}");
        assert_eq!(scheme_allowed(&anything, &at), Ok(()), "{to}: pictures of a message may be asked for over http");
    }
    for to in ["https://cdn.example/b.gif", "/c.gif", "c.gif", "../d.gif"] {
        assert_eq!(scheme_allowed(&strict, &follow(&from, to).unwrap()), Ok(()), "{to}");
    }
}
