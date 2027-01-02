// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which mailbox files this installation wrote last: whose word a file is when it is opened
//! ([`super::Opened::word`]). Of each mailbox it saves it keeps, in its own settings and never in
//! the file, what the file's last saves came to ([`Trail`]). A file that comes to the newest of them,
//! where it was saved, is as this installation left it. One that comes to an earlier one, or lies
//! elsewhere, is an earlier state or a copy of the mailbox: what waits in it may have been done since.
//! Any other was written by somebody else, by another computer or by a version before this.
//!
//! Each save is noted before it is written, beside the one that is there, and as the only one once it
//! is: whichever of them a crash or a failed write leaves, the file is known. A note that can't be
//! written is no reason not to save: the owner is asked about the file when it is next opened.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use mailcraft_model::{CameFrom, Mailbox};

use super::index::Trail;
use super::{AtomicFile, Digest, create_private_dir_all};
use crate::cmd::from_file::Known;

/// The notes' folder in the settings folder, a file for each mailbox.
const FOLDER: &str = "saved-mailboxes";

/// The earlier saves kept of a mailbox, by which an earlier state of it is told from a file somebody
/// else wrote: both are asked about.
const SAVES: usize = 8;

/// The saves that may be the one in the file, kept of a mailbox: the last one known to be there and
/// those begun since that weren't seen to end.
const BEGUN: usize = 8;

/// The most mailboxes there are notes of; the one saved longest ago goes first.
const MAILBOXES: usize = 200;

/// What says that the window has started since notes are kept; no note, and never cleared as one.
const STARTED: &str = "started";

/// Before the digest of what sorts the owner's mail ([`sorting`]), and of what the owner let go to
/// each account's servers ([`answers`]), in a note.
const RULES: &str = "rules ";
/// Before a save that may be the one in the file.
const NOW: &str = "now ";
const ANSWERS: &str = "answers ";

static SETTINGS: OnceLock<PathBuf> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// For a test: the settings folder of this thread's saves and openings.
    pub(crate) static TEST_SETTINGS: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Has every save from now on noted in the settings folder `settings`. Without it no file is known
/// to have been written here.
pub fn note_saves_in(settings: &Path) {
    let _ = SETTINGS.set(settings.join(FOLDER));
}

/// Whether the window starts with its own mailbox for the first time since saves are noted, said once:
/// a version that noted nothing wrote it last. Not when that can't be kept.
pub fn first_start() -> bool {
    let Some(dir) = folder() else { return false };
    create_private_dir_all(&dir).is_ok() && super::create_private(&dir.join(STARTED)).is_ok()
}

/// Whether notes are kept.
pub fn kept() -> bool {
    folder().is_some()
}

fn folder() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_SETTINGS.with_borrow(Clone::clone) {
        return Some(dir.join(FOLDER));
    }
    SETTINGS.get().cloned()
}

/// The real name of the file at `path`, the same before it is first written and after.
pub fn real_name(path: &Path) -> PathBuf {
    let real = std::fs::canonicalize(path).ok().or_else(|| {
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Some(std::fs::canonicalize(dir).ok()?.join(path.file_name()?))
    });
    real.unwrap_or_else(|| path.to_path_buf())
}

/// The note of the mailbox file at `path`, known by its real name.
fn note_of(path: &Path) -> Option<PathBuf> {
    Some(folder()?.join(Digest::of(real_name(path).as_os_str().as_encoded_bytes()).hex()))
}

fn lines(note: &Path) -> Vec<String> {
    let mut text = String::new();
    let read = std::fs::File::open(note).and_then(|f| f.take(16 << 10).read_to_string(&mut text));
    if read.is_err() {
        return Vec::new();
    }
    text.lines().map(str::to_string).collect()
}

/// What sorts mail as it comes in `mailbox`, as one word: each rule that runs on this computer with
/// the folders it files into, and the Safe and Blocked Senders. `None` while that of a file is off.
fn sorting(mailbox: &Mailbox) -> Option<String> {
    if mailbox.from_file.rules_off {
        return None;
    }
    let mut rules = Vec::new();
    for rule in mailbox.rules.iter().filter(|r| !r.on_server()) {
        // (Another folder under the same id is another rule.)
        let into: Vec<_> = rule
            .actions
            .iter()
            .filter_map(|a| match a {
                mailcraft_model::Action::MoveTo(f) | mailcraft_model::Action::CopyTo(f) => mailbox.folder(*f),
                _ => None,
            })
            .map(|f| (f.id, f.account, f.kind, mailbox.folder_path(f.id), &f.remote, f.server.as_ref().map(|s| &s.id)))
            .collect();
        rules.push((mailcraft_model::Rule { server: None, ..rule.clone() }, into));
    }
    let all = serde_json::to_vec(&(rules, &mailbox.junk, &mailbox.junk_accounts)).ok()?;
    Some(Digest::of(&all).hex())
}

/// The owner's answers about each account's servers in `mailbox`, with the servers they are about, as
/// one word: what may go to them, and whether the account switches to Microsoft Graph.
fn answers(mailbox: &Mailbox) -> Option<String> {
    let of = |a: &mailcraft_model::Account| {
        let dav = a.dav.as_ref().map(|d| (d.asked_about(&a.email), d.send_calendars, d.send_contacts));
        (a.id, a.sign_in_server(false), a.graph_switch, a.keep_categories.clone(), dav)
    };
    let all: Vec<_> = mailbox.each_account().map(of).collect();
    Some(Digest::of(&serde_json::to_vec(&all).ok()?).hex())
}

/// A mailbox's note, as it is kept: a line each.
#[derive(Default)]
struct Note {
    /// What sorts mail and what was answered ([`RULES`], [`ANSWERS`]), as last saved.
    says: Vec<String>,
    /// The saves before, the newest last.
    earlier: Vec<String>,
    /// The saves that may be the one in the file, the newest last ([`BEGUN`]).
    now: Vec<String>,
}

impl Note {
    fn read(note: &Path) -> Note {
        let mut read = Note::default();
        for line in lines(note) {
            match line.strip_prefix(NOW) {
                Some(save) => read.now.push(save.to_string()),
                None if line.contains(' ') => read.says.push(line),
                None => read.earlier.push(line),
            }
        }
        read
    }

    fn write(&self, note: &Path) -> std::io::Result<()> {
        note.parent().map_or(Ok(()), create_private_dir_all)?;
        let new = !note.exists();
        let earlier = self.earlier.iter().skip(self.earlier.len().saturating_sub(SAVES));
        let now = self.now.iter().map(|save| format!("{NOW}{save}"));
        let text: String = self.says.iter().take(2).chain(earlier).cloned().chain(now).map(|l| l + "\n").collect();
        let mut file = AtomicFile::create(note)?;
        file.write_all(text.as_bytes())?;
        file.commit()?;
        if new {
            forget_the_oldest(note);
        }
        Ok(())
    }

    /// `save` is the one in the file: every other is an earlier one.
    fn settle(&mut self, save: &str) {
        self.earlier.append(&mut self.now);
        self.earlier.retain(|l| l != save);
        self.now.push(save.to_string());
    }
}

/// Notes that the file at `path` is about to say `trail`, with `mailbox` in it (`None`: what it
/// said before, in another form). [`written`] says when it does.
pub(super) fn note(path: &Path, trail: &Trail, mailbox: Option<&Mailbox>) {
    let Some(at) = note_of(path) else { return };
    let (mut note, save) = (Note::read(&at), trail.end());
    for (what, says) in [(RULES, mailbox.and_then(sorting)), (ANSWERS, mailbox.and_then(answers))] {
        if let Some(says) = says {
            note.says.retain(|l| !l.starts_with(what));
            note.says.push(format!("{what}{says}"));
        }
    }
    note.earlier.retain(|l| *l != save);
    if !note.now.contains(&save) {
        // (Never the first, which was seen to be there.)
        if note.now.len() >= BEGUN {
            note.earlier.push(note.now.remove(1));
        }
        note.now.push(save);
    }
    if let Err(e) = note.write(&at) {
        log::warn!("the save of the mailbox couldn't be noted ({e}): what waits in it is asked about when it is next opened");
        // (What it says of the saves before would hold for a file put back later.)
        let _ = std::fs::remove_file(&at);
    }
}

/// The file at `path` says `trail` now, which was noted ([`note`]): what it said before is an earlier
/// state of the mailbox from here on.
pub(super) fn written(path: &Path, trail: &Trail) {
    let Some(at) = note_of(path) else { return };
    let (mut note, save) = (Note::read(&at), trail.end());
    if note.now == [save.as_str()] {
        return;
    }
    // (Also when it isn't noted any more: another process that read the file meanwhile took the save
    // before for the last.)
    note.settle(&save);
    if let Err(e) = note.write(&at) {
        log::warn!("the save of the mailbox couldn't be noted as done ({e})");
        let _ = std::fs::remove_file(&at);
    }
}

/// Every note but `but`, with when it was last written.
fn notes(but: &Path) -> Vec<(std::time::SystemTime, PathBuf)> {
    let Some(entries) = but.parent().and_then(|dir| std::fs::read_dir(dir).ok()) else { return Vec::new() };
    let at = |e: &std::fs::DirEntry| e.metadata().ok().filter(std::fs::Metadata::is_file).and_then(|m| m.modified().ok());
    entries
        .flatten()
        .take(10 * MAILBOXES)
        .filter_map(|e| Some((at(&e)?, e.path())))
        .filter(|(_, path)| path != but && !path.ends_with(STARTED))
        .collect()
}

fn forget_the_oldest(but: &Path) {
    let mut all = notes(but);
    all.sort();
    let over = all.len().saturating_sub(MAILBOXES);
    for (_, path) in all.into_iter().take(over) {
        let _ = std::fs::remove_file(path);
    }
}

/// Whose word a mailbox file is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Word {
    /// As this installation last saved it there.
    Own,
    /// As it once saved it, there or elsewhere, and noted here: an earlier state of a mailbox of its
    /// own, or a copy.
    Earlier(PathBuf),
    /// Somebody else's: another program, another computer, a version that noted nothing.
    #[default]
    Other,
}

/// Whose word the file at `path` is, which says `trail`.
pub(super) fn word(path: &Path, trail: &Trail) -> Word {
    let Some(at) = note_of(path) else { return Word::Other };
    let (mut note, save) = (Note::read(&at), trail.end());
    if note.now.contains(&save) {
        // (Of several that may be there this is the one: another of them, put there later, is earlier.)
        if note.now.len() > 1 {
            note.settle(&save);
            let _ = note.write(&at);
        }
        return Word::Own;
    }
    let says = |note: &Note| note.now.contains(&save) || note.earlier.contains(&save);
    if says(&note) {
        return Word::Earlier(at);
    }
    notes(&at).into_iter().map(|(_, other)| other).find(|other| says(&Note::read(other))).map_or(Word::Other, Word::Earlier)
}

/// What is known of `mailbox`, opened from `path`, whose `word` isn't this installation's last: that
/// it is an earlier state of its own, and what of it is as last saved here all the same, so that it
/// didn't come with the file there now.
pub fn known(path: &Path, word: &Word, mailbox: &Mailbox) -> Known {
    let (at, why) = match word {
        Word::Earlier(at) => (Some(at.clone()), CameFrom::Earlier),
        Word::Own | Word::Other => (note_of(path), CameFrom::Elsewhere),
    };
    let noted = at.map(|at| Note::read(&at).says).unwrap_or_default();
    let is = |what: &str, says: Option<String>| says.is_some_and(|says| noted.contains(&format!("{what}{says}")));
    Known { rules: is(RULES, sorting(mailbox)), answers: is(ANSWERS, answers(mailbox)), why }
}
