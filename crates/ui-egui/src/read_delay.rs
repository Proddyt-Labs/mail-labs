// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options can wait some seconds before a message in the reading pane is marked read
//! (#1757, #1650). The engine says which message waits ([`Session::read_waiting`]); the window
//! counts the seconds from the frame it first sees it in the reading pane, and then runs
//! `mail.markShownRead`, which marks it only if the pane still shows it.
//!
//! [`Session::read_waiting`]: mailcraft_engine::Session::read_waiting

use std::time::Duration;

use serde_json::json;

use crate::MailApp;

impl MailApp {
    /// Mark the waiting message read once its seconds are up, and ask for a frame then.
    pub(crate) fn read_delay_tick(&mut self, ctx: &egui::Context) {
        if self.opening.is_some() {
            return;
        }
        let Some(waiting) = self.session.read_waiting() else {
            self.read_wait = None;
            return;
        };
        // Only while it is in sight: not with another module in view, nor with File open over the
        // mail, nor while a message being written has the reading pane. The seconds start again
        // when it is back. (Current or not: between frames the current one is the message of the
        // window with the keyboard, and the main window shows the pane's all the same, #2004.)
        let writing = crate::windows::compose_window::pane_compose(self).is_some();
        if self.session.view.module != mailcraft_engine::Module::Mail || self.ui.backstage || writing {
            self.read_wait = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        let since = match self.read_wait {
            Some((was, since)) if was == waiting => since,
            _ => {
                self.read_wait = Some((waiting, now));
                now
            }
        };
        let left = f64::from(self.session.prefs.read_delay) - (now - since);
        if left > 0.0 {
            let wait = Duration::try_from_secs_f64(left + 0.001).unwrap_or(Duration::from_secs(1));
            crate::software::repaint_after(ctx, wait);
            return;
        }
        self.read_wait = None;
        let _ = self.execute("mail.markShownRead", json!({}));
    }
}

#[cfg(test)]
#[path = "read_delay_tests.rs"]
mod tests;
