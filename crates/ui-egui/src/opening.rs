// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Opening a mailbox (#519).
//!
//! **At launch** the window comes up at once and the host reads the mailbox on a thread of its
//! own ([`Opening`]). Until it has arrived the window is an [`MailApp::opening`]: it shows the
//! opening screen (our logo, how many bytes are read of how many, then "Getting ready…") once
//! opening has taken longer than a moment, and nothing else. It can be moved, resized and closed,
//! and that is all:
//! - every command is refused, and every request of the control channel (agents, the MCP bridge)
//!   is answered [`STILL_OPENING`], but `app.status`, which says how far it has got;
//! - files and links handed to the window (a second start, Finder, the command line) wait, and
//!   are opened once the mailbox is;
//! - nothing starts: no Send/Receive, no Inbox pass, no word index, no pictures;
//! - closing it writes nothing (no mailbox, no settings): nothing has changed.
//!
//! A mailbox that couldn't be read, or was damaged or repaired, says so on the same screen with a
//! Continue button ([`Trouble`]); after it the window carries on as it always did with such a
//! mailbox. The host then builds the window as it would have with the mailbox in hand ([`Build`]).
//!
//! **Later** (File › Open, a mailbox file dropped or handed over), the host reads the other file
//! in the background ([`crate::Services::read_ahead`]) while the mailbox that is open stays in
//! use; the status bar says how far it has got, with Cancel (`ui.cancelOpen`). Once it is read,
//! `file.open` runs as it always did (what is unsaved is written first) and takes what was read.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

use egui::{Rect, Ui, pos2, vec2};
use mailcraft_engine::io::OpenProgress;
use mailcraft_engine::{BodyRead, Missing};
use mailcraft_model::Mailbox;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::theme::{Tokens, regular, semibold};
use crate::{MailApp, i18n};

/// What every command and control request is answered while the mailbox opens.
pub const STILL_OPENING: &str = "the mailbox is still opening";

/// What opening (or saving to) a mailbox file that another MailCraft window has open is refused
/// with (#517).
pub const OPEN_ELSEWHERE: &str = "that mailbox is open in another MailCraft window; close it there first";

/// How long opening may take before the opening screen shows (a quick open never shows it).
pub const SHOW_AFTER_MS: f64 = 300.0;

/// How many files and links handed over while opening are kept to open after it.
const MAX_QUEUED: usize = 64;

/// Why the owner is told something about the mailbox before the window carries on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The file couldn't be read (the reason, in the engine's words): the window starts with an
    /// empty mailbox that keeps nothing, so the file stays as it is.
    Unreadable(String),
    /// The browser: the mailbox kept in its storage couldn't be read (why): the window starts
    /// without it, and nothing is written there until the owner chooses to replace it
    /// (`ui.replaceStoredMailbox`); it can be downloaded as it was (`ui.downloadStoredMailbox`).
    StoredUnreadable {
        why: String,
        /// Its text is at hand to download (not when the storage itself couldn't be read).
        original: bool,
    },
    /// The mailbox is encrypted and its key isn't here (why): nothing is read or written, and the
    /// owner may type its recovery key.
    Locked(String),
    /// This file is in the clear, or gone, where an encrypted mailbox was: nothing is read, written or
    /// begun until the owner says that it is to be used so.
    PlainHere(PathBuf),
    /// Its name is a link, or in a folder that is one, that leads here, where nothing is: nothing is begun.
    LeadsNowhere(PathBuf),
    /// Reading it stopped before it was done (the reading thread ended unexpectedly): as
    /// unreadable.
    Stopped,
    /// Part of the file was damaged and left out.
    Damaged,
    /// So many things in it didn't fit together and were put right.
    Repaired(usize),
}

/// The mailbox the window starts with, as the host read it.
pub struct Arrival {
    pub mailbox: Mailbox,
    /// The file it is kept in (none: nowhere, or it couldn't be read, so nothing is written).
    pub path: Option<PathBuf>,
    /// Bodies and attachments that couldn't be read back from the content folder.
    pub unavailable: usize,
    /// Messages among them with a part surely gone, asked of their server again whole (#3100).
    pub again: usize,
    /// The content folder's files left on disk are still to be looked for: those missing aren't
    /// in `unavailable` yet (`mailcraft_engine::store::check_parts`, which the host runs once the
    /// window shows, [`MailApp::check_parts_later`]).
    pub unchecked: bool,
    /// Part of the mailbox file itself was damaged and left out.
    pub damaged: bool,
    /// What the owner is told first, if anything.
    pub trouble: Option<Trouble>,
    /// It was kept (the browser's storage) while the window held it back until the owner
    /// confirmed its servers ([`crate::Services::persist`]): the window is held back again.
    pub unconfirmed: bool,
}

impl Arrival {
    /// A mailbox read without trouble (or one that isn't kept anywhere, `path` none).
    pub fn opened(mailbox: Mailbox, path: Option<PathBuf>) -> Arrival {
        Arrival { mailbox, path, unavailable: 0, again: 0, unchecked: false, damaged: false, trouble: None, unconfirmed: false }
    }

    /// The file couldn't be read (`trouble` says why): an empty mailbox, kept nowhere.
    pub fn unreadable(trouble: Trouble) -> Arrival {
        Arrival {
            mailbox: Mailbox::with_local_account("", ""),
            path: None,
            unavailable: 0,
            again: 0,
            unchecked: false,
            damaged: false,
            trouble: Some(trouble),
            unconfirmed: false,
        }
    }
}

/// How the host makes the window once its mailbox is there: what it would have done at launch
/// with the mailbox in hand.
pub type Build = Box<dyn FnOnce(Arrival) -> MailApp>;

/// How the host reads the mailbox again with the recovery key the owner typed (`None`: with what
/// the credential store has now, which may have been unlocked since).
pub type Unlock = Box<dyn Fn(Option<Zeroizing<String>>) -> Receiver<Arrival>>;

/// A window waiting for the mailbox it starts with ([`MailApp::opening`]).
pub struct Opening {
    rx: Receiver<Arrival>,
    progress: Arc<OpenProgress>,
    build: Option<Build>,
    /// When the window first waited ([`crate::now_ms`]).
    since: Option<f64>,
    /// The mailbox, while the owner is told what was wrong with it.
    held: Option<Arrival>,
    /// Files and links handed to the window meanwhile.
    queued: Vec<String>,
    /// Where the page stands with the browser's storage now (the host's
    /// [`crate::Services::stored_state`]), for what the screen offers.
    stored_state: Option<Box<dyn Fn() -> StoredState>>,
    unlock: Option<Unlock>,
    /// The recovery key as it is being typed, and whether its eye is open.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    typed: (Zeroizing<String>, bool),
}

impl Opening {
    /// Wait for the mailbox the host reads and sends through `rx`, counting what it reads in
    /// `progress`; `build` makes the window once it has arrived.
    pub fn new(rx: Receiver<Arrival>, progress: Arc<OpenProgress>, build: Build) -> Opening {
        Opening {
            rx,
            progress,
            build: Some(build),
            since: None,
            held: None,
            queued: Vec::new(),
            stored_state: None,
            unlock: None,
            typed: Default::default(),
        }
    }

    /// How an encrypted mailbox whose key isn't here is opened with its recovery key.
    pub fn with_unlock(mut self, unlock: Unlock) -> Opening {
        self.unlock = Some(unlock);
        self
    }

    /// Where the page stands with the browser's storage, asked each time the screen is drawn.
    pub fn with_stored_state(mut self, state: impl Fn() -> StoredState + 'static) -> Opening {
        self.stored_state = Some(Box::new(state));
        self
    }

    /// What `app.status` says while the window waits.
    fn status(&self) -> Value {
        let stage = if self.held.is_some() {
            "problem"
        } else if self.progress.reading_done() {
            "gettingReady"
        } else {
            "reading"
        };
        json!({"mailbox": "opening", "stage": stage, "read": self.progress.read(), "total": self.progress.total()})
    }
}

impl MailApp {
    /// A window whose mailbox is still being read ([`Opening`]), in the owner's interface
    /// settings (`prefs`: the theme, the language and the size of the interface are there from
    /// the first frame) and the system's language (`system_locale`).
    pub fn opening(opening: Opening, prefs: Option<crate::UiState>, system_locale: Option<String>) -> MailApp {
        let mut app = MailApp::new(mailcraft_engine::Session::new(Mailbox::with_local_account("", "")), crate::Services::default());
        app.services.system_locale = system_locale;
        if let Some(prefs) = prefs {
            app.apply_prefs(prefs);
        }
        // Nothing of the window waiting is ever written.
        app.autosave = false;
        app.session.driver.set_auto_sync(false);
        app.opening = Some(opening);
        app
    }

    /// The window is still waiting for its mailbox.
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }
}

/// Once a frame while the window waits: answer the control channel, and take the mailbox when it
/// has arrived.
pub(crate) fn logic(app: &mut MailApp, ctx: &egui::Context) {
    if app.ctx.is_none() {
        app.ctx = Some(ctx.clone());
    }
    answer_control(app);
    let Some(o) = app.opening.as_mut() else { return };
    o.since.get_or_insert_with(crate::now_ms);
    if o.held.is_none() {
        match o.rx.try_recv() {
            Ok(arrival) if arrival.trouble.is_some() => o.held = Some(arrival),
            Ok(arrival) => return arrive(app, arrival),
            Err(TryRecvError::Empty) => {}
            // The host's thread ended without a word.
            Err(TryRecvError::Disconnected) => o.held = Some(Arrival::unreadable(Trouble::Stopped)),
        }
    }
    if o.held.is_none() {
        // The bytes read move on, and the screen comes after a moment.
        crate::software::repaint_after(ctx, Duration::from_millis(100));
    }
}

/// What the window takes up once it shows its mailbox, so that the first frames come first
/// (#519): the content files found missing ([`MailApp::check_parts_later`]), the bodies left on
/// disk ([`MailApp::take_bodies_later`]), and
/// the word index ([`MailApp::index_words_later`]).
#[derive(Default)]
pub(crate) struct Later {
    /// The content files to come that are missing, the bodies and attachments already known to
    /// be, and which opening of the session it is about ([`mailcraft_engine::Session::openings`]).
    parts: Option<(Receiver<Missing>, Said, u64)>,
    /// The bodies the opening left for later, read in batches, and which opening they are of.
    bodies: Option<(Receiver<Vec<BodyRead>>, u64)>,
    /// Frames still to be drawn before the word index starts.
    words_in: Option<u32>,
}

/// How many bodies and attachments the opening found missing, how many messages it asked of their
/// server again for them (#3100), and whether the count is to be said (not when the mailbox file
/// itself was damaged: that is said instead).
type Said = (usize, usize, bool);

/// Frames the window draws with its mailbox before the word index starts.
pub const WORDS_AFTER_FRAMES: u32 = 5;

/// Batches of bodies taken in a frame, at most: the window goes on drawing meanwhile.
pub const BODY_BATCHES_A_FRAME: usize = 4;

impl MailApp {
    /// Say how many bodies and attachments are missing from the mailbox's content folder once
    /// the host's look for them (`rx`) is over, `known` of them having been found while opening,
    /// and how many messages are downloaded again for them, `again` of them asked for while
    /// opening (only when `say`); the bodies among them read as unavailable from then on
    /// ([`mailcraft_engine::Session::mark_unavailable`]). About the mailbox open now: one that
    /// takes its place before then hears nothing of it.
    pub fn check_parts_later(&mut self, rx: Receiver<Missing>, known: usize, again: usize, say: bool) {
        self.later.parts = Some((rx, (known, again, say), self.session.openings()));
    }

    /// Take in the bodies the opening left on disk as the host reads them (`rx`, in batches),
    /// a few batches a frame ([`mailcraft_engine::Session::take_bodies`]). About the mailbox open
    /// now, as [`MailApp::check_parts_later`].
    pub fn take_bodies_later(&mut self, rx: Receiver<Vec<BodyRead>>) {
        self.later.bodies = Some((rx, self.session.openings()));
    }

    /// Start the word index of the mailbox's file ([`mailcraft_engine::Session::index_words`])
    /// once the window has drawn its first frames with the mailbox.
    pub fn index_words_later(&mut self) {
        self.session.index_words = false;
        self.later.words_in = Some(WORDS_AFTER_FRAMES);
    }
}

/// What the owner is told of the `missing` bodies and attachments of the mailbox just opened, and
/// of the `again` messages downloaded again from their server for them (#3100).
pub fn missing_content_notice(missing: usize, again: usize) -> String {
    let mut said = crate::tln!(
        missing,
        "{n} body or attachment is missing from the mailbox's content folder, or damaged.",
        "{n} bodies or attachments are missing from the mailbox's content folder, or damaged."
    );
    if again > 0 {
        said.push(' ');
        said.push_str(&crate::tln!(
            again,
            "{n} message is downloaded again from its server.",
            "{n} messages are downloaded again from their server."
        ));
    }
    said
}

/// Once a frame with the mailbox shown: take up what was left for after the first frames.
pub(crate) fn after(app: &mut MailApp, ctx: &egui::Context) {
    if let Some(frames) = app.later.words_in.as_mut() {
        if *frames == 0 {
            app.later.words_in = None;
            app.session.index_words = true;
        } else {
            *frames -= 1;
        }
        // (A window with nothing to do draws no more frames by itself.)
        ctx.request_repaint();
    }
    let opening = app.session.openings();
    // Another mailbox took the place of the one these are about: they are dropped unread.
    if app.later.parts.as_ref().is_some_and(|(_, _, of)| *of != opening) {
        app.later.parts = None;
    }
    if app.later.bodies.as_ref().is_some_and(|(_, of)| *of != opening) {
        app.later.bodies = None;
    }
    // What is missing first: a body found missing is never taken in after it.
    if let Some((rx, (known, asked, say), _)) = &app.later.parts {
        let (asked, say) = (*asked, *say);
        let found = match rx.try_recv() {
            Ok(missing) => Some(missing),
            Err(TryRecvError::Empty) => None,
            // The look stopped without a word: what was known is said.
            Err(TryRecvError::Disconnected) => Some(Missing::default()),
        };
        if let Some(found) = found {
            let missing = known.saturating_add(found.count);
            app.later.parts = None;
            app.session.mark_unavailable(&found.refs);
            // Those surely gone come again from a server that has their message (#3100), with
            // those the opening asked for already.
            let again = asked.saturating_add(app.session.ask_for_lost_content(&found.gone));
            if say && missing > 0 {
                app.status(missing_content_notice(missing, again));
            }
        }
    }
    // Bodies only once what is missing is known.
    if app.later.parts.is_none()
        && let Some((rx, _)) = &app.later.bodies
    {
        let mut batches = Vec::new();
        let mut done = false;
        while batches.len() < BODY_BATCHES_A_FRAME {
            match rx.try_recv() {
                Ok(batch) => batches.push(batch),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    done = true;
                    break;
                }
            }
        }
        if done {
            app.later.bodies = None;
        } else if batches.len() == BODY_BATCHES_A_FRAME {
            // More may be waiting.
            ctx.request_repaint();
        }
        for batch in batches {
            app.session.take_bodies(batch);
        }
        // Every body an opening left for later is in: mail of IMAP accounts kept with U+FFFD in
        // its text alone is looked at now (#650).
        if done && mailcraft_engine::cmd::imap_again::mark_unreadable(&mut app.session.mailbox) > 0 {
            app.session.mailbox_changed();
        }
    }
}

/// Every request of the control channel while the window waits: `app.status` says how far it
/// has got, anything else that the mailbox is still opening.
fn answer_control(app: &mut MailApp) {
    let Some(rx) = app.control_rx.take() else { return };
    while let Ok(req) = rx.try_recv() {
        if !req.ticket().take() {
            continue;
        }
        let answer = match (req.method.as_str(), &app.opening) {
            ("app.status", Some(o)) => json!({"ok": true, "result": o.status()}),
            _ => json!({"ok": false, "error": STILL_OPENING}),
        };
        let _ = req.reply.send(answer);
    }
    app.control_rx = Some(rx);
}

/// A file or link handed to the window while it waits: kept to open after.
pub(crate) fn queue(app: &mut MailApp, path: &str) -> bool {
    let Some(o) = app.opening.as_mut() else { return false };
    if o.queued.len() < MAX_QUEUED {
        o.queued.push(path.to_string());
    } else {
        log::warn!("more than {MAX_QUEUED} files were handed over while the mailbox opened; the rest are left");
    }
    true
}

/// The owner pressed Continue after reading what was wrong with the mailbox.
pub(crate) fn go_on(app: &mut MailApp) {
    let Some(arrival) = app.opening.as_mut().and_then(|o| o.held.take()) else { return };
    arrive(app, arrival);
}

/// The mailbox is here: the host makes the window, which takes over what the waiting one had
/// (the control channel, where the window is, the look already in force), and the files handed
/// over meanwhile are opened.
fn arrive(app: &mut MailApp, arrival: Arrival) {
    let Some(mut o) = app.opening.take() else { return };
    let Some(build) = o.build.take() else { return };
    let unconfirmed = arrival.unconfirmed;
    let mut next = build(arrival);
    // Before its first frame: nothing of it reaches a server until its servers are confirmed.
    if unconfirmed {
        next.hold_kept_unconfirmed();
    }
    if next.control_rx.is_none() {
        next.control_rx = app.control_rx.take();
    }
    next.ui.window = app.ui.window.or(next.ui.window);
    next.ctx = app.ctx.take();
    next.styled = app.styled;
    next.fonts_frames = app.fonts_frames;
    next.applied_theme = app.applied_theme;
    // What the styles had before animations were stopped while the mailbox was read (#1183): the
    // window that takes over gives it back when they play again.
    next.motion = std::mem::take(&mut app.motion);
    *app = next;
    for what in o.queued {
        app.open_from_system(&what);
    }
}

/// The window while it waits: the canvas, then, after a moment, the opening screen.
pub(crate) fn show(app: &mut MailApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let mut pressed = None;
    let watch = app.secret_watch();
    #[cfg(not(target_arch = "wasm32"))]
    let owner = crate::mailbox_encryption::by_owner(app);
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(t.canvas)).show(ui, |ui| {
        let Some(o) = &mut app.opening else { return };
        let waited = crate::now_ms() - o.since.unwrap_or_else(crate::now_ms);
        if o.held.is_none() && waited < SHOW_AFTER_MS {
            return;
        }
        let area = ui.max_rect();
        let width = 440.0f32.min(area.width() - 32.0).max(160.0);
        let top = area.center().y - 150.0;
        let column =
            Rect::from_min_max(pos2(area.center().x - width / 2.0, top.max(area.min.y + 16.0)), pos2(area.center().x + width / 2.0, area.max.y));
        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
            ui.vertical_centered(|ui| {
                let (mark_rect, _) = ui.allocate_exact_size(vec2(72.0, 72.0), egui::Sense::hover());
                if let Some(logo) = logo(ui.ctx()) {
                    egui::Image::new(&logo).fit_to_exact_size(mark_rect.size()).paint_at(ui, mark_rect);
                }
                ui.add_space(22.0);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(Trouble::Locked(why)) = o.held.as_ref().and_then(|a| a.trouble.clone())
                    && o.unlock.is_some()
                {
                    // (All of it can be reached in a window that is small, or zoomed.)
                    let chosen = egui::ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .show(ui, |ui| ui.vertical_centered(|ui| locked(ui, &t, &why, &mut o.typed, watch)).inner)
                        .inner;
                    match chosen {
                        Some(Locked::GoOn) => pressed = Some(None),
                        // (Read again on the host's thread, from the start.)
                        Some(with) => {
                            let typed = std::mem::take(&mut o.typed).0;
                            if let Some(unlock) = &o.unlock {
                                o.rx = unlock(matches!(with, Locked::Typed).then_some(typed));
                                o.held = None;
                                o.since = Some(crate::now_ms());
                            }
                        }
                        None => {}
                    }
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(Trouble::PlainHere(path)) = o.held.as_ref().and_then(|a| a.trouble.clone())
                    && o.unlock.is_some()
                {
                    let chosen = egui::ScrollArea::vertical()
                        .auto_shrink([false, true])
                        .show(ui, |ui| ui.vertical_centered(|ui| plain_here(ui, &t)).inner)
                        .inner;
                    match chosen {
                        Some(PlainHere::GoOn) => pressed = Some(None),
                        // (To keep mail in the clear is the owner's own click, as turning it off is.)
                        Some(PlainHere::Use) if !owner => {}
                        Some(with) => {
                            if matches!(with, PlainHere::Use) {
                                mailcraft_engine::store::convert::accept_plain(&path);
                            }
                            if let Some(unlock) = &o.unlock {
                                o.rx = unlock(None);
                                o.held = None;
                                o.since = Some(crate::now_ms());
                            }
                        }
                        None => {}
                    }
                    return;
                }
                #[cfg(target_arch = "wasm32")]
                let _ = watch;
                match &o.held {
                    Some(arrival) => {
                        // (Asked now: the lock can come after the page opened.)
                        let replaceable = o.stored_state.as_ref().is_none_or(|state| matches!(state(), StoredState::Held | StoredState::Behind));
                        pressed = problem(ui, &t, arrival.trouble.as_ref(), replaceable);
                    }
                    None => progress(ui, &t, &o.progress),
                }
            });
        });
    });
    if let Some(then) = pressed {
        go_on(app);
        if let Some(id) = then
            && let Err(e) = app.run(id, json!({}))
        {
            app.status(e);
        }
    }
}

/// How far opening has got: the bytes read of the file's, then "Getting ready…".
fn progress(ui: &mut Ui, t: &Tokens, progress: &OpenProgress) {
    let total = progress.total();
    if total == 0 {
        // Where reading can't say how far it has got (the browser's storage).
        ui.label(egui::RichText::new(tl!("Opening…")).font(semibold(18.0)).color(t.text));
        return;
    }
    ui.label(egui::RichText::new(tl!("Opening your mailbox…")).font(semibold(18.0)).color(t.text));
    ui.add_space(16.0);
    let read = progress.read().min(total);
    let fraction = (read as f64 / total as f64) as f32;
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width().min(320.0), 6.0), egui::Sense::hover());
    ui.painter().rect_filled(bar, 3.0, t.track);
    if fraction > 0.0 {
        let filled = Rect::from_min_max(bar.min, pos2(bar.min.x + (bar.width() * fraction).max(6.0), bar.max.y));
        ui.painter().rect_filled(filled, 3.0, t.accent);
    }
    ui.add_space(10.0);
    let said = if progress.reading_done() {
        tl!("Getting ready…").to_string()
    } else {
        i18n::fmt(tl!("{read} of {total} MB"), &[("read", &megabytes(read, total)), ("total", &megabytes(total, total))])
    };
    ui.label(egui::RichText::new(said).font(regular(13.0)).color(t.text_dim));
}

/// `bytes` in megabytes, as precisely as `total` needs: a small file in tenths.
pub(crate) fn megabytes(bytes: u64, total: u64) -> String {
    let mb = bytes as f64 / 1_000_000.0;
    if total < 10_000_000 { format!("{mb:.1}") } else { format!("{}", mb.round() as u64) }
}

/// What was wrong with the mailbox, and Continue: `Some` once a button was pressed, with the
/// command to run once the window has its mailbox, if any.
/// `replaceable`: this tab may replace the stored mailbox now.
fn problem(ui: &mut Ui, t: &Tokens, trouble: Option<&Trouble>, replaceable: bool) -> Option<Option<&'static str>> {
    let (heading, why, then) = match trouble {
        Some(Trouble::StoredUnreadable { why, .. }) => (
            tl!("The mailbox kept in this browser couldn't be opened"),
            tl!(why).to_string(),
            tl!(
                "It is left as it is: nothing is kept in this browser until you choose to replace it. Download it to keep a copy, and keep your work as a file with Open & Export."
            ),
        ),
        Some(Trouble::Unreadable(why)) => (
            tl!("Your mailbox couldn't be opened"),
            // (The log has the whole path, `launch.rs`.)
            crate::file_names::names_only(tl!(why)),
            tl!("MailCraft starts with an empty mailbox and leaves the file as it is."),
        ),
        Some(Trouble::Locked(why)) => {
            (tl!("Your mailbox is encrypted"), tl!(why).to_string(), tl!("MailCraft starts with an empty mailbox and leaves the file as it is."))
        }
        Some(Trouble::PlainHere(_)) => (
            tl!("Your encrypted mailbox's file isn't here"),
            tl!("An encrypted mailbox was kept here, and the file in its place isn't encrypted, or is gone.").to_string(),
            tl!("MailCraft starts with an empty mailbox and leaves the file as it is."),
        ),
        Some(Trouble::LeadsNowhere(to)) => (
            tl!("Your mailbox couldn't be opened"),
            i18n::fmt(
                tl!(
                    "Its name is a link to {place}, and nothing is there. If your mailbox was there, put the folder or file back. To begin a new mailbox, remove the link."
                ),
                &[("place", &to.display().to_string())],
            ),
            tl!("MailCraft starts with an empty mailbox and leaves the file as it is."),
        ),
        Some(Trouble::Stopped) | None => (
            tl!("Your mailbox couldn't be opened"),
            tl!("MailCraft stopped reading it before it was done.").to_string(),
            tl!("MailCraft starts with an empty mailbox and leaves the file as it is."),
        ),
        Some(Trouble::Damaged) => {
            (tl!("Part of your mailbox is damaged"), crate::damaged_mailbox_notice(), tl!("Everything else in it opens as usual."))
        }
        Some(Trouble::Repaired(n)) => (
            tl!("Your mailbox was repaired"),
            tln!(*n, "{n} thing in it didn't fit with the rest and was put right.", "{n} things in it didn't fit with the rest and were put right."),
            tl!("Everything else in it opens as usual."),
        ),
    };
    ui.label(egui::RichText::new(heading).font(semibold(18.0)).color(t.text));
    ui.add_space(12.0);
    ui.label(egui::RichText::new(why).font(regular(13.0)).color(t.text));
    ui.add_space(8.0);
    ui.label(egui::RichText::new(then).font(regular(13.0)).color(t.text_dim));
    ui.add_space(20.0);
    if crate::widgets::primary_button(ui, tl!("Continue"), true).clicked() {
        return Some(None);
    }
    // (Not for a storage that couldn't be read: nothing is known of what it holds.)
    if let Some(Trouble::StoredUnreadable { original: true, .. }) = trouble {
        ui.add_space(8.0);
        if crate::widgets::plain_button(ui, tl!("Download It")).clicked() {
            return Some(Some("ui.downloadStoredMailbox"));
        }
        // (Asks first, the download its first step: `crate::dialogs::confirmation`. Not while
        // another tab keeps the mailbox: the line above the status bar offers it once it can.)
        if replaceable {
            ui.add_space(4.0);
            if crate::widgets::plain_button(ui, tl!("Start Over and Replace It")).clicked() {
                return Some(Some("ui.replaceStoredMailbox"));
            }
        }
    }
    None
}

/// What the owner does about an encrypted mailbox whose key isn't here.
#[cfg(not(target_arch = "wasm32"))]
enum Locked {
    /// Open it with the recovery key typed.
    Typed,
    /// Ask the credential store again.
    Again,
    /// Start without it.
    GoOn,
}

/// The opening screen of an encrypted mailbox whose key isn't here.
#[cfg(not(target_arch = "wasm32"))]
fn locked(ui: &mut Ui, t: &Tokens, why: &str, typed: &mut (Zeroizing<String>, bool), watch: crate::secret_field::Watch) -> Option<Locked> {
    ui.label(egui::RichText::new(tl!("Your mailbox is encrypted")).font(semibold(18.0)).color(t.text));
    ui.add_space(12.0);
    ui.label(egui::RichText::new(tl!(why)).font(regular(13.0)).color(t.text));
    ui.add_space(12.0);
    let field = crate::mailbox_encryption::typed_key(ui, &mut typed.0, &mut typed.1, watch);
    let enter = field.lost_focus() && crate::keys::enter(ui.ctx(), ui.layer_id());
    let can = !typed.0.trim().is_empty();
    ui.add_space(12.0);
    let mut chosen = None;
    if crate::widgets::primary_button(ui, tl!("Open with the Recovery Key"), can).clicked() || (enter && can) {
        chosen = Some(Locked::Typed);
    }
    ui.add_space(8.0);
    if crate::widgets::plain_button(ui, tl!("Ask the Credential Store Again")).clicked() {
        chosen = Some(Locked::Again);
    }
    ui.add_space(20.0);
    ui.label(
        egui::RichText::new(tl!("Without it MailCraft starts with an empty mailbox that is kept nowhere, and leaves the encrypted one as it is."))
            .font(regular(13.0))
            .color(t.text_dim),
    );
    ui.add_space(8.0);
    if crate::widgets::plain_button(ui, tl!("Continue Without It")).clicked() {
        chosen = Some(Locked::GoOn);
    }
    chosen
}

/// What the owner does about a file in the clear where an encrypted mailbox was.
#[cfg(not(target_arch = "wasm32"))]
enum PlainHere {
    Again,
    Use,
    GoOn,
}

/// The opening screen of one.
#[cfg(not(target_arch = "wasm32"))]
fn plain_here(ui: &mut Ui, t: &Tokens) -> Option<PlainHere> {
    ui.label(egui::RichText::new(tl!("Your encrypted mailbox's file isn't here")).font(semibold(18.0)).color(t.text));
    ui.add_space(12.0);
    ui.label(egui::RichText::new(tl!(crate::mailbox_encryption::PLAIN_WHY)).font(regular(13.0)).color(t.text));
    ui.add_space(8.0);
    ui.label(egui::RichText::new(tl!(crate::mailbox_encryption::PLAIN_THEN)).font(regular(13.0)).color(t.text_dim));
    ui.add_space(20.0);
    let mut chosen = None;
    if crate::widgets::primary_button(ui, tl!("Look Again"), true).clicked() {
        chosen = Some(PlainHere::Again);
    }
    ui.add_space(8.0);
    if crate::widgets::plain_button(ui, tl!("Use It without Encryption")).clicked() {
        chosen = Some(PlainHere::Use);
    }
    ui.add_space(20.0);
    ui.label(
        egui::RichText::new(tl!("Without it MailCraft starts with an empty mailbox that is kept nowhere, and leaves the encrypted one as it is."))
            .font(regular(13.0))
            .color(t.text_dim),
    );
    ui.add_space(8.0);
    if crate::widgets::plain_button(ui, tl!("Continue Without It")).clicked() {
        chosen = Some(PlainHere::GoOn);
    }
    chosen
}

/// Where the window stands with the mailbox kept in the browser's storage
/// ([`crate::Services::stored_state`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredState {
    /// Saved there as it changes (or, for a look around, kept nowhere: autosave is off).
    Kept,
    /// What is stored there couldn't be taken as a mailbox, and is left as it is.
    Held,
    /// The storage itself couldn't be read: nothing is written there, or replaced, until it can.
    Unreadable,
    /// Another tab saved there since this one opened it.
    Behind,
    /// Another tab keeps the mailbox stored there: nothing is written or replaced from here until
    /// it lets go of it.
    Elsewhere,
    /// The browser hasn't said yet whether another tab keeps it: nothing is written or replaced
    /// from here until it does.
    Waiting,
}

/// Where the window stands with the browser's storage; `None` where it keeps nothing there.
pub(crate) fn stored_state(app: &MailApp) -> Option<StoredState> {
    app.services.stored_state.as_ref().map(|state| state())
}

/// Why nothing is saved in `state`, for the status bar and File › Info (`None`: it is).
pub fn unkept_text(state: StoredState) -> Option<String> {
    match state {
        StoredState::Kept => None,
        StoredState::Held => Some(stored_held_text()),
        StoredState::Unreadable => Some(tl!("Not kept in this browser: the page couldn't read its storage, so nothing is written there. Reload the page to try again, and keep your work as a file with Open & Export.").to_string()),
        StoredState::Behind => Some(stored_overtaken_text()),
        StoredState::Waiting => Some(tl!("Not kept in this browser yet: checking whether another MailCraft tab keeps the mailbox stored here. Nothing is saved until that is known; if it takes long, keep your work as a file with Open & Export.").to_string()),
        StoredState::Elsewhere => Some(tl!("Not kept in this browser: another MailCraft tab keeps the mailbox stored here. Close that tab: this one then keeps it (or says if it changed meanwhile). Until then, keep your work as a file with Open & Export.").to_string()),
    }
}

/// What is stored in the browser now, read afresh (`Ok(None)`: nothing).
fn stored_now(app: &MailApp) -> Result<Option<Vec<u8>>, String> {
    match &app.services.stored_text {
        Some(read) => read(),
        None => Ok(None),
    }
}

/// Whether anything is stored in the browser now, without reading it.
fn stored_present(app: &MailApp) -> bool {
    app.services.stored_present.as_ref().is_some_and(|present| present())
}

fn nothing_kept_here_text() -> String {
    tl!("Nothing is kept in this browser's storage here").to_string()
}

fn nothing_to_download_text() -> String {
    tl!("There is no stored mailbox to download").to_string()
}

/// Why Replace the Stored Mailbox can't be chosen now (`None`: it can).
pub(crate) fn replace_refused(app: &MailApp) -> Option<String> {
    let state = stored_state(app).filter(|_| app.services.replace_stored.is_some());
    match state {
        None => Some(nothing_kept_here_text()),
        Some(StoredState::Kept) => Some(nothing_to_replace_text()),
        Some(state @ (StoredState::Unreadable | StoredState::Elsewhere | StoredState::Waiting)) => Some(replace_refused_text(state)),
        Some(StoredState::Held | StoredState::Behind) => None,
    }
}

/// Why Download the Stored Mailbox can't be chosen now (`None`: it can).
pub(crate) fn download_refused(app: &MailApp) -> Option<String> {
    match stored_state(app).filter(|_| app.services.download.is_some()) {
        Some(StoredState::Unreadable) => Some(storage_unreadable_text()),
        Some(StoredState::Held | StoredState::Behind | StoredState::Elsewhere | StoredState::Waiting) if stored_present(app) => None,
        _ => Some(nothing_to_download_text()),
    }
}

/// Why the window's own command `id` can't be chosen now, when it says more than that.
pub(crate) fn refused_why(app: &MailApp, id: &str) -> Option<String> {
    match id {
        "ui.replaceStoredMailbox" => replace_refused(app),
        "ui.downloadStoredMailbox" => download_refused(app),
        _ => None,
    }
}

/// Whether the copy downloaded last is what is stored now (one taken before another tab saved,
/// or before a question that was cancelled, is asked for again).
fn copy_current(app: &MailApp) -> bool {
    app.stored_copy.as_deref().is_some_and(|copy| stored_now(app).ok().flatten().as_deref() == Some(copy))
}

/// With something stored, nothing is written over it without a copy: the first step downloads
/// it, and the second, a question of its own once it is downloaded, replaces it. With nothing
/// stored there is nothing to copy (and the replace still checks nothing was stored since).
fn copy_first(app: &MailApp, ask: &mut crate::dialogs::Question, download: Value) {
    if copy_current(app) {
        ask.text = format!(
            "{} {}",
            ask.text,
            tl!(
                "A copy of it is downloaded. Replace it once you have the copy; if it changes before then (mail arriving in this window, or another tab saving, counts), nothing is replaced and a fresh copy is asked for."
            )
        );
        ask.action = tl!("I Have the Copy: Replace It").to_string();
    } else if stored_present(app) {
        ask.text = format!("{} {}", ask.text, tl!("Download it first to keep a copy of it as it is."));
        ask.action = tl!("Download a Copy First").to_string();
        ask.with = download;
    }
}

/// What Replace the Stored Mailbox asks first: it can't be taken back. What it would write over
/// is offered as a download first, when there is something to download.
pub(crate) fn replace_question(app: &MailApp) -> Option<crate::dialogs::Question> {
    if replace_refused(app).is_some() {
        // (The command says why.)
        return None;
    }
    let what = match stored_state(app) {
        Some(StoredState::Behind) => tl!("What is stored in this browser now, which isn't the mailbox in this window, is lost."),
        _ => tl!("What couldn't be read is lost."),
    };
    let mut ask = crate::dialogs::Question::new(
        tl!("Replace the Stored Mailbox"),
        format!("{} {what}", tl!("The mailbox kept in this browser is replaced by the one in this window, for good.")),
        tl!("Replace It"),
        Value::Null,
    );
    copy_first(app, &mut ask, json!({"download": true, "confirmed": true}));
    // Bound to the mailbox in the window now: one opened while the question is up (a file read in
    // the background) is never what the answer writes ([`replace_stored`]).
    let opening = json!(app.session.openings());
    match ask.with.as_object_mut() {
        Some(with) => {
            with.insert("opening".into(), opening);
        }
        None => ask.with = json!({"confirmed": true, "opening": opening}),
    }
    Some(ask)
}

/// Whether `id` (File › New, File › Open with a file chosen or dropped) puts another mailbox where
/// the one kept in the browser is, which the next save writes over: the copy is offered first.
/// Also while another tab keeps it, or before the browser has said, and with autosave off: the
/// other mailbox could be saved there later (the browser shell also marks the window behind
/// unless the copy was taken, [`crate::Services::stored_swapped`]).
pub(crate) fn replaces_kept(app: &MailApp, id: &str, params: &Value) -> bool {
    let choosing = id == "file.open" && params.get("path").is_none_or(Value::is_null) && params.get("data").is_none_or(Value::is_null);
    mailcraft_engine::cmd::compose::REPLACING.contains(&id)
        && !choosing
        && app.services.replace_stored.is_some()
        && matches!(stored_state(app), Some(StoredState::Kept | StoredState::Elsewhere | StoredState::Waiting))
        && stored_present(app)
}

/// What File › New and File › Open ask in the browser before the mailbox kept there is written
/// over ([`replaces_kept`]).
pub(crate) fn replace_kept_question(app: &MailApp) -> crate::dialogs::Question {
    let text = match stored_state(app) {
        Some(StoredState::Elsewhere | StoredState::Waiting) => tl!(
            "Another MailCraft tab keeps the mailbox stored in this browser, or that isn't known yet: the other mailbox isn't saved here. Once this tab may, only Replace the Stored Mailbox writes it over the stored one, for good."
        ),
        _ => tl!("The mailbox kept in this browser is replaced by the other one as soon as it is saved, for good."),
    };
    let mut ask = crate::dialogs::Question::new(tl!("Replace the Stored Mailbox"), text.to_string(), tl!("Replace It"), Value::Null);
    copy_first(app, &mut ask, json!({"downloadStored": true}));
    // Another tab keeps it, or that isn't known yet: the yes only opens the other mailbox here.
    if matches!(stored_state(app), Some(StoredState::Elsewhere | StoredState::Waiting)) && copy_current(app) {
        ask.text = format!(
            "{} {}",
            text,
            tl!(
                "A copy of it is downloaded. The other mailbox opens in this window; the stored one stays as it is until you choose Replace the Stored Mailbox."
            )
        );
        ask.action = tl!("I Have the Copy: Open It").to_string();
    }
    ask
}

/// File › New or File › Open's first step in the browser: the mailbox kept there downloaded,
/// and the question asked again with its second step.
pub(crate) fn copy_before_replacing(app: &mut MailApp, id: &str, mut params: Value) -> Result<Value, String> {
    // What changed a moment ago is in the copy: the save that waits is made first.
    flush_pending(app)?;
    remember_copy(app)?;
    if let Some(map) = params.as_object_mut() {
        map.remove("downloadStored");
    }
    let ask = replace_kept_question(app);
    app.ask_in(Some(crate::dialogs::Dialog::Confirm { command: id.to_string(), params, ask: Box::new(ask) }), "confirm")
}

/// The answer to File › New or File › Open's second step: what is stored must still be the copy.
/// `Some`: it is, the copy (the keeper checks again that it is what it last kept).
pub(crate) fn copy_still_stored(app: &mut MailApp, id: &str, params: &Value) -> Result<Option<Vec<u8>>, String> {
    if !replaces_kept(app, id, params) {
        return Ok(None);
    }
    let Some(copy) = app.stored_copy.take() else { return Err(copy_needed_text()) };
    // Changes made since the copy are saved first: if that changes what is stored, the copy
    // doesn't hold them, and a fresh one is asked for.
    flush_pending(app)?;
    if stored_now(app)?.as_deref() != Some(copy.as_slice()) {
        return Err(stored_changed_text());
    }
    Ok(Some(copy))
}

/// The open mailbox written with `write` where the browser keeps it, and whether it is held back at
/// the next start ([`MailApp::kept_held_back`]). Every write there is through here.
pub(crate) fn write_kept(app: &MailApp, write: impl Fn(&[u8], bool) -> Result<(), String>) -> Result<(), String> {
    mailcraft_engine::io::write_mailbox(&app.session.mailbox).and_then(|bytes| write(&bytes, app.kept_held_back()))
}

/// After File › New or File › Open put another mailbox in the window: the browser shell is told
/// the copy that was taken (`copy`), and with it (autosave on) the other mailbox is saved at
/// once, so a reload opens it, through the keeper and its compare.
pub(crate) fn after_swap(app: &mut MailApp, copy: Option<Vec<u8>>) {
    // The other mailbox is judged before it is saved, so one from a file is stored as held back.
    app.drop_secrets_if_replaced();
    let Some(swapped) = &app.services.stored_swapped else { return };
    swapped(copy.as_deref());
    if copy.is_none() || !app.autosave || stored_state(app) != Some(StoredState::Kept) {
        return;
    }
    let Some(persist) = &app.services.persist else { return };
    let rev = app.session.rev();
    match write_kept(app, persist) {
        Ok(()) => app.saved_rev = rev,
        Err(e) => app.status(crate::i18n::fmt(tl!("Couldn't save the mailbox: {error}"), &[("error", &e)])),
    }
}

/// After Confirm Servers: the mailbox kept in the browser's storage is saved again at once, no
/// longer held back, when this tab keeps it as usual. Otherwise, and when the storage refuses,
/// what is stored is held back again at the next start.
pub(crate) fn after_confirm(app: &mut MailApp) {
    if !app.autosave || stored_state(app) != Some(StoredState::Kept) {
        return;
    }
    let Some(persist) = &app.services.persist else { return };
    let rev = app.session.rev();
    match write_kept(app, persist) {
        Ok(()) => app.saved_rev = rev,
        Err(e) => app.status(crate::i18n::fmt(tl!("Couldn't save the mailbox: {error}"), &[("error", &e)])),
    }
}

/// The save autosave would make in a moment, made now (`Ok` when there is none to make).
fn flush_pending(app: &mut MailApp) -> Result<(), String> {
    let rev = app.session.rev();
    let keeps = stored_state(app).is_none_or(|state| state == StoredState::Kept);
    let Some(persist) = app.services.persist.as_ref().filter(|_| keeps && app.autosave && rev != app.saved_rev) else { return Ok(()) };
    write_kept(app, persist)?;
    app.saved_rev = rev;
    Ok(())
}

/// The file name a download of the mailbox kept in the browser is given.
const STORED_NAME: &str = "stored-mailbox.mailcraft";

/// `ui.replaceStoredMailbox`: the mailbox open now, written over the one kept in the browser's
/// storage ([`crate::Services::replace_stored`]) while the window is held or behind; from then on
/// it is saved there as it changes. `download`: the first step, what is stored downloaded (and
/// the question asked again, with the second step, when the owner chose it); a replace after a
/// download writes only over what was downloaded.
pub(crate) fn replace_stored(app: &mut MailApp, params: &Value) -> Result<Value, String> {
    if let Some(why) = replace_refused(app) {
        return Err(why);
    }
    // The question was about another mailbox than the one in the window now: nothing is written.
    if let Some(asked) = params.get("opening")
        && asked.as_u64() != Some(app.session.openings())
    {
        app.stored_copy = None;
        return Err(tl!("Nothing was replaced: another mailbox opened in this window since you were asked. Ask again.").to_string());
    }
    if params.get("download").and_then(Value::as_bool) == Some(true) {
        remember_copy(app)?;
        return Ok(json!({"downloaded": true}));
    }
    // Something stored is never written over without its copy (the keeper checks it again).
    if app.stored_copy.is_some() && !copy_current(app) {
        // Taken before what is stored changed: never written over with it.
        app.stored_copy = None;
        return Err(stored_changed_text());
    }
    let copy = app.stored_copy.take();
    if copy.is_none() && stored_present(app) {
        return Err(copy_needed_text());
    }
    let Some(replace) = &app.services.replace_stored else {
        return Err(nothing_kept_here_text());
    };
    let rev = app.session.rev();
    write_kept(app, |bytes, held_back| replace(bytes, copy.as_deref(), held_back))?;
    app.saved_rev = rev;
    app.unkept_said = None;
    app.status(tl!("The mailbox kept in this browser is now this one."));
    Ok(json!({"replaced": true}))
}

/// Replace the Stored Mailbox's first step, pressed by the owner ([`MailApp::run`]): the copy
/// downloaded, then the second question. (A script's `execute` only downloads.)
pub(crate) fn download_then_ask(app: &mut MailApp, params: Value) -> Result<Value, String> {
    let r = app.execute("ui.replaceStoredMailbox", params)?;
    if let Some(ask) = replace_question(app) {
        app.set_dialog(Some(crate::dialogs::Dialog::Confirm {
            command: "ui.replaceStoredMailbox".to_string(),
            params: json!({}),
            ask: Box::new(ask),
        }));
    }
    Ok(r)
}

/// What is stored now, downloaded, and remembered as the copy a replace may write over.
// lean: the copy is kept whole (as big as the stored mailbox) until the replace; a fingerprint
// would do if that ever weighs.
fn remember_copy(app: &mut MailApp) -> Result<(), String> {
    let bytes = stored_now(app)?;
    let (Some(bytes), Some(download)) = (bytes, &app.services.download) else {
        return Err(nothing_to_download_text());
    };
    download(STORED_NAME, &bytes)?;
    app.stored_copy = Some(bytes);
    Ok(())
}

/// `ui.downloadStoredMailbox`: what is kept in the browser's storage now, as it is, while the
/// window is held or behind ([`crate::Services::stored_text`]).
pub(crate) fn download_stored(app: &mut MailApp) -> Result<Value, String> {
    if let Some(why) = download_refused(app) {
        return Err(why);
    }
    remember_copy(app)?;
    Ok(json!({"downloaded": true}))
}

/// The line above the status bar while the browser's storage won't take the mailbox: why, and
/// what the owner can do.
pub(crate) fn stored_bar(app: &mut MailApp, ui: &mut Ui) {
    let Some(said) = stored_state(app).and_then(unkept_text) else { return };
    let mut buttons = Vec::new();
    if app.enabled("ui.downloadStoredMailbox") {
        buttons.push(("storedDownload", tl!("Download It"), false));
    }
    if app.enabled("ui.replaceStoredMailbox") {
        buttons.push(("storedReplace", tl!("Replace the Stored Mailbox"), false));
    }
    crate::updates::bar(app, ui, "stored_unkept", &said, &buttons, |app, key| {
        let id = if key == "storedDownload" { "ui.downloadStoredMailbox" } else { "ui.replaceStoredMailbox" };
        if let Err(e) = app.run(id, json!({})) {
            app.status(e);
        }
    });
}

/// Why the browser's storage wasn't written: what it holds couldn't be read (I1 of the browser
/// shell's `keep.rs`).
pub fn stored_held_text() -> String {
    tl!("Not kept in this browser: the mailbox stored here couldn't be read, and is left as it is until you choose Replace the Stored Mailbox (File › Info). Keep your work as a file with Open & Export.").to_string()
}

/// Why the browser's storage wasn't written: another tab saved there since (I2).
pub fn stored_overtaken_text() -> String {
    tl!("Not kept in this browser: the mailbox stored here isn't the one in this window (another MailCraft tab saved it, or another mailbox was opened here). Reload this page to see the stored one, keep this one as a file with Open & Export, or choose Replace the Stored Mailbox (File › Info).").to_string()
}

/// Why nothing was replaced (the browser shell's `keep.rs`).
pub fn replace_refused_text(state: StoredState) -> String {
    match state {
        StoredState::Unreadable => {
            tl!("Nothing is replaced: this browser didn't let the page read its storage. Reload the page to try again.").to_string()
        }
        StoredState::Waiting => {
            tl!("Nothing is replaced while the page checks whether another MailCraft tab keeps the mailbox stored here. Try again in a moment.")
                .to_string()
        }
        _ => tl!("Nothing is replaced while another MailCraft tab keeps the mailbox stored here. Close that tab first.").to_string(),
    }
}

/// A replace without a copy of what is stored (the browser shell's `keep.rs`).
pub fn copy_needed_text() -> String {
    tl!("Nothing was replaced: download the mailbox kept in this browser first, so that a copy of it is kept.").to_string()
}

/// A replace while the window keeps the mailbox as usual (the browser shell's `keep.rs`).
pub fn nothing_to_replace_text() -> String {
    tl!("There is nothing to replace: this window's changes are kept in this browser as they come.").to_string()
}

/// A replace after a download, when what is stored changed since.
pub fn stored_changed_text() -> String {
    tl!("The mailbox kept in this browser changed since it was downloaded, so nothing was replaced. Download it again first.").to_string()
}

/// Why the browser's storage couldn't be read when the page opened (the details are logged).
pub fn storage_unreadable_text() -> String {
    tl!("This browser didn't let the page read its storage.").to_string()
}

/// Why the browser's storage wasn't written: the page is a look around (`?sample`, `?empty`).
pub fn look_around_text() -> String {
    tl!("A sample or an empty mailbox opened by the page's address never replaces the one kept in this browser.").to_string()
}

/// MailCraft's logo, the app icon itself, as a texture made once and kept in the context.
/// `None` when the picture can't be read (the screen then shows no mark).
pub(crate) fn logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    /// The 256 px icon every build ships (`assets/app-icon`, attributed in `ATTRIBUTION.md`).
    const PNG: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/io.github.billsecond.mailcraft.png");
    let id = egui::Id::unique("mailcraft-opening-logo");
    if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(texture);
    }
    let rgba = image::load_from_memory_with_format(PNG, image::ImageFormat::Png).ok()?.into_rgba8();
    let size = [usize::try_from(rgba.width()).ok()?, usize::try_from(rgba.height()).ok()?];
    let texture = ctx.load_texture("mailcraft-logo", egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()), egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

// ---- a mailbox opened later, in the background ----

/// Another mailbox file being read while the one open stays in use (File › Open).
pub(crate) struct ReadAhead {
    path: PathBuf,
    /// Its file's name, for the status bar.
    name: String,
    progress: Arc<OpenProgress>,
    rx: Receiver<Result<(), String>>,
}

/// Whether `file.open` with `params`, asked for by the owner, reads the file in the background
/// first: a file on disk, other than the one open, where the host can read ahead.
pub(crate) fn reads_ahead(app: &MailApp, params: &Value) -> bool {
    if app.services.read_ahead.is_none() || app.swapping || app.running_after_save || params.get("data").is_some() {
        return false;
    }
    let Some(path) = params.get("path").and_then(Value::as_str) else { return false };
    // Never the mailbox open now, however its path is spelt.
    let path = std::path::Path::new(path);
    !app.session.path.as_deref().is_some_and(|open| mailcraft_engine::io::same_file(open, path))
}

/// The mailbox file `id` with `params` would open or write, when it isn't the one open, has its
/// lock taken for this window first (#517): `Some(why)` when another MailCraft has it open. The
/// lock of the one open is let go of by the host once the window no longer has it.
pub(crate) fn claim_refused(app: &MailApp, id: &str, params: &Value) -> Option<String> {
    let claim = app.services.claim_mailbox.as_ref()?;
    if !matches!(id, "file.open" | "file.save" | "file.saveAs") || params.get("data").is_some_and(|d| !d.is_null()) {
        return None;
    }
    let path = std::path::Path::new(params.get("path").and_then(Value::as_str)?);
    if app.session.path.as_deref().is_some_and(|open| mailcraft_engine::io::same_file(open, path)) {
        return None;
    }
    (!claim(path)).then(|| OPEN_ELSEWHERE.to_string())
}

/// Start reading the file `params` names in the background, in place of any other being read.
pub(crate) fn read_ahead(app: &mut MailApp, params: &Value) -> Result<Value, String> {
    let path = PathBuf::from(params.get("path").and_then(Value::as_str).unwrap_or_default());
    cancel_ahead(app);
    // An earlier one, read and waiting for the save before it opens, gives way to this one.
    if app.after_save.as_ref().is_some_and(|(id, _)| id == "file.open")
        && let Some((id, waited)) = app.after_save.take()
    {
        forget_unopened(&id, &waited);
        app.after_save_outcome = Some(json!({"command": id, "ok": false, "error": "file.open was asked for instead"}));
    }
    let Some(start) = &app.services.read_ahead else { return Err("this window can't open mailboxes in the background".into()) };
    let progress = Arc::new(OpenProgress::default());
    let rx = start(path.clone(), progress.clone());
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string_lossy().to_string());
    app.reading_ahead = Some(ReadAhead { path: path.clone(), name, progress, rx });
    Ok(json!({"pending": "opening", "path": path.to_string_lossy()}))
}

/// Give up the mailbox being read in the background, and what was read of it (`ui.cancelOpen`).
pub(crate) fn cancel_ahead(app: &mut MailApp) -> bool {
    let Some(ahead) = app.reading_ahead.take() else { return false };
    ahead.progress.cancel();
    #[cfg(not(target_arch = "wasm32"))]
    mailcraft_engine::store::forget_ahead(&ahead.path);
    true
}

/// A `file.open` that read its file ahead and then didn't run (the save it waited for failed, or
/// something else was asked for instead): what was read of it is let go of.
pub(crate) fn forget_unopened(id: &str, params: &Value) {
    #[cfg(not(target_arch = "wasm32"))]
    if id == "file.open"
        && let Some(path) = params.get("path").and_then(Value::as_str)
    {
        mailcraft_engine::store::forget_ahead(std::path::Path::new(path));
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (id, params);
}

/// Once a frame: the mailbox read in the background, once it is, takes the place of the one open
/// through `file.open`, which writes what is unsaved first, as it always did.
pub(crate) fn poll_ahead(app: &mut MailApp, ctx: &egui::Context) {
    let Some(ahead) = &app.reading_ahead else { return };
    let read = match ahead.rx.try_recv() {
        Err(TryRecvError::Empty) => {
            crate::software::repaint_after(ctx, Duration::from_millis(200));
            return;
        }
        Ok(read) => read,
        Err(TryRecvError::Disconnected) => Err(tl!("MailCraft stopped reading it before it was done.").to_string()),
    };
    let Some(ahead) = app.reading_ahead.take() else { return };
    match read {
        Ok(()) => {
            app.swapping = true;
            let r = app.run("file.open", json!({"path": ahead.path.to_string_lossy()}));
            app.swapping = false;
            // Not opened: what was read of it isn't kept for later.
            if r.is_err() {
                #[cfg(not(target_arch = "wasm32"))]
                mailcraft_engine::store::forget_ahead(&ahead.path);
            }
        }
        Err(e) => {
            // An encrypted one whose key isn't here: its recovery key is asked for.
            #[cfg(not(target_arch = "wasm32"))]
            if crate::mailbox_encryption::offer_unlock(app, &ahead.path) {
                return;
            }
            let said = i18n::fmt(tl!("Couldn't open {name}: {error}"), &[("name", &ahead.name), ("error", tl!(&e))]);
            app.status(said);
        }
    }
}

/// The status bar's word on the mailbox being read in the background: "Opening Archive.mailcraft…
/// 45%" and its bar, then without the share once it is all read. `None`: there is none.
pub(crate) fn ahead_label(app: &MailApp) -> Option<(String, f32)> {
    let ahead = app.reading_ahead.as_ref()?;
    let (read, total) = (ahead.progress.read(), ahead.progress.total());
    if total == 0 || ahead.progress.reading_done() {
        return Some((i18n::fmt(tl!("Opening {name}…"), &[("name", &ahead.name)]), 1.0));
    }
    let fraction = (read.min(total) as f64 / total as f64) as f32;
    let percent = ((fraction * 100.0).floor() as u32).min(100);
    Some((i18n::fmt(tl!("Opening {name}… {percent}%"), &[("name", &ahead.name), ("percent", &percent.to_string())]), fraction))
}

/// What `app.status` and `ui.inspect` say of the mailbox being read in the background.
pub(crate) fn ahead_inspect(app: &MailApp) -> Value {
    match &app.reading_ahead {
        // The file's name alone: where it is kept is nobody else's business.
        Some(a) => json!({"name": a.name, "read": a.progress.read(), "total": a.progress.total()}),
        None => Value::Null,
    }
}

#[cfg(test)]
#[path = "opening_tests.rs"]
mod opening_tests;
