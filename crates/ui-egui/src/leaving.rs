// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Closing MailCraft while a Send/Receive is under way.
//!
//! What a run does on the server is only known here once its answer is taken in: where a message
//! that was moved is now, that one was sent. A program that goes away before that finds the
//! server changed at its next start: it downloads what was moved a second time, and holds what
//! was being sent, which may have gone. So the run is called off, which it is at its next safe
//! place (a message on its way out goes out whole, a command that moves messages is answered), and
//! what it brings until then is taken in before the mailbox is saved for the last time.

use std::time::Duration;

use mailcraft_model::Id;
use serde_json::json;

use crate::{MailApp, MailRun};

/// How long closing waits, at most, for a run that is telling the server something to get to a safe
/// place: a server that takes longer over one command, or has stopped answering, doesn't keep
/// MailCraft open, and the next run finds out what became of it, as it always has.
pub(crate) const RUN_WAIT: Duration = if cfg!(test) { Duration::from_secs(2) } else { Duration::from_secs(10) };

/// How often it is looked at meanwhile.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

impl MailApp {
    /// Call the runs under way off, and take in what they did until they stopped. One that only
    /// reads isn't waited for: what it didn't bring comes with the next.
    pub(crate) fn end_runs_to_leave(&mut self) {
        self.leaving = true;
        // (A mailbox that isn't kept has nowhere to note it, and a browser tab closes at once.)
        if !self.autosave || cfg!(target_arch = "wasm32") {
            return;
        }
        if self.send_gate.take().is_some() {
            self.session.send_gate_left();
        }
        if self.stoppable() {
            let _ = self.execute("ui.cancelSync", json!({}));
        } else if self.graph_rx.is_some() {
            self.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        } else {
            return;
        }
        let started = mailcraft_time::Stopwatch::start();
        loop {
            self.poll_graph();
            self.poll_sync();
            if !self.running_accounts().iter().any(|account| self.still_telling(*account)) {
                return;
            }
            if started.so_far() >= RUN_WAIT {
                log::warn!("closing: a Send/Receive was still telling the server something after {} s; it isn't waited for", RUN_WAIT.as_secs());
                return;
            }
            // wasm-clock: the browser build returned at the top.
            std::thread::sleep(LOOK_AGAIN);
        }
    }

    /// Whether the run of `account` may have more to say of what it was to tell the server: changes
    /// wait to go, or the owner has done something since it left with some. A move that was taken
    /// back meanwhile doesn't wait here any more, but the server makes it all the same, and only
    /// its answer has it moved back there.
    fn still_telling(&self, account: Id) -> bool {
        self.waiting_to_go(account) > 0 || self.left_with_changes.get(&account).is_some_and(|step| *step != self.session.undo_steps_moved())
    }

    /// The accounts whose mail a run is under way for.
    fn running_accounts(&self) -> Vec<Id> {
        let first = self.sync_rx.as_ref().map(|run| match run {
            MailRun::Imap { account, .. } | MailRun::Jmap { account, .. } | MailRun::Ews { account, .. } => *account,
        });
        let graph = self.graph_rx.as_ref().map(|(account, ..)| *account);
        first.into_iter().chain(graph).chain(self.ews_extra.iter().map(|run| run.account)).collect()
    }
}
