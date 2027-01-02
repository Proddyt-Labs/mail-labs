// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: bringing the word index in step looks only into the chunks of mail changed since the
//! index was last found to hold all of theirs, and leaves it as a look at every message would:
//! through a step with nothing changed, a message changed, mail that came and went, and an
//! account that became an online archive. With a bench, ignored by `cargo test`:
//!
//! ```text
//! cargo test --release -p mailcraft-engine words_step_bench -- --ignored --nocapture
//! ```
//!
//! Measured on 2026-12-18 (32 threads, release build), 212,000 messages, the index holding them
//! all: every message looked at (as before) 31 ms; asked again 0.015 ms; after one message changed
//! 0.15 ms (medians of nine).

use std::sync::Arc;
use std::time::Instant;

use mailcraft_model::{Account, Address, Body, Mailbox, Message};

use super::tests::Temp;
use super::*;

/// A mailbox of `n` messages of one account beside the local one, every message's words
/// different.
fn mailbox(n: usize) -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.add_account(Account { email: "kit@mail.example".into(), ..Default::default() });
    let inbox = mb.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap_or_default();
    for i in 0..n {
        let m = Message {
            account,
            folder: inbox,
            subject: format!("Report w{i}"),
            from: Address::new("Ada", "ada@example.org"),
            body: Body { text: format!("Figures for week{i} attached."), html: None },
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    (mb, account)
}

/// Whether the index holds every message of `mb` that goes on the disk, as it is, and nothing
/// else: what a look at every message leaves.
fn as_a_look_at_every_message_leaves(words: &Words, mb: &Mailbox, step: &str) {
    let guard = words.lock();
    let index = guard.as_ref().unwrap();
    let mut on = 0;
    for m in mb.messages.values().filter(|m| on_disk(mb, m)) {
        on += 1;
        assert!(index.current(m.id, fingerprint(m)), "{step}: message {} as it is", m.id);
    }
    assert_eq!(index.len(), on, "{step}: nothing else");
}

fn opened(temp: &Temp, mb: &Mailbox) -> Words {
    let mut words = Words::open(&temp.file().with_extension(""), mb.messages.values().cloned().collect());
    words.wait();
    words
}

#[test]
fn the_index_follows_each_change_as_a_look_at_every_message_would() {
    let temp = Temp::new("step");
    let (mut mb, account) = mailbox(5_000);
    let mut words = opened(&temp, &mb);
    let none = |m: &Message, _: &mut mailcraft_model::shown::ShownBudget<'_>| Some(m.body.text.clone());
    let first = words.in_step(&mb, &none);
    assert_eq!((first.read, first.removed, first.left), (0, 0, 0));
    as_a_look_at_every_message_leaves(&words, &mb, "at first");
    assert_eq!(words.held.len(), mb.messages.chunks().len(), "every chunk is known to be held");
    assert_eq!(words.in_step(&mb, &none), InStep::default(), "nothing changed");
    // A message changed, in one chunk.
    let id = mb.messages.values().nth(2_500).map(|m| m.id).unwrap();
    Arc::make_mut(mb.messages.get_mut(&id).unwrap()).subject = "Quarterly".into();
    let step = words.in_step(&mb, &none);
    assert_eq!((step.read, step.removed), (1, 0), "only the message changed is read");
    as_a_look_at_every_message_leaves(&words, &mb, "a message changed");
    // Mail that came, mail that went.
    let inbox = mb.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
    for i in 0..20 {
        let m = Message { account, folder: inbox, subject: format!("New {i}"), ..Default::default() };
        mb.add_message(m).unwrap();
    }
    let gone: Vec<Id> = mb.messages.values().skip(1_000).take(30).map(|m| m.id).collect();
    for id in &gone {
        mb.messages.remove(id);
    }
    let step = words.in_step(&mb, &none);
    assert_eq!((step.read, step.removed), (20, 30));
    as_a_look_at_every_message_leaves(&words, &mb, "mail that came and went");
    // The account an online archive now: its mail leaves the disk, though no chunk changed.
    mb.account_mut(account).unwrap().archive_of = Some(mb.accounts.first().map(|a| a.id).unwrap_or_default());
    let step = words.in_step(&mb, &none);
    assert_eq!(step.removed, mb.messages.values().filter(|m| m.account == account).count());
    as_a_look_at_every_message_leaves(&words, &mb, "an archive");
}

#[test]
#[ignore]
fn words_step_bench() {
    let temp = Temp::new("step-bench");
    let n: usize = std::env::var("MAILCRAFT_WORDS_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let (mut mb, _) = mailbox(n);
    assert!(!mb.messages.is_empty(), "MAILCRAFT_WORDS_BENCH_MESSAGES gives no messages");
    let mut words = opened(&temp, &mb);
    let none = |m: &Message, _: &mut mailcraft_model::shown::ShownBudget<'_>| Some(m.body.text.clone());
    words.in_step(&mb, &none);
    let ms = |f: &mut dyn FnMut()| {
        let start = Instant::now();
        f();
        start.elapsed().as_secs_f64() * 1000.0
    };
    let (mut all, mut again, mut one) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..9 {
        // As before: nothing known of the chunks, every message looked at.
        words.held.clear();
        all.push(ms(&mut || assert_eq!(words.in_step(&mb, &none).read, 0)));
        again.push(ms(&mut || assert_eq!(words.in_step(&mb, &none).read, 0)));
        let id = mb.messages.values().nth(i * mb.messages.len() / 9).map(|m| m.id).unwrap();
        Arc::make_mut(mb.messages.get_mut(&id).unwrap()).read ^= true;
        one.push(ms(&mut || assert_eq!(words.in_step(&mb, &none).read, 0)));
    }
    for t in [&mut all, &mut again, &mut one] {
        t.sort_by(|a, b| a.total_cmp(b));
    }
    println!(
        "{n} messages: every message looked at {:.1} ms; asked again {:.3} ms; after one message changed {:.3} ms (medians of nine)",
        all[4], again[4], one[4]
    );
}

/// The background writes a message as it had it when the index was opened after a step found
/// the version the file holds current and the chunk held (#3019 review: the mailbox went back to
/// that version meanwhile): the next step looks into that chunk again, and the index ends as the
/// mailbox is.
#[test]
fn a_message_the_background_writes_after_its_chunk_was_held_is_looked_at_again() {
    let temp = Temp::new("step-written");
    let (mb, _) = mailbox(3_000);
    let none = |m: &Message, _: &mut mailcraft_model::shown::ShownBudget<'_>| Some(m.body.text.clone());
    let mut words = opened(&temp, &mb);
    words.in_step(&mb, &none);
    drop(words);
    // Opened again: the file holds the mailbox as it is.
    let file = temp.file().with_extension("");
    let mut words = Words::open(&file, Vec::new());
    words.wait();
    // The message as the background had it, from the mailbox when the index was opened.
    let id = mb.messages.values().nth(1_500).map(|m| m.id).unwrap();
    let mut had = Message::clone(mb.messages.get(&id).unwrap());
    had.subject = "Quarterly".into();
    // A step while the background reads: the file's version is the mailbox's, and the chunk is held.
    words.shared.building.store(true, Ordering::Relaxed);
    words.in_step(&mb, &none);
    words.shared.building.store(false, Ordering::Relaxed);
    assert!(words.held.contains_key(&mailcraft_model::Messages::chunk_key(id)));
    // The background then writes what it had.
    build(&words.shared, &file, vec![Arc::new(had)], false);
    let step = words.in_step(&mb, &none);
    assert_eq!(step.read, 1, "the message is read again as it is");
    as_a_look_at_every_message_leaves(&words, &mb, "after the background wrote an older version");
}
