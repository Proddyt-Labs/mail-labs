// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tasks: to-do items.

use mailcraft_model::{AccountChoice, Id, Importance, Mailbox, Message, Origin, Task, TaskRepeat};
use mailcraft_time::{Date, DateTime};
use serde_json::{Value, json};

use super::tasks_remote::{keeps_tasks, task_accounts, tasks_home};
use super::{bad, done, fail, needs_message};
use crate::{CmdError, CmdResult, CommandSpec, Module, Session, TaskFilter, p};

mod status;
#[cfg(test)]
mod status_tests;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("tasks.new", "New Task", "Home › New", new).key("Mod+Shift+K").params(TASK),
        CommandSpec::new("tasks.edit", "Edit Task", "Task", edit)
            .params(r#"{"id"?: number, …the fields of tasks.new but `account`: a task stays in its account}"#)
            .selection(needs_task),
        CommandSpec::new("tasks.delete", "Delete", "Home › Delete", delete).params(ONE).selection(needs_task),
        CommandSpec::new("tasks.complete", "Mark Complete", "Home › Manage Task", complete)
            .params(r#"{"value"?: bool (default: toggle), "id"?: number} — a task that repeats makes the next one, which the answer has as `next`"#)
            .selection(needs_task),
        CommandSpec::new("tasks.recurrence", "Recurrence", "Home › Manage Task", recurrence)
            .params(r#"{"recurrence": the rule as in tasks.new | null (it no longer repeats), "id"?: number}"#)
            .selection(needs_repeatable),
        CommandSpec::new("tasks.select", "Select Task", "Tasks", select).pure().params(r#"{"id": number | null} (null selects nothing; anything else that isn't an id is refused)"#),
        CommandSpec::new("tasks.get", "Get Task", "Tasks", get).pure().params(ONE),
        CommandSpec::new("tasks.statusReport", "Send Status Report", "Home › Manage Task", status::report)
            .pure()
            .params(r#"{"id"?: number (default: the selected task), "discard"?: true} — starts a new message saying how the task stands (its title, status, dates, importance, categories and notes), for the owner to address and send; nothing is sent (a message being written stays open beside it, #286; `discard` changes nothing)"#)
            .selection(needs_task),
        CommandSpec::new("tasks.arrange", "Arrange Tasks By", "View › Arrangement", arrange).pure().params(r#"{"by": "dueDate"|"categories"}"#),
        CommandSpec::new("tasks.list", "List Tasks", "Tasks", list).pure().params(
            r#"{"filter"?: "active"|"today"|"overdue"|"completed"|"all", "account"?: "all" | "here" | number} (default: what the list shows; 0 is "here"; an account without To Do is refused)"#,
        ),
        CommandSpec::new("tasks.categorize", "Categorize", "Home › Tags", categorize)
            .params(r#"{"category": string, "value"?: bool, "id"?: number}"#)
            .selection(needs_task),
        CommandSpec::new("tasks.setStatus", "Set Task Status", "Tasks › Board", set_status)
            .params(r#"{"status": "toDo"|"inProgress"|"closed"|"done", "id"?: number (default: the selected task)} — Proddyt Labs fork: moves the task to that column of the board. toDo, inProgress and closed put the category A fazer, Em andamento or Fechada in place of the one it had of those (its other categories stay) and reopen a completed task; done marks it complete and leaves its categories as they are. The change goes to the account's server as any edit does. Answers {"id", "status", "complete", "categories"}"#)
            .selection(needs_task),
        CommandSpec::new("tasks.fromMessage", "Add to Tasks", "Home › Tags", from_message)
            .params(r#"{"id"?: number, "due"?: "YYYY-MM-DD"} (a message; default: the selected one) — the task goes to the message's account when it keeps to-dos, else where a new task goes; a message with a task already shows that one. The list moves to show it"#)
            .selection(needs_message),
    ]
}

const ONE: &str = r#"{"id"?: number} (default: the selected task). An `id` that names nothing (null, text, 0, a fraction) is refused"#;
const TASK: &str = r#"{"title": string, "notes"?: string, "due"?: "YYYY-MM-DD" | null, "start"?: "YYYY-MM-DD" | null, "importance"?: "low"|"normal"|"high", "categories"?: [string], "reminder"?: "YYYY-MM-DDTHH:MM" | null, "recurrence"?: {"freq": "daily"|"weekly"|"monthly"|"yearly", "interval"?: n, "byDay"?: ["mon",…], "nth"?: 1-5|-1, "count"?: n, "until"?: "YYYY-MM-DD"} | null, "account"?: number} — `recurrence`: it repeats from its due date (default: today; moved to the rule's first day, `start` and `reminder` with it) and completing it makes the next one, from today on; only for a task on this computer. `account`: the account whose To Do keeps it, 0 for this computer (default: whose tasks the list shows; with all of them, where the last one was put; if nobody has said, it stays here and can be offered to an account later). The list moves to show it"#;

const ONLY_HERE: &str = "only a task on this computer can repeat, not one in Microsoft To Do";
const NOT_DONE: &str = "a completed task can't repeat";

fn needs_task(s: &Session) -> Option<&'static str> {
    if s.sel.task.is_none() { Some("select a task first") } else { None }
}

fn needs_repeatable(s: &Session) -> Option<&'static str> {
    match s.sel.task.and_then(|id| s.mailbox.task(id)) {
        None => Some("select a task first"),
        Some(t) if !t.origin.is_local() => Some(ONLY_HERE),
        Some(t) if t.is_complete() => Some(NOT_DONE),
        Some(_) => None,
    }
}

fn target(s: &Session, v: &Value) -> Result<Id, CmdError> {
    let id = p::id_strict(v, "id")?.or(s.sel.task).ok_or_else(|| fail("select a task first"))?;
    s.mailbox.task(id).map(|t| t.id).ok_or_else(|| failed!("no task with id {id}", id))
}

fn apply(s: &Session, t: &mut Task, v: &Value) -> Result<(), CmdError> {
    let was_due = t.due;
    if let Some(title) = p::str(v, "title") {
        t.title = title.replace(['\r', '\n'], " ").trim().chars().take(500).collect();
    }
    if let Some(n) = p::str(v, "notes") {
        t.notes = n.to_string();
    }
    if v.get("due").is_some() {
        t.due = p::date(v, "due")?;
    }
    if v.get("start").is_some() {
        t.start = p::date(v, "start")?;
    }
    if let Some(i) = p::str(v, "importance") {
        t.importance = Importance::parse(i).ok_or_else(|| bad("`importance` is low, normal or high"))?;
    }
    if let Some(c) = p::strings(v, "categories") {
        t.categories = c;
    }
    if v.get("reminder").is_some() {
        let given = p::datetime(v, "reminder")?;
        // (One that only goes along with the due date, as many days and at the same time, says
        // nothing about the time of the later ones.)
        let moved = was_due.zip(t.due).map_or(0, |(was, due)| was.days_until(due));
        let along = t.reminder.map(|at| s.local(at)).map(|at| (at.date.add_days(moved), at.hour, at.minute));
        let goes_along = v.get("due").is_some() && given.map(|at| (at.date, at.hour, at.minute)) == along;
        t.reminder = given.map(|at| s.instant_of(at));
        let skipped = given.and_then(|at| skipped(s, at));
        if let Some(series) = t.repeat.as_mut().filter(|_| skipped.is_some() || !goes_along) {
            series.remind_at = skipped;
        }
    }
    Ok(())
}

/// How the to-do repeats, once `v` has been applied to the rest of it.
fn apply_recurrence(s: &Session, t: &mut Task, v: &Value) -> Result<(), CmdError> {
    match v.get("recurrence") {
        Some(Value::Null) => t.repeat = None,
        Some(rule) => {
            let rule = super::calendar::parse_recurrence(rule, t.repeat.as_ref().map(|series| &series.rule))?;
            if !t.origin.is_local() {
                return Err(fail(ONLY_HERE));
            }
            if t.is_complete() {
                return Err(fail(NOT_DONE));
            }
            let going_on = t.repeat.as_ref().filter(|_| v.get("due").is_none()).and_then(|series| series.ending_as(&rule));
            if going_on.is_some() {
                t.repeat = going_on;
            } else {
                // (Set, so that the start and the reminder go along from there.)
                let due = *t.due.get_or_insert_with(|| s.today());
                let repeat = TaskRepeat::starting(rule, due).ok_or_else(|| bad("`recurrence` gives no day"))?;
                let days = t.move_due(repeat.day);
                let remind_at = match &t.repeat {
                    Some(series) => series.remind_at,
                    None => p::datetime(v, "reminder")?.and_then(|at| skipped(s, at)),
                };
                t.repeat = Some(TaskRepeat { remind_at, ..repeat });
                // (On the same day it stays as it was said.)
                if days != 0 {
                    move_reminder(s, t, days);
                }
            }
        }
        None => {}
    }
    if t.repeat.is_some() && t.due.is_none() {
        return Err(fail("a task that repeats needs a due date"));
    }
    Ok(())
}

/// Move the reminder by `days`, to the same time on the owner's clock. A time the clocks skip on
/// that day is kept for the next one.
fn move_reminder(s: &Session, t: &mut Task, days: i64) {
    let Some(at) = t.reminder else { return };
    let mut wall = s.local(at);
    if let Some(minutes) = t.repeat.as_ref().and_then(|series| series.remind_at).filter(|m| *m < 24 * 60) {
        wall = DateTime { hour: (minutes / 60) as u8, minute: (minutes % 60) as u8, ..wall };
    }
    wall.date = wall.date.add_days(days);
    let at = s.instant_of(wall);
    t.reminder = Some(at);
    if let Some(series) = &mut t.repeat {
        series.remind_at = skipped(s, wall);
    }
}

/// The time of `at`, in minutes of the day, when the clocks skip it on that day.
fn skipped(s: &Session, at: DateTime) -> Option<u16> {
    (s.local(s.instant_of(at)) != at).then(|| u16::from(at.hour) * 60 + u16::from(at.minute))
}

/// The instant that the `reminder` of a call is. (A question to the owner says it too.)
pub(crate) fn reminder(s: &Session, v: &Value) -> Result<Option<mailcraft_time::Timestamp>, CmdError> {
    Ok(p::datetime(v, "reminder")?.map(|at| s.instant_of(at)))
}

/// Whose tasks the list shows: what the owner chose, while it means something. With no account
/// that keeps tasks there is nothing to choose, and an account that no longer does is All accounts.
pub fn shown_account(s: &Session) -> AccountChoice {
    match s.view.task_account {
        AccountChoice::Account(account) if keeps_tasks(&s.mailbox, account) => s.view.task_account,
        AccountChoice::Here if !task_accounts(&s.mailbox).is_empty() => AccountChoice::Here,
        _ => AccountChoice::All,
    }
}

/// Where a new task goes when nothing else says: where the owner last put one, else the account
/// they sent their local tasks to. `None` when they have never said: it stays here, and the
/// question about local tasks offers it like any other.
fn last_place(mailbox: &Mailbox) -> Option<Id> {
    if task_accounts(mailbox).is_empty() {
        return None;
    }
    mailbox.task_place.filter(|place| *place == 0 || keeps_tasks(mailbox, *place)).or_else(|| tasks_home(mailbox))
}

/// Where a new task goes unless told otherwise: an account, or 0 for this computer.
pub fn new_task_place(s: &Session) -> Option<Id> {
    match shown_account(s) {
        AccountChoice::Account(account) => Some(account),
        AccountChoice::Here => Some(0),
        AccountChoice::All => last_place(&s.mailbox),
    }
}

/// Where `tasks.new` puts a task: where `v` says, else [`new_task_place`].
fn place_of_new(s: &Session, v: &Value) -> Result<Option<Id>, CmdError> {
    let Some(account) = v.get("account") else { return Ok(new_task_place(s)) };
    let account = account.as_u64().ok_or_else(|| bad("`account` is an account's id, or 0 for this computer"))?;
    if account != 0 && !keeps_tasks(&s.mailbox, account) {
        return Err(bad("that account doesn't keep its to-dos with Microsoft"));
    }
    Ok(Some(account))
}

/// Where a to-do made from a message goes: that message's account when it keeps to-dos, else
/// where a new one goes.
pub(crate) fn place_of_message(s: &Session, message: &Message) -> Option<Id> {
    if keeps_tasks(&s.mailbox, message.account) { Some(message.account) } else { new_task_place(s) }
}

/// Where the task `id` would make with `v` goes, for the agent gate: `None` when it makes none or
/// nobody has said. The message is read as [`from_message`] reads it, so one named wrongly is an
/// error here too.
pub fn place_of(s: &Session, id: &str, v: &Value) -> Result<Option<Id>, CmdError> {
    match id {
        "tasks.new" if v.get("title").is_some_and(|title| !title.is_null()) => Ok(place_of_new(s, v).ok().flatten()),
        "tasks.fromMessage" => {
            let Some(message) = p::message_strict(v)?.or(s.reading()).and_then(|m| s.mailbox.message(m)) else { return Ok(None) };
            let made = s.mailbox.tasks.values().any(|t| t.message == Some(message.id));
            Ok(if made { None } else { place_of_message(s, message) })
        }
        _ => Ok(None),
    }
}

fn put(t: &mut Task, place: Id) {
    t.origin.account = place;
    t.kept_here = place == 0;
    // A build from before #632 doesn't know `kept_here`: it neither sends nor offers a to-do the
    // server refused, so a kept one is that too.
    t.local_only = t.kept_here;
}

/// A task just made or picked is in view: where the list doesn't show it, the list moves to it.
fn reveal(s: &mut Session, origin: &Origin) {
    if !shown_account(s).shows(origin) {
        s.view.task_account = AccountChoice::of(origin);
    }
}

/// Where a task or a contact lives, as an answer says it.
pub(crate) fn kept_at(mailbox: &Mailbox, origin: &Origin) -> String {
    mailbox.account(origin.account).map_or_else(|| "this computer".to_string(), |a| a.email.trim().to_string())
}

fn new(s: &mut Session, v: &Value) -> CmdResult {
    let mut t = Task::default();
    apply(s, &mut t, v)?;
    if t.title.is_empty() {
        return Err(bad("`title` is required"));
    }
    if let Some(place) = place_of_new(s, v)? {
        put(&mut t, place);
        // Where the owner last put one: an agent's task says nothing of where the owner's go.
        if s.agent.is_none() {
            s.mailbox.task_place = Some(place);
        }
    }
    apply_recurrence(s, &mut t, v)?;
    // Its categories take the spelling of its account's list; a new name joins it.
    if p::strings(v, "categories").is_some() {
        t.categories = super::category::spelled_all(s, t.origin.account, &t.categories, &[], t.origin.account)?;
    }
    reveal(s, &t.origin);
    let (account, kept_at) = (t.origin.account, kept_at(&s.mailbox, &t.origin));
    let id = s.mailbox.add_task(t);
    (s.sel.task, s.sel.todo_message) = (Some(id), None);
    Ok(json!({"id": id, "account": account, "keptAt": kept_at}))
}

/// What `tasks.new` or `tasks.edit` with `v` does to a to-do's categories, read as the commands
/// read it, for the agent gate (#661): the account whose list it uses, the names given and the
/// names it had. `None` when it gives none, or the command would refuse the call.
pub(crate) fn categories_given(s: &Session, id: &str, v: &Value) -> Option<(Id, Vec<String>, Vec<String>)> {
    let given = p::strings(v, "categories")?;
    match id {
        "tasks.new" if p::str(v, "title").is_some_and(|t| !t.trim().is_empty()) => Some((place_of_new(s, v).ok()?.unwrap_or(0), given, Vec::new())),
        "tasks.edit" => {
            let t = s.mailbox.task(target(s, v).ok()?)?;
            if v.get("account").is_some_and(|account| account.as_u64() != Some(t.origin.account)) {
                return None;
            }
            Some((t.origin.account, given, t.categories.clone()))
        }
        _ => None,
    }
}

fn edit(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    let mut t = s.mailbox.task(id).cloned().ok_or_else(|| fail("the task is gone"))?;
    if v.get("account").is_some_and(|account| account.as_u64() != Some(t.origin.account)) {
        return Err(bad("a task stays in its account"));
    }
    let had = t.categories.clone();
    let was_due = t.due;
    apply(s, &mut t, v)?;
    // One that repeats is due another day: its start and reminder stay as far before it, for the
    // ones that follow have them as this one does.
    if t.repeat.is_some()
        && let Some((was, due)) = was_due.zip(t.due)
    {
        let days = was.days_until(due);
        if v.get("start").is_none() {
            t.start = t.start.map(|start| start.add_days(days));
        }
        // (Due the same day, it stays as it was said.)
        if v.get("reminder").is_none() && days != 0 {
            move_reminder(s, &mut t, days);
        }
    }
    if t.title.is_empty() {
        return Err(fail("a task needs a title"));
    }
    apply_recurrence(s, &mut t, v)?;
    if p::strings(v, "categories").is_some() {
        t.categories = super::category::spelled_all(s, t.origin.account, &t.categories, &had, t.origin.account)?;
    }
    // Changed again: a change the server refused is tried again (one kept here stays so: `put`).
    t.local_only = t.kept_here;
    *s.mailbox.task_mut(id)? = t;
    Ok(json!({"id": id}))
}

/// `tasks.edit` of how it repeats, and nothing else.
fn recurrence(s: &mut Session, v: &Value) -> CmdResult {
    let rule = v.get("recurrence").ok_or_else(|| bad("`recurrence` is a rule, or null for none"))?;
    edit(s, &json!({"id": target(s, v)?, "recurrence": rule}))
}

fn delete(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    if s.mailbox.task(id).is_some_and(|t| t.origin.is_remote() && !t.origin.id.is_empty())
        && s.mailbox.task_gone.len() >= mailcraft_model::MAX_TASK_GONE
    {
        return Err(fail("too many deletions are waiting to be sent to Microsoft To Do; wait for them to go first"));
    }
    let order = sorted(s, s.view.task_filter);
    let at = order.iter().position(|x| *x == id);
    s.mailbox.remove_task(id)?;
    if s.sel.task == Some(id) {
        s.sel.task = at.and_then(|i| order.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| order.get(j)))).copied();
    }
    Ok(json!({"deleted": id}))
}

/// Whether Mark Complete, as its params say, completes the to-do or takes that back.
pub(crate) fn completes(s: &Session, v: &Value) -> Result<bool, CmdError> {
    let id = target(s, v)?;
    let t = s.mailbox.task(id).ok_or_else(|| failed!("no task with id {id}", id))?;
    Ok(p::bool(v, "value").unwrap_or(!t.is_complete()))
}

fn complete(s: &mut Session, v: &Value) -> CmdResult {
    let (id, done) = (target(s, v)?, completes(s, v)?);
    let (now, today) = (s.now(), s.today());
    let t = s.mailbox.task_mut(id)?;
    t.local_only = t.kept_here;
    let mut next = None;
    if done && !t.is_complete() {
        // The series goes on with the next one: this one, marked incomplete again, makes no other.
        next = t.next(today).map(|next| (next, t.reminder, t.due));
        t.repeat = None;
    }
    t.completed = if done { Some(t.completed.unwrap_or(now)) } else { None };
    let message = t.message;
    // A to-do made from a flagged message keeps that flag in step.
    if let Some(m) = message
        && let Ok(m) = s.mailbox.message_mut(m)
    {
        m.flag = if done { mailcraft_model::FlagStatus::Complete } else { mailcraft_model::FlagStatus::Flagged };
    }
    let next = next.map(|(mut next, reminder, was)| {
        let days = was.zip(next.due).map_or(0, |(was, due)| was.days_until(due));
        next.reminder = reminder;
        move_reminder(s, &mut next, days);
        s.mailbox.add_task(next)
    });
    Ok(json!({"id": id, "complete": done, "next": next}))
}

fn select(s: &mut Session, v: &Value) -> CmdResult {
    // `null` selects nothing, as leaving `id` out does; an id named wrongly is refused (#553).
    let named = if v.get("id").is_some_and(Value::is_null) { None } else { p::id_strict(v, "id")? };
    s.sel.task = match named {
        Some(id) => Some(s.mailbox.task(id).map(|t| t.id).ok_or_else(|| failed!("no task with id {id}", id))?),
        None => None,
    };
    // One row of the To-Do List is selected: a task or a flagged message (#2369).
    if s.sel.task.is_some() {
        s.sel.todo_message = None;
    }
    done()
}

pub(super) fn task_json(s: &Session, t: &Task) -> Value {
    json!({
        "id": t.id, "title": t.title, "notes": t.notes, "due": t.due.map(Date::iso), "start": t.start.map(Date::iso),
        "complete": t.is_complete(), "completed": t.completed.map(mailcraft_time::format_iso_utc), "overdue": t.is_overdue(s.today()),
        "dueLabel": t.due_label(s.today()), "importance": t.importance, "categories": t.categories, "message": t.message,
        "reminder": t.reminder.map(|r| s.local(r).iso()), "account": t.origin.account, "keptAt": kept_at(&s.mailbox, &t.origin),
        "recurrence": t.repeat.as_ref().map(|r| json!({"rule": r.rule, "text": r.rule.describe(r.first)})),
    })
}

fn get(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    s.mailbox.task(id).map(|t| task_json(s, t)).ok_or_else(|| fail("the task is gone"))
}

/// Tasks as the list shows them: open ones by due date (undated last), then finished ones,
/// most recently finished first.
pub fn sorted(s: &Session, filter: TaskFilter) -> Vec<Id> {
    sorted_of(s, filter, shown_account(s))
}

pub(super) fn sorted_of(s: &Session, filter: TaskFilter, account: AccountChoice) -> Vec<Id> {
    let today = s.today();
    let mut v: Vec<&Task> = s
        .mailbox
        .tasks
        .values()
        .map(|t| t.as_ref())
        .filter(|t| account.shows(&t.origin))
        .filter(|t| match filter {
            TaskFilter::Active => !t.is_complete(),
            TaskFilter::Today => !t.is_complete() && t.due.is_some_and(|d| d <= today),
            TaskFilter::Overdue => t.is_overdue(today),
            TaskFilter::Completed => t.is_complete(),
            TaskFilter::All => true,
        })
        .collect();
    v.sort_by(|a, b| {
        a.is_complete()
            .cmp(&b.is_complete())
            .then_with(|| b.completed.cmp(&a.completed))
            .then_with(|| a.due.is_none().cmp(&b.due.is_none()))
            .then_with(|| a.due.cmp(&b.due))
            .then_with(|| b.importance.cmp(&a.importance))
            .then(a.id.cmp(&b.id))
    });
    v.into_iter().map(|t| t.id).collect()
}

fn arrange(s: &mut Session, v: &Value) -> CmdResult {
    s.view.task_sort = crate::session::parse_enum::<crate::TaskSort>(p::req_str(v, "by")?).ok_or_else(|| bad("`by` is dueDate or categories"))?;
    Ok(json!({"by": s.view.task_sort}))
}

/// The `filter` and `account` of a listing (`tasks.list`, `todo.list`), each the view's own when
/// it isn't given.
pub(crate) fn list_params(s: &Session, v: &Value) -> Result<(TaskFilter, AccountChoice), crate::CmdError> {
    let filter = match p::str(v, "filter") {
        Some(f) => crate::session::parse_enum::<TaskFilter>(f).ok_or_else(|| bad("`filter` is active, today, overdue, completed or all"))?,
        None => s.view.task_filter,
    };
    let account = match v.get("account") {
        Some(a) => AccountChoice::parse(a).ok_or_else(|| bad("`account` is all, here or an account's id"))?,
        None => shown_account(s),
    };
    Ok((filter, account))
}

fn list(s: &mut Session, v: &Value) -> CmdResult {
    let (filter, account) = list_params(s, v)?;
    // As `view.taskAccount`: an account with no to-dos of its own is refused, not listed as empty.
    if matches!(account, AccountChoice::Account(id) if !keeps_tasks(&s.mailbox, id)) {
        return Err(bad("that account doesn't keep its to-dos with Microsoft"));
    }
    let items: Vec<Value> = sorted_of(s, filter, account).into_iter().filter_map(|id| s.mailbox.task(id)).map(|t| task_json(s, t)).collect();
    Ok(json!({"filter": filter, "account": account.code(), "tasks": items}))
}

<<<<<<< HEAD
/// Proddyt Labs fork: a column of the Tasks board. An open task is in the column of its first
/// status category ([`mailcraft_model::STATUS_CATEGORIES`]), else in To do; a completed one in
/// Done, whatever its categories say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BoardColumn {
    ToDo,
    InProgress,
    Closed,
    Done,
}

impl BoardColumn {
    pub const ALL: [BoardColumn; 4] = [BoardColumn::ToDo, BoardColumn::InProgress, BoardColumn::Closed, BoardColumn::Done];

    /// The column a task stands in.
    pub fn of(task: &Task) -> BoardColumn {
        if task.is_complete() {
            return BoardColumn::Done;
        }
        let status = task.categories.iter().find(|c| mailcraft_model::is_status_category(c));
        match status.map(|c| c.trim().to_lowercase()) {
            Some(c) if c == mailcraft_model::STATUS_IN_PROGRESS.to_lowercase() => BoardColumn::InProgress,
            Some(c) if c == mailcraft_model::STATUS_CLOSED.to_lowercase() => BoardColumn::Closed,
            _ => BoardColumn::ToDo,
        }
    }

    /// What `tasks.setStatus` calls it.
    pub fn code(self) -> &'static str {
        match self {
            BoardColumn::ToDo => "toDo",
            BoardColumn::InProgress => "inProgress",
            BoardColumn::Closed => "closed",
            BoardColumn::Done => "done",
        }
    }

    pub fn parse(code: &str) -> Option<BoardColumn> {
        BoardColumn::ALL.into_iter().find(|c| c.code().eq_ignore_ascii_case(code.trim()))
    }

    /// The status category it stands for; none for Done.
    pub fn category(self) -> Option<&'static str> {
        match self {
            BoardColumn::ToDo => Some(mailcraft_model::STATUS_TO_DO),
            BoardColumn::InProgress => Some(mailcraft_model::STATUS_IN_PROGRESS),
            BoardColumn::Closed => Some(mailcraft_model::STATUS_CLOSED),
            BoardColumn::Done => None,
        }
    }
}

/// `tasks.setStatus`: the task to another column of the board, through the same fields an edit
/// changes, so that the account's server is told as for any other change.
fn set_status(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    let column = BoardColumn::parse(p::req_str(v, "status")?).ok_or_else(|| bad("`status` is toDo, inProgress, closed or done"))?;
    let now = s.now();
    let account = s.mailbox.task(id).map(|t| t.origin.account).ok_or_else(|| fail("the task is gone"))?;
    // The status category takes the spelling of its account's list; a new name joins it.
    let spelling = match column.category() {
        Some(name) => Some(super::category::spelled(s, account, name, true)?),
        None => None,
    };
    let t = s.mailbox.task_mut(id)?;
    if let Some(spelling) = spelling {
        t.categories.retain(|c| !mailcraft_model::is_status_category(c));
        t.categories.insert(0, spelling);
        t.completed = None;
    } else {
        t.completed = Some(t.completed.unwrap_or(now));
    }
    // Changed again: a change the server refused is tried again (one kept here stays so).
    t.local_only = t.kept_here;
    let (done, categories, message) = (t.is_complete(), t.categories.clone(), t.message);
    // A to-do made from a flagged message keeps that flag in step, as `tasks.complete` does.
    if let Some(m) = message
        && let Ok(m) = s.mailbox.message_mut(m)
    {
        m.flag = if done { mailcraft_model::FlagStatus::Complete } else { mailcraft_model::FlagStatus::Flagged };
    }
    Ok(json!({"id": id, "status": column.code(), "complete": done, "categories": categories}))
}

fn categorize(s: &mut Session, v: &Value) -> CmdResult {
=======
/// What a Categorize call does, as its params say: the to-do, the category, the account whose
/// list the to-do uses, and whether it is put on. The agent gate reads them through this too
/// (#661), so that the two never differ.
pub(crate) fn categorizing(s: &Session, v: &Value) -> Result<(Id, String, Id, bool), CmdError> {
>>>>>>> upstream/main
    let id = target(s, v)?;
    let name = mailcraft_model::remote::category_name(p::req_str(v, "category")?).ok_or_else(|| bad("`category` is empty"))?;
    let t = s.mailbox.task(id).ok_or_else(|| failed!("no task with id {id}", id))?;
    let (account, has) = (t.origin.account, t.categories.iter().any(|x| mailcraft_model::sync::same_category(x, &name)));
    Ok((id, name, account, p::bool(v, "value").unwrap_or(!has)))
}

fn categorize(s: &mut Session, v: &Value) -> CmdResult {
    let (id, name, account, on) = categorizing(s, v)?;
    // The to-do takes the spelling of its account's list; a new name joins that list.
    let spelling = super::category::spelled(s, account, &name, on)?;
    if on && let Some(t) = s.mailbox.task(id).filter(|t| super::category::has_own_spelling(&t.categories, &name)) {
        return Ok(json!({"id": id, "categories": t.categories}));
    }
    let t = s.mailbox.task_mut(id)?;
    t.categories.retain(|x| !mailcraft_model::sync::same_category(x, &name));
    if on {
        t.categories.push(spelling);
    }
    Ok(json!({"id": id, "categories": t.categories}))
}

fn from_message(s: &mut Session, v: &Value) -> CmdResult {
    let mid = p::message_strict(v)?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    let due = p::date(v, "due")?;
    let m = s.mailbox.message(mid).ok_or_else(|| failed!("no message with id {id}", id = mid))?;
    // One to-do per message.
    if let Some(existing) = s.mailbox.tasks.values().find(|t| t.message == Some(mid)).cloned() {
        (s.sel.task, s.sel.todo_message) = (Some(existing.id), None);
        reveal(s, &existing.origin);
        return Ok(json!({"id": existing.id, "existing": true}));
    }
    let place = place_of_message(s, m);
    let mut task = Task {
        title: m.topic(),
        // (The sender as names are shown, #454; an address in the name's place whole, as long as
        // an address can be, since the notes keep it.)
        notes: format!("From {}: {}", m.from.shown_name(mailcraft_model::MAX_ADDRESS), crate::list::shown_preview(s, m, 300)),
        due,
        message: Some(mid),
        importance: m.importance,
        ..Default::default()
    };
    if let Some(place) = place {
        put(&mut task, place);
    }
    reveal(s, &task.origin);
    let id = s.mailbox.add_task(task);
    let m = s.mailbox.message_mut(mid)?;
    if m.flag == mailcraft_model::FlagStatus::None {
        m.flag = mailcraft_model::FlagStatus::Flagged;
    }
    (s.sel.task, s.sel.todo_message) = (Some(id), None);
    s.view.module = Module::Tasks;
    Ok(json!({"id": id, "existing": false}))
}
