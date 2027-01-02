// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail downloaded whole in the background counts against the memory budget as content brought
//! in from disk does (#2616): once saved, what is past the budget goes back to naming it on disk,
//! however much the server has to give.

use mailcraft_model::sync::{
    EwsFolderDeltas, EwsMailResult, EwsMessagePage, GraphFetchResult, GraphFetched, GraphFolder, GraphMessage, ServerMessage,
};
use mailcraft_model::{Address, FolderKind};

use super::*;
use crate::cmd::ews_mail::{apply_ews_fetch, apply_ews_mail, ews_fetch_request};

const ME: &str = "ada@example.org";
const URL: &str = "https://exchange.example.org/EWS/Exchange.asmx";

/// The bytes of bodies, attachments and originals the mailbox holds in memory.
fn held(s: &Session) -> u64 {
    s.mailbox
        .messages
        .values()
        .map(|m| {
            let body = m.body.text.len() + m.body.html.as_ref().map_or(0, String::len) + m.hidden_text.len();
            let files: usize = m.attachments.iter().map(|a| a.data.len()).sum();
            (body + files + m.original.as_ref().map_or(0, |o| o.data.len())) as u64
        })
        .sum()
}

/// Message `n` as the server sends it whole: a long text and a file, each about `len` bytes.
fn mime(n: usize, len: usize) -> Vec<u8> {
    let line = format!("Line of message {n:04}, written out to be long enough to keep on disk.\r\n");
    let block = line.repeat(len / line.len() + 1);
    format!(
        "From: Zoe Park <zoe@example.org>\r\nTo: Ada <{ME}>\r\nSubject: Report {n}\r\nMessage-ID: <M{n}@example.org>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{block}\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"notes-{n}.txt\"\r\n\r\n{block}\
         --b--\r\n"
    )
    .into_bytes()
}

/// A long background download of an Exchange server account: 60 messages of about 64 KB fetched
/// whole in batches of 5, saved after each, against a budget of 256 KB. With `copies`, a rule
/// copies each one as it arrives, a second whole body. In memory at any time: the budget and the
/// batch just taken (with its copies), not all the server had; and every message reads whole.
fn ews_download_within_budget(copies: bool) {
    // (Each test its own file: they run side by side.)
    let tmp = Temp::new(&format!("fetch-budget-{copies}"));
    let path = tmp.file();
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": ME, "kind": "exchange", "ews": {"url": URL}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.edit", &json!({"id": account, "keepOffline": "all"})).unwrap();
    let piece = || EwsMailResult { account, email: ME.into(), url: URL.into(), partial: true, ..Default::default() };
    let inbox = GraphFolder { id: "F1".into(), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() };
    apply_ews_mail(
        &mut s,
        EwsMailResult {
            folders: Some(EwsFolderDeltas { changed: vec![inbox], afresh: true, ..Default::default() }),
            hierarchy: "H".into(),
            ..piece()
        },
    )
    .unwrap();
    // Far more on the server than the budget: 60 messages of about 64 KB, against 256 KB.
    const MESSAGES: usize = 60;
    const LEN: usize = 32 << 10;
    let listed: Vec<GraphMessage> = (0..MESSAGES)
        .map(|n| GraphMessage {
            server: ServerMessage { id: format!("A{n}"), size: 2 * LEN as u64, change_key: "CK1".into(), ..Default::default() },
            message_id: format!("M{n}@example.org"),
            subject: format!("Report {n}"),
            from: Address::new("Zoe Park", "zoe@example.org"),
            to: vec![Address::new("Ada", ME)],
            received: 1_000 + n as i64,
            ..Default::default()
        })
        .collect();
    let page = |messages: Vec<GraphMessage>, afresh: bool, state: &str| EwsMessagePage {
        folder: "F1".into(),
        messages,
        afresh,
        last: true,
        state: state.into(),
        ..Default::default()
    };
    if copies {
        let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let to = s.mailbox.add_folder(account, Some(inbox), "Copies").unwrap();
        // (It reads the body, so it waits for the message to come whole, and copies it then.)
        let rule = json!({"name": "Copy all", "conditions": [{"type": "bodyContains", "value": "Line of message"}], "actions": [{"type": "copyTo", "value": to}]});
        s.run("rules.add", &rule).unwrap();
        // The Inbox read once, empty: what comes next is new mail, which the rule copies.
        apply_ews_mail(&mut s, EwsMailResult { pages: vec![page(Vec::new(), true, "S-0")], ..piece() }).unwrap();
        apply_ews_mail(&mut s, EwsMailResult { pages: vec![EwsMessagePage { from: "S-0".into(), ..page(listed, false, "S-1") }], ..piece() })
            .unwrap();
    } else {
        apply_ews_mail(&mut s, EwsMailResult { pages: vec![page(listed, true, "S-1")], ..piece() }).unwrap();
    }
    s.path = Some(path.clone());
    save(&path, &s.mailbox).unwrap();
    s.loaded_budget = 256 << 10;
    const BATCH: usize = 5;
    let batch_bytes = (BATCH * 2 * LEN) as u64 * 2 * (1 + u64::from(copies));
    let mut fetched = 0;
    let mut most = 0;
    while fetched < MESSAGES {
        let asked = ews_fetch_request(&s, account, None, BATCH).unwrap();
        assert!(!asked.ids.is_empty(), "{fetched} fetched");
        let mime_of = |id: &str| mime(id.trim_start_matches('A').parse().unwrap(), LEN);
        let result = GraphFetchResult {
            account,
            email: ME.into(),
            fetched: asked.ids.iter().map(|id| GraphFetched { id: id.clone(), mime: mime_of(id) }).collect(),
            ..Default::default()
        };
        assert_eq!(apply_ews_fetch(&mut s, result).unwrap()["fetched"], asked.ids.len());
        fetched += asked.ids.len();
        most = most.max(held(&s));
        // The autosave writes the batch, as the window's does between batches.
        save(&path, &s.mailbox).unwrap();
        s.dirty = false;
    }
    // Everything came, and nothing was lost: each message reads whole, from memory or from disk.
    for n in 0..MESSAGES {
        let ids: Vec<Id> = s.mailbox.messages.values().filter(|m| m.subject == format!("Report {n}")).map(|m| m.id).collect();
        assert_eq!(ids.len(), 1 + usize::from(copies), "message {n}");
        for id in ids {
            assert!(!s.mailbox.message(id).unwrap().unfetched);
            s.load_where(id, |_| true).unwrap();
            assert!(s.mailbox.message(id).unwrap().body.text.starts_with(&format!("Line of message {n:04}")));
        }
    }
    // In memory at any time: the budget and the batch just taken, not all the server had.
    let offered = (MESSAGES * 2 * LEN) as u64;
    assert!(most <= s.loaded_budget + batch_bytes, "held {most} of {offered}");
    assert!(s.resident_bytes() <= s.loaded_budget + batch_bytes, "{}", s.resident_bytes());
}

#[test]
fn a_long_background_download_keeps_about_the_budget_in_memory() {
    ews_download_within_budget(false);
}

/// The copies a rule makes of mail fetched whole count too (#2616).
#[test]
fn copies_a_rule_makes_of_a_background_download_keep_about_the_budget_in_memory() {
    ews_download_within_budget(true);
}

/// A message let go of only in part (a file changed since the save, its body not) keeps the
/// count of what stays in memory and its place in the line, so a later try can let it go.
#[test]
fn what_stays_after_a_partial_let_go_is_still_counted() {
    let tmp = Temp::new("fetch-budget-partial");
    let path = tmp.file();
    let mut s = Session::empty();
    s.mailbox = mailbox(0);
    let inbox = s.mailbox.inbox().unwrap();
    let make = |n: usize| {
        let mut m = Message { folder: inbox, subject: format!("Report {n}"), ..Default::default() };
        m.body.text = format!("Body {n} ").repeat(8 << 10);
        m.attachments.push(Attachment { name: format!("notes-{n}.txt"), data: Arc::new(vec![n as u8; 64 << 10]), ..Default::default() });
        m
    };
    let a = s.mailbox.add_message(make(1)).unwrap();
    let b = s.mailbox.add_message(make(2)).unwrap();
    s.path = Some(path.clone());
    save(&path, &s.mailbox).unwrap();
    // The file of `a` changes after the save; its body doesn't.
    Arc::make_mut(&mut s.mailbox.message_mut(a).unwrap().attachments[0].data)[0] ^= 0xff;
    s.took_whole(&[a]);
    s.loaded_budget = 1;
    s.took_whole(&[b]);
    let m = s.mailbox.message(a).unwrap();
    assert!(m.body.text.is_empty(), "the saved body went back to disk");
    let file = m.attachments[0].data.len() as u64;
    assert_eq!(file, 64 << 10, "the changed file stays");
    // `b` is the one just taken, kept; `a`'s file is still counted, not forgotten.
    assert!(s.resident_bytes() >= file, "{} counted, {file} in memory", s.resident_bytes());
    assert_eq!(s.resident_bytes(), held(&s));
}

/// An IMAP account's Send/Receive brings new mail whole through `sync.apply`: 10 batches of 5
/// messages of 64 KB, saved after each, against a budget of 64 KB, with `rules` (made with the
/// account and its Inbox) at work. In memory at any time: the budget and a batch (`copies`: and
/// the batch's copies), not all of it; and every message, copies too, still reads whole.
fn imap_download_within_budget(rules: impl Fn(&mut Session, Id, Id) -> Vec<serde_json::Value>, copies: u64) {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    // (Each test its own file: they run side by side.)
    let tmp = Temp::new(&format!("fetch-budget-imap-{copies}"));
    let path = tmp.file();
    let mut s = Session::empty();
    let servers = json!({"email": ME, "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    for rule in rules(&mut s, account, inbox) {
        s.run("rules.add", &rule).unwrap();
    }
    const BATCHES: u32 = 10;
    const BATCH: u32 = 5;
    const LEN: usize = 64 << 10;
    let subject = |uid: u32| match uid % 5 {
        1 => format!("Your receipt {uid}"),
        2 => format!("Cheap spam {uid}"),
        _ => format!("Report {uid}"),
    };
    let text = |uid: u32| format!("Line of message {uid:04}. ").repeat(LEN / 24);
    let delta = |first: u32, uid_seen: u32| {
        let new: Vec<Message> = (first..=uid_seen)
            .map(|uid| {
                let mut m = Message {
                    uid,
                    subject: subject(uid),
                    message_id: format!("{uid}@sender.example"),
                    from: Address::new("Zoe Park", "zoe@example.org"),
                    date: 1_700_000_000 + i64::from(uid),
                    ..Default::default()
                };
                m.body.text = text(uid);
                m
            })
            .collect();
        let delta = FolderDelta {
            id: Some(inbox),
            remote: "INBOX".into(),
            kind: FolderKind::Inbox,
            uid_validity: 7,
            uid_seen,
            new,
            complete: true,
            ..Default::default()
        };
        json!({"result": SyncResult { account, folders: vec![delta], ..Default::default() }})
    };
    // The Inbox read once, with nothing in it: what comes next is new mail, which rules copy.
    s.run("sync.apply", &delta(1, 0)).unwrap();
    s.path = Some(path.clone());
    save(&path, &s.mailbox).unwrap();
    s.loaded_budget = 64 << 10;
    let batch_bytes = (BATCH as usize * LEN) as u64 * 2 * (1 + copies);
    let mut most = 0;
    for b in 0..BATCHES {
        s.run("sync.apply", &delta(b * BATCH + 1, (b + 1) * BATCH)).unwrap();
        most = most.max(held(&s));
        // The autosave writes the batch, as the window's does between batches.
        save(&path, &s.mailbox).unwrap();
        s.dirty = false;
    }
    // Everything came, and nothing was lost: each message reads whole, from memory or from disk.
    for uid in 1..=BATCHES * BATCH {
        let ids: Vec<Id> = s.mailbox.messages.values().filter(|m| m.subject == subject(uid)).map(|m| m.id).collect();
        assert_eq!(ids.len() as u64, 1 + copies, "message {uid}");
        for id in ids {
            s.load_where(id, |_| true).unwrap();
            assert_eq!(s.mailbox.message(id).unwrap().body.text, text(uid), "message {uid}");
        }
    }
    let offered = u64::from(BATCHES * BATCH) * LEN as u64 * (1 + copies);
    assert!(most <= s.loaded_budget + batch_bytes, "held {most} of {offered}");
    assert!(s.resident_bytes() > 0, "the download is counted");
    assert!(s.resident_bytes() <= s.loaded_budget + batch_bytes, "{}", s.resident_bytes());
}

/// New mail a Send/Receive takes in counts against the budget, a message a rule moved or deleted
/// included (#2616).
#[test]
fn an_imap_download_through_sync_apply_keeps_about_the_budget_in_memory() {
    imap_download_within_budget(
        |s, account, _| {
            let receipts = s.mailbox.add_folder(account, None, "Receipts").unwrap();
            vec![
                json!({"name": "Receipts", "conditions": [{"type": "subjectContains", "value": "receipt"}], "actions": [{"type": "moveTo", "value": receipts}]}),
                json!({"name": "Bin", "conditions": [{"type": "subjectContains", "value": "spam"}], "actions": [{"type": "delete"}]}),
            ]
        },
        0,
    );
}

/// A rule that copies every new message makes a second whole body of each: those count too, or
/// such a rule would double what a download holds with no budget at all (#2616).
#[test]
fn copies_a_rule_makes_of_an_imap_download_keep_about_the_budget_in_memory() {
    imap_download_within_budget(
        |s, account, _| {
            let copies = s.mailbox.add_folder(account, None, "Copies").unwrap();
            vec![
                json!({"name": "Copy all", "conditions": [{"type": "fromContains", "value": "zoe"}], "actions": [{"type": "copyTo", "value": copies}]}),
            ]
        },
        1,
    );
}

/// Rules that waited for their turn (#566) and copy mail when it comes: the copies, whole bodies
/// again, count against the budget as the mail they copy does (#2616).
#[test]
fn copies_rules_that_waited_make_are_counted() {
    use mailcraft_model::sync::{FolderDelta, SyncResult};
    let mut s = Session::empty();
    let servers = json!({"email": ME, "incoming": {"host": "imap.mail.example"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let sync = |folders: Vec<FolderDelta>| json!({"result": SyncResult { account, folders, ..Default::default() }});
    let inbox = |uid_seen: u32, new: Vec<Message>| FolderDelta {
        remote: "INBOX".into(),
        kind: FolderKind::Inbox,
        uid_validity: 7,
        uid_seen,
        new,
        complete: true,
        ..Default::default()
    };
    // The Inbox read once: what comes next is new mail, which the rule copies.
    s.run("sync.apply", &sync(vec![inbox(1, Vec::new())])).unwrap();
    let to = s.mailbox.add_folder(account, None, "Copies").unwrap();
    let rule =
        json!({"name": "Invoices", "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "copyTo", "value": to}]});
    s.run("rules.add", &rule).unwrap();
    // The first body of each answer is read, and the rest wait for later answers.
    (s.rule_work, s.rule_period) = (1, std::time::Duration::ZERO);
    let new = (2..=4)
        .map(|uid| {
            let mut m = Message { uid, subject: format!("Invoice {uid}"), message_id: format!("{uid}@sender.example"), ..Default::default() };
            // (HTML, which costs the rules work to read.)
            m.body.html = Some(format!("<p>Your invoice {uid}.</p>").repeat(400));
            m
        })
        .collect();
    s.run("sync.apply", &sync(vec![inbox(4, new)])).unwrap();
    let waiting = |s: &Session| s.mailbox.messages.values().filter(|m| m.rules_waiting.is_some()).count();
    assert!(waiting(&s) > 0, "some rules wait their turn");
    for _ in 0..3 {
        s.run("sync.apply", &sync(Vec::new())).unwrap();
    }
    assert_eq!(waiting(&s), 0);
    assert_eq!(s.mailbox.messages.values().filter(|m| m.folder == to).count(), 3, "each copied");
    // Nothing is saved, so nothing went back to disk: all of it is counted.
    assert_eq!(s.resident_bytes(), held(&s));
}
