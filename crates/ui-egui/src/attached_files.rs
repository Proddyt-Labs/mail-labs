// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files inside an attached message (#3026), from the menu of the attached message's own
//! chip: Files in This Message, with each file's Open, Open With… and Save As…, and Save All Files
//! in This Message…. Each runs the command an agent runs (`mail.openAttachment`, `mail.saveAttachment`
//! with `inner`; `mail.saveAllAttachments` with `index`), so a program inside is refused and a
//! macro file asked about as any attachment is.
//!
//! The listing is read from the attached message's bytes once for those bytes, not every frame a
//! menu stays open, nor each time a Send/Receive changes the mailbox while it is open. The names
//! are the sender's: each is shown as the file is saved, never as written (a right-to-left
//! override can make `fdp.exe` read as `exe.pdf`), its kind kept when it is cut short.

use std::collections::HashMap;
use std::sync::Arc;

use egui::Ui;
use mailcraft_engine::CmdError;
use mailcraft_engine::cmd::mail::attached::{AttachedFile, AttachedFiles, is_attached_message};
use mailcraft_model::{ContentRef, Id, Message};
use serde_json::json;

use crate::MailApp;

/// Most characters of a file's name shown in the menu.
const MAX_SHOWN: usize = 60;

/// The tallest the list of files grows before it scrolls, in points.
pub(crate) const MENU_HEIGHT: f32 = 320.0;

/// Which bytes an attachment has: those kept outside memory, by their hash, or the buffer that
/// holds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Bytes {
    Kept(ContentRef),
    Held { at: usize, len: usize },
}

/// What a listing was read from: the mailbox (by its opening), the message, the attachment and
/// its bytes.
pub(crate) type Read = (u64, Id, usize, Bytes);

/// The listing last read, the mailbox version it was read at, and the files (or why they couldn't
/// be read). One that was read stands while its bytes do; one that couldn't be is tried again
/// once the mailbox changes (its bytes may have come since).
pub(crate) type Listing = Option<(Read, u64, Result<AttachedFiles, CmdError>)>;

/// What attached messages that came with no name of their own before #3112 (`message.eml`) are
/// shown as, read once for their bytes: their subject, or `None` when they have none. `Err` when
/// they couldn't be read, with the mailbox version that was at: they are read again once the
/// mailbox changes, as [`Listing`] is (their bytes may have come since).
pub(crate) type Names = std::collections::HashMap<Read, Result<Option<String>, u64>>;

/// The names the attached messages among `files` of `m` are shown by, by their index: each as it
/// is saved, and two that read alike numbered beside the message's other files, as they are saved
/// (#3112).
pub(crate) fn message_names(app: &mut MailApp, m: &Message, files: &[(usize, &mailcraft_model::Attachment)]) -> HashMap<usize, String> {
    let own: Vec<(usize, String)> = files
        .iter()
        .filter(|(_, a)| is_attached_message(a))
        .map(|(i, a)| (*i, mailcraft_engine::cmd::mail::attached::message_save_name(&shown_name(app, m.id, *i, a))))
        .collect();
    let names: Vec<String> = own.iter().map(|(_, name)| name.clone()).collect();
    let others: Vec<String> =
        m.listed_attachments().filter(|(_, a)| !is_attached_message(a)).map(|(_, a)| mailcraft_engine::opening::save_name(&a.name)).collect();
    own.into_iter().map(|(i, _)| i).zip(mailcraft_engine::cmd::mail::attached::numbered(&names, &others)).collect()
}

/// Most attached messages' names kept read at once, past which those of messages other than the one
/// asked about go. As many as every window and the reading pane can show together, at the most parts
/// the reader takes of a message (1000): with room for fewer, names in view would push one another
/// out, and each be read again in every frame.
pub(crate) const MAX_NAMES: usize = (crate::windows::MAX_WINDOWS + 1) * 1000;

/// The name attachment `a` (number `index` of message `id`) is shown under. An attached message
/// still named `message.eml` goes by its subject, as one is named since #3112: read from its
/// bytes once for those bytes, and not written back. Any other as it is named.
pub(crate) fn shown_name(app: &mut MailApp, id: Id, index: usize, a: &mailcraft_model::Attachment) -> String {
    if a.name != "message.eml" || !is_attached_message(a) {
        return a.name.clone();
    }
    let Some(key) = read_from(app, id, index) else { return a.name.clone() };
    let rev = app.session.rev();
    match app.attached_names.get(&key) {
        Some(Ok(known)) => return known.clone().unwrap_or_else(|| a.name.clone()),
        Some(Err(at)) if *at == rev => return a.name.clone(),
        _ => {}
    }
    if app.attached_names.len() >= MAX_NAMES {
        app.attached_names.retain(|(_, message, _, _), _| *message == id);
    }
    let read = app.session.attached_message_name(id, index).map_err(|_| rev);
    app.attached_names.insert(key, read.clone());
    read.ok().flatten().unwrap_or_else(|| a.name.clone())
}

/// Whether attachment `index` of message `id` is an attached message.
pub(crate) fn is_attached(app: &MailApp, id: Id, index: usize) -> bool {
    app.session.mailbox.message(id).and_then(|m| m.attachments.get(index)).is_some_and(is_attached_message)
}

/// What attachment `index` of message `id` is read from now.
fn read_from(app: &MailApp, id: Id, index: usize) -> Option<Read> {
    let a = app.session.mailbox.message(id)?.attachments.get(index)?;
    let bytes = match a.kept {
        Some(kept) => Bytes::Kept(kept),
        None => Bytes::Held { at: Arc::as_ptr(&a.data).addr(), len: a.data.len() },
    };
    Some((app.session.openings(), id, index, bytes))
}

/// The files inside attachment `index` of message `id`, read once for its bytes (or why they
/// can't be, said in the interface's language where it is shown).
pub(crate) fn listing(app: &mut MailApp, id: Id, index: usize) -> Result<AttachedFiles, CmdError> {
    let from = read_from(app, id, index);
    let rev = app.session.rev();
    if let Some((at, read_at, files)) = &app.attached_files
        && from.is_some_and(|from| *at == from)
        && (files.is_ok() || *read_at == rev)
    {
        return files.clone();
    }
    let files = app.session.attached_files(id, index);
    if let Some(from) = from {
        app.attached_files = Some((from, rev, files.clone()));
    }
    files
}

/// The name a file inside is shown by: the one it is saved under, cut short in the middle so
/// that its kind still shows.
pub(crate) fn shown(f: &AttachedFile) -> String {
    let name = f.saved.clone();
    if name.chars().count() <= MAX_SHOWN {
        return name;
    }
    let kind = match name.rsplit_once('.') {
        Some((_, ext)) if !ext.is_empty() && ext.chars().count() <= 16 => format!(".{ext}"),
        _ => String::new(),
    };
    let keep = MAX_SHOWN.saturating_sub(kind.chars().count() + 1);
    let stem: String = name.chars().take(keep).collect();
    format!("{}…{kind}", stem.trim_end_matches(['.', ' ']))
}

/// The entries an attached message's chip menu adds: greyed when it lists no file, or can't be
/// read (the reason shown on hover).
pub(crate) fn menu(ui: &mut Ui, app: &mut MailApp, id: Id, index: usize) {
    let files = listing(app, id, index);
    let any = files.as_ref().is_ok_and(|f| !f.is_empty());
    let inner = ui.add_enabled_ui(any, |ui| {
        ui.menu_button(tl!("Files in This Message"), |ui| {
            // (A menu doesn't scroll by itself: the last of many files would be off the screen.)
            egui::ScrollArea::vertical().max_height(MENU_HEIGHT).show(ui, |ui| {
                for f in files.iter().flat_map(|f| f.iter()) {
                    let entry = ui.menu_button(shown(f), |ui| {
                        let params = json!({"id": id, "index": index, "inner": f.inner});
                        crate::widgets::mi(ui, app, "Open", "mail.openAttachment", params.clone());
                        // (Only where the system has a window to pick the program in, #288.)
                        if app.services.open_file_with.is_some() {
                            crate::widgets::mi(ui, app, "Open With…", crate::attachment_open::OPEN_WITH, params.clone());
                        }
                        crate::widgets::mi(ui, app, "Save As…", "mail.saveAttachment", params);
                    });
                    // One the keyboard comes to is brought into sight (benandez on #3078).
                    if entry.response.gained_focus() {
                        entry.response.scroll_to_me(None);
                    }
                    // The whole name it is saved under.
                    entry.response.on_hover_text(f.saved.as_str());
                }
            });
            // Files past what the reader takes of a message aren't in the list (#3139).
            if files.as_ref().is_ok_and(|f| f.cut) {
                ui.separator();
                ui.add(
                    egui::Label::new(egui::RichText::new(tl!("The message has more parts than MailCraft reads: some files may be missing.")).weak())
                        .wrap(),
                );
            }
        });
    });
    match &files {
        Err(why) => {
            inner.response.on_disabled_hover_text(why.in_lang(crate::i18n::current()));
        }
        Ok(list) if list.is_empty() && list.cut => {
            inner.response.on_disabled_hover_text(tl!("The message has more parts than MailCraft reads: some files may be missing."));
        }
        Ok(list) if list.is_empty() => {
            inner.response.on_disabled_hover_text(tl!("The attached message has no files"));
        }
        Ok(_) => {}
    }
    ui.add_enabled_ui(any, |ui| {
        crate::widgets::mi(ui, app, "Save All Files in This Message…", "mail.saveAllAttachments", json!({"id": id, "index": index}));
    });
}

#[cfg(test)]
#[path = "attached_files_tests.rs"]
mod tests;
