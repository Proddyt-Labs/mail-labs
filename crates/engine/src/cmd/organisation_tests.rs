// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's organisation: what the server says the mailbox takes mail at
//! (`account.setServerAddresses`, the host's), the domains the owner adds
//! (`mail.setOrganisationDomains`), and what the sender and send warnings make of them.
//!
//! The people, domains and addresses are invented.

use mailcraft_model::{Address, FolderKind, Id, Message};
use serde_json::{Value, json};

use crate::Session;
use crate::agent::{Access, Class, access};

const OWN: &str = "avery@lumen.example";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let id = s
        .run("account.add", &json!({"email": OWN, "displayName": "Avery Quinn", "incoming": {"host": "imap.lumen.example"}, "outgoing": {"host": "smtp.lumen.example"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    (s, id)
}

fn message(s: &mut Session, account: Id, from: &str) -> Message {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    Message { account, folder, from: Address::new("Jordan Lee", from), subject: "Plans".into(), uid: 3, ..Default::default() }
}

fn tagged_external(s: &mut Session, account: Id, from: &str) -> bool {
    let m = message(s, account, from);
    s.sender_warnings(&m, false).iter().any(|w| w.kind() == "external")
}

fn outsiders_asked(s: &mut Session, to: &[&str]) -> bool {
    let lines = crate::send_warnings::Lines { to: to.join(", "), ..Default::default() };
    s.send_warnings_of(&lines).iter().any(|w| w.kind() == "outsidersSeeEachOther")
}

const FIVE: [&str; 5] = ["a@corvid.example", "b@corvid.example", "c@brightfield.example", "d@brightfield.example", "e@harborworks.example"];

#[test]
fn what_the_server_says_the_mailbox_takes_mail_at_is_the_owners() {
    let (mut s, id) = session();
    assert!(tagged_external(&mut s, id, "jordan@corvid.example"));
    assert!(outsiders_asked(&mut s, &FIVE));
    let r = s
        .run("account.setServerAddresses", &json!({"id": id, "addresses": ["Avery@Corvid.example", OWN, "nonsense", "aq@brightfield.example"]}))
        .unwrap();
    assert_eq!(r["accounts"][0]["serverAddresses"], json!(["avery@corvid.example", "aq@brightfield.example"]));
    assert!(!tagged_external(&mut s, id, "jordan@corvid.example"), "the warnings were worked out again");
    assert!(tagged_external(&mut s, id, "lin@harborworks.example"));
    assert!(!outsiders_asked(&mut s, &FIVE));
    // Mail from the owner's other address is the owner's own.
    let mine = message(&mut s, id, "avery@corvid.example");
    assert!(s.sender_warnings(&mine, false).is_empty());
}

#[test]
fn the_domains_the_owner_adds_count_as_inside() {
    let (mut s, id) = session();
    let r = s.run("mail.setOrganisationDomains", &json!({"domains": ["Corvid.Example", "@brightfield.example", "corvid.example"]})).unwrap();
    assert_eq!(r["domains"], json!(["corvid.example", "brightfield.example"]));
    assert_eq!(s.mailbox.organisation_domains, ["corvid.example", "brightfield.example"]);
    assert!(!tagged_external(&mut s, id, "jordan@corvid.example"));
    assert!(!outsiders_asked(&mut s, &FIVE));
    // Taken away again, and the warnings follow.
    s.run("mail.setOrganisationDomains", &json!({"domains": []})).unwrap();
    assert!(tagged_external(&mut s, id, "jordan@corvid.example"));
}

#[test]
fn a_domain_that_would_take_in_everybody_is_refused_and_nothing_changes() {
    let (mut s, _) = session();
    s.run("mail.setOrganisationDomains", &json!({"domains": ["corvid.example"]})).unwrap();
    for bad in
        [json!({"domains": ["gmail.com"]}), json!({"domains": ["co.uk"]}), json!({"domains": ["not a domain"]}), json!({"domains": [7]}), json!({})]
    {
        assert!(s.run("mail.setOrganisationDomains", &bad).is_err(), "{bad}");
    }
    let many: Vec<String> = (0..=mailcraft_model::organisation::MAX_ORGANISATION_DOMAINS).map(|i| format!("d{i}.example")).collect();
    assert!(s.run("mail.setOrganisationDomains", &json!({"domains": many})).is_err());
    assert_eq!(s.mailbox.organisation_domains, ["corvid.example"]);
}

#[test]
fn the_organisation_is_answered_whole() {
    let (mut s, id) = session();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"]})).unwrap();
    s.run("mail.setOrganisationDomains", &json!({"domains": ["brightfield.example"]})).unwrap();
    let r = s.run("mail.organisation", &json!({})).unwrap();
    assert_eq!(r["domains"], json!(["brightfield.example"]));
    assert_eq!(r["accounts"][0]["id"], json!(id));
    assert_eq!(r["accounts"][0]["serverAddresses"], json!(["avery@corvid.example"]));
    let all: Vec<&str> = r["organisation"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(all, ["brightfield.example", "corvid.example", "lumen.example"]);
}

#[test]
fn an_account_never_read_says_so() {
    let (mut s, _) = session();
    let r = s.run("mail.organisation", &json!({})).unwrap();
    assert_eq!(r["accounts"][0]["serverAddresses"], Value::Null);
}

#[test]
fn bad_params_are_refused() {
    let (mut s, id) = session();
    assert!(s.run("account.setServerAddresses", &json!({"id": 999, "addresses": []})).is_err());
    assert!(s.run("account.setServerAddresses", &json!({"id": id})).is_err());
    assert!(s.run("account.setServerAddresses", &json!({"id": id, "addresses": [1, 2]})).is_err());
    let huge: Vec<String> = (0..10_000).map(|i| format!("a{i}@corvid.example")).collect();
    let r = s.run("account.setServerAddresses", &json!({"id": id, "addresses": huge}));
    assert!(r.is_err() || s.mailbox.account(id).and_then(|a| a.server_addresses.as_ref()).is_some_and(|l| l.len() <= 100));
}

#[test]
fn undoing_a_change_of_the_domains_is_a_change_of_settings() {
    let (mut s, _) = session();
    s.run("mail.setOrganisationDomains", &json!({"domains": ["corvid.example"]})).unwrap();
    assert!(s.undo_changes_settings(false));
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.organisation_domains.is_empty());
}

#[test]
fn what_the_server_said_is_no_step_of_undo() {
    let (mut s, id) = session();
    s.run("mail.setOrganisationDomains", &json!({"domains": ["brightfield.example"]})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"]})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert!(s.mailbox.organisation_domains.is_empty(), "the owner's change is undone");
    assert_eq!(s.mailbox.account(id).and_then(|a| a.server_addresses.clone()), Some(vec!["avery@corvid.example".to_string()]));
}

#[test]
fn an_agent_never_says_what_the_server_said_and_asks_before_changing_the_organisation() {
    assert_eq!(access("account.setServerAddresses"), Some(Access::Never));
    assert_eq!(access("mail.setOrganisationDomains"), Some(Access::Owner(Class::Settings)));
    assert_eq!(access("mail.organisation"), Some(Access::Safe));
}

/// What the server said is a change to the mailbox, to be saved, though no step of Undo; the same
/// again changes nothing.
#[test]
fn what_the_server_says_is_to_be_saved() {
    let (mut s, id) = session();
    s.dirty = false;
    let steps = s.history.len();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"]})).unwrap();
    assert!(s.dirty);
    assert_eq!(s.history.len(), steps, "no step of Undo");
    s.dirty = false;
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["Avery@Corvid.example"]})).unwrap();
    assert!(!s.dirty, "the same addresses again");
}

const EWS_URL: &str = "https://exchange.lumen.example/EWS/Exchange.asmx";

/// An Exchange server account whose server said it takes mail at `avery@corvid.example`.
fn exchange() -> (Session, Id) {
    let mut s = Session::empty();
    let id = s.run("account.add", &json!({"email": OWN, "kind": "exchange", "ews": {"url": EWS_URL}})).unwrap()["id"].as_u64().unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"]})).unwrap();
    (s, id)
}

fn said(s: &Session, id: Id) -> Option<Vec<String>> {
    s.mailbox.account(id).and_then(|a| a.server_addresses.clone())
}

/// What the server said was said of one mailbox: another server, sign-in name or address for the
/// account forgets it (its server is asked again); a change that leaves the mailbox as it was
/// keeps it.
#[test]
fn another_mailbox_for_the_account_forgets_what_its_server_said() {
    let (mut s, id) = exchange();
    s.run("account.edit", &json!({"id": id, "displayName": "Avery Q"})).unwrap();
    assert_eq!(said(&s, id), Some(vec!["avery@corvid.example".to_string()]));
    s.run("account.edit", &json!({"id": id, "ews": {"url": "https://other.lumen.example/EWS/Exchange.asmx"}})).unwrap();
    assert_eq!(said(&s, id), None);
    assert!(tagged_external(&mut s, id, "jordan@corvid.example"));

    let (mut s, id) = exchange();
    s.run("account.edit", &json!({"id": id, "ews": {"url": EWS_URL, "username": "LUMEN\\other"}})).unwrap();
    assert_eq!(said(&s, id), None);

    let (mut s, id) = exchange();
    s.run("account.edit", &json!({"id": id, "email": "other@lumen.example"})).unwrap();
    assert_eq!(said(&s, id), None);
}

/// An undo back to the mailbox before keeps what was said of that one, never what the server of
/// the one after said; for the same mailbox, what its server said last stays.
#[test]
fn an_undo_to_the_mailbox_before_keeps_what_was_said_of_it() {
    let (mut s, id) = exchange();
    s.run("account.edit", &json!({"id": id, "ews": {"url": "https://other.lumen.example/EWS/Exchange.asmx"}})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@harbor.example"]})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(id).and_then(|a| a.ews.as_ref()).map(|e| e.url.as_str()), Some(EWS_URL));
    assert_eq!(said(&s, id), Some(vec!["avery@corvid.example".to_string()]));
}

/// An undo that changes only the organisation's domains is a change of settings, not of the
/// accounts, though the server said something else meanwhile (which the undo leaves).
#[test]
fn what_the_server_said_meanwhile_does_not_make_an_undo_a_change_of_the_accounts() {
    let (mut s, id) = session();
    s.run("mail.setOrganisationDomains", &json!({"domains": ["brightfield.example"]})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"]})).unwrap();
    assert_eq!(s.undo_reverts(false), Some(Class::Settings));
    // A real change of the accounts still is one.
    s.run("account.edit", &json!({"id": id, "displayName": "Avery Q"})).unwrap();
    assert_eq!(s.undo_reverts(false), Some(Class::Accounts));
}

/// What the address list's own entry of the account said is the fuller word: a look-up of the
/// account's own address (`lookedUp`, which gives a few addresses at most) never replaces it, and
/// is kept only while nothing has come from the address list; the address list's word replaces
/// either.
#[test]
fn a_look_up_never_replaces_what_the_address_list_said() {
    let (mut s, id) = exchange();
    let fuller = ["avery@corvid.example", "aq@brightfield.example", "avery@harbor.example"];
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": fuller})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"], "lookedUp": true})).unwrap();
    assert_eq!(said(&s, id), Some(fuller.iter().map(|a| a.to_string()).collect()));
    // Nothing from the address list: the look-up's answer is kept, and a later one replaces it.
    let (mut s, id) = session();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"], "lookedUp": true})).unwrap();
    assert_eq!(said(&s, id), Some(vec!["avery@corvid.example".to_string()]));
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["aq@brightfield.example"], "lookedUp": true})).unwrap();
    assert_eq!(said(&s, id), Some(vec!["aq@brightfield.example".to_string()]));
    // The address list's word replaces it, and from then on a look-up doesn't.
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": fuller})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@corvid.example"], "lookedUp": true})).unwrap();
    assert_eq!(said(&s, id).map(|l| l.len()), Some(3));
    assert!(s.run("account.setServerAddresses", &json!({"id": id, "addresses": [], "lookedUp": "yes"})).is_err());
}

/// Another mailbox for the account forgets where what was said came from too: a look-up for the
/// new one is kept.
#[test]
fn another_mailbox_takes_a_look_up_again() {
    let (mut s, id) = exchange();
    s.run("account.edit", &json!({"id": id, "ews": {"url": "https://other.lumen.example/EWS/Exchange.asmx"}})).unwrap();
    s.run("account.setServerAddresses", &json!({"id": id, "addresses": ["avery@harbor.example"], "lookedUp": true})).unwrap();
    assert_eq!(said(&s, id), Some(vec!["avery@harbor.example".to_string()]));
}
