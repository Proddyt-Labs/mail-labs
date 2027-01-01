// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2089: how full the mailbox is on its server: a line above the mail once it is nearly full,
//! and what is left of the room on File › Info.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;

use super::*;
use crate::people_view::testing;

#[test]
fn a_nearly_full_mailbox_is_said_above_its_mail_and_on_info() {
    const GB: u64 = 1 << 30;
    let mut w = testing::window("view.mail");
    let account = w.state().session.mailbox.accounts[0].id;
    let set = |w: &mut egui_kittest::Harness<'static, MailApp>, quota: Option<Quota>| {
        w.state_mut().session.mailbox.account_mut(account).unwrap().quota = quota;
        w.run_steps(3);
    };
    let notice = |w: &egui_kittest::Harness<'static, MailApp>| w.state().hit.rect("quotaNotice", account).is_some();
    w.run_steps(3);
    assert!(!notice(&w));
    // Not at 89 of 100, nor for a limit of nothing, as a file may have it; from 90 on.
    for quota in [Quota { used: 89, limit: 100 }, Quota { used: 5, limit: 0 }] {
        set(&mut w, Some(quota));
        assert!(!notice(&w), "{quota:?}");
    }
    set(&mut w, Some(Quota { used: 9 * GB, limit: 10 * GB }));
    assert!(notice(&w));
    assert!(w.query_by_label("The mailbox is nearly full: 9.0 GB of 10.0 GB").is_some());
    set(&mut w, Some(Quota { used: 11 * GB, limit: 10 * GB }));
    assert!(w.query_by_label("The mailbox is full: 11.0 GB of 10.0 GB").is_some());

    set(&mut w, Some(Quota { used: 2 * GB, limit: 10 * GB }));
    w.state_mut().execute("ui.backstage", json!({"value": true, "page": "info"})).unwrap();
    w.run_steps(5);
    assert!(w.query_by_label("8.0 GB free of 10.0 GB on the server").is_some());
    set(&mut w, None);
    assert!(w.query_by_label("8.0 GB free of 10.0 GB on the server").is_none());
}

/// In All Accounts the mailbox that is full is said by name, whichever account stands in for the
/// list, and in one account's own folder as before.
#[test]
fn all_accounts_says_which_mailbox_is_nearly_full() {
    let mut w = testing::window("view.mail");
    let app = w.state_mut();
    let first = app.session.mailbox.accounts[0].id;
    let other = app.execute("account.add", json!({"email": "ada@club.example", "kind": "local"})).unwrap()["id"].as_u64().unwrap();
    app.session.mailbox.account_mut(other).unwrap().quota = Some(Quota { used: 95, limit: 100 });
    app.execute("view.allAccounts", json!({})).unwrap();
    w.run_steps(3);
    assert!(w.state().hit.rect("quotaNotice", first).is_none());
    assert!(w.query_by_label("ada@club.example: The mailbox is nearly full: 95 bytes of 100 bytes").is_some());
    w.state_mut().session.mailbox.account_mut(first).unwrap().quota = Some(Quota { used: 100, limit: 100 });
    w.run_steps(3);
    let line = |id| w.state().hit.rect("quotaNotice", id).unwrap();
    assert!(line(first).max.y <= line(other).min.y, "one under the other");
    let inbox = w.state().session.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
    w.state_mut().execute("folder.select", json!({"id": inbox})).unwrap();
    w.run_steps(3);
    assert!(w.query_by_label("The mailbox is nearly full: 95 bytes of 100 bytes").is_some());
}
