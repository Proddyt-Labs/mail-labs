// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a run brings to a device that can't hold a whole mailbox (#2804): no more than the device
//! has room for, the Inbox and the newest mail first, every folder something, and nothing twice.

use std::sync::atomic::{AtomicBool, Ordering};

use mailcraft_model::device_limits::DeviceRoom;
use mailcraft_model::sync::{FolderState, SyncRequest, SyncResult};
use mailcraft_model::{Account, AccountKind, FolderKind, Security, Server};

use crate::fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};

const PASSWORD: &str = "hunter2";

fn eml(subject: &str, more: &str) -> String {
    format!("From: Bob <bob@example.org>\r\nTo: ada@example.org{more}\r\nSubject: {subject}\r\n\r\nHello.\r\n")
}

fn mailbox(raw: &str, count: u32) -> FakeMailbox {
    FakeMailbox::new(raw, "", 11, (1..=count).map(|uid| FakeMessage::new(uid, "", eml(&format!("{raw} {uid}"), ""))).collect())
}

fn server(mailboxes: Vec<FakeMailbox>) -> FakeImap {
    Fake::imap(ImapWorld { user: "ada".into(), password: PASSWORD.into(), mailboxes, ..Default::default() })
}

/// The mailbox as a device has it: what each run brought is taken in piece by piece.
struct Device {
    request: SyncRequest,
    /// What the last complete reading of each folder said isn't here, and of that what is to come.
    not_here: std::collections::HashMap<String, (u32, u32)>,
}

impl Device {
    fn new(imap: &FakeImap, free: u64, most: u64) -> Device {
        let account = Account {
            id: 7,
            email: "ada@example.org".into(),
            kind: AccountKind::Imap,
            username: "ada".into(),
            incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
            ..Default::default()
        };
        let folders = FolderKind::STANDARD.iter().zip(100..).map(|(kind, id)| FolderState { id, kind: *kind, ..Default::default() }).collect();
        let device = Some(DeviceRoom { free, most });
        Device {
            request: SyncRequest { account, password: PASSWORD.into(), folders, device, max_per_folder: 500, ..Default::default() },
            not_here: Default::default(),
        }
    }

    fn room(&mut self, free: u64, most: u64) {
        self.request.device = Some(DeviceRoom { free, most });
    }

    fn state(&mut self, remote: &str, kind: FolderKind) -> &mut FolderState {
        let folders = &mut self.request.folders;
        let at = folders.iter().position(|f| f.remote == remote || (f.remote.is_empty() && f.kind == kind && kind != FolderKind::Custom));
        let at = at.unwrap_or_else(|| {
            folders.push(FolderState { id: 200 + folders.len() as u64, kind, ..Default::default() });
            folders.len() - 1
        });
        folders[at].remote = remote.into();
        &mut folders[at]
    }

    fn take(&mut self, piece: &SyncResult) -> usize {
        for f in &piece.listed {
            self.state(&f.remote, f.kind);
        }
        for d in &piece.folders {
            let s = self.state(&d.remote, d.kind);
            s.uid_validity = d.uid_validity;
            s.uid_seen = s.uid_seen.max(d.uid_seen);
            if d.uid_from != 0 {
                s.uid_from = d.uid_from;
            }
            if let Some(gaps) = &d.uid_gaps {
                s.uid_gaps.clone_from(gaps);
            }
            s.not_opened = false;
            if d.complete {
                s.status = d.status;
                self.not_here.insert(d.remote.clone(), d.not_here.unwrap());
                let s = self.state(&d.remote, d.kind);
                s.older_there = d.not_here.unwrap().1;
            }
            let s = self.state(&d.remote, d.kind);
            for m in &d.new {
                assert!(!s.known_uids.contains(&m.uid), "{} {} came twice", d.remote, m.uid);
                s.known_uids.push(m.uid);
            }
        }
        for remote in &piece.not_opened {
            self.state(remote, FolderKind::Custom).not_opened = true;
        }
        piece.new_count()
    }

    /// The mail before the newest `keep` left the device, as a trim does it.
    fn trim(&mut self, remote: &str, keep: usize) {
        let known = &mut self.state(remote, FolderKind::Inbox).known_uids;
        known.sort_unstable();
        known.drain(..known.len() - keep);
    }

    /// One run to its end: how many messages came.
    fn run(&mut self) -> usize {
        let result = crate::sync(&self.request);
        assert_eq!(result.errors, Vec::<String>::new());
        self.take(&result)
    }

    fn have(&self, remote: &str) -> Vec<u32> {
        let mut uids = self.request.folders.iter().find(|f| f.remote == remote).map(|f| f.known_uids.clone()).unwrap_or_default();
        uids.sort_unstable();
        uids
    }
}

#[test]
fn a_first_run_brings_what_there_is_room_for_the_inbox_first_and_some_of_every_folder() {
    let mut boxes = vec![mailbox("INBOX", 80)];
    boxes.extend((0..9).map(|n| mailbox(&format!("Folder {n}"), 50)));
    let imap = server(boxes);
    let mut device = Device::new(&imap, 80, 100);
    let came = device.run();
    assert!(came <= 100, "{came}");
    assert_eq!(device.have("INBOX"), (31..=80).collect::<Vec<u32>>(), "half of it, the newest");
    for n in 0..9 {
        let have = device.have(&format!("Folder {n}"));
        assert!(have.len() >= 5 && have.last() == Some(&50), "{n}: {have:?}");
    }
    // Full: the next runs bring nothing down again, and nothing older.
    device.room(0, 100);
    assert_eq!(device.run(), 0);
    // Mail that comes new still does.
    imap.world().mailboxes[3].messages.push(FakeMessage::new(51, "", eml("New", "")));
    assert_eq!(device.run(), 1);
    // With room again (a larger cap) the rest comes, each once: the simulator counts.
    device.room(10_000, 10_500);
    device.run();
    device.run();
    assert_eq!((device.have("INBOX").len(), device.have("Folder 0").len()), (80, 50));
}

#[test]
fn new_mail_past_the_room_waits_for_the_next_run_and_is_not_lost() {
    let imap = server(vec![mailbox("INBOX", 5), mailbox("Lists", 10)]);
    let mut device = Device::new(&imap, 1_000, 1_500);
    device.run();
    assert_eq!(device.have("Lists").len(), 10);
    let flood = (11..=70).map(|uid| FakeMessage::new(uid, "", eml(&format!("L{uid}"), "")));
    imap.world().mailboxes[1].messages.extend(flood);
    device.room(0, 25);
    assert_eq!(device.run(), 25);
    assert_eq!(device.have("Lists").last(), Some(&70), "the newest first");
    assert_eq!((device.run(), device.run(), device.run()), (25, 10, 0));
    assert_eq!(device.have("Lists"), (1..=70).collect::<Vec<u32>>());
}

#[test]
fn with_more_folders_than_room_the_rest_are_said_and_come_with_the_next_runs() {
    let mut boxes = vec![mailbox("INBOX", 40)];
    boxes.extend((0..30).map(|n| mailbox(&format!("F{n}"), 3)));
    let imap = server(boxes);
    let mut device = Device::new(&imap, 0, 20);
    let result = crate::sync(&device.request);
    assert!(device.take(&result) <= 20);
    assert!(!result.read_through && !result.not_read.is_empty() && result.not_read.iter().all(|(_, there)| *there == 3), "{:?}", result.not_read);
    for _ in 0..8 {
        assert!(device.run() <= 20);
    }
    assert!((0..30).all(|n| device.have(&format!("F{n}")).contains(&3)), "each has its newest");
}

/// The sender decides how long a message's names are: they count for what they take.
#[test]
fn mail_with_hundreds_of_recipients_takes_more_of_the_room() {
    let many: String = (0..350).map(|n| format!(",\r\n <person{n}@list.example.org>")).collect();
    let heavy = (1..=200).map(|uid| FakeMessage::new(uid, "", eml(&format!("H{uid}"), &many))).collect();
    let imap = server(vec![FakeMailbox::new("INBOX", "", 11, heavy)]);
    let mut device = Device::new(&imap, 200, 200);
    let came = device.run();
    assert!((5..40).contains(&came), "{came}");
    assert!(device.have("INBOX").contains(&200));
}

/// A run that is cut off (the app was killed): what came is kept, and the next goes on below it.
#[test]
fn a_run_cut_off_goes_on_where_it_was() {
    let imap = server(vec![mailbox("INBOX", 300)]);
    let mut device = Device::new(&imap, 200, 240);
    let cancel = AtomicBool::new(false);
    let mut pieces = Vec::new();
    crate::sync_with(&device.request, &cancel, &mut |piece| {
        pieces.push(piece);
        if pieces.iter().map(SyncResult::new_count).sum::<usize>() >= 50 {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    // The last pieces never got there.
    let mut first = 0;
    for piece in &pieces {
        first += device.take(piece);
        if first >= 50 {
            break;
        }
    }
    assert!((50..120).contains(&first), "{first}");
    device.room(200 - first as u64, 240 - first as u64);
    let second = device.run();
    assert!(second > 0);
    assert_eq!(device.have("INBOX"), (301 - (first + second) as u32..=300).collect::<Vec<u32>>(), "no hole, nothing twice");
}

/// Nothing comes whole by itself, whatever it is: drafts, the Drafts folder, mail without a date.
#[test]
fn on_a_device_everything_long_comes_as_its_start() {
    let long = |uid, flags: &str, date: &str| {
        let mut m = FakeMessage::new(uid, flags, format!("{}{}", eml(&format!("M{uid}"), ""), "word ".repeat(10_000)));
        m.internal_date = date.into();
        m
    };
    let now = "15-Oct-2026 09:52:37 +0000";
    let inbox = vec![long(1, "\\Draft", now), long(2, "", ""), long(3, "", now)];
    let imap = server(vec![FakeMailbox::new("INBOX", "", 11, inbox), FakeMailbox::new("Drafts", "\\Drafts", 12, vec![long(1, "", now)])]);
    let device = Device::new(&imap, 1_000, 1_500);
    let result = crate::sync(&device.request);
    let all: Vec<_> = result.folders.iter().flat_map(|f| &f.new).collect();
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|m| m.unfetched && m.body.text.len() < 17_000));
}

/// Second review: mail that comes to a folder that was empty when it was first read, on a full device.
#[test]
fn r2_new_mail_past_the_room_in_a_folder_that_was_empty_comes_too() {
    let imap = server(vec![mailbox("INBOX", 5), mailbox("Lists", 0)]);
    let mut device = Device::new(&imap, 1_000, 1_500);
    device.run();
    let flood = (1..=60).map(|uid| FakeMessage::new(uid, "", eml(&format!("L{uid}"), "")));
    imap.world().mailboxes[1].messages.extend(flood);
    device.room(0, 25);
    let came: Vec<usize> = (0..5).map(|_| device.run()).collect();
    assert_eq!(device.have("Lists").len(), 60, "{came:?}");
}

/// Second review: a folder the server lists but never lets be read keeps the older mail of the
/// folders before it away for good.
#[test]
fn r2_older_mail_comes_though_a_folder_can_never_be_read() {
    let imap = server(vec![mailbox("INBOX", 5), mailbox("Aaa", 300), mailbox("Zzz", 3)]);
    imap.world().mailboxes[2].refuse_open = true;
    let mut device = Device::new(&imap, 200, 240);
    for _ in 0..5 {
        let result = crate::sync(&device.request);
        device.take(&result);
        device.room(1_000, 1_500);
    }
    assert_eq!(device.have("Aaa").len(), 300);
}

/// What left the device doesn't come back, so a folder nothing changed in isn't opened for it, with
/// however much room.
#[test]
fn a_folder_whose_mail_left_the_device_is_not_opened_again_each_round() {
    let imap = server(vec![mailbox("INBOX", 1), mailbox("Lists", 40)]);
    let mut device = Device::new(&imap, 1_000, 1_500);
    device.run();
    assert_eq!(device.not_here["Lists"], (0, 0));
    device.trim("Lists", 10);
    imap.world().mailboxes[1].messages.push(FakeMessage::new(41, "", eml("New", "")));
    assert_eq!(device.run(), 1);
    assert_eq!(device.not_here["Lists"], (30, 0), "there, and not to come");
    let opened = |imap: &FakeImap| imap.world().log.iter().filter(|l| l.contains("Lists") && !l.contains("STATUS")).count();
    let before = opened(&imap);
    for _ in 0..3 {
        assert_eq!(device.run(), 0);
    }
    assert!(before > 0 && opened(&imap) == before);
    // What there was no room for is another matter.
    let imap = server(vec![mailbox("INBOX", 1), mailbox("Lists", 40)]);
    let mut device = Device::new(&imap, 10, 10);
    device.run();
    let came = device.have("Lists").len() as u32;
    assert_eq!(device.not_here["Lists"], (40 - came, 40 - came));
}

/// A message given up on after its tries isn't more mail that is to come.
#[test]
fn a_message_given_up_on_is_not_more_mail_on_the_server() {
    let imap = server(vec![mailbox("INBOX", 1), mailbox("Lists", 5)]);
    let mut device = Device::new(&imap, 1_000, 1_500);
    device.run();
    let lists = device.state("Lists", FolderKind::Custom);
    lists.known_uids.retain(|uid| *uid != 3);
    lists.failing.insert(3, mailcraft_model::sync::MAX_TRIES);
    imap.world().mailboxes[1].messages.push(FakeMessage::new(6, "", eml("New", "")));
    device.run();
    assert_eq!((device.have("Lists"), device.not_here["Lists"]), (vec![1, 2, 4, 5, 6], (0, 0)));
}
