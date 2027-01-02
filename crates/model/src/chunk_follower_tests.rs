// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a [`ChunkFollower`] keeps is what reading every message afresh finds, through any run of
//! changes, and only the chunks changed since are read for it.

use std::sync::Arc;

use proptest::prelude::*;

use crate::chunk_follower::ChunkFollower;
use crate::messages::{CHUNK, Chunk};
use crate::{Id, Message, Messages};

/// What the tests keep of a chunk: each of its messages with its subject.
type Read = Vec<(Id, String)>;

fn message(id: Id, subject: &str) -> Arc<Message> {
    Arc::new(Message { id, subject: subject.into(), ..Default::default() })
}

fn read(chunk: &Chunk) -> Read {
    chunk.iter().map(|(id, m)| (*id, m.subject.clone())).collect()
}

/// Every message, read afresh.
fn afresh(messages: &Messages) -> Read {
    messages.iter().map(|(id, m)| (*id, m.subject.clone())).collect()
}

/// `follower` brought up to date with `messages`: how many chunks were gone and how many read.
fn step(follower: &mut ChunkFollower<Read>, messages: &Messages) -> (usize, usize) {
    let step = follower.step(messages);
    let counts = (step.gone.len(), step.changed.len());
    for changed in step.changed {
        follower.keep(changed.chunk, read(changed.chunk));
    }
    let kept: Read = follower.values().flatten().cloned().collect();
    assert_eq!(kept, afresh(messages));
    assert_eq!(follower.len(), messages.chunks().len());
    counts
}

/// One message in each of `n` chunks.
fn spread(n: u64) -> Messages {
    (0..n).map(|c| (c * CHUNK + 1, message(c * CHUNK + 1, "first"))).collect()
}

fn change(messages: &mut Messages, id: Id, subject: &str) {
    Arc::make_mut(messages.get_mut(&id).unwrap()).subject = subject.into();
}

/// With no copy of the map, a change would be made in place if the follower didn't know the chunk:
/// each is seen all the same, one after another.
#[test]
fn a_change_is_seen_with_no_copy_of_the_map() {
    let mut messages = spread(3);
    let mut follower = ChunkFollower::default();
    assert_eq!(step(&mut follower, &messages), (0, 3));
    assert_eq!(step(&mut follower, &messages), (0, 0), "nothing changed, nothing read");
    for subject in ["second", "third", "fourth"] {
        change(&mut messages, 1, subject);
        assert_eq!(step(&mut follower, &messages), (0, 1), "{subject}");
    }
}

#[test]
fn an_undo_reads_only_what_the_change_touched() {
    let mut messages = spread(4);
    let mut follower = ChunkFollower::default();
    step(&mut follower, &messages);
    let before = messages.clone();
    change(&mut messages, CHUNK + 1, "changed");
    step(&mut follower, &messages);
    assert_eq!(step(&mut follower, &before), (0, 1), "the undo");
    assert_eq!(step(&mut follower, &messages), (0, 1), "the redo");
    let earlier = messages.clone();
    change(&mut messages, 1, "never seen");
    assert_eq!(step(&mut follower, &earlier), (0, 0), "undone before a step saw it");
}

/// The other mailbox has the same ids, and the first is gone from memory when it is looked at: its
/// chunks can't be taken for those of the first.
#[test]
fn another_mailbox_is_read_whole() {
    let mut messages = spread(4);
    let mut follower = ChunkFollower::default();
    step(&mut follower, &messages);
    messages = spread(3);
    assert_eq!(step(&mut follower, &messages), (1, 3));
    messages.clear();
    assert_eq!(step(&mut follower, &messages), (3, 0));
    assert!(follower.is_empty());
}

#[test]
fn a_chunk_gone_is_given_once_with_what_was_kept_of_it() {
    let mut messages = spread(2);
    let mut follower = ChunkFollower::default();
    step(&mut follower, &messages);
    let id = CHUNK + 1;
    messages.remove(&id);
    let gone = follower.step(&messages);
    assert_eq!(gone.gone, vec![vec![(id, "first".to_string())]]);
    assert!(gone.changed.is_empty(), "the chunk left is the same");
    assert_eq!(step(&mut follower, &messages), (0, 0), "given once");
    messages.insert(id, message(id, "back"));
    let back = follower.step(&messages);
    assert!(back.gone.is_empty());
    assert_eq!(back.changed.iter().map(|c| c.was.is_some()).collect::<Vec<_>>(), [false], "nothing kept of it");
}

#[test]
fn a_chunk_not_kept_is_given_again() {
    let mut messages = spread(3);
    let mut follower = ChunkFollower::default();
    step(&mut follower, &messages);
    change(&mut messages, 1, "changed");
    for first in [true, false] {
        let given = follower.step(&messages);
        assert_eq!(given.changed.len(), 1);
        assert_eq!(given.changed[0].was.is_some(), first, "what was kept is given with it once");
        assert!(!follower.contains_key(&Messages::chunk_key(1)));
    }
    assert_eq!(step(&mut follower, &messages), (0, 1));
    follower.look_again(2 * CHUNK + 7);
    assert_eq!(step(&mut follower, &messages), (0, 1), "asked for");
    follower.clear();
    assert_eq!(step(&mut follower, &messages), (0, 3), "all asked for");
}

/// A follower holds no message in memory.
#[test]
fn the_messages_followed_are_let_go_of() {
    let messages = spread(1);
    let mut follower = ChunkFollower::default();
    step(&mut follower, &messages);
    let held = Arc::downgrade(messages.get(&1).unwrap());
    drop(messages);
    assert!(held.upgrade().is_none());
}

#[derive(Clone, Debug)]
enum Op {
    Insert(Id, u8),
    Remove(Id),
    Change(Id, u8),
    /// The messages at every nth id go.
    Retain(u8),
    ChangeAll(u8),
    /// A copy to go back to, as every command keeps.
    Copy,
    /// The copy and the map change places: an undo, or a redo.
    Swap,
    /// The copy is let go of: the map alone has its chunks.
    Drop,
    /// Another mailbox, with some of the same ids.
    Other(u8),
    LookAgain(Id),
    /// A step, in which the chunks whose bit is set aren't kept.
    Step(u8),
}

fn op() -> impl Strategy<Value = Op> {
    let id = || (0..5u64, 0..3u64).prop_map(|(chunk, at)| chunk * CHUNK + at);
    prop_oneof![
        5 => (id(), any::<u8>()).prop_map(|(i, s)| Op::Insert(i, s)),
        4 => id().prop_map(Op::Remove),
        5 => (id(), any::<u8>()).prop_map(|(i, s)| Op::Change(i, s)),
        1 => any::<u8>().prop_map(Op::Retain),
        1 => any::<u8>().prop_map(Op::ChangeAll),
        3 => Just(Op::Copy),
        3 => Just(Op::Swap),
        2 => Just(Op::Drop),
        1 => any::<u8>().prop_map(Op::Other),
        1 => id().prop_map(Op::LookAgain),
        8 => prop_oneof![2 => Just(0), 1 => any::<u8>()].prop_map(Op::Step),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    /// Whatever happens between two steps, and whichever chunks a step leaves unfinished: a total
    /// that takes off what a step gives back and adds what it reads is that of a full recount.
    #[test]
    fn what_is_kept_is_what_a_full_recount_finds(ops in proptest::collection::vec(op(), 1..60)) {
        let mut messages = Messages::new();
        let mut copy = Messages::new();
        let mut follower: ChunkFollower<Read> = ChunkFollower::default();
        for op in ops.into_iter().chain([Op::Step(0)]) {
            match op {
                Op::Insert(id, s) => { messages.insert(id, message(id, &s.to_string())); }
                Op::Remove(id) => { messages.remove(&id); }
                Op::Change(id, s) => if messages.contains_key(&id) { change(&mut messages, id, &s.to_string()) },
                Op::Retain(n) => messages.retain(|id, _| !id.is_multiple_of(u64::from(n.max(2)))),
                Op::ChangeAll(s) => for m in messages.values_mut() { Arc::make_mut(m).subject = s.to_string(); },
                Op::Copy => copy = messages.clone(),
                Op::Swap => std::mem::swap(&mut copy, &mut messages),
                Op::Drop => copy = Messages::new(),
                Op::Other(s) => messages = (0..4).map(|c| (c * CHUNK, message(c * CHUNK, &s.to_string()))).collect(),
                Op::LookAgain(id) => follower.look_again(id),
                Op::Step(unfinished) => {
                    let had = follower.values().map(Vec::len).sum::<usize>();
                    let step = follower.step(&messages);
                    let given = step.gone.iter().chain(step.changed.iter().filter_map(|c| c.was.as_ref())).map(Vec::len).sum::<usize>();
                    prop_assert_eq!(follower.values().map(Vec::len).sum::<usize>() + given, had, "each thing kept is given back once");
                    // What is left stands for chunks that hold the same messages; what is given, for the rest.
                    let mut all: Read = follower.values().flatten().cloned().collect();
                    all.extend(step.changed.iter().flat_map(|c| read(c.chunk)));
                    all.sort();
                    prop_assert_eq!(all, afresh(&messages));
                    for (n, changed) in step.changed.into_iter().enumerate() {
                        if unfinished & (1 << (n % 8)) == 0 {
                            follower.keep(changed.chunk, read(changed.chunk));
                        }
                    }
                    if unfinished == 0 {
                        let kept: Read = follower.values().flatten().cloned().collect();
                        prop_assert_eq!(kept, afresh(&messages));
                        let again = follower.step(&messages);
                        prop_assert!(again.gone.is_empty() && again.changed.is_empty(), "nothing changed, nothing given");
                    }
                }
            }
        }
    }
}
