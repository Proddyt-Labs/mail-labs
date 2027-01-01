// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snooze (#949) when a server's mail comes down afresh: an IMAP server that numbers its folders
//! anew, Microsoft Graph and an Exchange server that list a folder afresh or give folders and
//! messages new ids, and a device that lists only part of its mail. What waits goes on waiting, and
//! comes back at its time, once. (A switch from IMAP to Graph: `graph_switch_tests`.)

use mailcraft_model::sync::{
    EwsFolderDeltas, EwsMailResult, EwsMessagePage, FolderDelta, FolderListing, GraphFolder, GraphMailResult, GraphMessage, MessagePage, RemoteFlags,
    ServerMessage, SyncResult,
};
use mailcraft_model::{Address, FolderKind, Id, KeptSnooze, Message, Pending, ServerFolder, Snooze};
use serde_json::json;

use super::account::apply_sync;
use super::ews_mail::up_tests::{folder_at, piece, setup as ews_setup, took};
use super::graph_down;
use super::graph_mail::apply_graph_mail;
use super::graph_up::tests::{NOW, setup as graph_setup};
use crate::{Clock, Session};

fn at(s: &mut Session, now: i64) {
    s.clock = Clock { now: Some(now), offset: Some(0), zone: None };
}

/// Whether the one message with `subject` waits in the Snoozed folder until `until`.
fn waits(s: &Session, account: Id, subject: &str, until: i64) -> bool {
    let found: Vec<&Message> = s.mailbox.messages.values().map(|m| &**m).filter(|m| m.subject == subject).collect();
    let [m] = found[..] else { panic!("{} of {subject}", found.len()) };
    Some(m.folder) == s.mailbox.snoozed_folder(account) && m.snooze.is_some_and(|z| z.waiting() && z.until == until)
}

/// At its time the message with `subject` is back in the Inbox, unread, and never comes again.
fn comes_back_once(s: &mut Session, account: Id, subject: &str, until: i64) {
    at(s, until - 1);
    assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([]), "not before its time");
    at(s, until);
    let m = s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id;
    assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([m]));
    let here = s.mailbox.message(m).unwrap();
    assert_eq!((Some(here.folder), here.read), (s.mailbox.folder_of_kind(account, FolderKind::Inbox), false));
    at(s, until + 100);
    assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([]), "once");
}

fn mail(uid: u32, subject: &str, id: &str) -> Message {
    Message { uid, subject: subject.into(), message_id: id.into(), date: 100, from: Address::new("Zoe", "zoe@example.org"), ..Default::default() }
}

fn delta(id: Option<Id>, remote: &str, validity: u32, new: Vec<Message>) -> FolderDelta {
    let kind = if remote == "INBOX" { FolderKind::Inbox } else { FolderKind::Custom };
    let uid_seen = new.iter().map(|m| m.uid).max().unwrap_or(0);
    FolderDelta { id, remote: remote.into(), kind, uid_validity: validity, uid_seen, new, complete: true, ..Default::default() }
}

/// An IMAP account with `inbox` in its Inbox, whose first message is snoozed until `NOW + 600`, on
/// the server too (UID 1 of Snoozed).
fn imap(inbox: Vec<Message>) -> (Session, Id, Id, Id) {
    let mut s = Session::empty();
    let servers = json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    apply_sync(&mut s, SyncResult { account, folders: vec![delta(None, "INBOX", 7, inbox)], ..Default::default() }).unwrap();
    at(&mut s, NOW);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let m = s.mailbox.messages_in(inbox).map(|m| m.id).min().unwrap();
    s.run("mail.snooze", &json!({"ids": [m], "until": NOW + 600})).unwrap();
    let snoozed = s.mailbox.snoozed_folder(account).unwrap();
    s.mailbox.pending.clear();
    let f = s.mailbox.folder_mut(snoozed).unwrap();
    (f.remote, f.uid_validity, f.uid_seen, f.whole) = ("Snoozed".into(), 3, 1, Some(true));
    let m = s.mailbox.message_mut(m).unwrap();
    (m.uid, m.synced) = (1, Some(RemoteFlags { uid: 1, ..Default::default() }));
    (s, account, inbox, snoozed)
}

#[test]
fn an_imap_server_that_numbers_the_snoozed_folder_anew_keeps_the_return_time() {
    // (By its Message-ID, or without one as the same mail by its date and people.)
    for id in ["kickoff@mail.example", ""] {
        let (mut s, account, _, snoozed) = imap(vec![mail(5, "Kickoff", id)]);
        let anew = delta(Some(snoozed), "Snoozed", 4, vec![mail(21, "Kickoff", id)]);
        let said = apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
        assert!(waits(&s, account, "Kickoff", NOW + 600), "{id:?}");
        assert_eq!(said["errors"], json!([]), "nothing was lost, so nothing is said");
        assert_eq!(s.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().uid, 21);
        comes_back_once(&mut s, account, "Kickoff", NOW + 600);
    }
}

#[test]
fn another_mail_with_the_same_message_id_does_not_take_a_snoozed_messages_place() {
    let id = "kickoff@mail.example";
    let (mut s, account, _, snoozed) = imap(vec![mail(5, "Kickoff", id)]);
    let anew = delta(Some(snoozed), "Snoozed", 4, vec![mail(21, "Something else", id), mail(22, "Kickoff", id)]);
    apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
    assert!(waits(&s, account, "Kickoff", NOW + 600));
    let uid = |subject: &str| s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.uid).collect::<Vec<_>>();
    assert_eq!((uid("Kickoff"), uid("Something else")), (vec![22], vec![21]));
    // (Alone, it is no copy of the snoozed message either.)
    let (mut s, account, _, snoozed) = imap(vec![mail(5, "Kickoff", id)]);
    let anew = delta(Some(snoozed), "Snoozed", 4, vec![mail(21, "Something else", id)]);
    apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
    assert!(s.mailbox.messages.values().any(|m| m.subject == "Something else" && m.uid == 21 && m.snooze.is_none()));
}

#[test]
fn a_whole_imap_account_numbered_anew_brings_nothing_back_early_and_a_reply_after_it_does() {
    let reply =
        |uid: u32, subject: &str| Message { in_reply_to: "kickoff@mail.example".into(), ..mail(uid, subject, &format!("{subject}@mail.example")) };
    let (mut s, account, inbox, snoozed) = imap(vec![mail(5, "Kickoff", "kickoff@mail.example"), reply(6, "An old reply")]);
    let folders = vec![
        delta(Some(inbox), "INBOX", 8, vec![reply(31, "An old reply")]),
        delta(Some(snoozed), "Snoozed", 4, vec![mail(21, "Kickoff", "kickoff@mail.example")]),
    ];
    apply_sync(&mut s, SyncResult { account, folders, ..Default::default() }).unwrap();
    assert!(waits(&s, account, "Kickoff", NOW + 600), "the old reply is no news");
    // Nor in the next run, which brings nothing.
    apply_sync(&mut s, SyncResult { account, folders: vec![delta(Some(inbox), "INBOX", 8, vec![])], ..Default::default() }).unwrap();
    assert!(waits(&s, account, "Kickoff", NOW + 600));
    let new = delta(Some(inbox), "INBOX", 8, vec![reply(32, "A new reply")]);
    apply_sync(&mut s, SyncResult { account, folders: vec![new], ..Default::default() }).unwrap();
    assert!(!waits(&s, account, "Kickoff", NOW + 600), "a reply brings it back at once");
}

fn there(id: &str, folder: &str, subject: &str) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: folder.into(), change_key: "CK".into(), ..Default::default() },
        message_id: format!("{subject}@example.org"),
        subject: subject.into(),
        from: Address::new("Zoe", "zoe@example.org"),
        sent: 900,
        received: 1_000,
        ..Default::default()
    }
}

/// A Microsoft account whose message waits in Snoozed (`F-sn`) on the server until `NOW + 600`.
fn graph() -> (Session, Id, Id) {
    let (mut s, account, m, _) = graph_setup();
    let here = s.mailbox.message_mut(m).unwrap();
    (here.message_id, here.date, here.from) = ("Invoice 42@example.org".into(), 900, Address::new("Zoe", "zoe@example.org"));
    s.run("mail.snooze", &json!({"ids": [m], "until": NOW + 600})).unwrap();
    let snoozed = s.mailbox.snoozed_folder(account).unwrap();
    let server =
        ServerFolder { id: "F-sn".into(), name: "Snoozed".into(), delta: "D1".into(), caught_up: true, round_ended: true, ..Default::default() };
    s.mailbox.folder_mut(snoozed).unwrap().server = Some(server);
    s.mailbox.message_mut(m).unwrap().server.as_mut().unwrap().folder = "F-sn".into();
    s.mailbox_changed();
    (s, account, m)
}

fn graph_piece(account: Id) -> GraphMailResult {
    GraphMailResult { account, email: "owner@example.org".into(), ..Default::default() }
}

fn afresh(folder: &str, messages: Vec<GraphMessage>) -> MessagePage {
    MessagePage { folder: folder.into(), messages, link: "D2".into(), caught_up: true, afresh: true, ..Default::default() }
}

#[test]
fn graph_listing_the_snoozed_folder_afresh_keeps_the_return_time_whatever_the_ids() {
    for id in ["M-1", "M-new"] {
        let (mut s, account, _) = graph();
        let pages = vec![afresh("F-sn", vec![there(id, "F-sn", "Invoice 42")])];
        apply_graph_mail(&mut s, GraphMailResult { pages, whole: true, ..graph_piece(account) }).unwrap();
        assert!(waits(&s, account, "Invoice 42", NOW + 600), "{id}");
        comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
    }
}

#[test]
fn graph_giving_the_snoozed_folder_a_new_id_keeps_the_return_time() {
    for id in ["M-1", "M-new"] {
        let (mut s, account, _) = graph();
        let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
        let folders = vec![
            folder("F-in", "Inbox", FolderKind::Inbox),
            folder("F-ar", "Archive", FolderKind::Archive),
            folder("F-de", "Deleted Items", FolderKind::Deleted),
            folder("F-sn2", "Snoozed", FolderKind::Custom),
        ];
        let listing = Some(FolderListing { folders, complete: true });
        apply_graph_mail(&mut s, GraphMailResult { listing, partial: true, ..graph_piece(account) }).unwrap();
        let pages = vec![afresh("F-sn2", vec![there(id, "F-sn2", "Invoice 42")])];
        apply_graph_mail(&mut s, GraphMailResult { pages, whole: true, ..graph_piece(account) }).unwrap();
        assert!(waits(&s, account, "Invoice 42", NOW + 600), "{id}");
        comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
    }
}

#[test]
fn a_snoozed_message_older_than_a_device_lists_stays() {
    let (mut s, account, m) = graph();
    let here = s.mailbox.message_mut(m).unwrap();
    here.received = NOW - 90 * 86_400;
    here.server.as_mut().unwrap().gone = true;
    graph_down::sweep(&mut s.mailbox, account, Some(NOW - 30 * 86_400), &mut graph_down::Down::default());
    assert!(waits(&s, account, "Invoice 42", NOW + 600));
}

/// The server gives the Snoozed folder a new id, and then its mail comes down.
fn graph_new_ids(account: Id) -> [GraphMailResult; 2] {
    let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
    let folders = vec![
        folder("F-in", "Inbox", FolderKind::Inbox),
        folder("F-ar", "Archive", FolderKind::Archive),
        folder("F-de", "Deleted Items", FolderKind::Deleted),
        folder("F-sn2", "Snoozed", FolderKind::Custom),
    ];
    let listing = Some(FolderListing { folders, complete: true });
    let pages = vec![afresh("F-sn2", vec![there("M-new", "F-sn2", "Invoice 42")])];
    [GraphMailResult { listing, partial: true, ..graph_piece(account) }, GraphMailResult { pages, whole: true, ..graph_piece(account) }]
}

#[test]
fn mail_that_comes_back_as_it_was_uses_up_the_time_kept_for_it() {
    // (Listed under the id it had, in the new Snoozed folder or in another one.)
    for folder in ["F-sn2", "F-ar"] {
        let (mut s, account, m) = graph();
        let [folders, mut mail] = graph_new_ids(account);
        apply_graph_mail(&mut s, folders).unwrap();
        assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept.len(), 1);
        mail.pages = vec![afresh(folder, vec![there("M-1", folder, "Invoice 42")])];
        apply_graph_mail(&mut s, mail).unwrap();
        assert!(s.mailbox.message(m).is_some(), "the same message");
        assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, []);
        assert_eq!(s.mailbox.message(m).unwrap().snooze.is_some(), folder == "F-sn2");
    }
}

#[test]
fn mail_that_came_back_while_its_folder_is_read_afresh_is_told_of_once() {
    let (mut s, account, m) = graph();
    // The listing has started, and the message's page is still to come.
    s.mailbox.message_mut(m).unwrap().server.as_mut().unwrap().gone = true;
    at(&mut s, NOW + 600);
    assert_eq!(s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([m]));
    assert_eq!(crate::arrivals::returned(&s.mailbox, &[m]).len(), 1);
    // (Its move back hasn't reached the server, which lists it in Snoozed under a new id.)
    let page = MessagePage { afresh: false, ..afresh("F-sn", vec![there("M-new", "F-sn", "Invoice 42")]) };
    apply_graph_mail(&mut s, GraphMailResult { pages: vec![page], partial: true, ..graph_piece(account) }).unwrap();
    let back = s.run("mail.returnDue", &json!({})).unwrap();
    let [ref again] = back["returned"].as_array().unwrap()[..] else { panic!("{back}") };
    let again = again.as_u64().unwrap();
    assert_ne!(again, m);
    assert!(crate::arrivals::returned(&s.mailbox, &[again]).is_empty(), "the owner was told");
    assert!(!s.mailbox.message(m).unwrap().came_back(), "one of the two is on top");
}

#[test]
fn an_undo_after_the_server_gave_its_folders_new_ids_strands_nothing() {
    // (Undone once the mail is down, and between the folder list and the mail.)
    for between in [false, true] {
        let (mut s, account, _) = graph();
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let server = ServerMessage { id: "M-2".into(), folder: "F-in".into(), ..Default::default() };
        let other = Message { account, folder: inbox, subject: "Other".into(), server: Some(server), ..Default::default() };
        let other = s.mailbox.add_message(other).unwrap();
        s.mailbox_changed();
        s.run("mail.flag", &json!({"id": other})).unwrap();
        let [folders, mail] = graph_new_ids(account);
        let mut asks = None;
        apply_graph_mail(&mut s, folders).unwrap();
        if between {
            asks = s.undo_reverts(false);
            s.run("edit.undo", &json!({})).unwrap();
        }
        apply_graph_mail(&mut s, mail).unwrap();
        if !between {
            asks = s.undo_reverts(false);
            s.run("edit.undo", &json!({})).unwrap();
        }
        assert_eq!(s.mailbox.message(other).unwrap().flag, mailcraft_model::FlagStatus::None);
        assert!(waits(&s, account, "Invoice 42", NOW + 600), "between: {between}");
        comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
        assert_ne!(asks, Some(crate::agent::Class::Accounts), "where snoozed mail waits is no change of the accounts");
    }
}

#[test]
fn a_kept_time_whose_mail_never_comes_is_let_go_a_year_past_it() {
    let (mut s, account, _) = graph();
    let snoozed = s.mailbox.snoozed_folder(account).unwrap();
    let year = 366 * 86_400;
    let kept =
        |until| KeptSnooze { message_id: format!("{until}@example.org"), snooze: Snooze { until, ..Default::default() }, ..Default::default() };
    let long = [NOW - year - 1, NOW - year + 1].map(kept);
    s.mailbox.account_mut(account).unwrap().snoozes_kept = long.to_vec();
    // (Not while the folder is still being read: its mail may be on its way.)
    s.mailbox.folder_mut(snoozed).unwrap().server.as_mut().unwrap().caught_up = false;
    apply_graph_mail(&mut s, graph_piece(account)).unwrap();
    assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, long);
    s.mailbox.folder_mut(snoozed).unwrap().server.as_mut().unwrap().caught_up = true;
    apply_graph_mail(&mut s, graph_piece(account)).unwrap();
    assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, long[1..]);
}

/// An Exchange server account whose "Kickoff" waits in Snoozed (`FS`) on the server.
fn ews() -> (Session, Id, i64) {
    let (mut s, account, a, _) = ews_setup();
    let now = s.now();
    at(&mut s, now);
    s.run("mail.snooze", &json!({"ids": [a], "until": now + 600})).unwrap();
    let listed = EwsFolderDeltas { changed: vec![folder_at("FS", "Snoozed")], ..Default::default() };
    took(&mut s, account, EwsMailResult { folders: Some(listed), hierarchy: "H2".into(), partial: true, ..piece(account) });
    s.mailbox.message_mut(a).unwrap().server.as_mut().unwrap().folder = "FS".into();
    s.mailbox_changed();
    (s, account, now + 600)
}

fn ews_afresh(folder: &str, id: &str) -> EwsMessagePage {
    let kickoff = GraphMessage { message_id: "A1@example.org".into(), ..there(id, folder, "Kickoff") };
    EwsMessagePage { folder: folder.into(), messages: vec![kickoff], afresh: true, last: true, state: "S9".into(), ..Default::default() }
}

#[test]
fn an_exchange_server_reading_the_snoozed_folder_afresh_keeps_the_return_time_whatever_the_ids() {
    for id in ["A1", "A1-new"] {
        let (mut s, account, until) = ews();
        took(&mut s, account, EwsMailResult { pages: vec![ews_afresh("FS", id)], whole: true, ..piece(account) });
        assert!(waits(&s, account, "Kickoff", until), "{id}");
        comes_back_once(&mut s, account, "Kickoff", until);
    }
}

#[test]
fn an_exchange_server_giving_its_folders_new_ids_keeps_the_return_time() {
    // (With mail only this computer has in Snoozed, the folder stays and the server's is taken for
    // it; without, it goes and the server's is a new one here.)
    for only_here in [false, true] {
        let (mut s, account, until) = ews();
        if only_here {
            let folder = s.mailbox.snoozed_folder(account).unwrap();
            s.mailbox.add_message(Message { account, folder, subject: "Kept here".into(), ..Default::default() }).unwrap();
        }
        let named = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
        let changed = vec![
            named("G1", "Inbox", FolderKind::Inbox),
            named("G2", "Sent Items", FolderKind::Sent),
            named("G3", "Drafts", FolderKind::Drafts),
            named("G4", "Deleted Items", FolderKind::Deleted),
            named("GS", "Snoozed", FolderKind::Custom),
        ];
        let listed = EwsFolderDeltas { changed, afresh: true, ..Default::default() };
        took(&mut s, account, EwsMailResult { folders: Some(listed), hierarchy: "H9".into(), partial: true, ..piece(account) });
        took(&mut s, account, EwsMailResult { pages: vec![ews_afresh("GS", "Z1")], whole: true, ..piece(account) });
        assert!(waits(&s, account, "Kickoff", until), "only here: {only_here}");
        comes_back_once(&mut s, account, "Kickoff", until);
    }
}

/// Other mail that has the Message-ID of `graph`'s snoozed message, in Snoozed on the server.
fn impostor(folder: &str) -> GraphMessage {
    GraphMessage { message_id: "Invoice 42@example.org".into(), ..there("M-x", folder, "Something else") }
}

#[test]
fn mail_that_only_shares_the_message_id_takes_no_return_time() {
    // (The snoozed message listed under the id it had or a new one, in a new Snoozed folder or the
    // one there was, after the other mail or in a later piece.)
    for id in ["M-1", "M-new"] {
        for (moved, later) in [(false, false), (false, true), (true, false), (true, true)] {
            let (mut s, account, _) = graph();
            let folder = if moved { "F-sn2" } else { "F-sn" };
            if moved {
                let [folders, _] = graph_new_ids(account);
                apply_graph_mail(&mut s, folders).unwrap();
            }
            let own = there(id, folder, "Invoice 42");
            let pages = if later {
                vec![
                    MessagePage { caught_up: false, ..afresh(folder, vec![impostor(folder)]) },
                    MessagePage { afresh: false, ..afresh(folder, vec![own]) },
                ]
            } else {
                vec![afresh(folder, vec![impostor(folder), own])]
            };
            for page in pages {
                let whole = page.caught_up;
                apply_graph_mail(&mut s, GraphMailResult { pages: vec![page], whole, partial: !whole, ..graph_piece(account) }).unwrap();
            }
            let what = format!("{id}, moved {moved}, later {later}");
            assert!(waits(&s, account, "Invoice 42", NOW + 600), "{what}");
            assert!(s.mailbox.messages.values().any(|m| m.subject == "Something else" && m.snooze.is_none()), "{what}");
            assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, [], "{what}");
            comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
        }
    }
}

#[test]
fn a_message_the_server_tells_differently_now_takes_its_time_up_once_all_is_read() {
    // (A switch reads the headers another way than the server lists them: the Message-ID is all
    // there is to go by, and nothing else has it.)
    for moved in [false, true] {
        let (mut s, account, _) = graph();
        let folder = if moved { "F-sn2" } else { "F-sn" };
        if moved {
            let [folders, _] = graph_new_ids(account);
            apply_graph_mail(&mut s, folders).unwrap();
        }
        let told = GraphMessage { sent: 901, ..there("M-new", folder, "Invoice 42") };
        apply_graph_mail(&mut s, GraphMailResult { pages: vec![afresh(folder, vec![told])], whole: true, ..graph_piece(account) }).unwrap();
        assert!(waits(&s, account, "Invoice 42", NOW + 600), "moved: {moved}");
        assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, []);
        comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
    }
}

#[test]
fn an_imap_message_without_a_date_is_known_by_its_message_id_and_people() {
    let id = "kickoff@mail.example";
    let undated = |uid, subject: &str| Message { date: 0, ..mail(uid, subject, id) };
    let (mut s, account, _, snoozed) = imap(vec![undated(5, "Kickoff")]);
    let anew = delta(Some(snoozed), "Snoozed", 4, vec![undated(21, "Something else"), undated(22, "Kickoff")]);
    apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
    assert!(waits(&s, account, "Kickoff", NOW + 600));
    let uid = |subject: &str| s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.uid).collect::<Vec<_>>();
    assert_eq!((uid("Kickoff"), uid("Something else")), (vec![22], vec![21]));
    comes_back_once(&mut s, account, "Kickoff", NOW + 600);
}

#[test]
fn a_twin_with_a_message_id_of_its_own_takes_no_return_time() {
    // (Sent at the same second to the same people, about the same: a program's two notices.)
    let (mut s, account, _, snoozed) = imap(vec![mail(5, "Kickoff", "one@mail.example")]);
    let anew = delta(Some(snoozed), "Snoozed", 4, vec![mail(21, "Kickoff", "two@mail.example"), mail(22, "Kickoff", "one@mail.example")]);
    apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
    let mut found: Vec<_> = s.mailbox.messages.values().map(|m| (m.uid, m.message_id.as_str(), m.snooze.map(|z| z.until))).collect();
    found.sort_unstable();
    assert_eq!(found, [(21, "two@mail.example", None), (22, "one@mail.example", Some(NOW + 600))]);
}

#[test]
fn a_return_not_yet_on_the_imap_server_is_still_made_for_mail_without_a_date() {
    let undated = |uid| Message { date: 0, ..mail(uid, "Kickoff", "kickoff@mail.example") };
    let (mut s, account, inbox, snoozed) = imap(vec![undated(5)]);
    at(&mut s, NOW + 600);
    s.run("mail.returnDue", &json!({})).unwrap();
    let anew = delta(Some(snoozed), "Snoozed", 4, vec![undated(21)]);
    apply_sync(&mut s, SyncResult { account, folders: vec![anew], ..Default::default() }).unwrap();
    let all: Vec<_> = s.mailbox.messages.values().map(|m| m.folder).collect();
    assert_eq!(all, [inbox], "one message, back in the Inbox");
    assert!(matches!(&s.mailbox.pending[..], [Pending::Move { uid: 21, to, .. }] if *to == inbox), "{:?}", s.mailbox.pending);
}

#[test]
fn undated_mail_whose_snooze_has_not_gone_up_is_no_new_mail_when_the_inbox_is_numbered_anew() {
    let undated = |uid| Message { date: 0, ..mail(uid, "Kickoff", "kickoff@mail.example") };
    let (mut s, account, inbox, snoozed) = imap(vec![mail(5, "Other", "other@mail.example"), undated(6)]);
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    let rule = json!({"name": "K", "account": account, "server": false, "conditions": [{"type": "subjectContains", "value": "Kickoff"}], "actions": [{"type": "moveTo", "value": archive}]});
    s.run("rules.add", &rule).unwrap();
    let m = s.mailbox.messages.values().find(|m| m.subject == "Kickoff").unwrap().id;
    s.run("mail.snooze", &json!({"ids": [m], "until": NOW + 600})).unwrap();
    apply_sync(&mut s, SyncResult { account, folders: vec![delta(Some(inbox), "INBOX", 8, vec![undated(31)])], ..Default::default() }).unwrap();
    assert!(waits(&s, account, "Kickoff", NOW + 600), "one, and it waits");
    assert!(matches!(&s.mailbox.pending[..], [Pending::Move { uid: 31, to, .. }] if *to == snoozed), "{:?}", s.mailbox.pending);
}

/// `graph` with its message told of as sent a second later than it was, and other mail with its
/// Message-ID first when `with_other`: every folder is read by it.
fn told_otherwise(s: &mut Session, account: Id, moved: bool, with_other: bool) {
    let folder = if moved { "F-sn2" } else { "F-sn" };
    if moved {
        let [folders, _] = graph_new_ids(account);
        apply_graph_mail(s, folders).unwrap();
    }
    let own = GraphMessage { sent: 901, ..there("M-new", folder, "Invoice 42") };
    let all = if with_other { vec![impostor(folder), own] } else { vec![own] };
    apply_graph_mail(s, GraphMailResult { pages: vec![afresh(folder, all)], partial: true, ..graph_piece(account) }).unwrap();
}

#[test]
fn a_time_taken_up_at_the_runs_end_is_saved() {
    let (mut s, account, _) = graph();
    told_otherwise(&mut s, account, true, false);
    let snoozed = |s: &Session| s.mailbox.messages.values().any(|m| m.snooze.is_some());
    assert!(!snoozed(&s));
    // (As after a switch: the old message is gone for good, and its time alone is kept.)
    s.mailbox.forget_gone_with_folders(account);
    s.dirty = false;
    let rev = s.rev();
    apply_graph_mail(&mut s, GraphMailResult { whole: true, ..graph_piece(account) }).unwrap();
    assert!(snoozed(&s));
    assert!(s.dirty && s.rev() != rev);
}

#[test]
fn a_message_id_two_messages_have_hands_on_no_time_and_loses_none() {
    for moved in [false, true] {
        let (mut s, account, _) = graph();
        told_otherwise(&mut s, account, moved, true);
        let said = apply_graph_mail(&mut s, GraphMailResult { whole: true, ..graph_piece(account) }).unwrap();
        assert!(s.mailbox.messages.values().all(|m| m.snooze.is_none()), "moved: {moved}");
        // The owner hears of it, once.
        let lines = said["said"].as_array().cloned().unwrap_or_default();
        assert!(
            matches!(&lines[..], [line] if line.as_str().unwrap().ends_with("Move it back yourself; you can then snooze it again.")),
            "moved: {moved}: {said}"
        );
        assert_eq!(said["errors"], json!(lines));
        let saved = serde_json::to_string(&s.mailbox).unwrap();
        s.mailbox = serde_json::from_str(&saved).unwrap();
        let again = apply_graph_mail(&mut s, GraphMailResult { whole: true, ..graph_piece(account) }).unwrap();
        assert!(again["said"].is_null(), "moved: {moved}: {again}");
        assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept.iter().map(|k| k.snooze.until).collect::<Vec<_>>(), [NOW + 600]);
        // The other one goes: whose time it is is plain now.
        let folder = if moved { "F-sn2" } else { "F-sn" };
        let own = GraphMessage { sent: 901, ..there("M-new", folder, "Invoice 42") };
        apply_graph_mail(&mut s, GraphMailResult { pages: vec![afresh(folder, vec![own])], whole: true, ..graph_piece(account) }).unwrap();
        assert!(waits(&s, account, "Invoice 42", NOW + 600), "moved: {moved}");
        assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept, []);
        comes_back_once(&mut s, account, "Invoice 42", NOW + 600);
    }
}

#[test]
fn a_time_kept_since_a_switch_that_is_unclear_is_told_of_once_too() {
    let (mut s, account, _) = graph();
    told_otherwise(&mut s, account, true, true);
    // (The old message is gone for good, and its time alone is kept.)
    s.mailbox.forget_gone_with_folders(account);
    assert_eq!(s.mailbox.account(account).unwrap().snoozes_kept.len(), 1);
    let mut whole = || apply_graph_mail(&mut s, GraphMailResult { whole: true, ..graph_piece(account) }).unwrap();
    assert_eq!(whole()["said"].as_array().map(Vec::len), Some(1));
    assert!(whole()["said"].is_null());
}

#[test]
fn a_second_unclear_time_of_a_message_id_told_of_is_noted_in_the_saved_mailbox() {
    let (mut s, account, _) = graph();
    told_otherwise(&mut s, account, true, true);
    s.mailbox.forget_gone_with_folders(account);
    let whole = |s: &mut Session| apply_graph_mail(s, GraphMailResult { whole: true, ..graph_piece(account) }).unwrap();
    assert_eq!(whole(&mut s)["said"].as_array().map(Vec::len), Some(1));
    // (The same message was snoozed to another time too.)
    let kept = &mut s.mailbox.account_mut(account).unwrap().snoozes_kept;
    let mut more = kept[0].clone();
    (more.told, more.snooze.until) = (false, more.snooze.until + 60);
    kept.push(more);
    s.dirty = false;
    let rev = s.rev();
    assert!(whole(&mut s)["said"].is_null(), "told of already");
    assert!(s.mailbox.account(account).unwrap().snoozes_kept.iter().all(|k| k.told));
    assert!(s.dirty && s.rev() != rev, "it is saved");
}

#[test]
fn a_snooze_refused_for_a_message_says_why_with_no_time_given() {
    let (mut s, _, m) = graph();
    s.mailbox.message_mut(m).unwrap().draft = true;
    let why = s.run("mail.snooze", &json!({"ids": [m]})).unwrap_err().to_string();
    assert!(why.contains("a message being written"), "{why}");
}
