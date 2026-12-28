// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A draft in an IMAP account's Drafts folder can be written on and sent though its server doesn't
//! mark it `\Draft` (#3246), one that is here already as well; what is in another folder, and mail
//! that came from somebody else and was filed in Drafts, stays the message it is. Fake servers and
//! invented mail only.
#![cfg(not(target_arch = "wasm32"))]

#[allow(dead_code)]
#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, FakeSmtp, ImapWorld, SmtpWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{apply_sync, sync_request};
use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::json;

const PASSWORD: &str = "hunter2";

/// A message the owner is writing, as another program puts it on the server.
fn written(subject: &str) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.org>\r\nTo: Kit <kit@example.org>\r\nSubject: {subject}\r\nMessage-ID: <{}@example.org>\r\nDate: Thu, 15 Oct 2026 09:52:37 +0000\r\nContent-Type: text/plain\r\n\r\nHalf a letter.\r\n",
        subject.replace(' ', "-")
    )
    .into_bytes()
}

/// The same from `from`, taken in by the server from outside.
fn delivered(from: &str, subject: &str) -> Vec<u8> {
    let head = b"Received: from relay.example.net by mx.example.org with ESMTPS; Thu, 15 Oct 2026 09:52:40 +0000\r\n".to_vec();
    let rest = String::from_utf8(written(subject)).unwrap().replace("Ada <ada@example.org>", from);
    [head, rest.into_bytes()].concat()
}

fn message(uid: u32, flags: &str, body: Vec<u8>) -> FakeMessage {
    FakeMessage { uid, flags: flags.into(), internal_date: "15-Oct-2026 09:52:37 +0000".into(), body, claimed_size: None }
}

fn mailbox(raw: &str, flags: &str, uid_validity: u32, messages: Vec<FakeMessage>) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages, refuse_open: false, next_uid: 0 }
}

struct Rig {
    imap: FakeImap,
    smtp: FakeSmtp,
    s: Session,
    account: Id,
}

impl Rig {
    /// A server whose Drafts is the mailbox `drafts`, flagged `flags`, with `messages` in it.
    fn with(drafts: &str, flags: &str, messages: Vec<FakeMessage>) -> Rig {
        let imap = Fake::imap(ImapWorld {
            user: "ada@example.org".into(),
            password: PASSWORD.into(),
            uidplus: true,
            can_move: true,
            mailboxes: vec![
                mailbox("INBOX", "\\HasNoChildren", 11, Vec::new()),
                mailbox(drafts, flags, 21, messages),
                mailbox("Sent", "\\HasNoChildren \\Sent", 31, Vec::new()),
                mailbox("Projects", "\\HasChildren", 41, vec![message(1, "\\Seen", written("In Projects"))]),
                mailbox("Projects/Drafts", "\\HasNoChildren", 51, vec![message(1, "\\Seen", written("In a subfolder"))]),
            ],
            ..Default::default()
        });
        let smtp = Fake::smtp(SmtpWorld { user: "ada@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
        let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
        let servers = json!({
            "email": "ada@example.org", "displayName": "Ada",
            "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
            "outgoing": {"host": "127.0.0.1", "port": smtp.port, "security": "none"},
        });
        let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
        Rig { imap, smtp, s, account }
    }

    fn new(messages: Vec<FakeMessage>) -> Rig {
        Rig::with("Drafts", "\\HasNoChildren \\Drafts", messages)
    }

    /// One whole run, which has nothing to complain of; returns how many folders it passed over.
    fn sync(&mut self) -> u32 {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let result = mailcraft_net::sync(&request);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let skipped = result.timings.skipped;
        apply_sync(&mut self.s, result).unwrap();
        skipped
    }

    fn titled(&self, subject: &str) -> &Message {
        let found: Vec<&Message> =
            self.s.mailbox.messages.values().filter(|m| m.account == self.account && m.subject == subject).map(|m| &**m).collect();
        assert_eq!(found.len(), 1, "{subject} here once");
        found[0]
    }

    fn folder(&self, kind: FolderKind) -> Id {
        self.s.mailbox.folder_of_kind(self.account, kind).unwrap()
    }

    /// As a version before #3246 left it: here, and taken for mail that came in.
    fn as_received(&mut self, subject: &str) {
        let id = self.titled(subject).id;
        let m = self.s.mailbox.message_mut(id).unwrap();
        m.draft = false;
        m.synced.as_mut().unwrap().draft = false;
    }

    /// The server's messages in the mailbox `raw`.
    fn there(&self, raw: &str) -> Vec<FakeMessage> {
        self.imap.world().mailboxes.iter().filter(|m| m.raw == raw).flat_map(|m| m.messages.clone()).collect()
    }

    /// Nothing waits to be told to the server.
    fn nothing_waits(&self) {
        let request = sync_request(&self.s, self.account).unwrap();
        assert!(request.ops.is_empty(), "{:?}", request.ops);
        assert!(request.outbox.is_empty() && request.places.is_empty());
    }
}

#[test]
fn a_draft_its_server_does_not_mark_is_written_on_and_sent() {
    let mut rig = Rig::new(vec![message(1, "\\Seen", written("Plans"))]);
    rig.sync();
    let id = rig.titled("Plans").id;
    assert!(rig.titled("Plans").draft);
    rig.nothing_waits();
    // Written on and saved, it is the same draft, however often its server is read since.
    rig.s.run("mail.editDraft", &json!({"id": id})).unwrap();
    rig.s.run("compose.set", &json!({"body": "The whole letter."})).unwrap();
    rig.s.run("compose.saveDraft", &json!({})).unwrap();
    rig.s.run("compose.close", &json!({})).unwrap();
    // (Another arrives beside it, or the run would pass the folder over.)
    rig.imap.world().mailboxes[1].messages[0].flags = "\\Seen \\Flagged".into();
    rig.imap.world().mailboxes[1].messages.push(message(2, "\\Seen", written("Other")));
    rig.sync();
    let m = rig.titled("Plans");
    assert!(m.id == id && m.draft && m.flag == mailcraft_model::FlagStatus::Flagged);
    assert!(m.body.text.contains("The whole letter."), "{}", m.body.text);
    assert_eq!(rig.there("Drafts").len(), 2);
    // Sent, it goes once, and the server's copy of the draft goes with it.
    rig.s.run("mail.editDraft", &json!({"id": id})).unwrap();
    rig.s.run("compose.send", &json!({})).unwrap();
    rig.sync();
    rig.sync();
    let sent: Vec<String> = rig.smtp.world().delivered.iter().map(|d| d.data.clone()).collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("The whole letter.") && !sent[0].contains("Half a letter."), "{}", sent[0]);
    let left: Vec<u32> = rig.there("Drafts").iter().map(|m| m.uid).collect();
    assert_eq!(left, [2], "no second copy is left in Drafts");
    assert_eq!(rig.there("Sent").len(), 1);
    let m = rig.titled("Plans");
    assert!(!m.draft && m.folder == rig.folder(FolderKind::Sent));
}

/// One that is here already becomes a draft at the next Send/Receive though its folder is passed
/// over, and nothing of it is downloaded again.
#[test]
fn a_draft_already_here_becomes_one_at_the_next_run() {
    let mut rig = Rig::new(vec![message(1, "\\Seen", written("Plans"))]);
    rig.sync();
    rig.as_received("Plans");
    let before = rig.titled("Plans").id;
    rig.s.run("mail.editDraft", &json!({"id": before})).unwrap_err();
    rig.imap.world().log.clear();
    let skipped = rig.sync();
    assert!(skipped > 0, "its folder was passed over");
    assert!(!rig.imap.world().log.iter().any(|line| line.contains("BODY")), "nothing is downloaded again");
    assert!(rig.titled("Plans").draft && rig.titled("Plans").id == before);
    rig.nothing_waits();
    rig.s.run("mail.editDraft", &json!({"id": before})).unwrap();
}

/// So does one whose flags the server lists again.
#[test]
fn a_draft_already_here_becomes_one_as_its_flags_are_read() {
    let mut rig = Rig::new(vec![message(1, "\\Seen", written("Plans"))]);
    rig.sync();
    rig.as_received("Plans");
    rig.imap.world().mailboxes[1].messages.push(message(2, "\\Seen", written("More plans")));
    rig.sync();
    assert!(rig.titled("Plans").draft && rig.titled("More plans").draft);
    rig.nothing_waits();
}

#[test]
fn a_marked_draft_and_other_folders_are_as_they_were() {
    let mut rig =
        Rig::new(vec![message(1, "\\Seen \\Draft", written("Marked")), message(2, "\\Seen \\Draft", delivered("Bo <bo@example.net>", "Marked too"))]);
    for _ in 0..2 {
        rig.sync();
        assert!(rig.titled("Marked").draft && rig.titled("Marked too").draft, "the server's word is taken");
        assert!(!rig.titled("In Projects").draft);
        assert!(!rig.titled("In a subfolder").draft, "only the account's own Drafts counts");
        rig.nothing_waits();
    }
}

/// Drafts may be known by its name alone.
#[test]
fn a_drafts_folder_known_by_its_name_counts() {
    let mut rig = Rig::with("INBOX/Drafts", "\\HasNoChildren", vec![message(1, "\\Seen", written("Plans"))]);
    rig.sync();
    assert_eq!(rig.titled("Plans").folder, rig.folder(FolderKind::Drafts));
    assert!(rig.titled("Plans").draft);
}

/// Mail from somebody else filed in Drafts stays mail: opened as a draft, saving would write over
/// what they wrote and sending would take it off the server.
#[test]
fn mail_from_somebody_else_filed_in_drafts_stays_mail() {
    let mut rig = Rig::new(vec![
        message(1, "", delivered("Bo <bo@example.net>", "From Bo")),
        // (The owner's own, though a server took it in on the way.)
        message(2, "\\Seen", delivered("Ada <ADA@example.org>", "From Ada")),
        // (Written under an address MailCraft doesn't know as the owner's.)
        message(3, "\\Seen", String::from_utf8(written("As the shop")).unwrap().replace("ada@", "shop@").into_bytes()),
    ]);
    for _ in 0..2 {
        rig.sync();
        assert!(!rig.titled("From Bo").draft);
        assert!(rig.titled("From Ada").draft && rig.titled("As the shop").draft);
    }
    // Filed there here, likewise.
    let bo = rig.titled("From Bo").id;
    let e = rig.s.run("mail.editDraft", &json!({"id": bo})).unwrap_err().to_string();
    assert!(e.contains("isn't a draft"), "{e}");
}

/// Moved out of Drafts here, it is what its server says once that has been read again; moved back,
/// it is a draft.
#[test]
fn a_draft_moved_out_and_back_is_one_again() {
    let mut rig = Rig::new(vec![message(1, "\\Seen", written("Plans"))]);
    rig.sync();
    let id = rig.titled("Plans").id;
    let projects = rig.titled("In Projects").folder;
    rig.s.run("mail.move", &json!({"ids": [id], "folder": projects})).unwrap();
    rig.sync();
    rig.sync();
    assert!(!rig.titled("Plans").draft);
    assert_eq!((rig.there("Drafts").len(), rig.there("Projects").len()), (0, 2));
    let drafts = rig.folder(FolderKind::Drafts);
    rig.s.run("mail.move", &json!({"ids": [id], "folder": drafts})).unwrap();
    rig.sync();
    rig.sync();
    assert!(rig.titled("Plans").draft);
    assert_eq!((rig.there("Drafts").len(), rig.there("Projects").len()), (1, 1));
    rig.nothing_waits();
}
