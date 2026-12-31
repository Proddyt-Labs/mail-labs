// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snooze (#949) on a mailbox kept on this computer: snoozing, the return at the Return time (also
//! after MailCraft was closed past it), the early return on a reply, the snooze called off by a
//! move, Return now, the undo steps, a source folder that is gone, and hostile parameters. The
//! servers' side is in `snooze_servers_tests`.

use mailcraft_model::{FolderKind, Id, Mailbox, Message};
use serde_json::{Value, json};

use super::snooze;
use crate::agent::{Class, Verdict, check};
use crate::{Clock, Session};

const NOON: i64 = 1_800_000_000;

struct World {
    s: Session,
    account: Id,
    inbox: Id,
    a: Id,
    b: Id,
}

fn at(s: &mut Session, now: i64) {
    s.clock = Clock { now: Some(now), offset: Some(0), zone: None };
}

fn world() -> World {
    let mut s = Session::new(Mailbox::with_local_account("Ann", "ann@example.org"));
    at(&mut s, NOON);
    let account = s.mailbox.accounts[0].id;
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let mut add = |subject: &str, id: &str| {
        let m = Message {
            account,
            folder: inbox,
            subject: subject.into(),
            message_id: id.into(),
            read: true,
            received: NOON - 5_000,
            ..Default::default()
        };
        s.mailbox.add_message(m).unwrap()
    };
    let (a, b) = (add("Kickoff", "a@example.org"), add("Budget", "b@example.org"));
    World { s, account, inbox, a, b }
}

fn folder_of(s: &Session, id: Id) -> Id {
    s.mailbox.message(id).unwrap().folder
}

#[test]
fn snoozing_moves_the_message_into_a_snoozed_folder_named_in_the_interface_language() {
    let mut w = world();
    let r = w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 3_600})).unwrap();
    assert_eq!(r["snoozed"], 1);
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    assert_eq!(folder_of(&w.s, w.a), snoozed);
    assert_eq!(w.s.mailbox.folder(snoozed).unwrap().name, "Snoozed");
    let z = w.s.mailbox.message(w.a).unwrap().snooze.unwrap();
    assert_eq!((z.until, z.from, z.returned), (NOON + 3_600, w.inbox, None));
    // The other stays; a second snooze uses the same folder.
    assert_eq!(folder_of(&w.s, w.b), w.inbox);
    w.s.run("mail.snooze", &json!({"ids": [w.b], "until": "2027-01-20T09:00"})).unwrap();
    assert_eq!(folder_of(&w.s, w.b), snoozed);
    assert_eq!(w.s.mailbox.folders.iter().filter(|f| f.name == "Snoozed").count(), 1);
}

#[test]
fn it_comes_back_at_its_return_time_unread_and_marked_with_its_received_date_as_it_was() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    at(&mut w.s, NOON + 599);
    assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([]));
    assert_ne!(folder_of(&w.s, w.a), w.inbox);
    at(&mut w.s, NOON + 600);
    assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([w.a]));
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_eq!((m.folder, m.read, m.received), (w.inbox, false, NOON - 5_000));
    assert_eq!(m.snooze.unwrap().returned, Some(NOON + 600));
    // Once: the next step finds nothing due.
    assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([]));
}

#[test]
fn after_a_restart_past_the_time_it_comes_back_marked_with_when_it_came_back() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let saved = serde_json::to_string(&w.s.mailbox).unwrap();
    let mut again = Session::new(serde_json::from_str::<Mailbox>(&saved).unwrap());
    at(&mut again, NOON + 90_000);
    assert_eq!(again.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([w.a]));
    let m = again.mailbox.message(w.a).unwrap();
    assert_eq!((m.folder, m.read), (w.inbox, false));
    let z = m.snooze.unwrap();
    // Due at one time, came back at another.
    assert_eq!((z.until, z.returned), (NOON + 600, Some(NOON + 90_000)));
}

#[test]
fn mail_in_the_same_conversation_brings_it_back_at_once() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a, w.b], "until": NOON + 86_400})).unwrap();
    let reply = Message {
        account: w.account,
        folder: w.inbox,
        subject: "Re: Kickoff".into(),
        message_id: "r@example.org".into(),
        in_reply_to: "a@example.org".into(),
        received: NOON + 10,
        ..Default::default()
    };
    w.s.mailbox.add_message(reply).unwrap();
    snooze::after(&mut w.s);
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_eq!((m.folder, m.read), (w.inbox, false));
    assert_eq!(m.snooze.unwrap().returned, Some(NOON));
    // The other conversation waits on.
    assert_ne!(folder_of(&w.s, w.b), w.inbox);
    assert!(w.s.mailbox.message(w.b).unwrap().snooze.is_some_and(|z| z.waiting()));
}

#[test]
fn what_the_owner_did_and_what_is_not_news_does_not_bring_it_back() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 86_400})).unwrap();
    let sent = w.s.mailbox.folder_of_kind(w.account, FolderKind::Sent).unwrap();
    let junk = w.s.mailbox.folder_of_kind(w.account, FolderKind::Junk).unwrap();
    for folder in [sent, junk] {
        let m = Message {
            account: w.account,
            folder,
            subject: "Re: Kickoff".into(),
            in_reply_to: "a@example.org".into(),
            received: NOON + 10,
            ..Default::default()
        };
        w.s.mailbox.add_message(m).unwrap();
    }
    snooze::after(&mut w.s);
    assert!(w.s.mailbox.message(w.a).unwrap().snooze.is_some_and(|z| z.waiting()));
}

#[test]
fn moved_out_of_the_snoozed_folder_by_hand_the_snooze_is_called_off() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let archive = w.s.mailbox.folder_of_kind(w.account, FolderKind::Archive).unwrap();
    w.s.run("mail.move", &json!({"ids": [w.a], "folder": archive})).unwrap();
    at(&mut w.s, NOON + 700);
    let r = w.s.run("mail.returnDue", &json!({})).unwrap();
    assert_eq!((r["returned"].clone(), r["calledOff"].clone()), (json!([]), json!(1)));
    // It stays where the owner put it, read as it was, with nothing to come back to.
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_eq!((m.folder, m.read, m.snooze), (archive, true, None));
}

#[test]
fn return_now_brings_it_back_and_both_it_and_snoozing_are_one_undo_step() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    w.s.run("mail.unsnooze", &json!({"ids": [w.a]})).unwrap();
    assert_eq!(folder_of(&w.s, w.a), w.inbox);
    assert!(!w.s.mailbox.message(w.a).unwrap().read);
    // Undoing Return now: waiting in Snoozed again, as it was, read.
    w.s.run("edit.undo", &json!({})).unwrap();
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_ne!(m.folder, w.inbox);
    assert!(m.read && m.snooze.is_some_and(|z| z.waiting() && z.until == NOON + 600));
    // Undoing the snooze: in the Inbox, with nothing remembered.
    w.s.run("edit.undo", &json!({})).unwrap();
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_eq!((m.folder, m.snooze), (w.inbox, None));
}

#[test]
fn return_now_on_mail_that_isnt_snoozed_is_refused() {
    let mut w = world();
    assert!(w.s.run("mail.unsnooze", &json!({"ids": [w.a]})).is_err());
    assert_eq!(folder_of(&w.s, w.a), w.inbox);
}

#[test]
fn a_source_folder_that_is_gone_sends_it_to_the_inbox() {
    let mut w = world();
    let projects = w.s.mailbox.add_folder(w.account, None, "Projects").unwrap();
    w.s.run("mail.move", &json!({"ids": [w.a], "folder": projects})).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    w.s.run("folder.delete", &json!({"id": projects})).unwrap();
    at(&mut w.s, NOON + 601);
    assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([w.a]));
    assert_eq!(folder_of(&w.s, w.a), w.inbox);
}

#[test]
fn it_goes_back_to_the_folder_it_came_from() {
    let mut w = world();
    let projects = w.s.mailbox.add_folder(w.account, None, "Projects").unwrap();
    w.s.run("mail.move", &json!({"ids": [w.a], "folder": projects})).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    at(&mut w.s, NOON + 601);
    w.s.run("mail.returnDue", &json!({})).unwrap();
    assert_eq!(folder_of(&w.s, w.a), projects);
}

#[test]
fn a_flag_a_category_and_a_reminder_are_kept() {
    let mut w = world();
    w.s.run("mail.flag", &json!({"ids": [w.a]})).unwrap();
    w.s.run("mail.categorize", &json!({"ids": [w.a], "category": "Blue category"})).unwrap();
    let before = w.s.mailbox.message(w.a).unwrap().clone();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let m = w.s.mailbox.message(w.a).unwrap();
    assert_eq!((m.flag, &m.categories, m.flag_due), (before.flag, &before.categories, before.flag_due));
}

#[test]
fn a_return_time_that_is_not_in_the_future_or_is_not_a_time_is_refused_and_a_far_one_is_brought_in() {
    let mut w = world();
    let refused = |w: &mut World, until: Value| {
        let r = w.s.run("mail.snooze", &json!({"ids": [w.a], "until": until}));
        assert!(r.is_err(), "{until}");
        assert_eq!(folder_of(&w.s, w.a), w.inbox);
        assert!(w.s.mailbox.snoozed_folder(w.account).is_none(), "nothing made for a refusal");
    };
    for until in [json!(null), json!("soon"), json!(NOON), json!(0), json!(-5), json!(1.5e300), json!(true), json!({}), json!("0001-01-01T00:00")] {
        refused(&mut w, until);
    }
    assert!(w.s.run("mail.snooze", &json!({"ids": [w.a]})).is_err());
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": i64::MAX})).unwrap();
    let until = w.s.mailbox.message(w.a).unwrap().snooze.unwrap().until;
    assert_eq!(until, NOON + mailcraft_model::MAX_SNOOZE_AHEAD);
    w.s.run("mail.snooze", &json!({"ids": [w.b], "until": "2200-12-31T23:59"})).unwrap();
    assert!(w.s.run("mail.snooze", &json!({"ids": [w.a], "until": "9999-12-31T23:59"})).is_err());
}

#[test]
fn a_draft_cant_be_snoozed_and_the_others_with_it_stay() {
    let mut w = world();
    let draft = Message { account: w.account, folder: w.inbox, draft: true, ..Default::default() };
    let draft = w.s.mailbox.add_message(draft).unwrap();
    assert!(w.s.run("mail.snooze", &json!({"ids": [w.a, draft], "until": NOON + 600})).is_err());
    assert_eq!(folder_of(&w.s, w.a), w.inbox);
}

#[test]
fn an_agent_snoozes_like_it_moves_naming_the_messages_and_without_being_asked() {
    let w = world();
    let named = json!({"ids": [w.a], "until": NOON + 600});
    for id in ["mail.snooze", "mail.unsnooze", "mail.returnDue"] {
        assert_eq!(check(&w.s, id, &named, &[]), Verdict::Run, "{id}");
        assert!(w.s.registry.get(id).is_some());
    }
    // Never the window's selection, which the owner may have changed a moment ago.
    for id in ["mail.snooze", "mail.unsnooze"] {
        assert!(crate::agent::NEEDS_IDS.contains(&id), "{id}");
    }
    assert_eq!(check(&w.s, "mail.move", &json!({"ids": [w.a], "folder": w.inbox}), &[]), check(&w.s, "mail.snooze", &named, &[]));
    let _ = Class::Send;
}

#[test]
fn the_snoozed_folder_stays_the_same_one_when_it_is_renamed_or_the_language_changes() {
    let mut w = world();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    w.s.run("folder.rename", &json!({"id": snoozed, "name": "Later"})).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.b], "until": NOON + 600})).unwrap();
    assert_eq!(folder_of(&w.s, w.b), snoozed);
    assert_eq!(w.s.mailbox.folders.iter().filter(|f| f.account == w.account && f.parent.is_none() && f.kind == FolderKind::Custom).count(), 1);
}

// ---- the ready-made times ----

/// 09:00 UTC of a day of October 2026.
fn october(day: u8, hour: u8) -> i64 {
    mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, 10, day).unwrap(), hour, 0, 0).unwrap().to_timestamp(0)
}

fn chosen(s: &Session) -> Vec<(snooze::Choice, i64)> {
    snooze::choices(s)
}

#[test]
fn the_choices_are_at_the_start_of_working_hours_and_leave_out_a_weekend_already_begun() {
    use snooze::Choice::{LaterToday, NextWeek, Tomorrow, Weekend};
    let mut w = world();
    w.s.prefs.work_start = 9;
    // Wednesday 14 October, 16:00.
    at(&mut w.s, october(14, 16));
    let want = vec![(LaterToday, october(14, 19)), (Tomorrow, october(15, 9)), (Weekend, october(17, 9)), (NextWeek, october(19, 9))];
    assert_eq!(chosen(&w.s), want);
    // Friday: the weekend is tomorrow.
    at(&mut w.s, october(16, 16));
    assert_eq!(chosen(&w.s)[2], (Weekend, october(17, 9)));
    // Saturday and Sunday: no "This weekend"; next week is the coming Monday.
    for day in [17, 18] {
        at(&mut w.s, october(day, 8));
        let kinds: Vec<_> = chosen(&w.s).iter().map(|c| c.0).collect();
        assert_eq!(kinds, [LaterToday, Tomorrow, NextWeek], "{day}");
        assert_eq!(chosen(&w.s).last().unwrap().1, october(19, 9));
    }
    // Monday: next week is a week on.
    at(&mut w.s, october(19, 8));
    assert_eq!(chosen(&w.s).last().unwrap().1, october(26, 9));
}

#[test]
fn across_a_change_of_the_clocks_the_days_keep_their_time_of_day() {
    let mut w = world();
    w.s.prefs.work_start = 9;
    // London's clocks go forward on Sunday 29 March 2026. Now: Friday 27 March, 12:00 GMT.
    let utc = |month: u8, day: u8, hour: u8| {
        mailcraft_time::DateTime::new(mailcraft_time::Date::new(2026, month, day).unwrap(), hour, 0, 0).unwrap().to_timestamp(0)
    };
    w.s.clock = Clock { now: Some(utc(3, 27, 12)), offset: None, zone: mailcraft_time::Zone::named("Europe/London") };
    assert_eq!(chosen(&w.s)[2].1, utc(3, 28, 9), "Saturday, still GMT");
    assert_eq!(chosen(&w.s)[3].1, utc(3, 30, 8), "Monday 09:00 BST");
    // Three days from now is the same time of day; 72 hours is an hour later on the clock.
    assert_eq!(snooze::time_from_now(&w.s, 3, 0, 0), Some(utc(3, 30, 11)));
    assert_eq!(snooze::time_from_now(&w.s, 0, 72, 0), Some(utc(3, 30, 12)));
}

#[test]
fn a_time_from_now_must_be_ahead_and_within_what_a_snooze_takes() {
    let w = world();
    assert_eq!(snooze::time_from_now(&w.s, 0, 0, 90), Some(NOON + 5_400));
    assert_eq!(snooze::time_from_now(&w.s, 1, 2, 3), Some(NOON + 86_400 + 7_380));
    assert_eq!(snooze::time_from_now(&w.s, 0, 0, 0), None);
    for (d, h, m) in [(u32::MAX, 0, 0), (0, u32::MAX, 0), (0, 0, u32::MAX), (100_000, 0, 0)] {
        assert_eq!(snooze::time_from_now(&w.s, d, h, m), None);
    }
}

// ---- come back: on top until read ----

/// The rows of the Inbox as (message, heading).
fn listed(s: &mut Session) -> Vec<(Id, Option<String>)> {
    s.rows().iter().map(|r| (r.id, r.group.clone())).collect()
}

/// A world whose `a` was snoozed and has come back; `b` is newer than it.
fn back() -> World {
    let mut w = world();
    w.s.mailbox.message_mut(w.b).unwrap().received = NOON - 100;
    w.s.run("folder.select", &json!({"id": w.inbox})).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    at(&mut w.s, NOON + 700);
    w.s.run("mail.returnDue", &json!({})).unwrap();
    w
}

#[test]
fn a_message_that_came_back_is_on_top_of_a_date_sorted_list_until_it_is_read() {
    let mut w = back();
    let rows = listed(&mut w.s);
    assert_eq!(rows[0], (w.a, Some("Pinned".into())), "{rows:?}");
    assert_ne!(rows[1].1.as_deref(), Some("Pinned"));
    // Ascending too.
    w.s.run("view.reverseSort", &json!({})).unwrap();
    assert_eq!(listed(&mut w.s)[0].0, w.a);
    w.s.run("view.reverseSort", &json!({})).unwrap();
    // Another sort: no pin.
    w.s.run("view.sort", &json!({"by": "subject"})).unwrap();
    assert_eq!(listed(&mut w.s)[0].0, w.b, "Budget before Kickoff");
    w.s.run("view.sort", &json!({"by": "date"})).unwrap();
    // Read: in its place again, and it stays there when marked unread later.
    w.s.run("mail.markRead", &json!({"ids": [w.a]})).unwrap();
    let rows = listed(&mut w.s);
    assert_eq!(rows[0].0, w.b, "{rows:?}");
    assert!(!rows.iter().any(|r| r.1.as_deref() == Some("Pinned")));
    w.s.run("mail.returnDue", &json!({})).unwrap();
    assert_eq!(w.s.mailbox.message(w.a).unwrap().snooze, None);
    w.s.run("mail.markUnread", &json!({"ids": [w.a]})).unwrap();
    assert_eq!(listed(&mut w.s)[0].0, w.b);
}

#[test]
fn opening_a_message_that_came_back_puts_the_list_right_at_once() {
    let mut w = back();
    assert_eq!(listed(&mut w.s)[0].0, w.a);
    w.s.run("mail.select", &json!({"id": w.a})).unwrap();
    assert!(w.s.mailbox.message(w.a).unwrap().read);
    let rows = listed(&mut w.s);
    assert_eq!(rows[0].0, w.b, "{rows:?}");
}

#[test]
fn a_conversation_with_a_message_that_came_back_is_on_top_under_pinned() {
    let mut w = world();
    w.s.run("folder.select", &json!({"id": w.inbox})).unwrap();
    w.s.run("view.conversations", &json!({"value": true})).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 86_400})).unwrap();
    let reply = Message {
        account: w.account,
        folder: w.inbox,
        subject: "Re: Kickoff".into(),
        in_reply_to: "a@example.org".into(),
        from: mailcraft_model::Address::new("Bo", "bo@example.org"),
        received: NOON,
        ..Default::default()
    };
    let reply = w.s.mailbox.add_message(reply).unwrap();
    snooze::after(&mut w.s);
    let rows = listed(&mut w.s);
    assert_eq!(rows[0], (reply, Some("Pinned".into())), "{rows:?}");
}

#[test]
fn what_came_back_unread_is_what_is_told_of() {
    let mut w = back();
    let told = crate::arrivals::returned(&w.s.mailbox, &[w.a, w.b, 999_999]);
    assert_eq!(told.iter().map(|a| a.message).collect::<Vec<_>>(), [w.a]);
    w.s.run("mail.markRead", &json!({"ids": [w.a]})).unwrap();
    assert!(crate::arrivals::returned(&w.s.mailbox, &[w.a]).is_empty());
}

#[test]
fn run_rules_now_leaves_the_snoozed_folder_alone() {
    let mut w = world();
    let elsewhere = w.s.mailbox.add_folder(w.account, None, "Filed").unwrap();
    let rule = mailcraft_model::Rule {
        id: w.s.mailbox.alloc_id(),
        name: "Kickoff".into(),
        enabled: true,
        conditions: vec![mailcraft_model::Condition::SubjectContains(vec!["Kickoff".into()])],
        actions: vec![mailcraft_model::Action::MoveTo(elsewhere)],
        ..Default::default()
    };
    w.s.mailbox.rules.push(rule);
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    assert_eq!(w.s.run("rules.run", &json!({"folder": snoozed})).unwrap()["matched"], 0);
    assert_eq!(folder_of(&w.s, w.a), snoozed);
    // Nor do the junk lists take it out.
    assert!(!w.s.mailbox.sort_junk(w.a));
    // (The rule itself works.)
    w.s.run("mail.unsnooze", &json!({"ids": [w.a]})).unwrap();
    assert_eq!(w.s.run("rules.run", &json!({"folder": w.inbox})).unwrap()["matched"], 1);
}

#[test]
fn a_message_that_came_back_is_off_the_top_once_it_is_moved_or_deleted_and_undo_puts_it_back() {
    for (command, kind) in [("mail.archive", FolderKind::Archive), ("mail.delete", FolderKind::Deleted)] {
        let mut w = back();
        w.s.run(command, &json!({"ids": [w.a]})).unwrap();
        let m = w.s.mailbox.message(w.a).unwrap();
        assert_eq!((Some(m.folder), m.snooze), (w.s.mailbox.folder_of_kind(w.account, kind), None));
        w.s.run("edit.undo", &json!({})).unwrap();
        assert!(w.s.mailbox.message(w.a).unwrap().came_back());
        assert_eq!(listed(&mut w.s)[0], (w.a, Some("Pinned".into())));
    }
}

#[test]
fn a_collapsed_pinned_group_opens_while_it_holds_mail_that_came_back() {
    let mut w = world();
    w.s.run("folder.select", &json!({"id": w.inbox})).unwrap();
    w.s.run("mail.pin", &json!({"ids": [w.b], "value": true})).unwrap();
    w.s.run("view.collapseGroup", &json!({"group": "Pinned"})).unwrap();
    assert!(w.s.rows()[0].folded.is_some());
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    at(&mut w.s, NOON + 700);
    w.s.run("mail.returnDue", &json!({})).unwrap();
    let rows = w.s.rows();
    assert!(rows.iter().all(|r| r.folded.is_none()) && rows.iter().any(|r| r.id == w.a), "{rows:?}");
    // Read, the group is as its owner keeps it.
    w.s.run("mail.markRead", &json!({"ids": [w.a]})).unwrap();
    assert!(w.s.rows().iter().any(|r| r.folded == Some(1)));
}

#[test]
fn a_list_lets_go_of_the_pin_when_the_minutes_look_ends_a_snooze() {
    let mut w = back();
    // Back in Snoozed with nothing of a return in flight, as another device may have put it.
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    let m = w.s.mailbox.message_mut(w.a).unwrap();
    m.folder = snoozed;
    m.snooze.as_mut().unwrap().returning = false;
    w.s.mailbox_changed();
    w.s.run("folder.select", &json!({"id": snoozed})).unwrap();
    assert_eq!(listed(&mut w.s)[0], (w.a, Some("Pinned".into())));
    w.s.run("mail.returnDue", &json!({})).unwrap();
    assert_eq!(w.s.mailbox.message(w.a).unwrap().snooze, None);
    assert_ne!(listed(&mut w.s)[0].1.as_deref(), Some("Pinned"));
}

#[test]
fn a_return_the_server_refused_is_told_of_once() {
    let mut w = back();
    assert_eq!(crate::arrivals::returned(&w.s.mailbox, &[w.a]).len(), 1);
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    // (Back where the server has it, as a refusal puts it.)
    let m = w.s.mailbox.message_mut(w.a).unwrap();
    m.folder = snoozed;
    m.snooze.as_mut().unwrap().returning = true;
    assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([w.a]));
    assert!(crate::arrivals::returned(&w.s.mailbox, &[w.a]).is_empty());
}

#[test]
fn what_can_never_be_snoozed_says_why_before_it_is_tried() {
    let mut w = world();
    let drafts = w.s.mailbox.folder_of_kind(w.account, FolderKind::Drafts).unwrap();
    let draft = w.s.mailbox.add_message(Message { account: w.account, folder: drafts, draft: true, ..Default::default() }).unwrap();
    let team = mailcraft_model::Account { email: "team@example.org".into(), shared_of: Some(w.account), ..Default::default() };
    let shared = w.s.mailbox.add_account(team);
    let theirs = w.s.mailbox.folder_of_kind(shared, FolderKind::Inbox).unwrap();
    let theirs = w.s.mailbox.add_message(Message { account: shared, folder: theirs, ..Default::default() }).unwrap();
    w.s.run("mail.snooze", &json!({"ids": [w.a], "until": NOON + 600})).unwrap();
    let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
    // (Snoozed on another device: there is no time for it here.)
    let elsewhere = w.s.mailbox.add_message(Message { account: w.account, folder: snoozed, ..Default::default() }).unwrap();
    for id in [draft, theirs, elsewhere] {
        let why = w.s.mailbox.snooze_refusal(&[w.b, id]).unwrap();
        let said = w.s.run("mail.snooze", &json!({"ids": [id], "until": NOON + 900})).unwrap_err().to_string();
        assert!(said.contains(why), "{said} / {why}");
    }
    assert_eq!(w.s.mailbox.snooze_refusal(&[w.a, w.b]), None, "a new time for one that waits is fine");
}

/// A world in conversation view whose `a` has come back and is in one conversation with a newer
/// message, and which has a third, pinned one, newer than both.
fn conversation() -> (World, Id, Id) {
    let mut w = back();
    let add = |s: &mut Session, subject: &str, received: i64, pinned: bool| {
        let m = Message { account: w.account, folder: w.inbox, subject: subject.into(), received, pinned, read: true, ..Default::default() };
        s.mailbox.add_message(m).unwrap()
    };
    let newer = add(&mut w.s, "Kickoff", NOON - 50, false);
    w.s.mailbox.message_mut(newer).unwrap().in_reply_to = "a@example.org".into();
    let pinned = add(&mut w.s, "Pinned one", NOON - 10, true);
    w.s.mailbox_changed();
    w.s.run("view.conversations", &json!({"value": true})).unwrap();
    (w, newer, pinned)
}

#[test]
fn collapsing_the_group_of_a_conversation_that_came_back_is_pinneds() {
    let (mut w, newer, _) = conversation();
    let row = w.s.rows().iter().find(|r| r.id == newer).cloned().unwrap();
    assert_eq!(row.members, [newer, w.a]);
    // By the row's message, and by the selection.
    let said = w.s.run("view.collapseGroup", &json!({"id": newer})).unwrap();
    assert_eq!(said["collapsed"], json!(["Pinned"]));
    w.s.run("view.expandGroup", &json!({"group": "Pinned"})).unwrap();
    w.s.run("mail.select", &json!({"id": newer})).unwrap();
    let said = w.s.run("view.collapseGroup", &json!({})).unwrap();
    assert_eq!(said["collapsed"], json!(["Pinned"]));
}

#[test]
fn a_collapsed_pinned_group_hides_no_mail_that_came_back_further_down() {
    let (mut w, newer, _) = conversation();
    // A conversation an older pinned message of which puts it among the pinned ones, under its
    // newest message's date: Pinned is two groups.
    let m = w.s.mailbox.message_mut(w.b).unwrap();
    (m.pinned, m.received) = (true, NOON - 60);
    let m = Message {
        account: w.account,
        folder: w.inbox,
        subject: "Budget".into(),
        in_reply_to: "b@example.org".into(),
        received: NOON - 55,
        read: true,
        ..Default::default()
    };
    w.s.mailbox.add_message(m).unwrap();
    w.s.mailbox_changed();
    let groups: Vec<_> = w.s.rows().iter().filter_map(|r| r.group.clone()).collect();
    assert_eq!(groups.iter().filter(|g| *g == "Pinned").count(), 2, "{groups:?}");
    w.s.run("view.collapseGroup", &json!({"group": "Pinned"})).unwrap();
    assert!(w.s.rows().iter().any(|r| r.id == newer && r.folded.is_none()), "{:?}", w.s.rows());
}

#[test]
fn read_and_marked_unread_again_it_is_no_longer_on_top_whether_or_not_the_server_has_the_move() {
    for returning in [false, true] {
        for look in [false, true] {
            let mut w = back();
            w.s.mailbox.message_mut(w.a).unwrap().snooze.as_mut().unwrap().returning = returning;
            // (A move the server hasn't made yet is still in flight.)
            if returning {
                let to = w.inbox;
                let from = "Snoozed".into();
                w.s.mailbox.pending.push(mailcraft_model::Pending::Move { account: w.account, message: w.a, from, uid: 1, synced: None, to });
            }
            w.s.run("mail.markRead", &json!({"ids": [w.a]})).unwrap();
            if look {
                w.s.run("mail.returnDue", &json!({})).unwrap();
            }
            w.s.run("mail.markUnread", &json!({"ids": [w.a]})).unwrap();
            let m = w.s.mailbox.message(w.a).unwrap();
            assert!(!m.read && !m.came_back(), "in flight: {returning}, looked: {look}");
            assert_ne!(listed(&mut w.s)[0].1.as_deref(), Some("Pinned"));
            // A refusal is still seen: it waits again, and comes back again.
            if returning {
                let snoozed = w.s.mailbox.snoozed_folder(w.account).unwrap();
                w.s.mailbox.message_mut(w.a).unwrap().folder = snoozed;
                w.s.mailbox.pending.clear();
                w.s.mailbox_changed();
                assert_eq!(w.s.run("mail.returnDue", &json!({})).unwrap()["returned"], json!([w.a]));
                assert!(w.s.mailbox.message(w.a).unwrap().came_back());
            }
        }
    }
}
