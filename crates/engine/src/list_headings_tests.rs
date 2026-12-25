// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: the list's headings, worked out with the zone found once and the date group of the day
//! before kept, are those each message's own heading gives, through the clocks going forward
//! and back, in a fixed offset and a named zone, by week and by month, pinned mail among them.
//! With a bench, ignored by `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine list_headings_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-19 (32 threads, release build), on the computer's own clock and zone: a list
//! of 100,000 messages by date in groups, 70 ms before, 64 ms now (medians of nine).

use std::time::Instant;

use mailcraft_model::{Folder, FolderKind, Mailbox, Message};
use mailcraft_time::Zone;

use crate::{Session, SortBy};

/// 2026-10-25 01:00 UTC, when the clocks in London go back.
const NOW: i64 = 1_793_000_000;

/// `n` messages in a folder of their own, one every `apart` seconds back from `NOW`, every 37th
/// pinned.
fn mailbox(n: usize, apart: i64) -> (Mailbox, u64) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.accounts.first().map(|a| a.id).unwrap_or_default();
    let folder = mb.alloc_id();
    mb.folders.push(Folder { id: folder, account, name: "Reports".into(), kind: FolderKind::Custom, ..Default::default() });
    for i in 0..n {
        let at = NOW - apart * i as i64;
        let m = Message { account, folder, date: at, received: at, subject: format!("Report {i}"), pinned: i % 37 == 0, ..Default::default() };
        mb.add_message(m).unwrap();
    }
    (mb, folder)
}

/// Each group the list starts, and where, as each message's own group gives them: kept as its
/// kind and heading ([`crate::list::group_of`]), with the heading shown over it.
fn as_each_message_gives(s: &mut Session, step: &str, grouped: bool) {
    let rows = s.rows();
    let mut last: Option<String> = None;
    let mut groups = 0;
    for row in rows.iter().filter(|r| r.under.is_none()) {
        let group = crate::list::group_of(s, row.id);
        let expected = if group != last { group.clone() } else { None };
        assert_eq!(row.group_key, expected, "{step}: message {}", row.id);
        let heading = row.group_key.as_deref().map(|k| crate::Prefs::split_group_key(k).1);
        assert_eq!(row.group.as_deref(), heading, "{step}: message {}", row.id);
        groups += usize::from(row.group.is_some());
        last = group;
    }
    assert!(!grouped || groups > 3, "{step}: {groups} groups");
}

#[test]
fn the_headings_are_those_each_message_gives() {
    let (mb, folder) = mailbox(4_000, 4 * 3600 + 7);
    let fixed = Session::at(mb.clone(), NOW, 60);
    let london = Session::in_zone(mb, NOW, Zone::named("Europe/London").unwrap());
    for (name, mut s) in [("an offset", fixed), ("London", london)] {
        s.view.folder = folder;
        s.view.conversations = false;
        s.prefs.show_groups = true;
        for by_month in [false, true] {
            s.prefs.older_by_month = by_month;
            for sort in [SortBy::Date, SortBy::Subject] {
                s.view.sort = sort;
                s.list_due();
                as_each_message_gives(&mut s, &format!("{name}, by month {by_month}, {sort:?}"), sort == SortBy::Date);
            }
        }
    }
}

#[test]
#[ignore]
fn list_headings_bench() {
    let n: usize = std::env::var("MAILCRAFT_HEADINGS_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(100_000);
    let (mb, folder) = mailbox(n, 900);
    // On the computer's own clock and zone, as the window has them.
    let mut s = Session::new(mb);
    s.view.folder = folder;
    s.view.conversations = false;
    s.prefs.show_groups = true;
    let mut took = Vec::new();
    for _ in 0..9 {
        s.list_due();
        let start = Instant::now();
        assert!(s.rows().len() >= n);
        took.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    took.sort_by(|a, b| a.total_cmp(b));
    println!("a list of {n} messages by date, in groups: {:.1} ms (median of nine)", took[4]);
}
