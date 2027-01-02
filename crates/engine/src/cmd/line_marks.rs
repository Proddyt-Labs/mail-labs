// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts and events of a contacts or calendar server that an earlier version read with a `\r`,
//! in characters, at the end of their lines (#3439). Some servers write a Windows line break as
//! `\r\n` in characters, and the `\r` was kept. Their server doesn't send them again, as they
//! haven't changed there, so they are put right here, once the mailbox is opened.
//!
//! **From the server's own words.** What the server sent is kept beside the mailbox
//! ([`crate::dav_cards`], [`crate::dav_raw`]) and is read again: a text that differs from it by such
//! marks alone becomes what it says now. A path (`C:\reports`) stays, and nothing is guessed. An
//! event whose document isn't kept is asked for again; a contact without its card is anyway
//! ([`super::dav_contacts`]). Of a subscribed calendar nothing is kept: its file is asked for once
//! more, whatever its server says of it having changed ([`mailcraft_ical::READER`]).
//!
//! **No change of the owner's.** The mailbox's items are put right in place: nothing is noted for a
//! server. Where a change waits to be sent, the server's copy it was made on is put right with it, so
//! that the two still differ in what the owner changed and in nothing else. What was sent and may have
//! arrived is kept as the server has it: a text the owner had changed went there with its marks.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactField};
use mailcraft_model::remote::EventChangeKind;
use mailcraft_model::{Contact, DavChange, Event, Id, Mailbox, Origin, PostalAddress, origin_of};

use super::dav_sync::{keyed, raw, resource_of, tidy};
use crate::Session;

const MARK: &str = "\\r";

/// Whether `was` is `now` but for the marks at the ends of its lines (of its words, in a text of
/// one line). A line break that one of them has and the other hasn't is a change, not a mark.
fn only_marks(was: &str, now: &str) -> bool {
    if was == now || !was.contains(MARK) {
        return false;
    }
    let same = |was: &[&str], now: &[&str]| was.len() == now.len() && was.iter().zip(now).all(|(w, n)| w == n || w.strip_suffix(MARK) == Some(n));
    if !was.contains('\n') {
        // (A mark alone is an empty line between two: its space is kept by some texts, and not by others.)
        let all = |text| str::split(text, ' ').collect::<Vec<_>>();
        let words = |text| all(text).into_iter().filter(|w| *w != MARK).collect::<Vec<_>>();
        let (bare_was, bare_now) = (words(was), words(now));
        return same(&all(was), &all(now)) || same(&bare_was, &bare_now) || (bare_was.is_empty() && bare_now == [""]);
    }
    same(&was.split('\n').collect::<Vec<_>>(), &now.split('\n').collect::<Vec<_>>())
}

/// [`only_marks`] of a contact's texts, which are read without the white space at their ends: a mark
/// there had kept it. (An event's keep theirs, so an empty line gone from one is a change.)
fn only_marks_in_card(was: &str, now: &str) -> bool {
    // (A mark that `now` has there may be one of the card's own, which then stays.)
    let (mut bare_was, mut nows) = (was, vec![now]);
    // (Alone on the last line, or after white space at the end of it.)
    if was.strip_suffix(MARK).is_some_and(|rest| rest.ends_with(char::is_whitespace)) {
        bare_was = bare_end(bare_was);
        nows.push(bare_end(now));
    }
    if was.strip_prefix(MARK).is_some_and(|rest| ends_a_line(was, rest)) {
        bare_was = bare_start(bare_was);
        nows.extend(nows.clone().into_iter().map(bare_start));
    }
    only_marks(was, now) || (bare_was != was && nows.into_iter().any(|now| bare_was == now || only_marks(bare_was, now)))
}

/// Whether what stands before `rest`, in the text `all`, is at the end of a line there (of a word, in
/// a text of one line).
fn ends_a_line(all: &str, rest: &str) -> bool {
    rest.starts_with(if all.contains('\n') { '\n' } else { ' ' })
}

/// `text` without the white space at its end and the marks that stand after any.
fn bare_end(text: &str) -> &str {
    let mut text = text.trim_end();
    while let Some(rest) = text.strip_suffix(MARK).filter(|rest| rest.is_empty() || rest.ends_with(char::is_whitespace)) {
        text = rest.trim_end();
    }
    text
}

/// `text` without the white space and the lines that are a mark alone at its start.
fn bare_start(text: &str) -> &str {
    let (all, mut text) = (text, text.trim_start());
    while let Some(rest) = text.strip_prefix(MARK).filter(|rest| rest.is_empty() || ends_a_line(all, rest)) {
        text = rest.trim_start();
    }
    text
}

/// The words of `texts` that end in `\r`.
fn marked_words<'a>(texts: impl IntoIterator<Item = &'a String>) -> HashSet<String> {
    texts.into_iter().flat_map(|t| t.split(['\n', ' '])).filter(|w| w.ends_with(MARK)).map(str::to_owned).collect()
}

/// What the owner made of a text that had marks at its line breaks (spaces, in a text of one
/// line), without them. A word of `own`, those the server's text ends in `\r` itself, stays, and so
/// does what the owner wrote at the very end, unless it is one of `were`, the words as they were read.
fn unmarked(text: &mut String, were: &HashSet<String>, own: &HashSet<String>) {
    if !text.contains(MARK) {
        return;
    }
    let at = if text.contains('\n') { "\n" } else { " " };
    let last = text.matches(at).count();
    let bare = |(i, part): (usize, &str)| -> String {
        let word = part.rsplit(' ').next().unwrap_or(part);
        let stays = own.contains(word) || (i == last && !were.contains(word));
        part.strip_suffix(MARK).filter(|_| !stays).unwrap_or(part).to_owned()
    };
    *text = text.split(at).enumerate().map(bare).collect::<Vec<_>>().join(at);
}

/// Puts right what an earlier version read of the contacts and calendar servers' items. How many
/// were.
pub(super) fn put_right(s: &mut Session) -> usize {
    contacts(s).saturating_add(events(s))
}

// ---- contacts -------------------------------------------------------------------------------

fn address(a: &mut PostalAddress) -> [&mut String; 6] {
    [&mut a.label, &mut a.street, &mut a.city, &mut a.region, &mut a.postal_code, &mut a.country]
}

/// The texts of field `f` of a contact.
fn texts(f: ContactField, c: &mut Contact) -> Vec<&mut String> {
    match f {
        ContactField::DisplayName => vec![&mut c.display_name],
        ContactField::First => vec![&mut c.first],
        ContactField::Middle => vec![&mut c.middle],
        ContactField::Last => vec![&mut c.last],
        ContactField::Nickname => vec![&mut c.nickname],
        ContactField::Company => vec![&mut c.company],
        ContactField::Title => vec![&mut c.title],
        ContactField::Department => vec![&mut c.department],
        ContactField::Notes => vec![&mut c.notes],
        ContactField::Emails => c.emails.iter_mut().flat_map(|l| [&mut l.label, &mut l.value]).collect(),
        ContactField::Phones => c.phones.iter_mut().flat_map(|l| [&mut l.label, &mut l.value]).collect(),
        ContactField::Addresses => c.addresses.iter_mut().flat_map(address).collect(),
        ContactField::Websites => c.websites.iter_mut().collect(),
        ContactField::Categories => c.categories.iter_mut().collect(),
        ContactField::Birthday => Vec::new(),
    }
}

/// The fields of `was`, the server's copy as it was read, that are `now`'s but for marks.
fn marked_fields(was: &mut Contact, now: &mut Contact) -> Vec<ContactField> {
    let differs = |f: &ContactField| {
        let (was, now) = (texts(*f, was), texts(*f, now));
        was.len() == now.len() && was.iter().zip(&now).any(|(a, b)| a != b) && was.iter().zip(&now).all(|(a, b)| a == b || only_marks_in_card(a, b))
    };
    ContactField::ALL.into_iter().filter(differs).collect()
}

/// The contact, when a text of it has marks.
fn marked((id, mut c): (Id, Contact)) -> Option<(Id, Contact)> {
    let any = ContactField::ALL.into_iter().any(|f| texts(f, &mut c).iter().any(|t| t.contains(MARK)));
    any.then_some((id, c))
}

/// `c`, which has the fields `right` as the server's copy `was` had them or as the owner changed
/// them since, with those of `now`.
fn put_contact(c: &mut Contact, right: &[ContactField], was: &Contact, now: &Contact) {
    let words = |f: ContactField, of: &Contact| marked_words(texts(f, &mut of.clone()).into_iter().map(|t| &*t));
    for f in right {
        if f.differs(c, was) {
            let (were, own) = (words(*f, was), words(*f, now));
            texts(*f, c).into_iter().for_each(|t| unmarked(t, &were, &own));
        } else {
            f.copy(now, c);
        }
    }
}

/// `card`, which was sent and may have arrived, as the server has it then: the fields that had not
/// been changed with those of `now`, and the others with their marks, which went there in words. A
/// part of an address (a street) that had not been changed went as it was.
fn put_sent(card: &mut Contact, right: &[ContactField], was: &Contact, now: &Contact) {
    for f in right {
        if !f.differs(card, was) {
            f.copy(now, card);
        } else if *f == ContactField::Addresses {
            // (An address the owner added went as new text, marks and all.)
            let from = mailcraft_vcard::kept_addresses(&was.addresses, &card.addresses);
            for (sent, at) in card.addresses.iter_mut().zip(from).filter_map(|(a, at)| Some((a, at?))) {
                let (Some(mut was), Some(mut now)) = (was.addresses.get(at).cloned(), now.addresses.get(at).cloned()) else { continue };
                for ((part, was), now) in address(sent).into_iter().zip(address(&mut was)).zip(address(&mut now)) {
                    if part == was && only_marks_in_card(was, now) {
                        part.clone_from(now);
                    }
                }
            }
        }
    }
}

fn contacts(s: &mut Session) -> usize {
    let Some(file) = s.path.clone() else { return 0 };
    let ours = |mailbox: &Mailbox, o: &Origin| {
        origin_of(&o.id).is_some() && mailbox.account(o.account).is_some_and(mailcraft_model::Account::contacts_in_dav)
    };
    let noted: HashMap<Id, &ContactChange> = s.mailbox.contact_changes.iter().map(|n| (n.contact, n)).collect();
    // The server's copy of each: the one a waiting change was made on, else the contact.
    let bases = s.mailbox.contact_changes.iter().filter_map(|n| n.base.as_deref().map(|b| (n.contact, b)));
    let plain = s.mailbox.contacts.values().filter(|c| !noted.contains_key(&c.id)).map(|c| (c.id, &**c));
    let found: Vec<(Id, Contact)> =
        bases.chain(plain).filter(|(_, c)| ours(&s.mailbox, &c.origin)).map(|(id, c)| (id, c.clone())).filter_map(marked).collect();
    let mut done = 0usize;
    for (id, mut was) in found {
        let Some((etag, raw)) = crate::dav_cards::read_any(&file, was.origin.account, &was.origin.id) else { continue };
        let card = DavChange { href: was.origin.id.clone(), etag, raw: Some(raw), gone: false };
        let Some((mut now, _)) = super::dav_contacts::person_of(&card) else { continue };
        let right = marked_fields(&mut was, &mut now);
        if right.is_empty() {
            continue;
        }
        done = done.saturating_add(1);
        if let Ok(c) = s.mailbox.contact_mut(id) {
            put_contact(c, &right, &was, &now);
        }
        if let Some(note) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == id) {
            let (sent, card) = note.unsure.as_deref_mut().map(|u| (u.sent.as_deref_mut(), u.card.as_deref_mut())).unwrap_or_default();
            // (`sent` is the contact as it was here: a change since is told by it.)
            for c in note.base.as_deref_mut().into_iter().chain(sent) {
                put_contact(c, &right, &was, &now);
            }
            if let Some(card) = card {
                put_sent(card, &right, &was, &now);
            }
        }
        // (Whoever took the marks out by hand has nothing left to send.)
        let Some(here) = s.mailbox.contact(id).cloned() else { continue };
        s.mailbox.contact_changes.retain_mut(|n| {
            let Some(base) = n.base.as_deref().filter(|_| n.contact == id && n.kind == ContactChangeKind::Change) else { return true };
            n.fields = ContactField::changed(base, &here);
            !n.fields.is_empty() || n.unsure.is_some()
        });
    }
    done
}

// ---- events ---------------------------------------------------------------------------------

/// The texts of an event that are read from a document's own.
const TEXTS: [fn(&mut Event) -> &mut String; 3] = [|e| &mut e.title, |e| &mut e.location, |e| &mut e.description];

fn marked_event(e: &Event) -> bool {
    [&e.title, &e.location, &e.description].into_iter().chain(&e.categories).any(|t| t.contains(MARK))
}

/// `e`, which has the texts of the server's copy `was` or what the owner made of them since, with
/// those of `now` that differ by marks alone. Whether any did. `sent`: it was sent and may have
/// arrived; what the owner had changed of it is on the server with its marks, and stays.
fn put_event(e: &mut Event, was: &Event, now: &Event, sent: bool) -> bool {
    let (mut was, mut now, mut any) = (was.clone(), now.clone(), false);
    for text in TEXTS {
        if !only_marks(text(&mut was), text(&mut now)) {
            continue;
        }
        any = true;
        if text(e) == text(&mut was) {
            text(e).clone_from(text(&mut now));
        } else if !sent {
            let (were, own) = (marked_words([&*text(&mut was)]), marked_words([&*text(&mut now)]));
            unmarked(text(e), &were, &own);
        }
    }
    let names = || was.categories.iter().zip(&now.categories);
    if was.categories.len() == now.categories.len() && was.categories != now.categories && names().all(|(a, b)| a == b || only_marks(a, b)) {
        any = true;
        if !sent || e.categories == was.categories {
            for name in &mut e.categories {
                if let Some((_, right)) = was.categories.iter().zip(&now.categories).find(|(was, _)| *was == name) {
                    name.clone_from(right);
                }
            }
        }
    }
    any
}

/// [`put_event`] for event `id` and all that is noted of a change of it that waits.
fn put_event_and_changes(mailbox: &mut Mailbox, id: Id, was: &Event, now: &Event) {
    if let Ok(e) = mailbox.event_mut(id) {
        put_event(e, was, now, false);
    }
    for change in mailbox.event_changes.iter_mut().filter(|c| c.event == id) {
        if let Some(base) = change.base.as_deref_mut() {
            put_event(base, was, now, false);
        }
        for e in &mut change.tried {
            put_event(e, was, now, true);
        }
    }
}

/// The server's version `theirs` of event `id` came, for which the change at `at` waits: what that
/// was made on is put right from it where no document was kept to do so by.
pub(super) fn put_waiting(mailbox: &mut Mailbox, id: Id, at: usize, theirs: &Event) {
    if let Some(base) = mailbox.event_changes.get(at).and_then(|c| c.base.as_deref()).filter(|b| marked_event(b)).cloned() {
        put_event_and_changes(mailbox, id, &base, theirs);
    }
}

/// The events of the document kept for `href`, by the names they are kept under.
fn document(s: &Session, file: &Path, account: Id, href: &str) -> Option<HashMap<String, Event>> {
    let raw = raw::read(file, account, href, "")?;
    let mut events = keyed(href, mailcraft_ical::parse(&raw, &super::remote::offset_of(s)).events);
    events.iter_mut().for_each(|(_, e)| tidy(e));
    Some(events.into_iter().collect())
}

fn events(s: &mut Session) -> usize {
    let Some(file) = s.path.clone() else { return 0 };
    let calendars: HashSet<Id> = s.mailbox.calendars.iter().filter(|c| super::remote::from_dav(&s.mailbox, c)).map(|c| c.id).collect();
    let noted: HashSet<Id> = s.mailbox.event_changes.iter().filter(|c| c.base.is_some()).map(|c| c.event).collect();
    let bases = s.mailbox.event_changes.iter().filter_map(|c| c.base.as_deref().map(|b| (c.event, b)));
    let plain = s.mailbox.events.values().filter(|e| !noted.contains(&e.id)).map(|e| (e.id, &**e));
    let found: Vec<(Id, Event)> = bases
        .chain(plain)
        .filter(|(_, e)| calendars.contains(&e.calendar) && !e.origin.id.is_empty() && marked_event(e))
        .map(|(id, e)| (id, e.clone()))
        .collect();
    // (A series and its changed days are of one document.)
    let mut read: HashMap<(Id, String), Option<HashMap<String, Event>>> = HashMap::new();
    let mut done = 0usize;
    for (id, was) in found {
        let (account, href) = (was.origin.account, resource_of(&was.origin.id).to_string());
        let events = read.entry((account, href)).or_insert_with_key(|(account, href)| document(s, &file, *account, href));
        let Some(now) = events.as_ref().and_then(|events| events.get(&was.origin.id)) else {
            // (Without an ETag it is read again as it is.)
            if !was.origin.change_key.is_empty() {
                s.want_document(&was);
            }
            continue;
        };
        if !put_event(&mut was.clone(), &was, now, false) {
            continue;
        }
        done = done.saturating_add(1);
        put_event_and_changes(&mut s.mailbox, id, &was, now);
        // (Whoever took the marks out by hand has nothing left to send.)
        let Some(here) = s.mailbox.event(id).cloned() else { continue };
        let offset_at = super::remote::offset_of(s);
        s.mailbox.event_changes.retain(|c| {
            let sent = c.event != id || c.kind != EventChangeKind::Update || !c.tried.is_empty() || c.asked;
            sent || c.base.as_deref().is_none_or(|base| !super::remote::changed_fields(base, &here, &offset_at).is_empty())
        });
    }
    done
}

#[cfg(test)]
#[path = "line_marks_tests.rs"]
mod tests;
