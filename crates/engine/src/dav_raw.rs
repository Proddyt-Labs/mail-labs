// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The documents a calendar server sent, kept as they came so that a later edit can keep what
//! MailCraft doesn't model (#209, ADR 0026): in `<mailbox file>.dav` beside the mailbox, a folder
//! for each account and a file for each resource, named by a hash of the resource's address (never
//! by anything the server wrote as a name). Only read when an edit needs one.
//!
//! A document over [`MAX_RAW`] bytes is not kept (its event is read-only); an account keeps at most
//! [`MAX_ACCOUNT_RAW`] bytes: beyond that the documents of the events that ended longest ago are
//! let go of first (their events become read-only), and a document that still has no room is not
//! kept. A file that no event names any more is swept. Without a mailbox file (the browser, a
//! mailbox that lives in memory) nothing is kept and every event is read-only.
//!
//! Each file starts with a line that names the ETag its document came with (by its hash): a document
//! is only ever answered for that ETag. One left from another version of the resource (a crash, or a
//! full disk, between the mailbox's save and this one's) is none: an edit written into it would take
//! back, without a word, what was changed elsewhere since.
//!
//! **Folders here.** A folder named as an account's number is that account's, and nothing else is
//! kept under such a name. When an account's documents are let go of ([`drop_all`]) its folder is
//! first renamed `<number>.gone-<unique>`, which needs only the right to write in `.dav`, and then
//! removed. What the computer refuses is logged and kept for the window to say
//! ([`take_refused`]), and is tried again, by case:
//! - the removal of the renamed folder: whenever the mailbox is next opened, by any opener
//!   ([`retry_removals`]);
//! - the rename itself (no right to write in `.dav`, or a file in the folder in use): what can be
//!   removed in place is, and the rest stays under the account's number, said but not tried again
//!   by any opener. For an account that keeps a server (Forget, a change of server) the account's
//!   next whole calendar reading or complete contacts listing tries to remove the documents no
//!   event or contact names;
//! - `.dav` itself being a link or not a folder is said by [`drop_all`] only and never retried;
//!   one that can't be inspected or read is said at every opening.
//!
//! The command line does not wait for the documents' thread before it exits, so a removal, or its
//! retry at an opening, may not have run at all (that was so before).
//!
//! **In an encrypted mailbox** (`crate::store::seal`) they are kept in `<mailbox file>.sealed-dav`,
//! each sealed for its account's folder and its name, and named by a keyed hash. How the mailbox is
//! kept is looked at when a document is written, not when it is asked for, so that none is written
//! in the clear beside a mailbox encrypted meanwhile.
//!
//! **These files are a cache, not the record.** The events are in the mailbox file, which is
//! saved durably; a document here is written without waiting for the disk (the folder is flushed
//! once for a whole taking-in), so a crash or a full disk may leave one missing, or the folder may
//! be cleared by hand. That is expected: [`read`] and [`has`] answer "none", and whatever edits a
//! server's event (D6) refuses then, and has the document read from the server again
//! ([`crate::Session::want_document`]). Nothing may assume that an event from a calendar server has its document.
//!
//! **The disk work is not done on the caller's thread** (the window's, when a read is taken in):
//! writes, removals, the sweep and the flush go, in order, to one thread of their own
//! ([`writer`]); [`Store::open`], [`read`] and [`has`] first wait for what is queued, so that they
//! see the folder as it is meant to be.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use mailcraft_model::dav_down::{MAX_ACCOUNT_RAW, MAX_RAW};

use mailcraft_model::Id;

use crate::store::seal::{EXTRA, Role, Vault};
use crate::store::{Ground, folder_within, kind_within, listing_within};

/// The name a resource's document is kept under.
pub fn name_of(href: &str) -> String {
    crate::store::Digest::of(href.as_bytes()).hex()
}

/// One thread that does the documents' disk work in the order it was asked for.
mod writer {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Condvar, Mutex, OnceLock};

    type Job = Box<dyn FnOnce() + Send>;

    struct Queue {
        tx: Mutex<Option<Sender<Job>>>,
        /// Jobs asked for and not yet done.
        pending: Mutex<usize>,
        idle: Condvar,
    }

    fn queue() -> &'static Queue {
        static QUEUE: OnceLock<Queue> = OnceLock::new();
        QUEUE.get_or_init(|| Queue { tx: Mutex::new(None), pending: Mutex::new(0), idle: Condvar::new() })
    }

    fn done(q: &Queue) {
        let mut n = q.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *n = n.saturating_sub(1);
        if *n == 0 {
            q.idle.notify_all();
        }
    }

    /// Runs `job` on the documents' thread (or here, when that thread can't be had).
    pub fn run(job: Job) {
        let q = queue();
        *q.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        let mut tx = q.tx.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if tx.is_none() {
            let (send, receive) = channel::<Job>();
            let spawned = std::thread::Builder::new().name("dav-documents".into()).spawn(move || {
                for job in receive {
                    // (A job that fails is a document not kept: the cache's way.)
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    done(queue());
                }
            });
            if spawned.is_ok() {
                *tx = Some(send);
            }
        }
        let job = match tx.as_ref() {
            Some(send) => match send.send(job) {
                Ok(()) => return,
                Err(back) => {
                    *tx = None;
                    back.0
                }
            },
            None => job,
        };
        drop(tx);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        done(q);
    }

    /// Whether anything asked for is not yet done: a refusal may still be recorded.
    pub fn busy() -> bool {
        *queue().pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner) > 0
    }

    /// Waits until everything asked for is done.
    pub fn settle() {
        let q = queue();
        let mut n = q.pending.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        while *n > 0 {
            n = q.idle.wait(n).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }
}

pub use writer::{busy, settle};

/// Queues `job` on the documents' thread, for a test that needs it held.
#[cfg(test)]
pub(crate) use writer::run as queue;

/// A folder of documents: an account's, or its cards'.
#[derive(Clone, Debug)]
pub(crate) struct Folder {
    mailbox: PathBuf,
    /// Its place in the mailbox's folder of documents (`5`, `5/cards`).
    place: String,
}

/// A [`Folder`] as the mailbox is kept now.
struct Now {
    /// The mailbox's folder of documents. Each step from it to `dir` is a folder of its own, or nothing is
    /// listed, read, written or removed there.
    root: PathBuf,
    dir: PathBuf,
    vault: Option<Arc<Vault>>,
    /// By which anything there is removed.
    ground: Ground,
}

/// What a document's sealing is bound to: where it is kept, and its name there.
fn bound(place: &str, name: &str) -> Vec<u8> {
    [place.as_bytes(), b"/", name.as_bytes()].concat()
}

impl Folder {
    pub(crate) fn of(mailbox_file: &Path, account: Id) -> Folder {
        Folder { mailbox: mailbox_file.to_path_buf(), place: account.to_string() }
    }

    /// `None`: an encrypted mailbox whose key isn't here, or a file that can't be read. Nothing is
    /// kept then, and nothing removed.
    fn now(&self) -> Option<Now> {
        let (file, vault) = crate::store::kept_at(&self.mailbox).ok()?;
        let root = crate::store::dav_dir_at(&file);
        let dir = self.place.split('/').fold(root.clone(), |dir, part| dir.join(part));
        let ground = Ground::of(&self.mailbox, &file, &root);
        Some(Now { root, dir, vault, ground })
    }

    /// The whole file of `href` as it was put.
    fn read(&self, href: &str) -> std::io::Result<Vec<u8>> {
        let gone = || std::io::Error::from(std::io::ErrorKind::NotFound);
        let now = self.now().ok_or_else(gone)?;
        let name = name_of(href);
        let on_disk = disk_name(now.vault.as_deref(), &name);
        let mut stored = Vec::new();
        now.open(&on_disk)?.take(MAX_STORED + 1).read_to_end(&mut stored)?;
        if stored.len() as u64 > MAX_STORED {
            return Err(gone());
        }
        let Some(vault) = now.vault else { return Ok(stored) };
        opened(&vault, &self.place, &on_disk, stored).filter(|(was, _)| *was == name).map(|(_, bytes)| bytes).ok_or_else(gone)
    }
}

impl Now {
    /// The document called `on_disk`, open to be read. An error other than [`std::io::ErrorKind::NotFound`]
    /// when what is there, or on the way there, isn't ours to read.
    fn open(&self, on_disk: &str) -> std::io::Result<std::fs::File> {
        if !folder_within(&self.root, &self.dir)? {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        open_plain(&self.dir.join(on_disk))
    }
}

/// The most a document takes on disk: with the line before it, and its name when it is sealed.
const MAX_STORED: u64 = (MAX_RAW + 2 * NAME + 1) as u64 + EXTRA;

/// Opens `file` to be read when it is a plain file: nothing else is waited for, nor followed.
fn open_plain(file: &Path) -> std::io::Result<std::fs::File> {
    crate::store::open_own(file, |o| o.read(true))
}

/// Whether `file` is named as a document is on disk, or as one being written ([`write_cached`]): so
/// it was in every version.
fn is_ours(file: &str) -> bool {
    crate::store::Digest::parse(file.strip_suffix(".tmp").unwrap_or(file)).is_some()
}

/// What the document `name` is called on disk.
fn disk_name(vault: Option<&Vault>, name: &str) -> String {
    match (vault, crate::store::Digest::parse(name)) {
        (Some(vault), Some(name)) => vault.name(Role::Document, &name.bytes()).iter().map(|b| format!("{b:02x}")).collect(),
        _ => name.to_string(),
    }
}

/// `bytes`, the document `name`, sealed as the file `on_disk` of the folder `place`. Its name goes
/// in with it: what it is called on disk doesn't tell it.
fn sealed(vault: &Vault, place: &str, on_disk: &str, name: &str, bytes: &[u8]) -> std::io::Result<Vec<u8>> {
    vault.seal(Role::Document, &bound(place, on_disk), &[name.as_bytes(), bytes].concat())
}

/// The name and the bytes [`sealed`] was given.
fn opened(vault: &Vault, place: &str, on_disk: &str, stored: Vec<u8>) -> Option<(String, Vec<u8>)> {
    let mut all = vault.open(Role::Document, &bound(place, on_disk), stored)?;
    let bytes = if all.len() >= NAME { all.split_off(NAME) } else { return None };
    String::from_utf8(all).ok().filter(|name| crate::store::Digest::parse(name).is_some()).map(|name| (name, bytes))
}

/// How long [`name_of`] is.
const NAME: usize = 64;

/// Every document in `from`, a mailbox's folder of them, sealed with `was`, into `to`, sealed with
/// `is` (`None`: neither): a mailbox being encrypted or decrypted ([`crate::store::convert`]). A
/// document that can't be read is one not kept: it is asked for again. An error when a link is in the
/// place of one of the folders: what it leads to isn't copied, nor left out unsaid. Nothing may be writing
/// any.
pub(crate) fn copy_all(from: &Path, to: &Path, was: Option<&Vault>, is: Option<&Vault>) -> std::io::Result<()> {
    if !std::fs::symlink_metadata(from).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    if let Some(dir) = linked_place(from) {
        return Err(std::io::Error::other(format!("{}: a link is in a folder's place", dir.display())));
    }
    for account in std::fs::read_dir(from)?.flatten().take(200_000) {
        let Some(account) = account.file_name().to_str().filter(|n| account_of(n).is_some()).map(str::to_string) else { continue };
        for place in [account.clone(), format!("{account}/cards")] {
            let path = |root: &Path| place.split('/').fold(root.to_path_buf(), |dir, part| dir.join(part));
            let (src, dst) = (path(from), path(to));
            for (entry, kind) in listing_within(from, &src, MOST, &Cell::new(false)) {
                let Some(file) = entry.file_name().to_str().filter(|n| crate::store::Digest::parse(n).is_some()).map(str::to_string) else {
                    continue;
                };
                let mut stored = Vec::new();
                if !kind.is_file()
                    || !open_plain(&entry.path()).and_then(|f| f.take(MAX_STORED + 1).read_to_end(&mut stored)).is_ok_and(|n| n as u64 <= MAX_STORED)
                {
                    continue;
                }
                let read = match was {
                    Some(vault) => opened(vault, &place, &file, stored),
                    None => Some((file, stored)),
                };
                let Some((name, bytes)) = read else { continue };
                let on_disk = disk_name(is, &name);
                let bytes = match is {
                    Some(vault) => sealed(vault, &place, &on_disk, &name, &bytes)?,
                    None => bytes,
                };
                make_within(to, &dst)?;
                write_cached(&dst, &on_disk, &bytes)?;
            }
        }
    }
    Ok(())
}

/// The first folder of an account, or of its cards, in `root`, a mailbox's folder of documents, that is a
/// link.
pub(crate) fn linked_place(root: &Path) -> Option<PathBuf> {
    let is_link = |dir: &PathBuf| matches!(kind_within(root, dir), Ok(Some(kind)) if kind.is_symlink());
    listing_within(root, root, MOST, &Cell::new(false))
        .filter(|(entry, _)| entry.file_name().to_str().is_some_and(|n| account_of(n).is_some()))
        .flat_map(|(entry, _)| [entry.path(), entry.path().join("cards")])
        .find(is_link)
}

/// Makes the folder `dir`, which is `root` or in it, and those on the way: each a folder of its own, looked
/// at before anything is made and after. Not the folder `root` is in: with that gone (moved, or on a drive that
/// isn't there) one of its name would be taken for it.
fn make_within(root: &Path, dir: &Path) -> std::io::Result<()> {
    if !folder_within(root, dir)? {
        std::fs::metadata(root.parent().filter(|at| !at.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
        crate::store::create_private_dir_all(dir)?;
        folder_within(root, dir)?;
    }
    Ok(())
}

/// The documents of the mailbox file `file` that an earlier version kept beside the link `link` it
/// is opened through, brought beside the file, sealed with `vault` when it is encrypted. Where there
/// are some already, those are the ones in use, and the link's go: a document that isn't here is asked
/// for again. They are brought whole: into a folder beside theirs that takes its name last. Not while
/// another program has the mailbox.
pub(crate) fn bring(link: &Path, file: &Path, vault: Option<&Vault>) {
    let mut name = link.file_name().unwrap_or_default().to_os_string();
    name.push(".dav");
    let (from, to) = (link.with_file_name(name), crate::store::dav_dir(file));
    // (What a run that stopped half way left, in either form, also where nothing is to be brought any more.)
    let half = crate::store::half_brought(file);
    let (ground, beside_link) = (Ground::of(file, file, file), Ground::of(&from, &from, &from));
    if half.iter().any(|dir| std::fs::symlink_metadata(dir).is_ok())
        && let Ok(_ours) = crate::mailbox_lock::share(file)
    {
        for dir in half.iter().filter(|_| ground.holds()) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
    // (One folder by two names is where it belongs.)
    let one = std::fs::canonicalize(&from).is_ok_and(|from| std::fs::canonicalize(&to).is_ok_and(|to| to == from));
    if from == to || one || !matches!(root_state(&from), Ok(Root::Folder)) {
        return;
    }
    let Ok(_ours) = crate::mailbox_lock::share(file) else { return };
    let brought = match root_state(&to) {
        Ok(Root::Folder) => Ok(()),
        Ok(Root::Missing) if vault.is_none() && std::fs::rename(&from, &to).is_ok() => return,
        Ok(Root::Missing) => {
            let part = crate::store::bringing(&to);
            let clear = || match std::fs::symlink_metadata(&part) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e),
                Ok(_) if ground.holds() => std::fs::remove_dir_all(&part),
                Ok(_) => Err(anothers()),
            };
            let made = clear().and_then(|()| copy_all(&from, &part, None, vault)).and_then(|()| match root_state(&part)? {
                Root::Missing => Ok(()),
                _ => std::fs::rename(&part, &to),
            });
            made.inspect_err(|_| {
                let _ = clear();
            })
        }
        Ok(Root::Other) => Err(std::io::Error::other("something else is in their place")),
        Err(e) => Err(e),
    };
    let removed = brought.and_then(|()| if beside_link.holds() { std::fs::remove_dir_all(&from) } else { Err(anothers()) });
    if let Err(e) = removed {
        log::warn!("{}: the documents kept there couldn't be brought beside the mailbox file ({e})", from.display());
    }
}

/// Where the cards of the account's address books are kept ([`crate::dav_cards`]): a folder of
/// their own in the account's, with a cap of their own, so that the calendars' documents and these
/// never make room for each other.
pub(crate) fn cards_folder(mailbox_file: &Path, account: Id) -> Folder {
    Folder { mailbox: mailbox_file.to_path_buf(), place: format!("{account}/cards") }
}

// How many times a folder was listed, and a document read (for tests, which count work instead of timing it).
#[cfg(test)]
thread_local! {
    pub(crate) static LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The most entries of a folder that are looked at.
const MOST: usize = 200_000;

/// The folder of an account's documents as it stands during one taking-in: listed once, with what
/// is kept in it and how much, so that a thousand changes are a thousand writes and not a thousand
/// looks at the folder. When there is no room, the order documents go in is worked out once (from
/// the events' ends, asked for once) and kept up to date as documents come and go, so that a
/// thousand documents that find no room are not a thousand looks at the events.
pub struct Store {
    folder: Folder,
    /// What its files are named with: what is held is known by their names on disk.
    vault: Option<Arc<Vault>>,
    /// Something else is in the folder's place, or on the way to it: nothing is kept.
    in_the_way: bool,
    held: HashMap<String, u64>,
    total: u64,
    /// Something was written: the folder is flushed once, when the store goes.
    wrote: bool,
    /// The documents by the end of their events, the earliest first: built at the first need.
    /// An entry whose end is no longer the one in `ends` (the document was kept again since) is
    /// passed over when it comes up.
    order: Option<BinaryHeap<Reverse<(i64, String)>>>,
    ends: HashMap<String, i64>,
}

impl Store {
    /// Lists the account's folder (once), as it is when what was queued is done. A folder that
    /// isn't there is empty.
    pub fn open(mailbox_file: &Path, account: Id) -> Store {
        Store::open_in(Folder::of(mailbox_file, account))
    }

    /// [`Store::open`], of the folder `dir`.
    pub(crate) fn open_in(folder: Folder) -> Store {
        // lean: waits on the writer on the caller's thread (the window's, for `sync.applyDav`):
        // queued writes are capped per account, so the wait is short; listing and keeping on the
        // writer itself if it shows.
        settle();
        #[cfg(test)]
        LISTINGS.with(|n| n.set(n.get() + 1));
        let mut held: HashMap<String, u64> = HashMap::new();
        let mut total: u64 = 0;
        let now = folder.now();
        let mut in_the_way = false;
        if let Some(now) = &now {
            in_the_way = folder_within(&now.root, &now.dir).is_err();
            for (entry, _) in listing_within(&now.root, &now.dir, MOST, &Cell::new(false)).filter(|(_, kind)| kind.is_file()) {
                let (Some(file), Ok(meta)) = (entry.file_name().to_str().filter(|n| is_ours(n)).map(str::to_owned), entry.metadata()) else {
                    continue;
                };
                total = total.saturating_add(meta.len());
                held.insert(file, meta.len());
            }
        }
        Store { folder, vault: now.and_then(|now| now.vault), in_the_way, held, total, wrote: false, order: None, ends: HashMap::new() }
    }

    /// The bytes the account's documents take, as far as this store knows.
    pub fn bytes(&self) -> u64 {
        self.total
    }

    /// Whether a document is kept for `href`.
    pub(crate) fn has_one(&self, href: &str) -> bool {
        self.held.contains_key(&self.on_disk(&name_of(href)))
    }

    fn on_disk(&self, name: &str) -> String {
        disk_name(self.vault.as_deref(), name)
    }

    /// Removes the file `name` (on the documents' thread) and lets go of it here.
    fn remove(&mut self, name: &str) {
        let (folder, file) = (self.folder.clone(), name.to_string());
        writer::run(Box::new(move || {
            crate::store::while_form_stays(|| {
                // (A mailbox that changed form meanwhile calls it otherwise: a sweep takes it.)
                if let Some(now) = folder.now() {
                    now.ground.remove(&now.dir.join(file));
                }
            });
        }));
        if let Some(size) = self.held.remove(name) {
            self.total = self.total.saturating_sub(size);
        }
        self.ends.remove(name);
    }

    /// Lets go of the document of `href`, whether or not it was there when the folder was listed.
    pub fn drop_one(&mut self, href: &str) {
        let name = self.on_disk(&name_of(href));
        self.remove(&name);
    }

    /// Keeps `raw`, which came with `etag`, for `href`, when it is small enough and there is room. `end` is when its events
    /// end (a series that never does: `i64::MAX`); `ends` is asked, at most once in the store's
    /// life, for the end of each document already kept, by name. When there is no room, the
    /// documents whose events ended first go first, never one that ends later than this one: a
    /// document older than everything held has no room made for it. Whether it was kept.
    pub fn keep(&mut self, href: &str, etag: &str, raw: &str, end: i64, ends: &dyn Fn() -> HashMap<String, i64>) -> bool {
        raw.len() <= MAX_RAW && self.put(href, [name_of(etag).as_bytes(), b"\n", raw.as_bytes()].concat(), end, ends)
    }

    /// [`Store::keep`], of the whole `bytes` of the file.
    pub(crate) fn put(&mut self, href: &str, bytes: Vec<u8>, end: i64, ends: &dyn Fn() -> HashMap<String, i64>) -> bool {
        if self.in_the_way {
            return false;
        }
        let plain = name_of(href);
        let name = self.on_disk(&plain);
        let needed = bytes.len() as u64;
        let own = self.held.get(&name).copied().unwrap_or(0);
        let after = |total: u64| total.saturating_sub(own).saturating_add(needed);
        if after(self.total) > MAX_ACCOUNT_RAW {
            if self.order.is_none() {
                let known: HashMap<String, i64> = ends().into_iter().map(|(name, end)| (self.on_disk(&name), end)).collect();
                let mut order = BinaryHeap::with_capacity(self.held.len());
                for file in self.held.keys() {
                    // (A file no event names goes before them all.)
                    let at = known.get(file).copied().unwrap_or(i64::MIN);
                    self.ends.insert(file.clone(), at);
                    order.push(Reverse((at, file.clone())));
                }
                self.order = Some(order);
            }
            // Down to a little under the cap, so that the next ones find room too.
            let target = MAX_ACCOUNT_RAW - MAX_ACCOUNT_RAW / 16;
            while after(self.total) > target {
                let Some(Reverse((at, file))) = self.order.as_mut().and_then(BinaryHeap::pop) else { break };
                if at > end {
                    // (Back in its place: it is later than this one, and so is all that follows.)
                    if let Some(order) = self.order.as_mut() {
                        order.push(Reverse((at, file)));
                    }
                    break;
                }
                if file == name || self.ends.get(&file) != Some(&at) {
                    continue;
                }
                self.remove(&file);
            }
            if after(self.total) > MAX_ACCOUNT_RAW {
                return false;
            }
        }
        let folder = self.folder.clone();
        writer::run(Box::new(move || {
            crate::store::while_form_stays(|| {
                // (An encrypted mailbox whose key isn't here: not kept.)
                let Some(now) = folder.now() else { return };
                let file = disk_name(now.vault.as_deref(), &plain);
                let bytes = match &now.vault {
                    None => bytes,
                    Some(vault) => match sealed(vault, &folder.place, &file, &plain, &bytes) {
                        Ok(bytes) => bytes,
                        Err(_) => return,
                    },
                };
                if let Err(e) = make_within(&now.root, &now.dir).and_then(|()| write_cached(&now.dir, &file, &bytes)) {
                    log::debug!("{}: a document wasn't kept ({e})", now.dir.display());
                }
            });
        }));
        self.wrote = true;
        self.total = after(self.total);
        self.held.insert(name.clone(), needed);
        if let Some(order) = self.order.as_mut() {
            order.push(Reverse((end, name.clone())));
            self.ends.insert(name, end);
        }
        true
    }
}

impl Drop for Store {
    /// The folder is flushed once for everything written into it (the files themselves are not:
    /// they are a cache, see the module's note).
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.wrote {
            let folder = self.folder.clone();
            writer::run(Box::new(move || {
                let own = folder.now().filter(|now| matches!(folder_within(&now.root, &now.dir), Ok(true)));
                if let Some(Ok(dir)) = own.map(|now| std::fs::File::open(&now.dir)) {
                    let _ = dir.sync_all();
                }
            }));
        }
    }
}

/// Writes `bytes` as the file `name` in `dir`: to a file beside it, renamed over it when whole, so
/// that a reader sees the old document or the new one and never half of one. Not flushed to the
/// disk ([`Store`]'s drop flushes the folder once).
fn write_cached(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.join(format!("{name}.tmp"));
    let written = crate::store::create_private_replacing(&tmp).and_then(|mut file| file.write_all(bytes));
    let done = written.and_then(|()| std::fs::rename(&tmp, dir.join(name)));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Whether the first line of a kept file says its document came with `etag`. An empty `etag` (the
/// event waits for its next read, or its server gives none) is any.
fn came_with(line: &[u8], etag: &str) -> bool {
    line.len() == name_of(etag).len() && (etag.is_empty() || line == name_of(etag).as_bytes())
}

/// The document kept for `href` as it came with `etag`, if it is. None is an answer to expect
/// (module's note).
pub fn read(mailbox_file: &Path, account: Id, href: &str, etag: &str) -> Option<String> {
    settle();
    #[cfg(test)]
    READS.with(|n| n.set(n.get() + 1));
    let bytes = Folder::of(mailbox_file, account).read(href).ok()?;
    let at = bytes.iter().position(|b| *b == b'\n')?;
    let (line, raw) = (bytes.get(..at)?, bytes.get(at.checked_add(1)?..)?);
    if raw.len() > MAX_RAW || !came_with(line, etag) {
        return None;
    }
    String::from_utf8(raw.to_vec()).ok()
}

/// The whole file kept for `href` in `folder`, as it was put ([`Store::put`]): a contact's
/// card, which says its ETag itself.
pub(crate) fn read_in(folder: &Folder, href: &str) -> Option<String> {
    settle();
    let bytes = folder.read(href).ok()?;
    if bytes.len() > MAX_RAW {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Whether the document kept for `href` came without an ETag.
pub(crate) fn has_untagged(mailbox_file: &Path, account: Id, href: &str) -> bool {
    settle();
    let bytes = Folder::of(mailbox_file, account).read(href).unwrap_or_default();
    bytes.get(..NAME) == Some(name_of("").as_bytes()) && bytes.get(NAME) == Some(&b'\n')
}

/// Whether a document is kept for `href` as it came with `etag`. One that is there and can't be
/// looked into just now is, and so is any while something else is in the place of its folder.
pub fn has(mailbox_file: &Path, account: Id, href: &str, etag: &str) -> bool {
    settle();
    let folder = Folder::of(mailbox_file, account);
    let Some(now) = folder.now() else { return false };
    let mut line = Vec::new();
    let long = name_of(etag).len().saturating_add(1) as u64;
    // (A sealed one is opened whole, or not at all.)
    if now.vault.is_some() {
        return match folder.read(href) {
            Ok(bytes) => {
                let line = bytes.get(..NAME).unwrap_or(&[]);
                bytes.get(NAME) == Some(&b'\n') && came_with(line, etag)
            }
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        };
    }
    match now.open(&name_of(href)).and_then(|file| file.take(long).read_to_end(&mut line)) {
        Ok(_) => line.pop() == Some(b'\n') && came_with(&line, etag),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// What isn't a folder on the way from `root` to `dir` (either among it), where there should be one.
fn in_the_way(root: &Path, dir: &Path) -> Option<PathBuf> {
    let mut steps: Vec<&Path> = dir.ancestors().take_while(|step| step.starts_with(root)).collect();
    steps.reverse();
    steps.into_iter().find(|step| is_no_folder(step)).map(Path::to_path_buf)
}

/// Whether something is at `folder` that isn't a folder of its own.
pub(crate) fn is_no_folder(folder: &Path) -> bool {
    std::fs::symlink_metadata(folder).is_ok_and(|m| !m.is_dir())
}

/// What is in the place of the folder of the account's documents, or of one it is in: none of them can be
/// read, nor any kept, while it is.
pub(crate) fn elsewhere(mailbox_file: &Path, account: Id) -> Option<PathBuf> {
    if crate::store::out_of_reach(mailbox_file) {
        return Some(crate::store::dav_dir(mailbox_file));
    }
    Folder::of(mailbox_file, account).now().and_then(|now| in_the_way(&now.root, &now.dir))
}

/// [`elsewhere`], of the account's cards.
pub(crate) fn cards_elsewhere(mailbox_file: &Path, account: Id) -> Option<PathBuf> {
    if crate::store::out_of_reach(mailbox_file) {
        return Some(crate::store::dav_dir(mailbox_file));
    }
    cards_folder(mailbox_file, account).now().and_then(|now| in_the_way(&now.root, &now.dir))
}

/// Whether the account's documents can't be read just now, whatever keeps them from it: nothing that waits for one
/// is given up for want of it.
pub(crate) fn unreadable_now(mailbox_file: &Path, account: Id) -> bool {
    Folder::of(mailbox_file, account).now().is_none_or(|now| folder_within(&now.root, &now.dir).is_err())
}

/// Whether the account's cards can't be read just now, whatever keeps them from it.
pub(crate) fn cards_in_the_way(mailbox_file: &Path, account: Id) -> bool {
    cards_folder(mailbox_file, account).now().is_none_or(|now| folder_within(&now.root, &now.dir).is_err())
}

/// Lets go of the document of `href`.
pub fn drop_one(mailbox_file: &Path, account: Id, href: &str) {
    let (folder, name) = (Folder::of(mailbox_file, account), name_of(href));
    writer::run(Box::new(move || {
        crate::store::while_form_stays(|| {
            if let Some(now) = folder.now() {
                now.ground.remove(&now.dir.join(disk_name(now.vault.as_deref(), &name)));
            }
        });
    }));
}

/// Lets go of every document of the account that `hrefs` doesn't name (and of any half-written
/// one a run left behind). Only a folder of its own is swept, and only files with a document's name
/// go; where something else is in its place, that is said as a refused removal is.
pub fn sweep(mailbox_file: &Path, account: Id, hrefs: &HashSet<String>) {
    sweep_in(Folder::of(mailbox_file, account), hrefs);
}

/// [`sweep`], of `folder` (a folder in it is left alone).
pub(crate) fn sweep_in(folder: Folder, hrefs: &HashSet<String>) {
    let keep: HashSet<String> = hrefs.iter().map(|h| name_of(h)).collect();
    writer::run(Box::new(move || crate::store::while_form_stays(|| sweep_now(&folder, &keep))));
}

fn sweep_now(folder: &Folder, keep: &HashSet<String>) {
    let Some(now) = folder.now() else { return };
    let keep: HashSet<String> = keep.iter().map(|name| disk_name(now.vault.as_deref(), name)).collect();
    if let Err(e) = folder_within(&now.root, &now.dir) {
        let folder_there = in_the_way(&now.root, &now.dir).unwrap_or(now.root);
        return record(&place(&folder.mailbox), folder_there, &e);
    }
    for (entry, _) in now.ground.listing(&now.dir, MOST, &Cell::new(false)) {
        if entry.file_name().to_str().is_some_and(|file| is_ours(file) && !keep.contains(file)) {
            now.ground.remove(&entry.path());
        }
    }
}

/// How many refusals are kept for one mailbox file; the rest are counted.
const MAX_REFUSED: usize = 32;

/// What marks a folder that is on its way out: `<account>.gone-<unique>`.
const GONE: &str = ".gone-";

/// `name` as an account's id, when it is exactly what [`Id`]'s `to_string` makes.
fn account_of(name: &str) -> Option<Id> {
    name.parse::<Id>().ok().filter(|id| id.to_string() == name)
}

/// Whether `name` is a folder on its way out, as [`let_go`] names one.
fn is_gone(name: &str) -> bool {
    name.split_once(GONE)
        .is_some_and(|(id, rest)| account_of(id).is_some() && !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

/// A name no other folder has had, in this run or an earlier one.
fn gone_name(account: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{account}{GONE}{nanos}-{}-{n}", std::process::id())
}

/// What `root` (the mailbox's `.dav` folder) is.
enum Root {
    Folder,
    Missing,
    /// A link, or a file: never followed.
    Other,
}

/// What `root` is; an error when it can't be inspected.
fn root_state(root: &Path) -> std::io::Result<Root> {
    match std::fs::symlink_metadata(root) {
        Ok(m) if m.is_dir() => Ok(Root::Folder),
        Ok(_) => Ok(Root::Other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Root::Missing),
        Err(e) => Err(e),
    }
}

/// Lets go of everything kept for the account. The account's folder is first renamed to a name
/// that is no account's ([`GONE`]), which needs no more than the right to write in `.dav`, and
/// then removed; when the rename is refused, what can be removed is removed where it is. What the
/// computer refuses is kept for the window to say ([`take_refused`]); when and by whom it is tried
/// again depends on what was refused (see the module's notes on folders). A folder that isn't
/// there is no error. `mailbox` is the mailbox file's [`place`], worked out by its opener.
pub fn drop_all(mailbox: &Path, account: Id) {
    let mailbox = mailbox.to_path_buf();
    writer::run(Box::new(move || {
        crate::store::while_form_stays(|| {
            let Ok(file) = crate::store::place_of(&mailbox) else {
                return record(&mailbox, crate::store::dav_dir(&mailbox), &anothers());
            };
            let root = crate::store::dav_dir_at(&file);
            match root_state(&root) {
                Ok(Root::Folder) => let_go(&mailbox, &root, &account.to_string(), &Ground::of(&mailbox, &file, &root)),
                Ok(Root::Missing) => {}
                Ok(Root::Other) => record(&mailbox, root, &std::io::Error::other("it is a link or not a folder")),
                Err(e) => record(&mailbox, root, &e),
            }
        });
    }));
}

/// Why nothing goes from a folder that took the place of the mailbox's.
fn anothers() -> std::io::Error {
    std::io::Error::other("it is another mailbox's")
}

/// Renames the folder `name` of `root` out of the way and removes it; when the rename is refused,
/// removes what can be removed where it is.
fn let_go(mailbox: &Path, root: &Path, name: &str, ground: &Ground) {
    let (live, gone) = (root.join(name), root.join(gone_name(name)));
    if !ground.holds() {
        return record(mailbox, live, &anothers());
    }
    match std::fs::rename(&live, &gone) {
        Ok(()) => {
            resolve(mailbox, &live);
            remove_folder(mailbox, gone, ground);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => resolve(mailbox, &live),
        Err(_) => remove_folder(mailbox, live, ground),
    }
}

/// Tries again what an earlier run couldn't let go of in the mailbox's own `.dav` folder: the
/// folders on their way out ([`GONE`]), which no account uses the names of, by any opener. Only a
/// folder named as one on its way out is looked at, and no link is followed. A `.dav` that is
/// missing, a link or a file is nothing to do (only [`drop_all`], which has documents to let go
/// of, says so); one that can't be inspected or read is said. `mailbox` is the mailbox file's
/// [`place`].
pub fn retry_removals(mailbox: &Path) {
    let mailbox = mailbox.to_path_buf();
    writer::run(Box::new(move || {
        // (What is there then is another mailbox's.)
        let Ok(file) = crate::store::place_of(&mailbox) else { return };
        let root = crate::store::dav_dir_at(&file);
        match root_state(&root) {
            Ok(Root::Folder) => {}
            Ok(_) => return,
            Err(e) => return record(&mailbox, root, &e),
        }
        let entries = match std::fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(e) => return record(&mailbox, root, &e),
        };
        resolve(&mailbox, &root);
        let ground = Ground::of(&mailbox, &file, &root);
        for entry in entries.take(200_000) {
            match entry {
                Ok(entry) if entry.file_name().to_str().is_some_and(is_gone) => remove_folder(&mailbox, entry.path(), &ground),
                Ok(_) => {}
                Err(e) => record(&mailbox, root.clone(), &e),
            }
        }
    }));
}

/// A folder that stays because the computer refused to let go of it (the reason is in the log).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub folder: PathBuf,
}

/// The refusals of one mailbox file not yet said: the first [`MAX_REFUSED`] folders, and the
/// folders past those (at most [`MAX_OVERFLOW`]), named so that a host can tell the same folder
/// refused again from a new one.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Refusals {
    pub folders: Vec<Refused>,
    pub more: Vec<PathBuf>,
}

/// The most folders named past [`MAX_REFUSED`] for one mailbox file.
const MAX_OVERFLOW: usize = 4096;

/// The refusals not yet said, by the mailbox file whose documents they are: the first
/// [`MAX_REFUSED`] folders of each, and the folders past those (a bounded set, so that the same
/// folder refused again is not counted twice).
#[derive(Default)]
struct Pending {
    kept: Vec<(PathBuf, Refused)>,
    more: HashMap<PathBuf, HashSet<PathBuf>>,
}

static REFUSED: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

/// The one spelling of where the mailbox file is, however it was opened (relative, with `..`,
/// through a linked folder): its folder resolved when that can be, else the path as given. Its own
/// name is kept: what is refused is said of the mailbox by the name it was opened by. Refusals, and the
/// folders they name, are kept and found under it (#3059 review). It touches the file system, so
/// a host works it out once, when the mailbox is opened or kept elsewhere
/// ([`crate::Session::mailbox_place`]), never each frame.
pub fn place(mailbox_file: &Path) -> PathBuf {
    let (Some(dir), Some(name)) = (mailbox_file.parent(), mailbox_file.file_name()) else { return mailbox_file.to_path_buf() };
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    std::fs::canonicalize(dir).map_or_else(|_| mailbox_file.to_path_buf(), |dir| dir.join(name))
}

/// Removes `dir` (a folder that isn't there is no error), recording what the computer refuses
/// and forgetting a refusal it has now made good.
fn remove_folder(mailbox: &Path, dir: PathBuf, ground: &Ground) {
    if !ground.holds() {
        return record(mailbox, dir, &anothers());
    }
    let removed = match std::fs::symlink_metadata(&dir) {
        // (On Windows a link to a folder is removed as a folder is.)
        Ok(m) if !m.is_dir() => std::fs::remove_file(&dir).or_else(|e| std::fs::remove_dir(&dir).map_err(|_| e)),
        _ => std::fs::remove_dir_all(&dir),
    };
    match removed {
        Ok(()) => resolve(mailbox, &dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => resolve(mailbox, &dir),
        Err(e) => record(mailbox, dir, &e),
    }
}

/// Keeps a refusal for [`take_refused`] (once for each folder), and logs it.
fn record(mailbox: &Path, folder: PathBuf, e: &std::io::Error) {
    log::warn!("{}: couldn't be removed ({e})", folder.display());
    keep(mailbox, folder);
}

/// Keeps a refusal for [`take_refused`], once for each folder.
pub(crate) fn keep(mailbox: &Path, folder: PathBuf) {
    let mut guard = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let pending = guard.get_or_insert_with(Pending::default);
    if pending.kept.iter().any(|(m, r)| m == mailbox && r.folder == folder) || pending.more.get(mailbox).is_some_and(|more| more.contains(&folder)) {
        return;
    }
    if pending.kept.iter().filter(|(m, _)| m == mailbox).count() >= MAX_REFUSED {
        let more = pending.more.entry(mailbox.to_path_buf()).or_default();
        if more.len() < MAX_OVERFLOW {
            more.insert(folder);
        }
    } else {
        pending.kept.push((mailbox.to_path_buf(), Refused { folder }));
    }
}

/// `folder` is no longer refused: a refusal not yet said about it is dropped.
fn resolve(mailbox: &Path, folder: &Path) {
    let mut guard = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(pending) = guard.as_mut() else { return };
    pending.kept.retain(|(m, r)| !(m == mailbox && r.folder == folder));
    if let Some(more) = pending.more.get_mut(mailbox) {
        more.remove(folder);
    }
}

/// Whether any refusal is waiting to be said, for any mailbox: from memory alone.
pub fn any_refused() -> bool {
    let guard = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.as_ref().is_some_and(|p| !p.kept.is_empty() || p.more.values().any(|more| !more.is_empty()))
}

/// The refusals not yet said for the mailbox at `from` are now the mailbox's at `to` (Save As):
/// the folders stay where they are, and are said in the window that keeps the mailbox.
pub fn move_refused(from: &Path, to: &Path) {
    if from == to {
        return;
    }
    let mut guard = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(pending) = guard.as_mut() else { return };
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.kept).into_iter().partition(|(m, _)| m == from);
    pending.kept = rest;
    let more = pending.more.remove(from).unwrap_or_default();
    drop(guard);
    for folder in mine.into_iter().map(|(_, r)| r.folder).chain(more) {
        keep(to, folder);
    }
}

/// What the computer refused to let go of for the mailbox at `mailbox_file` (its [`place`]),
/// once: for a host to say.
pub fn take_refused(mailbox_file: &Path) -> Refusals {
    let mut guard = REFUSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(pending) = guard.as_mut() else { return Refusals::default() };
    let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut pending.kept).into_iter().partition(|(m, _)| m == mailbox_file);
    pending.kept = rest;
    Refusals {
        folders: mine.into_iter().map(|(_, r)| r).collect(),
        more: pending.more.remove(mailbox_file).map(|more| more.into_iter().collect()).unwrap_or_default(),
    }
}

#[cfg(test)]
#[path = "dav_raw_tests.rs"]
mod tests;
