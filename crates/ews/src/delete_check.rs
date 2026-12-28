// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the server holds in a folder before it is asked to delete it for good (AU3-H7).
//!
//! `DeleteFolder` takes with the folder whatever the server holds in it and under it, including
//! what this program hasn't brought down yet: mail that arrived since the last run, a folder made
//! elsewhere. So before it is asked, the folder list (the mailbox's, or its online archive's in a
//! run of that) is read from its start (`SyncFolderHierarchy` with no state), the folders under
//! the one to delete are found in it (mail folders only, as the list has them), and each one's
//! items are read from their start (`SyncFolderItems` with no state), and set against what the
//! owner had of them when he deleted it ([`Shown`]). Anything more keeps the folder on the server,
//! and so does a folder under it that isn't a mail folder, or can't be read: the owner isn't shown
//! it, and it may hold mail, or a mail folder (#3141). One whose place the list doesn't say may be
//! under it. The folder itself is gone only when the server said that the list ended, and no entry of it
//! is the folder or lies in it, or may.
//!
//! A server may hide a folder and list those in it. The list then names a parent that it doesn't have, and
//! the server is asked where that one lies (`GetFolder`, #3189). Under the folder it keeps it, as the owner
//! isn't shown it; and so does one that the server doesn't place, as it may be there. The price: a server
//! that hides a folder and won't say where it lies has deletions refused. An ordinary deletion asks nothing
//! more: the one parent its list doesn't have is the top of the mail, and the folder lies in that. When the
//! list doesn't have the folder either, that isn't known, and the top is asked about too: one request.
//!
//! `DeleteFolder` takes no condition on what the folder holds: what comes into a folder after it was
//! read here, and before that request, goes with it. In between, a busy server may ask to be waited
//! for, minutes at a time. So a check that had to wait after its first answer allows no deletion
//! ([`Found::Stale`]), nor does one after which `DeleteFolder` had to wait: it is made again (`up.rs`).
//!
//! Every list is capped and every walk bounded; a check that can't be finished is no check, and
//! the folder isn't deleted. A list is read on until the server says that it ended or, where it doesn't
//! say, until a page brings nothing and has the state it was asked from: asking on would be the same
//! request ([`Reach`], #3141). An answer that isn't whole is no check either, nor one with something in
//! it that its reader passes over: its class is `Warning`, or it has a change of a kind this program
//! doesn't know or of another namespace, more in one change than its reader takes, or the changes or the
//! flag twice. Nothing read here is kept: the states the server gives are let go.

use std::collections::{HashMap, HashSet};

use mailcraft_model::sync::{MAX_SHOWN_FOLDERS, MAX_SHOWN_MESSAGES, Shown};

use crate::error::ResponseCode;
use crate::folder::{FolderPlaces, MAX_FOLDERS};
use crate::hierarchy::SyncFolderHierarchy;
use crate::http::HttpExchange;
use crate::items::{Shape, SyncFolderItems};
use crate::reply::Reach;
use crate::run::{Asked, MAX_HIERARCHY_PAGES, MIN_PAGE, PAGE, Run};

/// Most pages of all the items the check reads.
const MAX_ITEM_PAGES: usize = MAX_SHOWN_MESSAGES / PAGE as usize + 1;
/// Deepest a folder is followed.
const MAX_DEPTH: usize = 64;
/// Most requests for where the folders lie that the list names and doesn't have, each a level further up.
pub(crate) const MAX_PLACE_ASKS: usize = 8;

/// What the check found.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// The server doesn't have the folder.
    Gone,
    /// How many folders and messages the server holds in it and under it that weren't shown.
    Unshown(u32),
    /// Nothing that wasn't shown, but the server was too busy and was waited for after the first of
    /// it was read: it may hold more by now, so the check is made again.
    Stale,
    /// The check couldn't be finished: the folder isn't deleted.
    Unknown,
}

impl<E: HttpExchange> Run<'_, E> {
    /// What the server holds in the folder `id` beyond `shown`. An error is one that ends the run
    /// (called off, the sign-in refused, the server busy or out of reach): the deletion then
    /// waits, unsent.
    pub(crate) async fn unshown(&mut self, id: &str, shown: &Shown) -> Result<Found, Asked> {
        let (shown_folders, mut shown_messages) = shown.sets();
        // Every mail folder the server has, by the folder it lies in (one moved while the list was
        // read comes again in a later page: by both).
        let mut under: HashMap<String, Vec<String>> = HashMap::new();
        let mut known: HashSet<String> = HashSet::new();
        // The folder each lies in, of every folder the list has, a mail folder or not.
        let mut above: HashMap<String, String> = HashMap::new();
        // The folders that can't be looked into, by the folder each lies in.
        let mut unchecked: HashSet<String> = HashSet::new();
        // An entry the list passed over is the folder itself, or may be (its id couldn't be read).
        let mut passed_over = false;
        // The folders the list named, one named again counted again.
        let mut listed = 0usize;
        // The run's waits for a busy server when the first page of the list was in.
        let mut waits = None;
        let mut state = String::new();
        let mut reach = Reach::More;
        // (No more pages than a run's read follows: a folder kept comes back only in that read.)
        for _ in 0..MAX_HIERARCHY_PAGES {
            // (The run's own store's: a folder of the online archive is only in the archive's, #3141.)
            let op = SyncFolderHierarchy::new(&state).in_store(self.store);
            let page = match self.ask(&op.element(), &|reply| op.answer(reply)).await {
                Ok(page) => page,
                Err(stop @ Asked::Stop(_)) => return Err(stop),
                Err(_) => return Ok(Found::Unknown),
            };
            waits.get_or_insert(self.waits);
            for folder in page.changed {
                listed = listed.saturating_add(1);
                if listed > MAX_SHOWN_FOLDERS.saturating_mul(4) {
                    return Ok(Found::Unknown);
                }
                // (One whose place the list doesn't say may lie under the folder, #3141. Where the
                // folder itself lies doesn't matter.)
                if folder.parent.is_empty() && folder.id != id {
                    unchecked.insert(String::new());
                }
                known.insert(folder.id.clone());
                above.insert(folder.id.clone(), folder.parent.clone());
                under.entry(folder.parent).or_default().push(folder.id);
            }
            // Mail folders the list couldn't read (no usable id or name), and those that aren't mail
            // folders.
            for (skipped, parent) in page.passed_over {
                listed = listed.saturating_add(1);
                if listed > MAX_SHOWN_FOLDERS.saturating_mul(4) || unchecked.len() >= MAX_SHOWN_FOLDERS {
                    return Ok(Found::Unknown);
                }
                passed_over |= skipped.is_empty() || skipped == id;
                if !skipped.is_empty() {
                    above.insert(skipped, parent.clone());
                }
                unchecked.insert(parent);
            }
            (state, reach) = (page.state, page.reach);
            if reach != Reach::More {
                break;
            }
        }
        if matches!(reach, Reach::More | Reach::Unread) {
            return Ok(Found::Unknown);
        }
        // (Where the server never said that the list ended, the folder may be in what it left out (#3189).
        // Nor is a list with no mail folder at all taken for whole, as a mailbox always has one. An online
        // archive may have none: there the deletion of a folder already gone is refused too.)
        let gone = !known.contains(id);
        if gone && (reach != Reach::End || passed_over || known.is_empty()) {
            return Ok(Found::Unknown);
        }
        // (One whose place couldn't be read may lie in the folder, whatever the others do.)
        if unchecked.contains("") || !self.place_unlisted(id, &under, &mut above, &mut unchecked).await? {
            return Ok(Found::Unknown);
        }
        // One that went with it here and lies elsewhere there, moved out by another program: it comes back
        // here, and a list that goes on from where it was may not name what lies in it, so the list is read
        // afresh.
        let elsewhere = |seen: &HashSet<String>| known.iter().any(|f| !seen.contains(f) && shown_folders.contains(&Shown::key(f)));
        if gone {
            self.reread_folders |= elsewhere(&HashSet::new());
            // (Not when a folder lies in it: one of the list, or one that the list names and doesn't have.)
            return Ok(if under.contains_key(id) || unchecked.contains(id) { Found::Unknown } else { Found::Gone });
        }
        // The folder and those under it.
        let mut unshown = 0u32;
        let mut walked: Vec<String> = vec![id.to_owned()];
        let mut seen: HashSet<String> = HashSet::from([id.to_owned()]);
        let mut level: Vec<String> = vec![id.to_owned()];
        for _ in 0..MAX_DEPTH {
            let mut next = Vec::new();
            for parent in &level {
                for child in under.get(parent).map(Vec::as_slice).unwrap_or_default() {
                    if !seen.insert(child.clone()) {
                        continue;
                    }
                    if seen.len() > MAX_SHOWN_FOLDERS {
                        return Ok(Found::Unknown);
                    }
                    if !shown_folders.contains(&Shown::key(child)) {
                        unshown = unshown.saturating_add(1);
                    }
                    next.push(child.clone());
                    walked.push(child.clone());
                }
            }
            if next.is_empty() {
                level = next;
                break;
            }
            level = next;
        }
        if !level.is_empty() {
            return Ok(Found::Unknown);
        }
        self.reread_folders |= elsewhere(&seen);
        // A folder in it that can't be looked into: what it holds, and what lies under it, can't be told,
        // and the deletion would take it unseen.
        if walked.iter().any(|f| unchecked.contains(f)) {
            return Ok(Found::Unknown);
        }
        // The items of each.
        let mut pages = 0usize;
        let mut messages = 0usize;
        for folder in &walked {
            let mut state = String::new();
            // (A page too heavy to read is asked smaller, as a run's read of the folder is (#1784);
            // the pages stay capped, so a folder too heavy to be checked that way keeps it, #2417.)
            let mut size = PAGE;
            // An answer was too heavy to read, and nothing of it has come in a smaller page yet.
            let mut heavy = false;
            loop {
                pages = pages.saturating_add(1);
                if pages > MAX_ITEM_PAGES {
                    return Ok(Found::Unknown);
                }
                // (The ids alone, all this needs of an item: Exchange 2010 refuses a page asked for with
                // the recipients (#1349), and Zimbra leaves the ids out when anything else is asked for
                // (#2045), so there a folder with mail in it could never be checked, #3189.)
                let op = SyncFolderItems::new(folder, &state, size, Shape::Ids);
                let page = match self.ask(&op.element(), &|reply| op.answer(reply)).await {
                    Ok(page) => page,
                    Err(Asked::TooLarge) if size > MIN_PAGE => {
                        size = (size / 2).max(MIN_PAGE);
                        heavy = true;
                        continue;
                    }
                    // (Gone meanwhile: the folder, when it is the one to delete; else nothing of it.)
                    Err(Asked::Code(ResponseCode::FolderNotFound)) if folder == id => return Ok(Found::Gone),
                    Err(Asked::Code(ResponseCode::FolderNotFound)) => break,
                    Err(stop @ Asked::Stop(_)) => return Err(stop),
                    Err(_) => return Ok(Found::Unknown),
                };
                // (One whose read state changed is there too, listed before or not.)
                for id in page.messages.iter().map(|m| &m.server.id).chain(page.read.iter().map(|r| &r.id)) {
                    messages = messages.saturating_add(1);
                    if messages > MAX_SHOWN_MESSAGES {
                        return Ok(Found::Unknown);
                    }
                    // (Counted once, however often it is named.)
                    if shown_messages.insert(Shown::key(id)) {
                        unshown = unshown.saturating_add(1);
                    }
                }
                // (One that only says that items are gone brings nothing of it.)
                heavy &= page.messages.is_empty() && page.read.is_empty();
                state = page.state;
                match page.reach {
                    Reach::More => {}
                    Reach::End | Reach::Still if !heavy => break,
                    _ => return Ok(Found::Unknown),
                }
            }
            // (Enough to know: the folders after it are read when the check is made again.)
            if unshown == 0 && waits != Some(self.waits) {
                return Ok(Found::Stale);
            }
        }
        Ok(Found::Unshown(unshown))
    }

    /// Asks where the folders lie that the list names as the place of another (`under`, `unchecked`) and
    /// doesn't have (`above`), and then what those lie in, until it is known of each whether it is under
    /// the folder `id`. Where each lies goes into `unchecked`, as the owner isn't shown it. What the folder
    /// `id` lies in isn't under it, nor is the top of the mail, nor the root which that lies in. `false`: the
    /// server doesn't say it of one, or gives that one another id than the list does, or some lie in each
    /// other, or there are more than are asked for.
    async fn place_unlisted(
        &mut self,
        id: &str,
        under: &HashMap<String, Vec<String>>,
        above: &mut HashMap<String, String>,
        unchecked: &mut HashSet<String>,
    ) -> Result<bool, Asked> {
        let mut asked: HashSet<String> = HashSet::new();
        for asks in 0..=MAX_PLACE_ASKS {
            // The folder, and what it lies in, up to the top.
            let mut over: HashSet<&str> = HashSet::new();
            let mut at = id;
            while over.insert(at) {
                at = above.get(at).map_or("", String::as_str);
            }
            let named = under.keys().chain(&*unchecked).filter(|named| !above.contains_key(*named) && !over.contains(named.as_str()));
            let mut ids: Vec<String> = named.cloned().collect();
            ids.sort_unstable();
            ids.dedup();
            if ids.is_empty() {
                // (Up from each that was asked for, through those of the list too, to the folder, one that it lies
                // in, or the top. One that goes round and round lies nowhere that is known.)
                for folder in &asked {
                    let mut way: HashSet<&str> = HashSet::new();
                    let mut at = folder.as_str();
                    while !over.contains(at) {
                        if !way.insert(at) {
                            return Ok(false);
                        }
                        at = above.get(at).map_or("", String::as_str);
                    }
                    over.extend(way);
                }
                return Ok(true);
            }
            if asks == MAX_PLACE_ASKS || ids.len() >= MAX_FOLDERS {
                break;
            }
            let op = FolderPlaces { store: self.store, ids: &ids };
            let mut places = match self.ask(&op.element(), &|reply| op.answer(reply)).await {
                Ok(places) => places.into_iter(),
                Err(stop @ Asked::Stop(_)) => return Err(stop),
                Err(_) => return Ok(false),
            };
            // (The root lies in nothing. Where the server says nothing of the top, both are empty.)
            let (top, root) = places.next().unwrap_or_default();
            above.entry(root.clone()).or_default();
            above.insert(top, root);
            for (folder, (said, parent)) in ids.into_iter().zip(places) {
                // (The top and the root may be asked for by their ids too: the first answer placed them.)
                if parent.is_empty() && above.contains_key(&folder) {
                    continue;
                }
                if parent.is_empty() || said != folder {
                    return Ok(false);
                }
                unchecked.insert(parent.clone());
                above.insert(folder.clone(), parent);
                asked.insert(folder);
            }
        }
        Ok(false)
    }
}
