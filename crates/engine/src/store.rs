// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mailbox on disk, kept so that saving it costs what changed rather than what it holds.
//!
//! One self-contained file ([`crate::io::write_mailbox`]) carries every attachment as base64 and is
//! written whole each time: right for an export, hopeless for years of mail that change with every
//! message read. The mailbox a program works on is kept in two parts instead:
//!
//! ```text
//! mailbox.mailcraft           the mailbox without its content (format 3, a log of records, see
//!                             store_index.rs): accounts, folders, every message's headers and
//!                             flags, contacts, events, tasks, and for each message the content it
//!                             keeps outside: [SHA-256, length]
//! mailbox.mailcraft.blobs/    the content, one file per distinct body or attachment
//!     3f/3f2a…                named by the SHA-256 of its bytes (64 lowercase hex digits), in a
//!                             folder named by the first two
//!     headers-<n>.pack        messages' header blocks, packed (#1376, store_pack.rs)
//! ```
//!
//! - **What moves out:** a body or an attachment of more than [`INLINE_MAX`] bytes. A content file
//!   is written once and never changed. The same file attached to ten messages is kept once (and
//!   shared in memory).
//! - **Saving** ([`save`]) writes the content files that aren't there yet, then appends to the
//!   mailbox file a record for each message, contact, event or task that changed or went (and one
//!   for the rest of the mailbox when that changed), closed by a commit, in one write flushed to
//!   the disk: a save after a message was read appends a few hundred bytes, however large the
//!   mailbox. A crash in the middle leaves records no commit closes, which are not read. When
//!   what was appended outgrows the mailbox itself, the whole file is written again (compacted)
//!   to a temporary file beside it, flushed and renamed over. [`Saver`] does all this on a thread
//!   of its own for a window that must not wait.
//! - **Opening** ([`open`]) reads one self-contained file (format 1), the JSON mailbox file of the
//!   form before this one (format 2, with the same content folder), or this form. Either of the
//!   first two becomes this form the first time a changed mailbox is saved, written whole and
//!   renamed over (until then the old file is the mailbox), and the old file is kept beside it as
//!   `mailbox.mailcraft.format1` or `.format2`. A format 1 file too large to hold in memory whole is read as a stream
//!   (`store_stream.rs`, #649): its content goes to the content folder as each message is read. Everything read back is hostile: a content file is
//!   taken only when it is a plain file of the length and SHA-256 the mailbox file names; names
//!   are 64 hex digits or nothing; sizes are capped; a record counts only whole, with its
//!   checksum, and closed by a commit. Bytes after the last commit (a save cut short, or damage)
//!   are reported, and so is a save left out because a record of it is damaged (the saves after
//!   it are read: [`Opened::notice`]); either way the file is kept aside as
//!   `mailbox.mailcraft.damaged-<time>` before it is next written.
//! - **What comes into memory** ([`fill`]): every message's headers, and the bodies of the newest
//!   mail (by date) up to a budget, the smaller of [`MAX_CONTENT`] and a sixteenth of the
//!   machine's memory ([`body_budget`]). Attachments, and the bodies of older mail, stay on disk
//!   and are named on the message ([`mailcraft_model::Attachment::kept`], [`Message::kept`]);
//!   they are read when something needs them ([`fetch`], behind `Session::content`): a message
//!   shown, searched, answered, exported or sent, a file saved. What is fetched is kept for a
//!   while in a cache bounded by bytes ([`CACHE_MAX`]); what a session brings into its messages
//!   is let go of again, the longest unused first, past a budget of its own, when it is safely
//!   on disk ([`evictable`]). Each part not loaded is looked for on disk when the mailbox opens
//!   (a stat, within a time cap), so that what is missing is told apart from what is merely not
//!   loaded: the first is reported, the second only noted.
//!   Content that is missing or damaged never stops the mailbox from opening: the message keeps
//!   everything else and says its text is unavailable, and what the mailbox file said about it
//!   is written back unchanged, so content that turns up again (a folder copied late) is found
//!   the next time.
//! - **Sweeping** ([`sweep`]) removes content files the mailbox file no longer names, never one
//!   written in the last few minutes: a save in flight has written its content before its mailbox
//!   file names it. Nothing a damaged mailbox file kept aside names is swept (every name found
//!   anywhere in it): it may name content the mailbox no longer does. Nor is the content a
//!   message still in memory keeps on disk (an Undo step after it was deleted), though the file
//!   no longer names it.
//!
//! - **Encrypted, when its owner chose that** ([`seal`], [`convert`]): the same parts, each sealed, the
//!   content in `<file>.sealed` instead. Off by default. Which a mailbox is, its file's first bytes
//!   say: a file whose key isn't here is neither read nor written over, and nothing beside it is
//!   touched.
//!
//! Not in the browser, which has no folder to keep content in: there the mailbox stays one file.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime};

use mailcraft_model::load_limit::{self, Budget};
use mailcraft_model::{Contact, ContentRef, Event, Id, KeptBody, Mailbox, Message, Task};
use serde::{Deserialize, Serialize};

use crate::io::{BackgroundSave, ContentSource, MAX_FILE, MAX_MAILBOX_JSON, OpenProgress, SaveProgress, SaveReport, SaveStage};

#[path = "store_convert.rs"]
pub mod convert;
#[path = "store_export.rs"]
mod export;
#[path = "store_index.rs"]
mod index;
#[path = "store_own.rs"]
pub mod own;
#[path = "store_pack.rs"]
mod pack;
#[path = "store_seal.rs"]
pub mod seal;
#[path = "store_stream.rs"]
mod stream;

pub(crate) use stream::{lighten, stash_messages};

use index::{Coll, Fp, Key, Tail};

/// Largest mailbox file read in this form (16 GB; the JSON forms stop at [`MAX_MAILBOX_JSON`]).
pub const MAX_INDEX: u64 = if cfg!(test) { 64 << 20 } else { 16 << 30 };

/// Items of a mailbox file parsed at a time when it is opened.
const OPEN_SLICE: usize = 16_384;

/// What a mailbox file may carry beyond twice the mailbox it holds before it is compacted (less
/// in tests, so that small mailboxes get there).
const COMPACT_SLACK: u64 = if cfg!(test) { 256 << 10 } else { 16 << 20 };

/// How long after the file, of `live` bytes, was written whole it isn't again for messages a server
/// took out of the mailbox ([`Disk::taken_out`]): a second for each 256 KB, an hour at most, so that a
/// large mailbox isn't written over and over. (What the owner removes for good waits for nothing:
/// [`write_whole_when_saved`].)
fn whole_again_after(live: u64) -> Duration {
    Duration::from_secs((live >> 18).min(60 * 60))
}

/// Why the file couldn't be written whole without the mail that was removed, when that was last
/// tried, and how often in a row.
struct NotWhole {
    at: Instant,
    tries: u32,
    why: String,
}

impl NotWhole {
    /// How long it isn't tried again: a minute at least (and as long as [`whole_again_after`]), twice as
    /// long after each try, six hours at most. A full disk is not filled again by every save.
    fn pause(&self, live: u64) -> Duration {
        let first = whole_again_after(live).max(Duration::from_secs(60));
        first.saturating_mul(1 << self.tries.saturating_sub(1).min(16)).min(Duration::from_secs(6 * 60 * 60))
    }
}

/// A body or an attachment up to this many bytes stays in the mailbox file.
pub const INLINE_MAX: usize = 1024;

/// Largest content file read.
pub const MAX_BLOB: u64 = MAX_FILE;

/// Most content one mailbox brings into memory when it opens (256 MB), whatever the machine has:
/// a mailbox of 200,000 messages stays well under a gigabyte. The bodies beyond it stay on disk
/// until they are wanted ([`body_budget`]).
pub const MAX_CONTENT: u64 = 256 << 20;

/// What the bodies get when the machine's memory can't be read (128 MB).
pub const FALLBACK_BUDGET: u64 = 128 << 20;

/// Most bytes of fetched content kept in memory for the next time they are wanted (64 MB).
pub const CACHE_MAX: u64 = 64 << 20;

/// A fetched piece larger than this is handed over but not kept.
const CACHE_ITEM_MAX: u64 = 64 << 20;

/// How long opening a mailbox spends looking for the content it doesn't load, so as to tell what
/// is missing from what is merely on disk; past it, the rest is taken to be on disk.
const STAT_TIME: Duration = Duration::from_secs(20);

/// A content file nothing names is left alone for this long after it was written.
pub const GRACE: Duration = Duration::from_secs(10 * 60);

/// The format number of the JSON mailbox file with its content beside it, the form before this
/// one (one self-contained file is format 1). Read, never written.
pub const SPLIT_VERSION: u32 = 2;

/// The format number of this form: a log of records ([`index`]).
pub const INDEX_VERSION: u32 = index::VERSION;

/// What a message says instead of text that couldn't be read back.
pub const UNAVAILABLE: &str =
    "[This message's text is unavailable: the file that keeps it is missing from the mailbox's content folder, or damaged.]";

#[cfg(test)]
#[test]
fn the_placeholder_is_the_one_the_session_writes() {
    assert_eq!(UNAVAILABLE, crate::store_placeholder());
}

/// Attachments of one message kept outside the mailbox file; any after these stay inside it.
const MAX_PARTS: usize = 4096;

/// Directory entries one sweep looks at.
const MAX_ENTRIES: usize = 4_000_000;

/// Threads reading or writing content files at once.
const MAX_THREADS: usize = 8;

/// How often a running program looks for content nothing names any more.
const SWEEP_EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// How long [`Saver::flush`] waits for the disk before giving up.
const FLUSH_WAIT: Duration = Duration::from_secs(120);

/// `<file><end>` beside the file at `path`.
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(end);
    path.with_file_name(name)
}

/// How the folder of a plain mailbox's content is named after its file, and those of its other
/// parts.
const PLAIN: &str = ".blobs";
const PLAIN_DAV: &str = ".dav";
const WORDS: &str = ".words";
/// An encrypted mailbox's calendar and contact documents.
const SEALED_DAV: &str = ".sealed-dav";

/// Where the content of the mailbox file at `path` is kept: `<file>.blobs` beside it, or
/// `<file>.sealed` for an encrypted one ([`seal`]).
pub fn blob_dir(path: &Path) -> PathBuf {
    beside(path, if seal::of_file(path).is_some() { seal::FOLDER } else { PLAIN })
}

/// Where the documents a calendar server sent are kept as they came (#209, ADR 0026): `<file>.dav`
/// beside the mailbox file, a folder for each account, a file for each resource named by a hash of
/// its address. Never named by anything the server wrote.
/// (`<file>.sealed-dav` beside an encrypted one.) Beside the file itself, whatever link it is opened
/// through: what an earlier version kept beside the link is brought there as it is opened
/// ([`crate::dav_raw::bring`]).
pub fn dav_dir(path: &Path) -> PathBuf {
    dav_dir_at(&resolve(path))
}

/// [`dav_dir`], of the mailbox file itself ([`place_of`]).
pub(crate) fn dav_dir_at(file: &Path) -> PathBuf {
    beside(file, if seal::of_file(file).is_some() { SEALED_DAV } else { PLAIN_DAV })
}

/// Where the documents of the folder `dir` are brought into before it has its name.
pub(crate) fn bringing(dir: &Path) -> PathBuf {
    beside(dir, ".bringing")
}

/// [`bringing`], of both forms, for the mailbox `file`.
pub(crate) fn half_brought(file: &Path) -> [PathBuf; 2] {
    [PLAIN_DAV, SEALED_DAV].map(|end| bringing(&beside(&resolve(file), end)))
}

/// Where the word index of the mailbox file at `path` is kept: `<file>.words` beside the file it
/// stands for ([`crate::words`]). An encrypted mailbox has none: its index is kept in memory alone
/// ([`keeps_words`]).
pub fn words_file(path: &Path) -> PathBuf {
    words_file_at(&resolve(path))
}

/// [`words_file`], of the mailbox file itself ([`place_of`]).
pub(crate) fn words_file_at(file: &Path) -> PathBuf {
    beside(file, WORDS)
}

/// Whether a word index may be written for the mailbox whose [`words_file`] is `file`: not for an
/// encrypted one, whose words it would give away.
pub(crate) fn keeps_words(file: &Path) -> bool {
    let Some(mailbox) = file.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(WORDS)).map(|n| file.with_file_name(n)) else {
        return true;
    };
    // (Not there yet: a new mailbox, plain unless it is to be written encrypted.)
    !is_exchanged(&mailbox) && vault_of(&mailbox).is_ok_and(|vault| vault.is_none())
}

/// What the parts of the mailbox file `file` (where a link leads, [`resolve`]) are sealed with, for
/// whatever is about to write one: `None` for a plain mailbox. Its first bytes decide. An error is
/// one to stop at, with nothing written: an encrypted mailbox whose key isn't here, a file that
/// can't be read, or one that was encrypted when this program last had it and isn't now.
fn vault_of(file: &Path) -> Result<Option<Arc<seal::Vault>>, String> {
    let known = seal::of_file(file);
    match header_of(file)? {
        None => Ok(known),
        Some(None) if known.is_some() => Err(NOT_SEALED_NOW.into()),
        Some(None) => Ok(None),
        Some(Some(head)) => {
            if let Some(vault) = known.filter(|v| v.fits(&head)) {
                return Ok(Some(vault));
            }
            let vault = seal::of_id(&head.id).filter(|v| v.fits(&head)).ok_or(seal::LOCKED)?;
            seal::set_file(file, Some(vault.clone()));
            Ok(Some(vault))
        }
    }
}

/// Where the mailbox at `path` is ([`place_of`]), and what its parts are sealed with now ([`vault_of`]): for
/// whoever writes one of them beside it.
pub(crate) fn kept_at(path: &Path) -> Result<(PathBuf, Option<Arc<seal::Vault>>), String> {
    match seen_at(path) {
        Ok(file) => vault_at(path, &file).map(|vault| (file, vault)),
        Err(Some(file)) => Ok((file, seal::of_file(path))),
        Err(None) => Err(crate::io::elsewhere_text().to_string()),
    }
}

/// What the mailbox at `path` is sealed with, whatever is at its name now.
fn own_vault(path: &Path) -> Result<Option<Arc<seal::Vault>>, String> {
    seen_at(path).map_or_else(|_| Ok(seal::of_file(path)), |file| vault_at(path, &file))
}

/// [`vault_of`] the mailbox at `path`, whose file is `file`. With nothing there (its folder is gone, or a link on
/// the way leads nowhere) it is what it was when it was last there.
fn vault_at(path: &Path, file: &Path) -> Result<Option<Arc<seal::Vault>>, String> {
    Ok(vault_of(file)?.or_else(|| if is_gone(file) { seal::of_file(path) } else { None }))
}

/// Why nothing is written over a file that took an encrypted mailbox's place.
const NOT_SEALED_NOW: &str =
    "the mailbox was encrypted when it was opened here, and the file there now isn't; nothing was written: open the mailbox again";

/// Why nothing is written over a mailbox that was encrypted, or decrypted, by another program.
const SEALED_ELSEWHERE: &str = "the mailbox's encryption was turned on or off since it was opened here; nothing was written: open the mailbox again";

/// The beginning of the mailbox file `file`: `None` when there is no file, `Some(None)` when it
/// isn't an encrypted mailbox's.
fn header_of(file: &Path) -> Result<Option<Option<seal::Header>>, String> {
    match fs::symlink_metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
        Ok(_) => {}
    }
    let mut head = [0u8; seal::HEADER_LEN as usize];
    let mut f = crate::io::regular_file(file).map_err(|e| e.to_string())?;
    let got = index::fill(&mut f, &mut head).map_err(|e| e.to_string())?;
    seal::Header::read(head.get(..got).unwrap_or(&[])).transpose().map(Some)
}

/// The id of the encrypted mailbox at `path`, by which a host knows its key ([`seal::MailboxKeys`]);
/// `None` when it isn't encrypted, or isn't there.
pub fn sealed_id(path: &Path) -> Result<Option<seal::MailboxId>, String> {
    // (Of the open one, whatever is at its name now.)
    if is_elsewhere(path) {
        return Ok(own_vault(path)?.map(|vault| vault.id()));
    }
    Ok(header_of(&resolve(path))?.flatten().map(|head| head.id))
}

/// Whether the mailbox at `path` is encrypted and its key isn't here: it can't be opened, and
/// nothing of it is written, until [`unlock`].
pub fn is_locked(path: &Path) -> bool {
    matches!(vault_of(&there_now(path)), Err(why) if why == seal::LOCKED)
}

/// Give the key of the encrypted mailbox at `path`: whether it is its key is checked against the
/// file, of which nothing else is read. Kept in memory for as long as the program runs.
pub fn unlock(path: &Path, key: &seal::MailboxKey) -> Result<(), String> {
    let file = there_now(path);
    let head = header_of(&file)?.flatten().ok_or("this mailbox isn't encrypted")?;
    let vault = Arc::new(seal::Vault::new(head.id, key).map_err(|e| e.to_string())?);
    if !vault.fits(&head) {
        return Err(seal::WRONG_KEY.into());
    }
    seal::keep(vault.clone());
    seal::set_file(&file, Some(vault));
    Ok(())
}

/// [`unlock`] the mailbox at `path` with its key from `keys`, when it is encrypted and its key isn't
/// here yet. An error says why it stays locked.
pub fn unlock_with(path: &Path, keys: &dyn seal::MailboxKeys) -> Result<(), String> {
    if !is_locked(path) {
        return Ok(());
    }
    let id = header_of(&there_now(path))?.flatten().map(|head| head.id).ok_or(seal::LOCKED)?;
    match keys.key(&id) {
        Ok(Some(key)) => unlock(path, &key),
        Ok(None) => Err(seal::LOCKED.into()),
        Err(why) => Err(format!("{} ({why})", seal::LOCKED)),
    }
}

/// Let go of the key of the encrypted mailbox at `path`: it is locked again, and nothing of it is
/// read or written until it is unlocked. (What a host's tests do to be a program started anew.)
pub fn lock_again(path: &Path) -> Result<(), String> {
    if let Some(id) = sealed_id(path)? {
        seal::forget(&id);
        clear_cache();
    }
    Ok(())
}

/// Have the mailbox first saved at `to` encrypted as the one at `from` is, when it is, with the same
/// key: a mailbox kept somewhere else from now on is what it was. An error, and nothing changed, when
/// a file that isn't encrypted is at `to` already: saved over it, the mailbox would be in the clear.
pub fn keep_sealed(from: &Path, to: &Path) -> Result<(), String> {
    seal_as(own_vault(from)?, to)
}

/// [`keep_sealed`], of a mailbox kept with `vault`.
fn seal_as(vault: Option<Arc<seal::Vault>>, to: &Path) -> Result<(), String> {
    let to = resolve(to);
    if vault.is_some() {
        seal::nameable(&to)?;
    }
    match (header_of(&to)?, &vault) {
        // (Also when an encrypted one was there before, in this run.)
        (None, _) => seal::set_file(&to, vault),
        (Some(None), None) => {}
        (Some(None), Some(_)) => return Err(PLAIN_THERE.into()),
        (Some(Some(head)), Some(vault)) if vault.fits(&head) => {}
        (Some(Some(_)), _) => return Err(SEALED_THERE.into()),
    }
    Ok(())
}

/// Why nothing is saved over an encrypted mailbox that is another one.
const SEALED_THERE: &str = "another encrypted mailbox is kept there; nothing was written: save it under another name";

/// Save `mailbox`, kept at `from` until now (`None`: nowhere), to `to`, where it is kept from now on, with all of
/// it that can still be read; and how many pieces of its content can't. After an error nothing is left there
/// that wasn't, and nothing is known of the place.
pub fn save_elsewhere(from: Option<&Path>, to: &Path, mailbox: &Mailbox) -> Result<(Saved, usize), String> {
    let gone = is_gone(to);
    if !gone && let Some(leads) = leads_nowhere(to) {
        return Err(leads_to_nothing(to, &leads));
    }
    save_at(from, to, mailbox, if gone { There::Nothing } else { There::Followed })
}

/// [`save_elsewhere`], to a name that was picked because nothing is there.
pub fn save_new(from: Option<&Path>, to: &Path, mailbox: &Mailbox) -> Result<(Saved, usize), String> {
    if !nothing_at(to) {
        return Err(format!("{}: something is there already", to.display()));
    }
    save_at(from, to, mailbox, There::Nothing)
}

/// What was at a name when it was looked at, before a mailbox is saved there ([`save_at`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum There {
    /// No file, nor a link.
    Nothing,
    /// What its owner chose to save over: whatever the name leads to.
    Followed,
    /// A file that is written over, whatever is put at its name meanwhile.
    Itself,
}

/// Why nothing is saved at `to`, a link that leads to `leads`.
fn leads_to_nothing(to: &Path, leads: &Path) -> String {
    format!("{}: its name leads to {}, where nothing is; nothing was written: save it under another name", to.display(), leads.display())
}

/// [`save_elsewhere`]; `there`: what was there when that was looked at.
fn save_at(from: Option<&Path>, to: &Path, mailbox: &Mailbox, there: There) -> Result<(Saved, usize), String> {
    let gone = there == There::Nothing;
    let (fresh, before) = (gone && !has_folder_beside(to), lock(places()).own(&key_of(to)).map(|(_, place)| place.clone()));
    let documents = [PLAIN_DAV, SEALED_DAV].into_iter().filter(|end| fresh && is_gone(&beside(to, end))).collect::<Vec<_>>();
    #[cfg(test)]
    if let Some(hook) = BEFORE_PLACE.take() {
        hook();
    }
    // (The name itself where nothing was: a second look could find a link somebody put there since. One that is
    // there is followed again here: its owner chose to save over whatever it leads to.)
    match there {
        There::Nothing => begin_at(to),
        There::Followed => stands_at(to, &resolve_now(to), true),
        There::Itself => stands_at(to, to, true),
    }
    let moved = (|| {
        let missing = match from {
            Some(from) => {
                keep_sealed(from, to)?;
                copy_content(from, to, mailbox)?;
                // (What is missing here is missing there: named, and unavailable. It is no reason to have no copy.)
                let (content, blocks) = (kept_on_disk(mailbox), blocks_on_disk(mailbox));
                lock(&shared(to).state).named_before.extend(content.iter().chain(&blocks).map(|r| r.hash));
                copy_documents(from, to);
                let (dir, folders) = (blob_dir(&resolve(to)), Folders::new());
                let missing = content.iter().filter(|r| !present(&dir, r, &folders)).count();
                let blocks: Vec<&Ref> = blocks.iter().filter(|r| !pack::holds(&dir, r) && !present(&dir, r, &folders)).collect();
                pack::are_lost(&dir, blocks.iter().map(|r| r.hash));
                missing.saturating_add(blocks.len())
            }
            None => {
                seal_as(None, to)?;
                0
            }
        };
        Ok((save(to, mailbox)?, missing))
    })();
    if moved.is_err() {
        if fresh {
            remove_unwritten(to);
            if let Some(file) = place_of(to).ok().filter(|file| is_gone(file)) {
                let ground = Ground::of(to, &file, &file);
                for dir in documents.into_iter().map(|end| beside(&file, end)).filter(|_| ground.holds()) {
                    let _ = fs::remove_dir_all(dir);
                }
            }
        }
        take_place(to);
        if let Some(before) = before {
            lock(places()).add(before);
        }
    }
    moved
}

/// The calendar and contacts documents of the mailbox at `from`, beside the one at `to` as well: a change that
/// waits to go to its server is written into the one it was made in. One that can't be copied is asked for again.
fn copy_documents(from: &Path, to: &Path) {
    crate::dav_raw::settle();
    while_form_stays(|| {
        // (Neither from another's folder nor into one.)
        let (Ok((from, was)), Ok((to, is))) = (kept_at(from), kept_at(to)) else { return };
        let (src, dst) = (dav_dir_at(&from), dav_dir_at(&to));
        if src != dst
            && let Err(e) = crate::dav_raw::copy_all(&src, &dst, was.as_deref(), is.as_deref())
        {
            log::warn!("{}: not every document could be copied ({e})", dst.display());
        }
    });
}

/// Why an encrypted mailbox isn't saved over a file that isn't.
const PLAIN_THERE: &str =
    "this mailbox is encrypted, and the file there isn't; nothing was written: save it under another name, or remove that file first";

/// Where whatever MailCraft keeps beside the mailbox file `path` is, in either form, there or not:
/// its content, its documents, its word index, what is noted of its encryption, and the folders moved
/// aside ([`convert::set_aside`]).
pub fn parts_beside(path: &Path) -> Vec<PathBuf> {
    let file = resolve(path);
    let mut out: Vec<PathBuf> =
        [PLAIN, PLAIN_DAV, seal::FOLDER, SEALED_DAV, WORDS, convert::CONVERTING, convert::NOTE].iter().map(|end| beside(&file, end)).collect();
    out.extend(half_brought(&file));
    out.extend(convert::moved_aside(&file, &[PLAIN, PLAIN_DAV, seal::FOLDER, SEALED_DAV]));
    out
}

/// Whether `folder` is named as a mailbox's content folder is, in either form.
pub fn is_content_folder(folder: &Path) -> bool {
    folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(PLAIN) || n.ends_with(seal::FOLDER))
}

/// Whether a content folder of either form is beside `path`.
pub(crate) fn has_folder_beside(path: &Path) -> bool {
    [PLAIN, seal::FOLDER].iter().any(|end| fs::symlink_metadata(beside(path, end)).is_ok())
}

/// Write `mailbox`, kept at `from`, as a copy of its own at `to`, where nothing is or an earlier such
/// copy, which it takes the place of: one self-contained file, or, of an encrypted mailbox, another
/// encrypted with the same key (its content in a folder beside it), so that the copy gives nothing
/// away. What `mailbox` keeps outside memory is read from beside `from` as it is written, and nothing
/// is removed there meanwhile.
///
/// One that would lack any of it (a text, an attachment, the hidden text or the header lines of a
/// message) is an error that names the message, and isn't written; a message that waits to be
/// downloaded again ([`Message::unfetched`]) is in it as it is. More than one file holds is
/// [`too_large`](crate::cmd::graph_switch::too_large), and isn't written either, nor is a message larger
/// than one that is read back.
pub fn save_copy(from: &Path, to: &Path, mailbox: &Mailbox) -> Result<u64, String> {
    save_copy_said(from, to, mailbox).map_err(|e| e.to_string())
}

/// [`save_copy`], with why it isn't written as a text to say in the interface's language.
pub fn save_copy_said(from: &Path, to: &Path, mailbox: &Mailbox) -> Result<u64, mailcraft_i18n::Text> {
    let said = std::cell::Cell::new(None);
    backed_up_whole(from, to, mailbox, &said).map_err(|e| said.take().unwrap_or_else(|| mailcraft_i18n::Text::verbatim(e)))
}

fn backed_up_whole(from: &Path, to: &Path, mailbox: &Mailbox, said: &std::cell::Cell<Option<mailcraft_i18n::Text>>) -> Result<u64, String> {
    use crate::cmd::graph_switch::{message_too_large, too_large, unreadable};
    let _reading = being_copied(from);
    // (Nobody chose the name: only a copy written there in this run is written over, and no link is followed.)
    let there = || format!("{}: something is there already", to.display());
    let earlier =
        shared(to).is_copy.load(Ordering::Relaxed) && fs::symlink_metadata(to).is_ok_and(|m| m.file_type().is_file()) && full_of_open(to).is_none();
    if !earlier && !nothing_at(to) {
        return Err(there());
    }
    let sealed = own_vault(from)?.is_some();
    // (A session of its own reads it: the window's isn't on this thread.)
    let mut s = crate::Session::new(mailbox.clone());
    s.path = Some(from.to_path_buf());
    if sealed {
        s.content_source = Some(Arc::new(OnDisk));
    }
    let why = |text: mailcraft_i18n::Text| {
        let english = text.to_string();
        said.set(Some(text));
        english
    };
    let being_written = std::cell::Cell::new(None);
    let load = |id| {
        being_written.set(Some(id));
        let gaps = crate::session::CopyGaps::default();
        let m = s.message_for_copy(id, &gaps).map_err(|e| e.to_string())?;
        if gaps.files.get() == 0 || mailbox.message(id).is_some_and(|m| m.unfetched) {
            return Ok(m);
        }
        Err(why(unreadable(mailbox, &m)))
    };
    if !sealed {
        let over = format!("{}: {}", to.display(), export::over(MAX_MAILBOX_JSON));
        let message_over = format!("{}: {}", to.display(), export::message_over());
        #[cfg(test)]
        if let Some(hook) = BEFORE_PLACE.take() {
            hook();
        }
        let written = save_single_with(to, mailbox, load, |target| if target == to { Ok(()) } else { Err(there()) });
        take_place(to);
        shared(to).is_copy.fetch_or(written.is_ok(), Ordering::Relaxed);
        return written.map_err(|e| {
            if e == over {
                why(too_large())
            } else if e == message_over {
                let m = being_written.get().and_then(|id| mailbox.message(id));
                why(message_too_large(m.map_or("", |m| &m.subject)))
            } else {
                e
            }
        });
    }
    // (Its content is copied as files, and one that isn't there is passed over: all of it is read first.)
    for id in mailbox.messages.keys() {
        load(*id)?;
    }
    // (What waits to be downloaded again is missing there as it is here: named, and unavailable.)
    let (saved, _) = save_at(from.into(), to, mailbox, if earlier { There::Itself } else { There::Nothing })?;
    take_place(to);
    shared(to).is_copy.store(true, Ordering::Relaxed);
    Ok(saved.bytes)
}

/// [`Content`], but never from memory: what a copy made of the content files themselves will hold.
struct OnDisk;

impl ContentSource for OnDisk {
    fn fetch(&self, mailbox: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
        Content.fetch_fresh(mailbox, r)
    }
}

/// The mailbox at a path is being copied, until this is dropped ([`being_copied`]).
struct BeingCopied(Arc<Shared>);

impl Drop for BeingCopied {
    fn drop(&mut self) {
        self.0.copying.fetch_sub(1, Ordering::Relaxed);
    }
}

/// While the answer is held, nothing the mailbox at `path` keeps on disk is removed: a copy of it is
/// read from there, as it was when that began, and the mailbox may be changed and saved meanwhile.
/// What was due to go does with the first save after it.
fn being_copied(path: &Path) -> BeingCopied {
    let shared = shared(path);
    shared.copying.fetch_add(1, Ordering::Relaxed);
    BeingCopied(shared)
}

/// Held to read by whatever writes a part of a mailbox outside a save (content written ahead, a
/// document, the word index) from the look at how the mailbox is kept to the end of the writing;
/// and whole by a conversion while it changes that, so that nothing is written in the clear beside
/// a mailbox just encrypted.
fn form_gate() -> &'static std::sync::RwLock<()> {
    static GATE: std::sync::RwLock<()> = std::sync::RwLock::new(());
    &GATE
}

/// Run `write` while the form of no mailbox changes ([`form_gate`]).
pub(crate) fn while_form_stays<T>(write: impl FnOnce() -> T) -> T {
    let _held = form_gate().read().unwrap_or_else(std::sync::PoisonError::into_inner);
    write()
}

/// How many bytes `len` bytes take on disk: as many, or with what sealing them adds.
fn stored_len(vault: Option<&seal::Vault>, len: u64) -> u64 {
    if vault.is_some() { len.saturating_add(seal::EXTRA) } else { len }
}

/// Reads content of one mailbox file from the content folder beside it, checked as [`fetch`]
/// checks it, without keeping it in the cache: for reading through many bodies once (the word
/// index), which would otherwise push out of the cache what is wanted again.
pub(crate) struct Reader {
    path: PathBuf,
    dir: PathBuf,
    folders: Folders,
}

impl Reader {
    pub(crate) fn new(path: &Path) -> Reader {
        Reader { path: path.to_path_buf(), dir: blob_dir(&resolve(path)), folders: Folders::new() }
    }

    pub(crate) fn read(&self, r: &ContentRef) -> Option<Vec<u8>> {
        let r = Ref::from_model(r);
        get(&self.dir, &r, &self.folders).or_else(|| get_moved(&self.path, &self.dir, &r))
    }
}

/// The content `r` of the mailbox at `path`, not found in the folder `was`: from the folder that is
/// its now, when that is another (the mailbox was encrypted or decrypted meanwhile, [`convert`]).
fn get_moved(path: &Path, was: &Path, r: &Ref) -> Option<Vec<u8>> {
    let now = blob_dir(&resolve(path));
    if now == was { None } else { get(&now, r, &Folders::new()) }
}

/// The file a mailbox path stands for: itself, or where it leads when it is a link. A mailbox
/// kept somewhere else through a link stays there, with its content beside it, instead of the
/// link being replaced by a file the first time it is saved. One to a file that isn't there is followed
/// as well, so that a lock is the one beside that file (#2432); but no mailbox is begun or kept
/// there ([`leads_nowhere`]).
///
/// Of a mailbox that is open here it is the file it was opened from, or first saved to, whatever its name
/// leads to by now ([`standing`]): what is beside it stays the mailbox's own. While that is another place, it is
/// where the file really is, as far as that is known ([`away_at`]): it is looked for at this moment.
///
/// For reading, and for saying where it is. Whoever writes, renames or removes something there asks [`place_of`].
pub(crate) fn resolve(path: &Path) -> PathBuf {
    let key = key_of(path);
    let Some((_, place)) = lock(places()).find(&key).filter(|(_, place)| place.open) else { return resolve_now(path) };
    seen_at(path).unwrap_or_else(|away| away.unwrap_or_else(|| place.led(&key).unwrap_or_else(|| path.to_path_buf())))
}

/// Where the mailbox at `path` is, for whoever writes, renames or removes something beside it: found by the one
/// look that also says that it can be. An error while its name leads to another place and it isn't known where it
/// is: what is beside that name is another mailbox's.
///
/// (The file itself is written only where [`standing`] says.)
pub(crate) fn place_of(path: &Path) -> Result<PathBuf, String> {
    seen_at(path).or_else(|away| away.ok_or_else(|| crate::io::elsewhere_text().to_string()))
}

/// Where whoever works on the mailbox at `path` on a thread of its own finds it from now on, whatever its name
/// is made to lead to (#3111): the file, as the disk spells it. While its name leads to another place already,
/// that name, by which it is known here: what the name leads to is never taken for the mailbox.
pub(crate) fn settled_at(path: &Path) -> PathBuf {
    let Ok(file) = standing(path) else { return key_of(path) };
    let known = lock(places()).find(&key_of(path)).map(|(_, place)| place.full);
    known.unwrap_or_else(|| seal::full_now(&file))
}

/// [`resolve`], as the disk has it at this moment.
fn resolve_now(path: &Path) -> PathBuf {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path).unwrap_or_else(|_| leads_to(path)),
        _ => path.to_path_buf(),
    }
}

/// The file at `path` now, for whoever is to open it, called so that it isn't taken for the open mailbox's when
/// that has the path and is elsewhere.
fn there_now(path: &Path) -> PathBuf {
    let now = resolve_now(path);
    if is_elsewhere(path) { seal::full_now(&now) } else { now }
}

/// Where the link `path` leads when there is nothing at its end: link by link, a relative one
/// read from its own folder. Links that go round lead nowhere, and the link itself is kept.
fn leads_to(path: &Path) -> PathBuf {
    let mut at = path.to_path_buf();
    // (A bound, as the system's own following has one.)
    for _ in 0..MAX_LINKS {
        let Ok(to) = fs::read_link(&at) else { return at };
        at = match at.parent() {
            Some(dir) => dir.join(to),
            None => to,
        };
    }
    path.to_path_buf()
}

/// The file a mailbox path stood for when it was opened, or chosen for a mailbox to be kept in.
#[derive(Clone, PartialEq)]
struct Place {
    /// What it is found under, the path it was opened by first ([`Places`]).
    names: Vec<Name>,
    /// That file with the folder it is in resolved, or as it will be once that folder is made ([`real_to_be`]).
    real: Option<PathBuf>,
    /// That file as the disk spells it, by which what it is encrypted with is known.
    full: PathBuf,
    /// The mailbox is open (not only a copy written there, or one closed since).
    open: bool,
    /// Which folder that file is in.
    folder: Option<FolderId>,
    /// Where that file is, while its path leads to another ([`standing`]): in the folder it was in, as far as
    /// that can be found.
    away: Option<PathBuf>,
    /// It wasn't found in the folder above, which was last changed then: until it changes again it isn't there.
    sought: Option<SystemTime>,
    /// The folder that has its folder's name and is another's: that one was found beside it once.
    another: Option<FolderId>,
}

/// A name of a mailbox file, whole.
#[derive(Clone, Debug, PartialEq)]
struct Name {
    path: PathBuf,
    /// Where it led, when it was a link.
    led: Option<PathBuf>,
}

/// Which folder a folder is, however it is reached and whatever it is called. (The time it was made as well: a
/// number is given again. The standard library can't say on Windows.)
#[derive(Clone, Copy, PartialEq)]
#[cfg_attr(not(unix), allow(dead_code))]
struct FolderId {
    disk: u64,
    number: u64,
    made: Option<SystemTime>,
}

fn folder_id(dir: &Path) -> Option<FolderId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let meta = fs::metadata(dir).ok().filter(fs::Metadata::is_dir)?;
        Some(FolderId { disk: meta.dev(), number: meta.ino(), made: meta.created().ok() })
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// Whether the entry `it` of a folder, which couldn't be looked at, may be the folder `id`: its number is read with
/// its name. (What is mounted beside it and doesn't answer has another.)
fn may_be(it: &fs::DirEntry, id: FolderId) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::DirEntryExt::ino(it) == id.number;
    #[cfg(not(unix))]
    {
        let _ = (it, id);
        true
    }
}

/// Where the file `was`, in the folder `id`, is now that its path leads elsewhere: there still, or in that folder
/// under another name beside where it was. `None` when the folder isn't found; `sought` is then when the folder
/// above was last changed ([`Place::sought`]), and `known` where it was found before. An error when not all of the
/// folder above could be looked at, `most` entries of it: it may be there.
fn found_again(
    was: &Path,
    id: Option<FolderId>,
    known: Option<&Path>,
    sought: &mut Option<SystemTime>,
    most: usize,
) -> std::io::Result<Option<PathBuf>> {
    let (Some(dir), Some(name)) = (was.parent(), was.file_name()) else { return Ok(None) };
    if (id.is_some() && folder_id(dir) == id) || (id.is_none() && fs::canonicalize(dir).is_ok_and(|now| now == dir)) {
        return Ok(Some(was.to_path_buf()));
    }
    let Some(id) = id else { return Ok(None) };
    if let Some(at) = known.filter(|at| at.parent().and_then(folder_id) == Some(id)) {
        return Ok(Some(at.to_path_buf()));
    }
    let Some(above) = dir.parent() else { return Ok(None) };
    // (One changed just now may change again with the same time.)
    let settled = |at: &SystemTime| at.elapsed().is_ok_and(|since| since > Duration::from_secs(2));
    let stamp = fs::metadata(above).and_then(|m| m.modified()).ok().filter(settled);
    if stamp.is_some() && stamp == *sought {
        return Ok(None);
    }
    *sought = None;
    #[cfg(test)]
    SOUGHT.set(SOUGHT.get() + 1);
    let (mut all_seen, mut n) = (true, 0usize);
    let entries = match fs::read_dir(above) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        entries => entries?,
    };
    for entry in entries.take(most) {
        n = n.saturating_add(1);
        let Ok((entry, kind)) = entry.and_then(|e| e.file_type().map(|kind| (e, kind))) else {
            all_seen = false;
            continue;
        };
        // (Past the first ones, by its number alone: a look at each would take too long.)
        if kind.is_dir() && (n <= MAX_BESIDE || may_be(&entry, id)) {
            match folder_id(&entry.path()) {
                Some(it) if it == id => return Ok(Some(entry.path().join(name))),
                seen => all_seen &= seen.is_some() || !may_be(&entry, id),
            }
        }
    }
    // (Only a look at all there is says that it isn't there.)
    *sought = stamp.filter(|_| all_seen);
    if all_seen && n < most { Ok(None) } else { Err(std::io::Error::other("not all that is beside it could be looked at")) }
}

/// The most entries of the folder above that [`found_again`] looks at, for whoever only asks where a mailbox is.
const MAX_BESIDE: usize = 10_000;

/// The same, when it is to be told, once, whether a folder is another's: a temporary folder may have very many.
const MAX_LISTED: usize = 1_000_000;

/// The mailbox files this program knows the place of, and by which names.
///
/// **What holds here:** a mailbox has the path it was opened by, that path with its folder resolved
/// ([`crate::dav_raw::place`]), the file it led to, and that file as the disk spells it. Opening it adds them
/// ([`stands_at`]), and so does the look that finds its folder moved with a link left behind ([`seen_at`]); nothing
/// else does. None of them goes before the mailbox is closed ([`left`]), nor means another mailbox until then,
/// but the one path its owner opens anew: a name nothing is known of is taken as the disk has it. With
/// [`MAX_NAMES`] of them it gets no more, and is elsewhere when its folder is moved again.
#[derive(Default)]
struct Places {
    last: u64,
    all: BTreeMap<u64, Place>,
    by_name: HashMap<PathBuf, Vec<u64>>,
}

impl Places {
    /// The place `key` is a name of: the open mailbox opened by it, else an open one it is another name of (the
    /// first that was: what works on that one still asks by it), else the last that was closed.
    fn find(&self, key: &Path) -> Option<(u64, Place)> {
        let named = || self.by_name.get(key).into_iter().flatten().filter_map(|id| Some((*id, self.all.get(id)?)));
        let mut open = named().filter(|(_, place)| place.open);
        let found = open.clone().find(|(_, place)| place.is_own(key)).or_else(|| open.next());
        found.or_else(|| named().next_back()).map(|(id, place)| (id, place.clone()))
    }

    /// The place of the mailbox that was opened by `key` itself.
    fn own(&self, key: &Path) -> Option<(u64, &Place)> {
        self.by_name.get(key)?.iter().filter_map(|id| Some((*id, self.all.get(id)?))).find(|(_, place)| place.is_own(key))
    }

    fn put(&mut self, id: u64, place: Place) {
        self.remove(id);
        for name in &place.names {
            let ids = self.by_name.entry(name.path.clone()).or_default();
            ids.push(id);
            ids.sort_unstable();
        }
        self.all.insert(id, place);
    }

    fn add(&mut self, place: Place) {
        self.last = self.last.saturating_add(1);
        self.put(self.last, place);
    }

    fn remove(&mut self, id: u64) -> Option<Place> {
        let place = self.all.remove(&id)?;
        for name in &place.names {
            if let Some(ids) = self.by_name.get_mut(&name.path) {
                ids.retain(|it| *it != id);
                if ids.is_empty() {
                    self.by_name.remove(&name.path);
                }
            }
        }
        Some(place)
    }
}

fn places() -> &'static Mutex<Places> {
    static PLACES: OnceLock<Mutex<Places>> = OnceLock::new();
    PLACES.get_or_init(Default::default)
}

fn key_of(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The folder `file` is in.
fn folder_of(file: &Path) -> &Path {
    file.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// `file` with the folder it is in resolved. `None` when that can't be (it isn't there just now).
fn real_file(file: &Path) -> Option<PathBuf> {
    Some(fs::canonicalize(folder_of(file)).ok()?.join(file.file_name()?))
}

/// Whether `a` and `b` are one name of a mailbox file.
pub(crate) fn is_one_name(a: &Path, b: &Path) -> bool {
    key_of(a) == key_of(b)
}

/// [`real_file`], of one whose folder isn't there yet: as it will be, once that is made. What is a link by then was
/// put there by somebody else.
fn real_to_be(file: &Path) -> Option<PathBuf> {
    let file = key_of(file);
    let there = file.parent()?.ancestors().find(|at| fs::symlink_metadata(at).is_ok())?;
    Some(fs::canonicalize(there).ok()?.join(file.strip_prefix(there).ok()?))
}

/// The mailbox at `path` is the file `file` from now on ([`standing`]); `open`: the one that is open here.
fn stands_at(path: &Path, file: &Path, open: bool) {
    is_at(path, Place::now(path, file, open));
}

/// The place of the mailbox at `path` is `new` from now on. Whoever reads or writes the file first asks for its place
/// before that, not after: a link may be turned meanwhile.
fn is_at(path: &Path, mut new: Place) {
    let (key, mut places) = (key_of(path), lock(places()));
    // (Opened anew by the same path: it has the names it had while it is the same one. A closed one's names go.)
    let known: BTreeSet<u64> = new.names.iter().filter_map(|name| places.by_name.get(&name.path)).flatten().copied().collect();
    for id in known {
        let own = places.all.get(&id).is_some_and(|place| place.is_own(&key));
        if (own || places.all.get(&id).is_some_and(|place| !place.open))
            && let Some(was) = places.remove(id)
            && own
            && was.open
            && was.is_same(&new)
        {
            new.also(was.names);
        }
    }
    places.add(new);
}

impl Place {
    fn now(path: &Path, file: &Path, open: bool) -> Place {
        let (led, real, full) = ((file != path).then(|| file.to_path_buf()), real_file(file).or_else(|| real_to_be(file)), seal::full_now(file));
        let folder = real.as_deref().and_then(Path::parent).and_then(folder_id);
        let mut place = Place { names: Vec::new(), real, full, open, folder, away: None, sought: None, another: None };
        place.also([key_of(path), crate::dav_raw::place(path)].map(|path| Name { path, led: led.clone() }));
        place.also([Some(key_of(file)), place.real.clone(), Some(place.full.clone())].into_iter().flatten().map(|path| Name { path, led: None }));
        place
    }

    /// `names` are names of it too, those among them it hasn't got.
    fn also(&mut self, names: impl IntoIterator<Item = Name>) {
        for name in names {
            if !self.names.iter().any(|it| it.path == name.path) {
                self.names.push(name);
            }
        }
    }

    fn is_own(&self, key: &Path) -> bool {
        self.names.first().is_some_and(|name| name.path == key)
    }

    /// Where the name `key` led.
    fn led(&self, key: &Path) -> Option<PathBuf> {
        self.names.iter().find(|name| name.path == key).and_then(|name| name.led.clone())
    }

    /// The name `key` leads to `file` now, where the mailbox is.
    fn leads(&mut self, key: &Path, file: &Path) {
        if let Some(name) = self.names.iter_mut().find(|name| name.path == key) {
            name.led = (file != key).then(|| file.to_path_buf());
        }
    }

    /// Whether `other` is the same file in the same folder.
    fn is_same(&self, other: &Place) -> bool {
        self.real.is_some() && self.real == other.real && self.folder == other.folder
    }
}

/// Note `new` as the place `id`, which was `was` when it was looked at; not over what somebody else noted since.
fn instead_of(id: u64, was: &Place, new: Place) {
    let mut places = lock(places());
    if places.all.get(&id) == Some(was) {
        places.put(id, new);
    }
}

/// The folder of the mailbox `was` was moved, and it is `now`: it is there by every name it has, those of `now` too,
/// for each path it is open by. `key` is the name that was asked.
fn moved_to(id: u64, was: &Place, key: &Path, now: &Place) {
    let mut places = lock(places());
    if places.all.get(&id) != Some(was) {
        return;
    }
    let same: Vec<u64> = places.all.iter().filter(|(_, place)| place.is_same(was)).map(|(id, _)| *id).collect();
    for id in same {
        let Some(mut place) = places.all.get(&id).cloned() else { continue };
        (place.real, place.full, place.away, place.sought) = (now.real.clone(), now.full.clone(), None, None);
        place.folder = now.folder.or(place.folder);
        place.also(now.names.iter().filter(|name| name.path != key).cloned());
        if let Some(name) = now.names.first() {
            place.leads(key, name.led.as_deref().unwrap_or(key));
        }
        places.put(id, place);
    }
}

/// What is known of the place of the mailbox opened by `path`, taken out. (Not of one `path` is another name of.)
fn take_place(path: &Path) -> Option<Place> {
    let mut places = lock(places());
    let (id, _) = places.own(&key_of(path))?;
    places.remove(id)
}

/// The mailbox at `path` is the one that is open here from now on, or isn't any more.
fn set_open(path: &Path, open: bool) {
    let (key, mut places) = (key_of(path), lock(places()));
    let own = places.own(&key).map(|(id, _)| id);
    if let Some(place) = own.and_then(|id| places.all.get_mut(&id)) {
        place.open = open;
    }
}

/// A mailbox that is in no file yet is to be kept at `path`, where nothing was when that was looked at: its
/// first save goes to that very name, whatever is put there until then. A file that comes there meanwhile is
/// another program's, and is kept beside it.
pub fn begin_at(path: &Path) {
    stands_at(path, path, true);
    let shared = shared(path);
    let mut st = lock(&shared.state);
    // (Nothing known of a mailbox that was there before says anything of this one.)
    *st = State { newest: st.newest, swept: st.swept, owed: Some(Keep::Changed), ..State::default() };
}

/// The link on the way to `path` that leads nowhere, with where it leads, when there is one: a mailbox isn't
/// begun there, for that place was not its owner's to choose.
pub fn leads_nowhere(path: &Path) -> Option<PathBuf> {
    let is_link = |at: &Path| fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink());
    path.ancestors().find(|at| is_link(at) && !at.try_exists().unwrap_or(true)).map(leads_to)
}

/// Whether the mailbox at `path` is out of reach: its name leads to another place, and where it is isn't known.
pub(crate) fn out_of_reach(path: &Path) -> bool {
    place_of(path).is_err()
}

/// The most names one mailbox is known by: with more, its folder moved yet again counts as another place, so that
/// moving it about for ever takes no more memory (none of them is forgotten).
const MAX_NAMES: usize = 1_000;

/// Where the open mailbox at `path` really is while its name leads to another place, when that is known.
pub fn away_at(path: &Path) -> Option<PathBuf> {
    seen_at(path).err().flatten()
}

/// The mailbox at `path` isn't the one that is open here any more: another took its place.
pub fn left(path: &Path) {
    set_open(path, false);
}

/// The file of the open mailbox `file` is a name of, as the disk spelled it when it was opened, whatever is
/// at that name by now.
fn full_of_open(file: &Path) -> Option<PathBuf> {
    // (Asked for every piece of content.)
    if lock(places()).all.is_empty() {
        return None;
    }
    let (key, real) = (key_of(file), real_file(file));
    let places = lock(places());
    if let Some((_, place)) = places.find(&key).filter(|(_, place)| place.open) {
        return Some(place.full);
    }
    let at = |place: &Place| place.away.as_deref() == Some(file) || (real.is_some() && place.real == real);
    places.all.values().find(|place| place.open && at(place)).map(|place| place.full.clone())
}

/// The mailbox kept in no file until now was saved whole at `path`, and is open there from now on.
pub(crate) fn is_kept_at(path: &Path) {
    set_open(path, true);
}

/// Nothing is known of what was at `path`, as when the program is started again.
#[cfg(test)]
pub(crate) fn chosen_anew(path: &Path) {
    take_place(path);
}

/// The file of the mailbox at `path`, for whoever writes it or removes what it doesn't name: the one it was
/// opened from or first saved to. An error once its path leads to another place (a link was put there, or
/// leads elsewhere now, or its folder does), whatever is there: that file is somebody else's. The file itself
/// may be another by now, as a program that keeps folders in step replaces it.
///
/// (Its folder, moved, with a link where it was, or called by its name in other letters, is its folder still.)
pub(crate) fn standing(path: &Path) -> Result<PathBuf, String> {
    seen_at(path).map_err(|_| crate::io::elsewhere_text().to_string())
}

/// The one look at where the mailbox at `path` is: [`standing`]; or, when its path leads to another place, where
/// it was found, if it was.
fn seen_at(path: &Path) -> Result<PathBuf, Option<PathBuf>> {
    let (key, now) = (key_of(path), resolve_now(path));
    // (The disk is asked with no lock held: one that doesn't answer stops nobody else.)
    let Some((id, place)) = lock(places()).find(&key) else { return Ok(now) };
    let note = |new: Place| {
        if new != place {
            instead_of(id, &place, new);
        }
    };
    let Some(is) = real_file(&now) else {
        // (With its folder gone for now, writing there says so itself; unless the folder is beside where it was,
        // under another name.)
        let (Some(was), Some(_)) = (place.real.as_deref().filter(|_| place.open), place.folder) else { return Ok(now) };
        let mut sought = place.sought;
        let away = found_again(was, place.folder, place.away.as_deref(), &mut sought, MAX_BESIDE).ok().flatten();
        is_away(&place, away.as_deref());
        note(Place { away: away.clone(), sought, ..place.clone() });
        return away.map_or(Ok(now), |at| Err(Some(at)));
    };
    // (Where it is was never known: this can't be told to be that.)
    let Some(was) = &place.real else { return Err(None) };
    let folder = is.parent().and_then(folder_id);
    // (Another folder may have its name by now. When it was ever found beside that one, that is another's; when it
    // wasn't, this is the same one as far as can be told: put back from a backup, or on a drive that came back.)
    let replaced = place.folder.is_some() && folder.is_some() && folder != place.folder;
    let is_another = *was == is
        && replaced
        && (place.another == folder
            || match found_again(was, place.folder, place.away.as_deref(), &mut None, MAX_LISTED) {
                Ok(found) => found.is_some(),
                // (It can't be told now. Nothing is noted: the next look may.)
                Err(_) => return Err(None),
            });
    if *was == is && !is_another {
        let mut there = Place { away: None, sought: None, folder: folder.or(place.folder), ..place.clone() };
        if now != path {
            there.leads(&key, &now);
        }
        note(there);
        return Ok(now);
    }
    let moved = place.folder.is_some() && folder == place.folder;
    if was.file_name() == is.file_name() && (moved || is_spelled_so(&place, &is)) && place.names.len() < MAX_NAMES {
        #[cfg(test)]
        if let Some(hook) = BEFORE_MOVED.take() {
            hook();
        }
        let new = Place::now(path, &now, place.open);
        // (A link turned since: what was asked now is of another place. The next look tells.)
        if new.real.as_ref() != Some(&is) || new.folder != folder {
            return Err(None);
        }
        seal::moved(&place.full, &new.full);
        packs_follow(&place, &[&now, &is, &new.full]);
        moved_to(id, &place, &key, &new);
        return Ok(now);
    }
    let mut sought = place.sought;
    let away = found_again(was, place.folder, place.away.as_deref(), &mut sought, MAX_BESIDE).ok().flatten();
    is_away(&place, away.as_deref());
    note(Place { away: away.clone(), sought, another: if is_another { folder } else { place.another }, ..place.clone() });
    Err(away)
}

/// Whether `is` is where the mailbox `place` was to be, whose folder wasn't there when that was noted: made since, the
/// disk may spell it otherwise than it was given (accents put together or taken apart, `..`). Not when a link is on the
/// way: somebody else put that there.
fn is_spelled_so(place: &Place, is: &Path) -> bool {
    let Some(dir) = place.real.as_deref().and_then(Path::parent).filter(|_| place.folder.is_none()) else { return false };
    dir.ancestors().all(|at| fs::symlink_metadata(at).is_ok_and(|m| m.is_dir())) && fs::canonicalize(dir).is_ok_and(|dir| is.parent() == Some(&*dir))
}

/// The mailbox `was` was found at `away`: what is known of its packs is known there too, before anybody reads there.
fn is_away(was: &Place, away: Option<&Path>) {
    if let Some(away) = away.filter(|at| was.away.as_deref() != Some(*at)) {
        packs_follow(was, &[away]);
    }
}

/// What is known of the packs of header blocks of the mailbox `was` is known by the names `to` of its file as well.
fn packs_follow(was: &Place, to: &[&Path]) {
    // (By the name it is open by first: where that led is the folder a save wrote into.)
    let names = was.names.iter().flat_map(|name| [name.led.as_deref(), Some(&*name.path)]).flatten();
    let from: Vec<&Path> = names.chain(was.real.as_deref()).chain([&*was.full]).chain(was.away.as_deref()).collect();
    for end in [PLAIN, seal::FOLDER] {
        let dirs = |files: &[&Path]| files.iter().map(|file| beside(file, end)).collect::<Vec<_>>();
        pack::known_too(&dirs(&from), &dirs(to));
    }
}

/// While the open mailbox at `path` can't be looked at, for its name leads to another place or its folder isn't
/// there: the id of the key it needs, when it is encrypted. `None` while it can.
pub fn out_of_sight(path: &Path) -> Option<Option<seal::MailboxId>> {
    let away = is_elsewhere(path) || real_file(&resolve(path)).is_none();
    away.then(|| seal::of_file(path).map(|vault| vault.id()))
}

/// Whether the path of the mailbox at `path` leads to another place than when it was opened: nothing is
/// written there, and it is to be saved under another name.
pub fn is_elsewhere(path: &Path) -> bool {
    standing(path).is_err()
}

/// [`is_elsewhere`], for the file `file` that an open mailbox's path led to.
fn is_exchanged(file: &Path) -> bool {
    let of = |place: &Place| place.names.iter().find(|name| name.led.as_deref() == Some(file)).map(|name| name.path.clone());
    let path = lock(places()).all.values().filter(|place| place.open).find_map(of);
    is_elsewhere(path.as_deref().unwrap_or(file))
}

/// The most links [`leads_to`] follows.
const MAX_LINKS: usize = 32;

// ---- names ----

/// The SHA-256 of a piece of content: its name on disk.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest([u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Digest {
        let mut out = [0u8; 32];
        for (o, b) in out.iter_mut().zip(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref()) {
            *o = *b;
        }
        Digest(out)
    }

    /// The 32 bytes of it.
    pub fn bytes(&self) -> [u8; 32] {
        self.0
    }

    /// 64 lowercase hex digits.
    pub fn hex(&self) -> String {
        let digit = |n: u8| char::from_digit(u32::from(n), 16).unwrap_or('0');
        self.0.iter().flat_map(|b| [digit(b >> 4), digit(b & 15)]).collect()
    }

    /// From exactly 64 lowercase hex digits. Nothing else names a content file, so nothing read
    /// from a mailbox file can become any other path.
    pub fn parse(text: &str) -> Option<Digest> {
        let digits = text.as_bytes();
        if digits.len() != 64 || !is_hex(text) {
            return None;
        }
        let mut out = [0u8; 32];
        for (o, pair) in out.iter_mut().zip(digits.chunks(2)) {
            let value = |i: usize| pair.get(i).and_then(|c| char::from(*c).to_digit(16));
            *o = (value(0)? * 16 + value(1)?) as u8;
        }
        Some(Digest(out))
    }
}

impl std::fmt::Debug for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.hex())
    }
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A content file as the mailbox file names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Ref {
    hash: Digest,
    len: u64,
}

impl Ref {
    fn of(bytes: &[u8]) -> Ref {
        Ref { hash: Digest::of(bytes), len: bytes.len() as u64 }
    }
}

impl Ref {
    fn from_model(r: &ContentRef) -> Ref {
        Ref { hash: Digest(r.sha256), len: r.len }
    }

    fn to_model(self) -> ContentRef {
        ContentRef { sha256: self.hash.0, len: self.len }
    }
}

/// One part of a message kept outside the mailbox file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Part {
    r: Ref,
    /// Its bytes are in memory. Not so for content left on disk when the mailbox was opened, or
    /// that couldn't be read: that keeps the name it had, and nothing can be written for it.
    held: bool,
}

/// The parts of one message kept outside the mailbox file; attachments by their index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Parts {
    text: Option<Part>,
    html: Option<Part>,
    /// The words the sender hid ([`Message::hidden_text`]), when over [`INLINE_MAX`] (#599).
    hidden: Option<Part>,
    attachments: Vec<Option<Part>>,
    /// The bytes a Digitally signed or Encrypted message came as ([`Message::original`], #30).
    original: Option<Part>,
    /// The header lines nothing reads by name ([`Message::header_block`], HS), over [`INLINE_MAX`].
    headers: Option<Part>,
    /// Where in a pack the header block is (#1376); `None`: a content file of its own (written by
    /// a development build of this format, until the next whole rewrite moves it into a pack).
    headers_at: Option<pack::Loc>,
}

impl Parts {
    fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.html.is_none()
            && self.hidden.is_none()
            && self.attachments.iter().all(Option::is_none)
            && self.original.is_none()
            && self.headers.is_none()
    }

    /// The parts kept as content files of their own (a header block in a pack is not one).
    fn all(&self) -> impl Iterator<Item = &Part> {
        self.all_with_kind().map(|(_, part)| part)
    }

    /// The same, each with whether it is the header block, told by the field it is kept in and
    /// never by its bytes: an attachment may hold the very same ones (#1399).
    fn all_with_kind(&self) -> impl Iterator<Item = (bool, &Part)> {
        let ordinary =
            self.text.iter().chain(&self.html).chain(&self.hidden).chain(self.attachments.iter().flatten()).chain(&self.original).map(|p| (false, p));
        let loose_headers = self.headers.iter().filter(|_| self.headers_at.is_none()).map(|p| (true, p));
        ordinary.chain(loose_headers)
    }

    /// As the mailbox file has it under `blobs`: `{"text":[hash,length],"attachments":[…,null]}`.
    fn json(&self) -> String {
        let one = |p: &Option<Part>| p.map_or_else(|| "null".to_string(), |p| format!("[\"{}\",{}]", p.r.hash.hex(), p.r.len));
        let mut fields = Vec::new();
        if self.text.is_some() {
            fields.push(format!("\"text\":{}", one(&self.text)));
        }
        if self.html.is_some() {
            fields.push(format!("\"html\":{}", one(&self.html)));
        }
        if self.hidden.is_some() {
            fields.push(format!("\"hidden\":{}", one(&self.hidden)));
        }
        if !self.attachments.is_empty() {
            fields.push(format!("\"attachments\":[{}]", self.attachments.iter().map(one).collect::<Vec<_>>().join(",")));
        }
        if self.original.is_some() {
            fields.push(format!("\"original\":{}", one(&self.original)));
        }
        match (self.headers, self.headers_at) {
            (Some(p), Some(at)) => fields.push(format!("\"headers\":[\"{}\",{},{},{}]", p.r.hash.hex(), p.r.len, at.pack, at.at)),
            (Some(_), None) => fields.push(format!("\"headers\":{}", one(&self.headers))),
            (None, _) => {}
        }
        format!("{{{}}}", fields.join(","))
    }

    /// The bytes of the parts that are in memory, out of the message they were worked out from.
    fn content<'a>(&self, m: &'a Message) -> Vec<(Ref, &'a [u8])> {
        let held = |p: &Option<Part>| p.filter(|p| p.held).map(|p| p.r);
        let mut out = Vec::new();
        if let Some(r) = held(&self.text) {
            out.push((r, m.body.text.as_bytes()));
        }
        if let (Some(r), Some(html)) = (held(&self.html), &m.body.html) {
            out.push((r, html.as_bytes()));
        }
        if let Some(r) = held(&self.hidden).filter(|_| !m.hidden_text.is_empty()) {
            out.push((r, m.hidden_text.as_bytes()));
        }
        for (p, a) in self.attachments.iter().zip(&m.attachments) {
            if let Some(r) = held(p) {
                out.push((r, a.data.as_slice()));
            }
        }
        if let (Some(r), Some(bytes)) = (held(&self.original), m.original_bytes()) {
            out.push((r, bytes));
        }
        // (A header block in a pack is written there as its record is worked out, `prepare`.)
        if let Some(r) = held(&self.headers).filter(|_| self.headers_at.is_none() && !m.header_block.data.is_empty()) {
            out.push((r, m.header_block.data.as_slice()));
        }
        out
    }
}

/// `blobs` as a mailbox file has it. Strictly typed: a file that says anything else there isn't
/// one of ours, and guessing would end in content being written back empty.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Head {
    version: u32,
    blobs: BTreeMap<Id, WireParts>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct WireParts {
    text: Option<(String, u64)>,
    html: Option<(String, u64)>,
    hidden: Option<(String, u64)>,
    #[serde(deserialize_with = "capped")]
    attachments: Vec<Option<(String, u64)>>,
    original: Option<(String, u64)>,
    /// Format 4 (HS): a message's header block.
    headers: Option<HeaderWire>,
}

/// A header block as a record names it: `[SHA-256, length, pack, offset]` (#1376), or
/// `[SHA-256, length]` for one a development build of this format kept as a content file of its
/// own. Anything else there is a damaged file, as for any other name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HeaderWire {
    hash: String,
    len: u64,
    at: Option<pack::Loc>,
}

impl HeaderWire {
    /// As a content file's name is given.
    fn name(&self) -> (String, u64) {
        (self.hash.clone(), self.len)
    }
}

impl<'de> Deserialize<'de> for HeaderWire {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<HeaderWire, D::Error> {
        struct Visit;
        impl<'de> serde::de::Visitor<'de> for Visit {
            type Value = HeaderWire;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("the name of a header block")
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<HeaderWire, A::Error> {
                use serde::de::Error as _;
                let hash: String = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(0, &self))?;
                let len: u64 = seq.next_element()?.ok_or_else(|| A::Error::invalid_length(1, &self))?;
                let at = match seq.next_element::<u32>()? {
                    None => None,
                    Some(pack) => Some(pack::Loc { pack, at: seq.next_element()?.ok_or_else(|| A::Error::invalid_length(3, &self))? }),
                };
                if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(A::Error::invalid_length(5, &self));
                }
                Ok(HeaderWire { hash, len, at })
            }
        }
        d.deserialize_seq(Visit)
    }
}

/// At most [`MAX_PARTS`] entries of a list; the rest is skipped without being kept.
fn capped<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Option<(String, u64)>>, D::Error> {
    struct Capped;
    impl<'de> serde::de::Visitor<'de> for Capped {
        type Value = Vec<Option<(String, u64)>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a list of content names")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut out = Vec::new();
            while out.len() < MAX_PARTS {
                match seq.next_element()? {
                    Some(item) => out.push(item),
                    None => return Ok(out),
                }
            }
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(out)
        }
    }
    d.deserialize_seq(Capped)
}

fn parse_ref(wire: &(String, u64)) -> Option<Ref> {
    Digest::parse(&wire.0).map(|hash| Ref { hash, len: wire.1 })
}

impl WireParts {
    /// Every name of a content file given, parsed or not (a header block in a pack is in none).
    fn hashes(&self) -> impl Iterator<Item = Digest> + '_ {
        let loose_headers = self.headers.as_ref().filter(|h| h.at.is_none()).map(HeaderWire::name);
        self.text
            .iter()
            .chain(&self.html)
            .chain(&self.hidden)
            .chain(self.attachments.iter().flatten())
            .chain(&self.original)
            .filter_map(parse_ref)
            .chain(loose_headers.as_ref().and_then(parse_ref))
            .map(|r| r.hash)
    }

    /// The parts as named, all taken to be in memory (what couldn't be read is marked after).
    fn parts(&self) -> Parts {
        let one = |p: &Option<(String, u64)>| p.as_ref().and_then(parse_ref).map(|r| Part { r, held: true });
        Parts {
            text: one(&self.text),
            html: one(&self.html),
            hidden: one(&self.hidden),
            attachments: self.attachments.iter().map(one).collect(),
            original: one(&self.original),
            headers: one(&self.header_wire().map(|h| h.name())),
            headers_at: self.header_wire().filter(|h| Digest::parse(&h.hash).is_some()).and_then(|h| h.at),
        }
    }

    /// The name of the header block, unless it says more bytes than a block can be (a hostile
    /// file): then there is none, and the message's other header lines are all it has.
    fn header_wire(&self) -> Option<HeaderWire> {
        self.headers.clone().filter(|h| h.len <= mailcraft_model::headers::MAX_HEADER_BLOCK as u64)
    }
}

// ---- what is known about a mailbox file ----

/// A mailbox file as this program last read or wrote it, to notice anybody else writing it.
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    /// The SHA-256 of every byte of it as read or written here, when that is known: for a file
    /// whose time says it changed although nobody wrote it (a network share whose times come
    /// late, or a folder kept in step by another program), which is then still this program's.
    sum: Sum,
}

/// What a [`Stamp`] knows of a file's bytes: their SHA-256, nothing, or a SHA-256 still being
/// worked out on a thread of its own from the bytes an opening read ([`Hashing`]). Nothing asks a
/// stamp about bytes but a save, which waits for it first ([`Sum::settle`]).
enum Sum {
    None,
    Ready(ring::digest::Context),
    /// The thread working it out, which says how many bytes it summed; and how many the file has.
    Pending(std::thread::JoinHandle<Option<(u64, ring::digest::Context)>>, u64),
}

impl Sum {
    fn of(sum: Option<ring::digest::Context>) -> Sum {
        sum.map_or(Sum::None, Sum::Ready)
    }

    /// Wait for a sum being worked out. One of fewer bytes than the file has, or none (the
    /// thread stopped), is no sum: the file is then read through again when its time says it
    /// changed, as for a file whose bytes were never known.
    fn settle(&mut self) {
        if let Sum::Pending(..) = self
            && let Sum::Pending(thread, len) = std::mem::replace(self, Sum::None)
            && let Ok(Some((summed, sum))) = thread.join()
            && summed == len
        {
            *self = Sum::Ready(sum);
        }
    }

    fn take(mut self) -> Option<ring::digest::Context> {
        self.settle();
        match self {
            Sum::Ready(sum) => Some(sum),
            Sum::None | Sum::Pending(..) => None,
        }
    }
}

impl Stamp {
    /// The file as it is now, if it is still `len` bytes long (what was read or written of it),
    /// with what its bytes were (`sum`), when that is known.
    fn of(path: &Path, len: u64, sum: Option<ring::digest::Context>) -> Option<Stamp> {
        Stamp::with(path, len, Sum::of(sum))
    }

    /// [`Stamp::of`], with what is known, or will be, of its bytes.
    fn with(path: &Path, len: u64, sum: Sum) -> Option<Stamp> {
        let meta = fs::metadata(path).ok()?;
        (meta.len() == len).then(|| Stamp { len, modified: meta.modified().ok(), sum })
    }

    /// The file is still the one this was taken of.
    fn still(&self, path: &Path) -> bool {
        fs::metadata(path).is_ok_and(|m| m.len() == self.len && m.modified().ok() == self.modified)
    }

    /// [`Stamp::still`], or, when only its time says otherwise, its bytes are still the ones this
    /// was taken of (read through to know; then the time is taken as it is now).
    fn ours(&mut self, path: &Path) -> bool {
        if self.still(path) {
            return true;
        }
        self.sum.settle();
        let Sum::Ready(sum) = &self.sum else { return false };
        let Ok(meta) = fs::metadata(path) else { return false };
        if meta.len() != self.len {
            return false;
        }
        let same = sum_of(path).is_ok_and(|(len, now)| len == self.len && now.as_ref() == sum.clone().finish().as_ref());
        if same {
            self.modified = meta.modified().ok();
        }
        same
    }
}

/// The SHA-256 of the file at `path`, and how many bytes it has, read through in pieces.
fn sum_of(path: &Path) -> std::io::Result<(u64, ring::digest::Digest)> {
    let mut r = Summed::new(regular(path)?);
    std::io::copy(&mut r, &mut std::io::sink())?;
    Ok((r.len, r.sum.finish()))
}

/// [`crate::io::regular_file`]: the mailbox file, or another, open to be read when it is a plain one. (Nothing else is
/// waited for.)
fn regular(path: &Path) -> std::io::Result<fs::File> {
    crate::io::regular_file(path).map_err(|e| match e {
        crate::io::ReadError::Io(e) => e,
        e => std::io::Error::other(e.to_string()),
    })
}

/// What is read through it, or written, is summed (SHA-256) as it goes.
struct Summed<T> {
    inner: T,
    sum: ring::digest::Context,
    len: u64,
}

impl<T> Summed<T> {
    fn new(inner: T) -> Summed<T> {
        Summed { inner, sum: ring::digest::Context::new(&ring::digest::SHA256), len: 0 }
    }

    fn took(&mut self, bytes: &[u8]) {
        self.sum.update(bytes);
        self.len = self.len.saturating_add(bytes.len() as u64);
    }
}

impl<T: std::io::Read> std::io::Read for Summed<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.took(buf.get(..n).unwrap_or(&[]));
        Ok(n)
    }
}

impl<T: std::io::Write> std::io::Write for Summed<T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.took(buf.get(..n).unwrap_or(&[]));
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// What is read through it is summed (SHA-256) on a thread of its own, so that an opening doesn't
/// wait for it ([`Sum::Pending`]). The bytes go over in the pieces they were read in; a thread
/// that can't be started, or stops, leaves no sum.
struct Hashing<T> {
    inner: T,
    to: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    thread: Option<std::thread::JoinHandle<Option<(u64, ring::digest::Context)>>>,
}

/// Pieces read ahead of the thread summing them, at most.
const HASH_QUEUE: usize = 16;

/// Most bytes in one piece sent to be summed (and the opening's read buffer): what waits to be
/// summed is never more than [`HASH_QUEUE`] of them, 16 MB, however large a record.
const HASH_PIECE: usize = 1 << 20;

impl<T> Hashing<T> {
    fn new(inner: T, #[cfg_attr(not(test), allow(unused_variables))] path: &Path) -> Hashing<T> {
        let (to, from) = std::sync::mpsc::sync_channel::<Vec<u8>>(HASH_QUEUE);
        #[cfg(test)]
        let hold = hash_hold(path);
        let thread = std::thread::Builder::new()
            .name("summing the mailbox file".into())
            .spawn(move || {
                let mut sum = Summed::new(());
                for piece in from {
                    sum.took(&piece);
                }
                #[cfg(test)]
                if let Some(hold) = hold {
                    let _ = hold.recv();
                }
                Some((sum.len, sum.sum))
            })
            .inspect_err(|e| log::warn!("couldn't start summing the mailbox file: {e}"))
            .ok();
        Hashing { inner, to: thread.as_ref().map(|_| to), thread }
    }

    /// The sum being worked out of everything read: [`Sum::Pending`] for a file `len` bytes long.
    fn sum(mut self, len: u64) -> Sum {
        // (No more pieces: the thread finishes what it has.)
        self.to = None;
        self.thread.take().map_or(Sum::None, |thread| Sum::Pending(thread, len))
    }
}

impl<T: std::io::Read> std::io::Read for Hashing<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if self.to.is_some() && !self.send(buf.get(..n).unwrap_or(&[])) {
            // The thread stopped, or there was no memory for a copy: there is no sum of the file.
            self.to = None;
            self.thread = None;
        }
        Ok(n)
    }
}

impl<T> Hashing<T> {
    /// Send `bytes` to be summed, in pieces of at most [`HASH_PIECE`]. Whether they went.
    fn send(&self, bytes: &[u8]) -> bool {
        let Some(to) = &self.to else { return false };
        bytes.chunks(HASH_PIECE).all(|piece| {
            let mut copy = Vec::new();
            #[cfg(test)]
            {
                let (read, largest) = SUMMED.get();
                SUMMED.set((read.max(bytes.len()), largest.max(piece.len())));
                if NO_MEMORY_FOR_SUM.get() {
                    return false;
                }
            }
            copy.try_reserve_exact(piece.len()).is_ok() && {
                copy.extend_from_slice(piece);
                to.send(copy).is_ok()
            }
        })
    }
}

/// For a test: the thread summing the file at a path waits, once it has summed it, until the
/// test sends or lets go, so that a save can come while the sum is still being worked out.
#[cfg(test)]
type HashHold = Mutex<Option<(PathBuf, std::sync::mpsc::Receiver<()>)>>;
#[cfg(test)]
static HASH_HOLD: HashHold = Mutex::new(None);

#[cfg(test)]
thread_local! {
    /// For a test: a copy of what is read, to be summed, finds no memory (on this thread).
    static NO_MEMORY_FOR_SUM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// For a test: the largest read handed to be summed on this thread, and the largest piece it went in.
    static SUMMED: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

#[cfg(test)]
fn hash_hold(path: &Path) -> Option<std::sync::mpsc::Receiver<()>> {
    let mut held = lock(&HASH_HOLD);
    if held.as_ref().is_some_and(|(p, _)| p == path) { held.take().map(|(_, r)| r) } else { None }
}

/// An item as the mailbox file has it, as last read or written here: so that an item nobody
/// touched since costs a lookup, not its JSON.
struct Entry<T> {
    /// The item in memory that is what the record says. While this is alive the allocation can't
    /// be reused and the item in it can't change in place (changing a shared item makes a new
    /// one, and so does changing one only this points at besides), so the same address is the
    /// same item. Dangling when that isn't known (a file the opening had to repair).
    of: Weak<T>,
    /// Its record's checksum: what the record says, in 16 bytes.
    fp: Fp,
    /// The bytes its record takes.
    size: u64,
}

impl<T> Entry<T> {
    fn is(&self, item: &Arc<T>) -> bool {
        std::ptr::eq(self.of.as_ptr(), Arc::as_ptr(item))
    }
}

/// A message as the mailbox file has it: as [`Entry`], and the content it names.
struct Msg {
    entry: Entry<Message>,
    parts: Parts,
}

/// What the mailbox file in this form says, as last read or written here.
struct Disk {
    messages: BTreeMap<Id, Msg>,
    contacts: BTreeMap<Id, Entry<Contact>>,
    events: BTreeMap<Id, Entry<Event>>,
    tasks: BTreeMap<Id, Entry<Task>>,
    rest: (Fp, u64),
    /// The bytes of the records that say what the mailbox is now (the rest and every item).
    live: u64,
    /// Where the last commit ends.
    len: u64,
    tail: Tail,
    /// The file is in an older format than [`INDEX_VERSION`]: its next save writes it whole
    /// (what it names is known all the same, for a sweep).
    old: bool,
    /// An encrypted mailbox's file: what the next save appended to it follows.
    chain: Option<seal::Chain>,
    /// The file's bytes still hold messages that are in the mailbox no more: a save that appends
    /// says that they went, and leaves what they were to be read until the file is written whole.
    taken_out: bool,
    /// What its saves come to ([`own`]).
    trail: index::Trail,
}

impl Disk {
    fn new(rest: (Fp, u64), trail: index::Trail) -> Disk {
        Disk {
            messages: BTreeMap::new(),
            contacts: BTreeMap::new(),
            events: BTreeMap::new(),
            tasks: BTreeMap::new(),
            rest,
            live: rest.1,
            len: index::HEADER_LEN,
            tail: Tail::Clean,
            old: false,
            chain: None,
            taken_out: false,
            trail,
        }
    }

    /// A save can be appended: the file ends where its last save did.
    fn appendable(&self) -> bool {
        self.tail == Tail::Clean
    }

    /// Whether the file has outgrown what it says, so that the next save writes it whole.
    fn outgrown(&self) -> bool {
        self.len > self.live.saturating_mul(2).saturating_add(COMPACT_SLACK)
    }
}

/// Count `parts` among the content the file names.
fn hold(live: &mut HashMap<Digest, u32>, parts: &Parts) {
    for p in parts.all() {
        let n = live.entry(p.r.hash).or_default();
        *n = n.saturating_add(1);
    }
}

/// No longer count `parts` among the content the file names; what it no longer names at all goes
/// into `gone`.
fn release(live: &mut HashMap<Digest, u32>, parts: &Parts, gone: &mut HashSet<Digest>) {
    for p in parts.all() {
        if let Some(n) = live.get_mut(&p.r.hash) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                live.remove(&p.r.hash);
                gone.insert(p.r.hash);
            }
        }
    }
}

/// A mailbox as it was opened, to know it again without keeping it: its messages by where they
/// are in memory (a message that changes moves, see [`Entry`]), the rest by its SHA-256.
struct Loaded {
    messages: Vec<(Id, Weak<Message>)>,
    rest: Digest,
}

impl Loaded {
    /// Everything but the messages, as the model writes it.
    fn rest(mailbox: &Mailbox) -> Option<Digest> {
        let mut shell = mailbox.clone();
        shell.messages = Default::default();
        serde_json::to_vec(&shell).ok().map(|bytes| Digest::of(&bytes))
    }

    fn of(mailbox: &Mailbox) -> Option<Loaded> {
        let messages = mailbox.messages.iter().map(|(id, m)| (*id, Arc::downgrade(m))).collect();
        Some(Loaded { messages, rest: Loaded::rest(mailbox)? })
    }

    fn is(&self, mailbox: &Mailbox) -> bool {
        self.messages.len() == mailbox.messages.len()
            && self.messages.iter().zip(&mailbox.messages).all(|((id, was), (now, m))| id == now && std::ptr::eq(was.as_ptr(), Arc::as_ptr(m)))
            && Loaded::rest(mailbox) == Some(self.rest)
    }
}

/// The mailbox as it was opened ([`Loaded`]), unless its file says what this program no longer
/// writes (a way of reading Outlook's Favorites that is gone: `Account::retired_favorites_choice`):
/// then the next save writes it, however little else has changed (the rest record, which no
/// longer says it), so that what it said is said only once.
fn loaded_unless_retired(mailbox: &Mailbox) -> Option<Loaded> {
    if mailbox.accounts.iter().any(|a| a.retired_favorites_choice) { None } else { Loaded::of(mailbox) }
}

#[derive(Default)]
struct State {
    /// How the mailbox was kept when it was last opened or saved here: encrypted under this id, or
    /// (`Some(None)`) not. What is in memory names content in the folder of that form.
    kept_as: Option<Option<seal::MailboxId>>,
    /// The content the mailbox file on disk names, as last read or written here, and by how
    /// many parts. A sweep, by this program or another, leaves these alone; anything else is
    /// written (or its time renewed) before a mailbox file names it.
    live: HashMap<Digest, u32>,
    /// Of `live`, the content found missing from the folder: a message that has it again (its
    /// server sent it once more, #3100 and #3255) has it written, though the file names it.
    /// Taken out again once a save wrote it or found it whole.
    lost: HashSet<Digest>,
    /// Something was found missing since the mailbox was opened: a part the file names is looked for
    /// before a changed message is saved without writing it ([`State::to_write`]).
    doubted: bool,
    /// Something was found missing that no save has looked beyond: the next one looks for what the
    /// messages nobody changed have in memory as well, once.
    look: bool,
    /// What the save being made wrote again so far.
    repairs: Repairs,
    stamp: Option<Stamp>,
    /// The mailbox as it was opened, until something else is saved: a mailbox nobody changed is
    /// not rewritten, whatever form its file has.
    loaded: Option<Loaded>,
    /// The file is in this form, and this is what it says (with `stamp`).
    disk: Option<Disk>,
    /// The file was opened in an earlier form (1 or 2): it is kept beside the new one when that
    /// takes its place.
    legacy: Option<u32>,
    /// Why the file is still to be kept aside: what wasn't, for the save that was to do it failed, or found
    /// only as it wrote that somebody else had written the file.
    owed: Option<Keep>,
    /// It was read as a stream (`stream`): its content is in the folder beside it, and the file
    /// must be kept aside before it is written over, or nothing is written.
    streamed: bool,
    /// The SHA-256 of attachments already worked out, by where their bytes are.
    hashes: HashMap<usize, (Weak<Vec<u8>>, Digest)>,
    /// The newest state written (see [`next_seq`]): an older one arriving late is dropped.
    newest: u64,
    swept: Option<Instant>,
    /// When the file was last written whole here.
    whole_at: Option<Instant>,
    /// It couldn't be since, to be rid of removed mail ([`without_the_removed`]).
    not_whole: Option<NotWhole>,
    /// What this program still holds in memory that the file let go of: messages whose record
    /// was replaced or removed, while something keeps them (an Undo step). A sweep leaves the
    /// content they keep on disk alone, so that going back to one of them and saving it finds
    /// its content there ([`Pins`]).
    pins: Pins,
    /// Content the mailbox file named at some time while this program ran. A message that names
    /// it again is this mailbox's, not one carried over from another ([`on_disk_here`]).
    named_before: HashSet<Digest>,
    /// The file as [`open_ahead`] read it, for the next [`open`] of it to take, with the file's
    /// length and time then: anything written to it since drops it.
    ahead: Option<(Box<Opened>, Stamp)>,
    /// The content folder, and the content in it the opening left on disk without looking for
    /// it, with how many parts name each, for [`check_parts`].
    unchecked: Option<(PathBuf, Vec<(Ref, u32)>, Vec<Ref>)>,
    /// The bodies the budget holds that an opening for a window left on disk, newest first, for
    /// [`bodies_later`].
    later: Option<Vec<crate::session::BodyLater>>,
}

/// Messages the mailbox file no longer says as they are in memory, held by nothing but a weak
/// handle: once nothing else holds one, it goes.
#[derive(Default)]
struct Pins {
    held: Vec<Weak<Message>>,
    /// How many there were after the last tidy-up, to tidy up again when that has doubled.
    after_tidy: usize,
}

impl Pins {
    /// Keep an eye on the message a record that is replaced or removed was written from.
    fn add(&mut self, of: &Weak<Message>) {
        if of.strong_count() == 0 {
            return;
        }
        self.held.push(of.clone());
        if self.held.len() > self.after_tidy.saturating_mul(2).max(256) {
            self.held.retain(|w| w.strong_count() > 0);
            self.after_tidy = self.held.len();
        }
    }

    /// The content that messages still in memory keep on disk (named on them, not in memory).
    fn kept(&mut self) -> HashSet<Digest> {
        self.kept_where(|_| true)
    }

    /// The header blocks that messages still in memory keep outside it (#1376).
    fn kept_blocks(&mut self) -> Vec<Ref> {
        self.held.retain(|w| w.strong_count() > 0);
        self.after_tidy = self.held.len();
        self.held
            .iter()
            .filter_map(Weak::upgrade)
            .filter_map(|m| m.header_block.kept.filter(|_| m.header_block.data.is_empty()))
            .map(|r| Ref::from_model(&r))
            .collect()
    }

    /// [`Pins::kept`], of the messages `which` chooses.
    fn kept_where(&mut self, which: impl Fn(&Message) -> bool) -> HashSet<Digest> {
        self.held.retain(|w| w.strong_count() > 0);
        self.after_tidy = self.held.len();
        let mut out = HashSet::new();
        for m in self.held.iter().filter_map(Weak::upgrade).filter(|m| which(m)) {
            if let Some(k) = m.kept.as_deref() {
                out.extend(k.text.iter().chain(&k.html).chain(&k.hidden).map(|r| Digest(r.sha256)));
            }
            out.extend(m.attachments.iter().filter_map(|a| a.kept).map(|r| Digest(r.sha256)));
            out.extend(m.original.as_ref().and_then(|o| o.kept).map(|r| Digest(r.sha256)));
            out.extend(m.header_block.kept.map(|r| Digest(r.sha256)));
        }
        out
    }
}

/// What a save did about content found missing or damaged ([`write_content`]).
#[derive(Default)]
struct Repairs {
    /// Written again, or found whole after all.
    done: Vec<Digest>,
    /// The content folder couldn't be written to: some of it is still to be tried.
    stopped: bool,
}

impl State {
    /// Whether content held in memory is to be written under `dir`: the file doesn't name it, or
    /// names it and it was found missing. Once anything was, the rest is looked for too, from then
    /// on: what is gone was found by one part of a message, and the others went with it.
    fn to_write(&self, r: &Ref, dir: &Path, folders: &Folders) -> bool {
        !self.live.contains_key(&r.hash) || self.lost.contains(&r.hash) || (self.doubted && !present(dir, r, folders))
    }
}

#[derive(Default)]
struct Shared {
    /// A host keeps this file up to date by itself ([`BackgroundSave::follow`]).
    followed: AtomicBool,
    state: Mutex<State>,
    /// Messages a session holds (an Undo or Redo step) that aren't the ones in its mailbox
    /// ([`keep_held`]): a sweep leaves the content they keep on disk alone, as it does for [`Pins`].
    /// Apart from `state`, so that holding one never waits for a save being written.
    held: Mutex<Pins>,
    /// How many copies of the mailbox are being written from what is beside it ([`being_copied`]).
    copying: AtomicUsize,
    /// What is there is a copy this program wrote before a switch ([`save_copy`]): the next one may take its place.
    is_copy: AtomicBool,
    /// How far the save holding `state` has got: read without that lock, which a save holds
    /// from start to end.
    progress: Progress,
    /// Content that messages let go of when they went back to their headers and preview (#143),
    /// with the state of the session that let go of it: removed once a state at least that new
    /// is saved, unless something else still names it ([`forget_when_saved`]).
    forgetting: Mutex<Vec<(u64, Ref)>>,
    /// Content written ahead of the messages that name it (`stash`, a .pst import), with the
    /// sequence number of the last time it was asked for: left alone by every sweep until a
    /// mailbox file saved from a state after that names it.
    ahead: Mutex<HashMap<Digest, u64>>,
    /// A state handed over after this one ([`next_seq`]; 0: none) is written whole
    /// ([`write_whole_when_saved`]).
    whole_from: AtomicU64,
    /// Why mail that was removed is still in the file ([`removed_mail_stays`]).
    stays: Mutex<Option<String>>,
    /// Content found missing since the last save, for [`State::lost`]. Apart from `state`, so that
    /// a look for it never waits for a save being written.
    lost: Mutex<HashSet<Digest>>,
}

/// Note that the content `r` of the mailbox at `path` was found missing or damaged
/// ([`State::lost`]): written again should a message have it.
fn note_lost(path: &Path, r: &Ref) {
    lock(&shared(path).lost).insert(r.hash);
}

/// Most content names waiting to be forgotten ([`forget_when_saved`]); past this the sweep
/// takes the rest in its own time.
const MAX_FORGETTING: usize = 4_000_000;

/// Whether message `m` names content it keeps on disk rather than in memory.
fn names_kept(m: &Message) -> bool {
    m.kept.is_some()
        || m.attachments.iter().any(|a| a.kept.is_some())
        || m.original.as_ref().is_some_and(|o| o.kept.is_some())
        || m.header_block.kept.is_some()
}

/// Keep the content that `messages` keep on disk (named on them, not in memory) from being swept
/// beside the mailbox file at `path` while anything still holds them: what a session's Undo and
/// Redo steps hold that its mailbox no longer has as it is (a message deleted, or brought into
/// memory or let go of since the step was taken), which the file itself may no longer name and
/// whose record the store may never have written from that very message. A handle that nothing
/// else holds goes by itself.
pub fn keep_held<'a>(path: &Path, messages: impl IntoIterator<Item = &'a Arc<Message>>) {
    let mut wanted = messages.into_iter().filter(|m| names_kept(m)).peekable();
    if wanted.peek().is_none() {
        return;
    }
    let shared = shared(path);
    let mut held = lock(&shared.held);
    for m in wanted {
        held.add(&Arc::downgrade(m));
    }
}

/// How far a save has got ([`SaveProgress`]): the stage it is at and how many of its steps are
/// done, set by whoever saves the file and read by whoever wants to show it.
#[derive(Default)]
struct Progress {
    stage: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
    /// Tests: milliseconds each step takes on top, as on a slow disk.
    #[cfg(test)]
    pause_ms: AtomicU64,
}

impl Progress {
    /// A stage of `total` steps begins.
    fn begin(&self, stage: SaveStage, total: usize) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total as u64, Ordering::Relaxed);
        self.stage.store(stage as u8, Ordering::Relaxed);
    }

    /// One more step of the stage is done.
    fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        std::thread::sleep(Duration::from_millis(self.pause_ms.load(Ordering::Relaxed)));
    }

    fn get(&self) -> (SaveStage, u64, u64) {
        let stage = match self.stage.load(Ordering::Relaxed) {
            s if s == SaveStage::Messages as u8 => SaveStage::Messages,
            s if s == SaveStage::Content as u8 => SaveStage::Content,
            _ => SaveStage::Waiting,
        };
        let total = self.total.load(Ordering::Relaxed);
        (stage, self.done.load(Ordering::Relaxed).min(total), total)
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// What this program knows about the mailbox file at `path`. One per file, so that everybody
/// saving it (a command, the background saver) takes turns.
fn shared(path: &Path) -> Arc<Shared> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Shared>>>> = OnceLock::new();
    let key = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    lock(ALL.get_or_init(Default::default)).entry(key).or_default().clone()
}

/// States of a mailbox are numbered as they are handed over to be written, so that of two saves
/// racing for the same file the later state wins whichever gets to the disk first.
fn next_seq() -> u64 {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    SEQ.fetch_add(1, Ordering::Relaxed) + 1
}

/// Whether a host keeps the mailbox file at `path` up to date by itself.
pub fn followed(path: &Path) -> bool {
    shared(path).followed.load(Ordering::Relaxed)
}

// ---- files ----

/// A name for a temporary file beside `path`.
fn temp_beside(path: &Path) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".{}-{nanos:x}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    path.with_file_name(name)
}

/// Whether `name` is a temporary file [`temp_beside`] made for `stem`.
pub(crate) fn is_temp_of(name: &str, stem: &str) -> bool {
    name.strip_prefix(stem).and_then(|rest| rest.strip_prefix('.')).and_then(|rest| rest.strip_suffix(".tmp")).is_some_and(|middle| {
        let mut parts = middle.split('-');
        let ok = |p: Option<&str>, hex: bool| p.is_some_and(|p| if hex { is_hex(p) } else { !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()) });
        ok(parts.next(), false) && ok(parts.next(), true) && ok(parts.next(), false) && parts.next().is_none()
    })
}

/// Rename `from` over `to`. On Windows a file somebody has open (a virus scanner, a backup) can't
/// be replaced that instant: try again for a moment before giving up.
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            done => return done,
        }
    }
}

/// Write `bytes` to `path` so that a crash leaves what was there or all of the new file: into a
/// temporary file beside it, flushed to the disk, then renamed over.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = AtomicFile::create(path)?;
    file.write_all(bytes)?;
    file.commit()
}

/// A new file for its owner only, created where nothing is (never through something already
/// there by that name).
pub(crate) fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut open = fs::OpenOptions::new();
    open.write(true).create_new(true);
    // Mail is private: nobody else on the machine reads it.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(path)
}

/// Open `file`, one of ours that is found by its name, in the way `how` says: only ever a plain file, and
/// never through a link. What was opened is looked at, not what has the name a moment before or after.
/// Every file of ours that is written into where it is, is opened by this (`tests/deleting_sites.rs`).
pub fn open_own(file: &Path, how: impl FnOnce(&mut fs::OpenOptions) -> &mut fs::OpenOptions) -> std::io::Result<fs::File> {
    let mut open = fs::OpenOptions::new();
    how(&mut open);
    // (Nor is a pipe waited for.)
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut open, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    // FILE_FLAG_OPEN_REPARSE_POINT: a link opens as itself, and then isn't a plain file.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut open, 0x0020_0000);
    let opened = open.open(file)?;
    let meta = opened.metadata()?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::other("not a plain file"));
    }
    // FILE_ATTRIBUTE_REPARSE_POINT on a plain file: one a cloud drive or a disk that keeps files once
    // gives the bytes of, which only the ordinary way of opening asks for.
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        drop(opened);
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut open, 0);
        let again = open.open(file)?;
        // (Opened by its name again: the same file, as far as can be told.)
        let of = |m: &fs::Metadata| (m.len(), m.created().ok(), m.modified().ok());
        return if of(&again.metadata()?) == of(&meta) { Ok(again) } else { Err(std::io::Error::other("another file was put there")) };
    }
    Ok(opened)
}

/// [`open_own`], of a file MailCraft never gives a second name: one that has several is somebody else's as
/// well. (Not for the mailbox file and its content, which copies of ours share. On Windows the standard
/// library has no stable way to ask; there only who may change a file can give it another name.)
pub(crate) fn open_single(file: &Path, how: impl FnOnce(&mut fs::OpenOptions) -> &mut fs::OpenOptions) -> std::io::Result<fs::File> {
    let opened = open_own(file, how)?;
    if has_more_names(&opened.metadata()?) { Err(std::io::Error::other("the file has another name as well")) } else { Ok(opened) }
}

/// Whether the plain file `meta` is of has more than one name, where that can be told.
pub(crate) fn has_more_names(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    return meta.is_file() && std::os::unix::fs::MetadataExt::nlink(meta) > 1;
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

/// A new file for its owner only, at a name something may have been left at (by a run that
/// stopped halfway): that is removed first, and never written through.
pub fn create_private_replacing(path: &Path) -> std::io::Result<fs::File> {
    let _ = fs::remove_file(path);
    create_private(path)
}

/// Give the file `from` a second name, `to`, where nothing is. An error where the file system has no
/// such thing, or no more of them for this file: the caller makes a copy instead.
pub(crate) fn second_name(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(any(test, feature = "test-support"))]
    if crate::test_support::no_second_names() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    fs::hard_link(from, to)
}

/// Make the folder `dir` and those above it that are missing, each for its owner only (on Unix;
/// elsewhere a folder takes what the folder it is in allows, which in the user's own profile is
/// the user alone). A folder that is already there is left as it is: [`make_private`] closes it.
pub fn create_private_dir_all(dir: &Path) -> std::io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Close the folder `dir`, when it is one (not a link to one), to everyone but its owner: for a
/// folder of ours that an earlier version made open to be read by others (Unix; elsewhere
/// nothing is changed). Nothing there is no error.
pub fn make_private(dir: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_dir() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                if meta.permissions().mode() & 0o077 != 0 {
                    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
                }
            }
            Ok(())
        }
        Ok(_) => Err(std::io::Error::other("not a folder")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
thread_local! {
    /// How many files and folders were flushed on this thread.
    static FLUSHED: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
fn flushed() {
    FLUSHED.set(FLUSHED.get().saturating_add(1));
}

/// Flush the folder `path` is in, so that a rename in it reaches the disk (where folders can be
/// flushed).
fn sync_dir_of(path: &Path) {
    #[cfg(test)]
    flushed();
    #[cfg(unix)]
    {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if let Ok(dir) = fs::File::open(dir) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// A file written to a temporary file beside it and renamed over it when it is whole
/// ([`AtomicFile::commit`]); dropped before that, the temporary file goes and nothing changed.
pub(crate) struct AtomicFile {
    tmp: PathBuf,
    path: PathBuf,
    out: Option<std::io::BufWriter<fs::File>>,
}

impl AtomicFile {
    pub(crate) fn create(path: &Path) -> std::io::Result<AtomicFile> {
        let mut tries = 0;
        loop {
            let tmp = temp_beside(path);
            match create_private(&tmp) {
                Ok(file) => {
                    let out = Some(std::io::BufWriter::with_capacity(64 << 10, file));
                    return Ok(AtomicFile { tmp, path: path.to_path_buf(), out });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 8 => tries += 1,
                Err(e) => return Err(e),
            }
        }
    }

    /// Flushed to the disk, still under its temporary name: where to read it back before
    /// [`AtomicFile::commit`].
    fn settle(&mut self) -> std::io::Result<&Path> {
        let out = self.out.as_mut().ok_or_else(|| std::io::Error::other("already written"))?;
        out.flush()?;
        out.get_ref().sync_all()?;
        Ok(&self.tmp)
    }

    /// For a test: left where it is under its temporary name, as when the program stops there.
    #[cfg(test)]
    fn abandon(self) {
        std::mem::forget(self);
    }

    /// Flushed to the disk, then renamed over the file it stands for.
    pub(crate) fn commit(self) -> std::io::Result<()> {
        let path = self.path.clone();
        self.put_in_place()?;
        sync_dir_of(&path);
        Ok(())
    }

    /// [`AtomicFile::commit`], but for its new name, which is on the disk once its folder is flushed.
    fn put_in_place(mut self) -> std::io::Result<()> {
        let out = self.out.take().ok_or_else(|| std::io::Error::other("written twice"))?;
        let file = out.into_inner().map_err(|e| e.into_error())?;
        #[cfg(test)]
        flushed();
        file.sync_all()?;
        drop(file);
        rename_over(&self.tmp, &self.path)
    }
}

impl std::io::Write for AtomicFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.out.as_mut().ok_or_else(|| std::io::Error::other("already written"))?.write(buf)
    }

    fn write_all(&mut self, buf: &[u8]) -> std::io::Result<()> {
        self.out.as_mut().ok_or_else(|| std::io::Error::other("already written"))?.write_all(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.as_mut().map_or(Ok(()), |o| o.flush())
    }
}

impl Drop for AtomicFile {
    fn drop(&mut self) {
        // Not renamed over: what was written goes (whether or not it was renamed, it is no
        // longer under this name).
        drop(self.out.take());
        #[cfg(test)]
        if convert::UNREMOVABLE.get() {
            return;
        }
        let _ = fs::remove_file(&self.tmp);
    }
}

/// Make the folder `dir` (its parent is there), for its owner only.
fn make_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// What is at `path`, which is `root` or in it, at this moment: `None` when nothing is. An error when
/// that can't be told, or when something on the way there from `root` (itself among it) isn't a folder
/// of its own.
pub(crate) fn kind_within(root: &Path, path: &Path) -> std::io::Result<Option<fs::FileType>> {
    let is_below = path.strip_prefix(root).is_ok_and(|below| below.components().all(|step| matches!(step, std::path::Component::Normal(_))));
    let steps: Vec<&Path> = path.ancestors().take_while(|step| is_below && step.starts_with(root)).collect();
    let mut kind: std::io::Result<Option<fs::FileType>> = Err(std::io::Error::other("it isn't in that folder"));
    for step in steps.into_iter().rev() {
        if matches!(&kind, Ok(Some(on_the_way)) if !on_the_way.is_dir()) {
            return Err(std::io::Error::other("a link or a file is in a folder's place"));
        }
        kind = match fs::symlink_metadata(step) {
            Ok(meta) => Ok(Some(meta.file_type())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
    }
    kind
}

/// What is in the folder `dir`, `most` entries at most. `unread` is set when that isn't all there is, or
/// may not be: the folder or an entry of it couldn't be read, or there are more.
pub(crate) fn listing<'a>(dir: &Path, most: usize, unread: &'a Cell<bool>) -> impl Iterator<Item = (fs::DirEntry, fs::FileType)> + use<'a> {
    let read = move |e: std::io::Error| unread.set(unread.get() || e.kind() != std::io::ErrorKind::NotFound);
    let entries = fs::read_dir(dir).map_err(read).ok();
    entries
        .into_iter()
        .flatten()
        .enumerate()
        .map_while(move |(n, entry)| {
            unread.set(unread.get() || n >= most);
            (n < most).then_some(entry)
        })
        .filter_map(move |entry| entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind))).map_err(read).ok())
}

/// [`listing`] of `dir`, which is `root` or in it, when it is a folder of its own ([`kind_within`]). A
/// link in its place counts as unread: what was in the folder may be back in a moment.
pub(crate) fn listing_within<'a>(
    root: &Path,
    dir: &Path,
    most: usize,
    unread: &'a Cell<bool>,
) -> impl Iterator<Item = (fs::DirEntry, fs::FileType)> + use<'a> {
    let kind = kind_within(root, dir);
    unread.set(unread.get() || !matches!(&kind, Ok(kind) if !kind.is_some_and(|kind| kind.is_symlink())));
    let is_folder = matches!(kind, Ok(Some(kind)) if kind.is_dir());
    is_folder.then(|| listing(dir, most, unread)).into_iter().flatten()
}

/// Whether the folder `dir`, which is `root` or in it, is there: an error when that can't be told, or when
/// it or a step on the way to it isn't a folder of its own ([`kind_within`]).
pub(crate) fn folder_within(root: &Path, dir: &Path) -> std::io::Result<bool> {
    match kind_within(root, dir)? {
        Some(kind) if !kind.is_dir() => Err(std::io::Error::other("a link or a file is in a folder's place")),
        kind => Ok(kind.is_some()),
    }
}

/// Where a job that removes things of the mailbox at `path` is at work: beside its `file`, and in `root`, one of its
/// folders there.
///
/// **What holds here:** nothing of a mailbox is removed, and no folder of its looked through for what is to go, but by
/// this. The place is asked again right before each of them ([`Ground::holds`]), and once it isn't the one the job began
/// at, or that can't be told, the job does nothing more: another mailbox may have that name by now, and what the job
/// knows is of the first. That leaves the instant between the look and the removal, which a system that removes by name
/// doesn't close.
pub(crate) struct Ground {
    path: PathBuf,
    file: PathBuf,
    root: PathBuf,
    /// Which folders the mailbox file is in, and `root` is, where that can be told.
    folders: [Option<FolderId>; 2],
    same: Cell<bool>,
}

impl Ground {
    /// `file` is what [`standing`] or [`place_of`] just said of `path`.
    pub(crate) fn of(path: &Path, file: &Path, root: &Path) -> Ground {
        Ground {
            path: path.to_path_buf(),
            file: file.to_path_buf(),
            root: root.to_path_buf(),
            folders: Ground::now(file, root),
            same: Cell::new(true),
        }
    }

    fn now(file: &Path, root: &Path) -> [Option<FolderId>; 2] {
        [folder_id(folder_of(file)), folder_id(root)]
    }

    /// Whether the place is still the one it was, asked now; once it isn't, it never is again.
    pub(crate) fn holds(&self) -> bool {
        #[cfg(test)]
        about_to_ask(&self.file);
        self.same
            .set(self.same.get() && Ground::now(&self.file, &self.root) == self.folders && place_of(&self.path).is_ok_and(|now| now == self.file));
        self.same.get()
    }

    /// Remove `file`, beside the mailbox file, in `root` or in a folder in that: a plain file, and only while every step
    /// on the way to it from `root` is a folder of its own. Whether it went.
    pub(crate) fn remove(&self, file: &Path) -> bool {
        let top = if file.starts_with(&self.root) { &self.root } else { file };
        let is_ours = top != file || folder_of(file) == folder_of(&self.file);
        is_ours && matches!(kind_within(top, file), Ok(Some(kind)) if kind.is_file()) && self.holds() && fs::remove_file(file).is_ok()
    }

    /// Where `beside`, a name beside the file, is now that the place isn't the same: in the folder that was there, when
    /// that is found ([`found_again`]).
    pub(crate) fn moved(&self, beside: &Path) -> Option<PathBuf> {
        let file = found_again(&self.file, self.folders[0], None, &mut None, MAX_ENTRIES).ok().flatten()?;
        Some(file.with_file_name(beside.file_name()?))
    }

    /// [`listing_within`] `root`, of `dir`: nothing once the place isn't the same.
    pub(crate) fn listing<'a>(
        &self,
        dir: &Path,
        most: usize,
        unread: &'a Cell<bool>,
    ) -> impl Iterator<Item = (fs::DirEntry, fs::FileType)> + use<'a> {
        let holds = self.holds();
        unread.set(unread.get() || !holds);
        holds.then(|| listing_within(&self.root, dir, most, unread)).into_iter().flatten()
    }
}

/// For a test: what is done each time the place of the mailbox file `.0` is about to be asked by a [`Ground`]. (By the
/// file, not the thread: documents go on a thread of their own.)
#[cfg(test)]
type Asking = Mutex<Vec<(PathBuf, Box<dyn FnMut() + Send>)>>;
#[cfg(test)]
pub(crate) static ASKING: Asking = Mutex::new(Vec::new());

#[cfg(test)]
fn about_to_ask(file: &Path) {
    let mut all = lock(&ASKING);
    if let Some((_, each)) = all.iter_mut().find(|(of, _)| of == file) {
        each();
    }
}

/// Make sure `dir` is a folder of its own. Anything else by that name (a link to somewhere else, a
/// file) is removed first, without being followed: content goes into this folder or nowhere.
fn own_dir(dir: &Path) -> std::io::Result<()> {
    let is_dir = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir());
    // Looked at once: between two looks another thread saving into the same folder can make it,
    // and taking that for "something else by that name" would remove the folder under its feet.
    match fs::symlink_metadata(dir) {
        Ok(m) if m.file_type().is_dir() => return Ok(()),
        Ok(_) => {
            let _ = fs::remove_file(dir).or_else(|_| fs::remove_dir(dir));
        }
        Err(_) => {}
    }
    match make_dir(dir) {
        // Another thread writing into the same folder got there first.
        Err(_) if is_dir(dir) => Ok(()),
        made => made,
    }
}

/// [`own_dir`] for `sub`, a folder in the content folder `dir`. While `dir` itself isn't a folder of its
/// own, nothing in it is removed to make room.
fn own_sub(dir: &Path, sub: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(sub).is_ok_and(|m| !m.is_dir()) {
        folder_within(dir, dir)?;
    }
    own_dir(sub)
}

/// What the content `hash` is called on disk under `dir`: that, or in an encrypted mailbox's folder
/// a name only its key makes of it. `None`: the folder is sealed and its key isn't here.
fn disk_name(dir: &Path, hash: &Digest) -> Option<Digest> {
    Some(match seal::of_dir(dir).ok()? {
        None => *hash,
        Some(vault) => Digest(vault.name(seal::Role::Content, &hash.0)),
    })
}

/// Where the content named `hash` lives under `dir`.
fn blob_path(dir: &Path, hash: &Digest) -> Option<(PathBuf, PathBuf)> {
    named_path(dir, &disk_name(dir, hash)?)
}

/// Where the content file called `name` is under `dir`.
fn named_path(dir: &Path, name: &Digest) -> Option<(PathBuf, PathBuf)> {
    let name = name.hex();
    let sub = dir.join(name.get(..2)?);
    let file = sub.join(&name);
    Some((sub, file))
}

/// Make sure the content `r` is on disk under `dir`, and safe from a sweep for a while. Returns
/// whether it had to be written. A file of the right length that is already there is this
/// content (nothing else is ever written under its name): only its time is renewed.
fn put(dir: &Path, r: &Ref, bytes: &[u8]) -> std::io::Result<bool> {
    put_over(dir, r, bytes, false)
}

/// Whether `file`, in the folder of two digits `sub`, is content of ours of `len` bytes, as far as a look at it says:
/// a plain file, in a folder of its own. (Through a link in that folder's place it is somebody else's, and isn't
/// read.)
fn is_content(sub: &Path, file: &Path, len: u64) -> bool {
    fs::symlink_metadata(sub).is_ok_and(|m| m.file_type().is_dir())
        && fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_file() && m.len() == len)
}

/// [`put`]; `doubted`: the file was found missing or damaged before, so one that is there is this
/// content only when it reads as it, and is written over otherwise.
fn put_over(dir: &Path, r: &Ref, bytes: &[u8], doubted: bool) -> std::io::Result<bool> {
    let vault = seal::of_dir(dir)?;
    let (sub, file) = blob_path(dir, &r.hash).ok_or_else(|| std::io::Error::other("no name"))?;
    let stored = stored_len(vault.as_deref(), r.len);
    let there = |file: &Path| is_content(&sub, file, stored) && (!doubted || get_loose(dir, r).is_some());
    if there(&file) {
        let renewed = open_own(&file, |o| o.write(true)).and_then(|f| f.set_modified(SystemTime::now()));
        if renewed.is_ok() {
            return Ok(false);
        }
    }
    let sealed;
    let bytes = match &vault {
        None => bytes,
        Some(vault) => {
            sealed = vault.seal(seal::Role::Content, &vault.name(seal::Role::Content, &r.hash.0), bytes)?;
            sealed.as_slice()
        }
    };
    // A folder that went missing between making it and writing into it (a sweep, a tidy-up tool)
    // is made again, once. On Windows a virus scanner looking at a file just written (Bitdefender,
    // Defender) can refuse it for a few seconds: tried again for up to about 3.5 s (#1311).
    let mut last = None;
    let mut missing = 0;
    for attempt in 1..=8u64 {
        own_sub(dir, &sub)?;
        match write_atomic(&file, bytes) {
            Ok(()) => return Ok(true),
            // Somebody else saving the same content at the same moment is no failure.
            Err(_) if there(&file) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && missing < 1 => {
                missing += 1;
                last = Some(e);
            }
            // (A folder in its place is no scanner: that is not waited for.)
            Err(e) if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied && attempt < 8 && !file.is_dir() => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(100 * attempt));
            }
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("the content folder keeps going away")))
}

/// Write `bytes`, whose SHA-256 is `hash`, into the content folder of the mailbox file at `path`
/// ahead of a save, and give the name to keep them by (#815: a .pst import puts each attachment
/// here as its batch is read, rather than holding it in memory until the save). Content already
/// there is not written again, and its time is renewed. The file is protected from every sweep
/// until a saved mailbox file names it ([`protect`], done here), or the program ends.
pub fn stash(path: &Path, hash: &Digest, bytes: &[u8]) -> Result<ContentRef, String> {
    let r = Ref { hash: *hash, len: bytes.len() as u64 };
    while_form_stays(|| {
        let (file, _) = kept_at(path)?;
        stash_in(path, &blob_dir(&file), &r, bytes)
    })
}

/// The content folder `dir`, made when it isn't there, for [`stash`] to write into.
fn make_blob_dir(dir: &Path) -> Result<(), String> {
    // A content folder that is a link is never written through.
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(format!("{}: the content folder is a link", dir.display()));
    }
    // The folder beside the mailbox file, and no more: nothing is written where there is no place.
    if let Err(e) = make_dir(dir)
        && !dir.is_dir()
    {
        return Err(format!("{}: {e}", dir.display()));
    }
    Ok(())
}

fn stash_in(path: &Path, dir: &Path, r: &Ref, bytes: &[u8]) -> Result<ContentRef, String> {
    make_blob_dir(dir)?;
    // (Even for content that is there: its time is renewed, and its presence is looked at.)
    protect(path, &r.hash);
    put(dir, r, bytes).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(r.to_model())
}

/// Keep the content `hash` of the mailbox file at `path` from every sweep until a mailbox file
/// that names it is saved there, or the program ends: it was written ahead of a message that
/// names it, and the message may be replaced, changed or let go of before the save, which no
/// handle to the message could outlast.
pub fn protect(path: &Path, hash: &Digest) {
    lock(&shared(path).ahead).insert(*hash, next_seq());
}

/// [`protect`], for every content `m` keeps on disk (named on it, not in memory): a message no
/// saved file names yet, which may be replaced or changed before the save that names it.
pub fn protect_kept(path: &Path, m: &Message) {
    for r in &kept_refs(m) {
        protect_ref(path, r);
    }
}

/// Every content `m` keeps on disk.
fn kept_refs(m: &Message) -> Vec<ContentRef> {
    if !names_kept(m) {
        return Vec::new();
    }
    let mut refs: Vec<ContentRef> = Vec::new();
    if let Some(k) = m.kept.as_deref() {
        refs.extend(k.text.iter().chain(&k.html).chain(&k.hidden).copied());
    }
    refs.extend(m.attachments.iter().filter_map(|a| a.kept));
    refs.extend(m.original.as_ref().and_then(|o| o.kept));
    refs.extend(m.header_block.kept);
    refs
}

/// [`protect`], for the content a message names by its [`ContentRef`].
pub fn protect_ref(path: &Path, r: &ContentRef) {
    protect(path, &Digest(r.sha256));
}

/// Copy (or link, where the disk allows) the content files that `mailbox` keeps outside memory
/// from beside the mailbox file `from` to beside `to`, so that a save to `to` names them without
/// reading any of them into memory (Save As of a large mailbox). Each file is looked at once.
///
/// What can't be read is missing from the copy, and the rest goes on; what can't be written stops it. All of it is on
/// the disk when this returns: whoever names it comes after.
pub fn copy_content(from: &Path, to: &Path, mailbox: &Mailbox) -> Result<usize, String> {
    while_form_stays(|| copy_content_now(from, to, mailbox))
}

/// The content that messages of `mailbox` keep outside memory, but for their header blocks ([`blocks_on_disk`]).
fn kept_on_disk(mailbox: &Mailbox) -> HashSet<Ref> {
    let mut wanted: HashSet<Ref> = HashSet::new();
    for m in mailbox.messages.values() {
        if let Some(k) = m.kept.as_deref() {
            wanted.extend(k.text.iter().chain(&k.html).chain(&k.hidden).map(Ref::from_model));
        }
        wanted.extend(m.attachments.iter().filter(|a| a.data.is_empty()).filter_map(|a| a.kept.as_ref()).map(Ref::from_model));
        wanted.extend(m.original.as_ref().filter(|o| o.data.is_empty()).and_then(|o| o.kept.as_ref()).map(Ref::from_model));
    }
    wanted
}

/// The header blocks that messages of `mailbox` keep outside memory.
fn blocks_on_disk(mailbox: &Mailbox) -> HashSet<Ref> {
    mailbox.messages.values().filter(|m| m.header_block.data.is_empty()).filter_map(|m| m.header_block.kept.as_ref()).map(Ref::from_model).collect()
}

/// How many files a copy has open at once, written and not yet on the disk.
const COPIED_AT_ONCE: usize = 64;

fn copy_content_now(from: &Path, to: &Path, mailbox: &Mailbox) -> Result<usize, String> {
    let (from, sealed) = (resolve(from), own_vault(from)?);
    let (to, sealed_there) = kept_at(to)?;
    // (Sealed with the same key, or neither sealed: the files are the same there as here.)
    let same = sealed.as_ref().map(|v| v.id()) == sealed_there.as_ref().map(|v| v.id());
    let (src, dst) = (blob_dir(&from), blob_dir(&to));
    if src == dst {
        return Ok(0);
    }
    let (wanted, blocks) = (kept_on_disk(mailbox), blocks_on_disk(mailbox));
    if wanted.is_empty() && blocks.is_empty() {
        return Ok(0);
    }
    if let Err(e) = make_dir(&dst)
        && !dst.is_dir()
    {
        return Err(format!("{}: {e}", dst.display()));
    }
    let mut copied = 0usize;
    let folders = Folders::new();
    // The header blocks, into one pack (#1376): one flush for all of them.
    let mut writer = pack::Writer::appending(&dst);
    let headers = |e: std::io::Error| format!("{}: the header lines couldn't be written ({e})", dst.display());
    for r in &blocks {
        match get(&src, r, &folders) {
            Some(bytes) => copied += usize::from(writer.place(r, Some(&bytes)).map_err(headers)?.is_some()),
            None => log::warn!("{}: header lines of a message couldn't be read, and are missing from the copy", src.display()),
        }
    }
    writer.sync().map_err(headers)?;
    let _ = writer.done();
    // (Written, then flushed: `COPIED_AT_ONCE` at a time.)
    let (mut waiting, mut touched) = (Vec::new(), BTreeSet::new());
    for r in wanted {
        let (Some((from_sub, from_file)), Some((sub, to_file))) = (blob_path(&src, &r.hash), blob_path(&dst, &r.hash)) else { continue };
        if is_content(&sub, &to_file, stored_len(sealed_there.as_deref(), r.len)) {
            continue;
        }
        let missing = |why: &dyn std::fmt::Display| log::warn!("{}: it couldn't be read, and is missing from the copy ({why})", from_file.display());
        if !same {
            match get_in(&src, &r, &folders) {
                Some(bytes) => copied += usize::from(put(&dst, &r, &bytes).map_err(|e| format!("{}: {e}", dst.display()))?),
                None => missing(&"missing or damaged"),
            }
            continue;
        }
        // Only a plain file of the right length is content of ours; a link is never followed.
        let stored = stored_len(sealed.as_deref(), r.len);
        if !is_content(&from_sub, &from_file, stored) {
            missing(&"missing or damaged");
            continue;
        }
        own_sub(&dst, &sub).map_err(|e| format!("{}: {e}", if folder_within(&dst, &dst).is_err() { &dst } else { &sub }.display()))?;
        if second_name(&from_file, &to_file).is_err() {
            let input = match open_own(&from_file, |o| o.read(true)) {
                Ok(input) => input,
                Err(e) => {
                    missing(&e);
                    continue;
                }
            };
            let failed = |e: std::io::Error| format!("{}: {e}", to_file.display());
            let mut out = AtomicFile::create(&to_file).map_err(failed)?;
            if let Err(e) = copy_whole(input, stored, &mut out).map_err(failed)? {
                missing(&e);
                continue;
            }
            waiting.push(Mutex::new(Some(out)));
            if waiting.len() >= COPIED_AT_ONCE {
                put_in_place(&mut waiting)?;
            }
        }
        touched.insert(sub);
        copied += 1;
    }
    put_in_place(&mut waiting)?;
    // (The names in each folder, and the folders' own.)
    let touched: Vec<PathBuf> = touched.into_iter().map(|sub| sub.join("x")).chain([dst.join("x"), dst]).collect();
    fan_out(touched.len(), |i| touched.get(i).map(|file| sync_dir_of(file)));
    Ok(copied)
}

/// Copy `len` bytes of `from` to `to`. The error outside is one of writing, the one within of reading: fewer bytes, or
/// more, among them.
fn copy_whole(from: fs::File, len: u64, to: &mut impl std::io::Write) -> std::io::Result<std::io::Result<()>> {
    let (mut from, mut piece, mut done) = (from.take(len.saturating_add(1)), vec![0u8; 1 << 16], 0u64);
    loop {
        let n = match from.read(&mut piece) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Ok(Err(e)),
        };
        to.write_all(piece.get(..n).unwrap_or(&[]))?;
        done = done.saturating_add(n as u64);
    }
    Ok(if done == len { Ok(()) } else { Err(std::io::Error::other("its length changed")) })
}

/// Each of `files` flushed to the disk and given its name, on a few threads. (Their folders are flushed by the caller.)
fn put_in_place(files: &mut Vec<Mutex<Option<AtomicFile>>>) -> Result<(), String> {
    let done = fan_out(files.len(), |i| {
        let file = files.get(i).and_then(|file| lock(file).take());
        file.map_or(Ok(()), |file| {
            let name = file.path.clone();
            file.put_in_place().map_err(|e| format!("{}: {e}", name.display()))
        })
    });
    files.clear();
    done.into_iter().try_for_each(|one| one.unwrap_or_else(|| Err("the content couldn't be written".into())))
}

/// Whether there is nothing of a mailbox at `path` yet: no file, nor a link, wherever it leads, and no content
/// folder either (one without its file is of a mailbox file that is elsewhere for now). Asked before a run that
/// calls [`remove_unwritten`] when it fails, and of a name MailCraft picks by itself.
pub fn nothing_at(path: &Path) -> bool {
    is_gone(path) && !has_folder_beside(path)
}

/// Whether nothing is at `path`, not even a link that leads nowhere.
fn is_gone(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Take away what a run wrote ahead of a mailbox file that was never saved: the content folder
/// of `path`, when there is no mailbox file there (a failed or called-off import into a new
/// file). Only folders of two hex digits with files of our names in them go; anything else
/// stays, and so does everything when the mailbox file exists.
pub fn remove_unwritten(path: &Path) -> usize {
    // (Nor from another's folder.)
    let Some(file) = place_of(path).ok().filter(|file| fs::symlink_metadata(file).is_err()) else { return 0 };
    let dir = blob_dir(&file);
    // A link is somebody else's folder: it is never followed or removed.
    if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return 0;
    }
    let (ground, unread) = (Ground::of(path, &file, &dir), Cell::new(false));
    let mut removed = 0usize;
    for (sub, _) in ground.listing(&dir, MAX_ENTRIES, &unread).filter(|(_, kind)| kind.is_dir()) {
        let name = sub.file_name();
        let Some(folder) = name.to_str().filter(|n| n.len() == 2 && is_hex(n)) else { continue };
        for (entry, _) in ground.listing(&sub.path(), MAX_ENTRIES, &unread) {
            let name = entry.file_name();
            let ours = name.to_str().is_some_and(|n| {
                Digest::parse(n).is_some_and(|_| n.starts_with(folder))
                    || n.get(..64).is_some_and(|stem| Digest::parse(stem).is_some() && is_temp_of(n, stem))
            });
            if ours && ground.remove(&entry.path()) {
                removed += 1;
            }
        }
        if ground.holds() {
            let _ = fs::remove_dir(sub.path());
        }
    }
    // And the packs of header blocks (#1376).
    for (n, _) in pack::on_disk(&dir) {
        if pack::remove(&ground, &dir, n) {
            removed += 1;
        }
    }
    pack::forget(&dir);
    if ground.holds() {
        let _ = fs::remove_dir(&dir);
    }
    lock(&shared(path).ahead).clear();
    removed
}

#[cfg(test)]
pub(crate) fn end_session_for_test(path: &Path) {
    lock(&shared(path).ahead).clear();
}

/// Which of the 256 folders of two digits are folders of their own (not links to somewhere
/// else), each looked at once however many files are read from it; and whether the content
/// folder is whole ([`Folders::whole`]), looked at once too.
struct Folders([OnceLock<bool>; 256], OnceLock<bool>);

impl Folders {
    fn new() -> Folders {
        Folders(std::array::from_fn(|_| OnceLock::new()), OnceLock::new())
    }

    fn real(&self, sub: &Path) -> bool {
        let first = sub.file_name().and_then(|n| n.to_str()).and_then(|n| u8::from_str_radix(n, 16).ok()).unwrap_or(0);
        self.0.get(usize::from(first)).is_some_and(|seen| *seen.get_or_init(|| fs::symlink_metadata(sub).is_ok_and(|m| m.file_type().is_dir())))
    }

    /// Whether the content folder `dir` is there and whole, by a content file in it that reads
    /// ([`one_reads`], `sub` looked in first), or header lines in one of its packs
    /// ([`pack::one_reads`]: a folder made anew may hold nothing else yet): looked at once.
    fn whole(&self, dir: &Path, sub: &Path) -> bool {
        *self.1.get_or_init(|| one_reads(dir, sub) || pack::one_reads(dir))
    }
}

/// Open `file` for reading if it is a plain file; a link is never followed.
fn open_plain(file: &Path) -> Option<(fs::File, u64)> {
    let opened = open_own(file, |o| o.read(true)).ok()?;
    let len = opened.metadata().ok()?.len();
    Some((opened, len))
}

/// The content `r` from under `dir`, if it is there and is what its name says: a header block from
/// the pack it is known to be in (#1376), or a plain file (not a link, and in a folder that isn't
/// one either) of that length with that SHA-256.
fn get(dir: &Path, r: &Ref, folders: &Folders) -> Option<Vec<u8>> {
    if let Some(loc) = pack::find(dir, &r.hash) {
        if let Some(bytes) = pack::read_at(dir, loc, r) {
            return Some(bytes);
        }
        // A whole rewrite may have moved it to a fresh pack between the look and the read (and
        // removed the pack it was in): once more, where it is now.
        if let Some(again) = pack::find(dir, &r.hash).filter(|again| *again != loc)
            && let Some(bytes) = pack::read_at(dir, again, r)
        {
            return Some(bytes);
        }
    }
    get_in(dir, r, folders)
}

/// [`get`], from a content file of its own alone.
fn get_loose(dir: &Path, r: &Ref) -> Option<Vec<u8>> {
    get_in(dir, r, &Folders::new())
}

fn get_in(dir: &Path, r: &Ref, folders: &Folders) -> Option<Vec<u8>> {
    let (sub, file) = blob_path(dir, &r.hash)?;
    if r.len > MAX_BLOB || !folders.real(&sub) {
        return None;
    }
    let vault = seal::of_dir(dir).ok()?;
    let stored = stored_len(vault.as_deref(), r.len);
    let bytes = read_whole(&file, stored)?;
    let bytes = match vault {
        None => bytes,
        Some(vault) => vault.open(seal::Role::Content, &vault.name(seal::Role::Content, &r.hash.0), bytes)?,
    };
    (bytes.len() as u64 == r.len && Digest::of(&bytes) == r.hash).then_some(bytes)
}

/// The plain file `file`, if it is exactly `len` bytes long.
fn read_whole(file: &Path, expected: u64) -> Option<Vec<u8>> {
    let (file, on_disk) = open_plain(file)?;
    if on_disk != expected {
        return None;
    }
    let len = usize::try_from(expected).ok()?;
    let mut bytes = Vec::new();
    // Memory that isn't there is content that is unavailable, not a crash.
    bytes.try_reserve_exact(len.checked_add(1)?).ok()?;
    // Never more than was promised, however the file grows while it is read.
    file.take(expected.checked_add(1)?).read_to_end(&mut bytes).ok()?;
    (bytes.len() == len).then_some(bytes)
}

/// Do `work` for each of `0..n`, on a few threads when there is a lot of it: content files are
/// many and mostly small, and one after another the disk spends its time waiting. Results come
/// back by index; `None` where a thread gave up. A thread that can't start costs only speed.
fn fan_out<T: Send>(n: usize, work: impl Fn(usize) -> T + Sync) -> Vec<Option<T>> {
    let threads = std::thread::available_parallelism().map_or(1, |p| p.get()).min(MAX_THREADS).min(n / 8).max(1);
    let next = AtomicUsize::new(0);
    let run = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                return done;
            }
            done.push((i, work(i)));
        }
    };
    let mut out: Vec<Option<T>> = (0..n).map(|_| None).collect();
    std::thread::scope(|scope| {
        let others: Vec<_> =
            (1..threads).filter_map(|_| std::thread::Builder::new().name("mailbox content".into()).spawn_scoped(scope, run).ok()).collect();
        let mine = run();
        for (i, value) in others.into_iter().filter_map(|t| t.join().ok()).flatten().chain(mine) {
            if let Some(slot) = out.get_mut(i) {
                *slot = Some(value);
            }
        }
    });
    out
}

// ---- opening ----

/// A mailbox read from its file.
pub struct Opened {
    pub mailbox: Mailbox,
    /// The file keeps its content in a folder beside it (`false`: one self-contained file).
    pub split: bool,
    /// Bodies and attachments whose content file was found to be missing or damaged.
    pub unavailable: usize,
    /// Messages among them with a part surely gone, asked of their server again whole (#3100,
    /// `check_again::content_lost`).
    pub again: usize,
    /// Bodies and attachments brought into memory.
    pub loaded: usize,
    /// Bodies and attachments left on disk, to be loaded when something needs them
    /// (`Session::content`): every attachment, and the bodies of mail beyond the budget.
    pub deferred: usize,
    /// Bytes at the end of the file that aren't a finished save (a save a crash cut short, or
    /// damage), or of saves left out because a record of theirs is damaged. They are not read;
    /// the file is kept aside before it is next written.
    pub unfinished: u64,
    /// Finished saves left out: the first one with a damaged record, and every one after it
    /// (each is a change to the one before).
    pub lost_saves: u32,
    /// Items of the file's first save (the whole mailbox) that are damaged and were left out.
    /// Every folder's mark of how far its mail was fetched is then forgotten, so that the mail
    /// that is missing comes again from its server.
    pub lost_records: u32,
    /// How long the mailbox file is, in bytes.
    pub bytes: u64,
    /// How many things in the mailbox didn't fit together and were put right (`Mailbox::repair`).
    pub repaired: usize,
    /// The content files left on disk are still to be looked for ([`check_parts`]): bodies and
    /// attachments missing among them aren't in `unavailable` ([`open_for_window`]).
    pub unchecked: bool,
    /// Whether the file is as this installation last saved it ([`own`]). Otherwise what it has waiting
    /// isn't to be done by itself, and whoever opens it holds it ([`Opened::hold`]).
    pub word: own::Word,
}

impl Opened {
    /// Holds what the file opened at `path` has waiting, unless it is as this installation left it.
    pub fn hold(&mut self, path: &Path) -> crate::cmd::from_file::Came {
        if self.word == own::Word::Own {
            return Default::default();
        }
        let known = own::known(path, &self.word, &self.mailbox);
        crate::cmd::from_file::hold(&mut self.mailbox, known)
    }

    /// What the owner is to be told about the opening, when something of the file couldn't be
    /// read: for the host to show (a status line, the CLI's output), not only to log.
    pub fn notice(&self) -> Option<String> {
        let mut said = Vec::new();
        if self.lost_records > 0 {
            said.push(if self.lost_records == 1 {
                "1 item of the mailbox file (a message, contact, event or task) was damaged and left out".to_string()
            } else {
                format!("{} items of the mailbox file (messages, contacts, events or tasks) were damaged and left out", self.lost_records)
            });
            said.push("any mail missing because of it is fetched again from its server at the next Send/Receive".into());
        }
        if self.lost_saves > 0 {
            said.push(if self.lost_saves == 1 {
                "1 save of the mailbox file was damaged, or came after a damaged one, and was left out, so the changes it made are missing"
                    .to_string()
            } else {
                format!(
                    "{} saves of the mailbox file were damaged, or came after a damaged one, and were left out, so the changes they made are missing",
                    self.lost_saves
                )
            });
        } else if self.unfinished > 0 && self.lost_records == 0 {
            said.push(format!("{} bytes of the mailbox file aren't part of a finished save and were left out", self.unfinished));
        }
        if !said.is_empty() {
            said.push("the file as it was will be kept beside it the next time the mailbox is saved".into());
        }
        if self.unavailable > 0 {
            said.push(format!("{} bodies or attachments are missing from the mailbox's content folder, or damaged", self.unavailable));
        }
        if self.again > 0 {
            said.push(if self.again == 1 {
                "1 message is downloaded again from its server".to_string()
            } else {
                format!("{} messages are downloaded again from their server", self.again)
            });
        }
        (!said.is_empty()).then(|| {
            let mut text = said.join("; ");
            if let Some(first) = text.get(..1) {
                text = format!("{}{}.", first.to_uppercase(), text.get(1..).unwrap_or(""));
            }
            text
        })
    }
}

impl std::fmt::Debug for Opened {
    /// Without the mail itself.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Opened {{ messages: {}, split: {}, unavailable: {}, loaded: {}, deferred: {}, unfinished: {}, lost_saves: {}, lost_records: {}, bytes: {}, repaired: {} }}",
            self.mailbox.messages.len(),
            self.split,
            self.unavailable,
            self.loaded,
            self.deferred,
            self.unfinished,
            self.lost_saves,
            self.lost_records,
            self.bytes,
            self.repaired
        )
    }
}

/// Say what opening the file at `show` left out, where the owner reads warnings only for what is
/// wrong: content left on disk is the normal way, noted for anybody debugging.
fn report(show: &std::path::Display<'_>, dir: &Path, filled: &Filled) {
    if filled.missing > 0 {
        log::warn!("{show}: {} bodies or attachments are missing from {} or damaged", filled.missing, dir.display());
    }
    if filled.deferred > 0 {
        log::debug!("{show}: {} attachments and bodies are kept on disk and load when opened ({} loaded)", filled.deferred, filled.loaded);
    }
}

/// Whether the file starts like a JSON object (after a byte order mark and white space): what a
/// mailbox of the forms before the log of records is.
fn starts_like_json(file: &Path) -> Result<bool, String> {
    let mut f = crate::io::regular_file(file).map_err(|e| e.to_string())?;
    let mut head = [0u8; 64];
    let got = index::fill(&mut f, &mut head).map_err(|e| e.to_string())?;
    let head = head.get(..got).unwrap_or(&[]);
    let head = head.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(head);
    Ok(head.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{'))
}

/// Whether the file at `path` begins as a mailbox file in this form does. A file that begins as
/// one of a form a newer MailCraft writes is an error that says so.
fn is_index(file: &Path) -> Result<bool, String> {
    let mut head = [0u8; 16];
    // (Without waiting, and only a regular file: a pipe put where a mailbox was named can't hold
    // the window, `io::regular_file`; so for every open of the file here.)
    let mut f = crate::io::regular_file(file).map_err(|e| e.to_string())?;
    let got = index::fill(&mut f, &mut head).map_err(|e| e.to_string())?;
    let head = head.get(..got).unwrap_or(&[]);
    if head == crate::io::INDEX_MAGIC || head == crate::io::SEALED_MAGIC {
        return Ok(true);
    }
    if index::is_ours(head) {
        return Err(crate::io::NEWER.into());
    }
    Ok(false)
}

/// Open the mailbox file at `path`, in any of its forms. Whatever the file and its content
/// folder hold, the result is consistent (`Mailbox::repair`). Each open logs one line of how long
/// it took and how much it read ([`open_line`]).
pub fn open(path: &Path) -> Result<Opened, String> {
    open_with(path, &OpenProgress::default())
}

/// [`open`], only to look at what is in the file: the mailbox that is open here, should it be the one at
/// `path`, stays where it is ([`standing`]).
pub(crate) fn open_to_look(path: &Path) -> Result<Opened, String> {
    let shared = shared(path);
    let mut st = lock(&shared.state);
    // (What is known of the open mailbox's file isn't of another at its name.)
    let mut other = State::default();
    let st = if is_elsewhere(path) { &mut other } else { &mut *st };
    open_locked(st, path, &there_now(path), &OpenProgress::default(), Launch::default()).map(|(opened, _)| opened)
}

/// [`open`], counting the bytes read in `progress` (the file's length is its total), and stopping
/// with an error once `progress` is cancelled.
pub fn open_with(path: &Path, progress: &OpenProgress) -> Result<Opened, String> {
    open_as(path, progress, Launch::default())
}

/// [`open_with`], for a window that shows the mailbox as soon as it is open (#519): the bodies of
/// the newest [`OPENING_ROWS`] messages of the Inbox alone are brought into memory (the rest
/// load when they are wanted, as bodies beyond the budget always have), and the content files
/// left on disk are looked for afterwards, by [`check_parts`] ([`Opened::unchecked`]).
///
/// A file in an older format (HS) is written in this one at once, the old one kept beside it
/// (`store_before`): its header blocks were put beside it as it was read, and a window that is
/// opened and closed without a change would otherwise put them there again at every opening.
///
/// Nobody asks whose word the file is: for one known to be the owner's ([`open_first`]).
pub fn open_for_window(path: &Path, progress: &OpenProgress) -> Result<Opened, String> {
    open_held(path, progress, |_| {})
}

/// [`open_for_window`], for the mailbox a window starts with: what a file this installation didn't
/// write last has waiting is held ([`Opened::hold`]) before anything is written; and the file is
/// written at once, so that its owner is asked about it once. `updated`: it is the installation's
/// own, which a version that noted nothing wrote last ([`own::first_start`]).
pub fn open_first(path: &Path, progress: &OpenProgress, updated: bool) -> Result<Opened, String> {
    open_held(path, progress, |opened| {
        // (Also an earlier state of it is, where a note says so.)
        if updated && opened.word == own::Word::Other {
            crate::cmd::from_file::hold(&mut opened.mailbox, crate::cmd::from_file::Known::UPDATED);
        } else {
            opened.hold(path);
        }
    })
}

fn open_held(path: &Path, progress: &OpenProgress, hold: impl FnOnce(&mut Opened)) -> Result<Opened, String> {
    // (One that can't be read now doesn't open either.)
    let old = matches!(crate::store_before::format_on_disk(path), Ok(Some(f)) if f < INDEX_VERSION);
    let mut opened = open_as(path, progress, Launch { checks_later: true, rows: Some(OPENING_ROWS) })?;
    hold(&mut opened);
    // (One with damage in it is written when something changes, as ever.)
    let whole = opened.unfinished == 0 && opened.lost_saves == 0 && opened.lost_records == 0;
    if (old || (own::kept() && opened.word != own::Word::Own && whole))
        && let Err(e) = save_anew(path, &opened.mailbox)
    {
        log::warn!("{}: couldn't be written by this version yet ({e}); it opens as it is", path.display());
    }
    // (What a change of its encryption, cut short, left beside it is told, and stays.)
    convert::look_beside(path);
    Ok(opened)
}

/// [`save`], though the file says all of `mailbox` already: that it is this installation's word is
/// noted then ([`own`]).
fn save_anew(path: &Path, mailbox: &Mailbox) -> Result<Saved, String> {
    lock(&shared(path).state).loaded = None;
    save(path, mailbox)
}

/// How a mailbox file is opened: as it always was ([`Launch::default`]), or for a window that
/// shows it at once ([`open_for_window`]).
#[derive(Clone, Copy, Debug, Default)]
struct Launch {
    /// The content left on disk is looked for afterwards ([`check_parts`]), not while opening.
    checks_later: bool,
    /// Bodies are brought into memory only for this many of the Inbox's newest messages (within
    /// the budget); `None`: for the newest mail of the whole mailbox, as far as the budget goes.
    rows: Option<usize>,
}

/// The Inbox's newest messages whose bodies a window brings in as it opens a mailbox: more than
/// a window's list shows at once.
pub const OPENING_ROWS: usize = 200;

fn open_as(path: &Path, progress: &OpenProgress, launch: Launch) -> Result<Opened, String> {
    let started = Instant::now();
    let (opened, read_now) = open_file(path, progress, launch)?;
    // (What was read ahead was logged when it was read.)
    if read_now {
        let line = open_line(started.elapsed(), opened.bytes, counts(&opened.mailbox), opened.repaired);
        log::info!("{line}");
    }
    Ok(opened)
}

/// What an open is logged as: how long it took, how many bytes the file has, how many messages
/// and folders came of it and whether anything was put right. Counts only: nothing of
/// the mail, its people, its folders' names or where the file is.
/// It takes numbers alone, worked out by the caller, so that nothing of the mailbox can reach it.
fn open_line(took: Duration, bytes: u64, [m, f]: [usize; 2], fixes: usize) -> String {
    let fixed = if fixes == 0 { "not repaired".to_string() } else { format!("repaired ({fixes} fixes)") };
    format!("opened a mailbox in {:.2} s: {bytes} bytes, {m} messages, {f} folders, {fixed}", took.as_secs_f64())
}

/// How many messages and folders `mailbox` has, for [`open_line`]. (Not its accounts: code
/// scanning takes anything of an account for a secret, a count too.)
fn counts(mailbox: &Mailbox) -> [usize; 2] {
    [mailbox.messages.len(), mailbox.folders.len()]
}

/// Read the mailbox file at `path` ahead of its being opened (File › Open in the window, #519):
/// the next [`open`] of the same file takes what was read, unless the file has changed since. A
/// cancelled `progress` keeps nothing; nor does [`forget_ahead`].
pub fn open_ahead(path: &Path, progress: &OpenProgress) -> Result<(), String> {
    let show = path.display();
    if crate::io::Format::from_extension(&path.to_string_lossy()).is_some_and(|f| f != crate::io::Format::Mailbox) {
        return Err(format!("{show} isn't a mailbox; bring it in with File › Import"));
    }
    // Read and kept under one lock: a save of the file waits until what was read is kept, and
    // then drops it, so nothing read before a save is taken after it.
    let shared = shared(path);
    let mut st = lock(&shared.state);
    let started = Instant::now();
    let (opened, read_now) = open_locked(&mut st, path, &resolve_now(path), progress, Launch::default())?;
    if read_now {
        let line = open_line(started.elapsed(), opened.bytes, counts(&opened.mailbox), opened.repaired);
        log::info!("{line}");
    }
    #[cfg(test)]
    read_ahead_hook(path);
    // (Under the lock that `forget_ahead` tries after cancelling: one or the other drops it.)
    if progress.cancelled() {
        return Err(CANCELLED.into());
    }
    let Some(stamp) = st.stamp.as_ref().map(|s| Stamp { len: s.len, modified: s.modified, sum: Sum::None }) else {
        return Ok(());
    };
    st.ahead = Some((Box::new(opened), stamp));
    Ok(())
}

/// For a test: run once when [`open_ahead`] of `path` has read the file and is about to keep it.
#[cfg(test)]
type AheadHook = Mutex<Option<(PathBuf, Box<dyn FnOnce() + Send>)>>;
#[cfg(test)]
static READ_AHEAD_HOOK: AheadHook = Mutex::new(None);

#[cfg(test)]
fn read_ahead_hook(path: &Path) {
    let hook = {
        let mut held = lock(&READ_AHEAD_HOOK);
        if held.as_ref().is_some_and(|(p, _)| p == path) { held.take() } else { None }
    };
    if let Some((_, run)) = hook {
        run();
    }
}

/// Let go of what [`open_ahead`] read of the file at `path`, if it is still kept. Never waits:
/// while the file is still being read (its lock is held), the reading drops what it read itself
/// once its progress is cancelled, which the caller has done first.
pub fn forget_ahead(path: &Path) {
    let shared = shared(path);
    // ponytail: a save holding the lock at this moment leaves a finished read kept; that save
    // drops it anyway, and an open of a changed file reads it again.
    let ahead = match shared.state.try_lock() {
        Ok(mut st) => st.ahead.take(),
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner().ahead.take(),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    drop(ahead);
}

/// Why an open stopped when it was cancelled.
const CANCELLED: &str = "opening the mailbox was cancelled";

/// A reader that counts what it reads in an [`OpenProgress`], and stops once it is cancelled.
struct Counted<'a, R> {
    inner: R,
    progress: &'a OpenProgress,
}

impl<R: std::io::Read> std::io::Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.progress.cancelled() {
            return Err(std::io::Error::other(CANCELLED));
        }
        let n = self.inner.read(buf)?;
        self.progress.add_read(n as u64);
        Ok(n)
    }
}

/// [`open_with`], without the line in the log; and whether the file was read now (not ahead).
fn open_file(path: &Path, progress: &OpenProgress, launch: Launch) -> Result<(Opened, bool), String> {
    let shared = shared(path);
    let mut st = lock(&shared.state);
    let file = there_now(path);
    let place = Place::now(path, &file, true);
    let opened = open_locked(&mut st, path, &file, progress, launch)?;
    #[cfg(test)]
    if let Some(hook) = BEFORE_OPENED.take() {
        hook();
    }
    // (What is beside a link is brought to a mailbox, not to whatever file it leads to.)
    if resolve_now(path) != path {
        crate::dav_raw::bring(path, &file, vault_of(&file)?.as_deref());
    }
    // (Only now: a mailbox open here stays where it is when what is at its path doesn't open.)
    is_at(path, place);
    Ok(opened)
}

/// [`open_file`], its file's lock held (`st`).
fn open_locked(st: &mut State, path: &Path, file: &Path, progress: &OpenProgress, launch: Launch) -> Result<(Opened, bool), String> {
    let show = path.display();
    let len = crate::io::regular_file(file).and_then(|f| f.metadata().map_err(crate::io::ReadError::Io)).map_err(|e| format!("{show}: {e}"))?.len();
    // How the file there now is kept, whatever was here before: an encrypted one whose key isn't
    // here is not opened, and nothing known or on disk changes.
    if header_of(file).map_err(|e| format!("{show}: {e}"))?.is_some_and(|head| head.is_none()) {
        // (Not one that somebody put where an encrypted one was, before its owner says so.)
        if convert::in_sealed_place(file) {
            return Err(convert::PLAIN_HERE.into());
        }
        seal::set_file(file, None);
    }
    let vault = vault_of(file).map_err(|e| format!("{show}: {e}"))?;
    // Read ahead, and the file is still what was read then: that is the mailbox.
    if let Some((ahead, stamp)) = st.ahead.take()
        && stamp.still(file)
        && st.stamp.as_ref().is_some_and(|s| s.still(file))
    {
        progress.set_total(len);
        progress.add_read(len);
        return Ok((*ahead, false));
    }
    progress.set_total(len);
    // Whatever was known about this file was about another state of it.
    // (Except what is still in memory from before, which an Undo step may bring back.)
    let (pins, named_before) = (std::mem::take(&mut st.pins), std::mem::take(&mut st.named_before));
    *st = State { newest: st.newest, swept: st.swept, pins, named_before, ..State::default() };
    st.kept_as = Some(vault.map(|v| v.id()));
    if is_index(file).map_err(|e| format!("{show}: {e}"))? {
        let opened = open_index(st, file, len, progress, launch).map_err(|e| format!("{show}: {e}"))?;
        if progress.cancelled() {
            return Err(CANCELLED.into());
        }
        return Ok((opened, true));
    }
    // (The forms before this one name no pack of header blocks.)
    pack::forget(&blob_dir(file));
    // Only a file that starts like JSON is a mailbox of the forms before this one: anything else
    // (zeros left by a write the system cut short, another program's file) is not "too large".
    if !starts_like_json(file).map_err(|e| format!("{show}: {e}"))? {
        return Err(format!("{show} isn't a MailCraft mailbox (it doesn't start like one; it may be damaged, and it is left as it is)"));
    }
    // A file that would not fit in memory whole (or is more than is read whole) is read as a
    // stream, its content going to the content folder as it is read (#649).
    if (len > MAX_MAILBOX_JSON || json_needs_too_much_memory(len, available_memory()) || forced_stream())
        && let Some(opened) = stream::open(st, file, len, progress).map_err(|e| e.to_string())?
    {
        return Ok((opened, true));
    }
    if len > MAX_MAILBOX_JSON {
        return Err(format!("{show} is larger than {} MB", MAX_MAILBOX_JSON >> 20));
    }
    // Parsing allocates every string again: about twice the file is in memory at the peak, so a
    // file that is too large a share of the machine's memory is refused here, not by an abort.
    let available = available_memory();
    if json_needs_too_much_memory(len, available) {
        return Err(if available.is_some() {
            format!("{show} is too large for this computer's memory ({} MB)", len >> 20)
        } else {
            format!(
                "{show} is {} MB, more than MailCraft opens as one file on a computer whose free memory it can't measure ({} MB)",
                len >> 20,
                UNMEASURED_JSON_MAX >> 20
            )
        });
    }
    // (Read as `io::read_regular_file` does, its bytes counted; the room asked for first, so that
    // a machine without it says so instead of stopping.)
    let f = crate::io::regular_file(file).map_err(|e| format!("{show}: {e}"))?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(usize::try_from(len).map_err(|_| format!("{show} is too large for this computer's memory"))?)
        .map_err(|_| format!("{show} is too large for this computer's memory ({} MB)", len >> 20))?;
    Counted { inner: f.take(MAX_MAILBOX_JSON.saturating_add(1)), progress }.read_to_end(&mut bytes).map_err(|e| format!("{show}: {e}"))?;
    if u64::try_from(bytes.len()).map_or(true, |n| n > MAX_MAILBOX_JSON) {
        return Err(format!("{show} is larger than {} MB", MAX_MAILBOX_JSON >> 20));
    }
    // (What parsing builds is charged while it is built, every list element at any depth: a file
    // that would cost more memory than it may is refused before it does, `load_limit`.)
    let budget = open_budget();
    let mut mailbox: Mailbox = load_limit::read_json(&bytes, &budget).map_err(|e| refused(&show, "this isn't a MailCraft mailbox", &e, &budget))?;
    let version = mailbox.version;
    let (split, filled) = match version {
        0 | 1 => (false, Filled::default()),
        SPLIT_VERSION => {
            let head: Head = load_limit::read_json(&bytes, &budget).map_err(|e| refused(&show, "this mailbox file is damaged", &e, &budget))?;
            (true, fill(st, &blob_dir(file), &mut mailbox, head, None, Launch::default()))
        }
        newer => return Err(format!("{show}: this mailbox was written by a newer MailCraft (format {newer})")),
    };
    // In memory a mailbox is whole, whichever form it came from.
    mailbox.version = 1;
    let fixed = mailbox.repair();
    for line in &fixed {
        log::warn!("mailbox repaired: {line}");
    }
    report(&show, &blob_dir(file), &filled);
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    sum.update(&bytes);
    st.stamp = Stamp::of(file, bytes.len() as u64, Some(sum));
    st.loaded = loaded_unless_retired(&mailbox);
    st.legacy = Some(version.max(1));
    let opened = Opened {
        mailbox,
        split,
        unavailable: filled.missing,
        again: filled.again,
        loaded: filled.loaded,
        deferred: filled.deferred,
        unfinished: 0,
        lost_saves: 0,
        lost_records: 0,
        bytes: len,
        repaired: fixed.len(),
        unchecked: false,
        // (An earlier version's form, or a copy made to be carried.)
        word: own::Word::Other,
    };
    Ok((opened, true))
}

/// One item of a mailbox file in this form, read.
enum Parsed {
    Message(Arc<Message>, Option<Box<WireParts>>),
    Contact(Arc<Contact>),
    Event(Arc<Event>),
    Task(Arc<Task>),
}

/// One item of the file read, what parsing it builds charged to `budget` (the one the whole file
/// is read within). (Not counted as an item: a file in this form has always held as many as
/// `MAX_RECORDS`, and every item is charged what it costs in memory.)
fn parse_item(key: &Key, item: &index::Item, budget: &Arc<Budget>) -> Result<(Parsed, Fp), String> {
    let damaged = |e: serde_json::Error| {
        if let Some(why) = budget.spent() { why.to_string() } else { format!("this mailbox file is damaged (item {} of {:?}: {e})", key.1, key.0) }
    };
    let fp = item.fp;
    let parsed = match key.0 {
        Coll::Message => {
            let mut m: Message = load_limit::read_json(item.json(), budget).map_err(damaged)?;
            // What nothing reads by name goes to the message's block (`mailcraft_model::headers`).
            m.split_headers();
            let refs = item.refs();
            let wire = if refs.is_empty() { None } else { Some(Box::new(load_limit::read_json::<WireParts>(refs, budget).map_err(damaged)?)) };
            Parsed::Message(Arc::new(m), wire)
        }
        Coll::Contact => Parsed::Contact(Arc::new(load_limit::read_json(item.json(), budget).map_err(damaged)?)),
        Coll::Event => Parsed::Event(Arc::new(load_limit::read_json(item.json(), budget).map_err(damaged)?)),
        Coll::Task => Parsed::Task(Arc::new(load_limit::read_json(item.json(), budget).map_err(damaged)?)),
    };
    Ok((parsed, fp))
}

/// A message read from a file in a format before [`INDEX_VERSION`] (HS): its header block, when
/// it is more than [`INLINE_MAX`], written to a pack in the content folder (#1376) as soon as it
/// is read and named on the message, so that opening such a file never holds every block in it
/// until its first save writes the file anew. The file on disk is untouched meanwhile: should the
/// program stop before that save, it opens as it did. A block that can't be written stays in
/// memory.
fn stash_block((parsed, fp): (Parsed, Fp), pack: Option<&Mutex<pack::Writer>>) -> (Parsed, Fp) {
    match (pack, parsed) {
        (Some(pack), Parsed::Message(mut m, wire)) if m.header_block.data.len() > INLINE_MAX => {
            let r = Ref::of(&m.header_block.data);
            // (Not flushed one by one, which for a large mailbox would keep its opening waiting on
            // the disk: the file itself still holds every line until the save that first names
            // these flushes the pack, `pack::Writer::sync`.)
            let at = match lock(pack).place(&r, Some(&m.header_block.data)) {
                Ok(Some(at)) => at,
                Ok(None) => return (Parsed::Message(m, wire), fp),
                Err(e) => {
                    log::warn!("a message's header lines couldn't be written beside the mailbox ({e}); they stay in memory");
                    return (Parsed::Message(m, wire), fp);
                }
            };
            if let Some(m) = Arc::get_mut(&mut m) {
                m.header_block = mailcraft_model::HeaderBlock { data: Arc::default(), kept: Some(r.to_model()) };
            }
            let mut wire = wire.unwrap_or_default();
            wire.headers = Some(HeaderWire { hash: r.hash.hex(), len: r.len, at: Some(at) });
            (Parsed::Message(m, Some(wire)), fp)
        }
        (_, parsed) => (parsed, fp),
    }
}

/// What opens a file of the encrypted mailbox at `file` ([`index::replay_within`]).
fn vault_for(file: &Path) -> impl Fn(&seal::MailboxId) -> Result<Arc<seal::Vault>, String> + '_ {
    |id| seal::of_file(file).filter(|v| v.id() == *id).or_else(|| seal::of_id(id)).ok_or_else(|| seal::LOCKED.to_string())
}

/// Open a mailbox file in this form, `len` bytes long.
fn open_index(st: &mut State, file: &Path, len: u64, progress: &OpenProgress, launch: Launch) -> Result<Opened, String> {
    if len > MAX_INDEX {
        return Err(format!("the mailbox file is larger than {} GB", MAX_INDEX >> 30));
    }
    // The records and what parsing them builds are read within one budget, as a file read whole
    // is: a file that is more than it is refused before it is read.
    let budget = open_budget();
    if len > max_json_bytes() {
        return Err(load_limit::TOO_MUCH.into());
    }
    let f = crate::io::regular_file(file).map_err(|e| e.to_string())?;
    // What its bytes are is worked out on a thread of its own from the bytes read here (no more
    // than `len` of them), for the first save to wait for: nothing wants it before.
    let mut reader = std::io::BufReader::with_capacity(HASH_PIECE, Hashing::new(Counted { inner: f.take(len), progress }, file));
    let replayed = index::replay_within(&mut reader, len, index::MAX_RECORDS, Some(&budget), &vault_for(file))?;
    // A sum only of the file read to its end by the replay itself: bytes read ahead into the
    // buffer and never taken (a save cut short) leave none, as a file not read through always has.
    let taken_whole = reader.buffer().is_empty();
    let sum = reader.into_inner().sum(len);
    let sum = if taken_whole { sum } else { Sum::None };
    let (rest, rest_sum) = replayed.rest.ok_or("this mailbox file is damaged (it has no mailbox record)")?;
    let mut mailbox: Mailbox = load_limit::read_json(&rest, &budget)
        .map_err(|e| if let Some(why) = budget.spent() { why.to_string() } else { format!("this mailbox file is damaged ({e})") })?;
    let rest_fp = (rest_sum, index::FRAME + rest.len() as u64);
    budget.give_back((rest.len() as u64).saturating_add(index::RECORD_COST));
    drop(rest);
    // Items are their own records: whatever the rest says of them is no part of the mailbox.
    mailbox.messages = Default::default();
    mailbox.contacts = BTreeMap::new();
    mailbox.events = BTreeMap::new();
    mailbox.tasks = BTreeMap::new();

    // Each item parsed on one of a few threads (JSON is most of what opening costs), a slice at a
    // time from the lowest key, each slice's bytes let go once it is read: the file's bytes and
    // the mailbox they become are never both whole in memory.
    // A file in an older format has its header blocks put in the content folder as they are read
    // (`stash_block`), and is written in this one at its next save (`Disk::old`). Never through a
    // content folder that is a link.
    let old = replayed.version < INDEX_VERSION;
    // Only for the window, which writes the file anew at once (`open_for_window`): an opening
    // that only reads it (the command line, an agent) puts nothing beside it, and holds the
    // blocks as before.
    let stash_dir = Some(blob_dir(file)).filter(|dir| {
        old && launch.rows.is_some()
            && !fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink())
            && (make_dir(dir).is_ok() || dir.is_dir())
    });
    let stash = stash_dir.as_deref().map(|dir| Mutex::new(pack::Writer::stashing(dir)));
    let mut items: Vec<(Key, index::Item)> = replayed.items.into_iter().collect();
    items.sort_unstable_by_key(|(key, _)| std::cmp::Reverse(*key));
    let mut records: Vec<(Key, Fp, u64)> = Vec::with_capacity(items.len());
    let mut head = Head { version: INDEX_VERSION, blobs: BTreeMap::new() };
    let (mut messages, mut contacts, mut events, mut tasks) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    while !items.is_empty() {
        let mut slice = items.split_off(items.len().saturating_sub(OPEN_SLICE));
        slice.reverse();
        let parsed = fan_out(slice.len(), |i| {
            slice.get(i).map(|(key, item)| (*key, item.size(), parse_item(key, item, &budget).map(|p| stash_block(p, stash.as_ref()))))
        });
        // (The records' bytes are let go of, and what they cost given back.)
        budget.give_back(slice.iter().map(|(_, item)| item.cost()).fold(0u64, u64::saturating_add));
        drop(slice);
        for one in parsed {
            let Some(Some((key, size, result))) = one else { return Err("the mailbox file couldn't be read".into()) };
            let (item, fp) = result?;
            records.push((key, fp, size));
            match item {
                Parsed::Message(m, wire) => {
                    if let Some(wire) = wire {
                        head.blobs.insert(key.1, *wire);
                    }
                    messages.push((key.1, m));
                }
                Parsed::Contact(c) => contacts.push((key.1, c)),
                Parsed::Event(e) => events.push((key.1, e)),
                Parsed::Task(t) => tasks.push((key.1, t)),
            }
        }
    }
    drop(items);
    // Sorted by key: the maps are built in one go.
    mailbox.messages = messages.into_iter().collect();
    mailbox.contacts = contacts.into_iter().collect();
    mailbox.events = events.into_iter().collect();
    mailbox.tasks = tasks.into_iter().collect();

    // What each message keeps outside, to know it again at the next save without working it out
    // (`fill` marks which of it is in memory).
    let mut parts: HashMap<Id, Parts> = head.blobs.iter().map(|(id, wire)| (*id, wire.parts())).collect();
    // Where the header blocks are in the packs beside the file (#1376), for whatever reads one;
    // what an opening put into a pack of its own is known as well, kept from every sweep as the
    // pack in use, and flushed before the save that first names it.
    let dir = blob_dir(file);
    let mut at: HashMap<Digest, pack::Loc> = HashMap::new();
    let mut named: Option<u32> = None;
    for p in parts.values() {
        if let (Some(h), Some(loc)) = (p.headers, p.headers_at) {
            at.entry(h.r.hash).or_insert(loc);
            named = named.max(Some(loc.pack));
        }
    }
    match stash {
        Some(stash) => stash.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner).install_stashed(at, named),
        None => pack::install(&dir, named, at, false),
    }
    // (Named without a place, a block is a content file of its own, or nobody can tell any more where it is.)
    pack::are_lost(&dir, parts.values().filter(|p| p.headers_at.is_none()).filter_map(|p| p.headers).map(|h| h.r.hash));
    let filled = fill(st, &dir, &mut mailbox, head, Some(&mut parts), launch);
    mailbox.version = 1;
    let fixed = mailbox.repair();
    for line in &fixed {
        log::warn!("mailbox repaired: {line}");
    }
    let show = file.display();
    report(&show, &dir, &filled);
    if replayed.lost_saves > 0 {
        log::warn!("{show}: {} saves in it are damaged or come after a damaged one, and were left out", replayed.lost_saves);
    }
    if replayed.lost_records > 0 {
        log::warn!(
            "{show}: {} items of its first save are damaged and were left out; every folder's mail is to be fetched again",
            replayed.lost_records
        );
        forget_how_far_fetched(&mut mailbox);
    }
    let unfinished = match replayed.tail {
        Tail::Bytes(n) => {
            log::warn!(
                "{show}: the last {n} bytes aren't a finished save (one cut short, or damage); the file is kept aside before it is next written"
            );
            n
        }
        Tail::Clean | Tail::Zeros => 0,
    };

    // What the file says, item by item. Each is the item in memory, unless the repair changed
    // something: then which is isn't known, each is worked out again at the next save, and what
    // was fixed is written.
    let word = own::word(file, &replayed.trail);
    let mut disk = Disk::new(rest_fp, replayed.trail);
    (disk.len, disk.tail, disk.old, disk.chain) = (replayed.good_len, replayed.tail, old, replayed.chain);
    disk.taken_out = replayed.taken_out;
    let trusted = fixed.is_empty();
    fn of<T>(item: Option<&Arc<T>>, trusted: bool) -> Weak<T> {
        item.filter(|_| trusted).map_or_else(Weak::new, Arc::downgrade)
    }
    for (key, fp, size) in records {
        disk.live = disk.live.saturating_add(size);
        let id = key.1;
        match key.0 {
            Coll::Message => {
                let parts = parts.remove(&id).unwrap_or_default();
                disk.messages.insert(id, Msg { entry: Entry { of: of(mailbox.messages.get(&id), trusted), fp, size }, parts });
            }
            Coll::Contact => {
                disk.contacts.insert(id, Entry { of: of(mailbox.contacts.get(&id), trusted), fp, size });
            }
            Coll::Event => {
                disk.events.insert(id, Entry { of: of(mailbox.events.get(&id), trusted), fp, size });
            }
            Coll::Task => {
                disk.tasks.insert(id, Entry { of: of(mailbox.tasks.get(&id), trusted), fp, size });
            }
        }
    }
    // The content it names, counted by its parts.
    st.live.clear();
    for m in disk.messages.values() {
        hold(&mut st.live, &m.parts);
    }
    st.stamp = Stamp::with(file, len, sum);
    st.disk = Some(disk);
    // (A file in an older format is no copy of the mailbox to leave unwritten.)
    st.loaded = if old { None } else { loaded_unless_retired(&mailbox) };
    Ok(Opened {
        mailbox,
        split: true,
        unavailable: filled.missing,
        again: filled.again,
        loaded: filled.loaded,
        deferred: filled.deferred,
        unfinished,
        lost_saves: replayed.lost_saves,
        lost_records: replayed.lost_records,
        bytes: len,
        repaired: fixed.len(),
        unchecked: st.unchecked.is_some(),
        word,
    })
}

/// Make every folder's mail be fetched again from its server, as for a folder never fetched:
/// for a mailbox missing messages it can't tell, which would otherwise never come back (a
/// folder's mark says they are here). What is here already isn't fetched twice: IMAP fetches only
/// UIDs it doesn't have, and Graph lists the folder afresh and knows its messages by server id.
pub(crate) fn forget_how_far_fetched(mailbox: &mut Mailbox) {
    for folder in &mut mailbox.folders {
        folder.uid_seen = 0;
        folder.uid_from = 0;
        folder.uid_gaps.clear();
        // Fetched again, it is a first download: the junk lists leave it alone (#504).
        folder.whole = Some(false);
        // What STATUS said can't pass over a folder whose mail is to be fetched again (#276).
        folder.imap_status = None;
        // Nor is what Gmail said of the mail here said of what comes (#3404).
        folder.gmail_sorted_at = 0;
        if let Some(server) = &mut folder.server {
            server.delta.clear();
            server.caught_up = false;
            server.round_ended = false;
        }
    }
}

/// How the machine's memory stands, in bytes, where it can be read: Linux from `/proc/meminfo`,
/// macOS and FreeBSD from the system's own `sysctl` (asked once), Windows through `sysinfo` (asked
/// once; the system's own call needs `unsafe`, which this crate forbids). A reading of 0 is no
/// reading ([`memory_reading`]).
fn physical_memory() -> Option<u64> {
    #[cfg(target_os = "linux")]
    let total = {
        let text = fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        kb.checked_mul(1024)
    };
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let total = {
        static TOTAL: OnceLock<Option<u64>> = OnceLock::new();
        *TOTAL.get_or_init(sysctl_memory)
    };
    #[cfg(windows)]
    let total = {
        static TOTAL: OnceLock<Option<u64>> = OnceLock::new();
        *TOTAL.get_or_init(windows_memory)
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", windows)))]
    let total = None;
    total.and_then(memory_reading)
}

/// A reading of the machine's memory, or none when it says 0 (a call that failed).
pub(crate) fn memory_reading(total: u64) -> Option<u64> {
    (total > 0).then_some(total)
}

/// The machine's physical memory as Windows says it (`GlobalMemoryStatusEx`, through `sysinfo`),
/// 0 when the call fails.
#[cfg(windows)]
fn windows_memory() -> Option<u64> {
    let mut system = sysinfo::System::new().ok()?;
    system.refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
    Some(system.total_memory())
}

/// The machine's memory as `sysctl` says it (`hw.memsize` on macOS, `hw.physmem` on FreeBSD), run
/// by its full path with nothing but the name.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn sysctl_memory() -> Option<u64> {
    let (program, name) = if cfg!(target_os = "macos") { ("/usr/sbin/sysctl", "hw.memsize") } else { ("/sbin/sysctl", "hw.physmem") };
    let out = std::process::Command::new(program)
        .args(["-n", name])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    std::str::from_utf8(out.stdout.get(..64).unwrap_or(&out.stdout)).ok()?.trim().parse().ok().filter(|n| *n > 0)
}

#[cfg(test)]
thread_local! {
    /// A budget a test sets for the mailboxes it opens on this thread (0: the machine's).
    static TEST_BUDGET: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Open mailboxes on this thread with `budget` bytes for their bodies while `f` runs.
#[cfg(test)]
pub(crate) fn with_budget<T>(budget: u64, f: impl FnOnce() -> T) -> T {
    let before = TEST_BUDGET.replace(budget);
    let out = f();
    TEST_BUDGET.set(before);
    out
}

/// The most bytes of bodies a device lets this program keep in memory (0: no limit set), from
/// [`set_device_budget`]. Nothing sets it on the desktop.
static DEVICE_BUDGET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Tell the store the most bytes of bodies the device can spare (`None`: no limit beyond the
/// engine's own). [`body_budget`] is then the lower of the two.
pub fn set_device_budget(bytes: Option<u64>) {
    DEVICE_BUDGET.store(bytes.unwrap_or(0), std::sync::atomic::Ordering::Relaxed);
}

/// How many bytes of bodies a mailbox brings into memory when it opens: the engine's own budget
/// ([`engine_body_budget`]), or what the device allows ([`set_device_budget`]) when that is lower.
pub fn body_budget() -> u64 {
    let engine = engine_body_budget();
    match DEVICE_BUDGET.load(std::sync::atomic::Ordering::Relaxed) {
        0 => engine,
        device => device.min(engine),
    }
}

/// The engine's own budget, whatever the device says: a sixteenth of the machine's memory,
/// [`FALLBACK_BUDGET`] when that can't be read, and never more than [`MAX_CONTENT`]. The newest
/// mail gets it; the rest is read when it is wanted.
pub fn engine_body_budget() -> u64 {
    #[cfg(test)]
    {
        let set = TEST_BUDGET.get();
        if set > 0 {
            return set;
        }
    }
    physical_memory().map_or(FALLBACK_BUDGET, |m| m / 16).min(MAX_CONTENT)
}

/// Whether reading and parsing a JSON file of `len` bytes would want more than `available` bytes
/// of memory (three times the file: the bytes, and the strings made of them). Where the memory
/// can't be read (everywhere but Linux) a fixed cap stands in, [`UNMEASURED_JSON_MAX`]. Only a
/// first guess, which decides whether a file is read whole or as a stream: what parsing builds is
/// bounded while it is built, by [`open_budget`].
fn json_needs_too_much_memory(len: u64, available: Option<u64>) -> bool {
    match available {
        Some(a) => len.saturating_mul(3) > a,
        None => len > UNMEASURED_JSON_MAX,
    }
}

/// Largest one-file (JSON) mailbox opened where the memory in use can't be measured: 1 GiB (twice
/// the old limit; about 3 GB of memory at the peak). 8 MB under test.
const UNMEASURED_JSON_MAX: u64 = if cfg!(test) { 8 << 20 } else { 1 << 30 };

/// Memory not in use, where it can be read (Linux: `MemAvailable`); `None` elsewhere.
fn available_memory() -> Option<u64> {
    #[cfg(test)]
    {
        match TEST_AVAILABLE.get() {
            0 => {}
            u64::MAX => return None,
            set => return Some(set),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let text = fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
        let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        kb.checked_mul(1024)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(test)]
thread_local! {
    /// 0: the machine's; `u64::MAX`: unknown; else the bytes available.
    pub(crate) static TEST_AVAILABLE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// What [`max_json_items`] and [`headers_cap`] are to say (0: as ever).
    pub(crate) static TEST_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static TEST_HEADERS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Items a mailbox is always read with from JSON, whatever the budget (250 MB at a kilobyte each).
const MIN_JSON_ITEMS: usize = 250_000;

/// Most items (messages, contacts, events, tasks, accounts, folders and categories) a mailbox is
/// read with from JSON: what [`body_budget`] allows four times over at the least a kilobyte an item,
/// and never fewer than [`MIN_JSON_ITEMS`],
/// which a one-line `{}` message already costs. A file with more is refused while it is read, not
/// after it has used the memory.
pub(crate) fn max_json_items() -> usize {
    #[cfg(test)]
    if TEST_ITEMS.get() > 0 {
        return TEST_ITEMS.get();
    }
    usize::try_from(body_budget().saturating_mul(4) / mailcraft_model::MIN_ITEM_BYTES).unwrap_or(usize::MAX).max(MIN_JSON_ITEMS)
}

/// How many of [`max_json_items`] the file of `mb` takes: all that is counted as it is read.
pub(crate) fn items_of(mb: &Mailbox) -> usize {
    fn lists<T>(of: &std::collections::BTreeMap<Id, Vec<T>>) -> usize {
        of.values().map(|l| l.len().saturating_add(1)).fold(0, usize::saturating_add)
    }
    let renames = mb.category_renames.values().map(|l| l.len().saturating_add(1)).fold(0, usize::saturating_add);
    [
        mb.accounts.len(),
        mb.account_order.len(),
        mb.folders.len(),
        mb.messages.len(),
        mb.contacts.len(),
        mb.events.len(),
        mb.tasks.len(),
        mb.notes.len(),
        mb.journal.len(),
        mb.categories.len(),
        mb.junk_accounts.len(),
        lists(&mb.account_categories),
        lists(&mb.server_categories),
        lists(&mb.synced_categories),
        lists(&mb.local_categories),
        lists(&mb.category_sweeps),
        renames,
    ]
    .into_iter()
    .fold(0, usize::saturating_add)
}

/// Bytes of parsed values (every list element, map entry and compound value of the mailbox, at any
/// depth, at what it takes in memory: `load_limit`) a mailbox file is read with, in every form:
/// half the machine's memory, [`UNMEASURED_ELEMENTS`] where that can't be read, and never less
/// than [`MIN_ELEMENTS`] or more than [`MAX_ELEMENTS`]. What the text of a file holds (strings, the
/// bytes of attachments) is bounded by the file's size and is not counted here.
pub(crate) fn max_json_bytes() -> u64 {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(limits) = crate::test_support::limits() {
        return limits.element_bytes;
    }
    if cfg!(test) {
        return TEST_ELEMENTS;
    }
    elements_for(physical_memory())
}

/// [`max_json_bytes`] for a machine with `memory` bytes (`None`: unknown).
pub(crate) fn elements_for(memory: Option<u64>) -> u64 {
    memory.map_or(UNMEASURED_ELEMENTS, |m| m / 2).clamp(MIN_ELEMENTS, MAX_ELEMENTS)
}

/// [`max_json_bytes`] under test, small as the other limits are there: 256 MB.
const TEST_ELEMENTS: u64 = 256 << 20;

/// The least [`max_json_bytes`] is: 1 GiB.
const MIN_ELEMENTS: u64 = 1 << 30;

/// [`max_json_bytes`] where the machine's memory can't be read (a failed reading, and systems
/// other than Linux, macOS, FreeBSD and Windows): 8 GiB, which a mailbox of a million messages fits in several times
/// over (`store_budget_tests.rs`).
const UNMEASURED_ELEMENTS: u64 = 8 << 30;

/// The most [`max_json_bytes`] is: 32 GiB.
const MAX_ELEMENTS: u64 = 32 << 30;

/// The budget a mailbox file is read within: [`max_json_items`] items and [`max_json_bytes`] of
/// parsed values. One for the whole of a file, whatever its form and however many threads read it.
pub(crate) fn open_budget() -> Arc<Budget> {
    Budget::new(max_json_items(), max_json_bytes())
}

/// The most bytes (as JSON) the headers of messages brought in at once may keep in memory: what the
/// mail of a mailbox read as a stream may.
pub(crate) fn headers_cap() -> u64 {
    #[cfg(test)]
    if TEST_HEADERS.get() > 0 {
        return TEST_HEADERS.get();
    }
    stream::kept_cap(0)
}

/// The error for a mailbox file that couldn't be read: that it would cost more memory than it may,
/// when that is why, or else `what` and the parser's word.
fn refused(show: &impl std::fmt::Display, what: &str, e: &serde_json::Error, budget: &Budget) -> String {
    if let Some(why) = budget.spent() { format!("{show}: {why}") } else { format!("{show}: {what} ({e})") }
}

/// Whether a file is to be read as a stream whatever its size (a test's choice).
fn forced_stream() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(limits) = crate::test_support::limits() {
        return limits.stream;
    }
    false
}

/// What [`fill`] did with the content the mailbox file names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Filled {
    /// Parts brought into memory.
    loaded: usize,
    /// Parts left on disk, to be fetched when wanted.
    deferred: usize,
    /// Parts whose file is missing or damaged.
    missing: usize,
    /// Messages asked of their server again whole, a part of theirs surely gone (#3100).
    again: usize,
}

/// How long content of `len` bytes is as a file under `dir`; `None` when the folder is sealed and its
/// key isn't here.
fn len_under(dir: &Path, len: u64) -> Option<u64> {
    seal::of_dir(dir).ok().map(|vault| stored_len(vault.as_deref(), len))
}

/// Whether the content `r` is on disk under `dir`, by a look at the file alone (its kind and
/// length, not its bytes).
fn present(dir: &Path, r: &Ref, folders: &Folders) -> bool {
    let Some(stored) = len_under(dir, r.len) else { return false };
    blob_path(dir, &r.hash).is_some_and(|(sub, file)| {
        r.len <= MAX_BLOB && folders.real(&sub) && fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_file() && m.len() == stored)
    })
}

/// Which of `on_disk` (content under `dir`, with how many parts name each) are missing, looked
/// for within [`STAT_TIME`]: past it, the rest is taken to be there, and a part that isn't says
/// so when it is wanted.
fn missing_of(dir: &Path, on_disk: &[(Ref, u32)], folders: &Folders) -> Vec<(Ref, u32)> {
    // (A deadline past what the clock can say is none.)
    let deadline = Instant::now().checked_add(STAT_TIME);
    let looked =
        fan_out(on_disk.len(), |i| on_disk.get(i).map(|(r, _)| deadline.is_none_or(|d| Instant::now() < d).then(|| present(dir, r, folders))));
    on_disk.iter().zip(&looked).filter(|(_, l)| matches!(l, Some(Some(Some(false))))).map(|(r, _)| *r).collect()
}

/// Whether the content `r` is surely not under `dir`: the folder it would be in is a real one,
/// and a content file in the folder reads ([`Folders::whole`]), so the content folder is there
/// and whole (not an empty mount point, a share that dropped, a cloud drive that put its files
/// away); and the file isn't (the system says there is no such file, and no cloud drive keeps a
/// stand-in for it) or isn't the length it must be. A look that fails any other way (a file
/// another program holds, one that can't be looked at) is no answer, and says not.
fn absent_in(dir: &Path, r: &Ref, folders: &Folders) -> bool {
    let Some(stored) = len_under(dir, r.len) else { return false };
    blob_path(dir, &r.hash).is_some_and(|(sub, file)| {
        folders.real(&sub)
            && match fs::symlink_metadata(&file) {
                Err(e) => e.kind() == std::io::ErrorKind::NotFound && !evicted(&file) && folders.whole(dir, &sub),
                Ok(m) => !(m.file_type().is_file() && m.len() == stored) && folders.whole(dir, &sub),
            }
    })
}

/// Whether the folder the content `r` of the mailbox file `file` would be in was taken away (#3255):
/// the content folder, with nothing left in its place, while the mailbox file beside it reads; or,
/// in a content folder that is whole ([`Folders::whole`]: made anew since), the folder of two
/// digits. A drive that isn't plugged in, or a share out of reach, that holds the mailbox takes the
/// mailbox file along; one that holds the content folder alone leaves the link or the empty folder
/// it is reached through. Neither while a folder of the mailbox's is moved aside
/// ([`convert::moved_aside`]) or half way to its other form, nor when a cloud drive has put it away.
fn folder_gone(file: &Path, r: &Ref) -> bool {
    let none = |p: &Path| fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) && !evicted(p);
    let dir = blob_dir(file);
    let taken = if none(&dir) {
        [PLAIN, seal::FOLDER].iter().all(|end| none(&beside(file, end)))
    } else {
        blob_path(&dir, &r.hash).is_some_and(|(sub, _)| none(&sub) && Folders::new().whole(&dir, &sub))
    };
    taken
        && !convert::unfinished(file)
        && convert::moved_aside(file, &[PLAIN, seal::FOLDER]).is_empty()
        // (Last: a drive that went while this looked took the file too.)
        && open_plain(file).is_some_and(|(mut f, _)| std::io::Read::read(&mut f, &mut [0u8; 1]).is_ok_and(|n| n == 1))
}

/// Whether a cloud drive keeps a stand-in for the content file `file` (iCloud's
/// `.<name>.icloud`): the file is away, not gone.
fn evicted(file: &Path) -> bool {
    file.file_name().and_then(|n| n.to_str()).is_some_and(|name| fs::symlink_metadata(file.with_file_name(format!(".{name}.icloud"))).is_ok())
}

/// How many entries of the content folder's subfolders are looked at for a content file that
/// reads ([`Folders::whole`]).
const WHOLE_LOOKS: usize = 1_024;

/// Whether a content file under `dir` reads (its first byte), `first` (a subfolder) looked in
/// before the others, within [`WHOLE_LOOKS`] entries.
fn one_reads(dir: &Path, first: &Path) -> bool {
    let others = fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.len() == 2 && is_hex(n)));
    let subs = std::iter::once(first.to_path_buf()).chain(others.map(|e| e.path()));
    subs.flat_map(|sub| fs::read_dir(sub).into_iter().flatten().flatten()).take(WHOLE_LOOKS).any(|e| {
        // (A name of 64 hex digits alone: never a cloud drive's `.<name>.icloud` stand-in.)
        e.file_name().to_str().is_some_and(|n| !n.starts_with('.') && Digest::parse(n).is_some())
            && open_plain(&e.path()).is_some_and(|(mut f, len)| len > 0 && std::io::Read::read(&mut f, &mut [0u8; 1]).is_ok_and(|n| n == 1))
    })
}

/// Which of `refs` are surely gone from under `dir` ([`absent_in`]), looked for as
/// [`missing_of`] looks, within [`STAT_TIME`]: what isn't looked at in time is taken to be there.
fn absent_of(dir: &Path, refs: &[Ref], folders: &Folders) -> Vec<Ref> {
    let deadline = Instant::now().checked_add(STAT_TIME);
    let looked = fan_out(refs.len(), |i| refs.get(i).map(|r| deadline.is_none_or(|d| Instant::now() < d).then(|| absent_in(dir, r, folders))));
    refs.iter().zip(&looked).filter(|(_, l)| matches!(l, Some(Some(Some(true))))).map(|(r, _)| *r).collect()
}

/// Look for the content files the mailbox file at `path` names and its opening left on disk
/// unlooked for ([`open_for_window`]): how many bodies and attachments are missing or damaged,
/// for the window to say as the opening would have ([`Opened::notice`]). Once only: 0 after
/// that, and for a file opened otherwise. Saves aren't held up meanwhile.
pub fn check_parts(path: &Path) -> crate::session::Missing {
    let shared = shared(path);
    let Some((dir, on_disk, originals)) = lock(&shared.state).unchecked.take() else { return crate::session::Missing::default() };
    let folders = Folders::new();
    let missing = missing_of(&dir, &on_disk, &folders);
    let count = missing.iter().map(|(_, uses)| *uses as usize).fold(0usize, usize::saturating_add);
    if count > 0 {
        log::warn!("{}: {count} bodies or attachments are missing from {} or damaged", path.display(), dir.display());
    }
    // (The originals found gone are named too, and counted nowhere: without one a message is
    // whole, #30. `Session::mark_unavailable` asks the server for each again.)
    let gone = absent_of(&dir, &originals, &folders);
    // Of the rest, those surely gone are fetched again from a server that has their message
    // (#3100, `Session::ask_for_lost_content`): no file, or one of another length, which can't be
    // the content. One merely not seen in time, or there at its length with bytes that aren't
    // what they were (a read that fails can't be told from a file held for a moment), is not.
    let missing: Vec<Ref> = missing.into_iter().map(|(r, _)| r).collect();
    let lost = absent_of(&dir, &missing, &folders).into_iter().map(|r| r.to_model()).collect();
    // (Written again should a message have any of it once more.)
    lock(&shared.lost).extend(missing.iter().chain(&gone).map(|r| r.hash));
    crate::session::Missing { count, refs: missing.into_iter().chain(gone).map(|r| r.to_model()).collect(), gone: lost }
}

/// The bodies the memory budget holds that the opening of the file at `path` for a window left on
/// disk ([`open_for_window`]), newest first, for the host to read ([`read_bodies`]) and hand to the
/// session once the window shows (`Session::take_bodies`): what an opening otherwise reads at
/// once. Once only: empty after that, and for a file opened otherwise.
pub fn bodies_later(path: &Path) -> Vec<crate::session::BodyLater> {
    lock(&shared(path).state).later.take().unwrap_or_default()
}

/// Read `bodies` from the content folder of the mailbox file at `path`, as an opening reads them
/// (each checked against its name; not kept in the cache of fetched content). A part that can't be
/// read is left out of what was read and named among those that failed, once for each message.
pub fn read_bodies(path: &Path, bodies: &[crate::session::BodyLater]) -> (Vec<crate::session::BodyRead>, Vec<ContentRef>) {
    let dir = blob_dir(&resolve(path));
    let folders = Folders::new();
    let read = |r: Option<ContentRef>| {
        r.map(|r| {
            let wanted = Ref::from_model(&r);
            let bytes = get(&dir, &wanted, &folders).or_else(|| get_moved(path, &dir, &wanted));
            if bytes.is_none() {
                note_lost(path, &wanted);
            }
            (r, bytes)
        })
    };
    let mut failed = Vec::new();
    let mut ok = |part: Option<(ContentRef, Option<Vec<u8>>)>| match part? {
        (r, Some(bytes)) => Some((r, bytes)),
        (r, None) => {
            failed.push(r);
            None
        }
    };
    // (What the sender hid that can't be read is no hidden text, and not a failure to tell of.)
    let hidden_of = |b: &crate::session::BodyLater| read(b.hidden).and_then(|(r, bytes)| bytes.map(|bytes| (r, bytes)));
    let read: Vec<_> = fan_out(bodies.len(), |i| bodies.get(i).map(|b| (b.id, read(b.text), read(b.html), hidden_of(b))))
        .into_iter()
        .flatten()
        .flatten()
        .map(|(id, text, html, hidden)| crate::session::BodyRead { id, text: ok(text), html: ok(html), hidden })
        .collect();
    (read, failed)
}

/// What the opening of the file at `path` for a window left for after it shows (#519): the
/// content files found missing ([`check_parts`]) with the bodies whose files are damaged among
/// them, and the bodies the budget holds, read ([`bodies_later`], [`read_bodies`]): what an
/// opening otherwise counts and reads at once. Once only.
pub fn content_later(path: &Path) -> (crate::session::Missing, Vec<crate::session::BodyRead>) {
    let mut missing = check_parts(path);
    let (read, failed) = read_bodies(path, &bodies_later(path));
    // (A file that isn't there was counted already, for every message that names it.)
    let gone: HashSet<ContentRef> = missing.refs.iter().copied().collect();
    let damaged: Vec<ContentRef> = failed.into_iter().filter(|r| !gone.contains(r)).collect();
    if !damaged.is_empty() {
        log::warn!("{}: {} bodies are damaged in the content folder", path.display(), damaged.len());
    }
    missing.count = missing.count.saturating_add(damaged.len());
    missing.refs.extend(damaged);
    (missing, read)
}

/// What a mailbox file wants for one part of a message.
struct Want {
    /// `None`: what the file gives as a name isn't one.
    r: Option<Ref>,
    /// Where its bytes will be (an index into what is read); `None` when it stays on disk.
    slot: Option<usize>,
    /// It stays on disk for now, though the budget holds it: a body outside the rows a window
    /// opens on, read once the window shows ([`bodies_later`]).
    later: bool,
}

impl Want {
    /// The part as the message names it while it stays outside memory.
    fn kept(&self) -> Option<ContentRef> {
        self.r.map(Ref::to_model)
    }
}

/// Put the content the mailbox file names back into `mailbox`'s messages: the bodies of the
/// newest mail up to [`body_budget`], the rest named on the messages to be fetched when wanted.
/// `parts`, when given, learns which parts are in memory. Returns what was done.
fn fill(st: &mut State, dir: &Path, mailbox: &mut Mailbox, head: Head, mut parts: Option<&mut HashMap<Id, Parts>>, launch: Launch) -> Filled {
    // Every distinct piece of content read is read once, and only as much as fits the budget: a
    // file can name the same large content for a million bodies.
    let mut slots: Vec<(Ref, u32)> = Vec::new();
    let mut index: HashMap<Ref, usize> = HashMap::new();
    let mut budget = body_budget();
    let mut uncounted: HashMap<Digest, u32> = HashMap::new();
    // `want` borrows the slots it fills: it lives in a block of its own, which ends the borrow.
    let plan = {
        let mut want = |wire: &Option<(String, u64)>, load: bool, now: bool, live: &mut HashMap<Digest, u32>| -> Option<Want> {
            let wire = wire.as_ref()?;
            let Some(r) = parse_ref(wire) else { return Some(Want { r: None, slot: None, later: false }) };
            let n = live.entry(r.hash).or_default();
            *n = n.saturating_add(1);
            // A body is a copy of its own, whatever else names the same bytes.
            if !load || r.len > MAX_BLOB || r.len > budget {
                return Some(Want { r: Some(r), slot: None, later: false });
            }
            budget -= r.len;
            // (The budget is spent as for any opening, so that what comes later is what it holds.)
            if !now {
                return Some(Want { r: Some(r), slot: None, later: true });
            }
            let slot = *index.entry(r).or_insert_with(|| {
                slots.push((r, 0));
                slots.len().saturating_sub(1)
            });
            if let Some((_, uses)) = slots.get_mut(slot) {
                *uses = uses.saturating_add(1);
            }
            Some(Want { r: Some(r), slot: Some(slot), later: false })
        };
        // The newest mail first (by when it was sent, then by its number), so that what the budget
        // holds is what the owner reads; content of a message that isn't there is still named by the
        // file on disk, and counted, but nothing of it is read.
        let mut order: Vec<(i64, Id)> = head.blobs.keys().filter_map(|id| mailbox.messages.get(id).map(|m| (m.date, *id))).collect();
        order.sort_unstable_by(|a, b| b.cmp(a));
        // For a window that shows the mailbox at once, only the rows it opens on: the Inbox's
        // newest messages (`Session` opens on the Inbox, newest first).
        let rows: Option<HashSet<Id>> = launch.rows.map(|rows| {
            let inbox = mailbox.inbox();
            let mut listed: Vec<(i64, Id)> = mailbox.messages.iter().filter(|(_, m)| Some(m.folder) == inbox).map(|(id, m)| (m.date, *id)).collect();
            listed.sort_unstable_by(|a, b| b.cmp(a));
            listed.into_iter().take(rows).map(|(_, id)| id).collect()
        });
        let mut plan = Vec::with_capacity(order.len());
        for (_, id) in order {
            let Some(wire) = head.blobs.get(&id) else { continue };
            let now = rows.as_ref().is_none_or(|rows| rows.contains(&id));
            let text = want(&wire.text, true, now, &mut st.live);
            let html = want(&wire.html, true, now, &mut st.live);
            // (A name for more than a hidden text can be is not read: the cap holds in a hostile file.)
            let hidden_wire = wire.hidden.clone().filter(|(_, len)| *len <= mailcraft_model::MAX_HIDDEN_TEXT as u64);
            let hidden = want(&hidden_wire, true, now, &mut st.live);
            let attachments: Vec<Option<Want>> = wire.attachments.iter().map(|a| want(a, false, true, &mut st.live)).collect();
            // (A message's original, #30, is never brought in at opening: it is read when it is
            // written whole.)
            let original = want(&wire.original, false, true, &mut st.live);
            // (Nor is its header block, HS: View Source and what writes a message whole read it.)
            // (One in a pack, #1376, is no content file: it isn't counted among them.)
            let header_wire = wire.header_wire();
            let packed = header_wire.as_ref().is_some_and(|h| h.at.is_some());
            let headers = want(&header_wire.map(|h| h.name()), false, true, if packed { &mut uncounted } else { &mut st.live });
            plan.push((id, text, html, hidden, attachments, original, headers));
        }
        for (id, wire) in &head.blobs {
            if !mailbox.messages.contains_key(id) {
                let parts = wire.text.iter().chain(&wire.html).chain(&wire.hidden).chain(wire.attachments.iter().flatten()).chain(&wire.original);
                let loose_headers = wire.headers.as_ref().filter(|h| h.at.is_none()).map(HeaderWire::name);
                for part in parts.chain(&loose_headers) {
                    want(&Some(part.clone()), false, true, &mut st.live);
                }
            }
        }
        plan
    };
    let folders = Folders::new();
    let read = fan_out(slots.len(), |i| slots.get(i).and_then(|(r, _)| get(dir, r, &folders)));
    let mut data: Vec<Option<Arc<Vec<u8>>>> = read.into_iter().map(|b| b.flatten().map(Arc::new)).collect();
    let mut uses: Vec<u32> = slots.iter().map(|(_, uses)| *uses).collect();
    drop(slots);
    // What stays on disk is looked for (its file, not its bytes), so that what is missing is told
    // from what is merely not loaded: now, or for a window that shows the mailbox at once, once
    // it shows ([`check_parts`]), the parts meanwhile taken to be there.
    if launch.rows.is_some() {
        let pick = |w: &Option<Want>| w.as_ref().filter(|w| w.later).and_then(Want::kept);
        let later = plan
            .iter()
            .filter_map(|(id, text, html, hidden, _, _, _)| {
                let (text, html, hidden) = (pick(text), pick(html), pick(hidden));
                (text.is_some() || html.is_some() || hidden.is_some()).then_some(crate::session::BodyLater { id: *id, text, html, hidden })
            })
            .collect();
        st.later = Some(later);
    }
    let mut on_disk: Vec<(Ref, u32)> = Vec::new();
    let mut seen: HashMap<Ref, usize> = HashMap::new();
    // (What the sender hid is not looked for: if it is gone there is no hidden text, which is not
    // a loss the owner is told of.)
    // (Nor is a message's original: without it the message is as one read before it was kept.)
    for (_, text, html, _, attachments, _, _) in &plan {
        for want in text.iter().chain(html).chain(attachments.iter().flatten()) {
            if let (Some(r), None) = (want.r, want.slot) {
                let at = *seen.entry(r).or_insert_with(|| {
                    on_disk.push((r, 0));
                    on_disk.len().saturating_sub(1)
                });
                if let Some((_, uses)) = on_disk.get_mut(at) {
                    *uses = uses.saturating_add(1);
                }
            }
        }
    }
    drop(seen);
    // The originals left on disk (#30), looked for as the rest is, but only to ask a server for
    // one that is surely gone.
    let mut originals: Vec<Ref> = plan.iter().filter_map(|p| p.5.as_ref().and_then(|w| w.r)).collect();
    originals.sort_unstable_by_key(|r| r.hash.0);
    originals.dedup();
    let (missing, gone_originals, mut gone_parts): (HashSet<Ref>, HashSet<Ref>, HashSet<Ref>) = if launch.checks_later {
        st.unchecked = Some((dir.to_path_buf(), on_disk, originals));
        (HashSet::new(), HashSet::new(), HashSet::new())
    } else {
        let missing: Vec<Ref> = missing_of(dir, &on_disk, &folders).into_iter().map(|(r, _)| r).collect();
        // (Of what is missing, what is surely gone: its message is fetched again, #3100.)
        let gone_parts = absent_of(dir, &missing, &folders).into_iter().collect();
        (missing.into_iter().collect(), absent_of(dir, &originals, &folders).into_iter().collect(), gone_parts)
    };
    let mut filled = Filled::default();
    // Three ways a part can stand after this: in memory (`Some(true)`), on disk (`Some(false)`),
    // missing (`None`).
    let readable: Vec<bool> = data.iter().map(Option::is_some).collect();
    // A part read now that couldn't be is gone, cut short or damaged: only one surely gone (no
    // file, or one of another length) has its message fetched again (#3100), as for one left on
    // disk above.
    let mut unread: Vec<Ref> = plan
        .iter()
        .flat_map(|(_, text, html, _, attachments, _, _)| text.iter().chain(html).chain(attachments.iter().flatten()))
        .filter(|w| w.slot.is_some_and(|slot| !readable.get(slot).copied().unwrap_or(false)))
        .filter_map(|w| w.r)
        .collect();
    unread.sort_unstable_by_key(|r| r.hash.0);
    unread.dedup();
    gone_parts.extend(absent_of(dir, &unread, &folders));
    let mut lost: HashSet<Digest> = gone_originals.iter().map(|r| r.hash).collect();
    let mut stand = |want: &Want, filled: &mut Filled| -> Option<bool> {
        match (want.slot, want.r) {
            (Some(slot), _) if readable.get(slot).copied().unwrap_or(false) => {
                filled.loaded += 1;
                Some(true)
            }
            (None, Some(r)) if !missing.contains(&r) => {
                filled.deferred += 1;
                Some(false)
            }
            (_, r) => {
                filled.missing += 1;
                lost.extend(r.map(|r| r.hash));
                None
            }
        }
    };
    // The bytes for one more use of a slot, as text; the last use takes them along instead of
    // a copy, so that what was read and the bodies it becomes are never both whole in memory.
    let mut take = |slot: usize| -> Option<String> {
        let left = uses.get_mut(slot)?;
        *left = left.saturating_sub(1);
        let bytes = if *left == 0 { data.get_mut(slot)?.take()? } else { data.get(slot)?.clone()? };
        let bytes = Arc::try_unwrap(bytes).unwrap_or_else(|used_elsewhere| used_elsewhere.to_vec());
        Some(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
    };
    for (id, text, html, hidden, attachments, original, headers) in plan {
        let Some(m) = mailbox.messages.get_mut(&id).map(Arc::make_mut) else { continue };
        let mut held = parts.as_deref_mut().and_then(|p| p.remove(&id));
        let mut kept = KeptBody::default();
        if let Some(want) = &text {
            match stand(want, &mut filled) {
                Some(true) => {
                    if let Some(text) = want.slot.and_then(&mut take) {
                        m.body.text = text;
                    }
                }
                Some(false) => {
                    m.body.text = String::new();
                    kept.text = want.kept();
                }
                None => {
                    m.body.text = UNAVAILABLE.to_string();
                    kept.text = want.kept();
                    kept.failed = true;
                }
            }
            if let Some(p) = held.as_mut().and_then(|p| p.text.as_mut()) {
                p.held = !m.body.text.is_empty() && m.body.text != UNAVAILABLE;
            }
        }
        if let Some(want) = &html {
            // Without its HTML a message shows its plain text.
            m.body.html = None;
            match stand(want, &mut filled) {
                Some(true) => {
                    m.body.html = want.slot.and_then(&mut take);
                }
                Some(false) => kept.html = want.kept(),
                None => {
                    kept.html = want.kept();
                    kept.failed = true;
                }
            }
            if let Some(p) = held.as_mut().and_then(|p| p.html.as_mut()) {
                p.held = m.body.html.is_some();
            }
        }
        if let Some(want) = &hidden {
            m.hidden_text = String::new();
            // (Not counted, whether it was read, is on disk or is gone.)
            match stand(want, &mut Filled::default()) {
                Some(true) => {
                    if let Some(text) = want.slot.and_then(&mut take) {
                        m.hidden_text = text;
                    }
                }
                Some(false) => kept.hidden = want.kept(),
                // Missing or damaged: no hidden text. It never makes the message unavailable
                // (an older build's sweep takes the file, which it knows nothing of).
                None => {}
            }
            if let Some(p) = held.as_mut().and_then(|p| p.hidden.as_mut()) {
                p.held = !m.hidden_text.is_empty();
            }
        }
        // (A missing HTML is noted on the text, which is otherwise there to read.)
        kept.text_hash = mailcraft_model::text_hash(&m.body.text);
        m.kept = (!kept.is_empty()).then(|| Box::new(kept));
        for (i, want) in attachments.iter().enumerate() {
            let (Some(want), Some(a)) = (want, m.attachments.get_mut(i)) else { continue };
            // The attachment keeps its name and type, with nothing in it until it is wanted.
            a.data = Arc::default();
            a.kept = want.kept();
            stand(want, &mut filled);
            if let Some(p) = held.as_mut().and_then(|p| p.attachments.get_mut(i)).and_then(Option::as_mut) {
                p.held = false;
            }
        }
        if let Some(want) = &original {
            // (Not counted among what is unavailable: without it the message is as one read
            // before it was kept, #30. A name that isn't one: no original.)
            m.original =
                stand(want, &mut Filled::default()).zip(want.kept()).map(|(_, r)| mailcraft_model::Original { data: Arc::default(), kept: Some(r) });
            if let Some(p) = held.as_mut().and_then(|p| p.original.as_mut()) {
                p.held = false;
            }
            // Its file surely gone (a build from before #30 swept it, say): the message is
            // written from its parts, and asks its server for the bytes again, keeping them
            // named until a download brings them ([`crate::cmd::mail::check_again::lost`]).
            if m.original.as_ref().and_then(|o| o.kept).is_some_and(|r| gone_originals.contains(&Ref::from_model(&r))) {
                let kind = mailbox.accounts.iter().find(|a| a.id == m.account).map(|a| a.kind);
                crate::cmd::mail::check_again::lost(kind, m);
            }
        }
        // The header block stays on disk, named on the message (HS); a name that isn't one: no
        // block, and the message has the header lines it reads by name.
        if let Some(want) = &headers {
            m.header_block = mailcraft_model::HeaderBlock { data: Arc::default(), kept: want.kept() };
            if let Some(p) = held.as_mut().and_then(|p| p.headers.as_mut()) {
                p.held = false;
            }
        }
        // Its text, HTML or a file surely gone (#3100): a server that has it whole gives it again.
        // (Once its header lines are named on it: a draft is told by them for one that was changed here.)
        let gone = |w: &Option<Want>| w.as_ref().and_then(|w| w.r).is_some_and(|r| gone_parts.contains(&r));
        if gone(&text) || gone(&html) || attachments.iter().any(gone) {
            let kind = mailbox.accounts.iter().find(|a| a.id == m.account).map(|a| a.kind);
            if crate::cmd::mail::check_again::content_lost(kind, m, |r| gone_parts.contains(&Ref::from_model(r))) {
                filled.again = filled.again.saturating_add(1);
            }
        }
        // A draft that waited for its server's words, and has its own here again (#3255).
        if crate::cmd::mail::check_again::words_here(m) {
            crate::cmd::mail::check_again::no_words_come(m);
        }
        if let (Some(parts), Some(held)) = (parts.as_deref_mut(), held) {
            parts.insert(id, held);
        }
    }
    (st.doubted, st.lost) = (!lost.is_empty(), lost);
    filled
}

// ---- fetching ----

/// Fetched content kept for the next time it is wanted, newest last, bounded by bytes. Keyed by
/// the content folder it came from as well as the name: one mailbox's cache answers nothing
/// about another's folder.
#[derive(Default)]
struct Cache {
    items: HashMap<(PathBuf, Ref), Arc<Vec<u8>>>,
    order: std::collections::VecDeque<(PathBuf, Ref)>,
    bytes: u64,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

impl Cache {
    fn get(&mut self, dir: &Path, r: &Ref) -> Option<Arc<Vec<u8>>> {
        let key = (dir.to_path_buf(), *r);
        let bytes = self.items.get(&key)?.clone();
        // Wanted again: it goes to the back of the line for eviction.
        if let Some(at) = self.order.iter().position(|x| *x == key) {
            self.order.remove(at);
            self.order.push_back(key);
        }
        Some(bytes)
    }

    fn put(&mut self, dir: &Path, r: Ref, bytes: Arc<Vec<u8>>) {
        let key = (dir.to_path_buf(), r);
        if r.len > CACHE_ITEM_MAX || self.items.contains_key(&key) {
            return;
        }
        while self.bytes.saturating_add(r.len) > CACHE_MAX {
            let Some(old) = self.order.pop_front() else { break };
            if self.items.remove(&old).is_some() {
                self.bytes = self.bytes.saturating_sub(old.1.len);
            }
        }
        self.bytes = self.bytes.saturating_add(r.len);
        self.order.push_back(key.clone());
        self.items.insert(key, bytes);
    }
}

/// How many bytes the cache of fetched content holds.
pub fn cached_bytes() -> u64 {
    lock(cache()).bytes
}

/// How many bytes the cache of fetched content holds of the mailbox file at `path`.
pub fn cached_bytes_of(path: &Path) -> u64 {
    let dir = blob_dir(&resolve(path));
    lock(cache()).items.iter().filter(|((d, _), _)| *d == dir).map(|((_, r), _)| r.len).sum()
}

/// Let go of everything cached (a mailbox was closed; tests).
pub fn clear_cache() {
    *lock(cache()) = Cache::default();
}

/// The content `r` of the mailbox file at `path`, from the cache or from the content folder
/// beside the file, checked against the length and SHA-256 `r` names.
pub fn fetch(path: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
    let r = Ref::from_model(r);
    let dir = blob_dir(&resolve(path));
    if let Some(bytes) = lock(cache()).get(&dir, &r) {
        return Ok(bytes);
    }
    let bytes = get(&dir, &r, &Folders::new()).or_else(|| get_moved(path, &dir, &r)).map(Arc::new).ok_or_else(|| {
        note_lost(path, &r);
        format!("the file that keeps it is missing from {} or damaged", dir.display())
    })?;
    lock(cache()).put(&dir, r, bytes.clone());
    Ok(bytes)
}

/// The content folder beside the mailbox file, as the engine's source of content that isn't in
/// memory (`crate::io::ContentSource`): what a desktop host gives its session.
#[derive(Clone, Copy, Debug, Default)]
pub struct Content;

impl ContentSource for Content {
    fn fetch(&self, mailbox: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
        fetch(mailbox, r)
    }

    fn fetch_fresh(&self, mailbox: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
        let r = Ref::from_model(r);
        let dir = blob_dir(&resolve(mailbox));
        get(&dir, &r, &Folders::new()).or_else(|| get_moved(mailbox, &dir, &r)).map(Arc::new).ok_or_else(|| {
            note_lost(mailbox, &r);
            format!("the file that keeps it is missing from {} or damaged", dir.display())
        })
    }

    fn gone(&self, mailbox: &Path, r: &ContentRef) -> bool {
        let r = Ref::from_model(r);
        let dir = blob_dir(&resolve(mailbox));
        // (Never what a pack holds: the pack may be put away, or written anew by another program.)
        let gone = pack::find(&dir, &r.hash).is_none() && absent_in(&dir, &r, &Folders::new());
        if gone {
            note_lost(mailbox, &r);
        }
        gone
    }

    fn gone_with_folder(&self, mailbox: &Path, r: &ContentRef) -> bool {
        let gone = self.gone(mailbox, r) || folder_gone(&resolve(mailbox), &Ref::from_model(r));
        if gone {
            note_lost(mailbox, &Ref::from_model(r));
        }
        gone
    }
}

/// Bring every kept part of every message of `mailbox` into memory from the content folder
/// beside the file at `path`, the same bytes shared where messages share a file. Returns how many
/// parts were brought in; a part that can't be read is an error naming its message.
pub fn load_all(path: &Path, mailbox: &mut Mailbox) -> Result<usize, String> {
    let mut got: HashMap<ContentRef, Arc<Vec<u8>>> = HashMap::new();
    let mut n = 0;
    let ids: Vec<Id> = mailbox.messages.keys().copied().collect();
    for id in ids {
        let Some(m) = mailbox.messages.get(&id) else { continue };
        if m.is_loaded() && m.header_block.is_loaded() {
            continue;
        }
        let mut m = Message::clone(m);
        let mut take = |r: &ContentRef| -> Result<Arc<Vec<u8>>, String> {
            if let Some(bytes) = got.get(r) {
                return Ok(bytes.clone());
            }
            let bytes = fetch(path, r).map_err(|e| format!("message {id}: {e}"))?;
            got.insert(*r, bytes.clone());
            Ok(bytes)
        };
        if m.body_is_kept()
            && let Some(kept) = m.kept.take()
        {
            if let Some(r) = kept.text.filter(|_| m.body.text.is_empty()) {
                m.body.text = text_of_bytes(&take(&r)?);
                n += 1;
            }
            if let Some(r) = kept.html.filter(|_| m.body.html.is_none()) {
                m.body.html = Some(text_of_bytes(&take(&r)?));
                n += 1;
            }
            if let Some(r) = kept.hidden.filter(|_| m.hidden_text.is_empty())
                && let Ok(bytes) = take(&r)
            {
                m.hidden_text = text_of_bytes(&bytes);
                n += 1;
            }
        }
        for a in &mut m.attachments {
            if let Some(r) = a.kept.filter(|_| a.data.is_empty()) {
                a.data = take(&r)?;
                n += 1;
            }
            a.kept = None;
            a.kept_meeting = None;
        }
        // An original that can't be read leaves the copy without one (#30): the message is whole
        // without it, and is written from its parts.
        if let Some(o) = m.original.as_mut()
            && let Some(r) = o.kept.filter(|_| o.data.is_empty())
        {
            match take(&r) {
                Ok(bytes) => {
                    (o.data, o.kept) = (bytes, None);
                    n += 1;
                }
                Err(e) => {
                    log::warn!("{e}: the bytes it came as are left out");
                    m.original = None;
                }
            }
        }
        // A header block that can't be read is unavailable (HS): the message is whole without
        // it, with the header lines it reads by name.
        if let Some(r) = m.header_block.kept.filter(|_| m.header_block.data.is_empty()) {
            match take(&r).map(|bytes| mailcraft_model::HeaderBlock::read(&bytes)) {
                Ok(Some(block)) => {
                    m.header_block = block;
                    n += 1;
                }
                Ok(None) => log::warn!("message {id}: its header lines are damaged and are left out"),
                Err(e) => log::warn!("{e}: its header lines are left out"),
            }
        }
        mailbox.messages.insert(id, Arc::new(m));
    }
    Ok(n)
}

/// Where the mailbox at a path keeps its content, for [`evictable`]: looked at once for the messages that are let go
/// of together.
pub struct KeptNow {
    path: PathBuf,
    file: PathBuf,
    dir: PathBuf,
    vault: Option<Arc<seal::Vault>>,
}

impl KeptNow {
    /// `None` while its content can't be read.
    pub fn of(path: &Path) -> Option<KeptNow> {
        let file = resolve(path);
        let dir = blob_dir(&file);
        let vault = seal::of_dir(&dir).ok()?;
        Some(KeptNow { path: path.to_path_buf(), file, dir, vault })
    }
}

/// Message `m` (`id` in the mailbox that is `kept` so) without the content of it that is in memory
/// and safely on disk: the parts the mailbox file names for it, as they are, which a sweep
/// leaves alone. Each becomes named on the message again, to be read when it is next wanted.
/// `None` when nothing of it can go (not saved yet, changed since, or the file is busy being
/// written: the caller doesn't wait for the disk).
pub fn evictable(kept: &KeptNow, id: Id, m: &Message) -> Option<Message> {
    let KeptNow { path, file, dir, vault } = kept;
    let shared = shared(path);
    let mut st = match shared.state.try_lock() {
        Ok(st) => st,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return None,
    };
    let st = &mut *st;
    if !st.stamp.as_ref().is_some_and(|s| s.still(file)) {
        return None;
    }
    let parts = &st.disk.as_ref()?.messages.get(&id)?.parts;
    // A part is let go of only when its file is there: a save leaves out one a virus scanner
    // refused or took away (#1311), and the copy in memory is then the only one. So it is of one
    // whose file is known to be damaged.
    let found_lost = lock(&shared.lost);
    let lost = &st.lost;
    let there = |r: &Ref| {
        !lost.contains(&r.hash)
            && !found_lost.contains(&r.hash)
            && blob_path(dir, &r.hash).is_some_and(|(sub, file)| is_content(&sub, &file, stored_len(vault.as_deref(), r.len)))
    };
    let mut lean = Message::clone(m);
    let mut kept = m.kept.as_deref().copied().unwrap_or_default();
    let mut any = false;
    if let Some(p) = parts.text
        && !m.body.text.is_empty()
        && m.body.text.len() as u64 == p.r.len
        && Ref::of(m.body.text.as_bytes()) == p.r
        && there(&p.r)
    {
        lean.body.text = String::new();
        kept.text = Some(p.r.to_model());
        any = true;
    }
    if let (Some(p), Some(html)) = (parts.html, &m.body.html)
        && html.len() as u64 == p.r.len
        && Ref::of(html.as_bytes()) == p.r
        && there(&p.r)
    {
        lean.body.html = None;
        kept.html = Some(p.r.to_model());
        any = true;
    }
    if let Some(p) = parts.hidden
        && !m.hidden_text.is_empty()
        && m.hidden_text.len() as u64 == p.r.len
        && Ref::of(m.hidden_text.as_bytes()) == p.r
        && there(&p.r)
    {
        lean.hidden_text = String::new();
        kept.hidden = Some(p.r.to_model());
        any = true;
    }
    for (a, p) in lean.attachments.iter_mut().zip(&parts.attachments) {
        let Some(p) = p else { continue };
        if a.data.is_empty() || a.data.len() as u64 != p.r.len || !there(&p.r) {
            continue;
        }
        let key = Arc::as_ptr(&a.data) as usize;
        let known = st.hashes.get(&key).filter(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(&a.data))).map(|(_, hash)| *hash);
        if known.unwrap_or_else(|| Digest::of(&a.data)) == p.r.hash {
            note_kept_meeting(a);
            a.data = Arc::default();
            a.kept = Some(p.r.to_model());
            any = true;
        }
    }
    if let (Some(p), Some(o)) = (parts.original, lean.original.as_mut())
        && !o.data.is_empty()
        && o.data.len() as u64 == p.r.len
        && there(&p.r)
        && st
            .hashes
            .get(&(Arc::as_ptr(&o.data) as usize))
            .filter(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(&o.data)))
            .map_or_else(|| Digest::of(&o.data), |(_, hash)| *hash)
            == p.r.hash
    {
        (o.data, o.kept) = (Arc::default(), Some(p.r.to_model()));
        any = true;
    }
    // (And its header block, HS.)
    let block = &lean.header_block.data;
    if let Some(p) = parts.headers
        && !block.is_empty()
        && block.len() as u64 == p.r.len
        && st
            .hashes
            .get(&(Arc::as_ptr(block) as usize))
            .filter(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(block)))
            .map_or_else(|| Digest::of(block), |(_, hash)| *hash)
            == p.r.hash
    {
        lean.header_block = mailcraft_model::HeaderBlock { data: Arc::default(), kept: Some(p.r.to_model()) };
        any = true;
    }
    if !any {
        return None;
    }
    kept.text_hash = mailcraft_model::text_hash(&lean.body.text);
    lean.kept = (!kept.is_empty()).then(|| Box::new(kept));
    Some(lean)
}

/// Bytes as text, the way a body is read back: what isn't UTF-8 is read as well as it can be.
pub fn text_of_bytes(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

// ---- saving ----

/// What a save wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    /// Bytes of the mailbox file written (0 when it already was as it should be).
    pub bytes: u64,
    /// Content files written, and their bytes.
    pub blobs: usize,
    pub blob_bytes: u64,
    /// Nothing was written: the file already holds this state, or a newer one.
    pub unchanged: bool,
    /// The mailbox file was written whole, not appended to.
    pub compacted: bool,
}

/// Save `mailbox` to the file at `path` and its content folder. An error leaves the file as it
/// was (and readable).
pub fn save(path: &Path, mailbox: &Mailbox) -> Result<Saved, String> {
    save_as_of(path, mailbox, next_seq())
}

/// [`save`], unless the file is being saved by somebody else (the background saver writing a
/// large mailbox for the first time) for longer than `wait`: then an error says so, and the file
/// is as that save leaves it. For whoever must not wait for the disk (the window).
pub fn save_within(path: &Path, mailbox: &Mailbox, wait: Duration) -> Result<Saved, String> {
    let seq = next_seq();
    let shared = shared(path);
    let deadline = Instant::now() + wait;
    let st = loop {
        match shared.state.try_lock() {
            Ok(st) => break st,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(std::sync::TryLockError::WouldBlock) => return Err(BUSY.to_string()),
        }
    };
    save_locked(st, &shared, path, mailbox, seq)
}

/// Why [`save_within`] didn't save.
pub const BUSY: &str = "the mailbox is still being saved; try again when that is done (the status bar shows how far it has got)";

fn save_as_of(path: &Path, mailbox: &Mailbox, seq: u64) -> Result<Saved, String> {
    let shared = shared(path);
    save_locked(lock(&shared.state), &shared, path, mailbox, seq)
}

fn save_locked(mut st: MutexGuard<'_, State>, shared: &Shared, path: &Path, mailbox: &Mailbox, seq: u64) -> Result<Saved, String> {
    // What was read of the file ahead of its opening is not what it says once this is written.
    st.ahead = None;
    if seq < st.newest {
        return Ok(Saved { unchanged: true, ..Saved::default() });
    }
    #[cfg(test)]
    if let Some(hook) = BEFORE_SAVE.take() {
        hook();
    }
    let file = standing(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // (Nothing of an online archive is written: it is read from its server while connected, #1818.
    // Worked out only for a save that writes, #1834 review.)
    let on_disk = mailbox.for_disk();
    let mailbox: &Mailbox = &on_disk;
    // (The header blocks of messages held in memory, an Undo step, taken through this mailbox's own
    // `Shared`: the file a link leads to has another.)
    let held = lock(&shared.held).kept_blocks();
    // (Content nobody can bring back is found missing over and over: news the first time alone.)
    for hash in lock(&shared.lost).drain() {
        if st.lost.insert(hash) {
            (st.doubted, st.look) = (true, true);
        }
    }
    let whole_from = shared.whole_from.load(Ordering::Relaxed);
    if (1..seq).contains(&whole_from) {
        // (No time has to go by since the last whole one, and an account may go without any mail.)
        st.whole_at = None;
        if let Some(d) = &mut st.disk {
            d.taken_out = true;
        }
    }
    let known = lock(places()).find(&key_of(path)).is_some();
    let new = (!known).then(|| Place::now(path, &file, true));
    let saved = write_index(&mut st, &file, mailbox, &held, &shared.progress).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(new) = new {
        is_at(path, new);
    }
    *lock(&shared.stays) = st.not_whole.as_ref().map(|n| n.why.clone());
    // (Only what was asked for before this state was taken, and not again meanwhile: an older state,
    // written whole for a reason of its own, still has the mail that was removed since.)
    if saved.compacted && (1..seq).contains(&whole_from) {
        let _ = shared.whole_from.compare_exchange(whole_from, 0, Ordering::Relaxed, Ordering::Relaxed);
    }
    st.newest = seq;
    // What the file names now needs no other protection.
    let mut ahead = lock(&shared.ahead);
    if !ahead.is_empty() {
        // Only what was asked for before this state was taken: a batch written or taken in since
        // keeps its protection until a later save names it.
        ahead.retain(|d, at| !(*at < seq && st.live.contains_key(d)));
    }
    drop(ahead);
    Ok(saved)
}

/// Save `mailbox` to `path` as one self-contained file (an export, a copy to carry somewhere),
/// written whole and atomically. Returns the bytes written.
pub fn save_single(path: &Path, mailbox: &Mailbox) -> Result<u64, String> {
    save_single_with(path, mailbox, |id| mailbox.messages.get(&id).cloned().ok_or_else(|| format!("no message with id {id}")), |_| Ok(()))
}

/// [`save_single`], fetching content only while its message is being written. The caller keeps
/// the source mailbox alive throughout the write; no fully loaded copy or whole-file buffer.
/// `replaces` has the last word once everything is written, before the file comes to stand at the
/// path it is given: an error leaves what is there as it was.
pub(crate) fn save_single_with(
    path: &Path,
    mailbox: &Mailbox,
    load: impl Fn(Id) -> Result<Arc<Message>, String>,
    replaces: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<u64, String> {
    let shared = shared(path);
    // (A copy of the mailbox holds nothing of its online archives either, #1818.)
    let on_disk = mailbox.for_disk();
    let mut st = lock(&shared.state);
    #[cfg(test)]
    if let Some(hook) = BEFORE_SAVE.take() {
        hook();
    }
    // (Told once: a link that leads elsewhere by the end is asked about where this is written.)
    let target = resolve(path);
    if let Some(leads) = leads_nowhere(path) {
        return Err(leads_to_nothing(path, &leads));
    }
    // (One that was there in this run and is gone leaves no key behind.)
    if is_gone(&target) && full_of_open(&target).is_none() {
        seal::set_file(&target, None);
    }
    // (An encrypted mailbox is never written over in the clear.)
    match vault_of(&target) {
        Ok(None) => {}
        Ok(Some(_)) => return Err(format!("{}: an encrypted mailbox is kept there; save the copy under another name", path.display())),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    let place = Place::now(path, &target, false);
    let mut file = AtomicFile::create(&target).map_err(|e| format!("{}: {e}", path.display()))?;
    // (A message `load` brings is as the mailbox in memory has it: one whose move into an online
    // archive the server hasn't made is written where `for_disk` put it back, #1834 review.)
    let placed = |id: Id| -> Result<Arc<Message>, String> {
        let m = load(id)?;
        match on_disk.message(id) {
            Some(there) if (there.account, there.folder) != (m.account, m.folder) => {
                let mut m = Arc::unwrap_or_clone(m);
                m.lies_in(there.folder, there.account, there.uid, there.synced);
                Ok(Arc::new(m))
            }
            _ => Ok(m),
        }
    };
    let bytes = export::write(&mut file, &on_disk, placed, MAX_MAILBOX_JSON).map_err(|e| format!("{}: {e}", path.display()))?;
    replaces(&target).map_err(|e| format!("{}: {e}", path.display()))?;
    file.commit().map_err(|e| format!("{}: {e}", path.display()))?;
    // The file is another one now: nothing known about the old one holds, and a state of it
    // still waiting to be written has had its turn.
    let (pins, named_before) = (std::mem::take(&mut st.pins), std::mem::take(&mut st.named_before));
    *st = State { newest: next_seq(), swept: st.swept, pins, named_before, ..State::default() };
    // (Of the mailbox that is open by it, it is known already.)
    if !lock(places()).own(&key_of(path)).is_some_and(|(_, place)| place.open) {
        is_at(path, place);
    }
    Ok(bytes)
}

/// The content files message `m` names as it would be saved: what it keeps on disk, and what of
/// it in memory is large enough to go outside (#143: what goes when it is let go of).
/// (Its header block among them, though it is kept in a pack, #1376: [`forget_due`] writes over it
/// there.)
pub fn content_names(id: Id, m: &Arc<Message>) -> Vec<ContentRef> {
    let Ok(prepared) = prepare(id, m, &mut HashMap::new(), None) else { return Vec::new() };
    prepared.parts.all().map(|p| ContentRef { sha256: p.r.hash.0, len: p.r.len }).collect()
}

/// What a message comes to in the mailbox file: itself without the content that goes outside,
/// and the names of that content. Its header block goes into a pack through `pack` (#1376), as
/// soon as it is worked out, so that its record names where it is; without one (only the names
/// are wanted) nothing is written.
fn prepare(
    id: Id,
    m: &Arc<Message>,
    hashes: &mut HashMap<usize, (Weak<Vec<u8>>, Digest)>,
    pack: Option<&mut pack::Writer>,
) -> Result<Prepared, String> {
    let outside = |bytes: &[u8]| (bytes.len() > INLINE_MAX).then(|| Part { r: Ref::of(bytes), held: true });
    let on_disk = |r: &ContentRef| Part { r: Ref::from_model(r), held: false };
    // Content that stayed on disk when the mailbox was opened (or couldn't be read then) keeps
    // the name the message carries for it, as long as the message still shows what was put in
    // the content's place: nothing (or the notice) for its text, no HTML beside that, an empty
    // file. A text written anew is new content, and the HTML that went with the old one goes.
    let kept = m.kept.as_deref();
    let placeholder = m.body.text.is_empty() || m.body.text == UNAVAILABLE;
    // The text is the one kept outside when it is a placeholder for it: then the HTML goes with
    // it still, whatever the placeholder says (a read that failed puts the notice there).
    let text_kept = kept.and_then(|k| k.text.as_ref()).filter(|_| placeholder);
    let same_text = text_kept.is_some() || kept.is_some_and(|k| k.same_text(&m.body.text));
    let mut parts = Parts {
        text: text_kept.map(on_disk).or_else(|| outside(m.body.text.as_bytes())),
        html: match &m.body.html {
            None => kept.filter(|_| same_text).and_then(|k| k.html.as_ref()).map(on_disk),
            Some(html) => outside(html.as_bytes()),
        },
        // What the sender hid goes with the HTML it was read from.
        hidden: if m.hidden_text.is_empty() {
            kept.filter(|_| same_text).and_then(|k| k.hidden.as_ref()).map(on_disk)
        } else {
            outside(m.hidden_text.as_bytes())
        },
        attachments: Vec::new(),
        original: None,
        headers: None,
        headers_at: None,
    };
    // A file's bytes are hashed once while the same bytes are in memory: a save after a read mark
    // doesn't hash every attachment and original again.
    let mut held = |data: &Arc<Vec<u8>>| {
        (data.len() > INLINE_MAX).then(|| {
            let key = Arc::as_ptr(data) as usize;
            let known = hashes.get(&key).filter(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(data))).map(|(_, hash)| *hash);
            let hash = known.unwrap_or_else(|| {
                let hash = Digest::of(data);
                hashes.insert(key, (Arc::downgrade(data), hash));
                hash
            });
            Part { r: Ref { hash, len: data.len() as u64 }, held: true }
        })
    };
    for a in m.attachments.iter().take(MAX_PARTS) {
        let was = a.kept.as_ref().filter(|_| a.data.is_empty()).map(on_disk);
        parts.attachments.push(was.or_else(|| held(&a.data)));
    }
    // The bytes it came as (#30): what stayed on disk keeps its name, as an attachment does.
    parts.original = m.original.as_ref().and_then(|o| match o.kept.as_ref().filter(|_| o.data.is_empty()) {
        Some(r) => Some(on_disk(r)),
        None => held(&o.data),
    });
    // The header lines nothing reads by name (HS): what stayed on disk keeps its name; a block in
    // memory goes outside as an attachment does, a small one stays in the record.
    let block = &m.header_block;
    parts.headers = match block.kept.as_ref().filter(|_| block.data.is_empty()) {
        Some(r) => Some(on_disk(r)),
        None => held(&block.data),
    };
    // Into a pack (#1376), unless it can't be had: then it stays named as it was.
    if let (Some(p), Some(pack)) = (parts.headers, pack) {
        let bytes = p.held.then_some(block.data.as_slice());
        parts.headers_at =
            pack.place(&p.r, bytes).map_err(|e| format!("message {id}: its header lines couldn't be written beside the mailbox ({e})"))?;
    }
    if parts.attachments.iter().all(Option::is_none) {
        parts.attachments.clear();
    }
    let mut lean = Message::clone(m);
    if parts.text.is_some() {
        lean.body.text = String::new();
    }
    if parts.html.is_some() {
        lean.body.html = None;
    }
    if parts.hidden.is_some() {
        lean.hidden_text = String::new();
    }
    let nothing: Arc<Vec<u8>> = Arc::default();
    for (a, part) in lean.attachments.iter_mut().zip(&parts.attachments) {
        if part.is_some() {
            note_kept_meeting(a);
            a.data = nothing.clone();
        }
    }
    if let (Some(o), Some(_)) = (lean.original.as_mut(), parts.original) {
        o.data = nothing.clone();
    } else if !m.has_original() {
        lean.original = None;
    }
    if parts.headers.is_some() {
        lean.header_block = mailcraft_model::HeaderBlock::default();
    }
    let json = serde_json::to_vec(&lean).map_err(|e| e.to_string())?;
    let refs = if parts.is_empty() { Vec::new() } else { parts.json().into_bytes() };
    let fp = index::put_fp((Coll::Message, id), &json, &refs).map_err(io_error)?;
    Ok(Prepared { of: Arc::downgrade(m), fp, parts, json, refs })
}

/// Remember what the message list's marks need to know before putting the bytes on disk.
pub(crate) fn note_kept_meeting(a: &mut mailcraft_model::Attachment) {
    if !a.data.is_empty() {
        a.kept_meeting = crate::columns::meeting_mail(a);
    }
}

/// A mailbox file never names content that isn't beside it: a part whose bytes aren't in memory
/// (it stayed on disk when the mailbox was opened) must be in this file's folder, which it is
/// when the file already names it (`live`), else when its file is there. A message carried over
/// from a mailbox kept elsewhere, with its content still there, is refused with why. Content
/// this file named before (`named_before`) is this mailbox's: should its file be gone (taken by
/// a sweep before an Undo brought back a message that names it), the message is saved naming
/// it all the same, and says its content is unavailable when the mailbox is next opened, rather
/// than every later save failing.
fn on_disk_here(id: Id, parts: &Parts, st: &State, dir: &Path, folders: &Folders) -> Result<(), String> {
    // (A header block that is gone is unavailable, never a save refused: the message has the lines
    // it reads by name, #1376. Told by the field it is kept in, never by its bytes: an attachment
    // may hold the very same ones, and is checked like any other, #1399.)
    for (is_headers, p) in parts.all_with_kind().filter(|(_, p)| !p.held && !st.live.contains_key(&p.r.hash)) {
        if is_headers {
            continue;
        }
        if present(dir, &p.r, folders) {
            continue;
        }
        if st.named_before.contains(&p.r.hash) {
            log::warn!("message {id}: some of its content is missing from the mailbox's content folder; it is kept named");
        } else {
            return Err(format!(
                "message {id}: its content isn't in this mailbox's folder (it was opened from another mailbox); save the mailbox where it was opened, or save it as one file first"
            ));
        }
    }
    Ok(())
}

/// A message worked out ([`prepare`]): its record's JSON and content names, and what to remember
/// of it.
struct Prepared {
    of: Weak<Message>,
    fp: Fp,
    parts: Parts,
    json: Vec<u8>,
    refs: Vec<u8>,
}

/// The mailbox without the items kept in records of their own, as its rest record has it.
fn rest_json(mailbox: &Mailbox) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    mailbox.serialize(Shell(&mut serde_json::Serializer::new(&mut out))).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The fields of a mailbox kept in records of their own.
const ITEMS: [&str; 4] = ["messages", "contacts", "events", "tasks"];

/// Writes a mailbox as the model does, with each field of [`ITEMS`] an empty map and this form's
/// format number: what a copy without its items would come to, without copying the items (half a
/// million of them, at every save).
struct Shell<S>(S);

/// The mailbox fields as [`Shell`] writes them.
struct ShellStruct<S>(S);

/// An empty map.
struct Empty;

impl Serialize for Empty {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serde::ser::SerializeMap::end(s.serialize_map(Some(0))?)
    }
}

fn not_a_mailbox<E: serde::ser::Error>() -> E {
    E::custom("only a mailbox is written this way")
}

/// The methods of [`Shell`] for what isn't a struct: a mailbox is one.
macro_rules! not_a_mailbox {
    ($($name:ident($($arg:ty),*) -> $out:ty;)*) => {
        $(fn $name(self, $(_: $arg),*) -> Result<$out, S::Error> { Err(not_a_mailbox()) })*
    };
}

impl<S: serde::Serializer> serde::Serializer for Shell<S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = serde::ser::Impossible<S::Ok, S::Error>;
    type SerializeTuple = serde::ser::Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = serde::ser::Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = serde::ser::Impossible<S::Ok, S::Error>;
    type SerializeMap = serde::ser::Impossible<S::Ok, S::Error>;
    type SerializeStruct = ShellStruct<S::SerializeStruct>;
    type SerializeStructVariant = serde::ser::Impossible<S::Ok, S::Error>;

    fn serialize_struct(self, name: &'static str, len: usize) -> Result<Self::SerializeStruct, S::Error> {
        Ok(ShellStruct(self.0.serialize_struct(name, len)?))
    }

    not_a_mailbox! {
        serialize_bool(bool) -> S::Ok;
        serialize_i8(i8) -> S::Ok;
        serialize_i16(i16) -> S::Ok;
        serialize_i32(i32) -> S::Ok;
        serialize_i64(i64) -> S::Ok;
        serialize_u8(u8) -> S::Ok;
        serialize_u16(u16) -> S::Ok;
        serialize_u32(u32) -> S::Ok;
        serialize_u64(u64) -> S::Ok;
        serialize_f32(f32) -> S::Ok;
        serialize_f64(f64) -> S::Ok;
        serialize_char(char) -> S::Ok;
        serialize_str(&str) -> S::Ok;
        serialize_bytes(&[u8]) -> S::Ok;
        serialize_none() -> S::Ok;
        serialize_unit() -> S::Ok;
        serialize_unit_struct(&'static str) -> S::Ok;
        serialize_unit_variant(&'static str, u32, &'static str) -> S::Ok;
        serialize_seq(Option<usize>) -> Self::SerializeSeq;
        serialize_tuple(usize) -> Self::SerializeTuple;
        serialize_tuple_struct(&'static str, usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(&'static str, u32, &'static str, usize) -> Self::SerializeTupleVariant;
        serialize_map(Option<usize>) -> Self::SerializeMap;
        serialize_struct_variant(&'static str, u32, &'static str, usize) -> Self::SerializeStructVariant;
    }

    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<S::Ok, S::Error> {
        Err(not_a_mailbox())
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, _: &T) -> Result<S::Ok, S::Error> {
        Err(not_a_mailbox())
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _: &'static str, _: u32, _: &'static str, _: &T) -> Result<S::Ok, S::Error> {
        Err(not_a_mailbox())
    }
}

impl<S: serde::ser::SerializeStruct> serde::ser::SerializeStruct for ShellStruct<S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: ?Sized + Serialize>(&mut self, key: &'static str, value: &T) -> Result<(), S::Error> {
        match key {
            "version" => self.0.serialize_field(key, &INDEX_VERSION),
            _ if ITEMS.contains(&key) => self.0.serialize_field(key, &Empty),
            _ => self.0.serialize_field(key, value),
        }
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), S::Error> {
        self.0.skip_field(key)
    }

    fn end(self) -> Result<S::Ok, S::Error> {
        self.0.end()
    }
}

/// How the contacts, events or tasks differ from what the file says of them.
struct Changes<T> {
    /// Records to write: each item's entry once they are.
    put: Vec<(Id, Entry<T>)>,
    /// Items as the file says them, in another copy in memory.
    relink: Vec<(Id, Weak<T>)>,
    gone: Vec<Id>,
}

/// What a save appends, worked out against what the file says ([`delta`]).
struct Delta<'m> {
    /// The records and their commit, to append in one write.
    group: Vec<u8>,
    /// What the save after this one follows, in an encrypted mailbox's file.
    chain: Option<seal::Chain>,
    /// What the file's saves come to with this one.
    trail: index::Trail,
    records: u32,
    /// Content to write first.
    wanted: HashMap<Ref, &'m [u8]>,
    messages: Vec<(Id, Msg)>,
    /// Messages as the file says them, in another copy in memory, and which of their parts it holds.
    relink: Vec<(Id, Weak<Message>, Parts)>,
    gone: Vec<Id>,
    contacts: Changes<Contact>,
    events: Changes<Event>,
    tasks: Changes<Task>,
    rest: Option<(Fp, u64)>,
}

fn io_error(e: std::io::Error) -> String {
    e.to_string()
}

/// Walk `now` and `was` side by side, both in the order of their ids: `each` is given every item
/// of `now` with what `was` has under its id. Returns the ids only `was` has, in order.
fn walk<'a, 'b, A: 'a, B>(
    now: impl IntoIterator<Item = (&'a Id, &'a A)>,
    was: &'b BTreeMap<Id, B>,
    mut each: impl FnMut(&'a Id, &'a A, Option<&'b B>) -> Result<(), String>,
) -> Result<Vec<Id>, String> {
    let mut old = was.iter().peekable();
    let mut gone = Vec::new();
    for (id, item) in now {
        while let Some((before, _)) = old.next_if(|(other, _)| *other < id) {
            gone.push(*before);
        }
        let same = old.next_if(|(other, _)| *other == id).map(|(_, b)| b);
        each(id, item, same)?;
    }
    gone.extend(old.map(|(id, _)| *id));
    Ok(gone)
}

/// Work out what `mailbox` changed since the file said `d`: an item that is the one the file
/// says costs a step of a walk; any other is worked out and compared with what the file says.
fn delta<'m>(st: &mut State, path: &Path, mailbox: &'m Mailbox, d: &Disk, pack: &mut pack::Writer, progress: &Progress) -> Result<Delta<'m>, String> {
    let (dir, folders) = (blob_dir(path), Folders::new());
    progress.begin(SaveStage::Messages, mailbox.messages.len());
    let vault = seal::of_file(path);
    if vault.is_some() != d.chain.is_some() {
        return Err(SEALED_ELSEWHERE.into());
    }
    let (mut group, chain) = index::Log::appended(Vec::new(), &d.trail, vault.as_deref().zip(d.chain.as_ref())).map_err(io_error)?;
    let mut records = 0u32;
    let (mut wanted, mut messages, mut relink) = (HashMap::new(), Vec::new(), Vec::new());
    let gone = walk(&mailbox.messages, &d.messages, |id, m, was| {
        progress.step();
        if let Some(w) = was.filter(|w| w.entry.is(m)) {
            if st.look {
                for (r, bytes) in w.parts.content(m) {
                    if st.to_write(&r, &dir, &folders) {
                        wanted.entry(r).or_insert(bytes);
                    }
                }
            }
            return Ok(());
        }
        let p = prepare(*id, m, &mut st.hashes, Some(&mut *pack))?;
        // (Before the record is compared: a message whose lost content came again may read just as
        // the file has it.)
        for (r, bytes) in p.parts.content(m) {
            if st.to_write(&r, &dir, &folders) {
                wanted.entry(r).or_insert(bytes);
            }
        }
        if was.is_some_and(|w| w.entry.fp == p.fp) {
            relink.push((*id, p.of, p.parts));
            return Ok(());
        }
        on_disk_here(*id, &p.parts, st, &dir, &folders)?;
        let (size, _) = index::put(&mut group, (Coll::Message, *id), &p.json, &p.refs).map_err(io_error)?;
        records = records.saturating_add(1);
        messages.push((*id, Msg { entry: Entry { of: p.of, fp: p.fp, size }, parts: p.parts }));
        Ok(())
    })?;
    for id in &gone {
        index::delete(&mut group, (Coll::Message, *id)).map_err(io_error)?;
        records = records.saturating_add(1);
    }
    let contacts = changes(&mailbox.contacts, Coll::Contact, &d.contacts, &mut group, &mut records)?;
    let events = changes(&mailbox.events, Coll::Event, &d.events, &mut group, &mut records)?;
    let tasks = changes(&mailbox.tasks, Coll::Task, &d.tasks, &mut group, &mut records)?;
    let rest_json = rest_json(mailbox)?;
    let fp = index::rest_fp(&rest_json).map_err(io_error)?;
    let rest = if fp == d.rest.0 {
        None
    } else {
        records = records.saturating_add(1);
        Some((fp, index::rest(&mut group, &rest_json).map_err(io_error)?.0))
    };
    if records > 0 {
        index::commit(&mut group, records).map_err(io_error)?;
    }
    Ok(Delta { group: group.out, chain, trail: group.trail, records, wanted, messages, relink, gone, contacts, events, tasks, rest })
}

/// [`delta`] for the contacts, events or tasks.
fn changes<T: Serialize>(
    map: &BTreeMap<Id, Arc<T>>,
    coll: Coll,
    was: &BTreeMap<Id, Entry<T>>,
    group: &mut impl index::Sink,
    records: &mut u32,
) -> Result<Changes<T>, String> {
    let (mut put, mut relink) = (Vec::new(), Vec::new());
    let gone = walk(map, was, |id, item, old| {
        if old.is_some_and(|e| e.is(item)) {
            return Ok(());
        }
        let json = serde_json::to_vec(&**item).map_err(|e| e.to_string())?;
        let fp = index::put_fp((coll, *id), &json, b"").map_err(io_error)?;
        if old.is_some_and(|e| e.fp == fp) {
            relink.push((*id, Arc::downgrade(item)));
            return Ok(());
        }
        let (size, _) = index::put(group, (coll, *id), &json, b"").map_err(io_error)?;
        *records = records.saturating_add(1);
        put.push((*id, Entry { of: Arc::downgrade(item), fp, size }));
        Ok(())
    })?;
    for id in &gone {
        index::delete(group, (coll, *id)).map_err(io_error)?;
        *records = records.saturating_add(1);
    }
    Ok(Changes { put, relink, gone })
}

/// Make `d` say what the file says once `delta`'s records are written.
fn apply(d: &mut Disk, st: &mut State, delta: Delta<'_>) {
    let State { live, pins, named_before, .. } = st;
    for (id, of, parts) in delta.relink {
        if let Some(m) = d.messages.get_mut(&id) {
            (m.entry.of, m.parts) = (of, parts);
        }
    }
    for (id, m) in delta.messages {
        hold(live, &m.parts);
        d.live = d.live.saturating_add(m.entry.size);
        if let Some(old) = d.messages.insert(id, m) {
            pins.add(&old.entry.of);
            release(live, &old.parts, named_before);
            d.live = d.live.saturating_sub(old.entry.size);
        }
    }
    d.taken_out |= !delta.gone.is_empty();
    for id in delta.gone {
        if let Some(old) = d.messages.remove(&id) {
            pins.add(&old.entry.of);
            release(live, &old.parts, named_before);
            d.live = d.live.saturating_sub(old.entry.size);
        }
    }
    apply_changes(&mut d.contacts, &mut d.live, delta.contacts);
    apply_changes(&mut d.events, &mut d.live, delta.events);
    apply_changes(&mut d.tasks, &mut d.live, delta.tasks);
    if let Some(rest) = delta.rest {
        d.live = d.live.saturating_sub(d.rest.1).saturating_add(rest.1);
        d.rest = rest;
    }
}

fn apply_changes<T>(entries: &mut BTreeMap<Id, Entry<T>>, live: &mut u64, changes: Changes<T>) {
    for (id, of) in changes.relink {
        if let Some(e) = entries.get_mut(&id) {
            e.of = of;
        }
    }
    for (id, e) in changes.put {
        *live = live.saturating_add(e.size);
        if let Some(old) = entries.insert(id, e) {
            *live = live.saturating_sub(old.size);
        }
    }
    for id in changes.gone {
        if let Some(old) = entries.remove(&id) {
            *live = live.saturating_sub(old.size);
        }
    }
}

/// Write the content files `wanted` that aren't there yet into the folder beside `path`.
/// One found missing before ([`State::lost`]) is written over a file that isn't it ([`put_over`]).
/// What the mailbox file names already is written again as far as it can be: the save says nothing
/// new of it, and doesn't fail for it.
fn write_content(st: &mut State, path: &Path, wanted: &HashMap<Ref, &[u8]>, saved: &mut Saved, progress: &Progress) -> Result<(), String> {
    if wanted.is_empty() {
        return Ok(());
    }
    progress.begin(SaveStage::Content, wanted.len());
    let wanted: Vec<(Ref, &[u8])> = wanted.iter().map(|(r, bytes)| (*r, *bytes)).collect();
    // The folder beside the mailbox file, and no more: a mailbox isn't saved to a place that
    // isn't there.
    let dir = blob_dir(path);
    if let Err(e) = make_dir(&dir)
        && !dir.is_dir()
    {
        if wanted.iter().all(|(r, _)| st.live.contains_key(&r.hash)) {
            log::warn!("{}: {} content files are missing and can't be written again ({e})", dir.display(), wanted.len());
            st.repairs.stopped = true;
            return Ok(());
        }
        return Err(format!("{}: {e}", dir.display()));
    }
    let State { live, lost, repairs, .. } = st;
    // (A folder that can't be written to is waited for once, not for every file.)
    let stopped = AtomicBool::new(false);
    let done = fan_out(wanted.len(), |i| {
        let done = wanted.get(i).and_then(|(r, bytes)| {
            let again = live.contains_key(&r.hash);
            if again && stopped.load(Ordering::Relaxed) {
                return None;
            }
            let done = put_over(&dir, r, bytes, lost.contains(&r.hash));
            if again && done.as_ref().is_err_and(|e| !refused_by_scanner(&dir, r, e)) {
                stopped.store(true, Ordering::Relaxed);
            }
            Some(done)
        });
        progress.step();
        done
    });
    if stopped.into_inner() {
        log::warn!("{}: content files are missing and can't all be written again", dir.display());
        repairs.stopped = true;
    }
    for (result, (r, _)) in done.into_iter().zip(&wanted) {
        let result = result.flatten();
        if matches!(result, Some(Ok(_))) && lost.contains(&r.hash) {
            repairs.done.push(r.hash);
        }
        match result {
            Some(Ok(true)) => {
                saved.blobs += 1;
                saved.blob_bytes += r.len;
            }
            Some(Ok(false)) => {}
            // A virus scanner took the file away as it was written, or refuses it: that one part is left out
            // (it reads as unavailable, like any missing content) and the rest of the mailbox is
            // saved, rather than every save failing for as long as the message is open.
            Some(Err(e)) if refused_by_scanner(&dir, r, &e) => {
                let name = disk_name(&dir, &r.hash).map(|n| n.hex()).unwrap_or_default();
                log::warn!("content file {name}: refused or removed by a virus scanner as it was written ({e}); that part is left out");
            }
            Some(Err(_)) | None if live.contains_key(&r.hash) => {}
            Some(Err(e)) if folder_within(&dir, &dir).is_err() => return Err(format!("{}: {e}", dir.display())),
            Some(Err(e)) => return Err(format!("content file {}: {e}", disk_name(&dir, &r.hash).map(|n| n.hex()).unwrap_or_default())),
            None => return Err("the content couldn't be written".into()),
        }
    }
    Ok(())
}

/// Whether writing the content `r` under `dir` failed because something on this computer (a
/// virus scanner) refused it or took it away: Windows says so (`ERROR_VIRUS_INFECTED`,
/// `ERROR_VIRUS_DELETED`), or the file went while its folder stayed, after [`put`] tried twice,
/// or Windows still said "access denied" for this one file after [`put`] waited for it while a
/// file of another name can be made beside it (Bitdefender refuses what it flags that way, #1311).
/// Anything else (a full disk, a folder that went or that can't be written to) still fails the save.
fn refused_by_scanner(dir: &Path, r: &Ref, e: &std::io::Error) -> bool {
    const VIRUS_INFECTED: i32 = 225;
    const VIRUS_DELETED: i32 = 226;
    if cfg!(windows) && matches!(e.raw_os_error(), Some(VIRUS_INFECTED | VIRUS_DELETED)) {
        return true;
    }
    if cfg!(windows) && e.kind() == std::io::ErrorKind::PermissionDenied {
        return blob_path(dir, &r.hash).is_some_and(|(_, file)| {
            // Something else at its name (a folder) is no scanner.
            if fs::symlink_metadata(&file).is_ok_and(|m| !m.is_file()) {
                return false;
            }
            let probe = temp_beside(&file);
            let made = create_private(&probe).is_ok();
            let _ = fs::remove_file(&probe);
            made
        });
    }
    e.kind() == std::io::ErrorKind::NotFound && blob_path(dir, &r.hash).is_some_and(|(sub, _)| sub.is_dir())
}

#[cfg(test)]
thread_local! {
    /// For a test: run once, right before the mailbox file is added to.
    static BEFORE_APPEND: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The same, right before a save looks where the mailbox is to be written.
    static BEFORE_SAVE: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The same, between the look whether anything is at a new place and that place being noted.
    static BEFORE_PLACE: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The same, between reading a mailbox file and noting that it is open.
    static BEFORE_OPENED: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The same, once a mailbox's folder was found moved, before that is noted.
    static BEFORE_MOVED: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// The same, when a whole save has written the content, before the file as it was is kept.
    static BEFORE_KEEPING: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
    /// How many times a folder was looked through for one that was moved ([`found_again`]).
    static SOUGHT: Cell<usize> = const { Cell::new(0) };
}

/// Append `group` to the mailbox file at `path`, which must be `at` bytes long, flushed to the
/// disk. A write that fails is taken back as far as it can be (what is left of it is closed by
/// no commit, and isn't read).
fn append(path: &Path, at: u64, group: &[u8]) -> Result<(), NotAppended> {
    #[cfg(test)]
    if let Some(hook) = BEFORE_APPEND.take() {
        hook();
    }
    let refused = |error| NotAppended { error, untouched: true };
    let mut f = open_own(path, |o| o.append(true)).map_err(refused)?;
    if f.metadata().map_err(refused)?.len() != at {
        return Err(refused(std::io::Error::other("the mailbox file changed while it was being saved")));
    }
    let written = f.write_all(group).and_then(|()| f.sync_data());
    if written.is_err() {
        let _ = f.set_len(at).and_then(|()| f.sync_data());
    }
    written.map_err(|error| NotAppended { error, untouched: false })
}

/// Why [`append`] didn't, and whether the file was left as it was found.
struct NotAppended {
    error: std::io::Error,
    untouched: bool,
}

/// Keep the file at `path` as it is under `<file>.<what>` (or `.<what>-2` and so on when that is
/// taken) before it is written over: a second name for the same file where the system has them,
/// a copy otherwise. Returns where it went.
fn keep_aside(path: &Path, what: &str) -> std::io::Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    for n in 1..=100 {
        let mut aside = name.clone();
        aside.push(if n == 1 { format!(".{what}") } else { format!(".{what}-{n}") });
        let aside = path.with_file_name(aside);
        if fs::symlink_metadata(&aside).is_ok() {
            continue;
        }
        if second_name(path, &aside).is_err() {
            let mut from = open_own(path, |o| o.read(true))?;
            let mut to = create_private(&aside)?;
            std::io::copy(&mut from, &mut to).and_then(|_| to.sync_all()).inspect_err(|_| {
                let _ = fs::remove_file(&aside);
            })?;
        }
        sync_dir_of(&aside);
        return Ok(aside);
    }
    Err(std::io::Error::other("too many files kept aside already"))
}

/// Why a save wasn't written: the file would be one a later open refuses.
fn too_big_to_open(len: u64) -> String {
    format!("the mailbox file would be {} MB, more than MailCraft opens ({} GB); nothing was written", len >> 20, MAX_INDEX >> 30)
}

fn write_index(st: &mut State, path: &Path, mailbox: &Mailbox, held: &[Ref], progress: &Progress) -> Result<Saved, String> {
    st.repairs = Repairs::default();
    let saved = write_index_once(st, path, mailbox, held, progress);
    let repairs = std::mem::take(&mut st.repairs);
    if saved.is_ok() {
        for hash in &repairs.done {
            st.lost.remove(hash);
        }
        // (Also when it only wrote what a message has again since the mailbox was opened: that
        // message is taken for saved from here, and only a look finds what of it is not.)
        st.look = repairs.stopped;
    }
    // What was worked out of attachments no longer in memory is no use to anybody.
    st.hashes.retain(|_, (of, _)| of.strong_count() > 0);
    saved
}

fn write_index_once(st: &mut State, path: &Path, mailbox: &Mailbox, held: &[Ref], progress: &Progress) -> Result<Saved, String> {
    // An encrypted mailbox whose key isn't here is never written over, nor is one that changed form
    // since: what is in memory names content of the form it was opened in.
    let kept_as = vault_of(path)?.map(|v| v.id());
    if st.kept_as.is_some_and(|was| was != kept_as) {
        return Err(SEALED_ELSEWHERE.into());
    }
    st.kept_as = Some(kept_as);
    // What the file's bytes were when it was opened, while that is still being worked out:
    // every save waits for it.
    if let Some(stamp) = &mut st.stamp {
        stamp.sum.settle();
    }
    // Somebody else wrote the file since: what it names now is theirs to say, and what it named
    // before may be swept any time. What they wrote is kept aside before it is written over.
    let ours = st.stamp.as_mut().is_some_and(|s| s.ours(path));
    let changed = (st.stamp.is_some() || st.owed == Some(Keep::Changed)) && !ours && path.exists();
    if !ours {
        let State { live, named_before, .. } = &mut *st;
        named_before.extend(live.drain().map(|(hash, _)| hash));
        st.stamp = None;
        st.disk = None;
        st.legacy = None;
        st.streamed = false;
        // Nor are the packs it names those known here (it may have written a fresh one and
        // removed the one known): where its blocks are is read from it (#1376).
        if changed {
            refresh_packs(path);
        }
    }
    if ours && st.loaded.as_ref().is_some_and(|loaded| loaded.is(mailbox)) {
        return if st.look { write_again(st, path, mailbox, progress) } else { Ok(Saved { unchanged: true, ..Saved::default() }) };
    }
    let opened = st.loaded.take();
    let prior = st.disk.take();
    let keep = if changed {
        Some(Keep::Changed)
    } else if matches!(prior, Some(Disk { tail: Tail::Bytes(_), .. })) {
        Some(Keep::Damaged)
    } else {
        st.legacy.map(|v| if st.streamed { Keep::Streamed(v) } else { Keep::Legacy(v) })
    };
    // (Until a save did so.)
    st.owed = keep.or(st.owed).filter(|_| path.exists());
    let keep = st.owed;
    let mut d = match prior {
        Some(d) if d.appendable() && !d.old => d,
        prior => {
            pin_replaced(st, prior.as_ref(), opened.as_ref(), mailbox);
            let pinned = pinned_blocks(st, held);
            let live = pack_live(&blob_dir(path), prior.as_ref(), mailbox, &pinned);
            return compact(st, path, mailbox, keep, live, &pinned, progress);
        }
    };
    let mut writer = pack::Writer::appending(&blob_dir(path));
    let mut delta = match delta(st, path, mailbox, &d, &mut writer, progress) {
        Ok(delta) => delta,
        Err(e) => {
            st.disk = Some(d);
            return Err(e);
        }
    };
    // The content first: a mailbox file never names what isn't on disk yet. (The header blocks
    // went into their pack as the records were worked out, and are flushed here.)
    let mut saved = Saved::default();
    if let Err(e) = write_content(st, path, &delta.wanted, &mut saved, progress) {
        st.disk = Some(d);
        return Err(e);
    }
    if delta.records > 0
        && let Err(e) = writer.sync()
    {
        st.disk = Some(d);
        return Err(format!("{}: the header lines couldn't be written ({e})", blob_dir(path).display()));
    }
    let group = std::mem::take(&mut delta.group);
    let records = delta.records;
    let (chain, trail) = (delta.chain.take(), delta.trail.clone());
    apply(&mut d, st, delta);
    if records > 0 {
        (d.chain, d.trail) = (chain, trail);
    }
    own::note(path, &d.trail, Some(mailbox));
    if records == 0 {
        own::written(path, &d.trail);
        st.disk = Some(d);
        saved.unchanged = saved.blobs == 0;
        return without_the_removed(st, path, mailbox, held, progress, saved);
    }
    // When what was appended outgrows what the file says, or would pass what is opened, it is
    // written whole instead (which refuses only when the mailbox itself is too big to open); so
    // is it when the pack of header blocks holds mostly what nothing names (#1376), which the
    // whole rewrite gives back.
    d.len = d.len.saturating_add(group.len() as u64);
    let dir = blob_dir(path);
    // (A look at the pack's length, and only past the slack a walk through what the file names,
    // each block taken as often as it is named: never more than is there, and quick.)
    // (What this save took out is held by an Undo step from here: `apply` pinned it.)
    let pinned = pinned_blocks(st, held);
    let mut live = None;
    let wasteful = pack::current(&dir).is_some_and(|n| {
        let len = pack::len(&dir, n);
        len > pack::PACK_SLACK && {
            let live = *live.get_or_insert_with(|| pack_live(&dir, Some(&d), mailbox, &pinned));
            len.saturating_sub(live) > pack::PACK_SLACK && len.saturating_sub(live) > live
        }
    });
    if d.outgrown() || d.len > MAX_INDEX || wasteful {
        // What this save put into the pack is flushed and known: the whole rewrite names it there
        // rather than writing it again.
        let _ = writer.done();
        let live = live.unwrap_or_else(|| pack_live(&dir, Some(&d), mailbox, &pinned));
        return compact(st, path, mailbox, None, live, &pinned, progress).map(|whole| Saved {
            blobs: saved.blobs + whole.blobs,
            blob_bytes: saved.blob_bytes + whole.blob_bytes,
            ..whole
        });
    }
    if let Err(e) = append(path, d.len.saturating_sub(group.len() as u64), &group) {
        // What the file holds now is for the next save to find out: it writes it whole, and keeps what
        // somebody else wrote.
        if e.untouched && st.stamp.take().is_some_and(|mut s| !s.ours(path)) {
            st.owed = Some(Keep::Changed);
        }
        st.stamp = None;
        let e = e.error;
        return Err(e.to_string());
    }
    let sum = st.stamp.take().and_then(|s| s.sum.take()).map(|mut sum| {
        sum.update(&group);
        sum
    });
    st.stamp = Stamp::of(path, d.len, sum);
    own::written(path, &d.trail);
    st.disk = Some(d);
    // (A header block moves into a pack only at a whole rewrite: nothing to remove here.)
    let _ = writer.done();
    saved.bytes = group.len() as u64;
    without_the_removed(st, path, mailbox, held, progress, saved)
}

/// The file says all of `mailbox` (`saved`), but may hold mail that was removed, which is to be read
/// nowhere: it is written whole then, when that is due. One that can't be (a full disk) stays as it
/// is, and nothing more is written to it here: what this save had to say is on the disk already.
fn without_the_removed(st: &mut State, path: &Path, mailbox: &Mailbox, held: &[Ref], progress: &Progress, saved: Saved) -> Result<Saved, String> {
    let Some(live) = st.disk.as_ref().filter(|d| d.taken_out).map(|d| d.live) else { return Ok(saved) };
    let waits = st.whole_at.is_some_and(|at| at.elapsed() < whole_again_after(live));
    if waits || st.not_whole.as_ref().is_some_and(|n| n.at.elapsed() < n.pause(live)) {
        return Ok(saved);
    }
    let pinned = pinned_blocks(st, held);
    let pack_live = pack_live(&blob_dir(path), st.disk.as_ref(), mailbox, &pinned);
    match compact(st, path, mailbox, None, pack_live, &pinned, progress) {
        Ok(whole) => Ok(Saved { blobs: saved.blobs + whole.blobs, blob_bytes: saved.blob_bytes + whole.blob_bytes, ..whole }),
        // (Its place was exchanged meanwhile: that stops the save, and nothing goes there.)
        Err(why) if is_exchanged(path) => Err(why),
        // (Somebody else's file is there now, or none: what was added went with the one before. The save
        // isn't done, and the next one keeps theirs aside and writes everything.)
        Err(why) if st.stamp.as_mut().is_some_and(|s| !s.ours(path)) => Err(why),
        Err(why) => {
            log::warn!("{}: removed mail stays in the file until it can be written whole ({why})", path.display());
            let tries = st.not_whole.as_ref().map_or(1, |n| n.tries.saturating_add(1));
            st.not_whole = Some(NotWhole { at: Instant::now(), tries, why });
            Ok(saved)
        }
    }
}

/// Write what the mailbox file at `path` names, was found missing and `mailbox` has in memory, the
/// file being left alone: it says all of `mailbox` already.
fn write_again(st: &mut State, path: &Path, mailbox: &Mailbox, progress: &Progress) -> Result<Saved, String> {
    let (dir, folders) = (blob_dir(path), Folders::new());
    let mut wanted = HashMap::new();
    for (id, m) in &mailbox.messages {
        let known = st.disk.as_ref().and_then(|d| d.messages.get(id)).filter(|w| w.entry.is(m)).map(|w| w.parts.content(m));
        // (A file of an earlier form says nothing here of its messages.)
        let content = match known {
            Some(content) => content,
            None if st.live.is_empty() => continue,
            None => prepare(*id, m, &mut st.hashes, None)?.parts.content(m),
        };
        for (r, bytes) in content {
            if st.live.contains_key(&r.hash) && st.to_write(&r, &dir, &folders) {
                wanted.entry(r).or_insert(bytes);
            }
        }
    }
    let mut saved = Saved::default();
    write_content(st, path, &wanted, &mut saved, progress)?;
    saved.unchanged = saved.blobs == 0;
    Ok(saved)
}

/// The header blocks messages still in memory keep in a pack (an Undo step; `held`, those of the
/// mailbox's `Shared`): live as much as what the file names, in what a fresh pack is worth and in
/// what it holds (#1376).
fn pinned_blocks(st: &mut State, held: &[Ref]) -> Vec<Ref> {
    let mut pinned = st.pins.kept_blocks();
    pinned.extend_from_slice(held);
    pinned
}

/// The bytes of the pack of header blocks in use beside the mailbox (`dir`) that the mailbox file
/// names (`d`, as it says now) or that messages of `mailbox` keep there, or messages held in
/// memory (`pinned`, an Undo step), each block once: what a whole rewrite would keep of it (#1376).
fn pack_live(dir: &Path, d: Option<&Disk>, mailbox: &Mailbox, pinned: &[Ref]) -> u64 {
    let Some(n) = pack::current(dir) else { return 0 };
    let mut seen: HashSet<Digest> = HashSet::new();
    let mut live = 0u64;
    let mut count = |r: Ref, at: Option<pack::Loc>| {
        if at.is_some_and(|at| at.pack == n) && seen.insert(r.hash) {
            live = live.saturating_add(len_under(dir, r.len).unwrap_or(r.len));
        }
    };
    for p in d.into_iter().flat_map(|d| d.messages.values()).map(|m| &m.parts) {
        if let Some(h) = p.headers {
            count(h.r, p.headers_at);
        }
    }
    for m in mailbox.messages.values() {
        if let Some(r) = m.header_block.kept.filter(|_| m.header_block.data.is_empty()).map(|r| Ref::from_model(&r)) {
            count(r, pack::find(dir, &r.hash));
        }
    }
    for r in pinned {
        count(*r, pack::find(dir, &r.hash));
    }
    live
}

/// Why the mailbox file is kept aside before it is written whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keep {
    /// Part of it wasn't read (a save cut short, or damage): `<file>.damaged-<seconds>`.
    Damaged,
    /// Another program (or another copy of this one) wrote it since it was read here:
    /// `<file>.changed-<seconds>`.
    Changed,
    /// It is in an earlier form, which this one takes the place of: `<file>.format<n>`.
    Legacy(u32),
    /// [`Keep::Legacy`], for a file read as a stream: nothing is written unless it is kept.
    Streamed(u32),
}

impl Keep {
    /// The end of the name it is kept under, and whether nothing may be written unless it is.
    fn name(self) -> (String, bool) {
        let secs = || SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        match self {
            Keep::Damaged => (format!("{DAMAGED}{}", secs()), true),
            Keep::Changed => (format!("{CHANGED}{}", secs()), true),
            Keep::Legacy(version) => (format!("{FORMAT}{version}"), false),
            Keep::Streamed(version) => (format!("{FORMAT}{version}"), true),
        }
    }
}

/// Before the file is written whole: keep an eye on the messages of what it said (`prior`, or the
/// mailbox as it was opened from an earlier form) that `mailbox` no longer has as they were
/// ([`Pins`]).
fn pin_replaced(st: &mut State, prior: Option<&Disk>, opened: Option<&Loaded>, mailbox: &Mailbox) {
    let same = |id: &Id, of: &Weak<Message>| mailbox.messages.get(id).is_some_and(|m| std::ptr::eq(of.as_ptr(), Arc::as_ptr(m)));
    for (id, m) in prior.map(|d| &d.messages).into_iter().flatten() {
        if !same(id, &m.entry.of) {
            st.pins.add(&m.entry.of);
        }
    }
    for (id, of) in opened.map(|l| &l.messages).into_iter().flatten() {
        if !same(id, of) {
            st.pins.add(of);
        }
    }
}

/// How the names of files kept aside go on from the mailbox file's own (`<file>.<this>…`).
const DAMAGED: &str = "damaged-";
const CHANGED: &str = "changed-";
const FORMAT: &str = "format";

/// Write the mailbox file at `path` whole: the rest of the mailbox and every item, closed by one
/// commit, to a temporary file renamed over once the content it names is on disk. A file that
/// ends in what isn't a finished save, or that somebody else wrote, is kept aside first, unread
/// bytes and all, or nothing is written; so is a file of an earlier form, the first time this
/// form takes its place ([`Keep`]).
///
/// Every header block it names goes into a pack (#1376), one kept as a content file of its own
/// too; into a fresh pack when the one in use holds more than [`pack::PACK_SLACK`] beyond what is
/// named (`pack_live` of it), flushed before the file that names it is renamed over the old one,
/// which goes after.
fn compact(
    st: &mut State,
    path: &Path,
    mailbox: &Mailbox,
    keep: Option<Keep>,
    pack_live: u64,
    pinned: &[Ref],
    progress: &Progress,
) -> Result<Saved, String> {
    let dir = blob_dir(path);
    let fresh = pack::current(&dir).is_some_and(|n| pack::len(&dir, n).saturating_sub(pack_live) > pack::PACK_SLACK);
    let mut pack = pack::Writer::compacting(&dir, fresh);
    let ground = Ground::of(path, path, &dir);
    let saved = compact_with(st, path, mailbox, keep, &mut pack, pinned, progress);
    if !fresh {
        return saved;
    }
    let Err(e) = saved else { return saved };
    // (A fresh pack nothing names goes with the file that would have named it.)
    if let Some(n) = pack.pack() {
        pack::remove(&ground, &dir, n);
    }
    // A block that couldn't be read for it (no permission, a file in use, the disk) must not go
    // with the old pack, nor stop every save until it can be: the file is written whole without a
    // fresh pack, naming the blocks where they are, the old pack kept. A later save tries again.
    log::warn!("{}: the space of its header lines couldn't be given back ({e}); written without", path.display());
    let mut pack = pack::Writer::compacting(&dir, false);
    compact_with(st, path, mailbox, keep, &mut pack, pinned, progress)
}

/// [`compact`], its header blocks going through `pack`.
fn compact_with(
    st: &mut State,
    path: &Path,
    mailbox: &Mailbox,
    keep: Option<Keep>,
    pack: &mut pack::Writer,
    pinned: &[Ref],
    progress: &Progress,
) -> Result<Saved, String> {
    #[cfg(test)]
    at_step("begun")?;
    // (An earlier form of the file than this one is kept as `.format<n>` already.)
    let legacy = matches!(keep, Some(Keep::Legacy(_) | Keep::Streamed(_)));
    let keep = keep.map(Keep::name);
    let dir = blob_dir(path);
    let rest = rest_json(mailbox)?;
    // (Asked again under the same lock: `write_index_once` made sure of it.)
    let vault = vault_of(path)?;
    let ground = Ground::of(path, path, &dir);
    let (mut out, chain) = index::Log::whole(Summed::new(AtomicFile::create(path).map_err(io_error)?), vault.as_deref()).map_err(io_error)?;
    let (rest_size, rest_fp) = index::rest(&mut out, &rest).map_err(io_error)?;
    let mut d = Disk::new((rest_fp, rest_size), out.trail.clone());
    d.chain = chain;
    drop(rest);
    let mut live = HashMap::new();
    let mut wanted = HashMap::new();
    let mut records: u32 = 1;
    let too_many = || "the mailbox holds too many items to be saved".to_string();
    let folders = Folders::new();
    progress.begin(SaveStage::Messages, mailbox.messages.len());
    for (id, m) in &mailbox.messages {
        progress.step();
        let p = prepare(*id, m, &mut st.hashes, Some(&mut *pack))?;
        for (r, bytes) in p.parts.content(m) {
            if st.to_write(&r, &dir, &folders) {
                wanted.entry(r).or_insert(bytes);
            }
        }
        on_disk_here(*id, &p.parts, st, &dir, &folders)?;
        let (size, _) = index::put(&mut out, (Coll::Message, *id), &p.json, &p.refs).map_err(io_error)?;
        hold(&mut live, &p.parts);
        d.live = d.live.saturating_add(size);
        records = records.checked_add(1).ok_or_else(too_many)?;
        d.messages.insert(*id, Msg { entry: Entry { of: p.of, fp: p.fp, size }, parts: p.parts });
    }
    compact_items(&mailbox.contacts, Coll::Contact, &mut out, &mut d.contacts, &mut d.live, &mut records)?;
    compact_items(&mailbox.events, Coll::Event, &mut out, &mut d.events, &mut d.live, &mut records)?;
    compact_items(&mailbox.tasks, Coll::Task, &mut out, &mut d.tasks, &mut d.live, &mut records)?;
    let commit = index::commit(&mut out, records).map_err(io_error)?;
    d.trail = out.trail;
    let header = if vault.is_some() { seal::HEADER_LEN } else { index::HEADER_LEN };
    d.len = header.saturating_add(d.live).saturating_add(commit);
    // Never write a file a later open would refuse (the temporary file goes, the old one stays).
    if d.len > MAX_INDEX {
        return Err(too_big_to_open(d.len));
    }
    // The content first: the file isn't the mailbox until it is renamed over.
    let mut saved = Saved::default();
    write_content(st, path, &wanted, &mut saved, progress)?;
    drop(wanted);
    // A fresh pack also holds the blocks messages still in memory keep there (an Undo step), so
    // that going back to one finds its lines.
    if pack.is_fresh() {
        for r in pinned {
            pack.place(r, None).map_err(|e| format!("{}: the header lines couldn't be written ({e})", dir.display()))?;
        }
    }
    // The header blocks, those an opening put beside the file unflushed among them, flushed
    // before the file names them.
    pack.sync().map_err(|e| format!("{}: the header lines couldn't be written ({e})", dir.display()))?;
    #[cfg(test)]
    if let Some(hook) = BEFORE_KEEPING.take() {
        hook();
    }
    // (That took its time, and what follows goes by names beside the file.)
    if is_exchanged(path) {
        return Err(crate::io::elsewhere_text().to_string());
    }
    // Before a newer format than the file's is first written over it: the file as it was, for
    // the MailCraft before this one (`store_before`).
    if !legacy {
        crate::store_before::keep_before_newer_format(path, INDEX_VERSION, env!("CARGO_PKG_VERSION"))
            .map_err(|e| format!("the mailbox file couldn't be kept before its format changes ({e})"))?;
    }
    if let Some((what, needed)) = keep {
        match keep_aside(path, &what) {
            // Never removed by this program: each may be the only copy of what it holds (saves
            // left out, another writer's changes); the owner removes them.
            Ok(aside) => log::info!("the mailbox file as it was is kept as {}", aside.display()),
            Err(e) if needed => return Err(format!("the mailbox file couldn't be kept aside before it is written again ({e})")),
            Err(e) => log::warn!("the mailbox file as it was couldn't be kept aside ({e})"),
        }
        st.owed = None;
    }
    let Summed { inner, sum, len } = out.out;
    #[cfg(test)]
    at_step("written")?;
    // Writing it all took a while: what somebody else put there meanwhile is not written over (the
    // next save keeps it aside).
    if st.stamp.as_mut().is_some_and(|s| !s.ours(path)) {
        return Err("the mailbox file changed while it was being saved".into());
    }
    own::note(path, &d.trail, Some(mailbox));
    inner.commit().map_err(io_error)?;
    own::written(path, &d.trail);
    #[cfg(test)]
    at_step("renamed")?;
    let (given_up, moved) = pack.done();

    // What the pack took the place of goes, unless a file kept aside (after damage, another
    // writer's changes, or for an earlier MailCraft) names it, or one can't be read through: then
    // a sweep takes it once those are gone.
    let aside = if given_up.is_some() || !moved.is_empty() { named_by_kept_aside(path) } else { None };
    if let (Some(n), Some((_, packs))) = (given_up, &aside)
        && !packs.contains(&n)
        && !pack.is_unsure()
    {
        pack::remove(&ground, &dir, n);
    }
    // And so do the content files the blocks moved out of, unless anything else names them.
    if let Some((names, _)) = &aside {
        for r in moved.iter().filter(|r| !live.contains_key(&r.hash) && !names.contains(&r.hash)) {
            if let Some((_, file)) = blob_path(&dir, &r.hash) {
                ground.remove(&file);
            }
        }
    }
    let gone: Vec<Digest> = st.live.keys().filter(|hash| !live.contains_key(*hash)).copied().collect();
    st.named_before.extend(gone);
    st.live = live;
    st.stamp = Stamp::of(path, d.len, (len == d.len).then_some(sum));
    st.legacy = None;
    st.streamed = false;
    saved.bytes = d.len;
    saved.compacted = true;
    st.whole_at = Some(Instant::now());
    st.not_whole = None;
    st.disk = Some(d);
    Ok(saved)
}

/// Write each item of a collection's record for [`compact`].
fn compact_items<T: Serialize>(
    map: &BTreeMap<Id, Arc<T>>,
    coll: Coll,
    out: &mut impl index::Sink,
    entries: &mut BTreeMap<Id, Entry<T>>,
    live: &mut u64,
    records: &mut u32,
) -> Result<(), String> {
    for (id, item) in map {
        let json = serde_json::to_vec(&**item).map_err(|e| e.to_string())?;
        let (size, fp) = index::put(out, (coll, *id), &json, b"").map_err(io_error)?;
        *live = live.saturating_add(size);
        *records = records.checked_add(1).ok_or("the mailbox holds too many items to be saved")?;
        entries.insert(*id, Entry { of: Arc::downgrade(item), fp, size });
    }
    Ok(())
}

// ---- sweeping ----

/// What a sweep did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Files removed, and their bytes.
    pub removed: usize,
    pub bytes: u64,
    /// Content files left in place.
    pub kept: usize,
}

/// The content the mailbox file at `path` names, read from the file itself. `None` when the file
/// isn't in a form that keeps content outside, or when it ends in what isn't a finished save
/// (which may name content the rest doesn't). With the content files, the packs of header blocks
/// it names (#1376).
fn named_by(path: &Path) -> Result<Option<Named>, String> {
    let mut named = Named::default();
    let read = each_named(path, |wire| {
        named.content.extend(wire.hashes());
        named.block(&wire.parts());
    })?;
    Ok(read.map(|()| named))
}

/// What a mailbox file names.
#[derive(Default)]
struct Named {
    content: HashSet<Digest>,
    packs: HashSet<u32>,
    /// The header blocks it names without a pack: each a content file of its own, or it isn't known where it is.
    unplaced: HashSet<Ref>,
}

impl Named {
    /// The header block of a message kept in `parts`.
    fn block(&mut self, parts: &Parts) {
        match (parts.headers, parts.headers_at) {
            (Some(_), Some(at)) => drop(self.packs.insert(at.pack)),
            (Some(p), None) => drop(self.unplaced.insert(p.r)),
            (None, _) => {}
        }
    }
}

/// Where the header blocks the mailbox file at `path` names are in the packs beside it, read from
/// the file itself, taken as what is known of them: for a file another program wrote since it was
/// read here (#1376). Nothing is taken from a file that can't be read through.
fn refresh_packs(path: &Path) {
    let (mut at, mut named) = (HashMap::new(), None);
    let read = each_named(path, |wire| {
        let parts = wire.parts();
        if let (Some(h), Some(loc)) = (parts.headers, parts.headers_at) {
            at.insert(h.r.hash, loc);
            named = named.max(Some(loc.pack));
        }
    });
    if let Ok(Some(())) = read {
        pack::refresh(&blob_dir(path), named, at);
    }
}

/// Each message's content names in the mailbox file at `path`, given to `each` as they are read;
/// `None` as for [`named_by`].
fn each_named(path: &Path, mut each: impl FnMut(&WireParts)) -> Result<Option<()>, String> {
    let len = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if is_index(path)? {
        if len > MAX_INDEX {
            return Err("too large".into());
        }
        let budget = open_budget();
        if len > max_json_bytes() {
            return Err(load_limit::TOO_MUCH.into());
        }
        let file = regular(path).map_err(|e| e.to_string())?;
        let replayed =
            index::replay_within(std::io::BufReader::with_capacity(1 << 20, file), len, index::MAX_RECORDS, Some(&budget), &vault_for(path))?;
        if matches!(replayed.tail, Tail::Bytes(_)) {
            return Ok(None);
        }
        // Only a file that opens is believed about what it names.
        load_limit::read_json::<Mailbox>(&replayed.rest.as_ref().ok_or("no mailbox record")?.0, &budget).map_err(|e| e.to_string())?;
        let items: Vec<(&Key, &index::Item)> = replayed.items.iter().collect();
        for parsed in fan_out(items.len(), |i| items.get(i).map(|(key, item)| parse_item(key, item, &budget))) {
            if let (Parsed::Message(_, Some(wire)), _) = parsed.flatten().ok_or("the mailbox file couldn't be read")?? {
                each(&wire);
            }
        }
        return Ok(Some(()));
    }
    // (Only the form with a content folder names any; its head says which form this is.)
    if crate::store_before::format_on_disk(path).map_err(|e| e.to_string())? != Some(SPLIT_VERSION) {
        return Ok(None);
    }
    if len > MAX_MAILBOX_JSON {
        return Err("too large".into());
    }
    let mut bytes = Vec::new();
    regular(path).and_then(|f| f.take(MAX_MAILBOX_JSON).read_to_end(&mut bytes)).map_err(|e| e.to_string())?;
    let head: Head = load_limit::read_json(&bytes, &open_budget()).map_err(|e| e.to_string())?;
    if head.version != SPLIT_VERSION {
        return Ok(None);
    }
    head.blobs.values().for_each(each);
    Ok(Some(()))
}

/// Mailbox files kept aside beside one, most looked into by a sweep; with more, nothing is
/// swept.
const MAX_KEPT_ASIDE: usize = 64;

/// The files kept aside beside the mailbox file `file` whose names go on from its own with one of
/// `families` ([`DAMAGED`], [`CHANGED`], [`FORMAT`]), at most [`MAX_ENTRIES`] looked at. One a cloud
/// drive put away is among them, by its stand-in ([`stood_in`]).
fn kept_aside(file: &Path, families: &[&str]) -> Vec<PathBuf> {
    let (Some(parent), Some(stem)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else { return Vec::new() };
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let prefixes: Vec<String> = families.iter().map(|f| format!("{stem}.{f}")).collect();
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_ENTRIES)
        .filter(|e| {
            e.file_name().to_str().is_some_and(|n| {
                let n = stood_in(n).unwrap_or(n);
                prefixes.iter().any(|p| n.starts_with(p.as_str()))
            })
        })
        .map(|e| e.path())
        .collect()
}

/// The name of the file that `name`, a cloud drive's stand-in (iCloud's `.<name>.icloud`), stands
/// for: it is away, not gone, and what is in it isn't known.
pub(crate) fn stood_in(name: &str) -> Option<&str> {
    name.strip_prefix('.')?.strip_suffix(".icloud").filter(|n| !n.is_empty())
}

/// Whether `file` is such a stand-in.
fn is_stand_in(file: &Path) -> bool {
    file.file_name().and_then(|n| n.to_str()).and_then(stood_in).is_some()
}

/// Every content name that appears anywhere in the bytes `r` gives (a `"`, 64 lowercase hex
/// digits, a `"`), damaged or not, read in pieces: what a damaged file may name. With them, the
/// packs (#1376) a name followed by a header block's place names (`,length,pack,offset]`).
fn names_in(mut r: impl std::io::Read, into: &mut HashSet<Digest>, packs: &mut HashSet<u32>) -> std::io::Result<()> {
    const NAME: usize = 66;
    let mut buf: Vec<u8> = Vec::with_capacity((1 << 20) + NAME + PLACE);
    let mut piece = vec![0u8; 1 << 20];
    loop {
        let n = index::fill(&mut r, &mut piece)?;
        buf.extend_from_slice(piece.get(..n).unwrap_or(&[]));
        let last = n < piece.len();
        let mut i = 0;
        while let Some(window) = buf.get(i..i + NAME) {
            // (A name the next piece may finish the place of waits for it.)
            if !last && buf.len() < i + NAME + PLACE {
                break;
            }
            if window.first() == Some(&b'"')
                && window.last() == Some(&b'"')
                && let Some(hash) = window.get(1..NAME - 1).and_then(|h| std::str::from_utf8(h).ok()).and_then(Digest::parse)
            {
                into.insert(hash);
                packs.extend(pack_after(buf.get(i + NAME..).unwrap_or(&[])));
            }
            i += 1;
        }
        if last {
            return Ok(());
        }
        // What may be the start of a name the next piece ends.
        buf.drain(..i);
    }
}

/// The most a header block's place after its name takes: `,` and three numbers of at most 20
/// digits, `,`, `,` and `]`.
const PLACE: usize = 64;

/// The pack named by `,length,pack,offset]` at the start of `bytes`, as a record writes a
/// header block's place after its name.
fn pack_after(bytes: &[u8]) -> Option<u32> {
    let mut rest = bytes.get(..PLACE.min(bytes.len()))?;
    let mut numbers = [0u64; 3];
    for (i, number) in numbers.iter_mut().enumerate() {
        rest = rest.strip_prefix(b",")?;
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 20 {
            return None;
        }
        *number = std::str::from_utf8(rest.get(..digits)?).ok()?.parse().ok()?;
        rest = rest.get(digits..)?;
        if i == 2 && rest.first() != Some(&b']') {
            return None;
        }
    }
    u32::try_from(numbers[1]).ok().filter(|n| *n > 0)
}

/// What the mailbox files kept aside beside `file` name (damaged, changed by somebody else, or of
/// an earlier form), by the look of every byte of them: they may name content the mailbox no
/// longer does, which someone may want back, or an older MailCraft may open. `None` when one of
/// them can't be read through (a cloud drive put it away), or there are too many: then nothing is
/// swept. With the content names, the packs of header blocks they name.
fn named_by_kept_aside(file: &Path) -> Option<(HashSet<Digest>, HashSet<u32>)> {
    let kept = kept_aside(file, &[DAMAGED, CHANGED, FORMAT, crate::store_before::BEFORE, crate::store_before::AFTER]);
    if kept.len() > MAX_KEPT_ASIDE || kept.iter().any(|p| is_stand_in(p)) {
        return None;
    }
    let (mut named, mut packs) = (HashSet::new(), HashSet::new());
    let sealed = seal::of_file(file).is_some();
    for path in kept {
        let (mut f, len) = open_plain(&path)?;
        if len > MAX_INDEX {
            return None;
        }
        let mut head = [0u8; seal::HEADER_LEN as usize];
        let got = index::fill(&mut f, &mut head).ok()?;
        let head = seal::Header::read(head.get(..got).unwrap_or(&[]));
        // (Of the other form than the mailbox: what it names is in another folder.)
        if head.is_some() != sealed {
            continue;
        }
        if let Some(head) = head {
            let vault = seal::of_file(file).filter(|v| head.as_ref().is_ok_and(|h| v.fits(h)))?;
            // What can't be decrypted may name anything: then nothing goes.
            let whole = index::each_payload(std::io::BufReader::new(f), len, &vault, &head.ok()?, |payload| {
                let _ = names_in(payload, &mut named, &mut packs);
            });
            if !whole.ok()? {
                return None;
            }
            continue;
        }
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(0)).ok()?;
        names_in(std::io::BufReader::new(f).take(len), &mut named, &mut packs).ok()?;
    }
    Some((named, packs))
}

/// The content `refs` names was let go of by messages of the mailbox at `path` in its state
/// `rev` (the session's [`crate::Session::rev`]): mail outside its account's mail to keep
/// offline went back to its headers and preview (#143). Once a state at least that new is saved
/// ([`forget_due`]), the files go at once, rather than with the sweep hours later; unless the
/// mailbox file still names them (another message keeps the same file), a file kept aside does,
/// or a message held in memory that the server can't give again does (an Undo step of local
/// mail: a Microsoft account's mail that an Undo brings back keeps the content it has now).
///
/// At most [`MAX_FORGETTING`] names are kept waiting at once; the number that didn't fit is
/// returned, and those files are left to the sweep (which removes what nothing names, hours
/// later), so a caller that promises a wipe says so.
pub fn forget_when_saved(path: &Path, rev: u64, refs: impl IntoIterator<Item = ContentRef>) -> usize {
    forget_with_cap(path, rev, refs, MAX_FORGETTING)
}

/// The owner removed mail, or an account, for good from the mailbox at `path`: the next state of it
/// that is saved is written whole, so that the file holds none of it any more. (A save that only adds
/// to the file would leave it there to be read.)
pub(crate) fn write_whole_when_saved(path: &Path) {
    shared(path).whole_from.store(next_seq(), Ordering::Relaxed);
}

/// Why mail that was removed for good can still be read in the mailbox file at `path`, which couldn't
/// be written again without it when that was last tried. A later save tries again.
pub fn removed_mail_stays(path: &Path) -> Option<String> {
    lock(&shared(path).stays).clone()
}

#[cfg(test)]
type AtStep = Box<dyn FnMut(&str) -> Result<(), String>>;
#[cfg(test)]
thread_local! {
    /// What a test does at each step of writing a file whole, on its own thread; an error stops it there.
    static AT_STEP: std::cell::RefCell<Option<AtStep>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn at_step(step: &str) -> Result<(), String> {
    AT_STEP.with_borrow_mut(|at| at.as_mut().map_or(Ok(()), |at| at(step)))
}

fn forget_with_cap(path: &Path, rev: u64, refs: impl IntoIterator<Item = ContentRef>, cap: usize) -> usize {
    let shared = shared(path);
    let mut forgetting = lock(&shared.forgetting);
    let mut left_over = 0usize;
    for r in refs {
        if forgetting.len() < cap {
            forgetting.push((rev, Ref::from_model(&r)));
        } else {
            left_over = left_over.saturating_add(1);
        }
    }
    left_over
}

#[cfg(test)]
pub(crate) fn forget_with_cap_for_test(path: &Path, rev: u64, refs: Vec<ContentRef>, cap: usize) -> usize {
    forget_with_cap(path, rev, refs, cap)
}

/// The content a reading of a file of mail wrote ahead beside the mailbox file at `path` (#3366),
/// so that when this is let go of, what no message that came into the mailbox names goes again
/// ([`Written::take_back`]): all of it, unless [`Written::keep`] was called.
///
/// **The invariant.** A content file goes only when all of this is so, looked at with the locks held
/// that a save and whoever else writes content ahead take first; whenever one can't be told, the
/// file stays, for a sweep:
/// 1. this reading wrote it: no file had its name when the reading first asked for it, nobody else
///    had asked for it ([`Shared::ahead`]), and it was this reading that then put it there;
/// 2. nobody asked for it since: not another reading, a .pst import, or an import putting its
///    messages into the mailbox (each asks before it looks for the file, so one that comes later
///    finds it gone and writes it), nor renewed its time (a save, here or of another program);
/// 3. nothing names it: not the mailbox file now or at some time before, a file kept aside, or a
///    message still in memory (the mailbox's, an Undo or Redo step's, another reading's).
///
/// What stays though this reading alone asked for it (it couldn't be removed, or what names it
/// couldn't be told) is no longer protected once this is let go of: a later sweep takes it.
pub(crate) struct Written {
    path: PathBuf,
    /// What the reading asked for: when it last did, `None` once it is somebody else's too; and the
    /// file's time once the reading has written it.
    asked: Mutex<HashMap<Digest, (Option<u64>, Option<SystemTime>)>>,
    /// What the messages put into the mailbox name ([`Written::comes_in`]).
    came_in: Mutex<HashSet<Digest>>,
}

impl Written {
    pub(crate) fn beside(path: &Path) -> Written {
        Written { path: path.to_path_buf(), asked: Mutex::default(), came_in: Mutex::default() }
    }

    /// `m` is being put into the mailbox. (What it names is asked for again, so that a save taken
    /// before doesn't end its protection.)
    pub(crate) fn comes_in(&self, m: &Message) {
        let refs = kept_refs(m);
        if refs.is_empty() {
            return;
        }
        let shared = shared(&self.path);
        let (mut ahead, mut asked, mut came_in) = (lock(&shared.ahead), lock(&self.asked), lock(&self.came_in));
        for hash in refs.iter().map(|r| Digest(r.sha256)) {
            let seq = next_seq();
            let before = ahead.insert(hash, seq);
            if let Some((last, _)) = asked.get_mut(&hash) {
                *last = last.filter(|last| before == Some(*last)).map(|_| seq);
            }
            came_in.insert(hash);
        }
    }

    /// The messages that came in ([`Written::comes_in`]) are in the mailbox for good, and what they
    /// name with them.
    pub(crate) fn keep(&self) {
        let came_in = std::mem::take(&mut *lock(&self.came_in));
        lock(&self.asked).retain(|hash, _| !came_in.contains(hash));
    }

    /// [`protect`] the content `r` and [`put`] it under `dir`.
    fn put(&self, dir: &Path, r: &Ref, bytes: &[u8]) -> std::io::Result<()> {
        let at = blob_path(dir, &r.hash).map(|(_, file)| file);
        {
            let shared = shared(&self.path);
            let mut ahead = lock(&shared.ahead);
            let mut asked = lock(&self.asked);
            let seq = next_seq();
            let before = ahead.insert(r.hash, seq);
            let (last, written) = asked.get(&r.hash).copied().unwrap_or_else(|| {
                let none = at.as_ref().is_some_and(|f| fs::symlink_metadata(f).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
                (if none && before.is_none() { Some(seq) } else { None }, None)
            });
            // (Asked for the first time, or last by this reading itself.)
            let ours = last.is_some_and(|last| last == seq || before == Some(last));
            asked.insert(r.hash, (ours.then_some(seq), written));
        }
        let wrote = put(dir, r, bytes)?;
        if let Some((Some(_), written)) = lock(&self.asked).get_mut(&r.hash)
            && (wrote || written.is_some())
        {
            *written = at.and_then(|f| fs::symlink_metadata(f).ok()).and_then(|m| m.modified().ok());
        }
        Ok(())
    }

    /// Remove what the reading wrote and nothing names (the invariant above). How many files went.
    pub(crate) fn take_back(&self) -> usize {
        if !lock(&self.asked).values().any(|(ours, written)| ours.is_some() && written.is_some()) {
            return 0;
        }
        let shared = shared(&self.path);
        // (Held to the end: no save of this program is between writing content and naming it.)
        let mut st = lock(&shared.state);
        let Ok(file) = standing(&self.path) else { return 0 };
        if vault_of(&file).is_err() {
            return 0;
        }
        let Some((mut named, _)) = named_now(&st, &file) else { return 0 };
        named.extend(st.named_before.iter().copied());
        named.extend(st.pins.kept());
        named.extend(lock(&shared.held).kept());
        let dir = blob_dir(&file);
        let ground = Ground::of(&self.path, &file, &dir);
        let mut removed = 0usize;
        // (Out of its lock: whoever writes takes `ahead` before it.)
        let mut asked = std::mem::take(&mut *lock(&self.asked));
        asked.retain(|hash, (ours, written)| {
            let (Some(seq), Some(written)) = (*ours, *written) else { return true };
            if named.contains(hash) {
                return true;
            }
            let Some((_, stale)) = blob_path(&dir, hash) else { return true };
            // (Held while the file goes: whoever asks for it now does so before or after.)
            let mut ahead = lock(&shared.ahead);
            let untouched = ahead.get(hash) == Some(&seq)
                && fs::symlink_metadata(&stale).is_ok_and(|m| m.file_type().is_file() && m.modified().ok() == Some(written));
            if !untouched || !ground.remove(&stale) {
                return true;
            }
            ahead.remove(hash);
            removed += 1;
            false
        });
        *lock(&self.asked) = asked;
        removed
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        let removed = self.take_back();
        if removed > 0 {
            log::info!("{}: removed {removed} content file(s) of mail that didn't come in", self.path.display());
        }
        let left = std::mem::take(&mut *lock(&self.asked));
        if !left.is_empty() {
            let shared = shared(&self.path);
            let mut ahead = lock(&shared.ahead);
            for (hash, (ours, _)) in &left {
                if ours.is_some() && ahead.get(hash) == ours.as_ref() {
                    ahead.remove(hash);
                }
            }
        }
    }
}

/// What the mailbox file `file` and those kept aside beside it name, and whether the file is as
/// this program last had it; `None` when that can't be told.
fn named_now(st: &State, file: &Path) -> Option<(HashSet<Digest>, bool)> {
    let (kept_aside, _) = named_by_kept_aside(file)?;
    let known = st.disk.as_ref().is_some_and(Disk::appendable) && st.stamp.as_ref().is_some_and(|s| s.still(file));
    // (A file read as a stream is of the one-file form, which names no content and can be
    // gigabytes: it is not read through again.)
    let mut named: HashSet<Digest> = if known {
        st.live.keys().copied().collect()
    } else if st.streamed {
        return None;
    } else {
        named_by(file).ok().flatten()?.content
    };
    named.extend(kept_aside);
    Some((named, known))
}

/// The mailbox at `path` was saved as it was in state `rev`: the content let go of up to then
/// ([`forget_when_saved`]) that nothing names any more is removed from disk now. What was removed.
pub fn forget_due(path: &Path, rev: u64) -> Swept {
    let shared = shared(path);
    if shared.copying.load(Ordering::Relaxed) > 0 {
        return Swept::default();
    }
    let due_refs: Vec<Ref> = {
        let mut forgetting = lock(&shared.forgetting);
        let due = forgetting.iter().filter(|(at, _)| *at <= rev).map(|(_, r)| *r).collect();
        forgetting.retain(|(at, _)| *at > rev);
        due
    };
    let due: HashSet<Digest> = due_refs.iter().map(|r| r.hash).collect();
    let mut swept = Swept::default();
    if due.is_empty() {
        return swept;
    }
    let mut st = lock(&shared.state);
    let Ok(file) = standing(path) else { return swept };
    if vault_of(&file).is_err() {
        return swept;
    }
    // Without knowing what the file names, nothing goes: the sweep looks again later.
    let Some((mut named, known)) = named_now(&st, &file) else { return swept };
    // What can't be fetched again: anything but a message its server has (by its id there).
    let own = |m: &Message| !m.server.as_ref().is_some_and(|s| !s.id.is_empty()) || m.moving_out.is_some();
    named.extend(st.pins.kept_where(own));
    named.extend(lock(&shared.held).kept_where(own));
    named.extend(lock(&shared.ahead).keys().copied());
    let dir = blob_dir(&file);
    let ground = Ground::of(path, &file, &dir);
    if let Err(e) = folder_within(&dir, &dir) {
        log::warn!("{}: content that is to go stays in its content folder ({e})", path.display());
        return swept;
    }
    // A header block in a pack that nothing names any more has its bytes written over where they
    // are (#1376): the space comes back with the next fresh pack, the lines go now. Only when what
    // the file names is known here, every block it names in a pack among it.
    if known {
        let packed: HashSet<Digest> = st
            .disk
            .iter()
            .flat_map(|d| d.messages.values())
            .filter_map(|m| m.parts.headers.filter(|_| m.parts.headers_at.is_some()))
            .map(|p| p.r.hash)
            .collect();
        let unnamed: Vec<Ref> = due_refs.iter().filter(|r| !named.contains(&r.hash) && !packed.contains(&r.hash)).copied().collect();
        for r in pack::wipe(&ground, &dir, &unnamed) {
            swept.removed += 1;
            swept.bytes = swept.bytes.saturating_add(r.len);
        }
    }
    for hash in due.difference(&named) {
        let Some((_, stale)) = blob_path(&dir, hash) else { continue };

        // Only a plain file of ours, in a folder of the mailbox's own.
        let Ok(meta) = fs::symlink_metadata(&stale) else { continue };
        if ground.remove(&stale) {
            swept.removed += 1;
            swept.bytes = swept.bytes.saturating_add(meta.len());
        }
    }
    drop(st);
    if swept.removed > 0 {
        log::info!(
            "{}: removed {} content file(s) of mail now kept as its headers and preview ({} bytes)",
            path.display(),
            swept.removed,
            swept.bytes
        );
    }
    swept
}

/// Remove the content files next to the mailbox file at `path` that it no longer names, and
/// temporary files a crash left behind, when they are older than `grace` ([`GRACE`]): a save in
/// flight has written its content before its mailbox file names it. Without a readable mailbox
/// file in this form nothing is removed, and nothing that isn't recognisably ours ever is.
pub fn sweep(path: &Path, grace: Duration) -> Result<Swept, String> {
    let shared = shared(path);
    if shared.copying.load(Ordering::Relaxed) > 0 {
        return Ok(Swept::default());
    }
    let mut st = lock(&shared.state);
    st.swept = Some(Instant::now());
    // (What is at its path now may name other content.)
    let file = standing(path).map_err(|e| format!("{}: {e}", path.display()))?;
    // (Nothing beside an encrypted mailbox whose key isn't here is touched.)
    vault_of(&file).map_err(|e| format!("{}: {e}", path.display()))?;
    let dir = blob_dir(&file);
    let ground = Ground::of(path, &file, &dir);
    // Only a folder of its own is swept.
    if let Err(e) = folder_within(&dir, &dir) {
        log::warn!("{}: not sweeping its content folder ({e})", path.display());
        if fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
            crate::dav_raw::keep(&crate::dav_raw::place(path), dir);
        }
        return Ok(Swept::default());
    }
    // What a file kept aside names may be wanted back: it stays.
    let Some((kept_aside, aside_packs)) = named_by_kept_aside(&file) else {
        log::info!("{}: not sweeping its content folder: a mailbox file kept beside it couldn't be read through", path.display());
        return Ok(Swept::default());
    };
    // The file as this program last read or wrote it names what it knows; otherwise it is read.
    let known = st.disk.as_ref().is_some_and(Disk::appendable) && st.stamp.as_ref().is_some_and(|s| s.still(&file));
    // (A file read as a stream is of the one-file form, which names no content and can be
    // gigabytes: it is not read through again.)
    let named = if known {
        let mut named = Named { content: st.live.keys().copied().collect(), ..Named::default() };
        st.disk.iter().flat_map(|d| d.messages.values()).for_each(|m| named.block(&m.parts));
        Some(named)
    } else if st.streamed {
        None
    } else {
        named_by(&file).map_err(|e| format!("{}: {e}", path.display()))?
    };
    let Some(Named { content: mut named, mut packs, mut unplaced }) = named else { return Ok(Swept::default()) };
    named.extend(kept_aside);
    // (And the pack in use, which an opening may have written into before any save names it.)
    packs.extend(pack::current(&dir));
    // The header blocks of messages still in memory are in packs as well.
    unplaced.extend(st.pins.kept_blocks());
    unplaced.extend(lock(&shared.held).kept_blocks());
    // What a message still in memory keeps on disk stays, though the file no longer names it.
    named.extend(st.pins.kept());
    named.extend(lock(&shared.held).kept());
    named.extend(lock(&shared.ahead).keys().copied());
    // From here on, as the files are called on disk.
    let count = named.len();
    let named: HashSet<Digest> = named.iter().filter_map(|hash| disk_name(&dir, hash)).collect();
    if named.len() != count {
        return Ok(Swept::default());
    }
    let now = SystemTime::now();
    // A time in the future is no age at all.
    let old = |meta: &fs::Metadata| meta.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|age| age >= grace);
    let mut swept = Swept::default();
    let remove = |stale: &Path, meta: &fs::Metadata, swept: &mut Swept| {
        // Looked at again right before it goes: a save may just have written or renewed it.
        if fs::symlink_metadata(stale).is_ok_and(|m| old(&m)) && ground.remove(stale) {
            swept.removed += 1;
            swept.bytes += meta.len();
        }
    };
    let mut seen = 0usize;
    let unread = Cell::new(false);
    'folders: for (sub, _) in ground.listing(&dir, MAX_ENTRIES, &unread) {
        let folder = sub.file_name();
        let Some(folder) = folder.to_str().filter(|n| n.len() == 2 && is_hex(n)) else { continue };
        for (entry, _) in ground.listing(&sub.path(), MAX_ENTRIES, &unread) {
            seen += 1;
            if seen > MAX_ENTRIES {
                break 'folders;
            }
            let name = entry.file_name();
            let (Some(name), Ok(meta)) = (name.to_str(), entry.metadata()) else { continue };
            if meta.is_dir() {
                continue;
            }
            let stale = match Digest::parse(name) {
                Some(hash) => !name.starts_with(folder) || !named.contains(&hash),
                None => name.get(..64).is_some_and(|stem| Digest::parse(stem).is_some() && is_temp_of(name, stem)),
            };
            if stale && old(&meta) {
                remove(&entry.path(), &meta, &mut swept);
            } else if !stale {
                swept.kept += 1;
            }
        }
    }
    // Packs of header blocks nothing names (#1376): one a whole rewrite gave up, or that one cut
    // short left. Not one a file kept aside names (after damage, another writer's changes, or for
    // an earlier MailCraft).
    packs.extend(aside_packs);
    let folders = Folders::new();
    let (placed, unplaced): (Vec<_>, Vec<_>) = unplaced.into_iter().map(|r| (pack::find(&dir, &r.hash), r)).partition(|(at, _)| at.is_some());
    packs.extend(placed.into_iter().filter_map(|(at, _)| at).map(|at| at.pack));
    // Nor any while a block that is wanted is in none that is known, nor a file of its own, and that was not so when
    // the file was opened: it may be in one of these. (One lost for good keeps none, `pack::are_lost`.)
    let stale: Vec<PathBuf> = pack::on_disk(&dir).into_iter().filter(|(n, _)| !packs.contains(n)).map(|(_, stale)| stale).collect();
    if !stale.is_empty() && unplaced.iter().any(|(_, r)| pack::may_be_in_one(&dir, &r.hash) && !present(&dir, r, &folders)) {
        log::info!("{}: header lines that some message wants may be in a pack nothing names: the packs stay", path.display());
    } else {
        for stale in stale {
            if let Ok(meta) = fs::symlink_metadata(&stale) {
                remove(&stale, &meta, &mut swept);
            }
        }
    }
    // Temporary files of the mailbox file itself.
    if let (Some(parent), Some(stem)) = (file.parent().filter(|_| ground.holds()), file.file_name().and_then(|n| n.to_str())) {
        let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        for entry in fs::read_dir(parent).into_iter().flatten().flatten().take(MAX_ENTRIES) {
            let name = entry.file_name();
            let (Some(name), Ok(meta)) = (name.to_str(), entry.metadata()) else { continue };
            if !meta.is_dir() && is_temp_of(name, stem) && old(&meta) {
                remove(&entry.path(), &meta, &mut swept);
            }
        }
    }
    // And of a copy of it that wasn't finished before a switch to Graph: a whole mailbox's size.
    for stale in crate::cmd::graph_switch::unfinished_backups(&file) {
        let Ok(meta) = fs::symlink_metadata(&stale) else { continue };
        if meta.is_file() && old(&meta) {
            remove(&stale, &meta, &mut swept);
        }
    }
    Ok(swept)
}

// ---- saving in the background ----

/// Writes mailbox files on a thread of its own, so whoever hands it a state never waits for the
/// disk. A state handed in while another is being written waits its turn; a newer one handed in
/// meanwhile takes its place, so a save in flight is followed by at most one more, with the
/// newest state. Now and then it sweeps what a mailbox no longer names.
pub struct Saver {
    queue: Arc<Queue>,
}

struct Queue {
    jobs: Mutex<Jobs>,
    /// Something to do (for the thread).
    work: Condvar,
    /// Nothing left to write (for [`Saver::flush`]).
    idle: Condvar,
    /// Wakes whoever wants to hear that a state was written (the window).
    notify: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Jobs {
    /// States waiting to be written: the newest one of each mailbox file.
    waiting: Vec<Job>,
    /// The file being written and the state going into it.
    writing: Option<(PathBuf, u64)>,
    /// Since when (for [`BackgroundSave::progress`]).
    since: Option<Instant>,
    sweeps: Vec<PathBuf>,
    /// The content folder being swept, and since when: the file is busy meanwhile (a sweep holds
    /// its state from start to end), which [`BackgroundSave::progress`] says.
    sweeping: Option<Instant>,
    reports: Vec<SaveReport>,
    closed: bool,
}

struct Job {
    path: PathBuf,
    mailbox: Mailbox,
    rev: u64,
    seq: u64,
}

enum Work {
    Save(Box<Job>),
    Sweep(PathBuf),
}

impl Saver {
    /// Start the thread. `notify` is called (on that thread) each time a state has been written
    /// or has failed to be: wake whatever reads [`BackgroundSave::reports`].
    pub fn spawn(notify: impl Fn() + Send + Sync + 'static) -> std::io::Result<Saver> {
        let queue = Arc::new(Queue { jobs: Mutex::default(), work: Condvar::new(), idle: Condvar::new(), notify: Box::new(notify) });
        let theirs = queue.clone();
        std::thread::Builder::new().name("mailbox saver".into()).spawn(move || theirs.run())?;
        Ok(Saver { queue })
    }

    /// Sweep the content folder of the mailbox file at `path` when there is nothing to write
    /// (after opening it, say).
    pub fn sweep_later(&self, path: &Path) {
        let mut jobs = lock(&self.queue.jobs);
        if !jobs.closed && !jobs.sweeps.iter().any(|p| p == path) {
            jobs.sweeps.push(path.to_path_buf());
            self.queue.work.notify_one();
        }
    }
}

impl BackgroundSave for Saver {
    fn follow(&self, path: &Path) {
        shared(path).followed.store(true, Ordering::Relaxed);
    }

    fn submit(&self, path: &Path, mailbox: &Mailbox, rev: u64) {
        self.follow(path);
        // The same state again (the window asks until it hears back) is already on its way, and
        // isn't copied again: a copy of a large mailbox is a few milliseconds of the window's.
        let on_its_way = |jobs: &Jobs| {
            jobs.closed
                || jobs.writing.as_ref().is_some_and(|(p, r)| p == path && *r == rev)
                || jobs.waiting.iter().any(|j| j.path == path && j.rev == rev)
        };
        if on_its_way(&lock(&self.queue.jobs)) {
            return;
        }
        // The copy is made without the lock, which the thread takes between two saves and the
        // window to see how far one has got: neither waits for it.
        let copy = mailbox.clone();
        let mut jobs = lock(&self.queue.jobs);
        // Looked at again: the thread may have taken this state, or the queue closed, meanwhile.
        if on_its_way(&jobs) {
            drop(jobs);
            return;
        }
        let replaced = match jobs.waiting.iter_mut().find(|j| j.path == path) {
            Some(job) => {
                (job.rev, job.seq) = (rev, next_seq());
                Some(std::mem::replace(&mut job.mailbox, copy))
            }
            None => {
                jobs.waiting.push(Job { path: path.to_path_buf(), mailbox: copy, rev, seq: next_seq() });
                None
            }
        };
        self.queue.work.notify_one();
        // The state that gave way goes after the lock, so the thread isn't kept waiting for it.
        drop(jobs);
        drop(replaced);
    }

    fn reports(&self) -> Vec<SaveReport> {
        std::mem::take(&mut lock(&self.queue.jobs).reports)
    }

    fn progress(&self) -> Option<SaveProgress> {
        let jobs = lock(&self.queue.jobs);
        let Some((path, _)) = &jobs.writing else {
            if !jobs.waiting.is_empty() {
                return Some(SaveProgress::default());
            }
            // A sweep holds the file as a save does (and one due is about to): busy too, or
            // whatever waits for the saver (File › Open) would find the file taken.
            let millis = jobs.sweeping.map_or(0, |at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX));
            return (jobs.sweeping.is_some() || !jobs.sweeps.is_empty()).then_some(SaveProgress {
                stage: SaveStage::Sweeping,
                done: 0,
                total: 0,
                millis,
            });
        };
        let (stage, done, total) = shared(path).progress.get();
        let millis = jobs.since.map_or(0, |at| u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX));
        Some(SaveProgress { stage, done, total, millis })
    }

    fn flush(&self) {
        let deadline = Instant::now() + FLUSH_WAIT;
        let mut jobs = lock(&self.queue.jobs);
        while !jobs.waiting.is_empty() || jobs.writing.is_some() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::warn!("gave up waiting for the mailbox to be written");
                return;
            }
            jobs = self.queue.idle.wait_timeout(jobs, left).map_or_else(|e| e.into_inner().0, |(jobs, _)| jobs);
        }
    }
}

impl Drop for Saver {
    /// The thread writes what is still waiting, then ends.
    fn drop(&mut self) {
        lock(&self.queue.jobs).closed = true;
        self.queue.work.notify_all();
    }
}

impl Queue {
    fn run(&self) {
        loop {
            let task = {
                let mut jobs = lock(&self.jobs);
                loop {
                    if !jobs.waiting.is_empty() {
                        let job = jobs.waiting.remove(0);
                        // What the last save of the file got to is no news of this one.
                        shared(&job.path).progress.begin(SaveStage::Waiting, 0);
                        jobs.writing = Some((job.path.clone(), job.rev));
                        jobs.since = Some(Instant::now());
                        break Work::Save(Box::new(job));
                    }
                    self.idle.notify_all();
                    if jobs.closed {
                        return;
                    }
                    if let Some(path) = jobs.sweeps.pop() {
                        jobs.sweeping = Some(Instant::now());
                        break Work::Sweep(path);
                    }
                    jobs = self.work.wait(jobs).unwrap_or_else(|e| e.into_inner());
                }
            };
            match task {
                Work::Save(job) => {
                    let Job { path, mailbox, rev, seq } = *job;
                    // Never-crash: a panic in here is a save that failed, and the thread lives on.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| save_as_of(&path, &mailbox, seq)))
                        .unwrap_or_else(|_| Err("saving the mailbox stopped unexpectedly".to_string()));
                    drop(mailbox);
                    // Content let go of up to this state goes now (#143).
                    if result.is_ok() && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| forget_due(&path, rev))).is_err() {
                        log::error!("removing the content of mail kept as its headers stopped unexpectedly");
                    }
                    let due = result.is_ok() && lock(&shared(&path).state).swept.is_none_or(|at| at.elapsed() >= SWEEP_EVERY);
                    let mut jobs = lock(&self.jobs);
                    (jobs.writing, jobs.since) = (None, None);
                    if due && !jobs.sweeps.contains(&path) {
                        jobs.sweeps.push(path.clone());
                    }
                    jobs.reports.push(SaveReport { path, rev, result: result.map(|_| ()) });
                    drop(jobs);
                    (self.notify)();
                }
                Work::Sweep(path) => {
                    match std::panic::catch_unwind(|| sweep(&path, GRACE)) {
                        Ok(Ok(swept)) if swept.removed > 0 => {
                            log::info!("{}: removed {} content file(s) nothing names any more ({} bytes)", path.display(), swept.removed, swept.bytes)
                        }
                        Ok(Ok(_)) => {}
                        Ok(Err(e)) => log::warn!("sweeping the mailbox's content folder failed: {e}"),
                        Err(_) => log::error!("sweeping the mailbox's content folder stopped unexpectedly"),
                    }
                    lock(&self.jobs).sweeping = None;
                    // Whoever waits for the file to be free (the window, to open another mailbox)
                    // looks again.
                    (self.notify)();
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "store_size_tests.rs"]
mod size_tests;

#[cfg(test)]
#[path = "store_open_tests.rs"]
mod open_tests;

#[cfg(test)]
#[path = "store_bench_tests.rs"]
mod bench_tests;

#[cfg(test)]
#[path = "store_large_tests.rs"]
mod large_tests;

#[cfg(test)]
#[path = "store_stream_tests.rs"]
mod stream_tests;
