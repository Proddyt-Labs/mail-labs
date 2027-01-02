// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How many messages of Exchange server accounts are downloaded whole at the same time (#3158, #3003
//! review): each may hold more than a hundred megabytes while it comes and is decoded, so there is a
//! place for each of [`MOST`], whatever asked for it.
//!
//! A run takes its place when it is connected and signed in, right before it asks for the message,
//! and gives it back when it has decoded it, or is over in any way. So a run that is called off
//! never has a place for long: while its answer comes it hears that at once, and while it connects
//! or signs in, which nothing interrupts, it has none. The next one, a reply the owner waits for,
//! say, is not held up by it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// Most messages downloaded whole at a time. The window waits for two at the most, one for the owner
/// and one in the background, whatever the number of accounts: any more are being given up.
pub(crate) const MOST: usize = 2;

/// How often a wait for a place looks at whether its run was called off.
const LOOK: Duration = Duration::from_millis(100);

/// The places there are, the same ones for everybody who has a clone of it.
#[derive(Clone)]
pub(crate) struct Places(Arc<Shared>);

struct Shared {
    most: usize,
    state: Mutex<State>,
    given_back: Condvar,
}

#[derive(Default)]
struct State {
    taken: usize,
    /// Most there have been taken at a time, and how many wait for one now.
    #[cfg(test)]
    most_taken: usize,
    #[cfg(test)]
    waiting: usize,
}

/// One run's place: given back when it is dropped, however the run ends.
pub(crate) struct Place(Arc<Shared>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.taken = state.taken.saturating_sub(1);
        drop(state);
        self.0.given_back.notify_all();
    }
}

impl Places {
    pub(crate) fn new() -> Places {
        Places::of(MOST)
    }

    pub(crate) fn of(most: usize) -> Places {
        Places(Arc::new(Shared { most, state: Mutex::default(), given_back: Condvar::new() }))
    }

    /// A place, once there is one; none when `stopped` says so first.
    pub(crate) fn wait(&self, stopped: &dyn Fn() -> bool) -> Option<Place> {
        let mut state = self.0.lock();
        #[cfg(test)]
        {
            state.waiting += 1;
        }
        let place = loop {
            if stopped() {
                break None;
            }
            if state.taken < self.0.most {
                state.taken = state.taken.saturating_add(1);
                break Some(Place(self.0.clone()));
            }
            state = self.0.given_back.wait_timeout(state, LOOK).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        };
        #[cfg(test)]
        {
            state.waiting -= 1;
            state.most_taken = state.most_taken.max(state.taken);
        }
        drop(state);
        place
    }

    /// How many are taken, how many wait for one, and the most ever taken at a time.
    #[cfg(test)]
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
        let state = self.0.lock();
        (state.taken, state.waiting, state.most_taken)
    }
}

#[cfg(test)]
#[path = "download_places_tests.rs"]
mod tests;
