// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! **Device limits** (MB3.16): what a device that can't hold a whole mailbox (a phone) keeps of
//! it ([`mailcraft_model::DeviceLimits`]). A computer has none and nothing here changes it.
//!
//! - `account.deviceLimits` reads them, sets them (a device that had none starts with a phone's
//!   defaults), or takes them away.
//! - `account.trimDevice` keeps the mailbox within them: mail older than its account's window
//!   leaves this device (an IMAP account's goes back to its headers instead: it isn't listed from
//!   the server again once it left, #2804); past the cap of messages the oldest leave; past the cap of storage the
//!   oldest go back to their headers first, and leave only when that isn't enough. Only mail the
//!   server has as it is here may leave or be thinned ([`OfflineWindow::server_copies`]): never
//!   the Outbox, Drafts, a held message, one not uploaded yet or with a change the server hasn't
//!   heard of, nor the message shown or one fetched this session, nor an IMAP message too large on
//!   its server to be downloaded whole again. Nothing is asked of the server
//!   and nothing goes from it: what left is listed again only if it comes within the window. Not
//!   an undo step.

use std::collections::{HashMap, HashSet};

use mailcraft_model::device_limits::{
    BYTES_BROUGHT, DeviceRoom, LEAST_NEW, MAX_MESSAGES, MAX_STORAGE, MIN_MESSAGES, MIN_STORAGE, ROOM_FOR_NEW, header_bytes, weight,
};
use mailcraft_model::sync::MessageChange;
use mailcraft_model::{AccountKind, FolderKind, Id, Message, OfflineWindow, Queued};
use mailcraft_time::Timestamp;
use serde_json::{Value, json};

use super::bad;
use super::offline::{content_bytes, thin_these, too_large_to_fetch_again};
use crate::{CmdResult, CommandSpec, Session, p};

/// Most messages one `account.trimDevice` thins or takes off this device.
const MOST: usize = 100_000;
/// What a message is counted as on disk beyond its content: its headers, preview and flags.
pub const HEADER_BYTES: u64 = 1 << 10;
/// The room a background download is given at least: a phone's whole batch, so that what a message
/// takes here beyond its size on the server doesn't matter.
const LEAST_FREE: u64 = 8 << 20;
/// The same for an account whose Download messages in full names no size: the largest that comes.
const LARGEST: u64 = 64 << 20;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("account.deviceLimits", "Mail Kept on This Device", "File › Info", device_limits)
            .pure()
            .params(r#"{"storage"?: number (bytes of mail kept on this device, 50 MB to 64 GB), "messages"?: number (messages kept on this device, 2000 to 500000), "defaults"?: number (the version of the phone's defaults the mailbox was moved to), "off"?: true (no limits: a computer's way)} — a device that can't hold a whole mailbox (a phone): mail older than an account's mail to keep offline isn't listed from the server at all, and past either cap the oldest mail goes back to its headers, then leaves this device (never the server, never mail not sent or uploaded yet). With nothing given, changes nothing. Answers {"on": bool, "storage": number, "messages": number, "defaults": number}"#),
        CommandSpec::new("account.trimDevice", "Keep Mail Within This Device's Limits", "File › Info", trim_device)
            .pure()
            .params(r#"{"most"?: number (default and at most 100000)} — on a device with limits (account.deviceLimits): mail older than its account's mail to keep offline leaves this device (an IMAP account's goes back to its headers and preview); past the cap of messages the oldest leave; past the cap of storage the oldest go back to their headers and preview first, then leave. Only mail the server has as it is here: never the Outbox, Drafts, held mail, mail not uploaded or with a change waiting to go up, the message shown or one fetched this session, nor an IMAP message too large to be downloaded whole again. Nothing on the server changes. Not an undo step. Answers {"thinned": number, "dropped": number, "bytes": number (estimated, kept after), "messages": number (kept after), "left": number (still to do, past "most")}"#),
    ]
}

/// What `account.deviceLimits` answers.
pub fn shown(s: &Session) -> Value {
    match s.mailbox.device_limits {
        Some(l) => json!({"on": true, "storage": l.storage, "messages": l.messages, "defaults": l.defaults}),
        None => json!({"on": false, "storage": 0, "messages": 0, "defaults": 0}),
    }
}

fn device_limits(s: &mut Session, v: &Value) -> CmdResult {
    if !v.is_object() && !v.is_null() {
        return Err(bad("the parameters are an object"));
    }
    if p::opt_bool(v, "off")? == Some(true) {
        if s.mailbox.device_limits.take().is_some() {
            // What the folders were listed with was the window's mail alone, and a saved delta link
            // keeps that: every folder, of the shared mailboxes too, is listed afresh, whole.
            let accounts: Vec<Id> = s.mailbox.accounts.iter().map(|a| a.id).collect();
            super::account::relist_accounts(&mut s.mailbox, &accounts);
            s.mailbox_changed();
        }
        return Ok(shown(s));
    }
    let number = |k: &str, least: u64, most: u64| -> Result<Option<u64>, crate::CmdError> {
        match v.get(k) {
            None => Ok(None),
            Some(_) => p::u64(v, k)
                .filter(|n| (least..=most).contains(n))
                .map(Some)
                .ok_or_else(|| crate::CmdError::Params(format!("`{k}` is a whole number from {least} to {most}"))),
        }
    };
    let storage = number("storage", MIN_STORAGE, MAX_STORAGE)?;
    let messages = number("messages", MIN_MESSAGES, MAX_MESSAGES)?;
    let defaults = number("defaults", 0, u64::from(u32::MAX))?.and_then(|d| u32::try_from(d).ok());
    if storage.is_none() && messages.is_none() && defaults.is_none() {
        return Ok(shown(s));
    }
    let before = s.mailbox.device_limits;
    // (A device with no limits yet starts from the phone's: a zero record would be moved to them
    // again at the next open, undoing what is set here.)
    let mut l = before.unwrap_or_else(|| mailcraft_model::DeviceLimits::phone(None));
    if let Some(n) = storage {
        l.storage = n;
    }
    if let Some(n) = messages {
        l.messages = n;
    }
    if let Some(n) = defaults {
        l.defaults = n;
    }
    let l = l.clamped();
    if before != Some(l) {
        s.mailbox.device_limits = Some(l);
        s.mailbox_changed();
    }
    Ok(shown(s))
}

/// What one step of keeping within the limits does to a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Thin,
    Drop,
}

/// The bytes message `m` is counted as on this device.
pub fn local_bytes(m: &Message) -> u64 {
    HEADER_BYTES.max(header_bytes(m)).saturating_add(m.subject.len() as u64).saturating_add(content_bytes(m))
}

/// The bytes of mail on this device.
fn bytes_here(s: &Session) -> u64 {
    s.mailbox.messages.values().map(|m| local_bytes(m)).fold(0u64, u64::saturating_add)
}

/// What a run may bring to this device before the oldest mail has to leave it (#2804): the
/// messages that fit below both caps, and beyond them enough for new mail to come all the same.
/// The caps hold during a run too, but for that much. `None` on a computer.
pub fn room(s: &Session) -> Option<DeviceRoom> {
    let limits = s.mailbox.device_limits?.clamped();
    let here = s.mailbox.messages.values().map(|m| weight(m)).fold(0u64, u64::saturating_add);
    let bytes = bytes_here(s);
    let free = limits.messages.saturating_sub(here).min(limits.storage.saturating_sub(bytes) / BYTES_BROUGHT);
    // (Another account's run of the same round may have used it already.)
    let new = ROOM_FOR_NEW.saturating_sub(here.saturating_sub(limits.messages)).max(LEAST_NEW);
    Some(DeviceRoom { free, most: free.saturating_add(new) })
}

/// The messages of the Microsoft and IMAP accounts that have a change the server hasn't heard of
/// (or never will), or are named by one waiting to go up. (An IMAP message moved here has no UID until the move is
/// made there: [`OfflineWindow::server_copies`] leaves it alone.)
fn waiting_to_go(s: &Session) -> HashSet<Id> {
    let mut ids = HashSet::new();
    let accounts: Vec<Id> = s.mailbox.accounts.iter().filter(|a| a.kind == AccountKind::Microsoft).map(|a| a.id).collect();
    for account in accounts {
        for change in super::graph_up::message_changes(s, account, usize::MAX).0 {
            match change {
                MessageChange::Update { message, .. } | MessageChange::Move { message, .. } | MessageChange::MovedOut { message, .. } => {
                    ids.insert(message);
                }
                MessageChange::Copy { copy, .. } => {
                    ids.insert(copy);
                }
                MessageChange::Delete { .. } => {}
            }
        }
    }
    let waits = |m: &Message, base| super::account::flag_changes(m, base).is_some() || super::account::keyword_changes(&s.mailbox, m).is_some();
    let imap = s.mailbox.messages.values().filter(|m| m.synced.is_some_and(|base| waits(m, base)));
    ids.extend(imap.map(|m| m.id));
    ids.extend(s.mailbox.messages.values().filter(|m| m.gmail_move_waiting().is_some()).map(|m| m.id));
    // What the owner gave a message that no server is told of goes with it for good: a pin, a snooze
    // and a reminder, and on an IMAP account a due date, and categories its server hasn't.
    // lean: such mail counts against the caps and never leaves; a rule that gives every message a
    // category its server doesn't keep would fill them, which wants the categories kept apart from the mail.
    let on_imap: HashSet<Id> = s.mailbox.accounts.iter().filter(|a| a.kind == AccountKind::Imap).map(|a| a.id).collect();
    let only_here = |m: &Message| {
        let kept = m.pinned || m.snooze.is_some() || m.follow_up.is_some();
        kept || (on_imap.contains(&m.account) && (mailcraft_model::keywords::only_here(m, |_| true) || m.flag_due.is_some()))
    };
    ids.extend(s.mailbox.messages.values().filter(|m| only_here(m)).map(|m| m.id));
    for q in &s.mailbox.queued {
        if let Queued::CopyMessage { copy, .. } = q {
            ids.insert(*copy);
        }
    }
    ids
}

/// The steps worked out so far, and what the mailbox would be after them.
struct Tally {
    steps: Vec<(Id, Step)>,
    gone: HashSet<Id>,
    /// What thinning released of each message thinned.
    thinned: HashMap<Id, u64>,
    count: u64,
    bytes: u64,
}

impl Tally {
    /// `m` goes back to its headers, when it is more than that here. (What it releases is the
    /// content less the preview it keeps.)
    fn thin(&mut self, s: &Session, m: &Message) {
        let content = content_bytes(m);
        if content > 0 && !m.unfetched && !self.gone.contains(&m.id) && !self.thinned.contains_key(&m.id) {
            let released = content.saturating_sub(super::offline::preview_of(s, m.id).len() as u64);
            self.thinned.insert(m.id, released);
            self.steps.push((m.id, Step::Thin));
            self.bytes = self.bytes.saturating_sub(released);
        }
    }

    /// `m` leaves this device (what thinning it released was counted off already).
    fn leave(&mut self, m: &Message) {
        if self.gone.insert(m.id) {
            let already = self.thinned.get(&m.id).copied().unwrap_or(0);
            self.steps.push((m.id, Step::Drop));
            self.count = self.count.saturating_sub(weight(m));
            self.bytes = self.bytes.saturating_sub(local_bytes(m).saturating_sub(already));
        }
    }
}

/// How `m` stands in line to go: by when it came.
pub(crate) fn age(m: &Message) -> (Timestamp, Id) {
    (if m.received != 0 { m.received } else { m.date }, m.id)
}

/// The messages that may go back to their headers or leave this device, oldest first.
fn may_go(s: &Session) -> Vec<&Message> {
    let mb = &s.mailbox;
    let copies = OfflineWindow::server_copies(mb);
    let waiting = waiting_to_go(s);
    // (Only mail of the kinds a phone keeps in step: a Microsoft account's, and an IMAP one's.)
    let of = |kind| mb.accounts.iter().filter(|a| a.kind == kind).map(|a| a.id).collect::<HashSet<Id>>();
    let (microsoft, imap) = (of(AccountKind::Microsoft), of(AccountKind::Imap));
    let mut may: Vec<&Message> = mb
        .messages
        .values()
        .map(|m| &**m)
        .filter(|m| (microsoft.contains(&m.account) || imap.contains(&m.account)) && !copies.within(m) && m.returned == 0)
        .filter(|m| !waiting.contains(&m.id) && !s.kept_for_now.contains(&m.id) && !s.sel.messages.contains(&m.id))
        // (What is here of such a message is all that can be read of it: the server wouldn't give it again.)
        .filter(|m| !too_large_to_fetch_again(s, m))
        .collect();
    may.sort_by_key(|m| age(m));
    may
}

/// The largest message the background brings whole to this device: one that takes half its storage
/// or less stays beside others.
pub fn largest_whole(s: &Session) -> u64 {
    s.mailbox.device_limits.map_or(u64::MAX, |limits| limits.clamped().storage / 2)
}

/// The background brings `account`'s messages whole only when they came after this one (`None`:
/// all of them). An older one wouldn't stay: with it and the newer mail kept whole the storage is
/// full, and [`plan`] takes the oldest back first, so it would be downloaded again and again.
/// New mail comes whatever older mail fills the storage with. `None` on a computer.
pub(crate) fn whole_after(s: &Session, account: Id) -> Option<(Timestamp, Id)> {
    let storage = s.mailbox.device_limits?.clamped().storage;
    let needs = super::graph_down::keeps_whole(&s.mailbox, account).unwrap_or(LARGEST).max(LEAST_FREE).min(largest_whole(s));
    let here = bytes_here(s);
    if here.saturating_add(needs) <= storage {
        return None;
    }
    let releases = |m: &Message| if m.unfetched { 0 } else { content_bytes(m) };
    let may = may_go(s);
    let stays = here.saturating_sub(may.iter().map(|m| releases(m)).fold(0u64, u64::saturating_add));
    let Some(mut free) = storage.checked_sub(stays.saturating_add(needs)) else { return Some((Timestamp::MAX, Id::MAX)) };
    for m in may.iter().rev() {
        match free.checked_sub(releases(m)) {
            Some(left) => free = left,
            None => return Some(age(m)),
        }
    }
    None
}

/// What keeping within the limits would do, oldest mail first.
fn plan(s: &Session) -> Vec<(Id, Step)> {
    let Some(limits) = s.mailbox.device_limits.map(|l| l.clamped()) else { return Vec::new() };
    let mb = &s.mailbox;
    let window = OfflineWindow::of(mb, s.now());
    let imap: HashSet<Id> = mb.accounts.iter().filter(|a| a.kind == AccountKind::Imap).map(|a| a.id).collect();
    let may = may_go(s);
    let mut t = Tally {
        steps: Vec::new(),
        gone: HashSet::new(),
        thinned: HashMap::new(),
        count: mb.messages.values().map(|m| weight(m)).fold(0u64, u64::saturating_add),
        bytes: bytes_here(s),
    };
    // Older than its account's window: not listed on this device at all; an IMAP account's stays
    // as its headers and preview.
    for m in may.iter().filter(|m| !window.within(m)) {
        if imap.contains(&m.account) { t.thin(s, m) } else { t.leave(m) }
    }
    // The newest mail of each Inbox within its window stays, whatever else fills the caps (mail that may not leave can):
    // what arrives is never gone before it was seen. A few for each account.
    let mut newest: HashMap<Id, u64> = HashMap::new();
    let mut stays = HashSet::new();
    let in_inbox = |m: &Message| mb.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Inbox);
    for m in may.iter().rev().filter(|m| window.within(m) && in_inbox(m)) {
        // (The newest one whatever it weighs.)
        let kept = newest.entry(m.folder).or_default();
        if *kept == 0 || kept.saturating_add(weight(m)) <= LEAST_NEW {
            stays.insert(m.id);
        }
        *kept = kept.saturating_add(weight(m));
    }
    // Past the cap of messages: the oldest leave.
    for m in may.iter().filter(|m| !stays.contains(&m.id)) {
        if t.count <= limits.messages {
            break;
        }
        t.leave(m);
    }
    // Past the cap of storage: the oldest go back to their headers, then leave.
    for m in &may {
        if t.bytes <= limits.storage {
            break;
        }
        t.thin(s, m);
    }
    for m in may.iter().filter(|m| !stays.contains(&m.id)) {
        if t.bytes <= limits.storage {
            break;
        }
        t.leave(m);
    }
    let Tally { mut steps, gone, .. } = t;
    // (A message thinned and then left is only left.)
    steps.retain(|(id, step)| *step == Step::Drop || !gone.contains(id));
    steps
}

fn trim_device(s: &mut Session, v: &Value) -> CmdResult {
    let most = p::u64(v, "most").map_or(MOST, |n| usize::try_from(n).unwrap_or(MOST).clamp(1, MOST));
    let steps = plan(s);
    let left = steps.len().saturating_sub(most);
    let steps: Vec<(Id, Step)> = steps.into_iter().take(most).collect();
    let thin: Vec<Id> = steps.iter().filter(|(_, step)| *step == Step::Thin).map(|(id, _)| *id).collect();
    let drop: HashSet<Id> = steps.iter().filter(|(_, step)| *step == Step::Drop).map(|(id, _)| *id).collect();
    let thinned = if thin.is_empty() { 0 } else { thin_these(s, thin).messages };
    let dropped = leave_device(s, &drop);
    if thinned + dropped > 0 {
        log::info!("device limits: {thinned} message(s) went back to their headers, {dropped} left this device");
    }
    let bytes = bytes_here(s);
    Ok(json!({"thinned": thinned, "dropped": dropped, "bytes": bytes, "messages": s.mailbox.messages.len(), "left": left}))
}

/// The messages `ids` leave this device: out of the mailbox, their content files off the disk with
/// the next save. Nothing is asked of the server. Not an undo step.
fn leave_device(s: &mut Session, ids: &HashSet<Id>) -> usize {
    if ids.is_empty() {
        return 0;
    }
    #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
    let mut refs: Vec<mailcraft_model::ContentRef> = Vec::new();
    #[cfg(not(target_arch = "wasm32"))]
    if s.path.is_some() {
        for id in ids {
            if let Some(m) = s.mailbox.messages.get(id) {
                refs.extend(crate::store::content_names(*id, m));
            }
        }
    }
    // (Said at the end of the folder's list. A Microsoft account's folders say nothing of it.)
    let imap: HashSet<Id> = s.mailbox.accounts.iter().filter(|a| a.kind == AccountKind::Imap).map(|a| a.id).collect();
    let mut left: HashMap<Id, u32> = HashMap::new();
    for m in ids.iter().filter_map(|id| s.mailbox.messages.get(id)).filter(|m| imap.contains(&m.account)) {
        *left.entry(m.folder).or_default() += 1;
    }
    for f in &mut s.mailbox.folders {
        f.not_here = f.not_here.saturating_add(left.get(&f.id).copied().unwrap_or(0));
    }
    s.let_go(ids);
    let before = s.mailbox.messages.len();
    s.mailbox.messages.retain(|id, _| !ids.contains(id));
    let dropped = before.saturating_sub(s.mailbox.messages.len());
    s.mailbox_changed();
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(path) = s.path.clone() {
        crate::store::forget_when_saved(&path, s.rev(), refs);
    }
    #[cfg(target_arch = "wasm32")]
    drop(refs);
    dropped
}
