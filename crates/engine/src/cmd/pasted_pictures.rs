// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures written into pasted HTML (`<img src="data:image/png;base64,…">`): what a copy in the
//! reading pane writes for a picture it holds, so that a logo in a signature goes with its text.
//!
//! Nothing is fetched: a picture is the bytes the address carries, checked to be a picture by its
//! own bytes and kept within the caps of the place it is pasted into (a signature's, a message's).
//! One that does not fit, or is not one, is left out as before, and the text is pasted without it.
//! Pictures from any pasted HTML are kept this way, not only those of a copy MailCraft made.

use std::collections::HashSet;

use mailcraft_mime_model::rich::{self, DataImg, ImgRef};
use mailcraft_model::RichText;
use mailcraft_model::pictures::{self as model, MAX_PICTURE_BYTES, picture_mime};

use super::fail;
use crate::{CmdError, Session};

/// One picture taken out of pasted HTML.
struct Taken {
    cid: String,
    name: String,
    bytes: Vec<u8>,
    width: Option<u16>,
}

/// The pictures a paste's HTML holds as `data:` addresses, ready to stand in the text.
pub(super) struct Found {
    /// The HTML, each such picture given a `cid:` address of its own.
    html: String,
    pictures: Vec<Taken>,
}

/// The `data:` pictures of `html`, when it has any that decode to pictures.
pub(super) fn take(html: &str) -> Option<Found> {
    if !html.to_ascii_lowercase().contains("data:") {
        return None;
    }
    let (rewritten, listed) = rich::data_pictures_as_cid(html);
    let pictures: Vec<Taken> = listed.into_iter().enumerate().filter_map(|(n, img)| taken(n, img)).collect();
    (!pictures.is_empty()).then_some(Found { html: rewritten, pictures })
}

fn taken(n: usize, img: DataImg) -> Option<Taken> {
    let bytes = decode(&img.src)?;
    let ext = match picture_mime(&bytes)? {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        _ => "webp",
    };
    Some(Taken { cid: img.cid, name: format!("pasted-{n}.{ext}"), bytes, width: img.width })
}

/// The bytes of a `data:image/…;base64,…` address; `None` for any other, or one that is too large.
fn decode(src: &str) -> Option<Vec<u8>> {
    let rest = src.get(5..)?;
    let (head, payload) = rest.split_once(',')?;
    let head = head.to_ascii_lowercase();
    if !head.starts_with("image/") || !head.contains(";base64") || payload.len() > MAX_PICTURE_BYTES / 3 * 4 + 64 {
        return None;
    }
    let clean: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = mailcraft_charset::base64::STANDARD.decode(&clean).or_else(|_| mailcraft_charset::base64::STANDARD_NO_PAD.decode(&clean)).ok()?;
    (!bytes.is_empty() && bytes.len() <= MAX_PICTURE_BYTES).then_some(bytes)
}

/// The pasted HTML as rich text with its pictures in the place being edited: in the open signature
/// (within its caps, as `signature.picture.add` keeps them) or in the message being written (within
/// its own). How many stand in the text.
pub(super) fn read(s: &mut Session, found: &Found) -> Result<(RichText, usize), CmdError> {
    let by_cid = |img: &ImgRef| found.pictures.iter().find(|p| p.cid == img.cid);
    let mut claimed = 0usize;
    // Each picture stands once: a paste that names one address again and again clones it once.
    let mut used: HashSet<String> = HashSet::new();
    if let Some(e) = s.signature_edit.as_mut() {
        let mut sig = super::signature::edited(e)?;
        let text = rich::from_html_with_pasted_pictures(&found.html, false, &mut |img| {
            let t = by_cid(img)?;
            if !used.insert(t.cid.clone()) {
                return None;
            }
            let id = sig.add_picture_after(e.picture_seq, &t.name, t.bytes.clone(), Some(img.alt.as_str()).filter(|a| !a.is_empty()), None).ok()?;
            e.picture_seq = id;
            if let Some(width) = t.width {
                let _ = sig.set_picture(id, Some(Some(width)), None);
            }
            claimed += 1;
            Some(id)
        });
        e.signature = sig;
        return Ok((text, claimed));
    }
    let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
    let mut held: HashSet<u32> = c.body.text().pictures().into_iter().collect();
    let text = rich::from_html_with_pasted_pictures(&found.html, true, &mut |img| {
        let t = by_cid(img)?;
        if !used.insert(t.cid.clone()) {
            return None;
        }
        let id = model::add(
            &mut c.pictures,
            &mut c.picture_seq,
            &held,
            &t.name,
            t.bytes.clone(),
            Some(img.alt.as_str()).filter(|a| !a.is_empty()),
            t.width,
        )
        .ok()?;
        // A picture this paste has just added stands in the text, though the text is not built
        // yet: it is held too, or a later one near the cap would drop it to make room.
        held.insert(id);
        claimed += 1;
        Some(id)
    });
    Ok((text, claimed))
}
