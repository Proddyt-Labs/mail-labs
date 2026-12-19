// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The count of changes waiting to go to a server is kept while the mailbox stands as it was,
//! and counted again when it is not ([`crate::unpushed_cache`]).

use std::cell::Cell;

use serde_json::json;

use crate::Session;
use crate::sync_driver::{waiting_to_go, waiting_to_go_looked};
use crate::unpushed_cache::{LONGEST_KEPT_SECS, Stamp, UnpushedCache};

const NOW: i64 = 1_791_993_600;

fn stamp() -> Stamp {
    Stamp { rev: 7, openings: 1, messages: 100, folders: 5, queued: 0, today: 20_000, saved: false }
}

#[test]
fn a_count_stands_while_the_mailbox_is_as_it_was_and_is_made_again_when_it_is_not() {
    let cache = UnpushedCache::default();
    let ran = Cell::new(false);
    let count = |n: usize| {
        ran.set(true);
        n
    };
    assert_eq!(cache.get_or(1, stamp(), NOW, || count(4)), 4);
    assert!(ran.take());
    assert_eq!(cache.get_or(1, stamp(), NOW + 1, || count(99)), 4, "as it was: the count kept");
    assert!(!ran.get());
    // Each of the things the count reads, changed: counted again.
    let changed = [
        Stamp { rev: 8, ..stamp() },
        Stamp { openings: 2, ..stamp() },
        Stamp { messages: 101, ..stamp() },
        Stamp { folders: 6, ..stamp() },
        Stamp { queued: 1, ..stamp() },
        Stamp { today: 20_001, ..stamp() },
        Stamp { saved: true, ..stamp() },
    ];
    for other in changed {
        assert_eq!(cache.get_or(1, other, NOW + 2, || count(10)), 10, "{other:?}");
        assert!(ran.take(), "{other:?}: counted again");
        // (Back as it was at the first count, which is not what was kept last: again.)
        assert_eq!(cache.get_or(1, stamp(), NOW + 2, || count(4)), 4);
        assert!(ran.take());
    }
}

#[test]
fn a_count_is_kept_for_half_a_minute_at_most_and_each_account_has_its_own() {
    let cache = UnpushedCache::default();
    assert_eq!(cache.get_or(1, stamp(), NOW, || 3), 3);
    assert_eq!(cache.get_or(2, stamp(), NOW, || 8), 8, "another account: its own count");
    assert_eq!(cache.get_or(1, stamp(), NOW + LONGEST_KEPT_SECS - 1, || 99), 3, "still kept");
    assert_eq!(cache.get_or(1, stamp(), NOW + LONGEST_KEPT_SECS, || 5), 5, "too old: counted again");
    assert_eq!(cache.get_or(2, stamp(), NOW + 1, || 99), 8);
    // A clock that went back is not trusted.
    assert_eq!(cache.get_or(1, stamp(), NOW - 1_000, || 6), 6);
}

/// What the looks of the window count is what `waiting_to_go` counts, before and after a change,
/// and a change made through a command is seen at once.
#[test]
fn the_looked_at_count_is_the_count_through_a_change() {
    let mut s = Session::at(crate::sample::mailbox(NOW, 0), NOW, 0);
    let accounts: Vec<_> = s.mailbox.accounts.iter().map(|a| a.id).collect();
    assert!(!accounts.is_empty());
    // (The folders' own lists of messages are up to date: the Outbox is read from them.)
    let _ = s.folder_counts();
    for a in &accounts {
        assert_eq!(waiting_to_go_looked(&s, *a), waiting_to_go(&s, *a));
    }
    let inbox = s.mailbox.inbox().unwrap();
    let id = s.mailbox.messages_in(inbox).find(|m| !m.read).map(|m| m.id).unwrap();
    s.run("mail.markRead", &json!({"id": id})).unwrap();
    let _ = s.folder_counts();
    for a in &accounts {
        assert_eq!(waiting_to_go_looked(&s, *a), waiting_to_go(&s, *a));
    }
    // The count is kept while nothing changes: asked again, the walk isn't made again. (An
    // account of its own, which the looks above have not counted.)
    let calls = Cell::new(0);
    let account = 9_999;
    let first = s.unpushed_kept(account, || {
        calls.set(calls.get() + 1);
        2
    });
    let again = s.unpushed_kept(account, || {
        calls.set(calls.get() + 1);
        3
    });
    assert_eq!((first, again, calls.get()), (2, 2, 1));
    // A command that changes the mailbox: counted again.
    s.run("mail.markUnread", &json!({"id": id})).unwrap();
    let after = s.unpushed_kept(account, || {
        calls.set(calls.get() + 1);
        5
    });
    assert_eq!((after, calls.get()), (5, 2));
}
