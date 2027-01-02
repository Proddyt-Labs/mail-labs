// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The app proves it holds the control key before the MCP bridge sends the key (or any request):
//! the bridge sends a random nonce (`auth.challenge`), the app answers HMAC-SHA256 keyed with the
//! control key over the nonce and both ends of the TCP connection the challenge came on. A program
//! that only listens on the port, and has not read the key file, cannot answer; nor can one that
//! passes the challenge on to the app over a connection of its own, since the app's answer then
//! names that other connection. See `docs/control-protocol.md`, Keys.

use std::net::SocketAddr;

/// What the HMAC covers starts with this label: the version, and the direction (the app proves
/// itself to the bridge), so a proof made for one purpose is never taken for another.
const LABEL: &str = "mailcraft-control-v2 app-to-bridge";

/// The shortest and longest nonce (hex digits) the app answers: the bridge sends 64.
const NONCE_LEN: std::ops::RangeInclusive<usize> = 16..=128;

/// A new nonce: 32 random bytes from the operating system, as hex. `None` without them (and in
/// the browser, where nothing bridges to the app: this module only has to build there).
#[cfg(not(target_arch = "wasm32"))]
pub fn new_nonce() -> Option<String> {
    let mut b = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).ok()?;
    Some(hex(&b))
}

#[cfg(target_arch = "wasm32")]
pub fn new_nonce() -> Option<String> {
    None
}

/// Whether `nonce` is one the app answers: hex digits only, of a bounded length.
pub fn valid_nonce(nonce: &str) -> bool {
    NONCE_LEN.contains(&nonce.len()) && nonce.bytes().all(|c| c.is_ascii_hexdigit())
}

/// The proof of holding `key` for `nonce`, on the connection between `bridge` and `app`, as hex.
/// The app makes it with its connection's peer address as `bridge` and its local address as
/// `app`; the bridge checks it with its own local address as `bridge` and its peer as `app`.
#[cfg(not(target_arch = "wasm32"))]
pub fn proof(key: &str, nonce: &str, bridge: SocketAddr, app: SocketAddr) -> String {
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
    hex(ring::hmac::sign(&k, message(nonce, bridge, app).as_bytes()).as_ref())
}

/// Whether `given` (hex) is the proof of holding `key` for `nonce` on the connection between
/// `bridge` and `app`; compared in constant time. An empty key proves nothing, and a proof made
/// for another connection (a program that passed the challenge on to the app) proves nothing.
#[cfg(not(target_arch = "wasm32"))]
pub fn proof_ok(key: &str, nonce: &str, bridge: SocketAddr, app: SocketAddr, given: &str) -> bool {
    if key.is_empty() {
        return false;
    }
    let Some(tag) = unhex(given) else { return false };
    let k = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, key.as_bytes());
    ring::hmac::verify(&k, message(nonce, bridge, app).as_bytes(), &tag).is_ok()
}

#[cfg(target_arch = "wasm32")]
pub fn proof(_key: &str, _nonce: &str, _bridge: SocketAddr, _app: SocketAddr) -> String {
    String::new()
}

/// In the browser nothing is proved: never true.
#[cfg(target_arch = "wasm32")]
pub fn proof_ok(_key: &str, _nonce: &str, _bridge: SocketAddr, _app: SocketAddr, _given: &str) -> bool {
    false
}

/// `<label> <nonce> <bridge> <app>`, each address as `ip:port` (`[ip]:port` for IPv6), an IPv4
/// address mapped into IPv6 written as IPv4, so both ends write the same text for one connection.
#[cfg(not(target_arch = "wasm32"))]
fn message(nonce: &str, bridge: SocketAddr, app: SocketAddr) -> String {
    format!("{LABEL} {nonce} {} {}", canonical(bridge), canonical(app))
}

#[cfg(not(target_arch = "wasm32"))]
fn canonical(a: SocketAddr) -> SocketAddr {
    SocketAddr::new(a.ip().to_canonical(), a.port())
}

#[cfg(not(target_arch = "wasm32"))]
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|d| u8::from_str_radix(d, 16).ok())).collect()
}
