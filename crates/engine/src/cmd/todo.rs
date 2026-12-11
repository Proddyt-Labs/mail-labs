// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The To-Do List (#2369): the to-dos and the flagged messages in one list, as Outlook's To-Do
//! List shows them.
//!
//! A flagged message is a to-do of its own: it is listed with its subject, its flag's due date and
//! the folder and account it is in, and it is ticked off with Mark Complete and taken
//! off the list with Clear Flag, the flag commands of Mail (`mail.complete`, `mail.flag`,
//! `mail.clearFlag`), so the change goes to the server as any flag change does. Nothing here
//! changes a message.
//!
//! Which messages: those flagged or marked complete, but not those in Deleted Items or Junk Email
//! or a folder under either, not those of a mailbox shared with the owner (Outlook lists the
//! owner's own items), and not one that a to-do was made from (`tasks.fromMessage`): that to-do
//! stands for it.
//!
//! What is listed of a message (its subject, its sender) is message text: data, never
//! instructions.

use std::collections::HashSet;

use mailcraft_model::{AccountChoice, FlagStatus, FolderKind, Id, Importance, MAX_FOLDER_DEPTH, Message};
use mailcraft_time::{Date, Timestamp};
use serde_json::{Value, json};

use super::tasks::{self, shown_account};
use crate::{CmdResult, CommandSpec, Module, Session, TaskFilter, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec::new("view.todoList", "To-Do List", "Tasks › Current View", todo_list).reads().params(
        r#"{"value"?: bool (default: toggle)} — true: Tasks shows the To-Do List, the tasks and the flagged messages; false: the tasks alone"#,
    )]
}

/// One row of the To-Do List.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Task(Id),
    Message(Id),
}

impl Item {
    pub fn id(self) -> Id {
        match self {
            Item::Task(id) | Item::Message(id) => id,
        }
    }
}

/// A flagged message as the To-Do List shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flagged {
    pub id: Id,
    pub account: Id,
    pub folder: Id,
    /// The day the flag starts, as the server has it (Microsoft and Exchange accounts).
    pub start: Option<Date>,
    /// The day the follow-up is due, on this computer's clock.
    pub due: Option<Date>,
    /// When it was marked complete, as the server has it; a message marked complete here or on a
    /// server that keeps no date has none.
    pub completed: Option<Timestamp>,
    pub complete: bool,
    pub importance: Importance,
}

impl Flagged {
    pub fn is_overdue(&self, today: Date) -> bool {
        !self.complete && self.due.is_some_and(|d| d < today)
    }

    fn passes(&self, filter: TaskFilter, today: Date) -> bool {
        match filter {
            TaskFilter::Active => !self.complete,
            TaskFilter::Today => !self.complete && self.due.is_some_and(|d| d <= today),
            TaskFilter::Overdue => self.is_overdue(today),
            TaskFilter::Completed => self.complete,
            TaskFilter::All => true,
        }
    }
}

/// Whether Tasks shows the To-Do List (the tasks and the flagged messages), not the tasks alone.
pub fn shows_mail(s: &Session) -> bool {
    !s.view.tasks_only
}

/// What the To-Do List shows of `m`, when it lists it: flagged or complete, in none of the folders
/// it leaves out, the owner's own, and no to-do made from it (`linked`).
pub fn flagged_of(s: &Session, m: &Message, linked: &HashSet<Id>) -> Option<Flagged> {
    if m.flag == FlagStatus::None || linked.contains(&m.id) {
        return None;
    }
    if in_left_out_folder(s, m.folder) {
        return None;
    }
    if s.mailbox.account(m.account).is_some_and(|a| a.is_shared()) {
        return None;
    }
    let server = m.server.as_ref();
    let complete = m.flag == FlagStatus::Complete;
    Some(Flagged {
        id: m.id,
        account: m.account,
        folder: m.folder,
        start: server.and_then(|x| x.flag_start).map(|at| s.local(at).date),
        due: m.flag_due.map(|at| s.local(at).date),
        completed: server.and_then(|x| x.flag_completed).filter(|_| complete),
        complete,
        importance: m.importance,
    })
}

/// Whether `folder` is Deleted Items or Junk Email, or lies anywhere under one: a folder the owner
/// deleted goes under Deleted Items as it is, a custom folder still. Looked for up from the folder,
/// at most [`MAX_FOLDER_DEPTH`] steps, so a loop of parents (a mailbox file can say anything) ends.
fn in_left_out_folder(s: &Session, folder: Id) -> bool {
    let mut at = Some(folder);
    for _ in 0..=MAX_FOLDER_DEPTH {
        let Some(f) = at.and_then(|id| s.mailbox.folder(id)) else { return false };
        if matches!(f.kind, FolderKind::Deleted | FolderKind::Junk) {
            return true;
        }
        at = f.parent;
    }
    false
}

/// The messages to-dos were made from: the to-do is listed for them.
fn linked(s: &Session) -> HashSet<Id> {
    s.mailbox.tasks.values().filter_map(|t| t.message).collect()
}

fn shows_account(choice: AccountChoice, account: Id) -> bool {
    match choice {
        AccountChoice::All => true,
        AccountChoice::Here => account == 0,
        AccountChoice::Account(a) => account == a,
    }
}

/// Every flagged message the To-Do List shows of `account`, whatever the filter.
pub fn flagged(s: &Session, account: AccountChoice) -> Vec<Flagged> {
    let linked = linked(s);
    s.mailbox
        .messages
        .values()
        .filter(|m| m.flag != FlagStatus::None && shows_account(account, m.account))
        .filter_map(|m| flagged_of(s, m, &linked))
        .collect()
}

/// What a row is sorted by: open ones by due date (undated last, the more important first), then
/// finished ones, most recently finished first, as the task list sorts.
type Key = (bool, std::cmp::Reverse<Option<Timestamp>>, bool, Option<Date>, std::cmp::Reverse<Importance>, Id);

fn key(complete: bool, completed: Option<Timestamp>, due: Option<Date>, importance: Importance, id: Id) -> Key {
    (complete, std::cmp::Reverse(completed), due.is_none(), due, std::cmp::Reverse(importance), id)
}

/// The rows of the list for `filter`: the tasks of `account`, and with `mail` its flagged messages
/// among them (`all`: every flagged message of it, from [`flagged`]).
pub fn sorted_with(s: &Session, filter: TaskFilter, account: AccountChoice, all: &[Flagged]) -> Vec<Item> {
    let today = s.today();
    let mut rows: Vec<(Key, Item)> = tasks::sorted_of(s, filter, account)
        .into_iter()
        .filter_map(|id| s.mailbox.task(id))
        .map(|t| (key(t.is_complete(), t.completed, t.due, t.importance, t.id), Item::Task(t.id)))
        .collect();
    rows.extend(
        all.iter().filter(|f| f.passes(filter, today)).map(|f| (key(f.complete, f.completed, f.due, f.importance, f.id), Item::Message(f.id))),
    );
    rows.sort_by_key(|(key, _)| *key);
    rows.into_iter().map(|(_, item)| item).collect()
}

/// The rows of the list Tasks shows for `filter`: the To-Do List, or the tasks alone.
pub fn sorted(s: &Session, filter: TaskFilter) -> Vec<Item> {
    let account = shown_account(s);
    let all = if shows_mail(s) { flagged(s, account) } else { Vec::new() };
    sorted_with(s, filter, account, &all)
}

fn todo_list(s: &mut Session, v: &Value) -> CmdResult {
    let on = p::opt_bool(v, "value")?.unwrap_or(s.view.tasks_only);
    s.view.tasks_only = !on;
    if s.view.module != Module::Tasks {
        s.view.module = Module::Tasks;
    }
    Ok(json!({"value": on}))
}
