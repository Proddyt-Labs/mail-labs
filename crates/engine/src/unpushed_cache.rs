// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The count of changes waiting to go to a server ([`crate::cmd::account::unpushed`]) goes through
//! every message of the mailbox, for each account, and the window asks for it every second and a
//! half: in a mailbox of tens of thousands of messages that is a frame of its own. Asked again
//! while the mailbox stands as it was at the last count, the answer is the last one.
//!
//! It stands as it was while the revision, the mailbox opened, the numbers of messages, folders
//! and queued changes, the day and whether it is saved are the same, and for no longer than [`LONGEST_KEPT_SECS`]
//! whatever else says (the count reads the day and the time: a due date, a time to send; and a
//! change made without being noted is looked for again by then). In doubt it counts again.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use mailcraft_model::Id;

use crate::Session;

/// The longest a count is kept, in seconds of the session's clock.
pub(crate) const LONGEST_KEPT_SECS: i64 = 30;

/// What the mailbox was when a count was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub rev: u64,
    pub openings: u64,
    pub messages: usize,
    pub folders: usize,
    pub queued: usize,
    /// The day, which the count reads.
    pub today: i64,
    /// The mailbox file holds it all, which the count reads (what may go once it is saved).
    pub saved: bool,
}

/// The last count of each account: when the mailbox was as `Stamp` says, at what time, and what
/// it came to.
#[derive(Debug, Default)]
pub(crate) struct UnpushedCache {
    kept: Mutex<HashMap<Id, (Stamp, i64, usize)>>,
}

impl UnpushedCache {
    /// The count for `account`: the one kept when the mailbox is as `stamp` says and it is not
    /// older than [`LONGEST_KEPT_SECS`] at `now`, else `count()`, which is then kept. `count` runs
    /// outside the lock.
    pub(crate) fn get_or(&self, account: Id, stamp: Stamp, now: i64, count: impl FnOnce() -> usize) -> usize {
        {
            let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((was, at, n)) = kept.get(&account)
                && *was == stamp
                && (0..LONGEST_KEPT_SECS).contains(&now.saturating_sub(*at))
            {
                return *n;
            }
        }
        let n = count();
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).insert(account, (stamp, now, n));
        n
    }
}

impl Session {
    /// Whether the last look for a message whose rules wait found none ([`Session::note_rules_idle`])
    /// and the mailbox is as it was then, within [`LONGEST_KEPT_SECS`]: the walks over every message
    /// that look for one are skipped.
    pub(crate) fn rules_known_idle(&self) -> bool {
        self.rules_idle_at.is_some_and(|(was, at)| was == self.scan_stamp() && (0..LONGEST_KEPT_SECS).contains(&self.now().saturating_sub(at)))
    }

    /// A look for a message whose rules wait is done: `idle` when it found none.
    pub(crate) fn note_rules_idle(&mut self, idle: bool) {
        self.rules_idle_at = idle.then(|| (self.scan_stamp(), self.now()));
    }

    /// What the mailbox is now, for [`UnpushedCache`].
    fn scan_stamp(&self) -> Stamp {
        Stamp {
            rev: self.rev(),
            openings: self.openings(),
            messages: self.mailbox.messages.len(),
            folders: self.mailbox.folders.len(),
            queued: self.mailbox.queued.len(),
            today: self.today().to_days(),
            saved: self.file_is_current(),
        }
    }

    /// `count()` (a walk over the mailbox) for `account`, or the last one while the mailbox stands as
    /// it was ([`UnpushedCache`]).
    pub(crate) fn unpushed_kept(&self, account: Id, count: impl FnOnce() -> usize) -> usize {
        self.unpushed_cache.get_or(account, self.scan_stamp(), self.now(), count)
    }
}
