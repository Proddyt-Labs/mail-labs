// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A GIF picked in Windows' emoji panel (Win + .) and pasted into a message being written.
//!
//! The panel puts two things on the clipboard: one still frame as a bitmap, and HTML that is that
//! GIF's web address alone (`<img src="https://media.giphy.com/…/giphy.gif">`). The window layer
//! hands over only the bitmap, so the GIF arrived as a still `picture.png`. Outlook keeps the
//! address and sends the real GIF; this does the same: the still frame is pasted at once, and when
//! the clipboard's HTML is one picture and its address is a GIF on the web, the GIF is downloaded
//! on a thread of its own (by the host, with the limits of every picture taken from the web:
//! `RichClipboard::picture_downloader`) and put in the message in the still frame's place when it
//! comes, so that it moves. The window never waits for the web. Anything else about the clipboard
//! is as it was.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use serde_json::json;

use crate::MailApp;

/// The most bytes of a GIF taken (the most a picture in a message may have).
const MAX_BYTES: usize = mailcraft_model::pictures::MAX_PICTURE_BYTES;

/// The address of the GIF the clipboard's HTML is, when it is that picture alone and the address
/// is a secure web address whose path ends in `.gif`.
pub fn gif_address(html: &str) -> Option<String> {
    use mailcraft_html::BlockKind;
    let blocks = mailcraft_html::parse_text(html);
    let mut pictures = blocks.iter().filter_map(|b| match &b.kind {
        BlockKind::Image { src, .. } => Some(src.as_str()),
        _ => None,
    });
    let src = pictures.next()?;
    let alone = pictures.next().is_none()
        && blocks.iter().all(|b| match b.kind {
            BlockKind::Image { .. } => true,
            BlockKind::Table(_) | BlockKind::Rule => false,
            _ => b.text().trim().is_empty(),
        });
    let src = src.trim();
    // Cut at character boundaries only: what is on the clipboard is hostile.
    let (scheme, rest) = (src.get(..8)?, src.get(8..)?);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = path.split_once('/')?;
    (alone && scheme.eq_ignore_ascii_case("https://") && !host.is_empty() && !host.contains('@') && path.to_ascii_lowercase().ends_with(".gif"))
        .then(|| format!("https://{rest}"))
}

/// The name a GIF at `address` is put in the message under: the last part of its path.
fn file_name(address: &str) -> String {
    let path = address.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    if name.is_empty() { "picture.gif".to_string() } else { name.to_string() }
}

/// What was downloaded from `address`, with its name, when it is a GIF by its own bytes and not
/// more than a message takes.
fn taken(address: &str, bytes: Vec<u8>) -> Option<(String, Vec<u8>)> {
    let is_gif = bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a");
    (is_gif && bytes.len() <= MAX_BYTES).then(|| (file_name(address), bytes))
}

/// A GIF on its way: the message and the picture (the still frame) it is to replace, and where the
/// thread that downloads it leaves it (`None`: it could not be had).
pub struct Arriving {
    compose: u64,
    picture: u32,
    /// The still frame's bytes as the message held them when the download began: the GIF takes its
    /// place only while the picture still holds these (not after a Change Picture of the owner's).
    still: Arc<Vec<u8>>,
    gif: Receiver<Option<(String, Vec<u8>)>>,
}

/// Most GIFs waited for at once: the pastes of a person, not of a script.
const MAX_ARRIVING: usize = 4;

/// Start the download of the GIF the clipboard's `html` names, for `picture`, the still frame just
/// put in message `compose`. The window goes on: [`poll`] swaps the GIF in when it has come. Only
/// where the host downloads ([`RichClipboard::picture_downloader`]: Windows' emoji panel is the
/// one place a GIF comes as its web address beside a still frame) and only for a GIF alone.
pub fn start(app: &mut MailApp, ctx: &egui::Context, compose: u64, picture: u32, html: &str) {
    let Some(address) = gif_address(html) else { return };
    let Some(download) = app.services.clipboard.as_ref().and_then(|b| b.picture_downloader()) else { return };
    if app.gifs_arriving.len() >= MAX_ARRIVING {
        return;
    }
    let Some(still) = held_bytes(app, compose, picture) else { return };
    let (send, gif) = channel();
    let ctx = ctx.clone();
    let started = std::thread::Builder::new().name("gif-download".into()).spawn(move || {
        let _ = send.send(download(&address).and_then(|bytes| taken(&address, bytes)));
        ctx.request_repaint();
    });
    match started {
        Ok(_) => app.gifs_arriving.push(Arriving { compose, picture, still, gif }),
        Err(e) => log::debug!("the GIF on the clipboard was not downloaded: no thread: {e}"),
    }
}

/// The bytes picture `picture` holds in message `compose` (the one that asked for the GIF, whether
/// it is the current one or another being written, #2132), if it is there.
fn held_bytes(app: &MailApp, compose: u64, picture: u32) -> Option<Arc<Vec<u8>>> {
    app.session.composing_by_id(compose)?.pictures.iter().find(|p| p.id == picture).map(|p| p.data.clone())
}

/// Swap in the GIFs that have come, each for the still frame it was started for, in the message it
/// was pasted into: one that was deleted or whose message is gone is let go of.
pub fn poll(app: &mut MailApp) {
    let mut i = 0;
    while i < app.gifs_arriving.len() {
        let got = match app.gifs_arriving[i].gif.try_recv() {
            Err(TryRecvError::Empty) => {
                i += 1;
                continue;
            }
            Ok(got) => got,
            Err(TryRecvError::Disconnected) => None,
        };
        let waiting = app.gifs_arriving.remove(i);
        // Changed meanwhile (the owner put another picture in its place, or the message is gone):
        // the GIF is let go of. The message is the one that asked, not the one in front now.
        if held_bytes(app, waiting.compose, waiting.picture).is_none_or(|now| !Arc::ptr_eq(&now, &waiting.still)) {
            log::debug!("the GIF was not put in the message: its still frame is not the picture there any more");
            continue;
        }
        if let Some((file, gif)) = got {
            let params = json!({"compose": waiting.compose, "id": waiting.picture, "data": crate::files::base64_lite::encode(&gif), "file": file});
            if let Err(e) = app.run("compose.picture.replace", params) {
                log::debug!("the GIF was not put in the message: {e}");
            }
        }
    }
}

#[cfg(test)]
#[path = "web_gif_tests.rs"]
mod web_gif_tests;
