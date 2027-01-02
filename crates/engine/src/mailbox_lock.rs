// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The lock beside a mailbox file (#517, #2184): `<mailbox>.lock`, held for as long as a program
//! works on the mailbox, let go of by the system however the program ends. The window and a
//! headless `mailcraft-cli mcp --file` take this same lock, so two of them never hold one file
//! (each would save over the other's work).

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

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

/// A mailbox held: let go of once the last copy of this is dropped.
#[derive(Clone, Debug)]
pub struct Lock(#[allow(dead_code)] Arc<File>);

/// A lock this process has, by its lock file as the system spells it.
struct Held {
    path: PathBuf,
    file: Weak<File>,
    /// Taken by [`share`] alone, for work beside the mailbox: whoever in this process then asks for
    /// the mailbox itself gets it.
    lent: bool,
}

static HELD: Mutex<Vec<Held>> = Mutex::new(Vec::new());

/// The lock beside `mailbox`: keep it for as long as the mailbox is held. Whoever takes it removes
/// the `.instance` file of a window that ended without closing: the port it names may be another
/// program's by now. `Ok(None)` when
/// there is no lock to be had (no lock file, a file system without locks): not guarded.
pub fn lock(mailbox: &Path) -> Result<Option<Lock>, Taken> {
    take(mailbox, false)
}

/// The lock of `mailbox` for work on the files beside it: the one this process holds already, or
/// taken now. `Taken` when another program has it: what is beside the mailbox is that one's to
/// change, and may be what it is writing at this moment.
pub(crate) fn share(mailbox: &Path) -> Result<Option<Lock>, Taken> {
    take(mailbox, true)
}

fn take(mailbox: &Path, share: bool) -> Result<Option<Lock>, Taken> {
    let lock_path = lock_path(mailbox);
    let mut all = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|held| held.file.strong_count() > 0);
    if std::fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink()) {
        // (A MailCraft before this one locks what the link leads to.)
        if crate::io::regular_file(&lock_path).is_ok_and(|theirs| matches!(theirs.try_lock(), Err(TryLockError::WouldBlock))) {
            return Err(Taken);
        }
        // (Two starts at this very moment: the second may take away the file the first just made, and both go on.
        // Whoever put the link there can take the lock file away at any time; each window then notices the
        // other's saves by the file, and keeps them.)
        log::warn!("{} is a link: a lock file of its own takes its place", lock_path.display());
        let _ = std::fs::remove_file(&lock_path).or_else(|_| std::fs::remove_dir(&lock_path));
    }
    let file = match crate::store::open_own(&lock_path, |o| o.create(true).truncate(false).write(true)) {
        Ok(f) => f,
        Err(e) => {
            log::warn!("no lock file {} ({e}): not guarding against a second window", lock_path.display());
            return Ok(None);
        }
    };
    let path = std::fs::canonicalize(&lock_path).unwrap_or(lock_path);
    if let Some(held) = all.iter_mut().find(|held| held.path == path && (share || held.lent))
        && let Some(file) = held.file.upgrade()
    {
        held.lent &= share;
        return Ok(Some(Lock(file)));
    }
    match file.try_lock() {
        Ok(()) => {
            // (Beside the very lock file that was taken, whatever has the folder's name by now.)
            let _ = std::fs::remove_file(path.with_extension("instance"));
            let file = Arc::new(file);
            all.push(Held { path, file: Arc::downgrade(&file), lent: share });
            Ok(Some(Lock(file)))
        }
        Err(TryLockError::WouldBlock) => Err(Taken),
        Err(TryLockError::Error(e)) => {
            log::warn!("{} can't be locked ({e}): not guarding against a second window", path.display());
            Ok(None)
        }
    }
}
