// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A mailbox with more folders than are listed (#3144): the list is taken in part, says so, and
//! never has anything look deleted.

use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, MAX_LISTED_FOLDERS};

use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn run_from(standin: &StandIn, hierarchy: &str) -> Vec<EwsMailResult> {
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let request =
        EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), list_folders: true, hierarchy: hierarchy.into(), ..Default::default() };
    let mut pieces = Vec::new();
    block_on(sync_mail(&client, standin, &request, &AtomicBool::new(false), &mut |_| true, &mut |piece| pieces.push(piece))).unwrap();
    pieces
}

fn list_of(pieces: &[EwsMailResult]) -> &EwsMailResult {
    pieces.iter().find(|p| p.folders.is_some()).unwrap()
}

/// `count` folders, with short ids so that the test is quick, ahead of the server's own ones in its
/// list when `first`.
fn crowded(count: usize, first: bool) -> StandIn {
    let standin = StandIn::new();
    {
        let mut state = standin.state();
        state.deliver("inbox", "Kickoff", false);
        let own = if first { std::mem::take(&mut state.folders) } else { Vec::new() };
        let top = own.iter().chain(&state.folders).find(|f| f.distinguished == "msgfolderroot").unwrap().id.clone();
        for n in 0..count {
            let folder = standin::Folder {
                distinguished: String::new(),
                id: format!("AAMkF{n}"),
                name: format!("Case {n}"),
                total: 0,
                unread: 0,
                parent: top.clone(),
                class: "IPF.Note".into(),
            };
            state.folders.push(folder);
        }
        state.folders.extend(own);
    }
    standin
}

/// Before, the run said it couldn't read the folders and read no mail at all, every time.
#[test]
fn a_list_of_more_folders_than_are_listed_is_taken_in_part() {
    // (The server names its own folders last: they are listed first all the same.)
    let standin = crowded(MAX_LISTED_FOLDERS + 10, true);
    let pieces = run_from(&standin, "");
    let piece = list_of(&pieces);
    assert!(piece.folders.as_ref().unwrap().in_part, "so that no state kept from before is gone on from");
    piece.check().unwrap();
    let list = piece.folders.as_ref().unwrap();
    assert!((MAX_LISTED_FOLDERS - 1..=MAX_LISTED_FOLDERS).contains(&list.changed.len()), "{}", list.changed.len());
    for name in ["Inbox", "Drafts", "Sent Items", "Deleted Items"] {
        assert!(list.changed.iter().any(|f| f.name == name), "{name}");
    }
    // Nothing is gone for not being in it, and it is read from its start again next time.
    assert!(!list.afresh && piece.hierarchy.is_empty());
    let outbox = &list.left_out;
    assert!(list.deleted.iter().all(|id| outbox.contains(id)), "only the empty Outbox is left out: {:?}", list.deleted.len());
    // The Inbox's mail came, and the run is not a whole one, so its end sweeps nothing.
    let last = pieces.last().unwrap();
    assert!(pieces.iter().any(|p| p.pages.iter().any(|page| page.messages.iter().any(|m| m.subject == "Kickoff"))));
    assert!(!last.whole && !last.partial);
    assert_eq!(last.errors.iter().filter(|line| line.contains("more folders")).count(), 1, "{:?}", last.errors);
}

/// A mailbox at the most is listed whole, as before.
#[test]
fn a_list_of_as_many_folders_as_are_listed_is_whole() {
    let standin = crowded(MAX_LISTED_FOLDERS - 20, false);
    let pieces = run_from(&standin, "");
    let piece = list_of(&pieces);
    let list = piece.folders.as_ref().unwrap();
    assert!(list.afresh && !piece.hierarchy.is_empty() && list.changed.len() > MAX_LISTED_FOLDERS - 20);
    assert!(pieces.last().unwrap().errors.is_empty(), "{:?}", pieces.last().unwrap().errors);
}

/// A folder is listed with those it lies in, whatever order the server names them in.
#[test]
fn a_list_in_part_has_the_folder_above_each_it_has() {
    let standin = crowded(MAX_LISTED_FOLDERS + 500, true);
    {
        let mut state = standin.state();
        // (Each of the first 300 named lies in one of the last named.)
        for n in 0..300usize {
            let above = format!("AAMkF{}", MAX_LISTED_FOLDERS + 499 - n);
            state.folders.iter_mut().find(|f| f.id == format!("AAMkF{n}")).unwrap().parent = above;
        }
    }
    let pieces = run_from(&standin, "");
    let list = list_of(&pieces).folders.as_ref().unwrap();
    let ids: std::collections::HashSet<&str> = list.changed.iter().map(|f| f.id.as_str()).collect();
    assert!(list.changed.iter().all(|f| f.parent.is_empty() || ids.contains(f.parent.as_str())));
}

/// More changes than are taken in, in a mailbox that has fewer folders than that: the list is read
/// from its start, whole, and goes on from there. Before, every run met the same changes.
#[test]
fn a_delta_of_more_changes_than_are_taken_in_reads_the_list_afresh() {
    let standin = StandIn::new();
    let from = list_of(&run_from(&standin, "")).hierarchy.clone();
    {
        let mut state = standin.state();
        for n in 0..=MAX_LISTED_FOLDERS {
            state.folder_log.push(standin_mail::FolderLog { rev: u64::MAX, id: format!("AAMkGone{n}"), kind: "Delete" });
        }
    }
    let pieces = run_from(&standin, &from);
    let piece = list_of(&pieces);
    piece.check().unwrap();
    let list = piece.folders.as_ref().unwrap();
    assert!(list.afresh && !piece.hierarchy.is_empty() && list.changed.iter().any(|f| f.name == "Inbox"), "{list:?}");
    assert!(pieces.last().unwrap().errors.is_empty(), "{:?}", pieces.last().unwrap().errors);
}

/// A folder moved while the list is read is named twice: the last counts, as in a whole list (#3189).
#[test]
fn a_list_in_part_has_a_folder_where_it_was_said_to_be_last() {
    let standin = crowded(MAX_LISTED_FOLDERS + 10, true);
    {
        let mut state = standin.state();
        // (To the top: the folders there are those a list in part has first.)
        let moved = state.folders[0].clone();
        state.folders[0].parent = state.folders[1].id.clone();
        let mut calendar = state.folders[2].clone();
        calendar.class = "IPF.Appointment".into();
        state.folders.splice(3..3, [moved, calendar]);
    }
    let pieces = run_from(&standin, "");
    let folders = &list_of(&pieces).folders.as_ref().unwrap().changed;
    let of = |id: &str| folders.iter().filter(|f| f.id == id).map(|f| f.parent.as_str()).collect::<Vec<_>>();
    assert_eq!(of("AAMkF0"), [""]);
    assert!(of("AAMkF2").is_empty(), "a calendar by now");
}

/// The server's own folders come first only with every folder above them: one that lies deeper than
/// is followed isn't listed below some of those alone, which would put it at the top here.
#[test]
fn a_list_in_part_has_no_folder_without_one_above_it_however_deep() {
    let standin = crowded(MAX_LISTED_FOLDERS + 300, false);
    {
        let mut state = standin.state();
        // (Drafts below 70 folders, the topmost of which is named after more than a list in part has.)
        for n in 0..70usize {
            let above = if n == 69 { format!("AAMkF{}", MAX_LISTED_FOLDERS + 100) } else { format!("AAMkF{}", n + 1) };
            state.folders.iter_mut().find(|f| f.id == format!("AAMkF{n}")).unwrap().parent = above;
        }
        state.folders.iter_mut().find(|f| f.distinguished == "drafts").unwrap().parent = "AAMkF0".into();
    }
    let pieces = run_from(&standin, "");
    let list = list_of(&pieces).folders.as_ref().unwrap();
    let ids: std::collections::HashSet<&str> = list.changed.iter().map(|f| f.id.as_str()).collect();
    assert!(ids.len() < MAX_LISTED_FOLDERS, "the case is one of a list in part");
    let alone: Vec<_> =
        list.changed.iter().filter(|f| !f.parent.is_empty() && !ids.contains(f.parent.as_str())).map(|f| (&f.id, &f.parent)).collect();
    assert!(alone.is_empty(), "{alone:?}");
}
