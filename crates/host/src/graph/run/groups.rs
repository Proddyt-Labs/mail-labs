// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The calendars of Microsoft 365 groups that the owner opened by address (#2353), read apart
//! from everything else in a calendar job, with a token of their own.
//!
//! Graph keeps a group's calendar at `/groups/{id}/…` only, and reading it takes `Group.Read.All`,
//! which an organisation's administrator gives; a job never asks for it unless a group is there.
//! A group's address opened for the first time is found to be one when Graph refuses it at
//! `/users/{address}` (`ErrorGroupIsUsedInNonGroupURI`, as the rest of the job asks it): only then
//! is a token asked for, the group looked up by its address, and its calendar read. From then on
//! the mailbox keeps the group's id with the address, and the job reads it at the group's id
//! without asking at the address again. Without the permission the calendar waits, said as such
//! ([`OpenedWhy::GroupPermission`]), and the rest of the job is as it was. A group's calendar is
//! only read, never written.

use mailcraft_model::remote::{CalendarAsk, OpenedRefusal, OpenedWhy, RemoteCalendar, opened_id};
use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, OAuth, OpenedCalendar};
use mailcraft_net::NetError;
use mailcraft_net::graph::{self, GroupLookup, Opened};
use mailcraft_net::oauth::GraphTokens;

use super::{CALENDAR_AHEAD, CALENDAR_BEHIND};
use crate::graph::{GraphRequest, GraphResult};

/// How a token that may read groups is had: from the sign-in settings and a refresh token.
pub type RenewGroups<'a> = &'a dyn Fn(&OAuth, &str) -> Result<GraphTokens, NetError>;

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
}

impl GroupsAsk {
    /// Take the groups the mailbox knows off `request`, so that the rest of the job never asks at
    /// their addresses. Only a calendar job of the owner's own account reads them: not a mail run
    /// nor a shared mailbox's.
    pub(super) fn take(request: &mut GraphRequest) -> GroupsAsk {
        if request.mail.is_some() || request.account.is_shared() {
            return GroupsAsk::default();
        }
        let (known, people): (Vec<OpenedCalendar>, Vec<OpenedCalendar>) =
            std::mem::take(&mut request.account.opened_calendars).into_iter().partition(|opened| !opened.group.is_empty());
        request.account.opened_calendars = people;
        let ids: Vec<String> = known.iter().map(|opened| opened_id(&opened.address)).collect();
        let (asks, others): (Vec<CalendarAsk>, Vec<CalendarAsk>) =
            std::mem::take(&mut request.asks).into_iter().partition(|ask| ids.iter().any(|id| id.eq_ignore_ascii_case(&ask.calendar)));
        request.asks = others;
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

/// Read the groups' calendars into `out` after the rest of the job: with the list of calendars,
/// every group the mailbox knows and the addresses the job found to be groups'; otherwise the
/// known groups the job asked for. Nothing, not even a token, when there are none, or when the
/// job's sign-in was refused. When they can't be read now, each says why on the list. Answers
/// the token renewed for groups, when one was: its refresh token is the account's newest
/// ([`hand_back`]).
pub(super) fn read_groups(out: &mut GraphResult, ask: GroupsAsk, renew: RenewGroups<'_>) -> Option<Tokens> {
    let found: Vec<String> = match (&out.calendars, ask.directory) {
        (Some(list), true) => list.refused.iter().filter(|refusal| refusal.why == OpenedWhy::IsGroup).map(|r| r.address.clone()).collect(),
        _ => Vec::new(),
    };
    let known: Vec<(String, String)> = ask.read_now().map(|opened| (opened.address.clone(), opened.group.clone())).collect();
    if known.is_empty() && found.is_empty() {
        return None;
    }
    if out.token_refused || out.sign_in_refused {
        // Not looked up: nothing says the addresses found to be groups' have no calendar.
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
    }
    renewed
}

/// The refresh token of the token `renewed` for groups goes back with the job's `kept` tokens: it
/// is the account's newest. Only the refresh token: the groups' access token is good for reading
/// groups alone, so it never stands in for the job's. A job that got no tokens of its own (it used
/// the one it was handed) hands back the refresh token with no access token, and whoever takes
/// it keeps the access token it has.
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
    let got = match refresh.is_empty() || foreign(out.tokens.as_ref()) {
        true => Err(NetError::Config("no sign-in of the account's own to renew".into())),
        false => renew(&ask.oauth, &refresh),
    };
    let tokens = got.map_err(|e| if e.is_consent_needed() { OpenedWhy::GroupPermission } else { OpenedWhy::Unreachable })?.tokens;
    if foreign(Some(&tokens)) {
        log::warn!("calendar: the renewed sign-in for groups is another account's; nothing of them is read");
        return Err(OpenedWhy::Unreachable);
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
    // With the list: each group's calendar, named as the server names it, read-only.
    if ask.directory {
        let mut read = Vec::with_capacity(groups.len());
        for (address, id) in groups {
            match graph::open_group_calendar(&access, &address, &id) {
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
