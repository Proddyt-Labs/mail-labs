// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's organisation: what the External tag and the send warnings measure "outside"
//! against ([`crate::sender_warnings::Facts`]).
//!
//! It is the domains of every address the owner takes mail at, other than a public mail
//! provider's: each account's own address, an IMAP account's aliases ([`crate::senders`]; a
//! send-as address is somebody else's), a JMAP account's identities (the same list), and the addresses its server says the mailbox takes mail at
//! ([`Account::server_addresses`]: for an Exchange server account, the proxy addresses of its own
//! entry in the organisation's Offline Address Book); and with them the domains the owner adds
//! by hand ([`Mailbox::organisation_domains`]). The server's addresses are the owner's own as
//! well; the domains added by hand are only the organisation's.

use std::collections::HashSet;

use crate::sender_warnings::{normal_domain, sender_domain};
use crate::{Account, Mailbox, mailbox_address, provider};

/// Most addresses kept of what a server says a mailbox takes mail at.
pub const MAX_SERVER_ADDRESSES: usize = 100;
/// Most domains the owner adds to their organisation.
pub const MAX_ORGANISATION_DOMAINS: usize = 100;
/// The longest domain kept, in characters (RFC 1035's 253 octets).
const MAX_DOMAIN: usize = 253;

/// Why a list of organisation domains can't be kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DomainProblem {
    /// This isn't a domain (shown as typed, cut short).
    NotADomain(String),
    /// A public mail provider's, or a suffix anybody may have a name under: everybody there would
    /// be inside.
    MailProvider(String),
    /// More than [`MAX_ORGANISATION_DOMAINS`].
    TooMany,
}

/// `typed` as an organisation domain is kept: without an `@` before it or a full stop after it,
/// in lower case, each label letters, digits and hyphens, at least two labels.
pub(crate) fn organisation_domain(typed: &str) -> Result<String, DomainProblem> {
    let shown = || typed.trim().chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    let bare = typed.trim().trim_start_matches('@');
    let domain = normal_domain(bare).filter(|d| d.chars().count() <= MAX_DOMAIN).ok_or_else(|| DomainProblem::NotADomain(shown()))?;
    let labels_ok = domain.split('.').all(|label| {
        !label.starts_with('-') && !label.ends_with('-') && label.chars().count() <= 63 && label.chars().all(|c| c.is_alphanumeric() || c == '-')
    });
    if !labels_ok || !domain.contains('.') {
        return Err(DomainProblem::NotADomain(shown()));
    }
    if provider::is_mail_provider(&domain) || provider::is_public_suffix(&domain) {
        return Err(DomainProblem::MailProvider(domain));
    }
    Ok(domain)
}

/// `typed` made fit to keep as [`Mailbox::organisation_domains`]: each a domain, once, in the
/// order typed. One that isn't, or that would take in everybody, is refused, not dropped: the
/// owner typed it.
pub fn clean_organisation_domains(typed: &[String]) -> Result<Vec<String>, DomainProblem> {
    let mut kept: Vec<String> = Vec::new();
    for entry in typed {
        let domain = organisation_domain(entry)?;
        if kept.contains(&domain) {
            continue;
        }
        if kept.len() >= MAX_ORGANISATION_DOMAINS {
            return Err(DomainProblem::TooMany);
        }
        kept.push(domain);
    }
    Ok(kept)
}

/// What a server says the mailbox whose own address is `main` takes mail at, made fit to keep:
/// the addresses ([`mailbox_address`]) in lower case, once each, never `main`, at most
/// [`MAX_SERVER_ADDRESSES`]; the rest is dropped (a server's answer is anybody's to write).
pub fn clean_server_addresses<'a>(main: &str, said: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let main = main.trim().to_lowercase();
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for address in said {
        if kept.len() >= MAX_SERVER_ADDRESSES {
            break;
        }
        let Some(address) = mailbox_address(address).map(|a| a.to_lowercase()) else { continue };
        if address != main && seen.insert(address.clone()) {
            kept.push(address);
        }
    }
    kept
}

/// An Exchange server address as it is compared: trimmed, its scheme and host in lower case (they
/// are in any case), its path and query as written (a server may tell `/EWS/A` from `/EWS/a`).
fn ews_endpoint(url: &str) -> String {
    let url = url.trim();
    let start = url.find("://").map_or(0, |at| at.saturating_add(3));
    let end = url.get(start..).and_then(|rest| rest.find(['/', '?', '#'])).map_or(url.len(), |at| start.saturating_add(at));
    match (url.get(..end), url.get(end..)) {
        (Some(head), Some(tail)) => format!("{}{tail}", head.to_lowercase()),
        _ => url.to_string(),
    }
}

impl crate::Mailbox {
    /// Whether the owner takes mail at `address`: an account's own address or alias
    /// ([`crate::Mailbox::is_owners`]), or one its server says its mailbox takes mail at. Whose key
    /// an address has is the owner's to say for every one of them.
    pub fn takes_mail_at(&self, address: &str) -> bool {
        let address = address.trim();
        !address.is_empty() && self.accounts.iter().any(|a| a.takes_mail_at().any(|at| at.trim().eq_ignore_ascii_case(address)))
    }
}

impl Account {
    /// The addresses the owner takes mail at through it: its own and its aliases
    /// ([`Account::own_addresses`]; never a send-as address, #1313), and those its server says its
    /// mailbox takes mail at; as they are kept, each at most once only within its own list.
    pub fn takes_mail_at(&self) -> impl Iterator<Item = &str> {
        self.own_addresses().chain(self.server_addresses())
    }

    /// What its server last said its mailbox takes mail at, other than its own address; nothing
    /// while it hasn't said.
    pub fn server_addresses(&self) -> impl Iterator<Item = &str> {
        self.server_addresses.iter().flatten().map(String::as_str).take(MAX_SERVER_ADDRESSES)
    }

    /// Whether what its server said it takes mail at came from the address list's own entry of
    /// it (the fuller word): a look-up of its own address never replaces that, whatever made the
    /// address list fail since.
    pub fn server_addresses_from_list(&self) -> bool {
        self.server_addresses.is_some() && !self.server_addresses_looked_up
    }

    /// Whether `other` is the same mailbox as this account, as far as what its server said it
    /// takes mail at ([`Account::server_addresses`]) goes: the same kind, the same address, and
    /// for an Exchange server account the same server and the same name signing in. Under any
    /// other, what was said was said of another mailbox.
    pub fn same_mailbox(&self, other: &Account) -> bool {
        let server = |a: &Account| a.ews.as_ref().map(|e| ews_endpoint(&e.url));
        let login = |a: &Account| {
            let name = a.ews.as_ref().map(|e| e.username.trim()).filter(|n| !n.is_empty()).unwrap_or(a.email.trim());
            name.to_lowercase()
        };
        self.kind == other.kind
            && self.email.trim().eq_ignore_ascii_case(other.email.trim())
            && server(self) == server(other)
            && login(self) == login(other)
    }

    /// Whether `other` is the same mailbox on the same IMAP server as this account, as far as what
    /// that server said of its room ([`Account::quota`]) goes (#2089).
    pub fn same_imap_mailbox(&self, other: &Account) -> bool {
        // (No port is the default one, as connecting has it.)
        let port = |s: &crate::Server| match s.port {
            0 if s.security == crate::Security::Tls => 993,
            0 => 143,
            port => port,
        };
        let server = |a: &Account| a.incoming.as_ref().map(|s| (s.host.trim().to_lowercase(), port(s)));
        self.kind == other.kind && server(self) == server(other) && self.login() == other.login()
    }

    /// Keep what a file says its server said to what can be kept ([`clean_server_addresses`]).
    pub fn clamp_server_addresses(&mut self) {
        if let Some(list) = self.server_addresses.take() {
            self.server_addresses = Some(clean_server_addresses(&self.email, list.iter().map(String::as_str)));
        }
    }
}

impl Mailbox {
    /// Every domain that counts as the owner's organisation's, from the accounts' addresses and
    /// those the owner added: what [`crate::sender_warnings::Facts`] measures by.
    pub fn organisation(&self) -> std::collections::BTreeSet<String> {
        let facts = crate::sender_warnings::FactsBuilder::default()
            .accounts(&self.accounts)
            .organisation_domains(self.organisation_domains.iter().map(String::as_str))
            .build();
        facts.organisation().map(str::to_string).collect()
    }

    /// Whether `domain` ([`crate::sender_warnings::sender_domain`]) is one of the owner's
    /// organisation's, as [`crate::sender_warnings::Facts::is_inside`] has it: the domain of an
    /// address the owner takes mail at, a public mail provider's never, or one the owner added;
    /// or a name under one.
    pub(crate) fn is_of_organisation(&self, domain: &str) -> bool {
        let is_in = |ours: &str| domain == ours || domain.strip_suffix(ours).is_some_and(|head| head.ends_with('.'));
        let of_address = |address: &str| {
            sender_domain(address).is_some_and(|ours| is_in(&ours) && !provider::is_mail_provider(&ours) && !provider::is_public_suffix(&ours))
        };
        self.accounts.iter().flat_map(Account::takes_mail_at).any(of_address)
            || self.organisation_domains.iter().filter_map(|d| organisation_domain(d).ok()).any(|ours| is_in(&ours))
    }

    /// Keep the organisation domains a file names to what can be kept: those that are domains of
    /// an organisation, once each, at most [`MAX_ORGANISATION_DOMAINS`].
    pub(crate) fn clamp_organisation_domains(&mut self) {
        let mut kept: Vec<String> = Vec::new();
        for entry in std::mem::take(&mut self.organisation_domains) {
            if kept.len() >= MAX_ORGANISATION_DOMAINS {
                break;
            }
            if let Ok(domain) = organisation_domain(&entry)
                && !kept.contains(&domain)
            {
                kept.push(domain);
            }
        }
        self.organisation_domains = kept;
    }
}

#[cfg(test)]
#[path = "organisation_tests.rs"]
mod organisation_tests;
