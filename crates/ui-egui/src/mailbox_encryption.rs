// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Info › Encryption: the mailbox kept encrypted on this computer's disk, or in the clear
//! again, and its recovery key shown once more; and the question put for the recovery key of an
//! encrypted mailbox opened later (File › Open) whose key this computer hasn't got, or whether a file
//! in the clear in an encrypted mailbox's place is to be opened. (At launch the opening screen asks
//! both: [`crate::opening`].)
//!
//! - **The owner's own clicks alone.** `ui.encryptMailbox`, `ui.decryptMailbox`,
//!   `ui.encryptionLeftovers` and `ui.showRecoveryKey` only open the question, and only for the owner: the control channel, a
//!   script and an agent are refused ([`refuse`]), an agent may never run them (`NEVER` in the
//!   engine's `agent.rs`), and every button here does nothing for input the control channel
//!   injected ([`by_owner`]).
//! - **The recovery key is only drawn.** It is painted on the window, never a label: what
//!   `ui.inspect` and screen readers are given says that it is there, and that Copy puts it on the
//!   clipboard; while the window is being captured (`ui.screenshot`) dots are drawn in its place.
//!   It is dropped with the page that shows it.
//! - **On, in three steps:** what it means and which plain copies go with it; the recovery key,
//!   made and already in the system's credential store; one group of it typed back. Only then is
//!   the mailbox converted ([`mailcraft_host::mailbox_keys`]), on the host's thread, with the window
//!   showing how far it is and taking nothing else meanwhile.
//! - **What an interrupted change left is the owner's to see to.** It is listed in File › Info, and
//!   goes, or is moved aside, when they say so (`ui.encryptionLeftovers`); a start removes nothing.
//! - **Files are named, not where they are** ([`crate::file_names`]), but for what the owner is to
//!   remove by hand, once it is all in the mailbox's own folder.
//! - **Only the mailbox it was asked for.** Another can take its place while a page is up (one that
//!   was still being read, a file the system hands over): the question is then called off
//!   ([`call_off_if_moved`]), and nothing is converted.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{Margin, TextEdit, Ui};
use mailcraft_engine::store::convert::{
    ConvertProgress, Converted, Lost, accept_plain, in_sealed_place, leans_on_folder, left_behind, plain_copies, unfinished, unsure_reports,
};
use mailcraft_host::mailbox_keys::{Answer, Job, Prepared};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::MailApp;
use crate::dialogs::button_row;
use crate::i18n::fmt;
use crate::theme::{Tokens, semibold};
use crate::widgets::{plain_button, primary_button};

/// How the host does a [`Job`]: on a thread of its own, waking the window when it is done.
pub type Host = Box<dyn Fn(Job) -> Receiver<Result<Answer, String>>>;

/// How wide the question is.
const WIDTH: f32 = 480.0;
/// The longest recovery key typed: spaces and hyphens may be anywhere in it.
pub(crate) const MAX_TYPED: usize = 200;

/// What the engine and the host say here, in English, for `cargo xtask i18n` to find: they are
/// shown through `tl!`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const SAID_ELSEWHERE: [&str; 17] = [
    tl_later!("this mailbox is encrypted, and its key isn't available; enter its recovery key to open it"),
    tl_later!("that isn't the key of this mailbox (or the beginning of its file is damaged)"),
    tl_later!("that isn't a recovery key as MailCraft writes them: look for a mistyped letter or digit"),
    tl_later!(
        "The system's credential store couldn't keep the key and give it back, so the mailbox wasn't encrypted: without it MailCraft couldn't open the mailbox at the next start."
    ),
    tl_later!("The key isn't in the system's credential store. The recovery key you wrote down is the only copy."),
    tl_later!(
        "a cloud drive put part of the mailbox's content away; nothing was changed: have the drive download the mailbox's folder, and try again"
    ),
    tl_later!(
        "a cloud drive put away a copy of the mailbox that MailCraft kept beside it; nothing was changed: have the drive download the files beside the mailbox, and try again"
    ),
    tl_later!(
        "the file beside the mailbox that ends in .encryption can't be read; nothing was changed: make sure that you may read it, and try again"
    ),
    tl_later!("the mailbox is open in another MailCraft: close it there, and try again"),
    tl_later!(
        "Files written for the change couldn't be removed again, and may hold mail that isn't encrypted. Close what may be using them (a backup, a virus scanner), then remove them in File › Info."
    ),
    tl_later!(
        "a copy of the mailbox, or the report of an import, that you weren't shown turned up beside it; nothing was changed: start again to see it"
    ),
    tl_later!(
        "files from an earlier change of the mailbox's encryption are still beside it; nothing was changed: File › Info lists them, and can remove them or move them aside"
    ),
    tl_later!(
        "the files from the earlier change don't fit the mailbox file there is now, and may hold the only copy of some mail; nothing was removed: move them aside instead"
    ),
    tl_later!(
        "an encrypted mailbox was kept here, but the mailbox file isn't encrypted, or is gone; it may have been replaced, or a change of its encryption may not have finished: open it in MailCraft's window to say what to do"
    ),
    tl_later!(
        "the mailbox file was replaced by another one meanwhile (a cloud drive or a backup may have put an earlier one back), so the files beside it that weren't gone yet were kept. Close MailCraft, make sure that the mailbox file you want is in place, and start again: File › Info lists what is left"
    ),
    tl_later!(
        "the mailbox file's name has characters that aren't text, so it can't be encrypted; nothing was changed: rename the file and its folders, and try again"
    ),
    tl_later!(
        "The folder these copies of the mailbox were in was moved or replaced while they were being removed. What is left of them may hold mail that isn't encrypted. Look for them where that folder is now, and remove them there, not in the folder that took its place:"
    ),
];

/// Where the question stands.
enum Step {
    /// The host is asked something short (the credential store may be asking the owner).
    Asking,
    /// Turning it on: what it means, before a key is made. With the copies in the clear that go,
    /// those of them that lean on the mailbox's own folder ([`leans_on_folder`]), and the reports that
    /// may be another mailbox's, which stay.
    TurnOn {
        copies: Vec<PathBuf>,
        leaning: Vec<PathBuf>,
        unsure: Vec<PathBuf>,
    },
    /// The recovery key, to be written down.
    Show(Box<Prepared>),
    /// One group of it typed back.
    TypeBack {
        prepared: Box<Prepared>,
        typed: String,
        wrong: bool,
    },
    TurnOff,
    /// What a change of its encryption left: to be removed, unless it doesn't `fit`, or moved aside.
    Left {
        files: Vec<PathBuf>,
        fit: bool,
    },
    /// What it left is being looked at.
    Looking,
    /// That is being done.
    Clearing,
    /// Under way: to the encrypted form, or back.
    Converting {
        progress: Arc<ConvertProgress>,
        on: bool,
    },
    /// Parts of the mail are missing or damaged: whether to go on without them, and, before that,
    /// whether they are `gone` for good, where it looks as if they were only away. With the key made
    /// for it, when it is being turned on.
    Missing {
        lost: Lost,
        gone: bool,
        prepared: Option<Box<Prepared>>,
    },
    /// The recovery key of an encrypted mailbox, shown again.
    ShowAgain(Zeroizing<String>),
    /// An encrypted mailbox to be opened, whose key isn't here.
    Unlock {
        path: PathBuf,
        typed: Zeroizing<String>,
        shown: bool,
        why: String,
    },
    /// A mailbox to be opened that is in the clear where an encrypted one was.
    PlainHere(PathBuf),
    /// What is to be said at the end: it wasn't done, or something is left.
    Said(Vec<String>),
}

/// The question under way, if any, and what File › Info says.
#[derive(Default)]
pub(crate) struct State {
    step: Option<Step>,
    /// The mailbox the owner was asked about, and which opening of it: what is converted is this
    /// one or none. (`None` for one to be unlocked: that page has its own.)
    of: Option<(PathBuf, u64)>,
    waiting: Option<Receiver<Result<Answer, String>>>,
    /// The conversion to be begun once what is on its way to the disk is written, or, at the latest,
    /// at this time (milliseconds).
    queued: Option<(Job, f64)>,
    /// The mailbox to be opened once it is unlocked.
    opening: Option<PathBuf>,
    /// What `file.encryption` said, of which mailbox and opening.
    known: Option<(PathBuf, u64, Known)>,
    /// The opening whose leftovers were looked for, to tell the owner of them once.
    told_of: Option<u64>,
}

#[derive(Clone, Default)]
struct Known {
    encrypted: bool,
    left_alone: bool,
    /// What a change of its encryption left.
    left: Vec<String>,
    /// What is in the clear beside it, encrypted as it is.
    in_the_clear: Vec<String>,
    /// The folders that were moved aside.
    aside: Vec<String>,
    /// When it is asked again (milliseconds): the owner may be removing what is told here.
    until: Option<f64>,
}

impl State {
    /// The mailbox is being written in its other form, or what is beside it removed or moved: the
    /// window takes nothing else, and stays open.
    pub(crate) fn converting(&self) -> bool {
        matches!(self.step, Some(Step::Converting { .. } | Step::Clearing))
    }

    /// Whether a page of it is up: each asks the owner something, or says what is going on.
    pub(crate) fn open(&self) -> bool {
        self.step.is_some()
    }

    /// Whether its page has a field for the recovery key, or a group of it.
    pub(crate) fn asks_for_a_secret(&self) -> bool {
        match &self.step {
            Some(Step::TypeBack { .. } | Step::Unlock { .. }) => true,
            None
            | Some(
                Step::Asking
                | Step::TurnOn { .. }
                | Step::Show(_)
                | Step::TurnOff
                | Step::Left { .. }
                | Step::Looking
                | Step::Clearing
                | Step::Converting { .. }
                | Step::Missing { .. }
                | Step::ShowAgain(_)
                | Step::PlainHere(_)
                | Step::Said(_),
            ) => false,
        }
    }

    /// What `ui.inspect` says of it: the page, never what is on it.
    pub(crate) fn inspect(&self) -> Value {
        match &self.step {
            None => Value::Null,
            Some(Step::Asking) => json!("asking"),
            Some(Step::TurnOn { .. }) => json!("turnOn"),
            Some(Step::Show(_)) => json!("recoveryKey"),
            Some(Step::TypeBack { .. }) => json!("typeBack"),
            Some(Step::TurnOff) => json!("turnOff"),
            Some(Step::Looking) => json!("looking"),
            Some(Step::Left { .. }) => json!("leftovers"),
            Some(Step::Clearing) => json!("clearing"),
            Some(Step::Converting { .. }) => json!("converting"),
            Some(Step::Missing { gone: false, .. }) => json!("away"),
            Some(Step::Missing { .. }) => json!("missing"),
            Some(Step::ShowAgain(_)) => json!("recoveryKeyAgain"),
            Some(Step::Unlock { .. }) => json!("unlock"),
            Some(Step::PlainHere(_)) => json!("plainHere"),
            Some(Step::Said(_)) => json!("said"),
        }
    }
}

/// Whether this frame's input is the owner's own.
pub(crate) fn by_owner(app: &MailApp) -> bool {
    !app.driven && !app.control_recent()
}

/// `ui.encryptMailbox` and its like for whoever isn't the owner at the window.
pub(crate) fn refuse() -> Result<Value, String> {
    Err(tl!("Only you can do this, with a click in File › Info: it is never done for a script or an agent").to_string())
}

/// Whether `id` can be done now, for the window to grey it.
pub(crate) fn enabled(app: &MailApp) -> bool {
    app.services.mailbox_keys.is_some() && app.session.path.is_some() && app.autosave && !app.data_removed && app.mailbox_encryption.step.is_none()
}

/// The owner asked for `id` (`ui.encryptMailbox`, `ui.decryptMailbox`, `ui.encryptionLeftovers`,
/// `ui.showRecoveryKey`).
pub(crate) fn asked(app: &mut MailApp, id: &str) -> Result<Value, String> {
    if !by_owner(app) {
        return refuse();
    }
    if !enabled(app) {
        return Err(tl!("The mailbox's encryption can't be changed here: it isn't kept in a file of this computer").to_string());
    }
    if app.session.importing() {
        return Err(tl!("Wait for the import to finish first").to_string());
    }
    // (The copy is in the form the mailbox has now, and would stay in it.)
    if app.graph_switch_copy.is_some() {
        return Err(tl!(crate::graph_switch::BEING_SAVED).to_string());
    }
    let Some(path) = app.session.path.clone() else { return Err(String::new()) };
    app.mailbox_encryption.of = Some((path.clone(), app.session.openings()));
    match id {
        // (First of all: with them there it can't be changed, and nobody writes a key down for nothing.)
        "ui.encryptMailbox" | "ui.decryptMailbox" if !left_behind(&path).is_empty() => ask(app, Job::LookAtLeft { path }, Step::Looking),
        "ui.encryptMailbox" => {
            let copies = plain_copies(&path);
            let leaning = copies.iter().filter(|copy| leans_on_folder(&path, copy)).cloned().collect();
            app.mailbox_encryption.step = Some(Step::TurnOn { copies, leaning, unsure: unsure_reports(&path) });
        }
        "ui.decryptMailbox" => app.mailbox_encryption.step = Some(Step::TurnOff),
        "ui.encryptionLeftovers" => ask(app, Job::LookAtLeft { path }, Step::Looking),
        _ => ask(app, Job::Recovery { path }, Step::Asking),
    }
    Ok(json!({"pending": "encryption"}))
}

/// An encrypted mailbox the owner is opening has no key here: its recovery key is asked for. Or it is
/// a file in the clear in an encrypted one's place: whether to open it is. `false`: it is neither, or
/// nothing can be asked now.
pub(crate) fn offer_unlock(app: &mut MailApp, path: &std::path::Path) -> bool {
    if app.services.mailbox_keys.is_none() || app.mailbox_encryption.step.is_some() {
        return false;
    }
    if in_sealed_place(path) {
        app.mailbox_encryption.of = None;
        app.mailbox_encryption.step = Some(Step::PlainHere(path.to_path_buf()));
        return true;
    }
    if !mailcraft_engine::store::is_locked(path) {
        return false;
    }
    app.mailbox_encryption.of = None;
    app.mailbox_encryption.step =
        Some(Step::Unlock { path: path.to_path_buf(), typed: Zeroizing::new(String::new()), shown: false, why: String::new() });
    true
}

/// Have the host do `job`, showing `step` until it answers.
fn ask(app: &mut MailApp, job: Job, step: Step) {
    let Some(host) = &app.services.mailbox_keys else { return };
    app.mailbox_encryption.waiting = Some(host(job));
    app.mailbox_encryption.step = Some(step);
}

/// How long a conversion waits for a save under way before it begins (milliseconds). (It is safe to
/// begin meanwhile: the two wait for each other at the file. This is so that the save comes first.)
const SAVE_PATIENCE_MS: f64 = 120_000.0;

/// Convert the mailbox, once what is on its way to the disk is written: [`poll`] looks each frame, for
/// a large save takes a while and the window doesn't stand still for it.
fn convert(app: &mut MailApp, job: Job, progress: Arc<ConvertProgress>, on: bool) {
    app.mailbox_encryption.queued = Some((job, crate::now_ms() + SAVE_PATIENCE_MS));
    app.mailbox_encryption.step = Some(Step::Converting { progress, on });
    begin_queued(app);
}

/// Whether a save is under way. (A sweep of the content folder writes nothing of the mailbox.)
fn saving(app: &MailApp) -> bool {
    app.services.saver.as_ref().and_then(|s| s.progress()).is_some_and(|p| p.stage != mailcraft_engine::io::SaveStage::Sweeping)
}

/// Begin the conversion that waits for a save, if it needn't any more.
fn begin_queued(app: &mut MailApp) {
    let Some((_, until)) = &app.mailbox_encryption.queued else { return };
    if crate::now_ms() < *until && saving(app) {
        return;
    }
    if let (Some((job, _)), Some(host)) = (app.mailbox_encryption.queued.take(), &app.services.mailbox_keys) {
        app.mailbox_encryption.waiting = Some(host(job));
    }
}

/// Once an opening: that a change of the mailbox's encryption left something beside it.
fn tell_of_left(app: &mut MailApp) {
    let opening = app.session.openings();
    if app.mailbox_encryption.told_of == Some(opening) || app.services.mailbox_keys.is_none() || !app.autosave {
        return;
    }
    let Some(path) = &app.session.path else { return };
    let left = unfinished(path);
    app.mailbox_encryption.told_of = Some(opening);
    if left {
        app.status(tl!("Files from a change of the mailbox's encryption are still beside it: see File › Info."));
    }
}

/// `text`, which the engine or the host said, in the owner's language and with files' names alone.
fn said(text: &str) -> String {
    crate::file_names::names_only(tl!(text))
}

/// Once a frame: what the host answered.
pub(crate) fn poll(app: &mut MailApp, ctx: &egui::Context) {
    tell_of_left(app);
    begin_queued(app);
    if app.mailbox_encryption.queued.is_some() {
        crate::software::repaint_after(ctx, std::time::Duration::from_millis(100));
    }
    let Some(rx) = &app.mailbox_encryption.waiting else { return };
    let answer = match rx.try_recv() {
        Ok(answer) => answer,
        Err(TryRecvError::Empty) => {
            crate::software::repaint_after(ctx, std::time::Duration::from_millis(100));
            return;
        }
        // The thread ended without a word. (Whatever it was at, one whole mailbox is there.)
        Err(TryRecvError::Disconnected) => Err(tl!("it stopped before it was done; the mailbox is whole, as it was or as it was to be").to_string()),
    };
    let state = &mut app.mailbox_encryption;
    state.waiting = None;
    state.known = None;
    let was = state.step.take();
    match answer {
        Ok(Answer::Prepared(prepared)) => state.step = Some(Step::Show(prepared)),
        Ok(Answer::Recovery(text)) => state.step = Some(Step::ShowAgain(text)),
        Ok(Answer::Forgotten) => {}
        // (Gone meanwhile: the owner may have removed them by hand.)
        Ok(Answer::Leftovers { files, .. }) if files.is_empty() => {
            state.step = Some(Step::Said(vec![tl!("Nothing had to be moved. The mailbox's encryption can be changed again.").to_string()]));
        }
        Ok(Answer::Leftovers { files, fit }) => state.step = Some(Step::Left { files, fit }),
        Ok(Answer::Removed(left)) if left.is_empty() => app.status(tl!("The files the change of the mailbox's encryption left are gone.")),
        Ok(Answer::Removed(left)) => {
            let mut lines = vec![tl!("These are still there, because they are in use, or hold something that couldn't be read or that an encrypted copy needs. You can move the folders aside in File › Info:").to_string()];
            lines.extend(left.iter().map(|p| name_of(p)));
            state.step = Some(Step::Said(lines));
        }
        Ok(Answer::MovedAside(now)) => {
            let mut lines = vec![tl!("Nothing was removed. The folders are beside the mailbox under these names. Delete them yourself once you are sure you don't need them:").to_string()];
            lines.extend(now.iter().map(|p| name_of(p)));
            state.step = Some(Step::Said(if now.is_empty() {
                vec![tl!("Nothing had to be moved. The mailbox's encryption can be changed again.").to_string()]
            } else {
                lines
            }));
        }
        Ok(Answer::Converted(done)) => converted(app, &done, matches!(was, Some(Step::Converting { on: true, .. }))),
        Ok(Answer::Missing { lost, prepared }) => state.step = Some(Step::Missing { gone: !lost.looks_away(), lost, prepared }),
        Ok(Answer::Unlocked { kept }) => {
            if !kept {
                app.status(tl!("The key couldn't be kept in the system's credential store: the recovery key is asked for again next time."));
            }
            if let Some(path) = app.mailbox_encryption.opening.take() {
                let _ = app.run("file.open", json!({"path": path.to_string_lossy()}));
            }
        }
        Err(why) => match app.mailbox_encryption.opening.take() {
            Some(path) => {
                app.mailbox_encryption.step = Some(Step::Unlock { path, typed: Zeroizing::new(String::new()), shown: false, why: said(&why) })
            }
            None => {
                let mut lines: Vec<String> = why.lines().map(said).collect();
                // (Its file says whether it was: only what is so is said.)
                if let Some(Step::Converting { on, .. }) = was
                    && app
                        .mailbox_encryption
                        .of
                        .as_ref()
                        .is_some_and(|(path, _)| matches!(mailcraft_engine::store::sealed_id(path), Ok(id) if id.is_some() != on))
                {
                    lines.insert(0, tl!("The mailbox's encryption wasn't changed.").to_string());
                }
                app.mailbox_encryption.step = Some(Step::Said(lines));
            }
        },
    }
}

/// The name of `file`, without where it is.
fn name_of(file: &std::path::Path) -> String {
    file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn converted(app: &mut MailApp, done: &Converted, on: bool) {
    let said = if on { tl!("The mailbox is encrypted on this computer now.") } else { tl!("The mailbox is no longer encrypted on this computer.") };
    // (What it is now, its file says at the next start.)
    let mut lines = vec![if done.replaced { crate::mailbox_encryption::said(mailcraft_engine::store::convert::REPLACED) } else { said.to_string() }];
    if done.missing > 0 {
        lines.push(tln!(
            done.missing,
            "{n} body, attachment or header was missing or damaged already, and still is.",
            "{n} bodies, attachments or headers were missing or damaged already, and still are."
        ));
    }
    if !done.aside.is_empty() {
        lines.push(
            tl!("These copies, kept when the mailbox file was damaged or changed, stay encrypted, and so does the folder with what they hold. Keep the recovery key for as long as you keep them:")
                .to_string(),
        );
        lines.extend(done.aside.iter().map(|p| name_of(p)));
    }
    if !done.moved.is_empty() {
        lines.push(crate::mailbox_encryption::said(mailcraft_engine::store::convert::MOVED));
        // (In full: another folder's files have the same names.)
        lines.extend(done.moved.iter().map(|p| p.display().to_string()));
    }
    // (Copies made when it couldn't be saved in its place stay on purpose.)
    let unsaved = |p: &std::path::PathBuf| {
        let path = app.mailbox_encryption.of.as_ref().map(|(path, _)| path);
        path.zip(p.parent()).is_some_and(|(path, dir)| mailcraft_engine::store::convert::unsaved_in(dir, path).contains(p))
    };
    let (unsaved, left): (Vec<_>, Vec<_>) = done.left.iter().cloned().partition(unsaved);
    if !unsaved.is_empty() {
        lines.push(
            tl!("These files and folders beside it aren't encrypted, and may hold your mail. Remove them yourself once you don't need them:")
                .to_string(),
        );
        lines.extend(unsaved.iter().map(|p| name_of(p)));
    }
    if left.is_empty() {
        if done.missing == 0 && done.aside.is_empty() && done.moved.is_empty() && !done.replaced && unsaved.is_empty() {
            app.status(said);
            return;
        }
    } else {
        lines.push(if on {
            tl!("These are still there: they couldn't be removed, hold something that couldn't be read or isn't MailCraft's, or may belong to another mailbox. They may hold mail that isn't encrypted. Remove them yourself once you don't need them:").to_string()
        } else {
            tl!("These are still there, because they couldn't be removed or hold something that couldn't be read or isn't MailCraft's. Remove them yourself once you don't need them:").to_string()
        });
        lines.extend(left.iter().map(|p| name_of(p)));
    }
    app.mailbox_encryption.step = Some(Step::Said(lines));
}

/// What a page's buttons asked for.
enum Pressed {
    Close,
    Next,
    Copy,
    MoveAside,
}

/// Another mailbox is open than the one the question is about: it is called off, the key made for it
/// let go of, and the owner told. (Not while the host is asked something: once it has answered.)
fn call_off_if_moved(app: &mut MailApp) {
    let asks = matches!(
        app.mailbox_encryption.step,
        Some(
            Step::TurnOn { .. }
                | Step::Show(_)
                | Step::TypeBack { .. }
                | Step::TurnOff
                | Step::Left { .. }
                | Step::Missing { .. }
                | Step::ShowAgain(_)
        )
    );
    let same = app
        .mailbox_encryption
        .of
        .as_ref()
        .is_some_and(|(path, opening)| *opening == app.session.openings() && app.session.path.as_deref() == Some(path.as_path()));
    if asks && !same {
        close(app);
        app.mailbox_encryption.step = Some(Step::Said(vec![
            tl!("Another mailbox was opened meanwhile, so nothing was changed. Start again for the mailbox you want.").to_string(),
        ]));
    }
}

/// The question, over everything while the mailbox is being converted.
pub(crate) fn show(app: &mut MailApp, ctx: &egui::Context) {
    call_off_if_moved(app);
    let Some(mut step) = app.mailbox_encryption.step.take() else { return };
    let t = Tokens::get(ctx);
    let watch = app.secret_watch();
    let id = egui::Id::unique("mailbox_encryption");
    crate::dialogs::scrim(ctx, &t, egui::LayerId::new(egui::Order::Middle, egui::Id::unique("mailbox_encryption_scrim")));
    let title = match &step {
        Step::Unlock { .. } => tl!("Open an Encrypted Mailbox"),
        Step::Show(_) | Step::TypeBack { .. } | Step::ShowAgain(_) => tl!("Recovery Key"),
        _ => tl!("Mailbox Encryption"),
    };
    let mut pressed = None;
    crate::dialogs::window_in(ctx, id, false, title, WIDTH, |ui| {
        // (All of a page can be reached in a window that is small, or zoomed.)
        let tallest = (ctx.content_rect().height() - 150.0).max(60.0);
        egui::ScrollArea::vertical().max_height(tallest).auto_shrink([false, true]).show(ui, |ui| pressed = page(ui, &t, &mut step, watch));
    });
    let layer = egui::LayerId::new(egui::Order::Middle, id);
    ctx.memory_mut(|m| m.set_modal_layer(layer));
    ctx.move_to_top(layer);
    if pressed.is_none()
        && !matches!(step, Step::Asking | Step::Looking | Step::Clearing | Step::Converting { .. })
        && crate::keys::escape(ctx, layer)
    {
        pressed = Some(Pressed::Close);
    }
    // The owner's press only: nothing the control channel injected goes on, or closes, any of this.
    let pressed = pressed.filter(|_| by_owner(app));
    app.mailbox_encryption.step = Some(step);
    match pressed {
        Some(Pressed::Close) => close(app),
        Some(Pressed::Next) => next(app),
        Some(Pressed::MoveAside) => clear_left(app, false),
        Some(Pressed::Copy) => {
            let text = match &app.mailbox_encryption.step {
                Some(Step::Show(prepared)) => prepared.recovery(),
                Some(Step::ShowAgain(text)) => text.clone(),
                _ => return,
            };
            ctx.copy_text(text.to_string());
            app.status(tl!("The recovery key is on the clipboard: paste it into your password manager, then copy something else."));
        }
        None => {}
    }
}

fn close(app: &mut MailApp) {
    match app.mailbox_encryption.step.take() {
        // The key was made for nothing: the store lets go of it.
        Some(Step::Show(prepared) | Step::TypeBack { prepared, .. } | Step::Missing { prepared: Some(prepared), .. }) => {
            if let Some(host) = &app.services.mailbox_keys {
                drop(host(Job::Forget { prepared }));
            }
        }
        step @ Some(Step::Asking | Step::Looking | Step::Clearing | Step::Converting { .. }) => app.mailbox_encryption.step = step,
        _ => {}
    }
}

/// Remove what a change of the encryption of the mailbox asked about left, or move it aside.
fn clear_left(app: &mut MailApp, remove: bool) {
    if let Some((path, _)) = app.mailbox_encryption.of.clone() {
        ask(app, Job::Left { path, remove }, Step::Clearing);
    }
}

fn next(app: &mut MailApp) {
    // (The mailbox asked about, which is the one open: `call_off_if_moved` came first.)
    let path = app.mailbox_encryption.of.as_ref().map(|(path, _)| path.clone());
    match (app.mailbox_encryption.step.take(), path) {
        (Some(Step::TurnOn { copies, .. }), Some(path)) => ask(app, Job::Prepare { path, copies }, Step::Asking),
        (Some(Step::Left { .. }), Some(_)) => clear_left(app, true),
        (Some(Step::Show(prepared)), _) => app.mailbox_encryption.step = Some(Step::TypeBack { prepared, typed: String::new(), wrong: false }),
        (Some(Step::TypeBack { prepared, typed, .. }), Some(path)) => {
            if prepared.has_group(prepared.asked_group(), &typed) {
                let progress = Arc::new(ConvertProgress::default());
                convert(app, Job::TurnOn { path, prepared, without: Lost::default(), progress: progress.clone() }, progress, true);
            } else {
                app.mailbox_encryption.step = Some(Step::TypeBack { prepared, typed, wrong: true });
            }
        }
        (Some(Step::TurnOff), Some(path)) => {
            let progress = Arc::new(ConvertProgress::default());
            convert(app, Job::TurnOff { path, without: Lost::default(), progress: progress.clone() }, progress, false);
        }
        (Some(Step::Missing { lost, gone: false, prepared }), _) => app.mailbox_encryption.step = Some(Step::Missing { lost, gone: true, prepared }),
        (Some(Step::Missing { lost, prepared, .. }), Some(path)) => {
            let progress = Arc::new(ConvertProgress::default());
            let on = prepared.is_some();
            let job = match prepared {
                Some(prepared) => Job::TurnOn { path, prepared, without: lost, progress: progress.clone() },
                None => Job::TurnOff { path, without: lost, progress: progress.clone() },
            };
            convert(app, job, progress, on);
        }
        (Some(Step::Unlock { path, typed, .. }), _) => {
            app.mailbox_encryption.opening = Some(path.clone());
            ask(app, Job::Unlock { path, typed }, Step::Asking);
        }
        (Some(Step::PlainHere(path)), _) => {
            accept_plain(&path);
            let _ = app.run("file.open", json!({"path": path.to_string_lossy()}));
        }
        (step, _) => app.mailbox_encryption.step = step,
    }
}

fn page(ui: &mut Ui, t: &Tokens, step: &mut Step, watch: crate::secret_field::Watch) -> Option<Pressed> {
    let mut pressed = None;
    let dim = |ui: &mut Ui, text: String| {
        ui.label(egui::RichText::new(text).color(t.text_dim));
    };
    match step {
        Step::Asking => {
            ui.horizontal(|ui| {
                crate::software::spinner(ui, ui.spacing().interact_size.y, None);
                ui.label(tl!("Asking the system's credential store…"));
            });
        }
        Step::TurnOn { copies, leaning, unsure } => {
            ui.label(tl!(
                "The mail, attachments, calendars and contacts MailCraft keeps on this computer are encrypted, with a key kept in the system's credential store. Whoever gets at the disk or a copy of the files can't read them without it."
            ));
            ui.label(tl!(
                "You get a recovery key to write down. If the credential store loses the key and you have no recovery key, nobody can open the mailbox again: only mail that is still on a server comes back."
            ));
            dim(ui, tl!("It doesn't protect the mailbox while you are signed in to this computer. Messages you export or save, attachments you open and MailCraft's settings aren't encrypted. An older MailCraft can't open the mailbox. Search builds its index anew at each start.").to_string());
            dim(
                ui,
                tl!("The files in the clear are removed afterwards. A solid-state drive, a snapshot or a backup may still hold what was in them.")
                    .to_string(),
            );
            if !copies.is_empty() {
                ui.label(
                    egui::RichText::new(tln!(
                        copies.len(),
                        "This file (an older copy of the mailbox, or the report of an import) isn't encrypted, and is deleted too. Move it elsewhere first to keep it:",
                        "These files (older copies of the mailbox and reports of imports) aren't encrypted, and are deleted too. Move them elsewhere first to keep them:"
                    ))
                    .color(t.red),
                );
                named(ui, copies);
                if copies.iter().any(|copy| copy.extension().is_some_and(|end| end == "blobs" || end == "dav")) {
                    ui.label(
                        egui::RichText::new(tl!(
                            "The text and attachments of a copy are in the folders named after it: move them together with its file."
                        ))
                        .color(t.red),
                    );
                }
            }
            if !leaning.is_empty() {
                ui.label(
                    egui::RichText::new(tl!(
                        "Of these, the following keep their messages' text and attachments in the mailbox's own folder: moved elsewhere alone, they lose them. To keep them whole, copy the whole folder the mailbox is in to another place first:"
                    ))
                    .color(t.red),
                );
                named(ui, leaning);
            }
            if !unsure.is_empty() {
                ui.label(tl!(
                    "These reports of imports don't say which mailbox they belong to, and there is another one in the folder. They stay as they are, not encrypted, and name messages and folders:"
                ));
                named(ui, unsure);
            }
            pressed = buttons(ui, tl!("Continue"), true, true);
        }
        Step::Show(prepared) => {
            ui.label(tl!("Write this key down, or keep it in a password manager, somewhere other than this computer. It opens the mailbox when the system's credential store can't."));
            pressed = key_shown(ui, t, &prepared.recovery(), watch).then_some(Pressed::Copy);
            pressed = buttons(ui, tl!("I have kept it"), true, true).or(pressed);
        }
        Step::TypeBack { prepared, typed, wrong } => {
            ui.label(fmt(
                tl!("Type group {n} of the recovery key, from where you kept it, to show that you have it."),
                &[("n", &prepared.asked_group().to_string())],
            ));
            let field = ui
                .horizontal(|ui| {
                    let label = ui.label(tl!("Group of the recovery key"));
                    ui.add(TextEdit::singleline(typed).password(watch.captured).char_limit(16).desired_width(120.0).font(egui::TextStyle::Monospace))
                        .labelled_by(label.id)
                })
                .inner;
            if *wrong {
                ui.label(egui::RichText::new(tl!("That isn't it. Look at the key you kept; Cancel starts over with another key.")).color(t.red));
            }
            let enter = field.lost_focus() && crate::keys::enter(ui.ctx(), ui.layer_id());
            pressed = buttons(ui, tl!("Encrypt"), !typed.trim().is_empty(), true).or(enter.then_some(Pressed::Next));
        }
        Step::TurnOff => {
            ui.label(tl!(
                "The mailbox is written to this computer's disk in the clear again: whoever gets at the disk or a copy of the files can read it."
            ));
            pressed = buttons(ui, tl!("Stop Encrypting"), true, true);
        }
        Step::Left { files, fit } => {
            ui.label(tl!("A change of this mailbox's encryption left these files and folders beside it:"));
            named(ui, files);
            ui.label(tl!("The mailbox's encryption can't be changed while they are there."));
            ui.label(tl!(
                "If another computer shares this folder, let it finish and let the folder be brought up to date first. If you put a file back from a backup, or aren't sure, move them aside: they are renamed where they are, and nothing is lost."
            ));
            if *fit {
                ui.label(tl!("If you remove them, what only they hold is gone for good."));
            } else {
                ui.label(tl!(
                    "They don't fit the mailbox file there is now, or didn't once, and may hold the only copy of some mail, so they can only be moved aside."
                ));
            }
            ui.add_space(6.0);
            button_row(ui, |ui| {
                if primary_button(ui, tl!("Move Them Aside"), true).clicked() {
                    pressed = Some(Pressed::MoveAside);
                }
                if *fit && plain_button(ui, tl!("Remove Them")).clicked() {
                    pressed = Some(Pressed::Next);
                }
                if plain_button(ui, tl!("Cancel")).clicked() {
                    pressed = Some(Pressed::Close);
                }
            });
        }
        Step::Looking | Step::Clearing => {
            ui.horizontal(|ui| {
                crate::software::spinner(ui, ui.spacing().interact_size.y, None);
                ui.label(tl!("Seeing to the files beside the mailbox…"));
            });
        }
        Step::Converting { progress, on } => {
            crate::software::repaint_after(ui.ctx(), std::time::Duration::from_millis(100));
            ui.label(if *on { tl!("Encrypting the mailbox…") } else { tl!("Writing the mailbox in the clear…") });
            let (done, total) = progress.get();
            let share = if total == 0 { 0.0 } else { (done as f64 / total as f64) as f32 };
            ui.add(egui::ProgressBar::new(share).desired_height(6.0));
            dim(ui, tl!("Everything is written again and read back before the mailbox is switched to it. If the computer stops meanwhile, the mailbox stays whole.").to_string());
        }
        Step::Missing { gone: false, .. } => {
            ui.label(tl!(
                "A whole part of the mailbox's content isn't here: its folder, or a file that holds the headers of many messages. Most often a disk or share isn't connected, or the folder is still being copied. Nothing was changed yet."
            ));
            ui.label(tl!("Cancel, bring it back and try again. Only if you know that it is gone for good, go on: you are asked once more."));
            pressed = buttons(ui, tl!("It Is Gone for Good"), true, true);
        }
        Step::Missing { lost, .. } => {
            ui.label(tln!(
                lost.count(),
                "{n} body, attachment or header of your mail is missing from this computer or damaged. Nothing was changed yet.",
                "{n} bodies, attachments or headers of your mail are missing from this computer or damaged. Nothing was changed yet."
            ));
            ui.label(tl!(
                "If they may still come back (from a backup, a cloud drive or another disk), cancel, bring them back and try again. If you go on, everything else is converted, and what is damaged stays where it is."
            ));
            pressed = buttons(ui, tl!("Go On Without Them"), true, true);
        }
        Step::ShowAgain(text) => {
            ui.label(tl!("This key opens the mailbox when the system's credential store can't. Keep it somewhere other than this computer."));
            pressed = key_shown(ui, t, text, watch).then_some(Pressed::Copy);
            pressed = buttons(ui, tl!("Close"), true, false).map(|_| Pressed::Close).or(pressed);
        }
        Step::Unlock { path, typed, shown, why } => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(fmt(
                tl!("{name} is encrypted, and this computer's credential store doesn't have its key. Type its recovery key to open it."),
                &[("name", &name)],
            ));
            let field = typed_key(ui, typed, shown, watch);
            if !why.is_empty() {
                ui.label(egui::RichText::new(why.as_str()).color(t.red));
            }
            let enter = field.lost_focus() && crate::keys::enter(ui.ctx(), ui.layer_id());
            pressed = buttons(ui, tl!("Open"), !typed.trim().is_empty(), true).or(enter.then_some(Pressed::Next));
        }
        Step::PlainHere(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(egui::RichText::new(name).font(semibold(14.0)));
            ui.label(tl!(PLAIN_WHY));
            ui.label(tl!(PLAIN_THEN));
            pressed = buttons(ui, tl!("Use It without Encryption"), true, true);
        }
        Step::Said(lines) => {
            for line in lines.iter().take(100) {
                ui.label(line);
            }
            pressed = buttons(ui, tl!("Close"), true, false).map(|_| Pressed::Close);
        }
    }
    pressed
}

/// What a file in the clear in an encrypted mailbox's place may be; and what going on with it means.
pub(crate) const PLAIN_WHY: &str = tl_later!(
    "The mailbox kept here was encrypted, but the mailbox file isn't, or is gone. Its encryption may not have finished changing when the computer stopped or the folder was copied, a cloud drive may not have brought the file here yet, or someone may have replaced it."
);
pub(crate) const PLAIN_THEN: &str = tl_later!(
    "If you use what is there now, the mail MailCraft keeps here from now on isn't encrypted. Encrypted content beside it is left where it is."
);

/// A recovery key's field: a password's, with the eye.
pub(crate) fn typed_key(ui: &mut Ui, typed: &mut Zeroizing<String>, shown: &mut bool, watch: crate::secret_field::Watch) -> egui::Response {
    let label = ui.label(tl!("Recovery key"));
    let field = crate::secret_field::field(ui, typed, shown, watch, Margin::symmetric(6, 4), |e| {
        e.char_limit(MAX_TYPED).id(egui::Id::unique("recovery_key"))
    });
    field.labelled_by(label.id)
}

fn named(ui: &mut Ui, files: &[PathBuf]) {
    // (Every one: what is agreed to is what is shown. The page scrolls.)
    for file in files {
        ui.label(name_of(file));
    }
}

fn buttons(ui: &mut Ui, next: &str, can: bool, cancel: bool) -> Option<Pressed> {
    let mut pressed = None;
    ui.add_space(6.0);
    button_row(ui, |ui| {
        if primary_button(ui, next, can).clicked() {
            pressed = Some(Pressed::Next);
        }
        if cancel && plain_button(ui, tl!("Cancel")).clicked() {
            pressed = Some(Pressed::Close);
        }
    });
    pressed
}

/// The recovery key drawn, four groups a line, each with its number; whether Copy was pressed.
fn key_shown(ui: &mut Ui, t: &Tokens, key: &str, watch: crate::secret_field::Watch) -> bool {
    const A_LINE: usize = 4;
    const LINE: f32 = 26.0;
    let groups: Vec<&str> = key.split('-').collect();
    let lines = groups.len().div_ceil(A_LINE);
    let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), lines as f32 * LINE + 16.0), egui::Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tl!("The recovery key is shown here. Copy puts it on the clipboard.")));
    ui.painter().rect_filled(r, 4.0, t.canvas);
    let wide = r.width() / A_LINE as f32;
    for (n, group) in groups.iter().enumerate() {
        let (column, line) = (n % A_LINE, n / A_LINE);
        let at = egui::pos2(r.min.x + column as f32 * wide + 10.0, r.min.y + 8.0 + (line as f32 + 0.5) * LINE);
        let number = egui::FontId::proportional(10.5);
        ui.painter().text(at, egui::Align2::LEFT_CENTER, format!("{}", n + 1), number, t.text_dim);
        let shown = if watch.captured { "••••" } else { group };
        ui.painter().text(at + egui::vec2(20.0, 0.0), egui::Align2::LEFT_CENTER, shown, egui::FontId::monospace(16.0), t.text);
    }
    plain_button(ui, tl!("Copy")).clicked()
}

/// File › Info: whether the mailbox is encrypted, and what may be done about it.
pub(crate) fn section(app: &mut MailApp, ui: &mut Ui, t: &Tokens) {
    let Some(path) = app.session.path.clone().filter(|_| app.services.mailbox_keys.is_some() && app.autosave) else { return };
    let opening = app.session.openings();
    // (Asked once a mailbox, not each frame: the file may be on a slow disk.)
    let known = match &app.mailbox_encryption.known {
        Some((of, when, known)) if *of == path && *when == opening && known.until.is_none_or(|until| crate::now_ms() < until) => known.clone(),
        _ => {
            let said = app.session.run("file.encryption", &json!({})).unwrap_or_default();
            let is = |k: &str| said.get(k).and_then(Value::as_bool) == Some(true);
            let list = |k: &str| -> Vec<String> {
                let listed = said.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                listed.iter().filter_map(Value::as_str).map(str::to_string).collect()
            };
            let mut known = Known {
                encrypted: is("encrypted"),
                left_alone: is("leftAlone"),
                left: list("left"),
                in_the_clear: list("inTheClear"),
                aside: list("aside"),
                until: None,
            };
            // (And those kept in MailCraft's own folder.)
            if let Some(own) = app.services.data_folder.as_ref().filter(|_| known.encrypted) {
                let kept = mailcraft_engine::store::convert::unsaved_in(&own.path, &path).into_iter().map(|p| p.display().to_string());
                let more: Vec<String> = kept.filter(|p| !known.in_the_clear.contains(p)).collect();
                known.in_the_clear.extend(more);
            }
            // (What the change left is said once, by itself.)
            known.in_the_clear.retain(|file| !known.left.contains(file));
            known.until = (!known.left.is_empty() || !known.in_the_clear.is_empty() || !known.aside.is_empty()).then(|| crate::now_ms() + 15_000.0);
            app.mailbox_encryption.known = Some((path, opening, known.clone()));
            known
        }
    };
    ui.add_space(10.0);
    ui.label(egui::RichText::new(tl!("Encryption")).font(semibold(14.0)).color(t.accent_text));
    let said = if known.encrypted {
        tl!("The mailbox is encrypted on this computer. Its key is in the system's credential store.")
    } else {
        tl!("The mailbox isn't encrypted on this computer: whoever can read its files can read your mail.")
    };
    ui.label(egui::RichText::new(said).color(t.text_dim));
    const SHOWN: usize = 12;
    let listed = |ui: &mut Ui, files: &[String]| {
        for file in files.iter().take(SHOWN) {
            ui.label(file);
        }
        let more = files.len().saturating_sub(SHOWN);
        if more > 0 {
            ui.label(tln!(more, "and {n} more", "and {n} more"));
        }
    };
    if !known.left.is_empty() {
        let why = if known.left_alone {
            tl!(
                "Files from a change of its encryption are still beside it, and don't fit the mailbox file there is now: the file may have been replaced, or changed on another computer. They may hold the only copy of some mail:"
            )
        } else if known.encrypted {
            tl!("Files from a change of its encryption are still beside it, and may hold mail that isn't encrypted:")
        } else {
            tl!("Files from a change of its encryption are still beside it:")
        };
        ui.label(egui::RichText::new(why).color(t.red));
        listed(ui, &known.left);
        if ui.button(tl!("Remove or Move Them Aside…")).clicked() {
            let _ = app.run("ui.encryptionLeftovers", json!({}));
        }
    }
    if !known.in_the_clear.is_empty() {
        ui.label(
            egui::RichText::new(tl!(
                "These files and folders beside it aren't encrypted, and may hold your mail. Remove them yourself once you don't need them:"
            ))
            .color(t.red),
        );
        listed(ui, &known.in_the_clear);
    }
    if !known.aside.is_empty() {
        ui.label(tl!(
            "These folders of the mailbox were moved aside. If mail is missing its text or attachments, close MailCraft and give the folder its old name again, without “.aside-” and what follows it. Delete them yourself once nothing is missing:"
        ));
        listed(ui, &known.aside);
        // (Its content folders alone: the other form's fit another mailbox file.)
        let name = if known.encrypted { ".sealed.aside-" } else { ".blobs.aside-" };
        if known.aside.iter().any(|folder| folder.contains(name)) {
            let which = tl!(
                "Its text and attachments are in a folder with “{name}” in its name. If there are several, try one at a time, the highest number at the end first. If there is a folder with the old name already, rename that one first, and give both their names back if the mail is still missing."
            );
            ui.label(crate::i18n::fmt(which, &[("name", name)]));
        }
    }
    ui.horizontal_wrapped(|ui| {
        if known.encrypted {
            if ui.button(tl!("Show Recovery Key…")).clicked() {
                let _ = app.run("ui.showRecoveryKey", json!({}));
            }
            if ui.button(tl!("Stop Encrypting This Mailbox…")).clicked() {
                let _ = app.run("ui.decryptMailbox", json!({}));
            }
        } else if ui.button(tl!("Encrypt This Mailbox…")).clicked() {
            let _ = app.run("ui.encryptMailbox", json!({}));
        }
    });
}

#[cfg(test)]
#[path = "mailbox_encryption_tests.rs"]
mod tests;
