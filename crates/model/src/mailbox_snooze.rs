// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Snooze (#949): a message put out of the way until a Return time. It waits in its account's
//! Snoozed folder and then goes back to the folder it came from. What a message remembers of it
//! is a [`Snooze`]; the account remembers the folder by its id ([`Account::snoozed_folder`]), so a
//! rename or another language makes no second one.
//!
//! Snoozing a JMAP account's server mail isn't built yet ([`NoSnooze::Jmap`]), so
//! a message it has can't be snoozed; mail only this computer has in such an account can.
//!
//! The moves are the mailbox's own ([`Mailbox::move_each`]), so every kind of account tells its
//! server what it tells for any move. Nothing here is I/O.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mailcraft_time::Timestamp;
use serde::{Deserialize, Serialize};

use super::{MailIdentity, Mailbox, invalid, not_found};
use crate::{FolderKind, Id, ModelError};

/// The furthest a Return time may lie from now, in seconds: five years. A time beyond it is
/// brought back to it.
pub const MAX_SNOOZE_AHEAD: i64 = 5 * 366 * 86_400;

/// Why a message can't be snoozed.
enum NoSnooze {
    /// Its mailbox is somebody else's.
    Shared,
    /// It is being written, or waits to be sent.
    Unsent,
    /// It is on a JMAP account's server.
    Jmap,
    /// Another device snoozed it: this computer has no time for it.
    Elsewhere,
}

/// (`cargo xtask i18n` finds the sentences by this function's name.)
fn refusal_words(why: NoSnooze) -> &'static str {
    match why {
        NoSnooze::Shared => "a shared mailbox has no Snoozed folder",
        NoSnooze::Unsent => "a message being written or waiting to be sent can't be snoozed",
        NoSnooze::Jmap => "A JMAP account's mail can't be snoozed yet.",
        NoSnooze::Elsewhere => "this message is in the Snoozed folder already",
    }
}

/// What a message remembers of its snooze. Kept in the mailbox file and nowhere else: the Return
/// time never leaves this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Snooze {
    /// The Return time.
    pub until: Timestamp,
    /// The newest message id there was when it was snoozed: mail of its conversation with a
    /// higher id arrived since, and brings it back at once. (Ids only ever grow; a message's date
    /// is its server's word and a late delivery may carry an earlier one.)
    pub after_id: Id,
    /// The folder the message came from, which it goes back to (the Inbox when that is gone).
    pub from: Id,
    /// `Some(when)`: the message has come back, at that moment (which may be later than `until`:
    /// MailCraft was closed at the Return time). It stays marked, and pinned at the top of a
    /// date-sorted list, until the owner has opened it. `None`: it is waiting in the Snoozed
    /// folder.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::sync::lenient")]
    pub returned: Option<Timestamp>,
    /// It was moved back here and its server hasn't said yes yet: if it is found in the Snoozed
    /// folder with this on, the server refused the move. Any other move of the message ends it.
    #[serde(skip_serializing_if = "std::ops::Not::not", deserialize_with = "crate::sync::lenient_or_default")]
    pub returning: bool,
    /// It was read since it came back, before its server confirmed the move: marked unread again, it
    /// wears no mark. Kept until then for the move, which the server may still refuse.
    #[serde(skip_serializing_if = "std::ops::Not::not", deserialize_with = "crate::sync::lenient_or_default")]
    pub opened: bool,
    /// How many times the server refused to move it back ([`MAX_SNOOZE_REFUSALS`]).
    #[serde(skip_serializing_if = "is_zero", deserialize_with = "crate::sync::lenient_or_default")]
    pub refusals: u8,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// How many refusals of the move back a snooze takes before it is called off and the message is
/// left where the server has it.
pub const MAX_SNOOZE_REFUSALS: u8 = 3;

/// What [`Mailbox::settle_snoozes`] changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    /// Snoozes called off: the message was moved out of the Snoozed folder (or into it by hand
    /// after it had come back).
    pub called_off: usize,
    /// Messages whose move back the server refused, set to wait again.
    pub reset: usize,
    /// Messages whose move back the server refused [`MAX_SNOOZE_REFUSALS`] times: the snooze is
    /// called off and they stay where the server has them.
    pub gave_up: Vec<Id>,
    /// Returns the server confirmed.
    pub confirmed: usize,
    /// Messages that had come back and have been read since: their mark is over.
    pub opened: usize,
}

impl Settled {
    /// Whether anything of any message changed.
    pub fn any(&self) -> bool {
        self.called_off + self.reset + self.confirmed + self.opened > 0 || !self.gave_up.is_empty()
    }
}

impl Snooze {
    /// Whether the message waits for its Return time (it hasn't come back).
    pub fn waiting(&self) -> bool {
        self.returned.is_none()
    }
}

/// Most snoozes an account keeps for mail that comes down afresh ([`KeptSnooze`]).
const MAX_KEPT: usize = 20_000;

/// The snooze of a message this mailbox let go of, or is about to, that its server still has in
/// the Snoozed folder and lists afresh, under another id: a switch to Microsoft Graph, or a server
/// that gave its folders and messages new ids. The message takes it up again when it comes down
/// there ([`Mailbox::resume_snoozes`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeptSnooze {
    pub message_id: String,
    /// What the message says of itself.
    #[serde(deserialize_with = "crate::sync::lenient_or_default")]
    pub seen: MailIdentity,
    pub snooze: Snooze,
    /// Different mail has its Message-ID, so nothing says whose time this is
    /// ([`Mailbox::resume_snoozes_by_id`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unclear: bool,
    /// The owner was told of that ([`Mailbox::unclear_snoozes`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

impl KeptSnooze {
    /// The snooze of `m`, when it waits in the Snoozed folder `snoozed`, or its move back from
    /// there hasn't reached the server: it is due then, whatever its Return time was. `None` too
    /// when nothing tells the message again (neither a Message-ID nor a date).
    // lean: such a message stays in Snoozed; keep a hash of it if one is ever met.
    fn of(m: &crate::Message, snoozed: Id) -> Option<KeptSnooze> {
        let z = m.snooze?;
        let until = match z.returned {
            None if m.folder == snoozed => z.until,
            // (The owner was told of it then, and isn't again.)
            Some(at) if z.returning => z.until.min(at),
            _ => return None,
        };
        if m.message_id.is_empty() && m.date == 0 {
            return None;
        }
        let refusals = if z.returning { z.refusals.max(1) } else { z.refusals };
        let snooze = Snooze { until, returned: None, returning: false, opened: false, refusals, ..z };
        Some(KeptSnooze { message_id: m.message_id.clone(), seen: MailIdentity::of(m), snooze, ..Default::default() })
    }

    /// Whether `other` is the same snooze, whatever the owner was told of it.
    fn same(&self, other: &KeptSnooze) -> bool {
        self.message_id == other.message_id && self.seen == other.seen && self.snooze == other.snooze
    }

    /// Whether `m` is the same mail.
    fn is(&self, m: &crate::Message) -> bool {
        self.seen.is_mail(m, MailIdentity::same_id(&self.message_id, &m.message_id))
    }

    /// Whether `m` has the same Message-ID, if nothing else.
    fn has_id_of(&self, m: &crate::Message) -> bool {
        MailIdentity::same_id(&self.message_id, &m.message_id) == Some(true)
    }
}

impl crate::Message {
    /// Whether this is snoozed mail that has come back and hasn't been read since: it wears its
    /// "snoozed until …" mark, and a list sorted by date has it on top.
    pub fn came_back(&self) -> bool {
        !self.read && self.snooze.is_some_and(|z| !z.waiting() && !z.opened)
    }

    /// Mark this unread. Snoozed mail that came back and was read in between doesn't go back on top.
    pub fn mark_unread(&mut self) {
        if self.read
            && let Some(z) = self.snooze.filter(|z| !z.waiting())
        {
            self.snooze = z.returning.then_some(Snooze { opened: true, ..z });
        }
        self.read = false;
    }
}

impl Mailbox {
    /// Whether `id` can be the Snoozed folder of `account`: one of its own ordinary folders, not
    /// one that holds the Inbox's or the Outbox's place, and not in Deleted Items (a Snoozed folder
    /// the owner deleted goes there with its id: it is gone, and mail filed into it would be lost
    /// when Deleted Items is emptied).
    fn fits_snoozed(&self, account: Id, id: Id) -> bool {
        self.folder(id).is_some_and(|f| f.account == account && f.kind == FolderKind::Custom && !self.is_send_queue(id) && !self.is_in_deleted(id))
    }

    /// The account's Snoozed folder, when it has one that is there.
    pub fn snoozed_folder(&self, account: Id) -> Option<Id> {
        let id = self.account(account)?.snoozed_folder?;
        self.fits_snoozed(account, id).then_some(id)
    }

    /// The Snoozed folder `account` has, or would take for it: a top-level folder that already
    /// has `name` (another device or MailCraft install made it).
    pub fn snoozed_candidate(&self, account: Id, name: &str) -> Option<Id> {
        if let Some(id) = self.snoozed_folder(account) {
            return Some(id);
        }
        let wanted = name.trim().to_lowercase();
        self.folders
            .iter()
            .find(|f| f.account == account && f.parent.is_none() && f.kind == FolderKind::Custom && f.name.to_lowercase() == wanted)
            .map(|f| f.id)
    }

    /// The account's Snoozed folder, made when it has none. `name` is what to call a new one (the
    /// interface's language); a folder at the top level that already has that name is taken for it
    /// rather than a second one made. Made through the same path as any folder the owner makes
    /// ([`Mailbox::add_folder`]), so its server hears of it the way it hears of that.
    pub fn ensure_snoozed_folder(&mut self, account: Id, name: &str) -> Result<Id, ModelError> {
        if let Some(id) = self.snoozed_folder(account) {
            return Ok(id);
        }
        let acc = self.account(account).ok_or(not_found("account", account))?;
        if acc.is_shared() {
            return Err(invalid("a shared mailbox has no Snoozed folder"));
        }
        let id = match self.snoozed_candidate(account, name) {
            Some(id) => id,
            None => self.add_folder(account, None, name)?,
        };
        self.account_mut(account)?.snoozed_folder = Some(id);
        Ok(id)
    }

    /// Snooze each of `ids` until `until`: moved, in one go, into its account's Snoozed
    /// folder (made with `name` when missing), remembering where it came from. A message already
    /// waiting there gets the new time and keeps where it first came from. Refused, with nothing
    /// changed: a draft, mail in an Outbox, mail a JMAP server has, and mail that already lies in
    /// the Snoozed folder without having been snoozed (it came from another device). Answers how
    /// many were snoozed.
    pub fn snooze_messages(&mut self, ids: &[Id], until: Timestamp, name: &str) -> Result<usize, ModelError> {
        let mut seen = HashSet::new();
        let ids: Vec<Id> = ids.iter().copied().filter(|id| seen.insert(*id)).collect();
        // Every message and account is looked at before a folder is made for any.
        for id in &ids {
            let m = self.message(*id).ok_or(not_found("message", *id))?;
            self.account(m.account).ok_or(not_found("account", m.account))?;
            if let Some(why) = self.refuses_snooze(m, self.snoozed_candidate(m.account, name)) {
                return Err(invalid(why));
            }
        }
        let watermark = self.messages.keys().next_back().copied().unwrap_or(0);
        let mut moves = Vec::with_capacity(ids.len());
        let mut snoozes = Vec::with_capacity(ids.len());
        for id in &ids {
            let (account, was_in, kept) = {
                let m = self.message(*id).ok_or(not_found("message", *id))?;
                (m.account, m.folder, m.snooze)
            };
            let snoozed = self.ensure_snoozed_folder(account, name)?;
            // Already waiting: only its time changes.
            let from = match kept {
                Some(s) if s.waiting() && was_in == snoozed => s.from,
                _ => was_in,
            };
            moves.push((*id, snoozed));
            snoozes.push((*id, Snooze { until, after_id: watermark, from, ..Default::default() }));
        }
        self.move_each(&moves)?;
        for (id, snooze) in &snoozes {
            self.message_mut(*id)?.snooze = Some(*snooze);
        }
        Ok(snoozes.len())
    }

    /// Why `m` can't be snoozed; `snoozed` is its account's Snoozed folder, as far as it is known.
    fn refuses_snooze(&self, m: &crate::Message, snoozed: Option<Id>) -> Option<&'static str> {
        let why = if self.account(m.account).is_some_and(crate::Account::is_shared) {
            NoSnooze::Shared
        } else if m.draft || self.is_send_queue(m.folder) {
            NoSnooze::Unsent
        } else if self.jmap_has(m.id) {
            NoSnooze::Jmap
        } else if !m.snooze.is_some_and(|s| s.waiting()) && snoozed == Some(m.folder) {
            NoSnooze::Elsewhere
        } else {
            return None;
        };
        Some(refusal_words(why))
    }

    /// Why a snooze of `ids` would be refused, for a menu to say instead of its choices. This
    /// runs every frame for the ribbon, so only the first messages of a large selection are looked
    /// at: the command looks at each.
    pub fn snooze_refusal(&self, ids: &[Id]) -> Option<&'static str> {
        const MOST: usize = 500;
        ids.iter().take(MOST).filter_map(|id| self.message(*id)).find_map(|m| self.refuses_snooze(m, self.snoozed_folder(m.account)))
    }

    /// Whether `id` is a message a JMAP account's server has (snooze leaves those alone for now).
    fn jmap_has(&self, id: Id) -> bool {
        self.message(id).is_some_and(|m| m.server.is_some() && self.account(m.account).is_some_and(|a| a.kind == crate::AccountKind::Jmap))
    }

    /// Whether `m` waits in its account's Snoozed folder and could come back.
    fn waits(&self, m: &crate::Message) -> bool {
        m.snooze.is_some_and(|s| s.waiting()) && self.snoozed_folder(m.account) == Some(m.folder) && !self.jmap_has(m.id)
    }

    /// Messages waiting in a Snoozed folder whose Return time is `now` or earlier, the earliest
    /// first. Only those that could come back.
    pub fn due_snoozes(&self, now: Timestamp) -> Vec<Id> {
        // (Those that came with a mailbox file wait for the owner, [`crate::FromFile::mail`].)
        if self.from_file.mail {
            return Vec::new();
        }
        let mut due: Vec<(Timestamp, Id)> =
            self.messages.values().filter(|m| self.waits(m)).filter_map(|m| m.snooze.filter(|s| s.until <= now).map(|s| (s.until, m.id))).collect();
        due.sort_unstable();
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// Whether any message waits for its Return time.
    pub fn has_snoozed(&self) -> bool {
        self.messages.values().any(|m| m.snooze.is_some_and(|s| s.waiting()))
    }

    /// Bring each of `ids` that waits in a Snoozed folder back, at `now`, in one move: to the
    /// folder it came from, or the Inbox when that is gone (or is in another account, or has been
    /// deleted), unread, marked as having come back. The received date is as it was. A message
    /// that can't be moved stays where it is, still waiting. Answers the ones that came back.
    pub fn return_snoozed(&mut self, ids: &[Id], now: Timestamp) -> Vec<Id> {
        let mut seen = HashSet::new();
        let mut plan: Vec<(Id, Id, Snooze)> = Vec::new();
        for id in ids {
            if !seen.insert(*id) {
                continue;
            }
            if let Some((to, snooze)) = self.message(*id).and_then(|m| Some((self.returns_to(m)?, m.snooze?))) {
                plan.push((*id, to, snooze));
            }
        }
        let moves: Vec<(Id, Id)> = plan.iter().map(|(id, to, _)| (*id, *to)).collect();
        if self.move_each(&moves).is_err() {
            // One that can't move mustn't hold the others back (a part of the moves may have gone).
            for (id, to) in &moves {
                if self.message(*id).is_some_and(|m| m.folder != *to) {
                    let _ = self.move_each(&[(*id, *to)]);
                }
            }
        }
        let mut back = Vec::new();
        for (id, to, snooze) in plan {
            if self.message(id).is_some_and(|m| m.folder == to)
                && let Ok(m) = self.message_mut(id)
            {
                m.read = false;
                m.snooze = Some(Snooze { returned: Some(now), returning: true, ..snooze });
                back.push(id);
            }
        }
        back
    }

    /// The folder [`Mailbox::return_snoozed`] brings `m` back into, when it waits in its account's
    /// Snoozed folder: the one it came from, or the Inbox.
    pub fn returns_to(&self, m: &crate::Message) -> Option<Id> {
        let snooze = m.snooze.filter(|_| self.waits(m))?;
        let snoozed = self.snoozed_folder(m.account);
        self.folder(snooze.from)
            .filter(|f| f.account == m.account && Some(f.id) != snoozed && self.fits_back(f.id))
            .map(|f| f.id)
            .or_else(|| self.folder_of_kind(m.account, FolderKind::Inbox))
    }

    /// Whether mail may be returned into the folder `id`: not Deleted Items, Drafts or an Outbox,
    /// or under one of them.
    fn fits_back(&self, id: Id) -> bool {
        let mut at = Some(id);
        for _ in 0..=crate::MAX_FOLDER_DEPTH {
            let Some(f) = at.and_then(|id| self.folder(id)) else { return true };
            if matches!(f.kind, FolderKind::Deleted | FolderKind::Drafts | FolderKind::Outbox) || self.is_send_queue(f.id) {
                return false;
            }
            at = f.parent;
        }
        false
    }

    /// Whether the folder `id` is Deleted Items or lies under it (a folder the owner deleted goes
    /// there as it is).
    pub(super) fn is_in_deleted(&self, id: Id) -> bool {
        let mut at = Some(id);
        for _ in 0..=crate::MAX_FOLDER_DEPTH {
            let Some(f) = at.and_then(|id| self.folder(id)) else { return false };
            if f.kind == FolderKind::Deleted {
                return true;
            }
            at = f.parent;
        }
        false
    }

    /// The snoozes of `account`'s mail that its server has are kept for when that mail comes down
    /// afresh ([`KeptSnooze`]): before the messages, or the ids they are known by, go.
    pub fn keep_snoozes(&mut self, account: Id) {
        let Some(snoozed) = self.snoozed_folder(account) else { return };
        // (An IMAP message moved back here has no UID until its server has made the move.)
        let there = |m: &crate::Message| m.server.is_some() || m.uid != 0 || m.synced.is_some() || m.snooze.is_some_and(|z| z.returning);
        let mut found: Vec<KeptSnooze> =
            self.messages.values().filter(|m| m.account == account && there(m)).filter_map(|m| KeptSnooze::of(m, snoozed)).collect();
        if found.is_empty() {
            return;
        }
        let Ok(a) = self.account_mut(account) else { return };
        // (Before those left over from an earlier reading: the first that fits is taken.)
        let left = std::mem::take(&mut a.snoozes_kept);
        let more: Vec<KeptSnooze> = left.into_iter().filter(|k| !found.iter().any(|f| f.same(k))).collect();
        found.extend(more);
        trim_kept(&mut found);
        a.snoozes_kept = found;
    }

    /// Of `arrived`, mail that just came down from `account`'s server as new, what lies in the
    /// Snoozed folder and is a message that waited there takes its snooze up again: one kept
    /// ([`Mailbox::keep_snoozes`]), or that of a message a listing afresh no longer finds by the id
    /// it had. Each snooze is taken once, and is that message's no more. How many did.
    // lean: should a later page name the old message after all, it stays in Snoozed; its copy returns.
    pub fn resume_snoozes(&mut self, account: Id, arrived: &[Id]) -> usize {
        self.hand_on_snoozes(account, arrived, KeptSnooze::is)
    }

    /// Every folder of `account` has been read to its end, and what its server didn't list is about
    /// to go: a snooze whose message didn't come as the same mail ([`Mailbox::resume_snoozes`]) goes
    /// to one in the Snoozed folder that has its Message-ID and no snooze. The server tells it
    /// differently now (a switch reads the headers another way than the server lists them), and
    /// without its time it would never come back. Only when it is plain whose time it is: where
    /// different mail there has that id, or different mail was snoozed under it, nothing is handed
    /// on, and the snooze is kept for when one of them is gone. How many took one.
    pub fn resume_snoozes_by_id(&mut self, account: Id) -> usize {
        let Some(snoozed) = self.snoozed_folder(account) else { return 0 };
        let gone = |m: &crate::Message| m.account == account && m.server.as_ref().is_some_and(|s| s.gone);
        let of_gone: Vec<KeptSnooze> = self.messages.values().filter(|m| gone(m)).filter_map(|m| KeptSnooze::of(m, snoozed)).collect();
        let kept = self.account(account).map(|a| a.snoozes_kept.as_slice()).unwrap_or_default();
        // By Message-ID, the mail snoozed under it (`None`: different mail), and the first there that has it.
        let mut by_id: HashMap<String, (Option<MailIdentity>, Option<MailIdentity>)> = HashMap::new();
        for k in of_gone.iter().chain(kept).filter(|k| !k.message_id.is_empty()) {
            let of = by_id.entry(k.message_id.clone()).or_insert_with(|| (Some(k.seen.clone()), None));
            of.0.take_if(|seen| *seen != k.seen);
        }
        let waits = |m: &crate::Message| m.folder == snoozed && m.snooze.is_none() && !m.draft && m.server.as_ref().is_some_and(|s| !s.gone);
        let there: Vec<&crate::Message> = self.messages.values().map(|m| &**m).filter(|m| waits(m) && by_id.contains_key(&m.message_id)).collect();
        let mut plain: HashMap<&str, bool> = HashMap::new();
        for m in &there {
            let Some((snoozed, first)) = by_id.get_mut(&m.message_id) else { continue };
            let is = MailIdentity::of(m);
            let same = *first.get_or_insert_with(|| is.clone()) == is && snoozed.is_some();
            *plain.entry(&m.message_id).or_insert(true) &= same;
        }
        let ids: Vec<Id> = there.iter().filter(|m| plain.get(m.message_id.as_str()) == Some(&true)).map(|m| m.id).collect();
        let unclear: HashSet<String> = plain.iter().filter(|(_, plain)| !**plain).map(|(id, _)| id.to_string()).collect();
        if !unclear.is_empty()
            && let Ok(a) = self.account_mut(account)
        {
            for k in of_gone.into_iter().filter(|k| unclear.contains(&k.message_id)) {
                if !a.snoozes_kept.iter().any(|has| has.same(&k)) {
                    a.snoozes_kept.push(k);
                }
            }
            a.snoozes_kept.iter_mut().filter(|k| unclear.contains(&k.message_id)).for_each(|k| k.unclear = true);
            trim_kept(&mut a.snoozes_kept);
        }
        self.hand_on_snoozes(account, &ids, KeptSnooze::has_id_of)
    }

    /// The messages that stay in a Snoozed folder without a time as nothing says whose the one kept for
    /// their Message-ID is ([`KeptSnooze::unclear`]), and that the owner wasn't told of: one for each
    /// Message-ID, each told of once. And whether that was noted of any ([`KeptSnooze::told`]), also with
    /// none to tell of: then the mailbox is to be saved.
    pub fn unclear_snoozes(&mut self) -> (Vec<Id>, bool) {
        let untold = |k: &KeptSnooze| k.unclear && !k.told;
        let (mut found, mut noted) = (Vec::new(), false);
        for account in self.accounts.iter().filter(|a| a.snoozes_kept.iter().any(untold)).map(|a| a.id).collect::<Vec<_>>() {
            let Some(snoozed) = self.snoozed_folder(account) else { continue };
            let mut first: HashMap<String, Id> = HashMap::new();
            for m in self.messages.values().filter(|m| m.folder == snoozed && m.snooze.is_none() && !m.draft) {
                first.entry(m.message_id.clone()).or_insert(m.id);
            }
            let Ok(a) = self.account_mut(account) else { continue };
            // (Told of before under that Message-ID: that said it.)
            let said: HashSet<String> = a.snoozes_kept.iter().filter(|k| k.told).map(|k| k.message_id.clone()).collect();
            for k in a.snoozes_kept.iter_mut().filter(|k| untold(k) && first.contains_key(&k.message_id)) {
                (k.told, noted) = (true, true);
                found.extend(first.get(&k.message_id).filter(|_| !said.contains(&k.message_id)));
            }
        }
        found.sort_unstable();
        found.dedup();
        (found, noted)
    }

    fn hand_on_snoozes(&mut self, account: Id, arrived: &[Id], is: fn(&KeptSnooze, &crate::Message) -> bool) -> usize {
        let Some(snoozed) = self.snoozed_folder(account) else { return 0 };
        let new: Vec<Id> =
            arrived.iter().copied().filter(|id| self.message(*id).is_some_and(|m| m.folder == snoozed && m.snooze.is_none() && !m.draft)).collect();
        if new.is_empty() {
            return 0;
        }
        let gone = |m: &crate::Message| m.account == account && m.server.as_ref().is_some_and(|s| s.gone);
        let mut old: Vec<(KeptSnooze, Id)> =
            self.messages.values().filter(|m| gone(m)).filter_map(|m| Some((KeptSnooze::of(m, snoozed)?, m.id))).collect();
        let mut kept = self.account(account).map(|a| a.snoozes_kept.clone()).unwrap_or_default();
        if kept.is_empty() && old.is_empty() {
            return 0;
        }
        let after_id = self.messages.keys().next_back().copied().unwrap_or(0);
        let mut resumed = 0;
        for id in new {
            let Some(m) = self.message(id) else { continue };
            // (The old message's first: one in the list may be left over from an earlier reading.)
            let Some(taken) = old.iter().map(|(k, _)| k).chain(&kept).find(|k| is(k, m)).cloned() else { continue };
            // (The same snooze may be both in the list and still on the old message.)
            if let Some(at) = kept.iter().position(|k| k.same(&taken)) {
                kept.remove(at);
            }
            if let Some(at) = old.iter().position(|(k, _)| k.same(&taken))
                && let Ok(m) = self.message_mut(old.remove(at).1)
            {
                m.snooze = None;
            }
            if let Ok(m) = self.message_mut(id) {
                m.snooze = Some(Snooze { after_id, ..taken.snooze });
                resumed += 1;
            }
        }
        if resumed > 0
            && let Ok(a) = self.account_mut(account)
        {
            a.snoozes_kept = kept;
        }
        resumed
    }

    /// `ids`, messages of `account` that are here again as they were, snooze and all: what was kept
    /// for them ([`Mailbox::keep_snoozes`]) goes.
    pub fn snoozes_found(&mut self, account: Id, ids: &[Id]) {
        for id in ids {
            let Some((m, z)) = self.message(*id).and_then(|m| Some((m, m.snooze?))) else { continue };
            let kept = self.account(account).map(|a| a.snoozes_kept.as_slice()).unwrap_or_default();
            let of = |own: bool| kept.iter().position(|k| k.is(m) && (!own || k.snooze.after_id == z.after_id && k.snooze.until == z.until));
            if let Some(at) = of(true).or_else(|| of(false))
                && let Ok(a) = self.account_mut(account)
            {
                a.snoozes_kept.remove(at);
            }
        }
    }

    /// For an undo (or redo) that makes this the mailbox, `now` being the one it is done in: which
    /// folder an account's snoozed mail waits in, and the snoozes kept for mail that comes down
    /// afresh, were learnt, not done by the owner, and stay as `now` has them, but for a folder the
    /// undo takes away.
    pub fn snoozes_as_in(&mut self, now: &Mailbox) {
        let there: HashSet<Id> = self.folders.iter().map(|f| f.id).collect();
        for a in &mut self.accounts {
            let Some(is) = now.account(a.id) else { continue };
            a.snoozes_kept.clone_from(&is.snoozes_kept);
            if is.snoozed_folder.is_some_and(|id| there.contains(&id)) {
                a.snoozed_folder = is.snoozed_folder;
            }
        }
    }

    /// A kept snooze ([`Mailbox::keep_snoozes`]) whose mail hasn't come down a year after its Return
    /// time, with the Snoozed folder read to its end, is let go: the mail is gone. Whether any was.
    pub fn forget_old_snoozes(&mut self, now: Timestamp) -> bool {
        let old = |k: &KeptSnooze| k.snooze.until < now.saturating_sub(366 * 86_400);
        let read = |id| self.snoozed_folder(id).and_then(|f| self.folder(f)?.server.as_ref()).is_some_and(|s| s.caught_up);
        let of: Vec<Id> = self.accounts.iter().filter(|a| a.snoozes_kept.iter().any(old) && read(a.id)).map(|a| a.id).collect();
        for a in self.accounts.iter_mut().filter(|a| of.contains(&a.id)) {
            a.snoozes_kept.retain(|k| !old(k));
        }
        !of.is_empty()
    }

    /// Mail that came down in `accounts` so far is no news to what waits there: a folder's first
    /// download, or one read afresh, brings mail that was there all along under new ids. Whether
    /// anything changed.
    pub fn no_news_for_snoozes(&mut self, accounts: &HashSet<Id>) -> bool {
        let newest = self.messages.keys().next_back().copied().unwrap_or(0);
        let waits = |m: &crate::Message| accounts.contains(&m.account) && m.snooze.is_some_and(|z| z.waiting() && z.after_id < newest);
        let ids: Vec<Id> = self.messages.values().filter(|m| waits(m)).map(|m| m.id).collect();
        for id in &ids {
            if let Ok(m) = self.message_mut(*id)
                && let Some(z) = m.snooze.as_mut()
            {
                z.after_id = newest;
            }
        }
        !ids.is_empty()
    }

    /// The Snoozed folder of `account` went, and its server now has another at the top by the
    /// `name` it had (it gave its folders new ids): that one is the Snoozed folder.
    pub fn follow_snoozed_folder(&mut self, account: Id, name: &str) {
        if self.snoozed_folder(account).is_some() {
            return;
        }
        let name = name.to_lowercase();
        let there = |f: &&crate::Folder| f.account == account && f.parent.is_none() && f.server.is_some() && f.name.to_lowercase() == name;
        let found = self.folders.iter().filter(there).find(|f| self.fits_snoozed(account, f.id)).map(|f| f.id);
        if let (Some(id), Ok(a)) = (found, self.account_mut(account)) {
            a.snoozed_folder = Some(id);
        }
    }

    /// Whether any message has a snooze, waiting or come back.
    pub fn has_snoozes(&self) -> bool {
        self.messages.values().any(|m| m.snooze.is_some())
    }

    /// Whether the server is still to confirm that `m` lies where it was moved to: a move waits
    /// for it, or the server has it in another folder than the one it lies in.
    fn in_flight(&self, m: &crate::Message, moving: &HashSet<Id>) -> bool {
        moving.contains(&m.id)
            || m.server.as_ref().is_some_and(|s| {
                self.folder(m.folder).and_then(|f| f.server.as_ref()).is_some_and(|there| !there.id.is_empty() && there.id != s.folder)
            })
    }

    /// Put the snoozes right with where the mail is:
    ///
    /// - a message that waits but isn't in its account's Snoozed folder has its snoozed called off
    ///   (the owner moved it out, here or on another device, or the folder is gone);
    /// - one that has come back and lies in the Snoozed folder again was either refused by the
    ///   server (the return was in flight): it waits again, and is tried again at the next step,
    ///   until the server has refused [`MAX_SNOOZE_REFUSALS`] times and the snooze is called off;
    ///   or was filed there by hand: its snooze is called off, and it stays;
    /// - a return the server has confirmed is no longer in flight;
    /// - one that has come back and been read forgets its snooze (marking it unread again later
    ///   doesn't put it back on top).
    pub fn settle_snoozes(&mut self) -> Settled {
        let moving: HashSet<Id> = self
            .pending
            .iter()
            .filter_map(|p| match p {
                super::Pending::Move { message, .. } => Some(*message),
                _ => None,
            })
            .collect();
        let mut out = Settled::default();
        let mut fix: Vec<(Id, Option<Snooze>)> = Vec::new();
        for m in self.messages.values() {
            let Some(s) = m.snooze else { continue };
            let in_snoozed = self.snoozed_folder(m.account) == Some(m.folder);
            match (s.waiting(), in_snoozed) {
                (true, false) => {
                    out.called_off += 1;
                    fix.push((m.id, None));
                }
                (false, true) if s.returning => {
                    let refusals = s.refusals.saturating_add(1);
                    if refusals >= MAX_SNOOZE_REFUSALS {
                        out.gave_up.push(m.id);
                        fix.push((m.id, None));
                    } else {
                        out.reset += 1;
                        fix.push((m.id, Some(Snooze { returned: None, returning: false, opened: false, refusals, ..s })));
                    }
                }
                (false, true) => {
                    out.called_off += 1;
                    fix.push((m.id, None));
                }
                (false, false) if s.returning && !self.in_flight(m, &moving) => {
                    out.confirmed += 1;
                    // (Read while it was on its way back: nothing of it is left to keep.)
                    fix.push((m.id, (!m.read && !s.opened).then_some(Snooze { returning: false, ..s })));
                }
                (false, false) if s.returning && m.read && !s.opened => {
                    out.opened += 1;
                    fix.push((m.id, Some(Snooze { opened: true, ..s })));
                }
                (false, false) if !s.returning && m.read => {
                    out.opened += 1;
                    fix.push((m.id, None));
                }
                _ => {}
            }
        }
        for (id, snooze) in fix {
            if let Some(m) = self.messages.get_mut(&id) {
                Arc::make_mut(m).snooze = snooze;
            }
        }
        out
    }

    /// Part of [`Mailbox::repair`]: an account's Snoozed folder that can't be one is forgotten
    /// (it isn't there, is the Inbox or the Outbox, or is in Deleted Items), and the snoozes are
    /// put right ([`Mailbox::settle_snoozes`]). Answers how many snoozes were changed.
    pub(super) fn repair_snoozes(&mut self) -> usize {
        let known: Vec<(Id, Option<Id>)> = self.accounts.iter().map(|a| (a.id, a.snoozed_folder)).collect();
        for (account, folder) in known {
            if folder.is_some()
                && self.snoozed_folder(account).is_none()
                && let Ok(a) = self.account_mut(account)
            {
                a.snoozed_folder = None;
            }
        }
        self.accounts.iter_mut().for_each(|a| trim_kept(&mut a.snoozes_kept));
        let settled = self.settle_snoozes();
        settled.called_off + settled.reset + settled.gave_up.len()
    }
}

/// No more than [`MAX_KEPT`]: those with the latest Return times go first.
fn trim_kept(kept: &mut Vec<KeptSnooze>) {
    if kept.len() > MAX_KEPT {
        kept.sort_by_key(|k| k.snooze.until);
        kept.truncate(MAX_KEPT);
    }
}
