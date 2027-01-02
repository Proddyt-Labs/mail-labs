// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `mailbox_encryption.rs` in the browser, which has no mailbox file to encrypt and nowhere to
//! keep a key: nothing is offered, and an encrypted file says what it is when it is opened
//! (`mailcraft_engine::io`).

use egui::Ui;
use serde_json::Value;

use crate::MailApp;
use crate::theme::Tokens;

/// Never made.
pub enum Host {}

#[derive(Default)]
pub(crate) struct State;

impl State {
    pub(crate) fn converting(&self) -> bool {
        false
    }

    pub(crate) fn open(&self) -> bool {
        false
    }

    pub(crate) fn asks_for_a_secret(&self) -> bool {
        false
    }

    pub(crate) fn inspect(&self) -> Value {
        Value::Null
    }
}

/// Whether this frame's input is the owner's own, as in the desktop's.
pub(crate) fn by_owner(app: &MailApp) -> bool {
    !app.driven && !app.control_recent()
}

pub(crate) fn refuse() -> Result<Value, String> {
    Err(tl!("The browser keeps no mailbox file to encrypt").to_string())
}

pub(crate) fn enabled(_: &MailApp) -> bool {
    false
}

pub(crate) fn asked(_: &mut MailApp, _: &str) -> Result<Value, String> {
    refuse()
}

pub(crate) fn poll(_: &mut MailApp, _: &egui::Context) {}

pub(crate) fn show(_: &mut MailApp, _: &egui::Context) {}

pub(crate) fn section(_: &mut MailApp, _: &mut Ui, _: &Tokens) {}
