// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A GIF that moves, in a message read or written (#3227): it is shown still, as its first frame, with
//! a circle saying GIF in its middle; a click on the circle plays it over and over, and another
//! click stops it, on its first frame again.
//!
//! The bytes are hostile like any picture's ([`super::images`]). Whether they move is told from
//! the file's blocks, without decoding a frame. They are played by a thread of their own, a frame
//! or two ahead of the window and no more, so a GIF that is slow to decode holds up itself and
//! never the window; nothing of it is decoded until the owner asks, nor once it is out of view.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

use egui::{Color32, Painter, Pos2, Rect, Stroke};

use super::images::{MAX_PICTURE_SIDE, MAX_TEXTURE_PIXELS};

/// Most GIFs that play at once: one more stops the one that has played longest.
pub const MAX_PLAYING: usize = 4;

/// Seconds out of view after which a GIF that plays is stopped.
pub const UNSEEN_SECONDS: f64 = 1.0;

/// Frames decoded ahead of the one shown.
const AHEAD: usize = 2;

/// Seconds a frame that names no time, or next to none, is shown: as the browsers do.
const USUAL_DELAY: f64 = 0.1;
const LEAST_DELAY: f64 = 0.02;

/// The longest a frame is shown, in seconds.
const MOST_DELAY: f64 = 60.0;

/// The narrowest side of a picture, in points, that has the circle: on a smaller one it would
/// hide what it stands on.
const LEAST_SIDE: f32 = 28.0;

/// Whether the bytes are a GIF of more than one frame that can be played here. Its blocks are
/// walked by their lengths up to the second frame; no frame is decoded.
pub fn moves(data: &[u8], [w, h]: [u32; 2]) -> bool {
    // (There are no threads in the browser to play one on.)
    !cfg!(target_arch = "wasm32") && u64::from(w).saturating_mul(u64::from(h)) <= MAX_TEXTURE_PIXELS && second_frame(data).is_some()
}

/// Walks a GIF to the start of its second frame; `None` without one.
fn second_frame(data: &[u8]) -> Option<()> {
    /// The bytes of the colour table a flags byte announces.
    fn table(flags: u8) -> usize {
        if flags & 0x80 == 0 { 0 } else { 3usize << ((flags & 7) + 1) }
    }
    /// Past the sub-blocks at `at`, each its length and that many bytes, up to the empty one.
    fn past_blocks(data: &[u8], mut at: usize) -> Option<usize> {
        loop {
            let len = usize::from(*data.get(at)?);
            at = at.checked_add(len)?.checked_add(1)?;
            if len == 0 {
                return Some(at);
            }
        }
    }
    if !(data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")) {
        return None;
    }
    let mut at = 13usize.checked_add(table(*data.get(10)?))?;
    let mut frames = 0;
    loop {
        match *data.get(at)? {
            // An extension: its label, then its blocks.
            0x21 => at = past_blocks(data, at.checked_add(2)?)?,
            0x2c => {
                frames += 1;
                if frames == 2 {
                    return Some(());
                }
                // Its place and flags, its own colours, the code size, then its blocks.
                let flags = *data.get(at.checked_add(9)?)?;
                at = past_blocks(data, at.checked_add(11)?.checked_add(table(flags))?)?;
            }
            _ => return None,
        }
    }
}

/// A frame, and how long it is shown, in seconds.
type Frame = (egui::ColorImage, f64);

/// A GIF being played.
pub struct Player {
    frames: Receiver<Frame>,
    /// The frame shown now; none until the first has come.
    shown: Option<egui::TextureHandle>,
    /// When the next frame takes its place, and when the picture was last drawn (egui's time).
    until: f64,
    seen: f64,
    /// When it was begun.
    pub began: f64,
    /// The bytes its texture takes, counted before it is there.
    bytes: usize,
}

impl Player {
    /// Begins to play the GIF `data`, its frames `size` pixels large; `None` when no thread can be
    /// had for it. The thread ends when the player is let go of.
    pub fn start(data: &Arc<Vec<u8>>, size: [usize; 2], now: f64) -> Option<Player> {
        let (sender, frames) = sync_channel::<Frame>(AHEAD);
        let bytes_shown = Player::bytes_of(size);
        let size = size.map(|v| u32::try_from(v).unwrap_or(1).max(1));
        // Its own copy: who else holds the picture's bytes says whether the picture is still in use
        // (`Pictures::forget_unheld`).
        let bytes = data.as_ref().clone();
        let play = move || while round(&bytes, size, &mut |frame| sender.send(frame).is_ok()) {};
        std::thread::Builder::new().name("mailcraft-gif".into()).spawn(play).ok()?;
        Some(Player { frames, shown: None, until: now, seen: now, began: now, bytes: bytes_shown })
    }

    /// The frame to show now, and in how many seconds to look again; `None` once it can't go on.
    pub fn frame(&mut self, ctx: &egui::Context, now: f64) -> Option<(Option<egui::TextureHandle>, f64)> {
        self.seen = now;
        if now >= self.until {
            match self.frames.try_recv() {
                Ok((image, delay)) => {
                    match &mut self.shown {
                        Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
                        None => self.shown = Some(ctx.load_texture("mailcraft-gif", image, egui::TextureOptions::LINEAR)),
                    }
                    // (On the beat of the last frame, unless that has long gone by.)
                    self.until = if now - self.until < delay { self.until + delay } else { now + delay };
                }
                Err(TryRecvError::Empty) => return Some((self.shown.clone(), 0.01)),
                Err(TryRecvError::Disconnected) => return None,
            }
        }
        Some((self.shown.clone(), (self.until - now).max(0.0)))
    }

    /// Whether it has been out of view for [`UNSEEN_SECONDS`].
    pub fn unseen(&self, now: f64) -> bool {
        now - self.seen > UNSEEN_SECONDS
    }

    /// In how many seconds it will have been out of view for that long; none while it is in view.
    pub fn unseen_in(&self, now: f64) -> Option<f64> {
        (now > self.seen).then(|| (self.seen + UNSEEN_SECONDS - now).max(0.0))
    }

    /// The bytes its texture takes, or will once its first frame has come.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// What one that plays in a texture of `size` takes.
    pub fn bytes_of([w, h]: [usize; 2]) -> usize {
        w.saturating_mul(h).saturating_mul(4)
    }
}

/// Decodes the GIF from its first frame to its last, each handed to `take` until that says no.
/// Whether to go round again: not when nobody takes them, nor when fewer than two came.
pub(super) fn round(data: &[u8], [w, h]: [u32; 2], take: &mut dyn FnMut(Frame) -> bool) -> bool {
    use image::{AnimationDecoder as _, ImageDecoder as _};
    // A decoder is somebody else's code reading hostile bytes: should it panic, that is a damaged picture.
    let went = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Ok(mut decoder) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(data)) else { return false };
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_PICTURE_SIDE);
        limits.max_image_height = Some(MAX_PICTURE_SIDE);
        // (The canvas, a frame and what comes out of them; a fifth is left for the frame's colour numbers,
        // which the decoder doesn't count.)
        limits.max_alloc = Some(MAX_TEXTURE_PIXELS.saturating_mul(4 * 4) / 5 * 4);
        if decoder.set_limits(limits).is_err() {
            return false;
        }
        let mut count = 0usize;
        for frame in decoder.into_frames() {
            // (Damaged from here on: what came before it plays.)
            let Ok(frame) = frame else { break };
            let (ms, per) = frame.delay().numer_denom_ms();
            let seconds = f64::from(ms) / f64::from(per.max(1)) / 1000.0;
            let seconds = if seconds < LEAST_DELAY { USUAL_DELAY } else { seconds.min(MOST_DELAY) };
            let rgba = frame.into_buffer();
            let rgba = if (rgba.width(), rgba.height()) == (w, h) { rgba } else { image::imageops::thumbnail(&rgba, w, h) };
            let (Ok(width), Ok(height)) = (usize::try_from(rgba.width()), usize::try_from(rgba.height())) else { return false };
            if Some(rgba.as_raw().len()) != width.checked_mul(height).and_then(|n| n.checked_mul(4)) {
                return false;
            }
            if !take((egui::ColorImage::from_rgba_unmultiplied([width, height], rgba.as_raw()), seconds)) {
                return false;
            }
            count = count.saturating_add(1);
        }
        // (One frame doesn't move, whatever the file's blocks said.)
        count >= 2
    }));
    went.unwrap_or(false)
}

/// The circle in the middle of a GIF drawn in `rect`: its centre and its radius. None on a small one.
pub fn circle(rect: Rect) -> Option<(Pos2, f32)> {
    let side = rect.width().min(rect.height());
    (side >= LEAST_SIDE).then(|| (rect.center(), (side * 0.2).clamp(12.0, 30.0)))
}

/// Whether a click at `at` is for the GIF drawn in `rect`: on its circle, and while it plays
/// anywhere on it.
pub fn takes(rect: Rect, playing: bool, at: Pos2) -> bool {
    if playing {
        // (Whatever its size: one made small while it plays can still be stopped.)
        return rect.contains(at);
    }
    circle(rect).is_some_and(|(centre, radius)| centre.distance(at) <= radius)
}

/// Paint the circle of a GIF that is still: dark and see-through, its word and edge a soft white,
/// so that it is read on any picture, in either theme, without standing out of it.
pub fn paint_circle(painter: &Painter, rect: Rect, hovered: bool) {
    let Some((centre, radius)) = circle(rect) else { return };
    painter.circle(centre, radius, Color32::from_black_alpha(if hovered { 200 } else { 150 }), Stroke::new(1.5, Color32::from_white_alpha(130)));
    painter.text(centre, egui::Align2::CENTER_CENTER, "GIF", crate::theme::bold(radius * 0.72), Color32::from_gray(200));
}

/// What a click on it would do, for its tip.
pub fn tip(playing: bool) -> &'static str {
    if playing { tl!("Stop this GIF") } else { tl!("Play this GIF") }
}
