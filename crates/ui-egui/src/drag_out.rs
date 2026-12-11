// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages dragged out of the window: when the pointer leaves it with the button still down, the
//! messages being dragged are written as `.eml` files in a folder of their own, for the program
//! to hand to the system's drag (`apps/mailcraft/src/drag_out.rs`), which puts them wherever they
//! are let go: the desktop, a folder in Explorer.

use std::path::PathBuf;

use serde_json::json;

use crate::MailApp;
use crate::mail_view::MessageDrag;

/// The most messages one drag out writes: each is written whole before the drag starts.
const MOST: usize = 20;

/// How far past the window's edge the pointer goes before the drag leaves it, in points: a drag to a
/// folder that grazes the edge stays a drag inside the window.
const EXIT_MARGIN: f32 = 24.0;

/// The start of every drag-out folder's name, in the system's temporary folder.
const PREFIX: &str = "mailcraft-drag-";

/// A drag-out folder this old is a leftover of a run that ended without taking it away (a crash):
/// a running copy keeps its folder only while one drag lasts.
const STALE: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// The folder of this run's drag outs: one for each running copy of the program, so that two never
/// take away each other's files. What a crash left in one (mail) goes with a later sweep once stale.
fn folder() -> PathBuf {
    std::env::temp_dir().join(format!("{PREFIX}{}", std::process::id()))
}

/// Whether `path` is one of this run's drag-out files: let go back over the window, it is gone.
pub fn is_ours(path: &std::path::Path) -> bool {
    path.starts_with(folder())
}

/// Takes away what this run's drag outs left behind, and the drag-out folders of other runs that
/// are stale (never another running copy's).
pub fn sweep() {
    if let Err(e) = remove_folder(&folder()) {
        log::warn!("a drag out's files couldn't be taken away from the temporary folder: {e}");
    }
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        // `mailcraft-drag` alone is the folder of the first builds, which every copy shared.
        if !name.to_string_lossy().starts_with(PREFIX) && name != "mailcraft-drag" {
            continue;
        }
        let stale = entry.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE);
        if stale {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// The files of a drag out, in a folder that is the drag's own: [`Outgoing::remove`] takes it away
/// when the drag is over.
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
}

/// Takes `folder` away; one that is gone already is no failure.
fn remove_folder(folder: &std::path::Path) -> std::io::Result<()> {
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
    /// The messages being dragged, written as `.eml` files, once the pointer has left the window:
    /// the drag inside the window ends there (a drop on a folder is over). None while the pointer
    /// is inside, when no message is dragged, or when none could be written. A message that could
    /// not be written (more than [`MOST`], or one `file.exportMessage` refuses) is left out, and the
    /// status bar says so. Every message is written from what this computer keeps of it, as
    /// `file.exportMessage` does for one the server holds no bytes of; none waits for its server.
    pub fn take_drag_out(&mut self, ctx: &egui::Context) -> Option<Outgoing> {
        let ids = egui::DragAndDrop::payload::<MessageDrag>(ctx)?.0.clone();
        if !pointer_left(ctx) {
            return None;
        }
        egui::DragAndDrop::clear_payload(ctx);
        let folder = folder();
        sweep();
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
            self.status(tl!("Some messages couldn't be dragged out: any beyond the first 20, and those that couldn't be written."));
        }
        if files.is_empty() {
            let _ = std::fs::remove_dir_all(&folder);
            return None;
        }
        Some(Outgoing { folder, files })
    }
}
