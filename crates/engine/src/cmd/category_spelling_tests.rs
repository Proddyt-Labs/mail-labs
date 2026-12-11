// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A category's name keeps its server's spelling wherever it is given (#454): a server finds a
//! category by its name, so two spaces, or a character that shows nothing, are not cleaned away
//! as they are from a folder's. Categorizing a message, a contact, a to-do or an event, or a rule
//! that categorizes, with a category of a Microsoft account's list gives that category, as the
//! list has it, and asks nothing of the server.

use mailcraft_model::remote::CategoriesDownload;
use mailcraft_model::{Calendar, Category, Contact, Event, FolderKind, Id, Mailbox, Message, Origin, Rgb, Task};
use serde_json::json;

use crate::Session;

const NOW: i64 = 1_800_000_000;
/// Two spaces, a right-to-left mark, a zero-width space: each a name of its own to the server.
const SPELLINGS: [&str; 3] = ["Team  A", "Team\u{200f} B", "Proj\u{200b}ect"];

/// A Microsoft account whose server lists [`SPELLINGS`], read once, that may change the list.
fn rig() -> (Session, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    s.mailbox.categories.clear();
    let a = s.run("account.add", &json!({"email": "a@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let categories = SPELLINGS.iter().map(|name| Category { name: (*name).into(), color: Rgb(0xD1, 0x3B, 0x3B) }).collect();
    let download = CategoriesDownload { account: a, email: "a@example.org".into(), categories, complete: true };
    s.run("sync.applyCategories", &json!({"download": download})).unwrap();
    s.run("sync.categoryWrites", &json!({"account": a, "allowed": true})).unwrap();
    (s, a)
}

fn list(s: &Session, account: Id) -> Vec<String> {
    s.mailbox.categories_of(account).iter().map(|c| c.name.clone()).collect()
}

fn nothing_to_send(s: &mut Session, account: Id) {
    let upload = s.run("sync.categoryChanges", &json!({"account": account})).unwrap();
    assert_eq!(upload["changes"], json!([]), "{upload}");
}

#[test]
fn every_item_categorized_here_gets_the_servers_spelling() {
    let (mut s, a) = rig();
    assert_eq!(list(&s, a), SPELLINGS);
    let origin = Origin { account: a, id: "x".into(), ..Default::default() };
    let calendar = s.mailbox.alloc_id();
    s.mailbox.calendars.push(Calendar { id: calendar, name: "Cal".into(), visible: true, origin: origin.clone(), ..Default::default() });
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let message = s.mailbox.add_message(Message { folder: inbox, subject: "Report".into(), ..Default::default() }).unwrap();
    let event = s.mailbox.add_event(Event { calendar, title: "Meeting".into(), origin: origin.clone(), ..Default::default() }).unwrap();
    let contact = s.mailbox.add_contact(Contact { display_name: "Pat".into(), origin: origin.clone(), ..Default::default() });
    let task = s.mailbox.add_task(Task { title: "Do it".into(), origin, ..Default::default() });
    for name in SPELLINGS {
        for (command, id) in
            [("mail.categorize", message), ("calendar.categorize", event), ("people.categorize", contact), ("tasks.categorize", task)]
        {
            s.run(command, &json!({"id": id, "category": name, "value": true})).unwrap();
        }
    }
    let carried = [
        s.mailbox.message(message).unwrap().categories.clone(),
        s.mailbox.events.get(&event).unwrap().categories.clone(),
        s.mailbox.contacts.get(&contact).unwrap().categories.clone(),
        s.mailbox.tasks.get(&task).unwrap().categories.clone(),
    ];
    for categories in carried {
        assert_eq!(categories, SPELLINGS);
    }
    assert_eq!(list(&s, a), SPELLINGS, "no category was made again in another spelling");
    nothing_to_send(&mut s, a);
}

#[test]
fn a_rule_that_categorizes_gives_the_servers_spelling() {
    let (mut s, a) = rig();
    for name in SPELLINGS {
        let rule = json!({"name": "Tag", "account": a, "conditions": [{"type": "subjectContains", "value": "report"}], "actions": [{"type": "categorize", "value": name}]});
        s.run("rules.add", &rule).unwrap();
    }
    let given: Vec<String> = s
        .mailbox
        .rules
        .iter()
        .flat_map(|r| &r.actions)
        .filter_map(|action| match action {
            mailcraft_model::Action::Categorize(name) => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(given, SPELLINGS);
    assert_eq!(list(&s, a), SPELLINGS);
    nothing_to_send(&mut s, a);
}

#[test]
fn opening_the_mailbox_again_keeps_the_servers_spelling() {
    let (mut s, a) = rig();
    s.mailbox.repair();
    assert_eq!(list(&s, a), SPELLINGS);
    nothing_to_send(&mut s, a);
}

#[test]
fn a_messages_category_with_a_tab_is_the_lists() {
    // Microsoft lists a category with a tab in its name: the list has it with a space, a message
    // keeps the server's spelling, and the two are one category, with its colour, put on and taken
    // off once; nothing goes to the server's list.
    let (mut s, a) = rig();
    let download = CategoriesDownload {
        account: a,
        email: "a@example.org".into(),
        categories: vec![Category { name: "Team\tC".into(), color: Rgb(0x2E, 0x8B, 0x57) }],
        complete: true,
    };
    s.run("sync.applyCategories", &json!({"download": download})).unwrap();
    assert_eq!(list(&s, a), ["Team C"]);
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let m = s.mailbox.add_message(Message { folder: inbox, categories: vec!["Team\tC".into()], ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.category_of(a, "Team\tC").map(|c| c.color), Some(Rgb(0x2E, 0x8B, 0x57)));
    // Put on as the list has it, it is there already, as the server spells it.
    s.run("mail.categorize", &json!({"id": m, "category": "Team C", "value": true})).unwrap();
    assert_eq!(s.mailbox.message(m).unwrap().categories, ["Team\tC"]);
    // Nor does opening the mailbox again respell it.
    s.mailbox.repair();
    assert_eq!(s.mailbox.message(m).unwrap().categories, ["Team\tC"]);
    // Taken off as the list has it, it goes.
    s.run("mail.categorize", &json!({"id": m, "category": "Team C", "value": false})).unwrap();
    assert!(s.mailbox.message(m).unwrap().categories.is_empty());
    nothing_to_send(&mut s, a);
}

#[test]
fn a_new_case_on_the_server_leaves_a_messages_tab_spelling_as_it_is() {
    // The server's list respells "Team\tC" as "TEAM\tC": the list takes "TEAM C", and a message
    // keeps the spelling the server knows it by, still the list's category (#454).
    let (mut s, a) = rig();
    let listed = |name: &str| CategoriesDownload {
        account: a,
        email: "a@example.org".into(),
        categories: vec![Category { name: name.into(), color: Rgb(0x2E, 0x8B, 0x57) }],
        complete: true,
    };
    s.run("sync.applyCategories", &json!({"download": listed("Team\tC")})).unwrap();
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let m = s.mailbox.add_message(Message { folder: inbox, categories: vec!["Team\tC".into()], ..Default::default() }).unwrap();
    s.run("sync.applyCategories", &json!({"download": listed("TEAM\tC")})).unwrap();
    assert_eq!(list(&s, a), ["TEAM C"]);
    assert_eq!(s.mailbox.message(m).unwrap().categories, ["Team\tC"]);
    assert_eq!(s.mailbox.category_of(a, "Team\tC").map(|c| c.name.as_str()), Some("TEAM C"));
}

#[test]
fn an_items_category_with_a_tab_keeps_it_through_an_edit() {
    // An event or a to-do from a file can carry a category with a tab, one the list has with a
    // space: an edit that gives it back, or Categorize, keeps the item's spelling, as a message
    // keeps its own.
    let (mut s, a) = rig();
    let download = CategoriesDownload {
        account: a,
        email: "a@example.org".into(),
        categories: vec![Category { name: "Team\tC".into(), color: Rgb(0x2E, 0x8B, 0x57) }],
        complete: true,
    };
    s.run("sync.applyCategories", &json!({"download": download})).unwrap();
    let origin = Origin { account: a, id: "x".into(), ..Default::default() };
    let calendar = s.mailbox.alloc_id();
    s.mailbox.calendars.push(Calendar { id: calendar, name: "Cal".into(), visible: true, origin: origin.clone(), ..Default::default() });
    let event = s.mailbox.add_event(Event { calendar, title: "Meeting".into(), categories: vec!["Team\tC".into()], ..Default::default() }).unwrap();
    let task = s.mailbox.add_task(Task { title: "Do it".into(), categories: vec!["Team\tC".into()], origin: origin.clone(), ..Default::default() });
    let contact = s.mailbox.add_contact(Contact { display_name: "Pat".into(), categories: vec!["Team\tC".into()], origin, ..Default::default() });
    s.run("calendar.edit", &json!({"id": event, "categories": ["Team\tC"]})).unwrap();
    s.run("tasks.edit", &json!({"id": task, "categories": ["Team\tC"]})).unwrap();
    s.run("people.edit", &json!({"id": contact, "categories": ["Team\tC"]})).unwrap();
    for (command, id) in [("calendar.categorize", event), ("people.categorize", contact), ("tasks.categorize", task)] {
        s.run(command, &json!({"id": id, "category": "Team C", "value": true})).unwrap();
    }
    assert_eq!(s.mailbox.event(event).unwrap().categories, ["Team\tC"]);
    assert_eq!(s.mailbox.task(task).unwrap().categories, ["Team\tC"]);
    assert_eq!(s.mailbox.contact(contact).unwrap().categories, ["Team\tC"]);
    assert_eq!(list(&s, a), ["Team C"]);
    // Taken off as the list has it, it goes.
    for (command, id) in [("calendar.categorize", event), ("people.categorize", contact), ("tasks.categorize", task)] {
        s.run(command, &json!({"id": id, "category": "Team C", "value": false})).unwrap();
    }
    assert!(s.mailbox.event(event).unwrap().categories.is_empty());
    assert!(s.mailbox.task(task).unwrap().categories.is_empty());
    assert!(s.mailbox.contact(contact).unwrap().categories.is_empty());
}
