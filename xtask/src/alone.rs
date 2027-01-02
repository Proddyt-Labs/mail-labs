// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One checkout's tests at a time on a machine. The network tests open thousands of loopback
//! connections, and each one keeps a port for a while after it closes (two minutes on Windows,
//! which has some 16,000 to hand out): the tests of two checkouts run side by side, as parallel
//! agents with a `CARGO_TARGET_DIR` each run them, use the ports up and fail in ways that look like
//! bugs ("the network couldn't get there"). The test step of `cargo xtask ci` holds this lock
//! while the tests run, so a second checkout's tests wait for the first's. It is best effort: only
//! checkouts with the same temporary directory share the lock, and when it can't be had the tests
//! run without it. `XTASK_CI_NO_WAIT=1` doesn't wait.
//!
//! Whoever holds the lock leaves its process id in a file beside it, for the others to say who they
//! wait for (not in the lock itself, which Windows lets nobody else read while it is held). The
//! lock goes with the process and the note doesn't, so the note is only ever what somebody wrote,
//! never proof of who holds the lock, and nothing but the message depends on it.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often a wait looks whether the lock is free, and whether it is somebody else's now.
const LOOK: Duration = Duration::from_millis(500);

/// The lock, in the temporary directory: every checkout that has the same one shares it.
pub fn path() -> PathBuf {
    std::env::temp_dir().join("mailcraft-xtask-test.lock")
}

/// Whether the value of `XTASK_CI_NO_WAIT` turns the waiting off: any but empty and `0`.
pub fn no_wait(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| !v.is_empty() && v != "0")
}

/// The lock, held until this is dropped or the process ends, however it ends.
#[derive(Debug)]
pub struct Held {
    note: PathBuf,
    lock: File,
}

impl Drop for Held {
    /// The note goes before the lock does. The lock is let go of by name: closing the file isn't
    /// enough while a program that another thread is starting still has it open.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.note);
        let _ = self.lock.unlock();
    }
}

/// Hold the lock at `path`. When somebody else holds it: `None` at once unless `wait`; otherwise
/// the wait is for them, and `waiting` is called with the process id they noted, if there is one
/// to read, and again when another id is noted (the lock passed to somebody else meanwhile).
pub fn hold(path: &Path, wait: bool, mut waiting: impl FnMut(Option<u32>)) -> Result<Option<Held>, String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    // Anything but a plain file there (a pipe, say, in a folder others write to) could hold the
    // opening up for good.
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(format!("{}: not a plain file", path.display()));
    }
    let lock = OpenOptions::new().create(true).truncate(false).write(true).open(path).map_err(failed)?;
    let note = note_beside(path);
    let mut said: Option<Option<u32>> = None;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if !wait => return Ok(None),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(failed(e)),
        }
        let holder = noted(&note);
        if said.is_none_or(|before| holder.is_some() && holder != before) {
            waiting(holder);
            said = Some(holder);
        }
        std::thread::sleep(LOOK);
    }
    write_note(&note);
    Ok(Some(Held { note, lock }))
}

/// Where whoever holds the lock at `path` notes its process id.
fn note_beside(path: &Path) -> PathBuf {
    path.with_extension("holder")
}

/// Notes this process as the holder. One that can't be written is done without. A new file each
/// time: whatever is at its place (left by a run that was killed, or a link to another file) is
/// taken away, not written to.
fn write_note(note: &Path) {
    let _ = std::fs::remove_file(note);
    if let Ok(mut file) = OpenOptions::new().create_new(true).write(true).open(note) {
        let _ = file.write_all(format!("{}\n", std::process::id()).as_bytes());
    }
}

/// The process id in `note`: `None` when there is none, or it isn't one written to its end. Only
/// a small plain file is opened, so that nothing left at its place can hold the tests up.
fn noted(note: &Path) -> Option<u32> {
    let meta = std::fs::symlink_metadata(note).ok()?;
    if !meta.is_file() || meta.len() > 16 {
        return None;
    }
    std::fs::read_to_string(note).ok()?.strip_suffix('\n')?.parse().ok()
}

#[cfg(test)]
#[path = "alone_tests.rs"]
mod tests;
