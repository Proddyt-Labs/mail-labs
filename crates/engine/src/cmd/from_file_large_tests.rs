// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox file may name any number of changes of any number of people: opening one costs no more than
//! the file is large. Each is opened by a process of its own whose memory is limited. Synthetic
//! addresses only.

use std::path::{Path, PathBuf};

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind};
use mailcraft_model::remote::{EventChange, EventChangeKind, EventCheck, MAX_EVENT_CHANGES, MAX_EVENT_CHECKS};
use mailcraft_model::{Address, Attendee, CameFrom, Event, FolderKind, Id, Mailbox, Message, Origin, Queued};
use serde_json::json;

use super::tests::yes;
use super::{held_mail, shown_as};
use crate::Session;
use crate::io::OpenProgress;

const FILE: &str = "MAILCRAFT_TEST_LARGE_FILE";
const PEOPLE: usize = 50_000;

fn account() -> (Mailbox, Id) {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let folder = s.mailbox.folder_of_kind(id, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { folder, account: id, subject: "Waiting".into(), ..Default::default() }).unwrap();
    (s.mailbox, id)
}

/// One meeting of very many people, and as many changes of it as a mailbox keeps; each item of the
/// calendar, and as many checks that may be of any of them.
fn many_people() -> Mailbox {
    let (mut mb, account) = account();
    let person = |n: usize| Attendee { address: Address::new("", format!("p{n}@example.net")), ..Default::default() };
    let origin = Origin { account, id: "meeting".into(), ..Default::default() };
    let event = mb.add_event(Event { title: "All".into(), attendees: (0..PEOPLE).map(person).collect(), origin, ..Default::default() }).unwrap();
    let change = EventChange { account, kind: EventChangeKind::Update, event, remote: "meeting".into(), send: true, ..Default::default() };
    mb.event_changes = vec![change; MAX_EVENT_CHANGES];
    for n in 0..20_000 {
        mb.add_event(Event { title: "One".into(), origin: Origin { account, id: format!("e{n}"), ..Default::default() }, ..Default::default() })
            .unwrap();
    }
    mb.event_checks = (0..MAX_EVENT_CHECKS).map(|n| EventCheck { account, moved: format!("e{n}"), ..Default::default() }).collect();
    mb
}

/// More copies than are left to the eye, each of which the owner may have made.
const COPIES: usize = 100_050;

/// Long names named many times, by any number of copies, and more changes than a mailbox keeps.
fn many_names() -> Mailbox {
    let (mut mb, account) = account();
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let long = "name ".repeat(200_000);
    let copy = mb.add_message(Message { folder: inbox, account, subject: long.clone(), ..Default::default() }).unwrap();
    mb.queued = (0..COPIES).map(|n| Queued::CopyMessage { account, id: format!("m{n}"), to: "f".into(), copy, marker: String::new() }).collect();
    let folder = mb.ensure_main_contact_folder(account).unwrap();
    let contact = mb.add_contact(mailcraft_model::Contact { display_name: long, folder, ..Default::default() });
    mb.contact_changes = vec![ContactChange { account, contact, folder, kind: ContactChangeKind::Create, ..Default::default() }; 5_000];
    let event =
        mb.add_event(Event { title: "Kept".into(), origin: Origin { account, id: "e".into(), ..Default::default() }, ..Default::default() }).unwrap();
    let change = EventChange { account, kind: EventChangeKind::Create, event, remote: "e".into(), ..Default::default() };
    mb.event_changes = vec![change; MAX_EVENT_CHANGES + 7_000];
    mb
}

/// What a process with little memory does with the file it is given.
fn opens(path: &Path) {
    let params = json!({"path": path.to_string_lossy()});
    // To word the question an agent's `file.open` is put to the owner with.
    assert!(crate::cmd::file::servers_in(&params).contains("ada@example.org"));
    // As the window starts with it, in the own mailbox's place.
    crate::store::clear_cache();
    let started = crate::store::open_first(path, &OpenProgress::default(), false).unwrap().mailbox;
    assert_eq!((held_mail(&started).len(), started.from_file.why), (1, CameFrom::Elsewhere));
    drop(started);
    // By File > Open.
    crate::store::clear_cache();
    let mut s = Session::empty();
    s.run("file.open", &params).unwrap();
    let names = path.to_string_lossy().contains("names");
    let (held, people, left_out) = (s.mailbox.held_count(), s.mailbox.events.values().map(|e| e.attendees.len()).max(), s.mailbox.from_file.left_out);
    if names {
        assert_eq!((held, left_out), (COPIES + 5_000 + MAX_EVENT_CHANGES, 7_000));
        assert!(s.mailbox.events.values().any(|e| e.title == "Kept") && s.mailbox.messages.len() == 2, "nothing the owner sees is gone");
    } else {
        assert_eq!((held, people, left_out), (MAX_EVENT_CHANGES, Some(PEOPLE), 0));
        assert!(s.mailbox.from_file.events.len() > MAX_EVENT_CHECKS, "what the checks are of is held too");
    }
    // What the owner is shown of it, and the word for it.
    let groups = s.mailbox.held_groups();
    let size: usize = serde_json::to_vec(&groups).unwrap().len();
    assert!(size < 20 << 20, "{size}");
    assert_eq!(groups.iter().map(|(_, changes, more)| changes.len() + more).sum::<usize>(), held);
    assert!(names || (groups[0].1[0].to.len(), groups[0].1[0].more_to) == (50, PEOPLE - 50));
    assert_eq!(shown_as(&s), shown_as(&s));
    // And neither answer multiplies it.
    yes(&mut s, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
    assert_eq!((s.mailbox.held_count(), s.mailbox.event_changes.len(), s.mailbox.queued.len()), (0, 0, 0));
}

#[test]
fn a_file_with_very_many_changes_opens_in_little_memory() {
    if let Some(path) = std::env::var_os(FILE) {
        opens(Path::new(&path));
        return;
    }
    let dir = std::env::temp_dir().join(format!("mailcraft-large-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let files: [(PathBuf, Mailbox); 2] = [(dir.join("people.mailcraft"), many_people()), (dir.join("names.mailcraft"), many_names())];
    for (path, mailbox) in files {
        crate::store::save(&path, &mailbox).unwrap();
        // (The limit is the shell's own word for it; where there is none, memory isn't limited.)
        let limited = "ulimit -v 2000000 2>/dev/null; exec \"$0\" \"$@\"";
        let (program, mut args) = (std::env::current_exe().unwrap(), vec![]);
        if cfg!(target_os = "linux") {
            args.extend(["-c", limited, program.to_str().unwrap()]);
        }
        let begun = std::time::Instant::now();
        let test = "cmd::from_file::large_tests::a_file_with_very_many_changes_opens_in_little_memory";
        let out = std::process::Command::new(if cfg!(target_os = "linux") { "sh".as_ref() } else { program.as_os_str() })
            .args(args)
            .args(["--exact", test, "--test-threads=1", "--nocapture"])
            .env(FILE, &path)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && said.contains("1 passed"), "{}: {:?}\n{said}", path.display(), out.status);
        // (A debug build on a busy computer: what is multiplied takes very much longer.)
        assert!(begun.elapsed().as_secs() < 240, "{}: {:?}", path.display(), begun.elapsed());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Changes that wait for the owner cost nothing before they are let go, and those let go are looked up
/// among the events, not looked for, however many there are.
#[test]
fn many_changes_of_days_and_of_a_large_meeting_are_settled_at_once() {
    use crate::cmd::remote::{events_waiting, settle_changes};
    let quick = |what: &str, s: &mut Session, account: Id| {
        let begun = std::time::Instant::now();
        let dropped = settle_changes(s).len();
        let waiting = events_waiting(s, account).total;
        assert!(begun.elapsed().as_secs() < 10, "{what}: {:?}", begun.elapsed());
        (dropped, waiting, s.mailbox.event_changes.len())
    };
    // (Nobody said to write to the people: each is given up once it is looked at.)
    let mut mb = many_people();
    let account = mb.event_changes[0].account;
    let base = mb.events.values().find(|e| e.title == "All").map(|e| Event { attendees: Vec::new(), ..Event::clone(e) });
    for change in &mut mb.event_changes {
        (change.send, change.base) = (false, base.clone().map(Box::new));
    }
    mb.hold_changes_from_file(false, CameFrom::Elsewhere);
    assert_eq!(quick("held", &mut Session::new(mb), account), (0, 0, MAX_EVENT_CHANGES));

    let (mut mb, account) = self::account();
    for n in 0..250_000 {
        let origin = Origin { account, id: format!("e{n}"), ..Default::default() };
        mb.add_event(Event { title: "One".into(), origin, ..Default::default() }).unwrap();
    }
    let day =
        |n: usize| EventChange { account, kind: EventChangeKind::Delete, series: "e249999".into(), occurrence: 1 + n as i64, ..Default::default() };
    mb.event_changes = (0..MAX_EVENT_CHANGES).map(day).collect();
    assert_eq!(quick("let go", &mut Session::new(mb), account), (0, MAX_EVENT_CHANGES, MAX_EVENT_CHANGES));
}
