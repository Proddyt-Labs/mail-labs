// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The groups of new-mail notifications (#3401): one for each account, told again in place with
//! the total, a message read leaves, an empty group goes, and the privacy switch says nothing
//! of the mail. Every address and message is invented.

use mailcraft_engine::Session;
use mailcraft_engine::arrivals::Arrival;
use mailcraft_model::{FolderKind, Message};
use serde_json::json;

use crate::notices::Notices;
use crate::{Event, NotificationRecord};

/// Two accounts, each with an Inbox; the ids of their Inboxes.
fn two_accounts() -> (Session, [(u64, u64); 2]) {
    let mut s = Session::empty();
    let mut out = [(0, 0); 2];
    for (n, email) in ["one@example.org", "two@example.org"].iter().enumerate() {
        let account = s.run("account.add", &json!({"email": email, "kind": "local"})).unwrap()["id"].as_u64().unwrap();
        out[n] = (account, s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap());
    }
    (s, out)
}

/// `n` unread messages in the Inbox, as arrivals.
fn arrive(s: &mut Session, (account, inbox): (u64, u64), n: usize, tag: &str) -> Vec<Arrival> {
    (0..n)
        .map(|i| {
            let m = Message { account, folder: inbox, subject: format!("{tag} {i}"), ..Message::default() };
            let id = s.mailbox.add_message(m).unwrap();
            Arrival { message: id, account, folder: inbox, sender: "Ada Lovelace".into(), subject: format!("{tag} {i}"), rule: false }
        })
        .collect()
}

fn told(events: &[Event]) -> Vec<NotificationRecord> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Notification { notification } => Some(notification.clone()),
            _ => None,
        })
        .collect()
}

fn summaries(events: &[Event]) -> Vec<NotificationRecord> {
    told(events).into_iter().filter(|n| n.group.as_ref().is_some_and(|g| g.summary)).collect()
}

fn cancelled(events: &[Event]) -> Vec<(u64, Option<u64>)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::NoticeCancelled { account, message } => Some((*account, *message)),
            _ => None,
        })
        .collect()
}

#[test]
fn three_rounds_of_many_messages_are_one_group_with_the_total() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let mut last = Vec::new();
    for round in 0..3 {
        let found = arrive(&mut s, one, 5, &format!("round {round}"));
        last = summaries(&notices.add(&s, &found, false));
        assert_eq!(last.len(), 1, "one summary for the round");
    }
    assert_eq!(last[0].key, one.0, "the same notification each round, so the app updates it");
    assert_eq!(last[0].body, "15 new messages");
    assert_eq!(last[0].title, "one@example.org");
    // The same messages told of again are not counted again.
    let again = arrive(&mut s, one, 0, "none");
    assert!(again.is_empty());
}

#[test]
fn only_the_newest_few_have_a_notification_of_their_own_and_the_rest_are_taken_away() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 5, "a");
    let first = notices.add(&s, &found, false);
    let own: Vec<_> = told(&first).into_iter().filter(|n| n.message.is_some()).collect();
    assert_eq!(own.len(), 3, "{first:?}");
    assert!(own.iter().all(|n| !n.group.as_ref().unwrap().summary && !n.group.as_ref().unwrap().quiet));
    let found = arrive(&mut s, one, 2, "b");
    let second = notices.add(&s, &found, false);
    assert_eq!(cancelled(&second).len(), 2, "two of the older three make room: {second:?}");
    assert!(summaries(&second)[0].group.as_ref().unwrap().quiet, "the summary's update does not sound; the new ones do");
    assert_eq!(summaries(&second)[0].body, "7 new messages");
    // The same arrivals again change nothing.
    assert_eq!(told(&notices.add(&s, &found, false)).len(), 0);
}

#[test]
fn two_accounts_have_a_group_each() {
    let (mut s, [one, two]) = two_accounts();
    let mut notices = Notices::default();
    let mut found = arrive(&mut s, one, 4, "a");
    found.extend(arrive(&mut s, two, 6, "b"));
    let sums = summaries(&notices.add(&s, &found, false));
    assert_eq!(sums.len(), 2);
    assert_eq!((sums[0].key, sums[0].body.as_str()), (one.0, "4 new messages"));
    assert_eq!((sums[1].key, sums[1].body.as_str()), (two.0, "6 new messages"));
    assert_ne!(sums[0].title, sums[1].title);
}

#[test]
fn a_message_read_leaves_and_the_last_one_takes_the_group_away() {
    let (mut s, [one, two]) = two_accounts();
    let mut notices = Notices::default();
    let mut found = arrive(&mut s, one, 2, "a");
    found.extend(arrive(&mut s, two, 1, "b"));
    notices.add(&s, &found, false);
    assert!(notices.settle(&s, false).is_empty(), "nothing changed, nothing is said");
    s.run("mail.markRead", &json!({"ids": [found[0].message]})).unwrap();
    let after = notices.settle(&s, false);
    assert_eq!(cancelled(&after), vec![(one.0, Some(found[0].message))]);
    assert_eq!(summaries(&after)[0].body, "1 new message");
    assert!(summaries(&after)[0].group.as_ref().unwrap().quiet);
    // Deleted, here or elsewhere (the mailbox no longer has it): the group is gone, the other account's stays.
    s.run("mail.delete", &json!({"ids": [found[1].message]})).unwrap();
    let after = notices.settle(&s, false);
    assert!(cancelled(&after).contains(&(one.0, None)), "{after:?}");
    assert!(!cancelled(&after).contains(&(two.0, None)));
    assert!(summaries(&after).is_empty());
}

#[test]
fn a_message_moved_out_of_its_folder_leaves() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 2, "a");
    notices.add(&s, &found, false);
    let archive = s.mailbox.folder_of_kind(one.0, FolderKind::Archive).unwrap();
    s.run("mail.move", &json!({"ids": [found[0].message], "folder": archive})).unwrap();
    let after = notices.settle(&s, false);
    assert_eq!(summaries(&after)[0].body, "1 new message");
}

#[test]
fn a_flood_is_capped_and_counted() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 260, "flood");
    let events = notices.add(&s, &found, false);
    assert_eq!(told(&events).iter().filter(|n| n.message.is_some()).count(), 3);
    assert_eq!(summaries(&events)[0].body, "260 new messages");
    let state = summaries(&events)[0].group.as_ref().unwrap().state.clone();
    assert!(state.len() < 256 * 1024, "{}", state.len());
}

#[test]
fn a_restart_gives_the_group_back_and_nothing_is_counted_twice() {
    let (mut s, [one, _]) = two_accounts();
    let mut first = Notices::default();
    let found = arrive(&mut s, one, 4, "a");
    let state = summaries(&first.add(&s, &found, false))[0].group.as_ref().unwrap().state.clone();
    // A new process: the app gives back what the summary carried; one message was read meanwhile.
    s.run("mail.markRead", &json!({"ids": [found[0].message]})).unwrap();
    let mut second = Notices::default();
    second.resume(one.0, &state);
    second.resume(one.0, "garbage");
    let after = second.settle(&s, false);
    assert_eq!(summaries(&after)[0].body, "3 new messages");
    // The same arrivals told of again after the restart are not counted twice.
    assert!(summaries(&second.add(&s, &found[1..], false)).is_empty());
    // A state that is not one is nothing.
    let mut third = Notices::default();
    third.resume(one.0, "x|1.2");
    third.resume(one.0, &"9".repeat(300_000));
    assert!(third.settle(&s, false).is_empty());
}

#[test]
fn mail_that_comes_before_the_group_is_given_back_joins_it() {
    let (mut s, [one, _]) = two_accounts();
    let old = arrive(&mut s, one, 4, "before");
    let state = summaries(&Notices::default().add(&s, &old, false))[0].group.as_ref().unwrap().state.clone();
    // A new process tells of mail before the app gave the old group back.
    let mut second = Notices::default();
    let new = arrive(&mut s, one, 2, "after");
    assert_eq!(summaries(&second.add(&s, &new, false))[0].body, "2 new messages");
    // Of the five with a notification the newest three keep it.
    assert_eq!(second.resume(one.0, &state).len(), 2);
    let told = summaries(&second.settle(&s, false));
    assert_eq!((told[0].body.as_str(), told[0].group.as_ref().unwrap().quiet), ("6 new messages", true));
    // Given back once more (its own state now), it is the same.
    second.resume(one.0, &told[0].group.as_ref().unwrap().state);
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "6 new messages");
    // Read, the old ones leave it, with the notifications they had.
    let ids: Vec<u64> = old.iter().map(|a| a.message).collect();
    s.run("mail.markRead", &json!({"ids": ids})).unwrap();
    let after = second.settle(&s, false);
    assert_eq!(summaries(&after)[0].body, "2 new messages");
    assert_eq!(after.iter().filter(|e| matches!(e, Event::NoticeCancelled { message: Some(_), .. })).count(), 1);
}

#[test]
fn the_privacy_switch_says_new_mail_and_nothing_else_in_the_group_too() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 5, "Secret plan");
    let events = notices.add(&s, &found, true);
    let all = told(&events);
    assert_eq!(all.len(), 1, "{events:?}");
    assert_eq!((all[0].title.as_str(), all[0].body.as_str(), all[0].message), ("New mail", "", None));
    assert!(!all[0].group.as_ref().unwrap().quiet);
    let text = format!("{all:?}");
    assert!(!text.contains("Ada") && !text.contains("Secret") && !text.contains("example.org") && !text.contains('5'), "{text}");
    s.run("mail.markRead", &json!({"ids": [found[0].message]})).unwrap();
    let again = told(&notices.settle(&s, true));
    assert_eq!((again[0].title.as_str(), again[0].body.as_str()), ("New mail", ""));
    assert!(again[0].group.as_ref().unwrap().quiet);
}

#[test]
fn a_group_stays_clear_of_a_messages_own_notification() {
    // The summary's number is the account's, told under a tag of its own by the app; a message's
    // own is its id. Both are told as the records say, and neither is reused for the other.
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 2, "a");
    let all = told(&notices.add(&s, &found, false));
    assert!(all.iter().filter(|n| n.group.as_ref().is_some_and(|g| g.summary)).all(|n| n.message.is_none()));
    assert!(all.iter().filter(|n| n.message.is_some()).all(|n| n.key == n.message.as_ref().unwrap().id));
}

#[test]
fn a_message_swept_away_is_not_counted_and_the_last_one_takes_the_group() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 2, "a");
    notices.add(&s, &found, false);
    let after = notices.dismiss(&s, one.0, found[0].message, false);
    assert_eq!(summaries(&after)[0].body, "1 new message");
    assert!(notices.dismiss(&s, one.0, found[0].message, false).is_empty(), "not twice");
    let last = notices.dismiss(&s, one.0, found[1].message, false);
    assert_eq!(cancelled(&last), vec![(one.0, None)]);
}

#[test]
fn every_message_of_a_large_group_is_followed() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 260, "flood");
    notices.add(&s, &found, false);
    // The newest 200 are read: the older ones are still counted, and go one by one.
    let newest: Vec<u64> = found[60..].iter().map(|a| a.message).collect();
    s.run("mail.markRead", &json!({"ids": newest})).unwrap();
    assert_eq!(summaries(&notices.settle(&s, false))[0].body, "60 new messages");
    assert_eq!(summaries(&notices.dismiss(&s, one.0, found[0].message, false))[0].body, "59 new messages");
    let rest: Vec<u64> = found[1..60].iter().map(|a| a.message).collect();
    s.run("mail.markRead", &json!({"ids": rest})).unwrap();
    assert!(matches!(notices.settle(&s, false)[..], [Event::NoticeCancelled { message: None, .. }]));
}

#[test]
fn a_group_given_back_to_a_large_one_loses_no_message() {
    let (mut s, [one, _]) = two_accounts();
    let old = arrive(&mut s, one, 3, "before");
    let state = summaries(&Notices::default().add(&s, &old, false))[0].group.as_ref().unwrap().state.clone();
    let mut second = Notices::default();
    let new = arrive(&mut s, one, 200, "after");
    second.add(&s, &new, false);
    // Of both, the newest three keep a notification: those from before go.
    let gone: Vec<_> = second
        .resume(one.0, &state)
        .iter()
        .filter_map(|e| match e {
            Event::NoticeCancelled { message, .. } => *message,
            _ => None,
        })
        .collect();
    assert_eq!(gone, old.iter().map(|a| a.message).collect::<Vec<_>>());
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "203 new messages");
    s.run("mail.markRead", &json!({"ids": [old[0].message]})).unwrap();
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "202 new messages");
}

#[test]
fn a_large_group_is_given_back_whole_after_a_restart() {
    let (mut s, [one, _]) = two_accounts();
    let found = arrive(&mut s, one, 5_000, "flood");
    let state = summaries(&Notices::default().add(&s, &found, false))[0].group.as_ref().unwrap().state.clone();
    let mut second = Notices::default();
    second.resume(one.0, &state);
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "5000 new messages");
    s.run("mail.markRead", &json!({"ids": [found.last().unwrap().message]})).unwrap();
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "4999 new messages");
    // The oldest too is still followed.
    s.run("mail.markRead", &json!({"ids": [found[0].message]})).unwrap();
    assert_eq!(summaries(&second.settle(&s, false))[0].body, "4998 new messages");
}

#[test]
fn a_state_beyond_its_limit_keeps_the_newest_and_is_never_read_back_larger() {
    let (mut s, [one, _]) = two_accounts();
    let found = arrive(&mut s, one, 40_000, "flood");
    let state = summaries(&Notices::default().add(&s, &found, false))[0].group.as_ref().unwrap().state.clone();
    assert!(state.len() <= 256 * 1024, "{}", state.len());
    let mut second = Notices::default();
    second.resume(one.0, &state);
    let last = found.last().unwrap().message;
    s.run("mail.markRead", &json!({"ids": [last]})).unwrap();
    assert!(second.settle(&s, false).iter().any(|e| matches!(e, Event::NoticeCancelled { message: Some(m), .. } if *m == last)));
}

#[test]
fn a_swipe_of_a_summary_leaves_the_mail_that_came_after_it() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let first = arrive(&mut s, one, 3, "a");
    let swiped = summaries(&notices.add(&s, &first, false))[0].group.as_ref().unwrap().state.clone();
    // More mail came, and the swipe reaches the core only now.
    let later = arrive(&mut s, one, 2, "b");
    notices.add(&s, &later, false);
    let after = notices.forget(&s, one.0, &swiped, false);
    let told = summaries(&after);
    assert_eq!((told[0].body.as_str(), told[0].group.as_ref().unwrap().quiet), ("2 new messages", true));
    assert!(cancelled(&after).is_empty(), "{after:?}");
    // A swipe of what it stood for again changes nothing; the rest is still followed.
    assert!(notices.forget(&s, one.0, &swiped, false).is_empty());
    s.run("mail.markRead", &json!({"ids": [later[0].message, later[1].message]})).unwrap();
    assert_eq!(cancelled(&notices.settle(&s, false)).last(), Some(&(one.0, None)));
}

#[test]
fn a_swipe_of_all_a_group_says_nothing_and_forgets_it() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 3, "a");
    let state = summaries(&notices.add(&s, &found, false))[0].group.as_ref().unwrap().state.clone();
    assert!(notices.forget(&s, one.0, &state, false).is_empty());
    assert!(notices.settle(&s, false).is_empty());
    // Mail told of again after a swipe is counted again; garbage swipes nothing.
    assert!(notices.forget(&s, one.0, "garbage", false).is_empty());
}

#[test]
fn a_group_given_back_is_told_again_so_children_without_a_summary_are_adopted() {
    let (mut s, [one, _]) = two_accounts();
    let found = arrive(&mut s, one, 2, "a");
    let state = summaries(&Notices::default().add(&s, &found, false))[0].group.as_ref().unwrap().state.clone();
    let mut second = Notices::default();
    second.resume(one.0, &state);
    let told = summaries(&second.settle(&s, false));
    assert_eq!((told.len(), told[0].body.as_str(), told[0].group.as_ref().unwrap().quiet), (1, "2 new messages", true));
    assert!(second.settle(&s, false).is_empty(), "once");
}

#[test]
fn every_notification_of_a_round_carries_the_whole_group_before_it_is_shown() {
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 5, "a");
    let events = notices.add(&s, &found, false);
    let all = told(&events);
    let summary_state = summaries(&events)[0].group.as_ref().unwrap().state.clone();
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|n| n.group.as_ref().unwrap().state == summary_state));
}

#[test]
fn a_flood_of_notifications_never_costs_the_end_of_one() {
    use crate::fake_tests::block_on;
    use crate::queue::{MOST_QUEUED, Queue, Shed, Weight};
    let (mut s, [one, _]) = two_accounts();
    let mut notices = Notices::default();
    let found = arrive(&mut s, one, 2, "a");
    let queue = Queue::<Event>::new();
    for e in notices.add(&s, &found, false) {
        queue.push(e);
    }
    let cancel = Event::NoticeCancelled { account: one.0, message: Some(found[0].message) };
    assert_eq!(cancel.weight(), Weight::Actionable);
    queue.push(cancel.clone());
    // More than the queue holds come after it, one by one, each told by the core.
    let more = arrive(&mut s, one, MOST_QUEUED + 100, "flood");
    for a in &more {
        // (Notifications only: more than the queue holds of cancellations is another matter, bounded by the queue.)
        for e in notices.add(&s, std::slice::from_ref(a), false).into_iter().filter(|e| matches!(e, Event::Notification { .. })) {
            queue.push(e);
        }
    }
    let kept: Vec<Event> = (0..queue.len()).filter_map(|_| block_on(queue.next())).collect();
    assert!(kept.len() <= MOST_QUEUED);
    assert!(kept.contains(&cancel), "the end of a notification was shed");
}
