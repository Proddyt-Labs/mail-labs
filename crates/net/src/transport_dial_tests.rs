// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #433: an address that never answers doesn't use up the time the server's other addresses need.
//! #3477: a caller that gave up, or whose time is over, has no address connected to.

use super::*;

#[test]
fn an_address_that_never_answers_leaves_time_for_the_next() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let here = listener.local_addr().unwrap();
    // TEST-NET-1 goes nowhere: it times out, or the network says at once it can't get there.
    let nowhere = SocketAddr::from(([192, 0, 2, 1], here.port()));
    let budget = Duration::from_secs(2);
    let started = Instant::now();
    let tcp = connect_first(&[nowhere, here], budget, &|| Duration::MAX).expect("the second address was never tried");
    assert_eq!(tcp.peer_addr().unwrap(), here);
    assert!(started.elapsed() < budget, "took {:?}", started.elapsed());
}

#[test]
fn no_address_says_so() {
    assert_eq!(
        connect_first(&[], Duration::from_secs(1), &|| Duration::MAX).err().map(|e| e.to_string()).as_deref(),
        Some("no address was found for the name")
    );
}

/// A listener on this machine, and whether anybody has connected to it.
fn untouched() -> (SocketAddr, impl Fn() -> bool) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let here = listener.local_addr().unwrap();
    (here, move || matches!(listener.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock))
}

#[test]
fn a_connection_given_up_while_its_name_was_looked_up_is_not_made() {
    let (here, untouched) = untouched();
    let server = Server { host: "127.0.0.1".into(), port: here.port(), security: Security::None };
    let abort = AtomicBool::new(true);
    let made = open_reaching(&server, Service::Http, &Patience::default(), None, Reach::Any, Some(&abort));
    assert!(matches!(made, Err(NetError::Connect { .. })));
    assert!(untouched());
}

#[test]
fn no_address_is_tried_once_the_callers_time_is_over() {
    // The lookup took all of it: what the connection may take is counted after that, not before.
    let (here, untouched) = untouched();
    let second = Duration::from_secs(1);
    let made = dial("127.0.0.1", here.port(), true, Reach::Any, second, second, &|| Duration::ZERO);
    assert!(matches!(made, Err(NetError::Connect { .. })));
    assert!(untouched());
}

#[test]
fn the_next_address_is_not_tried_when_the_callers_time_ends_at_the_one_before() {
    let (here, untouched) = untouched();
    // (Nobody listens there any more: refused. After the other, so that it isn't given this port.)
    let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    // Looked at for the time all of it may take, then before each address.
    let looks = std::cell::Cell::new(0);
    let left = || {
        looks.set(looks.get() + 1);
        if looks.get() <= 2 { Duration::MAX } else { Duration::ZERO }
    };
    assert!(connect_first(&[gone, here], Duration::from_secs(4), &left).is_err());
    assert!(untouched());
}
