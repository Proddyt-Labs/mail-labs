// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Removing a Google account revokes its refresh token at Google (#2196, RFC 7009), and the
//! access token it holds in memory too (#2633): each is sent on its own, so one that fails
//! doesn't keep the other from going.
//!
//! Invariants:
//! 1. The tokens are taken (memory, a sign-in under way, the background read's cache, then the
//!    credential store) before anything is forgotten; the host gets each one by value, to use
//!    for the one call. What is in memory is taken before the window's own clean-up; the store
//!    is read only after that, just before its entries are deleted.
//! 2. Local removal never waits for, and is never undone by, the revocation: the host's call
//!    runs on a thread of its own and its answer is only read, a frame at a time.
//! 3. No answer, a failed answer, a host thread that died, or a remembered entry whose owner
//!    can't be told (one kept under the old name for an address, from before sign-ins were
//!    bound to servers) all read as "not revoked": the owner is told where to remove the access
//!    themselves, in a message box that stays until it is seen. It has no token, no server text.
//! 4. Accounts that hold no Google grant of their own (other providers, shared mailboxes, online
//!    archives, which use the owner's) are left alone, and so is a grant another account still
//!    in the mailbox signs in with (the same Google address and application): revoking it would
//!    sign that one out too. Nothing remembered is read for a mailbox whose servers nobody has
//!    confirmed (a file's account may name the owner's entry, AU3-03).
//! 5. Nothing here logs, stores or shows a token; the window keeps only the answer channels.

use std::sync::mpsc::{Receiver, TryRecvError};

use mailcraft_model::sync::Tokens;
use mailcraft_model::{Account, OAuthProvider};

use super::MailApp;

impl MailApp {
    /// Whether a grant of `a`, an account no longer in the mailbox, may be revoked at Google: a
    /// Google sign-in of its own, that no account in the mailbox signs in with (one that is
    /// there again, after an Undo, among them).
    pub(crate) fn google_revocable(&self, a: &Account) -> bool {
        let Some(oauth) = a.oauth.as_ref().filter(|o| o.provider == OAuthProvider::Google) else { return false };
        if a.shared_of.is_some() || a.archive_of.is_some() {
            return false;
        }
        let client = self.effective_oauth(oauth.clone()).client_id;
        let same_user = |b: &Account| b.email.trim().eq_ignore_ascii_case(a.email.trim()) || b.login().eq_ignore_ascii_case(a.login());
        !self.session.mailbox.accounts.iter().any(|b| {
            same_user(b)
                && b.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Google && self.effective_oauth(o.clone()).client_id == client)
        })
    }

    /// The Google refresh and access tokens `a` holds in memory: its tokens, an answer a sign-in under way
    /// has already given, and what the background read brought from the credential store (not
    /// for a mailbox whose servers are unconfirmed). Taken before the window forgets them. A
    /// sign-in under way that hasn't answered yet is listened to still, and what it brings is
    /// revoked as it comes ([`Self::poll_revoking`]).
    ///
    /// And whether what was taken is access tokens alone, with no refresh token: Google answers
    /// one that ran out as gone, whatever became of its grant, so that answer proves nothing.
    pub(crate) fn google_grants_held(&mut self, a: &Account) -> (Vec<String>, bool) {
        if !self.google_revocable(a) {
            return (Vec::new(), false);
        }
        let mut taken: Vec<Tokens> = self.tokens.get(&a.id).cloned().into_iter().collect();
        if let Some(pending) = self.signing_in.as_mut().filter(|p| p.account == a.id) {
            // (The window's receiver is swapped for a dead one: the sign-in is called off right
            // after, and what it still sends is read here, never adopted.)
            let (_, dead) = std::sync::mpsc::channel();
            let rx = std::mem::replace(&mut pending.rx, dead);
            self.revoking_sign_ins.push(CalledOff { rx, account: a.clone() });
        }
        taken.extend(self.answered_sign_ins());
        if !self.unconfirmed
            && let Some(refresh) = self.secret_cache.get(&Self::secret_key("refresh", a))
        {
            taken.push(Tokens { refresh: refresh.clone(), ..Tokens::default() });
        }
        (taken.iter().flat_map(both).collect(), access_alone(&taken))
    }

    /// The Google refresh token `a`'s entry in the credential store holds, when the background
    /// read didn't bring it already (read on this thread, as forgetting it is, just before it is
    /// deleted); and whether an entry under the old name for its address (from before sign-ins
    /// were bound to servers, or to the user) holds a sign-in not known to be this account's, which is never
    /// sent anywhere.
    ///
    /// A store that couldn't be read (locked, or not answering) may hold a grant that is then
    /// never sent: that counts as one not revoked, and the owner is told.
    pub(crate) fn google_grants_stored(&mut self, a: &Account, held: &[String]) -> (Vec<String>, bool) {
        if !self.google_revocable(a) || self.unconfirmed {
            return (Vec::new(), false);
        }
        let Some(store) = self.services.secrets.clone() else { return (Vec::new(), false) };
        // (Trouble from before is the owner's to hear of as ever, and isn't taken for this read's.)
        if let Some(earlier) = store.take_trouble() {
            self.note_secret_trouble(earlier);
        }
        // lean: read on the UI thread, as `forget_account_secrets` deletes there right after; a
        // locked store that prompts holds the frame until answered. Upgrade: do both on the
        // background secret read's thread.
        let bound = Self::secret_key("refresh", a);
        let stored = if self.secret_cache.contains_key(&bound) { None } else { store.get(&bound) };
        let legacy = Self::legacy_secret_key("refresh", &a.email);
        let nameless = mailcraft_host::secrets::nameless_secret_key("refresh", a);
        let mut unsure = [Some(legacy), nameless]
            .into_iter()
            .flatten()
            .filter_map(|name| store.get(&name))
            .any(|old| !old.is_empty() && !held.contains(&old) && stored.as_ref() != Some(&old));
        if let Some(trouble) = store.take_trouble() {
            self.note_secret_trouble(trouble);
            unsure = true;
        }
        (stored.into_iter().collect(), unsure)
    }

    /// A Google sign-in account setup started for an account (Switch to Google sign-in,
    /// Reconnect) answered after the account was removed: what it brought is revoked, as a
    /// called-off sign-in's is, unless an account in the mailbox signs in as the Google user it
    /// names (the account's `address` when it names none, #2427).
    pub(crate) fn revoke_called_off_sign_in(&mut self, oauth: Option<mailcraft_model::OAuth>, address: &str, tokens: &Tokens) {
        let Some(oauth) = oauth.filter(|o| o.provider == OAuthProvider::Google) else { return };
        let removed = Account { email: address.to_string(), username: address.to_string(), oauth: Some(oauth), ..Account::default() };
        let signer = signer(&removed, &tokens.email);
        // (An account still here that signs in as that user with the client of the moment may hold
        // a grant of the client the sign-in started with, chosen before: whose it is can't be
        // told, so it is kept.)
        let unknown = |b: &Account| {
            (b.email.trim().eq_ignore_ascii_case(signer.email.trim()) || b.login().eq_ignore_ascii_case(signer.login()))
                && b.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Google && o.client_id.is_empty())
        };
        if !self.session.mailbox.accounts.iter().any(unknown) && self.google_revocable(&signer) {
            self.revoke_google_grants(both(tokens).to_vec(), false);
        }
    }

    /// Hand each token to the host to revoke, once each (an empty one is no token). Without a host that can, or when a
    /// remembered sign-in was not sent (`unattributed`), the owner is told the sign-in may still
    /// be there at Google.
    pub(crate) fn revoke_google_grants(&mut self, mut grants: Vec<String>, unattributed: bool) {
        grants.retain(|g| !g.is_empty());
        grants.sort();
        grants.dedup();
        let mut unsent = unattributed;
        for grant in grants {
            match &self.services.revoke_google {
                Some(revoke) => {
                    let rx = revoke(grant);
                    self.revoking.push(rx);
                }
                None => unsent = true,
            }
        }
        if unsent {
            self.say_google_not_revoked();
        }
    }

    /// The refresh and access tokens the called-off sign-ins of removed accounts have brought so far, of
    /// grants no account in the mailbox signs in with now: neither one added since for the same
    /// Google user, nor one whose user was chosen on Google's page instead (the page lets the
    /// owner pick another); one that has ended, or has given its answer, is let go.
    fn answered_sign_ins(&mut self) -> Vec<Tokens> {
        let mut brought = Vec::new();
        let mut waiting = Vec::new();
        for called_off in std::mem::take(&mut self.revoking_sign_ins) {
            match called_off.rx.try_recv() {
                Ok(Ok(tokens)) if self.google_revocable(&signer(&called_off.account, &tokens.email)) => brought.push(tokens),
                Ok(_) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => waiting.push(called_off),
            }
        }
        self.revoking_sign_ins = waiting;
        brought
    }

    /// Read what the revocations have answered, and revoke what a called-off sign-in brought
    /// (every frame; public for a host's tests).
    pub fn poll_revoking(&mut self) {
        let late = self.answered_sign_ins();
        if !late.is_empty() {
            let alone = access_alone(&late);
            self.revoke_google_grants(late.iter().flat_map(both).collect(), alone);
        }
        let mut failed = false;
        self.revoking.retain(|rx| match rx.try_recv() {
            Ok(true) => false,
            Ok(false) | Err(TryRecvError::Disconnected) => {
                failed = true;
                false
            }
            Err(TryRecvError::Empty) => true,
        });
        if failed {
            self.say_google_not_revoked();
        }
    }

    /// The owner is told in the status bar at once, and in a message box that stays until it is
    /// seen ([`Self::google_not_revoked_box`]): a later status message can't hide it.
    fn say_google_not_revoked(&mut self) {
        self.status(google_not_revoked_text());
        self.google_not_revoked = true;
    }

    /// Once a frame is laid out: the message box that says a sign-in may still be there at
    /// Google, when one is owed and nothing else is asking the owner anything.
    pub(crate) fn google_not_revoked_box(&mut self) {
        if self.google_not_revoked && self.dialog.is_none() {
            self.google_not_revoked = false;
            self.set_dialog(Some(crate::dialogs::Dialog::Refused { text: google_not_revoked_text() }));
        }
    }
}

/// The tokens of a sign-in to revoke: the refresh token and the access token (Google takes either,
/// and one already over answers that it is gone, which is what was wanted).
fn both(tokens: &Tokens) -> [String; 2] {
    [tokens.refresh.to_string(), tokens.access.to_string()]
}

/// Whether `taken` holds an access token and no refresh token (see
/// [`MailApp::google_grants_held`]).
fn access_alone(taken: &[Tokens]) -> bool {
    taken.iter().any(|t| !t.access.is_empty()) && taken.iter().all(|t| t.refresh.is_empty())
}

/// Who a called-off sign-in of `removed` signed in as: the address Google named (none for a
/// renewal of the account's own grant, which is its own).
fn signer(removed: &Account, email: &str) -> Account {
    let email = email.trim();
    if email.is_empty() {
        return removed.clone();
    }
    Account { email: email.to_string(), username: email.to_string(), ..removed.clone() }
}

fn google_not_revoked_text() -> String {
    tl!("The account is removed, but its sign-in could not be revoked at Google. In your Google Account, remove MailCraft under Third-party connections.")
        .to_string()
}

/// The answer channel of one revocation: `true` once the grant is gone at Google.
pub(crate) type Revoking = Receiver<bool>;

/// A sign-in called off because its account was removed: its answer channel, and the account
/// as it was (whose grant it is).
pub(crate) struct CalledOff {
    rx: Receiver<Result<Tokens, String>>,
    account: Account,
}
