// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The other addresses of an account's own mailbox, as its calendar server says them
//! (`calendar-user-address-set` of who is signed in, RFC 6638 section 2.4.1): for a person who gets
//! mail at several addresses and never typed them here.
//!
//! They go by the server's word alone, so they are kept apart from the aliases the owner typed
//! ([`crate::Account::aliases`]) and do one thing: a reply to all leaves them out, and mail in Sent
//! Items from one is the owner's ([`Mailbox::is_told_own`]). They are never offered in From, a
//! reply never goes out from one, and nothing that says whom to trust asks for them: they are not
//! in [`crate::Account::own_addresses`]. One that something here says is somebody else's isn't used.

use serde::{Deserialize, Serialize};

use crate::{Account, Id, Mailbox, mail_address};

/// The addresses a calendar server said are the owner's. Not a setting; kept with the account, so
/// that they are known when the server isn't reached.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DavOwn {
    /// When the server last said (Unix seconds); 0: never.
    pub at: i64,
    /// In lower case, each once, at most [`DavOwn::MAX`]. The account's own address is among them, or
    /// there are none: an answer without it is about somebody else.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub addresses: Vec<String>,
}

fn clean(addresses: &[String]) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for address in addresses.iter().filter_map(|a| mail_address(a)).map(|a| a.to_ascii_lowercase()) {
        // (`*@domain` is everybody's there.)
        if kept.len() < DavOwn::MAX && !address.starts_with("*@") && !kept.contains(&address) {
            kept.push(address);
        }
    }
    kept
}

impl DavOwn {
    /// Most addresses kept, the account's own among them.
    pub const MAX: usize = 100;

    /// What the server said at `at` of the account at `email`.
    pub fn said(email: &str, addresses: &[String], at: i64) -> DavOwn {
        let own = |a: &&String| a.trim().eq_ignore_ascii_case(email.trim());
        // (The account's own first, wherever it is in the list: it isn't what is cut.)
        let Some(first) = addresses.iter().find(own) else { return DavOwn { at, addresses: Vec::new() } };
        let mut all = vec![first.clone()];
        all.extend(addresses.iter().filter(|a| !own(a)).take(DavOwn::MAX.saturating_mul(4)).cloned());
        DavOwn { at, addresses: clean(&all) }
    }

    pub(crate) fn is_none(&self) -> bool {
        *self == DavOwn::default()
    }

    /// Only addresses, each once, no more than are kept: for a list from a file.
    pub(crate) fn tidy(&mut self) {
        self.addresses = clean(&self.addresses);
    }

    /// The addresses besides `email`, the account's own; none when that isn't among them (it was
    /// changed since: what was said is of another mailbox).
    pub fn others(&self, email: &str) -> impl Iterator<Item = &str> {
        let email = email.trim();
        let known = self.addresses.iter().any(|a| a.eq_ignore_ascii_case(email));
        self.addresses.iter().map(String::as_str).filter(move |a| known && !a.eq_ignore_ascii_case(email))
    }
}

/// How many: an address stays out of debug output, which may reach a log.
impl std::fmt::Debug for DavOwn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DavOwn").field("at", &self.at).field("addresses", &self.addresses.len()).finish()
    }
}

impl Account {
    /// The other addresses its calendar server says are the owner's. [`Mailbox::is_told_own`]
    /// says which of them count.
    pub fn told_addresses(&self) -> impl Iterator<Item = &str> {
        self.dav.iter().filter(|_| self.may_have_dav()).flat_map(|dav| dav.own.others(&self.email))
    }
}

impl Mailbox {
    /// Whether `email` is another address of the mailbox of `account` by its calendar server's word,
    /// and nothing here says that it is somebody else's. For leaving the owner out of a reply to all
    /// and for the owner's own mail in Sent Items; never for whom to trust.
    pub fn is_told_own(&self, account: Id, email: &str) -> bool {
        let email = email.trim();
        self.account(account).is_some_and(|a| a.told_addresses().any(|told| told.eq_ignore_ascii_case(email)) && !self.is_anothers(a, email))
    }

    /// Whether `email` is said here to be somebody else's than `account`'s owner: another account's
    /// or a shared mailbox's, one that is only sent as, whose calendar or contacts are shared, or a
    /// contact's of another name.
    fn is_anothers(&self, account: &Account, email: &str) -> bool {
        let is = |a: &str| a.trim().eq_ignore_ascii_case(email);
        // (The owner's own card has the account's address or name. One without a name says nothing: it
        // goes by an address of its own.)
        let mine = |c: &crate::Contact| {
            let name = c.name();
            c.has_email(&account.email) || name.eq_ignore_ascii_case(account.display_name.trim()) || c.has_email(&name)
        };
        self.accounts.iter().any(|a| (a.id != account.id && a.is_own(email)) || a.sender_address(email).is_some_and(|s| !s.kind.is_alias()))
            || self.calendars.iter().filter_map(|c| c.owner.as_ref()).any(|o| is(&o.address))
            || self.contact_folders.iter().filter_map(|f| f.owner.address()).any(is)
            || self.contacts.values().any(|c| c.has_email(email) && !mine(c))
    }
}

#[cfg(test)]
#[path = "dav_own_tests.rs"]
mod dav_own_tests;
