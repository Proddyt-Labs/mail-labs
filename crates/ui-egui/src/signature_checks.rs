// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Large messages' Digital signatures, checked on threads of their own (#3328):
//! the engine says which messages wait for that ([`mailcraft_engine::Session::digital_signature_waits`]),
//! makes the job and judges whether its answer still counts; this runs it. A small message is
//! checked as it is drawn, and so is every message in the browser.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use mailcraft_engine::SignatureChecked;
use mailcraft_model::Id;
use mailcraft_model::digital_signature::DigitalSignature;

use crate::MailApp;

/// How often the window looks again while a message is being checked.
const POLL: Duration = Duration::from_millis(100);
/// How many checks run at once for the message the owner reads: the one it may have to wait for is
/// a row's of the list, or that of the message read before.
pub(crate) const FOR_THE_PANE: usize = 2;
/// How many for a row of the list: one, and none while the pane's runs.
pub(crate) const FOR_A_ROW: usize = 1;
/// The stack of such a thread: reading a message's HTML takes what it does on the main one.
const STACK: usize = 8 * 1024 * 1024;

/// The checks under way: each message, the job's token, and where its answer comes.
pub(crate) type Running = Vec<(Id, u64, Receiver<SignatureChecked>)>;

/// What there is to show of a message's Digital signature.
pub(crate) enum Signature {
    /// It is being checked: nothing is known of it yet.
    Checking,
    /// What the check found; `None`: the message isn't Digitally signed.
    Checked(Option<Arc<DigitalSignature>>),
}

impl MailApp {
    /// The checks that have ended are taken into the engine; the window looks again soon while
    /// any is under way.
    pub(crate) fn tick_signature_checks(&mut self, ctx: &egui::Context) {
        if self.signature_checks.is_empty() {
            return;
        }
        for (id, token, rx) in std::mem::take(&mut self.signature_checks) {
            match rx.try_recv() {
                Ok(checked) => self.session.finish_signature_check(id, token, Some(checked)),
                // The thread went without an answer.
                Err(TryRecvError::Disconnected) => self.session.finish_signature_check(id, token, None),
                Err(TryRecvError::Empty) => {
                    self.signature_checks.push((id, token, rx));
                    continue;
                }
            }
            ctx.request_repaint();
        }
        if !self.signature_checks.is_empty() {
            ctx.request_repaint_after(POLL);
        }
    }

    /// What there is to show of message `id`'s Digital signature: its check begins, on a thread,
    /// when it waits for one and fewer than `at_most` are under way.
    pub(crate) fn signature_of(&mut self, ctx: &egui::Context, id: Id, at_most: usize) -> Signature {
        if !self.session.digital_signature_waits(id) {
            return Signature::Checked(self.session.digital_signature(id));
        }
        if self.signature_checks.len() < at_most
            && let Some(job) = self.session.begin_signature_check(id)
        {
            let token = job.token;
            let (tx, rx) = std::sync::mpsc::channel();
            let repaint = ctx.clone();
            let spawned = std::thread::Builder::new().name("signature-check".into()).stack_size(STACK).spawn(move || {
                let _ = tx.send(job.check());
                repaint.request_repaint();
            });
            if let Err(e) = spawned {
                log::warn!("a Digital signature is checked on the window's thread: {e}");
                return Signature::Checked(self.session.digital_signature(id));
            }
            self.signature_checks.push((id, token, rx));
        }
        ctx.request_repaint_after(POLL);
        Signature::Checking
    }
}
