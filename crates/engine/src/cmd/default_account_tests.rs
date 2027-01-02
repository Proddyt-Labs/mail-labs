// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #775: `account.setDefault` makes an account the default one, which new mail is written from;
//! `account.list` says which it is, Undo puts the old one back, and what can't be one is refused.

use mailcraft_model::Id;
use serde_json::{Value, json};

use crate::Session;
use crate::agent::{self, Access};

/// A, on this computer only, then B and C on mail servers; their ids.
fn three() -> (Session, [Id; 3]) {
    let mut s = Session::empty();
    let a = s.run("account.add", &json!({"email": "a@example.org"})).unwrap()["id"].as_u64().unwrap();
    let mut add = |email: &str| {
        s.run("account.add", &json!({"email": email, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}})).unwrap()["id"]
            .as_u64()
            .unwrap()
    };
    let (b, c) = (add("b@example.org"), add("c@example.org"));
    (s, [a, b, c])
}

fn defaults(s: &mut Session) -> Vec<Id> {
    let list = s.run("account.list", &json!({})).unwrap();
    list["accounts"].as_array().unwrap().iter().filter(|a| a["isDefault"] == json!(true)).map(|a| a["id"].as_u64().unwrap()).collect()
}

fn set(s: &mut Session, params: Value) -> Result<Value, String> {
    s.run("account.setDefault", &params).map_err(|e| e.to_string())
}

/// B becomes the default: account.list says so, a new message with no account in view is written
/// from it, and choosing it again changes nothing.
#[test]
fn an_account_is_made_the_default_one() {
    let (mut s, [a, b, _]) = three();
    assert_eq!(defaults(&mut s), [a]);
    assert_eq!(set(&mut s, json!({"id": b})).unwrap(), json!({"changed": true, "default": b}));
    assert_eq!(defaults(&mut s), [b]);
    s.view.folder = 0;
    s.run("mail.new", &json!({"to": "lin@example.net", "subject": "Hello"})).unwrap();
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let m = s.mailbox.message(sent).unwrap();
    assert_eq!((m.account, m.from.email.as_str()), (b, "b@example.org"));
    assert_eq!(set(&mut s, json!({"id": b})).unwrap(), json!({"changed": false, "default": b}));
}

/// Undo puts the default back as it was, and Redo makes the chosen one the default again.
#[test]
fn undo_puts_the_default_back() {
    let (mut s, [a, _, c]) = three();
    set(&mut s, json!({"id": c})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(defaults(&mut s), [a]);
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(defaults(&mut s), [c]);
}

/// An account that can't send, a shared mailbox, one that isn't here and junk are refused, and the
/// default stays as it was.
#[test]
fn what_cant_be_the_default_is_refused() {
    let (mut s, [a, ..]) = three();
    let owner = s.run("account.add", &json!({"email": "owner@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let shared = s.run("account.addSharedMailbox", &json!({"account": owner, "address": "team@example.org"})).unwrap()["id"].as_u64().unwrap();
    let archive =
        s.run("account.add", &json!({"email": "archive@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    for params in [json!({"id": a}), json!({"id": shared}), json!({"id": archive}), json!({"id": 999_999}), json!({"id": "one"}), json!({})] {
        assert!(set(&mut s, params.clone()).is_err(), "{params}");
        assert_eq!(defaults(&mut s), [a], "{params}");
    }
    // The account the shared mailbox is opened through can be.
    assert_eq!(set(&mut s, json!({"id": owner})).unwrap()["changed"], json!(true));
}

/// An agent may choose the default account without asking, as it may move an account: nothing
/// leaves this computer, and Undo puts it back.
#[test]
fn an_agent_sets_the_default_without_asking() {
    assert_eq!(agent::access("account.setDefault"), Some(Access::Safe));
}
