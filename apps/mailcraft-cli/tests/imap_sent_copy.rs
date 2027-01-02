// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message sent from an IMAP account ends with exactly one copy in the server's mailbox for sent
//! mail, whatever became of the run that sent it (#2657): one the server wouldn't take, one whose
//! connection went before or while the copy was on its way, and one whose run was cut off after
//! sending all wait to go up, and the next run puts the copy there once. Until then the message
//! is not taken for one the server has. Fake servers and invented mail only.
#![cfg(not(target_arch = "wasm32"))]

#[allow(dead_code)]
#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeSmtp, ImapWorld, SmtpWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{SyncTotals, apply_sync, apply_sync_part, sync_request};
use mailcraft_model::sync::SyncResult;
use mailcraft_model::{FolderKind, Id, Mailbox, Message, Pending, Queued};
use serde_json::json;

const PASSWORD: &str = "hunter2";

fn mailbox(raw: &str, flags: &str, uid_validity: u32) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages: Vec::new(), refuse_open: false, next_uid: 0 }
}

/// The problems an answer to taking in a run tells.
fn said(taken: &serde_json::Value) -> Vec<String> {
    taken["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str().map(str::to_string)).collect()
}

struct Rig {
    imap: FakeImap,
    smtp: FakeSmtp,
    s: Session,
    account: Id,
}

impl Rig {
    fn new() -> Rig {
        Rig::with(true)
    }

    /// With a server that says where it put an appended message (UIDPLUS) or not.
    fn with(uidplus: bool) -> Rig {
        let imap = Fake::imap(ImapWorld {
            user: "ada@example.org".into(),
            password: PASSWORD.into(),
            uidplus,
            can_move: true,
            mailboxes: vec![
                mailbox("INBOX", "\\HasNoChildren", 11),
                mailbox("Sent", "\\HasNoChildren \\Sent", 21),
                mailbox("Projects", "\\HasNoChildren", 31),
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
        let mut rig = Rig { imap, smtp, s, account };
        // The folders follow the server's mailboxes before anything is sent.
        rig.sync();
        rig
    }

    fn send(&mut self, subject: &str) -> Id {
        let made = json!({"account": self.account, "to": "kit@example.org", "subject": subject, "body": "Hello."});
        self.s.run("mail.new", &made).unwrap();
        self.s.run("compose.send", &json!({})).unwrap();
        self.titled(subject)
    }

    /// One whole run, every piece taken in; returns the problems it told, and those taking it in
    /// told.
    fn sync(&mut self) -> Vec<String> {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let result = mailcraft_net::sync(&request);
        said(&apply_sync(&mut self.s, result).unwrap())
    }

    /// A run that only sends up what waits, and brings nothing down.
    fn push(&mut self) -> Vec<String> {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        request.push_only = true;
        let result = mailcraft_net::sync(&request);
        said(&apply_sync(&mut self.s, result).unwrap())
    }

    /// A run whose pieces are taken in until `last` is, and no further: the program was closed or
    /// stopped there, whatever the run went on to do on the server.
    fn sync_cut_after(&mut self, last: impl Fn(&SyncResult) -> bool) {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let (mut totals, mut over) = (SyncTotals::default(), false);
        mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| {
            if over {
                return;
            }
            over = last(&piece);
            apply_sync_part(&mut self.s, &mut totals, piece).unwrap();
        });
        assert!(over, "the run never said that much");
    }

    /// A whole run, every piece taken in, with `then` done here once the piece that `after` is
    /// true of has been: the owner did it while the run went on.
    fn sync_doing(&mut self, after: impl Fn(&SyncResult) -> bool, then: impl FnOnce(&mut Session)) -> Vec<String> {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let (mut totals, mut then, mut errors) = (SyncTotals::default(), Some(then), Vec::new());
        mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| {
            let now = after(&piece);
            errors.extend(said(&apply_sync_part(&mut self.s, &mut totals, piece).unwrap()));
            if now && let Some(then) = then.take() {
                then(&mut self.s);
            }
        });
        assert!(then.is_none(), "the run never said that much");
        errors
    }

    /// How many messages here are titled `subject`.
    fn here(&self, subject: &str) -> usize {
        self.s.mailbox.messages.values().filter(|m| m.account == self.account && m.subject == subject).count()
    }

    fn titled(&self, subject: &str) -> Id {
        let ids: Vec<Id> = self.s.mailbox.messages.values().filter(|m| m.account == self.account && m.subject == subject).map(|m| m.id).collect();
        assert_eq!(ids.len(), 1, "{subject} here once");
        ids[0]
    }

    fn message(&self, id: Id) -> &Message {
        self.s.mailbox.message(id).unwrap()
    }

    fn in_sent_items(&self, id: Id) -> bool {
        self.s.mailbox.folder_of_kind(self.account, FolderKind::Sent) == Some(self.message(id).folder)
    }

    /// Its copy waits to go up.
    fn waits(&self, id: Id) -> bool {
        self.s.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { message, .. } if *message == id))
    }

    /// How many copies the server's mailbox for sent mail has of the message `subject`.
    fn copies_there(&self, subject: &str) -> usize {
        let needle = format!("Subject: {subject}\r\n");
        let world = self.imap.world();
        world
            .mailboxes
            .iter()
            .filter(|m| m.raw == "Sent")
            .flat_map(|m| m.messages.iter())
            .filter(|m| String::from_utf8_lossy(&m.body).contains(&needle))
            .count()
    }

    /// How many copies of the message `subject` the server's mailbox `raw` has, not deleted.
    fn copies_in(&self, raw: &str, subject: &str) -> usize {
        let needle = format!("Subject: {subject}\r\n");
        let world = self.imap.world();
        let in_it = |m: &&FakeMailbox| m.raw == raw || raw.is_empty();
        world
            .mailboxes
            .iter()
            .filter(in_it)
            .flat_map(|m| m.messages.iter())
            .filter(|m| !m.has("\\Deleted") && String::from_utf8_lossy(&m.body).contains(&needle))
            .count()
    }

    fn folder_named(&self, name: &str) -> Id {
        self.s.mailbox.folders.iter().find(|f| f.account == self.account && f.name == name).map(|f| f.id).unwrap()
    }

    fn delivered(&self) -> usize {
        self.smtp.world().delivered.len()
    }

    /// The message is in Sent Items with the UID of its one copy on the server, and nothing waits.
    fn settled(&self, id: Id, subject: &str) {
        let m = self.message(id);
        assert!(self.in_sent_items(id), "in Sent Items");
        assert_eq!(self.copies_there(subject), 1, "one copy on the server");
        assert!(m.uid != 0 && m.synced.is_some_and(|s| s.uid == m.uid), "known by its UID there: {:?} {:?}", m.uid, m.synced);
        assert!(!self.waits(id), "nothing waits to go up");
        assert!(m.placed.is_empty());
    }
}

#[test]
fn a_copy_that_goes_up_at_once_is_there_once_and_nothing_waits() {
    let mut rig = Rig::new();
    let id = rig.send("Plain");
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!(rig.delivered(), 1);
    rig.settled(id, "Plain");
    // Another run changes nothing.
    assert_eq!(rig.sync(), Vec::<String>::new());
    rig.settled(id, "Plain");
}

#[test]
fn a_copy_the_server_refused_waits_and_the_next_run_puts_it_there_once() {
    let mut rig = Rig::new();
    let id = rig.send("Refused");
    rig.imap.world().refuse = vec!["APPEND".into()];
    let errors = rig.sync();
    assert!(errors.iter().any(|e| e.starts_with("Couldn't keep a copy of \"Refused\" on the server")), "{errors:?}");
    assert_eq!((rig.delivered(), rig.copies_there("Refused")), (1, 0));
    // Sent, in Sent Items, and still not on the server: never taken for a copy there is.
    assert!(rig.in_sent_items(id) && rig.waits(id));
    rig.imap.world().refuse.clear();
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!(rig.delivered(), 1, "sent once");
    rig.settled(id, "Refused");
}

#[test]
fn a_copy_refused_again_stays_in_sent_items_on_this_computer_only() {
    let mut rig = Rig::new();
    let id = rig.send("Twice refused");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    let errors = rig.sync();
    // One line, saying it is final (#2657 review).
    let lines: Vec<&String> = errors.iter().filter(|e| e.contains("Twice refused")).collect();
    assert!(lines.len() == 1 && lines[0].ends_with(". It won't be tried again."), "{errors:?}");
    // Said twice; the message stays where it is, kept here.
    assert!(rig.in_sent_items(id) && !rig.waits(id));
    assert!(rig.message(id).synced.is_none() && rig.message(id).placed.is_empty());
    rig.imap.world().refuse.clear();
    rig.sync();
    assert_eq!(rig.copies_there("Twice refused"), 0);
    assert!(rig.in_sent_items(id));
}

#[test]
fn a_connection_lost_before_the_copy_set_out_leaves_it_waiting() {
    let mut rig = Rig::new();
    let id = rig.send("Before");
    // The incoming server ends the session at the list of folders, before the copy goes.
    rig.imap.world().hang_up_on = Some("LIST".into());
    assert!(!rig.sync().is_empty());
    assert_eq!((rig.delivered(), rig.copies_there("Before")), (1, 0));
    assert!(rig.in_sent_items(id) && rig.waits(id));
    rig.imap.world().hang_up_on = None;
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!(rig.delivered(), 1);
    rig.settled(id, "Before");
}

#[test]
fn a_connection_lost_while_the_copy_was_on_its_way_never_makes_a_second() {
    for arrived in [true, false] {
        let mut rig = Rig::new();
        let id = rig.send("On its way");
        if arrived {
            // The server keeps it, and hangs up before it says so.
            rig.imap.world().hang_up_after = Some("APPEND".into());
        } else {
            rig.imap.world().hang_up_on = Some("APPEND".into());
        }
        assert!(!rig.sync().is_empty());
        assert_eq!(rig.copies_there("On its way"), usize::from(arrived));
        assert!(rig.in_sent_items(id) && rig.waits(id), "arrived: {arrived}");
        rig.imap.world().hang_up_on = None;
        assert_eq!(rig.sync(), Vec::<String>::new());
        rig.settled(id, "On its way");
        assert_eq!(rig.delivered(), 1);
    }
}

/// A server whose search says OK and finds nothing by `Message-ID`, though the mailbox holds the
/// message, as one does whose index leaves header fields out. The copy is found by reading the
/// newest messages' headers instead.
#[test]
fn a_server_that_cannot_search_by_message_id_never_gets_a_second_copy() {
    for uidplus in [true, false] {
        for arrived in [true, false] {
            let mut rig = Rig::with(uidplus);
            rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
            // Mail there already, known here and not.
            let earlier = rig.send("Earlier");
            assert_eq!(rig.sync(), Vec::<String>::new());
            rig.settled(earlier, "Earlier");
            let id = rig.send("Kept once");
            if arrived {
                rig.imap.world().hang_up_after = Some("APPEND".into());
            } else {
                rig.imap.world().hang_up_on = Some("APPEND".into());
            }
            assert!(!rig.sync().is_empty());
            assert!(rig.waits(id), "uidplus: {uidplus}, arrived: {arrived}");
            rig.imap.world().hang_up_on = None;
            assert_eq!(rig.sync(), Vec::<String>::new());
            assert_eq!(rig.copies_there("Kept once"), 1, "uidplus: {uidplus}, arrived: {arrived}");
            rig.settled(id, "Kept once");
            assert_eq!((rig.delivered(), rig.copies_there("Earlier")), (2, 1));
        }
    }
}

/// ...however much was sent from another program meanwhile, and whatever this computer knew of the
/// mailbox before: nothing at all, or only the newest its limit lets down. One command looks at the
/// newest there, and the run that asks settles it, one that only sends up too: the copy never
/// waits for mail to come down first (#3392 review).
#[test]
fn a_copy_is_found_below_much_newer_mail_or_goes_up_at_once() {
    // Whether Sent had mail before, the limit, how many came after the copy, and how many UIDs
    // were used up between.
    for (had, limit, others, gap) in [(true, 500, 60, 0), (true, 500, 3, 1_500), (false, 500, 60, 0), (true, 100, 150, 0), (true, 500, 1_200, 0)] {
        for arrived in [true, false] {
            let case = format!("had: {had}, limit: {limit}, others: {others}, gap: {gap}, arrived: {arrived}");
            let mut rig = Rig::new();
            rig.s.prefs.sync_limit = limit;
            rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
            if had {
                let earlier = rig.send("Earlier");
                assert_eq!(rig.sync(), Vec::<String>::new());
                rig.settled(earlier, "Earlier");
            }
            let id = rig.send("Far down");
            if arrived {
                rig.imap.world().hang_up_after = Some("APPEND".into());
            } else {
                rig.imap.world().hang_up_on = Some("APPEND".into());
            }
            assert!(!rig.sync().is_empty());
            rig.imap.world().hang_up_on = None;
            sent_elsewhere(&rig, others, gap);
            let before = rig.imap.world().log.len();
            assert_eq!(rig.push(), Vec::<String>::new(), "{case}");
            rig.settled(id, "Far down");
            {
                let world = rig.imap.world();
                let looks = world.log.iter().skip(before).filter(|line| line.contains("HEADER.FIELDS")).count();
                assert_eq!(looks, 1, "{case}");
            }
            for _ in 0..2 {
                assert_eq!(rig.sync(), Vec::<String>::new(), "{case}");
                rig.settled(id, "Far down");
            }
            assert_eq!((rig.here("Far down"), rig.here(&format!("Other {others}"))), (1, 1), "{case}");
        }
    }
}

/// A copy just put on a server that doesn't say where is found at once, though more mail left the
/// mailbox meanwhile than came (#3392 review).
#[test]
fn a_copy_just_put_there_is_found_though_much_older_mail_left_meanwhile() {
    let mut rig = Rig::with(false);
    rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
    let id = rig.send("Among them");
    rig.imap.world().hang_up_on = Some("APPEND".into());
    assert!(!rig.sync().is_empty());
    sent_elsewhere(&rig, 60, 0);
    {
        let mut world = rig.imap.world();
        world.hang_up_on = None;
        world.meanwhile = vec![
            ("APPEND".into(), Box::new(|world| drop(world.mailbox("Sent").messages.drain(..50)))),
            ("SEARCH".into(), Box::new(|world| file_elsewhere(world, 20, 0))),
        ];
    }
    assert_eq!(rig.push(), Vec::<String>::new());
    assert!(rig.imap.world().meanwhile.is_empty());
    rig.settled(id, "Among them");
}

/// Two copies wait. The server files the second itself while the first goes up, and its search
/// doesn't find it: what came since the newest messages were read is read as well (#3392 review).
#[test]
fn a_copy_filed_there_while_another_goes_up_is_not_put_there_again() {
    let mut rig = Rig::new();
    rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
    sent_elsewhere(&rig, 3, 0);
    rig.imap.world().hang_up_on = Some("APPEND".into());
    let first = rig.send("First");
    rig.sync();
    let second = rig.send("Second");
    rig.sync();
    assert!(rig.waits(first) && rig.waits(second));
    let message_id = rig.message(second).message_id.trim_matches(['<', '>']).to_string();
    let filed = move |world: &mut ImapWorld| {
        file_elsewhere(world, 1, 0);
        let copy = world.mailbox("Sent").messages.last_mut().unwrap();
        copy.body = String::from_utf8_lossy(&copy.body).replace("Other 1", "Second").replace("other1@example.org", &message_id).into_bytes();
    };
    let before = {
        let mut world = rig.imap.world();
        world.hang_up_on = None;
        world.meanwhile = vec![("APPEND".into(), Box::new(filed))];
        world.log.len()
    };
    assert_eq!(rig.push(), Vec::<String>::new());
    rig.settled(first, "First");
    rig.settled(second, "Second");
    // The whole look back is read once: the second time only what came since.
    let looks: Vec<String> = rig.imap.world().log.iter().skip(before).filter(|line| line.contains("HEADER.FIELDS")).cloned().collect();
    assert!(looks.len() == 2 && looks[0].contains(" FETCH 1:* ") && looks[1].contains(" FETCH 4:* "), "{looks:?}");
}

/// Two copies wait, and the server has the second already. It is deleted from another program after
/// the newest messages were read, while the first goes up: it isn't taken for the message's copy,
/// which would go with it (#3392 review).
#[test]
fn a_copy_deleted_from_another_program_since_it_was_read_is_not_taken_for_the_copy() {
    let mut rig = Rig::new();
    rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
    rig.imap.world().hang_up_on = Some("APPEND".into());
    let first = rig.send("First");
    rig.sync();
    let second = rig.send("Second");
    rig.sync();
    assert!(rig.waits(first) && rig.waits(second));
    let message_id = rig.message(second).message_id.trim_matches(['<', '>']).to_string();
    sent_elsewhere(&rig, 1, 0);
    {
        let mut world = rig.imap.world();
        world.hang_up_on = None;
        let copy = world.mailbox("Sent").messages.last_mut().unwrap();
        copy.body = String::from_utf8_lossy(&copy.body).replace("Other 1", "Second").replace("other1@example.org", &message_id).into_bytes();
        world.meanwhile = vec![("APPEND".into(), Box::new(|world| world.mailbox("Sent").messages[0].flags.push_str(" \\Deleted")))];
    }
    assert_eq!(rig.push(), Vec::<String>::new());
    rig.settled(first, "First");
    for _ in 0..2 {
        assert_eq!((rig.copies_in("Sent", "Second"), rig.here("Second")), (1, 1));
        assert!(rig.in_sent_items(second) && !rig.waits(second) && rig.message(second).uid > 1, "{}", rig.message(second).uid);
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
}

/// A server that finds nothing and won't say what its newest messages are hasn't said that the copy
/// isn't there: it waits, is said, and is there once in the end (#3392 review).
#[test]
fn a_copy_waits_while_the_server_refuses_to_say_what_its_newest_messages_are() {
    for arrived in [true, false] {
        let mut rig = Rig::new();
        rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
        sent_elsewhere(&rig, 3, 0);
        let id = rig.send("Not known");
        if arrived {
            rig.imap.world().hang_up_after = Some("APPEND".into());
        } else {
            rig.imap.world().hang_up_on = Some("APPEND".into());
        }
        assert!(!rig.sync().is_empty());
        {
            let mut world = rig.imap.world();
            world.hang_up_on = None;
            world.refuse = vec!["HEADER.FIELDS".into()];
        }
        let errors = rig.push();
        assert!(errors.iter().any(|e| e.starts_with("Couldn't look for \"Not known\" in \"Sent\" on the server")), "arrived: {arrived}: {errors:?}");
        assert_eq!(rig.copies_there("Not known"), usize::from(arrived));
        assert!(rig.waits(id), "arrived: {arrived}");
        rig.imap.world().refuse.clear();
        assert_eq!(rig.sync(), Vec::<String>::new(), "arrived: {arrived}");
        rig.settled(id, "Not known");
    }
}

/// Mail sent from another program: `count` messages above what the server's Sent has, `gap` UIDs on.
fn sent_elsewhere(rig: &Rig, count: u32, gap: u32) {
    file_elsewhere(&mut rig.imap.world(), count, gap);
}

/// [`sent_elsewhere`], on the server's side.
fn file_elsewhere(world: &mut ImapWorld, count: u32, gap: u32) {
    let sent = world.mailbox("Sent");
    let last = sent.messages.iter().map(|m| m.uid).max().unwrap_or(0).saturating_add(gap);
    sent.messages.extend((1..=count).map(|n| {
        fake::FakeMessage {
            uid: last + n,
            flags: "\\Seen".into(),
            internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
            body: format!(
                "From: ada@example.org\r\nTo: kit@example.org\r\nSubject: Other {n}\r\nMessage-ID: <other{n}@example.org>\r\n\r\nHello.\r\n"
            )
            .into_bytes(),
            claimed_size: None,
        }
    }));
}

/// A server that files what goes through it itself has the message in Sent already, without the
/// marker, when the copy never got there. It is the message that was sent, known by its
/// Message-ID: taken for the copy, whether the server's search finds it or it is read, so that
/// there is one (#2657, #3392 review).
#[test]
fn the_copy_the_server_filed_itself_is_taken_whether_the_search_finds_it_or_not() {
    for blind in [false, true] {
        let mut rig = Rig::new();
        if blind {
            rig.imap.world().search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
        }
        let id = rig.send("Filed there");
        rig.imap.world().hang_up_on = Some("APPEND".into());
        assert!(!rig.sync().is_empty());
        rig.imap.world().hang_up_on = None;
        let message_id = rig.message(id).message_id.trim_matches(['<', '>']).to_string();
        sent_elsewhere(&rig, 1, 0);
        for m in &mut rig.imap.world().mailbox("Sent").messages {
            m.body = String::from_utf8_lossy(&m.body).replace("Other 1", "Filed there").replace("other1@example.org", &message_id).into_bytes();
        }
        assert_eq!(rig.sync(), Vec::<String>::new(), "blind: {blind}");
        rig.settled(id, "Filed there");
        assert_eq!(rig.here("Filed there"), 1, "blind: {blind}");
    }
}

/// A mailbox with more sent mail than is kept here has older messages this computer never heard of.
/// The copy of an ordinary send goes there with no look for one, so none of their headers is read,
/// whether the server says where it put the copy or not.
#[test]
fn an_ordinary_send_reads_no_header_of_older_mail_that_is_not_kept_here() {
    for uidplus in [true, false] {
        let mut rig = Rig::new();
        {
            let mut world = rig.imap.world();
            world.uidplus = uidplus;
            world.search_blind_to = vec!["Message-ID".into(), "X-MailCraft-Place".into()];
            world.mailbox("Sent").messages.extend((1..=540).map(|n| {
                fake::FakeMessage {
                    uid: n,
                    flags: "\\Seen".into(),
                    internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
                    body: format!(
                        "From: ada@example.org\r\nTo: kit@example.org\r\nSubject: Old {n}\r\nMessage-ID: <old{n}@example.org>\r\n\r\nHello.\r\n"
                    )
                    .into_bytes(),
                    claimed_size: None,
                }
            }));
        }
        assert_eq!(rig.sync(), Vec::<String>::new());
        assert_eq!((rig.here("Old 1"), rig.here("Old 540")), (0, 1), "only the newest are kept");
        let before = rig.imap.world().log.len();
        let id = rig.send("New");
        assert_eq!(rig.sync(), Vec::<String>::new());
        rig.settled(id, "New");
        let world = rig.imap.world();
        let asked: Vec<&String> = world.log.iter().skip(before).collect();
        assert!(asked.iter().any(|line| line.contains("APPEND")), "{asked:?}");
        assert!(!asked.iter().any(|line| line.contains("BODY.PEEK[HEADER") || line.contains("SEARCH")), "{asked:?}");
    }
}

#[test]
fn a_run_cut_off_after_sending_leaves_the_copy_waiting_and_the_next_puts_it_there_once() {
    for appended in [false, true] {
        let mut rig = Rig::new();
        let id = rig.send("Cut off");
        if !appended {
            // The copy never set out.
            rig.imap.world().hang_up_on = Some("LIST".into());
        }
        // Only the piece that says it was sent is taken in: the program was closed there.
        rig.sync_cut_after(|piece| !piece.sent.is_empty());
        assert_eq!(rig.copies_there("Cut off"), usize::from(appended));
        assert!(rig.in_sent_items(id) && rig.waits(id), "appended: {appended}");
        rig.imap.world().hang_up_on = None;
        assert_eq!(rig.sync(), Vec::<String>::new());
        rig.settled(id, "Cut off");
        assert_eq!(rig.delivered(), 1);
    }
}

#[test]
fn an_account_that_keeps_no_copy_puts_none_there_and_nothing_waits() {
    let mut rig = Rig::new();
    rig.s.run("account.edit", &json!({"id": rig.account, "skipSentAppend": true})).unwrap();
    let id = rig.send("Not kept");
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!((rig.delivered(), rig.copies_there("Not kept")), (1, 0));
    assert!(rig.in_sent_items(id) && !rig.waits(id));
}

/// Moved on here while its copy waits to go up, after the server kept the copy and the answer was
/// lost: the copy isn't put anywhere a second time, and the message follows it there (#2657).
#[test]
fn a_message_moved_on_while_its_copy_waits_follows_its_one_copy() {
    for uidplus in [true, false] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Filed away");
        rig.imap.world().hang_up_after = Some("APPEND".into());
        assert!(!rig.sync().is_empty());
        assert_eq!(rig.copies_in("Sent", "Filed away"), 1);
        assert!(rig.waits(id), "uidplus: {uidplus}");
        let projects = rig.folder_named("Projects");
        rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
        for _ in 0..2 {
            assert_eq!(rig.sync(), Vec::<String>::new(), "uidplus: {uidplus}");
        }
        assert_eq!(rig.titled("Filed away"), id, "here once");
        assert_eq!((rig.copies_in("", "Filed away"), rig.copies_in("Projects", "Filed away")), (1, 1), "uidplus: {uidplus}");
        let m = rig.message(id);
        assert!(m.folder == projects && m.uid != 0 && !rig.waits(id), "uidplus: {uidplus}: {:?}", (m.folder, m.uid));
        assert_eq!(rig.delivered(), 1);
    }
}

/// A server that doesn't say where it put the copy, and a run cut off before its copy came down:
/// the message moved on here meanwhile follows the copy, which never shows twice (#2657).
#[test]
fn without_uidplus_a_copy_not_yet_come_down_is_followed_by_a_move() {
    let mut rig = Rig::with(false);
    let id = rig.send("No UID");
    rig.sync_cut_after(|piece| !piece.placed.is_empty());
    assert_eq!(rig.copies_in("Sent", "No UID"), 1);
    let projects = rig.folder_named("Projects");
    rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!(rig.titled("No UID"), id, "here once");
    assert_eq!((rig.copies_in("", "No UID"), rig.copies_in("Projects", "No UID")), (1, 1));
    let m = rig.message(id);
    assert!(m.folder == projects && m.uid != 0 && !rig.waits(id), "{:?}", (m.folder, m.uid));
}

/// A refused copy on a server without UIDPLUS goes up with the next run, found there by its
/// marker, once.
#[test]
fn without_uidplus_a_refused_copy_goes_up_once() {
    let mut rig = Rig::with(false);
    let id = rig.send("Refused, no UID");
    rig.imap.world().refuse = vec!["APPEND".into()];
    assert!(!rig.sync().is_empty());
    assert!(rig.waits(id));
    rig.imap.world().refuse.clear();
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    rig.settled(id, "Refused, no UID");
}

/// Moved out of Sent Items while the run that sent it is still going, on a server that doesn't
/// say where it put the copy: the copy that comes down is the message's, which follows it, and no
/// second copy is put anywhere (#2657 review).
#[test]
fn a_message_moved_out_of_sent_items_while_its_run_goes_on_follows_its_one_copy() {
    for uidplus in [false, true] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Moved mid-run");
        let projects = rig.folder_named("Projects");
        rig.sync_doing(
            |piece| !piece.sent.is_empty(),
            |s| {
                s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
            },
        );
        for _ in 0..3 {
            assert_eq!(rig.sync(), Vec::<String>::new(), "uidplus: {uidplus}");
        }
        let all = (rig.here("Moved mid-run"), rig.copies_in("", "Moved mid-run"));
        let split = (rig.copies_in("Sent", "Moved mid-run"), rig.copies_in("Projects", "Moved mid-run"));
        assert_eq!((all, split), ((1, 1), (0, 1)), "uidplus: {uidplus}: here and on the server; in Sent and in Projects");
        let m = rig.message(id);
        assert!(m.folder == projects && m.uid != 0 && !rig.waits(id), "uidplus: {uidplus}: {:?}", (m.folder, m.uid));
        assert_eq!(rig.delivered(), 1);
    }
}

/// How many APPENDs the server was asked for.
fn appends(rig: &Rig) -> usize {
    rig.imap.world().log.iter().filter(|line| line.contains(" APPEND ")).count()
}

/// How many of `errors` say the copy of `subject` is kept on this computer only.
fn kept_here_said(errors: &[String], subject: &str) -> usize {
    errors.iter().filter(|e| e.contains(subject) && e.contains("won't be tried again")).count()
}

/// How many of `errors` say the copy of `subject` may be there, and isn't tried again: the one
/// notice of a copy given up on that may be there, true whether it is or not.
fn maybe_there_said(errors: &[String], subject: &str) -> usize {
    errors.iter().filter(|e| e.contains(subject) && e.contains("if it did, it will show there") && e.contains("won't be tried again")).count()
}

/// A server that won't search for the copy: it is never put there blind, and doesn't wait for
/// ever either. After a few runs it is kept on this computer only, and that is said once (#2657
/// review).
#[test]
fn a_copy_that_cannot_be_looked_for_waits_a_few_runs_and_is_then_kept_here() {
    let mut rig = Rig::new();
    let id = rig.send("Unsearchable");
    rig.imap.world().refuse = vec!["APPEND".into(), "SEARCH UNDELETED HEADER".into()];
    rig.sync();
    let before = appends(&rig);
    let mut said = Vec::new();
    for _ in 0..3 {
        assert!(rig.waits(id));
        said.extend(rig.sync());
    }
    assert_eq!(appends(&rig), before, "never put there blind");
    assert_eq!(kept_here_said(&said, "Unsearchable"), 1, "{said:?}");
    assert!(rig.in_sent_items(id) && !rig.waits(id));
    assert!(rig.message(id).synced.is_none() && rig.message(id).placed.is_empty());
    // Nothing more is said or tried.
    rig.imap.world().refuse.clear();
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!((appends(&rig), rig.copies_there("Unsearchable")), (before, 0));
}

/// A server that can't take the copy just now ([OVERQUOTA]): it is tried again with the next run,
/// and goes up once when the server takes it (#2657 review).
#[test]
fn a_copy_the_server_cannot_take_for_now_goes_up_once_it_can() {
    let mut rig = Rig::new();
    let id = rig.send("Full for now");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
    for _ in 0..3 {
        let errors = rig.sync();
        assert!(errors.iter().any(|e| e.contains("Full for now")) && kept_here_said(&errors, "Full for now") == 0, "{errors:?}");
        assert!(rig.waits(id));
    }
    rig.imap.world().answers.clear();
    assert_eq!(rig.sync(), Vec::<String>::new());
    rig.settled(id, "Full for now");
}

/// ...and after a few runs it can't, it is kept on this computer only, said once.
#[test]
fn a_copy_the_server_cannot_take_for_a_few_runs_is_kept_here() {
    let mut rig = Rig::new();
    let id = rig.send("Still full");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [UNAVAILABLE] try later\r\n".into())];
    let mut said = Vec::new();
    for _ in 0..6 {
        said.extend(rig.sync());
    }
    assert_eq!(kept_here_said(&said, "Still full"), 1, "{said:?}");
    assert!(rig.in_sent_items(id) && !rig.waits(id));
    // The run that sent it, and three more.
    assert_eq!(appends(&rig), 4);
}

/// A server without UIDPLUS that drops the marker from what it keeps: the copy is known by the
/// Message-ID it went with, and is there once (#2657 review).
#[test]
fn a_copy_whose_marker_the_server_drops_is_there_once() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into()];
    let id = rig.send("Unmarked");
    for _ in 0..3 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!((rig.here("Unmarked"), appends(&rig)), (1, 1));
    rig.settled(id, "Unmarked");
}

/// ...and one that drops the Message-ID and the date too, so that the copy can't be known at all: it
/// is put there a few times at most, never for ever.
#[test]
fn a_copy_that_cannot_be_known_again_is_not_put_there_for_ever() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into(), "Date".into()];
    let id = rig.send("Unknowable");
    for _ in 0..8 {
        rig.sync();
    }
    let appended = appends(&rig);
    assert!(appended <= 4, "{appended}");
    assert!(!rig.waits(id));
    rig.sync();
    assert_eq!(appends(&rig), appended);
}

/// One whose Encrypted bytes aren't here can't go up: it is kept on this computer only, said
/// once, and doesn't wait for ever (#2657 review).
#[test]
fn a_copy_that_cannot_go_from_here_is_kept_here_and_said_once() {
    let mut rig = Rig::new();
    let id = rig.send("Sealed");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    assert!(rig.waits(id));
    rig.s.mailbox.message_mut(id).unwrap().sealed_draft = true;
    let before = appends(&rig);
    let errors = rig.sync();
    assert_eq!(kept_here_said(&errors, "Sealed"), 1, "{errors:?}");
    assert!(!rig.waits(id) && rig.in_sent_items(id));
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert_eq!(appends(&rig), before);
}

/// A sent message whose copy waits can be moved to the Outbox and sent again: it then has the
/// one copy of what went last (#2657 review).
#[test]
fn a_message_whose_copy_waits_can_be_sent_again() {
    let mut rig = Rig::new();
    let id = rig.send("Again");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    assert!(rig.waits(id));
    let outbox = rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Outbox).unwrap();
    rig.s.run("mail.move", &json!({"id": id, "folder": outbox})).unwrap();
    rig.s.run("mail.sendAgain", &json!({"id": id})).unwrap();
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!(rig.delivered(), 2);
    rig.settled(id, "Again");
    assert_eq!(rig.here("Again"), 1);
}

/// A copy whose answer was lost (with UIDPLUS or without) and a message deleted here for good meanwhile:
/// the copy doesn't come back down (#2657 review).
#[test]
fn a_message_deleted_for_good_while_its_copy_answer_was_lost_does_not_come_back() {
    for uidplus in [false, true] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Gone for good");
        rig.imap.world().hang_up_after = Some("APPEND".into());
        rig.sync();
        assert_eq!(rig.copies_in("Sent", "Gone for good"), 1);
        rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
        for _ in 0..3 {
            rig.sync();
        }
        assert_eq!((rig.here("Gone for good"), rig.copies_in("", "Gone for good")), (0, 0));
    }
}

/// ...nor for one moved to a folder on this computer meanwhile.
#[test]
fn a_message_moved_off_the_account_while_its_copy_answer_was_lost_does_not_come_back() {
    for uidplus in [false, true] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Taken home");
        rig.imap.world().hang_up_after = Some("APPEND".into());
        rig.sync();
        assert_eq!(rig.copies_in("Sent", "Taken home"), 1);
        let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
        let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
        rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        for _ in 0..3 {
            rig.sync();
        }
        assert_eq!((rig.here("Taken home"), rig.copies_in("", "Taken home")), (0, 0));
        assert_eq!(rig.message(id).folder, local);
    }
}

/// ...and one moved off the account and back while its copy waits, whether or not the server kept
/// that copy: the message isn't lost, here or there, and its copy is there once (#2657 review).
#[test]
fn a_message_moved_off_the_account_and_back_while_its_copy_waits_is_there_once() {
    for (arrived, back_to) in [(true, "Sent"), (true, "Projects"), (false, "Sent"), (false, "Projects")] {
        let mut rig = Rig::new();
        let id = rig.send("Round trip");
        if arrived {
            rig.imap.world().hang_up_after = Some("APPEND".into());
        } else {
            rig.imap.world().refuse = vec!["APPEND".into()];
        }
        rig.sync();
        rig.imap.world().refuse.clear();
        assert_eq!(rig.copies_in("Sent", "Round trip"), usize::from(arrived));
        let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
        let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
        rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        let back = if back_to == "Sent" { rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap() } else { rig.folder_named(back_to) };
        rig.s.run("mail.move", &json!({"id": id, "folder": back})).unwrap();
        for _ in 0..3 {
            rig.sync();
        }
        let case = format!("arrived: {arrived}, back to {back_to}");
        assert_eq!((rig.here("Round trip"), rig.copies_in("", "Round trip"), rig.copies_in(back_to, "Round trip")), (1, 1, 1), "{case}");
        let m = rig.message(id);
        assert!(m.folder == back && m.uid != 0 && !rig.waits(id), "{case}: {:?}", (m.folder, m.uid));
    }
}

/// A server that drops the marker, keeps the copy and loses the answer: the next run finds the
/// copy by the Message-ID it went with before it would put it there again, and it is there once
/// (#2657 review).
#[test]
fn a_copy_whose_marker_the_server_drops_and_whose_answer_was_lost_is_there_once() {
    for uidplus in [true, false] {
        let mut rig = Rig::with(uidplus);
        rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into()];
        let id = rig.send("Unmarked, lost");
        rig.imap.world().hang_up_after = Some("APPEND".into());
        assert!(!rig.sync().is_empty());
        assert_eq!(rig.copies_there("Unmarked, lost"), 1);
        for _ in 0..3 {
            assert_eq!(rig.sync(), Vec::<String>::new(), "uidplus: {uidplus}");
        }
        assert_eq!((rig.copies_there("Unmarked, lost"), appends(&rig)), (1, 1), "uidplus: {uidplus}");
        assert_eq!(rig.here("Unmarked, lost"), 1, "uidplus: {uidplus}");
        rig.settled(id, "Unmarked, lost");
    }
}

/// The server's mailbox for sent mail deleted by another program while a copy waits: there is
/// nowhere for it, so it is kept here, said once, and not tried again (#2657 review).
#[test]
fn a_copy_whose_sent_mailbox_is_gone_is_kept_here_and_said_once() {
    let mut rig = Rig::new();
    let id = rig.send("Nowhere");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    assert!(rig.waits(id));
    rig.imap.world().mailboxes.retain(|m| m.raw != "Sent");
    let mut said = Vec::new();
    for _ in 0..3 {
        said.extend(rig.sync());
    }
    assert_eq!(kept_here_said(&said, "Nowhere"), 1, "{said:?}");
    assert!(!rig.waits(id) && rig.in_sent_items(id));
}

/// A copy the server took without saying where (no UIDPLUS), on the try that is its last, and
/// whose marker the server dropped: it is still known by its Message-ID when it comes down, and
/// is there once (#2657 review).
#[test]
fn a_copy_taken_on_its_last_try_without_its_marker_is_still_known() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into()];
    let id = rig.send("Last try");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
    for _ in 0..3 {
        rig.sync();
    }
    assert!(rig.waits(id));
    rig.imap.world().answers.clear();
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!((rig.copies_there("Last try"), rig.here("Last try")), (1, 1));
    rig.settled(id, "Last try");
}

/// A server that drops the connection at every APPEND of the copy: each drop counts as a try, so
/// the copy is given up after a few runs, and new mail still comes down meanwhile (#2657 review).
#[test]
fn a_copy_whose_append_always_drops_the_connection_neither_retries_for_ever_nor_blocks_new_mail() {
    let mut rig = Rig::new();
    let id = rig.send("Always dropped");
    rig.imap.world().hang_up_on = Some("APPEND".into());
    rig.sync();
    let mail = b"From: kit@example.org\r\nTo: ada@example.org\r\nSubject: Still arriving\r\nMessage-ID: <arriving@example.org>\r\nDate: Mon, 7 Jul 2025 09:00:00 +0000\r\n\r\nHello.\r\n";
    let inbox = fake::FakeMessage {
        uid: 0,
        flags: String::new(),
        internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
        body: mail.to_vec(),
        claimed_size: None,
    };
    {
        let mut world = rig.imap.world();
        let inbox_box = world.mailbox("INBOX");
        let uid = inbox_box.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 100;
        inbox_box.messages.push(fake::FakeMessage { uid, ..inbox });
    }
    let mut said = Vec::new();
    for _ in 0..8 {
        said.extend(rig.sync());
    }
    assert_eq!(rig.here("Still arriving"), 1, "new mail comes down: {said:?}");
    assert!(!rig.waits(id) && rig.in_sent_items(id));
    assert!(appends(&rig) <= 4, "{}", appends(&rig));
    assert_eq!(kept_here_said(&said, "Always dropped"), 1, "{said:?}");
}

/// ...and one moved off the account while its copy waits, then copied back into Sent Items: the
/// copy made there is the owner's, never deleted as the one that waited, and is there once, also
/// when the first copy got there after all (#2657 review).
#[test]
fn a_message_moved_off_the_account_and_copied_back_while_its_copy_waits_is_there_once() {
    for arrived in [false, true] {
        let mut rig = Rig::new();
        let id = rig.send("Copied back");
        if arrived {
            rig.imap.world().hang_up_after = Some("APPEND".into());
        } else {
            rig.imap.world().refuse = vec!["APPEND".into()];
        }
        rig.sync();
        rig.imap.world().refuse.clear();
        let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
        let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
        rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        let sent = rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap();
        rig.s.run("mail.copy", &json!({"id": id, "folder": sent})).unwrap();
        let mut said = Vec::new();
        for _ in 0..3 {
            said.extend(rig.sync());
        }
        let case = format!("arrived: {arrived}: {said:?}");
        assert_eq!((rig.here("Copied back"), rig.copies_in("", "Copied back"), rig.copies_in("Sent", "Copied back")), (1, 1, 1), "{case}");
        let copy = rig.titled("Copied back");
        let m = rig.message(copy);
        assert!(m.folder == sent && m.uid != 0 && !rig.waits(copy), "{case}");
        assert_eq!(rig.message(id).folder, local);
        assert!(said.iter().all(|e| !e.contains("could not be matched")), "{case}");
    }
}

/// ...and one whose move off the account is undone: back where it was, its copy is there once.
#[test]
fn a_message_whose_move_off_the_account_is_undone_while_its_copy_waits_is_there_once() {
    for arrived in [false, true] {
        let mut rig = Rig::new();
        let id = rig.send("Undone");
        if arrived {
            rig.imap.world().hang_up_after = Some("APPEND".into());
        } else {
            rig.imap.world().refuse = vec!["APPEND".into()];
        }
        rig.sync();
        rig.imap.world().refuse.clear();
        let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
        let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
        rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        rig.s.run("edit.undo", &json!({})).unwrap();
        let mut said = Vec::new();
        for _ in 0..3 {
            said.extend(rig.sync());
        }
        let case = format!("arrived: {arrived}: {said:?}");
        assert_eq!((rig.here("Undone"), rig.copies_in("", "Undone"), rig.copies_in("Sent", "Undone")), (1, 1, 1), "{case}");
        let m = rig.message(id);
        assert!(rig.in_sent_items(id) && m.uid != 0 && !rig.waits(id), "{case}");
    }
}

/// A copy taken on its last try without a UID (no UIDPLUS), whose run ended before it came down,
/// and the message moved on here: the copy that comes down later is still the message's (#2657
/// review).
#[test]
fn a_copy_taken_on_its_last_try_and_moved_on_before_it_came_down_is_there_once() {
    for strip in [false, true] {
        let mut rig = Rig::with(false);
        if strip {
            rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into()];
        }
        let id = rig.send("Late copy");
        rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
        for _ in 0..3 {
            rig.sync();
        }
        assert!(rig.waits(id));
        rig.imap.world().answers.clear();
        rig.sync_cut_after(|piece| !piece.placed.is_empty());
        assert!(!rig.waits(id));
        let projects = rig.folder_named("Projects");
        rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
        let mut said = Vec::new();
        for _ in 0..3 {
            said.extend(rig.sync());
        }
        assert_eq!((rig.here("Late copy"), rig.copies_in("", "Late copy")), (1, 1), "strip: {strip}: {said:?}");
        let m = rig.message(id);
        assert!(m.folder == projects && m.uid != 0, "strip: {strip}: {:?}", (m.folder, m.uid));
    }
}

/// New mail titled `subject` arrives in the server's INBOX.
fn arrive(rig: &Rig, subject: &str) {
    let mail = format!(
        "From: kit@example.org\r\nTo: ada@example.org\r\nSubject: {subject}\r\nMessage-ID: <{}@example.org>\r\nDate: Mon, 7 Jul 2025 09:00:00 +0000\r\n\r\nHello.\r\n",
        subject.replace(' ', "-")
    );
    let mut world = rig.imap.world();
    let inbox = world.mailbox("INBOX");
    let uid = inbox.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 100;
    inbox.messages.push(fake::FakeMessage {
        uid,
        flags: String::new(),
        internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
        body: mail.into_bytes(),
        claimed_size: None,
    });
}

/// Every place where the connection can go while a waiting copy is retried: the look for it, the
/// read of a message found by that look, the APPEND before the server kept the copy and after.
/// Each counts as a try, never keeps new mail away, and once the line is good again the copy is
/// there once, and here once (#2657 review).
#[test]
fn a_connection_lost_anywhere_in_a_copy_retry_is_bounded_and_never_blocks_new_mail() {
    // (What the run that sent it met, what breaks the connection on the next two runs, and
    // whether that breaks it once only.)
    let sites: [(&str, Option<&str>, &str, bool); 4] = [
        ("search", None, "HEADER Message-ID", false),
        ("header read", Some("APPEND"), "BODY.PEEK[HEADER]", false),
        ("append, not kept", None, "APPEND", false),
        ("append, kept", None, "APPEND", true),
    ];
    for (site, lost_first, breaks, once) in sites {
        let mut rig = Rig::new();
        let subject = format!("Retried {site}");
        let id = rig.send(&subject);
        match lost_first {
            // The first copy got there; its answer was lost.
            Some(at) => rig.imap.world().hang_up_after = Some(at.into()),
            None => rig.imap.world().refuse = vec!["APPEND".into()],
        }
        rig.sync();
        rig.imap.world().refuse.clear();
        let before = appends(&rig);
        let mut said = Vec::new();
        for run in 0..2 {
            if once {
                rig.imap.world().hang_up_after = Some(breaks.into());
            } else {
                rig.imap.world().hang_up_on = Some(breaks.into());
            }
            let arriving = format!("Arriving {site} {run}");
            arrive(&rig, &arriving);
            said.extend(rig.sync());
            assert_eq!(rig.here(&arriving), 1, "{site}: new mail comes down: {said:?}");
        }
        rig.imap.world().hang_up_on = None;
        rig.imap.world().hang_up_after = None;
        for _ in 0..3 {
            said.extend(rig.sync());
        }
        assert!(appends(&rig) - before <= 3, "{site}: {}", appends(&rig) - before);
        assert_eq!((rig.here(&subject), rig.copies_in("", &subject)), (1, 1), "{site}: {said:?}");
        assert!(!rig.waits(id), "{site}");
        assert_eq!(rig.titled(&subject), id, "{site}");
    }
}

/// The same with the line broken for good at the look for the copy: given up after a few runs,
/// said once, and new mail comes down at every run.
#[test]
fn a_copy_whose_search_always_drops_the_connection_is_given_up_and_never_blocks_new_mail() {
    let mut rig = Rig::new();
    let id = rig.send("Never found");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    rig.imap.world().hang_up_on = Some("HEADER Message-ID".into());
    let mut said = Vec::new();
    for run in 0..6 {
        let arriving = format!("Arriving {run}");
        arrive(&rig, &arriving);
        said.extend(rig.sync());
        assert_eq!(rig.here(&arriving), 1, "run {run}: {said:?}");
    }
    assert!(!rig.waits(id) && rig.in_sent_items(id));
    assert_eq!(kept_here_said(&said, "Never found"), 1, "{said:?}");
}

/// A copy that waited through two refusals for now, kept by the server on its last try, which
/// then drops the connection: given up, it is still the message's when it comes down, here once
/// (#2657 review).
#[test]
fn a_copy_kept_by_the_server_on_its_last_try_before_the_line_went_is_here_once() {
    for uidplus in [true, false] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Last, dropped");
        rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
        for _ in 0..3 {
            rig.sync();
        }
        assert!(rig.waits(id), "uidplus: {uidplus}");
        rig.imap.world().answers.clear();
        rig.imap.world().hang_up_after = Some("APPEND".into());
        let mut said = Vec::new();
        for _ in 0..3 {
            said.extend(rig.sync());
        }
        assert_eq!((rig.here("Last, dropped"), rig.copies_in("", "Last, dropped")), (1, 1), "uidplus: {uidplus}: {said:?}");
        assert!(!rig.waits(id) && rig.message(id).uid != 0, "uidplus: {uidplus}");
        assert_eq!((kept_here_said(&said, "Last, dropped"), maybe_there_said(&said, "Last, dropped")), (1, 1), "uidplus: {uidplus}: {said:?}");
    }
}

/// Makes the account a Microsoft one kept in step by IMAP, and switches it to Graph: what the
/// IMAP server has is dropped here, to come down again; what only is here is kept.
fn switch_to_graph(rig: &mut Rig) -> mailcraft_engine::cmd::graph_switch::Switched {
    let oauth = mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() };
    rig.s.mailbox.account_mut(rig.account).unwrap().oauth = Some(oauth);
    mailcraft_engine::cmd::graph_switch::switch(&mut rig.s, rig.account).unwrap()
}

/// A copy given up on that the server never kept (refused for now on every try, or never looked
/// for): the message is all there is of it. A switch to Graph keeps it, and nothing waits on the
/// server for a copy that isn't there; nor does a copy still waiting (#2657 review).
#[test]
fn a_copy_never_kept_on_the_server_is_kept_here_by_a_switch_to_graph() {
    for case in ["full", "unsearchable", "waiting", "dropped"] {
        let mut rig = Rig::new();
        let subject = format!("Never kept {case}");
        let id = rig.send(&subject);
        match case {
            "full" => rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())],
            "unsearchable" => rig.imap.world().refuse = vec!["APPEND".into(), "SEARCH UNDELETED HEADER".into()],
            // (Given up on carrying its marker, as it may be there: it isn't.)
            "dropped" => rig.imap.world().hang_up_on = Some("APPEND".into()),
            _ => rig.imap.world().refuse = vec!["APPEND".into()],
        }
        for _ in 0..if case == "waiting" { 1 } else { 4 } {
            rig.sync();
        }
        assert_eq!(rig.waits(id), case == "waiting", "{case}");
        assert_eq!(rig.copies_there(&subject), 0, "{case}");
        if case != "waiting" && case != "dropped" {
            // Moved on here: no change waits on the server for a copy that isn't there.
            let projects = rig.folder_named("Projects");
            rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
            assert!(!rig.s.mailbox.pending.iter().any(|p| p.source().1 == 0), "{case}: {:?}", rig.s.mailbox.pending);
        }
        let switched = switch_to_graph(&mut rig);
        assert_eq!(switched.dropped, 0, "{case}: {switched:?}");
        assert!(rig.s.mailbox.message(id).is_some(), "{case}: the only copy is kept");
    }
}

/// The copy kept on its last try before the line went, taken in piece by piece as the window
/// does: the copy comes down in that run, and the one notice says only that it may be there
/// (#2657 review).
#[test]
fn a_copy_kept_on_its_last_try_taken_in_piece_by_piece_says_nothing_false() {
    for uidplus in [true, false] {
        let mut rig = Rig::with(uidplus);
        let id = rig.send("Pieces");
        rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
        for _ in 0..3 {
            rig.sync();
        }
        rig.imap.world().answers.clear();
        rig.imap.world().hang_up_after = Some("APPEND".into());
        let said = rig.sync_doing(|_| true, |_| {});
        assert_eq!((rig.here("Pieces"), rig.copies_in("", "Pieces")), (1, 1), "uidplus: {uidplus}: {said:?}");
        assert_eq!((kept_here_said(&said, "Pieces"), maybe_there_said(&said, "Pieces")), (1, 1), "uidplus: {uidplus}: {said:?}");
        assert!(!rig.waits(id) && rig.message(id).uid != 0, "uidplus: {uidplus}");
    }
}

/// A refusal whose reason ends a sentence: one full stop, then that it won't be tried again.
#[test]
fn a_final_refusal_ending_a_sentence_reads_well() {
    let mut rig = Rig::new();
    rig.send("Full stop");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO Mailbox is full.\r\n".into())];
    rig.sync();
    let errors = rig.sync();
    let lines: Vec<&String> = errors.iter().filter(|e| e.contains("Full stop")).collect();
    assert!(lines.len() == 1 && lines[0].ends_with("Mailbox is full. It won't be tried again."), "{errors:?}");
}

/// A copy given up on after the server may have kept it (it did: the line went after), before it
/// came down, the message in Projects (moved there before or after the give-up); then moved on
/// within the account, off it, or deleted for good: the copy is taken from the server's Sent,
/// where it is, and doesn't come back here (#2657 review).
#[test]
fn a_copy_given_up_that_may_be_there_goes_with_its_message_from_any_folder() {
    for uidplus in [true, false] {
        for early in [true, false] {
            for off in ["within", "off", "delete"] {
                let case = format!("uidplus: {uidplus}, moved early: {early}, {off}");
                let mut rig = Rig::with(uidplus);
                let archive = rig.s.run("folder.new", &json!({"account": rig.account, "name": "Kept"})).unwrap()["id"].as_u64().unwrap();
                rig.sync();
                let id = rig.send("Gone after");
                let projects = rig.folder_named("Projects");
                rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
                for _ in 0..3 {
                    rig.sync();
                }
                if early {
                    rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
                }
                rig.imap.world().answers.clear();
                rig.imap.world().hang_up_after = Some("APPEND".into());
                rig.sync_cut_after(|piece| piece.deferred.contains(&id));
                rig.imap.world().hang_up_after = None;
                assert_eq!(rig.copies_in("Sent", "Gone after"), 1, "{case}");
                if !early {
                    rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
                }
                match off {
                    "within" => {
                        rig.s.run("mail.move", &json!({"id": id, "folder": archive})).unwrap();
                    }
                    "off" => {
                        let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
                        let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
                        rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
                    }
                    _ => {
                        rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
                    }
                }
                for _ in 0..3 {
                    rig.sync();
                }
                if off == "within" {
                    assert_eq!(
                        (
                            rig.here("Gone after"),
                            rig.copies_in("", "Gone after"),
                            rig.copies_in(&rig.s.mailbox.folder(archive).unwrap().remote, "Gone after")
                        ),
                        (1, 1, 1),
                        "{case}"
                    );
                    assert_eq!(rig.message(id).folder, archive, "{case}");
                } else {
                    // (Moved out to this computer, the server's copy may go only once the message
                    // is saved here, by the move out that waits with its UID.)
                    let held = rig.s.mailbox.pending.iter().any(|p| matches!(p, Pending::Move { message, uid, .. } if *message == id && *uid != 0));
                    let copies = rig.copies_in("", "Gone after");
                    assert!(
                        rig.here("Gone after") == 0 && (copies == 0 || (off == "off" && held && copies == 1)),
                        "{case}: {copies} {:?}",
                        rig.s.mailbox.pending
                    );
                }
            }
        }
    }
}

/// The same moved off the account in the middle of the run that gives it up.
#[test]
fn a_copy_given_up_mid_run_and_moved_off_the_account_does_not_come_back() {
    let mut rig = Rig::new();
    let id = rig.send("Mid-run");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
    for _ in 0..3 {
        rig.sync();
    }
    rig.imap.world().answers.clear();
    rig.imap.world().hang_up_after = Some("APPEND".into());
    let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
    let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
    rig.sync_doing(
        |piece| piece.deferred.contains(&id),
        |s| {
            s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        },
    );
    for _ in 0..3 {
        rig.sync();
    }
    assert_eq!((rig.here("Mid-run"), rig.copies_in("", "Mid-run")), (0, 0));
    assert_eq!(rig.message(id).folder, local);
}

/// A copy the server took without saying where (no UIDPLUS), the program closed before it came
/// down; next time it can't go from here: it may be there, so it keeps its marker, comes down as
/// the message, and the one notice says only that it may be there (#2657 review).
#[test]
fn a_copy_taken_without_its_uid_that_then_cannot_go_is_still_known() {
    let mut rig = Rig::with(false);
    let id = rig.send("Taken, then stuck");
    rig.sync_cut_after(|piece| piece.placed.iter().any(|p| p.message == id));
    assert!(rig.waits(id));
    assert_eq!(rig.copies_there("Taken, then stuck"), 1);
    rig.s.mailbox.message_mut(id).unwrap().sealed_draft = true;
    let mut said = Vec::new();
    for _ in 0..3 {
        said.extend(rig.sync());
    }
    assert_eq!((kept_here_said(&said, "Taken, then stuck"), maybe_there_said(&said, "Taken, then stuck")), (1, 1), "{said:?}");
    assert_eq!((rig.here("Taken, then stuck"), rig.copies_there("Taken, then stuck"), appends(&rig)), (1, 1, 1));
}

/// A copy given up on while its message was in Projects, the message moved back to Sent Items:
/// no move from Sent to Sent waits (#2657 review).
#[test]
fn a_copy_given_up_moved_back_to_sent_items_waits_for_no_move() {
    let mut rig = Rig::new();
    let id = rig.send("Back home");
    let sent = rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap();
    let projects = rig.folder_named("Projects");
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [OVERQUOTA] mailbox full\r\n".into())];
    for _ in 0..3 {
        rig.sync();
    }
    rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    rig.imap.world().answers.clear();
    rig.imap.world().hang_up_after = Some("APPEND".into());
    rig.sync_cut_after(|piece| piece.deferred.contains(&id));
    rig.imap.world().hang_up_after = None;
    rig.s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    assert!(!rig.s.mailbox.pending.iter().any(|p| matches!(p, Pending::Move { message, .. } if *message == id)), "{:?}", rig.s.mailbox.pending);
    for _ in 0..2 {
        rig.sync();
    }
    assert_eq!((rig.here("Back home"), rig.copies_in("Sent", "Back home"), rig.copies_in("", "Back home")), (1, 1, 1));
}

/// A copy the server took without saying where (no UIDPLUS) while its message was moved on here:
/// it may be there, and its wait says so (#2657 review).
#[test]
fn a_copy_taken_without_its_uid_while_moved_on_is_known_to_be_there() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into(), "Date".into()];
    let id = rig.send("Moved, taken");
    let projects = rig.folder_named("Projects");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    let mut request = sync_request(&rig.s, rig.account).unwrap();
    request.password = PASSWORD.into();
    rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    apply_sync(&mut rig.s, mailcraft_net::sync(&request)).unwrap();
    assert_eq!(rig.copies_there("Moved, taken"), 1);
    let stored = rig.s.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { message, stored: true, .. } if *message == id));
    let waits = rig.s.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { message, .. } if *message == id));
    assert!(stored && waits, "{:?}", rig.s.mailbox.queued);
}

/// A copy given up on while its message was in Sent Items (every APPEND dropped the line: it may
/// be there, or not), then the message moved to Projects, and also there and back: it stays given
/// up on wherever it lies, nothing waits for a copy that may never come, and the owner is told
/// once. Kept by the server after all, the copy comes down and the message follows it (#2657
/// review).
#[test]
fn a_copy_given_up_in_sent_items_and_moved_on_waits_for_nothing() {
    for kept in [false, true] {
        for back in [false, true] {
            let case = format!("kept: {kept}, back: {back}");
            let mut rig = Rig::new();
            let id = rig.send("Moved on");
            let sent = rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap();
            let projects = rig.folder_named("Projects");
            rig.imap.world().hang_up_on = Some("APPEND".into());
            let mut said = Vec::new();
            for _ in 0..3 {
                said.extend(rig.sync());
            }
            if kept {
                rig.imap.world().hang_up_on = None;
                rig.imap.world().hang_up_after = Some("APPEND".into());
            }
            said.extend(rig.sync_doing(|piece| piece.deferred.contains(&id), |_| {}));
            assert!(!rig.waits(id), "{case}");
            rig.imap.world().hang_up_on = None;
            rig.imap.world().hang_up_after = None;
            rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
            if back {
                rig.s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
            }
            for _ in 0..3 {
                said.extend(rig.sync());
            }
            let m = rig.message(id);
            assert!(rig.s.mailbox.pending.is_empty(), "{case}: {:?}", rig.s.mailbox.pending);
            assert_eq!((kept_here_said(&said, "Moved on"), maybe_there_said(&said, "Moved on")), (1, 1), "{case}: {said:?}");
            assert_eq!(m.folder, if back { sent } else { projects }, "{case}");
            if kept {
                let there = &rig.s.mailbox.folder(m.folder).unwrap().remote;
                assert_eq!((rig.here("Moved on"), rig.copies_in("", "Moved on"), rig.copies_in(there, "Moved on")), (1, 1, 1), "{case}");
                assert!(m.uid != 0, "{case}");
            } else {
                assert_eq!((rig.here("Moved on"), rig.copies_in("", "Moved on")), (1, 0), "{case}");
                assert!(rig.s.mailbox.sent_copy_given_up(m), "{case}: still given up on: {:?}", (m.uid, m.synced, &m.placed));
            }
        }
    }
}

/// A copy that may be there (the line went after its APPEND), given up on when the server's Sent
/// is gone, or can't be opened: the owner is told once, and nothing false (#2657 review).
#[test]
fn a_copy_given_up_with_sent_gone_or_unopenable_is_said_once() {
    for case in ["gone", "unopenable"] {
        let mut rig = Rig::new();
        // (Kept without its marker, Message-ID or date, the copy isn't found again: it waits, as one
        // that may be there.)
        rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into(), "Date".into()];
        rig.imap.world().hang_up_after = Some("APPEND".into());
        let id = rig.send("No Sent");
        let mut said = rig.sync();
        rig.imap.world().hang_up_after = None;
        assert!(rig.waits(id) && rig.copies_there("No Sent") == 1, "{case}");
        if case == "gone" {
            rig.imap.world().mailboxes.retain(|m| m.raw != "Sent");
        } else {
            rig.imap.world().refuse = ["SELECT \"Sent\"", "EXAMINE \"Sent\"", "SELECT Sent", "EXAMINE Sent"].map(String::from).to_vec();
        }
        for _ in 0..4 {
            said.extend(rig.sync());
        }
        assert!(!rig.waits(id), "{case}");
        assert_eq!(kept_here_said(&said, "No Sent"), 1, "{case}: {said:?}");
        assert_eq!(rig.here("No Sent"), 1, "{case}");
        if case == "gone" {
            // (Nothing will show there: the notice says only that the message stays here.)
            assert_eq!(maybe_there_said(&said, "No Sent"), 0, "{case}: {said:?}");
        }
        if case == "unopenable" {
            // (It is there: the notice says it may be, never that it isn't.)
            assert_eq!((maybe_there_said(&said, "No Sent"), rig.copies_there("No Sent")), (1, 1), "{case}: {said:?}");
        }
    }
}

/// A copy given up on that the server never kept, its message deleted for good or moved off the
/// account: the deletion of a copy that may be there doesn't wait for ever; it is let go of at
/// the next reading of Sent Items in full (#2657 review).
#[test]
fn a_copy_given_up_and_never_kept_leaves_no_change_waiting_when_its_message_goes() {
    for off in ["delete", "off"] {
        let mut rig = Rig::new();
        let id = rig.send("Never kept");
        rig.imap.world().hang_up_on = Some("APPEND".into());
        for _ in 0..4 {
            rig.sync();
        }
        assert!(!rig.waits(id), "{off}");
        rig.imap.world().hang_up_on = None;
        if off == "delete" {
            rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
        } else {
            let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
            let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
            rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
        }
        rig.sync();
        // (Waiting until Sent Items is next read in full, which is due every hour.)
        rig.s.clock.now = Some(1_800_000_000 + mailcraft_engine::cmd::graph_mail::FULL_SWEEP_EVERY + 1);
        for _ in 0..2 {
            rig.sync();
        }
        assert!(!rig.s.mailbox.pending.iter().any(|p| p.source().1 == 0), "{off}: {:?}", rig.s.mailbox.pending);
        assert_eq!(rig.copies_in("", "Never kept"), 0, "{off}");
    }
}

/// An account whose server files what is sent itself (no copy is put there): the message, in
/// Sent Items without a UID, is moved or deleted before the server's copy is there, and the copy
/// comes later. `moved`: one message, in Projects, and the move reached the server. `deleted`: it
/// stays deleted (#2657 review).
fn a_copy_the_server_files_late(off: &str) {
    let mut rig = Rig::new();
    rig.s.run("account.edit", &json!({"id": rig.account, "skipSentAppend": true})).unwrap();
    let id = rig.send("Filed late");
    let mut said = rig.sync();
    assert!(rig.in_sent_items(id) && rig.message(id).uid == 0 && rig.copies_there("Filed late") == 0);
    let projects = rig.folder_named("Projects");
    if off == "moved" {
        rig.s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    } else {
        rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    }
    said.extend(rig.sync());
    {
        let data = rig.smtp.world().delivered[0].data.clone();
        let mut world = rig.imap.world();
        let sent = world.mailbox("Sent");
        let uid = sent.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 100;
        sent.messages.push(fake::FakeMessage {
            uid,
            flags: "\\Seen".into(),
            internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
            body: data.into_bytes(),
            claimed_size: None,
        });
    }
    for _ in 0..3 {
        said.extend(rig.sync());
    }
    assert!(!said.iter().any(|s| s.contains("could not be matched")), "{said:?}");
    assert!(rig.s.mailbox.pending.is_empty(), "{:?}", rig.s.mailbox.pending);
    if off == "moved" {
        assert_eq!(rig.here("Filed late"), 1, "{said:?}");
        let m = rig.message(id);
        assert!(m.folder == projects && m.uid != 0, "{:?}", (m.folder, m.uid));
        assert_eq!((rig.copies_in("Projects", "Filed late"), rig.copies_in("", "Filed late")), (1, 1));
    } else {
        assert_eq!((rig.here("Filed late"), rig.copies_in("", "Filed late")), (0, 0), "{said:?}");
    }
}

#[test]
fn a_copy_the_server_files_late_moved() {
    a_copy_the_server_files_late("moved");
}

#[test]
fn a_copy_the_server_files_late_deleted() {
    a_copy_the_server_files_late("deleted");
}

/// A copy the server takes without saying where on every try, never found again (it drops the
/// marker, the Message-ID and the date), its message moved on here during each run: after the last
/// try it is given up on as one that may be there, as the rules say (#2657 review).
#[test]
fn a_copy_taken_without_its_uid_while_moved_on_on_its_last_try_is_given_up_on() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into(), "Date".into()];
    let id = rig.send("Moved, last");
    rig.imap.world().refuse = vec!["APPEND".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    let folders = [rig.folder_named("Projects"), rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap()];
    // (The refusal by the run that sent it isn't a try of its own: three more, and it is given
    // up on after the last.)
    let tries = usize::from(mailcraft_model::sync::MAX_TRIES);
    for turn in 0..tries {
        assert!(rig.waits(id), "waits before try {turn}");
        let mut request = sync_request(&rig.s, rig.account).unwrap();
        request.password = PASSWORD.into();
        rig.s.run("mail.move", &json!({"id": id, "folder": folders[turn % 2]})).unwrap();
        apply_sync(&mut rig.s, mailcraft_net::sync(&request)).unwrap();
    }
    let m = rig.message(id);
    assert!(!rig.waits(id) && rig.s.mailbox.sent_copy_given_up(m), "{:?}", (m.uid, m.synced, &m.placed, &rig.s.mailbox.queued));
}

/// Something else lands in the server's Sent, so that it is read whole before a copy comes.
fn other_mail_in_sent(rig: &Rig) {
    let mail = b"From: ada@example.org\r\nTo: kit@example.org\r\nSubject: Something else\r\nMessage-ID: <else@example.org>\r\nDate: Mon, 7 Jul 2025 09:00:00 +0000\r\n\r\nHello.\r\n";
    let mut world = rig.imap.world();
    let sent = world.mailbox("Sent");
    let uid = sent.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 100;
    sent.messages.push(fake::FakeMessage {
        uid,
        flags: "\\Seen".into(),
        internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
        body: mail.to_vec(),
        claimed_size: None,
    });
}

/// An account whose server files what is sent itself: the message deleted for good before the
/// server's copy is there, and Sent read whole meanwhile. The deletion can't wait for that copy
/// any longer, and the owner is told it may show again, as it does (#2657 review).
#[test]
fn a_deletion_before_the_server_filed_its_copy_is_said_when_let_go_of() {
    let mut rig = Rig::new();
    rig.s.run("account.edit", &json!({"id": rig.account, "skipSentAppend": true})).unwrap();
    let id = rig.send("Deleted early");
    let mut said = rig.sync();
    rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    other_mail_in_sent(&rig);
    said.extend(rig.sync());
    assert!(said.iter().any(|s| s.contains("will be shown again")), "{said:?}");
}

/// An account that puts its own copy in Sent: a copy given up on that never got there, its
/// message deleted for good, and Sent read whole: the deletion is let go of without a word, for
/// nothing will show again (#2657 review).
#[test]
fn a_deletion_of_a_copy_never_kept_is_let_go_of_quietly() {
    let mut rig = Rig::new();
    let id = rig.send("Never there");
    rig.imap.world().hang_up_on = Some("APPEND".into());
    for _ in 0..4 {
        rig.sync();
    }
    assert!(!rig.waits(id));
    rig.imap.world().hang_up_on = None;
    rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    other_mail_in_sent(&rig);
    let mut said = Vec::new();
    for _ in 0..2 {
        said.extend(rig.sync());
    }
    assert!(!said.iter().any(|s| s.contains("will be shown again")), "{said:?}");
    assert!(!rig.s.mailbox.pending.iter().any(|p| p.source().1 == 0), "{:?}", rig.s.mailbox.pending);
    assert_eq!((rig.here("Never there"), rig.copies_in("", "Never there")), (0, 0));
}

/// The copy kept by the server on a try whose answer was lost, carrying its marker but not its
/// Message-ID (so the look by Message-ID misses it), then refused outright: the message keeps the
/// copy's marker, and the copy comes down as it, once (#2657 review).
#[test]
fn a_copy_that_may_be_there_then_refused_is_still_known() {
    let mut rig = Rig::new();
    rig.imap.world().strip_on_append = vec!["Message-ID".into()];
    rig.imap.world().hang_up_after = Some("APPEND".into());
    let id = rig.send("Kept, refused");
    rig.sync_cut_after(|piece| piece.maybe_placed.contains(&id));
    rig.imap.world().hang_up_after = None;
    assert!(rig.waits(id) && rig.copies_there("Kept, refused") == 1);
    rig.imap.world().answers = vec![("APPEND".into(), "{tag} NO [CANNOT] not taken\r\n".into())];
    let mut said = Vec::new();
    for _ in 0..3 {
        said.extend(rig.sync());
    }
    assert_eq!((rig.here("Kept, refused"), rig.copies_there("Kept, refused")), (1, 1), "{said:?}");
    assert!(rig.message(id).uid != 0, "{said:?}");
}

/// The copy kept on a try whose answer was lost, the message moved off the account and back:
/// it may still be there, so a server that can't be searched leaves it carrying its marker, and
/// the copy comes down as it, once (#2657 review).
#[test]
fn a_copy_that_may_be_there_moved_off_and_back_is_still_known() {
    let mut rig = Rig::new();
    rig.imap.world().hang_up_after = Some("APPEND".into());
    let id = rig.send("Off and back");
    rig.sync_cut_after(|piece| piece.maybe_placed.contains(&id));
    rig.imap.world().hang_up_after = None;
    assert!(rig.waits(id) && rig.copies_there("Off and back") == 1);
    let sent = rig.s.mailbox.folder_of_kind(rig.account, FolderKind::Sent).unwrap();
    let home = rig.s.mailbox.add_account(mailcraft_model::Account { name: "This computer".into(), ..Default::default() });
    let local = rig.s.mailbox.folder_of_kind(home, FolderKind::Inbox).unwrap();
    rig.s.run("mail.move", &json!({"id": id, "folder": local})).unwrap();
    rig.s.run("mail.move", &json!({"id": id, "folder": sent})).unwrap();
    let stored = rig.s.mailbox.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { message, stored: true, .. } if *message == id));
    assert!(stored, "{:?}", rig.s.mailbox.queued);
}

/// A copy the server may have kept, looked for and found, but whose header the server won't give:
/// it isn't put there again blind (#2657 review).
#[test]
fn a_copy_whose_header_is_refused_is_not_put_there_again() {
    let mut rig = Rig::new();
    rig.imap.world().hang_up_after = Some("APPEND".into());
    let id = rig.send("Header refused");
    rig.sync_cut_after(|piece| piece.maybe_placed.contains(&id));
    rig.imap.world().hang_up_after = None;
    assert!(rig.waits(id) && rig.copies_there("Header refused") == 1);
    rig.imap.world().refuse = vec!["BODY.PEEK[HEADER]".into()];
    rig.sync();
    rig.imap.world().refuse.clear();
    assert_eq!(rig.copies_there("Header refused"), 1);
    rig.sync();
    assert_eq!((rig.here("Header refused"), rig.copies_there("Header refused")), (1, 1));
}

/// A copy given up on that may be there, its message deleted for good, and a receive limit that
/// leaves the copy out of what is read of Sent: the deletion isn't let go of without a word
/// (#2657 review).
#[test]
fn a_deletion_whose_copy_the_limit_may_hide_is_not_let_go_of_quietly() {
    let mut rig = Rig::new();
    rig.s.prefs.sync_limit = 1;
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into()];
    rig.imap.world().hang_up_after = Some("APPEND".into());
    let id = rig.send("Hidden");
    rig.sync_cut_after(|piece| piece.maybe_placed.contains(&id));
    rig.imap.world().hang_up_after = None;
    rig.imap.world().strip_on_append.clear();
    assert!(rig.copies_there("Hidden") == 1);
    rig.s.run("mail.deletePermanently", &json!({"ids": [id]})).unwrap();
    other_mail_in_sent(&rig);
    let mut said = Vec::new();
    for _ in 0..2 {
        said.extend(rig.sync());
    }
    let waits = rig.s.mailbox.pending.iter().any(|p| p.source().1 == 0);
    assert!(waits || said.iter().any(|s| s.contains("will be shown again")), "{said:?}");
}

/// One try that may have kept its copy, deferred: one change, counted once (#2657 review).
#[test]
fn a_deferred_try_that_may_have_kept_its_copy_counts_once() {
    let piece = SyncResult { deferred: vec![7], maybe_placed: vec![7, 8], ..Default::default() };
    assert_eq!(piece.pushed_count(), 2);
}

/// Once the messages that wait are sent, and before the server lists its mailboxes to the same run,
/// it files each in Sent itself: as it went, without a marker, and with a Message-ID of the
/// server's own when `own_id`.
fn the_server_files_them(rig: &Rig, own_id: bool) {
    the_server_files(rig, own_id, false);
}

/// The same, the last one first when `backwards`.
fn the_server_files(rig: &Rig, own_id: bool, backwards: bool) {
    let smtp = rig.smtp.world_handle();
    let file = move |world: &mut ImapWorld| {
        let sent = world.mailbox("Sent");
        let smtp = smtp.lock().unwrap();
        let mut delivered: Vec<_> = smtp.delivered.iter().collect();
        if backwards {
            delivered.reverse();
        }
        for delivery in delivered {
            let uid = sent.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 1;
            let lines: Vec<String> = delivery
                .data
                .split("\r\n")
                .map(|line| match line.split_once(": ") {
                    Some((name, _)) if own_id && name.eq_ignore_ascii_case("Message-ID") => format!("Message-ID: <{uid}.own@mail.example.org>"),
                    _ => line.to_string(),
                })
                .collect();
            sent.messages.push(fake::FakeMessage {
                uid,
                flags: "\\Seen".into(),
                internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
                body: lines.join("\r\n").into_bytes(),
                claimed_size: None,
            });
        }
    };
    rig.imap.world().meanwhile = vec![("LIST".into(), Box::new(file))];
}

/// A server that files what is sent through it itself, and says it is one of those (Coremail's,
/// 126.com and 163.com among them): MailCraft puts no second copy beside it, and the server's is
/// the message's, also when the server gave it a Message-ID of its own (#2864).
#[test]
fn a_server_known_to_file_what_is_sent_gets_no_second_copy() {
    for (uidplus, own_id) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut rig = Rig::with(uidplus);
        rig.imap.world().coremail = true;
        let id = rig.send("Filed by it");
        the_server_files_them(&rig, own_id);
        for _ in 0..3 {
            assert_eq!(rig.sync(), Vec::<String>::new());
            assert_eq!((rig.here("Filed by it"), rig.copies_there("Filed by it"), appends(&rig)), (1, 1, 0), "{uidplus} {own_id}");
        }
        rig.settled(id, "Filed by it");
        assert_eq!(rig.delivered(), 1);
    }
}

/// ...nor when the server files it only after the run that sent it.
#[test]
fn a_server_known_to_file_what_is_sent_may_do_so_after_the_run() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    let id = rig.send("Filed later");
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert!(rig.waits(id) && rig.copies_there("Filed later") == 0);
    the_server_files_them(&rig, false);
    assert_eq!(rig.sync(), Vec::<String>::new());
    rig.settled(id, "Filed later");
    assert_eq!((rig.here("Filed later"), appends(&rig)), (1, 0));
}

/// ...and one its owner told not to keep what is sent gets the copy with the next run, once.
#[test]
fn a_server_that_could_file_what_is_sent_and_does_not_gets_the_copy_with_the_next_run() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    let id = rig.send("Not filed");
    assert_eq!(rig.sync(), Vec::<String>::new());
    assert!(rig.in_sent_items(id) && rig.waits(id));
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
        rig.settled(id, "Not filed");
    }
    assert_eq!((rig.here("Not filed"), appends(&rig)), (1, 1));
}

/// A server that keeps the copy without its marker and its Message-ID: it is the same mail by its
/// date, people and subject, so it is the message's, shown once and never put there again (#2864).
#[test]
fn a_copy_that_lost_its_marker_and_its_message_id_is_there_once() {
    let mut rig = Rig::with(false);
    rig.imap.world().strip_on_append = vec!["X-MailCraft-Place".into(), "Message-ID".into()];
    let id = rig.send("Renamed");
    for _ in 0..4 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!((rig.here("Renamed"), appends(&rig)), (1, 1));
    rig.settled(id, "Renamed");
}

/// One copy on the server, filed by it under a Message-ID of its own, and MailCraft's refused:
/// one here too, now and after more runs (#2864).
#[test]
fn a_copy_the_server_filed_under_its_own_message_id_is_shown_once() {
    let mut rig = Rig::new();
    rig.imap.world().refuse = vec!["APPEND".into()];
    let id = rig.send("Its own id");
    the_server_files_them(&rig, true);
    for _ in 0..4 {
        rig.sync();
        assert_eq!((rig.here("Its own id"), rig.copies_there("Its own id")), (1, 1));
    }
    rig.settled(id, "Its own id");
}

/// Messages alike in subject, people and text are never taken for one another's copy: two sent in
/// the same second or one after the other are two here and there, and one sent from another
/// program at another time, or put there by another MailCraft, is a message of its own (#2864).
#[test]
fn messages_that_look_alike_are_never_taken_for_one() {
    for (apart, own_id) in [(0, true), (0, false), (1, true), (1, false)] {
        let mut rig = Rig::new();
        rig.imap.world().coremail = true;
        for n in 0..2 {
            rig.s.clock.now = Some(1_800_000_000 + n * apart);
            let made = json!({"account": rig.account, "to": "kit@example.org", "subject": "Alike", "body": "Hello."});
            rig.s.run("mail.new", &made).unwrap();
            rig.s.run("compose.send", &json!({})).unwrap();
        }
        the_server_files_them(&rig, own_id);
        for _ in 0..3 {
            assert_eq!(rig.sync(), Vec::<String>::new());
        }
        let mut uids: Vec<u32> = rig.s.mailbox.messages.values().filter(|m| m.subject == "Alike").map(|m| m.uid).collect();
        uids.sort_unstable();
        assert_eq!((uids, rig.copies_there("Alike"), appends(&rig)), (vec![1, 2], 2, 0), "{apart} {own_id}");
    }
    for other in ["later", "marked"] {
        let mut rig = Rig::new();
        rig.imap.world().refuse = vec!["APPEND".into()];
        let id = rig.send("Alike");
        rig.sync();
        assert!(rig.waits(id));
        let sent = rig.smtp.world().delivered[0].data.clone();
        let date = sent.split("\r\n").find(|line| line.starts_with("Date: ")).unwrap().to_string();
        let theirs = if other == "later" {
            sent.replace(&date, "Date: Mon, 7 Jul 2025 09:00:00 +0000")
        } else {
            format!("X-MailCraft-Place: sent-another\r\n{sent}")
        };
        let own = rig.message(id).message_id.trim_matches(['<', '>']).to_string();
        let theirs = theirs.replace(&own, "another@example.org");
        assert!(theirs.contains("another@example.org"));
        rig.imap.world().mailbox("Sent").messages.push(fake::FakeMessage {
            uid: 70,
            flags: "\\Seen".into(),
            internal_date: " 7-Jul-2025 09:00:00 +0000".into(),
            body: theirs.into_bytes(),
            claimed_size: None,
        });
        rig.sync();
        assert_eq!((rig.here("Alike"), rig.message(id).uid), (2, 0), "{other}");
    }
}

/// Two alike in all but their text, whose copies the server files in the other order under ids of
/// its own: each takes the copy that says what it says (#2864).
#[test]
fn of_messages_alike_in_all_but_their_text_each_takes_its_own_copy() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    rig.s.clock.now = Some(1_800_000_000);
    for text in ["The first.", "The second."] {
        let made = json!({"account": rig.account, "to": "kit@example.org", "subject": "Twins", "body": text});
        rig.s.run("mail.new", &made).unwrap();
        rig.s.run("compose.send", &json!({})).unwrap();
    }
    the_server_files(&rig, true, true);
    assert_eq!(rig.sync(), Vec::<String>::new());
    // (The server numbers from 1 what it files, the last one first.)
    let last_first = rig.smtp.world().delivered.iter().rev().map(|d| d.data.contains("The second.")).collect::<Vec<_>>();
    let filed = last_first.iter().map(|second| if *second { "The second." } else { "The first." });
    let filed: Vec<(u32, String)> = (1..).zip(filed.map(str::to_string)).collect();
    let mut here: Vec<(u32, String)> =
        rig.s.mailbox.messages.values().filter(|m| m.subject == "Twins").map(|m| (m.uid, m.body.text.trim().to_string())).collect();
    here.sort();
    assert_eq!(here, filed);
}

/// A copy the server filed under a Message-ID of its own: the people it went to have the one it was
/// sent with, which their replies name. A reply still counts as one, for "if nobody replies" and
/// for the conversation, and an answer to the sent message names both (#2864).
#[test]
fn a_reply_to_a_message_filed_under_another_message_id_is_known() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    let id = rig.send("Its own id");
    let now = rig.s.now();
    rig.s.run("mail.reminder", &json!({"ids": [id], "days": 2, "ifNoReply": true})).unwrap();
    the_server_files_them(&rig, true);
    rig.sync();
    rig.settled(id, "Its own id");
    let went = {
        let smtp = rig.smtp.world();
        let line = smtp.delivered[0].data.split("\r\n").find_map(|line| line.strip_prefix("Message-ID: ")).unwrap().to_string();
        line.trim_matches(['<', '>']).to_string()
    };
    assert_ne!(rig.message(id).message_id, went, "the server's own, by which its copy is found");
    let reply = format!(
        "From: kit@example.org\r\nTo: ada@example.org\r\nSubject: Re: Its own id\r\nDate: Mon, 7 Jul 2025 09:00:00 +0000\r\n\
         Message-ID: <back@example.org>\r\nIn-Reply-To: <{went}>\r\n\r\nYes.\r\n"
    );
    rig.imap.world().mailbox("INBOX").messages.push(fake::FakeMessage::new(1, "", reply));
    rig.sync();
    let back = rig.titled("Re: Its own id");
    let together = rig.s.conversation(id).contains(&back);
    let settled = rig.s.mailbox.settle_follow_ups(now + 3 * 86_400);
    assert_eq!((together, settled.cancelled, settled.raised), (true, vec![id], vec![]), "one conversation, and somebody replied");
    rig.s.run("mail.reply", &json!({"id": id})).unwrap();
    let references = rig.s.compose.as_ref().unwrap().references.clone();
    assert_eq!(references, [went, rig.message(id).message_id.clone()]);
}

/// A message with a file, sent to oneself: the copy in Sent Items and the one that arrived say the same,
/// so their conversation has it once (#3690), which one that only claims to be it never does.
#[test]
fn a_message_sent_to_oneself_is_known_when_it_arrives() {
    for forged in [false, true] {
        let mut rig = Rig::new();
        let made = json!({"account": rig.account, "to": "ada@example.org", "subject": "Shopping", "body": "Milk & bread.\n\nAnd tea, «today»."});
        rig.s.run("mail.new", &made).unwrap();
        rig.s.compose.as_mut().unwrap().attachments.push(mailcraft_model::Attachment::new("list.txt", "text/plain", b"milk\nbread\n".to_vec()));
        rig.s.run("compose.send", &json!({})).unwrap();
        let sent = rig.titled("Shopping");
        rig.sync();
        let data = rig.smtp.world().delivered[0].data.clone();
        let data = if forged { data.replace("bread", "money") } else { data };
        rig.imap.world().mailbox("INBOX").messages.push(fake::FakeMessage::new(1, "", data));
        rig.sync();
        let inbox = rig.folder_named("Inbox");
        let here = rig.s.mailbox.messages.values().find(|m| m.folder == inbox).unwrap().id;
        let both = if forged { vec![sent, here] } else { vec![here] };
        assert_eq!(*rig.s.conversation(here), both, "forged: {forged}");
    }
}

/// Sent in the same second, alike in all but the file each carries, and filed by the server the other
/// way round under ids of its own: each takes the copy with its file (#2864).
#[test]
fn of_messages_alike_in_all_but_their_files_each_takes_its_own_copy() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    let ids = send_alike(&mut rig, &["first", "second"]);
    the_server_files(&rig, true, true);
    assert_eq!(rig.sync(), Vec::<String>::new());
    // (Each file as base64 has it.)
    for (id, file) in ids.iter().zip(["Zmlyc3Q=", "c2Vjb25k"]) {
        let uid = rig.message(*id).uid;
        let mut imap = rig.imap.world();
        let there = imap.mailbox("Sent").messages.iter().find(|m| m.uid == uid).map(|m| String::from_utf8_lossy(&m.body).contains(file));
        assert_eq!(there, Some(true), "{file}");
    }
}

/// Another program's message alike in all but its file is no copy of one that waits; nor is one whose text
/// the server changed, when it may be that of either of two. Of one alone it is, and so is the same.
#[test]
fn a_copy_that_may_be_anothers_is_taken_for_nobodys() {
    let (file, text) = (("Zmlyc3Q=", "dGhpcmQ="), ("Hello.", "Hello, all."));
    for (files, (from, to), taken) in
        [(&["first"][..], (file.0, file.0), true), (&["first"], file, false), (&["first"], text, true), (&["same", "same"], text, false)]
    {
        let mut rig = Rig::new();
        rig.imap.world().coremail = true;
        let ids = send_alike(&mut rig, files);
        let smtp = rig.smtp.world_handle();
        // (In the run that sends it, before the server lists its mailboxes: a later one finds nothing waiting.)
        let file_it = move |world: &mut ImapWorld| {
            let sent = smtp.lock().unwrap().delivered[0].data.clone();
            assert!(sent.contains(from), "{sent}");
            let own = sent.split("\r\n").find(|line| line.starts_with("Message-ID: ")).unwrap().to_string();
            let theirs = sent.replace(from, to).replace(&own, "Message-ID: <another@example.org>");
            world.mailbox("Sent").messages.push(fake::FakeMessage::new(70, "\\Seen", theirs));
        };
        rig.imap.world().meanwhile = vec![("LIST".into(), Box::new(file_it))];
        rig.sync();
        assert_eq!(ids.iter().any(|id| rig.message(*id).uid == 70), taken, "{files:?} {to}");
        assert_eq!(rig.here("Alike"), files.len() + usize::from(!taken), "{files:?} {to}");
    }
}

/// Alike in all but the names of their files, whose bytes are the same: each takes the copy with its
/// file's name. When the server drops the names, nothing tells whose a copy is, and it is nobody's.
/// Of two that are the same in everything, each takes one: there is nothing to mix up (#2864).
#[test]
fn of_messages_alike_in_all_but_the_names_of_their_files_none_takes_anothers_copy() {
    for (files, renamed) in [(["first.bin", "second.bin"], false), (["first.bin", "second.bin"], true), (["same.bin", "same.bin"], false)] {
        let mut rig = Rig::new();
        rig.imap.world().coremail = true;
        let ids = send_named(&mut rig, &[(files[0], "same"), (files[1], "same")]);
        the_server_files(&rig, true, true);
        if renamed {
            let smtp = rig.smtp.world_handle();
            let (at, file) = rig.imap.world().meanwhile.remove(0);
            let rename = move |world: &mut ImapWorld| {
                for delivery in &mut smtp.lock().unwrap().delivered {
                    delivery.data = delivery.data.replace("first.bin", "x.bin").replace("second.bin", "x.bin");
                }
                file(world);
            };
            rig.imap.world().meanwhile = vec![(at, Box::new(rename))];
        }
        rig.sync();
        let taken: Vec<u32> = ids.iter().map(|id| rig.message(*id).uid).collect();
        if renamed {
            assert_eq!((taken, rig.here("Alike")), (vec![0, 0], 4), "{files:?}");
            continue;
        }
        assert_eq!(rig.here("Alike"), 2, "{files:?}");
        for (uid, file) in taken.iter().zip(files) {
            let mut imap = rig.imap.world();
            let there = imap.mailbox("Sent").messages.iter().find(|m| m.uid == *uid).map(|m| String::from_utf8_lossy(&m.body).contains(file));
            assert_eq!(there, Some(true), "{file}");
        }
    }
}

/// Two whose pictures are the same files, but each shown where the other shows the other's: a copy is
/// of the one that shows them as it does (#2864).
#[test]
fn of_messages_that_show_the_same_pictures_in_another_order_each_takes_its_own_copy() {
    for backwards in [false, true] {
        let mut rig = Rig::new();
        rig.imap.world().coremail = true;
        let ids = send_named(&mut rig, &[("p.png", "red"), ("p.png", "red")]);
        for (id, [red, blue]) in ids.iter().zip([["one", "two"], ["two", "one"]]) {
            let m = rig.s.mailbox.message_mut(*id).unwrap();
            m.body.html = Some("<p>Hello.</p><img src=\"cid:one\"><img src=\"cid:two\">".into());
            let picture = |cid: &str, data: &str| mailcraft_model::Attachment {
                content_id: cid.into(),
                inline: true,
                ..mailcraft_model::Attachment::new("p.png", "image/png", data.as_bytes().to_vec())
            };
            m.attachments = vec![picture(red, "red"), picture(blue, "blue")];
        }
        the_server_files(&rig, true, backwards);
        rig.sync();
        assert_eq!(rig.here("Alike"), 2);
        for (id, first) in ids.iter().zip(["<one>", "<two>"]) {
            let uid = rig.message(*id).uid;
            let mut imap = rig.imap.world();
            let there = imap.mailbox("Sent").messages.iter().find(|m| m.uid == uid).map(|m| String::from_utf8_lossy(&m.body).into_owned());
            let ids = there.iter().flat_map(|raw| raw.lines()).filter_map(|line| line.strip_prefix("Content-ID: ")).collect::<Vec<_>>();
            assert_eq!(ids.first().map(|id| id.trim()), Some(first), "{backwards} {ids:?}");
        }
    }
}

/// Moved on before the copy the server filed under its own Message-ID came down: it keeps both
/// names, the server's and the one it was sent with, and its UID is that of where it is now.
#[test]
fn a_message_moved_on_before_its_copy_under_another_id_came_keeps_both_names() {
    let mut rig = Rig::new();
    rig.imap.world().coremail = true;
    let id = rig.send("Moved, renamed");
    the_server_files_them(&rig, true);
    let projects = rig.folder_named("Projects");
    let sent = |piece: &SyncResult| !piece.sent.is_empty();
    rig.sync_doing(sent, move |s| {
        s.run("mail.move", &json!({"id": id, "folder": projects})).unwrap();
    });
    for _ in 0..2 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    let went = rig.smtp.world().delivered[0].data.split("\r\n").find_map(|line| line.strip_prefix("Message-ID: ")).unwrap().to_string();
    let m = rig.message(id);
    assert_eq!((m.folder, rig.here("Moved, renamed"), rig.copies_in("Projects", "Moved, renamed")), (projects, 1, 1));
    assert_ne!(m.uid, 0);
    assert_eq!((m.message_id.as_str(), m.sent_id.as_str()), ("1.own@mail.example.org", went.trim_matches(['<', '>'])));
}

/// Two messages with no Message-ID, alike in all but how their HTML is marked up, moved on a server
/// that doesn't say where it put them: both are known to be there, so each takes a copy as it comes,
/// and none shows twice.
#[test]
fn moved_messages_that_nothing_tells_apart_are_there_once_each() {
    let mut rig = Rig::with(false);
    for (uid, mark) in [(1, "b"), (2, "i")] {
        let mail = format!(
            "From: kit@example.org\r\nTo: ada@example.org\r\nSubject: Same\r\nDate: Mon, 7 Jul 2025 09:00:00 +0000\r\n\
             MIME-Version: 1.0\r\nContent-Type: text/html\r\n\r\n<p><{mark}>Hello</{mark}></p>\r\n"
        );
        rig.imap.world().mailbox("INBOX").messages.push(fake::FakeMessage::new(uid, "", mail));
    }
    assert_eq!(rig.sync(), Vec::<String>::new());
    let ids: Vec<Id> = rig.s.mailbox.messages.values().filter(|m| m.subject == "Same").map(|m| m.id).collect();
    assert_eq!(ids.len(), 2);
    let projects = rig.folder_named("Projects");
    rig.s.run("mail.move", &json!({"ids": ids, "folder": projects})).unwrap();
    for _ in 0..3 {
        assert_eq!(rig.sync(), Vec::<String>::new());
    }
    assert_eq!((rig.here("Same"), rig.copies_in("Projects", "Same")), (2, 2));
    assert!(ids.iter().all(|id| rig.message(*id).uid != 0));
}

/// Copies of which only the start came, filed under ids of the server's own: what a preview says and
/// what files it shows prove nothing, so none is taken for that of one of two. The one message it may
/// be that of takes it.
#[test]
fn a_copy_of_which_only_the_start_came_is_never_taken_for_one_of_two() {
    for texts in [&["Hello.", "Hello. And more."][..], &["Hello. And more."]] {
        let mut rig = Rig::new();
        rig.imap.world().coremail = true;
        rig.s.clock.now = Some(1_800_000_000);
        for text in texts {
            let made = json!({"account": rig.account, "to": "kit@example.org", "subject": "Alike", "body": text});
            rig.s.run("mail.new", &made).unwrap();
            rig.s.run("compose.send", &json!({})).unwrap();
        }
        let ids: Vec<Id> = rig.s.mailbox.messages.values().filter(|m| m.subject == "Alike").map(|m| m.id).collect();
        the_server_files(&rig, true, true);
        let mut request = sync_request(&rig.s, rig.account).unwrap();
        request.password = PASSWORD.into();
        let (mut totals, mut cut) = (SyncTotals::default(), 0);
        mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |mut piece| {
            for m in piece.folders.iter_mut().flat_map(|f| &mut f.new).filter(|m| m.subject == "Alike") {
                (m.unfetched, m.body.text) = (true, "Hello.".into());
                cut += 1;
            }
            apply_sync_part(&mut rig.s, &mut totals, piece).unwrap();
        });
        assert_eq!(cut, texts.len());
        let taken = ids.iter().filter(|id| rig.message(**id).uid != 0).count();
        let alone = texts.len() == 1;
        assert_eq!((taken, rig.here("Alike")), if alone { (1, 1) } else { (0, 4) }, "{texts:?}");
    }
}

/// Messages sent in one second, alike in all but the file each carries.
fn send_alike(rig: &mut Rig, files: &[&str]) -> Vec<Id> {
    let files: Vec<(&str, &str)> = files.iter().map(|file| ("list.bin", *file)).collect();
    send_named(rig, &files)
}

/// The same, each file by its name and what it says.
fn send_named(rig: &mut Rig, files: &[(&str, &str)]) -> Vec<Id> {
    rig.s.clock.now = Some(1_800_000_000);
    let send = |(name, file): &(&str, &str)| {
        let before: Vec<Id> = rig.s.mailbox.messages.keys().copied().collect();
        rig.s.run("mail.new", &json!({"account": rig.account, "to": "kit@example.org", "subject": "Alike", "body": "Hello."})).unwrap();
        let file = mailcraft_model::Attachment::new(*name, "application/octet-stream", file.as_bytes().to_vec());
        rig.s.compose.as_mut().unwrap().attachments.push(file);
        rig.s.run("compose.send", &json!({})).unwrap();
        rig.s.mailbox.messages.values().find(|m| m.subject == "Alike" && !before.contains(&m.id)).unwrap().id
    };
    files.iter().map(send).collect()
}
