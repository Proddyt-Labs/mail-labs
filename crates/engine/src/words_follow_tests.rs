// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The word index, brought in step through any run of changes, holds what a look at every message
//! would leave in it: messages come, go and change in several chunks at once, an earlier copy of
//! them is put back, as Undo does, and the background writes an older version of one.

use std::sync::Arc;

use mailcraft_model::messages::CHUNK;
use mailcraft_model::{Body, Mailbox, Message, Messages};
use proptest::prelude::*;

use super::tests::{Temp, found};
use super::*;

#[derive(Clone, Debug)]
enum Op {
    Put(Id, u8),
    Change(Id, u8),
    Remove(Id),
    Copy,
    Swap,
    /// The background writes the message as the copy has it.
    Background(Id),
    Step,
}

fn op() -> impl Strategy<Value = Op> {
    let id = || (1..5u64, 0..3u64).prop_map(|(chunk, at)| chunk * CHUNK + at);
    prop_oneof![
        5 => (id(), 0..4u8).prop_map(|(i, s)| Op::Put(i, s)),
        3 => (id(), 0..4u8).prop_map(|(i, s)| Op::Change(i, s)),
        3 => id().prop_map(Op::Remove),
        2 => Just(Op::Copy),
        2 => Just(Op::Swap),
        2 => id().prop_map(Op::Background),
        5 => Just(Op::Step),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn the_index_holds_what_a_look_at_every_message_leaves(ops in proptest::collection::vec(op(), 1..40)) {
        let temp = Temp::new("follow");
        let file = temp.file().with_extension("");
        let mut mb = Mailbox::with_local_account("avery@mail.example", "Avery");
        let account = mb.accounts.first().map(|a| a.id).unwrap_or_default();
        let folder = mb.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
        let mut copy = Messages::new();
        let mut words = Words::open(&file, Vec::new());
        words.wait();
        let read = |m: &Message, _: &mut ShownBudget<'_>| Some(m.body.text.clone());
        for op in ops.into_iter().chain([Op::Step]) {
            match op {
                Op::Put(id, s) => {
                    let body = Body { text: format!("Figures for week{s} attached."), html: None };
                    let m = Message { id, account, folder, subject: format!("Report {s}"), body, ..Default::default() };
                    mb.messages.insert(id, Arc::new(m));
                }
                Op::Change(id, s) => if let Some(m) = mb.messages.get_mut(&id) { Arc::make_mut(m).subject = format!("Report {s}"); },
                Op::Remove(id) => { mb.messages.remove(&id); }
                Op::Copy => copy = mb.messages.clone(),
                Op::Swap => std::mem::swap(&mut copy, &mut mb.messages),
                Op::Background(id) => if let Some(m) = copy.get(&id) { build(&words.shared, &file, vec![m.clone()], false); },
                Op::Step => {
                    prop_assert_eq!(words.in_step(&mb, &read).left, 0);
                    {
                        let guard = words.lock();
                        let index = guard.as_ref().unwrap();
                        for m in mb.messages.values() {
                            prop_assert!(index.current(m.id, fingerprint(m)), "message {} as it is", m.id);
                        }
                        prop_assert_eq!(index.len(), mb.messages.len(), "nothing else");
                        // (And each is found by its own words, in the part they are in, and by no other's.)
                        for s in 0..4u8 {
                            for (word, part) in [(format!("Report {s}"), words::SUBJECT), (format!("week{s}"), words::BODY)] {
                                let holds = |m: &Message| if part == words::BODY { m.body.text.contains(&word) } else { m.subject == word };
                                let expected: Vec<Id> = mb.messages.values().filter(|m| holds(m)).map(|m| m.id).collect();
                                prop_assert_eq!(found(index, &word, part), expected, "{}", word);
                            }
                        }
                    }
                    prop_assert_eq!(words.in_step(&mb, &read), InStep::default(), "nothing changed");
                }
            }
        }
    }
}
