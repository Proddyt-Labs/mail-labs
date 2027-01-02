// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a server's no to a password that it doesn't call wrong means for what follows (#2804): one
//! state for each of an account's servers, kept with the mailbox ([`SignInWait`]).
//!
//! - It begins where a server says such a no: a run's answer notes it by itself
//!   ([`crate::cmd::account::apply_sync_part`]), a download's through [`Session::note_download`]. A no
//!   to another server or another password than the account has now is about nothing.
//! - Whoever takes an account's password out to sign in with says for what ([`SignInFor`]), and
//!   [`Session::may_sign_in`] says whether it may: the hosts' one place for the password asks it.
//!   A round tries again when a wait is over; downloads in the background and the watch for new mail
//!   stay away while there is any trouble at all, so that one try is one. What waits in the Outbox goes
//!   while the outgoing server has no trouble, whatever the incoming one has.
//! - What the owner asks for goes at once, and so does a message they send
//!   ([`Session::message_sent`]); the count goes on.
//! - It ends when the server lets the password in, and when the owner types one
//!   ([`Session::password_typed`]). A changed server or user name, and a sign-in without a password,
//!   end it by themselves.
//! - A password that was just typed is shown by one job, the run, until a server says something of it:
//!   the others wait ([`Session::password_untried`]).
//! - A no to the watch alone says nothing of rounds, which may be let in ([`Session::note_watch_no`]).
//!
//! Nothing here depends on the protocol: any account with an incoming or outgoing server and a
//! password can use it.

use std::collections::{HashMap, HashSet};

use mailcraft_model::sync::{GraphFetchResult, SignInNo, SyncRequest, SyncResult};
use mailcraft_model::{Account, AccountKind, Id, SignInWait};

use crate::{CmdError, Session};

/// What somebody wants to sign in for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignInFor {
    /// The owner asked for it.
    Owner,
    /// A run nobody asked for, in full.
    Round,
    /// A run nobody asked for that only sends what waits in the Outbox.
    Send,
    /// Downloads in the background.
    Background,
    /// The watch for new mail.
    Watch,
    /// The message the owner moves to in the list.
    Opened,
    /// Calendars and contacts whose server takes the mail password.
    Calendars,
}

/// A server that turned the watch for new mail away.
#[derive(Clone, Copy, Debug)]
struct WatchNo {
    tries: u32,
    since: i64,
    until: i64,
    /// A run was let in since, or the server said it isn't the password: the watch may try again
    /// once its own wait is over.
    may: bool,
}

/// The servers and the passwords (by how many were typed) a job signs in with: the incoming one's and
/// the outgoing one's.
pub type SignedInAs = [(String, u32); 2];

/// What the driver remembers of sign-ins, in memory only.
#[derive(Debug, Default)]
pub struct SignInDriver {
    watch: HashMap<Id, WatchNo>,
    /// How many times a password was typed for an account's incoming server, or its outgoing one.
    typed: HashMap<(Id, bool), u32>,
    /// The accounts whose password is another since, of which the incoming server has said nothing
    /// yet, and whether a run that went with it is over without a word (no connection, say).
    untried: HashMap<Id, bool>,
    /// What each of an account's jobs under way signs in with ([`Session::sign_in_with`]).
    with: HashMap<(Id, SignInFor), SignedInAs>,
}

impl SignInDriver {
    pub fn forget_accounts(&mut self, gone: &HashSet<Id>) {
        self.watch.retain(|a, _| !gone.contains(a));
        self.typed.retain(|(a, _), _| !gone.contains(a));
        self.with.retain(|(a, _), _| !gone.contains(a));
        self.untried.retain(|a, _| !gone.contains(a));
    }
}

impl Session {
    /// Whether `account`'s password may be shown to its server now, for `by`.
    pub fn may_sign_in(&self, account: Id, by: SignInFor) -> bool {
        match by {
            SignInFor::Owner => true,
            SignInFor::Round => !self.sign_in_waits(account, false),
            SignInFor::Send => !self.sign_in_waits(account, true),
            SignInFor::Background => self.password_untried(account).is_none() && self.sign_in_trouble(account, false).is_none(),
            SignInFor::Opened => self.password_untried(account).is_none() && !self.sign_in_waits(account, false),
            // (Another server's: only a password that may be wrong keeps them from it.)
            SignInFor::Calendars => self.password_untried(account) != Some(false) && self.sign_in_trouble(account, false).is_none_or(|w| !w.ask),
            SignInFor::Watch => {
                let now = self.now();
                let held = self.driver.sign_ins.watch.get(&account).is_some_and(|w| !w.may || (w.since <= now && now < w.until));
                !held && self.may_sign_in(account, SignInFor::Background)
            }
        }
    }

    /// Whether the password of `account` is one its incoming server has said nothing of yet, and then
    /// whether a run with it is over.
    fn password_untried(&self, account: Id) -> Option<bool> {
        self.mailbox.account(account).filter(|a| a.signs_in_with_password())?;
        self.driver.sign_ins.untried.get(&account).copied()
    }

    /// What a run of `account` nobody asked for may do now: all of it, or only send while the
    /// incoming server's no holds and something waits to go. `None`: it doesn't start.
    pub fn quiet_run(&self, account: Id) -> Option<SignInFor> {
        if self.may_sign_in(account, SignInFor::Round) {
            return Some(SignInFor::Round);
        }
        (super::round::outbox_goes(self, account) > 0 && self.may_sign_in(account, SignInFor::Send)).then_some(SignInFor::Send)
    }

    /// A round of `accounts` begins at `now` (milliseconds), nobody having asked for it: those that may
    /// have a run now, in this order.
    pub fn begin_auto_round(&mut self, accounts: Vec<Id>, now: f64) -> Vec<Id> {
        let round: Vec<Id> = accounts.into_iter().filter(|a| self.quiet_run(*a).is_some()).collect();
        self.driver.round.begin_auto_round(&round, now);
        round
    }

    /// The request of a run of `account` that begins now, for `by`: what the owner asked for goes
    /// however long a wait still was, and one that may show the password to one of the servers alone
    /// leaves the other alone.
    pub fn run_request(&mut self, account: Id, by: SignInFor) -> Result<SyncRequest, CmdError> {
        if by == SignInFor::Owner {
            self.allow_sign_in(account);
        }
        let mut request = crate::cmd::account::sync_request(self, account)?;
        if !self.may_sign_in(account, SignInFor::Send) {
            request.outbox.clear();
        }
        request.send_only = by == SignInFor::Send;
        self.sign_in_begins(account, SignInFor::Round);
        Ok(request)
    }

    /// A job of `account` begins for `by` with the servers and passwords the account has now.
    pub fn sign_in_begins(&mut self, account: Id, by: SignInFor) {
        self.signed_in_as(account, by, self.signs_in_as(account));
    }

    /// What a job of `account` that begins now signs in with: for a host that has several for one
    /// purpose under way, and notes each one's own as its answer comes ([`Session::signed_in_as`]).
    pub fn signs_in_as(&self, account: Id) -> SignedInAs {
        [self.sign_in_with(account, false), self.sign_in_with(account, true)]
    }

    /// The job of `account` for `by` whose answer is heard next signed in `with` this.
    pub fn signed_in_as(&mut self, account: Id, by: SignInFor, with: SignedInAs) {
        self.driver.sign_ins.with.insert((account, by), with);
    }

    /// The server and the password (by how many were typed) a sign-in would go with now.
    fn sign_in_with(&self, account: Id, outgoing: bool) -> (String, u32) {
        let server = self.mailbox.account(account).map(|a| a.sign_in_server(outgoing)).unwrap_or_default();
        (server, self.driver.sign_ins.typed.get(&(account, outgoing)).copied().unwrap_or(0))
    }

    /// Whether what a job for `by` heard is about what the account has now: the same server and user,
    /// and no password typed since the job began, not even the same one again.
    pub fn still_so(&self, account: Id, by: SignInFor, outgoing: bool) -> bool {
        let with = self.driver.sign_ins.with.get(&(account, by));
        with.is_none_or(|with| with[usize::from(outgoing)] == self.sign_in_with(account, outgoing))
    }

    /// Whether the job of `account` for `by` went to the server, and with the name, the account has now.
    pub fn same_sign_in_server(&self, account: Id, by: SignInFor, outgoing: bool) -> bool {
        let with = self.driver.sign_ins.with.get(&(account, by));
        with.is_none_or(|with| with[usize::from(outgoing)].0 == self.sign_in_with(account, outgoing).0)
    }

    /// `account`'s incoming server, or its `outgoing` one, let the password in nowhere, saying `no`.
    pub fn note_sign_in_no(&mut self, account: Id, outgoing: bool, no: &SignInNo) {
        let now = self.now();
        if !outgoing {
            self.driver.sign_ins.untried.remove(&account);
        }
        if let Ok(a) = self.mailbox.account_mut(account)
            && a.signs_in_with_password()
        {
            a.note_sign_in_no(outgoing, no, now);
            self.mailbox_changed();
        }
    }

    /// The incoming server turned the watch for new mail away. Rounds go on, which may be let in: the
    /// watch waits, longer each time. When the password may be the reason (`password`) it also waits
    /// for a run that was let in, so that a wrong one isn't shown again and again.
    pub fn note_watch_no(&mut self, account: Id, password: bool) {
        let now = self.now();
        let before = self.driver.sign_ins.watch.get(&account).filter(|w| now.saturating_sub(w.until) < mailcraft_model::MOST_WAIT);
        let tries = before.map_or(0, |w| w.tries);
        let until = now.saturating_add(mailcraft_model::sign_in_wait_after(tries, mailcraft_model::MOST_WAIT));
        self.driver.sign_ins.watch.insert(account, WatchNo { tries: tries.saturating_add(1), since: now, until, may: !password });
    }

    /// That server let the password in, or refused it for good (it is asked for anyway): nothing waits
    /// for it any more.
    pub fn end_sign_in_wait(&mut self, account: Id, outgoing: bool) {
        if !outgoing {
            self.driver.sign_ins.untried.remove(&account);
            if let Some(w) = self.driver.sign_ins.watch.get_mut(&account) {
                w.may = true;
            }
        }
        if self.mailbox.account_mut(account).is_ok_and(|a| a.end_sign_in_wait(outgoing)) {
            self.mailbox_changed();
        }
    }

    /// The owner typed the password of `account`'s incoming server, or of its `outgoing` one: the
    /// outgoing server's wait ends with the incoming one's when it is shown the same password. The
    /// waits as they were, for [`Session::password_restored`].
    pub fn password_typed(&mut self, account: Id, outgoing: bool) -> Vec<SignInWait> {
        let Some(a) = self.mailbox.account(account) else { return Vec::new() };
        let (shared, imap) = (!a.outgoing_own_sign_in, a.kind == AccountKind::Imap && a.incoming.is_some());
        let shown = |w: &SignInWait| w.outgoing == outgoing || (!outgoing && shared);
        let waits = a.sign_in_waits.iter().filter(|w| shown(w)).cloned().collect();
        for outgoing in [Some(outgoing), (!outgoing && shared).then_some(true)].into_iter().flatten() {
            let typed = self.driver.sign_ins.typed.entry((account, outgoing)).or_default();
            *typed = typed.saturating_add(1);
            self.end_sign_in_wait(account, outgoing);
        }
        if !outgoing {
            self.driver.sign_ins.watch.remove(&account);
            if imap {
                self.driver.sign_ins.untried.insert(account, false);
            }
        }
        waits
    }

    /// The password typed since was wrong, and the one before it, which no server called wrong, is
    /// the account's again (its `outgoing` server's own): so are its `waits`. What jobs under way
    /// still hear is about the wrong one.
    pub fn password_restored(&mut self, account: Id, outgoing: bool, waits: Vec<SignInWait>) {
        self.password_typed(account, outgoing);
        if let Ok(a) = self.mailbox.account_mut(account) {
            a.sign_in_waits.extend(waits);
            self.mailbox_changed();
        }
    }

    /// The owner asked for `account`'s Send/Receive: its servers are asked now, however long the
    /// wait still was. The next one is as long as it would have been.
    fn allow_sign_in(&mut self, account: Id) {
        let now = self.now();
        if self.mailbox.account_mut(account).is_ok_and(|a| let_try(a, now, false)) {
            self.mailbox_changed();
        }
    }

    /// The owner sent a message, which is in `account`'s Outbox now: its outgoing server is asked at
    /// once, likewise. (Within a command, which notes the change of the mailbox.)
    pub(crate) fn message_sent(&mut self, account: Id) {
        let now = self.now();
        if let Ok(a) = self.mailbox.account_mut(account) {
            let_try(a, now, true);
        }
    }

    /// Whether nothing that starts by itself may show `account`'s password to its incoming server,
    /// or its `outgoing` one, now. (Sending is the owner's request: a message sent since the outgoing
    /// server's no goes at once.)
    pub fn sign_in_waits(&self, account: Id, outgoing: bool) -> bool {
        let now = self.now();
        let Some(a) = self.mailbox.account(account).filter(|a| a.sign_in_waits_at(outgoing, now)) else { return false };
        let since = a.sign_in_trouble(outgoing).map_or(now, |w| w.since);
        !(outgoing && super::round::outbox(self, account).any(|m| since < m.date && m.date <= now))
    }

    /// What that server last said, while it hasn't let the password in since.
    pub fn sign_in_trouble(&self, account: Id, outgoing: bool) -> Option<&SignInWait> {
        self.mailbox.account(account)?.sign_in_trouble(outgoing)
    }

    /// Why `account`'s mail waits in its Outbox, when its outgoing server's no is the reason.
    pub fn outbox_held_by_sign_in(&self, account: Id) -> Option<&SignInWait> {
        self.sign_in_trouble(account, true).filter(|_| super::round::outbox_goes(self, account) > 0)
    }

    /// What `account`'s servers said that keeps its mail from coming or going, a line each.
    pub fn sign_in_troubles(&self, account: Id) -> Vec<String> {
        let both = [self.sign_in_trouble(account, false), self.outbox_held_by_sign_in(account)];
        both.into_iter().flatten().map(|w| w.said.clone()).filter(|said| !said.is_empty()).collect()
    }

    /// The no the owner is asked about, since the password may be the reason, and whether it is the
    /// outgoing server's.
    pub fn password_question(&self, account: Id) -> Option<(bool, &SignInWait)> {
        let of = |outgoing: bool, trouble: Option<_>| trouble.filter(|w: &&SignInWait| w.ask).map(|w| (outgoing, w));
        of(false, self.sign_in_trouble(account, false)).or_else(|| of(true, self.outbox_held_by_sign_in(account)))
    }

    /// What the answer of a download for `by` says of its sign-in, when that is about the server and
    /// the password the account has now.
    pub fn note_download(&mut self, account: Id, by: SignInFor, result: &GraphFetchResult) {
        if !self.still_so(account, by, false) {
            return;
        }
        if let Some(no) = &result.sign_in_unclear {
            self.note_sign_in_no(account, false, no);
        } else if !result.fetched.is_empty() {
            self.end_sign_in_wait(account, false);
        }
    }

    /// What a run's answer says of its sign-ins.
    pub(crate) fn note_run_sign_ins(&mut self, account: Id, result: &SyncResult) {
        // (The words as the window says them: the run told them in both.)
        let words = |no: &SignInNo| {
            let text = result.problems().into_iter().find(|text| text.to_string() == no.said);
            SignInNo { said: text.map_or_else(|| no.said.clone(), |text| text.in_lang(self.interface_language)), ask: no.ask }
        };
        let (incoming, outgoing) = (result.sign_in_unclear.as_ref().map(words), result.smtp_sign_in_unclear.as_ref().map(words));
        let refused = |verdict: Option<bool>| verdict == Some(true);
        for (outgoing, ended, no) in [
            (false, result.signed_in || refused(result.auth_refused), incoming),
            (true, refused(result.smtp_signed_in) || refused(result.smtp_auth_refused), outgoing),
        ] {
            if !self.still_so(account, SignInFor::Round, outgoing) {
                continue;
            }
            if ended {
                self.end_sign_in_wait(account, outgoing);
            }
            if let Some(no) = no {
                self.note_sign_in_no(account, outgoing, &no);
            }
        }
        if !result.partial
            && self.still_so(account, SignInFor::Round, false)
            && let Some(over) = self.driver.sign_ins.untried.get_mut(&account)
        {
            *over = true;
        }
        // The incoming server took the very password the outgoing one said no to: it isn't wrong.
        // (Not a password typed since, nor another server's no.)
        let mut answered = false;
        if result.signed_in
            && [false, true].into_iter().all(|outgoing| self.still_so(account, SignInFor::Round, outgoing))
            && let Ok(a) = self.mailbox.account_mut(account)
            && !a.outgoing_own_sign_in
        {
            for w in a.sign_in_waits.iter_mut().filter(|w| w.outgoing && w.ask) {
                (w.ask, answered) = (false, true);
            }
        }
        if answered {
            self.mailbox_changed();
        }
    }
}

/// What still waits at `now` may be tried, once: of both of `a`'s servers, or the outgoing one alone.
/// Whether anything did.
fn let_try(a: &mut Account, now: i64, outgoing_alone: bool) -> bool {
    let mut held = false;
    for w in a.sign_in_waits.iter_mut().filter(|w| now < w.until && (w.outgoing || !outgoing_alone)) {
        (w.until, held) = (w.since, true);
    }
    held
}

/// An undo step (`now` is the mailbox it is taken in) brings back no wait that is over, and ends none.
pub(crate) fn keep_waits(accounts: &mut [Account], now: &[Account]) {
    for a in accounts {
        if let Some(as_now) = now.iter().find(|n| n.id == a.id) {
            a.sign_in_waits.clone_from(&as_now.sign_in_waits);
        }
    }
}
