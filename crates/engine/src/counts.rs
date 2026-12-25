// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What each folder and each account holds: how many messages, and how many of them unread,
//! counted in one pass over the mail and kept until the mailbox changes.
//!
//! The folder pane shows a count beside every folder, the status bar the unread of the folder in
//! view, and `folder.list` each account's unread: before this, each worked them out again at
//! every frame by walking every message (two walks a frame, 326,000 messages each, took most of
//! a 60 ms frame on a mailbox of three Microsoft 365 accounts). [`Session::folder_counts`] counts
//! once per change ([`Session::rev`]) and hands the same counts to everyone until the next.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use mailcraft_model::{GmailCategory, Id, Mailbox, Message};

use crate::Session;

/// Messages held, and unread among them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub total: usize,
    pub unread: usize,
}

impl Held {
    fn add(&mut self, read: bool) {
        self.total = self.total.saturating_add(1);
        if !read {
            self.unread = self.unread.saturating_add(1);
        }
    }

    fn take(&mut self, read: bool) {
        self.total = self.total.saturating_sub(1);
        if !read {
            self.unread = self.unread.saturating_sub(1);
        }
    }
}

/// Two lists of ids, each in order, as one in order.
fn merge(a: impl Iterator<Item = Id>, b: Vec<Id>) -> Vec<Id> {
    let mut out = Vec::new();
    let mut b = b.into_iter().peekable();
    for x in a {
        while let Some(y) = b.next_if(|y| *y < x) {
            out.push(y);
        }
        // (One listed twice, as a damaged mailbox might have it, is listed once.)
        let _ = b.next_if(|y| *y == x);
        out.push(x);
    }
    out.extend(b);
    out
}

/// A folder's messages: what they come to, and which they are.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct InFolder {
    held: Held,
    /// The ids of its messages, in order of id.
    ids: Vec<Id>,
}

/// What every folder and every account holds, as of one pass over the mail, and which messages
/// are in each folder: the message list is built from a folder's own messages rather than from
/// a walk over every message of every account.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FolderCounts {
    folders: HashMap<Id, InFolder>,
    accounts: HashMap<Id, Held>,
    /// What each of Gmail's categories holds in each folder (#911): only messages that are in one.
    gmail: HashMap<(Id, GmailCategory), Held>,
    /// How many messages were counted: the mailbox's, when the counts are of it.
    messages: usize,
}

impl FolderCounts {
    /// Counted over `mb` now.
    pub fn of(mb: &Mailbox) -> FolderCounts {
        let mut folders: HashMap<Id, InFolder> = HashMap::with_capacity(mb.folders.len());
        let mut accounts: HashMap<Id, Held> = HashMap::with_capacity(mb.accounts.len());
        let mut gmail: HashMap<(Id, GmailCategory), Held> = HashMap::new();
        for m in mb.messages.values() {
            let f = folders.entry(m.folder).or_default();
            f.held.add(m.read);
            f.ids.push(m.id);
            accounts.entry(m.account).or_default().add(m.read);
            if let Some(category) = m.gmail_category {
                gmail.entry((m.folder, category)).or_default().add(m.read);
            }
        }
        FolderCounts { folders, accounts, gmail, messages: mb.messages.len() }
    }

    /// What `folder` holds (nothing, for a folder with no mail or none of that id).
    pub fn folder(&self, folder: Id) -> Held {
        self.folders.get(&folder).map(|f| f.held).unwrap_or_default()
    }

    /// The messages in `folder`, in order of id (none, for a folder with no mail or none of
    /// that id).
    pub fn ids(&self, folder: Id) -> &[Id] {
        self.folders.get(&folder).map_or(&[], |f| f.ids.as_slice())
    }

    /// Messages in `folder`, as [`Mailbox::count`] has them.
    pub fn total(&self, folder: Id) -> usize {
        self.folder(folder).total
    }

    /// Unread messages in `folder`, as [`Mailbox::unread_count`] has them.
    pub fn unread(&self, folder: Id) -> usize {
        self.folder(folder).unread
    }

    /// What the messages of `folder` that Gmail put in `category` come to (#911).
    pub fn gmail(&self, folder: Id, category: GmailCategory) -> Held {
        self.gmail.get(&(folder, category)).copied().unwrap_or_default()
    }

    /// What the messages of `account` come to, whichever folders they are in.
    pub fn account(&self, account: Id) -> Held {
        self.accounts.get(&account).copied().unwrap_or_default()
    }

    /// How many messages were counted.
    pub fn messages(&self) -> usize {
        self.messages
    }

    /// The counts of a mailbox that has since changed in `changes` alone (each message as it
    /// was and as it is now, `None` where there was or is none): what they come to then, as
    /// [`FolderCounts::of`] would count it. Each folder touched has its list of messages put
    /// together once, however many of its messages changed. `false`, with the counts as they
    /// were, for a change to more messages than counting again takes (a large synchronisation).
    pub fn apply(&mut self, changes: &[(Id, Option<Arc<Message>>, Option<Arc<Message>>)]) -> bool {
        if changes.len() > (self.messages / 16).max(256) {
            return false;
        }
        let mut gone: HashMap<Id, Vec<Id>> = HashMap::new();
        let mut come: HashMap<Id, Vec<Id>> = HashMap::new();
        for (id, was, now) in changes {
            if let Some(w) = was {
                if let Some(f) = self.folders.get_mut(&w.folder) {
                    f.held.take(w.read);
                }
                if let Some(a) = self.accounts.get_mut(&w.account) {
                    a.take(w.read);
                }
                if let Some(g) = w.gmail_category.and_then(|c| self.gmail.get_mut(&(w.folder, c))) {
                    g.take(w.read);
                }
                self.messages = self.messages.saturating_sub(1);
            }
            if let Some(n) = now {
                self.folders.entry(n.folder).or_default().held.add(n.read);
                self.accounts.entry(n.account).or_default().add(n.read);
                if let Some(c) = n.gmail_category {
                    self.gmail.entry((n.folder, c)).or_default().add(n.read);
                }
                self.messages = self.messages.saturating_add(1);
            }
            match (was, now) {
                // In the same folder still: its list stands.
                (Some(w), Some(n)) if w.folder == n.folder => {}
                _ => {
                    if let Some(w) = was {
                        gone.entry(w.folder).or_default().push(*id);
                    }
                    if let Some(n) = now {
                        come.entry(n.folder).or_default().push(*id);
                    }
                }
            }
        }
        let touched: HashSet<Id> = gone.keys().chain(come.keys()).copied().collect();
        for folder in touched {
            let Some(f) = self.folders.get_mut(&folder) else { continue };
            let gone: HashSet<Id> = gone.remove(&folder).unwrap_or_default().into_iter().collect();
            let mut come = come.remove(&folder).unwrap_or_default();
            come.sort_unstable();
            let kept = f.ids.iter().copied().filter(|id| !gone.contains(id));
            f.ids = merge(kept, come);
        }
        self.folders.retain(|_, f| f.held.total > 0 || !f.ids.is_empty());
        self.accounts.retain(|_, a| a.total > 0);
        self.gmail.retain(|_, g| g.total > 0);
        true
    }

    /// A message of `folder`, in `account` (and in Gmail's `gmail` category, if any), is now read
    /// (`read`) or unread: its folder's, its account's and its category's unread follow, for counts
    /// kept through read marks rather than counted again.
    pub fn read_changed(&mut self, folder: Id, account: Id, gmail: Option<GmailCategory>, read: bool) {
        let category = gmail.and_then(|c| self.gmail.get_mut(&(folder, c)));
        let folder = self.folders.get_mut(&folder).map(|f| &mut f.held);
        for held in [folder, self.accounts.get_mut(&account), category].into_iter().flatten() {
            held.unread = if read { held.unread.saturating_sub(1) } else { held.unread.saturating_add(1) };
        }
    }
}

impl Session {
    /// What each folder and account holds, counted once per change to the mailbox and shared
    /// until the next: the same `Arc` comes back while nothing changed.
    pub fn folder_counts(&mut self) -> Arc<FolderCounts> {
        // (The message count beside the revision: a mailbox changed without a command noting it
        // still counts right when a message came or went.)
        let key = (self.rev(), self.mailbox.messages.len());
        if let Some((at, counts)) = &self.counts_cache
            && *at == key
        {
            let counts = counts.clone();
            // (Of the mailbox as it is: what it is now stands for them, for the next change.)
            if !self.counts_seen.as_ref().is_some_and(|seen| seen.of(&counts)) {
                self.counts_seen = Some(Seen::new(&counts, &self.mailbox.messages));
            }
            return counts;
        }
        // Changed since they were counted: carried through the messages that changed, found by
        // the chunks of the mailbox that changed (#2594: mail taken in by a run or by the
        // background, outside a command, counted every message again each time). Too many, or
        // no messages to compare with, and they are counted again.
        let seen = self.counts_seen.take();
        if self.counts_caught_up(seen)
            && let Some((at, counts)) = &mut self.counts_cache
        {
            *at = key;
            let counts = counts.clone();
            self.counts_seen = Some(Seen::new(&counts, &self.mailbox.messages));
            return counts;
        }
        let counts = Arc::new(FolderCounts::of(&self.mailbox));
        self.counts_seen = Some(Seen::new(&counts, &self.mailbox.messages));
        self.counts_cache = Some((key, counts.clone()));
        counts
    }

    /// The cached counts brought in step with the mailbox as it is now from `seen`, the messages
    /// they were counted over, through what changed since in what they count: whether they now
    /// stand for it. Not when they aren't of `seen` (or there are none), and not when too much
    /// changed to carry, when they are let go of, to be counted again. (The mailbox can change
    /// under the same revision, a sync's mail before it says so: the counts are carried by the
    /// messages, never taken to stand for the mailbox as it is by their key, #3025 review.)
    pub(crate) fn counts_caught_up(&mut self, seen: Option<Seen>) -> bool {
        let Some(seen) = seen else { return false };
        let Some((at, mut counts)) = self.counts_cache.take() else { return false };
        if !seen.of(&counts) {
            self.counts_cache = Some((at, counts));
            return false;
        }
        let changes: Vec<(Id, Option<Arc<Message>>, Option<Arc<Message>>)> = self
            .mailbox
            .messages
            .changes(&seen.messages)
            .into_iter()
            .filter(|(_, was, is)| match (was, is) {
                // (What the counts don't count changed: nothing for them.)
                (Some(was), Some(is)) => {
                    (was.folder, was.account, was.read, was.gmail_category) != (is.folder, is.account, is.read, is.gmail_category)
                }
                _ => true,
            })
            .map(|(id, was, is)| (id, was.cloned(), is.cloned()))
            .collect();
        drop(seen);
        if changes.is_empty() || Arc::make_mut(&mut counts).apply(&changes) {
            self.counts_cache = Some((at, counts));
            return true;
        }
        false
    }

    /// The messages of the mailbox as it is now are what the cached counts stand for (they were
    /// just brought in step with it).
    pub(crate) fn counts_seen_again(&mut self) {
        self.counts_seen = self.counts_cache.as_ref().map(|(_, counts)| Seen::new(counts, &self.mailbox.messages));
    }

    /// The counts, when they are of the mailbox as it is now ([`Session::folder_counts`] was
    /// asked since it last changed); for a caller that can't count ([`Session::rows`] asks
    /// first, so that the list is built from them).
    pub fn fresh_counts(&self) -> Option<&FolderCounts> {
        let key = (self.rev(), self.mailbox.messages.len());
        self.counts_cache.as_ref().filter(|(at, _)| *at == key).map(|(_, counts)| counts.as_ref())
    }
}

/// The messages the counts in [`Session::folder_counts`] were last of, and which counts those
/// are. (A copy of the map shares its chunks: it costs the map of them, not the messages.) The
/// counts are held weakly: changed in place since (`Arc::make_mut`, a command carrying them
/// through its changes), they are another allocation, and these messages stand for nothing.
pub(crate) struct Seen {
    counts: Weak<FolderCounts>,
    messages: mailcraft_model::Messages,
}

impl Seen {
    pub(crate) fn new(counts: &Arc<FolderCounts>, messages: &mailcraft_model::Messages) -> Seen {
        Seen { counts: Arc::downgrade(counts), messages: messages.clone() }
    }

    /// Whether `counts` are what was counted of these messages.
    pub(crate) fn of(&self, counts: &Arc<FolderCounts>) -> bool {
        std::ptr::eq(self.counts.as_ptr(), Arc::as_ptr(counts))
    }
}
