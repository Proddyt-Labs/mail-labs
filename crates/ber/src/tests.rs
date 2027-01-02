// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! BER written again as DER: hostile input is bounded.

use super::*;

thread_local! {
    /// How many element headers have been read on this thread: what reading costs, counted.
    pub(super) static HEADERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `to_der` of `bytes`, and how many element headers it read.
fn to_der_counted(bytes: &[u8]) -> (Option<Vec<u8>>, usize) {
    HEADERS.with(|n| n.set(0));
    let der = to_der(bytes);
    (der, HEADERS.with(std::cell::Cell::get))
}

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

/// A definite-length SEQUENCE of `content`.
fn seq(content: &[u8]) -> Vec<u8> {
    let mut v = vec![0x30];
    put_length(&mut v, content.len());
    v.extend_from_slice(content);
    v
}

/// `inner` in `levels` definite-length SEQUENCEs.
fn nested(levels: usize, inner: &[u8]) -> Vec<u8> {
    (0..levels).fold(inner.to_vec(), |v, _| seq(&v))
}

/// Each element is read once, however deep the BER in a DER-shaped one is (#2414): a DER-shaped
/// SEQUENCE of millions of NULLs, under the deepest nesting allowed, beside one indefinite element
/// is not read again for each level above it, and is kept byte for byte.
#[test]
fn a_der_shaped_part_is_read_once_however_deep() {
    const NULLS: usize = 1_000_000;
    let nulls = seq(&[0x05, 0x00].repeat(NULLS));
    let levels = MAX_DEPTH - 2;
    let bytes = nested(levels, &[nulls.as_slice(), &[0x30, 0x80, 0x05, 0x00, 0x00, 0x00]].concat());
    let (der, headers) = to_der_counted(&bytes);
    assert_eq!(der, Some(nested(levels, &[nulls.as_slice(), &[0x30, 0x02, 0x05, 0x00]].concat())));
    // (Once to see whether it is all DER already, once to measure, and the ones to write.)
    assert!(headers < 3 * NULLS, "{headers} headers read");

    // Millions of NULLs beside an OCTET STRING in pieces: too many elements to change, refused
    // without being read once for each level.
    let mut inner = [0x05, 0x00].repeat(NULLS);
    inner.extend_from_slice(&[0x24, 0x80, 0x04, 0x01, b'a', 0x00, 0x00]);
    let (der, headers) = to_der_counted(&nested(levels, &seq(&inner)));
    assert_eq!(der, None);
    assert!(headers < 3 * NULLS, "{headers} headers read");
}

/// What is DER-shaped keeps the lengths it was written with, a long form included, wherever it
/// stands in BER.
#[test]
fn der_shaped_parts_keep_their_lengths_beside_ber() {
    let long = [0x04, 0x81, 0x01, b'x'];
    let bytes = [&[0x30, 0x80][..], &seq(&long), &[0x24, 0x80, 0x04, 0x01, b'y', 0x00, 0x00], &long, &[0x00, 0x00]].concat();
    let want = seq(&[&seq(&long)[..], &[0x04, 0x01, b'y'], &long].concat());
    assert_eq!(to_der(&bytes), Some(want));
}
