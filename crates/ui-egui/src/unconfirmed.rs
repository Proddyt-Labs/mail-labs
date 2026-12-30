// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The **unconfirmed mailbox** (C1 PR-c): a mailbox opened from a file (File > Open, a double-click,
//! a drop) names accounts, servers and queued mail of its own choosing, so nothing of it reaches
//! a server until the owner has seen every account's servers and confirmed them. The
//! confirmation is kept for that file and a fingerprint of its accounts' addresses and servers:
//! change either and the owner is asked again. The owner's own mailbox and one named with
//! `--mailbox` are never unconfirmed.
//!
//! While a mailbox is unconfirmed the jobs that reach servers (Send/Receive, Microsoft Graph, the
//! sign-in, fetching and searching on a server) are held back, so the window does not start any of
//! them: no automatic Send/Receive, no quiet push, nothing in the Outbox sent, no changes sent, no
//! rules run on arriving mail. A manual Send/Receive asks the owner to confirm instead.

use std::sync::mpsc::Receiver;

use egui::Ui;
use mailcraft_model::sync::{SyncRequest, SyncResult, Tokens};
use mailcraft_model::{Account, Mailbox};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dialogs::Question;
use crate::{GraphRequest, GraphResult, MailApp, SignInRequest};

/// The most files a confirmation is kept for.
const MAX_CONFIRMED: usize = 200;

/// A file whose accounts' servers the owner confirmed (kept in `ui.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConfirmedMailbox {
    pub path: String,
    pub fingerprint: String,
    /// The servers the owner lets the categories of its IMAP accounts go to
    /// ([`Account::keep_categories`]), and those they let changes to calendars or contacts go to
    /// ([`mailcraft_model::DavServer::send_calendars`]), each hashed with its
    /// account's id: a yes the file has for another isn't theirs, nor one kept before the id was in it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
}

/// The server the account's answer lets its categories go to, as [`ConfirmedMailbox`] keeps it.
fn categories_go_to(a: &Account) -> Option<String> {
    a.keep_categories.as_ref().filter(|answer| answer.keep).map(|answer| digest(format!("categories\u{1}{}\u{1}{}", a.id, answer.server).as_bytes()))
}

/// The same of its calendar and contacts servers, for what is changed in the calendars and in the
/// contacts.
fn dav_goes_to(a: &Account) -> [Option<String>; 2] {
    let to = |what: &str, yes: Option<bool>| {
        // (By the account, as two may sign in to one server alike, the name that signs in, which is
        // the account's address where the server has none of its own, the pinned certificate and
        // every home.)
        a.dav.as_ref().filter(|_| yes == Some(true)).map(|d| digest(format!("{what}\u{1}{}\u{1}{}", a.id, d.asked_about(&a.email)).as_bytes()))
    };
    let said = a.dav.as_ref().map(|d| (d.send_calendars, d.send_contacts)).unwrap_or_default();
    [to("dav calendars", said.0), to("dav contacts", said.1)]
}

/// Forgets a yes to sending changes to the account's calendar and contacts servers that isn't in `known`:
/// the owner is asked.
fn forget_dav_yes(a: &mut Account, known: &[String]) {
    let unknown = dav_goes_to(a).map(|yes| yes.is_some_and(|yes| !known.contains(&yes)));
    if let Some(d) = a.dav.as_mut().filter(|_| unknown.contains(&true)) {
        (d.send_calendars, d.send_contacts) = (None, None);
    }
}

/// The jobs that reach servers, put aside while a mailbox is unconfirmed.
#[derive(Default)]
pub(crate) struct Held {
    sync: Option<Box<dyn Fn(SyncRequest) -> Receiver<SyncResult>>>,
    sign_in: Option<Box<dyn Fn(SignInRequest) -> Receiver<Result<Tokens, String>>>>,
    graph: Option<Box<dyn Fn(GraphRequest) -> Receiver<GraphResult>>>,
    graph_fetch: Option<Box<dyn Fn(crate::graph_fetch::GraphFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    graph_search: Option<Box<dyn Fn(crate::server_search::GraphSearchJob) -> Receiver<mailcraft_model::sync::GraphSearchResult>>>,
    graph_mail_access: Option<Box<dyn Fn(mailcraft_host::fetch::Access) -> Receiver<mailcraft_host::fetch::Renewal>>>,
    graph_tasks: Option<Box<dyn Fn(crate::task_sync::TasksJob) -> Receiver<crate::task_sync::TasksResult>>>,
    graph_rules: Option<Box<dyn Fn(crate::rule_sync::RulesJob) -> Receiver<crate::rule_sync::RulesResult>>>,
    graph_auto_replies: Option<Box<dyn Fn(crate::auto_replies::AutoRepliesJob) -> Receiver<crate::auto_replies::AutoRepliesResult>>>,
    graph_categories: Option<Box<dyn Fn(crate::category_sync::CategoriesJob) -> Receiver<crate::category_sync::CategoriesResult>>>,
    jmap: Option<Box<dyn Fn(crate::jmap_mail::JmapJob) -> Receiver<mailcraft_model::sync::JmapMailResult>>>,
    jmap_fetch: Option<Box<dyn Fn(crate::jmap_mail::JmapFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    ews: Option<Box<dyn Fn(crate::ews_mail::EwsJob) -> Receiver<mailcraft_model::sync::EwsMailResult>>>,
    ews_fetch: Option<Box<dyn Fn(crate::ews_mail::EwsFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    imap_fetch: Option<Box<dyn Fn(crate::graph_fetch::ImapFetchJob) -> Receiver<mailcraft_model::sync::GraphFetchResult>>>,
    ews_resolve: Option<Box<dyn Fn(crate::check_names::EwsResolveJob) -> Receiver<mailcraft_model::sync::EwsResolveResult>>>,
    ews_auto_replies: Option<Box<dyn Fn(crate::auto_replies::EwsAutoRepliesJob) -> Receiver<crate::auto_replies::AutoRepliesResult>>>,
}

/// A hash of what a mailbox's accounts connect to: each account's address, kind and servers (a JMAP
/// account's session address too, and how its secret goes; an Exchange server or Zimbra account's
/// server; where its calendars and contacts are; where an own identity provider's sign-in and
/// tokens go), sorted, so the order in the file does not
/// matter. Every host an account sends a secret to is here
/// (`tests::every_host_an_account_sends_a_secret_to_is_shown_and_fingerprinted`). SHA-256, so that
/// a file cannot be made to match one the owner confirmed with other servers; and no field can
/// pass for the separators between them, which no setting that may be used holds.
pub fn fingerprint(mailbox: &Mailbox) -> String {
    // (A control character in a field of a file stands for none of the separators below. Every
    // setting that may be used is without one, so its line is as it was.)
    let f = |text: &str| -> String { text.trim().chars().map(|c| if c.is_control() { '\u{FFFD}' } else { c }).collect() };
    let server = |s: &Option<mailcraft_model::Server>| match s {
        Some(s) => format!("{}:{}:{:?}", f(&s.host).to_ascii_lowercase(), s.port, s.security),
        None => "-".to_string(),
    };
    // (Only for an account that has one: what every other account's line was stays as it was.)
    let jmap = |a: &Account| a.jmap.as_ref().map(|j| format!("\u{1}{}\u{1}{}", f(&j.session), j.bearer)).unwrap_or_default();
    // (An Exchange server account's address and the user name its password goes with, likewise;
    // and the certificate it trusts besides the system's, for one that has one, AU3-02.)
    let ews = |a: &Account| {
        a.ews
            .as_ref()
            .map(|e| {
                let pin = f(&e.trusted).to_ascii_lowercase();
                let pin = if pin.is_empty() { String::new() } else { format!("\u{1}pin={pin}") };
                format!("\u{1}{}\u{1}{}{pin}", f(&e.url), f(&e.username))
            })
            .unwrap_or_default()
    };
    // (A Zimbra account's server, the name its password goes with and the certificate it trusts,
    // likewise.)
    let zimbra = |a: &Account| {
        a.zimbra
            .as_ref()
            .map(|z| format!("\u{1}zimbra={}\u{1}{}\u{1}pin={}", f(&z.url), f(&z.username), f(&z.trusted).to_ascii_lowercase()))
            .unwrap_or_default()
    };
    // (Where its calendars and contacts are, for one that has them: the origins a password may go
    // to, the name it goes with, the certificate trusted there and whether it is the mail
    // password, #2280.)
    let dav = |a: &Account| {
        a.dav
            .as_ref()
            .map(|d| {
                let mut origins = d.home_origins();
                origins.sort();
                format!(
                    "\u{1}dav={}\u{1}{}\u{1}pin={}\u{1}own={}",
                    origins.join("\u{2}"),
                    f(&d.username),
                    f(&d.trusted).to_ascii_lowercase(),
                    d.separate_password
                )
            })
            .unwrap_or_default()
    };
    // (An own identity provider's sign-in, for an account that has one: the addresses its sign-in,
    // code, verifier, client secret and refresh token go to, the client and the scopes; any change
    // asks again, #1844 review. A Microsoft or Google sign-in's tokens go to their fixed hosts.)
    let own = |a: &Account| {
        a.oauth
            .as_ref()
            .filter(|o| o.provider == mailcraft_model::OAuthProvider::Custom)
            .map(|o| {
                let used = o.effective();
                format!(
                    "\u{1}oauth={}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}\u{1}{}",
                    f(&used.issuer),
                    f(&used.authorize),
                    f(&used.token),
                    f(&used.revoke),
                    f(&used.client_id),
                    f(&used.scopes),
                    used.issuer_in_response,
                    o.has_secret
                )
            })
            .unwrap_or_default()
    };
    let mut lines: Vec<String> = mailbox
        .accounts
        .iter()
        .map(|a| {
            format!(
                "{}\u{1}{:?}\u{1}{}\u{1}{}{}",
                f(&a.email).to_ascii_lowercase(),
                a.kind,
                server(&a.incoming),
                server(&a.outgoing),
                jmap(a)
                    + &ews(a)
                    + &zimbra(a)
                    + &dav(a)
                    + &own(a)
                    + &a.goa.as_ref().map(|g| format!("\u{1}goa:{}:{}", f(&g.id), f(&g.provider))).unwrap_or_default()
            )
        })
        .collect();
    lines.sort();
    // Each line behind its length: no two different lists make the same bytes.
    let bytes: Vec<u8> = lines.iter().flat_map(|l| format!("{}:{l}", l.len()).into_bytes()).collect();
    digest(&bytes)
}

/// SHA-256 in hex.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn digest(bytes: &[u8]) -> String {
    mailcraft_engine::store::Digest::of(bytes).hex()
}

/// The browser build reaches no server, so nothing there is confirmed by a fingerprint: the text itself.
#[cfg(target_arch = "wasm32")]
pub(crate) fn digest(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A path as it is kept: the file's real name when it can be had.
pub(crate) fn kept_path(path: &str) -> String {
    std::fs::canonicalize(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string())
}

/// What an account connects to, in a line.
fn line(a: &Account) -> String {
    format!("{} ({})", a.email.chars().take(80).collect::<String>(), mailcraft_engine::cmd::account::connects_text(a))
}

impl MailApp {
    /// Whether the open mailbox came from a file whose servers nobody has confirmed.
    pub fn is_unconfirmed(&self) -> bool {
        self.unconfirmed
    }

    /// Where each account of the open mailbox connects to, one line per account.
    pub fn account_servers(&self) -> Vec<String> {
        self.session.mailbox.accounts_in_order().into_iter().filter(|a| a.kind.has_server()).map(line).collect()
    }

    /// A mailbox has just taken the place of the one before: it is unconfirmed when it names
    /// servers and is not the owner's own, nor a file whose servers were confirmed as they are.
    /// One where two accounts have the same address is unconfirmed even when it is the owner's
    /// own, until the owner has seen where each connects (AU3-03).
    pub(crate) fn judge_mailbox(&mut self) {
        self.unconfirmed = false;
        self.release_services();
        if !self.session.mailbox.accounts.iter().any(|a| a.kind.has_server()) {
            return;
        }
        let shared_address = self.has_shared_address();
        if let Some(path) = &self.session.path {
            let path = kept_path(&path.to_string_lossy());
            if self.own_mailbox.as_deref() == Some(path.as_str()) && !shared_address {
                return;
            }
            let print = fingerprint(&self.session.mailbox);
            if let Some(confirmed) = self.ui.confirmed_mailboxes.iter().find(|c| c.path == path && c.fingerprint == print) {
                // (Another file may have been put in its place: its yes to categories isn't the owner's.)
                for a in &mut self.session.mailbox.accounts {
                    if categories_go_to(a).is_some_and(|server| !confirmed.categories.contains(&server)) {
                        a.keep_categories = None;
                    }
                    forget_dav_yes(a, &confirmed.categories);
                }
                self.dav_rights_follow();
                return;
            }
        }
        self.unconfirmed = true;
        self.hold_services();
        // What its file says the servers said is nobody's word: they are asked first (#2804).
        for a in &mut self.session.mailbox.accounts {
            a.sign_in_waits.clear();
            // (Nor is a yes to sending the categories the owner's here.)
            a.keep_categories = None;
            // (Nor one to changing what is on its calendar and contacts servers.)
            forget_dav_yes(a, &[]);
        }
        self.dav_rights_follow();
    }

    /// The contacts of an account without a yes can't be changed here, and show it.
    fn dav_rights_follow(&mut self) {
        let no_yes = |a: &Account| a.dav.as_ref().is_some_and(|d| d.send_contacts != Some(true));
        let accounts: Vec<mailcraft_model::Id> =
            self.session.mailbox.account_rows().iter().map(|r| r.account()).filter(|a| no_yes(a)).map(|a| a.id).collect();
        for account in accounts {
            mailcraft_engine::cmd::dav_contacts::rights_follow(&mut self.session, account);
        }
    }

    fn hold_services(&mut self) {
        let s = &mut self.services;
        self.held = Held {
            sync: s.sync.take(),
            sign_in: s.sign_in.take(),
            graph: s.graph.take(),
            graph_fetch: s.graph_fetch.take(),
            graph_search: s.graph_search.take(),
            graph_mail_access: s.graph_mail_access.take(),
            graph_tasks: s.graph_tasks.take(),
            graph_rules: s.graph_rules.take(),
            graph_auto_replies: s.graph_auto_replies.take(),
            graph_categories: s.graph_categories.take(),
            jmap: s.jmap.take(),
            jmap_fetch: s.jmap_fetch.take(),
            ews: s.ews.take(),
            ews_fetch: s.ews_fetch.take(),
            imap_fetch: s.imap_fetch.take(),
            ews_resolve: s.ews_resolve.take(),
            ews_auto_replies: s.ews_auto_replies.take(),
        };
    }

    fn release_services(&mut self) {
        let held = std::mem::take(&mut self.held);
        let s = &mut self.services;
        s.sync = held.sync.or(s.sync.take());
        s.sign_in = held.sign_in.or(s.sign_in.take());
        s.graph = held.graph.or(s.graph.take());
        s.graph_fetch = held.graph_fetch.or(s.graph_fetch.take());
        s.graph_search = held.graph_search.or(s.graph_search.take());
        s.graph_mail_access = held.graph_mail_access.or(s.graph_mail_access.take());
        s.graph_tasks = held.graph_tasks.or(s.graph_tasks.take());
        s.graph_rules = held.graph_rules.or(s.graph_rules.take());
        s.graph_auto_replies = held.graph_auto_replies.or(s.graph_auto_replies.take());
        s.graph_categories = held.graph_categories.or(s.graph_categories.take());
        s.jmap = held.jmap.or(s.jmap.take());
        s.jmap_fetch = held.jmap_fetch.or(s.jmap_fetch.take());
        s.ews = held.ews.or(s.ews.take());
        s.ews_fetch = held.ews_fetch.or(s.ews_fetch.take());
        s.imap_fetch = held.imap_fetch.or(s.imap_fetch.take());
        s.ews_resolve = held.ews_resolve.or(s.ews_resolve.take());
        s.ews_auto_replies = held.ews_auto_replies.or(s.ews_auto_replies.take());
    }

    /// `ui.confirmServers`: the owner has seen where every account connects and says yes. Kept
    /// for this file as its accounts are now.
    pub(crate) fn confirm_servers(&mut self) -> Result<Value, String> {
        if !self.unconfirmed {
            return Ok(json!({"confirmed": false}));
        }
        if let Some(path) = &self.session.path {
            let entry = ConfirmedMailbox {
                path: kept_path(&path.to_string_lossy()),
                fingerprint: fingerprint(&self.session.mailbox),
                categories: self.categories_answers(),
            };
            self.ui.confirmed_mailboxes.retain(|c| c.path != entry.path);
            self.ui.confirmed_mailboxes.push(entry);
            let over = self.ui.confirmed_mailboxes.len().saturating_sub(MAX_CONFIRMED);
            self.ui.confirmed_mailboxes.drain(..over);
        }
        self.unconfirmed = false;
        self.release_services();
        // A Send/Receive is due now rather than at the next interval.
        self.session.driver.round.last_auto = 0.0;
        Ok(json!({"confirmed": true, "accounts": self.account_servers()}))
    }

    /// The servers the owner's answers let categories, and changes to calendars and contacts, go to.
    fn categories_answers(&self) -> Vec<String> {
        self.session.mailbox.accounts.iter().flat_map(|a| std::iter::once(categories_go_to(a)).chain(dav_goes_to(a)).flatten()).collect()
    }

    /// The owner answered whether an account's categories, or changes to its calendars, go to its server: kept for this file, when
    /// its servers were confirmed.
    pub(crate) fn note_categories_answers(&mut self) {
        let Some(path) = self.session.path.as_ref().map(|path| kept_path(&path.to_string_lossy())) else { return };
        let answers = self.categories_answers();
        if let Some(confirmed) = self.ui.confirmed_mailboxes.iter_mut().find(|c| c.path == path) {
            confirmed.categories = answers;
        }
    }

    /// What the owner is asked before the servers are confirmed.
    pub(crate) fn confirm_servers_question(&self) -> Question {
        let list = self.account_servers().join("\n");
        let twice = if self.has_shared_address() {
            format!("\n\n{}", tl!("Two or more of these accounts have the same address. Only confirm if every one of their servers is yours."))
        } else {
            String::new()
        };
        let opening = self.held_back_because();
        let text = format!("{opening}\n\n{list}{twice}\n\n{}", tl!("Only confirm if you know these servers."));
        Question::new(tl!("Confirm Servers"), text, tl!("Confirm servers"), Value::Null)
    }

    /// Whether the open mailbox is the owner's own (held back only because two accounts have one
    /// address), not one opened from a file.
    pub(crate) fn opened_own_mailbox(&self) -> bool {
        // (The one the window started with, or the file that is.)
        self.session.openings() == 0
            || self.session.path.as_ref().is_some_and(|path| self.own_mailbox.as_deref() == Some(kept_path(&path.to_string_lossy()).as_str()))
    }

    /// Why the mailbox waits for Confirm Servers, leading into the list of its servers.
    pub(crate) fn held_back_because(&self) -> &'static str {
        if self.opened_own_mailbox() {
            tl!("Two or more accounts in this mailbox have the same address. Its accounts connect to:")
        } else {
            tl!("This mailbox was opened from a file. Its accounts connect to:")
        }
    }

    /// A manual Send/Receive in an unconfirmed mailbox: ask to confirm the servers instead.
    pub(crate) fn ask_to_confirm_servers(&mut self) -> Result<Value, String> {
        if self.dialog.is_none() {
            let ask = self.confirm_servers_question();
            self.set_dialog(Some(crate::dialogs::Dialog::Confirm { command: "ui.confirmServers".into(), params: json!({}), ask: Box::new(ask) }));
        }
        Ok(json!({"pending": "confirmServers"}))
    }
}

/// The line across the window that says the mailbox came from a file, and where its accounts
/// connect to, with the button that confirms.
pub(crate) fn bar(app: &mut MailApp, ui: &mut Ui) {
    if !app.unconfirmed {
        return;
    }
    let servers: String = app.account_servers().join("; ");
    let servers = if servers.chars().count() > 110 { format!("{}…", servers.chars().take(110).collect::<String>()) } else { servers };
    let said = format!("{} {servers}", app.held_back_because());
    crate::updates::bar(app, ui, "unconfirmed_servers", &said, &[("confirmServers", tl!("Confirm servers"), true)], |app, _| {
        let _ = app.run("ui.confirmServers", json!({}));
    });
}

#[cfg(test)]
#[path = "unconfirmed_tests.rs"]
mod tests;
