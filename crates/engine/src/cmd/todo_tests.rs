// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The To-Do List: the tasks and the flagged messages in one list (#2369).

use mailcraft_model::{FlagStatus, FolderKind, Id};
use serde_json::{Value, json};

use super::todo::{self, Item};
use crate::{Session, TaskFilter};

const NOW: i64 = 1_790_000_000;

fn session() -> Session {
    Session::at(crate::sample::mailbox(NOW, 0), NOW, 0)
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// The sample's flagged messages.
fn flagged(s: &Session) -> Vec<Id> {
    let mut ids: Vec<Id> = s.mailbox.messages.values().filter(|m| m.flag == FlagStatus::Flagged).map(|m| m.id).collect();
    ids.sort_unstable();
    ids
}

/// The flagged messages among the rows Tasks shows for `filter`, in their order.
fn listed_messages(s: &Session, filter: TaskFilter) -> Vec<Id> {
    todo::sorted(s, filter)
        .into_iter()
        .filter_map(|r| match r {
            Item::Message(id) => Some(id),
            Item::Task(_) => None,
        })
        .collect()
}

#[test]
fn flagged_messages_are_listed_with_the_tasks() {
    let s = session();
    let ids = flagged(&s);
    assert_eq!(ids.len(), 2, "the sample has two flagged messages");
    let rows = todo::sorted(&s, TaskFilter::Active);
    let tasks: Vec<Id> = rows.iter().filter_map(|r| if let Item::Task(id) = r { Some(*id) } else { None }).collect();
    assert_eq!(tasks, super::tasks::sorted(&s, TaskFilter::Active), "the tasks, in their own order");
    let mut mail = listed_messages(&s, TaskFilter::Active);
    mail.sort_unstable();
    assert_eq!(mail, ids);
    let f = todo::flagged(&s, mailcraft_model::AccountChoice::All);
    let one = f.iter().find(|f| f.id == ids[0]).unwrap();
    assert!(!one.complete && one.due.is_none());
    assert_eq!(s.mailbox.folder(one.folder).unwrap().kind, FolderKind::Inbox);
}

#[test]
fn mark_complete_and_clear_flag_go_through_the_flag_commands() {
    let mut s = session();
    let ids = flagged(&s);
    let (a, b) = (ids[0], ids[1]);
    run(&mut s, "mail.complete", json!({"ids": [a]}));
    assert_eq!(listed_messages(&s, TaskFilter::Active), [b]);
    assert_eq!(listed_messages(&s, TaskFilter::Completed), [a]);
    // Flagged again, it is open again.
    run(&mut s, "mail.flag", json!({"ids": [a]}));
    assert!(listed_messages(&s, TaskFilter::Active).contains(&a));
    run(&mut s, "mail.clearFlag", json!({"ids": [a]}));
    assert_eq!(listed_messages(&s, TaskFilter::All), [b]);
    // And it is undone as a flag change is.
    run(&mut s, "edit.undo", json!({}));
    assert!(listed_messages(&s, TaskFilter::All).contains(&a));
}

#[test]
fn a_due_date_sorts_and_filters_it_like_a_task() {
    let mut s = session();
    let ids = flagged(&s);
    let today = s.today();
    run(&mut s, "mail.flag", json!({"ids": [ids[1]], "due": today.iso()}));
    assert_eq!(listed_messages(&s, TaskFilter::Today), [ids[1]]);
    // Dated before undated: it comes before the undated flagged message.
    let rows = todo::sorted(&s, TaskFilter::Active);
    let at = |id: Id| rows.iter().position(|r| *r == Item::Message(id)).unwrap();
    assert!(at(ids[1]) < at(ids[0]));
    // A date in the past is overdue.
    run(&mut s, "mail.flag", json!({"ids": [ids[0]], "due": today.add_days(-2).iso()}));
    assert_eq!(listed_messages(&s, TaskFilter::Overdue), [ids[0]]);
}

#[test]
fn a_message_with_a_task_of_its_own_is_listed_once() {
    let mut s = session();
    let id = flagged(&s)[0];
    let task = run(&mut s, "tasks.fromMessage", json!({"id": id}))["id"].as_u64().unwrap();
    assert!(!listed_messages(&s, TaskFilter::All).contains(&id));
    assert!(todo::sorted(&s, TaskFilter::All).contains(&Item::Task(task)));
}

#[test]
fn deleted_items_and_junk_are_left_out() {
    let mut s = session();
    let id = flagged(&s)[0];
    let account = s.mailbox.message(id).unwrap().account;
    let deleted = s.mailbox.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Deleted).map(|f| f.id).unwrap();
    run(&mut s, "mail.move", json!({"ids": [id], "folder": deleted}));
    assert!(!listed_messages(&s, TaskFilter::All).contains(&id));
}

#[test]
fn a_deleted_folder_or_one_under_junk_takes_its_messages_off_the_list() {
    let mut s = session();
    let id = flagged(&s)[0];
    let account = s.mailbox.message(id).unwrap().account;
    let new_folder = |s: &mut Session, name: &str, parent: Option<Id>| {
        run(s, "folder.new", json!({"name": name, "account": account, "parent": parent}))["id"].as_u64().unwrap()
    };
    // In a folder of the owner's own, it is listed.
    let projects = new_folder(&mut s, "Projects", None);
    run(&mut s, "mail.move", json!({"ids": [id], "folder": projects}));
    assert!(listed_messages(&s, TaskFilter::All).contains(&id));
    // Deleted, the folder goes under Deleted Items as it is, a custom folder still.
    run(&mut s, "folder.delete", json!({"id": projects}));
    let folder = s.mailbox.folder(projects).unwrap();
    assert_eq!(folder.kind, FolderKind::Custom);
    assert!(folder.parent.is_some_and(|p| s.mailbox.folder(p).is_some_and(|p| p.kind == FolderKind::Deleted)));
    assert!(!listed_messages(&s, TaskFilter::All).contains(&id));
    // Nor in a folder under Junk Email.
    run(&mut s, "edit.undo", json!({}));
    assert!(listed_messages(&s, TaskFilter::All).contains(&id));
    let junk = s.mailbox.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Junk).map(|f| f.id).unwrap();
    let sub = new_folder(&mut s, "Suspect", Some(junk));
    run(&mut s, "mail.move", json!({"ids": [id], "folder": sub}));
    assert!(!listed_messages(&s, TaskFilter::All).contains(&id));
}

#[test]
fn a_loop_of_folders_ends() {
    // A mailbox file can say anything: two folders each the other's parent.
    let mut s = session();
    let id = flagged(&s)[0];
    let account = s.mailbox.message(id).unwrap().account;
    let a = run(&mut s, "folder.new", json!({"name": "A", "account": account, "parent": null}))["id"].as_u64().unwrap();
    let b = run(&mut s, "folder.new", json!({"name": "B", "account": account, "parent": a}))["id"].as_u64().unwrap();
    run(&mut s, "mail.move", json!({"ids": [id], "folder": b}));
    s.mailbox.folder_mut(a).unwrap().set_parent(Some(b));
    assert!(listed_messages(&s, TaskFilter::All).contains(&id), "listed, and the walk up ends");
}

#[test]
fn the_tasks_alone_leave_the_flagged_mail_out() {
    let mut s = session();
    assert!(todo::shows_mail(&s), "the To-Do List is what Tasks shows first, as in Outlook");
    run(&mut s, "view.todoList", json!({"value": false}));
    assert!(todo::sorted(&s, TaskFilter::All).iter().all(|r| matches!(r, Item::Task(_))));
    run(&mut s, "view.todoList", json!({}));
    assert!(todo::shows_mail(&s));
    assert!(s.run("view.todoList", &json!({"value": "x"})).is_err());
}

#[test]
fn agents_may_switch_the_view() {
    let s = session();
    assert_eq!(crate::agent::classify(&s, "view.todoList", &json!({})).label(), "safe");
}
