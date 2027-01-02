// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts kept in step with an account's server, both ways (#1917).
//!
//! The engine does no I/O: a host brings a [`ContactsDownload`] of one contacts folder
//! (`sync.applyContacts`, [`merge_contacts`]), asks what is to go up (`sync.contactChanges`,
//! [`contact_upload`]) and says what the server made of it (`sync.applyContactChanges`,
//! [`apply_contact_outcomes`]).
//!
//! **One note a contact.** A command that makes, changes or deletes a contact of a writable
//! folder makes the change here and then calls [`note_contact`] with what the server has of the
//! contact ([`server_copy`], read before the change). The note is worked out afresh each time,
//! from the server's copy and the contact as it is now: none → there is to make it, both → the
//! fields that differ, the server's only → to delete. So two changes before the server hears of
//! either are one, a change taken back is none, and an undo is just another such change
//! ([`after_undo`]): undone after it went up, the server is told the opposite.
//!
//! **Changed in both places.** A download merges field by field: the fields the owner changed
//! stay as they are here (and still go up), every other field is the server's. A contact the
//! server deleted that was changed here is made again (a contacts server's isn't: the owner's
//! version is kept on this computer, #209); one deleted here and still listed there is left out
//! until the deletion is through.
//!
//! **Kept only here.** What a server has no place for (another mobile number, a fourth address)
//! stays on this computer. When the server lets a place go, an entry kept here takes it and goes
//! up. Until the server has it, the contact records that it waits
//! ([`mailcraft_model::contact_sync::Waiting`], #3113), so that no read takes it for one the
//! server deleted: while that change can't be noted (no room in the queue, or a folder that may
//! only be read; [`note_waiting`] notes it as soon as it can be, whether or not the contact is read
//! again), while it waits to go up, and after the server refused it. What the server deleted goes
//! from here at once in all of these.
//!
//! **Refused for good.** The contact goes back to the server's copy (one deleted comes back, one
//! made is kept On this computer), with what was kept here still beside it, and the owner is told
//! once. What fails for now waits, longer after each failure, and is in the mailbox file, so it
//! outlives a restart.
//!
//! What only this computer keeps never goes up: whether a contact is a favourite, its keys,
//! where it was imported from ([`ContactField`] names what does).

use std::collections::{BTreeSet, HashMap, HashSet};

use mailcraft_model::contact_sync::{
    ContactChange, ContactChangeKind, ContactField, ContactFolder, ContactOp, ContactResult, ContactsUpload, ContactsUploaded, EWS_CONTACT_READER,
    LONGEST_WAIT, MAX_CONTACT_CHANGES, MAX_CONTACT_OPS, RemoteContactFolder, addresses_merged, count_edits, delta, in_their_order, keep_unsent,
    same_value, wait_after, waiting_of, with_addresses_that_came,
};
use mailcraft_model::remote::{ContactsDownload, MAX_CONTACTS, RemoteContact, clean_key};
use mailcraft_model::sync::JmapContactPlace;
use mailcraft_model::{AccountChoice, Contact, Id, Mailbox, Origin};
use serde_json::{Value, json};

use super::remote::{Merged, contact_from_remote, owner};
use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// Most outcomes taken from one answer, and most lines said about them.
const MAX_OUTCOMES: usize = 1_000;
const MAX_MESSAGES: usize = 20;
/// Longest text that names what of a refused change isn't kept.
const MAX_NAMED: usize = 300;
/// Longest text of a parameter error handed back.
const MAX_SHOWN: usize = 200;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("sync.contactChanges", "Contact Changes to Send", "Send / Receive", contact_changes_command)
            .pure()
            .params(r#"{"account": number} — what that account's server is to be told now of contacts made, changed or deleted here, oldest first: {"account", "email", "ops": [{"kind": "create"|"change"|"delete", "contact": number, "remote"?: string, "folder"?: string (the server's folder; none: the main one), "owner"?: {"mailbox": address} | {"person": address} (none: the account's own), "fields"?: ["displayName"|"first"|"middle"|"last"|"nickname"|"company"|"title"|"department"|"emails"|"phones"|"addresses"|"websites"|"birthday"|"notes"|"categories"] (only these are written), "values": RemoteContact, "knownAddresses"?: [the postal addresses the server was last known to have: one it has besides, and "values" hasn't, was added elsewhere and stays], "listEdits"?: [number, number, number] (the owner's changes of the e-mail addresses, numbers and postal addresses so far: not for the server, given back in the answer)}]} — changes of a folder that may only be read now, and a new contact the server said it made without saying its id, are held"#),
        CommandSpec::new("sync.applyContactChanges", "Apply Sent Contact Changes", "Send / Receive", apply_contact_changes_command)
            .pure()
            .params(r#"{"result": ContactsUploaded} — what a host heard from the server: {"account": number, "email"?: string, "outcomes": [{"op": ContactOp, "result": "done"|"gone"|"refused"|"denied"|"failed", "remote"?: string, "changeKey"?: string, "status"?: number, "error"?: string, "retryAfter"?: seconds}], "tokenRefused"?: bool} — answers {"done", "refused", "failed", "denied", "waiting", "messages": [string]}"#),
    ]
}

/// The contacts folder `folder` when a server keeps it: its account is in the mailbox.
pub fn home(mailbox: &Mailbox, folder: Id) -> Option<&ContactFolder> {
    mailbox.contact_folder(folder).filter(|f| mailbox.account(f.account).is_some())
}

/// Whether the contact is in a folder the account may only read: it can't be changed or deleted
/// here ([`changeable`] says why).
pub fn read_only(mailbox: &Mailbox, c: &Contact) -> bool {
    home(mailbox, c.folder).is_some_and(|f| !f.writable)
}

/// Refuse to change or delete a contact of a folder the account may only read.
pub(crate) fn changeable(mailbox: &Mailbox, c: &Contact) -> Result<(), CmdError> {
    match home(mailbox, c.folder) {
        Some(f) if !f.writable => {
            Err(failed!("The contacts folder \"{name}\" can only be read: this contact can't be changed or deleted here.", name = f.name))
        }
        _ => Ok(()),
    }
}

/// Whether a change to the contact waits to go up ("Not sent yet"). Not one that only takes away
/// what a server had of it before it was this computer's.
pub fn not_sent(mailbox: &Mailbox, contact: Id) -> bool {
    mailbox.contact_changes.iter().any(|c| c.contact == contact && c.wanted(mailbox))
}

/// Whether anything of the contact waits, its deletion too.
fn waits(mailbox: &Mailbox, contact: Id) -> bool {
    mailbox.contact_changes.iter().any(|c| c.contact == contact)
}

/// What the server has of contact `id`, as far as `mailbox` knows: the copy a waiting change
/// started from, else the contact itself when it is one of a server's; `None` when the server
/// has none (it was made here and not sent yet, or it is this computer's). What the server doesn't
/// hold of it is in that copy too: what has no place there, and what waits for one
/// ([`Contact::waiting`]).
pub(crate) fn server_copy(mailbox: &Mailbox, id: Id) -> Option<Contact> {
    match mailbox.contact_changes.iter().find(|c| c.contact == id) {
        Some(c) if c.kind == ContactChangeKind::Create => None,
        Some(c) => c.base.as_deref().cloned().or_else(|| mailbox.contact(id).cloned()),
        None => mailbox.contact(id).filter(|c| !c.origin.id.is_empty() && home(mailbox, c.folder).is_some()).cloned(),
    }
}

/// Note what the server of contact `id` is to be told, now that the contact is as it is here,
/// when the server has `server` of it ([`server_copy`] from before the change). The contact's
/// own idea of what the server calls it, and its record of what waits for a place there, are set to
/// match; an entry that waits is a change to send, unless the server refused it. Refused, with a
/// reason, when a new note would be one too many ([`MAX_CONTACT_CHANGES`]); nothing is changed then.
pub(crate) fn note_contact(mailbox: &mut Mailbox, id: Id, server: Option<Contact>) -> Result<(), CmdError> {
    let server = server.filter(|s| !s.origin.id.is_empty());
    let at = mailbox.contact_changes.iter().position(|c| c.contact == id);
    let here = mailbox.contact(id).cloned();
    // A new contact that was sent, and is gone here (undone, deleted) before its server's name for
    // it was heard: its note stays, as the record that it is not wanted. When a download shows it
    // there, it is deleted there ([`merge_contacts`]); it is never sent again. So too when it is
    // back on this computer (its move undone) and the address it was made at tells it apart.
    let back = here.as_ref().is_some_and(|c| home(mailbox, c.folder).is_none());
    if server.is_none()
        && at
            .and_then(|at| mailbox.contact_changes.get(at))
            .is_some_and(|c| c.kind == ContactChangeKind::Create && c.sent && (here.is_none() || (back && !c.place.is_empty())))
    {
        if let Ok(c) = mailbox.contact_mut(id) {
            c.origin = Origin::default();
        }
        return Ok(());
    }
    // Where it is here: on a server that may change it, on one that may not (nothing to tell),
    // or on this computer (or nowhere). A change that waits when its folder becomes one that may
    // only be read is kept (and held: [`contact_upload`] doesn't send it), not lost.
    let held = at.is_some();
    // Something was sent of it that may have arrived: the note stays until that is known, also
    // when there is nothing to tell otherwise.
    let unsure = at.and_then(|at| mailbox.contact_changes.get(at)).is_some_and(|c| c.unsure.is_some());
    let place = here.as_ref().and_then(|c| home(mailbox, c.folder)).map(|f| (f.id, f.account, f.writable || held));
    let waiting = here.as_ref().zip(server.as_ref()).map(|(c, s)| waiting_of(mailbox, c, s)).unwrap_or_default();
    let (change, origin) = match (&here, place, server) {
        (Some(_), Some((_, _, false)), _) => (None, None),
        (Some(_), Some((folder, account, true)), None) => {
            // (A contacts server had its card: it is made again.)
            let again = here
                .as_ref()
                .is_some_and(|c| !c.origin.id.is_empty() && mailbox.account(c.origin.account).is_some_and(mailcraft_model::Account::contacts_in_dav));
            let change = ContactChange { account, kind: ContactChangeKind::Create, contact: id, folder, again, ..Default::default() };
            (Some(change), Some(Origin { account, ..Default::default() }))
        }
        (Some(c), Some((folder, account, true)), Some(s)) => {
            let origin = Origin { account, id: s.origin.id.clone(), change_key: s.origin.change_key.clone(), ..Default::default() };
            let mut fields = ContactField::changed(&s, c);
            fields.extend(waiting.to_send());
            // Nothing differs from the server's copy: nothing to tell.
            let change = (!fields.is_empty() || unsure).then(|| ContactChange {
                account,
                kind: ContactChangeKind::Change,
                contact: id,
                folder,
                remote: s.origin.id.clone(),
                fields,
                base: Some(Box::new(s)),
                ..Default::default()
            });
            (change, Some(origin))
        }
        // Gone from here, or kept on this computer now: the server is to delete its copy, when
        // its account is still here.
        (_, None, Some(s)) if home(mailbox, s.folder).is_some() => {
            let change = ContactChange {
                account: s.origin.account,
                kind: ContactChangeKind::Delete,
                contact: id,
                folder: s.folder,
                remote: s.origin.id.clone(),
                base: Some(Box::new(s)),
                ..Default::default()
            };
            (Some(change), None)
        }
        _ => (None, None),
    };
    put_note(mailbox, at, change)?;
    if let Ok(c) = mailbox.contact_mut(id) {
        c.waiting = waiting;
        match origin {
            Some(origin) => c.origin = origin,
            // One kept on this computer has no server.
            None if place.is_none() && c.origin.is_remote() => c.origin = Origin::default(),
            None => {}
        }
    }
    Ok(())
}

/// Whether one more note may be kept ([`MAX_CONTACT_CHANGES`]).
fn has_room(mailbox: &Mailbox) -> bool {
    mailbox.contact_changes.len() < MAX_CONTACT_CHANGES
}

/// Note what waits here for a place on its server (#3113) and has no note yet, as far as the
/// folder may be changed and there is room: a contact its server doesn't change may never be read
/// again, so this is done whenever a folder was read, or answers may have made room.
fn note_waiting(mailbox: &mut Mailbox) {
    let noted: HashSet<Id> = mailbox.contact_changes.iter().map(|c| c.contact).collect();
    let waits = |c: &&Contact| {
        !c.waiting.is_empty() && !c.waiting.to_send().is_empty() && !noted.contains(&c.id) && home(mailbox, c.folder).is_some_and(|f| f.writable)
    };
    let room = MAX_CONTACT_CHANGES.saturating_sub(mailbox.contact_changes.len());
    let due: Vec<Contact> = mailbox.contacts.values().map(|c| c.as_ref()).filter(waits).take(room).cloned().collect();
    for contact in due {
        let _ = note_contact(mailbox, contact.id, Some(contact));
    }
}

/// Put `change` where the note at `at` was (or none).
fn put_note(mailbox: &mut Mailbox, at: Option<usize>, change: Option<ContactChange>) -> Result<(), CmdError> {
    match (at, change) {
        (Some(at), Some(mut change)) => {
            if let Some(old) = mailbox.contact_changes.get_mut(at) {
                // Something new to say: it doesn't wait out what the last try earned, but a
                // refusal of the permission once is remembered, and so is whether it was sent
                // (and, for a new one, what was sent and whether the server made it already).
                change.unsure = old.unsure.take();
                if old.kind == change.kind {
                    (change.attempts, change.denied, change.sent) = (old.attempts, old.denied, old.sent);
                    if change.kind == ContactChangeKind::Create {
                        (change.unconfirmed, change.tried) = (old.unconfirmed, old.tried);
                        change.base = old.base.take();
                        change.again |= old.again;
                        change.moved |= old.moved;
                        if change.folder == old.folder && !old.place.is_empty() {
                            change.place = std::mem::take(&mut old.place);
                        }
                    }
                }
                *old = change;
            }
        }
        (Some(at), None) => {
            mailbox.contact_changes.remove(at);
        }
        (None, Some(change)) => {
            if !has_room(mailbox) {
                return Err(fail("Too many contact changes are waiting to be sent to the server. Let Send/Receive get them through first."));
            }
            mailbox.contact_changes.push(change);
        }
        (None, None) => {}
    }
    Ok(())
}

/// After an undo or a redo (`mailbox`, from the mailbox that was `now`): the contacts the step
/// touched are as the step had them, and what their servers are told is worked out again from
/// what the servers have now (so an undo after a change went up sends the opposite). Every other
/// contact's note, and the folders, are as `now` has them.
///
/// A contact whose change can't be noted for want of room, or that is (or was) in a folder that
/// may only be read now with nothing waiting for it, isn't undone: it stays as `now` has it, so
/// nothing is undone here that its server isn't told of (a deletion included). How many weren't,
/// for want of room and for a folder that may only be read.
pub(crate) fn after_undo(mailbox: &mut Mailbox, now: &Mailbox, touched: &crate::undo::Touched) -> (usize, usize) {
    mailbox.contact_folders.clone_from(&now.contact_folders);
    // (Those of a contacts server may only be read at once where the undo took the owner's yes to it
    // away, [`crate::undo::dav_sending_stays`].)
    let no_yes = |a: &mailcraft_model::Account| a.contacts_in_dav() && a.dav.as_ref().is_some_and(|d| d.send_contacts != Some(true));
    let shut: Vec<Id> = mailbox.account_rows().iter().map(|r| r.account()).filter(|a| no_yes(a)).map(|a| a.id).collect();
    for folder in mailbox.contact_folders.iter_mut().filter(|f| shut.contains(&f.account)) {
        folder.writable = false;
    }
    // (The touched contacts' notes stay where they are and are worked out again in place, so
    // what was sent of them is remembered.)
    mailbox.contact_changes.clone_from(&now.contact_changes);
    let (mut no_room, mut read_only_kept) = (0, 0);
    let keep = |mailbox: &mut Mailbox, id: Id| match now.contacts.get(&id) {
        Some(c) => {
            mailbox.contacts.insert(id, c.clone());
        }
        None => {
            mailbox.contacts.remove(&id);
        }
    };
    for id in touched.changed_contacts() {
        // Of a contact the step changed, only the fields it changed go back: what a server
        // changed since in the others, and the server's key for it, stay as they are now.
        if let (Some(fields), Some(cur)) = (touched.contact_fields(*id), now.contact(*id))
            && let Ok(c) = mailbox.contact_mut(*id)
        {
            for field in ContactField::ALL.into_iter().filter(|f| !fields.contains(f)) {
                field.copy(cur, c);
            }
            // One the step moved goes back where it was (no server had it:
            // [`super::contacts_move`]). Any other stays where it is now, also when a refusal or
            // a move back put it elsewhere since, outside any step.
            if !touched.moved_contact(*id) {
                (c.origin, c.folder, c.moved_from, c.unlisted) = (cur.origin.clone(), cur.folder, cur.moved_from, cur.unlisted);
            }
            count_edits(cur, c);
        }
        // One the step only changed, which its contacts server deleted since (outside any step), stays
        // deleted: it isn't made there again for an undo. What the owner had written is kept apart.
        let in_dav = |c: &Contact| mailbox.account(c.origin.account).is_some_and(mailcraft_model::Account::contacts_in_dav);
        if touched.contact_fields(*id).is_some() && now.contact(*id).is_none() && mailbox.contact(*id).is_some_and(in_dav) {
            keep(mailbox, *id);
            continue;
        }
        // In a folder that may only be read now, with nothing waiting for it (which would be
        // held, as any change there is): its server can't be told, so it stays as it is now.
        let shut = |m: &Mailbox| m.contact(*id).is_some_and(|c| read_only(m, c));
        let differs = match (mailbox.contact(*id), now.contact(*id)) {
            (Some(a), Some(b)) => !ContactField::changed(b, a).is_empty(),
            (a, b) => a.is_some() != b.is_some(),
        };
        if differs && (shut(mailbox) || shut(now)) && !waits(now, *id) {
            keep(mailbox, *id);
            read_only_kept += 1;
        } else if note_contact(mailbox, *id, server_copy(now, *id)).is_err() {
            // No room to tell its server: this contact stays as it is now (with what waits for
            // it already), rather than undone here and not there.
            keep(mailbox, *id);
            no_room += 1;
        }
    }
    // A contact a move took away, back and to be made on its server again: the one the move made,
    // taken away now, is deleted from its server only once that is done, as the move held its own
    // deletion (#1144). So too when its deletion was waiting, and so may be on its way: an answer
    // that it was deleted makes it again ([`apply_contact_outcomes`]), and the link holds this one's
    // deletion till then.
    // lean: this holds once the answer is in. Before it, the hold rests on the jobs' turns
    // (`sync_driver::jobs::Busy`): a Graph calendar job doesn't start while an IMAP, Exchange or
    // JMAP run is at work, but a JMAP run can start while a calendar job is in flight. So with the
    // source's deletion on its way to Microsoft, a JMAP account's run can send this one's deletion
    // first; should the source then not be made again, it is kept on this computer only (a refused
    // Create keeps it there: [`give_up`]), never lost. Upgrade: hold this one's deletion until the
    // source's account has answered once after the undo.
    for id in touched.changed_contacts() {
        let Some(from) = now.contact(*id).filter(|_| mailbox.contact(*id).is_none()).map(|c| c.moved_from).filter(|f| *f != 0) else { continue };
        let creating = mailbox.contact_changes.iter().any(|n| n.contact == from && n.kind == ContactChangeKind::Create)
            || now.contact_changes.iter().any(|n| n.contact == from && n.kind == ContactChangeKind::Delete);
        if creating && let Ok(c) = mailbox.contact_mut(from) {
            c.moved_from = *id;
        }
    }
    (no_room, read_only_kept)
}

/// The folder a new contact goes into when the command doesn't say (C8), without making
/// anything: the folder the list shows alone, when a contact can go there; else with one account
/// that keeps contacts, its main folder; with more, the account the list shows (On this computer
/// when it shows that), else the folder last used, while its account still keeps contacts, else
/// that of the first account down the folder pane that has one to write to. `Err(account)` is
/// that account's main folder, not made yet.
pub fn default_contact_folder(s: &Session) -> Result<Id, Id> {
    let usable = |f: Id| f == 0 || home(&s.mailbox, f).is_some_and(|f| f.writable);
    if let Some(folder) = super::people::shown_folder(s).filter(|f| usable(*f)) {
        return Ok(folder);
    }
    let accounts = super::people::contact_accounts(&s.mailbox);
    // The account's folder to write to, or that it is still to be made; none when all it has may
    // only be read.
    let place = |account: Id| {
        // A contacts server (CardDAV) has no main address book: the first by name that may be written.
        if s.mailbox.account(account).is_some_and(mailcraft_model::Account::contacts_in_dav) {
            let books = s.mailbox.contact_folders.iter().filter(|f| f.account == account && f.writable);
            return books.min_by_key(|f| (f.name.to_lowercase(), f.id)).map(|f| Ok(f.id));
        }
        match s.mailbox.main_contact_folder(account) {
            Some(main) => usable(main).then_some(Ok(main)),
            None => Some(Err(account)),
        }
    };
    match (accounts.as_slice(), super::people::shown_account(s)) {
        ([one], _) => place(*one).unwrap_or(Ok(0)),
        (_, AccountChoice::Account(shown)) => place(shown).unwrap_or(Ok(0)),
        ([], _) | (_, AccountChoice::Here) => Ok(0),
        _ => match s.mailbox.contact_place.filter(|f| *f == 0 || home(&s.mailbox, *f).is_some_and(|f| f.writable && accounts.contains(&f.account))) {
            Some(last) => Ok(last),
            None => accounts.iter().find_map(|a| place(*a)).unwrap_or(Ok(0)),
        },
    }
}

/// The folder a new contact goes into: `"folder"` says it (0: On this computer; one that may
/// only be read is refused), else [`default_contact_folder`], made when it isn't yet.
pub(crate) fn new_contact_folder(s: &mut Session, v: &Value) -> Result<Id, CmdError> {
    if v.get("folder").is_some_and(|f| !f.is_null()) {
        let id = p::u64(v, "folder").ok_or_else(|| bad("`folder` is a contacts folder's id, or 0 for On this computer"))?;
        if id == 0 {
            return Ok(0);
        }
        let f = home(&s.mailbox, id).ok_or_else(|| failed!("no contacts folder with id {id}", id))?;
        if !f.writable {
            return Err(failed!("The contacts folder \"{name}\" can only be read: a new contact can't be put there.", name = f.name));
        }
        return Ok(id);
    }
    match default_contact_folder(s) {
        Ok(folder) => Ok(folder),
        Err(account) => s.mailbox.ensure_main_contact_folder(account).ok_or_else(|| fail("this account has too many contacts folders")),
    }
}

/// What only this computer keeps of a contact stays as `old` has it when the server's copy comes
/// in: its id, whether it is a favourite, its keys, where it was imported from, its vCard UID,
/// and its categories when the server didn't say.
fn keep_local(fresh: &mut Contact, old: &Contact, categories: bool) {
    fresh.id = old.id;
    fresh.favorite = old.favorite;
    fresh.keys.clone_from(&old.keys);
    // A server is neither asked for a contact's picture nor sent it yet: the one here stays.
    fresh.picture.clone_from(&old.picture);
    fresh.uid.clone_from(&old.uid);
    fresh.imported.clone_from(&old.imported);
    fresh.imported_from.clone_from(&old.imported_from);
    fresh.moved_from = old.moved_from;
    fresh.list_edits = old.list_edits;
    // And whether an agent made it, which the owner hasn't confirmed (#891): the server's word
    // doesn't, and a change of it mustn't make the contact trusted for pictures.
    fresh.by_agent = old.by_agent;
    fresh.owner_addresses.clone_from(&old.owner_addresses);
    fresh.doubted.clone_from(&old.doubted);
    if categories {
        fresh.categories.clone_from(&old.categories);
    }
}

/// The folder a download is of, made or brought up to date here, and whether that changed the
/// mailbox. Nothing is changed when this fails.
fn take_folder(mailbox: &mut Mailbox, account: Id, listed: Option<&RemoteContactFolder>) -> Result<(Id, bool), CmdError> {
    let too_many = || fail("this account has too many contacts folders");
    let Some(listed) = listed else {
        let had = mailbox.main_contact_folder(account).is_some();
        return Ok((mailbox.ensure_main_contact_folder(account).ok_or_else(too_many)?, !had));
    };
    let folder = ContactFolder {
        account,
        remote: listed.id.clone(),
        name: listed.name.clone(),
        owner: listed.owner.clone(),
        writable: listed.writable,
        ..Default::default()
    }
    .tidied()
    .ok_or_else(|| bad("the contacts folder's id can't be read, or its owner isn't an e-mail address"))?;
    let parent = clean_key(&listed.parent);
    let parent = if parent.is_empty() { 0 } else { mailbox.contact_folder_named(account, &folder.owner, &parent).unwrap_or(0) };
    match mailbox.contact_folder_named(account, &folder.owner, &folder.remote) {
        Some(id) => {
            let mut changed = false;
            if let Some(f) = mailbox.contact_folders.iter_mut().find(|f| f.id == id)
                && (f.name != folder.name || f.writable != folder.writable || f.parent != parent)
            {
                (f.name, f.writable, f.parent) = (folder.name, folder.writable, parent);
                changed = true;
            }
            Ok((id, changed))
        }
        None => Ok((mailbox.add_contact_folder(ContactFolder { parent, ..folder }).ok_or_else(too_many)?, true)),
    }
}

/// The folder `listed` is here ([`take_folder`]), if it is; `None` for the account's main one.
pub(super) fn folder_of(mailbox: &Mailbox, account: Id, listed: Option<&RemoteContactFolder>) -> Option<Id> {
    match listed {
        Some(listed) => mailbox.contact_folder_named(account, &listed.owner, &clean_key(&listed.id)),
        None => mailbox.main_contact_folder(account),
    }
}

/// Two contacts are the same person for taking in one made here whose answer was lost.
fn same_person(a: &Contact, b: &Contact) -> bool {
    a.name() == b.name() && a.primary_email() == b.primary_email()
}

/// Whether `theirs`, as the server gives it, is the same person as `sent`, what it was sent. An
/// Exchange server gives the e-mail addresses in the order of its own keys, so another than the
/// first sent may come first: there, all it was sent have to be the same (#2302), as one address
/// may be two people's.
fn same_as_sent(sent: &Contact, theirs: &Contact, ews: bool) -> bool {
    // (The first address stands for the name of somebody with none: not the same one there.)
    let name = |c: &Contact| Contact { emails: Vec::new(), ..c.clone() }.name();
    same_person(sent, theirs) || ews && name(sent) == name(theirs) && mailcraft_model::contact_sync::same_ews_emails(sent, theirs)
}

/// A new contact here that was sent and whose answer may have been lost, matching `fresh`:
/// matched against what was sent (the owner may have changed it since). One whose address was
/// chosen here is the one at that address, and no other.
fn twin(mailbox: &Mailbox, account: Id, folder: Id, fresh: &Contact, ews: bool) -> Option<Id> {
    mailbox
        .contact_changes
        .iter()
        .filter(|c| c.account == account && c.kind == ContactChangeKind::Create && c.folder == folder && (c.sent || !c.place.is_empty()))
        .filter(|c| {
            if !c.place.is_empty() {
                return c.place == fresh.origin.id;
            }
            c.base.as_deref().or_else(|| mailbox.contact(c.contact)).is_some_and(|sent| same_as_sent(sent, fresh, ews))
        })
        // One still here first: rather taken in than deleted there when it can't be told which.
        .min_by_key(|c| !c.wanted(mailbox))
        .map(|c| c.contact)
}

/// What was sent of contact `id` and may have arrived is known now.
fn settled(mailbox: &mut Mailbox, id: Id) {
    if let Some(note) = mailbox.contact_changes.iter_mut().find(|c| c.contact == id) {
        note.unsure = None;
    }
}

/// A new contact, here as `here`, turns out to be on the server as `theirs`: what wasn't changed
/// here since it was sent is the server's, and so is what somebody else changed there since
/// ([`changed_on_both`]).
fn take_made(mailbox: &mut Mailbox, merged: &mut Merged, here: &Contact, theirs: &Contact) {
    let note = mailbox.contact_changes.iter().find(|c| c.contact == here.id);
    let note = note.filter(|c| c.unsure.as_deref().is_some_and(|u| u.sent.is_some()));
    if let Some((mut fields, there)) = note.map(|c| (c.stands(here, theirs).0, changed_on_both(c, here, theirs))) {
        if !there.is_disjoint(&fields) {
            kept_beside(mailbox, merged, here);
            fields.retain(|f| !there.contains(f));
        }
        if let Ok(c) = mailbox.contact_mut(here.id) {
            *c = ContactField::merged(here, theirs, &fields);
        }
    }
    settled(mailbox, here.id);
}

/// The owner's change to `c` was sent, its answer lost, and the server has something else: said.
fn changed_there(merged: &mut Merged, c: &Contact) {
    let name = called(Some(c));
    if merged.messages.len() < MAX_MESSAGES {
        merged.messages.push(said!("{name} was changed on the server as well as here: it is as the server has it.", name).to_string());
    }
}

/// The fields of a contact on a contacts server that the owner changed (`here`) and somebody else
/// changed there since (`theirs`), another way: neither what the change was made on nor what was
/// sent of it. (A card's addresses have no key to merge them by: the list is one field.)
fn changed_on_both(note: &ContactChange, here: &Contact, theirs: &Contact) -> BTreeSet<ContactField> {
    // (Of a new one, what was sent of it is all the server can have had from here.)
    let base = note.base.as_deref().filter(|_| note.kind == ContactChangeKind::Change);
    let sent = note.unsure.as_deref().and_then(|u| u.card.as_deref());
    if base.is_none() && sent.is_none() {
        return BTreeSet::new();
    }
    let news = |f: &ContactField, known: Option<&Contact>| known.is_none_or(|known| f.differs(known, theirs));
    let both = |f: &ContactField| news(f, base) && news(f, sent) && f.differs(here, theirs);
    ContactField::ALL.into_iter().filter(both).collect()
}

/// The contact `c` as the owner has it stays, as a contact of its own on this computer, as its
/// server keeps another version of it (#209); and the owner is told.
fn kept_beside(mailbox: &mut Mailbox, merged: &mut Merged, c: &Contact) {
    let name = called(Some(c));
    keep_copy(mailbox, c);
    if merged.messages.len() < MAX_MESSAGES {
        merged.messages.push(
            said!("{name} was changed on the server as well as here: it is as the server has it, and your version is kept as a contact on this computer.", name)
                .to_string(),
        );
    }
}

/// A contact of its own on this computer that says what `c` does.
pub(super) fn keep_copy(mailbox: &mut Mailbox, c: &Contact) {
    mailbox.add_contact(Contact {
        id: 0,
        folder: 0,
        origin: Origin::default(),
        moved_from: 0,
        unlisted: 0,
        waiting: Default::default(),
        favorite: false,
        uid: String::new(),
        imported: String::new(),
        imported_from: String::new(),
        ..c.clone()
    });
}

/// The server took the card of contact `id` and has none of it: made again it could be there twice
/// (a server may keep it under another address), so it is kept on this computer (one moved there
/// goes back), and that is said.
pub(super) fn kept_from(mailbox: &mut Mailbox, id: Id) -> Vec<String> {
    let mut applied = ContactsApplied::default();
    let at = mailbox.contact_changes.iter().position(|c| c.contact == id);
    let mut error = "the server took its card, and has none of it".to_string();
    if let Some(note) = at.and_then(|at| mailbox.contact_changes.get_mut(at)) {
        note.kind = ContactChangeKind::Create;
        if note.unsure.as_deref().is_some_and(|u| u.back) {
            // (A move from there that was refused.)
            error = "its card is gone from there".to_string();
        }
    }
    give_up(mailbox, at, &mailcraft_model::contact_sync::ContactOutcome { error, ..Default::default() }, &mut applied);
    applied.messages
}

/// The server said it made contact `id` and doesn't have it: it is kept on this computer. What
/// the owner is told.
fn keep_unlisted(mailbox: &mut Mailbox, id: Id, folder: &str) -> Option<String> {
    let name = called(mailbox.contact(id));
    let c = mailbox.contact_mut(id).ok()?;
    (c.folder, c.origin, c.moved_from, c.unlisted, c.waiting) = (0, Origin::default(), 0, 0, Default::default());
    Some(said!("The server said it added {name} to {folder}, but doesn't have it: it is kept on this computer.", name, folder).to_string())
}

/// The retry state of a note: kept when a download leaves what it says as it was.
fn retry_state(change: &ContactChange) -> (u32, i64, bool, String) {
    (change.attempts, change.next_try, change.denied, change.error.clone())
}

/// Merge one contacts folder's contacts as a server has them into the mailbox (see the module).
///
/// - A contact the account's server calls by an id the mailbox has is brought up to date (field
///   by field when a change to it waits); one it doesn't have is added, or is a contact made here
///   whose answer was lost.
/// - A contact the download says is gone (`gone`, or not listed in a complete download of its
///   folder) goes, unless it was changed here: then it is made again (a contacts server's is not: the owner's version is kept on this computer).
/// - Contacts of other folders, of other accounts and of this computer are not looked at. Doing
///   it twice changes nothing the second time. Nothing is changed when this returns an error.
pub fn merge_contacts(mailbox: &mut Mailbox, download: &ContactsDownload) -> Result<Merged, CmdError> {
    let owner = owner(mailbox, download.account, &download.email)?;
    // (Microsoft Graph keeps only so many of a contact's addresses and numbers.)
    let (account, graph, ews, owner_in_dav) = (owner.id, owner.contacts_in_graph(), owner.contacts_in_ews(), owner.contacts_in_dav());
    let (folder, folder_changed) = take_folder(mailbox, account, download.folder.as_ref())?;
    let mut merged = Merged { checked: folder_changed, ..Merged::default() };
    let queue = mailbox.contact_changes.clone();
    // (More than may be taken in: only a part is, so the download is no whole list, and where its
    // list of changes was read up to isn't kept.)
    let whole = download.contacts.len() <= MAX_CONTACTS;
    let mut known: HashMap<String, Id> = HashMap::new();
    let mut extra: Vec<Id> = Vec::new();
    // (Only this folder's: what another folder of the account lists, or says is gone, is not this one's.)
    for c in mailbox.contacts.values().filter(|c| c.origin.account == account && !c.origin.id.is_empty() && c.folder == folder) {
        // (Of two under one id, the older is the one made here, with what only it has.)
        if *known.entry(c.origin.id.clone()).or_insert(c.id) != c.id {
            extra.push(c.id);
        }
    }
    // Deleted here and not told yet: still listed there, and not brought back. (With the version
    // that was deleted.)
    let deleting: HashMap<String, Contact> = mailbox
        .contact_changes
        .iter()
        .filter(|c| c.folder == folder && c.kind == ContactChangeKind::Delete)
        .map(|c| (c.remote.clone(), c.base.as_deref().cloned().unwrap_or_default()))
        .collect();
    // (An Exchange server's folder not read whole since what read it is kept, after #2302.)
    let unread = mailbox.contact_folder(folder).is_none_or(|f| f.read_as == 0);
    // Whether the server's version of a contact deleted here isn't the one that was deleted. Its
    // mark alone doesn't say: after a change of the owner's went up, what was deleted has the mark
    // of the answer and only what was sent, not what another device changed before; and a JMAP
    // server gives a contact no mark (#3394).
    let is_newer = |deleted: &Contact, fresh: &Contact, categories_said: bool| {
        if deleted.origin.change_key != fresh.origin.change_key {
            return true;
        }
        let mut there = fresh.clone();
        if !categories_said {
            there.categories.clone_from(&deleted.categories);
        }
        if ews && deleted.display_name.is_empty() && there.display_name == mailcraft_model::full_name(&there.first, &there.middle, &there.last) {
            there.display_name.clear();
        }
        if graph {
            mailcraft_model::contact_sync::keep_graph_overflow(&mut there, deleted);
        } else if ews {
            mailcraft_model::contact_sync::keep_ews_overflow(&mut there, deleted, unread);
        }
        !ContactField::changed(deleted, &there).is_empty()
    };
    let mut newer_passed_over = false;
    let mut seen: HashSet<String> = HashSet::new();
    // (The ids taken in for merging, kept apart from the ids seen: a row with nothing to show
    // still says the id stands — `seen` guards a pending Delete from the whole-list sweep — but
    // it reserves nothing, so a later row that names the same id can still bring the card in
    // (#1270 review round 40).)
    let mut accepted: HashSet<String> = HashSet::new();
    for remote in download.contacts.iter().take(MAX_CONTACTS) {
        let mut remote = remote.clone();
        remote.tidy();
        let mut fresh = contact_from_remote(&remote);
        if remote.id.is_empty() {
            merged.skipped += 1;
            continue;
        }
        // Somebody with no name, company or address would be an empty line in the list — yet
        // the server answered this id with a body, so the id is known to stand: for a Delete
        // queued here it joins `seen`, or a whole list would drop the Delete without the server
        // ever having been told (#1270 review round 37). Nothing else: a card shown here whose
        // server copy lost every name goes with the whole list's sweep, as before, rather than
        // keep showing what the server no longer says (CodeRabbit on #3093). It reserves no
        // merge slot, so a later row that names the id is no duplicate of it (#1270 review
        // round 40).
        if fresh.name().is_empty() {
            // (A newer version of it is passed over here too, below. With so little said of it, its
            // mark tells; a server that gives none says it now has no name.)
            if let Some(deleted) = deleting.get(&remote.id) {
                newer_passed_over |= remote.change_key.is_empty() || deleted.origin.change_key != remote.change_key;
                seen.insert(remote.id.clone());
            }
            merged.skipped += 1;
            continue;
        }
        if !accepted.insert(remote.id.clone()) {
            merged.skipped += 1;
            continue;
        }
        seen.insert(remote.id.clone());
        if let Some(deleted) = deleting.get(&remote.id) {
            newer_passed_over |= is_newer(deleted, &fresh, remote.categories.is_some());
            merged.unchanged += 1;
            continue;
        }
        fresh.origin.account = account;
        fresh.folder = folder;
        // (An Exchange server is given the full name of one made here with name parts alone, and
        // says it back (#2747): no name the owner gave it.)
        if ews && fresh.display_name == mailcraft_model::full_name(&fresh.first, &fresh.middle, &fresh.last) {
            let here = known.get(&remote.id).copied().or_else(|| twin(mailbox, account, folder, &fresh, ews));
            if here.and_then(|id| mailbox.contact(id)).is_some_and(|c| c.display_name.is_empty()) {
                fresh.display_name.clear();
            }
        }
        match known.get(&remote.id).and_then(|id| mailbox.contact(*id)).cloned() {
            Some(old) => {
                let waiting = mailbox.contact_changes.iter().find(|c| c.contact == old.id);
                // (What was sent of it and may have arrived is settled by this.)
                let mut mine = waiting.map(|c| c.stands(&old, &fresh));
                // (On a contacts server, a field changed there too since the owner saw it is never
                // written over: it is the server's, and the owner's version stays as a contact of its own.)
                if owner_in_dav && let (Some((fields, told)), Some(note)) = (mine.as_mut(), waiting) {
                    let there = changed_on_both(note, &old, &fresh);
                    *told |= !there.is_disjoint(fields);
                    fields.retain(|f| !there.contains(f));
                }
                let both = mine.as_ref().is_some_and(|(_, told)| *told);
                if both && !owner_in_dav {
                    changed_there(&mut merged, &old);
                }
                let base = waiting.and_then(|c| c.base.as_deref());
                // (A list that is to go up only for an entry that waits is not the owner's: the
                // server's is taken, or an entry it deleted since would go back up with it.)
                let owners = |f: &ContactField| !old.waiting.has(*f) || base.is_none_or(|b| f.differs(b, &old));
                let mine = mine.map(|(fields, _)| fields.into_iter().filter(owners).collect::<BTreeSet<_>>());
                // The server's copy: a server that didn't say what its categories are has those
                // it had.
                let had = base.map_or(&old.categories, |base| &base.categories).clone();
                keep_local(&mut fresh, &old, false);
                if remote.categories.is_none() {
                    fresh.categories = had;
                }
                // What Graph or EWS has no place for (a fourth address, another mobile number)
                // stays here; one of those with a place now waits for it (#3113). Told from the
                // contact as it was before what the owner changed since.
                if graph {
                    mailcraft_model::contact_sync::keep_graph_overflow(&mut fresh, base.unwrap_or(&old));
                } else if ews {
                    mailcraft_model::contact_sync::keep_ews_overflow(&mut fresh, base.unwrap_or(&old), unread);
                }
                let new = match &mine {
                    Some(fields) => {
                        let mut new = ContactField::merged(&old, &fresh, fields);
                        if let Some(base) = waiting.and_then(|c| c.base.as_deref()) {
                            // (After a lost answer the server's order may be one sent from here: the
                            // owner's stands.)
                            let sure = waiting.is_some_and(|c| c.unsure.is_none());
                            if fields.contains(&ContactField::Addresses) {
                                let merged = if sure { addresses_merged } else { with_addresses_that_came };
                                new.addresses = merged(&old.addresses, &base.addresses, &fresh.addresses);
                            }
                            // (Where they aren't the owner's, they are the server's, in its order.)
                            if sure {
                                in_their_order(&mut new.emails, &base.emails, &fresh.emails, same_value);
                                in_their_order(&mut new.phones, &base.phones, &fresh.phones, same_value);
                            }
                        }
                        new
                    }
                    None => fresh.clone(),
                };
                if both && owner_in_dav {
                    kept_beside(mailbox, &mut merged, &old);
                }
                if new == old {
                    merged.unchanged += 1;
                } else if let Ok(c) = mailbox.contact_mut(old.id) {
                    *c = new;
                    merged.updated += 1;
                }
                if mine.is_some() {
                    let before = mailbox.contact_changes.iter().find(|c| c.contact == old.id).cloned();
                    settled(mailbox, old.id);
                    // (The note is there already: there is room for it.)
                    let _ = note_contact(mailbox, old.id, Some(fresh));
                    // The same note against the same copy of the server's: it waits out what its
                    // last try earned.
                    if let Some(before) = before
                        && let Some(after) = mailbox.contact_changes.iter_mut().find(|c| c.contact == old.id)
                        && before.unsure.is_none()
                        && (after.kind, &after.fields, &after.remote) == (before.kind, &before.fields, &before.remote)
                        && let (Some(a), Some(b)) = (after.base.as_deref(), before.base.as_deref())
                        && ContactField::changed(a, b).is_empty()
                        && a.origin.change_key == b.origin.change_key
                    {
                        (after.attempts, after.next_try, after.denied, after.error) = retry_state(&before);
                    }
                }
            }
            None => match twin(mailbox, account, folder, &fresh, ews).inspect(|twin| {
                // A server that didn't say what its categories are has those that were sent.
                if remote.categories.is_none() {
                    let sent = mailbox
                        .contact_changes
                        .iter()
                        .find(|c| c.contact == *twin)
                        .and_then(|c| c.base.as_deref())
                        .or_else(|| mailbox.contact(*twin));
                    fresh.categories = sent.map(|c| c.categories.clone()).unwrap_or_default();
                }
            }) {
                // Made there, and no longer wanted here: it is deleted there.
                Some(twin) if mailbox.contact(twin).is_none_or(|c| c.folder != folder) => {
                    if let Some(note) = mailbox.contact_changes.iter_mut().find(|c| c.contact == twin) {
                        // (A contacts server's is deleted once its card was looked at, as somebody
                        // may have changed it since it was sent: with no version of it said yet.)
                        let unsure = note.unsure.take().map(|u| Box::new(mailcraft_model::contact_sync::Unsure { arrived: true, ..*u }));
                        if unsure.is_some() {
                            fresh.origin.change_key.clear();
                        }
                        fresh.id = twin;
                        *note = ContactChange {
                            unsure,
                            account,
                            kind: ContactChangeKind::Delete,
                            contact: twin,
                            folder,
                            remote: remote.id.clone(),
                            base: Some(Box::new(fresh)),
                            ..Default::default()
                        };
                    }
                    merged.skipped += 1;
                }
                Some(twin) => {
                    match mailbox.contact(twin).cloned() {
                        Some(here) if graph => mailcraft_model::contact_sync::keep_graph_overflow(&mut fresh, &here),
                        Some(here) if ews => mailcraft_model::contact_sync::keep_ews_overflow(&mut fresh, &here, unread),
                        Some(here) if owner_in_dav => {
                            keep_local(&mut fresh, &here, false);
                            take_made(mailbox, &mut merged, &here, &fresh);
                        }
                        _ => {}
                    }
                    let _ = note_contact(mailbox, twin, Some(fresh));
                    merged.updated += 1;
                }
                None => {
                    mailbox.add_contact(fresh);
                    merged.added += 1;
                }
            },
        }
    }
    // What the server no longer has.
    let mut gone: HashSet<String> = download.gone.iter().map(|id| clean_key(id)).filter(|id| !id.is_empty() && !seen.contains(id)).collect();
    if download.complete && whole {
        // A new contact the server said it made without saying its name, and which a whole list
        // read after that answer (by this computer's clock) doesn't show: it wasn't made after
        // all, and goes up again. A list not said to be read after it says nothing about it.
        let read = download.read_at;
        for c in mailbox
            .contact_changes
            .iter_mut()
            .filter(|c| c.folder == folder && c.kind == ContactChangeKind::Create && c.unconfirmed != 0 && read > c.unconfirmed)
        {
            c.unconfirmed = 0;
        }
        // One no longer wanted here that such a list, read after it was last tried, doesn't show
        // either: nothing left to do.
        let contacts = &mailbox.contacts;
        mailbox.contact_changes.retain(|c| {
            let wanted = contacts.get(&c.contact).is_some_and(|x| x.folder == folder);
            let unwanted = c.folder == folder && c.kind == ContactChangeKind::Create && c.sent && !wanted;
            !(unwanted && c.unconfirmed == 0 && read > c.tried)
        });
        let listed_here = |id: &Id| mailbox.contact(*id).is_some_and(|c| c.folder == folder);
        gone.extend(known.iter().filter(|(remote, id)| !seen.contains(*remote) && listed_here(id)).map(|(remote, _)| remote.clone()));
        gone.extend(mailbox.contact_changes.iter().filter(|c| c.folder == folder && c.kind == ContactChangeKind::Delete).map(|c| c.remote.clone()));
        gone.retain(|remote| !seen.contains(remote));
        // (A second contact here under an id the server has once.)
        let twice: Vec<Id> = extra.into_iter().filter(|id| listed_here(id)).collect();
        for id in twice {
            if mailbox.remove_contact(id).is_ok() {
                merged.removed += 1;
            }
        }
    }
    for remote in gone {
        // A deletion made here that the server has had (or another device made).
        mailbox.contact_changes.retain(|c| !(c.folder == folder && c.kind == ContactChangeKind::Delete && c.remote == remote));
        let Some(id) = known.get(&remote).copied() else { continue };
        // The server said it made this one, and no list has had it since (#2747): not deleted
        // there. A list read before that answer says nothing about it.
        if let Some(made) = mailbox.contact(id).map(|c| c.unlisted).filter(|at| *at != 0) {
            if download.read_at > made {
                mailbox.contact_changes.retain(|c| c.contact != id);
                let name = mailbox.contact_folder(folder).map(|f| f.name.clone()).unwrap_or_default();
                let line = keep_unlisted(mailbox, id, &name);
                merged.messages.extend(line.filter(|_| merged.messages.len() < MAX_MESSAGES));
                merged.updated += 1;
            }
            continue;
        }
        // (Nothing of the owner's waits but the news of a change taken back since.)
        let nothing_waits =
            |c: &ContactChange| c.contact == id && c.fields.is_empty() && c.unsure.as_deref().is_some_and(|u| !u.deleted) && !c.remote.is_empty();
        let taken = |c: &ContactChange| c.contact == id && c.unsure.as_deref().is_some_and(|u| u.arrived || u.back);
        if mailbox.contact_changes.iter().any(taken) {
            let room = MAX_MESSAGES.saturating_sub(merged.messages.len());
            merged.messages.extend(kept_from(mailbox, id).into_iter().take(room));
            merged.updated += 1;
            continue;
        }
        mailbox.contact_changes.retain(|c| !nothing_waits(c));
        // Deleted there by somebody else, and changed here: it stays deleted, as an appointment
        // does, and what the owner wrote stays as a contact of this computer's. (One the owner
        // deleted from here and wants back after all is made again.)
        let deleted_here = |c: &ContactChange| c.unsure.as_deref().is_some_and(|u| u.deleted);
        let theirs = |c: &ContactChange| c.contact == id && c.kind == ContactChangeKind::Change && !c.fields.is_empty() && !deleted_here(c);
        if owner_in_dav && mailbox.contact_changes.iter().any(theirs) {
            mailbox.contact_changes.retain(|c| c.contact != id);
            if let Some(here) = mailbox.contact(id).cloned() {
                let name = called(Some(&here));
                keep_copy(mailbox, &here);
                if merged.messages.len() < MAX_MESSAGES {
                    merged.messages.push(
                        said!(
                            "{name} was deleted on the server after it was changed here: your version is kept as a contact on this computer.",
                            name
                        )
                        .to_string(),
                    );
                }
            }
            if mailbox.remove_contact(id).is_ok() {
                merged.removed += 1;
            }
            continue;
        }
        settled(mailbox, id);
        if waits(mailbox, id) {
            // Changed here: made again rather than lost.
            if let Ok(c) = mailbox.contact_mut(id) {
                c.origin.id.clear();
                c.origin.change_key.clear();
            }
            let _ = note_contact(mailbox, id, None);
            if owner_in_dav && let Some(note) = mailbox.contact_changes.iter_mut().find(|c| c.contact == id) {
                note.again = true;
            }
            merged.updated += 1;
        } else if mailbox.remove_contact(id).is_ok() {
            merged.removed += 1;
        }
    }
    let position = delta(&download.delta);
    let position_unsaid = position.is_empty();
    // (A whole list with no position, a folder the server has nothing in, drops one it no longer
    // has: the next read is whole again, not from a position it forgot. While a newer version of a
    // contact deleted here was passed over, the position stays where it is: the server lists that
    // version only from there, and it is wanted should the deletion be refused or taken back.)
    if whole
        && !(newer_passed_over && !position.is_empty())
        && (!position.is_empty() || download.complete)
        && let Some(f) = mailbox.contact_folders.iter_mut().find(|f| f.id == folder)
    {
        // (What read it, and when, goes with a position a whole read brought: one found unchanged
        // was not read, and is still to be read again when its day is over.)
        let read = match (ews && !position.is_empty(), download.complete) {
            (true, true) => (EWS_CONTACT_READER, download.read_at),
            (true, false) => (f.read_as, f.read_at),
            (false, _) => (0, 0),
        };
        if f.delta != position || (f.read_as, f.read_at) != read {
            f.delta = position;
            (f.read_as, f.read_at) = read;
            merged.checked = true;
        }
    }
    // (What an Exchange server's folder brought without a position, a read not to its end, is
    // newer than the position kept: one taken in and gone again from the server since is no change
    // since that, and the folder would be found unchanged with it still here. So it is read again
    // until a whole read stands, #3093 with #3027. The word of when is said away, not of which
    // reader: with no reader, the merge takes a value kept only here for one never sent and sends
    // it up again (#3444).)
    if ews
        && !download.complete
        && position_unsaid
        && !download.contacts.is_empty()
        && let Some(f) = mailbox.contact_folders.iter_mut().find(|f| f.id == folder && f.read_at != 0)
    {
        f.read_at = 0;
        merged.checked = true;
    }
    note_waiting(mailbox);
    merged.checked |= mailbox.contact_changes != queue;
    Ok(merged)
}

/// How long a new contact whose answer was lost waits for a read to say whether it was made (seconds).
const UNCONFIRMED_FOR: i64 = 86_400;

/// A new contact of `account` whose answer was lost waits for a whole read of its book to say
/// whether it was made; a book too big to be read whole ([`MAX_CONTACTS`]), or one whose
/// listing leaves out more held contacts than a refresh can ask about one by one, never says.
/// After a day it goes up again. Answers whether one did.
/// `books`: only those going into one of these folders, and sent before the moment it was read, for
/// a server whose read says which of its books were read through; one whose book was not may well be
/// there, unseen (benandez on #3093).
/// lean: it may then be made twice; a stable uid per contact, looked up first, is the upgrade.
pub(super) fn release_unconfirmed(s: &mut Session, account: Id, books: Option<&HashMap<Id, i64>>) -> bool {
    let now = s.now();
    let mut released = false;
    for c in s.mailbox.contact_changes.iter_mut().filter(|c| books.is_none_or(|books| books.get(&c.folder).is_some_and(|read| *read > c.unconfirmed)))
    {
        if c.account == account && c.kind == ContactChangeKind::Create && c.unconfirmed != 0 && now.saturating_sub(c.unconfirmed) > UNCONFIRMED_FOR {
            c.unconfirmed = 0;
            released = true;
        }
    }
    released
}

/// What `account`'s server is to be told now: the changes that are due, oldest first,
/// [`MAX_CONTACT_OPS`] at most. Those of a folder the account may only read now are held, and so
/// is a new contact the server said it made without saying its name. Nothing is changed: a
/// change counts as sent only once an answer says it was tried ([`apply_contact_outcomes`]).
pub fn contact_upload(s: &Session, account: Id) -> Result<ContactsUpload, CmdError> {
    let owner = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    let (mailbox, now) = (&s.mailbox, s.now());
    let mut ops = Vec::new();
    // A deletion a move left waits until the contact moved is made ([`super::contacts_move`]).
    let held = super::contacts_move::held_deletions(mailbox);
    for change in mailbox.contact_changes.iter().filter(|c| c.account == account && c.next_try <= now && c.unconfirmed == 0 && !from_file(mailbox, c))
    {
        if ops.len() >= MAX_CONTACT_OPS {
            break;
        }
        if change.kind == ContactChangeKind::Delete && held.contains(&change.contact) {
            continue;
        }
        let Some(folder) = mailbox.contact_folder(change.folder).filter(|f| f.account == account && f.writable) else { continue };
        let contact = mailbox.contact(change.contact).filter(|_| change.wanted(mailbox));
        let (values, fields) = match (change.kind, contact) {
            (ContactChangeKind::Create, Some(c)) => (RemoteContact::of(c), ContactField::ALL.into_iter().collect()),
            (ContactChangeKind::Change, Some(c)) if !change.fields.is_empty() && !change.remote.is_empty() => {
                let mut values = RemoteContact::of(c);
                values.change_key = change.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                (values, change.fields.clone())
            }
            (ContactChangeKind::Delete, _) if !change.remote.is_empty() => {
                let change_key = change.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                (RemoteContact { id: change.remote.clone(), change_key, ..Default::default() }, BTreeSet::new())
            }
            _ => continue,
        };
        // What the server was last known to have of a list that goes up.
        let known = |field| change.base.as_deref().filter(|_| change.kind == ContactChangeKind::Change && change.fields.contains(&field));
        ops.push(ContactOp {
            kind: change.kind,
            contact: change.contact,
            remote: change.remote.clone(),
            folder: folder.remote.clone(),
            owner: folder.owner.clone(),
            fields,
            values,
            known_addresses: known(ContactField::Addresses).map(|base| base.addresses.clone()),
            known_emails: known(ContactField::Emails).map(|base| base.emails.clone()).unwrap_or_default(),
            known_phones: known(ContactField::Phones).map(|base| base.phones.clone()).unwrap_or_default(),
            list_edits: contact.filter(|_| change.kind == ContactChangeKind::Change).map(|c| c.list_edits),
        });
    }
    Ok(ContactsUpload { ops, ..Default::default() }.for_account(owner))
}

/// The sign-in of `account` changed (the owner gave a permission): what was held back is tried
/// again at once, and a folder of somebody else's that refused a change once may be changed
/// again (the server says when it still may not: it can't be asked beforehand).
pub fn retry_contact_changes(s: &mut Session, account: Id) {
    let mut any = false;
    for change in s.mailbox.contact_changes.iter_mut().filter(|c| c.account == account && c.next_try != 0) {
        change.next_try = 0;
        any = true;
    }
    for folder in s.mailbox.contact_folders.iter_mut().filter(|f| f.account == account && !f.owner.is_own() && !f.writable) {
        folder.writable = true;
        any = true;
    }
    let refused: Vec<Id> = s.mailbox.contacts.values().filter(|c| c.origin.account == account && !c.waiting.is_empty()).map(|c| c.id).collect();
    for id in refused {
        any |= s.mailbox.contact_mut(id).is_ok_and(|c| c.waiting.allow());
    }
    // (And in the copy another change of the contact started from: it is worked out again from that.)
    for base in s.mailbox.contact_changes.iter_mut().filter(|c| c.account == account).filter_map(|c| c.base.as_deref_mut()) {
        any |= base.waiting.allow();
    }
    if any {
        note_waiting(&mut s.mailbox);
        s.mailbox_changed();
    }
}

/// Whether a noted change came with a mailbox file and waits for the owner's say-so
/// ([`mailcraft_model::FromFile`]).
pub(super) fn from_file(mailbox: &Mailbox, change: &ContactChange) -> bool {
    mailbox.from_file.contacts.contains(&change.contact)
}

/// Whether a change to `account`'s contacts is due to go up at `now`.
pub fn contacts_due(mailbox: &Mailbox, account: Id, now: mailcraft_time::Timestamp) -> bool {
    mailbox.contact_changes.iter().any(|c| c.account == account && c.next_try <= now && !from_file(mailbox, c))
}

/// The sign-in of `account` doesn't cover changing contacts: what waits stays here, says why
/// ("Not sent yet"), and isn't tried again before the owner allows it
/// ([`retry_contact_changes`]) or a long wait is over.
pub fn wait_for_permission(s: &mut Session, account: Id) {
    let why = said!("Waiting for your permission to change this account's contacts on its server: File › Info › Ask again").to_string();
    let later = s.now().saturating_add(LONGEST_WAIT);
    let mut any = false;
    for change in s.mailbox.contact_changes.iter_mut().filter(|c| c.account == account) {
        change.error.clone_from(&why);
        change.next_try = change.next_try.max(later);
        any = true;
    }
    if any {
        s.mailbox_changed();
    }
}

/// What taking in the answers to a [`ContactsUpload`] came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContactsApplied {
    pub done: usize,
    /// Refused for good: put back as the server has them, and said.
    pub refused: usize,
    /// To be tried again later.
    pub failed: usize,
    /// The account may not change these contacts: its owner is to be asked for the permission.
    pub denied: bool,
    /// What still waits for the account, after this.
    pub waiting: usize,
    /// What the owner should hear, a line each.
    pub messages: Vec<String>,
    /// How many more changes were put back than `messages` has room for.
    unsaid: u64,
}

impl ContactsApplied {
    /// Says `line`, if there is room for it: whether it is said.
    fn say(&mut self, line: String) -> bool {
        let room = self.messages.len() < MAX_MESSAGES;
        let said = self.messages.contains(&line);
        if room && !said {
            self.messages.push(line);
        }
        room || said
    }

    /// Says `line` of a change that was put back, or counts it.
    fn say_put_back(&mut self, line: String) {
        if !self.say(line) {
            self.unsaid += 1;
        }
    }

    pub fn json(&self) -> Value {
        json!({"done": self.done, "refused": self.refused, "failed": self.failed, "denied": self.denied, "waiting": self.waiting, "messages": self.messages})
    }
}

/// A name for a line about a contact: as names are shown (#454), short, and never empty.
pub(crate) fn called(c: Option<&Contact>) -> String {
    let name = c.map(|c| c.shown_name(60)).unwrap_or_default();
    if name.is_empty() { "A contact".to_string() } else { format!("\"{name}\"") }
}

/// Take in what a server said to a [`ContactsUpload`] (see the module). Not an undo step.
///
/// - Done: the server's copy is what was sent, and the note is worked out again against it (the
///   contact may have changed again meanwhile, or been undone: then the rest, or the opposite,
///   goes next).
/// - Gone: a deletion is done; a change makes the contact again.
/// - Refused (and Denied a second time): put back as the server has it, and said once.
/// - Denied the first time, and Failed: kept, and tried again later, longer after each failure.
pub fn apply_contact_outcomes(s: &mut Session, uploaded: &ContactsUploaded) -> Result<ContactsApplied, CmdError> {
    let (account, in_ews) = owner(&s.mailbox, uploaded.account, &uploaded.email).map(|a| (a.id, a.contacts_in_ews()))?;
    let now = s.now();
    let mut applied = ContactsApplied::default();
    let mailbox = &mut s.mailbox;
    // Folders of somebody else's that refused a change: read-only once every answer is in, so
    // that what the owner changed since in any of them stays noted (and is then held).
    let mut refused: Vec<Id> = Vec::new();
    for outcome in uploaded.outcomes.iter().take(MAX_OUTCOMES) {
        let mut outcome = outcome.clone();
        outcome.tidy();
        let (id, kind) = (outcome.op.contact, outcome.op.kind);
        let at = mailbox.contact_changes.iter().position(|c| c.account == account && c.contact == id && c.kind == kind);
        // An answer about another of the server's contacts than the one this contact is linked to
        // now (it was made again meanwhile, or the answer names a different one) isn't about
        // this contact: left alone.
        if kind != ContactChangeKind::Create {
            let linked = at
                .and_then(|at| mailbox.contact_changes.get(at))
                .map(|c| c.remote.clone())
                .or_else(|| mailbox.contact(id).map(|c| c.origin.id.clone()));
            let named = !outcome.op.remote.is_empty() && (outcome.remote.is_empty() || outcome.remote == outcome.op.remote);
            if !named || linked.is_some_and(|linked| linked != outcome.op.remote) {
                continue;
            }
        }
        let hold = |change: &mut ContactChange| {
            change.attempts = change.attempts.saturating_add(1);
            change.next_try = now.saturating_add(wait_after(change.attempts, outcome.retry_after));
            change.error.clone_from(&outcome.error);
        };
        let denied_before = at.and_then(|at| mailbox.contact_changes.get(at)).is_some_and(|c| c.denied);
        // A folder of somebody else's (a shared mailbox's, a person's): may it be changed?
        let theirs = at
            .and_then(|at| mailbox.contact_changes.get(at))
            .and_then(|c| mailbox.contact_folder(c.folder))
            .filter(|f| !f.owner.is_own())
            .map(|f| f.id);
        // (Made, but under what name wasn't said, or it is somebody else's here, which linking both
        // to it would lose one of: tried again, as for a failure.)
        let others = |c: &Contact| {
            c.id != id
                && c.origin.account == account
                && c.origin.id == outcome.remote
                && !same_as_sent(&contact_from_remote(&outcome.op.values), c, in_ews)
        };
        let unnamed = outcome.result == ContactResult::Done
            && kind == ContactChangeKind::Create
            && (outcome.remote.is_empty() || in_ews && mailbox.contacts.values().any(|c| others(c)));
        match outcome.result {
            ContactResult::Failed => {
                if let Some(change) = at.and_then(|at| mailbox.contact_changes.get_mut(at)) {
                    hold(change);
                    // It may have reached the server, unless the server said it took nothing
                    // (too many requests: the rest of the batch wasn't tried either; or a refusal).
                    if kind == ContactChangeKind::Create && outcome.status != 429 && !outcome.taken_nothing {
                        (change.sent, change.tried, change.base) = (true, now, Some(Box::new(contact_from_remote(&outcome.op.values))));
                    }
                    applied.failed += 1;
                }
            }
            ContactResult::Done if unnamed => {
                // Made, but under a name not heard: not sent again (it would be made twice) until
                // a download shows it ([`merge_contacts`] takes it for this one) or doesn't.
                if let Some(change) = at.and_then(|at| mailbox.contact_changes.get_mut(at)) {
                    (change.unconfirmed, change.sent, change.tried) = (now.max(1), true, now);
                    change.error.clear();
                    change.base = Some(Box::new(contact_from_remote(&outcome.op.values)));
                    applied.done += 1;
                }
            }
            // Somebody else's folder that refuses a change: it can only be read, from now on (C5).
            ContactResult::Denied if theirs.is_some() => {
                give_up(mailbox, at, &outcome, &mut applied);
                refused.extend(theirs);
            }
            ContactResult::Denied if !denied_before => {
                if let Some(change) = at.and_then(|at| mailbox.contact_changes.get_mut(at)) {
                    change.denied = true;
                    hold(change);
                    applied.denied = true;
                    applied.failed += 1;
                }
            }
            ContactResult::Done => {
                let server = match kind {
                    // Taken already for one the server listed (a download came first): as it is.
                    ContactChangeKind::Create if at.is_none() && mailbox.contact(id).is_some_and(|c| !c.origin.id.is_empty()) => {
                        server_copy(mailbox, id)
                    }
                    ContactChangeKind::Create => {
                        let mut made = contact_from_remote(&outcome.op.values);
                        made.origin = Origin { account, id: outcome.remote.clone(), change_key: outcome.change_key.clone(), ..Default::default() };
                        let noted = at.and_then(|at| mailbox.contact_changes.get(at)).map(|c| c.folder);
                        // Undone meanwhile, the note gone with it: the folder it was sent to, so
                        // that the server is told to delete it again.
                        let sent_to = || mailbox.contact_folder_named(account, &outcome.op.owner, &outcome.op.folder);
                        made.folder = noted.or_else(|| mailbox.contact(id).map(|c| c.folder).filter(|f| *f != 0)).or_else(sent_to).unwrap_or(0);
                        Some(made)
                    }
                    ContactChangeKind::Change => {
                        let Some(mut base) = server_copy(mailbox, id) else { continue };
                        // The server's copy is what was sent, under the key it answered with,
                        // unless a download since brought a newer copy: then that copy, fields
                        // and key, is what it has.
                        let mut sent = contact_from_remote(&outcome.op.values);
                        let texts = sent.clone();
                        if let Some(here) = mailbox.contact(id) {
                            sent = outcome.op.as_read_since(&sent, here);
                        }
                        if base.origin.change_key == outcome.op.values.change_key {
                            for field in &outcome.op.fields {
                                field.copy(&sent, &mut base);
                            }
                            if !outcome.change_key.is_empty() {
                                base.origin.change_key.clone_from(&outcome.change_key);
                            }
                            if outcome.op.fields.contains(&ContactField::Addresses) {
                                reads_as_sent(&mut base, mailbox.contact_mut(id).ok(), &texts);
                            }
                        } else if let Some(here) = mailbox.contact(id) {
                            // A download came first (its key stands). What the server took and is
                            // still so here is through: it isn't sent again. A field changed again
                            // here, or one the server has otherwise, is left as the download says.
                            for field in outcome.op.fields.iter().filter(|f| !f.differs(here, &sent)) {
                                field.copy(&sent, &mut base);
                            }
                        }
                        Some(base)
                    }
                    ContactChangeKind::Delete => None,
                };
                let made = in_ews && kind == ContactChangeKind::Create && at.is_some();
                if made && let Ok(c) = mailbox.contact_mut(id) {
                    c.unlisted = now;
                }
                note_answered(mailbox, &mut applied, id, kind, server);
                applied.done += 1;
            }
            ContactResult::Gone if kind == ContactChangeKind::Delete => {
                note_answered(mailbox, &mut applied, id, kind, None);
                applied.done += 1;
            }
            ContactResult::Gone if kind == ContactChangeKind::Change && at.is_some() => {
                // Deleted there, changed here: made again.
                if let Ok(c) = mailbox.contact_mut(id) {
                    c.origin.id.clear();
                    c.origin.change_key.clear();
                }
                let _ = note_contact(mailbox, id, None);
                applied.done += 1;
            }
            _ => give_up(mailbox, at, &outcome, &mut applied),
        }
    }
    for f in mailbox.contact_folders.iter_mut().filter(|f| refused.contains(&f.id)) {
        f.writable = false;
    }
    if !uploaded.outcomes.is_empty() {
        note_waiting(mailbox);
    }
    if applied.unsaid > 0 {
        let more = mailcraft_i18n::Lang::English.tn(applied.unsaid, "And {n} more change was put back.", "And {n} more changes were put back.");
        applied.messages.push(more.replace("{n}", &applied.unsaid.to_string()));
    }
    applied.waiting = s.mailbox.contact_changes.iter().filter(|c| c.account == account).count();
    if !uploaded.outcomes.is_empty() {
        s.mailbox_changed();
    }
    Ok(applied)
}

/// Note contact `id` again after the server took a change or a deletion of it, or no longer had what
/// was to be deleted (`server`: its copy now), and say so when there is no room for the note.
///
/// Undone here while it was on its way, the change has no note any more. In a folder that may only be
/// read by now a new one would not be made, and the next read would take away what the undo brought
/// back (#3564): so it is held there, as any change that had a note is.
fn note_answered(mailbox: &mut Mailbox, applied: &mut ContactsApplied, id: Id, sent: ContactChangeKind, server: Option<Contact>) {
    let before = mailbox.contact(id).cloned();
    let noted = mailbox.contact_changes.iter().any(|c| c.contact == id);
    let hold = sent != ContactChangeKind::Create && !noted && before.as_ref().is_some_and(|c| read_only(mailbox, c));
    if hold {
        // (Worked out by `note_contact`, which takes it off again when there is nothing to tell.)
        mailbox.contact_changes.push(ContactChange { contact: id, ..Default::default() });
    }
    let mut full = note_contact(mailbox, id, server).is_err();
    if hold && mailbox.contact_changes.len() > MAX_CONTACT_CHANGES {
        mailbox.contact_changes.pop();
        if let (Some(before), Ok(c)) = (before, mailbox.contact_mut(id)) {
            *c = before;
        }
        full = true;
    }
    if full {
        applied.say("Too many contact changes are waiting to be sent to the server. Let Send/Receive get them through first.".into());
    }
}

/// The server took `sent`'s addresses (#3036): each entry it keyed says the text it was sent with
/// now, so the address under that key in the server's copy (`base`), and in the contact here
/// (`live`) where it is still the one sent, reads as that text. Else the next change sent before
/// a download would find the entry changed under it, and make a new one in its place, losing what
/// MailCraft doesn't show of it. A key sent twice edited no entry: it is left as it was.
fn reads_as_sent(base: &mut Contact, live: Option<&mut Contact>, sent: &Contact) {
    let once = |key: &str| sent.addresses.iter().filter(|a| a.key == key).count() == 1;
    let mut live = live;
    for s in sent.addresses.iter().filter(|s| !s.key.is_empty() && once(&s.key)) {
        let now = s.said();
        let lists = std::iter::once(&mut base.addresses).chain(live.as_deref_mut().map(|c| &mut c.addresses));
        for a in lists.flat_map(|l| l.iter_mut()).filter(|a| a.key == s.key && a.read_as == s.read_as) {
            a.read_as.clone_from(&now);
        }
    }
}

/// Says which entries of the contact's lists a refusal of `op` takes away: those it had `now` and
/// hasn't as it is put `back`, but for the ones the server had and let go itself.
fn not_kept(now: &Contact, back: &Contact, op: &ContactOp) -> Option<String> {
    let lines = |c: &Contact| -> Vec<String> {
        let line = |text: &str, label: &str| match (text.trim(), label.trim()) {
            ("", _) => String::new(),
            (text, "") => text.to_string(),
            (text, label) => format!("{text} ({label})"),
        };
        let numbers = c.emails.iter().chain(&c.phones).map(|e| line(&e.value, &e.label));
        let places = c.addresses.iter().map(|a| line(&a.one_line(), &a.label));
        numbers.chain(places).chain(c.websites.iter().chain(&c.categories).map(|text| line(text, ""))).collect()
    };
    let known = Contact {
        emails: op.known_emails.clone(),
        phones: op.known_phones.clone(),
        addresses: op.known_addresses.clone().unwrap_or_default(),
        ..Default::default()
    };
    let had = [lines(back), lines(&known)].concat();
    let gone: Vec<String> = lines(now).into_iter().filter(|line| !line.is_empty() && !had.contains(line)).collect();
    let all = super::jmap_down::line(&gone.join(", "), usize::MAX);
    let mut entries: String = all.chars().take(MAX_NAMED).collect();
    if entries.len() < all.len() {
        entries.push('…');
    }
    (!entries.is_empty()).then(|| said!("Not kept: {entries}.", entries).to_string())
}

/// The server refused the change at `at` for good: the contact is as the server has it again
/// (one it was to make is kept on this computer), and the owner is told.
pub(super) fn give_up(
    mailbox: &mut Mailbox,
    at: Option<usize>,
    outcome: &mailcraft_model::contact_sync::ContactOutcome,
    applied: &mut ContactsApplied,
) {
    let Some(at) = at.filter(|at| *at < mailbox.contact_changes.len()) else { return };
    let change = mailbox.contact_changes.remove(at);
    applied.refused += 1;
    let why = if outcome.error.trim().is_empty() { String::new() } else { format!(" ({})", outcome.error.trim()) };
    let folder = mailbox.contact_folder(change.folder).map(|f| f.name.clone()).unwrap_or_default();
    match change.kind {
        ContactChangeKind::Create => {
            let name = called(mailbox.contact(change.contact));
            // Moved from a server's folder: back there rather than in neither.
            if let Some(from) = super::contacts_move::moved_back(mailbox, change.contact) {
                applied.say(said!("{name} couldn't be moved to {folder}{why}: it stays in {from}.", name, folder, why, from).to_string());
                return;
            }
            if let Ok(c) = mailbox.contact_mut(change.contact) {
                (c.folder, c.origin, c.moved_from) = (0, Origin::default(), 0);
            }
            applied.say(said!("{name} couldn't be added to {folder}{why}: it is kept on this computer.", name, folder, why).to_string());
        }
        ContactChangeKind::Change => {
            let Some(mut base) = change.base else { return };
            let name = called(mailbox.contact(change.contact));
            // An entry kept here that was to take a place there stays here, and waits (#3113), and so
            // does one the change had no place for. It is tried again by itself only when the server's
            // copy isn't the one the change was made to.
            let sent = contact_from_remote(&outcome.op.values);
            let kept = keep_unsent(mailbox, &mut base, &sent) || outcome.op.fields.iter().any(|field| base.waiting.has(*field));
            if base.origin.change_key == outcome.op.values.change_key {
                outcome.op.fields.iter().for_each(|field| base.waiting.refuse(*field));
            }
            let in_dav = mailbox.account(change.account).is_some_and(mailcraft_model::Account::contacts_in_dav);
            let mut named = None;
            // Only what was sent and refused goes back, and only where the owner hasn't changed
            // it again since; anything else changed here still waits to go up.
            if let Some(now) = mailbox.contact(change.contact).cloned()
                && let Ok(c) = mailbox.contact_mut(change.contact)
            {
                let mut back = now.clone();
                let read = outcome.op.as_read_since(&sent, &now);
                for field in &outcome.op.fields {
                    if !field.differs(&now, &read) {
                        field.copy(&base, &mut back);
                    }
                }
                named = not_kept(&now, &back, &outcome.op);
                *c = back;
                // (The refused note makes room for this one. What the owner changed since waits on in
                // a folder that may only be read by now, as any change that had a note does.)
                let (account, contact, folder, remote) = (change.account, change.contact, change.folder, change.remote);
                let kind = ContactChangeKind::Change;
                mailbox.contact_changes.push(ContactChange { account, kind, contact, folder, remote, ..Default::default() });
                let _ = note_contact(mailbox, change.contact, Some(*base));
            }
            let mut line = match kept {
                true => said!(
                    "The server didn't take the change to {name}{why}: it is as the server has it again, and what was kept only on this computer still is.",
                    name,
                    why
                )
                .to_string(),
                false => said!("The server didn't take the change to {name}{why}: it is as the server has it again.", name, why).to_string(),
            };
            // (A contacts server's: the owner's version is kept as a contact of its own.)
            if let Some(named) = named.filter(|_| !in_dav) {
                line = format!("{line} {named}");
            }
            applied.say_put_back(line);
        }
        ContactChangeKind::Delete => {
            let Some(base) = change.base else { return };
            let name = called(Some(&base));
            mailbox.add_contact(Contact { folder: change.folder, ..*base });
            applied.say_put_back(said!("The server didn't delete {name}{why}: it is back.", name, why).to_string());
        }
    }
}

/// Most lines said for contacts kept on this computer as their folder goes.
const MAX_KEPT_LINES: usize = 10;

/// Drop the contacts folders of `account` whose address books a server listed in full no longer
/// has (`listed`: each owner and the books it has, the default one as empty). A main folder stays.
/// Their contacts go with them, except one with a change made here not yet sent, which is kept on
/// this computer with a line saying so (never lost). Whether anything changed, and the lines.
pub(crate) fn drop_gone_folders(mailbox: &mut Mailbox, account: Id, listed: &[JmapContactPlace]) -> (bool, Vec<String>) {
    let gone: HashMap<Id, String> = mailbox
        .contact_folders
        .iter()
        .filter(|f| f.account == account && !f.is_main() && listed.iter().any(|p| p.owner == f.owner && !p.books.contains(&f.remote)))
        .map(|f| (f.id, f.name.clone()))
        .collect();
    if gone.is_empty() {
        return (false, Vec::new());
    }
    let mut lines = Vec::new();
    // One on its way here from a folder that stays goes back there: its original's deletion waits
    // for this create alone, and would otherwise go ahead.
    let arriving: Vec<(Id, Id)> = mailbox
        .contact_changes
        .iter()
        .filter(|c| c.kind == ContactChangeKind::Create && gone.contains_key(&c.folder))
        .map(|c| (c.contact, c.folder))
        .collect();
    for (id, folder) in arriving {
        let Some(from) = mailbox.contact(id).map(|c| c.moved_from).filter(|f| *f != 0) else { continue };
        let stays = mailbox
            .contact_changes
            .iter()
            .any(|n| n.contact == from && n.kind == ContactChangeKind::Delete && n.base.is_some() && !gone.contains_key(&n.folder));
        if !stays {
            continue;
        }
        let name = called(mailbox.contact(id));
        mailbox.contact_changes.retain(|n| !(n.contact == id && n.kind == ContactChangeKind::Create));
        if let Some(back) = super::contacts_move::moved_back(mailbox, id)
            && lines.len() < MAX_KEPT_LINES
        {
            let to = gone.get(&folder).cloned().unwrap_or_default();
            let why = String::new();
            lines.push(said!("{name} couldn't be moved to {folder}{why}: it stays in {from}.", name, folder = to, why, from = back).to_string());
        }
    }
    let kept: HashSet<Id> =
        mailbox.contact_changes.iter().filter(|c| gone.contains_key(&c.folder) && c.kind != ContactChangeKind::Delete).map(|c| c.contact).collect();
    mailbox.contact_changes.retain(|c| !gone.contains_key(&c.folder));
    mailbox.contact_folders.retain(|f| !gone.contains_key(&f.id));
    let contacts: Vec<(Id, Id)> = mailbox.contacts.values().filter(|c| gone.contains_key(&c.folder)).map(|c| (c.id, c.folder)).collect();
    for (id, folder) in contacts {
        if !kept.contains(&id) && mailbox.contact(id).is_some_and(|c| c.unlisted != 0) {
            // (No list ever had it: not known to have gone with the folder, #2747.)
            let line = keep_unlisted(mailbox, id, gone.get(&folder).map_or("", String::as_str));
            lines.extend(line.filter(|_| lines.len() < MAX_KEPT_LINES));
            continue;
        }
        if !kept.contains(&id) {
            let _ = mailbox.remove_contact(id);
            continue;
        }
        let name = called(mailbox.contact(id));
        if let Ok(c) = mailbox.contact_mut(id) {
            (c.folder, c.origin, c.moved_from) = (0, Origin::default(), 0);
        }
        // lean: a line each, the first few; the rest are kept as quietly.
        if lines.len() < MAX_KEPT_LINES {
            let folder = gone.get(&folder).cloned().unwrap_or_default();
            lines.push(
                said!("{name} is kept on this computer: {folder} is no longer on the server, and the change made here couldn't go up.", name, folder)
                    .to_string(),
            );
        }
    }
    (true, lines)
}

fn contact_changes_command(s: &mut Session, v: &Value) -> CmdResult {
    let account = p::req_id(v, "account")?;
    serde_json::to_value(contact_upload(s, account)?).map_err(|e| fail(e.to_string()))
}

fn apply_contact_changes_command(s: &mut Session, v: &Value) -> CmdResult {
    let result = v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?;
    let uploaded: ContactsUploaded = serde_json::from_value(result)
        .map_err(|e| bad(format!("`result`: {}", e.to_string().chars().filter(|c| !c.is_control()).take(MAX_SHOWN).collect::<String>())))?;
    Ok(apply_contact_outcomes(s, &uploaded)?.json())
}

#[cfg(test)]
#[path = "contacts_remote_tests.rs"]
mod contacts_remote_tests;

#[cfg(test)]
#[path = "contacts_waiting_tests.rs"]
mod contacts_waiting_tests;
