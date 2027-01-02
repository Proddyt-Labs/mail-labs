// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Small limits for tests of how a mailbox file is opened (the `test-support` feature, which only
//! the engine's own tests and the fuzz targets turn on): what a file may cost in memory, and
//! whether a file is read as a stream whatever its size; and a file system that gives no file a
//! second name. Set on a thread, for what that thread opens and saves.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

/// What a test opens mailbox files with on this thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Bytes of parsed values a file may cost (`load_limit`), in place of the machine's share.
    pub element_bytes: u64,
    /// A one-file mailbox is read as a stream however small it is.
    pub stream: bool,
}

thread_local! {
    static LIMITS: Cell<Option<Limits>> = const { Cell::new(None) };
}

/// Open mailboxes on this thread with `limits` while `f` runs.
pub fn with_limits<T>(limits: Limits, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Limits>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LIMITS.with(|l| l.set(self.0));
        }
    }
    let _restore = Restore(LIMITS.with(|l| l.replace(Some(limits))));
    f()
}

thread_local! {
    static NO_SECOND_NAMES: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` as on a file system where a file can't have a second name (a hard link), so that the
/// store makes copies instead, whatever the one the test runs on can do.
pub fn without_second_names<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            NO_SECOND_NAMES.with(|no| no.set(self.0));
        }
    }
    let _restore = Restore(NO_SECOND_NAMES.with(|no| no.replace(true)));
    f()
}

/// Whether a test set that on this thread.
pub(crate) fn no_second_names() -> bool {
    NO_SECOND_NAMES.with(Cell::get)
}

/// The limits a test set on this thread.
pub(crate) fn limits() -> Option<Limits> {
    LIMITS.with(Cell::get)
}

static HELD: Mutex<BTreeMap<PathBuf, Receiver<()>>> = Mutex::new(BTreeMap::new());

/// The word index of the mailbox at `mailbox`, in a folder that is there, is slow to open, once: until something
/// is sent. (A pipe in its place isn't waited for.)
pub fn hold_word_index(mailbox: &Path) -> Sender<()> {
    let (go_on, held) = channel();
    let dir = mailbox.parent().and_then(|dir| std::fs::canonicalize(dir).ok()).unwrap_or_default();
    let file = crate::store::words_file(&dir.join(mailbox.file_name().unwrap_or_default()));
    HELD.lock().unwrap_or_else(PoisonError::into_inner).insert(file, held);
    go_on
}

pub(crate) fn wait_to_open(file: &Path) {
    let held = HELD.lock().unwrap_or_else(PoisonError::into_inner).remove(file);
    if let Some(held) = held {
        let _ = held.recv();
    }
}
