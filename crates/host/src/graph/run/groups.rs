// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendars of Microsoft 365 groups that the owner opened by address (#2353), read and
//! written apart from everything else in a calendar job, with a token of their own.
//!
//! Graph keeps a group's calendar at `/groups/{id}/…` only, and reading it takes `Group.Read.All`,
//! which an organisation's administrator gives; a job never asks for it unless a group is there.
//! A group's address opened for the first time is found to be one when Graph refuses it at
//! `/users/{address}` (`ErrorGroupIsUsedInNonGroupURI`, as the rest of the job asks it): only then
//! is a token asked for, the group looked up by its address, and its calendar read. From then on
//! the mailbox keeps the group's id with the address, and the job reads it at the group's id
//! without asking at the address again. Without the permission the calendar waits, said as such
//! ([`OpenedWhy::GroupPermission`]), and the rest of the job is as it was.
//!
//! Changing a group's events (#2353) takes `Group.ReadWrite.All`, which an organisation's
//! administrator gives too, with `User.Read` to check that the owner is a member. No sign-in's
//! page asks for them: a job with a group's calendar to list, or with a group's changes to send,
//! asks for a token with them in place of the one that reads, and until the administrator allowed
//! them it reads as before. Graph says no group's calendar can be changed (`canEdit` is always
//! false), so a group's calendar is changed here when the token may change groups and the owner
//! is a member of that group, which is asked before anything is sent; otherwise it is read-only,
//! and its changes wait here, saying why, as those of any calendar whose rights shrank do: they go
//! up once it may be changed again. They go up after the rest of the job's, before the groups'
//! calendars come down.

use mailcraft_model::remote::{
    CalendarAsk, EventChangeKind, EventOp, EventOutcome, EventResult, EventsUpload, EventsUploaded, OpenedRefusal, OpenedWhy, RemoteCalendar,
    opened_id,
};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, OAuth, OpenedCalendar};
use mailcraft_net::NetError;
use mailcraft_net::graph::{self, GroupLookup, Opened};
use mailcraft_net::oauth::GraphTokens;

use super::{CALENDAR_AHEAD, CALENDAR_BEHIND};
use crate::graph::{GraphRequest, GraphResult};

/// How a token for groups is had: from the sign-in settings and a refresh token, one that may
/// change them too when asked to (`true`).
pub type RenewGroups<'a> = &'a dyn Fn(&OAuth, &str, bool) -> Result<GraphTokens, NetError>;

/// What a calendar job has to do with groups' calendars, taken off the job before it runs.
#[derive(Default)]
pub(super) struct GroupsAsk {
    /// The groups opened by address whose id the mailbox knows, at most
    /// [`mailcraft_model::MAX_OPENED_CALENDARS`].
    known: Vec<OpenedCalendar>,
    /// What the job asked of their calendars (the series it expects in each).
    asks: Vec<CalendarAsk>,
    /// The job brings the list of calendars down too.
    directory: bool,
    /// The stretch of days the job brings down, when it brings any.
    stretch: Option<(i64, i64)>,
    account: Account,
    oauth: OAuth,
    refresh: String,
    /// Whose sign-in the token must be ([`GraphRequest::signer`]).
    signer: Option<Account>,
    /// The changes to the known groups' calendars, taken off the job's upload (the rest of it as
    /// it was), and the zone they are written in.
    writes: Option<EventsUpload>,
    zone: String,
}

impl GroupsAsk {
    /// Take the groups the mailbox knows off `request`, and the changes to their calendars, so
    /// that the rest of the job never asks at their addresses. Only a calendar job of the owner's
    /// own account reads and writes them: not a mail run nor a shared mailbox's. `zone` is the
    /// job's, which changes are written in.
    pub(super) fn take(request: &mut GraphRequest, zone: &str) -> GroupsAsk {
        if request.mail.is_some() || request.account.is_shared() {
            return GroupsAsk::default();
        }
        let (known, people): (Vec<OpenedCalendar>, Vec<OpenedCalendar>) =
            std::mem::take(&mut request.account.opened_calendars).into_iter().partition(|opened| !opened.group.is_empty());
        request.account.opened_calendars = people;
        let ids: Vec<String> = known.iter().map(|opened| opened_id(&opened.address)).collect();
        let of_group = |calendar: &str| ids.iter().any(|id| id.eq_ignore_ascii_case(calendar));
        let (asks, others): (Vec<CalendarAsk>, Vec<CalendarAsk>) =
            std::mem::take(&mut request.asks).into_iter().partition(|ask| of_group(&ask.calendar));
        request.asks = others;
        let writes = request.changes.as_mut().and_then(|upload| {
            let (groups, rest): (Vec<EventOp>, Vec<EventOp>) = std::mem::take(&mut upload.ops).into_iter().partition(|op| of_group(&op.calendar));
            upload.ops = rest;
            // (The reminders dismissed or snoozed stay with the rest: no group's event has one of the owner's, #2860.)
            let base =
                EventsUpload { account: upload.account, email: upload.email.clone(), zone: upload.zone.clone(), ops: groups, ..Default::default() };
            (!base.ops.is_empty()).then_some(base)
        });
        let now = mailcraft_time::now();
        let stretch = if request.directory { request.calendar.or(Some((now - CALENDAR_BEHIND, now + CALENDAR_AHEAD))) } else { request.calendar };
        GroupsAsk {
            known: known.into_iter().take(mailcraft_model::MAX_OPENED_CALENDARS).collect(),
            asks,
            directory: request.directory,
            stretch,
            account: request.account.clone(),
            oauth: request.oauth.clone(),
            refresh: request.refresh.clone(),
            signer: request.signer.clone(),
            writes,
            zone: zone.to_string(),
        }
    }

    /// The known groups this job reads: with the list of calendars, all of them; otherwise those
    /// the job asked for.
    fn read_now(&self) -> impl Iterator<Item = &OpenedCalendar> {
        self.known.iter().filter(|opened| self.directory || (self.stretch.is_some() && series_of(self, &opened.address).is_some()))
    }

    /// How many of the calendars that come down in this job are kept for the known groups'
    /// ([`MAX_OTHER_CALENDARS`](super::MAX_OTHER_CALENDARS) in all): those opened by address come
    /// first, so the rest of the job brings down no more than leave them room.
    pub(super) fn reserved(&self) -> usize {
        if self.stretch.is_none() { 0 } else { self.read_now().count().min(super::MAX_OTHER_CALENDARS) }
    }
}

/// Read the groups' calendars into `out` after the rest of the job, once the changes to them went
/// up: with the list of calendars, every group the mailbox knows and the addresses the job found
/// to be groups'; otherwise the known groups the job asked for. Nothing, not even a token, when
/// there are none and no changes, or when the job's own sign-in was refused or doesn't cover what
/// it asked for. When they can't be read now, each says why on the list (and the changes wait).
/// Answers the token renewed for groups, when one was: its refresh token is the account's newest
/// ([`hand_back`]).
pub(super) fn read_groups(out: &mut GraphResult, mut ask: GroupsAsk, renew: RenewGroups<'_>) -> Option<Tokens> {
    // Graph asked for a pause, or couldn't be reached, while the job's own changes or reminders
    // went up: the groups' wait for the next job, unanswered, and nothing is asked for their sake.
    // (What is read is read all the same, as the job's own calendars are.)
    if out.uploaded.as_ref().is_some_and(|own| own.paused) {
        ask.writes = None;
    }
    let found: Vec<String> = match (&out.calendars, ask.directory) {
        (Some(list), true) => list.refused.iter().filter(|refusal| refusal.why == OpenedWhy::IsGroup).map(|r| r.address.clone()).collect(),
        _ => Vec::new(),
    };
    let known: Vec<(String, String)> = ask.read_now().map(|opened| (opened.address.clone(), opened.group.clone())).collect();
    if known.is_empty() && found.is_empty() && ask.writes.is_none() {
        return None;
    }
    if out.token_refused || out.sign_in_refused || out.consent_needed {
        // Not looked up: nothing says the addresses found to be groups' have no calendar. (Nor is
        // a change to one sent or answered: it waits for the next job.)
        for address in &found {
            refuse(out, address, OpenedWhy::Unreachable);
        }
        return None;
    }
    let pending: Vec<String> = known.iter().map(|(address, _)| address.clone()).chain(found.iter().cloned()).collect();
    let mut renewed = None;
    if let Err(why) = read(out, &ask, renew, known, &found, &mut renewed) {
        // (Said by what happened, never by whom.)
        log::info!("calendar: the calendars of groups aren't read in this run ({why:?})");
        for address in &pending {
            refuse(out, address, why);
        }
        // Without even reading them allowed, no change to one can be made now either: each says
        // so, and waits for the permission (an administrator may give it yet). Anything else, and
        // they wait unanswered, tried again with the next job.
        if let (OpenedWhy::GroupPermission, Some(writes)) = (why, &ask.writes) {
            let ops = without_answers(out, writes, writes.ops.clone());
            answer(out, writes, ops, EventResult::Failed, NOT_ALLOWED);
        }
    }
    renewed
}

/// The refresh token of the token `renewed` for groups goes back with the job's `kept` tokens: it
/// is the account's newest. Only the refresh token: the groups' access token is for groups (to
/// read them, or to change them too) and nothing else, so it never stands in for the job's. A job
/// that got no tokens of its own (it used the one it was handed) hands back the refresh token with
/// no access token, and whoever takes it keeps the access token it has.
pub(super) fn hand_back(kept: &mut Option<Tokens>, renewed: Option<Tokens>) {
    let Some(renewed) = renewed.filter(|tokens| !tokens.refresh.is_empty()) else { return };
    match kept {
        Some(kept) => kept.refresh = renewed.refresh,
        None => {
            *kept = Some(Tokens { refresh: renewed.refresh, name: renewed.name, email: renewed.email, tenant: renewed.tenant, ..Default::default() })
        }
    }
}

/// The series the job expects in the calendar opened at `address`, when it asked for that calendar.
fn series_of(ask: &GroupsAsk, address: &str) -> Option<Vec<String>> {
    let calendar = opened_id(address);
    ask.asks.iter().find(|a| a.calendar.eq_ignore_ascii_case(&calendar)).map(|a| a.series.clone())
}

/// [`read_groups`] with a token of the groups' own (put in `renewed` once it is had): `Err` when
/// there is none to read them with now. A refusal of that token is the groups' alone: the job's
/// own token stands.
fn read(
    out: &mut GraphResult,
    ask: &GroupsAsk,
    renew: RenewGroups<'_>,
    mut groups: Vec<(String, String)>,
    found: &[String],
    renewed: &mut Option<Tokens>,
) -> Result<(), OpenedWhy> {
    // A sign-in that names somebody else reads nothing: the job's, or the one renewed for groups
    // (logged without naming anybody).
    let foreign = |tokens: Option<&mailcraft_model::sync::Tokens>| {
        ask.signer.as_ref().is_some_and(|s| crate::job_sign_in::foreign_sign_in(s, tokens).is_some())
    };
    // (The newest refresh token there is: the job's own, when it got one.)
    let refresh = out.tokens.as_ref().map(|t| t.refresh.clone()).filter(|r| !r.is_empty()).unwrap_or_else(|| ask.refresh.clone().into());
    let usable = !refresh.is_empty() && !foreign(out.tokens.as_ref());
    let renew_now = |write: bool| match usable {
        true => renew(&ask.oauth, &refresh, write),
        false => Err(NetError::Config("no sign-in of the account's own to renew".into())),
    };
    // One that may change groups when there is something to change, or rights to tell (`write`:
    // whether it was had; `None` when that isn't known now); else one that reads them. When the
    // one to change them couldn't be had for want of something other than consent, a refusal of
    // the one to read them doesn't say reading them isn't allowed: nothing is known now. (Consent
    // is the administrator's, or a step of the sign-in the organisation asks for, such as a
    // second factor: Microsoft's `interaction_required`. Either may come yet.)
    let (got, write, unsure) = match (ask.directory || ask.writes.is_some()).then(|| renew_now(true)) {
        Some(Ok(tokens)) => (Ok(tokens), Some(true), None),
        Some(Err(e)) if e.is_consent_needed() => (renew_now(false), Some(false), None),
        Some(Err(e)) => (renew_now(false), None, Some(e)),
        None => (renew_now(false), None, None),
    };
    let tokens = got.map_err(|e| if e.is_consent_needed() && unsure.is_none() { OpenedWhy::GroupPermission } else { OpenedWhy::Unreachable })?.tokens;
    if foreign(Some(&tokens)) {
        log::warn!("calendar: the renewed sign-in for groups is another account's; nothing of them is read");
        return Err(OpenedWhy::Unreachable);
    }
    // Read only for now, and the job says it didn't all work: the list is asked for again, and
    // the groups' changes held back meanwhile go up once the token to change them is had.
    if let Some(e) = unsure {
        out.errors.push(format!("Couldn't get the sign-in to change groups' calendars just now: {e}"));
    }
    let access = tokens.access.clone();
    *renewed = Some(tokens);
    for address in found.iter().take(mailcraft_model::MAX_OPENED_CALENDARS) {
        match graph::group_of(&access, address) {
            GroupLookup::Found(id) => groups.push((address.clone(), id)),
            // A distribution list or a security group: it has no calendar (the refusal stands).
            GroupLookup::NotFound => {}
            GroupLookup::NoPermission => refuse(out, address, OpenedWhy::GroupPermission),
            GroupLookup::Unreachable => refuse(out, address, OpenedWhy::Unreachable),
            GroupLookup::SignInRefused => return Err(OpenedWhy::Unreachable),
        }
    }
    // Which of the groups the owner is a member of, asked once before anything is written to one
    // (with a token that may change groups: else it changes none of them).
    let members = match write {
        Some(true) => {
            let mut ids: Vec<String> = ask.known.iter().map(|opened| opened.group.clone()).collect();
            for (_, id) in &groups {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
            graph::member_of(&access, &ids)
        }
        _ => Some(Vec::new()),
    };
    let member = |id: &str| write == Some(true) && members.as_ref().is_some_and(|members| members.iter().any(|m| m.eq_ignore_ascii_case(id)));
    write_groups(out, ask, &access, write, members.as_deref())?;
    // Membership that couldn't be asked makes each group's calendar read only for now: the job
    // says it didn't all work (once: a change held for it already says so), and the list is asked
    // for again.
    let held = out.uploaded.as_ref().is_some_and(|uploaded| uploaded.outcomes.iter().any(|outcome| outcome.error == UNASKED));
    if write == Some(true) && members.is_none() && !held {
        out.errors.push(format!("Groups' calendars are read only for now: {UNASKED}"));
    }
    // With the list: each group's calendar, named as the server names it, which the owner may
    // change when the token may and he is a member of the group.
    if ask.directory {
        let mut read = Vec::with_capacity(groups.len());
        for (address, id) in groups {
            match graph::open_group_calendar(&access, &address, &id, member(&id)) {
                Opened::Read(calendar) => {
                    listed(out, *calendar);
                    read.push((address, id));
                }
                Opened::Refused(why) => {
                    log::info!("calendar: a group's calendar opened by address couldn't be read ({why:?})");
                    refuse(out, &address, why);
                }
                Opened::SignInRefused => return Err(OpenedWhy::Unreachable),
            }
        }
        groups = read;
    }
    let Some((from, to)) = ask.stretch else { return Ok(()) };
    // No more calendars come down than are taken in: the rest of the job kept room for these
    // ([`GroupsAsk::reserved`]); an address found to be a group's now has what is left.
    let room = super::MAX_OTHER_CALENDARS.saturating_sub(out.more_events.len());
    for (address, id) in groups.into_iter().take(room) {
        let series = series_of(ask, &address).unwrap_or_default();
        let query = graph::EventsQuery { calendar: opened_id(&address), from, to, series, shared: String::new(), group: id };
        match graph::events_in(&access, &query) {
            Ok(events) => {
                log::info!("calendar: a group's calendar came down: {} events (all of them: {})", events.events.len(), events.complete);
                out.more_events.push(events.for_account(&ask.account));
            }
            Err(e) if e.is_refused_sign_in() => return Err(OpenedWhy::Unreachable),
            // A calendar that can't be read now: the list says why the next time.
            Err(e) => log::debug!("a group's calendar didn't come down: {e}"),
        }
    }
    Ok(())
}

/// What is said of a change to a group's calendar that this account can't make now: its
/// organisation's administrator hasn't allowed changing groups, or the organisation asks for a
/// step of the sign-in first, such as a second factor.
const NOT_ALLOWED: &str = "the organisation's administrator hasn't allowed MailCraft to change groups (Group.ReadWrite.All and User.Read) yet, or a step of the sign-in the organisation asks for is still to be taken";

/// What is said when whether the owner is a member of the groups couldn't be asked.
const UNASKED: &str = "whether the owner is a member of the group couldn't be asked just now";

/// What is said of a change to the calendar of a group the owner isn't a member of (yet).
const NOT_MEMBER: &str = "the owner isn't a member of the group";

/// Send the changes to the known groups' calendars, each group's to its own calendar with
/// `access`, when the token may change groups (`write`) and the owner is a member of the group
/// (`members`, the groups he is a member of; `None`: that couldn't be asked now). Without the
/// token, for a group he isn't a member of, and while that couldn't be asked, they wait, saying
/// why (each a change that failed: tried again later, never given up): the list says the group's
/// calendar can only be read, and the mailbox holds them until it may be changed again, as it
/// does for any calendar whose rights shrank. One the server refuses (403) is denied, which the
/// mailbox keeps once, as any. When whether the token may change groups isn't known now (`write`
/// is `None`), they wait unanswered. What the server made of them is beside the rest of the job's.
/// A change that fails by itself holds up no other group's; a server that asked for a pause, or
/// can't be reached, is asked nothing more, not even for the groups' calendars. `Err` then, and
/// when the token was refused part-way.
fn write_groups(out: &mut GraphResult, ask: &GroupsAsk, access: &str, write: Option<bool>, members: Option<&[String]>) -> Result<(), OpenedWhy> {
    let (Some(writes), Some(write)) = (&ask.writes, write) else { return Ok(()) };
    for opened in &ask.known {
        let calendar = opened_id(&opened.address);
        let ops = writes.ops.iter().filter(|op| op.calendar.eq_ignore_ascii_case(&calendar)).cloned().collect();
        let ops = without_answers(out, writes, ops);
        if ops.is_empty() {
            continue;
        }
        let member = members.map(|members| members.iter().any(|id| id.eq_ignore_ascii_case(&opened.group)));
        let held = match (write, member) {
            (false, _) => Some(NOT_ALLOWED),
            (true, None) => Some(UNASKED),
            (true, Some(false)) => Some(NOT_MEMBER),
            (true, Some(true)) => None,
        };
        if let Some(error) = held {
            answer(out, writes, ops, EventResult::Failed, error);
            continue;
        }
        log::info!("calendar: {} changes go to a group's calendar", ops.len());
        let upload = EventsUpload { account: writes.account, email: writes.email.clone(), zone: writes.zone.clone(), ops, ..Default::default() };
        let options = graph::EventOptions { zone: ask.zone.clone(), group: opened.group.clone(), ..Default::default() };
        let came = graph::push_events(access, &upload, &options);
        uploaded_of(out, writes).outcomes.extend(came.outcomes);
        // (The token isn't taken, or Graph is busy or can't be reached: the rest wait for the next
        // job, and nothing more of the groups is asked in this one.)
        if came.token_refused || came.paused {
            return Err(OpenedWhy::Unreachable);
        }
    }
    Ok(())
}

/// Graph takes an answer only in a person's own calendar (`/me`, `/users/{id}`), never at
/// `/groups/{id}`: one of `ops` queued for a group's is refused, never sent. The rest of them.
fn without_answers(out: &mut GraphResult, writes: &EventsUpload, ops: Vec<EventOp>) -> Vec<EventOp> {
    let (answers, rest): (Vec<EventOp>, Vec<EventOp>) = ops.into_iter().partition(|op| op.kind == EventChangeKind::Respond);
    if !answers.is_empty() {
        answer(out, writes, answers, EventResult::Refused, "a group's calendar takes no answers");
    }
    rest
}

/// What the job says of the changes `ops` it took from `writes` without sending them.
fn answer(out: &mut GraphResult, writes: &EventsUpload, ops: Vec<EventOp>, result: EventResult, error: &str) {
    let said = ops.into_iter().map(|op| EventOutcome { op, result, error: error.into(), ..Default::default() });
    uploaded_of(out, writes).outcomes.extend(said);
}

/// What the job says of its changes, made beside the rest of the job's when it said nothing yet.
fn uploaded_of<'a>(out: &'a mut GraphResult, writes: &EventsUpload) -> &'a mut EventsUploaded {
    out.uploaded.get_or_insert_with(|| EventsUploaded { account: writes.account, email: writes.email.clone(), ..Default::default() })
}

/// The group's calendar is in the list of calendars the job brought down, in place of the
/// refusal of its address when there was one.
fn listed(out: &mut GraphResult, calendar: RemoteCalendar) {
    let Some(list) = out.calendars.as_mut() else { return };
    let address = mailcraft_model::remote::opened_address(&calendar.id).unwrap_or_default();
    list.refused.retain(|refusal| !refusal.address.eq_ignore_ascii_case(&address));
    list.calendars.push(calendar);
}

/// The calendar opened at `address` couldn't be read, for `why` (in place of what the rest of the
/// job said of it), unless it was read after all. Only with a list of calendars, which is what
/// carries refusals.
fn refuse(out: &mut GraphResult, address: &str, why: OpenedWhy) {
    let Some(list) = out.calendars.as_mut() else { return };
    let id = opened_id(address);
    if list.calendars.iter().any(|calendar| calendar.id.eq_ignore_ascii_case(&id)) {
        return;
    }
    match list.refused.iter_mut().find(|refusal| refusal.address.eq_ignore_ascii_case(address)) {
        Some(refusal) => refusal.why = why,
        None => list.refused.push(OpenedRefusal { address: address.to_string(), why }),
    }
}
