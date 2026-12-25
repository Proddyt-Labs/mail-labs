// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #1089: the outgoing server may sign in with a user name and password of its own. Kept through
//! a save and a load, and never for an account that has no outgoing server or signs in with a
//! token.

use mailcraft_model::{Account, Mailbox};
use serde_json::{Value, json};

use crate::Session;

fn session() -> Session {
    Session::new(Mailbox::with_local_account("Ada Lovelace", "ada@example.org"))
}

fn refusal(s: &mut Session, id: &str, params: Value) -> String {
    match s.run(id, &params) {
        Err(e) => e.to_string(),
        Ok(answer) => panic!("{id} {params} wasn't refused: {answer}"),
    }
}

/// The account `id` as the mailbox file has it after a save and a load.
fn reloaded(s: &Session, id: u64) -> Account {
    let file = crate::io::write_mailbox(&s.mailbox).unwrap();
    crate::io::read_mailbox(&file).unwrap().accounts.into_iter().find(|a| a.id == id).unwrap()
}

#[test]
fn an_outgoing_server_may_have_its_own_user_name() {
    let mut s = session();
    let account = json!({"email": "ada@relay.example", "incoming": {"host": "imap.relay.example"},
        "outgoing": {"host": "smtp.relay.example", "port": 587, "security": "starttls"},
        "outgoingOwnSignIn": true, "outgoingUsername": "ada@smtp.example"});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    let saved = reloaded(&s, id);
    assert!(saved.outgoing_own_sign_in);
    assert_eq!(saved.outgoing_username, "ada@smtp.example");
    assert_eq!(saved.outgoing_login(), "ada@smtp.example");

    let listed = s.run("account.list", &json!({})).unwrap();
    let shown = listed.as_array().or_else(|| listed["accounts"].as_array()).unwrap().iter().find(|a| a["id"] == id).unwrap().clone();
    assert_eq!(shown["outgoingOwnSignIn"], true);
    assert_eq!(shown["outgoingUsername"], "ada@smtp.example");

    // Off again, and the name goes with it: a hidden field is not kept.
    s.run("account.edit", &json!({"id": id, "outgoingOwnSignIn": false})).unwrap();
    let saved = reloaded(&s, id);
    assert!(!saved.outgoing_own_sign_in);
    assert!(saved.outgoing_username.is_empty());
    assert_eq!(saved.outgoing_login(), "ada@relay.example");
}

#[test]
fn the_choice_needs_an_outgoing_server_and_a_password_sign_in() {
    let mut s = session();
    let plain = json!({"email": "ada@relay.example", "incoming": {"host": "imap.relay.example"},
        "outgoing": {"host": "smtp.relay.example"}, "outgoingOwnSignIn": true, "outgoingUsername": "ada@smtp.example"});
    let id = s.run("account.add", &plain).unwrap()["id"].as_u64().unwrap();
    assert!(refusal(&mut s, "account.edit", json!({"id": id, "outgoingOwnSignIn": "yes"})).contains("true or false"));

    // No outgoing server: nothing to choose, and no name kept.
    s.run("account.edit", &json!({"id": id, "outgoing": null})).unwrap();
    let saved = reloaded(&s, id);
    assert!(!saved.outgoing_own_sign_in);
    assert!(saved.outgoing_username.is_empty());

    // A provider's sign-in always shows its token.
    let cloud = json!({"email": "ada@cloud.example", "incoming": {"host": "imap.cloud.example"},
        "outgoing": {"host": "smtp.cloud.example"}, "auth": "oauth2",
        "outgoingOwnSignIn": true, "outgoingUsername": "ada@smtp.example"});
    assert!(refusal(&mut s, "account.add", cloud).contains("password"));
}

#[test]
fn the_sign_in_goes_with_the_outgoing_host_it_was_set_for() {
    let mut s = session();
    let account = json!({"email": "ada@relay.example", "incoming": {"host": "imap.relay.example"},
        "outgoing": {"host": "smtp.relay.example", "port": 587}, "outgoingOwnSignIn": true, "outgoingUsername": "ada@smtp.example"});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    // The same host again (another port, another way of writing it) keeps it.
    s.run("account.edit", &json!({"id": id, "outgoing": {"host": " SMTP.Relay.example ", "port": 465}})).unwrap();
    let saved = reloaded(&s, id);
    assert!(saved.outgoing_own_sign_in);
    assert_eq!(saved.outgoing_username, "ada@smtp.example");
    // Another host starts without it, and without the name.
    s.run("account.edit", &json!({"id": id, "outgoing": {"host": "smtp.other.example"}})).unwrap();
    let saved = reloaded(&s, id);
    assert!(!saved.outgoing_own_sign_in);
    assert!(saved.outgoing_username.is_empty());
    // Unless the same call says the other server has its own too.
    s.run(
        "account.edit",
        &json!({"id": id, "outgoing": {"host": "smtp.other.example"},
        "outgoingOwnSignIn": true, "outgoingUsername": "ada@other.example"}),
    )
    .unwrap();
    let saved = reloaded(&s, id);
    assert!(saved.outgoing_own_sign_in);
    assert_eq!(saved.outgoing_username, "ada@other.example");
}

#[test]
fn hostile_params_never_panic() {
    let mut s = session();
    let account = json!({"email": "ada@relay.example", "incoming": {"host": "imap.relay.example"},
        "outgoing": {"host": "smtp.relay.example"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    for value in [json!(null), json!(1), json!(-1), json!([]), json!({}), json!("x".repeat(10_000))] {
        let _ = s.run("account.edit", &json!({"id": id, "outgoingOwnSignIn": value}));
        let _ = s.run("account.edit", &json!({"id": id, "outgoingUsername": value}));
    }
    // CR and LF never reach a command line or a header.
    s.run("account.edit", &json!({"id": id, "outgoingOwnSignIn": true, "outgoingUsername": "ada\r\nX-Evil: 1"})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().outgoing_username, "ada  X-Evil: 1");
}

#[test]
fn a_relay_and_a_sign_in_of_its_own_are_refused_together() {
    let mut s = session();
    let account = json!({"email": "ada@relay.example", "incoming": {"host": "imap.relay.example"},
        "outgoing": {"host": "smtp.relay.example"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    let both = refusal(&mut s, "account.edit", json!({"id": id, "outgoingOwnSignIn": true, "outgoingWithoutSignIn": true}));
    assert!(both.contains("can't both be true"), "{both}");
    assert!(!s.mailbox.account(id).unwrap().outgoing_own_sign_in);
    assert!(!s.mailbox.account(id).unwrap().outgoing_without_sign_in);
}
