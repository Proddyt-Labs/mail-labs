// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Removing an account that signs in with Microsoft (#2633). Microsoft gives a program like
//! MailCraft no way to end its own sign-in there (no revocation address for one program's
//! grant), so once the window has forgotten the tokens it says that Microsoft keeps the sign-in
//! until it runs out, on a line above the status bar with a button for Microsoft's own page.
//!
//! What Microsoft does have is ending every sign-in of an account at once, in every program and
//! browser. For a work or school account the line offers that too (`ui.endMicrosoftSessions`, G1): it
//! asks first, says that everything else is signed out as well, and takes one more permission, asked
//! for on Microsoft's page then and never before; an organisation may keep it to its administrators,
//! and the page stays offered. Microsoft has it for no personal account.
//!
//! Nothing is opened, and no dialog either, unless the owner presses that button: a removal by
//! a script or an agent only puts the line up. A grant another account in the mailbox still
//! signs in with (the same user, a grant of the same application and kind of account) is left
//! alone: ending it there would sign that one out too. A line goes once a sign-in for that user,
//! of that kind, through that application has come back and been taken in (a kind nobody named
//! matches none); tokens merely held, or a renewal that came to
//! nothing, leave it (shown too long is harmless; gone too soon is not). More
//! than one removal waiting are offered one at a time, in the order they came, each grant once
//! (a later removal of the same grant brings its line up to date). Only the owner's own press
//! counts: a click the control channel sends does nothing.

use std::sync::mpsc::{Receiver, TryRecvError};

use egui::Ui;
use mailcraft_model::{Account, Directory, Id, OAuth, OAuthProvider};
use serde_json::{Value, json};

use crate::MailApp;

/// Where a personal Microsoft account's owner removes a program's access.
pub(crate) const PERSONAL_PAGE: &str = "https://account.live.com/consent/Manage";
/// Where a work or school account's owner removes a program they consented to (My Apps), where
/// their organisation lets them.
pub(crate) const WORK_PAGE: &str = "https://myapplications.microsoft.com/";

/// A removed account whose Microsoft sign-in may still be there, and the page that ends it.
pub(crate) struct MicrosoftRemoved {
    pub(crate) page: &'static str,
    grant: Grant,
    /// The sign-in settings, when Microsoft may end every sign-in of this account (not a personal
    /// one): ids, not secrets.
    ends: Option<OAuth>,
}

/// Every sign-in of one removed account on its way to being ended.
pub(crate) struct Ending {
    grant: Grant,
    done: Receiver<Result<(), String>>,
}

/// Whose grant a Microsoft sign-in is: the user it signed in as (the address and sign-in name
/// the account had then), the application it went through and the kind of account that signed
/// in (one address can be a personal and a work account, two identities). Names, ids and a
/// kind, never a secret; in memory only.
#[derive(Clone)]
pub(crate) struct Grant {
    email: String,
    login: String,
    client: String,
    kind: Directory,
}

impl Grant {
    /// The same grant, as far as can be told: the same user, application and kind; a kind
    /// nobody named is never the same as another (a line kept too long is harmless; one gone
    /// too soon is not).
    fn is(&self, other: &Grant) -> bool {
        same_user(self, other) && self.client == other.client && self.kind == other.kind && self.kind != Directory::Unknown
    }

    fn of(a: &Account, client: String, kind: Directory) -> Grant {
        Grant { email: a.email.clone(), login: a.login().to_string(), client, kind }
    }
}

impl MailApp {
    /// Before `gone`'s tokens are forgotten: when it held a Microsoft sign-in of its own that no
    /// account in the mailbox signs in with, the line is put up, with the page for its kind.
    pub(crate) fn note_microsoft_removed(&mut self, gone: &Account) {
        let Some(oauth) = gone.oauth.as_ref().filter(|o| o.provider == OAuthProvider::Microsoft) else { return };
        let grant = self.grant_of(gone);
        if gone.shared_of.is_some() || gone.archive_of.is_some() || self.signs_in_as_microsoft(gone, &grant) {
            return;
        }
        let personal = match grant.kind {
            Directory::Personal => true,
            Directory::Organisation => false,
            Directory::Unknown => oauth.is_personal(&gone.email),
        };
        let page = if personal { PERSONAL_PAGE } else { WORK_PAGE };
        // (Through the application the grant is of, as its page would show it.)
        let ends = (!personal).then(|| OAuth { client_id: grant.client.clone(), ..self.effective_oauth(oauth.clone()) });
        // The same grant owed already: its line says what this removal knows, in its place.
        match self.microsoft_removed.iter_mut().find(|r| r.grant.is(&grant)) {
            Some(owed) => *owed = MicrosoftRemoved { page, grant, ends },
            // lean: grows by one a removal; bounded by the accounts the owner removes before reading.
            None => self.microsoft_removed.push(MicrosoftRemoved { page, grant, ends }),
        }
    }

    /// A sign-in for `account` came back and was taken in, through the application `client`,
    /// to the directory `tenant` it named: that is the grant it holds now, and the lines owed
    /// for that user and grant go (it has signed in with it again). Called for that event alone:
    /// tokens read back, renewed in vain or merely set up for say nothing of whose grant they are.
    pub(crate) fn microsoft_signed_in_with(&mut self, account: Id, client: String, tenant: &str) {
        let Some(a) =
            self.session.mailbox.account(account).filter(|a| a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft)).cloned()
        else {
            return;
        };
        let kind = match Directory::of_tenant(tenant) {
            Directory::Unknown => kind_of(&a),
            named => named,
        };
        let grant = Grant::of(&a, client, kind);
        self.microsoft_removed.retain(|r| !r.grant.is(&grant));
        // lean: one entry an account; dropped with the account.
        self.signed_in_grant.insert(account, grant);
    }

    /// `ui.endMicrosoftSessions`: end every sign-in of the account whose line is up, at Microsoft. The
    /// owner's own click only, after the question ([`question`]).
    pub(crate) fn end_microsoft_sessions(&mut self) -> Result<Value, String> {
        if self.driven || self.control_recent() {
            return Err(tl!("Only the owner can sign out of Microsoft everywhere, in the window").to_string());
        }
        if self.ending_sessions.is_some() {
            return Err(tl!("Microsoft is being asked already: finish on its page in the browser").to_string());
        }
        let owed = self.microsoft_removed.first().and_then(|r| r.ends.clone().map(|oauth| (oauth, r.grant.clone())));
        let (Some((oauth, grant)), Some(host)) = (owed, self.services.end_microsoft_sessions.as_ref()) else {
            return Err(tl!("There is no removed Microsoft account to sign out").to_string());
        };
        let done = host(oauth, vec![grant.email.clone(), grant.login.clone()]);
        self.ending_sessions = Some(Ending { grant, done });
        self.status(tl!("Sign in on Microsoft's page in the browser to sign out everywhere"));
        Ok(json!({"pending": "signIn"}))
    }

    /// Each frame: how ending the sign-ins went. The line goes once they are ended, and stays, with
    /// Microsoft's own page, when they aren't.
    pub(crate) fn poll_ending_sessions(&mut self) {
        let Some(ending) = &self.ending_sessions else { return };
        let went = match ending.done.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tl!("it stopped before it was done").to_string()),
            Ok(went) => went,
        };
        let Some(ending) = self.ending_sessions.take() else { return };
        let address = mailcraft_names::shown(&ending.grant.email, 254);
        match went {
            Ok(()) => {
                self.microsoft_removed.retain(|r| !same_user(&r.grant, &ending.grant));
                self.status(crate::i18n::fmt(
                    tl!("Microsoft is signing {address} out everywhere. It can take a few minutes."),
                    &[("address", &address)],
                ));
            }
            Err(why) => {
                let said = crate::i18n::fmt(tl!("{address} wasn't signed out everywhere"), &[("address", &address)]);
                self.status(crate::i18n::with_reason(&said, tl!(&why)));
            }
        }
    }

    /// The grant `a` holds: the one its last sign-in in this window brought, or else (none seen)
    /// the application it signs in through now, and the kind its tokens or settings name.
    fn grant_of(&self, a: &Account) -> Grant {
        if let Some(grant) = self.signed_in_grant.get(&a.id) {
            return grant.clone();
        }
        let client = a.oauth.as_ref().map(|o| self.effective_oauth(o.clone()).client_id).unwrap_or_default();
        let named = self.tokens.get(&a.id).or_else(|| self.graph_tokens.get(&a.id)).map_or(Directory::Unknown, |t| Directory::of_tenant(&t.tenant));
        let kind = match named {
            Directory::Unknown => kind_of(a),
            named => named,
        };
        Grant::of(a, client, kind)
    }

    /// Whether an account in the mailbox signs in to Microsoft as `a`'s user does, with the same
    /// grant (another application's, or another kind of account's, is not ended with it).
    fn signs_in_as_microsoft(&self, a: &Account, grant: &Grant) -> bool {
        self.session
            .mailbox
            .accounts
            .iter()
            .any(|b| b.id != a.id && b.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft) && self.grant_of(b).is(grant))
    }
}

/// The kind of Microsoft account `a`'s settings name, or its address when that is one only a
/// personal account can have; otherwise unknown.
fn kind_of(a: &Account) -> Directory {
    let Some(oauth) = a.oauth.as_ref() else { return Directory::Unknown };
    match (oauth.directory, Directory::of_tenant(&oauth.tenant)) {
        (Directory::Unknown, Directory::Unknown) if oauth.is_personal(&a.email) => Directory::Personal,
        (Directory::Unknown, named) => named,
        (said, _) => said,
    }
}

/// Whether `a` and `b` sign in as the same user: the same address, or the same sign-in name when
/// that is an address (a bare name such as `admin` is anybody's in another directory), whatever
/// the case.
fn same_user(a: &Grant, b: &Grant) -> bool {
    let address = |x: &str, y: &str| x.contains('@') && x.eq_ignore_ascii_case(y);
    address(a.email.trim(), b.email.trim()) || address(a.login.trim(), b.login.trim())
}

/// What is asked before every sign-in is ended; nothing when there is none to end.
pub(crate) fn question(app: &MailApp) -> Option<crate::dialogs::Question> {
    let owed = app.microsoft_removed.first().filter(|r| r.ends.is_some() && app.services.end_microsoft_sessions.is_some())?;
    let address = mailcraft_names::shown(&owed.grant.email, 254);
    let text = format!(
        "{}\n\n{}",
        crate::i18n::fmt(
            tl!(
                "This signs {address} out of Microsoft everywhere: every program, phone and browser that uses this account, not only MailCraft, has to sign in again. Microsoft has no way to end MailCraft's sign-in alone."
            ),
            &[("address", &address)],
        ),
        tl!(
            "Microsoft's page opens to ask for that permission. Microsoft lets only an administrator of your organisation allow it, once for everybody in it."
        ),
    );
    Some(crate::dialogs::Question::new(tl!("Sign Out Everywhere"), text, tl!("Sign out everywhere"), Value::Null))
}

/// The line for the first removal owed.
pub(crate) fn bar(app: &mut MailApp, ui: &mut Ui) {
    let Some(removed) = app.microsoft_removed.first() else { return };
    let page = removed.page;
    let everywhere = removed.ends.is_some() && app.services.end_microsoft_sessions.is_some() && app.ending_sessions.is_none();
    // The address as names are shown: format characters taken out, and capped.
    let address = mailcraft_names::shown(&removed.grant.email, 254);
    let said = crate::i18n::fmt(
        tl!(
            "MailCraft has forgotten the sign-in of {address} on this computer. Microsoft keeps it until it expires; to end it now, remove MailCraft's access on Microsoft's page."
        ),
        &[("address", &address)],
    );
    let ctx = ui.ctx().clone();
    let mut buttons = vec![("microsoftRemovedOpen", tl!("Open Microsoft's page"), true)];
    if everywhere {
        buttons.push(("microsoftRemovedEverywhere", tl!("Sign out everywhere…"), false));
    }
    buttons.push(("microsoftRemovedOk", tl!("OK"), false));
    crate::updates::bar(app, ui, "microsoft_removed", &said, &buttons, |app, key| {
        // The owner's press only: a click the control channel sent (a script, an agent) neither
        // opens the page nor puts the line away.
        if app.driven || app.control_recent() {
            return;
        }
        // (It asks first; the line stays until it is done.)
        if key == "microsoftRemovedEverywhere" {
            let _ = app.run("ui.endMicrosoftSessions", json!({}));
            return;
        }
        if key == "microsoftRemovedOpen" {
            // Through the frame's links, which the host checks and opens (`browser.rs`).
            ctx.open_url(egui::OpenUrl::new_tab(page));
        }
        // Only the line that was shown goes; the next one owed comes up.
        if !app.microsoft_removed.is_empty() {
            app.microsoft_removed.remove(0);
        }
    });
}

#[cfg(test)]
#[path = "microsoft_removed_tests.rs"]
mod tests;
