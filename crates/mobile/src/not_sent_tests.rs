// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a removal loses for good: everything a mailbox can hold is in one count, or on a server.

use std::sync::Arc;

use mailcraft_engine::Session;
use mailcraft_engine::cmd::{account, graph_drafts};
use mailcraft_model::contact_sync::{ContactChange, ContactFolder};
use mailcraft_model::remote::EventChange;
use mailcraft_model::subscription::Subscription;
use mailcraft_model::sync::{DraftDone, DraftState, MovingOut, RemoteFlags, ServerDraft, ServerMessage};
use mailcraft_model::{
    Account, AccountKind, Calendar, Contact, Event, FolderKind, Id, JournalEntry, Labeled, Mailbox, Message, Note, Origin, Pending, Queued, Task,
    TaskFields, TaskGone,
};

use serde_json::json;

use crate::not_sent::{NotSent, not_sent};

const LOCAL: Id = 1;
const GRAPH: Id = 2;
const IMAP: Id = 3;
const EXCHANGE: Id = 4;
const JMAP: Id = 5;
/// A calendar of this phone, one of the Microsoft account's, and a copy of one on the web.
const HERE: Id = 901;
const THERE: Id = 902;
const WEB: Id = 903;

fn mailbox() -> Mailbox {
    let mut mb = Mailbox::with_local_account_from("", "", 1_000);
    for kind in [AccountKind::Microsoft, AccountKind::Imap, AccountKind::Exchange, AccountKind::Jmap] {
        mb.add_account(Account { kind, email: "owner@example.org".into(), ..Default::default() });
    }
    // (Numbers the cases can name.)
    for (account, id) in mb.accounts.iter_mut().zip([LOCAL, GRAPH, IMAP, EXCHANGE, JMAP]) {
        mb.folders.iter_mut().filter(|f| f.account == account.id).for_each(|f| f.account = id);
        account.id = id;
    }
    mb.calendars = vec![
        Calendar { id: HERE, name: "Imported".into(), ..Default::default() },
        Calendar { id: THERE, name: "Work".into(), origin: there("cal"), ..Default::default() },
        Calendar { id: WEB, name: "Holidays".into(), subscription: Some(Subscription::default()), ..Default::default() },
    ];
    mb.contact_folders = vec![ContactFolder { id: 800, account: GRAPH, ..Default::default() }];
    mb
}

fn there(id: &str) -> Origin {
    Origin { account: GRAPH, id: id.into(), ..Default::default() }
}

fn mail(mb: &mut Mailbox, account: Id, kind: FolderKind, m: Message) -> Id {
    let folder = mb.folder_of_kind(account, kind).unwrap();
    mb.add_message(Message { account, folder, ..m }).unwrap()
}

fn on_server(id: &str) -> Option<ServerMessage> {
    Some(ServerMessage { id: id.into(), ..Default::default() })
}

/// A draft as written here, its server having had `synced` of it at its last save.
fn draft(server: Option<ServerMessage>, pending: bool, synced: Option<DraftState>) -> Message {
    let server_draft = Some(ServerDraft { marker: "m".into(), saves: 1, pending, synced, ..Default::default() });
    Message { draft: true, subject: "Seeds".into(), server, server_draft, ..Default::default() }
}

/// What the server has of [`draft`]: all of it, or an earlier subject.
fn as_here() -> Option<DraftState> {
    Some(DraftState::of(&draft(None, false, None)))
}

fn earlier() -> Option<DraftState> {
    as_here().map(|state| DraftState { subject: "Seed".into(), ..state })
}

fn place(mb: &mut Mailbox, account: Id, message: Id) {
    mb.queued.push(Queued::PlaceMessage { account, message, marker: "p".into(), copy: false, from: None, tries: 0, stored: false });
}

fn event(mb: &mut Mailbox, calendar: Id, origin: Origin) {
    mb.events.insert(500, Arc::new(Event { id: 500, calendar, origin, ..Default::default() }));
}

fn contact(mb: &mut Mailbox, folder: Id, origin: Origin) {
    mb.contacts.insert(600, Arc::new(Contact { id: 600, folder, origin, ..Default::default() }));
}

fn task(mb: &mut Mailbox, t: Task) {
    mb.tasks.insert(700, Arc::new(Task { id: 700, title: "Seeds".into(), ..t }));
}

#[test]
fn all_that_no_server_has_is_in_one_count() {
    type Make = fn(&mut Mailbox);
    let cases: [(&str, (u32, u32, u32), Make); 51] = [
        ("nothing", (0, 0, 0), |_| ()),
        ("a message to be sent", (1, 0, 0), |mb| _ = mail(mb, GRAPH, FolderKind::Outbox, Message::default())),
        ("one an account with no server holds", (1, 0, 0), |mb| _ = mail(mb, LOCAL, FolderKind::Outbox, Message::default())),
        ("one brought in here", (0, 0, 1), |mb| _ = mail(mb, LOCAL, FolderKind::Inbox, Message::default())),
        ("one of a server", (0, 0, 0), |mb| {
            let server = Some(ServerMessage { id: "m".into(), ..Default::default() });
            mail(mb, GRAPH, FolderKind::Inbox, Message { server, ..Default::default() });
        }),
        ("one of an IMAP server", (0, 0, 0), |mb| _ = mail(mb, IMAP, FolderKind::Inbox, Message { uid: 7, ..Default::default() })),
        ("a draft an IMAP server hasn't", (0, 0, 1), |mb| _ = mail(mb, IMAP, FolderKind::Drafts, Message { draft: true, ..Default::default() })),
        ("one on its way to another IMAP mailbox", (0, 1, 0), |mb| {
            let inbox = mb.folder_of_kind(IMAP, FolderKind::Inbox).unwrap();
            let folder = mb.folders.iter_mut().find(|f| f.id == inbox).unwrap();
            (folder.remote, folder.uid_validity) = ("INBOX".into(), 1);
            let message = mail(mb, IMAP, FolderKind::Deleted, Message::default());
            let to = mb.folder_of_kind(IMAP, FolderKind::Deleted).unwrap();
            mb.pending.push(Pending::Move { account: IMAP, message, from: "INBOX".into(), uid: 7, synced: None, to });
        }),
        ("a draft to go up", (0, 1, 0), |mb| _ = mail(mb, GRAPH, FolderKind::Drafts, draft(None, true, None))),
        ("a new draft the server wouldn't take", (0, 0, 1), |mb| _ = mail(mb, GRAPH, FolderKind::Drafts, draft(None, false, None))),
        ("one of an Exchange server", (0, 0, 1), |mb| _ = mail(mb, EXCHANGE, FolderKind::Drafts, draft(None, false, None))),
        ("a draft as its server has it", (0, 0, 0), |mb| _ = mail(mb, GRAPH, FolderKind::Drafts, draft(on_server("d"), false, as_here()))),
        ("a change to one the server wouldn't take", (0, 1, 0), |mb| {
            mail(mb, GRAPH, FolderKind::Drafts, draft(on_server("d"), false, earlier()));
        }),
        ("one that waits", (0, 1, 0), |mb| _ = mail(mb, GRAPH, FolderKind::Drafts, draft(on_server("d"), true, earlier()))),
        ("one of an Exchange server's, refused", (0, 1, 0), |mb| {
            mail(mb, EXCHANGE, FolderKind::Drafts, draft(on_server("d"), false, earlier()));
        }),
        ("one changed elsewhere since, still to come down", (0, 0, 0), |mb| {
            mail(mb, GRAPH, FolderKind::Drafts, Message { stale: true, ..draft(on_server("d"), false, None) });
        }),
        ("a draft written elsewhere", (0, 0, 0), |mb| {
            let server_draft = Some(ServerDraft { synced: as_here(), ..Default::default() });
            mail(mb, GRAPH, FolderKind::Drafts, Message { server_draft, ..draft(on_server("d"), false, None) });
        }),
        ("a draft to go Encrypted", (0, 0, 1), |mb| {
            let m = Message { local_only: true, encrypt: Some(true), ..draft(None, false, None) };
            mail(mb, GRAPH, FolderKind::Drafts, m);
        }),
        ("one whose clear copy the server has", (0, 1, 0), |mb| {
            mail(mb, GRAPH, FolderKind::Drafts, Message { encrypt: Some(true), ..draft(on_server("d"), true, earlier()) });
        }),
        ("a message no server was given", (0, 0, 1), |mb| _ = mail(mb, GRAPH, FolderKind::Inbox, Message::default())),
        ("one to be put on the server", (0, 1, 0), |mb| {
            mb.folders.iter_mut().find(|f| f.account == GRAPH && f.kind == FolderKind::Inbox).unwrap().server =
                Some(mailcraft_model::ServerFolder { id: "inbox".into(), ..Default::default() });
            let id = mail(mb, GRAPH, FolderKind::Inbox, Message::default());
            place(mb, GRAPH, id);
        }),
        ("one that can't be put there", (0, 0, 1), |mb| {
            let id = mail(mb, GRAPH, FolderKind::Inbox, Message { incomplete: true, ..Default::default() });
            place(mb, GRAPH, id);
        }),
        ("a copy the server is to make", (0, 1, 0), |mb| {
            let copy = mail(mb, GRAPH, FolderKind::Inbox, Message::default());
            mb.queued.push(Queued::CopyMessage { account: GRAPH, id: "m".into(), to: "f".into(), copy, marker: "c".into() });
        }),
        ("one sent, whose copy is still to be listed", (0, 0, 0), |mb| {
            mail(mb, EXCHANGE, FolderKind::Sent, Message { sent_here: true, sent_kept: true, sent_kept_by: Some(EXCHANGE), ..Default::default() });
        }),
        ("one on its way out of an account", (0, 0, 0), |mb| {
            let moving_out = Some(MovingOut { account: GRAPH, id: "m".into(), ..Default::default() });
            mail(mb, LOCAL, FolderKind::Inbox, Message { moving_out, unfetched: true, ..Default::default() });
        }),
        ("one the server moves or deleted", (0, 0, 0), |mb| {
            let server = on_server("m").map(|s| ServerMessage { gone: true, ..s });
            mail(mb, GRAPH, FolderKind::Inbox, Message { server, ..Default::default() });
        }),
        ("one put back, and gone there", (0, 0, 1), |mb| {
            let server = on_server("m").map(|s| ServerMessage { gone: true, ..s });
            mail(mb, GRAPH, FolderKind::Inbox, Message { server, returned: 2, ..Default::default() });
        }),
        ("a move the server wouldn't make", (0, 1, 0), |mb| {
            let refused_move = mb.folder_of_kind(GRAPH, FolderKind::Inbox);
            let server = on_server("m").map(|s| ServerMessage { refused_move, ..s });
            mail(mb, GRAPH, FolderKind::Inbox, Message { server, ..Default::default() });
        }),
        ("a JMAP server's message", (0, 0, 0), |mb| _ = mail(mb, JMAP, FolderKind::Inbox, Message { server: on_server("m"), ..Default::default() })),
        ("a draft a JMAP server hasn't", (0, 0, 1), |mb| _ = mail(mb, JMAP, FolderKind::Drafts, Message { draft: true, ..Default::default() })),
        ("an IMAP server's message, its number not said", (0, 0, 0), |mb| {
            let synced = Some(RemoteFlags::default());
            mail(mb, IMAP, FolderKind::Inbox, Message { synced, message_id: "a@example.org".into(), ..Default::default() });
        }),
        ("one that was no longer there to be moved", (0, 0, 1), |mb| {
            let synced = Some(RemoteFlags::default());
            mail(mb, IMAP, FolderKind::Inbox, Message { synced, vanished: true, message_id: "a@example.org".into(), ..Default::default() });
        }),
        ("an IMAP server's draft", (0, 0, 0), |mb| {
            mail(mb, IMAP, FolderKind::Drafts, Message { draft: true, uid: 7, hops_kept: true, ..Default::default() });
        }),
        ("a contact with more than its server takes", (0, 1, 0), |mb| {
            mb.accounts.iter_mut().find(|a| a.id == GRAPH).unwrap().oauth = Some(mailcraft_model::OAuth::default());
            let emails = (0..9).map(|n| Labeled { value: format!("ada{n}@example.org"), ..Default::default() }).collect();
            mb.contacts.insert(600, Arc::new(Contact { id: 600, folder: 800, origin: there("c"), emails, ..Default::default() }));
        }),
        ("an event brought in here", (0, 0, 1), |mb| event(mb, HERE, Origin::default())),
        ("an event of a server", (0, 0, 0), |mb| event(mb, THERE, there("e"))),
        ("an event of the web", (0, 0, 0), |mb| event(mb, WEB, Origin::default())),
        ("an event changed or made", (0, 1, 0), |mb| {
            event(mb, THERE, Origin { account: GRAPH, ..Default::default() });
            mb.event_changes.push(EventChange { account: GRAPH, event: 500, ..Default::default() });
        }),
        ("an event its server was never told of", (0, 0, 1), |mb| event(mb, THERE, Origin { account: GRAPH, ..Default::default() })),
        ("a contact of this phone", (0, 0, 1), |mb| contact(mb, 0, Origin::default())),
        ("a contact of a server", (0, 0, 0), |mb| contact(mb, 800, there("c"))),
        ("a contact changed or made", (0, 1, 0), |mb| {
            contact(mb, 800, Origin::default());
            mb.contact_changes.push(ContactChange { account: GRAPH, contact: 600, folder: 800, ..Default::default() });
        }),
        ("a contact whose account is gone", (0, 0, 1), |mb| contact(mb, 801, there("c"))),
        ("a to-do of this phone", (0, 0, 1), |mb| task(mb, Task::default())),
        ("a to-do kept here", (0, 0, 1), |mb| task(mb, Task { local_only: true, kept_here: true, ..Default::default() })),
        ("a to-do to be made", (0, 1, 0), |mb| task(mb, Task { origin: Origin { account: GRAPH, ..Default::default() }, ..Default::default() })),
        ("a to-do changed", (0, 1, 0), |mb| {
            task(mb, Task { origin: there("t"), synced: Some(TaskFields { title: "Seed".into(), ..Default::default() }), ..Default::default() });
        }),
        ("a to-do as its server has it", (0, 0, 0), |mb| {
            task(mb, Task { origin: there("t"), synced: Some(TaskFields { title: "Seeds".into(), ..Default::default() }), ..Default::default() });
        }),
        ("a to-do deleted", (0, 1, 0), |mb| mb.task_gone.push(TaskGone { account: GRAPH, ..Default::default() })),
        ("a note", (0, 0, 1), |mb| _ = mb.notes.insert(1, Arc::new(Note::default()))),
        ("a journal entry", (0, 0, 1), |mb| _ = mb.journal.insert(1, Arc::new(JournalEntry::default()))),
    ];
    let mut wrong = Vec::new();
    for (what, (messages, changes, only_here), make) in cases {
        let mut mb = mailbox();
        make(&mut mb);
        let (found, right) = (not_sent(&Session::new(mb)), NotSent { messages, changes, only_here });
        if found != right {
            wrong.push((what, found));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// (The commands and the answers themselves, rather than a mailbox made to look so.)
#[test]
fn a_draft_changed_here_is_counted_when_its_server_has_another() {
    let mut mb = mailbox();
    let refused = mail(&mut mb, GRAPH, FolderKind::Drafts, draft(on_server("d"), true, earlier()));
    let theirs = Message { draft: true, uid: 7, hops_kept: true, subject: "Bulbs".into(), ..Default::default() };
    let theirs = mail(&mut mb, IMAP, FolderKind::Drafts, theirs);
    let mut s = Session::new(mb);
    assert_eq!(not_sent(&s), NotSent { messages: 0, changes: 1, only_here: 0 }, "one waits, the other is the server's");

    let (ups, _) = graph_drafts::draft_changes(&s, GRAPH, 5);
    let done = DraftDone { change: ups.into_iter().find(|up| up.message == refused).unwrap(), refused: Some(400), ..Default::default() };
    assert!(graph_drafts::draft_done(&mut s.mailbox, GRAPH, &done, Default::default(), &mut Vec::new()));
    s.mailbox_changed();
    assert_eq!(account::unpushed(&s, GRAPH), 0, "no run takes it any more");
    assert_eq!(not_sent(&s), NotSent { messages: 0, changes: 1, only_here: 0 });

    s.run("mail.editDraft", &json!({ "id": theirs })).unwrap();
    s.run("compose.set", &json!({ "subject": "Spring bulbs" })).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    assert_eq!(not_sent(&s), NotSent { messages: 0, changes: 2, only_here: 0 });
}
