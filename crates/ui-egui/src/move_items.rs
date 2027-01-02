// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Move Items and Copy Items (#1176): where the selected messages go when Move to Folder or Copy to
//! Folder runs without a folder (Ctrl+Shift+V and Ctrl+Shift+Y, the menu bar's items, Search
//! Commands). The folders listed are those of every mailbox the owner has added: the
//! account in view's first, then the others as the folder pane has them, each as a tree in the
//! same order under the account's name, since a move reaches another account's server too (#451).
//! The tree is [`crate::folder_tree::FolderTree`] (#2370): a folder's subfolders opened or closed
//! by its arrow (or the Right and Left keys), typing narrows the tree to the
//! folders whose place or account matches (the folders above each still shown) and marks the
//! first; the arrow keys, Enter, a click and a double-click choose, and OK runs `mail.move` or
//! `mail.copy` with the folder chosen, for the messages selected then, as the ribbon's Move menu
//! runs them (`MailApp::run`: what the window says after a move is said here too). The folders
//! are listed as they were when the dialog opened, as Outlook opens them: only the folders on the way to
//! the folder in view are open, so that one is in view (scrolled to, though a move can't go
//! there); a search looks through all of them, and only the rows in view are drawn. OK waits until
//! the search has looked through every folder, so that it never takes one the search will hide.
//!
//! The dialog moves the selection and nothing else: it takes no ids, so that whoever opens it (an
//! agent may, through `ui.dialog`) can't have the owner move messages they didn't select. Only
//! Senders' Move All, which has selected the messages it moves, pins them ([`MoveItems::only`]):
//! a selected conversation's row stands for all of its messages, the other senders' too.

use egui::Ui;

use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::MailApp;
use crate::folder_tree::{FolderTree, Opened};
use crate::ribbon::FolderScope;
use crate::theme::Tokens;

/// The dialog's state.
pub struct MoveItems {
    /// Copy Items, not Move Items.
    pub copy: bool,
    /// Every account's folders, as trees, read once when the dialog opened.
    tree: Box<FolderTree>,
    error: String,
    /// The messages moved, when they are pinned ([`MoveItems::only`]); else the selection.
    ids: Option<Vec<Id>>,
    /// What the selection stood for when the dialog opened: nothing else goes on its OK.
    shown: Vec<Id>,
}

/// What the dialog did in a frame.
pub enum Outcome {
    Open,
    Close,
}

/// The messages a Move or a Copy that names none takes.
fn selected(app: &MailApp) -> Vec<Id> {
    app.session.acting_on_in(&crate::dialogs::list_rows(&app.session))
}

impl MoveItems {
    /// Move Items (`copy` false) or Copy Items for the messages selected; `None` when none is.
    pub fn open(app: &MailApp, copy: bool) -> Option<MoveItems> {
        // A collapsed group's row stands for no message (#929), so there is nothing to move.
        if app.session.sel.messages.is_empty() || app.session.on_collapsed_group() {
            return None;
        }
        // (The mailbox in view's folders first, then those of every other account: a message
        // reaches another account too. Built in one pass, as the Move to Folder menu builds it.)
        let scope = if copy { FolderScope::CopyTargets } else { FolderScope::EveryAccount };
        let (rows, _) = crate::ribbon::folder_rows(app, scope);
        // (A move into the folder in view moves nothing: it isn't offered, as in Home › Move.)
        let fixed = if copy { Default::default() } else { std::iter::once(app.session.view.folder).collect() };
        Some(MoveItems {
            copy,
            tree: Box::new(FolderTree::new(rows, Opened::Down(Some(app.session.view.folder)), None, fixed)),
            error: String::new(),
            ids: None,
            shown: selected(app),
        })
    }

    /// Moves exactly `ids` (those selected), never what a selected conversation's row stands for.
    pub(crate) fn only(&mut self, ids: Vec<Id>) {
        self.ids = Some(ids);
    }

    /// The dialog's name, as `ui.dialog` takes it.
    pub fn name(&self) -> &'static str {
        if self.copy { "copyItems" } else { "moveItems" }
    }

    /// The window's title, in the interface language.
    pub fn title(&self) -> &'static str {
        if self.copy { tl!("Copy Items") } else { tl!("Move Items") }
    }

    /// The folder marked now, for tests.
    #[cfg(test)]
    pub fn marked(&self) -> Option<Id> {
        self.tree.marked()
    }

    /// The folders listed, in order: each with its depth and its place, for tests.
    #[cfg(test)]
    pub fn listed(&self) -> Vec<(Id, usize, String)> {
        self.tree.listed()
    }

    /// The folders shown now, in order, for tests.
    #[cfg(test)]
    pub fn shown(&mut self) -> Vec<Id> {
        self.tree.shown_folders()
    }

    /// Marks `folder`, as a click on its row does.
    #[cfg(test)]
    pub fn mark(&mut self, folder: Id) {
        self.tree.mark(folder);
    }

    /// The folder tree, for tests.
    #[cfg(test)]
    pub(crate) fn tree(&mut self) -> &mut FolderTree {
        &mut self.tree
    }

    /// The command OK runs with the folder marked; `None` while none is, and while a search is
    /// still looking through the folders (the folder marked may be one it will hide).
    pub fn command(&self) -> Option<(&'static str, Value)> {
        let folder = self.tree.marked()?;
        let params = match &self.ids {
            Some(ids) => json!({"folder": folder, "ids": ids}),
            None => json!({"folder": folder}),
        };
        Some((if self.copy { "mail.copy" } else { "mail.move" }, params))
    }

    /// The command OK runs, its messages named; before a folder is marked, as into the folder in view.
    pub(crate) fn runs(&self, app: &MailApp) -> Option<(&'static str, Value)> {
        let ids = self.ids.clone().unwrap_or_else(|| selected(app));
        let folder = self.tree.marked().unwrap_or(app.session.view.folder);
        Some((if self.copy { "mail.copy" } else { "mail.move" }, json!({"ids": ids, "folder": folder})))
    }

    /// Runs the command with the folder marked: the dialog closes when it is done, and says why when
    /// it isn't.
    pub fn go(&mut self, app: &mut MailApp) -> Outcome {
        let Some((id, params)) = self.command() else { return Outcome::Open };
        if self.ids.is_none() && selected(app).iter().any(|id| !self.shown.contains(id)) {
            self.error = tl!("Nothing was done: what you were asked about has changed since. Ask again.").to_string();
            return Outcome::Open;
        }
        match app.run(id, params) {
            Ok(_) => Outcome::Close,
            Err(e) => {
                self.error = e;
                Outcome::Open
            }
        }
    }

    /// The dialog's body: the search box, the tree and OK and Cancel. `enter` is the frame's Enter.
    pub fn ui(&mut self, ui: &mut Ui, app: &mut MailApp, t: &Tokens, enter: bool) -> Outcome {
        ui.label(if self.copy { tl!("Copy the selected items to the folder:") } else { tl!("Move the selected items to the folder:") });
        let chosen = self.tree.ui(ui, t, 320.0, enter);
        if !self.error.is_empty() {
            ui.label(egui::RichText::new(self.error.as_str()).color(t.red));
        }
        let (ok, cancel) = crate::dialogs::buttons(ui, tl!("OK"), self.command().is_some());
        if cancel {
            return Outcome::Close;
        }
        if ok || chosen.is_some() { self.go(app) } else { Outcome::Open }
    }
}
