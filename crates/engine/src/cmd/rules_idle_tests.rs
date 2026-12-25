// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The rules' turn at every frame or wake ([`Session::rules_tick`]) checks again only the
//! messages of the chunks of the map of messages changed since rules waiting were last looked for
//! (#2142): a turn with nothing changed checks none. Whatever makes rules wait on a message, or
//! makes one whose rules wait here whole (mail taken in, a download, an undo, a change made
//! without a command or a new revision, another mailbox put in its place), the next turn still
//! finds it.

use std::sync::Arc;
use std::time::Duration;

use mailcraft_model::messages::CHUNK;
use mailcraft_model::sync::{GraphFetchResult, GraphFetched, GraphMailResult, GraphMessage, MessagePage, ServerMessage};
use mailcraft_model::{Address, FlagStatus, FolderKind, Id, RulesWaiting, ServerFolder};
use serde_json::json;

use super::account::apply_sync;
use super::graph_mail;
use super::rules_budget_tests::{arriving, filed, imap};
use crate::Session;

/// Whether a message here whole has rules waiting, looked for in every message.
fn waiting_whole(s: &Session) -> bool {
    s.mailbox.messages.values().any(|m| m.rules_waiting.is_some() && !m.partly_here())
}

/// A turn a period, until nothing here whole has rules waiting.
fn settle(s: &mut Session) {
    s.rule_period = Duration::ZERO;
    for _ in 0..4 {
        s.rules_tick();
    }
    assert!(!waiting_whole(s));
    assert!(!s.rules_still_waiting);
}

fn id_of(s: &Session, subject: &str) -> Id {
    s.mailbox.messages.values().find(|m| m.subject == subject).unwrap().id
}

/// With no rules waiting, a turn a period (the window's frames, the phone's wakes) checks no
/// message again once they have been checked.
#[test]
fn a_tick_with_no_rules_waiting_checks_no_message_again() {
    let (mut s, a) = imap();
    s.rule_period = Duration::ZERO;
    apply_sync(&mut s, arriving(a, "idle-a", 2..=6)).unwrap();
    assert_eq!(filed(&s, a), (5, 0));
    s.rules_tick();
    let checks = s.rules_due_checks();
    assert!(checks > 0, "the messages were checked once");
    for _ in 0..10 {
        assert!(s.rules_tick().is_empty());
    }
    assert_eq!(s.rules_due_checks(), checks, "no message checked again");
    assert!(!s.rules_still_waiting);
}

/// A change to one message has only the messages of its chunk of the map of messages checked
/// again, not the whole mailbox.
#[test]
fn a_change_has_only_the_messages_near_it_checked_again() {
    let (mut s, a) = imap();
    s.rule_period = Duration::ZERO;
    apply_sync(&mut s, arriving(a, "near-a", 2..=4)).unwrap();
    // (The next ones get ids of a later chunk.)
    for _ in 0..CHUNK {
        s.mailbox.alloc_id();
    }
    apply_sync(&mut s, arriving(a, "near-b", 5..=7)).unwrap();
    let last = id_of(&s, "Statement 7");
    assert_ne!(id_of(&s, "Statement 2") / CHUNK, last / CHUNK);
    s.rules_tick();
    let checks = s.rules_due_checks();
    s.run("mail.pin", &json!({"ids": [last], "value": true})).unwrap();
    s.rules_tick();
    let near = s.mailbox.messages.keys().filter(|id| **id / CHUNK == last / CHUNK).count() as u64;
    assert!(near < s.mailbox.messages.len() as u64);
    assert_eq!(s.rules_due_checks() - checks, near, "the chunk the pin changed, and no other");
}

/// Mail taken in after a turn that found nothing, whose body doesn't fit in what is left of the
/// period, has its rules' turn at the next one.
#[test]
fn mail_whose_rules_wait_after_an_idle_tick_has_its_turn() {
    let (mut s, a) = imap();
    s.rule_period = Duration::ZERO;
    apply_sync(&mut s, arriving(a, "idle-b", 2..=3)).unwrap();
    s.rules_tick();
    s.rules_tick();
    // (The first body of a period is read whatever it costs, the next one waits.)
    s.rule_work = 1;
    apply_sync(&mut s, arriving(a, "idle-c", 4..=5)).unwrap();
    assert_eq!(filed(&s, a), (3, 1));
    assert!(s.rules_still_waiting);
    s.rules_tick();
    assert_eq!(filed(&s, a), (4, 0));
    assert!(!s.rules_still_waiting);
}

const ME: &str = "ada@example.org";

/// What a Microsoft account's server lists of a new message: no text.
fn listed(id: &str) -> GraphMessage {
    GraphMessage {
        server: ServerMessage { id: id.into(), folder: "F-in".into(), size: 1_200, change_key: "CK1".into(), ..Default::default() },
        message_id: format!("{id}@example.org"),
        subject: "Plan".into(),
        from: Address::new("Zoe Park", "zoe@example.org"),
        to: vec![Address::new("Ada", ME)],
        sent: 1_000,
        received: 1_060,
        ..Default::default()
    }
}

/// The whole message, as a download brings it: HTML that speaks of an invoice.
fn whole(id: &str) -> GraphFetched {
    let mime = format!(
        "From: Zoe Park <zoe@example.org>\r\nTo: Ada <{ME}>\r\nSubject: Plan\r\nMessage-ID: <{id}@example.org>\r\nContent-Type: text/html\r\n\r\n<p>The invoice for May.</p>\r\n"
    );
    GraphFetched { id: id.into(), mime: mime.into_bytes() }
}

/// Listed mail, whose rules wait for it to be here whole, isn't due while it isn't: once a
/// download brings it, whole, what the download had no time to read has its turn at the next tick.
#[test]
fn mail_downloaded_after_an_idle_tick_has_its_rules_turn() {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": ME, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(ServerFolder { id: "F-in".into(), caught_up: true, ..Default::default() });
    let rule =
        json!({"name": "Invoices", "server": false, "conditions": [{"type": "bodyContains", "value": "invoice"}], "actions": [{"type": "flag"}]});
    s.run("rules.add", &rule).unwrap();
    s.rule_period = Duration::ZERO;
    let page = MessagePage { folder: "F-in".into(), messages: vec![listed("N1"), listed("N2")], ..Default::default() };
    graph_mail::apply_graph_mail(&mut s, GraphMailResult { account, email: ME.into(), pages: vec![page], partial: true, ..Default::default() })
        .unwrap();
    let mail =
        |s: &Session| s.mailbox.messages.values().filter(|m| m.subject == "Plan").map(|m| (m.flag, m.rules_waiting.is_some())).collect::<Vec<_>>();
    assert_eq!(mail(&s), vec![(FlagStatus::None, true); 2]);
    s.rules_tick();
    assert!(!s.rules_still_waiting, "not here whole");
    s.rule_work = 1;
    let fetched = vec![whole("N1"), whole("N2")];
    graph_mail::apply_graph_fetch(&mut s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
    assert_eq!(mail(&s), vec![(FlagStatus::Flagged, false), (FlagStatus::None, true)]);
    assert!(s.rules_still_waiting);
    s.rules_tick();
    assert_eq!(mail(&s), vec![(FlagStatus::Flagged, false); 2]);
    settle(&mut s);
}

/// The owner's change and its undo, while rules wait and after they ran: whatever the undo puts
/// back, the next tick finds what waits in it.
#[test]
fn rules_that_wait_have_their_turn_around_an_undo() {
    let (mut s, a) = imap();
    (s.rule_work, s.rule_period) = (1, Duration::from_secs(3600));
    apply_sync(&mut s, arriving(a, "undo-a", 2..=3)).unwrap();
    assert_eq!(filed(&s, a), (1, 1));
    let other = id_of(&s, "Statement 2");
    s.run("mail.pin", &json!({"ids": [other], "value": true})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    s.rule_period = Duration::ZERO;
    s.rules_tick();
    assert_eq!(filed(&s, a), (2, 0));
    // The rules ran after the change: undone now, it may put back the mail as it was before them.
    s.run("edit.redo", &json!({})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    settle(&mut s);
}

/// A host's own change, made without a command or a new revision: rules made to wait on one
/// message, then another whose rules wait made whole. Each has its turn at the next tick.
#[test]
fn rules_made_to_wait_without_a_new_revision_have_their_turn() {
    let (mut s, a) = imap();
    let rules = std::mem::take(&mut s.mailbox.rules);
    apply_sync(&mut s, arriving(a, "norev", 2..=3)).unwrap();
    s.mailbox.rules = rules;
    s.rule_period = Duration::ZERO;
    s.rules_tick();
    assert_eq!(filed(&s, a), (0, 0));
    assert!(!s.rules_still_waiting);
    let wait = |s: &mut Session, subject: &str, unfetched: bool| {
        let id = id_of(s, subject);
        let m = Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap());
        m.rules_waiting = Some(Box::new(RulesWaiting { folder: m.folder, deferred: true, ..Default::default() }));
        m.unfetched = unfetched;
        id
    };
    let rev = s.rev();
    wait(&mut s, "Statement 2", false);
    let later = wait(&mut s, "Statement 3", true);
    assert_eq!(s.rev(), rev);
    s.rules_tick();
    assert_eq!(filed(&s, a), (1, 1));
    assert!(!s.rules_still_waiting, "the other isn't here whole");
    let rev = s.rev();
    Arc::make_mut(s.mailbox.messages.get_mut(&later).unwrap()).unfetched = false;
    assert_eq!(s.rev(), rev);
    s.rules_tick();
    assert_eq!(filed(&s, a), (2, 0));
    settle(&mut s);
}

/// Another mailbox put in the place of one whose rules a tick found nothing waiting for, with the
/// same ids: what waits in it has its turn.
#[test]
fn rules_waiting_in_a_mailbox_put_in_its_place_have_their_turn() {
    let (mut s, a) = imap();
    s.rule_period = Duration::ZERO;
    apply_sync(&mut s, arriving(a, "swap-a", 2..=3)).unwrap();
    s.rules_tick();
    assert_eq!(filed(&s, a), (2, 0));
    let (mut other, b) = imap();
    (other.rule_work, other.rule_period) = (1, Duration::from_secs(3600));
    apply_sync(&mut other, arriving(b, "swap-b", 2..=3)).unwrap();
    assert_eq!(filed(&other, b), (1, 1));
    s.replace_mailbox(other.mailbox.clone(), None);
    s.rules_tick();
    assert_eq!(filed(&s, b), (2, 0));
    settle(&mut s);
}
