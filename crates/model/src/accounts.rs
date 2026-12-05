// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One place to ask which accounts there are, in what order, and which one is the default (#775).
//!
//! [`Mailbox::account_rows`] lists them as the folder pane does, [`Mailbox::default_account_row`]
//! is the default one, and [`Mailbox::account_row`] is the one with an id. They give
//! [`AccountRow`]s: an account with what the list says of it.
//!
//! ```
//! # let mailbox = mailcraft_model::Mailbox::default();
//! let names: Vec<&str> = mailbox.account_rows().into_iter().map(|row| row.account().name.as_str()).collect();
//! let default = mailbox.account_rows().into_iter().find(|row| row.is_default());
//! # let _ = (names, default);
//! ```

use std::ops::Deref;

use crate::{Account, Id, Mailbox};

/// One account of the list: the account itself (its fields read as the account's: `row.id`,
/// `row.email`), and what the list of accounts says of it. It is worked out when the row is made
/// and holds nothing else of the mailbox, which can't change while a row is borrowed from it.
#[derive(Clone, Copy, Debug)]
pub struct AccountRow<'a> {
    account: &'a Account,
    is_default: bool,
}

impl<'a> AccountRow<'a> {
    /// The row of `account`, which is one of `mailbox`'s.
    fn new(mailbox: &'a Mailbox, account: &'a Account) -> Self {
        // (The account in its place, not its id: until [`Mailbox::repair`] gives them their own,
        // two accounts of a file may have one id.)
        let is_default = mailbox.default_account().is_some_and(|default| std::ptr::eq(default, account));
        AccountRow { account, is_default }
    }

    /// The account itself, for as long as the mailbox is borrowed.
    pub fn account(self) -> &'a Account {
        self.account
    }

    /// Whether it is the default account ([`Mailbox::default_account`]).
    pub fn is_default(&self) -> bool {
        self.is_default
    }
}

impl Deref for AccountRow<'_> {
    type Target = Account;

    fn deref(&self) -> &Account {
        self.account
    }
}

impl Mailbox {
    /// The accounts in the order the folder pane lists them ([`Mailbox::accounts_in_order`]), as
    /// rows. Each account is listed once, whatever it is or can do: a caller filters the rows.
    /// (Where two accounts have one id, until [`Mailbox::repair`] gives them their own, one may be
    /// missing or listed twice.)
    pub fn account_rows(&self) -> Vec<AccountRow<'_>> {
        self.accounts_in_order().into_iter().map(|a| AccountRow::new(self, a)).collect()
    }

    /// The default account ([`Mailbox::default_account`]) as a row, whatever it is or can do.
    pub fn default_account_row(&self) -> Option<AccountRow<'_>> {
        self.default_account().map(|a| AccountRow::new(self, a))
    }

    /// The account `id` ([`Mailbox::account`]) as a row.
    pub fn account_row(&self, id: Id) -> Option<AccountRow<'_>> {
        self.account(id).map(|a| AccountRow::new(self, a))
    }
}
