// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's organisation: every address the mailbox takes mail at, and the domains the owner
//! adds, count as the owner's for the External tag and the send warnings.
//!
//! The people, domains and addresses are invented.

use std::collections::HashSet;

use crate::organisation::{DomainProblem, MAX_ORGANISATION_DOMAINS, MAX_SERVER_ADDRESSES, clean_organisation_domains, clean_server_addresses};
use crate::send_warnings::{self, SendWarning};
use crate::sender_warnings::{Facts, FactsBuilder, Warning, check};
use crate::{Account, AccountKind, Address, FolderKind, Mailbox, Message, SenderAddress, SenderKind};

/// Avery's Exchange mailbox at Lumen, which also takes mail at Corvid and Brightfield.
fn exchange() -> Account {
    Account {
        id: 1,
        kind: AccountKind::Exchange,
        email: "avery@lumen.example".into(),
        display_name: "Avery Quinn".into(),
        server_addresses: Some(vec!["avery@corvid.example".into(), "aq@brightfield.example".into()]),
        ..Account::default()
    }
}

fn facts_of(accounts: &[&Account], domains: &[&str]) -> Facts {
    FactsBuilder::default().accounts(accounts.iter().copied()).organisation_domains(domains.iter().copied()).build()
}

fn from(name: &str, email: &str) -> Message {
    Message { from: Address::new(name, email), uid: 3, ..Message::default() }
}

fn external(facts: &Facts, account: &Account, sender: &str) -> bool {
    let m = from("Someone Else", sender);
    check(&m, Some(account), Some(FolderKind::Inbox), facts, None::<Vec<(&str, &str)>>).iter().any(|w| matches!(w, Warning::External { .. }))
}

// ---- what counts as the organisation ----

#[test]
fn a_colleague_at_a_domain_the_mailbox_takes_mail_at_is_inside() {
    let me = exchange();
    let f = facts_of(&[&me], &[]);
    assert!(!external(&f, &me, "jordan@corvid.example"));
    assert!(!external(&f, &me, "kim@sales.brightfield.example"), "under one of them");
    assert!(!external(&f, &me, "maya@lumen.example"));
    assert!(external(&f, &me, "lin@harborworks.example"));
}

#[test]
fn before_the_server_was_read_only_the_accounts_own_domain_counts() {
    let me = Account { server_addresses: None, ..exchange() };
    let f = facts_of(&[&me], &[]);
    assert!(external(&f, &me, "jordan@corvid.example"));
    assert!(!external(&f, &me, "maya@lumen.example"));
}

#[test]
fn the_mailboxs_other_addresses_are_the_owners_own() {
    let me = exchange();
    let f = facts_of(&[&me], &[]);
    assert!(f.is_own("AVERY@corvid.example"));
    assert!(f.is_own("aq@brightfield.example"));
    // Mail from them is checked only for a failed server check, as the account's own address is.
    let m = from("Avery Quinn", "aq@brightfield.example");
    assert!(check(&m, Some(&me), Some(FolderKind::Inbox), &f, None::<Vec<(&str, &str)>>).is_empty());
}

#[test]
fn the_owners_name_on_another_of_their_addresses_is_not_somebody_else_using_it() {
    let me = exchange();
    let without = facts_of(&[&Account { server_addresses: None, ..exchange() }], &[]);
    let with = facts_of(&[&me], &[]);
    let m = from("Avery Quinn", "avery@corvid.example");
    let kinds = |f: &Facts| check(&m, Some(&me), Some(FolderKind::Inbox), f, None::<Vec<(&str, &str)>>).iter().map(Warning::kind).collect::<Vec<_>>();
    assert!(!kinds(&without).is_empty(), "flagged while the address isn't known to be the owner's");
    assert!(kinds(&with).is_empty(), "{:?}", kinds(&with));
}

#[test]
fn an_imap_accounts_other_addresses_count_too() {
    let me = Account {
        kind: AccountKind::Imap,
        email: "avery@lumen.example".into(),
        display_name: "Avery Quinn".into(),
        sender_addresses: vec![SenderAddress { email: "avery@corvid.example".into(), ..SenderAddress::default() }],
        ..Account::default()
    };
    let f = facts_of(&[&me], &[]);
    assert!(f.is_own("avery@corvid.example"));
    assert!(!external(&f, &me, "jordan@corvid.example"));
}

/// A send-as address (#1313) is somebody else's: neither the owner's own nor of their
/// organisation.
#[test]
fn an_imap_accounts_send_as_address_counts_for_nothing() {
    let me = Account {
        kind: AccountKind::Imap,
        email: "avery@lumen.example".into(),
        display_name: "Avery Quinn".into(),
        sender_addresses: vec![SenderAddress { email: "team@corvid.example".into(), kind: SenderKind::SendAs, ..SenderAddress::default() }],
        ..Account::default()
    };
    assert_eq!(me.takes_mail_at().collect::<Vec<_>>(), ["avery@lumen.example"]);
    let f = facts_of(&[&me], &[]);
    assert!(!f.is_own("team@corvid.example"));
    assert!(external(&f, &me, "jordan@corvid.example"));
}

#[test]
fn a_public_mail_providers_domain_among_them_is_never_the_organisations() {
    let me = Account { server_addresses: Some(vec!["avery.q@gmail.com".into()]), ..exchange() };
    let f = facts_of(&[&me], &[]);
    assert!(f.is_own("avery.q@gmail.com"));
    assert!(external(&f, &me, "stranger@gmail.com"));
}

#[test]
fn a_domain_the_owner_adds_is_inside_but_is_no_address_of_theirs() {
    let me = Account { server_addresses: None, ..exchange() };
    let f = facts_of(&[&me], &["Corvid.Example"]);
    assert!(!external(&f, &me, "jordan@corvid.example"));
    assert!(!external(&f, &me, "jordan@eu.corvid.example"));
    assert!(external(&f, &me, "jordan@notcorvid.example"));
    assert!(!f.is_own("avery@corvid.example"));
}

#[test]
fn added_domains_alone_make_no_organisation_of_a_providers_domain() {
    // A file is anybody's to write: what it adds is cleaned again.
    let me = Account { email: "avery.q@gmail.com".into(), ..Account::default() };
    let f = facts_of(&[&me], &["gmail.com", "co.uk", "not a domain"]);
    assert_eq!(f.organisation().count(), 0);
}

#[test]
fn an_owner_with_only_personal_accounts_gets_an_organisation_from_an_added_domain() {
    let me = Account { email: "avery.q@gmail.com".into(), ..Account::default() };
    let f = facts_of(&[&me], &["lumen.example"]);
    assert!(!external(&f, &me, "maya@lumen.example"));
    assert!(external(&f, &me, "lin@harborworks.example"));
}

// ---- send warnings ----

const OUTSIDE_AND_ALIASES: [&str; 5] =
    ["a@corvid.example", "b@corvid.example", "c@brightfield.example", "d@brightfield.example", "e@harborworks.example"];

#[test]
fn colleagues_at_the_other_domains_are_not_outsiders() {
    let me = exchange();
    let with = facts_of(&[&me], &[]);
    let without = facts_of(&[&Account { server_addresses: None, ..exchange() }], &[]);
    let to: Vec<Address> = OUTSIDE_AND_ALIASES.iter().map(|a| Address::new("", *a)).collect();
    let asked = |f: &Facts| send_warnings::check(&to, &[], &[], f, &HashSet::new());
    assert!(matches!(asked(&without).first(), Some(SendWarning::Outsiders { count: 5, .. })));
    assert!(asked(&with).is_empty());
    assert!(asked(&facts_of(&[&Account { server_addresses: None, ..exchange() }], &["corvid.example", "brightfield.example"])).is_empty());
}

#[test]
fn the_owners_other_addresses_are_never_lookalikes() {
    let me = exchange();
    let f = facts_of(&[&me], &[]);
    assert_eq!(send_warnings::lookalike(&f, "aq@brightfield.example"), None);
}

// ---- keeping the lists ----

#[test]
fn domains_typed_are_kept_in_lower_case_once_each() {
    let typed = ["Corvid.Example", " corvid.example ", "brightfield.example."].map(String::from);
    assert_eq!(clean_organisation_domains(&typed), Ok(vec!["corvid.example".to_string(), "brightfield.example".to_string()]));
    assert_eq!(clean_organisation_domains(&["@lumen.example".to_string()]), Ok(vec!["lumen.example".to_string()]));
}

#[test]
fn domains_that_would_take_in_everybody_are_refused() {
    assert_eq!(clean_organisation_domains(&["gmail.com".into()]), Err(DomainProblem::MailProvider("gmail.com".into())));
    assert_eq!(clean_organisation_domains(&["co.uk".into()]), Err(DomainProblem::MailProvider("co.uk".into())));
    assert_eq!(clean_organisation_domains(&["example".into()]), Err(DomainProblem::NotADomain("example".into())));
    assert_eq!(clean_organisation_domains(&["shop..example".into()]), Err(DomainProblem::NotADomain("shop..example".into())));
    assert!(matches!(clean_organisation_domains(&["a b.example".into()]), Err(DomainProblem::NotADomain(_))));
    // A state of the United States and its schools' level are suffixes too; a district's name
    // under them is somebody's.
    for suffix in ["k12.ca.us", "ca.us", "lib.ny.us"] {
        assert_eq!(clean_organisation_domains(&[suffix.into()]), Err(DomainProblem::MailProvider(suffix.into())), "{suffix}");
    }
    assert_eq!(clean_organisation_domains(&["District.K12.ca.us".into()]), Ok(vec!["district.k12.ca.us".to_string()]));
}

#[test]
fn too_many_domains_are_refused() {
    let many: Vec<String> = (0..=MAX_ORGANISATION_DOMAINS).map(|i| format!("d{i}.example")).collect();
    assert_eq!(clean_organisation_domains(&many), Err(DomainProblem::TooMany));
    assert_eq!(clean_organisation_domains(&many[..MAX_ORGANISATION_DOMAINS]).map(|l| l.len()), Ok(MAX_ORGANISATION_DOMAINS));
}

#[test]
fn a_servers_addresses_are_cleaned_and_capped() {
    let said = ["AVERY@lumen.example", "avery@corvid.example", "Avery@Corvid.example", "not an address", "", "aq@brightfield.example"];
    assert_eq!(clean_server_addresses("avery@lumen.example", said), ["avery@corvid.example", "aq@brightfield.example"]);
    let many: Vec<String> = (0..MAX_SERVER_ADDRESSES * 2).map(|i| format!("a{i}@corvid.example")).collect();
    assert_eq!(clean_server_addresses("avery@lumen.example", many.iter().map(String::as_str)).len(), MAX_SERVER_ADDRESSES);
}

#[test]
fn a_file_with_too_many_or_bad_entries_is_cut_to_what_can_be_kept() {
    let mut mb = Mailbox::default();
    let mut me = exchange();
    let mut list: Vec<String> = (0..MAX_SERVER_ADDRESSES * 2).map(|i| format!("a{i}@corvid.example")).collect();
    list.insert(0, "\u{202e}bad".into());
    me.server_addresses = Some(list);
    mb.accounts.push(me);
    mb.organisation_domains = (0..MAX_ORGANISATION_DOMAINS * 2).map(|i| format!("D{i}.example")).collect();
    mb.organisation_domains.insert(0, "gmail.com".into());
    mb.repair();
    let kept = mb.accounts[0].server_addresses.as_deref().unwrap_or_default();
    assert_eq!(kept.len(), MAX_SERVER_ADDRESSES);
    assert_eq!(kept[0], "a0@corvid.example");
    assert_eq!(mb.organisation_domains.len(), MAX_ORGANISATION_DOMAINS);
    assert_eq!(mb.organisation_domains[0], "d0.example");
}

#[test]
fn never_read_and_read_as_none_are_told_apart_in_the_file() {
    let mut mb = Mailbox::default();
    mb.accounts.push(Account { server_addresses: None, ..exchange() });
    mb.accounts.push(Account { id: 2, server_addresses: Some(Vec::new()), ..exchange() });
    let text = serde_json::to_string(&mb).unwrap();
    let back: Mailbox = serde_json::from_str(&text).unwrap();
    assert_eq!(back.accounts.len(), 2);
    assert_eq!(back.accounts[0].server_addresses, None);
    assert_eq!(back.accounts[1].server_addresses, Some(Vec::new()));
}

#[test]
fn a_hostile_value_in_the_file_reads_as_never_read() {
    let text = r#"{"accounts":[{"id":1,"email":"avery@lumen.example","kind":"exchange","serverAddresses":{"x":1}}],"organisationDomains":7}"#;
    // (Read, not refused: a mailbox refused would read as an empty one, and pass for nothing.)
    let mb: Mailbox = serde_json::from_str(text).unwrap();
    let account = mb.accounts.iter().find(|a| a.id == 1);
    assert!(account.is_some(), "the account is kept");
    assert_eq!(account.and_then(|a| a.server_addresses.clone()), None);
    assert!(mb.organisation_domains.is_empty());
}

/// The same Exchange server address is the same mailbox in any case of its scheme and host; one
/// whose path or query differs only in case is another endpoint.
#[test]
fn an_exchange_server_address_differing_in_its_paths_case_is_another_mailbox() {
    let at = |url: &str| Account { ews: Some(crate::EwsServer { url: url.into(), ..crate::EwsServer::default() }), ..exchange() };
    let was = at("https://mail.lumen.example/EWS/A");
    assert!(was.same_mailbox(&at(" HTTPS://Mail.Lumen.Example/EWS/A ")));
    assert!(!was.same_mailbox(&at("https://mail.lumen.example/EWS/a")));
    assert!(!at("https://mail.lumen.example/EWS/A?m=Avery").same_mailbox(&at("https://mail.lumen.example/EWS/A?m=avery")));
    assert!(at("https://Mail.Lumen.Example").same_mailbox(&at("https://mail.lumen.example")));
    assert!(at("https://mail.lumen.example:443?x=Y").same_mailbox(&at("https://MAIL.lumen.example:443?x=Y")));
}

/// No port is the default one, so writing it out is the same server.
#[test]
fn a_port_left_out_is_the_default_one() {
    use crate::{Account, Security, Server};
    for (security, port) in [(Security::Tls, 993), (Security::StartTls, 143)] {
        let at = |port| Account { incoming: Some(Server { host: "imap.example.org".into(), port, security }), ..Default::default() };
        assert!(at(0).same_imap_mailbox(&at(port)), "{security:?}");
        assert!(!at(0).same_imap_mailbox(&at(1993)), "{security:?}");
    }
}
