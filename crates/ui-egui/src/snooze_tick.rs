// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snoozed mail comes back (#949): `mail.returnDue` runs when the window starts, at each Return
//! time and at least once a minute while something is snoozed, so mail whose Return time has come
//! (also while MailCraft was closed) is back in its folder, and a new-mail alert says so. A window
//! nothing happens in draws no frames, so each look asks for the frame of the next.

use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;

/// Seconds between two looks at what is due, at most: a computer that slept, or a clock put
/// forward, isn't waited out.
pub(crate) const EVERY: i64 = 60;

impl MailApp {
    /// Bring back the snoozed mail that is due: at the first call, at a Return time that came since
    /// the last look, and once a minute (a clock put back starts the minute again). Cheap in
    /// between, and when nothing is snoozed. While something waits, a frame is asked for then.
    pub(crate) fn snooze_tick(&mut self, ctx: &egui::Context) {
        // A mailbox still opening has no snoozes yet: the first look waits for it, so mail that
        // came due while MailCraft was closed is back as soon as it has opened.
        if self.opening.is_some() {
            return;
        }
        let now = self.session.now();
        let last = self.snooze_last;
        // (One that can't come back stays due: it is tried again with the minute, not every frame,
        // and hides none that comes after it.)
        let came = self.session.next_return(last).is_some_and(|at| at <= now);
        if last == 0 || now < last || now.saturating_sub(last) >= EVERY || came {
            self.snooze_last = now;
            self.return_due(ctx);
        }
        if self.session.next_return(i64::MIN).is_some() {
            let look = self.snooze_last.saturating_add(EVERY);
            let next = self.session.next_return(now).map_or(look, |at| at.min(look));
            let wait = u64::try_from(next.saturating_sub(now)).unwrap_or(1).max(1);
            ctx.request_repaint_after(std::time::Duration::from_secs(wait));
        }
    }

    fn return_due(&mut self, ctx: &egui::Context) {
        // (Also mail that has come back: once it is read, its snooze is over.)
        if self.session.mailbox.has_snoozes()
            && let Ok(done) = self.execute("mail.returnDue", json!({}))
        {
            let back: Vec<Id> = done.get("returned").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).collect();
            crate::alerts::snoozed_back(self, ctx, &back);
        }
    }
}

#[cfg(test)]
#[path = "snooze_tick_tests.rs"]
mod tests;
