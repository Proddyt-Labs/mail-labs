// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What [`RulesDue`] keeps of the map of messages, chunk by chunk (#2142): when a whole chunk goes,
//! and whether any message has a snooze, against the walk through them all that it stands for.

use std::sync::Arc;

use mailcraft_model::messages::CHUNK;
use mailcraft_model::{Id, Mailbox, Message, Messages, RulesWaiting, Snooze};
use proptest::prelude::*;

use crate::rules_due::RulesDue;

fn message(id: Id, waits: bool) -> Arc<Message> {
    Arc::new(Message { id, rules_waiting: waits.then(|| Box::new(RulesWaiting::default())), ..Default::default() })
}

/// Mail whose rules wait, gone with every other message of its chunk (deleted for good, say): what
/// was kept of that chunk goes too, and the chunk left isn't looked at again. One put back in its
/// place later is looked into anew.
#[test]
fn a_chunk_gone_takes_its_waiting_mail_along() {
    let (near, far) = (1, CHUNK + 1);
    let mut messages = Messages::new();
    for (id, waits) in [(near, true), (near + 1, false), (far, true), (far + 1, false)] {
        messages.insert(id, message(id, waits));
    }
    let mut due = RulesDue::default();
    assert_eq!(due.of(&messages), vec![near, far]);
    let checked = due.checked();
    assert_eq!(checked, 4);
    for id in [far, far + 1] {
        messages.remove(&id);
    }
    assert_eq!(messages.chunks().len(), 1);
    assert_eq!(due.of(&messages), vec![near]);
    assert_eq!(due.checked(), checked, "the chunk left is the same, not looked at again");
    messages.insert(far, message(far, true));
    assert_eq!(due.of(&messages), vec![near, far]);
    assert_eq!(due.checked(), checked + 1);
}

fn snoozed(id: Id, returned: Option<i64>) -> Arc<Message> {
    let snooze = Snooze { returned, ..Default::default() };
    Arc::new(Message { id, snooze: Some(snooze), ..Default::default() })
}

/// A look at a mailbox with no snooze that hasn't changed goes through no message, and one after a
/// change through the messages of the chunk that changed alone.
#[test]
fn no_snooze_is_found_without_a_walk_through_every_message() {
    let mut messages = Messages::new();
    for id in 1..4 * CHUNK {
        messages.insert(id, message(id, false));
    }
    let mut due = RulesDue::default();
    due.update(&messages);
    assert!(!due.any_snoozed());
    let all = due.checked();
    assert_eq!(all, messages.len() as u64);
    due.update(&messages);
    assert!(!due.any_snoozed());
    assert_eq!(due.checked(), all);
    messages.insert(CHUNK + 5, snoozed(CHUNK + 5, None));
    due.update(&messages);
    assert!(due.any_snoozed());
    assert_eq!(due.checked(), all + CHUNK);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    /// Whatever happens to the messages of a mailbox between two looks (one snoozed, come back, no
    /// longer snoozed, gone, or the mailbox as it was earlier put back, as Undo does), the answer
    /// is that of the walk through them all.
    #[test]
    fn any_snoozed_is_what_a_walk_through_every_message_finds(
        steps in proptest::collection::vec((0u8..6, 0..3 * CHUNK, any::<bool>()), 1..40)
    ) {
        let mut mb = Mailbox::default();
        let mut earlier = mb.messages.clone();
        let mut due = RulesDue::default();
        for (what, id, look) in steps {
            // (Few places in each chunk, so that a message is often one that is there.)
            let id = id / 256 * 256 + 1;
            match what {
                0 => { mb.messages.insert(id, message(id, false)); }
                1 => { mb.messages.insert(id, snoozed(id, None)); }
                2 => { mb.messages.insert(id, snoozed(id, Some(1))); }
                3 => { mb.messages.remove(&id); }
                4 => if let Ok(m) = mb.message_mut(id) { m.snooze = None; },
                _ => std::mem::swap(&mut earlier, &mut mb.messages),
            }
            if look {
                due.update(&mb.messages);
                prop_assert_eq!(due.any_snoozed(), mb.has_snoozes());
            }
        }
        due.update(&mb.messages);
        prop_assert_eq!(due.any_snoozed(), mb.has_snoozes());
    }
}
