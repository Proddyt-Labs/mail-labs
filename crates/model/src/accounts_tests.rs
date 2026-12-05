// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The accounts in one place (#775): the rows of the list and the default account.

use crate::*;

/// An account at `email` of `kind`.
fn account(email: &str, kind: AccountKind) -> Account {
    Account { email: email.into(), kind, ..Default::default() }
}

/// A Microsoft account with a shared mailbox opened through it: the mailbox, the account, the
/// shared mailbox.
fn with_shared() -> (Mailbox, Id, Id) {
    let mut mb = Mailbox::default();
    let owner = mb.add_account(account("a@example.org", AccountKind::Microsoft));
    let shared = mb.add_shared_mailbox(owner, "team@example.org").unwrap();
    (mb, owner, shared)
}

/// A row is its account, and the default account is the first added wherever the owner puts it in
/// the folder pane: one row says so, and only one.
#[test]
fn one_row_is_the_default_account() {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "a@example.org");
    let a = mb.accounts[0].id;
    let b = mb.add_account(account("b@example.org", AccountKind::Microsoft));
    let shared = mb.add_shared_mailbox(b, "team@example.org").unwrap();
    let defaults = |mb: &Mailbox| mb.account_rows().iter().filter(|row| row.is_default()).map(|row| row.id).collect::<Vec<_>>();
    assert_eq!(defaults(&mb), [a]);
    mb.move_account(a, None).unwrap();
    assert_eq!(mb.account_rows().iter().map(|row| row.id).collect::<Vec<_>>(), [b, shared, a]);
    assert_eq!(defaults(&mb), [a]);
    assert!(mb.default_account_row().is_some_and(|row| row.id == a && row.is_default()));
    assert_eq!(mb.account_row(b).map(|row| (row.email.clone(), row.is_default())), Some(("b@example.org".into(), false)));
    assert!(mb.account_row(424_242).is_none());
    for row in mb.account_rows() {
        assert!(std::ptr::eq(row.account(), mb.account(row.id).unwrap()));
    }
    // Two accounts with one id, as a file may have them: the first added is the default.
    mb.accounts[1].id = a;
    assert_eq!(mb.account_rows().iter().filter(|row| row.is_default()).map(|row| row.email.clone()).collect::<Vec<_>>(), ["a@example.org"]);
    mb.accounts.clear();
    assert!(mb.default_account_row().is_none() && mb.account_rows().is_empty());
}

/// The rows are the accounts of the folder pane's list, in its order, and the default account's
/// row is the default account: after a move, with a shared mailbox whose owner is gone, and with
/// two accounts of one id.
#[test]
fn the_rows_are_the_accounts_in_order() {
    let same = |mb: &Mailbox, when: &str| {
        let (rows, accounts) = (mb.account_rows(), mb.accounts_in_order());
        assert_eq!(rows.len(), accounts.len(), "{when}");
        assert!(rows.iter().zip(&accounts).all(|(row, a)| std::ptr::eq(row.account(), *a)), "{when}");
        match (mb.default_account_row(), mb.default_account()) {
            (Some(row), Some(a)) => assert!(std::ptr::eq(row.account(), a), "{when}"),
            (row, a) => assert!(row.is_none() && a.is_none(), "{when}"),
        }
    };
    same(&Mailbox::default(), "no account");
    let (mut mb, owner, shared) = with_shared();
    let last = mb.add_account(account("b@example.org", AccountKind::Imap));
    same(&mb, "as added");
    mb.move_account(last, Some(owner)).unwrap();
    same(&mb, "moved");
    assert_eq!(mb.account_rows().iter().map(|row| row.id).collect::<Vec<_>>(), [last, owner, shared]);
    assert_eq!(mb.default_account_row().map(|row| row.id), Some(owner));
    mb.account_mut(shared).unwrap().shared_of = Some(424_242);
    same(&mb, "its owner is gone");
    mb.accounts[2].id = owner;
    same(&mb, "one id twice");
}

/// A row says what the list said when it was made: it holds the account and nothing else of the
/// mailbox.
#[test]
fn a_row_shows_its_account_alone() {
    let (mb, owner, _) = with_shared();
    let shown = format!("{:?}", mb.account_row(owner).unwrap());
    assert!(shown.contains("a@example.org") && !shown.contains("team@example.org"), "{shown}");
}
