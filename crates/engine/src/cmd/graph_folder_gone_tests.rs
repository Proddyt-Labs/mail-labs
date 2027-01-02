// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail moved out of a folder that the server then deleted, as when an owner sorts a mailbox
//! anew: the listing that no longer has the folder comes before the delta of the folder the mail
//! went to, and the mail is the same message there, not new mail to download again.

use mailcraft_model::sync::{GraphFolder, GraphMailResult, GraphMessage, MessagePage, ServerMessage};
use mailcraft_model::{Body, FolderKind, Message};
use serde_json::json;

use super::*;

const ACCOUNT_EMAIL: &str = "owner@example.org";

fn take(s: &mut Session, account: Id, mut result: GraphMailResult) -> Value {
    result.account = account;
    result.email = ACCOUNT_EMAIL.into();
    apply_graph_mail(s, result).unwrap()
}

fn folder(id: &str, name: &str, kind: FolderKind) -> GraphFolder {
    GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() }
}

fn listing(folders: Vec<GraphFolder>) -> GraphMailResult {
    GraphMailResult { listing: Some(FolderListing { folders, complete: true }), partial: true, ..Default::default() }
}

/// A Microsoft account with an Inbox, an Archive and the owner's "Projects"; in Projects one
/// message fetched whole and flagged, and one only its headers. Its id, and those of the two.
fn session() -> (Session, Id, Id, Id) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": ACCOUNT_EMAIL, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    take(
        &mut s,
        account,
        listing(vec![
            folder("in", "Inbox", FolderKind::Inbox),
            folder("ar", "Archive", FolderKind::Archive),
            folder("pr", "Projects", FolderKind::Custom),
        ]),
    );
    let projects = s.mailbox.folder_by_server(account, "pr").unwrap();
    let server = |id: &str| Some(ServerMessage { id: id.into(), folder: "pr".into(), read: Some(true), ..Default::default() });
    let whole = s
        .mailbox
        .add_message(Message {
            account,
            folder: projects,
            subject: "Plans".into(),
            message_id: "plans@example.org".into(),
            body: Body { text: "The whole text, fetched once.".into(), html: None },
            read: true,
            server: server("m1"),
            ..Default::default()
        })
        .unwrap();
    let headers = s
        .mailbox
        .add_message(Message {
            account,
            folder: projects,
            subject: "Minutes".into(),
            read: true,
            unfetched: true,
            server: server("m2"),
            ..Default::default()
        })
        .unwrap();
    (s, account, whole, headers)
}

/// The server's word on a message it now has in `folder`.
fn there(id: &str, folder: &str, subject: &str) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: folder.into(), read: Some(true), ..Default::default() },
        subject: subject.into(),
        ..Default::default()
    }
}

#[test]
fn mail_moved_out_of_a_folder_the_server_then_deleted_is_the_same_message_in_its_new_folder() {
    let (mut s, account, whole, headers) = session();
    let archive = s.mailbox.folder_by_server(account, "ar").unwrap();
    // A change of the owner's not yet sent up: the server's word doesn't undo it.
    s.mailbox.message_mut(whole).unwrap().flag = mailcraft_model::FlagStatus::Flagged;
    // Projects is gone from the listing: the folder goes at once.
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    assert!(s.mailbox.folder_by_server(account, "pr").is_none());
    // Then the Archive's delta brings both, under the ids they always had (Graph's immutable ids).
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m1", "ar", "Plans"), there("m2", "ar", "Minutes")], ..Default::default() };
    let answer = take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    assert_eq!(answer["new"], 0, "{answer}");
    let m = s.mailbox.message(whole).expect("the same message, by the id it had here");
    assert_eq!(m.folder, archive);
    assert_eq!(m.body.text, "The whole text, fetched once.");
    assert!(!m.unfetched, "what was fetched of it stays: it isn't downloaded again");
    assert_eq!(m.flag, mailcraft_model::FlagStatus::Flagged);
    assert_eq!(m.server.as_ref().map(|s| s.folder.as_str()), Some("ar"));
    assert_eq!(s.mailbox.message(headers).map(|m| m.folder), Some(archive));
    assert_eq!(s.mailbox.messages.values().filter(|m| m.account == account).count(), 2, "no second copy");
    // The run ends: nothing is left waiting, and both stay.
    take(&mut s, account, GraphMailResult { whole: true, ..Default::default() });
    assert!(s.mailbox.gone_with_folders.is_empty());
    assert!(s.mailbox.message(whole).is_some() && s.mailbox.message(headers).is_some());
}

#[test]
fn mail_of_a_deleted_folder_seen_nowhere_else_goes_once_every_folder_was_read() {
    let (mut s, account, whole, headers) = session();
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    // Not in any folder meanwhile, and none of it in the mailbox's own folders.
    assert!(s.mailbox.message(whole).is_none() && s.mailbox.message(headers).is_none());
    // Only one of them turns up in another folder.
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m2", "ar", "Minutes")], ..Default::default() };
    take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    let answer = take(&mut s, account, GraphMailResult { whole: true, ..Default::default() });
    assert_eq!(answer["removedMessages"], 1, "{answer}");
    assert!(s.mailbox.gone_with_folders.is_empty());
    // A message the server brings later under that id is new mail, not the one deleted.
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m1", "ar", "Plans")], ..Default::default() };
    take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    let again: Vec<&Message> = s.mailbox.messages.values().filter(|m| m.subject == "Plans").map(|m| m.as_ref()).collect();
    assert_eq!(again.len(), 1);
    assert!(again[0].id != whole && again[0].unfetched);
}

#[test]
fn what_was_set_aside_goes_with_its_account() {
    let (mut s, account, ..) = session();
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox)]));
    assert_eq!(s.mailbox.gone_with_folders.len(), 2);
    s.run("account.remove", &json!({"id": account})).unwrap();
    assert!(s.mailbox.gone_with_folders.is_empty());
}

/// CodeRabbit on #2401: a category renamed while mail waits set aside reaches that mail too.
#[test]
fn a_category_renamed_while_mail_is_set_aside_is_renamed_on_it() {
    let (mut s, account, whole, _) = session();
    let listed = s.run("category.list", &json!({"account": account})).unwrap();
    let color = listed["colors"].get(0).and_then(Value::as_str).unwrap_or("#E74856").to_string();
    s.run("category.set", &json!({"name": "Old", "color": color, "account": account})).unwrap();
    s.mailbox.message_mut(whole).unwrap().categories = vec!["Old".into()];
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    assert!(s.mailbox.message(whole).is_none());
    s.run("category.rename", &json!({"from": "Old", "to": "New", "account": account})).unwrap();
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m1", "ar", "Plans")], ..Default::default() };
    take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    assert_eq!(s.mailbox.message(whole).map(|m| m.categories.clone()), Some(vec!["New".to_string()]));
}

/// CodeRabbit on #2401: JMAP accounts and Exchange archives take their listings through
/// `take_listing` too, but their runs end in sweeps of their own. Nothing of theirs is set
/// aside, where it would be held for the rest of the session.
#[test]
fn only_a_microsoft_accounts_mail_is_set_aside() {
    for kind in [mailcraft_model::AccountKind::Jmap, mailcraft_model::AccountKind::Exchange] {
        let (mut s, account, whole, headers) = session();
        s.mailbox.accounts.iter_mut().find(|a| a.id == account).unwrap().kind = kind;
        let gone = listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]).listing.unwrap();
        take_listing(&mut s.mailbox, account, &gone, &mut Taken::default());
        assert!(s.mailbox.gone_with_folders.is_empty(), "{kind:?}");
        assert!(s.mailbox.message(whole).is_none() && s.mailbox.message(headers).is_none(), "{kind:?}: gone with the folder, as before");
    }
}

/// CodeRabbit on #2401: an Undo between the listing that set mail aside and the delta that lists
/// it elsewhere leaves it set aside, and it is the same message when it comes.
#[test]
fn an_undo_while_mail_is_set_aside_leaves_it_waiting() {
    let (mut s, account, whole, _) = session();
    let listed = s.run("category.list", &json!({"account": account})).unwrap();
    let color = listed["colors"].get(0).and_then(Value::as_str).unwrap_or("#E74856").to_string();
    s.run("category.set", &json!({"name": "Old", "color": color, "account": account})).unwrap();
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    assert_eq!(s.mailbox.gone_with_folders.len(), 2);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.gone_with_folders.len(), 2, "an undo leaves what waits");
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(s.mailbox.gone_with_folders.len(), 2, "and so does a redo");
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m1", "ar", "Plans")], ..Default::default() };
    let answer = take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    assert_eq!(answer["new"], 0, "{answer}");
    assert_eq!(s.mailbox.message(whole).map(|m| m.body.text.as_str()), Some("The whole text, fetched once."));
}

/// CodeRabbit on #2401: a category renamed while mail waits set aside, then the rename undone:
/// the mail waits with the category as it was, and redone, as it was renamed.
#[test]
fn undoing_a_category_rename_while_mail_is_set_aside_undoes_it_on_that_mail() {
    let (mut s, account, whole, _) = session();
    let listed = s.run("category.list", &json!({"account": account})).unwrap();
    let color = listed["colors"].get(0).and_then(Value::as_str).unwrap_or("#E74856").to_string();
    s.run("category.set", &json!({"name": "Old", "color": color, "account": account})).unwrap();
    s.mailbox.message_mut(whole).unwrap().categories = vec!["Old".into()];
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)]));
    s.run("category.rename", &json!({"from": "Old", "to": "New", "account": account})).unwrap();
    let parked = |s: &Session| s.mailbox.gone_with_folders.get(&(account, "m1".to_string())).map(|m| m.categories.clone());
    assert_eq!(parked(&s), Some(vec!["New".to_string()]));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(parked(&s), Some(vec!["Old".to_string()]), "the rename undone on mail set aside");
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(parked(&s), Some(vec!["New".to_string()]), "and redone");
    s.run("edit.undo", &json!({})).unwrap();
    let page = MessagePage { folder: "ar".into(), messages: vec![there("m1", "ar", "Plans")], ..Default::default() };
    take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    assert_eq!(s.mailbox.message(whole).map(|m| m.categories.clone()), Some(vec!["Old".to_string()]));
}

/// CodeRabbit on #2401: undoing the addition of an account whose mail waits set aside takes that
/// mail away with it, as it does the rest of the account's mail.
#[test]
fn undoing_the_addition_of_an_account_takes_its_mail_set_aside_with_it() {
    let (mut s, account, ..) = session();
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox)]));
    assert_eq!(s.mailbox.gone_with_folders.len(), 2);
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.account(account).is_none(), "the addition undone");
    assert!(s.mailbox.gone_with_folders.is_empty(), "nothing of the account's waits");
}

/// CodeRabbit on #2401: a run that passed a folder over for its counts (one message in, one out)
/// hasn't read every folder: mail set aside may lie in that folder. It waits, the next run reads
/// every folder, and there it is the same message; only a run that passed nothing over lets go.
#[test]
fn mail_set_aside_waits_through_a_run_that_passed_a_folder_over() {
    let (mut s, account, whole, headers) = session();
    take(
        &mut s,
        account,
        listing(vec![
            folder("in", "Inbox", FolderKind::Inbox),
            folder("ar", "Archive", FolderKind::Archive),
            folder("cu", "Elsewhere", FolderKind::Custom),
        ]),
    );
    s.graph_swept.insert(account, s.now());
    let mut skipped = GraphMailResult { whole: true, ..Default::default() };
    skipped.timings.skipped = 1;
    take(&mut s, account, skipped);
    assert_eq!(s.mailbox.gone_with_folders.len(), 2, "a folder passed over may have it");
    assert!(graph_mail_request(&s, account).unwrap().full, "the next run reads every folder");
    let page = MessagePage { folder: "cu".into(), messages: vec![there("m1", "cu", "Plans")], ..Default::default() };
    let answer = take(&mut s, account, GraphMailResult { pages: vec![page], partial: true, ..Default::default() });
    assert_eq!(answer["new"], 0, "{answer}");
    assert_eq!(s.mailbox.message(whole).map(|m| m.body.text.as_str()), Some("The whole text, fetched once."));
    take(&mut s, account, GraphMailResult { whole: true, ..Default::default() });
    assert!(s.mailbox.gone_with_folders.is_empty(), "every folder read: what wasn't seen is gone");
    assert!(s.mailbox.message(headers).is_none(), "m2, seen nowhere, is gone");
    assert!(s.mailbox.message(whole).is_some(), "m1, listed in the custom folder, stays");
}

/// #2401: a folder that never finishes must not force a full run for ever on account of mail set
/// aside: after a few such runs it stops forcing (the mail stays), and a full sweep resets it.
#[test]
fn mail_set_aside_forces_only_a_few_full_runs_that_do_not_finish() {
    let (mut s, account, ..) = session();
    take(&mut s, account, listing(vec![folder("in", "Inbox", FolderKind::Inbox)]));
    s.graph_swept.insert(account, s.now());
    for _ in 0..3 {
        assert!(graph_mail_request(&s, account).unwrap().full, "forced while it is early");
        take(&mut s, account, GraphMailResult::default());
    }
    assert!(!graph_mail_request(&s, account).unwrap().full, "given up forcing");
    assert_eq!(s.mailbox.gone_with_folders.len(), 2, "the mail is kept");
    take(&mut s, account, GraphMailResult { whole: true, ..Default::default() });
    assert!(s.mailbox.gone_with_folders.is_empty());
    assert!(!s.graph_aside_full.contains_key(&account), "a full sweep resets the count");
}
