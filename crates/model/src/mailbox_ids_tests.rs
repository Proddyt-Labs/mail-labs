// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every item has a number of its own: none replaces another, whatever number it says it has and wherever
//! the counter is.

use std::sync::Arc;

use super::super::{Account, FolderKind, Mailbox, Queued};
use super::{MAX_ID, ROOM};
use crate::remote::{EventChange, EventChangeKind};
use crate::{CameFrom, Contact, Event, Id, Message, Task};

fn mailbox() -> (Mailbox, Id) {
    let mb = Mailbox::with_local_account("Ada", "ada@example.org");
    let inbox = mb.folder_of_kind(mb.accounts[0].id, FolderKind::Inbox).unwrap();
    (mb, inbox)
}

fn mail(subject: &str, id: Id, folder: Id) -> Message {
    Message { id, folder, subject: subject.into(), ..Default::default() }
}

/// An item that says it has a number nobody was given here, or one that is taken, takes another; one put
/// back has the number it had.
#[test]
fn an_item_is_added_under_a_number_given_here_or_a_new_one() {
    let (mut mb, inbox) = mailbox();
    let first = mb.add_message(mail("first", 0, inbox)).unwrap();
    for id in [first, inbox, MAX_ID - 1, MAX_ID, MAX_ID + 1, Id::MAX, mb.next_id, 0] {
        let before = mb.next_id;
        let given = mb.add_message(mail("m", id, inbox)).unwrap();
        let (c, t) = (mb.add_contact(Contact { id, ..Default::default() }), mb.add_task(Task { id, ..Default::default() }));
        let e = mb.add_event(Event { id, ..Default::default() }).unwrap();
        assert_eq!([given, c, t, e], [before, before + 1, before + 2, before + 3], "{id}");
    }
    assert_eq!(mb.message(first).unwrap().subject, "first");
    // (Nor does a counter that is behind give one that is taken.)
    let (next, n) = (mb.next_id, mb.messages.len());
    mb.next_id = first;
    assert!(mb.add_message(mail("m", 0, inbox)).unwrap() > first && mb.messages.len() == n + 1);
    mb.next_id = next + 1;
    mb.messages.remove(&first);
    assert_eq!(mb.add_message(mail("back", first, inbox)).unwrap(), first);
}

/// At the end of the numbers what can be refused is, and leaves the mailbox as it was; nothing else takes
/// the place of an item either. Opened again, it has room.
#[test]
fn at_the_end_of_the_numbers_nothing_is_replaced() {
    let (mut mb, inbox) = mailbox();
    let gone = mb.add_message(mail("gone", 0, inbox)).unwrap();
    mb.messages.remove(&gone);
    mb.next_id = MAX_ID;
    let last = mb.add_message(mail("last", 0, inbox)).unwrap();
    assert_eq!(last, MAX_ID);
    let was = mb.clone();
    for id in [0, last, MAX_ID + 1, Id::MAX] {
        assert!(mb.add_message(mail("more", id, inbox)).is_err());
        assert!(mb.add_event(Event { id, calendar: 77, ..Default::default() }).is_err());
        assert!(mb.add_folder(mb.accounts[0].id, None, "More").is_err());
        assert!(mb == was, "{id}");
    }
    let mut given: Vec<Id> = (0..3).map(|_| mb.add_contact(Contact::default())).collect();
    given.extend((0..3).map(|_| mb.add_task(Task::default())));
    given.extend([mb.add_account(Account { email: "bo@example.org".into(), ..Default::default() }), mb.alloc_id()]);
    let n = given.len();
    given.sort_unstable();
    given.dedup();
    assert!(given.len() == n && given.iter().all(|id| *id != 0 && *id < MAX_ID && *id != inbox), "{given:?}");
    assert!(mb.folders.iter().map(|f| f.id).collect::<std::collections::HashSet<_>>().len() == mb.folders.len());
    mb.repair();
    for n in 0..5 {
        mb.add_message(mail(&format!("after {n}"), 0, inbox)).unwrap();
    }
    assert_eq!(mb.messages.values().filter(|m| m.subject.starts_with("after")).count(), 5);
    assert!(mb.messages.values().any(|m| m.subject == "last"));
}

/// Where there is no room after the highest item, those above where the counter goes on take new numbers,
/// with what waits for them; what came with a file and what was made since are still told apart; and that
/// is done once.
#[test]
fn a_mailbox_without_room_is_numbered_once_and_keeps_what_waits() {
    for top in [MAX_ID - ROOM, MAX_ID - 9, MAX_ID - 4] {
        let (mut mb, inbox) = mailbox();
        let account = mb.accounts[0].id;
        mb.next_id = top;
        let theirs = mb.add_message(mail("theirs", 0, inbox)).unwrap();
        let came = mb.add_event(Event { title: "theirs".into(), ..Default::default() }).unwrap();
        mb.mail_from_file = Some((mb.next_id, CameFrom::Elsewhere));
        (mb.from_file.before, mb.from_file.events) = (mb.next_id, [came].into());
        let mine = mb.add_message(mail("mine", 0, inbox)).unwrap();
        let event = mb.add_event(Event { title: "mine".into(), ..Default::default() }).unwrap();
        mb.add_task(Task { title: "task".into(), message: Some(mine), ..Default::default() });
        for event in [came, event] {
            mb.event_changes.push(EventChange { account, kind: EventChangeKind::Create, event, ..Default::default() });
        }
        for message in [theirs, mine] {
            let marker = format!("m-{message}");
            mb.queued.push(Queued::PlaceMessage { account, message, marker, copy: false, from: None, tries: 0, stored: false });
        }
        let check = |mb: &Mailbox, what: &str| {
            let message = |s: &str| mb.messages.values().find(|m| m.subject == s).unwrap();
            let event = |s: &str| mb.events.values().find(|e| e.title == s).unwrap().id;
            assert!(mb.mail_came(message("theirs")) && !mb.mail_came(message("mine")), "{what}");
            assert!(mb.came_with_file(event("theirs")) && !mb.came_with_file(event("mine")), "{what}");
            assert!(mb.messages.iter().all(|(id, m)| *id == m.id) && mb.events.iter().all(|(id, e)| *id == e.id), "{what}");
            assert!(mb.next_id > mb.mapped_ids().max().unwrap() && mb.next_id < MAX_ID - ROOM, "{what}: {}", mb.next_id);
            assert_eq!(mb.tasks.values().next().unwrap().message, Some(message("mine").id), "{what}");
            assert!(mb.from_file.events.contains(&event("theirs")) && !mb.from_file.events.contains(&event("mine")), "{what}");
        };
        let waits = |mb: &Mailbox| {
            (
                mb.event_changes.iter().map(|c| c.event).collect::<Vec<_>>(),
                mb.queued
                    .iter()
                    .filter_map(|q| match q {
                        Queued::PlaceMessage { message, .. } => Some(*message),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
            )
        };
        // (Before the rest of `repair`, which drops what this account has no server for.)
        let mut numbered = mb.clone();
        numbered.repair();
        check(&numbered, &format!("{top}"));
        let (events, messages) = waits(&numbered);
        assert!(events.iter().all(|e| numbered.events.contains_key(e)) && messages.iter().all(|m| numbered.messages.contains_key(m)), "{top}");
        let once = numbered.clone();
        for _ in 0..3 {
            let id = numbered.add_message(mail("new", 0, inbox)).unwrap();
            numbered.messages.remove(&id);
            numbered.repair();
        }
        assert!(numbered.messages == once.messages && numbered.events == once.events, "{top}: once");
        check(&numbered, &format!("{top}, again"));
    }
}

/// A healthy mailbox goes on from where it was: the number of an item that is gone is never given again.
#[test]
fn a_mailbox_with_room_goes_on_from_where_it_was() {
    let (mut mb, inbox) = mailbox();
    for _ in 0..9 {
        let id = mb.add_message(mail("m", 0, inbox)).unwrap();
        mb.messages.remove(&id);
    }
    let next = mb.next_id;
    mb.repair();
    assert_eq!(mb.next_id, next);
    // (0 is no number: what has it gets one.)
    mb.messages.insert(0, Arc::new(mail("none", 0, inbox)));
    mb.contacts.insert(0, Arc::new(Contact::default()));
    mb.repair();
    assert!(mb.messages.contains_key(&next) && mb.contacts.contains_key(&(next + 1)) && mb.next_id == next + 2);
    let next = mb.next_id;
    mb.messages.insert(next + 5, Arc::new(mail("beyond", next + 5, inbox)));
    mb.repair();
    assert_eq!(mb.next_id, next + 6);
}

/// A reminder for when nobody replies, and a snooze, wait for mail that is newer than what was here: that
/// is the same mail after the mailbox was numbered anew, wherever they are kept.
#[test]
fn what_waits_for_newer_mail_still_does_in_a_mailbox_numbered_anew() {
    use crate::{FollowUp, KeptSnooze, PendingFollowUp, Snooze};
    let (mut mb, inbox) = mailbox();
    let account = mb.accounts[0].id;
    mb.next_id = MAX_ID - 9;
    let before = mb.add_message(mail("before", 0, inbox)).unwrap();
    let gone = mb.add_message(mail("gone", 0, inbox)).unwrap();
    mb.messages.remove(&gone);
    let follow_up = FollowUp { if_no_reply: true, ..FollowUp::new(9_000_000_000, true, gone) };
    let snooze = Snooze { until: 9_000_000_000, after_id: gone, from: inbox, ..Default::default() };
    mb.snooze_messages(&[before], snooze.until, "Snoozed").unwrap();
    let m = mb.message_mut(before).unwrap();
    (m.follow_up, m.snooze) = (Some(follow_up), Some(snooze));
    mb.follow_ups_pending.push(PendingFollowUp { account, message_id: "<a@example.org>".into(), follow_up, since: 0 });
    mb.accounts[0].snoozes_kept.push(KeptSnooze { message_id: "<b@example.org>".into(), snooze, ..Default::default() });
    let kept = Box::new(Message { follow_up: Some(follow_up), ..mail("kept", 0, inbox) });
    mb.queued.push(Queued::DeleteMessage { account, id: "k".into(), kept: Some(kept) });
    mb.add_message(mail("reply", 0, inbox)).unwrap();
    mb.repair();
    let id = |s: &str| mb.messages.values().find(|m| m.subject == s).unwrap().id;
    let (asked, reply) = (id("before"), id("reply"));
    assert!(reply < MAX_ID - ROOM, "numbered anew");
    let m = mb.message(asked).unwrap();
    let mut marks = vec![m.follow_up.unwrap().after_id, m.snooze.unwrap().after_id];
    marks.extend(mb.follow_ups_pending.iter().map(|f| f.follow_up.after_id));
    marks.extend(mb.accounts[0].snoozes_kept.iter().map(|k| k.snooze.after_id));
    marks.extend(mb.queued.iter().filter_map(|q| match q {
        Queued::DeleteMessage { kept: Some(m), .. } => m.follow_up.map(|f| f.after_id),
        _ => None,
    }));
    assert!(marks.len() >= 4 && marks.iter().all(|after| (asked..reply).contains(after)), "{marks:?}, {asked}, {reply}");
    let was = mb.clone();
    mb.repair();
    assert!(mb == was, "once");
}

/// An account added takes no number that something still waiting has of an account that is gone.
#[test]
fn a_new_account_is_none_that_the_mailbox_still_names() {
    use crate::{DavSaid, LocalTasks, Origin, Rule, RuleGone, TaskGone};
    let names: [(&str, fn(&mut Mailbox, Id)); 13] = [
        ("a deleted to-do", |mb, account| mb.task_gone.push(TaskGone { account, id: "t".into(), ..Default::default() })),
        ("a deleted rule", |mb, account| mb.rule_gone.push(RuleGone { account, id: "r".into(), ..Default::default() })),
        ("a rule deleted while made", |mb, account| {
            mb.rule_gone.push(RuleGone { made: Some(Box::new(Rule { account, ..Default::default() })), id: "r".into(), ..Default::default() })
        }),
        ("a rule", |mb, account| mb.rules.push(Rule { id: 3, account, ..Default::default() })),
        ("a reminder", |mb, account| mb.reminder_actions.push(crate::remote_reminders::ReminderAction { account, ..Default::default() })),
        ("what a server said", |mb, account| mb.dav_said.push(DavSaid { account, ..Default::default() })),
        ("shared lists", |mb, account| _ = mb.shared_task_lists.insert(account, Default::default())),
        ("where to-dos go", |mb, account| mb.local_tasks = LocalTasks::SendTo(account)),
        ("a copy to delete", |mb, account| mb.sent_copies_unwanted.push((account, "<a@example.org>".into(), 0))),
        ("a draft left", |mb, account| mb.sent_drafts_left.push((account, "a".into(), "b".into()))),
        ("a copy refused", |mb, account| mb.refused_copies.push((account, "a".into(), "b".into()))),
        ("an event", |mb, account| {
            mb.add_event(Event { origin: Origin { account, ..Default::default() }, ..Default::default() }).unwrap();
        }),
        ("a to-do", |mb, account| _ = mb.add_task(Task { origin: Origin { account, ..Default::default() }, ..Default::default() })),
    ];
    for (what, name) in names {
        let (mut mb, _) = mailbox();
        let account = mb.next_id + 1;
        name(&mut mb, account);
        let mut named = false;
        mb.each_named_id(&mut |id| named |= id == account);
        assert!(named, "{what}");
        mb.count_from_items();
        assert!(mb.add_account(Account { email: "bo@example.org".into(), ..Default::default() }) > account, "{what}");
    }
}

/// Every field with an id in it, of the mailbox and all it is made of, was looked at: is it an item's own
/// number, one [`Mailbox::each_named_id`] tells of, or harmless? A new one fails here until it is listed.
/// (Read off the source: an id is an `Id` there.)
#[test]
fn every_field_with_an_id_was_decided_on() {
    use std::collections::{BTreeMap, BTreeSet};
    let files = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().map(|f| f.unwrap().path());
    let sources = files.filter(|f| f.is_file() && !f.to_string_lossy().ends_with("_tests.rs"));
    let text: String = sources.map(|f| std::fs::read_to_string(f).unwrap()).collect();
    let words = |of: &str| of.split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty()).map(String::from).collect::<Vec<_>>();
    let mut types: BTreeMap<String, &str> = BTreeMap::new();
    for part in ["\npub struct ", "\npub enum ", "\npub type "].into_iter().flat_map(|word| text.split(word).skip(1)) {
        let line = part.lines().next().unwrap();
        types.insert(words(line).remove(0), if line.ends_with('{') { part.split("\n}").next().unwrap() } else { line });
    }
    let (mut seen, mut next, mut found) = (BTreeSet::new(), vec!["Mailbox".to_string()], BTreeSet::new());
    while let Some(name) = next.pop().filter(|n| types.contains_key(n)) {
        for of in types[&name].lines().filter(|l| !l.trim_start().starts_with("//")).map(words) {
            if of.iter().any(|w| w == "Id") {
                found.insert(format!("{name}.{}", of.iter().find(|w| *w != "pub").unwrap()));
            }
            next.extend(of.into_iter().filter(|w| types.contains_key(w) && seen.insert(w.clone())));
        }
    }
    let decided = [OWN, TOLD, HARMLESS].iter().flat_map(|l| l.split_whitespace()).map(String::from).collect();
    assert_eq!(found.symmetric_difference(&decided).collect::<Vec<_>>(), Vec::<&String>::new(), "look at it, then list it (or take it off)");
}

/// An item's own number.
const OWN: &str = "Account.id Calendar.id Contact.id ContactFolder.id Event.id Folder.id JournalEntry.id Message.id Note.id Rule.id
    SearchFavorite.id Task.id";
const TOLD: &str = "Account.archive_of Account.shared_of Account.snoozed_folder Action.CopyTo Action.MoveTo Answers.message
    Contact.folder Contact.moved_from ContactChange.account ContactChange.contact ContactChange.folder DavSaid.account Event.calendar
    EventChange.account EventChange.copy_account EventChange.event EventCheck.account EventCheck.copy_account EventCheck.event
    FollowUp.after_id FromFile.contacts FromFile.events FromFile.rules FromFile.tasks LocalTasks.SendTo MovingOut.account Mailbox.contact_place
    Mailbox.refused_copies Mailbox.sent_copies_unwanted Mailbox.sent_drafts_left Mailbox.task_place Message.original_placed
    Message.sent_kept_by Message.sent_moved_from Origin.account Pending.account Pending.message Pending.to PendingFollowUp.account
    Queued.CopyMessage Queued.account Queued.from Queued.message ReminderAction.account Rule.account RuleGone.account RuleWaiting.rule
    RulesWaiting.folder ServerMessage.refused_move SharedTaskLists.SharedTaskLists Snooze.after_id Snooze.from Task.message TaskGone.account";
/// Where an item lies, which is repaired as the mailbox is opened; the counter and the limits by it; lists of
/// what there is; what is kept for an account's categories, junk and Favorites; and what isn't saved.
const HARMLESS: &str = "Change.Change Chunk.Chunk Id.Id ClearMarker.account ContactFolder.account ContactFolder.parent Folder.account Folder.parent
    FromFile.before Mailbox.account_categories Mailbox.account_order Mailbox.categories_found Mailbox.category_renames
    Mailbox.category_sweeps Mailbox.category_writes Mailbox.contacts Mailbox.default_account_id Mailbox.events
    Mailbox.gone_with_folders Mailbox.journal Mailbox.junk_accounts Mailbox.local_categories Mailbox.mail_from_file
    Mailbox.moved_across Mailbox.next_id Mailbox.notes Mailbox.own_lists_began Mailbox.server_categories Mailbox.synced_categories
    Mailbox.tasks Mailbox.tasks_awaiting_message Message.account Message.folder Messages.chunks
    SearchFavorite.folder ServerFavorites.account ServerFavorites.folders";
