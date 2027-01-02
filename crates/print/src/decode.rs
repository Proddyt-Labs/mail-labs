// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Decoding a picture somebody else made, within a limit of memory: the one way every part of
//! MailCraft does it (the reading pane, signatures, a picture put in a message, print, the
//! clipboard), but for the frames of a GIF that plays or is made smaller, which come one after the
//! other from its own decoder, within a limit set there.
//!
//! `image` counts the finished picture against its limits, but not all that its decoders take
//! beside it: some keep a second copy of the picture, and WebP's knows no limit at all ([`crate::webp`]). So what a
//! decoder may take at most is worked out here from what the picture says of itself and from its
//! bytes, and a picture that could pass the limit is refused before its decoder starts. The factors
//! are measured in `decode_tests.rs`.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

/// Most that is unpacked of what comes before a picture's pixels (a PNG's colour profile).
const BEFORE_PIXELS: u64 = 16 * 1024 * 1024;
/// Most bytes one compressed byte unpacks to (deflate).
const MOST_UNPACKED: u64 = 1032;

pub use crate::webp::ALL_ROUNDS;

/// The decoder of the picture `bytes`, with its kind: one of `kinds` by what the bytes are, no side
/// over `side`, and decoding it takes no more than `room` bytes, the picture included. `None` else.
pub fn open<'a>(bytes: &'a [u8], kinds: &[ImageFormat], side: u32, room: u64) -> Option<(ImageFormat, Box<dyn ImageDecoder + 'a>)> {
    open_counted(bytes, kinds, side, room, &mut { ALL_ROUNDS })
}

/// [`open`], for many pictures that are looked at one after the other and not decoded: what reading
/// their headers takes goes off `rounds`, [`ALL_ROUNDS`] to begin with, and it is `None` when none are left.
pub fn open_counted<'a>(
    bytes: &'a [u8],
    kinds: &[ImageFormat],
    side: u32,
    room: u64,
    rounds: &mut u64,
) -> Option<(ImageFormat, Box<dyn ImageDecoder + 'a>)> {
    let before = (room / 8).min(BEFORE_PIXELS);
    let (format, mut decoder) = started(bytes, kinds, side, before)?;
    let (w, h) = decoder.dimensions();
    let beside = match format {
        // (What it unpacks grows by doubling.)
        ImageFormat::Png | ImageFormat::Ico => before.saturating_mul(2),
        // (Its decoder keeps to the limits, a frame beside its screen too, but for the frame's colour
        // numbers: a byte for four.)
        ImageFormat::Gif => room / 5,
        ImageFormat::Jpeg => jpeg(bytes, w, h),
        ImageFormat::WebP => crate::webp::beside(bytes, [w, h], decoder.color_type().has_alpha(), room.checked_sub(decoder.total_bytes())?, rounds)?,
        _ => return None,
    };
    let mut limits = limits(side, room.checked_sub(beside)?);
    limits.reserve(decoder.total_bytes()).ok()?;
    decoder.set_limits(limits).ok()?;
    Some((format, decoder))
}

/// The kind of the picture `bytes` and its width and height, from what comes before its pixels.
pub fn size(bytes: &[u8], kinds: &[ImageFormat]) -> Option<(ImageFormat, [u32; 2])> {
    let (format, decoder) = started(bytes, kinds, u32::MAX, BEFORE_PIXELS)?;
    Some((format, decoder.dimensions().into()))
}

/// A decoder that has read what comes before the pixels, and has taken no more than `before` for it.
fn started<'a>(bytes: &'a [u8], kinds: &[ImageFormat], side: u32, before: u64) -> Option<(ImageFormat, Box<dyn ImageDecoder + 'a>)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format().filter(|f| kinds.contains(f))?;
    // (An icon's PNG is unpacked without any limit.)
    if format == ImageFormat::Ico && has(bytes, b"iCCP") && len(bytes).saturating_mul(MOST_UNPACKED) > before {
        return None;
    }
    reader.limits(limits(side, before));
    Some((format, Box::new(reader.into_decoder().ok()?)))
}

fn limits(side: u32, room: u64) -> Limits {
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(side), Some(side), Some(room));
    limits
}

/// The picture `bytes`, decoded as [`open`] says. `None` too for a damaged one.
pub fn decode(bytes: &[u8], kinds: &[ImageFormat], side: u32, room: u64) -> Option<DynamicImage> {
    // A decoder is somebody else's code reading hostile bytes: should it panic, that is a damaged picture.
    std::panic::catch_unwind(|| DynamicImage::from_decoder(open(bytes, kinds, side, room)?.1).ok()).ok().flatten()
}

fn len(bytes: &[u8]) -> u64 {
    bytes.len() as u64
}

fn has(bytes: &[u8], what: &[u8]) -> bool {
    bytes.windows(what.len()).any(|w| w == what)
}

/// What the JPEG decoder takes beside the picture: the file again and what it keeps of it, a few
/// rows, and, unless each row is done with as it is read, the coefficients of up to four components,
/// two bytes each.
fn jpeg(bytes: &[u8], w: u32, h: u32) -> u64 {
    let (w, h) = (u64::from(w).next_multiple_of(32), u64::from(h).next_multiple_of(32));
    let kept = if jpeg_by_rows(bytes).is_some() { w.saturating_mul(512) } else { w.saturating_mul(h).saturating_mul(8) };
    len(bytes).saturating_mul(2).saturating_add(kept)
}

/// Whether a JPEG is read a row of blocks at a time: one baseline frame, all its components in the
/// first scan. `None` when it isn't (progressive, a scan for each component), and when its
/// headers are anything but a plain row of segments.
fn jpeg_by_rows(bytes: &[u8]) -> Option<()> {
    let (mut at, mut components) = (2usize, None);
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at.checked_add(1)?)?;
        let start = at.checked_add(2)?;
        let size = usize::from(u16::from_be_bytes([*bytes.get(start)?, *bytes.get(start.checked_add(1)?)?]));
        let end = start.checked_add(size)?;
        let body = bytes.get(start.checked_add(2)?..end)?;
        match marker {
            0xC0 | 0xC1 if components.is_none() => components = Some(*body.get(5)?),
            0xDA => return (components == Some(*body.first()?)).then_some(()),
            // Tables and the restart interval.
            0xC4 | 0xDB | 0xDD if !has(body, &[0xFF, 0xC2]) => {}
            // What programs say of the picture (its bytes may be anything, a small picture too).
            0xE0..=0xEF | 0xFE => {}
            _ => return None,
        }
        at = end;
    }
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
