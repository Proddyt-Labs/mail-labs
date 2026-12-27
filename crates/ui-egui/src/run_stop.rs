// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calling a Send/Receive off ([`RunStop`]).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The stop of the Send/Receive under way, shared by the window and the host. Each run has a flag
/// of its own, made when it starts: a run called off stays so when the next one starts, however
/// long it still waits (for the owner to answer the system's question about a key, say), and
/// what it does to its flag is nothing to the next one (#3226).
#[derive(Clone, Debug, Default)]
pub struct RunStop(Arc<Mutex<Arc<AtomicBool>>>);

impl RunStop {
    /// A run starts: its flag, not set, which [`RunStop::store`] sets from now on.
    pub fn begin(&self) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = flag.clone();
        flag
    }

    /// The flag of the run started last.
    pub fn current(&self) -> Arc<AtomicBool> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether the run started last is called off.
    pub fn load(&self, order: Ordering) -> bool {
        self.current().load(order)
    }

    /// Call the run started last off (or, in a test, not).
    pub fn store(&self, stopped: bool, order: Ordering) {
        self.current().store(stopped, order);
    }
}
