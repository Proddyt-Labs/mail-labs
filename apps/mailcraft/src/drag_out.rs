// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages and attachments dragged out of the window, handed to Windows' own drag: the files that
//! `MailApp::take_drag_out` wrote are carried by the pointer to wherever they are let go (the
//! desktop, a folder in Explorer). The OLE drag source is the `drag` crate's: it needs `unsafe`,
//! which this program forbids. The call returns when the files are dropped or the drag is
//! cancelled; after a drop the files stay a while, since a chat program or a terminal may read them
//! only when its message is sent (`mailcraft_ui_egui::drag_out`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_ui_egui::drag_out::{KEEP, Outgoing};

pub fn start(frame: &eframe::Frame, out: Outgoing) {
    let item = drag::DragItem::Files(out.files.clone());
    // A cancelled drag (Esc) is no error to the crate: only this callback is told.
    let dropped = Arc::new(AtomicBool::new(false));
    let told = Arc::clone(&dropped);
    let on_end = move |result: drag::DragResult, _: drag::CursorPosition| told.store(matches!(result, drag::DragResult::Dropped), Ordering::Relaxed);
    // No picture: the pointer and the system's own copy label are all that goes along. The crate
    // unwraps in one place; a panic there loses the drag, never the window.
    let started = catch_unwind(AssertUnwindSafe(|| drag::start_drag(frame, item, drag::Image::Raw(Vec::new()), on_end, drag::Options::default())));
    let handed = match started {
        Ok(Ok(())) => dropped.load(Ordering::Relaxed),
        Ok(Err(e)) => {
            log::warn!("files dragged out of the window couldn't be handed to the system: {e}");
            false
        }
        Err(_) => {
            log::warn!("files dragged out of the window couldn't be handed to the system: the drag stopped unexpectedly");
            false
        }
    };
    // Let go somewhere, they stay for what reads them later. A drag that was cancelled, or that the
    // system never took, leaves nothing to read.
    if handed {
        out.remove_after(KEEP);
    } else if let Err(e) = out.remove() {
        log::warn!("files dragged out of the window couldn't be taken away from the temporary folder now: {e}; they go when the window closes");
    }
}
