// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #288: Open With… on an attachment, and Open and Open With… on a picture a message shows in its
//! text. The entries are there only where the host can ask the system for a program; what is opened
//! goes through the same checks as Open; no agent can ask for any of it.
//!
//! The people, addresses and files are invented.

use std::sync::{Arc, Mutex};

use egui::{PointerButton, accesskit::Role};
use egui_kittest::kittest::{NodeT, Queryable};
use mailcraft_model::Attachment;
use serde_json::json;

use crate::people_view::testing::{self, Window, click};
use crate::reading::attachment_key;

/// A message of the sample mailbox that carries a file.
const A: u64 = 13;

type Seen = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// The sample mailbox with `A` in the reading pane holding `files`, and a host that notes what it
/// is asked to open with the computer's program (`.0`) and with one the owner picks (`.1`, when
/// `with`).
fn window(files: &[&str], with: bool) -> (Window, Seen, Seen) {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    app.session.mailbox.message_mut(A).unwrap().attachments =
        files.iter().enumerate().map(|(i, n)| Attachment::new(*n, "application/pdf", format!("a{i}").into_bytes())).collect();
    let (plain, picked): (Seen, Seen) = Default::default();
    let sink = plain.clone();
    app.services.open_file = Some(Box::new(move |name, bytes| {
        sink.lock().unwrap().push((name.to_string(), bytes.to_vec()));
        Ok(())
    }));
    if with {
        let sink = picked.clone();
        app.services.open_file_with = Some(Box::new(move |name, bytes| {
            sink.lock().unwrap().push((name.to_string(), bytes.to_vec()));
            Ok(())
        }));
    }
    app.run("mail.select", json!({"id": A})).unwrap();
    h.run_steps(5);
    (h, plain, picked)
}

fn seen(s: &Seen) -> Vec<(String, Vec<u8>)> {
    s.lock().unwrap().clone()
}

/// The menu entries labelled `entry`.
fn entry_nodes<'a>(h: &'a Window, entry: &'a str) -> impl Iterator<Item = egui_kittest::Node<'a>> + 'a {
    h.query_all_by_label_contains(entry)
        .filter(move |n| n.accesskit_node().role() == Role::Button && n.accesskit_node().label().is_some_and(|l| l.trim() == entry))
}

fn open_menu(h: &mut Window) {
    let at = h.state().hit.rect_in(0, "attachmentMenu", attachment_key(A, 0)).expect("the ▾ of the chip").center();
    click(h, at, PointerButton::Primary, 1);
}

/// The bytes of a picture as far as the window checks them: a PNG's signature and its header.
fn png() -> Vec<u8> {
    let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
    b.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    b
}

#[test]
fn an_attachment_menu_offers_open_with_only_where_the_host_can_ask_the_system() {
    let (mut h, _, _) = window(&["notes.pdf"], false);
    open_menu(&mut h);
    assert!(entry_nodes(&h, "Open").next().is_some());
    assert!(entry_nodes(&h, "Open With…").next().is_none(), "no window to pick a program in, no entry");
    let (mut h, _, _) = window(&["notes.pdf"], true);
    open_menu(&mut h);
    assert!(entry_nodes(&h, "Open With…").next().is_some());
}

#[test]
fn open_with_hands_the_file_to_the_window_that_picks_the_program_and_not_to_the_default_one() {
    let (mut h, plain, picked) = window(&["notes.pdf"], true);
    open_menu(&mut h);
    let at = entry_nodes(&h, "Open With…").next().unwrap().rect().center();
    click(&mut h, at, PointerButton::Primary, 1);
    h.run_steps(3);
    assert_eq!(seen(&picked), vec![("notes.pdf".to_string(), b"a0".to_vec())], "{:?}", h.state().last_error);
    assert!(seen(&plain).is_empty());
}

#[test]
fn open_with_is_held_to_the_checks_open_is() {
    let (mut h, _, picked) = window(&["setup.exe", "report.docm", "ok.pdf"], true);
    let app = h.state_mut();
    // A program is never opened, with or without a choice of program.
    assert!(app.run("mail.openAttachmentWith", json!({"id": A, "index": 0})).is_err());
    // A file that can carry macros is asked about first: nothing is handed over before a yes.
    let _ = app.run("mail.openAttachmentWith", json!({"id": A, "index": 1}));
    assert!(seen(&picked).is_empty());
    assert!(app.run("mail.openAttachmentWith", json!({"id": A, "index": 2})).is_ok());
    assert_eq!(seen(&picked).len(), 1);
}

#[test]
fn where_the_system_has_no_window_for_it_nothing_is_opened_and_the_owner_is_told() {
    let (mut h, plain, _) = window(&["notes.pdf"], false);
    let app = h.state_mut();
    let why = app.run("mail.openAttachmentWith", json!({"id": A, "index": 0})).unwrap_err();
    assert!(why.contains("no window"), "{why}");
    let why = app.run("ui.openPicture", json!({"data": mailcraft_engine::cmd::base64_encode(&png()), "with": true})).unwrap_err();
    assert!(why.contains("no window"), "{why}");
    assert!(seen(&plain).is_empty(), "the default program is not started instead");
}

#[test]
fn a_picture_is_opened_as_a_picture_by_its_own_bytes() {
    let (mut h, plain, picked) = window(&["notes.pdf"], true);
    let app = h.state_mut();
    let data = mailcraft_engine::cmd::base64_encode(&png());
    app.run("ui.openPicture", json!({"data": &data})).unwrap();
    assert_eq!(seen(&plain), vec![("picture.png".to_string(), png())]);
    app.run("ui.openPicture", json!({"data": &data, "with": true})).unwrap();
    assert_eq!(seen(&picked), vec![("picture.png".to_string(), png())]);
    // Bytes that are not a picture are refused, whatever the owner asked for.
    let junk = mailcraft_engine::cmd::base64_encode(b"MZ\x90\x00 a program");
    assert!(app.run("ui.openPicture", json!({"data": junk})).is_err());
    assert!(app.run("ui.openPicture", json!({"data": "not base64!"})).is_err());
    assert!(app.run("ui.openPicture", json!({})).is_err());
    assert_eq!((seen(&plain).len(), seen(&picked).len()), (1, 1));
}

#[test]
fn no_agent_can_ask_for_any_of_it() {
    for id in ["mail.openAttachmentWith", "ui.openPicture"] {
        assert_eq!(mailcraft_engine::agent::access(id), Some(mailcraft_engine::agent::Access::Never), "{id}");
    }
}

/// A question about a file of the message in view, answered once another message is selected,
/// still opens the file of the message it was asked about.
#[test]
fn the_question_about_a_file_keeps_the_message_it_was_asked_about() {
    for id in ["mail.openAttachment", "mail.openAttachmentWith"] {
        let (h, _, _) = window(&["plan.docm"], true);
        let app = h.state();
        let reading = app.session.reading().unwrap();
        let pinned = crate::dialogs::pin_targets(app, id, json!({"index": 0}));
        assert_eq!(pinned, json!({"index": 0, "id": reading}), "{id}");
        // Named, the message is the caller's to name.
        assert_eq!(crate::dialogs::pin_targets(app, id, json!({"index": 0, "id": 7})), json!({"index": 0, "id": 7}), "{id}");
    }
}

/// An Encrypted message (S/MIME, invented) added to the window's mailbox; its id.
fn encrypted(h: &mut Window) -> u64 {
    let bytes = b"From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Vault\r\nMIME-Version: 1.0\r\nContent-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=smime.p7m\r\n\r\nMA8GCSqGSIb3DQEHA6ACMAA=\r\n";
    let app = h.state_mut();
    let mut m = mailcraft_mime_model::parse_fetched(bytes);
    m.folder = app.session.mailbox.inbox().unwrap();
    app.session.mailbox.add_message(m).unwrap()
}

/// A picture of an Encrypted message is shown decrypted, and opening it leaves a decrypted copy on
/// disk: the owner is asked first, with Open and with Open With…, and nothing is handed over
/// before the yes, by any route.
#[test]
fn a_picture_of_an_encrypted_message_is_asked_about_first() {
    let (mut h, plain, picked) = window(&["notes.pdf"], true);
    let id = encrypted(&mut h);
    let app = h.state_mut();
    let data = mailcraft_engine::cmd::base64_encode(&png());
    for with in [false, true] {
        let p = json!({"id": id, "data": &data, "with": with});
        let ask = crate::dialogs::confirmation(app, crate::attachment_open::OPEN_PICTURE, &p).expect("asked first");
        assert!(ask.text.contains("decrypted copy"), "{}", ask.text);
        assert_eq!(app.run(crate::attachment_open::OPEN_PICTURE, p.clone()).unwrap()["pending"], "confirm");
        app.set_dialog(None);
        // A caller that goes round the question is refused, and says so.
        let why = app.execute(crate::attachment_open::OPEN_PICTURE, p.clone()).unwrap_err();
        assert!(why.contains("asked about first"), "{why}");
        assert_eq!(seen(&plain).len() + seen(&picked).len(), usize::from(with), "nothing before the yes");
        let mut yes = p.clone();
        yes["confirmed"] = json!(true);
        app.execute(crate::attachment_open::OPEN_PICTURE, yes).unwrap();
    }
    assert_eq!((seen(&plain).len(), seen(&picked).len()), (1, 1));
    // A message named wrongly is asked about too; a picture of any other message is not.
    assert!(crate::dialogs::confirmation(app, crate::attachment_open::OPEN_PICTURE, &json!({"id": "x", "data": &data})).is_some());
    assert!(crate::dialogs::confirmation(app, crate::attachment_open::OPEN_PICTURE, &json!({"id": A, "data": &data})).is_none());
}

/// A picture that can't be opened says why in a box, as a draft's attachment does, not only in the
/// status bar; a refusal of the parameters stays quiet.
#[test]
fn a_picture_that_cannot_be_opened_says_why_in_a_box() {
    assert!(crate::refusal_worth_a_box(crate::attachment_open::OPEN_PICTURE, "that is not a PNG, JPEG, GIF or WebP picture"));
    assert!(crate::refusal_worth_a_box(crate::attachment_open::OPEN_DRAFT, "The draft isn't open any more"));
    assert!(!crate::refusal_worth_a_box(crate::attachment_open::OPEN_PICTURE, "bad parameters: `data` is the picture's bytes as base64"));
}

/// The yes to a question about a file is bound to that file: if one before it is removed while the
/// question is open, the file now at its place is not opened under the question asked about another.
#[test]
fn the_yes_to_a_file_opens_only_the_file_asked_about() {
    for id in ["mail.openAttachment", "mail.openAttachmentWith"] {
        let (mut h, plain, picked) = window(&["first.docm", "second.docm"], true);
        let app = h.state_mut();
        let ask = crate::dialogs::confirmation(app, id, &json!({"id": A, "index": 0})).expect("asked first");
        let mut yes = json!({"id": A, "index": 0});
        for (k, v) in ask.with.as_object().unwrap() {
            yes[k] = v.clone();
        }
        app.session.mailbox.message_mut(A).unwrap().attachments.remove(0);
        let why = app.execute(id, yes.clone()).unwrap_err();
        assert!(why.contains("changed since"), "{id}: {why}");
        assert!(seen(&plain).is_empty() && seen(&picked).is_empty(), "{id}");
        // Asked about the file that is there, the yes opens it.
        let ask = crate::dialogs::confirmation(app, id, &json!({"id": A, "index": 0})).unwrap();
        for (k, v) in ask.with.as_object().unwrap() {
            yes[k] = v.clone();
        }
        app.execute(id, yes).unwrap();
        assert_eq!(seen(&plain).len() + seen(&picked).len(), 1, "{id}");
    }
}
