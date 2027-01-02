// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Encrypted message to Bcc recipients sent through Microsoft Graph (#30 part 7), against the
//! strict stand-in: each Bcc recipient gets a copy of their own and the server files exactly one
//! copy in Sent Items, a send that stops half way is never reported as sent and remembers who had
//! theirs, and the drafts Bcc copies leave behind are taken away for good only when they are still
//! drafts in Drafts that carry our marker. Nothing here leaves this machine; every name is invented.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::{BlindCopy, EncryptTo, Encryption};
use mailcraft_model::sync::{ClearCopies, DraftUp, GraphMailRequest, GraphMailResult, SendOutcome, SendUp};
use mailcraft_model::{Address, Message, Original};

use super::whole_run;
use crate::graph::pace::{Gate, Retry};
use crate::graph::standin::{StandIn, TOKEN};

const QUICK: Retry = Retry { tries: 2, first_wait: Duration::from_millis(5), longest_wait: Duration::from_millis(20) };
const NOW: i64 = 1_790_000_000;
const MARKER: &str = "mailcraft-draft-5-1";

fn run(server: &StandIn, request: GraphMailRequest) -> GraphMailResult {
    let request = GraphMailRequest { account: 3, email: "owner@example.org".into(), ..request };
    let pieces = whole_run(&server.url(), TOKEN, &request, Arc::new(Gate::new()), QUICK, &AtomicBool::new(false));
    let mut all = pieces.into_iter().fold(GraphMailResult::default(), |mut all, piece| {
        all.absorb(piece);
        all
    });
    // (When a look set out is the clock's: the tests below compare the rest.)
    for c in &mut all.cleared {
        c.started = 0;
    }
    all
}

fn body(tag: u8) -> Original {
    Original::new(mailcraft_mime::smime_enveloped(&[0x30, 0x03, 0x02, 0x01, tag]).unwrap()).unwrap()
}

fn people(all: &[&str]) -> Vec<Address> {
    all.iter().map(|a| Address::new("", *a)).collect()
}

/// An Encrypted message as the host hands it to a run (stand-in bodies: the server reads no encryption).
fn encrypted(to: &[&str], bcc: &[&str], sent: &[&str]) -> Box<Message> {
    Box::new(Message {
        id: 5,
        subject: "Rota".into(),
        from: Address::new("Owner", "owner@example.org"),
        to: people(to),
        bcc: people(bcc),
        date: NOW,
        message_id: "rota.1@example.org".into(),
        encrypt: Some(true),
        encrypt_with: Some(Encryption {
            format: SignatureFormat::Smime,
            recipients: vec![EncryptTo { address: "zoe@example.org".into(), fingerprint: "AB".into(), key: Arc::new(vec![1]), own: false }],
            own_address: "owner@example.org".into(),
        }),
        original: Some(body(0xAA)),
        blind_copies: bcc
            .iter()
            .filter(|a| !sent.contains(a))
            .enumerate()
            .map(|(at, a)| BlindCopy { address: (*a).to_string(), original: body(0xB0 + u8::try_from(at).unwrap_or(0)) })
            .collect(),
        blind_sent: sent.iter().map(|a| (*a).to_string()).collect(),
        ..Message::default()
    })
}

fn send(message: Box<Message>) -> GraphMailRequest {
    GraphMailRequest {
        sends: vec![SendUp { message: 5, draft: None, mime: Some(message), discard: String::new(), ..Default::default() }],
        ..Default::default()
    }
}

fn in_sent_items(server: &StandIn) -> usize {
    let state = server.state();
    let sent = state.well_known("sentitems");
    state.mailbox.messages.values().filter(|m| m.folder == sent).count()
}

#[test]
fn an_encrypted_message_that_asks_for_a_delivery_receipt_still_sends_each_bcc_recipient_their_own() {
    let server = StandIn::start().unwrap();
    let mut message = encrypted(&["zoe@example.org"], &["erin@example.org", "finn@example.org"], &[]);
    message.delivery_receipt = true;
    let all = run(&server, send(message));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(all.sent[0].blind_sent, ["erin@example.org", "finn@example.org"]);
    assert_eq!(server.state().sent.len(), 3, "a message for each of the two and the one for the rest");
    assert_eq!(in_sent_items(&server), 1, "one copy in Sent Items, not one a recipient");
    let state = server.state();
    let sent_items = state.well_known("sentitems");
    let copy = state.mailbox.messages.values().find(|m| m.folder == sent_items).expect("filed");
    assert!(copy.delivery_receipt, "the filed copy asks for the receipt");
    assert!(copy.bcc.is_empty(), "the filed copy names no Bcc recipient: {:?}", copy.bcc);
    let went = |who: &str| state.sent.iter().any(|s| s.to.len() == 1 && s.to[0] == who);
    assert!(went("erin@example.org") && went("finn@example.org") && went("zoe@example.org"), "{:?}", state.sent);
}

#[test]
fn a_bcc_copy_whose_receipt_the_server_does_not_set_waits_to_be_tried_again() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("PATCH".into(), 500, "ServiceUnavailable".into()));
    let mut message = encrypted(&["zoe@example.org"], &["erin@example.org"], &[]);
    message.delivery_receipt = true;
    let all = run(&server, send(message.clone()));
    assert!(all.sent.is_empty(), "a 500 on the flag is tried again, not held as sent: {:?}", all.sent);
    assert!(all.errors.iter().any(|e| e.contains("Couldn't send")), "{:?}", all.errors);
    assert!(server.state().sent.is_empty());
    server.state().fail_next.push(("PATCH".into(), 500, "ServiceUnavailable".into()));
    let mut went = Vec::new();
    let err = crate::graph::send_recording_at(&server.url(), TOKEN, &message, &Default::default(), &mut went).unwrap_err();
    assert!(!crate::graph::send_unsure(&err), "nothing was sent: {err:?}");
    assert!(went.is_empty() && server.state().sent.is_empty());
}

#[test]
fn a_bcc_copy_is_not_sent_when_its_delivery_receipt_cannot_be_set() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("PATCH".into(), 403, "ErrorAccessDenied".into()));
    let mut message = encrypted(&["zoe@example.org"], &["erin@example.org"], &[]);
    message.delivery_receipt = true;
    let all = run(&server, send(message));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert!(server.state().sent.is_empty(), "the copy went without the receipt");
}

#[test]
fn the_outbox_send_of_an_encrypted_message_asks_each_bcc_recipient_with_the_receipt_set() {
    let server = StandIn::start().unwrap();
    let mut message = encrypted(&["zoe@example.org"], &["erin@example.org"], &[]);
    message.delivery_receipt = true;
    let mut went = Vec::new();
    crate::graph::send_recording_at(&server.url(), TOKEN, &message, &Default::default(), &mut went).unwrap();
    assert_eq!(went, ["erin@example.org"]);
    assert_eq!(server.state().sent.len(), 2);
    assert_eq!(in_sent_items(&server), 1);
    let state = server.state();
    let sent_items = state.well_known("sentitems");
    let copy = state.mailbox.messages.values().find(|m| m.folder == sent_items).expect("filed");
    assert!(copy.delivery_receipt);
    assert!(copy.bcc.is_empty(), "{:?}", copy.bcc);
}

#[test]
fn two_bcc_recipients_leave_one_copy_in_sent_items() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org", "finn@example.org"], &[])));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(all.sent[0].blind_sent, ["erin@example.org", "finn@example.org"]);
    assert_eq!(server.state().sent.len(), 3, "a message for each of the two and the one for the rest");
    assert_eq!(in_sent_items(&server), 1, "one copy in Sent Items, not one a recipient");
}

#[test]
fn a_main_message_that_is_throttled_after_the_bcc_copies_is_not_sent_and_remembers_them() {
    let server = StandIn::start().unwrap();
    for _ in 0..8 {
        server.state().fail_next.push(("POST /v1.0/me/sendMail".into(), 429, "TooManyRequests".into()));
    }
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?}", all.sent);
    let went: Vec<&String> = all.sent.iter().flat_map(|d| &d.blind_sent).collect();
    assert_eq!(went, ["erin@example.org"], "{:?} {:?}", all.sent, all.errors);
}

#[test]
fn a_send_again_gives_those_who_had_theirs_nothing_more() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org", "finn@example.org"], &["erin@example.org"])));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(all.sent[0].blind_sent, ["finn@example.org"]);
    assert_eq!(server.state().sent.len(), 2);
    assert_eq!(in_sent_items(&server), 1);
}

#[test]
fn an_encrypted_message_to_bcc_recipients_alone_is_sent_and_filed_once() {
    let server = StandIn::start().unwrap();
    let all = run(&server, send(encrypted(&[], &["erin@example.org", "finn@example.org"], &[])));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(server.state().sent.len(), 2, "theirs, and nothing for nobody");
    assert_eq!(in_sent_items(&server), 1);
}

fn clear_draft(server: &StandIn) -> String {
    clear_draft_with_key(server).0
}

/// A draft the server has in the clear, and its change key.
fn clear_draft_with_key(server: &StandIn) -> (String, String) {
    let first = run(
        server,
        GraphMailRequest {
            drafts: vec![DraftUp { message: 5, marker: MARKER.into(), saves: 1, subject: Some("Plans".into()), ..Default::default() }],
            ..Default::default()
        },
    );
    let made = first.drafts.first().cloned().unwrap();
    // (Said with the Message-ID the server gave it, without its angle brackets, #1175.)
    let there = server.state().mailbox.messages.get(&made.id).unwrap().internet_id.clone();
    assert_eq!(format!("<{}>", made.message_id), there);
    (made.id, made.change_key)
}

fn drafts_in_drafts(server: &StandIn) -> usize {
    let state = server.state();
    let drafts = state.well_known("drafts");
    state.mailbox.messages.values().filter(|m| m.folder == drafts && m.draft).count()
}

#[test]
fn a_copy_whose_send_is_throttled_leaves_no_draft_behind_after_a_retry_and_is_sent_once() {
    let server = StandIn::start().unwrap();
    for _ in 0..8 {
        server.state().fail_next.push(("POST /v1.0/me/messages/*/send".into(), 429, "TooManyRequests".into()));
    }
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?}", all.sent);
    // (The mailbox is told to wait, so the delete of that draft waits too and may not come in this run:
    // the next try finds it by its Message-ID and takes it away, whatever this one managed.)
    assert!(drafts_in_drafts(&server) <= 1, "{:?}", all.errors);
    server.state().fail_next.clear();
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(drafts_in_drafts(&server), 0);
    assert_eq!(in_sent_items(&server), 1);
}

#[test]
fn a_draft_left_by_a_lost_answer_is_found_by_its_message_id_and_taken_away_by_the_next_try() {
    let server = StandIn::start().unwrap();
    server.state().lose_next.push("POST /v1.0/me/messages".into());
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?}", all.sent);
    assert_eq!(drafts_in_drafts(&server), 1, "made, and nobody knows it");
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent), "{:?} {:?}", all.sent, all.errors);
    assert_eq!(drafts_in_drafts(&server), 0);
    assert_eq!(server.state().sent.len(), 2, "theirs and the message itself, each once");
}

#[test]
fn the_one_shot_send_of_an_encrypted_message_files_one_copy_and_says_who_had_theirs() {
    let server = StandIn::start().unwrap();
    let mut went = Vec::new();
    let message = encrypted(&["zoe@example.org"], &["erin@example.org", "finn@example.org"], &[]);
    crate::graph::send_recording_at(&server.url(), TOKEN, &message, &Default::default(), &mut went).unwrap();
    assert_eq!(went, ["erin@example.org", "finn@example.org"]);
    assert_eq!(server.state().sent.len(), 3);
    assert_eq!(in_sent_items(&server), 1, "one copy in Sent Items, not one a recipient");
    // And stopped at the message itself: theirs are remembered.
    let server = StandIn::start().unwrap();
    for _ in 0..3 {
        server.state().fail_next.push(("POST /v1.0/me/sendMail".into(), 503, "TooManyRequests".into()));
    }
    let mut went = Vec::new();
    let stopped = crate::graph::send_recording_at(&server.url(), TOKEN, &message, &Default::default(), &mut went);
    assert!(stopped.is_err());
    assert_eq!(went, ["erin@example.org", "finn@example.org"]);
}

/// CodeRabbit on #1116: the one-shot send refused this account (403) for the first Bcc copy, before
/// anybody had theirs, says so as a refusal, so that the mail server gets its turn.
#[test]
fn the_one_shot_send_refused_at_the_first_copy_lets_the_mail_server_send_it() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("POST /v1.0/me/messages/*/send".into(), 403, "ErrorAccessDenied".into()));
    let message = encrypted(&["zoe@example.org"], &["erin@example.org"], &[]);
    let mut went = Vec::new();
    let refused = crate::graph::send_recording_at(&server.url(), TOKEN, &message, &Default::default(), &mut went);
    assert!(matches!(refused, Err(crate::NetError::Forbidden(_))), "{refused:?}");
    assert!(went.is_empty());
}

/// A draft in Drafts as a Bcc copy leaves it: our marker for those, a Message-ID `internet_id`.
fn bcc_draft(server: &StandIn, internet_id: &str, draft: bool) -> String {
    let id = clear_draft(server);
    let property = server.state().mailbox.messages.get(&id).map(|m| m.extended[0].0.clone()).unwrap();
    server.state().mailbox.update(&id, |m| {
        m.draft = draft;
        m.internet_id = internet_id.into();
        m.extended = vec![(property, "mailcraft-bcc-copy".into())];
    });
    id
}

fn sweep(server: &StandIn, keep: Vec<&str>) -> GraphMailResult {
    run(server, GraphMailRequest { bcc_keep: Some(keep.into_iter().map(String::from).collect()), ..Default::default() })
}

#[test]
fn a_bcc_copys_draft_whose_message_is_gone_from_the_outbox_is_taken_away_by_the_next_run() {
    let server = StandIn::start().unwrap();
    let orphan = bcc_draft(&server, "<rota.1-b2@example.org>", true);
    sweep(&server, Vec::new());
    let state = server.state();
    assert!(!state.mailbox.messages.contains_key(&orphan));
    assert_eq!(state.mailbox.purged.as_slice(), std::slice::from_ref(&orphan));
    // Checked a draft still where the list found it, in Drafts: one moved out since is not found
    // there, and is left alone (CodeRabbit on #1116).
    assert!(
        state.requests.iter().any(|r| r.method == "GET" && r.path.len() == 6 && r.path[3] == "drafts" && r.path[4] == "messages"),
        "{:?}",
        state.requests.iter().map(|r| r.target.clone()).collect::<Vec<_>>()
    );
}

/// CodeRabbit on #1116: a draft moved out of the folder it was listed in since is no draft to take
/// away, however its id is found.
#[test]
fn a_draft_moved_out_of_drafts_since_it_was_listed_is_left_alone() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    let drafts = server.state().well_known("drafts");
    let inbox = server.state().well_known("inbox");
    let graph = crate::graph::Graph::at(&server.url(), TOKEN).unwrap();
    assert!(super::drafts::still_a_draft(&graph, &id, &drafts).unwrap());
    server.state().mailbox.update(&id, |m| m.folder = inbox.clone());
    assert!(!super::drafts::still_a_draft(&graph, &id, &drafts).unwrap());
}

/// Review of #1116: the clear copy a save left in Drafts of a message since sent Encrypted is found
/// by its marker and taken away for good; the look says how many.
#[test]
fn a_clear_copy_is_found_by_its_marker_and_taken_away() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    let other = run(&server, GraphMailRequest { clear_copies: vec!["mailcraft-draft-ff-1".into()], ..Default::default() });
    assert_eq!(other.cleared, [ClearCopies { marker: "mailcraft-draft-ff-1".into(), ..Default::default() }]);
    assert!(server.state().mailbox.messages.contains_key(&id), "another marker's draft stays");
    // A marker of no shape this program makes isn't looked for, and is answered as looked for.
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into(), "it's 'odd'".into()], ..Default::default() });
    assert_eq!(
        all.cleared,
        [
            ClearCopies { marker: MARKER.into(), taken: vec![id.clone()], ..Default::default() },
            ClearCopies { marker: "it's 'odd'".into(), ..Default::default() }
        ],
        "{:?}",
        all.errors
    );
    let state = server.state();
    assert!(!state.mailbox.messages.contains_key(&id));
    // A plain delete (to Deleted Items), never beyond recovery: an edit made elsewhere can be had back.
    assert!(state.mailbox.purged.is_empty());
    assert!(state.requests.iter().any(|r| r.method == "DELETE" && r.path.last() == Some(&id)));
    let beyond_recovery = ["perm", "anentDelete"].concat();
    assert!(!state.requests.iter().any(|r| r.path.last().is_some_and(|p| *p == beyond_recovery)));
}

/// CodeRabbit on #1116: a Bcc copy's draft made with no id to send it by was not sent, and its
/// recipient is not taken for one who had theirs.
#[test]
fn a_copy_made_without_an_id_is_not_taken_for_sent() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("POST /v1.0/me/messages".into(), 201, "Made".into()));
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?}", all.sent);
    assert!(all.sent.iter().all(|d| d.blind_sent.is_empty()), "{:?}", all.sent);
    assert!(server.state().sent.is_empty());
}

#[test]
fn a_bcc_copys_draft_whose_message_is_still_in_the_outbox_is_kept() {
    let server = StandIn::start().unwrap();
    let waiting = bcc_draft(&server, "<rota.1-b2@example.org>", true);
    sweep(&server, vec!["rota.1@example.org"]);
    assert!(server.state().mailbox.messages.contains_key(&waiting));
}

#[test]
fn what_is_not_a_bcc_copys_draft_is_left_alone_by_that_run() {
    let server = StandIn::start().unwrap();
    // The marker's, but a Message-ID of no shape this program makes: not looked at.
    let other = bcc_draft(&server, "<rota.1@example.org>", true);
    // Of the shape, but no draft any more.
    let sent = bcc_draft(&server, "<rota.2-b1@example.org>", false);
    sweep(&server, Vec::new());
    let state = server.state();
    assert!(state.mailbox.messages.contains_key(&other) && state.mailbox.messages.contains_key(&sent));
    assert!(state.mailbox.purged.is_empty());
    // And a run that doesn't ask for the sweep makes none.
    drop(state);
    let orphan = bcc_draft(&server, "<rota.3-b1@example.org>", true);
    run(&server, GraphMailRequest::default());
    assert!(server.state().mailbox.messages.contains_key(&orphan));
}

#[test]
fn a_bcc_copys_draft_made_a_moment_ago_is_not_taken_for_one_left_behind() {
    let server = StandIn::start().unwrap();
    let fresh = bcc_draft(&server, "<rota.1-b2@example.org>", true);
    // (As this instant: the stand-in's clock is set to the present for it.)
    let now = mailcraft_time::now();
    server.state().mailbox.update(&fresh, |m| m.received = now);
    sweep(&server, Vec::new());
    assert!(server.state().mailbox.messages.contains_key(&fresh));
}

/// Review of #1116: a clear copy the server refuses to take away is counted, to be told.
#[test]
fn a_clear_copy_the_server_wont_take_away_is_counted() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    server.state().fail_next.push(("DELETE /v1.0/me/messages/*".into(), 403, "ErrorAccessDenied".into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), refused: 1, ..Default::default() }], "{:?}", all.errors);
    assert!(server.state().mailbox.messages.contains_key(&id));
}

/// CodeRabbit on #1116: a look for one marker that fails is no reason to leave the others.
#[test]
fn a_failed_look_for_one_clear_copy_leaves_the_others_looked_for() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages".into(), 400, "ErrorInvalidRequest".into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec!["mailcraft-draft-ff-1".into(), MARKER.into()], ..Default::default() });
    // (The one that failed is said as a look not finished, so that it waits behind the others, #2222.)
    assert_eq!(
        all.cleared,
        [
            ClearCopies { marker: "mailcraft-draft-ff-1".into(), unfinished: true, ..Default::default() },
            ClearCopies { marker: MARKER.into(), taken: vec![id.clone()], ..Default::default() }
        ],
        "{:?}",
        all.errors
    );
    assert!(!server.state().mailbox.messages.contains_key(&id));
}

/// CodeRabbit on #1116: an answer to the look that holds no list is no look made: nothing is said
/// of the marker (looked for again next run), and the copy stays to be found then.
#[test]
fn an_answer_with_no_list_is_no_look_made() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages".into(), 200, "nothing".into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), unfinished: true, ..Default::default() }]);
    assert!(server.state().mailbox.messages.contains_key(&id));
}

#[test]
fn a_bcc_recipient_with_no_encrypted_message_of_their_own_holds_the_send() {
    // (#2222: finn is on the Bcc line and has no copy made: the send is held, never sent to the
    // rest with finn silently left out.)
    let server = StandIn::start().unwrap();
    let mut message = encrypted(&["zoe@example.org"], &["erin@example.org", "finn@example.org"], &[]);
    message.blind_copies.retain(|c| c.address == "erin@example.org");
    let all = run(&server, send(message));
    assert!(matches!(all.sent.as_slice(), [d] if matches!(d.outcome, SendOutcome::Held { lost: false, .. })), "{:?} {:?}", all.sent, all.errors);
    assert!(server.state().sent.is_empty(), "nothing went");
}

/// #2222: a check of a found copy whose answer doesn't say whether it is a draft is no answer: the
/// look isn't finished, and the copy stays to be found next run.
#[test]
fn a_check_that_doesnt_say_draft_or_not_leaves_the_look_unfinished() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages/*".into(), 200, "nothing".into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), unfinished: true, ..Default::default() }], "{:?}", all.errors);
    assert!(server.state().mailbox.messages.contains_key(&id));
}

/// #2222: a draft listed with the marker but no id a request can name leaves the look unfinished.
#[test]
fn a_draft_listed_with_no_usable_id_leaves_the_look_unfinished() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    {
        let mut state = server.state();
        let mut m = state.mailbox.messages.remove(&id).unwrap();
        m.id = "no\\good".into();
        state.mailbox.messages.insert(m.id.clone(), m);
    }
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), unfinished: true, ..Default::default() }], "{:?}", all.errors);
}

/// #2222: a Bcc copy's draft made with an answer that says nothing of what was made (202) is not
/// taken for sent either.
#[test]
fn a_copy_made_with_an_accepted_answer_is_not_taken_for_sent() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("POST /v1.0/me/messages".into(), 202, "Made".into()));
    let all = run(&server, send(encrypted(&["zoe@example.org"], &["erin@example.org"], &[])));
    assert!(!all.sent.iter().any(|d| d.outcome == SendOutcome::Sent), "{:?}", all.sent);
    assert!(all.sent.iter().all(|d| d.blind_sent.is_empty()), "{:?}", all.sent);
    assert!(server.state().sent.is_empty());
}

/// CodeRabbit on #2236: a check that says it is a draft but not in which folder (the list said)
/// leaves the look unfinished: never taken for one moved out, its marker let go.
#[test]
fn a_check_that_doesnt_say_the_folder_leaves_the_look_unfinished() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages/*".into(), 200, r#"{"isDraft": true}"#.into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), unfinished: true, ..Default::default() }], "{:?}", all.errors);
    assert!(server.state().mailbox.messages.contains_key(&id));
}

/// CodeRabbit on #2236: a look cut short after it took a copy away still says it took it away.
#[test]
fn a_look_cut_short_still_says_what_it_took_away() {
    let server = StandIn::start().unwrap();
    let id = clear_draft(&server);
    {
        let mut state = server.state();
        let mut m = state.mailbox.messages.get(&id).cloned().unwrap();
        m.id = "zz-second".into();
        state.mailbox.messages.insert(m.id.clone(), m);
        state.fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages/zz-second".into(), 200, "nothing".into()));
    }
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(
        all.cleared,
        [ClearCopies { marker: MARKER.into(), taken: vec![id.clone()], unfinished: true, ..Default::default() }],
        "{:?}",
        all.errors
    );
    assert!(!server.state().mailbox.messages.contains_key(&id));
}

/// CodeRabbit on #2236: a message listed with the marker that doesn't say whether it is a draft
/// leaves the look unfinished (never taken for one that is no draft, its marker let go).
#[test]
fn a_listed_message_that_doesnt_say_draft_or_not_leaves_the_look_unfinished() {
    let server = StandIn::start().unwrap();
    server.state().fail_next.push(("GET /v1.0/me/mailFolders/drafts/messages".into(), 200, r#"{"value": [{"id": "abc"}]}"#.into()));
    let all = run(&server, GraphMailRequest { clear_copies: vec![MARKER.into()], ..Default::default() });
    assert_eq!(all.cleared, [ClearCopies { marker: MARKER.into(), unfinished: true, ..Default::default() }], "{:?}", all.errors);
}

/// #2425: a copy's age is judged by the server's clock when this computer's is ahead of it: a copy
/// another computer made five minutes ago by the server is not taken for one left behind.
#[test]
fn a_fast_clock_here_never_takes_a_fresh_copy_for_one_left_behind() {
    // 2020-01-01 00:00:00 UTC: this computer's clock is years ahead.
    const MADE: i64 = 1_577_836_800;
    let server = StandIn::start().unwrap();
    let fresh = bcc_draft(&server, "<rota.1-b2@example.org>", true);
    server.state().mailbox.update(&fresh, |m| m.received = MADE);
    server.state().date = Some("Wed, 01 Jan 2020 00:05:00 GMT".into());
    sweep(&server, Vec::new());
    assert!(server.state().mailbox.messages.contains_key(&fresh));
    // A quarter of an hour later by the server's clock, it is one left behind.
    server.state().date = Some("Wed, 01 Jan 2020 00:20:00 GMT".into());
    sweep(&server, Vec::new());
    assert!(!server.state().mailbox.messages.contains_key(&fresh));
}

/// #2425: a message whose Bcc recipients all had theirs in an earlier run that lost its answer has
/// nothing left to send, and the draft it was saved as is still taken away.
#[test]
fn nothing_left_to_send_still_takes_the_saved_draft_away() {
    let server = StandIn::start().unwrap();
    let drafts = server.state().well_known("drafts");
    let draft = server.state().mailbox.add(&drafts, "Rota", NOW);
    server.state().mailbox.update(&draft, |d| d.draft = true);
    let message = encrypted(&[], &["erin@example.org"], &["erin@example.org"]);
    let all = run(
        &server,
        GraphMailRequest {
            sends: vec![SendUp { message: 5, draft: None, mime: Some(message), discard: draft.clone(), ..Default::default() }],
            ..Default::default()
        },
    );
    assert!(matches!(all.sent.as_slice(), [d] if d.outcome == SendOutcome::Sent && d.draft_left.is_empty()), "{:?} {:?}", all.sent, all.errors);
    assert!(server.state().sent.is_empty(), "nothing sent again");
    assert!(!server.state().mailbox.messages.contains_key(&draft), "the saved draft is gone");
}

/// Encrypt on and nothing decided what it is encrypted to: held before anything reaches the server,
/// and so is the draft of it that was moved into the Outbox, whose body is its clear text.
#[test]
fn a_message_or_a_draft_to_be_encrypted_with_no_key_is_held_and_never_handed_over() {
    for draft in [false, true] {
        for delivery_receipt in [false, true] {
            let server = StandIn::start().unwrap();
            let clear = Message { encrypt_with: None, original: None, draft, delivery_receipt, ..*encrypted(&["zoe@example.org"], &[], &[]) };
            let all = run(&server, send(Box::new(clear.clone())));
            assert!(
                matches!(all.sent.as_slice(), [d] if matches!(&d.outcome, SendOutcome::Held { lost: false, why } if why == mailcraft_mime::NOT_ENCRYPTED)),
                "{draft}: {:?}",
                all.sent
            );
            assert!(crate::graph::send_recording_at(&server.url(), TOKEN, &clear, &Default::default(), &mut Vec::new()).is_err(), "{draft}");
            let state = server.state();
            assert!(state.sent.is_empty() && state.mailbox.messages.is_empty(), "{draft}: nothing reached the server");
        }
    }
}
