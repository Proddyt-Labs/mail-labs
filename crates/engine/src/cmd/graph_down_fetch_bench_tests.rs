// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How long the background fetch takes to choose its next batch in a large Exchange mailbox
//! (#2594): 212,000 messages in 300 folders, as one owner's 15 years of mail, most of them still
//! headers only. Ignored by `cargo test`; run it with
//!
//! ```text
//! cargo test --release -p mailcraft-engine fetch_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build), `main` (79ab6d2) before and after the tests
//! asked of each message were made cheap; milliseconds for one choice of 25, the median of seven:
//!
//! | Mailbox                                   | Before | After |
//! |-------------------------------------------|-------:|------:|
//! | Headers only, all mail kept offline       | 107    | 55    |
//! | One message in ten whole, all kept        | 100    | 55    |
//! | Headers only, 12 months kept offline      | 147    | 104   |
//! | Headers only, all kept, one id passed over| 134    | 83    |
//!
//! Of what is left, about 30 ms is the first walk, for messages being moved out of the account,
//! which asks [`still_to_fetch`] (a walk over the folders) of every message before it asks whether
//! the message is being moved at all; the account's own queue takes 18 to 24 ms with all mail
//! kept, 50 ms with 12 months.

use std::collections::HashSet;
use std::time::Instant;

use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{AccountKind, Folder, FolderKind, KeepOffline, Mailbox, Message, ServerFolder};

use super::*;

const DAY: i64 = 86_400;
const NOW: i64 = 1_797_000_000;

/// An Exchange account with `folders` folders and `messages` messages over 15 years, every
/// `fetched_every`-th one fetched whole, the rest headers only.
fn mailbox(folders: usize, messages: usize, fetched_every: usize, keep: KeepOffline) -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.accounts[0].id;
    mb.accounts[0].kind = AccountKind::Exchange;
    mb.accounts[0].keep_offline = keep;
    let mut ids = Vec::new();
    for n in 0..folders {
        let id = mb.alloc_id();
        // An EWS folder id is long: about 120 characters of base64.
        let server = Some(ServerFolder { id: format!("AAMkAGI2TG93AAA{n:0>105}"), ..Default::default() });
        let kind = if n == 0 { FolderKind::Inbox } else { FolderKind::Custom };
        mb.folders.push(Folder { id, account, name: format!("Folder {n}"), kind, server, ..Default::default() });
        ids.push(id);
    }
    for n in 0..messages {
        let f = n % folders;
        let folder = ids.get(f).copied().unwrap_or_default();
        let received = NOW - (n as i64 % (15 * 365)) * DAY;
        let server = ServerMessage {
            id: format!("AAMkAGI2TG93BBB{n:0>137}"),
            folder: format!("AAMkAGI2TG93AAA{f:0>105}"),
            size: 20_000,
            ..Default::default()
        };
        let unfetched = n % fetched_every.max(1) != 0;
        let m = Message { folder, account, unfetched, received, server: Some(server), subject: format!("Message {n}"), ..Default::default() };
        mb.add_message(m).unwrap();
    }
    (mb, account)
}

fn median_ms(mut f: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..7)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    t.sort_by(|a, b| a.total_cmp(b));
    t[3]
}

#[test]
#[ignore]
fn fetch_bench() {
    let n: usize = std::env::var("MAILCRAFT_FETCH_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    for (label, fetched_every, keep) in [
        ("headers only, keep all", 1_000_000, KeepOffline::All),
        ("one in ten whole, keep all", 10, KeepOffline::All),
        ("headers only, keep 12 months", 1_000_000, KeepOffline::Months12),
    ] {
        let (mb, account) = mailbox(300, n, fetched_every, keep);
        let none = HashSet::new();
        let one: HashSet<(Id, String)> = [(account, "gone".to_string())].into_iter().collect();
        let queue = median_ms(|| {
            std::hint::black_box(fetch_queue_passing_over(&mb, account, 25, NOW, &none, None));
        });
        let passing = median_ms(|| {
            std::hint::black_box(fetch_queue_passing_over(&mb, account, 25, NOW, &one, None));
        });
        // (Without the walk for messages being moved out, which #2596 makes cheap.)
        let of_account = median_ms(|| {
            std::hint::black_box(fetch_queue_of_account(&mb, account, 25, NOW, &|_| false, None));
        });
        let window = median_ms(|| {
            std::hint::black_box(OfflineWindow::of(&mb, NOW));
        });
        let walk = median_ms(|| {
            std::hint::black_box(mb.messages.values().filter(|m| m.account == account && m.unfetched).count());
        });
        println!(
            "{label:32} {n} messages: next batch {queue:7.1} ms, passing over one {passing:7.1} ms, of the account alone {of_account:6.1} ms; window {window:6.1} ms; a bare walk {walk:6.1} ms"
        );
    }
}
