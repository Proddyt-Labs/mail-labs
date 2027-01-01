// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A port that goes with the other way of encryption is told in the error, and nothing else changes.

use std::io::Write;
use std::time::Duration;

use mailcraft_model::{Security, Server};
use mailcraft_proto::ProtoError;

use super::*;
use crate::transport::{Patience, Service};

fn server(port: u16, security: Security) -> Server {
    Server { host: "127.0.0.1".into(), port, security }
}

#[test]
fn only_the_usual_port_of_the_other_way_is_a_mismatch() {
    let of = |port, security, service| Mismatch::of(&server(port, security), service);
    assert_eq!(of(993, Security::StartTls, Service::Imap), Some(Mismatch::WantsTls(993)));
    assert_eq!(of(465, Security::StartTls, Service::Smtp), Some(Mismatch::WantsTls(465)));
    assert_eq!(of(143, Security::Tls, Service::Imap), Some(Mismatch::WantsStartTls(143)));
    assert_eq!(of(587, Security::Tls, Service::Smtp), Some(Mismatch::WantsStartTls(587)));
    for (port, security, service) in [
        (993, Security::Tls, Service::Imap),
        (143, Security::StartTls, Service::Imap),
        (0, Security::StartTls, Service::Imap),
        (0, Security::Tls, Service::Smtp),
        (2525, Security::Tls, Service::Smtp),
        (1143, Security::StartTls, Service::Imap),
        (587, Security::Tls, Service::Http),
    ] {
        assert_eq!(of(port, security, service), None, "{port} {security:?} {service:?}");
    }
}

#[test]
fn a_connection_that_never_greets_says_what_to_choose() {
    let silent = || ProtoError::Io("the server took too long".into());
    let said = no_greeting(&server(993, Security::StartTls), Service::Imap, silent());
    assert_eq!(said.to_string(), "connection problem: the server took too long. Port 993 takes TLS, not STARTTLS: choose TLS");
    let said = no_greeting(&server(465, Security::StartTls), Service::Smtp, silent());
    assert!(said.to_string().ends_with("Port 465 takes TLS, not STARTTLS: choose TLS"), "{said}");
    // The right port, a server that answered, and a run called off are told as ever.
    assert_eq!(no_greeting(&server(143, Security::StartTls), Service::Imap, silent()), NetError::Proto(silent()));
    for e in [ProtoError::Rejected("busy".into()), ProtoError::Protocol("odd".into()), ProtoError::Io(STOPPED.into())] {
        assert_eq!(no_greeting(&server(993, Security::StartTls), Service::Imap, e.clone()), NetError::Proto(e));
    }
}

/// A server on this machine that greets in the clear at once, as one on port 143 or 587 does, or
/// says nothing.
fn plain_server(greets: bool) -> std::net::TcpStream {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut peer, _)) = listener.accept() {
            if greets {
                let _ = peer.write_all(b"* OK IMAP4rev1 ready\r\n");
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    std::net::TcpStream::connect(at).unwrap()
}

#[test]
fn a_handshake_a_plain_server_cant_make_out_says_what_to_choose() {
    for greets in [true, false] {
        let shake = |mismatch| {
            let error =
                transport::secure_expecting(plain_server(greets), "127.0.0.1", None, Duration::from_millis(300), None, mismatch).err().unwrap();
            assert!(matches!(error, NetError::Tls { .. }), "{error}");
            error.to_string()
        };
        assert!(shake(Some(Mismatch::WantsStartTls(143))).ends_with("Port 143 takes STARTTLS, not TLS: choose STARTTLS"));
        assert!(!shake(None).contains("choose"));
    }
}

/// An IMAP server that refuses in its greeting did greet: its words are all that is said.
#[test]
fn a_greeting_that_refuses_is_told_as_before() {
    for greeting in ["* NO temporarily unavailable\r\n", "* BAD go away\r\n", "* BYE too many\r\n"] {
        let stream = std::io::Cursor::new(greeting.as_bytes().to_vec());
        let error = mailcraft_proto::imap::Imap::connect(stream).err().unwrap();
        let said = no_greeting(&server(993, Security::StartTls), Service::Imap, error.clone());
        assert_eq!(said, NetError::Proto(error), "{greeting}");
    }
}

/// A server that answers in TLS and goes no further, by silence or by closing.
fn half_a_handshake(closes: bool) -> std::net::TcpStream {
    let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(signing_key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.der().clone()], key.into())
        .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        let mut tls = rustls::ServerConnection::new(std::sync::Arc::new(config)).unwrap();
        while !tls.wants_write() {
            tls.read_tls(&mut peer).unwrap();
            tls.process_new_packets().unwrap();
        }
        let mut answer = Vec::new();
        tls.write_tls(&mut answer).unwrap();
        // (Its first record alone: the hello.)
        let hello = 5 + usize::from(u16::from_be_bytes([answer[3], answer[4]]));
        peer.write_all(&answer[..hello]).unwrap();
        if !closes {
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    std::net::TcpStream::connect(at).unwrap()
}

#[test]
fn a_server_that_answered_in_tls_is_not_taken_for_one_that_begins_in_the_clear() {
    for closes in [false, true] {
        let shaken = transport::secure_expecting(
            half_a_handshake(closes),
            "127.0.0.1",
            None,
            Duration::from_millis(500),
            None,
            Some(Mismatch::WantsStartTls(143)),
        );
        let error = shaken.err().unwrap().to_string();
        let why = if closes { "closed the connection" } else { "took too long" };
        assert!(error.contains(why) && !error.contains("choose"), "{error}");
    }
}

/// A port of the usual ones refused at the door is not a matter of encryption.
#[test]
fn a_refused_connection_is_told_as_before() {
    let (port, _held) = crate::fake::refusing_port();
    let error = transport::open(&server(port, Security::Tls), Service::Imap, &Patience::default()).err().unwrap();
    assert!(!error.to_string().contains("choose"), "{error}");
}
