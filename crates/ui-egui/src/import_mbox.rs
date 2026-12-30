// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Open & Export › Import of a large mbox file (#3366): the file is read on a thread of its
//! own while this says how far it is and lets the owner stop it, and what was read goes in with one
//! `file.import`, one step to undo. What didn't come in stays on screen until it is read. A small
//! file is imported at once, as ever.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, Ui, vec2};
use mailcraft_engine::import_mbox::{Progress, Read};
use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;
use crate::dialogs::{Dialog, button_row};
use crate::theme::Tokens;

pub const WIDTH: f32 = 460.0;

/// An mbox file larger than this is read off the window's thread (small in tests).
const AT_ONCE: u64 = if cfg!(test) { 64 << 10 } else { 8 << 20 };

enum Phase {
    Reading(Receiver<Result<Read, String>>),
    /// It is over, and this is to be read: why nothing came in, or what didn't.
    Said(String),
}

pub struct ImportMbox {
    name: String,
    phase: Phase,
    progress: Arc<Progress>,
    /// The mailbox this was started over: what was read is not for another one opened since.
    opening: u64,
}

impl Drop for ImportMbox {
    /// A dialog that goes away (Cancel, Escape, the close button) stops the reading.
    fn drop(&mut self) {
        self.progress.cancel();
        if let Phase::Reading(rx) = std::mem::replace(&mut self.phase, Phase::Said(String::new())) {
            crate::import_tree::let_go(rx);
        }
    }
}

/// `file.import` of a large mbox file by its path: read off the window's thread, with this dialog.
/// `None` for anything else, which the command imports itself.
pub(crate) fn start(app: &mut MailApp, params: &Value) -> Option<Result<Value, String>> {
    let path = params.get("path").and_then(Value::as_str)?;
    // (A yes to "Import Mail", of a file dropped or opened, says `confirmed`.)
    let known = ["path", "folder", "confirmed"];
    if !params.as_object()?.keys().all(|k| known.contains(&k.as_str()))
        || std::fs::metadata(path).ok()?.len() <= AT_ONCE
        || !mailcraft_engine::import_mbox::is_mbox(std::path::Path::new(path), path)
    {
        return None;
    }
    let folder: Option<Id> = params.get("folder").and_then(Value::as_u64);
    let job = match mailcraft_engine::import_mbox::job(&app.session, path, path, folder) {
        Ok(job) => job,
        Err(e) => {
            let e = e.in_lang(crate::i18n::current());
            app.status(e.clone());
            return Some(Err(e));
        }
    };
    let progress = Arc::new(Progress::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let shared = progress.clone();
    let lang = crate::i18n::current();
    let spawned = std::thread::Builder::new().name("mbox import".into()).spawn(move || {
        let _ = tx.send(mailcraft_engine::import_mbox::read(job, &shared).map_err(|e| e.in_lang(lang)));
    });
    if let Err(e) = spawned {
        return Some(Err(e.to_string()));
    }
    app.session.mbox_reading = Arc::downgrade(&progress);
    let opening = app.session.openings();
    app.set_dialog(Some(Dialog::ImportMbox(Box::new(ImportMbox {
        name: crate::files::file_name(path),
        phase: Phase::Reading(rx),
        progress,
        opening,
    }))));
    Some(Ok(json!({"pending": "importMbox"})))
}

impl ImportMbox {
    /// Take in what the thread has sent, if anything; `true` when there is nothing more to show.
    /// Only for a dialog that was not called off in this very frame.
    pub fn poll(&mut self, app: &mut MailApp) -> bool {
        let Phase::Reading(rx) = &self.phase else { return false };
        if self.opening != app.session.openings() {
            return true;
        }
        let read = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(tl!("it stopped unexpectedly").to_string()),
            Ok(read) => read,
        };
        // (The reading is over, whatever is still shown: the mailbox file may be moved again.)
        self.progress = Arc::default();
        let done = read.and_then(|read| {
            app.session.staged_mbox = Some(read);
            let done = app.run("file.import", json!({"staged": true}));
            app.session.staged_mbox = None;
            done
        });
        let said = match done {
            Err(why) => app.refusal_said(&why),
            Ok(v) if crate::files::left_out(&v).is_none() => return true,
            Ok(v) => crate::feedback("file.import", &v).unwrap_or_default(),
        };
        self.phase = Phase::Said(said);
        false
    }

    /// The dialog's contents; `true` when it is done with.
    pub fn show(&mut self, ui: &mut Ui, enter: bool) -> bool {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| self.contents(ui, enter)).inner
    }

    fn contents(&mut self, ui: &mut Ui, enter: bool) -> bool {
        let t = Tokens::get(ui.ctx());
        let size = egui::TextStyle::Body.resolve(ui.style()).size;
        ui.add(egui::Label::new(RichText::new(self.name.as_str()).font(crate::theme::semibold(size))).truncate());
        let reading = match &self.phase {
            Phase::Said(said) => {
                crate::import_tree::warning(ui, &t, said);
                false
            }
            Phase::Reading(_) => {
                crate::software::repaint_after(ui.ctx(), std::time::Duration::from_millis(100));
                let (read, total, messages) = self.progress.counts();
                ui.horizontal(|ui| {
                    crate::software::spinner(ui, ui.spacing().interact_size.y, None);
                    ui.label(tln!(messages, "{n} message", "{n} messages"));
                });
                crate::import_tree::progress_bar(ui, read as f32 / total.max(1) as f32);
                ui.label(RichText::new(tl!("Nothing is added to your mail until it has all been read.")).color(t.text_dim));
                true
            }
        };
        let mut close = enter && !reading;
        ui.add_space(4.0);
        let label = if reading { tl!("Cancel") } else { tl!("Close") };
        button_row(ui, |ui| close |= ui.add(egui::Button::new(label).min_size(vec2(72.0, 26.0))).clicked());
        close
    }
}

#[cfg(test)]
#[path = "import_mbox_tests.rs"]
pub(crate) mod import_mbox_tests;
