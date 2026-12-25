// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The notification centre's leave to show alerts, as the macOS host keeps it (`alerts::apple`):
//! what to do with an alert, and when to ask the system. No system calls here, so it is tested
//! on every system.
//!
//! Asked once at the start (for the Dock's count, #2859) or at the first alert. A refusal is taken
//! as it stands for [`RECHECK`], then asked about again when an alert is due or while File ›
//! Options shows that alerts are off: the owner may have turned them on in System Settings since,
//! and the system tells only when asked (it answers at once, without asking the owner again).
//! What the system last said is kept apart from a question still waiting for its answer, so a
//! refusal is shown as it stands while it is asked about again, and an alert due meanwhile waits
//! for the answer instead of being dropped. A no drops what waited, and the window is told which
//! alerts, so that `ui.alerts` doesn't list them as shown. Reading whether alerts are off
//! (`ui.alerts`) never asks.

use std::time::{Duration, Instant};

use mailcraft_ui_egui::alerts::DesktopAlert;

/// How many alerts wait for the owner's answer about permission; more are refused ([`Step::Full`]).
pub const WAITING: usize = 20;

/// How long a refusal is taken as it stands before the system is asked again.
pub const RECHECK: Duration = Duration::from_secs(30);

/// What the system last said.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Answer {
    /// Not answered yet.
    #[default]
    Unknown,
    Granted,
    /// Refused, as the system said at this moment.
    Refused(Instant),
}

#[derive(Debug, Default)]
pub struct Leave {
    answer: Answer,
    /// Asked and not answered yet: these alerts wait for the answer.
    asking: Option<Vec<DesktopAlert>>,
}

/// What the host does with an alert ([`Leave::show`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Hand it to the notification centre.
    Post,
    /// Turned off in System Settings, as the system said less than [`RECHECK`] ago.
    Refused,
    /// It waits for the answer already asked for.
    Wait,
    /// [`WAITING`] alerts wait for that answer already: this one isn't shown.
    Full,
    /// Ask the system; it waits for the answer.
    Ask,
}

impl Leave {
    /// An alert due at `now`.
    pub fn show(&mut self, alert: &DesktopAlert, now: Instant) -> Step {
        if let Some(waiting) = &mut self.asking {
            if waiting.len() >= WAITING {
                return Step::Full;
            }
            waiting.push(alert.clone());
            return Step::Wait;
        }
        match self.answer {
            Answer::Granted => Step::Post,
            Answer::Refused(at) if now.saturating_duration_since(at) < RECHECK => Step::Refused,
            Answer::Unknown | Answer::Refused(_) => {
                self.asking = Some(vec![alert.clone()]);
                Step::Ask
            }
        }
    }

    /// The start's question (`AlertHost::ask`): whether to ask the system now, which is only when
    /// it hasn't been asked.
    pub fn ask(&mut self) -> bool {
        let unasked = self.answer == Answer::Unknown && self.asking.is_none();
        if unasked {
            self.asking = Some(Vec::new());
        }
        unasked
    }

    /// File › Options is showing whether alerts are off (`AlertHost::refresh`): whether to ask the
    /// system again now, which is for a refusal older than [`RECHECK`] that isn't being asked about
    /// already. The refusal stands until the answer says otherwise.
    pub fn refresh(&mut self, now: Instant) -> bool {
        let again = self.asking.is_none() && matches!(self.answer, Answer::Refused(at) if now.saturating_duration_since(at) >= RECHECK);
        if again {
            self.asking = Some(Vec::new());
        }
        again
    }

    /// Whether the system said no when it was last asked (`AlertHost::trouble`). Only reads.
    pub fn refused(&self) -> bool {
        matches!(self.answer, Answer::Refused(_))
    }

    /// The system's answer, at `now`: what becomes of the alerts that waited for it.
    pub fn answered(&mut self, granted: bool, now: Instant) -> Answered {
        let waiting = self.asking.take().unwrap_or_default();
        self.answer = if granted { Answer::Granted } else { Answer::Refused(now) };
        if granted {
            Answered { post: waiting, dropped: Vec::new() }
        } else {
            Answered { post: Vec::new(), dropped: waiting.iter().map(|alert| alert.key).collect() }
        }
    }
}

/// What becomes of the alerts that waited for the system's answer ([`Leave::answered`]).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answered {
    /// Yes: these are posted now.
    pub post: Vec<DesktopAlert>,
    /// No: these are dropped, by their keys. The window had them as shown (the host said yes to
    /// them while they waited) and takes them off (`AlertHost::dropped`).
    pub dropped: Vec<u64>,
}

#[cfg(test)]
#[path = "alerts_leave_tests.rs"]
mod tests;
