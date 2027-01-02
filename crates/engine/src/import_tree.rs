// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Importing a whole tree of mbox files at once (`file.importFolderTree`, #420): the folders of
//! another mail program that keeps its mail as mbox files, brought in as subfolders of one new
//! top folder.
//!
//! Everything about the tree is hostile: how many files, how deep, how big, what they are called.
//! A file is an mbox by its first bytes, never by its name; links are not followed; a name that
//! would climb out of the tree (`..`) or hold control characters is made harmless; and what is
//! over a cap is left and said. The engine reads a directory only where there is a file system
//! (`path`); the browser build and agents hand the files over as `entries`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::cmd::imported_dupes::Twins;
use crate::cmd::{base64_decode, fail};
use crate::spill::{Batch, Spill};
use crate::{CmdError, Session, p};

/// Deepest a tree is walked (directories below the chosen one).
pub const MAX_TREE_DEPTH: usize = 12;
/// Most directory entries looked at.
pub const MAX_TREE_ENTRIES: usize = 20_000;
/// Most folders made.
pub const MAX_TREE_FOLDERS: usize = 5_000;
/// Most messages taken from one file.
pub const MAX_FILE_MESSAGES: usize = crate::io::MAX_IMPORT_MESSAGES;
/// Most messages taken in all.
pub const MAX_TREE_MESSAGES: usize = 500_000;
/// Most bytes of mbox files taken in all when they are handed over as `entries` (already in
/// memory, as the browser does) (4 GB). Files read from a folder have no such cap when the mailbox
/// is kept in a file: only a message is held at a time and the content goes to disk beside it.
pub const MAX_TREE_BYTES: u64 = 4 << 30;
/// Most bytes of mbox files read from a folder in all while the mailbox is not kept in a file yet:
/// then every message stays whole in memory (1 GB; save the mailbox first, then there is none).
pub const MAX_UNSAVED_TREE_BYTES: u64 = if cfg!(test) { 200_000 } else { 1 << 30 };
/// Bytes of messages held whole before their content goes to disk.
const HELD: u64 = if cfg!(test) { 10_000 } else { 64 << 20 };
/// Most skipped files listed by name in the answer (the rest are counted).
const MAX_LISTED: usize = 200;
/// Why the first of the files and folders past [`MAX_TREE_ENTRIES`] is left out.
const NOT_LOOKED_AT: &str = "not looked at, nor what comes after it: more files and folders than one import looks at";
/// Longest a folder's name is kept, in characters.
const MAX_FOLDER_NAME: usize = 120;

/// How far a scan or an import has come, and whether its owner has had enough. Shared between the
/// thread that does the work and the window that shows it: counts only go up, and `cancel` is
/// looked at between files and between messages.
#[derive(Default)]
pub struct Progress {
    /// Folders looked into.
    pub folders: AtomicUsize,
    /// Mailbox files found.
    pub files: AtomicUsize,
    /// Messages found so far.
    pub messages: AtomicUsize,
    cancelled: AtomicBool,
}

impl Progress {
    /// Ask the work to stop; it ends with an error and changes nothing.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// (folders, files, messages) so far.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.folders.load(Ordering::Relaxed), self.files.load(Ordering::Relaxed), self.messages.load(Ordering::Relaxed))
    }

    fn check(&self) -> Result<(), CmdError> {
        if self.is_cancelled() { Err(fail("cancelled")) } else { Ok(()) }
    }
}

/// A mailbox file read and parsed, off the window's thread, waiting to be put into the mailbox.
pub struct ParsedFile {
    dirs: Vec<String>,
    name: String,
    /// Its messages. Past [`HELD`] bytes of them their content is on disk (or, for a preview, let
    /// go of), and these hold their headers.
    messages: Vec<std::sync::Arc<Message>>,
    /// What each of them needs the bytes it came as for.
    sealed: Vec<crate::io::Sealed>,
}

/// What the mailbox allows a tree import: where content may go, and how many messages may come in.
#[derive(Clone, Debug)]
pub struct Room {
    /// The mailbox file, when there is one: content goes beside it, and nothing but headers stays
    /// in memory.
    pub keep_at: Option<std::path::PathBuf>,
    /// Messages that may come in.
    pub messages: usize,
    /// Messages and folders together: with more the mailbox could not be opened again.
    pub items: usize,
}

impl Room {
    /// Whatever the mailbox of `s` allows.
    pub fn of(s: &Session) -> Result<Room, CmdError> {
        #[cfg(not(target_arch = "wasm32"))]
        let items = {
            // (With the account of this computer, made when there is none.)
            let mut after = s.mailbox.clone();
            after.local_account();
            crate::store::max_json_items().saturating_sub(crate::store::items_of(&after))
        };
        #[cfg(target_arch = "wasm32")]
        let items = MAX_TREE_MESSAGES.saturating_sub(s.mailbox.messages.len());
        if items == 0 {
            return Err(fail("this mailbox holds as many messages as it can: nothing was imported"));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let keep_at = s.path.clone();
        #[cfg(target_arch = "wasm32")]
        let keep_at = None;
        Ok(Room { keep_at, messages: MAX_TREE_MESSAGES, items })
    }
}

/// A whole tree read and parsed: what [`load_path`] and [`load_entries`] hand to the window, and
/// [`finish`] puts into the mailbox in one go.
pub struct Parsed {
    top: String,
    files: Vec<ParsedFile>,
    skipped: Vec<(String, &'static str)>,
    notes: Vec<String>,
    stopped: bool,
    count_only: bool,
    /// The mailbox file the messages' content was written beside, if it was.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    keep_at: Option<std::path::PathBuf>,
    /// (After the messages, which name it: let go of last.)
    #[cfg(not(target_arch = "wasm32"))]
    written: Option<crate::store::Written>,
    in_part: Vec<InPart>,
}

/// A file that came in, but not all of it.
struct InPart {
    path: String,
    /// Messages that came in ([`finish`] counts them), when there were more than are read.
    stopped_after: Option<usize>,
    /// Messages larger than one may be.
    too_large: usize,
    /// Encrypted messages there was no room for.
    no_room: usize,
}

/// Where a file's bytes are.
enum Source {
    Bytes(Vec<u8>),
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
}

/// An mbox file found: the names on disk of the folders above it, its own name, and its bytes.
struct Found {
    dirs: Vec<String>,
    name: String,
    source: Source,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
struct Walk {
    found: Vec<Found>,
    skipped: Vec<(String, &'static str)>,
    notes: Vec<String>,
    bytes: u64,
    /// The most bytes of one file, and of all of them, that are taken.
    max_file: u64,
    max_bytes: u64,
    /// The looking stopped at a cap.
    cut: bool,
}

impl Default for Walk {
    fn default() -> Walk {
        Walk {
            found: Vec::new(),
            skipped: Vec::new(),
            notes: Vec::new(),
            bytes: 0,
            max_file: crate::io::MAX_FILE,
            max_bytes: MAX_TREE_BYTES,
            cut: false,
        }
    }
}

/// Why a file or folder is left out, when that is no fault of what it holds but a cap or a
/// failure: the import is then not whole, and says so.
fn is_left_out(why: &str) -> bool {
    !matches!(why, "not a mailbox file" | "a link, not followed" | "not a file" | "has no name" | "has no content")
}

/// Why the file `name`, which doesn't start like an mbox, is left out: one that is called a mailbox
/// and isn't empty may be mail all the same, and counts as left out.
fn not_mbox(name: &str, empty: bool) -> &'static str {
    if empty || file_stem(name) == name { "not a mailbox file" } else { "called a mailbox, but doesn't start like one" }
}

impl Walk {
    fn skip(&mut self, path: String, why: &'static str) {
        self.skipped.push((path, why));
    }
}

/// Whether `head` (the first bytes of a file) starts like an mbox: a `From ` line, then a header.
/// (A byte order mark and blank lines before it are nothing to the reader either.)
pub fn looks_like_mbox(head: &[u8]) -> bool {
    let head = head.strip_prefix("\u{feff}".as_bytes()).unwrap_or(head);
    let head = head.get(head.iter().position(|b| !matches!(b, b'\r' | b'\n')).unwrap_or(0)..).unwrap_or_default();
    if !head.starts_with(b"From ") {
        return false;
    }
    let mut lines = head.split(|b| *b == b'\n');
    let first = lines.next().unwrap_or_default();
    if first.len() < 6 || first.len() > 1024 {
        return false;
    }
    // A header line follows: a name, a colon (RFC 5322 field names are printable, no spaces).
    lines.next().is_some_and(|l| {
        let colon = l.iter().position(|b| *b == b':');
        colon.is_some_and(|c| c > 0 && l.get(..c).is_some_and(|n| n.iter().all(|b| b.is_ascii_graphic())))
    })
}

/// A name from disk as a folder name: no control characters or slashes, never `.` or `..`, cut to
/// size at a character boundary. `None` when nothing is left.
pub fn tidy_name(raw: &str) -> String {
    let s: String = raw.chars().map(|c| if c.is_control() || matches!(c, '/' | '\\') { ' ' } else { c }).take(MAX_FOLDER_NAME).collect();
    // (Dots are looked at once it is cleaned: a character that shows nothing between two goes
    // with the cleaning, #454.)
    match mailcraft_model::clean_name(&s) {
        Some(name) if !name.chars().all(|c| c == '.') => name,
        _ => "Folder".to_string(),
    }
}

/// The folder a directory on disk stands for, by its name there: `Inbox.sbd` holds the
/// subfolders of `Inbox`.
fn dir_stem(raw: &str) -> &str {
    raw.get(raw.len().saturating_sub(4)..).filter(|e| e.eq_ignore_ascii_case(".sbd")).and_then(|_| raw.get(..raw.len() - 4)).unwrap_or(raw)
}

/// The folder a file stands for, by its name there: its name, without `.mbox`/`.mbx`.
fn file_stem(raw: &str) -> &str {
    raw.rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && (ext.eq_ignore_ascii_case("mbox") || ext.eq_ignore_ascii_case("mbx")))
        .map_or(raw, |(stem, _)| stem)
}

/// The folder name a directory on disk stands for.
fn dir_name(raw: &str) -> String {
    tidy_name(dir_stem(raw))
}

/// The folder name a file stands for.
fn file_name(raw: &str) -> String {
    tidy_name(file_stem(raw))
}

/// The names the folders of a tree are given: each name on disk is one folder (a file and the
/// `.sbd` directory of its name are one), and two side by side whose names are one once tidied
/// (`Team  Projects` and `Team Projects`, `Inbox` and `inbox`) stay two, the second `name (2)`,
/// as a .pst's do (#454). Only within the tree: what the mailbox has already is the folder a
/// second import of it comes into.
#[derive(Default)]
struct Names {
    /// (the folder above, as named here; a name on disk) → its name here.
    given: std::collections::HashMap<(Vec<String>, String), String>,
    /// (the folder above, as named here; a name here, lowered) taken.
    used: std::collections::HashSet<(Vec<String>, String)>,
    /// The next number to try for a name taken side by side, so that thousands of one name are
    /// not each tried from (2) up.
    next: std::collections::HashMap<(Vec<String>, String), usize>,
}

impl Names {
    /// The folder names, from the top, of the file `name` in the directories `dirs` (names on disk).
    fn of(&mut self, dirs: &[String], name: &str) -> (Vec<String>, String) {
        let mut here = Vec::with_capacity(dirs.len());
        for d in dirs {
            let named = self.name(&here, dir_stem(d));
            here.push(named);
        }
        let named = self.name(&here, file_stem(name));
        (here, named)
    }

    fn name(&mut self, above: &[String], stem: &str) -> String {
        let key = (above.to_vec(), stem.to_string());
        if let Some(had) = self.given.get(&key) {
            return had.clone();
        }
        let base = tidy_name(stem);
        let lower = base.to_lowercase();
        let named = if self.used.insert((above.to_vec(), lower.clone())) {
            base
        } else {
            let n = self.next.entry((above.to_vec(), lower)).or_insert(1);
            loop {
                *n = n.saturating_add(1);
                // Cut to leave room for the number: kept whole, it would be cut off again.
                let number = format!(" ({n})");
                let room = MAX_FOLDER_NAME.saturating_sub(number.chars().count());
                let cut: String = base.chars().take(room).collect();
                let name = format!("{}{number}", cut.trim_end());
                if self.used.insert((above.to_vec(), name.to_lowercase())) || *n == usize::MAX {
                    break name;
                }
            }
        };
        self.given.insert(key, named.clone());
        named
    }
}

/// Where a file comes in the order its folders are named: side by side, the folders of one name
/// once tidied together, the one already called so (`Team Projects`) before the others
/// (`Team  Projects`), which are numbered.
fn order_key(f: &Found) -> Vec<(String, bool, String)> {
    let part = |stem: &str| {
        let tidy = tidy_name(stem);
        (tidy.to_lowercase(), tidy != stem, stem.to_string())
    };
    f.dirs.iter().map(|d| part(dir_stem(d))).chain(std::iter::once(part(file_stem(&f.name)))).collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn walk_dir(root: &std::path::Path, w: &mut Walk, progress: &Progress) -> Result<(), CmdError> {
    use std::io::Read;
    let meta = std::fs::symlink_metadata(root).map_err(|e| fail(format!("{}: {e}", root.display())))?;
    if !meta.is_dir() {
        return Err(fail(format!("{} is not a folder", root.display())));
    }
    let mut seen = 0usize;
    // (directory, names of the folders above it, depth)
    let mut stack = vec![(root.to_path_buf(), Vec::<String>::new(), 0usize)];
    while let Some((dir, dirs, depth)) = stack.pop() {
        progress.check()?;
        progress.folders.fetch_add(1, Ordering::Relaxed);
        let above = dirs.iter().map(|d| dir_name(d)).collect::<Vec<_>>().join("/");
        let mut names: Vec<std::ffi::OsString> = match std::fs::read_dir(&dir) {
            Ok(rd) => rd.filter_map(|e| e.map(|e| e.file_name()).map_err(|_| w.skip(above.clone(), "can't be read")).ok()).collect(),
            Err(_) => {
                w.skip(above, "can't be read");
                continue;
            }
        };
        names.sort();
        // Pushed in reverse so that the first directory is walked first.
        let mut subdirs = Vec::new();
        for os in names {
            seen += 1;
            progress.check()?;
            if seen > MAX_TREE_ENTRIES {
                w.notes.push(format!("stopped looking after {MAX_TREE_ENTRIES} files and folders"));
                w.cut = true;
                w.skip(os.to_string_lossy().to_string(), NOT_LOOKED_AT);
                return Ok(());
            }
            let name = os.to_string_lossy().to_string();
            let shown = if dirs.is_empty() { name.clone() } else { format!("{above}/{name}") };
            let path = dir.join(&os);
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                w.skip(shown, "can't be read");
                continue;
            };
            let kind = meta.file_type();
            if kind.is_symlink() {
                w.skip(shown, "a link, not followed");
            } else if kind.is_dir() {
                if depth + 1 > MAX_TREE_DEPTH {
                    w.skip(shown, "nested too deeply");
                } else {
                    let mut below = dirs.clone();
                    below.push(name.clone());
                    subdirs.push((path, below, depth + 1));
                }
            } else if kind.is_file() {
                let mut head = Vec::new();
                let sniffed = std::fs::File::open(&path).and_then(|f| f.take(2048).read_to_end(&mut head));
                if sniffed.is_err() {
                    w.skip(shown, "can't be read");
                } else if !looks_like_mbox(&head) {
                    w.skip(shown, not_mbox(&name, head.is_empty()));
                } else if meta.len() > w.max_file {
                    w.skip(shown, "too large to hold in memory: save the mailbox to a file first");
                } else if w.bytes.saturating_add(meta.len()) > w.max_bytes {
                    w.skip(shown, "over the size one import takes: save the mailbox to a file first");
                } else {
                    w.bytes += meta.len();
                    progress.files.fetch_add(1, Ordering::Relaxed);
                    w.found.push(Found { dirs: dirs.clone(), name, source: Source::File(path) });
                }
            } else {
                w.skip(shown, "not a file");
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    Ok(())
}

/// Files handed over as `{"path": "Mail/Inbox.sbd/Sent", "data": base64}`.
fn from_entries(list: &[Value], w: &mut Walk, progress: &Progress) -> Result<(), CmdError> {
    for (i, e) in list.iter().enumerate() {
        progress.check()?;
        if i >= MAX_TREE_ENTRIES {
            w.notes.push(format!("stopped looking after {MAX_TREE_ENTRIES} files"));
            w.cut = true;
            w.skip(p::str(e, "path").unwrap_or("").chars().take(80).collect(), NOT_LOOKED_AT);
            break;
        }
        let raw = p::str(e, "path").unwrap_or("");
        // The path is only ever names to build folders from: `.` and `..` are no steps.
        let parts: Vec<&str> = raw.split(['/', '\\']).filter(|c| !c.is_empty() && *c != "." && *c != "..").collect();
        let Some((name, dirs)) = parts.split_last() else {
            w.skip(raw.chars().take(80).collect(), "has no name");
            continue;
        };
        if dirs.len() > MAX_TREE_DEPTH {
            w.skip(raw.chars().take(80).collect(), "nested too deeply");
            continue;
        }
        let Some(data) = p::str(e, "data") else {
            w.skip(raw.chars().take(80).collect(), "has no content");
            continue;
        };
        let Ok(bytes) = base64_decode(data) else {
            w.skip(raw.chars().take(80).collect(), "can't be read");
            continue;
        };
        if !looks_like_mbox(bytes.get(..2048).unwrap_or(&bytes)) {
            w.skip(raw.chars().take(80).collect(), not_mbox(name, bytes.is_empty()));
        } else if w.bytes.saturating_add(bytes.len() as u64) > MAX_TREE_BYTES || bytes.len() as u64 > crate::io::MAX_FILE {
            w.skip(raw.chars().take(80).collect(), "over the size one import takes");
        } else {
            w.bytes += bytes.len() as u64;
            progress.files.fetch_add(1, Ordering::Relaxed);
            w.found.push(Found { dirs: dirs.iter().map(|d| (*d).to_string()).collect(), name: (*name).to_string(), source: Source::Bytes(bytes) });
        }
    }
    Ok(())
}

/// The folder under `parent` called `name` (any case), made when it isn't there.
/// A folder that is an Outbox, or kept by a server, is never the one: its name is then made
/// different (`name (2)`). At most `max` folders are made (`made` counts them).
pub(crate) fn child_within(mb: &mut Mailbox, account: Id, parent: Option<Id>, name: &str, made: &mut usize, max: usize) -> Result<Id, CmdError> {
    let usable = |mb: &Mailbox, n: &str| -> Result<Option<Id>, ()> {
        match mb.folders.iter().find(|f| f.account == account && f.parent == parent && f.name.to_lowercase() == n.to_lowercase()) {
            None => Ok(None),
            Some(f) if f.kind == FolderKind::Custom && !mb.is_send_queue(f.id) && f.remote.is_empty() => Ok(Some(f.id)),
            Some(_) => Err(()),
        }
    };
    for n in 1..100 {
        let candidate = if n == 1 { name.to_string() } else { format!("{name} ({n})") };
        match usable(mb, &candidate) {
            Ok(Some(found)) => return Ok(found),
            Ok(None) => {
                if *made >= max {
                    return Err(fail(format!("more than {max} folders")));
                }
                *made += 1;
                return mb.add_folder(account, parent, &candidate).map_err(|e| fail(e.to_string()));
            }
            Err(()) => {}
        }
    }
    Err(fail(format!("no free name for the folder {name}")))
}

fn child(mb: &mut Mailbox, account: Id, parent: Option<Id>, name: &str, made: &mut usize) -> Result<Id, CmdError> {
    child_within(mb, account, parent, name, made, MAX_TREE_FOLDERS)
}

/// What one file gave.
#[derive(Default)]
struct FileRead {
    messages: Vec<std::sync::Arc<Message>>,
    sealed: Vec<crate::io::Sealed>,
    /// More messages than `limit` (or than the headers may hold): the rest were not read.
    more: bool,
    /// Messages over what one may be, left out.
    too_large: usize,
    /// The file couldn't be read to its end: what was taken of it is not used.
    broken: bool,
}

/// The messages of `input`, one at a time, up to `limit`: parsed, and, with `spill`, their content
/// put on disk as they come, so that what is held is a message and the headers of the rest.
fn stream(input: impl std::io::BufRead, limit: usize, spill: &mut Spill, progress: &Progress) -> Result<FileRead, CmdError> {
    use mailcraft_mime_model::{MboxItem, MboxReader};
    let mut out = FileRead::default();
    let mut batch = Batch::default();
    let cap = usize::try_from(crate::io::MAX_FILE).unwrap_or(usize::MAX);
    for item in MboxReader::new(input, cap) {
        progress.check()?;
        // (An error of the file ends it; one of the disk it is put on ends the import.)
        let Ok(item) = item else {
            out.broken = true;
            break;
        };
        let bytes = match item {
            MboxItem::Message(bytes) => bytes,
            MboxItem::TooLarge(_) => {
                out.too_large += 1;
                continue;
            }
        };
        if out.messages.len() >= limit || spill.full {
            out.more = true;
            break;
        }
        progress.messages.fetch_add(1, Ordering::Relaxed);
        let (m, sealed) = crate::io::read_message(&bytes);
        out.messages.push(std::sync::Arc::new(m));
        out.sealed.push(sealed);
        spill.added(&mut out.messages, &mut batch, bytes.len() as u64)?;
    }
    // (Every file's content goes to disk before the next is read: the held bytes are of all.)
    spill.flush(&mut out.messages, &mut batch)?;
    Ok(out)
}

/// Read and parse what the walk found. This is the heavy part (every file is read and every
/// message parsed), which is why it takes no `Session`: a host runs it on a thread. A file is read
/// as a stream, never whole: past [`HELD`] bytes of messages their content goes to disk beside the
/// mailbox file, so that the size of a file, and of the tree, is bounded by the disk alone.
fn parse_found(mut w: Walk, top: String, count_only: bool, room: &Room, progress: &Progress) -> Result<Parsed, CmdError> {
    w.found.sort_by_cached_key(order_key);
    let mut names = Names::default();
    let found = std::mem::take(&mut w.found);
    let mut messages_total = 0usize;
    // (The folders this comes to, by their names on disk, the top one aside.)
    let mut folders = std::collections::HashSet::<Vec<String>>::new();
    #[cfg(not(target_arch = "wasm32"))]
    let mut bytes_total = 0u64;
    let mut stopped = w.cut;
    let keep_at = room.keep_at.clone().filter(|_| !count_only);
    #[cfg(not(target_arch = "wasm32"))]
    let headers = if room.keep_at.is_some() { crate::store::headers_cap() } else { u64::MAX };
    #[cfg(target_arch = "wasm32")]
    let headers = u64::MAX;
    // (Before the messages, so that it is let go of after them.)
    let mut spill = Spill::new(keep_at.clone(), count_only, HELD, headers);
    let mut files = Vec::new();
    let mut in_part = Vec::new();
    for f in found {
        progress.check()?;
        let shown = f.dirs.iter().map(|d| dir_name(d)).chain(std::iter::once(file_name(&f.name))).collect::<Vec<_>>().join("/");
        let path: Vec<String> = f.dirs.iter().map(|d| dir_stem(d)).chain([file_stem(&f.name)]).map(str::to_string).collect();
        let new: Vec<Vec<String>> =
            (1..=path.len()).filter_map(|n| path.get(..n)).filter(|p| !folders.contains(*p)).map(<[String]>::to_vec).collect();
        let items = [messages_total, folders.len(), new.len(), 1].into_iter().fold(0, usize::saturating_add);
        let limit = MAX_FILE_MESSAGES.min(room.messages.saturating_sub(messages_total)).min(room.items.saturating_sub(items));
        if limit == 0 || spill.full {
            stopped = true;
            w.skip(shown, if spill.full { "over what one import holds in memory" } else { "over the number of messages one import takes" });
            continue;
        }
        let share = spill.share();
        let (got, whole) = match &f.source {
            Source::Bytes(bytes) => (stream(bytes.as_slice(), limit, &mut spill, progress), true),
            #[cfg(not(target_arch = "wasm32"))]
            Source::File(path) => {
                let Ok(file) = crate::io::regular_file(path) else {
                    w.skip(shown, "can't be read");
                    continue;
                };
                // (Never past the end it had: a file that keeps growing ends too.)
                let stamp = || file.metadata().map(|m| (m.len(), m.modified().ok())).ok();
                let Some(before) = stamp() else {
                    w.skip(shown, "can't be read");
                    continue;
                };
                crate::spill::opened(path);
                // The file is looked at again as it is opened: it may have grown, or be another one,
                // since the folder was looked through.
                let len = before.0;
                if len > w.max_file || bytes_total.saturating_add(len) > w.max_bytes {
                    w.skip(shown, "over the size one import takes: save the mailbox to a file first");
                    continue;
                }
                let mut head = Vec::new();
                let sniffed = std::io::Read::read_to_end(&mut std::io::Read::take(&file, 2048), &mut head).is_ok()
                    && std::io::Seek::rewind(&mut (&file)).is_ok();
                if !sniffed || !looks_like_mbox(&head) {
                    w.skip(shown, "can't be read, or changed while it was read");
                    continue;
                }
                let seen = std::cell::Cell::new(0u64);
                let stop = || progress.is_cancelled();
                let count = |n: u64| seen.set(seen.get().saturating_add(n));
                let input = std::io::BufReader::with_capacity(
                    1 << 20,
                    crate::spill::Watched { inner: std::io::Read::take(&file, len), stop: &stop, count: &count },
                );
                let got = stream(input, limit, &mut spill, progress);
                // A file cut short while it was read has fewer messages than it had, and one
                // written to may have had a message cut in two.
                let whole = stamp() == Some(before) && (seen.get() == len || got_more(&got));
                if whole {
                    bytes_total = bytes_total.saturating_add(len);
                }
                (got, whole)
            }
        };
        progress.check()?;
        let got = got?;
        if !whole || got.broken {
            drop(got);
            spill.back_to(share);
            w.skip(shown, "can't be read, or changed while it was read");
            continue;
        }
        let (dirs, name) = names.of(&f.dirs, &f.name);
        let shown = dirs.iter().chain(std::iter::once(&name)).map(String::as_str).collect::<Vec<_>>().join("/");
        if got.more {
            stopped = true;
            w.notes.push(format!("{shown}: stopped after {} messages", got.messages.len()));
        }
        if got.too_large > 0 {
            stopped = true;
            w.notes.push(format!("{shown}: {} message(s) over {} MB left out", got.too_large, crate::io::MAX_FILE >> 20));
        }
        if got.more || got.too_large > 0 {
            in_part.push(InPart { path: shown, stopped_after: got.more.then_some(0), too_large: got.too_large, no_room: 0 });
        }
        messages_total += got.messages.len();
        folders.extend(new);
        files.push(ParsedFile { dirs, name, messages: got.messages, sealed: got.sealed });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let written = spill.into_written();
    Ok(Parsed {
        top,
        files,
        skipped: w.skipped,
        notes: w.notes,
        stopped,
        count_only,
        keep_at,
        #[cfg(not(target_arch = "wasm32"))]
        written,
        in_part,
    })
}

/// Whether a read stopped early on purpose (the file was not read to its end, so its length
/// proves nothing).
#[cfg(not(target_arch = "wasm32"))]
fn got_more(got: &Result<FileRead, CmdError>) -> bool {
    got.as_ref().is_ok_and(|g| g.more)
}

/// Walk the folder at `path`, read every mbox file in it and parse the messages: no `Session`, so
/// a host can do it on a thread. `count_only` writes nothing and keeps only headers (for a preview). `room`
/// is what the mailbox allows ([`Room::of`]).
#[cfg(not(target_arch = "wasm32"))]
pub fn load_path(path: &str, name: Option<&str>, count_only: bool, room: &Room, progress: &Progress) -> Result<Parsed, CmdError> {
    let root = std::path::Path::new(path);
    let mut w = Walk::default();
    if room.keep_at.is_none() {
        // Nowhere to put content: it all stays in memory.
        (w.max_file, w.max_bytes) = (crate::io::MAX_FILE.min(MAX_UNSAVED_TREE_BYTES), MAX_UNSAVED_TREE_BYTES);
    } else {
        (w.max_file, w.max_bytes) = (u64::MAX, u64::MAX);
    }
    walk_dir(root, &mut w, progress)?;
    let top =
        name.map(tidy_name).or_else(|| root.file_name().map(|n| tidy_name(&n.to_string_lossy()))).unwrap_or_else(|| "Imported mail".to_string());
    parse_found(w, top, count_only, room, progress)
}

/// The same for files handed over as `entries`: they are in memory already, and stay so.
pub fn load_entries(list: &[Value], name: Option<&str>, count_only: bool, progress: &Progress) -> Result<Parsed, CmdError> {
    let mut w = Walk::default();
    from_entries(list, &mut w, progress)?;
    let top = name.map(tidy_name).unwrap_or_else(|| "Imported mail".to_string());
    let room = Room { keep_at: None, messages: MAX_TREE_MESSAGES, items: usize::MAX };
    parse_found(w, top, count_only, &room, progress)
}

#[derive(Default)]
struct Tally {
    path: String,
    files: usize,
    found: usize,
    added: usize,
    duplicates: usize,
}

/// `file.importFolderTree`: see the command's params.
pub fn run(s: &mut Session, v: &Value) -> Result<Value, CmdError> {
    let dry = p::bool(v, "dryRun").unwrap_or(false);
    let name = p::str(v, "name");
    let progress = Progress::default();
    let parsed = if p::bool(v, "staged").unwrap_or(false) {
        // Read and parsed by the window, off its thread, and handed over by `Session::stage_tree`.
        s.staged_tree.take().ok_or_else(|| fail("nothing is waiting to be imported"))?
    } else if let Some(list) = v.get("entries").and_then(Value::as_array) {
        load_entries(list, name, dry, &progress)?
    } else if let Some(path) = p::str(v, "path") {
        #[cfg(not(target_arch = "wasm32"))]
        {
            load_path(path, name, dry, &Room::of(s)?, &progress)?
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            return Err(fail("the browser can't read folders by path; pass `entries`"));
        }
    } else {
        return Err(fail("name a folder (`path`) or hand over its files (`entries`)"));
    };
    finish(s, parsed, dry)
}

/// Put a tree read by [`load_path`] or [`load_entries`] into the mailbox (or, `dry`, say what
/// would go in). Nothing here reads a file: it is quick enough for the window's thread.
pub fn finish(s: &mut Session, parsed: Parsed, dry: bool) -> Result<Value, CmdError> {
    if !dry && parsed.count_only {
        return Err(fail("that was only looked at, not read in full"));
    }
    // Content written beside a mailbox file is for that file.
    #[cfg(not(target_arch = "wasm32"))]
    if parsed.keep_at.is_some() && parsed.keep_at != s.path {
        return Err(fail("the mailbox was moved to another file while the folder was read, so nothing was imported: import it again"));
    }
    // (`parsed.written` stays where it is, and is let go of last: what no message that came in names
    // goes from disk again, and all of it after an error.)
    let Parsed { top, files, skipped, notes, mut stopped, mut in_part, .. } = parsed;
    let mut w = Walk { skipped, notes, ..Walk::default() };
    // Mail brought in from files lands in the local account, in folders of its own: never an
    // Outbox, never a folder a server keeps. A dry run does it all to a copy of the mailbox, so that
    // it says what the import would.
    let now = s.now();
    let mut copy = dry.then(|| s.mailbox.clone());
    let mb = copy.as_mut().unwrap_or(&mut s.mailbox);
    let local = mb.local_account();
    let mut made = 0usize;
    let mut unchecked = 0usize;
    let mut tallies: Vec<Tally> = Vec::new();
    let top_id = child(mb, local, None, &top, &mut made)?;
    let mut have: std::collections::HashMap<Id, Twins> = std::collections::HashMap::new();
    for f in files {
        let mut names: Vec<String> = vec![top.clone()];
        names.extend(f.dirs.iter().cloned());
        names.push(f.name.clone());
        let shown = names.get(1..).unwrap_or_default().join("/");
        // The folder this file is.
        let mut at = top_id;
        let mut failed_folder = None;
        for n in names.iter().skip(1) {
            match child(mb, local, Some(at), n, &mut made) {
                Ok(id) => at = id,
                Err(e) => {
                    failed_folder = Some(e.to_string());
                    break;
                }
            }
        }
        if let Some(why) = failed_folder {
            w.notes.push(format!("{shown}: {why}"));
            w.skip(shown, "its folder couldn't be made");
            continue;
        }
        // What the folder holds already, whole, and what this import put in it (a file read
        // twice), compared by what it is (#1401). Only that folder: the same mail in two of the
        // tree's folders, or elsewhere in the mailbox, comes into both, as it was kept.
        let ids = have.entry(at).or_insert_with(|| Twins::of(mb, &[at]));
        let slot = match tallies.iter().position(|t| t.path == shown) {
            Some(i) => i,
            None => {
                tallies.push(Tally { path: shown, ..Default::default() });
                tallies.len() - 1
            }
        };
        let (mut found_n, mut added, mut dups, mut no_room) = (0, 0, 0, 0);
        for (mut m, sealed) in f.messages.into_iter().zip(f.sealed) {
            found_n += 1;
            if ids.holds(&m) {
                dups += 1;
                continue;
            }
            if !crate::io::has_room(mb, &mut m, sealed, &mut unchecked) {
                no_room += 1;
                continue;
            }
            ids.add(&m);
            added += 1;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(written) = &parsed.written {
                written.comes_in(&m);
            }
            let mut m = std::sync::Arc::unwrap_or_clone(m);
            m.id = 0;
            m.uid = 0;
            m.folder = at;
            m.draft = false;
            if m.received == 0 {
                m.received = if m.date != 0 { m.date } else { now };
            }
            mb.add_message(m).map_err(|e| fail(e.to_string()))?;
        }
        if let Some(t) = tallies.get_mut(slot) {
            t.files += 1;
            t.found += found_n;
            t.added += added;
            t.duplicates += dups;
            if let Some(n) = in_part.iter_mut().find(|p| p.path == t.path).and_then(|p| p.stopped_after.as_mut()) {
                *n += added;
            }
            if no_room > 0 {
                stopped = true;
                w.notes.push(format!("{}: {no_room} encrypted message(s) left out: the mailbox has no room for them", t.path));
                match in_part.iter_mut().find(|p| p.path == t.path) {
                    Some(p) => p.no_room += no_room,
                    None => in_part.push(InPart { path: t.path.clone(), stopped_after: None, too_large: 0, no_room }),
                }
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        // (There was room for it all when the reading started.)
        if crate::store::items_of(mb) > crate::store::max_json_items() {
            return Err(fail("the mailbox changed while the folder was read, so nothing was imported: import it again"));
        }
        if let Some(written) = &parsed.written {
            written.keep();
        }
    }
    // What a cap or a failure left out, said as a whole.
    let left: usize = w.skipped.iter().filter(|(_, why)| is_left_out(why)).count();
    if left > 0 {
        stopped = true;
        w.notes.push(format!("not everything came in: {left} file(s) or folder(s) left out, listed in `skipped` with the reason"));
    }
    if !dry {
        s.view.folder = top_id;
        s.view.module = crate::Module::Mail;
        s.view.search.clear();
    }
    let added: usize = tallies.iter().map(|t| t.added).sum();
    let duplicates: usize = tallies.iter().map(|t| t.duplicates).sum();
    if !dry {
        // What came in, for the log: never a name, an address or a subject.
        log::info!("import: folder of mbox files, {added} imported, {duplicates} already there, into this computer");
    }
    // (Mail left out is listed before what is no mail, which may be a great many files.)
    w.skipped.sort_by_key(|(_, why)| !is_left_out(why));
    let listed: Vec<Value> =
        w.skipped.iter().take(MAX_LISTED).map(|(path, why)| json!({"path": path, "why": why, "leftOut": is_left_out(why)})).collect();
    let in_part: Vec<Value> = in_part
        .iter()
        .take(MAX_LISTED)
        .map(|f| json!({"path": f.path, "stoppedAfter": f.stopped_after, "tooLarge": f.too_large, "noRoom": f.no_room}))
        .collect();
    let folders: Vec<Value> = tallies
        .iter()
        .map(|t| json!({"path": t.path, "files": t.files, "messages": t.found, "added": t.added, "duplicates": t.duplicates}))
        .collect();
    Ok(json!({
        "dryRun": dry,
        "name": top,
        "folder": if dry { Value::Null } else { json!(top_id) },
        "folders": folders,
        "messages": added,
        "duplicates": duplicates,
        "skipped": listed,
        "skippedCount": w.skipped.len(),
        "leftOut": left,
        "inPart": in_part,
        "notes": w.notes,
        "stopped": stopped,
        "unchecked": unchecked,
    }))
}
