// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2594: who the owner wrote to, kept up to date by reading only the messages of a changed chunk
//! that changed, is what reading the whole mailbox afresh finds, and it says it changed exactly
//! when someone joined or left it: through a sent message brought whole, its recipients changed,
//! moved out of Sent Items and back, deleted, mail sent, a draft in the Outbox, and other folders
//! the mail went out from. Invented people. With a bench, ignored by `cargo test`
//! (`cargo test --release -p mailcraft-engine known_chunks_bench -- --ignored --nocapture`):
//! measured on 2026-12-19, 212,000 messages, a fifth sent, one sent message changed in each of
//! 20 chunks: 1.6 ms, against 5.2 ms reading those chunks whole as before (medians of nine).

use std::collections::HashSet;

use mailcraft_model::{Address, Folder, FolderKind, Mailbox, Message};

use super::*;

const NOW: i64 = 1_791_993_600;

/// `n` messages, every fifth in Sent Items, each to one of 40 people and copied to another.
fn session(n: usize) -> (Session, Id, Id) {
    let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
    let account = mb.accounts.first().map(|a| a.id).unwrap_or_default();
    let sent = mb.folder_of_kind(account, FolderKind::Sent).unwrap_or_else(|| {
        let id = mb.alloc_id();
        mb.folders.push(Folder { id, account, name: "Sent Items".into(), kind: FolderKind::Sent, ..Default::default() });
        id
    });
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap_or_default();
    for i in 0..n {
        let person = |k: usize| Address::new(format!("Person {k}"), format!("Person{k}@Corp.example"));
        let m = Message {
            account,
            folder: if i % 5 == 0 { sent } else { inbox },
            to: vec![person(i % 40)],
            cc: vec![person((i + 7) % 40)],
            subject: format!("Message {i}"),
            ..Default::default()
        };
        mb.add_message(m).unwrap();
    }
    (Session::at(mb, NOW, 0), sent, inbox)
}

/// `known` brought up to date as it is, against reading the mailbox afresh; and whether it said
/// it changed exactly when the people in it changed. (Other folders the mail went out from read
/// everything again, and say so whatever they find: `folders`.)
fn as_read_afresh(known: &mut Known, s: &Session, step: &str) {
    read_afresh(known, s, step, false);
}

fn read_afresh(known: &mut Known, s: &Session, step: &str, folders: bool) {
    let people = |k: &Known| k.written_to.keys().cloned().collect::<HashSet<String>>();
    let (before, generation) = (people(known), known.generation);
    known.update(s);
    let mut afresh = Known::default();
    afresh.update(s);
    assert_eq!(known.written_to, afresh.written_to, "{step}");
    let said = known.generation != generation;
    if folders {
        assert!(said, "{step}: said it changed");
    } else {
        assert_eq!(said, people(known) != before, "{step}: said it changed when the people did");
    }
}

#[test]
fn reading_only_the_messages_that_changed_finds_what_reading_afresh_does() {
    let (mut s, sent, inbox) = session(5_000);
    let mut known = Known::default();
    as_read_afresh(&mut known, &s, "at first");
    let in_sent: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == sent).map(|m| m.id).collect();
    // A sent message brought whole: the same people.
    s.mailbox.message_mut(in_sent[3]).unwrap().body.text = "Arrived whole.".into();
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "a body");
    // Its recipients changed: someone new.
    s.mailbox.message_mut(in_sent[4]).unwrap().to = vec![Address::new("Noor Haddad", "noor@new.example")];
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "someone new");
    // Out of Sent Items and back; then deleted.
    s.mailbox.message_mut(in_sent[4]).unwrap().folder = inbox;
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "moved out");
    s.mailbox.message_mut(in_sent[4]).unwrap().folder = sent;
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "moved back");
    s.mailbox.messages.remove(&in_sent[4]);
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "deleted");
    // Mail sent, and a draft in the Outbox (gone to nobody yet).
    let account = s.mailbox.accounts.first().map(|a| a.id).unwrap();
    let to = vec![Address::new("Kit Lee", "kit@another.example")];
    s.mailbox.add_message(Message { account, folder: sent, to: to.clone(), ..Default::default() }).unwrap();
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "mail sent");
    let outbox = s.mailbox.alloc_id();
    s.mailbox.folders.push(Folder { id: outbox, account, name: "Outbox".into(), kind: FolderKind::Outbox, ..Default::default() });
    let to = vec![Address::new("Zoe Park", "zoe@draft.example")];
    s.mailbox.add_message(Message { account, folder: outbox, to, draft: true, ..Default::default() }).unwrap();
    s.mailbox_changed();
    read_afresh(&mut known, &s, "an Outbox, and a draft in it", true);
    // Many changed at once, across chunks.
    for id in in_sent.iter().skip(10).take(300) {
        s.mailbox.message_mut(*id).unwrap().read = true;
    }
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "many at once");
}

/// One update in which the only message to someone stops being it and another, in another chunk,
/// starts: the same people, whichever chunk is read first, or when the first chunk went whole.
#[test]
fn someone_written_to_from_another_chunk_in_the_same_update_is_no_change() {
    let (mut s, sent, _) = session(5_000);
    let mut known = Known::default();
    let in_sent: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == sent).map(|m| m.id).collect();
    let (low, high) = (in_sent[0], in_sent[in_sent.len() - 1]);
    let low_chunk = *s.mailbox.messages.chunks().keys().next().unwrap();
    let noor = vec![Address::new("Noor Haddad", "noor@new.example")];
    let usual = vec![Address::new("Person 0", "person0@corp.example")];
    s.mailbox.message_mut(low).unwrap().to = noor.clone();
    as_read_afresh(&mut known, &s, "at first");
    for (from, to, step) in [(low, high, "to a higher chunk"), (high, low, "to a lower chunk")] {
        let generation = known.generation;
        s.mailbox.message_mut(from).unwrap().to = usual.clone();
        s.mailbox.message_mut(to).unwrap().to = noor.clone();
        s.mailbox_changed();
        as_read_afresh(&mut known, &s, step);
        assert_eq!(known.written_to.get("noor@new.example"), Some(&1), "{step}");
        assert_eq!(known.generation, generation, "{step}");
    }
    // Every message of the lower chunk deleted as the higher one takes the address over.
    let generation = known.generation;
    let ids: Vec<Id> = s.mailbox.messages.chunks()[&low_chunk].keys().copied().collect();
    for id in ids {
        s.mailbox.messages.remove(&id);
    }
    assert!(!s.mailbox.messages.chunks().contains_key(&low_chunk), "the chunk went");
    s.mailbox.message_mut(high).unwrap().to = noor;
    s.mailbox_changed();
    as_read_afresh(&mut known, &s, "from a chunk that went");
    assert_eq!(known.generation, generation, "from a chunk that went");
}

/// One sent message changed in each of the chunks: read now, the message alone; as before, each
/// of those chunks whole (every message of them changed, as reading the chunk read them all).
#[test]
#[ignore]
fn known_chunks_bench() {
    let n: usize = std::env::var("MAILCRAFT_KNOWN_BENCH_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(212_000);
    let (mut s, sent, _) = session(n);
    let mut known = Known::default();
    known.update(&s);
    let in_sent: Vec<Id> = s.mailbox.messages.values().filter(|m| m.folder == sent).map(|m| m.id).collect();
    let chunk_of = |id: Id| id >> 10;
    let (mut one, mut whole) = (Vec::new(), Vec::new());
    for round in 0..9 {
        // One sent message of each of 20 chunks brought whole.
        let some: Vec<Id> = in_sent.iter().copied().skip(round).step_by((in_sent.len() / 20).max(1)).take(20).collect();
        for id in &some {
            s.mailbox.message_mut(*id).unwrap().body.text.push('.');
        }
        s.mailbox_changed();
        let start = std::time::Instant::now();
        known.update(&s);
        one.push(start.elapsed().as_secs_f64() * 1000.0);
        // Every sent message of those 20 chunks changed.
        let chunks: HashSet<Id> = some.iter().map(|id| chunk_of(*id)).collect();
        for id in in_sent.iter().filter(|id| chunks.contains(&chunk_of(**id))) {
            s.mailbox.message_mut(*id).unwrap().body.text.push('.');
        }
        s.mailbox_changed();
        let start = std::time::Instant::now();
        known.update(&s);
        whole.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    one.sort_by(|a, b| a.total_cmp(b));
    whole.sort_by(|a, b| a.total_cmp(b));
    println!(
        "{n} messages, a fifth sent, 20 chunks changed: one message each {:.2} ms; the chunks whole (as before) {:.2} ms (medians of nine)",
        one[4], whole[4]
    );
}
