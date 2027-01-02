// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What Empty Folder and Delete Folder ask before they go ahead: whenever anything goes for good,
//! folders alone too (#3342), saying whether it goes for good or to Deleted Items (#3363) and how
//! much; and the owner's yes takes only what the question counted.

use egui::PointerButton;
use mailcraft_model::{Account, AccountKind, FolderKind, Id, Message};
use serde_json::json;

use crate::MailApp;
use crate::dialogs::{Dialog, confirmation};
use crate::people_view::testing;

/// The question about `command` on `folder`, when there is one.
fn asked(app: &MailApp, command: &str, folder: Id) -> Option<String> {
    confirmation(app, command, &json!({"id": folder})).map(|ask| ask.text)
}

fn window() -> testing::Window {
    let mut w = testing::window("view.mail");
    w.state_mut().execute("ui.dismissReminder", json!({"all": true})).unwrap();
    w
}

/// An account of `kind` with nothing in it: its Inbox and its Deleted Items.
fn account(app: &mut MailApp, kind: AccountKind) -> (Id, Id) {
    let mb = &mut app.session.mailbox;
    let id = mb.add_account(Account { email: "noor@example.org".into(), kind, ..Default::default() });
    (mb.folder_of_kind(id, FolderKind::Inbox).unwrap(), mb.folder_of_kind(id, FolderKind::Deleted).unwrap())
}

fn folder(app: &mut MailApp, parent: Id, name: &str) -> Id {
    let account = app.session.mailbox.folder(parent).unwrap().account;
    app.session.mailbox.add_folder(account, Some(parent), name).unwrap()
}

fn mail(app: &mut MailApp, folder: Id, n: usize) -> Vec<Id> {
    (0..n).map(|n| app.session.mailbox.add_message(Message { folder, subject: format!("Message {n}"), ..Default::default() }).unwrap()).collect()
}

fn status(w: &testing::Window) -> String {
    w.state().status_msg.as_ref().map(|(text, _)| text.clone()).unwrap_or_default()
}

/// `command` on `folder` as the owner runs it, up to its question.
fn ask(w: &mut testing::Window, command: &str, folder: Id) {
    let ran = w.state_mut().run(command, json!({"id": folder})).unwrap();
    assert_eq!(ran["pending"], "confirm");
    w.run_steps(3);
}

fn say_yes(w: &mut testing::Window) {
    let pos = w.state().hit.rect("questionAction", 0).expect("the question is drawn").center();
    testing::click(w, pos, PointerButton::Primary, 1);
    w.run_steps(3);
    assert!(!matches!(w.state().dialog, Some(Dialog::Confirm { .. })), "answered");
}

#[test]
fn deleted_items_with_only_folders_asks_with_the_count_of_their_mail() {
    let mut w = window();
    let app = w.state_mut();
    let (_, bin) = account(app, AccountKind::Local);
    assert_eq!(asked(app, "folder.empty", bin), None, "nothing in it: nothing to ask");
    let clients = folder(app, bin, "Clients");
    let under = folder(app, clients, "Old");
    mail(app, clients, 1);
    mail(app, under, 1);
    let everything = "Everything in \"Deleted Items\" will be permanently deleted: 2 messages, 2 folders.";
    assert_eq!(asked(app, "folder.empty", bin).as_deref(), Some(everything));
    // Its button is on, and the status bar counts the mail that went with the folders.
    app.execute("folder.select", json!({"id": bin})).unwrap();
    assert!(app.enabled("folder.empty"));
    ask(&mut w, "folder.empty", bin);
    say_yes(&mut w);
    assert!(w.state().session.mailbox.folder(clients).is_none() && w.state().session.mailbox.folder(under).is_none());
    assert_eq!(status(&w), "2 messages removed, 2 folders removed");
}

/// A standard folder a JMAP server has in its Trash stays, so it neither turns Empty Folder off nor
/// has the question say that the server is told (its mail isn't what goes).
#[test]
fn a_standard_folder_a_jmap_server_has_in_deleted_items_does_not_stop_the_rest() {
    let mut w = window();
    let app = w.state_mut();
    let (_, bin) = account(app, AccountKind::Jmap);
    let mb = &mut app.session.mailbox;
    let archive = mb.folder_of_kind(mb.folder(bin).unwrap().account, FolderKind::Archive).unwrap();
    let f = mb.folder_mut(archive).unwrap();
    f.set_parent(Some(bin));
    f.server = Some(mailcraft_model::ServerFolder { id: "archive".into(), ..Default::default() });
    let kept = mail(app, archive, 1)[0];
    app.session.mailbox.message_mut(kept).unwrap().server = Some(mailcraft_model::sync::ServerMessage { id: "m".into(), ..Default::default() });
    let clients = folder(app, bin, "Clients");
    mail(app, clients, 1);
    app.execute("folder.select", json!({"id": bin})).unwrap();
    assert!(app.enabled("folder.empty"));
    assert!(!app.session.mailbox.emptying_stays_on_server(bin), "nor in the folder's own menu");
    let text = asked(app, "folder.empty", bin).unwrap();
    assert!(text.ends_with("will be permanently deleted: 1 message, 1 folder. \"Archive\" and the mail in it stay."), "{text}");
    ask(&mut w, "folder.empty", bin);
    say_yes(&mut w);
    let mb = &mut w.state_mut().session.mailbox;
    assert!(mb.folder(clients).is_none() && mb.message(kept).is_some());
    // One the owner made that the server has still can't go.
    let theirs = folder(w.state_mut(), bin, "Theirs");
    w.state_mut().session.mailbox.folder_mut(theirs).unwrap().server = Some(mailcraft_model::ServerFolder { id: "t".into(), ..Default::default() });
    assert!(!w.state().enabled("folder.empty"));
}

#[test]
fn a_folder_with_nothing_in_it_is_asked_about_too() {
    let mut w = window();
    let (_, bin) = account(w.state_mut(), AccountKind::Local);
    folder(w.state_mut(), bin, "Clients");
    let text = "Everything in \"Deleted Items\" will be permanently deleted: 0 messages, 1 folder.";
    assert_eq!(asked(w.state(), "folder.empty", bin).as_deref(), Some(text));
    ask(&mut w, "folder.empty", bin);
    say_yes(&mut w);
    assert_eq!(status(&w), "1 folder removed");
}

#[test]
fn an_ordinary_folder_says_its_mail_goes_to_deleted_items_and_nothing_of_the_server() {
    for kind in [AccountKind::Local, AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap] {
        let mut w = window();
        let (inbox, bin) = account(w.state_mut(), kind);
        let clients = folder(w.state_mut(), inbox, "Clients");
        let stays = folder(w.state_mut(), clients, "Stays");
        let kept = mail(w.state_mut(), stays, 1);
        let mut gone = mail(w.state_mut(), clients, 1);
        let text = asked(w.state(), "folder.empty", clients).unwrap();
        assert_eq!(text, "The 1 message in \"Clients\" goes to Deleted Items.", "{kind:?}");
        gone.extend(mail(w.state_mut(), clients, 1));
        let text = asked(w.state(), "folder.empty", clients).unwrap();
        assert_eq!(text, "The 2 messages in \"Clients\" go to Deleted Items.", "{kind:?}");
        // And that is what happens.
        ask(&mut w, "folder.empty", clients);
        say_yes(&mut w);
        let mb = &w.state().session.mailbox;
        assert!(gone.iter().all(|m| mb.message(*m).unwrap().folder == bin), "{kind:?}");
        assert!(kept.iter().all(|m| mb.message(*m).unwrap().folder == stays), "{kind:?}");
        assert_eq!(status(&w), "2 messages moved", "{kind:?}");
    }
}

#[test]
fn what_goes_for_good_says_so_and_names_the_server_only_when_it_is_told() {
    let server = "They are removed from the mail server too.";
    for (kind, told, folders_told) in [
        (AccountKind::Local, false, false),
        (AccountKind::Imap, true, false),
        (AccountKind::Microsoft, true, true),
        // (Not said of an Exchange server, as before.)
        (AccountKind::Exchange, false, false),
    ] {
        let mut w = window();
        let app = w.state_mut();
        let (_, bin) = account(app, kind);
        let junk = app.session.mailbox.folder_of_kind(app.session.mailbox.folder(bin).unwrap().account, FolderKind::Junk).unwrap();
        mail(app, junk, 1);
        mail(app, bin, 1);
        for f in [junk, bin] {
            let text = asked(app, "folder.empty", f).unwrap();
            assert!(text.contains("will be permanently deleted: 1 message."), "{kind:?}: {text}");
            assert_eq!(text.contains(server), told, "{kind:?}: {text}");
        }
        // A folder in Deleted Items: its own mail goes for good too, and an IMAP server isn't
        // told of a folder that goes.
        let clients = folder(app, bin, "Clients");
        mail(app, clients, 3);
        assert!(asked(app, "folder.empty", clients).unwrap().contains("permanently deleted: 3 messages."), "{kind:?}");
        let text = asked(app, "folder.empty", bin).unwrap();
        assert!(text.contains("permanently deleted: 4 messages, 1 folder."), "{kind:?}: {text}");
        assert_eq!(text.contains(server), folders_told, "{kind:?}: {text}");
    }
}

#[test]
fn a_folder_deleted_for_good_says_so_and_how_much_goes() {
    let mut w = window();
    let (inbox, bin) = account(w.state_mut(), AccountKind::Local);
    let clients = folder(w.state_mut(), inbox, "Clients");
    // To Deleted Items, as it was asked before.
    let text = "The folder \"Clients\" and everything in it will be deleted.";
    assert_eq!(asked(w.state(), "folder.delete", clients).as_deref(), Some(text));
    w.state_mut().execute("folder.delete", json!({"id": clients})).unwrap();
    assert_eq!(w.state().session.mailbox.folder(clients).unwrap().parent, Some(bin));
    assert_eq!(asked(w.state(), "folder.delete", clients).as_deref(), Some("\"Clients\" will be permanently deleted."));
    let old = folder(w.state_mut(), clients, "Old");
    mail(w.state_mut(), clients, 1);
    mail(w.state_mut(), old, 1);
    let text = "The folder \"Clients\" and everything in it will be permanently deleted: 2 messages, 1 folder.";
    assert_eq!(asked(w.state(), "folder.delete", clients).as_deref(), Some(text));
    ask(&mut w, "folder.delete", clients);
    say_yes(&mut w);
    assert!(w.state().session.mailbox.folder(clients).is_none());
}

#[test]
fn what_came_while_the_question_was_open_stays() {
    let mut w = window();
    let (_, bin) = account(w.state_mut(), AccountKind::Local);
    let shown = mail(w.state_mut(), bin, 2);
    // A folder that was counted, too, when mail came into it: it can't go without that.
    let clients = folder(w.state_mut(), bin, "Clients");
    mail(w.state_mut(), clients, 1);
    ask(&mut w, "folder.empty", bin);
    let came = mail(w.state_mut(), bin, 1);
    let late = folder(w.state_mut(), bin, "Late");
    mail(w.state_mut(), clients, 1);
    say_yes(&mut w);
    assert_eq!(status(&w), "2 messages removed");
    let mb = &w.state().session.mailbox;
    assert_eq!(mb.count(clients), 2);
    assert!(shown.iter().all(|m| mb.message(*m).is_none()));
    assert!(mb.message(came[0]).is_some() && mb.folder(late).is_some(), "it wasn't counted");
    // Nothing of that yes is left for the next command.
    assert!(w.state().session.only_shown.is_none());
    w.state_mut().execute("folder.empty", json!({"id": bin})).unwrap();
    assert!(w.state().session.mailbox.message(came[0]).is_none());
}

#[test]
fn a_yes_to_deleted_items_never_deletes_for_good() {
    for command in ["folder.empty", "folder.delete"] {
        let mut w = window();
        let (inbox, bin) = account(w.state_mut(), AccountKind::Local);
        let clients = folder(w.state_mut(), inbox, "Clients");
        let kept = mail(w.state_mut(), clients, 1);
        ask(&mut w, command, clients);
        // Moved into Deleted Items while the question is open (by a Send/Receive, say).
        w.state_mut().session.mailbox.move_folder(clients, Some(bin)).unwrap();
        say_yes(&mut w);
        assert!(w.state().session.mailbox.message(kept[0]).is_some(), "{command}");
        assert!(status(&w).contains("has changed since"), "{command}: {}", status(&w));
    }
}

#[test]
fn a_script_is_not_asked() {
    let mut w = window();
    let app = w.state_mut();
    let (_, bin) = account(app, AccountKind::Local);
    let clients = folder(app, bin, "Clients");
    mail(app, clients, 2);
    let answer = app.execute("folder.empty", json!({"id": bin})).unwrap();
    assert_eq!(answer, json!({"removed": 2, "folders": 1, "permanently": true}));
    assert!(app.dialog.is_none() && app.session.mailbox.folder(clients).is_none());
}
