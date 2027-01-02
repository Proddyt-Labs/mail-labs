// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reading what a WebP says of itself; what its decoder then takes is measured in `decode_tests.rs`.

use proptest::prelude::*;

use super::*;

const ROOM: u64 = 64 << 20;

#[test]
fn the_nearest_pixels_come_in_the_order_of_the_specification() {
    let near = nearest();
    assert_eq!(near.len(), 120);
    assert_eq!(near[..12], [(0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2), (2, 1), (-2, 1), (2, 2), (-2, 2)]);
    assert_eq!(near[109..], [(-7, 5), (8, 4), (6, 7), (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7)]);
}

#[test]
fn a_code_is_a_whole_one() {
    assert!(Code::of(&[1, 1]).is_some() && Code::of(&[0, 9, 0]).is_some());
    for odd in [&[][..], &[0, 0], &[1, 2], &[1, 1, 1], &[15; 3]] {
        assert!(Code::of(odd).is_none(), "{odd:?}");
    }
    // The codes 0, 10 and 11, by length and then by symbol.
    let code = Code::of(&[2, 1, 2]).unwrap();
    let mut bits = Bits { bytes: &[0b1_1010], at: 0 };
    assert_eq!([(); 3].map(|()| code.next(&mut bits)), [Some(1), Some(0), Some(2)]);
}

fn file(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let size = (data.len() as u32).to_le_bytes();
    [b"RIFF\0\0\0\0WEBP", &name[..], &size, data].concat()
}

proptest! {
    /// Arbitrary bytes, and an honest picture with some of its bytes changed: read or refused, and
    /// never charged more than there is.
    #[test]
    fn arbitrary_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..400), name in 0..4usize, side in 1..20_000u32, alpha: bool) {
        let data = match name {
            0 => bytes.clone(),
            1 => file(b"VP8 ", &bytes),
            2 => file(b"VP8X", &[&[bytes.first().copied().unwrap_or(0), 0, 0, 0, 0, 0, 0, 0, 0, 0], &bytes[..]].concat()),
            _ => file(b"VP8L", &bytes),
        };
        let mut rounds = ALL_ROUNDS;
        prop_assert!(beside(&data, [side, side], alpha, ROOM, &mut rounds).is_none_or(|taken| taken <= ROOM));
        prop_assert!(rounds >= ALL_ROUNDS - MAX_ROUNDS);
        for headed in [false, true] {
            let taken = tables_of(Bits { bytes: &bytes, at: 0 }, [64, 64], headed, ROOM, &mut { ALL_ROUNDS });
            prop_assert!(taken.is_none_or(|taken| taken <= ROOM));
        }
    }

    #[test]
    fn a_changed_picture_never_panics(changes in prop::collection::vec((0..400usize, any::<u8>()), 0..6), cut in 0..400usize) {
        let samples: Vec<u8> = (0..64 * 64 * 3u32).map(|i| ((i * i) >> 5) as u8).collect();
        let mut webp = Vec::new();
        image::ImageEncoder::write_image(image::codecs::webp::WebPEncoder::new_lossless(&mut webp), &samples, 64, 64, image::ExtendedColorType::Rgb8).unwrap();
        let charged = |webp: &[u8]| beside(webp, [64, 64], false, ROOM, &mut { ALL_ROUNDS });
        prop_assert!(charged(&webp).is_some());
        for (at, byte) in changes {
            if let Some(b) = webp.get_mut(at) { *b = byte }
        }
        webp.truncate(webp.len().saturating_sub(cut));
        prop_assert!(charged(&webp).is_none_or(|taken| taken <= ROOM));
    }
}
