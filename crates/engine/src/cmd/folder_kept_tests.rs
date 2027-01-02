// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folders that stay when Deleted Items is emptied (#3342): a standard folder (Archive, say)
//! its server keeps in it, or one of the server's own. Only those with mail in them are told of.

use mailcraft_model::{FolderKind, Id, Mailbox, Message, ServerFolder};
use serde_json::json;

use super::folder::{emptied_with, kept_with_mail};
use crate::Session;

/// An account, its Deleted Items, and Archive moved into it.
fn session() -> (Session, Id, Id) {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let account = mb.accounts[0].id;
    let bin = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    let archive = mb.folder_of_kind(account, FolderKind::Archive).unwrap();
    mb.folder_mut(archive).unwrap().set_parent(Some(bin));
    (Session::new(mb), bin, archive)
}

fn mail(s: &mut Session, folder: Id) {
    s.mailbox.add_message(Message { folder, subject: "Kept".into(), ..Default::default() }).unwrap();
}

#[test]
fn a_standard_folder_with_mail_in_deleted_items_stays_and_is_told_of() {
    let (mut s, bin, archive) = session();
    assert!(kept_with_mail(&s, bin).is_empty(), "no mail in it: nothing to tell");
    mail(&mut s, archive);
    assert_eq!(kept_with_mail(&s, bin), vec![archive]);
    assert!(!emptied_with(&s, bin).contains(&archive), "it is not among what goes");
    // The mail in a folder under it stays too.
    let (mut s2, bin2, archive2) = session();
    let under = s2.mailbox.add_folder(s2.mailbox.folder(archive2).unwrap().account, Some(archive2), "Under").unwrap();
    mail(&mut s2, under);
    assert_eq!(kept_with_mail(&s2, bin2), vec![archive2]);
}

#[test]
fn a_folder_the_server_owns_stays_too_and_one_the_owner_made_does_not() {
    let (mut s, bin, _) = session();
    let account = s.mailbox.folder(bin).unwrap().account;
    let theirs = s.mailbox.add_folder(account, Some(bin), "Theirs").unwrap();
    s.mailbox.folder_mut(theirs).unwrap().server = Some(ServerFolder { well_known: true, ..Default::default() });
    let mine = s.mailbox.add_folder(account, Some(bin), "Mine").unwrap();
    mail(&mut s, theirs);
    mail(&mut s, mine);
    assert_eq!(kept_with_mail(&s, bin), vec![theirs]);
    // Not of a folder whose mail goes to Deleted Items.
    let under = s.mailbox.add_folder(account, s.mailbox.folder_of_kind(account, FolderKind::Inbox), "Under").unwrap();
    mail(&mut s, under);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    assert!(kept_with_mail(&s, inbox).is_empty());
}

/// Emptying Junk E-mail takes the mail in it and no folder: those with mail are told of.
#[test]
fn the_folders_in_junk_stay_and_are_told_of() {
    let (mut s, bin, _) = session();
    let account = s.mailbox.folder(bin).unwrap().account;
    let junk = s.mailbox.folder_of_kind(account, FolderKind::Junk).unwrap();
    let lists = s.mailbox.add_folder(account, Some(junk), "Lists").unwrap();
    s.mailbox.add_folder(account, Some(junk), "Nothing in it").unwrap();
    mail(&mut s, junk);
    mail(&mut s, lists);
    assert_eq!(kept_with_mail(&s, junk), vec![lists]);
    s.run("folder.empty", &json!({"id": junk})).unwrap();
    assert_eq!((s.mailbox.messages_in(junk).count(), s.mailbox.messages_in(lists).count()), (0, 1));
}

#[test]
fn deleting_a_folder_never_leaves_a_folder_behind() {
    // `folder.delete` takes the whole subtree of an ordinary folder, so it has nothing that stays.
    let (mut s, bin, archive) = session();
    let account = s.mailbox.folder(bin).unwrap().account;
    let clients = s.mailbox.add_folder(account, Some(bin), "Clients").unwrap();
    let under = s.mailbox.add_folder(account, Some(clients), "Under").unwrap();
    mail(&mut s, under);
    s.run("folder.delete", &json!({"id": clients})).unwrap();
    assert!(s.mailbox.folder(clients).is_none() && s.mailbox.folder(under).is_none());
    // A standard folder can't be deleted at all.
    assert!(s.run("folder.delete", &json!({"id": archive})).is_err());
}
