// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The numbers a mailbox file gives its items, and says it goes on counting from, decide nothing of what
//! is made here after it was opened: each message written then has a number of its own, above the file's,
//! is there, and goes with Send alone. Opened as the window does it. Synthetic mail only.

use std::path::{Path, PathBuf};

use mailcraft_model::remote::{EventChange, EventChangeKind, EventCheck, MAX_EVENT_CHANGES};
use mailcraft_model::{AccountKind, Contact, Event, FolderKind, Id, JournalEntry, Mailbox, Message, Note, Queued, Rule, Task};
use proptest::prelude::*;
use serde_json::{Value, json};

use super::steps_tests::{everywhere, letter, runs_send};
use super::tests::in_step;
use crate::Session;
use crate::cmd::graph_up;
use crate::store;

/// The largest number a file's items may have.
const MAX: Id = 1 << 53;

/// A folder for a test, with settings of its own where its saves are noted.
struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        // (A name of its own each time: under one used before, a save looks through all of the temporary folder
        // for the folder that had it, and refuses while another test removes one there.)
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mailcraft-ids-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        store::own::TEST_SETTINGS.set(Some(dir.clone()));
        Place(dir)
    }

    /// `file` as somebody else wrote it, opened with File > Open.
    fn opened(&self, file: &Value) -> Session {
        let path = self.0.join("theirs.mailcraft");
        std::fs::write(&path, serde_json::to_vec(file).unwrap()).unwrap();
        store::clear_cache();
        let mut s = Session::empty();
        s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
        s
    }

    fn mine(&self) -> PathBuf {
        self.0.join("mine.mailcraft")
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Saved here, and started with again.
fn restarted(path: &Path, mb: &Mailbox) -> Session {
    store::save(path, mb).unwrap();
    store::clear_cache();
    let mut s = Session::empty();
    s.mailbox = store::open_first(path, &crate::io::OpenProgress::default(), false).unwrap().mailbox;
    s
}

fn another_account(s: &mut Session) -> Id {
    let add = json!({"email": "mine@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    s.run("account.add", &add).unwrap()["id"].as_u64().unwrap()
}

/// Write `subject` and send it, saved as a draft first.
fn sends(s: &mut Session, account: Id, subject: &str) {
    s.run("mail.new", &json!({"account": account, "to": "bo@example.net", "subject": subject, "body": "Hello"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
}

const MINE: [&str; 5] = ["mine 0", "mine 1", "mine 2", "mine 3", "mine 4"];

/// All of [`MINE`] are there, each once under a number of its own that isn't the file's, and nothing else.
fn all_mine_are_there(s: &Session, what: &str) {
    let mut subjects: Vec<&str> = s.mailbox.messages.values().map(|m| m.subject.as_str()).filter(|s| s.starts_with("mine")).collect();
    subjects.sort_unstable();
    assert_eq!(subjects, MINE, "{what}");
    for (id, m) in &s.mailbox.messages {
        assert!(*id == m.id && *id != 0 && *id <= MAX, "{what}: {id} is {}", m.id);
        assert_eq!(s.mailbox.mail_came(m), !m.subject.starts_with("mine"), "{what}: {} ({id})", m.subject);
    }
}

/// Opened with File > Open, written in, started with three times: what is written goes each time, alone.
fn mine_goes(place: &Place, file: &Value, what: &str) {
    let mut s = place.opened(file);
    let count = |mb: &Mailbox| [mb.events.len(), mb.contacts.len(), mb.tasks.len(), mb.notes.len(), mb.journal.len()];
    let before = count(&s.mailbox);
    let account = another_account(&mut s);
    for subject in MINE {
        sends(&mut s, account, subject);
        let mb = &mut s.mailbox;
        mb.add_event(Event::default()).unwrap();
        mb.add_contact(Contact::default());
        mb.add_task(Task::default());
        mb.add_note(Note::default());
        mb.add_journal(JournalEntry::default());
    }
    assert_eq!(count(&s.mailbox), before.map(|n| n + 5), "{what}: every item added is one more");
    let mut lists: Vec<Id> = s.mailbox.folders.iter().map(|f| f.id).chain(s.mailbox.accounts.iter().map(|a| a.id)).collect();
    let n = lists.len();
    lists.sort_unstable();
    lists.dedup();
    assert_eq!(lists.len(), n, "{what}: no folder or account has another's number");
    all_mine_are_there(&s, what);
    assert_eq!(runs_send(&mut s), MINE, "{what}");
    for start in 0..3 {
        s = restarted(&place.mine(), &s.mailbox);
        all_mine_are_there(&s, &format!("{what}, start {start}"));
        assert_eq!(runs_send(&mut s), MINE, "{what}, start {start}");
    }
    // And what is written at a later start.
    s.run("mail.new", &json!({"account": account, "to": "bo@example.net", "subject": "later", "body": "Hello"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    s = restarted(&place.mine(), &s.mailbox);
    assert!(runs_send(&mut s).contains(&"later".to_string()), "{what}");
}

fn json_of(mb: &Mailbox) -> Value {
    serde_json::to_value(mb).unwrap()
}

/// A change that is given up as the file is opened, or as the owner discards what waits, puts the event it
/// deleted back; the number the file says that one had is nobody's.
#[test]
fn an_event_put_back_takes_no_number_from_the_file() {
    for id in [u64::MAX, u64::MAX - 1, MAX + 1, MAX, MAX - 1, 1] {
        let place = Place::new("event");
        let (mut s, account, _) = in_step(AccountKind::Microsoft);
        let change = |n: usize, base: Option<Box<Event>>| EventChange {
            account,
            kind: EventChangeKind::Delete,
            event: 9_000 + n as Id,
            remote: format!("e-{n}"),
            base,
            ..Default::default()
        };
        let origin = |n: usize| mailcraft_model::Origin { account, id: format!("e-{n}"), ..Default::default() };
        for n in 0..=MAX_EVENT_CHANGES {
            let base =
                (n % MAX_EVENT_CHANGES == 0).then(|| Box::new(Event { id, title: format!("event {n}"), origin: origin(n), ..Default::default() }));
            s.mailbox.event_changes.push(change(n, base));
        }
        let file = json_of(&s.mailbox);
        mine_goes(&place, &file, &format!("given up, {id}"));
        let mut s = place.opened(&file);
        assert!(s.mailbox.events.values().any(|e| e.title == format!("event {MAX_EVENT_CHANGES}")), "{id}: put back");
        super::tests::yes(&mut s, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
        assert!(s.mailbox.events.values().any(|e| e.title == "event 0"), "{id}: put back");
        let account = another_account(&mut s);
        for subject in MINE {
            sends(&mut s, account, subject);
        }
        all_mine_are_there(&s, &format!("discarded, {id}"));
    }
}

/// A deletion its server refuses puts the message back, under a number given here when the file's isn't one.
#[test]
fn a_message_put_back_takes_no_number_from_the_file() {
    for id in [u64::MAX, MAX + 1, MAX, MAX - 1, 1] {
        let place = Place::new("message");
        let (mut s, account, _) = in_step(AccountKind::Microsoft);
        let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let kept = Some(Box::new(Message { id, ..letter("theirs", folder, account, &json!({})) }));
        s.mailbox.queued.push(Queued::DeleteMessage { account, id: "gone".into(), kept });
        let mut s = place.opened(&json_of(&s.mailbox));
        let Some(Queued::DeleteMessage { kept, .. }) = s.mailbox.queued.pop() else { panic!("{id}: it waits") };
        graph_up::put_back(&mut s.mailbox, account, "gone", kept, None);
        assert!(s.mailbox.messages.values().any(|m| m.subject == "theirs"), "{id}");
        let account = another_account(&mut s);
        for subject in MINE {
            sends(&mut s, account, subject);
        }
        all_mine_are_there(&s, &format!("{id}"));
        assert_eq!(runs_send(&mut s), MINE, "{id}");
    }
}

/// Discarded, a contact that was changed or deleted is as it was, under its own number or a new one, and no
/// other is changed or left out.
#[test]
fn a_contact_put_back_takes_no_number_from_the_file() {
    use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactField};
    for other in [false, true] {
        for id in [u64::MAX, MAX + 1, MAX, 0, 1] {
            let place = Place::new("contact");
            let (mut s, account, _) = in_step(AccountKind::Microsoft);
            let mb = &mut s.mailbox;
            let folder = mb.ensure_main_contact_folder(account).unwrap();
            let named = |first: &str| Contact {
                first: first.into(),
                folder,
                origin: mailcraft_model::Origin { account, id: first.into(), ..Default::default() },
                ..Default::default()
            };
            let bystander = mb.add_contact(named("Cy"));
            let id = if other { bystander } else { id };
            let changed = mb.add_contact(named("Bob"));
            let base = |first: &str| Some(Box::new(Contact { id, ..named(first) }));
            let change = |kind, contact, remote: &str, base| ContactChange {
                account,
                kind,
                contact,
                folder,
                remote: remote.into(),
                fields: [ContactField::First].into(),
                base,
                ..Default::default()
            };
            mb.contact_changes.push(change(ContactChangeKind::Change, changed, "Bob", base("Bo")));
            mb.contact_changes.push(change(ContactChangeKind::Delete, 9_000, "Di", base("Di")));
            let mut s = place.opened(&json_of(&s.mailbox));
            assert_eq!(s.mailbox.contact_changes.len(), 2, "{id}: both wait");
            super::tests::yes(&mut s, "sync.sendHeldChanges", json!({"discard": true})).unwrap();
            let mut names: Vec<&str> = s.mailbox.contacts.values().map(|c| c.first.as_str()).collect();
            names.sort_unstable();
            assert_eq!(names, ["Bo", "Cy", "Di"], "{id}");
            assert!(s.mailbox.contacts.iter().all(|(key, c)| *key == c.id && *key != 0 && *key <= MAX), "{id}");
        }
    }
}

/// Where the file says its counter is, and the highest number one of its items has, near the last one.
#[test]
fn mail_written_after_a_file_was_opened_goes_wherever_the_file_counted() {
    let near = [MAX - (1 << 24) - 1, MAX - (1 << 24), MAX - (1 << 24) + 2, MAX - 1, MAX, MAX + 1, u64::MAX, 0, 1, 1 << 40];
    for next in near {
        for top in [None, Some(MAX - (1 << 24)), Some(MAX - 1), Some(MAX), Some(u64::MAX)] {
            let place = Place::new("counter");
            let (mut s, account, _) = in_step(AccountKind::Imap);
            let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
            s.mailbox.add_message(letter("theirs", folder, account, &json!({}))).unwrap();
            if let Some(id) = top {
                let m = Message { id, ..letter("theirs too", folder, account, &json!({})) };
                s.mailbox.messages.insert(id, std::sync::Arc::new(m));
            }
            let mut file = json_of(&s.mailbox);
            file["nextId"] = json!(next);
            // (It goes on after the file's highest item, and not where the file says; one over the last
            // number is first given one itself.)
            let goes_on = place.opened(&file).mailbox.last_id_handed_out();
            let far = [Some(MAX - (1 << 24)), Some(u64::MAX)].contains(&top);
            assert!(far || goes_on < 1000, "nextId {next}, highest {top:?}: goes on from {goes_on}");
            mine_goes(&place, &file, &format!("nextId {next}, highest {top:?}"));
        }
    }
}

/// The fields of a mailbox file that hold an id, or a map's keys that do.
const ID_FIELDS: [&str; 30] = [
    "id",
    "account",
    "folder",
    "parent",
    "message",
    "event",
    "contact",
    "calendar",
    "task",
    "rule",
    "nextId",
    "afterId",
    "from",
    "to",
    "copy",
    "copyAccount",
    "movedFrom",
    "moveTo",
    "copyTo",
    "defaultAccountId",
    "sharedOf",
    "archiveOf",
    "snoozedFolder",
    "contactPlace",
    "taskPlace",
    "sentKeptBy",
    "sentMovedFrom",
    "originalPlaced",
    "ownListsBegan",
    "before",
];
const ID_MAPS: [&str; 6] = ["messages", "contacts", "events", "tasks", "notes", "journal"];

/// Every number in `v` that is an id is one of `picks`, where that isn't `None`.
fn scatter(v: &mut Value, field: &str, picks: &mut impl Iterator<Item = Option<Id>>) {
    match v {
        Value::Object(fields) => {
            if ID_MAPS.contains(&field) {
                for (key, value) in std::mem::take(fields) {
                    let key = if key.parse::<Id>().is_ok() { picks.next().flatten().map_or(key, |id| id.to_string()) } else { key };
                    fields.insert(key, value);
                }
            }
            fields.iter_mut().for_each(|(key, value)| scatter(value, key, picks));
        }
        Value::Array(list) => list.iter_mut().for_each(|value| scatter(value, field, picks)),
        Value::Number(n) if n.is_u64() && ID_FIELDS.contains(&field) => {
            if let Some(id) = picks.next().flatten() {
                *v = json!(id);
            }
        }
        _ => {}
    }
}

/// A mailbox with something of every kind in it, and something of every kind waiting.
fn full(kind: AccountKind) -> Mailbox {
    let (mut s, account, _) = everywhere(kind, &json!({}));
    let mb = &mut s.mailbox;
    let event = mb.add_event(Event { title: "event".into(), ..Default::default() }).unwrap();
    let contact = mb.add_contact(Contact { first: "Bo".into(), ..Default::default() });
    let message = mb.messages.keys().next().copied();
    mb.add_task(Task { title: "task".into(), message, ..Default::default() });
    mb.add_note(Note { text: "note".into(), ..Default::default() });
    mb.add_journal(JournalEntry::default());
    let id = mb.alloc_id();
    mb.rules.push(Rule { id, name: "rule".into(), ..Default::default() });
    for (kind, event) in [(EventChangeKind::Update, event), (EventChangeKind::Delete, 9_000)] {
        let base = Some(Box::new(Event { id: event, title: "event before".into(), ..Default::default() }));
        mb.event_changes.push(EventChange { account, kind, event, remote: format!("e-{event}"), base, ..Default::default() });
    }
    mb.event_checks.push(EventCheck { account, event: 9_000, moved: "e".into(), ..Default::default() });
    let base = Some(Box::new(Contact { id: contact, first: "Bob".into(), ..Default::default() }));
    mb.contact_changes.push(mailcraft_model::contact_sync::ContactChange { account, contact, base, remote: "c".into(), ..Default::default() });
    s.mailbox
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// Whatever number stands anywhere in a file, what is written after it was opened is there, goes once,
    /// and takes nothing of the file's with it.
    #[test]
    fn no_number_of_a_file_takes_a_message_written_here(
        picks in prop::collection::vec(
            prop_oneof![
                4 => Just(None),
                1 => (0..90u64).prop_map(Some),
                1 => any::<u64>().prop_map(Some),
                2 => prop::sample::select(vec![MAX - (1 << 24), MAX - (1 << 24) + 3, MAX - 2, MAX - 1, MAX, MAX + 1, u64::MAX - 1, u64::MAX]).prop_map(Some),
            ],
            37..150,
        ),
        which in 0..3usize,
    ) {
        let kind = [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange][which];
        let mut file = json_of(&full(kind));
        scatter(&mut file, "", &mut picks.iter().copied().cycle());
        let place = Place::new("any");
        mine_goes(&place, &file, &format!("{kind:?}"));
    }
}

/// What a run finds in the Outbox that nobody let go is held, and the run says so.
#[test]
fn a_run_says_what_it_holds() {
    let place = Place::new("said");
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
    s.mailbox.add_message(letter("Theirs", drafts, account, &json!({}))).unwrap();
    let mut s = place.opened(&json_of(&s.mailbox));
    let id = s.mailbox.messages.values().find(|m| m.subject == "Theirs").unwrap().id;
    let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    s.mailbox.message_mut(id).unwrap().folder = outbox;
    let said = s.send_hold_unanswered(account).unwrap();
    assert!(said.contains("'Theirs' came with a mailbox opened from a file") && said.contains("held in the Outbox"), "{said}");
    assert!(s.mailbox.message(id).unwrap().on_hold());
    assert_eq!(s.send_hold_unanswered(account), None, "said once");
}

/// An agent that may send everything, and a script, are not the owner: a message that came with a file is
/// asked about by itself, written again from Drafts or sent again from Sent Items, saved in between or
/// not. The owner's own Send goes, and is asked nothing.
#[test]
fn only_the_owner_sends_what_came_with_a_file_from_any_folder() {
    use crate::agent::{Class, Verdict, check};
    for (from, open) in [(FolderKind::Drafts, "mail.editDraft"), (FolderKind::Sent, "mail.resend")] {
        for saves in [false, true] {
            let place = Place::new("agent");
            let (mut s, account, _) = in_step(AccountKind::Imap);
            let folder = s.mailbox.folder_of_kind(account, from).unwrap();
            s.mailbox.add_message(letter("Theirs", folder, account, &json!({"draft": from == FolderKind::Drafts}))).unwrap();
            let mut s = place.opened(&json_of(&s.mailbox));
            let id = s.mailbox.messages.values().find(|m| m.subject == "Theirs").unwrap().id;
            let what = format!("{open}, saves {saves}");
            s.agent = Some(Class::ALL.to_vec());
            s.run(open, &json!({"id": id})).unwrap();
            if saves {
                s.run("compose.set", &json!({"body": "Longer"})).unwrap();
                s.run("compose.saveDraft", &json!({})).unwrap();
                let saved = s.compose.as_ref().unwrap().draft.unwrap();
                assert!(s.mailbox.came_unasked(s.mailbox.message(saved).unwrap()), "{what}: still a message of the file");
                s.run("compose.close", &json!({})).unwrap();
                s.run("mail.editDraft", &json!({"id": saved})).unwrap();
            }
            s.agent = None;
            let verdict = check(&s, "compose.send", &json!({}), &Class::ALL);
            assert!(matches!(&verdict, Verdict::Ask(_, said) if said.contains("came with the file")), "{what}: {verdict:?}");
            for who in ["an agent", "a script"] {
                (s.agent, s.by_owner) = ((who == "an agent").then(|| Class::ALL.to_vec()), Some(false));
                assert!(s.run("compose.send", &json!({})).is_err(), "{what}: {who}");
            }
            (s.agent, s.by_owner) = (None, None);
            assert_eq!(runs_send(&mut s), Vec::<String>::new(), "{what}");
            assert!(!super::lets_go(&s, "compose.send", &json!({})), "{what}: the owner is asked nothing more");
            s.run("compose.send", &json!({})).unwrap();
            assert_eq!(runs_send(&mut s), ["Theirs"], "{what}: the owner's own");
            // What the agent writes itself goes as it was allowed to.
            s.agent = Some(Class::ALL.to_vec());
            s.run("mail.new", &json!({"account": account, "to": "bo@example.net", "subject": "New", "body": "Hello"})).unwrap();
            s.run("compose.send", &json!({})).unwrap();
            s.agent = None;
            assert_eq!(runs_send(&mut s), ["New", "Theirs"], "{what}");
        }
    }
}

/// A copy of a file's draft, saved again, is one still: put into an Outbox by hand, it waits.
#[test]
fn a_saved_copy_of_a_files_draft_is_still_the_files() {
    for kind in [AccountKind::Imap, AccountKind::Microsoft, AccountKind::Exchange, AccountKind::Jmap] {
        let place = Place::new("copy");
        let (mut s, account, _) = in_step(kind);
        let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
        s.mailbox.add_message(letter("Theirs", drafts, account, &json!({"draft": true}))).unwrap();
        let mut s = place.opened(&json_of(&s.mailbox));
        let id = s.mailbox.messages.values().find(|m| m.subject == "Theirs").unwrap().id;
        let copy = s.mailbox.copy_message(id, drafts).unwrap();
        s.run("mail.editDraft", &json!({"id": copy})).unwrap();
        s.run("compose.set", &json!({"body": "Longer"})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
        let saved = s.compose.as_ref().unwrap().draft.unwrap();
        assert!(s.mailbox.came_unasked(s.mailbox.message(saved).unwrap()), "{kind:?}");
        assert!(!s.mailbox.message(saved).unwrap().on_hold(), "{kind:?}: in Drafts it waits for nothing");
        s.run("compose.close", &json!({})).unwrap();
        let outbox = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
        let _ = s.run("mail.move", &json!({"id": saved, "folder": outbox}));
        s.mailbox.message_mut(saved).unwrap().folder = outbox;
        assert_eq!(runs_send(&mut s), Vec::<String>::new(), "{kind:?}");
    }
}

/// A yes the owner took back, by Undo, Cancel Send or Undo Send, is none any more: what would put the
/// message in the line to be sent again is asked about when it isn't the owner who does it, a redo and an
/// undo too. The owner's own Redo and Send go as ever.
#[test]
fn a_yes_the_owner_took_back_counts_no_more() {
    use crate::agent::{Class, Verdict, check};
    // How the owner takes it back, and what somebody else does then.
    let ways = [
        ("compose.send", "edit.undo", "edit.redo"),
        ("compose.sendLater", "mail.cancelSend", "edit.undo"),
        ("compose.sendLater", "mail.cancelSend", "compose.send"),
        ("a wait", "compose.undoSend", "compose.send"),
    ];
    for (send, back, again) in ways {
        let place = Place::new("back");
        let (mut s, account, _) = in_step(AccountKind::Imap);
        let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
        s.mailbox.add_message(letter("Theirs", drafts, account, &json!({"draft": true}))).unwrap();
        let mut s = place.opened(&json_of(&s.mailbox));
        let what = format!("{send}, {back}, {again}");
        let theirs = |s: &Session| s.mailbox.messages.values().find(|m| m.subject == "Theirs").unwrap().id;
        s.run("mail.editDraft", &json!({"id": theirs(&s)})).unwrap();
        match send {
            "a wait" => {
                s.prefs.undo_send_secs = 10;
                s.run("compose.send", &json!({})).unwrap();
            }
            "compose.sendLater" => _ = s.run(send, &json!({"at": s.now() + 3600})).unwrap(),
            _ => _ = s.run(send, &json!({})).unwrap(),
        }
        let params = if back == "mail.cancelSend" { json!({"id": theirs(&s)}) } else { json!({}) };
        s.run(back, &params).unwrap();
        s.prefs.undo_send_secs = 0;
        assert!(s.mailbox.came_unasked(s.mailbox.message(theirs(&s)).unwrap()), "{what}: a message of the file again");
        if again == "compose.send" && s.compose.is_none() {
            s.run("mail.editDraft", &json!({"id": theirs(&s)})).unwrap();
        }
        let verdict = check(&s, again, &json!({}), &Class::ALL);
        assert!(matches!(&verdict, Verdict::Ask(Class::Send, said) if said.contains("came with the file")), "{what}: {verdict:?}");
        for agent in [true, false] {
            (s.agent, s.by_owner) = (agent.then(|| Class::ALL.to_vec()), Some(false));
            assert!(s.run(again, &json!({})).is_err(), "{what}: agent {agent}");
        }
        (s.agent, s.by_owner) = (None, None);
        assert_eq!(runs_send(&mut s), Vec::<String>::new(), "{what}");
        s.run(again, &json!({})).unwrap();
        let id = theirs(&s);
        s.mailbox.message_mut(id).unwrap().send_at = None;
        assert_eq!(runs_send(&mut s), ["Theirs"], "{what}: the owner's own");
    }
}

/// An undo or a redo that puts a message in the line to be sent is a send: an agent needs that right for
/// it, and the question says what goes to whom. Any other is as it was, and the owner's own always is.
#[test]
fn an_undo_that_sends_is_a_send() {
    use crate::agent::{Class, Verdict, check};
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let asks = |s: &Session, id: &str, what: &str| {
        for allow in [vec![], vec![Class::Delete], Class::ALL.into_iter().filter(|c| *c != Class::Send).collect()] {
            let verdict = check(s, id, &json!({}), &allow);
            let said = |said: &str| said.contains("sends “Mine” to bo@example.net") && !said.contains("came with");
            assert!(matches!(&verdict, Verdict::Ask(Class::Send, text) if said(text)), "{what}, {allow:?}: {verdict:?}");
        }
        assert_eq!(check(s, id, &json!({}), &[Class::Send, Class::Delete]), Verdict::Run, "{what}");
    };
    sends(&mut s, account, "Mine");
    s.run("edit.undo", &json!({})).unwrap();
    asks(&s, "edit.redo", "a Send redone");
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(runs_send(&mut s), ["Mine"]);
    let id = s.mailbox.messages.values().find(|m| m.subject == "Mine").unwrap().id;
    s.run("mail.cancelSend", &json!({"id": id})).unwrap();
    asks(&s, "edit.undo", "a Cancel Send undone");
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(runs_send(&mut s), ["Mine"]);
    // Nothing goes by this one that didn't before.
    s.run("mail.flag", &json!({"id": id})).unwrap();
    assert!(s.undo_sends_mail(false).is_empty());
    assert_eq!(check(&s, "edit.undo", &json!({}), &[]), Verdict::Run);
}

/// A step that puts messages back in the line to be sent is asked about by every one of them, and by
/// everyone each goes to, whom a Bcc reaches told apart; more than can be read is refused.
#[test]
fn an_undo_that_sends_names_every_message_and_everyone_it_goes_to() {
    use crate::agent::{Class, Verdict, check};
    let (mut s, account, _) = in_step(AccountKind::Imap);
    let out = |s: &mut Session, lines: &[(&str, String)]| {
        for (subject, to) in lines {
            s.run("mail.new", &json!({"account": account, "to": to, "subject": subject, "body": "Hello"})).unwrap();
            if *subject == "Four" {
                s.run("compose.set", &json!({"bcc": "hidden@example.net"})).unwrap();
            }
            s.run("compose.send", &json!({})).unwrap();
        }
        let ids: Vec<Id> = s.mailbox.messages.values().filter(|m| lines.iter().any(|(l, _)| m.subject == *l)).map(|m| m.id).collect();
        assert_eq!(ids.len(), lines.len());
        let drafts = s.mailbox.folder_of_kind(account, FolderKind::Drafts).unwrap();
        s.run("mail.move", &json!({"ids": ids, "folder": drafts})).unwrap();
    };
    let many: Vec<String> = (1..=13).map(|n| format!("p{n}@example.net")).collect();
    let bo = || "bo@example.net".to_string();
    out(&mut s, &[("One", bo()), ("Two", bo()), ("Three", many.join(", ")), ("Four", bo())]);
    assert_eq!(s.undo_sends_mail(false).len(), 4);
    let verdict = check(&s, "edit.undo", &json!({}), &[]);
    let Verdict::Ask(Class::Send, asked) = &verdict else { panic!("{verdict:?}") };
    for said in
        ["“One”", "“Two”", "“Three”", "“Four”, To: bo@example.net, Bcc: hidden@example.net"].into_iter().chain(many.iter().map(String::as_str))
    {
        assert!(asked.contains(said), "{said}: {asked}");
    }
    assert!(!asked.contains(" more"), "{asked}");

    let far: Vec<String> = (1..=60).map(|n| format!("somebody.{n}@example.net")).collect();
    out(&mut s, &[("Five", far.join(", "))]);
    for allow in [vec![], vec![Class::Delete]] {
        let verdict = check(&s, "edit.undo", &json!({}), &allow);
        assert!(matches!(verdict, Verdict::Refuse(_)), "{verdict:?}");
    }
}

/// Whose a Public key is, and that a server took a message from here, only this installation's own mailbox
/// says: a file somebody else wrote keeps its keys and brings none of that word.
#[test]
fn a_file_from_elsewhere_brings_no_trust_in_keys_and_the_own_mailbox_keeps_it() {
    use mailcraft_model::digital_signature::SignatureFormat;
    use mailcraft_model::public_keys::{KeySource, PublicKey};
    let place = Place::new("key-trust");
    let mut mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let sources = [KeySource::Imported, KeySource::Own, KeySource::Chosen, KeySource::Collected, KeySource::Earlier, KeySource::Unconfirmed];
    for (n, source) in sources.into_iter().enumerate() {
        let (address, fingerprint) = (format!("p{n}@example.net"), format!("{n}").repeat(40));
        let key = PublicKey {
            format: SignatureFormat::OpenPgp,
            data: std::sync::Arc::new(vec![0x99, 1, 2]),
            fingerprint: fingerprint.clone(),
            not_after: 0,
            seen: 1,
            verified: false,
            source,
        };
        assert!(mb.public_keys.add(&address, key));
        assert!(mb.public_keys.set_verified(&address, &fingerprint, true));
    }
    let account = mb.accounts[0].id;
    let folder = mb.folder_of_kind(account, FolderKind::Sent).unwrap();
    mb.add_message(Message { account, folder, subject: "Sent".into(), went_from_here: true, ..Default::default() }).unwrap();
    let word = |s: &Session| -> Vec<(KeySource, bool)> {
        (0..sources.len()).map(|n| s.mailbox.public_keys.of(&format!("p{n}@example.net"))[0].clone()).map(|k| (k.source, k.verified)).collect()
    };
    let went = |s: &Session| s.mailbox.messages.values().any(|m| m.went_from_here);
    let (all, whose) = (sources.map(|k| (k, true)).to_vec(), |k: KeySource| if k.is_owners_word() { KeySource::Unconfirmed } else { k });

    // The own one, started with and opened by hand, keeps every word, and so does an earlier copy of it.
    let path = place.mine();
    let own = restarted(&path, &mb);
    assert_eq!((word(&own), went(&own)), (all.clone(), true));
    let copy = place.0.join("copy.mailcraft");
    std::fs::copy(&path, &copy).unwrap();
    for own in [&path, &copy] {
        let mut s = Session::empty();
        s.run("file.open", &json!({"path": own.to_string_lossy()})).unwrap();
        assert_eq!((word(&s), went(&s)), (all.clone(), true), "{own:?}");
    }
    // Written by somebody else, it brings the keys alone; kept here from then on, they stay so.
    let theirs = place.opened(&serde_json::to_value(&mb).unwrap());
    let none: Vec<_> = sources.into_iter().map(|k| (whose(k), false)).collect();
    assert_eq!((word(&theirs), went(&theirs)), (none.clone(), false));
    let kept = place.0.join("kept.mailcraft");
    let mut s = restarted(&kept, &theirs.mailbox);
    assert_eq!(word(&s), none);
    // And what the owner says here counts, and is kept.
    assert!(s.mailbox.public_keys.set_verified("p0@example.net", &"0".repeat(40), true));
    assert!(word(&restarted(&kept, &s.mailbox))[0].1);
}
