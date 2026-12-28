// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files inside an attached message (#3026). A message forwarded as an attachment, or a
//! certified mail's `postacert.eml`, carries files of its own. The mailbox keeps the attached
//! message's bytes as it keeps any file's, and its files are read from them when asked for:
//! one level down, by number, never kept.
//!
//! The attached message is the sender's, and hostile: it is read by the same parser as any
//! message ([`mailcraft_mime_model::parse`], which never fails), at most
//! [`MAX_ATTACHED_MESSAGE`] bytes of it, and its files' names are made safe where they are
//! written ([`crate::opening::save_name`]), as an attachment's are. A file inside an attached
//! message inside it is reached as that message, saved as a file of its own.

use std::sync::Arc;

use mailcraft_model::{Attachment, Id, Message};
use serde_json::{Value, json};

use crate::cmd::{bad, fail};
use crate::{CmdError, CmdResult, Part, Session, p};

/// Most bytes of an attached message read to reach its files: as many as a message file the
/// window opens from disk.
pub const MAX_ATTACHED_MESSAGE: usize = 64 << 20;

/// One file inside an attached message, as it is listed: its number there (`inner`), its name
/// as the message gives it, its media type and its size in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub inner: usize,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

/// The files inside an attached message, and whether it had more parts than the reader takes of one
/// message (`cut`, #3139): then these are the files that were read, and others may be missing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachedFiles {
    pub files: Vec<AttachedFile>,
    pub cut: bool,
}

impl std::ops::Deref for AttachedFiles {
    type Target = Vec<AttachedFile>;
    fn deref(&self) -> &Self::Target {
        &self.files
    }
}

/// Whether `a` is an attached message (`message/rfc822`, whatever its letter case or parameters).
pub fn is_attached_message(a: &Attachment) -> bool {
    a.mime.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("message/rfc822"))
}

/// `inner` in `v`: the number of a file inside the attached message `index` names, when one is
/// named. Anything under it but a whole number (`null` too, which a look-up that found nothing
/// gives) is refused, never taken for the attached message itself.
pub fn inner_param(v: &Value) -> Result<Option<usize>, CmdError> {
    if v.get("inner").is_none() {
        return Ok(None);
    }
    p::u64(v, "inner")
        .and_then(|n| usize::try_from(n).ok())
        .map(Some)
        .ok_or_else(|| bad("`inner` is the number of a file inside the attached message, as `mail.get` lists it"))
}

/// The files `m` lists (not the pictures its text shows in place), as [`AttachedFile`]s.
fn listing(m: &Message) -> Vec<AttachedFile> {
    m.listed_attachments().map(|(inner, a)| AttachedFile { inner, name: a.name.clone(), mime: a.mime.clone(), size: a.size() }).collect()
}

#[cfg(test)]
thread_local! {
    /// How many times an attached message was asked to be read on this thread: a read of the
    /// message it is attached to asks for none (CodeRabbit on #3078).
    pub(crate) static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Session {
    /// The message attached at `index` of message `id`, read from its bytes. Refused for an
    /// attachment that isn't an attached message, and for one larger than
    /// [`MAX_ATTACHED_MESSAGE`].
    pub fn attached_message(&self, id: Id, index: usize) -> Result<Message, CmdError> {
        #[cfg(test)]
        OPENED.with(|n| n.set(n.get() + 1));
        let m = self.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
        let a = m.attachments.get(index).ok_or_else(|| failed!("the message has no attachment {index}", index))?;
        if !is_attached_message(a) {
            return Err(failed!("attachment {index} isn't an attached message", index));
        }
        let too_large = || failed!("the attached message is larger than {mb} MB", mb = MAX_ATTACHED_MESSAGE >> 20);
        if a.size() > MAX_ATTACHED_MESSAGE {
            return Err(too_large());
        }
        // (Read without `read_attachment`'s note of a calendar part's meeting: this is none.)
        let bytes = self.content(id, Part::Attachment(index))?;
        if bytes.len() > MAX_ATTACHED_MESSAGE {
            return Err(too_large());
        }
        Ok(mailcraft_mime_model::parse(&bytes))
    }

    /// The files the message attached at `index` of message `id` lists, and whether others may be
    /// missing from them.
    pub fn attached_files(&self, id: Id, index: usize) -> Result<AttachedFiles, CmdError> {
        self.attached_message(id, index).map(|m| AttachedFiles { files: listing(&m), cut: m.parts_cut })
    }

    /// File `inner` of the message attached at `index` of message `id`: its name as that
    /// message gives it (made safe by whoever writes it), and its bytes.
    pub fn attached_file(&self, id: Id, index: usize, inner: usize) -> Result<(String, Arc<Vec<u8>>), CmdError> {
        let m = self.attached_message(id, index)?;
        let a = m.attachments.get(inner).ok_or_else(|| failed!("the attached message has no file {inner}", inner))?;
        Ok((a.name.clone(), a.data.clone()))
    }
}

/// What `mail.get` with `index` answers (#3026): the files inside the message attached at `index`
/// of message `id`, each with its `inner` number, name, type, size and whether it is shown in
/// place rather than listed. Read only when asked: a read of the message marks an attached
/// message and never opens it, so a message with many costs no more to read than one with none
/// (benandez on #3078). Refused for an attachment that isn't an attached message, one larger than
/// [`MAX_ATTACHED_MESSAGE`] and one whose bytes aren't here, never listed as empty; and for one
/// with more parts than the reader takes (#3139), never listed in part.
pub(crate) fn listing_json(s: &Session, id: Id, index: usize) -> CmdResult {
    let inner = s.attached_message(id, index)?;
    if inner.parts_cut {
        return Err(fail(super::save_all::CUT));
    }
    let listed: std::collections::BTreeSet<usize> = inner.listed_attachments().map(|(i, _)| i).collect();
    let files: Vec<Value> = inner
        .attachments
        .iter()
        .enumerate()
        .map(|(i, a)| json!({"inner": i, "name": a.name, "mime": a.mime, "size": a.size(), "inline": !listed.contains(&i)}))
        .collect();
    Ok(json!({"id": id, "index": index, "attachments": files}))
}

/// A file Save All saves: its number, its name made safe, and its bytes.
type FileToSave = (usize, String, Arc<Vec<u8>>);

/// The files Save All saves from the message attached at `index` of message `id`: each with its
/// number there, its name made safe, and its bytes. With them, whether that message had more parts
/// than the reader takes (#3139), so that others may be missing.
pub(crate) fn files_to_save(s: &Session, id: Id, index: usize) -> Result<(Vec<FileToSave>, bool), CmdError> {
    let m = s.attached_message(id, index)?;
    let files = m.listed_attachments().map(|(i, a)| (i, crate::opening::save_name(&a.name), a.data.clone())).collect();
    Ok((files, m.parts_cut))
}
