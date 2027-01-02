// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Unsubscribe from one message (#1207): the bar above a message from a mailing list, and
//! `ui.unsubscribe`, which does what the engine can't. One click goes to the list's server through
//! the host ([`crate::Services::unsubscribe`], `mailcraft_net::pictures::unsubscribe`); a web page
//! opens in the owner's browser; by mail is the engine's `mail.unsubscribe` with `"send": true`.
//! Each only on the owner's click, after the question of `dialogs::confirmation`.
//!
//! The bar is offered only when the engine would answer (`mailcraft_engine::cmd` refuses mail its
//! server doesn't vouch for, and mail with a sender warning): a message that can't be
//! unsubscribed from shows nothing.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::Receiver;

use egui::{Sense, Ui, vec2};
use mailcraft_model::unsubscribe::{Way, way};
use mailcraft_model::{FolderKind, Id, Message};
use serde_json::{Value, json};

use super::Place;
use super::remote::notice;

use crate::theme::{Tokens, regular, semibold};
use crate::{MailApp, icons};

/// What came of unsubscribing from a message: each way says only what it knows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// One click: the list's server took the request.
    Accepted,
    /// By mail: the request is in the Outbox, not yet sent, let alone read.
    Queued,
    /// A web page: it is open in the browser, where the owner unsubscribes.
    Opened,
    /// One click: the list's server didn't take it, or the request was lost; why.
    Failed(String),
}

/// The most outcomes kept by message, the most one-click requests waiting their turn, and the
/// most requests by mail watched.
const MAX_KEPT: usize = 1_000;

/// The most senders whose outcome is kept ([`Unsubscribing::by_sender`]): far more than the
/// details by message, since a sender unsubscribed from is never dropped to make room (only what
/// can be asked again is), and stays left out of the next Unsubscribe.
const MAX_SENDERS: usize = 100_000;

/// A sender as an account received them: the account's id and the sender's address
/// ([`sender_key`](mailcraft_engine::cmd::unsubscribe::sender_key)). Each account's address was
/// given its own unsubscribe link, so what came of one account's says nothing of another's.
pub(crate) type SenderKey = (Id, String);

/// The one-click unsubscribes on their way, one at a time, and what came of each.
#[derive(Default)]
pub(crate) struct Unsubscribing {
    /// The message, and the list server's answer to come.
    flying: Option<(u64, Receiver<Result<(), String>>)>,
    /// The one-click requests of a selection waiting their turn: the message, the address.
    waiting: VecDeque<(u64, String)>,
    /// What came of unsubscribing, by message.
    said: HashMap<u64, Outcome>,
    /// And by sender, in the account that received them ([`SenderKey`]), whichever of their
    /// messages it was from: what Senders says on a sender's row.
    by_sender: HashMap<SenderKey, Outcome>,
    /// The sender of each one-click request on its way or waiting, taken as it was sent: the
    /// message may be gone (Delete All) by the time the answer comes.
    sender_of: HashMap<u64, SenderKey>,
    /// Each request by mail written to an Outbox, by its id: the message it unsubscribes from, and
    /// its sender. Watched ([`settle`]) until it is sent or gone, so that one taken out of the
    /// Outbox unsent (deleted) no longer says Queued.
    queued: HashMap<Id, (u64, SenderKey)>,
    /// Which watched request by mail the Queued of a message, and of a sender, is owed to: only
    /// that one, taken out unsent, takes it back. An older request deleted never undoes a newer
    /// one's; and once the owner is sent (no longer watched), nothing does.
    owner: HashMap<u64, Id>,
    sender_owner: HashMap<SenderKey, Id>,
    /// The right-click menu's answer ([`any_offered`]): for which mailbox revision and selection.
    menu: Option<(u64, Vec<u64>, bool)>,
}

/// Whether any of `picked` can be unsubscribed from, with the engine's own check (vouched,
/// outside Junk, no sender warning), as the bar asks it: the right-click menu's question. The
/// menu is drawn each frame, so the answer is kept for as long as the mailbox and the selection
/// are the same.
pub(crate) fn any_offered(app: &mut MailApp, picked: &[u64]) -> bool {
    let rev = app.session.rev();
    if let Some((seen, ids, yes)) = &app.unsubscribing.menu
        && *seen == rev
        && ids == picked
    {
        return *yes;
    }
    let yes = picked.iter().take(mailcraft_engine::cmd::unsubscribe::MAX_MANY).any(|i| app.session.unsubscribe_way(*i).is_ok());
    app.unsubscribing.menu = Some((rev, picked.to_vec(), yes));
    yes
}

impl Unsubscribing {
    /// Whether a request for `id` is on its way or waiting its turn.
    fn busy_with(&self, id: u64) -> bool {
        self.flying.as_ref().is_some_and(|(m, _)| *m == id) || self.waiting.iter().any(|(m, _)| *m == id)
    }

    fn busy(&self) -> bool {
        self.flying.is_some() || !self.waiting.is_empty()
    }
}

/// What came of unsubscribing from message `id`, kept for the message and for its sender.
pub(crate) fn say(app: &mut MailApp, id: u64, outcome: Outcome) {
    let sender = app.unsubscribing.sender_of.remove(&id).or_else(|| sender_of(app, id));
    let u = &mut app.unsubscribing;
    if u.said.len() >= MAX_KEPT && !u.said.contains_key(&id) {
        u.said.clear();
    }
    if let Some(sender) = sender {
        if u.by_sender.len() >= MAX_SENDERS && !u.by_sender.contains_key(&sender) {
            // Full: only what can be asked again goes (a failure, a page opened), never a sender
            // unsubscribed from or with a request in the Outbox, which stays left out.
            u.by_sender.retain(|_, o| matches!(o, Outcome::Accepted | Outcome::Queued));
        }
        // lean: full of senders unsubscribed from, a further one's outcome is said on its message
        // only, and its sender may be asked again (a second request, never a lost one).
        if u.by_sender.len() < MAX_SENDERS || u.by_sender.contains_key(&sender) {
            u.by_sender.insert(sender, outcome.clone());
        }
    }
    u.said.insert(id, outcome);
}

/// Who message `id` is from, in the account that received it, as Senders counts them; `None`
/// when it is gone or has no address.
fn sender_of(app: &MailApp, id: u64) -> Option<SenderKey> {
    let m = app.session.mailbox.message(id)?;
    let sender = mailcraft_engine::cmd::unsubscribe::sender_key(m);
    (!sender.is_empty()).then_some((m.account, sender))
}

/// A request by mail for message `id` is in the Outbox as message `request` (`None` when the
/// engine didn't say which): Queued, and watched until it is sent or taken out unsent. Written
/// only once [`room_to_watch`] has said yes.
fn queue(app: &mut MailApp, id: u64, request: Option<Id>) {
    let sender = sender_of(app, id);
    say(app, id, Outcome::Queued);
    let (Some(request), Some(sender)) = (request, sender) else { return };
    let u = &mut app.unsubscribing;
    if u.queued.len() < MAX_KEPT {
        u.owner.insert(id, request);
        u.sender_owner.insert(sender.clone(), request);
        u.queued.insert(request, (id, sender));
    }
}

/// Whether one more request by mail can be watched, asked before it is written: one that can't be
/// would stay Queued, deleted unsent or not. With [`MAX_KEPT`] watched, the oldest taken out of
/// the Outbox unsent stops being watched (an Undo that puts it back then doesn't say Queued
/// again); `false` when every one watched is still in an Outbox.
fn room_to_watch(app: &mut MailApp) -> bool {
    settle(app);
    if app.unsubscribing.queued.len() < MAX_KEPT {
        return true;
    }
    let mb = &app.session.mailbox;
    let in_outbox = |r: &Id| mb.message(*r).and_then(|m| mb.folder(m.folder)).is_some_and(|f| f.kind == FolderKind::Outbox);
    let Some(oldest) = app.unsubscribing.queued.keys().filter(|r| !in_outbox(r)).min().copied() else { return false };
    let u = &mut app.unsubscribing;
    if let Some((id, sender)) = u.queued.remove(&oldest) {
        if u.owner.get(&id) == Some(&oldest) {
            u.owner.remove(&id);
        }
        if u.sender_owner.get(&sender) == Some(&oldest) {
            u.sender_owner.remove(&sender);
        }
    }
    true
}

/// The requests by mail as they stand now: one still in the Outbox is Queued (again, after an
/// Undo); one sent (in Sent Items) is left Queued and no longer watched; one taken elsewhere
/// unsent (deleted to Deleted Items, moved) is Queued no longer, so that its sender can be
/// unsubscribed from again. One gone altogether may have been sent (a server that files its own
/// copy) or deleted for good: what it said is kept (fail safe: never a second request for one
/// that may have gone), and it is no longer watched.
pub(crate) fn settle(app: &mut MailApp) {
    if app.unsubscribing.queued.is_empty() {
        return;
    }
    let mb = &app.session.mailbox;
    let (mut done, mut back, mut out) = (Vec::new(), Vec::new(), Vec::new());
    for (request, (id, sender)) in &app.unsubscribing.queued {
        match mb.message(*request).and_then(|m| mb.folder(m.folder)).map(|f| f.kind) {
            Some(FolderKind::Outbox) => back.push((*request, *id, sender.clone())),
            Some(FolderKind::Sent) | None => done.push(*request),
            Some(_) => out.push((*request, *id, sender.clone())),
        }
    }
    let u = &mut app.unsubscribing;
    for request in done {
        // Sent: what it said stays, and no other request takes it back.
        if let Some((id, sender)) = u.queued.remove(&request) {
            if u.owner.get(&id) == Some(&request) {
                u.owner.remove(&id);
            }
            if u.sender_owner.get(&sender) == Some(&request) {
                u.sender_owner.remove(&sender);
            }
        }
    }
    for (request, id, sender) in &out {
        if u.owner.get(id) == Some(request) {
            u.owner.remove(id);
            if u.said.get(id) == Some(&Outcome::Queued) {
                u.said.remove(id);
            }
        }
        if u.sender_owner.get(sender) == Some(request) {
            // Another request for the sender still in an Outbox keeps it Queued, owed to that one.
            if let Some((other, ..)) = back.iter().find(|(_, _, s)| s == sender) {
                u.sender_owner.insert(sender.clone(), *other);
            } else {
                u.sender_owner.remove(sender);
                if u.by_sender.get(sender) == Some(&Outcome::Queued) {
                    u.by_sender.remove(sender);
                }
            }
        }
    }
    for (request, id, sender) in back {
        // Back in an Outbox (an Undo): Queued again, owed to it, unless something else is said.
        if let Entry::Vacant(said) = u.said.entry(id) {
            said.insert(Outcome::Queued);
            u.owner.insert(id, request);
        }
        // (Not past the cap `say` keeps: a further sender is left out, as there.)
        if u.by_sender.len() < MAX_SENDERS
            && let Entry::Vacant(said) = u.by_sender.entry(sender.clone())
        {
            said.insert(Outcome::Queued);
            u.sender_owner.insert(sender, request);
        }
    }
}

/// A one-click request for `id` sent or queued: its sender is kept until the answer.
fn keep_sender(app: &mut MailApp, id: u64) {
    if let Some(sender) = sender_of(app, id) {
        app.unsubscribing.sender_of.insert(id, sender);
    }
}

/// The answer of the one-click unsubscribe on its way, once it has come; then the next waiting.
pub(crate) fn poll(app: &mut MailApp) {
    settle(app);
    if let Some((id, rx)) = &app.unsubscribing.flying {
        let id = *id;
        let answer = match rx.try_recv() {
            Ok(answer) => answer,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err(tl!("the request was lost").to_string()),
        };
        app.unsubscribing.flying = None;
        say(app, id, if let Err(why) = answer { Outcome::Failed(why) } else { Outcome::Accepted });
    }
    // One at a time: each list's server is asked once, and none waits on another's slowness long.
    // Under Work Offline nothing goes to a server: the next waits, kept, until it is turned off.
    if app.offline() {
        return;
    }
    if let Some((id, url)) = app.unsubscribing.waiting.pop_front() {
        match &app.services.unsubscribe {
            Some(post) => app.unsubscribing.flying = Some((id, post(url))),
            None => say(app, id, Outcome::Failed(tl!("this build can't unsubscribe in one click").to_string())),
        }
    }
}

/// What came of unsubscribing `account` from `sender` (by any of their messages), once something
/// has: Senders says it on its row.
pub(crate) fn outcome(app: &MailApp, account: Id, sender: &str) -> Option<Outcome> {
    app.unsubscribing.by_sender.get(&(account, sender.to_string())).cloned()
}

/// How many one-click requests are waiting their turn (not the one on its way): what Stop drops.
pub(crate) fn waiting(app: &MailApp) -> usize {
    app.unsubscribing.waiting.len()
}

/// How many one-click requests are on their way or waiting their turn.
pub(crate) fn pending(app: &MailApp) -> usize {
    app.unsubscribing.waiting.len() + usize::from(app.unsubscribing.flying.is_some())
}

/// Stop: the one-click requests still waiting their turn are dropped, unasked (the one on its way
/// can't be called back, and its answer is still said). How many were dropped.
pub(crate) fn stop(app: &mut MailApp) -> usize {
    let dropped = app.unsubscribing.waiting.len();
    for (id, _) in std::mem::take(&mut app.unsubscribing.waiting) {
        app.unsubscribing.sender_of.remove(&id);
    }
    dropped
}

/// Whether the engine would offer `m` a way to unsubscribe (its server vouches for it, and it has
/// no sender warning): the bar and the right-click menu offer it only then.
pub(crate) fn offered(app: &mut MailApp, m: &Message) -> bool {
    app.session.unsubscribe_way(m.id).is_ok()
}

/// The bar above a message from a mailing list: Unsubscribe, how it is going, or what came of it.
pub(super) fn bar(app: &mut MailApp, ui: &mut Ui, m: &Message, place: Place, t: &Tokens) {
    poll(app);
    let flying = app.unsubscribing.busy_with(m.id);
    let said = app.unsubscribing.said.get(&m.id).cloned();
    if !flying && said.is_none() && !offered(app, m) {
        return;
    }
    let (hue, icon, lead, rest) = match (&said, flying) {
        (_, true) => (t.blue, "info", tl!("Unsubscribing…").to_string(), String::new()),
        (Some(Outcome::Accepted), _) => (
            t.green,
            "info",
            tl!("Unsubscribed.").to_string(),
            tl!("The list's server took the request. Mail from it may take a few days to stop.").to_string(),
        ),
        (Some(Outcome::Queued), _) => (
            t.blue,
            "info",
            tl!("Request in your Outbox.").to_string(),
            tl!("It goes with the next Send/Receive; the list then takes you off it.").to_string(),
        ),
        (Some(Outcome::Opened), _) => {
            (t.blue, "info", tl!("Page opened.").to_string(), tl!("Unsubscribe on the list's page in your browser.").to_string())
        }
        (Some(Outcome::Failed(why)), _) => (
            t.orange,
            "highImportance",
            tl!("Not unsubscribed.").to_string(),
            crate::i18n::fmt(tl!("The list's server didn't take the request: {why}."), &[("why", why)]),
        ),
        (None, false) => (t.blue, "info", tl!("From a mailing list.").to_string(), String::new()),
    };
    notice(hue, t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            icons::paint(ui.painter(), r.shrink(1.0), icon, t.text, hue);
            ui.add(egui::Label::new(egui::RichText::new(lead).font(semibold(11.5)).color(t.text)).wrap());
            if !rest.is_empty() {
                ui.add(egui::Label::new(egui::RichText::new(rest).font(regular(11.5)).color(t.text_dim)).wrap());
            }
            // Unsubscribe, or after a failure Try again (asked first all the same).
            let failed = matches!(said, Some(Outcome::Failed(_)));
            if flying || said.is_some() && !failed {
                return;
            }
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            let label = if failed { tl!("Try again") } else { tl!("Unsubscribe") };
            let link = ui
                .add(egui::Link::new(egui::RichText::new(label).font(semibold(11.5))))
                .on_hover_text(tl!("Ask the list to stop sending you its mail. MailCraft asks first and says how."));
            if place == Place::Pane {
                app.hit.add("unsubscribe", m.id, link.rect);
            }
            if link.clicked() {
                let _ = app.run("ui.unsubscribe", json!({"message": m.id}));
            }
        });
    });
}

/// The way this window takes: one click where it has a host to post with, else (the browser
/// build) the same address opened as a page.
fn shown(app: &MailApp, way: Way) -> Way {
    match way {
        Way::OneClick { url } if app.services.unsubscribe.is_none() => Way::Page { url },
        way => way,
    }
}

/// The question asked before `ui.unsubscribe` goes ahead: what will be sent, to whom, or opened.
/// `None` when the message offers nothing (the command then says why).
pub(crate) fn question(app: &MailApp, p: &Value) -> Option<crate::dialogs::Question> {
    let id = mailcraft_engine::p::u64(p, "message").or_else(|| app.session.reading())?;
    let m = app.session.mailbox.messages.get(&id)?;
    let host = |url: &str| mailcraft_link::WebLink::parse(url).map_or_else(String::new, |l| l.host().to_string());
    let (text, action) = match shown(app, way(app.session.mailbox.account(m.account), m)?) {
        Way::OneClick { url } => (
            crate::i18n::fmt(
                tl!(
                    "MailCraft sends {host} the address this list gave for unsubscribing, which may identify you to it, and nothing else: no cookies, no sign-in. Like any connection, it also shows your internet address."
                ),
                &[("host", &host(&url))],
            ),
            tl!("Unsubscribe"),
        ),
        Way::Mail { to, subject, body } => {
            let from = app.session.mailbox.account(m.account).map_or_else(String::new, |a| a.email.clone());
            // What goes is what the list's address gave (else "Unsubscribe", as the engine
            // writes it), shown whole on one line: what is sent is what was seen. (The address
            // bounds it: 200 characters of subject, 1,000 of text, `mailcraft_model::unsubscribe`.)
            let said = |text: &str| {
                let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if line.is_empty() { tl!("Unsubscribe").to_string() } else { line }
            };
            (
                format!(
                    "{} {}",
                    crate::i18n::fmt(
                        tl!("A message asking to unsubscribe goes from {from} to {to}, through your Outbox."),
                        &[("from", &from), ("to", &to)],
                    ),
                    crate::i18n::fmt(tl!("Its subject: “{subject}”. Its text: “{body}”."), &[("subject", &said(&subject)), ("body", &said(&body))]),
                ),
                tl!("Send"),
            )
        }
        Way::Page { url } => (
            crate::i18n::fmt(
                tl!(
                    "This list unsubscribes on its own page, at {host}. It opens in your browser: visiting it tells the list that this address is read."
                ),
                &[("host", &host(&url))],
            ),
            tl!("Open the page"),
        ),
    };
    Some(crate::dialogs::Question::new(tl!("Unsubscribe"), text, action, Value::Null))
}

/// `ui.unsubscribe`: the window commands of this module (`UI_COMMANDS` lists them).
pub(crate) fn ui_command(app: &mut MailApp, id: &str, p: &Value) -> Option<Result<Value, String>> {
    match id {
        "ui.unsubscribe" => Some(unsubscribe(app, p)),
        "ui.unsubscribeMany" => Some(many(app, p)),
        _ => None,
    }
}

/// The messages a `ui.unsubscribeMany` is about: `ids`, else (absent or `null`) the selected
/// ones. Read as an agent's question reads them (`p::ids_strict`, #620): `id`, any other key,
/// and `ids` named wrongly are refused, never read as the selection, which the question didn't
/// pin.
fn chosen(app: &MailApp, p: &Value) -> Result<Vec<u64>, String> {
    mailcraft_engine::p::only(p, &["ids", "mail"]).map_err(|e| e.to_string())?;
    match p.get("ids") {
        None | Some(Value::Null) => Ok(app.session.selected_alone_now()),
        Some(ids) => Ok(mailcraft_engine::p::ids_strict(&json!({"ids": ids})).map_err(|e| e.to_string())?.unwrap_or_default()),
    }
}

/// The requests by mail a `ui.unsubscribeMany` may write (`mail`), read as an agent's question
/// reads them, so that what it shows is what is written: absent, `null` or `[]`, none; else
/// 1 to [`MAX_MAIL_ASKED`] ids, each a whole number above 0, or the call is refused.
fn mail_named(p: &Value) -> Result<Vec<u64>, String> {
    match p.get("mail") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(ids)) if ids.is_empty() => Ok(Vec::new()),
        Some(ids) => {
            let ids =
                mailcraft_engine::p::ids_strict(&json!({"ids": ids})).map_err(|_| "`mail` lists messages' ids".to_string())?.unwrap_or_default();
            if ids.len() > MAX_MAIL_ASKED {
                return Err(crate::i18n::fmt(tl!("At most {n} requests by mail go at once."), &[("n", &MAX_MAIL_ASKED.to_string())]));
            }
            Ok(ids)
        }
    }
}

/// The most requests by mail one question lists, and a yes sends.
pub(crate) const MAX_MAIL_ASKED: usize = mailcraft_engine::agent::MAX_UNSUBSCRIBE_MAIL;

/// What `mail.unsubscribeMany` says of the messages, as this window takes it: one click (here a
/// page without a host to post with), the requests by mail (message, address, subject), pages,
/// and how many senders are left out.
struct Plan {
    click: Vec<(u64, String)>,
    mail: Vec<(u64, String, String)>,
    pages: usize,
    left_out: usize,
}

fn plan(app: &mut MailApp, ids: &[u64]) -> Result<Plan, String> {
    let told = app.session.run("mail.unsubscribeMany", &json!({"ids": ids})).map_err(|e| e.to_string())?;
    let mut plan =
        Plan { click: Vec::new(), mail: Vec::new(), pages: 0, left_out: told.get("leftOut").and_then(Value::as_array).map_or(0, Vec::len) };
    for sender in told.get("senders").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = sender.get("message").and_then(Value::as_u64) else { continue };
        let text = |k: &str| sender.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        match sender.get("way").and_then(Value::as_str) {
            // Without a host to post with (the browser build), one click is a page: left to its
            // message's bar, which opens it.
            Some("oneClick") if app.services.unsubscribe.is_none() => plan.pages += 1,
            Some("oneClick") => plan.click.push((id, text("url"))),
            Some("mail") => plan.mail.push((id, text("to"), text("subject"))),
            Some("page") => plan.pages += 1,
            _ => {}
        }
    }
    Ok(plan)
}

/// The question asked before `ui.unsubscribeMany` (`MailApp::run` asks it, with the engine's
/// answer at hand), and its parameters pinned: the messages, and the requests by mail it listed
/// (`mail`), the only ones a yes sends. It counts what goes, as the engine says it (#1207): the
/// lists in one click, each request by mail with its address and subject, the pages left to
/// their messages, and the senders left out. Refused before it is asked when the messages are
/// named wrongly, too many, or none of them can be unsubscribed from.
pub(crate) fn question_many(app: &mut MailApp, p: &Value) -> Result<(crate::dialogs::Question, Value), String> {
    let ids = chosen(app, p)?;
    if ids.is_empty() {
        return Err(tl!("Select a message first").to_string());
    }
    let max = mailcraft_engine::cmd::unsubscribe::MAX_MANY;
    if ids.len() > max {
        return Err(crate::i18n::fmt(tl!("Select {n} messages at most to unsubscribe from."), &[("n", &max.to_string())]));
    }
    let mut plan = plan(app, &ids)?;
    let later = plan.mail.len().saturating_sub(MAX_MAIL_ASKED);
    plan.mail.truncate(MAX_MAIL_ASKED);
    let (click, mail, pages) = (plan.click.len(), plan.mail.len(), plan.pages);
    if click + mail + pages == 0 {
        return Err(tl!("None of these messages can be unsubscribed from here.").to_string());
    }
    let n = |count: usize| count as u64;
    let mut said = vec![tln!(n(click + mail + pages), "Unsubscribe from {n} list.", "Unsubscribe from {n} lists.")];
    if click > 0 {
        said.push(tln!(
            n(click),
            "{n} in one click: its server is sent the address it gave, nothing else.",
            "{n} in one click: each list's server is sent the address it gave, nothing else, one at a time."
        ));
    }
    if mail > 0 {
        // Each address and subject is the list's to choose: seen before anything is written.
        said.push(tln!(
            n(mail),
            "{n} by a message from your account through your Outbox:",
            "{n} by a message each from your account through your Outbox:"
        ));
        // Whole, on one line: what is sent is what was seen (the address bounds both).
        let line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        for (_, to, subject) in &plan.mail {
            said.push(crate::i18n::fmt(tl!("• to {to}, subject “{subject}”"), &[("to", &line(to)), ("subject", &line(subject))]));
        }
    }
    if later > 0 {
        said.push(tln!(
            n(later),
            "{n} more by mail isn't sent now: select fewer messages to see it.",
            "{n} more by mail aren't sent now: select fewer messages to see them."
        ));
    }
    if pages > 0 {
        said.push(tln!(
            n(pages),
            "{n} unsubscribes on its own page: open its message to do it there.",
            "{n} unsubscribe on their own page: open each of those messages to do it there."
        ));
    }
    if plan.left_out > 0 {
        said.push(tln!(
            n(plan.left_out),
            "{n} sender is left out: mail your server doesn't vouch for, in Junk E-mail, with a warning about its sender, or that doesn't say how.",
            "{n} senders are left out: mail your server doesn't vouch for, in Junk E-mail, with a warning about its sender, or that doesn't say how."
        ));
    }
    let asked: Vec<u64> = plan.mail.iter().map(|(id, ..)| *id).collect();
    let question = crate::dialogs::Question::new(tl!("Unsubscribe"), said.join("\n"), tl!("Unsubscribe"), Value::Null);
    Ok((question, json!({"ids": ids, "mail": asked})))
}

/// `ui.unsubscribeMany`: each sender of the messages once, as the engine says
/// (`mail.unsubscribeMany`): one click each in turn, pages left to their messages' bars, and by
/// mail only the requests the question listed (`mail`), each on its own (`mail.unsubscribe`
/// with `"send": true`); without `mail`, none. What came of it is said in the status bar, and on
/// each message's bar.
fn many(app: &mut MailApp, p: &Value) -> Result<Value, String> {
    poll(app);
    if app.unsubscribing.busy() {
        return Err(tl!("An unsubscribe is already on its way.").to_string());
    }
    let ids = chosen(app, p)?;
    if ids.is_empty() {
        return Err(tl!("Select a message first").to_string());
    }
    // The requests by mail the question listed: never the selection.
    let asked = mail_named(p)?;
    let plan = plan(app, &ids)?;
    // Each one named is one of these messages' requests by mail, as the engine says them, or
    // nothing goes: a question shows what is named, and only that is written.
    if let Some(stray) = asked.iter().find(|id| !plan.mail.iter().any(|(m, ..)| m == *id)) {
        return Err(format!("message {stray} in `mail` isn't one of these messages' requests by mail"));
    }
    let (mut click, mut mail, pages, mut left_out) = (0usize, 0usize, plan.pages, plan.left_out);
    for (id, url) in plan.click {
        if app.unsubscribing.waiting.len() < MAX_KEPT {
            app.unsubscribing.said.remove(&id);
            app.unsubscribing.waiting.push_back((id, url));
            keep_sender(app, id);
            click += 1;
        }
    }
    for (id, ..) in plan.mail {
        // A request the owner (or the agent's question) didn't see listed isn't written, nor one
        // that couldn't be watched.
        let sent =
            if asked.contains(&id) && room_to_watch(app) { app.session.run("mail.unsubscribe", &json!({"id": id, "send": true})).ok() } else { None };
        let Some(sent) = sent else {
            left_out += 1;
            continue;
        };
        queue(app, id, sent.get("request").and_then(Value::as_u64));
        mail += 1;
    }
    poll(app);
    let n = |count: usize| count.to_string();
    app.status(crate::i18n::fmt(
        tl!("Unsubscribing: {click} in one click, {mail} by mail, {pages} to do on their own page, {left} left out."),
        &[("click", &n(click)), ("mail", &n(mail)), ("pages", &n(pages)), ("left", &n(left_out))],
    ));
    Ok(json!({"oneClick": click, "mail": mail, "pages": pages, "leftOut": left_out}))
}

fn unsubscribe(app: &mut MailApp, p: &Value) -> Result<Value, String> {
    poll(app);
    let id = match p.get("message") {
        None | Some(Value::Null) => app.session.reading().ok_or_else(|| tl!("Select a message first").to_string())?,
        Some(id) => mailcraft_engine::p::whole(id).ok_or_else(|| "`message` is a message's id".to_string())?,
    };
    if app.unsubscribing.busy() {
        return Err(tl!("An unsubscribe is already on its way.").to_string());
    }
    let told = app.session.run("mail.unsubscribe", &json!({"id": id})).map_err(|e| e.to_string())?;
    let url = told.get("url").and_then(Value::as_str).unwrap_or_default().to_string();
    // Without a host to post with (the browser build), one click is the same address opened as a page.
    let way = match told.get("way").and_then(Value::as_str) {
        Some("oneClick") if app.services.unsubscribe.is_none() => Some("page"),
        way => way,
    };
    match way {
        Some("oneClick") => {
            let Some(post) = &app.services.unsubscribe else { return Err(tl!("This build can't unsubscribe in one click.").to_string()) };
            app.unsubscribing.flying = Some((id, post(url)));
            app.unsubscribing.said.remove(&id);
            keep_sender(app, id);
            Ok(json!({"message": id, "way": "oneClick", "started": true}))
        }
        Some("mail") => {
            // Every request watched still in an Outbox: they are on their way.
            if !room_to_watch(app) {
                return Err(tl!("An unsubscribe is already on its way.").to_string());
            }
            let sent = app.session.run("mail.unsubscribe", &json!({"id": id, "send": true})).map_err(|e| e.to_string())?;
            queue(app, id, sent.get("request").and_then(Value::as_u64));
            Ok(json!({"message": id, "way": "mail", "sent": true}))
        }
        Some("page") => {
            if !mailcraft_html::is_safe_url(&url) {
                return Err(tl!("This list's page isn't one that can be opened.").to_string());
            }
            let Some(ctx) = app.ctx.clone() else { return Err(tl!("The window isn't up yet.").to_string()) };
            ctx.open_url(egui::OpenUrl::new_tab(url.clone()));
            say(app, id, Outcome::Opened);
            Ok(json!({"message": id, "way": "page", "url": url}))
        }
        _ => Err(tl!("This message doesn't say how to unsubscribe from it.").to_string()),
    }
}

#[cfg(test)]
#[path = "unsubscribe_tests.rs"]
mod tests;
