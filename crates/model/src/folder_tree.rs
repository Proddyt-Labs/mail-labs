// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keeping the folders a tree, whatever became of what was asked of their server.
//!
//! A folder lies in one place here ([`Folder::parent`]) and in one on its server
//! ([`crate::ServerFolder::parent`]); while the two differ, the next run asks the server to move it.
//! So a folder put anywhere but where its server has it is moved there too: what is put right here
//! goes to the server's own place for it, and nothing the owner didn't ask for goes up (#3304).

use std::collections::{HashMap, HashSet};

use super::{MAX_DEPTH, Mailbox, Queued};
use crate::sync::Shown;
use crate::{Folder, Id};

/// How often loops that come of putting folders back are looked for again.
const MAX_ROUNDS: usize = 32;

impl Mailbox {
    /// Open every ring of folders that lie in each other: one a refused move left, or a file. Of
    /// each ring one folder goes back to where its server has it, its move called off (the server
    /// can't make it while the others lie as they do); the others, and what lies in them, stay.
    /// Which folders went back.
    ///
    /// A server's folders are a tree, so a ring here has a folder that lies elsewhere there. When
    /// none does (what a file says, or folders only here), one of them goes to the top.
    pub fn untangle_folders(&mut self) -> Vec<Id> {
        let mut back = Vec::new();
        for round in 0..=MAX_ROUNDS {
            let rings = self.folder_rings();
            if rings.is_empty() {
                break;
            }
            let there = self.places_on_server();
            // (The last round only takes to the top, which makes no new ring.)
            let last = round == MAX_ROUNDS;
            let places: Vec<(usize, Option<Place>)> = rings
                .iter()
                .filter_map(|ring| {
                    let elsewhere = |n: &usize| {
                        let f = self.folders.get(*n)?;
                        there.home(f).filter(|home| home.as_ref().map(|h| h.folder) != f.parent).map(|home| (*n, home))
                    };
                    ring.iter().find_map(elsewhere).filter(|_| !last).or(ring.first().map(|n| (*n, None)))
                })
                .collect();
            back.extend(places.iter().filter_map(|(n, _)| self.folders.get(*n)).map(|f| f.id));
            self.put_as_on_server(places);
        }
        back
    }

    /// For a file: every folder lies in one that is there, of its own account, not in itself and
    /// not too deep. One that doesn't goes to where its server has it, else to the top; the server
    /// is asked to move none of them. The lines for the log.
    pub(super) fn repair_folder_places(&mut self) -> Vec<String> {
        let accounts: HashMap<Id, Id> = self.folders.iter().map(|f| (f.id, f.account)).collect();
        let there = self.places_on_server();
        let astray = |f: &Folder| f.parent.is_some_and(|p| p == f.id || accounts.get(&p) != Some(&f.account));
        let home = |f: &Folder| there.home(f).flatten().filter(|home| home.folder != f.id);
        let astray: Vec<_> = self.folders.iter().enumerate().filter(|(_, f)| astray(f)).map(|(n, f)| (n, home(f))).collect();
        let mut put: HashSet<Id> = astray.iter().filter_map(|(n, _)| self.folders.get(*n)).map(|f| f.id).collect();
        self.put_as_on_server(astray);
        put.extend(self.untangle_folders());
        let above: HashMap<Id, Option<Id>> = self.folders.iter().map(|f| (f.id, f.parent)).collect();
        let depth = |f: &Folder| std::iter::successors(f.parent, |p| above.get(p).copied().flatten()).take(MAX_DEPTH + 1).count();
        let deep: Vec<_> = self.folders.iter().enumerate().filter(|(_, f)| depth(f) > MAX_DEPTH).map(|(n, _)| (n, None)).collect();
        put.extend(deep.iter().filter_map(|(n, _)| self.folders.get(*n)).map(|f| f.id));
        self.put_as_on_server(deep);
        self.folders.iter().filter(|f| put.contains(&f.id)).map(|f| format!("folder \"{}\" put back in a place it can have", f.name)).collect()
    }

    /// For a file: a deletion waits only for a folder that isn't here. One of a folder that came
    /// back, or of one that held a folder that did (#3362), is called off: the server would delete
    /// what the owner sees. (One moved out of it that a listing brought back since goes with it no
    /// longer: it isn't among those of the deletion any more.) Its folder list is read afresh, for the server may have the folder
    /// still. How many were called off.
    pub(super) fn repair_folder_deletions(&mut self) -> usize {
        let here: HashSet<(Id, u64)> = self.folders.iter().filter_map(|f| f.server.as_ref().map(|s| (f.account, Shown::key(&s.id)))).collect();
        let mut off: Vec<Id> = Vec::new();
        self.queued.retain(|q| {
            let Queued::DeleteFolder { account, id, shown } = q else { return true };
            let back = here.contains(&(*account, Shown::key(id))) || shown.folders.iter().any(|key| here.contains(&(*account, *key)));
            if back {
                off.push(*account);
            }
            !back
        });
        let called_off = off.len();
        self.read_folder_lists_afresh(off.into_iter().collect());
        called_off
    }

    /// Put each folder (by its place in the list) in its place, or at the top, so that no move of it
    /// waits: when its server last said it lies elsewhere, it counts as lying here, and the folder
    /// list read afresh says where it does (as for a folder in one that isn't listed, #1108).
    fn put_as_on_server(&mut self, places: Vec<(usize, Option<Place>)>) {
        let mut afresh = HashSet::new();
        for (n, home) in places {
            let Some(f) = self.folders.get_mut(n) else { continue };
            let (home, there) = home.map(|h| (h.folder, h.there)).unzip();
            // (Back in the place it had among the folders there, #1514.)
            let place = if f.move_waiting { f.place_before_move } else { None };
            f.set_parent(home);
            f.forget_move();
            f.place = place;
            let there = there.unwrap_or_default();
            if let Some(server) = f.server.as_mut().filter(|s| s.parent != there) {
                server.parent = there;
                afresh.insert(f.account);
            }
        }
        self.read_folder_lists_afresh(afresh);
    }

    /// An Exchange server account's folder list goes on from where it was; it is read from its
    /// start next time. (The other kinds' is always the whole one.)
    fn read_folder_lists_afresh(&mut self, accounts: HashSet<Id>) {
        for server in self.accounts.iter_mut().filter(|a| accounts.contains(&a.id)).filter_map(|a| a.ews.as_mut()) {
            server.hierarchy.clear();
        }
    }

    /// The rings of folders that lie in each other, each by its folders' places in the list.
    fn folder_rings(&self) -> Vec<Vec<usize>> {
        let at: HashMap<Id, usize> = self.folders.iter().enumerate().map(|(n, f)| (f.id, n)).collect();
        let up: Vec<Option<usize>> = self.folders.iter().map(|f| f.parent.and_then(|p| at.get(&p).copied())).collect();
        let above = |n: usize| up.get(n).copied().flatten();
        // (Which way up came by each folder first: none is gone over twice.)
        let mut came: HashMap<usize, usize> = HashMap::with_capacity(up.len());
        let mut rings = Vec::new();
        for start in 0..up.len() {
            let mut next = Some(start);
            while let Some(n) = next.filter(|n| !came.contains_key(n)) {
                came.insert(n, start);
                next = above(n);
            }
            let Some(met) = next.filter(|n| came.get(n) == Some(&start)) else { continue };
            rings.push(std::iter::successors(Some(met), |n| above(*n).filter(|n| *n != met)).collect());
        }
        rings
    }

    fn places_on_server(&self) -> Places {
        let ids = self.folders.iter().filter_map(|f| f.server.as_ref().map(|s| ((f.account, s.id.clone()), f.id)));
        Places(ids.collect())
    }
}

/// The folders here by their account and server id.
struct Places(HashMap<(Id, String), Id>);

impl Places {
    /// Where the server has `f`: in a folder here, or at the top (`Some(None)`). `None` when it
    /// isn't on a server, or lies there in a folder that isn't here.
    fn home(&self, f: &Folder) -> Option<Option<Place>> {
        let there = f.server.as_ref()?.parent.clone();
        if there.is_empty() {
            return Some(None);
        }
        let folder = *self.0.get(&(f.account, there.clone()))?;
        Some(Some(Place { folder, there }))
    }
}

/// A folder to put another in: here, and as its server names it.
struct Place {
    folder: Id,
    there: String,
}
