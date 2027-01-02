// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An mbox file imported by its path (`file.import`, #3366), whatever its size: years of mail
//! exported in one file come to gigabytes.
//!
//! The file is read as a stream, a message at a time ([`MboxReader`]). Once the messages read hold
//! [`Caps::held`] bytes, their content goes to the content folder beside the mailbox file, as a
//! save would put it there, and what stays in memory is what an open mailbox holds of them: their
//! headers. Nothing goes into the mailbox before the whole file is read ([`Read`], put in by
//! [`crate::io::import_read`] in one step), so an import that fails or is cancelled leaves it as it
//! was, and the content already written is taken away again ([`crate::store::Written`]).
//!
//! The reading takes no `Session`: the window does it on a thread. The file is hostile: a message
//! over [`Caps::message`] bytes is passed over and counted, as are the messages after the most one
//! import takes ([`Caps::messages`], [`Caps::headers`]), and all of that is said. Those that are in
//! the folder already count for nothing, so that importing the file again may bring more (mail with no
//! Message-ID or date is never known to be here already, and comes in again).
//!
//! The mailbox may change while the file is read: what was so when the reading started (the folder,
//! the room there is, the mail left out as it is here) is looked at again when it is put in, and an
//! import for which it no longer is changes nothing.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use mailcraft_mime_model::{MboxItem, MboxReader};
use mailcraft_model::{AccountKind, Id, Message};
use serde_json::Value;

use crate::cmd::fail;
use crate::cmd::imported_dupes::{Key, Twins, identity};
use crate::io::{Format, MAX_FILE, MAX_IMPORT_MESSAGES};
use crate::spill::{Batch, Spill, Watched};
use crate::{CmdError, Session};

/// How far the reading of a file has come, and whether its owner has had enough: shared between
/// the thread that reads and the window that shows it.
#[derive(Default)]
pub struct Progress {
    read: AtomicU64,
    total: AtomicU64,
    messages: AtomicU64,
    cancelled: AtomicBool,
}

impl Progress {
    /// Ask the reading to stop: it ends with an error, and nothing has changed.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// (bytes read, bytes there are, messages read) so far.
    pub fn counts(&self) -> (u64, u64, u64) {
        (self.read.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed), self.messages.load(Ordering::Relaxed))
    }
}

/// What one import holds and takes at most.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Caps {
    /// Bytes of one message: a longer one is passed over.
    pub(crate) message: usize,
    /// Messages that come in.
    pub(crate) messages: usize,
    /// Bytes of the file whose messages are held whole before their content goes to disk.
    pub(crate) held: u64,
    /// Bytes the headers of all of them may come to in memory.
    pub(crate) headers: u64,
}

/// A file to read, with what of the mailbox its reading needs to know.
pub struct Job {
    path: PathBuf,
    name: String,
    folder: Id,
    /// The mailbox file, when there is one: content goes beside it.
    keep_at: Option<PathBuf>,
    /// The mail that is there already.
    have: Twins,
    /// A rule reads the header of mail on this computer as it came (else the mailbox drops it).
    keep_header: bool,
    caps: Caps,
}

/// An mbox file read, waiting to be put into the mailbox ([`crate::io::import_read`]).
pub struct Read {
    pub(crate) name: String,
    pub(crate) folder: Id,
    pub(crate) keep_at: Option<PathBuf>,
    pub(crate) messages: Vec<Arc<Message>>,
    /// What each of them needs the bytes it came as for.
    pub(crate) sealed: Vec<crate::io::Sealed>,
    /// Left out as they are in the folder already, or twice in the file.
    pub(crate) already: usize,
    /// What those are: one gone from the folder since must not be said to be there.
    pub(crate) left_out: HashSet<Key>,
    /// Passed over: larger than one message may be.
    pub(crate) too_large: usize,
    /// Not looked at, after the most one import takes.
    pub(crate) not_read: usize,
    /// (After the messages, which name it: let go of last.)
    pub(crate) written: Option<crate::store::Written>,
}

/// Whether the file at `path`, called `name`, is an mbox, as [`Format::detect`] says (a mailbox is
/// none, whatever it is called).
pub fn is_mbox(path: &Path, name: &str) -> bool {
    let mut head = Vec::new();
    crate::io::regular_file(path).is_ok_and(|f| f.take(512).read_to_end(&mut head).is_ok()) && Format::detect(name, &head) == Some(Format::Mbox)
}

/// What reading the mbox file at `path` for `folder` (the default: as [`crate::io::import`]) takes.
/// Refused here, before anything is read: a folder mail can't go to, and a file too large to hold
/// in memory where there is no mailbox file to put its content beside.
pub fn job(s: &Session, path: &str, name: &str, folder: Option<Id>) -> Result<Job, CmdError> {
    let folder = crate::io::mail_aimed_at(&s.mailbox, s.view.folder, folder, true)?;
    let len = std::fs::metadata(path).map_err(|e| fail(format!("{path}: {e}")))?.len();
    fits(path, len, s.path.is_some())?;
    // No more than the mailbox can be opened with again.
    let mb = &s.mailbox;
    let mut after = mb.clone();
    if crate::io::lands_in(mb, folder) == crate::io::Lands::Imported {
        // (The folder made for it, and its account, count too.)
        after.imported_folder(false)?;
    }
    let messages = MAX_IMPORT_MESSAGES.min(crate::store::max_json_items().saturating_sub(crate::store::items_of(&after)));
    if messages == 0 {
        return Err(fail("this mailbox holds as many messages as it can: nothing was imported"));
    }
    Ok(Job {
        path: path.into(),
        name: name.to_string(),
        folder,
        keep_at: s.path.clone(),
        have: Twins::of(mb, &crate::io::looked_in(mb, folder)),
        keep_header: mb.accounts.iter().any(|a| a.kind == AccountKind::Local && mb.keeps_header_as_it_came(a.id)),
        caps: Caps { message: usize::try_from(MAX_FILE).unwrap_or(usize::MAX), messages, held: 64 << 20, headers: crate::store::headers_cap() },
    })
}

/// An error for a file of `len` bytes that is too large to hold in memory, unless there is a mailbox
/// file (`kept`) to put its content beside.
fn fits(path: &str, len: u64, kept: bool) -> Result<(), CmdError> {
    if kept || len <= MAX_FILE {
        return Ok(());
    }
    Err(failed!(
        "{path} is larger than {mb} MB, the most that is imported into a mailbox that isn't saved yet: save the mailbox to a file first, then import again",
        path = path.to_string(),
        mb = MAX_FILE >> 20
    ))
}

/// Read the file of `job`. The heavy part: no `Session`, so that a host runs it on a thread.
pub fn read(job: Job, progress: &Progress) -> Result<Read, CmdError> {
    let show = job.path.display().to_string();
    let file = crate::io::regular_file(&job.path).map_err(|e| fail(format!("{show}: {e}")))?;
    let stamp = |file: &std::fs::File| file.metadata().map(|m| (m.len(), m.modified().ok())).map_err(|e| fail(format!("{show}: {e}")));
    let before = stamp(&file)?;
    // (It may have grown since the job was made.)
    fits(&show, before.0, job.keep_at.is_some())?;
    progress.total.store(before.0, Ordering::Relaxed);
    crate::spill::opened(&job.path);
    // (Never past the end it had: a file that keeps growing ends too.)
    let stop = || progress.is_cancelled();
    let count = |n: u64| {
        progress.read.fetch_add(n, Ordering::Relaxed);
    };
    let input = BufReader::with_capacity(1 << 20, Watched { inner: (&file).take(before.0), stop: &stop, count: &count });
    let read = read_from(input, job, progress)?;
    if progress.is_cancelled() {
        return Err(fail("cancelled"));
    }
    if stamp(&file)? != before || progress.counts().0 != before.0 {
        return Err(failed!(
            "{path} changed while it was read, so nothing was imported: import it again once no other program writes to it",
            path = show
        ));
    }
    Ok(read)
}

/// [`read`], from any reader.
pub(crate) fn read_from(input: impl BufRead, job: Job, progress: &Progress) -> Result<Read, CmdError> {
    let Job { path, name, folder, keep_at, mut have, keep_header, caps } = job;
    // (Before the messages, so that it is let go of after them.)
    let mut spill = Spill::new(keep_at.clone(), false, caps.held, caps.headers);
    let mut out = Read {
        name,
        folder,
        keep_at,
        messages: Vec::new(),
        sealed: Vec::new(),
        already: 0,
        left_out: HashSet::new(),
        too_large: 0,
        not_read: 0,
        written: None,
    };
    let (mut batch, mut full) = (Batch::default(), false);
    let mut mbox = MboxReader::new(input, caps.message);
    while let Some(item) = mbox.next() {
        let item = item.map_err(|e| if progress.is_cancelled() { fail("cancelled") } else { fail(format!("{}: {e}", path.display())) })?;
        if full || spill.full {
            out.not_read += 1;
            continue;
        }
        let bytes = match item {
            MboxItem::Message(bytes) => bytes,
            MboxItem::TooLarge(_) => {
                out.too_large += 1;
                continue;
            }
        };
        progress.messages.fetch_add(1, Ordering::Relaxed);
        let (mut m, sealed) = crate::io::read_message(&bytes);
        if !keep_header {
            (m.read_header, m.read_header_cut) = (String::new(), false);
        }
        if have.holds(&m) {
            out.already += 1;
            out.left_out.extend(identity(&m));
            continue;
        }
        if out.messages.len() >= caps.messages {
            full = true;
            out.not_read += 1;
            mbox.only_count();
            continue;
        }
        // (An Encrypted one may not come in for want of room: a later copy of it is held against it
        // only when they are put in.)
        if sealed != crate::io::Sealed::Encrypted {
            have.add(&m);
        }
        out.messages.push(Arc::new(m));
        out.sealed.push(sealed);
        spill.added(&mut out.messages, &mut batch, bytes.len() as u64)?;
        drop(bytes);
        if spill.full {
            mbox.only_count();
        }
    }
    // (A file that never held that much goes to disk with the next save, as any import does.)
    if batch.spilled() {
        spill.flush(&mut out.messages, &mut batch)?;
    }
    out.written = spill.into_written();
    Ok(out)
}

/// `file.import` of an mbox file by its path: read here and put in, in one go.
pub(crate) fn run(s: &mut Session, path: &str, name: &str, folder: Option<Id>) -> Result<Value, CmdError> {
    let read = read(job(s, path, name, folder)?, &Progress::default())?;
    crate::io::import_read(s, read)
}

#[cfg(test)]
impl Job {
    pub(crate) fn with_caps(mut self, change: impl FnOnce(&mut Caps)) -> Job {
        change(&mut self.caps);
        self
    }
}
