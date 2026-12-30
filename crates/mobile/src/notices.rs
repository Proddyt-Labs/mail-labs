// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The phone's new-mail notifications, one group for each account (#3401).
//!
//! The group stands for the mail it told of that is still unread where it arrived: its summary
//! (key: the account's number, title: the account, body: how many) is told again, in place, as
//! the group changes, and up to [`POSTED`] of its newest messages have a notification of their
//! own (with their buttons). A message read, moved or deleted leaves the group at once
//! ([`Notices::settle`]); an empty group is cancelled. The group's state is in memory; the
//! summary and each message's notification carry it as text ([`NoticeGroup::state`]) for the app
//! to keep in a file of its own, before it shows them, and give back after a restart ([`Notices::resume`]), so nothing is counted twice and nothing
//! left on the screen is forgotten.
//!
//! With the owner's privacy switch the group is one notification that says "New mail" and
//! nothing else: no sender, subject, count or account name.

use std::collections::{BTreeMap, HashSet};

use mailcraft_engine::Session;
use mailcraft_engine::arrivals::Arrival;

use crate::sync::{NAME_CHARS, SUBJECT_CHARS};
use crate::{Event, NoticeGroup, NotificationRecord, NotificationTopic, NotifiedMessage};

/// How many messages of a group have a notification of their own.
const POSTED: usize = 3;
/// The longest state text written and read back: some twenty thousand messages, the newest. The
/// app keeps it in a file of its own, never in a notification.
// lean: of a larger group the oldest are no longer counted after a restart; far above what a phone is told of at once.
const MOST_STATE: usize = 256 * 1024;

/// A message the group stands for, and the folder it was told of in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Held {
    id: u64,
    folder: u64,
    /// It has a notification of its own.
    posted: bool,
    /// A rule's alert: it stays until moved or deleted, read or not.
    rule: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Group {
    held: Vec<Held>,
    /// Its summary on the screen says less than it stands for: told again at the next settling.
    stale: bool,
}

impl Group {
    fn count(&self) -> u64 {
        u64::try_from(self.held.len()).unwrap_or(u64::MAX)
    }

    /// Only the newest few keep a notification of their own; the others are counted. What to take
    /// off the screen.
    fn trim_posted(&mut self, account: u64) -> Vec<Event> {
        let over = self.held.iter().filter(|h| h.posted).count().saturating_sub(POSTED);
        let gone = self.held.iter_mut().filter(|h| h.posted).take(over);
        gone.map(|h| {
            h.posted = false;
            Event::NoticeCancelled { account, message: Some(h.id) }
        })
        .collect()
    }

    /// The group as text, the newest messages first, as many as fit in [`MOST_STATE`].
    fn state(&self) -> String {
        let mut state = String::new();
        for h in self.held.iter().rev() {
            let one = format!("{}.{}.{},", h.id, h.folder, u8::from(h.posted) | u8::from(h.rule) << 1);
            if state.len().saturating_add(one.len()) > MOST_STATE {
                break;
            }
            state.push_str(&one);
        }
        state
    }

    /// What [`Group::state`] wrote; anything else is nothing.
    fn parse(state: &str) -> Option<Group> {
        if state.len() > MOST_STATE {
            return None;
        }
        let mut group = Group::default();
        for part in state.split(',').filter(|p| !p.is_empty()) {
            let mut n = part.split('.');
            let (id, folder, flags) = (n.next()?.parse().ok()?, n.next()?.parse().ok()?, n.next()?.parse::<u8>().ok()?);
            if n.next().is_some() {
                return None;
            }
            group.held.push(Held { id, folder, posted: flags & 1 != 0, rule: flags & 2 != 0 });
        }
        group.held.reverse();
        Some(group)
    }
}

/// The groups of the accounts that have one.
#[derive(Debug, Default)]
pub(crate) struct Notices {
    groups: BTreeMap<u64, Group>,
}

impl Notices {
    /// New mail (`found`) joins its account's group; what to tell of it. A message the group
    /// stands for already is not counted again.
    pub(crate) fn add(&mut self, session: &Session, found: &[Arrival], only_new_mail: bool) -> Vec<Event> {
        let lang = session.interface_language;
        let mut events = Vec::new();
        let mut news: BTreeMap<u64, Vec<&Arrival>> = BTreeMap::new();
        let mut known: HashSet<u64> = self.groups.values().flat_map(|g| &g.held).map(|h| h.id).collect();
        for a in found {
            if !known.insert(a.message) {
                continue;
            }
            self.groups.entry(a.account).or_default().held.push(Held { id: a.message, folder: a.folder, posted: false, rule: a.rule });
            news.entry(a.account).or_default().push(a);
        }
        for (account, arrived) in news {
            let Some(group) = self.groups.get_mut(&account) else { continue };
            let first = events.len();
            if !only_new_mail {
                for a in arrived.iter().rev().take(POSTED).rev() {
                    if let Some(h) = group.held.iter_mut().find(|h| h.id == a.message) {
                        h.posted = true;
                    }
                    let sender = mailcraft_names::shown(&a.sender, NAME_CHARS);
                    let subject = mailcraft_names::shown(&a.subject, SUBJECT_CHARS);
                    events.push(Event::Notification {
                        notification: NotificationRecord {
                            key: a.message,
                            topic: NotificationTopic::Mail,
                            title: if sender.is_empty() { lang.t("New message").to_string() } else { sender },
                            body: if subject.is_empty() { lang.t("(no subject)").to_string() } else { subject },
                            message: Some(NotifiedMessage { id: a.message, folder: a.folder }),
                            group: Some(NoticeGroup { account, summary: false, quiet: false, state: String::new() }),
                        },
                    });
                }
            }
            events.extend(group.trim_posted(account));
            // Each carries the whole group, so that what the app keeps is complete before the first is shown.
            let state = group.state();
            for event in &mut events[first..] {
                if let Event::Notification { notification: NotificationRecord { group: Some(g), .. } } = event {
                    g.state.clone_from(&state);
                }
            }
            // The children sound; the summary does too only when it is all there is to hear.
            events.push(summary(session, account, group, only_new_mail, !only_new_mail));
        }
        events
    }

    /// Take out of every group what was read, moved or deleted (here or on another device, as
    /// far as the mailbox knows), and tell of what changed; an empty group is cancelled.
    pub(crate) fn settle(&mut self, session: &Session, only_new_mail: bool) -> Vec<Event> {
        let mut events = Vec::new();
        for (&account, group) in &mut self.groups {
            let before = group.held.len();
            group.held.retain(|h| {
                let here = session.mailbox.message(h.id).is_some_and(|m| m.folder == h.folder && (h.rule || !m.read));
                if !here && h.posted {
                    events.push(Event::NoticeCancelled { account, message: Some(h.id) });
                }
                here
            });
            if group.held.len() == before && !group.stale {
                continue;
            }
            group.stale = false;
            if group.held.is_empty() {
                events.push(Event::NoticeCancelled { account, message: None });
            } else {
                events.push(summary(session, account, group, only_new_mail, true));
            }
        }
        self.groups.retain(|_, g| !g.held.is_empty());
        events
    }

    /// The owner swept one message's notification away: it is no longer counted in its group.
    pub(crate) fn dismiss(&mut self, session: &Session, account: u64, message: u64, only_new_mail: bool) -> Vec<Event> {
        let Some(group) = self.groups.get_mut(&account) else { return Vec::new() };
        let before = group.held.len();
        group.held.retain(|h| h.id != message);
        if group.held.len() == before {
            return Vec::new();
        }
        if group.held.is_empty() {
            self.groups.remove(&account);
            return vec![Event::NoticeCancelled { account, message: None }];
        }
        vec![summary(session, account, group, only_new_mail, true)]
    }

    /// The owner swept a summary away: what it stood for (`state`, what the app kept of it) is not
    /// told of again. Mail that came after it is still followed, and told of in a summary again
    /// (quietly) when any is left.
    pub(crate) fn forget(&mut self, session: &Session, account: u64, state: &str, only_new_mail: bool) -> Vec<Event> {
        let (Some(swept), Some(group)) = (Group::parse(state), self.groups.get_mut(&account)) else { return Vec::new() };
        let gone: HashSet<u64> = swept.held.iter().map(|h| h.id).collect();
        let before = group.held.len();
        group.held.retain(|h| !gone.contains(&h.id));
        if group.held.len() == before {
            return Vec::new();
        }
        if group.held.is_empty() {
            self.groups.remove(&account);
            return Vec::new();
        }
        vec![summary(session, account, group, only_new_mail, true)]
    }

    /// A group the app kept (the summary's state) from before a restart. Mail told of since then,
    /// before the app gave it back, stays in the group with it; it is settled at the next change.
    /// What to take off the screen: of both, only the newest few keep a notification.
    pub(crate) fn resume(&mut self, account: u64, state: &str) -> Vec<Event> {
        let Some(mut group) = Group::parse(state) else { return Vec::new() };
        if let Some(since) = self.groups.remove(&account) {
            let known: HashSet<u64> = since.held.iter().map(|h| h.id).collect();
            group.held.retain(|h| !known.contains(&h.id));
            group.held.extend(since.held);
        }
        // Told again at the next settling: a summary that is gone comes back, one that is there is replaced.
        group.stale = true;
        let events = group.trim_posted(account);
        self.groups.insert(account, group);
        events
    }
}

/// The group's summary: the account and how many, or with `only_new_mail` "New mail" and nothing else.
fn summary(session: &Session, account: u64, group: &Group, only_new_mail: bool, quiet: bool) -> Event {
    let lang = session.interface_language;
    let (title, body) = if only_new_mail {
        (lang.t("New mail").to_string(), String::new())
    } else {
        let name = session.mailbox.account(account).map(|a| if a.name.is_empty() { a.email.clone() } else { a.name.clone() }).unwrap_or_default();
        let count = group.count();
        let body = mailcraft_i18n::fmt(lang.tn(count, "{n} new message", "{n} new messages"), &[("n", &count.to_string())]);
        (mailcraft_names::shown(&name, NAME_CHARS), body)
    };
    Event::Notification {
        notification: NotificationRecord {
            key: account,
            topic: NotificationTopic::Mail,
            title,
            body,
            message: None,
            group: Some(NoticeGroup { account, summary: true, quiet, state: group.state() }),
        },
    }
}
