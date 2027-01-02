// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Open & Export › Import a Folder of Mailboxes… (#420): the owner picks a folder, this
//! shows what is in it (the answer of `file.importFolderTree` with `dryRun`, so nothing has
//! changed yet), and Import runs the command. Names come from disk: they are shown as text, cut
//! to the column.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, Ui, vec2};
use mailcraft_engine::import_tree::{Parsed, Progress};
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::{button_row, buttons};
use crate::theme::Tokens;

pub const WIDTH: f32 = 500.0;
/// Most folders listed; the rest are counted.
const LISTED: usize = 200;

/// What the host is asked to do off the window's thread: walk `path`, read every mbox file in it
/// and parse the messages. `count_only` is the look before an import (nothing kept but counts and
/// Message-IDs). The window shows `progress` and cancels through it.
pub struct TreeJob {
    pub path: String,
    pub count_only: bool,
    /// What the mailbox allows: where content goes, and how many messages may come in.
    pub room: mailcraft_engine::import_tree::Room,
    pub progress: Arc<Progress>,
}

/// What the dialog is doing.
enum Phase {
    /// Looking into the folder (off the window's thread).
    Scanning(Receiver<Result<Parsed, String>>),
    /// What a dry run answered, or why it couldn't: waiting for Import.
    Preview(Result<Value, String>),
    /// Reading the files in full (off the window's thread); nothing is in the mailbox until it is done.
    Importing(Receiver<Result<Parsed, String>>),
    /// It came in, but not all of it: the command's answer, to be read.
    Done(Value),
}

pub struct ImportTree {
    path: String,
    phase: Phase,
    progress: Arc<Progress>,
    /// The mailbox this was opened over: another one opened since drops the result.
    opening: u64,
    /// Messages the look found, the whole of the import's progress bar.
    total: u64,
    /// Set when the mailbox was swapped or the work was cancelled: the dialog closes.
    dropped: bool,
}

impl Drop for ImportTree {
    /// A dialog that goes away (Cancel, Escape, the close button) stops what it started.
    fn drop(&mut self) {
        self.progress.cancel();
        if let Phase::Importing(rx) = std::mem::replace(&mut self.phase, Phase::Preview(Err(String::new()))) {
            let_go(rx);
        }
    }
}

impl ImportTree {
    /// Look into `path` (the folder the owner picked) without changing anything. The look runs
    /// on the host's thread when it has one; otherwise it is done here, at once.
    pub fn open(app: &mut MailApp, path: &str) -> ImportTree {
        let mut d = ImportTree {
            path: path.to_string(),
            phase: Phase::Preview(Err(String::new())),
            progress: Arc::default(),
            opening: app.session.openings(),
            total: 0,
            dropped: false,
        };
        d.start(app, true);
        d
    }

    /// Start the work off the window's thread, or, where there is no host for it, do it now.
    fn start(&mut self, app: &mut MailApp, count_only: bool) {
        self.progress = Arc::default();
        let room = match mailcraft_engine::import_tree::Room::of(&app.session) {
            Ok(room) => room,
            Err(e) => {
                self.phase = Phase::Preview(Err(e.in_lang(crate::i18n::current())));
                return;
            }
        };
        #[cfg(not(target_arch = "wasm32"))]
        if !count_only {
            // The mailbox file stays where it is while the content is written beside it.
            app.session.tree_reading = Arc::downgrade(&self.progress);
        }
        if let Some(spawn) = &app.services.import_tree {
            let rx = spawn(TreeJob { path: self.path.clone(), count_only, room, progress: self.progress.clone() });
            self.phase = if count_only { Phase::Scanning(rx) } else { Phase::Importing(rx) };
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let done = mailcraft_engine::import_tree::load_path(&self.path, None, count_only, &room, &self.progress).map_err(|e| e.to_string());
        #[cfg(target_arch = "wasm32")]
        let done: Result<Parsed, String> = Err(tl!("the browser can't read folders by path").to_string());
        self.arrived(app, count_only, done);
    }

    /// The work is done: show the look, or put the tree into the mailbox in one step.
    fn arrived(&mut self, app: &mut MailApp, count_only: bool, done: Result<Parsed, String>) {
        if self.progress.is_cancelled() {
            self.dropped = true;
            return;
        }
        if !count_only {
            // (The reading is over, whatever is still shown: the mailbox file may be moved again.)
            self.progress = Arc::default();
        }
        match done {
            Err(why) => self.phase = Phase::Preview(Err(app.refusal_said(&why))),
            Ok(parsed) if count_only => {
                let preview = mailcraft_engine::import_tree::finish(&mut app.session, parsed, true).map_err(|e| e.to_string());
                self.total = preview.as_ref().ok().and_then(|p| p.get("messages")).and_then(Value::as_u64).unwrap_or(0);
                self.phase = Phase::Preview(preview);
            }
            Ok(parsed) => {
                // The one change: the engine puts the staged tree in as a single undo step.
                // (Its own answer, a count and a note, is said in the status bar.)
                app.session.staged_tree = Some(parsed);
                let done = app.run("file.importFolderTree", json!({"staged": true}));
                app.session.staged_tree = None;
                match done {
                    Err(why) => self.phase = Phase::Preview(Err(app.refusal_said(&why))),
                    Ok(v) => {
                        app.ui.backstage = false;
                        if v.get("stopped").and_then(Value::as_bool) == Some(true) || crate::files::unchecked(&v).is_some() {
                            self.phase = Phase::Done(v);
                        } else {
                            self.dropped = true;
                        }
                    }
                }
            }
        }
    }

    /// Take in what the thread has sent, if anything; `true` when there is nothing more to show.
    /// Only for a dialog that was not called off in this very frame.
    pub fn poll(&mut self, app: &mut MailApp) -> bool {
        self.take_in(app);
        self.dropped
    }

    fn take_in(&mut self, app: &mut MailApp) {
        if self.opening != app.session.openings() {
            // Another mailbox was opened meanwhile: what comes back is not for this one.
            self.progress.cancel();
            self.dropped = true;
            return;
        }
        let (rx, count_only) = match &self.phase {
            Phase::Scanning(rx) => (rx, true),
            Phase::Importing(rx) => (rx, false),
            Phase::Preview(_) | Phase::Done(_) => return,
        };
        let done = match rx.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tl!("it stopped unexpectedly").to_string()),
        };
        self.phase = Phase::Preview(Err(String::new()));
        self.arrived(app, count_only, done);
    }

    /// The line that says how far the work is.
    fn progress_text(&self, importing: bool) -> String {
        let (folders, files, messages) = self.progress.counts();
        if importing {
            crate::i18n::fmt(
                tl!("Importing… {messages} of {total}"),
                &[("messages", &tln!(messages as u64, "{n} message", "{n} messages")), ("total", &self.total.to_string())],
            )
        } else {
            crate::i18n::fmt(
                tl!("Looking… {folders}, {files}, {messages} so far"),
                &[
                    ("folders", &tln!(folders as u64, "{n} folder", "{n} folders")),
                    ("files", &tln!(files as u64, "{n} mailbox file", "{n} mailbox files")),
                    ("messages", &tln!(messages as u64, "{n} message", "{n} messages")),
                ],
            )
        }
    }

    fn count(&self, key: &str) -> u64 {
        match &self.phase {
            Phase::Preview(Ok(p)) => p.get(key).and_then(Value::as_u64).unwrap_or(0),
            _ => 0,
        }
    }

    /// The dialog's contents; `true` when it is done (imported, or cancelled).
    pub fn show(&mut self, app: &mut MailApp, ui: &mut Ui, enter: bool) -> bool {
        // Room round the text, so that it doesn't sit against the window's edge.
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| self.contents(app, ui, enter)).inner
    }

    fn contents(&mut self, app: &mut MailApp, ui: &mut Ui, enter: bool) -> bool {
        let t = Tokens::get(ui.ctx());
        let mut done = false;
        let importing = match &self.phase {
            Phase::Preview(_) | Phase::Done(_) => None,
            Phase::Scanning(_) => Some(false),
            Phase::Importing(_) => Some(true),
        };
        if let Some(importing) = importing {
            // Working off the window's thread: say how far it is, and let the owner stop it.
            crate::software::repaint_after(ui.ctx(), std::time::Duration::from_millis(100));
            ui.horizontal(|ui| {
                crate::software::spinner(ui, ui.spacing().interact_size.y, None);
                ui.label(self.progress_text(importing));
            });
            if importing {
                let (_, _, messages) = self.progress.counts();
                progress_bar(ui, messages as f32 / self.total.max(1) as f32);
                ui.label(RichText::new(tl!("Nothing is added to your mail until it has all been read.")).color(t.text_dim));
            }
            let mut cancel = false;
            ui.add_space(4.0);
            button_row(ui, |ui| cancel = ui.add(egui::Button::new(tl!("Cancel")).min_size(vec2(72.0, 26.0))).clicked());
            return cancel;
        }
        if let Phase::Done(v) = &self.phase {
            done_page(ui, v, &t);
            let mut close = enter;
            ui.add_space(4.0);
            button_row(ui, |ui| close |= ui.add(egui::Button::new(tl!("Close")).min_size(vec2(72.0, 26.0))).clicked());
            return close;
        }
        let Phase::Preview(preview) = &self.phase else { return false };
        match preview {
            Err(why) if why.is_empty() => {}
            Err(why) => {
                ui.label(RichText::new(why.as_str()).color(t.red));
            }
            Ok(p) => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("");
                ui.label(crate::i18n::fmt(tl!("Found in {path}. Nothing is imported until you press Import."), &[("path", &self.path)]));
                let folders = p.get("folders").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
                let total = self.count("messages");
                let dups = self.count("duplicates");
                ui.label(
                    RichText::new(crate::i18n::fmt(
                        tl!("{folders} will be made under a new folder called {name} on this computer, with {messages}."),
                        &[
                            ("folders", &tln!(folders.len() as u64, "{n} folder", "{n} folders")),
                            ("name", name),
                            ("messages", &tln!(total, "{n} message", "{n} messages")),
                        ],
                    ))
                    .strong(),
                );
                egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    for f in folders.iter().take(LISTED) {
                        let path = f.get("path").and_then(Value::as_str).unwrap_or("");
                        let n = f.get("added").and_then(Value::as_u64).unwrap_or(0);
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(vec2(WIDTH - 130.0, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.add(egui::Label::new(path).truncate());
                            });
                            ui.label(RichText::new(tln!(n, "{n} message", "{n} messages")).color(t.text_dim));
                        });
                    }
                    if folders.len() > LISTED {
                        ui.label(
                            RichText::new(tln!((folders.len() - LISTED) as u64, "and {n} more folder", "and {n} more folders")).color(t.text_dim),
                        );
                    }
                });
                if dups > 0 {
                    ui.label(
                        RichText::new(tln!(dups, "{n} message is already here and is left out", "{n} messages are already here and are left out"))
                            .color(t.text_dim),
                    );
                }
                let skipped = self.count("skippedCount");
                if skipped > 0 {
                    ui.label(
                        RichText::new(tln!(
                            skipped,
                            "{n} file or folder is left out: not a mailbox file, a link, or over a limit",
                            "{n} files or folders are left out: not mailbox files, links, or over a limit"
                        ))
                        .color(t.text_dim),
                    );
                }
                // (The count of all that is left out is for scripts: the line above says it here.)
                let notes = p.get("notes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
                for note in notes.filter(|n| !n.starts_with("not everything came in")).take(5) {
                    ui.label(RichText::new(note).color(t.text_dim));
                }
                if let Some(unchecked) = crate::files::unchecked(p) {
                    ui.label(RichText::new(unchecked).color(t.text_dim));
                }
            }
        }
        let (ok, cancel) = buttons(ui, tl!("Import"), self.count("messages") > 0);
        if cancel {
            done = true;
        } else if (ok || (enter && self.count("messages") > 0)) && !done {
            // Read in full off the window's thread; `arrived` puts it in when it is all here.
            self.start(app, false);
        }
        done
    }
}

/// Let go of a reading that isn't wanted, off the window's thread: one that had ended takes what it
/// wrote beside the mailbox away again, which waits for a save under way.
pub(crate) fn let_go<T: Send + 'static>(rx: Receiver<T>) {
    #[cfg(not(target_arch = "wasm32"))]
    let _ = std::thread::Builder::new().name("import let go".into()).spawn(move || drop(rx));
    #[cfg(target_arch = "wasm32")]
    drop(rx);
}

/// How far an import is, its empty part in sight on the dialog too (a field's colour isn't).
pub(crate) fn progress_bar(ui: &mut Ui, share: f32) {
    let t = Tokens::get(ui.ctx());
    ui.scope(|ui| {
        ui.visuals_mut().extreme_bg_color = t.border_strong;
        ui.add(egui::ProgressBar::new(share.clamp(0.0, 1.0)).fill(t.accent));
    });
}

/// What went wrong with an import, or didn't come in: beside the mark of a warning.
pub(crate) fn warning(ui: &mut Ui, t: &Tokens, said: &str) {
    crate::rtl::row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (mark, _) = ui.allocate_exact_size(vec2(20.0, 20.0), egui::Sense::hover());
        crate::icons::paint(ui.painter(), mark, "warning", t.orange, t.orange);
        crate::rtl::column(ui, |ui| ui.label(said));
    });
}

/// Why the engine left a file or folder out (`why` in `skipped`), as the window says it.
fn reason(why: &str) -> &str {
    match why {
        "can't be read" => tl!("can't be read"),
        "can't be read, or changed while it was read" => tl!("can't be read, or changed while it was read"),
        "nested too deeply" => tl!("nested too deeply"),
        "called a mailbox, but doesn't start like one" => tl!("called a mailbox, but doesn't start like one"),
        "its folder couldn't be made" => tl!("its folder couldn't be made"),
        "not looked at, nor what comes after it: more files and folders than one import looks at" => {
            tl!("not looked at, nor what comes after it: more files and folders than one import looks at")
        }
        why if why.ends_with("save the mailbox to a file first") => {
            tl!("too large for a mailbox that isn't in a file yet: save the mailbox to a file first")
        }
        why if why.starts_with("over ") => tl!("over what one import takes"),
        why => why,
    }
}

/// What came in, and each file and folder that didn't, or not whole, with the reason.
fn done_page(ui: &mut Ui, v: &Value, t: &Tokens) {
    warning(ui, t, &crate::feedback("file.importFolderTree", v).unwrap_or_default());
    let list = |k: &str| v.get(k).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let n = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let mut lines = Vec::new();
    let mut line = |f: &Value, why: &str| {
        let path = f.get("path").and_then(Value::as_str).unwrap_or_default();
        lines.push(crate::i18n::fmt(tl!("{path}: {why}"), &[("path", path), ("why", why)]));
    };
    for f in list("inPart") {
        if let Some(taken) = f.get("stoppedAfter").and_then(Value::as_u64) {
            line(
                f,
                &tln!(
                    taken,
                    "{n} message came in, the rest is over what one import takes",
                    "{n} messages came in, the rest is over what one import takes"
                ),
            );
        }
        let large = n(f, "tooLarge");
        if large > 0 {
            line(f, &crate::files::too_large(large));
        }
        let no_room = n(f, "noRoom");
        if no_room > 0 {
            line(f, &crate::files::no_room(no_room));
        }
    }
    let mut named = 0u64;
    for f in list("skipped").iter().filter(|f| f.get("leftOut").and_then(Value::as_bool) == Some(true)) {
        named += 1;
        line(f, reason(f.get("why").and_then(Value::as_str).unwrap_or_default()));
    }
    egui::ScrollArea::vertical().max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
        for line in &lines {
            ui.label(line.as_str());
        }
        let more = n(v, "leftOut").saturating_sub(named);
        if more > 0 {
            ui.label(RichText::new(tln!(more, "and {n} more", "and {n} more")).color(t.text_dim));
        }
    });
}

#[cfg(test)]
#[path = "import_tree_tests.rs"]
mod import_tree_tests;
