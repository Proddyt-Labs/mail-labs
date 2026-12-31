// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which links of a thing that is shown lose their tracking codes
//! ([`mailcraft_link::without_tracking_codes`]), one rule for the window and the phones.

use mailcraft_link::{WebLink, without_tracking_codes};

use crate::Message;

/// The most of a message's `List-Unsubscribe` lines that are looked at.
const MAX_HEADERS: usize = 8;

/// What holds for the links of one thing that is shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// The owner's "Remove tracking codes from links I open or copy".
    pub on: bool,
    /// Addresses never touched: the sender's unsubscribe addresses, a meeting's link to join by.
    pub keep: Vec<String>,
    /// None of them is touched: they are the owner's own text, or an invitation's, whose way into
    /// the meeting may be at a service the list doesn't know.
    pub untouched: bool,
}

impl Rules {
    pub fn new(on: bool) -> Rules {
        Rules { on, ..Rules::default() }
    }

    /// The rules for the links of `message`.
    pub fn of(on: bool, message: &Message) -> Rules {
        let untouched = message.attachments.iter().any(|a| a.is_calendar() || a.kept_meeting.is_some());
        let keep = message.header_values("List-Unsubscribe").take(MAX_HEADERS).flat_map(crate::unsubscribe::addresses).collect();
        Rules { on, keep, untouched }
    }

    /// The address `url` opens and copies as, when that isn't `url` itself.
    pub fn clean(&self, url: &str) -> Option<String> {
        if !self.on || self.untouched {
            return None;
        }
        let link = WebLink::parse(url.trim())?;
        let clean = without_tracking_codes(&link)?;
        // (The unsubscribe addresses are read only for a link that would change.)
        if self.keep.iter().any(|kept| WebLink::parse(kept).as_ref() == Some(&link)) {
            return None;
        }
        Some(clean.into_string())
    }
}
