// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail to keep offline for IMAP accounts (#653): older mail goes back to its headers and
//! preview, is fetched whole again by its UID, and is never moved or copied as what is here of it.

use mailcraft_model::sync::{GraphFetchResult, GraphFetched, ImapFetchKey};
use mailcraft_model::{Body, FolderKind, Id, KeepOffline, MAX_IMAP_MESSAGE, Mailbox, Message};
use serde_json::json;

use crate::Session;

/// 2027-01-15.
const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

/// A session at [`NOW`] with an IMAP account keeping `keep`, whose Inbox follows the server's
/// `INBOX` (UIDVALIDITY 7) and holds a message whole received each of `days_ago`, by UID from 1.
fn aged(keep: &str, days_ago: &[i64]) -> (Session, Id, Vec<Id>) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let account =
        s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": keep})).unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = s.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.uid_validity) = ("INBOX".into(), 7);
    let ids = days_ago
        .iter()
        .zip(1u32..)
        .map(|(d, uid)| {
            let body = Body { text: format!("Received {d} days ago. ").repeat(100), html: None };
            // (The Message-ID `mime` writes: a message fetched is the one that was listed.)
            let m = Message {
                account,
                folder: inbox,
                uid,
                received: NOW - d * DAY,
                subject: format!("Day {d}"),
                message_id: "<x@example.org>".into(),
                body,
                ..Default::default()
            };
            s.mailbox.add_message(m).unwrap()
        })
        .collect();
    (s, account, ids)
}

fn mime(subject: &str) -> Vec<u8> {
    format!("From: Bob <bob@example.org>\r\nSubject: {subject}\r\nMessage-ID: <x@example.org>\r\n\r\nThe whole of {subject}, fetched again.\r\n")
        .into_bytes()
}

fn key(uid: u32) -> String {
    ImapFetchKey { remote: "INBOX".into(), uid_validity: 7, uid }.write()
}

#[test]
fn an_imap_account_keeps_a_year_and_older_mail_goes_back_to_its_preview() {
    let (mut s, account, ids) = aged("12m", &[1, 400]);
    assert_eq!(s.mailbox.keep_offline_of(account), KeepOffline::Months12);
    let size = s.run("account.offlineSize", &json!({"account": account, "keepOffline": "1m"})).unwrap();
    assert_eq!(size["messages"], 1);
    let said = s.run("account.thinOffline", &json!({"account": account})).unwrap();
    assert_eq!(said["thinned"], 1, "{said}");
    let (recent, old) = (s.mailbox.message(ids[0]).unwrap(), s.mailbox.message(ids[1]).unwrap());
    assert!(!recent.unfetched && recent.body.text.len() > 1_000);
    assert!(old.unfetched && old.body.text.starts_with("Received 400 days ago.") && old.body.text.chars().count() <= 256, "{:?}", old.body.text);
    // Where it is and what the server knows it by stay.
    assert_eq!((old.uid, old.subject.as_str()), (2, "Day 400"));
    assert!(s.mailbox.fetchable(old));
}

#[test]
fn a_message_fetched_by_its_uid_is_whole_again() {
    let (mut s, account, ids) = aged("1m", &[1, 400, 500]);
    s.run("account.thinOffline", &json!({})).unwrap();
    // Opened: that one is asked for at once, by mailbox, validity and UID.
    let asked = s.run("sync.imapFetchRequest", &json!({"account": account, "message": ids[1]})).unwrap();
    assert_eq!(asked["ids"], json!([key(2)]));
    assert_eq!(asked["account"]["email"], "ada@mail.example");
    assert!(asked.get("background").is_none());
    // A message that is whole here is not asked for.
    assert_eq!(s.run("sync.imapFetchRequest", &json!({"account": account, "message": ids[0]})).unwrap()["ids"], json!([]));
    // Outside the window, the background leaves them for when they are opened.
    assert_eq!(s.run("sync.imapFetchRequest", &json!({"account": account})).unwrap()["ids"], json!([]));
    let result = GraphFetchResult {
        account,
        email: "ada@mail.example".into(),
        fetched: vec![GraphFetched { id: key(2), mime: mime("Day 400") }],
        ..Default::default()
    };
    let said = s.run("sync.applyImapFetch", &json!({"result": result})).unwrap();
    assert_eq!(said["fetched"], 1, "{said}");
    let m = s.mailbox.message(ids[1]).unwrap();
    assert!(!m.unfetched && m.body.text.contains("fetched again"));
    assert_eq!((m.uid, m.folder), (2, s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap()));
    // Opened this session, it stays whole until the mailbox is opened again.
    assert_eq!(s.run("account.thinOffline", &json!({})).unwrap()["thinned"], 0);
    assert!(s.mailbox.message(ids[2]).unwrap().unfetched);
}

#[test]
fn a_longer_window_fetches_the_newly_covered_mail_newest_first() {
    let (mut s, account, _) = aged("1m", &[1, 400, 500, 3_000]);
    s.run("account.thinOffline", &json!({})).unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": "2y"})).unwrap();
    let asked = s.run("sync.imapFetchRequest", &json!({"account": account})).unwrap();
    assert_eq!(asked["ids"], json!([key(2), key(3)]));
    assert_eq!(asked["background"], true);
    // A message refused this session is passed over.
    let result = GraphFetchResult { account, email: "ada@mail.example".into(), failed: vec![key(2)], ..Default::default() };
    s.run("sync.applyImapFetch", &json!({"result": result})).unwrap();
    assert_eq!(s.run("sync.imapFetchRequest", &json!({"account": account})).unwrap()["ids"], json!([key(3)]));
    // Nor one gone from the server meanwhile: the next Send/Receive takes it away here.
    let result = GraphFetchResult { account, email: "ada@mail.example".into(), missing: vec![key(3)], ..Default::default() };
    s.run("sync.applyImapFetch", &json!({"result": result})).unwrap();
    assert_eq!(s.run("sync.imapFetchRequest", &json!({"account": account})).unwrap()["ids"], json!([]));
}

#[test]
fn what_came_for_another_mailbox_or_another_account_is_not_taken_in() {
    let (mut s, account, ids) = aged("1m", &[400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    // Numbered anew since it was asked for: the UID is another message's.
    let stale = ImapFetchKey { remote: "INBOX".into(), uid_validity: 6, uid: 1 }.write();
    let result = GraphFetchResult {
        account,
        email: "ada@mail.example".into(),
        fetched: vec![GraphFetched { id: stale, mime: mime("Other") }],
        ..Default::default()
    };
    assert_eq!(s.run("sync.applyImapFetch", &json!({"result": result})).unwrap()["fetched"], 0);
    assert!(s.mailbox.message(ids[0]).unwrap().unfetched);
    let result = GraphFetchResult {
        account,
        email: "someone@else.example".into(),
        fetched: vec![GraphFetched { id: key(1), mime: mime("Other") }],
        ..Default::default()
    };
    assert!(s.run("sync.applyImapFetch", &json!({"result": result})).is_err());
    assert!(s.mailbox.message(ids[0]).unwrap().unfetched);
}

#[test]
fn a_preview_only_imap_message_is_neither_moved_nor_copied_out_of_its_account() {
    let (mut s, account, ids) = aged("1m", &[400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    let local = s.run("account.add", &json!({"email": "here@mail.example"})).unwrap()["id"].as_u64().unwrap();
    let local_inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    let moved = s.run("mail.move", &json!({"id": ids[0], "folder": local_inbox}));
    assert!(moved.unwrap_err().to_string().contains("isn't downloaded yet"));
    let copied = s.run("mail.copy", &json!({"id": ids[0], "folder": local_inbox}));
    assert!(copied.unwrap_err().to_string().contains("isn't downloaded yet"));
    // Nor into another IMAP account: the server's copy, the whole of it, is not to be deleted.
    let other =
        s.run("account.add", &json!({"email": "bea@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let other_inbox = s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(other_inbox).unwrap().remote = "INBOX".into();
    let moved = s.run("mail.move", &json!({"id": ids[0], "folder": other_inbox}));
    assert!(moved.unwrap_err().to_string().contains("isn't downloaded yet"));
    assert!(s.mailbox.pending.is_empty() && s.mailbox.queued.is_empty());
    assert_eq!(s.mailbox.message(ids[0]).unwrap().folder, s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap());
    // Within its account it moves, as the server is told.
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    s.mailbox.folder_mut(archive).unwrap().remote = "Archive".into();
    s.run("mail.move", &json!({"id": ids[0], "folder": archive})).unwrap();
    assert_eq!(s.mailbox.message(ids[0]).unwrap().folder, archive);
    assert_eq!(s.mailbox.pending.len(), 1);
}

/// What an Outbox sends is the message, never the preview of one (#653): a message that was
/// thinned to its headers and preview can't be moved or copied into the IMAP Outbox, can't be
/// sent again from it, and is left out of what a Send/Receive sends.
#[test]
fn a_preview_is_not_sent_as_the_message() {
    use mailcraft_model::MOVED_INTO_OUTBOX;
    let (mut s, account, ids) = aged("1m", &[1, 400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    let (recent, old) = (ids[0], ids[1]);
    assert!(s.mailbox.message(old).unwrap().unfetched && !s.mailbox.message(recent).unwrap().unfetched);
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    let sent = |s: &Session| super::account::sync_request(s, account).unwrap().outbox.iter().map(|m| m.id).collect::<Vec<_>>();
    // Not into the Outbox, by a move or a copy.
    for command in ["mail.move", "mail.copy"] {
        let refused = s.run(command, &json!({"ids": [old], "folder": outbox})).unwrap_err();
        assert!(refused.to_string().contains("isn't downloaded yet"), "{command}: {refused}");
    }
    assert_eq!(s.mailbox.messages_in(outbox).count(), 0);
    assert!(s.mailbox.pending.is_empty() && s.mailbox.queued.is_empty());
    // A whole one still goes, is held, and goes with Send Again.
    s.run("mail.move", &json!({"ids": [recent], "folder": outbox})).unwrap();
    assert_eq!(s.mailbox.message(recent).unwrap().held, MOVED_INTO_OUTBOX);
    assert!(sent(&s).is_empty());
    s.run("mail.sendAgain", &json!({"id": recent})).unwrap();
    assert_eq!(sent(&s), vec![recent]);

    // One that got there some other way (a file from before, a listing) isn't sent again
    // either, nor sent by a run that is told of nothing else.
    let m = s.mailbox.message_mut(old).unwrap();
    (m.folder, m.held) = (outbox, MOVED_INTO_OUTBOX.to_string());
    let refused = s.run("mail.sendAgain", &json!({"id": old})).unwrap_err();
    assert!(refused.to_string().contains("isn't downloaded yet"), "{refused}");
    s.mailbox.message_mut(old).unwrap().held.clear();
    assert_eq!(sent(&s), vec![recent], "a preview is not asked to be sent");
}

#[test]
fn imap_accounts_from_before_keep_all_their_mail_when_the_mailbox_opens() {
    let (mut s, account, ids) = aged("12m", &[400]);
    // A mailbox made by this version keeps the window chosen in it.
    super::file::after_opening(&mut s);
    assert_eq!(s.mailbox.keep_offline_of(account), KeepOffline::Months12);
    // As a file from before reads.
    s.mailbox.imap_windowed = false;
    let after = super::file::after_opening(&mut s);
    assert_eq!(after.fetched_again(), 0);
    assert_eq!(s.mailbox.keep_offline_of(account), KeepOffline::All);
    assert_eq!(s.run("account.thinOffline", &json!({})).unwrap()["thinned"], 0);
    assert!(!s.mailbox.message(ids[0]).unwrap().unfetched);
    // Once: a window chosen after it is kept.
    s.run("account.edit", &json!({"id": account, "keepOffline": "1m"})).unwrap();
    super::file::after_opening(&mut s);
    assert_eq!(s.mailbox.keep_offline_of(account), KeepOffline::Month1);
}

#[test]
fn mail_that_came_as_its_start_is_kept_as_its_headers_and_preview() {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    let (mut s, account, _) = aged("1m", &[]);
    // What a synchronisation asks for: the window, by when mail arrived.
    let asked = super::account::sync_request(&s, account).unwrap();
    assert_eq!(asked.keep_since, KeepOffline::Month1.since(NOW));
    let start = Message {
        uid: 9,
        subject: "Old".into(),
        received: NOW - 400 * DAY,
        unfetched: true,
        attachments_on_server: true,
        body: Body { text: "The start of a long letter. ".repeat(500), html: None },
        ..Default::default()
    };
    let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 9, new: vec![start], ..Default::default() };
    let result = SyncResult { account, email: "ada@mail.example".into(), folders: vec![delta], ..Default::default() };
    super::account::apply_sync(&mut s, result).unwrap();
    let m = s.mailbox.messages.values().find(|m| m.subject == "Old").unwrap();
    assert!(m.unfetched && m.has_attachments());
    assert!(
        m.body.text.starts_with("The start of a long letter.") && m.body.text.chars().count() <= mailcraft_model::PREVIEW_CHARS + 1,
        "{}",
        m.body.text.len()
    );
    assert_eq!(s.mailbox.imap_key(m), Some(ImapFetchKey { remote: "INBOX".into(), uid_validity: 7, uid: 9 }));
    // Opened, it is asked for by its UID.
    let id = m.id;
    assert_eq!(s.run("sync.imapFetchRequest", &json!({"account": account, "message": id})).unwrap()["ids"], json!([key(9)]));
}

#[test]
fn mail_of_a_mailbox_the_server_no_longer_lists_keeps_its_text() {
    use mailcraft_model::sync::{ListedFolder, SyncResult};
    let (mut s, account, ids) = aged("1m", &[400]);
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    // A mailbox another program deletes or renames on the server.
    let projects = s.mailbox.add_folder(account, None, "Projects").unwrap();
    s.mailbox.folder_mut(projects).unwrap().remote = "Projects".into();
    let body = Body { text: "Received 400 days ago. ".repeat(100), html: None };
    let old = Message { account, folder: projects, uid: 3, received: NOW - 400 * DAY, subject: "Kept".into(), body, ..Default::default() };
    let kept = s.mailbox.add_message(old).unwrap();
    let listing = |names: &[&str], all: bool| SyncResult {
        account,
        email: "ada@mail.example".into(),
        listed: names.iter().map(|n| ListedFolder { remote: (*n).into(), name: (*n).into(), ..Default::default() }).collect(),
        listed_all: all,
        ..Default::default()
    };
    // Listed to its end without it: not the server's any more.
    super::account::apply_sync(&mut s, listing(&["INBOX"], true)).unwrap();
    assert!(s.mailbox.folder(projects).unwrap().unlisted && !s.mailbox.folder(inbox).unwrap().unlisted);
    s.run("account.thinOffline", &json!({"account": account})).unwrap();
    assert!(s.mailbox.message(ids[0]).unwrap().unfetched, "the Inbox's old mail goes back to its preview");
    let m = s.mailbox.message(kept).unwrap();
    assert!(!m.unfetched && m.body.text.len() > 1_000, "what is here may be all there is of it");
    // A listing cut short says nothing of what it leaves out.
    super::account::apply_sync(&mut s, listing(&["INBOX"], false)).unwrap();
    assert!(s.mailbox.folder(projects).unwrap().unlisted);
    // Named again: the server's, as before.
    super::account::apply_sync(&mut s, listing(&["INBOX", "Projects"], false)).unwrap();
    assert!(!s.mailbox.folder(projects).unwrap().unlisted);
    s.run("account.thinOffline", &json!({"account": account})).unwrap();
    assert!(s.mailbox.message(kept).unwrap().unfetched);
}

#[test]
fn a_rule_that_cant_move_a_preview_out_of_its_account_says_so_once() {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    let (mut s, account, _) = aged("1m", &[]);
    let local = s.run("account.add", &json!({"email": "here@mail.example"})).unwrap()["id"].as_u64().unwrap();
    let local_inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    let rule = json!({"name": "To here", "account": account, "server": false, "conditions": [{"type": "subjectContains", "value": "Old"}], "actions": [{"type": "moveTo", "value": local_inbox}]});
    s.run("rules.add", &rule).unwrap();
    let start = |uid: u32| Message {
        uid,
        subject: format!("Old {uid}"),
        received: NOW - 400 * DAY,
        unfetched: true,
        body: Body { text: "The start of a long letter. ".repeat(500), html: None },
        ..Default::default()
    };
    // One message: said as it was.
    let delta =
        FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 9, new: vec![start(9)], ..Default::default() };
    let result = SyncResult { account, email: "ada@mail.example".into(), folders: vec![delta], ..Default::default() };
    let said = super::account::apply_sync(&mut s, result).unwrap();
    // It stays in its Inbox, as its server has it, and the owner is told why.
    let m = s.mailbox.messages.values().find(|m| m.subject == "Old 9").unwrap();
    assert_eq!(m.folder, s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap());
    let errors = said["errors"].as_array().unwrap();
    assert!(errors.iter().any(|e| e.as_str().unwrap().contains("The rule \"To here\" couldn't move 1 message")), "{said}");

    // Many at once (a first download of old mail): one line for the rule, with how many.
    let many: Vec<Message> = (10..40).map(start).collect();
    let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 39, new: many, ..Default::default() };
    let result = SyncResult { account, email: "ada@mail.example".into(), folders: vec![delta], ..Default::default() };
    let said = super::account::apply_sync(&mut s, result).unwrap();
    let lines: Vec<&str> = said["errors"].as_array().unwrap().iter().filter_map(|e| e.as_str()).filter(|e| e.contains("To here")).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("couldn't move 30 messages. First reason:"), "{}", lines[0]);
}

#[test]
fn another_messages_content_never_lands_in_this_one() {
    let (mut s, account, ids) = aged("1m", &[1, 400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    s.mailbox.message_mut(ids[1]).unwrap().message_id = "<mine@example.org>".into();
    let came = |mime: Vec<u8>| GraphFetchResult {
        account,
        email: "ada@mail.example".into(),
        fetched: vec![GraphFetched { id: key(2), mime }],
        ..Default::default()
    };
    // The server's UID 2 is another message now (its Message-ID is not this one's).
    let said = s.run("sync.applyImapFetch", &json!({"result": came(mime("Day 400"))})).unwrap();
    assert_eq!((said["fetched"].as_u64(), said["failed"].as_u64()), (Some(0), Some(1)), "{said}");
    let m = s.mailbox.message(ids[1]).unwrap();
    assert!(m.unfetched && !m.body.text.contains("fetched again") && m.message_id == "<mine@example.org>");
    // The same message, its Message-ID written another way (case, brackets, a folded line), is taken.
    let same =
        b"From: Bob <bob@example.org>\r\nSubject: Day 400\r\nMessage-ID:\r\n <MINE@Example.org>\r\n\r\nThe whole of it, fetched again.\r\n".to_vec();
    s.graph_unfetchable.clear();
    let said = s.run("sync.applyImapFetch", &json!({"result": came(same)})).unwrap();
    assert_eq!(said["fetched"], 1, "{said}");
    assert!(!s.mailbox.message(ids[1]).unwrap().unfetched);
}

#[test]
fn a_message_with_no_message_id_is_not_replaced_by_one_that_has_one_and_the_other_way_round() {
    let (mut s, account, ids) = aged("1m", &[1, 400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    let came = |mime: Vec<u8>| GraphFetchResult {
        account,
        email: "ada@mail.example".into(),
        fetched: vec![GraphFetched { id: key(2), mime }],
        ..Default::default()
    };
    // Listed with none: the server's UID 2 now has one, so it is another message.
    s.mailbox.message_mut(ids[1]).unwrap().message_id.clear();
    let said = s.run("sync.applyImapFetch", &json!({"result": came(mime("Day 400"))})).unwrap();
    assert_eq!((said["fetched"].as_u64(), said["failed"].as_u64()), (Some(0), Some(1)), "{said}");
    assert!(s.mailbox.message(ids[1]).unwrap().unfetched);
    // Listed with one: the server's UID 2 now has none.
    s.graph_unfetchable.clear();
    s.mailbox.message_mut(ids[1]).unwrap().message_id = "<mine@example.org>".into();
    let bare = b"From: Bob <bob@example.org>\r\nSubject: Day 400\r\n\r\nThe whole of it, fetched again.\r\n".to_vec();
    let said = s.run("sync.applyImapFetch", &json!({"result": came(bare)})).unwrap();
    assert_eq!((said["fetched"].as_u64(), said["failed"].as_u64()), (Some(0), Some(1)), "{said}");
    assert!(s.mailbox.message(ids[1]).unwrap().unfetched);
    // Neither has one: the same message, as before.
    s.graph_unfetchable.clear();
    s.mailbox.message_mut(ids[1]).unwrap().message_id.clear();
    let bare = b"From: Bob <bob@example.org>\r\nSubject: Day 400\r\n\r\nThe whole of it, fetched again.\r\n".to_vec();
    let said = s.run("sync.applyImapFetch", &json!({"result": came(bare)})).unwrap();
    assert_eq!(said["fetched"], 1, "{said}");
    assert!(!s.mailbox.message(ids[1]).unwrap().unfetched);
}

#[test]
fn a_message_id_the_listing_could_not_read_is_not_asked_of_the_fetch() {
    // A Message-ID that is no id (no brackets, no `@`) is none, in the listing and in the fetch alike.
    let (mut s, account, ids) = aged("1m", &[1, 400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    s.mailbox.message_mut(ids[1]).unwrap().message_id.clear();
    let odd = b"From: Bob <bob@example.org>\r\nSubject: Day 400\r\nMessage-ID: 12345\r\n\r\nThe whole of it, fetched again.\r\n".to_vec();
    let came =
        GraphFetchResult { account, email: "ada@mail.example".into(), fetched: vec![GraphFetched { id: key(2), mime: odd }], ..Default::default() };
    let said = s.run("sync.applyImapFetch", &json!({"result": came})).unwrap();
    assert_eq!(said["fetched"], 1, "{said}");
}

/// A whole message whose server copy is over what is downloaded whole (an attachment of 20 MB
/// is about 27 MB there in base64) stays whole: thinned, it could never come back. A smaller
/// one of the same age still goes back to its preview.
#[test]
fn a_message_too_large_to_download_again_is_not_thinned() {
    let (mut s, account, ids) = aged("1m", &[400, 400]);
    let (large, small) = (ids[0], ids[1]);
    let m = s.mailbox.message_mut(large).unwrap();
    m.attachments.push(mailcraft_model::Attachment::new("survey.bin", "application/octet-stream", vec![7; 20 << 20]));
    let size = s.run("account.offlineSize", &json!({"account": account, "keepOffline": "1m"})).unwrap();
    assert_eq!(size["messages"], 1, "{size}");
    s.run("account.thinOffline", &json!({"account": account})).unwrap();
    let (large, small) = (s.mailbox.message(large).unwrap(), s.mailbox.message(small).unwrap());
    assert!(!large.unfetched && large.attachments.len() == 1);
    assert!(small.unfetched);
}

/// Text that isn't ASCII goes up as quoted-printable, about three bytes for each: 9 MB of Cyrillic
/// is 12 MB here counted as files are (+37%), and 28 MB on the server, over what is downloaded
/// whole. It stays whole, as one of the same size in files does; a smaller one still goes back.
#[test]
fn a_long_text_that_is_not_ascii_is_not_thinned_though_its_size_here_is_small() {
    let (mut s, account, ids) = aged("1m", &[400, 400]);
    let (long, short) = (ids[0], ids[1]);
    s.mailbox.message_mut(long).unwrap().body.text = "ж".repeat(4_500_000);
    s.mailbox.message_mut(short).unwrap().body.text = "ж".repeat(1_000_000);
    // What it says: under the line counted as files, over it as the server has it.
    let here = s.mailbox.message(long).unwrap().size();
    let on_server = crate::mime::write(s.mailbox.message(long).unwrap(), &crate::mime::WriteOptions::default()).len() as u64;
    assert!(here * 137 / 100 <= MAX_IMAP_MESSAGE && on_server > MAX_IMAP_MESSAGE, "{here} here, {on_server} on the server");
    let size = s.run("account.offlineSize", &json!({"account": account, "keepOffline": "1m"})).unwrap();
    assert_eq!(size["messages"], 1, "{size}");
    s.run("account.thinOffline", &json!({"account": account})).unwrap();
    let thinned = |id| s.mailbox.message(id).unwrap().unfetched;
    assert!(!thinned(long) && s.mailbox.message(long).unwrap().body.text.chars().count() == 4_500_000);
    assert!(thinned(short));
}

/// Attach Item doesn't attach a preview as if it were the message (#653), as Forward as
/// Attachment doesn't: a CLI, MCP or agent call fetches nothing first. A whole one attaches.
#[test]
fn attach_item_refuses_a_preview() {
    let (mut s, account, ids) = aged("1m", &[1, 400]);
    s.run("account.thinOffline", &json!({})).unwrap();
    let (recent, old) = (ids[0], ids[1]);
    assert!(s.mailbox.message(old).unwrap().unfetched);
    s.run("mail.new", &json!({"account": account})).unwrap();
    let refused = s.run("compose.attachItem", &json!({"id": old})).unwrap_err();
    assert!(refused.to_string().contains("isn't downloaded yet"), "{refused}");
    assert_eq!(s.compose.as_ref().unwrap().attachments.len(), 0);
    s.run("compose.attachItem", &json!({"id": recent})).unwrap();
    assert_eq!(s.compose.as_ref().unwrap().attachments.len(), 1);
}

/// An IMAP message marked too large may be asked for again, unlike an Exchange server account's
/// (#3129): its server says its size anew, and one it now gives is taken and no longer marked.
#[test]
fn an_imap_message_marked_too_large_can_still_be_fetched() {
    let (mut s, account, ids) = aged("all", &[1]);
    let m = s.mailbox.message_mut(ids[0]).unwrap();
    (m.unfetched, m.not_downloaded) = (true, 61 << 20);
    assert!(s.mailbox.fetchable(s.mailbox.message(ids[0]).unwrap()));
    let request = super::imap_fetch::imap_fetch_request(&s, account, None, 10).unwrap();
    assert_eq!(request.ids, [key(1)]);
    let fetched = vec![GraphFetched { id: key(1), mime: mime("Day 1") }];
    super::imap_fetch::apply_imap_fetch(&mut s, GraphFetchResult { account, fetched, ..Default::default() }).unwrap();
    let m = s.mailbox.message(ids[0]).unwrap();
    assert!(!m.partly_here() && m.body.text.contains("fetched again"));
    s.run("mail.forward", &json!({"id": ids[0]})).unwrap();
}

/// Too large and here only as the note that says so, it isn't forwarded: the note would go out as
/// the message. A reply quotes the note.
#[test]
fn an_imap_message_too_large_is_not_forwarded_as_its_note() {
    let (mut s, _, ids) = aged("all", &[1]);
    let m = s.mailbox.message_mut(ids[0]).unwrap();
    m.body.text = format!("{} it is 61 MB on the server.", mailcraft_model::NOT_DOWNLOADED_NOTE);
    m.not_downloaded = 61 << 20;
    s.run("mail.reply", &json!({"id": ids[0]})).unwrap();
    let why = s.run("mail.forward", &json!({"id": ids[0]})).unwrap_err().to_string();
    assert!(why.contains("Day 1") && why.contains("25.0 MB"), "{why}");
}
