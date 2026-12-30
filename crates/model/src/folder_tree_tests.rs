// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The folder tree and its server's (#3304, #3343, #3362), as [`crate::Mailbox::repair`] and
//! [`crate::Mailbox::delete_folder`] keep them:
//!
//! - following a folder's parents always ends at the top;
//! - deleting a folder for good asks the server for every folder that goes, by where each lies there;
//! - a deletion waits only for a folder that isn't here;
//! - a repair is never a change the server is asked for.
//!
//! Every name and id is invented.

use proptest::prelude::*;

use crate::sync::Shown;
use crate::*;

/// An Exchange server account whose folder list was read.
fn mailbox() -> (Mailbox, Id) {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "ada@example.org");
    let account = mb.accounts[0].id;
    mb.accounts[0].kind = AccountKind::Exchange;
    mb.accounts[0].ews =
        Some(EwsServer { url: "https://exchange.example.org/EWS/Exchange.asmx".into(), hierarchy: "H".into(), parents: true, ..Default::default() });
    (mb, account)
}

/// A folder the server has at `there` (its id is its name; empty: the top), which lies there here too.
fn served(mb: &mut Mailbox, account: Id, name: &str, there: &str) -> Id {
    let parent = mb.folder_by_server(account, there);
    let id = mb.add_folder(account, parent, name).unwrap();
    mb.folder_mut(id).unwrap().server = Some(ServerFolder { id: name.into(), name: name.into(), parent: there.into(), ..Default::default() });
    id
}

/// Put `id` under `parent` with no check, as a file or an older version may have it.
fn put(mb: &mut Mailbox, id: Id, parent: Option<Id>) {
    mb.folder_mut(id).unwrap().set_parent(parent);
}

/// The mailbox as it is after it was saved and opened again.
fn reopened(mb: &Mailbox) -> Mailbox {
    let mut back: Mailbox = serde_json::from_str(&serde_json::to_string(mb).unwrap()).unwrap();
    back.repair();
    back
}

/// The folders the server would be asked to move: those that lie elsewhere here than there.
fn moves(mb: &Mailbox) -> Vec<String> {
    let there = |f: &Folder| f.parent.map_or(Some(String::new()), |p| mb.folder(p).and_then(|p| p.server.as_ref()).map(|s| s.id.clone()));
    let mut out: Vec<String> =
        mb.folders.iter().filter(|f| f.server.as_ref().is_some_and(|s| there(f).as_ref() != Some(&s.parent))).map(|f| f.name.clone()).collect();
    out.sort();
    out
}

fn deletions(mb: &Mailbox) -> Vec<&str> {
    let mut out: Vec<&str> =
        mb.queued.iter().filter_map(|q| if let Queued::DeleteFolder { id, .. } = q { Some(id.as_str()) } else { None }).collect();
    out.sort_unstable();
    out
}

fn loops(mb: &Mailbox) -> bool {
    mb.folders
        .iter()
        .any(|f| std::iter::successors(f.parent, |p| mb.folder(*p).and_then(|p| p.parent)).take(mb.folders.len() + 1).count() > mb.folders.len())
}

/// Projects with Clients and Old in it, Invoices in Clients, as the server has them.
fn tree() -> (Mailbox, Id, [Id; 4]) {
    let (mut mb, account) = mailbox();
    let projects = served(&mut mb, account, "Projects", "");
    let clients = served(&mut mb, account, "Clients", "Projects");
    let old = served(&mut mb, account, "Old", "Projects");
    let invoices = served(&mut mb, account, "Invoices", "Clients");
    (mb, account, [projects, clients, old, invoices])
}

#[test]
fn deleting_a_folder_asks_for_one_moved_into_it_that_the_server_has_elsewhere() {
    let (mut mb, account) = mailbox();
    let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    mb.folder_mut(deleted).unwrap().server = Some(ServerFolder { id: "deleted".into(), name: "Deleted Items".into(), ..Default::default() });
    let clients = served(&mut mb, account, "Clients", "");
    let year = served(&mut mb, account, "2025", "Clients");
    let old = served(&mut mb, account, "Old", "deleted");
    mb.move_folder(clients, Some(old)).unwrap();
    assert!(mb.delete_folder(old).unwrap());
    assert!([clients, year, old].iter().all(|f| mb.folder(*f).is_none()));
    // (2025 goes with Clients there.)
    assert_eq!(deletions(&mb), ["Clients", "Old"]);
}

#[test]
fn deleting_a_folder_asks_once_for_what_lies_in_it_on_the_server() {
    let (mut mb, account) = mailbox();
    let deleted = mb.folder_of_kind(account, FolderKind::Deleted).unwrap();
    mb.folder_mut(deleted).unwrap().server = Some(ServerFolder { id: "deleted".into(), name: "Deleted Items".into(), ..Default::default() });
    let old = served(&mut mb, account, "Old", "deleted");
    served(&mut mb, account, "Clients", "Old");
    served(&mut mb, account, "2025", "Clients");
    assert!(mb.delete_folder(old).unwrap());
    assert_eq!(deletions(&mb), ["Old"]);
}

/// What an older version left when the server refused to move Clients out of Projects, after
/// Projects was moved into it (#3304).
#[test]
fn a_saved_loop_is_opened_and_moves_nothing_on_the_server() {
    let (mut mb, _, [projects, clients, old, invoices]) = tree();
    put(&mut mb, projects, Some(clients));
    let mb = reopened(&mb);
    let parent = |f: Id| mb.folder(f).unwrap().parent;
    assert_eq!([parent(projects), parent(clients), parent(old), parent(invoices)], [None, Some(projects), Some(projects), Some(clients)]);
    assert_eq!(moves(&mb), [""; 0]);
    assert!(!mb.folder(projects).unwrap().move_waiting);
}

#[test]
fn a_saved_loop_leaves_the_owners_other_moves_waiting() {
    let (mut mb, _, [projects, clients, old, invoices]) = tree();
    put(&mut mb, projects, Some(clients));
    put(&mut mb, invoices, Some(old));
    let mb = reopened(&mb);
    assert!(!loops(&mb));
    assert_eq!(moves(&mb), ["Invoices"]);
}

#[test]
fn a_loop_that_ends_only_after_another_folder_is_put_back_ends() {
    // On the server: B in D, D at the top. Here: B in A, A in B, and D in A.
    let (mut mb, account) = mailbox();
    let d = served(&mut mb, account, "D", "");
    let b = served(&mut mb, account, "B", "D");
    let a = served(&mut mb, account, "A", "B");
    put(&mut mb, b, Some(a));
    put(&mut mb, d, Some(a));
    let mb = reopened(&mb);
    assert!(!loops(&mb));
    assert_eq!(moves(&mb), [""; 0]);
}

#[test]
fn a_saved_folder_whose_parent_is_missing_is_not_sent_to_the_top() {
    let (mut mb, account, [_, clients, _, invoices]) = tree();
    // One whose place on the server is here goes there; one whose isn't goes to the top, and the
    // folder list, read afresh, says where it is.
    put(&mut mb, invoices, Some(999_999));
    let lost = served(&mut mb, account, "Lost", "");
    mb.folder_mut(lost).unwrap().server.as_mut().unwrap().parent = "nowhere".into();
    put(&mut mb, lost, Some(999_998));
    let mb = reopened(&mb);
    assert_eq!((mb.folder(invoices).unwrap().parent, mb.folder(lost).unwrap().parent), (Some(clients), None));
    assert_eq!(moves(&mb), [""; 0]);
    assert_eq!(mb.accounts[0].ews.as_ref().unwrap().hierarchy, "");
}

#[test]
fn a_saved_folder_too_deep_is_not_sent_to_the_top() {
    let (mut mb, account) = mailbox();
    let mut above = String::new();
    for n in 0..40 {
        let name = format!("f{n}");
        let id = served(&mut mb, account, &name, "");
        let parent = mb.folder_by_server(account, &above);
        let f = mb.folder_mut(id).unwrap();
        f.parent = parent;
        f.server.as_mut().unwrap().parent = std::mem::replace(&mut above, name);
    }
    let mb = reopened(&mb);
    assert_eq!(moves(&mb), [""; 0]);
    assert_eq!(mb.accounts[0].ews.as_ref().unwrap().hierarchy, "");
}

#[test]
fn a_mailbox_with_nothing_wrong_keeps_its_place_in_the_folder_list_and_its_moves() {
    let (mut mb, _, [_, clients, ..]) = tree();
    mb.move_folder(clients, None).unwrap();
    let mb = reopened(&mb);
    assert_eq!(moves(&mb), ["Clients"]);
    assert_eq!(mb.accounts[0].ews.as_ref().unwrap().hierarchy, "H");
}

/// What an older version left when a listing brought back a folder whose deletion waited (#3362).
#[test]
fn a_saved_deletion_of_a_folder_that_is_here_again_is_dropped() {
    let (mut mb, account, [_, clients, ..]) = tree();
    let waits = |id: &str, folders: &[&str]| Queued::DeleteFolder { account, id: id.into(), shown: Shown::of(id, folders.iter().copied(), []) };
    // Clients is here again; of Gone, only Old, which was in it.
    mb.queued = vec![waits("Clients", &["Clients"]), waits("Gone", &["Gone", "Old"]), waits("Away", &["Away"])];
    put(&mut mb, clients, None);
    let mb = reopened(&mb);
    assert_eq!(deletions(&mb), ["Away"]);
    assert_eq!(moves(&mb), ["Clients"], "the owner's move still goes up");
    // (Gone may be on the server still: the list read afresh says so.)
    assert_eq!(mb.accounts[0].ews.as_ref().unwrap().hierarchy, "");
}

#[test]
fn a_saved_deletion_that_says_nothing_shown_still_waits() {
    let (mut mb, account, _) = tree();
    mb.queued = vec![Queued::DeleteFolder { account, id: "Away".into(), shown: Shown::default() }];
    assert_eq!(deletions(&reopened(&mb)), ["Away"]);
}

#[test]
fn fifty_thousand_folders_in_loops_are_opened_quickly() {
    let (mut mb, account) = mailbox();
    let base = 10_000_000;
    let n = MAX_FOLDERS as Id - 10;
    for i in 0..n {
        let server = ServerFolder { id: format!("s{i}"), name: format!("f{i}"), parent: format!("s{}", (i + 7) % n), ..Default::default() };
        mb.folders.push(Folder {
            id: base + i,
            account,
            name: format!("f{i}"),
            parent: Some(base + (i ^ 1)),
            server: Some(server),
            ..Default::default()
        });
    }
    let t = std::time::Instant::now();
    mb.repair();
    assert!(!loops_quick(&mb));
    // (A walk of every folder for each takes minutes; a busy machine takes several seconds for this.)
    assert!(t.elapsed().as_secs() < 20, "{:?}", t.elapsed());
}

/// [`loops`] for many folders: whether some folder isn't reached from the top.
fn loops_quick(mb: &Mailbox) -> bool {
    let mut under: std::collections::HashMap<Option<Id>, Vec<Id>> = std::collections::HashMap::new();
    for f in &mb.folders {
        under.entry(f.parent).or_default().push(f.id);
    }
    let (mut reached, mut next) = (0, vec![None]);
    while let Some(at) = next.pop() {
        let some = under.remove(&at).unwrap_or_default();
        reached += some.len();
        next.extend(some.into_iter().map(Some));
    }
    reached != mb.folders.len()
}

proptest! {
    /// Whatever a file says of where folders lie, here and on the server, opening it leaves no
    /// loop, and moves no folder on the server that didn't lie elsewhere here before.
    #[test]
    fn any_saved_tree_opens_without_a_loop(places in proptest::collection::vec((0usize..14, 0usize..14), 1..12)) {
        let (mut mb, account) = mailbox();
        let ids: Vec<Id> = (0..places.len()).map(|n| served(&mut mb, account, &format!("f{n}"), "")).collect();
        for (n, (here, there)) in places.iter().enumerate() {
            put(&mut mb, ids[n], ids.get(*here).copied());
            let there = if *there < ids.len() { format!("f{there}") } else { String::new() };
            mb.folder_mut(ids[n]).unwrap().server.as_mut().unwrap().parent = there;
        }
        let asked = moves(&mb);
        let after = reopened(&mb);
        prop_assert!(!loops(&after));
        prop_assert!(moves(&after).iter().all(|name| asked.contains(name)), "{:?} then {:?}", asked, moves(&after));
    }
}
