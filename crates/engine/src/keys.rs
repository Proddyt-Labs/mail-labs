// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sets of keyboard shortcuts (#2833). A command's own keys are Outlook's
//! ([`CommandSpec::shortcut`]); a set is what it changes of them. Whatever shows a key or acts on
//! one asks the set in force ([`crate::Session::key_set`]), never the command itself, so that a
//! key is the same in a tooltip, in the menu bar, in the window and for an agent.

use crate::CommandSpec;

/// A set of keys: the commands that have other keys than their own, and those keys, written as
/// [`CommandSpec::shortcut`] writes them (none: the command has no key in this set).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeySet {
    changes: &'static [(&'static str, &'static str)],
}

impl KeySet {
    /// Every command's own keys: Outlook's.
    pub const OUTLOOK: KeySet = KeySet::new(&[]);

    /// Every set there is: a new one is listed here, and the tests of the sets then check it (no
    /// key twice, every key one a press can make).
    pub const ALL: &'static [KeySet] = &[KeySet::OUTLOOK];

    /// The commands' own keys, but for `changes`: a command's id and its keys instead.
    pub const fn new(changes: &'static [(&'static str, &'static str)]) -> Self {
        KeySet { changes }
    }

    /// The commands whose keys the set changes, with their keys.
    pub fn changes(self) -> &'static [(&'static str, &'static str)] {
        self.changes
    }

    /// The keys of `command`, alternatives with ` / ` between them; empty when it has none.
    pub fn of(self, command: &CommandSpec) -> &'static str {
        self.changes.iter().find(|(id, _)| *id == command.id).map_or(command.shortcut, |(_, keys)| keys)
    }

    /// Each key of `command`.
    pub fn each(self, command: &CommandSpec) -> impl Iterator<Item = &'static str> {
        self.of(command).split(" / ").filter(|k| !k.is_empty())
    }

    /// Whether `key` is one of `command`'s.
    pub fn has(self, command: &CommandSpec, key: &str) -> bool {
        self.each(command).any(|k| k.eq_ignore_ascii_case(key))
    }
}

impl Default for KeySet {
    fn default() -> Self {
        KeySet::OUTLOOK
    }
}
