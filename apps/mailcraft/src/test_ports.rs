// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Ports for the tests that need one nobody answers on.

use std::net::{TcpListener, TcpStream};

/// A port of 127.0.0.1 that refuses every connection for as long as the returned sockets are
/// kept. The port is the near end of a connection the test holds: no socket listens on it, and
/// while it is in use no other program or test is given it. (A port that was free a moment ago
/// can be taken by anybody in between, and then answers.)
pub(crate) fn refusing_port() -> (u16, (TcpStream, TcpStream)) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (far, _) = listener.accept().unwrap();
    (near.local_addr().unwrap().port(), (near, far))
}
