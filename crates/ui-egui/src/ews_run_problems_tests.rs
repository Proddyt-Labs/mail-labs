// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a Send/Receive of an Exchange server account said went wrong (a folder that came back, say)
//! stays in its problems once the run is over, until a whole run that has nothing to say (#3303):
//! for the first run and for one beside it. A run that only goes up says nothing of an online
//! archive's reads (#3486). Every name and id is invented.

use mailcraft_engine::cmd::ews_mail::apply_ews_mail;
use mailcraft_model::FolderKind;
use mailcraft_model::sync::{ChangeOutcome, EwsFolderDeltas, EwsMailResult, FolderChange, FolderChangeDone, GraphFolder, Shown};
use serde_json::json;

use crate::MailApp;
use crate::ews_push_lane_tests::{Pipes, account, app, piece, two_together};

const ADA: &str = "ada@example.org";
const BO: &str = "bo@example.org";

/// The piece that says the server kept the folder Clients, for the new item in it.
fn kept(account: u64, email: &str) -> EwsMailResult {
    let change = FolderChange::Delete { id: "F9".into(), shown: Shown::of("Clients", ["F9"], []) };
    EwsMailResult { changes: vec![FolderChangeDone { change, outcome: ChangeOutcome::NotShown { items: 1 } }], ..piece(account, email) }
}

fn whole(account: u64, email: &str) -> EwsMailResult {
    EwsMailResult { whole: true, partial: false, ..piece(account, email) }
}

fn bring(a: &mut MailApp, pipes: &Pipes, account: u64, pieces: Vec<EwsMailResult>) {
    for piece in pieces {
        pipes.lock().unwrap()[&account].send(piece).unwrap();
    }
    a.poll_sync();
}

fn says_it(a: &MailApp, account: u64) -> usize {
    a.account_problem_lines(account).iter().filter(|line| line.contains("The folder \"Clients\" wasn't deleted")).count()
}

#[test]
fn what_a_whole_run_said_stays_after_it_and_goes_with_the_next_silent_one() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    // (Said by two runs one after the other, it is there once.)
    for _ in 0..2 {
        a.execute("ui.sync", json!({"account": ada})).unwrap();
        bring(&mut a, &pipes, ada, vec![kept(ada, ADA), whole(ada, ADA)]);
        assert!(!a.syncing());
        assert_eq!(says_it(&a, ada), 1, "{:?}", a.account_problem_lines(ada));
        assert!(a.has_sync_problems());
        assert!(a.session.sync_status.contains("wasn't deleted"), "{}", a.session.sync_status);
    }
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![whole(ada, ADA)]);
    assert_eq!(a.account_problem_lines(ada), [""; 0]);
    assert!(a.session.sync_status.starts_with("Up to date"), "{}", a.session.sync_status);
}

#[test]
fn what_a_run_beside_the_first_said_stays_after_it_too() {
    let (mut a, _, pipes, first, second) = two_together();
    bring(&mut a, &pipes, second, vec![kept(second, BO), whole(second, BO)]);
    assert!(a.ews_extra.is_empty());
    assert_eq!((says_it(&a, second), says_it(&a, first)), (1, 0));
}

#[test]
fn a_run_with_something_else_to_say_takes_the_place_of_what_the_last_one_said() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.note_sync_problems(ada, &["An earlier run's line".into()], false);
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![kept(ada, ADA), whole(ada, ADA)]);
    assert_eq!((a.account_problem_lines(ada).len(), says_it(&a, ada)), (1, 1), "{:?}", a.account_problem_lines(ada));
}

/// A run that didn't read everything (stopped, a light look at one folder, one that only goes up)
/// can't say that nothing is wrong any more: it takes no line away, and tells its own once.
#[test]
fn a_run_that_read_only_some_takes_no_line_away() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.note_sync_problems(ada, &["An earlier run's line".into()], false);
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![kept(ada, ADA), piece(ada, ADA), EwsMailResult { partial: false, ..piece(ada, ADA) }]);
    assert_eq!((a.account_problem_lines(ada).len(), says_it(&a, ada)), (2, 1), "{:?}", a.account_problem_lines(ada));
}

/// A run that only goes up and was refused a deletion says so; the whole run after it, which reads
/// the folder back and has nothing new to say, keeps that line, and the one after it takes it away.
#[test]
fn a_line_from_a_run_that_only_went_up_stays_through_the_whole_run_after_it() {
    let (mut a, jobs, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.session.driver.round.queue.push_back((ada, true));
    a.session.driver.round.push_only_next.insert(ada);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(ada, true)], "a run that only goes up");
    bring(&mut a, &pipes, ada, vec![EwsMailResult { partial: false, ..kept(ada, ADA) }]);
    assert_eq!(says_it(&a, ada), 1, "{:?}", a.account_problem_lines(ada));
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![whole(ada, ADA)]);
    assert_eq!(says_it(&a, ada), 1, "{:?}", a.account_problem_lines(ada));
    assert!(a.has_sync_problems());
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![whole(ada, ADA)]);
    assert_eq!(a.account_problem_lines(ada), [""; 0]);
}

/// What a run that was to read everything and failed said is over once the next one goes through.
#[test]
fn a_line_from_a_whole_run_that_failed_goes_with_the_next_that_goes_through() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![kept(ada, ADA), EwsMailResult { partial: false, ..piece(ada, ADA) }]);
    assert_eq!(says_it(&a, ada), 1, "{:?}", a.account_problem_lines(ada));
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![whole(ada, ADA)]);
    assert_eq!(a.account_problem_lines(ada), [""; 0]);
}

fn lines(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("Line {i}")).collect()
}

/// Past the most lines one run keeps track of, a line is not passed on at all (not said twice).
#[test]
fn past_the_most_lines_a_run_keeps_a_new_line_is_not_passed_on() {
    let (mut a, _, _) = app();
    let ada = account(&mut a, ADA, "M1");
    let mut told = lines(60);
    let said = json!({"errors": ["Line 70"]});
    a.note_ews_answer(ada, &said, false, &mut told);
    assert_eq!(told.len(), 60);
    assert!(a.account_problem_lines(ada).is_empty(), "{:?}", a.account_problem_lines(ada));
}

/// A run that ends after its account was removed leaves nothing carried for it.
#[test]
fn a_run_that_ends_after_its_account_was_removed_carries_nothing() {
    let (mut a, jobs, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.session.driver.round.queue.push_back((ada, true));
    a.session.driver.round.push_only_next.insert(ada);
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(ada, true)]);
    bring(&mut a, &pipes, ada, vec![kept(ada, ADA)]);
    a.execute("account.remove", json!({"id": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![EwsMailResult { partial: false, ..piece(ada, ADA) }]);
    assert!(a.ews_carried.is_empty(), "{:?}", a.ews_carried);
}

/// A whole run whose last piece couldn't be taken in leaves what an earlier run carried.
#[test]
fn a_whole_run_whose_last_piece_failed_leaves_the_carried_lines() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.ews_carried.insert(ada, vec!["A carried line".into()]);
    a.execute("ui.sync", json!({"account": ada})).unwrap();
    bring(&mut a, &pipes, ada, vec![EwsMailResult { whole: true, partial: false, ..piece(ada, "other@example.org") }]);
    assert_eq!(a.ews_carried.get(&ada).map(Vec::len), Some(1));
}

/// A light look at the folder on screen reads only some: what it said is carried too.
#[test]
fn what_a_light_look_said_is_carried_to_the_whole_run_after_it() {
    let (mut a, _, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    a.start_ews_mail(ada, true, &json!({"light": true})).unwrap();
    bring(&mut a, &pipes, ada, vec![kept(ada, ADA), EwsMailResult { partial: false, ..piece(ada, ADA) }]);
    assert_eq!(a.ews_carried.get(&ada).map(Vec::len), Some(1), "{:?}", a.ews_carried);
}

/// Another mailbox opening leaves nothing carried (its account ids are other accounts).
#[test]
fn another_mailbox_opening_leaves_nothing_carried() {
    let (mut a, _, _) = app();
    let ada = account(&mut a, ADA, "M1");
    a.ews_carried.insert(ada, vec!["A carried line".into()]);
    a.forget_mail_runs();
    assert!(a.ews_carried.is_empty());
}

/// An online archive read beside the first run ends as the first run's archive does: a clean one
/// takes away what the last said.
#[test]
fn a_clean_archive_run_beside_the_first_takes_away_what_the_last_said() {
    let (mut a, jobs, pipes) = app();
    let ada = account(&mut a, ADA, "M1");
    let archive = a.session.mailbox.add_archive(ada).unwrap();
    a.passwords.insert(ada, "invented-password".into());
    a.note_sync_problems(archive, &["An earlier run's line".into()], false);
    assert_eq!(a.execute("ui.sync", json!({})).unwrap()["started"], true);
    a.auto_sync();
    let started = jobs.lock().unwrap().clone();
    assert!(started.iter().any(|(who, _)| *who == archive), "{started:?}");
    bring(&mut a, &pipes, archive, vec![EwsMailResult { partial: false, ..piece(archive, ADA) }]);
    assert_eq!(a.account_problem_lines(archive), [""; 0]);
}

/// The online archive of `owner`, read before, with a folder renamed here: that waits to go up.
fn archive_with_a_change(a: &mut MailApp, owner: u64, email: &str) -> u64 {
    let archive = a.session.mailbox.add_archive(owner).unwrap();
    let folder = GraphFolder { id: "A1".into(), name: "2019".into(), kind: FolderKind::Custom, ..Default::default() };
    let folders = Some(EwsFolderDeltas { changed: vec![folder], afresh: true, ..Default::default() });
    apply_ews_mail(&mut a.session, EwsMailResult { folders, hierarchy: "H1".into(), ..piece(archive, email) }).unwrap();
    apply_ews_mail(&mut a.session, whole(archive, email)).unwrap();
    let id = a.session.mailbox.folder_by_server(archive, "A1").unwrap();
    a.execute("folder.rename", json!({"id": id, "name": "2019 old"})).unwrap();
    archive
}

/// The last piece of a run that only goes up, with what went wrong.
fn went_up(account: u64, email: &str, errors: &[&str]) -> EwsMailResult {
    EwsMailResult { partial: false, errors: errors.iter().map(|e| (*e).to_string()).collect(), ..piece(account, email) }
}

/// #3486: beside another account's read, a change made in the archive goes up in a run of its own.
/// It reads nothing: a read that failed before is still a failed one, and what it said stays.
#[test]
fn an_upload_that_went_well_is_no_read_of_the_archive() {
    let (mut a, jobs, pipes) = app();
    let reading = account(&mut a, ADA, "M1");
    let owner = account(&mut a, BO, "M2");
    let archive = archive_with_a_change(&mut a, owner, BO);
    a.archive_failed.insert(archive);
    a.note_sync_problems(archive, &["The archive's own line".into()], false);
    a.execute("ui.sync", json!({"account": reading})).unwrap();
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(reading, false), (archive, true)]);
    bring(&mut a, &pipes, archive, vec![went_up(archive, BO, &[])]);
    assert!(a.ews_extra.is_empty());
    assert!(a.archive_read_failed(archive), "nothing was read since");
    assert_eq!(a.account_problem_lines(archive), ["The archive's own line"]);
}

/// #3486: nor is one that failed a failed read, after which the archive isn't read by itself. What
/// went wrong is said all the same.
#[test]
fn an_upload_that_failed_is_no_failed_read_of_the_archive() {
    let (mut a, jobs, pipes) = app();
    let reading = account(&mut a, ADA, "M1");
    let owner = account(&mut a, BO, "M2");
    let archive = archive_with_a_change(&mut a, owner, BO);
    a.execute("ui.sync", json!({"account": reading})).unwrap();
    a.auto_sync();
    assert_eq!(*jobs.lock().unwrap(), [(reading, false), (archive, true)]);
    bring(&mut a, &pipes, archive, vec![went_up(archive, BO, &["The server didn't answer"])]);
    assert!(a.ews_extra.is_empty());
    assert!(!a.archive_read_failed(archive), "no read was tried");
    assert_eq!(a.account_problem_lines(archive), ["The server didn't answer"]);
}

/// The same of the round's own run, when nothing else is read: whether it failed or its thread
/// ended early.
#[test]
fn the_first_run_that_only_goes_up_is_no_read_of_the_archive_either() {
    for lost in [false, true] {
        let (mut a, jobs, pipes) = app();
        let owner = account(&mut a, BO, "M2");
        let archive = archive_with_a_change(&mut a, owner, BO);
        // (The first look puts it in line, the next starts it.)
        a.auto_sync();
        a.auto_sync();
        assert_eq!(*jobs.lock().unwrap(), [(archive, true)]);
        assert!(a.ews_extra.is_empty() && a.syncing(), "the round's own run");
        if lost {
            pipes.lock().unwrap().remove(&archive);
            a.poll_sync();
        } else {
            bring(&mut a, &pipes, archive, vec![went_up(archive, BO, &["The server didn't answer"])]);
        }
        assert!(!a.syncing());
        assert!(!a.archive_read_failed(archive), "no read was tried (lost: {lost})");
    }
}
