// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's calendars read after its mail and its contacts (JMAP for Calendars,
//! draft-ietf-jmap-calendars-35; #1072), when the server offers them and the request asks
//! ([`JmapMailRequest::calendars`]). Read only: nothing is sent to a calendar.
//!
//! **Whose.** The account's own calendars (the session's primary account for calendars), and those of
//! every other account the session lists with calendars that isn't the user's own (`isPersonal` false):
//! a person who shared calendars, whose calendars come with the account's name as their owner.
//! [`MAX_ACCOUNTS`] at the most (with more, the list is not complete).
//!
//! **In this order**, for each of them:
//!
//! 1. `Calendar/get`: the calendars. One the user has not subscribed to (`isSubscribed` false) or may not
//!    read the events of (`myRights.mayReadItems` false) is left out. The account's own default calendar
//!    (`isDefault`, else the first in the server's order) is the account's main one; when the account
//!    has none of its own to show (its list read whole, and empty), the first one shared with it is, so that
//!    the shared ones are shown all the same (the engine takes no list without a main one). Every calendar is
//!    read only ([`Rights::Read`](mailcraft_model::Rights::Read)). A calendar of another account is known
//!    by that account's id and its own, `<account>/<calendar>` (`/` is no letter of an id, RFC 8620
//!    §1.2), so that two accounts' ids never meet; the same goes for their events.
//! 2. The events of the stretch the request names: `CalendarEvent/query` with `expandRecurrences` (draft
//!    §5.11), so that a repeating event comes as its occurrences, each an event of its own, filtered by
//!    `after` and `before` in the zone a floating event is read in ([`window`]), widened so that every
//!    event shown without a time in a zone of its own is found, a page at a time, then
//!    `CalendarEvent/get` of the ids found; an event outside the stretch as it is read here is left out. A
//!    `CalendarEvent/get` whose answer is too large (an occurrence repeats the whole of the series'
//!    `participants`, so a page of a meeting with hundreds of people may be) is asked again in halves, down
//!    to one event, [`MAX_SPLITS`] times for one account at the most; an event too large on its own is left
//!    out, and what was read is not complete. A server that expands only so long a stretch at once
//!    (`maxExpandedQueryDuration`) is asked for it in parts of that length, [`MAX_PARTS`] at the most.
//!    An event in several calendars is put in the first of them in the order of the list.
//!    [`MAX_EVENTS`] for one account at the most, and so many queries that a server listing ids for
//!    ever is asked no more; a page that lists none but ids already listed ends the part. In parts, the
//!    state of the account's events is asked for before the first and after the last: when it changed,
//!    what was read is not complete (an event may have moved from one part to another meanwhile).
//!
//! Each event is cut to the size the mailbox keeps as soon as it is read ([`RemoteEvent::tidy`]), and
//! what the events of the whole run come to is held to [`MAX_BYTES`]: an event that would take the
//! run past it is left out, no more events are read, and what was read is not complete.
//!
//! What comes back is one [`CalendarsDownload`], complete when every account's list was read whole, and
//! one [`EventsDownload`] for each calendar listed, complete when its account's events were read in full:
//! the queries and the state of the events stayed the same while they were read, every event listed was
//! read, nothing was cut. When every list was read whole and there is no calendar to show at all, the
//! main calendar's comes all the same, with no events and complete: the engine keeps the account's main
//! calendar then, and what it had in the stretch goes.
//!
//! `/changes` is not asked: the ids of occurrences a server expands do not appear in
//! `CalendarEvent/changes` (draft §5.8), so a stretch of occurrences is read whole each time.
//!
//! **Trouble.** A refused sign-in, a busy server and a stop end the calendars there, as for mail; any
//! other failure is one line, and the next account goes on. Everything the server says is hostile: ids
//! are held to the JMAP alphabet, answers to sizes, lists to counts; the lines name no event, no calendar
//! and no address.

use std::collections::BTreeSet;

use mailcraft_model::CalendarOwner;
use mailcraft_model::remote::{CalendarsDownload, EventsDownload, MAX_EVENTS, MAX_REMOTE_CALENDARS, RemoteEvent};
use mailcraft_model::sync::JmapCalendarsRequest;
use mailcraft_time::{DateTime, Timestamp, Zone};
use serde_json::{Map, Value, json};

use super::event::{self, CALENDAR_PROPERTIES, EVENT_PROPERTIES, Listed, Reading};
use super::{Run, Stop, arguments, get};
use crate::response::{CallFailure, MethodErrorKind};
use crate::{ApiRequest, BuildError, Error, Failure, HttpExchange, Id, Unusable};

/// The capability of calendars (draft-ietf-jmap-calendars §1.5.1).
pub const CAPABILITY_CALENDARS: &str = "urn:ietf:params:jmap:calendars";

/// Most accounts whose calendars are read: the account's own and others'.
pub(super) const MAX_ACCOUNTS: usize = 32;
/// Most parts a stretch is asked for in, for a server that expands only a short stretch at once.
pub(super) const MAX_PARTS: usize = 64;
/// The farthest a zone's clock is from UTC (fourteen hours ahead, in Kiribati; twelve behind is the
/// farthest the other way), in seconds.
const FARTHEST: i64 = 14 * 3_600;
/// Most ids asked for in one `CalendarEvent/query`, and most events in one `CalendarEvent/get`.
const PAGE: usize = 256;
/// The most the answer to a request may be, in bytes: a list of calendars, a page of ids, a page of events.
const LIST_BYTES: usize = 1 << 20;
const QUERY_BYTES: usize = 1 << 20;
const EVENTS_BYTES: usize = 8 << 20;
/// The most the events of one run may come to, every account's together, as [`size`] counts them.
pub(super) const MAX_BYTES: usize = 64 << 20;
/// Most times one account's `CalendarEvent/get` is asked again in halves for an answer too large: a
/// server whose every answer is too large is asked so much and no more.
pub(super) const MAX_SPLITS: usize = 128;

/// What the calendars part of a run came to.
#[derive(Default)]
pub(super) struct Calendars {
    pub(super) list: Option<CalendarsDownload>,
    pub(super) events: Vec<EventsDownload>,
    /// Why some of it couldn't be done, for a line.
    pub(super) trouble: Option<String>,
    /// Why it ended early: a refused sign-in, a busy server, a stop.
    pub(super) stop: Option<Stop>,
}

/// One account whose calendars are read.
struct Owner {
    account: String,
    /// It is the user's own account.
    own: bool,
    /// Whose it is, for another person's.
    owner: Option<CalendarOwner>,
    /// What the run puts before the ids of its calendars and events (`<account>/`, or nothing).
    prefix: String,
    /// The longest stretch it expands at once, in seconds, when it said.
    longest: Option<i64>,
}

/// The events of one account's calendars, as read.
struct Read {
    /// Each calendar's events, in the order of the calendars.
    events: Vec<Vec<RemoteEvent>>,
    complete: bool,
    stop: Option<Stop>,
    /// The state of the account's events the first `CalendarEvent/get` said: one that says another
    /// later means they changed while they were read.
    state: Option<String>,
    /// The `CalendarEvent/query` calls still to be made for the account, whatever they bring.
    queries: usize,
    /// What the events of the run may still come to, in bytes ([`MAX_BYTES`]), and whether that ran
    /// out: then nothing more is read.
    left: usize,
    spent: bool,
    /// The server refused the properties asked for: every one of them is asked for since.
    every_property: bool,
    /// The times a `CalendarEvent/get` may still be asked again in halves ([`MAX_SPLITS`]).
    splits: usize,
    /// The stretch asked for: an event that is not in it, as it is read here, is left out.
    stretch: (Timestamp, Timestamp),
}

/// What an event read comes to, in bytes: its text, and a little for everything else.
pub(super) fn size(event: &RemoteEvent) -> usize {
    let address = |a: &mailcraft_model::Address| a.name.len().saturating_add(a.email.len()).saturating_add(16);
    let texts = [&event.id, &event.uid, &event.title, &event.location, &event.description, &event.start_zone, &event.end_zone];
    let mut bytes = texts.iter().fold(256usize, |sum, text| sum.saturating_add(text.len()));
    bytes = bytes.saturating_add(event.organizer.as_ref().map_or(0, address));
    bytes = event.attendees.iter().fold(bytes, |sum, who| sum.saturating_add(address(&who.address)));
    event.categories.iter().fold(bytes, |sum, name| sum.saturating_add(name.len()).saturating_add(16))
}

/// A request of calendars' method calls, answered in `most` bytes at the most.
fn calendars_request(most: usize) -> Result<ApiRequest, BuildError> {
    let mut request = ApiRequest::new();
    request.using(CAPABILITY_CALENDARS)?;
    request.set_response_limit(most);
    Ok(request)
}

/// The parts of the stretch `from`..`to` to ask for, each `longest` seconds at the most (none: one part;
/// never less than a second), and whether they are all of it: a server that expands only a short
/// stretch at once has [`MAX_PARTS`] of it asked for, and the rest is not.
pub(super) fn parts(from: Timestamp, to: Timestamp, longest: Option<i64>) -> (Vec<(Timestamp, Timestamp)>, bool) {
    if to <= from {
        return (Vec::new(), true);
    }
    let step = longest.map_or(to.saturating_sub(from), |l| l.max(1));
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        if out.len() >= MAX_PARTS {
            return (out, false);
        }
        let end = at.saturating_add(step).min(to);
        out.push((at, end));
        at = end;
    }
    (out, true)
}

/// The IANA name of `zone`, for a query's `timeZone`: none for this computer's unnamed zone and a bare
/// offset.
fn iana(zone: Zone) -> Option<String> {
    let id = zone.id();
    (!id.is_empty() && !id.starts_with("UTC")).then_some(id)
}

/// What the queries for the stretch `from`..`to` cover: their `timeZone` (and that zone), and the first
/// and last wall-clock time there, in civil seconds. The draft reads `after`, `before` and a floating
/// event's start in that zone (§5.11, §5.11.1), so it is `floating`, the zone a floating event is read
/// in here, with the stretch as its wall-clock times, and as the wall-clock times of UTC too: an event
/// shown without a time is read as its days in UTC ([`event::read`]), and the server reads those days in
/// the query's zone. An end the clocks show twice is moved on by what they went back, till it is no
/// earlier than the end of the stretch, so that nothing at the end is cut. A zone without an IANA name is
/// asked in UTC, the stretch widened by its offset, so that no floating event in it is left out. Then it
/// is widened by [`FARTHEST`] at either end: an event shown without a time in a zone of its own (one in
/// Los Angeles, say) is read here as its days in UTC, and the server takes it for those days in its
/// zone, as much as that far from UTC. (What comes from outside the stretch is left out when it is read.)
fn cover(from: Timestamp, to: Timestamp, floating: Zone) -> (String, Zone, i64, i64) {
    let Some(name) = iana(floating) else {
        let offsets = [0, floating.offset_seconds_at(from), floating.offset_seconds_at(to)];
        let (low, high) = (offsets.iter().copied().min().unwrap_or(0), offsets.iter().copied().max().unwrap_or(0));
        return (
            "Etc/UTC".to_string(),
            Zone::UTC,
            from.saturating_add(low).saturating_sub(FARTHEST),
            to.saturating_add(high).saturating_add(FARTHEST),
        );
    };
    let mut end = to;
    // (Each turn moves the end on by as much as it is short: the change of the clocks it fell in.)
    for _ in 0..4 {
        let short = to.saturating_sub(floating.instant(floating.wall(end)));
        if short <= 0 {
            break;
        }
        end = end.saturating_add(short);
    }
    let low = floating.wall(from).civil_seconds().min(from);
    let high = floating.wall(end).civil_seconds().max(to);
    (name, floating, low.saturating_sub(FARTHEST), high.saturating_add(FARTHEST))
}

/// The query's `timeZone`, and the `after` and `before` of each query for the stretch `from`..`to`: what
/// [`cover`] says, in parts of `longest` seconds at the most (none: one part), and whether they are all
/// of it. A server may count a part's length in time rather than on the clock, so a part is shorter by the
/// most the zone's clocks go back then (when that leaves anything of it).
pub(super) fn window(from: Timestamp, to: Timestamp, floating: Zone, longest: Option<i64>) -> (String, Vec<(String, String)>, bool) {
    if to <= from {
        return (String::new(), Vec::new(), true);
    }
    let (name, zone, low, high) = cover(from, to, floating);
    let back = zone
        .transitions(low.saturating_sub(86_400), high.saturating_add(86_400))
        .iter()
        .map(|t| i64::from(t.before) - i64::from(t.after))
        .max()
        .unwrap_or(0)
        .max(0);
    let (pieces, all) = parts(low, high, longest.map(|l| Some(l.saturating_sub(back)).filter(|less| *less > 0).unwrap_or(l)));
    let text = |civil: i64| event::local_text(DateTime::from_civil_seconds(civil));
    (name, pieces.into_iter().map(|(a, b)| (text(a), text(b))).collect(), all)
}

impl<H: HttpExchange> Run<'_, H> {
    /// The calendars part of the run (see the module).
    pub(super) async fn calendars(&self, asked: &JmapCalendarsRequest) -> Calendars {
        let mut out = Calendars::default();
        let session = self.connection.client().session();
        if !session.has_capability(CAPABILITY_CALENDARS) {
            // A server without calendars is asked nothing.
            return out;
        }
        let longest = |a: &crate::Account| {
            a.capability(CAPABILITY_CALENDARS)
                .and_then(|c| c.get("maxExpandedQueryDuration"))
                .and_then(Value::as_str)
                .and_then(event::duration)
                .map(|(days, seconds)| days.saturating_mul(86_400).saturating_add(seconds))
                .filter(|seconds| *seconds > 0)
        };
        let mut owners: Vec<Owner> = Vec::new();
        if let Some(own) = session.primary_account(CAPABILITY_CALENDARS).or_else(|| Some(self.connection.client().account_id()))
            && let Some(a) = session.account(own).filter(|a| a.has_capability(CAPABILITY_CALENDARS))
        {
            owners.push(Owner { account: own.as_str().to_string(), own: true, owner: None, prefix: String::new(), longest: longest(a) });
        }
        // An account left out for the cap: the list is not all of them.
        let mut omitted = false;
        for (id, a) in session.accounts() {
            if a.is_personal() || !a.has_capability(CAPABILITY_CALENDARS) || owners.iter().any(|o| o.account == id.as_str()) {
                continue;
            }
            if owners.len() >= MAX_ACCOUNTS {
                omitted = true;
                break;
            }
            let name = a.name().trim();
            let address = if mailcraft_model::is_valid_email(name) { name.to_string() } else { String::new() };
            let owner = CalendarOwner { address, name: name.to_string() }.cleaned();
            owners.push(Owner { account: id.as_str().to_string(), own: false, owner, prefix: format!("{}/", id.as_str()), longest: longest(a) });
        }
        // The calendars of each account, in the order they are shown.
        let mut listed: Vec<(usize, Vec<Listed>)> = Vec::new();
        let mut complete = !omitted;
        // The user's own list could not be read (or was cut off, with none of it shown): no other
        // calendar stands in for its main one.
        let mut own_unread = false;
        for (at, owner) in owners.iter().enumerate() {
            match self.calendar_list(owner).await {
                Ok((list, whole)) => {
                    complete &= whole;
                    own_unread |= owner.own && !whole && list.is_empty();
                    listed.push((at, list));
                }
                Err(stop) => {
                    complete = false;
                    own_unread |= owner.own;
                    if self.calendars_trouble(&mut out, stop) {
                        return out;
                    }
                }
            }
        }
        // The list as the engine takes it, capped; the main one is the own account's default, else
        // (none of its own) the first shared one.
        let mut download = CalendarsDownload { account: self.request.account, email: self.request.email.clone(), ..Default::default() };
        let mut shown: Vec<(usize, Vec<Listed>)> = Vec::new();
        for (at, list) in listed {
            let room = MAX_REMOTE_CALENDARS.saturating_sub(download.calendars.len());
            complete &= list.len() <= room;
            let Some(owner) = owners.get(at) else { continue };
            let kept: Vec<Listed> = list.into_iter().take(room).collect();
            for l in &kept {
                let mut calendar = l.calendar.clone();
                calendar.main = download.calendars.is_empty() && !own_unread;
                calendar.id = format!("{}{}", owner.prefix, l.id);
                download.calendars.push(calendar);
            }
            shown.push((at, kept));
        }
        download.complete = complete;
        let main = download.calendars.first().filter(|c| c.main).map(|c| c.id.clone());
        // No calendar at all, every list read whole: the main one stays in the engine, and its events go.
        if complete && download.calendars.is_empty() {
            out.events.push(EventsDownload {
                account: self.request.account,
                email: self.request.email.clone(),
                from: asked.from,
                to: asked.to,
                complete: true,
                has_categories: true,
                ..Default::default()
            });
        }
        out.list = Some(download);
        let floating = Zone::named(&asked.zone).unwrap_or(Zone::LOCAL);
        // (What the events may still come to, every account's together, and whether that ran out.)
        let mut budget = (MAX_BYTES, false);
        for (at, list) in &shown {
            let Some(owner) = owners.get(*at) else { continue };
            if list.is_empty() {
                continue;
            }
            let read = self.read_events(owner, list, asked, floating, budget).await;
            budget = (read.left, read.spent);
            for (l, events) in list.iter().zip(read.events) {
                let id = format!("{}{}", owner.prefix, l.id);
                out.events.push(EventsDownload {
                    account: self.request.account,
                    email: self.request.email.clone(),
                    calendar: if main.as_ref() == Some(&id) { String::new() } else { id },
                    from: asked.from,
                    to: asked.to,
                    complete: read.complete,
                    events,
                    has_categories: true,
                    ..Default::default()
                });
            }
            if let Some(stop) = read.stop
                && self.calendars_trouble(&mut out, stop)
            {
                return out;
            }
        }
        out
    }

    /// Note `stop`: a line for a step's trouble (false: go on), or the end of the calendars (true).
    fn calendars_trouble(&self, out: &mut Calendars, stop: Stop) -> bool {
        match stop {
            Stop::Failed(error) | Stop::Down(error) => {
                out.trouble.get_or_insert_with(|| self.said(&error));
                false
            }
            stop => {
                out.stop = Some(stop);
                true
            }
        }
    }

    /// A request of one call of calendars, and its answer.
    async fn calendars_call(&self, method: &str, args: Map<String, Value>, most: usize) -> Result<Value, Stop> {
        self.check()?;
        let mut request = calendars_request(most)?;
        let call = request.add_call(method, args)?;
        let mut answers = self.post(&request).await?;
        Self::take(&mut answers, &call, method)
    }

    /// `Calendar/get` of `owner`'s account: the calendars to show, in the server's order (`sortOrder`,
    /// then the name, then the id), the default one first in the user's own account, [`MAX_REMOTE_CALENDARS`]
    /// at the most; and whether the list is all of them (every entry read, none to show left out for the
    /// cap). Those not to be shown are left out before the cap, so that they take no room (the answer is
    /// held to [`LIST_BYTES`]).
    async fn calendar_list(&self, owner: &Owner) -> Result<(Vec<Listed>, bool), Stop> {
        let args = arguments(&get(&owner.account, None, &CALENDAR_PROPERTIES))?;
        let answer = self.calendars_call("Calendar/get", args, LIST_BYTES).await?;
        let Some(list) = answer.get("list").and_then(Value::as_array) else {
            return Err(Stop::Failed(crate::connection::unusable("the answer has no list of calendars").into()));
        };
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut whole = true;
        let mut calendars: Vec<Listed> = Vec::new();
        for value in list {
            match event::calendar(value, owner.owner.as_ref()) {
                Some(l) if seen.insert(l.id.clone()) => {
                    // (Not subscribed to: the user has not asked to see it. Not readable: nothing to show.)
                    if l.subscribed != Some(false) && l.may_read {
                        calendars.push(l);
                    }
                }
                _ => whole = false,
            }
        }
        calendars.sort_by(|a, b| a.sort.cmp(&b.sort).then_with(|| a.calendar.name.cmp(&b.calendar.name)).then_with(|| a.id.cmp(&b.id)));
        if owner.own
            && let Some(at) = calendars.iter().position(|c| c.default)
        {
            let default = calendars.remove(at);
            calendars.insert(0, default);
        }
        whole &= calendars.len() <= MAX_REMOTE_CALENDARS;
        calendars.truncate(MAX_REMOTE_CALENDARS);
        Ok((calendars, whole))
    }

    /// The events of `calendars` (of `owner`'s account) in the stretch `asked` names, as long as the
    /// bytes `left` last (none, when they are `spent`): see the module.
    async fn read_events(
        &self,
        owner: &Owner,
        calendars: &[Listed],
        asked: &JmapCalendarsRequest,
        floating: Zone,
        (left, spent): (usize, bool),
    ) -> Read {
        let page = usize::try_from(self.connection.client().limits().max_objects_in_get()).unwrap_or(usize::MAX).clamp(1, PAGE);
        // Enough for every part and for MAX_EVENTS twice over: a server that lists ids for ever is
        // asked no more than that.
        let queries = MAX_PARTS.saturating_add(MAX_EVENTS.div_ceil(page)).saturating_mul(2);
        let mut read = Read {
            events: vec![Vec::new(); calendars.len()],
            complete: !spent,
            stop: None,
            state: None,
            queries,
            left,
            spent,
            every_property: false,
            splits: MAX_SPLITS,
            stretch: (asked.from, asked.to),
        };
        if spent {
            return read;
        }
        // (What the queries cover, in the zone of floating events, in parts: see [`window`].)
        let (zone, parts, all) = window(asked.from, asked.to, floating, owner.longest);
        read.complete &= all;
        // Parts are read one after another, each by a query of its own: an event that moved meanwhile
        // from a part not read yet to one read already is in neither. The state of the account's events
        // before the first part and after the last says whether any changed in between.
        let bracket = parts.len() > 1;
        if bracket && let Err(stop) = self.events_state(owner, &mut read).await {
            read.stop = Some(stop);
            return read;
        }
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut count = 0usize;
        for part in &parts {
            if let Err(stop) = self.read_part(owner, calendars, (&zone, part), page, floating, &mut seen, &mut count, &mut read).await {
                read.complete = false;
                read.stop = Some(stop);
                return read;
            }
            if count >= MAX_EVENTS || read.spent {
                read.complete = false;
                break;
            }
        }
        if bracket
            && read.complete
            && let Err(stop) = self.events_state(owner, &mut read).await
        {
            read.stop = Some(stop);
        }
        read
    }

    /// The state of `owner`'s events (a `CalendarEvent/get` of none, RFC 8620 §5.1), held up to the one
    /// `read` has seen: one that differs, or none, makes what is read not complete, as does a call that
    /// fails; a busy server, a refused sign-in and a stop end the read.
    async fn events_state(&self, owner: &Owner, read: &mut Read) -> Result<(), Stop> {
        let none: &[&str] = &[];
        let answer = match self.calendars_call("CalendarEvent/get", arguments(&get(&owner.account, Some(none), &["id"]))?, QUERY_BYTES).await {
            Ok(answer) => answer,
            Err(Stop::Failed(_) | Stop::Down(_)) => {
                read.complete = false;
                return Ok(());
            }
            Err(stop) => {
                read.complete = false;
                return Err(stop);
            }
        };
        let state = answer.get("state").and_then(Value::as_str).unwrap_or("").to_string();
        if state.is_empty() || read.state.get_or_insert_with(|| state.clone()) != &state {
            read.complete = false;
        }
        Ok(())
    }

    /// One part of the stretch: its ids a page at a time, then their events.
    #[allow(clippy::too_many_arguments)]
    async fn read_part(
        &self,
        owner: &Owner,
        calendars: &[Listed],
        (zone, (after, before)): (&str, &(String, String)),
        page: usize,
        floating: Zone,
        seen: &mut BTreeSet<String>,
        count: &mut usize,
        read: &mut Read,
    ) -> Result<(), Stop> {
        let mut position = 0usize;
        let mut query_state: Option<String> = None;
        let mut listed: BTreeSet<String> = BTreeSet::new();
        loop {
            let Some(left) = read.queries.checked_sub(1) else {
                read.complete = false;
                return Ok(());
            };
            read.queries = left;
            let args = Map::from_iter([
                ("accountId".to_string(), json!(owner.account)),
                ("filter".to_string(), json!({"after": after, "before": before})),
                ("sort".to_string(), json!([{"property": "start", "isAscending": true}])),
                ("position".to_string(), json!(position)),
                ("limit".to_string(), json!(page)),
                ("calculateTotal".to_string(), json!(true)),
                ("expandRecurrences".to_string(), json!(true)),
                ("timeZone".to_string(), json!(zone)),
            ]);
            let answer = self.calendars_call("CalendarEvent/query", args, QUERY_BYTES).await?;
            let now = answer.get("queryState").and_then(Value::as_str).unwrap_or("").to_string();
            if now.is_empty() || query_state.get_or_insert_with(|| now.clone()) != &now {
                // It changed while it was read: what was read stands, nothing is taken as gone.
                read.complete = false;
                return Ok(());
            }
            let raw = answer.get("ids").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            let ids: Vec<&str> = raw.iter().take(page).filter_map(Value::as_str).filter(|id| Id::new(id).is_ok()).collect();
            read.complete &= ids.len() == raw.len().min(page);
            let total = answer.get("total").and_then(Value::as_u64).and_then(|t| usize::try_from(t).ok());
            if ids.is_empty() {
                read.complete &= total.is_some_and(|t| t <= position);
                return Ok(());
            }
            // Each id once in the part (one listed twice: the list moved under it). A page of none
            // but those listed already says nothing new: asking on would never end.
            let new = ids.iter().filter(|id| listed.insert((**id).to_string())).count();
            read.complete &= new == ids.len();
            if new == 0 {
                return Ok(());
            }
            let fresh: Vec<&str> = ids.iter().copied().filter(|id| !seen.contains(*id)).collect();
            self.read_some(owner, calendars, &fresh, floating, seen, count, read).await?;
            position = position.saturating_add(ids.len());
            if *count >= MAX_EVENTS || read.spent {
                read.complete = false;
                return Ok(());
            }
            match total {
                Some(t) if position >= t => return Ok(()),
                Some(_) => {}
                // (No total: on until a page comes back empty.)
                None => read.complete = false,
            }
        }
    }

    /// `CalendarEvent/get` of `ids` of `owner`'s account: the properties read ([`EVENT_PROPERTIES`]), or
    /// `every` one of them.
    async fn events_get(&self, owner: &Owner, ids: &[&str], every: bool) -> Result<Value, Stop> {
        let mut args = get(&owner.account, Some(ids), &EVENT_PROPERTIES);
        if every {
            args.properties = None;
        }
        self.calendars_call("CalendarEvent/get", arguments(&args)?, EVENTS_BYTES).await
    }

    /// `CalendarEvent/get` of `ids`, each cut to size and put in the first of `calendars` it is in, as
    /// long as the bytes left last. Ids whose answer is too large are asked for in halves, down to one: one
    /// that is too large on its own (or once no more halves may be asked for) is left out, and is not asked
    /// for again in the run.
    #[allow(clippy::too_many_arguments)]
    async fn read_some(
        &self,
        owner: &Owner,
        calendars: &[Listed],
        ids: &[&str],
        floating: Zone,
        seen: &mut BTreeSet<String>,
        count: &mut usize,
        read: &mut Read,
    ) -> Result<(), Stop> {
        // (What is still to be asked for, the next last.)
        let mut work: Vec<&[&str]> = vec![ids];
        while let Some(some) = work.pop() {
            if some.is_empty() {
                continue;
            }
            match self.events_got(owner, some, read).await {
                Ok(answer) => {
                    take_events(owner, calendars, some, &answer, (floating, &self.request.email), seen, count, read);
                    if read.spent {
                        return Ok(());
                    }
                }
                Err(stop) if too_large(&stop) => {
                    if let (true, Some(left)) = (some.len() > 1, read.splits.checked_sub(1)) {
                        read.splits = left;
                        let (first, second) = some.split_at(some.len() / 2);
                        work.push(second);
                        work.push(first);
                    } else {
                        log::debug!("jmap calendars: {} events too large to be read are left out", some.len());
                        read.complete = false;
                        seen.extend(some.iter().map(|id| (*id).to_string()));
                    }
                }
                Err(stop) => return Err(stop),
            }
        }
        Ok(())
    }

    /// `CalendarEvent/get` of `ids`, asked again for every property when the server refuses those asked
    /// for, and so from then on.
    async fn events_got(&self, owner: &Owner, ids: &[&str], read: &mut Read) -> Result<Value, Stop> {
        match self.events_get(owner, ids, read.every_property).await {
            // A property the server does not know may be refused as invalid (RFC 8620 §5.1): one of
            // draft-35 by an older server, one it reserves by a newer. Asked again for every property
            // (the draft's /get without `properties`), which every server answers, and so from then on.
            Err(Stop::Failed(Failure::Call(CallFailure::Method(error))))
                if !read.every_property && *error.kind() == MethodErrorKind::InvalidArguments =>
            {
                read.every_property = true;
                self.events_get(owner, ids, true).await
            }
            answer => answer,
        }
    }
}

/// Whether a call failed with `stop` for its size: its answer too large to be read (or too complex), its
/// request too large for the server, or more ids than the server takes at once (RFC 8620 §5.1). Fewer ids
/// may then be asked for.
fn too_large(stop: &Stop) -> bool {
    match stop {
        Stop::Failed(Failure::Request(error)) => matches!(
            error,
            Error::TooLarge { .. } | Error::Build(BuildError::TooLarge { .. }) | Error::Unusable(Unusable::BodyTooLarge | Unusable::TooComplex)
        ),
        Stop::Failed(Failure::Call(CallFailure::Method(error))) => *error.kind() == MethodErrorKind::RequestTooLarge,
        _ => false,
    }
}

/// The events of `answer`, a `CalendarEvent/get` of `ids`: each cut to size and put in the first of
/// `calendars` it is in (a floating one read in `floating`, the account's address `email`), as long as the
/// bytes left last.
#[allow(clippy::too_many_arguments)]
fn take_events(
    owner: &Owner,
    calendars: &[Listed],
    ids: &[&str],
    answer: &Value,
    (floating, email): (Zone, &str),
    seen: &mut BTreeSet<String>,
    count: &mut usize,
    read: &mut Read,
) {
    let asked: BTreeSet<&str> = ids.iter().copied().collect();
    let mut answered: BTreeSet<String> = BTreeSet::new();
    for value in answer.get("list").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default().iter().take(ids.len()) {
        let Some(id) = event::id_of(value).filter(|id| asked.contains(id.as_str()) && !answered.contains(id)) else { continue };
        answered.insert(id.clone());
        seen.insert(id.clone());
        // (In none of the calendars read: one not subscribed to, or not readable.)
        let Some(at) = calendars.iter().position(|c| event::is_in(value, &c.id)) else { continue };
        let Some(l) = calendars.get(at) else { continue };
        let reading = Reading { floating, email, own: owner.own, defaults: l.defaults };
        let Some(mut e) = event::read(value, &format!("{}{id}", owner.prefix), &reading).filter(|_| *count < MAX_EVENTS) else {
            read.complete = false;
            continue;
        };
        // (Found by the queries' wider reach, and not in the stretch as it is read here.)
        if e.start >= read.stretch.1 || e.end.max(e.start.saturating_add(1)) <= read.stretch.0 {
            continue;
        }
        // Cut to the size the mailbox keeps at once, not after the run has held all of it.
        e.tidy();
        let bytes = size(&e);
        if e.id.is_empty() {
            read.complete = false;
        } else if bytes > read.left {
            // The run has read all it may: nothing more is.
            (read.complete, read.spent, read.left) = (false, true, 0);
            break;
        } else if let Some(list) = read.events.get_mut(at) {
            list.push(e);
            read.left = read.left.saturating_sub(bytes);
            *count = count.saturating_add(1);
        }
    }
    // One listed and not read (gone meanwhile, or left out): this read is not all of it.
    read.complete &= ids.iter().all(|id| answered.contains(*id));
}
