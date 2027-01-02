// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages and attachments dragged out of the window: when the pointer leaves it with the button
//! still down, the messages being dragged are written as `.eml` files, an attachment as the file it
//! is (#626), in a folder of the drag's own, for the program to hand to the system's drag (`apps/mailcraft/src/drag_out.rs`), which puts them
//! wherever they are let go: the desktop, a folder in Explorer, a chat program or a terminal.
//!
//! Explorer copies a file while it is let go, but a chat program or a terminal often reads it only
//! later (when the message is sent, or the path typed in is read): so a drag's files stay a while
//! after the drop ([`KEEP`]), then go by themselves, or when the window closes before that.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use mailcraft_model::Id;
use serde_json::json;

use crate::MailApp;
use crate::mail_view::MessageDrag;
use crate::own_temp::{self, TempPlace};

/// Whether the program hands what leaves the window to the system's drag: on Windows only so far.
/// Elsewhere an attachment isn't picked up, since there is nowhere inside the window to let it go.
/// (The tests draw the window as it is on Windows.)
pub(crate) const HANDED_OVER: bool = cfg!(any(windows, test));

/// An attachment being dragged: attachment `index` of message `id`. Let go outside the window, it
/// is the file Save As writes ([`MailApp::take_drag_out`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AttachmentDrag {
    pub id: Id,
    pub index: usize,
    /// `mail.saveAttachment`'s parameters with what they were chosen from, so that a file that
    /// takes this one's place while it is held never goes out for it ([`crate::attachment_open::bind`]).
    chosen: serde_json::Value,
}

impl AttachmentDrag {
    /// The attachment as it is now, picked up.
    pub(crate) fn new(app: &MailApp, id: Id, index: usize) -> AttachmentDrag {
        AttachmentDrag { id, index, chosen: crate::attachment_open::bind(app, &json!({"id": id, "index": index})) }
    }
}

/// What is being dragged out of the window.
enum Dragged {
    Messages(Vec<Id>),
    Attachment(AttachmentDrag),
}

/// How long a drag's files stay after the drop: what they were let go on may read them only when the
/// message there is sent. Then they go by themselves ([`Outgoing::remove_after`]), or before that
/// when the window closes ([`sweep`]).
pub const KEEP: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// How long to wait before a drag's files are tried again, when they couldn't be taken away at the
/// end of [`KEEP`]: a program was holding one just then.
#[cfg(not(target_arch = "wasm32"))]
const AGAIN: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The most messages one drag out writes: each is written whole before the drag starts.
const MOST: usize = 20;

/// How far past the window's edge the pointer goes before the drag leaves it, in points: a drag to a
/// folder that grazes the edge stays a drag inside the window.
const EXIT_MARGIN: f32 = 24.0;

/// The start of every drag-out folder's name, in the system's temporary folder.
const PREFIX: &str = "mailcraft-drag-";

/// The folders of this run's drag outs, each made new for one drag ([`TempPlace::folder`]).
static FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn folders() -> MutexGuard<'static, Vec<PathBuf>> {
    FOLDERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `path` is one of this run's drag-out files: let go back over the window, it is gone.
pub fn is_ours(path: &Path) -> bool {
    folders().iter().any(|folder| path.starts_with(folder))
}

/// Whether `name` is a drag-out folder's: one made now, or by an earlier version (which named it
/// by the number of its process, and the first builds `mailcraft-drag` alone).
pub(crate) fn is_drag_folder(name: &str) -> bool {
    let by_process = |rest: &str| (1..=10).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_digit());
    own_temp::is_made(name, PREFIX) || name == "mailcraft-drag" || name.strip_prefix(PREFIX).is_some_and(by_process)
}

/// Takes away what this run's drag outs left behind, and the drag-out folders of other runs that
/// are stale (never another running copy's, nor anyone else's).
pub fn sweep() {
    for folder in folders().iter() {
        if let Err(e) = remove_folder(folder) {
            log::warn!("a drag out's files couldn't be taken away from the temporary folder: {e}");
        }
    }
    TempPlace::system().sweep(is_drag_folder);
}

/// The files of a drag out, in a folder that is the drag's own. It stays after the drop, for what
/// reads its files later ([`Outgoing::remove_after`]); [`Outgoing::remove`] takes it away at once,
/// when the drag was cancelled or the system could not take it.
pub struct Outgoing {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
}

impl Outgoing {
    /// The folder and what is in it, once the system is done with the files. What can't be taken
    /// away now (a file the system still holds) goes with the sweep when the window closes, else
    /// with one at the next start once stale ([`sweep`]).
    pub fn remove(self) -> std::io::Result<()> {
        remove_folder(&self.folder)
    }

    /// Takes the folder away once `delay` has gone by, on a thread of its own: it needs neither
    /// another drag nor a frame (the window may be hidden), and a clock set forward or back
    /// changes nothing. While a program holds one of the files it is tried again, every [`AGAIN`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn remove_after(self, delay: std::time::Duration) {
        self.remove_after_or_again(delay, AGAIN);
    }

    /// [`Self::remove_after`], tried again every `again` until the folder is gone.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn remove_after_or_again(self, delay: std::time::Duration, again: std::time::Duration) {
        let waiting = std::thread::Builder::new().name("drag-out".into()).spawn(move || {
            std::thread::sleep(delay);
            let mut said = false;
            while let Err(e) = remove_folder(&self.folder) {
                if !said {
                    log::warn!("a drag out's files couldn't be taken away from the temporary folder now: {e}; they are tried again until they go");
                    said = true;
                }
                std::thread::sleep(again);
            }
        });
        if let Err(e) = waiting {
            log::warn!("a drag out's files stay in the temporary folder until the window closes: {e}");
        }
    }
}

/// Takes `folder` away; one that is gone already is no failure. Of a link, only the link goes.
fn remove_folder(folder: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether the button is down with the pointer clearly out of the window: [`EXIT_MARGIN`] past its
/// edge. A pointer no longer known to the window is not taken as out (Windows goes on reporting it
/// while the button is down), so a graze never turns a move to a folder into a drag out.
fn pointer_left(ctx: &egui::Context) -> bool {
    let window = ctx.content_rect().expand(EXIT_MARGIN);
    ctx.input(|i| i.pointer.primary_down() && i.pointer.latest_pos().is_some_and(|p| !window.contains(p)))
}

impl MailApp {
    /// What is being dragged, written as files, once the pointer has left the window: messages as
    /// `.eml` files, an attachment as the file it is. The drag inside the window ends there (a drop
    /// on a folder is over). None while the pointer is inside, when neither is dragged, or when
    /// nothing could be written. A message that could
    /// not be written (more than [`MOST`], or one `file.exportMessage` refuses) is left out, and the
    /// status bar says so. Every message is written from what this computer keeps of it, as
    /// `file.exportMessage` does for one the server holds no bytes of; none waits for its server.
    pub fn take_drag_out(&mut self, ctx: &egui::Context) -> Option<Outgoing> {
        self.take_drag_out_in(&TempPlace::system(), ctx)
    }

    /// [`MailApp::take_drag_out`], with its folder in `temp`.
    pub(crate) fn take_drag_out_in(&mut self, temp: &TempPlace, ctx: &egui::Context) -> Option<Outgoing> {
        let dragged = match egui::DragAndDrop::payload::<MessageDrag>(ctx) {
            Some(messages) => Dragged::Messages(messages.0.clone()),
            None => Dragged::Attachment(egui::DragAndDrop::payload::<AttachmentDrag>(ctx)?.as_ref().clone()),
        };
        if !pointer_left(ctx) {
            return None;
        }
        egui::DragAndDrop::clear_payload(ctx);
        temp.sweep(is_drag_folder);
        // A folder of this drag's own (the files of earlier drags may still be read where they were
        // let go), made for the owner alone: whole messages are written in it.
        let folder = match temp.folder(PREFIX) {
            Ok(made) => made.keep(),
            Err(e) => {
                log::warn!("a folder for what is dragged out of the window couldn't be made: {e}");
                match dragged {
                    Dragged::Messages(_) => self.say_messages_left_out(),
                    Dragged::Attachment(_) => self.say_attachment_left_out(),
                }
                return None;
            }
        };
        folders().push(folder.clone());
        let files = match dragged {
            Dragged::Messages(ids) => self.write_messages(&folder, &ids),
            Dragged::Attachment(attachment) => self.write_attachment(&folder, attachment),
        };
        if files.is_empty() {
            let _ = std::fs::remove_dir_all(&folder);
            return None;
        }
        Some(Outgoing { folder, files })
    }

    /// Messages `ids` as `.eml` files in `folder`, each in a folder of its own.
    fn write_messages(&mut self, folder: &Path, ids: &[Id]) -> Vec<PathBuf> {
        let mut left_out = false;
        let mut files = Vec::new();
        for (n, id) in ids.iter().enumerate() {
            if n >= MOST {
                left_out = true;
                break;
            }
            let Some(message) = self.session.mailbox.message(*id) else { continue };
            // Written at once from what is kept here, never after the server's copy: a message of an
            // Exchange, Microsoft or JMAP account keeps no bytes it came as, and the drag can't wait.
            let name = mailcraft_engine::cmd::file::eml_name(message);
            // A folder for each, so that two messages with one subject keep both names.
            let dir = folder.join(n.to_string());
            if std::fs::create_dir_all(&dir).is_err() {
                left_out = true;
                continue;
            }
            let path = dir.join(name);
            if self.session.run("file.exportMessage", &json!({"id": id, "path": path.to_string_lossy()})).is_ok() {
                files.push(path);
            } else {
                left_out = true;
            }
        }
        if left_out {
            self.say_messages_left_out();
        }
        files
    }

    /// The attachment as the file it is in `folder`, as `mail.saveAttachment` writes it: under the
    /// name Save As offers, made safe, and marked as from the Internet. Written at once from what is
    /// kept here: one whose content hasn't come from its server yet isn't, nor one that was removed or
    /// replaced while it was held, and the status bar says so.
    fn write_attachment(&mut self, folder: &Path, AttachmentDrag { id, index, chosen: mut params }: AttachmentDrag) -> Vec<PathBuf> {
        let same = crate::attachment_open::still_asked(self, &mut params).is_ok();
        let name = self.session.mailbox.message(id).and_then(|m| m.attachments.get(index)).map(|a| self.session.attachment_save_name(id, index, a));
        if let Some(name) = name
            && same
            && std::fs::create_dir_all(folder).is_ok()
        {
            let path = folder.join(name);
            params["path"] = json!(path.to_string_lossy());
            if self.session.run("mail.saveAttachment", &params).is_ok() {
                return vec![path];
            }
        }
        self.say_attachment_left_out();
        Vec::new()
    }

    fn say_messages_left_out(&mut self) {
        self.status(tl!("Some messages couldn't be dragged out: any beyond the first 20, and those that couldn't be written."));
    }

    fn say_attachment_left_out(&mut self) {
        self.status(tl!("The attachment couldn't be dragged out: its file couldn't be read or written."));
    }
}
