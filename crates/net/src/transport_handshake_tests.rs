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
    assert_eq!(allowed(vec![public], false, Reach::Public, Vec::new).ok(), Some(vec![public]));
    for inside in ["127.0.0.1:443", "10.1.2.3:443", "192.168.0.10:443", "169.254.169.254:443", "[::1]:443", "[fd00::1]:443", "[::ffff:10.0.0.1]:443"]
    {
        // One such address refuses them all.
        assert!(allowed(vec![public, at(inside)], false, Reach::Public, Vec::new).is_err(), "{inside}");
        assert_eq!(allowed(vec![at(inside)], false, Reach::Any, Vec::new).ok(), Some(vec![at(inside)]), "{inside}");
    }
    // Without encryption, this machine alone, as ever.
    assert_eq!(allowed(vec![public, at("127.0.0.1:80")], true, Reach::Any, Vec::new).ok(), Some(vec![at("127.0.0.1:80")]));
}

#[test]
fn an_address_under_the_networks_own_nat64_prefix_is_judged_by_the_ipv4_one_it_carries() {
    // A network whose translator has a prefix of its own, inside 2000::/3 (RFC 6052 §2.2).
    let nsp: std::net::Ipv6Addr = "3000:db8:122:344::".parse().unwrap();
    let under = |v4: [u8; 4]| SocketAddr::new(IpAddr::V6(crate::nat64_tests::embed(nsp, 96, v4.into())), 443);
    let dns64 = || crate::nat64_tests::ipv4only_arpa(nsp, 96);
    for inside in [[10, 0, 0, 1], [127, 0, 0, 1], [169, 254, 169, 254], [192, 168, 0, 10]] {
        assert!(allowed(vec![under(inside)], false, Reach::Public, dns64).is_err(), "{inside:?}");
        assert!(allowed(vec![under([8, 8, 8, 8]), under(inside)], false, Reach::Public, dns64).is_err(), "{inside:?}");
    }
    assert_eq!(allowed(vec![under([8, 8, 8, 8])], false, Reach::Public, dns64).ok(), Some(vec![under([8, 8, 8, 8])]));
    // Without NAT64 it reads as the public address it looks like.
    assert_eq!(allowed(vec![under([10, 0, 0, 1])], false, Reach::Public, crate::nat64_tests::no_nat64).ok(), Some(vec![under([10, 0, 0, 1])]));
    // Without an answer nobody knows where it leads: only the name's IPv4 addresses are left.
    let v4: SocketAddr = "93.184.216.34:443".parse().unwrap();
    assert!(allowed(vec![under([8, 8, 8, 8])], false, Reach::Public, Vec::new).is_err());
    assert_eq!(allowed(vec![under([8, 8, 8, 8]), v4], false, Reach::Public, Vec::new).ok(), Some(vec![v4]));
    // The network is asked only when there is an IPv6 address to judge, and only for Reach::Public.
    let public: SocketAddr = "93.184.216.34:443".parse().unwrap();
    assert!(allowed(vec![public], false, Reach::Public, || panic!("asked")).is_ok());
    assert!(allowed(vec![under([10, 0, 0, 1])], false, Reach::Any, || panic!("asked")).is_ok());
}

/// A resolver that never answers about the network's prefixes holds the connection up no longer than
/// the time it has, and then only IPv4 is used.
#[test]
fn asking_for_the_nat64_prefixes_ends_with_the_time_there_is() {
    let found = || vec!["192.0.0.170:0".parse::<SocketAddr>().unwrap()];
    assert_eq!(nat64_answer(Duration::from_secs(60), &|| Duration::MAX, found), found());
    let (long, short) = (Duration::from_secs(60), Duration::from_millis(50));
    // (What connecting may take, and what is left of the caller's time.)
    for (connect, left) in [(short, long), (long, short)] {
        let (hold, held) = std::sync::mpsc::channel::<()>();
        let silent = move || {
            let _ = held.recv_timeout(Duration::from_secs(30));
            found()
        };
        let started = Instant::now();
        assert!(nat64_answer(connect, &|| left, silent).is_empty());
        assert!(started.elapsed() < Duration::from_secs(4), "{:?}", started.elapsed());
        drop(hold);
    }
}
