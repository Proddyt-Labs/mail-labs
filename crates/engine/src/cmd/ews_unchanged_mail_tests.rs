// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Send/Receive that finds nothing new leaves the mailbox as it is, so that nothing is written
//! for it. An Exchange server gives a new sync state with every answer, also when nothing changed,
//! and goes on answering for the older ones: a mailbox opened again with an older one reads a
//! little again, and neither misses mail nor has any twice. Whole runs, against
//! `mailcraft-ews`'s stand-in giving a new state each time, and pieces made by hand.

use std::sync::atomic::AtomicBool;

use mailcraft_ews::standin::{AUTHORIZATION, StandIn, block_on};
use mailcraft_ews::{Client, Secret, sync_mail};
use mailcraft_model::Mailbox;
use mailcraft_model::sync::{
    ChangeOutcome, EwsFolderDeltas, EwsMessagePage, FolderChange, FolderChangeDone, GraphFolder, GraphMessage, ServerMessage,
};
use serde_json::json;

use super::*;

const ME: &str = "ada@example.org";
const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";
const NOW: i64 = 1_760_000_000;

fn account(mailbox: Mailbox) -> (Session, Id) {
    let mut s = Session::at(mailbox, NOW, 0);
    let added = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap();
    (s, added["id"].as_u64().unwrap())
}

/// A server that gives a new state with every answer, with two messages in the Inbox and one in a
/// folder of the owner's; and a mailbox that has read them.
fn read_in() -> (StandIn, Session, Id) {
    let standin = StandIn::new();
    {
        let mut state = standin.state();
        state.fresh_states = true;
        state.deliver("inbox", "Kickoff", false);
        state.deliver("inbox", "Budget", true);
        let projects = state.add_folder("Projects");
        state.deliver(&projects, "Apollo", true);
    }
    let (mut s, account) = account(Mailbox::with_local_account("", ""));
    // (The server is asked twice whether it has an online archive, and both answers are kept.)
    for _ in 0..3 {
        run(&mut s, &standin, account, false);
    }
    assert_eq!(subjects(&s), ["Apollo", "Budget", "Kickoff"]);
    s.dirty = false;
    (standin, s, account)
}

/// One Send/Receive of the mail, to its end, each piece taken in as it comes.
fn run(s: &mut Session, standin: &StandIn, account: Id, light: bool) {
    let mut request = ews_mail_request(s, account, light).unwrap();
    // (The calendars and contacts that come after the mail are saved for reasons of their own.)
    request.directory = None;
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let mut pieces = Vec::new();
    block_on(sync_mail(&client, standin, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece| pieces.push(piece)));
    assert!(pieces.iter().any(|piece| !piece.pages.is_empty()), "the run read folders");
    for piece in pieces {
        let said = apply_ews_mail(s, piece).unwrap();
        assert_eq!(said["errors"], json!([]));
    }
}

fn subjects(s: &Session) -> Vec<&str> {
    let mut subjects: Vec<&str> = s.mailbox.messages.values().map(|m| m.subject.as_str()).collect();
    subjects.sort_unstable();
    subjects
}

/// Where each folder of the account goes on from, and the folder list.
fn states(s: &Session, account: Id) -> Vec<String> {
    let list = s.mailbox.account(account).unwrap().ews.as_ref().unwrap().hierarchy.clone();
    let folders = s.mailbox.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref()).map(|f| f.sync_state.clone());
    std::iter::once(list).chain(folders).collect()
}

/// Whether taking `piece` in marked the mailbox changed (a host saves by `rev`).
fn marks(s: &mut Session, piece: EwsMailResult) -> bool {
    s.dirty = false;
    let rev = s.rev();
    apply_ews_mail(s, piece).unwrap();
    assert_eq!(s.dirty, s.rev() != rev);
    s.dirty
}

/// A mailbox file in a folder of its own, gone with it.
struct Disk(std::path::PathBuf);

impl Disk {
    fn new(name: &str) -> Disk {
        let dir = std::env::temp_dir().join(format!("mailcraft-ews-unchanged-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Disk(dir)
    }

    fn save(&self, s: &mut Session) {
        crate::store::save(&self.0.join("mailbox.mailcraft"), &s.mailbox).unwrap();
        s.dirty = false;
    }

    /// The program started again: the mailbox as the file has it.
    fn open(&self) -> Session {
        Session::at(crate::store::open(&self.0.join("mailbox.mailcraft")).unwrap().mailbox, NOW, 0)
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_run_that_finds_nothing_new_leaves_nothing_to_save() {
    let (standin, mut s, account) = read_in();
    for light in [false, true, false] {
        let (rev, before) = (s.rev(), states(&s, account));
        run(&mut s, &standin, account, light);
        assert_eq!((s.rev(), s.dirty), (rev, false), "light: {light}");
        // The newest states are gone on from all the same: a server that forgets old ones, one day,
        // isn't asked for one from long ago while the program runs.
        assert_ne!(states(&s, account), before, "light: {light}");
    }
}

#[test]
fn whatever_a_run_brings_is_saved_with_where_it_goes_on_from() {
    let (standin, mut s, account) = read_in();
    let disk = Disk::new("brought");
    disk.save(&mut s);
    let kickoff = standin.state().items.iter().find(|i| i.subject == "Kickoff").unwrap().id.clone();
    let budget = standin.state().items.iter().find(|i| i.subject == "Budget").unwrap().id.clone();
    let changes: [(&str, &dyn Fn()); 5] = [
        ("new mail", &|| {
            standin.state().deliver("inbox", "Agenda", false);
        }),
        ("a read mark", &|| {
            standin.state().set_read(&kickoff, true);
        }),
        ("a deletion", &|| {
            standin.state().remove(&budget);
        }),
        ("a new folder", &|| {
            standin.state().add_folder("Travel");
        }),
        ("mail in it", &|| {
            let travel = standin.state().folders.iter().find(|f| f.name == "Travel").unwrap().id.clone();
            standin.state().deliver(&travel, "Tickets", true);
        }),
    ];
    for (what, change) in changes {
        change();
        run(&mut s, &standin, account, false);
        assert!(s.dirty, "{what} is saved");
        disk.save(&mut s);
        let again = disk.open();
        assert_eq!(states(&again, account), states(&s, account), "{what}: with the states that go on from it");
        assert_eq!(again.mailbox.messages, s.mailbox.messages, "{what}");
        // (The next run asks the conversation of mail that came, #795: that is saved too.)
        run(&mut s, &standin, account, false);
        disk.save(&mut s);
        run(&mut s, &standin, account, false);
        assert!(!s.dirty, "after {what}, nothing new");
    }
    assert_eq!(subjects(&s), ["Agenda", "Apollo", "Kickoff", "Tickets"]);
}

#[test]
fn a_mailbox_opened_again_goes_on_from_older_states_and_neither_misses_nor_doubles_mail() {
    let (standin, mut s, account) = read_in();
    let disk = Disk::new("older");
    disk.save(&mut s);
    // Runs that found nothing, and wrote nothing.
    for _ in 0..4 {
        run(&mut s, &standin, account, false);
    }
    assert!(!s.dirty);
    // The program ends there; mail comes and goes meanwhile, and it is started again.
    let newest = states(&s, account);
    drop(s);
    {
        let mut state = standin.state();
        state.deliver("inbox", "Agenda", false);
        let budget = state.items.iter().find(|i| i.subject == "Budget").unwrap().id.clone();
        state.remove(&budget);
    }
    let mut s = disk.open();
    assert_ne!(states(&s, account), newest, "the file has older states than the last run gave");
    standin.state().requests.clear();
    run(&mut s, &standin, account, false);
    assert_eq!(subjects(&s), ["Agenda", "Apollo", "Kickoff"]);
    assert!(s.dirty, "what it brought is saved");
    // Only what is new was read: one page a folder, none from its start.
    let read = standin.state().requests.iter().filter(|asked| asked.operation == "SyncFolderItems").count();
    let folders = s.mailbox.folders.iter().filter(|f| f.account == account && f.server.is_some()).count();
    assert_eq!(read, folders);
    // And again, with nothing new since (but for the conversation of the mail that came, #795).
    run(&mut s, &standin, account, false);
    disk.save(&mut s);
    let mut s = disk.open();
    run(&mut s, &standin, account, false);
    assert_eq!(subjects(&s), ["Agenda", "Apollo", "Kickoff"]);
    assert!(!s.dirty);
}

#[test]
fn a_server_that_no_longer_knows_the_older_states_is_read_afresh_and_that_is_saved() {
    let (standin, mut s, account) = read_in();
    let disk = Disk::new("forgotten");
    disk.save(&mut s);
    run(&mut s, &standin, account, false);
    standin.state().forget_sync_states();
    let mut s = disk.open();
    run(&mut s, &standin, account, false);
    assert_eq!(subjects(&s), ["Apollo", "Budget", "Kickoff"], "each once");
    assert!(s.dirty);
    disk.save(&mut s);
    assert_eq!(states(&disk.open(), account), states(&s, account));
}

// Pieces made by hand, for what a stand-in's run doesn't come to.

fn mail(id: &str) -> GraphMessage {
    GraphMessage { server: ServerMessage { id: id.into(), ..Default::default() }, subject: id.into(), received: NOW, ..Default::default() }
}

fn piece(account: Id) -> EwsMailResult {
    EwsMailResult { account, email: ME.into(), url: URL.into(), partial: true, ..Default::default() }
}

fn page(from: &str, state: &str, last: bool, messages: Vec<GraphMessage>) -> EwsMessagePage {
    EwsMessagePage { folder: "F1".into(), afresh: from.is_empty(), from: from.into(), state: state.into(), last, messages, ..Default::default() }
}

fn pages(account: Id, pages: Vec<EwsMessagePage>) -> EwsMailResult {
    EwsMailResult { pages, ..piece(account) }
}

fn list(account: Id, state: &str, deltas: EwsFolderDeltas) -> EwsMailResult {
    EwsMailResult { folders: Some(deltas), hierarchy: state.into(), ..piece(account) }
}

fn inbox() -> GraphFolder {
    GraphFolder { id: "F1".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() }
}

/// An account whose Inbox, `F1`, is known and not read yet.
fn listed() -> (Session, Id) {
    let (mut s, account) = account(Mailbox::with_local_account("", ""));
    assert!(marks(&mut s, list(account, "H1", EwsFolderDeltas { changed: vec![inbox()], afresh: true, ..Default::default() })));
    (s, account)
}

#[test]
fn an_empty_page_is_saved_until_the_folder_has_been_read_to_its_end() {
    let (mut s, account) = listed();
    // The first read of an empty folder: that it was read is kept.
    assert!(marks(&mut s, pages(account, vec![page("", "S1", true, vec![])])));
    assert!(!marks(&mut s, pages(account, vec![page("S1", "S2", true, vec![])])));
    // One with more to come is followed by one that goes on from it, and both are taken in.
    assert!(marks(&mut s, pages(account, vec![page("S2", "S3", false, vec![])])));
    assert!(marks(&mut s, pages(account, vec![page("S3", "S4", true, vec![mail("A1")])])));
    assert_eq!(subjects(&s), ["A1"]);
    // And an empty one that ends such a read.
    assert!(marks(&mut s, pages(account, vec![page("S4", "S5", false, vec![mail("A2")])])));
    assert!(marks(&mut s, pages(account, vec![page("S5", "S6", true, vec![])])));
    assert!(!marks(&mut s, pages(account, vec![page("S6", "S7", true, vec![])])));
    assert_eq!(states(&s, account), ["H1", "S7"]);
}

#[test]
fn one_folder_with_something_new_among_others_with_nothing_is_saved() {
    let (mut s, account) = listed();
    assert!(marks(&mut s, pages(account, vec![page("", "S1", true, vec![])])));
    assert!(marks(&mut s, pages(account, vec![page("S1", "S2", true, vec![]), page("S2", "S3", true, vec![mail("A1")])])));
}

#[test]
fn a_page_that_does_not_follow_is_still_left_out() {
    let (mut s, account) = listed();
    assert!(marks(&mut s, pages(account, vec![page("", "S1", true, vec![])])));
    let _ = marks(&mut s, pages(account, vec![page("S9", "S10", true, vec![])]));
    assert_eq!(states(&s, account), ["H1", "S1"]);
}

#[test]
fn the_folder_list_is_saved_when_it_brought_something() {
    let (mut s, account) = listed();
    // Nothing, and the server's empty Outbox left out as in every run.
    let nothing = || EwsFolderDeltas { deleted: vec!["OUT".into()], left_out: vec!["OUT".into()], ..Default::default() };
    assert!(!marks(&mut s, list(account, "H2", nothing())));
    assert_eq!(states(&s, account)[0], "H2");
    // A folder as it is here already; one that isn't here; all of it; the server's own folders
    // told apart, by one that is here and by one that is missing.
    assert!(marks(&mut s, list(account, "H3", EwsFolderDeltas { changed: vec![inbox()], ..nothing() })));
    assert!(marks(&mut s, list(account, "H4", EwsFolderDeltas { deleted: vec!["F9".into()], ..Default::default() })));
    assert!(marks(&mut s, list(account, "H5", EwsFolderDeltas { changed: vec![inbox()], afresh: true, ..Default::default() })));
    let own = |ids: &[&str]| EwsFolderDeltas { well_known: ids.iter().map(|id| (*id).to_owned()).collect(), ..Default::default() };
    assert!(marks(&mut s, list(account, "H6", own(&["F1"]))));
    assert!(!marks(&mut s, list(account, "H7", own(&["F1"]))));
    assert!(marks(&mut s, list(account, "H8", own(&["F1", "F2"]))));
    assert_eq!(states(&s, account)[0], "", "read afresh next time");
}

#[test]
fn a_change_the_server_refused_is_saved_as_done_with() {
    let (mut s, account) = listed();
    s.mailbox.queued.push(mailcraft_model::Queued::DeleteFolder { account, id: "F7".into(), shown: Default::default() });
    let change = FolderChange::Delete { id: "F7".into(), shown: Default::default() };
    let done = FolderChangeDone { change, outcome: ChangeOutcome::Refused { why: "no".into() } };
    assert!(marks(&mut s, EwsMailResult { changes: vec![done], ..piece(account) }));
    assert!(s.mailbox.queued.is_empty());
}

#[test]
fn a_whole_run_that_finds_nothing_saves_that_a_message_put_back_is_one_run_nearer_to_any_other() {
    let (standin, mut s, account) = read_in();
    let put_back = s.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
    s.mailbox.message_mut(put_back).unwrap().returned = 2;
    for left in [1, 0] {
        s.dirty = false;
        run(&mut s, &standin, account, false);
        assert_eq!((s.mailbox.message(put_back).unwrap().returned, s.dirty), (left, true));
    }
    s.dirty = false;
    run(&mut s, &standin, account, false);
    assert!(!s.dirty);
}
