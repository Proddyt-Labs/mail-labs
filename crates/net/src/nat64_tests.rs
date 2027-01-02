// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! NAT64 prefixes learnt from the addresses of `ipv4only.arpa` (RFC 7050), and the IPv4 address
//! an IPv6 one carries under each (RFC 6052 §2.2).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use proptest::prelude::*;

use crate::nat64::{Prefix, prefixes, reaches_inside};
use crate::pictures::is_public;

/// Every prefix length RFC 6052 allows.
pub(crate) const LENGTHS: [u8; 6] = [32, 40, 48, 56, 64, 96];

/// `v4` written under the first `len` bits of `prefix` as RFC 6052 §2.2 lays it out: straight
/// after the prefix, bits 64 to 71 skipped, the rest zero.
pub(crate) fn embed(prefix: Ipv6Addr, len: u8, v4: Ipv4Addr) -> Ipv6Addr {
    let mut octets = [0u8; 16];
    let whole = usize::from(len / 8);
    octets[..whole].copy_from_slice(&prefix.octets()[..whole]);
    let mut at = whole;
    for byte in v4.octets() {
        if at == 8 {
            at += 1;
        }
        octets[at] = byte;
        at += 1;
    }
    Ipv6Addr::from(octets)
}

/// What a DNS64 resolver under `prefix`/`len` answers for `ipv4only.arpa`.
pub(crate) fn ipv4only_arpa(prefix: Ipv6Addr, len: u8) -> Vec<SocketAddr> {
    [[192, 0, 0, 170], [192, 0, 0, 171]].into_iter().map(|v4| SocketAddr::new(IpAddr::V6(embed(prefix, len, v4.into())), 0)).collect()
}

/// What `ipv4only.arpa` answers on a network without NAT64: its own two IPv4 addresses.
pub(crate) fn no_nat64() -> Vec<SocketAddr> {
    [170, 171].map(|last| SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 0, last)), 0)).to_vec()
}

fn v6(text: &str) -> Ipv6Addr {
    text.parse().unwrap()
}

fn found(addresses: &[Ipv6Addr]) -> Vec<SocketAddr> {
    addresses.iter().map(|address| SocketAddr::new(IpAddr::V6(*address), 0)).collect()
}

/// A network-specific prefix: `3000::/4` is inside `2000::/3`, so taken for public like any prefix
/// handed out, but nobody's.
fn nsp() -> Ipv6Addr {
    v6("3000:db8:122:344:5566::")
}

#[test]
fn the_examples_of_rfc_6052_read_back() {
    // RFC 6052 §2.4: 192.0.2.33 under a prefix of each length.
    let example = Ipv4Addr::new(192, 0, 2, 33);
    for (prefix, len, address) in [
        ("2001:db8::", 32, "2001:db8:c000:221::"),
        ("2001:db8:100::", 40, "2001:db8:1c0:2:21::"),
        ("2001:db8:122::", 48, "2001:db8:122:c000:2:2100::"),
        ("2001:db8:122:300::", 56, "2001:db8:122:3c0:0:221::"),
        ("2001:db8:122:344::", 64, "2001:db8:122:344:c0:2:2100:0"),
        ("2001:db8:122:344::", 96, "2001:db8:122:344::c000:221"),
    ] {
        assert_eq!(embed(v6(prefix), len, example), v6(address), "/{len}");
        let prefix = Prefix::new(v6(prefix), len).unwrap();
        assert_eq!(prefix.carried(v6(address)), Some(example), "/{len}");
        // An address that is not under the prefix carries nothing through it.
        assert_eq!(prefix.carried(v6("2a00:1450::c000:221")), None, "/{len}");
    }
    // Only the lengths RFC 6052 allows.
    for len in [0, 8, 33, 72, 128, 255] {
        assert_eq!(Prefix::new(v6("2001:db8::"), len), None, "/{len}");
    }
}

#[test]
fn the_prefixes_are_read_from_the_addresses_of_ipv4only_arpa() {
    for len in LENGTHS {
        let learnt = prefixes(&ipv4only_arpa(nsp(), len));
        assert_eq!(learnt, vec![Prefix::new(nsp(), len).unwrap()], "/{len}");
        for inside in ["10.0.0.1", "127.0.0.1", "169.254.169.254", "172.16.0.1", "192.168.1.1", "100.64.0.1", "0.0.0.0", "255.255.255.255"] {
            let under = embed(nsp(), len, inside.parse().unwrap());
            assert!(reaches_inside(&learnt, IpAddr::V6(under)), "/{len} {inside} as {under}");
        }
        for outside in ["8.8.8.8", "93.184.216.34", "1.1.1.1"] {
            let under = embed(nsp(), len, outside.parse().unwrap());
            assert!(!reaches_inside(&learnt, IpAddr::V6(under)), "/{len} {outside} as {under}");
        }
        // An address that is not under the prefix is not judged by it, nor is an IPv4 address.
        assert!(!reaches_inside(&learnt, "2a00:1450::a00:1".parse().unwrap()), "/{len}");
        assert!(!reaches_inside(&learnt, "10.0.0.1".parse().unwrap()), "/{len}");
    }
}

#[test]
fn a_network_without_nat64_has_no_prefixes() {
    let v4 = |text: &str| SocketAddr::new(text.parse().unwrap(), 0);
    // `ipv4only.arpa` as it is: its two IPv4 addresses.
    assert_eq!(prefixes(&[v4("192.0.0.170"), v4("192.0.0.171")]), vec![]);
    assert_eq!(prefixes(&[]), vec![]);
    // An IPv4 answer written as an IPv6 address is not a translator's.
    assert_eq!(prefixes(&found(&[v6("::ffff:192.0.0.170"), v6("::ffff:192.0.0.171")])), vec![]);
    // An IPv6 address that carries neither of the two says nothing.
    assert_eq!(prefixes(&found(&[v6("2a00:1450::1"), v6("3000:db8::c000:ac")])), vec![]);
    assert!(!reaches_inside(&[], "3000:db8::a00:1".parse().unwrap()));
}

#[test]
fn a_long_answer_gives_a_few_prefixes() {
    let answer: Vec<Ipv6Addr> = (0..64u16).map(|n| embed(Ipv6Addr::new(0x3000, n, 0, 0, 0, 0, 0, 0), 96, Ipv4Addr::new(192, 0, 0, 170))).collect();
    assert_eq!(prefixes(&found(&answer)).len(), 8);
    // The same prefix twice is kept once.
    assert_eq!(prefixes(&[ipv4only_arpa(nsp(), 96), ipv4only_arpa(nsp(), 96)].concat()).len(), 1);
}

proptest! {
    #[test]
    fn any_answer_is_read_without_harm(answer in prop::collection::vec(any::<[u8; 16]>(), 0..32), probe in any::<[u8; 16]>()) {
        let answer: Vec<Ipv6Addr> = answer.into_iter().map(Ipv6Addr::from).collect();
        let learnt = prefixes(&found(&answer));
        prop_assert!(learnt.len() <= 8);
        let _ = reaches_inside(&learnt, IpAddr::V6(Ipv6Addr::from(probe)));
    }

    #[test]
    fn under_a_learnt_prefix_an_address_that_is_not_public_is_always_refused(
        prefix in any::<[u8; 16]>(),
        which in 0usize..LENGTHS.len(),
        v4 in any::<[u8; 4]>(),
    ) {
        let (prefix, len, v4) = (Ipv6Addr::from(prefix), LENGTHS[which], Ipv4Addr::from(v4));
        let answer = ipv4only_arpa(prefix, len);
        prop_assume!(answer.iter().all(|address| matches!(address.ip(), IpAddr::V6(v6) if v6.to_ipv4_mapped().is_none())));
        let learnt = prefixes(&answer);
        let exact = Prefix::new(prefix, len).unwrap();
        prop_assert!(learnt.contains(&exact));
        let under = embed(prefix, len, v4);
        prop_assert_eq!(exact.carried(under), Some(v4));
        if !is_public(IpAddr::V4(v4)) {
            prop_assert!(reaches_inside(&learnt, IpAddr::V6(under)));
        }
    }
}
