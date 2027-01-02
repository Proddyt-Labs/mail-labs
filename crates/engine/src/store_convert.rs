// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turning a mailbox's encryption on and off: the whole of it written in the other form beside
//! itself, read back, and only then put in its place.
//!
//! In this order, each step on the disk before the next:
//!
//! 1. `<file>.converting`, which says that a conversion began and to which form.
//! 2. Every body, attachment and header block, read from the folder of the form there is, checked,
//!    and written into the folder of the other ([`super::seal`]): what the mailbox file names, and
//!    whatever else is there (an Undo step may still want it).
//! 3. The mailbox file in the other form, under a temporary name; read back whole and compared
//!    record by record, and every piece it names read back from the new folder.
//! 4. While nothing else may write beside the mailbox ([`super::form_gate`]): content that came
//!    meanwhile and the calendars' documents, and the new file renamed over the old. This rename is
//!    the switch.
//! 5. The old form's folder, documents and word index go; when encryption was turned on, so do the
//!    plain copies MailCraft kept beside the mailbox ([`plain_copies`]). Then `<file>.converting`.
//!
//! **Stopped at any point, one form is complete, and it is the one the mailbox file has.** Before
//! step 4 the old form is as it was, to the byte; after it the new one has been read back already.
//!
//! **Only the run that has just written the new form, and read it back, removes the old one by
//! itself.** What a later start finds beside the mailbox it leaves where it is ([`look`]): a file put
//! back from a backup, another computer that shares the folder, or a mailbox begun anew at that path
//! can make a guess at which form is spare wrong, and that would cost mail. It is listed in File ›
//! Info ([`left_behind`]) and goes when the owner says so ([`remove_left`]), or is moved aside by
//! renaming ([`set_aside`]). Until then the encryption isn't changed again.
//!
//! **Only who holds the mailbox's lock** ([`crate::mailbox_lock`]) converts it or tidies up beside
//! it: to another program the folder being written looks like one left over.
//!
//! **What isn't here is never taken for gone.** Content that a cloud drive put away stops the
//! conversion before it begins, and so does content whose folder or pack isn't there (a share that
//! dropped, a folder still being copied), until its owner says that it is gone for good
//! ([`all_here`], [`Lost::looks_away`]). Content that is missing or damaged stops it before the
//! switch, unless its owner was told of it and said to go on ([`Refused::Missing`]): of that content,
//! by its names, and no other. And in step 5 the old form's folder loses only what the new one has: a
//! file or a pack that couldn't be read through, one that was missing and has come back, a cloud
//! drive's stand-in, and what an encrypted copy kept aside still names, stay, and are told.
//! `<file>.converting` lists them before the switch ([`Keep`]), and the plain copies the owner agreed
//! to lose ([`Agreed`]), so that a tidying after a crash keeps to the same.
//!
//! **Even then a folder goes only when `<file>.converting` and the mailbox file agree on which form is
//! the mailbox's** ([`Marker::standing`]): the marker says what both files are, whether the switch was
//! made, and on which computer; a file put back at that path, a new mailbox begun there, and a
//! folder kept in step between computers, of which one is still converting, look the same by their
//! form alone. And only when all that the mailbox file names is in its own folder
//! ([`is_complete`]). Otherwise nothing is touched, and the owner is told ([`Note`]).
//!
//! What was in the clear on the disk is removed as any file is. A drive that writes elsewhere what
//! it writes anew (every SSD), a snapshot or a backup may keep it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mailcraft_model::load_limit;

use super::index::{self, Coll, Fp, Key, Tail};
use super::seal::{self, MailboxId, MailboxKey, Role, Vault};
use super::*;

/// How far a conversion has got, for a window to show: pieces of content done, of how many (each
/// counts twice, written and read back).
#[derive(Debug, Default)]
pub struct ConvertProgress {
    done: AtomicU64,
    total: AtomicU64,
}

impl ConvertProgress {
    /// Done and total; the total is 0 until the content is counted.
    pub fn get(&self) -> (u64, u64) {
        let total = self.total.load(Ordering::Relaxed);
        (self.done.load(Ordering::Relaxed).min(total), total)
    }

    fn step(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
    }
}

/// What a conversion did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    /// Content files and header blocks in the new form.
    pub pieces: usize,
    /// Content and header lines the mailbox names that were missing or damaged already, and are so
    /// still: no more than the owner agreed to go on without.
    pub missing: usize,
    /// The encrypted copies kept aside (after damage, or another program's changes) that stay
    /// encrypted, with what they name, in a mailbox that was written in the clear.
    pub aside: Vec<PathBuf>,
    /// What of the old form, or of the copies to be removed, the computer refused to remove: for
    /// the owner to. After encryption was turned on these may hold mail in the clear.
    pub left: Vec<PathBuf>,
    /// What may be left of copies in the clear whose folder was exchanged for another before they were gone ([`MOVED`]):
    /// where that is now, or the bare name when it isn't found. Their old place is somebody else's.
    pub moved: Vec<PathBuf>,
    /// Another mailbox file took the place of the one just written before all of the old form was
    /// gone ([`REPLACED`]): what was left of it by then is there still.
    pub replaced: bool,
}

/// Why a mailbox wasn't converted. It is as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Bodies, attachments and header blocks that it names are missing or damaged, others than its
    /// owner agreed to go on without.
    Missing(Lost),
    /// (More than one thing to say: a line each.)
    Why(String),
}

/// Content the mailbox names that is missing or damaged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lost {
    /// Each piece once for each message that names it.
    count: usize,
    names: BTreeSet<Digest>,
    away: bool,
}

impl Lost {
    /// How many bodies, attachments and header blocks.
    pub fn count(&self) -> usize {
        self.count
    }

    /// The content folder, all the content in it or a whole pack isn't there, which is how a disk or
    /// share that isn't connected looks: the owner is asked first whether it is gone for good.
    pub fn looks_away(&self) -> bool {
        self.away
    }

    fn add(&mut self, hash: Digest) {
        self.count = self.count.saturating_add(1);
        self.names.insert(hash);
    }

    /// Whether the owner, who agreed to go on without `agreed`, was told of all of this.
    fn is_within(&self, agreed: &Lost) -> bool {
        (agreed.away || !self.away) && self.names.is_subset(&agreed.names)
    }
}

/// What the owner of a mailbox agreed to lose when it is encrypted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Agreed {
    /// The missing or damaged content they were told of ([`Refused::Missing`]).
    pub without: Lost,
    /// The plain copies they were shown ([`plain_copies`]). With any other there, nothing is
    /// converted ([`UNSHOWN`]).
    pub copies: Vec<PathBuf>,
}

impl From<String> for Refused {
    fn from(why: String) -> Refused {
        Refused::Why(why)
    }
}

impl From<&str> for Refused {
    fn from(why: &str) -> Refused {
        Refused::Why(why.into())
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Missing(lost) => write!(f, "{} parts of the mail are missing or damaged; nothing was changed", lost.count),
            Refused::Why(why) => f.write_str(why),
        }
    }
}

/// Why nothing is converted while a cloud drive has content put away.
pub const AWAY: &str =
    "a cloud drive put part of the mailbox's content away; nothing was changed: have the drive download the mailbox's folder, and try again";

/// Why nothing is converted while a cloud drive has a copy of the mailbox put away: whether it is
/// encrypted, and what it names, isn't known.
pub const COPY_AWAY: &str = "a cloud drive put away a copy of the mailbox that MailCraft kept beside it; nothing was changed: have the drive download the files beside the mailbox, and try again";

/// Why nothing is converted while what is noted beside the mailbox of its encryption can't be read.
pub const NOTE_AWAY: &str =
    "the file beside the mailbox that ends in .encryption can't be read; nothing was changed: make sure that you may read it, and try again";

/// Why nothing is converted, or tidied up, by a program that doesn't hold the mailbox's lock.
pub const ELSEWHERE: &str = "the mailbox is open in another MailCraft: close it there, and try again";

/// What is said, beside why a mailbox wasn't converted, when what was written of its other form
/// couldn't be removed again.
pub const REMAINS: &str = "Files written for the change couldn't be removed again, and may hold mail that isn't encrypted. Close what may be using them (a backup, a virus scanner), then remove them in File › Info.";

/// Said before [`Converted::moved`].
pub const MOVED: &str = "The folder these copies of the mailbox were in was moved or replaced while they were being removed. What is left of them may hold mail that isn't encrypted. Look for them where that folder is now, and remove them there, not in the folder that took its place:";

/// Why nothing is converted when there is a copy in the clear that its owner wasn't shown.
pub const UNSHOWN: &str =
    "a copy of the mailbox, or the report of an import, that you weren't shown turned up beside it; nothing was changed: start again to see it";

/// Why nothing is converted while what an earlier conversion left is still there ([`left_behind`]).
pub const LEFT_ALONE: &str = "files from an earlier change of the mailbox's encryption are still beside it; nothing was changed: File › Info lists them, and can remove them or move them aside";

/// Why what a conversion left isn't removed, though the owner asked for it ([`remove_left`]).
pub const UNFIT: &str = "the files from the earlier change don't fit the mailbox file there is now, and may hold the only copy of some mail; nothing was removed: move them aside instead";

/// What is said when the mailbox file turns into another one while what is beside it is removed
/// ([`Watch`]).
pub const REPLACED: &str = "the mailbox file was replaced by another one meanwhile (a cloud drive or a backup may have put an earlier one back), so the files beside it that weren't gone yet were kept. Close MailCraft, make sure that the mailbox file you want is in place, and start again: File › Info lists what is left";

/// Why a mailbox isn't encrypted when its file's name can't be written as text: its content is found
/// by that name.
pub const UNNAMEABLE: &str = "the mailbox file's name has characters that aren't text, so it can't be encrypted; nothing was changed: rename the file and its folders, and try again";

/// Why a file in the clear isn't opened where an encrypted mailbox was ([`in_sealed_place`]).
pub const PLAIN_HERE: &str = "an encrypted mailbox was kept here, but the mailbox file isn't encrypted, or is gone; it may have been replaced, or a change of its encryption may not have finished: open it in MailCraft's window to say what to do";

/// What a line of [`CONVERTING`] that names a plain copy to be removed begins with.
const COPY: &str = "copy ";

/// The end of the name of the file that says a conversion began.
pub(super) const CONVERTING: &str = ".converting";

/// The end of the name of the [`Note`].
pub(super) const NOTE: &str = ".encryption";

/// Encrypt the mailbox at `path` under `key`, which the host has already stored, and read back, by
/// `id`; what its owner `agreed` to lose goes. An error leaves the mailbox as it was.
pub fn encrypt(path: &Path, id: MailboxId, key: &MailboxKey, agreed: &Agreed, progress: &ConvertProgress) -> Result<Converted, Refused> {
    let vault = Arc::new(Vault::new(id, key).map_err(|e| e.to_string())?);
    convert(path, Some(vault), agreed, progress)
}

/// Write the encrypted mailbox at `path`, whose key is here, in the clear again, `without` the
/// missing or damaged content its owner was told of ([`Refused::Missing`]).
pub fn decrypt(path: &Path, without: &Lost, progress: &ConvertProgress) -> Result<Converted, Refused> {
    convert(path, None, &Agreed { without: without.clone(), copies: Vec::new() }, progress)
}

/// The families of copies kept beside a mailbox file ([`kept_aside`]).
const FAMILIES: [&str; 5] = [DAMAGED, CHANGED, FORMAT, crate::store_before::BEFORE, crate::store_before::AFTER];

/// Whether the copies kept beside the mailbox at `path` can be looked at, before its encryption is
/// turned on: an error ([`COPY_AWAY`]) when a cloud drive put one away.
pub fn copies_here(path: &Path) -> Result<(), String> {
    if copies_beside(path).iter().any(|p| is_stand_in(p)) { Err(COPY_AWAY.into()) } else { Ok(()) }
}

/// Where the mailbox opened at `path` has files beside it: its file, and the link it is opened
/// through, beside which earlier versions wrote its backups and reports.
///
/// A link it was opened through before counts too ([`Note::links`]), however it is opened now. Those in one folder
/// are named by one spelling of it, so that what is there is found by one name.
fn places(path: &Path) -> Vec<PathBuf> {
    let file = resolve(path);
    let noted = Note::read(&file).unwrap_or_default().links.into_iter().filter(|link| leads_here(link, &file));
    let mut out = vec![file.clone()];
    for link in (file != path).then(|| path.to_path_buf()).into_iter().chain(noted) {
        let dir = |p: &Path| fs::canonicalize(super::folder_of(p)).ok();
        let here = dir(&link).and_then(|at| out.iter().find(|p| dir(p).as_ref() == Some(&at)));
        let link = here.zip(link.file_name()).map(|(p, name)| p.with_file_name(name)).unwrap_or(link);
        if !out.contains(&link) {
            out.push(link);
        }
    }
    out
}

/// Whether `link`, which [`Note`] names, is a link to the mailbox file `file`. The note may come from
/// anywhere: nothing on another computer is asked for, and no place that isn't this mailbox's counts.
fn leads_here(link: &Path, file: &Path) -> bool {
    is_local(link)
        && fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink())
        && match (fs::canonicalize(link), fs::canonicalize(file)) {
            (Ok(to), Ok(file)) => to == file,
            _ => false,
        }
}

/// Whether `path` is a whole one, on a disk of this computer by its form.
fn is_local(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    path.is_absolute()
        && match path.components().next() {
            Some(Component::Prefix(p)) => matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
            _ => true,
        }
}

/// The link `path` as [`Note`] names it, when it is one to the mailbox file `file`.
fn link_line(path: &Path, file: &Path) -> Option<PathBuf> {
    let whole = std::path::absolute(path).ok()?;
    let is_line = whole.to_str().is_some_and(|name| !name.contains(char::is_control));
    (path != file && is_line && leads_here(&whole, file)).then_some(whole)
}

/// Every copy MailCraft kept beside the mailbox at `path`, in either form, a cloud drive's stand-ins
/// among them; and the reports of its imports.
fn copies_beside(path: &Path) -> Vec<PathBuf> {
    let mut out = kept_aside(&resolve(path), &FAMILIES);
    for place in places(path) {
        out.extend(crate::cmd::graph_switch::backups_of(&place));
        out.extend(crate::import_pst::reports_beside(&place).ours);
    }
    out.sort();
    out.dedup();
    out
}

/// What MailCraft kept in the clear beside the mailbox at `path`: copies of it (before its format
/// changed, after damage or another program's changes, before a Microsoft account was switched,
/// that one with [what is beside it](parts_of)), and the reports of its .pst imports, which name
/// folders and messages. Turning encryption on removes them, once its owner was shown them
/// ([`Agreed::copies`]). One a cloud drive put away is not among them ([`copies_here`]).
pub fn plain_copies(path: &Path) -> Vec<PathBuf> {
    let mut out = copies_beside(path);
    out.retain(|p| !is_stand_in(p) && fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file()) && !begins_sealed(p));
    let parts: Vec<PathBuf> = out.iter().flat_map(|copy| parts_of(copy)).collect();
    out.extend(parts);
    out.sort();
    out.dedup();
    out
}

/// What is beside `copy`, a copy of a mailbox in the clear, and is a part of it: its content, its documents and its
/// word index. (Without that copy, or beside an encrypted one, they may be all there is of it: then they are told
/// ([`in_the_clear`]) and stay.)
fn parts_of(copy: &Path) -> Vec<PathBuf> {
    let there = |p: &PathBuf| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() || m.is_file());
    [PLAIN, PLAIN_DAV, WORDS].map(|end| beside(copy, end)).into_iter().filter(there).collect()
}

/// The copies of the mailbox at `path` in the clear that are in the folder `dir` because it couldn't be saved in
/// its place ([`crate::cmd::file::keep_unsaved`]), with what is beside them. They may be the newest there are:
/// they are told, and never removed.
pub fn unsaved_in(dir: &Path, path: &Path) -> Vec<PathBuf> {
    let mut out = all_unsaved_in(dir, path);
    out.retain(|p| !begins_sealed(p));
    out
}

/// The mailboxes, whichever they are of, that are in the folder `dir` because they couldn't be saved in their place: the
/// files alone, the last kept at the end.
pub fn unsaved_mailboxes(dir: &Path) -> Vec<PathBuf> {
    let when = |name: &str| {
        let when = name.strip_suffix(&format!(".{}", crate::io::MAILBOX_EXT))?.rsplit_once(" unsaved ")?.1;
        when.parse::<u64>().ok().filter(|_| when.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut out: Vec<(u64, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_ENTRIES)
        .filter_map(|e| e.file_name().to_str().and_then(when).map(|when| (when, e.path())))
        .collect();
    out.sort();
    out.into_iter().map(|(_, path)| path).collect()
}

/// [`unsaved_in`], the encrypted ones too.
fn all_unsaved_in(dir: &Path, path: &Path) -> Vec<PathBuf> {
    let Some(start) = path.file_stem().and_then(|n| n.to_str()).map(|stem| format!("{stem} unsaved ")) else { return Vec::new() };
    let end = format!(".{}", crate::io::MAILBOX_EXT);
    let ours = |name: &str| {
        let file = [PLAIN, PLAIN_DAV, WORDS].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(name);
        let when = file.strip_prefix(&start).and_then(|rest| rest.strip_suffix(&end));
        when.is_some_and(|when| !when.is_empty() && when.bytes().all(|b| b.is_ascii_digit()))
    };
    let listed = fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }).into_iter().flatten().flatten().take(100_000);
    let mut out: Vec<PathBuf> = listed.filter(|e| e.file_name().to_str().is_some_and(ours)).map(|e| dir.join(e.file_name())).collect();
    out.sort();
    out
}

/// Whether `file` begins as an encrypted mailbox does, damaged after that or not.
fn begins_sealed(file: &Path) -> bool {
    let mut head = [0u8; seal::MAGIC.len()];
    crate::io::regular_file(file).is_ok_and(|mut f| f.read_exact(&mut head).is_ok()) && head == seal::MAGIC[..]
}

/// Whether `copy`, one of [`plain_copies`] of the mailbox at `path`, keeps its bodies and attachments
/// in the mailbox's own folder: moved elsewhere alone, it is without them once that folder is gone.
pub fn leans_on_folder(path: &Path, copy: &Path) -> bool {
    let file = resolve(path);
    let own = |p: &Path| p.file_name().and_then(|n| n.to_str()).map(str::to_string);
    let (Some(stem), Some(name)) = (own(&file), own(copy)) else { return false };
    name.strip_prefix(stem.as_str())
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|rest| FAMILIES.iter().any(|f| rest.starts_with(f)) && !rest.starts_with("format1"))
}

/// The reports of imports in the clear beside the mailbox at `path` that may be another mailbox's:
/// they don't say whose they are, and there is another in the folder. They stay, and are told.
pub fn unsure_reports(path: &Path) -> Vec<PathBuf> {
    let ours = copies_beside(path);
    let mut out: Vec<PathBuf> = places(path).iter().flat_map(|place| crate::import_pst::reports_beside(place).unsure).collect();
    out.retain(|p| !ours.contains(p));
    out.sort();
    out.dedup();
    out
}

/// What is in the clear beside the encrypted mailbox at `path`, or may be: looked for anew each time,
/// so that nothing that stays, for whatever reason, goes unsaid. Nothing for a mailbox that isn't
/// encrypted.
pub fn in_the_clear(path: &Path) -> Vec<PathBuf> {
    let file = resolve(path);
    if !matches!(header_of(&file), Ok(Some(Some(_)))) {
        return Vec::new();
    }
    let mut out = plain_copies(path);
    out.extend(copies_beside(path).into_iter().filter(|p| is_stand_in(p)));
    out.extend(unsure_reports(path));
    out.extend(places(path).iter().flat_map(|place| unsaved_in(place.parent().unwrap_or(Path::new("")), place)));
    let mut parts = vec![beside(&file, PLAIN), beside(&file, PLAIN_DAV), beside(&file, WORDS)];
    for place in places(path) {
        parts.push(beside(&place, PLAIN_DAV));
        // (A backup that was opened since has a folder of its own beside it, and may be gone itself.)
        parts.extend(crate::cmd::graph_switch::parts_of_backups(&place, &[PLAIN, PLAIN_DAV, WORDS]));
    }
    parts.extend(moved_aside(&file, &[PLAIN, PLAIN_DAV]));
    out.extend(parts.into_iter().filter(|p| fs::symlink_metadata(p).is_ok()));
    // (What a save of it is writing at this moment begins as it does; one just made is empty.)
    out.extend(temporaries(&file, true).into_iter().filter(|p| !begins_sealed(p) && fs::symlink_metadata(p).is_ok_and(|m| m.len() > 0)));
    out.sort();
    out.dedup();
    out
}

/// A folder of content and one of documents, in one of the two forms.
struct Form {
    vault: Option<Arc<Vault>>,
    content: PathBuf,
    documents: PathBuf,
}

impl Form {
    fn of(file: &Path, vault: Option<Arc<Vault>>) -> Form {
        let sealed = vault.is_some();
        Form {
            vault,
            content: beside(file, if sealed { seal::FOLDER } else { PLAIN }),
            documents: beside(file, if sealed { SEALED_DAV } else { PLAIN_DAV }),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// For a test: the step at which the program "stops" (0: none), leaving everything as it is.
    pub(super) static STOP_AT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    /// For a test: the step that fails (0: none), what was written being taken back.
    pub(super) static FAIL_AT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// For a test: the mailbox file can't be read once it was renamed (1), and the renaming says that
    /// it failed as well, though it didn't (2).
    pub(super) static UNREADABLE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// For a test: no file of a folder of content can be removed (somebody has them open).
    pub(super) static UNREMOVABLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`header_of`] the mailbox file from the renaming on.
fn header_now(file: &Path) -> Result<Option<Option<seal::Header>>, String> {
    #[cfg(test)]
    if UNREADABLE.get() > 0 {
        return Err("the file is in use".into());
    }
    header_of(file)
}

#[cfg(test)]
type Hook = std::cell::RefCell<Option<Box<dyn FnOnce()>>>;

#[cfg(test)]
thread_local! {
    /// For a test: run once, just before the copies are looked at again and the switch is made.
    pub(super) static BEFORE_SWITCH: Hook = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// For a test: run once, when the switch is made and the old form is about to go (0), or once so
    /// many files of it are gone.
    pub(super) static WHILE_REMOVING: std::cell::RefCell<Option<(u32, Box<dyn FnOnce()>)>> = const { std::cell::RefCell::new(None) };
}

/// Where [`WHILE_REMOVING`] counts.
fn removing() {
    #[cfg(test)]
    {
        let due = WHILE_REMOVING.with_borrow_mut(|hook| match hook {
            Some((0, _)) => hook.take(),
            Some((n, _)) => {
                *n = n.saturating_sub(1);
                None
            }
            None => None,
        });
        if let Some((_, run)) = due {
            run();
        }
    }
}

/// Why a test's conversion stopped.
#[cfg(test)]
pub(super) const STOPPED: &str = "stopped by the test";

/// A step of the conversion is done: a test may stop here, as the power going would.
fn passed(_step: u32) -> Result<(), String> {
    #[cfg(test)]
    if STOP_AT.get() == _step {
        return Err(STOPPED.into());
    }
    #[cfg(test)]
    if FAIL_AT.get() == _step {
        return Err("the test says so".into());
    }
    Ok(())
}

fn stopped(_why: &str) -> bool {
    #[cfg(test)]
    return _why == STOPPED;
    #[cfg(not(test))]
    false
}

/// What of the old form's folder outlives the conversion, by the names on disk; written into
/// `<file>.converting` before the switch.
#[derive(Clone, Default)]
struct Keep {
    /// Everything: what an encrypted copy kept aside names couldn't be told.
    all: bool,
    files: HashSet<Digest>,
    packs: HashSet<u32>,
    /// All that this run knows to be in the new form, files and packs: anything else in the folder
    /// came there meanwhile, and stays. (Not in the marker.)
    known: Option<(HashSet<Digest>, HashSet<u32>)>,
}

impl Keep {
    fn stays(&self, name: &Digest) -> bool {
        self.all || self.files.contains(name) || self.known.as_ref().is_some_and(|(files, _)| !files.contains(name))
    }

    fn pack_stays(&self, n: u32) -> bool {
        self.all || self.packs.contains(&n) || self.known.as_ref().is_some_and(|(_, packs)| !packs.contains(&n))
    }

    fn lines(&self) -> String {
        let mut out = String::new();
        if self.all {
            out.push_str("keep all\n");
        }
        for name in &self.files {
            out.push_str(&format!("keep {}\n", name.hex()));
        }
        for n in &self.packs {
            out.push_str(&format!("keep pack {n}\n"));
        }
        out
    }

    /// Take in the rest of a line that begins with `keep `.
    fn line(&mut self, said: &str) {
        if let Some(name) = Digest::parse(said) {
            self.files.insert(name);
        } else if let Some(n) = said.strip_prefix("pack ").and_then(|n| n.parse().ok()) {
            self.packs.insert(n);
        } else {
            // (A line that can't be read may name anything.)
            self.all = true;
        }
    }
}

/// Which file a mailbox file is, as `<file>.converting` says it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Is {
    /// An encrypted one, by the mailbox's id.
    Sealed(String),
    /// One in the clear, by its length and the SHA-256 of it. Saves append to it: it is still that
    /// one while it begins with those bytes.
    Plain(u64, String),
}

impl Is {
    fn line(&self) -> String {
        match self {
            Is::Sealed(id) => format!("sealed {id}"),
            Is::Plain(len, sum) => format!("plain {len} {sum}"),
        }
    }

    fn parse(said: &str) -> Option<Is> {
        let mut words = said.split(' ');
        match (words.next()?, words.next()?, words.next()) {
            ("sealed", id, None) if id.len() == 32 && is_hex(id) => Some(Is::Sealed(id.into())),
            ("plain", len, Some(sum)) if Digest::parse(sum).is_some() => Some(Is::Plain(len.parse().ok()?, sum.into())),
            _ => None,
        }
    }

    /// Whether `file`, whose beginning is `head`, is this one.
    fn is(&self, file: &Path, head: Option<&seal::Header>) -> bool {
        match (self, head) {
            (Is::Sealed(id), Some(head)) => head.id.hex() == *id,
            (Is::Plain(len, sum), None) => sum_of(file, *len).as_ref() == Some(sum),
            _ => false,
        }
    }
}

/// The SHA-256 of the first `len` bytes of `file`, in hexadecimal; `None` when it hasn't as many.
fn sum_of(file: &Path, len: u64) -> Option<String> {
    let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
    let mut from = crate::io::regular_file(file).ok()?.take(len);
    let mut piece = vec![0u8; 1 << 16];
    let mut seen = 0u64;
    loop {
        let n = index::fill(&mut from, &mut piece).ok()?;
        sum.update(piece.get(..n)?);
        seen = seen.saturating_add(n as u64);
        if n < piece.len() {
            break;
        }
    }
    (seen == len).then(|| hex_of(sum))
}

fn hex_of(sum: ring::digest::Context) -> String {
    sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

/// The mailbox file while what is beside it is removed: a cloud drive or a backup may put another in
/// its place at any moment, whose content the removal would then take.
///
/// It is looked at right before each removal ([`Watch::holds`]). That leaves the moment between the look
/// and the removal, which no file system closes: a file put there in it can cost the one piece being
/// removed, and no more.
///
/// The place is asked with it ([`Ground`]): a folder put where the mailbox's was may have a file that looks as it
/// did. Whatever goes here goes by one of its methods, each of which asks first.
struct Watch<'a> {
    file: &'a Path,
    ground: Ground,
    /// Where a copy that is beside another name of the mailbox is, while that goes.
    beside: Option<Ground>,
    /// [`Converted::moved`].
    moved: Vec<PathBuf>,
    /// Whether it is the one that has no need of what is removed: asked when it looks changed.
    /// `None`: it can't be told just now (a virus scanner has the file).
    is: &'a dyn Fn() -> Option<bool>,
    seen: Option<Seen>,
    /// `Some(false)` once it was seen to be another, `None` once it couldn't be told: nothing more is
    /// removed after either.
    stands: Option<bool>,
}

/// How often a file that can't be read is tried again, a twentieth of a second apart.
const TRIES: u32 = if cfg!(test) { 2 } else { 40 };

/// `is`, asked again for a while when it can't be told.
fn told(is: &dyn Fn() -> Option<bool>) -> Option<bool> {
    (0..TRIES).find_map(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        is()
    })
}

/// What a file that is replaced or written doesn't keep.
type Seen = (u64, Option<std::time::SystemTime>, Option<(u64, i64, i64)>);

fn seen(file: &Path) -> Option<Seen> {
    let meta = fs::metadata(file).ok()?;
    #[cfg(unix)]
    let which = {
        use std::os::unix::fs::MetadataExt;
        Some((meta.ino(), meta.ctime(), meta.ctime_nsec()))
    };
    #[cfg(not(unix))]
    let which = None;
    Some((meta.len(), meta.modified().ok(), which))
}

impl<'a> Watch<'a> {
    /// `ground`: of the mailbox, from before anything was written or looked at.
    fn new(file: &'a Path, ground: Ground, is: &'a dyn Fn() -> Option<bool>) -> Watch<'a> {
        // (Looked at before it is read: a change in between shows the next time.)
        let seen = seen(file);
        Watch { file, ground, beside: None, moved: Vec::new(), is, seen, stands: told(is) }
    }

    /// It was seen to be another file.
    fn replaced(&self) -> bool {
        self.stands == Some(false)
    }

    /// Whether the mailbox file is still the one it was, and where it was, looked at now; once it isn't, it never is
    /// again.
    /// (One question to the file system each time, a small part of what the removal after it costs.)
    fn holds(&mut self) -> bool {
        if self.stands != Some(true) {
            return false;
        }
        let now = seen(self.file);
        if now.is_none() || now != self.seen {
            self.stands = told(self.is);
        }
        self.seen = now;
        self.stands == Some(true) && self.ground.holds() && self.beside.as_ref().is_none_or(Ground::holds)
    }

    /// Remove `file`; whether it is gone.
    fn gone(&mut self, file: &Path) -> bool {
        #[cfg(test)]
        if UNREMOVABLE.get() {
            return fs::symlink_metadata(file).is_err();
        }
        self.holds() && (fs::remove_file(file).is_ok() || fs::symlink_metadata(file).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound))
    }

    /// Remove the plain file `file`; whether that was done here, and it wasn't gone already.
    fn removed_now(&mut self, file: &Path) -> bool {
        #[cfg(test)]
        if UNREMOVABLE.get() {
            return false;
        }
        fs::symlink_metadata(file).is_ok_and(|m| m.is_file()) && self.holds() && fs::remove_file(file).is_ok()
    }

    /// Remove a content file of the content folder `dir`, or a pack: a plain file, and only while every step on the way
    /// to it is a folder of its own. Whether it went.
    fn remove_content(&mut self, dir: &Path, file: &Path) -> bool {
        #[cfg(test)]
        if UNREMOVABLE.get() {
            return false;
        }
        matches!(kind_within(dir, file), Ok(Some(kind)) if kind.is_file()) && self.holds() && fs::remove_file(file).is_ok()
    }

    /// Remove the folder `dir` with all that is in it. Whether it went.
    fn remove_whole(&mut self, dir: &Path) -> bool {
        self.holds() && fs::remove_dir_all(dir).is_ok()
    }

    /// Remove the folder `dir`, once nothing is in it but [`LITTER`].
    fn remove_emptied(&mut self, dir: &Path) {
        let within: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().take(LITTER.len() + 1).collect();
        let litter = |e: &fs::DirEntry| {
            e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(|n| LITTER.iter().any(|l| l.eq_ignore_ascii_case(n)))
        };
        if within.iter().all(litter) {
            for e in &within {
                if self.holds() {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
        if self.holds() {
            let _ = fs::remove_dir(dir);
        }
    }
}

/// What tells the file `marker` on this computer from a copy of it that a cloud drive made on
/// another, or a backup put back: its number and when it was made, which no copy keeps both of.
fn here(marker: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(marker).ok()?;
    let made = meta.created().ok().and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map(|at| at.as_nanos());
    #[cfg(unix)]
    {
        Some(format!("{}-{}", std::os::unix::fs::MetadataExt::ino(&meta), made.unwrap_or(0)))
    }
    #[cfg(not(unix))]
    {
        // (Not its name in the clear: the marker may be kept in step with other computers.)
        let name = std::env::var_os("COMPUTERNAME").unwrap_or_default();
        Some(format!("{}-{}", Digest::of(name.to_string_lossy().as_bytes()).hex(), made?))
    }
}

/// `<file>.converting`, read.
#[derive(Default)]
struct Marker {
    /// To the encrypted form, or to the one in the clear.
    sealed: bool,
    /// This conversion, and no other: a random number.
    run: Option<String>,
    /// The mailbox file as it was, and as it is to be.
    from: Option<Is>,
    to: Option<Is>,
    /// [`here`], as it was when it was written.
    here: Option<String>,
    /// The new file is in the old one's place.
    switched: bool,
    /// It was given up, by who had begun it: the new form was never the mailbox's.
    undone: bool,
    /// The mailbox file was once neither of the two: nothing beside it is spare any more, though one
    /// of them should come back, for the other may have had mail of its own meanwhile.
    void: bool,
    /// The plain copies to be removed ([`copy_line`]).
    copies: Vec<String>,
    /// Content the mailbox names that wasn't there, by the names the mailbox has for it.
    without: HashSet<Digest>,
    keep: Keep,
    /// It says more than MailCraft writes: nothing is taken from it.
    broken: bool,
}

/// The most of `<file>.converting` that is read, in bytes, the longest line, the most names of
/// content and the most plain copies: it may come from anywhere, and must not fill the memory.
const MARKER_MAX: u64 = if cfg!(test) { 1 << 20 } else { 128 << 20 };
const MARKER_LINE: u64 = 16 << 10;
const MARKER_NAMES: usize = if cfg!(test) { 4_000 } else { 1_000_000 };
const MARKER_COPIES: usize = 4_096;

/// The line of `<file>.converting` that says [`Marker::void`].
const VOID: &str = "void";

impl Marker {
    fn read(file: &Path) -> Option<Marker> {
        let at = beside(file, CONVERTING);
        let Ok(from) = open_single(&at, |o| o.read(true)) else {
            // (A link in its place, or a file that has another name, says nothing that can be believed, and is
            // never written into.)
            let is_theirs = fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink() || has_more_names(&m));
            return is_theirs.then(|| Marker { broken: true, ..Marker::default() });
        };
        let mut input = std::io::BufReader::new(from.take(MARKER_MAX));
        let mut out = Marker::default();
        let (mut bytes, mut seen, mut first) = (Vec::new(), 0u64, true);
        loop {
            bytes.clear();
            let n = std::io::BufRead::read_until(&mut (&mut input).take(MARKER_LINE), b'\n', &mut bytes).ok()?;
            seen = seen.saturating_add(n as u64);
            if bytes.pop() != Some(b'\n') {
                // (A line the computer stopped in the middle of says nothing.)
                out.broken |= n as u64 >= MARKER_LINE || seen >= MARKER_MAX;
                break;
            }
            out.line(&String::from_utf8_lossy(&bytes), first);
            first = false;
        }
        Some(out)
    }

    fn line(&mut self, line: &str, first: bool) {
        match line.split_once(' ') {
            None => {
                self.sealed |= first && line == "sealed";
                self.switched |= line == "switched";
                self.undone |= line == "undone";
                self.void |= line == VOID;
            }
            Some(("run", id)) => self.run = Some(id.into()),
            Some(("here", id)) => self.here = Some(id.into()),
            Some(("from", is)) => self.from = Is::parse(is),
            Some(("to", is)) => self.to = Is::parse(is),
            Some(("without" | "keep", _)) if self.without.len().saturating_add(self.keep.files.len()) >= MARKER_NAMES => self.broken = true,
            Some(("without", name)) => self.without.extend(Digest::parse(name)),
            Some(("keep", said)) => self.keep.line(said),
            Some(_) => {
                if let Some(copy) = line.strip_prefix(COPY) {
                    if self.copies.len() < MARKER_COPIES { self.copies.push(copy.into()) } else { self.broken = true }
                }
            }
        }
    }

    /// Add `lines`, on the disk before this returns.
    fn add(file: &Path, lines: &str) -> std::io::Result<()> {
        let mut out = open_single(&beside(file, CONVERTING), |o| o.append(true))?;
        out.write_all(lines.as_bytes())?;
        out.sync_all()
    }

    /// Whether it was written on this computer ([`here`]).
    fn is_ours(&self, file: &Path) -> bool {
        self.here.is_some() && self.here == here(&beside(file, CONVERTING))
    }

    /// Which of the two files it speaks of the mailbox file is: the new one (`true`), or the old one,
    /// of a conversion that never got to the switch (`false`). `None`: neither, or it can't be told,
    /// and nothing beside it is anybody's to remove.
    fn standing(&self, file: &Path) -> Option<bool> {
        if self.broken || self.void || self.run.is_none() {
            return None;
        }
        let head = header_of(file).ok()??;
        let head = head.as_ref();
        let (from, to) = (self.from.as_ref()?, self.to.as_ref());
        if self.undone {
            // (Its form is enough: the other never was the mailbox's.)
            let is_old = match from {
                Is::Sealed(_) => from.is(file, head),
                Is::Plain(..) => head.is_none(),
            };
            return is_old.then_some(false);
        }
        if to.is_some_and(|to| to.is(file, head)) {
            return Some(true);
        }
        // Turned off, and noted so once it was ([`finish`]): since then a save may have written the file
        // whole, and it begins otherwise.
        if self.switched && head.is_none() && matches!(from, Is::Sealed(id) if Note::read(file).is_ok_and(|note| note.plain && note.ids.contains(id)))
        {
            return Some(true);
        }
        // (Elsewhere the old file may only be what hasn't arrived yet of a switch made there.)
        (!self.switched && self.is_ours(file) && from.is(file, head)).then_some(false)
    }
}

/// How the plain copy `copy` of the mailbox kept in `file` is named in `<file>.converting`: by its
/// name beside the file, else (beside a link) in full. `None` for a name that isn't a line of text.
fn copy_line(file: &Path, copy: &Path) -> Option<String> {
    let name = if copy.parent() == file.parent() { Path::new(copy.file_name()?) } else { copy };
    name.to_str().filter(|n| !n.contains(char::is_control)).map(str::to_string)
}

/// `<file>.encryption`: what is remembered beside a mailbox of its encryption, once it changed.
#[derive(Clone, Default, PartialEq)]
struct Note {
    /// It is in the clear by its owner's choice, whatever encrypted content is still beside it.
    plain: bool,
    /// It was encrypted when it was last opened or changed: one in the clear in its place is another.
    sealed: bool,
    /// What a conversion left doesn't fit the mailbox file, and was left alone.
    unsure: bool,
    /// The ids it was encrypted by before, whose keys the credential store may still have.
    ids: BTreeSet<String>,
    /// Links it was opened through, beside which earlier versions wrote its backups and reports.
    links: BTreeSet<PathBuf>,
}

/// How many links [`Note`] names at most.
const NOTE_LINKS: usize = 16;

impl Note {
    fn link(&mut self, link: Option<PathBuf>) {
        if self.links.len() < NOTE_LINKS {
            self.links.extend(link);
        }
    }

    /// Empty when there is none; what isn't a plain file, as a link, which isn't followed, is none. An error when it
    /// can't be read: what it says isn't known then, and nothing may be written over it. (One with another name as
    /// well, as a backup by hard links gives it, is read; a change puts a new file in its place, and that other name
    /// keeps what it has.)
    fn read(file: &Path) -> std::io::Result<Note> {
        let at = beside(file, NOTE);
        let mut bytes = Vec::new();
        let read = open_own(&at, |o| o.read(true)).and_then(|f| f.take(1 << 20).read_to_end(&mut bytes));
        let mut out = Note::default();
        match read {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound || fs::symlink_metadata(&at).is_ok_and(|m| !m.file_type().is_file()) => {
                return Ok(out);
            }
            Err(e) => return Err(e),
        }
        for line in String::from_utf8_lossy(&bytes).lines() {
            match line.split_once(' ') {
                None => {
                    out.plain |= line == "plain";
                    out.sealed |= line == "sealed";
                    out.unsure |= line == "unsure";
                }
                Some(("key", id)) if id.len() == 32 && is_hex(id) => drop(out.ids.insert(id.into())),
                Some(("link", link)) => out.link(Some(PathBuf::from(link))),
                Some(_) => {}
            }
        }
        Ok(out)
    }

    /// Change what is remembered beside `file`; with nothing left to remember, the note goes.
    /// Neither written nor removed once another folder is where the mailbox's was: that note is another's.
    fn change(file: &Path, change: impl FnOnce(&mut Note)) -> Result<(), String> {
        let ground = Ground::of(file, file, file);
        let was = Note::read(file).map_err(|e| format!("{}: it can't be read ({e})", beside(file, NOTE).display()))?;
        let mut note = was.clone();
        change(&mut note);
        if note == was {
            return Ok(());
        }
        let at = beside(file, NOTE);
        let mut text = String::new();
        if note.plain {
            text.push_str("plain\n");
        }
        if note.sealed {
            text.push_str("sealed\n");
        }
        if note.unsure {
            text.push_str("unsure\n");
        }
        note.ids.iter().for_each(|id| text.push_str(&format!("key {id}\n")));
        note.links.iter().filter_map(|link| link.to_str()).for_each(|link| text.push_str(&format!("link {link}\n")));
        if text.is_empty() {
            let gone = ground.remove(&at) || fs::symlink_metadata(&at).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
            return if gone { Ok(()) } else { Err(format!("{}: it couldn't be removed", at.display())) };
        }
        let mut out = AtomicFile::create(&at).map_err(io_error)?;
        out.write_all(text.as_bytes()).map_err(io_error)?;
        if !ground.holds() {
            return Err(crate::io::elsewhere_text().to_string());
        }
        out.commit().map_err(io_error)
    }
}

/// The ids the mailbox at `path` was encrypted by before it was written in the clear again: a host
/// may still have their keys.
pub fn earlier_ids(path: &Path) -> Vec<MailboxId> {
    let file = resolve(path);
    let mut ids = Note::read(&file).unwrap_or_default().ids;
    // (Where that couldn't be noted, `<file>.converting` stayed, and says it: `finish`.)
    if let Some(Is::Sealed(id)) = Marker::read(&file).and_then(|marker| marker.from) {
        ids.insert(id);
    }
    ids.iter().filter_map(|id| MailboxId::parse(id)).collect()
}

/// The mailbox file itself, where `path` may be a link to it.
pub fn file_of(path: &Path) -> PathBuf {
    resolve(path)
}

/// Whether something that needs a key of the mailbox at `path` is there, whatever became of its
/// file: an encrypted copy of it, or a folder of encrypted content, in its place or moved aside. One
/// that can't be looked at is.
pub fn sealed_remains(path: &Path) -> bool {
    places(path).iter().any(|place| {
        fs::symlink_metadata(beside(place, seal::FOLDER)).is_ok()
            || !moved_aside(place, &[seal::FOLDER, SEALED_DAV]).is_empty()
            || !crate::cmd::graph_switch::parts_of_backups(place, &[seal::FOLDER]).is_empty()
    }) || sealed_copy_remains(path)
}

/// Whether an encrypted copy of the mailbox at `path` is beside where it is, or was. One that can't be
/// looked at is.
pub fn sealed_copy_remains(path: &Path) -> bool {
    let unsaved = places(path).into_iter().flat_map(|place| all_unsaved_in(place.parent().unwrap_or(Path::new("")), &place));
    copies_beside(path).into_iter().chain(unsaved).any(|copy| is_stand_in(&copy) || begins_sealed(&copy))
}

/// Whether the mailbox file at `path` is in the clear, or gone, where an encrypted mailbox was: its
/// content is still beside it, or [`Note`] says so (one with little mail has none), and nothing says
/// that it was turned off here. Another file was put in its place, or it hasn't arrived yet. It isn't
/// opened, nor a new one begun, until its owner says so ([`accept_plain`]).
pub fn in_sealed_place(path: &Path) -> bool {
    let file = resolve(path);
    let sealed = beside(&file, seal::FOLDER);
    if !matches!(header_of(&file), Ok(None | Some(None))) {
        return false;
    }
    // (With what was noted out of reach, it may have been encrypted.)
    let note = Note::read(&file).unwrap_or_else(|_| Note { sealed: true, ..Note::default() });
    // (A folder that can't be listed has something in it for all that is known.)
    let holds = || {
        fs::symlink_metadata(&sealed).is_ok_and(|m| m.file_type().is_dir())
            && (!pack::on_disk(&sealed).is_empty() || content_files(&sealed).map_or(true, |files| !files.is_empty()))
    };
    !note.plain
        && !lock(&ACCEPTED).contains(&file)
        && (note.sealed || holds())
        && Marker::read(&file).is_none_or(|marker| marker.standing(&file).is_none())
}

/// The owner said that the mailbox at `path` is to be in the clear, though an encrypted one's content
/// is beside it ([`in_sealed_place`]). That content stays. It holds until encryption is turned on, or an
/// encrypted mailbox is opened there again ([`remember`]), or, where it can't be noted (a full disk),
/// for as long as the program runs: the owner isn't kept from their mail by that.
pub fn accept_plain(path: &Path) {
    let file = resolve(path);
    let noted = Note::change(&file, |note| {
        note.plain = true;
        note.sealed = false;
    });
    if let Err(e) = noted {
        log::warn!("{}: that it is to be in the clear couldn't be noted, and is asked again at the next start ({e})", file.display());
    }
    lock(&ACCEPTED).insert(file);
}

/// The mailbox files whose owner said so since the program started.
static ACCEPTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Let go of what is known only for as long as the program runs, as when it is started again.
#[cfg(test)]
pub(super) fn restart(path: &Path) {
    lock(&ACCEPTED).remove(&resolve(path));
}

/// Have [`Note`] say what the encrypted mailbox opened at `path` leaves nothing else to tell by: that
/// it is encrypted, which ends an earlier yes to one in the clear, and the link it was opened through.
/// `file` is where it is ([`place_of`]). With `write` false, only whether there is something to write.
fn remember(path: &Path, file: &Path, write: bool) -> bool {
    // (Not of one whose key isn't here: nothing about it changes.)
    if !matches!(header_of(file), Ok(Some(Some(_)))) || vault_of(file).is_err() {
        return false;
    }
    lock(&ACCEPTED).remove(file);
    let (Ok(note), link) = (Note::read(file), link_line(path, file)) else {
        log::warn!("{}: what is noted of its encryption can't be read, and is left as it is", file.display());
        return false;
    };
    let due = note.plain || !note.sealed || link.as_ref().is_some_and(|link| !note.links.contains(link) && note.links.len() < NOTE_LINKS);
    // (Asked again: this may be on a thread of its own, long after the first look.)
    if due && write && place_of(path).is_ok_and(|now| now == *file) {
        let noted = Note::change(file, |note| {
            note.plain = false;
            note.sealed = true;
            note.link(link);
        });
        if let Err(e) = noted {
            log::warn!("{}: that it is encrypted couldn't be noted ({e})", file.display());
        }
    }
    due
}

/// The encrypted copies kept aside beside the mailbox `file`.
fn sealed_beside(file: &Path) -> Vec<PathBuf> {
    let mut aside = kept_aside(file, &FAMILIES);
    // (One that can't be looked at may be such a copy.)
    aside.retain(|p| !matches!(header_of(p), Ok(None | Some(None))));
    aside.sort();
    aside
}

/// [`sealed_beside`] the encrypted mailbox `file` ([`plain_copies`]'s other
/// kind), and what of its folder they name, which must outlive it.
fn sealed_aside(file: &Path, content: &Path) -> (Vec<PathBuf>, Keep) {
    let aside = sealed_beside(file);
    if aside.is_empty() {
        return (aside, Keep::default());
    }
    let keep = named_by_kept_aside(file).and_then(|(named, packs)| {
        let files: HashSet<Digest> = named.iter().map(|hash| disk_name(content, hash)).collect::<Option<_>>()?;
        Some(Keep { files, packs, ..Keep::default() })
    });
    (aside, keep.unwrap_or(Keep { all: true, ..Keep::default() }))
}

fn convert(path: &Path, to: Option<Arc<Vault>>, agreed: &Agreed, progress: &ConvertProgress) -> Result<Converted, Refused> {
    let file = standing(path)?;
    let ours = crate::mailbox_lock::share(path).map_err(|crate::mailbox_lock::Taken| ELSEWHERE)?;
    let shared = shared(path);
    // Every save, sweep and opening of the file waits for this from here to the end.
    let mut st = lock(&shared.state);
    let from = vault_of(&file)?;
    if from.is_some() == to.is_some() {
        return Err(if to.is_some() { "this mailbox is encrypted already" } else { "this mailbox isn't encrypted" }.into());
    }
    if header_of(&file)?.is_none() {
        return Err("save the mailbox to a file first".into());
    }
    if to.is_some() {
        seal::nameable(&file)?;
    }
    // What an earlier one that was cut short left is seen to first, by the owner: the two must never mix.
    look(&file, ours.is_some());
    if fs::symlink_metadata(beside(&file, CONVERTING)).is_ok() {
        return Err(LEFT_ALONE.into());
    }
    // (What a copy that is away names, or whether it is encrypted, can't be told.)
    if to.is_some() {
        all_shown(path, agreed)?;
    } else if kept_aside(&file, &FAMILIES).iter().any(|p| is_stand_in(p)) {
        return Err(COPY_AWAY.into());
    }
    // (What is noted would be written over, and says beside which links more copies may be.)
    if Note::read(&file).is_err() {
        return Err(NOTE_AWAY.into());
    }
    if !is_index(&file)? || crate::store_before::format_on_disk(&file).map_err(io_error)? != Some(INDEX_VERSION) {
        return Err("the mailbox file is in an older form: save the mailbox, and try again".into());
    }
    if let Some(stamp) = &mut st.stamp
        && !stamp.ours(&file)
    {
        return Err("another program changed the mailbox file: open the mailbox again first".into());
    }
    // (What the mailbox file is, and where, before anything of it changes.)
    let (began, ground) = (seen(&file), Ground::of(path, &file, &file));
    let (from, to) = (Form::of(&file, from), Form::of(&file, to));
    for dir in [&from.content, &from.documents, &to.content, &to.documents] {
        if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{} is a link: the mailbox's content must be in a folder of its own", dir.display()).into());
        }
    }
    if let Some(dir) = crate::dav_raw::linked_place(&from.documents) {
        return Err(format!("{} is a link: the mailbox's content must be in a folder of its own", dir.display()).into());
    }
    // With no conversion begun, nothing of the other form is ours to write into or remove.
    for dir in [&to.content, &to.documents] {
        if fs::symlink_metadata(dir).is_ok() {
            return Err(LEFT_ALONE.into());
        }
    }
    let held = lock(&shared.held).kept_blocks();
    let held = pinned_blocks(&mut st, &held);
    if let Some(vault) = &to.vault {
        seal::set_folder(&file, Some(vault.clone()));
    }
    // (Before anything is written: after a crash the mailbox may be opened by its own name.)
    if let Some(link) = link_line(path, &file)
        && let Err(e) = Note::change(&file, |note| note.link(Some(link)))
    {
        log::warn!("{}: the link it is opened through couldn't be noted ({e})", file.display());
    }
    let run: String = seal::random::<16>().map_err(io_error)?.iter().map(|b| format!("{b:02x}")).collect();
    let made = write_other(path, &file, &run, &from, &to, &held, agreed, progress);
    let (done, mut keep, new_len, new_sum) = match made {
        Ok(made) => made,
        Err(mut why) => {
            // As it was: the mailbox file is the old one still. (Where that can't be seen, both
            // forms stay, and the next opening tells which is the mailbox's: `look`.)
            if !matches!(&why, Refused::Why(why) if stopped(why))
                && header_now(&file).is_ok_and(|head| head.is_some_and(|head| head.is_some()) == from.vault.is_some())
                // (One that isn't this conversion's any more came from another computer, with what
                // is beside it. One that says nothing was cut short before anything else was made.)
                && let Some(marker) = Marker::read(&file)
                && marker.run.as_ref().is_none_or(|of| *of == run)
            {
                // (With the disk full this may fail until something is gone from it.)
                let mut said = marker.run.is_none() || Marker::add(&file, "undone\n").is_ok();
                let as_it_was = || {
                    let head = header_now(&file).ok()?.flatten();
                    Some(match (&head, &from.vault) {
                        (Some(head), Some(vault)) => head.id == vault.id(),
                        (None, None) => seen(&file) == began,
                        _ => false,
                    })
                };
                let mut watch = Watch::new(&file, ground, &as_it_was);
                let left = remove_form(&to, &Keep::default(), &mut watch).again;
                let temps = temporaries(&file, false).into_iter().filter(|p| !watch.gone(p)).count();
                if left || temps > 0 {
                    said = said || Marker::add(&file, "undone\n").is_ok();
                    if !said {
                        log::warn!("{}: that the change of its encryption was given up couldn't be noted", file.display());
                    }
                    // (The marker stays: the owner sees to them, `left_behind`.)
                    log::warn!("{}: what was written of its other form couldn't be removed again", file.display());
                    why = Refused::Why(match why {
                        // (Asked about once this is out of the way.)
                        Refused::Missing(_) => REMAINS.into(),
                        Refused::Why(why) => format!("{why}\n{REMAINS}"),
                    });
                } else {
                    watch.gone(&beside(&file, CONVERTING));
                }
                pack::forget(&to.content);
            }
            seal::set_folder(&file, None);
            return Err(why);
        }
    };
    seal::set_folder(&file, None);
    if to.vault.is_some() {
        // (The owner's yes to a file in the clear was to the one that was here.)
        lock(&ACCEPTED).remove(&file);
    }
    // What is known here is of the old file and folder. The next save writes the file whole, from
    // the same items; what they keep on disk is named as before, and found in the new folder.
    let State { live, named_before, .. } = &mut *st;
    named_before.extend(live.drain().map(|(hash, _)| hash));
    st.ahead = None;
    st.disk = None;
    st.legacy = None;
    st.kept_as = Some(to.vault.as_ref().map(|v| v.id()));
    let written = match &to.vault {
        Some(vault) => Is::Sealed(vault.id().hex()),
        None => Is::Plain(new_len, hex_of(new_sum.clone())),
    };
    st.stamp = Stamp::of(&file, new_len, Some(new_sum));
    if let Some((dir, ..)) = &mut st.unchecked {
        *dir = to.content.clone();
    }
    let mut done = done;
    passed(7)?;
    let is_agreed = |copy: &Path| agreed.copies.iter().any(|p| p == copy);
    // (An encrypted copy may have come since they were looked for: what it names stays as well.)
    if to.vault.is_none() {
        let aside = sealed_beside(&file);
        if aside != done.aside {
            done.aside = aside;
            // (What it names can't be told any more: the mailbox's file, and so its key, is the other form's.)
            keep.all = true;
        }
    }
    removing();
    // (The file just written, and no other: a cloud drive may have put the old one back already.)
    let is = || header_now(&file).ok().map(|head| head.is_some_and(|head| written.is(&file, head.as_ref())));
    let mut watch = Watch::new(&file, ground, &is);
    done.left = finish(path, &from, to.vault.is_some().then_some(&is_agreed), &keep, &mut watch)?;
    done.moved = std::mem::take(&mut watch.moved);
    done.replaced = watch.replaced();
    Ok(done)
}

/// Whether the owner was shown every copy in the clear there is beside the mailbox at `path`, and
/// none is where it can't be looked at.
fn all_shown(path: &Path, agreed: &Agreed) -> Result<(), String> {
    copies_here(path)?;
    if plain_copies(path).iter().all(|copy| agreed.copies.contains(copy)) { Ok(()) } else { Err(UNSHOWN.into()) }
}

/// Steps 1 to 4: the mailbox in the form `to`, in the place of the one it has. With the length and
/// the sum of the new file, and what of the old form is to stay.
#[allow(clippy::too_many_arguments)]
fn write_other(
    path: &Path,
    file: &Path,
    run: &str,
    from: &Form,
    to: &Form,
    held: &[Ref],
    agreed: &Agreed,
    progress: &ConvertProgress,
) -> Result<(Converted, Keep, u64, ring::digest::Context), Refused> {
    let len = fs::metadata(file).map_err(io_error)?.len();
    if len > MAX_INDEX || len > max_json_bytes() {
        return Err(load_limit::TOO_MUCH.into());
    }
    let there = Stamp::of(file, len, None).ok_or("the mailbox file changed; try again")?;
    let budget = open_budget();
    let read = regular(file).map_err(io_error)?;
    let old = index::replay_within(std::io::BufReader::with_capacity(1 << 20, read), len, index::MAX_RECORDS, Some(&budget), &opener(from))?;
    if old.tail != Tail::Clean || old.lost_saves > 0 || old.lost_records > 0 {
        return Err("part of the mailbox file couldn't be read: save the mailbox, and try again".into());
    }
    // (Kept in the other form, it is still the owner's own word, or still isn't.)
    let written_here = own::word(file, &old.trail) == own::Word::Own;
    let (rest, _) = old.rest.ok_or("this mailbox file is damaged (it has no mailbox record)")?;
    let mut items: Vec<(Key, index::Item)> = old.items.into_iter().collect();
    items.sort_unstable_by_key(|(key, _)| *key);

    // What the mailbox names, and whether all of it is here to be read.
    let mut messages: Vec<(Id, WireParts)> = Vec::new();
    for (key, item) in items.iter().filter(|(key, item)| key.0 == Coll::Message && !item.refs().is_empty()) {
        messages.push((key.1, load_limit::read_json(item.refs(), &budget).map_err(|e| format!("this mailbox file is damaged ({e})"))?));
    }
    let files = content_files(&from.content).map_err(|e| format!("{}: {e}", from.content.display()))?;
    let away = all_here(&from.content, &messages, &files)?;
    if !away.is_within(&agreed.without) {
        return Err(Refused::Missing(away));
    }

    // Room for all of it once more, each file taking whole pieces of the disk.
    let packs: u64 = pack::on_disk(&from.content).iter().map(|(n, _)| pack::len(&from.content, *n)).sum();
    let content = files.iter().fold(0u64, |sum, (_, len)| sum.saturating_add(len.div_ceil(4096).saturating_add(1).saturating_mul(4096)));
    let needed = content.saturating_add(packs.saturating_mul(2)).saturating_add(len.saturating_mul(2)).saturating_add(SPARE);
    if let Some(free) = free_space(file)
        && free < needed
    {
        return Err(format!(
            "there isn't room beside the mailbox to write it again: {} MB is needed and {} MB is free; nothing was changed",
            needed.div_ceil(1 << 20),
            free >> 20
        )
        .into());
    }
    progress.total.store((files.len() as u64).saturating_mul(2), Ordering::Relaxed);

    // 1. From here on what is found of the other form is this conversion's.
    let marker = beside(file, CONVERTING);
    let mut out = create_private(&marker).map_err(|e| format!("{}: {e}", marker.display()))?;
    let mut began = String::from(if to.vault.is_some() { "sealed\n" } else { "plain\n" });
    let was = match &from.vault {
        Some(vault) => Is::Sealed(vault.id().hex()),
        None => Is::Plain(len, sum_of(file, len).ok_or("the mailbox file changed; try again")?),
    };
    began.push_str(&format!("from {}\n", was.line()));
    if let Some(vault) = &to.vault {
        began.push_str(&format!("to {}\n", Is::Sealed(vault.id().hex()).line()));
    }
    if let Some(here) = here(&marker) {
        began.push_str(&format!("here {here}\n"));
    }
    // (A name that isn't one line of text is not among them after a crash: that copy stays, and is told.)
    for name in agreed.copies.iter().filter_map(|p| copy_line(file, p)) {
        began.push_str(&format!("{COPY}{name}\n"));
    }
    let known: HashSet<Digest> = files.iter().map(|(name, _)| *name).collect();
    let known_packs: HashSet<u32> = pack::on_disk(&from.content).into_iter().map(|(n, _)| n).collect();
    let mut gone_already: BTreeSet<Digest> = BTreeSet::new();
    messages.iter().for_each(|(_, wire)| gone_already.extend(absent(&from.content, wire, &known, &known_packs)));
    gone_already.iter().for_each(|name| began.push_str(&format!("without {}\n", name.hex())));
    // (Last: with it, all of the above is there.)
    began.push_str(&format!("run {run}\n"));
    out.write_all(began.as_bytes()).and_then(|()| out.sync_all()).map_err(io_error)?;
    drop(out);
    sync_dir_of(&marker);
    passed(1)?;

    // 2. The content.
    make_dir(&to.content).map_err(|e| format!("{}: {e}", to.content.display()))?;
    sync_dir_of(&to.content);
    let half = files.len() / 2;
    let mut copied: HashSet<Digest> = HashSet::new();
    copied.extend(copy_files(from, to, files.get(..half).unwrap_or(&[]), progress)?.into_keys());
    passed(2)?;
    copied.extend(copy_files(from, to, files.get(half..).unwrap_or(&[]), progress)?.into_keys());
    // (The folders just made in it; what is in them is flushed as it is written.)
    sync_dir_of(&to.content.join("any"));

    // The names each message has its content by, and its header block at its new place.
    let mut packed = pack::Writer::stashing(&to.content);
    let mut done = Converted::default();
    let mut lost = Lost { away: away.away, ..Lost::default() };
    let (aside, mut keep) = if to.vault.is_none() { sealed_aside(file, &from.content) } else { Default::default() };
    done.aside = aside;
    let mut named: Vec<Ref> = Vec::new();
    let mut blocks: Vec<Ref> = Vec::new();
    let mut refs: BTreeMap<Id, Vec<u8>> = BTreeMap::new();
    let folders = Folders::new();
    let block_failed = |e: std::io::Error| format!("a message's header lines couldn't be moved ({e})");
    for (id, wire) in messages {
        let mut parts = wire.parts();
        // (Counted below, once for each message that names it.)
        named.extend(parts.all_with_kind().filter(|(headers, _)| !headers).map(|(_, p)| p.r));
        if let Some(block) = parts.headers {
            let bytes = match parts.headers_at {
                Some(loc) => pack::read_at_or_why(&from.content, loc, &block.r).map_err(block_failed)?,
                None => None,
            };
            let bytes = bytes.or_else(|| get(&from.content, &block.r, &folders));
            // (One that is missing or damaged stays named, and unavailable, as it was.)
            let was_at = parts.headers_at;
            parts.headers_at = match &bytes {
                Some(bytes) => packed.place(&block.r, Some(bytes)).map_err(block_failed)?,
                None => None,
            };
            if parts.headers_at.is_some() {
                blocks.push(block.r);
            } else {
                lost.add(block.r.hash);
                // (The pack it can't be read from isn't all copied, and stays.)
                keep.packs.extend(was_at.map(|at| at.pack));
            }
            refs.insert(id, parts.json().into_bytes());
        }
    }
    // (And those of messages an Undo step holds. Where one can't be read from stays as it is.)
    for r in held {
        if let Some(bytes) = get(&from.content, r, &folders)
            && packed.place(r, Some(&bytes)).map_err(block_failed)?.is_some()
        {
            blocks.push(*r);
        } else {
            log::warn!("the header lines of a message that Undo may bring back couldn't be read: where they are is left as it is");
            keep.packs.extend(pack::find(&from.content, &r.hash).map(|at| at.pack));
            keep.files.extend(disk_name(&from.content, &r.hash));
        }
    }
    packed.sync().map_err(block_failed)?;
    named.iter().filter(|r| !copied.contains(&r.hash)).for_each(|r| lost.add(r.hash));
    if !lost.is_within(&agreed.without) {
        return Err(Refused::Missing(lost));
    }
    done.missing = lost.count;
    // (One of them that comes back, now or after the switch, is the only one there is.)
    keep.files.extend(lost.names.iter().filter_map(|hash| disk_name(&from.content, hash)));
    named.retain(|r| copied.contains(&r.hash));
    named.sort_unstable_by_key(|r| r.hash);
    named.dedup();
    blocks.sort_unstable_by_key(|r| r.hash);
    blocks.dedup();
    passed(3)?;

    // 3. The mailbox file, and all of it read back.
    let (mut out, _) = index::Log::whole(Summed::new(AtomicFile::create(file).map_err(io_error)?), to.vault.as_deref()).map_err(io_error)?;
    let mut said: HashMap<Key, Fp> = HashMap::with_capacity(items.len());
    let (_, rest_fp) = index::rest(&mut out, &rest).map_err(io_error)?;
    for (key, item) in &items {
        let names = refs.get(&key.1).filter(|_| key.0 == Coll::Message).map_or(item.refs(), Vec::as_slice);
        let (_, fp) = index::put(&mut out, *key, item.json(), names).map_err(io_error)?;
        said.insert(*key, fp);
    }
    let count = u32::try_from(items.len()).ok().and_then(|n| n.checked_add(1)).ok_or("the mailbox holds too many items to be saved")?;
    index::commit(&mut out, count).map_err(io_error)?;
    // (Its bytes are let go of before the file is read again.)
    budget.give_back(items.iter().map(|(_, item)| item.cost()).fold(0u64, u64::saturating_add));
    drop((items, rest, refs));
    let trail = out.trail;
    let Summed { inner: mut whole, sum, len: new_len } = out.out;
    if new_len > MAX_INDEX {
        return Err(too_big_to_open(new_len).into());
    }
    let checked = whole.settle().map_err(io_error).and_then(|written| {
        passed(4)?;
        check(written, new_len, to, &said, &rest_fp)?;
        check_pieces(to, &named, &blocks, progress)?;
        passed(5)
    });
    #[cfg(test)]
    if let Err(why) = &checked
        && stopped(why)
    {
        whole.abandon();
        return Err(why.clone().into());
    }
    checked?;

    // 4. The switch. (What the documents' thread was asked for is done first: it waits below.)
    crate::dav_raw::settle();
    let gate = form_gate().write().unwrap_or_else(std::sync::PoisonError::into_inner);
    // Content written ahead of its message meanwhile (an import).
    let late: Vec<(Digest, u64)> = {
        let known: HashSet<Digest> = files.iter().map(|(name, _)| *name).collect();
        content_files(&from.content).map_err(io_error)?.into_iter().filter(|(name, _)| !known.contains(name)).collect()
    };
    let more = copy_files(from, to, &late, progress)?;
    let folders = Folders::new();
    if more.iter().any(|(hash, len)| get(&to.content, &Ref { hash: *hash, len: *len }, &folders).is_none()) {
        return Err(NOT_READ_BACK.into());
    }
    copied.extend(more.into_keys());
    let packs_now: HashSet<u32> = pack::on_disk(&from.content).into_iter().map(|(n, _)| n).collect();
    sync_dir_of(&to.content.join("any"));
    // What wasn't copied, damaged as it is, is the only one there is: it isn't removed.
    let there_now: HashSet<Digest> = copied.iter().filter_map(|hash| disk_name(&from.content, hash)).collect();
    keep.files.extend(files.iter().chain(&late).map(|(name, _)| *name).filter(|name| !there_now.contains(name)));
    let mut lines = keep.lines();
    keep.known = Some((there_now, packs_now));
    lost.names.iter().for_each(|name| lines.push_str(&format!("without {}\n", name.hex())));
    if to.vault.is_none() {
        lines.push_str(&format!("to {}\n", Is::Plain(new_len, hex_of(sum.clone())).line()));
    }
    if !lines.is_empty() {
        Marker::add(file, &lines).map_err(io_error)?;
    }
    crate::dav_raw::copy_all(&from.documents, &to.documents, from.vault.as_deref(), to.vault.as_deref())
        .map_err(|e| format!("{}: {e}", to.documents.display()))?;
    sync_dir_of(&to.documents);
    #[cfg(test)]
    if let Some(hook) = BEFORE_SWITCH.take() {
        hook();
    }
    // (What the owner agreed to was a while ago.)
    if to.vault.is_some() {
        all_shown(path, agreed)?;
    }
    if Marker::read(file).is_none_or(|marker| marker.run.as_deref() != Some(run)) {
        return Err(LEFT_ALONE.into());
    }
    if !there.still(file) {
        return Err("another program changed the mailbox file meanwhile; nothing was changed: open the mailbox again first".into());
    }
    let ready = passed(6);
    #[cfg(test)]
    if let Err(why) = ready {
        whole.abandon();
        return Err(why.into());
    }
    ready?;
    if written_here {
        own::note(file, &trail, None);
    }
    let renamed = whole.commit();
    #[cfg(test)]
    let renamed = if UNREADABLE.get() == 2 { Err(std::io::Error::other("the test says so")) } else { renamed };
    // Which form the mailbox has now, its file says, whatever the renaming said. One that can't be
    // read just now (a virus scanner has it) is the new one if the renaming said so.
    let switched = match header_now(file) {
        Ok(head) => head.is_some_and(|head| head.is_some()) == to.vault.is_some(),
        Err(_) if renamed.is_ok() => true,
        Err(why) => return Err(why.into()),
    };
    if !switched {
        return Err(renamed.err().map_or_else(|| "the mailbox file couldn't be replaced".to_string(), io_error).into());
    }
    if written_here {
        own::written(file, &trail);
    }
    if let Some(vault) = &to.vault {
        seal::keep(vault.clone());
    }
    seal::set_file(file, to.vault.clone());
    passed(10)?;
    // (Should this fail, the file itself still says that it is the new one.)
    if let Err(e) = Marker::add(file, "switched\n") {
        log::warn!("{}: that its encryption changed couldn't be noted ({e})", file.display());
    }
    let _ = packed.done();
    drop(gate);
    done.pieces = copied.len().saturating_add(blocks.len());
    Ok((done, keep, new_len, sum))
}

const NOT_READ_BACK: &str = "what was written couldn't be read back; nothing was changed";

/// Room left free beyond what is worked out to be needed.
const SPARE: u64 = if cfg!(test) { 1 << 20 } else { 64 << 20 };

/// Whether everything `messages` name in the content folder `dir`, which holds `files`, is here or
/// surely gone: an error ([`AWAY`]) when a cloud drive keeps a stand-in for a piece or a pack. When
/// the folder, all the content in it or a pack isn't there at all, which is how a share that dropped
/// and a folder still being copied look, what of it is missing ([`Lost::looks_away`]); else nothing.
fn all_here(dir: &Path, messages: &[(Id, WireParts)], files: &[(Digest, u64)]) -> Result<Lost, String> {
    let (mut content, mut packs) = (HashSet::new(), HashSet::new());
    for (_, wire) in messages {
        let parts = wire.parts();
        content.extend(parts.all_with_kind().map(|(_, p)| p.r.hash));
        packs.extend(parts.headers_at.map(|at| at.pack));
    }
    if content.is_empty() && packs.is_empty() {
        return Ok(Lost::default());
    }
    let here_packs: HashSet<u32> = pack::on_disk(dir).into_iter().map(|(n, _)| n).collect();
    if packs.iter().any(|n| !here_packs.contains(n) && pack::name(*n).is_some_and(|name| evicted(&dir.join(name)))) {
        return Err(AWAY.into());
    }
    let here: HashSet<Digest> = files.iter().map(|(name, _)| *name).collect();
    for hash in &content {
        let name = disk_name(dir, hash).ok_or(seal::LOCKED)?;
        if !here.contains(&name) && named_path(dir, &name).is_some_and(|(_, file)| evicted(&file)) {
            return Err(AWAY.into());
        }
    }
    let is_folder = fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir());
    let mut lost = Lost { away: !is_folder || (files.is_empty() && !content.is_empty()) || !packs.is_subset(&here_packs), ..Lost::default() };
    if lost.away {
        for (_, wire) in messages {
            let parts = wire.parts();
            let is_here = |hash: &Digest| disk_name(dir, hash).is_some_and(|name| here.contains(&name));
            parts.all_with_kind().map(|(_, p)| p.r.hash).filter(|hash| !is_here(hash)).for_each(|hash| lost.add(hash));
            if let (Some(block), Some(at)) = (parts.headers, parts.headers_at)
                && !here_packs.contains(&at.pack)
                && !is_here(&block.r.hash)
            {
                lost.add(block.r.hash);
            }
        }
    }
    Ok(lost)
}

/// The content that `wire` names and that isn't in the folder `dir`, which holds `files` and `packs`.
fn absent(dir: &Path, wire: &WireParts, files: &HashSet<Digest>, packs: &HashSet<u32>) -> Vec<Digest> {
    let parts = wire.parts();
    let there = |headers: bool, hash: &Digest| {
        headers && parts.headers_at.is_some_and(|at| packs.contains(&at.pack)) || disk_name(dir, hash).is_some_and(|name| files.contains(&name))
    };
    parts.all_with_kind().filter(|(headers, p)| !there(*headers, &p.r.hash)).map(|(_, p)| p.r.hash).collect()
}

/// Whether everything the mailbox file `file` names is in its own folder, but for what its conversion
/// knew to be missing (`without`): then the other form's folder has nothing that only it has.
fn is_complete(file: &Path, without: &HashSet<Digest>) -> bool {
    let dir = blob_dir(file);
    let Ok(files) = content_files(&dir) else { return false };
    let files: HashSet<Digest> = files.into_iter().map(|(name, _)| name).collect();
    let packs: HashSet<u32> = pack::on_disk(&dir).into_iter().map(|(n, _)| n).collect();
    let mut whole = true;
    let read = each_named(file, |wire| whole &= absent(&dir, wire, &files, &packs).iter().all(|name| without.contains(name)));
    whole && matches!(read, Ok(Some(())))
}

/// Memory shared by the threads of a conversion: each takes room for the piece it is at before it
/// reads it, and waits while the others have it. A piece larger than all of it goes alone.
pub(super) struct Room {
    free: Mutex<u64>,
    freed: std::sync::Condvar,
    all: u64,
}

pub(super) struct Taken<'a>(&'a Room, u64);

impl Room {
    /// 256 MB: with it, one piece at a time beyond 128 MB.
    fn new() -> Room {
        Room::of(256 << 20)
    }

    pub(super) fn of(all: u64) -> Room {
        Room { free: Mutex::new(all), freed: std::sync::Condvar::new(), all }
    }

    /// Room for a piece of `len` bytes and its other form.
    pub(super) fn take(&self, len: u64) -> Taken<'_> {
        let wanted = len.saturating_mul(2).min(self.all);
        let mut free = lock(&self.free);
        while *free < wanted {
            free = self.freed.wait(free).unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        *free = free.saturating_sub(wanted);
        Taken(self, wanted)
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let mut free = lock(&self.0.free);
        *free = free.saturating_add(self.1);
        self.0.freed.notify_all();
    }
}

/// What opens a file in the form `form` ([`index::replay_within`]).
fn opener(form: &Form) -> impl Fn(&MailboxId) -> Result<Arc<Vault>, String> + '_ {
    |id| form.vault.clone().filter(|v| v.id() == *id).ok_or_else(|| seal::LOCKED.to_string())
}

/// Whether the file just written says what the old one does, record by record.
fn check(written: &Path, len: u64, to: &Form, said: &HashMap<Key, Fp>, rest: &Fp) -> Result<(), String> {
    let read = regular(written).map_err(io_error)?;
    let new = index::replay_within(std::io::BufReader::with_capacity(1 << 20, read), len, index::MAX_RECORDS, Some(&open_budget()), &opener(to))
        .map_err(|e| format!("{NOT_READ_BACK} ({e})"))?;
    let whole = new.tail == Tail::Clean
        && new.good_len == len
        && new.rest.is_some_and(|(_, fp)| fp == *rest)
        && new.items.len() == said.len()
        && new.items.iter().all(|(key, item)| said.get(key) == Some(&item.fp));
    if whole { Ok(()) } else { Err(NOT_READ_BACK.into()) }
}

/// Whether every piece the new file names reads from the new folder.
fn check_pieces(to: &Form, content: &[Ref], blocks: &[Ref], progress: &ConvertProgress) -> Result<(), String> {
    let folders = Folders::new();
    let room = Room::new();
    let reads = |refs: &[Ref], read: &(dyn Fn(&Ref) -> bool + Sync)| {
        fan_out(refs.len(), |i| {
            let _taken = room.take(refs.get(i).map_or(0, |r| r.len));
            let ok = refs.get(i).is_some_and(read);
            progress.step();
            ok
        })
        .into_iter()
        .all(|ok| ok == Some(true))
    };
    // (The blocks' places aren't known by the folder until the switch: the writer that placed them
    // read each back as it wrote it.)
    let _ = blocks;
    if reads(content, &|r| get_in(&to.content, r, &folders).is_some()) { Ok(()) } else { Err(NOT_READ_BACK.into()) }
}

/// The content files in the folder `dir` as they are called there, with their lengths; none when
/// there is no such folder.
fn content_files(dir: &Path) -> std::io::Result<Vec<(Digest, u64)>> {
    let mut out = Vec::new();
    let subs = match fs::read_dir(dir) {
        Ok(subs) => subs,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for sub in subs {
        let sub = sub?;
        let name = sub.file_name();
        let Some(folder) = name.to_str().filter(|n| n.len() == 2 && is_hex(n)) else { continue };
        if !sub.file_type()?.is_dir() {
            continue;
        }
        for entry in fs::read_dir(sub.path())? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(digest) = name.to_str().filter(|n| n.starts_with(folder)).and_then(Digest::parse) else { continue };
            let meta = entry.metadata()?;
            if meta.file_type().is_file() {
                if out.len() >= MAX_ENTRIES {
                    return Err(std::io::Error::other("the content folder holds too many files"));
                }
                out.push((digest, meta.len()));
            }
        }
    }
    Ok(out)
}

/// The content of the file called `name` in the folder of `form`, checked: `None` when it isn't
/// what its name says (damaged). An error is one of reading it, which stops the conversion: what
/// can't be read now must not be taken for gone.
fn read_named(form: &Form, name: &Digest, len: u64) -> std::io::Result<Option<(Ref, Vec<u8>)>> {
    if len > MAX_BLOB.saturating_add(seal::EXTRA) {
        return Ok(None);
    }
    let Some((_, file)) = named_path(&form.content, name) else { return Ok(None) };
    let mut bytes = Vec::new();
    let expected = usize::try_from(len).map_err(|_| std::io::Error::other("not enough memory to read it"))?;
    bytes.try_reserve_exact(expected.saturating_add(1)).map_err(|_| std::io::Error::other("not enough memory to read it"))?;
    open_own(&file, |o| o.read(true))?.take(len.saturating_add(1)).read_to_end(&mut bytes)?;
    let bytes = match &form.vault {
        None => bytes,
        Some(vault) => match vault.open(Role::Content, &name.0, bytes) {
            Some(bytes) => bytes,
            None => return Ok(None),
        },
    };
    let r = Ref::of(&bytes);
    let named = form.vault.as_ref().map_or(r.hash, |v| Digest(v.name(Role::Content, &r.hash.0)));
    Ok((named == *name).then_some((r, bytes)))
}

/// Write the content files `files` of the form `from` in the form `to`. What was written, with its
/// length; damaged ones are left out.
fn copy_files(from: &Form, to: &Form, files: &[(Digest, u64)], progress: &ConvertProgress) -> Result<HashMap<Digest, u64>, String> {
    let room = Room::new();
    let done = fan_out(files.len(), |i| {
        let (name, len) = files.get(i)?;
        let _taken = room.take(*len);
        let copied = read_named(from, name, *len).and_then(|read| match read {
            Some((r, bytes)) => put(&to.content, &r, &bytes).map(|_| Some(r)),
            None => Ok(None),
        });
        progress.step();
        Some(copied.map_err(|e| format!("content file {}: {e}", name.hex())))
    });
    let mut out = HashMap::new();
    for one in done {
        if let Some(r) = one.flatten().ok_or("the content couldn't be read")?? {
            out.insert(r.hash, r.len);
        }
    }
    Ok(out)
}

/// What is remembered of a mailbox file whose encryption was changed, to `encrypted` or not.
fn note_change(file: &Path, encrypted: bool) -> Result<(), String> {
    let in_clear = matches!(header_of(file), Ok(Some(None)));
    let before = Marker::read(file).filter(|marker| !marker.sealed && in_clear).and_then(|marker| marker.from);
    Note::change(file, |note| {
        note.unsure = false;
        note.plain = in_clear && !encrypted;
        note.sealed = encrypted;
        if let Some(Is::Sealed(id)) = before {
            note.ids.insert(id);
        }
    })
}

/// With nothing encrypted beside it, that a mailbox is in the clear needs no saying.
pub(super) fn forget_plain(file: &Path) {
    if fs::symlink_metadata(beside(file, seal::FOLDER)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && let Err(e) = Note::change(file, |note| note.plain = false)
    {
        log::warn!("{}: what is remembered of its encryption couldn't be changed ({e})", file.display());
    }
}

/// Step 5: what is left of the old form `from` goes, but for `keep`, and, when the mailbox was
/// `encrypted`, those of the plain copies beside it that its owner agreed to lose; then the file that
/// says a conversion began, unless the computer refused to remove something of ours (then the owner
/// sees to it: [`left_behind`]). What is still there: that, and what was left on purpose (`keep`, a
/// cloud drive's stand-ins, files that aren't ours, reports that may be another mailbox's).
///
/// Only for as long as the mailbox file is the one that `watch` knows: once it isn't, all that is
/// still there stays, and is the owner's to see to.
///
/// The mailbox has its new form already: nothing here says that it hasn't. (An error is a test's.)
fn finish(path: &Path, from: &Form, encrypted: Option<&dyn Fn(&Path) -> bool>, keep: &Keep, watch: &mut Watch<'_>) -> Result<Vec<PathBuf>, String> {
    // (Exchanged since it was written: what is left of the old form is wherever its folder is now.)
    let Ok(file) = &place_of(path) else { return Ok(vec![from.content.clone(), from.documents.clone()]) };
    // (First: with `<file>.converting` gone, a mailbox in the clear with encrypted content beside it
    // is one put in another's place, unless this says otherwise. So that file stays without it.)
    let noted = note_change(file, encrypted.is_some());
    if let Err(e) = &noted {
        log::warn!("{}: what is remembered of its encryption couldn't be written ({e})", file.display());
    }
    pack::forget(&from.content);
    let Left { mut left, again } = remove_form(from, keep, watch);
    passed(8)?;
    // (What the mailbox file, its index and the other form's were being written as: a save's, and
    // this conversion's own if it was cut short, which may be the clear form.)
    let temps = temporaries(file, encrypted.is_some());
    let mut refused = again || noted.is_err();
    if let Some(is_agreed) = encrypted {
        refused |= !watch.gone(&beside(file, WORDS));
        let copies = plain_copies(path);
        let parts: HashSet<PathBuf> = copies.iter().flat_map(|copy| parts_of(copy)).collect();
        // (Some are beside a link the mailbox was opened through: that folder is watched as well.)
        let copies: Vec<_> = copies.iter().filter(|copy| is_agreed(copy) && !parts.contains(*copy)).collect();
        let copies: Vec<_> = copies.into_iter().map(|copy| (copy, Ground::of(copy, copy, copy))).collect();
        for (copy, ground) in copies {
            watch.beside = Some(ground);
            // (What is beside it goes only once this very file went here. Moved elsewhere by its owner meanwhile,
            // it needs that still; and so it stays, told, when this is cut short in between.)
            let parts: Vec<PathBuf> = parts_of(copy).into_iter().filter(|part| is_agreed(part)).collect();
            let went = watch.removed_now(copy);
            if went {
                let (content, documents, words) = (beside(copy, PLAIN), beside(copy, PLAIN_DAV), beside(copy, WORDS));
                let only_agreed = |part: PathBuf| if is_agreed(&part) { part } else { PathBuf::new() };
                pack::forget(&content);
                let form = Form { vault: None, content: only_agreed(content), documents: only_agreed(documents) };
                // (What the computer refuses to remove of them is told below.)
                remove_form(&form, &Keep::default(), watch);
                if is_agreed(&words) {
                    watch.gone(&words);
                }
            }
            let ground = watch.beside.take().filter(|ground| !ground.holds());
            if let Some(ground) = ground {
                // (Told by itself, and not kept in `<file>.converting`: that names the copy by its path, where
                // another's is now, and that one would go when the owner has what is left removed.)
                let left = parts.into_iter().chain((!went).then(|| copy.clone()));
                watch.moved.extend(left.filter_map(|part| match ground.moved(&part) {
                    Some(now) => fs::symlink_metadata(&now).is_ok().then_some(now),
                    None => part.file_name().map(PathBuf::from),
                }));
            } else if !went {
                refused |= fs::symlink_metadata(copy).is_ok();
            }
        }
    }
    let temps: Vec<PathBuf> = temps.into_iter().filter(|p| !watch.gone(p)).collect();
    refused |= !temps.is_empty();
    left.extend(temps);
    if encrypted.is_some() {
        left = in_the_clear(path);
    }
    sync_dir_of(file);
    passed(9)?;
    // (One that can't be read is left to its owner as what couldn't be removed is.)
    refused |= !watch.holds();
    if watch.replaced() {
        log::error!("{}: {REPLACED}", file.display());
        leave_alone(file);
        return Ok(left_behind(path));
    }
    if !refused {
        watch.gone(&beside(file, CONVERTING));
        sync_dir_of(file);
    }
    if watch.holds() {
        forget_plain(file);
    }
    Ok(left)
}

/// Have it remembered that what is beside the mailbox `file` doesn't fit it, and is only moved aside
/// from here on ([`Marker::void`]). Not beside a file its path only leads to now: that is another mailbox's.
fn leave_alone(file: &Path) {
    if is_exchanged(file) {
        return;
    }
    // (Either says it: one that can't be written doesn't keep the other from it.)
    let voided = Marker::add(file, &format!("{VOID}\n")).map_err(io_error);
    let noted = Note::change(file, |note| note.unsure = true);
    if let Err(e) = voided.and(noted) {
        log::warn!("{}: that what is beside it doesn't fit it couldn't be noted ({e})", file.display());
    }
}

/// The temporary files saves of the mailbox file left behind, and, with `words`, those of its word
/// index (which a plain mailbox's may be writing right now).
fn temporaries(file: &Path, with_words: bool) -> Vec<PathBuf> {
    let (Some(parent), Some(stem)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else { return Vec::new() };
    let parent = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
    let words = format!("{stem}{WORDS}");
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .take(MAX_ENTRIES)
        .filter(|e| e.file_name().to_str().is_some_and(|n| is_temp_of(n, stem) || with_words && is_temp_of(n, &words)))
        .map(|e| e.path())
        .collect()
}

/// What [`remove_form`] left.
#[derive(Default)]
struct Left {
    /// The folders that are still there.
    left: Vec<PathBuf>,
    /// Something of ours among it couldn't be removed: worth trying again.
    again: bool,
}

/// What a system's file manager puts into any folder it shows, and makes again when it wants it: it
/// doesn't keep a folder of ours that is empty otherwise.
const LITTER: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

/// Remove the content and documents of `form`, but for `keep`: only files named as ours are and
/// where ours are, and folders once they are empty; a link is never followed. A cloud drive's
/// stand-in (`.<name>.icloud`) stays: removing it removes what it stands for from the drive. It stops
/// where it is once the mailbox file isn't the one `watch` knows any more.
fn remove_form(form: &Form, keep: &Keep, watch: &mut Watch<'_>) -> Left {
    let mut out = Left::default();
    let real = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_dir());
    if real(&form.content) {
        // (A folder that can't be listed has something of ours in it for all that is known.)
        let listed = |dir: &Path, again: &mut bool| {
            let entries = fs::read_dir(dir);
            *again |= entries.is_err() && real(dir);
            entries.into_iter().flatten().flatten()
        };
        for sub in listed(&form.content, &mut out.again).filter(|_| !keep.all) {
            let folder = sub.file_name();
            let Some(folder) = folder.to_str().filter(|n| n.len() == 2 && is_hex(n)) else { continue };
            if !real(&sub.path()) {
                continue;
            }
            // (Another mailbox's folder isn't looked through.)
            if !watch.holds() {
                out.again = true;
                break;
            }
            for entry in listed(&sub.path(), &mut out.again) {
                let name = entry.file_name();
                let ours = entry.file_type().is_ok_and(|t| t.is_file())
                    && name.to_str().is_some_and(|n| match Digest::parse(n) {
                        Some(name) => n.starts_with(folder) && !keep.stays(&name),
                        None => n.get(..64).is_some_and(|stem| Digest::parse(stem).is_some() && is_temp_of(n, stem)),
                    });
                if ours {
                    out.again |= !watch.remove_content(&form.content, &entry.path());
                    removing();
                }
            }
            watch.remove_emptied(&sub.path());
        }
        for (n, path) in pack::on_disk(&form.content) {
            if !keep.pack_stays(n) && !watch.remove_content(&form.content, &path) {
                out.again = true;
            }
        }
        watch.remove_emptied(&form.content);
        if real(&form.content) {
            out.left.push(form.content.clone());
        }
    }
    // (All of them after one look: they are copies of what a server has, and are read again when one is
    // missing, `crate::dav_raw`.)
    if real(&form.documents) && !watch.remove_whole(&form.documents) && real(&form.documents) {
        out.again = true;
        out.left.push(form.documents.clone());
    }
    out
}

/// The other form of the mailbox `file` than the one it has: by its folders' names alone.
fn other_form(file: &Path, sealed: bool) -> Form {
    Form {
        vault: None,
        content: beside(file, if sealed { PLAIN } else { seal::FOLDER }),
        documents: beside(file, if sealed { PLAIN_DAV } else { SEALED_DAV }),
    }
}

/// Look at what a conversion of the mailbox at `path` that was cut short, or that the computer refused
/// part of, left beside it: which form is the mailbox's is noted while that can still be told (from
/// here on the file changes), and `<file>.converting` goes once nothing else of it is there. **No
/// content, document or copy is removed.** Not while another program holds the mailbox: that one may
/// be converting it at this moment. And have it remembered that the mailbox is encrypted ([`remember`]).
pub(super) fn look_beside(path: &Path) {
    if !is_due(path) {
        return;
    }
    let Ok(ours) = crate::mailbox_lock::share(path) else {
        log::info!("{}: what a change of its encryption left beside it is for the MailCraft that has it open", path.display());
        return;
    };
    let shared = shared(path);
    let _held = lock(&shared.state);
    // (Looked at again: a save may have been waited for.)
    let Ok(file) = &place_of(path) else { return };
    look(file, ours.is_some());
    // (Where there are no locks to be had, another program may be changing the note.)
    if ours.is_some() {
        remember(path, file, true);
    }
}

/// Whether there is anything for [`look_beside`] to do. (Out of reach, what has its name is another mailbox's.)
fn is_due(path: &Path) -> bool {
    place_of(path).is_ok_and(|file| is_unfinished(&file) || remember(path, &file, false))
}

/// [`look_beside`], of the mailbox file `file`, for who has its state and, when it is `locked`, the mailbox's
/// lock (there may be no locks to be had: then what may still be being written isn't noted as given up).
fn look(file: &Path, locked: bool) {
    let ground = Ground::of(file, file, file);
    let Some(marker) = Marker::read(file) else { return };
    // Only beside a mailbox that opens: one whose key isn't here is left as it is.
    let Ok(vault) = vault_of(file) else { return };
    if !matches!(header_of(file), Ok(Some(_))) {
        return;
    }
    let other = other_form(file, vault.is_some());
    let no_folders = [&other.content, &other.documents].iter().all(|dir| fs::symlink_metadata(dir).is_err());
    // Cut short as it was written, before anything else was made.
    if marker.run.is_none() && !marker.broken && no_folders {
        ground.remove(&beside(file, CONVERTING));
        return;
    }
    let standing = marker.standing(file);
    let Some(switched) = standing.filter(|switched| *switched || marker.undone || locked) else {
        log::warn!("{}: what a change of its encryption left beside it doesn't fit it, and is left alone", file.display());
        // (Noted in it before this mailbox gets any mail: it may be the only one that has that mail
        // when the file the marker speaks of is put back.)
        if standing.is_none() && !marker.void {
            leave_alone(file);
        } else if marker.void
            && !marker.broken
            && locked
            && marker.is_ours(file)
            && no_folders
            && parts_left(file, &marker, vault.is_some()).is_empty()
        {
            drop_void(file, &marker, &ground);
        } else if let Err(e) = Note::change(file, |note| note.unsure = true) {
            log::warn!("{}: that couldn't be noted ({e})", file.display());
        }
        return;
    };
    // (Said while it can be told: from here on the mailbox file may change.)
    let said = if switched { marker.switched } else { marker.undone };
    let noted = if said { Ok(()) } else { Marker::add(file, if switched { "switched\n" } else { "undone\n" }).map_err(io_error) };
    if let Err(e) = noted.and_then(|()| note_change(file, vault.is_some())) {
        log::warn!("{}: what a change of its encryption left beside it couldn't be noted yet ({e})", file.display());
        return;
    }
    if no_folders && parts_left(file, &marker, vault.is_some()).is_empty() {
        if ground.remove(&beside(file, CONVERTING)) {
            sync_dir_of(file);
            forget_plain(file);
        }
        return;
    }
    log::warn!("{}: files from a change of its encryption are beside it, for its owner to see to (File › Info)", file.display());
}

/// Remove a `<file>.converting` of this computer's that is void, with nothing else beside the mailbox
/// `file`: what comes there later is no more anybody's to remove without it ([`remove_left`]).
fn drop_void(file: &Path, marker: &Marker, ground: &Ground) {
    let noted = Note::change(file, |note| {
        note.unsure = false;
        // (Only it may have said so: `earlier_ids`.)
        if let Some(Is::Sealed(id)) = &marker.from {
            note.ids.insert(id.clone());
        }
    });
    match noted {
        Ok(()) => {
            ground.remove(&beside(file, CONVERTING));
            sync_dir_of(file);
        }
        Err(e) => log::warn!("{}: what a change of its encryption left beside it couldn't be noted yet ({e})", file.display()),
    }
}

/// [`look_beside`] on a thread of its own, if there is anything to look at: for whoever just opened
/// the mailbox and mustn't wait for the disk (File › Open). Its saves wait for it meanwhile. Not
/// without the mailbox's lock, which not every program that opens a mailbox takes (`mailcraft-cli
/// run`, for one it only reads), nor where there are no locks to be had: a window's start does it
/// there.
pub(crate) fn look_later(path: &Path) {
    if is_due(path)
        && let Ok(Some(ours)) = crate::mailbox_lock::share(path)
    {
        let path = path.to_path_buf();
        #[cfg(test)]
        LOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // (With no thread to be had, the next opening does it.)
        let _ = std::thread::Builder::new().name("mailbox look".into()).spawn(move || {
            look_beside(&path);
            drop(ours);
            #[cfg(test)]
            LOOKS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        });
    }
}

/// For a test: how many of [`look_later`]'s threads are at work.
#[cfg(test)]
pub(super) static LOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What `marker` left beside the mailbox `file` other than folders: files saves and the conversion were
/// writing, and, beside one that is `sealed`, its word index and the plain copies that were to go.
fn parts_left(file: &Path, marker: &Marker, sealed: bool) -> Vec<PathBuf> {
    let mut out = temporaries(file, sealed);
    if sealed {
        out.push(beside(file, WORDS));
        if marker.sealed && !marker.broken {
            out.extend(plain_copies(file).into_iter().filter(|copy| is_named(file, marker, copy)));
        }
    }
    out.retain(|p| fs::symlink_metadata(p).is_ok());
    out
}

/// Whether `marker` says that the owner agreed to lose the plain copy `copy`.
fn is_named(file: &Path, marker: &Marker, copy: &Path) -> bool {
    copy_line(file, copy).is_some_and(|line| marker.copies.contains(&line))
}

/// What a change of the encryption of the mailbox at `path` left beside it, for its owner to remove
/// ([`remove_left`]) or move aside ([`set_aside`]): the folders of the form it doesn't have, there
/// whatever the reason, and what else that change left. While there is any, its encryption can't be
/// changed. Nothing when the mailbox file can't be looked at.
pub fn left_behind(path: &Path) -> Vec<PathBuf> {
    let file = resolve(path);
    let Ok(Some(head)) = header_of(&file) else { return Vec::new() };
    let other = other_form(&file, head.is_some());
    let mut out: Vec<PathBuf> = [other.content, other.documents].into_iter().filter(|dir| fs::symlink_metadata(dir).is_ok()).collect();
    if let Some(marker) = Marker::read(&file) {
        out.extend(parts_left(&file, &marker, head.is_some()));
        out.push(beside(&file, CONVERTING));
    }
    out
}

/// The owner said that what is left beside the mailbox at `path` ([`left_behind`]) is to go. It does as
/// far as `<file>.converting` and the mailbox file agree that it is spare, and all that the mailbox
/// names is in its own folder: else an error, and nothing is removed. What is still there.
pub fn remove_left(path: &Path) -> Result<Vec<PathBuf>, String> {
    let file = &standing(path)?;
    let ours = crate::mailbox_lock::share(path).map_err(|crate::mailbox_lock::Taken| ELSEWHERE)?;
    let shared = shared(path);
    let _held = lock(&shared.state);
    let (sealed, ground) = (vault_of(file)?.is_some(), Ground::of(path, file, file));
    look(file, ours.is_some());
    let Some(marker) = Marker::read(file) else {
        return if left_behind(path).is_empty() { Ok(Vec::new()) } else { Err(UNFIT.into()) };
    };
    let Some(switched) = marker.standing(file) else { return Err(UNFIT.into()) };
    let is = || Some(marker.standing(file) == Some(switched) && is_complete(file, &marker.without));
    let mut watch = Watch::new(file, ground, &is);
    if watch.replaced() {
        return Err(UNFIT.into());
    }
    let is_agreed = |copy: &Path| is_named(file, &marker, copy);
    // Turned on, and past the switch: the plain copies its owner agreed to lose go too.
    let encrypted: Option<&dyn Fn(&Path) -> bool> = if sealed && switched { Some(&is_agreed) } else { None };
    // (Before the switch, what is there of the other form is a copy, and nothing of it is kept.)
    let mut keep = if switched { marker.keep.clone() } else { Keep::default() };
    let other = other_form(file, sealed);
    // (What an encrypted copy names can't be told without its key: with one there, all of it stays.)
    keep.all |= !sealed && !sealed_beside(file).is_empty();
    finish(path, &other, encrypted, &keep, &mut watch)?;
    if !watch.moved.is_empty() {
        let moved: Vec<String> = watch.moved.iter().map(|part| part.display().to_string()).collect();
        return Err(format!("{MOVED}\n{}", moved.join("\n")));
    }
    if watch.replaced() { Err(REPLACED.into()) } else { Ok(left_behind(path)) }
}

/// Whether [`remove_left`] would remove what is left beside the mailbox at `path`, as far as can be told
/// beforehand: a window offers it only then. (It reads the mailbox file through.)
pub fn removable(path: &Path) -> bool {
    let Ok(file) = &standing(path) else { return false };
    vault_of(file).is_ok() && Marker::read(file).is_some_and(|marker| marker.standing(file).is_some() && is_complete(file, &marker.without))
}

/// The end of the name of a folder moved aside, before the time it was.
const ASIDE: &str = ".aside-";

/// The owner said that the folders left beside the mailbox at `path` ([`left_behind`]) are to be moved
/// aside: each is renamed where it is, and nothing is removed but `<file>.converting`. Their new names.
pub fn set_aside(path: &Path) -> Result<Vec<PathBuf>, String> {
    let file = &standing(path)?;
    let _ours = crate::mailbox_lock::share(path).map_err(|crate::mailbox_lock::Taken| ELSEWHERE)?;
    let shared = shared(path);
    let _held = lock(&shared.state);
    let sealed = vault_of(file)?.is_some();
    if header_of(file)?.is_none() {
        return Err(PLAIN_HERE.into());
    }
    // (With a full disk the owner still gets them out of the way; what the note says stays careful.)
    if let Err(e) = note_change(file, sealed) {
        log::warn!("{}: what is remembered of its encryption couldn't be written ({e})", file.display());
    }
    let (other, ground) = (other_form(file, sealed), Ground::of(file, file, file));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |at| at.as_secs());
    let mut out = Vec::new();
    for dir in [&other.content, &other.documents] {
        if fs::symlink_metadata(dir).is_err() {
            continue;
        }
        let to = (0..100u32)
            .map(|n| beside(dir, &if n == 0 { format!("{ASIDE}{now}") } else { format!("{ASIDE}{now}-{n}") }))
            .find(|to| fs::symlink_metadata(to).is_err())
            .ok_or("no name is free to move it to")?;
        // (Another mailbox's folder isn't moved.)
        if !ground.holds() {
            return Err(crate::io::elsewhere_text().to_string());
        }
        pack::forget(dir);
        fs::rename(dir, &to).map_err(|e| format!("{}: {e}", dir.display()))?;
        out.push(to);
    }
    if unfinished(path) {
        if !ground.holds() {
            return Err(crate::io::elsewhere_text().to_string());
        }
        // (A link left in its place goes too, itself.)
        fs::remove_file(beside(file, CONVERTING)).map_err(io_error)?;
    }
    sync_dir_of(file);
    forget_plain(file);
    Ok(out)
}

/// The folders of the forms `ends` beside the mailbox `file` that were moved aside ([`set_aside`]).
pub(super) fn moved_aside(file: &Path, ends: &[&str]) -> Vec<PathBuf> {
    ends.iter().flat_map(|end| kept_aside(file, &[&format!("{}{ASIDE}", end.trim_start_matches('.'))])).collect()
}

/// The folders of the mailbox at `path` that were moved aside ([`set_aside`]) and are still there. They
/// may hold what a mailbox file that arrived since names: giving one its old name back puts it back.
pub fn folders_aside(path: &Path) -> Vec<PathBuf> {
    let mut out = moved_aside(&resolve(path), &[PLAIN, PLAIN_DAV, seal::FOLDER, SEALED_DAV]);
    out.sort();
    out
}

/// Whether part of what the mailbox at `path` was before its encryption changed is still beside it:
/// for a window to say.
pub fn unfinished(path: &Path) -> bool {
    is_unfinished(&resolve(path))
}

fn is_unfinished(file: &Path) -> bool {
    fs::symlink_metadata(beside(file, CONVERTING)).is_ok()
}

#[cfg(test)]
pub(super) fn is_marker_broken(path: &Path) -> bool {
    Marker::read(&resolve(path)).is_some_and(|marker| marker.broken)
}

/// Whether that doesn't fit the mailbox file there is now, so that it is only moved aside.
pub fn left_alone(path: &Path) -> bool {
    let file = &resolve(path);
    unfinished(path) && (Note::read(file).map_or(true, |note| note.unsure) || Marker::read(file).is_some_and(|marker| marker.void || marker.broken))
}

/// The bytes free for this user on the disk `file` is on, where that can be asked.
fn free_space(file: &Path) -> Option<u64> {
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    #[cfg(test)]
    if let Some(free) = FREE.get() {
        return Some(free);
    }
    #[cfg(unix)]
    {
        let stat = rustix::fs::statvfs(dir).ok()?;
        stat.f_bavail.checked_mul(stat.f_frsize)
    }
    #[cfg(windows)]
    {
        let dir = fs::canonicalize(dir).ok()?;
        // (`\\?\C:\…`, as Windows spells a path in full, against `C:\`.)
        let plain = PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        let disks = sysinfo::Disks::new_with_refreshed_list().ok()?;
        disks.iter().filter(|d| plain.starts_with(d.mount_point())).max_by_key(|d| d.mount_point().as_os_str().len()).map(|d| d.available_space())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

#[cfg(test)]
thread_local! {
    /// For a test: the free space there is.
    pub(super) static FREE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}
