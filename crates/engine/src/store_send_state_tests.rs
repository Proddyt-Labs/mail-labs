// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2424: what a message keeps of how it is to be sent (Encrypt, Digitally sign, kept on this
//! computer alone) is in a file no build before it opens: one that would open it reads past what
//! it doesn't know, and sends in the clear what was to go Encrypted. The addresses and keys are
//! invented.

use std::fs;

use mailcraft_model::Message;
use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::{EncryptTo, Encryption};
use mailcraft_model::signing::SigningKey;

use super::*;

/// The last format the builds without this send state wrote and read.
const BEFORE_SEND_STATE: u32 = 4;

/// A mailbox whose first message is queued to go Encrypted and signed, and whose second is a
/// draft kept on this computer alone.
fn with_send_state() -> Mailbox {
    let mut mb = mailbox(3);
    let ids: Vec<Id> = mb.messages.keys().copied().collect();
    let mut queued = Message::clone(mb.message(ids[0]).unwrap());
    queued.encrypt_with = Some(Encryption {
        format: SignatureFormat::Smime,
        recipients: vec![EncryptTo { address: "rowan@example.org".into(), fingerprint: "AB".repeat(32), key: Arc::new(vec![1, 2, 3]), own: false }],
        own_address: "avery@example.org".into(),
    });
    queued.sign_with = Some(SigningKey { format: SignatureFormat::Smime, fingerprint: "CD".repeat(32), label: "Avery".into() });
    mb.messages.insert(ids[0], Arc::new(queued));
    let mut draft = Message::clone(mb.message(ids[1]).unwrap());
    (draft.draft, draft.local_only) = (true, true);
    mb.messages.insert(ids[1], Arc::new(draft));
    mb
}

#[test]
fn a_file_with_send_state_is_one_the_builds_before_refuse() {
    let tmp = Temp::new("send-state");
    let path = tmp.file();
    let mb = with_send_state();
    save(&path, &mb).unwrap();
    let format = crate::store_before::format_on_disk(&path).unwrap().unwrap();
    assert!(format > BEFORE_SEND_STATE, "format {format}");
    // A build that reads up to the format before says so rather than opening it.
    let head = fs::read(&path).unwrap();
    assert!(index::VERSION > BEFORE_SEND_STATE && head.get(16..20) == Some(&format.to_le_bytes()[..]));
    // And this one reads it back whole.
    clear_cache();
    let opened = open(&path).unwrap().mailbox;
    for (id, m) in &mb.messages {
        let back = opened.message(*id).unwrap();
        assert_eq!((&back.encrypt_with, &back.sign_with, back.local_only), (&m.encrypt_with, &m.sign_with, m.local_only));
    }
}

#[test]
fn a_file_of_the_format_before_opens_and_is_written_anew_the_old_one_kept() {
    let tmp = Temp::new("send-state-before");
    let path = tmp.file();
    let mb = mailbox(3);
    save(&path, &mb).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.splice(16..20, BEFORE_SEND_STATE.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    clear_cache();
    let opened = open_for_window(&path, &OpenProgress::default()).unwrap();
    assert_eq!(opened.mailbox.messages.len(), 3);
    assert_eq!(crate::store_before::format_on_disk(&path).unwrap(), Some(INDEX_VERSION));
    let before = fs::read_dir(&tmp.0).unwrap().flatten().find(|e| e.file_name().to_string_lossy().contains(".before-")).unwrap();
    assert_eq!(fs::read(before.path()).unwrap(), bytes);
}

#[test]
fn a_file_of_the_format_before_only_read_is_written_whole_in_this_one_at_its_next_save() {
    let tmp = Temp::new("send-state-save");
    let path = tmp.file();
    save(&path, &mailbox(3)).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes.splice(16..20, BEFORE_SEND_STATE.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    clear_cache();
    // Opened as the command line and an agent open it, then given send state: never appended to
    // the file of the format before.
    let mut mb = open(&path).unwrap().mailbox;
    let id = *mb.messages.keys().next().unwrap();
    let mut m = Message::clone(mb.message(id).unwrap());
    (m.draft, m.local_only) = (true, true);
    mb.messages.insert(id, Arc::new(m));
    assert!(save(&path, &mb).unwrap().compacted);
    assert_eq!(crate::store_before::format_on_disk(&path).unwrap(), Some(INDEX_VERSION));
}
