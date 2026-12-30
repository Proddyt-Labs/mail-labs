// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Save Mailbox As through its file dialog, as the window runs it: what the status bar says of a
//! copy that is without something of the mailbox (#3329).

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use mailcraft_engine::Session;
use mailcraft_model::{Attachment, FolderKind, Mailbox, Message};
use serde_json::{Value, json};

use crate::{MailApp, Services};

/// A folder of this test's own in the system's temporary folder, removed afterwards.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("mailcraft-ui-save-copy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remove_files(dir: &Path) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            remove_files(&e.path());
        } else {
            std::fs::remove_file(e.path()).unwrap();
        }
    }
}

/// The window with a mailbox kept in `dir`, with a file in each of its two messages: one in the
/// Inbox and one in the folder of kind `other`. A whole copy of it is beside it.
fn window(dir: &Scratch, other: FolderKind) -> MailApp {
    let home = dir.0.join("home.mailcraft");
    let mut mb = Mailbox::with_local_account("Avery Quinn", "avery@example.org");
    let account = mb.accounts[0].id;
    for (at, kind) in [FolderKind::Inbox, other].into_iter().enumerate() {
        let mut m = Message { folder: mb.folder_of_kind(account, kind).unwrap(), subject: "Plans".into(), ..Default::default() };
        m.attachments.push(Attachment::new("plans.bin", "application/octet-stream", vec![at as u8 + 1; 100_000]));
        mb.add_message(m).unwrap();
    }
    // (Copied from memory: a file once read stays in the program's cache, and wouldn't be missed.)
    let mut whole = Session::new(mb);
    whole.run("file.saveAs", &json!({"path": dir.0.join("whole.mailcraft")})).unwrap();
    whole.run("file.save", &json!({"path": home})).unwrap();
    let mut s = Session::new(Mailbox::with_local_account("", ""));
    s.run("file.open", &json!({"path": home})).unwrap();
    MailApp::new(s, Services::default())
}

/// Save Mailbox As with `name` picked in the dialog, answered on a later frame: what came of it,
/// and what the status bar says.
fn save_as(app: &mut MailApp, dir: &Scratch, name: &str) -> (Result<Value, String>, String) {
    let (tx, rx) = mpsc::channel();
    let rx = std::cell::RefCell::new(Some(rx));
    app.services.file_dialog = Some(Box::new(move |_| rx.borrow_mut().take().unwrap()));
    app.run("file.saveAs", json!({})).unwrap();
    tx.send(Some(vec![dir.0.join(name).to_string_lossy().into_owned()])).unwrap();
    let r = super::poll(app).unwrap();
    (r, app.status_msg.clone().unwrap().0)
}

#[test]
fn save_mailbox_as_says_what_the_copy_is_without() {
    let dir = Scratch::new("missing");
    let mut app = window(&dir, FolderKind::Inbox);
    remove_files(&dir.0.join("home.mailcraft.blobs"));
    let (r, said) = save_as(&mut app, &dir, "copy.mailcraft");
    assert_eq!(r.unwrap()["unavailable"], 2);
    assert_eq!(said, "The copy is not complete: 2 files of the mailbox couldn't be read");
}

#[test]
fn save_mailbox_as_says_a_whole_copy_is_saved() {
    let dir = Scratch::new("whole");
    let mut app = window(&dir, FolderKind::Outbox);
    // (Over a file that is there too.)
    let (r, said) = save_as(&mut app, &dir, "whole.mailcraft");
    let r = r.unwrap();
    assert_eq!((said.as_str(), &r["unavailable"], &r["held"]), ("Saved whole.mailcraft", &json!(0), &json!(0)));
}

#[test]
fn save_mailbox_as_says_what_is_held_back_in_the_copy() {
    let dir = Scratch::new("held");
    let mut app = window(&dir, FolderKind::Outbox);
    remove_files(&dir.0.join("home.mailcraft.blobs"));
    let (_, said) = save_as(&mut app, &dir, "copy.mailcraft");
    assert_eq!(
        said,
        "The copy is not complete: 2 files of the mailbox couldn't be read. 1 message still to be sent or uploaded is held back in the copy"
    );
}

#[test]
fn save_mailbox_as_never_puts_a_copy_that_is_not_whole_over_a_file() {
    let dir = Scratch::new("over");
    let mut app = window(&dir, FolderKind::Inbox);
    let good = std::fs::read(dir.0.join("whole.mailcraft")).unwrap();
    remove_files(&dir.0.join("home.mailcraft.blobs"));
    let (r, said) = save_as(&mut app, &dir, "whole.mailcraft");
    assert_eq!(r, Err(said.clone()));
    assert_eq!(
        said,
        "Not saved: some of the mailbox can't be read, so this copy would not be complete, and “whole.mailcraft” is already there. Save it under another name"
    );
    assert!(std::fs::read(dir.0.join("whole.mailcraft")).unwrap() == good);
}
