// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Save Picture As (#1420): a picture a message shows, saved as the file it is.
//!
//! Three kinds of picture are shown in a message, and the engine reaches them differently:
//! - a `cid:` picture is a part of the message: the command is given its address (`src`) and finds
//!   the part as the reading pane does ([`mailcraft_model::shown::part_for`]);
//! - a picture written into the message (`data:`) and a picture downloaded from the web after the
//!   owner allowed it are held by the window (its decoded text and its picture cache), which the
//!   engine can't see and never fetches for: the window gives their bytes as base64 `data`.
//!
//! Whatever the bytes came from, they are checked here: a PNG, JPEG, GIF or WebP by their own first
//! bytes ([`mailcraft_model::shown::picture_kind`], the reading pane's check), within the reading
//! pane's cap of a picture it shows. Anything else is refused and nothing is written. The name is
//! the part's own, made safe as Save Attachment makes one, with the extension of what the bytes
//! are; a picture with no name of its own is `picture.png` (or `.jpg`, `.gif`, `.webp`).

use serde_json::Value;

use crate::cmd::{bad, base64_decode, deliver, fail};
use crate::{CmdResult, Part, Session, p};

/// The most a picture may be: the most the reading pane shows (a picture it shows is one it saves).
const MAX_BYTES: usize = mailcraft_model::shown::MAX_PICTURE_BYTES;

/// The most base64 text of a picture's bytes looked at (4 characters for 3 bytes, and line breaks).
const MAX_DATA_TEXT: usize = MAX_BYTES.saturating_div(3).saturating_mul(4).saturating_add(MAX_BYTES / 8);

/// The extension of a kind of picture.
fn extension(kind: &str) -> &'static str {
    match kind {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

/// `name` made safe as a file of the picture `kind`: no folders, nothing hidden, and the
/// extension of what the bytes are (a name that says `.exe` for a PNG is saved as `.png`).
pub fn picture_name(name: &str, kind: &str) -> String {
    let want = extension(kind);
    // (Empty when nothing of `name` is left.)
    let safe = crate::opening::file_name_or(name, "");
    let stem = match safe.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && (ext.eq_ignore_ascii_case(want) || (want == "jpg" && ext.eq_ignore_ascii_case("jpeg"))) => {
            return safe;
        }
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => safe.as_str(),
    };
    format!("{}.{want}", if stem.is_empty() { "picture" } else { stem })
}

/// The picture the parameters name, as its bytes and its kind: a `cid:` part of the message, or
/// the window's `data`. Refused when it is neither, or not a PNG, JPEG, GIF or WebP.
fn picture(s: &Session, v: &Value) -> Result<(Vec<u8>, &'static str, String), crate::CmdError> {
    p::only(v, &["id", "src", "data", "path"])?;
    let src = match v.get("src") {
        None => None,
        Some(Value::String(src)) => Some(src.trim()),
        Some(_) => return Err(bad("`src` is the picture's address, as the message writes it")),
    };
    let cid = src.filter(|src| src.get(..4).is_some_and(|c| c.eq_ignore_ascii_case("cid:")));
    let (bytes, name) = match (cid, v.get("data")) {
        (Some(_), Some(_)) => return Err(bad("a `cid:` picture is a part of the message: give `src` or `data`, not both")),
        (Some(src), None) => {
            let id = p::id_strict(v, "id")?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
            let m = s.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
            let (index, part) = mailcraft_model::shown::part_for(&m.attachments, src).ok_or_else(|| fail("the message has no such picture"))?;
            // (Before a part kept on disk is read.)
            if part.size() > MAX_BYTES {
                return Err(failed!("a picture is at most {mb} MB", mb = MAX_BYTES >> 20));
            }
            let name = part.name.clone();
            (s.content(id, Part::Attachment(index))?.as_ref().clone(), name)
        }
        (None, Some(Value::String(data))) => {
            // The text is looked at before anything is decoded (base64 is 4 characters for 3 bytes).
            if data.len() > MAX_DATA_TEXT {
                return Err(failed!("a picture is at most {mb} MB", mb = MAX_BYTES >> 20));
            }
            (base64_decode(data)?, String::new())
        }
        (None, None) if src.is_some() => return Err(bad("a picture that isn't a part of the message (`cid:`) is given as its bytes, base64 `data`")),
        (None, Some(_)) => return Err(bad("`data` is the picture's bytes as base64")),
        (None, None) => return Err(bad("`src` (a `cid:` address) or `data` (base64) is required")),
    };
    if bytes.len() > MAX_BYTES {
        return Err(failed!("a picture is at most {mb} MB", mb = MAX_BYTES >> 20));
    }
    let kind = mailcraft_model::shown::picture_kind(&bytes).ok_or_else(|| fail("that is not a PNG, JPEG, GIF or WebP picture"))?;
    Ok((bytes, kind, name))
}

/// The picture these parameters name, as its bytes and the safe name it is written under, for the
/// window to open it (Open and Open With on a picture, #288): read and checked exactly as Save
/// Picture As reads it.
pub fn picture_file(s: &Session, v: &Value) -> Result<(Vec<u8>, String), crate::CmdError> {
    let (bytes, kind, name) = picture(s, v)?;
    Ok((bytes, picture_name(&name, kind)))
}

/// `mail.savePicture`.
pub(super) fn save_picture(s: &mut Session, v: &Value) -> CmdResult {
    let (bytes, kind, name) = picture(s, v)?;
    deliver(v, &picture_name(&name, kind), bytes)
}

/// The name the window offers in its Save dialog for the picture these parameters name; `None`
/// when they name none or one larger than is saved. Only the start of `data` is read.
pub fn suggested_name(s: &Session, v: &Value) -> Option<String> {
    if let Some(Value::String(data)) = v.get("data") {
        if data.len() > MAX_DATA_TEXT {
            return None;
        }
        let head = base64_decode(data.get(..data.len().min(32)).and_then(|h| h.get(..h.len() / 4 * 4))?).ok()?;
        return Some(picture_name("", mailcraft_model::shown::picture_kind(&head)?));
    }
    let id = p::id_strict(v, "id").ok()?.or(s.reading())?;
    let (index, part) = mailcraft_model::shown::part_for(&s.mailbox.message(id)?.attachments, p::str(v, "src")?.trim())?;
    if part.size() > MAX_BYTES {
        return None;
    }
    // The bytes as the save reads them: a part kept on disk has none in the message itself.
    let bytes = s.content(id, Part::Attachment(index)).ok()?;
    Some(picture_name(&part.name, mailcraft_model::shown::picture_kind(&bytes).unwrap_or("image/png")))
}
