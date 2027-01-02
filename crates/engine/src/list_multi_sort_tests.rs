// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Arrangement by several keys and by Read (#2828): every pair of keys both ways round, a refused
//! key leaving the list as it was, and ui.json from before the keys existed.

use mailcraft_model::{FlagStatus, Importance, Mailbox, Message};
use serde_json::json;

use crate::columns::{person_key, sorts_with_files};
use crate::list::when;
use crate::{Session, SortBy, ViewState};

const NOW: i64 = 1_791_993_600;

const KEYS: [SortBy; 8] =
    [SortBy::Date, SortBy::From, SortBy::Subject, SortBy::Size, SortBy::Importance, SortBy::Attachments, SortBy::Flag, SortBy::Read];

/// One key's value of a message, compared on its own.
fn cmp(mb: &Mailbox, by: SortBy, a: &Message, b: &Message) -> std::cmp::Ordering {
    let flag = |m: &Message| match m.flag {
        FlagStatus::None => 0,
        FlagStatus::Complete => 1,
        FlagStatus::Flagged => 2,
    };
    match by {
        SortBy::Date => when(a).cmp(&when(b)),
        SortBy::From => person_key(mb, a).cmp(&person_key(mb, b)),
        SortBy::Subject => a.topic().to_lowercase().cmp(&b.topic().to_lowercase()),
        SortBy::Size => a.list_size().cmp(&b.list_size()),
        SortBy::Importance => a.importance.cmp(&b.importance),
        SortBy::Attachments => sorts_with_files(a).cmp(&sorts_with_files(b)),
        SortBy::Flag => flag(a).cmp(&flag(b)),
        SortBy::Read => (!a.read).cmp(&!b.read),
        SortBy::Categories => std::cmp::Ordering::Equal,
    }
}

fn session() -> Session {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    s.prefs.show_groups = false;
    s.view.conversations = false;
    let inbox = s.mailbox.inbox().unwrap();
    let ids: Vec<_> = s.mailbox.messages_in(inbox).map(|m| m.id).collect();
    assert!(ids.len() >= 8);
    let first = (**s.mailbox.messages.get(&ids[0]).unwrap()).clone();
    // Ties of every kind, so that the second key has something to do.
    for (i, id) in ids.iter().enumerate().take(8) {
        let m = s.mailbox.message_mut(*id).unwrap();
        if i % 2 == 0 {
            (m.date, m.received, m.from, m.subject) = (first.date, first.received, first.from.clone(), first.subject.clone());
        }
        m.pinned = i == 3;
        m.read = i % 3 != 0;
        m.importance = if i % 4 == 0 { Importance::High } else { Importance::Normal };
        m.flag = [FlagStatus::None, FlagStatus::Flagged, FlagStatus::Complete][i % 3];
    }
    s
}

/// The Inbox in the order comparing its messages by these keys gives.
fn expected(s: &Session, first: (SortBy, bool), then: Option<(SortBy, bool)>) -> Vec<mailcraft_model::Id> {
    let inbox = s.mailbox.inbox().unwrap();
    let mut shown: Vec<&Message> = s.mailbox.messages_in(inbox).map(|m| m.as_ref()).collect();
    shown.sort_by(|x, y| {
        let by_key = |(k, d): (SortBy, bool)| {
            let o = cmp(&s.mailbox, k, x, y);
            if d { o.reverse() } else { o }
        };
        let second = then.map_or(std::cmp::Ordering::Equal, by_key);
        y.pinned.cmp(&x.pinned).then(by_key(first)).then(second).then(when(y).cmp(&when(x))).then(y.id.cmp(&x.id))
    });
    shown.iter().map(|m| m.id).collect()
}

#[test]
fn every_pair_of_keys_lists_in_the_order_comparing_messages_gives() {
    let mut s = session();
    for a in KEYS {
        for b in KEYS.into_iter().filter(|b| *b != a) {
            for (da, db) in [(false, false), (false, true), (true, false), (true, true)] {
                s.run("view.sort", &json!({"by": a, "descending": da, "then": [{"by": b, "descending": db}]})).unwrap();
                let listed: Vec<_> = s.rows().iter().map(|r| r.id).collect();
                assert_eq!(listed, expected(&s, (a, da), Some((b, db))), "{a:?} {da}, then {b:?} {db}");
            }
        }
    }
}

#[test]
fn read_puts_unread_first_until_turned_over() {
    let mut s = session();
    let inbox = s.mailbox.inbox().unwrap();
    s.run("view.sort", &json!({"by": "read"})).unwrap();
    assert!(s.view.sort_descending, "unread first is where Read starts");
    let unread_first = |s: &mut Session| {
        let reads: Vec<bool> =
            s.rows().iter().filter_map(|r| s.mailbox.message(r.id)).filter(|m| !m.pinned && m.folder == inbox).map(|m| m.read).collect();
        reads.windows(2).all(|w| w[0] <= w[1])
    };
    assert!(unread_first(&mut s));
    s.run("view.reverseSort", &json!({})).unwrap();
    assert!(!unread_first(&mut s));
}

#[test]
fn a_refused_key_leaves_the_arrangement_and_a_plain_sort_is_one_key() {
    let mut s = session();
    s.run("view.sort", &json!({"by": "from", "then": [{"by": "date"}]})).unwrap();
    let before = (s.view.sort, s.view.sort_descending, s.view.then_by.clone());
    assert_eq!(before.2.len(), 1);
    for junk in [
        json!([{"by": "categories"}]),
        json!([{"by": "date"}, {"by": "date"}]),
        json!([{"by": "subject"}]),
        json!([{"by": "x"}]),
        json!([1]),
        json!("date"),
        json!([{"by": "date"}, {"by": "size"}, {"by": "flag"}, {"by": "read"}]),
        json!([{"by": "date", "descending": "yes"}]),
    ] {
        assert!(s.run("view.sort", &json!({"by": "subject", "then": junk})).is_err());
        assert_eq!((s.view.sort, s.view.sort_descending, s.view.then_by.clone()), before);
    }
    // Categories leads, and the keys after it still order each heading's mail.
    s.run("view.sort", &json!({"by": "categories", "then": [{"by": "subject", "descending": false}]})).unwrap();
    let rows = s.rows();
    let cats = |id| s.mailbox.message(id).map(|m| m.categories.clone());
    let subjects = |id| s.mailbox.message(id).map(|m| m.subject.clone());
    for w in rows.windows(2) {
        if cats(w[0].id) == cats(w[1].id)
            && s.mailbox.message(w[0].id).is_some_and(|m| !m.pinned)
            && s.mailbox.message(w[1].id).is_some_and(|m| !m.pinned)
        {
            assert!(subjects(w[0].id) <= subjects(w[1].id), "inside one category the subjects ascend");
        }
    }
    s.run("view.sort", &json!({"by": "size"})).unwrap();
    assert!(s.view.then_by.is_empty());
}

#[test]
fn ui_json_from_before_the_keys_loads() {
    let old: ViewState = serde_json::from_value(json!({"sort": "size", "sortDescending": false})).unwrap();
    assert_eq!((old.sort, old.sort_descending, old.then_by.len()), (SortBy::Size, false, 0));
    let new: ViewState =
        serde_json::from_value(json!({"sort": "from", "thenBy": [{"by": "read", "descending": true}, {"by": "later", "descending": 1}, 5]})).unwrap();
    assert_eq!(new.then_by.len(), 1, "a key this build doesn't know is left out, the rest kept");
    let junk: ViewState = serde_json::from_value(json!({"thenBy": "nope"})).unwrap();
    assert!(junk.then_by.is_empty());
    let kept = serde_json::to_value(&new).unwrap();
    assert_eq!(serde_json::from_value::<ViewState>(kept).unwrap(), new);
}

#[test]
fn a_read_mark_or_flag_moves_rows_of_a_list_arranged_by_them() {
    let listed = |s: &mut Session| s.rows().iter().map(|r| r.id).collect::<Vec<_>>();
    // Read as the only key, and as the second one among messages of one date.
    for (sort, then) in [("read", None), ("date", Some((SortBy::Read, true)))] {
        let mut s = session();
        let keys: Vec<_> = then.iter().map(|_| json!({"by": "read"})).collect();
        s.run("view.sort", &json!({"by": sort, "then": keys})).unwrap();
        let first = (s.view.sort, s.view.sort_descending);
        assert_eq!(listed(&mut s), expected(&s, first, then)); // built, so the cache is there to be wrongly kept
        let unread: Vec<_> = listed(&mut s).into_iter().filter(|id| s.mailbox.message(*id).is_some_and(|m| !m.read)).collect();
        for id in unread {
            s.run("mail.markRead", &json!({"id": id})).unwrap();
            assert_eq!(listed(&mut s), expected(&s, first, then), "{sort} after a read mark");
        }
    }
    let mut s = session();
    s.run("view.sort", &json!({"by": "flag"})).unwrap();
    let before = listed(&mut s);
    let plain = *before.iter().rfind(|id| s.mailbox.message(**id).is_some_and(|m| !m.pinned && m.flag == FlagStatus::None)).unwrap();
    s.run("mail.flag", &json!({"id": plain})).unwrap();
    let after = listed(&mut s);
    assert_ne!(after, before, "the flagged row moved");
    assert_eq!(after, expected(&s, (SortBy::Flag, true), None));
}
