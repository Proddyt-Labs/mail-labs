// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A message in the Outbox with a recipient that isn't an address is held with why, said once,
//! and goes once the address is put right (#1686). Fake servers and invented mail only.
#![cfg(not(target_arch = "wasm32"))]

#[allow(dead_code)]
#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use fake::{Fake, FakeSmtp, SmtpWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{apply_sync, sync_request};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;

const PASSWORD: &str = "hunter2";

/// One run, taken in; returns the problems it told.
fn sync(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let taken = apply_sync(s, mailcraft_net::sync(&request)).unwrap();
    taken["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str().map(str::to_string)).collect()
}

fn send(s: &mut Session, account: Id, to: &str, subject: &str) -> Id {
    s.run("mail.new", &json!({"account": account, "to": to, "subject": subject, "body": "Hello."})).unwrap();
    s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn an_address_that_cannot_be_used_is_said_once_and_can_be_put_right() {
    let smtp: FakeSmtp = Fake::smtp(SmtpWorld { user: "ada@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    // (No incoming server: only the Outbox is this run's business.)
    let added = json!({"email": "ada@example.org", "outgoing": {"host": "127.0.0.1", "port": smtp.port, "security": "none"}});
    let account = s.run("account.add", &added).unwrap()["id"].as_u64().unwrap();
    let bad = send(&mut s, account, "adä@example.org", "To me");
    send(&mut s, account, "kit@example.org", "To Kit");

    let why = "\"adä@example.org\" isn't an address mail can be sent to";
    assert_eq!(sync(&mut s, account), [format!("Couldn't send 'To me': {why}. It is held in the Outbox.")]);
    assert_eq!(s.mailbox.message(bad).unwrap().held, format!("It wasn't sent: {why}. Change it, or send it again."));
    assert_eq!(smtp.world().delivered.len(), 1, "the other message went");

    assert!(sync(&mut s, account).is_empty(), "said once");
    assert_eq!(smtp.world().delivered.len(), 1);

    s.run("mail.resend", &json!({"id": bad})).unwrap();
    s.run("compose.set", &json!({"to": "ada@example.org"})).unwrap();
    s.run("compose.send", &json!({})).unwrap();
    assert!(sync(&mut s, account).is_empty());
    assert_eq!(smtp.world().delivered.len(), 2);
    assert_eq!(smtp.world().delivered[1].recipients, ["ada@example.org"]);
}

/// benandez's first case end to end: a message held because nothing of it went is taken back with
/// Open Draft, the address is corrected, and it goes exactly once (#1686). The held copy is gone,
/// so the Outbox is empty and nothing is sent twice.
#[test]
fn a_hold_before_handover_is_taken_back_with_open_draft_and_goes_once() {
    let smtp: FakeSmtp = Fake::smtp(SmtpWorld { user: "ada@example.org".into(), password: PASSWORD.into(), auth: true, ..Default::default() });
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let added = json!({"email": "ada@example.org", "outgoing": {"host": "127.0.0.1", "port": smtp.port, "security": "none"}});
    let account = s.run("account.add", &added).unwrap()["id"].as_u64().unwrap();
    let bad = send(&mut s, account, "adä@example.org", "To me");

    let why = "\"adä@example.org\" isn't an address mail can be sent to";
    assert_eq!(sync(&mut s, account), [format!("Couldn't send 'To me': {why}. It is held in the Outbox.")]);
    assert!(smtp.world().delivered.is_empty(), "nothing of it went");

    // Open Draft takes the held message back; the address is corrected and it is sent.
    s.run("mail.editDraft", &json!({"id": bad})).unwrap();
    s.run("compose.set", &json!({"to": "ada@example.org"})).unwrap();
    let again = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();

    assert!(sync(&mut s, account).is_empty());
    assert_eq!(smtp.world().delivered.len(), 1, "it goes once");
    assert_eq!(smtp.world().delivered[0].recipients, ["ada@example.org"], "to the corrected address");
    assert!(sync(&mut s, account).is_empty(), "nothing goes a second time");
    assert_eq!(smtp.world().delivered.len(), 1);

    let outbox = s.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Outbox).unwrap();
    assert_eq!(s.mailbox.messages_in(outbox).count(), 0, "the Outbox is empty");
    assert!(bad == again || s.mailbox.message(bad).is_none(), "the held copy is not left behind");
}

/// benandez's second case end to end: a message handed over whose answer was lost may already
/// have gone, so Open Draft and Cancel Send both refuse it (#1686). The fake server takes the
/// message in and hangs up without answering.
#[test]
fn a_message_that_may_have_gone_is_refused_by_both_commands() {
    let smtp: FakeSmtp = Fake::smtp(SmtpWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        auth: true,
        hang_up_after_data: true,
        ..Default::default()
    });
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let added = json!({"email": "ada@example.org", "outgoing": {"host": "127.0.0.1", "port": smtp.port, "security": "none"}});
    let account = s.run("account.add", &added).unwrap()["id"].as_u64().unwrap();
    let id = send(&mut s, account, "kit@example.org", "To Kit");

    sync(&mut s, account);
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.held.is_empty() && !m.held_unsent && !m.sending, "held as may-have-gone, never takeable");
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err(), "Open Draft is refused");
    assert!(s.run("mail.cancelSend", &json!({"id": id})).is_err(), "Cancel Send is refused");
}
