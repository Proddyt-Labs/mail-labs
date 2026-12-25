// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A question about messages keeps the messages it asked about (#620): the selection may change
//! while it is open (an agent shares the window), and Delete for good deletes what was named.

use mailcraft_engine::Session;
use serde_json::json;

use crate::dialogs::Dialog;
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a
}

fn some_messages(a: &MailApp, n: usize) -> Vec<u64> {
    let mut ids: Vec<u64> = a.session.mailbox.messages.values().filter(|m| !m.draft && !m.incomplete && !m.unfetched).map(|m| m.id).collect();
    ids.sort_unstable();
    ids.truncate(n);
    ids
}

#[test]
fn delete_for_good_deletes_what_the_question_named_after_the_selection_changes() {
    let mut a = app();
    let ids = some_messages(&a, 5);
    let (asked, others) = ids.split_at(1);
    a.session.sel.messages = asked.to_vec();
    assert_eq!(a.run("mail.deletePermanently", json!({})).unwrap()["pending"], "confirm");
    let Some(Dialog::Confirm { command, params, ask }) = a.dialog.take() else { panic!("the owner is asked first") };
    assert!(ask.text.contains("message"), "{}", ask.text);
    // While the question is up, the selection becomes four other messages.
    a.session.sel.messages = others.to_vec();
    let params = crate::dialogs::answered(&params, &ask.with, None);
    crate::dialogs::go_ahead(&mut a, &command, params);
    assert!(a.session.mailbox.message(asked[0]).is_none(), "the message that was asked about is gone");
    for id in others {
        assert!(a.session.mailbox.message(*id).is_some(), "message {id} was never asked about");
    }
}

/// Delete Permanently with a visible message and a collapsed group's row selected (#929): the
/// question counts and names the visible message alone, so a yes never deletes what the group
/// hides, with conversations off as well as on.
#[test]
fn delete_for_good_never_takes_a_collapsed_groups_row() {
    let mut a = app();
    a.session.run("folder.select", &json!({"kind": "inbox"})).unwrap();
    a.session.sel.messages.clear();
    let rows = a.session.rows().to_vec();
    let group = rows.iter().find(|r| r.group.is_some()).and_then(|r| r.group.clone()).unwrap();
    a.session.run("view.collapseGroup", &json!({"group": group})).unwrap();
    let rows = a.session.rows().to_vec();
    let head = rows.iter().find(|r| r.folded.is_some()).cloned().unwrap();
    let seen = rows.iter().find(|r| r.folded.is_none() && r.under.is_none() && !head.members.contains(&r.id)).map(|r| r.id).unwrap();
    assert!(!a.session.view.conversations, "the sample's list is not in conversations");
    a.session.sel.messages = vec![seen, head.id];
    assert_eq!(a.run("mail.deletePermanently", json!({})).unwrap()["pending"], "confirm");
    let Some(Dialog::Confirm { command, params, ask }) = a.dialog.take() else { panic!("the owner is asked first") };
    assert_eq!(ask.with["ids"], json!([seen]), "{}", ask.with);
    let params = crate::dialogs::answered(&params, &ask.with, None);
    crate::dialogs::go_ahead(&mut a, &command, params);
    assert!(a.session.mailbox.message(seen).is_none(), "the visible message is gone");
    assert!(head.members.iter().all(|id| a.session.mailbox.message(*id).is_some()), "the group is all still here");
}
