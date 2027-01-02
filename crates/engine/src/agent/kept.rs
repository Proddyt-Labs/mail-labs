// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent would have an account's **server** keep among the people the owner knows
//!: mail in the account's Sent Items, and its contacts. The sender and send
//! warnings are quieter for those people. In this mailbox an agent's part in it is marked and
//! counts for nothing ([`Contact::by_agent`], [`Message::by_agent`]), but a mark isn't sent:
//! MailCraft on the owner's other devices brings the same mail and contacts down from the server
//! as the owner's own. So these are asked about, as sends are, and a contact or Sent Items on this
//! computer alone stays the agent's to change.
//!
//! [`asks`] finds them from a call's params, [`reached`] from what a command did (or an undo
//! would do), whatever the path. (Mail in an Outbox is asked about for itself, whoever's it is.)

use std::collections::HashSet;
use std::sync::Arc;

use mailcraft_model::contact_sync::{ContactChangeKind, ContactField};
use mailcraft_model::{AccountKind, Contact, FolderKind, Id, Mailbox, Message};
use serde_json::Value;

use super::{Access, Class, access, address, all, each_address, quoted, servers_named, taken};
use crate::cmd::{contacts_remote, people};
use crate::{Session, p};

/// The folders of `mb` that are Sent Items of an account a server keeps: any account's but this
/// computer's own.
fn sent_on_servers(mb: &Mailbox) -> HashSet<Id> {
    let served: HashSet<Id> = mb.each_account().filter(|a| a.kind != AccountKind::Local).map(|a| a.id).collect();
    mb.folders.iter().filter(|f| f.kind == FolderKind::Sent && served.contains(&f.account)).map(|f| f.id).collect()
}

/// Whom `m` is addressed to: each address once, in lower case.
fn addressed(m: &Message) -> Vec<String> {
    let mut to: Vec<String> = Vec::new();
    for a in m.to.iter().chain(&m.cc).chain(&m.bcc) {
        let address = a.email.trim().to_lowercase();
        if !address.is_empty() && !to.contains(&address) {
            to.push(address);
        }
    }
    to
}

/// The messages a `mail.move` or `mail.copy` puts into the Sent Items of an account a server
/// keeps, each with whom it is addressed to; none for any other call. The window doesn't describe
/// a move again on the yes (#503), so the binding holds each message to this ([`super::bind`]).
pub(super) fn into_sent(s: &Session, id: &str, params: &Value) -> Vec<(Id, Vec<String>)> {
    let mb = &s.mailbox;
    let Some(folder) = matches!(id, "mail.move" | "mail.copy").then(|| p::id(params, "folder")).flatten() else { return Vec::new() };
    if !sent_on_servers(mb).contains(&folder) {
        return Vec::new();
    }
    // (One that is there already isn't moved; a copy of it is one more.)
    let goes = |m: &&Message| id == "mail.copy" || m.folder != folder;
    taken(params).into_iter().filter_map(|m| mb.message(m)).filter(goes).map(|m| (m.id, addressed(m))).collect()
}

/// A change to a contact that its account's server would be told of.
struct ContactAsked {
    account: Id,
    /// As it is before; `None` for a new one.
    was: Option<Contact>,
    becomes: Contact,
}

/// The change `id` makes to a contact a server keeps, or the contact it makes there, read as the
/// command reads its params; `None` for a contact on this computer, for what only this computer
/// keeps (a favourite), and for what the command refuses.
fn contact_asked(s: &Session, id: &str, params: &Value) -> Option<ContactAsked> {
    let mb = &s.mailbox;
    let (account, was, becomes) = match id {
        "people.new" => {
            let (contact, account) = people::made(s, params)?;
            (account, None, contact)
        }
        "people.edit" => {
            let (was, becomes) = people::edited(s, params)?;
            (contacts_remote::home(mb, was.folder)?.account, Some(was), becomes)
        }
        "people.categorize" => {
            let (contact, name, _, on) = people::categorizing(s, params).ok()?;
            let was = mb.contact(contact)?.clone();
            let mut becomes = was.clone();
            becomes.categories.retain(|x| !mailcraft_model::sync::same_category(x, &name));
            if on {
                becomes.categories.push(name);
            }
            (contacts_remote::home(mb, was.folder)?.account, Some(was), becomes)
        }
        _ => return None,
    };
    let changes = was.as_ref().is_none_or(|was| !ContactField::changed(was, &becomes).is_empty());
    changes.then_some(ContactAsked { account, was, becomes })
}

/// Whether the call puts mail into a server's Sent Items or changes what a server keeps of the
/// contacts. (An undo or a redo is worked out by [`Session::undo_reaches_servers`].)
pub(super) fn asks(s: &Session, id: &str, params: &Value) -> bool {
    !into_sent(s, id, params).is_empty() || contact_asked(s, id, params).is_some()
}

/// The contacts an agent made or changed ([`Contact::by_agent`]) that Move to Folder puts on a
/// server, by name with the addresses the owner never gave them, and the account; `None` when there
/// are none. It is asked about as a deletion, which says nothing of this, so it needs Send as well
/// ([`super::also`]). (Merge Contacts refuses a contact a server keeps.)
fn carried(s: &Session, id: &str, params: &Value) -> Option<(Id, Vec<String>)> {
    let mb = &s.mailbox;
    let into = (id == "people.moveToFolder").then(|| p::u64(params, "folder")).flatten()?;
    let account = contacts_remote::home(mb, into)?.account;
    let ids: Vec<Id> = match params.get("ids").and_then(Value::as_array) {
        Some(ids) => ids.iter().filter_map(p::whole).collect(),
        None => s.sel.contact.into_iter().collect(),
    };
    let mut who = Vec::new();
    for c in ids.into_iter().filter_map(|c| mb.contact(c)).filter(|c| c.by_agent && c.folder != into) {
        let owners = c.known_addresses();
        let agents: Vec<String> = emails(c).into_iter().filter(|e| !owners.iter().any(|(o, _)| o.eq_ignore_ascii_case(e.trim()))).collect();
        who.push(if agents.is_empty() { quoted(&c.name()) } else { format!("{} ({})", quoted(&c.name()), all(&each_address(&agents))) });
    }
    (!who.is_empty()).then_some((account, who))
}

/// Whether a move of contacts puts what an agent made or changed on a server
/// ([`carried`]).
pub(super) fn carries(s: &Session, id: &str, params: &Value) -> bool {
    carried(s, id, params).is_some()
}

/// What the question about such a move adds; empty for any other call.
pub(super) fn carried_said(s: &Session, id: &str, params: &Value) -> String {
    let Some((account, who)) = carried(s, id, params) else { return String::new() };
    format!(
        "; an agent made or changed {}: on the server of {}, MailCraft on the owner's other devices would take that for the owner's own, and go by it when it warns about senders",
        all(&who),
        servers_named(s, &[account])
    )
}

/// What the owner is told a move into a server's Sent Items comes to, after what is moved where;
/// empty for any other call, and for mail addressed to nobody.
pub(super) fn sent_said(s: &Session, id: &str, params: &Value) -> String {
    let mut to: Vec<String> = Vec::new();
    for address in into_sent(s, id, params).into_iter().flat_map(|(_, to)| to) {
        if !to.contains(&address) {
            to.push(address);
        }
    }
    if to.is_empty() {
        return String::new();
    }
    format!(
        "; MailCraft on the owner's other devices would then take {} for people the owner wrote to, and warn less about mail from them",
        all(&each_address(&to))
    )
}

fn emails(c: &Contact) -> Vec<String> {
    c.emails.iter().map(|e| e.value.clone()).filter(|e| !e.trim().is_empty()).collect()
}

/// A field as a question names it, when its new value isn't said.
fn field_said(field: ContactField) -> &'static str {
    match field {
        ContactField::DisplayName | ContactField::First | ContactField::Middle | ContactField::Last => "name",
        ContactField::Nickname => "nickname",
        ContactField::Company => "company",
        ContactField::Title => "job title",
        ContactField::Department => "department",
        ContactField::Emails => "e-mail addresses",
        ContactField::Phones => "phone numbers",
        ContactField::Addresses => "postal addresses",
        ContactField::Websites => "websites",
        ContactField::Birthday => "birthday",
        ContactField::Notes => "notes",
        ContactField::Categories => "categories",
    }
}

/// The question about a call that changes a contact a server keeps, or makes one there: what
/// changes, where, and why it is asked. `None` for any other call.
pub(super) fn contact_said(s: &Session, id: &str, params: &Value) -> Option<String> {
    let ContactAsked { account, was, becomes } = contact_asked(s, id, params)?;
    let server = s.mailbox.account(account).map_or_else(|| "an account".to_string(), |a| address(&a.email));
    let there = format!("on the server of {server}, and so on the owner's other devices");
    let Some(was) = was else {
        let to = emails(&becomes);
        let (to, known) = if to.is_empty() {
            (String::new(), String::new())
        } else {
            (
                format!(" ({})", all(&each_address(&to))),
                "; MailCraft there would take it for a contact the owner made, and warn less about mail from it".to_string(),
            )
        };
        return Some(format!("add the contact {}{to} {there}{known}", quoted(&becomes.name())));
    };
    if id == "people.categorize" {
        let name = p::str(params, "category").unwrap_or_default();
        let on = becomes.categories.len() > was.categories.len();
        let does = if on { format!("put the category {} on", quoted(name)) } else { format!("take the category {} off", quoted(name)) };
        return Some(format!("{does} the contact {} {there}", quoted(&was.name())));
    }
    let fields = ContactField::changed(&was, &becomes);
    let mut said: Vec<String> = Vec::new();
    let renamed = was.name() != becomes.name();
    if renamed {
        said.push(format!("its name to {}", quoted(&becomes.name())));
    }
    let readdressed = fields.contains(&ContactField::Emails);
    if readdressed {
        let (had, has) = (emails(&was), emails(&becomes));
        let from = if had.is_empty() { "none".to_string() } else { all(&each_address(&had)) };
        said.push(if has.is_empty() {
            format!("its e-mail addresses ({from}) taken off")
        } else {
            format!("its e-mail addresses from {from} to {}", all(&each_address(&has)))
        });
    }
    for field in fields {
        let name = field_said(field);
        let line = format!("its {name}");
        if field != ContactField::Emails && !(name == "name" && renamed) && !said.contains(&line) {
            said.push(line);
        }
    }
    let known = if renamed || readdressed {
        "; MailCraft there would take the change for the owner's own, and go by it when it warns about senders"
    } else {
        ""
    };
    Some(format!("change the contact {} {there}: {}{known}", quoted(&was.name()), said.join(", ")))
}

/// What a command did, or an undo would do, that an account's server keeps among the people the
/// owner knows.
#[derive(Debug, Default)]
pub(crate) struct Reached {
    /// The accounts whose servers are told.
    servers: Vec<Id>,
    /// Whom the mail newly in their Sent Items is addressed to, each address once.
    to: Vec<String>,
    /// Messages newly there, also those addressed to nobody.
    mail: usize,
    /// The contacts made or changed there, by name, with their addresses.
    contacts: Vec<String>,
    /// One of them is an agent's making ([`Contact::by_agent`]).
    agents: bool,
}

impl Reached {
    pub(crate) fn is_empty(&self) -> bool {
        self.mail == 0 && self.contacts.is_empty()
    }

    fn server(&mut self, account: Id) {
        if !self.servers.contains(&account) {
            self.servers.push(account);
        }
    }

    /// What an undo or a redo does of this, as its question says it.
    pub(super) fn said(&self, s: &Session) -> Vec<String> {
        let servers = servers_named(s, &self.servers);
        let mut out = Vec::new();
        if self.mail > 0 {
            let who = if self.to.is_empty() {
                String::new()
            } else {
                format!(
                    ", and so on the owner's other devices, where MailCraft would then take {} for people the owner wrote to, and warn less about mail from them",
                    all(&each_address(&self.to))
                )
            };
            out.push(format!("puts mail into Sent Items on the server of {servers}{who}"));
        }
        if !self.contacts.is_empty() {
            out.push(format!(
                "changes contacts on the server of {servers}, and so on the owner's other devices, where MailCraft would take them for the owner's own, and go by them when it warns about senders: {}",
                all(&self.contacts)
            ));
        }
        out
    }
}

/// What of `after` is newly kept on a server among the people the owner knows, since `before`:
/// mail in its Sent Items that wasn't there (or went to others), and contacts made, moved or
/// changed there. (Contacts and mail that are gone are asked about as deletions.)
pub(crate) fn reached(before: &Mailbox, after: &Mailbox) -> Reached {
    let mut out = Reached::default();
    for id in crate::sender_warnings::newly_in(before, after, &sent_on_servers(after), &sent_on_servers(before)) {
        let Some(m) = after.message(id) else { continue };
        out.mail = out.mail.saturating_add(1);
        out.server(m.account);
        for address in addressed(m) {
            if !out.to.contains(&address) {
                out.to.push(address);
            }
        }
    }
    let note = |mb: &Mailbox, id: Id| mb.contact_changes.iter().find(|n| n.contact == id && n.kind != ContactChangeKind::Delete).cloned();
    for (id, c) in &after.contacts {
        let old = before.contacts.get(id);
        if old.is_some_and(|old| Arc::ptr_eq(old, c)) {
            continue;
        }
        let Some(home) = contacts_remote::home(after, c.folder) else { continue };
        let new = old.is_none_or(|old| old.folder != c.folder);
        let fields = old.map(|old| ContactField::changed(old, c)).unwrap_or_default();
        // (A category renamed on the list renames it here on every contact, and tells no server:
        // categories alone count when there is something new to tell.)
        let categories_alone = fields.iter().all(|f| *f == ContactField::Categories);
        if new || (!fields.is_empty() && (!categories_alone || note(before, *id) != note(after, *id))) {
            out.server(home.account);
            out.agents |= c.by_agent;
            let to = emails(c);
            let to = if to.is_empty() { String::new() } else { format!(" ({})", all(&each_address(&to))) };
            out.contacts.push(format!("{}{to}", quoted(&c.name())));
        }
    }
    out
}

/// Whether an agent's command `id` reached a server ([`reached`]) without the owner's yes,
/// whatever path it took there: [`Session::run`](crate::Session::run) then undoes it. A command
/// that waits for the owner whatever it is told to do (Run Rules Now, File › Open) is covered by the yes to it; a yes to deleting alone doesn't cover contacts an agent made
/// or changed ([`carries`]).
pub(crate) fn overstep(id: &str, before: &Mailbox, after: &Mailbox, allow: &[Class]) -> Option<Class> {
    if allow.contains(&Class::Send) {
        return None;
    }
    let reached = reached(before, after);
    let covered = match access(id) {
        Some(Access::Owner(Class::Delete) | Access::Asked(Class::Delete)) => allow.contains(&Class::Delete) && !reached.agents,
        Some(Access::Owner(c) | Access::Asked(c)) => allow.contains(&c),
        _ => false,
    };
    (!covered && !reached.is_empty()).then_some(Class::Send)
}
