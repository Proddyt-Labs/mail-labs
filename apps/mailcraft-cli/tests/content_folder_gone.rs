// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox whose content folder was taken away while its file is there (#3255), from end to end
//! against the servers in the process: a message is downloaded again when it is opened, and it
//! alone; what the owner did to it stays; one its server doesn't have any more stays as it is; and
//! a folder that is there but can't be read, or a mailbox out of reach, asks for nothing. The last
//! message is a draft, which comes again as the rest does.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::cmd::account::{apply_sync, sync_request};
use mailcraft_engine::cmd::imap_fetch::{apply_imap_fetch, imap_fetch_request};
use mailcraft_engine::cmd::jmap_mail::{apply_jmap_fetch, apply_jmap_mail, jmap_fetch_request, jmap_mail_request};
use mailcraft_engine::io::OpenProgress;
use mailcraft_engine::{Session, store};
use mailcraft_jmap::standin::{SESSION, StandIn, TOKEN};
use mailcraft_jmap::{Connection, Credentials, block_on, fetch, sync_mail};
use mailcraft_model::{FlagStatus, Id, Mailbox, Message};
use serde_json::json;

const ME: &str = "ada@example.org";
const PASSWORD: &str = "hunter2";
const COUNT: u32 = 6;

/// A folder of the test's own, removed with it.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-folder-gone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("mailbox.mailcraft")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The `n`th message: a text too long for the mailbox file, and a file with it.
fn mail(n: u32) -> Vec<u8> {
    let text = format!("Line of message {n}, for the content folder.\r\n").repeat(60);
    let data = format!("File of message {n}.\r\n").repeat(100);
    let long = format!("Header-of-message-{n} ").repeat(80);
    format!(
        "From: Zoe Park <zoe@example.org>\r\nTo: Ada <{ME}>\r\nSubject: Note {n}\r\nMessage-ID: <note-{n}@example.org>\r\n\
         Date: Thu, 15 Oct 2026 09:3{n}:00 +0200\r\nX-Long: {long}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n--b\r\nContent-Type: application/octet-stream\r\n\
         Content-Disposition: attachment; filename=\"note-{n}.bin\"\r\n\r\n{data}\r\n--b--\r\n"
    )
    .into_bytes()
}

enum Server {
    Imap(FakeImap),
    Jmap(StandIn),
}

/// An account whose mail is here whole, saved in a file with its content folder beside it.
struct Rig {
    server: Server,
    s: Session,
    account: Id,
    tmp: Temp,
}

impl Rig {
    fn imap(name: &str) -> Rig {
        let message = |n: u32| FakeMessage {
            uid: n,
            flags: if n == COUNT { "\\Draft".into() } else { String::new() },
            internal_date: format!("1{n}-Oct-2026 09:52:37 +0000"),
            body: mail(n),
            claimed_size: None,
        };
        let mailbox = |raw: &str, flags: &str, messages| FakeMailbox {
            raw: raw.into(),
            flags: flags.into(),
            uid_validity: 11,
            messages,
            refuse_open: false,
            next_uid: 0,
        };
        let inbox = mailbox("INBOX", "\\HasNoChildren", (1..COUNT).map(message).collect());
        let drafts = mailbox("Drafts", "\\HasNoChildren \\Drafts", vec![message(COUNT)]);
        let imap = Fake::imap(ImapWorld { user: ME.into(), password: PASSWORD.into(), mailboxes: vec![inbox, drafts], ..Default::default() });
        let mut s = Session::at(Mailbox::with_local_account("", ""), 1_792_600_000, 0);
        let servers = json!({"email": ME, "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"}});
        let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
        let mut request = sync_request(&s, account).unwrap();
        request.password = PASSWORD.into();
        let result = mailcraft_net::sync(&request);
        assert_eq!(result.errors, Vec::<String>::new());
        apply_sync(&mut s, result).unwrap();
        Rig { server: Server::Imap(imap), s, account, tmp: Temp::new(name) }.saved()
    }

    fn jmap(name: &str) -> Rig {
        let server = StandIn::new();
        server.with(|d| {
            let inbox = d.mailbox("Inbox", None, Some("inbox"));
            for n in 1..COUNT {
                d.deliver(&inbox, &mail(n), &[], &format!("2026-10-15T09:3{n}:00Z"));
            }
            let drafts = d.mailbox("Drafts", None, Some("drafts"));
            d.deliver(&drafts, &mail(COUNT), &["$draft"], &format!("2026-10-15T09:3{COUNT}:00Z"));
        });
        let mut s = Session::at(Mailbox::with_local_account("", ""), 1_792_600_000, 0);
        let added = s.run("account.add", &json!({"email": ME, "kind": "jmap", "jmap": {"session": SESSION, "bearer": true}})).unwrap();
        let account = added["id"].as_u64().unwrap();
        let request = jmap_mail_request(&s, account, false).unwrap();
        let mut pieces = Vec::new();
        block_on(sync_mail(&connect(&server), &request, &AtomicBool::new(false), &mut |piece| pieces.push(piece)));
        for piece in pieces {
            apply_jmap_mail(&mut s, piece).unwrap();
        }
        let mut rig = Rig { server: Server::Jmap(server), s, account, tmp: Temp::new(name) };
        rig.fetch(None);
        // (The background fetches the Inbox alone.)
        let draft = rig.note(COUNT).id;
        rig.fetch(Some(draft));
        rig.saved()
    }

    /// Everything here whole, a mark or two made, saved, and opened anew.
    fn saved(mut self) -> Rig {
        assert_eq!(self.s.mailbox.messages.values().filter(|m| m.account == self.account).count(), COUNT as usize);
        assert!(self.s.mailbox.messages.values().all(|m| !m.unfetched));
        let id = self.note(1).id;
        let m = self.s.mailbox.message_mut(id).unwrap();
        (m.read, m.flag, m.categories) = (true, FlagStatus::Flagged, vec!["Blue category".into()]);
        store::save(&self.tmp.file(), &self.s.mailbox).unwrap();
        self.open();
        self
    }

    /// The mailbox opened as the window opens it, what it looks for afterwards looked for.
    fn open(&mut self) {
        let path = self.tmp.file();
        store::clear_cache();
        let opened = store::open_for_window(&path, &OpenProgress::default()).unwrap();
        self.s = Session::at(opened.mailbox, 1_792_600_000, 0);
        self.s.path = Some(path.clone());
        let (missing, bodies) = store::content_later(&path);
        self.s.take_bodies(bodies);
        self.s.mark_unavailable(&missing.refs);
        self.s.ask_for_lost_content(&missing.gone);
    }

    fn note(&self, n: u32) -> &Message {
        self.s.mailbox.messages.values().find(|m| m.subject == format!("Note {n}")).unwrap()
    }

    fn folder(&self) -> PathBuf {
        store::blob_dir(&self.tmp.file())
    }

    /// Fetch message `id` (or what the background would) from the server, and take it in.
    fn fetch(&mut self, id: Option<Id>) -> u64 {
        let said = match &self.server {
            Server::Imap(_) => {
                let request = imap_fetch_request(&self.s, self.account, id, 10).unwrap();
                let result = mailcraft_net::fetch_imap(&request, PASSWORD, &AtomicBool::new(false));
                apply_imap_fetch(&mut self.s, result).unwrap()
            }
            Server::Jmap(server) => {
                let request = jmap_fetch_request(&self.s, self.account, id, 10).unwrap();
                let result = block_on(fetch::fetch_messages(&connect(server), &request, &AtomicBool::new(false)));
                apply_jmap_fetch(&mut self.s, result).unwrap()
            }
        };
        said["fetched"].as_u64().unwrap_or(0)
    }

    /// Open note `n` in the window: the message it has the host fetch, if any.
    fn show(&mut self, n: u32) -> Option<Id> {
        let (id, folder) = (self.note(n).id, self.note(n).folder);
        self.s.view.folder = folder;
        self.s.sel.messages = vec![id];
        let _ = self.s.load_for_display(id);
        self.s.fetch_shown(false).map(|(_, id)| id)
    }

    fn waiting(&self) -> usize {
        self.s.mailbox.messages.values().filter(|m| m.unfetched || m.refetch).count()
    }

    fn assert_whole(&mut self, n: u32) {
        let id = self.note(n).id;
        let m = self.s.loaded_message(id).unwrap();
        assert!(m.body.text.contains(&format!("Line of message {n},")), "{}", m.body.text);
        assert!(m.attachments[0].data.starts_with(format!("File of message {n}.").as_bytes()));
        assert!(format!("{:?}", m.all_headers()).contains(&format!("Header-of-message-{n}")), "its header lines");
    }
}

fn connect(server: &StandIn) -> Connection<StandIn> {
    block_on(Connection::connect(server.clone(), SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap()
}

fn both(name: &str) -> [Rig; 2] {
    [Rig::imap(&format!("{name}-imap")), Rig::jmap(&format!("{name}-jmap"))]
}

fn moved(from: &Path, to: &Path) {
    std::fs::rename(from, to).unwrap();
    store::clear_cache();
}

#[test]
fn a_message_opened_after_the_folder_went_is_downloaded_again_and_it_alone() {
    for mut r in both("opened") {
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        assert_eq!(r.waiting(), 0, "the opening asks for nothing");
        assert_eq!(r.fetch(None), 0, "nor does the background");
        let id = r.note(1).id;
        assert_eq!(r.show(1), Some(id));
        assert_eq!(r.waiting(), 1, "the one opened, no other");
        assert_eq!(r.s.fetch_shown(false), None, "asked once while it stays open");
        assert_eq!(r.fetch(Some(id)), 1);
        r.assert_whole(1);
        let m = r.note(1);
        assert!(m.read && m.flag == FlagStatus::Flagged && m.categories == ["Blue category"] && !m.unfetched);
        // Saved, the folder is there again: the next one opened comes too, though its own folder
        // of two digits isn't, and the first is whole.
        store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
        r.open();
        r.assert_whole(1);
        let two = r.note(2).id;
        assert_eq!(r.show(2), Some(two));
        assert_eq!(r.fetch(Some(two)), 1);
        r.assert_whole(2);
        assert_eq!(r.s.mailbox.messages.values().filter(|m| m.account == r.account).count(), COUNT as usize, "no copy");
    }
}

/// The folder went while the window was open: the file still counts all it held as there. The whole
/// of what comes is written, what was in memory and what wasn't looked for too.
#[test]
fn a_message_whose_folder_went_while_it_was_open_is_whole_after_a_restart() {
    for mut r in both("while-open") {
        std::fs::remove_dir_all(r.folder()).unwrap();
        store::clear_cache();
        let id = r.note(1).id;
        assert_eq!(r.show(1), Some(id));
        assert_eq!(r.fetch(Some(id)), 1);
        store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
        r.open();
        r.assert_whole(1);
        assert_eq!((r.show(1), r.waiting()), (None, 0), "nothing of it is asked for again");
    }
}

#[test]
fn a_folder_out_of_reach_asks_for_nothing_and_what_comes_back_is_whole() {
    for mut r in both("away") {
        let (dir, aside) = (r.folder(), r.tmp.0.join("elsewhere"));
        // An empty folder where a drive would be: it isn't plugged in.
        moved(&dir, &aside);
        std::fs::create_dir(&dir).unwrap();
        r.open();
        assert_eq!((r.show(1), r.waiting()), (None, 0));
        std::fs::remove_dir(&dir).unwrap();
        moved(&aside, &dir);
        r.open();
        r.assert_whole(1);
        // The whole drive went while the window was open, the mailbox file with it.
        let file = r.tmp.file();
        moved(&dir, &aside);
        std::fs::rename(&file, r.tmp.0.join("file-elsewhere")).unwrap();
        assert_eq!((r.show(2), r.waiting()), (None, 0));
    }
}

#[test]
fn what_is_only_here_is_left_as_it_is() {
    for mut r in both("kept") {
        let (one, two) = (r.note(1).id, r.note(2).id);
        r.s.mailbox.message_mut(one).unwrap().parts_removed = true;
        let draft = r.s.mailbox.message_mut(two).unwrap();
        // (One no server has.)
        (draft.draft, draft.uid, draft.server) = (true, 0, None);
        store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        assert_eq!((r.show(1), r.show(2), r.waiting()), (None, None, 0));
        assert!(r.note(1).kept.is_some() && r.note(2).kept.is_some(), "named still");
    }
}

/// The draft written on here: `text`, saved.
fn write_on(r: &mut Rig, text: &str) {
    let id = r.note(COUNT).id;
    r.s.run("mail.editDraft", &json!({"id": id})).unwrap();
    r.s.run("compose.set", &json!({"body": text})).unwrap();
    r.s.run("compose.saveDraft", &json!({})).unwrap();
    r.s.run("compose.close", &json!({})).unwrap();
    store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
}

fn earlier(m: &Message) -> bool {
    m.server_draft.as_ref().is_some_and(|d| d.earlier)
}

#[test]
fn a_draft_nobody_changed_here_comes_again_without_a_word() {
    for mut r in both("draft") {
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        let id = r.note(COUNT).id;
        assert!(r.note(COUNT).draft);
        assert_eq!(r.show(COUNT), Some(id));
        assert_eq!(r.fetch(Some(id)), 1);
        r.assert_whole(COUNT);
        assert!(r.note(COUNT).draft && !earlier(r.note(COUNT)));
        r.s.run("mail.editDraft", &json!({"id": id})).unwrap();
        assert!(!r.s.compose.as_ref().unwrap().earlier_draft);
    }
}

#[test]
fn a_draft_whose_changes_are_lost_comes_again_and_says_it_is_an_earlier_version() {
    for mut r in both("draft-changed") {
        let mine = "What I wrote since. ".repeat(100);
        write_on(&mut r, &mine);
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        let id = r.note(COUNT).id;
        assert_eq!(r.show(COUNT), Some(id));
        assert_eq!(r.fetch(Some(id)), 1);
        let m = r.s.loaded_message(id).unwrap();
        assert!(m.body.text.contains(&format!("Line of message {COUNT},")), "{}", m.body.text);
        assert!(m.attachments[0].data.starts_with(format!("File of message {COUNT}.").as_bytes()));
        assert!(r.note(COUNT).draft && earlier(r.note(COUNT)));
        // Said after a restart too, and to whoever goes on writing; saved again, it is theirs.
        store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
        r.open();
        assert!(earlier(r.note(COUNT)));
        r.s.run("mail.editDraft", &json!({"id": id})).unwrap();
        assert!(r.s.compose.as_ref().unwrap().earlier_draft);
        r.s.run("compose.set", &json!({"subject": format!("Note {COUNT}"), "body": mine})).unwrap();
        r.s.run("compose.saveDraft", &json!({})).unwrap();
        assert!(!earlier(r.note(COUNT)));
        assert!(r.s.compose.as_ref().unwrap().earlier_draft, "said while it is open");
    }
}

/// The content files that hold `words`, under `dir`.
fn files_with(dir: &Path, words: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_with(&path, words));
        } else if String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains(words) {
            found.push(path);
        }
    }
    found
}

/// Its folder, or the file of its text alone, was only away: there again by the time its server
/// answers, what its owner wrote stays, and is there after a restart.
#[test]
fn a_draft_whose_text_is_back_before_its_server_answers_keeps_it() {
    for folder in [true, false] {
        for mut r in both(if folder { "draft-back" } else { "draft-file-back" }) {
            let mine = "What I wrote since. ".repeat(100);
            write_on(&mut r, &mine);
            let away = if folder { vec![r.folder()] } else { files_with(&r.folder(), "What I wrote since.") };
            assert!(!away.is_empty());
            let aside = |n: usize| r.tmp.0.join(format!("aside-{n}"));
            let there: Vec<(PathBuf, PathBuf)> = away.into_iter().enumerate().map(|(n, from)| (from, aside(n))).collect();
            for (from, to) in &there {
                moved(from, to);
            }
            r.open();
            let id = r.note(COUNT).id;
            assert_eq!(r.show(COUNT), Some(id));
            for (from, to) in &there {
                moved(to, from);
            }
            assert_eq!(r.fetch(Some(id)), 0, "its server's text isn't taken");
            assert!(r.s.loaded_message(id).unwrap().body.text.contains(mine.trim()));
            assert!(!r.note(COUNT).unfetched && !earlier(r.note(COUNT)));
            store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
            r.open();
            assert!(r.s.loaded_message(id).unwrap().body.text.contains(mine.trim()));
            assert_eq!((r.show(COUNT), r.waiting()), (None, 0));
        }
    }
}

/// Who it goes to and what it is about are in the mailbox file: only the text comes from the server.
#[test]
fn a_draft_whose_text_is_lost_keeps_the_subject_and_recipients_given_to_it_here() {
    for mut r in both("draft-fields") {
        let id = r.note(COUNT).id;
        r.s.run("mail.editDraft", &json!({"id": id})).unwrap();
        r.s.run("compose.set", &json!({"subject": "Mine", "to": "kit@example.org", "body": "What I wrote since. ".repeat(100)})).unwrap();
        r.s.run("compose.saveDraft", &json!({})).unwrap();
        r.s.run("compose.close", &json!({})).unwrap();
        store::save(&r.tmp.file(), &r.s.mailbox).unwrap();
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        r.s.view.folder = r.s.mailbox.message(id).unwrap().folder;
        r.s.sel.messages = vec![id];
        assert_eq!(r.s.fetch_shown(false).map(|(_, id)| id), Some(id));
        assert_eq!(r.fetch(Some(id)), 1);
        let m = r.s.loaded_message(id).unwrap();
        assert_eq!((m.subject.as_str(), m.to.len(), m.to[0].email.as_str()), ("Mine", 1, "kit@example.org"));
        assert!(m.body.text.contains(&format!("Line of message {COUNT},")) && earlier(&m), "{}", m.body.text);
        assert!(m.attachments[0].data.starts_with(format!("File of message {COUNT}.").as_bytes()));
    }
}

#[test]
fn a_draft_changed_here_that_can_be_read_is_never_replaced() {
    for mut r in both("draft-readable") {
        // Short enough to be in the mailbox file: only its attachment goes with the folder.
        write_on(&mut r, "What I wrote since.");
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        assert_eq!((r.show(COUNT), r.waiting()), (None, 0));
        let m = r.note(COUNT);
        assert!(m.body.text.contains("What I wrote since.") && !earlier(m));
    }
}

#[test]
fn a_message_its_server_has_no_more_stays_and_is_asked_for_only_when_opened() {
    for mut r in both("not-there") {
        let id = r.note(1).id;
        std::fs::remove_dir_all(r.folder()).unwrap();
        r.open();
        match &r.server {
            Server::Imap(imap) => imap.world().mailboxes[0].messages.clear(),
            Server::Jmap(server) => {
                let there = r.note(1).server.as_ref().unwrap().id.clone();
                server.with(|d| {
                    d.remove(&there);
                });
            }
        }
        assert_eq!(r.show(1), Some(id));
        assert_eq!(r.fetch(Some(id)), 0);
        let m = r.note(1);
        assert!(m.kept.as_deref().is_some_and(|k| k.text.is_some()), "named still");
        assert!(m.read && m.flag == FlagStatus::Flagged && m.attachments.len() == 1);
        assert_eq!(r.s.fetch_shown(false), None, "not again while it stays open");
    }
}

/// Its UIDVALIDITY changed: the UID may be another message's now, so nothing is taken for it.
#[test]
fn an_imap_folder_numbered_anew_gives_no_other_message_in_its_place() {
    let mut r = Rig::imap("numbered-anew");
    let id = r.note(1).id;
    std::fs::remove_dir_all(r.folder()).unwrap();
    r.open();
    if let Server::Imap(imap) = &r.server {
        let mut world = imap.world();
        world.mailboxes[0].uid_validity = 12;
        world.mailboxes[0].messages[0].body = mail(5);
    }
    assert_eq!(r.show(1), Some(id));
    assert_eq!(r.fetch(Some(id)), 0);
    assert_eq!(r.note(1).id, id);
    assert!(r.note(1).kept.as_deref().is_some_and(|k| k.text.is_some()));
}
