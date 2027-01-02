// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A picture put in a signature is made smaller only when what it decodes to is within the cap: a
//! tiny GIF that declares a vast screen is refused before a frame is drawn.

use std::time::{Duration, Instant};

use image::ImageEncoder as _;
use mailcraft_model::signature::MAX_WIDTH;

use super::shrink;

/// A GIF89a with a `side` × `side` screen and one frame of 1 × 1 pixel.
fn vast_gif(side: u16) -> Vec<u8> {
    let [lo, hi] = side.to_le_bytes();
    let mut g = b"GIF89a".to_vec();
    g.extend_from_slice(&[lo, hi, lo, hi, 0x80, 0, 0, 0, 0, 0, 255, 255, 255]);
    g.extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
    g
}

#[test]
fn a_tiny_gif_declaring_a_vast_screen_is_refused_without_being_decoded() {
    let started = Instant::now();
    assert!(shrink(&vast_gif(16_384)).is_none());
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn a_large_picture_is_still_made_smaller() {
    let (w, h) = (3000, 40);
    let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i % 251) as u8).collect();
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png).write_image(&rgb, w, h, image::ExtendedColorType::Rgb8).unwrap();
    let (_, width, _) = shrink(&png).unwrap();
    assert_eq!(width, u32::from(MAX_WIDTH));
}

#[test]
fn a_frame_beside_its_screen_gets_only_what_is_left_of_the_budget() {
    // An 8192 × 8192 screen takes all of it; the 8191 × 8191 frame one pixel in would take a
    // second 256 MiB buffer of its own.
    let mut gif = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut gif, 8192, 8192, &[0, 0, 0, 255, 255, 255]).unwrap();
        let frame = gif::Frame { left: 1, width: 8191, height: 8191, buffer: vec![0u8; 8191 * 8191].into(), ..gif::Frame::default() };
        enc.write_frame(&frame).unwrap();
    }
    assert!(shrink(&gif).is_none());
}
