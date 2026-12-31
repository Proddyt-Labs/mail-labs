// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which addresses a calendar server knows the owner by (RFC 6638 section 2.4.1): who is signed in
//! (`current-user-principal`, RFC 5397), then that principal's own addresses. Never those of whom a
//! calendar belongs to, which may be somebody else's that is shared.
//!
//! Asked at the end of a read, on the origins of the account's homes and with its sign-in, and aside:
//! a server that has no answer changes nothing of how the run went.

use mailcraft_dav::http::{HttpRequest, HttpResponse};
use mailcraft_dav::own;
use mailcraft_dav::request::{Endpoint, RequestError};
use mailcraft_model::DavOwn;

use super::Run;

impl Run<'_> {
    /// The addresses of who is signed in, `me` first; empty when it isn't among them, as they are
    /// somebody else's then. `None` when a server didn't answer: what was known stays.
    pub(super) fn ask_own_addresses(&mut self, homes: &[&String], me: &str) -> Option<Vec<String>> {
        let mut all: Vec<String> = Vec::new();
        let mut asked: Vec<usize> = Vec::new();
        for home in homes {
            let Some(site) = self.site_of(home).filter(|site| !asked.contains(site)) else { continue };
            asked.push(site);
            let answer = self.ask_aside(site, home, &|ep, url| ep.propfind_principal(url))?;
            if own::principal_unsaid(answer.body()) {
                return None;
            }
            let who = self.multistatus(site, &answer, home).ok()?;
            // (It says that nobody is signed in, or names somebody on another server.)
            let Some(principal) = who.entries.into_iter().find_map(|e| e.principal) else { continue };
            let answer = self.ask_aside(site, &principal, &|ep, url| ep.propfind_own_addresses(url))?;
            let said = own::addresses(answer.body(), &self.sites.get(site)?.origin, &principal)?;
            if said.iter().any(|a| a.eq_ignore_ascii_case(me.trim())) {
                all.extend(said);
            }
        }
        // (As the engine keeps them: no more is handed on than it takes.)
        Some(DavOwn::said(me, &all, 0).addresses)
    }

    /// One question that leaves no mark on the run, and its answer when it is one, from the address
    /// that was asked.
    fn ask_aside(&mut self, site: usize, url: &str, build: &dyn Fn(&Endpoint, &str) -> Result<HttpRequest, RequestError>) -> Option<HttpResponse> {
        // (An origin that ended something is asked nothing more.)
        if self.sites.get(site).is_none_or(|held| held.stopped.is_some()) {
            return None;
        }
        let (refused, wait, skipped) = (self.refused.len(), self.wait, self.skipped);
        // (Not [`Run::call`]: a failure here is no word on the calendars, and stops nothing.)
        let answer = self.call_site(site, url, build);
        self.refused.truncate(refused);
        (self.wait, self.skipped) = (wait, skipped);
        answer.ok().filter(|answer| answer.status() == 207 && !self.redirected)
    }
}

#[cfg(test)]
#[path = "dav_own_tests.rs"]
mod tests;
