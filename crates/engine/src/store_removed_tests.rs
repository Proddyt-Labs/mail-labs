// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail that is gone for good, or that went with its account, is in the mailbox file no more once
//! that is saved; anything else is still added to the file.

use mailcraft_model::{Account, AccountKind};
use serde_json::json;

use super::*;

/// Two accounts: one message on this computer, and one of the account `lou@leaving.example`, whose
/// short text is kept in the mailbox file itself.
fn two_accounts(path: &Path) -> (Session, Id, Id, Id) {
    let mut mb = mailbox(3);
    let leaving =
        mb.add_account(Account { kind: AccountKind::Imap, name: "Leaving".into(), email: "lou@leaving.example".into(), ..Default::default() });
    let inbox = mb.folder_of_kind(leaving, mailcraft_model::FolderKind::Inbox).unwrap();
    let mut m =
        Message { folder: inbox, subject: "Gone subject".into(), from: Address::new("Gone Sender", "gone@sender.example"), ..Default::default() };
    m.body.text = "A gone text.".into();
    let theirs = mb.add_message(m).unwrap();
    let stays = first_with(&mb, |m| m.id != theirs);
    save(path, &mb).unwrap();
    let mut s = Session::new(open(path).unwrap().mailbox);
    s.path = Some(path.to_path_buf());
    (s, leaving, theirs, stays)
}

/// What the file says of `what`, in its bytes.
fn holds(path: &Path, what: &str) -> bool {
    fs::read(path).unwrap().windows(what.len()).any(|w| w == what.as_bytes())
}

const GONE: [&str; 3] = ["Gone subject", "gone@sender.example", "A gone text."];

fn flip(s: &mut Session, id: Id) {
    s.mailbox.message_mut(id).unwrap().read ^= true;
}

#[test]
fn a_removed_accounts_mail_is_in_the_file_no_more_after_one_save() {
    let tmp = Temp::new("removed-account");
    let path = tmp.file();
    let (mut s, leaving, _, stays) = two_accounts(&path);
    flip(&mut s, stays);
    assert!(!save(&path, &s.mailbox).unwrap().compacted);
    assert!(GONE.iter().all(|what| holds(&path, what)) && holds(&path, "lou@leaving.example"));
    s.run("account.remove", &json!({"id": leaving})).unwrap();
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    for what in GONE.iter().chain(&["lou@leaving.example"]) {
        assert!(!holds(&path, what), "{what}");
    }
    assert!(whole(&path) == loaded(&path, &s.mailbox));
    // What is only changed is added, as ever.
    flip(&mut s, stays);
    assert!(!save(&path, &s.mailbox).unwrap().compacted);
}

#[test]
fn an_account_without_mail_leaves_nothing_of_it_either() {
    let tmp = Temp::new("removed-empty-account");
    let path = tmp.file();
    let (mut s, leaving, theirs, _) = two_accounts(&path);
    s.mailbox.remove_messages(&[theirs]).unwrap();
    save(&path, &s.mailbox).unwrap();
    s.run("account.remove", &json!({"id": leaving})).unwrap();
    save(&path, &s.mailbox).unwrap();
    assert!(!holds(&path, "lou@leaving.example"));
}

#[test]
fn each_message_deleted_for_good_is_gone_at_the_next_save_and_undo_brings_it_back() {
    let tmp = Temp::new("removed-for-good");
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    // A delete into Deleted Items takes nothing away, and is added.
    s.run("mail.delete", &json!({"ids": [stays]})).unwrap();
    assert!(!save(&path, &s.mailbox).unwrap().compacted);
    let before = loaded(&path, &s.mailbox);
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    assert!(GONE.iter().all(|what| !holds(&path, what)));
    s.run("edit.undo", &json!({})).unwrap();
    save(&path, &s.mailbox).unwrap();
    assert!(whole(&path).messages.get(&theirs) == before.messages.get(&theirs));
    // Straight after the file was written whole, and deleted again from Deleted Items.
    for _ in 0..2 {
        s.run("mail.delete", &json!({"ids": [theirs]})).unwrap();
        save(&path, &s.mailbox).unwrap();
    }
    assert!(s.mailbox.message(theirs).is_none());
    assert!(GONE.iter().all(|what| !holds(&path, what)));
}

#[test]
fn a_state_from_before_the_removal_does_not_stand_for_it() {
    let tmp = Temp::new("removed-in-flight");
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    flip(&mut s, stays);
    let (earlier, seq) = (s.mailbox.clone(), next_seq());
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    save_as_of(&path, &earlier, seq).unwrap();
    assert!(holds(&path, GONE[0]));
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    assert!(!holds(&path, GONE[0]));
}

/// Mail a server took out: a large file waits a while before it is written whole again, and a new
/// run knows that there is some in it.
#[test]
fn mail_a_server_removed_goes_with_the_first_save_after_a_while_and_in_a_new_run() {
    let tmp = Temp::new("removed-by-server");
    let path = tmp.file();
    let mut mb = mailbox(3);
    let inbox = mb.inbox().unwrap();
    let ids: Vec<Id> = (0..900)
        .map(|i| {
            let mut m = Message { folder: inbox, subject: format!("Bulk {i}."), ..Default::default() };
            m.body.text = "x".repeat(INLINE_MAX - 24);
            mb.add_message(m).unwrap()
        })
        .collect();
    save(&path, &mb).unwrap();
    assert!(!whole_again_after(fs::metadata(&path).unwrap().len()).is_zero());
    let later = || lock(&shared(&path).state).whole_at = None;
    mb.remove_messages(&ids[..1]).unwrap();
    assert!(!save(&path, &mb).unwrap().compacted, "just written whole");
    assert!(holds(&path, "Bulk 0."));
    later();
    mb.message_mut(ids[5]).unwrap().read ^= true;
    assert!(save(&path, &mb).unwrap().compacted);
    assert!(!holds(&path, "Bulk 0."));
    // Left in the file when the program ends: the next run's first save takes it out.
    mb.remove_messages(&ids[1..2]).unwrap();
    assert!(!save(&path, &mb).unwrap().compacted);
    later();
    let mut mb = open(&path).unwrap().mailbox;
    assert!(holds(&path, "Bulk 1."));
    mb.message_mut(ids[5]).unwrap().read ^= true;
    assert!(save(&path, &mb).unwrap().compacted);
    assert!(!holds(&path, "Bulk 1."));
}

#[test]
fn a_large_mailbox_waits_longer_than_a_small_one_and_an_hour_at_most() {
    assert_eq!(whole_again_after(200 << 10), Duration::ZERO);
    assert_eq!(whole_again_after(64 << 20), Duration::from_secs(256));
    assert_eq!(whole_again_after(u64::MAX), Duration::from_secs(3600));
}

/// Sets what happens at each step of writing the file whole, on this thread, until it is dropped.
struct Steps;

impl Steps {
    fn of(at: impl FnMut(&str) -> Result<(), String> + 'static) -> Steps {
        AT_STEP.set(Some(Box::new(at)));
        Steps
    }

    /// The disk is full at `step`; how often it was got to is counted.
    fn full_at(step: &'static str) -> (Steps, std::rc::Rc<std::cell::Cell<usize>>) {
        let tries = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = tries.clone();
        let steps = Steps::of(move |at| {
            if at != step {
                return Ok(());
            }
            counted.set(counted.get() + 1);
            Err("no space left on device".into())
        });
        (steps, tries)
    }
}

impl Drop for Steps {
    fn drop(&mut self) {
        AT_STEP.set(None);
    }
}

/// The folder as it stands now, in another: what a program that stopped here leaves.
fn as_left(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() { as_left(&from, &to) } else { fs::copy(&from, &to).map(|_| ()).unwrap() }
    }
}

#[test]
fn stopped_anywhere_the_removal_and_what_else_was_unsaved_are_on_disk() {
    let tmp = Temp::new("removed-stopped");
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    s.mailbox.message_mut(stays).unwrap().subject = "Edited just before.".into();
    let (left, seen) = (Temp::new("removed-stopped-left"), std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
    let steps = {
        let (from, to, seen) = (tmp.0.clone(), left.0.clone(), seen.clone());
        Steps::of(move |step| {
            as_left(&from, &to.join(step));
            seen.borrow_mut().push(step.to_string());
            Ok(())
        })
    };
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    drop(steps);
    assert_eq!(*seen.borrow(), ["begun", "written", "renamed"]);
    for step in seen.borrow().iter() {
        let there = left.0.join(step).join(path.file_name().unwrap());
        let mb = open(&there).unwrap().mailbox;
        assert!(mb.message(theirs).is_none(), "{step}: it went");
        assert_eq!(mb.message(stays).unwrap().subject, "Edited just before.", "{step}");
        // Opened after that, the next save finishes it.
        let mut mb = mb;
        mb.message_mut(stays).unwrap().read ^= true;
        save(&there, &mb).unwrap();
        assert!(!holds(&there, GONE[0]), "{step}");
    }
}

#[test]
fn a_full_disk_is_not_filled_again_by_every_save_and_the_owner_hears_of_it() {
    for step in ["begun", "written"] {
        let tmp = Temp::new(&format!("removed-full-{step}"));
        let path = tmp.file();
        let (mut s, _, theirs, stays) = two_accounts(&path);
        flip(&mut s, stays);
        save(&path, &s.mailbox).unwrap();
        s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
        let (steps, tries) = Steps::full_at(step);
        for _ in 0..5 {
            flip(&mut s, stays);
            assert!(!save(&path, &s.mailbox).unwrap().compacted);
        }
        assert_eq!(tries.get(), 1, "{step}");
        assert!(removed_mail_stays(&path).unwrap().contains("no space"));
        let now = peek(&path);
        assert!(now.message(theirs).is_none() && now.message(stays).unwrap().read == s.mailbox.message(stays).unwrap().read);
        assert!(!fs::read_dir(&tmp.0).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".tmp")));
        // Removing more doesn't make it try sooner; time does, and then the pause is longer.
        let more = first_with(&s.mailbox, |m| m.id != stays);
        s.run("mail.deletePermanently", &json!({"ids": [more]})).unwrap();
        save(&path, &s.mailbox).unwrap();
        assert_eq!(tries.get(), 1);
        let (sh, first) = (shared(&path), lock(&shared(&path).state).not_whole.as_ref().unwrap().pause(0));
        let later = || {
            let mut st = lock(&sh.state);
            let n = st.not_whole.as_mut().unwrap();
            n.at = n.at.checked_sub(n.pause(0)).unwrap();
        };
        later();
        flip(&mut s, stays);
        save(&path, &s.mailbox).unwrap();
        assert_eq!(tries.get(), 2);
        assert_eq!(lock(&sh.state).not_whole.as_ref().unwrap().pause(0), first * 2);
        // There is room again.
        drop(steps);
        later();
        flip(&mut s, stays);
        assert!(save(&path, &s.mailbox).unwrap().compacted);
        assert!(!holds(&path, GONE[0]) && removed_mail_stays(&path).is_none());
    }
}

#[test]
fn the_pause_grows_to_six_hours() {
    let of = |tries, live| NotWhole { at: Instant::now(), tries, why: String::new() }.pause(live).as_secs();
    assert_eq!([of(1, 0), of(2, 0), of(5, 0), of(40, 0), of(1, 1 << 30), of(u32::MAX, u64::MAX)], [60, 120, 960, 21_600, 3600, 21_600]);
}

#[test]
fn mail_removed_while_the_file_is_written_whole_goes_at_the_save_after() {
    let tmp = Temp::new("removed-meanwhile");
    let path = tmp.file();
    let (mut s, leaving, theirs, stays) = two_accounts(&path);
    // (No mail in the account any more, so only what was asked for tells that something is to go.)
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    let earlier = (s.mailbox.clone(), next_seq());
    let steps = {
        let path = path.clone();
        Steps::of(move |step| {
            if step == "written" {
                write_whole_when_saved(&path);
            }
            Ok(())
        })
    };
    assert!(save_as_of(&path, &earlier.0, earlier.1).unwrap().compacted);
    drop(steps);
    s.mailbox.remove_account(leaving).unwrap();
    flip(&mut s, stays);
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    assert!(!holds(&path, "lou@leaving.example"));
}

#[test]
fn an_older_state_written_whole_for_its_own_reason_leaves_what_was_asked_since() {
    let tmp = Temp::new("removed-older-whole");
    let path = tmp.file();
    let (mut s, leaving, theirs, stays) = two_accounts(&path);
    s.mailbox.remove_messages(&[theirs]).unwrap();
    save(&path, &s.mailbox).unwrap();
    flip(&mut s, stays);
    let (earlier, seq) = (s.mailbox.clone(), next_seq());
    s.run("account.remove", &json!({"id": leaving})).unwrap();
    // The older state finds the file gone, and writes it whole.
    lock(&shared(&path).state).disk = None;
    assert!(save_as_of(&path, &earlier, seq).unwrap().compacted);
    assert!(holds(&path, "lou@leaving.example"));
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    assert!(!holds(&path, "lou@leaving.example"));
}

#[test]
fn a_file_somebody_else_wrote_meanwhile_is_kept() {
    let tmp = Temp::new("removed-other-writer");
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    flip(&mut s, stays);
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    let steps = {
        let path = path.clone();
        Steps::of(move |step| {
            if step == "written" {
                fs::write(&path, b"somebody else's").unwrap();
            }
            Ok(())
        })
    };
    // What was added to the file went with it: the save isn't done.
    assert!(save(&path, &s.mailbox).unwrap_err().contains("changed while it was being saved"));
    drop(steps);
    assert_eq!(fs::read(&path).unwrap(), b"somebody else's");
    save(&path, &s.mailbox).unwrap();
    assert!(whole(&path) == loaded(&path, &s.mailbox));
    let aside = fs::read_dir(&tmp.0).unwrap().flatten().find(|e| e.file_name().to_string_lossy().contains(".changed-")).unwrap();
    assert_eq!(fs::read(aside.path()).unwrap(), b"somebody else's");
}

/// What the owner removes for good is asked to go at once, a draft too; what the program or a server
/// takes away is not.
#[test]
fn what_the_owner_removes_for_good_is_asked_to_go_at_once() {
    let tmp = Temp::new("removed-asked");
    let path = tmp.file();
    let (mut s, account, theirs, stays) = two_accounts(&path);
    let asked = || shared(&path).whole_from.swap(0, Ordering::Relaxed) != 0;
    s.run("mail.delete", &json!({"ids": [theirs]})).unwrap();
    assert!(!asked(), "it is in Deleted Items");
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    assert!(asked());
    s.mailbox.message_mut(stays).unwrap().draft = true;
    s.run("mail.deletePermanently", &json!({"ids": [stays]})).unwrap();
    assert!(asked(), "a draft");
    // One that is sent goes as a draft, and is there as the message.
    let draft = |s: &mut Session| {
        s.run("mail.new", &json!({"to": "ada@example.org", "subject": "Draft", "account": account})).unwrap();
        s.run("compose.saveDraft", &json!({})).unwrap();
    };
    draft(&mut s);
    s.run("compose.send", &json!({})).unwrap();
    assert!(!asked(), "sent");
    draft(&mut s);
    s.run("compose.sendLater", &json!({"at": s.now() + 3600})).unwrap();
    assert!(!asked(), "sent later");
    draft(&mut s);
    s.run("compose.discard", &json!({})).unwrap();
    assert!(asked(), "discarded");
}

/// Mail that leaves a phone to make room there is on its server still: it waits its time.
#[test]
fn mail_that_leaves_to_make_room_asks_for_nothing() {
    let tmp = Temp::new("removed-trimmed");
    let path = tmp.file();
    let (mut s, account, inbox) = crate::cmd::device_limits_tests::graph_session();
    s.path = Some(path.clone());
    let old = crate::cmd::device_limits_tests::add(&mut s, account, inbox, 60, 10);
    s.run("account.deviceLimits", &json!({"storage": mailcraft_model::device_limits::PHONE_STORAGE})).unwrap();
    assert_eq!(s.run("account.trimDevice", &json!({})).unwrap()["dropped"], 1);
    assert!(s.mailbox.message(old).is_none());
    assert_eq!(shared(&path).whole_from.load(Ordering::Relaxed), 0);
}

/// No room, or no right, to write the file again: the removal itself is saved all the same.
#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_written_whole_still_says_that_the_mail_went() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = Temp::new("removed-no-room");
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    flip(&mut s, stays);
    save(&path, &s.mailbox).unwrap();
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    let allow = |mode| fs::set_permissions(&tmp.0, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    if fs::write(tmp.0.join("probe"), b"").is_ok() {
        allow(0o700);
        eprintln!("this user writes anywhere: not tested");
        return;
    }
    let saved = s.run("file.save", &json!({}));
    allow(0o700);
    assert!(saved.unwrap()["removedMailStays"].is_string(), "it is said");
    assert!(open(&path).unwrap().mailbox.message(theirs).is_none());
    flip(&mut s, stays);
    assert!(save(&path, &s.mailbox).unwrap().compacted);
    assert!(!holds(&path, GONE[0]));
}

/// The mailbox's place is exchanged while its file is written whole again: what is there then, as long
/// as the mailbox's own file, gets nothing, not then and not at a later save.
#[cfg(unix)]
#[test]
fn a_place_exchanged_during_the_rewrite_stops_the_save() {
    let (tmp, other) = (Temp::new("removed-exchanged"), Temp::new("removed-exchanged-other"));
    let path = tmp.file();
    let (mut s, _, theirs, stays) = two_accounts(&path);
    flip(&mut s, stays);
    save(&path, &s.mailbox).unwrap();
    s.run("mail.deletePermanently", &json!({"ids": [theirs]})).unwrap();
    let copy = other.0.join("copy.mailcraft");
    let steps = {
        let (path, copy) = (path.clone(), copy.clone());
        Steps::of(move |step| {
            if step == "begun" {
                fs::copy(&path, &copy).unwrap();
                fs::remove_file(&path).unwrap();
                std::os::unix::fs::symlink(&copy, &path).unwrap();
            }
            Ok(())
        })
    };
    let said = save(&path, &s.mailbox).unwrap_err();
    drop(steps);
    assert!(said.contains(&crate::io::elsewhere_text().to_string()), "{said}");
    let before = fs::read(&copy).unwrap();
    flip(&mut s, stays);
    assert!(save(&path, &s.mailbox).unwrap_err().contains(&crate::io::elsewhere_text().to_string()));
    assert!(fs::read(&copy).unwrap() == before && fs::symlink_metadata(&path).unwrap().is_symlink());
}
