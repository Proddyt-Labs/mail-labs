// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Info › Remove MailCraft's data from this computer (#177): everything MailCraft keeps
//! here, gone, for an installed or a portable copy alike.
//!
//! - **The command does the work, the dialog only asks.** `ui.removeAllData` removes the data;
//!   by hand (`run`) it first asks ([`crate::dialogs::confirmation`]). A script or the control
//!   channel (`execute`) runs it at once, without asking: whoever holds the window's key said
//!   what they meant. An agent may never run it (`NEVER` in the engine's `agent.rs`).
//! - **What goes where, in this order.** The window first makes sure the saver is idle (a save
//!   still running after its wait refuses the removal: nothing was touched, try again), then
//!   stops writing (no mailbox file any more, autosave off, no Send/Receive, nothing remembered
//!   again), asks the host ([`DataWipe`]) to remove its folders (the host alone knows them, and
//!   removes nothing outside the ones it resolves itself), and only then forgets the sign-ins
//!   the system's credential store keeps for every account here (through
//!   [`Services::secrets`]).
//! - **A failure is a line in a report, never a panic**, and the rest still goes. MailCraft quits
//!   once the report is read, or at once when there is nothing to report.
//! - Removing one account is `account.remove` (the same files, for that account alone).
//! - **Beside it, Open MailCraft's data folder** (#460, `ui.openDataFolder`): the host shows a
//!   folder in the system's file manager ([`DataFolder`]): the folder of the mailbox open now when
//!   the owner keeps it outside MailCraft's own folder (File › Open, `--mailbox`), else the
//!   settings folder the host resolved, which holds the mailbox and the settings. Decided when it
//!   is pressed, never from a param; an agent may never run it (it starts another program on the
//!   owner's screen, as opening an attachment does).

use egui::Ui;
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::{Dialog, Question};
use crate::theme::Tokens;

/// What the host removed ([`DataWipe::erase`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WipeReport {
    /// Files and folders removed (each counted once, folders with what was in them).
    pub removed: usize,
    /// What couldn't be removed (its path) and why.
    pub failed: Vec<(String, Why)>,
    /// What was left alone on purpose (its path) and why.
    pub left: Vec<(String, Why)>,
}

/// Why something was not removed. The window says it in the interface language
/// ([`Why::text`]); only the operating system's own words ([`Why::Io`]) are as it gave them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The system refused, in its words.
    Io(String),
    /// A link: it is removed itself and never followed.
    IsLink,
    /// Not a folder MailCraft keeps its data in: nothing in it is touched.
    NotOurs,
    NotFolder,
    TooDeep,
    TooMany,
    /// A path that was not inside the folder being cleared.
    Outside,
    /// A mailbox the owner keeps outside MailCraft's own folder (the file, its content folder
    /// and its word index): theirs.
    KeptByOwner,
    /// Not removed because the mailbox file of its folder could not be: a mailbox without its
    /// content would look whole and not be.
    MailboxStays,
    /// A key that encrypted copies of the mailbox can't be opened without.
    KeyNeeded,
    /// The key of a mailbox that stays.
    MailboxNeedsKey,
}

impl Why {
    pub fn text(&self) -> String {
        match self {
            Why::Io(e) => e.clone(),
            Why::IsLink => tl!("is a link: not followed, and nothing in it was removed").to_string(),
            Why::NotOurs => tl!("isn't a folder MailCraft keeps its data in: left alone").to_string(),
            Why::NotFolder => tl!("isn't a folder: left alone").to_string(),
            Why::TooDeep => tl!("is nested too deep: left alone").to_string(),
            Why::TooMany => tl!("has too many files: the rest was not removed").to_string(),
            Why::Outside => tl!("is outside the folder being cleared: left alone").to_string(),
            Why::KeptByOwner => {
                tl!("is part of a mailbox you opened from outside MailCraft's own folder: it is yours and was not touched").to_string()
            }
            Why::MailboxStays => tl!("was kept because the mailbox file beside it could not be removed: remove them together").to_string(),
            Why::KeyNeeded => tl!("it was kept, because encrypted copies of the mailbox can't be opened without it").to_string(),
            Why::MailboxNeedsKey => tl!("it was kept, because the mailbox, which is still there, can't be opened without it").to_string(),
        }
    }
}

fn line((path, why): &(String, Why)) -> String {
    format!("{path}: {}", why.text())
}

/// The host's way of removing what MailCraft keeps on this computer ([`Services::data_wipe`]).
///
/// By hand the window calls it on a thread of its own (#1876), so a host is `Send`.
pub trait DataWipe: Send {
    /// Remove the settings folder (the mailbox and its content, the preferences, the logs, the
    /// downloaded pictures) and the folder opened attachments are written to, and nothing else.
    /// `mailbox` is the file the window had open, if any: the host removes it only when it is
    /// in its own settings folder, and otherwise says that it was left.
    fn erase(&self, mailbox: Option<&std::path::Path>) -> WipeReport;

    /// [`DataWipe::erase`], telling `progress` what it is at and how much is gone, for the window
    /// to show while it works. A host that has nothing to tell removes without it.
    fn erase_reporting(&self, mailbox: Option<&std::path::Path>, progress: &WipeProgress) -> WipeReport {
        let _ = progress;
        self.erase(mailbox)
    }

    /// Whether what is removed is in a browser's storage, not in this computer's folders: what the
    /// owner is asked says so, and the page starts afresh instead of quitting.
    fn in_browser(&self) -> bool {
        false
    }
}

/// What a removal is busy with ([`WipeProgress::area`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    /// Not begun on anything yet.
    Starting,
    /// The mailbox file.
    Mailbox,
    /// The mailbox's content folders (attachments, calendars and contacts).
    Content,
    /// The mailbox's word index.
    WordIndex,
    /// The attachments opened from messages.
    Opened,
    Logs,
    /// The downloaded pictures.
    Pictures,
    /// The update's downloads.
    Updates,
    /// The preferences and whatever else is in the settings folder.
    Settings,
    /// The entries in the system's credential store, once the files are gone.
    SignIns,
}

impl Area {
    const ALL: [Area; 10] = [
        Area::Starting,
        Area::Mailbox,
        Area::Content,
        Area::WordIndex,
        Area::Opened,
        Area::Logs,
        Area::Pictures,
        Area::Updates,
        Area::Settings,
        Area::SignIns,
    ];

    /// What the window says is being removed.
    pub fn text(self) -> String {
        match self {
            Area::Starting => tl!("Getting ready…"),
            Area::Mailbox => tl!("The mailbox"),
            Area::Content => tl!("Attachments, calendars and contacts"),
            Area::WordIndex => tl!("The search index"),
            Area::Opened => tl!("Opened attachments"),
            Area::Logs => tl!("Logs"),
            Area::Pictures => tl!("Downloaded pictures"),
            Area::Updates => tl!("Downloaded updates"),
            Area::Settings => tl!("Settings and other files"),
            Area::SignIns => tl!("Sign-ins in the system's credential store"),
        }
        .to_string()
    }
}

/// How far a removal has got: written by the host's thread, read by the window each frame.
#[derive(Debug, Default)]
pub struct WipeProgress {
    removed: std::sync::atomic::AtomicUsize,
    area: std::sync::atomic::AtomicUsize,
}

impl WipeProgress {
    /// Files and folders gone so far.
    pub fn removed(&self) -> usize {
        self.removed.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// One more file or folder is gone.
    pub fn counted(&self) {
        self.removed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// What is being removed now.
    pub fn area(&self) -> Area {
        Area::ALL.get(self.area.load(std::sync::atomic::Ordering::Relaxed)).copied().unwrap_or(Area::Starting)
    }

    /// Say what is being removed now.
    pub fn enter(&self, area: Area) {
        let at = Area::ALL.iter().position(|a| *a == area).unwrap_or(0);
        self.area.store(at, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A removal under way on a thread of its own ([`MailApp::start_data_removal`]): the window shows
/// [`WipeProgress`] until the thread has taken the files and then the sign-ins out.
pub(crate) struct Removal {
    pub(crate) progress: std::sync::Arc<WipeProgress>,
    done: std::sync::mpsc::Receiver<Finished>,
    /// The names the thread is to take out of the credential store, kept here too: a thread that
    /// dies on the files leaves them to a thread of recovery.
    imported: Vec<crate::own_keys::ImportedKey>,
    keys: Vec<String>,
    /// The settings' sealed parts that weren't open, which name more of them.
    sealed: Vec<String>,
    /// The thread that answers is the recovery one: if it dies too, the names are only listed.
    recovering: bool,
}

/// What the thread of a removal hands back.
pub(crate) struct Finished {
    report: WipeReport,
    /// The host, back to be kept (none from a recovery).
    host: Option<Box<dyn DataWipe>>,
    entries: Entries,
}

/// What became of the entries in the credential store.
#[derive(Default)]
pub(crate) struct Entries {
    /// The imported keys whose entry in the credential store is still there.
    pub(crate) imported_left: Vec<crate::own_keys::ImportedKey>,
    /// The other entries still there.
    keys_left: crate::Stayed,
    /// The keys of the settings and of the mailbox that may still be there.
    sealing_left: Vec<String>,
    /// The mailbox's keys left there on purpose.
    kept: Vec<(String, Why)>,
    /// What the store said of itself while it was asked, taken on the thread that asked it (the
    /// window leaves the store's say to the thread meanwhile).
    trouble: Option<crate::StoreTrouble>,
    /// The names of some couldn't be read (they are sealed, and their key isn't to be had).
    pub(crate) unread: bool,
}

/// A thread started and waiting for its work, so that whether a thread can be had is known before
/// anything is touched.
struct Parked<T> {
    job: std::sync::mpsc::Sender<Box<dyn FnOnce() -> T + Send>>,
    done: std::sync::mpsc::Receiver<T>,
}

#[cfg(test)]
thread_local! {
    /// Tests: no thread can be had.
    pub(crate) static NO_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl<T: Send + 'static> Parked<T> {
    fn spawn(name: &str) -> Option<Parked<T>> {
        #[cfg(test)]
        if NO_THREAD.with(|n| n.get()) {
            return None;
        }
        let (job, jobs) = std::sync::mpsc::channel::<Box<dyn FnOnce() -> T + Send>>();
        let (answer, done) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                if let Ok(work) = jobs.recv() {
                    let _ = answer.send(work());
                }
            })
            .ok()?;
        Some(Parked { job, done })
    }

    /// Hand the work over; its answer comes on the receiver.
    fn start(self, work: impl FnOnce() -> T + Send + 'static) -> std::sync::mpsc::Receiver<T> {
        let _ = self.job.send(Box::new(work));
        self.done
    }
}

/// The sign-ins and imported keys taken out of the credential store, those that only the settings'
/// parts in `sealed` name too, and the keys of the settings and of the mailbox: what may still be
/// there of each, and why the store couldn't be used. Its state is asked once for all (one prompt,
/// not one for each), and those that fail leave the others their turn.
pub(crate) fn forget_in_store(
    store: Option<&dyn crate::SecretStore>,
    imported: Vec<crate::own_keys::ImportedKey>,
    keys: Vec<String>,
    sealed: &[String],
    mailbox: MailboxKeys,
) -> Entries {
    let Some(store) = store else { return Entries { unread: !sealed.is_empty(), ..Entries::default() } };
    let settings_key = crate::private_settings::STORE_KEY.to_string();
    let (mut sealing, keys): (Vec<String>, Vec<String>) = keys.into_iter().partition(|key| *key == settings_key);
    sealing.extend(mailbox.going);
    let first = if sealed.is_empty() { imported.first().map(|k| &k.store_key).or(keys.first()).or(sealing.first()) } else { Some(&settings_key) };
    let run = crate::Forgetting::start(store, first);
    // (Before anything is deleted: the key they are sealed with goes with the rest. A store that is
    // shut isn't asked again.)
    let named = if run.is_shut() {
        crate::private_settings::Named { unread: !sealed.is_empty(), ..Default::default() }
    } else {
        crate::private_settings::named_in(Some(store), sealed)
    };
    let noted = named.keys.clone();
    let (mut imported, keys) = (with(imported, named.imported), with(keys, named.keys));
    let (names_left, first) = run.forget(imported.iter().map(|k| k.store_key.clone()).collect());
    let (mut keys_left, second) = run.forget(keys);
    let (sealing_left, third) = run.forget(sealing);
    imported.retain(|k| names_left.names.contains(&k.store_key));
    // (Those the settings had noted are known to have been put there, as the window's own are.)
    let known = keys_left.names.iter().filter(|key| noted.contains(key) && !keys_left.there.contains(key)).cloned().collect::<Vec<_>>();
    keys_left.there.extend(known);
    Entries {
        imported_left: imported,
        keys_left,
        sealing_left: sealing_left.names,
        kept: mailbox.kept,
        trouble: second.or(first).or(third),
        unread: named.unread,
    }
}

/// `list` and those of `more` it hasn't got.
fn with<T: PartialEq>(mut list: Vec<T>, more: Vec<T>) -> Vec<T> {
    for one in more {
        if !list.contains(&one) {
            list.push(one);
        }
    }
    list
}

/// What the keys of the mailbox about to be removed are kept under: the one it is encrypted with, and
/// those of before its encryption was turned off.
#[derive(Default)]
struct SealedKeys {
    /// The mailbox file itself, where the window opened it through a link.
    file: Option<std::path::PathBuf>,
    current: Option<String>,
    earlier: Vec<String>,
    /// The mailbox couldn't be looked at: its name led to another place, or its folder wasn't there.
    away: bool,
}

fn sealed_keys(mailbox: Option<&std::path::Path>) -> SealedKeys {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let entry = mailcraft_host::mailbox_keys::entry;
        let Some(mailbox) = mailbox else { return SealedKeys::default() };
        let away = mailcraft_engine::store::out_of_sight(mailbox);
        SealedKeys {
            away: away.is_some(),
            file: Some(mailcraft_engine::store::convert::file_of(mailbox)),
            current: away.unwrap_or_else(|| mailcraft_engine::store::sealed_id(mailbox).ok().flatten()).map(|id| entry(&id)),
            earlier: mailcraft_engine::store::convert::earlier_ids(mailbox).iter().map(entry).collect(),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = mailbox;
        SealedKeys::default()
    }
}

/// What becomes of a mailbox's keys once its files were removed.
#[derive(Default)]
pub(crate) struct MailboxKeys {
    going: Vec<String>,
    /// Those that encrypted copies, or a mailbox that stays, still need.
    kept: Vec<(String, Why)>,
}

/// The keys of an encrypted mailbox go with it, and only with it: one that was left (the owner keeps
/// it elsewhere, only the link to it went, or it couldn't be removed) couldn't be opened without. So
/// do they all stay while encrypted copies of the mailbox are still there, and the earlier ones while
/// a mailbox that stays has encrypted content beside it. All of them stay, too, when the mailbox was `away`:
/// it is somewhere, whatever is gone.
fn sort_sealed_keys(mailbox: Option<&std::path::Path>, keys: SealedKeys) -> MailboxKeys {
    let Some(mailbox) = mailbox else { return MailboxKeys::default() };
    let SealedKeys { file, current, mut earlier, away } = keys;
    let places = [Some(mailbox), file.as_deref()];
    let gone = !away && places.iter().flatten().all(|place| matches!(place.try_exists(), Ok(false)));
    #[cfg(not(target_arch = "wasm32"))]
    let needed = {
        use mailcraft_engine::store::convert::{sealed_copy_remains, sealed_remains};
        // (Content alone, with the file that names it gone, is of no use to anybody.)
        away || places.iter().flatten().any(|place| if gone { sealed_copy_remains(place) } else { sealed_remains(place) })
    };
    #[cfg(target_arch = "wasm32")]
    let needed = false;
    // (One can be the mailbox's again: put back from a backup.)
    earlier.retain(|key| Some(key) != current.as_ref());
    let mut out = MailboxKeys::default();
    if gone {
        earlier.extend(current);
    } else {
        // (Said: the owner may go over the store themselves.)
        out.kept.extend(current.map(|key| (key, Why::MailboxNeedsKey)));
    }
    if needed {
        out.kept.extend(earlier.into_iter().map(|key| (key, Why::KeyNeeded)));
    } else {
        out.going = earlier;
    }
    out
}

/// What a removal whose thread died says.
fn died() -> WipeReport {
    WipeReport {
        failed: vec![(tl!("MailCraft's data").to_string(), Why::Io(tl!("the removal stopped before it was done").to_string()))],
        ..Default::default()
    }
}

/// The folder MailCraft keeps its settings (and, unless the owner keeps it elsewhere, the
/// mailbox) in, and the host's way of showing a folder in the system's file manager
/// ([`Services::data_folder`], #460).
pub struct DataFolder {
    /// The settings folder, as the host resolved it.
    pub path: std::path::PathBuf,
    /// Show a folder in the file manager.
    pub open: Box<dyn Fn(&std::path::Path) -> Result<(), FolderTrouble>>,
}

/// Why a folder couldn't be shown ([`DataFolder::open`]); the window says it in the interface
/// language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderTrouble {
    /// Not a whole path, or no folder is there.
    NotThere,
    /// No file manager could be started.
    NoFileManager,
}

impl FolderTrouble {
    pub fn text(self) -> String {
        match self {
            FolderTrouble::NotThere => tl!("The folder isn't there.").to_string(),
            FolderTrouble::NoFileManager => tl!("No file manager could be started to show the folder.").to_string(),
        }
    }
}

/// Which folder Open MailCraft's data folder shows now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    /// The settings folder, which holds the mailbox too (or there is no mailbox file).
    Settings(std::path::PathBuf),
    /// The folder of the open mailbox, kept outside the settings folder.
    Mailbox(std::path::PathBuf),
}

impl Shown {
    pub(crate) fn path(&self) -> &std::path::Path {
        match self {
            Shown::Settings(p) | Shown::Mailbox(p) => p,
        }
    }
}

/// How long the saver is waited for to be idle, after its flush: a sweep may still be queued.
const IDLE_WAIT: std::time::Duration = if cfg!(test) { std::time::Duration::from_millis(100) } else { std::time::Duration::from_secs(5) };

impl MailApp {
    /// `ui.removeAllData`: remove all of MailCraft's data from this computer, then quit. This is
    /// the call that waits for it and answers the report: a script and the control channel run it
    /// while the window answers them, and the browser can't spawn a thread. By hand
    /// [`MailApp::start_data_removal`] does the same on a thread of its own.
    pub(crate) fn remove_all_data(&mut self) -> Result<Value, String> {
        let mailbox = self.stop_writing()?;
        let Some(host) = self.services.data_wipe.as_ref() else { return Err(String::new()) };
        let sealed = sealed_keys(mailbox.as_deref());
        let report = host.erase(mailbox.as_deref());
        // Only now the sign-ins the system remembers: every entry MailCraft noted putting there,
        // whichever mailbox it was for, and those of the accounts here. What stays is listed.
        // (The private keys imported in File › Options › Security too, #30.)
        let (imported, keys, parts) = self.entries_to_forget();
        let mailbox_keys = sort_sealed_keys(mailbox.as_deref(), sealed);
        let entries = forget_in_store(self.services.secrets.as_deref(), imported, keys, &parts, mailbox_keys);
        Ok(self.report_entries(report, entries, false))
    }

    /// By hand, once the owner said yes: the same removal, with the same refusals and with
    /// nothing written from here on, but the files go on a thread of their own, and the sign-ins
    /// after them, while the window shows what is going ([`MailApp::show_data_removal`]) and
    /// answers once it is done ([`MailApp::poll_data_removal`]). Answers `{"pending": "removing"}`.
    pub(crate) fn start_data_removal(&mut self) -> Result<Value, String> {
        // A thread is had before anything is touched; without one it is the call that waits.
        let Some(parked) = Parked::spawn("data removal") else { return self.remove_all_data() };
        let mailbox = self.stop_writing()?;
        let Some(host) = self.services.data_wipe.take() else { return Err(String::new()) };
        // What the window keeps about the entries is settled here; the store itself is asked on
        // the thread, after the files.
        let (imported, keys, parts) = self.entries_to_forget();
        let store = self.services.secrets.clone();
        let ctx = self.ctx.clone();
        let progress = std::sync::Arc::new(WipeProgress::default());
        let shared = progress.clone();
        let (kept_imported, kept_keys, kept_parts) = (imported.clone(), keys.clone(), parts.clone());
        let done = parked.start(move || {
            let sealed = sealed_keys(mailbox.as_deref());
            let report = host.erase_reporting(mailbox.as_deref(), &shared);
            shared.enter(Area::SignIns);
            let mailbox_keys = sort_sealed_keys(mailbox.as_deref(), sealed);
            let entries = forget_in_store(store.as_deref(), imported, keys, &parts, mailbox_keys);
            // (The window may be asleep, minimised or behind another. This asks before the answer
            // is sent, so the frame it brings may find nothing yet: `poll_data_removal` asks again.)
            if let Some(ctx) = &ctx {
                ctx.request_repaint();
            }
            Finished { report, host: Some(host), entries }
        });
        self.data_removal = Some(Removal { progress, done, imported: kept_imported, keys: kept_keys, sealed: kept_parts, recovering: false });
        Ok(json!({"pending": "removing"}))
    }

    /// The entries of the credential store to delete, taken from what the window keeps about them:
    /// the imported private keys, the names of the others (the settings' own key among them), and
    /// the settings' parts that are still sealed, which name more ([`forget_in_store`] opens them).
    fn entries_to_forget(&mut self) -> (Vec<crate::own_keys::ImportedKey>, Vec<String>, Vec<String>) {
        let imported = crate::security::take_imported(self);
        let mut keys = self.secret_keys_to_forget();
        keys.extend(self.settings_key_to_forget());
        (imported, keys, self.take_sealed())
    }

    /// The checks, all of them before anything is touched, and then everything that writes stopped.
    /// The mailbox the window had open is handed back.
    fn stop_writing(&mut self) -> Result<Option<std::path::PathBuf>, String> {
        if self.data_removal.is_some() {
            return Err(tl!("MailCraft's data is being removed").to_string());
        }
        if self.data_removed {
            return Err(tl!("MailCraft's data has been removed already").to_string());
        }
        if self.services.data_wipe.is_none() {
            return Err(tl!("Removing MailCraft's data isn't available here").to_string());
        }
        // A save still running would write the mailbox back after (or while) it is removed: the
        // saver is waited for, and when it is not idle by then nothing has been touched.
        // (That wait, up to five seconds, is still on the window's thread, before any progress.)
        if let Some(saver) = &self.services.saver {
            saver.flush();
            let waited = mailcraft_time::Stopwatch::start();
            while saver.progress().is_some() {
                // (The browser can't sleep, #1337: there a save still running is said at once.)
                if cfg!(target_arch = "wasm32") || waited.so_far() >= IDLE_WAIT {
                    return Err(tl!("A save of the mailbox is still running: try again in a moment").to_string());
                }
                #[cfg(not(target_arch = "wasm32"))]
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        // Nothing writes any more: no Send/Receive, no mailbox file, nothing remembered.
        self.data_removed = true;
        self.services.sync_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        // (And the runs beside the first and a calendar read, which have flags of their own, #2418.)
        self.call_off_ews_extras();
        self.ews_calendar_stop();
        self.session.driver.round.queue.clear();
        let mailbox = self.session.path.take();
        self.autosave = false;
        self.session.close_all_composing();
        Ok(mailbox)
    }

    /// The files and the entries are gone: what could not be removed, in the report the owner
    /// reads, and the answer. `left` names the credential-store entries that may still be there, and
    /// `kept` those left there on purpose. `unread`: there may be others, whose names couldn't be read.
    fn report_entries(&mut self, mut report: WipeReport, entries: Entries, bring_forward: bool) -> Value {
        let Entries { imported_left, keys_left, sealing_left, kept, trouble, unread } = entries;
        let mut left = self.sign_ins_left(imported_left, keys_left);
        // (Never among the noted names: what goes over those deletes them, and other files may be
        // sealed with these by then.)
        left.extend(sealing_left);
        let stayed = !left.is_empty();
        for (key, why) in kept {
            report.left.push((crate::i18n::fmt(tl!("The system's credential store: {key}"), &[("key", &key)]), why));
        }
        for key in left {
            report.failed.push((
                crate::i18n::fmt(tl!("The system's credential store: {key}"), &[("key", &key)]),
                Why::Io(tl!("it could not be removed").to_string()),
            ));
        }
        if unread {
            report.failed.push((
                tl!("The system's credential store").to_string(),
                Why::Io(
                    tl!("the names of some sign-ins and private keys kept there couldn't be read, so they may still be there: look for entries named MailCraft, but keep those with “mailbox-key” in the name, unless this list says that they could not be removed: a mailbox may still need them")
                        .to_string(),
                ),
            ));
        }
        self.fetching.with.clear();
        self.fetching.agents.iter_mut().for_each(crate::graph_fetch::agents::AgentRead::forget_secret);
        self.forget_kept_of_mailbox();
        if stayed {
            report.failed.push((
                tl!("The system's credential store").to_string(),
                Why::Io(
                    tl!("something MailCraft kept there may still be there: unlock it if it is locked, look for entries named MailCraft and delete them, but keep those with “mailbox-key” in the name, unless this list says that they could not be removed: a mailbox may still need them")
                        .to_string(),
                ),
            ));
        } else if let Some(trouble) = trouble {
            report.failed.push((tl!("The system's credential store").to_string(), Why::Io(crate::store_trouble_notice(trouble))));
        }
        if !report.failed.is_empty() || !report.left.is_empty() {
            let in_browser = self.services.data_wipe.as_ref().is_some_and(|host| host.in_browser());
            self.set_dialog(Some(Dialog::Report {
                name: "dataRemoval",
                title: tl!("Remove MailCraft's Data").to_string(),
                lines: lines(&report, in_browser),
            }));
            // By hand the owner reads it, wherever the window is (minimised, or behind another).
            if let (true, Some(ctx)) = (bring_forward, &self.ctx) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                if ctx.input(|i| i.viewport().minimized == Some(true)) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }
        let said = |list: &[(String, Why)]| list.iter().map(line).collect::<Vec<_>>();
        json!({"removed": report.removed, "failed": said(&report.failed), "left": said(&report.left)})
    }

    /// Each frame while the files and sign-ins are being removed: when the thread is done, the
    /// host is given back, what stayed is noted and the report follows, or the quit.
    pub(crate) fn poll_data_removal(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(removal) = &self.data_removal else { return };
        match removal.done.try_recv() {
            Ok(finished) => self.finish_removal(finished),
            Err(TryRecvError::Empty) => {
                // (The thread asks for a frame just before it answers: a frame that finds nothing
                // yet is followed by this one, and it is also what finds a thread that died.)
                if let Some(ctx) = &self.ctx {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                }
            }
            // The thread died without an answer, on the files: nothing more is coming from it.
            // The sign-ins it was to take out go on a thread of recovery (the removal stays under
            // way, shown and holding the window, until that answers), and the files are said.
            Err(TryRecvError::Disconnected) => {
                let Some(removal) = self.data_removal.take() else { return };
                let (parked, store) = (Parked::spawn("data removal recovery"), self.services.secrets.clone());
                let (imported, keys, parts) = (removal.imported.clone(), removal.keys.clone(), removal.sealed.clone());
                if removal.recovering {
                    // (Dead again: what was to go is listed as still there.)
                    let (sealing_left, names) = keys.into_iter().partition(|key| key == crate::private_settings::STORE_KEY);
                    let keys_left = crate::Stayed { names, there: Vec::new() };
                    let unread = !parts.is_empty();
                    self.report_entries(died(), Entries { imported_left: imported, keys_left, sealing_left, unread, ..Entries::default() }, true);
                    return;
                }
                let Some(parked) = parked else {
                    // No thread to be had: the window takes them out itself, the last resort.
                    let entries = forget_in_store(store.as_deref(), imported, keys, &parts, MailboxKeys::default());
                    self.finish_removal(Finished { report: died(), host: None, entries });
                    return;
                };
                let (ctx, shared) = (self.ctx.clone(), removal.progress.clone());
                let done = parked.start(move || {
                    shared.enter(Area::SignIns);
                    let entries = forget_in_store(store.as_deref(), imported, keys, &parts, MailboxKeys::default());
                    if let Some(ctx) = &ctx {
                        ctx.request_repaint();
                    }
                    Finished { report: died(), host: None, entries }
                });
                self.data_removal = Some(Removal { done, recovering: true, ..removal });
            }
        }
    }

    /// The thread has answered: the host is kept again, what stayed is noted, the report follows.
    fn finish_removal(&mut self, finished: Finished) {
        self.data_removal = None;
        if let Some(host) = finished.host {
            self.services.data_wipe = Some(host);
        }
        // (A key of the settings made while the removal ran goes too.)
        self.private_settings_tick();
        self.report_entries(finished.report, finished.entries, true);
    }

    /// Note which entries of the credential store stayed, and name them for the report.
    fn sign_ins_left(&mut self, imported_left: Vec<crate::own_keys::ImportedKey>, keys_left: crate::Stayed) -> Vec<String> {
        let mut left: Vec<String> = imported_left.iter().map(|k| k.store_key.clone()).collect();
        self.ui.imported_keys = imported_left;
        left.extend(self.secrets_forgotten(keys_left));
        left
    }

    /// While the files are being removed: what is going and how many are gone, over everything,
    /// with no way to stop it (it is past asking once files go).
    pub(crate) fn show_data_removal(&self, ctx: &egui::Context) {
        let Some(removal) = &self.data_removal else { return };
        crate::software::repaint_after(ctx, std::time::Duration::from_millis(100));
        let t = Tokens::get(ctx);
        let id = egui::Id::unique("data_removal");
        crate::dialogs::scrim(ctx, &t, egui::LayerId::new(egui::Order::Middle, egui::Id::unique("data_removal_scrim")));
        crate::dialogs::window_in(ctx, id, false, tl!("Remove MailCraft's Data"), 420.0, |ui| {
            ui.horizontal(|ui| {
                crate::software::spinner(ui, ui.spacing().interact_size.y, None);
                ui.label(removal.progress.area().text());
            });
            ui.label(tln!(removal.progress.removed() as u64, "{n} file or folder removed", "{n} files and folders removed"));
            ui.label(
                egui::RichText::new(tl!("This can't be stopped. When it is done, MailCraft says what couldn't be removed, if anything, and quits."))
                    .color(t.text_dim),
            );
        });
        let layer = egui::LayerId::new(egui::Order::Middle, id);
        ctx.memory_mut(|m| m.set_modal_layer(layer));
        ctx.move_to_top(layer);
    }

    /// The folder Open MailCraft's data folder shows now: the open mailbox's own folder when it
    /// is kept outside the settings folder, else the settings folder. `None` without a host.
    ///
    /// A mailbox named relative to where MailCraft was started (`--mailbox work.mailcraft`) is
    /// made whole first (by the path alone). Whether it is inside the settings folder is asked
    /// of the paths as they are (one with `..` in it is elsewhere), and with `resolve` also of
    /// them as they really are (`..`, links, `\\?\` and letter case on Windows): inside by
    /// either, it is the settings folder.
    ///
    /// ponytail: the button's label asks without `resolve`, every frame File › Info is drawn,
    /// so it never touches the disk: resolving a path on a network share that has gone away
    /// blocks until the network gives up (or for ever on a hard NFS mount), and the window would
    /// freeze. Only the click resolves.
    pub(crate) fn data_folder_shown(&self, resolve: bool) -> Option<Shown> {
        use std::path::Path;
        let settings = &self.services.data_folder.as_ref()?.path;
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let mailbox = self.session.path.as_deref().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
        // (As they are only without `..`: `<settings>/../x` begins with the settings folder's name
        // and is beside it.)
        let plainly_in = |m: &Path| m.starts_with(settings) && !m.components().any(|c| c == std::path::Component::ParentDir);
        let elsewhere = mailbox.filter(|m| !plainly_in(m) && !(resolve && real(m).starts_with(real(settings))));
        Some(match elsewhere.as_deref().and_then(Path::parent) {
            Some(folder) => Shown::Mailbox(folder.to_path_buf()),
            None => Shown::Settings(settings.clone()),
        })
    }

    /// `ui.openDataFolder`: show the folder MailCraft keeps its data in, in the file manager.
    pub(crate) fn open_data_folder(&mut self) -> Result<Value, String> {
        if self.data_removed {
            return Err(tl!("MailCraft's data has been removed already").to_string());
        }
        let (Some(folder), Some(shown)) = (&self.services.data_folder, self.data_folder_shown(true)) else {
            return Err(tl!("There is no data folder to open here").to_string());
        };
        // Only ever a whole path, so that no program could take it for an option.
        if !shown.path().is_absolute() {
            return Err(FolderTrouble::NotThere.text());
        }
        (folder.open)(shown.path()).map_err(FolderTrouble::text)?;
        let which = if matches!(shown, Shown::Mailbox(_)) { "mailbox" } else { "settings" };
        Ok(json!({"opened": which}))
    }

    /// What the owner is asked before the data goes ([`question`]).
    pub(crate) fn data_removal_question(&self) -> Option<Question> {
        let host = self.services.data_wipe.as_ref()?;
        #[cfg(not(target_arch = "wasm32"))]
        let unsaved = {
            let own = self.services.data_folder.as_ref().map(|own| mailcraft_engine::store::convert::unsaved_mailboxes(&own.path));
            own.unwrap_or_default().into_iter().rev().collect::<Vec<_>>()
        };
        #[cfg(target_arch = "wasm32")]
        let unsaved = Vec::new();
        Some(question(host.in_browser(), &unsaved))
    }

    /// Once the data is gone and nothing is left to read, MailCraft goes.
    pub(crate) fn data_removal_tick(&mut self) {
        if self.data_removed && self.dialog.is_none() && self.data_removal.is_none() {
            self.quit_requested = true;
        }
    }
}

/// The report, as the lines the owner reads.
fn lines(report: &WipeReport, in_browser: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if !report.failed.is_empty() {
        lines.push(tl!("These could not be removed. Remove them yourself:").to_string());
        lines.extend(report.failed.iter().map(line));
    }
    if !report.left.is_empty() {
        lines.push(tl!("These were left alone:").to_string());
        lines.extend(report.left.iter().map(line));
    }
    // By outcome: a folder that was left (a link, a locked file) is still there.
    let then = match (report.failed.is_empty(), in_browser) {
        (true, false) => tl!("Everything else is gone. MailCraft quits when you close this."),
        (false, false) => tl!("Some of it is still there, as listed above. MailCraft quits when you close this."),
        (true, true) => tl!("Everything else is gone. MailCraft starts again when you close this."),
        (false, true) => tl!("Some of it is still there, as listed above. MailCraft starts again when you close this."),
    };
    lines.push(then.to_string());
    lines
}

/// The most mailboxes [`question`] names.
const NAMED: usize = 10;

/// What the owner is asked before the data goes. `unsaved`: the mailboxes in MailCraft's own folder that couldn't be
/// saved in their place ([`crate::kept_unsaved`]), the last kept first.
pub(crate) fn question(in_browser: bool, unsaved: &[std::path::PathBuf]) -> Question {
    if in_browser {
        return Question::new(
            tl!("Remove MailCraft's Data"),
            format!(
                "{}\n\n{}",
                tl!(
                    "This removes everything MailCraft keeps in this browser: the mailbox with its mail, contacts, calendar and tasks, and the settings. Changes that aren't saved are lost, and MailCraft starts again with nothing."
                ),
                tl!("Mail on the servers is not touched. This can't be undone."),
            ),
            tl!("Remove Everything"),
            Value::Null,
        )
        .permanent();
    }
    let unsaved = if unsaved.is_empty() {
        String::new()
    } else {
        let files = unsaved.iter().take(NAMED).map(|file| file.display().to_string()).chain((unsaved.len() > NAMED).then(|| "…".to_string()));
        let said = tl!(
            "Mailboxes that couldn't be saved in their place are in MailCraft's folder too, and may hold your newest mail. They go as well. To keep one, move its file and the folders named after it somewhere else first:"
        );
        format!("{said}\n{}\n\n", files.collect::<Vec<_>>().join("\n"))
    };
    Question::new(
        tl!("Remove MailCraft's Data"),
        format!(
            "{}\n\n{unsaved}{}\n\n{}",
            tl!(
                "This removes everything MailCraft keeps on this computer: every account's mail, attachments, contacts, calendar and settings, the sign-ins remembered in the system's credential store, downloaded pictures, opened attachments and logs."
            ),
            tl!("It is the same for an installed and a portable copy. MailCraft quits afterwards."),
            tl!("Mail on the servers is not touched. This can't be undone."),
        ),
        tl!("Remove Everything"),
        Value::Null,
    )
    .permanent()
}

/// File › Info: the section with the button.
pub(crate) fn section(app: &mut MailApp, ui: &mut Ui, t: &Tokens) {
    if app.services.data_wipe.is_none() && app.services.data_folder.is_none() {
        return;
    }
    ui.add_space(10.0);
    if app.services.data_wipe.as_ref().is_some_and(|host| host.in_browser()) {
        ui.label(egui::RichText::new(tl!("Data in this browser")).font(crate::theme::semibold(14.0)).color(t.accent_text));
        ui.label(
            egui::RichText::new(tl!("Take everything MailCraft keeps here with you when you are done with a shared computer.")).color(t.text_dim),
        );
        if ui.button(tl!("Remove MailCraft's data from this browser…")).on_hover_text(tl!("Mail on the servers is not touched.")).clicked() {
            let _ = app.run("ui.removeAllData", json!({}));
        }
        return;
    }
    ui.label(egui::RichText::new(tl!("Data on this computer")).font(crate::theme::semibold(14.0)).color(t.accent_text));
    ui.label(
        egui::RichText::new(tl!(
            "Take everything MailCraft keeps here with you when you are done: for a shared or work computer, or before deleting a portable copy."
        ))
        .color(t.text_dim),
    );
    ui.horizontal_wrapped(|ui| {
        if let Some(shown) = app.data_folder_shown(false) {
            let path = shown.path().to_string_lossy().to_string();
            let (label, tip) = match &shown {
                Shown::Settings(_) => (
                    tl!("Open MailCraft's data folder"),
                    crate::i18n::fmt(tl!("Shows {path}, which holds the mailbox and the settings, in your file manager."), &[("path", &path)]),
                ),
                Shown::Mailbox(_) => (
                    tl!("Open the mailbox's folder"),
                    crate::i18n::fmt(
                        tl!(
                            "Shows {path}, which holds the mailbox open now, in your file manager. MailCraft's settings are in a folder of their own."
                        ),
                        &[("path", &path)],
                    ),
                ),
            };
            if ui.button(label).on_hover_text(tip).clicked() {
                let _ = app.run("ui.openDataFolder", json!({}));
            }
        }
        if app.services.data_wipe.is_some()
            && ui.button(tl!("Remove MailCraft's data from this computer…")).on_hover_text(tl!("Mail on the servers is not touched.")).clicked()
        {
            let _ = app.run("ui.removeAllData", json!({}));
        }
    });
}

#[cfg(test)]
#[path = "data_removal_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "data_removal_thread_tests.rs"]
mod thread_tests;
