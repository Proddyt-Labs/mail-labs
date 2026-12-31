// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pointer while messages are dragged (#430): the system's own pointers only, chosen by what
//! is under it. Over a folder that takes the messages (or the Calendar, Tasks or People icon of
//! the module bar, #873) it is the ordinary arrow (the drag label
//! beside it and the folder's outline say "drop here"; winit draws neither `Grabbing` nor `Move`
//! as anything but the four-arrow cursor on Windows, and has no drop cursor there); over a folder
//! that refuses them, or anywhere that is no folder, it is the "not allowed" one. An account
//! dragged by its heading (#702) has the same: the arrow over the folder pane, where a line shows
//! where it would go, and "not allowed" anywhere else. Messages carried with the copy key held
//! ([`copy_key`]) over a folder that takes them are copied there, and the pointer says so (#1772).

use egui::{CursorIcon, Id as EguiId};
use mailcraft_model::{Id, Mailbox};

/// What the folder under the pointer wrote this frame: whether it takes the drag (kept by its
/// type, under the null id).
#[derive(Clone, Copy, Default)]
struct OverFolder(Option<bool>);

/// Of the dragged messages, those that are not in `folder` already: what a drop on it moves.
pub(crate) fn movable(mailbox: &Mailbox, dragged: &[Id], folder: Id) -> Vec<Id> {
    dragged.iter().copied().filter(|m| mailbox.message(*m).is_some_and(|m| m.folder != folder)).collect()
}

/// The pointer for a drag: `over_folder` is `Some(takes)` when a folder is under it; `copy`,
/// that messages would be copied there rather than moved.
pub(crate) fn drag_pointer(over_folder: Option<bool>, copy: bool) -> CursorIcon {
    match over_folder {
        Some(true) if copy => CursorIcon::Copy,
        Some(true) => CursorIcon::Default,
        _ => CursorIcon::NotAllowed,
    }
}

/// The key that makes a drop a copy: Ctrl, and Option on a Mac (where Ctrl makes a click the
/// right button's). The calendar's events and the mail list's messages share it.
pub(crate) fn copy_key(modifiers: egui::Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.alt } else { modifiers.ctrl }
}

/// Whether a drop now is a copy: the copy key as the keyboard holds it, or as the button that was
/// let go came with it (which is all a script's drag says).
pub(crate) fn copying(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let let_go = |e: &egui::Event| matches!(e, egui::Event::PointerButton { pressed: false, modifiers, .. } if copy_key(*modifiers));
        copy_key(i.modifiers) || i.events.iter().any(let_go)
    })
}

/// A folder row under the pointer says whether it takes the messages (and the folder pane, that
/// it takes an account dragged in it).
pub(crate) fn note_folder(ctx: &egui::Context, takes: bool) {
    ctx.data_mut(|d| d.insert_temp(EguiId::NULL, OverFolder(Some(takes))));
}

/// At the end of the frame: the pointer for a drag in progress.
pub(crate) fn apply(ctx: &egui::Context) {
    let over = ctx.data_mut(|d| d.remove_temp::<OverFolder>(EguiId::NULL).and_then(|o| o.0));
    let messages = egui::DragAndDrop::has_payload_of_type::<crate::mail_view::MessageDrag>(ctx);
    if messages
        || egui::DragAndDrop::has_payload_of_type::<crate::nav::AccountDrag>(ctx)
        || egui::DragAndDrop::has_payload_of_type::<crate::nav::FolderDrag>(ctx)
    {
        ctx.set_cursor_icon(drag_pointer(over, messages && copying(ctx)));
    }
    // An attachment goes out of the window, not to a folder: the pointer says it is held.
    #[cfg(not(target_arch = "wasm32"))]
    if egui::DragAndDrop::has_payload_of_type::<crate::drag_out::AttachmentDrag>(ctx) {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
    }
}
