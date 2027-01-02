// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changes to events, contacts, to-dos and rules that came with a mailbox file go to no server
//! before the owner says so, whatever hands them over. Synthetic addresses only.

use std::path::Path;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactFolder};
use mailcraft_model::remote::{EventChange, EventChangeKind};
use mailcraft_model::sync::{FolderDelta, RemoteFlags, ServerDraft, ServerMessage};
use mailcraft_model::{
    Account, AccountKind, Address, Attendee, Calendar, Contact, Event, FlagStatus, FolderKind, Id, Keep, Mailbox, Message, Origin, Pending, Queued,
    Rule, RuleGone, ServerFolder, Task, TaskGone,
};
use serde_json::json;

use crate::Session;
use crate::cmd::{contacts_remote, remote, rules_remote, tasks_remote};

pub(super) const NOW: i64 = 1_790_000_000;

/// An account of `kind` whose folders its server has, with one message in the Inbox that its server
/// knows too, as it is here.
pub(super) fn in_step(kind: AccountKind) -> (Session, Id, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let add = match kind {
        AccountKind::Microsoft => json!({"email": "ada@example.org", "kind": "microsoft"}),
        AccountKind::Exchange => json!({"email": "ada@example.org", "kind": "exchange", "ews": {"url": "https://ex.example.org/EWS/Exchange.asmx"}}),
        AccountKind::Jmap => json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": "https://jmap.example.org/session"}}),
        _ => json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}),
    };
    let account = s.run("account.add", &add).unwrap()["id"].as_u64().unwrap();
    if kind == AccountKind::Microsoft {
        let work = mailcraft_model::OAuth { directory: mailcraft_model::Directory::Organisation, ..Default::default() };
        s.mailbox.account_mut(account).unwrap().oauth = Some(work);
    }
    let imap = kind == AccountKind::Imap;
    for f in s.mailbox.folders.iter_mut().filter(|f| f.account == account && f.kind != FolderKind::Outbox) {
        if imap {
            (f.remote, f.uid_validity) = (f.name.clone(), 7);
        } else {
            f.server = Some(ServerFolder {
                id: format!("f-{}", f.name.replace(' ', "-")),
                name: f.name.clone(),
                well_known: f.kind != FolderKind::Custom,
                ..Default::default()
            });
        }
    }
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let id = s.mailbox.add_message(Message { folder: inbox, account, subject: "Letter".into(), date: NOW, ..Default::default() }).unwrap();
    let there = s.mailbox.folder(inbox).unwrap().server.as_ref().map(|f| f.id.clone()).unwrap_or_default();
    let m = s.mailbox.message_mut(id).unwrap();
    if imap {
        m.uid = 5;
        m.synced = Some(RemoteFlags { uid: 5, ..Default::default() });
    } else {
        m.server = Some(ServerMessage { id: "m-1".into(), folder: there, read: Some(false), ..Default::default() });
    }
    (s, account, id)
}

/// How many changes of its mail, categories and reminders the next runs of `account` would take to
/// its server, or make by themselves.
fn mail_going(s: &Session, account: Id) -> usize {
    use crate::cmd::{account::sync_request, calendar_reminders, categories_remote, ews_mail, graph_mail, jmap_mail};
    let here = calendar_reminders::upload(s, account).len()
        + categories_remote::category_upload(s, account).map_or(0, |up| up.changes.len())
        + s.mailbox.due_snoozes(NOW + 1).len()
        + s.mailbox.clone().settle_follow_ups(NOW + 1).raised.len();
    here + match s.mailbox.account(account).unwrap().kind {
        AccountKind::Imap => {
            let r = sync_request(s, account).unwrap();
            r.ops.len() + r.places.len() + r.gmail_moves.len()
        }
        AccountKind::Microsoft => {
            let r = graph_mail::graph_mail_request(s, account).unwrap();
            r.changes.len() + r.messages.len() + r.drafts.len() + r.clear_copies.len() + r.places.len()
        }
        AccountKind::Exchange => {
            let r = ews_mail::ews_mail_request(s, account, false).unwrap();
            r.changes.len() + r.messages.len() + r.drafts.len() + r.clear_copies.len() + r.places.len()
        }
        AccountKind::Jmap => jmap_mail::jmap_mail_request(s, account, false).unwrap().changes.len(),
        _ => 0,
    }
}

/// A way a mailbox file can have a run change the owner's mail or its server: what it writes into a
/// mailbox that is in step.
type Writes = fn(&mut Mailbox, Id, Id);

/// Each of them, and the kinds of account whose runs it is for.
fn ways_to_change() -> Vec<(&'static str, &'static [AccountKind], Writes)> {
    use AccountKind::{Exchange, Imap, Jmap, Microsoft};
    const ALL: &[AccountKind] = &[Imap, Microsoft, Exchange, Jmap];
    const BY_ID: &[AccountKind] = &[Microsoft, Exchange, Jmap];
    const FOLDERS: &[AccountKind] = &[Microsoft, Exchange];
    vec![
        ("read", ALL, |mb, _, id| mb.message_mut(id).unwrap().read = true),
        ("flag", ALL, |mb, _, id| mb.message_mut(id).unwrap().flag = FlagStatus::Flagged),
        ("answered", &[Imap, Jmap], |mb, _, id| mb.message_mut(id).unwrap().answered = true),
        ("categories", &[Microsoft, Exchange], |mb, _, id| mb.message_mut(id).unwrap().categories = vec!["Red".into()]),
        ("importance", &[Microsoft, Exchange], |mb, _, id| mb.message_mut(id).unwrap().importance = mailcraft_model::Importance::High),
        ("moved by where it lies", BY_ID, |mb, a, id| {
            let to = mb.folder_of_kind(a, FolderKind::Deleted).unwrap();
            mb.message_mut(id).unwrap().folder = to;
        }),
        ("moved by a note", &[Imap], |mb, a, id| {
            let (from, to) = (mb.folder_of_kind(a, FolderKind::Inbox).unwrap(), mb.folder_of_kind(a, FolderKind::Deleted).unwrap());
            let from = mb.folder(from).unwrap().remote.clone();
            let m = mb.message_mut(id).unwrap();
            let synced = m.synced.take();
            (m.folder, m.uid) = (to, 0);
            mb.pending.push(Pending::Move { account: a, message: id, from, uid: 5, synced, to });
        }),
        ("deleted", &[Imap], |mb, a, id| {
            let from = mb.folder(mb.message(id).unwrap().folder).unwrap().remote.clone();
            mb.forget_message(id).unwrap();
            mb.pending.push(Pending::Delete { account: a, from, uid: 5, message_id: String::new(), seen: None, original: false });
        }),
        ("deleted by id", BY_ID, |mb, a, id| {
            mb.forget_message(id).unwrap();
            mb.queued.push(Queued::DeleteMessage { account: a, id: "m-1".into(), kept: None });
        }),
        ("copied", FOLDERS, |mb, a, id| {
            let copy = Message { id: 0, server: None, ..mb.message(id).unwrap().clone() };
            let copy = mb.add_message(copy).unwrap();
            mb.queued.push(Queued::CopyMessage { account: a, id: "m-1".into(), to: "f-Inbox".into(), copy, marker: "mc-1".into() });
        }),
        ("folder deleted", FOLDERS, |mb, a, _| mb.queued.push(Queued::DeleteFolder { account: a, id: "f-gone".into(), shown: Default::default() })),
        ("folder made", FOLDERS, |mb, a, _| {
            mb.add_folder(a, None, "Theirs").unwrap();
        }),
        ("folder renamed", FOLDERS, |mb, a, _| {
            let id = mb.add_folder(a, None, "Theirs").unwrap();
            mb.folder_mut(id).unwrap().server = Some(ServerFolder { id: "f-x".into(), name: "Owner's".into(), ..Default::default() });
        }),
        ("draft", FOLDERS, |mb, a, _| {
            let folder = mb.folder_of_kind(a, FolderKind::Drafts).unwrap();
            let server_draft = Some(ServerDraft { marker: "mc-2".into(), pending: true, ..Default::default() });
            mb.add_message(Message { folder, account: a, draft: true, subject: "Theirs".into(), server_draft, ..Default::default() }).unwrap();
        }),
        ("category deleted", &[Microsoft], |mb, a, _| {
            let red = mailcraft_model::Category { name: "Red".into(), color: mailcraft_model::GREY_CATEGORY };
            mb.account_categories.insert(a, Vec::new());
            mb.synced_categories.insert(a, vec![red]);
            mb.server_categories.insert(a, vec!["Red".into()]);
            mb.category_writes.insert(a);
        }),
        ("reminder dismissed", &[Microsoft], |mb, a, _| {
            mb.reminder_actions.push(mailcraft_model::remote_reminders::ReminderAction {
                account: a,
                remote: "e1".into(),
                start: NOW + 60,
                at: NOW,
                ..Default::default()
            });
        }),
        ("reminder that flags", ALL, |mb, a, id| {
            let sent = mb.folder_of_kind(a, FolderKind::Sent).unwrap();
            let there = mb.folder(sent).unwrap().server.as_ref().map(|f| f.id.clone()).unwrap_or_default();
            let m = mb.message_mut(id).unwrap();
            (m.folder, m.to) = (sent, vec![Address::new("", "bo@example.org")]);
            if let Some(server) = m.server.as_mut() {
                server.folder = there;
            }
            m.follow_up = Some(mailcraft_model::FollowUp { at: NOW, if_no_reply: true, ..Default::default() });
        }),
        ("snoozed", &[Imap, Microsoft, Exchange], |mb, a, id| {
            let (from, snoozed) = (mb.message(id).unwrap().folder, mb.add_folder(a, None, "Snoozed").unwrap());
            mb.folder_mut(snoozed).unwrap().awaiting_listing = true;
            mb.account_mut(a).unwrap().snoozed_folder = Some(snoozed);
            let m = mb.message_mut(id).unwrap();
            // (It lies there on the server too: nothing but its return waits.)
            (m.folder, m.uid, m.synced, m.server) = (snoozed, 0, None, None);
            m.snooze = Some(mailcraft_model::Snooze { until: NOW, from, ..Default::default() });
        }),
    ]
}

/// The owner's yes `id` to what it shows now.
pub(crate) fn yes(s: &mut Session, id: &str, mut params: serde_json::Value) -> crate::CmdResult {
    params["seen"] = s.run(id, &json!({"show": true}))?["seen"].clone();
    s.run(id, &params)
}

/// Whatever a mailbox file says of its mail that would change a server's, or the owner's mail by
/// itself, waits until the owner has seen it, for each kind of account; then all of it goes, or
/// none of it ever does.
#[test]
fn every_change_of_a_files_mail_waits_for_the_owner() {
    for (way, kinds, write) in ways_to_change() {
        for kind in kinds {
            let (mut s, account, id) = in_step(*kind);
            assert_eq!((mail_going(&s, account), s.mailbox.count_changes_from_file()), (0, 0), "{way}, {kind:?}: in step at first");
            write(&mut s.mailbox, account, id);
            let all = mail_going(&s, account);
            assert!(all > 0, "{way}, {kind:?}: a run would take it");
            s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
            assert_eq!(mail_going(&s, account), 0, "{way}, {kind:?}: held");
            let listed = s.mailbox.held_from_file();
            assert!(!listed.is_empty(), "{way}, {kind:?}: the owner is shown it");
            // Kept in the file, and over every other way a change is counted.
            let again: Mailbox = serde_json::from_str(&serde_json::to_string(&s.mailbox).unwrap()).unwrap();
            assert!(again.from_file.mail, "{way}, {kind:?}");
            // The owner's no: nothing of it goes, now or later, and nothing waits any more.
            let mut no = Session::at(s.mailbox.clone(), NOW, 0);
            let answer = yes(&mut no, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
            assert_eq!(answer["discarded"].as_u64(), Some(listed.len() as u64), "{way}, {kind:?}");
            assert_eq!((mail_going(&no, account), no.mailbox.held_from_file().len()), (0, 0), "{way}, {kind:?}: discarded");
            assert_eq!(no.mailbox.count_changes_from_file(), 0, "{way}, {kind:?}: nor found anew at the next opening");
            assert!(!no.can_undo(), "{way}, {kind:?}");
            // The owner's yes.
            yes(&mut s, "sync.sendHeldChanges", json!({})).unwrap();
            assert_eq!(mail_going(&s, account), all, "{way}, {kind:?}: sent after the yes");
        }
    }
}

/// What a file says that a run would take for its own word goes as the mailbox is held: that a
/// message waits for its copy, was sent from here or put on a server, and the answers to questions
/// only the owner can be asked. (Each field of a message, an account and a folder is named where that
/// is done, so that a new one doesn't build until it is decided.)
#[test]
fn what_a_file_claims_of_a_server_and_of_the_owner_is_taken_back() {
    use mailcraft_model::{GraphSwitch, sync::Filing};
    let (mut s, account, known) = in_step(AccountKind::Imap);
    let folder = s.mailbox.message(known).unwrap().folder;
    let claims = Message {
        folder,
        account,
        synced: Some(RemoteFlags::default()),
        placed: "mailcraft-sent-x".into(),
        vanished: true,
        returned: 2,
        original_placed: account,
        sent_clear: true,
        sent_moved_from: Some(account),
        server: Some(ServerMessage { filing: Some(Box::new(Filing::default())), ..Default::default() }),
        ..Default::default()
    };
    let id = s.mailbox.add_message(claims.clone()).unwrap();
    // (One whose move waits by a note keeps what the note needs: the note is held and shown.)
    let noted = s.mailbox.add_message(claims).unwrap();
    s.mailbox.pending.push(Pending::Move { account, message: noted, from: "INBOX".into(), uid: 9, synced: None, to: folder });
    let a = s.mailbox.account_mut(account).unwrap();
    a.graph_switch = GraphSwitch::Switching;
    a.keep_categories = Some(mailcraft_model::keywords::KeepCategories { server: "imap.example.org".into(), keep: true });
    a.dav = Some(mailcraft_model::DavServer { send_calendars: Some(true), send_contacts: Some(true), ..Default::default() });
    let before = s.mailbox.message(known).unwrap().clone();
    super::hold(&mut s.mailbox, Default::default());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.synced, m.placed.as_str(), m.vanished, m.returned, m.original_placed), (None, "", false, 0, 0));
    assert_eq!((m.sent_clear, m.sent_moved_from), (false, None));
    assert!(m.server.as_ref().unwrap().filing.is_none());
    let m = s.mailbox.message(noted).unwrap();
    assert!(m.synced.is_some() && !m.placed.is_empty() && !m.sent_clear);
    assert_eq!(*s.mailbox.message(known).unwrap(), before, "what claims nothing stays as it is");
    let a = s.mailbox.account(account).unwrap();
    assert_eq!((a.graph_switch, a.keep_categories.is_some()), (GraphSwitch::NotAsked, false));
    let dav = a.dav.as_ref().unwrap();
    assert_eq!((dav.send_calendars, dav.send_contacts), (None, None));
}

/// A switch to Microsoft Graph waits until the owner has answered for what came with the file: it
/// would leave the held changes behind without a word.
#[test]
fn no_switch_to_graph_while_changes_of_a_file_wait() {
    let (mut s, account, id) = in_step(AccountKind::Imap);
    let sign_in = mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() };
    s.mailbox.account_mut(account).unwrap().oauth = Some(sign_in);
    assert!(s.mailbox.account(account).unwrap().on_imap_with_microsoft());
    s.mailbox.message_mut(id).unwrap().read = true;
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    for answer in ["switch", "switchWithout"] {
        let why = s.run("account.graphSwitch", &json!({"account": account, "answer": answer})).unwrap_err();
        assert!(why.to_string().contains("still wait for you"), "{why}");
        assert_eq!(s.mailbox.account(account).unwrap().graph_switch, mailcraft_model::GraphSwitch::NotAsked);
    }
    yes(&mut s, "sync.sendHeldChanges", json!({})).unwrap();
    let asked = s.run("account.graphSwitch", &json!({"account": account, "answer": "switch"})).unwrap();
    assert_eq!(asked["waiting"], 1, "the change goes first, as ever");
}

/// A rule of a file that says nothing of what its server last had is the server's when it is read,
/// after the owner's word on the changes too; and a to-do said to be kept here alone is no other's.
#[test]
fn a_files_rule_without_a_baseline_and_its_own_to_do_follow_the_server() {
    let (mut s, account) = file();
    s.mailbox.rules = vec![Rule {
        id: 9_100,
        name: "Warnings".into(),
        account,
        enabled: true,
        server: Some(mailcraft_model::ServerRule { id: "owners".into(), sequence: 7, ..Default::default() }),
        ..Default::default()
    }];
    let twin = Task { title: "Pay".into(), local_only: true, origin: Origin { account, ..Default::default() }, ..Default::default() };
    let twin = s.mailbox.add_task(Task { categories: vec!["Theirs".into()], ..twin });
    // (As when a file is read: every id it has is one given out.)
    s.mailbox.repair();
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    yes(&mut s, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
    let theirs = mailcraft_model::remote_rules::RemoteRule {
        id: "owners".into(),
        name: "Warnings".into(),
        sequence: 1,
        enabled: false,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["x".into()])],
        actions: vec![mailcraft_model::Action::MarkRead],
        ..Default::default()
    };
    let download = mailcraft_model::remote_rules::RulesDownload { account, email: "ada@example.org".into(), complete: true, rules: vec![theirs] };
    rules_remote::merge_rules(&mut s.mailbox, &download).unwrap();
    let rule = &s.mailbox.rules[0];
    assert!(!rule.enabled && rule.server.as_ref().unwrap().sequence == 1, "{rule:?}");
    assert_eq!(rules_remote::rule_upload(&s.mailbox, account).unwrap().ops.len(), 0);
    let remote = mailcraft_model::remote_tasks::RemoteTask { id: "t9".into(), list: "L".into(), title: "Pay".into(), ..Default::default() };
    let tasks = mailcraft_model::remote_tasks::TasksDownload { account, email: "ada@example.org".into(), tasks: vec![remote], ..Default::default() };
    tasks_remote::merge_tasks(&mut s.mailbox, &tasks).unwrap();
    assert!(s.mailbox.task(twin).unwrap().origin.id.is_empty(), "the server's is a to-do of its own");
    assert_eq!(tasks_remote::task_upload(&s.mailbox, account).unwrap().ops.len(), 0);
}

/// The owner's yes is to the words that were shown: a meeting, a rule or a message changed since
/// is asked about again.
#[test]
fn a_yes_is_to_what_each_change_said() {
    type Edit = fn(&mut Mailbox);
    let edits: [(&str, Edit); 3] = [
        ("a meeting's text", |mb| {
            let id = mb.event_changes[0].event;
            mb.event_mut(id).unwrap().description = "other words".into();
        }),
        ("a rule", |mb| mb.rules[0].actions = vec![mailcraft_model::Action::Delete]),
        ("the note of an answer", |mb| mb.event_changes[1].comment = "other words".into()),
    ];
    for (what, edit) in edits {
        let (mut s, _) = file();
        s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
        let seen = crate::cmd::from_file::shown_as(&s);
        edit(&mut s.mailbox);
        assert!(s.run("sync.sendHeldChanges", &json!({"seen": seen})).is_err(), "{what}");
    }
    let (mut s, _) = file();
    s.mailbox.junk.blocked.push("bo@example.org".into());
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    let seen = crate::cmd::from_file::rules_shown_as(&s);
    s.mailbox.junk.safe.push("mallory@example.org".into());
    assert!(s.run("sync.useFileRules", &json!({"seen": seen})).is_err());
}

/// What each held change does is said: switching a rule off isn't switching it on, and an answer
/// says which.
#[test]
fn a_held_change_says_what_it_does() {
    use mailcraft_model::{HeldAct, HeldKind, Response};
    let (mut s, account) = file();
    let server = |on| mailcraft_model::ServerRule { id: "r".into(), synced_enabled: on, synced_name: "R".into(), ..Default::default() };
    for (id, on) in [(9_100, true), (9_101, false)] {
        s.mailbox.rules.push(Rule { id, name: "R".into(), account, enabled: !on, server: Some(server(on)), ..Default::default() });
    }
    let answer = &mut s.mailbox.event_changes[1];
    (answer.kind, answer.response, answer.comment) = (EventChangeKind::Respond, Response::Declined, "No.".into());
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    let held = s.mailbox.held_from_file();
    let acts = |kind, id| held.iter().find(|h| h.kind == kind && h.id == id).unwrap();
    assert_eq!(acts(HeldKind::Rule, 9_100).acts, [HeldAct::TurnOff]);
    assert_eq!(acts(HeldKind::Rule, 9_101).acts, [HeldAct::TurnOn]);
    let declined = acts(HeldKind::Event, s.mailbox.event_changes[1].event);
    assert_eq!((declined.acts.as_slice(), declined.note.as_str(), declined.account), (&[HeldAct::Decline][..], "No.", account));
    let cancelled = held.iter().find(|h| h.acts.contains(&HeldAct::Cancel)).unwrap();
    assert!(cancelled.deletes() && cancelled.to[0].email == "bo@example.org");
    // (A rule that begins to act comes before one that stops.)
    let at = |id| held.iter().position(|h| h.kind == HeldKind::Rule && h.id == id).unwrap();
    assert!(at(9_101) < at(9_100));
}

/// What was added since the question was shown isn't in the owner's yes.
#[test]
fn a_yes_is_to_what_was_shown() {
    let (mut s, account, id) = in_step(AccountKind::Microsoft);
    s.mailbox.message_mut(id).unwrap().read = true;
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    let seen = crate::cmd::from_file::shown_as(&s);
    s.mailbox.queued.push(Queued::DeleteMessage { account, id: "m-2".into(), kept: None });
    assert!(s.run("sync.sendHeldChanges", &json!({"seen": seen})).is_err());
    assert_eq!(mail_going(&s, account), 0);
    let seen = crate::cmd::from_file::shown_as(&s);
    s.run("sync.sendHeldChanges", &json!({"seen": seen})).unwrap();
    assert_eq!(mail_going(&s, account), 2);
}

/// The changes to events, contacts, to-dos and rules go unsent when the owner says so: each is as
/// its server has it again, and what no server has stays here.
#[test]
fn discarded_changes_put_back_what_the_servers_have() {
    let (mut s, account) = file();
    assert_eq!(s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere), 9);
    yes(&mut s, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
    assert_eq!(going(&s, account), [0; 4]);
    assert_eq!(s.mailbox.count_changes_from_file(), 0);
    let mb = &s.mailbox;
    let mut events: Vec<&str> = mb.events.values().map(|e| e.title.as_str()).collect();
    events.sort_unstable();
    assert_eq!(events, ["Before", "Deleted", "New"]);
    assert!(mb.contacts.values().any(|c| c.display_name == "Cy"), "a new contact stays on this computer");
    let mut tasks: Vec<&str> = mb.tasks.values().map(|t| t.title.as_str()).collect();
    tasks.sort_unstable();
    assert_eq!(tasks, ["Before", "New to-do"]);
    assert!(mb.rules.iter().all(|r| r.name != "New rule" || !r.enabled), "a rule that was to go to the server does nothing here instead");
}

/// The rules and the Blocked Senders of a file leave arriving mail alone until the owner turns them
/// on, whatever asks for them; Run Rules Now is the owner's own word.
#[test]
fn a_files_rules_leave_arriving_mail_alone() {
    let world = || {
        let (mut s, account, id) = in_step(AccountKind::Imap);
        let to = s.mailbox.folder_of_kind(account, FolderKind::Deleted).unwrap();
        let rule = s.mailbox.alloc_id();
        s.mailbox.rules.push(Rule {
            id: rule,
            name: "Hide".into(),
            account,
            enabled: true,
            conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["Letter".into()])],
            actions: vec![mailcraft_model::Action::MoveTo(to)],
            ..Default::default()
        });
        s.mailbox.message_mut(id).unwrap().from = Address::new("", "bo@example.org");
        s.mailbox.junk.blocked.push("bo@example.org".into());
        (s, id)
    };
    let clock = |s: &Session| s.rule_clock();
    let (mut s, id) = world();
    assert!(s.mailbox.sorts_mail());
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    assert!(s.mailbox.from_file.rules_off);
    assert!(s.mailbox.run_rules_due(id, &clock(&s)).is_empty());
    assert!(!s.mailbox.sort_junk(id));
    // (A yes to what waits for the servers is none to them.)
    s.mailbox.send_changes_from_file();
    assert!(s.mailbox.from_file.rules_off);
    yes(&mut s, "sync.useFileRules", json!({})).unwrap();
    assert!(!s.mailbox.from_file.rules_off && !s.can_undo());
    assert!(s.run("sync.useFileRules", &json!({})).is_err(), "they are on");
    for id in ["sync.sendHeldChanges", "sync.useFileRules"] {
        assert_eq!(crate::agent::access(id), Some(crate::agent::Access::Never), "{id}");
    }
}

/// Send Again on a message with a Send time yet to come lets it go then, and says so.
#[test]
fn send_again_says_when_a_message_sent_later_goes() {
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    for (send_at, said) in [(Some(NOW + 600), json!(NOW + 600)), (Some(NOW - 600), serde_json::Value::Null), (None, serde_json::Value::Null)] {
        let id = s.mailbox.add_message(Message { folder, account, held: "held".into(), send_at, ..Default::default() }).unwrap();
        assert_eq!(s.run("mail.sendAgain", &json!({"id": id})).unwrap()["sendAt"], said);
        assert_eq!(s.mailbox.message(id).unwrap().send_at, send_at);
    }
}

/// An Outbox follows no folder of a server: what a file says so of is not downloaded into, and
/// what lies there from a server isn't sent.
#[test]
fn an_outbox_is_never_a_servers_folder() {
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let queued = |uid| Message { folder: outbox, account, uid, subject: format!("uid {uid}"), ..Default::default() };
    for uid in [0, 9] {
        s.mailbox.add_message(queued(uid)).unwrap();
    }
    let f = s.mailbox.folder_mut(outbox).unwrap();
    (f.remote, f.uid_validity) = ("INBOX".into(), 7);
    // As it is run without being read from a file: neither asked for, nor sent, nor taken in.
    let request = crate::cmd::account::sync_request(&s, account).unwrap();
    assert!(request.folders.iter().all(|f| f.id != outbox));
    assert_eq!(request.outbox.iter().map(|m| m.subject.as_str()).collect::<Vec<_>>(), ["uid 0"]);
    let delta = FolderDelta { id: Some(outbox), remote: "INBOX".into(), uid_validity: 7, ..Default::default() };
    let arrived = Message { uid: 10, subject: "Owner's".into(), ..Default::default() };
    let result = mailcraft_model::sync::SyncResult { account, folders: vec![FolderDelta { new: vec![arrived], ..delta }], ..Default::default() };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    assert_eq!(s.mailbox.messages_in(outbox).count(), 2, "nothing came into it");
    // Read from a file: it is the queue it is, and what a server had put there is held, not lost.
    s.mailbox.repair();
    let f = s.mailbox.folder(outbox).unwrap();
    assert_eq!((f.remote.as_str(), f.uid_validity), ("", 0));
    let held: Vec<(String, bool)> = s.mailbox.messages_in(outbox).map(|m| (m.subject.clone(), !m.held.is_empty())).collect();
    assert!(held.contains(&("uid 9".into(), true)) && held.contains(&("uid 0".into(), false)), "{held:?}");
}

/// A mailbox file of a Microsoft account with changes of every kind waiting for its server.
fn file() -> (Session, Id) {
    let mut mb = Mailbox::with_local_account("", "");
    let microsoft = mailcraft_model::OAuth { directory: mailcraft_model::Directory::Organisation, ..Default::default() };
    let account =
        mb.add_account(Account { email: "ada@example.org".into(), kind: AccountKind::Microsoft, oauth: Some(microsoft), ..Default::default() });
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    mb.folder_mut(inbox).unwrap().server = Some(mailcraft_model::ServerFolder { id: "in".into(), name: "Inbox".into(), ..Default::default() });
    let origin = |id: &str| Origin { account, id: id.into(), ..Default::default() };
    let calendar = mb.alloc_id();
    mb.calendars.push(Calendar { id: calendar, name: "Calendar".into(), visible: true, origin: origin(""), ..Default::default() });
    let invited = vec![Attendee { address: Address::new("Bo", "bo@example.org"), ..Default::default() }];
    let at = |hour| mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 10, 1).unwrap(), hour, 0, 0).unwrap();
    let mut event = |title: &str, id: &str| {
        let e =
            Event { calendar, title: title.into(), start: at(10), end: at(11), attendees: invited.clone(), origin: origin(id), ..Default::default() };
        let id = mb.add_event(e).unwrap();
        mb.event(id).unwrap().clone()
    };
    let (new, changed, deleted) = (event("New", ""), event("Changed", "e2"), event("Deleted", "e3"));
    let note = |kind, e: &Event, base: Option<Event>| EventChange {
        account,
        kind,
        event: e.id,
        remote: e.origin.id.clone(),
        base: base.map(Box::new),
        send: true,
        token: "t".into(),
        ..Default::default()
    };
    let before = Event { title: "Before".into(), ..changed.clone() };
    mb.event_changes.push(note(EventChangeKind::Create, &new, None));
    mb.event_changes.push(note(EventChangeKind::Update, &changed, Some(before)));
    mb.event_changes.push(note(EventChangeKind::Delete, &deleted, Some(deleted.clone())));
    mb.remove_event(deleted.id).unwrap();
    let folder = mb.alloc_id();
    mb.contact_folders.push(ContactFolder { id: folder, ..ContactFolder::main(account) });
    let contact = mb.add_contact(Contact { display_name: "Cy".into(), folder, origin: origin(""), ..Default::default() });
    mb.contact_changes.push(ContactChange { account, kind: ContactChangeKind::Create, contact, folder, ..Default::default() });
    mb.add_task(Task { title: "New to-do".into(), origin: origin(""), ..Default::default() });
    let mut task = Task { title: "Changed to-do".into(), origin: origin("t2"), list: "L".into(), ..Default::default() };
    task.synced = Some(mailcraft_model::TaskFields { title: "Before".into(), ..task.fields() });
    mb.add_task(task);
    mb.task_gone.push(TaskGone { account, id: "t3".into(), list: "L".into(), ..Default::default() });
    let id = mb.alloc_id();
    let condition = mailcraft_model::Condition::SubjectContains(vec!["x".into()]);
    mb.rules.push(Rule {
        id,
        name: "New rule".into(),
        account,
        enabled: true,
        keep: Keep::Server,
        conditions: vec![condition],
        actions: vec![mailcraft_model::Action::MarkRead],
        ..Default::default()
    });
    mb.rule_gone.push(RuleGone { account, id: "r2".into(), ..Default::default() });
    (Session::at(mb, NOW, 0), account)
}

/// How many changes each thing that hands them to a host would hand over now: events, contacts,
/// to-dos and rules.
fn going(s: &Session, account: Id) -> [usize; 4] {
    let events = remote::event_upload(s, account).unwrap().ops.len();
    assert_eq!(remote::events_waiting(s, account).due, events);
    let contacts = contacts_remote::contact_upload(s, account).unwrap().ops.len();
    assert_eq!(contacts_remote::contacts_due(&s.mailbox, account, NOW), contacts > 0);
    let tasks = tasks_remote::task_upload(&s.mailbox, account).unwrap().ops.len();
    let rules = rules_remote::rule_upload(&s.mailbox, account).unwrap().ops.len();
    [events, contacts, tasks, rules]
}

#[test]
fn every_change_of_a_file_waits_for_the_owner_and_then_goes() {
    let (mut s, account) = file();
    let all = going(&s, account);
    assert_eq!(all, [3, 1, 3, 2]);
    let invites = |s: &Session| remote::event_upload(s, account).unwrap().ops.iter().any(|op| op.send && op.mails_others());
    assert!(invites(&s), "the file's new meeting would write to the people invited");
    assert_eq!(s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere), 9);
    assert_eq!(going(&s, account), [0; 4]);
    // Signing in anew, or trying again, is no yes to them.
    remote::retry_event_changes(&mut s, account);
    contacts_remote::retry_contact_changes(&mut s, account);
    assert_eq!(going(&s, account), [0; 4]);
    // The owner's own changes go meanwhile.
    s.mailbox.add_task(Task { title: "Mine".into(), origin: Origin { account, ..Default::default() }, ..Default::default() });
    assert_eq!(going(&s, account), [0, 0, 1, 0]);
    let answer = yes(&mut s, "sync.sendHeldChanges", json!({})).unwrap();
    assert_eq!(answer["sent"], 9);
    assert_eq!(going(&s, account), [3, 1, 4, 2]);
    yes(&mut s, "sync.useFileRules", json!({})).unwrap();
    assert!(s.run("sync.sendHeldChanges", &json!({})).is_err(), "nothing waits any more");
}

/// A rule deleted while the server was making it is told of once a read shows it: that deletion,
/// which gets its id only then, is held as well.
#[test]
fn a_deletion_that_finds_its_rule_later_is_held() {
    let (mut s, account) = file();
    let mut made = s.mailbox.rules.pop().unwrap();
    made.unanswered = true;
    s.mailbox.rule_gone = vec![RuleGone { account, made: Some(Box::new(made)), ..Default::default() }];
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    let theirs = mailcraft_model::remote_rules::RemoteRule {
        id: "owners".into(),
        name: "New rule".into(),
        sequence: 1,
        enabled: true,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["x".into()])],
        actions: vec![mailcraft_model::Action::MarkRead],
        ..Default::default()
    };
    let download = mailcraft_model::remote_rules::RulesDownload { account, email: "ada@example.org".into(), complete: true, rules: vec![theirs] };
    rules_remote::merge_rules(&mut s.mailbox, &download).unwrap();
    assert_eq!(s.mailbox.rule_gone[0].id, "owners", "it is found");
    assert_eq!(rules_remote::rule_upload(&s.mailbox, account).unwrap().ops.len(), 0, "and not deleted");
    s.mailbox.send_changes_from_file();
    assert_eq!(rules_remote::rule_upload(&s.mailbox, account).unwrap().ops.len(), 1);
}

#[test]
fn an_agent_never_gives_the_owners_yes() {
    assert_eq!(crate::agent::access("sync.sendHeldChanges"), Some(crate::agent::Access::Never));
}

/// Nor for one thing of it at a time: the owner is asked each time, whatever was allowed in advance.
#[test]
fn an_agent_allowed_to_send_still_asks_for_what_came_with_a_file() {
    use crate::agent::{Class, Verdict, check};
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let to = vec![Address::new("", "bo@example.org")];
    let mut add = |draft: bool, held: &str| {
        let m = Message { folder, account, subject: "Mine".into(), to: to.clone(), draft, ..Default::default() };
        let id = s.mailbox.add_message(m).unwrap();
        s.mailbox.message_mut(id).unwrap().set_held(held.to_string(), false);
        id
    };
    let (refused, came, waited) = (add(false, "refused"), add(false, super::CAME_WITH_FILE), add(false, super::WAITED));
    let (draft, held_draft) = (add(true, ""), add(true, super::DRAFT_CAME_WITH_FILE));
    let asks = |s: &Session, id: &str, params: serde_json::Value| match check(s, id, &params, &Class::ALL) {
        Verdict::Run => false,
        Verdict::Ask(..) => true,
        Verdict::Refuse(why) => panic!("{id} {params}: {why}"),
    };
    for (id, asked) in [(refused, false), (came, true), (waited, true)] {
        assert_eq!(asks(&s, "mail.sendAgain", json!({"id": id})), asked, "{id}");
    }
    for (id, asked) in [(draft, false), (held_draft, true)] {
        s.run("mail.editDraft", &json!({"id": id})).unwrap();
        assert_eq!(s.compose.as_ref().unwrap().draft, Some(id));
        for command in ["compose.send", "compose.sendLater"] {
            assert_eq!(asks(&s, command, json!({"at": "2026-12-01T10:00"})), asked, "{command} {id}");
        }
    }
    for off in [false, true] {
        s.mailbox.from_file.rules_off = off;
        assert_eq!(asks(&s, "rules.run", json!({"folder": folder})), off, "rules off: {off}");
    }
}

/// A change that came with a file and no longer fits the mailbox is neither sent nor given up before
/// the owner has answered, and given up after.
#[test]
fn a_held_change_is_settled_once_it_is_let_go() {
    let (mut s, account) = file();
    let gone = EventChange { account, kind: EventChangeKind::Update, event: 9_999, remote: "gone".into(), ..Default::default() };
    s.mailbox.event_changes.push(gone);
    s.mailbox.hold_changes_from_file(false, mailcraft_model::CameFrom::Elsewhere);
    let n = s.mailbox.event_changes.len();
    assert!(remote::settle_changes(&mut s).is_empty());
    assert_eq!((s.mailbox.event_changes.len(), remote::events_waiting(&s, account).total), (n, 0));
    s.mailbox.send_changes_from_file();
    assert!(!remote::settle_changes(&mut s).is_empty());
    assert!(s.mailbox.event_changes.len() < n && s.mailbox.event_changes.iter().all(|c| c.remote != "gone"));
}

/// Every place in the engine that makes something for a host to send, so that a new one is looked
/// at here: what it takes from the mailbox must leave out what is held ([`mailcraft_model::FromFile`],
/// and `Message::held` for mail). Add it to `going` above, or to the tests of the calendar server's and
/// contacts server's changes (`changes_that_came_with_a_mailbox_file_wait_for_the_owner`), and for
/// mail to `unconfirmed_outbox_tests::next_run_sends`; then to this list.
#[test]
fn every_place_that_hands_changes_to_a_host_is_known_here() {
    const MADE: [&str; 11] = [
        "SendUp {",
        "outbox.push(",
        "EventOp {",
        "DavCreate {",
        "DavUpdate {",
        "DavDelete {",
        "ContactOp {",
        "DavWrite {",
        "TaskOp {",
        "RuleOp {",
        "outbox.extend(",
    ];
    // What tells a server of changes to mail, or changes mail by itself: all of it behind
    // `FromFile::mail`, with a row in `ways_to_change`. By the files that name it alone.
    const OF_MAIL: [&str; 9] =
        ["RemoteOp::", "ImapPlace {", "GmailMove {", "FolderChange::", "MessageChange::", "JmapChange::", "DraftUp {", "PlaceUp::", "due_snoozes("];
    let of_mail = [
        // (Names what "Return the mail that is due" would bring back, for its question; gives a host nothing.)
        "agent/others.rs",
        "cmd/account.rs",
        "cmd/device_limits.rs",
        "cmd/ews_mail.rs",
        "cmd/ews_up.rs",
        "cmd/graph_drafts.rs",
        "cmd/graph_mail.rs",
        "cmd/graph_place.rs",
        "cmd/graph_send.rs",
        "cmd/graph_up.rs",
        "cmd/jmap_mail.rs",
        "cmd/jmap_up.rs",
        "cmd/snooze.rs",
    ];
    let known = [
        ("cmd/account.rs", "outbox.push(", 1),
        ("cmd/contacts_remote.rs", "ContactOp {", 1),
        ("cmd/dav_answers.rs", "DavUpdate {", 1),
        ("cmd/dav_contacts_up.rs", "ContactOp {", 1),
        ("cmd/dav_contacts_up.rs", "DavWrite {", 1),
        ("cmd/dav_sync.rs", "DavCreate {", 1),
        ("cmd/dav_sync.rs", "DavDelete {", 1),
        ("cmd/dav_sync.rs", "DavUpdate {", 1),
        ("cmd/graph_send.rs", "SendUp {", 6),
        ("cmd/remote.rs", "EventOp {", 1),
        ("cmd/rules_remote.rs", "RuleOp {", 3),
        ("cmd/tasks_remote.rs", "TaskOp {", 3),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut found, mut dirs, mut mail) = (Vec::new(), vec![src.clone()], Vec::new());
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                dirs.push(path);
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let file = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                if OF_MAIL.iter().any(|made| text.contains(made)) {
                    mail.push(file.clone());
                }
                for made in MADE {
                    let n = text.lines().filter(|l| l.contains(made) && !l.contains("->")).count();
                    if n > 0 {
                        found.push((file.clone(), made, n));
                    }
                }
            }
        }
    }
    mail.sort();
    assert_eq!(mail, of_mail);
    found.sort();
    assert_eq!(found, known.map(|(file, made, n)| (file.to_string(), made, n)));
}

/// Neither yes is taken without the word for what it was given to, and the refusal says how to get it.
#[test]
fn a_yes_says_what_it_saw() {
    let (mut s, _) = file();
    s.mailbox.junk.blocked.push("bo@example.org".into());
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    for (id, params) in [
        ("sync.sendHeldChanges", json!({})),
        ("sync.sendHeldChanges", json!({"all": true})),
        ("sync.sendHeldChanges", json!({"discard": true})),
        ("sync.useFileRules", json!({})),
    ] {
        let before = s.mailbox.clone();
        let refused = s.run(id, &params).unwrap_err().to_string();
        assert!(refused.contains("\"show\": true"), "{refused}");
        assert!(s.run(id, &json!({"show": true})).unwrap()["seen"].is_string());
        assert!(s.mailbox == before, "{id} {params}");
        yes(&mut Session::new(before), id, params).unwrap();
    }
    // Letting everything that waits go turns no rules on.
    yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
    assert!(s.mailbox.from_file.rules_off && s.mailbox.held_count() == 0);
}

/// A message held for having come with a file is that still when it is opened, saved, closed, opened again
/// or written again: an agent allowed to send is asked about, and the owner sends it once.
#[test]
fn a_held_message_written_again_is_held_still() {
    use crate::agent::{Class, Verdict, check};
    for (draft, saves) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut s, account, _) = in_step(AccountKind::Imap);
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let m = Message {
            folder,
            account,
            draft,
            subject: "Mine".into(),
            from: Address::new("", "ada@example.org"),
            to: vec![Address::new("", "bo@example.org")],
            ..Default::default()
        };
        let id = s.mailbox.add_message(m).unwrap();
        let why = if draft { super::DRAFT_WAITED } else { super::WAITED };
        s.mailbox.message_mut(id).unwrap().set_held(why.to_string(), false);
        let open = if draft { "mail.editDraft" } else { "mail.resend" };
        if !draft {
            s.agent = Some(Class::ALL.to_vec());
            let refused = s.run(open, &json!({"id": id})).unwrap_err().to_string();
            assert!(refused.contains("only the owner") && s.compose.is_none() && super::held_mail(&s.mailbox) == [id], "{refused}");
            s.agent = None;
        }
        s.run(open, &json!({"id": id})).unwrap();
        let asked = |s: &mut Session, what: &str| {
            let verdict = check(s, "compose.send", &json!({}), &Class::ALL);
            assert!(
                matches!(&verdict, Verdict::Ask(_, said) if said.contains("this message came with the mailbox file")),
                "{draft} {what}: {verdict:?}"
            );
            // (Whatever a gate before it let through, nothing of it goes where commands run.)
            s.agent = Some(Class::ALL.to_vec());
            assert!(s.run("compose.send", &json!({})).unwrap_err().to_string().contains("only the owner"), "{draft} {what}");
            s.agent = None;
        };
        asked(&mut s, "opened");
        if saves {
            s.run("compose.set", &json!({"body": "Longer"})).unwrap();
            s.run("compose.saveDraft", &json!({})).unwrap();
            asked(&mut s, "saved");
            let saved = s.compose.as_ref().unwrap().draft.unwrap();
            assert!(super::held_mail(&s.mailbox).is_empty(), "a draft in Drafts waits for nothing");
            s.run("compose.close", &json!({})).unwrap();
            s.run("mail.editDraft", &json!({"id": saved})).unwrap();
            asked(&mut s, "opened again");
        }
        s.run("compose.send", &json!({})).unwrap();
        let out: Vec<_> = s.mailbox.messages.values().filter(|m| m.subject == "Mine").map(|m| (m.folder, m.held.clone())).collect();
        assert_eq!(out, [(folder, String::new())], "{draft} {saves}: once, by the owner");
        assert!(!s.can_undo() && !s.can_redo(), "{draft} {saves}");
    }
}

/// Send Again undone holds the message again, and nobody's Redo sends it: there is none.
#[test]
fn no_redo_sends_a_message_that_came_with_a_file() {
    for (why, steps) in [(super::WAITED, false), ("refused", true)] {
        let (mut s, account, _) = in_step(AccountKind::Imap);
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let id = s.mailbox.add_message(Message { folder, account, subject: "Mine".into(), ..Default::default() }).unwrap();
        s.mailbox.message_mut(id).unwrap().set_held(why.to_string(), false);
        s.run("mail.sendAgain", &json!({"id": id})).unwrap();
        assert_eq!((s.mailbox.message(id).unwrap().held.as_str(), s.can_undo()), ("", steps), "{why}");
    }
}

/// A file's rules switched off and on again are still the file's; once none is left, the owner's own run.
#[test]
fn switching_a_files_rules_off_and_on_turns_none_of_them_on() {
    let (mut s, account) = file();
    s.mailbox.rules.clear();
    let rule = mailcraft_model::Rule { id: s.mailbox.alloc_id(), name: "Tidy".into(), account, enabled: true, ..Default::default() };
    let id = rule.id;
    s.mailbox.rules.push(rule);
    s.mailbox.hold_changes_from_file(true, mailcraft_model::CameFrom::Elsewhere);
    for enabled in [false, true] {
        s.run("rules.enable", &json!({"id": id, "enabled": enabled})).unwrap();
        s.mailbox_changed();
        assert!(s.mailbox.rules[0].enabled == enabled && s.mailbox.from_file.rules_off, "{enabled}");
    }
    s.run("rules.remove", &json!({"id": id})).unwrap();
    s.mailbox_changed();
    assert!(!s.mailbox.from_file.rules_off);
}

/// A file whose only rule is switched off brings a rule all the same: switched on, it sorts nobody's mail
/// before the owner has said so.
#[test]
fn a_files_rule_that_is_switched_off_is_a_files_rule_too() {
    let (mut s, account) = file();
    s.mailbox.rules.clear();
    let rule = mailcraft_model::Rule { id: s.mailbox.alloc_id(), name: "Tidy".into(), account, enabled: false, ..Default::default() };
    let id = rule.id;
    s.mailbox.rules.push(rule);
    super::hold(&mut s.mailbox, Default::default());
    assert!(s.mailbox.from_file.rules_off);
    s.run("rules.enable", &json!({"id": id, "enabled": true})).unwrap();
    s.mailbox_changed();
    assert!(s.mailbox.from_file.rules_off);
}

/// A folder a file says waits for its server's listing is made there once that doesn't have it: held and
/// shown as any other, and nothing of it goes before the yes.
#[test]
fn a_folder_that_waits_for_its_listing_is_held_too() {
    let (mut s, account, _) = in_step(AccountKind::Microsoft);
    let id = s.mailbox.add_folder(account, None, "Planted").unwrap();
    s.mailbox.folder_mut(id).unwrap().awaiting_listing = true;
    super::hold(&mut s.mailbox, Default::default());
    assert!(s.mailbox.held_from_file().iter().any(|c| c.name == "Planted"));
    s.mailbox.folder_mut(id).unwrap().awaiting_listing = false;
    assert_eq!(mail_going(&s, account), 0);
}

/// An answer in the file that would send its to-dos to an account later on is asked again.
#[test]
fn a_files_answer_about_its_to_dos_is_asked_again() {
    use mailcraft_model::LocalTasks;
    let (mut s, account, _) = in_step(AccountKind::Imap);
    for (place, want) in [(None, LocalTasks::Unasked), (Some(account), LocalTasks::SendTo(account))] {
        (s.mailbox.local_tasks, s.mailbox.task_place) = (LocalTasks::SendTo(account), place);
        super::hold(&mut s.mailbox, Default::default());
        assert_eq!(s.mailbox.local_tasks, want);
    }
}

/// That a message waits for the owner is kept as it is saved, opened again as the owner's own or as anybody's,
/// and is known of a file that only has the words for it.
#[test]
fn that_a_message_waits_for_the_owner_outlives_the_file() {
    use mailcraft_model::CameFrom;
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let id = s.mailbox.add_message(Message { folder, account, sending: true, subject: "Mine".into(), ..Default::default() }).unwrap();
    super::hold(&mut s.mailbox, Default::default());
    let again = |mb: &mailcraft_model::Mailbox| -> mailcraft_model::Mailbox { serde_json::from_value(serde_json::to_value(mb).unwrap()).unwrap() };
    let mut mb = again(&s.mailbox);
    for (why, newly) in [(CameFrom::Elsewhere, 0), (CameFrom::Earlier, 0), (CameFrom::Update, 0)] {
        let m = mb.message(id).unwrap();
        assert!(m.waits_for_yes() == Some(CameFrom::Elsewhere) && super::super::graph_send::may_have_gone(m), "{why:?}");
        assert_eq!(super::hold(&mut mb, super::Known { rules: true, answers: true, why }).mail, newly, "{why:?}");
        mb = again(&mb);
    }
    // What takes a hold off by itself leaves it on.
    let m = mb.message_mut(id).unwrap();
    m.clear_held();
    assert!(m.on_hold() && !m.held.is_empty());
    // As this was saved before there was a note of its own.
    (m.held_from, m.held) = (None, super::WAITED.to_string());
    m.clear_held();
    assert!(m.waits_for_yes() == Some(CameFrom::Earlier) && super::held_mail(&mb) == [id]);
}

/// What was held before an update for a reason of its own stays so, and isn't asked about; in an earlier copy
/// the reason is still said.
#[test]
fn why_the_owners_own_message_was_held_is_kept() {
    use mailcraft_model::CameFrom;
    for (why, asked) in [(CameFrom::Update, 0), (CameFrom::Earlier, 1)] {
        let (mut s, account, _) = in_step(AccountKind::Imap);
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let id = s.mailbox.add_message(Message { folder, account, held: "It wasn't sent: refused".into(), ..Default::default() }).unwrap();
        super::hold(&mut s.mailbox, super::Known { rules: true, answers: true, why });
        assert_eq!((super::held_mail(&s.mailbox).len(), super::stays(&s).len()), (asked, asked), "{why:?}");
        assert_eq!(s.mailbox.message(id).unwrap().held, "It wasn't sent: refused");
    }
}
