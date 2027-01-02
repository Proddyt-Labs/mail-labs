// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use super::proof::*;
use std::net::SocketAddr;

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

/// A connection's two ends: the bridge's, then the app's.
fn ends() -> (SocketAddr, SocketAddr) {
    (addr("127.0.0.1:50123"), addr("127.0.0.1:7991"))
}

#[test]
fn a_proof_needs_the_key_and_the_nonce() {
    let nonce = new_nonce().unwrap();
    assert_eq!(nonce.len(), 64);
    assert!(valid_nonce(&nonce));
    assert_ne!(nonce, new_nonce().unwrap());
    let (b, a) = ends();
    let p = proof("secret", &nonce, b, a);
    assert!(proof_ok("secret", &nonce, b, a, &p));
    assert!(!proof_ok("other", &nonce, b, a, &p));
    assert!(!proof_ok("secret", &new_nonce().unwrap(), b, a, &p));
    assert!(!proof_ok("", &nonce, b, a, &proof("", &nonce, b, a)), "an empty key proves nothing");
}

/// A proof names the connection it was made on: one the app made for a
/// relay's own connection proves nothing on the bridge's, whichever end differs, and the two ends
/// are not interchangeable (the direction is part of it).
#[test]
fn a_proof_is_bound_to_its_connection_and_direction() {
    let nonce = new_nonce().unwrap();
    let (b, a) = ends();
    let p = proof("secret", &nonce, b, a);
    for (bridge, app) in [
        // The relay's onward connection: another source port.
        (addr("127.0.0.1:50124"), a),
        // The bridge reached the relay on [::1] or another 127/8 address.
        (addr("[::1]:50123"), addr("[::1]:7991")),
        (b, addr("127.0.0.2:7991")),
        (b, addr("[::1]:7991")),
        // The ends swapped.
        (a, b),
    ] {
        assert!(!proof_ok("secret", &nonce, bridge, app, &p), "{bridge} {app}");
    }
    // An IPv4 address mapped into IPv6 is the same address, at either end.
    assert!(proof_ok("secret", &nonce, addr("[::ffff:127.0.0.1]:50123"), addr("[::ffff:127.0.0.1]:7991"), &p));
    // The proof of the release before, over the label and the nonce alone, is no proof.
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, b"secret");
    let v1: String = ring::hmac::sign(&k, format!("mailcraft-control-v1 {nonce}").as_bytes()).as_ref().iter().map(|x| format!("{x:02x}")).collect();
    assert!(!proof_ok("secret", &nonce, b, a, &v1));
}

#[test]
fn junk_is_no_proof_and_no_nonce() {
    let nonce = "ab".repeat(32);
    let (b, a) = ends();
    for given in ["", "zz", "abc", "é", &"00".repeat(32), &"ff".repeat(33)] {
        assert!(!proof_ok("secret", &nonce, b, a, given), "{given}");
    }
    for n in ["", "abc", "zz".repeat(20).as_str(), &"a".repeat(129), "é".repeat(20).as_str()] {
        assert!(!valid_nonce(n), "{n}");
    }
}
