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

/// Most bytes of an attached message's name kept before its `.eml`: a folder takes a name of 255
/// bytes on most systems, and a subject of 80 characters can come to 320. The rest is room for the
/// number of one that reads like another.
const MAX_STEM_BYTES: usize = 200;

/// One file inside an attached message, as it is listed: its number there (`inner`), its name
/// as the message gives it, the name it is saved under ([`held_save_names`]), its media type and
/// its size in bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttachedFile {
    pub inner: usize,
    pub name: String,
    pub saved: String,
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

/// Whether `a` is an attached message ([`is_message_type`]), whatever its name.
pub fn is_attached_message(a: &Attachment) -> bool {
    is_message_type(&a.mime)
}

pub use mailcraft_mime::is_message_type;

/// The name an attachment is saved under. An attached message is a message's file whatever its
/// own name says (#3112): its name, made safe, with `.eml` after it, so that one a sender named
/// by its subject alone (#2167) isn't saved as a file of no known kind. Any other file as
/// [`crate::opening::save_name`] makes its name.
pub fn saved_name(a: &Attachment) -> String {
    if !is_attached_message(a) {
        return crate::opening::save_name(&a.name);
    }
    message_save_name(&a.name)
}

/// An attached message's name `name`, made safe, with `.eml` after it (once): the name it is saved
/// under and shown by, short enough for a folder to take ([`MAX_STEM_BYTES`]). (It is never handed
/// to another program, so a comma in its subject stays.)
pub fn message_save_name(name: &str) -> String {
    let name = name.trim();
    let stem = match name.char_indices().rev().nth(3) {
        Some((at, _)) if name.get(at..).is_some_and(|ext| ext.eq_ignore_ascii_case(".eml")) => name.get(..at).unwrap_or(name),
        _ => name,
    };
    let end = stem.char_indices().map(|(at, c)| at.saturating_add(c.len_utf8())).take_while(|end| *end <= MAX_STEM_BYTES).last();
    crate::opening::export_name_or(stem.get(..end.unwrap_or(0)).unwrap_or(stem), "eml", "message")
}

/// `names`, the names a message's attached messages go by in the order it lists them, numbered
/// where two read alike, as Save All numbers the files it writes into one folder: the first keeps
/// its name, the next is `Site visit (2).eml`, then `(3)` (#3112; malard's version of it numbered
/// them too). Names that differ only in case read alike, as they do to a Mac's or a Windows PC's
/// folder. A number is never one another name already has, and none takes a name of `others`, the
/// files listed beside them that aren't messages: those keep their names, two of one name the
/// numbers Save All gives them.
pub fn numbered(names: &[String], others: &[String]) -> Vec<String> {
    let mut used = written_as(others);
    let taken: std::collections::HashSet<String> = names.iter().map(|n| n.to_lowercase()).chain(used.iter().cloned()).collect();
    // The next number to try for each name: tried from 2 again for every one that reads alike, a
    // message with hundreds of them would be counted through in every frame its chips are drawn.
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    names
        .iter()
        .map(|name| {
            let own = name.to_lowercase();
            if used.insert(own.clone()) {
                return name.clone();
            }
            let n = next.entry(own).or_insert(2);
            loop {
                let candidate = with_number(name, *n);
                let key = candidate.to_lowercase();
                *n = n.saturating_add(1);
                // (At most as many are passed over as there are names, so this ends.)
                if (!taken.contains(&key) && used.insert(key)) || *n > taken.len().saturating_add(names.len()).saturating_add(2) {
                    return candidate;
                }
            }
        })
        .collect()
}

/// The names, in small letters, that Save All writes files named `names` under into an empty
/// folder: each its own, or the first number after it that none before it took.
fn written_as(names: &[String]) -> std::collections::HashSet<String> {
    let mut used = std::collections::HashSet::new();
    // (The next number to try for each name, as in [`numbered`].)
    let mut next: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for name in names {
        let own = name.to_lowercase();
        if used.insert(own.clone()) {
            continue;
        }
        let n = next.entry(own).or_insert(2);
        // (At most as many are passed over as there are names, so this ends.)
        while !used.insert(with_number(name, *n).to_lowercase()) && *n <= names.len().saturating_add(2) {
            *n = n.saturating_add(1);
        }
    }
    used
}

/// `name` with ` (n)` before its extension: `Site visit (2).eml`.
fn with_number(name: &str, n: usize) -> String {
    match name.rfind('.').filter(|at| *at > 0) {
        Some(at) => format!("{} ({n}){}", name.get(..at).unwrap_or(name), name.get(at..).unwrap_or("")),
        None => format!("{name} ({n})"),
    }
}

/// The names the files of `m`, a message held in memory (a message-file window's, #3112, or an
/// attached message read for its files, #3026), are saved under, by their index: [`saved_name`], and its attached messages [`numbered`].
pub fn held_save_names(m: &Message) -> Vec<(usize, String)> {
    save_names(m.listed_attachments().map(|(i, a)| (i, is_attached_message(a), saved_name(a))).collect())
}

/// The one of [`held_save_names`] for file `index` of `m`, `a` (a picture its text shows in place
/// is in no list, and goes by its own).
fn held_save_name(m: &Message, index: usize, a: &Attachment) -> String {
    held_save_names(m).into_iter().find(|(i, _)| *i == index).map(|(_, name)| name).unwrap_or_else(|| saved_name(a))
}

/// `listed`, each file's index, whether it is an attached message and its own name, with the
/// attached messages' names [`numbered`] among themselves and beside the other files.
fn save_names(listed: Vec<(usize, bool, String)>) -> Vec<(usize, String)> {
    let named =
        |messages: bool| -> Vec<String> { listed.iter().filter(|(_, message, _)| *message == messages).map(|(_, _, name)| name.clone()).collect() };
    let mut numbered = numbered(&named(true), &named(false)).into_iter();
    listed.into_iter().map(|(i, message, name)| (i, if message { numbered.next().unwrap_or(name) } else { name })).collect()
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
    let file = |((inner, a), (_, saved)): ((usize, &Attachment), (usize, String))| AttachedFile {
        inner,
        name: a.name.clone(),
        saved,
        mime: a.mime.clone(),
        size: a.size(),
    };
    m.listed_attachments().zip(held_save_names(m)).map(file).collect()
}

#[cfg(test)]
thread_local! {
    /// How many times an attached message was asked to be read on this thread: a read of the
    /// message it is attached to asks for none (CodeRabbit on #3078).
    pub(crate) static OPENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Session {
    /// The name attachment `a`, number `index` of message `id`, is saved under and shown by:
    /// [`saved_name`], save that an attached message that came with no name of its own before
    /// #3112, still named `message.eml`, goes by its subject, and that two attached messages that
    /// read alike are [`numbered`].
    pub fn attachment_save_name(&self, id: Id, index: usize, a: &Attachment) -> String {
        if !is_attached_message(a) {
            return saved_name(a);
        }
        let listed = self.save_names(id);
        listed.into_iter().find(|(i, _)| *i == index).map(|(_, name)| name).unwrap_or_else(|| self.own_save_name(id, index, a))
    }

    /// The names the files message `id` lists are saved under, by their index
    /// ([`Session::attachment_save_name`]), each read once.
    pub fn save_names(&self, id: Id) -> Vec<(usize, String)> {
        let Some(m) = self.mailbox.message(id) else { return Vec::new() };
        save_names(m.listed_attachments().map(|(i, a)| (i, is_attached_message(a), self.own_save_name(id, i, a))).collect())
    }

    /// Attachment `a`'s own name, before any number.
    fn own_save_name(&self, id: Id, index: usize, a: &Attachment) -> String {
        if a.name == "message.eml"
            && is_attached_message(a)
            && let Ok(Some(name)) = self.attached_message_name(id, index)
        {
            return message_save_name(&name);
        }
        saved_name(a)
    }

    /// The name the message attached at `index` of message `id` goes by, read from its bytes:
    /// its subject, as an attached message with no name of its own is named since #3112 (see
    /// [`mailcraft_mime::message_file_name`]). For one that came before, still named
    /// `message.eml`. `None` for any other attachment, one larger than [`MAX_ATTACHED_MESSAGE`]
    /// and one with no subject; `Err` when its bytes can't be read, which they may be later.
    pub fn attached_message_name(&self, id: Id, index: usize) -> Result<Option<String>, CmdError> {
        let a = self.mailbox.message(id).and_then(|m| m.attachments.get(index));
        if !a.is_some_and(|a| is_attached_message(a) && a.size() <= MAX_ATTACHED_MESSAGE) {
            return Ok(None);
        }
        Ok(mailcraft_mime::message_file_name(&self.content(id, Part::Attachment(index))?))
    }

    /// The bytes of the message attached at `index` of message `id`. Refused for an attachment
    /// that isn't an attached message, and for one larger than [`MAX_ATTACHED_MESSAGE`].
    fn attached_bytes(&self, id: Id, index: usize) -> Result<Arc<Vec<u8>>, CmdError> {
        let m = self.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
        let a = m.attachments.get(index).ok_or_else(|| failed!("the message has no attachment {index}", index))?;
        if !is_attached_message(a) {
            return Err(failed!("attachment {index} isn't an attached message", index));
        }
        if a.size() > MAX_ATTACHED_MESSAGE {
            return Err(too_large());
        }
        // (Read without `read_attachment`'s note of a calendar part's meeting: this is none.)
        let bytes = self.content(id, Part::Attachment(index))?;
        if bytes.len() > MAX_ATTACHED_MESSAGE {
            return Err(too_large());
        }
        Ok(bytes)
    }

    /// The message attached at `index` of message `id`, read from its bytes. Refused for an
    /// attachment that isn't an attached message, and for one larger than
    /// [`MAX_ATTACHED_MESSAGE`].
    pub fn attached_message(&self, id: Id, index: usize) -> Result<Message, CmdError> {
        #[cfg(test)]
        OPENED.with(|n| n.set(n.get() + 1));
        self.attached_bytes(id, index).map(|bytes| mailcraft_mime_model::parse(&bytes))
    }

    /// The bytes of the message attached at `index` of message `id`, to be opened as a message
    /// file ([`message_file`]) in a window of its own (#3112). With `inner`, those of the message
    /// attached inside it at that number. Refused for anything that isn't an attached message, and
    /// for one larger than [`MAX_ATTACHED_MESSAGE`].
    pub fn attached_message_bytes(&self, id: Id, index: usize, inner: Option<usize>) -> Result<Arc<Vec<u8>>, CmdError> {
        let Some(inner) = inner else { return self.attached_bytes(id, index) };
        let m = self.attached_message(id, index)?;
        let a = m.attachments.get(inner).ok_or_else(|| failed!("the attached message has no file {inner}", inner))?;
        if !is_attached_message(a) {
            return Err(failed!("file {inner} of the attached message isn't a message", inner));
        }
        Ok(a.data.clone())
    }

    /// The files the message attached at `index` of message `id` lists, and whether others may be
    /// missing from them.
    pub fn attached_files(&self, id: Id, index: usize) -> Result<AttachedFiles, CmdError> {
        self.attached_message(id, index).map(|m| AttachedFiles { files: listing(&m), cut: m.parts_cut })
    }

    /// File `inner` of the message attached at `index` of message `id`: its name, as that
    /// message gives it (made safe by whoever writes it) or, an attached message's, as it is saved
    /// ([`held_save_names`]: a message's file whatever its own name says); and its bytes.
    pub fn attached_file(&self, id: Id, index: usize, inner: usize) -> Result<(String, Arc<Vec<u8>>), CmdError> {
        let m = self.attached_message(id, index)?;
        let a = m.attachments.get(inner).ok_or_else(|| failed!("the attached message has no file {inner}", inner))?;
        Ok((if is_attached_message(a) { held_save_name(&m, inner, a) } else { a.name.clone() }, a.data.clone()))
    }

    /// [`Self::attached_file`] as it is saved: under the name Save All gives it.
    pub fn attached_file_to_save(&self, id: Id, index: usize, inner: usize) -> Result<(String, Arc<Vec<u8>>), CmdError> {
        let m = self.attached_message(id, index)?;
        let a = m.attachments.get(inner).ok_or_else(|| failed!("the attached message has no file {inner}", inner))?;
        Ok((held_save_name(&m, inner, a), a.data.clone()))
    }
}

fn too_large() -> CmdError {
    failed!("the attached message is larger than {mb} MB", mb = MAX_ATTACHED_MESSAGE >> 20)
}

/// An attached message's `bytes` as a message file is opened (#3112): the message read as
/// [`crate::io::parse_unfiled`] reads one, in no folder and filed nowhere. Read as
/// a message whatever the attachment's own name says. Refused past [`MAX_ATTACHED_MESSAGE`].
pub fn message_file(bytes: &[u8]) -> Result<Message, CmdError> {
    if bytes.len() > MAX_ATTACHED_MESSAGE {
        return Err(too_large());
    }
    crate::io::parse_unfiled("message.eml", bytes)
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
    let files = m.listed_attachments().zip(held_save_names(&m)).map(|((i, a), (_, name))| (i, name, a.data.clone())).collect();
    Ok((files, m.parts_cut))
}
