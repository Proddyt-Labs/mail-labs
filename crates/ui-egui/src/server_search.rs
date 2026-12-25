// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! More results on the server (R6.2): below the local results of a search that involves a
//! Microsoft account, a link that asks its server, and its mailbox's shared mailboxes', for more;
//! the results come in a section of their own, On the server, 50 at a time. Nothing goes to the
//! server until the owner clicks. A fresh Graph token is reused, or renewed from the owner's existing
//! sign-in when the search is asked for. No mailbox download is needed. Opening a result fetches it into its folder, as any message not fetched
//! yet is when it is opened ([`crate::graph_fetch`]).

use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use mailcraft_engine::cmd::search_server;
use mailcraft_host::fetch::{Access, Renewal};
use mailcraft_model::sync::{GraphSearchRequest, GraphSearchResult};
use mailcraft_model::{Account, AccountKind, Id};
use serde_json::json;

use crate::MailApp;

/// What the host is asked to search ([`crate::Services::graph_search`]).
pub struct GraphSearchJob {
    pub request: GraphSearchRequest,
    /// A Graph token of this session that covers the mailbox's mail.
    pub access: String,
}

/// The pages being asked for, in the window: whose, and the answer to come.
#[derive(Default)]
pub struct ServerSearching {
    pending: Vec<(GraphSearchResult, Receiver<GraphSearchResult>)>,
    awaiting: Vec<(GraphSearchRequest, GraphSearchResult, Receiver<Result<String, String>>, u64)>,
    access: Vec<AccessWaiter>,
    renewal: Option<Renewing>,
}

impl ServerSearching {
    pub fn busy(&self) -> bool {
        !self.pending.is_empty() || !self.awaiting.is_empty() || !self.access.is_empty() || self.renewal.is_some()
    }

    pub(crate) fn renewing_account(&self) -> Option<Id> {
        self.renewal.as_ref().map(|job| job.account.id)
    }
}

/// A request belongs to one opening and one account identity, even if its answer is late.
struct AccessWaiter {
    account: Account,
    opening: u64,
    deadline: f64,
    reply: Sender<Result<String, String>>,
}

struct Renewing {
    account: Account,
    opening: u64,
    from: String,
    rx: Receiver<Renewal>,
}

const MAX_ACCESS_WAITERS: usize = 64;
const ACCESS_WAIT_MS: f64 = 20_000.0;

fn mail_scope(scope: &str, shared: bool) -> bool {
    // When the provider omits scope it has granted the requested scopes (RFC 6749).
    scope.is_empty()
        || scope.split_whitespace().any(|s| {
            let s = s.rsplit('/').next().unwrap_or("");
            if shared {
                s.eq_ignore_ascii_case("Mail.Read.Shared") || s.eq_ignore_ascii_case("Mail.ReadWrite.Shared")
            } else {
                s.eq_ignore_ascii_case("Mail.Read") || s.eq_ignore_ascii_case("Mail.ReadWrite")
            }
        })
}

/// What the link below the local results is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    /// Not shown: no search, nothing of it the server understands, or no Microsoft mailbox in it.
    None,
    /// More results on the server: the owner may ask.
    Ask,
    /// Greyed: there is no way to ask now (no sign-in of this session, or no network). `retry`:
    /// the last try couldn't reach the server, and a click tries again.
    NotConnected { retry: bool },
    /// Asked; the answers are on their way.
    Searching,
    /// Asked, and the servers have no more.
    End,
}

impl MailApp {
    /// A Graph token of this session for `account` that is still good.
    fn search_token(&self, account: Id) -> Option<String> {
        if self.offline() || self.data_removed || self.unconfirmed {
            return None;
        }
        let a = self.session.mailbox.account(account)?;
        if a.kind != AccountKind::Microsoft {
            return None;
        }
        let owner = self.session.mailbox.owner_of(account).unwrap_or(a);
        self.graph_tokens
            .get(&account)
            .filter(|t| t.fresh(mailcraft_time::now()) && !t.someone_else(&owner.email, owner.login()) && mail_scope(&t.granted_scope, a.is_shared()))
            .map(|t| t.access.to_string())
    }

    fn search_refresh(&self, account: Id) -> Option<String> {
        if self.offline() || self.data_removed || self.unconfirmed {
            return None;
        }
        let a = self.session.mailbox.account(account)?;
        if a.kind != AccountKind::Microsoft || a.is_shared() || a.oauth.is_none() {
            return None;
        }
        let kept = self.tokens.get(&account).or(self.graph_tokens.get(&account)).map(|t| t.refresh.as_str());
        let refresh = mailcraft_engine::sync_driver::refresh_token(kept, self.remembered("refresh", account).map(|r| r.to_string()));
        (!refresh.is_empty()).then_some(refresh)
    }

    fn search_identity(&self, account: &Account, opening: u64) -> bool {
        !self.offline()
            && !self.data_removed
            && !self.unconfirmed
            && self.session.openings() == opening
            && self.session.mailbox.account(account.id).is_some_and(|a| Self::same_sign_in_identity(account, a))
    }

    fn search_can_renew(&self, account: Id) -> bool {
        self.services.graph_mail_access.is_some() && self.search_refresh(account).is_some()
    }

    /// The caller has explicitly asked to read the server. Reuse an access token,
    /// or queue a silent renewal on the native owner, never a mailbox download.
    /// A reply is private to the host; it is not a control command or MCP tool.
    pub(crate) fn request_graph_mail_access(&mut self, account: Id, reply: Sender<Result<String, String>>) {
        if let Some(token) = self.search_token(account) {
            let _ = reply.send(Ok(token));
            return;
        }
        let Some(a) = self.session.mailbox.account(account).cloned().filter(|_| self.search_can_renew(account)) else {
            // A shared mailbox renews nothing of its own (its token comes with its owner's Graph
            // runs): it is not connected yet, which says nothing of the owner's sign-in.
            let shared = self.session.mailbox.account(account).is_some_and(Account::is_shared);
            let why = if shared { tl!("Not connected") } else { tl!("Microsoft mail authorization unavailable; check your sign-in") };
            let _ = reply.send(Err(why.to_string()));
            return;
        };
        if self.server_searching.access.len() >= MAX_ACCESS_WAITERS {
            let _ = reply.send(Err(tl!("Microsoft mail authorization is busy; retry shortly").to_string()));
            return;
        }
        self.server_searching.access.push(AccessWaiter {
            account: a,
            opening: self.session.openings(),
            deadline: crate::now_ms() + ACCESS_WAIT_MS,
            reply,
        });
        self.drive_search_access();
    }

    /// One renewal at a time. IMAP history is not a Graph authorization job.
    /// Other jobs that can rotate the same sign-in keep their native precedence.
    fn search_renewal_busy(&self, account: Id) -> bool {
        let busy = self.job_busy();
        busy.graph
            || busy.calendar
            || busy.tasks
            || busy.rules
            || busy.categories
            || busy.auto_replies
            || busy.free_busy
            || busy.approving
            || busy.switching
            || busy.signing_in == Some(account)
            || self.inbox_check.under_way()
            || self.inbox_check.gave_way_waiting()
            || self.graph_pieces.is_some()
            || self.send_gate.is_some()
            || self.checking_calendar()
            || !self.shared_checking.is_empty()
    }

    fn finish_search_renewal(&mut self, job: &Renewing, renewal: Renewal) -> Result<(), String> {
        if !self.search_identity(&job.account, job.opening) || self.search_refresh(job.account.id).as_deref() != Some(job.from.as_str()) {
            return Err(tl!("Microsoft sign-in changed during authorization; retry").to_string());
        }
        // A refused sign-in or missing consent is only reported here: the refresh token is kept,
        // and the account's next Graph run asks the owner to sign in, as the calendar's does.
        let Some(mut tokens) = renewal.tokens else {
            return Err(if renewal.sign_in_refused || renewal.consent_needed {
                tl!("Microsoft sign-in or consent required")
            } else {
                tl!("Microsoft mail authorization temporarily unavailable")
            }
            .into());
        };
        if tokens.someone_else(&job.account.email, job.account.login())
            || !tokens.fresh(mailcraft_time::now())
            || !mail_scope(&tokens.granted_scope, false)
        {
            return Err(tl!("Microsoft did not return valid mail authorization for this account").to_string());
        }
        if tokens.refresh.is_empty() {
            tokens.refresh = job.from.as_str().into();
        }
        let refresh = tokens.refresh.clone();
        let account = job.account.id;
        self.keep_graph_tokens(account, tokens);
        // The native calendar, tasks and rules jobs also use the session's sign-in cache.
        // Do not create a mail-protocol access token from the Graph token.
        self.tokens.entry(account).or_default().refresh.clone_from(&refresh);
        // The native session can use the renewed sign-in even when the OS store
        // could not save it. Report the persistence failure without discarding it.
        if self.ui.remember_sign_in && self.services.secrets.is_some() && self.remembered("refresh", account).as_deref() != Some(refresh.as_str()) {
            self.status(tl!("The renewed sign-in could not be saved. It is kept for this session only."));
        }
        Ok(())
    }

    fn drive_search_access(&mut self) {
        let answer = self.server_searching.renewal.as_ref().and_then(|job| match job.rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Disconnected) => Some(Renewal::default()),
            Err(TryRecvError::Empty) => None,
        });
        let mut failure = None;
        if let Some(answer) = answer
            && let Some(job) = self.server_searching.renewal.take()
            && let Err(why) = self.finish_search_renewal(&job, answer)
        {
            failure = Some((job.account.id, job.opening, why));
        }
        let now = crate::now_ms();
        let mut waiting = Vec::new();
        for ask in std::mem::take(&mut self.server_searching.access) {
            let result = if !self.search_identity(&ask.account, ask.opening) {
                Some(Err(tl!("Microsoft sign-in or mailbox changed").to_string()))
            } else if let Some((_, _, why)) = failure.as_ref().filter(|(id, opening, _)| *id == ask.account.id && *opening == ask.opening) {
                Some(Err(why.clone()))
            } else if let Some(token) = self.search_token(ask.account.id) {
                Some(Ok(token))
            } else if now >= ask.deadline {
                Some(Err(tl!("Microsoft mail authorization is busy; retry shortly").to_string()))
            } else if !self.search_can_renew(ask.account.id) {
                Some(Err(tl!("Microsoft mail authorization unavailable; check your sign-in").to_string()))
            } else {
                None
            };
            if let Some(result) = result {
                let _ = ask.reply.send(result);
            } else {
                waiting.push(ask);
            }
        }
        self.server_searching.access = waiting;
        if self.server_searching.renewal.is_some() {
            return;
        }
        let Some(ask) = self.server_searching.access.iter().find(|ask| !self.search_renewal_busy(ask.account.id)) else { return };
        let account = ask.account.clone();
        let opening = ask.opening;
        let (Some(oauth), Some(from), Some(renew)) =
            (account.oauth.clone(), self.search_refresh(account.id), self.services.graph_mail_access.as_ref())
        else {
            return;
        };
        let rx = renew(Access::Renew { oauth: Box::new(self.effective_oauth(oauth)), refresh: from.clone() });
        self.server_searching.renewal = Some(Renewing { account, opening, from, rx });
    }

    /// What the link below the local results is now.
    pub fn server_link(&self) -> Link {
        if search_server::offered_reason(&self.session).is_some() {
            return Link::None;
        }
        let search = &self.session.server_search;
        // Only the current search owns the waiting state; an unrelated authorization
        // or a search whose scope has changed must not disable this link.
        let held = search_server::is_current(&self.session);
        if held && search.waiting() {
            return Link::Searching;
        }
        if held && search.asked() && !search.more() {
            return Link::End;
        }
        let reachable = self.services.graph_search.is_some()
            && search_server::mailboxes_for(&self.session)
                .iter()
                .any(|(account, _)| self.search_token(*account).is_some() || self.search_can_renew(*account));
        match (reachable, held && search.offline) {
            (false, _) => Link::NotConnected { retry: false },
            (true, true) => Link::NotConnected { retry: true },
            (true, false) => Link::Ask,
        }
    }

    /// The owner clicked More results on the server: the next page of each mailbox the search goes
    /// to is asked for. One without a sign-in of this session is answered here as not reached.
    pub(crate) fn more_on_server(&mut self) {
        let requests = match search_server::requests(&mut self.session) {
            Ok(requests) => requests,
            Err(e) => return self.status(e.to_string()),
        };
        for request in requests {
            // What is said for it when no answer comes: not reached.
            let unreached = GraphSearchResult {
                account: request.account,
                email: request.email.clone(),
                ticket: request.ticket,
                offline: true,
                errors: vec![tl!("Not connected").to_string()],
                ..Default::default()
            };
            let (tx, rx) = mpsc::channel();
            self.request_graph_mail_access(request.account, tx);
            let opening = self.session.openings();
            match rx.try_recv() {
                Ok(Ok(access)) => self.start_server_search(request, unreached, access, opening),
                Err(TryRecvError::Empty) => self.server_searching.awaiting.push((request, unreached, rx, opening)),
                Ok(Err(why)) => self.search_access_failed(unreached, opening, why),
                Err(TryRecvError::Disconnected) => self.search_access_failed(unreached, opening, tl!("Not connected").to_string()),
            }
        }
    }

    fn search_access_failed(&mut self, mut result: GraphSearchResult, opening: u64, why: String) {
        if opening == self.session.openings() && result.ticket == search_server::current(&mut self.session).ticket {
            result.errors = vec![why];
            if let Err(e) = search_server::apply(&mut self.session, result) {
                self.status(e.to_string());
            }
        }
    }

    fn start_server_search(&mut self, request: GraphSearchRequest, unreached: GraphSearchResult, access: String, opening: u64) {
        if opening != self.session.openings() || request.ticket != search_server::current(&mut self.session).ticket {
            return;
        }
        // Recheck identity and the gate at the point that the host is asked.
        if self.search_token(request.account).as_deref() == Some(access.as_str())
            && let Some(search) = self.services.graph_search.as_ref()
        {
            self.server_searching.pending.push((unreached, search(GraphSearchJob { request, access })));
        } else {
            let _ = search_server::apply(&mut self.session, unreached);
        }
    }

    /// Each frame: take in authorizations and the pages that came.
    pub fn drive_server_search(&mut self) {
        self.drive_search_access();
        for (request, unreached, rx, opening) in std::mem::take(&mut self.server_searching.awaiting) {
            match rx.try_recv() {
                Ok(Ok(access)) => self.start_server_search(request, unreached, access, opening),
                Err(TryRecvError::Empty) => self.server_searching.awaiting.push((request, unreached, rx, opening)),
                Ok(Err(why)) => self.search_access_failed(unreached, opening, why),
                Err(TryRecvError::Disconnected) => self.search_access_failed(unreached, opening, tl!("Not connected").to_string()),
            }
        }
        let mut came = Vec::new();
        self.server_searching.pending.retain(|(unreached, rx)| match rx.try_recv() {
            Ok(result) => {
                came.push(result);
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            // A host that went away: as not reached.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                came.push(unreached.clone());
                false
            }
        });
        for result in came {
            if let Err(e) = search_server::apply(&mut self.session, result) {
                self.status(e.to_string());
            }
        }
    }

    /// The owner opened the server result at `index`: it comes into its folder and is selected,
    /// and the reading pane fetches it whole.
    pub(crate) fn open_server_result(&mut self, index: usize) {
        if let Err(e) = self.run("search.openServerResult", json!({"index": index})) {
            self.status(e);
        }
        self.reveal_selection = false;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};

    use mailcraft_engine::Session;
    use mailcraft_model::sync::{FolderListing, GraphFetchResult, GraphFolder, GraphMailResult, GraphMessage, ServerMessage, Tokens};
    use mailcraft_model::{FolderKind, Id};
    use serde_json::json;

    use super::*;
    use crate::Services;
    use crate::graph_fetch::GraphFetchJob;

    type Jobs = Arc<Mutex<Vec<(GraphSearchJob, mpsc::Sender<GraphSearchResult>)>>>;
    type Fetches = Arc<Mutex<Vec<GraphFetchJob>>>;

    const NOW: i64 = 1_790_000_000;

    fn token() -> Tokens {
        Tokens { access: "stand-in".into(), refresh: "r".into(), expires_at: mailcraft_time::now() + 3_600, ..Default::default() }
    }

    /// A window with a Microsoft account whose Inbox and Archive are listed, a host that keeps
    /// every search and fetch for the test to answer, and (`signed_in`) a Graph token of this
    /// session.
    fn window(signed_in: bool) -> (MailApp, Id, Jobs, Fetches) {
        let mut app = MailApp::new(Session::empty(), Services::default());
        app.autosave = false;
        let account = app.execute("account.add", json!({"email": "owner@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
        let folder = |id: &str, name: &str, kind| GraphFolder { id: id.into(), name: name.into(), kind, ..Default::default() };
        let folders = vec![folder("in", "Inbox", FolderKind::Inbox), folder("ar", "Archive", FolderKind::Archive)];
        let listing = GraphMailResult {
            account,
            email: "owner@example.org".into(),
            listing: Some(FolderListing { folders, complete: true }),
            ..Default::default()
        };
        mailcraft_engine::cmd::graph_mail::apply_graph_mail(&mut app.session, listing).unwrap();
        if signed_in {
            app.seed_graph_token(account, token());
        }
        let (jobs, fetches): (Jobs, Fetches) = Default::default();
        let kept = jobs.clone();
        app.services.graph_search = Some(Box::new(move |job: GraphSearchJob| {
            let (tx, rx) = mpsc::channel();
            kept.lock().unwrap().push((job, tx));
            rx
        }));
        let fetched = fetches.clone();
        app.services.graph_fetch = Some(Box::new(move |job: GraphFetchJob| {
            fetched.lock().unwrap().push(job);
            mpsc::channel::<GraphFetchResult>().1
        }));
        (app, account, jobs, fetches)
    }

    fn found(id: &str, subject: &str, received: i64) -> GraphMessage {
        GraphMessage {
            server: ServerMessage { id: id.into(), folder: "ar".into(), ..Default::default() },
            subject: subject.into(),
            received,
            sent: received,
            ..Default::default()
        }
    }

    fn answer(job: &GraphSearchJob, messages: Vec<GraphMessage>, next: &str) -> GraphSearchResult {
        GraphSearchResult {
            account: job.request.account,
            email: job.request.email.clone(),
            ticket: job.request.ticket,
            messages,
            next: next.into(),
            ..Default::default()
        }
    }

    #[test]
    fn nothing_goes_to_the_server_until_the_owner_clicks_and_a_result_opened_is_fetched() {
        let (mut app, account, jobs, fetches) = window(true);
        app.run("view.search", json!({"query": "budget", "scope": "everywhere"})).unwrap();
        for _ in 0..3 {
            app.drive_server_search();
        }
        assert_eq!(app.server_link(), Link::Ask);
        assert!(jobs.lock().unwrap().is_empty(), "not asked by itself");

        app.run("ui.moreResultsOnServer", json!({})).unwrap();
        assert_eq!(app.server_link(), Link::Searching);
        let (job, tx) = jobs.lock().unwrap().pop().unwrap();
        assert_eq!((job.request.account, job.access.as_str(), job.request.query.as_str()), (account, "stand-in", "budget"));
        let messages = (0..50).map(|i| found(&format!("AAkA-{i}"), &format!("Budget {i}"), NOW - i)).collect();
        tx.send(answer(&job, messages, "https://graph.microsoft.com/v1.0/me/messages?$skip=50")).unwrap();
        app.drive_server_search();
        assert_eq!(app.session.server_search.results.len(), 50);
        assert_eq!(app.server_link(), Link::Ask, "more to ask for");

        // Opened: in its folder, selected, and fetched whole as the reading pane shows it.
        app.open_server_result(0);
        let id = app.session.sel.messages.first().copied().unwrap();
        let m = app.session.mailbox.message(id).unwrap();
        assert!(m.unfetched && m.subject == "Budget 0" && Some(m.folder) == app.session.mailbox.folder_by_server(account, "ar"));
        app.drive_fetch();
        let asked: Vec<Vec<String>> = fetches.lock().unwrap().iter().map(|j| j.request.ids.clone()).collect();
        assert!(asked.iter().any(|ids| ids == &["AAkA-0".to_string()]), "{asked:?}");

        // The next page, at the owner's click; then the end.
        app.run("ui.moreResultsOnServer", json!({})).unwrap();
        let (job, tx) = jobs.lock().unwrap().pop().unwrap();
        assert!(job.request.next.ends_with("$skip=50"));
        tx.send(answer(&job, Vec::new(), "")).unwrap();
        app.drive_server_search();
        assert_eq!(app.server_link(), Link::End);
        assert!(app.run("ui.moreResultsOnServer", json!({})).is_err());
        // A new search forgets them.
        app.run("view.search", json!({"query": "lunch", "scope": "everywhere"})).unwrap();
        assert!(app.session.server_search.results.is_empty() && app.server_link() == Link::Ask);
    }

    /// The section On the server, with its rows' folders under the time and one row selected, in
    /// light and dark at 100 % and 200 %, as PNG files to look at:
    /// `MAILCRAFT_SHOTS_DIR=<dir> cargo test -p mailcraft-ui-egui shots_of_server_results -- --ignored`
    #[test]
    #[ignore = "writes screenshots, for looking at them"]
    fn shots_of_server_results() {
        let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") else {
            eprintln!("set MAILCRAFT_SHOTS_DIR to the directory to write to");
            return;
        };
        for theme in ["light", "dark"] {
            for scale in [1.0, 2.0] {
                let (mut app, _, jobs, _) = window(true);
                app.execute("ui.theme", json!({"value": theme})).unwrap();
                app.run("view.search", json!({"query": "budget", "scope": "everywhere"})).unwrap();
                app.run("ui.moreResultsOnServer", json!({})).unwrap();
                let (job, tx) = jobs.lock().unwrap().pop().unwrap();
                let mut messages: Vec<GraphMessage> = (0..4).map(|i| found(&format!("AAkA-{i}"), &format!("Budget {i}"), NOW - i * 3_600)).collect();
                messages[1].server.folder = "in".into();
                for (i, m) in messages.iter_mut().enumerate() {
                    m.server.read = Some(i != 2);
                }
                tx.send(answer(&job, messages, "")).unwrap();
                app.drive_server_search();
                app.open_server_result(0);
                let mut harness = egui_kittest::Harness::builder()
                    .with_accessibility_check(false)
                    .allow_missing_glyphs()
                    .with_size(egui::vec2(1440.0, 900.0))
                    .with_pixels_per_point(scale)
                    .with_step_dt(1.0 / 60.0)
                    .wgpu()
                    .build_ui_state(
                        |ui, app: &mut MailApp| {
                            let ctx = ui.ctx().clone();
                            app.logic(&ctx);
                            app.ui(ui);
                        },
                        app,
                    );
                harness.input_mut().max_texture_side = Some(8192);
                harness.run_steps(14);
                let path = std::path::Path::new(&dir).join(format!("server-results-{theme}-{scale}x.png"));
                harness.render().unwrap().save(&path).unwrap();
                println!("{}", path.display());
            }
        }
    }

    #[test]
    fn without_a_sign_in_or_a_network_the_link_says_not_connected() {
        let (mut app, account, jobs, _) = window(false);
        app.run("view.search", json!({"query": "budget", "scope": "everywhere"})).unwrap();
        assert_eq!(app.server_link(), Link::NotConnected { retry: false });
        assert!(app.run("ui.moreResultsOnServer", json!({})).is_err());
        assert!(jobs.lock().unwrap().is_empty());

        // Signed in, but the server can't be reached: greyed, and a click tries again.
        app.seed_graph_token(account, token());
        app.run("ui.moreResultsOnServer", json!({})).unwrap();
        let (job, tx) = jobs.lock().unwrap().pop().unwrap();
        let offline = GraphSearchResult {
            offline: true,
            errors: vec!["Couldn't search on Microsoft's server: couldn't reach graph.microsoft.com".into()],
            ..answer(&job, Vec::new(), "")
        };
        tx.send(offline).unwrap();
        app.drive_server_search();
        assert_eq!(app.server_link(), Link::NotConnected { retry: true });
        assert_eq!(app.session.server_search.errors.len(), 1);
        app.run("ui.moreResultsOnServer", json!({})).unwrap();
        // A host that went away: as not reached.
        drop(jobs.lock().unwrap().pop());
        app.drive_server_search();
        assert_eq!(app.server_link(), Link::NotConnected { retry: true });
        // A search that involves no Microsoft mailbox has no link at all.
        app.run("view.search", json!({"query": "is:unread", "scope": "everywhere"})).unwrap();
        assert_eq!(app.server_link(), Link::None);
    }
}

#[cfg(test)]
#[path = "search_access_tests.rs"]
mod access_tests;
