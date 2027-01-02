// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #3704: the contacts read by a MailCraft that kept a number's `tel:` lose it as the mailbox is
//! opened, and the server is told nothing.

use mailcraft_model::Labeled;
use mailcraft_model::remote::{ContactsDownload, RemoteContact};
use serde_json::json;

use super::tests::{ME, piece, session};
use super::*;
use crate::cmd::file::after_opening;

/// The account's address book read whole up to `state`: one contact, with this number.
fn read_whole(s: &mut Session, account: Id, number: &str, state: &str) {
    let mei = RemoteContact {
        id: "CC1".into(),
        first: "Mei".into(),
        phones: vec![Labeled::new("work", number)],
        notes: "Met in May".into(),
        ..Default::default()
    };
    let book = ContactsDownload { account, email: ME.into(), complete: true, contacts: vec![mei], delta: state.into(), ..Default::default() };
    apply_jmap_mail(s, JmapMailResult { contacts: vec![book], whole: true, partial: false, ..piece(account) }).unwrap();
}

fn mei(s: &Session) -> &Contact {
    s.mailbox.contacts.values().find(|c| c.first == "Mei").unwrap()
}

/// What waits to go up: for each contact the fields, and the numbers the server had.
fn waiting(s: &Session) -> Vec<(Vec<ContactField>, Vec<String>)> {
    let numbers = |n: &ContactChange| n.base.iter().flat_map(|b| &b.phones).map(|p| p.value.clone()).collect();
    s.mailbox.contact_changes.iter().map(|n| (n.fields.iter().copied().collect(), numbers(n))).collect()
}

#[test]
fn a_number_kept_with_its_tel_loses_it_when_the_mailbox_is_opened() {
    let (mut s, account) = session();
    read_whole(&mut s, account, "tel:+1-201-555-0123", "s-1");
    after_opening(&mut s);
    assert_eq!(mei(&s).phones, [Labeled::new("work", "+1-201-555-0123")]);
    assert!(s.mailbox.contact_changes.is_empty(), "the server is told nothing");
    assert_eq!(contacts_request(&s, account).unwrap().places[0].state, "s-1", "nor asked for them again");
    assert_eq!(put_numbers_right(&mut s), 0, "once");
    // One of an account of another kind is as it was.
    let other = s.mailbox.add_contact(Contact { phones: vec![Labeled::new("work", "tel:5")], ..Default::default() });
    after_opening(&mut s);
    assert_eq!(s.mailbox.contact(other).unwrap().phones[0].value, "tel:5");
}

/// Of a contact that was changed here, what the owner changed goes up and nothing else.
#[test]
fn a_change_that_waits_is_still_the_owners_alone() {
    let changed = |edit: serde_json::Value| {
        let (mut s, account) = session();
        read_whole(&mut s, account, "tel:+1-201-555-0123", "s-1");
        let id = mei(&s).id;
        let mut edit = edit;
        edit["id"] = json!(id);
        s.run("people.edit", &edit).unwrap();
        after_opening(&mut s);
        (mei(&s).phones.iter().map(|p| p.value.clone()).collect::<Vec<_>>(), waiting(&s))
    };
    let was = || vec!["+1-201-555-0123".to_string()];
    assert_eq!(changed(json!({"notes": "Met in June"})), (was(), vec![(vec![ContactField::Notes], was())]));
    let two = json!({"phones": [{"label": "work", "value": "tel:+1-201-555-0123"}, {"label": "home", "value": "5"}]});
    assert_eq!(changed(two), (vec![was()[0].clone(), "5".into()], vec![(vec![ContactField::Phones], was())]));
    // The `tel:` taken off by hand: that is what the server has said all along.
    assert_eq!(changed(json!({"phones": [{"label": "work", "value": "+1-201-555-0123"}]})), (was(), vec![]));
}
