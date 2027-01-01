// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Many deletes for good in a Microsoft account, as Empty Folder makes them (#3700): what the
//! server answered is never lost, a delete it carried out before is done and not refused, and
//! every run leaves fewer of them waiting. Nothing here leaves this machine.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mailcraft_model::sync::{GraphMailRequest, GraphMailResult, MessageChange, MessageOutcome};

use crate::graph::mail::whole_run;
use crate::graph::pace::{Gate, Retry};
use crate::graph::standin::{Fault, StandIn, TOKEN};

const QUICK: Retry = Retry { tries: 4, first_wait: Duration::from_millis(5), longest_wait: Duration::from_secs(60) };
const NOW: i64 = 1_790_000_000;
const SHARED: &str = "info@example.org";

fn run(server: &StandIn, retry: Retry, shared: Option<&str>, messages: Vec<MessageChange>) -> GraphMailResult {
    let email = shared.unwrap_or("owner@example.org").to_string();
    let request = GraphMailRequest { account: 4, email, shared: shared.is_some(), messages, ..Default::default() };
    let pieces = whole_run(&server.url(), TOKEN, &request, Arc::new(Gate::new()), retry, &AtomicBool::new(false));
    pieces.into_iter().fold(GraphMailResult::default(), |mut all, piece| {
        all.absorb(piece);
        all
    })
}

fn deletes(ids: &[String]) -> Vec<MessageChange> {
    ids.iter().map(|id| MessageChange::Delete { id: id.clone() }).collect()
}

/// `count` messages of the owner's Deleted Items; `done` of them, the first ones, deleted for good
/// before (the server has them in Recoverable Items).
fn mail(server: &StandIn, count: usize, done: usize) -> Vec<String> {
    let mut state = server.state();
    let (deleted, recoverable) = (state.well_known("deleteditems"), state.well_known("recoverableitemsdeletions"));
    let ids = state.mailbox.generate(&deleted, count, NOW);
    for id in &ids[..done] {
        assert!(state.mailbox.move_to(id, &recoverable));
    }
    ids
}

#[test]
fn a_delete_the_server_carried_out_before_is_done_and_not_refused() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, 3, 2);
    let changes = vec![
        MessageChange::Delete { id: ids[0].clone() },
        MessageChange::MovedOut { message: 7, id: ids[1].clone() },
        MessageChange::Delete { id: ids[2].clone() },
    ];
    let all = run(&server, QUICK, None, changes);
    let of = |id: &str| all.messages.iter().find(|done| done.change.id() == id).map(|done| (done.outcome.clone(), done.there.is_some()));
    assert_eq!(of(&ids[0]), Some((MessageOutcome::Gone, false)));
    assert_eq!(of(&ids[1]), Some((MessageOutcome::Gone, false)));
    assert!(matches!(of(&ids[2]), Some((MessageOutcome::Done { .. }, false))), "{:?}", all.messages);
    assert!(all.errors.is_empty(), "{:?}", all.errors);
}

#[test]
fn a_delete_refused_for_a_message_still_in_its_folder_is_refused_and_put_back() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, 2, 1);
    server.state().mailbox.faults.insert(ids[1].clone(), Fault::OverQuota);
    let all = run(&server, QUICK, None, deletes(&ids));
    let refused: Vec<_> = all.messages.iter().filter(|done| matches!(done.outcome, MessageOutcome::Refused { status: 403 })).collect();
    assert!(matches!(&refused[..], [one] if one.change.id() == ids[1] && one.there.is_some()), "{:?}", all.messages);
    assert!(server.state().mailbox.messages.contains_key(&ids[1]));
}

#[test]
fn a_delete_carried_out_before_doesnt_wait_forever_in_a_shared_mailbox() {
    let server = StandIn::start().unwrap();
    server.state().add_other(SHARED, true);
    let ids = {
        let mut state = server.state();
        let other = state.other(SHARED).unwrap();
        let folder = |name: &str| other.folders.iter().find(|f| f.well_known == name).map(|f| f.id.clone()).unwrap();
        let (deleted, recoverable) = (folder("deleteditems"), folder("recoverableitemsdeletions"));
        let ids = other.mailbox.generate(&deleted, 2, NOW);
        assert!(other.mailbox.move_to(&ids[0], &recoverable));
        other.mailbox.faults.insert(ids[1].clone(), Fault::OverQuota);
        ids
    };
    let all = run(&server, QUICK, Some(SHARED), deletes(&ids));
    // The other is refused for another reason: it waits here, as before.
    assert!(matches!(&all.messages[..], [one] if one.change.id() == ids[0] && one.outcome == MessageOutcome::Gone), "{:?}", all.messages);
    assert!(all.errors.iter().any(|e| e.contains("refused a change")), "{:?}", all.errors);
}

#[test]
fn a_run_the_server_cuts_short_still_settles_what_it_refused_before() {
    let server = StandIn::start().unwrap();
    // Every one was deleted before; the server has had enough at one of them.
    let ids = mail(&server, 250, 250);
    server.state().mailbox.faults.insert(ids[150].clone(), Fault::Throttled(1_000));
    server.state().retry_after = Some(300);
    // (Where a run begins is by chance: that one may be in the first lot, and nothing before it.)
    let all = (0..30).map(|_| run(&server, QUICK, None, deletes(&ids))).find(|all| !all.messages.is_empty()).unwrap();
    assert!(matches!(all.messages.len(), 100 | 200), "the lots before it, whole: {}", all.messages.len());
    assert!(all.messages.iter().all(|done| done.outcome == MessageOutcome::Gone), "{:?}", all.messages.first());
    assert!(all.busy_for.is_some(), "the owner is told: {:?}", all.errors);
}

#[test]
fn a_long_wait_asked_for_at_the_last_try_stops_the_lots_after_it() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, 200, 0);
    // One in each lot, wherever the run begins.
    for lot in ids.chunks(super::DELETES_AT_ONCE) {
        server.state().mailbox.faults.insert(lot[0].clone(), Fault::Throttled(1_000));
    }
    server.state().retry_after = Some(300);
    let all = run(&server, Retry { tries: 1, ..QUICK }, None, deletes(&ids));
    assert!(all.messages.len() < super::DELETES_AT_ONCE, "the second lot isn't sent: {}", all.messages.len());
    assert!(all.busy_for.is_some(), "the mailbox is left alone: {:?}", all.errors);
}

#[test]
fn deletes_told_to_come_back_later_dont_keep_the_few_after_them_waiting() {
    let server = StandIn::start().unwrap();
    // The first two lots, as they are queued, take all the time a run has.
    let ids = mail(&server, 300, 0);
    for id in &ids[..200] {
        server.state().mailbox.faults.insert(id.clone(), Fault::Throttled(1_000));
    }
    let retry = Retry { longest_wait: Duration::from_secs(1), ..QUICK };
    let done = (0..3).any(|_| !run(&server, retry, None, deletes(&ids)).messages.is_empty());
    assert!(done, "the last hundred are never asked for");
}

#[test]
fn what_was_answered_before_a_batch_failed_is_kept() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, 60, 0);
    // The answer to the third batch is lost, and it isn't asked again.
    server.state().mailbox.faults.insert(ids[45].clone(), Fault::AnswerLost);
    let all = run(&server, Retry { tries: 1, ..QUICK }, None, deletes(&ids));
    assert_eq!(all.messages.len(), 40, "{:?}", all.errors);
    assert!(all.messages.iter().all(|done| matches!(done.outcome, MessageOutcome::Done { .. })));
    // The next run finds the rest gone, or deletes it.
    let left: Vec<String> = ids[40..].to_vec();
    assert_eq!(run(&server, QUICK, None, deletes(&left)).messages.len(), 20);
}

#[test]
fn one_run_leaves_room_in_what_the_server_allows() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, super::MAX_DELETES + 30, 0);
    let all = run(&server, QUICK, None, deletes(&ids));
    assert_eq!(all.messages.len(), super::MAX_DELETES);
    assert!(all.errors.is_empty(), "{:?}", all.errors);
}

#[test]
fn a_server_that_wont_say_which_folder_is_recoverable_items_holds_up_nothing_else() {
    let server = StandIn::start().unwrap();
    let ids = mail(&server, 150, 1);
    let lookup = format!("GET /v1.0/me/mailFolders/{}", super::RECOVERABLE);
    // (The folder listing before it asks twice.)
    for _ in 0..3 {
        server.state().fail_next.push((lookup.clone(), 500, "ErrorInternalServerError".into()));
    }
    let all = run(&server, QUICK, None, deletes(&ids));
    assert_eq!(all.messages.len(), 149, "the refused one waits, the others are done: {:?}", all.errors);
    assert!(all.messages.iter().all(|done| done.change.id() != ids[0]));
    assert!(all.busy_for.is_none() && all.listing.is_some(), "the run goes on: {:?}", all.errors);
}

#[test]
fn deletes_told_to_come_back_later_again_and_again_dont_keep_a_run_going() {
    let server = StandIn::start().unwrap();
    // One in each lot is never done, each lot waiting a second three times for it.
    let ids = mail(&server, 800, 0);
    for lot in ids.chunks(super::DELETES_AT_ONCE) {
        server.state().mailbox.faults.insert(lot[0].clone(), Fault::Throttled(1_000));
    }
    let all = run(&server, Retry { longest_wait: Duration::from_secs(1), ..QUICK }, None, deletes(&ids));
    // 5 times the longest wait: the lot that passes it is the last.
    assert_eq!(all.messages.len(), 198, "two lots of eight, but for the one in each: {:?}", all.errors);
}

#[test]
fn deletes_that_wait_in_a_shared_mailbox_dont_keep_the_ones_after_them_waiting() {
    let server = StandIn::start().unwrap();
    server.state().add_other(SHARED, true);
    let ids = {
        let mut state = server.state();
        let other = state.other(SHARED).unwrap();
        let deleted = other.folders.iter().find(|f| f.well_known == "deleteditems").map(|f| f.id.clone()).unwrap();
        let ids = other.mailbox.generate(&deleted, super::MAX_DELETES + 100, NOW);
        for id in &ids[..super::MAX_DELETES] {
            other.mailbox.faults.insert(id.clone(), Fault::OverQuota);
        }
        ids
    };
    // (Where a run begins is by chance, so that one alone may miss them all.)
    let done = (0..3).any(|_| !run(&server, QUICK, Some(SHARED), deletes(&ids)).messages.is_empty());
    assert!(done, "the first ones wait for good, and nothing after them is asked for");
}
