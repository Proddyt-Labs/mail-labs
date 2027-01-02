// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A job's renewed tokens are kept only for the sign-in it was started with (GHSA-m8gv-9w82-whgj).
//!
//! Every [`JobKind`] says whether its answer brings tokens back ([`brings`], exhaustive: a new kind
//! doesn't compile until it says so), and each that does has a row: it starts for a Microsoft
//! account (a shared mailbox's job, with its owner's sign-in), the owner changes how the account
//! signs in while it runs ([`Change`]), and its answer comes with a renewed refresh token. Nothing
//! of it is remembered or kept in memory. The same row with the account left as it was keeps the
//! renewed token, as always. And every place in the source that keeps a token is listed with what
//! guards it ([`KEEPERS`]): one that isn't fails. Hosts are fakes that keep every job for the test
//! to answer; every address is invented.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc};

use mailcraft_engine::Session;
use mailcraft_model::remote::EventsDownload;
use mailcraft_model::remote_rules::RulesDownload;
use mailcraft_model::remote_tasks::TasksDownload;
use mailcraft_model::sync::{FolderListing, GraphFolder, GraphMailResult, MessagePage, SyncRequest, SyncResult, Tokens};
use mailcraft_model::{FolderKind, Id, Mailbox};
use serde_json::json;

use crate::auto_replies::{AutoRepliesJob, AutoRepliesResult};
use crate::category_sync::{CategoriesJob, CategoriesResult};
use crate::jobs::JobKind;
use crate::rule_sync::{RulesJob, RulesResult};
use crate::task_sync::{TasksJob, TasksResult};
use crate::{CalendarCheckRequest, CalendarCheckResult, FreeBusyRequest, FreeBusyResult, GraphRequest, GraphResult, MailApp, SecretStore, Services};

const NOW: i64 = 1_791_993_600;
const OWNER: &str = "noor@example.org";
/// The refresh token the job renewed: the Microsoft sign-in's.
const RENEWED: &str = "renewed-microsoft-refresh";
const RENEWED_ACCESS: &str = "renewed-microsoft-access";

type Kept<R, A> = Arc<Mutex<Vec<(R, mpsc::Sender<A>)>>>;

#[derive(Clone, Default)]
struct Hosts {
    sync: Kept<SyncRequest, SyncResult>,
    graph: Kept<GraphRequest, GraphResult>,
    tasks: Kept<TasksJob, TasksResult>,
    rules: Kept<RulesJob, RulesResult>,
    categories: Kept<CategoriesJob, CategoriesResult>,
    replies: Kept<AutoRepliesJob, AutoRepliesResult>,
    free_busy: Kept<FreeBusyRequest, FreeBusyResult>,
    check: Kept<CalendarCheckRequest, CalendarCheckResult>,
}

/// The first job the host was handed (the one started before the edit).
fn first<R, A>(kept: &Kept<R, A>) -> (R, mpsc::Sender<A>) {
    let mut all = kept.lock().unwrap();
    assert!(!all.is_empty(), "the host was handed a job");
    all.remove(0)
}

macro_rules! keep {
    ($slot:expr, $kept:expr) => {{
        let kept = $kept.clone();
        $slot = Some(Box::new(move |request| {
            let (tx, rx) = mpsc::channel();
            kept.lock().unwrap().push((request, tx));
            rx
        }));
    }};
}

/// The system's credential store.
#[derive(Clone, Default)]
struct Store(Arc<Mutex<HashMap<String, String>>>);

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.0.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.0.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }
}

impl Store {
    fn holds(&self, secret: &str) -> bool {
        self.0.lock().unwrap().values().any(|s| s == secret)
    }
}

fn tokens(access: &str, refresh: &str) -> Tokens {
    Tokens { access: access.into(), refresh: refresh.into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() }
}

/// A Microsoft account signed in this session, with a shared mailbox, every host keeping its jobs.
fn window() -> (MailApp, Id, Id, Hosts, Store) {
    let mut app = MailApp::new(Session::at(Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.ui.remember_sign_in = true;
    let store = Store::default();
    app.services.secrets = Some(Arc::new(store.clone()));
    let hosts = Hosts::default();
    keep!(app.services.sync, hosts.sync);
    keep!(app.services.graph, hosts.graph);
    keep!(app.services.graph_tasks, hosts.tasks);
    keep!(app.services.graph_rules, hosts.rules);
    keep!(app.services.graph_categories, hosts.categories);
    keep!(app.services.graph_auto_replies, hosts.replies);
    keep!(app.services.free_busy, hosts.free_busy);
    keep!(app.services.check_calendar, hosts.check);
    // (A sign-in asked for after the edit goes nowhere: its request is looked at below.)
    app.services.sign_in = Some(Box::new(|_| mpsc::channel().1));
    let owner = app.execute("account.add", json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let shared =
        app.execute("account.addSharedMailbox", json!({"account": owner, "address": "support@example.org"})).unwrap()["id"].as_u64().unwrap();
    for (account, email) in [(owner, OWNER), (shared, "support@example.org")] {
        seed_inbox(&mut app, account, email);
    }
    app.tokens.insert(owner, tokens("own-access", "ref-1"));
    app.graph_tokens.insert(owner, tokens("own-access", "ref-1"));
    (app, owner, shared, hosts, store)
}

/// Give `account` an Inbox known to the server, with a delta link.
fn seed_inbox(app: &mut MailApp, account: Id, email: &str) {
    let folders = vec![GraphFolder { id: format!("in-{account}"), name: "Inbox".into(), kind: FolderKind::Inbox, ..Default::default() }];
    let link = format!("https://graph.microsoft.com/v1.0/me/mailFolders/in-{account}/messages/delta?$deltatoken=one");
    let pages = vec![MessagePage { folder: format!("in-{account}"), link, caught_up: true, ..Default::default() }];
    let seed =
        GraphMailResult { account, email: email.into(), listing: Some(FolderListing { folders, complete: true }), pages, ..Default::default() };
    mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut app.session, seed).unwrap();
}

/// What the owner changes of the account's sign-in while a job runs.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    /// Nothing: the account signs in as it did.
    Nothing,
    /// An own identity provider instead of Microsoft.
    OwnProvider,
    /// Another application registered with Microsoft: the account stays a Microsoft account, and
    /// its refresh token's name in the credential store stays the same, so nothing but the
    /// comparison of the sign-ins tells the answer is an older one's.
    Client,
    /// Another Microsoft directory: likewise.
    Tenant,
}

impl Change {
    const EVERY: [Change; 3] = [Change::OwnProvider, Change::Client, Change::Tenant];

    fn make(self, app: &mut MailApp, owner: Id) {
        let edit = match self {
            Change::Nothing => return,
            Change::OwnProvider => json!({
                "id": owner, "kind": "imap",
                "incoming": {"host": "imap.provider.example", "port": 993}, "outgoing": {"host": "smtp.provider.example", "port": 465},
                "auth": "oauth2", "provider": "custom", "clientId": "provider-client",
                "issuer": "https://idp.provider.example", "authorizeUrl": "https://idp.provider.example/authorize",
                "tokenUrl": "https://idp.provider.example/token"
            }),
            Change::Client => json!({"id": owner, "clientId": "another-client"}),
            Change::Tenant => json!({"id": owner, "tenant": "another-tenant"}),
        };
        let kind = app.session.mailbox.account(owner).unwrap().kind;
        app.execute("account.edit", edit).unwrap();
        let now = app.session.mailbox.account(owner).unwrap().kind;
        assert_eq!(now == kind, self != Change::OwnProvider, "{self:?}: whether it is still a Microsoft account");
        assert!(!app.tokens.contains_key(&owner) && !app.graph_tokens.contains_key(&owner), "{self:?}: the edit forgets the old sign-in");
    }
}

/// Whether a kind of job's answer brings tokens back.
enum Brings {
    Tokens,
    /// It doesn't, or they are judged elsewhere: why.
    Nothing(#[allow(dead_code)] &'static str),
}

/// (No wildcard here: a new kind of job is to be thought about.)
fn brings(kind: JobKind) -> Brings {
    match kind {
        JobKind::Graph
        | JobKind::Inbox
        | JobKind::Shared
        | JobKind::Calendar
        | JobKind::CalendarCheck
        | JobKind::FreeBusy
        | JobKind::Tasks
        | JobKind::Rules
        | JobKind::Categories
        | JobKind::AutoReplies => Brings::Tokens,
        JobKind::Imap => Brings::Nothing("its token is renewed before it, by a sign-in (`poll_sign_in`)"),
        JobKind::Ews => Brings::Nothing("it goes with a password"),
        JobKind::Jmap => Brings::Nothing("it goes with a password or a fixed bearer token"),
        JobKind::SignIn => Brings::Nothing("it holds the account as it was, and `poll_sign_in` compares"),
        JobKind::AccountSetup => Brings::Nothing("its account is only being made: there is no older sign-in"),
        JobKind::AdminConsent => Brings::Nothing("it answers yes or no; a sign-in of its own follows"),
    }
}

fn token_kinds() -> impl Iterator<Item = JobKind> {
    JobKind::ALL.iter().copied().filter(|kind| matches!(brings(*kind), Brings::Tokens))
}

/// A calendar of `account`'s server, for asking about other people's time.
fn free_busy_calendar(app: &mut MailApp, account: Id) -> Id {
    mailcraft_engine::cmd::remote::ensure_shared_calendars(&mut app.session);
    let mb = &mut app.session.mailbox;
    if let Some(c) = mb.calendars.iter().find(|c| c.origin.account == account) {
        return c.id;
    }
    let id = mb.calendars.iter().map(|c| c.id).chain(mb.messages.keys().copied()).max().unwrap_or(0) + 1_000;
    let calendar = mailcraft_model::Calendar {
        id,
        name: "Calendar".into(),
        visible: true,
        origin: mailcraft_model::remote::Origin { account, ..Default::default() },
        ..Default::default()
    };
    mb.calendars.push(calendar);
    app.session.mailbox_changed();
    id
}

/// Start a job of `kind`, make the owner's `change`, then let its answer in (with the renewed
/// tokens). Whether the window kept them: in the credential store, in memory.
fn row(kind: JobKind, change: Change) -> (bool, bool) {
    let (mut app, owner, shared, hosts, store) = window();
    let calendar = if kind == JobKind::FreeBusy { free_busy_calendar(&mut app, owner) } else { 0 };
    if kind == JobKind::Categories {
        // (Its list was read once: the next job keeps it in step.)
        let categories = vec![mailcraft_model::Category { name: "Red category".into(), color: mailcraft_model::outlook_colors::OUTLOOK_COLORS[0] }];
        let download = mailcraft_model::remote::CategoriesDownload { account: owner, email: OWNER.into(), categories, complete: true };
        mailcraft_engine::cmd::remote::apply_categories(&mut app.session, &download).unwrap();
    }
    match kind {
        JobKind::Graph => assert_eq!(app.run("ui.sync", json!({"account": owner})).unwrap()["started"], true),
        JobKind::Inbox => assert!(app.start_inbox_pass(owner, true, true).is_some()),
        JobKind::Shared => assert_eq!(app.run("ui.sync", json!({"account": shared})).unwrap()["started"], true),
        JobKind::Calendar => assert!(app.calendar_tick_at(true, crate::now_ms())),
        JobKind::CalendarCheck => {
            app.execute("ui.checkCalendar", json!({"account": owner, "confirmed": true})).unwrap();
        }
        JobKind::FreeBusy => {
            let day = mailcraft_time::Date::new(2026, 10, 14).unwrap();
            assert!(app.free_busy_at(calendar, &["kit@example.net".to_string()], day, crate::now_ms()).pending);
        }
        JobKind::Tasks => assert!(app.tasks_tick_at(0.0)),
        JobKind::Rules => assert!(app.rules_tick_at(0.0)),
        JobKind::Categories => assert!(app.categories_tick_at(0.0)),
        JobKind::AutoReplies => assert!(app.auto_replies_tick_at(0.0)),
        JobKind::Imap | JobKind::Ews | JobKind::Jmap | JobKind::SignIn | JobKind::AccountSetup | JobKind::AdminConsent => {
            panic!("{kind:?} brings no tokens: it has no row")
        }
    }
    assert!(app.job_running(kind), "{kind:?}: the job is under way");
    change.make(&mut app, owner);
    let renewed = Some(tokens(RENEWED_ACCESS, RENEWED));
    match kind {
        JobKind::Graph | JobKind::Inbox | JobKind::Shared => {
            let (mut request, tx) = first(&hosts.graph);
            drop(request.mail_pieces.take());
            tx.send(GraphResult { account: request.account.id, tokens: renewed, ..Default::default() }).unwrap();
            for _ in 0..4 {
                app.poll_graph();
            }
        }
        JobKind::Calendar => {
            let (request, tx) = first(&hosts.graph);
            let (from, to) = request.calendar.unwrap_or((NOW - 86_400, NOW + 86_400));
            let events = EventsDownload { from, to, complete: true, ..Default::default() }.for_account(&request.account);
            tx.send(GraphResult { account: request.account.id, tokens: renewed, events: Some(events), ..Default::default() }).unwrap();
            app.poll_calendar();
        }
        JobKind::CalendarCheck => {
            let (request, tx) = first(&hosts.check);
            tx.send(CalendarCheckResult { account: request.account.id, tokens: renewed, ok: true, ..Default::default() }).unwrap();
            app.poll_calendar_check();
        }
        JobKind::FreeBusy => {
            let (request, tx) = first(&hosts.free_busy);
            tx.send(FreeBusyResult { account: request.account.id, tokens: renewed, ..Default::default() }).unwrap();
            app.poll_free_busy();
        }
        JobKind::Tasks => {
            let (job, tx) = first(&hosts.tasks);
            let download = TasksDownload { account: job.account.id, email: job.account.email.clone(), complete: true, ..Default::default() };
            tx.send(TasksResult { account: job.account.id, tokens: renewed, download: Some(download), ..Default::default() }).unwrap();
            app.poll_tasks();
        }
        JobKind::Rules => {
            let (job, tx) = first(&hosts.rules);
            let download = RulesDownload { account: job.account.id, email: job.account.email.clone(), complete: true, ..Default::default() };
            tx.send(RulesResult { account: job.account.id, tokens: renewed, download: Some(download), ..Default::default() }).unwrap();
            app.poll_rules();
        }
        JobKind::Categories => {
            let (job, tx) = first(&hosts.categories);
            tx.send(CategoriesResult { account: job.account.id, tokens: renewed, ..Default::default() }).unwrap();
            app.poll_categories();
        }
        JobKind::AutoReplies => {
            let (job, tx) = first(&hosts.replies);
            tx.send(AutoRepliesResult { account: job.account.id, tokens: renewed, ..Default::default() }).unwrap();
            app.poll_auto_replies();
        }
        // (Refused above.)
        JobKind::Imap | JobKind::Ews | JobKind::Jmap | JobKind::SignIn | JobKind::AccountSetup | JobKind::AdminConsent => {}
    }
    assert!(!app.job_running(kind), "{kind:?}: the answer was let in");
    let remembered = store.holds(RENEWED);
    let kept = |t: &Tokens| t.refresh == RENEWED || t.access == RENEWED_ACCESS;
    let in_memory = app.tokens.values().chain(app.graph_tokens.values()).chain(app.shared_calendar_tokens.values()).any(kept);
    (remembered, in_memory)
}

#[test]
fn a_jobs_renewed_token_is_not_kept_after_the_sign_in_changed() {
    let mut leaks = Vec::new();
    for kind in token_kinds() {
        for change in Change::EVERY {
            let (remembered, in_memory) = row(kind, change);
            if remembered || in_memory {
                leaks.push(format!("{kind:?} after {change:?} (remembered: {remembered}, in memory: {in_memory})"));
            }
        }
    }
    assert!(leaks.is_empty(), "the old sign-in's renewed token was kept: {leaks:#?}");
}

#[test]
fn a_jobs_renewed_token_is_kept_when_the_sign_in_is_the_same() {
    for kind in token_kinds() {
        assert_eq!(row(kind, Change::Nothing), (true, true), "{kind:?}: the renewed token is remembered and kept for the session, as always");
    }
}

/// What the old sign-in's mailbox says of its automatic replies is not the account's now: neither
/// what a job on its way brings, nor what was read before, nor a change that waits to go.
#[test]
fn automatic_replies_of_the_old_sign_in_are_let_go_of() {
    use mailcraft_model::auto_replies::{AutoReplies, AutoReplyStatus};
    let away = || AutoReplies { status: Some(AutoReplyStatus::AlwaysEnabled), ..Default::default() };
    for change in [Change::Nothing, Change::Client, Change::Tenant] {
        let kept = change == Change::Nothing;
        let (mut app, owner, _, hosts, _) = window();
        // On its way.
        assert!(app.auto_replies_tick_at(0.0));
        change.make(&mut app, owner);
        let (_, tx) = first(&hosts.replies);
        tx.send(AutoRepliesResult { account: owner, setting: Some(away()), ..Default::default() }).unwrap();
        app.poll_auto_replies();
        assert_eq!(app.auto_replies_known(owner).is_some(), kept, "{change:?}: on its way");
        // Read before, and a change that waits for the permission, or for its turn.
        let (mut app, owner, _, hosts, _) = window();
        assert!(app.auto_replies_tick_at(0.0));
        let (_, tx) = first(&hosts.replies);
        tx.send(AutoRepliesResult { account: owner, setting: Some(away()), ..Default::default() }).unwrap();
        app.poll_auto_replies();
        app.session.driver.auto_replies.hold(owner, away());
        app.session.driver.auto_replies.waiting.insert(owner, away());
        change.make(&mut app, owner);
        assert_eq!(app.auto_replies_known(owner).is_some(), kept, "{change:?}: read before");
        let driver = &app.session.driver.auto_replies;
        assert_eq!((driver.held.len(), driver.waiting.len()), if kept { (1, 1) } else { (0, 0) }, "{change:?}: waiting");
    }
}

/// Other people's times as the old sign-in may see them are not shown under the new one.
#[test]
fn free_and_busy_times_of_the_old_sign_in_are_let_go_of() {
    for change in [Change::Nothing, Change::Client, Change::Tenant] {
        let (mut app, owner, _, hosts, _) = window();
        let calendar = free_busy_calendar(&mut app, owner);
        let (day, people) = (mailcraft_time::Date::new(2026, 10, 14).unwrap(), ["kit@example.net".to_string()]);
        let answer = |app: &mut MailApp, at: f64| {
            assert!(app.free_busy_at(calendar, &people, day, at).pending);
            let (_, tx) = first(&hosts.free_busy);
            (tx, FreeBusyResult { account: owner, error: "the old sign-in's words".into(), ..Default::default() })
        };
        let note = |app: &MailApp| app.session.driver.free_busy.known.iter().any(|k| k.error == "the old sign-in's words");
        // On its way.
        let (tx, result) = answer(&mut app, 1.0);
        change.make(&mut app, owner);
        tx.send(result).unwrap();
        app.poll_free_busy();
        assert_eq!(note(&app), change == Change::Nothing, "{change:?}: on its way");
        // Found out before.
        let (mut app, owner, _, hosts, _) = window();
        let calendar = free_busy_calendar(&mut app, owner);
        assert!(app.free_busy_at(calendar, &people, day, 1.0).pending);
        let (_, tx) = first(&hosts.free_busy);
        tx.send(FreeBusyResult { account: owner, error: "the old sign-in's words".into(), ..Default::default() }).unwrap();
        app.poll_free_busy();
        assert!(note(&app));
        change.make(&mut app, owner);
        assert_eq!(note(&app), change == Change::Nothing, "{change:?}: found out before");
    }
}

/// An Inbox check that gave way to a run keeps the sign-in its answer brings later, but only the
/// one it was started with.
#[test]
fn a_check_that_gave_way_keeps_its_token_only_for_its_own_sign_in() {
    for change in [Change::Nothing, Change::OwnProvider, Change::Client, Change::Tenant] {
        let (mut app, owner, _, hosts, store) = window();
        assert!(app.start_inbox_pass(owner, true, true).is_some());
        app.give_up_inbox_check();
        assert!(app.job_running(JobKind::Inbox), "the check that gave way waits for its answer");
        change.make(&mut app, owner);
        let (mut request, tx) = first(&hosts.graph);
        drop(request.mail_pieces.take());
        tx.send(GraphResult { account: owner, tokens: Some(tokens(RENEWED_ACCESS, RENEWED)), ..Default::default() }).unwrap();
        app.inbox_check_tick();
        let same = change == Change::Nothing;
        assert_eq!(store.holds(RENEWED), same, "{change:?}");
        assert_eq!(app.graph_tokens.get(&owner).is_some_and(|t| t.refresh == RENEWED), same, "{change:?}");
    }
}

/// An answer whose token isn't kept is no renewal: a sign-in refused with it is the old one's,
/// waited out by the token it was given, not tried again as if a newer token were at hand. The
/// account's next sign-in, whose token is another, is not held up by it.
#[test]
fn a_token_that_is_let_go_of_counts_as_no_renewal() {
    use mailcraft_engine::sync_driver::{Permission, RepliesTrouble, fingerprint};
    let old = fingerprint("ref-1");
    for (change, over) in [(Change::Nothing, false), (Change::Client, true)] {
        let (mut app, owner, _, hosts, _) = window();
        assert!(app.rules_tick_at(0.0));
        change.make(&mut app, owner);
        let (_, tx) = first(&hosts.rules);
        let renewed = Some(tokens(RENEWED_ACCESS, RENEWED));
        tx.send(RulesResult { account: owner, tokens: renewed.clone(), sign_in_refused: true, ..Default::default() }).unwrap();
        app.poll_rules();
        let waits = matches!(app.session.driver.rules.perm.get(&owner), Some(Permission::SignInOver(given)) if *given == old);
        assert_eq!(waits, over, "rules, {change:?}");

        let (mut app, owner, _, hosts, _) = window();
        assert!(app.auto_replies_tick_at(0.0));
        change.make(&mut app, owner);
        let (_, tx) = first(&hosts.replies);
        tx.send(AutoRepliesResult { account: owner, tokens: renewed, sign_in_refused: true, ..Default::default() }).unwrap();
        app.poll_auto_replies();
        // (The whole answer is let go of: nothing is said of the sign-in the account has now.)
        let trouble = app.session.driver.auto_replies.trouble.get(&owner);
        assert!(!matches!(trouble, Some(RepliesTrouble::SignInOver(_))), "automatic replies, {change:?}: {trouble:?}");
    }
}

/// A token refused to the old sign-in says nothing of the one the account has now.
#[test]
fn a_refusal_of_the_old_sign_in_leaves_the_new_ones_token() {
    let (mut app, owner, _, hosts, _) = window();
    assert_eq!(app.run("ui.sync", json!({"account": owner})).unwrap()["started"], true);
    Change::Client.make(&mut app, owner);
    app.graph_tokens.insert(owner, tokens("new-access", "new-refresh"));
    let (mut request, tx) = first(&hosts.graph);
    drop(request.mail_pieces.take());
    tx.send(GraphResult { account: owner, token_refused: true, ..Default::default() }).unwrap();
    for _ in 0..4 {
        app.poll_graph();
    }
    assert_eq!(app.graph_tokens.get(&owner).map(|t| t.access.as_str()), Some("new-access"));
}

/// Undo and Redo of another client id or directory let go of the sign-in held for the one it had,
/// in memory and in the credential store, where both have one name; of a change that is no part of
/// the sign-in, they don't.
#[test]
fn undo_and_redo_of_another_client_or_directory_let_go_of_the_sign_in() {
    let sign_in = |app: &mut MailApp, owner: Id, refresh: &str| {
        app.tokens.insert(owner, tokens("an-access", refresh));
        app.graph_tokens.insert(owner, tokens("an-access", refresh));
        app.remember("refresh", owner, refresh);
    };
    for change in [Change::Client, Change::Tenant] {
        let (mut app, owner, _, _, store) = window();
        change.make(&mut app, owner);
        for (command, refresh) in [("edit.undo", "of-the-changed"), ("edit.redo", "of-the-first")] {
            sign_in(&mut app, owner, refresh);
            assert!(store.holds(refresh) && app.secret_cache.values().any(|s| s == refresh));
            app.execute(command, json!({})).unwrap();
            assert!(!app.tokens.contains_key(&owner), "{change:?}, {command}");
            assert!(!app.graph_tokens.contains_key(&owner), "{change:?}, {command}");
            assert!(!store.holds(refresh) && !app.secret_cache.values().any(|s| s == refresh), "{change:?}, {command}");
        }
    }
    let (mut app, owner, _, _, store) = window();
    app.execute("account.edit", json!({"id": owner, "displayName": "Noor"})).unwrap();
    sign_in(&mut app, owner, "kept");
    app.execute("edit.undo", json!({})).unwrap();
    assert!(app.tokens.contains_key(&owner) && app.graph_tokens.contains_key(&owner) && store.holds("kept"));
}

/// A job whose start noted nothing (none does that) keeps nothing.
#[test]
fn an_answer_without_a_note_keeps_nothing() {
    let (mut app, owner, ..) = window();
    assert!(!app.job_sign_in_held(JobKind::Rules, owner));
    app.note_job_sign_in(JobKind::Rules, owner);
    assert!(app.job_sign_in_held(JobKind::Rules, owner));
    assert!(!app.job_sign_in_held(JobKind::Rules, owner), "a note is good for one answer");
}

/// What keeps a token, in the credential store or for the session, or hands one to what does; as
/// it reads with its white space taken out.
const KEEPS: &[&str] = &[
    "remember(\"refresh\"",
    "okens.insert(",
    "okens.entry(",
    "secret_cache.insert(",
    "store.set(",
    ".adopt_tokens(",
    ".adopt_tokens_covering(",
    ".adopt_refresh(",
    ".take_renewed(",
    "signin::keep_refresh(",
];

/// Why the phones' core and what it uses of the host compare no sign-ins: an account's client,
/// directory, provider and servers can't be changed there (its `account.edit` is what is kept
/// offline alone), so a job's answer finds the sign-in it started with, or no account.
const PHONE: &str = "nothing on a phone changes how an account signs in";

/// Every function that keeps a token, with what makes sure it is the sign-in's the account has now.
/// A new one is added here once it has such a check, and a row above when a job's answer reaches it.
const KEEPERS: &[(&str, &str, &str)] = &[
    ("account_setup.rs", "add_confirmed_signed_in", "the account was made with this sign-in just now"),
    ("account_setup.rs", "convert_existing_google", "the account is compared with what the window opened on, and the edit is made with this sign-in"),
    ("account_setup.rs", "reconnect_existing_google", "the account is compared with what the window opened on"),
    ("auto_replies.rs", "poll_auto_replies", "job_sign_in_held"),
    ("calendar_sync.rs", "keep_graph_tokens", "its callers: poll_calendar and poll_calendar_check (#2328), finish_search_renewal (search_identity)"),
    ("calendar_sync.rs", "seed_graph_token", "tests alone call it"),
    ("category_sync.rs", "poll_categories", "job_sign_in_held"),
    ("dav_job.rs", "take_in_dav", "no sign-in token: a calendar server's password, let go of when the settings changed"),
    ("dav_secret_read.rs", "remember_dav_password", "no sign-in token: a calendar server's password"),
    ("dav_secret_read.rs", "take_in_dav_secrets", "no sign-in token: a calendar server's password"),
    ("host/signin.rs", "keep", "in place of the token the check began with alone"),
    ("host/signin.rs", "keep_refresh", "its callers: the phone's sign-in pages (mobile/accounts.rs)"),
    ("host/signin.rs", "restore_refresh", "puts back what was kept before a sign-in that was refused"),
    ("host/sync.rs", "adopt_refresh", PHONE),
    ("host/sync.rs", "adopt_tokens", PHONE),
    ("host/sync.rs", "adopt_tokens_covering", PHONE),
    ("host/sync.rs", "finish", PHONE),
    ("host/sync.rs", "finish_imap", PHONE),
    ("host/sync.rs", "put_back", "no token: the password the store had before, when it wouldn't keep the one that replaces it"),
    ("host/sync.rs", "store", "its callers: remember (adopt_tokens_covering and adopt_refresh), and adopt_password, a password and no token"),
    ("host/sync.rs", "take_renewed", "in place of the token the check began with alone"),
    ("inbox_pass.rs", "keep_inbox_tokens", "its callers: poll_graph (job_sign_in_held), take_in_given_way (sign_in_still)"),
    ("lib.rs", "adopt_tokens", "its callers, in account_setup.rs"),
    ("lib.rs", "poll_graph", "job_sign_in_held"),
    ("lib.rs", "poll_sign_in", "its own snapshot, same_sign_in_identity"),
    ("lib.rs", "remember", "its callers, all listed here: it keeps in memory what the store wouldn't take"),
    ("mobile/accounts.rs", "grant_permission", PHONE),
    ("mobile/accounts.rs", "permission_state", "take_renewed and keep: in place of the token the check began with alone"),
    ("mobile/accounts.rs", "sign_in_microsoft", PHONE),
    ("mobile/fetch.rs", "took_job", PHONE),
    ("mobile/jobs.rs", "keep_refresh", PHONE),
    ("mobile/sync.rs", "adopt", PHONE),
    ("mobile/sync.rs", "adopt_refresh", PHONE),
    ("mobile/sync.rs", "forget_sign_ins", "no token: the names of the entries"),
    ("mobile/sync.rs", "note_keys", "no token: the names of the entries"),
    ("mobile/sync.rs", "set_aside_index", "no token: the names of the entries"),
    ("mobile/sync.rs", "take_renewed", "in place of the token the check began with alone"),
    ("mobile/sync_api.rs", "sign_in", PHONE),
    ("private_settings.rs", "key_from", "no token: the settings' key"),
    ("rule_sync.rs", "poll_rules", "job_sign_in_held"),
    ("scheduling.rs", "poll_free_busy", "job_sign_in_held"),
    ("secret_read.rs", "poll_secret_read", "under the name it was read by; what was forgotten meanwhile is let go of"),
    ("secret_read.rs", "read", "moves an entry from its old name to the account's"),
    ("server_search.rs", "finish_search_renewal", "search_identity"),
    ("server_sync.rs", "sync_signed_in", "its caller: poll_sign_in"),
    ("shared_calendars.rs", "keep_shared_calendar_tokens", "its caller: poll_calendar (#2328)"),
    ("shared_calendars.rs", "seed_shared_calendar_token", "tests alone call it"),
    ("shared_mailboxes.rs", "finish_shared_mail", "its caller: poll_graph (job_sign_in_held)"),
    ("subscribed.rs", "keep_subscription_address", "no sign-in token: a subscribed calendar's address"),
    ("task_sync.rs", "poll_tasks", "the host's TasksJobs::poll (#2525)"),
];

/// The source files under `dir`, by path from `src`, tests left out.
fn sources(dir: &std::path::Path, from: &str, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                sources(&path, &format!("{from}{name}/"), found);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            found.push((format!("{from}{name}"), std::fs::read_to_string(&path).unwrap()));
        }
    }
}

/// The functions of `text` that keep a token, up to its inline test modules, however their calls
/// are laid out.
fn keepers(text: &str) -> std::collections::BTreeSet<String> {
    let mut functions = vec![(String::new(), String::new())];
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line == "#[cfg(test)]" && lines.peek().is_some_and(|next| next.contains("mod ") && next.ends_with('{')) {
            break;
        }
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        if let Some((before, after)) = code.split_once("fn ")
            && before.split_whitespace().all(|word| word.starts_with("pub") || ["async", "const", "crate)", "super)"].contains(&word))
        {
            functions.push((after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect(), String::new()));
        }
        if let Some((_, body)) = functions.last_mut() {
            body.extend(code.chars().filter(|c| !c.is_whitespace()));
        }
    }
    // A refresh token written over in the one that is held.
    let written_over = |body: &str| {
        body.contains("okens.get_mut(") && (body.replace(".refresh==", "").contains(".refresh=") || body.contains(".refresh.clone_from("))
    };
    functions.into_iter().filter(|(_, body)| KEEPS.iter().any(|keeps| body.contains(keeps)) || written_over(body)).map(|(name, _)| name).collect()
}

#[test]
fn a_token_kept_is_seen_however_it_is_written() {
    for keeps in [
        "if let Some(kept) = self.tokens.get_mut(&account) {\n        kept.refresh = tokens.refresh;\n    }",
        "self.graph_tokens\n        .get_mut(&account)\n        .map(|kept| kept.refresh.clone_from(&refresh));",
        "self.secret_cache.insert(key, refresh);",
        "self.remember(\n        \"refresh\",\n        account,\n        &refresh,\n    );",
        "self.tokens\n        .insert(account, tokens);",
    ] {
        assert_eq!(keepers(&format!("fn it() {{\n    {keeps}\n}}\n")), ["it".to_string()].into(), "{keeps}");
    }
    for leaves in ["self.tokens.get(&account).map(|kept| kept.refresh.clone())", "self.tokens.get_mut(&account).filter(|kept| kept.refresh == old)"] {
        assert!(keepers(&format!("fn it() {{\n    {leaves}\n}}\n")).is_empty(), "{leaves}");
    }
}

#[test]
fn every_place_that_keeps_a_token_is_known() {
    let mut files = Vec::new();
    // (The phones' core and what both share keep them too.)
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for (dir, from) in [("ui-egui", ""), ("host", "host/"), ("mobile", "mobile/")] {
        sources(&crates.join(dir).join("src"), from, &mut files);
    }
    let mut found: Vec<(String, String)> =
        files.iter().flat_map(|(file, text)| keepers(text).into_iter().map(|function| (file.clone(), function))).collect();
    found.sort();
    let known: Vec<(String, String)> = KEEPERS.iter().map(|(file, function, _)| (file.to_string(), function.to_string())).collect();
    assert_eq!(found, known, "a place that keeps a token has to check whose sign-in it is, and be listed in KEEPERS");
    // Those said to check it themselves do.
    for (file, function, _) in KEEPERS.iter().filter(|(.., guard)| *guard == "job_sign_in_held") {
        let text = &files.iter().find(|(name, _)| name == file).unwrap().1;
        let body = text.split_once(&format!("fn {function}(")).unwrap().1.split("\n    }\n").next().unwrap();
        assert!(body.contains("job_sign_in_held("), "{file}: {function} checks the sign-in");
    }
}
