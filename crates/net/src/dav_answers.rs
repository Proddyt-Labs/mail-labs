// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's half of answering a meeting on a calendar server (#209): whether the server tells
//! the organizer by itself (RFC 6638), and the owner's answer put into its document.

use std::collections::HashMap;

use mailcraft_dav::answer::Entry;
use mailcraft_dav::href::same_resource;
use mailcraft_dav::http::HttpRequest;
use mailcraft_dav::request::{Endpoint, RequestError};
use mailcraft_dav::status::{self, Verdict};
use mailcraft_model::{DavAsk, DavDownload};

use super::{Fail, Run};

/// What a server that sends answers by itself says in its `DAV` header (RFC 6638 section 2).
const AUTO_SCHEDULE: &str = "calendar-auto-schedule";

impl Run<'_> {
    /// The owner's answers, each put once over its resource while that has the ETag it was read
    /// with, as a change is ([`Run::updates`]): never through a redirect, and never sent a second
    /// time here when the connection fails. The read that follows shows what the server made of it.
    pub(super) fn answers(&mut self, ask: &DavAsk, out: &mut DavDownload) {
        if ask.answers.is_empty() {
            return;
        }
        let only = DavAsk { updates: ask.answers.clone(), ..Default::default() };
        let mut got = DavDownload::default();
        self.updates(&only, &mut got);
        out.answered = got.updated;
    }

    /// Asks each listed calendar the owner may write to whether its server sends the owner's answers
    /// to meetings (`OPTIONS`): said of the calendar itself, not of its home, since one in it may not
    /// be for meetings. And whether they are the owner's there: a server sends an answer only for an
    /// address of the principal the calendar belongs to (RFC 6638 section 3.1). For any other, a
    /// colleague's shared calendar or an account whose mail has another address, it would keep the
    /// document and tell nobody. Last of a run, so that a server that stumbles over it has been
    /// read; what isn't answered is left as it was known ([`mailcraft_model::DavCalendar::schedules`]).
    pub(super) fn ask_scheduling(&mut self, me: &str, out: &mut DavDownload) {
        let (wait, skipped, refused) = (self.wait, self.skipped, self.refused.clone());
        // (Each principal is asked once.)
        let mut known: HashMap<String, Option<bool>> = HashMap::new();
        for calendar in out.listing.iter_mut().flat_map(|listing| listing.calendars.iter_mut()).filter(|c| !c.read_only) {
            let Some(site) = self.site_of(&calendar.href) else { continue };
            let Ok(response) = self.call(site, &calendar.href, &|ep, url| ep.options(url)) else { continue };
            if self.redirected || status::classify(&response, self.now) != Verdict::Done {
                continue;
            }
            calendar.schedules = if !status::dav_classes(&response).iter().any(|class| class == AUTO_SCHEDULE) {
                Some(false)
            } else {
                match self.asked_of(site, &calendar.href, &|ep, url| ep.propfind_owner(url)).map(|own| own.and_then(|own| own.owner)) {
                    None => None,
                    Some(None) => Some(false),
                    Some(Some(owner)) => match known.get(&owner) {
                        Some(said) => *said,
                        None => {
                            let said = self.asked_of(site, &owner, &|ep, url| ep.propfind_addresses(url));
                            let mine = |own: Option<Entry>| {
                                own.and_then(|own| own.addresses).is_some_and(|all| all.iter().any(|a| a.eq_ignore_ascii_case(me.trim())))
                            };
                            let said = said.map(mine);
                            known.insert(owner, said);
                            said
                        }
                    },
                }
            };
        }
        // (What it was asked to wait here holds up nothing else; and a sign-in that is turned away for
        // these questions says nothing of the password that the rest was read with.)
        (self.wait, self.skipped, self.refused) = (wait, skipped, refused);
    }

    /// What the server says of `url` itself. `None`: it wasn't answered. `Some(None)`: it was, and
    /// says nothing (refused, sent elsewhere, or no answer to go by).
    fn asked_of(&mut self, site: usize, url: &str, build: &dyn Fn(&Endpoint, &str) -> Result<HttpRequest, RequestError>) -> Option<Option<Entry>> {
        let response = match self.call(site, url, build) {
            Ok(response) if response.status() >= 500 => return None,
            Ok(response) if !self.redirected && response.status() < 400 => response,
            Err(Fail::Stop(_)) => return None,
            _ => return Some(None),
        };
        let ms = self.multistatus(site, &response, url).ok()?;
        // (What it says of another resource is no answer, also when it says nothing else. Not by `is_base`,
        // which takes a slash at the end of a query for no difference.)
        let own = ms.entries.into_iter().find(|e| same_resource(&e.href, url));
        // (The one property that is asked for, or the resource, which the server couldn't tell of just now.)
        if ms.truncated || own.as_ref().is_some_and(|own| own.failed || own.status >= 500) { None } else { Some(own) }
    }
}

#[cfg(test)]
#[path = "dav_answers_tests.rs"]
mod tests;
