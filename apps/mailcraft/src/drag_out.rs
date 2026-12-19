// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages dragged out of the window, handed to Windows' own drag: the `.eml` files that
//! `MailApp::take_drag_out` wrote are carried by the pointer to wherever they are let go (the
//! desktop, a folder in Explorer). The OLE drag source is the `drag` crate's: it needs `unsafe`,
//! which this program forbids. The call returns when the files are dropped or the drag is
//! cancelled, so the folder they were written in goes then.

use std::panic::{AssertUnwindSafe, catch_unwind};

use mailcraft_ui_egui::drag_out::Outgoing;

pub fn start(frame: &eframe::Frame, out: Outgoing) {
    let item = drag::DragItem::Files(out.files.clone());
    // No picture: the pointer and the system's own copy label are all that goes along. The crate
    // unwraps in one place; a panic there loses the drag, never the window.
    let started = catch_unwind(AssertUnwindSafe(|| drag::start_drag(frame, item, drag::Image::Raw(Vec::new()), |_, _| {}, drag::Options::default())));
    match started {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!("messages dragged out of the window couldn't be handed to the system: {e}"),
        Err(_) => log::warn!("messages dragged out of the window couldn't be handed to the system: the drag stopped unexpectedly"),
    }
    if let Err(e) = out.remove() {
        log::warn!("messages dragged out of the window couldn't be taken away from the temporary folder now: {e}; they go when the window closes");
    }
}
