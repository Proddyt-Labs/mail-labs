// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An invitation somebody passed on, in an account whose server keeps its calendar (#3465).
//!
//! The server puts a meeting on the calendar when the organizer invites the owner. One that a
//! colleague passes on as a file it leaves alone, and an answer that waits for the server waits
//! for ever. Such an invitation, and no other, is answered as in an account whose calendar is kept
//! here: by mail to the organizer, with the meeting in a calendar on this computer. Only when the
//! message isn't from the organizer, and only once the server was asked about the day of the
//! meeting since the message came and hasn't got it ([`by_mail`]). When the server shows the
//! meeting after all, the copy on this computer goes ([`merge_copies`]), so that it isn't there
//! twice.

use std::collections::HashSet;
use std::sync::Arc;

use mailcraft_model::remote::{EventsDownload, MAX_EVENTS, RemoteEventKind};
use mailcraft_model::{Attendee, Event, Id, Response};
use mailcraft_time::Timestamp;
use serde_json::json;

use super::{
    Invitation, MAX_INVITED, answered_there, exchange_uid_matches, in_own_calendar, is_mine, matches_uid, noted_answer, read, remote, same_organizer,
};
use crate::Session;

/// Most stretches of a calendar remembered as read.
const MAX_STRETCHES: usize = 16;

/// The stretches of an account's main calendar its server was asked for, and when.
#[derive(Default)]
pub(crate) struct DaysRead {
    /// The version of the mailbox they were read into ([`Session::openings`],
    /// [`Session::restored`]): an undo may have taken out what a read brought.
    version: (u64, u64),
    email: String,
    stretches: Vec<Stretch>,
    /// What was found by reads cut short of days that no stretch is of.
    elsewhere: Vec<PassedOver>,
}

/// One stretch of it.
struct Stretch {
    from: Timestamp,
    /// Up to, not with.
    to: Timestamp,
    /// When the read of it started.
    started: Timestamp,
    passed_over: Vec<PassedOver>,
}

/// A series the server has that isn't here as one: past the most that are taken in, or of a rule
/// that can't be said here.
#[derive(Clone, PartialEq, Eq)]
struct PassedOver {
    /// Its `UID`. An empty one may be any meeting.
    uid: String,
    /// The days it was found in, and when: a later read of them all says whether it is still there.
    from: Timestamp,
    to: Timestamp,
    seen: Timestamp,
}

fn version(s: &Session) -> (u64, u64) {
    (s.openings(), s.restored())
}

/// What a server has in a stretch of a calendar was taken in, or nothing in it changed: the
/// stretch counts as read, and a meeting answered by mail before its server had it is there once
/// from now on. (Looked for each time: the server may have said the meeting's `UID` only now, and
/// an undo may have brought back a copy that was taken away.)
pub(crate) fn taken_in(s: &mut Session, download: &EventsDownload) {
    note_read(s, download);
    merge_copies(s, download.account);
}

/// Note that the server's answer about a stretch of a calendar was taken in. Only of an account's
/// main calendar, where a server puts the meetings the owner is invited to, only an answer
/// that says all there is in it (and is taken in whole: not one of more than [`MAX_EVENTS`]; of any other
/// only the series it has that aren't here), and only
/// one that says when it was asked for: a message that came while it was on its way may be about a
/// meeting the server got since.
fn note_read(s: &mut Session, download: &EventsDownload) {
    let started = download.read_at;
    let whole = (download.complete && download.events.len() <= MAX_EVENTS) || download.unchanged;
    if !download.calendar.trim().is_empty() || download.free_busy || !(1..=s.now()).contains(&started) {
        return;
    }
    let Some(email) = s.mailbox.account(download.account).map(|a| a.email.trim().to_lowercase()) else { return };
    let mut passed_over = series_passed_over(s, download);
    let at = version(s);
    let read = s.calendar_days_read.entry(download.account).or_default();
    if read.version != at || read.email != email {
        *read = DaysRead { version: at, email, ..DaysRead::default() };
    }
    if !whole {
        // (A read cut short says nothing of what isn't there, but what it has is there.)
        let (mut more, mut noted) = (false, false);
        for stretch in read.stretches.iter_mut().filter(|read| read.from < download.to && download.from < read.to) {
            // (One of fewer days may be read again, and go, without the others.)
            noted |= stretch.from <= download.from && download.to <= stretch.to;
            for over in &passed_over {
                if let Some(had) = stretch.passed_over.iter_mut().find(|had| had.uid == over.uid) {
                    had.seen = had.seen.max(over.seen);
                } else if stretch.passed_over.len() < MAX_EVENTS {
                    stretch.passed_over.push(over.clone());
                    more = true;
                }
            }
        }
        let room = MAX_EVENTS.saturating_sub(read.elsewhere.len());
        for over in passed_over.into_iter().filter(|_| !noted).take(room) {
            if let Some(had) = read.elsewhere.iter_mut().find(|had| (&had.uid, had.from, had.to) == (&over.uid, over.from, over.to)) {
                had.seen = had.seen.max(over.seen);
            } else {
                read.elsewhere.push(over);
                more = true;
            }
        }
        if more {
            s.calendar_reads = s.calendar_reads.wrapping_add(1);
        }
        return;
    }
    if download.unchanged {
        // (Nothing changed since these days were read whole: nor did what was passed over then.)
        let same_days = |read: &&Stretch| read.from < download.to && download.from < read.to;
        for over in read.stretches.iter().filter(same_days).flat_map(|read| &read.passed_over) {
            if !passed_over.contains(over) {
                passed_over.push(over.clone());
            }
        }
    } else {
        // (What is still there is in this read.)
        let read_again = |over: &PassedOver| download.from <= over.from && over.to <= download.to && over.seen <= started;
        for stretch in &mut read.stretches {
            stretch.passed_over.retain(|over| !read_again(over));
        }
        read.elsewhere.retain(|over| !read_again(over));
    }
    // (One asked for later stays, also when this one was longer on its way.)
    read.stretches.retain(|read| !(download.from <= read.from && read.to <= download.to && read.started <= started));
    if read.stretches.len() >= MAX_STRETCHES {
        read.stretches.remove(0);
    }
    read.stretches.push(Stretch { from: download.from, to: download.to, started, passed_over });
    s.calendar_reads = s.calendar_reads.wrapping_add(1);
}

/// The series of `download` that weren't taken in.
fn series_passed_over(s: &Session, download: &EventsDownload) -> Vec<PassedOver> {
    let here: HashSet<&str> = s.mailbox.events.values().filter(|e| e.origin.account == download.account).map(|e| e.origin.id.as_str()).collect();
    let mut passed_over = Vec::new();
    for series in download.events.iter().filter(|e| e.kind == RemoteEventKind::SeriesMaster) {
        let mut series = series.clone();
        series.tidy();
        if !here.contains(series.id.as_str()) {
            let uid = series.uid.trim().to_owned();
            passed_over.push(PassedOver { uid, from: download.from, to: download.to, seen: download.read_at });
        }
    }
    passed_over
}

/// Whether the server of `account` was asked about the moment `at` since `came`, and the meeting
/// `uid` wasn't among what it has and isn't here. (Not for a message
/// that doesn't say when it came. Both are whole seconds: a read that began in the second the message
/// came may have begun before it.)
fn read_since(s: &Session, account: Id, uid: &str, at: Timestamp, came: Timestamp) -> bool {
    let (Some(read), Some(owner)) = (s.calendar_days_read.get(&account), s.mailbox.account(account)) else { return false };
    came > 0
        && read.version == version(s)
        && owner.email.trim().to_lowercase() == read.email
        && read.stretches.iter().any(|read| (read.from..read.to).contains(&at) && read.started > came)
        && !read
            .stretches
            .iter()
            .flat_map(|read| &read.passed_over)
            .chain(&read.elsewhere)
            .any(|has| has.uid.is_empty() || has.uid.eq_ignore_ascii_case(uid) || exchange_uid_matches(&has.uid, uid))
}

/// Whether an invitation to an account whose server keeps its calendar is answered by mail all the
/// same: it names somebody else to answer, came from another address than that, and the server was
/// asked since and hasn't got the meeting (the caller has looked). One occurrence of a series isn't: the
/// series may be on the server under another day than the one that was asked about.
pub(super) fn by_mail(s: &Session, invitation: &Invitation) -> bool {
    let event = &invitation.event;
    let Some(organizer) = event.organizer.as_ref().filter(|who| who.is_valid() && !is_mine(s, who)) else { return false };
    let Some(message) = s.mailbox.message(invitation.message) else { return false };
    let from = message.from.email.trim();
    let starts = remote::server_start(event, &remote::offset_of(s));
    invitation.method == "REQUEST"
        && invitation.instance.is_none()
        && !from.is_empty()
        && !from.eq_ignore_ascii_case(organizer.email.trim())
        && read_since(s, invitation.account, invitation.own_uid().trim(), starts, message.received)
}

/// Take away the copies on this computer of meetings the server of `account` shows by now: those
/// answered here by mail ([`by_mail`]) before it did. A copy is known by the `UID` (as Exchange
/// may write it, [`matches_uid`]), the organizer, and the answer the account's owner gave
/// ([`answered_only_in`]). A series here goes only for a series there. The server's says when the
/// meeting is; nothing is sent, and the answer stays noted on the invitation. Returns how many went.
fn merge_copies(s: &mut Session, account: Id) -> usize {
    let Some(me) = s.mailbox.account(account).map(|a| a.email.trim().to_owned()).filter(|me| !me.is_empty()) else { return 0 };
    // (The owner's answer stands in the list of people, unless that was full without the owner.)
    let answers = |event: &Event| {
        let mine = |who: &Attendee| who.response != Response::None && who.address.email.trim().eq_ignore_ascii_case(&me);
        event.attendees.len() >= MAX_INVITED || event.attendees.iter().any(mine)
    };
    let answered_here = |event: &&Event| {
        event.origin.is_local()
            && !event.uid.trim().is_empty()
            && event.organizer.as_ref().is_some_and(|who| who.is_valid() && !is_mine(s, who))
            && answers(event)
            && !s.mailbox.calendar(event.calendar).is_some_and(|c| c.is_subscribed())
    };
    let copies: Vec<&Event> = s.mailbox.events.values().map(Arc::as_ref).filter(answered_here).collect();
    if copies.is_empty() {
        return 0;
    }
    let shown: Vec<&Event> = s
        .mailbox
        .events
        .values()
        .map(Arc::as_ref)
        .filter(|event| event.origin.account == account && event.origin.guest && answered_there(s, event) && in_own_calendar(s, event))
        .collect();
    // (Exchange gives one date of a series the `UID` of the series: that one isn't the series.)
    let whole = |event: &Event, copy: &Event| copy.recurrence.is_none() || event.recurrence.is_some();
    let there = |copy: &&Event| {
        shown.iter().any(|event| matches_uid(s, event, copy.uid.trim(), account) && same_organizer(event, copy) && whole(event, copy))
    };
    let gone: Vec<Id> = copies.into_iter().filter(there).filter(|copy| answered_only_in(s, copy, account)).map(|copy| copy.id).collect();
    for id in &gone {
        let _ = s.mailbox.remove_event(*id);
        if s.sel.event == Some(*id) {
            (s.sel.event, s.sel.event_day) = (None, None);
        }
    }
    if !gone.is_empty() {
        log::debug!("calendar: {} meetings answered by mail are on their server's calendar by now, and only there", gone.len());
        s.mailbox_changed();
    }
    gone.len()
}

/// Whether the meeting on this computer is there because it was answered in `account`, and in no
/// other: an answer that stands in its list of people may have come with the invitation. The
/// answer is noted on the message it was given to ([`noted_answer`]); when that message is gone, nobody
/// can tell, and the meeting stays.
fn answered_only_in(s: &Session, copy: &Event, account: Id) -> bool {
    let mut here = false;
    for message in s.mailbox.messages.values().filter(|m| noted_answer(s, m).is_some_and(|(answer, _)| answer != Response::Declined)) {
        let Ok(invitation) = read(s, &json!({"message": message.id})) else { continue };
        if invitation.own_uid().trim().eq_ignore_ascii_case(copy.uid.trim()) && same_organizer(&invitation.event, copy) {
            if invitation.account != account {
                return false;
            }
            here = true;
        }
    }
    here
}
