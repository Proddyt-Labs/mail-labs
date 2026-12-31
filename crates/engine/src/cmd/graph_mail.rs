// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft account kept in step through Microsoft Graph (R3; ADR 0002, ADR 0003).
//!
//! As for IMAP, the engine never talks to a server: [`graph_mail_request`] (`sync.graphRequest`)
//! says what a run should do, a host with sockets does it (`mailcraft_net::graph::sync_folders`,
//! on a background thread), and [`apply_graph_mail`] (`sync.applyGraph`) takes in what it brought
//! back. The two are Graph's own (`mailcraft_model::sync::GraphMailRequest`), beside the IMAP ones
//! rather than bent into them.
//!
//! **Folders (R3.1).** A folder the server has is known by its server id ([`ServerFolder`]),
//! which stays the same when it is renamed or moved. What is changed here is the difference
//! between a folder and what the server last said of it: a name that differs is a rename, a
//! parent that differs a move (Delete Folder is a move into Deleted Items, as Outlook does), a
//! folder with no server id one to make. Only a folder deleted for good waits in a queue
//! ([`mailcraft_model::Queued`]). What comes back is taken in by server id: the server's name and
//! place win, but for what was changed here and hasn't reached it yet; a folder that a complete
//! listing doesn't have is removed with its mail, which the server no longer has either, and a
//! listing that was cut short removes nothing (R3 spec S6–S8).

use std::collections::{HashMap, HashSet};

use mailcraft_model::sync::{
    ChangeOutcome, FolderChange, FolderChangeDone, FolderListing, GraphFetchRequest, GraphFetchResult, GraphFolder, GraphLink, GraphMailRequest,
    GraphMailResult, MAX_DRAFTS, MAX_FOLDER_CHANGES, MAX_MESSAGE_CHANGES, MAX_PLACES, MessageOutcome, SendOutcome, Shown, SyncPhase,
};
use mailcraft_model::{AccountKind, Folder, FolderKind, Id, Mailbox, Queued, ServerFolder, listed_folder_name};
use serde_json::{Value, json};

use super::graph_down::{self, Down};
use super::graph_up::{self, Refusals};
use super::sync_progress::{self, Piece};
use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("sync.graphRequest", "Send/Receive with Microsoft Graph", "Send / Receive", request)
            .pure()
            .params(r#"{"account"?: number} — for an account kept in step through Microsoft Graph: answers what a host should change and read there"#)
            .when(has_graph_account),
        CommandSpec::new("sync.applyGraph", "Apply Send/Receive with Microsoft Graph", "Send / Receive", apply)
            .pure()
            .params(r#"{"result": GraphMailResult}"#),
        CommandSpec::new("sync.graphFetchRequest", "Download Messages in Full", "Send / Receive", fetch_request)
            .pure()
            .params(r#"{"account"?: number, "message"?: number (one message, at once), "most"?: number (default 10)} — answers which messages a host should fetch whole: the one asked for, or the next ones in the background (not fetched, within the account's Download messages in full, newest first)"#)
            .when(has_graph_account),
        CommandSpec::new("sync.applyGraphFetch", "Apply Downloaded Messages", "Send / Receive", apply_fetch)
            .pure()
            .params(r#"{"result": GraphFetchResult}"#),
    ]
}

fn has_graph_account(s: &Session) -> Option<&'static str> {
    if s.mailbox.accounts.iter().any(|a| a.kind == AccountKind::Microsoft) {
        None
    } else {
        Some("no account is kept in step through Microsoft Graph")
    }
}

/// What a Graph run of `account` should do: the folder changes made here go up, and every folder
/// is listed. The host adds the token.
pub fn graph_mail_request(s: &Session, account: Id) -> Result<GraphMailRequest, CmdError> {
    let a = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if a.kind != AccountKind::Microsoft {
        return Err(failed!("{name} isn't kept in step through Microsoft Graph", name = a.shown_name(120)));
    }
    let shared = shared_mailbox(s, account)?;
    // A shared mailbox's changes, drafts and sends go up as its owner's do, at its own address
    // with its own ids (#70: the host asks `/users/{address}/…`, never `/me`): its drafts in its
    // own Drafts, what is sent from it through its own address, the copy in its Sent Items.
    let (drafts, sends) = (super::graph_drafts::draft_changes(s, account, MAX_DRAFTS).0, super::graph_send::sends(s, account));
    let changes = folder_changes(&s.mailbox, account, MAX_FOLDER_CHANGES).0;
    let makes = changes.iter().any(|c| matches!(c, FolderChange::Create { .. }));
    Ok(GraphMailRequest {
        account,
        email: a.email.clone(),
        shared,
        changes,
        folders: if makes { known_there(&s.mailbox, account) } else { Vec::new() },
        links: links(&s.mailbox, account),
        background: false,
        messages: graph_up::message_changes(s, account, MAX_MESSAGE_CHANGES).0,
        drafts,
        // (Looked for once an hour, with the full sweep, and at the first run after the mailbox is opened.)
        bcc_keep: full_sweep_due(s, account).then(|| outbox_message_ids(s, account)).flatten(),
        clear_copies: super::graph_drafts::clear_copies(&s.mailbox, account, s.now()),
        sends,
        send_by_smtp: super::graph_send::sends_by_smtp(a),
        // Mail moved or copied here from another mailbox of the same owner's (#70).
        places: super::graph_place::place_changes(s, account, MAX_PLACES).0,
        inbox_pass: None,
        full: full_sweep_due(s, account),
        // The conversation ids of mail listed before they were asked for (#795).
        threads: super::thread_ids::to_ask(&s.mailbox, account),
        // A phone lists only its window's mail (MB3.16); a computer everything.
        since: s.mailbox.listed_since(account, s.now()),
        // A category renamed here, for the mail that isn't kept here (#851).
        rename: s.mailbox.mail_rename(account),
    })
}

/// [`graph_mail_request`] for a run that is to be handed to a host. What a personal Microsoft
/// account sends over SMTP is kept in Sent Items once it has gone, as it went (#2952): whether
/// each message goes neither Signed nor Encrypted is recorded now, as for an Exchange server
/// account ([`super::graph_send::note_sends`]).
pub fn graph_mail_request_noted(s: &mut Session, account: Id) -> Result<GraphMailRequest, CmdError> {
    let request = graph_mail_request(s, account)?;
    if request.send_by_smtp {
        super::graph_send::note_sends(s, &request.sends);
    }
    Ok(request)
}

/// The Message-IDs of what waits in `account`'s Outbox: the messages whose Bcc copies' drafts are
/// not to be taken away. `None` (no clean-up this time) when there are more than
/// [`MAX_BCC_KEEP`]: a list that left one out would let its copy be taken away while it waits.
fn outbox_message_ids(s: &Session, account: Id) -> Option<Vec<String>> {
    let Some(outbox) = s.mailbox.folder_of_kind(account, FolderKind::Outbox) else { return Some(Vec::new()) };
    let ids: Vec<String> =
        s.mailbox.messages_in(outbox).filter(|m| !m.message_id.is_empty()).map(|m| m.message_id.clone()).take(MAX_BCC_KEEP + 1).collect();
    (ids.len() <= MAX_BCC_KEEP).then_some(ids)
}

/// The most Outbox messages a Bcc copies' clean-up is run with ([`outbox_message_ids`]).
pub(crate) const MAX_BCC_KEEP: usize = 1_000;

/// How long after a full sweep of an account's folders the next one is due (#276).
pub const FULL_SWEEP_EVERY: i64 = 60 * 60;

/// Whether the next Graph run of `account` reads every folder, passing none over for having the
/// counts it had (#276): the first run after the mailbox is opened, one an hour after the last
/// whole one, and one while a message the server said left its folder, or mail set aside with a
/// folder it deleted, waits for a whole run (a folder passed over might be where it went). Counts that match can hide a change (one message
/// in and one out, one read and another unread, a flag or a category): the sweep is what brings
/// those, late but never lost.
fn full_sweep_due(s: &Session, account: Id) -> bool {
    let due = s.graph_swept.get(&account).is_none_or(|at| s.now().saturating_sub(*at) >= FULL_SWEEP_EVERY);
    due || s.mailbox.messages.values().any(|m| m.account == account && m.server.as_ref().is_some_and(|server| server.gone))
        // Mail set aside with a folder the server deleted may be in a folder passed over (#2401).
        // (Not for ever: a folder that never finishes would force a full run every time, #2401.)
        || (s.graph_aside_full.get(&account).copied().unwrap_or(0) < MAX_ASIDE_FULL_RUNS
            && s.mailbox.gone_with_folders.keys().any(|(a, _)| *a == account))
}

/// How many full runs in a row that didn't finish every folder mail set aside may force (#2401);
/// the hourly full sweep still comes, and the mail stays set aside either way.
const MAX_ASIDE_FULL_RUNS: u8 = 3;

/// The Inbox pass of `account` (#276): only its Inbox's delta, from the link kept for it, to be
/// run before anything else of a Send/Receive. `None` for an account with no Inbox pass: not one
/// kept in step through Graph, one that can't be read, or one whose Inbox is part-way through a
/// round (its link is the next page of it: the run itself brings it in). An Inbox whose id is
/// known but that has never been read (no link yet) is read from its start. One the server's id
/// isn't known for (never listed) has none: the run lists the folders first.
pub fn graph_inbox_request(s: &Session, account: Id) -> Option<GraphMailRequest> {
    let a = s.mailbox.account(account).filter(|a| a.kind == AccountKind::Microsoft)?;
    let shared = shared_mailbox(s, account).ok()?;
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).and_then(|id| s.mailbox.folder(id))?;
    let (id, links) = match inbox.server.as_ref()? {
        // (One to be listed afresh is the whole run's to list: MB3.16.)
        server if server.id.is_empty() || server.relist => return None,
        server if server.delta.is_empty() => (server.id.clone(), Vec::new()),
        server if server.caught_up => {
            (server.id.clone(), vec![GraphLink { folder: server.id.clone(), link: server.delta.clone(), caught_up: true, ..Default::default() }])
        }
        _ => return None,
    };
    Some(GraphMailRequest {
        account,
        email: a.email.clone(),
        shared,
        links,
        inbox_pass: Some(GraphFolder { id, name: inbox.name.clone(), kind: FolderKind::Inbox, ..Default::default() }),
        since: s.mailbox.listed_since(account, s.now()),
        ..Default::default()
    })
}

/// Whether `account` is a shared mailbox (#70), read with its owner's sign-in at
/// `/users/{address}/…`; refused when it is one that can't be read (its owner is gone, or its
/// address isn't one a request may name).
fn shared_mailbox(s: &Session, account: Id) -> Result<bool, CmdError> {
    let mb = &s.mailbox;
    let Some(a) = mb.account(account).filter(|a| a.is_shared()) else { return Ok(false) };
    if mb.owner_of(account).is_none() {
        return Err(failed!("{name} is a shared mailbox whose account is gone: remove it and add it again", name = a.shown_name(120)));
    }
    if mailcraft_model::mailbox_address(&a.email).is_none() {
        return Err(failed!("{name} isn't an address a shared mailbox can be opened at", name = a.shown_name(120)));
    }
    Ok(true)
}

/// Where each folder of `account` that the server has goes on from (R3 spec S10).
fn links(mb: &Mailbox, account: Id) -> Vec<GraphLink> {
    mb.folders
        .iter()
        .filter(|f| f.account == account)
        .filter_map(|f| f.server.as_ref())
        .filter(|s| !s.delta.is_empty() || s.relist)
        .map(|s| {
            if s.relist {
                // Listed afresh from its start (MB3.16): the link it had is never followed.
                return GraphLink { folder: s.id.clone(), afresh: true, relist_gen: s.relist_gen, ..Default::default() };
            }
            GraphLink {
                folder: s.id.clone(),
                link: s.delta.clone(),
                caught_up: s.caught_up,
                counts: s.counts.filter(|_| s.caught_up),
                afresh: false,
                relist_gen: 0,
            }
        })
        .collect()
}

/// The server ids of `account`'s folders here, and of those whose deletion waits.
fn known_there(mb: &Mailbox, account: Id) -> Vec<String> {
    let here = mb.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref()).map(|s| s.id.clone());
    here.chain(Going::of(mb, account).ids).collect()
}

/// How many changes made in `account` its server hasn't heard of yet ([`super::account::unpushed`]
/// for an account kept in step through Graph).
pub fn unpushed(s: &Session, account: Id) -> usize {
    // (The messages' changes and the drafts' in one walk, which looks again only into the chunks
    // of mail changed since the last: #2594.)
    let (messages, drafts) = graph_up::counts(s, account);
    folder_changes(&s.mailbox, account, 0).1 + messages + drafts + super::graph_place::place_changes(s, account, 0).1
}

/// The server id of the folder a folder of `account` lies in, as the server would have it:
/// empty for the top; `None` while that folder isn't on the server (the change waits).
fn parent_on_server(mb: &Mailbox, folder: &Folder) -> Option<String> {
    match folder.parent {
        None => Some(String::new()),
        Some(parent) => mb.folder(parent).filter(|p| p.account == folder.account).and_then(|p| p.server.as_ref()).map(|s| s.id.clone()),
    }
}

/// Whether `folder`, one of its server's, lies elsewhere here than its server last said.
fn moved_here(mb: &Mailbox, folder: &Folder) -> bool {
    folder.server.as_ref().is_some_and(|last| parent_on_server(mb, folder).as_deref() != Some(last.parent.as_str()))
}

/// The folder changes made in `account` that its server hasn't heard of, parents before what lies
/// in them: at most `limit` spelled out, and how many there are. When there are more, half of them
/// at most are folders to make, as long as others wait: a deletion may free the name they wait for
/// (#3382).
pub(super) fn folder_changes(mb: &Mailbox, account: Id, limit: usize) -> (Vec<FolderChange>, usize) {
    let (mut changes, mut count) = (Vec::new(), 0usize);
    let mut note = |change: &dyn Fn() -> FolderChange| {
        if limit > 0 {
            changes.push(change());
        }
        count += 1;
    };
    let mut folders: Vec<&Folder> = mb.folders.iter().filter(|f| f.account == account).collect();
    // How many folders down (a name may hold a `/`: the parents are counted, not the path).
    let depth = |f: &Folder| std::iter::successors(f.parent, |p| mb.folder(*p).and_then(|p| p.parent)).take(64).count();
    folders.sort_by_cached_key(|f| (depth(f), f.id));
    for f in folders {
        match &f.server {
            // The special folders are the server's: they are found in its listing, never made;
            // so is a folder that was on the account's IMAP server before it switched (R3.7).
            None if (f.kind != FolderKind::Custom && !graph_up::made_on_server(mb, f)) || f.awaiting_listing => {}
            None => {
                let parent = mb.folder(f.parent.unwrap_or(0)).filter(|p| p.account == account);
                let (server_parent, local_parent) = match parent {
                    None => (String::new(), None),
                    Some(p) => match &p.server {
                        Some(s) => (s.id.clone(), None),
                        None => (String::new(), Some(p.id)),
                    },
                };
                note(&|| FolderChange::Create { folder: f.id, name: f.name.clone(), parent: server_parent.clone(), parent_folder: local_parent });
            }
            // One of the server's own folders is never renamed or moved (#756): the server would
            // refuse it every run (a change an earlier version left is undone by the listing).
            Some(server) if server.well_known => {}
            Some(server) => {
                if f.kind == FolderKind::Custom && f.name != server.name {
                    note(&|| FolderChange::Rename { folder: f.id, id: server.id.clone(), name: f.name.clone() });
                }
                if let Some(parent) = parent_on_server(mb, f).filter(|parent| f.kind == FolderKind::Custom && *parent != server.parent) {
                    note(&|| FolderChange::Move { folder: f.id, id: server.id.clone(), name: f.name.clone(), parent: parent.clone() });
                }
            }
        }
    }
    let mut here: Option<HashSet<&str>> = None;
    let mut is_here = |id: &str| {
        let ids = || mb.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref()).map(|s| s.id.as_str()).collect();
        here.get_or_insert_with(ids).contains(id)
    };
    for queued in mb.queued.iter().filter(|q| q.account() == account) {
        match queued {
            // (Never one that is here: the server would delete what the owner sees, #3362.)
            Queued::DeleteFolder { id, .. } if is_here(id) => {}
            Queued::DeleteFolder { id, shown, .. } => note(&|| FolderChange::Delete { id: id.clone(), shown: shown.clone() }),
            // Changes of messages: sent with the message changes (R3.3.2).
            Queued::CopyMessage { .. } | Queued::DeleteMessage { .. } | Queued::PlaceMessage { .. } => {}
        }
    }
    if changes.len() > limit {
        let makes = |c: &FolderChange| matches!(c, FolderChange::Create { .. });
        let others = changes.iter().filter(|c| !makes(c)).count();
        let mut room = limit.saturating_sub(others).max(limit / 2);
        changes.retain(|c| {
            let goes = !makes(c) || room > 0;
            room = room.saturating_sub(usize::from(makes(c)));
            goes
        });
        changes.truncate(limit);
    }
    (changes, count)
}

fn request(s: &mut Session, v: &Value) -> CmdResult {
    let account = p::id(v, "account")
        .or_else(|| s.mailbox.accounts.iter().find(|a| a.kind == AccountKind::Microsoft).map(|a| a.id))
        .ok_or_else(|| fail("no account is kept in step through Microsoft Graph"))?;
    super::graph_send::hold_what_cannot_go(s, account);
    serde_json::to_value(graph_mail_request_noted(s, account)?).map_err(|e| fail(e.to_string()))
}

/// Which messages of `account` a host should fetch whole: `message` at once (the owner opened it,
/// or is replying to it), else the next `most` in the background (R3 spec S12).
pub fn graph_fetch_request(s: &Session, account: Id, message: Option<Id>, most: usize) -> Result<GraphFetchRequest, CmdError> {
    let a = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if a.kind != AccountKind::Microsoft {
        return Err(failed!("{name} isn't kept in step through Microsoft Graph", name = a.shown_name(120)));
    }
    let ids = match message {
        Some(id) => {
            let m = s
                .mailbox
                .message(id)
                .filter(|m| m.account == account)
                .ok_or_else(|| failed!("no message with id {id} in {name}", id, name = a.shown_name(120)))?;
            // (Whole already, when Save Message As asks for the server's copy, #1561.)
            let asked = graph_down::still_to_fetch(&s.mailbox, m) || s.asked_for_save(id);
            m.server.as_ref().filter(|_| asked).map(|server| vec![server.id.clone()]).unwrap_or_default()
        }
        None => graph_down::fetch_queue_passing_over(
            &s.mailbox,
            account,
            most.clamp(1, 100),
            s.now(),
            &s.graph_unfetchable,
            super::device_limits::whole_after(s, account),
        ),
    };
    let shared = shared_mailbox(s, account)?;
    Ok(GraphFetchRequest { account, email: a.email.clone(), shared, ids, background: message.is_none(), ..Default::default() })
}

/// Take in messages fetched whole. Not an undo step.
pub fn apply_graph_fetch(s: &mut Session, result: GraphFetchResult) -> CmdResult {
    // (The rules read bodies within a budget: `with_rule_work`.)
    super::with_rule_work(s, |s| take_fetch(s, result))
}

fn take_fetch(s: &mut Session, result: GraphFetchResult) -> CmdResult {
    let account = result.account;
    let a = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if !result.email.is_empty() && !a.email.trim().eq_ignore_ascii_case(result.email.trim()) {
        return Err(failed!("these messages were for another account, not for {name}", name = a.shown_name(120)));
    }
    if s.file_is_current() {
        s.note_saved();
    }
    // (A draft whose own text is there again takes no other, #3255.)
    s.words_back(Some(account));
    let mut index = std::mem::take(&mut s.graph_index);
    let taken: Vec<Id> =
        result.fetched.iter().filter_map(|f| graph_down::take_fetched_as(&mut s.mailbox, &mut index, account, &f.id, &f.mime)).collect();
    s.graph_index = index;
    // New mail its rules couldn't tell of from what its server listed: they have their say now
    // that it is here whole (#566), a Microsoft account's and an Exchange server account's alike
    // (and a JMAP account's, whose runs don't yet put new mail through the rules as it arrives).
    // Those a rule shows a desktop alert for now are named, for the window to show it.
    let clock = s.rule_clock();
    let alerted = |s: &Session, id: Id| s.mailbox.message(id).is_some_and(|m| m.rule_alert);
    let mut alerts = Vec::new();
    let last = super::last_message(&s.mailbox);
    for id in &taken {
        let before = alerted(s, *id);
        s.mailbox.run_rules_due(*id, &clock);
        if !before && alerted(s, *id) {
            alerts.push(*id);
        }
    }
    // Older than its mail to keep offline (the owner opened it): whole until the mailbox is
    // opened again (#143).
    let window = mailcraft_model::OfflineWindow::of(&s.mailbox, s.now());
    let outside: Vec<Id> = taken.iter().copied().filter(|id| s.mailbox.message(*id).is_some_and(|m| !window.within(m))).collect();
    s.kept_for_now.extend(outside);
    // Counted against the memory budget, with what the rules copied of it: a long download
    // doesn't hold all it brought (#2616).
    let copies: Vec<Id> = super::made_after(&s.mailbox, last).collect();
    s.took_whole(&taken);
    s.took_whole(&copies);
    let taken = taken.len();
    // Gone before it could be fetched: a message being moved out of the account stays as it is.
    let incomplete = graph_up::missing(&mut s.mailbox, account, &result.missing);
    // Refused although there: not asked for again in the background this session.
    s.graph_unfetchable.extend(result.failed.iter().take(1_000).map(|id| (account, id.clone())));
    if taken + incomplete > 0 {
        s.mailbox_changed();
    }
    let now = s.now();
    let counts = graph_down::full_counts(&s.mailbox, account, now);
    s.sync_progress.counted_as(&s.mailbox, account, counts, now);
    let graph_down::FullCounts { all, waiting, large } = counts;
    Ok(
        json!({"fetched": taken, "missing": result.missing.len(), "failed": result.failed.len(), "waiting": waiting, "large": large, "all": all, "errors": result.errors, "offline": result.offline, "busyFor": result.busy_for, "alerts": alerts}),
    )
}

fn fetch_request(s: &mut Session, v: &Value) -> CmdResult {
    let account = p::id(v, "account")
        .or_else(|| s.mailbox.accounts.iter().find(|a| a.kind == AccountKind::Microsoft).map(|a| a.id))
        .ok_or_else(|| fail("no account is kept in step through Microsoft Graph"))?;
    let most = p::id(v, "most").and_then(|n| usize::try_from(n).ok()).unwrap_or(10);
    serde_json::to_value(graph_fetch_request(s, account, p::id(v, "message"), most)?).map_err(|e| fail(e.to_string()))
}

fn apply_fetch(s: &mut Session, v: &Value) -> CmdResult {
    let result: GraphFetchResult =
        serde_json::from_value(v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?).map_err(|e| bad(format!("`result`: {e}")))?;
    apply_graph_fetch(s, result)
}

fn apply(s: &mut Session, v: &Value) -> CmdResult {
    let result: GraphMailResult =
        serde_json::from_value(v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?).map_err(|e| bad(format!("`result`: {e}")))?;
    apply_graph_mail(s, result)
}

/// What taking in a Graph run changed (a JMAP run's listing too, [`super::jmap_mail`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Taken {
    pub(super) pushed: usize,
    pub(super) added: usize,
    pub(super) updated: usize,
    pub(super) removed: usize,
    /// The server ids of folders whose deletion the server refused as its own (#1069): marked so
    /// once the listing has brought them back.
    pub(super) own: Vec<String>,
    /// A folder came back that was to go with one whose deletion waits ([`keep_what_came_back`]).
    pub(super) came_back: bool,
}

/// Mark the folders of `account` whose server ids are in `own` as the server's own (#1069).
pub(super) fn mark_own(mb: &mut Mailbox, account: Id, own: &[String]) {
    if own.is_empty() {
        return;
    }
    for f in mb.folders.iter_mut().filter(|f| f.account == account) {
        if let Some(server) = f.server.as_mut().filter(|s| own.contains(&s.id)) {
            server.well_known = true;
        }
    }
}

/// Take in what a Graph run brought back: what became of the changes sent, then the listing.
/// Not an undo step: the server is the source of truth, but for what was changed here and hasn't
/// reached it yet. The undo history stays: undoing a change that reached the server is another
/// change, which the next run sends (R3.5, [`crate::undo`]).
pub fn apply_graph_mail(s: &mut Session, result: GraphMailResult) -> CmdResult {
    // Mail a listing sets aside is in no mailbox file while it waits: its content is held here as
    // in a command ([`Session::run`]), as this path is taken without one (#2400).
    let before = s.mailbox.gone_with_folders.clone();
    // (The rules read bodies within a budget: `with_rule_work`.)
    let mut taken = super::with_rule_work(s, |s| apply_graph_news(s, result));
    s.hold_set_aside(&before);
    s.protect_restored(&before);
    let said = super::snooze::after(s);
    super::snooze::tell(&mut taken, said);
    taken
}

fn apply_graph_news(s: &mut Session, result: GraphMailResult) -> CmdResult {
    let account = result.account;
    let a = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if a.kind != AccountKind::Microsoft {
        return Err(failed!("{name} isn't kept in step through Microsoft Graph", name = a.shown_name(120)));
    }
    // An answer for another account (the mailbox was replaced while the run was under way)
    // would tie this one's folders to a stranger's server.
    if !result.email.is_empty() && !a.email.trim().eq_ignore_ascii_case(result.email.trim()) {
        return Err(failed!("this Send/Receive was for another account, not for {name}", name = a.shown_name(120)));
    }
    if s.file_is_current() {
        s.note_saved();
    }
    let mut taken = Taken::default();
    let mut errors = result.errors.clone();
    errors.extend(changes_done(&mut s.mailbox, account, &result.changes, s.interface_language, &mut taken));
    // The changes of messages (R3.3): a refusal is said once per kind of change and reason, and
    // the status says it at the end of the run.
    let mut refusals = Refusals::default();
    let deleted = graph_up::deletes_done(&mut s.mailbox, account, &result.messages);
    for done in &result.messages {
        if graph_up::delete_is_done(done) {
            continue;
        }
        if graph_up::message_done(&mut s.mailbox, account, done, &mut refusals) {
            match done.outcome {
                MessageOutcome::Done { .. } => taken.pushed += 1,
                _ => taken.updated += 1,
            }
            // A message's server id is new or gone (a copy's, say): where each message is, is
            // looked at afresh, as for an Exchange server account (#566).
            s.graph_index = Default::default();
        }
    }
    if deleted > 0 {
        taken.pushed += deleted;
        s.graph_index = Default::default();
    }
    // What was made here from another mailbox of the same owner's (#70).
    for done in &result.placed {
        if super::graph_place::place_done(&mut s.mailbox, account, done, &mut refusals) {
            match done.outcome {
                MessageOutcome::Done { .. } => taken.pushed += 1,
                _ => taken.updated += 1,
            }
            // A message's server id is new or gone: where each message is, is looked at afresh.
            s.graph_index = Default::default();
        }
    }
    let mut refused = refusals.lines();
    // The drafts (R3.4.1).
    for done in &result.drafts {
        if super::graph_drafts::draft_done(&mut s.mailbox, account, done, s.interface_language, &mut refused) {
            taken.updated += 1;
            // A draft's server id is new or gone: where each message is, is looked at afresh.
            s.graph_index = Default::default();
        }
    }
    // The clear copies looked for of messages sent Encrypted (#30 part 7).
    for looked in &result.cleared {
        let now = s.now();
        if super::graph_drafts::clear_copies_done(&mut s.mailbox, account, looked, now, s.interface_language, &mut refused) {
            taken.updated += 1;
        }
    }
    // What was sent (R3.4.2): gone from the Outbox, or held there with what happened.
    let mut sent = 0;
    for done in &result.sent {
        let sent_at = s.now();
        let mut notices = Vec::new();
        if super::graph_send::send_done_at(&mut s.mailbox, account, done, s.interface_language, &mut refused, &mut notices, Some(sent_at)) {
            refused.extend(notices);
            sent += usize::from(matches!(done.outcome, SendOutcome::Sent));
            taken.updated += 1;
            s.graph_index = Default::default();
        }
    }
    errors.extend(refused.iter().cloned());
    s.graph_said.entry(account).or_default().extend(refused);
    if let Some(listing) = &result.listing {
        take_listing(&mut s.mailbox, account, listing, &mut taken);
        mark_own(&mut s.mailbox, account, &taken.own);
        errors.extend(graph_down::gone_with_folders(s, account, listing));
        if listing.complete {
            s.graph_listed_short.remove(&account);
        } else {
            s.graph_listed_short.insert(account);
        }
    }
    // Mail down (R3.2): each page with its link; what is still gone once every folder is done.
    let mut down = Down::of_run(s, account);
    let mut index = std::mem::take(&mut s.graph_index);
    for page in &result.pages {
        graph_down::take_page(&mut s.mailbox, &mut index, account, page, &mut down);
    }
    s.graph_index = index;
    s.filled.append(&mut down.filled);
    // (The Inbox pass is a download of its own for what the account had.)
    down.end_piece(s, account, result.partial && !result.inbox_pass_end);
    // The conversations of mail listed before they were asked for (#795).
    let threaded = super::thread_ids::take(&mut s.mailbox, account, &result.threads);
    // A renamed category, given to the mail that isn't kept here (#851): what is done no longer
    // holds the old name's deletion, and what the server wouldn't change is said.
    let mut renamed = false;
    // How many messages it reached in all, the runs before with this one, once it is done.
    let mut renamed_in_all = 0u32;
    if let Some(came) = &result.renamed {
        let mut came = came.clone();
        came.tidy();
        if came.done {
            renamed_in_all = s.mailbox.renamed_before(account, true, &came).saturating_add(came.changed);
        }
        let before = s.mailbox.category_sweeps.get(&account).cloned();
        if let Some(line) = s.mailbox.take_renamed(account, true, &came) {
            errors.push(line);
        }
        renamed = s.mailbox.category_sweeps.get(&account) != before.as_ref();
    }
    // A rule moved new mail out of the account (#567). An undo of a step from before goes back to
    // a mailbox that never had it, and keeps only the Microsoft accounts' mail as it is now: once
    // the server's copy is removed, the mail would be gone for good. Until an undo leaves alone
    // what arrived after its step (#605), there is no going back past it.
    if down.left > 0 {
        s.forget_history();
    }
    // (Not after a listing cut short: what left a folder may be in one it missed, #305.)
    if result.whole && !result.inbox_pass && !s.graph_listed_short.contains(&account) {
        let since = s.mailbox.listed_since(account, s.now());
        graph_down::sweep(&mut s.mailbox, account, since, &mut down);
        // Every folder read and none passed over: the full sweep is done for the hour (#276).
        if !result.partial && result.timings.skipped == 0 {
            let now = s.now();
            s.graph_swept.insert(account, now);
            // What was set aside with a folder the server no longer lists and wasn't seen in
            // another; not after a run that passed a folder over, which may be where it went.
            down.removed += s.mailbox.forget_gone_with_folders(account);
            s.graph_aside_full.remove(&account);
        }
    }
    // A full run that ended without every folder read counts against the mail set aside.
    // lean: in memory, one count per account; a persisted back-off if sessions get long.
    if !result.partial
        && !result.inbox_pass
        && !result.whole
        && result.timings.skipped == 0
        && s.mailbox.gone_with_folders.keys().any(|(a, _)| *a == account)
    {
        let n = s.graph_aside_full.entry(account).or_insert(0);
        *n = n.saturating_add(1);
    }
    // A shared mailbox is named as its server names it, once its Sent Items say so (#70).
    let named = s.mailbox.name_shared_from_sent(account);
    if taken != Taken::default() || down.took_anything() || !result.pages.is_empty() || named || threaded || renamed {
        s.mailbox_changed();
    }
    // The view stays on a folder that is there.
    if s.mailbox.folder(s.view.folder).is_none() {
        s.view.folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap_or(0);
        s.sel.messages.clear();
    }
    // Send/Receive Progress: where the run is, what it brought, what went wrong.
    let step = match (&result.progress, &result.listing, result.sent.is_empty()) {
        // A renamed category on its way to the mail that isn't kept here (#851).
        _ if let Some(renaming) = result.renaming.filter(|_| result.partial) => {
            Some((SyncPhase::Renaming, String::new(), renaming.done.min(renaming.total), renaming.total))
        }
        (Some(progress), ..) => {
            let name = s.mailbox.folder_by_server(account, &progress.folder).and_then(|f| s.mailbox.folder(f)).map(|f| f.name.as_str());
            let phase = if result.inbox_pass { SyncPhase::Inbox } else { SyncPhase::NewMail };
            Some((phase, sync_progress::shown(name.unwrap_or_default()), progress.read.min(progress.total), progress.total))
        }
        (None, Some(_), _) => Some((SyncPhase::Folders, String::new(), 0, 0)),
        (None, None, false) => Some((SyncPhase::Sending, String::new(), 0, 0)),
        (None, None, true) => result.inbox_pass.then(|| (SyncPhase::Inbox, String::new(), 0, 0)),
    };
    let folders = result.progress.as_ref().map(|p| (p.number, p.folders));
    // (The Inbox pass is never the end of the account's part of the run.)
    let last = !result.partial && !result.inbox_pass;
    if last {
        // What nothing will answer any more is let go of (#30).
        super::mail::check_again::settle(&mut s.mailbox);
        errors.extend(super::graph_place::unreadable_waiting(s, account));
        errors.extend(super::graph_place::held_for_this_computer(s, account));
    }
    let piece = Piece { step, folders, new: down.new, sent, problems: &errors, last, stopped: result.stopped, timings: Some(&result.timings) };
    s.sync_progress.take(account, piece);
    // Full messages: counting them goes through every message, so a run's pages are counted at
    // most once a second while it goes on, and exactly when the account's part of it ends.
    let now = s.now();
    if result.whole || (last && !result.pages.is_empty()) {
        s.sync_progress.count_full(&s.mailbox, account, now);
    } else if !result.pages.is_empty() {
        s.sync_progress.count_full_now_and_then(&s.mailbox, account, now);
    } else if last {
        s.sync_progress.count_full_if_due(&s.mailbox, account, now);
    }
    let summary = match (errors.first(), taken.pushed + taken.added + taken.updated + taken.removed) {
        (Some(e), _) => e.clone(),
        (None, 0) => "Up to date".to_string(),
        (None, _) => "Folders up to date".to_string(),
    };
    match (&result.progress, result.partial) {
        // Under way: how far it has got.
        (Some(progress), true) => s.sync_status = graph_down::progress_words(&s.mailbox, account, progress, s.interface_language),
        (_, true) => {
            if let Some(renaming) = result.renaming {
                let (done, total) = (renaming.done.min(renaming.total).to_string(), renaming.total.to_string());
                let template = s.interface_language.t("Renaming a category on the server: {done} of {total} messages");
                s.sync_status = mailcraft_i18n::fmt(template, &[("done", &done), ("total", &total)]);
            }
        }
        (_, false) => {
            let t = s.local_now();
            // What the server refused in this run, said once, ahead of anything else.
            let refused = s.graph_said.remove(&account).unwrap_or_default();
            let lang = s.interface_language;
            let said = if !refused.is_empty() {
                refused.join(" ")
            } else if result.stopped && errors.is_empty() {
                lang.t("Stopped; carries on from here next time").to_string()
            } else if errors.is_empty()
                && let Some(n) = Some(renamed_in_all).filter(|n| *n > 0)
            {
                let template = lang.tn(
                    u64::from(n),
                    "The category was renamed on {n} message on the server",
                    "The category was renamed on {n} messages on the server",
                );
                mailcraft_i18n::fmt(template, &[("n", &n.to_string())])
            } else if errors.is_empty() {
                (if summary == "Up to date" { lang.t("Up to date") } else { lang.t("Folders up to date") }).to_string()
            } else {
                summary.clone()
            };
            s.sync_status = format!("{said} — {}", s.time_said(t));
        }
    }
    Ok(json!({
        "pushed": taken.pushed,
        "added": taken.added,
        "updated": taken.updated,
        "removed": taken.removed,
        "errors": errors,
        "busyFor": result.busy_for,
        "complete": result.listing.as_ref().map(|l| l.complete),
        "new": down.new,
        "changed": down.changed,
        "gone": down.gone,
        "removedMessages": down.removed,
        "summary": summary,
    }))
}

/// A folder's name as the owner reads it, for a line about it.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(80).collect()
}

/// Take in what became of a run's changes of folders, for a Microsoft and an Exchange server account
/// alike. Answers what to tell the owner.
///
/// A folder whose move was refused goes back into its old parent, which may have been moved into it
/// here meanwhile, and that move not answered (#3304). The server can't make that one: it has them
/// the other way round. So that folder goes back too ([`Mailbox::untangle_folders`]), and that is said.
pub(super) fn changes_done(
    mb: &mut Mailbox,
    account: Id,
    changes: &[FolderChangeDone],
    lang: mailcraft_i18n::Lang,
    taken: &mut Taken,
) -> Vec<String> {
    let mut said: Vec<String> = changes.iter().filter_map(|done| change_done(mb, account, &done.change, &done.outcome, lang, taken)).collect();
    if changes.is_empty() {
        return said;
    }
    for id in mb.untangle_folders() {
        let Some((name, place)) = mb.folder(id).map(|f| (shown(&f.name), f.place)) else { continue };
        mb.put_back_in_place(id, place);
        taken.updated += 1;
        let line = lang.t("Couldn't move the folder \"{name}\" on the server: the folder it was moved into is still inside it there");
        said.push(mailcraft_i18n::fmt(line, &[("name", &name)]));
    }
    said
}

/// Take in what became of one change. Answers what to tell the owner, when there is something.
fn change_done(
    mb: &mut Mailbox,
    account: Id,
    change: &FolderChange,
    outcome: &ChangeOutcome,
    lang: mailcraft_i18n::Lang,
    taken: &mut Taken,
) -> Option<String> {
    let mine = |mb: &Mailbox, id: Id| mb.folder(id).is_some_and(|f| f.account == account);
    match (change, outcome) {
        (FolderChange::Delete { id, shown: what }, ChangeOutcome::NotShown { items }) => {
            // The server holds there what the owner hadn't seen (AU3-H7): it wasn't asked to delete
            // it, and the listing brings the folder back here with it. Deleting it again asks again.
            mb.queued.retain(|q| !matches!(q, Queued::DeleteFolder { account: a, id: queued, .. } if *a == account && queued == id));
            let name = if what.name.trim().is_empty() { lang.t("(no name)").to_string() } else { shown(&what.name) };
            let line = lang.tn(
                u64::from(*items),
                "The folder \"{name}\" wasn't deleted: the server has {n} new item in it that you hadn't seen. It comes back with it; delete it again if you still want it gone.",
                "The folder \"{name}\" wasn't deleted: the server has {n} new items in it that you hadn't seen. It comes back with them; delete it again if you still want it gone.",
            );
            Some(mailcraft_i18n::fmt(line, &[("name", &name), ("n", &items.to_string())]))
        }
        (FolderChange::Delete { id, .. }, ChangeOutcome::Done { .. } | ChangeOutcome::Gone) => {
            mb.queued.retain(|q| !matches!(q, Queued::DeleteFolder { account: a, id: queued, .. } if *a == account && queued == id));
            taken.pushed += 1;
            None
        }
        (FolderChange::Delete { id, .. }, ChangeOutcome::Refused { why } | ChangeOutcome::OwnFolder { why }) => {
            // The server keeps it: the listing brings it back here (marked as the server's own
            // when that is why, #1069: `taken.own`).
            mb.queued.retain(|q| !matches!(q, Queued::DeleteFolder { account: a, id: queued, .. } if *a == account && queued == id));
            if matches!(outcome, ChangeOutcome::OwnFolder { .. }) && taken.own.len() < MAX_FOLDER_CHANGES {
                taken.own.push(id.clone());
            }
            Some(format!("Couldn't delete a folder on the server: {why}"))
        }
        (FolderChange::Create { folder, name, .. }, ChangeOutcome::Done { folder: there }) => {
            // Made already (an earlier answer that is taken in twice), or one this mailbox has; or
            // one whose deletion waits, which would take the new one with it (#3382).
            let going = |q: &Queued| matches!(q, Queued::DeleteFolder { account: a, id, .. } if *a == account && *id == there.id);
            if !mine(mb, *folder) || mb.folder_by_server(account, &there.id).is_some() || mb.queued.iter().any(going) {
                return None;
            }
            // Made where it is now: a move made here before it was made waits on nothing (#1960).
            let made_here = mb.folder(*folder).and_then(|f| parent_on_server(mb, f)).as_deref() == Some(there.parent.as_str());
            let f = mb.folder_mut(*folder).ok()?;
            if f.server.is_some() {
                return None;
            }
            if made_here {
                f.forget_move();
            } else {
                // (Made where it was sent, and moved here since: that move waits. A place kept from
                // before the folder was sent lay among other folders, so a refusal puts it back
                // among the server's by its name, #1960.)
                f.place_before_move = None;
                f.move_waiting = true;
            }
            // Named as the server named it (a folder it had already, in another case), unless it
            // was renamed here meanwhile: that goes up next time.
            if f.name == *name {
                f.name = there.name.clone();
            }
            f.server = Some(ServerFolder {
                id: there.id.clone(),
                name: there.name.clone(),
                parent: there.parent.clone(),
                delta: String::new(),
                caught_up: false,
                round_ended: false,
                counts: None,
                sync_state: String::new(),
                well_known: false,
                relist: false,
                relist_gen: 0,
            });
            taken.pushed += 1;
            None
        }
        (FolderChange::Create { name, .. }, ChangeOutcome::Refused { why } | ChangeOutcome::OwnFolder { why }) => {
            Some(format!("Couldn't make the folder \"{}\" on the server: {why}", shown(name)))
        }
        (FolderChange::Move { id, name, .. }, ChangeOutcome::Done { folder: there })
            if *id == there.id && mb.folder_by_server(account, id).is_none() =>
        {
            taken.pushed += usize::from(delete_where_it_went(mb, account, there, name));
            None
        }
        (FolderChange::Rename { folder, .. } | FolderChange::Move { folder, .. }, ChangeOutcome::Done { folder: there }) => {
            let f = mb.folder_mut(*folder).ok().filter(|f| f.account == account)?;
            let server = f.server.as_mut().filter(|server| server.id == there.id)?;
            match change {
                FolderChange::Rename { .. } => server.name = there.name.clone(),
                _ => {
                    server.parent = there.parent.clone();
                    f.forget_move();
                }
            }
            taken.pushed += 1;
            None
        }
        (
            FolderChange::Rename { folder, .. } | FolderChange::Move { folder, .. },
            ChangeOutcome::Refused { why } | ChangeOutcome::OwnFolder { why },
        ) => {
            // Put back to how the server has it, its place and its name (a move into Deleted Items
            // may have numbered it; a rename sent before the move is the server's name by now),
            // and said once (#1069). Only one the server says is its own (`OwnFolder`, its own
            // code for it) is marked so, and isn't offered for renaming, moving or deleting
            // again: a bare refusal (a 403 may pass) leaves it the owner's.
            let own = matches!(outcome, ChangeOutcome::OwnFolder { .. });
            let here = mb.folder(*folder).filter(|f| f.account == account)?;
            let server = here.server.clone()?;
            // What the owner did to it after this was asked for isn't what was refused: it stays,
            // and the next run asks for it (#3530). (Not for the server's own: it refuses that too.)
            let (FolderChange::Rename { name, .. } | FolderChange::Move { name, .. }) = change else { return None };
            let renamed_since = !own && !name.is_empty() && here.name != *name;
            let elsewhere = |parent: &String| moved_here(mb, here) && parent_on_server(mb, here).as_ref() != Some(parent);
            let moved_since = !own && matches!(change, FolderChange::Move { parent, .. } if elsewhere(parent));
            let back = if server.parent.is_empty() { None } else { mb.folder_by_server(account, &server.parent) };
            let f = mb.folder_mut(*folder).ok()?;
            if own && let Some(kept) = f.server.as_mut() {
                kept.well_known = true;
            }
            // (One moved again keeps its name too: a rename beside the move has an answer of its own.)
            if !(renamed_since || moved_since) && (f.kind == FolderKind::Custom || matches!(change, FolderChange::Rename { .. })) {
                f.name = server.name.clone();
            }
            let mut put_back = None;
            // (A refused rename is said by the name asked for; a refused move by the folder's own.)
            let said = match change {
                FolderChange::Rename { .. } => format!("Couldn't rename the folder \"{}\" on the server: {why}", shown(name)),
                _ if moved_since => format!("Couldn't move the folder \"{}\" on the server: {why}", shown(&f.name)),
                _ => {
                    // (Back in its old place too, #1514, as it was before the first move: the
                    // place it has now is its new siblings', #1960.)
                    let saved = f.place_before_move.take();
                    if f.parent != back {
                        put_back = Some(saved);
                    }
                    f.set_parent(back);
                    f.forget_move();
                    // (Its server has it in a folder that isn't here, deleted for good meanwhile, say:
                    // it counts as at the top there too, as in a listing (#1108), or it would go up as
                    // moved there. It is listed again where it lies when that folder comes back.)
                    if back.is_none()
                        && let Some(kept) = f.server.as_mut()
                    {
                        kept.parent.clear();
                    }
                    format!("Couldn't move the folder \"{}\" on the server: {why}", shown(&f.name))
                }
            };
            if let Some(saved) = put_back {
                mb.put_back_in_place(*folder, saved);
            }
            taken.updated += 1;
            Some(said)
        }
        // Gone from the server: the listing takes it away here. (Only a deletion is answered
        // `NotShown`.)
        (_, ChangeOutcome::Gone | ChangeOutcome::NotShown { .. }) => None,
    }
}

/// The server moved a folder that was deleted for good here while that move was on its way. It was
/// to go with the folder it lay in there, which no longer holds it ([`Mailbox::delete_folder`]), so
/// it is deleted where it lies now, unless that goes too. As for the other, only with what the
/// owner had of it, and said by its own `name`. Whether its deletion is new.
fn delete_where_it_went(mb: &mut Mailbox, account: Id, there: &GraphFolder, name: &str) -> bool {
    let mut waiting = mb.queued.iter().rev().filter_map(|q| match q {
        Queued::DeleteFolder { account: a, id, shown } if *a == account => Some((id, shown)),
        _ => None,
    });
    if waiting.clone().any(|(id, _)| *id == there.id) {
        return false;
    }
    let (folder, parent) = (Shown::key(&there.id), Shown::key(&there.parent));
    let Some(shown) = waiting.find(|(_, shown)| shown.folders.contains(&folder)).map(|(_, shown)| shown.clone()) else { return false };
    if shown.folders.contains(&parent) {
        return false;
    }
    mb.queued.push(Queued::DeleteFolder { account, id: there.id.clone(), shown: shown.named(name) });
    true
}

/// Drops the deletions queued of `account`'s folders whose server ids are in `own`, the server's
/// own folders (#756, #779): the server keeps them, and would be asked every run.
pub(super) fn drop_own_deletes(mb: &mut Mailbox, account: Id, own: &HashSet<String>) {
    mb.queued.retain(|q| !matches!(q, Queued::DeleteFolder { account: a, id, .. } if *a == account && own.contains(id)));
}

/// What waits to be deleted for good on `account`'s server.
pub(super) struct Going {
    /// The folders the server is to be asked to delete, by server id.
    ids: HashSet<String>,
    /// Those and the ones that go with them, as [`Shown::key`]s.
    all: HashSet<u64>,
}

impl Going {
    pub(super) fn of(mb: &Mailbox, account: Id) -> Going {
        let (mut ids, mut all) = (HashSet::new(), HashSet::new());
        for queued in &mb.queued {
            let Queued::DeleteFolder { account: whose, id, shown } = queued else { continue };
            if *whose == account {
                all.insert(Shown::key(id));
                all.extend(shown.folders.iter().copied());
                ids.insert(id.clone());
            }
        }
        Going { ids, all }
    }

    /// Whether the server's folder `id` goes, or lay in one that does when it was deleted here.
    pub(super) fn has(&self, id: &str) -> bool {
        !self.all.is_empty() && self.all.contains(&Shown::key(id))
    }
}

/// Take in every folder the server listed, by server id (a JMAP server's too: its mailboxes are
/// known by their ids as Graph's folders are).
pub(super) fn take_listing(mb: &mut Mailbox, account: Id, listing: &FolderListing, taken: &mut Taken) {
    let snoozed = snoozed_goes(mb, account, listing);
    release_outbox(mb, account, listing, taken);
    // A deletion an earlier version queued of a folder that is the server's own: the server
    // keeps it, and would be asked every run (#756).
    // (Marked by the listing, or earlier: `update` keeps the mark whatever one listing says.)
    let kept = mb.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref()).filter(|s| s.well_known).map(|s| s.id.as_str());
    let own: HashSet<String> = listing.folders.iter().filter(|l| l.well_known).map(|l| l.id.as_str()).chain(kept).map(str::to_owned).collect();
    drop_own_deletes(mb, account, &own);
    let mut going = Going::of(mb, account);
    let mut listed: HashSet<&str> = HashSet::new();
    // The server's folders as this mailbox has them, by server id, as they are found or made.
    let mut here: HashMap<String, Id> =
        mb.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref().map(|s| (s.id.clone(), f.id))).collect();
    // (Told once, before any is found: whether a name is one folder's doesn't change as they are.)
    let alike = Alike::new(mb, account, listing, &here);
    // Parents come first; one whose parent isn't known (yet) goes at the top.
    for there in &listing.folders {
        if there.id.is_empty() || !listed.insert(there.id.as_str()) {
            continue;
        }
        // One deleted for good here whose deletion waits stays gone, with what the server has in it:
        // brought back, it would be deleted all the same, with what the owner put in it since
        // (#3362). One the server keeps is no longer waited for, and comes back.
        let in_going = going.has(&there.parent) && !here.contains_key(&there.parent);
        if !here.contains_key(&there.id) && (in_going || going.ids.contains(&there.id)) {
            going.all.insert(Shown::key(&there.id));
            continue;
        }
        let Some(name) = listed_folder_name(&there.name) else { continue };
        let parent_here = if there.parent.is_empty() { None } else { here.get(&there.parent).copied() };
        // A folder in one this account doesn't have (a calendar, contacts or tasks folder; one that
        // couldn't be read; the root when it couldn't be told) is at the top here, and is kept as
        // at the top on the server too: kept with the parent the server said, the difference
        // would go up as a move of the owner's folder to the top of the mailbox (#1108).
        // (But one the owner moved out of a folder that goes: its move still waits, and would be
        // forgotten, #3362.)
        let moved_out = in_going && here.get(&there.id).and_then(|id| mb.folder(*id)).is_some_and(|f| moved_here(mb, f));
        let unplaced;
        let there = if !there.parent.is_empty() && parent_here.is_none() && !moved_out {
            unplaced = GraphFolder { parent: String::new(), ..there.clone() };
            &unplaced
        } else {
            there
        };
        let found = here.get(&there.id).copied().or_else(|| adopt(mb, account, there, parent_here, &name, &alike));
        match found {
            Some(id) => {
                if update(mb, id, there, &name, parent_here) {
                    taken.updated += 1;
                }
                here.insert(there.id.clone(), id);
            }
            None => {
                let id = mb.alloc_id();
                mb.folders.push(Folder {
                    id,
                    account,
                    parent: parent_here,
                    name: name.clone(),
                    kind: there.kind,
                    server: Some(ServerFolder {
                        id: there.id.clone(),
                        name,
                        parent: there.parent.clone(),
                        well_known: there.well_known,
                        ..Default::default()
                    }),
                    ..Default::default()
                });
                here.insert(there.id.clone(), id);
                taken.added += 1;
            }
        }
    }
    // What a complete listing doesn't have, the server doesn't: gone here too, with its mail. A
    // listing that was cut short removes nothing.
    if listing.complete {
        let gone: Vec<Id> = mb
            .folders
            .iter()
            .filter(|f| f.account == account && f.server.as_ref().is_some_and(|s| !listed.contains(s.id.as_str())))
            .map(|f| f.id)
            .collect();
        taken.removed += gone.len();
        // Mail moved in that the server wasn't given yet isn't in the folder there: it goes back
        // to where it came from, not with the folder (#451).
        super::graph_place::put_back_waiting(mb, |mb, a, message| a == account && mb.message(message).is_some_and(|m| gone.contains(&m.folder)));
        // Its mail the server knows is set aside, not dropped: moved into another folder before
        // this one was deleted (a mailbox sorted anew), it is seen there later in the run and
        // is the same message, not a new one to download again; the rest goes at the end of it.
        // Only a Microsoft account's: JMAP accounts and Exchange archives take their listings
        // here too, but their runs end in sweeps of their own, which would never let go of it.
        if mb.account(account).is_some_and(|a| a.kind == AccountKind::Microsoft) {
            mb.set_aside_gone_with_folders(account, &gone);
        }
        mb.remove_folders(&gone);
        taken.removed += super::graph_switch::sweep_unlisted(mb, account);
    }
    if let Some(name) = snoozed {
        mb.follow_snoozed_folder(account, &name);
    }
    taken.came_back |= keep_what_came_back(mb, account);
}

/// Before `listing` takes the Snoozed folder of `account` away, because the server doesn't have it
/// by the id it had: the snoozes in it are kept, for should the server have given its folders and
/// messages new ids they come down again (#949). The folder's name, to know it by then.
pub(super) fn snoozed_goes(mb: &mut Mailbox, account: Id, listing: &FolderListing) -> Option<String> {
    let folder = mb.snoozed_folder(account).and_then(|id| mb.folder(id))?;
    let listed = folder.server.as_ref().is_some_and(|s| listing.folders.iter().any(|l| l.id == s.id));
    // (One waiting for its first listing since the switch from IMAP may go too: `sweep_unlisted`.)
    if !listing.complete || listed || (folder.server.is_none() && !folder.awaiting_listing) {
        return None;
    }
    let name = folder.name.clone();
    mb.keep_snoozes(account);
    Some(name)
}

/// A folder that is here again, moved out of one whose deletion waits by another program, no longer
/// goes with that one: the owner sees it, so should it be moved back in, the server keeps both. The
/// deletion waits on, after the mailbox is opened again too ([`Mailbox::repair`] calls off one that
/// was to take a folder that is here). Whether there was one.
fn keep_what_came_back(mb: &mut Mailbox, account: Id) -> bool {
    if !mb.queued.iter().any(|q| matches!(q, Queued::DeleteFolder { account: a, .. } if *a == account)) {
        return false;
    }
    let here: HashSet<u64> =
        mb.folders.iter().filter(|f| f.account == account).filter_map(|f| f.server.as_ref()).map(|s| Shown::key(&s.id)).collect();
    let mut back = false;
    for queued in &mut mb.queued {
        if let Queued::DeleteFolder { account: a, shown, .. } = queued
            && *a == account
        {
            let all = shown.folders.len();
            shown.folders.retain(|key| !here.contains(key));
            back |= shown.folders.len() != all;
        }
    }
    back
}

/// The Outbox here is the queue mail is sent from; it follows no folder of the server (AU2-V2).
/// 0.8.0 and before bound it to the server's Outbox, whose items were then sent from here with
/// the owner's rights. A listing that now has that folder as a folder like another lets go of the
/// bond; so does a complete one that leaves it out (an empty server Outbox isn't listed, so that
/// the folder pane doesn't show two), which would otherwise take this Outbox away with what waits
/// in it. What the server delivered into it is forgotten here (it comes down again into the
/// server's Outbox as a folder of its own) and is not sent.
fn release_outbox(mb: &mut Mailbox, account: Id, listing: &FolderListing, taken: &mut Taken) {
    let let_go = |server: &str| {
        let mut there = listing.folders.iter().filter(|l| l.id == server).peekable();
        if there.peek().is_none() { listing.complete } else { there.any(|l| l.kind != FolderKind::Outbox) }
    };
    let bound: Vec<Id> = mb
        .folders
        .iter()
        .filter(|f| f.account == account && f.kind == FolderKind::Outbox)
        .filter(|f| f.server.as_ref().is_some_and(|s| let_go(&s.id)))
        .map(|f| f.id)
        .collect();
    for folder in bound {
        let delivered: Vec<Id> = mb.messages_in(folder).filter(|m| super::graph_send::from_server(m)).map(|m| m.id).collect();
        for id in delivered {
            let _ = mb.forget_message(id);
        }
        if let Ok(f) = mb.folder_mut(folder) {
            f.server = None;
            taken.updated += 1;
        }
    }
}

/// What can't be told apart by name in one place (#454): the server's folders there that are one
/// name once cleaned (`Reports` beside `Reports `), and the folders here waiting for their first
/// listing since the account was switched from IMAP that are one name beside each other (as this
/// version cleans the names an earlier one kept). Such a folder here was named after IMAP's list,
/// cleaned, and numbered apart in the order IMAP listed them, so which of the server's folders it
/// is can't be told: it isn't taken for any, and once a complete listing has come it goes as one
/// the listing doesn't have does ([`super::graph_switch::sweep_unlisted`]), rather than its
/// favourite mark and the rules that file into it going to another folder.
struct Alike<'a> {
    /// The server's folders, by id.
    there: HashSet<&'a str>,
    /// The folders here.
    here: HashSet<Id>,
}

impl<'a> Alike<'a> {
    /// `here`: the server's folders this mailbox has, by server id, before `listing` is taken in.
    fn new(mb: &Mailbox, account: Id, listing: &'a FolderListing, here: &HashMap<String, Id>) -> Self {
        // Each in the place `take_listing` gives it: under its parent when that is known by then,
        // else at the top.
        let (mut seen, mut placed): (HashSet<&str>, HashSet<&str>) = (HashSet::new(), HashSet::new());
        let mut there: HashMap<(&str, String), HashSet<&str>> = HashMap::new();
        for l in &listing.folders {
            if l.id.is_empty() || !seen.insert(l.id.as_str()) {
                continue;
            }
            let Some(name) = listed_folder_name(&l.name) else { continue };
            let known = l.parent.is_empty() || placed.contains(l.parent.as_str()) || here.contains_key(&l.parent);
            there.entry((if known { l.parent.as_str() } else { "" }, name.to_lowercase())).or_default().insert(l.id.as_str());
            placed.insert(l.id.as_str());
        }
        let mut here: HashMap<(Option<Id>, String), Vec<Id>> = HashMap::new();
        for f in mb.folders.iter().filter(|f| f.account == account && f.server.is_none() && f.awaiting_listing) {
            here.entry((f.parent, f.name.to_lowercase())).or_default().push(f.id);
        }
        Alike {
            there: there.into_values().filter(|ids| ids.len() > 1).flatten().collect(),
            here: here.into_values().filter(|ids| ids.len() > 1).flatten().collect(),
        }
    }
}

/// A folder of this mailbox that a listed one is, though it has no server id yet: the special
/// folder of its kind, or a folder made here of the same name in the same place (made on the
/// server by a run whose answer was lost, or made in both places, or kept from before the account
/// was switched from IMAP when that name is one folder's in both places, `alike`).
fn adopt(mb: &Mailbox, account: Id, there: &GraphFolder, parent_here: Option<Id>, name: &str, alike: &Alike) -> Option<Id> {
    let unsynced = |f: &&Folder| f.account == account && f.server.is_none();
    if there.kind != FolderKind::Custom {
        return mb.folders.iter().filter(unsynced).find(|f| f.kind == there.kind).map(|f| f.id);
    }
    let name = name.to_lowercase();
    // An Exchange server account's Archive is the folder of that name at the top, when the server
    // has one (E8).
    let exchange = mb.account(account).is_some_and(|a| a.kind == AccountKind::Exchange);
    mb.folders
        .iter()
        .filter(unsynced)
        .find(|f| {
            // One made here has on the server the name it was sent: one the server names
            // otherwise, listed here by its name cleaned, is another folder, however alike (#454).
            // (One from before the switch was named after IMAP's list, cleaned the same way: it is
            // the server's folder of that name when only one is so named, there and here.)
            f.parent == parent_here
                && (!there.name_cleaned || f.awaiting_listing)
                && !(f.awaiting_listing && (alike.there.contains(there.id.as_str()) || alike.here.contains(&f.id)))
                && f.name.to_lowercase() == name
                && (f.kind == FolderKind::Custom || (exchange && f.kind == FolderKind::Archive && parent_here.is_none() && !f.awaiting_listing))
        })
        .map(|f| f.id)
}

/// Bring the folder `id` in step with what the server listed of it: its name and its place, but
/// for what was changed here since the server last said (that goes up with the next run). Whether
/// anything changed here.
fn update(mb: &mut Mailbox, id: Id, there: &GraphFolder, name: &str, parent_here: Option<Id>) -> bool {
    let Some(f) = mb.folder(id) else { return false };
    let before = f.clone();
    let last = f.server.clone().unwrap_or_default();
    // (One of the server's own folders is never renamed or moved here: a change left by an
    // earlier version is undone.)
    let own = there.well_known || last.well_known;
    let renamed_here = f.server.is_some() && !own && f.name != last.name;
    let moved_here = !own && moved_here(mb, f);
    // A place it can be: known here (or the top), and not inside itself (a move made here may
    // not have reached the server yet).
    let can_go = (there.parent.is_empty() || parent_here.is_some()) && !parent_here.is_some_and(|p| mb.subtree(id).contains(&p));
    let Ok(f) = mb.folder_mut(id) else { return false };
    if !renamed_here {
        f.name = name.to_string();
    }
    if !moved_here && can_go {
        f.set_parent(parent_here);
        // (No move of this computer's is waiting on the server: nothing to put back, #1960.)
        f.forget_move();
    } else if moved_here && can_go && f.parent == parent_here {
        // (The server has the move made here, though its answer was lost: nothing waits, #1960.)
        f.forget_move();
    } else if moved_here && there.parent != last.parent {
        // (The server moved it elsewhere meanwhile: the place kept was among other folders, so a
        // refusal puts it among the new ones by its name, #1960. The move made here still waits,
        // so a later move here doesn't keep a place among folders of this computer's either.)
        f.place_before_move = None;
        f.move_waiting = true;
    }
    if f.kind == FolderKind::Custom && there.kind != FolderKind::Custom {
        f.kind = there.kind;
    }
    // Found: the server's folder from now on (R3.7).
    f.awaiting_listing = false;
    f.server = Some(ServerFolder {
        id: there.id.clone(),
        name: name.to_string(),
        parent: there.parent.clone(),
        delta: last.delta,
        caught_up: last.caught_up,
        round_ended: last.round_ended,
        counts: last.counts,
        // (An Exchange server account's folder goes on from its sync state; the other kinds have none.)
        sync_state: last.sync_state,
        // (Once the server's own, always: one odd answer doesn't clear it.)
        well_known: own,
        relist: last.relist,
        relist_gen: last.relist_gen,
    });
    *f != before
}

#[cfg(test)]
#[path = "graph_mail_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "graph_well_known_tests.rs"]
mod well_known_tests;

#[cfg(test)]
#[path = "graph_delete_shown_tests.rs"]
mod delete_shown_tests;

#[cfg(test)]
#[path = "graph_sweep_tests.rs"]
mod sweep_tests;

#[cfg(test)]
#[path = "graph_folder_gone_tests.rs"]
mod folder_gone_tests;

#[cfg(test)]
#[path = "graph_inbox_first_tests.rs"]
mod inbox_first_tests;

#[cfg(test)]
#[path = "graph_own_folder_tests.rs"]
mod own_folder_tests;

#[cfg(test)]
#[path = "graph_folder_names_tests.rs"]
mod folder_names_tests;
