// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1112: a handshake is bounded by the time it is given, and a host nobody chose is reached
//! only at public addresses.

use super::*;
use std::io::Write;

/// A server on this machine, said to speak TLS, that does with its one connection what `serve` says.
fn serving(serve: impl FnOnce(TcpStream) + Send + 'static) -> Server {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        if let Ok((peer, _)) = listener.accept() {
            serve(peer);
        }
    });
    Server { host: "127.0.0.1".into(), port, security: Security::Tls }
}

#[test]
fn a_handshake_gets_no_more_time_than_it_is_given() {
    // It takes the connection and never shakes hands.
    let (hold, held) = std::sync::mpsc::channel::<()>();
    let quiet = serving(move |peer| {
        let _ = held.recv();
        drop(peer);
    });
    let started = Instant::now();
    let brief = Patience { handshake: Duration::from_millis(300), ..Patience::default() };
    assert!(matches!(open(&quiet, Service::Http, &brief), Err(NetError::Tls { .. })));
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    drop(hold);
}

#[test]
fn a_handshake_that_trickles_in_gets_no_more_time_either() {
    // The start of a handshake record 16 KB long, then a byte of it now and then: each comes
    // well within the time given, and the record never ends.
    let slow = serving(|mut peer| {
        let _ = peer.write_all(&[0x16, 0x03, 0x03, 0x40, 0x00]);
        for _ in 0..400 {
            std::thread::sleep(Duration::from_millis(25));
            if peer.write_all(&[0]).is_err() {
                break;
            }
        }
    });
    let started = Instant::now();
    let brief = Patience { handshake: Duration::from_millis(300), ..Patience::default() };
    assert!(matches!(open(&slow, Service::Http, &brief), Err(NetError::Tls { .. })));
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[test]
fn a_name_with_an_address_that_is_not_public_is_not_reached_when_only_public_ones_may_be() {
    let at = |text: &str| -> SocketAddr { text.parse().unwrap() };
    let public = at("93.184.216.34:443");
    assert_eq!(allowed(vec![public], false, Reach::Public).ok(), Some(vec![public]));
    for inside in ["127.0.0.1:443", "10.1.2.3:443", "192.168.0.10:443", "169.254.169.254:443", "[::1]:443", "[fd00::1]:443", "[::ffff:10.0.0.1]:443"]
    {
        // One such address refuses them all.
        assert!(allowed(vec![public, at(inside)], false, Reach::Public).is_err(), "{inside}");
        assert_eq!(allowed(vec![at(inside)], false, Reach::Any).ok(), Some(vec![at(inside)]), "{inside}");
    }
    // Without encryption, this machine alone, as ever.
    assert_eq!(allowed(vec![public, at("127.0.0.1:80")], true, Reach::Any).ok(), Some(vec![at("127.0.0.1:80")]));
}
