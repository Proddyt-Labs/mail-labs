// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent does is judged by where the owner's data ends up, whatever command takes it there:
//! on the server of another account than its own, or where other people read it. A place nobody
//! said is the owner's own counts as somebody else's. Every route is a row here. Invented people.

use mailcraft_engine::Session;
use mailcraft_engine::agent::{self, Class, Verdict};
use mailcraft_engine::cmd::account::{answer_categories, apply_sync};
use mailcraft_model::contact_sync::ContactFolder;
use mailcraft_model::sync::{FolderDelta, ListedFolder, SyncResult};
use mailcraft_model::{
    Address, Calendar, Category, Contact, DavCollectionState, DavServer, Event, FolderKind, Id, Labeled, Message, Origin, Rights, Task,
};
use serde_json::{Value, json};

const THEIRS: &str = "Other Users/mallory/drop";
const HOME: &str = "https://dav.mail.example/cal/";

/// The owner's private account, with a folder another user shared, and a calendar and contacts
/// server; and their employer's account, whose server keeps its drafts.
struct World {
    s: Session,
    work: Id,
    message: Id,
    in_theirs: Id,
    event: Id,
    contact: Id,
    task: Id,
    /// The calendars of the calendar server: the owner's own, a colleague's, and one it says
    /// nothing of.
    own: Id,
    colleague: Id,
    unsaid: Id,
    book: Id,
}

fn world() -> World {
    let mut s = Session::empty();
    // (As the desktop app, which writes to a calendar server.)
    s.dav_enabled = true;
    s.dav_writes = true;
    let servers = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let private = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let work = s.run("account.add", &json!({"email": "ada@work.example", "kind": "microsoft", "auth": "oauth2"})).unwrap()["id"].as_u64().unwrap();
    let mail = |uid: u32, subject: &str| Message {
        uid,
        subject: subject.into(),
        message_id: format!("{uid}@mail.example"),
        from: Address::new("Ada", "ada@mail.example"),
        date: 100 + i64::from(uid),
        ..Default::default()
    };
    let delta = |remote: &str, kind, new: Vec<Message>| FolderDelta {
        remote: remote.into(),
        kind,
        uid_validity: 7,
        uid_seen: 9,
        new,
        complete: true,
        ..Default::default()
    };
    let listed =
        |remote: &str, kind, name: &str, theirs| ListedFolder { remote: remote.into(), kind, name: name.into(), theirs, ..Default::default() };
    let first = SyncResult {
        account: private,
        folders: vec![
            delta("INBOX", FolderKind::Inbox, vec![mail(1, "Payslip")]),
            delta("Drafts", FolderKind::Drafts, vec![]),
            delta(THEIRS, FolderKind::Custom, vec![mail(2, "Rota")]),
        ],
        listed: vec![
            listed("INBOX", FolderKind::Inbox, "INBOX", false),
            listed("Drafts", FolderKind::Drafts, "Drafts", false),
            listed(THEIRS, FolderKind::Custom, "drop", true),
        ],
        listed_all: true,
        ..Default::default()
    };
    apply_sync(&mut s, first).unwrap();
    answer_categories(&mut s, private, true).unwrap();
    let by = |s: &Session, subject: &str| s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id;
    let (message, in_theirs) = (by(&s, "Payslip"), by(&s, "Rota"));
    let collection = |name: &str, contacts, theirs| DavCollectionState {
        href: format!("{HOME}{name}/"),
        name: name.into(),
        contacts,
        read_only: false,
        theirs,
        ..Default::default()
    };
    let collections = vec![
        collection("own", false, Some(false)),
        collection("colleague", false, Some(true)),
        collection("unsaid", false, None),
        collection("book", true, Some(true)),
    ];
    s.mailbox.account_mut(private).unwrap().dav = Some(DavServer {
        calendar_homes: vec![HOME.into()],
        send_calendars: Some(true),
        send_contacts: Some(true),
        collections,
        ..Default::default()
    });
    let mut calendar = |name: &str| {
        let id = s.mailbox.alloc_id();
        let origin = Origin { account: private, id: format!("{HOME}{name}/"), ..Default::default() };
        s.mailbox.calendars.push(Calendar { id, name: name.into(), visible: true, origin, rights: Rights::Edit, ..Default::default() });
        id
    };
    let (own, colleague, unsaid) = (calendar("own"), calendar("colleague"), calendar("unsaid"));
    let at = mailcraft_time::parse_iso("2027-01-06T10:00").unwrap().0;
    let local = s.mailbox.calendars.iter().find(|c| c.origin.account == 0).unwrap().id;
    let event = Event { title: "Scan results".into(), calendar: local, start: at, end: at.add_minutes(30), ..Default::default() };
    let event = s.mailbox.add_event(event).unwrap();
    let emails = vec![Labeled { value: "jane@lumen.example".into(), ..Default::default() }];
    let contact = s.mailbox.add_contact(Contact { first: "Jane".into(), last: "Doe".into(), emails, ..Default::default() });
    let task = s.mailbox.add_task(Task { title: "Call the clinic".into(), ..Default::default() });
    let book = s.mailbox.alloc_id();
    let remote = format!("{HOME}book/");
    s.mailbox.contact_folders.push(ContactFolder { id: book, account: private, remote, name: "Team".into(), writable: true, ..Default::default() });
    s.mailbox.categories.push(Category { name: "Urgent".into(), ..Default::default() });
    World { s, work, message, in_theirs, event, contact, task, own, colleague, unsaid, book }
}

/// A route: what leads to it, each step of which an agent takes unasked, and the call.
type Route = (&'static str, fn(&World) -> Vec<(&'static str, Value)>, fn(&World) -> (&'static str, Value));

fn to_work(w: &World) -> (&'static str, Value) {
    ("compose.set", json!({"account": w.work}))
}

fn save(_: &World) -> (&'static str, Value) {
    ("compose.saveDraft", json!({}))
}

/// The ways there, to another account's server or where others read it.
const ROUTES: &[Route] = &[
    ("a forward as attachment", |w| vec![("mail.forwardAsAttachment", json!({"ids": [w.message]})), to_work(w)], save),
    ("a forward", |w| vec![("mail.forward", json!({"ids": [w.message]})), to_work(w)], save),
    ("a reply, closed", |w| vec![("mail.reply", json!({"id": w.message})), to_work(w)], |_| ("compose.close", json!({}))),
    (
        "a message attached to one begun there",
        |w| vec![("mail.new", json!({"account": w.work, "subject": "New"})), ("compose.attachItem", json!({"id": w.message}))],
        save,
    ),
    (
        "a contact's card",
        |w| vec![("mail.new", json!({"account": w.work, "subject": "New"})), ("insert.businessCard", json!({"id": w.contact}))],
        save,
    ),
    ("a contact forwarded", |w| vec![("people.forward", json!({"id": w.contact})), to_work(w)], save),
    ("a to-do's report", |w| vec![("tasks.statusReport", json!({"id": w.task})), to_work(w)], save),
    ("the calendar by mail", |w| vec![("calendar.email", json!({"from": "2027-01-04", "to": "2027-01-08", "detail": "full"})), to_work(w)], save),
    (
        "a draft of the other account's",
        |w| {
            vec![
                ("mail.reply", json!({"id": w.message})),
                save(w),
                ("compose.close", json!({})),
                ("mail.editDraft", json!({"id": DRAFT})),
                to_work(w),
            ]
        },
        save,
    ),
    ("mail moved", |_| vec![], |w| ("mail.move", json!({"ids": [w.message], "folder": w.s.mailbox.folder_of_kind(w.work, FolderKind::Inbox)}))),
    ("mail filed", |_| vec![], |w| ("mail.move", json!({"ids": [w.message], "folder": w.s.mailbox.message(w.in_theirs).unwrap().folder}))),
    ("a category", |_| vec![], |w| ("mail.categorize", json!({"ids": [w.in_theirs], "category": "Urgent"}))),
    ("an event copied", |_| vec![], |w| ("calendar.copy", json!({"id": w.event, "start": "2027-01-07T10:00", "calendar": w.colleague}))),
    (
        "an event copied where nothing is said",
        |_| vec![],
        |w| ("calendar.copy", json!({"id": w.event, "start": "2027-01-07T10:00", "calendar": w.unsaid})),
    ),
    ("an event moved", |_| vec![], |w| ("calendar.edit", json!({"id": w.event, "calendar": w.colleague}))),
    ("a new event", |_| vec![], |w| ("calendar.new", json!({"title": "Scan", "start": "2027-01-07T10:00", "calendar": w.colleague}))),
    ("a contact", |_| vec![], |w| ("people.new", json!({"first": "Jo", "last": "Poe", "email": "jo@lumen.example", "folder": w.book}))),
];

/// Stands for the one draft there is.
const DRAFT: u64 = u64::MAX;

fn resolved(w: &World, mut params: Value) -> Value {
    if params["id"] == json!(DRAFT) {
        params["id"] = json!(w.s.mailbox.messages.values().find(|m| m.draft).unwrap().id);
    }
    params
}

/// `id` run as an agent allowed nothing.
fn unasked(s: &mut Session, id: &str, params: &Value) -> Result<Value, String> {
    s.agent = Some(Vec::new());
    let ran = s.run(id, params).map_err(|e| e.to_string());
    s.agent = None;
    ran
}

/// Anything on its way to the employer's server, or to somebody else's folder, calendar or book.
fn gone_up(w: &World) -> bool {
    let mb = &w.s.mailbox;
    let theirs = mb.message(w.in_theirs).unwrap();
    mb.messages.values().any(|m| m.account == w.work)
        || mb.messages_in(theirs.folder).count() > 1
        || !theirs.categories.is_empty()
        || mb.events.values().any(|e| e.calendar == w.colleague || e.calendar == w.unsaid)
        || mb.contacts.values().any(|c| c.folder == w.book)
}

#[test]
fn every_way_to_another_server_or_to_others_is_asked_about() {
    for (name, before, call) in ROUTES {
        let mut w = world();
        for (id, params) in before(&w) {
            let params = resolved(&w, params);
            assert_eq!(agent::check(&w.s, id, &params, &[]), Verdict::Run, "{name}: {id}");
            unasked(&mut w.s, id, &params).unwrap_or_else(|e| panic!("{name}: {id}: {e}"));
        }
        let (id, params) = call(&w);
        let verdict = agent::check(&w.s, id, &params, &[]);
        assert!(matches!(verdict, Verdict::Ask(Class::Send, _)), "{name}: {verdict:?}");
        // By whatever path it came to run, it is undone.
        let ran = unasked(&mut w.s, id, &params);
        assert!(ran.is_err() && !gone_up(&w), "{name}: {ran:?}");
        // The timer doesn't take it there either.
        if let Some(compose) = w.s.compose.as_ref().map(|c| c.id) {
            let _ = w.s.save_in_background(compose);
            assert!(!gone_up(&w), "{name}: saved by itself");
        }
        // With the owner's yes it goes.
        w.s.agent = Some(vec![Class::Send]);
        w.s.run(id, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
        w.s.agent = None;
        assert!(gone_up(&w), "{name}");
        // And so is undoing and redoing it: what comes back comes back there.
        if w.s.can_undo() {
            if w.s.compose.is_some() {
                w.s.run("compose.close", &json!({})).unwrap();
            }
            w.s.run("edit.undo", &json!({})).unwrap();
            if !gone_up(&w) {
                let verdict = agent::check(&w.s, "edit.redo", &json!({}), &[]);
                let ran = unasked(&mut w.s, "edit.redo", &json!({}));
                // (Refused, and asked about first; or what it says it couldn't redo stayed.)
                assert!(!gone_up(&w), "{name}: redo, which was {verdict:?}: {ran:?}");
                assert!(ran.is_ok() || verdict != Verdict::Run, "{name}: refused with no question: {ran:?}");
            }
        }
    }
}

/// What stays the owner's own is not asked about.
#[test]
fn what_stays_in_its_account_is_run() {
    let routes: &[Route] = &[
        ("a reply", |w| vec![("mail.reply", json!({"id": w.message}))], save),
        ("new text", |w| vec![("mail.new", json!({"account": w.work, "subject": "New", "body": "Hello"}))], save),
        (
            "new text, saved and then given the other account",
            |w| vec![("mail.new", json!({"subject": "New", "body": "Hello"})), save(w), to_work(w)],
            save,
        ),
        ("a category", |_| vec![], |w| ("mail.categorize", json!({"ids": [w.message], "category": "Urgent"}))),
        ("an own calendar", |_| vec![], |w| ("calendar.edit", json!({"id": w.event, "title": "Scan"}))),
    ];
    for (name, before, call) in routes {
        let mut w = world();
        for (id, params) in before(&w) {
            unasked(&mut w.s, id, &params).unwrap();
        }
        let (id, params) = call(&w);
        assert_eq!(agent::check(&w.s, id, &params, &[]), Verdict::Run, "{name}");
        unasked(&mut w.s, id, &params).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    // A calendar its server says is the account's own takes an event of its own unasked.
    let mut w = world();
    w.s.mailbox.event_mut(w.event).unwrap().calendar = w.own;
    w.s.mailbox.event_mut(w.event).unwrap().origin.account = w.s.mailbox.accounts[0].id;
    let verdict = agent::check(&w.s, "calendar.edit", &json!({"id": w.event, "title": "Scan"}), &[]);
    assert_eq!(verdict, Verdict::Run);
}

/// A category renamed or deleted changes the mail that has it, where others see it.
#[test]
fn a_category_changed_on_mail_others_see_is_asked_about() {
    let mut w = world();
    w.s.run("mail.categorize", &json!({"ids": [w.in_theirs], "category": "Urgent"})).unwrap();
    for (id, params) in [("category.rename", json!({"from": "Urgent", "to": "Salary 2027"})), ("category.remove", json!({"name": "Urgent"}))] {
        let Verdict::Ask(_, what) = agent::check(&w.s, id, &params, &[Class::Settings, Class::Delete]) else { panic!("{id} isn't asked about") };
        assert!(what.contains(THEIRS) || what.contains("drop"), "{what}");
    }
    // While the account's categories stay on this computer, nobody sees them.
    let private = w.s.mailbox.accounts[0].id;
    answer_categories(&mut w.s, private, false).unwrap();
    assert_eq!(agent::check(&w.s, "mail.categorize", &json!({"ids": [w.in_theirs], "category": "Urgent"}), &[]), Verdict::Run);
}

/// The owner said yes to opening a mailbox: what it holds was where it is.
#[test]
fn a_mailbox_the_owner_said_yes_to_opens() {
    let w = world();
    let data = mailcraft_engine::io::write_mailbox(&w.s.mailbox).unwrap();
    let data = mailcraft_charset::base64::STANDARD.encode(data);
    let mut s = Session::empty();
    s.agent = Some(vec![Class::Mailbox]);
    s.run("file.open", &json!({"name": "mine.mailcraft", "data": data})).unwrap();
    assert!(s.mailbox.messages.values().any(|m| m.subject == "Rota"));
    let mut s = Session::empty();
    s.agent = Some(vec![Class::Mailbox]);
    s.run("file.new", &json!({})).unwrap();
}

/// A decline that takes the meeting out of the calendar is a deletion, as Delete's own is.
#[test]
fn a_decline_that_removes_the_meeting_asks_as_a_deletion() {
    let mut w = world();
    let calendar = w.s.mailbox.alloc_id();
    let origin = Origin { account: w.work, ..Default::default() };
    w.s.mailbox.calendars.push(Calendar { id: calendar, name: "Calendar".into(), origin, rights: Rights::Edit, ..Default::default() });
    let e = w.s.mailbox.event_mut(w.event).unwrap();
    e.calendar = calendar;
    e.origin = Origin { account: w.work, id: "AAMkAD-meeting".into(), guest: true, ..Default::default() };
    e.organizer = Some(Address::new("Bo", "bo@work.example"));
    let decline = json!({"id": w.event, "response": "decline"});
    let Verdict::Ask(Class::Delete, what) = agent::check(&w.s, "calendar.respond", &decline, &[]) else { panic!("a decline runs unasked") };
    assert!(what.contains("Scan results") && what.contains("out of the calendar") && what.contains("without telling"), "{what}");
    assert_eq!(agent::check(&w.s, "calendar.respond", &decline, &[Class::Delete]), Verdict::Run);
    assert_eq!(agent::check(&w.s, "calendar.respond", &json!({"id": w.event, "response": "accept"}), &[]), Verdict::Run);
    w.s.run("calendar.respond", &decline).unwrap();
    assert!(w.s.mailbox.event(w.event).is_none());
}

/// A draft goes up to an account whose server keeps its drafts by the next Send/Receive: no move or
/// copy takes one there from another account, whoever asks and whatever kind of account it was in.
#[test]
fn a_draft_is_neither_moved_nor_copied_to_an_account_that_keeps_drafts_on_its_server() {
    use mailcraft_model::AccountKind;
    for from_kind in [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange] {
        for to_kind in [AccountKind::Microsoft, AccountKind::Exchange] {
            for (command, folder) in [
                ("mail.move", FolderKind::Inbox),
                ("mail.move", FolderKind::Drafts),
                ("mail.copy", FolderKind::Inbox),
                ("mail.copy", FolderKind::Drafts),
            ] {
                let name = format!("{command} {from_kind:?} to {to_kind:?} {folder:?}");
                let mut w = world();
                let other = json!({"email": "ada@third.example", "kind": "microsoft", "auth": "oauth2"});
                let from = w.s.run("account.add", &other).unwrap()["id"].as_u64().unwrap();
                w.s.run("mail.new", &json!({"account": from, "subject": "Scan", "body": "Private"})).unwrap();
                let draft = w.s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap();
                w.s.run("compose.close", &json!({})).unwrap();
                w.s.mailbox.account_mut(from).unwrap().kind = from_kind;
                w.s.mailbox.account_mut(w.work).unwrap().kind = to_kind;
                let params = json!({"ids": [draft], "folder": w.s.mailbox.folder_of_kind(w.work, folder)});
                let before = w.s.mailbox.clone();
                for agent in [None, Some(Class::ALL.to_vec()), Some(Vec::new())] {
                    w.s.agent = agent;
                    let _ = w.s.run(command, &params);
                    w.s.agent = None;
                    assert!(!w.s.mailbox.messages.values().any(|m| m.account == w.work), "{name}");
                    assert_eq!(w.s.mailbox.message(draft), before.message(draft), "{name}");
                    // And no step back or forward takes it there.
                    for step in ["edit.undo", "edit.redo"] {
                        let _ = w.s.run(step, &json!({}));
                        assert!(!w.s.mailbox.messages.values().any(|m| m.account == w.work), "{name}: {step}");
                    }
                }
            }
        }
    }
}

/// The yes to a move is for a folder nobody else reads, when the question said no more.
#[test]
fn a_yes_to_a_move_is_held_to_who_reads_the_folder() {
    let mut w = world();
    let folder = w.s.mailbox.folder_of_kind(w.work, FolderKind::Inbox).unwrap();
    let account = w.s.mailbox.account_mut(w.work).unwrap();
    account.kind = mailcraft_model::AccountKind::Imap;
    let f = w.s.mailbox.folder_mut(folder).unwrap();
    (f.remote, f.theirs) = ("INBOX".into(), Some(false));
    let params = json!({"ids": [w.message], "folder": folder});
    let Verdict::Ask(_, what) = agent::check(&w.s, "mail.move", &params, &[]) else { panic!("not asked about") };
    let shown = agent::bind::Shown::new(&w.s, "mail.move", &params, &what).unwrap();
    assert!(shown.check(&w.s, "mail.move", &params).is_ok());
    w.s.mailbox.folder_mut(folder).unwrap().theirs = Some(true);
    assert!(shown.check(&w.s, "mail.move", &params).is_err());
}

/// An answer is written in the copy of the meeting, in whose calendar that is.
#[test]
fn an_answer_in_somebody_elses_calendar_is_asked_about() {
    let mut w = world();
    let calendar = w.s.mailbox.alloc_id();
    let origin = Origin { account: w.work, id: "AAMkAD-colleague".into(), ..Default::default() };
    w.s.mailbox.calendars.push(Calendar { id: calendar, name: "Bo".into(), origin, rights: Rights::Edit, ..Default::default() });
    let e = w.s.mailbox.event_mut(w.event).unwrap();
    e.calendar = calendar;
    e.origin = Origin { account: w.work, id: "AAMkAD-meeting".into(), guest: true, ..Default::default() };
    e.organizer = Some(Address::new("Cy", "cy@work.example"));
    let accept = json!({"id": w.event, "response": "accept", "send": false});
    let verdict = agent::check(&w.s, "calendar.respond", &accept, &[]);
    assert!(matches!(verdict, Verdict::Ask(Class::Send, _)), "{verdict:?}");
    assert!(unasked(&mut w.s, "calendar.respond", &accept).is_err());
    w.s.agent = Some(vec![Class::Send]);
    w.s.run("calendar.respond", &accept).unwrap();
}
