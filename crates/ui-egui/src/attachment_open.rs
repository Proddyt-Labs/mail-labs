// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Attachments opened with the computer's own program for that kind of file, from a received
//! message (#126) or from the message being written.
//!
//! What the sender chose is never trusted: the kind of file decides first
//! ([`mailcraft_engine::opening::verdict`]): programs, scripts, shortcuts, installers, disk
//! images and files of no kind are not opened (the owner can save them); Office files with macros
//! and web pages are asked about first ([`question`]). The host writes the file into a folder of
//! MailCraft's own, under a name made safe, and asks the system to open it
//! ([`Services::open_file`](crate::Services::open_file)). The browser has no such thing: there the
//! file is downloaded instead. Agents can't ask for any of it (`agent::access`).

use mailcraft_engine::opening::{self, Verdict};
use mailcraft_model::{Attachment, Id};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::MailApp;

pub(crate) const OPEN: &str = "mail.openAttachment";
/// Open With… (#288): the same file, with the program the owner picks in the system's own window.
pub(crate) const OPEN_WITH: &str = "mail.openAttachmentWith";
pub(crate) const OPEN_DRAFT: &str = "ui.openDraftAttachment";
/// A picture the message shows in its text, opened (or opened with…) like an attachment (#288).
pub(crate) const OPEN_PICTURE: &str = "ui.openPicture";

/// The attachment the params name: its message, its index and its name.
fn target(app: &MailApp, p: &Value) -> Result<(Id, usize, String), String> {
    // Read as the engine reads it (#553): named wrongly, it is refused, never taken for the selection.
    let id = mailcraft_engine::p::message_strict(p)
        .map_err(|e| e.to_string())?
        .or(app.session.reading())
        .ok_or_else(|| tl!("Select a message first").to_string())?;
    let index = p.get("index").and_then(Value::as_u64).ok_or_else(|| "bad parameters: `index` (number) is required".to_string())?;
    let index = usize::try_from(index).map_err(|_| tl!("The message has no such attachment").to_string())?;
    let m = app.session.mailbox.message(id).ok_or_else(|| tl!("The message isn't there any more").to_string())?;
    let a = m.attachments.get(index).ok_or_else(|| tl!("The message has no such attachment").to_string())?;
    Ok((id, index, a.name.clone()))
}

/// What the owner is asked before an Office file with macros, a web page, Markdown, or a key,
/// certificate or signature is opened; `None`
/// for everything else (it opens, or it is refused, without a question).
pub(crate) fn question(app: &MailApp, p: &Value) -> Option<crate::dialogs::Question> {
    let (message, index, name) = target(app, p).ok()?;
    let (title, text, action) = warning(&name)?;
    let asked = app.session.mailbox.message(message)?.attachments.get(index).map(draft_attachment_identity)?;
    Some(crate::dialogs::Question::new(&title, text, &action, json!({"confirmed": true, "attachmentAsked": asked})))
}

/// Whether the yes in `p` was given for another file than the one `index` now names in `message`
/// (one before it was removed while the question was open, and the files moved up).
fn asked_about_another(app: &MailApp, p: &Value, message: Id, index: usize) -> bool {
    let Some(asked) = p.get("attachmentAsked") else { return false };
    let now = app.session.mailbox.message(message).and_then(|m| m.attachments.get(index)).map(draft_attachment_identity);
    now.as_ref() != Some(asked)
}

fn warning(name: &str) -> Option<(String, String, String)> {
    let shown = opening::file_name(name);
    let why = match opening::verdict(name) {
        Verdict::Macros => tl!("Files like this can carry macros, which run as programs do. Open it only if you know who sent it and expect it."),
        Verdict::Scripts => {
            tl!("Pages like this open in the browser, where scripts in them run. Open it only if you know who sent it and expect it.")
        }
        Verdict::Active => tl!(
            "Programs that open files like this act on what is in them: they can show web content in it, or take in the keys and certificates it holds. Open it only if you know who sent it and expect it."
        ),
        Verdict::Open | Verdict::Blocked => return None,
    };
    let text = crate::i18n::fmt(tl!("Open {name}? {why}"), &[("name", &shown), ("why", why)]);
    Some((tl!("Opening Mail Attachment").to_string(), text, tl!("Open").to_string()))
}

fn draft_target<'a>(app: &'a MailApp, p: &Value) -> Result<&'a Attachment, String> {
    let id = mailcraft_engine::p::id_strict(p, "compose")
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "bad parameters: `compose` (number) is required".to_string())?;
    let index = p.get("index").and_then(Value::as_u64).ok_or_else(|| "bad parameters: `index` (number) is required".to_string())?;
    let draft = app.session.composing_by_id(id).ok_or_else(|| tl!("The draft isn't open any more").to_string())?;
    let index = usize::try_from(index).ok();
    index.and_then(|index| draft.attachments.get(index)).ok_or_else(|| tl!("The message has no such attachment").to_string())
}

/// Bind the question to the name and bytes it asked about, even if the draft (or the message) is
/// edited while the question is open. A stored attachment already has the digest of its bytes.
fn draft_attachment_identity(attachment: &Attachment) -> Value {
    let digest = match attachment.kept.filter(|_| attachment.data.is_empty()) {
        Some(reference) => reference.sha256,
        None => Sha256::digest(attachment.data.as_slice()).into(),
    };
    json!([attachment.name, digest])
}

pub(crate) fn draft_question(app: &MailApp, p: &Value) -> Option<crate::dialogs::Question> {
    let attachment = draft_target(app, p).ok()?;
    let (title, text, action) = warning(&attachment.name)?;
    Some(crate::dialogs::Question::new(
        &title,
        text,
        &action,
        json!({"confirmed": true, "draftAttachmentAsked": draft_attachment_identity(attachment)}),
    ))
}

/// What the owner is told when an attachment isn't opened on Linux or a BSD because neither
/// program that says what kind of file it is (`gio`, `kmimetypefinder`) is installed: the host
/// opens a file only once the desktop has said it is the kind its name says.
pub fn no_kind_teller_text() -> String {
    tl!("To open an attachment, MailCraft first asks the desktop what kind of file it is, and neither gio (from GLib) nor kmimetypefinder (from KDE) is installed. Install one of them, or save the attachment with Save As.").to_string()
}

/// What the owner is told when an attachment of a kind whose name has several types (a `.png`
/// can be two kinds of picture) isn't opened from the Flatpak sandbox: the computer outside types
/// it again, and may tell them apart by what is in the file.
pub fn sandbox_kind_text() -> String {
    tl!("This copy of MailCraft runs in a Flatpak sandbox, where it can't make sure that a file of this kind opens with the right program. Save it with Save As and open it yourself.").to_string()
}

/// `mail.openAttachment` from the window, the control channel or a test.
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    match id {
        OPEN => Some(open(app, p, false)),
        OPEN_WITH => Some(open(app, p, true)),
        OPEN_DRAFT => Some(open_draft(app, p)),
        OPEN_PICTURE => Some(open_picture(app, p)),
        _ => None,
    }
}

fn open(app: &mut MailApp, p: &Value, with: bool) -> Result<Value, String> {
    let (message, index, name) = target(app, p)?;
    if asked_about_another(app, p, message, index) {
        return Err(tl!("Nothing was done: what you were asked about has changed since. Ask again.").into());
    }
    let file = checked_file(&name, p, false)?;
    // (Before the file is read: a system with no window to pick a program in opens nothing.)
    check_with(app, with)?;
    let bytes = app.session.read_attachment(message, index).map_err(|e| e.to_string())?;
    handoff(app, file, &bytes, false, with)
}

/// What the owner is told when Open With… is asked where the system has no window for it.
fn check_with(app: &MailApp, with: bool) -> Result<(), String> {
    if with && app.services.open_file_with.is_none() {
        return Err(tl!("This system has no window to pick the program a file opens with.").into());
    }
    Ok(())
}

/// `ui.openPicture`: a picture a message shows in its text, opened with the computer's program for
/// pictures, or (`"with": true`) with the program the owner picks. Its bytes and name are read as
/// Save Picture As reads them (a PNG, JPEG, GIF or WebP by its own bytes, never what its name says),
/// and it is written and opened as an attachment is: a picture is never opened as anything but a
/// picture.
fn open_picture(app: &mut MailApp, p: &Value) -> Result<Value, String> {
    let with = p.get("with").and_then(Value::as_bool).unwrap_or(false);
    // The window asks first ([`picture_question`]) and its yes says so; any other caller says so itself.
    if picture_decrypted(app, p) && p.get("confirmed").and_then(Value::as_bool) != Some(true) {
        return Err("bad parameters: a picture of an Encrypted message is asked about first; `\"confirmed\": true` says the owner said yes".into());
    }
    let mut named = p.clone();
    if let Some(map) = named.as_object_mut() {
        map.remove("with");
        map.remove("confirmed");
        map.remove("quote");
    }
    let (bytes, file) =
        mailcraft_engine::cmd::mail::save_picture::picture_file(&app.session, &named).map_err(|e| e.in_lang(crate::i18n::current()))?;
    check_with(app, with)?;
    handoff(app, file, &bytes, false, with)
}

/// Whether the picture `ui.openPicture`'s params name is shown in an Encrypted message: the
/// message they name (`id`), else the one in view. Opening it writes the picture, decrypted, into
/// the folder of opened files. A message named wrongly counts as one (it is asked about). A
/// picture of the original quoted below the message being written (`"quote": true`) goes only by
/// what the quote keeps of its original, whether or not that is still here and whatever is in
/// view; with no quote to say, it counts as one too.
fn picture_decrypted(app: &MailApp, p: &Value) -> bool {
    if p.get("quote").and_then(Value::as_bool) == Some(true) {
        return app.session.compose.as_ref().and_then(|c| c.quote.as_ref()).is_none_or(|q| q.encrypted);
    }
    let id = match mailcraft_engine::p::id_strict(p, "id") {
        Ok(named) => named.or(app.session.reading()),
        Err(_) => return true,
    };
    id.and_then(|id| app.session.mailbox.message(id)).is_some_and(|m| app.session.stored_encrypted(m))
}

/// What the owner is asked before a picture of an Encrypted message is opened, or opened with…:
/// that a decrypted copy of it is left on this computer. `None` for any other picture.
pub(crate) fn picture_question(app: &MailApp, p: &Value) -> Option<crate::dialogs::Question> {
    if !picture_decrypted(app, p) {
        return None;
    }
    Some(crate::dialogs::Question::new(
        tl!("Open Picture"),
        tl!("This picture is in an Encrypted message. To open it, MailCraft leaves a decrypted copy of it on this computer, in its folder of opened files, until it can delete it, usually when MailCraft quits. Open it anyway?").to_string(),
        tl!("Open"),
        json!({"confirmed": true}),
    ))
}

fn open_draft(app: &mut MailApp, p: &Value) -> Result<Value, String> {
    let attachment = draft_target(app, p)?;
    let file = checked_file(&attachment.name, p, true)?;
    if p.get("draftAttachmentAsked").is_some_and(|asked| *asked != draft_attachment_identity(attachment)) {
        return Err(tl!("Nothing was done: what you were asked about has changed since. Ask again.").into());
    }
    let read = app.session.attachment_reader(attachment).map_err(|e| e.to_string())?;
    let bytes = read().map_err(|e| e.to_string())?;
    handoff(app, file, &bytes, true, false)
}

fn checked_file(name: &str, p: &Value, draft: bool) -> Result<String, String> {
    let verdict = opening::verdict(name);
    if verdict == Verdict::Blocked {
        return Err(if draft {
            let shown: String = opening::file_name(name).chars().take(60).collect();
            crate::i18n::fmt(tl!("MailCraft can't open {name} because of its file type."), &[("name", &shown)])
        } else {
            opening::blocked_message(name)
        });
    }
    // The window asks first ([`question`]) and its yes says so; any other caller says so itself.
    if verdict.asks() && p.get("confirmed").and_then(Value::as_bool) != Some(true) {
        return Err("bad parameters: this kind of file is asked about first; `\"confirmed\": true` says the owner said yes".into());
    }
    Ok(opening::file_name(name))
}

fn handoff(app: &mut MailApp, file: String, bytes: &[u8], draft: bool, with: bool) -> Result<Value, String> {
    if with {
        let open_file_with = app
            .services
            .open_file_with
            .as_ref()
            .ok_or_else(|| tl!("This system has no window to pick the program a file opens with.").to_string())?;
        open_file_with(&file, bytes)?;
        app.status(crate::i18n::fmt(tl!("Opening {name}"), &[("name", &file)]));
        return Ok(json!({"name": file, "opened": true}));
    }
    if let Some(open_file) = &app.services.open_file {
        open_file(&file, bytes)?;
        app.status(crate::i18n::fmt(tl!("Opening {name}"), &[("name", &file)]));
        return Ok(json!({"name": file, "opened": true}));
    }
    // The browser opens nothing of the computer's: the file is downloaded instead.
    if let Some(download) = &app.services.download {
        download(&file, bytes)?;
        app.status(crate::i18n::fmt(tl!("Downloaded {name}"), &[("name", &file)]));
        return Ok(json!({"name": file, "downloaded": true}));
    }
    Err(if draft { tl!("Attachments can't be opened here.") } else { tl!("Attachments can't be opened here: save it with Save As instead.") }.into())
}

#[cfg(test)]
mod tests;
