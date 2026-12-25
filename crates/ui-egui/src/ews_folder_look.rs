// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder on screen of an Exchange server account brought up to date (Q15): Outlook's cached
//! mode gives the folder the owner selects the first turn, and so does this.
//!
//! - **A folder that comes on screen** is read by itself, quietly: a light run of its account
//!   (the Inbox and that folder, [`mailcraft_engine::cmd::ews_mail::ews_mail_request`]) starts
//!   [`SETTLE_MS`] after the selection settles, so that arrowing through the folder pane starts
//!   nothing for each folder passed over. The same folder isn't read so again within
//!   [`AGAIN_MS`]; Send/Receive reads it whenever the owner asks.
//! - **Never behind the owner's back where they said no**: nothing while working offline or with
//!   Send/Receive by itself off (`syncMinutes` 0), and nothing asked: only with a password in
//!   memory or with the operating system, none the server turned down, and no certificate
//!   question waiting.
//! - **One run at a time**: while a Send/Receive, a round waiting its turn, a sign-in, the
//!   calendar's job or a run beside the first is under way, the folder waits; when a run of every
//!   folder of its own account is under way, that run reads it next
//!   ([`crate::ews_mail::EwsJob::on_screen`]), and nothing more is started for it. A run of its
//!   account that doesn't read it (a light one, the Inbox pass, one that only goes up) is waited for.
//!   Should that run end without having read it (stopped early, or the folder past the most a run
//!   reads), it is read by itself after (#2367 review).
//! - **It gives way**: a change the owner makes meanwhile calls it off quietly, to go up first
//!   the way any change does, and the folder is read after; a Send/Receive asked for meanwhile
//!   calls it off and starts the moment it has stopped, never "already running" (#2367 review).
//! - **Quiet**: no row in Send/Receive Progress, nothing in the status line, and it is no round
//!   (the next round comes when it would have). What went wrong goes to the log as a round's does.
//! - An online archive's folders have their own read ([`MailApp::archive_tick`]): not this one.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use mailcraft_engine::sync_driver::Start;
use mailcraft_model::sync::EwsMailResult;
use mailcraft_model::{AccountKind, Id};
use serde_json::{Value, json};

use crate::{MailApp, MailRun};

/// How long a folder stays on screen before it is read (ms): long enough that arrowing through
/// the folder pane starts nothing.
pub(crate) const SETTLE_MS: f64 = 1_500.0;
/// How long a folder read by itself isn't read so again (ms).
pub(crate) const AGAIN_MS: f64 = 60_000.0;
/// The most folders remembered as read lately.
const MAX_LOOKED: usize = 256;

/// The folder on screen, and what was done about it.
#[derive(Default)]
pub(crate) struct FolderLook {
    /// The mail folder on screen and since when (ms); `None` for none.
    shown: Option<(Id, f64)>,
    /// It was seen to: read, left to a run under way, or not one to read.
    done: bool,
    /// The folders read by themselves lately, with when (ms).
    looked: HashMap<Id, f64>,
    /// The account whose light run is under way.
    pub(crate) running: Option<Id>,
    /// The folder that light run reads.
    running_folder: Option<Id>,
    /// That light run was called off (a change of the owner's goes up first, or a Send/Receive
    /// was asked for): its folder is read again after.
    called_off: bool,
    /// The Send/Receive asked for while the light run was under way (`start_sync`'s parameters):
    /// it starts when that run has stopped.
    then: Option<Value>,
    /// The account whose run of every folder, under way, the folder on screen was left to.
    left_to: Option<Id>,
    /// A run under way has read the folder on screen to its end since it came on screen.
    read_by_run: bool,
    /// The owner pressed Stop since the folder on screen was left to a run: that run was stopped
    /// by the owner, not cut short by something else (#2367 review).
    stopped: bool,
    /// What the window last told runs is on screen (its server id).
    said: String,
}

impl MailApp {
    /// Another mailbox took the place of the open one: nothing of the folder look is about it,
    /// and the runs are told no folder of it is on screen (#2367 review).
    pub(crate) fn forget_folder_look(&mut self) {
        self.folder_look = FolderLook::default();
        if let Ok(mut shared) = self.ews_on_screen.lock() {
            shared.clear();
        }
    }
}

impl MailApp {
    /// Every frame: [`MailApp::folder_look_tick_at`] by the clock.
    pub(crate) fn folder_look_tick(&mut self) {
        self.folder_look_tick_at(crate::now_ms());
    }

    /// The folder on screen of an Exchange server account is read by itself once it has been on
    /// screen [`SETTLE_MS`] (see the module). The account whose light run was started, if one was.
    pub(crate) fn folder_look_tick_at(&mut self, now: f64) -> Option<Id> {
        let on_screen = self.archive_folder_on_screen();
        self.tell_runs_on_screen(on_screen.map(|(folder, _)| folder));
        let Some((folder, account)) = on_screen else {
            self.folder_look.shown = None;
            return None;
        };
        // (A clock put back starts the wait again.)
        match self.folder_look.shown {
            Some((shown, since)) if shown == folder && since <= now => {}
            _ => {
                self.folder_look.shown = Some((folder, now));
                (self.folder_look.done, self.folder_look.left_to, self.folder_look.read_by_run) = (false, None, false);
                self.folder_look.stopped = false;
            }
        }
        // Left to a run of every folder that has ended without reading it (stopped early, or the
        // folder past the most a run reads): it is read by itself after all (#2367 review). Not
        // when the owner stopped that run: it stays until it is selected again or the next round.
        // (Whether the owner stopped it, not whether another run was called off meanwhile: a run
        // beside the first has a stop of its own.)
        if self.folder_look.done
            && let Some(whose) = self.folder_look.left_to
            && !self.full_run_of(whose)
        {
            self.folder_look.left_to = None;
            if !self.folder_look.read_by_run && !self.folder_look.stopped {
                self.folder_look.done = false;
            }
        }
        let since = self.folder_look.shown.map_or(now, |(_, since)| since);
        if self.folder_look.done || now - since < SETTLE_MS {
            return None;
        }
        match self.folder_look_wanted(folder, account, now) {
            Look::Not => {
                self.folder_look.done = true;
                None
            }
            Look::Left => {
                (self.folder_look.done, self.folder_look.left_to) = (true, Some(account));
                self.folder_look.stopped = false;
                None
            }
            Look::Wait => None,
            Look::Read => {
                self.folder_look.done = true;
                // A message an earlier run handed to the server, whose answer never came back, is
                // held for the owner before this run's request is made, as at the start of any
                // other run: never sent again by itself (AU3-26, #2367 review).
                if let Some(first) = self.session.send_hold_unanswered(account) {
                    self.status(first);
                }
                match self.start_ews_mail(account, true, &json!({"light": true})) {
                    Ok(started) if started["started"].as_bool() == Some(true) => {
                        self.folder_look.looked.retain(|_, at| now - *at < AGAIN_MS && *at <= now);
                        if self.folder_look.looked.len() < MAX_LOOKED {
                            self.folder_look.looked.insert(folder, now);
                        }
                        (self.folder_look.running, self.folder_look.running_folder) = (Some(account), Some(folder));
                        self.folder_look.called_off = false;
                        log::info!("ews mail: the folder on screen is read by itself");
                        Some(account)
                    }
                    Ok(_) => None,
                    Err(e) => {
                        log::info!("ews mail: the folder on screen couldn't be read by itself now: {e}");
                        None
                    }
                }
            }
        }
    }

    /// Whether `folder` of `account`, on screen long enough, is read now, later, or not at all.
    fn folder_look_wanted(&self, folder: Id, account: Id, now: f64) -> Look {
        let mb = &self.session.mailbox;
        let Some(a) = mb.account(account) else { return Look::Not };
        // An Exchange server account's own folder the server has (an online archive's is read
        // its own way, `archive_tick`).
        if a.kind != AccountKind::Exchange || a.is_archive() || a.ews.is_none() || mb.folder(folder).is_none_or(|f| f.server.is_none()) {
            return Look::Not;
        }
        // A run of every folder of the account is under way: it reads the folder on screen next.
        // One that doesn't read it (a light one, the Inbox pass, one that only goes up) is let
        // finish, and the folder waits on screen for it.
        if self.full_run_of(account) {
            return Look::Left;
        }
        if self.own_run(account) || self.ews_extra_for(account) {
            return Look::Wait;
        }
        // Nothing behind the owner's back where they said no, and nothing asked.
        if self.offline()
            || self.unconfirmed
            || !self.services.can_sync()
            || self.services.ews.is_none()
            || !self.session.driver.auto_sync()
            || self.session.prefs.sync_minutes == 0
        {
            return Look::Not;
        }
        if self.folder_look.looked.get(&folder).is_some_and(|at| now - *at < AGAIN_MS && *at <= now) {
            return Look::Not;
        }
        let signer = self.ews_credential_account(account);
        if !self.can_sync_quietly(account) || self.ews_certificate.contains_key(&signer) || self.ews_certificate.contains_key(&account) {
            return Look::Not;
        }
        // Whatever else is at work goes first; the folder waits on screen.
        let busy = self.job_busy();
        if busy.blocks(Start::InboxCheck, signer)
            || self.run_under_way()
            || self.ews_extra_syncing()
            || self.send_gate.is_some()
            || self.dialog.is_some()
            || self.calendar_job_for(account)
            || self.ews_calendar_reading()
        {
            return Look::Wait;
        }
        Look::Read
    }

    /// Runs under way are told which folder is on screen (its server id, of any account: a run
    /// of another doesn't find it among its folders).
    fn tell_runs_on_screen(&mut self, folder: Option<Id>) {
        let id = folder.and_then(|f| self.session.mailbox.folder(f)).and_then(|f| f.server.as_ref()).map(|s| s.id.as_str()).unwrap_or_default();
        if id == self.folder_look.said {
            return;
        }
        id.clone_into(&mut self.folder_look.said);
        if let Ok(mut shared) = self.ews_on_screen.lock() {
            id.clone_into(&mut shared);
        }
    }

    /// Whether the first run under way is one of `account`.
    fn own_run(&self, account: Id) -> bool {
        matches!(&self.sync_rx, Some(MailRun::Ews { account: whose, .. }) if *whose == account)
    }

    /// Whether a run of every folder of `account` is under way (it reads the folder on screen next).
    fn full_run_of(&self, account: Id) -> bool {
        (self.own_run(account) && self.ews_run_follows) || self.ews_extra.iter().any(|run| run.account == account && !run.push_only)
    }

    /// A piece of a run of `account` that reads, about to be taken in: whether it read the folder
    /// on screen to its end. Only a run of that folder's own account counts (a folder id is the
    /// server's word, and another server's may be the same, #2367 review).
    pub(crate) fn folder_look_saw(&self, account: Id, piece: &EwsMailResult) -> bool {
        let said = self.folder_look.said.as_str();
        let whose = self.folder_look.shown.and_then(|(folder, _)| self.session.mailbox.folder(folder)).map(|f| f.account);
        !said.is_empty() && whose == Some(account) && piece.pages.iter().any(|page| page.last && page.folder == said)
    }

    /// The piece [`Self::folder_look_saw`] found reading the folder on screen was taken in: a run
    /// it was left to did its part. (One that was refused read nothing, #2367 review.)
    pub(crate) fn folder_look_taken(&mut self, saw: bool) {
        if saw {
            self.folder_look.read_by_run = true;
        }
    }

    /// A run of `account` ended: a light run of it no longer is under way. One that was called
    /// off has its folder read again; the Send/Receive asked for meanwhile, if any, is handed
    /// back to be started now.
    #[must_use]
    pub(crate) fn folder_look_ended(&mut self, account: Id) -> Option<Value> {
        if self.folder_look.running != Some(account) {
            return None;
        }
        self.folder_look.running = None;
        let folder = self.folder_look.running_folder.take();
        if std::mem::take(&mut self.folder_look.called_off) {
            // What waited to go up when it was called off isn't what a run left undone: it goes up
            // at the next look, whether or not the folder is still on screen (#2367 review).
            self.push_again_soon(account);
            if let Some(folder) = folder {
                self.folder_look.looked.remove(&folder);
                if self.folder_look.shown.is_some_and(|(shown, _)| shown == folder) {
                    self.folder_look.done = false;
                }
            }
        }
        self.folder_look.then.take()
    }

    /// A light run of the folder on screen ended: the owner's Stop said "Stopping…", which nothing
    /// else of it takes back (it is quiet); with no run beside it still stopping, that word goes.
    /// Any other word in the status line stays, and so does a Send/Receive's waiting for it
    /// (#2367 review).
    pub(crate) fn folder_look_quiet_end(&mut self) {
        if self.ews_extra.is_empty() && self.session.sync_status == tl!("Stopping…") {
            self.session.sync_status.clear();
        }
    }

    /// The Send/Receive asked for while a light run was under way, now that it has stopped.
    pub(crate) fn start_after_folder_look(&mut self, p: Option<Value>) {
        let Some(p) = p else { return };
        if let Err(e) = self.start_sync(&p) {
            self.session.sync_status.clear();
            self.status(e);
        }
    }

    /// The owner stopped Send/Receive: one that waited for the light run to stop doesn't start,
    /// a light run called off isn't read again after (#2367 review), and a run the folder on screen
    /// was left to was stopped by the owner.
    pub(crate) fn folder_look_stopped(&mut self) {
        self.folder_look.called_off = false;
        self.folder_look.stopped = true;
        if self.folder_look.then.take().is_some() {
            self.session.sync_status.clear();
        }
    }

    /// Whether the one run under way is a light run of the folder on screen (nothing beside it).
    fn folder_look_alone(&self) -> bool {
        self.folder_look.running.is_some_and(|account| self.own_run(account)) && !self.ews_extra_syncing() && self.send_gate.is_none()
    }

    /// A change of the owner's waits to go up while the light run of the folder on screen is
    /// under way: the run is called off, quietly (no word in the status line, no round started
    /// after it), the change goes up the way any change does, and the folder is read after.
    /// True when the run under way is such a light run.
    pub(crate) fn folder_look_gives_way_to_changes(&mut self, account: Id) -> bool {
        if !self.folder_look_running(account) {
            return false;
        }
        if !self.folder_look.called_off {
            self.folder_look.called_off = true;
            self.services.sync_cancel.store(true, Ordering::Relaxed);
            log::info!("ews mail: the read of the folder on screen gives way to a change going up");
        }
        true
    }

    /// A Send/Receive is asked for (`p`, `start_sync`'s parameters) while the light run of the
    /// folder on screen is the one run under way: that run is called off and the Send/Receive
    /// starts the moment it has stopped, as the Inbox checked by itself gives way (#2367 review).
    /// `None` when no such light run is under way.
    pub(crate) fn folder_look_gives_way(&mut self, p: &Value) -> Option<Result<Value, String>> {
        if !self.folder_look_alone() {
            return None;
        }
        // (One Send/Receive waits for it at most: a second is as one asked while a run goes.)
        if self.folder_look.then.is_some() {
            return Some(Err(tl!("Send/Receive is already running").to_string()));
        }
        self.folder_look.then = Some(p.clone());
        self.folder_look.called_off = true;
        self.services.sync_cancel.store(true, Ordering::Relaxed);
        log::info!("ews mail: the read of the folder on screen gives way to a Send/Receive");
        if p.get("quiet").and_then(Value::as_bool) != Some(true) {
            self.session.sync_status = tl!("Sending and receiving…").to_string();
        }
        Some(Ok(json!({"pending": "folderLook"})))
    }

    /// Whether a Send/Receive asked for now would have the light run of the folder on screen give
    /// way to it ([`MailApp::folder_look_gives_way`]): Send/Receive is not greyed for that run.
    pub(crate) fn folder_look_can_give_way(&self) -> bool {
        self.folder_look_alone() && self.folder_look.then.is_none()
    }

    /// Whether the run of `account` under way is a light one of the folder on screen.
    pub(crate) fn folder_look_running(&self, account: Id) -> bool {
        self.folder_look.running == Some(account)
    }
}

/// What is done about the folder on screen.
enum Look {
    /// Nothing: not a folder to read so, or one read already, or the owner said no.
    Not,
    /// Nothing now: a run of every folder of its account under way reads it next.
    Left,
    /// Not now: something else is at work.
    Wait,
    /// Read it now.
    Read,
}

#[cfg(test)]
#[path = "ews_folder_look_tests.rs"]
mod tests;
