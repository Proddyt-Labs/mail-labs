// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Account Settings › sender addresses (#797), aliases and send-as addresses (#1313): edited for
//! an IMAP account, saved through `account.setSenderAddresses`, and an address that isn't one
//! keeps the page open; shown read only for a JMAP account, whose list is its server's (#2377).
use mailcraft_engine::Session;
use mailcraft_model::SenderKind;

use super::senders::Row;
use super::*;
use crate::{MailApp, Services};

/// Wednesday 2026-10-14 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// A window with an IMAP account and a Microsoft account; their ids.
fn app() -> (MailApp, Id, Id) {
    let mut a = MailApp::new(Session::at(mailcraft_model::Mailbox::default(), NOW, 0), Services::default());
    a.autosave = false;
    a.session.driver.set_auto_sync(false);
    let add = |a: &mut MailApp, params: Value| a.session.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
    let imap = add(
        &mut a,
        json!({"email": "jorgen@company.example", "incoming": {"host": "imap.company.example"}, "outgoing": {"host": "smtp.company.example"}}),
    );
    let graph = add(&mut a, json!({"email": "jorgen@contoso.example", "kind": "microsoft"}));
    (a, imap, graph)
}

fn row(email: &str, name: &str) -> Row {
    Row { email: email.into(), name: name.into(), ..Default::default() }
}

#[test]
fn an_imap_accounts_other_addresses_are_shown_and_saved() {
    let (mut a, imap, graph) = app();
    assert!(AccountSetup::open(&a, &json!({"id": graph})).unwrap().senders.is_none());
    let mut w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    assert_eq!(w.senders.as_ref().map(|x| x.rows.len()), Some(0));
    // Nothing changed: nothing is run for them.
    assert_eq!(w.senders.as_ref().unwrap().command(imap), None);
    // Two added, and a row left empty, which is no address.
    w.senders.as_mut().unwrap().rows = vec![row(" support@product.example ", "Product Support"), row("", ""), row("jorgen@product.example", "")];
    assert!(w.act(&mut a, Action::Go));
    let kept: Vec<(String, String)> =
        a.session.mailbox.account(imap).unwrap().sender_addresses.iter().map(|x| (x.email.clone(), x.display_name.clone())).collect();
    assert_eq!(kept, [("support@product.example".to_string(), "Product Support".to_string()), ("jorgen@product.example".to_string(), String::new())]);
    // The page opens again with them.
    let w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    assert_eq!(w.senders.as_ref().map(|x| x.rows.len()), Some(2));
}

#[test]
fn an_address_that_isnt_one_keeps_the_page_open_and_saves_nothing() {
    let (mut a, imap, _) = app();
    let mut w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    w.senders.as_mut().unwrap().rows = vec![row("support at product", "")];
    assert!(!w.act(&mut a, Action::Go));
    assert!(w.error.contains("support at product"), "{}", w.error);
    assert!(a.session.mailbox.account(imap).unwrap().sender_addresses.is_empty());
    // Cancel leaves them as they were.
    assert!(w.act(&mut a, Action::Back));
    assert!(a.session.mailbox.account(imap).unwrap().sender_addresses.is_empty());
}

#[test]
fn a_row_with_a_name_or_signature_but_no_address_is_refused_in_words() {
    let (mut a, imap, _) = app();
    let mut w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    w.senders.as_mut().unwrap().rows = vec![row("", "Product Support")];
    assert!(!w.act(&mut a, Action::Go));
    assert_eq!(w.error, "a sender address has no e-mail address");
    // A row where only a signature was chosen is not dropped without a word.
    w.senders.as_mut().unwrap().rows = vec![Row { signature: "Work".into(), ..Default::default() }];
    assert!(!w.act(&mut a, Action::Go));
    assert_eq!(w.error, "a sender address has no e-mail address");
    assert!(a.session.mailbox.account(imap).unwrap().sender_addresses.is_empty());
}

#[test]
fn a_refused_sender_address_leaves_the_server_settings_unsaved() {
    // Save checks the addresses before `account.edit`: nothing of the page is half saved.
    let (mut a, imap, _) = app();
    let host = |a: &MailApp| a.session.mailbox.account(imap).unwrap().incoming.as_ref().unwrap().host.clone();
    let mut w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    w.incoming.host = "imap.other.example".into();
    w.senders.as_mut().unwrap().rows = vec![row("support at product", "")];
    assert!(!w.act(&mut a, Action::Go));
    assert!(w.error.contains("support at product"), "{}", w.error);
    assert_eq!(host(&a), "imap.company.example");
    // A signature that isn't there (any more) is refused the same way.
    w.senders.as_mut().unwrap().rows = vec![Row { signature: "Gone".into(), ..row("support@product.example", "") }];
    assert!(!w.act(&mut a, Action::Go));
    assert!(w.error.contains("Gone"), "{}", w.error);
    assert_eq!(host(&a), "imap.company.example");
    assert!(a.session.mailbox.account(imap).unwrap().sender_addresses.is_empty());
    // Put right, both are saved.
    w.senders.as_mut().unwrap().rows = vec![row("support@product.example", "")];
    assert!(w.act(&mut a, Action::Go));
    assert_eq!(host(&a), "imap.other.example");
    assert_eq!(a.session.mailbox.account(imap).unwrap().sender_addresses.len(), 1);
}

#[test]
fn a_jmap_accounts_addresses_are_the_servers_and_shown_only() {
    let (mut a, _, _) = app();
    let jmap = a
        .session
        .run(
            "account.add",
            &json!({"email": "ada@jmap.example", "kind": "jmap", "jmap": {"session": "https://jmap.example/.well-known/jmap", "bearer": true}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    let listed = vec![mailcraft_model::SenderAddress { email: "info@jmap.example".into(), display_name: "Info".into(), ..Default::default() }];
    assert!(a.session.mailbox.account_mut(jmap).unwrap().take_server_senders(&listed));
    let mut w = AccountSetup::open(&a, &json!({"id": jmap})).unwrap();
    let senders = w.senders.as_mut().expect("shown for a JMAP account");
    assert!(senders.from_server);
    assert_eq!(senders.rows, [row("info@jmap.example", "Info")]);
    // Whatever the rows hold, nothing is saved from here: the list is the server's.
    senders.rows.clear();
    assert_eq!(senders.command(jmap), None);
    assert!(!senders.changed());
}

#[test]
fn each_address_is_saved_with_its_kind_and_opens_in_its_list_again() {
    let (mut a, imap, _) = app();
    let mut w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    w.senders.as_mut().unwrap().rows =
        vec![row("support@product.example", ""), Row { kind: SenderKind::SendAs, ..row("team@company.example", "Team") }];
    assert!(w.act(&mut a, Action::Go));
    let account = a.session.mailbox.account(imap).unwrap();
    let kinds: Vec<(&str, SenderKind)> = account.sender_addresses.iter().map(|x| (x.email.as_str(), x.kind)).collect();
    assert_eq!(kinds, [("support@product.example", SenderKind::Alias), ("team@company.example", SenderKind::SendAs)]);
    assert!(account.is_own("support@product.example") && !account.is_own("team@company.example"));
    let w = AccountSetup::open(&a, &json!({"id": imap})).unwrap();
    assert_eq!(w.senders.as_ref().unwrap().rows.iter().map(|r| r.kind).collect::<Vec<_>>(), [SenderKind::Alias, SenderKind::SendAs]);
}
