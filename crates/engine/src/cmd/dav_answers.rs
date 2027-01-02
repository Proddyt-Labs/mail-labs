// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Answering a meeting that is on a calendar server (#209): Accept, Tentative and Decline, and no
//! other change to a meeting.
//!
//! The answer is written into the server's own document, where it changes the owner's `PARTSTAT`
//! and nothing else ([`mailcraft_ical::answer`]), and the server tells the organizer (RFC 6638).
//! So nothing is mailed from here, and an answer is taken only where the server said it does that
//! (`DavCollectionState::schedules`), for a document that says who the owner is in it, and with
//! the owner's yes (`"send": true`).
//!
//! **Never two answers, and none lost.** Each is put once, over the version the owner answered
//! (`If-Match`). What the server made of it is not taken from the word of the put alone: the
//! meeting is read again, and the answer is through when the server's document shows it. Until
//! then it is *out* ([`EventChange::out`]) and is not put again; only a read that shows the very
//! version it was made on says that it never arrived. Anything else gives it up: the meeting shows
//! as the server has it, and the owner is told.
//!
//! **One answer at a time, whichever way it goes.** For one meeting of one account, and for one day of a
//! series, at most one answer of the owner's waits or is on its way, through the calendar server or by
//! mail; and no step of Undo or Redo brings an older one back beside it. Both ways ask [`only_answer`]
//! before they give one, and nowhere else is that decided.

use std::sync::Arc;

use mailcraft_ical::{AnswerError, Answered};
use mailcraft_model::dav_down::{MAX_READ, strong_entity_tag};
use mailcraft_model::remote::{EventChange, EventChangeKind, MAX_EVENT_OPS};
use mailcraft_model::{
    DavAsk, DavAskCollection, DavDownload, DavProblem, DavPutOver, DavReadState, DavUpdate, Event, FolderKind, Id, Mailbox, Message, Response,
};
use serde_json::{Value, json};

use super::calendar::{Part, answers_event, other_copies};
use super::dav_sync::{Took, raw, resource_of, within};
use super::{bad, fail, remote};
use crate::{CmdError, CmdResult, Session, p};

/// An answer that still isn't seen on the server after this many tries is given up.
pub(super) const MAX_TRIES: u32 = 5;
/// Each at least this long (seconds) after the one before: runs follow each other within seconds
/// while there is much to read, and a server may take a moment to show an answer.
const TRY_EVERY: i64 = 30;
/// And one whose calendar the server answers for, but never to the end, after this many runs and
/// this long (seconds) between them: a server that is down often answers with errors, and is asked
/// every minute. The time is added up from run to run, at most an hour for each, so that neither a
/// day without the server nor a clock that is changed counts as one.
pub(super) const MAX_UNREAD: u32 = 20;
const UNREAD_FOR: u32 = 86_400;
const UNREAD_STEP: i64 = 3_600;

/// The event is kept in a calendar of an account's calendar server, whatever may be done there.
pub(crate) fn on_calendar_server(mailbox: &Mailbox, e: &Event) -> bool {
    !e.origin.id.is_empty()
        && mailbox.calendar(e.calendar).is_some_and(|c| {
            c.origin.account == e.origin.account
                && mailbox
                    .account(c.origin.account)
                    .and_then(|a| a.dav.as_ref())
                    .is_some_and(|d| d.collections.iter().any(|k| !k.contacts && k.href == c.origin.id))
        })
}

/// Somebody else's meeting on a calendar server, which is answered here and nowhere else: while the owner
/// lets changes go to that account's server ([`Session::sends_calendar_changes`]).
pub fn is_theirs(s: &Session, e: &Event) -> bool {
    s.sends_calendar_changes(e.origin.account) && e.origin.guest && on_calendar_server(&s.mailbox, e)
}

/// The answer that waits for the resource of `e`, or is on its way.
fn waiting<'a>(mailbox: &'a Mailbox, e: &Event) -> Option<&'a EventChange> {
    mailbox.event_changes.iter().find(|c| is_answer(c, e.origin.account) && resource_of(&c.remote) == resource_of(&e.origin.id))
}

fn is_answer(c: &EventChange, account: Id) -> bool {
    c.account == account && c.kind == EventChangeKind::Respond
}

fn on_its_way() -> CmdError {
    fail("An answer to this meeting is still on its way to the calendar server. Let Send/Receive finish, then answer again.")
}

/// Whether an answer to the meeting goes through its calendar server, which tells the organizer:
/// never to be mailed from here as well.
pub fn takes(s: &Session, e: &Event) -> bool {
    is_theirs(s, e) && (waiting(&s.mailbox, e).is_some() || ready(s, e).is_ok())
}

/// Whether an answer to the meeting is on its way to its server: it can't be given another one yet.
pub fn is_out(s: &Session, e: &Event) -> bool {
    waiting(&s.mailbox, e).is_some_and(|c| c.out.is_some())
}

/// Whether `e` is a changed day of a series (`true`) or a meeting or series of its own, by its server's
/// document: a meeting's own `UID` may read like a day's name. `None` when that can't be told.
pub(super) fn is_day(s: &Session, e: &Event) -> Option<bool> {
    if !e.uid.contains('#') {
        return Some(false);
    }
    let me = s.mailbox.account(e.origin.account)?.email.trim();
    place(document(s, e)?, me, e).ok().map(|place| place.day.is_some())
}

/// Whether days of the series `e` were changed on their own: they keep the answer they have when the
/// series is answered.
pub fn changed_days(mailbox: &Mailbox, e: &Event) -> bool {
    let href = resource_of(&e.origin.id);
    let day = |o: &Event| o.id != e.id && o.origin.account == e.origin.account && resource_of(&o.origin.id) == href;
    !href.is_empty() && mailbox.events.values().any(|o| day(o))
}

/// Whether an answer to `e` is one to a series: also to one that shows as a single day here, because its
/// rule can't be kept or because it only lists its days.
pub fn repeats(s: &Session, e: &Event) -> bool {
    e.recurrence.is_some() || ready(s, e).is_ok_and(|place| place.said.repeats)
}

/// Whether the calendar server's copy `e` of a meeting is from before the organizer changed it for the
/// `sequence`th time: a server elsewhere than the mail may never hear of an update that was mailed,
/// and an answer in its document would be one to the meeting as it was (RFC 5546 section 2.1.4).
pub fn older_than(s: &Session, e: &Event, sequence: u32) -> bool {
    ready(s, e).is_ok_and(|place| place.said.sequence < sequence)
}

/// How many answers of `account` its calendar server may not have: they wait here, or are out and not
/// seen there yet. No change that is kept or lost with the server's settings ([`super::dav_sync::waiting`]).
pub fn under_way(mailbox: &Mailbox, account: Id) -> usize {
    mailbox.event_changes.iter().filter(|c| is_answer(c, account)).count()
}

/// The titles of the meetings whose answers go with the calendar server of `account` that has
/// `collections`: those not sent yet, and those sent and not seen there.
pub(super) fn unsettled(mailbox: &Mailbox, account: Id, collections: &[String]) -> (Vec<String>, Vec<String>) {
    let ours = |c: &&EventChange| is_answer(c, account) && collections.iter().any(|k| within(k, resource_of(&c.remote)));
    let (unsent, sent): (Vec<_>, Vec<_>) = mailbox.event_changes.iter().filter(ours).partition(|c| c.out.is_none());
    let titles = |list: Vec<&EventChange>| list.into_iter().map(|c| c.base.as_deref().map(|b| b.title.clone()).unwrap_or_default()).collect();
    (titles(unsent), titles(sent))
}

/// The server's document of a meeting, and the owner's place in it.
struct Place {
    doc: String,
    me: String,
    /// The changed day of a series it is (`RECURRENCE-ID`), or none.
    day: Option<String>,
    /// What the owner has answered there.
    said: Answered,
}

/// Where the owner's answer to `e` is in `doc`, its server's document. The `UID` says which part of it
/// `e` is, a changed day's being `<uid>#<day>`: not its address, since a changed day can have the
/// document's own, and a `UID` may have a `#` itself.
fn place(doc: String, me: &str, e: &Event) -> Result<Place, AnswerError> {
    let answered = |day: Option<&str>| mailcraft_ical::answered(&doc, me, day);
    let day = match e.uid.rsplit_once('#') {
        Some((uid, day)) => match answered(Some(day)) {
            Ok(said) if said.uid == uid => Some((Some(day.to_string()), said)),
            Ok(_) | Err(AnswerError::NoSuchDay) => None,
            Err(why) => return Err(why),
        },
        None => None,
    };
    let (day, said) = match day {
        Some(found) => found,
        None => (None, answered(None).and_then(|said| if said.uid == e.uid { Ok(said) } else { Err(AnswerError::NoSuchDay) })?),
    };
    Ok(Place { doc, me: me.to_string(), day, said })
}

/// The document of `e` that is kept here.
fn document(s: &Session, e: &Event) -> Option<String> {
    s.path.as_deref().and_then(|file| raw::read(file, e.origin.account, resource_of(&e.origin.id), &e.origin.change_key))
}

/// The owner's place in the document of `e` that is kept here, or why the meeting can't be
/// answered through its server, in words.
fn ready(s: &Session, e: &Event) -> Result<Place, CmdError> {
    let mailbox = &s.mailbox;
    let account = mailbox.account(e.origin.account).ok_or_else(|| fail("the account is gone"))?;
    let home = mailbox.calendar(e.calendar).map(|c| c.origin.id.as_str()).unwrap_or_default();
    let schedules = account.dav.as_ref().is_some_and(|d| d.collections.iter().any(|c| c.href == home && c.schedules));
    if !remote::dav_addable(mailbox, e.calendar) {
        remote::writable(mailbox, e.calendar)?;
    }
    if !schedules {
        // (Nor when the calendar's owner has other addresses there: it would tell nobody.)
        return Err(words(AnswerError::NotSentByServer));
    }
    let unread = || fail("This meeting hasn't been read whole from the calendar server yet. Let Send/Receive finish, then answer it.");
    // (An ETag that is weak, or none, can't tell the server which version the answer is to.)
    if !strong_entity_tag(&e.origin.change_key) {
        return Err(unread());
    }
    let doc = document(s, e).ok_or_else(unread)?;
    place(doc, account.email.trim(), e).map_err(words)
}

/// Why an answer can't be written into a document, in words.
fn words(why: AnswerError) -> CmdError {
    match why {
        AnswerError::Unreadable | AnswerError::Several | AnswerError::Delegated => fail(
            "The calendar server's document of this meeting doesn't say plainly which answer is yours, so it can't be answered from here: answer it on the server.",
        ),
        AnswerError::NotInvited => fail("Your address isn't among the people invited to this meeting, so it can't be answered from here."),
        AnswerError::NoOrganizer => fail("You organize this meeting, so there is nobody to send an answer to."),
        AnswerError::NotSentByServer => fail(
            "The calendar server doesn't send your answer to the organizer of this meeting, so it can't be answered from the calendar: answer it on the server.",
        ),
        AnswerError::NoSuchDay => one_day(),
    }
}

fn one_day() -> CmdError {
    fail(
        "One day of a series on a calendar server can be answered from here only when that day was changed on its own. Answer the whole series, or that day on the server.",
    )
}

/// What the question before `calendar.respond` with `v` is about when the answer goes through a calendar
/// server: which meeting, in which version there, and whether it is a series; `None` when it goes any other
/// way. A yes is one to this and to nothing else ([`crate::agent::bind`]).
pub(crate) fn asked_about(s: &Session, v: &Value) -> Option<Value> {
    let e = answers_to(s, v)?;
    Some(json!([e.id, e.origin, e.title, e.organizer, e.start, e.end, e.recurrence, series_asked_about(s, v)]))
}

/// Of the same: whether the answer is for a series, and whether days of that were changed on their own.
pub(crate) fn series_asked_about(s: &Session, v: &Value) -> Option<(bool, bool)> {
    answers_to(s, v).map(|e| (repeats(s, e), changed_days(&s.mailbox, e)))
}

fn answers_to<'a>(s: &'a Session, v: &Value) -> Option<&'a Event> {
    let id = if v.get("message").is_some() { super::calendar::answered_on(s, v)? } else { p::id_strict(v, "id").ok()?.or(s.sel.event)? };
    s.mailbox.event(id).filter(|e| takes(s, e))
}

/// `calendar.respond` for a meeting on a calendar server; `None` for any other event.
pub(super) fn meeting(s: &Session, id: Id) -> Option<Event> {
    s.mailbox.event(id).filter(|e| is_theirs(s, e)).cloned()
}

/// Notes the owner's answer to the meeting `e`, for the next run to put on its server.
pub(super) fn respond(s: &mut Session, v: &Value, e: &Event) -> CmdResult {
    let response = Response::parse(p::req_str(v, "response")?)
        .filter(|r| *r != Response::None)
        .ok_or_else(|| bad("`response` is accept, tentative or decline"))?;
    if super::calendar::part(s, e, v)? != Part::Series {
        return Err(one_day());
    }
    if v.get("propose").is_some_and(|asked| !asked.is_null()) {
        return Err(fail("Another time can't be proposed through a calendar server: write to the organizer instead."));
    }
    let place = ready(s, e).inspect_err(|_| {
        // (Without it Send/Receive passes the meeting over: its ETag is known.)
        if document(s, e).is_none() {
            s.want_document(e);
        }
    })?;
    if is_out(s, e) {
        return Err(on_its_way());
    }
    // (It shows as one day here, and is a series there: an answer to one day would be one to them all.)
    if place.said.repeats && (p::str(v, "scope") == Some("occurrence") || (p::str(v, "scope").is_none() && p::date(v, "occurrence")?.is_some())) {
        return Err(one_day());
    }
    if !super::calendar::comment(v).is_empty() {
        return Err(fail(
            "A calendar server sends your answer without a note. Nothing was sent: answer without one, and write to the organizer instead.",
        ));
    }
    if p::bool(v, "send") != Some(true) {
        return Err(fail(
            "The calendar server tells the organizer your answer by itself. Nothing was changed or sent. Say that this is meant with \"send\": true.",
        ));
    }
    let there = place.said.response == response;
    // (Another part of the same document has one waiting: a series, or a day of it.)
    if waiting(&s.mailbox, e).is_some_and(|c| c.event != e.id || c.remote != e.origin.id) {
        return Err(on_its_way());
    }
    let copies = other_copies(s, e);
    let taken = only_answer(s, e.origin.account, Route::Server, &copies, &|s, m| answers_event(s, m, e))?;
    // (With one that waited, that one is taken back: a refusal would leave it to go.)
    if there && place.said.undelivered && !taken.any {
        let title: String = e.title.chars().take(160).collect();
        return Err(failed!(
            "The calendar server has your answer to \"{title}\", but says that it couldn't tell the organizer. Write to the organizer yourself.",
            title
        ));
    }
    let mails = taken.mails;
    // (What the server has already is no answer to send: the organizer would hear nothing.)
    if there {
        let undelivered: Vec<&str> = if place.said.undelivered { vec![e.title.as_str()] } else { Vec::new() };
        let told = json!({"id": e.id, "response": response, "sent": false, "already": true, "undelivered": undelivered});
        return Ok(with_taken(told, &mails));
    }
    remote::room_for_change(&s.mailbox)?;
    let event = s.mailbox.event_mut(e.id)?;
    let before = event.clone();
    mailcraft_ical::answer(&place.doc, &place.me, place.day.as_deref(), response).map_err(words)?;
    for who in event.attendees.iter_mut().filter(|who| who.address.email.trim().eq_ignore_ascii_case(&place.me)) {
        who.response = response;
    }
    s.mailbox.event_changes.push(EventChange {
        account: e.origin.account,
        kind: EventChangeKind::Respond,
        event: e.id,
        remote: e.origin.id.clone(),
        base: Some(Box::new(before)),
        send: true,
        response,
        answered_as: place.me,
        ..Default::default()
    });
    Ok(with_taken(json!({"id": e.id, "response": response, "sent": true}), &mails))
}

/// The way an answer goes: through the calendar server, or by mail from the Outbox.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
    Server,
    Mail,
}

/// What a new answer took the place of ([`only_answer`]).
pub(super) struct TakenBack {
    pub any: bool,
    /// The titles of the meetings of answers by mail, for the owner to be told: `"takenBack"`, and
    /// `"mayHaveGone"` those of mails held because they may have been sent.
    pub mails: Value,
}

/// What a command answers, with what `mails` says of the mails it took back ([`TakenBack::mails`]).
pub(super) fn with_taken(mut told: Value, mails: &Value) -> Value {
    for key in ["takenBack", "mayHaveGone"] {
        if mails[key].as_array().is_some_and(|titles| !titles.is_empty()) {
            told[key] = mails[key].clone();
        }
    }
    told
}

/// Makes room for a new answer that goes by `route`: the one place that keeps to one answer at a time (see
/// the top of this file). The meeting is told by `events`, all its copies on the calendar servers of `account`,
/// and by `answers`, the title when a message is an answer by mail to it.
///
/// An answer that waits is taken back, a mail to Deleted Items; while one is on its way (or that can't be
/// read) this is refused. And when a mail is among the answers, the new one or an old one, no step from
/// before can be undone or redone: a mail that is on its way stays where it is whatever a step says, and
/// the step would put the other answer beside it. (Answers through the server are put back and taken away
/// together by a step, and the steps go when one is handed out: [`handed_out`].)
pub(super) fn only_answer(
    s: &mut Session,
    account: Id,
    route: Route,
    events: &[Id],
    answers: &dyn Fn(&Session, &Arc<Message>) -> Result<Option<String>, CmdError>,
) -> Result<TakenBack, CmdError> {
    let to_server = |mailbox: &Mailbox| -> Vec<EventChange> {
        let of_it = |c: &&EventChange| c.kind == EventChangeKind::Respond && events.contains(&c.event);
        mailbox.event_changes.iter().filter(of_it).cloned().collect()
    };
    let queued = |mailbox: &Mailbox, m: &Message| {
        m.account == account && mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox) && !super::graph_send::from_server(m)
    };
    let waits = to_server(&s.mailbox);
    if waits.iter().any(|c| c.out.is_some()) {
        return Err(on_its_way());
    }
    let (mut ids, mut unsent, mut perhaps) = (Vec::new(), Vec::new(), Vec::new());
    for m in s.mailbox.messages.values().filter(|m| queued(&s.mailbox, m)) {
        let Some(title) = answers(s, m)? else { continue };
        if m.sending {
            return Err(fail("Your earlier answer to this meeting is being sent by mail right now. Let that finish, then answer again."));
        }
        ids.push(m.id);
        if super::graph_send::may_have_gone(m) { &mut perhaps } else { &mut unsent }.push(title);
    }
    // (One that can't be read in a step counts as an answer: a step less is no harm.)
    let mailed = |step: &Mailbox| {
        let other = step.messages.changes(&s.mailbox.messages).into_iter().filter_map(|(_, _, m)| m);
        other.filter(|m| queued(step, m)).any(|m| !matches!(answers(s, m), Ok(None)))
    };
    let older = |step: &Mailbox| mailed(step) || (route == Route::Mail && !to_server(step).is_empty());
    let ends = !ids.is_empty() || (route == Route::Mail && !waits.is_empty()) || s.history.iter().any(|step| older(&step.mailbox));
    waits.iter().for_each(|c| take_back(s, c));
    if !ids.is_empty() {
        let registry = s.registry.clone();
        // (As the owner deletes one: what the list shows and has selected follows.)
        match registry.get("mail.delete") {
            Some(delete) => (delete.run)(s, &json!({"ids": ids})).map(|_| ())?,
            None => s.mailbox.delete_messages(&ids).map(|_| ())?,
        }
    }
    s.ends_steps |= ends;
    Ok(TakenBack { any: !waits.is_empty() || !ids.is_empty(), mails: json!({"takenBack": unsent, "mayHaveGone": perhaps}) })
}

/// The meeting shows the owner's answer as it was before the answer `c`. Nothing else: what was changed here
/// since (a category that was renamed, say) stays.
fn as_before(event: &mut Event, c: &EventChange) {
    let Some(base) = c.base.as_deref() else { return };
    for who in event.attendees.iter_mut().filter(|who| is_for(c, &who.address.email)) {
        let was = base.attendees.iter().find(|was| was.address.email.trim().eq_ignore_ascii_case(who.address.email.trim()));
        who.response = was.map_or(who.response, |was| was.response);
    }
}

/// The answer `c`, which never left, goes, and the meeting shows what the server has.
fn take_back(s: &mut Session, c: &EventChange) {
    if let Ok(event) = s.mailbox.event_mut(c.event)
        && c.base.as_deref().is_some_and(|base| event.origin == base.origin)
    {
        as_before(event, c);
    }
    s.mailbox.event_changes.retain(|o| !(is_answer(o, c.account) && o.remote == c.remote));
}

/// The owner's yes to changes in the account's calendars is gone (taken back, or it was for another server
/// or sign-in): the answers that wait under it end with it, or they would go under a later one, weeks
/// after they were given. Their titles, for the owner to be told; none while the yes stands. One that is
/// out is still looked for, and not given again. (Nor does one end that came with a mailbox file and waits
/// for the owner's word.) No step brings either back as it was, to go under a later
/// yes.
pub(super) fn without_yes(s: &mut Session, account: Id) -> Vec<String> {
    if s.mailbox.account(account).and_then(|a| a.dav.as_ref()).is_none_or(|d| d.send_calendars == Some(true)) {
        return Vec::new();
    }
    let held = s.mailbox.from_file.events.clone();
    let ends = |c: &EventChange| is_answer(c, account) && !held.contains(&c.event);
    let waits: Vec<EventChange> = s.mailbox.event_changes.iter().filter(|c| ends(c) && c.out.is_none()).cloned().collect();
    waits.iter().for_each(|c| take_back(s, c));
    let mut marked = false;
    for c in s.mailbox.event_changes.iter_mut().filter(|c| ends(c) && !c.withdrawn) {
        (c.withdrawn, marked) = (true, true);
    }
    if marked || !waits.is_empty() {
        s.forget_history();
    }
    waits.into_iter().map(|c| c.base.map(|b| b.title).unwrap_or_default()).collect()
}

/// Whether the answer `c` was given for the address `me`.
fn is_for(c: &EventChange, me: &str) -> bool {
    c.answered_as.is_empty() || c.answered_as.eq_ignore_ascii_case(me.trim())
}

/// The document an answer is put as; `None` when it can't be any more.
fn written(s: &Session, c: &EventChange) -> Option<(String, String)> {
    let (e, base) = (s.mailbox.event(c.event).filter(|e| e.origin.id == c.remote)?, c.base.as_deref()?);
    // (As the owner answered it: what the server sent since is another version.)
    if e.origin.change_key != base.origin.change_key {
        return None;
    }
    let place = ready(s, e).ok().filter(|place| is_for(c, &place.me))?;
    let body = mailcraft_ical::answer(&place.doc, &place.me, place.day.as_deref(), c.response).ok()?;
    Some((base.origin.change_key.clone(), body))
}

/// The answers the next run puts ([`DavAsk::answers`]). The meeting of one that is out already is
/// asked for anew instead, whatever is known of it here: its answer is in the server's document.
pub(super) fn asked(s: &Session, account: Id, collections: &mut [DavAskCollection]) -> Vec<DavUpdate> {
    let now = s.now();
    // (One further off than the wait it was given was noted by a clock that was ahead.)
    let due = |c: &EventChange| c.retry_at <= now || c.retry_at > now.saturating_add(remote::wait_after(c.failures, None));
    let mut out = Vec::new();
    for c in s.mailbox.event_changes.iter().filter(|c| is_answer(c, account) && !remote::from_file(&s.mailbox, c)) {
        let href = resource_of(&c.remote);
        let Some(collection) = collections.iter_mut().find(|k| within(&k.href, href)) else { continue };
        if c.out.is_some() {
            collection.known.retain(|k| k.href != href);
            collection.sync_token.clear();
            collection.ctag.clear();
        } else if s.sends_calendar_changes(account)
            && due(c)
            && out.len() < MAX_EVENT_OPS
            && let Some((etag, body)) = written(s, c)
        {
            out.push(DavUpdate { collection: collection.href.clone(), href: href.to_string(), etag, body });
        }
    }
    out
}

/// The host has the answers of `ask` now: each is out, and can't be taken back here.
// lean: noted in the mailbox, which is saved a moment later; after a crash in between the answer
// is put once more over the same ETag, which a server that took it refuses.
pub(super) fn handed_out(s: &mut Session, ask: &DavAsk) {
    if ask.answers.is_empty() {
        return;
    }
    for c in s.mailbox.event_changes.iter_mut().filter(|c| is_answer(c, ask.account) && c.out.is_none()) {
        if ask.answers.iter().any(|a| a.href == resource_of(&c.remote)) {
            c.out = Some(DavPutOver::NotNow);
        }
    }
    s.forget_history();
    s.dirty = true;
    s.mailbox_changed();
}

/// What a download says of a meeting.
enum Look<'a> {
    /// Nothing, though its collection was read to the end (`true`) or not.
    Nothing(bool),
    Gone,
    Here {
        etag: &'a str,
        raw: &'a str,
    },
}

fn look<'a>(download: &'a DavDownload, collection: &str, href: &str) -> Look<'a> {
    if download.listing.as_ref().is_some_and(|l| l.complete && !l.capped && l.calendars.iter().all(|c| c.href != collection)) {
        return Look::Gone;
    }
    let Some(read) = download.collections.iter().find(|r| r.href == collection && r.state != DavReadState::Skipped) else {
        return Look::Nothing(false);
    };
    if read.state == DavReadState::Unchanged {
        return Look::Nothing(true);
    }
    // (What it says of the meeting last: the pages of one read may say that it went, and then that
    // it is there.)
    match read.changes.iter().rev().find(|c| c.href == href) {
        Some(c) if c.gone => Look::Gone,
        Some(c) => Look::Here { etag: &c.etag, raw: c.raw.as_deref().filter(|raw| raw.len() <= MAX_READ).unwrap_or_default() },
        None if read.members.as_ref().is_some_and(|m| m.iter().all(|m| m != href)) => Look::Gone,
        None => Look::Nothing(read.complete),
    }
}

/// Whether something answered at the server's address in a run that ended so. One that was away,
/// busy or didn't let the owner in says nothing of an answer, however often. (A network's own
/// sign-in page doesn't have the server's certificate: it is `Certificate`, not another answer.)
fn reached(problem: DavProblem) -> bool {
    !matches!(
        problem,
        DavProblem::Unreachable
            | DavProblem::Certificate
            | DavProblem::Busy
            | DavProblem::NeedsPassword
            | DavProblem::WrongPassword
            | DavProblem::UnsupportedSignIn
    )
}

/// What became of an answer.
enum Fate {
    Waits,
    /// It is to be put again.
    Again,
    /// The server shows it.
    Through,
    /// It isn't on the server, or that can't be told.
    Lost,
}

/// Settles the answers of `account` by what a download brought, before the meetings in it are
/// taken in. Whether anything changed.
pub(super) fn settle(s: &mut Session, account: Id, download: &DavDownload, took: &mut Took) -> bool {
    let ended = without_yes(s, account);
    let Some(owner) = s.mailbox.account(account) else { return false };
    let me = owner.email.trim().to_string();
    let homes: Vec<String> = owner.dav.iter().flat_map(|d| d.collections.iter()).filter(|c| !c.contacts).map(|c| c.href.clone()).collect();
    let answers: Vec<EventChange> = s.mailbox.event_changes.iter().filter(|c| is_answer(c, account)).cloned().collect();
    let (now, mut changed) = (s.now(), !ended.is_empty());
    took.told |= changed;
    took.unsent.extend(ended);
    for mut c in answers {
        let href = resource_of(&c.remote).to_string();
        let Some(home) = homes.iter().find(|home| within(home, &href)) else { continue };
        let was = c.clone();
        let outcome = c.out.and_then(|_| download.answered.iter().find(|a| a.href == href)).map(|a| a.outcome);
        if let Some(said) = outcome.filter(|said| *said != DavPutOver::NotNow) {
            c.out = Some(said);
        }
        let base = c.base.as_deref();
        let seen = look(download, home, &href);
        if !matches!(seen, Look::Nothing(false)) {
            (c.unread, c.unread_at, c.unread_for) = (0, None, 0);
        }
        let (mut never_read, mut undelivered) = (false, false);
        // (While the answer is out, `retry_at` is when it may next count as not seen. One further
        // off was noted by a clock that was ahead.)
        let not_seen = |failures: &mut u32, next: &mut i64| {
            if *next <= now || *next > now.saturating_add(TRY_EVERY) {
                (*failures, *next) = (failures.saturating_add(1), now.saturating_add(TRY_EVERY));
            }
        };
        let fate = match (c.out, seen) {
            // (A server may take a meeting off its calendar once it has the answer.)
            (Some(DavPutOver::Done), Look::Gone) => Fate::Through,
            (_, Look::Gone) => Fate::Lost,
            (out, Look::Here { etag, raw }) => {
                // (Looked for where it was put: the account may have another address by now.)
                let answered_as = if c.answered_as.is_empty() { me.as_str() } else { c.answered_as.as_str() };
                let there = base.and_then(|base| place(raw.to_string(), answered_as, base).ok());
                undelivered = there.as_ref().is_some_and(|place| place.said.undelivered);
                let said = there.map(|place| place.said.response);
                let same = !etag.is_empty() && base.is_some_and(|base| base.origin.change_key == etag);
                match out {
                    _ if said == Some(c.response) => Fate::Through,
                    None if same && is_for(&c, &me) => Fate::Waits,
                    Some(DavPutOver::NotNow) if same => Fate::Again,
                    // (Taken, and not seen yet: looked for again.)
                    Some(DavPutOver::Done) if same => {
                        not_seen(&mut c.failures, &mut c.retry_at);
                        Fate::Waits
                    }
                    _ => Fate::Lost,
                }
            }
            (None, Look::Nothing(_)) if written(s, &c).is_none() => Fate::Lost,
            (None, Look::Nothing(_)) => Fate::Waits,
            // (Nothing changed there: what was refused isn't in it. Unread, it is looked at first.)
            (Some(DavPutOver::Refused), Look::Nothing(true)) => Fate::Lost,
            (Some(_), Look::Nothing(whole)) => {
                if outcome.is_none() && whole {
                    not_seen(&mut c.failures, &mut c.retry_at);
                } else if outcome.is_none() && reached(download.problem) {
                    c.unread = c.unread.saturating_add(1);
                    let since = now.saturating_sub(c.unread_at.unwrap_or(now)).clamp(0, UNREAD_STEP);
                    c.unread_for = c.unread_for.saturating_add(u32::try_from(since).unwrap_or(0));
                    c.unread_at = Some(now);
                    never_read = c.unread >= MAX_UNREAD && c.unread_for >= UNREAD_FOR;
                }
                Fate::Waits
            }
        };
        let fate = match fate {
            Fate::Again if c.withdrawn => Fate::Lost,
            Fate::Again => {
                c.failures = c.failures.saturating_add(1);
                c.retry_at = now.saturating_add(remote::wait_after(c.failures, None));
                c.out = None;
                Fate::Waits
            }
            fate => fate,
        };
        let fate = if (c.failures >= MAX_TRIES || never_read) && matches!(fate, Fate::Waits) { Fate::Lost } else { fate };
        match fate {
            Fate::Waits | Fate::Again => {
                if c != was
                    && let Some(slot) = s.mailbox.event_changes.iter_mut().find(|k| **k == was)
                {
                    *slot = c;
                    changed = true;
                }
                continue;
            }
            // (The server has it, and says that the organizer can't be told by it.)
            Fate::Through if undelivered => took.undelivered.push(base.map(|b| b.title.clone()).unwrap_or_default()),
            Fate::Through => took.sent = took.sent.saturating_add(1),
            Fate::Lost => {
                if let Ok(e) = s.mailbox.event_mut(c.event)
                    && e.origin.id == c.remote
                {
                    as_before(e, &c);
                }
                let told = if was.out.is_none() { &mut took.unsent } else { &mut took.unanswered };
                told.push(base.map(|b| b.title.clone()).unwrap_or_default());
            }
        }
        // (Read again whole unless this download brings it: a token shows only what changed since.
        // The document is fetched when none of its events has an ETag: the series and its days.)
        let of_it: Vec<Id> =
            s.mailbox.events.values().filter(|e| e.origin.account == account && resource_of(&e.origin.id) == href).map(|e| e.id).collect();
        for id in of_it {
            if let Ok(e) = s.mailbox.event_mut(id) {
                e.origin.change_key.clear();
            }
        }
        took.reread.push(href);
        took.told = true;
        s.mailbox.event_changes.retain(|k| *k != was);
        changed = true;
    }
    changed
}
