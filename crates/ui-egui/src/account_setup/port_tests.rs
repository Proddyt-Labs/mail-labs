// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A port that goes with one way of encryption chooses it, until the owner chooses.
use super::*;

const IMAP: (u16, u16) = (993, 143);
const SMTP: (u16, u16) = (465, 587);

/// Type `port` digit by digit, as the field hears it.
fn typed(server: &mut ServerFields, port: &str, ports: (u16, u16)) {
    server.port.clear();
    server.port_typed(ports);
    for digit in port.chars() {
        server.port.push(digit);
        server.port_typed(ports);
    }
}

#[test]
fn a_usual_port_chooses_the_encryption_that_goes_with_it() {
    for (port, ports, from, to) in [
        ("993", IMAP, Security::StartTls, Security::Tls),
        ("143", IMAP, Security::Tls, Security::StartTls),
        ("465", SMTP, Security::StartTls, Security::Tls),
        ("587", SMTP, Security::Tls, Security::StartTls),
        // Another port, or the other kind of server's, says nothing.
        ("2525", SMTP, Security::StartTls, Security::StartTls),
        ("465", IMAP, Security::StartTls, Security::StartTls),
        // A server on this computer that isn't encrypted stays so until the owner says otherwise.
        ("143", IMAP, Security::None, Security::None),
    ] {
        let mut server = ServerFields { security: from, ..Default::default() };
        typed(&mut server, port, ports);
        assert_eq!(server.security, to, "{port} {from:?}");
    }
}

#[test]
fn a_longer_port_that_begins_like_one_gives_the_choice_back() {
    let mut server = ServerFields { security: Security::Tls, ..Default::default() };
    typed(&mut server, "1430", IMAP);
    assert_eq!(server.security, Security::Tls);
    let mut server = ServerFields { security: Security::StartTls, ..Default::default() };
    typed(&mut server, "46500", SMTP);
    assert_eq!(server.security, Security::StartTls);
}

#[test]
fn what_the_owner_chooses_after_the_port_stands() {
    let mut server = ServerFields { security: Security::Tls, ..Default::default() };
    typed(&mut server, "143", IMAP);
    server.encryption_chosen(Security::Tls);
    assert_eq!(server.security, Security::Tls);
    // Going on to another port doesn't bring back what was there before the choice.
    server.port = "1431".into();
    server.port_typed(IMAP);
    assert_eq!(server.security, Security::Tls);
}
