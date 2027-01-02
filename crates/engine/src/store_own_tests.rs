// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Whose word a mailbox file is when it is opened: this installation's when it wrote the file last,
//! wherever it lies and however it is opened; somebody else's in every other case, and then what
//! waits in it is held. Synthetic mail only.

use std::fs;

use mailcraft_model::{AccountKind, CameFrom, FolderKind, Message};
use serde_json::json;

use super::*;
use crate::Session;
use crate::cmd::from_file::{CAME_WITH_FILE, WAITED, held_mail};

/// A computer: its settings folder, where this thread's saves are noted until another takes over.
struct Computer(PathBuf);

impl Computer {
    fn new(tmp: &Temp, name: &str) -> Computer {
        let dir = tmp.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        Computer(dir)
    }

    fn here(&self) {
        own::TEST_SETTINGS.set(Some(self.0.clone()));
    }
}

/// A mailbox with a message in the Outbox, a deletion for its server and a Blocked Sender.
fn waiting() -> Mailbox {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "ada@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.mailbox.account(account).unwrap().kind, AccountKind::Microsoft);
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Outbox).unwrap();
    s.mailbox.add_message(Message { folder, account, subject: "Mine".into(), ..Default::default() }).unwrap();
    s.mailbox.queued.push(mailcraft_model::Queued::DeleteMessage { account, id: "m-1".into(), kept: None });
    block(&mut s.mailbox, "bo@example.org");
    s.mailbox
}

fn block(mb: &mut Mailbox, who: &str) {
    let account = mb.accounts.iter().find(|a| a.email == "ada@example.org").unwrap().id;
    mb.junk_lists_mut(account).blocked.push(who.into());
}

/// Opened as the window's File > Open does.
fn opened(path: &Path) -> Mailbox {
    clear_cache();
    let mut s = Session::empty();
    s.run("file.open", &json!({"path": path.to_string_lossy()})).unwrap();
    s.mailbox
}

/// Opened as the window does at its start.
fn started(path: &Path) -> Mailbox {
    clear_cache();
    open_first(path, &OpenProgress::default(), false).unwrap().mailbox
}

/// What is held of it: messages, changes, and whether what sorts mail is off.
fn held(mb: &Mailbox) -> (usize, usize, bool) {
    (held_mail(mb).len(), mb.held_from_file().len(), mb.from_file.rules_off)
}

const NOTHING: (usize, usize, bool) = (0, 0, false);
const ALL: (usize, usize, bool) = (1, 1, true);

fn why(mb: &Mailbox) -> CameFrom {
    mb.from_file.why
}

/// As last saved, in its place, a mailbox is never held, whichever way it is opened. Anything before that
/// is an earlier state of it: what waited then may have been sent since, so it waits for the owner's word,
/// and what sorts the mail goes on.
#[test]
fn a_mailbox_as_last_saved_is_never_held_and_an_earlier_state_of_it_waits() {
    let tmp = Temp::new("own-word");
    let (path, computer) = (tmp.file(), Computer::new(&tmp, "here"));
    computer.here();
    let mut mb = waiting();
    save(&path, &mb).unwrap();
    let mut before = fs::read(&path).unwrap();
    let mut older = before.clone();
    for n in 0..3 {
        assert_eq!((held(&opened(&path)), held(&started(&path))), (NOTHING, NOTHING));
        assert!(opened(&path).from_file.is_empty());
        // Saved again, a change at a time (the command line, the window: one installation).
        mb.queued.push(mailcraft_model::Queued::DeleteMessage { account: mb.accounts[0].id, id: format!("m-{n}"), kept: None });
        save(&path, &mb).unwrap();
        // A cloud folder gives back the save before the last, and then the last one again.
        let now = fs::read(&path).unwrap();
        fs::write(&path, &before).unwrap();
        let back = opened(&path);
        assert_eq!((held(&back), why(&back)), ((1, n + 1, false), CameFrom::Earlier));
        assert_eq!(held_mail(&back).into_iter().map(|id| back.message(id).unwrap().held.as_str()).collect::<Vec<_>>(), [WAITED]);
        fs::write(&path, &now).unwrap();
        older = std::mem::replace(&mut before, now);
    }
    // A copy elsewhere, of the last save too: its queue would go from both.
    let backup = tmp.0.join("backup.mailcraft");
    fs::copy(&path, &backup).unwrap();
    let copy = opened(&backup);
    assert_eq!((held(&copy), why(&copy), held(&opened(&path))), ((1, 4, false), CameFrom::Earlier, NOTHING));
    // Started with in its place, it is asked about once, and is this installation's from there on.
    fs::write(&path, &older).unwrap();
    assert_eq!(why(&started(&path)), CameFrom::Earlier);
    assert_eq!((held(&started(&path)).0, why(&opened(&path))), (1, CameFrom::Earlier));
}

/// A save that fails after it was noted leaves the file as it was: that, and only that, is the last one
/// known to be written, however many fail, until one is there.
#[test]
fn a_save_that_fails_leaves_the_one_before_known() {
    let tmp = Temp::new("failed-saves");
    let path = tmp.file();
    Computer::new(&tmp, "here").here();
    let mut mb = waiting();
    save(&path, &mb).unwrap();
    let first = fs::read(&path).unwrap();
    for n in 0..20 {
        block(&mut mb, &format!("{n}@example.org"));
        own::note(&path, &trail(n), Some(&mb));
    }
    assert_eq!(held(&opened(&path)), NOTHING, "nothing else was written");
    // (Found there, it is the one that is.)
    for n in 0..3 {
        own::note(&path, &trail(n), Some(&mb));
    }
    save(&path, &mb).unwrap();
    assert_eq!(held(&opened(&path)), NOTHING);
    fs::write(&path, &first).unwrap();
    let back = opened(&path);
    assert_eq!(((held(&back).0, held(&back).1), why(&back)), ((1, 1), CameFrom::Earlier));
}

/// Another process that reads the file while it is being written finds the save before, and notes that;
/// the save that ends after is the newest all the same.
#[test]
fn a_save_another_process_read_the_file_during_is_the_last_one() {
    let tmp = Temp::new("read-during");
    let path = tmp.file();
    Computer::new(&tmp, "here").here();
    let mb = waiting();
    own::note(&path, &trail(1), Some(&mb));
    own::written(&path, &trail(1));
    own::note(&path, &trail(2), Some(&mb));
    assert_eq!(own::word(&path, &trail(1)), own::Word::Own, "not written yet");
    own::written(&path, &trail(2));
    assert_eq!(own::word(&path, &trail(2)), own::Word::Own);
    assert!(matches!(own::word(&path, &trail(1)), own::Word::Earlier(_)));
}

/// What was left out of a file as it was opened is said also when it is held once more before the owner
/// looked, with what is left out then.
#[test]
fn what_was_left_out_is_still_said_after_another_opening() {
    use mailcraft_model::remote::{EventCheck, MAX_EVENT_CHECKS};
    let tmp = Temp::new("left-out");
    let (path, copy) = (tmp.file(), tmp.0.join("copy.mailcraft"));
    let mut mb = waiting();
    let account = mb.accounts[0].id;
    mb.event_checks = (0..MAX_EVENT_CHECKS + 3).map(|n| EventCheck { account, moved: format!("e{n}"), ..Default::default() }).collect();
    save(&path, &mb).unwrap();
    Computer::new(&tmp, "here").here();
    let mb = started(&path);
    assert_eq!(mb.from_file.left_out, 3);
    fs::copy(&path, &copy).unwrap();
    assert_eq!((why(&opened(&copy)), opened(&copy).from_file.left_out), (CameFrom::Earlier, 3));
}

fn trail(n: u32) -> index::Trail {
    let mut trail = index::Trail::new();
    trail.took(&[n as u8; 16]);
    trail
}

/// Two mailboxes of one computer: each is known where it was saved, and one put in the other's place is
/// a copy, whose queue the other may have sent.
#[test]
fn one_mailbox_in_anothers_place_is_a_copy() {
    let tmp = Temp::new("two-mailboxes");
    let (one, two) = (tmp.0.join("one.mailcraft"), tmp.0.join("two.mailcraft"));
    Computer::new(&tmp, "here").here();
    save(&one, &waiting()).unwrap();
    save(&two, &Mailbox::with_local_account("", "")).unwrap();
    assert_eq!((held(&opened(&one)), held(&opened(&two))), (NOTHING, NOTHING));
    fs::copy(&one, &two).unwrap();
    let copy = opened(&two);
    assert_eq!((held(&copy), why(&copy)), ((1, 1, false), CameFrom::Earlier));
}

#[test]
fn a_file_anything_else_wrote_is_held_also_in_the_own_mailboxs_place() {
    let tmp = Temp::new("others-word");
    let path = tmp.file();
    let (here, there) = (Computer::new(&tmp, "here"), Computer::new(&tmp, "there"));
    here.here();
    save(&path, &Mailbox::with_local_account("", "")).unwrap();
    // Another computer writes it: a change to what was saved here, and the whole of another.
    there.here();
    save(&path, &waiting()).unwrap();
    here.here();
    assert_eq!(held(&opened(&path)), ALL);
    let mut mb = started(&path);
    assert_eq!((held(&mb), mb.messages.values().next().unwrap().held.as_str()), (ALL, CAME_WITH_FILE));
    // Started with, it is this installation's from there on, and what is held stays so until the
    // owner says: nothing more is held, and nothing let go.
    assert_eq!((held(&started(&path)), held(&opened(&path))), (ALL, ALL));
    let mut s = Session::new(mb.clone());
    crate::cmd::from_file::tests::yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
    // (Its rules are a word of their own.)
    assert_eq!(held(&s.mailbox), (0, 0, true));
    crate::cmd::from_file::tests::yes(&mut s, "sync.useFileRules", json!({})).unwrap();
    mb = s.mailbox;
    assert_eq!((held(&mb), mb.queued.len(), mb.from_file.is_empty()), (NOTHING, 1, true));
    save(&path, &mb).unwrap();
    assert_eq!(held(&started(&path)), NOTHING, "asked once");
    // With nothing noted at all (a first start with a mailbox from another computer), and in the
    // form made to be carried.
    Computer::new(&tmp, "new").here();
    assert_eq!(held(&opened(&path)), ALL);
    here.here();
    let single = tmp.0.join("single.mailcraft");
    save_single(&single, &mb).unwrap();
    assert_eq!(held(&opened(&single)), ALL);
}

/// The installation's own mailbox from before there were notes: what sorts its mail goes on, and what
/// waits is asked about once. Who has nothing waiting is asked nothing, and known from then on.
#[test]
fn the_mailbox_of_a_version_before_is_asked_about_once_and_known_after() {
    let tmp = Temp::new("before-notes");
    let path = tmp.file();
    save(&path, &waiting()).unwrap();
    Computer::new(&tmp, "here").here();
    assert!(own::first_start() && !own::first_start(), "said once");
    clear_cache();
    let mb = open_first(&path, &OpenProgress::default(), true).unwrap().mailbox;
    assert_eq!((held(&mb), why(&mb)), ((1, 1, false), CameFrom::Update));
    assert_eq!(held(&started(&path)), (1, 1, false), "kept until the owner says");
    let mut s = Session::new(mb);
    crate::cmd::from_file::tests::yes(&mut s, "sync.sendHeldChanges", json!({"all": true})).unwrap();
    assert!(s.mailbox.from_file.is_empty());
    save(&path, &s.mailbox).unwrap();
    assert_eq!((held(&started(&path)), held(&opened(&path))), (NOTHING, NOTHING), "asked once");

    // A snooze that waits for its time isn't something that waited to be sent.
    let (quiet, other) = (tmp.0.join("quiet.mailcraft"), Computer::new(&tmp, "other"));
    let mut mb = waiting();
    mb.queued.clear();
    for m in mb.messages.values_mut() {
        let m = std::sync::Arc::make_mut(m);
        m.folder = mb.folders.iter().find(|f| f.account == m.account && f.kind == FolderKind::Inbox).unwrap().id;
        m.follow_up = Some(mailcraft_model::FollowUp { if_no_reply: true, ..Default::default() });
    }
    save(&quiet, &mb).unwrap();
    other.here();
    clear_cache();
    let mb = open_first(&quiet, &OpenProgress::default(), true).unwrap().mailbox;
    assert!(mb.from_file.is_empty() && mb.sorts_mail() && mb.messages.values().all(|m| m.follow_up.is_some()));
    assert!(opened(&quiet).from_file.is_empty());
}

/// What sorts mail stays on when it is as it was last saved here, though another computer wrote the
/// file since; what is new in it is held.
#[test]
fn rules_known_here_stay_on_in_a_mailbox_used_on_two_computers() {
    let tmp = Temp::new("two-computers");
    let path = tmp.file();
    let (here, there) = (Computer::new(&tmp, "here"), Computer::new(&tmp, "there"));
    here.here();
    let mut mb = waiting();
    save(&path, &mb).unwrap();
    there.here();
    mb.queued.push(mailcraft_model::Queued::DeleteMessage { account: mb.accounts[0].id, id: "m-2".into(), kept: None });
    save(&path, &mb).unwrap();
    here.here();
    assert!(!held(&opened(&path)).2);
    there.here();
    block(&mut mb, "new@example.org");
    save(&path, &mb).unwrap();
    here.here();
    assert!(held(&opened(&path)).2);
}

/// So do the owner's answers about an account's servers: asked about here once, not at each turn of
/// the other computer; and asked again when the file brings others, or the same for another server.
#[test]
fn answers_known_here_stay_in_a_mailbox_used_on_two_computers() {
    let tmp = Temp::new("two-computers-answers");
    let path = tmp.file();
    let (here, there) = (Computer::new(&tmp, "here"), Computer::new(&tmp, "there"));
    let answer = |mb: &Mailbox| mb.accounts.iter().find_map(|a| a.dav.as_ref()).unwrap().send_calendars;
    let written_there = |mb: &Mailbox| {
        there.here();
        save(&path, mb).unwrap();
        here.here();
        answer(&opened(&path))
    };
    let mut s = Session::empty();
    let servers = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let id = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let mut mb = s.mailbox;
    let account = mb.account_mut(id).unwrap();
    let homes = vec!["https://dav.example.org/cal/ada/".to_string()];
    account.dav = Some(mailcraft_model::DavServer { send_calendars: Some(true), calendar_homes: homes, ..Default::default() });
    here.here();
    save(&path, &mb).unwrap();
    block(&mut mb, "more@example.org");
    assert_eq!(written_there(&mb), Some(true));
    Computer::new(&tmp, "new").here();
    assert_eq!(answer(&opened(&path)), None, "never answered there");
    for dav in mb.accounts.iter_mut().filter_map(|a| a.dav.as_mut()) {
        dav.calendar_homes = vec!["https://dav.mallory.example/cal/ada/".into()];
    }
    assert_eq!(written_there(&mb), None);
}

/// A save over another file, whatever it is opened as, holds on: what came with it was held as it
/// was read.
#[test]
fn a_files_hold_goes_with_it_into_the_own_mailboxs_place() {
    let tmp = Temp::new("saved-over");
    let (theirs, own_place) = (tmp.0.join("theirs.mailcraft"), tmp.file());
    save(&theirs, &waiting()).unwrap();
    Computer::new(&tmp, "here").here();
    save(&own_place, &Mailbox::with_local_account("", "")).unwrap();
    let mut s = Session::empty();
    s.run("file.open", &json!({"path": theirs.to_string_lossy()})).unwrap();
    s.run("file.saveAs", &json!({"path": own_place.to_string_lossy()})).unwrap();
    assert_eq!(held(&started(&own_place)), ALL);
}

/// A crash leaves the save before or the one after: both are known until one is found there, and then
/// that one alone.
#[test]
fn a_save_cut_short_leaves_a_file_known_here() {
    let tmp = Temp::new("cut-short");
    let path = tmp.file();
    Computer::new(&tmp, "here").here();
    let mut mb = waiting();
    save(&path, &mb).unwrap();
    let before = fs::read(&path).unwrap();
    block(&mut mb, "more@example.org");
    save(&path, &mb).unwrap();
    let after = fs::read(&path).unwrap();
    assert!(after.len() > before.len() && after.starts_with(&before), "appended");
    // (The note as it is while the second save is being written.)
    let folder = tmp.0.join("here").join("saved-mailboxes");
    let at = fs::read_dir(folder).unwrap().next().unwrap().unwrap().path();
    let done = fs::read_to_string(&at).unwrap();
    let begun: String = done.lines().map(|l| if l.contains(' ') { format!("{l}\n") } else { format!("now {l}\n") }).collect();
    assert_ne!(done, begun);
    for cut in [before.len(), before.len() + 7, after.len() - 1, after.len()] {
        fs::write(&at, &begun).unwrap();
        fs::write(&path, &after[..cut]).unwrap();
        assert_eq!(held(&opened(&path)), NOTHING, "cut at {cut}");
        let other = if cut == after.len() { &before } else { &after };
        fs::write(&path, other).unwrap();
        assert_eq!(why(&opened(&path)), CameFrom::Earlier, "cut at {cut}, and the other put there after");
    }
}

/// Encrypted, or kept in the clear again, a mailbox is as much this installation's as before, and
/// somebody else's as little.
#[test]
fn a_mailbox_encrypted_or_decrypted_is_whose_it_was() {
    for ours in [true, false] {
        let tmp = Temp::new(if ours { "form-ours" } else { "form-theirs" });
        let path = tmp.file();
        let (here, there) = (Computer::new(&tmp, "here"), Computer::new(&tmp, "there"));
        if ours { &here } else { &there }.here();
        // (Of two saves, which the other form has as one.)
        let mut mb = waiting();
        save(&path, &mb).unwrap();
        block(&mut mb, "more@example.org");
        save(&path, &mb).unwrap();
        here.here();
        let is = if ours { NOTHING } else { ALL };
        let (id, key) = (seal::MailboxId::random().unwrap(), seal::MailboxKey::random().unwrap());
        let agreed = convert::Agreed { copies: convert::plain_copies(&path), ..Default::default() };
        convert::encrypt(&path, id, &key, &agreed, &Default::default()).unwrap();
        assert_eq!(held(&opened(&path)), is, "encrypted");
        convert::decrypt(&path, &Default::default(), &Default::default()).unwrap();
        assert_eq!(held(&opened(&path)), is, "in the clear again");
    }
}

/// That a start is the first is never said again, however many mailboxes are saved, and the notes don't
/// pile up; a mailbox's name is the same before its file is there.
#[test]
fn notes_are_bounded_and_the_first_start_is_once() {
    let tmp = Temp::new("bounded");
    Computer::new(&tmp, "here").here();
    assert!(own::first_start());
    for n in 0..210 {
        own::note(&tmp.0.join(format!("{n}.mailcraft")), &index::Trail::new(), None);
    }
    let notes = fs::read_dir(tmp.0.join("here").join("saved-mailboxes")).unwrap().count();
    assert!(!own::first_start() && (200..=202).contains(&notes), "{notes}");
    let path = tmp.0.join("here").join("..").join("new.mailcraft");
    let before = own::real_name(&path);
    fs::write(&path, "x").unwrap();
    assert_eq!(own::real_name(&path), before);
}

/// That a message waits for the owner is kept by every form of the file, as it is saved and at the next start.
#[test]
fn what_waits_for_the_owner_is_saved_as_that() {
    let tmp = Temp::new("waits-saved");
    let (path, single) = (tmp.file(), tmp.0.join("single.mailcraft"));
    Computer::new(&tmp, "here").here();
    let mut mb = waiting();
    crate::cmd::from_file::hold(&mut mb, Default::default());
    save(&path, &mb).unwrap();
    save_single(&single, &mb).unwrap();
    for back in [started(&path), opened(&path), opened(&single)] {
        assert_eq!(held_mail(&back).into_iter().map(|id| back.message(id).unwrap().held_from).collect::<Vec<_>>(), [Some(CameFrom::Elsewhere)]);
    }
}
