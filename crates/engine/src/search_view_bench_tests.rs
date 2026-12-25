// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How long the list takes to search the folder in view, a letter typed at a time, in a large
//! mailbox (#2594): an Inbox of 200 messages beside 212,000 in other folders (100,000 with the
//! word index, as a test build opens no larger mailbox file). Ignored by
//! `cargo test`; run it with
//!
//! ```text
//! cargo test --release -p mailcraft-engine search_view_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build), `main` (79ab6d2) before and after the
//! search found the messages in view in the folders' own lists rather than by a walk over every
//! message (in `Session::search_words` and `Session::load_bodies_for_search`): the median of the
//! thirteen letters of "invoice" typed and taken back, in milliseconds.
//!
//! | Mailbox                                        | Before | After |
//! |------------------------------------------------|-------:|------:|
//! | 212,000 messages in other folders, no index    | 21     | 0.4   |
//! | 100,000 messages in other folders, word index  | 35     | 2.7   |
//!
//! It also searches every mailbox, where nearly every message is in view, and times the walk
//! over the messages in view alone for that search.

use std::time::Instant;

use mailcraft_model::{Body, FolderKind};
use mailcraft_time::{Date, DateTime};

use crate::*;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

/// The sample mailbox with `others` more messages in Sent Items and 200 in the Inbox, a few of
/// them saying "invoice".
fn session(others: usize) -> Session {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let inbox = s.view.folder;
    let sent = s.mailbox.folders.iter().find(|f| f.kind == FolderKind::Sent).map(|f| f.id).unwrap();
    let template = s.mailbox.messages.values().find(|m| m.folder == inbox && !m.draft).map(|m| (**m).clone()).unwrap();
    for i in 0..others + 200 {
        let mut m = template.clone();
        m.id = 0;
        m.folder = if i < 200 { inbox } else { sent };
        m.subject = format!("Message {i}");
        (m.date, m.received) = (now() - 60 * (i as i64 + 1), 0);
        let word = if i % 50 == 0 { "invoice" } else { "notes" };
        m.body = Body { text: format!("The {word} for week {i}, as agreed."), html: None };
        (m.attachments, m.hidden_text, m.kept) = (Vec::new(), String::new(), None);
        s.mailbox.add_message(m).unwrap();
    }
    s.search_time = std::time::Duration::from_secs(3600);
    s
}

/// Each letter of "invoice" typed and taken back, the list searched at each: the median and the
/// range in milliseconds, and how many rows "invoice" listed.
fn type_and_take_back(s: &mut Session, scope: Scope) -> (f64, f64, f64, usize) {
    // The list as it stands before the search, counted once.
    s.view.search.clear();
    s.view.scope = scope;
    let _ = s.rows();
    let mut times = Vec::new();
    let mut found = 0;
    for q in ["i", "in", "inv", "invo", "invoi", "invoic", "invoice", "invoic", "invoi", "invo", "inv", "in", "i"] {
        s.view.search = q.into();
        let start = Instant::now();
        let rows = s.rows();
        times.push(start.elapsed().as_secs_f64() * 1000.0);
        if q == "invoice" {
            found = rows.len();
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    (times[times.len() / 2], times[0], times[times.len() - 1], found)
}

#[test]
#[ignore]
fn search_view_bench() {
    let n: usize = std::env::var("MAILCRAFT_SEARCH_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let mut s = session(n);
    let (median, low, high, found) = type_and_take_back(&mut s, Scope::Folder);
    println!(
        "{n} messages in other folders, no word index: a letter typed {median:.1} ms (median), {low:.1} to {high:.1} ms; 'invoice' lists {found}"
    );
    let (median, low, high, found) = type_and_take_back(&mut s, Scope::Everywhere);
    println!(
        "{n} messages in other folders, every mailbox searched, no word index: a letter typed {median:.1} ms (median), {low:.1} to {high:.1} ms; 'invoice' lists {found}"
    );
    // The walk over the messages in view alone, for a search of every mailbox.
    s.view.search = "invoice".into();
    let mut walks: Vec<f64> = (0..13)
        .map(|_| {
            let start = Instant::now();
            let seen = crate::list::messages_in_view(&s).count();
            assert!(seen > n);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    walks.sort_by(|a, b| a.total_cmp(b));
    println!("{n} messages in other folders, every mailbox: the messages in view walked in {:.2} ms (median)", walks[walks.len() / 2]);
    // The same mailbox from its file, with the word index the window keeps beside it: at most
    // 100,000 messages, as a test build opens no file larger than 64 MB.
    let n = n.min(100_000);
    let mut s = session(n);
    let (_, _, _, without) = type_and_take_back(&mut s, Scope::Folder);
    let (_, _, _, without_everywhere) = type_and_take_back(&mut s, Scope::Everywhere);
    let dir = std::env::temp_dir().join(format!("mailcraft-search-view-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mailbox.mailcraft");
    crate::store::save(&path, &s.mailbox).unwrap();
    let inbox = s.view.folder;
    crate::store::clear_cache();
    let opened = crate::store::open(&path).unwrap();
    let mut s = Session::at(opened.mailbox, now(), 0);
    s.path = Some(path.clone());
    s.index_words = true;
    s.view.folder = inbox;
    s.search_time = std::time::Duration::from_secs(3600);
    let start = Instant::now();
    s.wait_for_word_index();
    println!("word index built in {:.1} s", start.elapsed().as_secs_f64());
    let (median, low, high, found) = type_and_take_back(&mut s, Scope::Folder);
    println!("{n} messages in other folders, word index: a letter typed {median:.1} ms (median), {low:.1} to {high:.1} ms; 'invoice' lists {found}");
    let (median, low, high, found_everywhere) = type_and_take_back(&mut s, Scope::Everywhere);
    println!(
        "{n} messages in other folders, every mailbox searched, word index: a letter typed {median:.1} ms (median), {low:.1} to {high:.1} ms; 'invoice' lists {found_everywhere}"
    );
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(found, without, "the index finds what the search without it found");
    assert_eq!(found_everywhere, without_everywhere, "the index finds what the search without it found, in every mailbox");
}
