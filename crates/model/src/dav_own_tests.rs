// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use std::sync::Arc;

use super::*;
use crate::mailbox_address;
use crate::{AccountKind, CalendarOwner, Contact, DavServer, Labeled, SenderAddress, SenderKind};

const ADA: &str = "ada@example.org";
const LANE: &str = "ada.lane@example.org";

fn list(all: &[&str]) -> Vec<String> {
    all.iter().map(|a| a.to_string()).collect()
}

fn mailbox(told: &[&str]) -> Mailbox {
    let mut mb = Mailbox::default();
    let own = DavOwn::said(ADA, &list(told), 5);
    let dav = DavServer { calendar_homes: list(&["https://dav.example.org/cal/ada/"]), own, ..Default::default() };
    mb.accounts =
        vec![Account { id: 1, kind: AccountKind::Imap, email: ADA.into(), display_name: "Ada Quinn".into(), dav: Some(dav), ..Default::default() }];
    mb
}

#[test]
fn an_answer_counts_only_with_the_accounts_own_address_in_it() {
    let own = DavOwn::said("Ada@Example.org", &list(&[LANE, "ADA@example.org", "Help@example.org", "help@example.org"]), 7);
    assert_eq!((own.at, own.addresses.clone()), (7, list(&[ADA, LANE, "help@example.org"])));
    let odd = DavOwn::said(ADA, &list(&[ADA, "Ada/News@example.org"]), 7);
    assert_eq!(odd.addresses, list(&[ADA, "ada/news@example.org"]));
    // Somebody else's, whoever signed in: nothing of it, and it was asked.
    assert_eq!(DavOwn::said(ADA, &list(&[LANE, "bob@example.org"]), 7), DavOwn { at: 7, addresses: Vec::new() });
    // The account has another address since: none of them is its.
    assert_eq!(own.others("ada@example.net").count(), 0);
    assert_eq!(own.others(" ADA@example.org ").collect::<Vec<_>>(), [LANE, "help@example.org"]);
}

#[test]
fn what_a_hostile_server_or_file_says_is_cleaned_and_capped() {
    let mut said = list(&["", "nobody", "*@example.org", "a b@example.org", "x@example.org\r\nBcc: y@example.org", "\u{202e}x@example.org"]);
    said.extend((0..2_000).map(|n| format!("n{n}@example.org")));
    said.push(ADA.into());
    let own = DavOwn::said(ADA, &said, 1);
    assert_eq!(own.addresses.len(), DavOwn::MAX);
    assert_eq!(own.addresses[0], ADA);
    assert!(own.addresses.iter().skip(1).all(|a| a.starts_with('n') && mailbox_address(a).is_some()), "{:?}", own.addresses);
    let mut file = DavServer { own: DavOwn { at: 1, addresses: said }, ..Default::default() };
    assert!(file.repair());
    assert_eq!(file.own.addresses.len(), DavOwn::MAX);
    assert_eq!(format!("{own:?}"), "DavOwn { at: 1, addresses: 100 }");
}

#[test]
fn they_are_kept_in_the_file_and_no_field_is_written_without_any() {
    let mb = mailbox(&[ADA, LANE]);
    let file = serde_json::to_value(&mb.accounts[0]).unwrap();
    assert_eq!(file["dav"]["own"], serde_json::json!({"at": 5, "addresses": [ADA, LANE]}));
    let back: Account = serde_json::from_value(file).unwrap();
    assert_eq!(back.told_addresses().collect::<Vec<_>>(), [LANE]);
    let none = DavServer { calendar_homes: list(&["https://dav.example.org/"]), ..Default::default() };
    assert!(serde_json::to_value(&none).unwrap().get("own").is_none());
    // One damaged costs only itself.
    let odd: DavServer = serde_json::from_value(serde_json::json!({"calendarHomes": ["https://dav.example.org/"], "own": 7})).unwrap();
    assert!(odd.own.is_none() && odd.calendar_homes.len() == 1);
}

#[test]
fn they_are_no_alias_and_nothing_is_sent_from_one() {
    let mb = mailbox(&[ADA, LANE]);
    let a = &mb.accounts[0];
    assert!(mb.is_told_own(1, "ADA.Lane@example.org"));
    assert!(!mb.is_told_own(1, ADA) && !mb.is_told_own(1, "bob@example.org") && !mb.is_told_own(1, "") && !mb.is_told_own(2, LANE));
    assert!(!a.is_own(LANE) && !mb.is_owners(LANE) && a.sender_address(LANE).is_none() && a.aliases().next().is_none());
    assert_eq!(mb.owners_addresses().collect::<Vec<_>>(), [ADA]);
    let m = crate::Message { account: 1, to: vec![crate::Address::new("", LANE)], ..Default::default() };
    assert_eq!(a.reply_from(&m), "");
}

#[test]
fn an_address_that_is_somebody_elses_here_is_never_the_owners() {
    let mb = mailbox(&[ADA, LANE]);
    let with = |change: &dyn Fn(&mut Mailbox)| {
        let mut mb = mb.clone();
        change(&mut mb);
        mb.is_told_own(1, LANE)
    };
    assert!(with(&|_| {}));
    let other = Account { id: 2, kind: AccountKind::Imap, email: LANE.to_uppercase(), ..Default::default() };
    assert!(!with(&|mb| mb.accounts.push(other.clone())), "another account's");
    assert!(!with(&|mb| mb.accounts.push(Account { shared_of: Some(1), kind: AccountKind::Microsoft, ..other.clone() })), "a shared mailbox's");
    let list_of_others = SenderAddress { email: LANE.into(), kind: SenderKind::SendAs, ..Default::default() };
    assert!(!with(&|mb| mb.accounts[0].sender_addresses = vec![list_of_others.clone()]), "one that is only sent as");
    let owner = CalendarOwner { address: LANE.into(), name: "Lane".into() };
    assert!(!with(&|mb| mb.calendars.push(crate::Calendar { owner: Some(owner.clone()), ..Default::default() })), "whose calendar is shared");
    let card = |name: &str, emails: &[&str]| Contact {
        id: 9,
        display_name: name.into(),
        emails: emails.iter().map(|e| Labeled { value: e.to_string(), ..Default::default() }).collect(),
        ..Default::default()
    };
    let knows = |c: Contact| move |mb: &mut Mailbox| drop(mb.contacts.insert(9, Arc::new(c.clone())));
    assert!(!with(&knows(card("Bob Lane", &[LANE]))), "another person's");
    // The owner's own card, by address or by name, and one that names nobody.
    assert!(with(&knows(card("Me at work", &[LANE, ADA]))));
    assert!(with(&knows(card("ada quinn", &[LANE]))));
    assert!(with(&knows(card("", &[LANE]))));
    assert!(with(&knows(card("", &["ada.work@example.org", LANE]))));
}
