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
//! under it. The folder itself is gone only when no entry of the list is it, or may be it.
//!
//! `DeleteFolder` takes no condition on what the folder holds: what comes into a folder after it was
//! read here, and before that request, goes with it. In between, a busy server may ask to be waited
//! for, minutes at a time. So a check that had to wait after its first answer allows no deletion
//! ([`Found::Stale`]), nor does one after which `DeleteFolder` had to wait: it is made again (`up.rs`).
//!
//! Every list is capped and every walk bounded; a check that can't be finished is no check, and
//! the folder isn't deleted. A page that brings something and doesn't say whether it is the last is
//! no end either: the list is read on until the server says so, or a page brings nothing (#3141).
//! Nothing read here is kept: the states the server gives are let go.

use std::collections::{HashMap, HashSet};

use mailcraft_model::sync::{MAX_SHOWN_FOLDERS, MAX_SHOWN_MESSAGES, Shown};

use crate::error::ResponseCode;
use crate::hierarchy::SyncFolderHierarchy;
use crate::http::HttpExchange;
use crate::items::{Shape, SyncFolderItems};
use crate::run::{Asked, MAX_HIERARCHY_PAGES, MIN_PAGE, PAGE, Run};

/// Most pages of all the items the check reads.
const MAX_ITEM_PAGES: usize = MAX_SHOWN_MESSAGES / PAGE as usize + 1;
/// Deepest a folder is followed.
const MAX_DEPTH: usize = 64;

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
        let (shown_folders, shown_messages) = shown.sets();
        // Every mail folder the server has, by the folder it lies in (one moved while the list was
        // read comes again in a later page: by both).
        let mut under: HashMap<String, Vec<String>> = HashMap::new();
        let mut known: HashSet<String> = HashSet::new();
        // The folders that can't be looked into, by the folder each lies in.
        let mut unchecked: HashSet<String> = HashSet::new();
        // An entry the list passed over is the folder itself, or may be (its id couldn't be read).
        let mut passed_over = false;
        // The mail folders the list named, one named again counted again.
        let mut listed = 0usize;
        // The run's waits for a busy server when the first page of the list was in.
        let mut waits = None;
        let mut state = String::new();
        let mut ended = false;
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
                under.entry(folder.parent).or_default().push(folder.id);
            }
            passed_over |= page.skipped_ids.iter().any(|skipped| skipped.is_empty() || skipped == id);
            // Mail folders the list couldn't read (no usable id or name), and those that aren't mail
            // folders.
            for parent in page.unreadable.into_iter().chain(page.not_mail) {
                if unchecked.len() >= MAX_SHOWN_FOLDERS {
                    return Ok(Found::Unknown);
                }
                unchecked.insert(parent);
            }
            state = page.state;
            if page.last && !page.unsaid {
                ended = true;
                break;
            }
        }
        if !ended {
            return Ok(Found::Unknown);
        }
        if !known.contains(id) {
            return Ok(if passed_over { Found::Unknown } else { Found::Gone });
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
        // A folder in it that can't be looked into (or one whose place couldn't be read): what it
        // holds, and what lies under it, can't be told, and the deletion would take it unseen.
        if unchecked.contains("") || walked.iter().any(|f| unchecked.contains(f)) {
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
            loop {
                pages = pages.saturating_add(1);
                if pages > MAX_ITEM_PAGES {
                    return Ok(Found::Unknown);
                }
                let op = SyncFolderItems::new(folder, &state, size, Shape::Lean);
                let page = match self.ask(&op.element(), &|reply| op.answer(reply)).await {
                    Ok(page) => page,
                    Err(Asked::TooLarge) if size > MIN_PAGE => {
                        size = (size / 2).max(MIN_PAGE);
                        continue;
                    }
                    // (Gone meanwhile: the folder, when it is the one to delete; else nothing of it.)
                    Err(Asked::Code(ResponseCode::FolderNotFound)) if folder == id => return Ok(Found::Gone),
                    Err(Asked::Code(ResponseCode::FolderNotFound)) => break,
                    Err(stop @ Asked::Stop(_)) => return Err(stop),
                    Err(_) => return Ok(Found::Unknown),
                };
                for message in &page.messages {
                    messages = messages.saturating_add(1);
                    if messages > MAX_SHOWN_MESSAGES {
                        return Ok(Found::Unknown);
                    }
                    if !shown_messages.contains(&Shown::key(&message.server.id)) {
                        unshown = unshown.saturating_add(1);
                    }
                }
                state = page.state;
                if page.last && !page.unsaid {
                    break;
                }
            }
            // (Enough to know: the folders after it are read when the check is made again.)
            if unshown == 0 && waits != Some(self.waits) {
                return Ok(Found::Stale);
            }
        }
        Ok(Found::Unshown(unshown))
    }
}
