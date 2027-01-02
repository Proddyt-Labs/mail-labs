// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A sign-in the credential store wouldn't keep is still the session's (#2328): when the store
//! refuses the refresh token an Inbox pass brought, Send/Receive goes on by itself with it, from
//! memory, and nothing looks remembered that isn't.

use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::sync::Tokens;
use serde_json::json;

use crate::{GraphResult, MailApp, SecretStore, Services};

/// A credential store that answers what it was given at the start and refuses every write.
#[derive(Clone, Default)]
struct Refusing {
    deleted: Arc<Mutex<Vec<String>>>,
}

impl SecretStore for Refusing {
    fn get(&self, _: &str) -> Option<String> {
        None
    }
    fn set(&self, _: &str, _: &str) -> Result<(), mailcraft_host::SecretError> {
        Err(mailcraft_host::SecretError::Refused)
    }
    fn delete(&self, key: &str) {
        self.deleted.lock().unwrap().push(key.to_string());
    }
}

/// A window with a Microsoft account whose refresh token was read from the store at the start,
/// as a window opened with remembered sign-ins has it, and no sign-in of its own this session.
fn window(store: &Refusing) -> (MailApp, u64, String) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    a.ui.remember_sign_in = true;
    a.ui.sign_ins_bound = true;
    let id = a.execute("account.add", json!({"email": "me@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    a.services.sign_in = Some(Box::new(|_| mpsc::channel().1));
    a.services.graph = Some(Box::new(|_| mpsc::channel().1));
    a.services.secrets = Some(Arc::new(store.clone()));
    let key = MailApp::secret_key("refresh", a.session.mailbox.account(id).unwrap());
    a.secret_cache.insert(key.clone(), "remembered-at-start".into());
    (a, id, key)
}

#[test]
fn a_refresh_token_the_store_refuses_keeps_send_receive_going_from_memory() {
    let store = Refusing::default();
    let (mut a, id, key) = window(&store);
    assert!(a.can_sync_quietly(id), "the remembered sign-in lets Send/Receive start by itself");
    assert!(!a.tokens.contains_key(&id), "nobody signed in on the provider's page this session");

    // The Inbox pass comes back with a new refresh token, and the store won't keep it.
    let now = mailcraft_time::now();
    let tokens = Tokens { access: "access-new".into(), refresh: "refresh-new".into(), expires_at: now + 3_600, ..Default::default() };
    a.finish_inbox_pass(id, GraphResult { account: id, tokens: Some(tokens), ..Default::default() }, false, None);

    // Nothing looks remembered that isn't: the store's entry and the copy read from it are gone.
    assert_eq!(store.deleted.lock().unwrap().as_slice(), [key]);
    assert_eq!(a.remembered("refresh", id), None);
    // But the session keeps the new token, and the next rounds and Inbox checks, which all ask
    // `can_sync_quietly` first, start by themselves.
    assert_eq!(a.tokens.get(&id).map(|t| t.refresh.as_str()), Some("refresh-new"));
    assert!(a.can_sync_quietly(id), "left out of every quiet round after one refused write");
}

#[test]
fn a_password_the_store_refuses_is_not_kept_as_a_token() {
    let store = Refusing::default();
    let (mut a, id, _) = window(&store);
    a.remember("password", id, "typed");
    assert!(!a.tokens.contains_key(&id));
}

/// A Microsoft account with a sign-in of this session, and a calendar host whose answer the test
/// sends when it wants to: with an event and a new refresh token.
fn calendar_window() -> (MailApp, u64, Arc<Mutex<Option<mpsc::Sender<GraphResult>>>>) {
    let mut a = MailApp::new(Session::empty(), Services::default());
    a.autosave = false;
    let id = a.execute("account.add", json!({"email": "me@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let own = Tokens { access: "own-access".into(), refresh: "own-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    a.tokens.insert(id, own.clone());
    a.graph_tokens.insert(id, own);
    let held: Arc<Mutex<Option<mpsc::Sender<GraphResult>>>> = Arc::default();
    let hold = held.clone();
    a.services.graph = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        *hold.lock().unwrap() = Some(tx);
        rx
    }));
    (a, id, held)
}

fn answer(id: u64, held: &Arc<Mutex<Option<mpsc::Sender<GraphResult>>>>) {
    let (from, to) = (0, 86_400);
    let events = mailcraft_model::remote::EventsDownload {
        account: id,
        email: "me@example.org".into(),
        from,
        to,
        complete: true,
        events: vec![mailcraft_model::remote::RemoteEvent {
            id: "e-1".into(),
            title: "From before".into(),
            start: 3_600,
            end: 7_200,
            ..Default::default()
        }],
        ..Default::default()
    };
    let tokens =
        Tokens { access: "job-access".into(), refresh: "job-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    held.lock().unwrap().take().unwrap().send(GraphResult { account: id, events: Some(events), tokens: Some(tokens), ..Default::default() }).unwrap();
}

/// CodeRabbit on #2330: a calendar job that started before the owner changed the account's
/// sign-in must not hand its token to the session afterwards, where quiet Send/Receive would
/// renew it for the changed account. Its answer is let go of whole, and the owner is told.
#[test]
fn a_calendar_answer_after_the_sign_in_changed_is_not_taken() {
    let (mut a, id, held) = calendar_window();
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    answer(id, &held);
    a.poll_calendar();
    assert!(!a.calendar_syncing());
    assert!(a.tokens.get(&id).is_none_or(|t| t.refresh != "job-refresh"), "the job's token isn't the session's");
    assert!(a.graph_tokens.get(&id).is_none_or(|t| t.refresh != "job-refresh" && t.access != "job-access"));
    assert!(!a.session.mailbox.events.values().any(|e| e.title == "From before"), "nothing taken in");
    let problems = a.sync_problems.iter().find(|(acc, ..)| *acc == id).map(|(.., lines)| lines.len()).unwrap_or(0);
    assert!(problems >= 1, "the owner is told");
}

#[test]
fn a_calendar_answer_for_an_unchanged_sign_in_is_taken() {
    let (mut a, id, held) = calendar_window();
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    // A name is no part of the sign-in.
    a.execute("account.edit", json!({"id": id, "name": "Work"})).unwrap();
    answer(id, &held);
    a.poll_calendar();
    assert_eq!(a.tokens.get(&id).map(|t| t.refresh.as_str()), Some("job-refresh"));
    assert_eq!(a.graph_tokens.get(&id).map(|t| t.access.as_str()), Some("job-access"));
}

#[test]
fn a_calendar_answer_for_a_removed_account_is_not_taken() {
    let (mut a, id, held) = calendar_window();
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    let _ = a.execute("account.remove", json!({"id": id, "confirmed": true}));
    answer(id, &held);
    a.poll_calendar();
    assert!(!a.tokens.contains_key(&id) && !a.graph_tokens.contains_key(&id));
}

/// CodeRabbit on #2330: a check of the calendar connection that started before the sign-in
/// changed keeps nothing of its answer: not its token, nor a refusal of the token the account has
/// now, nor a call for permission.
#[test]
fn a_calendar_check_after_the_sign_in_changed_changes_nothing() {
    use crate::{CalendarCheckRequest, CalendarCheckResult};
    let (mut a, id, _) = calendar_window();
    let held: Arc<Mutex<Option<mpsc::Sender<CalendarCheckResult>>>> = Arc::default();
    let hold = held.clone();
    a.services.check_calendar = Some(Box::new(move |_: CalendarCheckRequest| {
        let (tx, rx) = mpsc::channel();
        *hold.lock().unwrap() = Some(tx);
        rx
    }));
    a.execute("ui.checkCalendar", json!({"confirmed": true})).unwrap();
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    let tokens =
        Tokens { access: "check-access".into(), refresh: "check-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    let graph = a.graph_tokens.get(&id).cloned();
    held.lock()
        .unwrap()
        .take()
        .unwrap()
        .send(CalendarCheckResult { account: id, tokens: Some(tokens), token_refused: true, consent_needed: true, ..Default::default() })
        .unwrap();
    a.poll_calendar_check();
    assert_eq!(a.graph_tokens.get(&id).cloned(), graph, "the account's Graph token is as it was");
    assert!(a.tokens.get(&id).is_none_or(|t| t.refresh != "check-refresh"));
    assert!(!a.session.driver.calendar.consent_needed.contains(&id), "no call for permission");
    // Its verdict was about the sign-in let go of: the owner is told that, not that it works.
    let verdict = a.calendar_check_report().first().cloned().unwrap_or_default();
    assert!(verdict.contains("sign-in changed"), "{verdict}");
}

/// CodeRabbit on #2330: what the server said to the changes that went up with a job whose answer
/// is let go of still settles them: they went, and would go again (a forward twice) if not.
#[test]
fn a_calendar_answer_let_go_of_still_settles_the_changes_that_went_up() {
    use mailcraft_model::remote::{EventChange, EventChangeKind, EventOp, EventOutcome, EventResult, EventsUploaded};
    let (mut a, id, held) = calendar_window();
    a.session.mailbox.event_changes.push(EventChange {
        account: id,
        kind: EventChangeKind::Delete,
        event: 999,
        remote: "r-1".into(),
        ..Default::default()
    });
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    let op = EventOp { kind: EventChangeKind::Delete, event: 999, remote: "r-1".into(), ..Default::default() };
    let uploaded =
        EventsUploaded { account: id, outcomes: vec![EventOutcome { op, result: EventResult::Done, ..Default::default() }], ..Default::default() };
    held.lock().unwrap().take().unwrap().send(GraphResult { account: id, uploaded: Some(uploaded), ..Default::default() }).unwrap();
    a.poll_calendar();
    assert!(a.session.mailbox.event_changes.iter().all(|c| c.event != 999), "the deletion that went is settled");
}

/// CodeRabbit on #2330: a refusal in an answer let go of was made to the sign-in the account no
/// longer has: it asks for no permission, and the change keeps its retry under the new sign-in.
#[test]
fn a_refusal_in_a_calendar_answer_let_go_of_asks_for_no_permission() {
    use mailcraft_model::remote::{EventChange, EventChangeKind, EventOp, EventOutcome, EventResult, EventsUploaded};
    let (mut a, id, held) = calendar_window();
    a.session.mailbox.event_changes.push(EventChange {
        account: id,
        kind: EventChangeKind::Delete,
        event: 999,
        remote: "r-1".into(),
        ..Default::default()
    });
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    let op = EventOp { kind: EventChangeKind::Delete, event: 999, remote: "r-1".into(), ..Default::default() };
    let uploaded =
        EventsUploaded { account: id, outcomes: vec![EventOutcome { op, result: EventResult::Denied, ..Default::default() }], ..Default::default() };
    held.lock().unwrap().take().unwrap().send(GraphResult { account: id, uploaded: Some(uploaded), ..Default::default() }).unwrap();
    a.poll_calendar();
    assert!(a.session.driver.calendar.consent_needed.is_empty(), "no call for permission");
    let change = a.session.mailbox.event_changes.iter().find(|c| c.event == 999);
    assert!(change.is_some_and(|c| !c.denied), "the change waits, not marked refused");
}

/// Review of #2330: a new contact refused in an answer let go of never reached the server (403):
/// it is not taken for sent. Else, deleted here, it would be matched with another of the server's
/// contacts of the same name and address, and that one deleted there.
#[test]
fn a_new_contact_refused_in_an_answer_let_go_of_is_not_taken_for_sent() {
    use mailcraft_model::contact_sync::{ContactChangeKind, ContactOutcome, ContactResult, ContactsUpload, ContactsUploaded};
    use mailcraft_model::remote::{ContactsDownload, RemoteContact};
    let (mut a, id, held) = calendar_window();
    let download = |contacts: Vec<RemoteContact>| ContactsDownload {
        account: id,
        email: "me@example.org".into(),
        complete: true,
        contacts,
        ..Default::default()
    };
    a.session.run("sync.applyContacts", &json!({"download": download(vec![])})).unwrap();
    let dee = a.execute("people.new", json!({"first": "Dee", "email": "dee@example.org"})).unwrap()["id"].as_u64().unwrap();
    let upload: ContactsUpload = serde_json::from_value(a.session.run("sync.contactChanges", &json!({"account": id})).unwrap()).unwrap();
    let op = upload.ops.into_iter().find(|op| op.contact == dee && op.kind == ContactChangeKind::Create).unwrap();
    assert!(a.calendar_tick_at(true, 0.0), "a calendar job started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    let outcome = ContactOutcome { op: op.clone(), result: ContactResult::Denied, status: 403, ..Default::default() };
    let uploaded = ContactsUploaded { account: id, email: "me@example.org".into(), outcomes: vec![outcome], ..Default::default() };
    held.lock().unwrap().take().unwrap().send(GraphResult { account: id, contacts_uploaded: Some(uploaded), ..Default::default() }).unwrap();
    a.poll_calendar();
    assert!(a.session.mailbox.contact_changes.iter().any(|c| c.contact == dee && !c.sent), "tried again, not taken for sent");
    // Deleted here, then a download lists another Dee of the server's.
    a.execute("people.delete", json!({"id": dee})).unwrap();
    let theirs = RemoteContact { id: "c-other".into(), change_key: "ck-other".into(), ..op.values.clone() };
    a.session.run("sync.applyContacts", &json!({"download": download(vec![theirs])})).unwrap();
    assert!(
        !a.session.mailbox.contact_changes.iter().any(|c| c.kind == ContactChangeKind::Delete),
        "no deletion of the server's other Dee: {:?}",
        a.session.mailbox.contact_changes
    );
}

/// A Microsoft account with a sign-in of this session, and a To Do host whose answers the test
/// queues before the job starts (the host answers at once).
fn tasks_window() -> (MailApp, u64, Arc<Mutex<std::collections::VecDeque<crate::task_sync::TasksResult>>>) {
    let mut a = MailApp::new(Session::at(mailcraft_model::Mailbox::with_local_account("", ""), 1_791_993_600, 0), Services::default());
    a.autosave = false;
    let id = a.execute("account.add", json!({"email": "me@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let own = Tokens { access: "own-access".into(), refresh: "own-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    a.tokens.insert(id, own);
    a.services.secrets = Some(Arc::new(Refusing::default()));
    let answers: Arc<Mutex<std::collections::VecDeque<crate::task_sync::TasksResult>>> = Arc::default();
    let queued = answers.clone();
    a.services.graph_tasks = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        tx.send(queued.lock().unwrap().pop_front().unwrap_or_default()).unwrap();
        rx
    }));
    (a, id, answers)
}

fn tasks_answer(id: u64) -> crate::task_sync::TasksResult {
    use mailcraft_model::remote_tasks::{RemoteTask, RemoteTaskList, TasksDownload};
    let download = TasksDownload {
        account: id,
        email: "me@example.org".into(),
        complete: true,
        lists: vec![RemoteTaskList { id: "L1".into(), complete: true, shared: false }],
        tasks: vec![RemoteTask { id: "t-1".into(), list: "L1".into(), title: "From before".into(), ..Default::default() }],
    };
    let tokens =
        Tokens { access: "job-access".into(), refresh: "job-refresh".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
    crate::task_sync::TasksResult { account: id, tokens: Some(tokens), download: Some(download), ..Default::default() }
}

/// Part of #2525 (CodeRabbit on #2330): a To Do job that started before the owner changed the
/// account's sign-in must not hand its token to the session afterwards, where quiet Send/Receive
/// would renew it for the changed account. Nothing of its answer is taken, and the owner is told.
#[test]
fn a_tasks_answer_after_the_sign_in_changed_is_not_taken() {
    let (mut a, id, answers) = tasks_window();
    answers.lock().unwrap().push_back(tasks_answer(id));
    assert!(a.tasks_tick_at(0.0), "a to-do job started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    a.poll_tasks();
    assert!(!a.tasks.busy());
    assert!(a.tokens.get(&id).is_none_or(|t| t.refresh != "job-refresh"), "the job's token isn't the session's");
    assert!(!a.session.mailbox.tasks.values().any(|t| t.title == "From before"), "nothing taken in");
    assert_eq!(a.session.driver.tasks.perm.get(&id), None, "no permission noted from the old sign-in");
    let problems = a.sync_problems.iter().find(|(acc, ..)| *acc == id).map(|(.., lines)| lines.len()).unwrap_or(0);
    assert!(problems >= 1, "the owner is told");
}

#[test]
fn a_tasks_answer_for_an_unchanged_sign_in_is_taken() {
    let (mut a, id, answers) = tasks_window();
    answers.lock().unwrap().push_back(tasks_answer(id));
    assert!(a.tasks_tick_at(0.0), "a to-do job started");
    // A name is no part of the sign-in.
    a.execute("account.edit", json!({"id": id, "name": "Work"})).unwrap();
    a.poll_tasks();
    assert_eq!(a.tokens.get(&id).map(|t| t.refresh.as_str()), Some("job-refresh"));
    assert!(a.session.mailbox.tasks.values().any(|t| t.title == "From before"));
}

#[test]
fn a_tasks_answer_for_a_removed_account_is_not_taken() {
    let (mut a, id, answers) = tasks_window();
    answers.lock().unwrap().push_back(tasks_answer(id));
    assert!(a.tasks_tick_at(0.0), "a to-do job started");
    a.execute("account.remove", json!({"id": id, "confirmed": true})).unwrap();
    a.poll_tasks();
    assert!(!a.tasks.busy());
    assert!(!a.tokens.contains_key(&id));
    assert!(!a.has_sync_problems(), "nothing is said for an account that is gone");
    assert!(!a.session.mailbox.tasks.values().any(|t| t.title == "From before"));
}

/// Start a job that carries a new to-do, with `result` for its outcome, change the sign-in under
/// it, and take the answer in. Returns the window, the account and the new to-do's id.
fn tasks_upload_let_go(result: mailcraft_model::remote_tasks::TaskResult, denied: bool) -> (MailApp, u64, u64) {
    use mailcraft_model::remote_tasks::{TaskOpKind, TaskOutcome, TasksUploaded};
    let (mut a, id, answers) = tasks_window();
    let nothing = || crate::task_sync::TasksResult {
        account: id,
        download: Some(mailcraft_model::remote_tasks::TasksDownload { account: id, complete: true, ..Default::default() }),
        ..Default::default()
    };
    answers.lock().unwrap().push_back(nothing());
    assert!(a.tasks_tick_at(0.0), "a first job started");
    a.poll_tasks();
    a.execute("tasks.sendLocal", json!({"account": id})).unwrap();
    let task = a.execute("tasks.new", json!({"title": "Write the report"})).unwrap()["id"].as_u64().unwrap();
    let outcome = TaskOutcome { kind: TaskOpKind::Create, task, id: "srv-1".into(), list: "L1".into(), result, ..Default::default() };
    let uploaded = TasksUploaded { account: id, email: "me@example.org".into(), outcomes: vec![outcome], ..Default::default() };
    answers.lock().unwrap().push_back(crate::task_sync::TasksResult { account: id, uploaded: Some(uploaded), denied, ..tasks_answer(id) });
    assert!(!a.tasks_tick_at(1_000.0), "the change waits a quiet moment");
    assert!(a.tasks_tick_at(10_000.0), "a job with the new to-do started");
    a.execute("account.edit", json!({"id": id, "tenant": "contoso.example"})).unwrap();
    a.poll_tasks();
    (a, id, task)
}

#[test]
fn a_tasks_answer_let_go_of_still_settles_the_changes_that_went_up() {
    let (a, id, task) = tasks_upload_let_go(mailcraft_model::remote_tasks::TaskResult::Done, false);
    let settled = a.session.mailbox.task(task).map(|t| (t.origin.account, t.origin.id.clone()));
    assert_eq!(settled, Some((id, "srv-1".to_string())), "the to-do that went up is the server's now, not sent again");
    assert!(a.tokens.get(&id).is_none_or(|t| t.refresh != "job-refresh"));
    assert!(!a.session.mailbox.tasks.values().any(|t| t.title == "From before"), "what it read isn't taken in");
    assert_eq!(a.session.driver.tasks.book.failures(id), 1, "the read was let go of: tried again after the short wait");
}

/// A refusal in an answer let go of was made to the sign-in the account no longer has: it asks for
/// no permission and holds nothing.
#[test]
fn a_refusal_in_a_tasks_answer_let_go_of_asks_for_no_permission() {
    let (a, id, task) = tasks_upload_let_go(mailcraft_model::remote_tasks::TaskResult::Denied, true);
    assert_eq!(
        a.session.driver.tasks.perm.get(&id),
        Some(&crate::task_sync::Permission::Given),
        "no refusal noted: it stays as the first job left it"
    );
    assert!(a.session.mailbox.task(task).is_some_and(|t| t.origin.id.is_empty()), "the change waits to be sent again");
    assert!(!a.account_problem_lines(id).iter().any(|l| l.contains("may not change")), "no word of a refusal made to the old sign-in");
}
