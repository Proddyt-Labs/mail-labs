// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The system's temporary folder, which on Linux and the BSDs everyone who uses the computer lists
//! and writes to: what MailCraft puts there (a screenshot, messages dragged out, an attachment
//! being previewed) is the owner's mail, so it goes into a new folder that only the owner opens.
//!
//! This is the one place that asks where the temporary folder is, and it gives the place to
//! nobody: a [`TempPlace`] makes private folders in it and takes old ones away, nothing else.
//! `cargo xtask temp-folder` fails on any other use outside the tests.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How many random letters and digits end a folder's name.
const RANDOM: usize = 16;

/// A folder this old is a leftover: what is put in one is read at once, or within the hour a drag's
/// files stay (`drag_out::KEEP`), so no running copy of the program is still using it.
const STALE: Duration = Duration::from_secs(24 * 60 * 60);

/// Where private folders are made: the system's temporary folder, or a test's stand-in for it.
pub struct TempPlace(PathBuf);

impl TempPlace {
    pub fn system() -> Self {
        Self(std::env::temp_dir())
    }

    /// `folder` in place of the system's temporary folder, for a test.
    pub fn at(folder: &Path) -> Self {
        Self(folder.to_path_buf())
    }

    /// A new folder, `prefix` and random letters and digits: made for its owner alone (0700 on
    /// Unix; on Windows it has the access of the temporary folder, which is in the owner's
    /// profile), and never through anything already at its name, where another is tried. It goes
    /// when the value is dropped, unless it is kept.
    pub fn folder(&self, prefix: &str) -> std::io::Result<tempfile::TempDir> {
        let mut builder = tempfile::Builder::new();
        builder.prefix(prefix).rand_bytes(RANDOM);
        // (Left to itself `tempfile` makes a folder as the umask has it: 0755, open to everyone.)
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        builder.tempdir_in(&self.0)
    }

    /// Takes away the folders an earlier run left: those `ours` knows by their exact name
    /// ([`is_made`]) that are real folders (never a link), are this user's, and are [`STALE`].
    pub fn sweep(&self, ours: impl Fn(&str) -> bool) {
        self.sweep_as(ours, SystemTime::now(), this_user());
    }

    /// [`TempPlace::sweep`], at the time `now`, for the user `user`.
    pub(crate) fn sweep_as(&self, ours: impl Fn(&str) -> bool, now: SystemTime, user: Option<u32>) {
        let Ok(entries) = std::fs::read_dir(&self.0) else { return };
        for entry in entries.flatten() {
            if !entry.file_name().to_str().is_some_and(&ours) {
                continue;
            }
            let path = entry.path();
            // (`remove_dir_all` follows no link either, in the folder or in its place.)
            if is_leftover(&path, now, user)
                && let Err(e) = std::fs::remove_dir_all(&path)
            {
                log::warn!("a folder an earlier run left in the temporary folder couldn't be taken away: {e}");
            }
        }
    }

    /// Takes away the file `name` that a version before this one wrote at the same name each time, when
    /// it is a plain file (never a link), this user's, and [`STALE`].
    pub fn sweep_file(&self, name: &str) {
        let path = self.0.join(name);
        let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
        if meta.is_file()
            && is_stale(&meta, SystemTime::now())
            && is_owned_by(&meta, this_user())
            && let Err(e) = std::fs::remove_file(&path)
        {
            log::warn!("a file an earlier version left in the temporary folder couldn't be taken away: {e}");
        }
    }
}

/// Whether `name` is one [`TempPlace::folder`] gives for `prefix`, to the letter.
pub fn is_made(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|rest| rest.len() == RANDOM && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Whether what is at `path` is a real folder of `user`'s that nothing changed in for [`STALE`].
fn is_leftover(path: &Path, now: SystemTime, user: Option<u32>) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    meta.is_dir() && is_stale(&meta, now) && is_owned_by(&meta, user)
}

fn is_stale(meta: &std::fs::Metadata, now: SystemTime) -> bool {
    meta.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age > STALE)
}

#[cfg(unix)]
fn is_owned_by(meta: &std::fs::Metadata, user: Option<u32>) -> bool {
    Some(std::os::unix::fs::MetadataExt::uid(meta)) == user
}

/// The standard library doesn't say whose a folder is here (Windows); the temporary folder is in
/// the owner's own profile.
#[cfg(not(unix))]
fn is_owned_by(_: &std::fs::Metadata, _: Option<u32>) -> bool {
    true
}

/// The user this program runs as, whose are the files it makes.
#[cfg(unix)]
pub(crate) fn this_user() -> Option<u32> {
    Some(rustix::process::geteuid().as_raw())
}

#[cfg(not(unix))]
pub(crate) fn this_user() -> Option<u32> {
    None
}
