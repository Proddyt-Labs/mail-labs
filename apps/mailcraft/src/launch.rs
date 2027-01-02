// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mailbox the window starts with, read on a thread of its own so that the window is there
//! at once (#519; `mailcraft_ui_egui::opening`). What the thread reads is counted for the opening
//! screen; a panic on it is caught and is a mailbox that couldn't be read.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use mailcraft_engine::io::OpenProgress;
use mailcraft_host::{SecretStore, mailbox_keys};
use mailcraft_model::Mailbox;
use mailcraft_ui_egui::opening::{Arrival, Trouble};
use zeroize::Zeroizing;

/// Do `job` on a thread of its own and hand what it read through the receiver, then `wake` the
/// window. A panic on the way is a mailbox that couldn't be read ([`Trouble::Stopped`]).
pub fn start(job: impl FnOnce() -> Arrival + Send + 'static, wake: impl Fn() + Send + 'static) -> Receiver<Arrival> {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("opening the mailbox".into()).spawn(move || {
        let arrival = std::panic::catch_unwind(AssertUnwindSafe(job)).unwrap_or_else(|_| {
            log::error!("opening the mailbox stopped unexpectedly; MailCraft starts with an empty mailbox and leaves the file as it is");
            Arrival::unreadable(Trouble::Stopped)
        });
        let _ = tx.send(arrival);
        wake();
    });
    // Without the thread the window hears nothing, and says the mailbox couldn't be opened.
    if let Err(e) = spawned {
        log::error!("couldn't start opening the mailbox: {e}");
    }
    rx
}

/// Whether this installation was used before this start ([`note_saves`]).
static USED_BEFORE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// From now on what is saved is noted in the settings folder `settings`
/// ([`mailcraft_engine::store::own`]). `used_before`: the installation's preferences were there.
pub fn note_saves(settings: &std::path::Path, used_before: bool) {
    mailcraft_engine::store::own::note_saves_in(settings);
    let _ = USED_BEFORE.set(used_before);
}

/// Whether the mailbox the window starts with is the installation's own, which a version that noted
/// nothing wrote last: so it is once in its life, at the first start with its own mailbox (`ours`: in
/// the place its settings have for it) since there are notes, when it was used before. Never one that
/// was named to start with, nor in a run that keeps nothing.
fn updated(ours: bool) -> bool {
    // (Told again to an opening that had to ask for the mailbox's key first.)
    static UPDATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    ours && *UPDATED.get_or_init(|| USED_BEFORE.get().is_some_and(|used| mailcraft_engine::store::own::first_start() && *used))
}

/// The mailbox to start with and the file it is kept in (none for the sample, or without
/// preferences), counting what is read of the file in `progress`, with what the owner is told
/// first when the file couldn't be read, was damaged or was repaired.
///
/// An encrypted mailbox is unlocked with its key from the credential store `store`, or with the
/// recovery key `typed`, which the store then keeps again. Where neither opens it, nothing is read,
/// written or begun anew: the opening screen says so and asks ([`Trouble::Locked`]).
pub fn first_mailbox(
    sample: bool,
    chosen: Option<PathBuf>,
    progress: &OpenProgress,
    store: Option<&Arc<dyn SecretStore>>,
    typed: Option<Zeroizing<String>>,
) -> Arrival {
    let now = mailcraft_time::now();
    if sample {
        return Arrival::opened(mailcraft_engine::sample::mailbox(now, mailcraft_time::local_offset_minutes(now)), None);
    }
    let ours = chosen.is_none();
    let path = chosen.or_else(|| crate::default_mailbox_path().filter(|_| crate::prefs_enabled()));
    let Some(path) = path else { return Arrival::opened(Mailbox::with_local_account("", ""), None) };
    // (Before it is looked at whether there is one: a file put there later isn't from before the update.)
    let updated = updated(ours);
    // An encrypted mailbox's content without its file: neither a first start nor a mailbox in the clear
    // until its owner says so.
    if mailcraft_engine::store::convert::in_sealed_place(&path) {
        log::error!("{}: {}", path.display(), mailcraft_engine::store::convert::PLAIN_HERE);
        return Arrival::unreadable(Trouble::PlainHere(path));
    }
    match path.try_exists() {
        Ok(true) => {}
        Ok(false) => {
            if let Some(to) = mailcraft_engine::store::leads_nowhere(&path) {
                log::error!("{}: its name leads to {}, where nothing is; nothing is begun there", path.display(), to.display());
                return Arrival::unreadable(Trouble::LeadsNowhere(to));
            }
            // A first start: the settings folder has to be there for the mailbox to be saved in it.
            if ours && let Some(dir) = path.parent() {
                let _ = mailcraft_engine::store::create_private_dir_all(dir);
            }
            mailcraft_engine::store::begin_at(&path);
            return Arrival::opened(Mailbox::with_local_account("", ""), Some(path));
        }
        // Whether the file is there can't be told (access refused, a folder on another computer
        // out of reach, …): it may well be, so this is no first start. An empty mailbox kept in
        // its place would be saved over it as soon as anything changed (#1425).
        Err(e) => {
            let why = format!("{}: MailCraft couldn't look at the mailbox file ({e})", path.display());
            log::error!("{why}");
            return Arrival::unreadable(Trouble::Unreadable(why));
        }
    }
    if mailcraft_engine::store::is_locked(&path) {
        let unlocked = match typed {
            Some(typed) => mailbox_keys::unlock(&path, &typed, store).map(|_| ()),
            None => match store {
                Some(store) => mailcraft_engine::store::unlock_with(&path, &mailbox_keys::Keys(store.clone())),
                None => Err(mailcraft_engine::store::seal::LOCKED.to_string()),
            },
        };
        if let Err(why) = unlocked {
            log::error!("the encrypted mailbox stays closed: {why}");
            return Arrival::unreadable(Trouble::Locked(why));
        }
    }
    match mailcraft_engine::store::open_first(&path, progress, updated) {
        Ok(opened) => {
            if let Some(notice) = opened.notice() {
                log::warn!("{}: {notice}", path.display());
            }
            let damaged = opened.lost_saves > 0 || opened.unfinished > 0 || opened.lost_records > 0;
            let trouble = if damaged {
                Some(Trouble::Damaged)
            } else if opened.repaired > 0 {
                Some(Trouble::Repaired(opened.repaired))
            } else {
                None
            };
            Arrival {
                unavailable: opened.unavailable,
                again: opened.again,
                unchecked: opened.unchecked,
                damaged,
                trouble,
                ..Arrival::opened(opened.mailbox, Some(path))
            }
        }
        Err(e) => {
            // Never write over a mailbox that couldn't be read: start empty, keep nothing, say why.
            log::error!("{e}");
            Arrival::unreadable(Trouble::Unreadable(e))
        }
    }
}

#[cfg(test)]
#[path = "launch_tests.rs"]
mod launch_tests;
