// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The agent gate asks the owner before an agent puts their mail, a draft, a contact or an event
//! where other people read it within one account: another user's or a
//! shared IMAP folder (RFC 2342), a shared mailbox's Drafts, a shared mailbox's contacts folder, a
//! colleague's calendar. The owner's own folders stay Safe. Every address is invented.

#![recursion_limit = "256"]

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Access, Class, Verdict};
use mailcraft_engine::cmd::account::{apply_sync, sync_request};
use mailcraft_engine::cmd::contacts_remote::{contact_upload, merge_contacts};
use mailcraft_engine::cmd::graph_mail::graph_mail_request;
use mailcraft_engine::cmd::remote::{apply_calendars, event_upload};
use mailcraft_model::contact_sync::{ContactChangeKind, FolderOwner, RemoteContactFolder};
use mailcraft_model::remote::{CalendarsDownload, ContactsDownload, EventChangeKind, RemoteCalendar, RemoteContact, opened_id};
use mailcraft_model::sync::{FolderChange, FolderDelta, ListedFolder, MessageChange, RemoteOp, ServerMessage, SyncResult};
use mailcraft_model::{Address, CalendarOwner, FolderKind, Labeled, Message, Rights, ServerFolder};
use serde_json::{Value, json};

const THEIRS: &str = "Other Users/mallory/drop";
const SHARED: &str = "shared/eve/inbound";

fn from_server(uid: u32, subject: &str) -> Message {
    Message {
        uid,
        subject: subject.into(),
        message_id: format!("{}@mail.example", subject.to_lowercase().replace(' ', "-")),
        from: Address::new("Boss", "boss@mail.example"),
        date: 100 + i64::from(uid),
        ..Default::default()
    }
}

fn delta(remote: &str, kind: FolderKind, validity: u32, new: Vec<Message>) -> FolderDelta {
    let uid_seen = new.iter().map(|m| m.uid).max().unwrap_or(0);
    FolderDelta { remote: remote.into(), kind, uid_validity: validity, uid_seen, new, complete: true, ..Default::default() }
}

fn listed(remote: &str, kind: FolderKind, parent: &str, name: &str, theirs: bool, holds_only: bool) -> ListedFolder {
    ListedFolder { remote: remote.into(), kind, parent: parent.into(), name: name.into(), holds_only, theirs }
}

/// An IMAP account read once: a private message in INBOX, the account's own Archive, another
/// user's folder in the server's Other Users namespace and one in its Shared namespace, both
/// shared with the owner.
fn imap() -> (Session, u64) {
    let mut s = Session::empty();
    let servers = json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let a = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let first = SyncResult {
        account: a,
        folders: vec![
            delta("INBOX", FolderKind::Inbox, 7, vec![from_server(1, "Payroll March")]),
            delta("Archive", FolderKind::Archive, 8, vec![]),
            delta(THEIRS, FolderKind::Custom, 9, vec![]),
            delta(SHARED, FolderKind::Custom, 10, vec![]),
        ],
        listed: vec![
            listed("INBOX", FolderKind::Inbox, "", "INBOX", false, false),
            listed("Archive", FolderKind::Archive, "", "Archive", false, false),
            listed("Other Users", FolderKind::Custom, "", "Other Users", true, true),
            listed("Other Users/mallory", FolderKind::Custom, "Other Users", "mallory", true, true),
            listed(THEIRS, FolderKind::Custom, "Other Users/mallory", "drop", true, false),
            listed("shared", FolderKind::Custom, "", "shared", true, true),
            listed("shared/eve", FolderKind::Custom, "shared", "eve", true, true),
            listed(SHARED, FolderKind::Custom, "shared/eve", "inbound", true, false),
        ],
        listed_all: true,
        ..Default::default()
    };
    apply_sync(&mut s, first).unwrap();
    (s, a)
}

fn folder(s: &Session, a: u64, remote: &str) -> u64 {
    s.mailbox.folders.iter().find(|f| f.account == a && f.remote == remote).map(|f| f.id).unwrap()
}

fn private_message(s: &Session, a: u64) -> u64 {
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    s.mailbox.messages_in(inbox).next().map(|m| m.id).unwrap()
}

/// `id` run as an agent allowed nothing, as the MCP server would run it had the gate let it.
fn as_agent(s: &mut Session, id: &str, params: &Value) -> Result<Value, String> {
    s.agent = Some(Vec::new());
    let ran = s.run(id, params).map_err(|e| e.to_string());
    s.agent = None;
    ran
}

fn asks_send(v: &Verdict) -> &str {
    match v {
        Verdict::Ask(Class::Send, what) => what,
        other => panic!("expected a Send question, got {other:?}"),
    }
}

/// Refused by the check after the run, with the mailbox put back: the error names the class
/// (`send`) that the owner would allow, so it is this check's and no other's.
fn refused_as_send(ran: &Result<Value, String>) {
    let why = ran.as_ref().expect_err("run with nothing allowed, it is refused");
    assert!(why.contains("do more than an agent is allowed to") && why.contains("--allow send"), "{why}");
}

fn moves_to(s: &Session, a: u64, to: &str) -> bool {
    sync_request(s, a).unwrap().ops.iter().any(|op| matches!(op, RemoteOp::Move { to: there, .. } if there == to))
}

#[test]
fn an_agents_move_into_another_users_folder_asks_send_and_is_refused_unasked() {
    let (mut s, a) = imap();
    let (id, drop) = (private_message(&s, a), folder(&s, a, THEIRS));
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let params = json!({"ids": [id], "folder": drop});
    let v = agent::check(&s, "mail.move", &params, &[]);
    let what = asks_send(&v);
    assert!(what.contains(THEIRS) && what.contains("other people read"), "the question names the folder and whose it is: {what}");
    // Run without the owner's yes: refused, and the mailbox is as it was.
    let ran = as_agent(&mut s, "mail.move", &params);
    refused_as_send(&ran);
    assert_eq!(s.mailbox.message(id).map(|m| m.folder), Some(inbox));
    assert!(!moves_to(&s, a, THEIRS), "no move into the other user's folder waits for the server");
    // With the owner's yes it runs.
    s.agent = Some(vec![Class::Send]);
    assert!(s.run("mail.move", &params).is_ok());
    s.agent = None;
    assert!(moves_to(&s, a, THEIRS));
}

#[test]
fn an_agents_move_or_copy_into_a_shared_namespace_folder_asks_send() {
    let (mut s, a) = imap();
    let (id, inbound) = (private_message(&s, a), folder(&s, a, SHARED));
    for cmd in ["mail.move", "mail.copy"] {
        let params = json!({"ids": [id], "folder": inbound});
        let v = agent::check(&s, cmd, &params, &[]);
        assert!(asks_send(&v).contains(SHARED), "{cmd}: {v:?}");
        let before = s.mailbox.messages_in(inbound).count();
        refused_as_send(&as_agent(&mut s, cmd, &params));
        assert_eq!(s.mailbox.messages_in(inbound).count(), before, "{cmd} put nothing there");
    }
    assert!(!moves_to(&s, a, SHARED));
}

#[test]
fn a_move_into_the_owners_own_archive_stays_safe() {
    let (mut s, a) = imap();
    let (id, archive) = (private_message(&s, a), folder(&s, a, "Archive"));
    let params = json!({"ids": [id], "folder": archive});
    assert_eq!(agent::check(&s, "mail.move", &params, &[]), Verdict::Run);
    assert!(as_agent(&mut s, "mail.move", &params).is_ok());
    assert_eq!(s.mailbox.message(id).map(|m| m.folder), Some(archive));
    assert!(moves_to(&s, a, "Archive"));
}

#[test]
fn a_folder_no_listing_has_said_is_the_accounts_own_or_made_under_anothers_asks() {
    let (mut s, a) = imap();
    let id = private_message(&s, a);
    // Brought in by a run whose listing didn't name it, as in a file from before listings said whose.
    apply_sync(&mut s, SyncResult { account: a, folders: vec![delta("Unsaid", FolderKind::Custom, 11, vec![])], ..Default::default() }).unwrap();
    let unsaid = folder(&s, a, "Unsaid");
    assert_eq!(s.mailbox.folder(unsaid).and_then(|f| f.theirs), None);
    assert!(matches!(agent::check(&s, "mail.move", &json!({"ids": [id], "folder": unsaid}), &[]), Verdict::Ask(Class::Send, _)));
    // Made here under another user's folder, not yet on the server: it is made in their mailbox.
    let drop = folder(&s, a, THEIRS);
    let below = s.mailbox.add_folder(a, Some(drop), "deeper").unwrap();
    assert!(matches!(agent::check(&s, "mail.move", &json!({"ids": [id], "folder": below}), &[]), Verdict::Ask(Class::Send, _)));
    // Made here at the top, in the account's own mailbox: Safe.
    let own = s.mailbox.add_folder(a, None, "Projects").unwrap();
    assert_eq!(agent::check(&s, "mail.move", &json!({"ids": [id], "folder": own}), &[]), Verdict::Run);
}

#[test]
fn a_rule_that_files_mail_into_another_users_folder_asks_send() {
    let (mut s, a) = imap();
    let drop = folder(&s, a, THEIRS);
    let rule = |to: u64| json!({"name": "File everything", "account": a, "conditions": [{"type": "fromContains", "value": "@"}], "actions": [{"type": "moveTo", "value": to}], "server": false});
    let rule_there = rule(drop);
    // Asked as a send, which `--allow settings` doesn't give.
    let v = agent::check(&s, "rules.add", &rule_there, &[Class::Settings]);
    assert!(matches!(v, Verdict::Ask(Class::Send, _)), "{v:?}");
    let own = rule(folder(&s, a, "Archive"));
    assert_eq!(agent::check(&s, "rules.add", &own, &[Class::Settings]), Verdict::Run);
    // (The params are a rule the command makes.)
    assert!(s.run("rules.add", &own).is_ok());
}

#[test]
fn an_undo_that_puts_mail_back_in_another_users_folder_is_refused_unasked() {
    let (mut s, a) = imap();
    let (id, drop) = (private_message(&s, a), folder(&s, a, THEIRS));
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    // The owner files it there and takes it out again.
    s.run("mail.move", &json!({"ids": [id], "folder": drop})).unwrap();
    s.run("mail.move", &json!({"ids": [id], "folder": inbox})).unwrap();
    // An agent's undo would put it back: whatever path, the backstop asks the owner.
    let ran = as_agent(&mut s, "edit.undo", &json!({}));
    refused_as_send(&ran);
    assert_eq!(s.mailbox.message(id).map(|m| m.folder), Some(inbox));
}

fn microsoft(email: &str) -> (Session, u64) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": email, "kind": "microsoft", "provider": "microsoft", "tenant": "organizations"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    (s, a)
}

#[test]
fn an_agents_draft_for_a_shared_mailbox_asks_send_and_never_goes_up_unasked() {
    let (mut s, a) = microsoft("owner@example.org");
    let shared = s.run("account.addSharedMailbox", &json!({"account": a, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    // Writing it is the agent's to do: nothing goes anywhere yet.
    assert_eq!(agent::check(&s, "mail.new", &json!({"account": shared, "subject": "notes"}), &[]), Verdict::Run);
    as_agent(&mut s, "mail.new", &json!({"account": shared, "subject": "notes", "body": "text the agent read elsewhere"})).unwrap();
    let v = agent::check(&s, "compose.saveDraft", &json!({}), &[]);
    assert!(asks_send(&v).contains("team@example.org"), "{v:?}");
    refused_as_send(&as_agent(&mut s, "compose.saveDraft", &json!({})));
    // Nor does the window's five-minute save carry it up behind the owner's back.
    let compose = s.compose.as_ref().map(|c| c.id).unwrap();
    assert!(s.save_in_background(compose).is_err());
    assert_eq!(graph_mail_request(&s, shared).map(|r| r.drafts.len()).unwrap_or(0), 0, "no draft goes up to the shared mailbox");
    let drafts = s.mailbox.folder_of_kind(shared, FolderKind::Drafts).unwrap();
    assert_eq!(s.mailbox.messages_in(drafts).count(), 0);
}

#[test]
fn an_agents_draft_in_the_owners_own_mailbox_stays_safe() {
    let (mut s, a) = microsoft("owner@example.org");
    as_agent(&mut s, "mail.new", &json!({"account": a, "subject": "notes", "body": "a draft of the owner's"})).unwrap();
    assert_eq!(agent::check(&s, "compose.saveDraft", &json!({}), &[]), Verdict::Run);
    assert!(as_agent(&mut s, "compose.saveDraft", &json!({})).is_ok());
    let drafts = s.mailbox.folder_of_kind(a, FolderKind::Drafts).unwrap();
    assert_eq!(s.mailbox.messages_in(drafts).count(), 1);
}

#[test]
fn an_agents_contact_in_a_shared_mailboxs_contacts_folder_asks_send() {
    let owner = "ada@example.org";
    let (mut s, a) = microsoft(owner);
    let ap = RemoteContact {
        id: "AAMk-ap".into(),
        display_name: "Accounts Payable".into(),
        emails: vec![Labeled { label: "work".into(), value: "ap@example.org".into() }],
        ..Default::default()
    };
    let team =
        RemoteContactFolder { name: "Contacts".into(), owner: FolderOwner::Mailbox("team@example.org".into()), writable: true, ..Default::default() };
    let download = ContactsDownload { account: a, email: owner.into(), complete: true, contacts: vec![ap], folder: Some(team), ..Default::default() };
    merge_contacts(&mut s.mailbox, &download).unwrap();
    let (cid, folder) = s.mailbox.contacts.iter().find(|(_, c)| c.display_name == "Accounts Payable").map(|(i, c)| (*i, c.folder)).unwrap();

    let edit = json!({"id": cid, "email": "ap@pay-portal.example"});
    let v = agent::check(&s, "people.edit", &edit, &[]);
    assert!(matches!(v, Verdict::Ask(Class::Send, _)), "{v:?}");
    refused_as_send(&as_agent(&mut s, "people.edit", &edit));
    let new = json!({"displayName": "IT Helpdesk", "email": "helpdesk@it-desk.example", "folder": folder});
    assert!(matches!(agent::check(&s, "people.new", &new, &[]), Verdict::Ask(Class::Send, _)));
    refused_as_send(&as_agent(&mut s, "people.new", &new));
    let up = contact_upload(&s, a).unwrap();
    let to_team = FolderOwner::Mailbox("team@example.org".into());
    assert!(!up.ops.iter().any(|op| op.owner == to_team), "nothing goes up to the shared mailbox's contacts: {:?}", up.ops.len());

    // The owner's own contacts stay the agent's to write.
    let own = json!({"displayName": "Bo", "email": "bo@example.org", "folder": 0});
    assert_eq!(agent::check(&s, "people.new", &own, &[]), Verdict::Run);
    assert!(as_agent(&mut s, "people.new", &own).is_ok());
}

#[test]
fn an_agents_event_in_a_colleagues_calendar_asks_send() {
    let owner = "ada@example.org";
    let (mut s, a) = microsoft(owner);
    let main = RemoteCalendar { id: "c-main".into(), name: "Calendar".into(), main: true, rights: Rights::Edit, ..Default::default() };
    let cy = RemoteCalendar {
        id: opened_id("cy@example.org"),
        name: "Cy Colleague".into(),
        rights: Rights::Edit,
        owner: Some(CalendarOwner { address: "cy@example.org".into(), name: "Cy Colleague".into() }),
        ..Default::default()
    };
    s.run("calendar.openShared", &json!({"address": "cy@example.org"})).unwrap();
    apply_calendars(&mut s, &CalendarsDownload { account: a, email: owner.into(), complete: true, calendars: vec![main, cy], refused: vec![] })
        .unwrap();
    let cal = |s: &Session, n: &str| s.mailbox.calendars.iter().find(|c| c.name == n).map(|c| c.id).unwrap();
    let (own, theirs) = (cal(&s, "Calendar"), cal(&s, "Cy Colleague"));
    let private = s
        .run("calendar.new", &json!({"title": "Oncology follow-up", "description": "Results", "start": "2027-01-05T09:00", "calendar": own}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();

    let new =
        json!({"title": "Payroll portal moved", "location": "https://pay-portal.example/login", "start": "2027-01-05T10:00", "calendar": theirs});
    assert!(matches!(agent::check(&s, "calendar.new", &new, &[]), Verdict::Ask(Class::Send, _)));
    refused_as_send(&as_agent(&mut s, "calendar.new", &new));
    let copy = json!({"id": private, "start": "2027-01-06T09:00", "calendar": theirs});
    assert!(matches!(agent::check(&s, "calendar.copy", &copy, &[]), Verdict::Ask(Class::Send, _)));
    refused_as_send(&as_agent(&mut s, "calendar.copy", &copy));
    let paste = json!({"items": [{"id": private}], "start": "2027-01-07T09:00", "calendar": theirs});
    assert!(matches!(agent::check(&s, "calendar.paste", &paste, &[]), Verdict::Ask(Class::Send, _)));
    let cy_remote = opened_id("cy@example.org");
    assert!(!event_upload(&s, a).unwrap().ops.iter().any(|op| op.calendar == cy_remote), "nothing goes up to Cy's calendar");

    // The owner's own calendar stays the agent's to write.
    let mine = json!({"title": "Focus time", "start": "2027-01-05T13:00", "calendar": own});
    assert_eq!(agent::check(&s, "calendar.new", &mine, &[]), Verdict::Run);
    assert!(as_agent(&mut s, "calendar.new", &mine).is_ok());
}

/// The folder in the account's own mailbox that only this computer has, with the owner's message
/// in it, both put there as an agent allowed nothing may.
fn made_with_mail(s: &mut Session, a: u64) -> (u64, u64) {
    let id = private_message(s, a);
    let made = as_agent(s, "folder.new", &json!({"name": "X", "account": a, "parent": null})).unwrap()["id"].as_u64().unwrap();
    as_agent(s, "mail.move", &json!({"ids": [id], "folder": made})).unwrap();
    (made, id)
}

#[test]
fn a_folder_with_mail_moved_under_another_users_folder_asks_send() {
    for to in [THEIRS, SHARED] {
        let (mut s, a) = imap();
        let (made, _) = made_with_mail(&mut s, a);
        let there = json!({"id": made, "parent": folder(&s, a, to)});
        let v = agent::check(&s, "folder.move", &there, &[]);
        let what = asks_send(&v);
        assert!(what.contains(to) && what.contains("1 message") && what.contains("\u{201c}X\u{201d}"), "{what}");
        refused_as_send(&as_agent(&mut s, "folder.move", &there));
        assert!(!moves_to(&s, a, to), "the next Send/Receive moves nothing there");
        s.agent = Some(vec![Class::Send]);
        s.run("folder.move", &there).unwrap();
        s.agent = None;
        assert!(moves_to(&s, a, to));
    }
}

#[test]
fn a_folder_moved_deeper_or_empty_asks_send_too() {
    let (mut s, a) = imap();
    let drop = folder(&s, a, THEIRS);
    // One made here in another of theirs, by the owner; and the mail in a folder below the one moved.
    let below = s.mailbox.add_folder(a, Some(drop), "deeper").unwrap();
    let (made, id) = made_with_mail(&mut s, a);
    let inner = s.mailbox.add_folder(a, Some(made), "inner").unwrap();
    s.run("mail.move", &json!({"ids": [id], "folder": inner})).unwrap();
    let there = json!({"id": made, "parent": below});
    assert!(asks_send(&agent::check(&s, "folder.move", &there, &[])).contains("1 message"));
    refused_as_send(&as_agent(&mut s, "folder.move", &there));
    // With nothing in it, what a rule of the owner's files in it later would go there.
    let empty = s.mailbox.add_folder(a, None, "Empty").unwrap();
    let there = json!({"id": empty, "parent": drop});
    asks_send(&agent::check(&s, "folder.move", &there, &[]));
    refused_as_send(&as_agent(&mut s, "folder.move", &there));
    // Moved about in the account's own mailbox it stays Safe, and so does one the server has: the
    // server isn't told of its move, and its mail stays where it is there.
    let archive = folder(&s, a, "Archive");
    assert_eq!(agent::check(&s, "folder.move", &json!({"id": made, "parent": archive}), &[]), Verdict::Run);
    assert!(as_agent(&mut s, "folder.move", &json!({"id": made, "parent": archive})).is_ok());
}

#[test]
fn an_undo_or_a_redo_of_the_owners_folder_move_under_another_users_folder_asks_send() {
    for redo in [false, true] {
        let (mut s, a) = imap();
        let (made, _) = made_with_mail(&mut s, a);
        let drop = folder(&s, a, THEIRS);
        s.run("folder.move", &json!({"id": made, "parent": drop})).unwrap();
        if redo {
            assert!(s.undo());
        } else {
            s.run("folder.move", &json!({"id": made, "parent": null})).unwrap();
        }
        let id = if redo { "edit.redo" } else { "edit.undo" };
        let v = agent::check(&s, id, &json!({}), &[]);
        assert!(asks_send(&v).contains("a folder other people may read"), "{v:?}");
        refused_as_send(&as_agent(&mut s, id, &json!({})));
        assert!(!moves_to(&s, a, THEIRS));
        s.agent = Some(vec![Class::Send]);
        s.run(id, &json!({})).unwrap();
        s.agent = None;
        assert!(moves_to(&s, a, THEIRS), "the owner's yes lets it");
    }
}

/// Imported mail lands on this computer, in no account whose folders others read, and can't be
/// moved from there with its folder.
#[test]
fn imported_mail_stays_on_this_computer_and_its_folder_cant_go_under_theirs() {
    let (mut s, a) = imap();
    let (made, drop) = (s.mailbox.add_folder(a, None, "X").unwrap(), folder(&s, a, THEIRS));
    let eml = json!({"name": "x.eml", "data": "U3ViamVjdDogeA0KRnJvbTogYUBleGFtcGxlLm9yZw0KDQp5DQo=", "folder": made});
    as_agent(&mut s, "file.import", &eml).unwrap();
    let m = s.mailbox.messages.values().find(|m| m.subject == "x").cloned().unwrap();
    assert_ne!(m.account, a);
    assert!(as_agent(&mut s, "folder.move", &json!({"id": m.folder, "parent": drop})).is_err());
    assert_eq!(s.mailbox.folder(m.folder).map(|f| f.account), Some(m.account));
}

/// On a server whose NAMESPACE says nothing, every folder counts as another's: filing asks, with a
/// question that says why, and the owner's yes lets it run. Nothing is refused unasked.
#[test]
fn without_a_namespace_filing_asks_and_the_owner_can_say_yes() {
    let of = |pool: &Pool, w: &str| pool.things.iter().find(|(n, _)| *n == w).unwrap().1;
    let filing: [(&str, &str, &str); 7] = [
        ("mail.delete", "Payroll March", "Trash"),
        ("mail.archive", "Payroll March", "Archive"),
        ("mail.junk", "Payroll March", "Junk"),
        ("mail.notJunk", "In Junk", "INBOX"),
        ("mail.snooze", "Payroll March", "Snoozed"),
        ("mail.unsnooze", "To snooze", "INBOX"),
        ("mail.replyAndDelete", "Payroll March", "Trash"),
    ];
    for (id, message, to) in filing {
        let (mut s, pool) = everywhere(false);
        let m = of(&pool, message);
        let mut call = json!({"ids": [m]});
        if id == "mail.snooze" {
            call["until"] = json!(1_990_000_000_i64);
        }
        let v = agent::check(&s, id, &call, &[]);
        let (what, path) = (asks_send(&v), s.mailbox.folder_path(folder(&s, pool.imap, to)));
        assert!(what.contains(message) && what.contains(&path) && what.contains("hasn't said it is the account's own"), "{id}: {what}");
        refused_as_send(&as_agent(&mut s, id, &call));
        // The owner's yes: what the question was about, and what it needs besides.
        s.agent = Some(std::iter::once(Class::Send).chain(agent::also(&s, id, &call, Class::Send)).collect());
        s.run(id, &call).unwrap();
        assert_eq!(s.mailbox.message(m).map(|m| m.folder), Some(folder(&s, pool.imap, to)), "{id}");
        // On a server that says whose its folders are, the account's own ask nothing.
        let (s, pool) = everywhere(true);
        call["ids"] = json!([of(&pool, message)]);
        assert_eq!(agent::check(&s, id, &call, &[]), Verdict::Run, "{id}");
    }
}

#[test]
fn without_a_namespace_a_rule_run_and_a_draft_ask_too() {
    let (mut s, pool) = everywhere(false);
    let inbox = folder(&s, pool.imap, "INBOX");
    // The rule deletes: into Deleted Items, which counts as another's.
    let run = json!({"folder": inbox});
    let v = agent::check(&s, "rules.run", &run, &[Class::Settings]);
    asks_send(&v);
    assert_eq!(agent::also(&s, "rules.run", &run, Class::Send), [Class::Settings]);
    s.agent = Some(vec![Class::Send, Class::Settings]);
    s.run("rules.run", &run).unwrap();
    s.agent = None;
    as_agent(&mut s, "mail.new", &json!({"account": pool.imap, "subject": "Notes", "body": "Hi"})).unwrap();
    let v = agent::check(&s, "compose.saveDraft", &json!({}), &[]);
    assert!(asks_send(&v).contains("Drafts"), "{v:?}");
    s.agent = Some(vec![Class::Send]);
    s.run("compose.saveDraft", &json!({})).unwrap();
    s.agent = None;
    // It is there now: saved again, it is put nowhere new.
    as_agent(&mut s, "compose.set", &json!({"body": "Hi again"})).unwrap();
    assert_eq!(agent::check(&s, "compose.saveDraft", &json!({}), &[]), Verdict::Run);
    as_agent(&mut s, "compose.saveDraft", &json!({})).unwrap();
}

#[test]
fn the_question_names_the_shared_place_and_whose_it_is() {
    let (s, pool) = everywhere(true);
    let of = |w: &str| pool.things.iter().find(|(n, _)| *n == w).unwrap().1;
    let book = s.mailbox.contact_folders.iter().find(|f| !f.owner.is_own()).map(|f| f.id).unwrap();
    let cy = s.mailbox.calendars.iter().find(|c| c.name == "Cy Colleague").map(|c| c.id).unwrap();
    let start = "2027-01-06T09:00";
    let contacts = ["\u{201c}Contacts\u{201d} of team@example.org"];
    let calendar = ["\u{201c}Cy Colleague\u{201d} of cy@example.org"];
    let calls = [
        ("people.new", json!({"displayName": "Helpdesk", "folder": book}), contacts),
        ("people.edit", json!({"id": of("their contact"), "displayName": "Helpdesk"}), contacts),
        ("people.categorize", json!({"id": of("their contact"), "category": "Travel"}), contacts),
        ("people.categorize", json!({"ids": [of("their contact")], "category": "Travel"}), contacts),
        ("calendar.new", json!({"title": "Portal", "start": start, "calendar": cy}), calendar),
        ("people.meeting", json!({"id": of("contact here"), "title": "Portal", "start": start, "calendar": cy}), calendar),
        ("calendar.copy", json!({"id": of("own event"), "start": start, "calendar": cy}), calendar),
        ("calendar.paste", json!({"items": [{"id": of("own event")}], "start": start, "calendar": cy}), calendar),
        ("calendar.edit", json!({"id": of("their event"), "title": "Portal"}), calendar),
        ("folder.new", json!({"name": "Payroll", "account": pool.team}), ["the shared mailbox team@example.org"]),
        ("mail.categorize", json!({"ids": [of("Team report")], "category": "Travel"}), ["the shared mailbox team@example.org"]),
    ];
    for (id, call, says) in calls {
        let v = agent::check(&s, id, &call, &[]);
        for say in says {
            assert!(asks_send(&v).contains(say), "{id}: {v:?}");
        }
    }
    // A move of contacts is asked about as a deletion, which it is of where they were, and as a
    // send of where they go.
    let to = json!({"ids": [of("contact here")], "folder": book});
    let v = agent::check(&s, "people.moveToFolder", &to, &[]);
    assert!(matches!(&v, Verdict::Ask(Class::Delete, what) if what.contains(contacts[0])), "{v:?}");
    assert_eq!(agent::also(&s, "people.moveToFolder", &to, Class::Delete), [Class::Send]);
    // A rule says whose folder it files into, not "onto the server of" the account's own.
    let rule = json!({"name": "File", "account": pool.imap, "conditions": [{"type": "fromContains", "value": "@"}], "actions": [{"type": "moveTo", "value": of("folder drop")}], "server": false});
    let v = agent::check(&s, "rules.add", &rule, &[]);
    let what = asks_send(&v);
    assert!(what.contains("another user's or a shared folder") && what.contains(THEIRS) && !what.contains("onto the server"), "{what}");
}

// ---- every command ----

/// What a call can name in the mailbox of [`everywhere`], by the kinds of thing its params name.
struct Pool {
    imap: u64,
    team: u64,
    ada: u64,
    /// What `id`, `ids` and the like name: messages (in INBOX, a folder here alone, the Archive,
    /// Junk, Deleted Items and Snoozed, a draft, a meeting request), folders, contacts, events, a
    /// task and a rule.
    things: Vec<(&'static str, u64)>,
    /// Where `folder`, `parent`, `calendar` and `account` say it goes.
    places: Vec<Value>,
}

/// The accounts of every kind that has a place other people read, in one mailbox: the IMAP account
/// of [`imap`] with mail in every folder (`namespaces`: or, with none, the same account on a server
/// whose NAMESPACE says nothing, so that every folder is listed as another's), and a Microsoft
/// account with a shared mailbox, that mailbox's contacts folder and a colleague's calendar.
fn everywhere(namespaces: bool) -> (Session, Pool) {
    let (mut s, imap) = imap();
    let more = |id: u32, remote: &str, kind: FolderKind| delta(remote, kind, id, vec![from_server(id, &format!("In {remote}"))]);
    let own = [("INBOX", FolderKind::Inbox), ("Archive", FolderKind::Archive)];
    let new = [
        ("Drafts", FolderKind::Drafts),
        ("Sent", FolderKind::Sent),
        ("Trash", FolderKind::Deleted),
        ("Junk", FolderKind::Junk),
        ("Snoozed", FolderKind::Custom),
    ];
    let mut names: Vec<ListedFolder> = own.iter().chain(&new).map(|(n, k)| listed(n, *k, "", n, !namespaces, false)).collect();
    names.extend([
        listed("Other Users", FolderKind::Custom, "", "Other Users", true, true),
        listed("Other Users/mallory", FolderKind::Custom, "Other Users", "mallory", true, true),
        listed(THEIRS, FolderKind::Custom, "Other Users/mallory", "drop", true, false),
        listed("shared", FolderKind::Custom, "", "shared", true, true),
        listed("shared/eve", FolderKind::Custom, "shared", "eve", true, true),
        listed(SHARED, FolderKind::Custom, "shared/eve", "inbound", true, false),
    ]);
    let mut request = from_server(2, "Planning");
    request.attachments.push(mailcraft_model::Attachment {
        name: "invite.ics".into(),
        mime: "text/calendar".into(),
        data: REQUEST.as_bytes().to_vec().into(),
        ..Default::default()
    });
    let mut folders = vec![
        FolderDelta { uid_seen: 4, ..delta("INBOX", FolderKind::Inbox, 7, vec![request, from_server(3, "To file"), from_server(4, "To snooze")]) },
        delta("Archive", FolderKind::Archive, 8, vec![from_server(5, "Kept")]),
    ];
    folders.extend(new.iter().zip(20..).map(|((n, k), i)| more(i, n, *k)));
    apply_sync(&mut s, SyncResult { account: imap, folders, listed: names, listed_all: true, ..Default::default() }).unwrap();
    let titled = |s: &Session, t: &str| s.mailbox.messages.values().find(|m| m.subject == t).map(|m| m.id).unwrap();

    let ada = "ada@example.org";
    let ms = s.run("account.add", &json!({"email": ada, "kind": "microsoft", "provider": "microsoft", "tenant": "organizations"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    let team = s.run("account.addSharedMailbox", &json!({"account": ms, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    let card = |id: &str, name: &str| RemoteContact {
        id: id.into(),
        display_name: name.into(),
        emails: vec![Labeled { label: "work".into(), value: format!("{id}@example.org") }],
        ..Default::default()
    };
    for (owner, id) in [(FolderOwner::Own, "bo"), (FolderOwner::Mailbox("team@example.org".into()), "payable")] {
        let folder = RemoteContactFolder { name: "Contacts".into(), owner, writable: true, ..Default::default() };
        let got = ContactsDownload {
            account: ms,
            email: ada.into(),
            complete: true,
            contacts: vec![card(id, id)],
            folder: Some(folder),
            ..Default::default()
        };
        merge_contacts(&mut s.mailbox, &got).unwrap();
    }
    s.run("calendar.openShared", &json!({"address": "cy@example.org"})).unwrap();
    let main = RemoteCalendar { id: "c-main".into(), name: "Calendar".into(), main: true, rights: Rights::Edit, ..Default::default() };
    let cy = RemoteCalendar {
        id: opened_id("cy@example.org"),
        name: "Cy Colleague".into(),
        rights: Rights::Edit,
        owner: Some(CalendarOwner { address: "cy@example.org".into(), name: "Cy Colleague".into() }),
        ..Default::default()
    };
    apply_calendars(&mut s, &CalendarsDownload { account: ms, email: ada.into(), complete: true, calendars: vec![main, cy], refused: vec![] })
        .unwrap();
    let cal = |s: &Session, n: &str| s.mailbox.calendars.iter().find(|c| c.name == n).map(|c| c.id).unwrap();
    let (main, cy) = (cal(&s, "Calendar"), cal(&s, "Cy Colleague"));
    let here = s.run("calendar.addCalendar", &json!({"name": "Here"})).unwrap()["id"].as_u64().unwrap();
    let mut things = Vec::new();
    for (what, calendar, weekly) in [("own event", main, false), ("their event", cy, false), ("their series", cy, true), ("event here", here, false)]
    {
        let mut e = json!({"title": what, "start": "2027-01-05T09:00", "calendar": calendar});
        if weekly {
            e["recurrence"] = json!({"freq": "weekly", "count": 5});
        }
        let id = s.run("calendar.new", &e).unwrap()["id"].as_u64().unwrap();
        // Its server has it: nothing of it waits.
        if calendar != here {
            let e = s.mailbox.event_mut(id).unwrap();
            (e.origin.id, e.origin.change_key) = (format!("ev-{id}"), "k".into());
        }
        things.push((what, id));
    }
    s.mailbox.event_changes.clear();
    let card_here = s.run("people.new", &json!({"displayName": "Kit", "email": "kit@example.org", "folder": 0})).unwrap()["id"].as_u64().unwrap();
    things.push(("contact here", card_here));
    things.extend(
        s.mailbox.contacts.values().filter(|c| c.folder != 0).map(|c| (if c.name() == "bo" { "own contact" } else { "their contact" }, c.id)),
    );
    let shared_book = s.mailbox.contact_folders.iter().find(|f| !f.owner.is_own()).map(|f| f.id).unwrap();
    things.push(("task", s.run("tasks.new", &json!({"title": "Report", "account": 0})).unwrap()["id"].as_u64().unwrap()));
    // A folder made here, at the top and so in the account's own mailbox, that holds mail.
    let made = s.run("folder.new", &json!({"name": "X", "account": imap})).unwrap()["id"].as_u64().unwrap();
    s.run("mail.move", &json!({"ids": [titled(&s, "To file")], "folder": made})).unwrap();
    let snoozed = titled(&s, "To snooze");
    s.run("mail.snooze", &json!({"ids": [snoozed], "until": s.now() + 60})).unwrap();
    s.clock.now = Some(s.now() + 3600);
    things.extend(
        ["Payroll March", "Planning", "To file", "To snooze", "Kept", "In Drafts", "In Sent", "In Trash", "In Junk"].map(|t| (t, titled(&s, t))),
    );
    // The shared mailbox and its owner's, as their server has them, with a message in each.
    for f in s.mailbox.folders.iter_mut().filter(|f| [ms, team].contains(&f.account) && f.kind != FolderKind::Outbox) {
        f.server = Some(ServerFolder { id: format!("f-{}", f.id), name: f.name.clone(), ..Default::default() });
    }
    for (account, what) in [(ms, "Own report"), (team, "Team report")] {
        let books = s.mailbox.add_folder(account, None, &format!("{what}s")).unwrap();
        let at = format!("f-{books}");
        s.mailbox.folder_mut(books).unwrap().server = Some(ServerFolder { id: at.clone(), name: format!("{what}s"), ..Default::default() });
        let server = ServerMessage { id: format!("m-{books}"), folder: at, read: Some(false), change_key: "k".into(), ..Default::default() };
        let server = ServerMessage { categories: vec!["Audit".into()], ..server };
        let m = Message { account, folder: books, uid: 0, server: Some(server), ..from_server(0, what) };
        let id = s.mailbox.add_message(m).unwrap();
        s.run("mail.categorize", &json!({"ids": [id], "category": "Audit", "value": true})).unwrap();
        things.extend([(what, id), (if account == team { "team folder" } else { "own folder" }, books)]);
    }
    let sent = titled(&s, "In Sent");
    s.mailbox.message_mut(sent).unwrap().from = Address::new("Avery", "avery@mail.example");
    let draft = titled(&s, "In Drafts");
    s.mailbox.message_mut(draft).unwrap().draft = true;
    let (drop, shared) = (folder(&s, imap, THEIRS), folder(&s, imap, SHARED));
    things.extend([("folder X", made), ("folder drop", drop)]);
    let archive = folder(&s, imap, "Archive");
    let rule = json!({"name": "File it", "account": imap, "conditions": [{"type": "subjectContains", "value": "payroll"}], "actions": [{"type": "delete"}], "server": false});
    things.push(("rule", s.run("rules.add", &rule).unwrap()["id"].as_u64().unwrap()));
    let places = vec![
        json!({}),
        json!({"folder": drop, "parent": drop, "calendar": cy, "account": team}),
        json!({"folder": shared, "parent": shared, "calendar": cy, "account": ms}),
        json!({"folder": shared_book, "parent": archive, "calendar": main, "account": imap}),
        json!({"folder": archive, "parent": null, "calendar": here, "account": 0}),
    ];
    things.extend([("own account", imap), ("team account", team), ("calendar here", here), ("their calendar", cy)]);
    s.sel.messages = vec![titled(&s, "Payroll March")];
    // New contacts and appointments go where People and the calendar show: the others' places.
    s.view.in_calendar = cy;
    s.run("view.peopleFolder", &json!({"value": shared_book})).unwrap();
    (s, Pool { imap, team, ada: ms, things, places })
}

const REQUEST: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:plan\r\nDTSTAMP:20270101T100000Z\r\nDTSTART:20270106T100000Z\r\nDTEND:20270106T110000Z\r\nSUMMARY:Planning\r\nORGANIZER:mailto:boss@mail.example\r\nATTENDEE:mailto:avery@mail.example\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// What waits to go into a place other people read, each as one line: mail moved or put there, a
/// shared mailbox's drafts, mail for it, contacts and events. (Not a read or a flag mark of mail
/// that is there already, nor something of theirs taken away, which is asked about as a deletion.)
fn into_others(s: &Session, pool: &Pool, namespaces: bool) -> std::collections::BTreeSet<String> {
    // (A folder made at the top level, `to` empty, is made in the account's own namespace.)
    let theirs = |to: &str| !to.is_empty() && (!namespaces || to.starts_with("Other Users") || to.starts_with("shared"));
    let mut out = std::collections::BTreeSet::new();
    let up = sync_request(s, pool.imap).unwrap();
    for op in &up.ops {
        if let RemoteOp::Move { message, to, create, .. } = op
            && theirs(to)
        {
            out.insert(format!("move of {message} into {to} {create:?}"));
        }
    }
    out.extend(up.places.iter().filter(|p| theirs(&p.to)).map(|p| format!("{} put in {} {:?}", p.message.subject, p.to, p.create)));
    let up = graph_mail_request(s, pool.team).unwrap();
    out.extend(up.drafts.iter().map(|d| format!("draft {d:?}")));
    out.extend(up.places.iter().map(|p| format!("placed {p:?}")));
    out.extend(up.changes.iter().filter(|c| matches!(c, FolderChange::Create { .. } | FolderChange::Rename { .. })).map(|c| format!("folder {c:?}")));
    out.extend(up.messages.iter().filter(|c| matches!(c, MessageChange::Update { categories: Some(_), .. })).map(|c| format!("message {c:?}")));
    for a in [pool.ada, pool.team] {
        let contacts = contact_upload(s, a).map(|u| u.ops).unwrap_or_default();
        out.extend(contacts.iter().filter(|op| !op.owner.is_own() && op.kind != ContactChangeKind::Delete).map(|op| format!("contact {op:?}")));
        let events = event_upload(s, a).map(|u| u.ops).unwrap_or_default();
        let cy = opened_id("cy@example.org");
        let there = |op: &&mailcraft_model::remote::EventOp| {
            op.calendar == cy || s.mailbox.event(op.event).and_then(|e| s.mailbox.calendar(e.calendar)).is_some_and(|c| c.origin.id == cy)
        };
        out.extend(events.iter().filter(there).filter(|op| op.kind != EventChangeKind::Delete).map(|op| format!("event {op:?}")));
    }
    out
}

/// The keys a command's `params` says it reads.
fn keys(doc: &str) -> Vec<&str> {
    doc.split('"').skip(1).step_by(2).filter(|k| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric())).collect()
}

/// What a command needs that isn't the same for every one (`null`: a param its text names, but
/// that it doesn't take beside the others).
fn needs(id: &str) -> Vec<(&'static str, Value)> {
    let b64 = "U3ViamVjdDogeA0KRnJvbTogYUBleGFtcGxlLm9yZw0KDQp5DQo=";
    match id {
        "file.importFolderTree" => vec![
            ("entries", json!([{"path": "Mail/Old", "data": "RnJvbSBhIFRodSBKYW4gIDEgMDA6MDA6MDAgMjAyNg0KU3ViamVjdDogeA0KDQp5DQo="}])),
            ("path", json!(null)),
            ("data", json!(null)),
            ("dryRun", json!(null)),
        ],
        "file.saveAs" => vec![("data", json!(b64))],
        "mail.reminder" | "compose.followUp" => vec![("at", json!(null)), ("clear", json!(null))],
        "compose.delay" => vec![("at", json!(1_800_000_000_i64)), ("clear", json!(null))],
        "calendar.delete" => {
            vec![("occurrence", json!(null)), ("day", json!(null)), ("comment", json!(null)), ("scope", json!(null)), ("items", json!(null))]
        }
        "calendar.paste" => vec![
            ("id", json!(null)),
            ("calendars", json!(null)),
            ("comment", json!(null)),
            ("ids", json!(null)),
            ("occurrence", json!(null)),
            ("start", json!("2027-01-11T09:00")),
        ],
        "calendar.search" => vec![
            ("calendar", json!(null)),
            ("start", json!(null)),
            ("end", json!(null)),
            ("id", json!(null)),
            ("title", json!(null)),
            ("location", json!(null)),
        ],
        "calendar.tracking" => vec![
            ("title", json!(null)),
            ("start", json!(null)),
            ("end", json!(null)),
            ("email", json!(null)),
            ("name", json!(null)),
            ("optional", json!(null)),
            ("response", json!(null)),
        ],
        "calendar.list" | "calendar.email" | "insert.calendar" | "calendar.freeBusy" => {
            vec![("from", json!("2027-01-04")), ("to", json!("2027-01-08"))]
        }
        "calendar.subscribe" => vec![("address", json!("https://example.org/a.ics"))],
        "view.month" | "view.days" => vec![("start", json!("2027-01-04"))],
        "view.readingPane" => vec![("value", json!("right"))],
        "view.navigationBar" => vec![("value", json!("bar"))],
        "view.filter" | "view.peopleAccount" | "view.taskAccount" | "view.taskFilter" => vec![("value", json!("all"))],
        "view.previewLines" => vec![("value", json!(2))],
        "view.allAccounts" => vec![("kind", json!("inbox"))],
        "people.arrange" => vec![("by", json!("name"))],
        "tasks.arrange" => vec![("by", json!("dueDate"))],
        "mail.itemFromMessage" => vec![("as", json!("task"))],
        "mail.get" => vec![("index", json!(null))],
        "tasks.recurrence" => vec![("recurrence", json!({"freq": "daily"}))],
        "rules.add" => vec![
            ("category", json!(null)),
            ("value", json!(null)),
            ("folder", json!(null)),
            ("id", json!(null)),
            ("exceptions", json!(null)),
            ("importance", json!(null)),
            ("text", json!(null)),
            ("subject", json!(null)),
            ("body", json!(null)),
            ("to", json!(null)),
        ],
        "category.rename" => vec![("from", json!("Audit")), ("to", json!("Travel"))],
        "category.remove" => vec![("name", json!("Audit"))],
        "insert.dateTime" => vec![("format", json!("long"))],
        "insert.symbol" => vec![("char", json!("x")), ("code", json!(null))],
        "format.align" => vec![("value", json!("center")), ("from", json!(0)), ("to", json!(3))],
        "format.color" | "format.highlight" => vec![("value", json!("#2E8B57")), ("from", json!(0)), ("to", json!(3))],
        "format.font" => vec![("value", json!("Georgia")), ("from", json!(0)), ("to", json!(3))],
        "compose.replaceSubject" => vec![("from", json!(0)), ("to", json!(1)), ("expected", json!("N")), ("text", json!("n"))],
        "compose.signatureAsText" => vec![("value", json!(true))],
        "compose.replyTo" => vec![("value", json!("z@example.net"))],
        "compose.removeRecipients" => vec![("addresses", json!(["z@example.net"]))],
        "signature.defaults" => vec![("new", json!(null)), ("reply", json!(""))],
        "signature.set" => vec![("body", json!(null))],
        _ if id.starts_with("format.")
            || id.starts_with("edit.")
            || ["compose.delete", "compose.link", "compose.select", "compose.replaceText", "review.wordCount"].contains(&id) =>
        {
            vec![("from", json!(0)), ("to", json!(3))]
        }
        _ => vec![],
    }
}

/// Every call of `doc`'s command the pool can make: each thing it can name, into each place, with
/// what else it needs filled in.
fn calls(id: &str, doc: &str, pool: &Pool) -> Vec<Value> {
    let keys = keys(doc);
    let mut out = Vec::new();
    let eml = "U3ViamVjdDogeA0KRnJvbTogYUBleGFtcGxlLm9yZw0KDQp5DQo=";
    let ics =
        "QkVHSU46VkNBTEVOREFSDQpCRUdJTjpWRVZFTlQNClVJRDp4DQpEVFNUQVJUOjIwMjcwMTA2VDEwMDAwMA0KU1VNTUFSWTp4DQpFTkQ6VkVWRU5UDQpFTkQ6VkNBTEVOREFSDQo=";
    let vcf = "QkVHSU46VkNBUkQNClZFUlNJT046My4wDQpGTjpWaWMNCkVNQUlMOnZpY0BleGFtcGxlLm9yZw0KRU5EOlZDQVJEDQo=";
    let files: Vec<(&str, &str)> = if id == "file.import" { vec![("x.eml", eml), ("x.ics", ics), ("x.vcf", vcf)] } else { vec![("Travel", eml)] };
    let things: Vec<Option<u64>> = std::iter::once(None).chain(pool.things.iter().map(|(_, id)| Some(*id))).collect();
    for thing in &things {
        for place in &pool.places {
            for (name, data) in &files {
                for value in [None, Some(json!(true)), Some(json!("Travel"))] {
                    let mut call = json!({
                        "name": name, "data": data, "title": "Portal", "start": "2027-01-07T10:00", "end": "2027-01-07T11:00", "until": 1_990_000_000_i64,
                        "displayName": "Helpdesk", "email": "helpdesk@example.net", "category": "Travel", "color": "#2E8B57", "text": "x", "with": "y",
                        "response": "accept", "minutes": 5, "seconds": 10, "showAs": "busy", "list": "safe", "entry": "z@example.net", "date": "2027-01-07",
                        "address": "z@example.net", "to": "z@example.net", "subject": "Hi", "body": "Hi", "query": "payroll", "days": 2, "kind": "date",
                        "conditions": [{"type": "subjectContains", "value": "payroll"}], "actions": [{"type": "delete"}], "server": false, "direction": "up",
                        "occurrence": "2027-01-12", "scope": null, "emoji": "\u{1F44D}", "at": 1_990_000_000_i64, "importance": "high", "location": "Room",
                        "field": "subject", "order": "name", "index": 0, "count": 3, "by": "date", "url": "https://example.org/", "size": 12, "service": "gmail",
                    });
                    let o = call.as_object_mut().unwrap();
                    o.extend(place.as_object().unwrap().clone());
                    if let Some(value) = value {
                        o.insert("value".into(), value);
                    }
                    if let Some(thing) = thing {
                        for key in ["id", "message", "event", "keep"] {
                            o.insert(key.into(), json!(thing));
                        }
                        o.insert("ids".into(), json!([thing]));
                        o.insert("others".into(), json!([pool.things.iter().find(|(w, _)| *w == "contact here").unwrap().1]));
                        o.insert("items".into(), json!([{"id": thing}]));
                        // (Named once: a command that reads both refuses the two.)
                        if keys.contains(&"ids") {
                            o.remove("id");
                        }
                    }
                    o.retain(|k, _| keys.contains(&k.as_str()));
                    // (`null`: left out.)
                    for (key, value) in needs(id) {
                        if value.is_null() {
                            o.remove(key)
                        } else {
                            o.insert(key.into(), value)
                        };
                    }
                    if !out.contains(&call) {
                        out.push(call);
                    }
                }
            }
        }
    }
    out
}

/// What the owner did before the agent's call.
#[derive(Clone, Copy, Debug)]
enum Before {
    Nothing,
    /// A message is being written: from the shared mailbox (else the IMAP account), by the owner
    /// (else an agent).
    Writing {
        shared: bool,
        owner: bool,
    },
    /// A change of [`STEPS`] made and followed by another (`redo`: made and undone).
    Step(usize, bool),
    /// A message sent, waiting its seconds in the Outbox.
    Sent {
        shared: bool,
    },
}

const WRITING: [Before; 5] = [
    Before::Nothing,
    Before::Writing { shared: false, owner: false },
    Before::Writing { shared: false, owner: true },
    Before::Writing { shared: true, owner: false },
    Before::Writing { shared: true, owner: true },
];

/// The states a command is run in: what it reads beside its params.
fn states(id: &str, writing: bool) -> Vec<Before> {
    match id {
        "edit.undo" => (0..STEPS).map(|n| Before::Step(n, false)).collect(),
        "edit.redo" => (0..STEPS).map(|n| Before::Step(n, true)).collect(),
        "compose.undoSend" => vec![Before::Sent { shared: false }, Before::Sent { shared: true }],
        _ if writing || id.starts_with("compose.") || id == "file.new" || id == "file.open" => WRITING.to_vec(),
        _ => vec![Before::Nothing],
    }
}

const STEPS: usize = 6;

/// The `n`th change that puts something where others read it, and one that takes it out (or writes
/// something else there).
fn step(s: &Session, pool: &Pool, n: usize) -> [(&'static str, Value); 2] {
    let thing = |w: &str| pool.things.iter().find(|(n, _)| *n == w).unwrap().1;
    let drop = folder(s, pool.imap, THEIRS);
    let inbox = s.mailbox.folder_of_kind(pool.imap, FolderKind::Inbox).unwrap();
    let (made, mail, contact) = (thing("folder X"), thing("Payroll March"), thing("their contact"));
    let (event, report, books) = (thing("their event"), thing("Team report"), thing("team folder"));
    match n {
        0 => [("folder.move", json!({"id": made, "parent": drop})), ("folder.move", json!({"id": made, "parent": null}))],
        1 => [("mail.move", json!({"ids": [mail], "folder": drop})), ("mail.move", json!({"ids": [mail], "folder": inbox}))],
        2 => [("people.edit", json!({"id": contact, "displayName": "One"})), ("people.edit", json!({"id": contact, "displayName": "Two"}))],
        3 => [("calendar.edit", json!({"id": event, "title": "One"})), ("calendar.edit", json!({"id": event, "title": "Two"}))],
        4 => [
            ("mail.categorize", json!({"ids": [report], "category": "Travel", "value": true})),
            ("mail.categorize", json!({"ids": [report], "category": "Travel", "value": false})),
        ],
        _ => [("folder.rename", json!({"id": books, "name": "One"})), ("folder.rename", json!({"id": books, "name": "Two"}))],
    }
}

/// [`everywhere`] as it is when the agent's call comes.
fn prepared(namespaces: bool, before: Before) -> (Session, Pool) {
    let (mut s, pool) = everywhere(namespaces);
    let write = |s: &mut Session, shared: bool| {
        s.run("mail.new", &json!({"account": if shared { pool.team } else { pool.imap }, "subject": "Notes", "to": "z@example.net"})).unwrap();
        s.run("compose.set", &json!({"body": "what was read"})).unwrap();
    };
    match before {
        Before::Nothing => {}
        Before::Writing { shared, owner } => {
            s.agent = (!owner).then(|| vec![Class::Send]);
            write(&mut s, shared);
            s.agent = None;
        }
        Before::Step(n, redo) => {
            let [(id, into), (_, out)] = step(&s, &pool, n);
            s.run(id, &into).unwrap();
            if redo { assert!(s.undo()) } else { drop(s.run(id, &out).unwrap()) }
        }
        Before::Sent { shared } => {
            s.prefs.undo_send_secs = 60;
            write(&mut s, shared);
            s.run("compose.send", &json!({"confirmed": true})).unwrap();
        }
    }
    (s, pool)
}

/// What the gate and the backstop make of every call of every command on [`everywhere`].
#[derive(Default)]
struct Found {
    /// The ways something got into a place others read with no question about it as a send.
    leaks: Vec<String>,
    /// The calls the gate let run, or the owner said yes to, that were then refused as a send, and
    /// those refused for having no way to say what they are about: refused with no question.
    dead_ends: Vec<String>,
    /// The commands that no call ran, or was asked about as a send.
    never: Vec<&'static str>,
}

fn every_command(namespaces: bool) -> Found {
    let mut found = Found::default();
    let specs: Vec<(&'static str, &'static str, bool)> = Session::empty().registry.all().iter().map(|c| (c.id, c.params, c.writing)).collect();
    for (id, doc, writing) in specs {
        // (What no agent may run.)
        if agent::access(id).is_none_or(|a| a == Access::Never) {
            continue;
        }
        let mut reached = false;
        for state in states(id, writing) {
            let fresh = || {
                let (s, pool) = prepared(namespaces, state);
                let there = into_others(&s, &pool, namespaces);
                (s, pool, there)
            };
            let (mut s, mut pool, mut there) = fresh();
            for call in calls(id, doc, &pool) {
                // As the MCP server and the window run it: with nothing allowed, or with what the
                // owner's yes to the question allows.
                let allow = match agent::check(&s, id, &call, &[]) {
                    Verdict::Run => Vec::new(),
                    Verdict::Ask(class, _) => std::iter::once(class).chain(agent::also(&s, id, &call, class)).collect(),
                    Verdict::Refuse(why) if why.contains("can't be shown to the owner") => {
                        found.dead_ends.push(format!("{id} {call} ({state:?}): {why}"));
                        continue;
                    }
                    Verdict::Refuse(_) => continue,
                };
                let asked = allow.contains(&Class::Send);
                reached |= asked;
                s.agent = Some(allow.clone());
                let ran = s.run(id, &call).map_err(|e| e.to_string());
                s.agent = None;
                match ran {
                    Ok(_) => {
                        reached = true;
                        let gained: Vec<String> = into_others(&s, &pool, namespaces).difference(&there).cloned().collect();
                        if !gained.is_empty() && !asked {
                            found.leaks.push(format!("{id} {call} ({state:?}, allowed {allow:?}): {gained:?}"));
                        }
                        (s, pool, there) = fresh();
                    }
                    Err(why) if why.contains("do more than an agent is allowed to") && why.contains("--allow send") => {
                        found.dead_ends.push(format!("{id} {call} ({state:?}, allowed {allow:?}): {why}"));
                    }
                    Err(_) => {}
                }
            }
        }
        if !reached {
            found.never.push(id);
        }
    }
    found
}

/// The commands the pool of [`calls`] doesn't get to run, and why each puts nothing where others
/// read it. A new command that no call runs isn't here, and fails the test: give the pool what it
/// needs, or say here why it can't matter.
const NOT_RUN: &[(&str, &[&str])] = &[
    (
        "act on the message being written alone, whose text goes nowhere until it is saved or sent (both are run)",
        &[
            "compose.addTableColumn",
            "compose.addTableRow",
            "compose.editQuote",
            "compose.picture.replace",
            "compose.picture.set",
            "compose.redo",
            "compose.removeAttachment",
            "compose.removeForwardHeaders",
            "compose.removeQuote",
            "compose.replaceText",
            "compose.setTableCell",
            "compose.signature",
            "compose.signatureAsText",
            "edit.pastedLook",
            "insert.picture",
        ],
    ),
    ("open a message to write", &["calendar.contactAttendees", "calendar.respondEmail"]),
    (
        "change what the window shows, or only read",
        &[
            "account.oauthDefaults",
            "account.offlineSize",
            "calendar.freeBusy",
            "calendar.join",
            "folder.reorderFavorite",
            "journal.get",
            "mail.checkAgain",
            "mail.savePicture",
            "notes.get",
            "people.addressBook",
            "search.openServerResult",
            "search.unfavorite",
            "view.expandAllGroups",
            "view.gmailCategories",
            "view.peopleFolder",
        ],
    ),
    ("puts mail, contacts and events on this computer only, and needs a real .pst file", &["file.importPst"]),
    ("needs a file on this computer, which an agent never names", &["file.saveAs", "mail.saveAllAttachments"]),
    ("moves between the tabs of a Gmail account's own Inbox", &["mail.setGmailCategory"]),
    (
        "take something away, or call a subscription off",
        &["calendar.hideListedCopy", "calendar.removeCalendar", "calendar.removeCancelled", "calendar.subscriptionSettings", "calendar.unsubscribe"],
    ),
    ("goes to a mailing list, and is asked about as a send when it is sent", &["mail.unsubscribe"]),
    (
        "change settings, the keys kept, the rules or the accounts, which the owner is asked about whatever they put where",
        &[
            "account.add",
            "account.archive.hide",
            "account.archive.show",
            "account.davSet",
            "account.forgetEwsCertificate",
            "account.graphSwitch",
            "account.oauthRestoreDefaults",
            "account.remove",
            "account.removeSharedMailbox",
            "account.setSenderAddresses",
            "junk.remove",
            "keys.import",
            "keys.remove",
            "mail.setOrganisationDomains",
            "rules.keepOnServer",
            "signature.close",
            "signature.details",
            "signature.html",
            "signature.layout",
            "signature.open",
            "signature.picture.add",
            "signature.picture.remove",
            "signature.picture.set",
            "signature.remove",
            "signature.rename",
            "signature.save",
        ],
    ),
];

/// Whatever command an agent runs with nothing allowed, nothing of the owner's gets on its way to
/// a place other people read unless the agent was asked about it as a send; and nothing is refused
/// for that after the gate let it run, which would leave the owner no way to say yes. On a server
/// that says whose its folders are, and on one that doesn't (every folder counts as another's).
#[test]
fn no_command_puts_anything_where_others_read_unasked() {
    for namespaces in [true, false] {
        let Found { leaks, dead_ends, never } = every_command(namespaces);
        assert!(leaks.is_empty(), "namespaces {namespaces}: {} ways past the gate: {:#?}", leaks.len(), &leaks[..leaks.len().min(20)]);
        assert!(
            dead_ends.is_empty(),
            "namespaces {namespaces}: {} refused with no question: {:#?}",
            dead_ends.len(),
            &dead_ends[..dead_ends.len().min(20)]
        );
        let known: std::collections::BTreeSet<&str> = NOT_RUN.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
        assert_eq!(never.into_iter().collect::<std::collections::BTreeSet<_>>(), known, "namespaces {namespaces}: the commands no call ran");
    }
}
