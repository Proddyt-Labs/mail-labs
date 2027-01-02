// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What is kept beside the mailbox for calendar and contacts servers (#209), while a command runs.
//!
//! A command that fails, or that is refused once it has run (an agent's that did more than it may),
//! has the mailbox put back and says that nothing was changed ([`Session::run`]). What the session
//! remembers of those servers goes back with it, and the documents kept beside the mailbox file are
//! let go of only once the command has gone through (#3411): without the one, a change made while
//! an earlier one was on its way is taken for sent, and without the other, a change that waits has
//! no document left to go up in.

use std::collections::{HashMap, HashSet};

use mailcraft_model::{Event, Id};

use crate::Session;

/// What the command under way put aside of the calendar and contacts servers, and what it is to
/// let go of ([`Session::dav_aside`]). Each command has its own; one run inside another hands it on
/// when it has gone through, as the outer one may still fail.
#[derive(Default)]
pub(crate) struct Aside {
    /// As it was before the command first forgot any of it.
    remembered: Option<Box<Remembered>>,
    let_go: Vec<LetGo>,
}

/// Documents kept beside the mailbox that a command is done with.
pub(crate) enum LetGo {
    /// Everything kept for the account beside the mailbox file at this place
    /// ([`crate::dav_raw::drop_all`]).
    #[cfg(not(target_arch = "wasm32"))]
    All(std::path::PathBuf, Id),
    /// The account's documents that no event names any more.
    Events(Id),
    /// The account's cards that no contact names any more.
    Cards(Id),
}

/// What the session remembers of the calendar and contacts servers: see its fields of these names
/// (`dav_…`).
struct Remembered {
    listed: HashMap<Id, i64>,
    asked: HashMap<Id, (i64, usize)>,
    seen: HashMap<Id, HashMap<String, crate::cmd::dav_sync::Seen>>,
    contacts: crate::cmd::dav_contacts::Memory,
    wanted: HashMap<(Id, String), u8>,
    generation: HashMap<Id, u64>,
    sent: HashMap<Id, Event>,
    again: HashSet<Id>,
    own_asked: HashMap<Id, i64>,
    asked_from: HashMap<Id, HashMap<String, (String, String)>>,
}

impl Session {
    /// Called before anything the session remembers of a calendar or contacts server is forgotten:
    /// the command under way gets it back should it fail. (Copied only then, as few commands
    /// forget any of it, and it may be much. Outside a command nothing is put back.)
    pub(crate) fn put_dav_aside(&mut self) {
        if !self.in_command() || self.dav_aside.remembered.is_some() {
            return;
        }
        self.dav_aside.remembered = Some(Box::new(Remembered {
            listed: self.dav_listed.clone(),
            asked: self.dav_asked.clone(),
            seen: self.dav_seen.clone(),
            contacts: self.dav_contacts.clone(),
            wanted: self.dav_wanted.get_mut().map(|wanted| wanted.clone()).unwrap_or_default(),
            generation: self.dav_generation.clone(),
            sent: self.dav_sent.clone(),
            again: self.dav_again.clone(),
            own_asked: self.dav_own_asked.clone(),
            asked_from: self.dav_asked_from.clone(),
        }));
    }

    /// Lets go of documents kept beside the mailbox: once the command under way has gone through,
    /// or now when there is none.
    pub(crate) fn let_dav_go(&mut self, gone: LetGo) {
        if self.in_command() {
            self.dav_aside.let_go.push(gone);
        } else {
            self.let_dav_go_now(gone);
        }
    }

    fn let_dav_go_now(&self, gone: LetGo) {
        match gone {
            #[cfg(not(target_arch = "wasm32"))]
            LetGo::All(place, account) => crate::dav_raw::drop_all(&place, account),
            LetGo::Events(account) => crate::cmd::dav_sync::sweep(self, account, self.path.as_deref()),
            LetGo::Cards(account) => crate::cmd::dav_contacts::sweep_cards(self, account),
        }
    }

    /// A command is done, and the mailbox is as it leaves it: what it put aside goes back when it
    /// failed, and then no document goes. `outer`: what was put aside before it, by the command it
    /// ran inside.
    pub(crate) fn settle_dav_aside(&mut self, outer: Aside, went_through: bool) {
        let Aside { remembered, let_go } = std::mem::replace(&mut self.dav_aside, outer);
        if !went_through {
            if let Some(was) = remembered {
                self.put_dav_back(*was);
            }
        } else if self.in_command() {
            // (What the outer one put aside itself is from before this.)
            if self.dav_aside.remembered.is_none() {
                self.dav_aside.remembered = remembered;
            }
            self.dav_aside.let_go.extend(let_go);
        } else {
            for gone in let_go {
                self.let_dav_go_now(gone);
            }
        }
    }

    fn put_dav_back(&mut self, was: Remembered) {
        self.dav_listed = was.listed;
        self.dav_asked = was.asked;
        self.dav_seen = was.seen;
        self.dav_contacts = was.contacts;
        if let Ok(wanted) = self.dav_wanted.get_mut() {
            *wanted = was.wanted;
        }
        // (No request went out under the number it goes back from: one asked for before is taken in.)
        self.dav_generation = was.generation;
        self.dav_sent = was.sent;
        self.dav_again = was.again;
        self.dav_own_asked = was.own_asked;
        self.dav_asked_from = was.asked_from;
    }
}
