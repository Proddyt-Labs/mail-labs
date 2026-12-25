// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The keys, the recovery key and the cipher on their own; the mailbox on disk is
//! `store_sealed_tests.rs`.

use proptest::prelude::*;

use super::*;

fn vault() -> Vault {
    Vault::new(MailboxId::random().unwrap(), &MailboxKey::random().unwrap()).unwrap()
}

#[test]
fn a_recovery_key_comes_back_however_it_is_typed() {
    let key = MailboxKey::random().unwrap();
    let said = key.recovery();
    let groups: Vec<&str> = said.split('-').collect();
    assert_eq!(groups.len(), RECOVERY_GROUPS);
    assert!(groups.iter().all(|g| g.len() == 4), "{groups:?}");
    let same = |text: &str| MailboxKey::from_recovery(text).unwrap().0 == key.0;
    assert!(same(&said) && same(&said.to_lowercase()) && same(&said.replace('-', " ")) && same(&format!("  {}\n", said.replace('-', ""))));
    // A digit taken for the letter it looks like.
    assert!(same(&said.replace('0', "o").replace('1', "l")));
    assert!(key.has_group(1, groups[0]) && key.has_group(14, &format!(" {} ", groups[13].to_lowercase())));
    assert!(!key.has_group(0, groups[0]) && !key.has_group(15, groups[0]) && !key.has_group(1, ""));
    assert_eq!(MailboxKey::from_recovery("").err(), Some(BadRecovery::Length(0)));
    assert_eq!(MailboxKey::from_recovery(&said.replacen(groups[3], "UUUU", 1)).err(), Some(BadRecovery::Digit));
}

#[test]
fn a_mistyped_recovery_key_is_said_to_be_one() {
    let said = MailboxKey::random().unwrap().recovery().replace('-', "");
    for at in 0..said.len() {
        let mut typed: Vec<char> = said.chars().collect();
        typed[at] = if typed[at] == '7' { '8' } else { '7' };
        let typed: String = typed.into_iter().collect();
        assert_eq!(MailboxKey::from_recovery(&typed).err(), Some(BadRecovery::Check), "digit {at}");
    }
}

#[test]
fn nothing_of_a_key_is_in_what_is_logged() {
    let key = MailboxKey::random().unwrap();
    let vault = Vault::new(MailboxId::random().unwrap(), &key).unwrap();
    assert_eq!(format!("{key:?}"), "MailboxKey(..)");
    assert_eq!(format!("{vault:?}"), format!("Vault({})", vault.id().hex()));
}

#[test]
fn a_piece_opens_only_as_what_it_is_where_it_belongs() {
    let (vault, other) = (vault(), vault());
    let bytes = b"Quarterly figures".repeat(40);
    let sealed = vault.seal(Role::Content, b"here", &bytes).unwrap();
    assert_eq!(sealed.len() as u64, bytes.len() as u64 + EXTRA);
    assert_eq!(vault.open(Role::Content, b"here", sealed.clone()).as_deref(), Some(bytes.as_slice()));
    assert!(vault.open(Role::Content, b"there", sealed.clone()).is_none(), "moved");
    assert!(vault.open(Role::Document, b"here", sealed.clone()).is_none(), "taken for something else");
    assert!(other.open(Role::Content, b"here", sealed.clone()).is_none(), "another mailbox's");
    for at in 0..sealed.len() {
        let mut spoilt = sealed.clone();
        spoilt[at] ^= 1;
        assert!(vault.open(Role::Content, b"here", spoilt).is_none(), "byte {at}");
    }
    for len in 0..sealed.len() {
        assert!(vault.open(Role::Content, b"here", sealed[..len].to_vec()).is_none(), "cut to {len}");
    }
    // The same bytes again are other bytes on disk: nothing tells that two pieces are the same.
    assert_ne!(vault.seal(Role::Content, b"here", &bytes).unwrap(), sealed);
    assert!(vault.open(Role::Content, b"", vault.seal(Role::Content, b"", b"").unwrap()).is_some_and(|b| b.is_empty()));
}

#[test]
fn names_are_the_keys_own() {
    let (one, two) = (vault(), vault());
    let digest = [7u8; 32];
    assert_eq!(one.name(Role::Content, &digest), one.name(Role::Content, &digest));
    assert_ne!(one.name(Role::Content, &digest), digest);
    assert_ne!(one.name(Role::Content, &digest), one.name(Role::Document, &digest));
    assert_ne!(one.name(Role::Content, &digest), two.name(Role::Content, &digest));
}

#[test]
fn a_header_is_checked_whole_against_the_key() {
    let key = MailboxKey::random().unwrap();
    let vault = Vault::new(MailboxId::random().unwrap(), &key).unwrap();
    let (head, ..) = vault.new_file(5).unwrap();
    assert_eq!(head.len() as u64, HEADER_LEN);
    let read = |bytes: &[u8]| Header::read(bytes).unwrap();
    assert!(vault.fits(&read(&head).unwrap()));
    // Another key for the same mailbox.
    assert!(!Vault::new(vault.id(), &MailboxKey::random().unwrap()).unwrap().fits(&read(&head).unwrap()));
    for at in 16..head.len() {
        let mut spoilt = head.clone();
        spoilt[at] ^= 1;
        assert!(!read(&spoilt).is_ok_and(|h| vault.fits(&h)), "byte {at}");
    }
    assert!(Header::read(b"MailCraft index\n").is_none());
    assert!(read(&head[..100]).is_err(), "cut short");
    let mut newer = head.clone();
    newer[16] = 2;
    assert_eq!(read(&newer).err().as_deref(), Some(crate::io::NEWER));
}

#[test]
fn a_record_opens_only_in_its_turn() {
    let vault = vault();
    let (head, mut writing, chain) = vault.new_file(5).unwrap();
    let head = Header::read(&head).unwrap().unwrap();
    let mut records = Vec::new();
    for text in ["one", "two", "three"] {
        let mut payload = text.as_bytes().to_vec();
        let tag = writing.seal(b"frame", &mut payload).unwrap();
        payload.extend_from_slice(&tag);
        records.push(payload);
    }
    let first = || vault.first_segment(&head).unwrap().0;
    let mut reading = first();
    for (record, text) in records.iter().zip(["one", "two", "three"]) {
        let mut record = record.clone();
        assert!(reading.open(b"frame", &mut record));
        assert!(record.starts_with(text.as_bytes()));
    }
    assert!(!first().open(b"frame", &mut records[1].clone()), "out of its turn");
    assert!(!first().open(b"other", &mut records[0].clone()), "under another frame");
    // The next segment: its key depends on its salt, and on all before it.
    let (salt, mut second, _) = vault.new_segment(&chain).unwrap();
    let mark = second.mark(b"frame", &salt).unwrap();
    assert!(vault.next_segment(&chain, &salt).unwrap().0.is_marked(b"frame", &salt, mark));
    let (_, _, later) = vault.new_segment(&chain).unwrap();
    assert!(!vault.next_segment(&later, &salt).unwrap().0.is_marked(b"frame", &salt, mark), "after another save");
    let (elsewhere, ..) = vault.new_file(5).unwrap();
    let (_, elsewhere) = vault.first_segment(&Header::read(&elsewhere).unwrap().unwrap()).unwrap();
    assert!(!vault.next_segment(&elsewhere, &salt).unwrap().0.is_marked(b"frame", &salt, mark), "in another file");
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    #[test]
    fn any_piece_comes_back(bytes in proptest::collection::vec(any::<u8>(), 0..4_000), place in proptest::collection::vec(any::<u8>(), 0..50)) {
        let vault = vault();
        let sealed = vault.seal(Role::Block, &place, &bytes).unwrap();
        prop_assert_eq!(vault.open(Role::Block, &place, sealed), Some(bytes));
    }

    #[test]
    fn arbitrary_bytes_are_no_piece_and_no_panic(bytes in proptest::collection::vec(any::<u8>(), 0..400)) {
        prop_assert!(vault().open(Role::Content, b"", bytes).is_none());
    }

    #[test]
    fn arbitrary_headers_never_panic(tail in proptest::collection::vec(any::<u8>(), 0..200)) {
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&tail);
        if let Some(Ok(head)) = Header::read(&bytes) {
            prop_assert!(!vault().fits(&head));
        }
    }

    #[test]
    fn any_key_is_written_down_and_read_back(key in any::<[u8; 32]>()) {
        let key = MailboxKey(Zeroizing::new(key));
        prop_assert!(MailboxKey::from_recovery(&key.recovery()).unwrap().0 == key.0);
    }

    #[test]
    fn arbitrary_text_is_no_recovery_key_and_no_panic(text in "\\PC{0,80}") {
        prop_assert!(MailboxKey::from_recovery(&text).is_err());
    }
}
