// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! BER written again as DER: hostile input is bounded.

use super::*;

/// An indefinite-length OCTET STRING in `n` empty pieces.
fn pieces(n: usize) -> Vec<u8> {
    let mut v = vec![0x24, 0x80];
    for _ in 0..n {
        v.extend_from_slice(&[0x04, 0x00]);
    }
    v.extend_from_slice(&[0, 0]);
    v
}

#[test]
fn a_value_in_a_few_pieces_is_written_as_one() {
    let mut v = vec![0x24, 0x80, 0x04, 0x02, b'a', b'b', 0x04, 0x01, b'c', 0, 0];
    assert_eq!(to_der(&v).as_deref(), Some(&[0x04, 0x03, b'a', b'b', b'c'][..]));
    v.truncate(9);
    assert_eq!(to_der(&v), None);
}

#[test]
fn millions_of_tiny_elements_are_refused_rather_than_remembered() {
    // As many as a value of its size may have.
    assert!(to_der(&pieces(max_elements(4 << 10) - 2)).is_some());
    assert_eq!(to_der(&pieces(max_elements(4 << 10) + 1)), None);
    // 2 MB of two-byte pieces: refused, a few thousand remembered at most.
    assert_eq!(to_der(&pieces(1 << 20)), None);
    assert_eq!(to_der(&pieces(20_000_000)), None);
    // A long value in pieces of a kilobyte is read whole.
    let mut v = vec![0x24, 0x80];
    for _ in 0..20_000 {
        v.extend_from_slice(&[0x04, 0x82, 0x04, 0x00]);
        v.extend_from_slice(&[7u8; 1024]);
    }
    v.extend_from_slice(&[0, 0]);
    assert_eq!(to_der(&v).map(|d| d.len()), Some(6 + 20_000 * 1024));
}
