// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The messages here whole whose rules wait for a turn ([`mailcraft_model::Message::rules_due`]),
//! kept per chunk of the map of messages ([`mailcraft_model::Messages::chunks`]), so that the
//! rules' turn at every frame or wake ([`crate::Session::rules_tick`]) and at each answer taken
//! in ([`crate::cmd::with_rule_work`]) looks again only into the chunks changed since (#2142):
//! with nothing changed, at no message at all.
//!
//! Each chunk is held weakly, as the sender warnings hold theirs: one that is the same allocation
//! as the one looked into holds the same messages, and one changed since is another allocation,
//! whatever changed it (a command, mail from a server, content brought in or let go of, an undo,
//! another mailbox put in its place, a host's own change to [`crate::Session::mailbox`]). None of
//! those has to say so, as it would for what is kept by [`crate::Session::rev`].
//!
//! Only what a message says of itself is kept here (its rules wait, it is here whole). What
//! depends on the session too (rules held for what couldn't be read of it) is asked of the few
//! messages found, at each look.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use mailcraft_model::messages::Chunk;
use mailcraft_model::{Id, Messages};
use mailcraft_time::Timestamp;

#[derive(Default)]
pub(crate) struct RulesDue {
    /// Per chunk: the chunk as it was looked into, held weakly, and its messages here whole whose
    /// rules wait, in order of id.
    chunks: BTreeMap<Id, (Weak<Chunk>, Vec<Id>)>,
    /// The chunks of those above that hold a message with a snooze, waiting or come back, each with
    /// the Return times of those that wait.
    snoozed: BTreeMap<Id, Vec<Timestamp>>,
    /// How many messages were looked at ([`crate::Session::rules_due_checks`]).
    checked: u64,
}

impl RulesDue {
    /// The messages of `messages` here whole whose rules wait
    /// ([`mailcraft_model::Message::rules_due`]), the oldest first.
    pub(crate) fn of(&mut self, messages: &Messages) -> Vec<Id> {
        self.update(messages);
        self.ids().collect()
    }

    /// The messages here whole whose rules wait, the oldest first, as of the last
    /// [`RulesDue::update`].
    pub(crate) fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.chunks.values().flat_map(|(_, due)| due.iter().copied())
    }

    /// Whether any message has a snooze ([`mailcraft_model::Mailbox::has_snoozes`]), as of the
    /// last [`RulesDue::update`].
    pub(crate) fn any_snoozed(&self) -> bool {
        !self.snoozed.is_empty()
    }

    /// The earliest Return time later than `after` that a message waits for, as of the last
    /// [`RulesDue::update`].
    pub(crate) fn next_return(&self, after: Timestamp) -> Option<Timestamp> {
        self.snoozed.values().flatten().filter(|at| **at > after).min().copied()
    }

    /// How many messages were looked at, in all.
    pub(crate) fn checked(&self) -> u64 {
        self.checked
    }

    /// Looks into the chunks of `messages` changed since, and forgets those gone.
    pub(crate) fn update(&mut self, messages: &Messages) {
        let chunks = messages.chunks();
        self.chunks.retain(|key, _| chunks.contains_key(key));
        self.snoozed.retain(|key, _| chunks.contains_key(key));
        for (key, chunk) in chunks {
            if self.chunks.get(key).is_some_and(|(seen, _)| std::ptr::eq(seen.as_ptr(), Arc::as_ptr(chunk))) {
                continue;
            }
            let due = chunk.iter().filter(|(_, m)| m.rules_due()).map(|(id, _)| *id).collect();
            let mut snoozes = chunk.values().filter_map(|m| m.snooze).peekable();
            if snoozes.peek().is_some() {
                self.snoozed.insert(*key, snoozes.filter(|z| z.waiting()).map(|z| z.until).collect());
            } else {
                self.snoozed.remove(key);
            }
            self.checked = self.checked.saturating_add(chunk.len() as u64);
            self.chunks.insert(*key, (Arc::downgrade(chunk), due));
        }
    }
}
