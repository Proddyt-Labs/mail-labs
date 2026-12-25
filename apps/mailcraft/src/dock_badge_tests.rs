// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Dock's number: the tray dot's count, shown only when it changes, gone at zero or when off.

use super::*;

#[test]
fn the_label_is_the_count_and_nothing_at_zero() {
    assert_eq!(label(0), None);
    assert_eq!(label(1).as_deref(), Some("1"));
    assert_eq!(label(42).as_deref(), Some("42"));
    assert_eq!(label(12_345).as_deref(), Some("12345"));
    assert_eq!(label(usize::MAX), Some(usize::MAX.to_string()));
}

#[test]
fn the_dock_is_told_only_when_the_label_changes() {
    let mut badge = DockBadge::default();
    // The first frame always says what the Dock should show, nothing included: a badge left by an
    // earlier run of the same copy is taken away.
    assert_eq!(badge.change(Some(0)), Some(None));
    badge.update(Some(0));
    assert_eq!(badge.change(Some(0)), None);
    assert_eq!(badge.change(None), None, "off and nothing unread show the same: no badge");
    assert_eq!(badge.change(Some(3)), Some(Some("3".into())));
    badge.update(Some(3));
    assert_eq!(badge.change(Some(3)), None, "an unchanged count isn't given to AppKit on every frame");
    assert_eq!(badge.change(Some(2)), Some(Some("2".into())));
    badge.update(Some(2));
    assert_eq!(badge.change(None), Some(None), "turning the option off takes the badge away");
    badge.update(None);
    assert_eq!(badge.change(Some(2)), Some(Some("2".into())), "and turning it on again brings it back");
}

#[test]
fn the_count_is_the_unread_mail_in_the_inboxes_of_the_owners_server_accounts() {
    use mailcraft_model::{Account, AccountKind, FolderKind, Mailbox, Message};
    let mut mailbox = Mailbox::default();
    let own = |mailbox: &mut Mailbox, kind, email: &str| mailbox.add_account(Account { kind, email: email.into(), ..Default::default() });
    let imap = own(&mut mailbox, AccountKind::Imap, "avery@example.org");
    let microsoft = own(&mut mailbox, AccountKind::Microsoft, "blair@example.org");
    let shared = mailbox.add_account(Account { kind: AccountKind::Microsoft, shared_of: Some(microsoft), ..Default::default() });
    let local = mailbox.add_account(Account::default());
    let add = |mailbox: &mut Mailbox, account, kind, read| {
        let folder = mailbox.folder_of_kind(account, kind).unwrap();
        mailbox.add_message(Message { account, folder, read, ..Default::default() }).unwrap()
    };
    let first = add(&mut mailbox, imap, FolderKind::Inbox, false);
    let second = add(&mut mailbox, imap, FolderKind::Inbox, false);
    add(&mut mailbox, imap, FolderKind::Inbox, true);
    let third = add(&mut mailbox, microsoft, FolderKind::Inbox, false);
    // None of these count: a shared mailbox, mail on this computer, Junk, Archive.
    add(&mut mailbox, shared, FolderKind::Inbox, false);
    add(&mut mailbox, local, FolderKind::Inbox, false);
    add(&mut mailbox, imap, FolderKind::Junk, false);
    add(&mut mailbox, microsoft, FolderKind::Archive, false);
    let mut session = mailcraft_engine::Session::new(mailbox);
    assert_eq!(crate::tray::unread_inbox_count(&mut session), 3);
    session.run("mail.markRead", &serde_json::json!({"id": first})).unwrap();
    assert_eq!(crate::tray::unread_inbox_count(&mut session), 2);
    session.run("mail.markRead", &serde_json::json!({"ids": [second, third]})).unwrap();
    assert_eq!(label(crate::tray::unread_inbox_count(&mut session)), None, "the unread shared, local, Junk and Archive mail shows no badge");
    session.run("edit.undo", &serde_json::json!({})).unwrap();
    assert_eq!(crate::tray::unread_inbox_count(&mut session), 2, "undo brings the number back");
    assert_eq!(crate::tray::unread_inbox_count(&mut mailcraft_engine::Session::empty()), 0);
}
