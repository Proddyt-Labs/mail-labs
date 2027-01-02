// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Messages of a Microsoft account fetched whole (R3.2; R3 spec S12, S14, S15): in the
//! background, newest first, within the account's "Download messages in full"; at once, ahead of
//! that, for the message the owner opens (in place of another only opened that is still coming;
//! after what a command waits for, when that is under way); and before Reply, Reply All, Forward, Save Message As
//! and Save Attachment, which then go on. Only while a Graph token from this session is good:
//! each Send/Receive renews it. Cancel (Stop) stops it all until the next Send/Receive starts,
//! the owner's or one by itself; Send/Receive Progress says how far it has got, account by account
//! (the engine counts them as they come in, [`mailcraft_engine::cmd::sync_progress::FullMessages`]).
//! A forward of several messages (#360) waits for every one of them, an account's at a time.
//!
//! A JMAP account's messages come the same way (M6), at once and before a reply alike, through
//! [`crate::Services::jmap_fetch`] with the secret its Send/Receive went with
//! ([`crate::jmap_mail`]), and are taken in by the engine's JMAP side, which holds them to sizes
//! first.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use mailcraft_engine::cmd::{ews_mail, graph_mail, imap_fetch, jmap_mail};
use mailcraft_engine::sync_driver::fetch::apply_fetch as take_in_fetch;
use mailcraft_engine::sync_driver::fetch_flow::{FirstNote, NowNext, NowNote, Waiting};
use mailcraft_engine::sync_driver::{FETCH_BATCH, FetchProgress, SignInFor};
use mailcraft_model::sync::{GraphFetchResult, ImapFetchRequest};
use mailcraft_model::{AccountKind, Id};
use serde_json::{Value, json};

use crate::ews_mail::EwsFetchJob;
use crate::jmap_mail::JmapFetchJob;
use crate::{MailApp, now_ms};

/// Messages asked for at a time: in the background, and for a forward of several (#360).
const BATCH: usize = FETCH_BATCH;
/// Most messages of an IMAP account one background request asks for (the server is signed in to
/// once for them, and a request brings at most 64 MB).
const IMAP_BATCH: usize = 100;
/// Messages an Exchange server's background asks for at a time: one request each, and every round
/// first signs in again (about 15 s with an old server), so a round of ten is mostly that wait.
const EWS_BATCH: usize = 100;
// How long the background waits before looking again when there was nothing to fetch, and how
// long at most after batches that brought nothing, one after another, are the engine's
// ([`mailcraft_engine::sync_driver::fetch`]), as are the decisions about which messages a command
// needs and which are still to fetch.
#[cfg(test)]
use mailcraft_engine::sync_driver::FETCH_IDLE_MS as IDLE_MS;

/// What the host is asked to fetch ([`crate::Services::graph_fetch`]).
pub use mailcraft_host::fetch::GraphFetchJob;

/// What the host is asked to fetch of an IMAP account ([`crate::Services::imap_fetch`], #653):
/// messages its mail to keep offline left as their headers and preview.
pub struct ImapFetchJob {
    pub request: ImapFetchRequest,
    pub language: mailcraft_i18n::Lang,
    /// The password, or the access token of an account that signs in with OAuth: what its
    /// Send/Receive goes with. Never logged.
    pub secret: mailcraft_model::secret::Secret,
    pub cancel: Arc<AtomicBool>,
}

/// The state of fetching, in the window.
#[derive(Default)]
pub struct Fetching {
    /// The background's batch under way: for which account, under which opening of the mailbox
    /// ([`mailcraft_engine::Session::openings`]), and the answer to come.
    background: Option<(Id, u64, Receiver<GraphFetchResult>)>,
    /// The owner's messages under way: which ones (one, or of a forward of several, #360), under
    /// which opening, what calls it off, and the answer to come.
    now: Option<(Vec<Id>, u64, Arc<AtomicBool>, Receiver<GraphFetchResult>)>,
    /// When `now` was handed over (milliseconds, [`now_ms`]).
    since: f64,
    /// The owner's fetches that were called off (another took their place, or Stop), until each has
    /// ended: its answer is nobody's.
    leaving: Vec<Receiver<GraphFetchResult>>,
    pub(crate) cancel: Arc<AtomicBool>,
    /// For the status bar: how many are fetched of how many, while some aren't.
    pub(crate) progress: String,
    /// What the background brought that isn't taken in yet, under which opening: taken in a few
    /// messages at a time over the next frames ([`MailApp::take_in_leftover`]).
    leftover: Option<(u64, GraphFetchResult)>,
    /// Agents' commands waiting for the message they read ([`agents`]), each fetched on its own.
    pub(crate) agents: Vec<agents::AgentRead>,
    /// Agents' downloads given up on (too slow, or another mailbox opened) that may still be under
    /// way, a request being sent not stopping for its cancel: counted against [`agents::MOST`]
    /// until they end, and what they bring let go of.
    pub(crate) agents_left: Vec<Receiver<GraphFetchResult>>,
    /// The secret a fetch under way signs in with (none for a Microsoft account's): what its server
    /// says is about that one.
    pub(crate) with: std::collections::HashMap<SignInFor, mailcraft_model::secret::Secret>,
    /// And who it signs in as ([`MailApp::signer`]), which the owner may change meanwhile (#1556).
    signers: std::collections::HashMap<SignInFor, Option<String>>,
}

impl Fetching {
    /// Whether anything is being fetched, or a command whose messages came waits to go on.
    pub fn busy(&self) -> bool {
        self.background.is_some() || self.now.is_some() || self.leftover.is_some() || !self.agents.is_empty()
    }

    /// Whether a message is being fetched for the owner: one opened, or for a command.
    pub(crate) fn for_owner(&self) -> bool {
        self.now.is_some()
    }

    /// Whether `message` is being fetched for the owner now.
    pub fn fetching(&self, message: Id) -> bool {
        self.now.as_ref().is_some_and(|(m, ..)| m.contains(&message))
    }

    /// Whether the owner has been waiting for a download long enough to be offered a way to stop it
    /// in the status bar.
    pub(crate) fn long(&self) -> bool {
        self.now.is_some() && now_ms() - self.since >= LONG_MS
    }

    /// Another mailbox took the place of the one these were for: what is under way is called off,
    /// its answers are no longer listened to, and the next mailbox starts afresh. (A command that
    /// waited for one of them knows its own mailbox, and doesn't run in another.)
    pub(crate) fn forget(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some((_, _, cancel, _)) = self.now.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        for a in self.agents.drain(..) {
            self.agents_left.push(a.forget());
        }
        self.background = None;
        self.leftover = None;
        self.with.clear();
        self.signers.clear();
        self.progress.clear();
    }
}

/// How long the owner waits for a download before the status bar offers to stop it.
const LONG_MS: f64 = 2_000.0;

/// Messages of what the background brought that are taken in together.
const FETCH_PART: usize = 10;

/// The next `most` fetched messages of `rest`, taken out of it, with what else it holds (the ones
/// the server didn't have or wouldn't give, its errors): that goes with the first part.
fn next_part(rest: &mut GraphFetchResult, most: usize) -> GraphFetchResult {
    let later = rest.fetched.split_off(most.min(rest.fetched.len()));
    let (account, email, session) = (rest.account, rest.email.clone(), rest.session.clone());
    // (Everything but the fetched messages moves to the part; what stays is who it is for, and the later ones.)
    let part = std::mem::take(rest);
    *rest = GraphFetchResult { account, email, session, fetched: later, ..Default::default() };
    part
}

/// A Graph token of this session for `account` that is still good.
fn access(app: &MailApp, account: Id) -> Option<String> {
    app.graph_tokens.get(&account).filter(|t| t.fresh(mailcraft_time::now())).map(|t| t.access.to_string())
}

/// How messages of an account are fetched now, when they can be: by a host that fetches for its
/// kind, with a Graph token of this session that is still good, or with a JMAP account's secret.
enum Way {
    Graph(String),
    Jmap(String),
    Ews(String),
    Imap(String),
}

impl Way {
    /// The secret it signs in with, but for a Microsoft account's token.
    fn secret(&self) -> Option<mailcraft_model::secret::Secret> {
        match self {
            Way::Graph(_) => None,
            Way::Jmap(secret) | Way::Ews(secret) | Way::Imap(secret) => Some(secret.as_str().into()),
        }
    }
}

/// The secret an IMAP account's fetch goes with (#653): a token of this session that is still
/// good for a while, for an account that signs in with OAuth (none is asked for here: the next
/// Send/Receive signs in), else the password typed this session or remembered.
fn imap_secret(app: &MailApp, account: Id, by: SignInFor) -> Option<String> {
    let a = app.session.mailbox.account(account)?;
    if a.oauth.is_some() {
        return app.tokens.get(&account).filter(|t| t.fresh(mailcraft_time::now() + 60)).map(|t| t.access.to_string());
    }
    app.mail_password(account, by).map(|p| p.to_string())
}

/// Who a look-up of an account signs in as ([`MailApp::signer`]) and with which secret: only while
/// both are the account's does a refusal say something of it (#1556). Never logged.
pub(crate) type SignedInWith = (Option<String>, String);

fn way(app: &MailApp, account: Id, by: SignInFor) -> Option<Way> {
    match app.session.mailbox.account(account)?.kind {
        // (Not with a sign-in its server turned down: the next Send/Receive the owner asks for first.)
        AccountKind::Imap if app.services.imap_fetch.is_some() && !app.jmap_refused.contains(&account) => {
            imap_secret(app, account, by).map(Way::Imap)
        }
        AccountKind::Microsoft if app.services.graph_fetch.is_some() => access(app, account).map(Way::Graph),
        // (Not with a credential its server turned down: the next Send/Receive the owner asks for first.)
        AccountKind::Jmap if app.services.jmap_fetch.is_some() && !app.jmap_refused.contains(&account) => app.jmap_secret(account).map(Way::Jmap),
        AccountKind::Exchange if app.services.ews_fetch.is_some() && !app.jmap_refused.contains(&account) => app.ews_secret(account).map(Way::Ews),
        _ => None,
    }
}

/// Whether the host fetches messages of accounts of this kind.
fn fetched(app: &MailApp, kind: AccountKind) -> bool {
    match kind {
        AccountKind::Microsoft => app.services.graph_fetch.is_some(),
        AccountKind::Jmap => app.services.jmap_fetch.is_some(),
        AccountKind::Exchange => app.services.ews_fetch.is_some(),
        AccountKind::Imap => app.services.imap_fetch.is_some(),
        _ => false,
    }
}

/// Take in messages fetched whole in the background, as the engine takes them in for their
/// account's kind (a JMAP account's are held to sizes first; the owner's are taken in with what
/// waits for them, [`mailcraft_engine::Session::fetch_now_answered`]). A rule's desktop alert for
/// one of them comes once the download is over.
fn take_in(app: &mut MailApp, result: GraphFetchResult) -> Result<Value, mailcraft_engine::CmdError> {
    let account = result.account;
    let said = take_in_fetch(&mut app.session, result);
    if let Ok(said) = &said {
        crate::alerts::downloaded(app, said);
        too_large(app, account, said);
    }
    said
}

/// Messages of `account` found too large to download (#3129): said in the status bar and among the
/// account's Send/Receive problems, once, as the engine names each once.
fn too_large(app: &mut MailApp, account: Id, said: &Value) {
    let lines: Vec<String> =
        said.get("tooLarge").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
    if let Some(first) = lines.first() {
        app.status(first.clone());
        app.keep_sync_problems(account, &lines);
    }
}

impl MailApp {
    /// A command that needs its message whole waits for it to be fetched, and then runs. What is
    /// fetched, and for what the command waits, is the engine's to say
    /// ([`mailcraft_engine::Session::fetch_first_plan`]); this hands the host the fetch.
    pub(crate) fn fetch_first(&mut self, id: &str, params: &Value) -> Option<Result<Value, String>> {
        let plan = match self.session.fetch_first_plan(id, params) {
            Ok(plan) => plan?,
            Err(e) => return Some(Err(self.kept(e))),
        };
        if !self.fetch_now(plan.account, &plan.messages) {
            if self.jmap_refused.contains(&plan.account) {
                return Some(Err(tl!("The server turned down the sign-in for this account. Use Send/Receive to sign in again.").to_string()));
            }
            // Of several, the one that can't come is named, as the engine names it.
            if let Some(e) = self.session.fetch_unavailable(&plan) {
                return Some(Err(self.kept(e)));
            }
            return Some(Err(tl!("This message isn't on this computer yet. It will download when you're online.").to_string()));
        }
        let first = plan.first;
        let note = self.session.fetch_waiting(plan);
        self.fetch_driven = self.driven;
        self.fetch_agents = self.driven && self.agents_input;
        self.status(match note {
            FirstNote::ForwardCalledOff => {
                tl!("The forward of several messages that was waiting was called off: another download took its place.")
            }
            FirstNote::HeldCalledOff => tl!("What was waiting for the form to be closed was called off: another download took its place."),
            FirstNote::Several => tl!("Downloading the messages first…"),
            FirstNote::One => tl!("Downloading the message first…"),
        });
        Some(Ok(json!({"pending": "download", "message": first})))
    }

    /// Run the command that waited, whose messages came: at once, or, while a form with changes
    /// that aren't saved is open, once it is closed ([`MailApp::run_held`]): what it asks (Unsaved
    /// Message, a confirmation) would take the form's place, and what was typed in it with it
    /// (#513). An agent's waits too while an agent may only read ([`crate::agent_gate::held`]).
    fn run_waited(&mut self, waiting: Waiting) {
        if matches!(&self.dialog, Some(crate::dialogs::Dialog::Form(form)) if form.changed()) || (self.fetch_agents && crate::agent_gate::held(self))
        {
            self.session.fetch_hold(waiting);
            return;
        }
        let Waiting { command, params, tried, .. } = waiting;
        self.session.fetch_running(tried);
        let was = std::mem::replace(&mut self.driven, self.fetch_driven);
        let _ = self.run(&command, params);
        self.driven = was;
        self.session.fetch_ran();
    }

    /// The command that waited for a form to be closed goes on, in the mailbox it was asked of.
    fn run_held(&mut self) {
        if let Some(waiting) = self.session.fetch_take_held() {
            self.run_waited(waiting);
        }
    }

    /// Whether `message`, the one the reading pane shows, is fetched once the batch under way has
    /// come: a forward's can take a while.
    pub(crate) fn opened_after_batch(&self, message: Id) -> bool {
        self.session.fetch_after_batch(message, self.opened_message_waits())
    }

    /// Whether a message opened now waits for the owner's fetch under way. One that was itself only
    /// opened gives way to it, as it does to a reply, but not while it is open in a window of its own
    /// (it is still being looked at, and nothing would ask for it again), nor while one called off
    /// before hasn't ended yet: going down the list with the arrow keys must not leave a connection
    /// behind for every message on the way.
    fn opened_message_waits(&self) -> bool {
        self.fetching.now.as_ref().is_some_and(|(messages, ..)| {
            !self.session.fetch_gives_way(messages)
                || !self.fetching.leaving.is_empty()
                || messages.iter().any(|m| self.windows.of_message(*m).is_some())
        })
    }

    /// The engine's refusal `e`, kept to be said in the interface language ([`MailApp::run`]).
    fn kept(&mut self, e: mailcraft_engine::CmdError) -> String {
        let said = e.to_string();
        self.last_error = Some(e);
        said
    }

    /// Fetch `messages` of `account` at once, ahead of the background. Whether they could be
    /// asked for.
    fn fetch_now(&mut self, account: Id, messages: &[Id]) -> bool {
        if messages.iter().all(|m| self.fetching.fetching(*m)) {
            return true;
        }
        let Some(way) = way(self, account, SignInFor::Owner) else {
            self.session.driver.fetch.offline = true;
            return false;
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let with = way.secret();
        let Some(answer) = self.hand_over(account, way, messages, 1, cancel.clone()) else { return false };
        self.fetch_begins(account, SignInFor::Owner, with);
        // What these take the place of is called off: nobody waits for it now. The message open
        // in the reading pane, if it was of it, is asked for again once these are here.
        self.fetching.since = now_ms();
        if let Some((before, _, called_off, answer)) = self.fetching.now.replace((messages.to_vec(), self.session.openings(), cancel, answer)) {
            called_off.store(true, Ordering::Relaxed);
            self.fetching.leaving.push(answer);
            self.session.fetch_replaced(&before, messages);
        }
        true
    }

    /// A fetch of `account` for `by` begins, that signs in `with` this.
    fn fetch_begins(&mut self, account: Id, by: SignInFor, with: Option<mailcraft_model::secret::Secret>) {
        self.session.sign_in_begins(account, by);
        let signer = self.signer(self.ews_credential_account(account));
        self.fetching.signers.insert(by, signer);
        match with {
            Some(with) => self.fetching.with.insert(by, with),
            None => self.fetching.with.remove(&by),
        };
    }

    /// Hand the host a fetch of `account`'s messages: `messages` alone, or, when there are none,
    /// the next `most` in the background. `None` when there is nothing to fetch.
    fn hand_over(&self, account: Id, way: Way, messages: &[Id], most: usize, cancel: Arc<AtomicBool>) -> Option<Receiver<GraphFetchResult>> {
        // Working offline, nothing is fetched: what is here is shown.
        if self.offline() {
            return None;
        }
        match way {
            Way::Graph(access) => {
                let fetch = self.services.graph_fetch.as_ref()?;
                let request = asked(messages, |m| graph_mail::graph_fetch_request(&self.session, account, m, most).ok(), |r| &mut r.ids)?;
                Some(fetch(GraphFetchJob { request, access, cancel }))
            }
            Way::Jmap(secret) => {
                let fetch = self.services.jmap_fetch.as_ref()?;
                let request = asked(messages, |m| jmap_mail::jmap_fetch_request(&self.session, account, m, most).ok(), |r| &mut r.ids)?;
                Some(fetch(JmapFetchJob { request, secret: secret.into(), cancel }))
            }
            Way::Ews(secret) => {
                let fetch = self.services.ews_fetch.as_ref()?;
                let request = asked(messages, |m| ews_mail::ews_fetch_request(&self.session, account, m, most).ok(), |r| &mut r.ids)?;
                Some(fetch(EwsFetchJob { request, secret: secret.into(), cancel }))
            }
            Way::Imap(secret) => {
                let fetch = self.services.imap_fetch.as_ref()?;
                let request = asked(messages, |m| imap_fetch::imap_fetch_request(&self.session, account, m, most).ok(), |r| &mut r.ids)?;
                Some(fetch(ImapFetchJob { request, language: self.session.interface_language, secret: secret.into(), cancel }))
            }
        }
    }

    /// Whether a message of `account` that is only selected waits to be downloaded, because the sign-in does.
    pub(crate) fn shown_waits_for_sign_in(&self, account: Id) -> bool {
        self.session.mailbox.account(account).is_some_and(|a| a.kind == AccountKind::Imap) && !self.session.may_sign_in(account, SignInFor::Opened)
    }

    /// Each frame: take in what came, fetch what the owner opened, and keep the background going.
    /// (Public for a host's tests, which have no window.)
    pub fn drive_fetch(&mut self) {
        let started = mailcraft_time::Stopwatch::start();
        self.run_held();
        self.poll_fetch_now();
        self.poll_fetch_background();
        self.fetching.leaving.retain(|answer| matches!(answer.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)));
        let host_fetches = |kind| self.fetched_kind(kind);
        if self.session.fetch_accounts(host_fetches).is_empty() {
            return;
        }
        // The message the reading pane shows, at once. (Moving through the list isn't the owner asking
        // for a sign-in: while that waits, the message says why it isn't here, and comes after.)
        if let Some((account, m)) = self.session.fetch_shown(self.opened_message_waits()) {
            if self.shown_waits_for_sign_in(account) {
                self.session.driver.fetch.opened = None;
            } else {
                self.fetch_now(account, &[m]);
            }
        }
        // The background, a few at a time. (None while the copy before a switch to Graph is written:
        // each would put it out of date, #3335. What the owner opens comes all the same.)
        let now = now_ms();
        if self.graph_switch_copy.is_some()
            || self.fetching.background.is_some()
            || self.fetching.leftover.is_some()
            || !self.session.fetch_background_due(now)
        {
            return;
        }
        // A frame that has spent its time on what came starts the next batch in the next one (the
        // request is made by a walk over every message of the mailbox).
        if started.so_far() >= crate::SYNC_FRAME_BUDGET {
            if let Some(ctx) = &self.ctx {
                ctx.request_repaint();
            }
            return;
        }
        for account in self.session.fetch_background_accounts(|kind| self.fetched_kind(kind), now) {
            let Some(way) = way(self, account, SignInFor::Background) else { continue };
            let cancel = Arc::new(AtomicBool::new(false));
            // An IMAP request signs in once for all it brings: more at a time, so that a long
            // window isn't thousands of sign-ins (#653). What it brings is capped by size too.
            let most = if matches!(way, Way::Imap(_)) {
                IMAP_BATCH
            } else if matches!(way, Way::Ews(_)) {
                EWS_BATCH
            } else {
                BATCH
            };
            let with = way.secret();
            let Some(answer) = self.hand_over(account, way, &[], most, cancel.clone()) else { continue };
            self.fetch_begins(account, SignInFor::Background, with);
            self.fetching.cancel = cancel;
            self.fetching.background = Some((account, self.session.openings(), answer));
            return;
        }
        self.session.driver.fetch.found_nothing(now_ms());
        self.fetching.progress.clear();
    }

    /// Whether the host fetches messages of accounts of this kind.
    fn fetched_kind(&self, kind: AccountKind) -> bool {
        fetched(self, kind)
    }

    fn poll_fetch_now(&mut self) {
        let Some((_, opening, _, rx)) = &self.fetching.now else { return };
        let opening = *opening;
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => GraphFetchResult { offline: true, ..Default::default() },
        };
        let account = result.account;
        let messages = self.fetching.now.take().map(|(messages, ..)| messages).unwrap_or_default();
        self.fetch_sign_in_refused(&result, SignInFor::Owner);
        // What came is taken in, and what the command that waits does next is the engine's to say.
        let answered = self.session.fetch_now_answered(&messages, opening, result);
        if let Some(said) = answered.refused {
            self.status(said);
        }
        // A rule's desktop alert for one of them comes once the download is over.
        if let Some(said) = &answered.taken {
            crate::alerts::downloaded(self, said);
            too_large(self, account, said);
        }
        match answered.next {
            NowNext::Nothing => {}
            NowNext::Run(waiting) => self.run_waited(waiting),
            NowNext::Stopped { command, error } => {
                let said = self.kept(error);
                self.say_refused(&command, &said);
            }
            NowNext::Note(NowNote::Why(why)) => self.status(why),
            NowNext::Note(NowNote::NotSent) => self.status(tl!("The server didn't send the messages. Try again in a few minutes.")),
            NowNext::Note(NowNote::NotHere) => self.status(tl!("This message isn't on this computer yet. It will download when you're online.")),
        }
    }

    fn poll_fetch_background(&mut self) {
        // What came in an earlier frame and wasn't all taken in goes first.
        if self.fetching.leftover.is_some() {
            return self.take_in_leftover();
        }
        let Some((account, opening, rx)) = &self.fetching.background else { return };
        let (account, opening) = (*account, *opening);
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => GraphFetchResult { account, offline: true, ..Default::default() },
        };
        self.fetching.background = None;
        // Asked for in a mailbox that another has taken the place of: it is nobody's here.
        if opening != self.session.openings() {
            return;
        }
        self.fetch_sign_in_refused(&result, SignInFor::Background);
        // (Stopped by the owner, it is no server's doing: nothing to wait out.)
        let paused = self.session.sync_progress.full_paused;
        if let Some(stopped) = self.session.driver.fetch.background_came(account, paused, &result, now_ms()) {
            // Said once, when it first stops, not every time it tries again.
            if stopped.first {
                let why = result.errors.first().map_or("no answer", String::as_str);
                log::warn!(
                    "graph fetch, account {account}: the background download stopped ({why}); it tries again in {} s",
                    (stopped.wait_ms / 1_000.0) as u64
                );
            }
        }
        self.fetching.leftover = Some((opening, result));
        self.take_in_leftover();
    }

    /// Take in what the background brought, a few messages at a time for as long as a frame can
    /// spare ([`crate::SYNC_FRAME_BUDGET`], at least one part), the rest in the next frames: a
    /// batch of a hundred Exchange messages read in one frame is a window that stops for most of
    /// a second.
    fn take_in_leftover(&mut self) {
        let started = mailcraft_time::Stopwatch::start();
        loop {
            let Some((opening, rest)) = &mut self.fetching.leftover else { return };
            // The mailbox of another opening: what is left is nobody's here.
            if *opening != self.session.openings() {
                self.fetching.leftover = None;
                return;
            }
            let part = next_part(rest, FETCH_PART);
            let done = rest.fetched.is_empty();
            if done {
                self.fetching.leftover = None;
            }
            match take_in(self, part) {
                Ok(said) => self.show_fetch_progress(&said),
                Err(e) => {
                    self.fetching.leftover = None;
                    self.status(e.to_string());
                    return;
                }
            }
            if done {
                return;
            }
            if started.so_far() >= crate::SYNC_FRAME_BUDGET {
                if let Some(ctx) = &self.ctx {
                    ctx.request_repaint();
                }
                return;
            }
        }
    }

    /// The status bar's words on how far the background has got, from what a part taken in said.
    fn show_fetch_progress(&mut self, said: &Value) {
        let progress = FetchProgress::of(said);
        let (done, all, large) = (progress.done, progress.all, progress.large);
        self.fetching.progress = match (progress.background(), large) {
            (0, 0) => String::new(),
            (0, large) => crate::i18n::fmt(tl!("{large} large messages download when opened"), &[("large", &large.to_string())]),
            (_, 0) => crate::i18n::fmt(tl!("Downloading {done} of {all}"), &[("done", &done.to_string()), ("all", &all.to_string())]),
            (_, large) => crate::i18n::fmt(
                tl!("Downloading {done} of {all} · {large} large messages download when opened"),
                &[("done", &done.to_string()), ("all", &all.to_string()), ("large", &large.to_string())],
            ),
        };
    }

    /// The server turned the sign-in of a download for `by` down: no round by itself asks it again
    /// this session, the secret that was refused is let go and what the system remembered of it
    /// too, and the next Send/Receive the owner asks for signs in anew. For an Exchange or JMAP account as after a Send/Receive, unless the owner has
    /// given another secret meanwhile; a credential the host holds is left to the host, which renews
    /// it in its next run. An IMAP account that signs in with OAuth is only left without its access
    /// token, which the next round renews through its refresh token.
    pub(crate) fn fetch_sign_in_refused(&mut self, result: &GraphFetchResult, by: SignInFor) {
        let with = self.fetching.with.remove(&by);
        let signer = self.fetching.signers.remove(&by).flatten();
        let account = result.account;
        let Some(a) = self.session.mailbox.account(account) else { return };
        match a.kind {
            AccountKind::Imap => {}
            AccountKind::Exchange => {
                if let Some(used) = with.filter(|_| result.auth_refused) {
                    self.ews_password_refused_with(account, &(signer, used.to_string()));
                }
                return;
            }
            AccountKind::Jmap => {
                if let Some(used) = with.filter(|used| result.auth_refused && !used.is_empty())
                    && self.jmap_secret(account).is_some_and(|held| held == *used)
                    && self.signer(account) == signer
                {
                    self.jmap_secret_refused(account, Some(&used));
                }
                return;
            }
            _ => return,
        }
        let password = a.oauth.is_none();
        // (After a no that doesn't call it wrong the password is kept, and shown again later.)
        self.session.note_download(account, by, result);
        if !result.auth_refused {
            // Something came down: the server took the sign-in, which is the account's still (#1556).
            // (One that came to nothing, or was called off, may never have got that far.)
            let current = if password {
                self.session.still_so(account, by, false) && with.is_some_and(|with| self.passwords.get(&account).is_none_or(|now| **now == *with))
            } else {
                with.zip(self.tokens.get(&account)).is_some_and(|(with, tokens)| *with == *tokens.access)
            };
            if current && !result.fetched.is_empty() && !self.outgoing_password_wanting(account) {
                self.note_sign_in_needed(account, false);
            }
            return;
        }
        if !password {
            // (Only the token it went with: one renewed meanwhile is another.)
            if let Some(tokens) = self.tokens.get_mut(&account)
                && with.is_some_and(|with| *with == *tokens.access)
            {
                tokens.access.clear();
            }
            return;
        }
        // (A refusal by a server the owner has named another in place of says nothing of this one.)
        if !self.session.same_sign_in_server(account, by, false) {
            return;
        }
        // (One to a password the owner has typed another in place of costs the new one nothing.)
        if let Some(with) = with {
            self.forget_wrong_password(account, false, &with);
        }
        if !self.passwords.contains_key(&account) {
            // Said until a sign-in goes through, as when a run is turned down (#1556): with the
            // password gone, no round by itself comes to say it.
            self.note_sign_in_needed(account, true);
            self.jmap_refused.insert(account);
        }
    }

    /// Cancel: the background stops after the message in hand (at once where the host calls the
    /// exchange under way off, as the browser's does, and the desktop's for an Exchange server's
    /// message), until the next Send/Receive. A message being downloaded because it was opened, or
    /// for a command, is given up on too, and the command that waits for it is called off.
    pub(crate) fn pause_fetch(&mut self) {
        self.session.sync_progress.full_paused = true;
        self.fetching.cancel.store(true, Ordering::Relaxed);
        if let Some((messages, _, cancel, answer)) = self.fetching.now.take() {
            cancel.store(true, Ordering::Relaxed);
            self.fetching.leaving.push(answer);
            // (What it signed in with isn't kept: nobody hears of it any more.)
            self.fetching.with.remove(&SignInFor::Owner);
            if self.session.fetch_stopped(&messages) {
                self.status(tl!("The download was stopped, and what was waiting for it was called off."));
            }
        }
        // (Send/Receive Progress says how far they had got.)
        self.session.sync_progress.count_all_full(&self.session.mailbox, self.session.now());
    }

    /// A Send/Receive started: the background may go on.
    pub(crate) fn resume_fetch(&mut self) {
        self.session.sync_progress.full_paused = false;
        self.session.driver.fetch.resume();
        self.session.fetch_resumed();
    }
}

/// The engine's request for `messages` alone (the first one's, with the others' ids in it too), or
/// with none, for the background's next. `None` when there is nothing in it to fetch.
fn asked<R>(messages: &[Id], request: impl Fn(Option<Id>) -> Option<R>, ids: fn(&mut R) -> &mut Vec<String>) -> Option<R> {
    let mut all = request(messages.first().copied())?;
    for m in messages.iter().skip(1) {
        let mut more = request(Some(*m))?;
        ids(&mut all).append(ids(&mut more));
    }
    if ids(&mut all).is_empty() { None } else { Some(all) }
}

pub(crate) mod agents;

#[cfg(test)]
mod agents_tests;

#[cfg(test)]
mod ews_round_tests;

#[cfg(test)]
mod ews_too_large_tests;

#[cfg(test)]
mod forward_several_tests;

#[cfg(test)]
mod imap_tests;

#[cfg(test)]
mod let_go_tests;

#[cfg(test)]
mod refused_tests;

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};

    use mailcraft_engine::Session;
    use mailcraft_model::sync::{GraphFetchResult, ServerMessage, Tokens};
    use mailcraft_model::{FolderKind, Message};

    use super::*;
    use crate::Services;

    type Jobs = Arc<Mutex<Vec<(GraphFetchJob, mpsc::Sender<GraphFetchResult>)>>>;

    /// A window with two Microsoft accounts, each with `n` messages to fetch, and a host that
    /// keeps every job for the test to answer.
    fn window(n: i64) -> (MailApp, [Id; 2], Jobs) {
        let mut app = MailApp::new(Session::empty(), Services::default());
        app.autosave = false;
        let mut accounts = [0; 2];
        for (k, address) in ["one@example.org", "two@example.org"].iter().enumerate() {
            let account = app.execute("account.add", json!({"email": address, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
            let inbox = app.session.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
            for m in 0..n {
                let server = ServerMessage { id: format!("AA{k}M{m}"), folder: "inbox".into(), ..Default::default() };
                let message =
                    Message { account, folder: inbox, received: 1_800_000_000 - m, unfetched: true, server: Some(server), ..Default::default() };
                app.session.mailbox.add_message(message).unwrap();
            }
            let tokens = Tokens { access: "stand-in".into(), refresh: "r".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() };
            app.seed_graph_token(account, tokens);
            accounts[k] = account;
        }
        let jobs: Jobs = Default::default();
        let kept = jobs.clone();
        app.services.graph_fetch = Some(Box::new(move |job: GraphFetchJob| {
            let (tx, rx) = mpsc::channel();
            kept.lock().unwrap().push((job, tx));
            rx
        }));
        (app, accounts, jobs)
    }

    /// The first three messages of every job refused, as a server that won't convert them says.
    fn refuse_three(jobs: &Jobs) -> Vec<Id> {
        let pending: Vec<_> = std::mem::take(&mut *jobs.lock().unwrap());
        let mut whose = Vec::new();
        for (job, tx) in pending {
            whose.push(job.request.account);
            let failed = job.request.ids.iter().take(3).cloned().collect();
            let errors = vec!["Couldn't download the messages from Microsoft: Microsoft Graph answered with status 400 (ErrorInvalidRequest)".into()];
            tx.send(GraphFetchResult { account: job.request.account, email: job.request.email.clone(), failed, errors, ..Default::default() })
                .unwrap();
        }
        whose
    }

    #[test]
    fn an_account_whose_messages_are_refused_waits_longer_each_time_and_the_others_go_on() {
        let (mut app, [one, two], jobs) = window(20);
        app.drive_fetch();
        assert_eq!(refuse_three(&jobs), [one]);
        // Taken in: the next frame asks for the other account, not the same one again.
        app.drive_fetch();
        app.drive_fetch();
        assert_eq!(refuse_three(&jobs), [two]);
        // Both wait now.
        for _ in 0..3 {
            app.drive_fetch();
        }
        assert!(jobs.lock().unwrap().is_empty());
        let (times, until) = app.session.driver.fetch.stuck[&one];
        assert_eq!(times, 1);
        assert!(until >= now_ms() + IDLE_MS * 0.9, "the first wait is the usual one");
        // Its wait over, the account is asked again: without the messages refused, and when it
        // stops again it waits twice as long.
        app.session.driver.fetch.stuck.get_mut(&one).unwrap().1 = 0.0;
        app.session.driver.fetch.idle_until = 0.0;
        app.drive_fetch();
        let asked = jobs.lock().unwrap().first().map(|(job, _)| (job.request.account, job.request.ids.clone())).unwrap();
        assert_eq!(asked.0, one);
        assert!(asked.1.iter().all(|id| !["AA0M0", "AA0M1", "AA0M2"].contains(&id.as_str())), "{:?}", asked.1);
        refuse_three(&jobs);
        app.drive_fetch();
        let (times, until) = app.session.driver.fetch.stuck[&one];
        assert_eq!(times, 2);
        assert!(until >= now_ms() + IDLE_MS * 1.9);
        // A Send/Receive starts the waits afresh.
        app.resume_fetch();
        assert!(app.session.driver.fetch.stuck.is_empty());
    }
}
