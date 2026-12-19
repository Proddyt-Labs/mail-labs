// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The lock beside a mailbox file (#517, #2184): `<mailbox>.lock`, held for as long as a program
//! works on the mailbox, let go of by the system however the program ends. The window and a
//! headless `mailcraft-cli mcp --file` take this same lock, so two of them never hold one file
//! (each would save over the other's work).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

/// Another program holds the lock.
#[derive(Debug, PartialEq, Eq)]
pub struct Taken;

/// `<mailbox>.<what>`, beside the mailbox.
pub fn beside(mailbox: &Path, what: &str) -> PathBuf {
    let mut name = mailbox.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(what);
    mailbox.with_file_name(name)
}

/// The file a mailbox path stands for, as the store opens it: where a link leads. The lock (and
/// the window's `.instance` file) go beside it, so two names of one mailbox share them.
pub fn resolved(mailbox: &Path) -> PathBuf {
    crate::store::resolve(mailbox)
}

/// The lock file of `mailbox`.
pub fn lock_path(mailbox: &Path) -> PathBuf {
    beside(&resolved(mailbox), "lock")
}

/// The lock beside `mailbox`: keep the file for as long as the mailbox is held. `Ok(None)` when
/// there is no lock to be had (no lock file, a file system without locks): not guarded.
pub fn lock(mailbox: &Path) -> Result<Option<File>, Taken> {
    let lock_path = lock_path(mailbox);
    let file = match OpenOptions::new().create(true).truncate(false).write(true).open(&lock_path) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("no lock file {} ({e}): not guarding against a second window", lock_path.display());
            return Ok(None);
        }
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(Taken),
        Err(TryLockError::Error(e)) => {
            log::warn!("{} can't be locked ({e}): not guarding against a second window", lock_path.display());
            Ok(None)
        }
    }
}
