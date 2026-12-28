// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a Send/Receive of an Exchange server account said went wrong (a folder that came back, say)
//! stays in its problems once the run is over, until a whole run that has nothing to say (#3303):
//! for the first run and for one beside it. Every name and id is invented.

use mailcraft_model::sync::{ChangeOutcome, EwsMailResult, FolderChange, FolderChangeDone, Shown};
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
