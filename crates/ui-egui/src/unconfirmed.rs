// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The **unconfirmed mailbox** (C1 PR-c): a mailbox opened from a file (File > Open, a double-click,
//! a drop) names accounts, servers and queued mail of its own choosing, so nothing of it reaches
//! a server until the owner has seen every account's servers and confirmed them. The
//! confirmation is kept for that file and a fingerprint of its accounts' addresses and servers:
//! change either and the owner is asked again. The owner's own mailbox and one named with
//! `--mailbox` are never unconfirmed. In the browser, where the owner's own mailbox is whatever
//! the browser's storage keeps, one kept there while unconfirmed is stored as such, and is
//! unconfirmed again at the next start ([`MailApp::hold_kept_unconfirmed`]).
//!
//! While a mailbox is unconfirmed the jobs that reach servers (Send/Receive, Microsoft Graph, the
//! sign-in, fetching and searching on a server) are held back, so the window does not start any of
//! them: no automatic Send/Receive, no quiet push, nothing in the Outbox sent, no changes sent, no
//! rules run on arriving mail. A manual Send/Receive asks the owner to confirm instead.
//!
//! The yes is for servers, not for what came with the file. What a mailbox file that this installation
//! didn't write last has waiting is held as it is read (`mailcraft_engine::cmd::from_file::hold`),
//! the owner's own place included: every message in an Outbox ([`CAME_WITH_FILE`]), every change to
//! its events, contacts, to-dos, rules and mail ([`mailcraft_model::FromFile`]), and its rules on
//! this computer and its Safe and Blocked Senders leave arriving mail alone. Here the owner is shown
//! all of it and asked: a message goes with Send Again, the changes with `sync.sendHeldChanges`, the
//! rules with `sync.useFileRules`; or, in the owner's own mailbox, messages and changes with one yes.
//! Those yeses are the owner's own, by hand: nothing the control channel sends, a click on the
//! question's button neither, is one ([`MailApp::owners_yes`]).

use std::collections::HashMap;
use std::sync::mpsc::Receiver;

use egui::Ui;
use mailcraft_engine::cmd::from_file::{CAME_WITH_FILE, DRAFT_CAME_WITH_FILE, DRAFT_WAITED, HELD_BEFORE, WAITED, held_besides, held_mail, stays};
use mailcraft_model::sync::{SyncRequest, SyncResult, Tokens};
use mailcraft_model::{Account, CameFrom, HELD_SHOWN, HeldAct, HeldChange, HeldGroup, HeldKind, Id, Mailbox, Rule};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dialogs::{ListGroup, ListItem, Listing, Question};
use crate::{GraphRequest, GraphResult, MailApp, SignInRequest};

/// The most files a confirmation is kept for.
const MAX_CONFIRMED: usize = 200;

/// Why a message is held, as it is shown: the engine's reasons of what came with a file are kept
/// in the message in English, and put into the interface language when drawn. Where there is more to
/// know of such a message, both are said.
pub(crate) fn held_reason(m: &mailcraft_model::Message) -> String {
    if let (Some(more), Some(why)) = (held_besides(m), m.waits_for_yes()) {
        let came = match why {
            CameFrom::Elsewhere => tl!("It came with a mailbox opened from a file."),
            CameFrom::Earlier | CameFrom::Update => tl!("It was waiting in this mailbox when MailCraft opened it."),
        };
        return format!("{came} {}", besides_said(more));
    }
    let said = match m.held.as_str() {
        CAME_WITH_FILE => tl!("It came with a mailbox opened from a file, so it wasn't sent. Send Again sends it"),
        DRAFT_CAME_WITH_FILE => tl!("It came with a mailbox opened from a file, so it wasn't sent. Open the draft and send it"),
        WAITED => tl!("It was waiting in this mailbox when MailCraft opened it, so it wasn't sent. Send Again sends it"),
        DRAFT_WAITED => tl!("It was waiting in this mailbox when MailCraft opened it, so it wasn't sent. Open the draft and send it"),
        other => besides_said(other),
    };
    said.to_string()
}

/// What there is to know of such a message besides ([`held_besides`]), as it is shown.
fn besides_said(more: &str) -> &str {
    if more == HELD_BEFORE { tl!("It was held for another reason before. Look at it before you send it again.") } else { more }
}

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

/// A hash of what a mailbox's accounts connect to: each account's address, kind, servers and the name it
/// signs in with (a JMAP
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
    // (The name its servers are given with the password, where that isn't its address.)
    let user = |a: &Account| {
        let user = mailcraft_host::secrets::user_of(a);
        if user.eq_ignore_ascii_case(a.email.trim()) { String::new() } else { format!("\u{1}user={}", f(&user)) }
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
                    + &user(a)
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

/// A path as it is kept: the file's real name when it can be had, the same before the file is there.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn kept_path(path: &str) -> String {
    mailcraft_engine::store::own::real_name(std::path::Path::new(path)).to_string_lossy().into_owned()
}

/// In the browser a mailbox has no file.
#[cfg(target_arch = "wasm32")]
pub(crate) fn kept_path(path: &str) -> String {
    path.to_string()
}

/// A text that came with the file, or a line with one in it, as it is listed: whole, on one line, and
/// without the characters that show nothing or turn text round, which could hide or reorder what
/// stands beside it.
fn listed(text: &str) -> String {
    mailcraft_names::shown(text, usize::MAX)
}

/// An item of a question's list, every text of it [`listed`].
fn list_item(what: &str, to: Option<String>) -> ListItem {
    ListItem { what: listed(what), to: to.map(|to| listed(&to)) }
}

/// What a held change does, in words.
fn act_said(act: HeldAct) -> &'static str {
    match act {
        HeldAct::Make => tl!("new"),
        HeldAct::Change => tl!("changed"),
        HeldAct::Delete => tl!("deleted"),
        HeldAct::Move => tl!("moved"),
        HeldAct::Accept => tl!("the meeting is accepted"),
        HeldAct::Tentative => tl!("the meeting is accepted as tentative"),
        HeldAct::Decline => tl!("the meeting is declined"),
        HeldAct::Cancel => tl!("the meeting is cancelled"),
        HeldAct::Forward => tl!("forwarded to more people"),
        HeldAct::Title => tl!("another title"),
        HeldAct::Time => tl!("another time"),
        HeldAct::Place => tl!("another place"),
        HeldAct::People => tl!("other people"),
        HeldAct::Text => tl!("another text"),
        HeldAct::TurnOn => tl!("switched on"),
        HeldAct::TurnOff => tl!("switched off"),
        HeldAct::Order => tl!("in another place among the rules"),
        HeldAct::MarkRead => tl!("marked as read"),
        HeldAct::MarkUnread => tl!("marked as unread"),
        HeldAct::Flag => tl!("flagged"),
        HeldAct::ClearFlag => tl!("its flag cleared"),
        HeldAct::Answered => tl!("its answered mark"),
        HeldAct::Forwarded => tl!("its forwarded mark"),
        HeldAct::Importance => tl!("another importance"),
        HeldAct::Categories => tl!("other categories"),
        HeldAct::GmailCategory => tl!("in another Gmail category"),
        HeldAct::Return => tl!("moved back when its time comes"),
        HeldAct::FlagLater => tl!("flagged if nobody replies"),
    }
}

/// A held change as the question lists it: what it is about, what becomes of it, where it goes and
/// on whose account; then everybody who may be written to, and with what. A rule says what it does.
fn change_item(mb: &Mailbox, servers: &HashMap<Id, String>, paths: &mut HashMap<Id, String>, change: &HeldChange, twelve: bool) -> ListItem {
    let kind = match change.kind {
        HeldKind::Event => tl!("Event"),
        HeldKind::Contact => tl!("Contact"),
        HeldKind::Task => tl!("Task"),
        HeldKind::Rule => tl!("Rule"),
        HeldKind::Mail => tl!("Message"),
        HeldKind::Draft => tl!("Draft"),
        HeldKind::Folder => tl!("Folder"),
        HeldKind::Category => tl!("Category"),
        HeldKind::Reminder => tl!("Reminder"),
    };
    let name = listed(&change.name);
    let name = if name.is_empty() { tl!("(no name)").to_string() } else { name };
    // (What becomes of it first: the name is the file's, and as long as the file likes.)
    let acts: Vec<&str> = change.acts.iter().map(|a| act_said(*a)).collect();
    let mut what = format!("{kind} ({}): {name}", acts.join(", "));
    if change.into != 0 {
        let path = paths.entry(change.into).or_insert_with(|| listed(&mb.folder_path(change.into)));
        what = crate::i18n::fmt(tl!("{item}, into {folder}"), &[("item", &what), ("folder", path)]);
    }
    what = on_servers(&what, change.account, servers);
    let rule = mb.rules.iter().find(|r| change.kind == HeldKind::Rule && r.id == change.id);
    let mut more: Vec<String> = rule.map(|r| rule_said(mb, r)).into_iter().collect();
    if let Some(e) = change.event.as_ref().filter(|_| !change.to.is_empty() || !change.deletes()) {
        more.push(event_said(e, twelve));
    }
    if !change.to.is_empty() {
        let mut people = change.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>().join(", ");
        if change.more_to > 0 {
            people = format!("{people} {}", and_more(change.more_to));
        }
        more.push(people);
    }
    if !change.note.trim().is_empty() {
        more.push(crate::i18n::fmt(tl!("With the note: {note}"), &[("note", &change.note)]));
    }
    list_item(&what, (!more.is_empty()).then(|| more.join(" - ")))
}

/// When an event is, where, and what it says: what the people invited are told.
fn event_said(e: &mailcraft_model::HeldEvent, twelve: bool) -> String {
    let when = crate::meeting_dialogs::when_text(e.start, e.end, e.all_day, twelve);
    [when.as_str(), e.place.trim(), e.text.trim()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ")
}

/// The most people named of one message, and the characters of a name or an address: the list is as
/// long as can be read, whatever the file has.
const PEOPLE: usize = 50;

fn short(text: &str) -> String {
    cut(text, 500)
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text.get(..at).unwrap_or_default()),
        None => text.to_string(),
    }
}

fn and_more(n: usize) -> String {
    tln!(n, "and {n} more", "and {n} more").to_string()
}

/// What an account connects to ([`line`]), its address and its servers cut: for the lines of a list, which
/// has many of one account, and for the bar. (Confirm Servers shows all of it, or has no yes.)
fn brief(a: &Account) -> String {
    listed(&format!("{} ({})", short(&a.email), short(&mailcraft_engine::cmd::account::connects_text(a))))
}

/// [`brief`] of every account, worked out once.
fn briefly(mb: &Mailbox) -> HashMap<Id, String> {
    mb.accounts.iter().map(|a| (a.id, brief(a))).collect()
}

/// `item`, and the account it is of with the servers that account connects to ([`briefly`]).
fn on_servers(item: &str, account: Id, servers: &HashMap<Id, String>) -> String {
    match servers.get(&account) {
        Some(a) => crate::i18n::fmt(tl!("{item} - {account}"), &[("item", item), ("account", a)]),
        None => item.to_string(),
    }
}

/// The first of `items`, and how many more there are, `more` not among them counted in.
fn first_of(items: impl Iterator<Item = ListItem>, more: usize) -> Vec<ListItem> {
    let mut items = items;
    let mut shown: Vec<ListItem> = items.by_ref().take(HELD_SHOWN).collect();
    let more = items.count().saturating_add(more);
    if more > 0 {
        shown.push(list_item(&and_more(more), None));
    }
    shown
}

/// `item`, and the account it is of.
fn on_account(item: &str, a: &Account) -> String {
    let who = if a.email.trim().is_empty() { &a.name } else { &a.email };
    crate::i18n::fmt(tl!("{item} - {account}"), &[("item", item), ("account", &short(who))])
}

/// What a rule does, in words, and that it does more than can be shown.
fn rule_said(mb: &Mailbox, rule: &Rule) -> String {
    let said = cut(&crate::forms::rules::describe(mb, rule), 2_000);
    if rule.known() { said } else { format!("{said} {}", tl!("Made in another program or on the web, with parts MailCraft can't show")) }
}

/// The messages held in an Outbox, as the question lists them: to whom each goes, and which of them
/// (`stay`) the yes doesn't send.
fn mail_group(mb: &Mailbox, servers: &HashMap<Id, String>, stay: &[Id]) -> ListGroup {
    let stay: std::collections::HashSet<&Id> = stay.iter().collect();
    let items = held_mail(mb).into_iter().filter_map(|id| mb.message(id)).map(|m| {
        let subject = if m.subject.trim().is_empty() { tl!("(no subject)") } else { m.subject.as_str() };
        let subject = short(subject);
        let what = on_servers(&subject, m.account, servers);
        let mut all = m.to.iter().chain(&m.cc).chain(&m.bcc).map(|a| short(&a.email));
        let mut to = all.by_ref().take(PEOPLE).collect::<Vec<_>>().join(", ");
        let more = all.count();
        if more > 0 {
            to = format!("{to} {}", and_more(more));
        }
        if stay.contains(&m.id) {
            let why = held_besides(m).map(besides_said).map(short).unwrap_or_default();
            to = format!("{to} - {} {why}", tl!("This one isn't sent with the rest: it stays in the Outbox until you send it yourself."));
        }
        list_item(&what, (!to.is_empty()).then_some(to))
    });
    ListGroup { heading: tl!("Messages waiting to be sent").to_string(), items: first_of(items, 0) }
}

/// What sorts mail as it comes, as the question lists it: the rules on this computer, and the Safe
/// and Blocked Senders, each with the account whose mail it is for.
fn sorting_groups(mb: &Mailbox) -> Vec<ListGroup> {
    let whose = |account: Id| mb.account(account);
    let rules = mb.rules.iter().filter(|r| !r.on_server()).map(|r| {
        let mut name = short(&r.name);
        if !r.enabled {
            name = format!("{name} ({})", act_said(HeldAct::TurnOff));
        }
        let what = whose(r.account).map_or_else(|| name.clone(), |a| on_account(&name, a));
        list_item(&what, Some(rule_said(mb, r)))
    });
    let mut groups = vec![ListGroup { heading: tl!("Rules").to_string(), items: first_of(rules, 0) }];
    let lists = std::iter::once((None, &mb.junk)).chain(mb.junk_accounts.iter().map(|(a, lists)| (whose(*a), lists)));
    for (account, lists) in lists {
        for (heading, list) in [(tl!("Blocked Senders"), &lists.blocked), (tl!("Safe Senders"), &lists.safe)] {
            let heading = account.map_or_else(|| heading.to_string(), |a| on_account(heading, a));
            groups.push(ListGroup { heading: listed(&heading), items: first_of(list.iter().map(|who| list_item(&short(who), None)), 0) });
        }
    }
    groups.retain(|g| !g.items.is_empty());
    groups
}

/// The most characters of an address and of a server's name, of all an account connects to, and of every
/// account's together: no mailbox that can be used has more.
const ADDRESS: usize = 320;
const HOST: usize = 255;
const CONNECTS: usize = 4_000;
const ALL_CONNECT: usize = 100_000;

/// What an account connects to, in a line, as the servers are confirmed: cleaned as every text of a file
/// is ([`listed`]), and never cut, so that no long address or server hides one that comes after it. `Err`:
/// one is longer than any that can be used, and the line says that in its place.
fn line(a: &Account) -> Result<String, String> {
    let servers = mailcraft_engine::cmd::account::connects_text(a);
    let over = |text: &str, most: usize| text.chars().nth(most).is_some();
    let host = [&a.incoming, &a.outgoing].into_iter().flatten().any(|s| over(&s.host, HOST));
    if over(&a.email, ADDRESS) || host || over(&servers, CONNECTS) {
        let item = listed(&cut(&a.email, 80));
        return Err(format!("{item} ({})", tl!("its address or the name of a server is too long to be one")));
    }
    Ok(mailcraft_names::incoming(&format!("{} ({servers})", a.email), usize::MAX).unwrap_or_default())
}

impl MailApp {
    /// Whether the open mailbox came from a file whose servers nobody has confirmed.
    pub fn is_unconfirmed(&self) -> bool {
        self.unconfirmed
    }

    /// Where each account of the open mailbox connects to, one line per account.
    pub fn account_servers(&self) -> Vec<String> {
        self.servers_to_confirm().0
    }

    /// [`Self::account_servers`], and whether all of it could be said: without that there is no yes.
    fn servers_to_confirm(&self) -> (Vec<String>, bool) {
        let mb = &self.session.mailbox;
        let mut accounts = mb.accounts_in_order();
        // (An online archive is reached at its listed owner's server: any other that says it is
        // one reaches its own, and is shown.)
        accounts.extend(mb.each_account().filter(|a| a.is_archive() && mb.archive_owner(a.id).is_none()));
        let accounts = accounts.into_iter().filter(|a| a.kind.has_server());
        let (mut lines, mut all, mut room, mut more) = (Vec::new(), true, ALL_CONNECT, 0usize);
        for said in accounts.map(line) {
            all &= said.is_ok();
            let said = said.unwrap_or_else(|why| why);
            match room.checked_sub(said.chars().count()).filter(|_| more == 0) {
                Some(left) => {
                    room = left;
                    lines.push(said);
                }
                None => more = more.saturating_add(1),
            }
        }
        if more > 0 {
            lines.push(and_more(more));
        }
        (lines, all && more == 0)
    }

    /// A mailbox has just taken the place of the one before: it is unconfirmed when it names
    /// servers and is not the owner's own, nor a file whose servers were confirmed as they are.
    /// One where two accounts have the same address is unconfirmed even when it is the owner's
    /// own, until the owner has seen where each connects (AU3-03).
    pub(crate) fn judge_mailbox(&mut self) {
        self.unconfirmed = false;
        self.release_services();
        if !self.reaches_servers() {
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
        // (Nobody can have seen where it all connects.)
        if !self.servers_to_confirm().1 {
            return Err(tl!("Not all of its addresses and servers can be shown, so they can't be confirmed").to_string());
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
        // (What came with the file is held since it was read: the yes was for servers. Nothing from
        // before it comes back by an undo.)
        self.session.forget_history();
        self.unconfirmed = false;
        self.release_services();
        // What the browser keeps is no longer held back at its next start.
        crate::opening::after_confirm(self);
        // A Send/Receive is due now rather than at the next interval.
        self.session.driver.round.last_auto = 0.0;
        Ok(json!({"confirmed": true, "accounts": self.account_servers()}))
    }

    /// The servers the owner's answers let categories, and changes to calendars and contacts, go to.
    fn categories_answers(&self) -> Vec<String> {
        self.session.mailbox.each_account().flat_map(|a| std::iter::once(categories_go_to(a)).chain(dav_goes_to(a)).flatten()).collect()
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

    /// Whether any account of the open mailbox has a server.
    fn reaches_servers(&self) -> bool {
        self.session.mailbox.each_account().any(|a| a.kind.has_server())
    }

    /// How much that came with the mailbox file waits for the owner's word: its changes, and in the
    /// owner's own mailbox the messages in its Outbox too. None is said while its servers aren't
    /// confirmed, or it has none, as nothing of it goes then.
    fn changes_held(&mut self) -> usize {
        if self.unconfirmed || !self.reaches_servers() {
            return 0;
        }
        let now = (self.session.openings(), self.session.rev());
        match self.held_changes {
            Some((at, n)) if at == now => n,
            _ => {
                let mail = if self.waits_as_one() { held_mail(&self.session.mailbox).len() } else { 0 };
                let held = self.session.mailbox.held_count().saturating_add(self.session.mailbox.from_file.left_out);
                let n = held.saturating_add(mail);
                self.held_changes = Some((now, n));
                n
            }
        }
    }

    /// Whether one question is for the messages held in the Outbox too: in the owner's own mailbox, and
    /// in an earlier state or a copy of it.
    fn waits_as_one(&self) -> bool {
        self.opened_own_mailbox() || self.session.mailbox.from_file.why != CameFrom::Elsewhere
    }

    /// Whether an answer that only the owner can give is theirs, by hand: one to a question about what came
    /// with a mailbox file. What the control channel sent (a script's click, an agent's) is none.
    pub(crate) fn owners_yes(&mut self, command: &str) -> bool {
        let theirs =
            crate::mailbox_encryption::by_owner(self) || !matches!(command, "sync.sendHeldChanges" | "sync.useFileRules" | "ui.confirmServers");
        if !theirs {
            self.status(tl!("Only you can answer this question, by hand in the window"));
        }
        theirs
    }

    /// What the owner is asked before the changes that came with a mailbox file go: every one of
    /// them, as many as can be looked at and how many more, what each rule does and who may be written
    /// to. All of it is the file's own text. In the owner's own mailbox its Outbox is in it too.
    pub(crate) fn send_held_changes_question(&self) -> Question {
        let (mb, one, twelve) = (&self.session.mailbox, self.waits_as_one(), self.session.prefs.twelve_hour);
        let (why, servers) = (mb.from_file.why, briefly(mb));
        let mut groups: Vec<ListGroup> = Vec::new();
        let stay = if one { stays(&self.session) } else { Vec::new() };
        if one {
            groups.push(mail_group(mb, &servers, &stay));
        }
        let mut paths = HashMap::new();
        for (group, changes, more) in mb.held_groups() {
            let heading = match group {
                HeldGroup::StartsRule => tl!("Rules on the server, which act on mail from then on"),
                HeldGroup::StopsRule => tl!("Rules on the server that are switched off, moved or deleted"),
                HeldGroup::Writes => tl!("Write to these people in your name"),
                HeldGroup::Deletes => tl!("Deleted on the server"),
                HeldGroup::Moves => tl!("Moved on the server"),
                HeldGroup::Changes => tl!("Changed on the server"),
            };
            let items = changes.iter().map(|change| change_item(mb, &servers, &mut paths, change, twelve));
            groups.push(ListGroup { heading: heading.to_string(), items: first_of(items, more) });
        }
        groups.retain(|g| !g.items.is_empty());
        let mut summary = match (why, one) {
            (CameFrom::Update, _) => tl!(
                "This is your own mail from before MailCraft was updated. From now on MailCraft asks before it sends what waits in a mailbox file it didn't save itself, and this is that question, once. If you know these, send them."
            ),
            (CameFrom::Earlier, _) => tl!(
                "This is an earlier copy of your mailbox: MailCraft has saved it since, or saved it somewhere else. Some of this may have been sent or done already, and would be sent again. Only send what is still to go."
            ),
            (CameFrom::Elsewhere, true) => tl!(
                "Something else wrote to your mailbox file since MailCraft last saved it here: MailCraft on another computer, an earlier version, or another program. All of this has waited since. Only say it is yours if you know all of it."
            ),
            (CameFrom::Elsewhere, false) => tl!(
                "These changes came with the mailbox file, or were made to its mail since. Sent, they change what its servers keep. Only send them if you made them."
            ),
        }
        .to_string();
        // (Said here as well: the list shows the first of them only.)
        if !stay.is_empty() {
            summary.push(' ');
            summary.push_str(&tln!(
                stay.len(),
                "{n} message isn't sent with the rest: you send it yourself.",
                "{n} messages aren't sent with the rest: you send each of them yourself."
            ));
        }
        let held = mb.held_count() > 0;
        if held {
            summary.push(' ');
            summary.push_str(tl!(
                "Discarded, they are never sent: what the servers have is shown again, and what no server has stays on this computer."
            ));
        }
        if mb.from_file.left_out > 0 {
            summary.push(' ');
            summary.push_str(&tln!(
                mb.from_file.left_out,
                "{n} more change in the file was over the most MailCraft keeps waiting, and is never sent.",
                "{n} more changes in the file were over the most MailCraft keeps waiting, and are never sent."
            ));
        }
        let seen = mailcraft_engine::cmd::from_file::shown_as(&self.session);
        let (title, yes) = match (why, one) {
            (CameFrom::Update, _) => (tl!("Waiting Since Before the Update"), tl!("Send all of it")),
            (CameFrom::Earlier, _) => (tl!("An Earlier Copy of Your Mailbox"), tl!("Send all of it")),
            (CameFrom::Elsewhere, true) => (tl!("Your Mailbox Was Changed Elsewhere"), tl!("All of it is mine")),
            (CameFrom::Elsewhere, false) => (tl!("Send Changes From This Mailbox File"), tl!("Send changes")),
        };
        let params = if one { json!({"confirmed": true, "seen": seen, "all": true}) } else { json!({"confirmed": true, "seen": seen}) };
        let listing = Listing { summary, groups };
        let mut ask = Question::new(title, listing.plain(), yes, params);
        if held || mb.from_file.left_out > 0 {
            ask.more = vec![(tl!("Discard changes").to_string(), json!({"confirmed": true, "seen": seen, "discard": true}))];
        }
        ask.listing = Some(listing);
        ask
    }

    /// What the owner is asked before the rules and the Safe and Blocked Senders that came with a
    /// mailbox file sort their mail: every one of them, and what each rule does.
    pub(crate) fn use_file_rules_question(&self) -> Question {
        let summary =
            tl!("These came with the mailbox file. Turned on, they sort your mail as it arrives. Only turn them on if they are yours.").to_string();
        let listing = Listing { summary, groups: sorting_groups(&self.session.mailbox) };
        let seen = mailcraft_engine::cmd::from_file::rules_shown_as(&self.session);
        let mut ask =
            Question::new(tl!("Turn On Rules From This Mailbox File"), listing.plain(), tl!("Turn on"), json!({"confirmed": true, "seen": seen}));
        ask.listing = Some(listing);
        ask
    }

    /// What the owner is asked before the servers are confirmed.
    pub(crate) fn confirm_servers_question(&self) -> Question {
        let (list, can) = self.servers_to_confirm();
        let list = list.join("\n");
        let twice = if self.has_shared_address() {
            format!("\n\n{}", tl!("Two or more of these accounts have the same address. Only confirm if every one of their servers is yours."))
        } else {
            String::new()
        };
        // What else the yes does: a sign-in remembered for these accounts is used, and what the
        // file has in its Outboxes waits for the owner.
        let mut then = String::new();
        if !self.opened_own_mailbox() {
            then.push_str("\n\n");
            then.push_str(tl!("A sign-in for one of these addresses and servers would be used, if one is remembered."));
            let waiting = held_mail(&self.session.mailbox).len();
            if waiting > 0 {
                then.push(' ');
                then.push_str(&tln!(
                    waiting,
                    "{n} message in its Outbox isn't sent: it waits there until you choose Send Again for it.",
                    "{n} messages in its Outbox aren't sent: they wait there until you choose Send Again for each."
                ));
            }
            let changes = self.session.mailbox.held_count();
            if changes > 0 {
                then.push(' ');
                then.push_str(&tln!(
                    changes,
                    "{n} change that waits in it isn't sent either until you say so.",
                    "{n} changes that wait in it aren't sent either until you say so."
                ));
            }
            if self.session.mailbox.from_file.rules_off {
                then.push(' ');
                then.push_str(tl!("Its rules on this computer and its Safe and Blocked Senders stay off until you turn them on."));
            }
            // (What the file puts into what the owner writes: seen in each message, and said here.)
            let mut all = self.session.mailbox.each_account().flat_map(|a| &a.always_cc).map(|a| listed(&short(&a.email)));
            let mut copied: Vec<String> = all.by_ref().take(PEOPLE).collect();
            let more = all.count();
            if more > 0 {
                copied.push(and_more(more));
            }
            if !copied.is_empty() {
                then.push(' ');
                then.push_str(&crate::i18n::fmt(
                    tl!("What you write from these accounts goes to these people as well, unless you take them off: {people}."),
                    &[("people", &copied.join(", "))],
                ));
            }
            if self.session.mailbox.each_account().any(|a| !a.signature.is_empty() || a.reply_signature.as_ref().is_some_and(|s| !s.is_empty())) {
                then.push(' ');
                then.push_str(tl!("The signatures in it are the file's."));
            }
        }
        let opening = self.held_back_because();
        let last = if can {
            tl!("Only confirm if you know these servers.")
        } else {
            tl!("Not all of its addresses and servers can be shown, so they can't be confirmed")
        };
        let text = format!("{opening}\n\n{list}{twice}{then}\n\n{last}");
        // (Without a yes there is only the way back.)
        let mut ask = Question::new(tl!("Confirm Servers"), text, if can { tl!("Confirm servers") } else { "" }, Value::Null);
        ask.cancel = (!can).then(|| tl!("Close").to_string());
        ask
    }

    /// The window starts on a mailbox the browser's storage kept while it was unconfirmed
    /// ([`crate::opening::Arrival::unconfirmed`]): it was opened from a file, and it is held back
    /// until its servers are confirmed, as it was before the page started again.
    pub(crate) fn hold_kept_unconfirmed(&mut self) {
        self.kept_unconfirmed = true;
        self.judge_mailbox();
    }

    /// Whether the open mailbox, where the browser keeps it, is stored as one to hold back at the
    /// next start: one from a file whose servers aren't confirmed. (The owner's own, held back
    /// because two accounts have one address, is found again at each start by its accounts, and
    /// stored as held back it would be taken for a file's.)
    pub(crate) fn kept_held_back(&self) -> bool {
        self.unconfirmed && !self.opened_own_mailbox()
    }

    /// Whether the open mailbox is the owner's own (held back only because two accounts have one
    /// address), not one opened from a file.
    pub(crate) fn opened_own_mailbox(&self) -> bool {
        // (The one the window started with, unless the browser kept it from a file, or the file
        // that is.)
        (self.session.openings() == 0 && !self.kept_unconfirmed)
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
        changes_bar(app, ui);
        return;
    }
    let with_servers = app.session.mailbox.accounts_in_order().into_iter().filter(|a| a.kind.has_server());
    let servers = with_servers.take(20).map(brief).collect::<Vec<_>>().join("; ");
    let servers = if servers.chars().count() > 110 { format!("{}…", servers.chars().take(110).collect::<String>()) } else { servers };
    let said = format!("{} {servers}", app.held_back_because());
    crate::updates::bar(app, ui, "unconfirmed_servers", &said, &[("confirmServers", tl!("Confirm servers"), true)], |app, _| {
        let _ = app.run("ui.confirmServers", json!({}));
    });
}

/// The lines that say changes came with the mailbox file and wait, and that its rules are off, each
/// with the button that shows them and asks.
fn changes_bar(app: &mut MailApp, ui: &mut Ui) {
    let held = app.changes_held();
    if held > 0 {
        let said = match (app.session.mailbox.from_file.why, app.waits_as_one()) {
            (CameFrom::Update, _) => {
                tl!("What waited in your mailbox before MailCraft was updated isn't sent until you have looked at it once.").to_string()
            }
            (CameFrom::Earlier, _) => {
                tl!("This is an earlier copy of your mailbox. What waits in it may have been sent already, and isn't sent until you have looked.")
                    .to_string()
            }
            (CameFrom::Elsewhere, true) => tl!(
                "Something else wrote to your mailbox file since MailCraft last saved it here. What waits in it isn't sent until you have looked."
            )
            .to_string(),
            (CameFrom::Elsewhere, false) => {
                tln!(held, "{n} change came with this mailbox file and isn't sent.", "{n} changes came with this mailbox file and aren't sent.")
                    .to_string()
            }
        };
        crate::updates::bar(app, ui, "held_changes", &said, &[("sendHeldChanges", tl!("Look at it…"), false)], |app, _| {
            let _ = app.run("sync.sendHeldChanges", json!({}));
        });
    }
    if app.session.mailbox.from_file.rules_off && app.reaches_servers() {
        let said = tl!("The rules and the Safe and Blocked Senders that came with this mailbox file are off.");
        crate::updates::bar(app, ui, "file_rules", said, &[("useFileRules", tl!("Look at the rules…"), false)], |app, _| {
            let _ = app.run("sync.useFileRules", json!({}));
        });
    }
}

#[cfg(test)]
#[path = "unconfirmed_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "unconfirmed_outbox_tests.rs"]
mod outbox_tests;
