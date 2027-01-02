// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A command that puts another mailbox in place of the owner's and then fails, or is refused for
//! an agent, gives back the steps to undo and redo, and Undo Send, with the mailbox (#3417). So it
//! does the groups of the message list the owner had collapsed.
//! Invented people and servers.

use std::sync::Arc;

use mailcraft_model::{Account, FlagStatus, FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

use crate::agent::Class;
use crate::{CmdError, CmdResult, CommandSpec, Registry, Session};

const T0: i64 = 1_800_000_000;

struct Desk {
    s: Session,
    account: Id,
    message: Id,
}

/// An IMAP account with one message, which was flagged and marked read: the flag can be undone,
/// the read mark redone. Sending waits 30 seconds.
fn desk() -> Desk {
    let mut s = Session::at(Mailbox::with_local_account("", ""), T0, 0);
    let account = s
        .run("account.add", &json!({"email": "avery@mail.example", "incoming": {"host": "imap.mail.example"}, "outgoing": {"host": "smtp.mail.example", "port": 587, "security": "starttls"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let message = s.mailbox.add_message(Message { account, folder, ..Default::default() }).unwrap();
    s.run("sync.waitBeforeSending", &json!({"seconds": 30})).unwrap();
    s.run("mail.flag", &json!({"ids": [message]})).unwrap();
    s.run("mail.markRead", &json!({"ids": [message]})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    let d = Desk { s, account, message };
    assert_eq!(d.marks(), (true, false), "flagged, and unread again");
    d
}

impl Desk {
    /// Whether the message is flagged, and whether it is read.
    fn marks(&self) -> (bool, bool) {
        let m = self.s.mailbox.message(self.message).unwrap();
        (m.flag == FlagStatus::Flagged, m.read)
    }

    fn send(&mut self) -> Id {
        self.s.run("mail.new", &json!({"to": "maya@lumen.example", "subject": "Hello", "body": "Hi", "account": self.account})).unwrap();
        self.s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap()
    }

    fn as_agent(&mut self, id: &str, params: &Value, allow: &[Class]) -> CmdResult {
        self.s.agent = Some(allow.to_vec());
        let r = self.s.run(id, params);
        self.s.agent = None;
        r
    }

    /// What the owner may undo and redo, the count of the steps, and the message Undo Send waits on.
    fn steps(&self) -> (Option<&'static str>, Option<&'static str>, usize, usize, u64, Option<(Id, i64)>, bool) {
        let s = &self.s;
        (s.undo_label(), s.redo_label(), s.history.len(), s.redo.len(), s.undo_steps_moved(), s.undo_send_wait(), s.undo_send_latest())
    }
}

/// Another mailbox, as `file.open` takes it, with a message in its Outbox or with none at all.
fn another(waiting: bool) -> Value {
    let mut m = Mailbox::default();
    let account = m.add_account(Account { email: "eve@example.org".into(), ..Default::default() });
    if waiting {
        let folder = m.folder_of_kind(account, FolderKind::Outbox).unwrap();
        m.add_message(Message { account, folder, ..Default::default() }).unwrap();
    }
    json!({"name": "Another", "data": mailcraft_charset::base64::STANDARD.encode(crate::io::write_mailbox(&m).unwrap())})
}

/// The commands refused once the other mailbox is in place, with what the agent is allowed.
fn refused() -> [(&'static str, Value, Vec<Class>); 3] {
    [
        ("file.new", json!({}), vec![Class::Mailbox]),
        ("file.open", another(false), vec![Class::Mailbox]),
        ("file.open", another(true), vec![Class::Mailbox, Class::Delete]),
    ]
}

#[test]
fn a_refused_file_new_or_open_leaves_the_steps_to_undo_and_redo() {
    for (id, params, allow) in refused() {
        let mut d = desk();
        let (before, openings) = (d.steps(), d.s.openings());
        assert!(d.as_agent(id, &params, &allow).is_err(), "{id}");
        assert_ne!(d.s.openings(), openings, "{id}: refused once the other mailbox was in place");
        assert_eq!(d.steps(), before, "{id}");
        // They do what they did, in either direction.
        d.s.run("edit.redo", &json!({})).unwrap();
        assert_eq!(d.marks(), (true, true), "{id}");
        d.s.run("edit.undo", &json!({})).unwrap();
        d.s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(d.marks(), (false, false), "{id}");
    }
}

#[test]
fn a_refused_file_new_or_open_leaves_undo_send() {
    for (id, params, allow) in refused() {
        let mut d = desk();
        let sent = d.send();
        let before = d.steps();
        assert_eq!((before.5, before.6), (Some((sent, T0 + 30)), true));
        assert!(d.as_agent(id, &params, &allow).is_err(), "{id}");
        // (Still the last thing done too: Ctrl+Z takes the send back, and no earlier step.)
        assert_eq!(d.steps(), before, "{id}");
        d.s.run("compose.undoSend", &json!({})).unwrap();
        assert_eq!(d.s.compose.as_ref().unwrap().subject, "Hello", "{id}");
        let outbox = d.s.mailbox.folder_of_kind(d.account, FolderKind::Outbox).unwrap();
        assert_eq!(d.s.mailbox.messages_in(outbox).count(), 0, "{id}: it doesn't go");
    }
}

/// Collapsed groups are kept by folder, in the preferences: another mailbox in place of this one
/// lets go of them.
#[test]
fn a_refused_file_new_or_open_leaves_the_groups_collapsed() {
    for (id, params, allow) in refused() {
        let mut d = desk();
        let inbox = d.s.mailbox.folder_of_kind(d.account, FolderKind::Inbox).unwrap();
        d.s.run("folder.select", &json!({"id": inbox})).unwrap();
        let group = d.s.rows().iter().find_map(|row| row.group.clone()).unwrap();
        d.s.run("view.collapseGroup", &json!({"group": group})).unwrap();
        let collapsed = d.s.prefs.collapsed_groups.clone();
        assert!(collapsed.contains_key(&inbox), "{id}");
        assert!(d.as_agent(id, &params, &allow).is_err(), "{id}");
        assert_eq!(d.s.prefs.collapsed_groups, collapsed, "{id}");
        d.s.run(id, &params).unwrap();
        assert!(d.s.prefs.collapsed_groups.is_empty(), "{id}: gone with the mailbox once it goes through");
    }
}

/// With a group collapsed, the message selected in another group is still the one read, and the
/// next command takes it, before anything asks for the list again.
#[test]
fn after_a_refused_file_new_or_open_the_next_command_takes_the_message_selected() {
    for (id, params, allow) in refused() {
        let mut d = desk();
        let folder = d.s.mailbox.folder_of_kind(d.account, FolderKind::Inbox).unwrap();
        let today = d.s.mailbox.add_message(Message { account: d.account, folder, received: T0, ..Default::default() }).unwrap();
        d.s.run("mail.flag", &json!({"ids": [today]})).unwrap();
        d.s.run("folder.select", &json!({"id": folder})).unwrap();
        let group = d.s.rows().iter().find(|row| row.id == d.message).and_then(|row| row.group.clone()).unwrap();
        d.s.run("mail.select", &json!({"ids": [today]})).unwrap();
        d.s.run("view.collapseGroup", &json!({"group": group})).unwrap();
        assert_eq!(d.s.reading(), Some(today), "{id}");
        assert!(d.as_agent(id, &params, &allow).is_err(), "{id}");
        assert_eq!(d.s.reading(), Some(today), "{id}");
        d.s.run("mail.reply", &json!({})).unwrap_or_else(|e| panic!("{id}: {e}"));
    }
}

/// The other mailbox starts without the old one's steps, whoever opened it, and nothing of them is
/// kept behind it.
#[test]
fn a_file_open_that_goes_through_starts_without_steps() {
    for agent in [false, true] {
        let mut d = desk();
        d.send();
        let params = another(true);
        if agent {
            d.as_agent("file.open", &params, &[Class::Mailbox, Class::Delete, Class::Send]).unwrap();
        } else {
            d.s.run("file.open", &params).unwrap();
        }
        let steps = d.steps();
        assert_eq!((steps.0, steps.1, steps.2, steps.3, steps.5, steps.6), (None, None, 0, 0, None, false), "agent: {agent}");
        // A command that fails later gives none of them back.
        assert!(d.s.run("compose.undoSend", &json!({})).is_err());
        assert_eq!(d.steps(), steps, "agent: {agent}");
    }
}

/// Puts another mailbox in place by a command run inside it, or, with `itself`, on its own;
/// with `twice`, one more after a change to that. Then it fails if told to.
fn opens_inside(s: &mut Session, v: &Value) -> CmdResult {
    let open = |s: &mut Session| {
        if v["itself"] == true {
            s.replace_mailbox(Mailbox::with_local_account("", ""), None);
            Ok(json!({}))
        } else {
            s.run("file.new", &json!({}))
        }
    };
    open(s)?;
    if v["twice"] == true {
        s.run("folder.new", &json!({"name": "Of the first one"}))?;
        open(s)?;
    }
    if v["fails"] == true { Err(CmdError::Failed("and then it fails".into())) } else { Ok(json!({})) }
}

#[test]
fn steps_come_back_from_a_command_run_inside_one_that_fails() {
    for (itself, twice) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut d = desk();
        d.send();
        let mut specs = crate::cmd::registry().all().to_vec();
        specs.push(CommandSpec::new("test.opensInside", "Opens Inside", "Test", opens_inside).pure());
        d.s.registry = Arc::new(Registry::new(specs));
        let before = d.steps();
        assert!(d.s.run("test.opensInside", &json!({"itself": itself, "twice": twice, "fails": true})).is_err());
        assert_eq!(d.steps(), before, "itself: {itself}, twice: {twice}");
        d.s.run("test.opensInside", &json!({"itself": itself, "twice": twice, "fails": false})).unwrap();
        let steps = d.steps();
        assert_eq!((steps.0, steps.1, steps.2, steps.3, steps.5, steps.6), (None, None, 0, 0, None, false), "itself: {itself}, twice: {twice}");
    }
}
