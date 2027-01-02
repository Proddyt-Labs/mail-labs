// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What goes to other people carries none of this mailbox's own marks (#2350); the copy kept here
//! keeps them.

use mailcraft_model::{Address, FlagStatus, Message};

use crate::{WriteOptions, write, write_to_send};

fn marked(flag: FlagStatus) -> Message {
    Message {
        from: Address { name: String::new(), email: "ada@example.org".into() },
        to: vec![Address { name: String::new(), email: "bob@example.org".into() }],
        subject: "Hello".into(),
        date: 1_700_000_000_000,
        read: true,
        answered: true,
        flag,
        ..Message::default()
    }
}

fn has(bytes: &[u8], field: &str) -> bool {
    String::from_utf8_lossy(bytes).lines().any(|l| l.to_ascii_lowercase().starts_with(&format!("{}:", field.to_ascii_lowercase())))
}

#[test]
fn sent_mail_leaves_the_mailboxs_marks_here() {
    let opts = WriteOptions::default();
    for flag in [FlagStatus::Flagged, FlagStatus::Complete] {
        let m = marked(flag);
        let kept = write(&m, &opts);
        assert!(has(&kept, "Status") && has(&kept, "X-Status"), "the copy kept here keeps its marks");
        let sent = write_to_send(&m, &opts);
        for field in ["Status", "X-Status", "X-MailCraft-Flag"] {
            assert!(!has(&sent, field), "{field} went out with {flag:?}");
        }
        assert!(has(&sent, "Subject"), "the rest of the message is there");
    }
    assert!(has(&write(&marked(FlagStatus::Complete), &opts), "X-MailCraft-Flag"));
}
