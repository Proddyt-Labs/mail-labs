// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Review of #1036: the line over a message being written that says how it will be Digitally
//! signed is a button that assistive technology can read: its label is what it says, with the
//! key chosen and when there is none. Every key and address is invented.

use egui::accesskit::Role;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;

use crate::people_view::testing::{self, Window};

fn writing(key: bool) -> Window {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    let id =
        app.execute("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    if key {
        let key = json!({"format": "smime", "fingerprint": "ab".repeat(32), "label": "Ada Example"});
        app.execute("account.setSigning", json!({"account": id, "key": key})).unwrap();
    }
    app.run("mail.new", json!({"to": "bo@example.org", "subject": "Rota", "account": id})).unwrap();
    app.execute("compose.sign", json!({"value": true})).unwrap();
    h.run_steps(6);
    h
}

/// Whether a button is labelled with text that holds every one of `parts`.
fn button_says(h: &Window, parts: &[&str]) -> bool {
    h.query_all_by_label_contains(parts[0]).any(|n| {
        let node = n.accesskit_node();
        node.role() == Role::Button && node.label().is_some_and(|l| parts.iter().all(|p| l.contains(p)))
    })
}

#[test]
fn the_signing_line_is_a_button_labelled_with_what_it_says() {
    assert!(button_says(&writing(true), &["Digitally signed at Send with", "Ada Example"]), "no labelled signing button");
    assert!(button_says(&writing(false), &["choose the certificate or key to sign with"]), "the problem is read out too");
}

/// #2410: From changed in the window to an account that doesn't sign by default keeps a message
/// that was to be Digitally signed (by its account's Always) to be signed: the line says so.
#[test]
fn changing_from_to_another_account_keeps_the_message_signed() {
    let mut h = testing::window("view.mail");
    let app = h.state_mut();
    let _ = app.execute("ui.dismissReminder", json!({"all": true}));
    let a =
        app.execute("account.add", json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let key = json!({"format": "smime", "fingerprint": "ab".repeat(32), "label": "Ada Example"});
    app.execute("account.setSigning", json!({"account": a, "key": key, "always": true})).unwrap();
    let b =
        app.execute("account.add", json!({"email": "bo@lumen.example", "incoming": {"host": "imap.lumen.example"}})).unwrap()["id"].as_u64().unwrap();
    app.run("mail.new", json!({"to": "bo@example.org", "subject": "Rota", "account": a})).unwrap();
    assert_eq!(app.session.compose.as_ref().unwrap().sign, None);
    // What the From menu runs.
    app.execute("compose.set", json!({"account": b, "from": "bo@lumen.example"})).unwrap();
    assert_eq!(h.state().session.compose.as_ref().unwrap().sign, Some(true));
    h.run_steps(6);
    assert!(button_says(&h, &["choose the certificate or key to sign with"]), "the line says it can't be signed yet");
}
