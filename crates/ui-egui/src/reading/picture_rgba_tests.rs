// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A picture is decoded for the clipboard only through the pane's guarded decoder.

use super::images::picture_rgba;

fn flat(w: u32, h: u32) -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn a_small_picture_gives_its_size_and_pixels() {
    let (w, h, rgba) = picture_rgba(&flat(3, 2)).unwrap();
    assert_eq!((w, h, rgba.len()), (3, 2, 24));
    assert_eq!(&rgba[..4], &[1, 2, 3, 255]);
}

#[test]
fn junk_and_damaged_pictures_give_none() {
    assert!(picture_rgba(b"").is_none());
    assert!(picture_rgba(b"not a picture at all").is_none());
    // A drawing is not copied as pixels, and is not read here.
    assert!(picture_rgba(b"<svg xmlns='http://www.w3.org/2000/svg' width='4' height='4'><rect width='4' height='4'/></svg>").is_none());
    let png = flat(64, 64);
    assert!(picture_rgba(&png[..png.len() / 2]).is_none());
    let mut bad = png.clone();
    let mid = bad.len() / 2;
    for b in bad.iter_mut().skip(mid).take(16) {
        *b ^= 0xff;
    }
    // Damaged data: no panic, whatever the decoder makes of it.
    let _ = picture_rgba(&bad);
}

#[test]
fn a_picture_over_the_clipboard_side_gives_none() {
    let side = crate::MAX_PICTURE_SIDE as u32;
    assert!(picture_rgba(&flat(side + 1, 1)).is_none());
    assert!(picture_rgba(&flat(1, side + 1)).is_none());
    assert!(picture_rgba(&flat(side, 1)).is_some());
}
