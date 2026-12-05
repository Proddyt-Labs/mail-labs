// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folders made here whose mail a run put on an IMAP server, and whose answer was never kept (the
//! program closed): the next runs, taken in piece by piece as the app takes them, find the
//! mailboxes that run made and tie the waiting folders to them (#2036). Never a second folder for
//! the same mailbox, with the mail here twice and the first folder waiting for good. Against the
//! in-process fake IMAP server; every message is invented and nothing leaves this machine.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{SyncTotals, apply_sync, apply_sync_part, sync_request};
use mailcraft_model::{Address, Body, FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

const PASSWORD: &str = "hunter2";
/// Friday 2027-01-15 08:00 UTC.
const NOW: i64 = 1_800_000_000;

fn mailbox(raw: &str, flags: &str, uid_validity: u32) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages: Vec::new(), refuse_open: false, next_uid: 0 }
}

/// A message on the server.
fn on_server(uid: u32, subject: &str) -> FakeMessage {
    let body = format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe body of {subject}.\r\n",
        subject.to_lowercase()
    );
    FakeMessage { uid, flags: "\\Seen".into(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body: body.into_bytes(), claimed_size: None }
}

/// A server whose levels are parted by `.`, as the reporter's (`Clients.Acme`).
fn dotted() -> ImapWorld {
    ImapWorld { delimiter: Some('.'), ..world() }
}

fn world() -> ImapWorld {
    ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        can_move: true,
        uidplus: true,
        mailboxes: vec![mailbox("INBOX", "\\HasNoChildren", 11), mailbox("Trash", "\\HasNoChildren \\Trash", 12)],
        ..Default::default()
    }
}

fn servers(imap: &FakeImap) -> Value {
    json!({
        "email": "ada@example.org", "displayName": "Ada",
        "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
        "outgoing": {"host": "127.0.0.1", "port": 1, "security": "none"},
    })
}

/// One Send/Receive taken in as the app takes it: piece by piece, in the order they come. The
/// problems it said.
fn run_in_pieces(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let mut pieces = Vec::new();
    mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| pieces.push(piece));
    let mut totals = SyncTotals::default();
    let mut said = Vec::new();
    for piece in pieces {
        said.extend(piece.errors.clone());
        apply_sync_part(s, &mut totals, piece).unwrap();
    }
    assert!(s.mailbox.clone().repair().is_empty());
    said
}

/// One Send/Receive taken in whole.
fn run_whole(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let result = mailcraft_net::sync(&request);
    let said = result.errors.clone();
    apply_sync(s, result).unwrap();
    said
}

/// A message on this computer, in folder `folder` of the local account.
fn local(s: &mut Session, folder: Id, subject: &str) -> Id {
    let m = Message {
        folder,
        subject: subject.into(),
        message_id: format!("{}@example.org", subject.to_lowercase()),
        from: Address::new("Bob", "bob@example.org"),
        read: true,
        date: NOW - 7_200,
        received: NOW - 7_000,
        body: Body { text: format!("All of {subject}."), html: None },
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

struct Rig {
    imap: FakeImap,
    s: Session,
    account: Id,
    /// The folder of the local account mail is moved from.
    kept: Id,
}

impl Rig {
    /// The IMAP account read once, and a folder of the local account.
    fn new() -> Rig {
        Rig::with(world())
    }

    /// The same, against a server of its own.
    fn with(world: ImapWorld) -> Rig {
        let imap = Fake::imap(world);
        let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
        let account = s.run("account.add", &servers(&imap)).unwrap()["id"].as_u64().unwrap();
        assert_eq!(run_in_pieces(&mut s, account), Vec::<String>::new());
        let local_account = s.mailbox.local_account();
        let kept = s.mailbox.add_folder(local_account, None, "Kept").unwrap();
        Rig { imap, s, account, kept }
    }

    /// A folder made here under `parent`.
    fn made_here(&mut self, parent: Id, name: &str) -> Id {
        self.s.run("folder.new", &json!({"parent": parent, "name": name})).unwrap()["id"].as_u64().unwrap()
    }

    /// A folder made here at the top of the account.
    fn made_at_top(&mut self, name: &str) -> Id {
        self.s.run("folder.new", &json!({"parent": null, "account": self.account, "name": name})).unwrap()["id"].as_u64().unwrap()
    }

    /// A message from the local account moved into `folder`.
    fn moved_into(&mut self, folder: Id, subject: &str) -> Id {
        let id = local(&mut self.s, self.kept, subject);
        self.s.run("mail.move", &json!({"ids": [id], "folder": folder})).unwrap();
        id
    }

    /// A run that puts what waits on the server, after which the program closes before what it
    /// brought back is kept: the mailbox file is as it was before it.
    fn lost_run(&mut self) {
        let saved = serde_json::to_value(&self.s.mailbox).unwrap();
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let _lost = mailcraft_net::sync(&request);
        self.s = Session::at(serde_json::from_value::<Mailbox>(saved).unwrap(), NOW, 0);
    }

    fn inbox(&self) -> Id {
        self.s.mailbox.folder_of_kind(self.account, FolderKind::Inbox).unwrap()
    }

    /// The account's folders that follow server mailbox `remote`.
    fn following(&self, remote: &str) -> Vec<Id> {
        self.s.mailbox.folders.iter().filter(|f| f.account == self.account && f.remote == remote).map(|f| f.id).collect()
    }

    /// How many messages here have that subject, and the UIDs they have.
    fn here(&self, subject: &str) -> Vec<u32> {
        self.s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.uid).collect()
    }

    /// The subjects the server has in a mailbox.
    fn on_server(&self, raw: &str) -> usize {
        self.imap.world().mailbox(raw).messages.len()
    }
}

#[test]
fn the_mailbox_a_lost_run_made_is_the_waiting_folders_and_its_mail_is_here_once() {
    let mut r = Rig::new();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Acme"), 1);
    assert_eq!(r.s.mailbox.folder(acme).map(|f| f.remote.clone()), Some(String::new()));
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Acme"), [acme]);
        assert_eq!(r.here("Report"), [1]);
    }
    // And what is moved there afterwards goes up, as into any folder the server has.
    r.moved_into(acme, "Second");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.on_server("INBOX/Acme"), 2);
    assert_eq!(r.here("Second").len(), 1);
    assert_eq!(r.following("INBOX/Acme"), [acme]);
}

#[test]
fn a_folder_under_another_made_here_is_tied_by_its_whole_path() {
    // As reported on #2036: "Clients" and "Acme" under it, both made here, mail only in "Acme".
    // The run makes `INBOX/Clients/Acme` alone, and the server lists no `INBOX/Clients`.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Clients/Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
        assert_eq!(r.s.mailbox.folder(acme).and_then(|f| f.parent), Some(clients));
        assert_eq!(r.s.mailbox.folders.len(), folders, "no folder is made for it beside the one waiting");
        assert_eq!(r.here("Report"), [1]);
    }
}

/// A guard rather than a regression test: taken in whole (`sync` + `apply_sync`, as the other
/// end-to-end tests take a run), `created` is applied before the list, and this was right before
/// #2036 too. It keeps the whole-run path from drifting apart from the piece-by-piece one.
#[test]
fn taken_in_whole_the_same_run_ties_the_same_folder() {
    let mut r = Rig::new();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(run_whole(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Acme"), [acme]);
    assert_eq!(r.here("Report"), [1]);
}

#[test]
fn as_reported_folders_at_the_top_of_a_server_that_parts_levels_with_dots() {
    let mut r = Rig::with(dotted());
    let clients = r.made_at_top("Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("Clients.Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("Clients.Acme"), [acme]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
        assert_eq!(r.here("Report"), [1]);
    }
}

#[test]
fn a_folder_at_the_top_is_tied_under_the_servers_personal_prefix() {
    // cPanel and Courier keep everything under `INBOX.` (RFC 2342): a folder made at the top here
    // is `INBOX.Acme` there.
    let mut world = dotted();
    world.namespace = Some(("INBOX.".into(), ".".into()));
    world.mailboxes = vec![mailbox("INBOX", "\\HasChildren", 11), mailbox("INBOX.Trash", "\\HasNoChildren \\Trash", 12)];
    let mut r = Rig::with(world);
    let acme = r.made_at_top("Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX.Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX.Acme"), [acme]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
        assert_eq!(r.here("Report"), [1]);
    }
}

#[test]
fn a_name_with_the_delimiter_in_it_is_tied_as_the_server_made_it() {
    // The level `J. Smith` can't hold the `.` that parts the levels: the server makes `J_ Smith`.
    let mut r = Rig::with(dotted());
    let smith = r.made_at_top("J. Smith");
    r.moved_into(smith, "Report");
    r.lost_run();
    assert_eq!(r.on_server("J_ Smith"), 1);
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("J_ Smith"), [smith]);
    assert_eq!(r.here("Report"), [1]);
}

#[test]
fn mail_moved_within_the_account_into_a_folder_made_here_is_there_once() {
    let mut world = world();
    world.mailboxes[0].messages = vec![on_server(1, "Hello")];
    let mut r = Rig::with(world);
    let hello = r.s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.s.run("mail.move", &json!({"ids": [hello], "folder": acme})).unwrap();
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Acme"), 1);
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Acme"), [acme]);
        let copies: Vec<Id> = r.s.mailbox.messages.values().filter(|m| m.subject == "Hello").map(|m| m.folder).collect();
        assert_eq!(copies, [acme]);
    }
}

#[test]
fn the_owners_own_folder_is_never_tied_to_the_level_that_holds_others_folders() {
    // The owner's folder "shared", made here at the top, waits for its mail to go up; then
    // another user shares a folder with the account, under `shared/`, a level the server lists as
    // no mailbox. That level is not the owner's folder.
    let mut world = world();
    world.namespace = Some((String::new(), "/".into()));
    world.namespace_others = "((\"shared/\" \"/\")) NIL".into();
    let mut r = Rig::with(world);
    let own = r.made_at_top("shared");
    r.moved_into(own, "Report");
    r.imap.world().mailboxes.push(mailbox("shared", "\\Noselect \\HasChildren", 0));
    r.imap.world().mailboxes.push(mailbox("shared/alice/Projects", "\\HasNoChildren", 31));
    run_in_pieces(&mut r.s, r.account);
    let folder = r.s.mailbox.folder(own).unwrap();
    assert_eq!((folder.remote.as_str(), folder.holds_only), ("", false));
    assert_eq!(r.here("Report"), [0]);
}

#[test]
fn a_parent_made_here_is_tied_to_the_level_a_server_lists_as_a_mailbox_of_its_own() {
    // A server that makes the levels above a new mailbox as mailboxes of their own, as RFC 3501
    // says it should (6.3.3): `INBOX/Clients` is there to open as well as `INBOX/Clients/Acme`.
    // It is the mailbox of "Clients" here, not a new folder's; mail moved into "Clients" afterwards
    // goes up into it.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    let folders = r.s.mailbox.folders.len();
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Clients"), [clients]);
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    assert_eq!(r.s.mailbox.folders.len(), folders, "no folder is made for either beside the ones waiting");
    r.moved_into(clients, "Brief");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.on_server("INBOX/Clients"), 1);
    assert_eq!(r.following("INBOX/Clients"), [clients]);
}

#[test]
fn a_parent_here_with_mail_of_its_own_is_never_tied_for_its_level() {
    // The same, but "Clients" holds a message that isn't waiting to go up: no level the run made
    // stands for such a folder, and it is left as it was.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    local(&mut r.s, clients, "Kept here");
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(clients).map(|f| f.remote.clone()), Some(String::new()));
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    assert_eq!(r.s.mailbox.messages.values().filter(|m| m.subject == "Kept here").map(|m| m.folder).collect::<Vec<_>>(), [clients]);
    // The level has a folder of its own here, as before.
    assert_eq!(r.following("INBOX/Clients").len(), 1);
}

#[test]
fn a_level_above_two_parents_made_here_is_tied_all_the_way_up() {
    // "Clients" › "Sub" › "Acme", all made here; the server lists `INBOX/Clients` and
    // `INBOX/Clients/Sub` as mailboxes of their own too.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let sub = r.made_here(clients, "Sub");
    let acme = r.made_here(sub, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients/Sub", "\\HasChildren", 42));
    let folders = r.s.mailbox.folders.len();
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(
        (r.following("INBOX/Clients"), r.following("INBOX/Clients/Sub"), r.following("INBOX/Clients/Sub/Acme")),
        (vec![clients], vec![sub], vec![acme])
    );
    assert_eq!(r.s.mailbox.folders.len(), folders);
}

#[test]
fn a_big_import_into_a_tree_ties_the_parent_whose_mail_is_still_to_go_up() {
    // No run cut off: more mail is moved into "Acme" than a run puts on the server (`MAX_PLACES`),
    // and a message into "Clients" after it. The first run makes `INBOX/Clients/Acme`, and the
    // server then lists `INBOX/Clients` too, before the run that would make it for "Clients".
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    for n in 0..401 {
        r.moved_into(acme, &format!("Part {n}"));
    }
    r.moved_into(clients, "Brief");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    let folders = r.s.mailbox.folders.len();
    for _ in 0..4 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Clients"), [clients]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
    }
    assert_eq!((r.on_server("INBOX/Clients/Acme"), r.on_server("INBOX/Clients")), (401, 1));
}

#[test]
fn a_parent_here_of_another_name_is_never_tied_to_the_level_its_child_lies_under() {
    // `Work/Acme` lies under a level the server lists as no mailbox, so "Acme" is at the top here;
    // the owner moves it into a new, empty folder "Projects" (a move here isn't made on the
    // server). Later another program makes `Work` a mailbox with mail in it. "Projects" is not
    // `Work`: the trees differ, and nothing is tied.
    let mut world = world();
    world.mailboxes.push(mailbox("Work", "\\Noselect \\HasChildren", 0));
    world.mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Plan")], ..mailbox("Work/Acme", "\\HasNoChildren", 51) });
    let mut r = Rig::with(world);
    let acme = r.following("Work/Acme")[0];
    let projects = r.made_at_top("Projects");
    r.s.run("folder.move", &json!({"id": acme, "parent": projects})).unwrap();
    {
        let mut world = r.imap.world();
        let work = world.mailboxes.iter_mut().find(|m| m.raw == "Work").unwrap();
        (work.flags, work.uid_validity, work.messages) = ("\\HasChildren".into(), 52, vec![on_server(1, "Agenda")]);
    }
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(projects).map(|f| f.remote.clone()), Some(String::new()));
    let work = r.following("Work");
    assert_eq!(work.len(), 1);
    assert_ne!(work[0], projects);
    let agenda: Vec<Id> = r.s.mailbox.messages.values().filter(|m| m.subject == "Agenda").map(|m| m.folder).collect();
    assert_eq!(agenda, work);
}

#[test]
fn a_child_moved_under_a_new_parent_after_its_mailbox_was_made_ties_nothing_above_it() {
    // On a server that parts levels with `.`: "Clients" › "Acme" made here, and its mailbox made
    // by a run as usual. The owner then makes "Old" in "Clients" and moves "Acme" into it, and
    // the server lists `Clients` as a mailbox. "Old" is not `Clients`.
    let mut r = Rig::with(dotted());
    let clients = r.made_at_top("Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("Clients.Acme"), [acme]);
    let old = r.made_here(clients, "Old");
    r.s.run("folder.move", &json!({"id": acme, "parent": old})).unwrap();
    r.imap.world().mailboxes.push(mailbox("Clients", "\\HasChildren", 41));
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(old).map(|f| f.remote.clone()), Some(String::new()));
    assert!(!r.following("Clients").contains(&old));
}
