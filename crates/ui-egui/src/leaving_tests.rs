// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Closing while a Send/Receive is under way ([`crate::leaving`]): what it did on the server by the
//! time it stopped is in the mailbox file. The servers are stand-ins; every address is invented.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mailcraft_engine::{Session, store};
use mailcraft_model::sync::{FolderDelta, Moved, RemoteOp, SyncRequest, SyncResult};
use mailcraft_model::{Address, FolderKind, Id, Mailbox, Message};
use serde_json::json;

use crate::{MailApp, Services};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!("mailcraft-leaving-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Runs = Arc<Mutex<Vec<(SyncRequest, Sender<SyncResult>)>>>;

/// A window over a mailbox file, with an account whose Inbox has three messages the server has.
struct Rig {
    app: MailApp,
    ctx: egui::Context,
    runs: Runs,
    account: Id,
    trash: Id,
    path: PathBuf,
    _tmp: Temp,
}

fn rig(name: &str) -> Rig {
    let tmp = Temp::new(name);
    let path = tmp.0.join("mailbox.mailcraft");
    let mut app = MailApp::new(Session::empty(), Services::default());
    app.autosave = true;
    app.session.path = Some(path.clone());
    let server = |port| json!({"host": "mail.example.org", "port": port, "security": "tls"});
    let params = json!({"email": "noor@example.org", "incoming": server(993), "outgoing": server(465)});
    let account = app.execute("account.add", params).unwrap()["id"].as_u64().unwrap();
    app.passwords.insert(account, "a-made-up-secret".into());
    let runs = Runs::default();
    let asked = runs.clone();
    app.services.sync = Some(Box::new(move |request| {
        let (tx, rx) = mpsc::channel();
        asked.lock().unwrap().push((request, tx));
        rx
    }));
    let folder = |kind| app.session.mailbox.folder_of_kind(account, kind).unwrap();
    let (inbox, trash) = (folder(FolderKind::Inbox), folder(FolderKind::Deleted));
    let mut rig = Rig { app, ctx: egui::Context::default(), runs, account, trash, path, _tmp: tmp };
    let message = |uid: u32| Message {
        uid,
        message_id: format!("{uid}@example.org"),
        from: Address::new("Rowan Pike", "rowan@example.org"),
        subject: format!("Mail {uid}"),
        ..Default::default()
    };
    let delta = |id, remote: &str, kind, new: Vec<Message>| FolderDelta {
        id: Some(id),
        remote: remote.into(),
        kind,
        uid_validity: 7,
        uid_seen: new.iter().map(|m| m.uid).max().unwrap_or(0),
        new,
        ..Default::default()
    };
    let folders = vec![
        delta(inbox, "INBOX", FolderKind::Inbox, vec![message(1), message(2), message(3)]),
        delta(trash, "Trash", FolderKind::Deleted, Vec::new()),
    ];
    rig.sync();
    rig.last_run().1.send(SyncResult { account, folders, ..Default::default() }).unwrap();
    rig.app.poll_sync();
    assert!(rig.app.sync_rx.is_none());
    rig
}

impl Rig {
    fn sync(&mut self) {
        self.app.execute("ui.sync", json!({"account": self.account})).unwrap();
    }

    fn last_run(&self) -> (SyncRequest, Sender<SyncResult>) {
        self.runs.lock().unwrap().pop().expect("a Send/Receive was asked for")
    }

    fn on_disk(&self) -> Mailbox {
        store::open(&self.path).unwrap().mailbox
    }
}

/// The server's answer to every move `request` asks for.
fn all_moved(request: &SyncRequest) -> Vec<Moved> {
    request
        .ops
        .iter()
        .filter_map(|op| match op {
            RemoteOp::Move { message, from, uid, to_folder, .. } => Some(Moved {
                message: *message,
                from: from.clone(),
                uid: *uid,
                to_folder: *to_folder,
                new_uid: uid + 100,
                uid_validity: 7,
                ..Default::default()
            }),
            _ => None,
        })
        .collect()
}

/// Two commands of a big move: one was answered, the other is on its way when the window closes.
/// Both are known in the file, and the run asks for no third.
#[test]
fn what_a_move_did_until_the_window_closed_is_in_the_file() {
    let mut r = rig("move");
    let ids: Vec<Id> = r.app.session.mailbox.messages.values().filter(|m| m.uid != 0).map(|m| m.id).collect();
    r.app.execute("mail.move", json!({"ids": ids, "folder": r.trash})).unwrap();
    r.sync();
    let (request, tx) = r.last_run();
    let (account, cancel) = (r.account, r.app.services.sync_cancel.clone());
    let moved = all_moved(&request);
    assert_eq!(moved.len(), 3);
    let piece = move |n: usize, partial| SyncResult { account, moved: vec![moved[n].clone()], partial, ..Default::default() };
    tx.send(piece(0, true)).unwrap();
    let run = std::thread::spawn(move || {
        while !cancel.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        // The server answers the command that was on its way.
        std::thread::sleep(Duration::from_millis(100));
        let _ = tx.send(SyncResult { stopped: true, ..piece(1, false) });
    });
    r.app.save_on_exit().unwrap();
    // (Without the fix nobody calls the run off.)
    r.app.services.sync_cancel.store(true, Ordering::Relaxed);
    run.join().unwrap();
    let mailbox = r.on_disk();
    let mut uids: Vec<u32> = mailbox.messages.values().filter(|m| m.folder == r.trash).map(|m| m.uid).collect();
    uids.sort_unstable();
    assert_eq!(uids, [0, 101, 102], "where the server has them now");
    assert_eq!(mailbox.pending.len(), 1, "the third still waits");
}

/// A move is on its way when the owner takes it back, and closes: nothing waits to go here then,
/// but the server moves the messages all the same. Its answer is waited for, so that the next run
/// moves them back there; without it they would be found gone from the Inbox, and stay moved.
#[test]
fn a_move_taken_back_while_it_was_on_its_way_is_moved_back_by_the_next_run() {
    for by_undo in [true, false] {
        let mut r = rig(if by_undo { "undone" } else { "moved-back" });
        let inbox = r.app.session.mailbox.folder_of_kind(r.account, FolderKind::Inbox).unwrap();
        let ids: Vec<Id> = r.app.session.mailbox.messages.values().filter(|m| m.uid != 0).map(|m| m.id).collect();
        r.app.execute("mail.move", json!({"ids": ids, "folder": r.trash})).unwrap();
        r.sync();
        let (request, tx) = r.last_run();
        if by_undo {
            r.app.execute("edit.undo", json!({})).unwrap();
        } else {
            r.app.execute("mail.move", json!({"ids": ids, "folder": inbox})).unwrap();
        }
        assert_eq!(r.app.waiting_to_go(r.account), 0);
        let (account, moved) = (r.account, all_moved(&request));
        let run = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = tx.send(SyncResult { account, moved, stopped: true, ..Default::default() });
        });
        r.app.save_on_exit().unwrap();
        run.join().unwrap();
        let mailbox = r.on_disk();
        let mut back: Vec<(&str, u32)> = mailbox.pending.iter().map(|p| p.source()).collect();
        back.sort_unstable();
        assert_eq!(back, [("Trash", 101), ("Trash", 102), ("Trash", 103)], "undone: {by_undo}");
        assert_eq!(mailbox.messages.values().filter(|m| m.folder == inbox && m.uid == 0).count(), 3);
    }
}

/// A message that is being sent as the window closes: when the server's answer comes, it is filed
/// as sent; when it doesn't, closing waits only so long, and the message is in the Outbox, marked,
/// so that the next start holds it as one that may have been sent. It is never in no folder.
#[test]
fn a_message_on_its_way_out_is_filed_as_sent_or_stays_in_the_outbox() {
    for answers in [true, false] {
        let mut r = rig(if answers { "sent" } else { "unanswered" });
        let outbox = r.app.session.mailbox.folder_of_kind(r.account, FolderKind::Outbox).unwrap();
        let waiting = Message {
            account: r.account,
            folder: outbox,
            to: vec![Address::new("Ines", "ines@example.org")],
            subject: "On its way".into(),
            read: true,
            ..Default::default()
        };
        let id = r.app.session.mailbox.add_message(waiting).unwrap();
        r.sync();
        let (request, tx) = r.last_run();
        assert_eq!(request.outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [id]);
        let account = r.account;
        let run = std::thread::spawn({
            let tx = tx.clone();
            move || {
                std::thread::sleep(Duration::from_millis(100));
                if answers {
                    let _ = tx.send(SyncResult { account, sent: vec![id], ..Default::default() });
                }
            }
        });
        let started = Instant::now();
        r.app.save_on_exit().unwrap();
        assert_eq!(started.elapsed() >= crate::leaving::RUN_WAIT, !answers, "{:?}", started.elapsed());
        run.join().unwrap();
        // (The run is still there, saying nothing.)
        drop(tx);
        let mailbox = r.on_disk();
        let there: Vec<_> = mailbox.messages.values().filter(|m| m.subject == "On its way").collect();
        assert_eq!(there.len(), 1);
        let kind = mailbox.folder(there[0].folder).unwrap().kind;
        assert_eq!((kind, there[0].sending), if answers { (FolderKind::Sent, false) } else { (FolderKind::Outbox, true) });
    }
}

/// A run that only brings mail down has nothing to lose: closing doesn't wait for it.
#[test]
fn a_run_that_only_reads_is_not_waited_for() {
    let mut r = rig("reading");
    r.sync();
    let (_, _tx) = r.last_run();
    let started = Instant::now();
    r.app.save_on_exit().unwrap();
    assert!(started.elapsed() < crate::leaving::RUN_WAIT, "{:?}", started.elapsed());
    assert!(r.app.services.sync_cancel.load(Ordering::Relaxed), "called off all the same");
    // And no other starts.
    let _ = r.app.execute("ui.sync", json!({"account": r.account}));
    r.app.logic(&r.ctx);
    assert!(r.runs.lock().unwrap().is_empty());
}

/// A saver that never says it has written anything.
struct NeverDone;

impl mailcraft_engine::io::BackgroundSave for NeverDone {
    fn follow(&self, _: &std::path::Path) {}
    fn submit(&self, _: &std::path::Path, _: &Mailbox, _: u64) {}
    fn reports(&self) -> Vec<mailcraft_engine::io::SaveReport> {
        Vec::new()
    }
    fn flush(&self) {}
}

/// The mailbox is still being written with the marks of what is to be sent when the window goes:
/// nothing was handed to the server, so nothing is held as one that may have been sent.
#[test]
fn a_send_that_waited_for_the_saver_never_went() {
    let mut r = rig("gate");
    r.app.services.saver = Some(Box::new(NeverDone));
    let outbox = r.app.session.mailbox.folder_of_kind(r.account, FolderKind::Outbox).unwrap();
    let to = vec![Address::new("Ines", "ines@example.org")];
    let id = r.app.session.mailbox.add_message(Message { account: r.account, folder: outbox, to, ..Default::default() }).unwrap();
    r.sync();
    assert!(r.app.session.mailbox.message(id).unwrap().sending && r.runs.lock().unwrap().is_empty());
    let started = Instant::now();
    let _ = r.app.save_on_exit();
    assert!(started.elapsed() < crate::leaving::RUN_WAIT, "{:?}", started.elapsed());
    let m = r.app.session.mailbox.message(id).unwrap();
    assert_eq!((m.folder, m.sending), (outbox, false));
}
