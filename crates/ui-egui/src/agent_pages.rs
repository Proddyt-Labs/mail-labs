// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pages of the window an agent is given a picture of (`ui.screenshot`), and the controls'
//! places (`ui.inspect`'s `items`): mail, the calendar, people and tasks, and the dialogs listed
//! here. Nothing else.
//!
//! File and the other dialogs show settings, lists and things the owner typed that an agent reads
//! only on the owner's yes, or never. So does a list or a menu that is open over the window: what
//! it holds isn't known here. A page that is new is refused until somebody lists it. What was on
//! the screen counts from when the picture was asked for until it is taken. The owner's own scripts
//! get every picture.

use egui::{LayerId, Order};

use crate::MailApp;

/// What an agent is told instead.
pub(crate) const NO_PICTURE: &str = "the window shows, or showed while the screenshot was waiting, a page, dialog or open menu that isn't shown to agents (File, rules, accounts and the like), so there is no screenshot. Go back to Mail (`ui.backstage` with `value` false, `ui.closeDialog`) or wait until the owner has closed it, and ask again";

/// The dialogs an agent is given a picture of, by the name `ui.inspect` gives them: about mail,
/// appointments, contacts and tasks, and nothing that a command which asks the owner would read.
pub(crate) const DIALOGS: &[&str] = &[
    "commands",
    "folder",
    "goToDate",
    "moveItems",
    "copyItems",
    "moveContacts",
    "addReminder",
    "followUpDate",
    "delay",
    "sendLater",
    "sendTime",
    "snooze",
    "link",
    "dateTime",
    "wordCount",
    "symbol",
    "find",
    "replace",
    "event",
    "meeting",
    "editEvent",
    "contact",
    "editContact",
    "task",
    "editTask",
    "categories",
    "proposeTime",
    "forwardMeeting",
    "proposals",
    "tracking",
    "searchCalendar",
    "attachItem",
    "businessCard",
    "about",
    "contributors",
    "testers",
];

/// Whether the window is on a page an agent is given no picture of.
pub(crate) fn unlisted(app: &MailApp) -> bool {
    app.ui.backstage
        || app.opening.is_some()
        || app.data_removal.is_some()
        || !app.mailbox_encryption.inspect().is_null()
        || app.dialog.as_ref().is_some_and(|dialog| !DIALOGS.contains(&dialog.name()))
        // A message file from outside the mailbox, which no command reads.
        || app.windows.shows_a_file()
}

/// Whether something is drawn over the window that isn't known here: a list, a menu, a question.
fn over_it(app: &MailApp, ctx: &egui::Context) -> bool {
    let known = |layer: &LayerId| match layer.order {
        // (A tip is about what is under the pointer, on the page that is there.)
        Order::Background | Order::Tooltip => true,
        Order::Middle => {
            *layer == crate::dialogs::scrim_layer()
                || (app.dialog.is_some() && *layer == crate::keys::dialog_layer())
                || *layer == crate::reminders::embedded_layer()
                || app.windows.shown_in(*layer)
        }
        Order::Foreground => *layer == crate::sync_panel::layer(),
        Order::Debug => false,
    };
    ctx.memory(|m| m.layer_ids().any(|layer| m.areas().is_visible(&layer) && !known(&layer)))
}

/// Called in each frame: notes that it has such a page on it.
pub(crate) fn note(app: &mut MailApp, ctx: &egui::Context) {
    if unlisted(app) || over_it(app, ctx) {
        app.unlisted_drawn = Some(app.epoch);
    }
}

/// Whether the frame on the screen has such a page on it.
pub(crate) fn just_drawn(app: &MailApp) -> bool {
    app.unlisted_drawn.is_some_and(|drawn| drawn.saturating_add(1) >= app.epoch)
}
