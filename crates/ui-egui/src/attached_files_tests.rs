// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The files inside an attached message, as its chip's menu shows them (#3026): names cut short
//! keep their kind, and the listing is read once for the attached message's bytes.
//!
//! The people and files are invented.

use mailcraft_engine::Session;
use mailcraft_model::{Attachment, ContentRef, Mailbox, Message};
use serde_json::json;

use super::*;
use crate::attachment_open::{ASKED, bind};
use crate::{MailApp, Services};

/// A message from Bo, as it is forwarded as an attachment, with `file` in it.
fn forwarded(file: &str) -> Vec<u8> {
    format!(
        "From: Bo Brandt <bo@example.org>\r\nSubject: The plans\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nAttached.\r\n--b\r\nContent-Type: text/plain; name=\"{file}\"\r\nContent-Disposition: attachment; filename=\"{file}\"\r\n\r\nThe plans.\r\n--b--\r\n"
    )
    .into_bytes()
}

/// A window on Ada's mailbox with one message, Bo's message attached to it.
fn app() -> (MailApp, Id) {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let m = Message {
        folder: inbox,
        subject: "Fw: The plans".into(),
        attachments: vec![Attachment::new("The plans.eml", "message/rfc822", forwarded("plans.txt"))],
        ..Default::default()
    };
    let id = mb.add_message(m).unwrap();
    let mut app = MailApp::new(Session::new(mb), Services::default());
    app.autosave = false;
    (app, id)
}

fn names(files: &[AttachedFile]) -> Vec<&str> {
    files.iter().map(|f| f.name.as_str()).collect()
}

/// Review of #3078: a long name used to lose its end, and with it the kind of file it is
/// (`….pdf…` for a web page named like a PDF).
#[test]
fn a_long_name_keeps_its_kind_when_it_is_cut_short() {
    let file = |name: &str| AttachedFile {
        inner: 0,
        name: name.into(),
        saved: mailcraft_engine::opening::save_name(name),
        mime: "text/html".into(),
        size: 1,
    };
    let long = shown(&file("Fattura n. 2026-000123 del 15-12-2026 Studio Rossi copia conforme.pdf.html"));
    assert!(long.ends_with("….html"), "{long}");
    assert_eq!(long.chars().count(), MAX_SHOWN);
    assert_eq!(shown(&file("plans.pdf")), "plans.pdf");
    // Shown as it is saved: a right-to-left override doesn't turn it round.
    assert!(!shown(&file("invoice\u{202e}fdp.exe")).contains('\u{202e}'));
}

/// Review of #3078: the listing was read again each time the mailbox changed while the menu was
/// open, which a Send/Receive does many times. It is read again only when the bytes change, and
/// one that couldn't be read is tried again once the mailbox does.
#[test]
fn the_listing_is_read_once_for_the_attached_messages_bytes() {
    let (mut app, id) = app();
    assert_eq!(names(&listing(&mut app, id, 0).unwrap()), ["plans.txt"]);
    let read_at = app.attached_files.as_ref().map(|(_, rev, _)| *rev);
    app.session.run("mail.flag", &json!({"id": id})).unwrap();
    assert_ne!(Some(app.session.rev()), read_at);
    assert_eq!(names(&listing(&mut app, id, 0).unwrap()), ["plans.txt"]);
    assert_eq!(app.attached_files.as_ref().map(|(_, rev, _)| *rev), read_at, "not read again");
    // Other bytes: read again.
    app.session.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("The plans.eml", "message/rfc822", forwarded("drawings.txt"));
    assert_eq!(names(&listing(&mut app, id, 0).unwrap()), ["drawings.txt"]);
    // Bytes that aren't here: tried again once the mailbox changes, not every frame.
    let gone = ContentRef { sha256: [7; 32], len: 10 };
    let a = &mut app.session.mailbox.message_mut(id).unwrap().attachments[0];
    (a.data, a.kept) = (Default::default(), Some(gone));
    assert!(listing(&mut app, id, 0).is_err());
    let failed_at = app.attached_files.as_ref().map(|(_, rev, _)| *rev);
    assert!(listing(&mut app, id, 0).is_err());
    assert_eq!(app.attached_files.as_ref().map(|(_, rev, _)| *rev), failed_at);
    app.session.run("mail.flag", &json!({"id": id})).unwrap();
    assert!(listing(&mut app, id, 0).is_err());
    assert_eq!(app.attached_files.as_ref().map(|(_, rev, _)| *rev), Some(app.session.rev()), "tried again");
}

/// CodeRabbit on #3078: why the files can't be listed is kept as the engine says it, and shown in
/// the interface's language, not in the English an agent is told.
#[test]
fn why_the_files_cant_be_listed_is_said_in_the_interfaces_language() {
    let (mut app, id) = app();
    app.session.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("plans.txt", "text/plain", b"The plans.".to_vec());
    let why = listing(&mut app, id, 0).unwrap_err();
    assert_eq!(why.in_lang(mailcraft_i18n::Lang::German), "Anlage 0 ist keine angehängte Nachricht");
    assert_eq!(why.in_lang(mailcraft_i18n::Lang::English), "attachment 0 isn't an attached message");
}

/// What the window was asked to open: each file's name and bytes.
type Opened = std::sync::Arc<std::sync::Mutex<Vec<(String, Vec<u8>)>>>;

/// A window as [`app`] gives it, whose attached message holds `file`, and which records what it
/// is asked to open and answers its file dialogs with what the test sends.
fn asking(file: &str) -> (MailApp, Id, Opened, std::sync::Arc<std::sync::Mutex<Option<std::sync::mpsc::Sender<Option<Vec<String>>>>>>) {
    let (mut app, id) = app();
    app.session.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("The plans.eml", "message/rfc822", forwarded(file));
    // (Read, as the chip's menu is: Save As is for the message being read.)
    app.run("mail.select", json!({"id": id})).unwrap();
    let opened: Opened = Default::default();
    let sink = opened.clone();
    app.services.open_file = Some(Box::new(move |name, bytes| {
        sink.lock().unwrap().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    let answer = std::sync::Arc::new(std::sync::Mutex::new(None));
    let keep = answer.clone();
    app.services.file_dialog = Some(Box::new(move |_| {
        let (tx, rx) = std::sync::mpsc::channel();
        *keep.lock().unwrap() = Some(tx);
        rx
    }));
    (app, id, opened, answer)
}

/// Another message forwarded in place of Bo's while a question or a file dialog is open: its
/// files have the same numbers.
fn replaced(app: &mut MailApp, id: Id) {
    app.session.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new("The plans.eml", "message/rfc822", forwarded("drawings.html"));
}

const CHANGED: &str = "Nothing was done: what you were asked about has changed since. Ask again.";

/// CodeRabbit on #3078: a yes to open a web page inside an attached message holds for the attached
/// message it was asked about. Another forwarded in its place meanwhile is not opened.
#[test]
fn a_file_inside_is_opened_only_from_the_attached_message_it_was_asked_about() {
    for changed in [false, true] {
        let (mut app, id, opened, _) = asking("plans.html");
        let params = json!({"id": id, "index": 0, "inner": 0});
        assert_eq!(app.run("mail.openAttachment", params.clone()).unwrap()["pending"], "confirm");
        let Some(crate::dialogs::Dialog::Confirm { ask, .. }) = app.dialog.take() else { panic!("no question") };
        assert!(ask.with.get(ASKED).is_some(), "{}", ask.with);
        if changed {
            replaced(&mut app, id);
        }
        let r = crate::dialogs::go_ahead(&mut app, "mail.openAttachment", crate::dialogs::answered(&params, &ask.with, None)).unwrap();
        let opened = opened.lock().unwrap();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(opened.is_empty());
        } else {
            r.unwrap();
            assert_eq!(opened.len(), 1);
            assert_eq!(opened[0].0, "plans.html");
        }
    }
}

/// benandez on #3078: `12.0` names what `12` names, to the binding as to the command, so a yes
/// given for `{"id": 12.0, "index": 0.0}` holds for the attached message asked about, and for no
/// other forwarded in its place meanwhile.
#[test]
fn a_whole_number_written_with_a_point_is_bound_as_the_command_reads_it() {
    for changed in [false, true] {
        let (mut app, id, opened, _) = asking("plans.html");
        let params = json!({"id": id as f64, "index": 0.0, "inner": 0});
        let bound = bind(&app, &params);
        assert!(bound.get(ASKED).is_some(), "{bound}");
        assert_eq!(bound.get(ASKED), bind(&app, &json!({"id": id, "index": 0, "inner": 0})).get(ASKED));
        assert_eq!(app.run("mail.openAttachment", params.clone()).unwrap()["pending"], "confirm");
        let Some(crate::dialogs::Dialog::Confirm { ask, .. }) = app.dialog.take() else { panic!("no question") };
        if changed {
            replaced(&mut app, id);
        }
        let r = crate::dialogs::go_ahead(&mut app, "mail.openAttachment", crate::dialogs::answered(&params, &ask.with, None)).unwrap();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(opened.lock().unwrap().is_empty());
        } else {
            r.unwrap();
            assert_eq!(opened.lock().unwrap().len(), 1);
        }
    }
}

/// CodeRabbit on #3078: Save As for a file inside an attached message saves that file, of the
/// attached message chosen, or nothing when another took its place while the Save dialog was open.
#[test]
fn a_file_inside_is_saved_only_from_the_attached_message_it_was_chosen_from() {
    for changed in [false, true] {
        let (mut app, id, _, answer) = asking("plans.txt");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plans.txt");
        assert_eq!(app.run("mail.saveAttachment", json!({"id": id, "index": 0, "inner": 0})).unwrap()["pending"], "fileDialog");
        if changed {
            replaced(&mut app, id);
        }
        answer.lock().unwrap().take().unwrap().send(Some(vec![path.display().to_string()])).unwrap();
        let r = crate::files::poll(&mut app).unwrap();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(!path.exists());
        } else {
            assert_eq!(r.unwrap()["inner"], 0);
            assert_eq!(std::fs::read(&path).unwrap(), b"The plans.");
        }
    }
}

/// CodeRabbit on #3078: Save All Files in This Message saves the files of the attached message
/// chosen, or none when another took its place while the folder was asked for.
#[test]
fn the_files_inside_are_saved_only_from_the_attached_message_they_were_chosen_from() {
    for changed in [false, true] {
        let (mut app, id, _, answer) = asking("plans.txt");
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(app.run("mail.saveAllAttachments", json!({"id": id, "index": 0})).unwrap()["pending"], "fileDialog");
        if changed {
            replaced(&mut app, id);
        }
        answer.lock().unwrap().take().unwrap().send(Some(vec![dir.path().display().to_string()])).unwrap();
        let r = crate::files::poll(&mut app).unwrap();
        let saved: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(saved.is_empty(), "{saved:?}");
        } else {
            r.unwrap();
            assert_eq!(saved, ["plans.txt"]);
        }
    }
}

/// malard on #3078: Open With… (#288) on a file inside an attached message hands over that file,
/// never the attached message whole, and only while what the owner said yes to is still there.
#[test]
fn open_with_takes_the_file_inside_and_is_held_to_the_same_yes() {
    for changed in [false, true] {
        let (mut app, id, opened, _) = asking("plans.html");
        app.services.open_file_with = app.services.open_file.take();
        let params = json!({"id": id, "index": 0, "inner": 0});
        assert_eq!(app.run("mail.openAttachmentWith", params.clone()).unwrap()["pending"], "confirm");
        let Some(crate::dialogs::Dialog::Confirm { ask, .. }) = app.dialog.take() else { panic!("no question") };
        if changed {
            replaced(&mut app, id);
        }
        let r = crate::dialogs::go_ahead(&mut app, "mail.openAttachmentWith", crate::dialogs::answered(&params, &ask.with, None)).unwrap();
        let opened = opened.lock().unwrap();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(opened.is_empty());
        } else {
            r.unwrap();
            assert_eq!(opened.len(), 1);
            assert_eq!(opened[0].0, "plans.html");
        }
    }
    // A program inside is refused, and a number that names no file opens nothing.
    let (mut app, id, opened, _) = asking("setup.exe");
    app.services.open_file_with = app.services.open_file.take();
    for inner in [json!(0), json!(7), json!("0"), json!(null)] {
        assert!(app.run("mail.openAttachmentWith", json!({"id": id, "index": 0, "inner": inner})).is_err(), "{inner}");
    }
    assert!(opened.lock().unwrap().is_empty());
}

/// A yes is for one file of the attached message: it opens no other of its files.
#[test]
fn a_yes_to_one_file_inside_is_not_a_yes_to_another() {
    let (app, id, _, _) = asking("plans.html");
    let mut bound = bind(&app, &json!({"id": id, "index": 0, "inner": 0}));
    bound["inner"] = json!(1);
    assert_eq!(crate::attachment_open::still_asked(&app, &mut bound).unwrap_err(), CHANGED);
}

/// The same check for any attachment's Save As (malard on #3078): one that took the place of the
/// one chosen while the Save dialog was open isn't saved under its name.
#[test]
fn an_attachment_is_saved_only_when_it_is_still_the_one_chosen() {
    for changed in [false, true] {
        let (mut app, id, _, answer) = asking("plans.txt");
        let file = |name: &str, text: &str| Attachment::new(name, "text/plain", text.as_bytes().to_vec());
        app.session.mailbox.message_mut(id).unwrap().attachments = vec![file("a.txt", "a"), file("b.txt", "b")];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        assert_eq!(app.run("mail.saveAttachment", json!({"id": id, "index": 0})).unwrap()["pending"], "fileDialog");
        if changed {
            app.session.mailbox.message_mut(id).unwrap().attachments.remove(0);
        }
        answer.lock().unwrap().take().unwrap().send(Some(vec![path.display().to_string()])).unwrap();
        let r = crate::files::poll(&mut app).unwrap();
        if changed {
            assert_eq!(r.unwrap_err(), CHANGED);
            assert!(!path.exists());
        } else {
            r.unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"a");
        }
    }
}
