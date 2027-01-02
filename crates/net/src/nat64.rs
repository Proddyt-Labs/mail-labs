// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The NAT64 prefixes of the network this machine is on, and the IPv4 address an IPv6 one stands
//! for under one of them.
//!
//! On an IPv6-only network a translator (NAT64, RFC 6146) reaches IPv4 hosts for this machine:
//! their address is written inside an IPv6 one, under a prefix (RFC 6052 §2.2), and a DNS64
//! resolver (RFC 6147) hands such addresses out for names that have only IPv4 ones. The
//! well-known prefix `64:ff9b::/96` is judged by [`crate::pictures::is_public`] on its own. A
//! network may use a prefix of its own instead, taken from its own public addresses, and may
//! write private IPv4 addresses under it too (RFC 6052 §3.1): `<prefix>::a00:1` reads as a public
//! IPv6 address, and reaches `10.0.0.1` on the translator's side.
//!
//! So a connection that may only reach the public internet learns the network's prefixes as RFC
//! 7050 says: `ipv4only.arpa` has only the IPv4 addresses `192.0.0.170` and `192.0.0.171`, so
//! the IPv6 addresses this machine is given for it are made under the network's prefixes, and
//! where one of the two stands in them tells the prefix and its length. An address under one of
//! them is then judged by the IPv4 address it carries too.
//!
//! What is learnt here can only refuse more: a prefix never makes an address count as public that
//! would not otherwise. A position that could be read more than one way is read every way. A
//! network without NAT64 answers with the name's IPv4 addresses alone, and nothing is learnt. No
//! answer at all tells nothing either way, and then the callers connect to no IPv6 address, only
//! to the IPv4 ones the host has. (What is left: the system gives the answers about IPv4 and IPv6
//! addresses together and doesn't say when it lost one of them, so a network with NAT64 whose IPv6
//! answer alone went missing reads as one without.)
//!
//! The name is asked again for each connection that needs it (the system's resolver keeps the
//! answer for as long as it may), so a machine that moves to another network is not judged by the
//! last one's prefixes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The name whose IPv6 addresses tell the prefixes (RFC 7050 §2).
pub(crate) const DISCOVERY_NAME: &str = "ipv4only.arpa";
/// Its two IPv4 addresses (RFC 7050 §2.2).
const WELL_KNOWN_V4: [[u8; 4]; 2] = [[192, 0, 0, 170], [192, 0, 0, 171]];
/// Most prefixes kept from one answer.
const MAX_PREFIXES: usize = 8;
/// The prefix lengths RFC 6052 §2.2 allows, each with the bytes of an address where the four of
/// the IPv4 address stand: byte 8 (bits 64 to 71) is always skipped.
const LAYOUTS: [(u8, [usize; 4]); 6] =
    [(32, [4, 5, 6, 7]), (40, [5, 6, 7, 9]), (48, [6, 7, 9, 10]), (56, [7, 9, 10, 11]), (64, [9, 10, 11, 12]), (96, [12, 13, 14, 15])];

/// A NAT64 prefix: the first `len` bits of `bits` (the rest are zero), and where the IPv4 address
/// stands under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Prefix {
    bits: [u8; 16],
    len: u8,
    at: [usize; 4],
}

impl Prefix {
    /// The prefix of `len` bits that `address` starts with; `None` for a length RFC 6052 doesn't
    /// allow.
    pub(crate) fn new(address: Ipv6Addr, len: u8) -> Option<Prefix> {
        let (_, at) = LAYOUTS.into_iter().find(|(allowed, _)| *allowed == len)?;
        Some(Prefix { bits: masked(address.octets(), len), len, at })
    }

    /// The IPv4 address `address` carries, when it is under this prefix.
    pub(crate) fn carried(&self, address: Ipv6Addr) -> Option<Ipv4Addr> {
        let octets = address.octets();
        (masked(octets, self.len) == self.bits).then(|| v4_at(&octets, self.at))
    }
}

/// `octets` with every bit after the first `len` set to zero (each allowed length is whole bytes).
fn masked(mut octets: [u8; 16], len: u8) -> [u8; 16] {
    for byte in octets.iter_mut().skip(usize::from(len / 8)) {
        *byte = 0;
    }
    octets
}

/// The IPv4 address whose four bytes stand at `at` in `octets`.
fn v4_at(octets: &[u8; 16], at: [usize; 4]) -> Ipv4Addr {
    let byte = |i: usize| octets.get(i).copied().unwrap_or(0);
    let [a, b, c, d] = at;
    Ipv4Addr::new(byte(a), byte(b), byte(c), byte(d))
}

/// The prefixes that the addresses found for [`DISCOVERY_NAME`] were made under; none on a network
/// without NAT64, where the name has only its IPv4 addresses.
pub(crate) fn prefixes(found: &[SocketAddr]) -> Vec<Prefix> {
    let mut out = Vec::new();
    for address in found {
        let IpAddr::V6(v6) = address.ip() else { continue };
        if v6.to_ipv4_mapped().is_some() {
            // An IPv4 answer in IPv6 clothes, not one a translator made.
            continue;
        }
        let octets = v6.octets();
        for (len, at) in LAYOUTS {
            if !WELL_KNOWN_V4.contains(&v4_at(&octets, at).octets()) {
                continue;
            }
            if let Some(prefix) = Prefix::new(v6, len)
                && !out.contains(&prefix)
                && out.len() < MAX_PREFIXES
            {
                out.push(prefix);
            }
        }
    }
    out
}

/// Whether `ip` is under one of `prefixes` and stands for an IPv4 address that is not on the
/// public internet ([`crate::pictures::is_public`]).
pub(crate) fn reaches_inside(prefixes: &[Prefix], ip: IpAddr) -> bool {
    let IpAddr::V6(v6) = ip else { return false };
    prefixes.iter().filter_map(|prefix| prefix.carried(v6)).any(|v4| !crate::pictures::is_public(IpAddr::V4(v4)))
}
