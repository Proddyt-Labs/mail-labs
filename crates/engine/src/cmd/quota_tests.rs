// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! How full the mailbox is on its server (#2089), kept from a run that listed its folders.

use mailcraft_model::Quota;
use mailcraft_model::sync::{ListedFolder, SyncResult};
use serde_json::{Value, json};

use crate::Session;

#[test]
fn a_listing_brings_the_quota_and_takes_an_old_one_away() {
    let mut s = Session::empty();
    let account =
        s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let mut take = |listed: bool, quota: Option<Quota>| {
        let inbox = ListedFolder { remote: "INBOX".into(), name: "INBOX".into(), kind: mailcraft_model::FolderKind::Inbox, ..Default::default() };
        let listed = if listed { vec![inbox] } else { Vec::new() };
        let result = SyncResult { account, listed, quota, ..Default::default() };
        s.run("sync.apply", &json!({"result": result})).unwrap();
        s.run("account.list", &json!({})).unwrap()["accounts"][0]["quota"].clone()
    };
    assert_eq!(take(true, Some(Quota { used: 5, limit: 10 })), json!({"used": 5, "limit": 10}));
    // A piece without the list says nothing of it; a list without it, or a limit of nothing, takes it away.
    assert_eq!(take(false, None), json!({"used": 5, "limit": 10}));
    // Asked again after a deletion, it comes without the list.
    assert_eq!(take(false, Some(Quota { used: 2, limit: 10 })), json!({"used": 2, "limit": 10}));
    assert_eq!(take(true, None), Value::Null);
    assert_eq!(take(true, Some(Quota { used: 5, limit: 0 })), Value::Null);
}

fn with_quota() -> (Session, u64) {
    let mut s = Session::empty();
    let params = json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}});
    let account = s.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
    s.mailbox.account_mut(account).unwrap().quota = Some(Quota { used: 95, limit: 100 });
    (s, account)
}

/// The figure is the server's word: undo and redo of something else leave the newest.
#[test]
fn an_undo_leaves_the_newest_quota() {
    let (mut s, account) = with_quota();
    s.run("folder.new", &json!({"name": "Kept", "account": account})).unwrap();
    let newest = Some(Quota { used: 10, limit: 100 });
    let result = SyncResult { account, quota: newest, ..Default::default() };
    s.run("sync.apply", &json!({"result": result})).unwrap();
    for step in ["edit.undo", "edit.redo"] {
        s.run(step, &json!({})).unwrap();
        assert_eq!(s.mailbox.account(account).unwrap().quota, newest, "{step}");
    }
}

/// Another server or name to sign in with is another mailbox, and none is no server's: the old
/// figure goes. Any other setting leaves it.
#[test]
fn another_mailbox_has_no_figure_yet() {
    for (change, kept) in [
        (json!({"displayName": "Ada"}), true),
        (json!({"incoming": {"host": "IMAP.mail.example"}}), true),
        (json!({"incoming": {"host": "imap.other.example"}}), false),
        (json!({"username": "ada.byron"}), false),
        (json!({"incoming": null}), false),
    ] {
        let (mut s, account) = with_quota();
        let mut params = change.clone();
        params["id"] = json!(account);
        s.run("account.edit", &params).unwrap();
        assert_eq!(s.mailbox.account(account).unwrap().quota.is_some(), kept, "{change}");
    }
}

/// A run begun for the server or the user name the account had says nothing of the one it has now.
#[test]
fn a_late_run_of_the_old_server_leaves_no_quota() {
    for edit in [json!({"incoming": {"host": "imap.other.example"}}), json!({"username": "grace"})] {
        let (mut s, account) = with_quota();
        let old = s.mailbox.account(account).unwrap().sign_in_server(false);
        let mut params = edit.clone();
        params["id"] = json!(account);
        s.run("account.edit", &params).unwrap();
        let quota = Some(Quota { used: 1, limit: 100 });
        let mut result = serde_json::to_value(SyncResult { account, quota, ..Default::default() }).unwrap();
        result["server"] = json!(old);
        s.run("sync.apply", &json!({"result": result})).unwrap();
        assert_eq!(s.mailbox.account(account).unwrap().quota, None, "{edit}");
        // One of the server it has now is taken.
        result["server"] = json!(s.mailbox.account(account).unwrap().sign_in_server(false));
        s.run("sync.apply", &json!({"result": result})).unwrap();
        assert_eq!(s.mailbox.account(account).unwrap().quota, quota, "{edit}");
    }
}

/// A figure that can't be read says nothing: the rest of the result is taken.
#[test]
fn a_quota_that_cant_be_read_refuses_nothing_else() {
    let (mut s, account) = with_quota();
    let mut result = serde_json::to_value(SyncResult { account, ..Default::default() }).unwrap();
    for quota in [json!("full"), json!({"used": -1}), json!(7)] {
        result["quota"] = quota.clone();
        s.run("sync.apply", &json!({"result": result})).unwrap_or_else(|e| panic!("{quota}: {e}"));
        assert_eq!(s.mailbox.account(account).unwrap().quota, Some(Quota { used: 95, limit: 100 }), "{quota}");
    }
}
