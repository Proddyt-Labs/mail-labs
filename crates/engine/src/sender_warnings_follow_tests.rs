// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who the owner wrote to, followed through any run of changes, is what reading the whole mailbox
//! afresh finds: messages come, go, move in and out of Sent Items and change whom they went to,
//! in several chunks at once, and an earlier copy of them is put back, as Undo does. Invented
//! people.

use proptest::prelude::*;

use mailcraft_model::messages::CHUNK;
use mailcraft_model::{Address, Mailbox, Message};

use super::*;

#[derive(Clone, Debug)]
enum Op {
    /// A message put at this place, sent or not, to these two of a few people.
    Put(Id, bool, u8, u8),
    /// The message there changed in place: read or not, or moved.
    Read(Id),
    Move(Id, bool),
    Remove(Id),
    Copy,
    Swap,
    Look,
}

fn op() -> impl Strategy<Value = Op> {
    let id = || (1..5u64, 0..3u64).prop_map(|(chunk, at)| chunk * CHUNK + at);
    prop_oneof![
        5 => (id(), any::<bool>(), 0..5u8, 0..5u8).prop_map(|(i, sent, a, b)| Op::Put(i, sent, a, b)),
        2 => id().prop_map(Op::Read),
        2 => (id(), any::<bool>()).prop_map(|(i, sent)| Op::Move(i, sent)),
        3 => id().prop_map(Op::Remove),
        2 => Just(Op::Copy),
        2 => Just(Op::Swap),
        5 => Just(Op::Look),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn whoever_was_written_to_is_what_reading_afresh_finds(ops in proptest::collection::vec(op(), 1..50)) {
        let mb = Mailbox::with_local_account("avery@mail.example", "Avery");
        let account = mb.accounts.first().map(|a| a.id).unwrap_or_default();
        let sent = mb.folder_of_kind(account, FolderKind::Sent).unwrap();
        let inbox = mb.folder_of_kind(account, FolderKind::Inbox).unwrap();
        let folder = |out: bool| if out { sent } else { inbox };
        let person = |n: u8| Address::new(format!("Person {n}"), format!("Person{n}@Corp.example"));
        let mut s = Session::at(mb, 1_791_993_600, 0);
        let mut known = Known::default();
        let mut copy = s.mailbox.messages.clone();
        for op in ops.into_iter().chain([Op::Look]) {
            let messages = &mut s.mailbox.messages;
            match op {
                Op::Put(id, out, a, b) => {
                    let m = Message { id, account, folder: folder(out), to: vec![person(a)], cc: vec![person(b)], ..Default::default() };
                    messages.insert(id, Arc::new(m));
                }
                Op::Read(id) => if let Some(m) = messages.get_mut(&id) { Arc::make_mut(m).read ^= true; },
                Op::Move(id, out) => if let Some(m) = messages.get_mut(&id) { Arc::make_mut(m).folder = folder(out); },
                Op::Remove(id) => { messages.remove(&id); }
                Op::Copy => copy = messages.clone(),
                Op::Swap => std::mem::swap(&mut copy, messages),
                Op::Look => {
                    s.mailbox_changed();
                    let people = |k: &Known| k.written_to.keys().cloned().collect::<HashSet<String>>();
                    let (before, generation) = (people(&known), known.generation);
                    let first = known.at.is_none();
                    known.update(&s);
                    let mut afresh = Known::default();
                    afresh.update(&s);
                    prop_assert_eq!(&known.written_to, &afresh.written_to);
                    prop_assert!(first || (known.generation != generation) == (people(&known) != before), "said it changed when the people did");
                }
            }
        }
    }
}
