// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The numbers of a mailbox's items: one counter for every kind, and none given twice. A file may
//! say any number of its items, of what its items and its waiting changes name, and of the counter;
//! none of them decides where the counter goes on in a way that could end it, or make it meet a
//! number that is taken.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::{MAX_ID, Mailbox, Pending, Queued};
use crate::{Action, Id, Message, ModelError};

/// The marks of `m` that say "mail after this number".
fn marks(m: &Message) -> impl Iterator<Item = Id> {
    m.follow_up.map(|f| f.after_id).into_iter().chain(m.snooze.map(|z| z.after_id))
}

/// How many numbers in a row are free where the counter goes on from as a mailbox is opened: more
/// than one session can use.
pub(super) const ROOM: Id = 1 << 24;

impl Mailbox {
    /// A number for a new item: never one that an item has, nor over [`MAX_ID`]. (What can be refused,
    /// a message, an event, a folder, is at the end of the numbers.)
    pub fn alloc_id(&mut self) -> Id {
        let Some(id) = self.next_free() else { return self.lowest_free() };
        self.next_id = id + 1;
        id
    }

    fn next_free(&self) -> Option<Id> {
        (self.next_id.max(1)..=MAX_ID).find(|id| !self.in_use(*id))
    }

    /// [`Self::id_for`], or an error at the end of the numbers: the mailbox is as it was.
    pub(super) fn id_or_refuse(&mut self, wanted: Id) -> Result<Id, ModelError> {
        if self.given_out_here(wanted) || self.next_free().is_some() {
            return Ok(self.id_for(wanted));
        }
        Err(ModelError::Invalid("this mailbox has no numbers left for new items until it is opened again".into()))
    }

    /// The number an item that says it has `wanted` is added with: that one when it was given out here
    /// and nothing has it now (an item put back), and else a new one.
    pub(super) fn id_for(&mut self, wanted: Id) -> Id {
        if self.given_out_here(wanted) { wanted } else { self.alloc_id() }
    }

    fn given_out_here(&self, id: Id) -> bool {
        id != 0 && id < self.next_id && !self.in_use(id) && !self.listed_ids().any(|other| other == id)
    }

    fn in_use(&self, id: Id) -> bool {
        self.messages.contains_key(&id)
            || self.contacts.contains_key(&id)
            || self.events.contains_key(&id)
            || self.tasks.contains_key(&id)
            || self.notes.contains_key(&id)
            || self.journal.contains_key(&id)
    }

    /// The ids of what is kept in lists. (The counter is above each of them as a mailbox is opened, and
    /// stays so: each was given by it.)
    fn listed_ids(&self) -> impl Iterator<Item = Id> {
        self.accounts
            .iter()
            .map(|a| a.id)
            .chain(self.folders.iter().map(|f| f.id))
            .chain(self.calendars.iter().map(|c| c.id))
            .chain(self.contact_folders.iter().map(|f| f.id))
            .chain(self.rules.iter().map(|r| r.id))
            .chain(self.search_favorites.iter().map(|f| f.id))
    }

    fn mapped_ids(&self) -> impl Iterator<Item = Id> {
        let maps = self.messages.keys().chain(self.contacts.keys()).chain(self.events.keys()).chain(self.tasks.keys());
        maps.chain(self.notes.keys()).chain(self.journal.keys()).copied()
    }

    fn item_ids(&self) -> impl Iterator<Item = Id> {
        self.mapped_ids().chain(self.listed_ids())
    }

    /// Every number the mailbox has of an item that may be here no more: what waits for a server, and
    /// what one item says of another. An item that came to have one of them would be taken for the one
    /// that was meant.
    fn each_named_id(&self, see: &mut dyn FnMut(Id)) {
        fn of_message(m: &Message, see: &mut dyn FnMut(Id)) {
            m.answers.iter().for_each(|a| see(a.message));
            marks(m).for_each(&mut *see);
            m.snooze.iter().for_each(|z| see(z.from));
            m.moving_out.iter().for_each(|from| see(from.account));
            m.server.iter().filter_map(|s| s.refused_move).for_each(&mut *see);
            if let Some(waiting) = &m.rules_waiting {
                see(waiting.folder);
                waiting.rules.iter().for_each(|r| see(r.rule));
            }
            [m.sent_kept_by, m.sent_moved_from].into_iter().flatten().for_each(&mut *see);
            see(m.original_placed);
        }
        self.messages.values().for_each(|m| of_message(m, see));
        for q in &self.queued {
            match q {
                Queued::DeleteMessage { account, kept: Some(m), .. } => {
                    see(*account);
                    see(m.id);
                    see(m.folder);
                    of_message(m, see);
                }
                Queued::CopyMessage { account, copy, .. } => {
                    see(*account);
                    see(*copy);
                }
                Queued::PlaceMessage { account, message, from, .. } => {
                    see(*account);
                    see(*message);
                    from.iter().copied().for_each(&mut *see);
                }
                Queued::DeleteMessage { account, .. } | Queued::DeleteFolder { account, .. } => see(*account),
            }
        }
        for p in &self.pending {
            match p {
                Pending::Move { account, message, to, .. } => [*account, *message, *to].into_iter().for_each(&mut *see),
                Pending::Delete { account, .. } => see(*account),
            }
        }
        for c in &self.event_changes {
            see(c.account);
            see(c.event);
            see(c.copy_account);
            c.base.iter().for_each(|e| see(e.id));
        }
        for c in &self.event_checks {
            see(c.account);
            see(c.event);
            see(c.copy_account);
            c.base.iter().for_each(|e| see(e.id));
        }
        for c in &self.contact_changes {
            see(c.account);
            see(c.contact);
            see(c.folder);
            c.base.iter().for_each(|b| see(b.id));
        }
        for c in self.contacts.values() {
            see(c.moved_from);
            see(c.folder);
            see(c.origin.account);
        }
        for e in self.events.values() {
            see(e.calendar);
            see(e.origin.account);
        }
        for t in self.tasks.values() {
            t.message.iter().copied().for_each(&mut *see);
            see(t.origin.account);
        }
        self.calendars.iter().for_each(|c| see(c.origin.account));
        for r in self.rules.iter().chain(self.rule_gone.iter().filter_map(|g| g.made.as_deref())) {
            see(r.id);
            see(r.account);
            for action in &r.actions {
                if let Action::MoveTo(folder) | Action::CopyTo(folder) = action {
                    see(*folder);
                }
            }
        }
        // (What waits for an account's server, or was said by it, when that account is here no more: one
        // added since is another.)
        self.rule_gone.iter().for_each(|g| see(g.account));
        self.task_gone.iter().for_each(|g| see(g.account));
        self.reminder_actions.iter().for_each(|a| see(a.account));
        self.dav_said.iter().for_each(|d| see(d.account));
        self.shared_task_lists.keys().copied().for_each(&mut *see);
        if let crate::LocalTasks::SendTo(account) = self.local_tasks {
            see(account);
        }
        self.sent_copies_unwanted.iter().for_each(|(account, ..)| see(*account));
        self.sent_drafts_left.iter().chain(&self.refused_copies).for_each(|(account, ..)| see(*account));
        for f in &self.follow_ups_pending {
            see(f.account);
            see(f.follow_up.after_id);
        }
        for a in &self.accounts {
            for k in &a.snoozes_kept {
                see(k.snooze.after_id);
                see(k.snooze.from);
            }
            [a.shared_of, a.archive_of, a.snoozed_folder].into_iter().flatten().for_each(&mut *see);
        }
        let came = &self.from_file;
        came.events.iter().chain(&came.contacts).chain(&came.tasks).chain(&came.rules).copied().for_each(&mut *see);
        [self.task_place, self.contact_place].into_iter().flatten().for_each(&mut *see);
    }

    /// Where the counter goes on from as a mailbox is opened, and the highest number an item keeps: one
    /// above it, or over [`MAX_ID`], takes a new one. The counter as saved goes on while there is room
    /// after it; else it is the first place after every item that has [`ROOM`]; and else, in a file
    /// whose numbers leave none there, the longest run of free numbers anywhere.
    pub(super) fn settle_counter(&mut self) -> Id {
        let sane = |id: &Id| *id <= MAX_ID;
        // (What is kept in a list stays where it is: nothing tells by its number when it came.)
        let highest = self.mapped_ids().filter(sane).max().unwrap_or(0);
        let mut taken = self.named_above(highest);
        taken.extend(self.listed_ids().filter(sane));
        if self.next_id > highest && self.next_id <= MAX_ID + 1 - ROOM && !taken.iter().any(|id| (self.next_id..self.next_id + ROOM).contains(id)) {
            self.start_counter(self.next_id);
            return MAX_ID;
        }
        let top = self.item_ids().filter(sane).max().unwrap_or(0);
        let above = self.named_above(top);
        if let Some(next) = after(top, &above) {
            self.start_counter(next);
            return MAX_ID;
        }
        let mut all: Vec<Id> = self.item_ids().chain(above).filter(|id| *id <= MAX_ID).collect();
        self.each_named_id(&mut |id| {
            if id <= top {
                all.push(id);
            }
        });
        all.push(MAX_ID + 1);
        all.sort_unstable();
        let (mut last, mut from, mut longest) = (0, 1, 0);
        for id in all {
            let free = id.saturating_sub(last).saturating_sub(1);
            if free > longest {
                (from, longest) = (last + 1, free);
            }
            last = id;
        }
        self.start_counter(from);
        from - 1
    }

    /// What waits for a reply, or for mail of its conversation, waits for mail with a number above the newest
    /// there was: that number, when it is `first` or above it, where the counter goes on from, is none that
    /// was given, and becomes the new one of the newest message up to it (`moved`: old and new). How many.
    pub(super) fn marks_follow(&mut self, first: Id, moved: &BTreeMap<Id, Id>) -> usize {
        let mut n = 0;
        let mut follow = |id: &mut Id| {
            if *id >= first {
                *id = moved.range(..=*id).next_back().map_or(first.saturating_sub(1), |(_, new)| *new);
                n += 1;
            }
        };
        let mut of_message = |m: &mut Message| {
            m.follow_up.iter_mut().for_each(|f| follow(&mut f.after_id));
            m.snooze.iter_mut().for_each(|z| follow(&mut z.after_id));
        };
        let old = |m: &Message| marks(m).any(|id| id >= first);
        for id in self.messages.values().filter(|m| old(m)).map(|m| m.id).collect::<Vec<_>>() {
            if let Some(m) = self.messages.get_mut(&id) {
                of_message(Arc::make_mut(m));
            }
        }
        for q in &mut self.queued {
            if let Queued::DeleteMessage { kept: Some(m), .. } = q {
                of_message(m);
            }
        }
        self.follow_ups_pending.iter_mut().for_each(|f| follow(&mut f.follow_up.after_id));
        self.accounts.iter_mut().flat_map(|a| &mut a.snoozes_kept).for_each(|k| follow(&mut k.snooze.after_id));
        n
    }

    /// The counter goes on right after what is here, whatever the file said of it.
    pub(super) fn count_from_items(&mut self) {
        let top = self.item_ids().max().unwrap_or(0);
        if let Some(next) = after(top, &self.named_above(top)) {
            self.start_counter(next);
        }
    }

    /// What is named above `top`, in order, each once.
    fn named_above(&self, top: Id) -> Vec<Id> {
        let mut above = Vec::new();
        self.each_named_id(&mut |id| {
            if id > top && id <= MAX_ID {
                above.push(id);
            }
        });
        above.sort_unstable();
        above.dedup();
        above
    }

    /// The counter goes on from `next`. What says that the items below a number came with a file follows
    /// it: nothing made from now on is among them. (A message that came with one and takes a new number
    /// keeps that as a mark of its own.)
    fn start_counter(&mut self, next: Id) {
        let came: Vec<Id> = self.messages.range(next..).filter(|(_, m)| m.goes.is_none() && self.mail_came(m)).map(|(id, _)| *id).collect();
        for id in came {
            if let Some(m) = self.messages.get_mut(&id) {
                Arc::make_mut(m).goes = Some(false);
            }
        }
        if let Some((before, _)) = &mut self.mail_from_file {
            *before = next.min(*before);
        }
        self.from_file.before = next.min(self.from_file.before);
        self.own_lists_began = next.min(self.own_lists_began);
        self.next_id = next;
    }

    /// The lowest number nothing has or names. Only for a counter at its end, which no mailbox that was
    /// opened comes to ([`ROOM`]). There is always one: a mailbox is far smaller than its numbers.
    fn lowest_free(&self) -> Id {
        let mut all: Vec<Id> = self.item_ids().collect();
        self.each_named_id(&mut |id| all.push(id));
        all.sort_unstable();
        all.dedup();
        let mut free = 1;
        for id in all.into_iter().filter(|id| *id != 0) {
            if id != free {
                break;
            }
            free += 1;
        }
        free
    }
}

/// The first number over `top` with [`ROOM`] free from it, `above` being what is named there, in order.
fn after(top: Id, above: &[Id]) -> Option<Id> {
    let mut next = top.saturating_add(1);
    for id in above {
        if *id >= next.saturating_add(ROOM) {
            break;
        }
        next = id.saturating_add(1);
    }
    (next <= MAX_ID + 1 - ROOM).then_some(next)
}

#[cfg(test)]
#[path = "mailbox_ids_tests.rs"]
mod tests;
