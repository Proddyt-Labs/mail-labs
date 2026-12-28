// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;

/// A GIF 2000 pixels wide (wide enough to be made smaller) whose only frame says it is
/// `side` x `side`.
fn gif_with_a_frame_of(side: u16) -> Vec<u8> {
    let mut v = b"GIF89a".to_vec();
    v.extend(2000u16.to_le_bytes());
    v.extend(1u16.to_le_bytes());
    // (A table of two colours.)
    v.extend([0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    v.push(0x2c);
    v.extend([0; 4]);
    v.extend(side.to_le_bytes());
    v.extend(side.to_le_bytes());
    v.extend([0, 2, 2, 0x4c, 0x01, 0, 0x3b]);
    v
}

/// 9000 x 9000 takes 324 MB, over the limit but little enough that a build without the limit
/// fails this test and not the machine; 65535 x 65535 would take 17 GB.
#[test]
fn a_gif_frame_larger_than_the_limit_is_refused_before_room_is_made_for_it() {
    let bytes = gif_with_a_frame_of(9000);
    let first = gif_frames(&bytes).unwrap().next().unwrap();
    assert!(matches!(first, Err(image::ImageError::Limits(_))), "{:?}", first.err());
    // It is left as it is, for the caps to judge.
    assert_eq!(fit(bytes.clone()), (bytes, None));
}

#[test]
fn a_gif_frame_within_the_limit_is_not_refused_for_its_size() {
    let first = gif_frames(&gif_with_a_frame_of(1)).unwrap().next().unwrap();
    assert!(!matches!(first, Err(image::ImageError::Limits(_))), "{:?}", first.err());
}
