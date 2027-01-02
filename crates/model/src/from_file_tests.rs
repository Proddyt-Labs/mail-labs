// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a mailbox file had queued besides mail is held by item, kept with the mailbox, and let
//! go of whole. Synthetic addresses only.

use super::*;
use crate::contact_sync::ContactChange;
use crate::remote::EventCheck;
use crate::{Attendee, Keep, RuleGone, TaskGone};

/// A mailbox with one waiting change of each kind, and a finished move not seen yet.
fn queued() -> Mailbox {
    let mut mb = Mailbox::with_local_account("", "");
    let account = mb.add_account(crate::Account { email: "ada@example.org".into(), ..Default::default() });
    let to = vec![Attendee { address: Address::new("Bo", "bo@example.org"), ..Default::default() }];
    let meeting = mb.add_event(Event { title: "Budget".into(), attendees: to, ..Default::default() }).unwrap();
    mb.event_changes.push(EventChange { account, kind: EventChangeKind::Create, event: meeting, send: true, ..Default::default() });
    let copy = Event { title: "Moved".into(), origin: crate::Origin { account, id: "copy".into(), ..Default::default() }, ..Default::default() };
    mb.add_event(copy).unwrap();
    mb.event_checks.push(EventCheck { account, kind: EventChangeKind::Delete, event: 9_000, moved: "copy".into(), ..Default::default() });
    mb.contact_changes.push(ContactChange { account, contact: 9_001, ..Default::default() });
    let task = Task { title: "Buy".into(), origin: crate::Origin { account, ..Default::default() }, ..Default::default() };
    mb.add_task(task);
    mb.rules.push(Rule { id: 9_002, name: "Tidy".into(), account, keep: Keep::Server, ..Default::default() });
    mb.task_gone.push(TaskGone { account, id: "t".into(), ..Default::default() });
    mb.rule_gone.push(RuleGone { account, id: "r".into(), ..Default::default() });
    mb
}

#[test]
fn every_kind_of_waiting_change_is_held_and_let_go_of() {
    let mut mb = queued();
    let changes = (mb.event_changes.clone(), mb.contact_changes.clone());
    assert!(mb.held_from_file().is_empty(), "nothing until a file's mailbox is held");
    assert_eq!(mb.hold_changes_from_file(true, CameFrom::Elsewhere), 6);
    let held = mb.held_from_file();
    let kinds: Vec<(HeldKind, bool)> = held.iter().map(|h| (h.kind, h.deletes())).collect();
    use HeldKind::*;
    // (A rule first, which acts from then on; then what writes to people, and what deletes.)
    assert_eq!(kinds, [(Rule, false), (Rule, true), (Event, false), (Task, true), (Contact, false), (Task, false)]);
    assert_eq!((held[2].name.as_str(), held[2].to[0].email.as_str()), ("Budget", "bo@example.org"));
    // The copy a finished move left, and the original's id, whose deletion a download may ask for.
    let copy = mb.events.values().find(|e| e.title == "Moved").unwrap().id;
    assert!(mb.from_file.events.contains(&copy) && mb.from_file.events.contains(&9_000));
    assert_eq!((mb.event_changes.clone(), mb.contact_changes.clone()), changes, "held, not dropped");
    assert_eq!(mb.send_changes_from_file(), 6);
    assert!(!mb.from_file.mail && mb.from_file.events.is_empty() && mb.held_from_file().is_empty());
}

#[test]
fn what_is_held_is_held_in_the_file_too() {
    let mut mb = queued();
    let before = serde_json::to_value(&mb).unwrap();
    assert!(before.get("from_file").is_none() && before.get("fromFile").is_none(), "a mailbox that holds nothing is written as before");
    mb.hold_changes_from_file(true, CameFrom::Elsewhere);
    let again: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    assert_eq!(again.held_from_file(), mb.held_from_file());
    assert_eq!(again.from_file, mb.from_file);
}
