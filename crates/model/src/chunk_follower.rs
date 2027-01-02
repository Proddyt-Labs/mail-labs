// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What was worked out from the messages of a mailbox, kept per chunk of their map
//! ([`Messages::chunks`]) and brought up to date by reading only the chunks changed since
//! ([`ChunkFollower`]).
//!
//! A stale answer kept here would be noticed by nobody, so this is what one who uses it may rely
//! on, and what is theirs to do.
//!
//! **A chunk counts as unchanged** when the map has, at the same place, the very allocation what
//! is kept was read from. It then holds the same messages, each the same allocation too. Nobody
//! has to say that a message changed: any way of changing one (a command, mail from a server,
//! content brought in or let go of) goes through `Arc::make_mut` on its chunk, and that never
//! changes in place an allocation a follower knows. While a copy of the map shares the chunk it
//! copies it; otherwise the follower's own [`Weak`] makes it move the messages to a new
//! allocation. The `Weak` also keeps the old address from being used again, so a new chunk is
//! never taken for the old one. It holds no message in memory: a chunk nobody else has is let go
//! of, and only its empty shell stays until the next step.
//!
//! The other way round nothing is promised: a chunk that is another allocation may hold the same
//! messages (one changed and changed back). It is given as changed, which costs time only.
//!
//! - **An undo or a redo** puts an earlier copy of the map in place. The chunks the change touched
//!   are other allocations than those read since, and are given as changed; the others are shared,
//!   and are not. An undo of what no step saw gives back what was read, and nothing is given.
//! - **Another mailbox** has the same places for its chunks (ids start low in each) but none of
//!   the allocations: every chunk is given, those it doesn't have as gone.
//! - **A chunk removed** (its last message deleted) is given as gone, once, with what was kept of
//!   it. One that comes back in its place is given as changed, with nothing kept of it.
//!
//! **What the follower can't see** is anything but the messages. What is kept must follow from the
//! chunk's messages alone, or the one who keeps it has to notice when the rest changes (the kind
//! of a folder, the accounts, the clock) and say so with [`ChunkFollower::clear`], or with
//! [`ChunkFollower::look_again`] for one message. The one part of a message that changes in place
//! is what its [`crate::encrypting::Sealed`] holds: nothing kept here may be worked out from that.
//!
//! **A step takes out what it gives.** A chunk given as changed is no longer kept, and is given
//! again at every step until [`ChunkFollower::keep`] is called for it: one forgotten, or left on
//! purpose because it couldn't be finished, is read again and never taken for up to date.

use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

use crate::messages::Chunk;
use crate::{Id, Messages};

/// What was worked out from each chunk of a map of messages (a `T`), kept until the chunk changes
/// (see the module).
pub struct ChunkFollower<T> {
    /// By the chunk's key in [`Messages::chunks`]: the chunk as it was read, and what was kept.
    kept: BTreeMap<Id, (Weak<Chunk>, T)>,
}

impl<T> Default for ChunkFollower<T> {
    fn default() -> Self {
        Self { kept: BTreeMap::new() }
    }
}

/// What differs between a map of messages and what a follower kept of it
/// ([`ChunkFollower::step`]). The follower no longer keeps any of it.
#[must_use = "what the step gives is no longer kept"]
pub struct ChunkStep<'a, T> {
    /// What was kept of the chunks no longer there, in order of id.
    pub gone: Vec<T>,
    /// The chunks to read, in order of id: new ones, and those changed since they were kept.
    pub changed: Vec<ChangedChunk<'a, T>>,
}

/// A chunk to read ([`ChunkStep::changed`]).
pub struct ChangedChunk<'a, T> {
    /// The chunk as it is now, for [`ChunkFollower::keep`] once it is read.
    pub chunk: &'a Arc<Chunk>,
    /// What was kept of it as it was; `None` when nothing was.
    pub was: Option<T>,
}

impl<T> ChunkFollower<T> {
    /// What changed in `messages` since what is kept was read, taken out of what is kept: what
    /// is left ([`ChunkFollower::values`]) is all of chunks that hold the same messages.
    pub fn step<'a>(&mut self, messages: &'a Messages) -> ChunkStep<'a, T> {
        let chunks = messages.chunks();
        let gone: Vec<Id> = self.kept.keys().filter(|key| !chunks.contains_key(key)).copied().collect();
        let gone = gone.iter().filter_map(|key| self.kept.remove(key)).map(|(_, kept)| kept).collect();
        let mut changed = Vec::new();
        for (key, chunk) in chunks {
            if self.kept.get(key).is_some_and(|(read, _)| std::ptr::eq(read.as_ptr(), Arc::as_ptr(chunk))) {
                continue;
            }
            changed.push(ChangedChunk { chunk, was: self.kept.remove(key).map(|(_, kept)| kept) });
        }
        ChunkStep { gone, changed }
    }

    /// Keeps `value`, worked out from every message of `chunk`, until the chunk changes.
    pub fn keep(&mut self, chunk: &Arc<Chunk>, value: T) {
        // (No chunk of a map is ever empty.)
        if let Some((id, _)) = chunk.first_key_value() {
            self.kept.insert(Messages::chunk_key(*id), (Arc::downgrade(chunk), value));
        }
    }

    /// The chunk that holds message `id` is given at the next step, though it hasn't changed: what
    /// is kept of it is no longer known to be right.
    pub fn look_again(&mut self, id: Id) {
        self.kept.remove(&Messages::chunk_key(id));
    }

    /// Every chunk is given at the next step, with nothing kept of any.
    pub fn clear(&mut self) {
        self.kept.clear();
    }

    /// What is kept, in order of id: of every chunk as of the last step, but for those it gave
    /// that weren't kept since.
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.kept.values().map(|(_, kept)| kept)
    }

    /// Whether something is kept of the chunk with this key ([`Messages::chunk_key`]).
    pub fn contains_key(&self, key: &Id) -> bool {
        self.kept.contains_key(key)
    }

    /// Of how many chunks something is kept.
    pub fn len(&self) -> usize {
        self.kept.len()
    }

    /// Whether nothing is kept.
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty()
    }
}
