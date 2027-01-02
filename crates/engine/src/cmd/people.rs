// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! People: contacts.

use std::collections::HashMap;

use mailcraft_model::{AccountChoice, Address, Contact, Id, Labeled, Mailbox, PostalAddress};
use mailcraft_time::Date;
use serde_json::{Value, json};

use super::contacts_remote;
use super::tasks::kept_at;
use super::{bad, done, fail, needs_message};
use crate::session::parse_enum;
use crate::{CmdError, CmdResult, CommandSpec, Module, PeopleSort, Session, p};

#[cfg(test)]
mod account_tests;
#[cfg(test)]
mod address_book_tests;
#[cfg(test)]
mod folder_choice_tests;
#[cfg(test)]
mod folder_tests;
#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod share_tests;
#[cfg(test)]
mod sort_tests;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("people.new", "New Contact", "Home › New", new).key("Mod+Shift+C").params(CONTACT),
        CommandSpec::new("people.edit", "Edit Contact", "Contact", edit)
            .params(r#"{"id"?: number, …the fields of people.new}"#)
            .selection(needs_changeable_contact),
        CommandSpec::new("people.delete", "Delete", "Home › Delete", delete).params(ONE).selection(needs_changeable_contact),
        CommandSpec::new("people.select", "Select Contact", "People", select).pure().params(r#"{"id": number | null} (null selects nothing; anything else that isn't an id is refused)"#),
        CommandSpec::new("people.get", "Get Contact", "People", get).pure().params(GET),
        CommandSpec::new("people.list", "List Contacts", "People", list)
            .pure()
            .params(r#"{"query"?: string, "account"?: "all" | "here" | number, "folder"?: number (a contacts folder people.folders lists, of that account)} (default: what the list shows, the folder it shows alone; naming an account lists all of its folders unless a folder is given; 0 is "here") — {"account", "folder": the folder listed alone, or null, "contacts": [{…, "folder": its contacts folder, 0 on this computer, "hasPicture": whether the contact has a picture}]}"#),
        CommandSpec::new("people.folders", "List Contacts Folders", "People", list_folders)
            .reads()
            .params(r#"{"account"?: "all" | "here" | number} (default: what the list shows; an account whose contacts aren't read from its server is refused, as by people.list) — the contacts folders kept there, as the accounts' servers list them, in the folder pane's order of the accounts: {"account", "folders": [{"id", "name", "account", "accountName": (the account's name, or its address while it has none), "owner": "own" | "mailbox" | "person", "address"?: (a shared one's address, only there), "writable": bool (false: it may be shown, never changed here), "shown": bool (view.peopleFolder shows this one alone)}]}; contacts kept on this computer belong to no folder and are not listed"#),
        CommandSpec::new("people.search", "Search People", "Home › Find", search).pure().params(r#"{"query": string}"#),
        CommandSpec::new("people.favorite", "Add to Favorites", "Home › Actions", favorite)
            .params(r#"{"value"?: bool (default: toggle), "id"?: number}"#)
            .selection(needs_contact),
        CommandSpec::new("people.categorize", "Categorize", "Home › Tags", categorize)
            .params(r#"{"category": string, "value"?: bool, "id"?: number}"#)
            .selection(needs_changeable_contact),
        CommandSpec::new("people.arrange", "Arrange Contacts By", "View › Arrangement", arrange).pure().params(r#"{"by": "name"|"firstName"|"categories"}"#),
        CommandSpec::new("people.email", "Email", "Home › Communicate", email)
            .pure()
            .params(r#"{"id"?: number, "discard"?: true} (default: the selected contact; a message being written stays open beside it, #286; `discard` changes nothing)"#)
            .selection(needs_contact),
        CommandSpec::new("people.meeting", "Meeting", "Home › Communicate", meeting)
            .params(r#"{"id"?: number (the contact; default: the selected one), …the fields of calendar.newMeeting} — a new meeting with the contact invited, beside anyone "attendees" names: calendar.newMeeting, with its rules ("send": true invites them by mail from an account's calendar)"#)
            .selection(needs_contact),
        CommandSpec::new("people.forward", "Forward Contact", "Home › Share", forward)
            .pure()
            .params(r#"{"id"?: number (default: the selected contact), "discard"?: true} — starts a new message with the contact attached as a vCard (.vcf), for the owner to address and send; nothing is sent (a message being written stays open beside it, #286; `discard` changes nothing)"#)
            .selection(needs_contact),
        CommandSpec::new("people.addressBook", "Address Book", "Home › Find", address_book)
            .reads()
            .params(r#"{"account"?: number} (an Exchange server account; default: the first down the folder pane) — People shows that account's organisation's address list in place of the contacts, searched for what is typed in its search box: the window looks it up on the account's server, and who is found is shown there and kept nowhere (a script or an agent is shown nothing of it and has nothing looked up). view.peopleAccount goes back to the contacts"#)
            .when(needs_address_list),
        CommandSpec::new("people.fromMessage", "Add to Contacts", "Home › Actions", from_message)
            .params(r#"{"id"?: number} (a message; default: the selected one) — a new contact is kept on this computer; the list moves to show the contact"#)
            .selection(needs_message),
    ]
}

const ONE: &str = r#"{"id"?: number} (default: the selected contact). An `id` that names nothing (null, text, 0, a fraction) is refused"#;
const GET: &str = r#"{"id"?: number} (default: the selected contact). An `id` that names nothing (null, text, 0, a fraction) is refused. Its "picture" is {"type": "image/png" | "image/jpeg" | "image/gif", "bytes": number} or null: never the picture itself"#;
const CONTACT: &str = r#"{"first"?: string, "last"?: string, "displayName"?: string, "company"?: string, "title"?: string, "department"?: string, "nickname"?: string, "email"?: string (primary) | "emails"?: [{"label", "value"}], "phone"?: string | "phones"?: [{"label", "value"}], "address"?: {"label", "street", "city", "region", "postalCode", "country", "key"?: string (which of the contact's addresses it is, as people.get gives it: kept, however its text changes, its server's entry is edited, with what MailCraft doesn't show of it, while that entry still says what it said when read; a key the contact hasn't, one two addresses give, or one given to what reads as another of its addresses, is kept by none; an address that says what its key's does is that one, unchanged; without one, an address its server has word for word, the only one of its kind, keeps that entry, any other is a new one)} (the first; the others stay) | "addresses"?: [{the same}] (all of them afterwards, in order), "website"?: string, "birthday"?: "YYYY-MM-DD" | null, "notes"?: string, "categories"?: [string], "favorite"?: bool, "keys"?: [{"keep": number (the card's key at that place, as people.get lists them)} | {"data": base64 (a Public key from a file: an X.509 certificate for mail or an OpenPGP Public key; a private key is refused)}] (the card's keys afterwards, in order; what isn't kept goes), "keepAddressList"?: bool (people.new only: true keeps an address list People shows in view, as Add to Contacts on its card does; by default People shows the contacts), "folder"?: number (people.new only: the contacts folder it goes in, 0 for On this computer; default: the folder the list shows alone (view.peopleFolder); else with one account that keeps contacts, its main folder; with more, the account the list shows, else the folder last used, else that of the first of them down the folder pane that has one to write to)} — in a folder an account's server keeps, it goes to the server too (people.get says "notSent" until it has, and "localOnly": {"emails", "phones", "addresses", "websites": [index]} for the entries its server has no place for, which stay on this computer; nothing is ever refused for that); the list moves to show it"#;

fn needs_contact(s: &Session) -> Option<&'static str> {
    if s.sel.contact.is_none() { Some("select a contact first") } else { None }
}

/// [`needs_contact`], for a command that changes the contact: off for one of a contacts folder
/// the account may only read (#1917).
fn needs_changeable_contact(s: &Session) -> Option<&'static str> {
    let read_only = s.sel.contact.and_then(|id| s.mailbox.contact(id)).is_some_and(|c| contacts_remote::read_only(&s.mailbox, c));
    if read_only { Some("this contacts folder can only be read") } else { needs_contact(s) }
}

/// Whether the account's contacts are read from its server, as its row says
/// ([`mailcraft_model::AccountRow::can_sync_contacts`]). An online archive is refused: its
/// owner's directory is the one read.
pub fn keeps_contacts(mailbox: &Mailbox, account: Id) -> bool {
    mailbox.account_row(account).is_some_and(|a| !a.account().is_archive() && a.can_sync_contacts())
}

/// The Exchange server accounts whose organisation's address list can be searched (#1262), down
/// the folder pane: an online archive too, after its account, as the pane shows it.
pub fn address_lists(mailbox: &Mailbox) -> Vec<Id> {
    mailbox.pane_order().into_iter().map(|a| a.id).filter(|id| super::ews_mail::has_address_list(mailbox, *id)).collect()
}

/// The account whose address list People shows in place of the contacts, while it has one.
pub fn shown_book(s: &Session) -> Option<Id> {
    s.view.people_book.filter(|account| super::ews_mail::has_address_list(&s.mailbox, *account))
}

fn needs_address_list(s: &Session) -> Option<&'static str> {
    if address_lists(&s.mailbox).is_empty() {
        Some("add an Exchange server account first: its organisation's address list is searched")
    } else {
        None
    }
}

fn address_book(s: &mut Session, v: &Value) -> CmdResult {
    let lists = address_lists(&s.mailbox);
    let account = match v.get("account").filter(|a| !a.is_null()) {
        Some(_) => p::id(v, "account").filter(|a| lists.contains(a)).ok_or_else(|| bad("`account` is an Exchange server account's id"))?,
        None => *lists.first().ok_or_else(|| fail("add an Exchange server account first: its organisation's address list is searched"))?,
    };
    s.view.module = Module::People;
    s.view.people_book = Some(account);
    Ok(json!({"account": account}))
}

/// The accounts whose contacts are read from their servers, down the folder pane.
pub fn contact_accounts(mailbox: &Mailbox) -> Vec<Id> {
    mailbox.account_rows().into_iter().filter(|a| a.can_sync_contacts()).map(|a| a.id).collect()
}

/// Whether any account's contacts are read from its server: [`contact_accounts`] isn't empty, as
/// it leaves out an online archive. Asked without putting the accounts in the folder pane's order,
/// as it is asked often: of every contact the list counts while On this computer is chosen
/// ([`shows`]), and by the window each time it draws People. A row ([`Mailbox::account_row`]) goes
/// over the accounts again, so one is made only for an account
/// [`mailcraft_model::AccountRow::can_sync_contacts`] may say yes of: one
/// [`mailcraft_model::Account::keeps_contacts`] says yes of, or one whose JMAP server or contacts
/// server (CardDAV) has listed an address book ([`Mailbox::has_address_book`]).
pub fn has_contact_accounts(mailbox: &Mailbox) -> bool {
    let may_keep = |a: &mailcraft_model::Account| a.keeps_contacts() || mailbox.has_address_book(a);
    mailbox.accounts.iter().filter(|a| !a.is_archive() && may_keep(a)).any(|a| keeps_contacts(mailbox, a.id))
}

/// Whose contacts the list shows: what the owner chose, while it means something. With no account
/// that keeps contacts there is nothing to choose, and an account that no longer does is All
/// accounts.
pub fn shown_account(s: &Session) -> AccountChoice {
    match s.view.people_account {
        AccountChoice::Account(account) if keeps_contacts(&s.mailbox, account) => s.view.people_account,
        AccountChoice::Here if has_contact_accounts(&s.mailbox) => AccountChoice::Here,
        _ => AccountChoice::All,
    }
}

/// The contacts folder the list shows alone (`view.peopleFolder`), while it is one of the shown
/// account's that a server keeps.
pub fn shown_folder(s: &Session) -> Option<Id> {
    let AccountChoice::Account(account) = shown_account(s) else { return None };
    s.view.people_folder.filter(|f| contacts_remote::home(&s.mailbox, *f).is_some_and(|f| f.account == account))
}

/// Whether the People list shows contact `c`: of the account in view, and of its folder when
/// one is chosen.
pub fn shows(s: &Session, c: &Contact) -> bool {
    shown_account(s).shows(&c.origin) && shown_folder(s).is_none_or(|f| c.folder == f)
}

/// A contact just made or picked is in view: People shows the contacts (it leaves the address
/// list), and where the list doesn't show it, the list moves to it, and a search that would leave
/// it out is cleared, so its row is there beside its card.
pub(crate) fn reveal(s: &mut Session, id: Id) {
    s.view.people_book = None;
    reveal_beside_list(s, id);
}

/// As [`reveal`], but an address list in view stays: a contact made from it (`people.new` with
/// `keepAddressList`), whose card there then says they are in the contacts, with Open Contact.
fn reveal_beside_list(s: &mut Session, id: Id) {
    let Some(c) = s.mailbox.contact(id) else { return };
    let (choice, hidden, unmatched) = (AccountChoice::of(&c.origin), !shows(s, c), !c.matches(&s.view.people_search));
    if hidden {
        (s.view.people_account, s.view.people_folder) = (choice, None);
    }
    if unmatched {
        s.view.people_search.clear();
    }
}

/// "On this computer" means something only beside an account that keeps contacts: once the last
/// of them goes, the list is back on All accounts, so one added later doesn't open People on it.
pub(crate) fn forget_here(s: &mut Session) {
    if s.view.people_account == AccountChoice::Here && !has_contact_accounts(&s.mailbox) {
        s.view.people_account = AccountChoice::All;
    }
}

fn target(s: &Session, v: &Value) -> Result<Id, CmdError> {
    let id = p::id_strict(v, "id")?.or(s.sel.contact).ok_or_else(|| fail("select a contact first"))?;
    s.mailbox.contact(id).map(|c| c.id).ok_or_else(|| failed!("no contact with id {id}", id))
}

/// [`target`] for a command that changes or deletes the contact: refused for one in a contacts
/// folder the account may only read. (What goes to a server is noted by the command,
/// [`contacts_remote::note_contact`].)
fn own_target(s: &Session, v: &Value) -> Result<Id, CmdError> {
    let id = target(s, v)?;
    if let Some(c) = s.mailbox.contact(id) {
        contacts_remote::changeable(&s.mailbox, c)?;
    }
    Ok(id)
}

fn line(v: &Value, k: &str) -> Option<String> {
    p::str(v, k).map(|t| t.replace(['\r', '\n'], " ").trim().chars().take(300).collect())
}

fn labeled(v: &Value, k: &str) -> Option<Vec<Labeled>> {
    let list = v.get(k)?.as_array()?;
    Some(
        list.iter()
            .take(100)
            .filter_map(|x| {
                let value = line(x, "value").or_else(|| x.as_str().map(|s| s.trim().to_string()))?;
                (!value.is_empty()).then(|| Labeled { label: line(x, "label").unwrap_or_default(), value })
            })
            .collect(),
    )
}

/// The postal address `a` says. A field sent back as one of the contact's addresses (`had`) has it
/// stays as it was, also where it is longer than one typed here may be. Its `key` (which of its
/// server's addresses it is, as people.get lists it) is kept only where one of `had` has it: a
/// command can say an address is one the contact has, never make one up.
fn postal(a: &Value, had: &[PostalAddress]) -> PostalAddress {
    let field = |key: &str, of: fn(&PostalAddress) -> &String, typed: String| match p::str(a, key) {
        Some(sent) if had.iter().any(|old| of(old) == sent) => sent.to_string(),
        _ => typed,
    };
    let typed = |key: &str| line(a, key).unwrap_or_default();
    // (What its entry said comes with the key from the contact, never from the command.)
    let from = p::str(a, "key").filter(|k| !k.is_empty()).and_then(|k| had.iter().find(|o| o.key == k));
    PostalAddress {
        label: field("label", |o| &o.label, line(a, "label").unwrap_or_else(|| "work".into())),
        street: field("street", |o| &o.street, p::str(a, "street").unwrap_or("").trim().chars().take(500).collect()),
        city: field("city", |o| &o.city, typed("city")),
        region: field("region", |o| &o.region, typed("region")),
        postal_code: field("postalCode", |o| &o.postal_code, typed("postalCode")),
        country: field("country", |o| &o.country, typed("country")),
        key: from.map(|o| o.key.clone()).unwrap_or_default(),
        read_as: from.map(|o| o.read_as.clone()).unwrap_or_default(),
    }
}

/// How many of its parts (label, street, …) `a` has as `b` has them.
fn alike(a: &PostalAddress, b: &PostalAddress) -> usize {
    let parts = |a: &PostalAddress| [&a.label, &a.street, &a.city, &a.region, &a.postal_code, &a.country].map(String::clone);
    parts(a).iter().zip(parts(b)).filter(|(a, b)| !a.is_empty() && *a == b).count()
}

/// Takes the key from each address of `list` that isn't plainly the one its key names, among those
/// the contact `had`; it is matched by its text then, so the named entry's hidden parts don't follow
/// it to the wrong address.
///
/// - Borrowed (keys paired by position): it says another of the contact's addresses.
/// - Borrowed and edited in the same command (#3105), as another row with a borrowed key tells: that
///   one says what this key's address said; or both are on another street than their key's, and
///   each more like the other's. One row alone tells nothing: an address moved to another's town is
///   still that address, also where one with no key is added at its old place.
///   (Two addresses each edited, under their own keys, into more of the other than of themselves
///   can't be told from a swap: both lose their keys, and with them what their entries hide, rather
///   than it going to the wrong address.)
/// - A key more than one of the rest claims says which of them is which no longer: none keeps it.
fn one_key_each(list: &mut [PostalAddress], had: &[PostalAddress]) {
    let named = |a: &PostalAddress| had.iter().find(|o| !a.key.is_empty() && o.key == a.key);
    let borrowed = |a: &PostalAddress| {
        let Some(own) = named(a).filter(|own| own.text() != a.text()) else { return false };
        let swapped = |b: &PostalAddress| {
            named(b).filter(|other| other.key != own.key).is_some_and(|other| {
                let edited = a.street != own.street && b.street != other.street;
                (b.text() == own.text() && other.text() != own.text())
                    || (edited && alike(a, other) > alike(a, own) && alike(b, own) > alike(b, other))
            })
        };
        had.iter().any(|o| o.key != own.key && o.text() == a.text()) || list.iter().any(swapped)
    };
    let lost: Vec<bool> = list.iter().map(borrowed).collect();
    for (a, _) in list.iter_mut().zip(lost).filter(|(_, lost)| *lost) {
        (a.key, a.read_as) = (String::new(), String::new());
    }
    let mut claims: HashMap<String, usize> = HashMap::new();
    for a in list.iter().filter(|a| !a.key.is_empty()) {
        *claims.entry(a.key.clone()).or_default() += 1;
    }
    for a in list.iter_mut().filter(|a| claims.get(&a.key).is_some_and(|n| *n > 1)) {
        (a.key, a.read_as) = (String::new(), String::new());
    }
}

fn apply(c: &mut Contact, v: &Value) -> Result<(), CmdError> {
    for (key, field) in [
        ("first", &mut c.first),
        ("middle", &mut c.middle),
        ("last", &mut c.last),
        ("displayName", &mut c.display_name),
        ("company", &mut c.company),
        ("title", &mut c.title),
        ("department", &mut c.department),
        ("nickname", &mut c.nickname),
    ] {
        if let Some(t) = line(v, key) {
            *field = t;
        }
    }
    if let Some(n) = p::str(v, "notes") {
        c.notes = n.to_string();
    }
    if let Some(list) = labeled(v, "emails") {
        c.emails = list;
    }
    // `email` and `phone` set the first entry and leave the others.
    if let Some(e) = line(v, "email") {
        match (c.emails.first_mut(), e.is_empty()) {
            (Some(first), false) => first.value = e,
            (Some(_), true) => {
                c.emails.remove(0);
            }
            (None, false) => c.emails.push(Labeled::new("work", e)),
            (None, true) => {}
        }
    }
    if let Some(list) = labeled(v, "phones") {
        c.phones = list;
    }
    if let Some(ph) = line(v, "phone") {
        match (c.phones.first_mut(), ph.is_empty()) {
            (Some(first), false) => first.value = ph,
            (Some(_), true) => {
                c.phones.remove(0);
            }
            (None, false) => c.phones.push(Labeled::new("mobile", ph)),
            (None, true) => {}
        }
    }
    let had = c.addresses.clone();
    if let Some(list) = v.get("addresses").and_then(Value::as_array) {
        // (A contact that has more than a hundred, from its server, keeps them.)
        let most = c.addresses.len().max(100);
        c.addresses = list.iter().take(most).filter(|a| a.is_object()).map(|a| postal(a, &c.addresses)).filter(|a| !a.is_empty()).collect();
    }
    // `address` sets the first one and leaves the others.
    if let Some(a) = v.get("address").filter(|a| a.is_object()) {
        let addr = postal(a, &c.addresses);
        c.addresses = if addr.is_empty() {
            c.addresses.iter().skip(1).cloned().collect()
        } else {
            std::iter::once(addr).chain(c.addresses.iter().skip(1).cloned()).collect()
        };
    }
    one_key_each(&mut c.addresses, &had);
    if let Some(w) = line(v, "website") {
        c.websites = if w.is_empty() {
            c.websites.iter().skip(1).cloned().collect()
        } else {
            std::iter::once(w).chain(c.websites.iter().skip(1).cloned()).collect()
        };
    }
    match v.get("birthday") {
        Some(Value::Null) => c.birthday = None,
        Some(_) => c.birthday = p::date(v, "birthday")?,
        None => {}
    }
    if let Some(cats) = p::strings(v, "categories") {
        c.categories = cats;
    }
    if let Some(f) = p::bool(v, "favorite") {
        c.favorite = f;
    }
    if let Some(list) = v.get("keys") {
        c.keys = super::keys::card_keys_param(&c.keys, list)?;
    }
    Ok(())
}

/// The contact `people.new` makes of these params and the account whose server keeps it, for the
/// agent gate ([`crate::agent::kept`]); `None` for one on this computer, or one it refuses.
pub(crate) fn made(s: &Session, v: &Value) -> Option<(Contact, Id)> {
    let mut c = Contact::default();
    apply(&mut c, v).ok()?;
    if c.name().is_empty() {
        return None;
    }
    let account = |folder: Id| contacts_remote::home(&s.mailbox, folder).filter(|f| f.writable).map(|f| f.account);
    let account = match v.get("folder").filter(|f| !f.is_null()) {
        Some(_) => account(p::u64(v, "folder")?)?,
        None => match contacts_remote::default_contact_folder(s) {
            Ok(folder) => account(folder)?,
            // (Its main folder, which the command makes.)
            Err(account) => account,
        },
    };
    Some((c, account))
}

/// The contact `people.edit` changes, as it is and as these params leave it, for the agent gate;
/// `None` when the command refuses them.
pub(crate) fn edited(s: &Session, v: &Value) -> Option<(Contact, Contact)> {
    let was = s.mailbox.contact(own_target(s, v).ok()?)?.clone();
    let mut c = was.clone();
    apply(&mut c, v).ok()?;
    (!c.name().is_empty()).then_some((was, c))
}

fn new(s: &mut Session, v: &Value) -> CmdResult {
    let mut c = Contact::default();
    apply(&mut c, v)?;
    if c.name().is_empty() {
        return Err(bad("a contact needs a name, a company or an e-mail address"));
    }
    let folder = contacts_remote::new_contact_folder(s, v)?;
    c.folder = folder;
    c.origin.account = contacts_remote::home(&s.mailbox, folder).map_or(0, |f| f.account);
    // Its categories take the spelling of the list its account's items use (one made here is
    // this computer's: the shared list); a new name joins it.
    if p::strings(v, "categories").is_some() {
        c.categories = super::category::spelled_all(s, c.origin.account, &c.categories, &[], c.origin.account)?;
    }
    let id = s.mailbox.add_contact(c);
    contacts_remote::note_contact(&mut s.mailbox, id, None)?;
    s.mailbox.contact_place = Some(folder);
    s.sel.contact = Some(id);
    // Made from an address list's card, the list stays, and the card says they are in the
    // contacts now; made anywhere else (the contact form), People shows it among the contacts.
    if p::bool(v, "keepAddressList").unwrap_or(false) {
        reveal_beside_list(s, id);
    } else {
        reveal(s, id);
    }
    Ok(json!({"id": id, "folder": folder}))
}

fn edit(s: &mut Session, v: &Value) -> CmdResult {
    let id = own_target(s, v)?;
    let server = contacts_remote::server_copy(&s.mailbox, id);
    let mut c = s.mailbox.contact(id).cloned().ok_or_else(|| fail("the contact is gone"))?;
    let had = c.categories.clone();
    apply(&mut c, v)?;
    if c.name().is_empty() {
        return Err(fail("a contact needs a name, a company or an e-mail address"));
    }
    if p::strings(v, "categories").is_some() {
        c.categories = super::category::spelled_all(s, c.origin.account, &c.categories, &had, c.origin.account)?;
    }
    // The owner's edit confirms a contact an agent made or gave an address (#891); an agent's
    // edit doesn't, and leaves it as it was.
    if s.agent.is_none() {
        c.confirm();
    }
    let now = s.mailbox.contact_mut(id)?;
    mailcraft_model::contact_sync::count_edits(now, &mut c);
    *now = c;
    contacts_remote::note_contact(&mut s.mailbox, id, server)?;
    Ok(json!({"id": id}))
}

/// The contacts the People list shows, in its order ([`sorted_of`]): `people.list` and the
/// neighbour a delete selects use it.
pub fn sorted(s: &Session, query: &str) -> Vec<Id> {
    let mut ids = sorted_of(s, query, shown_account(s));
    if let Some(folder) = shown_folder(s) {
        ids.retain(|id| s.mailbox.contact(*id).is_some_and(|c| c.folder == folder));
    }
    ids
}

/// Contacts of `account` in the People list's order: by name (or by first name, #1702),
/// favourites first; arranged by categories, by name alone (the list then puts each under each of its categories, and favourites
/// have no heading of their own there). Each contact once.
pub fn sorted_of(s: &Session, query: &str, account: AccountChoice) -> Vec<Id> {
    let mut v: Vec<&Contact> =
        s.mailbox.contacts.values().map(|c| c.as_ref()).filter(|c| account.shows(&c.origin)).filter(|c| c.matches(query)).collect();
    // A name that begins with no letter (a number, a bracket) comes after Z, as its `#` does.
    let key = |name: String| (!name.trim_start().starts_with(char::is_alphabetic), name.to_lowercase());
    match s.view.people_sort {
        PeopleSort::Name => v.sort_by_cached_key(|c| (!c.favorite, key(c.file_as()), c.id)),
        // By first name: by the name as the row shows it ("Aisha Rahman", or a display name), #1702.
        PeopleSort::FirstName => v.sort_by_cached_key(|c| (!c.favorite, key(c.shown_name(crate::columns::SHOWN_NAME)), c.id)),
        PeopleSort::Categories => v.sort_by_cached_key(|c| (key(c.file_as()), c.id)),
    }
    v.into_iter().map(|c| c.id).collect()
}

fn arrange(s: &mut Session, v: &Value) -> CmdResult {
    s.view.people_sort = parse_enum::<PeopleSort>(p::req_str(v, "by")?).ok_or_else(|| bad("`by` is name, firstName or categories"))?;
    Ok(json!({"by": s.view.people_sort}))
}

fn delete(s: &mut Session, v: &Value) -> CmdResult {
    let id = own_target(s, v)?;
    // The selection moves to the neighbour in the list.
    let order = sorted(s, &s.view.people_search);
    let at = order.iter().position(|x| *x == id);
    let server = contacts_remote::server_copy(&s.mailbox, id);
    s.mailbox.remove_contact(id)?;
    contacts_remote::note_contact(&mut s.mailbox, id, server)?;
    if s.sel.contact == Some(id) {
        s.sel.contact = at.and_then(|i| order.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| order.get(j)))).copied();
    }
    Ok(json!({"deleted": id}))
}

fn select(s: &mut Session, v: &Value) -> CmdResult {
    // `null` selects nothing, as leaving `id` out does; an id named wrongly is refused (#553).
    let named = if v.get("id").is_some_and(Value::is_null) { None } else { p::id_strict(v, "id")? };
    s.sel.contact = match named {
        Some(id) => Some(s.mailbox.contact(id).map(|c| c.id).ok_or_else(|| failed!("no contact with id {id}", id))?),
        None => None,
    };
    if let Some(id) = s.sel.contact {
        // A contact chosen is shown among the contacts, so People leaves the address list.
        reveal(s, id);
    }
    done()
}

fn contact_json(mailbox: &Mailbox, c: &Contact) -> Value {
    let mut out = json!({
        "id": c.id, "name": c.name(), "fileAs": c.file_as(), "first": c.first, "middle": c.middle, "last": c.last, "displayName": c.display_name,
        "nickname": c.nickname, "company": c.company, "title": c.title, "department": c.department,
        "emails": c.emails, "phones": c.phones, "addresses": c.addresses, "websites": c.websites,
        "birthday": c.birthday.map(Date::iso), "notes": c.notes, "categories": c.categories, "favorite": c.favorite,
        "importedFrom": c.imported_from, "byAgent": c.by_agent, "account": c.origin.account, "keptAt": kept_at(mailbox, &c.origin),
        "folder": c.folder, "notSent": contacts_remote::not_sent(mailbox, c.id),
        "readOnly": contacts_remote::home(mailbox, c.folder).is_some_and(|f| !f.writable),
        "keys": c.keys.iter().map(|k| json!({"kind": k.kind.name(), "fingerprint": super::keys::card_key_facts(k).fingerprint, "uri": k.uri})).collect::<Vec<_>>(),
        "picture": picture_json(c),
    });
    // What the folder's server has no place for: said only when there is some (#1917).
    let local = mailcraft_model::contact_sync::local_only(mailbox, c);
    if let (false, Some(map)) = (local.is_empty(), out.as_object_mut()) {
        map.insert("localOnly".into(), json!(local));
    }
    out
}

/// Whether the contact has a picture, as its kind and size: never its bytes, which an agent
/// has no use for and which would fill its context (null for none).
pub(crate) fn picture_json(c: &Contact) -> Value {
    c.picture.as_ref().map_or(Value::Null, |p| json!({"type": p.mime, "bytes": p.data.len()}))
}

fn get(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    s.mailbox.contact(id).map(|c| contact_json(&s.mailbox, c)).ok_or_else(|| fail("the contact is gone"))
}

fn list(s: &mut Session, v: &Value) -> CmdResult {
    let query = p::str(v, "query").unwrap_or(&s.view.people_search).to_string();
    let account = match v.get("account") {
        Some(a) => AccountChoice::parse(a).ok_or_else(|| bad("`account` is all, here or an account's id"))?,
        None => shown_account(s),
    };
    // As `view.peopleAccount`: an account whose contacts aren't read from its server is refused,
    // not listed as empty.
    if matches!(account, AccountChoice::Account(id) if !keeps_contacts(&s.mailbox, id)) {
        return Err(bad("that account's contacts aren't read from its server"));
    }
    // A folder of an account, as `people.folders` names it; 0 (On this computer) is refused:
    // those contacts go with `account: "here"`.
    let folder = match v.get("folder") {
        None => None,
        Some(_) => {
            let f = p::id(v, "folder").ok_or_else(|| bad("`folder` is a contacts folder's id"))?;
            let AccountChoice::Account(id) = account else { return Err(bad("`folder` is one account's: name the account")) };
            if contacts_remote::home(&s.mailbox, f).is_none_or(|h| h.account != id) {
                return Err(bad("that account has no contacts folder with this id"));
            }
            Some(f)
        }
    };
    let row = |c: &Contact| {
        let kept_at = kept_at(&s.mailbox, &c.origin);
        json!({"id": c.id, "name": c.name(), "email": c.primary_email(), "company": c.company, "favorite": c.favorite, "importedFrom": c.imported_from, "account": c.origin.account, "folder": c.folder, "keptAt": kept_at, "hasPicture": c.picture.is_some()})
    };
    // Without an account or a folder, the list as People shows it, of the folder in view.
    let ids = match (v.get("account").is_some(), folder) {
        (false, None) => sorted(s, &query),
        _ => {
            let mut ids = sorted_of(s, &query, account);
            if let Some(f) = folder {
                ids.retain(|id| s.mailbox.contact(*id).is_some_and(|c| c.folder == f));
            }
            ids
        }
    };
    let items: Vec<Value> = ids.into_iter().filter_map(|id| s.mailbox.contact(id)).map(row).collect();
    // (The folder the list holds alone, asked for or the one in view: an answer narrowed to the
    // shown folder says so, rather than reading as all of the account's.)
    let listed = folder.or_else(|| if v.get("account").is_none() { shown_folder(s) } else { None });
    Ok(json!({"account": account.code(), "folder": listed, "contacts": items}))
}

/// The contacts folders of what the command shows, as the accounts' servers list them (#1275):
/// who they are, whether they may be changed here, and which one People shows alone. Contacts
/// kept on this computer belong to no folder and are not listed.
fn list_folders(s: &mut Session, v: &Value) -> CmdResult {
    let account = match v.get("account") {
        Some(a) => AccountChoice::parse(a).ok_or_else(|| bad("`account` is all, here or an account's id"))?,
        None => shown_account(s),
    };
    // As `people.list`: an account whose contacts aren't read from its server (an unknown id, an
    // IMAP account, an online archive) is refused, not answered with no folders.
    if matches!(account, AccountChoice::Account(id) if !keeps_contacts(&s.mailbox, id)) {
        return Err(bad("that account's contacts aren't read from its server"));
    }
    let shown = shown_folder(s);
    // (The accounts whose contacts are read, in the folder pane's order: a folder of any other is
    // one `view.peopleFolder` and `people.list` would refuse.)
    let order = contact_accounts(&s.mailbox);
    let mut folders: Vec<(usize, &mailcraft_model::contact_sync::ContactFolder)> = s
        .mailbox
        .contact_folders
        .iter()
        .filter(|f| match account {
            AccountChoice::All => true,
            AccountChoice::Here => false,
            AccountChoice::Account(id) => f.account == id,
        })
        .filter_map(|f| Some((order.iter().position(|a| *a == f.account)?, f)))
        .collect();
    folders.sort_by_cached_key(|(at, f)| (*at, f.name.to_lowercase(), f.id));
    let folders: Vec<Value> = folders
        .into_iter()
        .filter_map(|(_, f)| {
            // (What a menu calls the account: its name, or its address while it has none.)
            let a = s.mailbox.account_row(f.account)?;
            let (owner, address) = match &f.owner {
                mailcraft_model::contact_sync::FolderOwner::Own => ("own", None),
                mailcraft_model::contact_sync::FolderOwner::Mailbox(address) => ("mailbox", Some(address.as_str())),
                mailcraft_model::contact_sync::FolderOwner::Person(address) => ("person", Some(address.as_str())),
            };
            let mut row = json!({
                "id": f.id, "name": f.name, "account": f.account, "accountName": a.name_or_address(),
                "owner": owner, "writable": f.writable, "shown": shown == Some(f.id),
            });
            if let (Some(address), Some(fields)) = (address, row.as_object_mut()) {
                fields.insert("address".into(), json!(address));
            }
            Some(row)
        })
        .collect();
    Ok(json!({"account": account.code(), "folders": folders}))
}

fn search(s: &mut Session, v: &Value) -> CmdResult {
    s.view.people_search = p::req_str(v, "query")?.chars().filter(|c| !c.is_control()).take(200).collect();
    Ok(json!({"query": s.view.people_search, "found": sorted(s, &s.view.people_search).len()}))
}

fn favorite(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    let c = s.mailbox.contact_mut(id)?;
    c.favorite = p::bool(v, "value").unwrap_or(!c.favorite);
    Ok(json!({"id": id, "favorite": c.favorite}))
}

/// What a Categorize call does, as its params say: the contact, the category, the account whose
/// list the contact uses, and whether it is put on. The agent gate reads them through this too
/// (#661), so that the two never differ.
pub(crate) fn categorizing(s: &Session, v: &Value) -> Result<(Id, String, Id, bool), CmdError> {
    let id = target(s, v)?;
    let name = mailcraft_model::remote::category_name(p::req_str(v, "category")?).ok_or_else(|| bad("`category` is empty"))?;
    let c = s.mailbox.contact(id).ok_or_else(|| failed!("no contact with id {id}", id))?;
    let (account, has) = (c.origin.account, c.categories.iter().any(|x| mailcraft_model::sync::same_category(x, &name)));
    Ok((id, name, account, p::bool(v, "value").unwrap_or(!has)))
}

fn categorize(s: &mut Session, v: &Value) -> CmdResult {
    let (id, name, account, on) = categorizing(s, v)?;
    own_target(s, &json!({"id": id}))?;
    let server = contacts_remote::server_copy(&s.mailbox, id);
    // The contact takes the spelling of its account's list; a new name joins that list.
    let spelling = super::category::spelled(s, account, &name, on)?;
    if on && let Some(c) = s.mailbox.contact(id).filter(|c| super::category::has_own_spelling(&c.categories, &name)) {
        return Ok(json!({"id": id, "categories": c.categories}));
    }
    let c = s.mailbox.contact_mut(id)?;
    c.categories.retain(|x| !mailcraft_model::sync::same_category(x, &name));
    if on {
        c.categories.push(spelling);
    }
    let categories = c.categories.clone();
    contacts_remote::note_contact(&mut s.mailbox, id, server)?;
    Ok(json!({"id": id, "categories": categories}))
}

fn email(s: &mut Session, v: &Value) -> CmdResult {
    let id = target(s, v)?;
    let to = s.mailbox.contact(id).and_then(Contact::address).ok_or_else(|| fail("this contact has no e-mail address"))?;
    // (Beside a message being written, which stays open, saved first: #286.)
    s.run("mail.new", &json!({"to": to.full()}))
}

fn from_message(s: &mut Session, v: &Value) -> CmdResult {
    let mid = p::message_strict(v)?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    let from = s.mailbox.message(mid).map(|m| m.from.clone()).ok_or_else(|| failed!("no message with id {id}", id = mid))?;
    if !from.is_valid() {
        return Err(fail("the sender has no usable e-mail address"));
    }
    if let Some(existing) = s.mailbox.contact_by_email(&from.email).map(|c| c.id) {
        s.sel.contact = Some(existing);
        reveal(s, existing);
        s.view.module = Module::People;
        return Ok(json!({"id": existing, "existing": true}));
    }
    // "First Last" splits at the last space; a single word is a first name. The name as one
    // coming in (#454), as `item_from_message` has it.
    let name = mailcraft_names::incoming(&from.name, 200).unwrap_or_default();
    let (first, last) = match name.rsplit_once(' ') {
        Some((f, l)) => (f.trim().to_string(), l.trim().to_string()),
        None => (name, String::new()),
    };
    let id = s.mailbox.add_contact(Contact { first, last, emails: vec![Labeled::new("work", from.email)], ..Default::default() });
    s.sel.contact = Some(id);
    reveal(s, id);
    s.view.module = Module::People;
    Ok(json!({"id": id, "existing": false}))
}

/// The contact a command that writes to other people about it names: `id`, read strictly (named
/// wrongly, it is refused, never taken to mean the selection), else the selected one.
fn named(s: &Session, v: &Value) -> Result<Id, CmdError> {
    let id = p::id_strict(v, "id")?.or(s.sel.contact).ok_or_else(|| fail("select a contact first"))?;
    s.mailbox.contact(id).map(|c| c.id).ok_or_else(|| failed!("no contact with id {id}", id))
}

/// A new meeting with the contact invited: `calendar.newMeeting`, which says what goes to whom.
fn meeting(s: &mut Session, v: &Value) -> CmdResult {
    let fields = meeting_params(s, v)?;
    s.run("calendar.newMeeting", &fields)
}

/// The params `people.meeting` runs `calendar.newMeeting` with: its own, the contact added to the
/// attendees. (An agent's question reads them too, so that it says what the meeting will be.)
pub(crate) fn meeting_params(s: &Session, v: &Value) -> Result<Value, CmdError> {
    let id = named(s, v)?;
    let to = s.mailbox.contact(id).and_then(Contact::address).ok_or_else(|| fail("this contact has no e-mail address"))?;
    let mut fields = match v {
        Value::Object(m) => m.clone(),
        Value::Null => serde_json::Map::new(),
        _ => return Err(bad("the parameters are an object")),
    };
    fields.remove("id");
    let more = match fields.get("attendees") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(t)) => t.clone(),
        Some(_) => return Err(bad("`attendees` is text: \"a@x; b@y\"")),
    };
    let listed = Address::parse_list(&more).iter().any(|a| a.same_mailbox(&to));
    let attendees = if listed {
        more
    } else if more.trim().is_empty() {
        to.full()
    } else {
        format!("{}; {more}", to.full())
    };
    fields.insert("attendees".into(), json!(attendees));
    Ok(Value::Object(fields))
}

/// A file name for a contact's card: its name, without what a file name can't have.
fn card_name(c: &Contact) -> String {
    let name: String =
        c.name().chars().filter(|ch| !ch.is_control() && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).take(80).collect();
    let name = name.trim().trim_matches('.').trim();
    if name.is_empty() { "contact.vcf".to_string() } else { format!("{name}.vcf") }
}

/// `contacts` as vCards. Without their pictures while an agent asks: it is told that there is one,
/// never given it (#2996).
pub(crate) fn cards(s: &Session, contacts: &[&Contact]) -> String {
    if s.agent.is_none() {
        return mailcraft_vcard::write(contacts);
    }
    let bare: Vec<Contact> = contacts.iter().map(|c| Contact { picture: None, ..(*c).clone() }).collect();
    mailcraft_vcard::write(&bare.iter().collect::<Vec<_>>())
}

/// Forward Contact: a new message with the contact's card attached, for the owner to send.
fn forward(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["id", "discard"])?;
    let id = named(s, v)?;
    let c = s.mailbox.contact(id).cloned().ok_or_else(|| fail("the contact is gone"))?;
    let card = cards(s, &[&c]);
    let subject = mailcraft_names::shown(&c.name(), 200);
    let compose = s.run("mail.new", &json!({"subject": subject}))?["compose"].clone();
    s.run(
        "compose.attach",
        &json!({"name": card_name(&c), "data": super::base64_encode(card.as_bytes()), "mime": "text/vcard", "compose": compose}),
    )?;
    let from = s.mailbox.contact_folder(c.folder).map_or(0, |f| f.account);
    s.note_carried(&compose, [from]);
    Ok(json!({"composing": true, "contact": id, "compose": compose}))
}
