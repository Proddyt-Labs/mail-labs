// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Making a picture put in a message fit (#547): one wider than [`MAX_SHOWN_WIDTH`] is scaled
//! down to it, and one still over the cap is saved again smaller (PNG; JPEG as well when it has no
//! transparency and PNG is too big), at a smaller width each try, until it fits.
//!
//! A picture that moves (an animated GIF or WebP) is never flattened: it is kept as it is, and
//! the caps refuse it when it is over them. A picture that is no PNG, JPEG, GIF or WebP by its
//! bytes, or that the decoder won't read within its limits, is returned as it is, for the caps
//! to refuse in words.

use std::borrow::Cow;
use std::io::Cursor;

use image::{ImageDecoder as _, ImageEncoder as _, ImageFormat};
use mailcraft_model::pictures::{MAX_PICTURE_BYTES, MAX_SHOWN_WIDTH};

/// Most bytes of a picture that are read to be made smaller; more is left for the caps to refuse.
const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;
/// Most width and height a picture may decode from, and most memory it may take doing so.
const MAX_SIDE: u32 = 16_384;
const MAX_ALLOC: u64 = 256 * 1024 * 1024;
/// Most tries at a smaller size.
const TRIES: usize = 8;

/// `bytes` as they go in the message, and the extension that names them (`None`: unchanged).
pub fn fit(bytes: Vec<u8>) -> (Vec<u8>, Option<&'static str>) {
    match shrink(&bytes) {
        Some(done) => (done.0, Some(done.1)),
        None => (bytes, None),
    }
}

/// The smaller picture, when it needed to be and could be.
fn shrink(bytes: &[u8]) -> Option<(Vec<u8>, &'static str)> {
    if bytes.len() > MAX_SOURCE_BYTES {
        return None;
    }
    let kinds = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP];
    let (format, decoder) = mailcraft_print::decode::open(bytes, &kinds, MAX_SIDE, MAX_ALLOC)?;
    let (w, h) = decoder.dimensions();
    if bytes.len() <= MAX_PICTURE_BYTES && w <= u32::from(MAX_SHOWN_WIDTH) {
        return None;
    }
    if moves(bytes, format) {
        return None;
    }
    // (A narrow picture is made into 8-bit samples beside itself, unless it has those.)
    let eight_bit = matches!(decoder.color_type(), image::ColorType::Rgb8 | image::ColorType::Rgba8);
    let copy = if eight_bit || w > u32::from(MAX_SHOWN_WIDTH) { 0 } else { u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4) };
    if decoder.total_bytes().saturating_add(copy) > MAX_ALLOC {
        return None;
    }
    let img = image::DynamicImage::from_decoder(decoder).ok()?;
    let opaque = !img.color().has_alpha();
    let mut width = w.min(u32::from(MAX_SHOWN_WIDTH));
    for _ in 0..TRIES {
        if width < 16 {
            return None;
        }
        let height = u32::try_from(u64::from(h) * u64::from(width) / u64::from(w.max(1))).ok()?.max(1);
        // `thumbnail_exact` takes only what it makes (`resize_exact` takes a float copy, 16 bytes a
        // pixel), and the picture is not copied when its width stays.
        let resized = (width != w).then(|| img.thumbnail_exact(width, height));
        let small = resized.as_ref().unwrap_or(&img);
        let pixels = samples(small, opaque);
        let kind = if opaque { image::ExtendedColorType::Rgb8 } else { image::ExtendedColorType::Rgba8 };
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(&pixels, width, height, kind).ok()?;
        if png.len() <= MAX_PICTURE_BYTES {
            return Some((png, "png"));
        }
        if opaque {
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).write_image(&pixels, width, height, kind).ok()?;
            if jpeg.len() <= MAX_PICTURE_BYTES {
                return Some((jpeg, "jpg"));
            }
        }
        width = width * 2 / 3;
    }
    None
}

/// `img`'s 8-bit RGB (or RGBA) samples, borrowed when that is what it holds.
fn samples(img: &image::DynamicImage, opaque: bool) -> Cow<'_, [u8]> {
    match (img, opaque) {
        (image::DynamicImage::ImageRgb8(b), true) => Cow::Borrowed(b.as_raw()),
        (image::DynamicImage::ImageRgba8(b), false) => Cow::Borrowed(b.as_raw()),
        (_, true) => Cow::Owned(img.to_rgb8().into_raw()),
        (_, false) => Cow::Owned(img.to_rgba8().into_raw()),
    }
}

/// What decoding one picture may take.
fn limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// The frames of a GIF, each decoded within [`limits`]: a frame says its own size, whatever the
/// picture's is, and room is made for it before any of it is read.
fn gif_frames(bytes: &[u8]) -> image::ImageResult<image::Frames<'_>> {
    use image::AnimationDecoder as _;
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
    // (A fifth is left for the frame's colour numbers, which the decoder doesn't count.)
    let mut limits = limits();
    limits.max_alloc = Some(MAX_ALLOC / 5 * 4);
    decoder.set_limits(limits)?;
    Ok(decoder.into_frames())
}

/// Whether the picture has more than one frame.
fn moves(bytes: &[u8], format: ImageFormat) -> bool {
    match format {
        ImageFormat::Gif => gif_frames(bytes).is_ok_and(|frames| frames.take(2).count() > 1),
        ImageFormat::WebP => image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).is_ok_and(|d| d.has_animation()),
        _ => false,
    }
}

#[cfg(test)]
mod picture_fit_tests;
