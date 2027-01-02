// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's side of keeping an account's calendars and contacts in step with a CalDAV and
//! CardDAV server (#209): what to ask (`sync.davRequest`), what came back (`sync.applyDav`), what
//! was changed here and goes up (`sync.davChanges`) and what the server made of it
//! (`sync.applyDavUploaded`). As for every server the engine does no I/O with it: a host with
//! sockets (`mailcraft_net::dav`) does the part in between.
//!
//! **Calendars down (D5).** `sync.davRequest` says per collection what the host asks: the sync
//! token or change tag kept at the last complete read, and what is here already (by address and
//! ETag), so that only what is new or changed is fetched, and a read that stopped short goes on
//! where it stopped. `sync.applyDav`
//! takes the answer in: the calendars of the account's homes (each a calendar here, which takes
//! changes made here when the server lets the account write to it, D6) and each collection's
//! changed resources. A resource is one `VCALENDAR`;
//! `mailcraft_ical` reads it into events (a single event, or a series with the days it skips and
//! its changed occurrences as events of their own, as for a subscribed calendar), each kept under
//! the resource's address and ETag (`Origin::id`, `Origin::change_key`; a changed occurrence under
//! the address and `#` and its own mark). The document itself is kept as it came
//! ([`crate::dav_raw`], ADR 0026).
//!
//! Everything the answer says is hostile: an address must be on an origin of the account's homes
//! and inside the collection it was read from; counts, sizes and texts are capped; a token or
//! change tag moves only with a read that went to its end (or, for changes, to the end of a page
//! that was taken in whole), and only when every change in it was taken in here; and a read made
//! under settings that have changed since is not taken in at all.
//!
//! **Nothing the server still has is removed here.** A resource goes only on the server's own
//! word: a change that says it is gone, or a whole listing of its collection
//! ([`DavRead::members`](mailcraft_model::DavRead::members)) that doesn't name it; a calendar only
//! when a whole listing of the homes doesn't. A read that stopped short, a time range, a
//! recurrence worked out here or a document that isn't a whole calendar never removes anything.
//! Where the server's copy and a change made here meet, the server's wins: a change goes up only
//! over the ETag it was made on, and one the server changed meanwhile is given up, the owner told.
//!
//! **Calendars up (D6).** `sync.davRequest` also gives the host what was made, changed and deleted
//! here in calendars it may write to (`creates`, `updates`, `deletes`), each to be put or deleted
//! only while the resource is as it was read (a new one only where nothing is yet). `sync.applyDav`
//! takes what the server made of them (`created`, `updated`, `deleted`) with the read, and answers
//! what went (`sent`), what it wouldn't take, kept on this computer (`refused`), and what the
//! server kept as it had it (`kept`), with where the owner's version of it is now (`copies`:
//! [`give_up`]). A change is written into the document the server sent, so
//! an event whose document isn't kept here isn't changed from here. Answers to meetings go with them:
//! [`super::dav_answers`].
//!
//! The commands are the host's, never an agent's, and disabled while [`Session::dav_enabled`] is off.

use std::collections::{HashMap, HashSet};

use mailcraft_model::dav_down::{
    MAX_ACCOUNT_RESOURCES, MAX_ACCOUNT_TEXT, MAX_CATEGORIES, MAX_CHANGES, MAX_KNOWN, MAX_LINE, MAX_READ, MAX_RESOURCES, categories_cut, line_cut,
    strong_entity_tag,
};
use mailcraft_model::remote::MAX_KEY;
use mailcraft_model::remote::{EventChange, EventChangeKind, MAX_EVENT_CHANGES, MAX_EVENT_OPS, MAX_TRIED};
use mailcraft_model::{
    Calendar, DavAsk, DavAskCollection, DavChange, DavCollectionState, DavCreate, DavCreated, DavDelete, DavDeleted, DavDownload, DavGone, DavKnown,
    DavListing, DavProblem, DavPut, DavPutOver, DavRead, DavReadState, DavServer, DavUpdate, DavUpdated, Event, Id, Mailbox, Origin, Rights,
    origin_of,
};
use serde_json::{Value, json};

use super::{bad, fail};
use crate::dav_aside::LetGo;
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

/// What the commands that send changes up say while they have nothing to do yet.
const NOT_YET: &str = "Changes to calendars and contacts on a server are not sent yet in this version.";

/// A look at the account's calendars (which it has) is repeated after this many seconds.
const RELIST_AFTER: i64 = 3_600;
/// A resource the server gave no ETag for is read again after this many seconds: nothing else
/// shows that it changed.
const REREAD_AFTER: i64 = 86_400;
/// Which addresses are the owner's own is asked again after this many seconds, and after one that
/// had no answer.
const OWN_AFTER: i64 = 86_400;
const OWN_AGAIN: i64 = 3_600;
/// At most this many resources an account is remembered by in [`Session::dav_seen`].
const MAX_SEEN: usize = 50_000;

/// A resource read in that no event here names by its ETag ([`Session::dav_seen`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// The collection it is in.
    pub collection: String,
    /// The ETag it came with (empty: none).
    pub etag: String,
    /// When it was read (Unix seconds).
    pub at: i64,
    /// It gave no event here (a to-do, or a document that isn't a calendar).
    pub bare: bool,
}
/// Most events one resource is taken to hold (a series with its changed occurrences).
pub(super) const MAX_PER_RESOURCE: usize = 1_000;
/// Most calendars a mailbox has (as for those made elsewhere).
pub(crate) const MAX_CALENDARS: usize = 200;
/// Longest note kept of a server's event, and most attendees and skipped days: as for a subscribed
/// calendar.
const MAX_NOTE: usize = 100_000;
const MAX_ATTENDEES: usize = 500;
const MAX_EXCEPTIONS: usize = 5_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("sync.davRequest", "Send/Receive Calendars and Contacts Server", "Send / Receive", request)
            .pure()
            .params(r#"{"account"?: number, "skip"?: [number] (accounts to pass over), "relist"?: bool (look for calendars that came or went now), "contacts"?: bool (the account's contacts server, its address books, in place of its calendars: one read in the last quarter of an hour is passed over unless `account` names it)} — answers what a host should read from an account's calendar server: its homes, the calendars known with their sync token, change tag and what is here (by address and ETag), and the settings the read is made under (`server`, handed back in the download); and what to write there: `creates` (put only where nothing is, If-None-Match: *), `updates` (put over the ETag given, If-Match) and `deletes` (delete only with the ETag given), and `answers` (the owner's answers to meetings, put over the ETag given, once: each counts as given with this answer), whose outcomes go back in the download. Answers {"ask": DavAsk} or {"ask": null} when no account has one."#)
            .when(available),
        CommandSpec::new("sync.applyDav", "Apply Calendars and Contacts Server", "Send / Receive", apply)
            .pure()
            .params(r#"{"result": DavDownload} — takes in what a host read from a calendar server: the calendars its homes list, each collection's changed or gone resources, and what the server made of the request's `creates`, `updates`, `deletes` and `answers` (`created`, `updated`, `deleted`, `answered`). Refused, and nothing taken in, when the download was read under settings that have changed since. Answers {"added", "updated", "removed", "calendars", "sent", "refused": [title] (kept on this computer), "kept": [title] (the server kept its own), "copies": [string | null] (for each of "kept", the calendar on this computer that has what was changed here, as an event of its own; null: there was no more to keep than the deletion), "unanswered": [title] (meetings whose answer the server doesn't show), "unsent": [title] (meetings whose answer was given up before it went), "undelivered": [title] (meetings whose answer the server has, and couldn't tell the organizer), "skipped", "problem", "wait", "messages": [string]}."#)
            .when(super::dav_account::switched_on),
        CommandSpec::new("sync.davChanges", "Calendar and Contacts Changes to Send", "Send / Receive", changes)
            .pure()
            .params(r#"{"account"?: number} — answers what was changed here that a host should send to an account's calendar and contacts server. Not built yet: it refuses."#)
            .when(available),
        CommandSpec::new("sync.applyDavUploaded", "Apply Uploaded Calendar and Contacts Changes", "Send / Receive", uploaded)
            .pure()
            .params(r#"{"result": DavUploaded} — takes in what a calendar and contacts server made of changes sent to it. Not built yet: it refuses."#)
            .when(super::dav_account::switched_on),
    ]
}

/// Why the commands are out of reach, when they are: the feature is switched off, or no account
/// has a calendar and contacts server.
fn available(s: &Session) -> Option<&'static str> {
    super::dav_account::switched_on(s).or_else(|| {
        if s.mailbox.accounts.iter().any(|a| a.dav.is_some() && a.may_have_dav()) {
            None
        } else {
            Some("no account has a calendar and contacts server")
        }
    })
}

/// What the server made of the events made here that the request gave it (#209 D6). Taken in only
/// for an event that still waits to be made there, and only at the address it waits to be put at
/// now ([`resource_at`] its mark): what an earlier put made under another mark (before an undo and
/// a redo) is no one's here, and goes there ([`delete_made`]). Made, or there already from an
/// earlier put whose answer was lost (which of them, the next read shows: [`settle_update`]): it
/// is the server's from now on, under the resource's address and ETag, and the read that follows
/// brings its document; one the calendar has under that address already (a redo) goes. "There
/// already" (412) is taken only `proven`, or when the document is known here with the event's
/// UID ([`unproven`]). Refused: it is kept in a calendar on this computer, never lost. Not now: it
/// waits for the next run. Whether anything changed.
fn take_created(s: &mut Session, account: Id, created: &[DavCreated], proven: bool, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let mut changed = false;
    for answer in created.iter().take(MAX_EVENT_OPS) {
        let waits = s.mailbox.event_changes.iter().any(|c| c.account == account && c.kind == EventChangeKind::Create && c.event == answer.event);
        let Some(event) = s.mailbox.event(answer.event).filter(|e| waits && e.origin.account == account && e.origin.id.is_empty()) else {
            if !waits && matches!(answer.outcome, DavPut::Created | DavPut::Exists) {
                changed |= delete_made(s, account, answer, took);
            }
            continue;
        };
        let (id, calendar, title) = (event.id, event.calendar, event.title.clone());
        let Some(home) = s.mailbox.calendar(calendar).map(|c| c.origin.id.clone()) else { continue };
        let creating = |c: &EventChange| c.kind == EventChangeKind::Create && c.event == id;
        match answer.outcome {
            DavPut::Created | DavPut::Exists => {
                let token = s.mailbox.event_changes.iter().find(|c| creating(c)).map(|c| c.token.clone()).unwrap_or_default();
                if answer.href != resource_at(&home, &token) {
                    // (Something under an earlier mark that this put didn't make may be another's.)
                    if answer.outcome == DavPut::Created {
                        changed |= delete_made(s, account, answer, took);
                    }
                    continue;
                }
                if answer.outcome == DavPut::Exists && !proven && !unproven(s, account, id, &answer.href, took) {
                    changed = true;
                    continue;
                }
                let twin = s.mailbox.events.values().any(|e| e.id != id && e.calendar == calendar && e.origin.id == answer.href);
                // (There already: made from one of the tries whose answer was lost.)
                let tried = s.mailbox.event_changes.iter().find(|c| creating(c)).map(|c| c.tried.clone()).unwrap_or_default();
                s.mailbox.event_changes.retain(|c| !creating(c));
                if twin {
                    let _ = s.mailbox.remove_event(id);
                } else if let Ok(e) = s.mailbox.event_mut(id) {
                    // (Without its ETag, so that the next read brings the server's document, which
                    // a change made here is written into.)
                    e.origin = Origin { account, id: answer.href.clone(), ..Default::default() };
                    let origin = e.origin.clone();
                    // Changed while it was on its way: that change goes up too, over what was sent.
                    changed_while_out(s, account, id, origin, offset_at, (answer.outcome == DavPut::Exists).then_some(tried));
                }
                took.sent += 1;
                took.told = true;
                changed = true;
            }
            DavPut::Refused => {
                s.mailbox.event_changes.retain(|c| !creating(c));
                super::remote::keep_on_this_computer(&mut s.mailbox, id);
                took.refused.push(title);
                changed = true;
            }
            DavPut::NotNow => {}
        }
    }
    changed
}

/// The server has something under the address the event `id` was put at (412). Known here with
/// the event's UID: an earlier put of it, whose answer was lost (`true`, taken in as such). Known
/// here as another's event (another UID): the event goes under a new mark, never over it.
/// Not known: its calendar is read whole and the put waits, so that the read shows whose it is
/// ([`found_there`]), whatever a later put is answered.
fn unproven(s: &mut Session, account: Id, id: Id, href: &str, took: &mut Took) -> bool {
    let Some(uid) = s.mailbox.event(id).map(sent_uid) else { return false };
    let known = s.mailbox.events.values().find(|e| e.id != id && e.origin.account == account && e.origin.id == href).map(|e| e.uid.trim() == uid);
    if known == Some(true) {
        return true;
    }
    let now = s.now();
    let Some(c) = s.mailbox.event_changes.iter_mut().find(|c| c.account == account && c.kind == EventChangeKind::Create && c.event == id) else {
        return false;
    };
    if known == Some(false) {
        new_mark(c, now);
    } else {
        c.failures = c.failures.saturating_add(1);
        c.retry_at = now.saturating_add(super::remote::wait_after(c.failures, None));
        took.reread.push(href.to_string());
    }
    false
}

/// The `UID` a new event goes up with ([`mailcraft_ical::write_in`]).
fn sent_uid(e: &Event) -> String {
    match e.uid.trim() {
        "" => format!("mailcraft-{}@mailcraft.local", e.id),
        uid => uid.to_string(),
    }
}

/// The address a new event put into the collection `home` under the mark `token` has there.
pub(crate) fn resource_at(home: &str, token: &str) -> String {
    format!("{}/{token}.ics", home.trim_end_matches('/'))
}

/// The events made here that still wait though the read brings them: an earlier put of each made
/// it, its answer lost. Taken in as if the server had said so, whatever it says to a later try,
/// or the read would bring each a second time. Not one the server says it made just now: what the
/// read brings of that is what it made of it, and no other's change. Only a document with the
/// event's UID is its: another's under that address is no proof, and the event goes under a new
/// mark, never over it.
fn found_there(s: &mut Session, account: Id, download: &DavDownload) -> Vec<DavCreated> {
    let made = |id: Id| download.created.iter().any(|a| a.event == id && a.outcome == DavPut::Created);
    let untold = |c: &&EventChange| c.account == account && c.kind == EventChangeKind::Create && !c.tried.is_empty() && !made(c.event);
    let hrefs: HashMap<String, (Id, String)> = s
        .mailbox
        .event_changes
        .iter()
        .filter(untold)
        .filter_map(|c| {
            let event = s.mailbox.event(c.event)?;
            let home = &s.mailbox.calendar(event.calendar)?.origin.id;
            Some((resource_at(home, &c.token), (c.event, sent_uid(event))))
        })
        .collect();
    // (A document that came without its text, or too large to read, says nothing either way.)
    let uid_in =
        |raw: &str| (raw.len() <= MAX_READ).then(|| mailcraft_ical::parse(raw, &|_| 0).events.first().map(|e| e.uid.trim().to_string())).flatten();
    let read = download.collections.iter().filter(|r| r.state == DavReadState::Read).flat_map(|r| r.changes.iter().take(MAX_CHANGES));
    let (mut found, mut others) = (Vec::new(), Vec::new());
    for change in read.filter(|change| !change.gone) {
        let Some((event, uid)) = hrefs.get(&change.href) else { continue };
        match change.raw.as_deref().and_then(uid_in) {
            Some(theirs) if theirs == *uid => {
                found.push(DavCreated { event: *event, href: change.href.clone(), outcome: DavPut::Exists, ..Default::default() });
            }
            Some(_) => others.push(*event),
            None => {}
        }
    }
    let now = s.now();
    for c in s.mailbox.event_changes.iter_mut().filter(|c| c.account == account && c.kind == EventChangeKind::Create && others.contains(&c.event)) {
        new_mark(c, now);
        s.dirty = true;
    }
    found
}

/// A new event waits to go under a new mark (another's has its old one): at once, as never tried.
fn new_mark(c: &mut EventChange, now: i64) {
    (c.token, c.tried, c.failures, c.retry_at) = (super::remote::new_token(c.event, now.unsigned_abs()), Vec::new(), 0, 0);
}

/// The server made an event that was taken back here (undone, or deleted again) while it was on its
/// way: it is to be deleted there, once a read shows it as it was sent ([`settle_delete`]).
fn delete_made(s: &mut Session, account: Id, answer: &DavCreated, took: &mut Took) -> bool {
    let Some(sent) = s.dav_sent.get(&answer.event).filter(|e| e.origin.account == account && e.origin.id.is_empty()) else { return false };
    let home = s.mailbox.calendar(sent.calendar).filter(|c| c.origin.account == account).map(|c| c.origin.id.as_str());
    if home.is_none_or(|home| !within(home, &answer.href)) {
        return false;
    }
    // The deletion left for where it would go (`remote::note_deleted`) goes against what was sent.
    let marked = |c: &&mut EventChange| {
        c.account == account
            && c.kind == EventChangeKind::Delete
            && c.remote == answer.href
            && c.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty())
    };
    if s.mailbox.event_changes.iter_mut().any(|c| marked(&c)) {
        let Some(mut base) = s.dav_sent.remove(&answer.event) else { return false };
        base.origin = Origin { account, id: answer.href.clone(), ..Default::default() };
        if let Some(c) = s.mailbox.event_changes.iter_mut().find(marked) {
            c.base = Some(Box::new(base));
        }
        took.told = true;
        return true;
    }
    if s.mailbox.event_changes.len() >= MAX_EVENT_CHANGES
        || s.mailbox.event_changes.iter().any(|c| c.account == account && c.remote == answer.href)
        || s.mailbox.events.values().any(|e| e.origin.account == account && e.origin.id == answer.href)
    {
        return false;
    }
    let Some(mut base) = s.dav_sent.remove(&answer.event) else { return false };
    base.origin = Origin { account, id: answer.href.clone(), ..Default::default() };
    s.mailbox.event_changes.push(EventChange {
        account,
        kind: EventChangeKind::Delete,
        event: base.id,
        remote: answer.href.clone(),
        base: Some(Box::new(base)),
        ..Default::default()
    });
    took.told = true;
    true
}

/// The server deleted what is here again (the deletion was undone while it was on its way).
fn make_anew(s: &mut Session, account: Id, href: &str, took: &mut Took) -> bool {
    // (Only what the last request asked to delete: [`Session::dav_sent`].)
    let Some(asked) = s.dav_sent.iter().find(|(_, e)| e.origin.account == account && e.origin.id == href).map(|(id, _)| *id) else {
        return false;
    };
    s.dav_sent.remove(&asked);
    anew(s, account, href, took);
    true
}

/// The server had nothing at `href` to delete, and the owner undid the deletion meanwhile: gone, or a
/// server out of order. What the undo left waiting ([`after_undo`]) waits for its collection to be
/// read whole: still there, nothing is to be sent; gone, it is made anew ([`gone_there`]). Whether
/// anything waits for it.
fn wait_for_the_read(s: &mut Session, account: Id, href: &str, took: &mut Took) -> bool {
    let undone = |c: &&mut EventChange| c.account == account && c.kind == EventChangeKind::Update && c.remote == href && c.asked;
    let Some(c) = s.mailbox.event_changes.iter_mut().find(undone) else { return false };
    let Some(base) = c.base.as_deref_mut() else { return false };
    base.origin.change_key.clear();
    let id = c.event;
    if let Ok(e) = s.mailbox.event_mut(id)
        && e.origin.id == href
    {
        e.origin.change_key.clear();
    }
    s.dav_sent.remove(&id);
    took.reread.push(href.to_string());
    true
}

/// The server refused to delete `href`, and the owner undid the deletion meanwhile: it has it still, so
/// what the undo left waiting ([`after_undo`]) is a change like any other, or, with nothing else
/// changed, nothing at all. Unless it was asked before without an answer: it may have deleted it then, and
/// refuse what is gone, so a read is to say ([`wait_for_the_read`]). Whether anything waited for it.
fn still_there(s: &mut Session, account: Id, href: &str, took: &mut Took) -> bool {
    let undone = |c: &EventChange| c.account == account && c.kind == EventChangeKind::Update && c.remote == href && c.asked;
    let Some(at) = s.mailbox.event_changes.iter().position(undone) else { return false };
    if s.mailbox.event_changes.get(at).is_some_and(|c| s.dav_again.contains(&c.event)) {
        return wait_for_the_read(s, account, href, took);
    }
    let offset_at = super::remote::offset_of(s);
    let Some(c) = s.mailbox.event_changes.get_mut(at) else { return false };
    c.asked = false;
    let (id, settled) = (c.event, !c.unsettled());
    let differs = |now: &Event| c.base.as_deref().is_none_or(|base| super::remote::dav_differs(base, now, &offset_at));
    if settled && s.mailbox.events.get(&id).is_some_and(|now| !differs(now)) {
        s.mailbox.event_changes.remove(at);
    }
    s.dav_sent.remove(&id);
    true
}

/// What is here of the resource `href`, which its server has deleted though the owner undid that:
/// an appointment is made anew there; a series, or one that can't be, is kept in a calendar on this
/// computer, and the owner told. Never lost.
fn anew(s: &mut Session, account: Id, href: &str, took: &mut Took) {
    took.told = true;
    let of_it = |e: &&std::sync::Arc<Event>| e.origin.account == account && !e.origin.id.is_empty() && resource_of(&e.origin.id) == href;
    let here: Vec<Id> = s.mailbox.events.values().filter(of_it).map(|e| e.id).collect();
    s.mailbox.event_changes.retain(|c| !(c.account == account && resource_of(&c.remote) == href));
    let single = s.sends_calendar_changes(account) && here.len() == 1 && s.mailbox.event_changes.len() < MAX_EVENT_CHANGES;
    for id in here {
        let Some(e) = s.mailbox.event(id) else { continue };
        let title = e.title.clone();
        if single && e.recurrence.is_none() && e.attendees.is_empty() && super::remote::dav_addable(&s.mailbox, e.calendar) {
            if let Ok(e) = s.mailbox.event_mut(id) {
                (e.origin, e.categories_cut) = (Origin { account, ..Default::default() }, false);
            }
            // (The mark is new: the resource the server had under the old one is gone.)
            let token = super::remote::new_token(id, s.now().unsigned_abs());
            s.mailbox.event_changes.push(EventChange { account, kind: EventChangeKind::Create, event: id, token, ..Default::default() });
        } else if super::remote::keep_on_this_computer(&mut s.mailbox, id) {
            took.refused.push(title);
        }
    }
}

/// The changes of `kind` to `account`'s events that may go to its calendar server now: not one that
/// came with a mailbox file, before the owner says so.
fn due(mailbox: &Mailbox, account: Id, kind: EventChangeKind, now: i64) -> impl Iterator<Item = &EventChange> {
    mailbox.event_changes.iter().filter(move |c| c.account == account && c.kind == kind && is_due(c, now) && !super::remote::from_file(mailbox, c))
}

/// The resources of events deleted here that their server is to delete (#209 D6): each only while
/// it has the ETag it was last read with, [`MAX_EVENT_OPS`] at most. One kept without an ETag
/// waits for a read that gives it one.
fn deletes(s: &Session, account: Id, collections: &[DavAskCollection]) -> Vec<DavDelete> {
    let now = s.now();
    let mut out = Vec::new();
    for change in due(&s.mailbox, account, EventChangeKind::Delete, now) {
        if out.len() >= MAX_EVENT_OPS {
            break;
        }
        let Some(base) = change.base.as_deref() else { continue };
        let Some(collection) = collections.iter().find(|c| within(&c.href, &change.remote)) else { continue };
        if !strong_entity_tag(&base.origin.change_key) || base.origin.id != change.remote {
            continue;
        }
        out.push(DavDelete { collection: collection.href.clone(), href: change.remote.clone(), etag: base.origin.change_key.clone() });
    }
    out
}

/// The events of the account's calendar servers changed here (#209 D6), each as the server's own
/// document with what changed written into it ([`mailcraft_ical::patch_event`]), to be put over
/// the resource only while it has the ETag the change was made on; [`MAX_EVENT_OPS`] at most.
// (A change that can't be written into the document is refused when it is made, and given up when
// the document goes, or becomes one that can't take it, later: [`without_document`].)
fn updates(s: &Session, account: Id, collections: &[DavAskCollection]) -> Vec<DavUpdate> {
    let Some(file) = s.path.as_deref() else { return Vec::new() };
    let now = s.now();
    let mut out = Vec::new();
    for change in due(&s.mailbox, account, EventChangeKind::Update, now) {
        if out.len() >= MAX_EVENT_OPS {
            break;
        }
        let Some(event) = s.mailbox.event(change.event).filter(|e| e.origin.id == change.remote) else { continue };
        let Some(collection) = collections.iter().find(|c| within(&c.href, &change.remote)) else { continue };
        let etag = change.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_else(|| event.origin.change_key.clone());
        if !strong_entity_tag(&etag) || !super::remote::dav_addable(&s.mailbox, event.calendar) {
            continue;
        }
        let Some(body) = raw::read(file, account, &change.remote, &etag).and_then(|raw| body_of(s, &raw, change)) else { continue };
        out.push(DavUpdate { collection: collection.href.clone(), href: change.remote.clone(), etag, body });
    }
    out
}

/// The document that brings the waiting `change` to the server: `raw`, the one kept here, with what
/// changed written into it. `None` when it can't take the change (more than one event in it, or
/// anything else MailCraft doesn't show: [`super::remote::shown_whole`]; a rule to be written anew
/// that MailCraft holds only in part: [`mailcraft_ical::rule_held`]).
fn body_of(s: &Session, raw: &str, change: &EventChange) -> Option<String> {
    let event = s.mailbox.event(change.event).filter(|e| e.origin.id == change.remote)?;
    let base = change.base.as_deref();
    // (An undo may have put back the event that was at this address before another one.)
    if base.is_some_and(|b| !same_uid(b, event)) {
        return None;
    }
    let names = properties_changed(base, event);
    if !super::remote::shown_whole(raw, base.unwrap_or(event)) || (names.contains(&"RRULE") && !mailcraft_ical::rule_held(raw)) {
        return None;
    }
    let opts = mailcraft_ical::WriteOptions { method: String::new(), now: s.now() };
    let fresh = mailcraft_ical::write_in(&[event], &[], &opts, Some(s.zone()));
    let offset_at = super::remote::offset_of(s);
    let start = |e: &Event| e.instants(&offset_at).0;
    let later = base.map_or(0, |base| start(event).saturating_sub(start(base)) / 60);
    let body = mailcraft_ical::patch_event(raw, &fresh, &names, later, &offset_at)?;
    match base {
        // The days it skips changed alone: named by the document's own start, as the server has it.
        Some(base) if !names.contains(&"EXDATE") && !super::remote::same_days(&base.exceptions, &event.exceptions) => {
            mailcraft_ical::skip_days(&body, event.start.date, &base.exceptions, &event.exceptions)
        }
        _ => Some(body),
    }
}

/// Whether the change of the event `id` that waits for a calendar server can go up as it is now:
/// asked when it is made, so that one the server's document can't take is refused rather than
/// given up later ([`without_document`]).
pub(super) fn takes(s: &Session, id: Id) -> Result<(), CmdError> {
    let waiting = |c: &&EventChange| c.event == id && c.kind == EventChangeKind::Update;
    let Some(change) = s.mailbox.event_changes.iter().find(waiting) else { return Ok(()) };
    let (Some(base), Some(now)) = (change.base.as_deref(), s.mailbox.event(id)) else { return Ok(()) };
    if !super::remote::dav_addable(&s.mailbox, now.calendar) || !properties_changed(Some(base), now).contains(&"RRULE") {
        return Ok(());
    }
    let here = super::remote::offset_of(s);
    let off_its_days = |e: &Event| e.recurrence.is_some() && e.series_days(e.start.date, e.start.date, &here).is_empty();
    // (One the server has that way already may stay so, on its day.)
    if off_its_days(now) && (!off_its_days(base) || super::calendar::start_there(now, &here) != super::calendar::start_there(base, &here)) {
        return Err(fail("The series would start on a day it doesn't repeat on: choose another day, or change its repetition too."));
    }
    let raw = s.path.as_deref().and_then(|file| raw::read(file, change.account, &change.remote, &base.origin.change_key));
    if raw.is_some_and(|raw| !mailcraft_ical::rule_held(&raw)) {
        return Err(fail(
            "This series repeats by a rule MailCraft shows only in part, so its time and repetition can't be changed from here: do that on the server.",
        ));
    }
    Ok(())
}

/// The properties of the event that differ from what its server has (`base`): only those are taken
/// from MailCraft's document of it, whose texts are cut and cleaned ([`tidy`]). All of them when
/// what the server has isn't known.
fn properties_changed(base: Option<&Event>, now: &Event) -> Vec<&'static str> {
    let mut out = Vec::new();
    let Some(base) = base else {
        out.extend(["SUMMARY", "LOCATION", "DESCRIPTION", "X-ALT-DESC", "CATEGORIES", "CLASS", "VALARM", "RRULE", "EXDATE"]);
        out.extend(mailcraft_ical::TIMES);
        return out;
    };
    if base.title != now.title {
        out.push("SUMMARY");
    }
    if base.location != now.location {
        out.push("LOCATION");
    }
    if base.description != now.description {
        // (The HTML version some servers keep beside it would say the old text: it goes.)
        out.extend(["DESCRIPTION", "X-ALT-DESC"]);
    }
    let when = |e: &Event| (e.start, e.end, e.all_day, e.start_repeated, e.end_repeated);
    // A rule counts from the start, in its zone, and its end and the skipped days are written as
    // the start is: all of them anew, or none. (Days skipped alone: `body_of`.)
    let ruled = base.recurrence != now.recurrence;
    if ruled || when(base) != when(now) || (&base.start_zone, &base.end_zone) != (&now.start_zone, &now.end_zone) {
        out.extend(mailcraft_ical::TIMES);
        if ruled || now.recurrence.is_some() {
            out.extend(["RRULE", "EXDATE"]);
        }
    }
    // (A list that may have been cut is renamed in here only: [`super::category::told`].)
    if base.categories != now.categories && !categories_cut(base) {
        out.push("CATEGORIES");
    }
    if base.private != now.private {
        out.push("CLASS");
    }
    if base.reminder_minutes != now.reminder_minutes {
        out.push("VALARM");
    }
    out
}

/// What the server made of the changes the request gave it. Taken: nothing more waits; the
/// event keeps the ETag it was read with, so the next read, seeing the server's new one, brings
/// the document as the server keeps it now. Changed there since: given up, the owner is told,
/// and the next read brings the server's version the same way; but one that went before without
/// an answer may be what changed it there, so it waits for that read, which shows it
/// ([`settle_update`]). Refused: the server keeps what
/// it had, which is the event as it was before the change: put back here, and the owner is told.
fn take_updated(s: &mut Session, account: Id, updated: &[DavUpdated], offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let mut changed = false;
    for answer in updated.iter().take(MAX_EVENT_OPS) {
        let at = s.mailbox.event_changes.iter().position(|c| c.account == account && c.kind == EventChangeKind::Update && c.remote == answer.href);
        if answer.outcome == DavPutOver::NotNow {
            continue;
        }
        let Some(at) = at else {
            // (Undone, or deleted, while it was on its way.)
            if answer.outcome == DavPutOver::Done {
                changed |= taken_back(s, account, &answer.href, offset_at, took);
            }
            continue;
        };
        if answer.outcome == DavPutOver::Conflict && ask_the_read(s, at, took) {
            changed = true;
            continue;
        }
        // (Refused, as it may be gone there: its deletion was asked for and undone here.)
        if answer.outcome == DavPutOver::Refused && wait_for_the_read(s, account, &answer.href, took) {
            changed = true;
            continue;
        }
        let change = s.mailbox.event_changes.remove(at);
        took.told = true;
        if answer.outcome != DavPutOver::Done {
            give_up(s, &change, offset_at, took);
            // (Read whole again, so that the event is as the server has it: a token would only
            // bring what changed since, and the change there may be older.)
            took.reread.push(answer.href.clone());
        }
        if answer.outcome == DavPutOver::Refused
            && let Some(base) = change.base
            && let Ok(e) = s.mailbox.event_mut(change.event)
            && e.origin.id == answer.href
        {
            let id = e.id;
            *e = *base;
            e.id = id;
        }
        // (Its ETag is the server's no longer: the next read brings the document with the new one.)
        if let Ok(e) = s.mailbox.event_mut(change.event)
            && e.origin.id == answer.href
        {
            e.origin.change_key.clear();
            let origin = e.origin.clone();
            if answer.outcome == DavPutOver::Done {
                changed_while_out(s, account, change.event, origin, offset_at, None);
            }
        }
        s.dav_sent.remove(&change.event);
        changed = true;
    }
    changed
}

/// The waiting `change` of an event is given up, as its server keeps its own version: what the
/// owner made of the event stays, as an event of its own in a calendar on this computer (spec C6),
/// and the owner is told ([`Took::kept`], [`Took::copies`]). (Of a series that skips other days
/// and nothing else, there is no more to keep than which days: that is said, as a deletion is.)
fn give_up(s: &mut Session, change: &EventChange, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) {
    let here = s.mailbox.event(change.event).filter(|e| e.origin.id == change.remote).cloned();
    let title = change.base.as_deref().or(here.as_ref()).map(|e| e.title.clone()).unwrap_or_default();
    let wrote = |now: &Event| {
        let as_was = |base: &Event| Event { exceptions: now.exceptions.clone(), ..base.clone() };
        change.kind == EventChangeKind::Update && change.base.as_deref().is_none_or(|b| super::remote::dav_differs(&as_was(b), now, offset_at))
    };
    let copy = here.filter(wrote).map(|now| super::remote::keep_copy(&mut s.mailbox, &now));
    took.keeps(title, copy);
    took.told = true;
}

/// [`give_up`] for the `change` of an event that goes here, with its calendar or its server, and that
/// no read says anything of any more. Where its deletion was asked of the server and undone here, the
/// server may have it no longer, whether anything else was changed or not: all of its resource stays
/// as it is here, in a calendar on this computer, and the owner is told so. Whether that was it.
fn give_up_unread(s: &mut Session, change: &EventChange, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let of_it = |e: &&std::sync::Arc<Event>| e.origin.account == change.account && resource_of(&e.origin.id) == resource_of(&change.remote);
    let undone = change.kind == EventChangeKind::Update && change.asked && !change.remote.is_empty();
    let here: Vec<Event> = s.mailbox.events.values().filter(of_it).filter(|_| undone).map(|e| (**e).clone()).collect();
    // (A day of a series that is an event of its own goes by the series.)
    let Some(title) = here.iter().find(|e| e.origin.id == change.remote).or(here.first()).map(|e| e.title.clone()) else {
        give_up(s, change, offset_at, took);
        return false;
    };
    let calendar = here.iter().map(|e| super::remote::keep_copy(&mut s.mailbox, e)).last().unwrap_or_default();
    took.told = true;
    took.messages.push(kept_undone(&title, &calendar));
    true
}

/// What the owner is told of an appointment `title` whose deletion was asked of its server and undone
/// here, and that is kept in the calendar `calendar` on this computer as nothing says whether the server has it.
pub(super) fn kept_undone(title: &str, calendar: &str) -> String {
    said!(
        "You deleted {title} and undid that, and the calendar server may have deleted it all the same. A copy is kept in the calendar {calendar} on this computer.",
        title = in_quotes(title),
        calendar = in_quotes(calendar)
    )
    .to_string()
}

/// Whether the calendar server gives no version of the event `e` that a change could be made on: a
/// weak ETag ([`strong_entity_tag`]), or none though it was read ([`Session::dav_seen`], or after
/// a restart its document, which says what it came with). One just made or changed here has none
/// only until the next read. (Where nothing here tells, a change is settled by the read
/// [`request`] asks for.)
pub(crate) fn untagged(s: &Session, e: &Event) -> bool {
    if e.origin.id.is_empty() {
        return false;
    }
    let key = e.origin.change_key.as_str();
    let read_without = || s.dav_seen.get(&e.origin.account).and_then(|seen| seen.get(resource_of(&e.origin.id))).is_some_and(|r| !r.bare);
    let came_without = || s.path.as_deref().is_some_and(|file| raw::has_untagged(file, e.origin.account, resource_of(&e.origin.id)));
    if key.is_empty() { read_without() || came_without() } else { !strong_entity_tag(key) }
}

/// The server has another version than the one the waiting change (or deletion) at `at` was made
/// on, and that may be the change itself: it went before, and no answer came. (Of a change that
/// isn't known here either: the program may have stopped after the server took it and before that
/// it went was saved.) It waits, without an ETag, for its collection to be read whole, which shows
/// what the server has. Not (`false`) for a deletion that went for the first time, nor for a change
/// a server failed before or that was asked about already: one that refuses its own version over and
/// over isn't asked for good.
fn ask_the_read(s: &mut Session, at: usize, took: &mut Took) -> bool {
    let Some(c) = s.mailbox.event_changes.get_mut(at) else { return false };
    if !s.dav_again.contains(&c.event) && (c.kind != EventChangeKind::Update || c.failures > 0) {
        return false;
    }
    c.failures = c.failures.max(1);
    let Some(base) = c.base.as_deref_mut() else { return false };
    base.origin.change_key.clear();
    let (id, remote) = (c.event, c.remote.clone());
    if let Ok(e) = s.mailbox.event_mut(id)
        && e.origin.id == remote
    {
        e.origin.change_key.clear();
    }
    took.reread.push(remote);
    true
}

/// The changes and deletions waiting to go up on a version the server only names weakly, and the
/// changes whose server document is no longer kept here (let go of for room, or cleared, since they
/// were made), or can't take them ([`body_of`]), or whose calendar the server lets the account only
/// read by now: they could never go, and would hold back every read of their event. (One that can't
/// be read just now is no reason.) Each is given up and the owner told, its event loses its ETag
/// and its collection is read whole again, which brings the event as the server has it, document and
/// all. One still waiting for its ETag waits for the read that brings both. Whether any went.
fn without_document(
    s: &mut Session,
    account: Id,
    server: &DavServer,
    file: Option<&std::path::Path>,
    offset_at: &dyn Fn(i64) -> i32,
    took: &mut Took,
) -> bool {
    let ours = |href: &str| server.collections.iter().any(|c| !c.contacts && within(&c.href, href));
    let lost: Vec<EventChange> = s
        .mailbox
        .event_changes
        .iter()
        .filter(|c| c.account == account && matches!(c.kind, EventChangeKind::Update | EventChangeKind::Delete) && ours(&c.remote))
        .filter(|c| c.base.as_deref().is_some_and(|b| !b.origin.change_key.is_empty()))
        .filter(|c| {
            // (On a version that can't be named, as an earlier version of MailCraft let wait.)
            if c.base.as_deref().is_some_and(|b| !strong_entity_tag(&b.origin.change_key)) {
                return true;
            }
            c.kind == EventChangeKind::Update
                && (s.mailbox.event(c.event).is_some_and(|e| !super::remote::dav_addable(&s.mailbox, e.calendar))
                    || file.is_none_or(|file| {
                        // (Out of reach for now, it is no reason to give a change up.)
                        if raw::unreadable_now(file, account) {
                            return false;
                        }
                        let etag = c.base.as_deref().map_or("", |b| b.origin.change_key.as_str());
                        !raw::has(file, account, &c.remote, etag)
                            || raw::read(file, account, &c.remote, etag).is_some_and(|raw| body_of(s, &raw, c).is_none())
                    }))
        })
        .cloned()
        .collect();
    for change in &lost {
        // (Its deletion may have gone through before it was undone: the read says so first.)
        if change.kind == EventChangeKind::Update && wait_for_the_read(s, account, &change.remote, took) {
            continue;
        }
        s.mailbox.event_changes.retain(|c| !(c.account == account && c.kind == change.kind && c.remote == change.remote));
        give_up(s, change, offset_at, took);
        if let Ok(e) = s.mailbox.event_mut(change.event)
            && e.origin.id == change.remote
        {
            e.origin.change_key.clear();
        }
        took.reread.push(change.remote.clone());
    }
    !lost.is_empty()
}

/// The changes whose server document isn't beside the mailbox file `file`, where the mailbox is kept from now
/// on: instead of being given up ([`without_document`]) each waits for its event to be read whole, which shows
/// what the server has and brings the document. How many.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn wait_for_documents(s: &mut Session, file: &std::path::Path) -> usize {
    let ours = |c: &EventChange| {
        let server = s.mailbox.account(c.account).and_then(|a| a.dav.as_ref());
        server.is_some_and(|server| server.collections.iter().any(|at| !at.contacts && within(&at.href, &c.remote)))
    };
    let lost = |c: &&EventChange| {
        let etag = c.base.as_deref().map_or("", |b| b.origin.change_key.as_str());
        c.kind == EventChangeKind::Update
            && ours(c)
            && strong_entity_tag(etag)
            && !raw::unreadable_now(file, c.account)
            && !raw::has(file, c.account, &c.remote, etag)
    };
    let lost: Vec<(Id, Id, String)> = s.mailbox.event_changes.iter().filter(lost).map(|c| (c.account, c.event, c.remote.clone())).collect();
    for (account, event, remote) in &lost {
        let of = |c: &&mut EventChange| c.account == *account && c.kind == EventChangeKind::Update && c.remote == *remote;
        if let Some(base) = s.mailbox.event_changes.iter_mut().find(of).and_then(|c| c.base.as_deref_mut()) {
            base.origin.change_key.clear();
        }
        if let Ok(e) = s.mailbox.event_mut(*event)
            && e.origin.id == *remote
        {
            e.origin.change_key.clear();
        }
    }
    lost.len()
}

/// The appointments waiting to be made in a calendar the server lets the account only read by now,
/// or that may not go up as they are (people in it, by a mailbox file from elsewhere): refused, as
/// if it had said so when asked.
fn shut_out(s: &Session, account: Id, server: &DavServer) -> Vec<DavCreated> {
    let shut = |e: &Event| {
        let home = s.mailbox.calendar(e.calendar).map(|c| c.origin.id.as_str()).unwrap_or_default();
        server.collections.iter().any(|c| c.href == home)
            && (!super::remote::dav_addable(&s.mailbox, e.calendar) || super::remote::dav_new_fits(e).is_err())
    };
    let waiting = s.mailbox.event_changes.iter().filter(|c| c.account == account && c.kind == EventChangeKind::Create);
    waiting
        .filter(|c| s.mailbox.event(c.event).is_some_and(shut))
        .map(|c| DavCreated { event: c.event, outcome: DavPut::Refused, ..Default::default() })
        .collect()
}

/// The server took a change of `href` that no longer waits here. The event as it is here goes up
/// over what was sent, or, when it was deleted since, the deletion goes against that; both once a
/// read gives the ETag.
fn taken_back(s: &mut Session, account: Id, href: &str, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let Some(id) = s.dav_sent.iter().find(|(_, e)| e.origin.account == account && e.origin.id == href).map(|(id, _)| *id) else {
        return false;
    };
    took.told = true;
    if let Ok(e) = s.mailbox.event_mut(id)
        && e.origin.id == href
    {
        e.origin.change_key.clear();
        let origin = e.origin.clone();
        changed_while_out(s, account, id, origin, offset_at, None);
        return true;
    }
    let Some(mut sent) = s.dav_sent.remove(&id) else { return false };
    sent.origin.change_key.clear();
    let deleting = |c: &&mut EventChange| c.account == account && c.kind == EventChangeKind::Delete && c.remote == href;
    if let Some(c) = s.mailbox.event_changes.iter_mut().find(deleting) {
        c.base = Some(Box::new(sent));
    }
    true
}

/// The server took the event `id` as it was sent ([`Session::dav_sent`]): when it was changed here
/// since, that change waits to go up over what the server has now (`origin`, without an ETag until
/// the next read gives one: [`settle_update`]). `tried`: it took that or one of these, and the read
/// is to show which.
fn changed_while_out(s: &mut Session, account: Id, id: Id, origin: Origin, offset_at: &dyn Fn(i64) -> i32, tried: Option<Vec<Event>>) {
    let sent = s.dav_sent.remove(&id).or_else(|| tried.as_ref().map(|t| t.last().or(s.mailbox.event(id)).cloned())?);
    let (Some(mut sent), Some(now)) = (sent, s.mailbox.event(id)) else { return };
    if tried.is_none() && !super::remote::dav_differs(&sent, now, offset_at) {
        return;
    }
    sent.origin = origin;
    let remote = sent.origin.id.clone();
    s.mailbox.event_changes.retain(|c| !(c.account == account && c.kind == EventChangeKind::Update && c.event == id));
    s.mailbox.event_changes.push(EventChange {
        account,
        kind: EventChangeKind::Update,
        event: id,
        remote,
        base: Some(Box::new(sent)),
        tried: tried.unwrap_or_default(),
        ..Default::default()
    });
}

/// A change made here waits for the event `id`, and the server's version `theirs` came. It is what
/// the change was made on: the change goes up with the ETag it came with (one made before the
/// server's document was first read, or after a change of the same event was taken, had none, or
/// the old one). It is what an earlier try of the change sent, whose answer was lost: the server
/// took that, and what was changed here since goes up over it. Neither, and the change had no ETag
/// to go with: it is given up and the owner told, and `true` says the server's version is taken
/// in. One that has an ETag keeps it, and its server says whether it changed (412). How it repeats is
/// no change of the server's when the document is read again and only that differs: a newer reader
/// makes other days of the same rule ([`mailcraft_ical::READER`]).
/// `own_days`: the occurrences the server has as events of their own, by the instants they had.
fn settle_update(s: &mut Session, account: Id, id: Id, theirs: &Event, own_days: &[i64], offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let waiting = |c: &EventChange| c.account == account && c.kind == EventChangeKind::Update && c.event == id;
    let Some(at) = s.mailbox.event_changes.iter().position(waiting) else { return false };
    super::line_marks::put_waiting(&mut s.mailbox, id, at, theirs);
    let has = |e: &Event| is_still(e, theirs, offset_at);
    let anew = |e: &Event| Event {
        recurrence: theirs.recurrence.clone(),
        exceptions: theirs.exceptions.clone(),
        first_only: theirs.first_only,
        ..e.clone()
    };
    // (Not what an earlier try of the change made of it, nor when how it repeats was changed here:
    // the server's could be another's change, and isn't written over unsaid.)
    let here = s.mailbox.event(id).map(|e| (e.recurrence.clone(), e.exceptions.clone()));
    if let Some(c) = s.mailbox.event_changes.get_mut(at)
        && !c.tried.iter().any(has)
        && let Some(base) = c.base.as_deref_mut()
        && base.origin.change_key.is_empty()
        && here.is_some_and(|(rule, days)| rule == base.recurrence && super::remote::same_days(&days, &base.exceptions))
        && !has(base)
        && has(&anew(base))
    {
        *base = anew(base);
        if let Ok(e) = s.mailbox.event_mut(id) {
            *e = anew(e);
        }
    }
    let same_here = s.mailbox.event(id).is_some_and(has);
    let Some(change) = s.mailbox.event_changes.get_mut(at) else { return false };
    let Some(base) = change.base.as_deref_mut() else { return false };
    // (The server has it as it is here already: nothing is left to send.)
    if same_here {
        took.told |= !has(base);
        // (But a day deleted here that was changed there meanwhile stays, as an event of its own.)
        let instant = |day: mailcraft_time::Date| {
            if theirs.all_day { mailcraft_time::DateTime::at_midnight(day).to_timestamp(0) } else { theirs.occurrence_instant(day, offset_at) }
        };
        if theirs.exceptions.iter().any(|day| own_days.contains(&instant(*day)) && !base.exceptions.contains(day)) {
            took.keeps(base.title.clone(), None);
        }
        s.mailbox.event_changes.remove(at);
        return true;
    }
    // (Without one on either side nothing tells the versions apart: it could never go.)
    if !base.origin.change_key.is_empty() && base.origin.change_key == theirs.origin.change_key {
        return false;
    }
    if !has(base)
        && let Some(sent) = change.tried.iter().find(|e| has(e))
    {
        let origin = base.origin.clone();
        *base = Event { origin, ..sent.clone() };
        took.told = true;
    }
    // (On a version the server doesn't name, it could never go: given up below.)
    let named = strong_entity_tag(&theirs.origin.change_key);
    if has(base) && named {
        (change.tried, change.asked) = (Vec::new(), false);
        base.origin.change_key = theirs.origin.change_key.clone();
        // (The event's too: its document is kept under that one.)
        if let Ok(e) = s.mailbox.event_mut(id) {
            e.origin.change_key = theirs.origin.change_key.clone();
        }
        return false;
    }
    if !base.origin.change_key.is_empty() && named {
        return false;
    }
    let change = s.mailbox.event_changes.remove(at);
    give_up(s, &change, offset_at, took);
    true
}

/// The longest a server is left alone for as it asks, in seconds ([`DavDownload::wait`]).
const MOST_ASKED: u32 = 600;

/// Whether what waits after a failure ([`held_back`]) goes again at `now`. (One that waits longer
/// than it was ever given was held back by a clock that was ahead, and put right since.)
fn is_due(c: &EventChange, now: i64) -> bool {
    c.retry_at <= now || c.retry_at > now.saturating_add(super::remote::wait_after(c.failures, Some(MOST_ASKED)))
}

/// What the server failed to take (a 5xx, [`DavProblem::ServerErrors`]) waits before it goes
/// again, longer after each failure, as a change for Microsoft's calendars does. Not after a run
/// that stopped short (offline, a refused password): the account as a whole waits for that.
fn held_back(s: &mut Session, account: Id, download: &DavDownload) -> bool {
    if download.problem != DavProblem::ServerErrors {
        return false;
    }
    let now = s.now();
    let asked = Some(u32::try_from(download.wait).unwrap_or(u32::MAX).min(MOST_ASKED));
    let failed = |c: &EventChange| match c.kind {
        EventChangeKind::Create => download.created.iter().any(|a| a.outcome == DavPut::NotNow && a.event == c.event),
        EventChangeKind::Update => download.updated.iter().any(|a| a.outcome == DavPutOver::NotNow && a.href == c.remote),
        EventChangeKind::Delete => download.deleted.iter().any(|a| a.outcome == DavGone::NotNow && a.href == c.remote),
        _ => false,
    };
    // (One changed here since it was sent goes at once: it doesn't wait out what the last try earned.)
    let edited: HashSet<Id> =
        s.dav_sent.iter().filter(|(id, sent)| s.mailbox.event(**id).is_some_and(|now| now != *sent)).map(|(id, _)| *id).collect();
    let mut changed = false;
    for c in s.mailbox.event_changes.iter_mut().filter(|c| c.account == account && failed(c) && !edited.contains(&c.event)) {
        c.failures = c.failures.saturating_add(1);
        c.retry_at = now.saturating_add(super::remote::wait_after(c.failures, asked));
        changed = true;
    }
    changed
}

/// Whether the event `id` has a change that waits for a read to say what it is made on.
fn waits_for_a_read(s: &Session, account: Id, id: Id) -> bool {
    let waits = |c: &EventChange| {
        c.account == account
            && c.event == id
            && c.kind == EventChangeKind::Update
            && c.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty())
    };
    s.mailbox.event_changes.iter().any(waits)
}

/// What waits for a read of the resource `href` waits in vain: the server has something there now
/// that can't be read. It is given up, and the event is as it was read last; one deleted here is back.
/// Whether anything was given up.
fn unreadable(s: &mut Session, account: Id, href: &str, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let in_vain = |c: &EventChange| {
        c.account == account
            && resource_of(&c.remote) == href
            && matches!(c.kind, EventChangeKind::Update | EventChangeKind::Delete)
            && c.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty())
    };
    let ended: Vec<EventChange> = s.mailbox.event_changes.iter().filter(|c| in_vain(c)).cloned().collect();
    s.mailbox.event_changes.retain(|c| !in_vain(c));
    let any = !ended.is_empty();
    for change in ended {
        give_up(s, &change, offset_at, took);
        let Some(base) = change.base else { continue };
        if s.mailbox.event(change.event).is_none() {
            if change.kind == EventChangeKind::Delete && s.mailbox.calendar(base.calendar).is_some() {
                let _ = s.mailbox.add_event(*base);
            }
        } else if let Ok(e) = s.mailbox.event_mut(change.event)
            && e.origin.id == change.remote
        {
            *e = Event { id: e.id, calendar: e.calendar, ..*base };
        }
    }
    any
}

/// The server says the resource of the event `id` is gone: a change waiting to go up for it never
/// can, so it is given up and the owner told; unless it was deleted from here, the answer lost, and
/// the owner undid that ([`anew`]). Whether nothing else waits for the event, and it goes here too.
fn gone_there(s: &mut Session, account: Id, id: Id, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) -> bool {
    let waits = |c: &EventChange| c.account == account && c.kind == EventChangeKind::Update && c.event == id;
    if let Some(href) = s.mailbox.event_changes.iter().find(|c| waits(c) && c.asked).map(|c| c.remote.clone()) {
        anew(s, account, &href, took);
        return false;
    }
    if let Some(c) = s.mailbox.event_changes.iter().find(|c| waits(c)).cloned() {
        give_up(s, &c, offset_at, took);
        s.mailbox.event_changes.retain(|c| !waits(c));
    }
    !s.mailbox.event_changes.iter().any(|c| c.event == id)
}

/// What the server has now (`change`) isn't taken in while a change or a deletion made on another
/// version of it waits: its collection is read whole next, so that it comes should that be undone.
/// (Only while changes go up: nothing would settle what waits, and it would be read again for good.)
fn read_again(s: &Session, account: Id, change: &DavChange, took: &mut Took) {
    if !s.sends_calendar_changes(account) {
        return;
    }
    let other = |c: &EventChange| {
        c.account == account
            && resource_of(&c.remote) == change.href
            && c.base.as_deref().is_some_and(|b| !b.origin.change_key.is_empty() && b.origin.change_key != change.etag)
    };
    if s.mailbox.event_changes.iter().any(other) {
        took.reread.push(change.href.clone());
    }
}

/// [`settle_update`] for a deletion that waits for the resource `change` brings: what the server
/// has is what it was made on, so it goes with the ETag that came; not, and it had none to go
/// with, it is given up (`true`: the event comes back as the server has it) and the owner told.
/// Gone there already: the deletion is done (`true`), with an ETag or without.
fn settle_delete(
    s: &mut Session,
    account: Id,
    change: &DavChange,
    fresh: &[(String, Event)],
    offset_at: &dyn Fn(i64) -> i32,
    took: &mut Took,
) -> bool {
    let waiting = |c: &EventChange| c.account == account && c.kind == EventChangeKind::Delete && resource_of(&c.remote) == change.href.as_str();
    // (Gone there already: what was asked for is done, ETag or not.)
    if change.gone {
        took.told |= s.mailbox.event_changes.iter().any(waiting);
        s.mailbox.event_changes.retain(|c| !waiting(c));
        return true;
    }
    let Some(at) = s.mailbox.event_changes.iter().position(waiting) else { return false };
    let Some(c) = s.mailbox.event_changes.get_mut(at) else { return false };
    let remote = c.remote.clone();
    let Some(base) = c.base.as_deref_mut().filter(|b| b.origin.change_key.is_empty()) else { return false };
    // (Or as a change of it, or its making, went before the deletion, its answer lost.)
    let same = fresh
        .iter()
        .find(|(key, _)| *key == remote)
        .map(|(_, e)| tidied(e))
        .is_some_and(|e| std::iter::once(&*base).chain(&c.tried).any(|b| is_still(b, &e, offset_at)))
        // (And nothing was put into its document since that isn't shown: it would go unseen.)
        && change.raw.as_deref().is_some_and(|raw| super::remote::shown_whole(raw, base));
    if same && strong_entity_tag(&change.etag) {
        base.origin.change_key = change.etag.clone();
        (c.tried, c.asked) = (Vec::new(), false);
        return false;
    }
    let title = base.title.clone();
    s.mailbox.event_changes.remove(at);
    took.keeps(title, None);
    took.told = true;
    true
}

/// What the server made of the deletions the request gave it. Deleted (or gone already): nothing
/// more waits. Changed there since, or refused: the deletion is given up and the collection is
/// read whole again, which brings the event back as the server has it; the owner is told (one
/// that went before without an answer waits for that read: [`ask_the_read`]). Not
/// now: it waits for the next run.
fn take_deleted(s: &mut Session, account: Id, deleted: &[DavDeleted], took: &mut Took) -> bool {
    let mut changed = false;
    for answer in deleted.iter().take(MAX_EVENT_OPS) {
        let at = s.mailbox.event_changes.iter().position(|c| c.account == account && c.kind == EventChangeKind::Delete && c.remote == answer.href);
        let Some(at) = at else {
            // (Undone while it was on its way.)
            changed |= match answer.outcome {
                DavGone::Missing if wait_for_the_read(s, account, &answer.href, took) => true,
                DavGone::Deleted | DavGone::Missing => make_anew(s, account, &answer.href, took),
                // (Refused: [`still_there`], before this. Changed: a server may say so of what is gone,
                // too; the put or a read tells.)
                _ => false,
            };
            continue;
        };
        match answer.outcome {
            DavGone::Deleted | DavGone::Missing => {
                s.mailbox.event_changes.remove(at);
                if answer.outcome == DavGone::Missing {
                    took.reread.push(answer.href.clone());
                }
                took.told = true;
                changed = true;
            }
            DavGone::Changed if ask_the_read(s, at, took) => changed = true,
            DavGone::Changed | DavGone::Refused => {
                let change = s.mailbox.event_changes.remove(at);
                took.told = true;
                took.keeps(change.base.map(|b| b.title).unwrap_or_default(), None);
                // (Read whole again: a token would only bring what changed since.)
                took.reread.push(answer.href.clone());
                changed = true;
            }
            DavGone::NotNow => {}
        }
    }
    changed
}

/// The events made here in the account's CalDAV calendars that are due to go to its server (#209
/// D6), each as the document to put: [`MAX_EVENT_OPS`] at most, oldest first. Only into a
/// collection the request names and new events may go into ([`super::remote::dav_addable`]).
fn creates(s: &Session, account: Id, collections: &[DavAskCollection]) -> Vec<DavCreate> {
    let now = s.now();
    let mb = &s.mailbox;
    let mut out = Vec::new();
    for change in due(&s.mailbox, account, EventChangeKind::Create, now) {
        if out.len() >= MAX_EVENT_OPS {
            break;
        }
        // (Nobody is invited by it, whatever the mailbox file says: [`shut_out`].)
        let fits = |e: &&Event| e.origin.id.is_empty() && super::remote::dav_new_fits(e).is_ok();
        let Some(event) = mb.event(change.event).filter(fits) else { continue };
        let Some(calendar) = mb.calendar(event.calendar) else { continue };
        if !collections.iter().any(|c| c.href == calendar.origin.id) || !super::remote::dav_addable(mb, calendar.id) {
            continue;
        }
        let opts = mailcraft_ical::WriteOptions { method: String::new(), now };
        let body = mailcraft_ical::write_in(&[event], &[], &opts, Some(s.zone()));
        out.push(DavCreate { event: event.id, collection: calendar.origin.id.clone(), name: change.token.clone(), body });
    }
    out
}

fn changes(_: &mut Session, _: &Value) -> CmdResult {
    Err(fail(NOT_YET))
}

fn uploaded(_: &mut Session, _: &Value) -> CmdResult {
    Err(fail(NOT_YET))
}

/// The titles of the events whose change ended with its server ([`forget_account`]).
#[derive(Default)]
pub(super) struct Ended {
    /// What was changed stays as an event of its own on this computer.
    pub kept: Vec<String>,
    /// Deleted here, or a day of the series was: nothing is left to keep, and the server has them.
    pub dropped: Vec<String>,
    /// What else the owner is to hear, a line each.
    pub messages: Vec<String>,
}

/// The account has no calendar server any more, or another one, or fewer homes: what it gave in
/// `collections` goes (its calendars, their events, its address books, their contacts and the
/// documents kept as they came), and the homes are listed afresh. What its other collections gave
/// stays, while the account has any. Nothing else of the account is touched: what a Graph sign-in gave it
/// (calendars, events, to-dos, contacts) and what waits to be sent to it stay, as does whatever
/// was made here. Answers the titles ([`Ended`]) of the events whose change or deletion still waited for the old
/// server and never goes there: what was changed in them stays as an event of its own in a calendar
/// on this computer ([`give_up_unread`]), and the owner is told.
pub(super) fn forget_account(s: &mut Session, account: Id, collections: &[String]) -> Ended {
    let some_stay = s.mailbox.account(account).and_then(|a| a.dav.as_ref()).is_some_and(|d| !d.collections.is_empty());
    if some_stay {
        forget_asked(s, account);
        if let Some(seen) = s.dav_seen.get_mut(&account) {
            seen.retain(|_, r| !collections.contains(&r.collection));
        }
        if let Ok(wanted) = s.dav_wanted.get_mut() {
            wanted.retain(|(id, href), _| *id != account || !collections.iter().any(|c| within(c, href)));
        }
    } else {
        forget_server(s, account);
    }
    // (By address: a deletion's event is here no more.)
    let theirs = |c: &EventChange| c.account == account && collections.iter().any(|home| within(home, resource_of(&c.remote)));
    let title = |c: &EventChange| s.mailbox.event(c.event).or(c.base.as_deref()).map(|e| e.title.clone()).unwrap_or_default();
    // (Of an answer to a meeting it is not known: its command says so, [`super::dav_answers::unsettled`].)
    let ended = s.mailbox.event_changes.iter().filter(|c| theirs(c) && c.kind != EventChangeKind::Respond);
    let ended: Vec<(EventChange, String)> = ended.map(|c| (c.clone(), title(c))).collect();
    let mut lost = Ended::default();
    s.mailbox.event_changes.retain(|c| !theirs(c));
    let offset_at = super::remote::offset_of(s);
    for (change, title) in ended {
        let mut took = Took::default();
        if give_up_unread(s, &change, &offset_at, &mut took) {
            lost.messages.append(&mut took.messages);
            continue;
        }
        let kept = took.copies.iter().any(Option::is_some);
        if kept { &mut lost.kept } else { &mut lost.dropped }.push(title);
    }
    let hrefs: HashSet<&str> = collections.iter().map(String::as_str).collect();
    let followed: Vec<Id> =
        s.mailbox.calendars.iter().filter(|c| c.origin.account == account && hrefs.contains(c.origin.id.as_str())).map(|c| c.id).collect();
    let followed_set: HashSet<Id> = followed.iter().copied().collect();
    let events: HashSet<Id> = s
        .mailbox
        .events
        .values()
        .filter(|e| followed_set.contains(&e.calendar) && e.origin.account == account && !e.origin.id.is_empty())
        .map(|e| e.id)
        .collect();
    for id in &events {
        let _ = s.mailbox.remove_event(*id);
    }
    s.mailbox.event_changes.retain(|c| !(c.account == account && events.contains(&c.event)));
    // Made here and not sent yet (D6): they stay, as the owner's own, and wait for no server.
    let unsent: Vec<Id> = s
        .mailbox
        .events
        .values()
        .filter(|e| followed_set.contains(&e.calendar) && e.origin.account == account && e.origin.id.is_empty())
        .map(|e| e.id)
        .collect();
    for id in &unsent {
        if let Ok(e) = s.mailbox.event_mut(*id) {
            e.origin = Origin::default();
        }
    }
    s.mailbox.event_changes.retain(|c| !(c.account == account && unsent.contains(&c.event)));
    // A calendar with something of the owner's left in it becomes the mailbox's own. And one
    // calendar of the mailbox's own always stays, for new events to go in (as `calendar.remove`
    // keeps one): a subscribed copy of a calendar on the web is not one.
    let in_use: HashSet<Id> = s.mailbox.events.values().map(|e| e.calendar).filter(|c| followed_set.contains(c)).collect();
    let mut stays: Vec<Id> = followed.iter().copied().filter(|id| in_use.contains(id)).collect();
    let own_elsewhere = s
        .mailbox
        .calendars
        .iter()
        .any(|c| !followed_set.contains(&c.id) && super::remote::keeper(&s.mailbox, &c.origin).is_none() && !c.is_subscribed());
    if stays.is_empty()
        && !own_elsewhere
        && let Some(first) = followed.first()
    {
        stays.push(*first);
    }
    for c in s.mailbox.calendars.iter_mut().filter(|c| stays.contains(&c.id)) {
        c.origin = Origin::default();
        c.rights = Rights::default();
    }
    s.mailbox.calendars.retain(|c| !followed_set.contains(&c.id) || stays.contains(&c.id));
    let books = super::dav_contacts::forget_books(s, account, &hrefs);
    if some_stay {
        s.let_dav_go(LetGo::Events(account));
    }
    if !followed.is_empty() || books || !(lost.kept.is_empty() && lost.dropped.is_empty() && lost.messages.is_empty()) {
        s.dirty = true;
        s.mailbox_changed();
    }
    lost
}

/// How many changes made here wait to go to the account's calendar and contacts servers: all of
/// them, or those of the collections named.
pub fn waiting(s: &Session, account: Id, of: Option<&[String]>) -> (usize, usize) {
    let mb = &s.mailbox;
    let known = mb.account(account).and_then(|a| a.dav.as_ref()).into_iter().flat_map(|d| &d.collections).filter(|c| !c.contacts);
    let calendars: HashSet<String> = calendars_here(mb, account).into_iter().chain(known.map(|c| c.href.clone())).collect();
    let in_one = |href: &str| calendars.iter().any(|home| (href == home || within(home, resource_of(href))) && of.is_none_or(|of| of.contains(home)));
    let made_in = |c: &EventChange| mb.event(c.event).and_then(|e| mb.calendar(e.calendar)).map_or("", |c| c.origin.id.as_str());
    // (An answer to a meeting is neither kept here nor lost: [`super::dav_answers::under_way`].)
    let events = mb.event_changes.iter().filter(|c| c.account == account && c.kind != EventChangeKind::Respond);
    let events = events.filter(|c| in_one(if c.kind == EventChangeKind::Create { made_in(c) } else { &c.remote })).count();
    let books = super::dav_contacts::books_here(mb, account);
    let books: Vec<String> = books.into_iter().filter(|b| of.is_none_or(|of| of.contains(b))).collect();
    (events, super::dav_contacts::unsent(mb, account, &books).len())
}

/// The events here that wait to go to a calendar server, new or changed, and the meetings whose answer does.
pub fn waiting_events(mailbox: &Mailbox) -> HashSet<Id> {
    let on_dav = |id: Id| mailbox.event(id).and_then(|e| mailbox.calendar(e.calendar)).is_some_and(|c| super::remote::from_dav(mailbox, c));
    // (An answer that is out has been sent: it waits to be seen there.)
    let waits = |c: &&EventChange| c.kind != EventChangeKind::Respond || c.out.is_none();
    mailbox.event_changes.iter().filter(waits).map(|c| c.event).filter(|id| on_dav(*id)).collect()
}

/// The account's calendars here that are from its calendar server, whatever its settings say it has: an
/// undo can bring one back that they have no room for.
pub(super) fn calendars_here(mailbox: &Mailbox, account: Id) -> Vec<String> {
    let here = mailbox.calendars.iter().filter(|c| c.origin.account == account && !c.is_subscribed() && super::remote::from_dav(mailbox, c));
    here.map(|c| c.origin.id.clone()).collect()
}

/// What the session knows of the account's calendar server goes, whatever becomes of what it gave:
/// a read asked for before this is not taken in (even when the settings come back as they were),
/// when it was listed, asked and what it was seen to have are forgotten, and the documents kept
/// as they came are dropped, once the command has gone through ([`crate::dav_aside`]). Every path
/// that drops an account's settings comes here (#2419).
pub(super) fn forget_server(s: &mut Session, account: Id) {
    forget_asked(s, account);
    if let Ok(wanted) = s.dav_wanted.get_mut() {
        wanted.retain(|(id, _), _| *id != account);
    }
    s.dav_seen.remove(&account);
    s.dav_contacts.forget(account);
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(place) = s.mailbox_place() {
        s.let_dav_go(LetGo::All(place, account));
    }
}

/// A read asked for before this is not taken in, and the homes are listed afresh at the next one.
fn forget_asked(s: &mut Session, account: Id) {
    s.put_dav_aside();
    let generation = s.dav_generation.entry(account).or_default();
    *generation = generation.wrapping_add(1);
    s.dav_listed.remove(&account);
    s.dav_asked.remove(&account);
    s.dav_own_asked.remove(&account);
    s.dav_asked_from.remove(&account);
}

/// How many reads ask for a document that wasn't here ([`Session::want_document`]) while the server
/// can't be reached: not for good, for one that fails whole listings would never be read again.
pub(crate) const WANTED_READS: u8 = 5;

/// The part of an item's key that is its resource's address.
pub(crate) fn resource_of(key: &str) -> &str {
    key.split('#').next().unwrap_or(key)
}

// ---- asking ---------------------------------------------------------------------------------

fn request(s: &mut Session, v: &Value) -> CmdResult {
    if v.get("contacts").and_then(Value::as_bool).unwrap_or(false) {
        return super::dav_contacts::request(s, v);
    }
    let wanted = p::u64(v, "account");
    // Accounts the host is not to be asked about now (waiting out a back-off, or refused).
    let skip: HashSet<u64> =
        v.get("skip").and_then(Value::as_array).map(|list| list.iter().take(1_000).filter_map(p::whole).collect()).unwrap_or_default();
    // The account whose server was asked longest ago (or never): each has its turn.
    let account = s
        .mailbox
        .accounts
        .iter()
        .filter(|a| {
            a.may_have_dav()
                && a.dav.as_ref().is_some_and(|d| !d.calendar_homes.is_empty())
                && wanted.is_none_or(|id| id == a.id)
                && !skip.contains(&a.id)
        })
        .min_by_key(|a| (s.dav_asked.get(&a.id).map_or(i64::MIN, |(at, _)| *at), a.id))
        .ok_or_else(|| fail("no account has a calendar server"))?;
    let Some(server) = account.dav.as_ref() else { return Err(fail("no account has a calendar server")) };
    let now = s.now();
    let listed = s.dav_listed.get(&account.id).copied().unwrap_or(0);
    let relist = v.get("relist").and_then(Value::as_bool).unwrap_or(false);
    let calendars: Vec<&DavCollectionState> = server.collections.iter().filter(|c| !c.contacts).take(DavServer::MAX_COLLECTIONS).collect();
    let list_homes = relist || calendars.is_empty() || now.saturating_sub(listed) >= RELIST_AFTER || listed > now;
    // (Only a collection with a calendar here is read: one that found no room is never fetched.)
    let held: HashSet<&str> = s.mailbox.calendars.iter().filter(|c| c.origin.account == account.id).map(|c| c.origin.id.as_str()).collect();
    let mut collections: Vec<DavAskCollection> = calendars
        .iter()
        .filter(|state| held.contains(state.href.as_str()))
        .map(|state| DavAskCollection { href: state.href.clone(), sync_token: state.sync_token.clone(), ctag: state.ctag.clone(), known: Vec::new() })
        .collect();
    // (Each calendar in its turn is the first: one that uses up what a run brings, every time,
    // keeps none of the others waiting for good.)
    let times = s.dav_asked.get(&account.id).map_or(0, |(_, times)| *times);
    let first = times.checked_rem(collections.len()).unwrap_or(0);
    collections.rotate_left(first);
    // What is here, by collection, in one look at the events: a read (and one that goes on after a
    // read that stopped short) fetches only what is new or changed. A resource the server gave no
    // ETag for is left out once a day, so that it is read again.
    let by_calendar: HashMap<Id, usize> = s
        .mailbox
        .calendars
        .iter()
        .filter(|c| c.origin.account == account.id)
        .filter_map(|c| collections.iter().position(|ask| ask.href == c.origin.id).map(|at| (c.id, at)))
        .collect();
    let read_in = s.dav_seen.get(&account.id);
    // (Without an ETag, a resource is read again once a day.)
    let due = |href: &str, etag: &str| {
        etag.is_empty() && read_in.and_then(|f| f.get(href)).is_none_or(|r| now.saturating_sub(r.at) >= REREAD_AFTER || r.at > now)
    };
    // A document the owner's change needed and that wasn't here: its collection is read whole, and
    // it alone isn't named as known, so that it is all that is fetched. (Its answer, asked from
    // nothing, doesn't move the token: what changed since that is asked for as ever.)
    let mut wanted: HashSet<String> = HashSet::new();
    if let Ok(all) = s.dav_wanted.get_mut() {
        all.retain(|(id, href), left| {
            if *id != account.id {
                return true;
            }
            let ask = *left > 0;
            if ask {
                wanted.insert(href.clone());
            }
            *left = left.saturating_sub(1);
            ask
        });
    }
    // And the event of a change that waits for a read to say what it is made on: the read comes,
    // whether or not the collection moved since.
    if s.sends_calendar_changes(account.id) {
        let unsettled = |c: &&EventChange| {
            c.account == account.id
                && matches!(c.kind, EventChangeKind::Update | EventChangeKind::Delete)
                && c.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty())
        };
        wanted.extend(s.mailbox.event_changes.iter().filter(unsettled).map(|c| resource_of(&c.remote).to_string()));
    }
    for ask in collections.iter_mut().filter(|ask| wanted.iter().any(|href| within(&ask.href, href))) {
        ask.sync_token.clear();
        ask.ctag.clear();
    }
    let mut seen: Vec<HashSet<&str>> = vec![HashSet::new(); collections.len()];
    // What was read in without giving an event here: it is here too, as far as fetching goes. It
    // is named first: a new version that gave no event (a document that can't be read) is what
    // the server has now, not the event kept of the version before, which would otherwise be
    // fetched again at every run.
    let by_href: HashMap<String, usize> = collections.iter().enumerate().map(|(at, c)| (c.href.clone(), at)).collect();
    for (href, r) in read_in.into_iter().flatten().filter(|(_, r)| r.bare) {
        let Some(&at) = by_href.get(r.collection.as_str()) else { continue };
        let (Some(ask), Some(seen)) = (collections.get_mut(at), seen.get_mut(at)) else { continue };
        // (Nor when a change waits for it to be read.)
        if ask.known.len() < MAX_KNOWN && !wanted.contains(href) && seen.insert(href.as_str()) && !due(href, &r.etag) {
            ask.known.push(DavKnown { href: href.clone(), etag: r.etag.clone() });
        }
    }
    for event in s.mailbox.events.values().filter(|e| e.origin.account == account.id && !e.origin.id.is_empty()) {
        let (Some(&at), href) = (by_calendar.get(&event.calendar), resource_of(&event.origin.id)) else { continue };
        let (Some(ask), Some(seen)) = (collections.get_mut(at), seen.get_mut(at)) else { continue };
        if href.is_empty() || ask.known.len() >= MAX_KNOWN || !seen.insert(href) {
            continue;
        }
        let etag = &event.origin.change_key;
        if !due(href, etag) && !wanted.contains(href) {
            ask.known.push(DavKnown { href: href.to_string(), etag: etag.clone() });
        }
    }
    // (What waits from a session that sent changes goes on waiting in one that doesn't.)
    let (creates, deletes, updates) = if s.sends_calendar_changes(account.id) {
        (creates(s, account.id, &collections), deletes(s, account.id, &collections), updates(s, account.id, &collections))
    } else {
        Default::default()
    };
    let answers = super::dav_answers::asked(s, account.id, &mut collections);
    // What each event is as it goes, for its answer to be taken against; and kept with the change
    // that waits, for a read to settle it by when no answer comes ([`EventChange::tried`]).
    let changed = |href: &str| {
        s.mailbox.event_changes.iter().find(|c| c.account == account.id && c.kind == EventChangeKind::Update && c.remote == href).map(|c| c.event)
    };
    let asked: Vec<Event> = s
        .mailbox
        .event_changes
        .iter()
        .filter(|c| c.account == account.id && c.kind == EventChangeKind::Delete && deletes.iter().any(|d| d.href == c.remote))
        .filter_map(|c| c.base.as_deref().cloned())
        .collect();
    let going: HashSet<Id> = creates.iter().map(|c| c.event).chain(updates.iter().filter_map(|u| changed(&u.href))).collect();
    s.dav_sent.retain(|_, e| e.origin.account != account.id);
    for id in going {
        if let Some(e) = s.mailbox.event(id).cloned() {
            s.dav_sent.insert(id, e);
        }
    }
    s.dav_sent.extend(asked.into_iter().map(|e| (e.id, e)));
    let ask = DavAsk {
        account: account.id,
        email: account.email.trim().to_string(),
        username: if server.username.trim().is_empty() { account.email.trim().to_string() } else { server.username.trim().to_string() },
        trusted: server.trusted.clone(),
        homes: server.calendar_homes.clone(),
        contacts: false,
        list_homes,
        server: server.identity(&account.email),
        own_addresses: own_due(s, account.id, server, now),
        collections,
        no_room: s.mailbox.calendars.len() >= MAX_CALENDARS,
        generation: s.dav_generation.get(&account.id).copied().unwrap_or(0),
        creates,
        deletes,
        updates,
        answers,
        scheduling: list_homes && s.sends_calendar_changes(account.id),
        writes: Vec::new(),
    };
    super::dav_answers::handed_out(s, &ask);
    // (After every other, even within one second.)
    let turn = now.max(s.dav_asked.values().map(|(at, _)| *at).max().map_or(i64::MIN, |last| last.saturating_add(1)));
    s.dav_asked.insert(ask.account, (turn, times.wrapping_add(1)));
    if ask.own_addresses {
        s.dav_own_asked.insert(ask.account, now);
    }
    let from = ask.collections.iter().map(|c| (c.href.clone(), (c.sync_token.clone(), c.ctag.clone()))).collect();
    s.dav_asked_from.insert(ask.account, from);
    note_going(s, &ask);
    Ok(json!({"ask": ask}))
}

/// Whether the server is asked now which addresses are the owner's ([`mailcraft_model::DavOwn`]): once
/// a day, and an hour after no answer.
fn own_due(s: &Session, account: Id, server: &DavServer, now: i64) -> bool {
    let over = |at: i64, after: i64| now.saturating_sub(at) >= after || at > now;
    over(server.own.at, OWN_AFTER) && s.dav_own_asked.get(&account).is_none_or(|at| over(*at, OWN_AGAIN))
}

/// Takes in what the server said of the owner's addresses, in place of what it said before; no answer
/// leaves that. Whether anything changed.
fn take_own(s: &mut Session, account: Id, download: &DavDownload) -> bool {
    let Some(said) = &download.own_addresses else {
        // (A run that brought as much as it may never came to it: the next one asks.)
        if download.problem == DavProblem::Limits {
            s.dav_own_asked.remove(&account);
        }
        return false;
    };
    s.dav_own_asked.remove(&account);
    let now = s.now();
    let Ok(a) = s.mailbox.account_mut(account) else { return false };
    let own = mailcraft_model::DavOwn::said(&a.email, said, now);
    let Some(dav) = a.dav.as_mut().filter(|dav| dav.own != own) else { return false };
    dav.own = own;
    true
}

/// Keeps with each waiting change that `ask` sends that it goes, and as what: its answer may be
/// lost, and the program closed meanwhile ([`EventChange::tried`], [`EventChange::asked`]).
fn note_going(s: &mut Session, ask: &DavAsk) {
    for c in s.mailbox.event_changes.iter_mut().filter(|c| c.account == ask.account) {
        let goes = match c.kind {
            EventChangeKind::Create => ask.creates.iter().any(|x| x.event == c.event),
            EventChangeKind::Update => ask.updates.iter().any(|x| x.href == c.remote),
            EventChangeKind::Delete => ask.deletes.iter().any(|x| x.href == c.remote),
            _ => false,
        };
        if !goes {
            continue;
        }
        if c.unsettled() {
            s.dav_again.insert(c.event);
        } else {
            s.dav_again.remove(&c.event);
        }
        if c.kind == EventChangeKind::Delete {
            s.dirty |= !c.asked;
            c.asked = true;
        } else if let Some(e) = s.mailbox.events.get(&c.event).filter(|e| !c.tried.contains(e)) {
            // shortcut: past the cap the oldest try is forgotten, and a server that took that one
            // reads as changed there (the owner is told); keep more if that is ever seen.
            if c.tried.len() >= MAX_TRIED {
                c.tried.remove(0);
            }
            c.tried.push((**e).clone());
            s.dirty = true;
        }
    }
}

/// After an undo (or redo) from `now` to `out`: what a calendar server may have taken of a change
/// made here, its answer lost, is there whatever is undone here. So each such change goes on
/// waiting, as what brings the server to what is here now: an edit taken back goes up as it was
/// before, an appointment whose making is undone is deleted, one whose deletion is undone is put
/// again. One whose event `out` merely hasn't is deleted nowhere: only where a deletion waits
/// already, in `now` or in `out`. (The account has the same server in both: no step is undone past a change
/// of that, `dav_changed`.) Answers how many events `out` hasn't whose deletion, undone before, may have
/// reached the server: those may be gone in both places.
pub(crate) fn after_undo(out: &mut Mailbox, now: &Mailbox) -> usize {
    // (When the clock was moved since, `out` is still by the one before.)
    let clocks = now.written_in().zip(out.written_in()).filter(|(from, to)| from != to);
    let by_its_clock = |e: &mut Event| {
        if let Some((fresh, _)) = clocks.and_then(|(from, to)| e.rebased(from, to)) {
            *e = fresh;
        }
    };
    let mut gone = 0usize;
    for c in now.event_changes.iter().filter(|c| c.unsettled()) {
        if out.account(c.account).is_none_or(|a| a.dav.is_none()) {
            continue;
        }
        let (then, mut c) = (c.event, c.clone());
        c.base.as_deref_mut().into_iter().chain(&mut c.tried).for_each(by_its_clock);
        // (Read anew since, its calendar having been off the server's list for a while, it has another id in `out`.)
        if out.event(then).is_none()
            && !c.remote.is_empty()
            && let Some(was) = out.events.values().find(|e| e.origin.account == c.account && e.origin.id == c.remote)
        {
            c.event = was.id;
            out.event_changes.retain(|o| o.account != c.account || o.event != then);
        }
        let of_it = |o: &EventChange| o.account == c.account && o.event == c.event;
        let here = out.event(c.event).map(|e| e.origin.id.clone());
        match here {
            // It was moved into the server's calendar from this computer, and is here again: what went
            // there is to be deleted.
            Some(id) if id.is_empty() && c.kind == EventChangeKind::Create && !out.event_changes.iter().any(of_it) => {
                taken_out(out, now, c, &by_its_clock);
                continue;
            }
            // Still to be made: under the mark it went with.
            Some(id) if id.is_empty() => {
                if let Some(o) = out.event_changes.iter_mut().find(|o| of_it(o) && o.kind == EventChangeKind::Create) {
                    for e in c.tried {
                        if !o.tried.contains(&e) {
                            o.tried.push(e);
                        }
                    }
                } else if c.kind == EventChangeKind::Delete && !out.event_changes.iter().any(of_it) {
                    // (An undo before this one left it, for what may have gone to the server.)
                    out.event_changes.push(c);
                }
                continue;
            }
            Some(_) => {
                c.kind = EventChangeKind::Update;
                // (Its ETag is the server's word, not the owner's to undo.)
                if let (Some(is), Ok(e)) = (now.event(then), out.event_mut(c.event)) {
                    e.origin.change_key.clone_from(&is.origin.change_key);
                }
            }
            None if c.kind == EventChangeKind::Create => {
                out.event_changes.retain(|o| !of_it(o));
                taken_out(out, now, c, &by_its_clock);
                continue;
            }
            None if c.kind == EventChangeKind::Delete || out.event_changes.iter().any(|o| of_it(o) && o.kind == EventChangeKind::Delete) => {
                c.kind = EventChangeKind::Delete;
            }
            // (It came after the step undone: a read brings it again.)
            None => {
                gone = gone.saturating_add(usize::from(c.asked));
                read_whole(out, c.account, resource_of(&c.remote));
                continue;
            }
        }
        match out.event_changes.iter().position(of_it) {
            Some(at) => {
                if let Some(o) = out.event_changes.get_mut(at) {
                    *o = c;
                }
            }
            None => out.event_changes.push(c),
        }
    }
    still_settled(out, now);
    read_since(out, now);
    gone
}

/// Whether the server deleted an appointment is its to say, and no undo's: a deletion asked of it in
/// `out` that an answer or a read has settled since is in no doubt again. So `now` says, of an appointment
/// it has or has a change of; of any other `out` keeps the doubt. A change that waited for that alone
/// has nothing left to send.
fn still_settled(out: &mut Mailbox, now: &Mailbox) {
    let served = now.events.values().map(|e| (e.origin.account, e.origin.id.as_str())).filter(|(_, id)| !id.is_empty());
    let mut settled: HashSet<(Id, &str)> = served.chain(now.event_changes.iter().map(|c| (c.account, c.remote.as_str()))).collect();
    for c in now.event_changes.iter().filter(|c| c.asked) {
        settled.remove(&(c.account, c.remote.as_str()));
    }
    let mut changes = std::mem::take(&mut out.event_changes);
    changes.retain_mut(|c| {
        if !c.asked || !settled.contains(&(c.account, c.remote.as_str())) {
            return true;
        }
        c.asked = false;
        let as_it_was = |b: &Event| out.event(c.event).is_some_and(|e| *e == Event { origin: e.origin.clone(), ..b.clone() });
        c.unsettled() || c.kind != EventChangeKind::Update || !c.base.as_deref().is_some_and(as_it_was)
    });
    out.event_changes = changes;
}

/// The appointment whose put `made` may have reached the server isn't to be there after an undo:
/// the deletion of what went waits, as when it is deleted here.
fn taken_out(out: &mut Mailbox, now: &Mailbox, made: EventChange, by_its_clock: &dyn Fn(&mut Event)) {
    let Some(mut event) = now.event(made.event).cloned() else { return };
    by_its_clock(&mut event);
    out.event_changes.push(made);
    let _ = super::remote::note_deleted(out, &event);
}

/// What an undo puts back of a calendar server's event that was read again since has an older ETag
/// than the document kept here: it loses that, and its collection is read whole next, which brings
/// the event and the document together again.
fn read_since(out: &mut Mailbox, now: &Mailbox) {
    let served: HashSet<Id> = now.accounts.iter().filter(|a| a.dav.is_some()).map(|a| a.id).collect();
    let waiting = now.event_changes.iter().filter_map(|c| c.base.as_deref());
    let is: HashMap<(Id, &str), &str> = waiting
        .chain(now.events.values().map(|e| &**e))
        .map(|e| &e.origin)
        .filter(|o| served.contains(&o.account) && !o.id.is_empty())
        .map(|o| ((o.account, o.id.as_str()), o.change_key.as_str()))
        .collect();
    // (Another account of the same address, an Exchange server's, keeps its own by other names.)
    let homes: HashMap<Id, Vec<String>> = out
        .accounts
        .iter()
        .filter_map(|a| Some((a.id, a.dav.as_ref()?.collections.iter().filter(|c| !c.contacts).map(|c| c.href.clone()).collect())))
        .collect();
    let older = |o: &Origin| {
        !o.change_key.is_empty()
            && is.get(&(o.account, o.id.as_str())).is_some_and(|key| *key != o.change_key)
            && homes.get(&o.account).is_some_and(|homes| homes.iter().any(|c| within(c, resource_of(&o.id))))
    };
    let mut again: Vec<(Id, String)> = Vec::new();
    let ids: Vec<Id> = out.events.values().filter(|e| older(&e.origin)).map(|e| e.id).collect();
    for id in ids {
        if let Ok(e) = out.event_mut(id) {
            e.origin.change_key.clear();
            again.push((e.origin.account, e.origin.id.clone()));
        }
    }
    for base in out.event_changes.iter_mut().filter_map(|c| c.base.as_deref_mut()).filter(|b| older(&b.origin)) {
        base.origin.change_key.clear();
        again.push((base.origin.account, base.origin.id.clone()));
    }
    for (account, href) in again {
        read_whole(out, account, resource_of(&href));
    }
}

/// The collection of the resource `href` is read whole next. Whether there is one.
pub(super) fn read_whole(mailbox: &mut Mailbox, account: Id, href: &str) -> bool {
    let dav = mailbox.account_mut(account).ok().and_then(|a| a.dav.as_mut());
    let Some(state) = dav.and_then(|d| d.collections.iter_mut().find(|c| within(&c.href, href))) else { return false };
    state.sync_token.clear();
    state.ctag.clear();
    true
}

// ---- taking in ------------------------------------------------------------------------------

/// What a download came to.
#[derive(Default)]
pub(super) struct Took {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub calendars: usize,
    pub skipped: usize,
    /// Something found no room here (events, their text, or a calendar).
    pub full: bool,
    /// Events made here that the server took ([`DavDownload::created`]).
    pub(super) sent: usize,
    /// A change made here was settled with the server. The undo history goes, as it does for mail
    /// and Microsoft's calendars: what was before is not what the server has.
    pub(super) told: bool,
    /// The titles of those it wouldn't take, kept on this computer instead.
    refused: Vec<String>,
    /// The titles of events changed or deleted here that the server kept (changed there, or refused).
    kept: Vec<String>,
    /// For each of those, the calendar on this computer that has the owner's version of it now ([`give_up`]).
    copies: Vec<Option<String>>,
    /// Resources whose collection is to be read whole at the next run: what the server kept of a
    /// change or a deletion made here. Done once the run's reads are taken in, which move the token.
    pub(super) reread: Vec<String>,
    /// The titles of meetings whose answer the server doesn't show ([`super::dav_answers`]).
    pub(super) unanswered: Vec<String>,
    /// And those of answers given up before they were sent.
    pub(super) unsent: Vec<String>,
    /// The titles of meetings whose answer the server has, and couldn't tell the organizer.
    pub(super) undelivered: Vec<String>,
    /// What the owner should hear, a line each.
    pub messages: Vec<String>,
    /// The new and changed events that repeat in a way that can't be kept.
    short: super::repeats::Short,
}

impl Took {
    /// The server keeps its own version of `title`; the owner's is in the calendar `copy` names.
    fn keeps(&mut self, title: String, copy: Option<String>) {
        self.kept.push(title);
        self.copies.push(copy);
    }
}

/// Whether `href` is a resource inside `collection` on the same origin: the collection's address
/// is a prefix of it at a segment, with something after, and no dot segment (plain or escaped) in
/// what follows. (The host resolves addresses already; this is the engine's own look, as a
/// download is a command's parameter too.)
pub(crate) fn within(collection: &str, href: &str) -> bool {
    let (Some(a), Some(b)) = (origin_of(collection), origin_of(href)) else { return false };
    if a != b || href.len() > MAX_KEY || href.contains(['#', '\\', ' ']) || href.chars().any(char::is_control) {
        return false;
    }
    let prefix = if collection.ends_with('/') { collection.to_string() } else { format!("{collection}/") };
    let Some(rest) = href.strip_prefix(prefix.as_str()) else { return false };
    let path = rest.split('?').next().unwrap_or("");
    !path.is_empty()
        && path.split('/').all(|seg| {
            let seg = seg.to_ascii_lowercase();
            seg != "." && seg != ".." && seg != "%2e" && seg != "%2e%2e" && seg != ".%2e" && seg != "%2e."
        })
}

/// Whether `raw` is a whole `VCALENDAR`: it begins with one and ends it. A document cut short, an
/// error page or nothing at all says nothing of what the resource holds, and is not taken to say
/// that its events are gone.
fn whole_calendar(raw: &str) -> bool {
    let mut lines = raw.trim_start_matches('\u{feff}').lines().map(str::trim).filter(|l| !l.is_empty());
    lines.next().is_some_and(|l| l.eq_ignore_ascii_case("BEGIN:VCALENDAR"))
        && lines.next_back().is_some_and(|l| l.eq_ignore_ascii_case("END:VCALENDAR"))
}

fn apply(s: &mut Session, v: &Value) -> CmdResult {
    let download = v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?;
    // (Nothing of the parameter in the error: it is the server's text, and may be logged.)
    let download: DavDownload = serde_json::from_value(download).map_err(|_| bad("`result` is not what a calendar server's read brings"))?;
    let took = if download.contacts { super::dav_contacts::take_in(s, &download)? } else { take_in(s, &download)? };
    // (What the engine found full is said, unless the host has something worse to say.)
    let problem = if took.full && matches!(download.problem, DavProblem::None | DavProblem::Limits) { DavProblem::Full } else { download.problem };
    Ok(json!({
        "added": took.added, "updated": took.updated, "removed": took.removed, "calendars": took.calendars,
        "sent": took.sent, "refused": took.refused, "kept": took.kept, "copies": took.copies,
        "unanswered": took.unanswered, "unsent": took.unsent, "undelivered": took.undelivered,
        "skipped": took.skipped.saturating_add(download.skipped as usize),
        "problem": serde_json::to_value(problem).unwrap_or(Value::Null),
        "wait": download.wait.min(600), "messages": took.messages,
    }))
}

/// The documents kept as they came, for one taking-in: the account's folder is listed at the
/// first need, and once.
struct Docs<'a> {
    file: Option<&'a std::path::Path>,
    account: Id,
    store: Option<raw::Store>,
}

impl Docs<'_> {
    fn store(&mut self) -> Option<&mut raw::Store> {
        let file = self.file?;
        Some(self.store.get_or_insert_with(|| raw::Store::open(file, self.account)))
    }
}

/// The account a download is for and its servers' settings, when it was read under those it has.
pub(super) fn settings_of(s: &Session, download: &DavDownload) -> Result<(Id, DavServer), CmdError> {
    let owner = super::remote::owner(&s.mailbox, download.account, &download.email)?;
    let account = owner.id;
    let server = owner.dav.clone().ok_or_else(|| fail("this account has no calendar server"))?;
    // A read made under other settings (another user name, server or certificate) is the old
    // server's: nothing of it is taken in, before anything is touched.
    if download.server != server.identity(&owner.email) {
        return Err(fail("this read was made under the calendar server's earlier settings"));
    }
    // And one asked for before the settings were put away or changed, even if they are as they
    // were again: what it knew of the account was forgotten since.
    if download.generation != s.dav_generation.get(&account).copied().unwrap_or(0) {
        return Err(fail("this read was made under the calendar server's earlier settings"));
    }
    Ok((account, server))
}

fn take_in(s: &mut Session, download: &DavDownload) -> Result<Took, CmdError> {
    let (account, server) = settings_of(s, download)?;
    let mut took = Took::default();
    let offset_at = super::remote::offset_of(s);
    let now = s.now();
    let older = documents_by_etag(s, account, &mut took);
    let asked_from = s.dav_asked_from.remove(&account).unwrap_or_default();
    let file = s.path.clone();
    let mut docs = Docs { file: file.as_deref(), account, store: None };
    let mut changed = older;
    let homes = server.home_origins();
    let ok_collection = |href: &str| DavServer::check_home(href).is_ok() && origin_of(href).is_some_and(|o| homes.contains(&o));

    // (Before a listing lets a calendar go: what the server refused to delete is in no doubt.)
    for refused in download.deleted.iter().take(MAX_EVENT_OPS).filter(|d| d.outcome == DavGone::Refused) {
        changed |= still_there(s, account, &refused.href, &mut took);
    }
    if let Some(listing) = &download.listing {
        changed |= take_listing(s, account, listing, &ok_collection, &offset_at, &mut took, file.as_deref());
        if listing.complete {
            s.dav_listed.insert(account, now);
        }
    }
    changed |= take_own(s, account, download);
    let found = found_there(s, account, download);
    changed |= take_created(s, account, &found, true, &offset_at, &mut took);
    changed |= take_created(s, account, &download.created, false, &offset_at, &mut took);
    let shut = shut_out(s, account, &server);
    changed |= take_created(s, account, &shut, false, &offset_at, &mut took);
    changed |= take_deleted(s, account, &download.deleted, &mut took);
    changed |= take_updated(s, account, &download.updated, &offset_at, &mut took);
    changed |= held_back(s, account, download);
    changed |= without_document(s, account, &server, file.as_deref(), &offset_at, &mut took);
    changed |= super::dav_answers::settle(s, account, download, &mut took);
    // (Counted once: each read adds to it. What waits to be sent is looked at once, too. Not what
    // the account has from another server, Microsoft's say.)
    let calendars: HashSet<Id> =
        s.mailbox.calendars.iter().filter(|c| c.origin.account == account && super::remote::from_dav(&s.mailbox, c)).map(|c| c.id).collect();
    let mut room = s
        .mailbox
        .events
        .values()
        .filter(|e| calendars.contains(&e.calendar) && e.origin.account == account && !e.origin.id.is_empty())
        .fold(Room::default(), |r, e| Room { total: r.total.saturating_add(1), text: r.text.saturating_add(text_size(e)) });
    let pending: HashSet<Id> = s.mailbox.event_changes.iter().map(|c| c.event).collect();
    let mut reads = 0usize;
    let mut done: HashSet<&str> = HashSet::new();
    for read in &download.collections {
        // (A collection read twice in one download is taken in once.)
        if !done.insert(read.href.as_str()) {
            took.skipped += 1;
            continue;
        }
        let Some(state) =
            s.mailbox.account(account).and_then(|a| a.dav.as_ref()).and_then(|d| d.collections.iter().find(|c| c.href == read.href)).cloned()
        else {
            took.skipped += 1;
            continue;
        };
        if state.contacts || !ok_collection(&state.href) || read.state != DavReadState::Read {
            continue;
        }
        // (A document that was wanted came, or won't: not where the read stopped short of it.)
        if let Ok(wanted) = s.dav_wanted.get_mut() {
            wanted.retain(|(id, href), _| {
                *id != account || !within(&read.href, href) || !(read.complete || read.changes.iter().any(|c| c.href == *href))
            });
        }
        reads += 1;
        if reads > DavServer::MAX_COLLECTIONS {
            break;
        }
        let Some(calendar) = s.mailbox.calendars.iter().find(|c| c.origin.account == account && c.origin.id == state.href).map(|c| c.id) else {
            took.skipped += 1;
            continue;
        };
        let to = Target { account, calendar, collection: &state.href, now, pending: &pending };
        let read_in = take_read(s, to, read, &offset_at, &mut docs, &mut room, &mut took);
        changed |= read_in.changed;
        // The state moves with what was taken in, and only when all of it was: a change that
        // found no room here is asked for again, from where the token was.
        if !read_in.all {
            continue;
        }
        let token = if read.sync_token.chars().count() <= DavServer::MAX_TOKEN { read.sync_token.clone() } else { String::new() };
        let tag = if read.ctag.chars().count() <= DavServer::MAX_TOKEN { read.ctag.clone() } else { String::new() };
        if let Some(d) = s.mailbox.account_mut(account)?.dav.as_mut()
            && let Some(c) = d.collections.iter_mut().find(|c| c.href == read.href)
        {
            // (What the read went on from was let go of meanwhile, by an undo or a deletion, for the
            // collection to be read whole: this read, asked before, doesn't stand for that.)
            if asked_from.get(&read.href).is_some_and(|(token, ctag)| (token, ctag) != (&c.sync_token, &c.ctag)) {
                continue;
            }
            let new_ctag = if read.complete { tag } else { c.ctag.clone() };
            // (A read that stopped short with nothing to go on from leaves the token where it
            // was: asked again from there, the server answers as it did, and nothing is lost.)
            let token = if read.complete || !token.is_empty() { token } else { c.sync_token.clone() };
            if c.sync_token != token || c.ctag != new_ctag {
                (c.sync_token, c.ctag) = (token, new_ctag);
                changed = true;
            }
        }
    }
    for href in std::mem::take(&mut took.reread) {
        changed |= read_whole(&mut s.mailbox, account, &href);
    }
    if took.told {
        s.forget_history();
    }
    let short = took.short.lines();
    took.messages.extend(short);
    if changed || took.added + took.updated + took.removed + took.calendars > 0 {
        s.dirty = true;
        s.mailbox_changed();
    }
    if download.problem != DavProblem::None {
        // (Nothing that names the account or the server.)
        log::info!("a calendar server's read ended early: {:?}", download.problem);
    }
    Ok(took)
}

/// The documents an earlier version kept don't say which ETag they came with, so none is answered
/// for; and an earlier version of the reader may have made something else of them
/// ([`mailcraft_ical::READER`]). Once for each, every event of the account loses its ETag, and is
/// read again with its document. Whether that was now.
fn documents_by_etag(s: &mut Session, account: Id, took: &mut Took) -> bool {
    let current = |d: &&mut DavServer| d.documents_by_etag && d.reader >= mailcraft_ical::READER;
    let Some(dav) = s.mailbox.account_mut(account).ok().and_then(|a| a.dav.as_mut()).filter(|d| !current(d)) else { return false };
    dav.documents_by_etag = true;
    dav.reader = dav.reader.max(mailcraft_ical::READER);
    let collections: Vec<String> = dav.collections.iter().filter(|c| !c.contacts).map(|c| c.href.clone()).collect();
    let theirs = |o: &Origin| o.account == account && collections.iter().any(|c| within(c, resource_of(&o.id)));
    let ids: Vec<Id> = s.mailbox.events.values().filter(|e| theirs(&e.origin)).map(|e| e.id).collect();
    for id in ids {
        if let Ok(e) = s.mailbox.event_mut(id) {
            e.origin.change_key.clear();
        }
    }
    for base in s.mailbox.event_changes.iter_mut().filter_map(|c| c.base.as_deref_mut()).filter(|b| theirs(&b.origin)) {
        base.origin.change_key.clear();
    }
    // (One event of each collection stands for it, or one that waits to be deleted.)
    let waiting = || s.mailbox.event_changes.iter().map(|c| resource_of(&c.remote));
    let of =
        |c: &String| s.mailbox.events.values().map(|e| resource_of(&e.origin.id)).chain(waiting()).find(|href| within(c, href)).map(str::to_string);
    took.reread.extend(collections.iter().filter_map(of));
    true
}

/// What waits to go to `href`, a calendar the server no longer lists and the settings have no
/// place for (an undo brought it back over the cap): no request names it, so it never would. It
/// is given up and the owner told, as when the server says a resource is gone; an event made here
/// is kept on this computer, as one the server refuses.
fn no_state_gone(s: &mut Session, account: Id, href: &str, offset_at: &dyn Fn(i64) -> i32, took: &mut Took) {
    let ids: HashSet<Id> = s.mailbox.calendars.iter().filter(|c| c.origin.account == account && c.origin.id == href).map(|c| c.id).collect();
    let all = std::mem::take(&mut s.mailbox.event_changes);
    let mailbox = &s.mailbox;
    let of_it =
        |c: &EventChange| c.account == account && (within(href, &c.remote) || mailbox.event(c.event).is_some_and(|e| ids.contains(&e.calendar)));
    let (ended, left): (Vec<EventChange>, Vec<EventChange>) = all.into_iter().partition(of_it);
    s.mailbox.event_changes = left;
    for c in ended {
        took.told = true;
        let title = c.base.as_deref().map(|b| b.title.clone()).or_else(|| s.mailbox.event(c.event).map(|e| e.title.clone())).unwrap_or_default();
        // (A deletion goes silently, as when its calendar goes with a whole listing.)
        // (Without room for a calendar of its own, it stays where it is: the calendar then stays
        // too, as the mailbox's own. Said either way, as a put the server refuses is.)
        if c.kind == EventChangeKind::Create {
            if s.mailbox.event(c.event).is_some() {
                super::remote::keep_on_this_computer(&mut s.mailbox, c.event);
                took.refused.push(title);
            }
        } else if c.kind == EventChangeKind::Update {
            give_up_unread(s, &c, offset_at, took);
        } else if c.kind == EventChangeKind::Respond {
            if c.out.is_none() { &mut took.unsent } else { &mut took.unanswered }.push(title);
        }
        s.dav_sent.remove(&c.event);
    }
}

fn in_quotes(name: &str) -> String {
    format!("\"{}\"", mailcraft_names::shown(name, 60))
}

/// Titles for the owner, the first few.
fn in_a_line(titles: &[String]) -> String {
    const SAID: usize = 5;
    let more = if titles.len() > SAID { ", …" } else { "" };
    format!("{}{more}", titles.iter().take(SAID).map(|t| in_quotes(t)).collect::<Vec<_>>().join(", "))
}

/// The calendars the homes list: each is one here, read-only unless the server lets the account
/// write to it ([`super::remote::dav_addable`]). Whether anything changed. A
/// calendar the server no longer lists goes only when the listing is whole: it said it went to
/// its end, nothing was capped, and every calendar in it was taken in here.
fn take_listing(
    s: &mut Session,
    account: Id,
    listing: &DavListing,
    ok_collection: &dyn Fn(&str) -> bool,
    offset_at: &dyn Fn(i64) -> i32,
    took: &mut Took,
    file: Option<&std::path::Path>,
) -> bool {
    let mut changed = false;
    let mut whole = listing.complete && !listing.capped && listing.calendars.len() <= DavServer::MAX_COLLECTIONS;
    let mut listed: Vec<&mailcraft_model::DavCalendar> = Vec::new();
    for calendar in listing.calendars.iter().take(DavServer::MAX_COLLECTIONS) {
        let events = calendar.components.is_empty() || calendar.components.iter().any(|c| c == "VEVENT");
        if !ok_collection(&calendar.href) {
            // (Never to be held here: but it is a calendar, so the listing is not all there is.)
            took.skipped += 1;
            whole = false;
        } else if events && listed.iter().all(|l| l.href != calendar.href) {
            listed.push(calendar);
        }
    }
    if whole {
        // What the server no longer lists goes (first, so that a calendar that replaces one finds
        // its room), with its events and their documents.
        let keep: HashSet<&str> = listed.iter().map(|l| l.href.as_str()).collect();
        let states = s.mailbox.account(account).and_then(|a| a.dav.as_ref()).into_iter().flat_map(|d| &d.collections);
        // (Also a calendar that an undo brought back without its state, for which there was no room.
        // Only one at an address under the homes' servers: no other server names its calendars so.)
        let here = s.mailbox.calendars.iter().filter(|c| c.origin.account == account && !c.is_subscribed() && ok_collection(&c.origin.id));
        let states: HashSet<String> = states.filter(|c| !c.contacts).map(|c| c.href.clone()).collect();
        let gone: HashSet<String> = states.iter().chain(here.map(|c| &c.origin.id)).filter(|href| !keep.contains(href.as_str())).cloned().collect();
        for href in gone {
            if !states.contains(&href) {
                no_state_gone(s, account, &href, offset_at, took);
            }
            // (What waits for a read to show what the server has of it waits in vain, and what was
            // to be deleted is gone.)
            let asks = |c: &EventChange| c.kind == EventChangeKind::Update && c.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty());
            let deleted = |c: &&EventChange| c.account == account && within(&href, &c.remote) && c.kind == EventChangeKind::Delete;
            let titles: Vec<String> =
                s.mailbox.event_changes.iter().filter(deleted).filter_map(|c| c.base.as_deref()).map(|b| b.title.clone()).collect();
            if let Some(calendar) =
                s.mailbox.calendars.iter().find(|c| c.origin.account == account && c.origin.id == href).filter(|_| !titles.is_empty())
            {
                // (The calendar may only have another address: what was deleted is back with it.)
                took.messages.push(
                    said!(
                        "The calendar {calendar} is no longer at its address on the server, so what you deleted in it wasn't deleted there: {titles}.",
                        calendar = in_quotes(&calendar.name),
                        titles = in_a_line(&titles)
                    )
                    .to_string(),
                );
            }
            let ids: HashSet<Id> = s.mailbox.calendars.iter().filter(|c| c.origin.account == account && c.origin.id == href).map(|c| c.id).collect();
            // (While something else keeps the calendar here, below, what an undone deletion left waiting
            // stays in it too: a copy beside it would be a second one.)
            let in_it = |c: &EventChange| s.mailbox.event(c.event).is_some_and(|e| ids.contains(&e.calendar));
            let stays = s.mailbox.event_changes.iter().any(|c| c.kind != EventChangeKind::Delete && !asks(c) && in_it(c));
            let (ended, left): (Vec<EventChange>, Vec<EventChange>) = std::mem::take(&mut s.mailbox.event_changes).into_iter().partition(|c| {
                let over = c.kind == EventChangeKind::Delete || (asks(c) && !(stays && c.asked));
                c.account == account && within(&href, &c.remote) && over
            });
            s.mailbox.event_changes = left;
            took.told |= !ended.is_empty();
            for c in ended.iter().filter(|c| asks(c)) {
                give_up_unread(s, c, offset_at, took);
            }
            let pending: HashSet<Id> = s.mailbox.event_changes.iter().map(|c| c.event).collect();
            // (Only what the server gave goes, as when the server is put away: anything else in
            // the calendar stays, and the calendar with it, as the mailbox's own.)
            let events: Vec<Id> = s
                .mailbox
                .events
                .values()
                .filter(|e| ids.contains(&e.calendar) && e.origin.account == account && !e.origin.id.is_empty())
                .map(|e| e.id)
                .collect();
            // (A calendar with something in it that waits to be sent, made here and not sent yet
            // too, stays until that is settled: a put the server now refuses keeps it on this
            // computer, and the owner is told.)
            if s.mailbox.events.values().any(|e| ids.contains(&e.calendar) && pending.contains(&e.id)) {
                continue;
            }
            for event in events {
                let _ = s.mailbox.remove_event(event);
                took.removed += 1;
            }
            let in_use: HashSet<Id> = s.mailbox.events.values().map(|e| e.calendar).filter(|c| ids.contains(c)).collect();
            for c in s.mailbox.calendars.iter_mut().filter(|c| in_use.contains(&c.id)) {
                c.origin = Origin::default();
                c.rights = Rights::default();
            }
            // (What was made here and never sent is the mailbox's own with it.)
            let unsent = |e: &&std::sync::Arc<Event>| in_use.contains(&e.calendar) && e.origin.account == account && e.origin.id.is_empty();
            let unsent: Vec<Id> = s.mailbox.events.values().filter(unsent).map(|e| e.id).collect();
            for id in unsent {
                if let Ok(e) = s.mailbox.event_mut(id) {
                    e.origin = Origin::default();
                }
            }
            s.mailbox.calendars.retain(|c| !ids.contains(&c.id) || in_use.contains(&c.id));
            if let Ok(a) = s.mailbox.account_mut(account)
                && let Some(d) = a.dav.as_mut()
            {
                d.collections.retain(|c| c.href != href);
            }
            if let Some(read_in) = s.dav_seen.get_mut(&account) {
                read_in.retain(|_, r| r.collection != href);
            }
            took.calendars += 1;
            changed = true;
        }
    }
    for item in &listed {
        // (No control or format character, as for an event's title.)
        let name: String = mailcraft_names::incoming(&item.name, mailcraft_model::MAX_NAME).unwrap_or_default();
        let name = if name.trim().is_empty() { "Calendar".to_string() } else { name.trim().to_string() };
        // A calendar the mailbox has no room for is not kept, so never read (`DavAsk::no_room`),
        // and that is said.
        let here = s.mailbox.calendars.iter().any(|c| c.origin.account == account && c.origin.id == item.href);
        if !here && s.mailbox.calendars.len() >= MAX_CALENDARS {
            took.skipped += 1;
            took.full = true;
            continue;
        }
        let Ok(a) = s.mailbox.account_mut(account) else { return changed };
        let Some(d) = a.dav.as_mut() else { return changed };
        let room = d.collections.len() < DavServer::MAX_COLLECTIONS;
        match d.collections.iter_mut().find(|c| c.href == item.href) {
            Some(c) => {
                let components: Vec<String> = item.components.iter().take(16).cloned().collect();
                if (&c.name, c.color, c.read_only, c.theirs, &c.components) != (&name, item.color, item.read_only, item.theirs, &components) {
                    (c.name, c.color, c.read_only, c.theirs, c.components) = (name.clone(), item.color, item.read_only, item.theirs, components);
                    changed = true;
                }
            }
            None if room => {
                d.collections.push(DavCollectionState {
                    href: item.href.clone(),
                    name: name.clone(),
                    color: item.color,
                    read_only: item.read_only,
                    theirs: item.theirs,
                    components: item.components.iter().take(16).cloned().collect(),
                    ..Default::default()
                });
                changed = true;
            }
            None => {
                took.skipped += 1;
                continue;
            }
        }
        // (Whether its server tells an organizer the owner's answers (#209); not said, as known.)
        if let Some(schedules) = item.schedules.or(item.read_only.then_some(false))
            && let Some(c) = d.collections.iter_mut().find(|c| c.href == item.href && c.schedules != schedules)
        {
            c.schedules = schedules;
            changed = true;
        }
        // The calendar here.
        let mailbox = &mut s.mailbox;
        match mailbox.calendars.iter().position(|c| c.origin.account == account && c.origin.id == item.href) {
            Some(at) => {
                if let Some(c) = mailbox.calendars.get_mut(at) {
                    let color = item.color.unwrap_or(c.color);
                    if (&c.name, c.color, c.rights) != (&name, color, Rights::Read) {
                        (c.name, c.color, c.rights) = (name.clone(), color, Rights::Read);
                        took.calendars += 1;
                    }
                }
            }
            None if mailbox.calendars.len() < MAX_CALENDARS => {
                // (Read from the start, whatever one before it was read up to: its state may have
                // been kept when that calendar went, as 0.17.1 could.)
                if let Some(d) = mailbox.account_mut(account).ok().and_then(|a| a.dav.as_mut())
                    && let Some(c) = d.collections.iter_mut().find(|c| c.href == item.href)
                {
                    c.sync_token.clear();
                    c.ctag.clear();
                }
                let color = item.color.unwrap_or_else(|| super::calendar::next_color(mailbox));
                let id = mailbox.alloc_id();
                let origin = Origin { account, id: item.href.clone(), ..Default::default() };
                mailbox.calendars.push(Calendar { id, name, color, visible: true, origin, rights: Rights::Read, ..Default::default() });
                took.calendars += 1;
            }
            None => took.skipped += 1,
        }
    }
    if whole {
        sweep(s, account, file);
    }
    changed
}

/// What the account's events from its server take up here: how many, and their text in bytes
/// ([`text_size`]). Both are capped ([`MAX_ACCOUNT_RESOURCES`], [`MAX_ACCOUNT_TEXT`]).
#[derive(Default)]
struct Room {
    total: usize,
    text: usize,
}

impl Room {
    /// An event of `size` went.
    fn gone(&mut self, size: usize) {
        self.total = self.total.saturating_sub(1);
        self.text = self.text.saturating_sub(size);
    }
}

/// The collection a read is of, and where its events go.
struct Target<'a> {
    account: Id,
    calendar: Id,
    collection: &'a str,
    now: i64,
    /// The events with something that waits to be sent: never changed or removed by a read.
    pending: &'a HashSet<Id>,
}

/// What taking in one read came to.
struct ReadIn {
    /// Something here changed.
    changed: bool,
    /// Every change was taken in, or can never be (an address off the collection, a document
    /// that is too large or no calendar): the read's token may be kept. Not when a change found
    /// no room here.
    all: bool,
}

/// Takes in what one collection's read brought.
///
/// A resource is removed here only on the server's word: a change that says it is gone, or a whole
/// listing of the collection ([`DavRead::members`]) that doesn't name it. Never for anything else.
#[allow(clippy::too_many_arguments)]
fn take_read(
    s: &mut Session,
    to: Target<'_>,
    read: &DavRead,
    offset_at: &dyn Fn(i64) -> i32,
    docs: &mut Docs<'_>,
    room: &mut Room,
    took: &mut Took,
) -> ReadIn {
    let Target { account, calendar, collection, now, pending } = to;
    let owner = s.mailbox.account(account).map(|a| a.email.trim().to_string()).unwrap_or_default();
    // What is here of this collection, by key, and the keys of each resource (so that a change
    // looks at its own resource's and not at all).
    let mut here: HashMap<String, Id> = HashMap::new();
    let mut of_resource: HashMap<String, Vec<String>> = HashMap::new();
    // (Only what the server gave: an event without an address is the mailbox's own, and no
    // listing of the server's can say it is gone.)
    for event in s.mailbox.events.values().filter(|e| e.calendar == calendar && e.origin.account == account && !e.origin.id.is_empty()) {
        here.insert(event.origin.id.clone(), event.id);
        of_resource.entry(resource_of(&event.origin.id).to_string()).or_default().push(event.origin.id.clone());
    }
    let before = (took.added, took.updated, took.removed);
    let mut all = read.changes.len() <= MAX_CHANGES;
    let mut named: HashSet<&str> = HashSet::new();
    let mut gave_up = false;
    // Resources deleted here whose deletion waits: not brought back while it does.
    let deleting: HashSet<String> = s
        .mailbox
        .event_changes
        .iter()
        .filter(|c| c.account == account && c.kind == EventChangeKind::Delete)
        .map(|c| resource_of(&c.remote).to_string())
        .collect();
    for change in read.changes.iter().take(MAX_CHANGES) {
        if !within(collection, &change.href) {
            took.skipped += 1;
            continue;
        }
        named.insert(change.href.as_str());
        // What it brings, and whether that is all of it (when not, nothing of it is removed).
        let mut fresh: Vec<(String, Event)> = Vec::new();
        let mut whole = true;
        if !change.gone {
            let raw = change.raw.as_deref().filter(|r| r.len() <= MAX_READ && change.etag.len() <= MAX_KEY);
            let Some(raw) = raw.filter(|r| whole_calendar(r)) else {
                // (Not a calendar this can read: what is here of it stays, and it is not
                // fetched again until it changes.)
                took.skipped += 1;
                remember(s, account, collection, change, now, true);
                gave_up |= unreadable(s, account, &change.href, offset_at, took);
                continue;
            };
            let file = mailcraft_ical::parse(raw, offset_at);
            let events = file.events;
            let parsed = events.len();
            fresh = keyed(&change.href, events);
            // (Each event the document holds came out of it: a part the reader couldn't make out is
            // no word that what was here of it went.)
            let written = raw.lines().filter(|l| l.trim().eq_ignore_ascii_case("BEGIN:VEVENT")).count();
            whole = parsed <= MAX_PER_RESOURCE && fresh.len() == parsed && parsed >= written;
        }
        // (When its events end, for the documents' room: a series is as late as can be.)
        let end = fresh.iter().map(|(_, e)| if e.recurrence.is_some() { i64::MAX } else { e.instants(offset_at).1 }).max().unwrap_or(i64::MIN);
        // (Unless the deletion is given up now: then it comes back as the server has it.)
        if deleting.contains(change.href.as_str()) && !settle_delete(s, account, change, &fresh, offset_at, took) {
            // (Undone, the event goes into the document as the server has it now.)
            read_again(s, account, change, took);
            if let (Some(store), Some(doc)) = (docs.store(), change.raw.as_deref()) {
                store.drop_one(&change.href);
                store.keep(&change.href, &change.etag, doc, end, &|| ends_of(s, account, offset_at));
            }
            continue;
        }
        let old: Vec<(String, Id)> =
            of_resource.get(change.href.as_str()).into_iter().flatten().filter_map(|k| here.get(k).map(|i| (k.clone(), *i))).collect();
        let new_keys: HashSet<String> = fresh.iter().map(|(k, _)| k.clone()).collect();
        for (key, id) in old.iter().filter(|(k, _)| (change.gone || whole) && !new_keys.contains(k)) {
            let size = s.mailbox.event(*id).map_or(0, text_size);
            if (!pending.contains(id) || ((change.gone || waits_for_a_read(s, account, *id)) && gone_there(s, account, *id, offset_at, took)))
                && s.mailbox.remove_event(*id).is_ok()
            {
                here.remove(key);
                if let Some(keys) = of_resource.get_mut(change.href.as_str()) {
                    keys.retain(|k| k != key);
                }
                room.gone(size);
                took.removed += 1;
            }
        }
        let gives = !fresh.is_empty();
        let own_days: Vec<i64> = fresh.iter().filter(|(_, e)| !e.cancelled).filter_map(|(_, e)| e.origin.original).collect();
        let mut partly = false;
        for (key, mut event) in fresh {
            event.calendar = calendar;
            event.origin = Origin {
                account,
                id: key.clone(),
                change_key: change.etag.clone(),
                series: if key == change.href { String::new() } else { change.href.clone() },
                guest: !owner.is_empty()
                    && event.organizer.as_ref().is_some_and(|o| !o.email.trim().is_empty() && !o.email.trim().eq_ignore_ascii_case(&owner)),
                occurrence: None,
                // (When its series has a changed day, as the reader made it out: an invitation to
                // that day names it by it.)
                original: event.origin.original,
            };
            tidy(&mut event);
            let size = text_size(&event);
            match here.get(&key).copied() {
                Some(id) if pending.contains(&id) && !settle_update(s, account, id, &event, &own_days, offset_at, took) => {
                    read_again(s, account, change, took);
                }
                Some(id) => {
                    event.id = id;
                    let old = s.mailbox.event(id).map_or(0, text_size);
                    if s.mailbox.event(id) == Some(&event) {
                        // (As it was.)
                    } else if room.text.saturating_sub(old).saturating_add(size) > MAX_ACCOUNT_TEXT {
                        // (No room for the new version: the one here stays as it is, and the new
                        // one is asked for again.)
                        took.skipped += 1;
                        took.full = true;
                        all = false;
                        partly = true;
                    } else if let Ok(slot) = s.mailbox.event_mut(id) {
                        if !super::repeats::known(slot, &event) {
                            took.short.add(&event);
                        }
                        *slot = event;
                        room.text = room.text.saturating_sub(old).saturating_add(size);
                        took.updated += 1;
                    }
                }
                None if room.total < MAX_ACCOUNT_RESOURCES && room.text.saturating_add(size) <= MAX_ACCOUNT_TEXT => {
                    took.short.add(&event);
                    if let Ok(id) = s.mailbox.add_event(event) {
                        of_resource.entry(change.href.clone()).or_default().push(key.clone());
                        here.insert(key, id);
                        room.total = room.total.saturating_add(1);
                        room.text = room.text.saturating_add(size);
                        took.added += 1;
                    }
                }
                None => {
                    // (No room: asked for again, so the token stays; and said.)
                    took.skipped += 1;
                    took.full = true;
                    all = false;
                    partly = true;
                }
            }
        }
        if change.gone {
            forget_seen(s, account, &change.href);
        } else if partly {
            // Not all of it is here: it isn't named as here under its ETag, so that it is fetched
            // again (and nothing of it remembered as read).
            for key in of_resource.get(change.href.as_str()).into_iter().flatten() {
                if let Some(id) = here.get(key)
                    && let Ok(event) = s.mailbox.event_mut(*id)
                {
                    event.origin.change_key.clear();
                }
            }
            forget_seen(s, account, &change.href);
        } else {
            remember(s, account, collection, change, now, !gives);
        }
        if let Some(store) = docs.store() {
            store.drop_one(&change.href);
            // (Kept for an event to be edited by: a document that gave none is not kept.)
            if let Some(doc) = change.raw.as_deref().filter(|_| !change.gone && gives) {
                // (What is asked of the events when there is no room is how they are now, once.)
                store.keep(&change.href, &change.etag, doc, end, &|| ends_of(s, account, offset_at));
            }
        }
    }
    // What a whole listing of the collection doesn't name is gone: a resource goes whole, its
    // series, its changed occurrences and all, unless something here waits to be sent for it.
    if let Some(members) = read.members.as_ref().filter(|m| m.len() <= MAX_RESOURCES) {
        let present: HashSet<&str> = members.iter().map(String::as_str).chain(named.iter().copied()).collect();
        // (What is held of the collection now: a listing that takes all of it is believed, but its
        // token and change tag are not kept, so that the next run looks again.)
        let held: usize = of_resource.values().map(Vec::len).sum();
        let mut swept = 0usize;
        let gone: Vec<String> = of_resource
            .iter()
            .filter(|(resource, keys)| {
                // (A change waiting for it can't go up any more: it is given up below.)
                let only_changed = |id: &Id| !s.mailbox.event_changes.iter().any(|c| c.event == *id && c.kind != EventChangeKind::Update);
                !present.contains(resource.as_str())
                    && !keys.is_empty()
                    && keys.iter().all(|k| here.get(k).is_some_and(|id| !pending.contains(id) || only_changed(id)))
            })
            .map(|(resource, _)| resource.clone())
            .collect();
        // A deletion waiting for a resource that is gone is done.
        let done = |c: &EventChange| {
            c.account == account && c.kind == EventChangeKind::Delete && within(collection, &c.remote) && !present.contains(resource_of(&c.remote))
        };
        took.told |= s.mailbox.event_changes.iter().any(done);
        s.mailbox.event_changes.retain(|c| !done(c));
        for resource in gone {
            for key in of_resource.get(&resource).into_iter().flatten() {
                let Some(id) = here.get(key) else { continue };
                let size = s.mailbox.event(*id).map_or(0, text_size);
                if gone_there(s, account, *id, offset_at, took) && s.mailbox.remove_event(*id).is_ok() {
                    room.gone(size);
                    took.removed += 1;
                    swept += 1;
                }
            }
            if let Some(store) = docs.store() {
                store.drop_one(&resource);
            }
        }
        if held > 0 && swept == held {
            all = false;
        }
        if let Some(read_in) = s.dav_seen.get_mut(&account) {
            read_in.retain(|href, r| r.collection != collection || present.contains(href.as_str()));
        }
    }
    ReadIn { changed: gave_up || (took.added, took.updated, took.removed) != before, all }
}

/// Remembers a resource read in that no event here can be told by: one without an ETag (so that
/// it is read again after a day) or one that gave no event (so that it is not fetched again until
/// it changes). Anything else is forgotten.
fn remember(s: &mut Session, account: Id, collection: &str, change: &DavChange, now: i64, bare: bool) {
    if !bare && !change.etag.is_empty() {
        forget_seen(s, account, &change.href);
        return;
    }
    let read_in = s.dav_seen.entry(account).or_default();
    if read_in.len() < MAX_SEEN || read_in.contains_key(&change.href) {
        // (An ETag past the cap is none: the resource is then read again after a day.)
        let etag = if change.etag.len() <= MAX_KEY { change.etag.clone() } else { String::new() };
        let seen = Seen { collection: collection.to_string(), etag, at: now, bare };
        read_in.insert(change.href.clone(), seen);
    }
}

fn forget_seen(s: &mut Session, account: Id, href: &str) {
    if let Some(read_in) = s.dav_seen.get_mut(&account) {
        read_in.remove(href);
    }
}

/// The end of each of the account's events that has a kept document, by the document's name, as
/// the events are now (a series that never ends is as late as can be).
fn ends_of(s: &Session, account: Id, offset_at: &dyn Fn(i64) -> i32) -> HashMap<String, i64> {
    let mut ends: HashMap<String, i64> = HashMap::new();
    for e in s.mailbox.events.values().filter(|e| e.origin.account == account && !e.origin.id.is_empty()) {
        let end = if e.recurrence.is_some() { i64::MAX } else { e.instants(offset_at).1 };
        let slot = ends.entry(raw::name_of(resource_of(&e.origin.id))).or_insert(i64::MIN);
        *slot = (*slot).max(end);
    }
    ends
}

/// Lets go of the documents no event names any more, nor a deletion that waits (undone, its event
/// is put again, into its document).
pub(crate) fn sweep(s: &Session, account: Id, file: Option<&std::path::Path>) {
    let Some(file) = file else { return };
    let named: HashSet<String> = s
        .mailbox
        .events
        .values()
        .filter(|e| e.origin.account == account && !e.origin.id.is_empty())
        .map(|e| resource_of(&e.origin.id))
        .chain(s.mailbox.event_changes.iter().filter(|c| c.account == account && !c.remote.is_empty()).map(|c| resource_of(&c.remote)))
        .map(str::to_string)
        .collect();
    raw::sweep(file, account, &named);
}

/// The events of one resource under the keys they are kept by: the first that is not a changed
/// occurrence under the resource's address (the series, or the event), the others under it and
/// `#` and their own uid. At most [`MAX_PER_RESOURCE`], none twice, none whose key is too long.
pub(super) fn keyed(href: &str, events: Vec<Event>) -> Vec<(String, Event)> {
    let uids: HashSet<String> = events.iter().map(|e| e.uid.clone()).collect();
    let (mut main, mut others): (Vec<Event>, Vec<Event>) =
        events.into_iter().take(MAX_PER_RESOURCE).partition(|e| !e.uid.split_once('#').is_some_and(|(base, _)| uids.contains(base)));
    main.append(&mut others);
    let mut out: Vec<(String, Event)> = Vec::new();
    let mut keys: HashSet<String> = HashSet::new();
    for (n, event) in main.into_iter().enumerate() {
        let key = if n == 0 { href.to_string() } else { format!("{href}#{}", if event.uid.is_empty() { n.to_string() } else { event.uid.clone() }) };
        if key.len() <= MAX_KEY && keys.insert(key.clone()) {
            out.push((key, event));
        }
    }
    out
}

/// A server's event cut to what the mailbox keeps: no control or format character (a
/// right-to-left override makes a title read as something else), every text capped, as for a
/// subscribed calendar.
pub(super) fn tidy(event: &mut Event) {
    let line = |text: &str| mailcraft_names::incoming(text, MAX_LINE).unwrap_or_default();
    let plain =
        |text: &str, max: usize| -> String { text.chars().filter(|c| !c.is_control() && !mailcraft_names::is_format(*c)).take(max).collect() };
    event.title = line(&event.title);
    event.location = line(&event.location);
    event.description = event
        .description
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !(c.is_control() || mailcraft_names::is_format(*c)))
        .take(MAX_NOTE)
        .collect();
    // (What is taken out of it leaves a mark: it is not the whole of it any more, [`is_still`].)
    let mark = |c: char| if c.is_control() || mailcraft_names::is_format(c) { char::REPLACEMENT_CHARACTER } else { c };
    event.uid = event.uid.chars().map(mark).take(MAX_KEY).collect();
    event.start_zone = plain(&event.start_zone, MAX_LINE);
    event.end_zone = plain(&event.end_zone, MAX_LINE);
    event.categories = event.categories.iter().filter_map(|c| mailcraft_names::incoming(c, MAX_LINE)).take(MAX_CATEGORIES).collect();
    event.attendees.truncate(MAX_ATTENDEES);
    for person in event.organizer.iter_mut().chain(event.attendees.iter_mut().map(|a| &mut a.address)) {
        person.name = line(&person.name);
        person.email = plain(&person.email, MAX_LINE);
    }
    if let Some(online) = event.online.as_mut() {
        online.join_url = plain(&online.join_url, MAX_KEY);
    }
    event.exceptions.truncate(MAX_EXCEPTIONS);
}

/// Whether a change from `before` to `after` writes a text over one of the server's (`theirs`: the
/// event as it has it) that [`tidy`] may have cut on the way in: the rest of it would be lost
/// there. (One exactly as long as what is kept counts too: nothing here tells the two apart.)
pub(crate) fn writes_over_cut(theirs: &Event, before: &Event, after: &Event) -> bool {
    let writes = |text: fn(&Event) -> &str| text(before) != text(after) && text(theirs) != text(after);
    (writes(|e| &e.title) && line_cut(&theirs.title))
        || (writes(|e| &e.location) && line_cut(&theirs.location))
        || (writes(|e| &e.description) && theirs.description.chars().count() >= MAX_NOTE)
        || (before.categories != after.categories && theirs.categories != after.categories && categories_cut(theirs))
}

/// `event` as it comes back from the server ([`tidy`]): what was made here may hold what is cut
/// away on the way in (two spaces in a title, a joiner in a note), and is the same event all the same.
fn tidied(event: &Event) -> Event {
    let mut event = event.clone();
    tidy(&mut event);
    event
}

/// Whether what the server has now is `ours` as it was: the same event, by its `UID` (another
/// program may have put another one at its address), that says the same. Never by a `UID` that
/// isn't kept whole ([`tidy`]): another's could have been cut to the same.
fn is_still(ours: &Event, theirs: &Event, offset_at: &dyn Fn(i64) -> i32) -> bool {
    let whole = !theirs.uid.contains(char::REPLACEMENT_CHARACTER) && theirs.uid.chars().count() < MAX_KEY;
    let mut ours = tidied(ours);
    let first = super::calendar::start_there(&ours, offset_at);
    // (How a rule counts its days is read only where that says anything of a series from its start.)
    if let Some(rule) = &mut ours.recurrence {
        rule.skip_short_months &= rule.meets_short_months(first);
        rule.start_counts &= !rule.names(first);
        if rule.same_weeks(Some(first), mailcraft_time::Weekday::Mon) {
            rule.week_start = mailcraft_time::Weekday::Mon;
        }
    }
    whole && same_uid(&ours, theirs) && !super::remote::dav_differs(&ours, theirs, offset_at)
}

/// Whether two events are one by the `UID` they have on the server, as [`tidy`] leaves it. (Two
/// without any can't be told apart by it.)
fn same_uid(a: &Event, b: &Event) -> bool {
    let uid = |e: &Event| sent_uid(&tidied(e));
    a.uid.trim().is_empty() && b.uid.trim().is_empty() || uid(a) == uid(b)
}

/// The bytes of text an event of the server's takes up here, counted against [`MAX_ACCOUNT_TEXT`]
/// (each skipped day as the size of a date).
pub(crate) fn text_size(e: &Event) -> usize {
    let people = e
        .organizer
        .iter()
        .chain(e.attendees.iter().map(|a| &a.address))
        .fold(0usize, |n, p| n.saturating_add(p.name.len()).saturating_add(p.email.len()));
    let categories = e.categories.iter().fold(0usize, |n, c| n.saturating_add(c.len()));
    [
        e.title.len(),
        e.location.len(),
        e.description.len(),
        e.uid.len(),
        e.start_zone.len(),
        e.end_zone.len(),
        e.origin.id.len(),
        e.origin.change_key.len(),
        e.origin.series.len(),
        e.online.as_ref().map_or(0, |o| o.join_url.len()),
        e.exceptions.len().saturating_mul(std::mem::size_of::<mailcraft_time::Date>()),
        people,
        categories,
    ]
    .iter()
    .fold(0usize, |n, part| n.saturating_add(*part))
}

/// The refusal of a change whose document can't be looked at while `folder`, one of the documents', isn't a
/// folder of its own: waiting doesn't help.
pub(super) fn no_folder(folder: &std::path::Path) -> CmdError {
    failed!(
        "{folder} is a link or a file where MailCraft keeps a folder of calendar and contacts documents, so nothing is read or kept there. Put a folder back in its place.",
        folder = folder.display().to_string()
    )
}

/// The kept documents, where there is a place to keep them.
#[cfg(not(target_arch = "wasm32"))]
pub(super) mod raw {
    pub(super) use crate::dav_raw::{Store, has_untagged, name_of, sweep};
    pub(in crate::cmd) use crate::dav_raw::{elsewhere, has, read, unreadable_now};
}

/// Without a folder to keep them in (the browser): none is kept.
#[cfg(target_arch = "wasm32")]
pub(super) mod raw {
    use std::collections::{HashMap, HashSet};
    use std::path::Path;
    pub(super) fn name_of(href: &str) -> String {
        href.to_string()
    }
    pub(super) struct Store;
    impl Store {
        pub(super) fn open(_: &Path, _: u64) -> Store {
            Store
        }
        pub(super) fn drop_one(&mut self, _: &str) {}
        pub(super) fn keep(&mut self, _: &str, _: &str, _: &str, _: i64, _: &dyn Fn() -> HashMap<String, i64>) -> bool {
            false
        }
    }
    pub(super) fn has_untagged(_: &Path, _: mailcraft_model::Id, _: &str) -> bool {
        false
    }
    pub(super) fn sweep(_: &Path, _: u64, _: &HashSet<String>) {}
    pub(in crate::cmd) fn read(_: &Path, _: mailcraft_model::Id, _: &str, _: &str) -> Option<String> {
        None
    }
    pub(in crate::cmd) fn elsewhere(_: &Path, _: mailcraft_model::Id) -> Option<std::path::PathBuf> {
        None
    }
    pub(in crate::cmd) fn unreadable_now(_: &Path, _: mailcraft_model::Id) -> bool {
        false
    }
    pub(in crate::cmd) fn has(_: &Path, _: mailcraft_model::Id, _: &str, _: &str) -> bool {
        false
    }
}
