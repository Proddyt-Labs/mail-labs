// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an agent's call puts where other people read it: another user's or a
//! shared IMAP folder within the owner's own account, a shared mailbox, a contacts folder or a
//! calendar shared with the account. Such a call is asked about as a send, as one that puts mail
//! onto another account's server is (#451).
//!
//! Three things keep it so, and read the same places:
//! - [`clause`] says what a call would put there, for the question; what it says something of is
//!   asked about ([`asks`], or [`with_send`] beside another class);
//! - [`undo_said`] says the same of the step an undo or a redo takes;
//! - [`puts`] compares the mailbox after a command with the one before, whatever path the command
//!   took, and is what [`super::overstep`] refuses by.
//!
//! A test runs every command there is against all three (`tests/others_read_gate.rs`).

use std::collections::HashSet;
use std::sync::Arc;

use mailcraft_model::remote::RemoteContact;
use mailcraft_model::{Account, Action, FolderKind, Id, Mailbox, Message};
use serde_json::Value;

use super::{
    Access, Class, access, address, deletes_for_good, every_message_text, in_archive, leaves, messages_text, named_event, plural, quoted, taken,
    unsaved_message,
};
use crate::cmd::calendar::current_calendar;
use crate::{Compose, Session, p};

// ---- the places ----

/// Whether `folder` is one that other people read, in its own account: an
/// IMAP account's folder that its server's listing gave as another user's or a shared one
/// (RFC 2342, [`mailcraft_model::Folder::theirs`]), or that no listing has yet said is the
/// account's own. Mail put there is put where others may read it, as onto another account's
/// server (#451). A folder made here and not yet on the server is made where its parent is.
///
/// On a server whose NAMESPACE says nothing that can be used, no folder is known to be the
/// account's own, INBOX included: every one counts, and the owner is asked.
pub(crate) fn others_read(mb: &Mailbox, folder: Id) -> bool {
    way(mb, folder).is_some()
}

/// Where on the server mail put in `folder` goes, when others read it there ([`others_read`]): the
/// folder the server has (`folder`, or the nearest one above it), and the names of those made here
/// that are to be made below that, the lowest first.
fn way(mb: &Mailbox, folder: Id) -> Option<(Id, Vec<&str>)> {
    let imap = |account: Id| mb.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Imap);
    let mut names = Vec::new();
    let mut at = Some(folder);
    // (Bounded: a parent chain that loops, in a hostile file, stops.)
    for _ in 0..=mailcraft_model::MAX_FOLDER_DEPTH {
        let f = at.and_then(|id| mb.folder(id)).filter(|f| imap(f.account))?;
        if !f.remote.is_empty() {
            return (f.theirs != Some(false)).then_some((f.id, names));
        }
        names.push(f.name.as_str());
        at = f.parent;
    }
    None
}

/// Whether a folder is made here and its server hasn't got it: it, and the mail in it, go to the
/// server under the folder it is in. (One the server has stays where it is there.)
fn made_here(mb: &Mailbox, folder: Id) -> bool {
    mb.folder(folder).is_some_and(|f| f.remote.is_empty())
}

/// Whether `account` is a shared mailbox: its members read all there is in it.
fn is_shared(mb: &Mailbox, account: Id) -> bool {
    mb.account(account).is_some_and(Account::is_shared)
}

/// Whether a draft of the message being written `c` would go up to the Drafts of a shared
/// mailbox, which its members read: one kept on its server, and not kept on
/// this computer alone as an Encrypted one is.
pub(crate) fn shared_drafts(s: &Session, c: &Compose) -> bool {
    is_shared(&s.mailbox, c.account) && s.mailbox.keeps_drafts_on_server(c.account) && !crate::cmd::encrypting::keeps_draft_here(s, c)
}

/// Whether a draft of `c` would put what another account, or this computer, has on the server of the
/// account it is written from: as mail moved there is (#451). (One kept Encrypted on this
/// computer counts too: saved again in the clear it goes up, and where it came from is forgotten
/// by then.)
pub(crate) fn carries_elsewhere(s: &Session, c: &Compose) -> bool {
    let Some(to) = s.mailbox.account(c.account).or(s.mailbox.default_account()) else { return false };
    s.mailbox.keeps_drafts_on_server(to.id) && c.carries.iter().any(|from| *from != to.id)
}

/// Where a save of `c` puts its draft, when others read it there, as a question names it: a shared
/// mailbox's Drafts ([`shared_drafts`]), or a Drafts folder others read ([`others_read`]) that
/// hasn't got it yet.
pub(super) fn drafts_said(s: &Session, c: &Compose) -> Option<String> {
    if shared_drafts(s, c) {
        return Some(shared_drafts_of(s, c.account));
    }
    if carries_elsewhere(s, c) {
        let account = s.mailbox.account(c.account).or(s.mailbox.default_account()).map_or(0, |a| a.id);
        let from = |a: &Id| if *a == 0 { "this computer".to_string() } else { address_of(s, *a) };
        let from: Vec<String> = c.carries.iter().filter(|a| **a != account).map(from).collect();
        return Some(format!("the Drafts of {}, on that account's server, with what it holds from {}", address_of(s, account), from.join(", ")));
    }
    let drafts = s.mailbox.folder_of_kind(c.account, FolderKind::Drafts).filter(|f| others_read(&s.mailbox, *f))?;
    let there = c.draft.and_then(|d| s.mailbox.message(d)).is_some_and(|m| m.folder == drafts);
    (!there).then(|| folder_said(s, drafts))
}

fn shared_drafts_of(s: &Session, account: Id) -> String {
    format!("the Drafts of {}, which its members read", mailbox_said(s, account))
}

/// Whether a calendar or an address book of an account's calendar and contacts server is the
/// account's own: only when the server said so (`DAV:owner` is who signed in). A colleague's that
/// is shared with the account is listed among its own there. `None` for what is no such
/// collection.
fn collection_own(mb: &Mailbox, account: Id, href: &str) -> Option<bool> {
    let dav = mb.account(account)?.dav.as_ref()?;
    dav.collections.iter().find(|c| c.href == href).map(|c| c.theirs == Some(false))
}

/// Whether a contacts folder is one other people read: a shared mailbox's
/// or a person's that the account opens, or any of a shared mailbox's own; and one of a contacts
/// server's that isn't known to be the account's own.
fn contacts_others_read(mb: &Mailbox, folder: Id) -> bool {
    mb.contact_folder(folder)
        .is_some_and(|f| !f.owner.is_own() || is_shared(mb, f.account) || collection_own(mb, f.account, &f.remote) == Some(false))
}

/// Whether a calendar is one other people read: somebody else's, shared with
/// its account or opened by address (#70), or a shared mailbox's. One whose server hasn't said
/// whose it is counts as somebody else's, as a folder does ([`others_read`]).
pub(super) fn calendar_others_read(mb: &Mailbox, calendar: Id) -> bool {
    let Some(c) = mb.calendar(calendar) else { return false };
    let Some(a) = mb.account(c.origin.account) else { return false };
    known_as_others(mb, a, c) || !calendar_own(mb, a, c)
}

fn known_as_others(mb: &Mailbox, a: &Account, c: &mailcraft_model::Calendar) -> bool {
    a.is_shared() || crate::cmd::calendar_settings::is_shared_with(mb, a, c)
}

/// Whether the server of `a` said that its calendar `c`, which isn't known as somebody else's, is the
/// account's own.
fn calendar_own(mb: &Mailbox, a: &Account, c: &mailcraft_model::Calendar) -> bool {
    use mailcraft_model::AccountKind;
    // (The account's main calendar has no id of its own here.)
    if c.origin.id.is_empty() {
        return true;
    }
    if let Some(own) = collection_own(mb, a.id, &c.origin.id) {
        return own;
    }
    match (&c.owner, a.kind) {
        // (An owner with an address that isn't the account's is somebody else, above.)
        (Some(owner), _) => !owner.address.trim().is_empty(),
        // An Exchange server's list is of the folders of the account's own mailbox alone; a JMAP
        // server's names another account's calendars by that account (`account/calendar`).
        (None, AccountKind::Exchange) => true,
        (None, AccountKind::Jmap) => !c.origin.id.contains('/'),
        (None, _) => false,
    }
}

// ---- the places, in words ----

/// The address of `account`, as a question names it.
fn address_of(s: &Session, account: Id) -> String {
    s.mailbox.account(account).map_or_else(|| "another account".to_string(), |a| address(&a.email))
}

fn mailbox_said(s: &Session, account: Id) -> String {
    format!("the shared mailbox {}", address_of(s, account))
}

/// A folder others read, with whose account it is in and why it counts as one.
pub(super) fn folder_said(s: &Session, folder: Id) -> String {
    let account = s.mailbox.folder(folder).map_or(0, |f| f.account);
    format!(
        "{} of {}, a folder other people may read: the server lists it as another user's or a shared folder, or hasn't said it is the account's own",
        quoted(&s.mailbox.folder_path(folder)),
        address_of(s, account)
    )
}

/// What a rule does with mail it files into `folder` (`verb`: move or copy), when others read it.
pub(super) fn filed_said(s: &Session, verb: &str, folder: Id) -> Option<String> {
    let f = s.mailbox.folder(folder).filter(|f| others_read(&s.mailbox, f.id))?;
    let to = quoted(&s.mailbox.folder_path(folder));
    Some(format!("{verb} it into another user's or a shared folder of {}, which other people may read: {to}", address_of(s, f.account)))
}

const NOT_KNOWN_AS_OWN: &str = "which other people may read: its server lists it as somebody else's, or hasn't said it is the account's own";

/// A contacts folder others read, with whose it is.
fn contacts_said(s: &Session, folder: Id) -> Option<String> {
    let mb = &s.mailbox;
    let f = mb.contact_folder(folder).filter(|f| contacts_others_read(mb, f.id))?;
    let whose = f.owner.address().map_or_else(|| address_of(s, f.account), address);
    let read = if collection_own(mb, f.account, &f.remote) == Some(false) { NOT_KNOWN_AS_OWN } else { "which other people read" };
    Some(format!("the contacts folder {} of {whose}, {read}", quoted(&f.name)))
}

/// A calendar others read, with whose it is.
fn calendar_said(s: &Session, calendar: Id) -> Option<String> {
    let mb = &s.mailbox;
    let c = mb.calendar(calendar).filter(|c| calendar_others_read(mb, c.id))?;
    let owner = c.owner.as_ref().map(|o| o.address.trim()).filter(|a| !a.is_empty()).map(address);
    let whose = owner.unwrap_or_else(|| address_of(s, c.origin.account));
    let read = if mb.account(c.origin.account).is_some_and(|a| known_as_others(mb, a, c)) { "which other people read" } else { NOT_KNOWN_AS_OWN };
    Some(format!("the calendar {} of {whose}, {read}", quoted(&c.name)))
}

// ---- what a call puts there ----

/// The places, every one: a question too long to read is refused ([`super::MAX_QUESTION`]).
fn places_said(s: &Session, folders: &[Id]) -> String {
    folders.iter().map(|f| folder_said(s, *f)).collect::<Vec<_>>().join("; and into ")
}

/// Each of `places` once, in a sentence; `None` for none.
fn each_once(places: impl Iterator<Item = String>) -> Option<String> {
    let mut named: Vec<String> = Vec::new();
    for place in places {
        if !named.contains(&place) {
            named.push(place);
        }
    }
    (!named.is_empty()).then(|| named.join("; and "))
}

/// The messages a call files, and the folder each goes into, read as the command reads them. (Not
/// Move and Copy, whose folder is named and said by their own question.)
fn filed(s: &Session, id: &str, params: &Value) -> Vec<(Id, Id)> {
    let mb = &s.mailbox;
    let into = |ids: Vec<Id>, to: &dyn Fn(&Message) -> Option<Id>| -> Vec<(Id, Id)> {
        ids.into_iter().filter_map(|id| mb.message(id)).filter_map(|m| Some((m.id, to(m).filter(|f| *f != m.folder)?))).collect()
    };
    let named = || crate::cmd::targets_now(s, params).unwrap_or_default();
    let kind = |kind: FolderKind| move |m: &Message| mb.folder_of_kind(m.account, kind);
    let bin = |m: &Message| mb.folder_of_kind(m.account, FolderKind::Deleted).filter(|_| !deletes_for_good(mb, m.id));
    match id {
        "mail.delete" => into(taken(params), &bin),
        "mail.replyAndDelete" => into(p::message_strict(params).ok().flatten().or(s.reading()).into_iter().collect(), &bin),
        "mail.archive" => into(named(), &kind(FolderKind::Archive)),
        "mail.junk" | "junk.blockSender" => into(named(), &kind(FolderKind::Junk)),
        "mail.notJunk" => into(named(), &kind(FolderKind::Inbox)),
        "mail.snooze" => {
            let name = s.interface_language.t("Snoozed");
            into(named(), &|m| mb.snoozed_candidate(m.account, name))
        }
        "mail.unsnooze" => into(named(), &|m| mb.returns_to(m)),
        "mail.returnDue" => into(mb.due_snoozes(s.now()), &|m| mb.returns_to(m)),
        "mail.cancelSend" | "compose.undoSend" => into(unsent(s, id, params), &kind(FolderKind::Drafts)),
        // (Emptying Deleted Items or Junk removes for good.)
        "folder.empty" => {
            let folder = p::id_strict(params, "id").ok().map(|f| f.unwrap_or(s.view.folder)).unwrap_or_default();
            if matches!(mb.folder(folder).map(|f| f.kind), Some(FolderKind::Deleted | FolderKind::Junk)) {
                return Vec::new();
            }
            into(mb.messages_in(folder).map(|m| m.id).collect(), &bin)
        }
        _ => Vec::new(),
    }
}

/// The message a call takes back out of the Outbox into Drafts.
fn unsent(s: &Session, id: &str, params: &Value) -> Vec<Id> {
    let one = if id == "compose.undoSend" { s.undo_send_wait().map(|(m, _)| m) } else { p::message_strict(params).ok().flatten() };
    one.into_iter().collect()
}

/// What `id` with `params` puts where other people read it, in a clause that follows what the call
/// does in its question: `None` when it puts nothing there. What a clause is given for is asked
/// about as a send. (Move and Copy, and Save Draft, name the place in their own question; an undo
/// has [`undo_said`].)
pub(super) fn clause(s: &Session, id: &str, params: &Value) -> Option<String> {
    let mb = &s.mailbox;
    // (Most mailboxes have no such place, and most commands put nothing anywhere.)
    let mut onto: Vec<Id> = Vec::new();
    let mut n = 0usize;
    for (_, folder) in filed(s, id, params) {
        if others_read(mb, folder) {
            n += 1;
            if !onto.contains(&folder) {
                onto.push(folder);
            }
        }
    }
    if n > 0 {
        let goes = plural(n, "{n} message goes into", "{n} messages go into");
        return Some(format!("{goes} {}", places_said(s, &onto)));
    }
    // A message taken out of a shared mailbox's Outbox is a draft its members read.
    if matches!(id, "mail.cancelSend" | "compose.undoSend") {
        let shared =
            |m: &&Message| is_shared(mb, m.account) && mb.keeps_drafts_on_server(m.account) && m.encrypt != Some(true) && m.encrypt_with.is_none();
        let m = unsent(s, id, params).into_iter().filter_map(|m| mb.message(m)).find(shared)?;
        return Some(format!("it goes into {}", shared_drafts_of(s, m.account)));
    }
    // What isn't saved of the messages being written goes to Drafts first, when a call closes them.
    if leaves(id) || matches!(id, "file.new" | "file.open") {
        if p::bool(params, "discard") == Some(true) {
            return None;
        }
        let closes = |c: &&Compose| unsaved_message(s, c);
        let closed: Vec<&Compose> =
            if leaves(id) { s.compose_named(params).filter(closes).into_iter().collect() } else { s.all_composing().filter(closes).collect() };
        return each_once(
            closed.into_iter().filter_map(|c| Some(format!("what isn't saved of {} goes first to {}", quoted(&c.subject), drafts_said(s, c)?))),
        );
    }
    folder_clause(s, id, params).or_else(|| labelled(s, id, params)).or_else(|| item_clause(s, id, params))
}

/// [`clause`] of the folder commands: a folder made here goes to the server where it is put, with
/// the mail in it, and what an owner's rule files in it later goes there too, so an empty one
/// counts. The name of a shared mailbox's folder goes to its server at once.
fn folder_clause(s: &Session, id: &str, params: &Value) -> Option<String> {
    let mb = &s.mailbox;
    let named = || p::id_strict(params, "id").ok().map(|f| f.unwrap_or(s.view.folder)).and_then(|f| mb.folder(f));
    let held = |folder: Id| plural(crate::cmd::folder::deleted_with(s, folder).len(), "{n} message", "{n} messages");
    let new_name = || p::str(params, "name").map(quoted).unwrap_or_default();
    match id {
        "folder.move" => {
            let f = named()?;
            let to = p::id(params, "parent").filter(|to| made_here(mb, f.id) && others_read(mb, *to))?;
            let rest = format!("{} in it, and what is filed in it from now on, go under {}", held(f.id), folder_said(s, to));
            Some(format!("the folder {}, the {rest}", quoted(&f.name)))
        }
        "folder.delete" => {
            let f = named().filter(|f| made_here(mb, f.id))?;
            let bin = mb.folder_of_kind(f.account, FolderKind::Deleted).filter(|bin| others_read(mb, *bin) && !mb.subtree(*bin).contains(&f.id))?;
            Some(format!("the folder and the {} in it go under {}", held(f.id), folder_said(s, bin)))
        }
        "folder.rename" => {
            let f = named()?;
            if is_shared(mb, f.account) {
                return Some(format!("the name {} goes to {}, whose members see it", new_name(), mailbox_said(s, f.account)));
            }
            let goes = made_here(mb, f.id) && others_read(mb, f.id) && !crate::cmd::folder::deleted_with(s, f.id).is_empty();
            goes.then(|| format!("it is made with the name {} in {}", new_name(), folder_said(s, f.parent.unwrap_or(f.id))))
        }
        "folder.new" => {
            let parent = p::id(params, "parent").and_then(|f| mb.folder(f)).map(|f| f.account);
            let account = parent.or_else(|| p::id(params, "account")).or_else(|| mb.folder(s.view.folder).map(|f| f.account));
            account
                .filter(|a| is_shared(mb, *a))
                .map(|a| format!("the folder {} is made in {}, whose members see it", new_name(), mailbox_said(s, a)))
        }
        _ => None,
    }
}

/// Whether the categories of the mail in `folder` go where other people see them: a shared
/// mailbox's to its members, and, once an IMAP account's categories go to its server, those in a
/// folder others read there ([`others_read`]) as keywords.
fn labels_read(mb: &Mailbox, folder: Id) -> bool {
    let Some(a) = mb.folder(folder).and_then(|f| mb.account(f.account)) else { return false };
    a.is_shared() || (a.categories_on_server() == Some(true) && others_read(mb, folder))
}

/// Where those are seen, in words.
fn labels_said(s: &Session, folder: Id) -> String {
    let account = s.mailbox.folder(folder).map_or(0, |f| f.account);
    if is_shared(&s.mailbox, account) { mailbox_said(s, account) } else { folder_said(s, folder) }
}

/// [`clause`] of a category put on (or taken off) mail whose categories other people see
/// ([`labels_read`]): its name goes to the server with it.
fn labelled(s: &Session, id: &str, params: &Value) -> Option<String> {
    let mb = &s.mailbox;
    // A category renamed or deleted changes the mail, contacts and events that have it.
    if matches!(id, "category.rename" | "category.remove") {
        let name = p::str(params, if id == "category.rename" { "from" } else { "name" })?;
        let has = |list: &[String]| list.iter().any(|c| mailcraft_model::sync::same_category(c, name));
        let mail = mb.messages.values().filter(|m| has(&m.categories)).map(|m| m.folder);
        let contacts = mb.contacts.values().filter(|c| has(&c.categories)).map(|c| c.folder);
        let events = mb.events.values().filter(|e| has(&e.categories)).map(|e| e.calendar);
        // (By place first: there may be a great many items, and few places.)
        let (mail, contacts, events): (HashSet<Id>, HashSet<Id>, HashSet<Id>) = (mail.collect(), contacts.collect(), events.collect());
        let sorted = |ids: HashSet<Id>| std::collections::BTreeSet::from_iter(ids).into_iter();
        let there = each_once(
            sorted(mail)
                .filter(|f| labels_read(mb, *f))
                .map(|f| labels_said(s, f))
                .chain(sorted(contacts).filter_map(|f| contacts_said(s, f)))
                .chain(sorted(events).filter_map(|c| calendar_said(s, c))),
        )?;
        return Some(format!("what has the category in {there} changes there too, where other people see it"));
    }
    // Rules that give a category, run over a folder whose categories others see.
    if id == "rules.run" {
        let folder = p::id(params, "folder").unwrap_or(s.view.folder);
        let gives = mb.rules.iter().any(|r| r.enabled && r.actions.iter().any(|a| matches!(a, Action::Categorize(_))));
        return (gives && labels_read(mb, folder)).then(|| format!("a category a rule gives is seen in {}", labels_said(s, folder)));
    }
    if !matches!(id, "mail.categorize" | "mail.clearCategories") {
        return None;
    }
    let ids = crate::cmd::targets_now(s, params).unwrap_or_default();
    let changes = |m: &&Message| labels_read(mb, m.folder) && (id == "mail.categorize" || !m.categories.is_empty());
    let whose = each_once(ids.iter().filter_map(|m| mb.message(*m)).filter(changes).map(|m| labels_said(s, m.folder)))?;
    Some(format!("the change goes to {whose}, where other people see the categories of the mail"))
}

/// [`clause`] of the commands on contacts and events, read as each reads its params, into a
/// contacts folder or a calendar other people read ([`contacts_others_read`],
/// [`calendar_others_read`]).
fn item_clause(s: &Session, id: &str, params: &Value) -> Option<String> {
    let mb = &s.mailbox;
    let named = |k: &str| p::id(params, k);
    let contact = |c: Option<Id>| c.or(s.sel.contact).and_then(|c| mb.contacts.get(&c)).map(|c| c.folder);
    let event = || named_event(s, params).map(|e| e.calendar);
    let into = |folders: &[Option<Id>], said: &dyn Fn(Id) -> Option<String>| each_once(folders.iter().flatten().filter_map(|f| said(*f)));
    let (contacts, calendars) = (|f: Id| contacts_said(s, f), |c: Id| calendar_said(s, c));
    let place = match id {
        "people.new" => match params.get("folder").filter(|f| !f.is_null()) {
            Some(_) => into(&[named("folder")], &contacts),
            None => into(&[crate::cmd::contacts_remote::default_contact_folder(s).ok()], &contacts),
        },
        "people.edit" => into(&[contact(p::id_strict(params, "id").ok()?), named("folder")], &contacts),
        // The one contact it names, by `id` or by `ids`: as the command reads it.
        "people.categorize" => into(&[contact(p::message_strict(params).ok()?)], &contacts),
        // The merged contact stays where the one that is kept is.
        "people.merge" => into(&[named("keep").and_then(|c| contact(Some(c)))], &contacts),
        "people.moveToFolder" => into(&[named("folder")], &contacts),
        "calendar.new" | "calendar.newMeeting" | "people.meeting" => {
            into(&[Some(named("calendar").unwrap_or_else(|| current_calendar(s)))], &calendars)
        }
        // A copy goes into the calendar named, else the original's.
        "calendar.copy" => into(&[named("calendar").or_else(event)], &calendars),
        "calendar.edit"
        | "calendar.move"
        | "calendar.showAs"
        | "calendar.reminder"
        | "calendar.private"
        | "calendar.categorize"
        | "calendar.importance"
        | "calendar.responseOptions"
        | "calendar.teamsMeeting" => into(&[event(), named("calendar")], &calendars),
        // An answer is written in the copy of the meeting there. (Declined, it goes from there.)
        "calendar.respond" if mailcraft_model::Response::parse(p::str(params, "response")?) != Some(mailcraft_model::Response::Declined) => {
            let answers = crate::cmd::calendar::answered(s, params).filter(|e| !crate::cmd::dav_answers::is_theirs(s, e));
            into(&[answers.map(|e| e.calendar)], &calendars)
        }
        "calendar.paste" => {
            let (items, target) = (super::batch(s, id, params).ok()?, named("calendar"));
            let to: Vec<Option<Id>> = items.iter().map(|i| target.or_else(|| mb.event(i.id).map(|e| e.calendar))).collect();
            into(&to, &calendars)
        }
        _ => None,
    }?;
    Some(format!("what it writes goes into {place}"))
}

/// Whether `id` is asked about as a send for what it puts where others read it ([`clause`]). Only
/// what an agent may run unasked otherwise: one that is asked about for another reason needs a send
/// besides ([`with_send`]). (What closes a message being written, `classify` asks about by who
/// wrote it.)
pub(super) fn asks(s: &Session, id: &str, params: &Value) -> bool {
    access(id) == Some(Access::Safe) && !leaves(id) && clause(s, id, params).is_some()
}

/// `more`, the classes a call classed `class` needs besides ([`super::also`]), and the send that
/// what it puts where others read it is ([`clause`]); for a Delete asked about as that send, the
/// deletion of what it deletes for good.
pub(super) fn with_send(s: &Session, id: &str, params: &Value, class: Class, mut more: Vec<Class>) -> Vec<Class> {
    if class != Class::Send && !more.contains(&Class::Send) && clause(s, id, params).is_some() {
        more.push(Class::Send);
    }
    if class == Class::Send && id == "mail.delete" && taken(params).iter().any(|m| deletes_for_good(&s.mailbox, *m)) {
        more.push(Class::Delete);
    }
    more
}

/// What a command that files mail does, in words, when it is asked about only for where the mail
/// goes ([`clause`] says where).
pub(super) fn verb_said(s: &Session, id: &str, params: &Value) -> Option<String> {
    let verb = match id {
        "mail.delete" => "delete",
        "mail.replyAndDelete" => "start a reply to, and delete,",
        "mail.archive" => "archive",
        "mail.junk" => "move to Junk E-mail",
        "mail.notJunk" => "move back from Junk E-mail",
        "mail.snooze" => "snooze",
        "mail.unsnooze" | "mail.returnDue" => "bring back from the Snoozed folder",
        "mail.cancelSend" | "compose.undoSend" => "take back out of the Outbox, unsent,",
        _ => return None,
    };
    let mut ids: Vec<Id> = filed(s, id, params).into_iter().map(|(m, _)| m).collect();
    let gone: Vec<Id> =
        if id == "mail.delete" { taken(params).into_iter().filter(|m| deletes_for_good(&s.mailbox, *m)).collect() } else { Vec::new() };
    if ids.is_empty() {
        ids = unsent(s, id, params);
    }
    if ids.is_empty() {
        return None;
    }
    let what = format!("{verb} {}", every_message_text(s, &ids));
    Some(if gone.is_empty() { what } else { format!("{what}, and permanently delete {}", messages_text(s, &gone)) })
}

/// The account in which a rule that deletes puts the mail of `from` (any account's, for a rule for
/// every one's) where others read it: the first whose Deleted Items others read.
pub(super) fn rule_bin(s: &Session, from: Option<Id>) -> Option<Id> {
    let mb = &s.mailbox;
    let read = |a: &Id| mb.folder_of_kind(*a, FolderKind::Deleted).is_some_and(|bin| others_read(mb, bin));
    mb.each_account().map(|a| a.id).filter(|a| from.is_none_or(|f| f == *a)).find(read)
}

/// What a rule for the mail of `from` does with a message it deletes, when others read Deleted Items.
pub(super) fn rule_delete_said(s: &Session, a: &Action, from: Option<Id>) -> Option<String> {
    let bin = matches!(a, Action::Delete).then(|| rule_bin(s, from)).flatten().and_then(|a| s.mailbox.folder_of_kind(a, FolderKind::Deleted))?;
    Some(format!("delete it, into a folder other people may read: {}{}", quoted(&s.mailbox.folder_path(bin)), in_archive(s, bin)))
}

// ---- the mailbox before and after ----

/// Whether undoing the last step (`redo`: redoing) puts something where others read it ([`puts`]),
/// worked out on a copy by the merge the undo itself makes.
pub(crate) fn undo_puts(s: &Session, redo: bool) -> bool {
    let Some(step) = (if redo { s.redo.last() } else { s.history.last() }) else { return false };
    let now = s.as_run_finds();
    let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, &now, s.interface_language);
    puts(&now, &back, None)
}

/// [`undo_puts`], as the undo's question says it.
pub(super) fn undo_said(s: &Session, redo: bool) -> Option<String> {
    let step = (if redo { s.redo.last() } else { s.history.last() })?;
    let ahead = s.as_run_finds();
    let (now, mut does): (&Mailbox, _) = (&ahead, Vec::new());
    let (back, _) = crate::undo::keep_in_step(step.mailbox.clone(), &step.touched, now, s.interface_language);
    let folder = files_into(now, &back).or_else(|| folders_into(now, &back));
    if let Some(folder) = folder {
        let account = back.folder(folder).map_or(0, |f| f.account);
        does.push(format!(
            "puts mail or a folder into {} of {}, a folder other people may read",
            quoted(&back.folder_path(folder)),
            address_of(s, account)
        ));
    }
    if drafts(now, &back, None) || names(now, &back) {
        does.push("changes a draft, a folder's name or the categories of mail in a shared mailbox or another user's folder, where other people see it, or puts a draft on another account's server with what it holds of this one's".to_string());
    }
    if items(now, &back) {
        does.push("writes a contact or an event into a contacts folder or a calendar other people read".to_string());
    }
    (!does.is_empty()).then(|| does.join("; it also "))
}

/// Whether `after` has something where other people read it that `before` hadn't, by whatever path:
/// mail or a folder in a folder others read, a shared mailbox's draft, a name there, a contact or
/// an event; or mail of one account on its way onto another one's server. `writing`: the draft of
/// the message being written.
pub(super) fn puts(before: &Mailbox, after: &Mailbox, writing: Option<Id>) -> bool {
    files_into(before, after).is_some()
        || mail_onto(before, after)
        || folders_into(before, after).is_some()
        || drafts(before, after, writing)
        || names(before, after)
        || items(before, after)
}

/// The first folder others read ([`others_read`]) with a message that wasn't in it in `before`:
/// moved or copied there, or put back by an undo.
fn files_into(before: &Mailbox, after: &Mailbox) -> Option<Id> {
    let theirs: HashSet<Id> = after.folders.iter().filter(|f| others_read(after, f.id)).map(|f| f.id).collect();
    if theirs.is_empty() {
        return None;
    }
    let new = |m: &&Arc<Message>| theirs.contains(&m.folder) && before.messages.get(&m.id).is_none_or(|b| b.folder != m.folder);
    after.messages.values().find(|m| new(m)).map(|m| m.folder)
}

/// Whether a message of one account waits to be made on another one's server that didn't in
/// `before`, as [`Session::undo_places`] finds one an undo brings back. (A draft is judged by what it
/// holds: [`drafts`].)
fn mail_onto(before: &Mailbox, after: &Mailbox) -> bool {
    let waits = |mb: &Mailbox| -> HashSet<(Id, Id)> {
        let place = |q: &mailcraft_model::Queued| match q {
            mailcraft_model::Queued::PlaceMessage { account, message, .. } => Some((*account, *message)),
            _ => None,
        };
        mb.queued.iter().filter_map(place).collect()
    };
    let now = waits(after);
    if now.is_empty() {
        return false;
    }
    let was = waits(before);
    now.difference(&was).any(|(to, id)| before.messages.get(id).is_some_and(|m| !m.draft && m.account != *to))
}

/// The first folder made here that goes to another place others read than it did in `before`,
/// though the messages in it stay in it: it, or one above it, was moved under a folder of theirs.
/// An empty one counts too (a rule may file mail in it later); one that has only another name on
/// the way counts when there is mail in it, which goes under that name.
fn folders_into(before: &Mailbox, after: &Mailbox) -> Option<Id> {
    let moved = |f: &&mailcraft_model::Folder| {
        let Some((there, names)) = way(after, f.id).filter(|_| f.remote.is_empty() && before.folder(f.id).is_some()) else { return false };
        match way(before, f.id) {
            Some((was, before)) if was == there => names != before && after.messages_in(f.id).next().is_some(),
            _ => true,
        }
    };
    after.folders.iter().find(moved).map(|f| f.id)
}

/// Whether `after` has a contact in a contacts folder others read whose fields a server keeps are
/// new or changed since `before`, or an event in a calendar others read that is new or changed and
/// waits to go up to its server.
fn items(before: &Mailbox, after: &Mailbox) -> bool {
    let folders: HashSet<Id> = after.contact_folders.iter().filter(|f| contacts_others_read(after, f.id)).map(|f| f.id).collect();
    let same = |b: &Arc<mailcraft_model::Contact>, c: &Arc<mailcraft_model::Contact>| {
        Arc::ptr_eq(b, c) || (b.folder == c.folder && RemoteContact::of(b) == RemoteContact::of(c))
    };
    let contacts = !folders.is_empty()
        && after.contacts.iter().any(|(id, c)| folders.contains(&c.folder) && !before.contacts.get(id).is_some_and(|b| same(b, c)));
    if contacts {
        return true;
    }
    let calendars: HashSet<Id> = after.calendars.iter().filter(|c| calendar_others_read(after, c.id)).map(|c| c.id).collect();
    !calendars.is_empty()
        && after.events.iter().any(|(id, e)| {
            calendars.contains(&e.calendar)
                && !before.events.get(id).is_some_and(|b| Arc::ptr_eq(b, e))
                && after.event_changes.iter().any(|c| c.event == *id)
        })
}

/// Whether `after` has a draft of a shared mailbox's, going up to its server, with what is
/// written in it new or changed since `before`: its members read it there; or one on its way to its
/// account's server with what another account has ([`carries_elsewhere`]).
fn drafts(before: &Mailbox, after: &Mailbox, writing: Option<Id>) -> bool {
    let shared: HashSet<Id> = after.each_account().filter(|a| a.is_shared() && after.keeps_drafts_on_server(a.id)).map(|a| a.id).collect();
    let same = |b: &Message, m: &Message| {
        (&b.subject, &b.body, &b.to, &b.cc, &b.bcc, &b.attachments) == (&m.subject, &m.body, &m.to, &m.cc, &m.bcc, &m.attachments)
    };
    // (Brought in by another account's content, or come from another account itself, moved or copied.
    // Of the message being written, saved in the account it is now from, the composer knows the first.)
    let empty = |m: &Message| m.attachments.is_empty() && m.subject.is_empty() && m.to.is_empty() && m.body == Default::default();
    let came = |id: Id, m: &Message| match before.messages.get(&id) {
        Some(b) => b.account != m.account && writing != Some(id),
        None => !empty(m) && before.messages.iter().any(|(was, b)| b.draft && writing != Some(*was) && b.account != m.account && same(b, m)),
    };
    let goes = |id: Id, m: &Message| shared.contains(&m.account) || (after.keeps_drafts_on_server(m.account) && (m.brought_in || came(id, m)));
    after.each_account().any(|a| after.keeps_drafts_on_server(a.id))
        && after
            .messages
            .iter()
            .any(|(id, m)| m.draft && !m.local_only && !before.messages.get(id).is_some_and(|b| b.account == m.account && same(b, m)) && goes(*id, m))
}

/// Whether a shared mailbox that was there in `before` has a folder with a new name, or mail whose
/// categories other people see ([`labels_read`]) has other ones: names go to its server, where its
/// members see them. (Which of its folders its mail is in, read or flagged, tells them nothing of
/// the owner's.)
fn names(before: &Mailbox, after: &Mailbox) -> bool {
    let shared: HashSet<Id> = after.each_account().filter(|a| a.is_shared() && before.account(a.id).is_some()).map(|a| a.id).collect();
    let labels: HashSet<Id> = after.folders.iter().filter(|f| !shared.contains(&f.account) && labels_read(after, f.id)).map(|f| f.id).collect();
    if shared.is_empty() && labels.is_empty() {
        return false;
    }
    let renamed = |f: &mailcraft_model::Folder| shared.contains(&f.account) && before.folder(f.id).is_none_or(|b| b.name != f.name);
    after.folders.iter().any(renamed)
        || after.messages.changes(&before.messages).into_iter().any(|(_, was, is)| {
            is.is_some_and(|m| {
                (shared.contains(&m.account) || labels.contains(&m.folder)) && was.map_or(!m.categories.is_empty(), |b| b.categories != m.categories)
            })
        })
}
