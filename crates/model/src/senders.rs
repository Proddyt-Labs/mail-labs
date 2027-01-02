// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's other sender addresses (#797): the addresses its outgoing server lets it send
//! from over the same sign-in. A message is from one of them when the owner picks it as From.
//! Each is of a kind (#1313), which the owner names:
//! - an **alias** is another address of the owner's own mailbox (`support@`, an address at another
//!   domain of the owner's). It counts as the owner's own ([`Account::own_addresses`]), and a
//!   reply or forward is from the alias the original was sent to.
//! - a **send-as address** belongs to others (a distribution list, a group, another person's
//!   mailbox). It is offered in From and nothing more: it is never the owner's own, as anybody,
//!   a spoofer too, may send mail from it, and a reply to mail sent to it is from the account's
//!   own address.
//!
//! An account kept in step by IMAP and sending through SMTP has them as the owner types them
//! ([`Account::takes_sender_addresses`]), and a JMAP account as its server lists them, its
//! identities (RFC 8621 §6, [`Account::sender_addresses_from_server`], #2377), each an alias. A Microsoft account
//! sends as another address only with a permission its server gives, which this does not ask
//! for. Another account's list is kept in its file as it is and never used.

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{Account, AccountKind, Address, Message, clean_name, mailbox_address};

/// Most sender addresses one account keeps besides its own.
pub const MAX_SENDER_ADDRESSES: usize = 50;

/// The longest state of a JMAP server's identities that is kept.
const MAX_SENDER_STATE: usize = 256;

/// The state of a JMAP server's identities as it is kept (#2377): a string of a few printable
/// characters, else none. Held to the same rule wherever it comes from, the server's answer or a
/// command's parameters, which count as hostile.
pub fn sender_state(state: &str) -> Option<String> {
    (!state.is_empty() && state.len() <= MAX_SENDER_STATE && state.chars().all(|c| c.is_ascii_graphic())).then(|| state.to_string())
}

/// Headers that say which of the owner's addresses a message was delivered to, read after its
/// To and Cc lines: the address it was sent to before the server took it to the mailbox, and the
/// mailbox's own. Read top down above the first `Received` header, the topmost value of each only.
const DELIVERED_TO: [&str; 2] = ["x-original-to", "delivered-to"];

/// Whose a sender address is (#1313). An entry from before there were kinds is an alias; any kind
/// a file names but `"alias"` (one this version doesn't know, a number, `null`) is a send-as
/// address, never the owner's own ([`kind_or_send_as`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SenderKind {
    /// Another address of the owner's own mailbox: counts as the owner's own.
    #[default]
    Alias,
    /// An address of others' the owner may send as: offered in From, never the owner's own.
    SendAs,
}

/// A sender address's kind as a file has it: `"alias"` is an alias, anything else a send-as
/// address (fails closed; the address stays in From). Only a kind left out is an alias.
fn kind_or_send_as<'de, D: Deserializer<'de>>(d: D) -> Result<SenderKind, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Any {
        Text(String),
        Other(IgnoredAny),
    }
    Ok(match Any::deserialize(d)? {
        Any::Text(t) if t == "alias" => SenderKind::Alias,
        Any::Text(_) | Any::Other(_) => SenderKind::SendAs,
    })
}

impl SenderKind {
    pub fn is_alias(&self) -> bool {
        *self == SenderKind::Alias
    }
}

/// One of an account's other sender addresses: the address, its kind, the name recipients see
/// beside it (the account's own when empty), and the signature its messages start with (the
/// account's own when empty).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SenderAddress {
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub display_name: String,
    /// A [`crate::Signature`] name, for new messages, replies and forwards alike.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub signature: String,
    #[serde(deserialize_with = "kind_or_send_as")]
    pub kind: SenderKind,
}

/// Why a list of sender addresses can't be kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SenderProblem {
    /// This isn't an address mail can be sent from.
    NotAnAddress(String),
    /// More than [`MAX_SENDER_ADDRESSES`].
    TooMany,
}

/// `list` made fit to keep: each address checked as a mailbox's own address is
/// ([`mailbox_address`]), once whatever its letter case, never the account's own `main`; the names
/// on one line. An address that isn't one is refused, not dropped: the owner typed it.
pub fn clean_sender_addresses(main: &str, list: &[SenderAddress]) -> Result<Vec<SenderAddress>, SenderProblem> {
    let mut kept: Vec<SenderAddress> = Vec::new();
    for entry in list {
        let typed = entry.email.trim();
        let email =
            mailbox_address(typed).ok_or_else(|| SenderProblem::NotAnAddress(typed.chars().filter(|c| !c.is_control()).take(80).collect()))?;
        if email.eq_ignore_ascii_case(main.trim()) || kept.iter().any(|k| k.email.eq_ignore_ascii_case(&email)) {
            continue;
        }
        if kept.len() >= MAX_SENDER_ADDRESSES {
            return Err(SenderProblem::TooMany);
        }
        let display_name = clean_name(&entry.display_name).unwrap_or_default();
        // (One of the mailbox's signatures, found by the name it has, which one made earlier may
        // have as the names' cleaning wouldn't leave it now, #454: only what no name has goes.)
        let signature: String = entry.signature.trim().chars().filter(|c| !c.is_control()).take(crate::MAX_NAME).collect();
        let signature = signature.trim().to_string();
        kept.push(SenderAddress { email, display_name, signature, kind: entry.kind });
    }
    Ok(kept)
}

impl Account {
    /// Keep the sender addresses an IMAP or JMAP account read from its file to what can be kept: the
    /// entries that are addresses, once each, names and signature names on one line, at most
    /// [`MAX_SENDER_ADDRESSES`] (a file is anybody's to write). Another account's list is cut to that
    /// many and otherwise kept as it is, never used.
    pub fn clamp_sender_addresses(&mut self) {
        if !self.takes_sender_addresses() && !self.sender_addresses_from_server() {
            self.sender_addresses.truncate(MAX_SENDER_ADDRESSES);
            return;
        }
        let mut kept: Vec<SenderAddress> = Vec::new();
        for s in std::mem::take(&mut self.sender_addresses) {
            if kept.len() >= MAX_SENDER_ADDRESSES {
                break;
            }
            // (One at a time: an entry that isn't an address is dropped, not the whole list.)
            let one = clean_sender_addresses(&self.email, &[s]).unwrap_or_default().into_iter().next();
            if let Some(s) = one.filter(|s| !kept.iter().any(|k| k.email.eq_ignore_ascii_case(&s.email))) {
                kept.push(s);
            }
        }
        self.sender_addresses = kept;
    }

    /// Whether the account sends from other addresses of its own: one kept in step by IMAP that
    /// sends through SMTP.
    pub fn takes_sender_addresses(&self) -> bool {
        self.kind == AccountKind::Imap && !self.is_shared()
    }

    /// Whether the account's other sender addresses are the server's: a JMAP account sends as the
    /// identities its server lists (RFC 8621 §6, #2377), and they are not typed in here.
    pub fn sender_addresses_from_server(&self) -> bool {
        self.kind == AccountKind::Jmap && !self.is_shared()
    }

    /// Take the identities a JMAP server listed as the account's other sender addresses: those that
    /// are addresses, not its own nor one for a whole domain (`*@domain`), each once, at most
    /// [`MAX_SENDER_ADDRESSES`], each an alias: the server's identities count as the owner's own,
    /// as IMAP aliases do. Whether it changed.
    pub fn take_server_senders(&mut self, listed: &[SenderAddress]) -> bool {
        if !self.sender_addresses_from_server() {
            return false;
        }
        let main = self.email.trim().to_string();
        let mut kept: Vec<SenderAddress> = Vec::new();
        for entry in listed {
            if kept.len() >= MAX_SENDER_ADDRESSES {
                break;
            }
            let Some(email) = mailbox_address(&entry.email) else { continue };
            if email.starts_with("*@") || email.eq_ignore_ascii_case(&main) || kept.iter().any(|k| k.email.eq_ignore_ascii_case(&email)) {
                continue;
            }
            let signature =
                self.sender_addresses.iter().find(|s| s.email.eq_ignore_ascii_case(&email)).map(|s| s.signature.clone()).unwrap_or_default();
            let display_name = clean_name(&entry.display_name).unwrap_or_default();
            kept.push(SenderAddress { email, display_name, signature, kind: SenderKind::Alias });
        }
        if kept == self.sender_addresses {
            return false;
        }
        self.sender_addresses = kept;
        true
    }

    /// Its other sender addresses that are used: none for an account that doesn't take them, and
    /// of a list read from a file only those that are still addresses, at most
    /// [`MAX_SENDER_ADDRESSES`] (a file is anybody's to write); for a JMAP account, never one for a
    /// whole domain (`*@domain`), as [`Account::take_server_senders`] leaves out.
    pub fn sender_addresses(&self) -> impl Iterator<Item = &SenderAddress> {
        let main = self.email.trim();
        self.sender_addresses
            .iter()
            .filter(move |s| {
                (self.takes_sender_addresses() || self.sender_addresses_from_server())
                    && mailbox_address(&s.email).is_some_and(|email| !(self.sender_addresses_from_server() && email.starts_with("*@")))
                    && !s.email.eq_ignore_ascii_case(main)
            })
            .take(MAX_SENDER_ADDRESSES)
    }

    /// Its aliases ([`SenderKind::Alias`]) that are used: the sender addresses that are the
    /// owner's own.
    pub fn aliases(&self) -> impl Iterator<Item = &SenderAddress> {
        self.sender_addresses().filter(|s| s.kind.is_alias())
    }

    /// The addresses that are the owner's own: the account's own address (when it has one), then
    /// its aliases. Never a send-as address; a shared mailbox has its own address only.
    pub fn own_addresses(&self) -> impl Iterator<Item = &str> {
        let own = Some(self.email.trim()).filter(|own| !own.is_empty());
        // (One with spaces round it, as only a file may have it, isn't one.)
        own.into_iter().chain(self.aliases().filter(|s| s.email.trim() == s.email).map(|s| s.email.as_str()))
    }

    /// The other sender address `email` is (any letter case), if it is one that is used.
    pub fn sender_address(&self, email: &str) -> Option<&SenderAddress> {
        let email = email.trim();
        if email.is_empty() {
            return None;
        }
        self.sender_addresses().find(|s| s.email.eq_ignore_ascii_case(email))
    }

    /// Who a message from `email` is from: that sender address with its name (the account's
    /// name when it has none), or the account's own address for `""`, its own address, or one
    /// that isn't among its sender addresses.
    pub fn from_address(&self, email: &str) -> Address {
        match self.sender_address(email) {
            Some(s) => Address::new(if s.display_name.is_empty() { &self.display_name } else { &s.display_name }, s.email.clone()),
            None => self.address(),
        }
    }

    /// Whether `email` is one of the account's own addresses ([`Account::own_addresses`]: its
    /// own or an alias that is used), whatever its letter case. A send-as address is not.
    pub fn is_own(&self, email: &str) -> bool {
        let email = email.trim();
        !email.is_empty() && self.own_addresses().any(|own| own.eq_ignore_ascii_case(email))
    }

    /// The alias `email` is (any letter case), if it is one that is used.
    fn alias(&self, email: &str) -> Option<&SenderAddress> {
        self.sender_address(email).filter(|s| s.kind.is_alias())
    }

    /// Which of its aliases a reply to, or forward of, `m` is from (#797): the first of
    /// the account's own addresses found among the original's From (a message the owner sent from
    /// one), To and Cc; else the first of its aliases in the original's `X-Original-To`
    /// and `Delivered-To` headers (mail to an alias in Bcc). Only the topmost value of each header
    /// is read, top down and only above the first `Received` header (the owner's server writes
    /// them above its own; what is below came with the message and may be planted), and the
    /// search stops at the account's own address. The address as
    /// the account keeps it, or `""` for its own address, also when none is found. Only whole
    /// addresses match, in any letter case: `ada+news@` is not `ada@`.
    pub fn reply_from(&self, m: &Message) -> String {
        self.reply_from_of(m, false)
    }

    /// [`Account::reply_from`]; `to_oneself`: `m` is mail the owner wrote to his own mailbox and
    /// that arrived there (#2888), so its From is the sender and the address it came to is in To
    /// or Cc: those are looked at first, and the reply is from that address.
    pub fn reply_from_of(&self, m: &Message, to_oneself: bool) -> String {
        if self.sender_addresses().next().is_none() {
            return String::new();
        }
        let (first, rest) = (std::iter::once(&m.from), m.to.iter().chain(m.cc.iter()));
        let order: Vec<&Address> = if to_oneself { rest.chain(first).collect() } else { first.chain(rest).collect() };
        for a in order {
            if a.email.trim().eq_ignore_ascii_case(self.email.trim()) {
                return String::new();
            }
            if let Some(s) = self.alias(&a.email) {
                return s.email.clone();
            }
        }
        // Only the topmost value of each header counts, and only above the first `Received`: the
        // owner's server writes these headers above its own `Received` line, so whatever sits below
        // one came with the message and may be planted. (A server that writes none leaves nothing
        // to read.) The first of the account's own addresses ends the search.
        let mut seen = 0u8;
        // (All of the header lines, in order: these are in its header block, not among those it
        // keeps for reading by name.)
        for (name, value) in &m.all_headers() {
            let name = name.trim();
            if name.eq_ignore_ascii_case("received") {
                break;
            }
            let Some(at) = DELIVERED_TO.iter().position(|d| name.eq_ignore_ascii_case(d)) else { continue };
            let bit = 1u8 << at;
            if seen & bit != 0 {
                continue;
            }
            seen |= bit;
            let Some(a) = Address::parse(value) else { continue };
            if a.email.trim().eq_ignore_ascii_case(self.email.trim()) {
                return String::new();
            }
            if let Some(s) = self.alias(&a.email) {
                return s.email.clone();
            }
        }
        String::new()
    }
}
