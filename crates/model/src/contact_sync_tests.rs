// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::collections::BTreeSet;

use proptest::prelude::*;

use crate::contact_sync::{
    ContactChange, ContactChangeKind, ContactField, ContactFolder, ContactResult, EWS_CONTACT_READER, EWS_CONTACTS_STAND, FolderOwner,
    MAX_CONTACT_CHANGES, MAX_CONTACT_FOLDERS, addresses_merged, in_their_order, same_value, wait_after,
};
use crate::{Account, Contact, Id, Labeled, Mailbox, Origin, PostalAddress};

fn ada() -> Contact {
    Contact { first: "Ada".into(), last: "Lovelace".into(), emails: vec![Labeled::new("work", "ada@example.org")], ..Default::default() }
}

#[test]
fn a_queue_and_its_folders_go_through_a_file_and_back() {
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    let shared = mb
        .add_contact_folder(ContactFolder {
            account,
            remote: "f-1".into(),
            name: "Sales".into(),
            owner: FolderOwner::Mailbox("sales@example.org".into()),
            delta: "https://graph.example.org/delta?token=x".into(),
            ..Default::default()
        })
        .unwrap();
    let id = mb.add_contact(Contact { folder: main, origin: Origin { account, id: "c-1".into(), ..Default::default() }, ..ada() });
    mb.contact_changes.push(ContactChange {
        account,
        kind: ContactChangeKind::Change,
        contact: id,
        folder: main,
        remote: "c-1".into(),
        fields: BTreeSet::from([ContactField::Last, ContactField::Categories]),
        base: Some(Box::new(ada())),
        attempts: 2,
        next_try: 1_800_000_000,
        ..Default::default()
    });
    mb.contact_place = Some(shared);
    let back: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    assert_eq!((&back.contact_folders, &back.contact_changes, back.contact_place), (&mb.contact_folders, &mb.contact_changes, mb.contact_place));
    assert_eq!(back.contact(id).unwrap().folder, main);
    assert!(back.clone().repair().is_empty());
}

#[test]
fn an_old_file_puts_its_accounts_contacts_in_their_main_folders() {
    // A file from before folders: a server's contact (origin) and one of this computer's.
    let mut old = Mailbox::default();
    let account = old.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let theirs = old.add_contact(Contact { origin: Origin { account, id: "c-1".into(), ..Default::default() }, ..ada() });
    let mine = old.add_contact(Contact { first: "Bo".into(), ..Default::default() });
    // An account that is gone: its contact is this computer's.
    let stray =
        old.add_contact(Contact { first: "Cy".into(), origin: Origin { account: 999, id: "x".into(), ..Default::default() }, ..Default::default() });
    let text = serde_json::to_string(&old).unwrap();
    assert!(!text.contains("contactFolders") && !text.contains("\"folder\""));
    let mut mb: Mailbox = serde_json::from_str(&text).unwrap();
    assert!(!mb.repair().is_empty());
    let main = mb.main_contact_folder(account).unwrap();
    assert_eq!(mb.contact_folder(main).map(|f| (f.writable, f.name.as_str(), f.is_main())), Some((true, "Contacts", true)));
    assert_eq!((mb.contact(theirs).unwrap().folder, mb.contact(mine).unwrap().folder, mb.contact(stray).unwrap().folder), (main, 0, 0));
    // Once is enough.
    assert!(mb.repair().is_empty());
}

#[test]
fn folders_and_changes_are_capped() {
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    for n in 0..MAX_CONTACT_FOLDERS {
        assert!(mb.add_contact_folder(ContactFolder { account, remote: format!("f-{n}"), ..Default::default() }).is_some());
    }
    assert!(mb.add_contact_folder(ContactFolder { account, remote: "one too many".into(), ..Default::default() }).is_none());
    assert!(mb.add_contact_folder(ContactFolder { account: 4242, ..Default::default() }).is_none(), "no such account");
    // A file with more than that, and more changes than may wait: cut, and said.
    let mut file = mb.clone();
    let copy = file.contact_folders[0].clone();
    file.contact_folders.push(ContactFolder { id: 1_000_000, ..copy });
    let folder = file.contact_folders[0].id;
    file.contact_changes = vec![ContactChange { account, folder, contact: 4_242, sent: true, ..Default::default() }; MAX_CONTACT_CHANGES + 1];
    let said = file.repair();
    assert!(said.iter().any(|l| l.contains("folders")) && said.iter().any(|l| l.contains("cut")), "{said:?}");
    assert_eq!((file.contact_folders.len(), file.contact_changes.len()), (MAX_CONTACT_FOLDERS, MAX_CONTACT_CHANGES));
}

/// Review of #1934: a folder whose id is out of range is dropped (its id could be given out
/// again), and a contact given a new key keeps the change waiting for it.
#[test]
fn repair_drops_folders_out_of_range_and_keeps_a_rehomed_contacts_change() {
    const TOO_BIG: crate::Id = (1 << 53) + 1;
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    mb.contact_folders.push(ContactFolder { id: TOO_BIG, account, remote: "f-big".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    mb.contacts.insert(TOO_BIG + 1, std::sync::Arc::new(Contact { id: TOO_BIG + 1, folder: main, ..ada() }));
    mb.contact_changes.push(ContactChange { account, kind: ContactChangeKind::Create, contact: TOO_BIG + 1, folder: main, ..Default::default() });
    let mut text: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    text.repair();
    assert!(text.contact_folders.iter().all(|f| f.id <= 1 << 53));
    let moved = text.contacts.values().find(|c| c.first == "Ada").unwrap().id;
    assert!(moved <= 1 << 53);
    assert_eq!(text.contact_changes[0].contact, moved);
    // Two new folders get ids of their own.
    let a = text.add_contact_folder(ContactFolder { account, remote: "a".into(), ..Default::default() }).unwrap();
    let b = text.add_contact_folder(ContactFolder { account, remote: "b".into(), ..Default::default() }).unwrap();
    assert!(a != b && text.contact_folders.iter().filter(|f| f.id == a || f.id == b).count() == 2);
}

/// Review of #1937: only folders that can be kept count towards the cap; new keys never land on
/// an item still to be given one; a deletion waiting under a key out of range gets one in range.
#[test]
fn repair_counts_only_kept_folders_and_rehomes_without_losing_anything() {
    const MAX: crate::Id = 1 << 53;
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    mb.contact_folders.push(ContactFolder { id: 0, account, remote: "bad".into(), ..Default::default() });
    mb.contact_folders.push(ContactFolder { id: MAX + 9, account, remote: "big".into(), ..Default::default() });
    for n in 0..MAX_CONTACT_FOLDERS {
        let id = mb.alloc_id();
        mb.contact_folders.push(ContactFolder { id, account, remote: format!("f-{n}"), ..Default::default() });
    }
    let main = mb.contact_folders.last().map(|f| f.id).unwrap();
    // A contact at the top of the range, two above it, and two events above it whose keys the
    // contacts' new ones would reach.
    mb.contacts.insert(MAX, std::sync::Arc::new(Contact { id: MAX, ..ada() }));
    for k in [MAX + 1, MAX + 2] {
        mb.contacts.insert(k, std::sync::Arc::new(Contact { id: k, first: format!("c{k}"), ..Default::default() }));
    }
    for k in [MAX + 1, MAX + 3] {
        mb.events.insert(k, std::sync::Arc::new(crate::Event { id: k, title: format!("e{k}"), ..Default::default() }));
    }
    let base = Some(Box::new(ada()));
    mb.contact_changes.push(ContactChange {
        account,
        kind: ContactChangeKind::Delete,
        contact: MAX + 50,
        folder: main,
        remote: "c-9".into(),
        base,
        ..Default::default()
    });
    mb.repair();
    assert_eq!(mb.contact_folders.len(), MAX_CONTACT_FOLDERS);
    assert_eq!((mb.contacts.len(), mb.events.len()), (3, 2));
    assert_eq!(mb.contact_changes.len(), 1);
    // The deletion's key is the next one after every key given out: no item has it, and the
    // next new item doesn't get it.
    let id = mb.contact_changes[0].contact;
    let top = mb.contacts.keys().chain(mb.events.keys()).copied().max().unwrap();
    assert_eq!(id, top + 1);
    assert!(mb.clone().alloc_id() > id);
}

/// Review of #1934, second pass: what a file keeps of contacts folders and changes waiting.
/// A change waits only when it can still be sent, and the cap counts only those; a deletion's
/// key is never given out again; a folder kept is cut to size like one from a server, and a
/// folder given twice takes no room of its account's.
#[test]
fn repair_drops_before_it_caps_keeps_deletions_keys_and_tidies_folders() {
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    let here = mb.add_contact(Contact { folder: main, origin: Origin { account, id: "c-1".into(), ..Default::default() }, ..ada() });
    let sent = |contact| ContactChange { account, kind: ContactChangeKind::Create, folder: main, contact, sent: true, ..Default::default() };
    // Of a contact that is gone: a change, and a new contact never sent, go.
    let missing: Id = 1_000_000;
    let mut changes = vec![
        ContactChange {
            account,
            kind: ContactChangeKind::Change,
            contact: missing,
            folder: main,
            remote: "c-2".into(),
            base: Some(Box::new(ada())),
            fields: BTreeSet::from([ContactField::Last]),
            ..Default::default()
        },
        ContactChange { sent: false, ..sent(missing + 1) },
    ];
    // Then as many as may wait that can be sent: none of them is cut for the two above.
    changes.extend((0..MAX_CONTACT_CHANGES as Id).map(|n| sent(missing + 10 + n)));
    // A deletion of a contact whose key is above every other.
    let deleted: Id = 3_000_000;
    changes[2] = ContactChange { kind: ContactChangeKind::Delete, remote: "c-9".into(), base: Some(Box::new(ada())), ..sent(deleted) };
    mb.contact_changes = changes;
    // A folder with a name from outside, one whose owner isn't an address, and the main folder
    // given twice, ahead of a full set.
    let copy = mb.contact_folders[0].clone();
    mb.contact_folders.insert(0, copy);
    for n in 1..MAX_CONTACT_FOLDERS {
        let id = mb.alloc_id();
        let name = if n == 1 { format!("Sales\u{0}{}", "x".repeat(10_000)) } else { format!("f-{n}") };
        mb.contact_folders.push(ContactFolder { id, account, remote: format!("f-{n}"), name, ..Default::default() });
    }
    let odd = mb.alloc_id();
    let nobody = FolderOwner::Person("nobody".into());
    mb.contact_folders.insert(1, ContactFolder { id: odd, account, remote: "odd".into(), owner: nobody, ..Default::default() });
    let mut mb: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    mb.repair();
    assert_eq!(mb.contact_changes.len(), MAX_CONTACT_CHANGES);
    assert!(mb.contact_changes.iter().all(|c| c.contact != missing && c.contact != missing + 1));
    assert!(mb.contact_changes.iter().any(|c| c.contact == deleted && c.kind == ContactChangeKind::Delete));
    let next = mb.clone().alloc_id();
    assert!(next > deleted && next > missing + 10 + MAX_CONTACT_CHANGES as Id, "{next}");
    let fresh = mb.add_contact(Contact { first: "Bo".into(), ..Default::default() });
    assert!(mb.contact_changes.iter().all(|c| c.contact != fresh));
    // Folders: the twin goes without taking room, the one with no address goes, the rest stay.
    assert_eq!(mb.contact_folders.len(), MAX_CONTACT_FOLDERS);
    assert!(mb.contact_folder(odd).is_none());
    assert_eq!(mb.contact_folders.iter().filter(|f| f.id == main).count(), 1);
    let sales = mb.contact_folders.iter().find(|f| f.remote == "f-1").unwrap();
    assert!(sales.name.starts_with("Sales") && sales.name.chars().count() <= crate::MAX_NAME && !sales.name.contains('\u{0}'), "{}", sales.name);
    assert_eq!(mb.contact(here).map(|c| c.folder), Some(main));
    assert!(mb.repair().is_empty());
}

/// Re-review of #1944: a move's link to the contact it came from follows that one's new key, so
/// the deletion waiting for the move stays held.
#[test]
fn repair_gives_a_moves_link_the_new_key_of_the_contact_it_came_from() {
    const MAX: crate::Id = 1 << 53;
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    let team = mb.add_contact_folder(ContactFolder { account, remote: "f-team".into(), ..Default::default() }).unwrap();
    // Moved from main (its deletion waits, under a key out of range) into team (to be made
    // there), itself under a key out of range.
    mb.contacts.insert(MAX + 7, std::sync::Arc::new(Contact { id: MAX + 7, folder: team, moved_from: MAX + 3, ..ada() }));
    mb.contact_changes.push(ContactChange { account, kind: ContactChangeKind::Create, contact: MAX + 7, folder: team, ..Default::default() });
    let base = Some(Box::new(Contact { folder: main, origin: Origin { account, id: "c-ada".into(), ..Default::default() }, ..ada() }));
    mb.contact_changes.push(ContactChange {
        account,
        kind: ContactChangeKind::Delete,
        contact: MAX + 3,
        folder: main,
        remote: "c-ada".into(),
        base,
        ..Default::default()
    });
    let mut file: Mailbox = serde_json::from_str(&serde_json::to_string(&mb).unwrap()).unwrap();
    file.repair();
    let moved = file.contacts.values().next().unwrap();
    let delete = file.contact_changes.iter().find(|c| c.kind == ContactChangeKind::Delete).unwrap();
    assert!(moved.id <= MAX && delete.contact <= MAX);
    assert_eq!(moved.moved_from, delete.contact);
}

/// Review of #1935/#1936: a contact of an account that is gone is this computer's, and a change
/// that couldn't be sent or put back doesn't wait for ever.
#[test]
fn repair_frees_contacts_of_gone_accounts_and_drops_changes_that_cant_be_sent() {
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    let stray = mb.add_contact(Contact { origin: Origin { account: 999, id: "x".into(), ..Default::default() }, ..ada() });
    let id = mb.add_contact(Contact { folder: main, origin: Origin { account, id: "c-1".into(), ..Default::default() }, ..ada() });
    let change = |kind, remote: &str, base: bool, fields: &[ContactField]| ContactChange {
        account,
        kind,
        contact: id,
        folder: main,
        remote: remote.into(),
        base: base.then(|| Box::new(ada())),
        fields: fields.iter().copied().collect(),
        ..Default::default()
    };
    mb.contact_changes = vec![
        change(ContactChangeKind::Delete, "c-1", false, &[]),
        change(ContactChangeKind::Delete, "", true, &[]),
        change(ContactChangeKind::Change, "c-1", true, &[]),
        change(ContactChangeKind::Change, "c-1", false, &[ContactField::Last]),
        ContactChange { folder: 4242, ..change(ContactChangeKind::Create, "", false, &[]) },
        ContactChange { account: 999, ..change(ContactChangeKind::Create, "", false, &[]) },
        change(ContactChangeKind::Change, "c-1", true, &[ContactField::Last]),
        ContactChange { contact: 4_243, ..change(ContactChangeKind::Delete, "c-1", true, &[]) },
        change(ContactChangeKind::Create, "", false, &[]),
    ];
    let said = mb.repair();
    assert!(said.iter().any(|l| l.contains("couldn't be sent")), "{said:?}");
    assert_eq!(
        mb.contact_changes.iter().map(|c| c.kind).collect::<Vec<_>>(),
        [ContactChangeKind::Change, ContactChangeKind::Delete, ContactChangeKind::Create]
    );
    assert!(mb.contact(stray).unwrap().origin.is_local());
    assert!(mb.repair().is_empty());
}

#[test]
fn an_owner_from_outside_is_an_address_or_no_folder() {
    let bad = ContactFolder { owner: FolderOwner::Mailbox("not an address".into()), ..Default::default() };
    assert!(bad.tidied().is_none());
    let good =
        ContactFolder { name: " ".into(), delta: "has space".into(), owner: FolderOwner::Person(" bo@example.org ".into()), ..Default::default() };
    let good = good.tidied().unwrap();
    assert_eq!((good.name.as_str(), good.delta.as_str(), good.owner.address()), ("Contacts", "", Some("bo@example.org")));
}

#[test]
fn statuses_map_as_for_events() {
    use ContactChangeKind::{Change, Create, Delete};
    use ContactResult::{Denied, Done, Failed, Gone, Refused};
    for (kind, status, result) in [
        (Create, 201, Some(Done)),
        (Change, 200, Some(Done)),
        (Delete, 204, Some(Done)),
        (Change, 404, Some(Gone)),
        (Delete, 410, Some(Gone)),
        (Change, 403, Some(Denied)),
        (Change, 401, None),
        (Create, 400, Some(Refused)),
        (Change, 409, Some(Refused)),
        (Create, 409, Some(Failed)),
        (Change, 412, Some(Refused)),
        (Create, 413, Some(Refused)),
        (Change, 429, Some(Failed)),
        (Change, 503, Some(Failed)),
        (Change, 0, Some(Failed)),
    ] {
        assert_eq!(ContactResult::of_status(kind, status), result, "{kind:?} {status}");
    }
}

#[test]
fn back_off_doubles_to_a_quarter_hour() {
    assert_eq!([1, 2, 3, 5, 6, 40].map(|n| wait_after(n, None)), [30, 60, 120, 480, 900, 900]);
    assert_eq!((wait_after(1, Some(600)), wait_after(1, Some(u32::MAX))), (600, 86_400));
}

fn person() -> impl Strategy<Value = Contact> {
    let word = prop::sample::select(vec!["", "a", "b"]);
    (
        word.clone(),
        word.clone(),
        word.clone(),
        word.clone(),
        word.clone(),
        prop::option::of(Just(mailcraft_time::Date { year: 2000, month: 1, day: 1 })),
        word,
    )
        .prop_map(|(first, last, company, notes, email, birthday, category)| Contact {
            first: first.into(),
            last: last.into(),
            company: company.into(),
            notes: notes.into(),
            emails: if email.is_empty() { Vec::new() } else { vec![Labeled::new("work", email)] },
            birthday,
            categories: if category.is_empty() { Vec::new() } else { vec![category.to_string()] },
            ..Default::default()
        })
}

/// Review of #1937 and #1934 (fourth round): a change waits only in a folder of its own
/// account, a change needs its contact (a new contact gone here only once sent), and a change
/// moved with its contact keeps it even when the new key is out of range too.
#[test]
fn repair_keeps_only_changes_that_can_go_to_their_own_accounts_folder() {
    const MAX: crate::Id = 1 << 53;
    let mut mb = Mailbox::default();
    let ada_account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let bo_account = mb.add_account(Account { email: "bo@example.org".into(), ..Default::default() });
    let adas = mb.ensure_main_contact_folder(ada_account).unwrap();
    let bos = mb.ensure_main_contact_folder(bo_account).unwrap();
    let id = mb.add_contact(Contact { folder: adas, ..ada() });
    let note = |kind, contact, folder, sent| ContactChange { account: ada_account, kind, contact, folder, sent, ..Default::default() };
    // At the top of the range, so the one moved gets a key out of range again.
    mb.contacts.insert(MAX, std::sync::Arc::new(Contact { id: MAX, folder: adas, ..ada() }));
    mb.contacts.insert(MAX + 5, std::sync::Arc::new(Contact { id: MAX + 5, first: "Big".into(), folder: adas, ..Default::default() }));
    mb.contact_changes = vec![
        note(ContactChangeKind::Create, id, bos, false),
        note(ContactChangeKind::Create, 4_242, adas, false),
        ContactChange {
            remote: "c-1".into(),
            base: Some(Box::new(ada())),
            fields: BTreeSet::from([ContactField::Last]),
            ..note(ContactChangeKind::Change, 4_243, adas, true)
        },
        ContactChange {
            remote: "c-2".into(),
            base: Some(Box::new(ada())),
            fields: BTreeSet::from([ContactField::Last]),
            ..note(ContactChangeKind::Change, MAX + 40, adas, true)
        },
        note(ContactChangeKind::Create, 4_244, adas, true),
        note(ContactChangeKind::Create, id, adas, false),
        note(ContactChangeKind::Create, MAX + 5, adas, false),
    ];
    mb.repair();
    let big = mb.contacts.values().find(|c| c.first == "Big").unwrap().id;
    assert_eq!(mb.contact_changes.iter().map(|c| c.contact).collect::<Vec<_>>(), [4_244, id, big]);
}

/// Review of #1934 (fifth round): a note must name its contact as it is. A new or changed
/// contact that is here is in the note's folder, a deleted one isn't, a new one has no server
/// name, and a sent one gone here names a contact.
#[test]
fn repair_drops_notes_that_dont_match_their_contact() {
    let mut mb = Mailbox::default();
    let account = mb.add_account(Account { email: "ada@example.org".into(), ..Default::default() });
    let main = mb.ensure_main_contact_folder(account).unwrap();
    let other = mb.add_contact_folder(ContactFolder { account, name: "Other".into(), writable: true, ..Default::default() }).unwrap();
    let id = mb.add_contact(Contact { folder: main, ..ada() });
    let note = |kind, contact, folder| ContactChange { account, kind, contact, folder, sent: true, ..Default::default() };
    let sent = |kind, folder| ContactChange {
        remote: "c-1".into(),
        base: Some(Box::new(ada())),
        fields: BTreeSet::from([ContactField::Last]),
        ..note(kind, id, folder)
    };
    mb.contact_changes = vec![
        note(ContactChangeKind::Create, id, other),
        sent(ContactChangeKind::Change, other),
        sent(ContactChangeKind::Delete, main),
        ContactChange { remote: "c-1".into(), ..note(ContactChangeKind::Create, id, main) },
        note(ContactChangeKind::Create, 0, main),
        // Kept: each as it should be.
        note(ContactChangeKind::Create, id, main),
        sent(ContactChangeKind::Change, main),
        sent(ContactChangeKind::Delete, other),
        note(ContactChangeKind::Create, 4_244, main),
    ];
    mb.repair();
    let kept: Vec<_> = mb.contact_changes.iter().map(|c| (c.kind, c.contact, c.folder)).collect();
    assert_eq!(
        kept,
        [
            (ContactChangeKind::Create, id, main),
            (ContactChangeKind::Change, id, main),
            (ContactChangeKind::Delete, id, other),
            (ContactChangeKind::Create, 4_244, main)
        ]
    );
}

proptest! {
    /// Changed in both places: what the owner changed is theirs, every other field the server's.
    #[test]
    fn a_merge_keeps_the_owners_fields_and_the_servers_rest(base in person(), mine in person(), theirs in person()) {
        let changed = ContactField::changed(&base, &mine);
        let merged = ContactField::merged(&mine, &theirs, &changed);
        for field in ContactField::ALL {
            let from = if changed.contains(&field) { &mine } else { &theirs };
            prop_assert!(!field.differs(&merged, from), "{field:?}");
        }
        // Nothing changed here: the server's version, whole.
        prop_assert_eq!(ContactField::merged(&base, &theirs, &ContactField::changed(&base, &base)), theirs.clone());
    }
}

/// #1917: what a server has no place for is said for a folder of an account whose server limits
/// places (Microsoft's), by position in the contact's own lists; never On this computer, nor for
/// a server that keeps every entry.
#[test]
fn local_only_names_what_the_server_has_no_place_for() {
    use crate::contact_sync::{LocalOnly, local_only};
    use crate::{AccountKind, OAuth, OAuthProvider, PostalAddress};
    let mut mb = Mailbox::default();
    let oauth = OAuth { provider: OAuthProvider::Microsoft, ..Default::default() };
    let ms = mb.add_account(Account { email: "ada@example.org".into(), kind: AccountKind::Microsoft, oauth: Some(oauth), ..Default::default() });
    let imap = mb.add_account(Account { email: "bo@example.org".into(), kind: AccountKind::Imap, ..Default::default() });
    let ms_folder = mb.ensure_main_contact_folder(ms).unwrap();
    let imap_folder = mb.ensure_main_contact_folder(imap).unwrap();
    let address = |label: &str, city: &str| PostalAddress { label: label.into(), city: city.into(), ..Default::default() };
    let many = Contact {
        // An empty one between is neither placed nor marked.
        emails: ["a", "", "b", "c", "d", "e"]
            .iter()
            .map(|n| Labeled::new("work", if n.is_empty() { String::new() } else { format!("{n}@example.org") }))
            .collect(),
        phones: vec![Labeled::new("mobile", "+44 7700 900001"), Labeled::new("mobile", "+44 7700 900002"), Labeled::new("home", "+44 20 7946 0001")],
        addresses: vec![address("home", "Leeds"), address("home", "York"), address("work", "Hull"), address("other", "Bath")],
        websites: vec!["https://a.example".into(), "https://b.example".into()],
        ..ada()
    };
    let at = |folder| Contact { folder, ..many.clone() };
    let expected = LocalOnly { emails: vec![4, 5], phones: vec![1], addresses: vec![3], websites: vec![1] };
    assert_eq!(local_only(&mb, &at(ms_folder)), expected);
    assert!(local_only(&mb, &at(0)).is_empty(), "On this computer: nothing is marked");
    assert!(local_only(&mb, &at(imap_folder)).is_empty(), "a server with no limit: nothing is marked");
    assert!(local_only(&mb, &Contact { folder: ms_folder, ..ada() }).is_empty(), "what fits isn't marked");
}

/// #1917: what an entry is measured against: a Microsoft account's Graph places, an Exchange
/// server's fixed keys; an account that keeps contacts some other way has no such limits.
#[test]
fn an_account_that_keeps_contacts_another_way_is_never_marked() {
    use crate::contact_sync::local_only;
    use crate::{AccountKind, OAuth, OAuthProvider};
    let mut mb = Mailbox::default();
    let microsoft = || Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
    let exchange = mb.add_account(Account { email: "ex@example.org".into(), kind: AccountKind::Exchange, oauth: microsoft(), ..Default::default() });
    let jmap = mb.add_account(Account { email: "jm@example.org".into(), kind: AccountKind::Jmap, oauth: microsoft(), ..Default::default() });
    // One that keeps contacts without Graph: its kind decides, not that it keeps contacts.
    assert!(mb.account(exchange).unwrap().keeps_contacts());
    assert!(!mb.account(exchange).unwrap().contacts_in_graph());
    assert!(!mb.account(jmap).unwrap().contacts_in_graph());
    let many = |folder: Id| Contact {
        folder,
        emails: (1..=5).map(|n| Labeled::new("work", format!("a{n}@example.org"))).collect(),
        websites: vec!["https://a.example".into(), "https://b.example".into()],
        ..ada()
    };
    // A server as far as MailCraft knows keeps every entry: nothing is marked.
    let jmap_folder = mb.ensure_main_contact_folder(jmap).unwrap();
    assert!(local_only(&mb, &many(jmap_folder)).is_empty());
    // The Exchange server has three address slots and one web page: the rest stays here.
    let exchange_folder = mb.ensure_main_contact_folder(exchange).unwrap();
    let marked = local_only(&mb, &many(exchange_folder));
    assert_eq!(marked.emails, [3, 4]);
    assert_eq!(marked.websites, [1]);
    // An Exchange archive keeps no contacts of its own (#2418): nothing syncs it, nothing is marked.
    let archive =
        mb.add_account(Account { email: "arc@example.org".into(), kind: AccountKind::Exchange, archive_of: Some(exchange), ..Default::default() });
    let archive_folder = mb.ensure_main_contact_folder(archive).unwrap();
    assert!(local_only(&mb, &many(archive_folder)).is_empty());
}

/// The places an Exchange server has (#962): each number whose label names a key of its own
/// takes it, the rest follow Graph's rule, and what doesn't fit stays on this computer.
#[test]
fn ews_places_fill_the_servers_fixed_keys() {
    use crate::contact_sync::{ews_places, keep_ews_overflow};
    let phones = vec![
        Labeled::new("mobile", "+1 1"),
        Labeled::new("home", "2"),
        Labeled::new("home", "3"),
        Labeled::new("home", "4"),
        Labeled::new("other", "5"),
        Labeled::new("work", "6"),
        Labeled::new("work", "7"),
        Labeled::new("work", "8"),
        Labeled::new("home fax", "9"),
        Labeled::new("pager", "10"),
    ];
    let places = ews_places(&[], &phones, &[], &[]);
    assert_eq!(
        places.phones,
        [
            (0, "MobilePhone"),
            (8, "HomeFax"),
            (9, "Pager"),
            (1, "HomePhone"),
            (2, "HomePhone2"),
            (4, "OtherTelephone"),
            (5, "BusinessPhone"),
            (6, "BusinessPhone2"),
        ]
    );
    assert!(!places.has_phone(3), "the third home number has no key left");
    assert!(!places.has_phone(7), "the third business number has no key left");
    // a merge keeps what the server has no key for: the third home number and the third
    // business number never left this computer, the server's copy comes back to compare with
    let old = Contact { phones: phones.clone(), ..ada() };
    let mut fresh = Contact {
        phones: vec![
            phones[0].clone(),
            phones[8].clone(),
            phones[9].clone(),
            phones[1].clone(),
            phones[2].clone(),
            phones[4].clone(),
            phones[5].clone(),
            phones[6].clone(),
        ],
        ..ada()
    };
    keep_ews_overflow(&mut fresh, &old, true);
    assert_eq!(fresh.phones.len(), 10, "what the server can't hold stays on this computer");
    assert_eq!((fresh.phones[8].value.as_str(), fresh.phones[9].value.as_str()), ("4", "8"));
    // Entries that still have no place there must not read as a change, or every download would
    // note the same one again.
    assert!(fresh.waiting.is_empty(), "{:?}", fresh.waiting);
}

/// E-mail keys carry labels of their own: a work address goes under `EmailAddress1`, which a read
/// labels back as "work", so an unchanged address keeps its label across a round trip. A second
/// one of a kind and what has no fitting label take the free keys in order; what has none left
/// stays on this computer.
#[test]
fn ews_email_keys_follow_their_labels() {
    use crate::contact_sync::ews_places;
    let places = ews_places(
        &[Labeled::new("other", "o@example.org"), Labeled::new("home", "h@example.org"), Labeled::new("work", "w@example.org")],
        &[],
        &[],
        &[],
    );
    assert_eq!(places.emails, [(0, "EmailAddress3"), (1, "EmailAddress2"), (2, "EmailAddress1")]);

    let crowded = [
        Labeled::new("work", "a@example.org"),
        Labeled::new("work", "b@example.org"),
        Labeled::new("school", "c@example.org"),
        Labeled::new("school", "d@example.org"),
    ];
    let places = ews_places(&crowded, &[], &[], &[]);
    assert_eq!(places.emails, [(0, "EmailAddress1"), (1, "EmailAddress2"), (2, "EmailAddress3")]);
    // the second work address takes the home key, the first unlabelled one the other key, and the
    // fourth has no key left — the (usize, key) pairs are what the writer and the clear pass use
}

/// One field that is as it was sent doesn't say that another one, taken back since, arrived: what
/// somebody made of that one stands, and is told. One that did arrive is taken back there too.
#[test]
fn a_field_that_matches_by_chance_says_nothing_of_another() {
    use crate::contact_sync::Unsure;
    let base = Contact { title: "Engineer".into(), company: "Old".into(), ..ada() };
    let sent = Contact { title: "Analyst".into(), company: "New".into(), ..ada() };
    let here = Contact { title: "Engineer".into(), ..sent.clone() };
    let unsure = Unsure { sent: Some(Box::new(sent.clone())), card: Some(Box::new(sent.clone())), ..Default::default() };
    let note = ContactChange {
        kind: ContactChangeKind::Change,
        fields: BTreeSet::from([ContactField::Company]),
        base: Some(Box::new(base)),
        unsure: Some(Box::new(unsure)),
        ..Default::default()
    };
    let theirs = Contact { title: "Judge".into(), ..sent.clone() };
    assert_eq!(note.stands(&here, &theirs), (BTreeSet::new(), true));
    assert_eq!(note.stands(&here, &sent), (BTreeSet::from([ContactField::Title]), false));
}

/// #2302: a second number of a kind the Exchange server has a key of its own for (a second mobile,
/// pager, fax and so on) has no place there, as Graph's rule has it for a second mobile. It isn't
/// sent as a business number, which the server would give back labelled "business": every kind,
/// and each spelling of it, the first number keeps the key and the second and third stay here.
#[test]
fn a_second_number_of_a_kind_with_its_own_ews_key_has_no_place() {
    use crate::contact_sync::ews_places;
    let kinds = [
        ("mobile", "mobile", "MobilePhone"),
        ("mobile", "cell", "MobilePhone"),
        ("pager", "pager", "Pager"),
        ("home fax", "homefax", "HomeFax"),
        ("work fax", "business fax", "BusinessFax"),
        ("office fax", "work fax", "BusinessFax"),
        ("fax", "other fax", "OtherFax"),
        ("assistant", "assistant", "AssistantPhone"),
        ("company", "company main", "CompanyMainPhone"),
        ("car", "car", "CarPhone"),
        ("callback", "callback", "Callback"),
        ("isdn", "isdn", "Isdn"),
        ("primary", "primary", "PrimaryPhone"),
        ("radio", "radio", "RadioPhone"),
        ("telex", "telex", "Telex"),
        ("tty", "tty/tdd", "TtyTddPhone"),
    ];
    for (first, second, key) in kinds {
        let phones = [Labeled::new(first, "+1 555 0101"), Labeled::new(second, "+1 555 0102"), Labeled::new(first, "+1 555 0103")];
        let places = ews_places(&[], &phones, &[], &[]);
        assert_eq!(places.phones, [(0, key)], "{first}, {second}, {first}");
        assert!(!places.has_phone(1), "a second {second} number isn't sent as a business one");
        assert!(!places.has_phone(2), "nor a third {first} one");
    }
}

/// #2302: a second mobile and a second pager coming before two work numbers don't take the
/// business keys from them: those go to the work numbers, which the server reads back as business
/// ones, and the second mobile and pager have no place, so they stay on this computer.
#[test]
fn a_second_mobile_or_pager_leaves_the_business_keys_to_the_work_numbers() {
    use crate::contact_sync::ews_places;
    let phones = vec![
        Labeled::new("mobile", "1"),
        Labeled::new("pager", "2"),
        Labeled::new("mobile", "3"),
        Labeled::new("pager", "4"),
        Labeled::new("work", "5"),
        Labeled::new("other", "6"),
        Labeled::new("work", "7"),
    ];
    let places = ews_places(&[], &phones, &[], &[]);
    assert_eq!(places.phones, [(0, "MobilePhone"), (1, "Pager"), (5, "OtherTelephone"), (4, "BusinessPhone"), (6, "BusinessPhone2")]);
    assert!(!places.has_phone(2) && !places.has_phone(3), "the second mobile and the second pager stay here");
}

/// #2302: the second of two mobiles stays on this computer with its label. The server holds
/// only the first; a download gives the second back to the contact as it was, marks it as kept
/// here, and the server's copy holds it too, so it doesn't read as a change on every download.
#[test]
fn a_second_mobile_stays_here_with_its_label() {
    use crate::AccountKind;
    use crate::contact_sync::{LocalOnly, keep_ews_overflow, local_only};
    let mut mb = Mailbox::default();
    let exchange = mb.add_account(Account { email: "ex@example.org".into(), kind: AccountKind::Exchange, ..Default::default() });
    let folder = mb.ensure_main_contact_folder(exchange).unwrap();
    let old = Contact { folder, phones: vec![Labeled::new("mobile", "+1 555 0101"), Labeled::new("mobile", "+1 555 0102")], ..ada() };
    assert_eq!(local_only(&mb, &old), LocalOnly { phones: vec![1], ..Default::default() }, "the second mobile is kept here only");
    // What the server holds after the write, read back: the first mobile alone.
    let mut fresh = Contact { phones: vec![Labeled::new("mobile", "+1 555 0101")], ..old.clone() };
    keep_ews_overflow(&mut fresh, &old, true);
    assert_eq!(fresh.phones, old.phones, "the second mobile is still here, still a mobile");
    assert!(fresh.waiting.is_empty(), "it has no place there, so nothing is to be sent");
}

/// #2302: a number an Exchange server written before #2302 never got stays here. [mobile A,
/// mobile B, work C, work D] went up as A in `MobilePhone`, B and C in the business keys, D kept
/// here; the answer came and the read after it failed, so nothing waits to go up and the contact
/// is as it was sent. The next read has A, B and C: D, which the rule of #2302 would give
/// `BusinessPhone2`, was never on the server and isn't taken for one the server let go.
#[test]
fn a_number_a_server_written_before_2302_never_had_stays_here() {
    use crate::contact_sync::keep_ews_overflow;
    let (a, b, c, d) = ("+1 555 0101", "+1 555 0102", "+1 555 0103", "+1 555 0104");
    let old =
        Contact { phones: vec![Labeled::new("mobile", a), Labeled::new("mobile", b), Labeled::new("work", c), Labeled::new("work", d)], ..ada() };
    let mut fresh = Contact { phones: vec![Labeled::new("mobile", a), Labeled::new("business", b), Labeled::new("business", c)], ..ada() };
    keep_ews_overflow(&mut fresh, &old, true);
    assert_eq!(fresh.phones.last(), Some(&Labeled::new("work", d)), "D is still here: {:?}", fresh.phones);
    assert!(fresh.waiting.is_empty(), "it has no place there still, so nothing is to be sent");
    // Read back as #2302 writes it (A, C and D there, B kept here), a number the server lets go
    // goes here too.
    let old = Contact {
        phones: vec![Labeled::new("mobile", a), Labeled::new("business", c), Labeled::new("business", d), Labeled::new("mobile", b)],
        ..ada()
    };
    let mut fresh = Contact { phones: vec![Labeled::new("mobile", a), Labeled::new("business", c)], ..ada() };
    keep_ews_overflow(&mut fresh, &old, true);
    assert_eq!(fresh.phones, [Labeled::new("mobile", a), Labeled::new("business", c), Labeled::new("mobile", b)], "D goes, B stays");
    assert!(fresh.waiting.is_empty());
}

/// #3036: an address saved before it knew which server entry it was loads with none; one that
/// knows keeps it through the file and a server's tidying, which drops a key that can't be one.
#[test]
fn which_server_entry_an_address_is_goes_through_a_file_and_old_files_load() {
    let old: Contact = serde_json::from_value(serde_json::json!({"addresses": [{"label": "home", "street": "1 Mill Lane"}]})).unwrap();
    assert_eq!(old.addresses[0].key, "");
    assert!(!serde_json::to_string(&old).unwrap().contains("key"));
    let mut c = old.clone();
    (c.addresses[0].key, c.addresses[0].read_as) = ("a1".into(), c.addresses[0].said());
    let back: Contact = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
    assert_eq!(back.addresses[0].key, "a1");
    // Equal only with the same key: a new one from the server is taken in.
    assert_ne!(back, old);
    let mut remote = crate::remote::RemoteContact::of(&back);
    // A key that is none as it came (tidying would change it), or without what its entry said:
    // none.
    let at = |key: &str, read_as: &str| crate::PostalAddress {
        street: "2 Dock Road".into(),
        key: key.into(),
        read_as: read_as.into(),
        ..Default::default()
    };
    remote.addresses.extend([at("a 2", "x"), at(" a3", "x"), at("a4", ""), at("a5", "x")]);
    remote.tidy();
    let keys: Vec<(&str, &str)> = remote.addresses.iter().map(|a| (a.key.as_str(), a.read_as.as_str())).collect();
    assert_eq!(keys, [("a1", back.addresses[0].read_as.as_str()), ("", ""), ("", ""), ("", ""), ("a5", "x")]);
}

/// #3113: an entry kept here that has a place now waits for it, by name, so the next read keeps it
/// though what the server deleted is gone from here at once: a fourth e-mail address, two of them
/// when two places go, and a third home address.
#[test]
fn an_entry_with_a_new_place_waits_for_it_and_the_deleted_one_goes() {
    use crate::PostalAddress;
    use crate::contact_sync::keep_graph_overflow;
    let email = |v: &str| Labeled::new("", v);
    let values = |c: &Contact| c.emails.iter().map(|e| e.value.clone()).collect::<Vec<_>>();
    let of = |list: &[&str]| Contact { emails: list.iter().map(|v| email(v)).collect(), ..Default::default() };
    let old = of(&["a", "b", "c", "d", "e"]);
    // Nothing goes: d and e have no place, and don't wait for one.
    let mut fresh = of(&["a", "b", "c"]);
    keep_graph_overflow(&mut fresh, &old);
    assert_eq!((values(&fresh), fresh.waiting.is_empty()), (values(&old), true));
    // b goes, and d has its place; e has none.
    let mut fresh = of(&["a", "c"]);
    keep_graph_overflow(&mut fresh, &old);
    assert_eq!(values(&fresh), ["a", "c", "d", "e"]);
    assert_eq!(fresh.waiting.to_send(), BTreeSet::from([ContactField::Emails]));
    // Read again, and once more with another gone: d isn't taken for one the server deleted.
    let mut again = of(&["a", "c"]);
    keep_graph_overflow(&mut again, &fresh);
    assert_eq!(again, fresh);
    let mut fewer = of(&["c"]);
    keep_graph_overflow(&mut fewer, &again);
    assert_eq!(values(&fewer), ["c", "d", "e"]);
    // The server has d now: it doesn't wait, and goes when the server deletes it.
    let mut there = of(&["c", "d"]);
    keep_graph_overflow(&mut there, &fewer);
    let mut gone = of(&["c"]);
    keep_graph_overflow(&mut gone, &there);
    assert_eq!(values(&gone), ["c", "e"]);

    let at = |street: &str| PostalAddress { label: "Home".into(), street: street.into(), ..Default::default() };
    let old = Contact { addresses: vec![at("1 Hill Street"), at("2 Dock Road"), at("3 Mill Lane")], ..Default::default() };
    let mut fresh = Contact { addresses: vec![at("2 Dock Road")], ..Default::default() };
    keep_graph_overflow(&mut fresh, &old);
    assert_eq!(fresh.addresses, [at("2 Dock Road"), at("3 Mill Lane")]);
    assert_eq!(fresh.waiting.to_send(), BTreeSet::from([ContactField::Addresses]));
}

/// #3113: a refused list isn't to be sent while the server's copy is the one it refused; once that
/// changed it is again. The record goes through the file, and a contact with none writes nothing.
#[test]
fn a_refusal_stands_until_the_servers_copy_changes_and_goes_through_a_file() {
    use crate::contact_sync::keep_graph_overflow;
    let of = |list: &[&str], key: &str| Contact {
        emails: list.iter().map(|v| Labeled::new("", *v)).collect(),
        origin: Origin { account: 1, id: "c-1".into(), change_key: key.into(), ..Default::default() },
        ..Default::default()
    };
    let mut here = of(&["a", "c"], "k1");
    keep_graph_overflow(&mut here, &of(&["a", "b", "c", "d"], "k1"));
    here.waiting.refuse(ContactField::Emails);
    here.waiting.refuse(ContactField::Phones);
    assert!(!here.waiting.has(ContactField::Phones), "none of these waits");
    let here: Contact = serde_json::from_str(&serde_json::to_string(&here).unwrap()).unwrap();
    for (key, sends) in [("k1", false), ("k2", true)] {
        let mut read = of(&["a", "c"], key);
        keep_graph_overflow(&mut read, &here);
        assert!(read.waiting.has(ContactField::Emails), "{key}");
        assert_eq!(!read.waiting.to_send().is_empty(), sends, "{key}");
    }
    assert!(!serde_json::to_string(&ada()).unwrap().contains("waiting"));
}

/// #3041: what another device put in another order is in that one here, unless the owner moved
/// something too; an entry the server doesn't have stays where the owner has it.
#[test]
fn an_order_given_elsewhere_moves_only_what_the_server_has() {
    for (known, mine, theirs, wanted) in [
        ("a b", "a b", "b a", "b a"),
        ("a b c", "b a c", "c a b", "b a c"),
        ("a b", "n a b", "b a", "n b a"),
        ("a b c", "a2 b c", "c a b", "a2 c b"),
        ("a b c", "a c", "c b a", "c a"),
        ("a b", "a2 b", "a new b", "a2 b"),
        ("a b a", "a c a", "a b a", "a c a"),
        ("a b a", "a b a", "b a a", "b a a"),
        // One value twice: each has its own place there, and moved here, they stay as they are.
        ("a a b", "a a b", "a b a", "a b a"),
        // One of them deleted here, the first or the last, moves nothing.
        ("a b a", "a b", "b a a", "b a"),
        ("a b a", "b a", "a a b", "a b"),
        ("w:a h:a b", "w:a h:a x:b", "h:a b w:a", "h:a x:b w:a"),
        ("w:a h:a b", "h:a w:a b", "b w:a h:a", "h:a w:a b"),
        ("w:a h:a b", "x:a h:a b", "b w:a h:a", "b x:a h:a"),
        ("w:a h:a b", "w:a h:a x:b", "h:a w:a b", "h:a w:a x:b"),
        ("w:a h:a b", "h:a h:a b", "b w:a h:a", "b h:a h:a"),
        // One deleted and the other given a new label.
        ("w:a b h:a", "b x:a", "h:a b", "x:a b"),
        ("w:a b h:a", "x:a b", "h:a b", "x:a b"),
        ("w:a b h:a", "h:a b", "b h:a", "h:a b"),
        // The one left goes where the one it was went.
        ("w:a b h:a c", "b x:a c", "w:a b c h:a", "b c x:a"),
        ("", "a b", "b a", "a b"),
        ("a b", "", "b a", ""),
    ] {
        // ("home:a" is `a` under the label home.)
        let one = |v: &str| v.split_once(':').map_or_else(|| Labeled::new("", v), |(label, v)| Labeled::new(label, v));
        let list = |text: &str| text.split_whitespace().map(one).collect::<Vec<_>>();
        let mut got = list(mine);
        in_their_order(&mut got, &list(known), &list(theirs), same_value);
        assert_eq!(got, list(wanted), "{known} | {mine} | {theirs}");
    }
}

/// #3041: so are postal addresses; one deleted there, or new here, stays where the owner has it.
#[test]
fn postal_addresses_go_in_the_servers_order_and_one_it_lacks_stays() {
    let list = |text: &str| {
        let one = |v: &str| {
            let (key, street) = v.split_once(':').unwrap_or((v, v));
            PostalAddress { key: key.into(), street: street.into(), ..Default::default() }
        };
        text.split_whitespace().map(one).collect::<Vec<_>>()
    };
    for (known, mine, theirs, wanted) in [
        ("a1 a2 a3", "a1:new a2 a3", "a3 a2", "a1 a3 a2"),
        ("a1 a2", ":new a1 a2", "a2 a1", " a2 a1"),
        ("a1 a2 a3", "a2 a1 a3", "a3 a2 a1", "a2 a1 a3"),
        // One added there stands where it was put.
        ("a1 a2", "a1 a2:new", "n a1 a2", "n a1 a2"),
    ] {
        let got = addresses_merged(&list(mine), &list(known), &list(theirs));
        assert_eq!(got.iter().map(|a| a.key.as_str()).collect::<Vec<_>>().join(" "), wanted, "{known} | {mine} | {theirs}");
    }
    // From a server that gives no keys: those that say the same are the same, one changed here stays.
    for (known, mine, theirs, wanted) in [
        (":a :b :c", ":a :new :c", ":c :b :a", ":c :new :a"),
        (":a :b :c", ":b :a :c", ":c :b :a", ":b :a :c"),
        (":a :b :a", ":a :b", ":b :a :a", ":b :a"),
    ] {
        assert_eq!(addresses_merged(&list(mine), &list(known), &list(theirs)), list(wanted), "{known} | {mine} | {theirs}");
    }
}

/// What read an Exchange server's folder, and when, is kept in the mailbox file (#3027 review): a
/// file from before it opens, and its folder doesn't stand as read; and a file with more in a
/// folder than this version knows, as this one is to an older version, opens too.
#[test]
fn a_folder_from_an_older_or_a_newer_file_opens() {
    let old: ContactFolder = serde_json::from_str(r#"{"id": 7, "account": 3, "name": "Contacts", "delta": "S1"}"#).unwrap();
    assert_eq!((old.delta.as_str(), old.read_as, old.read_at), ("S1", 0, 0));
    assert!(!old.read_stands(0) && !old.read_stands(1_000));
    let read = ContactFolder { read_as: EWS_CONTACT_READER, read_at: 1_000, ..old.clone() }.tidied().unwrap();
    assert!(read.read_stands(1_000) && read.read_stands(1_000 + EWS_CONTACTS_STAND - 1));
    assert!(!read.read_stands(1_000 + EWS_CONTACTS_STAND) && !read.read_stands(999));
    let text = serde_json::to_string(&read).unwrap();
    assert!(text.contains(r#""readAs":1,"readAt":1000"#), "{text}");
    assert_eq!(serde_json::from_str::<ContactFolder>(&text).unwrap(), read);
    let newer = text.replacen('{', r#"{"kept by a later version": {"a": [1]}, "#, 1);
    assert_eq!(serde_json::from_str::<ContactFolder>(&newer).unwrap(), read);
    // A folder that has neither (of every other kind of account) is written as before.
    assert!(!serde_json::to_string(&old).unwrap().contains("read"));
}

/// What an Exchange server gives back of `c` once it was sent: what it has a key for, by key, each
/// labelled as its key is read.
fn as_an_exchange_server_gives_it(c: &Contact) -> Contact {
    use crate::contact_sync::{ews_address_label, ews_email_label, ews_phone_label, ews_places};
    let mut places = ews_places(&c.emails, &c.phones, &c.addresses, &c.websites);
    for list in [&mut places.emails, &mut places.phones, &mut places.addresses] {
        list.sort_by_key(|(_, key)| *key);
    }
    Contact {
        emails: places.emails.iter().map(|(at, key)| Labeled::new(ews_email_label(key), c.emails[*at].value.clone())).collect(),
        phones: places.phones.iter().map(|(at, key)| Labeled::new(ews_phone_label(key), c.phones[*at].value.clone())).collect(),
        addresses: places
            .addresses
            .iter()
            .map(|(at, key)| PostalAddress { label: ews_address_label(key).into(), ..c.addresses[*at].clone() })
            .collect(),
        waiting: Default::default(),
        ..c.clone()
    }
}

/// #2302: whatever labels a contact's entries have here, they have them still, in the same order,
/// after going to an Exchange server and coming back, and nothing is to be sent for it. (Before, a
/// "work" number came back as "business", and the second of two "work" addresses as "home".)
#[test]
fn labels_stay_through_an_exchange_server() {
    use crate::contact_sync::keep_ews_overflow;
    let kinds = ["work", "home", "other", "business", "school", "Mobile", "fax", ""];
    let mut lists: Vec<Vec<&str>> = vec![Vec::new()];
    let mut from = 0;
    for _ in 0..3 {
        let to = lists.len();
        let longer: Vec<Vec<&str>> = lists[from..to].iter().flat_map(|l| kinds.iter().map(|k| [l.as_slice(), &[*k]].concat())).collect();
        lists.extend(longer);
        from = to;
    }
    assert_eq!(lists.len(), 1 + 8 + 64 + 512);
    for labels in lists {
        let entries = |what: &str| labels.iter().enumerate().map(|(n, l)| Labeled::new(*l, format!("{n}{what}"))).collect::<Vec<_>>();
        let addresses =
            labels.iter().enumerate().map(|(n, l)| PostalAddress { label: (*l).into(), street: format!("{n} Mill Lane"), ..Default::default() });
        let was = Contact { emails: entries("@example.org"), phones: entries("555"), addresses: addresses.collect(), ..ada() };
        let mut now = was.clone();
        // (Read again and again: what a read makes of them holds for the next one.)
        for read in 1..=2 {
            let mut fresh = as_an_exchange_server_gives_it(&now);
            keep_ews_overflow(&mut fresh, &now, false);
            assert!(fresh.waiting.is_empty(), "{labels:?}, read {read}");
            now = fresh;
        }
        // What has no place there goes after what has one, as before.
        let places = crate::contact_sync::ews_places(&was.emails, &was.phones, &was.addresses, &[]);
        let order = |has: &dyn Fn(usize) -> bool| {
            let (mut held, kept_here): (Vec<usize>, Vec<usize>) = (0..labels.len()).partition(|at| has(*at));
            held.extend(kept_here);
            held
        };
        let emails = order(&|at| places.emails.iter().any(|(a, _)| *a == at)).into_iter().map(|at| was.emails[at].clone());
        assert_eq!(now.emails, emails.collect::<Vec<_>>(), "{labels:?}");
        let phones = order(&|at| places.has_phone(at)).into_iter().map(|at| was.phones[at].clone());
        assert_eq!(now.phones, phones.collect::<Vec<_>>(), "{labels:?}");
        let addresses = order(&|at| places.has_address(at)).into_iter().map(|at| was.addresses[at].clone());
        assert_eq!(now.addresses, addresses.collect::<Vec<_>>(), "{labels:?}");
    }
}

/// #2302: what somebody changed on the Exchange server is taken as it is there: a number moved to
/// another key, a new one, one that went, two that changed places.
#[test]
fn a_change_on_the_exchange_server_is_taken_over_the_labels_here() {
    use crate::contact_sync::keep_ews_overflow;
    let list = |entries: &[(&str, &str)]| entries.iter().map(|(label, value)| Labeled::new(*label, *value)).collect::<Vec<_>>();
    let phones = |was: &[(&str, &str)], came: &[(&str, &str)]| {
        let was = Contact { phones: list(was), ..ada() };
        let mut fresh = Contact { phones: list(came), ..ada() };
        keep_ews_overflow(&mut fresh, &was, false);
        fresh.phones
    };
    let was = [("work", "1"), ("school", "2")];
    assert_eq!(phones(&was, &[("business", "1"), ("business", "2")]), list(&was));
    assert_eq!(phones(&was, &[("business", "1"), ("home", "2")]), list(&[("work", "1"), ("home", "2")]), "moved to another key");
    assert_eq!(phones(&was, &[("business", "9"), ("business", "2")]), list(&[("business", "9"), ("school", "2")]), "another number");
    assert_eq!(phones(&was, &[("business", "2"), ("business", "1")]), list(&[("school", "2"), ("work", "1")]), "changed places");
    assert_eq!(phones(&was, &[("business", "2")]), list(&[("school", "2")]), "one went");
    assert_eq!(phones(&was, &[]), []);
    // (White space is sent as one space each: the same number still.)
    assert_eq!(phones(&[("work", "+33\u{a0}1  23")], &[("business", "+33 1 23")]), list(&[("work", "+33 1 23")]));
    assert_eq!(phones(&[("work", "+33 1 23")], &[("business", "+33 1 2")]), list(&[("business", "+33 1 2")]));
    assert_eq!(
        phones(&was, &[("mobile", "3"), ("business", "1"), ("home", "4"), ("business", "2")]),
        list(&[("mobile", "3"), ("work", "1"), ("home", "4"), ("school", "2")]),
        "new ones stand where they came"
    );

    let emails = |was: &[(&str, &str)], came: &[(&str, &str)]| {
        let was = Contact { emails: list(was), ..ada() };
        let mut fresh = Contact { emails: list(came), ..ada() };
        keep_ews_overflow(&mut fresh, &was, false);
        fresh.emails
    };
    // Two home addresses: the first is under the home key, the second under the free work one.
    let was = [("home", "p"), ("home", "q")];
    assert_eq!(emails(&was, &[("work", "q"), ("home", "p")]), list(&was));
    assert_eq!(emails(&was, &[("work", "q"), ("home", "p2")]), list(&[("home", "p2"), ("home", "q")]), "the other keeps its label");
    // The one under the home key went. By its label here the other would be under that key, which
    // it isn't: it is labelled as the server has it, at once and not at some later read.
    assert_eq!(emails(&was, &[("work", "q")]), list(&[("work", "q")]));
    // The same address twice, each under its own label.
    let twice = [("school", "p"), ("school", "p")];
    assert_eq!(emails(&twice, &[("work", "p"), ("home", "p")]), list(&twice));
}
