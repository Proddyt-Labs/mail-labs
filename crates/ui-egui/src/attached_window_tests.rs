// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An attached message (#3112): shown by its subject, opened in a window of MailCraft's own and
//! never handed to another program unless the owner picks one, and the files of that window opened and saved from what it
//! holds, by the rules a mailbox attachment's are.
//!
//! The people and files are invented.

use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Access};
use mailcraft_model::{Attachment, ContentRef, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::{MailApp, Services};

type Opened = Arc<Mutex<Vec<(String, Vec<u8>)>>>;
type Answer = Arc<Mutex<Option<std::sync::mpsc::Sender<Option<Vec<String>>>>>>;

const WINDOW_COMMANDS: [&str; 3] = ["ui.openWindowAttachment", "ui.saveWindowAttachment", "ui.saveAllWindowAttachments"];

/// Bo's message `subject`, as it is forwarded as an attachment, with `files` (name, type, text) in
/// it; a file with no name is a part with none of its own.
fn forwarded(subject: &str, files: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut s = format!(
        "From: Bo Brandt <bo@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nAttached.\r\n"
    );
    for (name, mime, body) in files {
        if name.is_empty() {
            s.push_str(&format!("--b\r\nContent-Type: {mime}\r\nContent-Disposition: attachment\r\n\r\n{body}\r\n"));
        } else {
            s.push_str(&format!(
                "--b\r\nContent-Type: {mime}; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n{body}\r\n"
            ));
        }
    }
    s.push_str("--b--\r\n");
    s.into_bytes()
}

/// Cleo's drawings, a message forwarded inside Bo's.
const DRAWINGS: &str = "From: Cleo Ng <cleo@example.org>\r\nSubject: Drawings\r\n\r\nThe drawings.";

/// Bo's plans: a PDF, a web page, a program, two files of the same name and Cleo's drawings.
fn plans() -> Vec<u8> {
    forwarded(
        "The plans",
        &[
            ("plans.pdf", "application/pdf", "%PDF-1.4 plans"),
            ("plans.html", "text/html", "<p>plans</p>"),
            ("setup.exe", "application/octet-stream", "MZ"),
            ("notes.txt", "text/plain", "first"),
            ("notes.txt", "text/plain", "second"),
            ("", "message/rfc822", DRAWINGS),
        ],
    )
}

/// Ada's mailbox with one message, being read, which carries `attached`; what the window is
/// asked to open is recorded.
fn app(attached: Attachment) -> (MailApp, Id, Opened) {
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.inbox().unwrap();
    let m = Message { folder: inbox, subject: "Fw: The plans".into(), attachments: vec![attached], ..Default::default() };
    let id = mb.add_message(m).unwrap();
    let mut app = MailApp::new(Session::new(mb), Services::default());
    app.autosave = false;
    app.run("mail.select", json!({"id": id})).unwrap();
    let opened: Opened = Default::default();
    let sink = opened.clone();
    app.services.open_file = Some(Box::new(move |name, bytes| {
        sink.lock().unwrap().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    (app, id, opened)
}

/// Answers the window's file dialogs with what the test sends.
fn answering(app: &mut MailApp) -> Answer {
    let answer: Answer = Default::default();
    let keep = answer.clone();
    app.services.file_dialog = Some(Box::new(move |_| {
        let (tx, rx) = std::sync::mpsc::channel();
        *keep.lock().unwrap() = Some(tx);
        rx
    }));
    answer
}

fn file_windows(a: &MailApp) -> Vec<Value> {
    crate::windows::inspect(a).as_array().unwrap().iter().filter(|w| w["kind"] == "file").cloned().collect()
}

/// The subjects of the messages the message-file windows show, in the order they opened (their
/// titles are set when they are drawn).
fn shown(a: &MailApp) -> Vec<String> {
    file_windows(a).iter().map(|w| crate::windows::file_window(a, &json!({"window": w["id"]})).unwrap().1.subject.clone()).collect()
}

/// [`app`] with Bo's plans attached, opened in a window: the window's number and its files' numbers
/// by name (the last of two of the same name).
fn opened_plans() -> (MailApp, Id, Opened, u64, std::collections::HashMap<String, usize>) {
    let (mut app, id, opened) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    let window = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    let (_, message, _) = crate::windows::file_attachment(&app, &json!({"window": window, "index": 0})).unwrap();
    let files = message.listed_attachments().map(|(i, a)| (a.name.clone(), i)).collect();
    (app, id, opened, window, files)
}

#[test]
fn a_message_stored_as_message_eml_is_shown_by_its_subject_read_once() {
    let (mut app, id, _) = app(Attachment::new("message.eml", "message/rfc822", forwarded("Site visit, 3 March", &[])));
    let shown = |app: &mut MailApp| {
        let a = app.session.mailbox.message(id).unwrap().attachments[0].clone();
        crate::attached_files::shown_name(app, id, 0, &a)
    };
    assert_eq!(shown(&mut app), "Site visit, 3 March.eml");
    assert_eq!(shown(&mut app), "Site visit, 3 March.eml");
    assert_eq!(app.attached_names.len(), 1, "read once for its bytes");
    // Shown so, saved so, and not written back.
    assert_eq!(app.execute("mail.saveAttachment", json!({"id": id, "index": 0})).unwrap()["name"], "Site visit, 3 March.eml");
    assert_eq!(app.session.mailbox.message(id).unwrap().attachments[0].name, "message.eml");
    // One named by its sender, and a file that isn't a message, go by their names, unread.
    for (name, mime) in [("Plans.eml", "message/rfc822"), ("message.eml", "text/plain")] {
        app.session.mailbox.message_mut(id).unwrap().attachments[0] = Attachment::new(name, mime, forwarded("Other", &[]));
        assert_eq!(shown(&mut app), name);
    }
    assert_eq!(app.attached_names.len(), 1);
    // Bytes that aren't here: shown as named, and not asked for again while they are the same.
    let a = &mut app.session.mailbox.message_mut(id).unwrap().attachments[0];
    *a = Attachment::new("message.eml", "message/rfc822", Vec::new());
    (a.data, a.kept) = (Default::default(), Some(ContentRef { sha256: [7; 32], len: 10 }));
    assert_eq!(shown(&mut app), "message.eml");
    assert_eq!(shown(&mut app), "message.eml");
    assert_eq!(app.attached_names.len(), 2);
    // Once they are there and the mailbox has changed, they are read (CodeRabbit on #3115): shown
    // by the name it is saved under.
    app.session.mailbox.message_mut(id).unwrap().attachments[0].data = Arc::new(forwarded("Site visit, 4 March", &[]));
    assert_eq!(shown(&mut app), "message.eml", "not asked for in every frame");
    app.run("mail.flag", json!({"id": id})).unwrap();
    assert_eq!(shown(&mut app), "Site visit, 4 March.eml");
    assert_eq!(app.execute("mail.saveAttachment", json!({"id": id, "index": 0})).unwrap()["name"], "Site visit, 4 March.eml");
}

#[test]
fn an_attached_message_opens_in_a_window_of_mailcrafts_own() {
    // Named as it comes; under a bare subject, as #2167's was; and as `message.eml` stored before.
    for name in ["The plans.eml", "Отчет - Проект", "message.eml", "plans.exe"] {
        let (mut app, id, opened) = app(Attachment::new(name, "message/rfc822", plans()));
        let before = app.session.mailbox.messages.len();
        let r = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
        assert_eq!(r["opened"], true, "{name}: {r}");
        assert!(app.dialog.is_none(), "{name}: nothing is asked");
        assert!(opened.lock().unwrap().is_empty(), "{name}: never handed to another program");
        assert_eq!(file_windows(&app)[0]["id"], r["window"], "{name}");
        assert_eq!(shown(&app), ["The plans"], "{name}");
        assert_eq!(app.session.mailbox.messages.len(), before, "{name}: nothing is filed");
    }
}

/// Open With… (#288) is the owner's own choice of another program, so it hands the attached message
/// over, as a message's file whatever the sender named it; Open still shows it here.
#[test]
fn open_with_hands_an_attached_message_to_the_program_picked_as_a_message_file() {
    for (name, file) in [("The plans.eml", "The plans.eml"), ("message.eml", "The plans.eml"), ("plans.exe", "plans.exe.eml")] {
        let (mut app, id, opened) = app(Attachment::new(name, "message/rfc822", plans()));
        app.services.open_file_with = app.services.open_file.take();
        app.run("mail.openAttachmentWith", json!({"id": id, "index": 0})).unwrap();
        assert_eq!(*opened.lock().unwrap(), [(file.to_string(), plans())], "{name}");
        assert!(file_windows(&app).is_empty());
        app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
        assert_eq!((file_windows(&app).len(), opened.lock().unwrap().len()), (1, 1), "{name}");
    }
}

#[test]
fn a_message_attached_inside_an_attached_message_opens_in_a_window_too() {
    let (mut app, id, opened) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    let files = app.session.attached_files(id, 0).unwrap();
    let inner = files.iter().find(|f| f.mime == "message/rfc822").unwrap();
    assert_eq!(inner.name, "Drawings.eml");
    let r = app.run("mail.openAttachment", json!({"id": id, "index": 0, "inner": inner.inner})).unwrap();
    assert_eq!(r["opened"], true, "{r}");
    assert!(app.dialog.is_none() && opened.lock().unwrap().is_empty());
    assert_eq!(shown(&app), ["Drawings"]);
}

#[test]
fn a_file_of_the_window_opens_as_a_mailbox_attachment_does() {
    let (mut app, _, opened, window, files) = opened_plans();
    let at = |name: &str| json!({"window": window, "index": files[name]});
    // A PDF: handed over under its name.
    let r = app.run("ui.openWindowAttachment", at("plans.pdf")).unwrap();
    assert_eq!((&r["name"], &r["opened"]), (&json!("plans.pdf"), &json!(true)));
    assert_eq!(opened.lock().unwrap().last().unwrap(), &("plans.pdf".to_string(), b"%PDF-1.4 plans".to_vec()));
    // A web page: asked about first, opened on a yes.
    let params = at("plans.html");
    assert_eq!(app.run("ui.openWindowAttachment", params.clone()).unwrap()["pending"], "confirm");
    let Some(crate::dialogs::Dialog::Confirm { ask, .. }) = app.dialog.take() else { panic!("no question") };
    assert_eq!(opened.lock().unwrap().len(), 1, "not before the yes");
    crate::dialogs::go_ahead(&mut app, "ui.openWindowAttachment", crate::dialogs::answered(&params, &ask.with, None)).unwrap().unwrap();
    assert_eq!(opened.lock().unwrap().last().unwrap().0, "plans.html");
    // A program: refused, and nothing asked.
    assert!(app.run("ui.openWindowAttachment", at("setup.exe")).is_err());
    assert!(app.dialog.is_none());
    assert_eq!(opened.lock().unwrap().len(), 2);
    // Cleo's drawings: a window of their own, with nothing handed over.
    let r = app.run("ui.openWindowAttachment", at("Drawings.eml")).unwrap();
    assert!(r["window"].as_u64().is_some_and(|w| w != window), "{r}");
    assert_eq!(shown(&app), ["The plans", "Drawings"]);
    assert_eq!(opened.lock().unwrap().len(), 2);
}

#[test]
fn a_file_of_the_window_is_saved_as_a_mailbox_attachment_is() {
    let (mut app, _, _, window, files) = opened_plans();
    let dir = tempfile::tempdir().unwrap();
    let at = |name: &str| json!({"window": window, "index": files[name]});
    // To a path.
    let path = dir.path().join("plans.pdf");
    app.run("ui.saveWindowAttachment", json!({"window": window, "index": files["plans.pdf"], "path": path})).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.4 plans");
    // No dialog to ask where: its bytes, and the name to save them under (an attached message's
    // ends in .eml).
    let r = app.run("ui.saveWindowAttachment", at("Drawings.eml")).unwrap();
    assert_eq!(r["name"], "Drawings.eml");
    assert!(r["data"].as_str().is_some_and(|d| !d.is_empty()), "{r}");
    // `index` read as the engine reads a whole number (benandez on #3078): `2.0` is 2.
    let point = json!({"window": window, "index": files["Drawings.eml"] as f64});
    assert_eq!(app.run("ui.saveWindowAttachment", point).unwrap(), r);
    // Through the Save dialog.
    let answer = answering(&mut app);
    assert_eq!(app.run("ui.saveWindowAttachment", at("notes.txt")).unwrap()["pending"], "fileDialog");
    let chosen = dir.path().join("chosen.txt");
    answer.lock().unwrap().take().unwrap().send(Some(vec![chosen.display().to_string()])).unwrap();
    crate::files::poll(&mut app).unwrap().unwrap();
    assert_eq!(std::fs::read(&chosen).unwrap(), b"second");
    // All of them, into the folder the Folder dialog gives: numbered where two have one name.
    let folder = dir.path().join("all");
    std::fs::create_dir(&folder).unwrap();
    assert_eq!(app.run("ui.saveAllWindowAttachments", json!({"window": window})).unwrap()["pending"], "fileDialog");
    answer.lock().unwrap().take().unwrap().send(Some(vec![folder.display().to_string()])).unwrap();
    crate::files::poll(&mut app).unwrap().unwrap();
    assert_eq!(app.status_msg.as_ref().map(|(text, _)| text.as_str()), Some("Saved 6 attachments"));
    let mut saved: Vec<String> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    saved.sort();
    assert_eq!(saved, ["Drawings.eml", "notes (2).txt", "notes.txt", "plans.html", "plans.pdf", "setup.exe"]);
    assert_eq!(std::fs::read(folder.join("notes (2).txt")).unwrap(), b"second");
    // Again: never over the files that are there.
    let again = app.run("ui.saveAllWindowAttachments", json!({"window": window, "path": folder})).unwrap();
    assert_eq!(std::fs::read(folder.join("plans.pdf")).unwrap(), b"%PDF-1.4 plans", "{again}");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 12, "{again}");
}

/// A script that names no window means the one in front when it asks, not when the owner has picked
/// where (CodeRabbit on #3115): closed meanwhile, another window's file isn't saved under its name.
#[test]
fn a_save_holds_the_window_it_was_asked_in() {
    let (mut app, id, _, back, files) = opened_plans();
    let dir = tempfile::tempdir().unwrap();
    let answer = answering(&mut app);
    for (command, params) in [("ui.saveWindowAttachment", json!({"index": files["plans.pdf"]})), ("ui.saveAllWindowAttachments", json!({}))] {
        let front = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
        assert_ne!(front, back);
        assert_eq!(app.run(command, params).unwrap()["pending"], "fileDialog", "{command}");
        app.run("ui.closeWindow", json!({"window": front})).unwrap();
        let to = if command == "ui.saveWindowAttachment" { dir.path().join("plans.pdf") } else { dir.path().to_path_buf() };
        answer.lock().unwrap().take().unwrap().send(Some(vec![to.display().to_string()])).unwrap();
        assert!(crate::files::poll(&mut app).unwrap().is_err(), "{command}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "{command}");
    }
}

#[test]
fn the_window_commands_are_refused_once_the_window_is_closed_or_filed() {
    let (mut app, id, opened, window, files) = opened_plans();
    let dir = tempfile::tempdir().unwrap();
    // A Save dialog open when the window closes saves nothing.
    let answer = answering(&mut app);
    assert_eq!(app.run("ui.saveWindowAttachment", json!({"window": window, "index": files["plans.pdf"]})).unwrap()["pending"], "fileDialog");
    app.run("ui.closeWindow", json!({"window": window})).unwrap();
    let path = dir.path().join("plans.pdf");
    answer.lock().unwrap().take().unwrap().send(Some(vec![path.display().to_string()])).unwrap();
    assert!(crate::files::poll(&mut app).unwrap().is_err());
    assert!(!path.exists());
    for command in WINDOW_COMMANDS {
        assert!(app.execute(command, json!({"window": window, "index": 0, "path": dir.path()})).is_err(), "{command}");
    }
    // Filed: the window is about the mailbox's message now, whose own commands open its files.
    app.services.file_dialog = None;
    let window = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    let inbox = app.session.mailbox.inbox().unwrap();
    app.run("ui.moveWindowMessage", json!({"window": window, "folder": inbox})).unwrap();
    for command in WINDOW_COMMANDS {
        assert!(app.execute(command, json!({"window": window, "index": 0, "path": dir.path()})).is_err(), "{command}");
    }
    assert!(opened.lock().unwrap().is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn junk_parameters_are_refused_and_never_panic() {
    let (mut app, id, _, window, _) = opened_plans();
    let dir = tempfile::tempdir().unwrap();
    // A window that shows a message of the mailbox.
    let shows_mail = app.run("ui.openWindow", json!({"message": id})).unwrap()["window"].as_u64().unwrap();
    let junk = [
        json!({"window": window}),
        json!({"window": window, "index": 99}),
        json!({"window": window, "index": -1}),
        json!({"window": window, "index": u64::MAX}),
        json!({"window": window, "index": "0"}),
        json!({"window": window, "index": 1.5}),
        json!({"window": "1", "index": 0}),
        json!({"window": -1, "index": 0}),
        json!({"window": 1e300, "index": 0}),
        json!({"window": 987_654, "index": 0}),
        json!({"window": shows_mail, "index": 0}),
        json!({"window": [window], "index": 0}),
    ];
    for command in ["ui.openWindowAttachment", "ui.saveWindowAttachment"] {
        for p in &junk {
            let p = {
                let mut p = p.clone();
                p["path"] = json!(dir.path().join("x"));
                p
            };
            assert!(app.execute(command, p.clone()).is_err(), "{command} {p}");
        }
        assert!(app.execute(command, json!(null)).is_err() && app.execute(command, json!([1])).is_err(), "{command}");
    }
    for p in junk.iter().skip(6) {
        assert!(app.execute("ui.saveAllWindowAttachments", json!({"window": p["window"], "path": dir.path()})).is_err(), "{p}");
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn only_so_many_windows_open_from_attached_messages() {
    let (mut app, id, opened) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    for _ in 0..crate::windows::MAX_WINDOWS {
        app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
    }
    assert!(app.run("mail.openAttachment", json!({"id": id, "index": 0})).is_err());
    assert_eq!(file_windows(&app).len(), crate::windows::MAX_WINDOWS);
    assert!(opened.lock().unwrap().is_empty(), "never handed over instead");
}

/// #3206: a window whose message is gone leaves its place to an attached message's, though no frame
/// was drawn since.
#[test]
fn windows_whose_message_is_gone_dont_keep_an_attached_message_from_opening() {
    let (mut app, id, _) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    let gone = app.session.mailbox.message(id).unwrap().clone();
    let gone = app.session.mailbox.add_message(Message { id: 0, message_id: "gone@example.org".into(), ..gone }).unwrap();
    app.run("ui.openWindow", json!({"message": gone})).unwrap();
    for _ in 1..crate::windows::MAX_WINDOWS {
        app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
    }
    assert!(app.run("mail.openAttachment", json!({"id": id, "index": 0})).is_err(), "no room while it is there");
    app.session.mailbox.messages.remove(&gone);
    app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
    assert_eq!(file_windows(&app).len(), crate::windows::MAX_WINDOWS);
}

#[test]
fn the_window_commands_are_the_owners_alone() {
    for command in WINDOW_COMMANDS {
        assert_eq!(agent::access(command), Some(Access::Never), "{command}");
        assert!(crate::UI_COMMANDS.iter().any(|c| c.0 == command && c.3.ends_with("Never for an agent")), "{command}");
    }
}

/// malard on #3115: two attached messages with one subject read alike, so they are numbered on
/// their chips, as they are saved: `Site visit.eml`, then `Site visit (2).eml`. One stored as
/// `message.eml` counts by its subject; the case of a name is no difference.
#[test]
fn attached_messages_that_read_alike_are_numbered_where_shown_and_saved() {
    let (mut app, id, _) = app(Attachment::new("message.eml", "message/rfc822", forwarded("Site visit", &[])));
    let more = [
        Attachment::new("cover.pdf", "application/pdf", b"%PDF-1.4 cover".to_vec()),
        Attachment::new("Site visit.eml", "message/rfc822", forwarded("Site visit", &[])),
        Attachment::new("site visit.eml", "message/rfc822", forwarded("Site visit", &[])),
        Attachment::new("Other.eml", "message/rfc822", forwarded("Other", &[])),
    ];
    app.session.mailbox.message_mut(id).unwrap().attachments.extend(more);
    let m = app.session.mailbox.message(id).unwrap().clone();
    let files: Vec<(usize, &Attachment)> = m.listed_attachments().collect();
    let names = crate::attached_files::message_names(&mut app, &m, &files);
    let expected = [(0, "Site visit.eml"), (2, "Site visit (2).eml"), (3, "site visit (3).eml"), (4, "Other.eml")];
    for (index, name) in expected {
        assert_eq!(names.get(&index).map(String::as_str), Some(name), "{names:?}");
        assert_eq!(app.execute("mail.saveAttachment", json!({"id": id, "index": index})).unwrap()["name"], name);
    }
    assert!(!names.contains_key(&1), "a file that isn't a message keeps its name");
    let all = app.execute("mail.saveAllAttachments", json!({"id": id})).unwrap();
    let saved: Vec<&str> = all["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(saved, ["Site visit.eml", "cover.pdf", "Site visit (2).eml", "site visit (3).eml", "Other.eml"]);
    // In a message-file window too: two attached messages there with no names of their own.
    let twice = forwarded("Fw: two visits", &[("", "message/rfc822", DRAWINGS), ("", "message/rfc822", DRAWINGS)]);
    app.session.mailbox.message_mut(id).unwrap().attachments[1] = Attachment::new("Two visits.eml", "message/rfc822", twice);
    let window = app.run("mail.openAttachment", json!({"id": id, "index": 1})).unwrap()["window"].as_u64().unwrap();
    let at = |index: usize| json!({"window": window, "index": index});
    assert_eq!(app.run("ui.saveWindowAttachment", at(0)).unwrap()["name"], "Drawings.eml");
    assert_eq!(app.run("ui.saveWindowAttachment", at(1)).unwrap()["name"], "Drawings (2).eml");
    let all = app.run("ui.saveAllWindowAttachments", json!({"window": window})).unwrap();
    let saved: Vec<&str> = all["files"].as_array().unwrap().iter().filter_map(|f| f["name"].as_str()).collect();
    assert_eq!(saved, ["Drawings.eml", "Drawings (2).eml"]);
}

/// A message `levels` attached messages deep: each level carries the next, down to Cleo's
/// drawings, each with a boundary of its own.
fn nested(levels: usize) -> Vec<u8> {
    let mut m = DRAWINGS.to_string();
    for n in 1..=levels {
        m = format!(
            "From: Bo Brandt <bo@example.org>\r\nSubject: Level {n}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b{n}\"\r\n\r\n--b{n}\r\nContent-Type: text/plain\r\n\r\nInside.\r\n--b{n}\r\nContent-Type: message/rfc822\r\nContent-Disposition: attachment\r\n\r\n{m}\r\n--b{n}--\r\n"
        );
    }
    m.into_bytes()
}

/// malard on #3115: a window opened from an attached message holds its message in memory, and a
/// message can carry another, and that one another: they open so many deep, and no more.
#[test]
fn attached_messages_open_in_windows_so_many_deep_and_no_more() {
    let (mut app, id, opened) = app(Attachment::new("Level 12.eml", "message/rfc822", nested(12)));
    let mut window = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    for depth in 2..=crate::windows::MAX_FILE_DEPTH {
        window = app.run("ui.openWindowAttachment", json!({"window": window, "index": 0})).unwrap()["window"].as_u64().unwrap();
        assert_eq!(app.windows.file_depth(window), depth);
    }
    let e = app.run("ui.openWindowAttachment", json!({"window": window, "index": 0})).unwrap_err();
    assert!(e.contains("inside too many others"), "{e}");
    assert_eq!(file_windows(&app).len(), crate::windows::MAX_FILE_DEPTH);
    // It can still be saved, and the saved file opened from there.
    assert_eq!(app.run("ui.saveWindowAttachment", json!({"window": window, "index": 0})).unwrap()["name"], "Level 4.eml");
    assert!(opened.lock().unwrap().is_empty(), "never handed over instead");
}

/// malard on #3115: the message windows hold so much in all, 256 MB, and no more; closing one
/// makes room. (Zeroed bytes: the system gives them without using memory until they are read.)
#[test]
fn message_windows_hold_so_much_in_all_and_no_more() {
    let (mut app, _, _) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    let message = Arc::new(Message::default());
    let bytes = |n: usize| Arc::new(vec![0u8; n]);
    let first = app.windows.add_file(message.clone(), bytes(200 << 20), 1).unwrap();
    let e = app.windows.add_file(message.clone(), bytes(57 << 20), 1).unwrap_err();
    assert!(e.contains("hold too much"), "{e}");
    app.windows.add_file(message.clone(), bytes(56 << 20), 1).unwrap();
    assert_eq!(crate::windows::MAX_FILE_HELD, 256 << 20);
    assert!(app.windows.add_file(message.clone(), bytes(1), 1).is_err());
    app.run("ui.closeWindow", json!({"window": first})).unwrap();
    app.windows.add_file(message, bytes(57 << 20), 1).unwrap();
}

/// CodeRabbit on #3115: Save All Attachments in a message-file window, its folder picked, says how
/// many files it saved, and that some may be missing from a message past the reader's limits (#3139).
#[test]
fn the_windows_save_all_says_when_files_may_be_missing() {
    let many: Vec<(&str, &str, &str)> = vec![("", "message/rfc822", DRAWINGS); 1100];
    let (mut app, id, _) = app(Attachment::new("The plans.eml", "message/rfc822", forwarded("The plans", &many)));
    let window = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    let (_, message) = crate::windows::file_window(&app, &json!({"window": window})).unwrap();
    assert!(message.parts_cut);
    let (dir, answer) = (tempfile::tempdir().unwrap(), answering(&mut app));
    app.run("ui.saveAllWindowAttachments", json!({"window": window})).unwrap();
    answer.lock().unwrap().take().unwrap().send(Some(vec![dir.path().display().to_string()])).unwrap();
    let saved = crate::files::poll(&mut app).unwrap().unwrap()["saved"].as_u64().unwrap();
    assert_eq!(saved, message.listed_attachments().count() as u64);
    let said = app.status_msg.as_ref().map(|(text, _)| text.clone()).unwrap();
    assert_eq!(said, format!("Saved {saved} attachments The message has more parts than MailCraft reads: some files may be missing."));
}

/// CodeRabbit on #3115: the names of every message in view stay read, however many there are: with
/// room for fewer, they would push one another out and be read again in every frame. Past the most
/// that can be in view, other messages' names go, never those of the message being shown.
#[test]
fn the_names_in_view_are_read_once_however_many_there_are() {
    let (mut app, first, _) = app(Attachment::new("message.eml", "message/rfc822", DRAWINGS.into()));
    let stored = vec![app.session.mailbox.message(first).unwrap().attachments[0].clone(); 300];
    app.session.mailbox.message_mut(first).unwrap().attachments = stored;
    let copy = app.session.mailbox.message(first).unwrap().clone();
    let second = app.session.mailbox.add_message(Message { id: 0, message_id: "second@example.org".into(), ..copy }).unwrap();
    let show = |app: &mut MailApp, id: Id| {
        let m = app.session.mailbox.message(id).unwrap().clone();
        let files: Vec<(usize, &Attachment)> = m.listed_attachments().collect();
        let names = crate::attached_files::message_names(app, &m, &files);
        assert_eq!((names.len(), names[&0].as_str(), names[&299].as_str()), (300, "Drawings.eml", "Drawings (300).eml"));
    };
    show(&mut app, first);
    show(&mut app, second);
    assert_eq!(app.attached_names.len(), 600, "both messages' names are kept");
    // Full of other messages' names: those go.
    let held = crate::attached_files::Bytes::Held { at: 0, len: 0 };
    let others = (0..crate::attached_files::MAX_NAMES).map(|n| ((0, 987_654, n, held), Ok(None)));
    app.attached_names = others.collect();
    show(&mut app, first);
    assert_eq!(app.attached_names.len(), 300);
    assert!(app.attached_names.keys().all(|(_, message, _, _)| *message == first));
}

/// CodeRabbit on #3115: what runs inside a window while the windows are laid out finds as little
/// room as between two frames: an attached message is refused, never said to be open and dropped.
#[test]
fn the_windows_being_laid_out_count_against_the_bounds() {
    let (mut app, id, _) = app(Attachment::new("The plans.eml", "message/rfc822", plans()));
    let open = |app: &mut MailApp| app.run("mail.openAttachment", json!({"id": id, "index": 0}));
    // As many windows as there may be.
    for _ in 0..crate::windows::MAX_WINDOWS {
        open(&mut app).unwrap();
    }
    let e = crate::windows::while_laid_out(&mut app, open).unwrap_err();
    assert!(e.contains("Too many windows"), "{e}");
    assert_eq!(file_windows(&app).len(), crate::windows::MAX_WINDOWS);
    // As much as they may hold.
    app.run("ui.closeWindow", json!({"all": true})).unwrap();
    app.windows.add_file(Arc::new(Message::default()), Arc::new(vec![0u8; crate::windows::MAX_FILE_HELD]), 1).unwrap();
    let e = crate::windows::while_laid_out(&mut app, open).unwrap_err();
    assert!(e.contains("hold too much"), "{e}");
    assert_eq!(file_windows(&app).len(), 1);
    // Room for it: it opens.
    app.run("ui.closeWindow", json!({"all": true})).unwrap();
    open(&mut app).unwrap();
    crate::windows::while_laid_out(&mut app, open).unwrap();
}

/// CodeRabbit on #3115: a command that names no window is about the one in front when it is given.
/// What is asked before it is done (where to save, whether to open) stays about that window: with
/// another in front by then it is still its files, and closed meanwhile, nothing is done, though
/// another message-file window is there.
#[test]
fn what_is_asked_about_a_window_stays_about_that_window() {
    let (mut app, id, opened, behind, files) = opened_plans();
    let answer = answering(&mut app);
    let front = |app: &mut MailApp| app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    for (command, params, whole, saves) in [
        ("ui.saveWindowAttachment", json!({"index": files["plans.pdf"]}), false, 1),
        ("ui.saveAllWindowAttachments", json!({}), true, files.len() + 1),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = if whole { dir.path().display().to_string() } else { dir.path().join("plans.pdf").display().to_string() };
        let reply = |app: &mut MailApp| {
            answer.lock().unwrap().take().unwrap().send(Some(vec![path.clone()])).unwrap();
            crate::files::poll(app).unwrap()
        };
        let saved = || std::fs::read_dir(dir.path()).unwrap().count();
        // Closed before the answer: nothing is saved from the one behind.
        let window = front(&mut app);
        assert_eq!(app.run(command, params.clone()).unwrap()["pending"], "fileDialog");
        app.run("ui.closeWindow", json!({"window": window})).unwrap();
        let e = reply(&mut app).unwrap_err();
        assert!(e.contains("No window shows a message file"), "{command}: {e}");
        assert_eq!(saved(), 0, "{command}");
        // Answered with another in front, Cleo's, which has no files: it is this one's that are saved.
        let window = front(&mut app);
        assert_eq!(app.run(command, params.clone()).unwrap()["pending"], "fileDialog");
        let cleo = app.run("ui.openWindowAttachment", json!({"window": window, "index": files["Drawings.eml"]})).unwrap()["window"].clone();
        reply(&mut app).unwrap();
        assert_eq!(saved(), saves, "{command}");
        assert_eq!(std::fs::read(dir.path().join("plans.pdf")).unwrap(), b"%PDF-1.4 plans", "{command}");
        for opened in [cleo, json!(window)] {
            app.run("ui.closeWindow", json!({"window": opened})).unwrap();
        }
    }
    // The question before a web page opens, likewise.
    let window = front(&mut app);
    let page = json!({"index": files["plans.html"]});
    let ask = crate::dialogs::confirmation(&app, "ui.openWindowAttachment", &page).unwrap();
    assert_eq!(ask.with, json!({"confirmed": true, "window": window}));
    app.run("ui.closeWindow", json!({"window": window})).unwrap();
    let yes = json!({"index": files["plans.html"], "confirmed": true, "window": window});
    assert!(app.execute("ui.openWindowAttachment", yes).is_err());
    assert!(opened.lock().unwrap().is_empty());
    assert_eq!(file_windows(&app).iter().map(|w| w["id"].as_u64().unwrap()).collect::<Vec<_>>(), [behind]);
}

/// One frame in which window `window` of the system has the keyboard (none: the main window has).
fn keyboard_in(app: &mut MailApp, window: Option<u64>) {
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    egui::Context::set_immediate_viewport_renderer(|ctx, mut viewport| {
        let mut input = egui::RawInput { viewport_id: viewport.ids.this, ..Default::default() };
        input.viewports.insert(viewport.ids.this, Default::default());
        ctx.run_ui(input, |ui| (viewport.viewport_ui_cb)(ui)).drop_without_applying_deltas();
    });
    let numbers: Vec<u64> = crate::windows::inspect(app).as_array().unwrap().iter().map(|w| w["id"].as_u64().unwrap()).collect();
    let mut input = egui::RawInput::default();
    input.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(window.is_none());
    for (viewport, number) in crate::windows::viewports(app).into_iter().zip(numbers) {
        input.viewports.entry(viewport).or_default().focused = Some(window == Some(number));
    }
    ctx.run_ui(input, |ui| crate::windows::show(app, ui.ctx())).drop_without_applying_deltas();
}

/// CodeRabbit on #3115: the message-file window in front is the one the owner was in last, though
/// the main window has the keyboard since, or another was opened before it; one opened after that
/// is in front of it, and once it is closed, another is.
#[test]
fn the_window_in_front_is_the_one_used_last() {
    let (mut app, id, _, first, _) = opened_plans();
    let front = |app: &MailApp| crate::windows::file_window(app, &json!({})).unwrap().0;
    let open = |app: &mut MailApp| app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    let second = open(&mut app);
    keyboard_in(&mut app, Some(second));
    assert_eq!(front(&app), second);
    keyboard_in(&mut app, Some(first));
    assert_eq!(front(&app), first);
    keyboard_in(&mut app, None);
    assert_eq!(front(&app), first, "the main window has the keyboard");
    // What is asked for there is about it, also from a script whose params are no object.
    let answer = answering(&mut app);
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(app.run("ui.saveAllWindowAttachments", json!([])).unwrap()["pending"], "fileDialog");
    let third = open(&mut app);
    assert_eq!(front(&app), third);
    app.run("ui.closeWindow", json!({"window": first})).unwrap();
    answer.lock().unwrap().take().unwrap().send(Some(vec![dir.path().display().to_string()])).unwrap();
    assert!(crate::files::poll(&mut app).unwrap().is_err(), "its window is closed");
    assert_eq!(app.run("ui.saveAllWindowAttachments", json!([])).unwrap()["pending"], "fileDialog");
    answer.lock().unwrap().take().unwrap().send(Some(vec![dir.path().display().to_string()])).unwrap();
    assert_eq!(crate::files::poll(&mut app).unwrap().unwrap()["path"], dir.path().display().to_string(), "into the folder picked");
    app.run("ui.closeWindow", json!({"window": third})).unwrap();
    assert_eq!(front(&app), second);
}

/// CodeRabbit on #3115: where the windows are inside the main one (a browser), the one in front is
/// the one last clicked, and stays it when the main window is clicked.
#[test]
fn a_window_inside_the_main_one_is_in_front_once_it_is_clicked() {
    use crate::people_view::testing::click;
    let (app, id, _, first, _) = opened_plans();
    let mut h = crate::testing::TestWindow::new(1280.0, 800.0).show(app);
    let second = h.state_mut().run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    h.run_steps(3);
    let front = |h: &egui_kittest::Harness<'_, MailApp>| crate::windows::file_window(h.state(), &json!({})).unwrap().0;
    assert_eq!(front(&h), second, "the one opened last");
    let area = |h: &egui_kittest::Harness<'_, MailApp>, id: u64| h.ctx.memory(|m| m.area_rect(crate::windows::embedded_layer(id).id)).unwrap();
    // (The second one lies a little below and to the right: the first one's title is in sight.)
    let title = area(&h, first).min + egui::vec2(60.0, 10.0);
    assert!(!area(&h, second).contains(title));
    click(&mut h, title, egui::PointerButton::Primary, 1);
    assert_eq!(crate::keys::active(&h.ctx), crate::windows::embedded_layer(first), "the click was on the first one");
    assert_eq!(front(&h), first);
    let main = egui::pos2(1270.0, 790.0);
    assert!(![first, second].iter().any(|id| area(&h, *id).contains(main)));
    click(&mut h, main, egui::PointerButton::Primary, 1);
    assert!(![first, second].iter().any(|id| crate::keys::active(&h.ctx) == crate::windows::embedded_layer(*id)), "the main window is active");
    assert_eq!(front(&h), first, "it stays in front of the other");
}

/// CodeRabbit on #3115: with no message-file window to save from (none is open, or the one named
/// is closed), no folder is asked for: one opened before the answer would be taken for it.
#[test]
fn no_folder_is_asked_for_without_a_window_to_save_from() {
    let (mut app, id, _, window, files) = opened_plans();
    let answer = answering(&mut app);
    app.run("ui.closeWindow", json!({"window": window})).unwrap();
    let one = json!({"window": window, "index": files["plans.pdf"]});
    let asks = [("ui.saveAllWindowAttachments", json!({"window": window})), ("ui.saveWindowAttachment", one)];
    let unnamed = [("ui.saveAllWindowAttachments", json!({})), ("ui.saveAllWindowAttachments", json!([]))];
    for (command, params) in asks.iter().chain(&unnamed) {
        assert_eq!(app.run(command, params.clone()).unwrap_err(), "No window shows a message file", "{command} {params}");
    }
    // Another one open isn't taken for the one named either.
    app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap();
    for (command, params) in &asks {
        assert_eq!(app.run(command, params.clone()).unwrap_err(), "No window shows a message file", "{command} {params}");
    }
    assert!(answer.lock().unwrap().is_none(), "nothing was asked");
}

/// #2167 asks for `message/global` too, a message whose headers may be in UTF-8 (RFC 6532): it
/// opens in a window, inside another attached message as well, and is saved as a message's file.
#[test]
fn an_attached_message_with_utf8_headers_opens_in_a_window_too() {
    let inner = forwarded("Fw: Отчет", &[("Проект", "message/global", DRAWINGS)]);
    let (mut app, id, opened) = app(Attachment::new("Отчет - Проект", "message/global", inner));
    assert!(crate::dialogs::confirmation(&app, "mail.openAttachment", &json!({"id": id, "index": 0})).is_none());
    let window = app.run("mail.openAttachment", json!({"id": id, "index": 0})).unwrap()["window"].as_u64().unwrap();
    app.run("mail.openAttachment", json!({"id": id, "index": 0, "inner": 0})).unwrap();
    app.run("ui.openWindowAttachment", json!({"window": window, "index": 0})).unwrap();
    assert_eq!(shown(&app), ["Fw: Отчет", "Drawings", "Drawings"]);
    assert!(opened.lock().unwrap().is_empty());
    assert_eq!(app.execute("mail.saveAttachment", json!({"id": id, "index": 0})).unwrap()["name"], "Отчет - Проект.eml");
    assert_eq!(app.run("ui.saveWindowAttachment", json!({"window": window, "index": 0})).unwrap()["name"], "Проект.eml");
}

/// CodeRabbit on #3115: the Save dialog for a message inside an attached message suggests the name
/// it is saved under, short enough for a folder.
#[test]
fn the_save_dialog_suggests_a_name_a_folder_takes_for_a_message_inside() {
    let long = forwarded(&"\u{1f4d0}".repeat(80), &[]);
    let inner = String::from_utf8(long).unwrap();
    let (mut app, id, _) = app(Attachment::new("Fw.eml", "message/rfc822", forwarded("Fw", &[("", "message/global", &inner)])));
    let asked: Arc<Mutex<Vec<String>>> = Default::default();
    let names = asked.clone();
    app.services.file_dialog = Some(Box::new(move |request| {
        if let crate::FileDialogRequest::Save { name } = request {
            names.lock().unwrap().push(name);
        }
        std::sync::mpsc::channel().1
    }));
    app.run("mail.saveAttachment", json!({"id": id, "index": 0, "inner": 0})).unwrap();
    assert_eq!(*asked.lock().unwrap(), [format!("{}.eml", "\u{1f4d0}".repeat(50))]);
}
