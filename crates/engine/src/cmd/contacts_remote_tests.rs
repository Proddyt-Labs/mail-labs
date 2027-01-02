// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts going up to their servers (#1917): the queue, the answers, the merge, undo.

use mailcraft_model::contact_sync::{
    ContactChangeKind, ContactField, ContactOp, ContactOutcome, ContactResult, ContactsUpload, ContactsUploaded, FolderOwner, MAX_CONTACT_CHANGES,
    RemoteContactFolder,
};
use mailcraft_model::remote::{ContactsDownload, RemoteContact};
use mailcraft_model::{Id, Labeled, PostalAddress};
use serde_json::{Value, json};

use crate::{CmdError, Session};

const NOW: i64 = 1_790_000_000;
const EMAIL: &str = "ada@example.org";

/// The sample mailbox with a Microsoft account whose server has Bo and Cy.
fn session() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let account =
        run(&mut s, "account.add", json!({"email": EMAIL, "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"}))["id"].as_u64().unwrap();
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")])}));
    (s, account)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn person(id: &str, first: &str) -> RemoteContact {
    RemoteContact {
        id: id.into(),
        change_key: format!("ck-{id}-1"),
        first: first.into(),
        emails: vec![Labeled::new("work", format!("{}@example.org", first.to_lowercase()))],
        ..Default::default()
    }
}

fn download(account: Id, contacts: Vec<RemoteContact>) -> ContactsDownload {
    ContactsDownload { account, email: EMAIL.into(), complete: true, contacts, ..Default::default() }
}

fn called(s: &Session, first: &str) -> Id {
    s.mailbox.contacts.values().find(|c| c.first == first).map(|c| c.id).unwrap_or_else(|| panic!("no {first}"))
}

fn upload(s: &mut Session, account: Id) -> ContactsUpload {
    serde_json::from_value(run(s, "sync.contactChanges", json!({"account": account}))).unwrap()
}

/// The server's answer to `op`.
fn answer(s: &mut Session, account: Id, op: &ContactOp, result: ContactResult, remote: &str) -> Value {
    let outcome = ContactOutcome { op: op.clone(), result, remote: remote.into(), change_key: "ck-new".into(), ..Default::default() };
    let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
    run(s, "sync.applyContactChanges", json!({"result": uploaded}))
}

/// The notes waiting, as (contact, kind, fields).
fn notes(s: &Session) -> Vec<(Id, ContactChangeKind, Vec<ContactField>)> {
    s.mailbox.contact_changes.iter().map(|c| (c.contact, c.kind, c.fields.iter().copied().collect())).collect()
}

#[test]
fn a_new_contact_in_an_accounts_folder_goes_up_whole_and_takes_the_servers_id() {
    let (mut s, account) = session();
    let made = run(&mut s, "people.new", json!({"first": "Dee", "email": "dee@example.org", "categories": ["Red category"]}))["id"].as_u64().unwrap();
    let main = s.mailbox.main_contact_folder(account).unwrap();
    assert_eq!(notes(&s), [(made, ContactChangeKind::Create, vec![])]);
    assert_eq!(run(&mut s, "people.get", json!({"id": made}))["notSent"], true);
    let sent = upload(&mut s, account);
    let [op] = sent.ops.as_slice() else { panic!("{sent:?}") };
    assert_eq!((op.kind, op.contact, op.folder.as_str(), &op.owner, op.fields.len()), (ContactChangeKind::Create, made, "", &FolderOwner::Own, 15));
    assert_eq!((op.values.first.as_str(), op.values.categories.as_deref()), ("Dee", Some(&["Red category".to_string()][..])));
    answer(&mut s, account, op, ContactResult::Done, "c-dee");
    let c = s.mailbox.contact(made).unwrap();
    assert_eq!((c.origin.id.as_str(), c.origin.change_key.as_str(), c.folder), ("c-dee", "ck-new", main));
    assert!(s.mailbox.contact_changes.is_empty());
    assert_eq!(run(&mut s, "people.get", json!({"id": made}))["notSent"], false);
}

#[test]
fn an_edit_sends_only_the_fields_the_owner_changed_and_a_favourite_stays_here() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.favorite", json!({"id": bo, "value": true}));
    assert!(s.mailbox.contact_changes.is_empty(), "a favourite is this computer's");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh", "company": "Example Ltd"}));
    run(&mut s, "people.categorize", json!({"id": bo, "category": "Red category"}));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last, ContactField::Company, ContactField::Categories])]);
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!((op.remote.as_str(), op.values.change_key.as_str(), op.values.last.as_str()), ("c-bo", "ck-c-bo-1", "Marsh"));
    // Changed again while on its way: the rest goes next.
    run(&mut s, "people.edit", json!({"id": bo, "notes": "Met in May"}));
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Notes])]);
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.origin.change_key.as_str(), c.favorite), ("ck-new", true));
}

#[test]
fn a_delete_goes_up_and_the_deleted_contact_isnt_brought_back_meanwhile() {
    let (mut s, account) = session();
    let cy = called(&s, "Cy");
    run(&mut s, "people.delete", json!({"id": cy}));
    assert_eq!(notes(&s), [(cy, ContactChangeKind::Delete, vec![])]);
    // A download before the server heard: Cy stays deleted.
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")])}));
    assert!(s.mailbox.contacts.values().all(|c| c.first != "Cy"));
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!((op.kind, op.remote.as_str(), op.fields.is_empty()), (ContactChangeKind::Delete, "c-cy", true));
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert!(s.mailbox.contact_changes.is_empty());
}

#[test]
fn every_op_meets_every_answer() {
    use ContactChangeKind::{Change, Create, Delete};
    use ContactResult::{Denied, Done, Failed, Gone, Refused};
    for kind in [Create, Change, Delete] {
        for result in [Done, Gone, Refused, Denied, Failed] {
            let (mut s, account) = session();
            let bo = called(&s, "Bo");
            let id = match kind {
                Create => run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap(),
                Change => {
                    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
                    bo
                }
                Delete => {
                    run(&mut s, "people.delete", json!({"id": bo}));
                    bo
                }
            };
            let op = upload(&mut s, account).ops.remove(0);
            let said = answer(&mut s, account, &op, result, if kind == Create { "c-dee" } else { "" });
            let what = format!("{kind:?} {result:?}");
            let c = s.mailbox.contact(id).cloned();
            let waiting = notes(&s).into_iter().map(|(_, kind, _)| kind).collect::<Vec<_>>();
            match (kind, result) {
                (_, Done) | (Delete, Gone) => assert!(waiting.is_empty(), "{what}"),
                (Create, Gone | Refused) => {
                    // Kept on this computer, and said.
                    assert!(waiting.is_empty() && c.as_ref().is_some_and(|c| c.folder == 0 && c.origin.is_local()), "{what}");
                    assert_eq!(said["messages"].as_array().unwrap().len(), 1, "{what}");
                }
                (Change, Gone) => {
                    // Deleted there, changed here: made again.
                    assert_eq!(waiting, [Create], "{what}");
                    assert!(c.as_ref().is_some_and(|c| c.origin.id.is_empty() && c.last == "Marsh"), "{what}");
                }
                (Change, Refused) => {
                    assert!(waiting.is_empty() && c.as_ref().is_some_and(|c| c.last.is_empty() && c.origin.id == "c-bo"), "{what}");
                    assert_eq!(said["refused"], 1, "{what}");
                }
                (Delete, Refused) => {
                    assert!(waiting.is_empty() && s.mailbox.contacts.values().any(|c| c.first == "Bo" && c.origin.id == "c-bo"), "{what}");
                }
                (_, Failed | Denied) => {
                    let note = s.mailbox.contact_changes.first().unwrap();
                    assert_eq!((note.attempts, note.next_try, note.denied), (1, NOW + 30, result == Denied), "{what}");
                    assert_eq!((said["failed"].as_u64(), said["denied"].as_bool()), (Some(1), Some(result == Denied)), "{what}");
                    // Not due yet; and a second refusal of the permission gives up.
                    assert!(upload(&mut s, account).ops.is_empty(), "{what}");
                    if result == Denied {
                        answer(&mut s, account, &op, Denied, "");
                        assert!(s.mailbox.contact_changes.is_empty(), "{what}");
                    }
                }
            }
            assert!(s.mailbox.clone().repair().is_empty(), "{what}");
        }
    }
}

#[test]
fn failures_back_off_and_a_new_sign_in_tries_again_at_once() {
    let (mut s, account) = session();
    let who = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": who, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    for (n, wait) in [(1, 30), (2, 60), (3, 120)] {
        answer(&mut s, account, &op, ContactResult::Failed, "");
        let note = &s.mailbox.contact_changes[0];
        assert_eq!((note.attempts, note.next_try), (n, NOW + wait));
    }
    super::retry_contact_changes(&mut s, account);
    assert_eq!(upload(&mut s, account).ops.len(), 1);
}

#[test]
fn a_download_while_a_change_waits_merges_field_by_field() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    // Meanwhile on the server: Bo's company, and his surname too.
    let there = RemoteContact { company: "Example Ltd".into(), last: "Moor".into(), change_key: "ck-c-bo-2".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![there, person("c-cy", "Cy")])}));
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.last.as_str(), c.company.as_str(), c.origin.change_key.as_str()), ("Marsh", "Example Ltd", "ck-c-bo-2"));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last])]);
    assert_eq!(s.mailbox.contact_changes[0].base.as_ref().unwrap().company, "Example Ltd");
    // The server came round to the owner's surname: nothing left to say.
    let same = RemoteContact { last: "Marsh".into(), change_key: "ck-c-bo-3".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![same, person("c-cy", "Cy")])}));
    assert!(s.mailbox.contact_changes.is_empty());
    // Deleted there, changed here: made again.
    run(&mut s, "people.edit", json!({"id": bo, "notes": "Keep me"}));
    run(
        &mut s,
        "sync.applyContacts",
        json!({"download": ContactsDownload { gone: vec!["c-bo".into()], complete: false, ..download(account, vec![]) }}),
    );
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Create, vec![])]);
    assert!(s.mailbox.contact(bo).is_some_and(|c| c.origin.id.is_empty() && c.notes == "Keep me"));
    // A contact made here whose answer was lost (the connection dropped once it was sent) comes
    // down: it is taken for the same, not twice.
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Failed, "");
    let back = RemoteContact { notes: "Keep me".into(), last: "Marsh".into(), ..person("c-bo-2", "Bo") };
    let count = s.mailbox.contacts.len();
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![back, person("c-cy", "Cy")])}));
    assert_eq!((s.mailbox.contacts.len(), s.mailbox.contact(bo).unwrap().origin.id.as_str()), (count, "c-bo-2"));
    assert!(s.mailbox.contact_changes.is_empty());
    // Its late answer then changes nothing more: not the contact's fields, nor its key.
    let adopted = s.mailbox.contact(bo).cloned();
    answer(&mut s, account, &op, ContactResult::Done, "c-bo-2");
    assert!(s.mailbox.contact_changes.is_empty());
    assert_eq!(s.mailbox.contact(bo).cloned(), adopted);
    assert_eq!(s.mailbox.contact(bo).unwrap().origin.change_key, "ck-c-bo-2-1");
}

#[test]
fn a_shared_mailboxs_read_only_folder_refuses_changes_with_a_reason() {
    let (mut s, account) = session();
    let shared = RemoteContactFolder {
        id: "f-sales".into(),
        name: "Sales".into(),
        owner: FolderOwner::Mailbox("sales@example.org".into()),
        writable: false,
        ..Default::default()
    };
    let theirs = ContactsDownload { folder: Some(shared), delta: "d-1".into(), ..download(account, vec![person("c-di", "Di")]) };
    run(&mut s, "sync.applyContacts", json!({"download": theirs}));
    let di = called(&s, "Di");
    let folder = s.mailbox.contact_folder(s.mailbox.contact(di).unwrap().folder).unwrap().clone();
    assert_eq!(
        (folder.name.as_str(), folder.writable, folder.delta.as_str(), folder.owner.address()),
        ("Sales", false, "d-1", Some("sales@example.org"))
    );
    let snapshot = s.mailbox.clone();
    for (command, params) in [
        ("people.edit", json!({"id": di, "last": "X"})),
        ("people.delete", json!({"id": di})),
        ("people.categorize", json!({"id": di, "category": "Red category"})),
        ("people.new", json!({"first": "Eli", "folder": folder.id})),
    ] {
        let why = s.run(command, &params).unwrap_err().to_string();
        assert!(why.contains("\"Sales\" can only be read"), "{command}: {why}");
    }
    assert!(s.mailbox == snapshot);
    assert_eq!(run(&mut s, "people.get", json!({"id": di}))["readOnly"], true);
    // The main folder's contacts are not touched by that folder's download.
    assert!(s.mailbox.contacts.values().any(|c| c.first == "Bo"));
}

#[test]
fn a_writable_shared_folder_is_addressed_through_its_mailbox() {
    let (mut s, account) = session();
    let shared = RemoteContactFolder {
        id: "f-team".into(),
        name: "Team".into(),
        owner: FolderOwner::Person("bo@example.org".into()),
        writable: true,
        ..Default::default()
    };
    run(
        &mut s,
        "sync.applyContacts",
        json!({"download": ContactsDownload { folder: Some(shared), ..download(account, vec![person("c-di", "Di")]) }}),
    );
    let who = called(&s, "Di");
    run(&mut s, "people.edit", json!({"id": who, "last": "Ray"}));
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!((op.folder.as_str(), op.owner.address()), ("f-team", Some("bo@example.org")));
}

#[test]
fn undo_before_the_change_went_up_takes_the_note_back() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact_changes.is_empty() && s.mailbox.contact(bo).unwrap().last.is_empty());
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last])]);
    let made = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(made).is_none() && notes(&s).len() == 1);
    assert!(upload(&mut s, account).ops.iter().all(|op| op.contact == bo));
}

#[test]
fn undo_after_a_change_went_up_sends_the_opposite() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    // An edit, gone up: undone, the server is told the old surname.
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last])]);
    let back = upload(&mut s, account).ops.remove(0);
    assert_eq!((back.values.last.as_str(), back.values.change_key.as_str()), ("", "ck-new"));
    answer(&mut s, account, &back, ContactResult::Done, "");

    // A new contact, gone up: undone, it is deleted there.
    let made = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "c-dee");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(made).is_none());
    let gone = upload(&mut s, account).ops.remove(0);
    assert_eq!((gone.kind, gone.remote.as_str()), (ContactChangeKind::Delete, "c-dee"));
    answer(&mut s, account, &gone, ContactResult::Done, "");

    // A delete, gone up: undone, the contact is made again there.
    let cy = called(&s, "Cy");
    run(&mut s, "people.delete", json!({"id": cy}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(cy).is_some_and(|c| c.origin.id.is_empty()));
    assert_eq!(notes(&s), [(cy, ContactChangeKind::Create, vec![])]);
    // And an answer to a delete that was undone while on its way: made again too.
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.delete", json!({"id": bo}));
    let op = upload(&mut s, account).ops.remove(0);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact_changes.is_empty());
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Create, vec![])]);
}

#[test]
fn a_full_queue_refuses_the_change_and_changes_nothing() {
    let (mut s, account) = session();
    let filler = mailcraft_model::contact_sync::ContactChange { account, contact: 9_999_999, ..Default::default() };
    s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
    let snapshot = s.mailbox.clone();
    match s.run("people.edit", &json!({"id": called(&s, "Bo"), "last": "Marsh"})) {
        Err(CmdError::Failed(why)) => assert!(why.contains("Too many contact changes"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(s.run("people.new", &json!({"first": "Dee"})).is_err());
    assert!(s.mailbox == snapshot);
    // A contact on this computer is still made.
    assert!(s.run("people.new", &json!({"first": "Dee", "folder": 0})).is_ok());
}

#[test]
fn the_queue_outlives_a_restart() {
    let (mut s, account) = session();
    let who = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": who, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Failed, "");
    let text = serde_json::to_string(&s.mailbox).unwrap();
    let mut back: mailcraft_model::Mailbox = serde_json::from_str(&text).unwrap();
    assert!(back.repair().is_empty());
    assert_eq!((&back.contact_changes, &back.contact_folders), (&s.mailbox.contact_changes, &s.mailbox.contact_folders));
}

#[test]
fn forgetting_an_account_keeps_what_was_made_here_on_this_computer() {
    let (mut s, account) = session();
    let made = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    run(&mut s, "sync.forgetRemote", json!({"account": account}));
    let c = s.mailbox.contact(made).unwrap();
    assert!(c.origin.is_local() && c.folder == 0);
    assert!(s.mailbox.contact_folders.is_empty() && s.mailbox.contact_changes.is_empty());
    assert!(s.mailbox.contacts.values().all(|c| c.first != "Bo"));
}

#[test]
fn junk_answers_and_downloads_are_refused_or_change_nothing_wrong() {
    let (mut s, account) = session();
    for junk in [json!({}), json!({"result": 3}), json!({"result": {"account": 424_242, "outcomes": []}})] {
        assert!(s.run("sync.applyContactChanges", &junk).is_err(), "{junk}");
    }
    // An answer about nothing that waits changes nothing.
    let snapshot = s.mailbox.contact_changes.clone();
    let stray = ContactOp { kind: ContactChangeKind::Change, contact: 31_337, ..Default::default() };
    for result in [ContactResult::Failed, ContactResult::Refused, ContactResult::Denied, ContactResult::Gone] {
        answer(&mut s, account, &stray, result, "");
    }
    assert_eq!(s.mailbox.contact_changes, snapshot);
    let bad = RemoteContactFolder { owner: FolderOwner::Mailbox("not an address".into()), ..Default::default() };
    assert!(s.run("sync.applyContacts", &json!({"download": ContactsDownload { folder: Some(bad), ..download(account, vec![]) }})).is_err());
}

#[test]
fn a_shared_folder_that_refuses_a_change_can_only_be_read_until_a_new_sign_in() {
    let (mut s, account) = session();
    let shared = RemoteContactFolder {
        id: "f-leads".into(),
        name: "Leads".into(),
        owner: FolderOwner::Mailbox("sales@example.org".into()),
        writable: true,
        ..Default::default()
    };
    run(
        &mut s,
        "sync.applyContacts",
        json!({"download": ContactsDownload { folder: Some(shared), ..download(account, vec![person("c-di", "Di")]) }}),
    );
    let who = called(&s, "Di");
    run(&mut s, "people.edit", json!({"id": who, "last": "Ray"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Denied, "");
    // Given up at once (not asked twice), and the folder is now one that can only be read.
    assert!(s.mailbox.contact_changes.is_empty());
    assert!(s.mailbox.contact_folders.iter().any(|f| f.remote == "f-leads" && !f.writable));
    crate::cmd::contacts_remote::retry_contact_changes(&mut s, account);
    assert!(s.mailbox.contact_folders.iter().any(|f| f.remote == "f-leads" && f.writable));
}

fn team(writable: bool, contacts: Vec<RemoteContact>, account: Id) -> ContactsDownload {
    let folder = RemoteContactFolder {
        id: "f-team".into(),
        name: "Team".into(),
        owner: FolderOwner::Mailbox("team@example.org".into()),
        writable,
        ..Default::default()
    };
    ContactsDownload { folder: Some(folder), ..download(account, contacts) }
}

/// Review of #1934: a change waiting when its folder becomes one that may only be read is kept,
/// and held, not lost; it goes when the folder may be written again.
#[test]
fn a_change_waiting_when_its_folder_becomes_read_only_is_held_not_lost() {
    let (mut s, account) = session();
    run(&mut s, "sync.applyContacts", json!({"download": team(true, vec![person("c-di", "Di")], account)}));
    let di = called(&s, "Di");
    run(&mut s, "people.edit", json!({"id": di, "last": "Ray"}));
    for _ in 0..2 {
        run(&mut s, "sync.applyContacts", json!({"download": team(false, vec![person("c-di", "Di")], account)}));
        assert_eq!(s.mailbox.contact(di).unwrap().last, "Ray");
        assert_eq!(notes(&s), [(di, ContactChangeKind::Change, vec![ContactField::Last])]);
        assert!(upload(&mut s, account).ops.is_empty(), "held while it may only be read");
    }
    run(&mut s, "sync.applyContacts", json!({"download": team(true, vec![person("c-di", "Di")], account)}));
    assert_eq!(upload(&mut s, account).ops.len(), 1);
}

/// Review of #1934 and #1937: an undo whose change has no room in the queue isn't undone for
/// that contact (an edit, or a new contact whose deletion couldn't be noted), and says so.
#[test]
fn an_undo_with_no_room_to_tell_the_server_leaves_the_contact_as_it_is() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    let dee = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "c-dee");
    let filler = mailcraft_model::contact_sync::ContactChange { account, contact: 9_999_999, ..Default::default() };
    s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
    let queue = s.mailbox.contact_changes.clone();
    // Undoing the new contact would need a deletion sent: it stays, on the server and here.
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(dee).is_some_and(|c| c.origin.id == "c-dee"));
    assert!(s.undo_said().iter().any(|l| l.contains("isn't undone")), "{:?}", s.undo_said());
    // Undoing the edit would need a change sent: it stays.
    run(&mut s, "edit.undo", json!({}));
    let c = s.mailbox.contact(bo).unwrap();
    assert!(c.origin.id == "c-bo" && c.last == "Marsh", "{c:?}");
    assert_eq!(s.mailbox.contact_changes, queue);
}

/// Review of #1934, second pass: undone after its change went up and its folder became one that
/// may only be read, a step can't be told to the server: that contact isn't undone here either
/// (an edit, a deletion, a new contact), and the owner is told.
#[test]
fn an_undo_in_a_folder_that_became_read_only_leaves_the_contact_as_it_is() {
    let (mut s, account) = session();
    run(&mut s, "sync.applyContacts", json!({"download": team(true, vec![person("c-di", "Di"), person("c-eve", "Eve")], account)}));
    let (di, eve) = (called(&s, "Di"), called(&s, "Eve"));
    let folder = s.mailbox.contact(di).unwrap().folder;
    run(&mut s, "people.edit", json!({"id": di, "last": "Ray"}));
    run(&mut s, "people.delete", json!({"id": eve}));
    let fay = run(&mut s, "people.new", json!({"first": "Fay", "email": "fay@example.org", "folder": folder}))["id"].as_u64().unwrap();
    for op in upload(&mut s, account).ops {
        let remote = if op.kind == ContactChangeKind::Create { "c-fay" } else { "" };
        answer(&mut s, account, &op, ContactResult::Done, remote);
    }
    assert!(s.mailbox.contact_changes.is_empty());
    let di_there = RemoteContact { last: "Ray".into(), ..person("c-di", "Di") };
    run(&mut s, "sync.applyContacts", json!({"download": team(false, vec![di_there, person("c-fay", "Fay")], account)}));
    let before = s.mailbox.contacts.clone();
    for _ in 0..3 {
        run(&mut s, "edit.undo", json!({}));
        assert!(s.undo_said().iter().any(|l| l.contains("can only be read")), "{:?}", s.undo_said());
    }
    assert!(s.mailbox.contact_changes.is_empty());
    assert_eq!(s.mailbox.contacts, before);
    assert!(s.mailbox.contact(fay).is_some_and(|c| c.origin.id == "c-fay") && s.mailbox.contact(eve).is_none());
    assert_eq!(s.mailbox.contact(di).unwrap().last, "Ray");
}

/// Review of #1937: a new contact the server took nothing of (too many requests) wasn't sent:
/// it is never taken for one the server lists. One whose answer was lost on the way was.
#[test]
fn only_a_new_contact_that_was_tried_is_taken_for_one_the_server_lists() {
    for (status, taken) in [(429, false), (0, true), (503, true)] {
        let (mut s, account) = session();
        let dee = run(&mut s, "people.new", json!({"first": "Dee", "categories": ["Red category"]}))["id"].as_u64().unwrap();
        let op = upload(&mut s, account).ops.remove(0);
        assert!(!s.mailbox.contact_changes[0].sent, "handing it out doesn't mark it");
        let outcome = ContactOutcome { op: op.clone(), result: ContactResult::Failed, status, ..Default::default() };
        let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
        run(&mut s, "sync.applyContactChanges", json!({"result": uploaded}));
        assert_eq!(s.mailbox.contact_changes[0].sent, taken, "{status}");
        // The server lists it, without saying its categories.
        let theirs = RemoteContact { id: "c-dee".into(), change_key: "ck-dee".into(), categories: None, ..op.values.clone() };
        run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
        let dees = s.mailbox.contacts.values().filter(|c| c.first == "Dee").count();
        assert_eq!(dees, if taken { 1 } else { 2 }, "{status}");
        if taken {
            // Its categories are those sent: nothing more to send.
            let c = s.mailbox.contact(dee).unwrap();
            assert_eq!((c.origin.id.as_str(), c.categories.clone()), ("c-dee", vec!["Red category".to_string()]));
            assert!(s.mailbox.contact_changes.is_empty(), "{status}: {:?}", notes(&s));
        }
    }
}

/// Review of #1934 (third round): a sent new contact whose contact is gone doesn't stop the
/// search for the next one that matches.
#[test]
fn a_twin_whose_contact_is_gone_is_passed_over() {
    let (mut s, account) = session();
    let first = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let second = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let ops = upload(&mut s, account).ops;
    for op in &ops {
        let outcome = ContactOutcome { op: op.clone(), result: ContactResult::Failed, ..Default::default() };
        let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
        run(&mut s, "sync.applyContactChanges", json!({"result": uploaded}));
    }
    s.mailbox.contacts.remove(&first);
    let theirs = RemoteContact { id: "c-dee".into(), change_key: "ck-dee".into(), ..ops[1].values.clone() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    assert_eq!(s.mailbox.contact(second).unwrap().origin.id, "c-dee");
    assert_eq!(s.mailbox.contacts.values().filter(|c| c.first == "Dee").count(), 1);
}

/// Review of #1934: a download that only renames its folder (or makes it) is a change.
#[test]
fn a_download_that_only_changes_its_folder_is_a_change() {
    let (mut s, account) = session();
    let made = super::merge_contacts(&mut s.mailbox, &team(true, vec![], account)).unwrap();
    assert!(made.changed());
    let mut renamed = team(true, vec![], account);
    if let Some(f) = renamed.folder.as_mut() {
        f.name = "Team A".into();
    }
    assert!(super::merge_contacts(&mut s.mailbox, &renamed).unwrap().changed());
    assert!(!super::merge_contacts(&mut s.mailbox, &renamed).unwrap().changed());
    // Made read-only (and its old name again): a change too.
    assert!(super::merge_contacts(&mut s.mailbox, &team(false, vec![], account)).unwrap().changed());
}

/// Review of #1934: a download that leaves a failed change as it was doesn't cut its wait short.
#[test]
fn a_download_that_changes_nothing_keeps_a_failed_changes_wait() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Failed, "");
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")])}));
    assert_eq!(s.mailbox.contact_changes[0].next_try, NOW + 30);
    assert!(upload(&mut s, account).ops.is_empty());
    // A new copy of the server's makes it due.
    let newer = RemoteContact { company: "Example Ltd".into(), change_key: "ck-c-bo-2".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![newer, person("c-cy", "Cy")])}));
    assert_eq!(upload(&mut s, account).ops.len(), 1);
}

/// Review of #1934: a new contact that hasn't been sent is never taken for one the server lists.
#[test]
fn a_new_contact_not_sent_yet_is_not_taken_for_one_the_server_lists() {
    let (mut s, account) = session();
    let dee = run(&mut s, "people.new", json!({"first": "Dee", "email": "dee@example.org"}))["id"].as_u64().unwrap();
    let theirs = RemoteContact { emails: vec![Labeled::new("", "dee@example.org")], ..person("c-other", "Dee") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    assert_eq!(notes(&s), [(dee, ContactChangeKind::Create, vec![])]);
    assert!(s.mailbox.contact(dee).unwrap().origin.id.is_empty());
    assert_eq!(s.mailbox.contacts.values().filter(|c| c.first == "Dee").count(), 2);
}

/// Review of #1934: more contacts than are taken in: where the list was read up to isn't kept.
#[test]
fn a_download_cut_short_keeps_where_its_list_was_read_up_to() {
    let (mut s, account) = session();
    run(&mut s, "sync.applyContacts", json!({"download": ContactsDownload { delta: "d-1".into(), ..team(true, vec![], account) }}));
    let many: Vec<RemoteContact> = (0..=mailcraft_model::remote::MAX_CONTACTS).map(|n| person(&format!("c-{n}"), "P")).collect();
    let cut = ContactsDownload { delta: "d-2".into(), complete: false, ..team(true, many, account) };
    super::merge_contacts(&mut s.mailbox, &cut).unwrap();
    assert!(s.mailbox.contact_folders.iter().any(|f| f.remote == "f-team" && f.delta == "d-1"));
}

/// Review of #1934: made, the server says, but not under what name: not sent again until a
/// download shows it (then it is that one) or a whole list doesn't (then it goes again).
#[test]
fn a_new_contact_made_without_a_name_is_not_made_twice() {
    let (mut s, account) = session();
    let dee = run(&mut s, "people.new", json!({"first": "Dee", "email": "dee@example.org"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert!(s.mailbox.contact_changes[0].unconfirmed == NOW && upload(&mut s, account).ops.is_empty());
    // A whole list read after the answer, without it: it wasn't made after all.
    let after = ContactsDownload { read_at: NOW + 1, ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
    run(&mut s, "sync.applyContacts", json!({"download": after}));
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!(op.contact, dee);
    answer(&mut s, account, &op, ContactResult::Done, "");
    // A list that shows it: that is the one, even renamed here meanwhile.
    run(&mut s, "people.edit", json!({"id": dee, "last": "Park"}));
    let theirs = RemoteContact { id: "c-dee".into(), change_key: "ck-dee".into(), ..op.values.clone() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    assert_eq!(s.mailbox.contacts.values().filter(|c| c.first == "Dee").count(), 1);
    assert_eq!(s.mailbox.contact(dee).unwrap().origin.id, "c-dee");
    assert_eq!(notes(&s), [(dee, ContactChangeKind::Change, vec![ContactField::Last])]);
}

/// Review of #1934: a new contact undone while it was on its way, then made by the server: the
/// server is told to delete it.
#[test]
fn a_new_contact_undone_on_its_way_is_deleted_there_once_made() {
    let (mut s, account) = session();
    let dee = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(dee).is_none() && s.mailbox.contact_changes.is_empty());
    answer(&mut s, account, &op, ContactResult::Done, "c-dee");
    let gone = upload(&mut s, account).ops.remove(0);
    assert_eq!((gone.kind, gone.remote.as_str()), (ContactChangeKind::Delete, "c-dee"));
}

/// Review of #1934: an answer older than a download doesn't put back an older key.
#[test]
fn a_late_answer_keeps_the_newer_key_of_a_download() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    let newer = RemoteContact { last: "Marsh".into(), change_key: "ck-c-bo-3".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![newer, person("c-cy", "Cy")])}));
    // And changed there again since (CodeRabbit on #1934): the newer copy stands, fields and key.
    let lake = RemoteContact { last: "Lake".into(), change_key: "ck-c-bo-4".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![lake, person("c-cy", "Cy")])}));
    answer(&mut s, account, &op, ContactResult::Done, "");
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.last.as_str(), c.origin.change_key.as_str()), ("Lake", "ck-c-bo-4"));
    assert!(s.mailbox.contact_changes.is_empty());
}

/// Review of #1935/#1936: undone, a step puts back only the fields it changed; what the server
/// changed since in the others stays, and isn't sent back.
#[test]
fn undo_puts_back_only_the_fields_the_step_changed() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    let there = RemoteContact { last: "Marsh".into(), company: "Example Ltd".into(), change_key: "ck-c-bo-5".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![there, person("c-cy", "Cy")])}));
    run(&mut s, "edit.undo", json!({}));
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.last.as_str(), c.company.as_str(), c.origin.change_key.as_str()), ("", "Example Ltd", "ck-c-bo-5"));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last])]);
    assert_eq!(upload(&mut s, account).ops[0].values.change_key, "ck-c-bo-5");
}

/// Review of #1935/#1936: a folder's download says nothing of another folder's contacts, even
/// under the same ids.
#[test]
fn a_folders_gone_list_touches_only_its_own_contacts() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(
        &mut s,
        "sync.applyContacts",
        json!({"download": ContactsDownload { gone: vec!["c-bo".into()], complete: false, ..team(true, vec![], account) }}),
    );
    run(&mut s, "sync.applyContacts", json!({"download": team(true, vec![person("c-cy", "Cy again")], account)}));
    assert!(s.mailbox.contact(bo).is_some());
    run(&mut s, "sync.applyContacts", json!({"download": team(true, vec![], account)}));
    assert!(s.mailbox.contacts.values().any(|c| c.first == "Cy") && s.mailbox.contact(bo).is_some());
}

/// Review of #1935/#1936: a folder whose id can't be read is refused, never taken for the main one.
#[test]
fn a_folder_id_that_cant_be_read_is_not_the_main_folder() {
    let (mut s, account) = session();
    let main = s.mailbox.main_contact_folder(account).unwrap();
    let (name, writable) = s.mailbox.contact_folder(main).map(|f| (f.name.clone(), f.writable)).unwrap();
    for id in ["a b", "\u{7}", " "] {
        let mut odd = team(false, vec![person("c-x", "X")], account);
        if let Some(f) = odd.folder.as_mut() {
            (f.id, f.owner) = (id.into(), FolderOwner::Own);
        }
        assert!(s.run("sync.applyContacts", &json!({"download": odd})).is_err(), "{id:?}");
    }
    assert_eq!(s.mailbox.contact_folder(main).map(|f| (f.name.clone(), f.writable)), Some((name, writable)));
    assert!(s.mailbox.contacts.values().all(|c| c.first != "X"));
}

/// Review of #1935/#1936: an answer naming another of the server's contacts than the one this
/// contact is linked to changes nothing.
#[test]
fn an_answer_about_another_server_contact_changes_nothing() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    let snapshot = s.mailbox.clone();
    let elsewhere = ContactOp { remote: "c-someone-else".into(), ..op.clone() };
    for result in [ContactResult::Done, ContactResult::Refused, ContactResult::Gone, ContactResult::Failed] {
        answer(&mut s, account, &elsewhere, result, "");
        answer(&mut s, account, &op, result, "c-other");
    }
    assert!(s.mailbox == snapshot);
}

/// Review of #1934 (second round): only a whole list read after the answer re-arms a new contact
/// the server made without saying its name.
#[test]
fn a_list_read_before_the_answer_doesnt_send_a_new_contact_again() {
    let (mut s, account) = session();
    run(&mut s, "people.new", json!({"first": "Dee"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    let list = |read_at| ContactsDownload { read_at, ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
    for read_at in [0, NOW - 5, NOW] {
        run(&mut s, "sync.applyContacts", json!({"download": list(read_at)}));
        assert!(upload(&mut s, account).ops.is_empty(), "{read_at}");
    }
    run(&mut s, "sync.applyContacts", json!({"download": list(NOW + 1)}));
    assert_eq!(upload(&mut s, account).ops.len(), 1);
}

/// Review of #1934: a refusal puts back only what was sent, and keeps what was changed since.
#[test]
fn a_refusal_puts_back_only_what_was_sent() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh", "company": "Old Ltd"}));
    let op = upload(&mut s, account).ops.remove(0);
    run(&mut s, "people.edit", json!({"id": bo, "notes": "Met in May", "company": "New Ltd"}));
    answer(&mut s, account, &op, ContactResult::Refused, "");
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.last.as_str(), c.company.as_str(), c.notes.as_str()), ("", "New Ltd", "Met in May"));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Company, ContactField::Notes])]);
}

/// #1917: Microsoft Graph keeps three e-mail addresses and one mobile number. A contact edited here
/// with four and three keeps them all through a change that went up and a download of what the
/// server kept, and the next round has nothing more to send.
#[test]
fn what_graph_has_no_place_for_survives_a_round_trip() {
    let (mut s, account) = session();
    assert!(s.mailbox.account(account).unwrap().keeps_contacts());
    let bo = called(&s, "Bo");
    let emails: Vec<_> = (1..=4).map(|n| json!({"label": "work", "value": format!("bo{n}@example.org")})).collect();
    let phones: Vec<_> = (1..=3).map(|n| json!({"label": "mobile", "value": format!("+44 7700 90000{n}")})).collect();
    run(&mut s, "people.edit", json!({"id": bo, "emails": emails, "phones": phones}));
    let here = s.mailbox.contact(bo).unwrap().clone();
    let op = upload(&mut s, account).ops.remove(0);
    // What goes up is what fits, in order.
    let places = mailcraft_model::contact_sync::graph_places(&op.values.emails, &op.values.phones, &op.values.addresses, &op.values.websites);
    assert_eq!((places.emails, places.mobile, places.business_phones.len()), (vec![0, 1, 2], Some(0), 0));
    answer(&mut s, account, &op, ContactResult::Done, "");
    // The server's copy: the first three addresses and the first mobile number.
    let kept = RemoteContact {
        change_key: "ck-c-bo-2".into(),
        emails: here.emails.iter().take(3).map(|e| Labeled::new("", e.value.clone())).collect(),
        phones: vec![Labeled::new("mobile", here.phones[0].value.clone())],
        ..person("c-bo", "Bo")
    };
    let kept = || kept.clone();
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![kept(), person("c-cy", "Cy")])}));
    let c = s.mailbox.contact(bo).unwrap();
    let values = |list: &[Labeled]| list.iter().map(|e| e.value.clone()).collect::<Vec<_>>();
    assert_eq!(values(&c.emails), values(&here.emails));
    assert_eq!(values(&c.phones), values(&here.phones));
    assert!(upload(&mut s, account).ops.is_empty(), "nothing more to send: {:?}", s.mailbox.contact_changes);
    // Read again: the overflow isn't doubled.
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![kept(), person("c-cy", "Cy")])}));
    assert_eq!(values(&s.mailbox.contact(bo).unwrap().emails), values(&here.emails));
}

/// #1917: people.get names what the server has no place for, and nothing is refused for it: a
/// fifth address is taken as readily as a first. On this computer nothing is named.
#[test]
fn people_get_names_what_stays_on_this_computer() {
    let (mut s, _) = session();
    let bo = called(&s, "Bo");
    let emails: Vec<_> = (1..=5).map(|n| json!({"label": "work", "value": format!("bo{n}@example.org")})).collect();
    let phones = [json!({"label": "mobile", "value": "+44 7700 900001"}), json!({"label": "mobile", "value": "+44 7700 900002"})];
    run(&mut s, "people.edit", json!({"id": bo, "emails": emails, "phones": phones}));
    let got = run(&mut s, "people.get", json!({"id": bo}));
    assert_eq!(got["emails"].as_array().map(Vec::len), Some(5));
    assert_eq!(got["localOnly"], json!({"emails": [3, 4], "phones": [1], "addresses": [], "websites": []}));
    // What fits names nothing.
    let cy = called(&s, "Cy");
    assert!(run(&mut s, "people.get", json!({"id": cy})).get("localOnly").is_none());
    // On this computer, any number, nothing named.
    let here = run(&mut s, "people.new", json!({"first": "Di", "emails": emails, "folder": 0}))["id"].as_u64().unwrap();
    let got = run(&mut s, "people.get", json!({"id": here}));
    assert_eq!((got["emails"].as_array().map(Vec::len), got.get("localOnly")), (Some(5), None));
}

/// Review of #1937: when the server lets one of its three addresses go, the one kept only here
/// takes its place and goes up, so the next read doesn't take it for one the server deleted.
#[test]
fn a_place_graph_lets_go_is_taken_by_what_was_kept_here_and_it_goes_up() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    let address = |n: &str| Labeled::new("", format!("{n}@example.org"));
    let emails: Vec<_> = ["a", "b", "c", "d"].iter().map(|n| json!({"label": "", "value": format!("{n}@example.org")})).collect();
    run(&mut s, "people.edit", json!({"id": bo, "emails": emails}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    let server = |list: &[&str], key: &str| RemoteContact {
        change_key: key.into(),
        emails: list.iter().map(|n| address(n)).collect(),
        ..person("c-bo", "Bo")
    };
    let read = |s: &mut Session, list: &[&str], key: &str| {
        run(s, "sync.applyContacts", json!({"download": download(account, vec![server(list, key), person("c-cy", "Cy")])}));
        s.mailbox.contact(bo).unwrap().emails.iter().map(|e| e.value.clone()).collect::<Vec<_>>()
    };
    assert_eq!(read(&mut s, &["a", "b", "c"], "k2"), ["a@example.org", "b@example.org", "c@example.org", "d@example.org"]);
    assert!(upload(&mut s, account).ops.is_empty());
    // b deleted in Outlook: d has a place now. It stays, b doesn't come back, and d goes up.
    assert_eq!(read(&mut s, &["a", "c"], "k3"), ["a@example.org", "c@example.org", "d@example.org"]);
    assert_eq!(read(&mut s, &["a", "c"], "k3"), ["a@example.org", "c@example.org", "d@example.org"], "read again before it went");
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!(op.fields.iter().copied().collect::<Vec<_>>(), [ContactField::Emails]);
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert_eq!(read(&mut s, &["a", "c", "d"], "k4"), ["a@example.org", "c@example.org", "d@example.org"]);
    assert!(upload(&mut s, account).ops.is_empty());
}

/// Review of #1937: what the owner changed after a change went up to a shared folder that then
/// refused it stays noted (held while the folder can only be read), and isn't lost to a read.
#[test]
fn a_newer_edit_outlives_a_shared_folders_refusal() {
    let (mut s, account) = session();
    let shared = RemoteContactFolder {
        id: "f-leads".into(),
        name: "Leads".into(),
        owner: FolderOwner::Mailbox("sales@example.org".into()),
        writable: true,
        ..Default::default()
    };
    let leads = |s: &mut Session| {
        run(
            s,
            "sync.applyContacts",
            json!({"download": ContactsDownload { folder: Some(shared.clone()), ..download(account, vec![person("c-di", "Di")]) }}),
        )
    };
    leads(&mut s);
    let di = called(&s, "Di");
    run(&mut s, "people.edit", json!({"id": di, "last": "Ray"}));
    let op = upload(&mut s, account).ops.remove(0);
    run(&mut s, "people.edit", json!({"id": di, "notes": "Met in May"}));
    answer(&mut s, account, &op, ContactResult::Denied, "");
    let c = s.mailbox.contact(di).unwrap();
    assert_eq!((c.last.as_str(), c.notes.as_str()), ("", "Met in May"));
    assert_eq!(notes(&s), [(di, ContactChangeKind::Change, vec![ContactField::Notes])]);
    assert!(upload(&mut s, account).ops.is_empty(), "held while the folder can only be read");
    s.mailbox.contact_folders.iter_mut().filter(|f| f.remote == "f-leads").for_each(|f| f.writable = false);
    leads(&mut s);
    assert_eq!(s.mailbox.contact(di).unwrap().notes, "Met in May");
}

/// Review of #1937: two refusals in one answer from the same shared folder each keep what the
/// owner changed since.
#[test]
fn two_refusals_in_one_answer_keep_both_newer_edits() {
    let (mut s, account) = session();
    let shared = RemoteContactFolder {
        id: "f-leads".into(),
        name: "Leads".into(),
        owner: FolderOwner::Mailbox("sales@example.org".into()),
        writable: true,
        ..Default::default()
    };
    let both = vec![person("c-di", "Di"), person("c-ed", "Ed")];
    run(&mut s, "sync.applyContacts", json!({"download": ContactsDownload { folder: Some(shared), ..download(account, both) }}));
    let (di, ed) = (called(&s, "Di"), called(&s, "Ed"));
    for who in [di, ed] {
        run(&mut s, "people.edit", json!({"id": who, "last": "Ray"}));
    }
    let ops = upload(&mut s, account).ops;
    assert_eq!(ops.len(), 2);
    for who in [di, ed] {
        run(&mut s, "people.edit", json!({"id": who, "notes": "Met in May"}));
    }
    let outcomes = ops.iter().map(|op| ContactOutcome { op: op.clone(), result: ContactResult::Denied, ..Default::default() }).collect();
    run(&mut s, "sync.applyContactChanges", json!({"result": ContactsUploaded { account, email: EMAIL.into(), outcomes, ..Default::default() }}));
    for who in [di, ed] {
        let c = s.mailbox.contact(who).unwrap();
        assert_eq!((c.last.as_str(), c.notes.as_str()), ("", "Met in May"));
    }
    assert_eq!(notes(&s), [(di, ContactChangeKind::Change, vec![ContactField::Notes]), (ed, ContactChangeKind::Change, vec![ContactField::Notes])]);
    assert!(s.mailbox.contact_folders.iter().any(|f| f.remote == "f-leads" && !f.writable));
}

/// Review of #1937: a whole read of a folder the server has nothing in drops the position the
/// server forgot, and what it no longer has goes.
#[test]
fn a_whole_empty_read_drops_a_forgotten_position() {
    let (mut s, account) = session();
    let main = s.mailbox.main_contact_folder(account).unwrap();
    let stale = "https://graph.microsoft.com/v1.0/me/contactFolders/f/contacts/delta?$deltatoken=1";
    s.mailbox.contact_folders.iter_mut().filter(|f| f.id == main).for_each(|f| f.delta = stale.into());
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![])}));
    assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, "");
    assert!(s.mailbox.contacts.values().all(|c| c.folder != main));
    // An incomplete one keeps it.
    s.mailbox.contact_folders.iter_mut().filter(|f| f.id == main).for_each(|f| f.delta = stale.into());
    run(&mut s, "sync.applyContacts", json!({"download": ContactsDownload { complete: false, ..download(account, vec![]) }}));
    assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, stale);
}

/// Review of #1937 (fourth round): a new contact made there without its name heard, then undone
/// here, is deleted there once a download shows it, not taken in again; one a list read after
/// doesn't show is let go.
#[test]
fn a_new_contact_undone_before_its_name_was_heard_is_deleted_there() {
    let (mut s, account) = session();
    let dee = run(&mut s, "people.new", json!({"first": "Dee"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.mailbox.contact(dee).is_none() && upload(&mut s, account).ops.is_empty());
    let theirs = RemoteContact { id: "c-dee".into(), change_key: "ck-dee".into(), ..op.values.clone() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    assert!(s.mailbox.contacts.values().all(|c| c.first != "Dee"));
    let gone = upload(&mut s, account).ops.remove(0);
    assert_eq!((gone.kind, gone.remote.as_str()), (ContactChangeKind::Delete, "c-dee"));
    answer(&mut s, account, &gone, ContactResult::Done, "");
    assert!(s.mailbox.contact_changes.is_empty());
    // Undone again, and not made there after all: a list read after the answer lets it go.
    let (mut s, account) = session();
    run(&mut s, "people.new", json!({"first": "Dee"}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    run(&mut s, "edit.undo", json!({}));
    let list = |read_at| ContactsDownload { read_at, ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
    run(&mut s, "sync.applyContacts", json!({"download": list(NOW - 1)}));
    assert_eq!(s.mailbox.contact_changes.len(), 1, "a list read before says nothing");
    run(&mut s, "sync.applyContacts", json!({"download": list(NOW + 1)}));
    assert!(s.mailbox.contact_changes.is_empty() && upload(&mut s, account).ops.is_empty());
}

/// Review of #1937 (fourth round): a download that came before the answer, not yet showing the
/// change: what the server took, and is still so here, isn't sent again.
#[test]
fn an_answer_after_a_download_retires_what_the_server_took() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.edit", json!({"id": bo, "last": "Marsh"}));
    let op = upload(&mut s, account).ops.remove(0);
    let older = RemoteContact { company: "Example Ltd".into(), change_key: "ck-c-bo-2".into(), ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![older, person("c-cy", "Cy")])}));
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Last])]);
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert!(s.mailbox.contact_changes.is_empty(), "{:?}", notes(&s));
    let c = s.mailbox.contact(bo).unwrap();
    assert_eq!((c.last.as_str(), c.company.as_str(), c.origin.change_key.as_str()), ("Marsh", "Example Ltd", "ck-c-bo-2"));
}

/// Review of #1934 (fifth round): a new contact whose try failed, then undone, waits for a list
/// read after that try; and when the server lists it without its categories, the deletion
/// that goes up remembers those sent.
#[test]
fn a_failed_new_contact_undone_waits_for_a_later_list_and_keeps_its_categories() {
    let failed = |s: &mut Session, account| {
        run(s, "people.new", json!({"first": "Dee", "categories": ["Red category"]}));
        let op = upload(s, account).ops.remove(0);
        let outcome = ContactOutcome { op: op.clone(), result: ContactResult::Failed, ..Default::default() };
        let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
        run(s, "sync.applyContactChanges", json!({"result": uploaded}));
        run(s, "edit.undo", json!({}));
        op
    };
    let (mut s, account) = session();
    failed(&mut s, account);
    let list = |read_at| ContactsDownload { read_at, ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
    run(&mut s, "sync.applyContacts", json!({"download": list(NOW - 1)}));
    assert_eq!(s.mailbox.contact_changes.len(), 1, "a list read before the try says nothing");
    run(&mut s, "sync.applyContacts", json!({"download": list(NOW + 1)}));
    assert!(s.mailbox.contact_changes.is_empty() && upload(&mut s, account).ops.is_empty());

    let (mut s, account) = session();
    let op = failed(&mut s, account);
    let theirs = RemoteContact { id: "c-dee".into(), change_key: "ck-dee".into(), categories: None, ..op.values };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    let note = &s.mailbox.contact_changes[0];
    assert_eq!(note.kind, ContactChangeKind::Delete);
    assert_eq!(note.base.as_ref().map(|b| b.categories.clone()), Some(vec!["Red category".to_string()]));
}

/// Review of #2330: a new contact the server took nothing of, whatever the status (a refusal made
/// to a sign-in let go of), isn't taken for sent: deleted here, it is never matched with another
/// of the server's contacts of the same name, and that one is not deleted there.
#[test]
fn a_new_contact_the_server_took_nothing_of_is_never_a_twin() {
    let (mut s, account) = session();
    let dee = run(&mut s, "people.new", json!({"first": "Dee", "email": "dee@example.org"}))["id"].as_u64().unwrap();
    let op = upload(&mut s, account).ops.remove(0);
    let outcome = ContactOutcome { op: op.clone(), result: ContactResult::Failed, status: 403, taken_nothing: true, ..Default::default() };
    let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
    run(&mut s, "sync.applyContactChanges", json!({"result": uploaded}));
    assert!(!s.mailbox.contact_changes[0].sent);
    run(&mut s, "people.delete", json!({"id": dee}));
    let theirs = RemoteContact { id: "c-other".into(), change_key: "ck-other".into(), ..op.values.clone() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), theirs])}));
    assert!(s.mailbox.contact_changes.iter().all(|c| c.kind != ContactChangeKind::Delete), "{:?}", notes(&s));
    assert!(s.mailbox.contacts.values().any(|c| c.origin.id == "c-other"), "the server's Dee is taken in");
}

/// A body with no name to show is no line for the list — yet it is the server's word that the
/// id stands: the whole list may not treat that id as gone and drop the Delete queued here for
/// it, or the deletion vanishes from the queue while the server never heard it (#1270 review
/// round 37).
#[test]
fn a_nameless_body_holds_its_queued_delete() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    run(&mut s, "people.delete", json!({"id": bo}));
    assert!(
        s.mailbox.contact_changes.iter().any(|c| c.kind == ContactChangeKind::Delete && c.remote == "c-bo"),
        "the Delete waits with the server's id"
    );
    // (The whole list answers Bo with a body that has no name at all: nothing to keep here,
    // and no absence either.)
    let nameless = RemoteContact { id: "c-bo".into(), change_key: "ck-c-bo-2".into(), ..Default::default() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-cy", "Cy"), nameless])}));
    assert!(
        s.mailbox.contact_changes.iter().any(|c| c.kind == ContactChangeKind::Delete && c.remote == "c-bo"),
        "the server returned a body: the queued Delete waits for the server, not for the list"
    );
    assert!(s.mailbox.contacts.values().all(|c| c.origin.id != "c-bo"), "the nameless body is no contact to add");
    let op = upload(&mut s, account).ops.remove(0);
    assert_eq!((op.kind, op.remote.as_str()), (ContactChangeKind::Delete, "c-bo"), "the Delete still goes up");
}

/// A card shown here whose server copy, in a whole list, lost every name goes with the list's
/// sweep as it always did: the body says the id stands, which holds a queued Delete back, but
/// it is no reason to keep showing details the server no longer says (CodeRabbit on #3093).
#[test]
fn a_nameless_body_in_a_whole_list_takes_the_shown_card_away() {
    let (mut s, account) = session();
    assert!(s.mailbox.contacts.values().any(|c| c.origin.id == "c-bo"), "Bo is shown");
    let nameless = RemoteContact { id: "c-bo".into(), change_key: "ck-c-bo-2".into(), ..Default::default() };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-cy", "Cy"), nameless])}));
    assert!(s.mailbox.contacts.values().all(|c| c.origin.id != "c-bo"), "the card whose server copy has nothing to show goes");
    assert!(s.mailbox.contacts.values().any(|c| c.origin.id == "c-cy"), "the others stay");
}

#[test]
fn a_successful_create_awaiting_confirmation_clears_the_previous_error() {
    let (mut s, account) = session();
    run(&mut s, "people.new", json!({"first": "Dee", "email": "dee@example.org"}));
    let op = upload(&mut s, account).ops.remove(0);
    let error = "The server was busy";
    let outcome = ContactOutcome { op, result: ContactResult::Failed, error: error.into(), taken_nothing: true, ..Default::default() };
    let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: vec![outcome], ..Default::default() };
    super::apply_contact_outcomes(&mut s, &uploaded).unwrap();
    assert_eq!(s.mailbox.contact_changes[0].error, error);

    super::retry_contact_changes(&mut s, account);
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert_eq!(s.mailbox.contact_changes[0].unconfirmed, NOW);
    assert!(s.mailbox.contact_changes[0].error.is_empty(), "a successful retry clears the old error");
    assert!(upload(&mut s, account).ops.is_empty());
}

/// #3036: an address edited and sent up says the new text in its server entry now, so the key it
/// keeps here reads as that text: a second edit before the next download still edits that entry
/// (its hidden parts stay with it) rather than making a new one and deleting it. One edited again
/// while the first was on its way reads as what was sent too.
#[test]
fn an_address_sent_up_reads_as_what_it_was_sent_as() {
    let (mut s, account) = session();
    let old = mailcraft_model::PostalAddress { label: "home".into(), street: "1 Hill Street".into(), key: "k1".into(), ..Default::default() };
    let old = mailcraft_model::PostalAddress { read_as: old.said(), ..old };
    let other = mailcraft_model::PostalAddress { street: "2 Dock Road".into(), key: "k2".into(), ..old.clone() };
    let other = mailcraft_model::PostalAddress { read_as: other.said(), ..other };
    let bo = RemoteContact { addresses: vec![old, other], ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![bo])}));
    let bo = called(&s, "Bo");
    let edit = |s: &mut Session, streets: [&str; 2]| {
        let mut listed = run(s, "people.get", json!({"id": bo}))["addresses"].clone();
        listed[0]["street"] = json!(streets[0]);
        listed[1]["street"] = json!(streets[1]);
        run(s, "people.edit", json!({"id": bo, "addresses": listed}));
    };
    edit(&mut s, ["3 Hill Street", "4 Dock Road"]);
    let op = upload(&mut s, account).ops.remove(0);
    // Edited again while on its way: the first address.
    edit(&mut s, ["6 Hill Street", "4 Dock Road"]);
    answer(&mut s, account, &op, ContactResult::Done, "");
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Addresses])]);
    // Before any download, the next upload names both entries as the server has them now.
    let op = upload(&mut s, account).ops.remove(0);
    let sent: Vec<(&str, &str, &str)> = op.values.addresses.iter().map(|a| (a.street.as_str(), a.key.as_str(), a.read_as.as_str())).collect();
    let said = |street: &str| mailcraft_model::PostalAddress { label: "home".into(), street: street.into(), ..Default::default() }.said();
    assert_eq!(sent, [("6 Hill Street", "k1", said("3 Hill Street").as_str()), ("4 Dock Road", "k2", said("4 Dock Road").as_str())]);
}

/// #3036: a command that gives an address another address's key (home's text with work's key,
/// as pairing keys by position can) sends neither key: each address then finds its own entry by
/// its text, so work's hidden parts (an apartment, coordinates) never land on home's street.
#[test]
fn an_address_with_another_addresss_key_keeps_neither() {
    let (mut s, account) = session();
    let home = mailcraft_model::PostalAddress { label: "home".into(), street: "1 Hill Street".into(), key: "a1".into(), ..Default::default() };
    let home = mailcraft_model::PostalAddress { read_as: home.said(), ..home };
    let work = mailcraft_model::PostalAddress { label: "work".into(), street: "2 Dock Road".into(), key: "a2".into(), ..Default::default() };
    let work = mailcraft_model::PostalAddress { read_as: work.said(), ..work };
    let bo = RemoteContact { addresses: vec![home, work], ..person("c-bo", "Bo") };
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![bo])}));
    let bo = called(&s, "Bo");
    let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
    listed[0]["key"] = json!("a2");
    listed[1]["key"] = json!("a1");
    run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
    let op = upload(&mut s, account).ops.remove(0);
    let sent: Vec<(&str, &str, &str)> = op.values.addresses.iter().map(|a| (a.street.as_str(), a.key.as_str(), a.read_as.as_str())).collect();
    assert_eq!(sent, [("1 Hill Street", "", ""), ("2 Dock Road", "", "")]);
}

/// An address as a JMAP card says it, read under `key`: label, street, city.
fn keyed(key: &str, label: &str, street: &str, city: &str) -> PostalAddress {
    let a = PostalAddress { label: label.into(), street: street.into(), city: city.into(), ..Default::default() };
    PostalAddress { key: key.into(), read_as: a.said(), ..a }
}

/// What goes up of Bo's addresses: street and key.
fn addresses_sent(op: &ContactOp) -> Vec<(&str, &str)> {
    op.values.addresses.iter().map(|a| (a.street.as_str(), a.key.as_str())).collect()
}

/// #3105: keys swapped in a command that edits an address too: the edited one keeps no other
/// address's key either, so nothing hidden of the one follows it to the other. An address edited
/// under its own key keeps it, whatever it has in common with the others.
#[test]
fn an_edited_address_with_another_addresss_key_keeps_neither() {
    let edited = |rows: [(&str, &str, &str, &str); 2]| {
        let (mut s, account) = session();
        let addresses = vec![keyed("a1", "home", "1 Hill Street", "Hull"), keyed("a2", "work", "2 Dock Road", "York")];
        run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![RemoteContact { addresses, ..person("c-bo", "Bo") }])}));
        let list: Vec<Value> = rows.iter().map(|(k, l, st, c)| json!({"key": k, "label": l, "street": st, "city": c})).collect();
        let bo = called(&s, "Bo");
        run(&mut s, "people.edit", json!({"id": bo, "addresses": list}));
        let op = upload(&mut s, account).ops.remove(0);
        op.values.addresses.into_iter().map(|a| a.key).collect::<Vec<_>>()
    };
    // Swapped, one edited (in full, so only the other row tells), then both.
    assert_eq!(edited([("a2", "home", "1 Hill Street", "Hull"), ("a1", "other", "5 Station Lane", "Leeds")]), ["", ""]);
    assert_eq!(edited([("a2", "home", "3 Hill Street", "Hull"), ("a1", "work", "4 Dock Road", "York")]), ["", ""]);
    // Its own key: moved to another town, a new label, its town filled in as the other's.
    assert_eq!(edited([("a1", "home", "9 Quay", "Bath"), ("a2", "work", "2 Dock Road", "York")]), ["a1", "a2"]);
    assert_eq!(edited([("a1", "work", "9 Quay", "York"), ("a2", "work", "2 Dock Road", "York")]), ["a1", "a2"]);
    assert_eq!(edited([("a1", "work", "9 Quay", "York"), ("a2", "work", "22 Dock Road", "York")]), ["a1", "a2"]);
    assert_eq!(edited([("a1", "work", "1 Hill Street", "York"), ("a2", "work", "2 Dock Road", "York")]), ["a1", "a2"]);
    // The known limit: each under its own key, but edited into more of the other than of itself.
    // The command for a swap with both edited is the same, so neither keeps its key.
    assert_eq!(edited([("a1", "work", "3 Hill Street", "York"), ("a2", "home", "4 Dock Road", "Hull")]), ["", ""]);
}

/// An address another device added, read before the owner's change goes up and deleted here while that is
/// on its way, is deleted there too, though the list is as the owner first wrote it then.
#[test]
fn an_address_that_came_and_is_deleted_during_the_send_stays_deleted() {
    for result in [ContactResult::Done, ContactResult::Refused] {
        let (mut s, account) = session();
        let (a1, a2) = (keyed("a1", "home", "1 Hill Street", "Hull"), keyed("a2", "work", "2 Dock Road", "York"));
        let read = |s: &mut Session, key: &str, addresses: Vec<PostalAddress>| {
            let bo = RemoteContact { addresses, change_key: key.into(), ..person("c-bo", "Bo") };
            run(s, "sync.applyContacts", json!({"download": download(account, vec![bo])}));
        };
        read(&mut s, "k1", vec![a1.clone()]);
        let bo = called(&s, "Bo");
        let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
        listed.as_array_mut().unwrap().push(json!({"label": "other", "street": "9 Mill Lane"}));
        run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
        read(&mut s, "k2", vec![a1, a2]);
        let op = upload(&mut s, account).ops.remove(0);
        assert_eq!(op.values.addresses.len(), 3);
        let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
        listed.as_array_mut().unwrap().retain(|a| a["street"] != "2 Dock Road");
        run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
        answer(&mut s, account, &op, result, "");
        assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Addresses])], "{result:?}");
        let sent = upload(&mut s, account).ops.remove(0);
        assert!(!addresses_sent(&sent).iter().any(|(street, _)| *street == "2 Dock Road"), "{result:?}");
    }
}

/// More refusals than are said one by one: how many more there were is said.
#[test]
fn refusals_past_the_last_line_are_counted() {
    let (mut s, account) = session();
    let many: Vec<RemoteContact> = (0..22).map(|n| person(&format!("c-{n}"), &format!("Person{n}"))).collect();
    run(&mut s, "sync.applyContacts", json!({"download": download(account, many)}));
    for n in 0..22 {
        let id = called(&s, &format!("Person{n}"));
        run(&mut s, "people.edit", json!({"id": id, "notes": "Met in May"}));
    }
    let outcomes = upload(&mut s, account).ops.into_iter().map(|op| ContactOutcome { op, result: ContactResult::Refused, ..Default::default() });
    let uploaded = ContactsUploaded { account, email: EMAIL.into(), outcomes: outcomes.collect(), ..Default::default() };
    let applied = run(&mut s, "sync.applyContactChanges", json!({"result": uploaded}));
    let said = applied["messages"].as_array().unwrap();
    assert_eq!((said.len(), said[20].as_str().unwrap()), (21, "And 2 more changes were put back."));
}

/// An address another device adds while the owner's change of another is on its way is no change of the
/// owner's: once that change is refused nothing waits, and an address deleted there isn't sent back.
#[test]
fn an_address_that_came_while_a_refused_change_was_on_its_way_sends_nothing_back() {
    let (mut s, account) = session();
    let mut addresses = vec![keyed("a1", "home", "1 Hill Street", "Hull"), keyed("a2", "work", "2 Dock Road", "York")];
    let read = |s: &mut Session, key: &str, addresses: &[PostalAddress]| {
        let bo = RemoteContact { addresses: addresses.to_vec(), change_key: key.into(), ..person("c-bo", "Bo") };
        run(s, "sync.applyContacts", json!({"download": download(account, vec![bo])}));
    };
    read(&mut s, "k1", &addresses);
    let bo = called(&s, "Bo");
    let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
    listed[0]["street"] = json!("3 Hill Street");
    run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
    let op = upload(&mut s, account).ops.remove(0);
    addresses.push(keyed("a3", "other", "9 Mill Lane", "Leeds"));
    read(&mut s, "k2", &addresses);
    answer(&mut s, account, &op, ContactResult::Refused, "");
    assert_eq!(notes(&s), [], "refused, and that is said");
    addresses.remove(1);
    read(&mut s, "k3", &addresses);
    assert_eq!(notes(&s), []);
    let here: Vec<String> = s.mailbox.contact(bo).unwrap().addresses.iter().map(|a| a.street.clone()).collect();
    assert_eq!(here, ["1 Hill Street", "9 Mill Lane"]);
}

/// #3105: two addresses that say the same, one of them edited: it keeps its key.
#[test]
fn one_of_two_addresses_that_say_the_same_is_edited_under_its_key() {
    let (mut s, account) = session();
    let addresses = vec![keyed("a1", "home", "1 Hill Street", ""), keyed("a2", "home", "1 Hill Street", "")];
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![RemoteContact { addresses, ..person("c-bo", "Bo") }])}));
    let bo = called(&s, "Bo");
    let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
    listed[0]["street"] = json!("9 Quay");
    run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
    assert_eq!(addresses_sent(&upload(&mut s, account).ops[0]), [("9 Quay", "a1"), ("1 Hill Street", "a2")]);
}

/// #3041: another device puts another e-mail address, number and postal address first while a change
/// to each list waits here: the download takes that order in beside the change. One the owner put
/// in another order here stays in that.
#[test]
fn an_order_given_elsewhere_while_a_change_waits_is_taken_in() {
    for moved in [false, true] {
        let (mut s, account) = session();
        let bo_with = |turned: bool| {
            let mut bo = person("c-bo", "Bo");
            bo.emails = vec![Labeled::new("work", "one@example.org"), Labeled::new("home", "two@example.org")];
            bo.phones = vec![Labeled::new("work", "+1 555 0100"), Labeled::new("home", "+1 555 0101")];
            bo.addresses = vec![keyed("a1", "home", "1 Hill Street", ""), keyed("a2", "work", "2 Dock Road", "")];
            if turned {
                bo.emails.reverse();
                bo.phones.reverse();
                bo.addresses.reverse();
            }
            download(account, vec![bo])
        };
        run(&mut s, "sync.applyContacts", json!({"download": bo_with(false)}));
        let bo = called(&s, "Bo");
        let mut now = run(&mut s, "people.get", json!({"id": bo}));
        let mut edit = json!({"id": bo});
        for (list, part) in [("emails", "label"), ("phones", "label"), ("addresses", "city")] {
            now[list][0][part] = json!("other");
            if moved {
                now[list].as_array_mut().unwrap().reverse();
            }
            edit[list] = now[list].clone();
        }
        run(&mut s, "people.edit", edit);
        // Twice: the second changes nothing, and the order goes up as it is here.
        for _ in 0..2 {
            run(&mut s, "sync.applyContacts", json!({"download": bo_with(!moved)}));
            let op = upload(&mut s, account).ops.remove(0);
            let values = |list: &[Labeled]| list.iter().map(|l| format!("{} {}", l.label, l.value)).collect::<Vec<_>>();
            assert_eq!(values(&op.values.emails), ["home two@example.org", "other one@example.org"], "{moved}");
            assert_eq!(values(&op.values.phones), ["home +1 555 0101", "other +1 555 0100"], "{moved}");
            assert_eq!(op.values.addresses.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), ["a2", "a1"], "{moved}");
        }
    }
}

/// #3105: another device adds an address while a change to the addresses waits here: the download
/// takes it in beside the change, it goes up with it, and removed here afterwards it goes. An
/// address removed here before stays removed.
#[test]
fn an_address_added_elsewhere_while_a_change_waits_is_taken_in() {
    let (mut s, account) = session();
    let (one, two, came) = (keyed("a1", "home", "1 Hill Street", ""), keyed("a2", "work", "2 Dock Road", ""), keyed("a3", "other", "9 Oak Ave", ""));
    let bo_with = |addresses: Vec<PostalAddress>| download(account, vec![RemoteContact { addresses, ..person("c-bo", "Bo") }]);
    run(&mut s, "sync.applyContacts", json!({"download": bo_with(vec![one.clone(), two.clone()])}));
    let bo = called(&s, "Bo");
    let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
    listed[0]["street"] = json!("3 Hill Street");
    listed.as_array_mut().unwrap().remove(1);
    run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
    let op = upload(&mut s, account).ops.remove(0);
    let known = |op: &ContactOp| op.known_addresses.iter().flatten().map(|a| a.key.clone()).collect::<Vec<_>>();
    assert_eq!(addresses_sent(&op), [("3 Hill Street", "a1")]);
    assert_eq!(known(&op), ["a1", "a2"]);
    // Twice: the second changes nothing.
    for _ in 0..2 {
        run(&mut s, "sync.applyContacts", json!({"download": bo_with(vec![one.clone(), two.clone(), came.clone()])}));
        let op = upload(&mut s, account).ops.remove(0);
        assert_eq!(addresses_sent(&op), [("3 Hill Street", "a1"), ("9 Oak Ave", "a3")]);
        assert_eq!(known(&op), ["a1", "a2", "a3"]);
    }
    let mut listed = run(&mut s, "people.get", json!({"id": bo}))["addresses"].clone();
    listed.as_array_mut().unwrap().remove(1);
    run(&mut s, "people.edit", json!({"id": bo, "addresses": listed}));
    run(&mut s, "sync.applyContacts", json!({"download": bo_with(vec![one, two, came])}));
    assert_eq!(addresses_sent(&upload(&mut s, account).ops[0]), [("3 Hill Street", "a1")]);
}

/// #3105: what counts as added elsewhere, read beside a change that waits: not the owner's own
/// address that arrived (new, or under a new key as its entry had changed), and also beside one
/// the server took that has no key here yet, edited again since.
#[test]
fn the_owners_own_address_that_arrived_is_not_one_added_elsewhere() {
    let (one, own, came) = (keyed("a1", "home", "1 Hill Street", ""), keyed("a4", "work", "7 Ropery Row", ""), keyed("a3", "other", "9 Oak Ave", ""));
    let read_with = |known: &[PostalAddress], mine: &[PostalAddress], theirs: &[PostalAddress]| {
        let list = mailcraft_model::contact_sync::with_addresses_that_came(mine, known, theirs);
        assert!(list.iter().zip(mine).all(|(a, b)| a.text() == b.text()));
        // The one that arrived has its key.
        assert!(list.iter().zip(mine).all(|(a, b)| a.key == b.key || (b.key.is_empty() && a.key == "a4" && a.read_as == own.read_as)));
        list.into_iter().skip(mine.len()).map(|a| a.key).collect::<Vec<_>>()
    };
    let unkeyed = PostalAddress { label: "Business".into(), ..own.text() };
    let edited = PostalAddress { street: "8 Ropery Row".into(), ..unkeyed.clone() };
    let theirs = [one.clone(), came.clone(), own.clone()];
    // New here, its answer lost.
    assert_eq!(read_with(std::slice::from_ref(&one), &[one.clone(), unkeyed.clone()], &theirs), ["a3"]);
    // Under its old key here still.
    assert_eq!(read_with(std::slice::from_ref(&one), &[PostalAddress { key: "a1".into(), ..unkeyed.clone() }], &[own.clone(), came.clone()]), ["a3"]);
    // Taken by the server (so in what it is known to have), and edited or removed since.
    assert_eq!(read_with(&[one.clone(), unkeyed.clone()], &[one.clone(), edited], &theirs), ["a3"]);
    assert_eq!(read_with(&[one.clone(), unkeyed], &[one], &theirs), ["a3"]);
}

/// #3105: another device changes an address under its key while a change to the addresses waits
/// here. As it was here: the new one takes its place. Edited here too: both stay, the key with the
/// one that has it there. Removed here: the new one is taken in. Unchanged there, or under a new
/// key: nothing comes back and nothing is there twice.
#[test]
fn an_address_changed_elsewhere_while_a_change_waits_is_taken_in() {
    let (x, w, y) = (keyed("a1", "home", "1 Hill Street", "Hull"), keyed("a2", "work", "2 Dock Road", ""), keyed("a1", "home", "9 Oak Ave", "York"));
    let after = |list: Value, theirs: &[&PostalAddress]| {
        let (mut s, account) = session();
        let bo_with = |addresses: Vec<PostalAddress>| download(account, vec![RemoteContact { addresses, ..person("c-bo", "Bo") }]);
        run(&mut s, "sync.applyContacts", json!({"download": bo_with(vec![x.clone(), w.clone()])}));
        let bo = called(&s, "Bo");
        run(&mut s, "people.edit", json!({"id": bo, "addresses": list}));
        let theirs: Vec<PostalAddress> = theirs.iter().map(|a| (*a).clone()).collect();
        let sent = |s: &mut Session| {
            let ops = upload(s, account).ops;
            ops.iter().flat_map(addresses_sent).map(|(street, key)| format!("{street} {key}")).collect::<Vec<_>>()
        };
        run(&mut s, "sync.applyContacts", json!({"download": bo_with(theirs.clone())}));
        let once = sent(&mut s);
        // The second changes nothing.
        run(&mut s, "sync.applyContacts", json!({"download": bo_with(theirs)}));
        assert_eq!(sent(&mut s), once);
        once
    };
    let row = |a: &PostalAddress| json!({"key": a.key, "label": a.label, "street": a.street, "city": a.city});
    let (added, edited) =
        (json!({"label": "other", "street": "5 New Row"}), json!({"key": "a1", "label": "home", "street": "3 Hill Street", "city": "Hull"}));
    assert_eq!(after(json!([row(&x), row(&w), added]), &[&y, &w]), ["9 Oak Ave a1", "2 Dock Road a2", "5 New Row "]);
    assert_eq!(after(json!([edited, row(&w)]), &[&y, &w]), ["3 Hill Street ", "9 Oak Ave a1", "2 Dock Road a2"]);
    assert_eq!(after(json!([row(&w), added]), &[&y, &w]), ["9 Oak Ave a1", "5 New Row ", "2 Dock Road a2"]);
    assert_eq!(after(json!([edited, row(&w)]), &[&x, &w]), ["3 Hill Street a1", "2 Dock Road a2"]);
    assert_eq!(after(json!([row(&w), added]), &[&x, &w]), ["2 Dock Road a2", "5 New Row "]);
    // Changed there into the one added here: it is there once, so nothing is left to send.
    let same = json!({"label": "home", "street": "9 Oak Ave", "city": "York"});
    assert_eq!(after(json!([row(&x), row(&w), same]), &[&y, &w]), Vec::<String>::new());
    // Into the other one's place, which was there before: that one isn't what it became.
    let twin = keyed("a1", "home", "2 Dock Road", "");
    assert_eq!(after(json!([row(&x), row(&w), added]), &[&twin, &w]), ["2 Dock Road a1", "2 Dock Road a2", "5 New Row "]);
    // The server gave its entries new keys: "a1" is another address, and the one it was is there.
    let moved = PostalAddress { key: "a3".into(), ..x.clone() };
    assert_eq!(after(json!([row(&x), row(&w), added]), &[&y, &w, &moved]), ["9 Oak Ave a1", "2 Dock Road a2", "5 New Row ", "1 Hill Street a3"]);
}

/// #3105: two of a contact's addresses at one place (home and work), one changed elsewhere: it isn't
/// back because the other is still there. And one only given another label there takes that.
#[test]
fn one_of_two_addresses_at_a_place_changed_elsewhere_isnt_back() {
    let (home, work) = (keyed("a1", "home", "1 Hill Street", ""), keyed("a5", "work", "1 Hill Street", ""));
    let own = PostalAddress { label: "other".into(), street: "5 New Row".into(), ..Default::default() };
    let known = [home.clone(), work.clone()];
    let mine = [home, work.clone(), own.clone()];
    for came in [keyed("a1", "home", "9 Oak Ave", ""), keyed("a1", "other", "1 Hill Street", "")] {
        let list = mailcraft_model::contact_sync::with_addresses_that_came(&mine, &known, &[came.clone(), work.clone()]);
        assert_eq!(list, [came, work.clone(), own.clone()]);
    }
}

/// #3105: the server gives an address the key of one removed there: it isn't there twice, and
/// removed or edited here it isn't back. (The one removed there goes up again with the list.)
#[test]
fn an_address_given_the_key_of_a_removed_one_is_no_change() {
    let (x, w) = (keyed("a1", "home", "1 Hill Street", ""), keyed("a2", "work", "2 Dock Road", ""));
    let edited = PostalAddress { street: "4 Dock Road".into(), ..w.clone() };
    let theirs = [keyed("a1", "work", "2 Dock Road", "")];
    for mine in [vec![x.clone(), w.clone()], vec![x.clone()], vec![x.clone(), edited]] {
        assert_eq!(mailcraft_model::contact_sync::with_addresses_that_came(&mine, &[x.clone(), w.clone()], &theirs), mine);
    }
}

/// #3105: two addresses at one place. Another device adds the one added here, under another label:
/// the owner's has its key, so its entry stays. It adds one where another address is: it comes too.
#[test]
fn an_address_added_elsewhere_at_the_place_of_another_isnt_lost() {
    let merged = |mine: &[&PostalAddress], known: &[&PostalAddress], theirs: &[&PostalAddress]| {
        let [mine, known, theirs] = [mine, known, theirs].map(|l| l.iter().map(|a| (*a).clone()).collect::<Vec<_>>());
        let list = mailcraft_model::contact_sync::with_addresses_that_came(&mine, &known, &theirs);
        list.into_iter().map(|a| format!("{} {}", a.label, a.key)).collect::<Vec<_>>()
    };
    let (one, home, work) =
        (keyed("a1", "other", "9 Oak Ave", ""), keyed("a2", "home", "1 Hill Street", ""), keyed("a3", "work", "1 Hill Street", ""));
    let own = home.text();
    assert_eq!(merged(&[&one, &own], &[&one], &[&one, &work]), ["other a1", "home a3"]);
    // Both there: the owner's is the one that says the same, whichever comes first.
    assert_eq!(merged(&[&one, &own], &[&one], &[&one, &home, &work]), ["other a1", "home a2", "work a3"]);
    assert_eq!(merged(&[&one, &own], &[&one], &[&one, &work, &home]), ["other a1", "home a2", "work a3"]);
    // Beside one the contact had; not again once known, nor when it was removed here.
    assert_eq!(merged(&[&one, &home], &[&home], &[&home, &work]), ["other a1", "home a2", "work a3"]);
    assert_eq!(merged(&[&one, &home], &[&home, &work], &[&home, &work]), ["other a1", "home a2"]);
    // Two added there at the owner's place, neither under its label: one is it, the other comes too.
    let other = keyed("a4", "other", "1 Hill Street", "");
    assert_eq!(merged(&[&own], &[], &[&work, &other]), ["home a3", "other a4"]);
    // Labelled here as the one added there is: it is there once.
    let relabelled = PostalAddress { label: "work".into(), ..home.clone() };
    assert_eq!(merged(&[&relabelled], &[&home], &[&home, &work]), ["work a2"]);
}

/// The sample mailbox with an Exchange server account whose server has Bo and Cy.
fn ews_session() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let ews = json!({"url": "https://exchange.example.org/EWS/Exchange.asmx", "username": "ada"});
    let account = run(&mut s, "account.add", json!({"email": EMAIL, "kind": "exchange", "ews": ews}))["id"].as_u64().unwrap();
    assert!(s.mailbox.account(account).unwrap().contacts_in_ews());
    run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")])}));
    (s, account)
}

/// #2302: a contact made for an Exchange account with the labels the form offers has them still when
/// it is read back, be it by the id its server gave it or, with no answer heard, as the one that was
/// sent. Nothing goes up a second time for it. Before, its work number and address became
/// "business" ones, and its second home e-mail address a "work" one.
#[test]
fn a_contact_read_back_from_an_exchange_server_keeps_its_labels() {
    for heard in [true, false] {
        let (mut s, account) = ews_session();
        let emails = json!([{"label": "home", "value": "dee@example.org"}, {"label": "home", "value": "dee@example.net"}]);
        let phones = json!([{"label": "fax", "value": "1"}, {"label": "work", "value": "2"}, {"label": "mobile", "value": "3"}]);
        let addresses = json!([{"label": "work", "street": "1 Navy Yard"}]);
        let made = json!({"first": "Dee", "emails": emails, "phones": phones, "addresses": addresses});
        let id = run(&mut s, "people.new", made)["id"].as_u64().unwrap();
        let was = s.mailbox.contact(id).unwrap().clone();
        assert_eq!((was.emails.len(), was.phones.len(), was.addresses.len()), (2, 3, 1));
        let op = upload(&mut s, account).ops.remove(0);
        answer(&mut s, account, &op, ContactResult::Done, if heard { "c-dee" } else { "" });
        let dee = |key: &str| RemoteContact {
            change_key: key.into(),
            emails: vec![Labeled::new("work", "dee@example.net"), Labeled::new("home", "dee@example.org")],
            phones: vec![Labeled::new("business", "2"), Labeled::new("mobile", "3"), Labeled::new("other fax", "1")],
            addresses: vec![PostalAddress { label: "business".into(), street: "1 Navy Yard".into(), ..Default::default() }],
            ..person("c-dee", "Dee")
        };
        for key in ["ck-new", "ck-later"] {
            run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), dee(key)])}));
            let now = s.mailbox.contact(id).unwrap();
            assert_eq!((&now.emails, &now.phones, &now.addresses), (&was.emails, &was.phones, &was.addresses), "heard: {heard}, {key}");
            assert_eq!(now.origin.id, "c-dee");
            assert_eq!(notes(&s), [], "heard: {heard}, {key}");
        }
    }
}

/// #2302: a list read before the server's answer is taken in shows a new contact with another
/// address first than it was sent with. It is still the one that was sent: not a second one, not
/// sent again, and with all it has here alone.
#[test]
fn a_new_contact_an_exchange_server_lists_before_its_answer_is_one_contact() {
    let (mut s, account) = ews_session();
    let emails = json!([{"label": "home", "value": "dee@example.org"}, {"label": "home", "value": "dee@example.net"}]);
    let phones = json!([{"label": "mobile", "value": "1"}, {"label": "mobile", "value": "2"}]);
    let id = run(&mut s, "people.new", json!({"first": "Dee", "emails": emails, "phones": phones}))["id"].as_u64().unwrap();
    s.mailbox.contact_mut(id).unwrap().favorite = true;
    let was = s.mailbox.contact(id).unwrap().clone();
    let op = upload(&mut s, account).ops.remove(0);
    let emails = vec![Labeled::new("work", "dee@example.net"), Labeled::new("home", "dee@example.org")];
    let dee = RemoteContact { emails, phones: vec![Labeled::new("mobile", "1")], ..person("c-dee", "Dee") };
    let list = vec![person("c-bo", "Bo"), person("c-cy", "Cy"), dee];
    run(&mut s, "sync.applyContacts", json!({"download": download(account, list.clone())}));
    answer(&mut s, account, &op, ContactResult::Done, "c-dee");
    assert_eq!(notes(&s), []);
    run(&mut s, "sync.applyContacts", json!({"download": download(account, list)}));
    assert_eq!(s.mailbox.contacts.values().filter(|c| c.first == "Dee").count(), 1);
    let now = s.mailbox.contact(id).expect("the one made here stays");
    assert_eq!((&now.emails, &now.phones, now.favorite), (&was.emails, &was.phones, true));
    assert_eq!(notes(&s), []);
}

/// #2302: which contact on an Exchange server is the one whose answer was lost: the one with the
/// addresses that were sent, in whatever order and with no name too, and nobody else with one of
/// them and the same name, whose data would go under what is here.
#[test]
fn a_new_contact_whose_answer_was_lost_is_told_by_all_its_addresses() {
    let (p, q, z) = ("dee@example.org", "dee@example.net", "team@example.com");
    // The name, the addresses as made here, as the server lists them, and whether it is that one.
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a [(&'a str, &'a str)], bool);
    let cases: [Case; 6] = [
        ("Dee", &[("home", p), ("home", q)], &[("work", q), ("home", p)], true),
        ("Dee", &[("home", p), ("home", q)], &[("work", z), ("home", p)], false),
        ("Dee", &[("home", p), ("home", q)], &[("home", p), ("other", z)], true), // (the first is the same, as before)
        ("Dee", &[("home", p), ("home", q)], &[("work", p), ("home", q)], true),
        ("", &[("home", p), ("home", q)], &[("work", q), ("home", p)], true),
        ("", &[("home", p), ("home", q)], &[("work", z), ("home", q)], false),
    ];
    for (name, made, there, same) in cases {
        let (mut s, account) = ews_session();
        let emails: Vec<Value> = made.iter().map(|(label, value)| json!({"label": label, "value": value})).collect();
        let id = run(&mut s, "people.new", json!({"first": name, "emails": emails}))["id"].as_u64().unwrap();
        let op = upload(&mut s, account).ops.remove(0);
        answer(&mut s, account, &op, ContactResult::Done, "");
        let before = s.mailbox.contacts.len();
        let emails = there.iter().map(|(label, value)| Labeled::new(*label, *value)).collect();
        let listed = RemoteContact { emails, ..person("c-dee", name) };
        run(&mut s, "sync.applyContacts", json!({"download": download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy"), listed])}));
        let linked = s.mailbox.contact(id).unwrap().origin.id == "c-dee";
        assert_eq!((linked, s.mailbox.contacts.len()), (same, before + usize::from(!same)), "{name:?} {made:?} {there:?}");
    }
}

/// #2857: a number kept here that takes a place the server let go is a change to send. With no
/// room in the queue to note it, or in a folder that may only be read, the number stays
/// through every read, recorded as waiting (#3113), and goes up once the change can be noted.
/// Before, it was saved unnoted, and the next read took it for one the server deleted.
#[test]
fn a_number_whose_new_place_cant_be_noted_is_kept_not_lost() {
    #[derive(Clone, Copy, Debug)]
    enum Block {
        FullQueue,
        ReadOnly,
    }
    let cases: [(bool, &[&str], Block); 4] = [
        // Graph holds one mobile number: a second one stays here.
        (false, &["mobile", "mobile"], Block::FullQueue),
        // An Exchange server holds one mobile number, and two home numbers.
        (true, &["mobile", "mobile"], Block::FullQueue),
        (true, &["home", "home", "home"], Block::FullQueue),
        // One "other" number: a second has no place, and the folder may only be read.
        (true, &["other", "other"], Block::ReadOnly),
    ];
    for (ews, labels, block) in cases {
        let case = format!("{} {labels:?} {block:?}", if ews { "ews" } else { "graph" });
        let (mut s, account) = if ews { ews_session() } else { session() };
        let numbers: Vec<String> = (1..=labels.len()).map(|n| format!("+44 7700 90000{n}")).collect();
        let shared = matches!(block, Block::ReadOnly);
        // The server's copy of Bo (or of Di, in a team's folder) with `held` of the numbers.
        let read = |s: &mut Session, held: &[usize], writable: bool, key: &str| {
            let phones = held.iter().map(|&at| Labeled::new(labels[at], numbers[at].clone())).collect();
            let list = if shared {
                team(writable, vec![RemoteContact { change_key: key.into(), phones, ..person("c-di", "Di") }], account)
            } else {
                download(account, vec![RemoteContact { change_key: key.into(), phones, ..person("c-bo", "Bo") }, person("c-cy", "Cy")])
            };
            run(s, "sync.applyContacts", json!({"download": list}));
        };
        if shared {
            read(&mut s, &[], true, "k0");
        }
        let id = called(&s, if shared { "Di" } else { "Bo" });
        let phones = |s: &Session| s.mailbox.contact(id).unwrap().phones.iter().map(|p| p.value.clone()).collect::<Vec<_>>();
        let edited: Vec<_> = labels.iter().zip(&numbers).map(|(label, value)| json!({"label": label, "value": value})).collect();
        run(&mut s, "people.edit", json!({"id": id, "phones": edited}));
        let op = upload(&mut s, account).ops.remove(0);
        answer(&mut s, account, &op, ContactResult::Done, "");
        // The server holds all but the last, which stays here with nothing to send.
        let last = labels.len() - 1;
        read(&mut s, &(0..last).collect::<Vec<_>>(), true, "k1");
        assert_eq!(phones(&s), numbers, "{case}");
        assert!(s.mailbox.contact_changes.is_empty(), "{case}");
        // Nothing more can be noted.
        match block {
            Block::FullQueue => {
                let filler = mailcraft_model::contact_sync::ContactChange { account, contact: 9_999_999, ..Default::default() };
                s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
            }
            Block::ReadOnly => read(&mut s, &(0..last).collect::<Vec<_>>(), false, "k1"),
        }
        // The server lets the first go: the last has a place now, but can't go up. Kept, read
        // after read.
        let dropped: Vec<usize> = (1..last).collect();
        let held: Vec<String> = dropped.iter().chain(&[last]).map(|&at| numbers[at].clone()).collect();
        for _ in 0..2 {
            read(&mut s, &dropped, false, "k2");
            assert_eq!(phones(&s), held, "{case}");
        }
        // Room again (or a folder that may be changed): it takes the place and goes up.
        if let Block::FullQueue = block {
            s.mailbox.contact_changes.clear();
        }
        read(&mut s, &dropped, true, "k2");
        assert_eq!(phones(&s), numbers.get(1..).unwrap(), "{case}");
        assert_eq!(notes(&s), [(id, ContactChangeKind::Change, vec![ContactField::Phones])], "{case}");
        let op = upload(&mut s, account).ops.remove(0);
        assert!(op.values.phones.iter().any(|p| p.value == numbers[last]), "{case}: {:?}", op.values.phones);
    }
}

/// Review of #3077: while a kept number waits for its place to be noted, the server's other
/// changes to the same list are taken, and the number it let go goes.
/// Before, the whole list stayed as it was here, and an edit made before the next read, once
/// there was room again, sent the server's old numbers back over its new ones.
#[test]
fn a_kept_number_waiting_for_its_place_takes_the_servers_other_changes() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    let read = |s: &mut Session, phones: Vec<Labeled>, key: &str| {
        let bo = RemoteContact { change_key: key.into(), phones, ..person("c-bo", "Bo") };
        run(s, "sync.applyContacts", json!({"download": download(account, vec![bo, person("c-cy", "Cy")])}));
    };
    let (a, b, home, new_home, work) = ("+44 7700 900001", "+44 7700 900002", "+44 20 7946 0001", "+44 20 7946 0002", "+44 20 7946 0003");
    let phones = |s: &Session| s.mailbox.contact(bo).unwrap().phones.iter().map(|p| p.value.clone()).collect::<Vec<_>>();
    let mine = json!([{"label": "mobile", "value": a}, {"label": "mobile", "value": b}, {"label": "home", "value": home}]);
    run(&mut s, "people.edit", json!({"id": bo, "phones": mine}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    read(&mut s, vec![Labeled::new("mobile", a), Labeled::new("home", home)], "k1");
    assert_eq!(phones(&s), [a, home, b]);
    // No room to note anything. The server lets A go, changes the home number and adds a work one.
    let filler = mailcraft_model::contact_sync::ContactChange { account, contact: 9_999_999, ..Default::default() };
    s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
    read(&mut s, vec![Labeled::new("home", new_home), Labeled::new("work", work)], "k2");
    assert_eq!(phones(&s), [new_home, work, b]);
    // Room again, and an edit before the next read: the server's numbers go up, not the old one.
    s.mailbox.contact_changes.clear();
    let mut edited: Vec<Value> = s.mailbox.contact(bo).unwrap().phones.iter().map(|p| json!({"label": p.label, "value": p.value})).collect();
    edited.push(json!({"label": "other", "value": "+44 20 7946 0009"}));
    run(&mut s, "people.edit", json!({"id": bo, "phones": edited}));
    let op = upload(&mut s, account).ops.remove(0);
    let sent: Vec<&str> = op.values.phones.iter().map(|p| p.value.as_str()).collect();
    assert!(sent.contains(&new_home) && sent.contains(&work) && sent.contains(&b), "{sent:?}");
    assert!(!sent.contains(&home), "{sent:?}");
}

/// CodeRabbit on #3077: a read that lets two of Graph's three e-mail places go while nothing can
/// be noted keeps the fourth address here through the next read, and once there is room it takes a
/// place.
#[test]
fn a_kept_address_stays_kept_when_the_server_lets_two_places_go_at_once() {
    let (mut s, account) = session();
    let bo = called(&s, "Bo");
    let addresses: Vec<String> = (1..=4).map(|n| format!("bo{n}@example.org")).collect();
    let read = |s: &mut Session, kept: &[&String], key: &str| {
        let emails = kept.iter().map(|e| Labeled::new("", e.as_str())).collect();
        let bo = RemoteContact { change_key: key.into(), emails, ..person("c-bo", "Bo") };
        run(s, "sync.applyContacts", json!({"download": download(account, vec![bo, person("c-cy", "Cy")])}));
    };
    let emails = |s: &Session| s.mailbox.contact(bo).unwrap().emails.iter().map(|e| e.value.clone()).collect::<Vec<_>>();
    let mine: Vec<Value> = addresses.iter().map(|e| json!({"label": "work", "value": e})).collect();
    run(&mut s, "people.edit", json!({"id": bo, "emails": mine}));
    let op = upload(&mut s, account).ops.remove(0);
    answer(&mut s, account, &op, ContactResult::Done, "");
    read(&mut s, &[&addresses[0], &addresses[1], &addresses[2]], "k1");
    assert_eq!(emails(&s), addresses);
    // No room to note anything, and the server lets the first two go.
    let filler = mailcraft_model::contact_sync::ContactChange { account, contact: 9_999_999, ..Default::default() };
    s.mailbox.contact_changes = vec![filler; MAX_CONTACT_CHANGES];
    read(&mut s, &[&addresses[2]], "k2");
    assert_eq!(emails(&s), [addresses[2].clone(), addresses[3].clone()]);
    read(&mut s, &[&addresses[2]], "k2");
    assert!(emails(&s).contains(&addresses[3]), "still kept here: {:?}", emails(&s));
    // Room again: the fourth takes a place.
    s.mailbox.contact_changes.clear();
    read(&mut s, &[&addresses[2]], "k2");
    assert_eq!(emails(&s), [addresses[2].clone(), addresses[3].clone()]);
    assert_eq!(notes(&s), [(bo, ContactChangeKind::Change, vec![ContactField::Emails])]);
    let op = upload(&mut s, account).ops.remove(0);
    assert!(op.values.emails.iter().any(|e| e.value == addresses[3]), "{:?}", op.values.emails);
}

/// What Microsoft Graph's list of changes brings from where Cy's folder was read up to: the first
/// read brought `c-cy` and ended at position 1; another device changed Cy after it (position 2).
/// Only what changed since the position is listed, so Cy comes from position 1 and not from 2.
fn changes_of_cy(s: &mut Session, account: Id) {
    let main = s.mailbox.main_contact_folder(account).unwrap();
    let newer = RemoteContact { change_key: "ck-c-cy-2".into(), last: "Marsh".into(), ..person("c-cy", "Cy") };
    let contacts = if s.mailbox.contact_folder(main).unwrap().delta == position(2) { vec![] } else { vec![newer] };
    let changes = ContactsDownload { complete: false, delta: position(2), ..download(account, contacts) };
    run(s, "sync.applyContacts", json!({"download": changes}));
}

fn position(n: u32) -> String {
    format!("https://graph.microsoft.com/v1.0/me/contactFolders/f/contacts/delta?$deltatoken={n}")
}

/// A contact deleted here and changed on another device: Graph lists it as changed once, while the
/// deletion waits, and it is passed over. Where the folder is read up to stays before that change,
/// so that it is listed again, and Cy is as the server has it, once the deletion is refused or
/// taken back here; and moves on again after that.
#[test]
fn a_contact_changed_elsewhere_comes_back_so_once_its_deletion_is_refused_or_undone() {
    for refused in [true, false] {
        let (mut s, account) = session();
        let main = s.mailbox.main_contact_folder(account).unwrap();
        let first = ContactsDownload { delta: position(1), ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
        run(&mut s, "sync.applyContacts", json!({"download": first}));
        let cy = called(&s, "Cy");
        run(&mut s, "people.delete", json!({"id": cy}));
        // The server can't be told now, and the changes are read all the same.
        let op = upload(&mut s, account).ops.remove(0);
        answer(&mut s, account, &op, ContactResult::Failed, "");
        changes_of_cy(&mut s, account);
        assert!(s.mailbox.contacts.values().all(|c| c.first != "Cy"), "deleted here still");
        if refused {
            answer(&mut s, account, &op, ContactResult::Refused, "");
        } else {
            run(&mut s, "edit.undo", json!({}));
        }
        changes_of_cy(&mut s, account);
        let here = s.mailbox.contact(called(&s, "Cy")).unwrap();
        assert_eq!((here.last.as_str(), here.origin.change_key.as_str()), ("Marsh", "ck-c-cy-2"), "refused: {refused}");
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, position(2), "refused: {refused}");
        assert!(s.mailbox.contact_changes.is_empty(), "refused: {refused}");
    }
}

/// A contact deleted here that is listed as it was when it was deleted holds nothing: where the
/// folder is read up to moves on.
#[test]
fn a_deleted_contact_that_didnt_change_elsewhere_holds_no_position() {
    let (mut s, account) = session();
    let main = s.mailbox.main_contact_folder(account).unwrap();
    let cy = called(&s, "Cy");
    run(&mut s, "people.delete", json!({"id": cy}));
    let list = ContactsDownload { delta: position(1), ..download(account, vec![person("c-bo", "Bo"), person("c-cy", "Cy")]) };
    run(&mut s, "sync.applyContacts", json!({"download": list}));
    assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, position(1));
}

/// What a list of changes since where the folder was read up to brings: `cy`, and position 2;
/// nothing once the folder was read up to there.
fn changes_since(s: &mut Session, account: Id, cy: &RemoteContact) {
    let main = s.mailbox.main_contact_folder(account).unwrap();
    let contacts = if s.mailbox.contact_folder(main).unwrap().delta == position(2) { vec![] } else { vec![cy.clone()] };
    let email = s.mailbox.account(account).unwrap().email.clone();
    let changes = ContactsDownload { account, email, contacts, delta: position(2), ..Default::default() };
    run(s, "sync.applyContacts", json!({"download": changes}));
}

/// An edit of Cy went up and was answered with the server's newest mark, and only then did what
/// another device had changed come down, with Cy deleted here since: the marks are the same, what
/// Cy says isn't. Refused, Cy comes back with both (#3394).
#[test]
fn a_change_made_elsewhere_before_our_own_edit_comes_back_with_a_refused_deletion() {
    for elsewhere in ["Cyan", ""] {
        let (mut s, account) = session();
        let main = s.mailbox.main_contact_folder(account).unwrap();
        let cy = called(&s, "Cy");
        run(&mut s, "people.edit", json!({"id": cy, "last": "Marsh"}));
        let edit = upload(&mut s, account).ops.remove(0);
        run(&mut s, "people.delete", json!({"id": cy}));
        answer(&mut s, account, &edit, ContactResult::Done, "");
        let there = RemoteContact { change_key: "ck-new".into(), last: "Marsh".into(), nickname: elsewhere.into(), ..person("c-cy", "Cy") };
        let deletion = upload(&mut s, account).ops.remove(0);
        assert_eq!(deletion.kind, ContactChangeKind::Delete);
        answer(&mut s, account, &deletion, ContactResult::Failed, "");
        changes_since(&mut s, account, &there);
        // (Nothing was changed elsewhere: nothing is held.)
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta == position(2), elsewhere.is_empty());
        answer(&mut s, account, &deletion, ContactResult::Refused, "");
        changes_since(&mut s, account, &there);
        let here = s.mailbox.contact(called(&s, "Cy")).unwrap();
        assert_eq!((here.last.as_str(), here.nickname.as_str()), ("Marsh", elsewhere));
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, position(2));
        assert!(s.mailbox.contact_changes.is_empty(), "{:?}", s.mailbox.contact_changes);
    }
}

/// A JMAP server gives a contact no mark of its version, so what it says tells (#3394).
#[test]
fn a_jmap_contact_changed_elsewhere_comes_back_so_once_its_deletion_is_refused() {
    for elsewhere in ["Marsh", ""] {
        let (mut s, _) = session();
        let email = "jo@example.org";
        let session = "https://jmap.example.org/session";
        let account = run(&mut s, "account.add", json!({"email": email, "kind": "jmap", "jmap": {"session": session}}))["id"].as_u64().unwrap();
        let mut dee = RemoteContact { change_key: String::new(), categories: Some(vec!["Work".into()]), ..person("c-dee", "Dee") };
        let first = ContactsDownload { email: email.into(), delta: position(1), ..download(account, vec![dee.clone()]) };
        run(&mut s, "sync.applyContacts", json!({"download": first}));
        let main = s.mailbox.main_contact_folder(account).unwrap();
        let id = called(&s, "Dee");
        run(&mut s, "people.delete", json!({"id": id}));
        dee.last = elsewhere.into();
        // (One with nothing to show any more holds it too.)
        let nameless = RemoteContact { id: "c-dee".into(), ..Default::default() };
        changes_since(&mut s, account, &nameless);
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, position(1));
        changes_since(&mut s, account, &dee);
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta == position(2), elsewhere.is_empty());
        let op = upload(&mut s, account).ops.remove(0);
        let outcome = ContactOutcome { op, result: ContactResult::Refused, ..Default::default() };
        let uploaded = ContactsUploaded { account, email: email.into(), outcomes: vec![outcome], ..Default::default() };
        run(&mut s, "sync.applyContactChanges", json!({"result": uploaded}));
        changes_since(&mut s, account, &dee);
        assert_eq!(s.mailbox.contact(called(&s, "Dee")).unwrap().last, elsewhere);
        assert_eq!(s.mailbox.contact_folder(main).unwrap().delta, position(2));
    }
}
