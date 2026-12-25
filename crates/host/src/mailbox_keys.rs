// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The keys of encrypted mailboxes in the system's credential store, and what a front end does with
//! them: turning a mailbox's encryption on and off, showing its recovery key again, and opening one
//! whose key the store hasn't got with its recovery key.
//!
//! A key is kept under `mailbox-key:<id>`, the id being the random one in the mailbox file's header
//! ([`mailcraft_engine::store::seal`]), written as its recovery key is, so that what is read back is
//! checked. **It is stored and read back before anything is converted**: with no credential store
//! that works, encryption isn't turned on. A key stays in the store after encryption is turned off
//! (a backup of the encrypted mailbox may be all there is of it one day); removing MailCraft's data
//! from the computer takes it out.
//!
//! Every job may wait for the owner to unlock the store and for the disk: on a background thread
//! only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use mailcraft_engine::store::convert::{self, Agreed, ConvertProgress, Converted, Lost, Refused};
use mailcraft_engine::store::seal::{LOCKED, MailboxId, MailboxKey, MailboxKeys};
use mailcraft_engine::store::{self};
use zeroize::Zeroizing;

use crate::secrets::{SecretStore, StoreState, StoreTrouble};

/// Why encryption isn't turned on where there is no credential store that works.
pub const NO_STORE: &str = "The system's credential store couldn't keep the key and give it back, so the mailbox wasn't encrypted: without it MailCraft couldn't open the mailbox at the next start.";
/// What the owner is told when the key they ask to see isn't there.
pub const NOT_KEPT: &str = "The key isn't in the system's credential store. The recovery key you wrote down is the only copy.";

/// What the key of the mailbox `id` is kept under.
pub fn entry(id: &MailboxId) -> String {
    format!("mailbox-key:{}", id.hex())
}

/// The credential store as the engine asks it for a mailbox's key.
pub struct Keys(pub Arc<dyn SecretStore>);

impl MailboxKeys for Keys {
    fn key(&self, id: &MailboxId) -> Result<Option<MailboxKey>, String> {
        match self.0.read(&entry(id)) {
            Ok(Some(text)) => {
                let text = Zeroizing::new(text);
                MailboxKey::from_recovery(&text).map(Some).map_err(|_| "what the system's credential store keeps for it isn't a key".to_string())
            }
            // (One that is shut may find nothing and say nothing of it.)
            missing => match self.0.take_trouble().or_else(|| match self.0.state() {
                StoreState::Shut => Some(StoreTrouble::Locked),
                StoreState::Unreachable => Some(StoreTrouble::Unavailable),
                StoreState::Open | StoreState::PartlyShut => None,
            }) {
                Some(StoreTrouble::Locked) => Err("the system's credential store is locked".into()),
                Some(StoreTrouble::Unavailable) => Err("the system's credential store isn't running".into()),
                None => missing.map(|_| None).map_err(|_| "the system's credential store couldn't be read".into()),
            },
        }
    }
}

/// A key for a mailbox that isn't encrypted yet, in the store already, for its owner to write down.
pub struct Prepared {
    id: MailboxId,
    key: MailboxKey,
    /// The copies of the mailbox in the clear that its owner was shown: they go when it is encrypted.
    pub copies: Vec<PathBuf>,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared").field("id", &self.id).field("copies", &self.copies.len()).finish_non_exhaustive()
    }
}

impl Prepared {
    pub fn recovery(&self) -> Zeroizing<String> {
        self.key.recovery()
    }

    /// Whether `typed` is the group `n` of the recovery key, counted from 1.
    pub fn has_group(&self, n: usize, typed: &str) -> bool {
        self.key.has_group(n, typed)
    }

    /// Which group the owner is asked to type back: not one they can know beforehand.
    pub fn asked_group(&self) -> usize {
        let sum = self.id.hex().bytes().fold(0usize, |sum, b| sum.wrapping_add(usize::from(b)));
        // (Not the first: it is what a glance takes in.)
        sum.checked_rem(mailcraft_engine::store::seal::RECOVERY_GROUPS.saturating_sub(1)).unwrap_or(0).saturating_add(2)
    }
}

/// What a front end asks for.
pub enum Job {
    /// Make a key for the mailbox at `path`, and keep it in the store. `copies`: those in the clear
    /// beside it ([`convert::plain_copies`]) that its owner was shown, and agreed to lose.
    Prepare {
        path: PathBuf,
        copies: Vec<PathBuf>,
    },
    /// The owner didn't go on: the key made is let go of.
    Forget {
        prepared: Box<Prepared>,
    },
    /// Encrypt the mailbox at `path`: its owner has the recovery key. `without`: the missing or
    /// damaged parts they agreed to go on without ([`Answer::Missing`]).
    TurnOn {
        path: PathBuf,
        prepared: Box<Prepared>,
        without: Lost,
        progress: Arc<ConvertProgress>,
    },
    TurnOff {
        path: PathBuf,
        without: Lost,
        progress: Arc<ConvertProgress>,
    },
    /// What a change of the encryption of the mailbox at `path` left beside it: remove it
    /// ([`convert::remove_left`]), or move its folders aside ([`convert::set_aside`]).
    Left {
        path: PathBuf,
        remove: bool,
    },
    /// What a change of the encryption of the mailbox at `path` left beside it ([`convert::left_behind`]),
    /// and whether it can be removed ([`convert::removable`], which reads the mailbox file).
    LookAtLeft {
        path: PathBuf,
    },
    /// The recovery key of the encrypted mailbox at `path`, to be shown again.
    Recovery {
        path: PathBuf,
    },
    /// Unlock the mailbox at `path` with the recovery key `typed`, and keep it in the store again.
    Unlock {
        path: PathBuf,
        typed: Zeroizing<String>,
    },
}

/// What came of it.
pub enum Answer {
    Prepared(Box<Prepared>),
    Forgotten,
    Converted(Converted),
    /// Nothing was changed: these parts of the mail are missing or damaged, and the owner is asked
    /// whether to go on without them. The key made for it, still in the store, comes back.
    Missing {
        lost: Lost,
        prepared: Option<Box<Prepared>>,
    },
    /// What was left, and whether it can be removed.
    Leftovers {
        files: Vec<PathBuf>,
        fit: bool,
    },
    /// What was left is gone, but for these.
    Removed(Vec<PathBuf>),
    /// What was left is moved aside, as these.
    MovedAside(Vec<PathBuf>),
    Recovery(Zeroizing<String>),
    /// Unlocked; whether the store has the key again.
    Unlocked {
        kept: bool,
    },
}

/// Do `job` with the credential store `keys` (`None`: this computer has none).
pub fn run(job: Job, keys: Option<Arc<dyn SecretStore>>) -> Result<Answer, String> {
    match job {
        Job::Prepare { path, copies } => {
            let keys = keys.ok_or(NO_STORE)?;
            match store::sealed_id(&path)? {
                None => {}
                Some(_) => return Err("this mailbox is encrypted already".into()),
            }
            convert::copies_here(&path)?;
            let prepared =
                Prepared { id: MailboxId::random().map_err(|e| e.to_string())?, key: MailboxKey::random().map_err(|e| e.to_string())?, copies };
            if keep(&keys, &prepared.id, &prepared.key) {
                Ok(Answer::Prepared(Box::new(prepared)))
            } else {
                keys.delete(&entry(&prepared.id));
                Err(NO_STORE.into())
            }
        }
        Job::Forget { prepared } => {
            if let Some(keys) = keys {
                keys.delete(&entry(&prepared.id));
            }
            Ok(Answer::Forgotten)
        }
        Job::TurnOn { path, prepared, without, progress } => {
            let keys = keys.ok_or(NO_STORE)?;
            // (Looked at again: it was a while ago.)
            if !is_kept(&keys, &prepared.id, &prepared.key) && !keep(&keys, &prepared.id, &prepared.key) {
                return Err(NO_STORE.into());
            }
            let agreed = Agreed { without, copies: prepared.copies.clone() };
            let done = match convert::encrypt(&path, prepared.id, &prepared.key, &agreed, &progress) {
                Err(Refused::Missing(lost)) => return Ok(Answer::Missing { lost, prepared: Some(prepared) }),
                done => done,
            };
            // A mailbox that is still in the clear needs no key; one that can't be looked at might.
            if done.is_err() && matches!(store::sealed_id(&path), Ok(None)) {
                keys.delete(&entry(&prepared.id));
            }
            done.map(Answer::Converted).map_err(|e| e.to_string())
        }
        Job::TurnOff { path, without, progress } => match convert::decrypt(&path, &without, &progress) {
            Ok(done) => Ok(Answer::Converted(done)),
            Err(Refused::Missing(lost)) => Ok(Answer::Missing { lost, prepared: None }),
            Err(Refused::Why(why)) => Err(why),
        },
        Job::LookAtLeft { path } => Ok(Answer::Leftovers { files: convert::left_behind(&path), fit: convert::removable(&path) }),
        Job::Left { path, remove: true } => convert::remove_left(&path).map(Answer::Removed),
        Job::Left { path, remove: false } => convert::set_aside(&path).map(Answer::MovedAside),
        Job::Recovery { path } => {
            let id = store::sealed_id(&path)?.ok_or("this mailbox isn't encrypted")?;
            let key = match keys {
                Some(keys) => Keys(keys).key(&id)?,
                None => None,
            };
            key.map(|key| Answer::Recovery(key.recovery())).ok_or_else(|| NOT_KEPT.to_string())
        }
        Job::Unlock { path, typed } => unlock(&path, &typed, keys.as_ref()).map(|kept| Answer::Unlocked { kept }),
    }
}

/// Unlock the encrypted mailbox at `path` with the recovery key `typed`; whether the store has the
/// key again after. A wrong one unlocks and keeps nothing.
pub fn unlock(path: &Path, typed: &str, keys: Option<&Arc<dyn SecretStore>>) -> Result<bool, String> {
    let key = MailboxKey::from_recovery(typed).map_err(|e| e.to_string())?;
    let id = store::sealed_id(path)?.ok_or(LOCKED)?;
    store::unlock(path, &key)?;
    let kept = keys.is_some_and(|keys| is_kept(keys, &id, &key) || keep(keys, &id, &key));
    if !kept {
        log::warn!(
            "the key of the encrypted mailbox couldn't be kept in the system's credential store: its recovery key is asked for at the next start"
        );
    }
    Ok(kept)
}

/// Keep `key` in the store, and read it back.
fn keep(keys: &Arc<dyn SecretStore>, id: &MailboxId, key: &MailboxKey) -> bool {
    keys.set(&entry(id), &key.recovery()).is_ok() && is_kept(keys, id, key)
}

fn is_kept(keys: &Arc<dyn SecretStore>, id: &MailboxId, key: &MailboxKey) -> bool {
    keys.read(&entry(id)).ok().flatten().map(Zeroizing::new).is_some_and(|text| *text == *key.recovery())
}

#[cfg(test)]
#[path = "mailbox_keys_tests.rs"]
mod tests;
