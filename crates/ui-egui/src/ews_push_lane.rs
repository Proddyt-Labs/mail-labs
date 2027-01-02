// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Several Exchange server accounts sent and received together, and what was done to one of them
//! sent up at once, not after the others are read.
//!
//! A Send/Receive used to run one account at a time: the second account's mail waited for the
//! first's, and a message deleted or sent meanwhile waited for the whole read. Two kinds of run
//! now go beside the one that is under way ([`MailApp::sync_rx`]):
//!
//! - **A whole run** of the next account in the round, up to [`MOST_FULL`] beside the first
//!   (so three at most together: a server that throttles one mailbox's requests is not asked by
//!   more than that, and the accounts are different mailboxes, each with its own share).
//! - **A run that only goes up** ([`EwsMailRequest::push_only`]), one at a time, for an account
//!   with something waiting to go (a message deleted, moved, marked or sent) that is not being read
//!   by another run. It reads nothing.
//!
//! One account is never in two runs: an account whose own run is under way and that has more to
//! send is called off to go up first, as before ([`MailApp::auto_sync`]), so that two runs never
//! read and change the same mailbox together. Cancel and Stop reach all of them; a mailbox that
//! takes the place of the open one calls them off and what they still bring is thrown away.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_engine::sync_driver::Waiting;
use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, SyncPhase};
use mailcraft_model::{AccountKind, Id};
use serde_json::json;

use crate::ews_mail::EwsJob;
use crate::{MailApp, MailRun, now_ms};

/// How often the accounts are looked at for something to take up beside a busy run (milliseconds).
const LOOK_MS: f64 = 1_500.0;
/// How often a run beside the first is looked at for something the owner did meanwhile (milliseconds).
const RUN_LOOK_MS: f64 = 3_000.0;
/// Most whole runs beside the first.
const MOST_FULL: usize = 2;

/// What became of starting a whole run beside the others.
enum ExtraStart {
    Started,
    /// It would send while a run's marks are still being written: it waits for them.
    GateShut,
    /// It can't go now for another reason (no password at hand, no request, the host refused it).
    Failed,
}

/// A run of an Exchange server account beside the Send/Receive that is under way.
pub(crate) struct ExtraRun {
    pub(crate) account: Id,
    /// The mailbox opening it was started under ([`mailcraft_engine::Session::openings`]).
    opening: u64,
    pub(crate) pieces: Receiver<EwsMailResult>,
    cancel: Arc<AtomicBool>,
    /// It only takes up what was done here, and reads nothing.
    pub(crate) push_only: bool,
    /// Nobody asked for it: it is part of a round that started by itself.
    quiet: bool,
    /// How much was waiting to go when it began: more than that is the owner's doing meanwhile.
    baseline: usize,
    /// It was called off to let what the owner did go up first: it goes on after.
    called_off: bool,
    /// The owner pressed Stop: it ends at its next safe place and is not made again.
    stopped: bool,
    /// The password it went with, worth remembering once the server takes it (as the first run's
    /// is), and the one a refusal is of.
    sent: Option<mailcraft_model::secret::Secret>,
    /// That password was handed to the system to remember: once a run.
    kept: bool,
    /// Who its account signed in as when it started ([`MailApp::signer`]): a refusal counts at its
    /// end only while the account still does, as the first run's (#1556 review).
    signer: Option<String>,
    /// A piece said the server turned the password down, or a certificate asks the owner.
    refused: bool,
    untrusted: bool,
    /// What it told the owner went wrong, as the first run's is kept.
    said: Vec<String>,
    /// Something went wrong in some piece of it, and a piece said it was stopped: an online
    /// archive's run is judged by these at its end, as the first run's is.
    trouble: bool,
    halted: bool,
}

impl ExtraRun {
    fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn set_baseline(&mut self, waiting: usize) {
        self.baseline = waiting;
    }
}

impl MailApp {
    /// Whether a whole run beside the first is under way: a Send/Receive is running.
    pub(crate) fn ews_extra_syncing(&self) -> bool {
        self.ews_extra.iter().any(|run| !run.push_only)
    }

    /// Whether Stop has something to stop: a Send/Receive under way, or a run beside the first,
    /// also one that only goes up and outlives the reads ([`MailApp::syncing`] is for what the round
    /// waits for, and does not count it), or a message being downloaded because it was opened or for
    /// a command.
    pub(crate) fn stoppable(&self) -> bool {
        self.stoppable_run() || self.fetching.for_owner()
    }

    /// What Stop's tip says: of a download alone nothing stays, as half a message is thrown away.
    pub(crate) fn stop_tip(&self) -> &'static str {
        if self.stoppable_run() { tl!("Stop this Send/Receive; what has arrived stays") } else { tl!("Stop this download") }
    }

    /// Whether a Send/Receive is under way, or a run beside the first.
    pub(crate) fn stoppable_run(&self) -> bool {
        self.syncing() || !self.ews_extra.is_empty()
    }

    /// Whether a run of `account` is under way beside the first.
    pub(crate) fn ews_extra_for(&self, account: Id) -> bool {
        self.ews_extra.iter().any(|run| run.account == account)
    }

    /// Call off every run beside the first (Stop, a mailbox that takes the place of the open one).
    pub(crate) fn call_off_ews_extras(&mut self) {
        for run in self.ews_extra.drain(..) {
            run.cancel();
        }
    }

    /// Stop every run beside the first at its next safe place: what it brought stays.
    pub(crate) fn stop_ews_extras(&mut self) {
        for run in &mut self.ews_extra {
            run.cancel();
            run.called_off = false;
            run.stopped = true;
        }
    }

    /// Whether more than the runs now going may start: nothing stops it (offline, a question to
    /// answer, an unconfirmed mailbox) and the host runs Exchange.
    fn ews_extra_can_start(&self) -> bool {
        self.services.can_sync()
            && self.services.ews.is_some()
            && self.dialog.is_none()
            && !self.offline()
            && !self.unconfirmed
            && !self.data_removed
            && self.signing_in.is_none()
            && !self.approving()
            && self.secret_read.is_none()
    }

    /// Beside a run that is under way, start the next account of the round (a whole run, up to
    /// [`MOST_FULL`] beside the first), and a run that only goes up for an account with something
    /// waiting to go. Called every frame by [`MailApp::auto_sync`].
    pub(crate) fn ews_extra_runs(&mut self) {
        let busy = self.sync_rx.is_some() || self.graph_rx.is_some() || self.ews_extra_syncing();
        if !busy || !self.ews_extra_can_start() {
            return;
        }
        self.call_off_extra_for_changes();
        // The next account of the round, a whole run beside the others (when what is under way is
        // an Exchange account's run: the rest of the round waits its turn as it did).
        let exchange_run = matches!(self.sync_rx, Some(MailRun::Ews { .. })) || self.ews_extra_syncing();
        let full = self.ews_extra.iter().filter(|run| !run.push_only).count();
        // (While a run waits for its marks to be written, the account first in line keeps its place
        // and waits when it has a message to send, which `start_ews_extra` would turn down: taken
        // out and turned down, it would be left out of the round, and a run called off to send
        // first would not read on. One with nothing to send has no use for the gate and goes.)
        let gate_shut = self.send_gate.is_some() || self.session.driver.sending.gate_waits();
        if exchange_run
            && full < MOST_FULL
            && self.session.driver.round.inbox_queue.is_empty()
            && let Some(&(account, quiet)) = self.session.driver.round.queue.front()
            && !(gate_shut && mailcraft_engine::cmd::graph_send::waiting(&self.session, account) > 0)
            && self.session.mailbox.account(account).is_some_and(|a| a.kind == AccountKind::Exchange)
            && !self.calendar_job_for(account)
            && !self.ews_extra_for(account)
            && self.sync_run.is_none_or(|(whose, ..)| whose != account)
            && self.ews_secret(account).is_some()
            && (!quiet || self.can_sync_quietly(account))
            // (One the server's news marked for a light run, or a change here for one that only
            // goes up, waits for the round's own run, which reads it as marked: whole here, it
            // would read every folder, the calendar and the contacts, #2594, #3027 review.)
            && !(quiet && (self.session.driver.round.light_next.contains(&account) || self.session.driver.round.push_only_next.contains(&account)))
        {
            // (Read whole: a mark left would make the account's next run read less.)
            self.session.driver.round.light_next.remove(&account);
            self.session.driver.round.push_only_next.remove(&account);
            self.start_front_extra(account, quiet);
            return;
        }
        self.ews_push_lane();
    }

    /// Start the account first in line beside the others, taking it out of the line. One whose run
    /// would send while the gate is shut (a message of its fell due after the line was looked at)
    /// goes back to the front and waits its turn; one that can't go for another reason is left out
    /// of the round.
    pub(crate) fn start_front_extra(&mut self, account: Id, quiet: bool) {
        self.session.driver.round.queue.pop_front();
        match self.start_ews_extra(account, quiet) {
            ExtraStart::Started => {}
            ExtraStart::GateShut => {
                self.session.driver.round.queue.push_front((account, quiet));
            }
            ExtraStart::Failed => {
                self.session.sync_progress.leave_out(account);
            }
        }
    }

    /// A run beside the first whose account has more waiting to go than when it began is called
    /// off, which loses nothing: it goes up first, and the account's run is made again after.
    fn call_off_extra_for_changes(&mut self) {
        let now = now_ms();
        if !self.session.driver.auto_sync() || now - self.ews_extra_checked < RUN_LOOK_MS {
            return;
        }
        self.ews_extra_checked = now;
        // (A run the owner stopped is not called off again: it would be made again after.)
        let reading: Vec<(usize, Id)> = self
            .ews_extra
            .iter()
            .enumerate()
            .filter(|(_, run)| !run.push_only && !run.called_off && !run.stopped)
            .map(|(at, run)| (at, run.account))
            .collect();
        for (at, account) in reading {
            let waiting = self.waiting_looked(account);
            if waiting > self.ews_extra[at].baseline {
                self.ews_extra[at].cancel();
                self.ews_extra[at].called_off = true;
            } else {
                // What the server took meanwhile lowers the line: a change made after that counts.
                // (What it refused stays, and stays counted: it is not a new change.)
                self.ews_extra[at].baseline = waiting;
            }
        }
    }

    /// Start a whole run of `account` beside the others, or say why it can't go now.
    fn start_ews_extra(&mut self, account: Id, quiet: bool) -> ExtraStart {
        let Some(secret) = self.ews_secret(account) else { return ExtraStart::Failed };
        if let Some(first) = self.session.send_hold_unanswered(account) {
            self.status(first);
        }
        let params = json!({"account": account, "background": quiet, "inboxPass": false});
        let Ok(request) = self.session.run("sync.ewsRequest", &params) else { return ExtraStart::Failed };
        let Ok(mut request) = serde_json::from_value::<EwsMailRequest>(request) else { return ExtraStart::Failed };
        if !request.sends.is_empty() && (self.send_gate.is_some() || self.session.driver.sending.gate_waits()) {
            return ExtraStart::GateShut;
        }
        if self.unconfirmed {
            request.trusted.clear();
        }
        // A read of its calendar alone may have been asked for before what this run sends (#2418).
        self.ews_calendar_stop_for(account);
        let baseline = self.waiting_to_go(account);
        if !self.hand_extra(account, request, secret, false, quiet, baseline) {
            return ExtraStart::Failed;
        }
        log::info!("ews run: this account's Send/Receive goes beside the one under way");
        // (Send/Receive Progress: under way from now, the server's folders first.)
        self.session.sync_progress.phase(account, SyncPhase::Folders);
        ExtraStart::Started
    }

    /// Hand the run to the host and keep it as one beside the first.
    fn hand_extra(&mut self, account: Id, request: EwsMailRequest, secret: String, push_only: bool, quiet: bool, baseline: usize) -> bool {
        let cancel = Arc::new(AtomicBool::new(false));
        let sent = Some(secret.as_str().into());
        let job = EwsJob { request, secret: secret.into(), cancel: cancel.clone(), on_screen: self.ews_on_screen.clone() };
        let Ok(pieces) = self.hand_ews(account, job) else { return false };
        // (An online archive signs in as its owner, #1818.)
        let signer = self.signer(self.ews_credential_account(account));
        self.ews_extra.push(ExtraRun {
            account,
            opening: self.session.openings(),
            pieces,
            cancel,
            push_only,
            quiet,
            baseline,
            called_off: false,
            stopped: false,
            sent,
            kept: false,
            signer,
            refused: false,
            untrusted: false,
            said: Vec::new(),
            trouble: false,
            halted: false,
        });
        true
    }

    /// Start a run that only goes up for an Exchange server account (not one being read) that has
    /// something waiting to go. Looks only every [`LOOK_MS`].
    fn ews_push_lane(&mut self) {
        if self.ews_extra.iter().any(|run| run.push_only) {
            return;
        }
        let now = now_ms();
        if !self.session.driver.auto_sync() || now - self.ews_push_checked < LOOK_MS {
            return;
        }
        self.ews_push_checked = now;
        let reading: Vec<Id> = self.sync_run.iter().map(|(account, ..)| *account).chain(self.ews_extra.iter().map(|run| run.account)).collect();
        let waiting: Vec<Waiting> = self
            .server_accounts()
            .into_iter()
            .filter(|account| !reading.contains(account))
            .filter(|account| self.session.mailbox.account(*account).is_some_and(|a| a.kind == AccountKind::Exchange))
            // (One whose password the server turned down, or whose certificate asks, is not tried by itself.)
            .filter(|account| self.can_sync_quietly(*account))
            .map(|account| Waiting { account, count: self.waiting_looked(account) })
            .collect();
        for account in self.session.driver.round.pushes_due(&waiting, now) {
            if self.start_ews_push(account) {
                return;
            }
        }
    }

    /// Start the run of `account` that only goes up; false when it can't go now (its password
    /// isn't at hand, its folders aren't the server's yet, the mailbox couldn't be saved for a send).
    fn start_ews_push(&mut self, account: Id) -> bool {
        let Some(secret) = self.ews_secret(account) else { return false };
        // A message an earlier run handed to the server, whose answer never came back, is held for
        // the owner before any request is made (AU3-26).
        if let Some(first) = self.session.send_hold_unanswered(account) {
            self.status(first);
        }
        let params = json!({"account": account, "pushOnly": true});
        let Ok(request) = self.session.run("sync.ewsRequest", &params) else { return false };
        let Ok(mut request) = serde_json::from_value::<EwsMailRequest>(request) else { return false };
        // One mark of what is being sent at a time: a send waits while another run's marks are written.
        if !request.sends.is_empty() && (self.send_gate.is_some() || self.session.driver.sending.gate_waits()) {
            return false;
        }
        // A certificate a file trusts counts once the owner has confirmed the file (AU3-02).
        if self.unconfirmed {
            request.trusted.clear();
        }
        if !self.hand_extra(account, request, secret, true, true, 0) {
            return false;
        }
        log::info!("ews push: a run of its own for what was done here, beside the Send/Receive");
        true
    }

    /// Take in what the runs beside the first have brought, a few pieces a frame. Called by
    /// [`MailApp::poll_sync`].
    pub(crate) fn poll_ews_extras(&mut self, frame: &mut crate::ews_mail::EwsFrame) {
        // A piece can take the whole frame: another of the runs goes first each time.
        if self.ews_extra.len() > 1 {
            self.ews_extra.rotate_left(1);
        }
        let mut at = 0;
        while at < self.ews_extra.len() {
            if self.poll_extra(at, frame) {
                self.ews_extra.remove(at);
            } else {
                at += 1;
            }
        }
    }

    /// Take in the pieces of the run at `at`, a few at a time; true when it is over.
    fn poll_extra(&mut self, at: usize, frame: &mut crate::ews_mail::EwsFrame) -> bool {
        loop {
            // (Over the frame's time: what is left waits in the channel, and the window looks again.)
            if !frame.may_take() {
                self.ews_more = true;
                return false;
            }
            let piece = match self.ews_extra[at].pieces.try_recv() {
                Ok(piece) => {
                    frame.took();
                    piece
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => {
                    self.lost_extra(at);
                    return true;
                }
            };
            let last = !piece.partial;
            if self.ews_extra[at].opening != self.session.openings() {
                // Another mailbox took the place of the one the run was for: what it still brings is nobody's.
                self.ews_extra[at].cancel();
            } else {
                self.take_in_extra(at, piece);
            }
            if last {
                return true;
            }
        }
    }

    /// The run at `at` ended without its last piece (its thread ended early): nothing more comes,
    /// and what waits to go is looked at again later, not at once.
    fn lost_extra(&mut self, at: usize) {
        let (account, push_only) = (self.ews_extra[at].account, self.ews_extra[at].push_only);
        log::warn!("ews run: a run beside the first stopped without its last piece (its thread ended early)");
        self.session.end_run_unfinished(account);
        if !push_only {
            self.logged_problems.end_run(account, "mail");
        }
        // A piece said the password was turned down before it stopped (#1556): as at a run's end.
        if self.ews_extra[at].refused {
            self.extra_refused(at);
        }
        self.note_pushed(account);
    }

    /// Take in a piece of the run at `at`; the last one ends it.
    fn take_in_extra(&mut self, at: usize, piece: EwsMailResult) {
        let (account, push_only) = (self.ews_extra[at].account, self.ews_extra[at].push_only);
        let (last, whole) = (!piece.partial, piece.whole);
        // (A piece for the address or server the account had before says nothing of its sign-in,
        // as for the first run's, #1556.)
        let ours = self.ews_extra[at].signer == self.signer(self.ews_credential_account(account))
            && mailcraft_engine::cmd::ews_mail::run_is_for(&self.session.mailbox, account, &piece.email, &piece.url, &piece.username);
        self.ews_extra[at].refused |= ours && piece.auth_refused;
        self.ews_extra[at].trouble |= !piece.errors.is_empty() || piece.auth_refused || !piece.blocked.is_empty() || !piece.untrusted.is_empty();
        self.ews_extra[at].halted |= piece.stopped;
        // The server answered with its folders or its mail: it took the password (#802), and the
        // sign-in went through (#1556).
        if piece.server_answered() {
            self.keep_extra_password(at);
            if ours && !self.ews_extra[at].refused {
                self.note_sign_in_needed(self.ews_credential_account(account), false);
            }
        }
        let mut saw = false;
        if !push_only {
            self.note_read_piece(at, &piece);
            saw = self.folder_look_saw(account, &piece);
        }
        let stretch = piece.directory.as_deref().and_then(crate::ews_calendar::read_stretch);
        // (What the server took lowers its line at once, as the first run's does: a change the
        // owner makes before the next look still counts, [`MailApp::call_off_extra_for_changes`].)
        let (applied, took) = self.take_counted(account, piece, apply_ews_mail);
        let whole = whole && applied.is_ok();
        if let Some(run) = self.ews_extra.get_mut(at) {
            run.baseline = run.baseline.saturating_sub(took);
        }
        match applied {
            Ok(said) => {
                self.folder_look_taken(saw);
                // (The days of the calendar it read count as read, as for the first run's, #2418.)
                self.ews_calendar_run_read(stretch, &said);
                // (A rule's desktop alert for mail this run took in, as for the first run's.)
                crate::alerts::downloaded(self, &said);
                if let Some(run) = self.ews_extra.get_mut(at) {
                    run.trouble |= said["readFailed"].as_bool().unwrap_or(true);
                }
                let mut told = self.ews_extra.get_mut(at).map(|run| std::mem::take(&mut run.said)).unwrap_or_default();
                self.note_ews_answer(account, &said, last && !push_only, &mut told);
                if let Some(run) = self.ews_extra.get_mut(at) {
                    run.said = told;
                }
            }
            Err(e) => {
                // A piece that was refused is not skipped over: the run is called off.
                self.status(e.to_string());
                self.session.driver.sending.doubted();
                self.ews_extra[at].trouble = true;
                if !last {
                    self.ews_extra[at].cancel();
                }
            }
        }
        if last {
            self.finish_extra(at, whole);
        }
    }

    /// The password the run at `at` went with is worth remembering (when the owner lets it be): once
    /// a run at most, and never after a piece said a sign-in was refused.
    fn keep_extra_password(&mut self, at: usize) {
        let remember = self.ui.remember_sign_in;
        let Some(run) = self.ews_extra.get_mut(at) else { return };
        if run.refused || run.kept || !remember {
            return;
        }
        let Some(sent) = run.sent.clone() else { return };
        run.kept = true;
        let account = run.account;
        self.keep_password_sent(account, &sent);
    }

    /// The run at `at` was turned down: as the first run's refusal ([`MailApp::poll_ews`]), only
    /// while its account still signs in as it did when the run started. One edited since (another
    /// user name or server) keeps its password and its mark, which the refusal said nothing of;
    /// and a password typed since is kept to be tried (#1556 review).
    fn extra_refused(&mut self, at: usize) {
        let Some(run) = self.ews_extra.get(at) else { return };
        let (account, signer, sent) = (run.account, run.signer.clone(), run.sent.clone());
        if signer.is_none() || self.signer(self.ews_credential_account(account)) != signer {
            log::info!("ews run: the sign-in turned down beside the first was the one it had before an edit; nothing forgotten");
            return;
        }
        self.ews_password_refused(account, sent.as_deref());
    }

    /// What a piece of a run that reads says besides its mail: more to fetch whole, how the run
    /// signed in, a certificate that asks the owner.
    fn note_read_piece(&mut self, at: usize, piece: &EwsMailResult) {
        let account = self.ews_extra[at].account;
        // New mail may be waiting to be fetched whole: the background looks again.
        if !piece.pages.is_empty() {
            self.session.driver.fetch.wake();
        }
        if !piece.signed_in_with.is_empty() {
            self.ews_signed_in.insert(account, piece.signed_in_with.clone());
        }
        if !piece.untrusted.is_empty() {
            self.ews_certificate.insert(account, piece.untrusted.clone());
            self.ews_extra[at].untrusted = true;
        }
    }

    /// The end of the run at `at`, as the first run's is ([`MailApp::poll_ews`]).
    fn finish_extra(&mut self, at: usize, whole: bool) {
        let (account, push_only, quiet, called_off, refused, untrusted) = {
            let run = &self.ews_extra[at];
            (run.account, run.push_only, run.quiet, run.called_off, run.refused, run.untrusted)
        };
        if !push_only {
            self.logged_problems.end_run(account, "mail");
        }
        // What it sent is filed, and what it didn't is known not to have gone (AU3-26).
        self.session.send_run_answered(account);
        // Called off to let what was done meanwhile go up first: it goes on after.
        if called_off {
            self.session.driver.round.queue.push_front((account, quiet));
        }
        if refused {
            self.extra_refused(at);
        } else if untrusted {
            // The certificate question comes first (File › Info): no round by itself tries again.
            self.jmap_refused.insert(account);
        } else if whole && !push_only {
            self.keep_extra_password(at);
            self.ews_certificate.remove(&account);
            let said = self.ews_extra.get_mut(at).map(|run| std::mem::take(&mut run.said)).unwrap_or_default();
            self.note_ews_run_ended(account, &said);
        } else if push_only {
            let said = self.ews_extra.get_mut(at).map(|run| std::mem::take(&mut run.said)).unwrap_or_default();
            self.note_ews_part_ended(account, &said);
        }
        // (An online archive is judged by the whole run, as the first run's is, [`MailApp::poll_ews`]:
        // one called off to be started again and stopped, with nothing wrong, is no failed read. One
        // that only went up read nothing, and says nothing of the reads, #3486.)
        let (trouble, halted) = self.ews_extra.get(at).map_or((true, true), |run| (run.trouble, run.halted));
        if !push_only && !(called_off && halted && !trouble) {
            let said = self.ews_extra.get_mut(at).map(|run| std::mem::take(&mut run.said)).unwrap_or_default();
            self.archive_run_ended(account, !trouble && !halted, &said);
        }
        self.note_pushed(account);
    }
}
