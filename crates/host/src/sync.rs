// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Send/Receive for a host with no window: ask the engine what is due, run it, take the answer
//! in. Two calls, which a binding wraps:
//!
//! * [`SendReceive::what_to_run`] looks at the round ([`mailcraft_engine::sync_driver::RoundDriver`]),
//!   starts the next account's run on a thread of the host's and says what it did ([`Step`]);
//! * [`SendReceive::take_result`] takes in what the run brought, as far as it has come
//!   ([`Taken`]), and ends the run when its answer is in.
//!
//! [`SendReceive::run_due`] is the two together, in the order a front end calls them every
//! second or so. Accounts kept in step through Microsoft Graph are run here, and those kept in
//! step over IMAP and SMTP ([`crate::imap`]) with a password or an access token
//! ([`Step::Unsupported`] says so for the others, which a front end runs its own way).
//! Secrets come from the platform's credential store and from memory, are never logged and never
//! appear in an error's text. Nothing of a message is logged.
//!
//! What the window refuses, this refuses: nothing starts while Work Offline is on, nor while the
//! mailbox is unconfirmed (a file's accounts nobody has confirmed) or its data removed
//! ([`Context::unconfirmed`], [`Context::data_removed`]); then no secret is read or kept either.
//!
//! The credential-store contract for a binding: [`SecretStore::get`] must not block on a prompt
//! (hand in a store that answers from what it has), a refresh token is kept under
//! [`secret_key`]`("refresh", account)` and nowhere else, and every key this module writes is
//! reported once by [`SendReceive::take_written_keys`], for the binding to note in its own index
//! so that removing all data finds it. A first sign-in is the binding's (open
//! [`Platform::open_sign_in_page`], exchange the code) and is handed in with
//! [`SendReceive::adopt_tokens`]; a password the owner typed, once the servers took it, with
//! [`SendReceive::adopt_password`] (kept under [`mail_password_key`]`("password", account)`, the
//! outgoing server's own under `("smtp", account)`, and held in memory with that name: one for
//! another server or user than the account has now is let go of and asked for again). A password a
//! server refuses is forgotten at once, here and in the store, and is never tried again by itself.
//!
//! Mail whose rules waited (for time to read it) may have them run as a run's answers are taken
//! in: the messages a rule then marked for an alert are reported once by
//! [`SendReceive::take_alerted`], for the binding to tell the owner of, as the desktop's window
//! does with the same answers (#2145).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

use mailcraft_engine::Session;
use mailcraft_engine::sync_driver::{ClientIds, MailRefusal, MailStart, Next, SignInFor, Waiting, plan_graph_mail};
use mailcraft_model::secret::Secret;
use mailcraft_model::sync::{GraphMailResult, SyncPhase, SyncResult, Tokens};
use mailcraft_model::{Account, AccountKind, Id, OAuth};

use crate::graph::{GraphRequest, GraphResult};
use crate::imap::{Credential, ImapAnswer, ImapJob, Verdict, sign_in_refused};
use crate::secrets::{SecretError, SecretStore, mail_password_key, secret_key};
use crate::{Host, Platform};

/// What a call is told of its surroundings.
pub struct Context<'a> {
    /// The platform's credential store, when it has one.
    pub secrets: Option<&'a dyn SecretStore>,
    /// Whether sign-ins may be read from and kept in it (File › Options › remember).
    pub remember: bool,
    /// The application ids the build and the owner chose.
    pub ids: ClientIds<'a>,
    /// The clock, in milliseconds (any epoch the caller keeps to), for the round's timers.
    pub now_ms: f64,
    /// Unix seconds, for the tokens' expiry.
    pub now_s: i64,
    /// The owner's minutes between rounds (`syncMinutes`; 0 is never).
    pub minutes: f64,
    /// Writes the mailbox once the messages about to be sent are marked as sent (AU3-26): the
    /// run goes only when this says yes. `None`: nothing outlives the process, nothing to write.
    pub persist: Option<&'a dyn Fn(&Session, u64) -> Result<(), String>>,
    /// The mailbox came from a file whose accounts nobody has confirmed (C1): nothing reaches a
    /// server, no remembered secret is read, and a manual round is refused.
    pub unconfirmed: bool,
    /// The owner removed all MailCraft's data: no secret is kept again.
    pub data_removed: bool,
    /// Whether another job of the front end (the calendar's) is at work for an account: its run
    /// waits in line until that has ended. `None`: no other job.
    pub job_busy: Option<&'a dyn Fn(Id) -> bool>,
}

impl Context<'_> {
    /// Whether nothing may reach a server or a secret store: the mailbox is unconfirmed or its
    /// data removed.
    fn held(&self) -> bool {
        self.unconfirmed || self.data_removed
    }
}

/// What the host remembers between calls, in memory only: the sign-ins of this session. Never
/// saved, never in `Debug` output.
pub struct SendReceive {
    /// A Graph access token of the session, with the account's newest refresh token.
    tokens: HashMap<Id, Tokens>,
    /// The accounts whose kept access token is known to cover Graph mail: only such a token is
    /// handed to a mail job as it is ([`Self::mail_access`]); any other is renewed first.
    mail_covered: HashSet<Id>,
    /// The passwords of this session's IMAP accounts, and their outgoing servers' own, each with the
    /// name it is kept under: it is for that server and user alone.
    passwords: HashMap<Id, (String, Secret)>,
    outgoing_passwords: HashMap<Id, (String, Secret)>,
    /// Accounts whose password a server refused (`true`: the outgoing server its own): what the
    /// credential store may still hold for them (it wouldn't let go of it) isn't read again in this
    /// session.
    refused: HashSet<(Id, bool)>,
    /// Set to stop the run under way at its next safe place.
    cancel: Arc<AtomicBool>,
    running: Option<Running>,
    /// The opening of the mailbox the state belongs to: another mailbox, another state.
    opening: Option<u64>,
    runner: Runner,
    imap_runner: ImapRunner,
    /// Names of the credential-store entries written, not yet reported.
    written: Vec<String>,
    /// Messages a rule that waited for them marked for an alert as answers were taken in (the
    /// answers' `alerts`), not yet reported ([`Self::take_alerted`]); at most
    /// [`mailcraft_engine::arrivals::MOST`].
    alerted: Vec<Id>,
    /// Only accounts run here are started (a front end that can't run the others): Microsoft's,
    /// not shared, and those over IMAP. Off by default: every account with a server is a candidate.
    own_kinds_only: bool,
    /// Accounts the owner said "not now" to (a new account's first download, with no room for
    /// it yet on a phone): nothing starts for them by itself until [`hold`](Self::hold) lets go.
    held: HashSet<Id>,
}

impl Default for SendReceive {
    fn default() -> Self {
        SendReceive {
            tokens: HashMap::new(),
            mail_covered: HashSet::new(),
            passwords: HashMap::new(),
            outgoing_passwords: HashMap::new(),
            refused: HashSet::new(),
            cancel: Arc::default(),
            running: None,
            opening: None,
            runner: real_runner(),
            imap_runner: real_imap_runner(),
            written: Vec::new(),
            alerted: Vec::new(),
            own_kinds_only: false,
            held: HashSet::new(),
        }
    }
}

impl std::fmt::Debug for SendReceive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendReceive").field("running", &self.running.as_ref().map(|r| r.account)).finish_non_exhaustive()
    }
}

/// A run under way.
struct Running {
    account: Id,
    quiet: bool,
    opening: u64,
    leg: Leg,
    /// What waited to go once its first piece was in: more than that was made here since (the
    /// run look calls the run off).
    baseline: Option<usize>,
    /// The run was called off so that what the owner did could go first.
    called_off: bool,
    /// The owner stopped the round: nothing calls the run off or puts it back after that.
    stopped: bool,
    /// Lines for the owner's log from the pieces taken so far.
    errors: Vec<String>,
    /// What waited to go when the run was planned: what waits at its end and isn't here was done
    /// while it ran.
    had: HashSet<String>,
    /// The run reads every folder (its plan's full sweep).
    full: bool,
    /// It only sends, or tells the server what changed here: it brings no mail.
    only_sends: bool,
}

/// Where a run's answer comes from.
enum Leg {
    Graph { pieces: Receiver<GraphMailResult>, answer: Receiver<GraphResult> },
    Imap(Box<ImapLeg>),
}

/// An IMAP run under way, and what it said so far.
struct ImapLeg {
    pieces: Receiver<SyncResult>,
    answer: Receiver<ImapAnswer>,
    /// The account as the run was started for it: one the owner changed since signs in otherwise,
    /// and what the run says of the password isn't about that.
    started: Account,
    /// The passwords the run went with (none for a token).
    incoming: Option<Secret>,
    outgoing: Option<Secret>,
    totals: mailcraft_engine::cmd::account::SyncTotals,
    /// A piece said that the sign-in was refused.
    refused: bool,
    /// The last piece is in.
    last: bool,
}

/// What [`SendReceive::adopt_password`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasswordKept {
    /// Kept for the session, and in the credential store when the owner lets it be.
    Kept,
    /// The credential store wouldn't keep it: it is kept nowhere.
    NotStored,
    /// Not kept: the account is gone or signs in otherwise, the password is empty, or the mailbox
    /// is unconfirmed or its data removed.
    Refused,
}

/// What [`SendReceive::adopt_tokens`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Adopted {
    /// Kept for the session, and in the credential store when the owner lets it be.
    Kept,
    /// They are somebody else's: not kept.
    WrongPerson,
    /// Not kept: the account is gone, or the mailbox is unconfirmed or its data removed.
    Refused,
}

/// Why an account was left out of the round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Left {
    /// Nobody asked for the run and there is no sign-in to run with.
    NoSignIn,
    /// The account is gone.
    Gone,
    /// The mailbox could not make the request.
    Refused,
    /// The messages about to go could not be marked on disk first: nothing was sent.
    NotSaved,
    /// The owner held the account back ([`SendReceive::hold`]) after its round was queued, or its
    /// server turned the sign-in away since and nobody asked for the run.
    Held,
}

/// What [`SendReceive::what_to_run`] did.
#[derive(Debug)]
pub enum Step {
    /// Nothing is due.
    Idle,
    /// A run is under way, or the next account waits a moment: ask again.
    Waiting,
    /// `account`'s run was started on a thread of the host's.
    Started { account: Id },
    /// The owner has to sign in for `account` (a run somebody asked for has no sign-in): the
    /// binding opens the provider's page ([`Platform::open_sign_in_page`]).
    SignIn { account: Id, oauth: Box<OAuth>, address: String },
    /// The owner has to type `account`'s password (a run somebody asked for has none).
    Password { account: Id },
    /// The account was left out of the round.
    LeftOut { account: Id, why: Left },
    /// The account is kept in step another way, which the front end runs.
    Unsupported { account: Id, kind: AccountKind },
}

/// What [`SendReceive::take_result`] took in.
#[derive(Debug, PartialEq, Eq)]
pub enum Taken {
    /// No run is under way.
    Nothing,
    /// Part of the mail was taken in; the run goes on.
    Piece,
    /// The run is not over yet.
    Pending,
    /// The run is over. `errors` are lines for the owner's log (never a secret or a message).
    Done { account: Id, errors: Vec<String> },
    /// The run is over and the owner has to sign in again (`consent`: Microsoft wants the owner's
    /// say-so first). `errors` are what else the run had to say, as [`Taken::Done`]'s.
    SignInAgain { account: Id, consent: bool, errors: Vec<String> },
    /// The run is over and a server refused the account's password, which is forgotten: the owner
    /// has to type it again. `errors` as [`Taken::Done`]'s.
    PasswordRefused { account: Id, errors: Vec<String> },
    /// The tokens were somebody else's: the run is over and they were not kept.
    WrongPerson { account: Id },
}

impl SendReceive {
    /// A new, empty state.
    pub fn new() -> Self {
        Self::default()
    }

    /// A state whose runs are done as `runner` says, which asks no server (the tests').
    pub fn with_runner(runner: impl Fn(GraphRequest) -> GraphResult + Send + Sync + 'static) -> Self {
        SendReceive { runner: Arc::new(runner), ..Self::default() }
    }

    /// The same state, with its IMAP runs done as `runner` says (the tests').
    #[must_use]
    pub fn with_imap_runner(mut self, runner: impl Fn(ImapJob) -> ImapAnswer + Send + Sync + 'static) -> Self {
        self.imap_runner = Arc::new(runner);
        self
    }

    /// Start only accounts that are run here (Microsoft's own, not shared, and those over IMAP),
    /// in rounds the clock starts as in those the owner asks for. The desktop leaves this off.
    #[must_use]
    pub fn own_kinds_only(mut self) -> Self {
        self.own_kinds_only = true;
        self
    }

    /// Hold `account` back from every round and job (`true`), or let it go again.
    pub fn hold(&mut self, account: Id, held: bool) {
        if held {
            self.held.insert(account);
        } else {
            self.held.remove(&account);
        }
    }

    /// Let go of every account held back (the owner asked for a Send/Receive).
    pub fn release_all(&mut self) {
        self.held.clear();
    }

    /// Whether `account` is held back ([`hold`](Self::hold)).
    pub fn held(&self, account: Id) -> bool {
        self.held.contains(&account)
    }

    /// Whether a round may include `account` (always, unless
    /// [`own_kinds_only`](Self::own_kinds_only) or it is [held](Self::hold)).
    pub fn eligible(&self, session: &Session, account: Id) -> bool {
        !self.held.contains(&account) && (!self.own_kinds_only || session.mailbox.account(account).is_some_and(|a| own_microsoft(a) || over_imap(a)))
    }

    /// The accounts with a server that a round may include.
    fn round_accounts(&self, session: &Session) -> Vec<Id> {
        mailcraft_engine::sync_driver::server_accounts(session).into_iter().filter(|a| self.eligible(session, *a)).collect()
    }

    /// Whether a run is under way.
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The account whose run is under way, if one is.
    pub fn running_account(&self) -> Option<Id> {
        self.running.as_ref().map(|r| r.account)
    }

    /// The account whose run is under way and brings its mail: not one that only sends or tells the
    /// server what changed here.
    pub fn bringing_account(&self) -> Option<Id> {
        self.running.as_ref().filter(|r| !r.only_sends).map(|r| r.account)
    }

    /// Whether the run under way reads every folder (a full sweep), as its plan said; false when
    /// none is under way.
    pub fn running_full_sweep(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.full)
    }

    /// Call the run under way off at its next safe place; the rest of the round with it.
    pub fn stop(&mut self, session: &mut Session) {
        self.cancel.store(true, Ordering::Relaxed);
        session.driver.round.clear_lines();
        // An explicit stop outranks a call-off made earlier: the run is not put back.
        if let Some(running) = self.running.as_mut() {
            running.stopped = true;
            running.called_off = false;
        }
    }

    /// Let go of the run under way: its flag is set, and the next run gets a flag of its own, so
    /// that nothing the dropped job does to its flag reaches the next one.
    fn drop_run(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.running = None;
    }

    /// Forget the session's sign-ins (a mailbox took the place of the open one, or the owner
    /// signed out). A run under way is called off and let go of.
    pub fn forget(&mut self) {
        self.tokens.clear();
        self.mail_covered.clear();
        self.passwords.clear();
        self.outgoing_passwords.clear();
        self.refused.clear();
        self.drop_run();
    }

    /// Forget one account's sign-in (it was removed). Its run, when it is the one under way, is
    /// called off and let go of, so that nothing it brings is taken in and no secret is kept again.
    pub fn forget_account(&mut self, account: Id) {
        self.tokens.remove(&account);
        self.mail_covered.remove(&account);
        self.passwords.remove(&account);
        self.outgoing_passwords.remove(&account);
        self.refused.retain(|(a, _)| *a != account);
        self.held.remove(&account);
        if self.running_account() == Some(account) {
            self.drop_run();
        }
    }

    /// Another mailbox, another state: what was kept for the one before is let go of.
    fn follow_opening(&mut self, session: &Session) {
        let opening = session.openings();
        if self.opening != Some(opening) {
            self.forget();
            // (Messages of the mailbox before are nobody's here.)
            self.alerted.clear();
            self.opening = Some(opening);
        }
    }

    /// Fill the list of written entries (the tests': the cap is reached by no real mailbox).
    #[cfg(test)]
    pub(crate) fn fill_written(&mut self, n: usize) {
        self.written = (0..n).map(|i| format!("other-{i}")).collect();
    }

    /// The names of the credential-store entries written since the last call, for the binding to
    /// note (see the module's contract). At most 1,000 are held.
    pub fn take_written_keys(&mut self) -> Vec<String> {
        std::mem::take(&mut self.written)
    }

    /// The messages a rule that waited for them marked for an alert as the answers of runs were
    /// taken in since the last call (mail here whole whose rules waited for time to read it), for
    /// the binding to tell the owner of (#2145). At most 1,000 are held.
    pub fn take_alerted(&mut self) -> Vec<Id> {
        std::mem::take(&mut self.alerted)
    }

    /// Take in the tokens of a sign-in the binding made: refused when they are somebody else's
    /// (the account is not signed in as another person), kept for the session otherwise, with the
    /// refresh token in the credential store when the owner lets it be.
    pub fn adopt_tokens(&mut self, session: &Session, ctx: &Context, account: Id, tokens: Tokens) -> Adopted {
        self.adopt_tokens_covering(session, ctx, account, tokens, true)
    }

    /// [`adopt_tokens`](Self::adopt_tokens) saying whether the access token covers Graph mail (a
    /// mail sign-in or a mail refresh does; what a calendar-only run got may not): a token that
    /// doesn't is never handed to a mail job as it is, but its refresh token is kept all the same.
    pub fn adopt_tokens_covering(&mut self, session: &Session, ctx: &Context, account: Id, tokens: Tokens, covers_mail: bool) -> Adopted {
        self.follow_opening(session);
        let Some(a) = session.mailbox.account(account) else { return Adopted::Refused };
        if ctx.held() {
            return Adopted::Refused;
        }
        if mailcraft_engine::sync_driver::signed_in_as_other(a, &tokens) {
            return Adopted::WrongPerson;
        }
        // The newest refresh token is the account's, for mail and Graph alike.
        if !tokens.refresh.is_empty() {
            self.remember(session, ctx, account, &tokens.refresh);
        }
        self.tokens.insert(account, mailcraft_engine::sync_driver::kept_for_session(tokens, ctx.now_s));
        if covers_mail {
            self.mail_covered.insert(account);
        } else {
            self.mail_covered.remove(&account);
        }
        Adopted::Kept
    }

    /// Take in the refresh token a job of another kind got (the calendar's, the to-dos', which
    /// renew the sign-in for themselves): it is the account's newest, kept for the session and in
    /// the credential store when the owner lets it be, while the access token Send/Receive holds
    /// (and whether it covers the mail) stays as it is. Refused as
    /// [`adopt_tokens`](Self::adopt_tokens) refuses.
    pub fn adopt_refresh(&mut self, session: &Session, ctx: &Context, account: Id, tokens: &Tokens) -> Adopted {
        self.follow_opening(session);
        let Some(a) = session.mailbox.account(account) else { return Adopted::Refused };
        if ctx.held() {
            return Adopted::Refused;
        }
        if mailcraft_engine::sync_driver::signed_in_as_other(a, tokens) {
            return Adopted::WrongPerson;
        }
        if tokens.refresh.is_empty() {
            return Adopted::Kept;
        }
        self.remember(session, ctx, account, &tokens.refresh);
        match self.tokens.get_mut(&account) {
            Some(kept) => kept.refresh.clone_from(&tokens.refresh),
            // (No access token of the session: the next mail job renews one with this.)
            None => {
                self.tokens.insert(account, Tokens { refresh: tokens.refresh.clone(), ..Default::default() });
                self.mail_covered.remove(&account);
            }
        }
        Adopted::Kept
    }

    /// Take in a refresh token Microsoft rotated this session's to in the answer to a check of a
    /// permission ([`crate::signin::permission_standing`]): it replaces the session's only while
    /// that is still the one the check began with, so that a sign-in made, or forgotten, meanwhile
    /// is never written over by an older answer. Nothing is written to the credential store here.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_renewed(&mut self, session: &Session, account: Id, renewed: &crate::signin::Renewed) {
        self.follow_opening(session);
        if let Some(kept) = self.tokens.get_mut(&account)
            && kept.refresh == renewed.from
        {
            kept.refresh = renewed.token.as_str().into();
        }
    }

    /// Take in the password of an IMAP account that its servers took (and the outgoing server's
    /// own, for an account that has one): kept for the session, and in the credential store when
    /// the owner lets it be. One the store refuses is kept nowhere: the owner is told, rather than
    /// asked for it again at the next start.
    pub fn adopt_password(&mut self, session: &mut Session, ctx: &Context, account: Id, incoming: Secret, outgoing: Option<Secret>) -> PasswordKept {
        self.follow_opening(session);
        let Some(a) = session.mailbox.account(account).filter(|a| over_imap(a) && a.oauth.is_none()) else { return PasswordKept::Refused };
        if ctx.held() || incoming.is_empty() {
            return PasswordKept::Refused;
        }
        let outgoing = outgoing.filter(|p| a.outgoing_own_sign_in && !p.is_empty());
        let mut all = vec![(false, mail_password_key("password", a), incoming)];
        all.extend(outgoing.map(|outgoing| (true, mail_password_key("smtp", a), outgoing)));
        if ctx.remember
            && let Some(store) = ctx.secrets
        {
            let before: Vec<_> = all.iter().map(|(_, key, _)| store.read(key)).collect();
            if !all.iter().all(|(_, key, password)| self.store(ctx, key, password, true)) {
                // What it had before is worth more than nothing: it is there as it was.
                for ((_, key, _), before) in all.iter().zip(before) {
                    put_back(store, key, before);
                }
                return PasswordKept::NotStored;
            }
        }
        for (outgoing, key, password) in all {
            self.refused.remove(&(account, outgoing));
            let held = if outgoing { &mut self.outgoing_passwords } else { &mut self.passwords };
            held.insert(account, (key, password));
            session.password_typed(account, outgoing);
        }
        PasswordKept::Kept
    }

    /// A server refused `used`, the password a job of `account` for `by` signed in with
    /// ([`imap_access`](Self::imap_access)): it is forgotten, here and in the credential store,
    /// unless the owner typed one since the job began (the same one again, too, which the servers
    /// took later than this one's no). Whether it was.
    pub fn password_refused(&mut self, session: &Session, ctx: &Context, account: Id, by: SignInFor, used: &Secret) -> bool {
        self.forget_refused(session, ctx, account, by, false, used)
    }

    /// [`password_refused`](Self::password_refused), or the `outgoing` server's own.
    fn forget_refused(&mut self, session: &Session, ctx: &Context, account: Id, by: SignInFor, outgoing: bool, used: &Secret) -> bool {
        let Some(a) = session.mailbox.account(account).filter(|a| over_imap(a) && a.oauth.is_none()) else { return false };
        let kind = if outgoing { "smtp" } else { "password" };
        if !session.still_so(account, by, outgoing) || self.password_for(ctx, a, kind).as_ref() != Some(used) {
            return false;
        }
        let held = if outgoing { &mut self.outgoing_passwords } else { &mut self.passwords };
        held.remove(&account);
        self.refused.insert((account, outgoing));
        if let Some(store) = ctx.secrets {
            store.delete(&mail_password_key(kind, a));
        }
        true
    }

    /// A password of `a`'s (`kind`: `password`, or `smtp` for the outgoing server's own): this
    /// session's, else the credential store's (only when the owner lets it be remembered); either
    /// only while it is for the server and the user the account has now.
    fn password_for(&self, ctx: &Context, a: &Account, kind: &str) -> Option<Secret> {
        if ctx.held() {
            return None;
        }
        let (outgoing, key) = (kind == "smtp", mail_password_key(kind, a));
        let held = if outgoing { &self.outgoing_passwords } else { &self.passwords };
        if let Some((_, password)) = held.get(&a.id).filter(|(of, _)| *of == key) {
            return Some(password.clone());
        }
        if !ctx.remember || self.refused.contains(&(a.id, outgoing)) {
            return None;
        }
        ctx.secrets?.get(&key).filter(|p| !p.is_empty()).map(Secret::from)
    }

    /// Let go of the session's passwords that are for a server or a user no account has any more,
    /// here and in the credential store.
    fn drop_moved(&mut self, session: &Session, ctx: &Context) {
        if ctx.held() || (self.passwords.is_empty() && self.outgoing_passwords.is_empty()) {
            return;
        }
        let names: HashSet<String> =
            session.mailbox.accounts.iter().flat_map(|a| ["password", "smtp"].map(|kind| mail_password_key(kind, a))).collect();
        for held in [&mut self.passwords, &mut self.outgoing_passwords] {
            held.retain(|_, (key, _)| {
                let stays = names.contains(key);
                if !stays && let Some(store) = ctx.secrets {
                    store.delete(key);
                }
                stays
            });
        }
    }

    /// Whether this session holds the password of `a`, for the server and the user it has now.
    pub fn holds_password(&self, a: &Account) -> bool {
        self.passwords.get(&a.id).is_some_and(|(key, _)| *key == mail_password_key("password", a))
    }

    /// What a job of an IMAP account signs in with: its password, or its provider's access token
    /// (one of this session that is good for the whole of a run, else the refresh token to renew
    /// it from, on the job's thread). `None` when there is nothing to sign in with, the account
    /// isn't one a round may include, its server turned the sign-in away lately and may not be asked
    /// for `by` yet, Work Offline is on, or the mailbox is unconfirmed or its data removed.
    pub fn imap_access(&mut self, session: &Session, ctx: &Context, account: Id, by: SignInFor) -> Option<Credential> {
        self.follow_opening(session);
        self.drop_moved(session, ctx);
        if session.prefs.offline || ctx.held() || !self.eligible(session, account) {
            return None;
        }
        self.imap_credential(session, ctx, account, by)
    }

    /// The one place a password is taken out to sign in to a mail server with: nothing for one that
    /// may not be shown it now ([`Session::may_sign_in`], #2804).
    fn imap_credential(&self, session: &Session, ctx: &Context, account: Id, by: SignInFor) -> Option<Credential> {
        let a = session.mailbox.account(account).filter(|a| over_imap(a) && session.may_sign_in(account, by))?;
        let Some(oauth) = a.oauth.clone() else {
            let outgoing = if a.outgoing_own_sign_in { self.password_for(ctx, a, "smtp") } else { None };
            return Some(Credential::Password { incoming: self.password_for(ctx, a, "password")?, outgoing });
        };
        // (Good for ten minutes yet, as the desktop has it: a server may end the session the moment
        // its token runs out.)
        if let Some(kept) = self.tokens.get(&account).filter(|t| t.fresh_for(ctx.now_s, 600) && self.mail_covered.contains(&account)) {
            return Some(Credential::Token(crate::fetch::Access::Held(kept.access.to_string())));
        }
        let refresh = self.refresh_for(session, ctx, account)?;
        let oauth = Box::new(mailcraft_engine::sync_driver::effective_oauth(oauth, &ctx.ids));
        Some(Credential::Token(crate::fetch::Access::Renew { oauth, refresh }))
    }

    /// Start a round for `accounts` now, the owner having asked for it, or nobody (`quiet`). Refused
    /// (false) while Work Offline is on or the mailbox is unconfirmed or its data removed.
    pub fn start_round(&mut self, session: &mut Session, ctx: &Context, accounts: &[Id], quiet: bool) -> bool {
        if session.prefs.offline || ctx.held() {
            return false;
        }
        session.driver.round.begin_round(accounts, quiet);
        session.sync_progress.begin(accounts);
        true
    }

    /// What is due, and start it: a new round when the owner's minutes have gone by, changes made
    /// here that wait to go, and then the next account in line, one at a time.
    pub fn what_to_run(&mut self, host: &Host, session: &mut Session, ctx: &Context) -> Step {
        self.follow_opening(session);
        self.drop_moved(session, ctx);
        if self.running.is_some() {
            return Step::Waiting;
        }
        // Working offline, or a mailbox nobody has confirmed: nothing starts by itself either.
        if session.prefs.offline || ctx.held() {
            return Step::Idle;
        }
        let auto = session.driver.auto_sync();
        if session.driver.round.queue.is_empty() {
            // Something made here waits to go: it doesn't wait for the next round.
            if session.driver.round.push_look_due(auto, ctx.now_ms) {
                let waiting: Vec<Waiting> = self
                    .round_accounts(session)
                    .into_iter()
                    .map(|account| Waiting { account, count: mailcraft_engine::sync_driver::waiting_to_go_looked(session, account) })
                    .collect();
                let due: Vec<Id> =
                    session.driver.round.pushes_due(&waiting, ctx.now_ms).into_iter().filter(|a| self.can_start_quietly(session, ctx, *a)).collect();
                if let Some(round) = session.driver.round.queue_pushes(&due) {
                    session.sync_progress.begin(&round);
                    return Step::Waiting;
                }
            }
            if !session.driver.round.round_due(auto, ctx.minutes, ctx.now_ms) {
                return Step::Idle;
            }
            let round = session.begin_auto_round(self.round_accounts(session), ctx.now_ms);
            if round.is_empty() {
                return Step::Idle;
            }
            session.sync_progress.begin(&round);
        }
        let front_busy = match (session.driver.round.queue.front(), ctx.job_busy) {
            (Some((account, _)), Some(busy)) => busy(*account),
            _ => false,
        };
        match session.driver.round.next(|_| front_busy) {
            Next::Idle => Step::Idle,
            Next::Wait => Step::Waiting,
            Next::Start { account, quiet } => self.start(host, session, ctx, account, quiet),
        }
    }

    /// Whether `account`'s run can go ahead with nobody asked anything: its sign-in is at hand.
    fn can_start_quietly(&self, session: &Session, ctx: &Context, account: Id) -> bool {
        let Some(a) = session.mailbox.account(account) else { return false };
        if over_imap(a) {
            return session.quiet_run(account).is_some_and(|by| self.imap_credential(session, ctx, account, by).is_some());
        }
        own_microsoft(a) && self.refresh_for(session, ctx, account).is_some()
    }

    /// The account's refresh token: this session's, else the credential store's (only when the
    /// owner lets sign-ins be remembered). Nothing while the mailbox is unconfirmed or its data
    /// removed.
    pub fn refresh_for(&self, session: &Session, ctx: &Context, account: Id) -> Option<String> {
        if ctx.held() {
            return None;
        }
        let kept = self.tokens.get(&account).map(|t| t.refresh.as_str());
        let stored = || {
            let (store, a) = (ctx.secrets?, session.mailbox.account(account)?);
            if ctx.remember { store.get(&secret_key("refresh", a)) } else { None }
        };
        let found = mailcraft_engine::sync_driver::refresh_token(kept, None);
        if found.is_empty() { stored().filter(|r| !r.is_empty()) } else { Some(found) }
    }

    /// How a job that fetches `account`'s mail (whole messages, a search on its server) gets its
    /// Graph token (MB3.17): a token of this session that is still good at `ctx.now_s`, else the
    /// account's refresh token as a run finds it, to be renewed on the job's thread the way a run
    /// renews it ([`crate::fetch::with_access`]); what that renewal brings comes back through
    /// [`adopt_tokens`](Self::adopt_tokens). `None` when there is nothing to sign in with, the
    /// account isn't one a round may include, it isn't a Microsoft account of its own (a shared
    /// mailbox is read with its owner's sign-in), Work Offline is on, or the mailbox is
    /// unconfirmed or its data removed.
    pub fn mail_access(&mut self, session: &Session, ctx: &Context, account: Id) -> Option<crate::fetch::Access> {
        self.follow_opening(session);
        if session.prefs.offline || ctx.held() || !self.eligible(session, account) {
            return None;
        }
        let a = session.mailbox.account(account).filter(|a| own_microsoft(a))?;
        if let Some(kept) = self.tokens.get(&account).filter(|t| t.fresh(ctx.now_s) && self.mail_covered.contains(&account)) {
            return Some(crate::fetch::Access::Held(kept.access.to_string()));
        }
        let oauth = a.oauth.clone()?;
        let refresh = self.refresh_for(session, ctx, account)?;
        Some(crate::fetch::Access::Renew { oauth: Box::new(mailcraft_engine::sync_driver::effective_oauth(oauth, &ctx.ids)), refresh })
    }

    fn start(&mut self, host: &Host, session: &mut Session, ctx: &Context, account: Id, quiet: bool) -> Step {
        // Held back after its round was queued: left out of it.
        if self.held.contains(&account) {
            session.sync_progress.leave_out(account);
            return Step::LeftOut { account, why: Left::Held };
        }
        let Some(a) = session.mailbox.account(account) else {
            session.sync_progress.leave_out(account);
            return Step::LeftOut { account, why: Left::Gone };
        };
        if over_imap(a) {
            return self.start_imap(host, session, ctx, account, quiet);
        }
        // (A shared mailbox is read with its owner's sign-in, and is the window's for now.)
        // The front end runs it (and says so in Send/Receive Progress, or leaves it out there).
        if !own_microsoft(a) {
            return Step::Unsupported { account, kind: a.kind };
        }
        // A message an earlier run handed over, whose answer never came back, may have gone: it
        // is held for the owner, never sent again by itself (AU3-26).
        let _ = session.send_hold_unanswered(account);
        let refresh = self.refresh_for(session, ctx, account).unwrap_or_default();
        let plan = match plan_graph_mail(session, account, quiet, refresh) {
            Ok(MailStart::Run(plan)) => *plan,
            Ok(MailStart::Quiet { .. }) => {
                session.sync_progress.leave_out(account);
                return Step::LeftOut { account, why: Left::NoSignIn };
            }
            Ok(MailStart::SignIn { oauth, address }) => {
                session.sync_progress.leave_out(account);
                return Step::SignIn { account, oauth: Box::new(mailcraft_engine::sync_driver::effective_oauth(*oauth, &ctx.ids)), address };
            }
            Err(MailRefusal::AccountGone) => {
                session.sync_progress.leave_out(account);
                return Step::LeftOut { account, why: Left::Gone };
            }
            Err(MailRefusal::NoSignIn | MailRefusal::NotGraph(_)) => {
                session.sync_progress.leave_out(account);
                return Step::LeftOut { account, why: Left::Refused };
            }
        };
        // Whose sign-in the run must come back with: the account's own (a shared mailbox's owner's).
        let signer = if plan.owner.is_shared() { session.mailbox.owner_of(plan.owner.id).cloned() } else { Some(plan.owner.clone()) };
        let Some(signer) = signer else {
            session.sync_progress.leave_out(account);
            return Step::LeftOut { account, why: Left::Gone };
        };
        // What it sends is marked so, on disk, before it leaves (AU3-26).
        let going: Vec<Id> = plan.mail.sends.iter().map(|up| up.message).collect();
        let full = plan.mail.full;
        if !mark_going(session, ctx, account, &going) {
            return Step::LeftOut { account, why: Left::NotSaved };
        }
        let had = mailcraft_engine::cmd::account::waiting_changes(session, account);
        let (pieces_tx, pieces) = sync_channel(8);
        // A flag of this run's own: an earlier job that is still winding down can't call it off.
        self.cancel = Arc::new(AtomicBool::new(false));
        session.driver.fetch.resume();
        let request = GraphRequest {
            account: plan.owner,
            oauth: mailcraft_engine::sync_driver::effective_oauth(plan.oauth, &ctx.ids),
            refresh: plan.refresh,
            // (Renewed for the job: a token kept from another job may not cover the mail.)
            access: String::new(),
            outbox: Vec::new(),
            directory: false,
            calendar: None,
            changes: None,
            asks: Vec::new(),
            settings: false,
            favorites: false,
            favorites_scopes: false,
            mail: Some(plan.mail),
            mail_pieces: Some(pieces_tx),
            cancel: self.cancel.clone(),
            // A renewed sign-in that isn't the account's own (a shared mailbox's owner's) stops
            // the run before the Outbox or anything of the mail goes.
            signer: Some(signer),
            contacts: None,
        };
        session.sync_progress.phase(account, SyncPhase::Sending);
        let runner = self.runner.clone();
        let answer = host.run_job("send-receive", move |_platform: &dyn Platform| runner(request), || {});
        self.running = Some(Running {
            account,
            quiet,
            opening: session.openings(),
            leg: Leg::Graph { pieces, answer },
            baseline: None,
            called_off: false,
            stopped: false,
            errors: Vec::new(),
            had,
            full,
            only_sends: false,
        });
        Step::Started { account }
    }

    /// [`start`](Self::start) for an account kept in step over IMAP and SMTP (#2804): with its
    /// password, or its provider's access token.
    fn start_imap(&mut self, host: &Host, session: &mut Session, ctx: &Context, account: Id, quiet: bool) -> Step {
        // (As for a Graph run: what may have gone is never sent again by itself, AU3-26.)
        let _ = session.send_hold_unanswered(account);
        let left_out = |session: &mut Session, why| {
            session.sync_progress.leave_out(account);
            Step::LeftOut { account, why }
        };
        let by = match session.quiet_run(account) {
            _ if !quiet => SignInFor::Owner,
            Some(by) => by,
            // (A round it was put in line for before its server turned the sign-in away.)
            None => return left_out(session, Left::Held),
        };
        let Some(credential) = self.imap_credential(session, ctx, account, by) else {
            if quiet {
                return left_out(session, Left::NoSignIn);
            }
            session.sync_progress.leave_out(account);
            let Some(a) = session.mailbox.account(account) else { return Step::LeftOut { account, why: Left::Gone } };
            return match a.oauth.clone() {
                Some(oauth) => Step::SignIn {
                    account,
                    oauth: Box::new(mailcraft_engine::sync_driver::effective_oauth(oauth, &ctx.ids)),
                    address: a.email.clone(),
                },
                None => Step::Password { account },
            };
        };
        let mut request = match session.run_request(account, by) {
            Ok(request) => request,
            Err(e) => {
                log::warn!("send/receive: the run couldn't be planned: {e}");
                return left_out(session, Left::Refused);
            }
        };
        let (incoming, outgoing) = match &credential {
            Credential::Password { incoming, outgoing } => (Some(incoming.clone()), outgoing.clone()),
            Credential::Token(_) => (None, None),
        };
        // An outgoing server whose own password isn't here: the mail comes in, and what waits to
        // go waits (#1089).
        // lean: a host with no window has no question for that password yet; its Outbox says it waits.
        if request.account.outgoing_own_sign_in && request.account.oauth.is_none() && outgoing.is_none() {
            request.outbox.clear();
        }
        // A run that only tells the server what changed here, when that is all it was started for.
        request.push_only = session.driver.round.push_only_next.remove(&account) && quiet && request.outbox.is_empty();
        let only_sends = request.push_only || request.send_only;
        let going: Vec<Id> = request.outbox.iter().map(|m| m.id).collect();
        if !mark_going(session, ctx, account, &going) {
            return Step::LeftOut { account, why: Left::NotSaved };
        }
        let had = mailcraft_engine::cmd::account::waiting_changes(session, account);
        let (pieces_tx, pieces) = sync_channel(8);
        self.cancel = Arc::new(AtomicBool::new(false));
        session.driver.fetch.resume();
        let leg = ImapLeg {
            pieces,
            answer: {
                let job = ImapJob { request: request.clone(), credential, pieces: pieces_tx, cancel: self.cancel.clone() };
                let runner = self.imap_runner.clone();
                host.run_job("send-receive", move |_platform: &dyn Platform| runner(job), || {})
            },
            started: request.account,
            incoming,
            outgoing,
            totals: Default::default(),
            refused: false,
            last: false,
        };
        session.sync_progress.phase(account, SyncPhase::Sending);
        self.running = Some(Running {
            account,
            quiet,
            opening: session.openings(),
            leg: Leg::Imap(Box::new(leg)),
            baseline: None,
            called_off: false,
            stopped: false,
            errors: Vec::new(),
            had,
            full: false,
            only_sends,
        });
        Step::Started { account }
    }

    /// Take in what the run under way has brought so far: a few pieces of mail, and its answer
    /// when it is in. An answer for a mailbox that is no longer open is let go of.
    pub fn take_result(&mut self, session: &mut Session, ctx: &Context) -> Taken {
        let Some(running) = self.running.as_mut() else { return Taken::Nothing };
        let (account, quiet) = (running.account, running.quiet);
        if running.opening != session.openings() {
            log::info!("send/receive: the answer is for a mailbox that is no longer open; let go of");
            self.drop_run();
            return Taken::Nothing;
        }
        let Leg::Graph { pieces, .. } = &running.leg else { return self.take_imap(session, ctx) };
        let mut piece_taken = false;
        let mut over = false;
        // A few a call: each one changes the lists, and the caller should stay quick.
        for _ in 0..4 {
            match pieces.try_recv() {
                Ok(piece) => {
                    piece_taken = true;
                    // New mail may be waiting to be fetched whole: the background looks again.
                    if !piece.pages.is_empty() {
                        session.driver.fetch.wake();
                    }
                    match mailcraft_engine::cmd::graph_mail::apply_graph_mail(session, piece) {
                        Ok(said) => {
                            note_alerted(&mut self.alerted, mailcraft_engine::arrivals::alerts_in(&said));
                            running.errors.extend(
                                said["errors"]
                                    .as_array()
                                    .map(|all| all.iter().filter_map(|v| v.as_str()).map(str::to_string).collect::<Vec<_>>())
                                    .unwrap_or_default(),
                            );
                        }
                        Err(e) => {
                            running.errors.push(e.to_string());
                            session.driver.sending.doubted();
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    over = true;
                    break;
                }
            }
        }
        // Its first piece made the changes made here and sent the Outbox; what waits beyond what
        // waits now was done here since.
        if piece_taken && running.baseline.is_none() {
            running.baseline = Some(mailcraft_engine::sync_driver::waiting_to_go(session, account));
        }
        if !over && call_off_for_owner(running, session, ctx) {
            self.cancel.store(true, Ordering::Relaxed);
        }
        if !over {
            return if piece_taken { Taken::Piece } else { Taken::Pending };
        }
        let Leg::Graph { answer, .. } = &running.leg else { return Taken::Nothing };
        let (mut result, answered) = match answer.try_recv() {
            Ok(r) => (r, true),
            Err(TryRecvError::Empty) => return Taken::Pending,
            Err(TryRecvError::Disconnected) => {
                log::warn!("send/receive: the job ended without an answer (its thread ended early)");
                (GraphResult { account, ..Default::default() }, false)
            }
        };
        let (errors, called_off, had) = (std::mem::take(&mut running.errors), running.called_off, std::mem::take(&mut running.had));
        self.running = None;
        // Called off so that what the owner did could go out: it goes on at once, as it was.
        if called_off {
            session.driver.round.put_back(account, quiet);
        }
        self.finish(session, ctx, account, answered, &had, &mut result, errors)
    }

    /// [`take_result`](Self::take_result) for a run over IMAP: the pieces that wait, taken in
    /// together, and once the last is in, what the run says of the sign-in it went with.
    fn take_imap(&mut self, session: &mut Session, ctx: &Context) -> Taken {
        let Some(Running { account, leg: Leg::Imap(leg), .. }) = self.running.as_mut() else { return Taken::Nothing };
        let account = *account;
        let mut pieces = Vec::new();
        let mut gone = false;
        while !leg.last && pieces.len() < IMAP_PIECES {
            match leg.pieces.try_recv() {
                Ok(piece) => {
                    leg.refused |= sign_in_refused(&piece);
                    leg.last = !piece.partial;
                    pieces.push(piece);
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    gone = true;
                    break;
                }
            }
        }
        let over = leg.last || gone;
        let downloading = pieces.iter().any(|piece| !piece.folders.is_empty());
        let piece_taken = !pieces.is_empty();
        let mut errors = Vec::new();
        if piece_taken {
            errors.extend(pieces.iter().flat_map(|piece| piece.problems()).map(|said| said.in_lang(session.interface_language)));
            if downloading {
                // New mail may be waiting to be fetched whole: the background looks again.
                session.driver.fetch.wake();
            }
            match mailcraft_engine::cmd::account::apply_sync_parts(session, &mut leg.totals, pieces) {
                Ok(answer) => {
                    note_alerted(&mut self.alerted, mailcraft_engine::arrivals::alerts_in(&answer));
                    let said = answer["said"].as_array().into_iter().flatten().filter_map(|line| line.as_str());
                    errors.extend(said.map(str::to_string));
                }
                Err(e) => {
                    errors.push(e.to_string());
                    session.driver.sending.doubted();
                }
            }
        }
        let Some(running) = self.running.as_mut() else { return Taken::Nothing };
        running.errors.append(&mut errors);
        // Once it brings mail down, the run has told the server what there was to tell: what waits
        // beyond what waits at this moment was done here since.
        if downloading && running.baseline.is_none() {
            running.baseline = Some(mailcraft_engine::sync_driver::waiting_to_go(session, account));
        }
        if !over {
            if call_off_for_owner(running, session, ctx) {
                self.cancel.store(true, Ordering::Relaxed);
            }
            return if piece_taken { Taken::Piece } else { Taken::Pending };
        }
        let Leg::Imap(leg) = &running.leg else { return Taken::Nothing };
        // (The last piece is handed over a moment before the job's own answer.)
        let answer = match leg.answer.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => return Taken::Pending,
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(Running { quiet, called_off, had, mut errors, leg: Leg::Imap(leg), .. }) = self.running.take() else { return Taken::Nothing };
        if called_off {
            session.driver.round.put_back(account, quiet);
        }
        self.finish_imap(session, ctx, account, *leg, answer, &had, &mut errors)
    }

    /// An IMAP run is over: what became of its sign-in, and the end of the run.
    fn finish_imap(
        &mut self,
        session: &mut Session,
        ctx: &Context,
        account: Id,
        leg: ImapLeg,
        answer: Option<ImapAnswer>,
        had: &HashSet<String>,
        errors: &mut Vec<String>,
    ) -> Taken {
        let errors = std::mem::take(errors);
        let answered = answer.is_some();
        let renewal = answer.unwrap_or_default().renewal;
        if leg.last {
            // What it sent is filed, and what it didn't is known not to have gone (AU3-26).
            session.send_run_answered(account);
        } else if answered {
            // The job ended before it asked a server anything (no token): nothing went.
            session.sending_answered(account);
        } else {
            log::warn!("send/receive: the job ended without an answer (its thread ended early)");
        }
        if !leg.last {
            session.end_run_unfinished(account);
        }
        session.sync_progress.end(account, !leg.last);
        note_left(session, ctx, account, had);
        let mut errors = errors;
        errors.extend(renewal.error);
        if let Some(tokens) = renewal.tokens
            && self.adopt_tokens(session, ctx, account, tokens) == Adopted::WrongPerson
        {
            return Taken::WrongPerson { account };
        }
        if renewal.sign_in_refused || renewal.consent_needed {
            return Taken::SignInAgain { account, consent: renewal.consent_needed, errors };
        }
        // What the run says of its sign-in is about the account as it was then.
        let Some(a) = session.mailbox.account(account).filter(|a| crate::job_sign_in::same_sign_in_identity(&leg.started, a)).cloned() else {
            return Taken::Done { account, errors };
        };
        let verdict = Verdict::of(leg.refused, &leg.totals, a.outgoing_own_sign_in);
        if verdict.forget_outgoing
            && let Some(used) = &leg.outgoing
        {
            self.forget_refused(session, ctx, account, SignInFor::Round, true, used);
        }
        if !verdict.forget {
            return Taken::Done { account, errors };
        }
        if a.oauth.is_some() {
            // (The refresh token stays: the next run renews the access token.)
            if let Some(tokens) = self.tokens.get_mut(&account) {
                tokens.access = Default::default();
            }
            return Taken::Done { account, errors };
        }
        // The owner may have typed another while the run was under way: that one stays.
        match leg.incoming {
            Some(used) if self.password_refused(session, ctx, account, SignInFor::Round, &used) => Taken::PasswordRefused { account, errors },
            _ => Taken::Done { account, errors },
        }
    }

    /// The run's answer is in: tokens, what was sent, what was held, and the end of the run.
    #[allow(clippy::too_many_arguments)]
    fn finish(
        &mut self,
        session: &mut Session,
        ctx: &Context,
        account: Id,
        answered: bool,
        had: &HashSet<String>,
        result: &mut GraphResult,
        mut errors: Vec<String>,
    ) -> Taken {
        // What was handed over and whose answer was lost may have gone: held for the owner, never
        // sent again by itself (AU3-26).
        let mut said = Vec::new();
        if mailcraft_engine::cmd::graph_send::hold_lost(
            &mut session.mailbox,
            account,
            &result.unsure,
            "Microsoft",
            session.interface_language,
            &mut said,
        ) {
            session.mailbox_changed();
        }
        // What the run sent is filed by now, and the rest didn't go: no message of the account is
        // marked as being sent any more.
        if answered && result.mail.is_none() {
            session.send_run_answered(account);
        }
        errors.append(&mut result.errors);
        if result.token_refused {
            self.tokens.remove(&account);
            self.mail_covered.remove(&account);
        }
        let mut wrong_person = false;
        // A run that read mail got its token for it; one that only did calendars may not have.
        let covers_mail = result.mail.is_some();
        if let Some(tokens) = result.tokens.take() {
            wrong_person = self.adopt_tokens_covering(session, ctx, account, tokens, covers_mail) == Adopted::WrongPerson;
        }
        // Whether the calendar and contacts need the owner's permission is known from the answer.
        if result.consent_needed {
            session.driver.calendar.consent_needed.insert(account);
        } else {
            session.driver.calendar.consent_needed.remove(&account);
        }
        if !result.sent.is_empty() {
            let sent = mailcraft_model::sync::SyncResult { account, sent: result.sent.clone(), filed: result.sent.clone(), ..Default::default() };
            match mailcraft_engine::cmd::account::apply_sync(session, sent) {
                Ok(said) => note_alerted(&mut self.alerted, mailcraft_engine::arrivals::alerts_in(&said)),
                Err(e) => errors.push(e.to_string()),
            }
        }
        session.sync_progress.end(account, false);
        note_left(session, ctx, account, had);
        if wrong_person {
            return Taken::WrongPerson { account };
        }
        // No token for the mail: Microsoft wants the owner's say-so, or the sign-in has run out.
        if result.mail.is_none() && (result.consent_needed || result.sign_in_refused) {
            return Taken::SignInAgain { account, consent: result.consent_needed, errors };
        }
        if let Some(mail) = result.mail.take() {
            match mailcraft_engine::cmd::graph_mail::apply_graph_mail(session, mail) {
                Ok(taken) => {
                    note_alerted(&mut self.alerted, mailcraft_engine::arrivals::alerts_in(&taken));
                    errors.extend(
                        taken["errors"]
                            .as_array()
                            .map(|all| all.iter().filter_map(|v| v.as_str()).map(str::to_string).collect::<Vec<_>>())
                            .unwrap_or_default(),
                    );
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        // A personal account's mail to send waits for the owner's permission to go over SMTP
        // (#2603): what the run read is taken in, and the owner is asked to sign in, whose page
        // asks for it. Nothing of it was sent.
        if result.smtp_consent_needed {
            return Taken::SignInAgain { account, consent: true, errors };
        }
        Taken::Done { account, errors }
    }

    /// Keep the account's newest refresh token in the credential store, when the owner lets it be.
    fn remember(&mut self, session: &Session, ctx: &Context, account: Id, refresh: &str) {
        let Some(a) = session.mailbox.account(account) else { return };
        if ctx.secrets.is_none() || !ctx.remember || ctx.held() || refresh.is_empty() {
            return;
        }
        self.store(ctx, &secret_key("refresh", a), refresh, false);
    }

    /// Write a secret to the credential store, and note its key; whether it is there. What a write that
    /// failed left there is deleted, unless the caller puts back what was there before (`puts_back`).
    fn store(&mut self, ctx: &Context, key: &str, secret: &str, puts_back: bool) -> bool {
        let Some(store) = ctx.secrets else { return false };
        let key = key.to_string();
        // Every entry written must be reportable for the data-removal contract: with the list full
        // and this key not in it, nothing is written (the token stays in memory for the session).
        if self.written.len() >= 1000 && !self.written.contains(&key) {
            log::warn!("couldn't keep a sign-in in the operating system's credential store: too many entries are waiting to be reported");
            return false;
        }
        if store.set(&key, secret).is_err() {
            // A store error can echo its input; never put it in diagnostics. A partial write must
            // not leave a credential that appears successfully saved.
            log::warn!("couldn't keep a sign-in in the operating system's credential store");
            if !puts_back {
                store.delete(&key);
            }
            return false;
        }
        if !self.written.contains(&key) {
            self.written.push(key);
        }
        true
    }

    /// [`what_to_run`](Self::what_to_run) and [`take_result`](Self::take_result) in the order a
    /// front end calls them at each tick: what the run under way brought is taken in first, and
    /// when nothing is under way, what is due starts.
    pub fn run_due(&mut self, host: &Host, session: &mut Session, ctx: &Context) -> (Taken, Step) {
        let taken = self.take_result(session, ctx);
        if self.running.is_some() {
            return (taken, Step::Waiting);
        }
        (taken, self.what_to_run(host, session, ctx))
    }
}

/// Most pieces of an IMAP run taken in at a call: each call reads the account once, and the caller
/// should stay quick.
const IMAP_PIECES: usize = 16;

/// A Microsoft account of its own (a shared mailbox is read with its owner's sign-in).
fn own_microsoft(a: &Account) -> bool {
    a.kind == AccountKind::Microsoft && !a.is_shared()
}

/// An account kept in step over IMAP and SMTP that signs in by itself (one of GNOME Online
/// Accounts' has its secrets there).
fn over_imap(a: &Account) -> bool {
    a.kind == AccountKind::Imap && a.goa.is_none()
}

/// The store wouldn't keep a new password under `key`: what it had there `before` stays, and nothing
/// does where it had nothing. (One that couldn't be read is left as it is.)
fn put_back(store: &dyn SecretStore, key: &str, before: Result<Option<String>, SecretError>) {
    match (before, store.read(key)) {
        (Ok(Some(before)), Ok(now)) if now.as_ref() != Some(&before) => {
            if store.set(key, &before).is_err() && now.is_some() {
                store.delete(key);
            }
        }
        (Ok(None), _) => store.delete(key),
        // (A store that can't be read now may well have the one before still.)
        (Ok(Some(_)) | Err(_), _) => {}
    }
}

/// Mark the messages about to go as handed over, on disk, before any leaves (AU3-26). False when
/// the mailbox couldn't be saved: nothing may be sent, and the account is left out of the round.
fn mark_going(session: &mut Session, ctx: &Context, account: Id, going: &[Id]) -> bool {
    if let Some(rev) = session.send_marking(account, going)
        && let Some(persist) = ctx.persist
        && let Err(e) = persist(session, rev)
    {
        log::warn!("send/receive: the mailbox couldn't be saved before sending; nothing is sent: {e}");
        session.sending_answered(account);
        session.sync_progress.leave_out(account);
        // (Not tried again at every look: each would write the whole mailbox.)
        let waiting = mailcraft_engine::sync_driver::waiting_to_go(session, account);
        session.driver.round.note_pushed(account, waiting, ctx.now_ms);
        return false;
    }
    true
}

/// Note what of `account` still waits as its run ends. What waited already when the run was planned
/// (`had`) is what the server won't have, or can't take now: it doesn't start a run every few
/// seconds. Anything else was done while it ran, and goes with one at the next look.
fn note_left(session: &mut Session, ctx: &Context, account: Id, had: &HashSet<String>) {
    let waiting = mailcraft_engine::sync_driver::waiting_to_go(session, account);
    session.driver.round.note_pushed(account, waiting, ctx.now_ms);
    if waiting > 0 && !mailcraft_engine::cmd::account::waiting_changes(session, account).is_subset(had) {
        session.driver.round.push_again_soon(account, waiting, ctx.now_ms);
    }
}

/// Whether the run under way is to be called off: something the owner did waits while it is still
/// bringing mail down. That loses nothing, and the next run tells the server first.
fn call_off_for_owner(running: &mut Running, session: &mut Session, ctx: &Context) -> bool {
    let Some(baseline) = running.baseline.filter(|_| !running.called_off && !running.stopped) else { return false };
    if session.driver.auto_sync()
        && session.driver.round.run_look_due(true, ctx.now_ms)
        && mailcraft_engine::sync_driver::waiting_to_go_looked(session, running.account) > baseline
    {
        running.called_off = true;
        return true;
    }
    false
}

/// How an IMAP run is done, likewise.
type ImapRunner = Arc<dyn Fn(ImapJob) -> ImapAnswer + Send + Sync>;

fn real_imap_runner() -> ImapRunner {
    #[cfg(not(target_arch = "wasm32"))]
    return Arc::new(crate::imap::run);
    #[cfg(target_arch = "wasm32")]
    Arc::new(|job| ImapAnswer { account: job.request.account.id, ..Default::default() })
}

/// How a run is done: over the real network, or as a test says.
type Runner = Arc<dyn Fn(GraphRequest) -> GraphResult + Send + Sync>;

fn real_runner() -> Runner {
    #[cfg(not(target_arch = "wasm32"))]
    return Arc::new(crate::graph::graph);
    #[cfg(target_arch = "wasm32")]
    Arc::new(|request| GraphResult {
        account: request.account.id,
        errors: vec!["this build can't connect to Microsoft".into()],
        ..Default::default()
    })
}

/// Note the messages an answer taken in names in its `alerts` (`named`: a rule that waited for them
/// marked them for an alert, [`SendReceive::take_alerted`]), up to
/// [`mailcraft_engine::arrivals::MOST`].
fn note_alerted(alerted: &mut Vec<Id>, named: Vec<Id>) {
    let room = mailcraft_engine::arrivals::MOST.saturating_sub(alerted.len());
    alerted.extend(named.into_iter().take(room));
}
