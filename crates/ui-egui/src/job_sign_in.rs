// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sign-in a background job was started with, so that the tokens its answer brings are kept
//! only for that sign-in (GHSA-m8gv-9w82-whgj).
//!
//! A job is handed an account's refresh token and may come back with a renewed one. Meanwhile the
//! owner may have changed how the account signs in (another identity provider, client or token
//! address): the edit forgets what was kept for the old sign-in, and the job's answer must not
//! bring it back under the new one, where it would be handed to the new provider. Each kind of job
//! notes the account as it was when it starts ([`MailApp::note_job_sign_in`]); its answer's tokens
//! are kept only when [`MailApp::job_sign_in_held`] finds the account's sign-in still the same, by
//! the check a sign-in page's answer has ([`MailApp::same_sign_in_identity`]). An answer with no
//! note is not kept either: every start notes one. The others hold an account of their own and are
//! checked where they are, by the same rule: the sign-in page's answer, a server search's renewal,
//! the calendar's job and its check (`CalendarSync::job_signer` and `check_signer`, #2328), and the
//! to-dos' job, by the host ([`mailcraft_host::tasks_job::TasksJobs::poll`], #2525).
//!
//! Where a token may be kept is listed in `job_sign_in_tests.rs`, which fails for a place it doesn't
//! know and for a kind of job it has no answer for.

use std::collections::HashMap;

use mailcraft_model::{Account, Id};

use crate::MailApp;
use crate::jobs::JobKind;

/// The account a job was started for, as it was then, and the owner whose sign-in a shared
/// mailbox's job goes with.
#[derive(Clone, Default)]
pub(crate) struct StartedFor {
    account: Option<Account>,
    owner: Option<Account>,
}

/// The sign-in each job under way was started with, by kind and account. (At most one job of a
/// kind is under way; the Inbox checks that gave way carry their own.)
#[derive(Default)]
pub(crate) struct JobSignIns(HashMap<(JobKind, Id), StartedFor>);

impl JobSignIns {
    /// Forget every note: another mailbox took the place of the open one.
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

impl MailApp {
    /// `account` and its owner (a shared mailbox's) as they are now.
    pub(crate) fn sign_in_now(&self, account: Id) -> StartedFor {
        StartedFor { account: self.session.mailbox.account(account).cloned(), owner: self.session.mailbox.owner_of(account).cloned() }
    }

    /// A job of `kind` for `account` was started now: note the sign-in it goes with.
    pub(crate) fn note_job_sign_in(&mut self, kind: JobKind, account: Id) {
        let now = self.sign_in_now(account);
        self.job_sign_ins.0.insert((kind, account), now);
    }

    /// The note of the job of `kind` for `account` that answered, taken (it answers once).
    pub(crate) fn take_job_sign_in(&mut self, kind: JobKind, account: Id) -> Option<StartedFor> {
        self.job_sign_ins.0.remove(&(kind, account))
    }

    /// Whether the sign-in `started` was noted with is still `account`'s own and its owner's:
    /// only then may what the job brought back of it be kept.
    pub(crate) fn sign_in_still(&self, started: Option<&StartedFor>, account: Id) -> bool {
        let Some(started) = started else { return false };
        let now = self.sign_in_now(account);
        let same = |before: &Option<Account>, after: &Option<Account>| match (before, after) {
            (Some(before), Some(after)) => Self::same_sign_in_identity(before, after),
            (None, None) => true,
            _ => false,
        };
        started.account.is_some() && same(&started.account, &now.account) && same(&started.owner, &now.owner)
    }

    /// The job of `kind` for `account` answered: whether the tokens it brought may be kept (its
    /// note is taken either way). A line in the log when not.
    pub(crate) fn job_sign_in_held(&mut self, kind: JobKind, account: Id) -> bool {
        let started = self.take_job_sign_in(kind, account);
        let held = self.sign_in_still(started.as_ref(), account);
        if !held {
            log::info!("{kind:?}, account {account}: the sign-in changed while the job ran; the tokens it brought are let go of");
        }
        held
    }
}
