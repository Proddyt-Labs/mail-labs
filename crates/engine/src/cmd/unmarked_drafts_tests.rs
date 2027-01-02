// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which messages of an account's Drafts are drafts though their server doesn't say so (#3246).

use mailcraft_model::headers::HeaderBlock;
use mailcraft_model::sync::{FolderDelta, GraphFetchResult, GraphFetched, ImapFetchKey, RemoteFlags, SyncResult};
use mailcraft_model::{Address, Attachment, ContentRef, FolderKind, Id, Message, Original};
use serde_json::json;

use crate::Session;
use crate::cmd::account::{apply_sync, unpushed};
use crate::cmd::imap_fetch::apply_imap_fetch;

/// An IMAP account whose Drafts has `messages`, their UIDs from 1 on, and who it is.
fn drafts_of(messages: Vec<Message>) -> (Session, Id) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let new: Vec<Message> = (1..).zip(messages).map(|(uid, m)| Message { uid, date: 100, ..m }).collect();
    let uid_seen = new.last().map_or(0, |m| m.uid);
    let delta = FolderDelta { remote: "Drafts".into(), kind: FolderKind::Drafts, uid_validity: 7, uid_seen, new, ..Default::default() };
    apply(&mut s, a, vec![delta]);
    (s, a)
}

fn apply(s: &mut Session, account: Id, folders: Vec<FolderDelta>) {
    apply_sync(s, SyncResult { account, folders, ..Default::default() }).unwrap();
}

fn from(address: &str, subject: &str) -> Message {
    Message { from: Address::new("", address), subject: subject.into(), message_id: format!("{subject}@mail.example"), ..Default::default() }
}

fn is_draft(s: &Session, subject: &str) -> bool {
    s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().draft
}

fn received() -> Vec<(String, String)> {
    vec![("Received".into(), "from relay.example.net by mx.mail.example with ESMTPS; Thu, 15 Oct 2026 09:52:40 +0000".into())]
}

#[test]
fn what_is_written_is_a_draft_and_what_came_is_not() {
    let kept = HeaderBlock { kept: Some(ContentRef { sha256: [7; 32], len: 9000 }), ..Default::default() };
    let (mut s, a) = drafts_of(vec![
        from("ada@mail.example", "own"),
        from("shop@mail.example", "another address"),
        from("", "nobody yet"),
        Message { headers: received(), ..from("bo@example.net", "came") },
        Message { headers: received(), ..from("Ada@Mail.example", "own, by way of a server") },
        // Read by a version that kept its lines out of memory: whether it came can't be told.
        Message { header_block: kept.clone(), ..from("bo@example.net", "not known") },
        Message { header_block: kept, hops_kept: true, ..from("shop@mail.example", "no hops") },
    ]);
    // The same when the server lists them again, and when it doesn't.
    for run in 0..3 {
        assert!(is_draft(&s, "own") && is_draft(&s, "another address") && is_draft(&s, "nobody yet"), "run {run}");
        assert!(is_draft(&s, "own, by way of a server") && is_draft(&s, "no hops"), "run {run}");
        assert!(!is_draft(&s, "came") && !is_draft(&s, "not known"), "run {run}");
        let id = s.mailbox.folder_of_kind(a, FolderKind::Drafts);
        let flags = (1..=7).map(|uid| RemoteFlags { uid, read: true, ..Default::default() }).collect();
        let delta = FolderDelta { id, remote: "Drafts".into(), kind: FolderKind::Drafts, uid_validity: 7, uid_seen: 7, flags, ..Default::default() };
        apply(&mut s, a, if run == 0 { vec![delta] } else { Vec::new() });
    }
}

/// What can't be written on as it is stays a message, which can be read: one of which only the
/// header is here, and a Digitally signed or Encrypted one.
#[test]
fn what_cannot_be_written_on_stays_a_message() {
    let sealed = Original::new(b"Content-Type: multipart/encrypted\r\n\r\n".to_vec());
    // (Signed, its bytes not kept: there was no room for them.)
    let signature = Attachment { name: "smime.p7s".into(), mime: "application/pkcs7-signature".into(), ..Default::default() };
    let (s, _) = drafts_of(vec![
        Message { not_downloaded: 200 * 1024 * 1024, ..from("ada@mail.example", "too large") },
        Message { original: sealed, ..from("ada@mail.example", "sealed") },
        Message { attachments: vec![signature], ..from("ada@mail.example", "signed") },
    ]);
    assert!(!is_draft(&s, "too large") && !is_draft(&s, "sealed") && !is_draft(&s, "signed"));
}

/// One of which only the preview was here is a draft as soon as it is fetched whole, not at the
/// next Send/Receive.
#[test]
fn one_fetched_whole_is_a_draft_at_once() {
    let preview = |address: &str, subject: &str| Message { unfetched: true, ..from(address, subject) };
    let (mut s, account) = drafts_of(vec![preview("ada@mail.example", "own"), preview("bo@example.net", "came")]);
    assert!(!is_draft(&s, "own") && !is_draft(&s, "came"));
    let whole = |uid: u32, received: &str, address: &str, subject: &str| GraphFetched {
        id: ImapFetchKey { remote: "Drafts".into(), uid_validity: 7, uid }.write(),
        mime: format!("{received}From: {address}\r\nSubject: {subject}\r\nMessage-ID: <{subject}@mail.example>\r\n\r\nAll of it.\r\n").into_bytes(),
    };
    let hop = "Received: from relay.example.net by mx.mail.example with ESMTPS; Thu, 15 Oct 2026 09:52:40 +0000\r\n";
    let fetched = vec![whole(1, "", "ada@mail.example", "own"), whole(2, hop, "bo@example.net", "came")];
    let done = apply_imap_fetch(&mut s, GraphFetchResult { account, fetched, ..Default::default() }).unwrap();
    assert_eq!(done["fetched"], 2);
    assert!(is_draft(&s, "own") && !is_draft(&s, "came"));
    assert_eq!(unpushed(&s, account), 0, "nothing of it goes up");
}

/// What was changed here and hasn't gone up yet still goes.
#[test]
fn becoming_a_draft_keeps_what_was_changed_here() {
    let (mut s, a) = drafts_of(vec![from("ada@mail.example", "own")]);
    let id = *s.mailbox.messages.iter().find(|(_, m)| m.subject == "own").unwrap().0;
    let m = s.mailbox.message_mut(id).unwrap();
    (m.draft, m.read) = (false, true);
    m.synced.as_mut().unwrap().draft = false;
    apply(&mut s, a, Vec::new());
    let m = s.mailbox.message(id).unwrap();
    assert!(m.draft && m.read);
    assert_eq!(m.synced, Some(RemoteFlags { uid: 1, draft: true, ..Default::default() }));
    assert_eq!(unpushed(&s, a), 1, "the read mark waits to go up");
}
