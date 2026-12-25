// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What [`RulesDue`] keeps of the map of messages, chunk by chunk (#2142), when a whole chunk goes.

use std::sync::Arc;

use mailcraft_model::messages::CHUNK;
use mailcraft_model::{Id, Message, Messages, RulesWaiting};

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
