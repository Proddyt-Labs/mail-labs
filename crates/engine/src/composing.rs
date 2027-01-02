// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Several messages being written at once (#286), each named by an id.
//!
//! The current one is [`Session::compose`]: the one a command acts on when it names none (the
//! reading pane's; later the window in front, which the host sets with
//! [`Session::show_compose`]). The others wait in [`Session::composing`]. A command that acts on
//! a message being written ([`crate::CommandSpec::writing`]) takes an optional `compose` id: the
//! message it names is made current while the command runs, and the one that was current is
//! current again after it. An agent names it whenever more than one is open.

use serde_json::Value;

use crate::{CmdError, Compose, Session, p};

/// Most messages being written at once: twelve windows of their own and the reading pane's.
pub const MAX_COMPOSING: usize = 13;

/// Who began a message being written through the window's control channel ([`Compose::begun`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BegunBy {
    /// The owner's own script: theirs, as what they write is.
    Script,
    /// An agent (the channel doesn't tell one agent from another).
    Agent,
}

impl Session {
    /// Every message being written, the current one first.
    pub fn all_composing(&self) -> impl Iterator<Item = &Compose> {
        self.compose.iter().chain(self.composing.iter())
    }

    /// How many messages are being written.
    pub fn composing_count(&self) -> usize {
        self.all_composing().count()
    }

    /// The id of the current message being written.
    pub fn compose_id(&self) -> Option<u64> {
        self.compose.as_ref().map(|c| c.id)
    }

    /// The message being written with this id.
    pub fn composing_by_id(&self, id: u64) -> Option<&Compose> {
        self.all_composing().find(|c| c.id == id)
    }

    /// The message being written with this id, to mark it.
    pub fn composing_by_id_mut(&mut self, id: u64) -> Option<&mut Compose> {
        if self.compose.as_ref().is_some_and(|c| c.id == id) { self.compose.as_mut() } else { self.composing.iter_mut().find(|c| c.id == id) }
    }

    /// Note that the message being written `compose` (its id as a command answers it; `null`: the
    /// current one) was given something that the accounts `from` have ([`Compose::carries`]).
    pub(crate) fn note_carried(&mut self, compose: &Value, from: impl IntoIterator<Item = mailcraft_model::Id>) {
        let c = match compose.as_u64() {
            Some(id) => self.composing_by_id_mut(id),
            None => self.compose.as_mut(),
        };
        if let Some(c) = c {
            c.carries.extend(from);
        }
    }

    /// The message being written that a call with `params` acts on: the one its `compose` id
    /// names (read as the command reads it, `3.0` too), else the current one. A `compose` that
    /// names none open is none.
    pub fn compose_named(&self, params: &Value) -> Option<&Compose> {
        match params.get("compose") {
            None => self.compose.as_ref(),
            Some(_) => p::id_strict(params, "compose").ok().flatten().and_then(|id| self.composing_by_id(id)),
        }
    }

    /// Make the message being written with `id` the current one (the host: the reading pane's, or
    /// the window in front). `false` when none is open with that id.
    pub fn show_compose(&mut self, id: u64) -> bool {
        if self.compose_id() == Some(id) {
            return true;
        }
        let Some(at) = self.composing.iter().position(|c| c.id == id) else { return false };
        let c = self.composing.remove(at);
        if let Some(was) = self.compose.replace(c) {
            self.composing.push(was);
        }
        true
    }

    /// The id of the last message begun (0 before the first): one with a greater id was begun since.
    pub fn last_begun(&self) -> u64 {
        self.compose_seq
    }

    /// `result` is what a command answered that `by` ran with `params` through the window's
    /// control channel, and `before` what [`Session::last_begun`] said before it ran: a command that
    /// answers with a message that was there already began none, whatever its params. A message it began with something written in it counts as unchanged, since
    /// nobody has touched it since, but its text is nowhere else: it is marked, with who began it
    /// ([`Compose::begun`]), so that nothing else that closes it drops it.
    pub fn note_begun(&mut self, by: BegunBy, before: u64, params: &Value, result: &Value) {
        let Some(id) = result.get("compose").and_then(Value::as_u64).filter(|id| *id > before) else { return };
        let written = |key: &str| params.get(key).and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty());
        if !["to", "cc", "bcc", "subject", "body", "mailto"].iter().any(|key| written(key)) {
            return;
        }
        if let Some(c) = self.compose.iter_mut().chain(self.composing.iter_mut()).find(|c| c.id == id && c.draft.is_none()) {
            c.begun = Some(by);
        }
    }

    /// Close every message being written, without saving any (all the mailbox's data is removed).
    pub fn close_all_composing(&mut self) {
        self.compose = None;
        self.composing.clear();
    }

    /// Open `c` as another message being written, with an id of its own, and answer the id. It is
    /// the current one, but for one an agent opens while the owner is writing in the current
    /// one: that one waits behind it, and the owner's stays where they are writing (#286). More
    /// than [`MAX_COMPOSING`] are refused.
    pub(crate) fn open_compose(&mut self, mut c: Compose) -> Result<u64, CmdError> {
        if self.composing_count() >= MAX_COMPOSING {
            return Err(failed!(
                "{n} messages are being written already, the most there can be at once; send, save or close one first",
                n = MAX_COMPOSING
            ));
        }
        self.compose_seq = self.compose_seq.saturating_add(1);
        c.id = self.compose_seq;
        // An agent or a script started it, including headless MCP and the CLI: Save Draft keeps that (#1584).
        if self.agent.is_some() || self.scripted {
            c.agent_started = true;
        }
        let behind = self.agent.is_some() && self.compose.as_ref().is_some_and(|c| c.owner_changed);
        if behind {
            self.composing.push(c);
        } else if let Some(was) = self.compose.replace(c) {
            self.composing.push(was);
        }
        Ok(self.compose_seq)
    }

    /// Give an id to a message being written that has none (one a host put there itself), and
    /// make one current when there is none: the one put aside last.
    fn number_composing(&mut self) {
        if self.compose.is_none() {
            self.compose = self.composing.pop();
        }
        let mut seq = self.compose_seq;
        for c in self.compose.iter_mut().chain(self.composing.iter_mut()) {
            if c.id == 0 {
                seq = seq.saturating_add(1);
                c.id = seq;
            }
        }
        self.compose_seq = seq;
    }

    /// [`Session::run`]: on the message being written that `params` names (`compose`), else on the
    /// current one.
    pub(crate) fn run_on_message(&mut self, id: &str, params: &Value) -> Result<Value, CmdError> {
        // A command run by another (Save Draft first) acts on the message the outer one acts on.
        let outer = self.in_command();
        if !outer {
            self.number_composing();
        }
        let writing = self.registry.get(id).is_some_and(|spec| spec.writing);
        let named = if writing && params.is_object() { p::id_strict(params, "compose")? } else { None };
        if writing && named.is_none() && !outer && self.agent.is_some() && self.composing_count() > 1 {
            return Err(failed!(
                "{n} messages are being written: name the one `{command}` is for with `compose`, its id (`ui.inspect` lists them under `beingWritten`)",
                n = self.composing_count(),
                command = id
            ));
        }
        let result = match named {
            None => self.run_here(id, params),
            Some(target) => {
                if self.composing_by_id(target).is_none() {
                    return Err(failed!("no message being written has the id {id}", id = target));
                }
                let mut bare = params.clone();
                if let Some(map) = bare.as_object_mut() {
                    map.remove("compose");
                }
                self.run_named(target, id, &bare)
            }
        };
        // The current one closed, the one put aside last is current again.
        if !outer {
            self.number_composing();
        }
        result
    }

    /// Run `id` with the message being written `target` current, and the one that was current
    /// current again after it, whatever became of `target` (closed, sent, or still open).
    fn run_named(&mut self, target: u64, id: &str, params: &Value) -> Result<Value, CmdError> {
        let was = self.compose_id();
        if was == Some(target) {
            return self.run_here(id, params);
        }
        let Some(at) = self.composing.iter().position(|c| c.id == target) else {
            return Err(failed!("no message being written has the id {id}", id = target));
        };
        // The one current waits with the others meanwhile, so that the command sees every one.
        let c = self.composing.remove(at);
        if let Some(current) = self.compose.replace(c) {
            self.composing.push(current);
        }
        let result = self.run_here(id, params);
        // The one that was current is current again; `target`, unless the command closed it,
        // waits where it waited.
        if let Some(was) = was
            && let Some(i) = self.composing.iter().position(|c| c.id == was)
        {
            let back = self.composing.remove(i);
            if let Some(acted) = self.compose.replace(back) {
                let at = at.min(self.composing.len());
                self.composing.insert(at, acted);
            }
        }
        result
    }
}
