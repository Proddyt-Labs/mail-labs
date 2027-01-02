// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures on a network whose NAT64 translator has a prefix of its own (RFC 6052 §2.2), which
//! may carry a private IPv4 address inside an IPv6 one that reads as public.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::*;
use crate::nat64::DISCOVERY_NAME;
use crate::nat64_tests::{LENGTHS, embed, ipv4only_arpa, no_nat64};

/// Nobody's prefix inside `2000::/3`, standing in for a network's own.
fn nsp() -> Ipv6Addr {
    "3000:db8:122:344:5566::".parse().unwrap()
}

/// A DNS64 resolver under `nsp()`/`len` (or, with `None`, on a network without NAT64): each name
/// of `names` has only an IPv4 address, which it hands out as an IPv6 one under the prefix. The
/// names it was asked go to `asked`.
fn dns64<'a>(
    len: Option<u8>,
    names: &'a [(&'a str, Ipv4Addr)],
    asked: &'a Mutex<Vec<String>>,
) -> impl Fn(&str, u16, Duration, &Cancel) -> Vec<SocketAddr> + 'a {
    move |host: &str, port: u16, _: Duration, _: &Cancel| {
        asked.lock().unwrap().push(host.to_string());
        if host == DISCOVERY_NAME {
            return len.map(|len| ipv4only_arpa(nsp(), len)).unwrap_or_else(no_nat64);
        }
        names
            .iter()
            .filter(|(name, _)| *name == host)
            .map(|(_, v4)| match len {
                Some(len) => SocketAddr::new(IpAddr::V6(embed(nsp(), len, *v4)), port),
                None => SocketAddr::new(IpAddr::V4(*v4), port),
            })
            .collect()
    }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[test]
fn a_name_that_dns64_writes_under_the_networks_own_prefix_is_judged_by_the_ipv4_address_it_carries() {
    let names = [
        ("inside.example", Ipv4Addr::new(10, 0, 0, 1)),
        ("metadata.example", Ipv4Addr::new(169, 254, 169, 254)),
        ("outside.example", Ipv4Addr::new(8, 8, 8, 8)),
    ];
    for len in LENGTHS {
        let asked = Mutex::new(Vec::new());
        let lookup = dns64(Some(len), &names, &asked);
        let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
        // What the name has is refused before anything is sent, as its address written out is.
        for url in ["http://inside.example/a.png", "https://metadata.example/latest/meta-data/"] {
            assert_eq!(fetch_with(url, &reach, &Limits::default()), Err(PictureError::NotPublic), "/{len} {url}");
        }
        for v4 in [Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::new(127, 0, 0, 1), Ipv4Addr::new(192, 168, 1, 1)] {
            let url = format!("http://[{}]/a.png", embed(nsp(), len, v4));
            assert_eq!(fetch_with(&url, &reach, &Limits::default()), Err(PictureError::NotPublic), "/{len} {url}");
        }
        // A public address under the prefix is reached as before.
        let outside = SocketAddr::new(IpAddr::V6(embed(nsp(), len, Ipv4Addr::new(8, 8, 8, 8))), 80);
        assert_eq!(addresses("outside.example", 80, &reach, soon(), &Cancel::new()), Ok(vec![outside]), "/{len}");
        assert!(asked.lock().unwrap().iter().any(|name| name == DISCOVERY_NAME), "/{len}");
    }
}

#[test]
fn the_network_is_asked_for_its_prefixes_only_when_there_is_an_ipv6_address_to_judge() {
    let names = [("outside.example", Ipv4Addr::new(8, 8, 8, 8))];
    let asked = Mutex::new(Vec::new());
    let lookup = dns64(None, &names, &asked);
    let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
    let outside = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 80);
    assert_eq!(addresses("outside.example", 80, &reach, soon(), &Cancel::new()), Ok(vec![outside]));
    assert_eq!(*asked.lock().unwrap(), vec!["outside.example".to_string()]);
}

#[test]
fn without_nat64_an_ipv6_address_is_judged_as_before() {
    // No prefix learnt: the address is taken as the public IPv6 address it reads as.
    let asked = Mutex::new(Vec::new());
    let lookup = dns64(None, &[], &asked);
    let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
    let address = embed(nsp(), 96, Ipv4Addr::new(10, 0, 0, 1));
    assert_eq!(addresses(&address.to_string(), 80, &reach, soon(), &Cancel::new()), Ok(vec![SocketAddr::new(IpAddr::V6(address), 80)]));
    assert_eq!(*asked.lock().unwrap(), vec![DISCOVERY_NAME.to_string()]);
    // Nor is anything learnt that lets through what is refused already: the local-use NAT64 prefix
    // (RFC 8215) and the well-known one with a private address.
    let lookup =
        |host: &str, _: u16, _: Duration, _: &Cancel| if host == DISCOVERY_NAME { ipv4only_arpa("64:ff9b:1::".parse().unwrap(), 48) } else { vec![] };
    let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
    for url in ["http://[64:ff9b:1::808:808]/a.png", "http://[64:ff9b::a00:1]/a.png"] {
        assert_eq!(fetch_with(url, &reach, &Limits::default()), Err(PictureError::NotPublic), "{url}");
    }
}

#[test]
fn a_picture_stopped_while_the_prefixes_are_asked_for_is_stopped() {
    let cancel = Cancel::new();
    let stopping = cancel.clone();
    let lookup = move |host: &str, port: u16, _: Duration, _: &Cancel| {
        if host == DISCOVERY_NAME {
            stopping.cancel();
            return no_nat64();
        }
        vec![SocketAddr::new(IpAddr::V6(embed(nsp(), 96, Ipv4Addr::new(8, 8, 8, 8))), port)]
    };
    let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
    assert_eq!(addresses("outside.example", 80, &reach, soon(), &cancel), Err(PictureError::Cancelled));
}

#[test]
fn without_an_answer_about_the_network_no_ipv6_address_is_connected_to() {
    let v6 = SocketAddr::new(IpAddr::V6(embed(nsp(), 96, Ipv4Addr::new(10, 0, 0, 1))), 80);
    let v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 80);
    let lookup = |host: &str, _: u16, _: Duration, _: &Cancel| match host {
        "both.example" => vec![v6, v4],
        "six.example" => vec![v6],
        _ => vec![],
    };
    let reach = Reach { lookup: &lookup, stand_ins: &[], dial: None };
    assert_eq!(addresses("both.example", 80, &reach, soon(), &Cancel::new()), Ok(vec![v4]));
    for host in ["six.example".to_string(), v6.ip().to_string()] {
        assert!(matches!(addresses(&host, 80, &reach, soon(), &Cancel::new()), Err(PictureError::Net(NetError::Connect { .. }))), "{host}");
    }
}

#[test]
fn a_redirect_to_an_address_under_the_networks_own_prefix_is_not_followed() {
    // A server on the web (this machine stands in for it) that sends the picture on into the
    // network behind the translator.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let web = listener.local_addr().unwrap();
    let inside = embed(nsp(), 96, Ipv4Addr::new(10, 0, 0, 1));
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]).unwrap();
        write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://[{inside}]/a.png\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
    });
    let lookup = move |host: &str, _: u16, _: Duration, _: &Cancel| if host == DISCOVERY_NAME { ipv4only_arpa(nsp(), 96) } else { vec![web] };
    let stand_ins = [web];
    let reach = Reach { lookup: &lookup, stand_ins: &stand_ins, dial: None };
    let url = format!("http://web.example:{}/a.png", web.port());
    assert_eq!(fetch_with(&url, &reach, &Limits::default()), Err(PictureError::NotPublic));
    server.join().unwrap();
}
