// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Events of calendar documents that repeat in a way that can't be kept: what the owner is told of
//! them, in the same words wherever they come from.

use mailcraft_model::Event;

/// Most titles named in one line.
const MAX_NAMED: usize = 3;
/// Longest title in it, in characters.
const MAX_TITLE: usize = 255;

/// The titles of such events: those that are here on the first day only, and on some of their days.
#[derive(Default)]
pub(crate) struct Short {
    first: Titles,
    some: Titles,
}

#[derive(Default)]
struct Titles {
    named: Vec<String>,
    more: bool,
}

impl Titles {
    fn add(&mut self, title: &str) {
        if self.named.len() < MAX_NAMED {
            let untitled = || said!("(No title)").to_string();
            self.named.push(mailcraft_names::incoming(title, MAX_TITLE).unwrap_or_else(untitled));
        } else {
            self.more = true;
        }
    }

    fn joined(&self) -> Option<String> {
        let more = if self.more { ", ..." } else { "" };
        (!self.named.is_empty()).then(|| format!("{}{more}", self.named.join(", ")))
    }
}

impl Short {
    /// Counts `event` in when it isn't here on all its days.
    pub(crate) fn add(&mut self, event: &Event) {
        if event.first_only {
            self.first.add(&event.title);
        } else if event.recurrence.as_ref().is_some_and(|rule| rule.partly) {
            self.some.add(&event.title);
        }
    }

    /// What the owner is told, a line for each of the two.
    pub(crate) fn lines(&self) -> Vec<String> {
        let first = self.first.joined().map(|titles| said!("{titles}: shown on the first day only. How it repeats can't be kept.", titles));
        let some = self.some.joined().map(|titles| said!("{titles}: shown on some of its days only. How it repeats can't be kept.", titles));
        first.into_iter().chain(some).map(|line| line.to_string()).collect()
    }
}

/// Whether `event`, which came again, is `here` as it is, so that nothing new is to be said of it.
/// (Not looked at: where it comes from, which may have another mark for the same event.)
pub(crate) fn known(here: &Event, event: &Event) -> bool {
    *here == Event { id: here.id, origin: here.origin.clone(), ..event.clone() }
}
