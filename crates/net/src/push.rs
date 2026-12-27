// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pushing the changes made here to the IMAP server: flags, moves and deletions
//! ([`SyncRequest::ops`]), one source mailbox at a time, and then the messages moved or copied
//! into the account from elsewhere ([`SyncRequest::places`], #451), before anything is
//! downloaded.
//!
//! Mail is never lost to a push. A message leaves a mailbox only by UID MOVE, or, on a server
//! without it, once its copy is in the other mailbox. A message is removed for good only when
//! the owner deleted it, and then by its UID (UID EXPUNGE, RFC 4315); a server that can't do
//! that keeps it marked `\Deleted`, for the mailbox-wide EXPUNGE would take what other programs
//! marked too. A change is only made in a mailbox whose `UIDVALIDITY` is the one the UIDs were
//! learned under, and when a step fails the rest of that mailbox's changes wait for the next run.
//!
//! Gmail (which says so with `X-GM-EXT-1`) keeps mail under labels, which IMAP shows as
//! mailboxes, and every message that is not in the trash in its mailbox of all mail (`\All`,
//! `[Gmail]/All Mail`). Archiving there takes the Inbox label away: a message archived here is
//! moved to all mail when the server has no mailbox for archived mail, and no label is made for
//! it. Expunging a message from a label only takes that label away, so a message deleted for good
//! here is moved to the trash first and expunged there.

use std::collections::{BTreeMap, HashMap, HashSet};

use mailcraft_mime::PLACE_HEADER;
use mailcraft_mime_model::WriteOptions;
use mailcraft_model::sync::{
    Created, Deleted, FlagsPushed, ImapPlace, MAX_PLACES, Moved, Placed, RemoteFlags, RemoteOp, SyncRequest, SyncResult, SyncStage, SyncStep,
};
use mailcraft_model::{FolderKind, Id};
use mailcraft_proto::ProtoError;
use mailcraft_proto::imap::{Copied, Imap, Mailbox, Namespace, decode_utf7, encode_utf7, searchable, uid_sets};

use crate::sync::{Run, because, label, shown, subject_said};
use crate::transport::Stream;
use crate::{NetError, kinds};
use mailcraft_i18n::{Arg, Text, said};

/// Most changes pushed in one run; the rest waits for the next one.
const MAX_OPS: usize = 10_000;
/// Deepest a mailbox is made below one the server has.
const MAX_LEVELS: usize = 32;
/// Most messages with a placed message's `Message-ID` that are looked at to find its copy; and in
/// [`Push::holds_mail_of`], most places and moved messages looked for, and most messages a search
/// for a moved one's `Message-ID` finds that are read, each. Not the mailboxes the moved ones
/// left: up to as many as the push moves from ([`MAX_OPS`]) are opened to see which are still
/// there, until this many moved ones have been searched for.
const MAX_LOOKED_AT: usize = 3;
/// Longest marker a copy carries (the engine's are far shorter).
const MAX_MARKER: usize = 200;

/// Messages that moves of this run put into mailboxes, by the mailbox's name here: the
/// `UIDVALIDITY` the server gave with their new UIDs, and those UIDs. The download takes them
/// for known instead of fetching them again.
pub(crate) type Arrived = HashMap<String, Vec<(u32, u32)>>;

/// Push the request's changes. What went through is noted in the run's answer (`flagged`,
/// `moved`, `deleted`, `created`), what didn't in its `errors`, and handed over after each
/// mailbox: the sooner the mailbox here knows a change was made, the less there is for a run
/// that ends early to find done. `None` when the connection was lost.
///
/// A mailbox's changes are made together: a run that is called off stops between two mailboxes,
/// never between a copy and the removal of its original.
pub(crate) fn push<'r>(run: &mut Run<'r>, imap: &mut Imap<Stream<'r>>, mailboxes: &[Mailbox], made: AlreadyMade) -> Option<Arrived> {
    let request = run.request;
    let ops: Vec<&RemoteOp> = request.ops.iter().take(MAX_OPS).collect();
    let mut push = Push {
        // What the list's piece said already (#2036): neither worked out nor said again.
        destinations: made.destinations.into_iter().map(|(folder, there)| (folder, Some(there))).collect(),
        standard: made.standard,
        ..Push::new(request, mailboxes)
    };
    if ops.iter().any(|op| !matches!(op, RemoteOp::Flags { .. })) || !request.places.is_empty() {
        // Asked now: what a server can do is often only told once it knows who is asking.
        match imap.capabilities() {
            Ok(capabilities) => {
                push.can_move = capabilities.iter().any(|c| c == "MOVE");
                push.uidplus = capabilities.iter().any(|c| c == "UIDPLUS");
                push.gmail = capabilities.iter().any(|c| c.eq_ignore_ascii_case("X-GM-EXT-1"));
                if capabilities.iter().any(|c| c == "NAMESPACE") {
                    match imap.namespace() {
                        Ok(Some(ns)) => {
                            push.personal_prefix = ns.prefix;
                            push.personal_delimiter = ns.delimiter;
                        }
                        Ok(None) | Err(ProtoError::Rejected(_)) => {}
                        Err(e) => {
                            run.out.problem(because(said!("Couldn't bring the server up to date"), &e.into()));
                            return None;
                        }
                    }
                }
            }
            // A server that won't say is taken for one that can do neither.
            Err(ProtoError::Rejected(_)) => {}
            Err(e) => {
                run.out.problem(because(said!("Couldn't bring the server up to date"), &e.into()));
                return None;
            }
        }
    }
    // One mailbox after the other, in the order they are first spoken of.
    let mut sources: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for op in &ops {
        if seen.insert(op.mailbox()) {
            sources.push(op.mailbox());
        }
    }
    for remote in sources {
        if run.cancelled() {
            break;
        }
        let here: Vec<&RemoteOp> = ops.iter().copied().filter(|op| op.mailbox() == remote).collect();
        let alive = push.mailbox(run, imap, remote, &here);
        if !alive {
            // Said before the run ends, as it would be at the end of the push.
            push.tell_given(&mut run.out);
        }
        hand_over(run, imap, remote);
        if !alive {
            return None;
        }
    }
    if !request.places.is_empty() && !run.cancelled() {
        let mut alive = push.places(imap, &mut run.out);
        // The copy of a sent message that broke the connection doesn't keep the account's new
        // mail away: the places after it wait for the next run, and this one goes on reading on a
        // fresh connection (#2657 review).
        if !alive && push.sent_copy_broke && !run.cancelled() && run.reconnects < crate::sync::MAX_RECONNECTS {
            run.reconnects += 1;
            match crate::sync::replace_session(run, imap) {
                Ok(()) => alive = true,
                Err(e) => run.out.problem(because(said!("Couldn't bring the server up to date"), &e)),
            }
        }
        if !alive {
            push.tell_given(&mut run.out);
        }
        if run.out.has_news() || !run.out.errors.is_empty() {
            run.hand_over_in(imap, SyncStep::new(SyncStage::Updating, "", 0, 0));
        }
        if !alive {
            return None;
        }
    }
    // A folder whose moved message had gone is told if this run made, for another folder, the
    // mailbox it would be made as.
    if push.tell_given(&mut run.out) {
        run.hand_over_in(imap, SyncStep::new(SyncStage::Updating, "", 0, 0));
    }
    Some(push.arrived)
}

/// The folders made here that wait for a mailbox the server lists already, each with that
/// mailbox (#2036). A run made the mailbox for the mail moved into the folder and ended before
/// what it brought back was kept, so the folder follows nothing yet. It is told so in the piece
/// that hands over the list ([`SyncResult::created`], which the mailbox here takes in before the
/// list), so that no other folder is made here for that mailbox: that folder would take the
/// server's copies of the mail (here twice), and the waiting one could never have its mailbox
/// ("it has another folder of that name" at every run).
///
/// Worked out as the push will ([`Push::name_below`], [`Push::already_there`]) for the moves and
/// places of this run's request into ordinary folders that follow no mailbox, with the server's
/// personal namespace (`personal`, RFC 2342). They are taken in the order the push takes them:
/// the moves by the mailbox they leave, each in the order it is first spoken of, then the places,
/// then the moves out of a mailbox the server doesn't list (the push makes none of them). A
/// mailbox that more than one folder here would be made as (two names here can make one there) is
/// the first one's whose mail it holds ([`Push::holds_mail_of`]): the run that made it made it
/// for the first folder whose mail it came to, which can be a later one, when the messages moved
/// into an earlier one had gone from where they were, say. A copy put there from here, by the
/// marker it carries ([`Push::holds_placed`]), says whose it is before a moved message does
/// ([`Push::holds_moved`]): only that folder's copy carries its marker, while a moved message is
/// known by its Message-ID, which another message can have too (that copy itself, say). When it
/// holds none of theirs, it is the first one's. The push tells the others that the server has
/// another folder of that name.
///
/// A mailbox the server says is for a standard folder's job (`standard`, [`kinds::designated`]),
/// such as its junk, is the list's to give (to the folder of that kind here, when that one follows
/// no other mailbox), unless it holds mail of a folder made here that it would be made for. Then a
/// run that was cut off made it for that folder and put the mail there, and the server took the
/// name for that job (as a server that marks well-known names does): it is that folder's, found as
/// above when more than one would be made as it ([`Push::holds_mail_of`]), as when that run's
/// answer is kept, and the mail is not taken in a second time by the folder of that kind.
/// Only these looks ask the server anything here: in a standard folder's mailbox, and in one the
/// server lists that more than one folder here would be made as. `Err`: the connection went while
/// looking, with the name of the mailbox being read; nothing is decided then.
pub(crate) fn already_made(
    imap: &mut Imap<Stream<'_>>,
    request: &SyncRequest,
    mailboxes: &[Mailbox],
    personal: Option<&Namespace>,
    standard: HashSet<String>,
    jobs: &HashMap<FolderKind, String>,
) -> Result<AlreadyMade, (String, NetError)> {
    let mut push = Push {
        personal_prefix: personal.map(|ns| ns.prefix.clone()).unwrap_or_default(),
        personal_delimiter: personal.and_then(|ns| ns.delimiter),
        standard,
        ..Push::new(request, mailboxes)
    };
    // (A standard folder that follows no mailbox is given the server's mailbox of its kind, as
    // the list gives it (`jobs`, [`Push::job_for`]); Gmail's archive is the push's to work out,
    // for it asks the server first.)
    let unmade: HashSet<Id> = request.folders.iter().filter(|f| f.remote.is_empty() && f.kind == FolderKind::Custom).map(|f| f.id).collect();
    // A move out of a mailbox the push makes nothing in ([`Push::changes_in`]) comes last.
    let (made_now, waiting): (Vec<&RemoteOp>, Vec<&RemoteOp>) = in_push_order(request).into_iter().partition(|op| push.changes_in(op.mailbox()));
    let places = request.places.iter().take(MAX_PLACES).map(|place| (place.to.as_str(), place.to_folder, place.create.as_slice()));
    let mut seen: HashSet<Id> = HashSet::new();
    let mut made = AlreadyMade::default();
    // The folders, in that order, with the mailbox each would be made as, and the name here of
    // the one the server lists under that name.
    let mut waiting_folders: Vec<(Id, String, String, Option<String>)> = Vec::new();
    let mut standard_waiting: Vec<(Id, &str, &[String])> = Vec::new();
    for (to, folder, create) in made_now.into_iter().filter_map(moved).chain(places).chain(waiting.into_iter().filter_map(moved)) {
        if create.is_empty() || !seen.insert(folder) {
            continue;
        }
        // A standard folder that follows no mailbox yet: given its job's mailbox once the waiting
        // ordinary folders have found theirs (below).
        if !unmade.contains(&folder) {
            standard_waiting.push((folder, to, create));
            continue;
        }
        let Ok((raw, remote)) = push.name_below(to, create) else { continue };
        let listed = push.listed_under(&raw, &remote).map(kinds::remote_name);
        waiting_folders.push((folder, raw, remote, listed));
    }
    // The waiting folders by the mailbox the server lists under the name each would be made as,
    // in their order: the ones that could have the same mailbox, found without going through all.
    let mut by_listed: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, (.., listed)) in waiting_folders.iter().enumerate() {
        if let Some(listed) = listed {
            by_listed.entry(listed.as_str()).or_default().push(at);
        }
    }
    // The standard folders' mailboxes that hold none of the mail of the folders that would be made
    // as them: the list's.
    let mut left: HashSet<String> = HashSet::new();
    for (at, (folder, raw, remote, _)) in waiting_folders.iter().enumerate() {
        // Given already: the mailbox an earlier folder here would be made as holds this one's mail.
        if push.destinations.contains_key(folder) {
            continue;
        }
        // This folder and the ones after it that would be made as the mailbox the server lists as
        // `listed`, in their order.
        let candidates = |listed: &str| -> Vec<Id> {
            let after = by_listed.get(listed).into_iter().flatten().filter(|&&i| i > at).filter_map(|&i| waiting_folders.get(i).map(|w| w.0));
            std::iter::once(*folder).chain(after).collect()
        };
        // A standard folder's mailbox is the first of these folders' whose mail it holds.
        let mut owner = None;
        if let Some(there) = push.standard_for(raw, remote, *folder) {
            if left.contains(&there.remote) {
                continue;
            }
            let Some(holder) = push.holds_mail_of(imap, &candidates(&there.remote), &there)? else {
                left.insert(there.remote);
                continue;
            };
            push.standard.remove(&there.remote);
            owner = Some(holder);
        }
        // One that an earlier folder of these has is another's ([`Push::taken`]).
        let Some(Ok(there)) = push.already_there(raw, remote, *folder) else { continue };
        // Any other is the first of these folders' whose mail it holds, when more than one would be
        // made as it; this one's when it holds none of theirs.
        let owner = match owner {
            Some(owner) => owner,
            None => {
                let candidates = candidates(&there.remote);
                if candidates.len() > 1 { push.holds_mail_of(imap, &candidates, &there)?.unwrap_or(*folder) } else { *folder }
            }
        };
        made.created.push(Created { folder: owner, remote: there.remote.clone() });
        push.destinations.insert(owner, Some(there));
    }
    // A standard folder that follows no mailbox yet has the one the list gives its job, never one
    // made beside it under its own name (#1700), unless a waiting ordinary folder above has it
    // ([`Push::taken`]: its mail is there). Nor when the server lists one under the name the
    // folder would be made as that holds the folder's mail: a run cut off made it for the folder
    // and put the mail there (#2036), and the push finds it as before.
    for (folder, to, create) in standard_waiting {
        let Some(there) = push.job_for(folder, jobs) else { continue };
        let named = push.name_below(to, create).ok().and_then(|(raw, remote)| push.listed_under(&raw, &remote)).filter(|m| kinds::selectable(m));
        let named = named.map(|m| Destination { raw: m.raw.clone(), remote: kinds::remote_name(m) }).filter(|n| n.remote != there.remote);
        if let Some(named) = named
            && push.holds_mail_of(imap, &[folder], &named)?.is_some()
        {
            continue;
        }
        made.created.push(Created { folder, remote: there.remote.clone() });
        push.destinations.insert(folder, Some(there));
    }
    made.destinations = push.destinations.into_iter().filter_map(|(folder, there)| Some((folder, there?))).collect();
    made.standard = push.standard;
    Ok(made)
}

/// Where a move goes: as [`RemoteOp::Move`] says it, and the local folder.
fn moved(op: &RemoteOp) -> Option<(&str, Id, &[String])> {
    match op {
        RemoteOp::Move { to, to_folder, create, .. } => Some((to.as_str(), *to_folder, create.as_slice())),
        _ => None,
    }
}

/// The request's changes in the order the push makes them: by the mailbox they are made in, each
/// in the order it is first spoken of (as many as one run makes).
fn in_push_order(request: &SyncRequest) -> Vec<&RemoteOp> {
    let mut ops: Vec<&RemoteOp> = request.ops.iter().take(MAX_OPS).collect();
    let mut first: HashMap<&str, usize> = HashMap::new();
    for op in &ops {
        let next = first.len();
        first.entry(op.mailbox()).or_insert(next);
    }
    ops.sort_by_key(|op| first.get(op.mailbox()).copied());
    ops
}

/// What [`already_made`] found: the folders here to be told they have their mailbox, and that
/// mailbox as the push's destination for each, which the push then neither works out nor tells
/// again; and the mailboxes the list gives standard folders here, which the push gives no other.
#[derive(Default)]
pub(crate) struct AlreadyMade {
    pub(crate) created: Vec<Created>,
    destinations: HashMap<Id, Destination>,
    standard: HashSet<String>,
}

/// Where the messages moved to a local folder go on the server.
#[derive(Clone)]
struct Destination {
    /// The mailbox's name as the server writes it.
    raw: String,
    /// Its name here ([`kinds::remote_name`]).
    remote: String,
}

struct Push<'a> {
    request: &'a SyncRequest,
    /// The server's mailboxes, as listed before the push.
    mailboxes: &'a [Mailbox],
    /// The server knows UID MOVE.
    can_move: bool,
    /// The server knows UID EXPUNGE.
    uidplus: bool,
    /// The server is Gmail's, or works as it does (`X-GM-EXT-1`): see the module's notes.
    gmail: bool,
    /// Personal IMAP namespace prefix (RFC 2342), e.g. `"INBOX."`, or empty when none.
    personal_prefix: String,
    /// Hierarchy delimiter from `NAMESPACE`, if any.
    personal_delimiter: Option<char>,
    /// The destination worked out for each local folder; `None` for one that can't be had (the
    /// reason was reported once).
    destinations: HashMap<Id, Option<Destination>>,
    /// The mailboxes, by their names here, that the server says are for a standard folder's job
    /// ([`kinds::designated`]): the list's to give (to the folder of that kind here, when that one
    /// follows no other mailbox), never a waiting ordinary folder's. ([`already_made`] leaves out
    /// one it found to hold such a folder's mail.)
    standard: HashSet<String>,
    arrived: Arrived,
    /// The destination open to be looked in for copies put there before ([`Push::copies`]): its
    /// name as the server writes it, and the `UIDVALIDITY` it was opened with.
    searching: Option<(String, u32)>,
    /// The connection went while the copy of a sent message was on its way (#2657 review).
    sent_copy_broke: bool,
    /// Folders waiting for a mailbox the server didn't list, noted by [`Push::adopt`] once for
    /// each move into them whose message had gone, with that mailbox's name here: told at the end
    /// of the push if this run made it for another folder ([`Push::tell_given`]).
    not_listed: Vec<(Id, String)>,
    /// The folders that only exist here and that this run's moves and places go to, by the path
    /// those name for them (`to` and `create`, as [`RemoteOp::Move`] says it): the first one's.
    paths: HashMap<(&'a str, &'a [String]), Id>,
}

impl<'a> Push<'a> {
    /// A push of `request`'s changes, as the server's `mailboxes` were listed, before the server
    /// is asked what it can do.
    fn new(request: &'a SyncRequest, mailboxes: &'a [Mailbox]) -> Push<'a> {
        let moves = request.ops.iter().take(MAX_OPS).filter_map(moved);
        let places = request.places.iter().take(MAX_PLACES).map(|place| (place.to.as_str(), place.to_folder, place.create.as_slice()));
        let mut paths = HashMap::new();
        for (to, folder, create) in moves.chain(places).filter(|(_, _, create)| !create.is_empty()) {
            paths.entry((to, create)).or_insert(folder);
        }
        Push {
            request,
            mailboxes,
            paths,
            can_move: false,
            uidplus: false,
            gmail: false,
            personal_prefix: String::new(),
            personal_delimiter: None,
            destinations: HashMap::new(),
            standard: HashSet::new(),
            arrived: Arrived::new(),
            searching: None,
            sent_copy_broke: false,
            not_listed: Vec::new(),
        }
    }
}

/// Note a problem that ends the work on a mailbox: what couldn't be done, and `error`, why.
/// Answers whether the connection is still good.
fn stop(result: &mut SyncResult, what: Text, error: &NetError) -> bool {
    result.problem(because(what, error));
    !error.is_fatal()
}

/// `Err` when the connection `e` came from can't be used any more; a refusal is `Ok`.
fn fatal(e: impl Into<NetError>) -> Result<(), NetError> {
    let e = e.into();
    if e.is_fatal() { Err(e) } else { Ok(()) }
}

/// Whether `marker` can be written into a copy's header and asked for on a server.
fn marked(marker: &str) -> bool {
    !marker.is_empty() && marker.len() <= MAX_MARKER && marker.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Hand over what was done to mailbox `remote` since the last piece, when there is something.
fn hand_over(run: &mut Run<'_>, imap: &Imap<Stream<'_>>, remote: &str) {
    if run.out.has_news() || !run.out.errors.is_empty() {
        run.hand_over_in(imap, SyncStep::new(SyncStage::Updating, &label(remote), 0, 0));
    }
}

fn has(flags: &[String], flag: &str) -> bool {
    flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
}

impl<'a> Push<'a> {
    /// Make the changes `ops` ask for in the mailbox known here as `remote`. Returns whether the
    /// connection is still good for the next mailbox.
    fn mailbox(&mut self, run: &mut Run<'_>, imap: &mut Imap<Stream<'_>>, remote: &str, ops: &[&RemoteOp]) -> bool {
        let name = shown(remote);
        let result = &mut run.out;
        let Some(mailbox) = self.mailboxes.iter().find(|m| kinds::selectable(m) && kinds::remote_name(m) == remote) else {
            // Not in the server's list. It may be gone for good, or the list may be short this
            // once; taking it for gone would call its changes done that were never made. They
            // wait, and the owner is told (removing the folder here ends the wait).
            result.problem(said!("Couldn't bring \"{name}\" up to date: the folder is not on the server", name));
            return true;
        };
        // UIDs are good for one life of a mailbox only. Without knowing which life the request's
        // UIDs are from, nothing is touched.
        let learned_under = self.request.folders.iter().find(|f| f.remote == remote).map_or(0, |f| f.uid_validity);
        if learned_under == 0 {
            return true;
        }
        let selected = match imap.select(&mailbox.raw, false) {
            Ok(selected) => selected,
            Err(e) => return stop(result, said!("Couldn't open \"{name}\" to bring it up to date", name), &e.into()),
        };
        if selected.uid_validity != learned_under {
            // The mailbox was made anew: the UIDs name other messages now, or none. The download
            // tells, and what was to be pushed is dropped where the request came from.
            return true;
        }
        match self.changes(run, imap, remote, &name, selected.exists, ops) {
            Ok(()) => true,
            Err(alive) => alive,
        }
    }

    /// Flags first, then moves, then deletions. `Err` ends the work on this mailbox, with
    /// whether the connection is still good.
    fn changes(
        &mut self,
        run: &mut Run<'_>,
        imap: &mut Imap<Stream<'_>>,
        remote: &str,
        name: &str,
        exists: u32,
        ops: &[&RemoteOp],
    ) -> Result<(), bool> {
        let result = &mut run.out;
        self.flags(imap, remote, name, ops, result)?;
        let leaving: Vec<u32> = ops
            .iter()
            .filter_map(|op| match op {
                RemoteOp::Move { uid, .. } | RemoteOp::Delete { uid, .. } => Some(*uid),
                RemoteOp::Flags { .. } => None,
            })
            .collect();
        if leaving.is_empty() {
            return Ok(());
        }
        // Which of them the server still has. One that is gone, or marked as deleted (on its way
        // out, and shown by no mail program), leaves nothing to do.
        let mut present: HashSet<u32> = HashSet::new();
        for (set, _) in uid_sets(&leaving) {
            match imap.uid_fetch_flags(&set) {
                Ok(listed) => present.extend(listed.iter().filter(|m| !has(&m.flags, "\\Deleted")).map(|m| m.uid)),
                // Some servers refuse to look into an empty mailbox rather than answer with nothing.
                Err(ProtoError::Rejected(_)) if exists == 0 => {}
                Err(e) => return Err(stop(result, said!("Couldn't read \"{name}\"", name), &e.into())),
            }
        }
        self.moves(run, imap, remote, name, ops, &present)?;
        if run.cancelled() {
            return Err(true);
        }
        self.deletes(imap, remote, name, ops, &present, &mut run.out)
    }

    /// One UID STORE per flag and direction, for all the messages that need it.
    fn flags(&mut self, imap: &mut Imap<Stream<'_>>, remote: &str, name: &str, ops: &[&RemoteOp], result: &mut SyncResult) -> Result<(), bool> {
        let mut changes: Vec<(&'static str, bool, Vec<u32>)> = Vec::new();
        for op in ops {
            let RemoteOp::Flags { uid, read, flagged, answered, .. } = op else { continue };
            for (flag, wanted) in [("\\Seen", read), ("\\Flagged", flagged), ("\\Answered", answered)] {
                let Some(on) = *wanted else { continue };
                match changes.iter_mut().find(|(f, o, _)| *f == flag && *o == on) {
                    Some((_, _, uids)) => uids.push(*uid),
                    None => changes.push((flag, on, vec![*uid])),
                }
            }
        }
        // What went through, message by message: a later step may fail.
        let mut pushed: BTreeMap<u32, FlagsPushed> = BTreeMap::new();
        let mut outcome = Ok(());
        'changes: for (flag, on, uids) in &changes {
            for (set, uids) in uid_sets(uids) {
                if let Err(e) = imap.uid_store_set(&set, *on, &[*flag]) {
                    outcome = Err(stop(result, said!("Couldn't change flags in \"{name}\"", name), &e.into()));
                    break 'changes;
                }
                for uid in uids {
                    let entry = pushed.entry(uid).or_insert_with(|| FlagsPushed { folder: remote.to_string(), uid, ..Default::default() });
                    match *flag {
                        "\\Seen" => entry.read = Some(*on),
                        "\\Flagged" => entry.flagged = Some(*on),
                        _ => entry.answered = Some(*on),
                    }
                }
            }
        }
        result.flagged.extend(pushed.into_values());
        outcome
    }

    /// Move the messages that are still there, one command per destination, or more where they are
    /// many. What each command moved is handed over before the server is asked for anything else:
    /// only its answer says where a message is now, and one whose new place isn't heard of is
    /// downloaded again (tens of thousands of them, when the program closed in the middle of a big
    /// move). Where the server can only copy them, they are told of with their originals left
    /// there, and then of those once they are deleted: what of that isn't done, or isn't heard of,
    /// the next run deletes (unless the server refused to), and nothing is copied twice. A run that
    /// was called off stops between two commands, the originals of the last one seen to.
    fn moves(
        &mut self,
        run: &mut Run<'_>,
        imap: &mut Imap<Stream<'_>>,
        remote: &str,
        name: &str,
        ops: &[&RemoteOp],
        present: &HashSet<u32>,
    ) -> Result<(), bool> {
        let mut result = &mut run.out;
        // Gmail's All Mail keeps a message moved out of it by design; marking it deleted
        // there would take it from the account, not just from the source label.
        let source_all = self.mailboxes.iter().find(|m| kinds::selectable(m) && kinds::remote_name(m) == remote).is_some_and(|m| m.has_flag("\\All"));
        // By destination, in the order they are first spoken of.
        let mut batches: Vec<(Id, Vec<&RemoteOp>)> = Vec::new();
        for op in ops {
            let RemoteOp::Move { message, from, uid, to_folder, .. } = op else { continue };
            if !present.contains(uid) {
                self.adopt(op, result);
                result.moved.push(Moved {
                    message: *message,
                    from: from.clone(),
                    uid: *uid,
                    to_folder: *to_folder,
                    gone: true,
                    ..Default::default()
                });
                continue;
            }
            match batches.iter_mut().find(|(folder, _)| folder == to_folder) {
                Some((_, batch)) => batch.push(op),
                None => batches.push((*to_folder, vec![op])),
            }
        }
        for (_, batch) in batches {
            let Some(first) = batch.first() else { continue };
            // A destination that can't be had: its messages stay where they are, and wait.
            let Some(destination) = self.destination(imap, first, result)? else { continue };
            let mut by_uid: HashMap<u32, &RemoteOp> = HashMap::new();
            for op in &batch {
                if let RemoteOp::Move { uid, .. } = op {
                    by_uid.insert(*uid, op);
                }
            }
            let uids: Vec<u32> = by_uid.keys().copied().collect();
            for (set, uids) in uid_sets(&uids) {
                if run.cancelled() {
                    return Err(true);
                }
                result = &mut run.out;
                let went = if self.can_move { imap.uid_move(&set, &destination.raw) } else { imap.uid_copy(&set, &destination.raw) };
                let copied = match went {
                    Ok(copied) => copied.unwrap_or_default(),
                    Err(e) => {
                        let what = said!("Couldn't move messages from \"{name}\" to \"{to}\"", name, to = shown(&destination.remote));
                        return Err(stop(result, what, &e.into()));
                    }
                };
                // They are in their new mailbox, whatever comes next.
                self.note_moved(&by_uid, &uids, &copied, &destination, !self.can_move && !source_all, result);
                hand_over(run, imap, remote);
                result = &mut run.out;
                if self.can_move {
                    // Gmail's MOVE removes the source label and keeps the message in All Mail;
                    // its expunge semantics are label-based, so the source check is skipped.
                    if source_all || self.gmail {
                        continue;
                    }
                    // Some IMAP servers say MOVE and keep the original in the source
                    // mailbox. Ask which of the moved UIDs are still there and mark those
                    // deleted, so a later run doesn't bring them back.
                    let mut still_there: Vec<u32> = Vec::new();
                    for (check_set, _) in uid_sets(&uids) {
                        match imap.uid_fetch_flags(&check_set) {
                            Ok(listed) => {
                                still_there.extend(listed.iter().filter(|m| !has(&m.flags, "\\Deleted")).map(|m| m.uid));
                            }
                            Err(ProtoError::Rejected(why)) => {
                                // The server won't say which messages stayed. STATUS tells whether
                                // it emptied the mailbox (some servers refuse to look into an empty
                                // one); anything else leaves the check unproven, which the owner
                                // should hear, but the completed move stays recorded: a second MOVE
                                // could make another copy.
                                let raw = self.listed(remote).map(|mailbox| mailbox.raw.clone());
                                let status = raw.as_deref().map(|raw| imap.status(raw));
                                let empty = matches!(&status, Some(Ok(Some(folder))) if folder.messages == 0);
                                if !empty {
                                    let error = match status {
                                        Some(Err(e)) => e,
                                        _ => ProtoError::Rejected(why),
                                    };
                                    result.problem(because(said!("Couldn't read \"{name}\"", name), &error.into()));
                                }
                            }
                            Err(e) => {
                                return Err(stop(result, said!("Couldn't read \"{name}\"", name), &e.into()));
                            }
                        }
                    }
                    for (still_set, _) in uid_sets(&still_there) {
                        let what = said!(
                            "Messages moved from \"{name}\" to \"{to}\" are still in \"{name}\" as well",
                            name,
                            to = shown(&destination.remote)
                        );
                        let (_, fatal) = self.remove_or_report(imap, &still_set, name, what, result);
                        if fatal {
                            return Err(false);
                        }
                    }
                    continue;
                }
                if source_all {
                    continue;
                }
                // Copied: now the originals go, as far as this server lets a single message go.
                let what = said!("Messages moved from \"{name}\" to \"{to}\" are still in \"{name}\" as well", name, to = shown(&destination.remote));
                let (unmarked, fatal) = self.remove_or_report(imap, &set, name, what, result);
                let originals = uids.iter().map(|uid| Deleted { from: remote.to_string(), uid: *uid });
                if !unmarked {
                    result.originals_gone.extend(originals);
                } else if !fatal {
                    result.delete_refused.extend(originals);
                }
                if fatal {
                    return Err(false);
                }
            }
        }
        Ok(())
    }

    /// Mark the messages of `set` as deleted and remove them where the server can; report a
    /// refusal with `what`. Answers whether they were left marked and whether the connection
    /// is gone.
    fn remove_or_report(&mut self, imap: &mut Imap<Stream<'_>>, set: &str, name: &str, what: Text, result: &mut SyncResult) -> (bool, bool) {
        match self.remove(imap, set) {
            Ok(()) => (false, false),
            Err(Removal::Unmarked(e)) => {
                let fatal = !stop(result, what, &e.into());
                (true, fatal)
            }
            Err(Removal::Marked(e)) => {
                let e = NetError::from(e);
                let fatal = e.is_fatal();
                if fatal {
                    stop(result, said!("Couldn't bring \"{name}\" up to date", name), &e);
                }
                (false, fatal)
            }
        }
    }

    /// Note the moves of `uids` as finished, each with its UID in `destination` when `copied` says.
    /// `original_left`: the server only copied them, and the originals are still to be deleted.
    fn note_moved(
        &mut self,
        by_uid: &HashMap<u32, &RemoteOp>,
        uids: &[u32],
        copied: &Copied,
        destination: &Destination,
        original_left: bool,
        result: &mut SyncResult,
    ) {
        let new_uids: HashMap<u32, u32> = copied.uids.iter().copied().collect();
        for uid in uids {
            let Some(RemoteOp::Move { message, from, to_folder, .. }) = by_uid.get(uid) else { continue };
            let new_uid = new_uids.get(uid).copied().unwrap_or(0);
            let uid_validity = if new_uid == 0 { 0 } else { copied.uid_validity };
            result.moved.push(Moved {
                message: *message,
                from: from.clone(),
                uid: *uid,
                to_folder: *to_folder,
                new_uid,
                uid_validity,
                original_left,
                ..Default::default()
            });
            if new_uid != 0 {
                self.arrived.entry(destination.remote.clone()).or_default().push((uid_validity, new_uid));
            }
        }
    }

    /// Delete for good the messages that are still there.
    fn deletes(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        remote: &str,
        name: &str,
        ops: &[&RemoteOp],
        present: &HashSet<u32>,
        result: &mut SyncResult,
    ) -> Result<(), bool> {
        let mut uids = Vec::new();
        for op in ops {
            let RemoteOp::Delete { uid, .. } = op else { continue };
            if present.contains(uid) {
                uids.push(*uid);
            } else {
                result.deleted.push(Deleted { from: remote.to_string(), uid: *uid });
            }
        }
        if let Some(trash) = self.gmail_trash().filter(|trash| kinds::remote_name(trash) != remote && !uids.is_empty()) {
            return self.delete_through(imap, remote, name, &uids, trash, result);
        }
        for (set, uids) in uid_sets(&uids) {
            let what = said!("Couldn't delete messages from \"{name}\"", name);
            let (unmarked, fatal) = self.remove_or_report(imap, &set, name, what, result);
            // Marked as deleted is as good as gone: no mail program shows it, and the server
            // drops it with its next clean-up.
            let these = uids.iter().map(|uid| Deleted { from: remote.to_string(), uid: *uid });
            if !unmarked {
                result.deleted.extend(these);
            } else if !fatal {
                result.delete_refused.extend(these);
            }
            if unmarked {
                return Err(!fatal);
            }
            if fatal {
                return Err(false);
            }
        }
        Ok(())
    }

    /// Gmail's trash, where a message deleted for good is put before it is expunged: at Gmail an
    /// expunge from any other mailbox only takes a label away. `None` at another server, and at
    /// one that can't move a message in one step (copying it there would leave the original).
    fn gmail_trash(&self) -> Option<&'a Mailbox> {
        let mailboxes = self.mailboxes;
        let has = |flag: &str| mailboxes.iter().find(|m| kinds::selectable(m) && m.has_flag(flag));
        (self.gmail && self.can_move).then(|| has("\\All").and(has("\\Trash"))).flatten()
    }

    /// Delete for good, at Gmail, the messages `uids` of the mailbox known here as `remote`: move
    /// them to the `trash`, then remove them there by the UIDs the server gave them. A message
    /// that is in the trash is as good as gone (no mail program shows it there as anything but
    /// deleted, and Gmail empties it by itself), so it is noted as deleted once it is there; one
    /// that is left there because the server didn't say its new UID, or wouldn't remove it, comes
    /// down into Deleted Items with the next run, and is not lost.
    fn delete_through(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        remote: &str,
        name: &str,
        uids: &[u32],
        trash: &Mailbox,
        result: &mut SyncResult,
    ) -> Result<(), bool> {
        let mut there: Vec<(u32, u32)> = Vec::new();
        let mut outcome = Ok(());
        for (set, uids) in uid_sets(uids) {
            match imap.uid_move(&set, &trash.raw) {
                Ok(copied) => {
                    result.deleted.extend(uids.iter().map(|uid| Deleted { from: remote.to_string(), uid: *uid }));
                    let copied = copied.unwrap_or_default();
                    there.extend(copied.uids.iter().map(|(_, new_uid)| (copied.uid_validity, *new_uid)).filter(|(_, uid)| *uid != 0));
                }
                Err(e) => {
                    outcome = Err(stop(result, said!("Couldn't delete messages from \"{name}\"", name), &e.into()));
                    break;
                }
            }
        }
        if there.is_empty() {
            return outcome;
        }
        let trash_name = shown(&kinds::remote_name(trash));
        let selected = match imap.select(&trash.raw, false) {
            Ok(selected) => selected,
            Err(e) => {
                return Err(stop(result, said!("Couldn't open \"{name}\" to permanently delete messages", name = trash_name.as_str()), &e.into()));
            }
        };
        // UIDs the server gave under another life of the mailbox name other messages now.
        let new_uids: Vec<u32> = there.iter().filter(|(validity, _)| *validity == selected.uid_validity).map(|(_, uid)| *uid).collect();
        for (set, _) in uid_sets(&new_uids) {
            match self.remove(imap, &set) {
                Ok(()) => {}
                Err(Removal::Unmarked(e)) => {
                    return Err(stop(
                        result,
                        said!("Messages deleted from \"{name}\" are still in \"{trash}\"", name, trash = trash_name.as_str()),
                        &e.into(),
                    ));
                }
                Err(Removal::Marked(e)) => {
                    let e = NetError::from(e);
                    if e.is_fatal() {
                        return Err(stop(result, said!("Couldn't bring \"{name}\" up to date", name = trash_name.as_str()), &e));
                    }
                }
            }
        }
        outcome
    }

    /// Mark the messages of `set` as deleted and, on a server that can remove single messages,
    /// remove them. Never the EXPUNGE that takes every marked message of the mailbox.
    fn remove(&mut self, imap: &mut Imap<Stream<'_>>, set: &str) -> Result<(), Removal> {
        imap.uid_store_set(set, true, &["\\Deleted"]).map_err(Removal::Unmarked)?;
        if self.uidplus {
            imap.uid_expunge(set).map_err(Removal::Marked)?;
        }
        Ok(())
    }

    /// The server mailbox the messages of the move `op` go to; a folder that only exists here
    /// gets its mailbox made first. `Ok(None)`: there is no having it for now, which is reported
    /// once however many messages wait for it. `Err`: the connection is gone.
    fn destination(&mut self, imap: &mut Imap<Stream<'_>>, op: &RemoteOp, result: &mut SyncResult) -> Result<Option<Destination>, bool> {
        let RemoteOp::Move { to, to_folder, create, .. } = op else { return Ok(None) };
        self.destination_of(imap, to, *to_folder, create, result)
    }

    /// The mailbox for local folder `to_folder`, as [`RemoteOp::Move`] names it (`to` and
    /// `create`), worked out once a run: made when it isn't on the server yet.
    fn destination_of(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        to: &str,
        to_folder: Id,
        create: &[String],
        result: &mut SyncResult,
    ) -> Result<Option<Destination>, bool> {
        if let Some(known) = self.destinations.get(&to_folder) {
            return Ok(known.clone());
        }
        let found = match self.find_destination(imap, to, to_folder, create, result) {
            Ok(destination) => Some(destination),
            Err((line, alive)) => {
                result.problem(line);
                if !alive {
                    return Err(false);
                }
                None
            }
        };
        self.destinations.insert(to_folder, found.clone());
        Ok(found)
    }

    /// Put the messages moved or copied into the account from elsewhere into their mailboxes,
    /// each whole, with its flags and the time it arrived (#451), and carrying its marker
    /// ([`PLACE_HEADER`]). What the server took is noted (`placed`), with where it went: as the
    /// server says (`APPENDUID`), or else as a look in the mailbox for the copy that carries the
    /// marker finds; what it wouldn't take too (`unplaced`), and said. A copy put there by an
    /// earlier run whose answer was lost, or by one that ended before what it brought back was
    /// kept, is found there the same way and taken for the message's, which is not put there
    /// twice. Only a message that carries the marker is ever taken for the copy: the server's own
    /// message, the same mail come to this account as well, never is. A message whose answer is
    /// lost with the connection is neither placed nor unplaced, and the next run looks for it
    /// there; the ones after it never set out. Returns whether the connection is still good.
    fn places(&mut self, imap: &mut Imap<Stream<'_>>, result: &mut SyncResult) -> bool {
        let request = self.request;
        for place in request.places.iter().take(MAX_PLACES) {
            let ImapPlace { message, to, to_folder, create, marker } = place;
            // The copy of a sent message: wherever the work on it ends early, that counts as one
            // of its few tries, and a broken connection is replaced so that new mail still comes
            // down ([`Push::ended`], #2657 review).
            let sent_copy = marked(marker) && marker.starts_with(mailcraft_model::sync::SENT_COPY_MARKER);
            let destination = match self.destination_of(imap, to, *to_folder, create, result) {
                Ok(Some(destination)) => destination,
                // Said already: it waits.
                Ok(None) => continue,
                Err(alive) => return self.ended(result, sent_copy.then_some(message.id), alive, false),
            };
            let given = RemoteFlags { draft: false, ..RemoteFlags::of(message, 0) };
            // A copy without a marker that can be written (the engine always gives one) can't be
            // told from other mail there: it is only ever where the server says it put it.
            let marker = Some(marker.as_str()).filter(|m| marked(m));
            // What the copy is looked for by: its `Message-ID`, which servers are asked for alike,
            // or else the marker itself.
            let id = mailcraft_mime::written_message_id(&message.message_id).filter(|id| searchable(id));
            let key = marker.map(|m| id.map_or((PLACE_HEADER, m.to_string()), |id| ("Message-ID", id)));
            // Said, for the run ends there: a server that cuts off the same look every time keeps
            // the account's new mail away until the message is moved out of it.
            let looked = || {
                said!(
                    "Couldn't look for \"{subject}\" in \"{folder}\" on the server",
                    subject = subject_said(message),
                    folder = shown(&destination.remote)
                )
            };
            let mine = sent_copy.then_some(message.id);
            let before = match self.copies(imap, &destination, *to_folder, key.as_ref()) {
                Ok(before) => before,
                Err(e) => return self.stop_place(result, looked(), &e, mine, false),
            };
            // The copy of a sent message may be there already, put there by a run whose answer was
            // lost: when it can't be looked for, it isn't put there blind, and waits, a few runs
            // at most (#2657).
            if sent_copy && before.is_none() {
                result.problem(looked());
                result.deferred.push(message.id);
                continue;
            }
            // The copy of a sent message is also known by the Message-ID it went with, should the
            // server have dropped the marker: it is a copy of what was sent all the same, as the
            // copy that comes down is known (#2657 review).
            let same_id = key.as_ref().filter(|(field, _)| sent_copy && *field == "Message-ID").map(|(_, id)| id.as_str());
            if let (Some((uid_validity, uids)), Some(marker)) = (&before, marker) {
                match self.carrying(imap, uids, marker, same_id, sent_copy) {
                    Ok(Some((uid, flags))) => {
                        // Put there before: it is the message's copy, with the flags it has there
                        // (what changed here since goes up next).
                        self.arrived.entry(destination.remote.clone()).or_default().push((*uid_validity, uid));
                        // (What it was written from then isn't known: not said to be the bytes it came as, #30.)
                        result.placed.push(Placed {
                            message: message.id,
                            to_folder: *to_folder,
                            uid,
                            uid_validity: *uid_validity,
                            flags,
                            original: false,
                        });
                        continue;
                    }
                    Ok(None) => {}
                    // Not settled, the server still there: it waits, as when it can't be looked for.
                    Err(e) if sent_copy && !e.is_fatal() => {
                        result.problem(because(looked(), &e));
                        result.deferred.push(message.id);
                        continue;
                    }
                    Err(e) => return self.stop_place(result, looked(), &e, mine, false),
                }
            }
            // A Digitally signed one's copy goes up only as the signed bytes it went as: never
            // without its signature, nor with a file taken off it since (#2657).
            let signed = marker.is_some_and(|m| m.starts_with(mailcraft_model::sync::SENT_SIGNED_COPY_MARKER));
            if signed && mailcraft_mime_model::signed_kind(message).is_none() {
                result.problem(not_again(said!(
                    "Couldn't keep a copy of \"{subject}\" on the server: {error}",
                    subject = subject_said(message),
                    error = Arg::said(said!("the original signed bytes are missing"))
                )));
                result.unplaced.push(message.id);
                continue;
            }
            let mut flags = Vec::new();
            if given.read {
                flags.push("\\Seen");
            }
            if given.flagged {
                flags.push("\\Flagged");
            }
            if given.answered {
                flags.push("\\Answered");
            }
            let received = if message.received > 0 { message.received } else { message.date };
            let date = crate::sync::imap_date_time(received);
            // Without who got a blind copy: the copy is for anyone else who can open the mailbox
            // to see too. The sender's own copy of what they sent says it, as the first try's did (#2657).
            let options = WriteOptions { include_bcc: sent_copy, offset_minutes: mailcraft_time::local_offset_minutes(message.date) };
            // A protected message with a part sent as `binary` (#30) goes written from its parts:
            // its bytes aren't the lines an APPEND carries (RFC 3501; the BINARY extension's
            // literals, RFC 3516, aren't sent), and a server may refuse or change them. Its
            // Digital signature doesn't check on that copy; the one kept here, and the copy it
            // came from, stay as they came.
            let parts;
            let message = if !signed && message.original_bytes().is_some_and(mailcraft_mime::has_binary) {
                log::info!("message {}: a part of it is binary, so the copy put on the server is written from its parts", message.id);
                parts = mailcraft_model::Message { original: None, ..message.clone() };
                &parts
            } else {
                message
            };
            let written = mailcraft_mime_model::write_placed(message, &options, marker.unwrap_or_default());
            // Written from the bytes it came as (#30): what it was moved out of may go then.
            let original = mailcraft_mime_model::writes_original(message);
            match imap.append_at(&destination.raw, &flags, date.as_deref(), &written) {
                Ok(appended) => {
                    let (mut uid_validity, mut uid) = appended.map_or((0, 0), |a| (a.uid_validity, a.uid));
                    if uid == 0
                        && let Some(marker) = marker
                    {
                        // The server didn't say where it went: to the copy that carries the marker.
                        // It is there, and where is found by the next run when this look fails, for
                        // that run looks for it before it puts it there again.
                        match self.copies(imap, &destination, *to_folder, key.as_ref()) {
                            Ok(Some((validity, now))) => match self.carrying(imap, &now, marker, None, false) {
                                Ok(Some((found, _))) => (uid_validity, uid) = (validity, found),
                                Ok(None) => {}
                                Err(e) => return self.stop_place(result, looked(), &e, mine, true),
                            },
                            Ok(None) => {}
                            Err(e) => return self.stop_place(result, looked(), &e, mine, true),
                        }
                    }
                    if uid != 0 {
                        self.arrived.entry(destination.remote.clone()).or_default().push((uid_validity, uid));
                    }
                    result.placed.push(Placed { message: message.id, to_folder: *to_folder, uid, uid_validity, flags: given, original });
                }
                Err(e) => {
                    // The copy of a sent message the server can't take just now waits for the next
                    // run, a few runs at most (#2657).
                    let passing = sent_copy && for_now(&e);
                    let e = NetError::from(e);
                    let line = because(
                        said!(
                            "Couldn't put \"{subject}\" in \"{folder}\" on the server",
                            subject = subject_said(message),
                            folder = shown(&destination.remote)
                        ),
                        &e,
                    );
                    // The copy of a sent message refused outright isn't tried again, and the line
                    // says so: the one thing the owner is told of it (#2657 review).
                    let last = sent_copy && !passing && !e.is_fatal();
                    result.problem(if last { not_again(line) } else { line });
                    if e.is_fatal() {
                        // The connection went while it was on its way: it may have got there all
                        // the same, and the next run looks for it there.
                        return self.ended(result, mine, false, true);
                    }
                    if passing {
                        result.deferred.push(message.id);
                        continue;
                    }
                    result.unplaced.push(message.id);
                }
            }
        }
        true
    }

    /// [`stop`], for the place of `sent_copy` when it is the copy of a sent message ([`Push::ended`]).
    fn stop_place(&mut self, result: &mut SyncResult, what: Text, error: &NetError, sent_copy: Option<Id>, appended: bool) -> bool {
        let alive = stop(result, what, error);
        self.ended(result, sent_copy, alive, appended)
    }

    /// The work on the places ends here, with the connection still good or not (`alive`, which is
    /// returned). For `sent_copy`, the copy of a sent message being put there, that is one of its
    /// few tries, so that a server that always fails it there gives it up after a few runs; and a
    /// broken connection is replaced after the places ([`push`]), so that new mail still comes
    /// down (#2657 review). `appended`: the work ended during or after its APPEND, so the server
    /// may have kept the copy (`maybe_placed`).
    fn ended(&mut self, result: &mut SyncResult, sent_copy: Option<Id>, alive: bool, appended: bool) -> bool {
        if let Some(id) = sent_copy {
            result.deferred.push(id);
            if appended {
                result.maybe_placed.push(id);
            }
            self.sent_copy_broke |= !alive;
        }
        alive
    }

    /// The messages in the destination's mailbox whose header field `key.0` has `key.1` in it (a
    /// message's `Message-ID`, as it is written or without its angle brackets, or a copy's marker)
    /// that the mailbox here doesn't
    /// know (no message of the folder has that UID) and this run hasn't put there, with the
    /// mailbox's `UIDVALIDITY`. `Ok(None)`: they can't be looked for (no key, one that can't be
    /// asked for, the server won't say, or the mailbox is numbered anew); `Err`: the connection
    /// went, and why.
    fn copies(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        destination: &Destination,
        to_folder: Id,
        key: Option<&(&str, String)>,
    ) -> Result<Option<(u32, Vec<u32>)>, NetError> {
        // One the server can't be asked for (too long, say) isn't looked for.
        let Some((field, text)) = key.filter(|(_, text)| searchable(text)) else { return Ok(None) };
        let uid_validity = match &self.searching {
            Some((raw, uid_validity)) if *raw == destination.raw => *uid_validity,
            _ => {
                self.searching = None;
                match imap.select(&destination.raw, true) {
                    Ok(selected) => {
                        self.searching = Some((destination.raw.clone(), selected.uid_validity));
                        selected.uid_validity
                    }
                    Err(e) => return fatal(e).map(|()| None),
                }
            }
        };
        let folder = self.request.folders.iter().find(|f| f.id == to_folder);
        if uid_validity == 0 || folder.is_some_and(|f| f.uid_validity != 0 && f.uid_validity != uid_validity) {
            return Ok(None);
        }
        let found = match imap.uid_search_header(field, text) {
            Ok(found) => found,
            Err(e) => return fatal(e).map(|()| None),
        };
        let known = folder.map_or(&[][..], |f| f.known_uids.as_slice());
        let put = self.arrived.get(&destination.remote).map_or(&[][..], Vec::as_slice);
        let unknown = found.into_iter().filter(|uid| !known.contains(uid) && !put.contains(&(uid_validity, *uid))).collect();
        Ok(Some((uid_validity, unknown)))
    }

    /// Which of `uids`, messages of the open destination, is the copy that carries `marker`: the
    /// newest few are looked at. Another message, however like the copy it is, never is it. With
    /// its UID come the flags the server has of it. `Err`: the connection went, and why. Given
    /// `same_id` (only for the copy of a sent message), the newest that has that Message-ID is
    /// taken when none carries the marker (#2657 review). With `settled`, a header the server
    /// refused, when none was found, is that refusal's `Err` rather than `None`.
    fn carrying(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        uids: &[u32],
        marker: &str,
        same_id: Option<&str>,
        settled: bool,
    ) -> Result<Option<(u32, RemoteFlags)>, NetError> {
        let (mut by_id, mut unread) = (None, None);
        for uid in uids.iter().rev().take(MAX_LOOKED_AT) {
            match imap.uid_fetch_header(*uid) {
                Ok(Some(fetched)) => {
                    let header = fetched.body.as_deref().unwrap_or_default();
                    let found = || Some((*uid, crate::sync::remote_flags(&fetched).at(*uid)));
                    if mailcraft_mime::carries_place(header, marker) {
                        return Ok(found());
                    }
                    if by_id.is_none() && same_id.is_some_and(|id| mailcraft_mime::carries_field(header, "Message-ID", id)) {
                        by_id = found();
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    let e = NetError::from(e);
                    if e.is_fatal() {
                        return Err(e);
                    }
                    unread = Some(e);
                }
            }
        }
        // With `settled` (the copy of a sent message, which one of them may be), it is never taken
        // for missing when a header the server wouldn't give leaves that open (#2657 review).
        match (by_id, unread) {
            (None, Some(e)) if settled => Err(e),
            (by_id, _) => Ok(by_id),
        }
    }

    /// See [`destination`](Self::destination). `Err` is what to tell the owner, and whether the
    /// connection is still good. A mailbox made is the folder's from then on
    /// ([`Push::destinations`]), also when the connection is lost after that.
    fn find_destination(
        &mut self,
        imap: &mut Imap<Stream<'_>>,
        to: &str,
        to_folder: Id,
        create: &[String],
        result: &mut SyncResult,
    ) -> Result<Destination, (Text, bool)> {
        if create.is_empty() {
            let mailbox = self.listed(to).filter(|m| kinds::selectable(m)).ok_or_else(|| gone(to))?;
            return Ok(Destination { raw: mailbox.raw.clone(), remote: to.to_string() });
        }
        if let Some(all) = self.gmail_archive(to_folder) {
            // Gmail's archive: the folder follows all mail from now on, and no label is made.
            result.created.push(Created { folder: to_folder, remote: all.remote.clone() });
            return Ok(all);
        }
        let (raw, remote) = self.name_below(to, create)?;
        if let Some(there) = self.already_there(&raw, &remote, to_folder) {
            // Made meanwhile by another program: it is the folder's mailbox.
            let destination = there?;
            result.created.push(Created { folder: to_folder, remote: destination.remote.clone() });
            return Ok(destination);
        }
        // Made in this run for another folder here, whose name makes the same one there.
        if self.given(&remote, to_folder) {
            return Err(another_of_that_name(&remote));
        }
        // Never inside a mailbox the folder above, which waits too, can't have.
        if let Some(above) = self.kept_above(to, create) {
            return Err(another_of_that_name(&above));
        }
        if let Err(e) = imap.create(&raw) {
            let e = NetError::from(e);
            return Err((because(said!("Couldn't make the folder \"{name}\" on the server", name = shown(&remote)), &e), !e.is_fatal()));
        }
        result.created.push(Created { folder: to_folder, remote: remote.clone() });
        let made = Destination { raw, remote };
        // Given now, so that a folder waiting for the same name is told even when the connection
        // goes next ([`Push::tell_given`]).
        self.destinations.insert(to_folder, Some(made.clone()));
        // So that other mail programs list it too. A server that keeps no such list loses nothing.
        if let Err(e) = imap.subscribe(&made.raw)
            && NetError::from(e.clone()).is_fatal()
        {
            return Err((because(said!("Couldn't make the folder \"{name}\" on the server", name = shown(&made.remote)), &e.into()), false));
        }
        Ok(made)
    }

    /// Where the messages archived here go at Gmail when the local folder `to_folder` is the
    /// Archive and follows no mailbox yet, and the server has none for archived mail: its mailbox
    /// of all mail (`\All`), which moving a message to takes the message's label away, as Gmail's
    /// own Archive does. That mailbox is never read as a folder of its own ([`kinds::plan`] leaves
    /// it out, for it has every message of every other one): it is only where archived messages
    /// are put, and where they are moved, flagged and deleted from by their UIDs there.
    fn gmail_archive(&self, to_folder: Id) -> Option<Destination> {
        let archive = self.request.folders.iter().any(|f| f.id == to_folder && f.kind == FolderKind::Archive && f.remote.is_empty());
        if !self.gmail || !archive || kinds::plan(self.mailboxes, &[]).iter().any(|(_, kind)| *kind == FolderKind::Archive) {
            return None;
        }
        let all = self.mailboxes.iter().find(|m| kinds::selectable(m) && m.has_flag("\\All"))?;
        let remote = kinds::remote_name(all);
        // Another folder here follows it already: an archive can't be told from that folder's mail.
        if remote.is_empty() || self.request.folders.iter().any(|f| f.id != to_folder && f.remote == remote) {
            return None;
        }
        Some(Destination { raw: all.raw.clone(), remote })
    }

    /// The server's mailbox known here as `remote`.
    fn listed(&self, remote: &str) -> Option<&Mailbox> {
        self.mailboxes.iter().find(|m| kinds::remote_name(m) == remote)
    }

    /// The mailbox the server lists under the name one would be made with ([`Push::name_below`]):
    /// `raw` as the server writes it, `remote` as it is known here.
    fn listed_under(&self, raw: &str, remote: &str) -> Option<&'a Mailbox> {
        self.mailboxes.iter().find(|m| m.raw == raw || kinds::remote_name(m) == remote)
    }

    /// Whether the push makes changes in mailbox `remote`, as far as the list says: it lists it,
    /// and not as one that can't be opened. ([`Push::mailbox`] can still find it can't be opened,
    /// or has started a new life.)
    fn changes_in(&self, remote: &str) -> bool {
        self.mailboxes.iter().any(|m| kinds::selectable(m) && kinds::remote_name(m) == remote)
    }

    /// For a folder that only exists here, made `create` below `to`: the mailbox for a level above
    /// it, one that a folder here waits for too, that the folder of that level can't have, so
    /// nothing is made inside it. The server lists it as one for a standard folder's job
    /// ([`Push::standard`]); or another folder here has it: one that follows it, or one this run
    /// gave it to, whether the server listed it or this run made it. The folder of that level is
    /// known by the path its own moves and places name ([`Push::paths`]); when it has none in this
    /// run, no mailbox was given to it, and any folder that has the mailbox is another.
    fn kept_above(&self, to: &str, create: &[String]) -> Option<String> {
        (1..create.len()).find_map(|levels| {
            let (raw, remote) = self.name_below(to, &create[..levels]).ok()?;
            let listed = self.listed_under(&raw, &remote);
            let name = listed.map_or(remote, kinds::remote_name);
            if listed.is_some() && self.standard.contains(&name) {
                return Some(name);
            }
            let another = match self.paths.get(&(to, &create[..levels])) {
                Some(level) => self.taken(&name, *level),
                None => {
                    self.request.folders.iter().any(|f| f.remote == name) || self.destinations.values().flatten().any(|there| there.remote == name)
                }
            };
            another.then_some(name)
        })
    }

    /// The mailbox to make for a folder that only exists here, `create` below `to` (see
    /// [`RemoteOp::Move`]): its name as the server wants it, and as it will be known here.
    fn name_below(&self, to: &str, create: &[String]) -> Result<(String, String), (Text, bool)> {
        // Below the nearest folder the server has, in the server's spelling of it and with the
        // server's own separator.
        let (mut raw, delimiter) = if to.is_empty() {
            let inbox = self.mailboxes.iter().find(|m| kinds::is_inbox(m)).and_then(|m| m.delimiter);
            let delimiter = self.personal_delimiter.or(inbox).or_else(|| self.mailboxes.iter().find_map(|m| m.delimiter)).unwrap_or('/');
            (self.personal_prefix.clone(), delimiter)
        } else {
            let parent = self.listed(to).ok_or_else(|| gone(to))?;
            let Some(delimiter) = parent.delimiter else {
                return Err((said!("Couldn't make a folder inside \"{name}\": the server keeps no folders inside others", name = shown(to)), true));
            };
            (parent.raw.clone(), delimiter)
        };
        let unnamed = || (said!("Couldn't make a folder on the server: it has no usable name"), true);
        if create.len() > MAX_LEVELS {
            return Err(unnamed());
        }
        for level in create {
            // A name can't hold the character that parts the levels.
            let level: String = level.chars().filter(|c| !c.is_control()).map(|c| if c == delimiter { '_' } else { c }).collect();
            let level = level.trim();
            if level.is_empty() {
                return Err(unnamed());
            }
            if !raw.is_empty() && !raw.ends_with(delimiter) {
                raw.push(delimiter);
            }
            raw.push_str(&encode_utf7(level));
        }
        // The name the mailbox will be listed under from now on.
        let remote = decode_utf7(&raw);
        Ok((raw, remote))
    }

    /// The mailbox the server already has under the name one would be made with for local folder
    /// `to_folder`; `None` when it has none. It is the folder's, unless it can't be opened,
    /// another folder here has it ([`Push::taken`]), or it is a standard folder's
    /// ([`Push::standard`]) and `to_folder` is an ordinary one.
    fn already_there(&self, raw: &str, remote: &str, to_folder: Id) -> Option<Result<Destination, (Text, bool)>> {
        let existing = self.listed_under(raw, remote)?;
        let remote = kinds::remote_name(existing);
        let standard = self.standard.contains(&remote) && self.request.folders.iter().any(|f| f.id == to_folder && f.kind == FolderKind::Custom);
        if !kinds::selectable(existing) || standard || self.taken(&remote, to_folder) {
            return Some(Err(another_of_that_name(&remote)));
        }
        Some(Ok(Destination { raw: existing.raw.clone(), remote }))
    }

    /// Whether a folder here other than `to_folder` has the mailbox known here as `remote`: it
    /// follows it, or this run gave it to it ([`Push::given`]).
    fn taken(&self, remote: &str, to_folder: Id) -> bool {
        self.request.folders.iter().any(|f| f.id != to_folder && f.remote == remote) || self.given(remote, to_folder)
    }

    /// Whether this run gave the mailbox known here as `remote` to a folder here other than
    /// `to_folder`, as its destination.
    fn given(&self, remote: &str, to_folder: Id) -> bool {
        self.destinations.iter().any(|(folder, there)| *folder != to_folder && there.as_ref().is_some_and(|there| there.remote == remote))
    }

    /// The mailbox the list gives the job of standard folder `folder` (`jobs`: each job's mailbox,
    /// by its name here), when `folder` follows no mailbox yet and no other folder here has that
    /// one.
    fn job_for(&self, folder: Id, jobs: &HashMap<FolderKind, String>) -> Option<Destination> {
        let here = self.request.folders.iter().find(|f| f.id == folder)?;
        if !here.remote.is_empty() || matches!(here.kind, FolderKind::Custom | FolderKind::Inbox | FolderKind::Outbox) {
            return None;
        }
        let remote = jobs.get(&here.kind)?;
        let mailbox = self.listed(remote).filter(|m| kinds::selectable(m))?;
        (!self.taken(remote, folder)).then(|| Destination { raw: mailbox.raw.clone(), remote: remote.clone() })
    }

    /// The mailbox [`Push::already_there`] finds for ordinary folder `to_folder` when only its
    /// being a standard folder's ([`Push::standard`]) keeps it from the folder.
    fn standard_for(&self, raw: &str, remote: &str, to_folder: Id) -> Option<Destination> {
        let existing = self.listed_under(raw, remote)?;
        let remote = kinds::remote_name(existing);
        let ordinary = self.request.folders.iter().any(|f| f.id == to_folder && f.kind == FolderKind::Custom);
        (ordinary && kinds::selectable(existing) && self.standard.contains(&remote) && !self.taken(&remote, to_folder))
            .then(|| Destination { raw: existing.raw.clone(), remote })
    }

    /// Of local folders `folders`, in that order, the first whose mail mailbox `there` holds: mail
    /// that waits to go up, put there by a run whose answer was never kept. `None` when it holds
    /// none of theirs. A folder's mail is looked for in `there`:
    /// - the copy of a message placed into the folder, by the marker it carries ([`Push::copies`],
    ///   [`Push::carrying`]): the first few places into the folder, in the order the push puts
    ///   them;
    /// - a message moved into the folder, by its Message-ID ([`RemoteOp::Move`]), once it has left
    ///   the mailbox it was moved from: the first few that have, in the order the push takes them.
    ///   Whether one has left is asked of the mailbox it was moved from (the push opens it too),
    ///   until the first few have been looked for. One moved out of a mailbox that isn't listed,
    ///   can't be opened, has started a new life, or won't say what it holds isn't looked for (one
    ///   that is empty holds none of them, said or not). Of the messages the search finds, the
    ///   oldest few are read, and one counts only if it has that Message-ID itself
    ///   ([`with_message_id`]). A message with no Message-ID, or one the server can't be asked
    ///   for ([`searchable`]: not plain ASCII, or too long), can't be looked for.
    ///
    /// A message another program put there (one the owner moved there on a phone, say) can't be
    /// told from one that run put there, nor can one moved into another folder here that has the
    /// same Message-ID (the copies in the Inbox and in Sent of a message sent to oneself). So every
    /// folder's placed copies are looked for first ([`Push::holds_placed`]), and their moved
    /// messages only when it holds none of them ([`Push::holds_moved`]).
    ///
    /// `Err`: the connection went, with the name of the mailbox being read.
    fn holds_mail_of(&mut self, imap: &mut Imap<Stream<'_>>, folders: &[Id], there: &Destination) -> Result<Option<Id>, (String, NetError)> {
        for folder in folders {
            if self.holds_placed(imap, *folder, there)? {
                return Ok(Some(*folder));
            }
        }
        for folder in folders {
            if self.holds_moved(imap, *folder, there)? {
                return Ok(Some(*folder));
            }
        }
        Ok(None)
    }

    /// The first half of [`Push::holds_mail_of`]: a copy of a message placed into `folder`, by
    /// the marker it carries.
    fn holds_placed(&mut self, imap: &mut Imap<Stream<'_>>, folder: Id, there: &Destination) -> Result<bool, (String, NetError)> {
        let request = self.request;
        let places = request.places.iter().take(MAX_PLACES).filter(|place| place.to_folder == folder);
        for place in places.take(MAX_LOOKED_AT) {
            let Some(marker) = Some(place.marker.as_str()).filter(|m| marked(m)) else { continue };
            let id = mailcraft_mime::written_message_id(&place.message.message_id).filter(|id| searchable(id));
            let key = id.map_or((PLACE_HEADER, marker.to_string()), |id| ("Message-ID", id));
            let went = |e| (there.remote.clone(), e);
            if let Some((_, uids)) = self.copies(imap, there, folder, Some(&key)).map_err(went)?
                && self.carrying(imap, &uids, marker, None, false).map_err(went)?.is_some()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The second half of [`Push::holds_mail_of`]: a message moved into `folder` that has left
    /// the mailbox it was moved from, by its Message-ID.
    fn holds_moved(&mut self, imap: &mut Imap<Stream<'_>>, folder: Id, there: &Destination) -> Result<bool, (String, NetError)> {
        let request = self.request;
        // The messages moved into the folder that can be looked for, by the mailbox they leave, in
        // the order the push takes them. A header can give the Message-ID without its angle
        // brackets, and the server finds a part of a header's text: the bare one finds it either
        // way, and what it finds is read to be sure.
        let mut sources: Vec<(&str, Vec<(u32, &str)>)> = Vec::new();
        for op in in_push_order(request) {
            let RemoteOp::Move { from, uid, to_folder, message_id, .. } = op else { continue };
            if *to_folder != folder || *uid == 0 || !searchable(bare_message_id(message_id)) {
                continue;
            }
            match sources.iter_mut().find(|(source, _)| *source == from.as_str()) {
                Some((_, moved)) => moved.push((*uid, message_id)),
                None => sources.push((from.as_str(), vec![(*uid, message_id)])),
            }
        }
        let mut sought = 0;
        'sources: for (from, moved) in sources {
            if sought == MAX_LOOKED_AT {
                break;
            }
            // Its UIDs say which messages they are only in the life of the mailbox they were
            // learned in.
            let learned_under = request.folders.iter().find(|f| f.remote == from).map_or(0, |f| f.uid_validity);
            let Some(source) = self.listed(from).filter(|m| kinds::selectable(m)).map(|m| m.raw.clone()) else { continue };
            if learned_under == 0 {
                continue;
            }
            let went = |e: NetError| (from.to_string(), e);
            self.searching = None;
            let selected = match imap.select(&source, true) {
                Ok(selected) => selected,
                Err(e) => {
                    fatal(e).map_err(went)?;
                    continue;
                }
            };
            if selected.uid_validity != learned_under {
                continue;
            }
            // The ones still there.
            let uids: Vec<u32> = moved.iter().map(|(uid, _)| *uid).collect();
            let mut still: HashSet<u32> = HashSet::new();
            for (set, _) in uid_sets(&uids) {
                match imap.uid_fetch_flags(&set) {
                    Ok(listed) => still.extend(listed.iter().filter(|m| !has(&m.flags, "\\Deleted")).map(|m| m.uid)),
                    // Some servers refuse to look into an empty mailbox rather than answer with nothing.
                    Err(ProtoError::Rejected(_)) if selected.exists == 0 => {}
                    // Another refusal says nothing either way.
                    Err(e) => {
                        fatal(e).map_err(went)?;
                        continue 'sources;
                    }
                }
            }
            // One that has left is looked for where it was moved to.
            for (_, id) in moved.iter().filter(|(uid, _)| !still.contains(uid)) {
                if sought == MAX_LOOKED_AT {
                    break;
                }
                sought += 1;
                let went = |e| (there.remote.clone(), e);
                if let Some((_, found)) = self.copies(imap, there, folder, Some(&("Message-ID", bare_message_id(id).to_string()))).map_err(went)?
                    && with_message_id(imap, &found, id).map_err(went)?
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// For a move whose message is no longer where it was to be moved from. When the folder it
    /// was moved to only exists here, and the server has the mailbox that would be made for it,
    /// the folder is told so. A run that was cut off after it had made the mailbox and moved
    /// the message leaves just that behind; without the tie, what comes down from the mailbox
    /// would be taken for another folder's, and the moved message would show twice. When the
    /// mailbox can't be the folder's, the owner is told; when the server doesn't list it, the
    /// owner is told at the end of the push if this run made it for another folder here by then
    /// ([`Push::tell_given`]).
    fn adopt(&mut self, op: &RemoteOp, result: &mut SyncResult) {
        let RemoteOp::Move { to, to_folder, create, .. } = op else { return };
        if create.is_empty() || self.destinations.contains_key(to_folder) {
            return;
        }
        if let Some(all) = self.gmail_archive(*to_folder) {
            result.created.push(Created { folder: *to_folder, remote: all.remote.clone() });
            self.destinations.insert(*to_folder, Some(all));
            return;
        }
        let Ok((raw, remote)) = self.name_below(to, create) else { return };
        match self.already_there(&raw, &remote, *to_folder) {
            Some(Ok(destination)) => {
                result.created.push(Created { folder: *to_folder, remote: destination.remote.clone() });
                self.destinations.insert(*to_folder, Some(destination));
            }
            // The mailbox can't be the folder's (another folder here has it): the owner is told,
            // once, as for a move whose message is still there.
            Some(Err((line, _))) => {
                result.problem(line);
                self.destinations.insert(*to_folder, None);
            }
            // Not in the list, which is from before the push: this run may have made it for
            // another folder here whose name makes the same one there, or may yet. Asked once
            // the moves and places are done.
            None => self.not_listed.push((*to_folder, remote)),
        }
    }

    /// Tell each folder [`Push::adopt`] found waiting for a mailbox the server didn't list, when
    /// this run made that mailbox for another folder here, before or after ([`Push::given`]):
    /// once, as when its message is still there. Asked when the moves and places are done, or
    /// the connection is lost, so that which of the two folders' moves came first makes no
    /// difference. Whether anything was said.
    fn tell_given(&mut self, result: &mut SyncResult) -> bool {
        let mut told = false;
        for (folder, remote) in std::mem::take(&mut self.not_listed) {
            if !self.destinations.contains_key(&folder) && self.given(&remote, folder) {
                result.problem(another_of_that_name(&remote).0);
                self.destinations.insert(folder, None);
                told = true;
            }
        }
        told
    }
}

/// A Message-ID without the white space and angle brackets at its ends.
fn bare_message_id(id: &str) -> &str {
    id.trim().trim_start_matches('<').trim_end_matches('>')
}

/// Whether one of `uids`, messages of the open mailbox, has `id` for its Message-ID, read as a
/// message coming down is ([`mailcraft_mime::parse_fetched`]): `id` as it is kept here (a message
/// that came down has it as the server does), or without the angle brackets at its ends (a copy
/// put there from here has it as [`mailcraft_mime::written_message_id`] wrote it). The oldest few
/// are looked at: a copy a run made there came before anything filed there since. One whose
/// Message-ID only has `id` in it never has. `Err`: the connection went, and why.
fn with_message_id(imap: &mut Imap<Stream<'_>>, uids: &[u32], id: &str) -> Result<bool, NetError> {
    for uid in uids.iter().take(MAX_LOOKED_AT) {
        match imap.uid_fetch_header(*uid) {
            Ok(Some(fetched)) => {
                let found = mailcraft_mime::parse_fetched(fetched.body.as_deref().unwrap_or_default()).message_id;
                if found == id || found == bare_message_id(id) {
                    return Ok(true);
                }
            }
            Ok(None) => {}
            Err(e) => fatal(e)?,
        }
    }
    Ok(false)
}

/// What the owner is told when the mailbox a folder made here would be made as is another
/// folder's.
fn another_of_that_name(remote: &str) -> (Text, bool) {
    (said!("Couldn't make the folder \"{name}\" on the server: it has another folder of that name", name = shown(remote)), true)
}

/// What the owner is told when the mailbox that messages were to go to isn't there.
fn gone(remote: &str) -> (Text, bool) {
    (said!("Couldn't move messages to \"{name}\": the folder is no longer on the server", name = shown(remote)), true)
}

/// Why messages weren't removed.
enum Removal {
    /// They couldn't be marked as deleted: they are as they were.
    Unmarked(ProtoError),
    /// They are marked as deleted, and still there.
    Marked(ProtoError),
}

/// `line`, of the copy of a sent message that isn't put there now, and that it won't be tried
/// again (#2657 review).
fn not_again(line: Text) -> Text {
    // (A reason that ends a sentence of its own, as a server's may, isn't given a second stop.)
    if line.to_string().trim_end().ends_with(['.', '!', '?']) {
        said!("{problem} It won't be tried again.", problem = Arg::said(line))
    } else {
        said!("{problem}. It won't be tried again.", problem = Arg::said(line))
    }
}

/// Whether the server refused something only for now, by the response codes that say so
/// (RFC 5530: `UNAVAILABLE`, `INUSE`, `OVERQUOTA`, `LIMIT`): tried again later, it may be taken.
fn for_now(e: &ProtoError) -> bool {
    refused_with(e, &["UNAVAILABLE", "INUSE", "OVERQUOTA", "LIMIT"])
}

/// Whether the server refused something with one of these response codes.
pub(crate) fn refused_with(e: &ProtoError, codes: &[&str]) -> bool {
    let ProtoError::Rejected(why) = e else { return false };
    let why = why.to_string();
    let code = why.trim_start().strip_prefix('[').and_then(|rest| rest.split([']', ' ']).next()).unwrap_or_default();
    codes.iter().any(|c| code.eq_ignore_ascii_case(c))
}
