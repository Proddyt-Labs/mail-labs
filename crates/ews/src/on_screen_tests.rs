// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder on screen in a run of every folder (Q15), against the strict stand-in: it is read
//! right after the Inbox, and a folder that comes on screen while the run is under way is read
//! next, unless it was read already. Every folder is read once all the same.

use std::cell::RefCell;
use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{EwsMailRequest, EwsMailResult, EwsScope};

use crate::standin::{AUTHORIZATION, StandIn, block_on};
use crate::*;

const URL: &str = "https://mail.example.org/EWS/Exchange.asmx";

fn request() -> EwsMailRequest {
    EwsMailRequest { email: "ada@example.org".into(), url: URL.into(), list_folders: true, ..Default::default() }
}

/// A stand-in with three folders of the owner's besides the server's own, each with a message.
fn standin() -> StandIn {
    let standin = StandIn::new();
    {
        let mut s = standin.state();
        for name in ["Alpha", "Beta", "Gamma"] {
            s.add_folder(name);
        }
        let ids: Vec<String> = s.folders.iter().filter(|f| ["Alpha", "Beta", "Gamma"].contains(&f.name.as_str())).map(|f| f.id.clone()).collect();
        for id in ids {
            s.deliver(&id, "Hello", false);
        }
        s.deliver("inbox", "New", false);
    }
    standin
}

/// The folders read, in the order their first page came.
fn read_order(pieces: &[EwsMailResult]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for page in pieces.iter().flat_map(|p| &p.pages) {
        if !out.contains(&page.folder) {
            out.push(page.folder.clone());
        }
    }
    out
}

/// Runs `request` with `on_screen` saying what the host says, `after` seeing each piece.
fn run(
    standin: &StandIn,
    request: &EwsMailRequest,
    on_screen: &dyn Fn() -> Option<String>,
    after: &mut dyn FnMut(&EwsMailResult),
) -> Vec<EwsMailResult> {
    let client = Client::new(URL, Secret::new(AUTHORIZATION)).unwrap();
    let mut pieces = Vec::new();
    block_on(sync_mail_following(&client, standin, request, &AtomicBool::new(false), &mut |_| true, on_screen, &mut |piece| {
        after(&piece);
        pieces.push(piece);
    }))
    .unwrap();
    pieces
}

fn plain(standin: &StandIn) -> Vec<String> {
    read_order(&run(standin, &request(), &|| None, &mut |_| {}))
}

#[test]
fn the_folder_the_request_names_is_read_right_after_the_inbox() {
    let standin = standin();
    let inbox = standin.state().folder_id("inbox").unwrap();
    let before = plain(&standin);
    assert_eq!(before.first(), Some(&inbox));
    // The last folder of the run, named as the folder on screen.
    let last = before.last().unwrap().clone();
    assert_ne!(last, inbox);
    let pieces = run(&standin, &EwsMailRequest { on_screen: last.clone(), ..request() }, &|| None, &mut |_| {});
    let order = read_order(&pieces);
    assert_eq!(&order[..2], [inbox.clone(), last.clone()]);
    // Every folder once, the others in their order.
    let mut rest = before.clone();
    rest.retain(|id| *id != last);
    rest.insert(1, last);
    assert_eq!(order, rest);
    assert!(pieces.last().unwrap().whole, "still a run of every folder");
}

#[test]
fn a_folder_that_comes_on_screen_during_the_run_is_read_next() {
    let standin = standin();
    let before = plain(&standin);
    assert!(before.len() >= 5, "{before:?}");
    let (second, wanted) = (before[1].clone(), before[before.len() - 1].clone());
    // The owner selects `wanted` once the second folder's mail has come.
    let shown = RefCell::new(String::new());
    let pieces = run(&standin, &request(), &|| Some(shown.borrow().clone()), &mut |piece| {
        if piece.pages.iter().any(|page| page.folder == second && page.last) {
            *shown.borrow_mut() = wanted.clone();
        }
    });
    let order = read_order(&pieces);
    assert_eq!(order[2], wanted, "{order:?}");
    assert_eq!(order.len(), before.len(), "every folder once");
}

#[test]
fn a_folder_read_already_is_not_read_again_when_it_comes_on_screen() {
    let standin = standin();
    let before = plain(&standin);
    let inbox = before[0].clone();
    // The Inbox comes on screen after it was read: nothing changes.
    let pieces = run(&standin, &request(), &|| Some(inbox.clone()), &mut |_| {});
    assert_eq!(read_order(&pieces), before);
    let inbox_pages = pieces.iter().flat_map(|p| &p.pages).filter(|page| page.folder == inbox && page.last).count();
    assert_eq!(inbox_pages, 1, "read once");
    // A folder the run doesn't have (another account's) changes nothing either.
    let pieces = run(&standin, &request(), &|| Some("NOT-HERE".into()), &mut |_| {});
    assert_eq!(read_order(&pieces), before);
}

#[test]
fn a_light_run_and_the_inbox_pass_read_what_they_were_asked_whatever_is_on_screen() {
    let standin = standin();
    let before = plain(&standin);
    let (inbox, other, shown) = (before[0].clone(), before[1].clone(), before[2].clone());
    let light = EwsMailRequest { scope: EwsScope::Light { also: vec![other.clone()] }, list_folders: false, ..request() };
    let pieces = run(&standin, &light, &|| Some(shown.clone()), &mut |_| {});
    assert_eq!(read_order(&pieces), [inbox.clone(), other]);
    let pass = EwsMailRequest { inbox_pass: true, scope: EwsScope::Light { also: Vec::new() }, list_folders: false, ..request() };
    let pieces = run(&standin, &pass, &|| Some(shown.clone()), &mut |_| {});
    assert_eq!(read_order(&pieces), [inbox]);
}

#[test]
fn next_first_moves_only_a_folder_still_to_be_read() {
    let mut read: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| (*s).to_owned()).collect();
    crate::run::next_first(&mut read, 1, "d");
    assert_eq!(read, ["a", "d", "b", "c"]);
    crate::run::next_first(&mut read, 2, "a");
    assert_eq!(read, ["a", "d", "b", "c"], "read already");
    crate::run::next_first(&mut read, 2, "");
    crate::run::next_first(&mut read, 9, "c");
    crate::run::next_first(&mut read, 2, "zzz");
    assert_eq!(read, ["a", "d", "b", "c"]);
}
